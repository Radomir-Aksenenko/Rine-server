//! Batched TNT explosions.
//!
//! Follows vanilla `ServerExplosion` semantics for a whole batch of centers at
//! once: block rays run in parallel, knockback is summed per entity through a
//! spatial hash, players get exposure-weighted knockback and damage, and the
//! block changes, drops and chained TNT are applied on the game thread.
//!
//! Approximations (deliberate, for batch speed):
//! - Rays read the world as it was at the start of the batch. Vanilla resolves
//!   explosions one after another, so a block removed by an earlier blast still
//!   resists later ones. Overlapping blasts merge, so the visible result is close.
//! - Items, primed TNT and falling blocks use exposure 1.0 (no shielding).
//! - Player exposure is the share of 8 AABB-corner rays from the blast that
//!   reach the player without hitting a solid block (vanilla casts many more).
//! - Knockback sum per player is capped at `KNOCK_CAP` blocks per tick, and
//!   damage is the largest single-blast value (vanilla i-frames do the same job).

use super::entity::{self, rand_f64};
use super::loot;
use super::player::max_stack;
use crate::stack::Stack;
use super::world::{ChunkSlot, World};
use super::Game;
use crate::out;
use ahash::AHashMap;
use bytes::Bytes;
use rayon::prelude::*;
use rine_protocol::BlockPos;
use rine_world::ChunkPos;
use std::sync::OnceLock;

const RAY_STEP: f64 = 0.3;
const RAY_DECAY: f64 = 0.22500001;
/// `explosion_emitter` particle is used for power >= this, when blocks broke.
const EMITTER_MIN_POWER: f32 = 2.0;
/// Explode packets only reach players within this distance of the blast.
const PACKET_RANGE: f64 = 64.0;
/// Max explode packets per player per tick (nearest blasts win).
const PACKETS_PER_PLAYER: usize = 32;
/// Max knockback magnitude (blocks per tick) a player receives in one tick.
const KNOCK_CAP: f64 = 4.0;
const PLAYER_HALF_W: f64 = 0.3;
const PLAYER_H: f64 = 1.8;
const ITEM_DROP_DELAY: i32 = 10;

/// Per-state data the ray march needs.
#[derive(Clone, Copy, Debug)]
pub struct BlockProps {
    pub air: bool,
    pub resistance: f32,
    /// `hardness >= 0`; unbreakable blocks (bedrock) resist but are never removed.
    pub breakable: bool,
}

/// Precomputed unit-direction * RAY_STEP vectors for the 16^3 cube surface (1,352 rays).
static RAY_STEPS: OnceLock<[[f64; 3]; 1352]> = OnceLock::new();

fn ray_steps() -> &'static [[f64; 3]; 1352] {
    RAY_STEPS.get_or_init(|| {
        let mut steps = [[0.0f64; 3]; 1352];
        let mut idx = 0usize;
        for i in 0..16i32 {
            for j in 0..16i32 {
                for k in 0..16i32 {
                    if i != 0 && i != 15 && j != 0 && j != 15 && k != 0 && k != 15 {
                        continue;
                    }
                    let dx = i as f64 / 15.0 * 2.0 - 1.0;
                    let dy = j as f64 / 15.0 * 2.0 - 1.0;
                    let dz = k as f64 / 15.0 * 2.0 - 1.0;
                    let len = (dx * dx + dy * dy + dz * dz).sqrt();
                    steps[idx] = [(dx / len) * RAY_STEP, (dy / len) * RAY_STEP, (dz / len) * RAY_STEP];
                    idx += 1;
                }
            }
        }
        steps
    })
}

/// Vanilla ray march over the 16^3 cube surface.
///
/// `state(x, y, z)` gives the block state at a cell, `props(state)` its
/// resistance data. Destroyed cells are written to `out`, sorted and deduped.
/// Pure function: no game state, usable from tests and rayon threads.
pub fn blast_cells(
    center: [f64; 3],
    power: f32,
    seed: u64,
    mut state: impl FnMut(i32, i32, i32) -> u16,
    props: impl Fn(u16) -> BlockProps,
    out: &mut Vec<(BlockPos, u16)>,
) {
    out.clear();
    let radius = power as f64;
    let mut rng = seed;
    for &[sx, sy, sz] in ray_steps() {
        rng = rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut f = radius * (0.7 + rand_f64(rng) * 0.6);
        let (mut x, mut y, mut z) = (center[0], center[1], center[2]);
        let mut cell = (i32::MIN, i32::MIN, i32::MIN);
        let mut cur_state = 0u16;
        let mut cur = BlockProps { air: true, resistance: 0.0, breakable: true };
        let mut cell_pushed = false;
        while f > 0.0 {
            let c = (x.floor() as i32, y.floor() as i32, z.floor() as i32);
            if c != cell {
                cell = c;
                cell_pushed = false;
                cur_state = state(c.0, c.1, c.2);
                cur = props(cur_state);
            }
            if !cur.air {
                f -= (cur.resistance as f64 + 0.3) * 0.3;
            }
            if !cell_pushed && f > 0.0 && !cur.air && cur.breakable {
                out.push((BlockPos::new(c.0, c.1, c.2), cur_state));
                cell_pushed = true;
            }
            x += sx;
            y += sy;
            z += sz;
            f -= RAY_DECAY;
        }
    }
    out.sort_unstable_by_key(|(p, _)| (p.x, p.y, p.z));
    out.dedup_by_key(|(p, _)| *p);
}

/// Block reader that caches the last chunk lookup (rays move through few chunks).
struct ChunkReader<'a> {
    world: &'a World,
    cx: i32,
    cz: i32,
    slot: Option<&'a ChunkSlot>,
    valid: bool,
}

impl<'a> ChunkReader<'a> {
    fn new(world: &'a World) -> Self {
        Self { world, cx: 0, cz: 0, slot: None, valid: false }
    }
    #[inline]
    fn get(&mut self, x: i32, y: i32, z: i32) -> u16 {
        let (cx, cz) = (x >> 4, z >> 4);
        if !self.valid || cx != self.cx || cz != self.cz {
            self.slot = self.world.chunks.get(&ChunkPos::new(cx, cz));
            self.cx = cx;
            self.cz = cz;
            self.valid = true;
        }
        match self.slot {
            Some(s) => s.chunk.get(x & 15, y, z & 15),
            None => 0,
        }
    }
}

struct ExplodeLut {
    props: Vec<BlockProps>,
    tnt_block: u16,
    air_state: u16,
}

static EXPLODE_LUT: OnceLock<ExplodeLut> = OnceLock::new();

fn explode_lut() -> &'static ExplodeLut {
    EXPLODE_LUT.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let props = b
            .states
            .iter()
            .map(|st| BlockProps {
                air: st.flags & rine_data::blocks::flag::AIR != 0,
                resistance: st.resistance,
                breakable: st.hardness >= 0.0,
            })
            .collect();
        let tnt_block = b.block("minecraft:tnt").map_or(u16::MAX, |bi| bi.id as u16);
        let air_state = b.default_state("minecraft:air");
        ExplodeLut { props, tnt_block, air_state }
    })
}

fn props_of(s: u16) -> BlockProps {
    explode_lut().props.get(s as usize).copied().unwrap_or(BlockProps { air: true, resistance: 0.0, breakable: true })
}

fn seed_for(c: [f64; 3], tick: u64) -> u64 {
    c[0].to_bits() ^ c[1].to_bits().rotate_left(21) ^ c[2].to_bits().rotate_left(42) ^ tick.wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

fn cell_of(p: &[f64; 3], size: f64) -> [i32; 3] {
    [(p[0] / size).floor() as i32, (p[1] / size).floor() as i32, (p[2] / size).floor() as i32]
}

/// Uniform grid over blast centers. `visit` covers every center within `size`.
struct Grid {
    size: f64,
    cells: AHashMap<[i32; 3], Vec<u32>>,
}

impl Grid {
    fn build(points: &[[f64; 3]], size: f64) -> Self {
        let mut cells: AHashMap<[i32; 3], Vec<u32>> = AHashMap::new();
        for (i, p) in points.iter().enumerate() {
            cells.entry(cell_of(p, size)).or_default().push(i as u32);
        }
        Grid { size, cells }
    }
    fn visit(&self, p: [f64; 3], mut f: impl FnMut(usize)) {
        let c = cell_of(&p, self.size);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(v) = self.cells.get(&[c[0] + dx, c[1] + dy, c[2] + dz]) {
                        for &i in v {
                            f(i as usize);
                        }
                    }
                }
            }
        }
    }
}

/// Fraction of 8 AABB-corner rays from `c` that reach the player unobstructed.
fn exposure(rd: &mut ChunkReader, c: [f64; 3], feet: [f64; 3]) -> f64 {
    let b = &rine_data::get().blocks;
    let mut clear = 0u32;
    for &x in &[feet[0] - PLAYER_HALF_W, feet[0] + PLAYER_HALF_W] {
        for &y in &[feet[1], feet[1] + PLAYER_H] {
            for &z in &[feet[2] - PLAYER_HALF_W, feet[2] + PLAYER_HALF_W] {
                let d = [x - c[0], y - c[1], z - c[2]];
                let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                let n = ((len / 0.2).ceil() as i32).max(1);
                let mut ok = true;
                for k in 1..n {
                    let t = k as f64 / n as f64;
                    let p = [c[0] + d[0] * t, c[1] + d[1] * t, c[2] + d[2] * t];
                    let st = rd.get(p[0].floor() as i32, p[1].floor() as i32, p[2].floor() as i32);
                    if !b.is_air(st) && !b.has(st, rine_data::blocks::flag::NO_COLLISION) {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    clear += 1;
                }
            }
        }
    }
    clear as f64 / 8.0
}

struct Ids {
    emitter: u32,
    explosion: u32,
    sound: u32,
}

fn ids() -> &'static Ids {
    static IDS: OnceLock<Ids> = OnceLock::new();
    IDS.get_or_init(|| {
        let r = &rine_data::get().registries;
        Ids {
            emitter: r.id("minecraft:particle_type", "minecraft:explosion_emitter").unwrap_or(0),
            explosion: r.id("minecraft:particle_type", "minecraft:explosion").unwrap_or(0),
            sound: r.id("minecraft:sound_event", "minecraft:entity.generic.explode").unwrap_or(0),
        }
    })
}

/// Up to `k` nearest blasts within `range` of `p`, nearest first.
fn nearest(centers: &[[f64; 3]], p: [f64; 3], k: usize, range: f64) -> Vec<usize> {
    let r2 = range * range;
    let mut best: Vec<(f64, usize)> = Vec::with_capacity(k + 1);
    for (i, c) in centers.iter().enumerate() {
        let d = [c[0] - p[0], c[1] - p[1], c[2] - p[2]];
        let d2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
        if d2 > r2 || (best.len() == k && d2 >= best[k - 1].0) {
            continue;
        }
        let at = best.partition_point(|(bd, _)| *bd <= d2);
        best.insert(at, (d2, i));
        if best.len() > k {
            best.pop();
        }
    }
    best.into_iter().map(|(_, i)| i).collect()
}

/// Per-player result of the knockback/damage pass.
struct Hit {
    slot: usize,
    knock: [f64; 3],
    /// Strongest contributing blast (distance, index), used for the personal packet.
    nearest: Option<(f64, usize)>,
    damage: f32,
}

/// Tick length the server aims for. Explosions get what the tick has left
/// after the work already done (see `Game::tick_started`), minus the reserve
/// for the work that still follows (tracking, streaming, flush). A giant chain
/// that does not fit continues on later ticks: the blast front advances over
/// a few ticks, and the world keeps ticking at 20 TPS.
const TICK_GOAL: std::time::Duration = std::time::Duration::from_millis(40);
const TAIL_RESERVE: std::time::Duration = std::time::Duration::from_millis(8);
const MIN_BUDGET: std::time::Duration = std::time::Duration::from_millis(2);
const BLAST_CHUNK: usize = 256;

pub fn process_pending(g: &mut Game) {
    if g.pending_blasts.is_empty() {
        return;
    }
    let left = TICK_GOAL.saturating_sub(g.tick_started.elapsed() + TAIL_RESERVE).max(MIN_BUDGET);
    let start = std::time::Instant::now();
    while !g.pending_blasts.is_empty() {
        let used = start.elapsed();
        if used >= left {
            break;
        }
        // batch sized from the measured cost per blast, so one batch fits the budget
        let room_ms = (left - used).as_secs_f64() * 1000.0;
        let fit = if g.blast_ms > 0.0 { (room_ms / g.blast_ms) as usize } else { BLAST_CHUNK };
        let n = fit.clamp(1, BLAST_CHUNK).min(g.pending_blasts.len());
        let batch: Vec<[f64; 3]> = g.pending_blasts.drain(..n).collect();
        let t = std::time::Instant::now();
        explode_batch(g, batch, 4.0);
        let per = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
        g.blast_ms = if g.blast_ms > 0.0 { g.blast_ms * 0.8 + per * 0.2 } else { per };
    }
}

/// True if every block a blast of `power` at `c` could reach is air, judged
/// by whole empty sections. Max ray length: power*1.3/0.225 steps of 0.3.
fn surely_air(world: &super::world::World, rd: &mut ChunkReader, c: [f64; 3], power: f32) -> bool {
    let reach = (power as f64 * 1.3 / 0.225 * 0.3).ceil() as i32 + 1;
    let (x0, x1) = ((c[0].floor() as i32 - reach) >> 4, (c[0].floor() as i32 + reach) >> 4);
    let (z0, z1) = ((c[2].floor() as i32 - reach) >> 4, (c[2].floor() as i32 + reach) >> 4);
    let ylo = (c[1].floor() as i32 - reach).max(rine_world::MIN_Y);
    let yhi = (c[1].floor() as i32 + reach).min(rine_world::MAX_Y);
    if ylo > yhi {
        return true;
    }
    let (s0, s1) = (((ylo - rine_world::MIN_Y) >> 4) as usize, ((yhi - rine_world::MIN_Y) >> 4) as usize);
    for cx in x0..=x1 {
        for cz in z0..=z1 {
            let Some(slot) = world.chunks.get(&rine_world::ChunkPos::new(cx, cz)) else { continue };
            for sy in s0..=s1 {
                if !slot.chunk.sections[sy].is_empty() {
                    return surely_air_blocks(rd, c, reach, ylo, yhi);
                }
            }
        }
    }
    true
}

/// Block-level check of the blast sphere (~1.4k reads, far cheaper than
/// 1352 rays x ~23 steps).
fn surely_air_blocks(rd: &mut ChunkReader, c: [f64; 3], reach: i32, ylo: i32, yhi: i32) -> bool {
    let b = &rine_data::get().blocks;
    let (bx, by, bz) = (c[0].floor() as i32, c[1].floor() as i32, c[2].floor() as i32);
    let r2 = reach * reach;
    for dx in -reach..=reach {
        for dz in -reach..=reach {
            let h2 = dx * dx + dz * dz;
            if h2 > r2 {
                continue;
            }
            for y in ylo..=yhi {
                let dy = y - by;
                if h2 + dy * dy > r2 {
                    continue;
                }
                if !b.is_air(rd.get(bx + dx, y, bz + dz)) {
                    return false;
                }
            }
        }
    }
    true
}

pub fn explode_batch(g: &mut Game, centers: Vec<[f64; 3]>, power: f32) {
    if centers.is_empty() || !(power > 0.0) {
        return;
    }
    let ids = ids();
    let lut = explode_lut();
    let tick = g.tick;
    let p = power as f64;
    let reach = 2.0 * p;
    let grid = Grid::build(&centers, reach);
    let t0 = std::time::Instant::now();

    // ---- phase A: block rays, parallel, read-only world
    let blasts: Vec<Vec<(BlockPos, u16)>> = {
        let world = &g.world;
        centers
            .par_iter()
            .map_init(|| ChunkReader::new(world), |rd, c| {
                if surely_air(world, rd, *c, power) {
                    return Vec::new();
                }
                let mut out = Vec::with_capacity(64);
                blast_cells(*c, power, seed_for(*c, tick), |x, y, z| rd.get(x, y, z), |s| lut.props.get(s as usize).copied().unwrap_or_else(|| props_of(s)), &mut out);
                out
            })
            .collect()
    };
    let counts: Vec<i32> = blasts.iter().map(|v| v.len() as i32).collect();
    let t_a = t0.elapsed();

    // ---- phase C: entity knockback, each entity sums impulses from nearby blasts
    // Entities outside the batch's bounding box (+ reach) skip the grid lookup.
    let mut lo = [f64::MAX; 3];
    let mut hi = [f64::MIN; 3];
    for c in &centers {
        for a in 0..3 {
            lo[a] = lo[a].min(c[a] - reach);
            hi[a] = hi[a].max(c[a] + reach);
        }
    }
    g.entities.list.par_iter_mut().for_each(|e| {
        if e.removed {
            return;
        }
        let m = e.mid();
        if (0..3).any(|a| m[a] < lo[a] || m[a] > hi[a]) {
            return;
        }
        let mut acc = [0.0f64; 3];
        grid.visit(m, |i| {
            let c = centers[i];
            let d = [m[0] - c[0], m[1] - c[1], m[2] - c[2]];
            let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            if dist > reach {
                return;
            }
            let impact = 1.0 - dist / reach;
            let dir = if dist > 1e-9 { [d[0] / dist, d[1] / dist, d[2] / dist] } else { [0.0, 1.0, 0.0] };
            acc[0] += dir[0] * impact;
            acc[1] += dir[1] * impact;
            acc[2] += dir[2] * impact;
        });
        if acc != [0.0; 3] {
            e.vel[0] += acc[0];
            e.vel[1] += acc[1];
            e.vel[2] += acc[2];
            e.asleep = false;
        }
    });

    // ---- phase D: players, exposure-weighted knockback and damage (pre-blast world)
    let players: Vec<(usize, [f64; 3], [f64; 3], bool, bool)> = g
        .players
        .iter()
        .flatten()
        .map(|pl| (pl.slot, pl.pos, pl.eye(), pl.dead, pl.gamemode == 3))
        .collect();
    let hits: Vec<Hit> = {
        let world = &g.world;
        players
            .par_iter()
            .filter(|(_, _, _, dead, spectator)| !dead && !spectator)
            .map(|&(slot, feet, eye, _, _)| {
                let mut rd = ChunkReader::new(world);
                let mut knock = [0.0f64; 3];
                let mut nearest_hit: Option<(f64, usize)> = None;
                let mut damage = 0.0f32;
                grid.visit(eye, |i| {
                    let c = centers[i];
                    let d = [eye[0] - c[0], eye[1] - c[1], eye[2] - c[2]];
                    let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                    if dist > reach {
                        return;
                    }
                    let impact = (1.0 - dist / reach) * exposure(&mut rd, c, feet);
                    if impact <= 0.0 {
                        return;
                    }
                    let dir = if dist > 1e-9 { [d[0] / dist, d[1] / dist, d[2] / dist] } else { [0.0, 1.0, 0.0] };
                    for a in 0..3 {
                        knock[a] += dir[a] * impact;
                    }
                    let dmg = ((impact * impact + impact) / 2.0 * 7.0 * reach + 1.0) as f32;
                    damage = damage.max(dmg);
                    if nearest_hit.map_or(true, |(d0, _)| dist < d0) {
                        nearest_hit = Some((dist, i));
                    }
                });
                Hit { slot, knock, nearest: nearest_hit, damage }
            })
            .collect()
    };
    for h in &hits {
        if h.damage > 0.0 {
            super::interact::damage(g, h.slot, h.damage, "explosion");
        }
    }

    let t_cd = t0.elapsed();
    // ---- phase B: block removal, primed TNT, merged drops (game thread)
    let mut all: Vec<(BlockPos, u16)> = blasts.iter().flatten().copied().collect();
    all.sort_unstable_by_key(|(p, _)| (p.x, p.y, p.z));
    all.dedup_by_key(|(p, _)| *p);
    drop(blasts);

    let b = &rine_data::get().blocks;
    let air = lut.air_state;
    let mut drops: AHashMap<(u32, i32, i32, i32), i32> = AHashMap::new();
    let mut drop_buf = Vec::with_capacity(4);
    for (pos, st) in all {
        if !g.world.is_loaded(pos.x, pos.z) {
            continue;
        }
        let is_tnt = b.state(st).block == lut.tnt_block;
        g.world.set_block(pos, air);
        if is_tnt {
            let fuse = 10 + (rand_f64(seed_for([pos.x as f64, pos.y as f64, pos.z as f64], tick)) * 20.0) as i32;
            entity::spawn_tnt(g, [pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5], fuse);
        } else {
            loot::block_drops_into(st, 0, &mut drop_buf);
            for s in &drop_buf {
                *drops.entry((s.item, pos.x >> 1, pos.y >> 1, pos.z >> 1)).or_insert(0) += s.count;
            }
        }
    }
    let mut drops: Vec<((u32, i32, i32, i32), i32)> = drops.into_iter().collect();
    drops.sort_unstable_by_key(|(k, _)| *k);
    for (n, ((item, cx, cy, cz), count)) in drops.into_iter().enumerate() {
        let max = max_stack(item).max(1);
        let center = [cx as f64 * 2.0 + 1.0, cy as f64 * 2.0 + 1.0, cz as f64 * 2.0 + 1.0];
        let mut left = count;
        let mut k = 0u64;
        while left > 0 {
            let take = left.min(max);
            left -= take;
            let s = seed_for(center, tick ^ ((n as u64) << 20) ^ k);
            k += 1;
            let vel = [(rand_f64(s) - 0.5) * 0.2, 0.2, (rand_f64(s.rotate_left(17)) - 0.5) * 0.2];
            super::entity::spawn_item(g, center, vel, Stack::new(item, take), ITEM_DROP_DELAY);
        }
    }

    let t_b = t0.elapsed();
    // ---- phase E: network
    let particle_for = |n: i32| if power >= EMITTER_MIN_POWER && n > 0 { ids.emitter } else { ids.explosion };
    let shared: Vec<Bytes> = centers
        .par_iter()
        .zip(counts.par_iter())
        .map(|(c, &n)| out::frame(out::explode(c[0], c[1], c[2], power, n, None, particle_for(n), ids.sound)))
        .collect();
    let lists: Vec<Vec<usize>> = players
        .par_iter()
        .filter(|(_, _, _, dead, spectator)| !dead && !spectator)
        .map(|&(_, _, eye, _, _)| nearest(&centers, eye, PACKETS_PER_PLAYER, PACKET_RANGE))
        .collect();
    for (h, list) in hits.iter().zip(lists.iter()) {
        let Some(pl) = g.player(h.slot) else { continue };
        // visual only: a client that is far behind on the socket gets none of it
        if pl.backlog.load(std::sync::atomic::Ordering::Relaxed) > super::track::BACKLOG_SOFT {
            continue;
        }
        let mut skip = None;
        let knock_len = (h.knock[0] * h.knock[0] + h.knock[1] * h.knock[1] + h.knock[2] * h.knock[2]).sqrt();
        if knock_len > 0.0 {
            if let Some((_, i)) = h.nearest {
                let scale = if knock_len > KNOCK_CAP { KNOCK_CAP / knock_len } else { 1.0 };
                let k = [h.knock[0] * scale, h.knock[1] * scale, h.knock[2] * scale];
                let c = centers[i];
                let n = counts[i];
                pl.out.push(out::frame(out::explode(c[0], c[1], c[2], power, n, Some((k[0], k[1], k[2])), particle_for(n), ids.sound)));
                skip = Some(i);
            }
        }
        for &i in list {
            if Some(i) != skip {
                pl.out.push(shared[i].clone());
            }
        }
    }
    let total = t0.elapsed();
    if total.as_millis() > 30 {
        tracing::info!(
            "explosions: {} blasts, rays {:?}, knockback {:?}, blocks {:?}, net {:?}",
            centers.len(),
            t_a,
            t_cd - t_a,
            t_b - t_cd,
            total - t_b
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AIR: u16 = 0;
    const STONE: u16 = 1;
    const BEDROCK: u16 = 2;
    const DIRT: u16 = 3;

    /// Synthetic resistances: stone 6.0, dirt 0.5, bedrock unbreakable.
    fn test_props(s: u16) -> BlockProps {
        match s {
            AIR => BlockProps { air: true, resistance: 0.0, breakable: true },
            BEDROCK => BlockProps { air: false, resistance: 3_600_000.0, breakable: false },
            DIRT => BlockProps { air: false, resistance: 0.5, breakable: true },
            _ => BlockProps { air: false, resistance: 6.0, breakable: true },
        }
    }

    fn run(center: [f64; 3], power: f32, state: impl Fn(i32, i32, i32) -> u16) -> Vec<(BlockPos, u16)> {
        let mut out = Vec::new();
        blast_cells(center, power, 42, |x, y, z| state(x, y, z), test_props, &mut out);
        out
    }

    fn max_dist(out: &[(BlockPos, u16)], c: [f64; 3]) -> f64 {
        out.iter()
            .map(|(p, _)| {
                let d = [p.x as f64 + 0.5 - c[0], p.y as f64 + 0.5 - c[1], p.z as f64 + 0.5 - c[2]];
                (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
            })
            .fold(0.0, f64::max)
    }

    #[test]
    fn stone_crater_is_small_and_centered() {
        // Vanilla: stone (resistance 6) eats ~2.1 intensity per 0.3 step, so a
        // power-4 blast only opens a small hole in solid stone.
        let out = run([0.5, 0.5, 0.5], 4.0, |_, _, _| STONE);
        assert!(!out.is_empty());
        assert!(out.iter().any(|(p, _)| *p == BlockPos::new(0, 0, 0)));
        assert!(max_dist(&out, [0.5, 0.5, 0.5]) <= 2.5, "stone crater too big: {}", max_dist(&out, [0.5, 0.5, 0.5]));
    }

    #[test]
    fn low_resistance_volume_gives_roughly_spherical_blast() {
        let c = [0.5, 0.5, 0.5];
        let out = run(c, 4.0, |_, _, _| DIRT);
        let r = max_dist(&out, c);
        assert!(r >= 2.5 && r <= 6.0, "unexpected reach {r}");
        // Roughly spherical: neighbours along several axes are removed.
        assert!(out.iter().any(|(p, _)| *p == BlockPos::new(1, 0, 0)));
        assert!(out.iter().any(|(p, _)| *p == BlockPos::new(0, -1, 0)));
        // Output is sorted and unique.
        assert!(out.windows(2).all(|w| (w[0].0.x, w[0].0.y, w[0].0.z) < (w[1].0.x, w[1].0.y, w[1].0.z)));
    }

    #[test]
    fn bedrock_is_never_removed() {
        let out = run([0.5, 0.5, 0.5], 4.0, |_, _, _| BEDROCK);
        assert!(out.is_empty());
    }

    #[test]
    fn nothing_beyond_reach_in_air() {
        // All air: rays die at ~6.9 blocks, and air is never removed.
        let out = run([0.5, 0.5, 0.5], 4.0, |_, _, _| AIR);
        assert!(out.is_empty());
    }

    /// Worst-case ray cost: 10,000 blasts in all-air (no block is destroyed, so
    /// every ray runs its full length). Run with
    /// `cargo test --release -p rine-server explosion -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_10k_blasts() {
        let mut out = Vec::new();
        let start = std::time::Instant::now();
        let mut total = 0usize;
        for n in 0..10_000u32 {
            let c = [n as f64 * 0.37 + 0.5, 64.5, (n % 97) as f64 + 0.5];
            blast_cells(c, 4.0, seed_for(c, 1), |_, _, _| STONE, test_props, &mut out);
            total += out.len();
        }
        let el = start.elapsed();
        println!("10000 blasts (stone, single thread): {:?}, {} blocks", el, total);
    }

    #[test]
    fn blast_cells_matches_naive_ray_march() {
        fn naive_blast(center: [f64; 3], power: f32, seed: u64, mut state: impl FnMut(i32, i32, i32) -> u16, props: impl Fn(u16) -> BlockProps) -> Vec<(BlockPos, u16)> {
            let mut out = Vec::new();
            let radius = power as f64;
            let mut rng = seed;
            for i in 0..16i32 {
                for j in 0..16i32 {
                    for k in 0..16i32 {
                        if i != 0 && i != 15 && j != 0 && j != 15 && k != 0 && k != 15 {
                            continue;
                        }
                        let mut dx = i as f64 / 15.0 * 2.0 - 1.0;
                        let mut dy = j as f64 / 15.0 * 2.0 - 1.0;
                        let mut dz = k as f64 / 15.0 * 2.0 - 1.0;
                        let len = (dx * dx + dy * dy + dz * dz).sqrt();
                        dx /= len;
                        dy /= len;
                        dz /= len;
                        rng = rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
                        let mut f = radius * (0.7 + rand_f64(rng) * 0.6);
                        let (mut x, mut y, mut z) = (center[0], center[1], center[2]);
                        while f > 0.0 {
                            let c = (x.floor() as i32, y.floor() as i32, z.floor() as i32);
                            let st = state(c.0, c.1, c.2);
                            let p = props(st);
                            if !p.air {
                                f -= (p.resistance as f64 + 0.3) * 0.3;
                            }
                            if f > 0.0 && !p.air && p.breakable {
                                out.push((BlockPos::new(c.0, c.1, c.2), st));
                            }
                            x += dx * RAY_STEP;
                            y += dy * RAY_STEP;
                            z += dz * RAY_STEP;
                            f -= RAY_DECAY;
                        }
                    }
                }
            }
            out.sort_unstable_by_key(|(p, _)| (p.x, p.y, p.z));
            out.dedup_by_key(|(p, _)| *p);
            out
        }

        let world_fn = |x: i32, y: i32, z: i32| {
            if y < 0 {
                BEDROCK
            } else if (x + y + z).rem_euclid(3) == 0 {
                AIR
            } else if (x * 7 + z * 13).rem_euclid(5) == 0 {
                STONE
            } else {
                DIRT
            }
        };
        for c in [[0.5, 0.5, 0.5], [12.3, 1.7, -4.8]] {
            let fast = run(c, 4.0, world_fn);
            let slow = naive_blast(c, 4.0, 42, world_fn, test_props);
            assert_eq!(fast, slow, "mismatch at {c:?}");
        }
    }
}