//! Batched TNT explosions.
//!
//! Follows vanilla `ServerExplosion` semantics for a whole batch of centers at
//! once: block rays run in parallel, entity exposure uses exact vanilla
//! `ServerExplosion.getSeenPercent` over the entity AABB with zero-allocation
//! 3D DDA voxel traversal against a precomputed `ExplodeLut::solid_collider`
//! table, knockback is summed per entity through a spatial hash, and block
//! changes, drops and chained TNT are applied on the game thread.
//!
//! Notes on multi-blast same-tick batching (single explosions are exact):
//! - When multiple explosions detonate in the same tick, rays read the world
//!   as it was at the start of the batch so all blasts can evaluate in parallel.
//! - Knockback sum per player in a multi-blast batch is capped at `KNOCK_CAP`
//!   blocks per tick, and damage is the largest single-blast value (matching
//!   vanilla invulnerability frames).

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

const CK_NONE: u8 = 0;
const CK_CONTAINER: u8 = 1;
const CK_SHULKER: u8 = 2;
const CK_BE_DROP: u8 = 3;
const CK_BEEHIVE: u8 = 4;

struct ExplodeLut {
    props: Vec<BlockProps>,
    /// Precomputed collider flag (`!AIR && !NO_COLLISION`) for O(1) DDA exposure raycasts.
    solid_collider: Vec<bool>,
    container_kind: Vec<u8>,
    tnt_block: u16,
    air_state: u16,
    nether_star_item: u32,
}

static EXPLODE_LUT: OnceLock<ExplodeLut> = OnceLock::new();

fn explode_lut() -> &'static ExplodeLut {
    EXPLODE_LUT.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let mut solid_collider = Vec::with_capacity(b.states.len());
        let props = b
            .states
            .iter()
            .enumerate()
            .map(|(sid, st)| {
                let sid = sid as u16;
                solid_collider.push(
                    st.flags & (rine_data::blocks::flag::AIR | rine_data::blocks::flag::NO_COLLISION) == 0,
                );
                // `ExplosionDamageCalculator.getBlockExplosionResistance`: max(block, fluid); water & lava = 100.0.
                let mut resistance = st.resistance;
                if (st.flags & (rine_data::blocks::flag::WATER | rine_data::blocks::flag::LAVA) != 0)
                    || b.get_prop(sid, "waterlogged") == Some("true")
                {
                    resistance = resistance.max(100.0);
                }
                BlockProps {
                    air: st.flags & rine_data::blocks::flag::AIR != 0,
                    resistance,
                    breakable: st.hardness >= 0.0,
                }
            })
            .collect();
        let container_kind = b
            .blocks
            .iter()
            .map(|bi| {
                let short = bi.name.strip_prefix("minecraft:").unwrap_or(&bi.name);
                if short.ends_with("shulker_box") {
                    CK_SHULKER
                } else if matches!(
                    short,
                    "chest"
                        | "trapped_chest"
                        | "barrel"
                        | "hopper"
                        | "dispenser"
                        | "dropper"
                        | "furnace"
                        | "smoker"
                        | "blast_furnace"
                        | "brewing_stand"
                        | "crafter"
                        | "campfire"
                        | "soul_campfire"
                        | "jukebox"
                        | "lectern"
                        | "chiseled_bookshelf"
                        | "beacon"
                ) || short.ends_with("copper_chest")
                {
                    CK_CONTAINER
                } else if matches!(short, "beehive" | "bee_nest") {
                    CK_BEEHIVE
                } else if short == "decorated_pot"
                    || short.ends_with("_shelf")
                    || short.ends_with("_banner")
                    || short.ends_with("copper_golem_statue")
                    || ((short.ends_with("_skull") || short.ends_with("_head")) && short != "piston_head")
                {
                    CK_BE_DROP
                } else {
                    CK_NONE
                }
            })
            .collect();
        let tnt_block = b.block("minecraft:tnt").map_or(u16::MAX, |bi| bi.id as u16);
        let air_state = b.default_state("minecraft:air");
        let nether_star_item = rine_data::get().items.by_name("minecraft:nether_star").map_or(0, |i| i.id);
        ExplodeLut { props, solid_collider, container_kind, tnt_block, air_state, nether_star_item }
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

/// Zero-allocation 3D DDA (`BlockGetter.traverseBlocks`) checking whether any solid
/// collider block intersects the segment `from -> to`.
#[inline]
fn ray_hits_solid(
    from: [f64; 3],
    to: [f64; 3],
    state_at: &mut impl FnMut(i32, i32, i32) -> u16,
    solid: &[bool],
) -> bool {
    const EPS: f64 = 1.0e-7;
    let dx_raw = to[0] - from[0];
    let dy_raw = to[1] - from[1];
    let dz_raw = to[2] - from[2];
    if dx_raw == 0.0 && dy_raw == 0.0 && dz_raw == 0.0 {
        // Match vanilla `BlockGetter.traverseBlocks`: `if (from.equals(to)) return miss`.
        return false;
    }

    // Match vanilla `BlockGetter.traverseBlocks`: nudge endpoints inward by 1e-7.
    let x0 = from[0] - dx_raw * EPS;
    let y0 = from[1] - dy_raw * EPS;
    let z0 = from[2] - dz_raw * EPS;
    let x1 = to[0] + dx_raw * EPS;
    let y1 = to[1] + dy_raw * EPS;
    let z1 = to[2] + dz_raw * EPS;

    let mut cx = x0.floor() as i32;
    let mut cy = y0.floor() as i32;
    let mut cz = z0.floor() as i32;

    let st0 = state_at(cx, cy, cz);
    if solid.get(st0 as usize).copied().unwrap_or(false) {
        return true;
    }

    let dx = x1 - x0;
    let dy = y1 - y0;
    let dz = z1 - z0;

    let sx = if dx > 0.0 { 1 } else if dx < 0.0 { -1 } else { 0 };
    let sy = if dy > 0.0 { 1 } else if dy < 0.0 { -1 } else { 0 };
    let sz = if dz > 0.0 { 1 } else if dz < 0.0 { -1 } else { 0 };

    let t_delta_x = if sx == 0 { f64::INFINITY } else { f64::from(sx) / dx };
    let t_delta_y = if sy == 0 { f64::INFINITY } else { f64::from(sy) / dy };
    let t_delta_z = if sz == 0 { f64::INFINITY } else { f64::from(sz) / dz };

    let frac = |v: f64| v - v.floor();
    let mut t_max_x = if sx == 0 { f64::INFINITY } else { t_delta_x * if sx > 0 { 1.0 - frac(x0) } else { frac(x0) } };
    let mut t_max_y = if sy == 0 { f64::INFINITY } else { t_delta_y * if sy > 0 { 1.0 - frac(y0) } else { frac(y0) } };
    let mut t_max_z = if sz == 0 { f64::INFINITY } else { t_delta_z * if sz > 0 { 1.0 - frac(z0) } else { frac(z0) } };

    while t_max_x <= 1.0 || t_max_y <= 1.0 || t_max_z <= 1.0 {
        if t_max_x < t_max_y {
            if t_max_x < t_max_z {
                cx += sx;
                t_max_x += t_delta_x;
            } else {
                cz += sz;
                t_max_z += t_delta_z;
            }
        } else if t_max_y < t_max_z {
            cy += sy;
            t_max_y += t_delta_y;
        } else {
            cz += sz;
            t_max_z += t_delta_z;
        }

        let st = state_at(cx, cy, cz);
        if solid.get(st as usize).copied().unwrap_or(false) {
            return true;
        }
    }
    false
}

/// Exact vanilla `ServerExplosion.getSeenPercent` over an entity's AABB.
/// Pure function usable in hot paths and unit tests with zero heap allocations.
pub(crate) fn seen_percent(
    mut state_at: impl FnMut(i32, i32, i32) -> u16,
    center: [f64; 3],
    feet: [f64; 3],
    half_w: f64,
    height: f64,
) -> f64 {
    let min_x = feet[0] - half_w;
    let max_x = feet[0] + half_w;
    let min_y = feet[1];
    let max_y = feet[1] + height;
    let min_z = feet[2] - half_w;
    let max_z = feet[2] + half_w;

    let dx_box = max_x - min_x;
    let dy_box = max_y - min_y;
    let dz_box = max_z - min_z;
    let xs = 1.0 / (dx_box * 2.0 + 1.0);
    let ys = 1.0 / (dy_box * 2.0 + 1.0);
    let zs = 1.0 / (dz_box * 2.0 + 1.0);
    if xs < 0.0 || ys < 0.0 || zs < 0.0 {
        return 0.0;
    }
    let x_offset = (1.0 - (1.0 / xs).floor() * xs) * 0.5;
    let z_offset = (1.0 - (1.0 / zs).floor() * zs) * 0.5;
    let solid = &explode_lut().solid_collider;

    let mut hits = 0u32;
    let mut count = 0u32;
    let mut xx = 0.0;
    while xx <= 1.0 {
        let fx = min_x + xx * dx_box + x_offset;
        let mut yy = 0.0;
        while yy <= 1.0 {
            let fy = min_y + yy * dy_box;
            let mut zz = 0.0;
            while zz <= 1.0 {
                let fz = min_z + zz * dz_box + z_offset;
                if !ray_hits_solid([fx, fy, fz], center, &mut state_at, solid) {
                    hits += 1;
                }
                count += 1;
                zz += zs;
            }
            yy += ys;
        }
        xx += xs;
    }
    if count == 0 { 0.0 } else { (hits as f32 / count as f32) as f64 }
}

/// Exact vanilla `ServerExplosion.getSeenPercent` for an entity box against `ChunkReader`.
#[inline]
fn exposure_box(rd: &mut ChunkReader, c: [f64; 3], feet: [f64; 3], half_w: f64, height: f64) -> f64 {
    seen_percent(|x, y, z| rd.get(x, y, z), c, feet, half_w, height)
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

/// Optional non-vanilla blast budgeting (`Config::explosion_tick_budget`, default `false`).
/// By default (`false`), `process_pending` resolves every pending explosion in the same tick
/// to match vanilla 26.3 `ServerExplosion` timing. When opted in (`true`), blasts use only the
/// remaining tick budget (`TICK_GOAL - elapsed - TAIL_RESERVE`, floor `MIN_BUDGET`) and defer
/// overflow to later ticks so huge TNT chains keep the server near 20 TPS.
const TICK_GOAL: std::time::Duration = std::time::Duration::from_millis(40);
const TAIL_RESERVE: std::time::Duration = std::time::Duration::from_millis(8);
const MIN_BUDGET: std::time::Duration = std::time::Duration::from_millis(2);
const BLAST_CHUNK: usize = 256;

pub fn process_pending(g: &mut Game) {
    if g.pending_blasts.is_empty() {
        return;
    }
    if !g.shared.config.explosion_tick_budget {
        while !g.pending_blasts.is_empty() {
            let n = BLAST_CHUNK.min(g.pending_blasts.len());
            let batch: Vec<[f64; 3]> = g.pending_blasts.drain(..n).collect();
            explode_batch(g, batch, 4.0);
        }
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
    let dim = world.dim();
    let min_y = dim.min_y();
    let max_y = dim.max_y();
    let reach = (power as f64 * 1.3 / 0.225 * 0.3).ceil() as i32 + 1;
    let (x0, x1) = ((c[0].floor() as i32 - reach) >> 4, (c[0].floor() as i32 + reach) >> 4);
    let (z0, z1) = ((c[2].floor() as i32 - reach) >> 4, (c[2].floor() as i32 + reach) >> 4);
    let ylo = (c[1].floor() as i32 - reach).max(min_y);
    let yhi = (c[1].floor() as i32 + reach).min(max_y);
    if ylo > yhi {
        return true;
    }
    let (s0, s1) = (((ylo - min_y) >> 4) as usize, ((yhi - min_y) >> 4) as usize);
    for cx in x0..=x1 {
        for cz in z0..=z1 {
            let Some(slot) = world.chunks.get(&rine_world::ChunkPos::new(cx, cz)) else { continue };
            for sy in s0..=s1.min(slot.chunk.sections.len().saturating_sub(1)) {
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

/// Vanilla `Level.ExplosionInteraction` mapped to its drop-decay & griefing rules (`ServerLevel.explode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplosionKind {
    Tnt,
    Block,
    Mob,
    /// `Level.ExplosionInteraction.NONE`: damages/knocks back entities without destroying blocks.
    None,
}

pub fn explode_batch(g: &mut Game, centers: Vec<[f64; 3]>, power: f32) {
    explode_batch_kind(g, rine_world::DimensionId::Overworld, centers, power, false, ExplosionKind::Tnt);
}

pub fn explode_batch_kind(
    g: &mut Game,
    dim: rine_world::DimensionId,
    centers: Vec<[f64; 3]>,
    power: f32,
    fire: bool,
    kind: ExplosionKind,
) {
    explode_batch_impl(g, dim, centers, power, fire, kind, false, None, "explosion");
}

/// Explosion with an explicit damage cause (e.g. `"bad_respawn_point"` for Nether/End beds & anchors).
pub fn explode_batch_cause(
    g: &mut Game,
    dim: rine_world::DimensionId,
    centers: Vec<[f64; 3]>,
    power: f32,
    fire: bool,
    kind: ExplosionKind,
    cause: &'static str,
) {
    explode_batch_impl(g, dim, centers, power, fire, kind, false, None, cause);
}

/// Explosion attributed to a player name so `Team.friendlyFire` (`can_harm_player`) is enforced.
pub fn explode_batch_sourced(
    g: &mut Game,
    dim: rine_world::DimensionId,
    centers: Vec<[f64; 3]>,
    power: f32,
    fire: bool,
    kind: ExplosionKind,
    source_player: Option<&str>,
    cause: &'static str,
) {
    explode_batch_impl(g, dim, centers, power, fire, kind, false, source_player, cause);
}

/// Vanilla `WitherSkull` dangerous (blue) explosion: caps block explosion resistance to
/// `min(0.8, resistance)` for every block where `WitherBoss.canDestroy(state)` is true.
pub fn explode_batch_wither_dangerous(
    g: &mut Game,
    dim: rine_world::DimensionId,
    centers: Vec<[f64; 3]>,
    power: f32,
) {
    explode_batch_impl(g, dim, centers, power, false, ExplosionKind::Mob, true, None, "explosion");
}

#[allow(clippy::too_many_arguments)]
fn explode_batch_impl(
    g: &mut Game,
    dim: rine_world::DimensionId,
    mut centers: Vec<[f64; 3]>,
    power: f32,
    fire: bool,
    kind: ExplosionKind,
    wither_dangerous: bool,
    source_player: Option<&str>,
    cause: &'static str,
) {
    if centers.is_empty() || !(power > 0.0) {
        return;
    }
    if g.plugins.is_some() {
        centers.retain(|&c| !super::plugins::emit_explosion(g.plugins.as_ref(), dim, c, power, 0));
        if centers.is_empty() {
            return;
        }
    }
    if !g.blocks.sculk.is_empty(dim) {
        for &c in &centers {
            super::blocks::sculk::emit_game_event(
                g,
                dim,
                super::blocks::sculk::GameEvent::Explode,
                c,
                Default::default(),
            );
        }
    }
    use super::cmd::rules;
    let destroy_blocks = match kind {
        ExplosionKind::Mob => g.rules.bool_at(rules::IDX_MOB_GRIEFING),
        ExplosionKind::Tnt | ExplosionKind::Block => true,
        ExplosionKind::None => false,
    };
    let drop_decay = match kind {
        ExplosionKind::Block => g.rules.bool_at(rules::IDX_BLOCK_EXPLOSION_DROP_DECAY),
        ExplosionKind::Mob => g.rules.bool_at(rules::IDX_MOB_EXPLOSION_DROP_DECAY),
        ExplosionKind::Tnt => g.rules.bool_at(rules::IDX_TNT_EXPLOSION_DROP_DECAY),
        ExplosionKind::None => false,
    };
    let block_drops = g.rules.bool_at(rules::IDX_BLOCK_DROPS);
    let tnt_explodes = g.rules.bool_at(rules::IDX_TNT_EXPLODES);
    let ids = ids();
    let lut = explode_lut();
    let tick = g.tick;
    let p = power as f64;
    let reach = 2.0 * p;
    let grid = Grid::build(&centers, reach);
    let t0 = std::time::Instant::now();

    // ---- phase A: block rays, parallel, read-only world
    let blasts: Vec<Vec<(BlockPos, u16)>> = if !destroy_blocks {
        vec![Vec::new(); centers.len()]
    } else {
        let world = g.dim_world(dim);
        centers
            .par_iter()
            .map_init(|| ChunkReader::new(world), |rd, c| {
                if surely_air(world, rd, *c, power) {
                    return Vec::new();
                }
                let mut out = Vec::with_capacity(64);
                blast_cells(
                    *c,
                    power,
                    seed_for(*c, tick),
                    |x, y, z| rd.get(x, y, z),
                    |s| {
                        let mut bp = lut.props.get(s as usize).copied().unwrap_or_else(|| props_of(s));
                        if wither_dangerous && super::entity::ai::wither::can_destroy_state(s) {
                            bp.resistance = bp.resistance.min(0.8);
                            bp.breakable = true;
                        }
                        bp
                    },
                    &mut out,
                );
                out
            })
            .collect()
    };
    let counts: Vec<i32> = blasts.iter().map(|v| v.len() as i32).collect();
    let t_a = t0.elapsed();

    // ---- phase C: entity knockback & mob damage (`ServerExplosion.hurtEntities`)
    // Entities outside the batch's bounding box (+ reach) skip the grid lookup.
    let mut lo = [f64::MAX; 3];
    let mut hi = [f64::MIN; 3];
    for c in &centers {
        for a in 0..3 {
            lo[a] = lo[a].min(c[a] - reach);
            hi[a] = hi[a].max(c[a] + reach);
        }
    }
    let ent_hits: Vec<(usize, [f64; 3], f32)> = {
        let world = g.dim_world(dim);
        let effect = &g.cs.effect;
        g.entities
            .list
            .par_iter()
            .enumerate()
            .filter_map(|(idx, e)| {
                if e.removed || e.dim != dim {
                    return None;
                }
                let m = e.mid();
                if (0..3).any(|a| m[a] < lo[a] || m[a] > hi[a]) {
                    return None;
                }
                let mut acc = [0.0f64; 3];
                let mut dmg = 0.0f32;
                if let entity::Kind::Mob(mob) = &e.kind {
                    if mob.dead {
                        return None;
                    }
                    let (w, h) = e.size();
                    let half_w = (w * 0.5).max(0.1);
                    let height = h.max(0.2);
                    let eye = [e.pos[0], e.pos[1] + height * 0.85, e.pos[2]];
                    let kb_scale = 1.0
                        - effect
                            .attr_value(e.eid, super::cmd::commands::effect::ATTR_EXPLOSION_KNOCKBACK_RES)
                            .clamp(0.0, 1.0);
                    let mut rd = ChunkReader::new(world);
                    grid.visit(eye, |i| {
                        let c = centers[i];
                        let d = [eye[0] - c[0], eye[1] - c[1], eye[2] - c[2]];
                        let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                        if dist > reach {
                            return;
                        }
                        let impact = (1.0 - dist / reach) * exposure_box(&mut rd, c, e.pos, half_w, height);
                        if impact <= 0.0 {
                            return;
                        }
                        let dir = if dist > 1e-9 { [d[0] / dist, d[1] / dist, d[2] / dist] } else { [0.0, 1.0, 0.0] };
                        let kb = impact * kb_scale;
                        acc[0] += dir[0] * kb;
                        acc[1] += dir[1] * kb;
                        acc[2] += dir[2] * kb;
                        let d_val = ((impact * impact + impact) / 2.0 * 7.0 * reach + 1.0) as f32;
                        dmg = dmg.max(d_val);
                    });
                } else {
                    let (w, h) = e.size();
                    let half_w = (w * 0.5).max(0.1);
                    let height = h.max(0.2);
                    let takes_dmg = matches!(
                        e.kind,
                        entity::Kind::Item { .. }
                            | entity::Kind::Boat(_)
                            | entity::Kind::Minecart(_)
                            | entity::Kind::XpOrb { .. }
                    );
                    let mut rd = ChunkReader::new(world);
                    grid.visit(m, |i| {
                        let c = centers[i];
                        let d = [m[0] - c[0], m[1] - c[1], m[2] - c[2]];
                        let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                        if dist > reach {
                            return;
                        }
                        let exp = exposure_box(&mut rd, c, e.pos, half_w, height);
                        let impact = (1.0 - dist / reach) * exp;
                        if impact <= 0.0 {
                            return;
                        }
                        let dir = if dist > 1e-9 { [d[0] / dist, d[1] / dist, d[2] / dist] } else { [0.0, 1.0, 0.0] };
                        acc[0] += dir[0] * impact;
                        acc[1] += dir[1] * impact;
                        acc[2] += dir[2] * impact;
                        if takes_dmg {
                            let d_val = ((impact * impact + impact) / 2.0 * 7.0 * reach + 1.0) as f32;
                            dmg = dmg.max(d_val);
                        }
                    });
                }
                if acc == [0.0; 3] && dmg <= 0.0 { None } else { Some((idx, acc, dmg)) }
            })
            .collect()
    };
    let entity_drops = g.rules.bool("entity_drops");
    let ents_data = &rine_data::get().entities;
    let mut mob_damaged: Vec<(i32, bool)> = Vec::new();
    let mut vehicle_drops: Vec<([f64; 3], Stack)> = Vec::new();
    for (idx, acc, dmg) in ent_hits {
        let e = &mut g.entities.list[idx];
        if acc != [0.0; 3] {
            e.vel[0] += acc[0];
            e.vel[1] += acc[1];
            e.vel[2] += acc[2];
            e.asleep = false;
        }
        if dmg > 0.0 {
            let inv = g.ent_meta.get(&e.eid).is_some_and(|m| m.invulnerable);
            let pos = e.pos;
            let mut vel = e.vel;
            let on_g = e.on_ground;
            let eid = e.eid;
            let ty = e.ty;
            match &mut e.kind {
                entity::Kind::Mob(m) => {
                    let res = entity::ai::hurt_mob(m, pos, &mut vel, on_g, inv, dmg, cause, None, None, tick);
                    e.vel = vel;
                    if res.applied {
                        if res.took_full {
                            g.entities.extra.push((eid, out::frame(out::Meta::new(eid).float(9, m.health.max(0.0)).finish())));
                            mob_damaged.push((eid, res.died));
                        } else if res.died {
                            mob_damaged.push((eid, true));
                        }
                    }
                }
                entity::Kind::Item { stack, health, .. } if !inv => {
                    if stack.item != lut.nether_star_item && !stack.damage_resistant_matches("explosion") {
                        let rem = (*health as f32) - dmg;
                        if rem <= 0.0 {
                            e.removed = true;
                        } else {
                            *health = rem.ceil() as i16;
                        }
                    }
                }
                entity::Kind::XpOrb { .. } if !inv => {
                    if dmg >= 5.0 {
                        e.removed = true;
                    }
                }
                entity::Kind::Boat(bs) if !inv => {
                    let ent_name = ents_data.get(ty as u32).map_or("", |en| en.name.as_str());
                    let mut dmg_acc = bs.damage;
                    let mut hdir = bs.hurt_dir.clamp(-1, 1) as i8;
                    let res = entity::ai::systems::riding::hurt_vehicle(eid, ent_name, &mut dmg_acc, &mut hdir, dmg, false, entity_drops);
                    bs.damage = dmg_acc;
                    bs.hurt_dir = i32::from(hdir);
                    bs.hurt_time = 10;
                    g.entities.extra.push((eid, res.meta_frame));
                    if res.destroyed {
                        e.removed = true;
                        if let Some(st) = res.drop_item {
                            vehicle_drops.push(([pos[0], pos[1] + 0.25, pos[2]], st));
                        }
                    }
                }
                entity::Kind::Minecart(mc) if !inv => {
                    let ent_name = ents_data.get(ty as u32).map_or("", |en| en.name.as_str());
                    let mut dmg_acc = mc.damage;
                    let mut hdir = 1i8;
                    let res = entity::ai::systems::riding::hurt_vehicle(eid, ent_name, &mut dmg_acc, &mut hdir, dmg, false, entity_drops);
                    mc.damage = dmg_acc;
                    g.entities.extra.push((eid, res.meta_frame));
                    if res.destroyed {
                        e.removed = true;
                        if let Some(st) = res.drop_item {
                            vehicle_drops.push(([pos[0], pos[1] + 0.25, pos[2]], st));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    for (vpos, st) in vehicle_drops {
        entity::spawn_item_in(g, dim, vpos, [0.0, 0.2, 0.0], st, 10);
    }
    for (eid, died) in mob_damaged {
        super::interact::broadcast_entity_damage(g, eid, cause, None);
        if died {
            g.entities.extra.push((eid, out::frame(out::entity_event(eid, 3))));
        }
    }

    // ---- phase D: players, exposure-weighted knockback and damage (pre-blast world)
    let players: Vec<(usize, [f64; 3], [f64; 3], f64, f64, bool, bool, f64, bool)> = g
        .players
        .iter()
        .flatten()
        .filter(|pl| pl.dim == dim)
        .map(|pl| {
            let kb_scale = if pl.gamemode == 1 && pl.flying {
                0.0
            } else {
                1.0 - g
                    .cs
                    .effect
                    .attr_value(pl.eid, super::cmd::commands::effect::ATTR_EXPLOSION_KNOCKBACK_RES)
                    .clamp(0.0, 1.0)
            };
            let can_harm = source_player.map_or(true, |atk| g.cs.scoreboard.can_harm_player(atk, &pl.name));
            (pl.slot, pl.pos, pl.eye(), pl.half_width(), pl.height(), pl.dead, pl.gamemode == 3, kb_scale, can_harm)
        })
        .collect();
    let hits: Vec<Hit> = {
        let world = g.dim_world(dim);
        players
            .par_iter()
            .filter(|(_, _, _, _, _, dead, spectator, _, _)| !dead && !spectator)
            .map(|&(slot, feet, eye, half_w, height, _, _, kb_scale, can_harm)| {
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
                    let impact = (1.0 - dist / reach) * exposure_box(&mut rd, c, feet, half_w, height);
                    if impact <= 0.0 {
                        return;
                    }
                    let dir = if dist > 1e-9 { [d[0] / dist, d[1] / dist, d[2] / dist] } else { [0.0, 1.0, 0.0] };
                    let kb = impact * kb_scale;
                    for a in 0..3 {
                        knock[a] += dir[a] * kb;
                    }
                    if can_harm {
                        let dmg = ((impact * impact + impact) / 2.0 * 7.0 * reach + 1.0) as f32;
                        damage = damage.max(dmg);
                    }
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
            super::interact::damage(g, h.slot, h.damage, cause);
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
    let fire_state = if fire { b.default_state("minecraft:fire") } else { 0 };
    let mut drops: AHashMap<(u32, i32, i32, i32), i32> = AHashMap::new();
    let mut shulker_drops: Vec<(BlockPos, Stack)> = Vec::new();
    let mut content_drops: Vec<(BlockPos, Stack)> = Vec::new();
    let mut drop_buf = Vec::with_capacity(4);
    for &(pos, st) in &all {
        if !g.dim_world(dim).is_loaded(pos.x, pos.z) {
            continue;
        }
        let blk = b.state(st).block;
        let is_tnt = blk == lut.tnt_block;
        let ck = lut.container_kind.get(blk as usize).copied().unwrap_or(CK_NONE);
        if ck == CK_SHULKER {
            let mut s = Stack::new(b.state(st).item, 1);
            let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
            let ch = g.dim_world(dim).chunks.get(&cp).map(|sl| sl.chunk.as_ref());
            let live = super::containers::block_items_in(dim, pos);
            let timers = super::containers::furnace_timers_in(dim, pos);
            super::blockent::add_block_data_to_item(ch, pos, st, live, timers, &mut s);
            shulker_drops.push((pos, s));
        } else if ck == CK_BE_DROP {
            let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
            let ch = g.dim_world(dim).chunks.get(&cp).map(|sl| sl.chunk.as_ref());
            loot::block_drops_into(st, 0, &mut drop_buf);
            let base_len = drop_buf.len();
            super::blockent::apply_be_break_drops(ch, pos, st, &Stack::EMPTY, false, &mut drop_buf);
            for (di, s) in drop_buf.drain(..).enumerate() {
                if !s.is_empty() {
                    if di >= base_len {
                        content_drops.push((pos, s));
                    } else if block_drops {
                        shulker_drops.push((pos, s));
                    }
                }
            }
        } else if ck == CK_BEEHIVE {
            g.blocks.beehives.remove(dim, pos);
        }
        g.dim_world_mut(dim).set_block(pos, air);
        if ck == CK_SHULKER || ck == CK_CONTAINER {
            super::containers::block_removed_in(g, dim, pos, st);
        }
        if is_tnt {
            // `TntBlock.wasExploded` + `ServerExplosion.interactWithBlocks`: only chain-prime when `tnt_explodes` is true.
            if tnt_explodes {
                let fuse = 10 + (rand_f64(seed_for([pos.x as f64, pos.y as f64, pos.z as f64], tick)) * 20.0) as i32;
                entity::spawn_tnt_in(g, dim, [pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5], fuse);
            }
        } else if block_drops && ck != CK_SHULKER && ck != CK_BE_DROP {
            loot::block_drops_into(st, 0, &mut drop_buf);
            for (si, s) in drop_buf.iter().enumerate() {
                let keep = if drop_decay && power > 0.0 {
                    // `ApplyExplosionDecay.run`: each item survives with probability `1.0 / radius`.
                    let prob = 1.0_f64 / power as f64;
                    let base = seed_for(
                        [pos.x as f64, pos.y as f64, pos.z as f64],
                        tick ^ ((si as u64 + 1).wrapping_mul(0x517C_C1B7_2722_0A95)),
                    );
                    let mut kept = 0i32;
                    for k in 0..s.count {
                        if rand_f64(base ^ (k as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)) <= prob {
                            kept += 1;
                        }
                    }
                    kept
                } else {
                    s.count
                };
                if keep > 0 {
                    *drops.entry((s.item, pos.x >> 1, pos.y >> 1, pos.z >> 1)).or_insert(0) += keep;
                }
            }
        }
    }
    if fire && fire_state != 0 {
        for &(pos, _) in &all {
            let s = seed_for([pos.x as f64, pos.y as f64, pos.z as f64], tick ^ 0xF1AE);
            if rand_f64(s) < (1.0 / 3.0) {
                let cur = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
                let below = g.dim_world(dim).get_block(pos.x, pos.y - 1, pos.z);
                if b.is_air(cur) && b.has(below, rine_data::blocks::flag::FULL_CUBE) {
                    g.dim_world_mut(dim).set_block(pos, fire_state);
                }
            }
        }
    }
    for (pos, s) in content_drops {
        let (at, vel) = crate::item_drops::pop_resource_pos_vel(pos);
        entity::spawn_item_in(g, dim, at, vel, s, ITEM_DROP_DELAY);
    }
    if block_drops {
        for (pos, s) in shulker_drops {
            let (at, vel) = crate::item_drops::pop_resource_pos_vel(pos);
            entity::spawn_item_in(g, dim, at, vel, s, ITEM_DROP_DELAY);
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
            super::entity::spawn_item_in(g, dim, center, vel, Stack::new(item, take), ITEM_DROP_DELAY);
        }
    }

    if !g.entities.item_frames.is_empty() {
        let entity_drops = g.rules.bool_at(rules::IDX_ENTITY_DROPS);
        let reach_sq = (reach as f64) * (reach as f64);
        let mut broken: Vec<(i32, [f64; 3], [i32; 3], &'static str, Option<Stack>, Option<Stack>)> = Vec::new();
        for e in &mut g.entities.list {
            if e.removed || e.dim != dim {
                continue;
            }
            let super::entity::Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ItemFrame(f)) = &mut e.kind else {
                continue;
            };
            if g.ent_meta.get(&e.eid).is_some_and(|m| m.invulnerable) {
                continue;
            }
            let pos = e.pos;
            let hit = centers.iter().any(|c| {
                let dx = pos[0] - c[0];
                let dy = pos[1] - c[1];
                let dz = pos[2] - c[2];
                dx * dx + dy * dy + dz * dz <= reach_sq
            });
            if !hit {
                continue;
            }
            let custom_name = g.ent_meta.get(&e.eid).and_then(|m| m.custom_name.as_ref()).map(|t| t.to_nbt());
            let roll = rand_f64(tick ^ (e.eid as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)) as f32;
            if let super::entity::ai::misc_ent::FrameHurtOut::BrokeFrame { frame_drop, item_drop, drop_pos, sound } =
                f.hurt(true, false, entity_drops, roll, custom_name.as_ref())
            {
                e.removed = true;
                broken.push((e.eid, drop_pos, f.block_pos(), sound, frame_drop, item_drop));
            }
        }
        for (eid, drop_pos, bp, sound, frame_drop, item_drop) in broken {
            g.entities.item_frames.unregister(eid);
            super::track::sound_near_dim(g, dim, sound, 6, drop_pos, 1.0, 1.0, None);
            if let Some(st) = frame_drop {
                super::entity::spawn_item_in(g, dim, drop_pos, [0.0, 0.2, 0.0], st, ITEM_DROP_DELAY);
            }
            if let Some(st) = item_drop {
                super::entity::spawn_item_in(g, dim, drop_pos, [0.0, 0.2, 0.0], st, ITEM_DROP_DELAY);
            }
            super::redstone::container_changed(g.dim_world_mut(dim), BlockPos::new(bp[0], bp[1], bp[2]));
        }
    }
    if g.entities.item_frames.has_paintings() {
        let entity_drops = g.rules.bool_at(rules::IDX_ENTITY_DROPS);
        let reach_sq = (reach as f64) * (reach as f64);
        let mut broken_paintings: Vec<([f64; 3], &'static str, Option<Stack>)> = Vec::new();
        for e in &mut g.entities.list {
            if e.removed || e.dim != dim {
                continue;
            }
            let super::entity::Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Painting(p)) = &e.kind else {
                continue;
            };
            if g.ent_meta.get(&e.eid).is_some_and(|m| m.invulnerable) {
                continue;
            }
            let pos = e.pos;
            let hit = centers.iter().any(|c| {
                let dx = pos[0] - c[0];
                let dy = pos[1] - c[1];
                let dz = pos[2] - c[2];
                dx * dx + dy * dy + dz * dz <= reach_sq
            });
            if !hit {
                continue;
            }
            let custom_name = g.ent_meta.get(&e.eid).and_then(|m| m.custom_name.as_ref()).map(|t| t.to_nbt());
            let (drop, drop_pos, sound) = p.drop_result(false, entity_drops, custom_name.as_ref());
            e.removed = true;
            broken_paintings.push((drop_pos, sound, drop));
        }
        for (drop_pos, sound, drop) in broken_paintings {
            g.entities.item_frames.unregister_painting();
            super::track::sound_near_dim(g, dim, sound, 6, drop_pos, 1.0, 1.0, None);
            if let Some(st) = drop {
                super::entity::spawn_item_in(g, dim, drop_pos, [0.0, 0.2, 0.0], st, ITEM_DROP_DELAY);
            }
        }
    }
    // `ArmorStand.hurtServer`: explosions destroy non-invisible, non-marker, non-invulnerable stands (`brokenByAnything`).
    {
        let entity_drops = g.rules.bool_at(rules::IDX_ENTITY_DROPS);
        let reach_sq = (reach as f64) * (reach as f64);
        let mut broken_stands: Vec<([f64; 3], Vec<Stack>)> = Vec::new();
        for e in &mut g.entities.list {
            if e.removed || e.dim != dim {
                continue;
            }
            let super::entity::Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ArmorStand(stand)) = &mut e.kind else {
                continue;
            };
            let pos = e.pos;
            let hit = centers.iter().any(|c| {
                let dx = pos[0] - c[0];
                let dy = pos[1] - c[1];
                let dz = pos[2] - c[2];
                dx * dx + dy * dy + dz * dz <= reach_sq
            });
            if !hit {
                continue;
            }
            let invulnerable = g.ent_meta.get(&e.eid).is_some_and(|m| m.invulnerable);
            if let Some(drops) = stand.hurt_by_explosion(invulnerable, entity_drops) {
                e.removed = true;
                broken_stands.push((pos, drops));
            }
        }
        for (pos, drops) in broken_stands {
            super::track::sound_near_dim(g, dim, "minecraft:entity.armor_stand.break", 6, pos, 1.0, 1.0, None);
            let above = [pos[0].floor() + 0.5, pos[1].floor() + 1.5, pos[2].floor() + 0.5];
            for st in drops {
                super::entity::spawn_item_in(g, dim, above, [0.0, 0.2, 0.0], st, ITEM_DROP_DELAY);
            }
        }
    }
    // `EndCrystal.hurtServer`: explosions destroy non-invulnerable crystals without chaining explosions.
    {
        let reach_sq = (reach as f64) * (reach as f64);
        let mut destroyed_crystals: Vec<(i32, [f64; 3])> = Vec::new();
        for e in &mut g.entities.list {
            if e.removed || e.dim != dim {
                continue;
            }
            if !matches!(e.kind, super::entity::Kind::Utility(super::entity::ai::misc_ent::UtilityKind::EndCrystal { .. })) {
                continue;
            }
            if g.ent_meta.get(&e.eid).is_some_and(|m| m.invulnerable) {
                continue;
            }
            let pos = e.pos;
            let hit = centers.iter().any(|c| {
                let dx = pos[0] - c[0];
                let dy = pos[1] - c[1];
                let dz = pos[2] - c[2];
                dx * dx + dy * dy + dz * dz <= reach_sq
            });
            if hit {
                e.removed = true;
                destroyed_crystals.push((e.eid, pos));
            }
        }
        if dim == rine_world::DimensionId::End {
            for (eid, pos) in destroyed_crystals {
                super::dimension::dragon::on_crystal_destroyed(g, eid, pos);
            }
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
        .filter(|(_, _, _, _, _, dead, spectator, _, _)| !dead && !spectator)
        .map(|&(_, _, eye, _, _, _, _, _, _)| nearest(&centers, eye, PACKETS_PER_PLAYER, PACKET_RANGE))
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

    #[test]
    fn waterlogged_blocks_have_fluid_explosion_resistance() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let dry_stairs = b.default_state("minecraft:oak_stairs");
        let wet_stairs = crate::game::blocks::props::setb(dry_stairs, crate::game::blocks::props::Pr::Waterlogged, true);
        let dry_p = props_of(dry_stairs);
        let wet_p = props_of(wet_stairs);
        assert!(dry_p.resistance < 10.0, "dry oak stairs should have normal resistance");
        assert!(wet_p.resistance >= 100.0, "waterlogged stairs must inherit water's 100.0 resistance");
        let out = {
            let mut v = Vec::new();
            blast_cells([0.5, 0.5, 0.5], 4.0, 7, |_, _, _| wet_stairs, props_of, &mut v);
            v
        };
        assert!(out.is_empty(), "waterlogged stairs must survive power-4 TNT");
    }

    #[test]
    fn explosion_hurts_mobs_and_respects_kb_resistance_and_friendly_fire() {
        rine_data::init();
        let cfg = crate::config::Config::default();
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = std::sync::Arc::new(crate::net::Shared {
            config: cfg,
            online: std::sync::atomic::AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        let mut g = Game::new(shared, new_rx, wake_rx, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
        let cp = ChunkPos::new(0, 0);
        let mut chunk = rine_world::Chunk::new_for(cp, rine_world::DimensionId::Overworld);
        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        for lx in 0..16 {
            for lz in 0..16 {
                chunk.set(lx, 63, lz, stone);
            }
        }
        g.world.chunks.insert(
            cp,
            crate::game::world::ChunkSlot {
                chunk: Box::new(chunk),
                frame: None,
                forget_frame: None,
                viewers: Vec::new(),
                idle_since: 0,
                uid: 1,
            },
        );

        // Spawn a zombie 2 blocks from blast -> must take explosion damage
        let zombie_ty = rine_data::get().entities.id("zombie").unwrap() as u16;
        let zeid = entity::spawn_mob(&mut g, zombie_ty, [6.5, 64.0, 6.5]);
        let hp_before = match &g.entities.get(zeid).unwrap().kind {
            entity::Kind::Mob(m) => m.health,
            _ => unreachable!(),
        };

        // Add two players on the same team with friendlyFire = false
        let add_p = |g: &mut Game, slot: usize, name: &str, pos: [f64; 3]| {
            let (_in_tx, in_rx) = crossbeam_channel::unbounded();
            let (out_tx, _out_rx) = tokio::sync::mpsc::unbounded_channel();
            let np = crate::net::NewPlayer {
                name: name.into(),
                uuid: uuid::Uuid::new_v4(),
                properties: Vec::new(),
                info: crate::net::ClientInfo::default(),
                inbound: in_rx,
                outbound: out_tx,
                alive: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
                backlog: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                addr: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
                saved: None,
            };
            let eid = g.alloc_eid();
            let mut p = crate::game::player::Player::new(np, slot, eid, pos, 0, 8);
            p.client_loaded = true;
            p.client_loaded_timeout = 0;
            g.by_eid.insert(eid, slot);
            if g.players.len() <= slot {
                g.players.resize_with(slot + 1, || None);
            }
            g.players[slot] = Some(p);
            eid
        };
        let _alice = add_p(&mut g, 0, "Alice", [2.5, 64.0, 2.5]);
        let bob = add_p(&mut g, 1, "Bob", [6.5, 64.0, 4.5]);
        let mut team = super::super::cmd::commands::scoreboard::Team::new("t1");
        team.friendly_fire = false;
        team.members.push("Alice".into());
        team.members.push("Bob".into());
        g.cs.scoreboard.insert_team(team);

        // Give Bob 100% explosion_knockback_resistance
        g.cs.effect.set_transient_mod(bob, super::super::cmd::commands::effect::ATTR_EXPLOSION_KNOCKBACK_RES, "test:blast", Some(1.0), 0);

        explode_batch_sourced(
            &mut g,
            rine_world::DimensionId::Overworld,
            vec![[6.5, 64.5, 5.5]],
            4.0,
            false,
            ExplosionKind::None,
            Some("Alice"),
            "explosion",
        );

        let hp_after = match &g.entities.get(zeid).unwrap().kind {
            entity::Kind::Mob(m) => m.health,
            _ => unreachable!(),
        };
        assert!(hp_after < hp_before, "explosion must damage nearby zombie ({hp_before} -> {hp_after})");
        assert_eq!(g.player(1).unwrap().health, 20.0, "friendlyFire=false must protect teammate Bob from Alice's blast");
    }

    #[test]
    fn wind_charge_triggers_blocks_and_sends_explode_packet() {
        rine_data::init();
        let mut g = crate::game::redstone::game_tests::setup("wind_charge");
        let dim = rine_world::DimensionId::Overworld;
        let b = &rine_data::get().blocks;
        let c = crate::game::redstone::game_tests::origin(&g).offset(0, 2, 0);
        let lever_pos = c.offset(1, 0, 0);
        let door_lo = c.offset(-1, 0, 0);
        let door_hi = c.offset(-1, 1, 0);
        let bulb_pos = c.offset(0, 0, 1);
        let btn_pos = c.offset(0, 0, -1);

        g.world.set_block(c, 0);
        g.world.set_block(lever_pos, b.default_state("lever"));
        g.world.set_block(door_lo, b.parse_state("minecraft:oak_door[half=lower,open=false,powered=false]").unwrap());
        g.world.set_block(door_hi, b.parse_state("minecraft:oak_door[half=upper,open=false,powered=false]").unwrap());
        g.world.set_block(bulb_pos, b.parse_state("minecraft:copper_bulb[lit=false,powered=false]").unwrap());
        g.world.set_block(btn_pos, b.default_state("oak_button"));

        let triggered = explode_wind_charge(
            &mut g,
            dim,
            [c.x as f64 + 0.5, c.y as f64 + 0.5, c.z as f64 + 0.5],
            1.2,
            1.22,
            0,
            false,
        );
        assert!(triggered >= 4, "expected lever, door, copper bulb, and button triggered, got {triggered}");
        assert_eq!(b.get_prop(g.world.get_block(lever_pos.x, lever_pos.y, lever_pos.z), "powered"), Some("true"));
        assert_eq!(b.get_prop(g.world.get_block(door_lo.x, door_lo.y, door_lo.z), "open"), Some("true"));
        assert_eq!(b.get_prop(g.world.get_block(bulb_pos.x, bulb_pos.y, bulb_pos.z), "lit"), Some("true"));
        assert_eq!(b.get_prop(g.world.get_block(btn_pos.x, btn_pos.y, btn_pos.z), "powered"), Some("true"));
    }

    #[test]
    fn process_pending_defaults_to_same_tick_and_respects_opt_in_budget() {
        rine_data::init();
        // 1. Default config (`explosion_tick_budget = false`) matches vanilla 26.3:
        //    all queued blasts finish in the same tick even if the tick already exceeded TICK_GOAL.
        assert!(!crate::config::Config::default().explosion_tick_budget);
        let mut g = crate::game::redstone::game_tests::setup("expl_default_same_tick");
        let o = crate::game::redstone::game_tests::origin(&g);
        for _ in 0..300 {
            g.pending_blasts.push_back([o.x as f64 + 0.5, 220.5, o.z as f64 + 0.5]);
        }
        g.tick_started = std::time::Instant::now() - std::time::Duration::from_millis(100);
        process_pending(&mut g);
        assert!(g.pending_blasts.is_empty(), "default vanilla mode must resolve all explosions in the same tick");

        // 2. Opt-in `explosion_tick_budget = true` defers overflow past MIN_BUDGET/TICK_GOAL.
        let dir = std::env::temp_dir().join(format!("rine-expl-budget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let config = crate::config::Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            explosion_tick_budget: true,
            ..crate::config::Config::default()
        };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = std::sync::Arc::new(crate::net::Shared {
            config,
            online: std::sync::atomic::AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        let mut gb = Game::new(shared, new_rx, wake_rx, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
        let cp = ChunkPos::new(0, 0);
        let mut ch = rine_world::Chunk::new(cp);
        let stone = rine_data::get().blocks.default_state("stone");
        for x in 0..16 {
            for z in 0..16 {
                for y in 60..66 {
                    ch.set_raw(x, y, z, stone);
                }
            }
        }
        ch.finish_bulk();
        gb.world.chunks.insert(cp, ChunkSlot { chunk: Box::new(ch), frame: None, forget_frame: None, viewers: Vec::new(), idle_since: 0, uid: 1 });
        gb.blast_ms = 50.0; // force batch size = 1 per iteration
        for _ in 0..500 {
            gb.pending_blasts.push_back([8.5, 65.5, 8.5]);
        }
        gb.tick_started = std::time::Instant::now() - std::time::Duration::from_millis(100);
        process_pending(&mut gb);
        assert!(
            !gb.pending_blasts.is_empty() && gb.pending_blasts.len() < 500,
            "opt-in explosion_tick_budget must make progress and defer overflow (remaining={})",
            gb.pending_blasts.len()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Vanilla `AbstractWindCharge.explode` + `ServerExplosion` (`ExplosionInteraction.TRIGGER`):
/// - Ray-marches blocks in `radius`, triggering doors, trapdoors, fence gates, buttons, levers,
///   copper bulbs, bells, candles/candle cakes, chorus flowers, and decorated pots.
/// - Applies knockback to nearby players & entities respecting `explosion_knockback_resistance`,
///   and records `current_impulse_impact_pos` on affected players for wind-charge fall immunity.
/// - Sends `ClientboundExplodePacket` with `gust_emitter_small`/`gust_emitter_large` and
///   `entity.wind_charge.wind_burst` / `entity.breeze.wind_burst` sound.
/// - Emits `GameEvent::Explode`.
/// Precomputed O(1) LUT of `#minecraft:blocks_wind_charge_explosions` indexed by block ID.
fn wind_charge_blocking_blocks() -> &'static [bool] {
    static LUT: std::sync::OnceLock<Vec<bool>> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let d = rine_data::get();
        let mut v = vec![false; d.blocks.blocks.len()];
        for b in &d.blocks.blocks {
            if d.registries.tag_contains("minecraft:block", "minecraft:blocks_wind_charge_explosions", &b.name) {
                v[b.id as usize] = true;
            }
        }
        v
    })
}

/// Returns the number of triggered blocks.
pub fn explode_wind_charge(
    g: &mut Game,
    dim: rine_world::DimensionId,
    center: [f64; 3],
    radius: f32,
    knockback_mult: f64,
    _source_eid: i32,
    is_breeze: bool,
) -> usize {
    use super::blocks::props::{getb, setb, Pr};
    use super::redstone::data::{self as rs_data, K};

    // 1. Collect unique blocks touched by the explosion rays (respecting `#blocks_wind_charge_explosions`)
    let mut hit_blocks: Vec<(BlockPos, u16)> = Vec::new();
    let seed = g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (center[0].to_bits() ^ center[2].to_bits());
    {
        let w = g.dim_world(dim);
        let blocks = &rine_data::get().blocks;
        let blocking = wind_charge_blocking_blocks();
        blast_cells(
            center,
            radius,
            seed,
            |x, y, z| w.get_block(x, y, z),
            |st| {
                if blocks.is_air(st) {
                    return BlockProps { air: true, resistance: 0.0, breakable: false };
                }
                let blk_id = blocks.state(st).block as usize;
                // `#minecraft:blocks_wind_charge_explosions`: blocks that block wind charge rays
                if blocking.get(blk_id).copied().unwrap_or(false) {
                    return BlockProps { air: false, resistance: 3600000.0, breakable: false };
                }
                BlockProps { air: false, resistance: 0.0, breakable: true }
            },
            &mut hit_blocks,
        );
    }

    // 2. Apply `onExplosionHit` for `ExplosionInteraction.TRIGGER`
    let mut triggered_count = 0usize;
    let b = &rine_data::get().blocks;
    for (pos, _orig) in hit_blocks {
        let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
        if b.is_air(st) {
            continue;
        }
        let short = b.block_of(st).name.strip_prefix("minecraft:").unwrap_or("");
        match rs_data::kind(st) {
            K::Lever => {
                super::redstone::with_engine_dim(g, dim, None, |rs, l| {
                    super::redstone::engine::lever_pull(rs, l, pos, st);
                });
                triggered_count += 1;
            }
            K::Button(_) => {
                if !rs_data::on(st, rs_data::P::Powered) {
                    super::redstone::with_engine_dim(g, dim, None, |rs, l| {
                        super::redstone::engine::button_press(rs, l, pos, st);
                    });
                    triggered_count += 1;
                }
            }
            K::Door { iron: false } => {
                if b.get_prop(st, "half") == Some("lower") && !rs_data::on(st, rs_data::P::Powered) {
                    super::redstone::use_block_dim(g, dim, pos, 0);
                    triggered_count += 1;
                }
            }
            K::Trapdoor { iron: false } | K::FenceGate => {
                if !rs_data::on(st, rs_data::P::Powered) {
                    super::redstone::use_block_dim(g, dim, pos, 0);
                    triggered_count += 1;
                }
            }
            K::CopperBulb => {
                let ns = setb(st, Pr::Lit, !getb(st, Pr::Lit));
                g.dim_world_mut(dim).set_block(pos, ns);
                let snd = if getb(ns, Pr::Lit) { "minecraft:block.copper_bulb.turn_on" } else { "minecraft:block.copper_bulb.turn_off" };
                let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
                super::track::sound_near_dim(g, dim, snd, 4, at, 1.0, 1.0, None);
                super::blocks::sculk::emit_block_event(g, dim, super::blocks::sculk::GameEvent::BlockChange, pos, super::blocks::sculk::EventContext::from_block(ns));
                triggered_count += 1;
            }
            K::Bell => {
                super::redstone::with_engine_dim(g, dim, None, |rs, l| {
                    let _ = rs;
                    let _ = super::blocks::uses::bell_projectile_hit(l, st, pos, rs_data::NORTH, 0.5);
                });
                triggered_count += 1;
            }
            _ => {
                if (short.ends_with("candle") || short.ends_with("candle_cake")) && getb(st, Pr::Lit) {
                    let ns = setb(st, Pr::Lit, false);
                    g.dim_world_mut(dim).set_block(pos, ns);
                    let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
                    super::track::sound_near_dim(g, dim, "minecraft:block.candle.extinguish", 4, at, 1.0, 1.0, None);
                    super::blocks::sculk::emit_block_event(g, dim, super::blocks::sculk::GameEvent::BlockChange, pos, super::blocks::sculk::EventContext::from_block(ns));
                    triggered_count += 1;
                } else if short == "chorus_flower" {
                    g.dim_world_mut(dim).set_block(pos, 0);
                    let item = b.state(st).item;
                    if item != 0 {
                        entity::spawn_item_in(g, dim, [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5], [0.0, 0.1, 0.0], Stack::new(item, 1), 10);
                    }
                    triggered_count += 1;
                } else if short == "decorated_pot" {
                    super::redstone::decorated_pot_projectile_hit_dim(g, dim, pos);
                    triggered_count += 1;
                }
            }
        }
    }

    // 3. Knockback players & entities + ClientboundExplodePacket
    let double_r = f64::from(radius) * 2.0;
    let d = rine_data::get();
    let particle_id = d
        .registries
        .find("minecraft:particle_type")
        .and_then(|r| r.id(if radius >= EMITTER_MIN_POWER { "minecraft:gust_emitter_large" } else { "minecraft:gust_emitter_small" }))
        .unwrap_or(0);
    let sound_name = if is_breeze {
        "minecraft:entity.breeze.wind_burst"
    } else {
        "minecraft:entity.wind_charge.wind_burst"
    };
    let sound_id = d
        .registries
        .find("minecraft:sound_event")
        .and_then(|r| r.id(sound_name))
        .unwrap_or(0);
    let plain_pkt = out::frame(out::explode(center[0], center[1], center[2], radius, 0, None, particle_id, sound_id));

    let mut knocked_players: Vec<(usize, [f64; 3])> = Vec::new();
    {
        let mut rd = ChunkReader::new(g.dim_world(dim));
        for (slot, p_opt) in g.players.iter().enumerate() {
            let Some(p) = p_opt else { continue };
            if p.dim != dim || p.dead {
                continue;
            }
            let dx = p.pos[0] - center[0];
            let dy = (p.pos[1] + super::player::pose_eye_height(p.pose)) - center[1];
            let dz = p.pos[2] - center[2];
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            if dist <= PACKET_RANGE {
                if dist < double_r && p.gamemode != 3 {
                    let exp = exposure_box(&mut rd, center, p.pos, p.half_width(), p.height());
                    let impact = (1.0 - dist / double_r).max(0.0) * exp;
                    if impact > 0.0 {
                        let len = dist.max(1e-4);
                        let kb_res = g
                            .cs
                            .effect
                            .attr_value(p.eid, super::cmd::commands::effect::ATTR_EXPLOSION_KNOCKBACK_RES)
                            .clamp(0.0, 1.0);
                        let scale = impact * knockback_mult * (1.0 - kb_res);
                        knocked_players.push((slot, [dx / len * scale, (dy / len * scale).max(0.5 * impact * knockback_mult), dz / len * scale]));
                    } else {
                        knocked_players.push((slot, [0.0; 3]));
                    }
                } else {
                    knocked_players.push((slot, [0.0; 3]));
                }
            }
        }
    }
    for (slot, kv) in knocked_players {
        let has_kb = kv[0] != 0.0 || kv[1] != 0.0 || kv[2] != 0.0;
        if let Some(p) = g.player(slot) {
            if has_kb {
                p.vel[0] += kv[0];
                p.vel[1] += kv[1];
                p.vel[2] += kv[2];
                p.out.push(out::frame(out::explode(center[0], center[1], center[2], radius, 0, Some((kv[0], kv[1], kv[2])), particle_id, sound_id)));
            } else {
                p.out.push(plain_pkt.clone());
            }
        }
        if has_kb {
            if let Some((peid, ppos)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.eid, p.pos)) {
                super::survival::set_ignore_fall_damage_from_current_impulse(slot, peid, true, ppos, true);
            }
        }
    }

    // Knockback nearby entities in dimension, respecting line-of-sight exposure through solid walls.
    let ent_kbs: Vec<(usize, [f64; 3])> = {
        let mut rd = ChunkReader::new(g.dim_world(dim));
        g.entities
            .list
            .iter()
            .enumerate()
            .filter_map(|(idx, e)| {
                if e.removed || e.dim != dim {
                    return None;
                }
                let dx = e.pos[0] - center[0];
                let dy = (e.pos[1] + 0.5) - center[1];
                let dz = e.pos[2] - center[2];
                let dist = (dx * dx + dy * dy + dz * dz).sqrt();
                if dist >= double_r {
                    return None;
                }
                let (w, h) = e.size();
                let exp = exposure_box(&mut rd, center, e.pos, (w * 0.5).max(0.1), h.max(0.2));
                let falloff = (1.0 - dist / double_r).max(0.0) * exp;
                if falloff <= 0.0 {
                    return None;
                }
                let len = dist.max(0.2);
                Some((
                    idx,
                    [
                        dx / len * 0.6 * knockback_mult * falloff,
                        (dy / len * 0.6 * knockback_mult * falloff).max(0.45 * exp),
                        dz / len * 0.6 * knockback_mult * falloff,
                    ],
                ))
            })
            .collect()
    };
    for (idx, kv) in ent_kbs {
        let e = &mut g.entities.list[idx];
        e.vel[0] += kv[0];
        e.vel[1] += kv[1];
        e.vel[2] += kv[2];
        e.asleep = false;
    }

    super::blocks::sculk::emit_game_event(g, dim, super::blocks::sculk::GameEvent::Explode, center, Default::default());
    triggered_count
}

#[cfg(test)]
mod exposure_tests {
    use super::*;

    #[test]
    fn seen_percent_matches_vanilla_unobstructed_occluded_and_axis_aligned() {
        rine_data::init();
        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        let air = rine_data::get().blocks.default_state("minecraft:air");

        // 1. Unobstructed player AABB (0.6 wide x 1.8 tall) -> 1.0
        let open = seen_percent(|_, _, _| air, [0.5, 64.5, 0.5], [3.5, 64.0, 0.5], 0.3, 1.8);
        assert!((open - 1.0).abs() < 1e-6, "unobstructed exposure must be 1.0, got {open}");

        // 2. Solid stone wall at x = 2 blocking all rays -> 0.0
        let blocked = seen_percent(|x, _, _| if x == 2 { stone } else { air }, [0.5, 64.5, 0.5], [3.5, 64.0, 0.5], 0.3, 1.8);
        assert!((blocked - 0.0).abs() < 1e-6, "fully occluded exposure must be 0.0, got {blocked}");

        // 3. Partial cover (wall at x = 2, y <= 64, top face y = 65.0).
        // Exact vanilla `ServerExplosion.getSeenPercent` samples 3x5x3 = 45 points;
        // only the top row (yy = 4/4.6, fy = 65.5652) at the two nearer x columns
        // clears y = 65.0 at x = 2.0 (6 / 45 = 2 / 15).
        let partial = seen_percent(
            |x, y, _| if x == 2 && y <= 64 { stone } else { air },
            [0.5, 64.5, 0.5],
            [3.5, 64.0, 0.5],
            0.3,
            1.8,
        );
        let expected_partial = (6.0f32 / 45.0f32) as f64;
        assert!(
            (partial - expected_partial).abs() < 1e-6,
            "partial cover must match exact vanilla 6/45 ({expected_partial}), got {partial}"
        );

        // 4. Axis-aligned integer-coordinate ray (regression test for INF * 0.0 = NaN DDA hang)
        let aligned = seen_percent(|_, _, _| air, [0.0, 64.0, 0.0], [3.0, 64.0, 0.0], 0.3, 1.8);
        assert!((aligned - 1.0).abs() < 1e-6, "axis-aligned integer coords must return 1.0, got {aligned}");
    }
}
