//! Parallel O(N) entity-entity pushing and entity cramming (`LivingEntity.pushEntities` / `Entity.push`).
//!
//! Uses a sorted flat 2x2x2-block cell index reused across ticks (`PushScratch`), avoiding
//! per-tick heap allocations and O(N^2) pairwise scans.

use super::mobs::next_int;
use crate::game::entity::{Ent, Kind};
use crate::game::player::Player;
use rayon::prelude::*;

#[derive(Clone, Copy)]
pub struct PushSnap {
    pub ent_idx: usize,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub hw: f64,
    pub h: f64,
    pub is_mob: bool,
}

#[derive(Default)]
pub struct PushScratch {
    pub snaps: Vec<PushSnap>,
    pub cells: Vec<([i32; 3], u32)>,
}

#[inline]
fn cell_of(v: f64) -> i32 {
    (v * 0.5).floor() as i32
}

/// Computes vanilla `Entity.push` separation velocities and `max_entity_cramming` triggers in parallel.
/// Returns `(ent_idx, cramming_damage)` pairs to apply after velocity updates.
pub fn run_push_and_cramming(
    list: &mut [Ent],
    players: &[Option<Player>],
    scratch: &mut PushScratch,
    max_cramming: i32,
) -> Vec<(usize, f32)> {
    scratch.snaps.clear();
    scratch.cells.clear();

    for (idx, e) in list.iter().enumerate() {
        if e.removed {
            continue;
        }
        let Kind::Mob(m) = &e.kind else { continue };
        if m.dead {
            continue;
        }
        let (w, h) = e.size();
        let hw = w * 0.5;
        let s_idx = scratch.snaps.len() as u32;
        scratch.snaps.push(PushSnap {
            ent_idx: idx,
            x: e.pos[0],
            y: e.pos[1],
            z: e.pos[2],
            hw,
            h,
            is_mob: true,
        });
        let cx0 = cell_of(e.pos[0] - hw);
        let cx1 = cell_of(e.pos[0] + hw);
        let cy0 = cell_of(e.pos[1]);
        let cy1 = cell_of(e.pos[1] + h);
        let cz0 = cell_of(e.pos[2] - hw);
        let cz1 = cell_of(e.pos[2] + hw);
        for cx in cx0..=cx1 {
            for cy in cy0..=cy1 {
                for cz in cz0..=cz1 {
                    scratch.cells.push(([cx, cy, cz], s_idx));
                }
            }
        }
    }

    if scratch.snaps.is_empty() {
        return Vec::new();
    }

    for p in players.iter().flatten() {
        if p.dead || p.gamemode == 3 {
            continue;
        }
        let s_idx = scratch.snaps.len() as u32;
        let (hw, h) = (0.3, 1.8);
        scratch.snaps.push(PushSnap {
            ent_idx: usize::MAX,
            x: p.pos[0],
            y: p.pos[1],
            z: p.pos[2],
            hw,
            h,
            is_mob: false,
        });
        let cx0 = cell_of(p.pos[0] - hw);
        let cx1 = cell_of(p.pos[0] + hw);
        let cy0 = cell_of(p.pos[1]);
        let cy1 = cell_of(p.pos[1] + h);
        let cz0 = cell_of(p.pos[2] - hw);
        let cz1 = cell_of(p.pos[2] + hw);
        for cx in cx0..=cx1 {
            for cy in cy0..=cy1 {
                for cz in cz0..=cz1 {
                    scratch.cells.push(([cx, cy, cz], s_idx));
                }
            }
        }
    }

    if scratch.snaps.len() <= 1 {
        return Vec::new();
    }
    if scratch.cells.len() > 1 {
        scratch.cells.sort_unstable_by_key(|c| c.0);
    }

    let snaps = &scratch.snaps;
    let cells = &scratch.cells;

    let deltas: Vec<(usize, f64, f64, bool)> = (0..snaps.len())
        .into_par_iter()
        .filter_map(|ai| {
            let a = &snaps[ai];
            if !a.is_mob {
                return None;
            }
            let ax0 = a.x - a.hw;
            let ax1 = a.x + a.hw;
            let ay0 = a.y;
            let ay1 = a.y + a.h;
            let az0 = a.z - a.hw;
            let az1 = a.z + a.hw;

            let cx0 = cell_of(ax0);
            let cx1 = cell_of(ax1);
            let cy0 = cell_of(ay0);
            let cy1 = cell_of(ay1);
            let cz0 = cell_of(az0);
            let cz1 = cell_of(az1);

            let single_cell = cx0 == cx1 && cy0 == cy1 && cz0 == cz1;
            let mut seen_stack = [u32::MAX; 48];
            let mut seen_len = 0usize;
            let mut seen_heap: Vec<u32> = Vec::new();

            let mut push_x = 0.0_f64;
            let mut push_z = 0.0_f64;
            let mut overlaps = 0usize;

            for cx in cx0..=cx1 {
                for cy in cy0..=cy1 {
                    for cz in cz0..=cz1 {
                        let key = [cx, cy, cz];
                        let start = cells.partition_point(|(k, _)| *k < key);
                        for (k, bi) in &cells[start..] {
                            if *k != key {
                                break;
                            }
                            let bi_usize = *bi as usize;
                            if bi_usize == ai {
                                continue;
                            }
                            if !single_cell {
                                if seen_stack[..seen_len].contains(bi) || seen_heap.contains(bi) {
                                    continue;
                                }
                                if seen_len < seen_stack.len() {
                                    seen_stack[seen_len] = *bi;
                                    seen_len += 1;
                                } else {
                                    seen_heap.push(*bi);
                                }
                            }
                            let b = &snaps[bi_usize];
                            if ax0 >= b.x + b.hw
                                || ax1 <= b.x - b.hw
                                || ay0 >= b.y + b.h
                                || ay1 <= b.y
                                || az0 >= b.z + b.hw
                                || az1 <= b.z - b.hw
                            {
                                continue;
                            }
                            overlaps += 1;
                            let mut xa = b.x - a.x;
                            let mut za = b.z - a.z;
                            let mut dd = xa.abs().max(za.abs());
                            if dd >= 0.01 {
                                dd = dd.sqrt();
                                xa /= dd;
                                za /= dd;
                                let pow = (1.0 / dd).min(1.0);
                                xa *= pow * 0.05;
                                za *= pow * 0.05;
                                // Both mob-mob entities run `push(other)` in vanilla;
                                // player-mob push is accumulated once for the mob side.
                                let mult = if b.is_mob { 2.0 } else { 1.0 };
                                push_x -= xa * mult;
                                push_z -= za * mult;
                            }
                        }
                    }
                }
            }

            let crammed = max_cramming > 0 && overlaps > (max_cramming - 1) as usize;
            if push_x == 0.0 && push_z == 0.0 && !crammed {
                None
            } else {
                Some((a.ent_idx, push_x, push_z, crammed))
            }
        })
        .collect();

    let mut hurt_cram = Vec::new();
    for (ent_idx, px, pz, crammed) in deltas {
        let e = &mut list[ent_idx];
        e.vel[0] += px;
        e.vel[2] += pz;
        if crammed {
            if let Kind::Mob(m) = &mut e.kind {
                if next_int(&mut m.rng, 4) == 0 {
                    hurt_cram.push((ent_idx, 6.0));
                }
            }
        }
    }
    hurt_cram
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::entity::Kind;
    use uuid::Uuid;

    #[test]
    fn entity_pushing_separates_mobs_and_crams_past_limit() {
        rine_data::init();
        let zombie_ty = rine_data::get().entities.id("zombie").unwrap() as u16;
        let mut scratch = PushScratch::default();
        let mut ents = Vec::new();
        // 2 mobs 0.2 blocks apart -> push apart in opposite X directions
        let mut e0 = Ent::new(1, Uuid::nil(), zombie_ty, Kind::Mob(Box::new(super::super::MobState::new(zombie_ty))), [0.0, 64.0, 0.0], [0.0; 3]);
        let mut e1 = Ent::new(2, Uuid::nil(), zombie_ty, Kind::Mob(Box::new(super::super::MobState::new(zombie_ty))), [0.2, 64.0, 0.0], [0.0; 3]);
        e0.pos = [0.0, 64.0, 0.0];
        e1.pos = [0.2, 64.0, 0.0];
        ents.push(e0);
        ents.push(e1);
        let hurt = run_push_and_cramming(&mut ents, &[], &mut scratch, 24);
        assert!(hurt.is_empty());
        assert!(ents[0].vel[0] < 0.0 && ents[1].vel[0] > 0.0, "overlapping mobs must push apart cleanly");

        // Pack 10 zombies into the same spot with max_cramming=4 -> triggers cramming damage (~25% per mob per tick)
        let mut packed = Vec::new();
        for i in 0..10 {
            let x = (i as f64) * 0.02;
            packed.push(Ent::new(i + 10, Uuid::nil(), zombie_ty, Kind::Mob(Box::new(super::super::MobState::new(zombie_ty))), [x, 64.0, 0.0], [0.0; 3]));
        }
        let mut saw_cram = false;
        for _ in 0..16 {
            let hits = run_push_and_cramming(&mut packed, &[], &mut scratch, 4);
            if !hits.is_empty() {
                saw_cram = true;
                assert!(hits.iter().all(|&(_, dmg)| dmg == 6.0));
                break;
            }
        }
        assert!(saw_cram, "packed mobs exceeding max_cramming must receive cramming damage");
    }
}
