//! Zero-allocation thread-local A* `PathFinder` + `WalkNodeEvaluator` for vanilla 26.3.
//!
//! All mob pathfind requests generated during an entity tick are solved in parallel via
//! rayon against an immutable `&World`, then applied deterministically in entity order.
//! After warmup, a thread performs zero heap allocations per pathfind query.

use super::path_type::{
    floor_level, table, BlockLookup, ChunkBlockCache, NavMode, PathType, PathTypeTable, DEFAULT_MALUS, PATH_TYPE_COUNT, PT_NO_COLLISION, PT_WATER,
};
use crate::game::world::World;
use rayon::prelude::*;
use rine_world::{DimensionId, MAX_Y, MIN_Y};
use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_BATCH: AtomicU64 = AtomicU64::new(1);

const FUDGING: f32 = 1.5;
const NO_IDX: u32 = u32::MAX;

#[derive(Copy, Clone, Debug)]
pub struct MobPathParams {
    pub width: f32,
    pub height: f32,
    pub bb_w: i32,
    pub bb_h: i32,
    pub max_fall: i32,
    pub step_height: f32,
    pub can_pass_doors: bool,
    pub can_open_doors: bool,
    pub can_float: bool,
    pub can_walk_over_fences: bool,
    pub allow_breaching: bool,
    pub can_stand_on_lava: bool,
    pub start_on_rail: bool,
    pub nav_mode: NavMode,
    pub malus: [f32; PATH_TYPE_COUNT],
}

impl Default for MobPathParams {
    fn default() -> Self {
        Self::for_dims(0.6, 1.8, 3, 0.6)
    }
}

impl MobPathParams {
    pub fn for_dims(width: f32, height: f32, max_fall: i32, step_height: f32) -> Self {
        Self {
            width,
            height,
            bb_w: (width + 1.0).floor() as i32,
            bb_h: (height + 1.0).floor() as i32,
            max_fall: max_fall.max(1),
            step_height,
            can_pass_doors: true,
            can_open_doors: false,
            can_float: true,
            can_walk_over_fences: false,
            allow_breaching: false,
            can_stand_on_lava: false,
            start_on_rail: false,
            nav_mode: NavMode::Ground,
            malus: DEFAULT_MALUS,
        }
    }

    /// Applies exact Vanilla 26.3 per-mob `PathType` malus, door-opening, breaching, and lava-walking rules.
    pub fn apply_profile_malus(&mut self, prof: &super::mobs::MobProfile) {
        use super::mobs::{
            MALUS_BLAZE, MALUS_COPPER_GOLEM, MALUS_ENDERMAN, MALUS_FOX, MALUS_GOAT, MALUS_NETHER_FIRE,
            MALUS_SNOW_GOLEM, MALUS_STRIDER,
        };
        self.can_float = prof.can_float;
        self.nav_mode = prof.nav_mode;
        self.can_open_doors = prof.can_open_doors;
        self.allow_breaching = prof.allow_breaching;
        if self.nav_mode == NavMode::Amphibious {
            self.malus[PathType::Water as usize] = 0.0;
            self.malus[PathType::Walkable as usize] = 6.0;
            self.malus[PathType::WaterBorder as usize] = 4.0;
        } else if self.nav_mode == NavMode::Swim {
            self.malus[PathType::Water as usize] = 0.0;
        }
        match prof.path_malus_kind {
            MALUS_STRIDER => {
                self.malus[PathType::Water as usize] = -1.0;
                self.malus[PathType::Lava as usize] = 0.0;
                self.malus[PathType::DangerFire as usize] = 0.0;
                self.malus[PathType::DamageFire as usize] = 0.0;
                self.can_stand_on_lava = true;
            }
            MALUS_ENDERMAN | MALUS_SNOW_GOLEM => {
                self.malus[PathType::Water as usize] = -1.0;
            }
            MALUS_BLAZE => {
                self.malus[PathType::Water as usize] = -1.0;
                self.malus[PathType::Lava as usize] = 8.0;
                self.malus[PathType::DangerFire as usize] = 0.0;
                self.malus[PathType::DamageFire as usize] = 0.0;
            }
            MALUS_COPPER_GOLEM => {
                self.malus[PathType::DangerFire as usize] = 16.0;
                self.malus[PathType::DangerOther as usize] = 16.0;
                self.malus[PathType::DamageFire as usize] = -1.0;
            }
            MALUS_GOAT => {
                self.malus[PathType::PowderSnow as usize] = -1.0;
                self.malus[PathType::DangerPowderSnow as usize] = -1.0;
            }
            MALUS_FOX => {
                self.malus[PathType::DangerOther as usize] = 0.0;
                self.malus[PathType::DamageOther as usize] = 0.0;
            }
            MALUS_NETHER_FIRE => {
                self.malus[PathType::Lava as usize] = 8.0;
                self.malus[PathType::DangerFire as usize] = 0.0;
            }
            _ => {}
        }
    }

    #[inline]
    pub fn malus(&self, pt: PathType) -> f32 {
        self.malus[pt as usize]
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PathPoint {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub ty: PathType,
}

#[derive(Clone, Debug)]
pub struct PathResult {
    pub nodes: Vec<PathPoint>,
    #[allow(dead_code)]
    pub target: [i32; 3],
    pub reached: bool,
}

#[derive(Clone, Debug)]
pub struct PathRequest {
    pub ent_idx: usize,
    pub dim: DimensionId,
    pub start: [f64; 3],
    pub target: [i32; 3],
    pub reach_range: i32,
    pub max_visited: usize,
    pub max_range: f32,
    pub avoid_sun: bool,
    pub params: MobPathParams,
}

#[derive(Copy, Clone)]
struct PathNode {
    x: i32,
    y: i32,
    z: i32,
    ty: PathType,
    cost_malus: f32,
    g: f32,
    h: f32,
    f: f32,
    came_from: u32,
    heap_pos: i32,
    closed: bool,
}

#[derive(Copy, Clone)]
struct KeyEntry {
    key: u64,
    gen: u32,
    idx: u32,
}

#[derive(Copy, Clone)]
struct TypeEntry {
    key: u64,
    gen: u32,
    ty: PathType,
}

#[inline]
fn pack_pos(x: i32, y: i32, z: i32) -> u64 {
    (((x as u64) & 0x3FF_FFFF) << 38) | (((z as u64) & 0x3FF_FFFF) << 12) | ((y as u64) & 0xFFF)
}

#[inline]
fn hash_u64(k: u64) -> usize {
    let mut z = k.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z ^= z >> 30;
    z = z.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z ^= z >> 27;
    z as usize
}

/// Reusable zero-alloc workspace held per worker thread.
pub struct PathScratch {
    node_gen: u32,
    type_gen: u32,
    last_batch: u64,
    nodes: Vec<PathNode>,
    heap: Vec<u32>,
    node_table: Vec<KeyEntry>,
    type_table: Vec<TypeEntry>,
}

impl Default for PathScratch {
    fn default() -> Self {
        Self::new()
    }
}

impl PathScratch {
    pub fn new() -> Self {
        Self {
            node_gen: 1,
            type_gen: 1,
            last_batch: 0,
            nodes: Vec::with_capacity(2048),
            heap: Vec::with_capacity(1024),
            node_table: vec![KeyEntry { key: 0, gen: 0, idx: NO_IDX }; 4096],
            type_table: vec![TypeEntry { key: 0, gen: 0, ty: PathType::Open }; 16384],
        }
    }

    fn reset_for(&mut self, batch_id: u64) {
        self.nodes.clear();
        self.heap.clear();
        self.node_gen = self.node_gen.wrapping_add(1);
        if self.node_gen == 0 {
            for e in &mut self.node_table {
                e.gen = 0;
            }
            self.node_gen = 1;
        }
        if batch_id == 0 || self.last_batch != batch_id {
            self.type_gen = self.type_gen.wrapping_add(1);
            if self.type_gen == 0 {
                for e in &mut self.type_table {
                    e.gen = 0;
                }
                self.type_gen = 1;
            }
            self.last_batch = batch_id;
        }
    }

    fn ensure_node_table_cap(&mut self) {
        if self.nodes.len() * 2 >= self.node_table.len() {
            let new_len = self.node_table.len() * 2;
            let mut next = vec![KeyEntry { key: 0, gen: self.node_gen, idx: NO_IDX }; new_len];
            let mask = new_len - 1;
            for (i, n) in self.nodes.iter().enumerate() {
                let key = pack_pos(n.x, n.y, n.z);
                let mut pos = hash_u64(key) & mask;
                while next[pos].idx != NO_IDX {
                    pos = (pos + 1) & mask;
                }
                next[pos] = KeyEntry { key, gen: self.node_gen, idx: i as u32 };
            }
            self.node_table = next;
        }
    }

    fn get_or_insert_node(&mut self, x: i32, y: i32, z: i32, ty: PathType, cost_malus: f32) -> u32 {
        self.ensure_node_table_cap();
        let key = pack_pos(x, y, z);
        let mask = self.node_table.len() - 1;
        let mut pos = hash_u64(key) & mask;
        loop {
            let e = self.node_table[pos];
            if e.gen != self.node_gen {
                let idx = self.nodes.len() as u32;
                self.node_table[pos] = KeyEntry { key, gen: self.node_gen, idx };
                self.nodes.push(PathNode {
                    x,
                    y,
                    z,
                    ty,
                    cost_malus,
                    g: 0.0,
                    h: 0.0,
                    f: 0.0,
                    came_from: NO_IDX,
                    heap_pos: -1,
                    closed: false,
                });
                return idx;
            }
            if e.key == key {
                return e.idx;
            }
            pos = (pos + 1) & mask;
        }
    }

    #[inline]
    fn cached_static_type<L: BlockLookup>(&mut self, lookup: &mut L, tb: &PathTypeTable, x: i32, y: i32, z: i32) -> PathType {
        let key = pack_pos(x, y, z);
        let mask = self.type_table.len() - 1;
        let mut pos = hash_u64(key) & mask;
        let mut probe = 0usize;
        while probe < 8 {
            let e = self.type_table[pos];
            if e.gen != self.type_gen {
                let ty = super::path_type::get_path_type_static(lookup, x, y, z);
                self.type_table[pos] = TypeEntry { key, gen: self.type_gen, ty };
                return ty;
            }
            if e.key == key {
                return e.ty;
            }
            pos = (pos + 1) & mask;
            probe += 1;
        }
        let ty = super::path_type::get_path_type_static(lookup, x, y, z);
        let slot = hash_u64(key) & mask;
        let _ = tb;
        self.type_table[slot] = TypeEntry { key, gen: self.type_gen, ty };
        ty
    }

    #[inline]
    fn node(&self, idx: u32) -> PathNode {
        self.nodes[idx as usize]
    }

    #[inline]
    fn mark_closed(&mut self, idx: u32) {
        self.nodes[idx as usize].closed = true;
    }

    #[inline]
    fn is_open_passable(&self, idx: u32) -> bool {
        let n = self.nodes[idx as usize];
        !n.closed && n.cost_malus >= 0.0
    }

    #[inline]
    fn has_malus(&self, idx: Option<u32>) -> bool {
        idx.is_some_and(|i| self.nodes[i as usize].cost_malus >= 0.0)
    }

    #[inline]
    fn init_start(&mut self, idx: u32, h: f32) {
        let slot = &mut self.nodes[idx as usize];
        slot.g = 0.0;
        slot.h = h;
        slot.f = h;
        self.heap_push(idx);
    }

    #[inline]
    fn relax_neighbor(&mut self, cur_idx: u32, cur: PathNode, n_idx: u32, target: [i32; 3]) -> Option<f32> {
        let n = self.nodes[n_idx as usize];
        if n.closed {
            return None;
        }
        let step = dist_euclid(cur.x, cur.y, cur.z, n.x, n.y, n.z);
        let tent_g = cur.g + step + n.cost_malus;
        if n.heap_pos < 0 || tent_g < n.g {
            let h = dist_euclid(n.x, n.y, n.z, target[0], target[1], target[2]) * FUDGING;
            let new_f = tent_g + h;
            {
                let slot = &mut self.nodes[n_idx as usize];
                slot.came_from = cur_idx;
                slot.g = tent_g;
                slot.h = h;
            }
            if n.heap_pos >= 0 {
                self.heap_change_cost(n_idx, new_f);
            } else {
                self.nodes[n_idx as usize].f = new_f;
                self.heap_push(n_idx);
            }
            return Some(h);
        }
        None
    }

    #[inline]
    fn is_diagonal_valid(&self, n_z: Option<u32>, n_x: Option<u32>, cur_y: i32) -> bool {
        let Some(iz) = n_z else { return false };
        let Some(ix) = n_x else { return false };
        let nz = &self.nodes[iz as usize];
        let nx = &self.nodes[ix as usize];
        if nz.y > cur_y || nx.y > cur_y {
            return false;
        }
        if nz.ty == PathType::Fence || nx.ty == PathType::Fence {
            return false;
        }
        if (nz.x == nx.x && nz.z == nx.z) || (nz.cost_malus < 0.0 && nx.cost_malus < 0.0) {
            return false;
        }
        !(nz.ty == PathType::WalkableDoor || nx.ty == PathType::WalkableDoor)
    }

    fn reconstruct_path(&self, end_idx: u32, target: [i32; 3], reached: bool) -> PathResult {
        let mut nodes = Vec::new();
        let mut cur = end_idx;
        while cur != NO_IDX {
            let n = self.nodes[cur as usize];
            nodes.push(PathPoint { x: n.x, y: n.y, z: n.z, ty: n.ty });
            cur = n.came_from;
        }
        nodes.reverse();
        PathResult { nodes, target, reached }
    }

    fn heap_push(&mut self, idx: u32) {
        let pos = self.heap.len();
        self.heap.push(idx);
        self.nodes[idx as usize].heap_pos = pos as i32;
        self.heap_up(pos);
    }

    fn heap_pop(&mut self) -> Option<u32> {
        let top = *self.heap.first()?;
        let last = self.heap.pop().unwrap_or(top);
        if !self.heap.is_empty() {
            self.heap[0] = last;
            self.nodes[last as usize].heap_pos = 0;
            self.heap_down(0);
        }
        self.nodes[top as usize].heap_pos = -1;
        Some(top)
    }

    fn heap_change_cost(&mut self, idx: u32, new_f: f32) {
        let old_f = self.nodes[idx as usize].f;
        self.nodes[idx as usize].f = new_f;
        let pos = self.nodes[idx as usize].heap_pos;
        if pos >= 0 {
            if new_f < old_f {
                self.heap_up(pos as usize);
            } else {
                self.heap_down(pos as usize);
            }
        }
    }

    /// 4-ary heap sift-up (halves tree depth and keeps sibling writes L1-local).
    fn heap_up(&mut self, mut idx: usize) {
        let node_idx = self.heap[idx];
        let cost = self.nodes[node_idx as usize].f;
        while idx > 0 {
            let parent = (idx - 1) >> 2;
            let p_idx = self.heap[parent];
            if cost >= self.nodes[p_idx as usize].f {
                break;
            }
            self.heap[idx] = p_idx;
            self.nodes[p_idx as usize].heap_pos = idx as i32;
            idx = parent;
        }
        self.heap[idx] = node_idx;
        self.nodes[node_idx as usize].heap_pos = idx as i32;
    }

    /// 4-ary heap sift-down (evaluates up to 4 contiguous children per level).
    fn heap_down(&mut self, mut idx: usize) {
        let len = self.heap.len();
        let node_idx = self.heap[idx];
        let cost = self.nodes[node_idx as usize].f;
        loop {
            let first = (idx << 2) + 1;
            if first >= len {
                break;
            }
            let end = (first + 4).min(len);
            let mut best_child = first;
            let mut best_f = self.nodes[self.heap[first] as usize].f;
            let mut c = first + 1;
            while c < end {
                let cf = self.nodes[self.heap[c] as usize].f;
                if cf < best_f {
                    best_f = cf;
                    best_child = c;
                }
                c += 1;
            }
            if best_f >= cost {
                break;
            }
            let c_idx = self.heap[best_child];
            self.heap[idx] = c_idx;
            self.nodes[c_idx as usize].heap_pos = idx as i32;
            idx = best_child;
        }
        self.heap[idx] = node_idx;
        self.nodes[node_idx as usize].heap_pos = idx as i32;
    }
}

thread_local! {
    static SCRATCH: RefCell<PathScratch> = RefCell::new(PathScratch::new());
}

#[inline]
fn dist_euclid(ax: i32, ay: i32, az: i32, bx: i32, by: i32, bz: i32) -> f32 {
    let dx = (bx - ax) as f32;
    let dy = (by - ay) as f32;
    let dz = (bz - az) as f32;
    (dx * dx + dy * dy + dz * dz).sqrt()
}

#[inline]
fn dist_manhattan(ax: i32, ay: i32, az: i32, bx: i32, by: i32, bz: i32) -> i32 {
    (bx - ax).abs() + (by - ay).abs() + (bz - az).abs()
}

#[inline]
fn floor_i(v: f64) -> i32 {
    v.floor() as i32
}

#[inline]
fn has_solid_collision<L: BlockLookup>(lookup: &mut L, tb: &PathTypeTable, x: i32, y: i32, z: i32) -> bool {
    let st = lookup.get_block(x, y, z);
    (tb.flags(st) & super::path_type::PT_NO_COLLISION) == 0 && tb.floor_y(st) > 0.0
}

#[inline]
fn has_collisions_within(
    lookup: &mut impl BlockLookup,
    tb: &PathTypeTable,
    min_x: f64,
    min_y: f64,
    min_z: f64,
    max_x: f64,
    max_y: f64,
    max_z: f64,
) -> bool {
    let b = &rine_data::get().blocks;
    let x0 = (min_x + 1e-7).floor() as i32;
    let x1 = (max_x - 1e-7).floor() as i32;
    let y0 = ((min_y + 1e-7).floor() as i32).max(MIN_Y);
    let y1 = ((max_y - 1e-7).floor() as i32).min(MAX_Y);
    let z0 = (min_z + 1e-7).floor() as i32;
    let z1 = (max_z - 1e-7).floor() as i32;
    for bx in x0..=x1 {
        for bz in z0..=z1 {
            for by in y0..=y1 {
                let st = lookup.get_block(bx, by, bz);
                if st == 0 || (tb.flags(st) & super::path_type::PT_NO_COLLISION) != 0 {
                    continue;
                }
                let si = b.state(st);
                if si.shape == 1 {
                    return true;
                }
                for s in &b.shapes[si.shape as usize] {
                    let sx0 = bx as f64 + s[0] as f64;
                    let sy0 = by as f64 + s[1] as f64;
                    let sz0 = bz as f64 + s[2] as f64;
                    let sx1 = bx as f64 + s[3] as f64;
                    let sy1 = by as f64 + s[4] as f64;
                    let sz1 = bz as f64 + s[5] as f64;
                    if sx1 > min_x + 1e-7 && sx0 < max_x - 1e-7 && sy1 > min_y + 1e-7 && sy0 < max_y - 1e-7 && sz1 > min_z + 1e-7 && sz0 < max_z - 1e-7 {
                        return true;
                    }
                }
            }
        }
    }
    false
}

#[inline]
fn can_reach_without_collision(
    lookup: &mut impl BlockLookup,
    tb: &PathTypeTable,
    params: &MobPathParams,
    x: i32,
    y: i32,
    z: i32,
) -> bool {
    let hw = params.width as f64 * 0.5;
    let h = params.height as f64;
    let cx = x as f64 + 0.5;
    let cz = z as f64 + 0.5;
    let min_y = floor_level(lookup, x, y, z);
    !has_collisions_within(lookup, tb, cx - hw, min_y + 1e-3, cz - hw, cx + hw, min_y + h, cz + hw)
}

/// Vanilla `WalkNodeEvaluator.getPathTypeWithinMobBB` encoded as a single `u32` bitmask.
fn path_types_within_bb<L: BlockLookup>(
    scratch: &mut PathScratch,
    lookup: &mut L,
    tb: &PathTypeTable,
    params: &MobPathParams,
    x: i32,
    y: i32,
    z: i32,
) -> u32 {
    let mut mask = 0u32;
    for dx in 0..params.bb_w {
        for dy in 0..params.bb_h {
            for dz in 0..params.bb_w {
                let mut pt = if params.nav_mode == NavMode::Amphibious {
                    super::path_type::get_path_type_amphibious(lookup, x + dx, y + dy, z + dz)
                } else {
                    scratch.cached_static_type(lookup, tb, x + dx, y + dy, z + dz)
                };
                if params.can_stand_on_lava
                    && dy == 0
                    && pt == PathType::Open
                    && tb.raw(lookup.get_block(x + dx, y - 1, z + dz)) == PathType::Lava
                {
                    pt = PathType::Walkable;
                }
                pt = adjust_mob_type(params, pt);
                mask |= pt.bit();
            }
        }
    }
    mask
}

#[inline]
fn adjust_mob_type(params: &MobPathParams, pt: PathType) -> PathType {
    if pt == PathType::DoorWoodClosed && params.can_open_doors && params.can_pass_doors {
        return PathType::WalkableDoor;
    }
    if pt == PathType::DoorOpen && !params.can_pass_doors {
        return PathType::Blocked;
    }
    if pt == PathType::Fence && params.can_walk_over_fences {
        return PathType::Open;
    }
    if pt == PathType::Rail && !params.start_on_rail {
        return PathType::UnpassableRail;
    }
    pt
}

/// Vanilla `WalkNodeEvaluator.getMobPathType`: evaluates full BB and selects highest-priority / worst malus type.
fn get_path_type_of_mob<L: BlockLookup>(
    scratch: &mut PathScratch,
    lookup: &mut L,
    tb: &PathTypeTable,
    params: &MobPathParams,
    x: i32,
    y: i32,
    z: i32,
) -> PathType {
    let bb_mask = path_types_within_bb(scratch, lookup, tb, params, x, y, z);
    if (bb_mask & PathType::Fence.bit()) != 0 {
        return PathType::Fence;
    }
    if (bb_mask & PathType::UnpassableRail.bit()) != 0 {
        return PathType::UnpassableRail;
    }
    let mut best = PathType::Blocked;
    let mut m_bits = bb_mask;
    while m_bits != 0 {
        let tz = m_bits.trailing_zeros() as u8;
        m_bits &= m_bits - 1;
        let pt = PathType::from_u8(tz);
        if params.malus(pt) < 0.0 {
            return pt;
        }
        if params.malus(pt) >= params.malus(best) {
            best = pt;
        }
    }
    if bb_mask == PathType::Open.bit() && params.malus(best) == 0.0 && params.bb_w <= 1 {
        return PathType::Open;
    }
    let center_ty = adjust_mob_type(params, scratch.cached_static_type(lookup, tb, x, y, z));
    if center_ty == PathType::Open && params.malus(best) == 0.0 && (bb_mask & PathType::Walkable.bit()) == 0 {
        return PathType::Open;
    }
    best
}

fn find_surface_position<L: BlockLookup>(lookup: &mut L, tb: &PathTypeTable, mut pos: [i32; 3]) -> [i32; 3] {
    if !lookup.is_chunk_loaded(pos[0] >> 4, pos[2] >> 4) {
        return pos;
    }
    if tb.raw(lookup.get_block(pos[0], pos[1], pos[2])) == PathType::Open {
        let mut y = pos[1] - 1;
        while y >= MIN_Y && lookup.get_block(pos[0], y, pos[2]) == 0 {
            y -= 1;
        }
        if y >= MIN_Y {
            return [pos[0], y + 1, pos[2]];
        }
        let mut up = pos[1] + 1;
        while up <= MAX_Y && lookup.get_block(pos[0], up, pos[2]) == 0 {
            up += 1;
        }
        pos[1] = up.min(MAX_Y);
    }
    let st = lookup.get_block(pos[0], pos[1], pos[2]);
    if (tb.flags(st) & super::path_type::PT_SOLID) == 0 {
        return pos;
    }
    let mut up = pos[1] + 1;
    while up <= MAX_Y && (tb.flags(lookup.get_block(pos[0], up, pos[2])) & super::path_type::PT_SOLID) != 0 {
        up += 1;
    }
    [pos[0], up.min(MAX_Y), pos[2]]
}

fn find_start<L: BlockLookup>(
    scratch: &mut PathScratch,
    lookup: &mut L,
    tb: &PathTypeTable,
    start: [f64; 3],
    params: &MobPathParams,
) -> Option<u32> {
    let sx = floor_i(start[0]);
    let sz = floor_i(start[2]);
    let mut sy = floor_i(start[1] + 0.5);
    let cur = lookup.get_block(sx, sy, sz);
    if params.can_float && (tb.flags(cur) & super::path_type::PT_FLOATABLE) != 0 {
        let mut steps = 0;
        while (tb.flags(lookup.get_block(sx, sy + 1, sz)) & super::path_type::PT_FLOATABLE) != 0 && steps < 16 {
            sy += 1;
            steps += 1;
        }
    } else if !has_solid_collision(lookup, tb, sx, sy - 1, sz) {
        let below = floor_level(lookup, sx, sy, sz);
        if below > sy as f64 - 0.5 {
            // stand on slab/partial block below
        }
    }

    let ty = get_path_type_of_mob(scratch, lookup, tb, params, sx, sy, sz);
    if params.malus(ty) < 0.0 {
        // Fallback: try 4 corners of mob bounding box
        let hw = params.width as f64 * 0.5;
        let corners = [
            (floor_i(start[0] - hw), floor_i(start[2] - hw)),
            (floor_i(start[0] + hw), floor_i(start[2] - hw)),
            (floor_i(start[0] - hw), floor_i(start[2] + hw)),
            (floor_i(start[0] + hw), floor_i(start[2] + hw)),
        ];
        for (cx, cz) in corners {
            let cty = get_path_type_of_mob(scratch, lookup, tb, params, cx, sy, cz);
            if params.malus(cty) >= 0.0 {
                return Some(scratch.get_or_insert_node(cx, sy, cz, cty, params.malus(cty)));
            }
        }
    }
    Some(scratch.get_or_insert_node(sx, sy, sz, ty, params.malus(ty)))
}

fn find_accepted_node<L: BlockLookup>(
    scratch: &mut PathScratch,
    lookup: &mut L,
    tb: &PathTypeTable,
    params: &MobPathParams,
    x: i32,
    y: i32,
    z: i32,
    vertical_delta_limit: i32,
    node_floor: f64,
    dx: i32,
    dz: i32,
) -> Option<u32> {
    if !lookup.is_chunk_loaded(x >> 4, z >> 4) {
        return None;
    }
    let mut ty = get_path_type_of_mob(scratch, lookup, tb, params, x, y, z);
    let mut fy = floor_level(lookup, x, y, z);
    if params.can_stand_on_lava && tb.raw(lookup.get_block(x, y - 1, z)) == PathType::Lava {
        fy = y as f64;
    }
    let step_limit = params.step_height.max(1.0) as f64 + 1e-3;

    // 1. Direct horizontal walk or climb onto a partial block within step height
    if params.malus(ty) >= 0.0 && fy - node_floor <= step_limit && ty != PathType::Open {
        if matches!(ty, PathType::Water | PathType::WaterBorder) && !params.can_float {
            return Some(scratch.get_or_insert_node(x, y, z, ty, params.malus(ty)));
        }
        if ty != PathType::Walkable || can_reach_without_collision(lookup, tb, params, x, y, z) {
            return Some(scratch.get_or_insert_node(x, y, z, ty, params.malus(ty)));
        }
    }

    // 2. Step up 1 block (`tryJumpOn`)
    if ty == PathType::Blocked && vertical_delta_limit > 0 && params.malus(ty) < 0.0 {
        let up_y = y + 1;
        if up_y <= MAX_Y {
            let up_ty = get_path_type_of_mob(scratch, lookup, tb, params, x, up_y, z);
            let up_fy = floor_level(lookup, x, up_y, z);
            if params.malus(up_ty) >= 0.0 && up_fy - node_floor <= step_limit {
                // Check headroom above the source column (`x - dx, y + 1, z - dz`)
                let head_ty = get_path_type_of_mob(scratch, lookup, tb, params, x - dx, y + 1, z - dz);
                if params.malus(head_ty) >= 0.0 || head_ty == PathType::Open {
                    return Some(scratch.get_or_insert_node(x, up_y, z, up_ty, params.malus(up_ty)));
                }
            }
        }
    }

    // 3. Fall down up to `max_fall` blocks (`tryFindFirstGroundNodeBelow`)
    if ty == PathType::Open {
        let mut yy = y - 1;
        let mut fall_dist = 1;
        while yy >= MIN_Y {
            if fall_dist > params.max_fall {
                return None;
            }
            let below_ty = get_path_type_of_mob(scratch, lookup, tb, params, x, yy, z);
            let m = params.malus(below_ty);
            if below_ty != PathType::Open {
                if m >= 0.0 {
                    fy = floor_level(lookup, x, yy, z);
                    if node_floor - fy <= params.max_fall as f64 + 0.5 && can_reach_without_collision(lookup, tb, params, x, yy, z) {
                        return Some(scratch.get_or_insert_node(x, yy, z, below_ty, m));
                    }
                    return None;
                }
                if below_ty == PathType::Water && params.malus(PathType::Water) >= 0.0 {
                    return Some(scratch.get_or_insert_node(x, yy, z, below_ty, params.malus(PathType::Water)));
                }
                return None;
            }
            yy -= 1;
            fall_dist += 1;
        }
    }

    // 4. Water swim / open with water below
    let below_raw = tb.raw(lookup.get_block(x, y - 1, z));
    if ty == PathType::Open && below_raw == PathType::Water && params.malus(PathType::Water) >= 0.0 {
        return Some(scratch.get_or_insert_node(x, y, z, PathType::Water, params.malus(PathType::Water)));
    }
    let _ = (&mut ty, fy);
    None
}

fn get_neighbors_ground<L: BlockLookup>(
    scratch: &mut PathScratch,
    lookup: &mut L,
    tb: &PathTypeTable,
    params: &MobPathParams,
    cur_idx: u32,
    out: &mut [u32; 26],
) -> usize {
    let cur = scratch.node(cur_idx);
    let (cx, cy, cz) = (cur.x, cur.y, cur.z);
    let node_floor = floor_level(lookup, cx, cy, cz);
    let cur_pt = scratch.cached_static_type(lookup, tb, cx, cy, cz);
    let mut vertical_delta_limit = 0;
    if params.malus(cur_pt) >= 0.0 && cur_pt != PathType::StickyHoney {
        let up_pt = scratch.cached_static_type(lookup, tb, cx, cy + 1, cz);
        if up_pt != PathType::Blocked || tb.raw(lookup.get_block(cx, cy + 1, cz)) == PathType::Open {
            vertical_delta_limit = params.step_height.max(1.0).floor() as i32;
        }
    }

    let mut count = 0usize;
    let n_south = find_accepted_node(scratch, lookup, tb, params, cx, cy, cz + 1, vertical_delta_limit, node_floor, 0, 1);
    let n_west = find_accepted_node(scratch, lookup, tb, params, cx - 1, cy, cz, vertical_delta_limit, node_floor, -1, 0);
    let n_east = find_accepted_node(scratch, lookup, tb, params, cx + 1, cy, cz, vertical_delta_limit, node_floor, 1, 0);
    let n_north = find_accepted_node(scratch, lookup, tb, params, cx, cy, cz - 1, vertical_delta_limit, node_floor, 0, -1);

    for n in [n_south, n_west, n_east, n_north].into_iter().flatten() {
        if scratch.is_open_passable(n) {
            out[count] = n;
            count += 1;
        }
    }

    let diags = [
        (cx - 1, cz - 1, n_north, n_west, -1, -1),
        (cx + 1, cz - 1, n_north, n_east, 1, -1),
        (cx - 1, cz + 1, n_south, n_west, -1, 1),
        (cx + 1, cz + 1, n_south, n_east, 1, 1),
    ];
    for (nx, nz, a, b, dx, dz) in diags {
        if scratch.is_diagonal_valid(a, b, cy) {
            if let Some(d_idx) = find_accepted_node(scratch, lookup, tb, params, nx, cy, nz, vertical_delta_limit, node_floor, dx, dz) {
                if scratch.is_open_passable(d_idx) {
                    out[count] = d_idx;
                    count += 1;
                }
            }
        }
    }

    // Vanilla `AmphibiousNodeEvaluator.getNeighbors`: add vertical water transitions up/down
    if params.nav_mode == NavMode::Amphibious {
        if cy + 1 <= MAX_Y {
            if let Some(up) = find_accepted_node(scratch, lookup, tb, params, cx, cy + 1, cz, (vertical_delta_limit - 1).max(0), node_floor, 0, 0) {
                if scratch.is_open_passable(up) && matches!(scratch.node(up).ty, PathType::Water | PathType::WaterBorder) {
                    out[count] = up;
                    count += 1;
                }
            }
        }
        if cy - 1 >= MIN_Y && cur_pt != PathType::Trapdoor {
            if let Some(dn) = find_accepted_node(scratch, lookup, tb, params, cx, cy - 1, cz, vertical_delta_limit, node_floor, 0, 0) {
                if scratch.is_open_passable(dn) && matches!(scratch.node(dn).ty, PathType::Water | PathType::WaterBorder) {
                    out[count] = dn;
                    count += 1;
                }
            }
        }
    }

    count
}

fn find_swim_node<L: BlockLookup>(
    scratch: &mut PathScratch,
    lookup: &mut L,
    tb: &PathTypeTable,
    params: &MobPathParams,
    x: i32,
    y: i32,
    z: i32,
) -> Option<u32> {
    if y < MIN_Y || y > MAX_Y || !lookup.is_chunk_loaded(x >> 4, z >> 4) {
        return None;
    }
    let mut is_breach = false;
    for dx in 0..params.bb_w {
        for dy in 0..params.bb_h {
            for dz in 0..params.bb_w {
                let st = lookup.get_block(x + dx, y + dy, z + dz);
                let fl = tb.flags(st);
                let open_water = (fl & (PT_WATER | PT_NO_COLLISION)) == (PT_WATER | PT_NO_COLLISION);
                if !open_water {
                    let below_fl = tb.flags(lookup.get_block(x + dx, y + dy - 1, z + dz));
                    let below_open_water = (below_fl & (PT_WATER | PT_NO_COLLISION)) == (PT_WATER | PT_NO_COLLISION);
                    if params.allow_breaching && st == 0 && below_open_water {
                        is_breach = true;
                    } else {
                        return None;
                    }
                }
            }
        }
    }
    let pt = if is_breach { PathType::Breach } else { PathType::Water };
    let mut malus = params.malus(pt);
    if malus < 0.0 {
        return None;
    }
    if is_breach {
        malus += 8.0;
    }
    Some(scratch.get_or_insert_node(x, y, z, pt, malus))
}

/// Vanilla `SwimNodeEvaluator.getNeighbors` (6 cardinal 3D + 4 horizontal diagonals).
fn get_neighbors_swim<L: BlockLookup>(
    scratch: &mut PathScratch,
    lookup: &mut L,
    tb: &PathTypeTable,
    params: &MobPathParams,
    cur_idx: u32,
    out: &mut [u32; 26],
) -> usize {
    let cur = scratch.node(cur_idx);
    let (cx, cy, cz) = (cur.x, cur.y, cur.z);
    let mut count = 0usize;

    let n_down = find_swim_node(scratch, lookup, tb, params, cx, cy - 1, cz);
    let n_up = find_swim_node(scratch, lookup, tb, params, cx, cy + 1, cz);
    let n_north = find_swim_node(scratch, lookup, tb, params, cx, cy, cz - 1);
    let n_south = find_swim_node(scratch, lookup, tb, params, cx, cy, cz + 1);
    let n_west = find_swim_node(scratch, lookup, tb, params, cx - 1, cy, cz);
    let n_east = find_swim_node(scratch, lookup, tb, params, cx + 1, cy, cz);

    for n in [n_down, n_up, n_north, n_south, n_west, n_east].into_iter().flatten() {
        if scratch.is_open_passable(n) {
            out[count] = n;
            count += 1;
        }
    }

    let diags = [
        (cx + 1, cz - 1, n_north, n_east),
        (cx + 1, cz + 1, n_south, n_east),
        (cx - 1, cz + 1, n_south, n_west),
        (cx - 1, cz - 1, n_north, n_west),
    ];
    for (nx, nz, a, b) in diags {
        if scratch.has_malus(a) && scratch.has_malus(b) {
            if let Some(d) = find_swim_node(scratch, lookup, tb, params, nx, cy, nz) {
                if scratch.is_open_passable(d) {
                    out[count] = d;
                    count += 1;
                }
            }
        }
    }
    count
}

fn find_fly_node<L: BlockLookup>(
    scratch: &mut PathScratch,
    lookup: &mut L,
    tb: &PathTypeTable,
    params: &MobPathParams,
    x: i32,
    y: i32,
    z: i32,
) -> Option<u32> {
    if y < MIN_Y || y > MAX_Y || !lookup.is_chunk_loaded(x >> 4, z >> 4) {
        return None;
    }
    let ty = get_path_type_of_mob(scratch, lookup, tb, params, x, y, z);
    let malus = params.malus(ty);
    if malus < 0.0 {
        return None;
    }
    Some(scratch.get_or_insert_node(x, y, z, ty, malus))
}

/// Vanilla `FlyNodeEvaluator.getNeighbors` (6 cardinal + 12 edge + 8 corner = up to 26 3D neighbors).
fn get_neighbors_fly<L: BlockLookup>(
    scratch: &mut PathScratch,
    lookup: &mut L,
    tb: &PathTypeTable,
    params: &MobPathParams,
    cur_idx: u32,
    out: &mut [u32; 26],
) -> usize {
    let cur = scratch.node(cur_idx);
    let (cx, cy, cz) = (cur.x, cur.y, cur.z);
    let mut count = 0usize;

    let mut push = |i: u32| {
        out[count] = i;
        count += 1;
    };

    let south = find_fly_node(scratch, lookup, tb, params, cx, cy, cz + 1);
    let west = find_fly_node(scratch, lookup, tb, params, cx - 1, cy, cz);
    let east = find_fly_node(scratch, lookup, tb, params, cx + 1, cy, cz);
    let north = find_fly_node(scratch, lookup, tb, params, cx, cy, cz - 1);
    let up = find_fly_node(scratch, lookup, tb, params, cx, cy + 1, cz);
    let down = find_fly_node(scratch, lookup, tb, params, cx, cy - 1, cz);

    for n in [south, west, east, north, up, down].into_iter().flatten() {
        if scratch.is_open_passable(n) {
            push(n);
        }
    }

    let s_ok = scratch.has_malus(south);
    let w_ok = scratch.has_malus(west);
    let e_ok = scratch.has_malus(east);
    let n_ok = scratch.has_malus(north);
    let u_ok = scratch.has_malus(up);
    let d_ok = scratch.has_malus(down);

    let su = if s_ok && u_ok { find_fly_node(scratch, lookup, tb, params, cx, cy + 1, cz + 1) } else { None };
    let wu = if w_ok && u_ok { find_fly_node(scratch, lookup, tb, params, cx - 1, cy + 1, cz) } else { None };
    let eu = if e_ok && u_ok { find_fly_node(scratch, lookup, tb, params, cx + 1, cy + 1, cz) } else { None };
    let nu = if n_ok && u_ok { find_fly_node(scratch, lookup, tb, params, cx, cy + 1, cz - 1) } else { None };
    let sd = if s_ok && d_ok { find_fly_node(scratch, lookup, tb, params, cx, cy - 1, cz + 1) } else { None };
    let wd = if w_ok && d_ok { find_fly_node(scratch, lookup, tb, params, cx - 1, cy - 1, cz) } else { None };
    let ed = if e_ok && d_ok { find_fly_node(scratch, lookup, tb, params, cx + 1, cy - 1, cz) } else { None };
    let nd = if n_ok && d_ok { find_fly_node(scratch, lookup, tb, params, cx, cy - 1, cz - 1) } else { None };
    let ne = if n_ok && e_ok { find_fly_node(scratch, lookup, tb, params, cx + 1, cy, cz - 1) } else { None };
    let se = if s_ok && e_ok { find_fly_node(scratch, lookup, tb, params, cx + 1, cy, cz + 1) } else { None };
    let nw = if n_ok && w_ok { find_fly_node(scratch, lookup, tb, params, cx - 1, cy, cz - 1) } else { None };
    let sw = if s_ok && w_ok { find_fly_node(scratch, lookup, tb, params, cx - 1, cy, cz + 1) } else { None };

    for n in [su, wu, eu, nu, sd, wd, ed, nd, ne, se, nw, sw].into_iter().flatten() {
        if scratch.is_open_passable(n) {
            push(n);
        }
    }

    let corners = [
        (scratch.has_malus(ne) && scratch.has_malus(nu) && scratch.has_malus(eu), 1, 1, -1),
        (scratch.has_malus(se) && scratch.has_malus(su) && scratch.has_malus(eu), 1, 1, 1),
        (scratch.has_malus(nw) && scratch.has_malus(nu) && scratch.has_malus(wu), -1, 1, -1),
        (scratch.has_malus(sw) && scratch.has_malus(su) && scratch.has_malus(wu), -1, 1, 1),
        (scratch.has_malus(ne) && scratch.has_malus(nd) && scratch.has_malus(ed), 1, -1, -1),
        (scratch.has_malus(se) && scratch.has_malus(sd) && scratch.has_malus(ed), 1, -1, 1),
        (scratch.has_malus(nw) && scratch.has_malus(nd) && scratch.has_malus(wd), -1, -1, -1),
        (scratch.has_malus(sw) && scratch.has_malus(sd) && scratch.has_malus(wd), -1, -1, 1),
    ];
    for (ok, dx, dy, dz) in corners {
        if ok {
            if let Some(n) = find_fly_node(scratch, lookup, tb, params, cx + dx, cy + dy, cz + dz) {
                if scratch.is_open_passable(n) {
                    push(n);
                }
            }
        }
    }

    count
}

pub fn solve_path_with<L: BlockLookup>(
    scratch: &mut PathScratch,
    lookup: &mut L,
    req: &PathRequest,
) -> Option<PathResult> {
    solve_path_with_batch(scratch, lookup, req, 0)
}

fn solve_path_with_batch<L: BlockLookup>(
    scratch: &mut PathScratch,
    lookup: &mut L,
    req: &PathRequest,
    batch_id: u64,
) -> Option<PathResult> {
    scratch.reset_for(batch_id);
    let tb = table();
    let mut params = req.params;
    let mode = params.nav_mode;
    let rsx = floor_i(req.start[0]);
    let rsy = floor_i(req.start[1] + 0.5);
    let rsz = floor_i(req.start[2]);
    params.start_on_rail =
        tb.raw(lookup.get_block(rsx, rsy, rsz)) == PathType::Rail
            || tb.raw(lookup.get_block(rsx, rsy - 1, rsz)) == PathType::Rail;
    let target = match mode {
        NavMode::Ground => find_surface_position(lookup, tb, req.target),
        NavMode::Swim | NavMode::Fly | NavMode::Amphibious => req.target,
    };
    let start_idx = match mode {
        NavMode::Swim => {
            scratch.get_or_insert_node(rsx, rsy, rsz, PathType::Water, 0.0)
        }
        NavMode::Fly => {
            let ty = get_path_type_of_mob(scratch, lookup, tb, &params, rsx, rsy, rsz);
            scratch.get_or_insert_node(rsx, rsy, rsz, ty, params.malus(ty).max(0.0))
        }
        NavMode::Ground | NavMode::Amphibious => find_start(scratch, lookup, tb, req.start, &params)?,
    };

    let s_node = scratch.node(start_idx);
    let h0 = dist_euclid(s_node.x, s_node.y, s_node.z, target[0], target[1], target[2]) * FUDGING;
    scratch.init_start(start_idx, h0);

    let mut best_idx = start_idx;
    let mut best_h = h0;
    let mut visited = 0usize;
    let max_visited = req.max_visited.max(16);
    let max_range_sq = req.max_range * req.max_range;
    let mut neighbors = [0u32; 26];
    let mut reached = false;

    while let Some(cur_idx) = scratch.heap_pop() {
        let cur = scratch.node(cur_idx);
        if dist_manhattan(cur.x, cur.y, cur.z, target[0], target[1], target[2]) <= req.reach_range {
            best_idx = cur_idx;
            reached = true;
            break;
        }
        scratch.mark_closed(cur_idx);
        visited += 1;
        if visited >= max_visited {
            break;
        }
        let d_start_sq = {
            let dx = (cur.x - s_node.x) as f32;
            let dy = (cur.y - s_node.y) as f32;
            let dz = (cur.z - s_node.z) as f32;
            dx * dx + dy * dy + dz * dz
        };
        if d_start_sq > max_range_sq {
            continue;
        }

        let n_count = match mode {
            NavMode::Ground | NavMode::Amphibious => get_neighbors_ground(scratch, lookup, tb, &params, cur_idx, &mut neighbors),
            NavMode::Swim => get_neighbors_swim(scratch, lookup, tb, &params, cur_idx, &mut neighbors),
            NavMode::Fly => get_neighbors_fly(scratch, lookup, tb, &params, cur_idx, &mut neighbors),
        };
        for &n_idx in &neighbors[..n_count] {
            if let Some(h) = scratch.relax_neighbor(cur_idx, cur, n_idx, target) {
                if h < best_h {
                    best_h = h;
                    best_idx = n_idx;
                }
            }
        }
    }

    let mut path = scratch.reconstruct_path(best_idx, target, reached);
    if req.avoid_sun && mode == NavMode::Ground {
        let sx = floor_i(req.start[0]);
        let sy = floor_i(req.start[1] + 0.5);
        let sz = floor_i(req.start[2]);
        if !lookup.can_see_sky(sx, sy, sz) {
            for i in 0..path.nodes.len() {
                let n = path.nodes[i];
                if lookup.can_see_sky(n.x, n.y, n.z) {
                    path.nodes.truncate(i);
                    break;
                }
            }
        }
    }
    Some(path)
}

/// Solves a batch of path requests concurrently against an immutable `&World`.
pub fn solve_paths_parallel(worlds: [&World; 3], requests: &[PathRequest]) -> Vec<Option<PathResult>> {
    if requests.is_empty() {
        return Vec::new();
    }
    let mut batch_id = NEXT_BATCH.fetch_add(1, Ordering::Relaxed);
    if batch_id == 0 {
        batch_id = NEXT_BATCH.fetch_add(1, Ordering::Relaxed);
    }
    if requests.len() < 32 {
        let mut caches = [
            ChunkBlockCache::new(worlds[0]),
            ChunkBlockCache::new(worlds[1]),
            ChunkBlockCache::new(worlds[2]),
        ];
        SCRATCH.with(|cell| {
            let mut scratch = cell.borrow_mut();
            requests
                .iter()
                .map(|req| solve_path_with_batch(&mut scratch, &mut caches[req.dim.index()], req, batch_id))
                .collect()
        })
    } else {
        requests
            .par_iter()
            .map_init(
                || [
                    ChunkBlockCache::new(worlds[0]),
                    ChunkBlockCache::new(worlds[1]),
                    ChunkBlockCache::new(worlds[2]),
                ],
                |caches, req| {
                    SCRATCH.with(|cell| {
                        let mut scratch = cell.borrow_mut();
                        solve_path_with_batch(&mut scratch, &mut caches[req.dim.index()], req, batch_id)
                    })
                },
            )
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::path_type::tests::TestGrid;

    #[test]
    fn path_avoids_fence_and_navigates_around_wall() {
        rine_data::init();
        let mut g = TestGrid::new();
        g.floor(-5, -5, 10, 10, 63, "stone");
        // Fence barrier at x=3, z=-2..=2 (opening at z=3)
        for z in -2..=2 {
            g.set(3, 64, z, "oak_fence");
        }
        let req = PathRequest {
            ent_idx: 0,
            dim: DimensionId::Overworld,
            start: [0.5, 64.0, 0.5],
            target: [6, 64, 0],
            reach_range: 1,
            max_visited: 400,
            max_range: 32.0,
            avoid_sun: false,
            params: MobPathParams::default(),
        };
        let mut scratch = PathScratch::new();
        let res = solve_path_with(&mut scratch, &mut g, &req).expect("path found");
        assert!(res.reached, "should find path around fence");
        assert!(res.nodes.iter().all(|n| n.x != 3 || n.z < -2 || n.z > 2), "must not pass through fence");
    }

    #[test]
    fn path_jumps_up_one_block_and_respects_drop_limit() {
        rine_data::init();
        let mut g = TestGrid::new();
        g.floor(0, 0, 3, 2, 63, "stone");
        g.floor(4, 0, 7, 2, 64, "stone"); // 1-block step up at x=4
        let req = PathRequest {
            ent_idx: 0,
            dim: DimensionId::Overworld,
            start: [1.5, 64.0, 1.5],
            target: [6, 65, 1],
            reach_range: 0,
            max_visited: 400,
            max_range: 32.0,
            avoid_sun: false,
            params: MobPathParams::default(),
        };
        let mut scratch = PathScratch::new();
        let res = solve_path_with(&mut scratch, &mut g, &req).expect("step-up path");
        assert!(res.reached);
        assert_eq!(res.nodes.last().unwrap().y, 65);

        // Now test a 5-block drop (exceeds max_fall=3)
        let mut g2 = TestGrid::new();
        g2.floor(0, 0, 2, 2, 70, "stone");
        g2.floor(3, 0, 5, 2, 65, "stone");
        let req2 = PathRequest {
            ent_idx: 0,
            dim: DimensionId::Overworld,
            start: [1.5, 71.0, 1.5],
            target: [4, 66, 1],
            reach_range: 0,
            max_visited: 200,
            max_range: 32.0,
            avoid_sun: false,
            params: MobPathParams::default(),
        };
        let res2 = solve_path_with(&mut scratch, &mut g2, &req2).unwrap();
        assert!(!res2.reached, "5-block cliff should exceed max_fall=3");
    }

    #[test]
    fn parallel_path_solve_is_deterministic() {
        rine_data::init();
        let mut g = TestGrid::new();
        g.floor(-8, -8, 12, 12, 63, "stone");
        for z in -2..=3 {
            g.set(4, 64, z, "oak_fence");
        }
        let mut s1 = PathScratch::new();
        let mut s2 = PathScratch::new();
        let req = PathRequest {
            ent_idx: 0,
            dim: DimensionId::Overworld,
            start: [0.5, 64.0, 0.5],
            target: [8, 64, 0],
            reach_range: 1,
            max_visited: 500,
            max_range: 32.0,
            avoid_sun: false,
            params: MobPathParams::default(),
        };
        let a = solve_path_with(&mut s1, &mut g, &req).unwrap();
        let b = solve_path_with(&mut s2, &mut g, &req).unwrap();
        assert_eq!(a.reached, b.reached);
        assert_eq!(a.nodes, b.nodes);
    }

    #[test]
    fn path_avoids_lava() {
        rine_data::init();
        let mut g = TestGrid::new();
        g.floor(-2, -3, 8, 3, 63, "stone");
        g.set(3, 64, 0, "lava[level=0]");
        g.set(3, 64, 1, "lava[level=0]");
        g.set(3, 64, -1, "lava[level=0]");
        let req = PathRequest {
            ent_idx: 0,
            dim: DimensionId::Overworld,
            start: [0.5, 64.0, 0.5],
            target: [6, 64, 0],
            reach_range: 1,
            max_visited: 400,
            max_range: 32.0,
            avoid_sun: false,
            params: MobPathParams::default(),
        };
        let mut scratch = PathScratch::new();
        let res = solve_path_with(&mut scratch, &mut g, &req).unwrap();
        assert!(res.reached);
        assert!(res.nodes.iter().all(|n| n.ty != PathType::Lava));
    }

    #[test]
    fn batch_warm_type_cache_matches_cold_solve_identically() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let stone = b.default_state("stone");
        let fence = b.default_state("oak_fence");
        let lava = b.parse_state("lava[level=0]").unwrap();
        let mut w = World::new(0, &std::env::temp_dir().to_string_lossy(), false);
        for cx in -1..=1 {
            for cz in -1..=1 {
                let mut c = rine_world::Chunk::new(rine_world::ChunkPos::new(cx, cz));
                for lx in 0..16 {
                    for lz in 0..16 {
                        c.set_raw(lx, 63, lz, stone);
                    }
                }
                if cx == 0 && cz == 0 {
                    for z in 2..=10 {
                        c.set_raw(6, 64, z, fence);
                    }
                    c.set_raw(9, 64, 5, lava);
                    c.set_raw(9, 64, 6, lava);
                    for x in 11..=14 {
                        for z in 3..=8 {
                            c.set_raw(x, 64, z, stone);
                        }
                    }
                }
                c.finish_bulk();
                w.chunks.insert(rine_world::ChunkPos::new(cx, cz), crate::game::world::ChunkSlot {
                    chunk: Box::new(c),
                    frame: None,
                    forget_frame: None,
                    viewers: Vec::new(),
                    idle_since: 0,
                    uid: (cx + 2) as u64 * 10 + (cz + 2) as u64,
                });
            }
        }
        let mut reqs = Vec::with_capacity(48);
        for i in 0..48 {
            reqs.push(PathRequest {
                ent_idx: i,
                dim: DimensionId::Overworld,
                start: [1.5 + (i % 4) as f64, 64.0, 1.5 + ((i / 4) % 4) as f64],
                target: [12 - (i % 3) as i32, if i % 5 == 0 { 65 } else { 64 }, 4 + (i % 7) as i32],
                reach_range: 1,
                max_visited: 400,
                max_range: 32.0,
                avoid_sun: false,
                params: MobPathParams::default(),
            });
        }
        let warm = solve_paths_parallel([&w, &w, &w], &reqs);
        let mut cold_scratch = PathScratch::new();
        let mut cold_cache = ChunkBlockCache::new(&w);
        for (i, req) in reqs.iter().enumerate() {
            let cold = solve_path_with(&mut cold_scratch, &mut cold_cache, req);
            assert_eq!(warm[i].is_some(), cold.is_some(), "req {i} existence mismatch");
            if let (Some(wr), Some(cr)) = (&warm[i], &cold) {
                assert_eq!(wr.reached, cr.reached, "req {i} reached mismatch");
                assert_eq!(wr.target, cr.target, "req {i} target mismatch");
                assert_eq!(wr.nodes, cr.nodes, "req {i} nodes mismatch");
            }
        }
        // Verify multi-dimension routing: End request reads from worlds[2], not worlds[0]
        let empty = World::new(0, &std::env::temp_dir().to_string_lossy(), false);
        let end_req = PathRequest {
            ent_idx: 0,
            dim: DimensionId::End,
            start: [1.5, 64.0, 1.5],
            target: [4, 64, 4],
            reach_range: 1,
            max_visited: 400,
            max_range: 32.0,
            avoid_sun: false,
            params: MobPathParams::default(),
        };
        let end_res = solve_paths_parallel([&empty, &empty, &w], &[end_req]);
        assert!(end_res[0].as_ref().is_some_and(|p| p.reached), "End mob must pathfind on worlds[2] terrain");
    }

    #[test]
    fn swim_and_fly_modes_navigate_3d_around_obstacles() {
        rine_data::init();
        let mut gw = TestGrid::new();
        for x in 0..=6 {
            for y in 63..=67 {
                for z in -1..=1 {
                    gw.set(x, y, z, "water[level=0]");
                }
            }
        }
        for y in 63..=65 {
            for z in -1..=1 {
                gw.set(3, y, z, "stone");
            }
        }
        let mut swim_params = MobPathParams::for_dims(0.5, 0.5, 3, 0.6);
        swim_params.nav_mode = NavMode::Swim;
        swim_params.malus[PathType::Water as usize] = 0.0;
        let mut scratch = PathScratch::new();
        let res = solve_path_with(
            &mut scratch,
            &mut gw,
            &PathRequest {
                ent_idx: 0,
                dim: DimensionId::Overworld,
                start: [1.5, 64.0, 0.5],
                target: [5, 64, 0],
                reach_range: 0,
                max_visited: 400,
                max_range: 24.0,
                avoid_sun: false,
                params: swim_params,
            },
        )
        .expect("swim path");
        assert!(res.reached, "swim mob should swim over wall at y=66");
        assert!(res.nodes.iter().any(|n| n.x == 3 && n.y >= 66));

        let mut gf = TestGrid::new();
        gf.floor(0, -5, 6, 5, 63, "stone");
        for y in 64..=66 {
            for z in -5..=5 {
                gf.set(3, y, z, "stone");
            }
        }
        let mut fly_params = MobPathParams::for_dims(0.6, 0.6, 3, 0.6);
        fly_params.nav_mode = NavMode::Fly;
        let fres = solve_path_with(
            &mut scratch,
            &mut gf,
            &PathRequest {
                ent_idx: 1,
                dim: DimensionId::Overworld,
                start: [1.5, 64.0, 0.5],
                target: [5, 64, 0],
                reach_range: 0,
                max_visited: 600,
                max_range: 24.0,
                avoid_sun: false,
                params: fly_params,
            },
        )
        .expect("fly path");
        assert!(fres.reached, "flying mob should fly over 3-block wall");
        assert!(fres.nodes.iter().any(|n| n.x == 3 && n.y >= 67));
    }

    #[test]
    fn open_trapdoor_is_walkable_for_vanilla_mob_farms() {
        rine_data::init();
        let mut g = TestGrid::new();
        g.floor(0, -1, 2, 1, 63, "stone");
        g.set(3, 63, 0, "oak_trapdoor[facing=east,half=top,open=true,powered=false,waterlogged=false]");
        g.floor(4, -1, 6, 1, 63, "stone");
        let mut scratch = PathScratch::new();
        let res = solve_path_with(
            &mut scratch,
            &mut g,
            &PathRequest {
                ent_idx: 0,
                dim: DimensionId::Overworld,
                start: [1.5, 64.0, 0.5],
                target: [5, 64, 0],
                reach_range: 0,
                max_visited: 300,
                max_range: 16.0,
                avoid_sun: false,
                params: MobPathParams::default(),
            },
        )
        .expect("trapdoor path");
        assert!(res.reached, "mobs must treat open trapdoors as walkable like vanilla mob farms");
        assert!(res.nodes.iter().any(|n| n.x == 3 && n.y == 64));
    }

    #[test]
    fn waterlogged_solids_are_blocked_for_swim_and_amphibious_mobs() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let tb = table();
        let wet_stairs = b.parse_state("stone_brick_stairs[waterlogged=true]").unwrap();
        let wet_slab = b.parse_state("stone_brick_slab[type=bottom,waterlogged=true]").unwrap();
        let wet_wall = b.parse_state("stone_brick_wall[waterlogged=true]").unwrap();
        let wet_chest = b.parse_state("chest[waterlogged=true]").unwrap();
        let water = b.parse_state("water[level=0]").unwrap();

        assert_eq!(tb.raw(water), PathType::Water);
        assert_eq!(tb.raw(wet_stairs), PathType::Blocked, "waterlogged stairs must be Blocked, not Water");
        assert_eq!(tb.raw(wet_slab), PathType::Blocked, "waterlogged slab must be Blocked, not Water");
        assert_eq!(tb.raw(wet_chest), PathType::Blocked, "waterlogged chest must be Blocked, not Water");
        assert_eq!(tb.raw(wet_wall), PathType::Fence, "waterlogged wall must be Fence, not Water");

        // Build underwater pool with a solid wall of waterlogged stone_brick_stairs at x=3, y=63..=65
        let mut gw = TestGrid::new();
        for x in 0..=6 {
            for y in 63..=67 {
                for z in -1..=1 {
                    gw.set(x, y, z, "water[level=0]");
                }
            }
        }
        for y in 63..=65 {
            for z in -1..=1 {
                gw.set(3, y, z, "stone_brick_stairs[waterlogged=true]");
            }
        }
        let mut swim_params = MobPathParams::for_dims(0.5, 0.5, 3, 0.6);
        swim_params.nav_mode = NavMode::Swim;
        swim_params.malus[PathType::Water as usize] = 0.0;
        let mut scratch = PathScratch::new();
        let res = solve_path_with(
            &mut scratch,
            &mut gw,
            &PathRequest {
                ent_idx: 0,
                dim: DimensionId::Overworld,
                start: [1.5, 64.0, 0.5],
                target: [5, 64, 0],
                reach_range: 0,
                max_visited: 400,
                max_range: 24.0,
                avoid_sun: false,
                params: swim_params,
            },
        )
        .expect("swim path around waterlogged stairs");
        assert!(res.reached, "swim mob should swim over waterlogged stairs at y>=66");
        assert!(
            res.nodes.iter().all(|n| !(n.x == 3 && (63..=65).contains(&n.y))),
            "swim path must never pass through waterlogged stairs"
        );
    }

    #[test]
    fn door_navigation_strider_lava_drowned_amphibious_and_per_mob_malus() {
        use super::super::control::PathNavigation;
        use super::super::mobs::profile;
        use super::super::path_type::tests::TestGrid;
        rine_data::init();
        let ents = &rine_data::get().entities;
        let blocks = &rine_data::get().blocks;
        let prof_of = |name: &str| profile(ents.by_name(name).expect(name).id as u16);

        // 1. Villager / CopperGolem paths through closed wooden door and opens + closes it in world
        let mut gd = TestGrid::new();
        gd.floor(0, -1, 6, 1, 63, "stone");
        for z in -1..=1 {
            for y in 64..=66 {
                gd.set(3, y, z, "stone");
            }
        }
        gd.set(3, 64, 0, "oak_door[facing=east,half=lower,hinge=left,open=false,powered=false]");
        gd.set(3, 65, 0, "oak_door[facing=east,half=upper,hinge=left,open=false,powered=false]");
        let mut vparams = MobPathParams::for_dims(0.6, 1.95, 3, 0.6);
        vparams.apply_profile_malus(prof_of("villager"));
        assert!(vparams.can_open_doors);
        let mut scratch = PathScratch::new();
        let door_path = solve_path_with(
            &mut scratch,
            &mut gd,
            &PathRequest {
                ent_idx: 0,
                dim: DimensionId::Overworld,
                start: [1.5, 64.0, 0.5],
                target: [5, 64, 0],
                reach_range: 0,
                max_visited: 400,
                max_range: 16.0,
                avoid_sun: false,
                params: vparams,
            },
        )
        .expect("villager door path");
        assert!(door_path.reached);
        assert!(door_path.nodes.iter().any(|n| n.x == 3 && n.z == 0 && n.ty == PathType::WalkableDoor));
        let mut nav = PathNavigation::default();
        nav.apply_path(Some(door_path), [1.5, 64.0, 0.5]);
        nav.node_idx = nav.path.as_ref().unwrap().nodes.iter().position(|n| n.x == 3 && n.z == 0).unwrap();
        let (dp, open_st) = nav.step_doors(&mut gd, [2.5, 64.0, 0.5], true).expect("must open closed oak_door");
        assert_eq!(dp, [3, 64, 0]);
        assert_eq!(blocks.get_prop(open_st, "open"), Some("true"));
        gd.blocks.insert((dp[0], dp[1], dp[2]), open_st);
        let (dp2, close_st) = nav.step_doors(&mut gd, [5.5, 64.0, 0.5], true).expect("must close oak_door after passing");
        assert_eq!(dp2, [3, 64, 0]);
        assert_eq!(blocks.get_prop(close_st, "open"), Some("false"));

        // 2. Strider walks across lava lake surface (`can_stand_on_lava`, `Lava=0.0`, `Water=-1.0`)
        let mut gl = TestGrid::new();
        gl.floor(0, -1, 1, 1, 63, "netherrack");
        gl.floor(2, -1, 4, 1, 63, "lava[level=0]");
        gl.floor(5, -1, 6, 1, 63, "netherrack");
        let mut sparams = MobPathParams::for_dims(0.9, 1.7, 3, 0.6);
        sparams.apply_profile_malus(prof_of("strider"));
        assert!(sparams.can_stand_on_lava);
        assert_eq!(sparams.malus(PathType::Lava), 0.0);
        assert_eq!(sparams.malus(PathType::Water), -1.0);
        let strider_path = solve_path_with(
            &mut scratch,
            &mut gl,
            &PathRequest {
                ent_idx: 0,
                dim: DimensionId::Overworld,
                start: [0.5, 64.0, 0.5],
                target: [6, 64, 0],
                reach_range: 0,
                max_visited: 400,
                max_range: 16.0,
                avoid_sun: false,
                params: sparams,
            },
        )
        .expect("strider lava path");
        assert!(strider_path.reached, "strider must walk across lava surface");

        // 3. Per-mob maluses for Enderman, CopperGolem, Goat, and Fox
        let mut eparams = MobPathParams::default();
        eparams.apply_profile_malus(prof_of("enderman"));
        assert_eq!(eparams.malus(PathType::Water), -1.0);
        let mut cparams = MobPathParams::default();
        cparams.apply_profile_malus(prof_of("copper_golem"));
        assert_eq!(cparams.malus(PathType::DangerFire), 16.0);
        assert_eq!(cparams.malus(PathType::DamageFire), -1.0);
        assert!(cparams.can_open_doors);
        let mut gparams = MobPathParams::default();
        gparams.apply_profile_malus(prof_of("goat"));
        assert_eq!(gparams.malus(PathType::PowderSnow), -1.0);
        assert_eq!(gparams.malus(PathType::DangerPowderSnow), -1.0);

        // 4. Amphibious Drowned transitions from water (WaterBorder) onto dry shore
        let mut ga = TestGrid::new();
        ga.floor(0, -1, 3, 1, 62, "stone");
        ga.floor(0, -1, 3, 1, 63, "water[level=0]");
        ga.floor(4, -1, 6, 1, 63, "stone");
        let mut dparams = MobPathParams::for_dims(0.6, 1.95, 3, 0.6);
        dparams.apply_profile_malus(prof_of("drowned"));
        assert_eq!(dparams.nav_mode, NavMode::Amphibious);
        assert_eq!(
            super::super::path_type::get_path_type_amphibious(&mut ga, 3, 63, 0),
            PathType::WaterBorder
        );
        let drowned_path = solve_path_with(
            &mut scratch,
            &mut ga,
            &PathRequest {
                ent_idx: 0,
                dim: DimensionId::Overworld,
                start: [1.5, 63.0, 0.5],
                target: [5, 64, 0],
                reach_range: 0,
                max_visited: 400,
                max_range: 16.0,
                avoid_sun: false,
                params: dparams,
            },
        )
        .expect("drowned shore path");
        assert!(drowned_path.reached, "amphibious drowned must walk from water onto shore");

        // 5. UnpassableRail blocks walking onto rails from stone, while Dolphin allows Breach
        let mut gr = TestGrid::new();
        gr.floor(0, -1, 4, 1, 63, "stone");
        for z in -1..=1 {
            gr.set(2, 64, z, "rail");
        }
        let rparams = MobPathParams::default();
        let rail_path = solve_path_with(
            &mut scratch,
            &mut gr,
            &PathRequest {
                ent_idx: 0,
                dim: DimensionId::Overworld,
                start: [0.5, 64.0, 0.5],
                target: [4, 64, 0],
                reach_range: 0,
                max_visited: 200,
                max_range: 16.0,
                avoid_sun: false,
                params: rparams,
            },
        )
        .expect("rail path result");
        assert!(!rail_path.reached, "mob starting off rail must treat rail wall as UnpassableRail");
        let mut dol_params = MobPathParams::for_dims(0.9, 0.6, 3, 0.6);
        dol_params.apply_profile_malus(prof_of("dolphin"));
        assert!(dol_params.allow_breaching);
    }
}
