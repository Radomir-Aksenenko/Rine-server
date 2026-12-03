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

/// Vanilla 26.3 server data pack format (`SharedConstants.DATA_PACK_FORMAT` = 121.0).
pub const DATA_PACK_FORMAT: (i32, i32) = (121, 0);

/// Built-in experimental feature packs (`BuiltInPackSource` / `FeatureFlags` in 26.3).
pub const FEATURE_PACKS: &[(&str, &str, &str)] = &[
    ("trade_rebalance", "dataPack.trade_rebalance.name", "dataPack.trade_rebalance.description"),
    ("redstone_experiments", "dataPack.redstone_experiments.name", "dataPack.redstone_experiments.description"),
    ("minecart_improvements", "dataPack.minecart_improvements.name", "dataPack.minecart_improvements.description"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackCompatibility {
    Compatible,
    TooOld,
    TooNew,
}

/// `ResourceFilterSection` block pattern (`namespace` and/or `path` regex/glob).
#[derive(Clone, Debug)]
pub struct FilterPattern {
    pub namespace: Option<String>,
    pub path: Option<String>,
}

impl FilterPattern {
    /// Matches a resource `(namespace, path)` against this filter rule.
    pub fn matches(&self, ns: &str, path: &str) -> bool {
        let ns_ok = self.namespace.as_deref().is_none_or(|p| simple_pattern_match(p, ns));
        let path_ok = self.path.as_deref().is_none_or(|p| simple_pattern_match(p, path));
        ns_ok && path_ok
    }
}

/// Lightweight matcher supporting exact strings, `.*`, `^`/`$` anchors, and `*` wildcards
/// used by Vanilla `ResourceFilterSection` (`Pattern.compile`).
fn simple_pattern_match(pat: &str, text: &str) -> bool {
    if pat.is_empty() || pat == ".*" {
        return true;
    }
    let anchored_start = pat.starts_with('^');
    let anchored_end = pat.ends_with('$');
    let core = pat.trim_start_matches('^').trim_end_matches('$');
    // Convert `.*` to `*` wildcard for zero-dependency matching.
    let norm = core.replace(".*", "*");
    if anchored_start && anchored_end {
        wildcard_eq(&norm, text)
    } else if anchored_start {
        wildcard_eq(&format!("{norm}*"), text)
    } else if anchored_end {
        wildcard_eq(&format!("*{norm}"), text)
    } else if norm.contains('*') {
        wildcard_eq(&format!("*{norm}*"), text)
    } else {
        text.contains(&norm)
    }
}

fn wildcard_eq(pat: &str, text: &str) -> bool {
    let (p, t) = (pat.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut star_t) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

/// `OverlayMetadataSection.OverlayEntry`.
#[derive(Clone, Debug)]
pub struct OverlayEntry {
    pub directory: String,
    pub min_format: (i32, i32),
    pub max_format: (i32, i32),
}

impl OverlayEntry {
    pub fn applies_to(&self, fmt: (i32, i32)) -> bool {
        fmt >= self.min_format && fmt <= self.max_format
    }
}

/// Parsed `pack.mcmeta` sections (`pack`, `overlays`, `filter`, `features`).
#[derive(Clone, Debug)]
pub struct PackMeta {
    pub desc: Text,
    pub min_format: (i32, i32),
    pub max_format: (i32, i32),
    pub compatibility: PackCompatibility,
    pub overlays: Vec<OverlayEntry>,
    pub filters: Vec<FilterPattern>,
    pub features: Vec<String>,
}

#[derive(Clone)]
pub struct Pack {
    pub id: String,
    pub title: Text,
    pub desc: Text,
    pub built_in: bool,
    pub compatibility: PackCompatibility,
    pub feature_pack: bool,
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

fn parse_format_pair(v: &serde_json::Value, default_minor: i32) -> Option<(i32, i32)> {
    if let Some(n) = v.as_i64() {
        return Some((n as i32, default_minor));
    }
    if let Some(arr) = v.as_array() {
        let major = arr.first()?.as_i64()? as i32;
        let minor = arr.get(1).and_then(|x| x.as_i64()).unwrap_or(default_minor as i64) as i32;
        return Some((major, minor));
    }
    None
}

fn parse_format_range(obj: &serde_json::Value) -> ((i32, i32), (i32, i32)) {
    // 26.3 format: `min_format` / `max_format` (int or `[major, minor]`).
    if obj.get("min_format").is_some() || obj.get("max_format").is_some() {
        let lo = obj.get("min_format").and_then(|v| parse_format_pair(v, 0)).unwrap_or((0, 0));
        let hi = obj.get("max_format").and_then(|v| parse_format_pair(v, i32::MAX)).unwrap_or((i32::MAX, i32::MAX));
        return (lo, hi);
    }
    // Legacy `supported_formats`: int, `[min, max]`, or `{min_inclusive, max_inclusive}`.
    if let Some(sf) = obj.get("supported_formats") {
        if let Some(n) = sf.as_i64() {
            return ((n as i32, 0), (n as i32, i32::MAX));
        }
        if let Some(arr) = sf.as_array() {
            if let (Some(a), Some(b)) = (arr.first().and_then(|v| v.as_i64()), arr.get(1).and_then(|v| v.as_i64())) {
                return ((a as i32, 0), (b as i32, i32::MAX));
            }
        }
        if let Some(m) = sf.as_object() {
            if let (Some(a), Some(b)) = (
                m.get("min_inclusive").and_then(|v| v.as_i64()),
                m.get("max_inclusive").and_then(|v| v.as_i64()),
            ) {
                return ((a as i32, 0), (b as i32, i32::MAX));
            }
        }
    }
    // Single `pack_format` integer.
    if let Some(pf) = obj.get("pack_format").and_then(|v| v.as_i64()) {
        return ((pf as i32, 0), (pf as i32, i32::MAX));
    }
    (DATA_PACK_FORMAT, (DATA_PACK_FORMAT.0, i32::MAX))
}

fn check_compat(min_f: (i32, i32), max_f: (i32, i32)) -> PackCompatibility {
    if DATA_PACK_FORMAT < min_f {
        PackCompatibility::TooNew
    } else if DATA_PACK_FORMAT > max_f {
        PackCompatibility::TooOld
    } else {
        PackCompatibility::Compatible
    }
}

/// Parses `pack.mcmeta` (`PackMetadataSection`, `OverlayMetadataSection`, `ResourceFilterSection`, `FeatureFlagsMetadataSection`).
pub fn parse_mcmeta(text: &str) -> Option<PackMeta> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let pack_sec = v.get("pack")?;
    let desc = json_text(pack_sec.get("description")?);
    let (min_format, max_format) = parse_format_range(pack_sec);
    let compatibility = check_compat(min_format, max_format);

    let mut overlays = Vec::new();
    if let Some(entries) = v.get("overlays").and_then(|o| o.get("entries")).and_then(|e| e.as_array()) {
        for e in entries {
            let Some(dir) = e.get("directory").and_then(|d| d.as_str()) else { continue };
            if dir.is_empty() || dir.contains("..") || dir.contains('/') || dir.contains('\\') {
                continue;
            }
            let (omin, omax) = if let Some(fmts) = e.get("formats") {
                if let Some(n) = fmts.as_i64() {
                    ((n as i32, 0), (n as i32, i32::MAX))
                } else if let Some(a) = fmts.as_array() {
                    let lo = a.first().and_then(|x| x.as_i64()).unwrap_or(0) as i32;
                    let hi = a.get(1).and_then(|x| x.as_i64()).unwrap_or(lo as i64) as i32;
                    ((lo, 0), (hi, i32::MAX))
                } else if let Some(m) = fmts.as_object() {
                    let lo = m.get("min_inclusive").and_then(|x| x.as_i64()).unwrap_or(0) as i32;
                    let hi = m.get("max_inclusive").and_then(|x| x.as_i64()).unwrap_or(i32::MAX as i64) as i32;
                    ((lo, 0), (hi, i32::MAX))
                } else {
                    parse_format_range(e)
                }
            } else {
                parse_format_range(e)
            };
            overlays.push(OverlayEntry { directory: dir.to_string(), min_format: omin, max_format: omax });
        }
    }

    let mut filters = Vec::new();
    if let Some(blocks) = v.get("filter").and_then(|f| f.get("block")).and_then(|b| b.as_array()) {
        for b in blocks {
            let namespace = b.get("namespace").and_then(|x| x.as_str()).map(str::to_string);
            let path = b.get("path").and_then(|x| x.as_str()).map(str::to_string);
            if namespace.is_some() || path.is_some() {
                filters.push(FilterPattern { namespace, path });
            }
        }
    }

    let features = v
        .get("features")
        .and_then(|f| f.get("enabled"))
        .and_then(|e| e.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default();

    Some(PackMeta { desc, min_format, max_format, compatibility, overlays, filters, features })
}

/// Reads `PackMeta` from a folder or `.zip` archive pack.
pub fn read_pack_meta(path: &Path) -> Option<PackMeta> {
    if path.is_dir() {
        let text = std::fs::read_to_string(path.join("pack.mcmeta")).ok()?;
        parse_mcmeta(&text)
    } else if is_zip_path(path) {
        let bytes = std::fs::read(path).ok()?;
        let raw = read_zip_entry(&bytes, "pack.mcmeta")?;
        let text = std::str::from_utf8(&raw).ok()?;
        parse_mcmeta(text)
    } else {
        None
    }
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

/// `PackRepository.discoverAvailable`, sorted by id (built-in vanilla + feature packs, folders, and `.zip` archives).
pub fn available(world_dir: &str) -> Vec<Pack> {
    let mut v = vec![Pack {
        id: VANILLA.into(),
        title: Text::key("dataPack.vanilla.name"),
        desc: Text::key("dataPack.vanilla.description"),
        built_in: true,
        compatibility: PackCompatibility::Compatible,
        feature_pack: false,
    }];
    for &(id, title_key, desc_key) in FEATURE_PACKS {
        v.push(Pack {
            id: id.into(),
            title: Text::key(title_key),
            desc: Text::key(desc_key),
            built_in: true,
            compatibility: PackCompatibility::Compatible,
            feature_pack: true,
        });
    }
    if let Ok(rd) = std::fs::read_dir(datapacks_dir(world_dir)) {
        for e in rd.flatten() {
            let path = e.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
            let Some(meta) = read_pack_meta(&path) else { continue };
            v.push(Pack {
                id: format!("file/{name}"),
                title: Text::plain(name),
                desc: meta.desc,
                built_in: false,
                compatibility: meta.compatibility,
                feature_pack: false,
            });
        }
    }
    v.sort_by(|a, b| a.id.cmp(&b.id));
    v
}

/// `PackRepository.getSelectedPacks`: enabled packs in load order.
/// Feature packs are NOT auto-enabled unless explicitly listed in `Enabled`.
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
        if !p.feature_pack && !order.contains(&p.id.as_str()) && !st.disabled.contains(&p.id) {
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

/// Iterates UTF-8 files under `data/` (plus any active format-matching `overlays/<dir>/data/`)
/// of a folder or `.zip` pack, yielding `(relative_after_data, text)`.
pub fn for_each_data_text(pack_path: &Path, mut f: impl FnMut(&str, String)) {
    let active_overlays: Vec<String> = read_pack_meta(pack_path)
        .map(|m| {
            m.overlays
                .into_iter()
                .filter(|ov| ov.applies_to(DATA_PACK_FORMAT))
                .map(|ov| ov.directory)
                .collect()
        })
        .unwrap_or_default();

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
        for ov in &active_overlays {
            let ov_data = pack_path.join(ov).join("data");
            if ov_data.is_dir() {
                walk_dir(&ov_data, &ov_data, &mut f);
            }
        }
    } else if is_zip_path(pack_path) {
        let Ok(bytes) = std::fs::read(pack_path) else { return };
        // Pass 1: root `data/`
        for_each_zip_entry(&bytes, |name, data| {
            if let Some(rel) = name.strip_prefix("data/") {
                if let Ok(text) = std::str::from_utf8(data) {
                    f(rel, text.to_string());
                }
            }
            true
        });
        // Pass 2: active overlays in declaration order (later overlays override root & earlier overlays)
        for ov in &active_overlays {
            let prefix = format!("{ov}/data/");
            for_each_zip_entry(&bytes, |name, data| {
                if let Some(rel) = name.strip_prefix(&prefix) {
                    if let Ok(text) = std::str::from_utf8(data) {
                        f(rel, text.to_string());
                    }
                }
                true
            });
        }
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
        assert_eq!(disabled, vec!["file/my_zip.zip".to_string(), "minecart_improvements".to_string(), "redstone_experiments".to_string(), "trade_rebalance".to_string()]);
        assert!(enabled_dirs(&dir_str, Some(&dp_tag)).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcmeta_formats_overlays_filters_and_feature_packs() {
        let m_ok = parse_mcmeta(r#"{"pack":{"description":"ok","min_format":121,"max_format":[121,5]},"overlays":{"entries":[{"directory":"ov26","formats":[120,122]},{"directory":"ov_old","formats":[40,50]}]},"filter":{"block":[{"namespace":"minecraft","path":"recipes/.*"}]},"features":{"enabled":["minecraft:trade_rebalance"]}}"#).unwrap();
        assert_eq!(m_ok.compatibility, PackCompatibility::Compatible);
        assert_eq!(m_ok.overlays.len(), 2);
        assert!(m_ok.overlays[0].applies_to(DATA_PACK_FORMAT));
        assert!(!m_ok.overlays[1].applies_to(DATA_PACK_FORMAT));
        assert_eq!(m_ok.filters.len(), 1);
        assert!(m_ok.filters[0].matches("minecraft", "recipes/oak_planks.json"));
        assert!(!m_ok.filters[0].matches("custom", "recipes/oak_planks.json"));
        assert_eq!(m_ok.features, vec!["minecraft:trade_rebalance".to_string()]);

        let m_old = parse_mcmeta(r#"{"pack":{"description":"old","pack_format":48}}"#).unwrap();
        assert_eq!(m_old.compatibility, PackCompatibility::TooOld);
        let m_new = parse_mcmeta(r#"{"pack":{"description":"new","min_format":200,"max_format":205}}"#).unwrap();
        assert_eq!(m_new.compatibility, PackCompatibility::TooNew);

        // Overlay overrides root data/ in folder packs
        let dir = std::env::temp_dir().join(format!("rine-packs-overlay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pdir = dir.join("ovpack");
        std::fs::create_dir_all(pdir.join("data/demo/function")).unwrap();
        std::fs::create_dir_all(pdir.join("ov26/data/demo/function")).unwrap();
        std::fs::write(pdir.join("pack.mcmeta"), r#"{"pack":{"description":"ov","min_format":121,"max_format":121},"overlays":{"entries":[{"directory":"ov26","min_format":121,"max_format":121}]}}"#).unwrap();
        std::fs::write(pdir.join("data/demo/function/a.mcfunction"), "return 1\n").unwrap();
        std::fs::write(pdir.join("ov26/data/demo/function/a.mcfunction"), "return 2\n").unwrap();
        let mut last = String::new();
        for_each_data_text(&pdir, |rel, text| {
            if rel == "demo/function/a.mcfunction" {
                last = text;
            }
        });
        assert_eq!(last, "return 2\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
