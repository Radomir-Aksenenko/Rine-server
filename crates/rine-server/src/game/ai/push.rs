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
use std::cell::RefCell;
use std::sync::OnceLock;

const NO_TEAM: u32 = u32::MAX;

/// O(1) lookup for Vanilla 26.3 `#minecraft:climbable` blocks (`LivingEntity.onClimbable`):
/// mobs/players on climbable blocks are exempt from entity cramming and pushing.
#[inline]
pub fn is_climbable_block(block_id: u16) -> bool {
    static LUT: OnceLock<Vec<bool>> = OnceLock::new();
    let table = LUT.get_or_init(|| {
        let blocks = &rine_data::get().blocks;
        let mut v = vec![false; blocks.blocks.len()];
        for name in [
            "ladder",
            "vine",
            "scaffolding",
            "weeping_vines",
            "weeping_vines_plant",
            "twisting_vines",
            "twisting_vines_plant",
            "cave_vines",
            "cave_vines_plant",
        ] {
            if let Some(b) = blocks.block(name) {
                if let Some(slot) = v.get_mut(b.id as usize) {
                    *slot = true;
                }
            }
        }
        v
    });
    table.get(block_id as usize).copied().unwrap_or(false)
}

/// Returns `true` when two entities share a vehicle or one is the vehicle of the other
/// (`Entity.isPassengerOfSameVehicle`).
#[inline]
pub const fn same_vehicle_pair(a_eid: i32, a_veh: i32, b_eid: i32, b_veh: i32) -> bool {
    (a_veh != 0 && (a_veh == b_eid || a_veh == b_veh)) || (b_veh != 0 && b_veh == a_eid)
}

/// Vanilla 26.3 `Entity.canBeCollidedWith`: boats, living shulkers, and living adult happy ghasts
/// provide a solid top AABB that players and mobs can stand on.
#[inline]
pub fn can_be_collided_with(e: &Ent) -> bool {
    if e.removed {
        return false;
    }
    match &e.kind {
        Kind::Boat(_) => true,
        Kind::Mob(m) if !m.dead => {
            static SOLID_TYS: OnceLock<(u16, u16)> = OnceLock::new();
            let &(shulker_ty, happy_ghast_ty) = SOLID_TYS.get_or_init(|| {
                let ents = &rine_data::get().entities;
                (
                    ents.id("shulker").map_or(u16::MAX, |i| i as u16),
                    ents.id("happy_ghast").map_or(u16::MAX, |i| i as u16),
                )
            });
            e.ty == shulker_ty || (e.ty == happy_ghast_ty && !m.is_baby)
        }
        _ => false,
    }
}

/// Returns the solid world-space bounding box `(min, max)` of an entity if `can_be_collided_with(e)`.
#[inline]
pub fn solid_entity_top_aabb(e: &Ent) -> Option<([f64; 3], [f64; 3])> {
    if !can_be_collided_with(e) {
        return None;
    }
    let (w, h) = e.size();
    let hw = w * 0.5;
    Some((
        [e.pos[0] - hw, e.pos[1], e.pos[2] - hw],
        [e.pos[0] + hw, e.pos[1] + h, e.pos[2] + hw],
    ))
}

/// Resolves landing / standing on top of solid-top entities (`boat`, `shulker`, adult `happy_ghast`).
/// Returns `true` if `pos` was supported by a solid entity top surface.
pub fn resolve_solid_entity_standing(
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    on_ground: &mut bool,
    half_w: f64,
    prev_y: f64,
    self_eid: i32,
    entities: &[Ent],
) -> bool {
    if vel[1] > 0.0 {
        return false;
    }
    let mut best_y: Option<f64> = None;
    for e in entities {
        if e.eid == self_eid {
            continue;
        }
        let Some((emin, emax)) = solid_entity_top_aabb(e) else { continue };
        if pos[0] + half_w <= emin[0]
            || pos[0] - half_w >= emax[0]
            || pos[2] + half_w <= emin[2]
            || pos[2] - half_w >= emax[2]
        {
            continue;
        }
        let top_y = emax[1];
        if prev_y >= top_y - 0.15 && pos[1] <= top_y + 1.0e-4 && pos[1] >= emin[1] {
            best_y = Some(best_y.map_or(top_y, |cur| cur.max(top_y)));
        }
    }
    if let Some(top) = best_y {
        pos[1] = top;
        vel[1] = 0.0;
        *on_ground = true;
        true
    } else {
        false
    }
}

/// Thread-local cache of non-empty team memberships for zero-alloc collision checks on the game thread.
#[derive(Default)]
struct TeamCollCache {
    by_name: AHashMap<String, (u32, u8)>,
    by_uuid: AHashMap<uuid::Uuid, (u32, u8)>,
}

thread_local! {
    static TEAM_COLL_CACHE: RefCell<TeamCollCache> = RefCell::new(TeamCollCache::default());
}

/// Replaces the thread-local team collision lookup cache from `scoreboard` whenever teams change.
/// When no team has a non-`always` collision rule, the cache stays empty for a 1-branch fast path.
pub fn sync_team_collision_cache<'a>(entries: impl Iterator<Item = (&'a str, u32, u8)>) {
    TEAM_COLL_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        cache.by_name.clear();
        cache.by_uuid.clear();
        let mut any_non_always = false;
        let mut tmp: Vec<(&str, u32, u8)> = Vec::new();
        for (holder, tid, rule) in entries {
            if rule != 0 {
                any_non_always = true;
            }
            tmp.push((holder, tid, rule));
        }
        if !any_non_always {
            return;
        }
        for (holder, tid, rule) in tmp {
            if let Ok(u) = uuid::Uuid::parse_str(holder) {
                cache.by_uuid.insert(u, (tid, rule));
            } else {
                cache.by_name.insert(holder.to_string(), (tid, rule));
            }
        }
    });
}

/// Exact vanilla `EntitySelector.pushableBy` (`Team.CollisionRule`):
/// `0 = always`, `1 = never`, `2 = pushOtherTeams`, `3 = pushOwnTeam`.
#[inline]
pub fn can_push_pair(a_tid: u32, a_rule: u8, b_tid: u32, b_rule: u8) -> bool {
    if a_rule == 1 || b_rule == 1 {
        return false;
    }
    if a_rule == 0 && b_rule == 0 {
        return true;
    }
    let same = a_tid != NO_TEAM && a_tid == b_tid;
    (a_rule != 3 && b_rule != 3 || !same) && (a_rule != 2 && b_rule != 2 || same)
}

#[derive(Clone, Copy)]
pub struct PushSnap {
    pub ent_idx: usize,
    pub eid: i32,
    pub vehicle_eid: i32,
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
    pub team_id: u32,
    pub coll_rule: u8,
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
#[allow(clippy::too_many_arguments)]
fn insert_mob_snap(
    scratch: &mut PushScratch,
    ent_idx: usize,
    eid: i32,
    vehicle_eid: i32,
    x: f64,
    y: f64,
    z: f64,
    hw: f64,
    h: f64,
    team_id: u32,
    coll_rule: u8,
) {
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
        eid,
        vehicle_eid,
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
        team_id,
        coll_rule,
    });
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn insert_pusher_snap_if_occupied(
    scratch: &mut PushScratch,
    eid: i32,
    vehicle_eid: i32,
    x: f64,
    y: f64,
    z: f64,
    hw: f64,
    h: f64,
    team_id: u32,
    coll_rule: u8,
) {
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
                // Only populate cells that already hold at least one mob (any mob-pusher pair's
                // minimum shared cell is present in cell_map from pass 1a).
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
            eid,
            vehicle_eid,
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
            team_id,
            coll_rule,
        });
    }
}

/// Computes vanilla `Entity.push` separation velocities and `max_entity_cramming` triggers in parallel,
/// honoring `Team.collisionRule` via the thread-local cache synced by `scoreboard`.
/// Returns a borrowed slice of `(ent_idx, cramming_damage)` pairs stored in `scratch`.
pub fn run_push_and_cramming<'a>(
    list: &mut [Ent],
    players: &[Option<Player>],
    sim_chunks: Option<&AHashSet<ChunkPos>>,
    scratch: &'a mut PushScratch,
    max_cramming: i32,
) -> &'a [(usize, f32)] {
    run_push_and_cramming_full(list, players, sim_chunks, scratch, max_cramming, |_, _| false)
}

/// Full vanilla `LivingEntity.pushEntities` pass with climbable-block immunity (`!this.onClimbable()`),
/// boats/minecarts as cramming pushers, passenger/same-vehicle exclusion, and `Team.collisionRule`.
pub fn run_push_and_cramming_full<'a, C>(
    list: &mut [Ent],
    players: &[Option<Player>],
    sim_chunks: Option<&AHashSet<ChunkPos>>,
    scratch: &'a mut PushScratch,
    max_cramming: i32,
    is_mob_climbable: C,
) -> &'a [(usize, f32)]
where
    C: Fn(rine_world::DimensionId, [f64; 3]) -> bool,
{
    TEAM_COLL_CACHE.with(|c| {
        let cache = c.borrow();
        let active = !cache.by_name.is_empty() || !cache.by_uuid.is_empty();
        run_push_and_cramming_with_teams_and_climbable(
            list,
            players,
            sim_chunks,
            scratch,
            max_cramming,
            |name, uuid| {
                if !active {
                    return None;
                }
                if let Some(u) = uuid {
                    cache.by_uuid.get(&u).copied()
                } else {
                    cache.by_name.get(name).copied()
                }
            },
            is_mob_climbable,
        )
    })
}

/// Variant of `run_push_and_cramming` taking an explicit `(holder_name, entity_uuid) -> Option<(team_id, collision_rule)>` lookup.
pub fn run_push_and_cramming_with_teams<'a, F>(
    list: &mut [Ent],
    players: &[Option<Player>],
    sim_chunks: Option<&AHashSet<ChunkPos>>,
    scratch: &'a mut PushScratch,
    max_cramming: i32,
    team_of: F,
) -> &'a [(usize, f32)]
where
    F: Fn(&str, Option<uuid::Uuid>) -> Option<(u32, u8)>,
{
    run_push_and_cramming_with_teams_and_climbable(list, players, sim_chunks, scratch, max_cramming, team_of, |_, _| false)
}

/// Full vanilla `LivingEntity.pushEntities` pass with per-dimension `EntityTicking` predicate.
pub fn run_push_and_cramming_ticking<'a, C, T>(
    list: &mut [Ent],
    players: &[Option<Player>],
    scratch: &'a mut PushScratch,
    max_cramming: i32,
    is_mob_climbable: C,
    is_entity_ticking: T,
) -> &'a [(usize, f32)]
where
    C: Fn(rine_world::DimensionId, [f64; 3]) -> bool,
    T: Fn(rine_world::DimensionId, ChunkPos) -> bool,
{
    TEAM_COLL_CACHE.with(|c| {
        let cache = c.borrow();
        let active = !cache.by_name.is_empty() || !cache.by_uuid.is_empty();
        run_push_and_cramming_inner(
            list,
            players,
            scratch,
            max_cramming,
            |name, uuid| {
                if !active {
                    return None;
                }
                if let Some(u) = uuid {
                    cache.by_uuid.get(&u).copied()
                } else {
                    cache.by_name.get(name).copied()
                }
            },
            is_mob_climbable,
            is_entity_ticking,
        )
    })
}

/// Core parallel push & cramming pass with explicit team and climbable-block callbacks.
pub fn run_push_and_cramming_with_teams_and_climbable<'a, F, C>(
    list: &mut [Ent],
    players: &[Option<Player>],
    sim_chunks: Option<&AHashSet<ChunkPos>>,
    scratch: &'a mut PushScratch,
    max_cramming: i32,
    team_of: F,
    is_mob_climbable: C,
) -> &'a [(usize, f32)]
where
    F: Fn(&str, Option<uuid::Uuid>) -> Option<(u32, u8)>,
    C: Fn(rine_world::DimensionId, [f64; 3]) -> bool,
{
    run_push_and_cramming_inner(list, players, scratch, max_cramming, team_of, is_mob_climbable, |_, cp| {
        sim_chunks.is_none_or(|sc| sc.contains(&cp))
    })
}

fn run_push_and_cramming_inner<'a, F, C, T>(
    list: &mut [Ent],
    players: &[Option<Player>],
    scratch: &'a mut PushScratch,
    max_cramming: i32,
    team_of: F,
    is_mob_climbable: C,
    is_entity_ticking: T,
) -> &'a [(usize, f32)]
where
    F: Fn(&str, Option<uuid::Uuid>) -> Option<(u32, u8)>,
    C: Fn(rine_world::DimensionId, [f64; 3]) -> bool,
    T: Fn(rine_world::DimensionId, ChunkPos) -> bool,
{
    scratch.snaps.clear();
    scratch.cell_map.clear();
    scratch.cell_coords.clear();
    scratch.cell_counts.clear();
    scratch.cell_entries.clear();
    scratch.snap_cids.clear();
    scratch.hurt_cram.clear();

    for (idx, e) in list.iter().enumerate() {
        if e.removed || e.vehicle_eid != 0 {
            continue;
        }
        if !is_entity_ticking(e.dim, e.chunk()) {
            continue;
        }
        let Kind::Mob(m) = &e.kind else { continue };
        if m.dead || is_mob_climbable(e.dim, e.pos) {
            continue;
        }
        let (w, h) = e.size();
        let (tid, rule) = team_of("", Some(e.uuid)).unwrap_or((NO_TEAM, 0));
        insert_mob_snap(scratch, idx, e.eid, e.vehicle_eid, e.pos[0], e.pos[1], e.pos[2], w * 0.5, h, tid, rule);
    }

    let mob_snaps_len = scratch.snaps.len();
    if mob_snaps_len == 0 {
        return &scratch.hurt_cram;
    }

    // Vanilla `LivingEntity.pushEntities`: boats and minecarts are `isPushable()` entities
    // that push mobs and count toward `max_entity_cramming`.
    for e in list.iter() {
        if e.removed || e.vehicle_eid != 0 {
            continue;
        }
        if !matches!(e.kind, Kind::Boat(_) | Kind::Minecart(_)) {
            continue;
        }
        if !is_entity_ticking(e.dim, e.chunk()) {
            continue;
        }
        let (w, h) = e.size();
        let (tid, rule) = team_of("", Some(e.uuid)).unwrap_or((NO_TEAM, 0));
        insert_pusher_snap_if_occupied(scratch, e.eid, e.vehicle_eid, e.pos[0], e.pos[1], e.pos[2], w * 0.5, h, tid, rule);
    }

    for p in players.iter().flatten() {
        if p.dead || p.gamemode == 3 {
            continue;
        }
        let (tid, rule) = team_of(&p.name, None).unwrap_or((NO_TEAM, 0));
        insert_pusher_snap_if_occupied(scratch, p.eid, 0, p.pos[0], p.pos[1], p.pos[2], 0.3, 1.8, tid, rule);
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

    let step_one = |(ai, out): (usize, &mut (usize, f64, f64, bool))| {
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
                if same_vehicle_pair(a.eid, a.vehicle_eid, b.eid, b.vehicle_eid) {
                    continue;
                }
                if !can_push_pair(a.team_id, a.coll_rule, b.team_id, b.coll_rule) {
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
    };
    if mob_snaps_len < 1536 {
        scratch.deltas.iter_mut().enumerate().for_each(step_one);
    } else {
        scratch.deltas.par_iter_mut().enumerate().for_each(step_one);
    }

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

#[derive(Clone, Copy)]
struct CramEntry {
    x: f64,
    y: f64,
    z: f64,
    hw: f64,
    h: f64,
    tid: u32,
    rule: u8,
    player_slot: i32,
}

#[derive(Default)]
struct PlayerCramScratch {
    entries: Vec<CramEntry>,
    cell_map: AHashMap<(u8, i32, i32, i32), u32>,
    cell_counts: Vec<u32>,
    cell_pairs: Vec<(u32, u32)>,
    cell_starts: Vec<u32>,
    cell_cursors: Vec<u32>,
    cell_items: Vec<u32>,
    candidates: Vec<(usize, u8, [f64; 3], f64, u32, u8)>,
}

thread_local! {
    static PLAYER_CRAM: RefCell<PlayerCramScratch> = RefCell::new(PlayerCramScratch::default());
}

/// Vanilla `LivingEntity.pushEntities` player cramming (`DamageTypes.CRAMMING`):
/// fills `out` with player slots that overlap `>= max_cramming` pushable entities
/// (respecting `Team.collisionRule` and 1/4 per-tick chance). Zero per-tick heap allocations.
pub fn find_crammed_players(
    list: &[Ent],
    players: &[Option<Player>],
    max_cramming: i32,
    now_tick: u64,
    is_climbable: impl Fn(usize) -> bool,
    out: &mut Vec<usize>,
) {
    out.clear();
    if max_cramming <= 0 {
        return;
    }
    let alive_players = players.iter().flatten().filter(|p| !p.dead && p.gamemode != 3).count();
    if list.len().saturating_add(alive_players) < max_cramming as usize {
        return;
    }
    TEAM_COLL_CACHE.with(|tc| {
        let cache = tc.borrow();
        let teams_active = !cache.by_name.is_empty() || !cache.by_uuid.is_empty();
        PLAYER_CRAM.with(|cell| {
            let mut cg_guard = cell.borrow_mut();
            let cg = &mut *cg_guard;
            cg.candidates.clear();
            for (slot, opt) in players.iter().enumerate() {
                let Some(p) = opt.as_ref() else { continue };
                if p.dead || !(p.gamemode == 0 || p.gamemode == 2) || p.spawn_invulnerable_time > 0 || (!p.client_loaded && p.client_loaded_timeout > 0) || (p.hurt_cooldown > 10 && p.last_hurt >= 6.0) {
                    continue;
                }
                let mut z = now_tick
                    .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                    ^ ((p.eid as u64).wrapping_mul(0x517C_C1B7_2722_0A95))
                    ^ 0xC4A3_0001;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                z ^= z >> 31;
                if (z & 3) != 0 {
                    continue;
                }
                let (tid, rule) = if teams_active {
                    cache.by_name.get(p.name.as_str()).copied().unwrap_or((NO_TEAM, 0))
                } else {
                    (NO_TEAM, 0)
                };
                if rule == 1 || is_climbable(slot) {
                    continue;
                }
                let h = crate::game::player::pose_height(p.pose);
                cg.candidates.push((slot, p.dim.index() as u8, p.pos, h, tid, rule));
            }
            if cg.candidates.is_empty() {
                return;
            }
            cg.entries.clear();
            cg.cell_map.clear();
            cg.cell_counts.clear();
            cg.cell_pairs.clear();
            let mut max_hw = 0.5f64;
            let mut max_h = 2.0f64;
            let push_entry = |cg: &mut PlayerCramScratch, dim_i: u8, e: CramEntry| {
                let idx = cg.entries.len() as u32;
                let key = (dim_i, cell_of(e.x), cell_of(e.y + e.h * 0.5), cell_of(e.z));
                let cid = match cg.cell_map.get(&key) {
                    Some(&id) => id,
                    None => {
                        let id = cg.cell_counts.len() as u32;
                        cg.cell_map.insert(key, id);
                        cg.cell_counts.push(0);
                        id
                    }
                };
                cg.cell_counts[cid as usize] += 1;
                cg.cell_pairs.push((cid, idx));
                cg.entries.push(e);
            };
            for e in list {
                if e.removed || e.vehicle_eid != 0 {
                    continue;
                }
                let pushable = match &e.kind {
                    Kind::Mob(m) => !m.dead,
                    Kind::Boat(_) | Kind::Minecart(_) => true,
                    _ => false,
                };
                if !pushable {
                    continue;
                }
                let (w, h) = e.size();
                let hw = w * 0.5;
                if hw > max_hw { max_hw = hw; }
                if h > max_h { max_h = h; }
                let (tid, rule) = if teams_active {
                    cache.by_uuid.get(&e.uuid).copied().unwrap_or((NO_TEAM, 0))
                } else {
                    (NO_TEAM, 0)
                };
                push_entry(cg, e.dim.index() as u8, CramEntry {
                    x: e.pos[0], y: e.pos[1], z: e.pos[2], hw, h, tid, rule, player_slot: i32::MIN,
                });
            }
            for (slot, opt) in players.iter().enumerate() {
                let Some(p) = opt.as_ref() else { continue };
                if p.dead || p.gamemode == 3 {
                    continue;
                }
                let h = crate::game::player::pose_height(p.pose);
                let (tid, rule) = if teams_active {
                    cache.by_name.get(p.name.as_str()).copied().unwrap_or((NO_TEAM, 0))
                } else {
                    (NO_TEAM, 0)
                };
                push_entry(cg, p.dim.index() as u8, CramEntry {
                    x: p.pos[0], y: p.pos[1], z: p.pos[2], hw: 0.3, h, tid, rule, player_slot: slot as i32,
                });
            }
            let n_cells = cg.cell_counts.len();
            cg.cell_starts.clear();
            cg.cell_starts.reserve(n_cells + 1);
            let mut sum = 0u32;
            cg.cell_starts.push(0);
            for &cnt in &cg.cell_counts {
                sum += cnt;
                cg.cell_starts.push(sum);
            }
            cg.cell_cursors.clear();
            cg.cell_cursors.extend_from_slice(&cg.cell_starts[..n_cells]);
            cg.cell_items.resize(cg.cell_pairs.len(), 0);
            for &(cid, idx) in &cg.cell_pairs {
                let dst = cg.cell_cursors[cid as usize] as usize;
                cg.cell_cursors[cid as usize] += 1;
                cg.cell_items[dst] = idx;
            }
            let rx = ((0.3 + max_hw) * 0.5).ceil() as i32 + 1;
            let ry = ((2.0 + max_h) * 0.5).ceil() as i32 + 1;
            let needed = max_cramming as usize;
            for &(slot, dim_i, pos, h, tid, rule) in &cg.candidates {
                let (px0, px1) = (pos[0] - 0.3, pos[0] + 0.3);
                let (py0, py1) = (pos[1], pos[1] + h);
                let (pz0, pz1) = (pos[2] - 0.3, pos[2] + 0.3);
                let (cx0, cy0, cz0) = (cell_of(pos[0]), cell_of(pos[1] + h * 0.5), cell_of(pos[2]));
                let mut count = 0usize;
                'search: for cx in (cx0 - rx)..=(cx0 + rx) {
                    for cy in (cy0 - ry)..=(cy0 + ry) {
                        for cz in (cz0 - rx)..=(cz0 + rx) {
                            let Some(&cid) = cg.cell_map.get(&(dim_i, cx, cy, cz)) else { continue };
                            let s0 = cg.cell_starts[cid as usize] as usize;
                            let s1 = cg.cell_starts[cid as usize + 1] as usize;
                            for &eidx in &cg.cell_items[s0..s1] {
                                let e = cg.entries[eidx as usize];
                                if e.player_slot == slot as i32 {
                                    continue;
                                }
                                if px0 >= e.x + e.hw || px1 <= e.x - e.hw
                                    || py0 >= e.y + e.h || py1 <= e.y
                                    || pz0 >= e.z + e.hw || pz1 <= e.z - e.hw
                                {
                                    continue;
                                }
                                if teams_active && !can_push_pair(tid, rule, e.tid, e.rule) {
                                    continue;
                                }
                                count += 1;
                                if count >= needed {
                                    out.push(slot);
                                    break 'search;
                                }
                            }
                        }
                    }
                }
            }
        });
    });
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

    #[test]
    fn team_collision_rules_enforced_in_push_and_cramming() {
        rine_data::init();
        let zombie_ty = rine_data::get().entities.id("zombie").unwrap() as u16;
        let u0 = Uuid::from_u128(1);
        let u1 = Uuid::from_u128(2);
        let mk = |eid: i32, u: Uuid, x: f64| {
            Ent::new(eid, u, zombie_ty, Kind::Mob(Box::new(super::super::MobState::new(zombie_ty))), [x, 64.0, 0.0], [0.0; 3])
        };

        // collisionRule = never (1): overlapping mobs neither push nor cram
        let mut ents = vec![mk(1, u0, 0.0), mk(2, u1, 0.2)];
        let mut scratch = PushScratch::default();
        let hits = run_push_and_cramming_with_teams(&mut ents, &[], None, &mut scratch, 1, |_, u| {
            if u == Some(u0) || u == Some(u1) { Some((1, 1)) } else { None }
        });
        assert!(hits.is_empty());
        assert_eq!(ents[0].vel[0], 0.0);
        assert_eq!(ents[1].vel[0], 0.0);

        // Exact vanilla EntitySelector.pushableBy matrix:
        assert!(can_push_pair(1, 0, 1, 0)); // always + always
        assert!(!can_push_pair(1, 1, 2, 0)); // never blocks all
        assert!(!can_push_pair(1, 3, 1, 3)); // pushOwnTeam blocks same team
        assert!(can_push_pair(1, 3, 2, 0)); // pushOwnTeam allows other team
        assert!(can_push_pair(1, 2, 1, 2)); // pushOtherTeams allows same team
        assert!(!can_push_pair(1, 2, 2, 0)); // pushOtherTeams blocks other team
    }

    #[test]
    fn cramming_edge_cases_vehicles_climbable_passengers_and_solid_top_entities() {
        rine_data::init();
        let d = rine_data::get();
        let zombie_ty = d.entities.id("zombie").unwrap() as u16;
        let boat_ty = d.entities.id("oak_boat").unwrap() as u16;
        let cart_ty = d.entities.id("minecart").unwrap() as u16;
        let shulker_ty = d.entities.id("shulker").unwrap() as u16;
        let ghast_ty = d.entities.id("happy_ghast").unwrap() as u16;

        // 1. Boats & minecarts count as pushing/cramming entities for mobs
        let mut ents = vec![
            Ent::new(1, Uuid::nil(), zombie_ty, Kind::Mob(Box::new(super::super::MobState::new(zombie_ty))), [0.0, 64.0, 0.0], [0.0; 3]),
            Ent::new(2, Uuid::nil(), boat_ty, Kind::Boat(super::super::vehicle::BoatState::new(false)), [0.1, 64.0, 0.0], [0.0; 3]),
            Ent::new(3, Uuid::nil(), cart_ty, Kind::Minecart(super::super::vehicle::MinecartState::new(super::super::vehicle::MinecartKind::Rideable)), [0.15, 64.0, 0.0], [0.0; 3]),
        ];
        let mut scratch = PushScratch::default();
        let mut crammed_by_vehicles = false;
        for _ in 0..32 {
            let hits = run_push_and_cramming(&mut ents, &[], None, &mut scratch, 2);
            if !hits.is_empty() {
                crammed_by_vehicles = true;
                break;
            }
        }
        assert!(crammed_by_vehicles, "boats + minecarts must push and contribute to mob cramming");
        assert!(ents[0].vel[0] < 0.0, "overlapping boat/minecart must push mob");

        // 2. Climbable blocks (`#minecraft:climbable`) grant cramming immunity
        for blk in ["ladder", "vine", "scaffolding", "weeping_vines", "twisting_vines", "cave_vines"] {
            let bid = d.blocks.block(blk).unwrap().id as u16;
            assert!(is_climbable_block(bid), "{blk} must be in #minecraft:climbable");
        }
        assert!(!is_climbable_block(d.blocks.block("stone").unwrap().id as u16));

        let mut on_ladder = vec![
            Ent::new(10, Uuid::nil(), zombie_ty, Kind::Mob(Box::new(super::super::MobState::new(zombie_ty))), [0.0, 64.0, 0.0], [0.0; 3]),
            Ent::new(11, Uuid::nil(), zombie_ty, Kind::Mob(Box::new(super::super::MobState::new(zombie_ty))), [0.05, 64.0, 0.0], [0.0; 3]),
            Ent::new(12, Uuid::nil(), zombie_ty, Kind::Mob(Box::new(super::super::MobState::new(zombie_ty))), [0.1, 64.0, 0.0], [0.0; 3]),
        ];
        for _ in 0..16 {
            let hits = run_push_and_cramming_full(&mut on_ladder, &[], None, &mut scratch, 1, |_, _| true);
            assert!(hits.is_empty(), "mobs on climbable blocks must be immune to cramming");
        }
        assert_eq!(on_ladder[0].vel[0], 0.0);

        // 3. Same-vehicle passengers excluded from pushing & cramming
        let mut riding = vec![
            Ent::new(20, Uuid::nil(), zombie_ty, Kind::Mob(Box::new(super::super::MobState::new(zombie_ty))), [0.0, 64.0, 0.0], [0.0; 3]),
            Ent::new(21, Uuid::nil(), zombie_ty, Kind::Mob(Box::new(super::super::MobState::new(zombie_ty))), [0.05, 64.0, 0.0], [0.0; 3]),
        ];
        riding[0].vehicle_eid = 99;
        riding[1].vehicle_eid = 99;
        assert!(same_vehicle_pair(20, 99, 21, 99));
        assert!(same_vehicle_pair(20, 99, 99, 0));
        assert!(!same_vehicle_pair(20, 0, 21, 0));
        for _ in 0..16 {
            let hits = run_push_and_cramming(&mut riding, &[], None, &mut scratch, 1);
            assert!(hits.is_empty(), "riding passengers must not cram each other");
        }
        assert_eq!(riding[0].vel[0], 0.0);

        // 4. Solid top collision (`Entity.canBeCollidedWith`) on boat, shulker, adult happy_ghast (NOT baby/zombie)
        let boat = Ent::new(30, Uuid::nil(), boat_ty, Kind::Boat(super::super::vehicle::BoatState::new(false)), [5.0, 64.0, 5.0], [0.0; 3]);
        let shulker = Ent::new(31, Uuid::nil(), shulker_ty, Kind::Mob(Box::new(super::super::MobState::new(shulker_ty))), [8.0, 64.0, 5.0], [0.0; 3]);
        let adult_hg = Ent::new(32, Uuid::nil(), ghast_ty, Kind::Mob(Box::new(super::super::MobState::new(ghast_ty))), [12.0, 64.0, 5.0], [0.0; 3]);
        let mut baby_m = super::super::MobState::new(ghast_ty);
        baby_m.is_baby = true;
        let baby_hg = Ent::new(33, Uuid::nil(), ghast_ty, Kind::Mob(Box::new(baby_m)), [16.0, 64.0, 5.0], [0.0; 3]);
        let zombie = Ent::new(34, Uuid::nil(), zombie_ty, Kind::Mob(Box::new(super::super::MobState::new(zombie_ty))), [20.0, 64.0, 5.0], [0.0; 3]);
        assert!(can_be_collided_with(&boat));
        assert!(can_be_collided_with(&shulker));
        assert!(can_be_collided_with(&adult_hg));
        assert!(!can_be_collided_with(&baby_hg));
        assert!(!can_be_collided_with(&zombie));

        let top_y = solid_entity_top_aabb(&shulker).unwrap().1[1];
        let mut ppos = [8.0, top_y - 0.05, 5.0];
        let mut pvel = [0.0, -0.08, 0.0];
        let mut on_g = false;
        let landed = resolve_solid_entity_standing(&mut ppos, &mut pvel, &mut on_g, 0.3, top_y + 0.02, 999, &[shulker]);
        assert!(landed && on_g && (ppos[1] - top_y).abs() < 1e-9 && pvel[1] == 0.0);
    }
}
