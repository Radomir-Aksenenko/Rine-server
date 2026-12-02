//! The data pack repository (`PackRepository`): the built-in `vanilla` pack, folders
//! `<world>/datapacks/<name>`, and `.zip` archives `<world>/datapacks/<name>.zip` containing a
//! `pack.mcmeta` (id `file/<name>`). Selection is stored in `level.dat` (`Data.DataPacks.{Enabled,Disabled}`)
//! with legacy read fallback to `<world>/rine_datapacks.json`.

use flate2::read::DeflateDecoder;
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use std::io::Read;
use std::path::{Path, PathBuf};

const VANILLA: &str = "vanilla";
const LEGACY_STATE_FILE: &str = "rine_datapacks.json";

#[derive(Clone)]
pub struct Pack {
    pub id: String,
    pub title: Text,
    pub desc: Text,
    pub built_in: bool,
}

struct State {
    enabled: Vec<String>,
    disabled: Vec<String>,
}

pub fn datapacks_dir(world_dir: &str) -> PathBuf {
    Path::new(world_dir).join("datapacks")
}

fn legacy_state_path(world_dir: &str) -> PathBuf {
    Path::new(world_dir).join(LEGACY_STATE_FILE)
}

pub fn state_from_nbt(tag: &Tag) -> Option<(Vec<String>, Vec<String>)> {
    let list = |k: &str| -> Option<Vec<String>> {
        match tag.get(k)? {
            Tag::List(items) => Some(
                items
                    .iter()
                    .filter_map(|t| match t {
                        Tag::String(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect(),
            ),
            _ => None,
        }
    };
    let enabled = list("Enabled")?;
    let disabled = list("Disabled").unwrap_or_default();
    Some((enabled, disabled))
}

fn load_legacy_json(world_dir: &str) -> Option<State> {
    let text = std::fs::read_to_string(legacy_state_path(world_dir)).ok()?;
    let v = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    let list = |k: &str| -> Vec<String> {
        v.get(k)
            .and_then(|a| a.as_array())
            .map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())
            .unwrap_or_default()
    };
    Some(State { enabled: list("enabled"), disabled: list("disabled") })
}

fn load(world_dir: &str, data_packs: Option<&Tag>) -> State {
    let default = State { enabled: vec![VANILLA.into()], disabled: Vec::new() };
    let from_nbt = data_packs.and_then(state_from_nbt).map(|(enabled, disabled)| State { enabled, disabled });
    // If `level.dat` still holds the untouched default `(["vanilla"], [])` and a legacy
    // `rine_datapacks.json` exists, honor the legacy file so existing worlds migrate seamlessly.
    if let Some(st) = from_nbt {
        let is_default = st.disabled.is_empty() && st.enabled.len() == 1 && st.enabled[0] == VANILLA;
        if is_default {
            if let Some(leg) = load_legacy_json(world_dir) {
                return leg;
            }
        }
        return st;
    }
    load_legacy_json(world_dir).unwrap_or(default)
}

/// Encodes `enabled`/`disabled` selection lists into Vanilla `Data.DataPacks` NBT compound.
pub fn encode_selection_tag(world_dir: &str, sel: &[Pack]) -> Tag {
    let enabled: Vec<String> = sel.iter().map(|p| p.id.clone()).collect();
    let disabled: Vec<String> = available(world_dir).into_iter().map(|p| p.id).filter(|id| !enabled.contains(id)).collect();
    Tag::compound()
        .with("Enabled", Tag::List(enabled.into_iter().map(Tag::String).collect()))
        .with("Disabled", Tag::List(disabled.into_iter().map(Tag::String).collect()))
}

fn parse_mcmeta_description(text: &str) -> Option<Text> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let desc = v.get("pack")?.get("description")?;
    Some(json_text(desc))
}

/// `PackDetector` for folders: a directory with a readable `pack.mcmeta`.
fn read_description_dir(dir: &Path) -> Option<Text> {
    let text = std::fs::read_to_string(dir.join("pack.mcmeta")).ok()?;
    parse_mcmeta_description(&text)
}

/// `PackDetector` for `.zip` archives (`FilePackResources`): reads root `pack.mcmeta`.
fn read_description_zip(zip_path: &Path) -> Option<Text> {
    let bytes = std::fs::read(zip_path).ok()?;
    let raw = read_zip_entry(&bytes, "pack.mcmeta")?;
    let text = std::str::from_utf8(&raw).ok()?;
    parse_mcmeta_description(text)
}

/// Minimal zero-dependency ZIP reader supporting Stored (0) and Deflate (8) entries
/// via the Central Directory (`EOCD` 0x06054b50). Rejects truncated or malformed archives safely.
pub(crate) fn for_each_zip_entry(bytes: &[u8], mut f: impl FnMut(&str, &[u8]) -> bool) {
    if bytes.len() < 22 {
        return;
    }
    // Find End of Central Directory (EOCD) scanning backwards up to 64 KiB + 22 bytes.
    let min_pos = bytes.len().saturating_sub(65_557);
    let mut eocd = None;
    for i in (min_pos..=bytes.len() - 22).rev() {
        if bytes[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            eocd = Some(i);
            break;
        }
    }
    let Some(eocd_pos) = eocd else { return };
    let total_entries = u16::from_le_bytes([bytes[eocd_pos + 10], bytes[eocd_pos + 11]]) as usize;
    let cd_size = u32::from_le_bytes([bytes[eocd_pos + 12], bytes[eocd_pos + 13], bytes[eocd_pos + 14], bytes[eocd_pos + 15]]) as usize;
    let cd_off = u32::from_le_bytes([bytes[eocd_pos + 16], bytes[eocd_pos + 17], bytes[eocd_pos + 18], bytes[eocd_pos + 19]]) as usize;
    if cd_off.checked_add(cd_size).is_none_or(|end| end > bytes.len()) {
        return;
    }
    let mut cur = cd_off;
    for _ in 0..total_entries {
        if cur + 46 > cd_off + cd_size || bytes[cur..cur + 4] != [0x50, 0x4b, 0x01, 0x02] {
            break;
        }
        let method = u16::from_le_bytes([bytes[cur + 10], bytes[cur + 11]]);
        let comp_size = u32::from_le_bytes([bytes[cur + 20], bytes[cur + 21], bytes[cur + 22], bytes[cur + 23]]) as usize;
        let name_len = u16::from_le_bytes([bytes[cur + 28], bytes[cur + 29]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[cur + 30], bytes[cur + 31]]) as usize;
        let comment_len = u16::from_le_bytes([bytes[cur + 32], bytes[cur + 33]]) as usize;
        let local_off = u32::from_le_bytes([bytes[cur + 42], bytes[cur + 43], bytes[cur + 44], bytes[cur + 45]]) as usize;
        let name_start = cur + 46;
        let next = name_start + name_len + extra_len + comment_len;
        if next > bytes.len() {
            break;
        }
        let raw_name = std::str::from_utf8(&bytes[name_start..name_start + name_len]).unwrap_or("");
        let name = raw_name.trim_start_matches("./").trim_start_matches('/');
        cur = next;
        if name.is_empty() || name.ends_with('/') {
            continue;
        }
        // Read Local File Header to find exact payload offset.
        if local_off + 30 > bytes.len() || bytes[local_off..local_off + 4] != [0x50, 0x4b, 0x03, 0x04] {
            continue;
        }
        let l_name_len = u16::from_le_bytes([bytes[local_off + 26], bytes[local_off + 27]]) as usize;
        let l_extra_len = u16::from_le_bytes([bytes[local_off + 28], bytes[local_off + 29]]) as usize;
        let data_start = local_off + 30 + l_name_len + l_extra_len;
        let Some(data_end) = data_start.checked_add(comp_size) else { continue };
        if data_end > bytes.len() {
            continue;
        }
        let comp = &bytes[data_start..data_end];
        let keep_going = match method {
            0 => f(name, comp),
            8 => {
                let mut dec = DeflateDecoder::new(comp);
                let mut out = Vec::new();
                if dec.read_to_end(&mut out).is_ok() {
                    f(name, &out)
                } else {
                    true
                }
            }
            _ => true,
        };
        if !keep_going {
            break;
        }
    }
}

fn read_zip_entry(bytes: &[u8], target: &str) -> Option<Vec<u8>> {
    let mut found = None;
    for_each_zip_entry(bytes, |name, data| {
        if name == target {
            found = Some(data.to_vec());
            false
        } else {
            true
        }
    });
    found
}

/// Component JSON to text (the forms a pack description takes).
fn json_text(v: &serde_json::Value) -> Text {
    match v {
        serde_json::Value::String(s) => Text::plain(s.clone()),
        serde_json::Value::Object(m) => match (m.get("translate"), m.get("text")) {
            (Some(serde_json::Value::String(k)), _) => Text::key(k.clone()),
            (_, Some(serde_json::Value::String(s))) => Text::plain(s.clone()),
            _ => Text::plain(v.to_string()),
        },
        _ => Text::plain(v.to_string()),
    }
}

fn is_zip_path(p: &Path) -> bool {
    p.is_file() && p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

/// `PackRepository.discoverAvailable`, sorted by id (folders and `.zip` archives).
pub fn available(world_dir: &str) -> Vec<Pack> {
    let mut v = vec![Pack {
        id: VANILLA.into(),
        title: Text::key("dataPack.vanilla.name"),
        desc: Text::key("dataPack.vanilla.description"),
        built_in: true,
    }];
    if let Ok(rd) = std::fs::read_dir(datapacks_dir(world_dir)) {
        for e in rd.flatten() {
            let path = e.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
            let desc = if path.is_dir() {
                read_description_dir(&path)
            } else if is_zip_path(&path) {
                read_description_zip(&path)
            } else {
                None
            };
            let Some(desc) = desc else { continue };
            v.push(Pack { id: format!("file/{name}"), title: Text::plain(name), desc, built_in: false });
        }
    }
    v.sort_by(|a, b| a.id.cmp(&b.id));
    v
}

/// `PackRepository.getSelectedPacks`: enabled packs in load order.
pub fn selected(world_dir: &str, data_packs: Option<&Tag>) -> Vec<Pack> {
    let st = load(world_dir, data_packs);
    let av = available(world_dir);
    let mut order: Vec<&str> = Vec::new();
    for id in &st.enabled {
        if av.iter().any(|p| &p.id == id) && !order.contains(&id.as_str()) {
            order.push(id);
        }
    }
    for p in &av {
        if !order.contains(&p.id.as_str()) && !st.disabled.contains(&p.id) {
            order.push(&p.id);
        }
    }
    order.iter().filter_map(|id| av.iter().find(|p| p.id == *id).cloned()).collect()
}

/// Paths of the selected file packs (folders or `.zip` archives), in load order: later packs
/// override earlier ones (`MultiPackResourceManager` stacks packs in selection order).
pub fn enabled_dirs(world_dir: &str, data_packs: Option<&Tag>) -> Vec<PathBuf> {
    let root = datapacks_dir(world_dir);
    selected(world_dir, data_packs)
        .into_iter()
        .filter(|p| !p.built_in)
        .filter_map(|p| p.id.strip_prefix("file/").map(|n| root.join(n)))
        .collect()
}

/// Iterates UTF-8 files under `data/` of a folder or `.zip` pack, yielding `(relative_after_data, text)`.
pub fn for_each_data_text(pack_path: &Path, mut f: impl FnMut(&str, String)) {
    if pack_path.is_dir() {
        fn walk_dir(root: &Path, dir: &Path, f: &mut dyn FnMut(&str, String)) {
            let Ok(rd) = std::fs::read_dir(dir) else { return };
            let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            entries.sort();
            for p in entries {
                if p.is_dir() {
                    walk_dir(root, &p, f);
                } else if let Ok(rel) = p.strip_prefix(root) {
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    if let Ok(text) = std::fs::read_to_string(&p) {
                        f(&rel, text);
                    }
                }
            }
        }
        let data_dir = pack_path.join("data");
        walk_dir(&data_dir, &data_dir, &mut f);
    } else if is_zip_path(pack_path) {
        let Ok(bytes) = std::fs::read(pack_path) else { return };
        for_each_zip_entry(&bytes, |name, data| {
            if let Some(rel) = name.strip_prefix("data/") {
                if let Ok(text) = std::str::from_utf8(data) {
                    f(rel, text.to_string());
                }
            }
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(root: &Path, name: &str, mcmeta: &str) {
        let dir = root.join(name);
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::write(dir.join("pack.mcmeta"), mcmeta).unwrap();
    }

    fn write_stored_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in entries {
            let off = out.len() as u32;
            let nbytes = name.as_bytes();
            let sz = data.len() as u32;
            // Local file header
            out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
            out.extend_from_slice(&20u16.to_le_bytes()); // version
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&0u16.to_le_bytes()); // method = stored
            out.extend_from_slice(&0u32.to_le_bytes()); // mod time/date
            out.extend_from_slice(&0u32.to_le_bytes()); // crc32
            out.extend_from_slice(&sz.to_le_bytes());
            out.extend_from_slice(&sz.to_le_bytes());
            out.extend_from_slice(&(nbytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(nbytes);
            out.extend_from_slice(data);

            // Central directory header
            central.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes()); // stored
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&sz.to_le_bytes());
            central.extend_from_slice(&sz.to_le_bytes());
            central.extend_from_slice(&(nbytes.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&off.to_le_bytes());
            central.extend_from_slice(nbytes);
        }
        let cd_off = out.len() as u32;
        let cd_sz = central.len() as u32;
        out.extend_from_slice(&central);
        // EOCD
        out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_sz.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        std::fs::write(path, out).unwrap();
    }

    #[test]
    fn enabled_dirs_follow_the_selection_order() {
        let dir = std::env::temp_dir().join(format!("rine-packs-order-{}", std::process::id()));
        let dir_str = dir.to_string_lossy().into_owned();
        let root = datapacks_dir(&dir_str);
        let _ = std::fs::remove_dir_all(&dir);
        let valid = r#"{"pack":{"description":"x","pack_format":121}}"#;
        pack(&root, "a", valid);
        pack(&root, "b", valid);
        pack(&root, "d", valid);
        pack(&root, "c", r#"{"pack":{"pack_format":121}}"#);
        let state = serde_json::json!({ "enabled": ["vanilla", "file/b", "file/a"], "disabled": [] });
        std::fs::write(legacy_state_path(&dir_str), state.to_string()).unwrap();
        // b and a in the persisted order, then the new pack d; c has no description.
        assert_eq!(enabled_dirs(&dir_str, None), vec![root.join("b"), root.join("a"), root.join("d")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zip_datapack_discovered_loaded_and_encoded_for_level_dat() {
        let dir = std::env::temp_dir().join(format!("rine-packs-zip-{}", std::process::id()));
        let dir_str = dir.to_string_lossy().into_owned();
        let root = datapacks_dir(&dir_str);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&root).unwrap();
        let zip_path = root.join("my_zip.zip");
        write_stored_zip(
            &zip_path,
            &[
                ("pack.mcmeta", br#"{"pack":{"description":"Zip Pack","pack_format":121}}"#),
                ("data/demo/function/hi.mcfunction", b"return 42\n"),
            ],
        );
        let av = available(&dir_str);
        assert!(av.iter().any(|p| p.id == "file/my_zip.zip" && p.desc.plain_string() == "Zip Pack"));
        let mut found_fn = None;
        for_each_data_text(&zip_path, |rel, text| {
            if rel == "demo/function/hi.mcfunction" {
                found_fn = Some(text);
            }
        });
        assert_eq!(found_fn.as_deref(), Some("return 42\n"));

        // Disable `file/my_zip.zip` and verify Vanilla `Data.DataPacks` NBT encoding + reload.
        let only_vanilla: Vec<Pack> = av.into_iter().filter(|p| p.id == VANILLA).collect();
        let dp_tag = encode_selection_tag(&dir_str, &only_vanilla);
        let (enabled, disabled) = state_from_nbt(&dp_tag).expect("state_from_nbt");
        assert_eq!(enabled, vec!["vanilla".to_string()]);
        assert_eq!(disabled, vec!["file/my_zip.zip".to_string()]);
        assert!(enabled_dirs(&dir_str, Some(&dp_tag)).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
