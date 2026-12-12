//! /datapack and /reload (`DataPackCommand`, `ReloadCommand`) over the pack repository
//! in [`crate::game::cmd::packs`].

use crate::game::cmd::packs::{self, Pack};
use crate::game::cmd::{lit, Commands, Ctx};
use crate::game::Game;
use rine_command::{CmdError, CmdResult};
use rine_protocol::text::{hover_text, Text};

fn available(g: &Game) -> Vec<Pack> {
    if g.cs.datapack.packs_cached {
        return g.cs.datapack.available_packs.clone();
    }
    packs::available(&g.shared.config.world_dir)
}

fn selected(g: &Game) -> Vec<Pack> {
    if g.cs.datapack.packs_cached {
        return g.cs.datapack.selected_packs.clone();
    }
    packs::selected(&g.shared.config.world_dir, g.cs.world.primary_extras.data_packs.as_ref())
}

fn datapacks_dir(g: &Game) -> std::path::PathBuf {
    packs::datapacks_dir(&g.shared.config.world_dir)
}

fn persist(g: &mut Game, sel: &[Pack]) {
    let av = available(g);
    let enabled: Vec<String> = sel.iter().map(|p| p.id.clone()).collect();
    let disabled: Vec<String> = av.into_iter().map(|p| p.id).filter(|id| !enabled.contains(id)).collect();
    let tag = rine_protocol::nbt::Tag::compound()
        .with("Enabled", rine_protocol::nbt::Tag::List(enabled.into_iter().map(rine_protocol::nbt::Tag::String).collect()))
        .with("Disabled", rine_protocol::nbt::Tag::List(disabled.into_iter().map(rine_protocol::nbt::Tag::String).collect()));
    g.cs.world.primary_extras.data_packs = Some(tag);
    g.cs.datapack.selected_packs = sel.to_vec();
    crate::game::playerdata::save_level_data(g, false);
}

/// Data pack format of 26.3 (`packVersion(SERVER_DATA)` major).
const DATA_FORMAT: i64 = 121;

pub fn register(c: &mut Commands) {
    c.exec("datapack list", list_all);
    c.exec("datapack list available", list_available);
    c.exec("datapack list enabled", list_enabled);
    c.exec("datapack enable name", enable);
    c.exec("datapack enable name first", enable);
    c.exec("datapack enable name last", enable);
    c.exec("datapack enable name before existing", enable);
    c.exec("datapack enable name after existing", enable);
    c.exec("datapack disable name", disable);
    c.exec("datapack create id description", create);
    c.exec("reload", reload_cmd);
}

/// Required feature flags declared by a pack (built-in feature pack or `pack.mcmeta` `features.enabled`).
fn pack_requested_features(g: &Game, pack: &Pack) -> (rine_data::flags::FeatureFlagSet, Vec<String>) {
    use rine_data::flags::{FeatureFlagSet, FeatureFlags};
    if pack.id == "vanilla" {
        return (FeatureFlagSet::EMPTY, Vec::new());
    }
    let reg = FeatureFlags::registry();
    let mut unknown = Vec::new();
    if pack.feature_pack {
        let set = reg.from_names([pack.id.as_str()], |u| unknown.push(u.to_string()));
        return (set, unknown);
    }
    if let Some(name) = pack.id.strip_prefix("file/") {
        if let Some(meta) = packs::read_pack_meta(&datapacks_dir(g).join(name)) {
            if !meta.features.is_empty() {
                let set = reg.from_names(meta.features.iter().map(String::as_str), |u| unknown.push(u.to_string()));
                return (set, unknown);
            }
        }
    }
    (FeatureFlagSet::EMPTY, unknown)
}

/// `DataPackCommand.getPack`: unknown, already enabled/disabled, feature flag guards.
fn get_pack(g: &Game, id: &str, enabling: bool) -> CmdResult<Pack> {
    let Some(p) = available(g).into_iter().find(|p| p.id == id) else {
        return Err(CmdError::tr("commands.datapack.unknown", vec![lit(id)]));
    };
    let enabled = selected(g).iter().any(|s| s.id == id);
    if enabling && enabled {
        return Err(CmdError::tr("commands.datapack.enable.failed", vec![lit(id)]));
    }
    if !enabling && !enabled {
        return Err(CmdError::tr("commands.datapack.disable.failed", vec![lit(id)]));
    }
    let (requested, unknown) = pack_requested_features(g, &p);
    if !enabling && (p.id == "vanilla" || (p.feature_pack && !requested.is_empty())) {
        return Err(CmdError::tr("commands.datapack.disable.failed.feature", vec![lit(id)]));
    }
    if !unknown.is_empty() || !requested.is_subset_of(g.enabled_features) {
        let mut missing = rine_data::flags::FeatureFlags::registry().print_missing_flags(g.enabled_features, requested);
        for u in unknown {
            if !missing.is_empty() {
                missing.push_str(", ");
            }
            missing.push_str(&u);
        }
        return Err(CmdError::tr("commands.datapack.enable.failed.no_flags", vec![lit(id), lit(missing)]));
    }
    Ok(p)
}

/// `Pack.getChatLink`: `[id]` with the title and description on hover.
fn chat_link(p: &Pack, enabled: bool) -> Text {
    let source = if p.built_in { "pack.source.builtin" } else { "pack.source.world" };
    let name = Text::tr("pack.nameAndSource", vec![Text::plain(p.id.clone()), Text::key(source)]).color("gray");
    let hover = Text::empty().push(p.title.clone()).push(Text::plain("\n")).push(p.desc.clone());
    Text::tr("chat.square_brackets", vec![name])
        .color(if enabled { "green" } else { "red" })
        .insertion(escape_if_required(&p.id))
        .on_hover(hover_text(&hover))
}

/// `StringArgumentType.escapeIfRequired`.
fn escape_if_required(s: &str) -> String {
    if s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+')) {
        s.to_string()
    } else {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// `ComponentUtils.formatList` with the gray `, ` separator.
fn format_list(items: Vec<Text>) -> Text {
    crate::game::cmd::feedback::format_list(items, &crate::game::cmd::feedback::list_sep())
}

fn list_all(x: &mut Ctx) -> CmdResult<i32> {
    let enabled = list_enabled(x)?;
    let available = list_available(x)?;
    Ok(enabled + available)
}

fn list_available(x: &mut Ctx) -> CmdResult<i32> {
    let sel = selected(x.g);
    let unselected: Vec<Pack> = available(x.g)
        .into_iter()
        .filter(|p| {
            if sel.iter().any(|s| s.id == p.id) {
                return false;
            }
            let (req, unknown) = pack_requested_features(x.g, p);
            unknown.is_empty() && req.is_subset_of(x.g.enabled_features)
        })
        .collect();
    if unselected.is_empty() {
        x.success(Text::key("commands.datapack.list.available.none"), false);
    } else {
        let links = unselected.iter().map(|p| chat_link(p, false)).collect();
        let msg = Text::tr("commands.datapack.list.available.success", vec![lit(unselected.len()), format_list(links)]);
        x.success(msg, false);
    }
    Ok(unselected.len() as i32)
}

fn list_enabled(x: &mut Ctx) -> CmdResult<i32> {
    let sel = selected(x.g);
    if sel.is_empty() {
        x.success(Text::key("commands.datapack.list.enabled.none"), false);
    } else {
        let links = sel.iter().map(|p| chat_link(p, true)).collect();
        let msg = Text::tr("commands.datapack.list.enabled.success", vec![lit(sel.len()), format_list(links)]);
        x.success(msg, false);
    }
    Ok(sel.len() as i32)
}

/// `datapack enable name [first|last|before existing|after existing]`.
fn enable(x: &mut Ctx) -> CmdResult<i32> {
    let s = names(x);
    let name = x.str("name")?.to_string();
    let pack = get_pack(x.g, &name, true)?;
    let mut sel = selected(x.g);
    let at = match s.get(3).copied() {
        Some("first") => 0,
        Some("last") => sel.len(),
        Some("before") => {
            let existing = x.str("existing")?.to_string();
            let ex = get_pack(x.g, &existing, false)?;
            sel.iter().position(|p| p.id == ex.id).unwrap_or(0)
        }
        Some("after") => {
            let existing = x.str("existing")?.to_string();
            let ex = get_pack(x.g, &existing, false)?;
            sel.iter().position(|p| p.id == ex.id).map_or(0, |i| i + 1)
        }
        // `Pack.Position.insert`: built-in packs go to the bottom, folders to the top
        _ => {
            if pack.built_in {
                0
            } else {
                sel.len()
            }
        }
    };
    sel.insert(at, pack.clone());
    x.success(Text::tr("commands.datapack.modify.enable", vec![chat_link(&pack, true)]), true);
    persist(x.g, &sel);
    super::function::reload_async(x.g);
    Ok(sel.len() as i32)
}

/// `datapack disable name`.
fn disable(x: &mut Ctx) -> CmdResult<i32> {
    let name = x.str("name")?.to_string();
    let pack = get_pack(x.g, &name, false)?;
    let mut sel = selected(x.g);
    sel.retain(|p| p.id != pack.id);
    x.success(Text::tr("commands.datapack.modify.disable", vec![chat_link(&pack, true)]), true);
    persist(x.g, &sel);
    super::function::reload_async(x.g);
    Ok(sel.len() as i32)
}

/// `datapack create <id> <description>`.
fn create(x: &mut Ctx) -> CmdResult<i32> {
    let id = x.str("id")?.to_string();
    let desc = x.component("description")?;
    if !valid_segment(&id) {
        return Err(CmdError::tr("commands.datapack.create.invalid_name", vec![lit(&id)]));
    }
    if !portable(&id) {
        return Err(CmdError::tr("commands.datapack.create.invalid_full_name", vec![lit(&id)]));
    }
    let pack_id = format!("file/{id}");
    if !x.g.cs.datapack.packs_cached {
        x.g.cs.datapack.available_packs = packs::available(&x.g.shared.config.world_dir);
        x.g.cs.datapack.selected_packs = packs::selected(&x.g.shared.config.world_dir, x.g.cs.world.primary_extras.data_packs.as_ref());
        x.g.cs.datapack.packs_cached = true;
    }
    let root = datapacks_dir(x.g);
    let dir = root.join(&id);
    if dir.exists() || x.g.cs.datapack.available_packs.iter().any(|p| p.id == pack_id) {
        return Err(CmdError::tr("commands.datapack.create.already_exists", vec![lit(&id)]));
    }
    let meta = serde_json::json!({
        "pack": { "description": desc_value(&desc), "min_format": DATA_FORMAT, "max_format": DATA_FORMAT }
    });
    let text = serde_json::to_string_pretty(&meta).map_err(|e| {
        CmdError::tr("commands.datapack.create.metadata_encode_failure", vec![lit(&id), Text::plain(e.to_string())])
    })?;
    if let Err(e) = (|| -> std::io::Result<()> {
        std::fs::create_dir_all(&root)?;
        std::fs::create_dir(&dir)?;
        std::fs::create_dir(dir.join("data"))?;
        std::fs::write(dir.join("pack.mcmeta"), text)
    })() {
        tracing::warn!("Failed to create pack at {}: {e}", dir.display());
        return Err(CmdError::tr("commands.datapack.create.io_failure", vec![lit(&id)]));
    }
    x.g.cs.datapack.available_packs.push(Pack {
        id: pack_id,
        title: Text::plain(id.clone()),
        desc,
        built_in: false,
        compatibility: crate::game::cmd::packs::PackCompatibility::Compatible,
        feature_pack: false,
    });
    x.g.cs.datapack.available_packs.sort_by(|a, b| a.id.cmp(&b.id));
    x.success(Text::tr("commands.datapack.create.success", vec![lit(&id)]), true);
    Ok(1)
}

/// `/reload`: schedules full off-tick reload of all functions, tags, loot tables,
/// predicates, item modifiers, providers, slot sources, advancements, recipes, and
/// dynamic registries, then broadcasts `C_UPDATE_TAGS` when ready.
fn reload_cmd(x: &mut Ctx) -> CmdResult<i32> {
    x.g.cs.datapack.packs_cached = false;
    let sel = selected(x.g);
    persist(x.g, &sel);
    let _ = crate::game::plugins::reload(x.g);
    x.success(Text::key("commands.reload.success"), true);
    super::function::reload_async(x.g);
    Ok(0)
}

/// `pack` value of the description: a plain string when the text has no
/// formatting, the component JSON otherwise.
fn desc_value(t: &Text) -> serde_json::Value {
    let v: serde_json::Value = serde_json::from_str(&t.to_json()).unwrap_or_else(|_| serde_json::Value::String(t.plain_string()));
    if let serde_json::Value::Object(m) = &v {
        if let (1, Some(serde_json::Value::String(s))) = (m.len(), m.get("text")) {
            return serde_json::Value::String(s.clone());
        }
    }
    v
}

/// `FileUtil.isValidPathSegment`: `[-._a-z0-9]+`, not `.` or `..`.
fn valid_segment(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && s.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '-' | '.' | '_'))
}

/// `FileUtil.isPathPartPortable`: no trailing dot, no Windows device names.
fn portable(s: &str) -> bool {
    if s.ends_with('.') {
        return false;
    }
    let upper = s.to_ascii_uppercase();
    let base = upper.split('.').next().unwrap_or("");
    const RESERVED: [&str; 19] = [
        "COM", "CLOCK$", "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4",
    ];
    !RESERVED.contains(&base)
}

/// Node names of the current stage (literals and arguments).
fn names(x: &Ctx) -> Vec<&'static str> {
    let tree = x.g.cmds.tree.clone();
    x.c.nodes.iter().map(|(id, _, _)| tree.node(*id).name).collect()
}
