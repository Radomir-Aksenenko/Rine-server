//! Server-side command tab completion (`S_COMMAND_SUGGESTION` -> `C_COMMAND_SUGGESTIONS`).
//!
//! Stateless over `SuggestEnv` so completion runs cleanly without depending on `Game`.

use rine_command::args::{ArgType, ParseEnv};
use rine_command::tree::{Kind, Tree, ROOT};

/// Narrow snapshot of dynamic server names used for tab completion.
pub struct SuggestEnv<'a> {
    pub players: &'a [&'a str],
    pub teams: &'a [&'a str],
    pub objectives: &'a [&'a str],
    pub bossbars: &'a [&'a str],
    pub functions: &'a [&'a str],
    pub tags: &'a [&'a str],
    pub pos: [f64; 3],
    pub level: u8,
}

/// Vanilla `Suggestions` wire range (UTF-16 code units) and sorted matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestOut {
    pub start: i32,
    pub length: i32,
    pub matches: Vec<String>,
}

const SELECTORS: &[&str] = &["@a", "@e", "@n", "@p", "@r", "@s"];
const GAMEMODES: &[&str] = &["adventure", "creative", "spectator", "survival"];
const COLORS: &[&str] = &[
    "aqua", "black", "blue", "dark_aqua", "dark_blue", "dark_gray", "dark_green", "dark_purple",
    "dark_red", "gold", "gray", "green", "light_purple", "red", "reset", "white", "yellow",
];
const SCORE_SLOTS: &[&str] = &["below_name", "list", "sidebar"];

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
    false
}

/// Computes vanilla Brigadier-style tab suggestions for `command` (with or without leading `/`).
pub fn complete(tree: &Tree, command: &str, env: &SuggestEnv<'_>) -> SuggestOut {
    let (body, slash_bytes) = match command.strip_prefix('/') {
        Some(rest) => (rest, 1usize),
        None => (command, 0usize),
    };

    let res = rine_command::parse(tree, body, &ParseEnv::new(env.level));
    let mut ctx = &res.context;
    let mut ctx_root = ROOT;
    while let Some(child) = &ctx.child {
        if let Some(last_id) = ctx.last {
            ctx_root = tree.node(last_id).redirect.unwrap_or(ROOT);
        }
        ctx = child;
    }

    // Determine active parent node & start offset of the token being completed.
    let trailing_space = body.ends_with(' ');
    let (parent_id, token_start_body) = if trailing_space {
        let last_id = ctx.last.unwrap_or(ctx_root);
        let target = tree.node(last_id).redirect.unwrap_or(last_id);
        (target, body.len())
    } else if res.reader.can_read() {
        // Unparsed trailing partial token after last fully parsed node
        let last_id = ctx.last.unwrap_or(ctx_root);
        let target = tree.node(last_id).redirect.unwrap_or(last_id);
        let mut start = res.reader.cursor;
        if start < body.len() && body.as_bytes()[start] == b' ' {
            start += 1;
        }
        (target, start)
    } else if let Some(&(_last_id, tok_start, _tok_end)) = ctx.nodes.last() {
        // The final token parsed as a complete literal/arg, but the user may still be typing it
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
    for &cid in &parent.children {
        let child = tree.node(cid);
        if child.level > env.level {
            continue;
        }
        match child.kind {
            Kind::Literal => {
                if matches_prefix(child.name, &prefix_lc) {
                    out.push(child.name.to_string());
                }
            }
            Kind::Argument => {
                suggest_arg(child.path, child.name, child.arg.as_ref(), &prefix_lc, env, &mut out);
            }
            Kind::Root => {}
        }
    }

    out.sort_unstable_by(|a, b| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()).then_with(|| a.cmp(b)));
    out.dedup();
    if out.len() > 128 {
        out.truncate(128);
    }

    let start_utf16 = utf16_len(&command[..slash_bytes + token_start_body]);
    let length_utf16 = utf16_len(prefix);
    SuggestOut { start: start_utf16, length: length_utf16, matches: out }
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

fn suggest_arg(path: &str, name: &str, arg: Option<&ArgType>, prefix_lc: &str, env: &SuggestEnv<'_>, out: &mut Vec<String>) {
    let Some(arg) = arg else { return };
    match arg {
        ArgType::Entity { players, .. } => {
            push_matching(env.players.iter().copied(), prefix_lc, out, 64);
            if env.level >= 2 && (prefix_lc.is_empty() || prefix_lc.starts_with('@')) {
                let sels: &[&str] = if *players { &["@a", "@p", "@r", "@s"] } else { SELECTORS };
                push_matching(sels.iter().copied(), prefix_lc, out, 8);
            }
        }
        ArgType::GameProfile => {
            push_matching(env.players.iter().copied(), prefix_lc, out, 64);
            if env.level >= 2 && (prefix_lc.is_empty() || prefix_lc.starts_with('@')) {
                push_matching(["@a", "@p", "@r", "@s"].into_iter(), prefix_lc, out, 8);
            }
        }
        ArgType::ScoreHolder { .. } => {
            push_matching(env.players.iter().copied(), prefix_lc, out, 64);
            if env.level >= 2 && (prefix_lc.is_empty() || prefix_lc.starts_with('@')) {
                push_matching(SELECTORS.iter().copied(), prefix_lc, out, 8);
            }
        }
        ArgType::Team => push_matching(env.teams.iter().copied(), prefix_lc, out, 64),
        ArgType::Objective => push_matching(env.objectives.iter().copied(), prefix_lc, out, 64),
        ArgType::Function => push_matching(env.functions.iter().copied(), prefix_lc, out, 64),
        ArgType::ResourceLocation => {
            if path.contains("bossbar") {
                push_matching(env.bossbars.iter().copied(), prefix_lc, out, 64);
            } else if path.contains("function") {
                push_matching(env.functions.iter().copied(), prefix_lc, out, 64);
            }
        }
        ArgType::String(_) if path.starts_with("tag ") && name == "name" => {
            push_matching(env.tags.iter().copied(), prefix_lc, out, 64);
        }
        ArgType::GameMode => push_matching(GAMEMODES.iter().copied(), prefix_lc, out, 8),
        ArgType::Bool => push_matching(["false", "true"].into_iter(), prefix_lc, out, 4),
        ArgType::TeamColor => push_matching(COLORS.iter().copied(), prefix_lc, out, 32),
        ArgType::ScoreboardSlot => push_matching(SCORE_SLOTS.iter().copied(), prefix_lc, out, 8),
        ArgType::BlockPos | ArgType::Vec3 => {
            if prefix_lc.is_empty() {
                out.push("~ ~ ~".to_string());
                let (bx, by, bz) = (env.pos[0].floor() as i32, env.pos[1].floor() as i32, env.pos[2].floor() as i32);
                out.push(format!("{bx} {by} {bz}"));
            }
        }
        ArgType::ColumnPos | ArgType::Vec2 => {
            if prefix_lc.is_empty() {
                out.push("~ ~".to_string());
            }
        }
        ArgType::Resource { registry }
        | ArgType::ResourceKey { registry }
        | ArgType::ResourceOrTag { registry }
        | ArgType::ResourceOrTagKey { registry } => {
            if let Some(reg) = rine_data::get().registries.find(registry) {
                push_matching(reg.entries.iter().map(String::as_str), prefix_lc, out, 64);
            }
        }
        ArgType::ItemStack | ArgType::ItemPredicate => {
            if let Some(reg) = rine_data::get().registries.find("minecraft:item") {
                push_matching(reg.entries.iter().map(String::as_str), prefix_lc, out, 64);
            }
        }
        ArgType::BlockState | ArgType::BlockPredicate => {
            if let Some(reg) = rine_data::get().registries.find("minecraft:block") {
                push_matching(reg.entries.iter().map(String::as_str), prefix_lc, out, 64);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_completion_suggests_players_teams_objectives_and_literals() {
        rine_data::init();
        let tree = Tree::vanilla();
        let env = SuggestEnv {
            players: &["Alice", "Alex", "Bob"],
            teams: &["red", "blue"],
            objectives: &["kills", "deaths"],
            bossbars: &["minecraft:raid"],
            functions: &["minecraft:tick"],
            tags: &["vip"],
            pos: [10.0, 64.0, -5.0],
            level: 4,
        };

        let r1 = complete(&tree, "/tp al", &env);
        assert_eq!(r1.start, 4);
        assert_eq!(r1.length, 2);
        assert_eq!(r1.matches, vec!["Alex", "Alice"]);

        let r2 = complete(&tree, "/team join ", &env);
        assert_eq!(r2.start, 11);
        assert_eq!(r2.length, 0);
        assert_eq!(r2.matches, vec!["blue", "red"]);

        let r3 = complete(&tree, "/scoreboard objectives remove k", &env);
        assert_eq!(r3.matches, vec!["kills"]);

        let r4 = complete(&tree, "/bossbar get ", &env);
        assert_eq!(r4.matches, vec!["minecraft:raid"]);

        let r5 = complete(&tree, "/gamemode c", &env);
        assert_eq!(r5.matches, vec!["creative"]);
    }
}
