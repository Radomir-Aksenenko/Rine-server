//! Parallel O(N) entity-entity pushing and entity cramming (`LivingEntity.pushEntities` / `Entity.push`).
//!
//! Uses a flat zero-sort CSR 2x2x2-block spatial grid (`PushScratch`), zero hash lookups
//! in the parallel worker pass, and O(1) minimum-shared-cell deduplication.

use super::mobs::next_int;
use crate::game::entity::{Ent, Kind};
use crate::game::player::Player;
use ahash::{AHashMap, AHashSet};
use rayon::prelude::*;
use rine_world::ChunkPos;

#[derive(Clone, Copy)]
pub struct PushSnap {
    pub ent_idx: usize,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub hw: f64,
    pub h: f64,
    pub cx0: i32,
    pub cy0: i32,
    pub cz0: i32,
    pub cell_start: u32,
    pub cell_len: u16,
    pub is_mob: bool,
}

#[derive(Default)]
pub struct PushScratch {
    pub snaps: Vec<PushSnap>,
    cell_map: AHashMap<[i32; 3], u32>,
    cell_coords: Vec<[i32; 3]>,
    cell_counts: Vec<u32>,
    cell_entries: Vec<(u32, u32)>,
    snap_cids: Vec<u32>,
    cell_starts: Vec<u32>,
    cell_cursors: Vec<u32>,
    cell_items: Vec<u32>,
    deltas: Vec<(usize, f64, f64, bool)>,
    hurt_cram: Vec<(usize, f32)>,
}

#[inline]
fn cell_of(v: f64) -> i32 {
    (v * 0.5).floor() as i32
}

#[inline]
fn insert_mob_snap(scratch: &mut PushScratch, ent_idx: usize, x: f64, y: f64, z: f64, hw: f64, h: f64) {
    let cx0 = cell_of(x - hw);
    let cx1 = cell_of(x + hw);
    let cy0 = cell_of(y);
    let cy1 = cell_of(y + h);
    let cz0 = cell_of(z - hw);
    let cz1 = cell_of(z + hw);
    let s_idx = scratch.snaps.len() as u32;
    let cell_start = scratch.snap_cids.len() as u32;
    for cx in cx0..=cx1 {
        for cy in cy0..=cy1 {
            for cz in cz0..=cz1 {
                let key = [cx, cy, cz];
                let cid = if let Some(&existing) = scratch.cell_map.get(&key) {
                    existing
                } else {
                    let next_id = scratch.cell_counts.len() as u32;
                    scratch.cell_map.insert(key, next_id);
                    scratch.cell_coords.push(key);
                    scratch.cell_counts.push(0);
                    next_id
                };
                scratch.cell_counts[cid as usize] += 1;
                scratch.cell_entries.push((cid, s_idx));
                scratch.snap_cids.push(cid);
            }
        }
    }
    let cell_len = (scratch.snap_cids.len() as u32 - cell_start) as u16;
    scratch.snaps.push(PushSnap {
        ent_idx,
        x,
        y,
        z,
        hw,
        h,
        cx0,
        cy0,
        cz0,
        cell_start,
        cell_len,
        is_mob: true,
    });
}

#[inline]
fn insert_player_snap_if_occupied(scratch: &mut PushScratch, x: f64, y: f64, z: f64, hw: f64, h: f64) {
    let cx0 = cell_of(x - hw);
    let cx1 = cell_of(x + hw);
    let cy0 = cell_of(y);
    let cy1 = cell_of(y + h);
    let cz0 = cell_of(z - hw);
    let cz1 = cell_of(z + hw);
    let s_idx = scratch.snaps.len() as u32;
    let mut inserted = false;
    for cx in cx0..=cx1 {
        for cy in cy0..=cy1 {
            for cz in cz0..=cz1 {
                // Only populate cells that already hold at least one mob (players never push players,
                // and any mob-player pair's minimum shared cell is present in cell_map from pass 1a).
                if let Some(&cid) = scratch.cell_map.get(&[cx, cy, cz]) {
                    scratch.cell_counts[cid as usize] += 1;
                    scratch.cell_entries.push((cid, s_idx));
                    inserted = true;
                }
            }
        }
    }
    if inserted {
        scratch.snaps.push(PushSnap {
            ent_idx: usize::MAX,
            x,
            y,
            z,
            hw,
            h,
            cx0,
            cy0,
            cz0,
            cell_start: 0,
            cell_len: 0,
            is_mob: false,
        });
    }
}

/// Computes vanilla `Entity.push` separation velocities and `max_entity_cramming` triggers in parallel.
/// Returns a borrowed slice of `(ent_idx, cramming_damage)` pairs stored in `scratch`.
pub fn run_push_and_cramming<'a>(
    list: &mut [Ent],
    players: &[Option<Player>],
    sim_chunks: Option<&AHashSet<ChunkPos>>,
    scratch: &'a mut PushScratch,
    max_cramming: i32,
) -> &'a [(usize, f32)] {
    scratch.snaps.clear();
    scratch.cell_map.clear();
    scratch.cell_coords.clear();
    scratch.cell_counts.clear();
    scratch.cell_entries.clear();
    scratch.snap_cids.clear();
    scratch.hurt_cram.clear();

    for (idx, e) in list.iter().enumerate() {
        if e.removed {
            continue;
        }
        if let Some(sc) = sim_chunks {
            if !sc.contains(&e.chunk()) {
                continue;
            }
        }
        let Kind::Mob(m) = &e.kind else { continue };
        if m.dead {
            continue;
        }
        let (w, h) = e.size();
        insert_mob_snap(scratch, idx, e.pos[0], e.pos[1], e.pos[2], w * 0.5, h);
    }

    let mob_snaps_len = scratch.snaps.len();
    if mob_snaps_len == 0 {
        return &scratch.hurt_cram;
    }

    for p in players.iter().flatten() {
        if p.dead || p.gamemode == 3 {
            continue;
        }
        insert_player_snap_if_occupied(scratch, p.pos[0], p.pos[1], p.pos[2], 0.3, 1.8);
    }

    if scratch.snaps.len() <= 1 {
        return &scratch.hurt_cram;
    }

    // Build flat CSR buckets without sorting
    let num_cells = scratch.cell_counts.len();
    scratch.cell_starts.clear();
    scratch.cell_starts.reserve(num_cells + 1);
    let mut sum = 0u32;
    scratch.cell_starts.push(0);
    for &cnt in &scratch.cell_counts {
        sum += cnt;
        scratch.cell_starts.push(sum);
    }
    scratch.cell_cursors.clear();
    scratch.cell_cursors.extend_from_slice(&scratch.cell_starts[..num_cells]);
    scratch.cell_items.resize(scratch.cell_entries.len(), 0);
    for &(cid, s_idx) in &scratch.cell_entries {
        let dst = &mut scratch.cell_cursors[cid as usize];
        scratch.cell_items[*dst as usize] = s_idx;
        *dst += 1;
    }

    scratch.deltas.clear();
    scratch.deltas.resize(mob_snaps_len, (usize::MAX, 0.0, 0.0, false));

    let snaps = &scratch.snaps;
    let cell_coords = &scratch.cell_coords;
    let snap_cids = &scratch.snap_cids;
    let cell_starts = &scratch.cell_starts;
    let cell_items = &scratch.cell_items;

    scratch.deltas.par_iter_mut().enumerate().for_each(|(ai, out)| {
        let a = &snaps[ai];
        let ax0 = a.x - a.hw;
        let ax1 = a.x + a.hw;
        let ay0 = a.y;
        let ay1 = a.y + a.h;
        let az0 = a.z - a.hw;
        let az1 = a.z + a.hw;

        let mut push_x = 0.0_f64;
        let mut push_z = 0.0_f64;
        let mut overlaps = 0usize;

        let c_start = a.cell_start as usize;
        let c_end = c_start + a.cell_len as usize;
        for &cid in &snap_cids[c_start..c_end] {
            let start = cell_starts[cid as usize] as usize;
            let end = cell_starts[cid as usize + 1] as usize;
            if end - start <= 1 {
                continue;
            }
            let [cx, cy, cz] = cell_coords[cid as usize];
            for &bi in &cell_items[start..end] {
                let bi_usize = bi as usize;
                if bi_usize == ai {
                    continue;
                }
                let b = &snaps[bi_usize];
                // O(1) dedup: visit each pair (ai, bi) solely in the minimum shared cell
                if cx != a.cx0.max(b.cx0) || cy != a.cy0.max(b.cy0) || cz != a.cz0.max(b.cz0) {
                    continue;
                }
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
                    let mult = if b.is_mob { 2.0 } else { 1.0 };
                    push_x -= xa * mult;
                    push_z -= za * mult;
                }
            }
        }

        let crammed = max_cramming > 0 && overlaps > (max_cramming - 1) as usize;
        if push_x != 0.0 || push_z != 0.0 || crammed {
            *out = (a.ent_idx, push_x, push_z, crammed);
        }
    });

    for &(ent_idx, px, pz, crammed) in &scratch.deltas {
        if ent_idx == usize::MAX {
            continue;
        }
        let e = &mut list[ent_idx];
        e.vel[0] += px;
        e.vel[2] += pz;
        if crammed {
            if let Kind::Mob(m) = &mut e.kind {
                if next_int(&mut m.rng, 4) == 0 {
                    scratch.hurt_cram.push((ent_idx, 6.0));
                }
            }
        }
    }
    &scratch.hurt_cram
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::entity::Kind;
    use crate::net::{offline_uuid, ClientInfo, Out};
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::Arc;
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
        let hurt = run_push_and_cramming(&mut ents, &[], None, &mut scratch, 24);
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
            let hits = run_push_and_cramming(&mut packed, &[], None, &mut scratch, 4);
            if !hits.is_empty() {
                saw_cram = true;
                assert!(hits.iter().all(|&(_, dmg)| dmg == 6.0));
                break;
            }
        }
        assert!(saw_cram, "packed mobs exceeding max_cramming must receive cramming damage");
    }

    #[test]
    fn push_dedup_exact_across_cell_boundaries() {
        rine_data::init();
        let zombie_ty = rine_data::get().entities.id("zombie").unwrap() as u16;
        let mut ents = Vec::new();
        // 120 zombies straddling the 2x2x2 cell boundary at x=2.0, y=64.0..65.95, z=2.0
        for i in 0..120 {
            let x = 1.65 + ((i % 10) as f64) * 0.08;
            let y = 63.9 + ((i / 60) as f64) * 0.25;
            let z = 1.65 + (((i / 10) % 6) as f64) * 0.12;
            ents.push(Ent::new(100 + i, Uuid::nil(), zombie_ty, Kind::Mob(Box::new(super::super::MobState::new(zombie_ty))), [x, y, z], [0.0; 3]));
        }

        let mk_player = |eid: i32, name: &str, pos: [f64; 3]| -> Option<Player> {
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
            let (_in_tx, in_rx) = crossbeam_channel::unbounded();
            let p = Player::new(
                crate::net::NewPlayer {
                    uuid: offline_uuid(name),
                    name: name.to_string(),
                    properties: Vec::new(),
                    info: ClientInfo::default(),
                    addr: "127.0.0.1:1".parse().unwrap(),
                    inbound: in_rx,
                    outbound: tx,
                    alive: Arc::new(AtomicBool::new(true)),
                    backlog: Arc::new(AtomicUsize::new(0)),
                    saved: None,
                },
                eid as usize,
                eid,
                pos,
                0,
                8,
            );
            Some(p)
        };
        let players = vec![
            mk_player(1, "p0", [2.0, 64.0, 2.0]),
            mk_player(2, "p1", [2.25, 64.0, 1.9]),
        ];

        // Compute brute-force O(N^2) reference velocities
        let mut expected = vec![[0.0_f64; 2]; ents.len()];
        for ai in 0..ents.len() {
            let a = &ents[ai];
            let (aw, ah) = a.size();
            let ahw = aw * 0.5;
            let ax0 = a.pos[0] - ahw;
            let ax1 = a.pos[0] + ahw;
            let ay0 = a.pos[1];
            let ay1 = a.pos[1] + ah;
            let az0 = a.pos[2] - ahw;
            let az1 = a.pos[2] + ahw;
            let mut px = 0.0;
            let mut pz = 0.0;
            for bi in 0..ents.len() {
                if ai == bi {
                    continue;
                }
                let b = &ents[bi];
                let (bw, bh) = b.size();
                let bhw = bw * 0.5;
                if ax0 >= b.pos[0] + bhw || ax1 <= b.pos[0] - bhw || ay0 >= b.pos[1] + bh || ay1 <= b.pos[1] || az0 >= b.pos[2] + bhw || az1 <= b.pos[2] - bhw {
                    continue;
                }
                let mut xa = b.pos[0] - a.pos[0];
                let mut za = b.pos[2] - a.pos[2];
                let mut dd = xa.abs().max(za.abs());
                if dd >= 0.01 {
                    dd = dd.sqrt();
                    xa /= dd;
                    za /= dd;
                    let pow = (1.0 / dd).min(1.0);
                    px -= xa * pow * 0.05 * 2.0;
                    pz -= za * pow * 0.05 * 2.0;
                }
            }
            for p in players.iter().flatten() {
                let bhw = 0.3;
                let bh = 1.8;
                if ax0 >= p.pos[0] + bhw || ax1 <= p.pos[0] - bhw || ay0 >= p.pos[1] + bh || ay1 <= p.pos[1] || az0 >= p.pos[2] + bhw || az1 <= p.pos[2] - bhw {
                    continue;
                }
                let mut xa = p.pos[0] - a.pos[0];
                let mut za = p.pos[2] - a.pos[2];
                let mut dd = xa.abs().max(za.abs());
                if dd >= 0.01 {
                    dd = dd.sqrt();
                    xa /= dd;
                    za /= dd;
                    let pow = (1.0 / dd).min(1.0);
                    px -= xa * pow * 0.05;
                    pz -= za * pow * 0.05;
                }
            }
            expected[ai] = [px, pz];
        }

        let mut scratch = PushScratch::default();
        let _ = run_push_and_cramming(&mut ents, &players, None, &mut scratch, 200);
        for (i, e) in ents.iter().enumerate() {
            assert!((e.vel[0] - expected[i][0]).abs() < 1e-12, "mob {i} vx mismatch: {} vs {}", e.vel[0], expected[i][0]);
            assert!((e.vel[2] - expected[i][1]).abs() < 1e-12, "mob {i} vz mismatch: {} vs {}", e.vel[2], expected[i][1]);
        }
    }
}
