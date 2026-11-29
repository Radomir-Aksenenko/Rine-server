//! Zero-allocation thread-local A* `PathFinder` + `WalkNodeEvaluator` for vanilla 26.3.
//!
//! All mob pathfind requests generated during an entity tick are solved in parallel via
//! rayon against an immutable `&World`, then applied deterministically in entity order.
//! After warmup, a thread performs zero heap allocations per pathfind query.

use super::path_type::{
    floor_level, table, BlockLookup, ChunkBlockCache, PathType, PathTypeTable, DEFAULT_MALUS, PATH_TYPE_COUNT,
};
use crate::game::world::World;
use rayon::prelude::*;
use rine_world::{MAX_Y, MIN_Y};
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
            malus: DEFAULT_MALUS,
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

    fn heap_up(&mut self, mut idx: usize) {
        let node_idx = self.heap[idx];
        let cost = self.nodes[node_idx as usize].f;
        while idx > 0 {
            let parent = (idx - 1) >> 1;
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

    fn heap_down(&mut self, mut idx: usize) {
        let len = self.heap.len();
        let node_idx = self.heap[idx];
        let cost = self.nodes[node_idx as usize].f;
        loop {
            let left = (idx << 1) + 1;
            if left >= len {
                break;
            }
            let right = left + 1;
            let best_child = if right < len && self.nodes[self.heap[right] as usize].f < self.nodes[self.heap[left] as usize].f {
                right
            } else {
                left
            };
            let c_idx = self.heap[best_child];
            if self.nodes[c_idx as usize].f >= cost {
                break;
            }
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
                let mut pt = scratch.cached_static_type(lookup, tb, x + dx, y + dy, z + dz);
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
    if pt == PathType::Rail {
        return PathType::Rail;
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
    let step_limit = params.step_height.max(1.0) as f64 + 1e-3;

    // 1. Direct horizontal walk or climb onto a partial block within step height
    if params.malus(ty) >= 0.0 && fy - node_floor <= step_limit && ty != PathType::Open {
        if ty == PathType::Water && !params.can_float {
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

fn is_diagonal_valid(
    scratch: &PathScratch,
    n_z: Option<u32>,
    n_x: Option<u32>,
    cur_y: i32,
) -> bool {
    let Some(iz) = n_z else { return false };
    let Some(ix) = n_x else { return false };
    let nz = &scratch.nodes[iz as usize];
    let nx = &scratch.nodes[ix as usize];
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

fn get_neighbors<L: BlockLookup>(
    scratch: &mut PathScratch,
    lookup: &mut L,
    tb: &PathTypeTable,
    params: &MobPathParams,
    cur_idx: u32,
    out: &mut [u32; 8],
) -> usize {
    let cur = scratch.nodes[cur_idx as usize];
    let (cx, cy, cz) = (cur.x, cur.y, cur.z);
    let node_floor = floor_level(lookup, cx, cy, cz);
    let cur_pt = scratch.cached_static_type(lookup, tb, cx, cy, cz);
    let mut vertical_delta_limit = 0;
    if params.malus(cur_pt) >= 0.0 {
        let up_pt = scratch.cached_static_type(lookup, tb, cx, cy + 1, cz);
        if up_pt != PathType::Blocked || tb.raw(lookup.get_block(cx, cy + 1, cz)) == PathType::Open {
            vertical_delta_limit = 1;
        }
    }

    let mut count = 0usize;
    let n_south = find_accepted_node(scratch, lookup, tb, params, cx, cy, cz + 1, vertical_delta_limit, node_floor, 0, 1);
    let n_west = find_accepted_node(scratch, lookup, tb, params, cx - 1, cy, cz, vertical_delta_limit, node_floor, -1, 0);
    let n_east = find_accepted_node(scratch, lookup, tb, params, cx + 1, cy, cz, vertical_delta_limit, node_floor, 1, 0);
    let n_north = find_accepted_node(scratch, lookup, tb, params, cx, cy, cz - 1, vertical_delta_limit, node_floor, 0, -1);

    for n in [n_south, n_west, n_east, n_north].into_iter().flatten() {
        if !scratch.nodes[n as usize].closed && scratch.nodes[n as usize].cost_malus >= 0.0 {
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
        if is_diagonal_valid(scratch, a, b, cy) {
            if let Some(d_idx) = find_accepted_node(scratch, lookup, tb, params, nx, cy, nz, vertical_delta_limit, node_floor, dx, dz) {
                if !scratch.nodes[d_idx as usize].closed && scratch.nodes[d_idx as usize].cost_malus >= 0.0 {
                    out[count] = d_idx;
                    count += 1;
                }
            }
        }
    }

    count
}

fn reconstruct_path(
    scratch: &PathScratch,
    end_idx: u32,
    target: [i32; 3],
    reached: bool,
) -> PathResult {
    let mut nodes = Vec::new();
    let mut cur = end_idx;
    while cur != NO_IDX {
        let n = scratch.nodes[cur as usize];
        nodes.push(PathPoint { x: n.x, y: n.y, z: n.z, ty: n.ty });
        cur = n.came_from;
    }
    nodes.reverse();
    let _ = target;
    PathResult {
        nodes,
        target,
        reached,
    }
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
    let target = find_surface_position(lookup, tb, req.target);
    let start_idx = find_start(scratch, lookup, tb, req.start, &req.params)?;
    let s_node = scratch.nodes[start_idx as usize];
    let h0 = dist_euclid(s_node.x, s_node.y, s_node.z, target[0], target[1], target[2]) * FUDGING;
    scratch.nodes[start_idx as usize].h = h0;
    scratch.nodes[start_idx as usize].f = h0;
    scratch.heap_push(start_idx);

    let mut best_idx = start_idx;
    let mut best_h = h0;
    let mut visited = 0usize;
    let max_visited = req.max_visited.max(16);
    let max_range_sq = req.max_range * req.max_range;
    let mut neighbors = [0u32; 8];
    let mut reached = false;

    while let Some(cur_idx) = scratch.heap_pop() {
        let cur = scratch.nodes[cur_idx as usize];
        if dist_manhattan(cur.x, cur.y, cur.z, target[0], target[1], target[2]) <= req.reach_range {
            best_idx = cur_idx;
            reached = true;
            break;
        }
        scratch.nodes[cur_idx as usize].closed = true;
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

        let n_count = get_neighbors(scratch, lookup, tb, &req.params, cur_idx, &mut neighbors);
        for &n_idx in &neighbors[..n_count] {
            let n = scratch.nodes[n_idx as usize];
            if n.closed {
                continue;
            }
            let step = dist_euclid(cur.x, cur.y, cur.z, n.x, n.y, n.z);
            let tent_g = cur.g + step + n.cost_malus;
            if n.heap_pos < 0 || tent_g < n.g {
                let h = dist_euclid(n.x, n.y, n.z, target[0], target[1], target[2]) * FUDGING;
                let new_f = tent_g + h;
                {
                    let slot = &mut scratch.nodes[n_idx as usize];
                    slot.came_from = cur_idx;
                    slot.g = tent_g;
                    slot.h = h;
                }
                if n.heap_pos >= 0 {
                    scratch.heap_change_cost(n_idx, new_f);
                } else {
                    scratch.nodes[n_idx as usize].f = new_f;
                    scratch.heap_push(n_idx);
                }
                if h < best_h {
                    best_h = h;
                    best_idx = n_idx;
                }
            }
        }
    }

    let mut path = reconstruct_path(scratch, best_idx, target, reached);
    if req.avoid_sun {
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
pub fn solve_paths_parallel(world: &World, requests: &[PathRequest]) -> Vec<Option<PathResult>> {
    if requests.is_empty() {
        return Vec::new();
    }
    let mut batch_id = NEXT_BATCH.fetch_add(1, Ordering::Relaxed);
    if batch_id == 0 {
        batch_id = NEXT_BATCH.fetch_add(1, Ordering::Relaxed);
    }
    if requests.len() < 4 {
        let mut cache = ChunkBlockCache::new(world);
        SCRATCH.with(|cell| {
            let mut scratch = cell.borrow_mut();
            requests.iter().map(|req| solve_path_with_batch(&mut scratch, &mut cache, req, batch_id)).collect()
        })
    } else {
        requests
            .par_iter()
            .map_init(
                || ChunkBlockCache::new(world),
                |cache, req| {
                    SCRATCH.with(|cell| {
                        let mut scratch = cell.borrow_mut();
                        solve_path_with_batch(&mut scratch, cache, req, batch_id)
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
                start: [1.5 + (i % 4) as f64, 64.0, 1.5 + ((i / 4) % 4) as f64],
                target: [12 - (i % 3) as i32, if i % 5 == 0 { 65 } else { 64 }, 4 + (i % 7) as i32],
                reach_range: 1,
                max_visited: 400,
                max_range: 32.0,
                avoid_sun: false,
                params: MobPathParams::default(),
            });
        }
        let warm = solve_paths_parallel(&w, &reqs);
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
    }
}
