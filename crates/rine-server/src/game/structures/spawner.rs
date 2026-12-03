//! Vanilla 26.3 structure runtime block mechanics:
//! - Mob Spawner (`BaseSpawner.serverTick`) -> delegates to `blocks::spawner_be`
//! - Trial Spawner (`TrialSpawner`) -> delegates to `blocks::spawner_be`
//! - Vault (`VaultBlockEntity`) -> delegates to `blocks::spawner_be`
//! - End Portal Frame (`EndPortalFrameBlock` eye placement & 3x3 portal activation)

use rine_protocol::BlockPos;
use rine_world::{ChunkPos, DimensionId};

use crate::game::{blockent, Game};
use crate::out;
use crate::stack::Stack;

#[inline]
fn dim_idx(dim: DimensionId) -> usize {
    match dim {
        DimensionId::Overworld => 0,
        DimensionId::Nether => 1,
        DimensionId::End => 2,
    }
}

/// Tick all active Mob Spawners, Trial Spawners, and Vaults in loaded chunks near online players across all dimensions.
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
    let vault_tid = be_reg.id("minecraft:vault").unwrap_or(u32::MAX);

    let mut jobs: Vec<(DimensionId, BlockPos, u8)> = Vec::new();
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
                let kind = if be.type_id == spawner_tid {
                    0
                } else if be.type_id == trial_tid {
                    1
                } else if be.type_id == vault_tid {
                    2
                } else {
                    continue;
                };
                jobs.push((dim, blockent::pos_of(&slot.chunk, be), kind));
            }
        }
    }

    let spawn_mobs = g.rules.bool_at(crate::game::cmd::rules::IDX_SPAWN_MOBS);
    for (dim, pos, kind) in jobs {
        let ppos = &player_positions[dim_idx(dim)];
        match kind {
            0 => crate::game::blocks::spawner_be::tick_mob_spawner(g, dim, pos, ppos),
            1 => crate::game::blocks::spawner_be::tick_trial_spawner(g, dim, pos, spawn_mobs),
            _ => crate::game::blocks::spawner_be::tick_vault(g, dim, pos),
        }
    }
}

/// Vanilla `VaultBlockEntity` key unlock (right-click with `trial_key` or `ominous_trial_key`).
pub fn try_unlock_vault(g: &mut Game, slot_idx: usize, inv_slot: usize, pos: BlockPos, state: u16, stack: &Stack) -> bool {
    crate::game::blocks::spawner_be::try_unlock_vault(g, slot_idx, inv_slot, pos, state, stack)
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
