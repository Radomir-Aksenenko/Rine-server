//! Vanilla 26.3 Brigadier-style command tab-completion (`SharedSuggestionProvider`,
//! `EntitySelectorParser.fillSuggestions`, `BlockStateParser.fillSuggestions`,
//! `ItemParser.fillSuggestions`, `SuggestionProviders`).
//!
//! Stateless over [`SuggestEnv`] so both `rine-command` tests and `rine-server`
//! can compute UTF-16 `Suggestions` ranges without depending on `Game`.

use crate::args::{ArgType, DynamicRegistries, ParseEnv};
use crate::tree::{Kind, Tree, ROOT};
use std::sync::Arc;

/// Snapshot of dynamic server state used for tab-completion.
pub struct SuggestEnv<'a> {
    pub players: &'a [&'a str],
    pub teams: &'a [&'a str],
    pub objectives: &'a [&'a str],
    pub bossbars: &'a [&'a str],
    pub functions: &'a [&'a str],
    pub tags: &'a [&'a str],
    pub datapacks: &'a [&'a str],
    pub recipes: &'a [&'a str],
    pub advancements: &'a [&'a str],
    pub storages: &'a [&'a str],
    pub stopwatches: &'a [&'a str],
    pub predicates: &'a [&'a str],
    pub loot_tables: &'a [&'a str],
    pub item_modifiers: &'a [&'a str],
    pub dialogs: &'a [&'a str],
    pub test_instances: &'a [&'a str],
    pub time_markers: &'a [&'a str],
    pub scheduled_timers: &'a [&'a str],
    pub random_sequences: &'a [&'a str],
    pub structure_templates: &'a [&'a str],
    pub banned_players: &'a [&'a str],
    pub banned_ips: &'a [&'a str],
    pub ops: &'a [&'a str],
    pub whitelisted: &'a [&'a str],
    pub advancement_criteria: &'a [&'a str],
    pub attr_modifiers: &'a [&'a str],
    pub target_block: Option<[i32; 3]>,
    pub pos: [f64; 3],
    pub level: u8,
    pub selectors_allowed: bool,
    pub dynamic: Option<Arc<DynamicRegistries>>,
    pub plugin_completer: Option<&'a dyn Fn(&str, &str) -> Vec<String>>,
}

impl Default for SuggestEnv<'_> {
    fn default() -> Self {
        Self {
            players: &[],
            teams: &[],
            objectives: &[],
            bossbars: &[],
            functions: &[],
            tags: &[],
            datapacks: &[],
            recipes: &[],
            advancements: &[],
            storages: &[],
            stopwatches: &[],
            predicates: &[],
            loot_tables: &[],
            item_modifiers: &[],
            dialogs: &[],
            test_instances: &[],
            time_markers: &[],
            scheduled_timers: &[],
            random_sequences: &[],
            structure_templates: &[],
            banned_players: &[],
            banned_ips: &[],
            ops: &[],
            whitelisted: &[],
            advancement_criteria: &[],
            attr_modifiers: &[],
            target_block: None,
            pos: [0.0, 64.0, 0.0],
            level: 0,
            selectors_allowed: false,
            dynamic: None,
            plugin_completer: None,
        }
    }
}

/// Vanilla `Suggestions` wire range (UTF-16 code units) and sorted matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestOut {
    pub start: i32,
    pub length: i32,
    pub matches: Vec<String>,
}

const SELECTORS: &[&str] = &["@a", "@e", "@n", "@p", "@r", "@s"];
const PLAYER_SELECTORS: &[&str] = &["@a", "@p", "@r", "@s"];
const GAMEMODES: &[&str] = &["adventure", "creative", "spectator", "survival"];
/// Vanilla 26.3 `Timelines.OVERWORLD_DAY` command-visible `ClockTimeMarkers` (`showInCommands = true`).
pub const OVERWORLD_TIME_MARKERS: &[&str] = &["minecraft:day", "minecraft:noon", "minecraft:night", "minecraft:midnight"];
/// Vanilla 26.3 `TickCommand` suggestions.
const TICK_RATE_SUGGEST: &[&str] = &["20"];
const TICK_STEP_SUGGEST: &[&str] = &["1t", "1s"];
const TICK_SPRINT_SUGGEST: &[&str] = &["60s", "1d", "3d"];
/// Vanilla 26.3 `ChatFormatting` colors for `ColorArgument` / `TeamColor` (16 colors, no `reset`).
const TEAM_COLORS: &[&str] = &[
    "aqua",
    "black",
    "blue",
    "dark_aqua",
    "dark_blue",
    "dark_gray",
    "dark_green",
    "dark_purple",
    "dark_red",
    "gold",
    "gray",
    "green",
    "light_purple",
    "red",
    "white",
    "yellow",
];
const SCORE_SLOTS: &[&str] = &[
    "below_name",
    "list",
    "sidebar",
    "sidebar.team.aqua",
    "sidebar.team.black",
    "sidebar.team.blue",
    "sidebar.team.dark_aqua",
    "sidebar.team.dark_blue",
    "sidebar.team.dark_gray",
    "sidebar.team.dark_green",
    "sidebar.team.dark_purple",
    "sidebar.team.dark_red",
    "sidebar.team.gold",
    "sidebar.team.gray",
    "sidebar.team.green",
    "sidebar.team.light_purple",
    "sidebar.team.red",
    "sidebar.team.white",
    "sidebar.team.yellow",
];
const SELECTOR_OPTIONS: &[&str] = &[
    "advancements=",
    "distance=",
    "dx=",
    "dy=",
    "dz=",
    "gamemode=",
    "level=",
    "limit=",
    "name=",
    "nbt=",
    "predicate=",
    "scores=",
    "sort=",
    "tag=",
    "team=",
    "type=",
    "x=",
    "x_rotation=",
    "y=",
    "y_rotation=",
    "z=",
];
const SELECTOR_SORTS: &[&str] = &["arbitrary", "furthest", "nearest", "random"];
const NBT_PATH_ROOTS: &[&str] = &[
    "Air",
    "ArmorItems",
    "Attributes",
    "CustomName",
    "Fire",
    "FoodLevel",
    "HandItems",
    "Health",
    "Inventory",
    "Items",
    "Motion",
    "NoAI",
    "NoGravity",
    "OnGround",
    "Pos",
    "Rotation",
    "SelectedItem",
    "Silent",
    "Tags",
    "UUID",
    "active_effects",
    "equipment",
];
const TRANSIENT_COMPONENTS: &[&str] = &[
    "minecraft:creative_slot_lock",
    "minecraft:additional_trade_cost",
    "minecraft:map_post_processing",
];

#[inline]
fn utf16_len(s: &str) -> i32 {
    s.encode_utf16().count() as i32
}

#[inline]
fn matches_prefix(candidate: &str, prefix_lc: &str) -> bool {
    if prefix_lc.is_empty() {
        return true;
    }
    let cand_lc = candidate.to_ascii_lowercase();
    if cand_lc.starts_with(prefix_lc) {
        return true;
    }
    if let Some(short) = cand_lc.strip_prefix("minecraft:") {
        if short.starts_with(prefix_lc) {
            return true;
        }
    }
    if let Some(p_tag) = prefix_lc.strip_prefix('#') {
        if let Some(c_tag) = cand_lc.strip_prefix('#') {
            if c_tag.starts_with(p_tag) {
                return true;
            }
            if let Some(short) = c_tag.strip_prefix("minecraft:") {
                if short.starts_with(p_tag) {
                    return true;
                }
            }
        }
    }
    false
}

/// Computes vanilla Brigadier-style tab suggestions for `command` (with or without leading `/`).
pub fn complete(tree: &Tree, command: &str, env: &SuggestEnv<'_>) -> SuggestOut {
    let (body, slash_bytes) = match command.strip_prefix('/') {
        Some(rest) => (rest, 1usize),
        None => (command, 0usize),
    };

    let mut parse_env = ParseEnv::with_permissions(env.level, env.selectors_allowed || env.level >= 2);
    if let Some(dyn_regs) = &env.dynamic {
        parse_env = parse_env.with_dynamic(Arc::clone(dyn_regs));
    }
    let res = crate::parse(tree, body, &parse_env);
    let mut ctx = &res.context;
    let mut ctx_root = ROOT;
    while let Some(child) = &ctx.child {
        if let Some(last_id) = ctx.last {
            ctx_root = tree.node(last_id).redirect.unwrap_or(ROOT);
        }
        ctx = child;
    }

    let trailing_space = body.ends_with(' ');
    let (parent_id, token_start_body) = if trailing_space {
        let last_id = ctx.last.unwrap_or(ctx_root);
        let target = tree.node(last_id).redirect.unwrap_or(last_id);
        (target, body.len())
    } else if res.reader.can_read() {
        let last_id = ctx.last.unwrap_or(ctx_root);
        let target = tree.node(last_id).redirect.unwrap_or(last_id);
        let mut start = res.reader.cursor;
        if start < body.len() && body.as_bytes()[start] == b' ' {
            start += 1;
        }
        (target, start)
    } else if let Some(&(_last_id, tok_start, _tok_end)) = ctx.nodes.last() {
        let prev_parent = if ctx.nodes.len() >= 2 {
            let p = ctx.nodes[ctx.nodes.len() - 2].0;
            tree.node(p).redirect.unwrap_or(p)
        } else {
            ctx_root
        };
        (prev_parent, tok_start)
    } else {
        (ctx_root, body.len())
    };

    let prefix = body.get(token_start_body..).unwrap_or("");
    let prefix_lc = prefix.to_ascii_lowercase();
    let parent = tree.node(parent_id);

    let mut out: Vec<String> = Vec::new();
    let mut sub_offset: usize = 0;

    for &cid in &parent.children {
        let child = tree.node(cid);
        if !child.enabled || child.level > env.level {
            continue;
        }
        match child.kind {
            Kind::Literal => {
                if matches_prefix(child.name, &prefix_lc) {
                    out.push(child.name.to_string());
                }
            }
            Kind::Argument => {
                if let Some((off, items)) = suggest_subtoken(child.arg.as_ref(), prefix, env) {
                    sub_offset = off;
                    out.extend(items);
                    continue;
                }
                if child.suggest == Some("minecraft:ask_server") {
                    if let Some(completer) = env.plugin_completer {
                        let root_word = body.split_whitespace().next().unwrap_or("");
                        let plugin_items = completer(root_word, body);
                        if !plugin_items.is_empty() {
                            push_matching(plugin_items.iter().map(String::as_str), &prefix_lc, &mut out, 64);
                        }
                    }
                }
                suggest_arg(child.path, child.name, child.suggest, child.arg.as_ref(), &prefix_lc, env, &mut out);
            }
            Kind::Root => {}
        }
    }

    out.sort_unstable_by(|a, b| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()).then_with(|| a.cmp(b)));
    out.dedup();
    if out.len() > 128 {
        out.truncate(128);
    }

    let replace_start_body = (token_start_body + sub_offset).min(body.len());
    let replace_slice = body.get(replace_start_body..).unwrap_or("");
    let start_utf16 = utf16_len(&command[..slash_bytes + replace_start_body]);
    let length_utf16 = utf16_len(replace_slice);
    SuggestOut { start: start_utf16, length: length_utf16, matches: out }
}

/// Handles intra-token bracket completions (`@e[...]`, `oak_stairs[...]`, `diamond_sword[...]`,
/// and nested NBT paths `a.b`). Returns `(byte_offset_within_prefix, suggestions)`.
fn suggest_subtoken(arg: Option<&ArgType>, prefix: &str, env: &SuggestEnv<'_>) -> Option<(usize, Vec<String>)> {
    let arg = arg?;
    match arg {
        ArgType::Entity { .. } | ArgType::GameProfile | ArgType::ScoreHolder { .. } => {
            if (env.selectors_allowed || env.level >= 2) && prefix.starts_with('@') && prefix.contains('[') {
                return suggest_selector_options(prefix, env);
            }
            None
        }
        ArgType::BlockState | ArgType::BlockPredicate => {
            if prefix.contains('[') {
                return suggest_block_properties(prefix);
            }
            None
        }
        ArgType::ItemStack | ArgType::ItemPredicate => {
            let is_pred = matches!(arg, ArgType::ItemPredicate);
            if prefix.contains('[') {
                return suggest_item_components(prefix, is_pred);
            }
            None
        }
        ArgType::NbtPath => suggest_nbt_path(prefix),
        _ => None,
    }
}

/// Completes selector option keys and values inside `@e[key=val,...]`.
fn suggest_selector_options(prefix: &str, env: &SuggestEnv<'_>) -> Option<(usize, Vec<String>)> {
    let open = prefix.find('[')?;
    let inside = &prefix[open + 1..];
    // Find start of current option segment (after last unnested comma).
    let mut depth = 0i32;
    let mut seg_start_in_inside = 0usize;
    for (i, ch) in inside.char_indices() {
        match ch {
            '{' | '[' => depth += 1,
            '}' | ']' => depth = (depth - 1).max(0),
            ',' if depth == 0 => seg_start_in_inside = i + 1,
            _ => {}
        }
    }
    let seg = &inside[seg_start_in_inside..];
    let seg_trimmed_start = seg.len() - seg.trim_start().len();
    let seg_clean = &seg[seg_trimmed_start..];
    let abs_seg_start = open + 1 + seg_start_in_inside + seg_trimmed_start;

    if let Some(eq_idx) = seg_clean.find('=') {
        let key = seg_clean[..eq_idx].trim();
        let val_raw = &seg_clean[eq_idx + 1..];
        let (neg_off, val_body) = match val_raw.strip_prefix('!') {
            Some(rest) => (1usize, rest),
            None => (0usize, val_raw),
        };
        let val_lc = val_body.to_ascii_lowercase();
        let val_start = abs_seg_start + eq_idx + 1 + neg_off;
        let mut out = Vec::new();
        match key {
            "type" => {
                if val_raw.is_empty() {
                    out.push("!".to_string());
                }
                if let Some(reg) = rine_data::get().registries.find("minecraft:entity_type") {
                    push_matching(reg.entries.iter().map(String::as_str), &val_lc, &mut out, 64);
                }
                push_registry_tags("minecraft:entity_type", &val_lc, env, &mut out, 32);
            }
            "sort" => push_matching(SELECTOR_SORTS.iter().copied(), &val_lc, &mut out, 8),
            "gamemode" => {
                if val_raw.is_empty() {
                    out.push("!".to_string());
                }
                push_matching(GAMEMODES.iter().copied(), &val_lc, &mut out, 8);
            }
            "team" => {
                if val_raw.is_empty() {
                    out.push("!".to_string());
                }
                push_matching(env.teams.iter().copied(), &val_lc, &mut out, 64);
            }
            "tag" => {
                if val_raw.is_empty() {
                    out.push("!".to_string());
                }
                push_matching(env.tags.iter().copied(), &val_lc, &mut out, 64);
            }
            "predicate" => {
                if val_raw.is_empty() {
                    out.push("!".to_string());
                }
                push_matching(env.predicates.iter().copied(), &val_lc, &mut out, 64);
            }
            "name" => {
                if val_raw.is_empty() {
                    out.push("!".to_string());
                }
                push_matching(env.players.iter().copied(), &val_lc, &mut out, 64);
            }
            "advancements" => {
                if let Some(inner) = val_raw.strip_prefix('{') {
                    let sub_off = inner.rfind(',').map_or(0, |i| i + 1);
                    let adv_pref = inner[sub_off..].trim_start().to_ascii_lowercase();
                    push_matching(env.advancements.iter().copied(), &adv_pref, &mut out, 64);
                    return Some((abs_seg_start + eq_idx + 2 + sub_off, out));
                }
                out.push("{".to_string());
            }
            _ => {}
        }
        Some((val_start, out))
    } else {
        let key_lc = seg_clean.to_ascii_lowercase();
        let mut out = Vec::new();
        push_matching(SELECTOR_OPTIONS.iter().copied(), &key_lc, &mut out, 32);
        Some((abs_seg_start, out))
    }
}

/// Completes block state property names and allowed values inside `block_id[prop=val,...]`.
fn suggest_block_properties(prefix: &str) -> Option<(usize, Vec<String>)> {
    let open = prefix.find('[')?;
    let block_raw = prefix[..open].trim();
    let block_id = block_raw.strip_prefix("minecraft:").unwrap_or(block_raw);
    let blk = rine_data::get().blocks.block(block_id)?;
    let inside = &prefix[open + 1..];
    let seg_start = inside.rfind(',').map_or(0, |i| i + 1);
    let seg = &inside[seg_start..];
    let trim_off = seg.len() - seg.trim_start().len();
    let seg_clean = &seg[trim_off..];
    let abs_seg = open + 1 + seg_start + trim_off;

    if let Some(eq_idx) = seg_clean.find('=') {
        let prop_name = seg_clean[..eq_idx].trim();
        let val_lc = seg_clean[eq_idx + 1..].trim_start().to_ascii_lowercase();
        let mut out = Vec::new();
        if let Some(prop) = blk.props.iter().find(|p| p.name == prop_name) {
            push_matching(prop.values.iter().map(String::as_str), &val_lc, &mut out, 32);
        }
        Some((abs_seg + eq_idx + 1, out))
    } else {
        let key_lc = seg_clean.to_ascii_lowercase();
        let mut out = Vec::new();
        for prop in &blk.props {
            let cand = format!("{}=", prop.name);
            if matches_prefix(&cand, &key_lc) {
                out.push(cand);
            }
        }
        Some((abs_seg, out))
    }
}

/// Completes data component / predicate keys inside `item_id[comp=...,!comp]`.
fn suggest_item_components(prefix: &str, is_predicate: bool) -> Option<(usize, Vec<String>)> {
    let open = prefix.find('[')?;
    let inside = &prefix[open + 1..];
    let mut depth = 0i32;
    let mut seg_start = 0usize;
    for (i, ch) in inside.char_indices() {
        match ch {
            '{' | '[' => depth += 1,
            '}' | ']' => depth = (depth - 1).max(0),
            ',' | '|' if depth == 0 => seg_start = i + 1,
            _ => {}
        }
    }
    let seg = &inside[seg_start..];
    let trim_off = seg.len() - seg.trim_start().len();
    let seg_clean = &seg[trim_off..];
    if seg_clean.contains('=') || seg_clean.contains('~') {
        return None;
    }
    let (bang_off, key_body) = match seg_clean.strip_prefix('!') {
        Some(rest) => (1usize, rest),
        None => (0usize, seg_clean),
    };
    let key_lc = key_body.to_ascii_lowercase();
    let mut out = Vec::new();
    if let Some(reg) = rine_data::get().registries.find("minecraft:data_component_type") {
        for entry in &reg.entries {
            if !is_predicate && TRANSIENT_COMPONENTS.contains(&entry.as_str()) {
                continue;
            }
            if matches_prefix(entry, &key_lc) {
                out.push(entry.clone());
            }
        }
    }
    if is_predicate {
        if let Some(reg) = rine_data::get().registries.find("minecraft:data_component_predicate_type") {
            push_matching(reg.entries.iter().map(String::as_str), &key_lc, &mut out, 64);
        }
    }
    Some((open + 1 + seg_start + trim_off + bang_off, out))
}

fn suggest_nbt_path(prefix: &str) -> Option<(usize, Vec<String>)> {
    if prefix.contains('.') {
        let dot = prefix.rfind('.')?;
        let leaf_lc = prefix[dot + 1..].to_ascii_lowercase();
        let mut out = Vec::new();
        push_matching(NBT_PATH_ROOTS.iter().copied(), &leaf_lc, &mut out, 32);
        return Some((dot + 1, out));
    }
    let pref_lc = prefix.to_ascii_lowercase();
    let mut out = Vec::new();
    push_matching(NBT_PATH_ROOTS.iter().copied(), &pref_lc, &mut out, 32);
    Some((0, out))
}

fn push_matching(iter: impl IntoIterator<Item = impl AsRef<str>>, prefix_lc: &str, out: &mut Vec<String>, cap: usize) {
    let mut added = 0usize;
    for item in iter {
        let s = item.as_ref();
        if matches_prefix(s, prefix_lc) {
            out.push(s.to_string());
            added += 1;
            if added >= cap {
                break;
            }
        }
    }
}

fn push_registry_entries(registry: &str, prefix_lc: &str, env: &SuggestEnv<'_>, out: &mut Vec<String>, cap: usize) {
    if let Some(reg) = rine_data::get().registries.find(registry) {
        push_matching(reg.entries.iter().map(String::as_str), prefix_lc, out, cap);
    }
    if let Some(dyn_regs) = &env.dynamic {
        if let Some(entries) = dyn_regs.entries.get(registry) {
            push_matching(entries.iter().map(String::as_str), prefix_lc, out, cap);
        }
    }
}

fn push_registry_tags(registry: &str, prefix_lc: &str, env: &SuggestEnv<'_>, out: &mut Vec<String>, cap: usize) {
    let mut added = 0usize;
    if let Some(tag_map) = rine_data::get().registries.tags.get(registry) {
        for tag in tag_map.keys() {
            let cand = format!("#{tag}");
            if matches_prefix(&cand, prefix_lc) {
                out.push(cand);
                added += 1;
                if added >= cap {
                    return;
                }
            }
        }
    }
    if let Some(dyn_regs) = &env.dynamic {
        if let Some(tags) = dyn_regs.tags.get(registry) {
            for tag in tags {
                let cand = format!("#{tag}");
                if matches_prefix(&cand, prefix_lc) {
                    out.push(cand);
                    added += 1;
                    if added >= cap {
                        return;
                    }
                }
            }
        }
    }
}

fn suggest_arg(
    path: &str,
    name: &str,
    suggest_id: Option<&str>,
    arg: Option<&ArgType>,
    prefix_lc: &str,
    env: &SuggestEnv<'_>,
    out: &mut Vec<String>,
) {
    let Some(arg) = arg else { return };
    let can_select = env.selectors_allowed || env.level >= 2;

    match arg {
        ArgType::Entity { players, .. } => {
            push_matching(env.players.iter().copied(), prefix_lc, out, 64);
            if can_select && (prefix_lc.is_empty() || prefix_lc.starts_with('@')) {
                let sels = if *players { PLAYER_SELECTORS } else { SELECTORS };
                push_matching(sels.iter().copied(), prefix_lc, out, 8);
            }
        }
        ArgType::GameProfile => {
            match path {
                "pardon targets" => push_matching(env.banned_players.iter().copied(), prefix_lc, out, 64),
                "deop targets" => push_matching(env.ops.iter().copied(), prefix_lc, out, 64),
                "whitelist remove targets" => push_matching(env.whitelisted.iter().copied(), prefix_lc, out, 64),
                "op targets" => {
                    push_matching(
                        env.players.iter().copied().filter(|pl| !env.ops.iter().any(|o| o.eq_ignore_ascii_case(pl))),
                        prefix_lc,
                        out,
                        64,
                    );
                }
                "whitelist add targets" => {
                    push_matching(
                        env.players.iter().copied().filter(|pl| !env.whitelisted.iter().any(|w| w.eq_ignore_ascii_case(pl))),
                        prefix_lc,
                        out,
                        64,
                    );
                }
                _ => {
                    push_matching(env.players.iter().copied(), prefix_lc, out, 64);
                    if can_select && (prefix_lc.is_empty() || prefix_lc.starts_with('@')) {
                        push_matching(PLAYER_SELECTORS.iter().copied(), prefix_lc, out, 8);
                    }
                }
            }
        }
        ArgType::ScoreHolder { .. } => {
            push_matching(env.players.iter().copied(), prefix_lc, out, 64);
            if can_select && (prefix_lc.is_empty() || prefix_lc.starts_with('@')) {
                push_matching(SELECTORS.iter().copied(), prefix_lc, out, 8);
            }
        }
        ArgType::Team => push_matching(env.teams.iter().copied(), prefix_lc, out, 64),
        ArgType::Objective => push_matching(env.objectives.iter().copied(), prefix_lc, out, 64),
        ArgType::Function => push_matching(env.functions.iter().copied(), prefix_lc, out, 64),
        ArgType::ResourceLocation => {
            if name == "timemarker" {
                let markers = if env.time_markers.is_empty() { OVERWORLD_TIME_MARKERS } else { env.time_markers };
                push_matching(markers.iter().copied(), prefix_lc, out, 32);
            } else if path.starts_with("schedule clear") {
                push_matching(env.scheduled_timers.iter().copied(), prefix_lc, out, 64);
            } else if path.starts_with("attribute ") && name == "id" {
                push_matching(env.attr_modifiers.iter().copied(), prefix_lc, out, 64);
            } else if path.starts_with("place template") {
                push_matching(env.structure_templates.iter().copied(), prefix_lc, out, 64);
            } else if path.starts_with("random ") && name == "sequence" {
                push_matching(env.random_sequences.iter().copied(), prefix_lc, out, 64);
            } else if path.contains("bossbar") {
                push_matching(env.bossbars.iter().copied(), prefix_lc, out, 64);
            } else if path.contains("function") {
                push_matching(env.functions.iter().copied(), prefix_lc, out, 64);
            } else if path.contains("storage") {
                push_matching(env.storages.iter().copied(), prefix_lc, out, 64);
            } else if path.contains("stopwatch") {
                push_matching(env.stopwatches.iter().copied(), prefix_lc, out, 64);
            } else if path.contains("advancement") {
                push_matching(env.advancements.iter().copied(), prefix_lc, out, 64);
            } else if path.contains("recipe") {
                push_matching(env.recipes.iter().copied(), prefix_lc, out, 64);
            } else if path.contains("predicate") {
                push_matching(env.predicates.iter().copied(), prefix_lc, out, 64);
            } else if path.contains("loot") {
                push_matching(env.loot_tables.iter().copied(), prefix_lc, out, 64);
            } else if path.contains("sound") || suggest_id == Some("minecraft:available_sounds") {
                push_registry_entries("minecraft:sound_event", prefix_lc, env, out, 64);
            } else if suggest_id == Some("minecraft:post_effects") {
                push_registry_entries("minecraft:post_effect", prefix_lc, env, out, 64);
            }
        }
        ArgType::String(_) => {
            if path.starts_with("tag ") && name == "name" {
                push_matching(env.tags.iter().copied(), prefix_lc, out, 64);
            } else if path.starts_with("datapack ") && (name == "name" || name == "existing") {
                push_matching(env.datapacks.iter().copied(), prefix_lc, out, 64);
            } else if path == "pardon-ip target" {
                push_matching(env.banned_ips.iter().copied(), prefix_lc, out, 64);
            } else if path.starts_with("advancement ") && name == "criterion" {
                push_matching(env.advancement_criteria.iter().copied(), prefix_lc, out, 64);
            }
        }
        ArgType::Float { .. } => {
            if path == "tick rate rate" {
                push_matching(TICK_RATE_SUGGEST.iter().copied(), prefix_lc, out, 4);
            }
        }
        ArgType::Time { .. } => {
            if path == "tick step time" {
                push_matching(TICK_STEP_SUGGEST.iter().copied(), prefix_lc, out, 4);
            } else if path == "tick sprint time" {
                push_matching(TICK_SPRINT_SUGGEST.iter().copied(), prefix_lc, out, 4);
            }
        }
        ArgType::GameMode => push_matching(GAMEMODES.iter().copied(), prefix_lc, out, 8),
        ArgType::Bool => push_matching(["false", "true"].into_iter(), prefix_lc, out, 4),
        ArgType::TeamColor => push_matching(TEAM_COLORS.iter().copied(), prefix_lc, out, 16),
        ArgType::ScoreboardSlot => push_matching(SCORE_SLOTS.iter().copied(), prefix_lc, out, 24),
        ArgType::BlockPos | ArgType::Vec3 => {
            if prefix_lc.is_empty() {
                if let Some([tx, ty, tz]) = env.target_block {
                    out.push(format!("{tx} {ty} {tz}"));
                } else {
                    let (bx, by, bz) = (env.pos[0].floor() as i32, env.pos[1].floor() as i32, env.pos[2].floor() as i32);
                    out.push(format!("{bx} {by} {bz}"));
                }
                out.push("~ ~ ~".to_string());
            }
        }
        ArgType::ColumnPos | ArgType::Vec2 => {
            if prefix_lc.is_empty() {
                if let Some([tx, _, tz]) = env.target_block {
                    out.push(format!("{tx} {tz}"));
                }
                out.push("~ ~".to_string());
            }
        }
        ArgType::Resource { registry } | ArgType::ResourceKey { registry } => {
            suggest_named_registry(registry, prefix_lc, env, out);
        }
        ArgType::ResourceSelector { registry } => {
            suggest_named_registry(registry, prefix_lc, env, out);
        }
        ArgType::ResourceOrTag { registry } | ArgType::ResourceOrTagKey { registry } => {
            push_registry_entries(registry, prefix_lc, env, out, 64);
            push_registry_tags(registry, prefix_lc, env, out, 64);
        }
        ArgType::LootTable => {
            push_matching(env.loot_tables.iter().copied(), prefix_lc, out, 64);
            push_registry_entries("minecraft:loot_table", prefix_lc, env, out, 64);
        }
        ArgType::LootPredicate => {
            push_matching(env.predicates.iter().copied(), prefix_lc, out, 64);
            push_registry_entries("minecraft:predicate", prefix_lc, env, out, 64);
        }
        ArgType::LootModifier => {
            push_matching(env.item_modifiers.iter().copied(), prefix_lc, out, 64);
            push_registry_entries("minecraft:item_modifier", prefix_lc, env, out, 64);
        }
        ArgType::Dialog => {
            push_matching(env.dialogs.iter().copied(), prefix_lc, out, 64);
            push_registry_entries("minecraft:dialog", prefix_lc, env, out, 64);
        }
        ArgType::ItemStack => {
            push_registry_entries("minecraft:item", prefix_lc, env, out, 64);
        }
        ArgType::ItemPredicate => {
            push_registry_entries("minecraft:item", prefix_lc, env, out, 64);
            push_registry_tags("minecraft:item", prefix_lc, env, out, 64);
        }
        ArgType::BlockState => {
            push_registry_entries("minecraft:block", prefix_lc, env, out, 64);
        }
        ArgType::BlockPredicate => {
            push_registry_entries("minecraft:block", prefix_lc, env, out, 64);
            push_registry_tags("minecraft:block", prefix_lc, env, out, 64);
        }
        _ => {}
    }
}

fn suggest_named_registry(registry: &str, prefix_lc: &str, env: &SuggestEnv<'_>, out: &mut Vec<String>) {
    match registry {
        "minecraft:recipe" => push_matching(env.recipes.iter().copied(), prefix_lc, out, 64),
        "minecraft:advancement" => push_matching(env.advancements.iter().copied(), prefix_lc, out, 64),
        "minecraft:test_instance" => {
            push_matching(env.test_instances.iter().copied(), prefix_lc, out, 64);
            push_registry_entries(registry, prefix_lc, env, out, 64);
        }
        _ => push_registry_entries(registry, prefix_lc, env, out, 64),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_completion_covers_selectors_blocks_items_tags_and_dynamic_registries() {
        rine_data::init();
        let tree = Tree::vanilla();
        let mut dyn_regs = DynamicRegistries::default();
        dyn_regs.tags.entry("minecraft:block".into()).or_default().insert("custom:special_blocks".into());
        let env = SuggestEnv {
            players: &["Alice", "Alex", "Bob"],
            teams: &["red", "blue"],
            objectives: &["kills", "deaths"],
            bossbars: &["minecraft:raid"],
            functions: &["minecraft:tick", "#minecraft:load"],
            tags: &["vip"],
            datapacks: &["vanilla", "file/my_pack.zip"],
            recipes: &["minecraft:oak_planks"],
            advancements: &["minecraft:story/root"],
            storages: &["demo:state"],
            stopwatches: &["demo:lap"],
            predicates: &["demo:is_rain"],
            loot_tables: &["minecraft:chests/simple_dungeon"],
            item_modifiers: &["demo:boost"],
            dialogs: &["demo:welcome"],
            test_instances: &["minecraft:always_pass"],
            time_markers: OVERWORLD_TIME_MARKERS,
            scheduled_timers: &["demo:loop_fn"],
            random_sequences: &["demo:loot_roll"],
            structure_templates: &["minecraft:village/plains/houses/plains_small_house_1"],
            banned_players: &["Griefer"],
            banned_ips: &["10.0.0.9"],
            ops: &["Alice"],
            whitelisted: &["Alice", "Bob"],
            advancement_criteria: &["crafting_table"],
            attr_modifiers: &["demo:speed_boost"],
            target_block: Some([12, 65, -4]),
            pos: [0.0, 64.0, 0.0],
            level: 4,
            selectors_allowed: true,
            dynamic: Some(Arc::new(dyn_regs)),
            plugin_completer: None,
        };

        // 1. Selector options and values inside `@e[...]`
        let s1 = complete(&tree, "/execute as @e[ty", &env);
        assert!(s1.matches.contains(&"type=".to_string()), "got {:?}", s1.matches);
        let s2 = complete(&tree, "/execute as @e[type=zomb", &env);
        assert!(s2.matches.iter().any(|m| m.contains("zombie")), "got {:?}", s2.matches);
        let s3 = complete(&tree, "/execute as @e[sort=", &env);
        assert_eq!(s3.matches, vec!["arbitrary", "furthest", "nearest", "random"]);

        // 2. Block state properties and values inside `oak_stairs[...]`
        let b1 = complete(&tree, "/setblock ~ ~ ~ oak_stairs[fa", &env);
        assert!(b1.matches.contains(&"facing=".to_string()), "got {:?}", b1.matches);
        let b2 = complete(&tree, "/setblock ~ ~ ~ oak_stairs[facing=", &env);
        assert_eq!(b2.matches, vec!["east", "north", "south", "west"]);

        // 3. Item components inside `diamond_sword[...]` (no transient components!)
        let i1 = complete(&tree, "/give @s diamond_sword[dam", &env);
        assert!(i1.matches.iter().any(|m| m.contains("damage")), "got {:?}", i1.matches);
        let i_trans = complete(&tree, "/give @s diamond_sword[creative_slot", &env);
        assert!(i_trans.matches.is_empty(), "transient component must not be suggested");

        // 4. Dynamic `#tag` completion for BlockPredicate
        let t1 = complete(&tree, "/execute if block ~ ~ ~ #custom:", &env);
        assert!(t1.matches.contains(&"#custom:special_blocks".to_string()), "got {:?}", t1.matches);

        // 5. Datapacks, storages, recipes, advancements, stopwatches, target_block coords
        assert!(complete(&tree, "/datapack enable ", &env).matches.contains(&"file/my_pack.zip".to_string()));
        assert!(complete(&tree, "/datapack enable file/my_pack.zip after ", &env).matches.contains(&"vanilla".to_string()));
        assert!(complete(&tree, "/data get storage ", &env).matches.contains(&"demo:state".to_string()));
        assert!(complete(&tree, "/recipe give @s ", &env).matches.contains(&"minecraft:oak_planks".to_string()));

        // 6. Vanilla 26.3 `/time set` timemarkers, `/tick`, `/schedule clear`, `/place template`, `/random`, admin & criteria/modifiers
        let tm_all = complete(&tree, "/time set ", &env);
        assert_eq!(tm_all.matches, vec!["minecraft:day", "minecraft:midnight", "minecraft:night", "minecraft:noon"]);
        let tm_day = complete(&tree, "/time set d", &env);
        assert_eq!(tm_day.matches, vec!["minecraft:day"]);
        assert_eq!(complete(&tree, "/time of minecraft:overworld set n", &env).matches, vec!["minecraft:night", "minecraft:noon"]);
        assert_eq!(complete(&tree, "/tick rate ", &env).matches, vec!["20"]);
        assert!(complete(&tree, "/tick step ", &env).matches.contains(&"1t".to_string()));
        assert!(complete(&tree, "/tick sprint ", &env).matches.contains(&"60s".to_string()));
        assert_eq!(complete(&tree, "/schedule clear ", &env).matches, vec!["demo:loop_fn"]);
        assert_eq!(complete(&tree, "/place template ", &env).matches, vec!["minecraft:village/plains/houses/plains_small_house_1"]);
        assert_eq!(complete(&tree, "/random value 1..5 ", &env).matches, vec!["demo:loot_roll"]);
        assert_eq!(complete(&tree, "/pardon ", &env).matches, vec!["Griefer"]);
        assert_eq!(complete(&tree, "/pardon-ip ", &env).matches, vec!["10.0.0.9"]);
        assert_eq!(complete(&tree, "/deop ", &env).matches, vec!["Alice"]);
        assert_eq!(complete(&tree, "/op ", &env).matches, vec!["Alex", "Bob"]);
        assert_eq!(complete(&tree, "/whitelist add ", &env).matches, vec!["Alex"]);
        assert_eq!(complete(&tree, "/whitelist remove ", &env).matches, vec!["Alice", "Bob"]);
        assert_eq!(complete(&tree, "/advancement grant Alice only minecraft:story/root ", &env).matches, vec!["crafting_table"]);
        assert_eq!(complete(&tree, "/attribute Alice minecraft:max_health modifier remove ", &env).matches, vec!["demo:speed_boost"]);
        assert!(complete(&tree, "/advancement grant @s only ", &env).matches.contains(&"minecraft:story/root".to_string()));
        assert!(complete(&tree, "/stopwatch query ", &env).matches.contains(&"demo:lap".to_string()));
        assert!(complete(&tree, "/setblock ", &env).matches.contains(&"12 65 -4".to_string()));

        // 6. TeamColor itself has 16 colors and NO `reset` (sibling literal `reset` comes from tree.json where valid)
        let c1 = complete(&tree, "/waypoint modify @s color ", &env);
        assert!(c1.matches.contains(&"red".to_string()));
        assert!(c1.matches.contains(&"hex".to_string()));
        let mut color_only = Vec::new();
        suggest_arg("team modify team color value", "value", None, Some(&ArgType::TeamColor), "", &env, &mut color_only);
        assert_eq!(color_only.len(), 16);
        assert!(!color_only.contains(&"reset".to_string()));
    }
}
