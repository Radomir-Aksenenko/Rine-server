//! Bridge between live `Game` state and `rine_command::suggest::complete`.
//!
//! Collects dynamic server namespaces (players, teams, objectives, bossbars,
//! functions + function tags, entity tags, datapacks, recipes, advancements,
//! command storages, stopwatches, predicates, loot tables, item modifiers,
//! dialogs, GameTest instances, raycast target block, and dynamic datapack
//! registry/tag overlays) and delegates to `rine_command::suggest::complete`.

use crate::advancements;
use crate::game::cmd::commands::misc::advancement as recipe_adv;
use crate::game::Game;
use rine_command::suggest::{SuggestEnv, SuggestOut, OVERWORLD_TIME_MARKERS};
use std::sync::OnceLock;

fn cached_structure_templates() -> &'static [&'static str] {
    static IDS: OnceLock<Vec<&'static str>> = OnceLock::new();
    IDS.get_or_init(|| {
        let mut v: Vec<&'static str> = rine_worldgen::structure::bundle::templates().ids().collect();
        v.sort_unstable();
        v
    })
}

fn time_markers_for_command(body: &str) -> &'static [&'static str] {
    let mut parts = body.split_whitespace();
    if parts.next() == Some("time") && parts.next() == Some("of") {
        if let Some(clock) = parts.next() {
            let short = clock.strip_prefix("minecraft:").unwrap_or(clock);
            if short != "overworld" {
                return &[];
            }
        }
    }
    OVERWORLD_TIME_MARKERS
}

fn criteria_for_command(g: &Game, body: &str) -> Vec<String> {
    let tokens: Vec<&str> = body.split_whitespace().collect();
    if tokens.first().copied() != Some("advancement") {
        return Vec::new();
    }
    let Some(only_pos) = tokens.iter().position(|&t| t == "only") else {
        return Vec::new();
    };
    let Some(&raw_id) = tokens.get(only_pos + 1) else {
        return Vec::new();
    };
    let canon = if raw_id.contains(':') { raw_id.to_string() } else { format!("minecraft:{raw_id}") };
    if let Some(dp) = g.cs.datapack.advancements.get(&canon) {
        if let Some(obj) = dp.get("criteria").and_then(|v| v.as_object()) {
            return obj.keys().cloned().collect();
        }
    }
    let reg = advancements::registry();
    if let Some(idx) = reg.by_id(&canon) {
        return reg.defs[idx as usize].criteria_names.clone();
    }
    Vec::new()
}

fn attr_modifiers_for_command(g: &Game, slot: usize, body: &str) -> Vec<String> {
    let tokens: Vec<&str> = body.split_whitespace().collect();
    if tokens.first().copied() != Some("attribute") || tokens.get(3).copied() != Some("modifier") {
        return Vec::new();
    }
    let Some(&target_tok) = tokens.get(1) else { return Vec::new() };
    let Some(&attr_tok) = tokens.get(2) else { return Vec::new() };
    let eid = if target_tok == "@s" {
        g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.eid)
    } else {
        g.players
            .iter()
            .flatten()
            .find(|p| p.name.eq_ignore_ascii_case(target_tok))
            .map(|p| p.eid)
    };
    let Some(eid) = eid else { return Vec::new() };
    g.cs.effect.attr_modifier_ids(eid, attr_tok)
}

/// Raycasts up to 5 blocks from the player's eye to find the block under their crosshair.
fn raycast_target_block(g: &Game, slot: usize) -> Option<[i32; 3]> {
    let p = g.players.get(slot)?.as_ref()?;
    let pitch = (p.pitch as f64).to_radians();
    let yaw = (p.yaw as f64).to_radians();
    let dx = -yaw.sin() * pitch.cos();
    let dy = -pitch.sin();
    let dz = yaw.cos() * pitch.cos();
    let eye = [p.pos[0], p.pos[1] + 1.62, p.pos[2]];
    let w = g.dim_world(p.dim);
    for step in 1..=25 {
        let t = step as f64 * 0.2;
        let bx = (eye[0] + dx * t).floor() as i32;
        let by = (eye[1] + dy * t).floor() as i32;
        let bz = (eye[2] + dz * t).floor() as i32;
        let st = w.get_block(bx, by, bz);
        if !rine_data::get().blocks.is_air(st) {
            return Some([bx, by, bz]);
        }
    }
    None
}

/// Computes Vanilla 26.3 tab-completion suggestions for `command` executed by `slot`.
pub fn complete(g: &Game, slot: usize, command: &str) -> SuggestOut {
    let Some(p) = g.players.get(slot).and_then(|o| o.as_ref()) else {
        return SuggestOut { start: 0, length: 0, matches: Vec::new() };
    };
    let level = g.op_level_of(&p.name);
    let pos = p.pos;

    let players_owned: Vec<String> = g.players.iter().flatten().map(|pl| pl.name.clone()).collect();
    let teams_owned: Vec<String> = g.cs.scoreboard.team_names().into_iter().map(str::to_string).collect();
    let objectives_owned: Vec<String> = g.cs.scoreboard.objective_names().into_iter().map(str::to_string).collect();
    let bossbars_owned: Vec<String> = g.cs.bossbar.events.keys().cloned().collect();
    let mut functions_owned: Vec<String> = g.cs.function.functions.keys().cloned().collect();
    for tag in g.cs.function.tags.keys() {
        functions_owned.push(format!("#{tag}"));
    }
    let tags_owned = crate::game::cmd::select::all_entity_tags(g);
    let datapacks_owned: Vec<String> = if g.cs.datapack.packs_cached {
        g.cs.datapack.available_packs.iter().map(|pack| pack.id.clone()).collect()
    } else {
        // Off-tick loader populates `available_packs` on startup/reload; avoid sync disk I/O on tick.
        Vec::new()
    };
    let recipes_owned = recipe_adv::all_learnable_recipes(g);
    let mut advancements_owned: Vec<String> = advancements::registry().defs.iter().map(|d| d.id.clone()).collect();
    for id in g.cs.datapack.advancements.keys() {
        if !advancements_owned.iter().any(|existing| existing == id) {
            advancements_owned.push(id.clone());
        }
    }
    let storages_owned: Vec<String> = g.cs.storage.keys().cloned().collect();
    let stopwatches_owned: Vec<String> = g.cs.stopwatch.watches.keys().cloned().collect();
    let mut predicates_owned: Vec<String> = g.cs.predicates.keys().cloned().collect();
    for id in g.cs.datapack.predicates.keys() {
        if !predicates_owned.iter().any(|existing| existing == id) {
            predicates_owned.push(id.clone());
        }
    }
    let loot_tables_owned: Vec<String> = g.cs.datapack.loot_tables.keys().cloned().collect();
    let item_modifiers_owned: Vec<String> = g.cs.datapack.item_modifiers.keys().cloned().collect();
    let dialogs_owned: Vec<String> = g
        .cs
        .datapack
        .dynamic_registries
        .get("minecraft:dialog")
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let test_instances_owned = g.cs.gametest.all_instance_ids(g);
    let body = command.strip_prefix('/').unwrap_or(command);
    let scheduled_timers_owned = g.cs.function.timers.ids();
    let random_sequences_owned = g.cs.random.sequence_ids();
    let (banned_players_owned, banned_ips_owned, ops_owned, whitelisted_owned) = {
        let guard = g.cs.players.lock();
        if let Some(st) = guard.as_ref() {
            (
                st.bans.iter().map(|b| b.name.clone()).collect::<Vec<_>>(),
                st.ip_bans.iter().map(|b| b.ip.clone()).collect::<Vec<_>>(),
                st.ops.iter().map(|o| o.name.clone()).collect::<Vec<_>>(),
                st.whitelist.iter().map(|w| w.name.clone()).collect::<Vec<_>>(),
            )
        } else {
            (Vec::new(), Vec::new(), Vec::new(), Vec::new())
        }
    };
    let adv_criteria_owned = criteria_for_command(g, body);
    let attr_mods_owned = attr_modifiers_for_command(g, slot, body);
    let structure_templates: &[&str] = if body.starts_with("place template") {
        cached_structure_templates()
    } else {
        &[]
    };
    let time_markers = time_markers_for_command(body);

    let players: Vec<&str> = players_owned.iter().map(String::as_str).collect();
    let teams: Vec<&str> = teams_owned.iter().map(String::as_str).collect();
    let objectives: Vec<&str> = objectives_owned.iter().map(String::as_str).collect();
    let bossbars: Vec<&str> = bossbars_owned.iter().map(String::as_str).collect();
    let functions: Vec<&str> = functions_owned.iter().map(String::as_str).collect();
    let tags: Vec<&str> = tags_owned.iter().map(String::as_str).collect();
    let datapacks: Vec<&str> = datapacks_owned.iter().map(String::as_str).collect();
    let recipes: Vec<&str> = recipes_owned.iter().map(String::as_str).collect();
    let advancements: Vec<&str> = advancements_owned.iter().map(String::as_str).collect();
    let storages: Vec<&str> = storages_owned.iter().map(String::as_str).collect();
    let stopwatches: Vec<&str> = stopwatches_owned.iter().map(String::as_str).collect();
    let predicates: Vec<&str> = predicates_owned.iter().map(String::as_str).collect();
    let loot_tables: Vec<&str> = loot_tables_owned.iter().map(String::as_str).collect();
    let item_modifiers: Vec<&str> = item_modifiers_owned.iter().map(String::as_str).collect();
    let dialogs: Vec<&str> = dialogs_owned.iter().map(String::as_str).collect();
    let test_instances: Vec<&str> = test_instances_owned.iter().map(String::as_str).collect();
    let scheduled_timers: Vec<&str> = scheduled_timers_owned.iter().map(String::as_str).collect();
    let random_sequences: Vec<&str> = random_sequences_owned.iter().map(String::as_str).collect();
    let banned_players: Vec<&str> = banned_players_owned.iter().map(String::as_str).collect();
    let banned_ips: Vec<&str> = banned_ips_owned.iter().map(String::as_str).collect();
    let ops: Vec<&str> = ops_owned.iter().map(String::as_str).collect();
    let whitelisted: Vec<&str> = whitelisted_owned.iter().map(String::as_str).collect();
    let advancement_criteria: Vec<&str> = adv_criteria_owned.iter().map(String::as_str).collect();
    let attr_modifiers: Vec<&str> = attr_mods_owned.iter().map(String::as_str).collect();

    let sender_name = p.name.as_str();
    let completer = |cmd_word: &str, full_line: &str| {
        g.plugins
            .as_ref()
            .map_or_else(Vec::new, |h| h.tab_complete_as(sender_name, cmd_word, full_line))
    };

    let env = SuggestEnv {
        players: &players,
        teams: &teams,
        objectives: &objectives,
        bossbars: &bossbars,
        functions: &functions,
        tags: &tags,
        datapacks: &datapacks,
        recipes: &recipes,
        advancements: &advancements,
        storages: &storages,
        stopwatches: &stopwatches,
        predicates: &predicates,
        loot_tables: &loot_tables,
        item_modifiers: &item_modifiers,
        dialogs: &dialogs,
        test_instances: &test_instances,
        time_markers,
        scheduled_timers: &scheduled_timers,
        random_sequences: &random_sequences,
        structure_templates,
        banned_players: &banned_players,
        banned_ips: &banned_ips,
        ops: &ops,
        whitelisted: &whitelisted,
        advancement_criteria: &advancement_criteria,
        attr_modifiers: &attr_modifiers,
        target_block: raycast_target_block(g, slot),
        pos,
        level,
        selectors_allowed: level >= 2,
        dynamic: Some(g.cs.datapack.build_parse_overlay()),
        plugin_completer: Some(&completer),
    };
    g.cmds.complete_with(command, &env)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_suggest_bridge_completes_time_tick_schedule_admin_criteria_and_modifiers() {
        let mut g = crate::game::redstone::game_tests::setup("suggest-bridge-26-3");
        let slot = crate::game::redstone::game_tests::add_test_player(&mut g, "Admin", [0.5, 64.0, 0.5]);
        let eid = g.players[slot].as_ref().unwrap().eid;
        {
            let mut guard = g.cs.players.lock();
            let st = guard.get_or_insert_with(Default::default);
            st.ops.push(crate::game::cmd::commands::players::Op {
                uuid: g.players[slot].as_ref().unwrap().uuid,
                name: "Admin".into(),
                level: 4,
                bypass: false,
            });
            st.bans.push(crate::game::cmd::commands::players::Ban {
                uuid: uuid::Uuid::nil(),
                name: "BannedUser".into(),
                created: 0,
                source: "Server".into(),
                expires: None,
                reason: None,
            });
            st.ip_bans.push(crate::game::cmd::commands::players::IpBan {
                ip: "192.0.2.55".into(),
                created: 0,
                source: "Server".into(),
                expires: None,
                reason: None,
            });
            st.whitelist.push(crate::game::cmd::commands::players::Profile {
                uuid: uuid::Uuid::nil(),
                name: "AllowedUser".into(),
            });
        }
        g.cs.function.timers.schedule("demo:tick_loop".into(), 100, crate::game::cmd::commands::function::Timer::Function("demo:tick_loop".into()));
        g.cs.random.map.insert("demo:seq".into(), [1, 2]);
        g.cs.effect.set_transient_mod(eid, 0, "demo:boost", Some(2.0), 0);

        assert_eq!(complete(&g, slot, "/time set ").matches, vec!["minecraft:day", "minecraft:midnight", "minecraft:night", "minecraft:noon"]);
        assert_eq!(complete(&g, slot, "/time set d").matches, vec!["minecraft:day"]);
        assert_eq!(complete(&g, slot, "/tick rate ").matches, vec!["20"]);
        assert!(complete(&g, slot, "/tick sprint ").matches.contains(&"60s".to_string()));
        assert_eq!(complete(&g, slot, "/schedule clear ").matches, vec!["demo:tick_loop"]);
        assert_eq!(complete(&g, slot, "/random value 1..5 ").matches, vec!["demo:seq"]);
        assert_eq!(complete(&g, slot, "/pardon ").matches, vec!["BannedUser"]);
        assert_eq!(complete(&g, slot, "/pardon-ip ").matches, vec!["192.0.2.55"]);
        assert_eq!(complete(&g, slot, "/deop ").matches, vec!["Admin"]);
        assert_eq!(complete(&g, slot, "/whitelist remove ").matches, vec!["AllowedUser"]);
        assert!(!complete(&g, slot, "/advancement grant Admin only minecraft:story/root ").matches.is_empty());
        assert_eq!(complete(&g, slot, "/attribute Admin minecraft:max_health modifier remove ").matches, vec!["demo:boost"]);
        assert!(!complete(&g, slot, "/place template village/").matches.is_empty());
    }
}
