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
use rine_command::suggest::{SuggestEnv, SuggestOut};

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

    let completer = |cmd_word: &str, full_line: &str| crate::game::plugins::tab_complete(g, cmd_word, full_line);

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
        target_block: raycast_target_block(g, slot),
        pos,
        level,
        selectors_allowed: level >= 2,
        dynamic: Some(g.cs.datapack.build_parse_overlay()),
        plugin_completer: Some(&completer),
    };
    g.cmds.complete_with(command, &env)
}
