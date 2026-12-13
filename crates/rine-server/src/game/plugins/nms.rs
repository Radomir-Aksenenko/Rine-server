//! Low-level NMS world/light/biome callbacks and live Mob AI sync handlers.

use super::{
    dim_idx, encode_chunk_for_viewers, parse_dim, resolve_eid, PluginSnapshot,
};
use crate::game::entity::ai::goals::{GoalSelector, MobTarget};
use crate::game::entity::{Entities, Kind};
use crate::game::player::Player;
use crate::game::world::World;
use rine_plugin::{MobGoalOp, NmsWorldCallbacks};
use rine_world::{ChunkPos, DimensionId};
use std::sync::Arc;

pub(super) fn build_nms_world_callbacks(
    snap: Arc<parking_lot::RwLock<PluginSnapshot>>,
) -> NmsWorldCallbacks {
    let s1 = Arc::clone(&snap);
    let s2 = Arc::clone(&snap);
    let s3 = Arc::clone(&snap);
    let s4 = snap;
    NmsWorldCallbacks {
        biome_reader: Some(Arc::new(move |dim, cx, sy, cz| {
            let guard = s1.read();
            let di = dim_idx(parse_dim(dim));
            let c = guard.worlds[di].get(&ChunkPos::new(cx, cz))?;
            let idx_sec = sy - c.min_section_y;
            if idx_sec < 0 || (idx_sec as usize) >= c.biomes.len() {
                return None;
            }
            Some(c.biomes[idx_sec as usize])
        })),
        light_reader: Some(Arc::new(move |dim, cx, sy, cz, sky| {
            let guard = s2.read();
            let di = dim_idx(parse_dim(dim));
            let c = guard.worlds[di].get(&ChunkPos::new(cx, cz))?;
            let idx_sec = sy - c.min_section_y;
            if idx_sec < 0 || (idx_sec as usize) >= c.sections.len() {
                return None;
            }
            let opt = if sky {
                &c.sky[idx_sec as usize]
            } else {
                &c.block_light[idx_sec as usize]
            };
            match opt {
                Some(arr) => Some(arr.as_ref().to_vec()),
                None => Some(vec![0u8; 2048]),
            }
        })),
        heightmap_reader: Some(Arc::new(move |dim, cx, cz, kind| {
            let guard = s3.read();
            let di = dim_idx(parse_dim(dim));
            let c = guard.worlds[di].get(&ChunkPos::new(cx, cz))?;
            let k = usize::from(kind).min(3);
            let mut out = [0i32; 256];
            for i in 0..256 {
                out[i] = c.min_y + i32::from(c.heightmaps[k][i]);
            }
            Some(out)
        })),
        loaded_chunks_reader: Some(Arc::new(move |dim| {
            let guard = s4.read();
            let di = dim_idx(parse_dim(dim));
            guard.worlds[di].keys().map(|cp| cp.pack()).collect()
        })),
        biome_resolver: Some(Arc::new(|key| {
            let reg = rine_data::get().registries.synced("minecraft:worldgen/biome");
            reg.id(key).and_then(|id| u8::try_from(id).ok())
        })),
        biome_namer: Some(Arc::new(|id| {
            rine_data::get()
                .registries
                .synced("minecraft:worldgen/biome")
                .name(u32::from(id))
                .map(str::to_string)
        })),
    }
}

pub(super) fn apply_set_chunk_biomes(
    world: &mut World,
    opt_d: Option<DimensionId>,
    cx: i32,
    section_y: i32,
    cz: i32,
    biomes: &[u8],
    notify_clients: bool,
) -> Option<(DimensionId, bytes::Bytes, Vec<usize>)> {
    if biomes.len() != 64 {
        return None;
    }
    let cp = ChunkPos::new(cx, cz);
    let mut updated = false;
    if let Some(slot) = world.chunks.get_mut(&cp) {
        let idx_sec = section_y - slot.chunk.min_section_y();
        if idx_sec >= 0 && (idx_sec as usize) < slot.chunk.sections.len() {
            slot.chunk.sections[idx_sec as usize].biomes.copy_from_slice(biomes);
            slot.chunk.version += 1;
            slot.chunk.dirty = true;
            slot.frame = None;
            updated = true;
        }
    }
    if updated && notify_clients {
        encode_chunk_for_viewers(world, opt_d, cp)
    } else {
        None
    }
}

pub(super) fn apply_set_section_light(
    world: &mut World,
    opt_d: Option<DimensionId>,
    cx: i32,
    section_y: i32,
    cz: i32,
    sky: bool,
    data: &[u8],
    notify_clients: bool,
) -> Option<(DimensionId, bytes::Bytes, Vec<usize>)> {
    if data.len() != 2048 {
        return None;
    }
    let cp = ChunkPos::new(cx, cz);
    let mut updated = false;
    if let Some(slot) = world.chunks.get_mut(&cp) {
        let idx_sec = section_y - slot.chunk.min_section_y();
        if idx_sec >= 0 && (idx_sec as usize) < slot.chunk.sections.len() {
            let mut arr = [0u8; 2048];
            arr.copy_from_slice(data);
            let sec = &mut slot.chunk.sections[idx_sec as usize];
            if sky {
                sec.sky = Some(Arc::new(arr));
            } else {
                sec.block_light = Some(Arc::new(arr));
            }
            slot.chunk.light_complete = true;
            slot.chunk.version += 1;
            slot.chunk.dirty = true;
            slot.frame = None;
            updated = true;
        }
    }
    if updated && notify_clients {
        encode_chunk_for_viewers(world, opt_d, cp)
    } else {
        None
    }
}

pub(super) fn apply_relight_chunks(
    world: &mut World,
    opt_d: Option<DimensionId>,
    chunks: &[[i32; 2]],
    notify_clients: bool,
) -> Vec<(DimensionId, bytes::Bytes, Vec<usize>)> {
    let mut frames = Vec::new();
    for &[cx, cz] in chunks {
        let cp = ChunkPos::new(cx, cz);
        if let Some(mut slot) = world.chunks.remove(&cp) {
            let nb_refs: [Option<&rine_world::Chunk>; 8] = std::array::from_fn(|i| {
                let (dx, dz) = rine_world::light::NB_OFFSETS[i];
                world.chunks.get(&ChunkPos::new(cx + dx, cz + dz)).map(|s| &*s.chunk)
            });
            rine_world::light::light_chunk_with_neighbors(&mut slot.chunk, &nb_refs);
            slot.chunk.light_complete = true;
            slot.chunk.version += 1;
            slot.chunk.dirty = true;
            slot.frame = None;
            world.chunks.insert(cp, slot);
            if notify_clients {
                if let Some(pkt) = encode_chunk_for_viewers(world, opt_d, cp) {
                    frames.push(pkt);
                }
            }
        }
    }
    frames
}

pub(super) fn apply_set_mob_ai_state(
    entities: &mut Entities,
    players: &mut [Option<Player>],
    by_eid: &ahash::AHashMap<i32, usize>,
    entity_id: i32,
    no_ai: Option<bool>,
    persistent: Option<bool>,
    aware: Option<bool>,
    target_eid: Option<i32>,
) {
    let eid = resolve_eid(entity_id);
    let resolved_target = target_eid.map(|teid| {
        if teid == 0 {
            None
        } else {
            let rt = resolve_eid(teid);
            if let Some(&pslot) = by_eid.get(&rt) {
                Some(MobTarget::Player(pslot))
            } else {
                Some(MobTarget::Mob(rt))
            }
        }
    });
    let mut broadcast_no_ai: Option<(DimensionId, u8)> = None;
    if let Some(ent) = entities.get_mut(eid) {
        if let Kind::Mob(m) = &mut ent.kind {
            if let Some(nai) = no_ai {
                if m.no_ai != nai {
                    m.no_ai = nai;
                    let mf = (m.no_ai as u8) | ((m.left_handed as u8) << 1);
                    broadcast_no_ai = Some((ent.dim, mf));
                }
            }
            if let Some(p) = persistent {
                m.persistence_required = p;
            }
            if let Some(aw) = aware {
                if !aw {
                    m.nav.stop();
                }
            }
            if let Some(t) = resolved_target {
                m.target = t;
            }
        }
    }
    if let Some((dim, mf)) = broadcast_no_ai {
        let frame = crate::out::frame(crate::out::Meta::new(eid).byte(15, mf).finish());
        for p in players.iter_mut().flatten() {
            if p.dim == dim {
                p.send_frame(frame.clone());
            }
        }
    }
}

pub(super) fn apply_mutate_mob_goals(
    entities: &mut Entities,
    entity_id: i32,
    target_selector: bool,
    op: MobGoalOp,
) {
    let eid = resolve_eid(entity_id);
    if let Some(ent) = entities.get_mut(eid) {
        if let Kind::Mob(m) = &mut ent.kind {
            if target_selector {
                apply_goal_op(&mut m.targets, op);
            } else {
                apply_goal_op(&mut m.goals, op);
            }
        }
    }
}

fn apply_goal_op<const N: usize>(sel: &mut GoalSelector<N>, op: MobGoalOp) {
    match op {
        MobGoalOp::Clear => sel.clear(),
        MobGoalOp::RemoveKind { kind } => sel.remove_by_key(&kind),
        MobGoalOp::AddKind { priority, kind, speed } => {
            sel.add_from_key(priority, &kind, speed);
        }
        MobGoalOp::SetDisabledFlags { mask } => sel.disabled_flags = mask,
    }
}

pub(super) fn apply_mob_control(
    entities: &mut Entities,
    entity_id: i32,
    move_to: Option<[f64; 4]>,
    look_at: Option<[f64; 3]>,
    jump: bool,
    stop_nav: bool,
) {
    let eid = resolve_eid(entity_id);
    if let Some(ent) = entities.get_mut(eid) {
        if let Kind::Mob(m) = &mut ent.kind {
            if stop_nav {
                m.nav.stop();
            }
            if let Some([x, y, z, speed]) = move_to {
                let bx = x.floor() as i32;
                let by = y.floor() as i32;
                let bz = z.floor() as i32;
                m.nav.move_to([bx, by, bz], 1, speed);
                m.move_ctrl.set_wanted_pos(x, y, z, speed);
            }
            if let Some([lx, ly, lz]) = look_at {
                m.look_ctrl.set_look_at(lx, ly, lz, 30.0, 30.0);
            }
            if jump {
                m.jumping = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::apply_action;
    use crate::game::entity::Kind;
    use rine_plugin::{Action, MobGoalOp};
    use rine_world::ChunkPos;

    #[test]
    fn nms_world_biomes_light_and_mob_ai_actions_apply() {
        let mut g = crate::game::redstone::game_tests::setup("plugins-nms-world-ai");
        let cp = ChunkPos::of_block(g.spawn[0] as i32, g.spawn[2] as i32);

        apply_action(
            &mut g,
            Action::SetChunkBiomes {
                dim: "minecraft:overworld".into(),
                cx: cp.x,
                section_y: 4,
                cz: cp.z,
                biomes: vec![7u8; 64],
                notify_clients: false,
            },
        );
        assert_eq!(g.world.biome_at((cp.x << 4) + 2, 66, (cp.z << 4) + 2), 7);

        apply_action(
            &mut g,
            Action::SetSectionLight {
                dim: "minecraft:overworld".into(),
                cx: cp.x,
                section_y: 4,
                cz: cp.z,
                sky: false,
                data: vec![0xAAu8; 2048],
                notify_clients: false,
            },
        );
        let slot = g.world.chunks.get(&cp).unwrap();
        let sec = &slot.chunk.sections[(4 - slot.chunk.min_section_y()) as usize];
        assert_eq!(sec.block_light.as_ref().unwrap()[0], 0xAA);

        apply_action(
            &mut g,
            Action::RelightChunks {
                dim: "minecraft:overworld".into(),
                chunks: vec![[cp.x, cp.z]],
                notify_clients: false,
            },
        );
        assert!(g.world.chunks.get(&cp).unwrap().chunk.light_complete);

        let zombie_ty = rine_data::get().entities.by_name("zombie").unwrap().id as u16;
        let mob_eid = crate::game::entity::spawn_mob(&mut g, zombie_ty, [0.0, 64.0, 0.0]);
        apply_action(
            &mut g,
            Action::SetMobAiState {
                entity_id: mob_eid,
                no_ai: Some(true),
                persistent: Some(true),
                aware: None,
                target_eid: None,
            },
        );
        apply_action(
            &mut g,
            Action::MutateMobGoals {
                entity_id: mob_eid,
                target_selector: false,
                op: MobGoalOp::Clear,
            },
        );
        apply_action(
            &mut g,
            Action::MutateMobGoals {
                entity_id: mob_eid,
                target_selector: false,
                op: MobGoalOp::AddKind {
                    priority: 2,
                    kind: "look_at_player".into(),
                    speed: None,
                },
            },
        );
        apply_action(
            &mut g,
            Action::MobControl {
                entity_id: mob_eid,
                move_to: Some([12.5, 64.0, 8.5, 1.25]),
                look_at: Some([12.5, 65.5, 8.5]),
                jump: true,
                stop_nav: false,
            },
        );
        let ent = g.entities.get(mob_eid).unwrap();
        let Kind::Mob(m) = &ent.kind else { panic!("expected Mob") };
        assert!(m.no_ai);
        assert!(m.persistence_required);
        assert_eq!(m.goals.len, 1);
        assert_eq!(m.nav.target_pos, Some([12, 64, 8]));
        assert!(m.jumping);
    }
}
