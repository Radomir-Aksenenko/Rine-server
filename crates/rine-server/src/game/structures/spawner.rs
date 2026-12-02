//! Vanilla 26.3 structure runtime block mechanics:
//! - Mob Spawner (`BaseSpawner.serverTick`)
//! - Trial Spawner (`TrialSpawner` wave spawning & reward ejection)
//! - Vault (`VaultBlockEntity` key unlock & per-player reward ejection)
//! - Brushable Block (`suspicious_sand` / `suspicious_gravel` archaeology brushing)
//! - End Portal Frame (`EndPortalFrameBlock` eye placement & 3x3 portal activation)

use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use rine_world::{ChunkPos, DimensionId};

use crate::game::cmd::commands::summon;
use crate::game::cmd::source::Source;
use crate::game::{blockent, entity, Game};
use crate::out;
use crate::stack::Stack;

use super::loot_table;

#[inline]
fn dim_idx(dim: DimensionId) -> usize {
    match dim {
        DimensionId::Overworld => 0,
        DimensionId::Nether => 1,
        DimensionId::End => 2,
    }
}

/// Tick all active Mob Spawners and Trial Spawners in loaded chunks near online players across all dimensions.
/// O(players * nearby_chunks) scan of sparse `chunk.block_entities` — zero heap allocations on empty chunks.
pub fn tick_spawners(g: &mut Game) {
    // `BaseSpawner.serverTick` (`ServerLevel.isSpawnerBlockEnabled`) & `TrialSpawner.canSpawnInLevel`.
    if !g.rules.bool_at(crate::game::cmd::rules::IDX_SPAWNER_BLOCKS_WORK) {
        return;
    }
    let mut player_positions: [Vec<[f64; 3]>; 3] = Default::default();
    let mut any_player = false;
    for p in g.players.iter().flatten() {
        if p.gamemode != 3 {
            player_positions[dim_idx(p.dim)].push(p.pos);
            any_player = true;
        }
    }
    if !any_player {
        return;
    }
    let d = rine_data::get();
    let Some(be_reg) = d.registries.find("minecraft:block_entity_type") else { return };
    let spawner_tid = be_reg.id("minecraft:mob_spawner").unwrap_or(u32::MAX);
    let trial_tid = be_reg.id("minecraft:trial_spawner").unwrap_or(u32::MAX);

    let mut spawner_jobs: Vec<(DimensionId, BlockPos, bool)> = Vec::new();
    for dim in DimensionId::ALL {
        let ppos = &player_positions[dim_idx(dim)];
        if ppos.is_empty() {
            continue;
        }
        for (cp, slot) in &g.dim_world(dim).chunks {
            if slot.chunk.block_entities.is_empty() {
                continue;
            }
            let cx_mid = (cp.x * 16 + 8) as f64;
            let cz_mid = (cp.z * 16 + 8) as f64;
            if !ppos.iter().any(|p| (p[0] - cx_mid).abs() <= 40.0 && (p[2] - cz_mid).abs() <= 40.0) {
                continue;
            }
            for be in &slot.chunk.block_entities {
                if be.type_id == spawner_tid || be.type_id == trial_tid {
                    let pos = blockent::pos_of(&slot.chunk, be);
                    spawner_jobs.push((dim, pos, be.type_id == trial_tid));
                }
            }
        }
    }

    for (dim, pos, is_trial) in spawner_jobs {
        let ppos = &player_positions[dim_idx(dim)];
        if is_trial {
            tick_trial_spawner(g, dim, pos, ppos);
        } else {
            tick_mob_spawner(g, dim, pos, ppos);
        }
    }
}

fn tick_mob_spawner(g: &mut Game, dim: DimensionId, pos: BlockPos, players: &[[f64; 3]]) {
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let nbt = {
        let Some(slot) = g.dim_world(dim).chunks.get(&cp) else { return };
        let Some(be) = blockent::find(&slot.chunk, pos) else { return };
        be.nbt.clone().unwrap_or_else(Tag::compound)
    };
    let req_range = blockent::int_of(&nbt, "RequiredPlayerRange").unwrap_or(16).max(1) as f64;
    let r2 = req_range * req_range;
    let cx = pos.x as f64 + 0.5;
    let cy = pos.y as f64 + 0.5;
    let cz = pos.z as f64 + 0.5;
    if !players.iter().any(|p| {
        let (dx, dy, dz) = (p[0] - cx, p[1] - cy, p[2] - cz);
        dx * dx + dy * dy + dz * dz <= r2
    }) {
        return;
    }

    let delay = blockent::int_of(&nbt, "Delay").unwrap_or(20);
    if delay > 0 {
        if let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&cp) {
            if let Some(be) = blockent::find_mut(&mut slot.chunk, pos) {
                let t = be.nbt.get_or_insert_with(Tag::compound);
                blockent::put(t, "Delay", Tag::Short((delay - 1) as i16));
            }
        }
        return;
    }

    let spawn_count = blockent::int_of(&nbt, "SpawnCount").unwrap_or(4).clamp(0, 16);
    let max_nearby = blockent::int_of(&nbt, "MaxNearbyEntities").unwrap_or(6).max(0) as usize;
    let spawn_range = blockent::int_of(&nbt, "SpawnRange").unwrap_or(4).clamp(1, 16) as f64;
    let min_delay = blockent::int_of(&nbt, "MinSpawnDelay").unwrap_or(200).max(1);
    let max_delay = blockent::int_of(&nbt, "MaxSpawnDelay").unwrap_or(800).max(min_delay);

    let ent_nbt = nbt
        .get("SpawnData")
        .and_then(|s| s.get("entity"))
        .cloned()
        .unwrap_or_else(Tag::compound);
    let Some(Tag::String(ent_id)) = ent_nbt.get("id") else {
        reset_spawner_delay(g, dim, cp, pos, min_delay, max_delay);
        return;
    };
    let Some(type_info) = rine_data::get().entities.by_name(ent_id) else {
        reset_spawner_delay(g, dim, cp, pos, min_delay, max_delay);
        return;
    };
    let ty = type_info.id as u16;
    let mut nearby = 0usize;
    for e in &g.entities.list {
        if !e.removed
            && e.dim == dim
            && e.ty == ty
            && (e.pos[0] - cx).abs() <= spawn_range + 0.5
            && (e.pos[1] - cy).abs() <= spawn_range + 0.5
            && (e.pos[2] - cz).abs() <= spawn_range + 0.5
        {
            nearby += 1;
        }
    }
    if nearby >= max_nearby {
        reset_spawner_delay(g, dim, cp, pos, min_delay, max_delay);
        return;
    }

    let mut spawned_any = false;
    let mut src = Source::console(g);
    src.dim = dim.key();
    for _ in 0..spawn_count {
        if nearby >= max_nearby {
            break;
        }
        let sx = pos.x as f64 + (rand::random::<f64>() - rand::random::<f64>()) * spawn_range + 0.5;
        let sy = (pos.y + (rand::random::<i32>().rem_euclid(3)) - 1) as f64;
        let sz = pos.z as f64 + (rand::random::<f64>() - rand::random::<f64>()) * spawn_range + 0.5;
        let b = &rine_data::get().blocks;
        let st_at = g.dim_world(dim).get_block(sx.floor() as i32, sy.floor() as i32, sz.floor() as i32);
        let st_above = g.dim_world(dim).get_block(sx.floor() as i32, sy.floor() as i32 + 1, sz.floor() as i32);
        if !b.is_air(st_at) || !b.is_air(st_above) {
            continue;
        }
        if summon::create_entity(g, &src, ent_id, [sx, sy, sz], &ent_nbt, true).is_ok() {
            spawned_any = true;
            nearby += 1;
            let f = out::frame(out::level_event(2004, pos, 0));
            g.send_chunk_viewers_dim(dim, cp, &f);
        }
    }
    if spawned_any {
        reset_spawner_delay(g, dim, cp, pos, min_delay, max_delay);
    } else {
        // Retry shortly if obstructed
        reset_spawner_delay(g, dim, cp, pos, 20, 40);
    }
}

fn reset_spawner_delay(g: &mut Game, dim: DimensionId, cp: ChunkPos, pos: BlockPos, min_delay: i32, max_delay: i32) {
    let next = if max_delay <= min_delay {
        min_delay
    } else {
        min_delay + (rand::random::<u32>() as i32).rem_euclid(max_delay - min_delay)
    };
    if let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&cp) {
        if let Some(be) = blockent::find_mut(&mut slot.chunk, pos) {
            let t = be.nbt.get_or_insert_with(Tag::compound);
            blockent::put(t, "Delay", Tag::Short(next as i16));
            slot.chunk.dirty = true;
        }
    }
}

/// Vanilla `TrialSpawner` simplified server tick: player detection -> active wave -> reward ejection -> cooldown.
fn tick_trial_spawner(g: &mut Game, dim: DimensionId, pos: BlockPos, players: &[[f64; 3]]) {
    // Only check every 10 ticks to keep tick overhead near zero
    if g.tick % 10 != 0 {
        return;
    }
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let b = &rine_data::get().blocks;
    let cur_state = b.get_prop(st, "trial_spawner_state").unwrap_or("inactive");
    let ominous = b.get_prop(st, "ominous") == Some("true");
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let cx = pos.x as f64 + 0.5;
    let cy = pos.y as f64 + 0.5;
    let cz = pos.z as f64 + 0.5;
    let nearby_players = players
        .iter()
        .filter(|p| {
            let (dx, dy, dz) = (p[0] - cx, p[1] - cy, p[2] - cz);
            dx * dx + dy * dy + dz * dz <= 14.0 * 14.0
        })
        .count();

    let mut nbt = g
        .dim_world(dim)
        .chunks
        .get(&cp)
        .and_then(|s| blockent::find(&s.chunk, pos))
        .and_then(|be| be.nbt.clone())
        .unwrap_or_else(Tag::compound);

    // `TrialSpawner.canSpawnInLevel`: requires `spawner_blocks_work`, non-peaceful difficulty, and `spawn_mobs`.
    let can_spawn = g.rules.bool_at(crate::game::cmd::rules::IDX_SPAWN_MOBS)
        && crate::game::cmd::commands::world::difficulty(g) > 0;
    match cur_state {
        "inactive" | "waiting_for_players" => {
            if can_spawn && nearby_players > 0 {
                if let Some(next_st) = b.with_prop(st, "trial_spawner_state", "active") {
                    g.dim_world_mut(dim).set_block(pos, next_st);
                }
                let total = (4 + 2 * (nearby_players as i32 - 1)).clamp(4, 12);
                blockent::put(&mut nbt, "total_mobs_remaining", Tag::Int(total));
                blockent::put(&mut nbt, "next_mob_spawns_at", Tag::Long(g.tick as i64));
                set_be_nbt(g, dim, cp, pos, nbt);
            }
        }
        "active" => {
            let rem = blockent::int_of(&nbt, "total_mobs_remaining").unwrap_or(0);
            let next_at = match nbt.get("next_mob_spawns_at") {
                Some(Tag::Long(v)) => *v,
                _ => 0,
            };
            if can_spawn && rem > 0 && g.tick as i64 >= next_at {
                let ent_id = trial_spawner_mob(&nbt, ominous);
                let sx = cx + (rand::random::<f64>() - 0.5) * 6.0;
                let sy = pos.y as f64 + 1.0;
                let sz = cz + (rand::random::<f64>() - 0.5) * 6.0;
                let mut src = Source::console(g);
                src.dim = dim.key();
                let _ = summon::create_entity(g, &src, &ent_id, [sx, sy, sz], &Tag::compound(), true);
                blockent::put(&mut nbt, "total_mobs_remaining", Tag::Int(rem - 1));
                blockent::put(&mut nbt, "next_mob_spawns_at", Tag::Long(g.tick as i64 + 40));
                set_be_nbt(g, dim, cp, pos, nbt);
            } else if rem <= 0 {
                // Eject trial spawner reward and enter cooldown
                let loot_id = if ominous {
                    "minecraft:spawners/ominous/trial_chamber/key"
                } else {
                    "minecraft:spawners/trial_chamber/key"
                };
                let seed = (g.tick as i64).wrapping_mul(31) ^ (pos.x as i64 * 73856093) ^ (pos.z as i64 * 19349663);
                for stack in loot_table::roll_items(loot_id, seed) {
                    entity::spawn_item_in(g, dim, [cx, pos.y as f64 + 1.1, cz], [0.0, 0.25, 0.0], stack, 10);
                }
                if let Some(next_st) = b.with_prop(st, "trial_spawner_state", "cooldown") {
                    g.dim_world_mut(dim).set_block(pos, next_st);
                }
                blockent::put(&mut nbt, "cooldown_ends_at", Tag::Long(g.tick as i64 + 36000));
                set_be_nbt(g, dim, cp, pos, nbt);
            }
        }
        "cooldown" => {
            let ends_at = match nbt.get("cooldown_ends_at") {
                Some(Tag::Long(v)) => *v,
                _ => 0,
            };
            if g.tick as i64 >= ends_at {
                if let Some(next_st) = b.with_prop(st, "trial_spawner_state", "waiting_for_players") {
                    g.dim_world_mut(dim).set_block(pos, next_st);
                }
            }
        }
        _ => {}
    }
}

fn trial_spawner_mob(nbt: &Tag, ominous: bool) -> String {
    let key = if ominous { "ominous_config" } else { "normal_config" };
    if let Some(Tag::String(cfg)) = nbt.get(key) {
        if cfg.contains("breeze") {
            return "minecraft:breeze".into();
        }
        if cfg.contains("bogged") {
            return "minecraft:bogged".into();
        }
        if cfg.contains("stray") {
            return "minecraft:stray".into();
        }
        if cfg.contains("skeleton") {
            return "minecraft:skeleton".into();
        }
        if cfg.contains("slime") {
            return "minecraft:slime".into();
        }
        if cfg.contains("silverfish") {
            return "minecraft:silverfish".into();
        }
        if cfg.contains("cave_spider") {
            return "minecraft:cave_spider".into();
        }
        if cfg.contains("spider") {
            return "minecraft:spider".into();
        }
        if cfg.contains("husk") {
            return "minecraft:husk".into();
        }
    }
    "minecraft:zombie".into()
}

fn set_be_nbt(g: &mut Game, dim: DimensionId, cp: ChunkPos, pos: BlockPos, nbt: Tag) {
    if let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&cp) {
        if let Some(be) = blockent::find_mut(&mut slot.chunk, pos) {
            be.nbt = Some(nbt);
            slot.chunk.dirty = true;
        }
    }
}

/// Vanilla `VaultBlockEntity` key unlock (right-click with `trial_key` or `ominous_trial_key`).
pub fn try_unlock_vault(g: &mut Game, slot_idx: usize, inv_slot: usize, pos: BlockPos, state: u16, stack: &Stack) -> bool {
    let d = rine_data::get();
    let item_name = d.items.items.get(stack.item as usize).map_or("", |i| i.name.as_str());
    let ominous = d.blocks.get_prop(state, "ominous") == Some("true");
    let expected = if ominous { "minecraft:ominous_trial_key" } else { "minecraft:trial_key" };
    if item_name != expected {
        return false;
    }
    let Some(player) = g.player(slot_idx) else { return false };
    let dim = player.dim;
    let uuid = player.uuid;
    let creative = player.gamemode == 1;
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let mut nbt = g
        .dim_world(dim)
        .chunks
        .get(&cp)
        .and_then(|s| blockent::find(&s.chunk, pos))
        .and_then(|be| be.nbt.clone())
        .unwrap_or_else(Tag::compound);

    // Check if this player already unlocked this vault
    let uuid_str = uuid.to_string();
    if let Some(Tag::List(list)) = nbt.get("rewarded_players") {
        if list.iter().any(|t| matches!(t, Tag::String(s) if *s == uuid_str)) {
            return true;
        }
    }
    if !creative {
        if let Some(p) = g.player(slot_idx) {
            p.inv.slots[inv_slot].count -= 1;
            if p.inv.slots[inv_slot].count <= 0 {
                p.inv.slots[inv_slot] = Stack::EMPTY;
            }
            let pkt = p.inventory_packet();
            p.send(pkt);
        }
    }
    let mut rewarded = match nbt.get("rewarded_players") {
        Some(Tag::List(l)) => l.clone(),
        _ => Vec::new(),
    };
    rewarded.push(Tag::String(uuid_str));
    blockent::put(&mut nbt, "rewarded_players", Tag::List(rewarded));
    set_be_nbt(g, dim, cp, pos, nbt);

    let table = if ominous {
        "minecraft:chests/trial_chambers/reward_ominous"
    } else {
        "minecraft:chests/trial_chambers/reward"
    };
    let seed = (g.tick as i64).wrapping_mul(131) ^ (pos.x as i64) ^ ((pos.z as i64) << 16) ^ uuid.as_u128() as i64;
    let items = loot_table::roll_items(table, seed);
    let cx = pos.x as f64 + 0.5;
    let cy = pos.y as f64 + 1.05;
    let cz = pos.z as f64 + 0.5;
    for st_item in items {
        entity::spawn_item_in(g, dim, [cx, cy, cz], [0.0, 0.25, 0.0], st_item, 10);
    }
    true
}

/// Vanilla `EnderEyeItem.useOn` on `minecraft:end_portal_frame` + 3x3 ring check (`EndPortalFrameBlock`).
pub fn try_place_ender_eye(g: &mut Game, slot_idx: usize, inv_slot: usize, pos: BlockPos, state: u16, stack: &Stack) -> bool {
    let d = rine_data::get();
    if d.blocks.block_of(state).name != "minecraft:end_portal_frame" {
        return false;
    }
    let item_name = d.items.items.get(stack.item as usize).map_or("", |i| i.name.as_str());
    if item_name != "minecraft:ender_eye" {
        return false;
    }
    if d.blocks.get_prop(state, "eye") == Some("true") {
        return false;
    }
    let Some(filled) = d.blocks.with_prop(state, "eye", "true") else { return false };
    let Some(player) = g.player(slot_idx) else { return false };
    let dim = player.dim;
    let creative = player.gamemode == 1;
    g.dim_world_mut(dim).set_block(pos, filled);
    if !creative {
        if let Some(p) = g.player(slot_idx) {
            p.inv.slots[inv_slot].count -= 1;
            if p.inv.slots[inv_slot].count <= 0 {
                p.inv.slots[inv_slot] = Stack::EMPTY;
            }
            let pkt = p.inventory_packet();
            p.send(pkt);
        }
    }
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let ev = out::frame(out::level_event(1503, pos, 0));
    g.send_chunk_viewers_dim(dim, cp, &ev);

    // Search all candidate 3x3 centers within [-3..=3] on XZ at pos.y
    let portal = d.blocks.default_state("minecraft:end_portal");
    'centers: for dx in -3..=3 {
        for dz in -3..=3 {
            let cx = pos.x + dx;
            let cz = pos.z + dz;
            if check_end_portal_ring(g, dim, cx, pos.y, cz) {
                for px in (cx - 1)..=(cx + 1) {
                    for pz in (cz - 1)..=(cz + 1) {
                        g.dim_world_mut(dim).set_block(BlockPos::new(px, pos.y, pz), portal);
                    }
                }
                let sound = out::frame(out::level_event(1038, BlockPos::new(cx, pos.y, cz), 0));
                g.send_chunk_viewers_dim(dim, cp, &sound);
                break 'centers;
            }
        }
    }
    true
}

fn check_end_portal_ring(g: &Game, dim: DimensionId, cx: i32, y: i32, cz: i32) -> bool {
    let b = &rine_data::get().blocks;
    let w = g.dim_world(dim);
    let frame_ok = |x: i32, z: i32, facing: &str| -> bool {
        let st = w.get_block(x, y, z);
        b.block_of(st).name == "minecraft:end_portal_frame"
            && b.get_prop(st, "eye") == Some("true")
            && b.get_prop(st, "facing") == Some(facing)
    };
    for i in -1..=1 {
        if !frame_ok(cx + i, cz - 2, "south")
            || !frame_ok(cx + i, cz + 2, "north")
            || !frame_ok(cx - 2, cz + i, "east")
            || !frame_ok(cx + 2, cz + i, "west")
        {
            return false;
        }
    }
    true
}
