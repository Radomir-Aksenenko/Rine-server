//! Vanilla 26.3 portal mechanics:
//! - `PortalShape` (2x3..21x21 obsidian frame detection, lighting, breaking)
//! - `PortalForcer` (closest existing portal search + spiral portal creation + floating platform fallback)
//! - `NetherPortalBlock` (1:8 scaling, world border clamping, 80t survival / 0t creative delay, 300t cooldown)
//! - `EndPortalFrameBlock` (12-frame 3x3 ring Eye of Ender activation + global `END_PORTAL_SPAWN` 1038)
//! - `EndPortalBlock` (`EndPlatformFeature` at `(100, 48, 0)` + return to respawn / End credits)
//! - `EndGatewayBlock` (main island <-> outer islands teleportation + 40t cooldown)

use super::{change_dimension, teleport_entity_dimension, KEEP_ALL_DATA};
use crate::game::world::World;
use crate::game::Game;
use crate::out;
use rine_protocol::BlockPos;
use rine_world::{ChunkPos, DimensionId};
use std::sync::OnceLock;

pub const PORTAL_NETHER: u8 = 1;
pub const PORTAL_END: u8 = 2;
pub const PORTAL_GATEWAY: u8 = 3;

/// `ServerLevel.END_SPAWN_POINT` = `(100, 50, 0)` (platform floor at `y = 48`, player feet at `y = 49.0`).
pub const END_PLATFORM_ORIGIN: BlockPos = BlockPos { x: 100, y: 49, z: 0 };
const PORTAL_COOLDOWN_TICKS: i32 = 300;
const LEVEL_EVENT_END_PORTAL_SPAWN: i32 = 1038;
const NETHER_SEARCH_RADIUS: i32 = 16;
const OVERWORLD_SEARCH_RADIUS: i32 = 128;
const CREATE_RADIUS: i32 = 16;

struct PortalBlocks {
    air: u16,
    obsidian: u16,
    end_stone: u16,
    nether_portal_x: u16,
    nether_portal_z: u16,
    end_portal: u16,
    end_gateway: u16,
    fire_block: u16,
    soul_fire_block: u16,
    /// `end_portal_frame[eye=true, facing=<dir>]` for N=0, S=1, W=2, E=3.
    frame_eye: [u16; 4],
}

fn pblocks() -> &'static PortalBlocks {
    static CACHE: OnceLock<PortalBlocks> = OnceLock::new();
    CACHE.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let dft = |n: &str| b.default_state(n);
        let st = |s: &str| b.parse_state(s).unwrap_or(0);
        let blk = |n: &str| b.block(n).map_or(u16::MAX, |i| i.id as u16);
        PortalBlocks {
            air: dft("air"),
            obsidian: dft("obsidian"),
            end_stone: dft("end_stone"),
            nether_portal_x: st("minecraft:nether_portal[axis=x]"),
            nether_portal_z: st("minecraft:nether_portal[axis=z]"),
            end_portal: dft("end_portal"),
            end_gateway: dft("end_gateway"),
            fire_block: blk("minecraft:fire"),
            soul_fire_block: blk("minecraft:soul_fire"),
            frame_eye: [
                st("minecraft:end_portal_frame[eye=true,facing=north]"),
                st("minecraft:end_portal_frame[eye=true,facing=south]"),
                st("minecraft:end_portal_frame[eye=true,facing=west]"),
                st("minecraft:end_portal_frame[eye=true,facing=east]"),
            ],
        }
    })
}

#[inline]
pub fn is_nether_portal(state: u16) -> bool {
    let pb = pblocks();
    state == pb.nether_portal_x || state == pb.nether_portal_z
}

#[inline]
pub fn is_end_portal(state: u16) -> bool {
    state == pblocks().end_portal
}

#[inline]
pub fn is_end_gateway(state: u16) -> bool {
    state == pblocks().end_gateway
}

#[inline]
fn is_frame_block(state: u16) -> bool {
    state == pblocks().obsidian
}

#[inline]
fn is_portal_empty(state: u16) -> bool {
    let pb = pblocks();
    let b = &rine_data::get().blocks;
    if b.is_air(state) || is_nether_portal(state) {
        return true;
    }
    let bid = b.state(state).block;
    bid == pb.fire_block || bid == pb.soul_fire_block
}

/// Vanilla `PortalShape` (2x3 up to 21x21 obsidian frame).
#[derive(Clone, Copy, Debug)]
pub struct PortalShape {
    /// `true` => `axis=x` (extends along X, step = `(-1, 0, 0)` / `(1, 0, 0)`), `false` => `axis=z`.
    pub axis_x: bool,
    pub bottom_left: BlockPos,
    pub width: i32,
    pub height: i32,
    pub portal_blocks: i32,
}

impl PortalShape {
    fn step(axis_x: bool) -> (i32, i32) {
        if axis_x { (-1, 0) } else { (0, 1) } // Vanilla: X -> WEST (-1,0), Z -> SOUTH (0,+1)
    }

    pub fn find_any(w: &World, pos: BlockPos, axis_x: bool) -> Self {
        Self::find_any_with(|p| w.get_block(p.x, p.y, p.z), w.dim().min_y(), pos, axis_x)
    }

    pub fn find_any_with<F: Fn(BlockPos) -> u16>(get: F, dim_min_y: i32, pos: BlockPos, axis_x: bool) -> Self {
        let (rx, rz) = Self::step(axis_x);
        let min_y = dim_min_y.max(pos.y - 21);
        let mut cur = pos;
        while cur.y > min_y && is_portal_empty(get(BlockPos::new(cur.x, cur.y - 1, cur.z))) {
            cur.y -= 1;
        }
        // Walk left (opposite of right_dir) until frame edge above floor.
        let edge = Self::dist_to_edge_with(&get, cur, -rx, -rz) - 1;
        if edge < 0 {
            return Self { axis_x, bottom_left: pos, width: 0, height: 0, portal_blocks: 0 };
        }
        let bottom_left = BlockPos::new(cur.x - rx * edge, cur.y, cur.z - rz * edge);
        let width = Self::dist_to_edge_with(&get, bottom_left, rx, rz);
        if !(2..=21).contains(&width) {
            return Self { axis_x, bottom_left, width: 0, height: 0, portal_blocks: 0 };
        }
        let mut portal_blocks = 0i32;
        let mut height = 0i32;
        'rows: for h in 0..21i32 {
            let y = bottom_left.y + h;
            if !is_frame_block(get(BlockPos::new(bottom_left.x - rx, y, bottom_left.z - rz))) {
                break;
            }
            if !is_frame_block(get(BlockPos::new(bottom_left.x + rx * width, y, bottom_left.z + rz * width))) {
                break;
            }
            for i in 0..width {
                let st = get(BlockPos::new(bottom_left.x + rx * i, y, bottom_left.z + rz * i));
                if !is_portal_empty(st) {
                    break 'rows;
                }
                if is_nether_portal(st) {
                    portal_blocks += 1;
                }
            }
            height = h + 1;
        }
        // Verify top frame row.
        if !(3..=21).contains(&height) {
            return Self { axis_x, bottom_left, width, height: 0, portal_blocks };
        }
        let top_y = bottom_left.y + height;
        for i in 0..width {
            if !is_frame_block(get(BlockPos::new(bottom_left.x + rx * i, top_y, bottom_left.z + rz * i))) {
                return Self { axis_x, bottom_left, width, height: 0, portal_blocks };
            }
        }
        Self { axis_x, bottom_left, width, height, portal_blocks }
    }

    fn dist_to_edge_with<F: Fn(BlockPos) -> u16>(get: &F, start: BlockPos, dx: i32, dz: i32) -> i32 {
        for dist in 0..=21i32 {
            let x = start.x + dx * dist;
            let z = start.z + dz * dist;
            let st = get(BlockPos::new(x, start.y, z));
            if !is_portal_empty(st) {
                return if is_frame_block(st) { dist } else { 0 };
            }
            if !is_frame_block(get(BlockPos::new(x, start.y - 1, z))) {
                return 0;
            }
        }
        0
    }

    #[inline]
    pub fn is_valid(&self) -> bool {
        (2..=21).contains(&self.width) && (3..=21).contains(&self.height)
    }

    #[inline]
    pub fn is_complete(&self) -> bool {
        self.is_valid() && self.portal_blocks == self.width * self.height
    }

    pub fn find_empty(w: &World, pos: BlockPos) -> Option<Self> {
        Self::find_empty_with(|p| w.get_block(p.x, p.y, p.z), w.dim().min_y(), pos)
    }

    pub fn find_empty_with<F: Fn(BlockPos) -> u16>(get: F, dim_min_y: i32, pos: BlockPos) -> Option<Self> {
        let s_x = Self::find_any_with(&get, dim_min_y, pos, true);
        if s_x.is_valid() && s_x.portal_blocks == 0 {
            return Some(s_x);
        }
        let s_z = Self::find_any_with(&get, dim_min_y, pos, false);
        if s_z.is_valid() && s_z.portal_blocks == 0 {
            return Some(s_z);
        }
        None
    }

    pub fn fill_portal_blocks(&self, w: &mut World) {
        let pb = pblocks();
        let st = if self.axis_x { pb.nether_portal_x } else { pb.nether_portal_z };
        let (rx, rz) = Self::step(self.axis_x);
        for h in 0..self.height {
            for i in 0..self.width {
                let p = BlockPos::new(self.bottom_left.x + rx * i, self.bottom_left.y + h, self.bottom_left.z + rz * i);
                w.set_block(p, st);
            }
        }
    }
}

/// Vanilla `BaseFireBlock.onPlace`: lights a Nether Portal if `pos` is inside a valid empty obsidian frame
/// in Overworld or Nether (vanilla ignores lighting Nether portals in The End).
pub fn try_light_nether_portal(w: &mut World, pos: BlockPos) -> bool {
    if !matches!(w.dim(), DimensionId::Overworld | DimensionId::Nether) {
        return false;
    }
    let Some(shape) = PortalShape::find_empty(w, pos) else {
        return false;
    };
    shape.fill_portal_blocks(w);
    true
}

/// Breaks a Nether portal block to air if its enclosing frame/interior is no longer complete.
/// Returns true if the block was removed.
pub fn check_portal_block_survives(w: &mut World, pos: BlockPos, state: u16) -> bool {
    let pb = pblocks();
    let axis_x = state == pb.nether_portal_x;
    if !PortalShape::find_any(w, pos, axis_x).is_complete() {
        w.set_block(pos, pb.air);
        return true;
    }
    false
}

/// Vanilla `EndPortalFrameBlock.getOrCreatePortalShape`: checks whether placing an Eye of Ender at `pos`
/// completes a 3x3 End Portal ring (12 inward-facing filled frames), and if so fills the 3x3 `end_portal`
/// blocks and broadcasts global `END_PORTAL_SPAWN` (level event 1038).
pub fn try_activate_end_portal(g: &mut Game, dim: DimensionId, pos: BlockPos) -> bool {
    let pb = pblocks();
    let w = g.dim_world(dim);
    // Test all candidate center positions within +-2 XZ of `pos`.
    let mut found_center = None;
    'search: for cx in (pos.x - 2)..=(pos.x + 2) {
        for cz in (pos.z - 2)..=(pos.z + 2) {
            if check_end_portal_ring(w, cx, pos.y, cz, pb) {
                found_center = Some(BlockPos::new(cx, pos.y, cz));
                break 'search;
            }
        }
    }
    let Some(center) = found_center else { return false };
    let w = g.dim_world_mut(dim);
    for dx in -1..=1 {
        for dz in -1..=1 {
            w.set_block(BlockPos::new(center.x + dx, center.y, center.z + dz), pb.end_portal);
        }
    }
    // Global sound across the dimension (`Level.globalLevelEvent(1038, center, 0)`).
    let ev = out::frame(out::level_event_global(LEVEL_EVENT_END_PORTAL_SPAWN, center, 0));
    for p in g.players.iter_mut().flatten() {
        if p.dim == dim {
            p.out.push(ev.clone());
        }
    }
    true
}

fn check_end_portal_ring(w: &World, cx: i32, y: i32, cz: i32, pb: &PortalBlocks) -> bool {
    // North edge (z = cz - 2): frames face SOUTH (facing inward, index 1)
    // South edge (z = cz + 2): frames face NORTH (facing inward, index 0)
    // West edge  (x = cx - 2): frames face EAST  (facing inward, index 3)
    // East edge  (x = cx + 2): frames face WEST  (facing inward, index 2)
    for d in -1..=1 {
        if w.get_block(cx + d, y, cz - 2) != pb.frame_eye[1] {
            return false;
        }
        if w.get_block(cx + d, y, cz + 2) != pb.frame_eye[0] {
            return false;
        }
        if w.get_block(cx - 2, y, cz + d) != pb.frame_eye[3] {
            return false;
        }
        if w.get_block(cx + 2, y, cz + d) != pb.frame_eye[2] {
            return false;
        }
    }
    true
}

/// Vanilla `EndPlatformFeature.createEndPlatform(newLevel, origin, dropResources)`.
/// `origin` is `(100, 49, 0)`: places 5x5 obsidian at `y = origin.y - 1` (`48`) and clears `y = 49..=51` to air.
pub fn create_end_platform(w: &mut World, origin: BlockPos, tick: u64) {
    let pb = pblocks();
    for dz in -2..=2 {
        for dx in -2..=2 {
            let wx = origin.x + dx;
            let wz = origin.z + dz;
            w.ensure_chunk(ChunkPos::of_block(wx, wz), tick);
            for dy in -1..3 {
                let p = BlockPos::new(wx, origin.y + dy, wz);
                let target = if dy == -1 { pb.obsidian } else { pb.air };
                if w.get_block(p.x, p.y, p.z) != target {
                    w.set_block(p, target);
                }
            }
        }
    }
}

/// Vanilla `PortalForcer.findClosestPortalPosition`: searches loaded chunks in `w` within `radius`
/// around `origin`, returning the closest `nether_portal` block (tie-breaking by lowest Y).
fn find_closest_portal(w: &World, origin: BlockPos, radius: i32, border_bounds: (f64, f64, f64, f64)) -> Option<BlockPos> {
    let pb = pblocks();
    let min_cx = (origin.x - radius) >> 4;
    let max_cx = (origin.x + radius) >> 4;
    let min_cz = (origin.z - radius) >> 4;
    let max_cz = (origin.z + radius) >> 4;
    let max_y = (w.dim().min_y() + w.dim().logical_height() - 1).min(w.dim().max_y());
    let min_y = w.dim().min_y();

    let mut best: Option<(i64, i32, BlockPos)> = None; // (dist2, y, pos)
    for cz in min_cz..=max_cz {
        for cx in min_cx..=max_cx {
            let Some(slot) = w.chunks.get(&ChunkPos::new(cx, cz)) else { continue };
            let chunk = &slot.chunk;
            for (sy, sec) in chunk.sections.iter().enumerate() {
                if sec.non_air == 0 {
                    continue;
                }
                let base_y = min_y + (sy as i32) * 16;
                if base_y > max_y {
                    break;
                }
                // Fast check if uniform non-portal section.
                if sec.blocks.is_none() && !is_nether_portal(sec.single) {
                    continue;
                }
                let Some(arr) = &sec.blocks else {
                    // Uniform portal section (degenerate).
                    continue;
                };
                for (i, &st) in arr.iter().enumerate() {
                    if st != pb.nether_portal_x && st != pb.nether_portal_z {
                        continue;
                    }
                    let lx = (i & 15) as i32;
                    let lz = ((i >> 4) & 15) as i32;
                    let ly = (i >> 8) as i32;
                    let wx = cx * 16 + lx;
                    let wy = base_y + ly;
                    let wz = cz * 16 + lz;
                    if wy > max_y {
                        continue;
                    }
                    if (wx - origin.x).abs() > radius || (wz - origin.z).abs() > radius {
                        continue;
                    }
                    if (wx as f64) < border_bounds.0 || (wx as f64) >= border_bounds.1 || (wz as f64) < border_bounds.2 || (wz as f64) >= border_bounds.3 {
                        continue;
                    }
                    let dx = (wx - origin.x) as i64;
                    let dy = (wy - origin.y) as i64;
                    let dz = (wz - origin.z) as i64;
                    let d2 = dx * dx + dy * dy + dz * dz;
                    let replace = match best {
                        None => true,
                        Some((bd2, by, _)) => d2 < bd2 || (d2 == bd2 && wy < by),
                    };
                    if replace {
                        best = Some((d2, wy, BlockPos::new(wx, wy, wz)));
                    }
                }
            }
        }
    }
    best.map(|(_, _, p)| p)
}

fn can_portal_replace(w: &World, x: i32, y: i32, z: i32) -> bool {
    let st = w.get_block(x, y, z);
    let b = &rine_data::get().blocks;
    use rine_data::blocks::flag::*;
    (b.is_air(st) || b.has(st, REPLACEABLE)) && !b.has(st, WATER | LAVA)
}

fn is_solid_floor(w: &World, x: i32, y: i32, z: i32) -> bool {
    let st = w.get_block(x, y, z);
    rine_data::get().blocks.has(st, rine_data::blocks::flag::SOLID)
}

fn can_host_frame(w: &World, origin: BlockPos, axis_x: bool, side_offset: i32) -> bool {
    let (dx, dz) = if axis_x { (1, 0) } else { (0, 1) };
    let (cx, cz) = if axis_x { (0, 1) } else { (-1, 0) };
    for width in -1..3i32 {
        for height in -1..4i32 {
            let wx = origin.x + dx * width + cx * side_offset;
            let wy = origin.y + height;
            let wz = origin.z + dz * width + cz * side_offset;
            if height < 0 && !is_solid_floor(w, wx, wy, wz) {
                return false;
            }
            if height >= 0 && !can_portal_replace(w, wx, wy, wz) {
                return false;
            }
        }
    }
    true
}

/// Vanilla `PortalForcer.createPortal`: searches spiral radius 16 around `origin` for a solid spot
/// (full 3-wide clearance preferred, partial fallback, else floating obsidian platform at clamped Y),
/// builds a 4x5 obsidian frame + 2x3 `nether_portal`, and returns the bottom-left interior `BlockPos`.
fn create_portal(w: &mut World, origin: BlockPos, axis_x: bool, border_bounds: (f64, f64, f64, f64), tick: u64) -> BlockPos {
    let pb = pblocks();
    let min_y = w.dim().min_y();
    let max_placeable_y = (min_y + w.dim().logical_height() - 1).min(w.dim().max_y());
    let (dx, dz) = if axis_x { (1, 0) } else { (0, 1) };
    let (cx, cz) = if axis_x { (0, 1) } else { (-1, 0) };

    // Ensure 3x3 chunks around origin are loaded before searching.
    let oc = ChunkPos::of_block(origin.x, origin.z);
    for dcx in -1..=1 {
        for dcz in -1..=1 {
            w.ensure_chunk(ChunkPos::new(oc.x + dcx, oc.z + dcz), tick);
        }
    }

    let mut best_full: Option<(i64, BlockPos)> = None;
    let mut best_partial: Option<(i64, BlockPos)> = None;

    for r in 0..=CREATE_RADIUS {
        for ox in -r..=r {
            for oz in -r..=r {
                if ox.abs() != r && oz.abs() != r {
                    continue;
                }
                let wx = origin.x + ox;
                let wz = origin.z + oz;
                if (wx as f64) < border_bounds.0 + 2.0
                    || (wx as f64) >= border_bounds.1 - 2.0
                    || (wz as f64) < border_bounds.2 + 2.0
                    || (wz as f64) >= border_bounds.3 - 2.0
                {
                    continue;
                }
                if !w.is_loaded(wx, wz) {
                    continue;
                }
                let mut y = max_placeable_y.min(if w.dim() == DimensionId::Nether { 120 } else { max_placeable_y });
                while y >= min_y + 1 {
                    if can_portal_replace(w, wx, y, wz) {
                        let first_empty = y;
                        while y > min_y + 1 && can_portal_replace(w, wx, y - 1, wz) {
                            y -= 1;
                        }
                        if y + 4 <= max_placeable_y {
                            let delta = first_empty - y;
                            if delta <= 0 || delta >= 3 {
                                let cand = BlockPos::new(wx, y, wz);
                                if can_host_frame(w, cand, axis_x, 0) {
                                    let d2 = (ox as i64) * (ox as i64)
                                        + ((y - origin.y) as i64) * ((y - origin.y) as i64)
                                        + (oz as i64) * (oz as i64);
                                    if can_host_frame(w, cand, axis_x, -1) && can_host_frame(w, cand, axis_x, 1) {
                                        if best_full.map_or(true, |(bd, _)| d2 < bd) {
                                            best_full = Some((d2, cand));
                                        }
                                    } else if best_full.is_none() && best_partial.map_or(true, |(bd, _)| d2 < bd) {
                                        best_partial = Some((d2, cand));
                                    }
                                }
                            }
                        }
                    }
                    y -= 1;
                }
            }
        }
    }

    let (pos, need_platform) = match best_full.or(best_partial) {
        Some((_, p)) => (p, false),
        None => {
            let min_start = (min_y + 1).max(70);
            let max_start = (max_placeable_y - 9).max(min_start);
            let clamped_y = origin.y.clamp(min_start, max_start);
            let clamped_x = (origin.x - dx).clamp(border_bounds.0 as i32 + 4, border_bounds.1 as i32 - 4);
            let clamped_z = (origin.z - dz).clamp(border_bounds.2 as i32 + 4, border_bounds.3 as i32 - 4);
            (BlockPos::new(clamped_x, clamped_y, clamped_z), true)
        }
    };

    // Ensure chunks around chosen portal position are loaded.
    for side in -1..=1 {
        for width in -1..=2 {
            let wx = pos.x + dx * width + cx * side;
            let wz = pos.z + dz * width + cz * side;
            w.ensure_chunk(ChunkPos::of_block(wx, wz), tick);
        }
    }

    if need_platform {
        for side in -1..=1 {
            for width in 0..2 {
                for height in -1..3 {
                    let st = if height < 0 { pb.obsidian } else { pb.air };
                    let p = BlockPos::new(pos.x + dx * width + cx * side, pos.y + height, pos.z + dz * width + cz * side);
                    w.set_block(p, st);
                }
            }
        }
    }

    // Build 4x5 obsidian frame.
    for width in -1..3 {
        for height in -1..4 {
            if width == -1 || width == 2 || height == -1 || height == 3 {
                let p = BlockPos::new(pos.x + dx * width, pos.y + height, pos.z + dz * width);
                w.set_block(p, pb.obsidian);
            }
        }
    }

    // Fill 2x3 interior with nether_portal.
    let portal_st = if axis_x { pb.nether_portal_x } else { pb.nether_portal_z };
    for width in 0..2 {
        for height in 0..3 {
            let p = BlockPos::new(pos.x + dx * width, pos.y + height, pos.z + dz * width);
            w.set_block(p, portal_st);
        }
    }

    pos
}

/// Computes the Nether Portal destination for an entity at `(from_dim, pos, entry_pos)`.
fn resolve_nether_destination(
    g: &mut Game,
    from_dim: DimensionId,
    entity_pos: [f64; 3],
    entry_pos: BlockPos,
) -> (DimensionId, [f64; 3]) {
    let target_dim = if from_dim == DimensionId::Nether {
        DimensionId::Overworld
    } else {
        DimensionId::Nether
    };
    let scale = from_dim.teleportation_scale(target_dim);
    let border = g.cs.world.border.bounds_at(g.tick);
    let approx_x = (entity_pos[0] * scale).clamp(border.0 + 4.0, border.1 - 4.0).floor() as i32;
    let approx_z = (entity_pos[2] * scale).clamp(border.2 + 4.0, border.3 - 4.0).floor() as i32;
    let approx_y = entity_pos[1].floor() as i32;
    let approx = BlockPos::new(approx_x, approx_y, approx_z);
    let radius = if target_dim == DimensionId::Nether { NETHER_SEARCH_RADIUS } else { OVERWORLD_SEARCH_RADIUS };

    let pb = pblocks();
    let src_axis_x = g.dim_world(from_dim).get_block(entry_pos.x, entry_pos.y, entry_pos.z) != pb.nether_portal_z;
    let tick = g.tick;

    // Ensure center chunk in target dimension is loaded before searching.
    let center_cp = ChunkPos::of_block(approx.x, approx.z);
    g.dim_world_mut(target_dim).ensure_chunk(center_cp, tick);

    let dest_block = {
        let tw = g.dim_world(target_dim);
        find_closest_portal(tw, approx, radius, border)
    };
    let exit = match dest_block {
        Some(found) => {
            // Walk down to lowest portal block in this column so player feet stand at the bottom of the portal.
            let tw = g.dim_world(target_dim);
            let mut y = found.y;
            while y > target_dim.min_y() && is_nether_portal(tw.get_block(found.x, y - 1, found.z)) {
                y -= 1;
            }
            BlockPos::new(found.x, y, found.z)
        }
        None => create_portal(g.dim_world_mut(target_dim), approx, src_axis_x, border, tick),
    };
    (target_dim, [exit.x as f64 + 0.5, exit.y as f64, exit.z as f64 + 0.5])
}

/// Vanilla `TheEndGatewayBlockEntity.isChunkEmpty`: true when every section has zero non-air blocks.
fn is_end_chunk_empty(w: &mut World, x: f64, z: f64, tick: u64) -> bool {
    let cp = ChunkPos::new((x / 16.0).floor() as i32, (z / 16.0).floor() as i32);
    w.ensure_chunk(cp, tick);
    w.chunks
        .get(&cp)
        .is_none_or(|slot| slot.chunk.sections.iter().all(|s| s.is_empty()))
}

/// Vanilla `TheEndGatewayBlockEntity.findValidSpawnInChunk`: closest `end_stone` in `[30, max_y]`
/// with two non-full-cube blocks above it.
fn find_valid_end_spawn_in_chunk(w: &World, cp: ChunkPos) -> Option<BlockPos> {
    let slot = w.chunks.get(&cp)?;
    let max_sec = slot.chunk.sections.iter().rposition(|s| !s.is_empty())?;
    let max_y = (DimensionId::End.min_y() + (max_sec as i32 + 1) * 16 - 1).min(DimensionId::End.max_y() - 2);
    if max_y < 30 {
        return None;
    }
    let b = &rine_data::get().blocks;
    let end_stone = pblocks().end_stone;
    let mut best: Option<(f64, BlockPos)> = None;
    let min_x = cp.x * 16;
    let min_z = cp.z * 16;
    for lx in 0..16 {
        for lz in 0..16 {
            let wx = min_x + lx;
            let wz = min_z + lz;
            for y in 30..=max_y {
                if slot.chunk.get(lx, y, lz) != end_stone {
                    continue;
                }
                let above1 = slot.chunk.get(lx, y + 1, lz);
                let above2 = slot.chunk.get(lx, y + 2, lz);
                if !b.has(above1, rine_data::blocks::flag::FULL_CUBE)
                    && !b.has(above2, rine_data::blocks::flag::FULL_CUBE)
                {
                    let cx = wx as f64 + 0.5;
                    let cy = y as f64 + 0.5;
                    let cz = wz as f64 + 0.5;
                    let dist2 = cx * cx + cy * cy + cz * cz;
                    if best.is_none_or(|(bd, _)| dist2 < bd) {
                        best = Some((dist2, BlockPos::new(wx, y, wz)));
                    }
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

/// Vanilla `TheEndGatewayBlockEntity.findTallestBlock`.
fn find_tallest_end_block(w: &mut World, around: BlockPos, dist: i32, allow_bedrock: bool, tick: u64) -> BlockPos {
    let b = &rine_data::get().blocks;
    let bedrock = b.default_state("minecraft:bedrock");
    let min_y = DimensionId::End.min_y();
    let max_y = DimensionId::End.max_y();
    let min_cx = (around.x - dist) >> 4;
    let max_cx = (around.x + dist) >> 4;
    let min_cz = (around.z - dist) >> 4;
    let max_cz = (around.z + dist) >> 4;
    for cx in min_cx..=max_cx {
        for cz in min_cz..=max_cz {
            w.ensure_chunk(ChunkPos::new(cx, cz), tick);
        }
    }
    let mut tallest: Option<BlockPos> = None;
    for xd in -dist..=dist {
        for zd in -dist..=dist {
            if xd == 0 && zd == 0 && !allow_bedrock {
                continue;
            }
            let wx = around.x + xd;
            let wz = around.z + zd;
            let min_scan = tallest.map_or(min_y, |t| t.y + 1);
            if min_scan > max_y {
                continue;
            }
            for y in (min_scan..=max_y).rev() {
                let st = w.get_block(wx, y, wz);
                if b.has(st, rine_data::blocks::flag::FULL_CUBE) && (allow_bedrock || st != bedrock) {
                    tallest = Some(BlockPos::new(wx, y, wz));
                    break;
                }
            }
        }
    }
    tallest.unwrap_or(around)
}

/// Computes an End Gateway exit position (`TheEndGatewayBlockEntity.findOrCreateValidTeleportPos`).
pub(crate) fn resolve_gateway_destination(g: &mut Game, dim: DimensionId, entry_pos: BlockPos) -> [f64; 3] {
    if dim != DimensionId::End {
        return [entry_pos.x as f64 + 0.5, entry_pos.y as f64 + 2.0, entry_pos.z as f64 + 0.5];
    }
    let dist2 = (entry_pos.x as i64) * (entry_pos.x as i64) + (entry_pos.z as i64) * (entry_pos.z as i64);
    let tick = g.tick;
    let w = g.dim_world_mut(DimensionId::End);
    if dist2 > 256 * 256 {
        // Outer gateway -> return to main End spawn platform `(100, 49, 0)`.
        create_end_platform(w, END_PLATFORM_ORIGIN, tick);
        return [END_PLATFORM_ORIGIN.x as f64 + 0.5, END_PLATFORM_ORIGIN.y as f64, END_PLATFORM_ORIGIN.z as f64 + 0.5];
    }
    // Main island gateway -> project linearly outward to radius 1024 blocks along gateway direction.
    let len = (entry_pos.x as f64).hypot(entry_pos.z as f64);
    let (ux, uz) = if len > 1e-6 {
        (entry_pos.x as f64 / len, entry_pos.z as f64 / len)
    } else {
        (1.0, 0.0)
    };
    let mut tx = ux * 1024.0;
    let mut tz = uz * 1024.0;
    // Linear backward step past non-empty chunks, then linear forward step past void chunks (max 16 each).
    for _ in 0..16 {
        if is_end_chunk_empty(w, tx, tz, tick) {
            break;
        }
        tx -= ux * 16.0;
        tz -= uz * 16.0;
    }
    for _ in 0..16 {
        if !is_end_chunk_empty(w, tx, tz, tick) {
            break;
        }
        tx += ux * 16.0;
        tz += uz * 16.0;
    }
    let cp = ChunkPos::new((tx / 16.0).floor() as i32, (tz / 16.0).floor() as i32);
    w.ensure_chunk(cp, tick);
    let spawn_base = match find_valid_end_spawn_in_chunk(w, cp) {
        Some(p) => p,
        None => {
            // Spawn small End Stone island at `(tx, 75, tz)` like vanilla `EndIslandFeature`.
            let bx = (tx + 0.5).floor() as i32;
            let bz = (tz + 0.5).floor() as i32;
            let icp = ChunkPos::of_block(bx, bz);
            w.ensure_chunk(icp, tick);
            let pb = pblocks();
            for dx in -3..=3 {
                for dz in -3..=3 {
                    if dx * dx + dz * dz <= 10 {
                        w.set_block(BlockPos::new(bx + dx, 74, bz + dz), pb.end_stone);
                    }
                }
            }
            BlockPos::new(bx, 74, bz)
        }
    };
    let tallest = find_tallest_end_block(w, spawn_base, 16, true, tick);
    let return_gw = BlockPos::new(tallest.x, (tallest.y + 10).min(DimensionId::End.max_y() - 3), tallest.z);
    super::dragon::place_end_gateway_structure(w, return_gw, tick);
    let stand_floor = find_tallest_end_block(w, BlockPos::new(return_gw.x, return_gw.y + 2, return_gw.z), 5, false, tick);
    let exit = BlockPos::new(stand_floor.x, stand_floor.y + 1, stand_floor.z);
    [exit.x as f64 + 0.5, exit.y as f64, exit.z as f64 + 0.5]
}

/// Checks if an entity bounding box at `(pos, half_w, height)` intersects a portal block.
fn detect_portal(w: &World, pos: [f64; 3], half_w: f64, height: f64) -> Option<(u8, BlockPos)> {
    let min_x = (pos[0] - half_w + 1e-4).floor() as i32;
    let max_x = (pos[0] + half_w - 1e-4).floor() as i32;
    let min_y = (pos[1] + 1e-4).floor() as i32;
    let max_y = (pos[1] + height - 1e-4).floor() as i32;
    let min_z = (pos[2] - half_w + 1e-4).floor() as i32;
    let max_z = (pos[2] + half_w - 1e-4).floor() as i32;
    for y in min_y..=max_y {
        for z in min_z..=max_z {
            for x in min_x..=max_x {
                let st = w.get_block(x, y, z);
                if is_nether_portal(st) {
                    return Some((PORTAL_NETHER, BlockPos::new(x, y, z)));
                }
                if is_end_portal(st) {
                    return Some((PORTAL_END, BlockPos::new(x, y, z)));
                }
                if is_end_gateway(st) {
                    return Some((PORTAL_GATEWAY, BlockPos::new(x, y, z)));
                }
            }
        }
    }
    None
}

/// Per-tick `PortalProcessor` for all players and non-player entities.
pub fn tick(g: &mut Game) {
    let survival_delay = g.rules.int_at(crate::game::cmd::rules::IDX_PLAYERS_NETHER_PORTAL_DEFAULT_DELAY).max(0);
    let creative_delay = g.rules.int_at(crate::game::cmd::rules::IDX_PLAYERS_NETHER_PORTAL_CREATIVE_DELAY).max(0);
    let allow_nether = g.rules.bool_at(crate::game::cmd::rules::IDX_ALLOW_ENTERING_NETHER_USING_PORTALS);

    // 1. Collect player portal transitions to execute.
    enum PlayerPortalAction {
        Nether(usize, BlockPos),
        EndEnter(usize),
        EndExitCredits(usize),
        EndExitDirect(usize),
        Gateway(usize, BlockPos),
    }
    let mut actions = Vec::new();
    for slot in 0..g.players.len() {
        let Some((dim, pos, dead, won_game, gamemode, seen_credits)) = g.player(slot).map(|p| {
            (p.dim, p.pos, p.dead, p.won_game, p.gamemode, p.seen_credits)
        }) else {
            continue;
        };
        if dead || won_game {
            continue;
        }
        let found = detect_portal(g.dim_world(dim), pos, 0.3, 1.8);
        let Some(p) = g.player(slot) else { continue };
        match found {
            Some((kind, entry)) => {
                p.in_portal_this_tick = true;
                if p.portal_cooldown > 0 {
                    // Vanilla: stepping inside portal while on cooldown resets cooldown to 300.
                    p.portal_cooldown = PORTAL_COOLDOWN_TICKS;
                    continue;
                }
                match kind {
                    PORTAL_NETHER => {
                        let delay = if gamemode == 1 || gamemode == 3 { creative_delay } else { survival_delay };
                        p.portal_entry = Some((PORTAL_NETHER, entry));
                        let cur = p.portal_ticks;
                        p.portal_ticks += 1;
                        if cur >= delay {
                            p.portal_ticks = 0;
                            p.portal_cooldown = PORTAL_COOLDOWN_TICKS;
                            actions.push(PlayerPortalAction::Nether(slot, entry));
                        }
                    }
                    PORTAL_END => {
                        p.portal_cooldown = PORTAL_COOLDOWN_TICKS;
                        if dim == DimensionId::End {
                            if !seen_credits {
                                actions.push(PlayerPortalAction::EndExitCredits(slot));
                            } else {
                                actions.push(PlayerPortalAction::EndExitDirect(slot));
                            }
                        } else {
                            actions.push(PlayerPortalAction::EndEnter(slot));
                        }
                    }
                    PORTAL_GATEWAY => {
                        p.portal_cooldown = 40;
                        actions.push(PlayerPortalAction::Gateway(slot, entry));
                    }
                    _ => {}
                }
            }
            None => {
                p.in_portal_this_tick = false;
                if p.portal_cooldown > 0 {
                    p.portal_cooldown -= 1;
                }
                if p.portal_ticks > 0 {
                    p.portal_ticks = (p.portal_ticks - 4).max(0);
                    if p.portal_ticks == 0 {
                        p.portal_entry = None;
                    }
                }
            }
        }
    }

    for act in actions {
        match act {
            PlayerPortalAction::Nether(slot, entry) => {
                let Some((dim, pos, yaw, pitch)) = g.player(slot).map(|p| (p.dim, p.pos, p.yaw, p.pitch)) else { continue };
                // `ServerLevel.isAllowedToEnterPortal`: blocks entering Nether when `allow_entering_nether_using_portals` is false.
                if dim != DimensionId::Nether && !allow_nether {
                    continue;
                }
                let (target_dim, target_pos) = resolve_nether_destination(g, dim, pos, entry);
                change_dimension(g, slot, target_dim, target_pos, yaw, pitch, KEEP_ALL_DATA, true, false);
            }
            PlayerPortalAction::EndEnter(slot) => {
                let tick = g.tick;
                create_end_platform(g.dim_world_mut(DimensionId::End), END_PLATFORM_ORIGIN, tick);
                let dst = [
                    END_PLATFORM_ORIGIN.x as f64 + 0.5,
                    END_PLATFORM_ORIGIN.y as f64,
                    END_PLATFORM_ORIGIN.z as f64 + 0.5,
                ];
                // Vanilla `EndPortalBlock`: `Direction.WEST.toYRot()` = 90.0, pitch = 0.0.
                change_dimension(g, slot, DimensionId::End, dst, 90.0, 0.0, KEEP_ALL_DATA, true, false);
            }
            PlayerPortalAction::EndExitCredits(slot) => {
                // Vanilla 26.3 `ServerPlayer.showEndCredits`: remove player from trackers, set
                // `wonGame` + `seenCredits`, and send `ClientboundGameEventPacket(WIN_GAME, 0.0F)`.
                // Client displays End credits and sends `S_CLIENT_COMMAND(PERFORM_RESPAWN)` on exit.
                let eid = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.eid);
                if let Some(eid) = eid {
                    let rm_frame = out::frame(out::remove_entities(&[eid]));
                    for (s, other) in g.players.iter_mut().enumerate() {
                        let Some(o) = other.as_mut() else { continue };
                        if s != slot && o.tracked.remove(&eid) {
                            o.out.push(rm_frame.clone());
                        }
                    }
                }
                if let Some(p) = g.player(slot) {
                    p.won_game = true;
                    p.send(out::game_event(4, 0.0));
                    p.seen_credits = true;
                }
            }
            PlayerPortalAction::EndExitDirect(slot) => {
                let (rdim, rpos, ryaw, rpitch) = crate::game::sleep::spawn_for_end_exit(g, slot);
                change_dimension(g, slot, rdim, rpos, ryaw, rpitch, KEEP_ALL_DATA, true, false);
            }
            PlayerPortalAction::Gateway(slot, entry) => {
                let Some((dim, yaw, pitch)) = g.player(slot).map(|p| (p.dim, p.yaw, p.pitch)) else { continue };
                let dst = resolve_gateway_destination(g, dim, entry);
                if let Some(p) = g.player(slot) {
                    p.fall_distance = 0.0;
                    p.teleport(dst[0], dst[1], dst[2], yaw, pitch);
                }
            }
        }
    }

    // 2. Non-player entity portal travel (instant transition with 300t cooldown, skipping ender_dragon).
    let mut ent_moves: Vec<(i32, u8, DimensionId, [f64; 3], [f64; 3], [f32; 2], BlockPos)> = Vec::new();
    let dragon_ty = rine_data::get().entities.by_name("ender_dragon").map_or(u16::MAX, |e| e.id as u16);
    for i in 0..g.entities.list.len() {
        let e = &mut g.entities.list[i];
        if e.removed || e.ty == dragon_ty || e.vehicle_eid != 0 {
            continue;
        }
        let dim = e.dim;
        let pos = e.pos;
        let (w_size, h_size) = e.size();
        let found = {
            let w = match dim {
                DimensionId::Overworld => &g.world,
                DimensionId::Nether => &g.extra_worlds[0],
                DimensionId::End => &g.extra_worlds[1],
            };
            detect_portal(w, pos, w_size * 0.5, h_size.max(0.25))
        };
        match found {
            Some((kind, entry)) => {
                if e.portal_cooldown > 0 {
                    e.portal_cooldown = PORTAL_COOLDOWN_TICKS;
                } else {
                    e.portal_cooldown = PORTAL_COOLDOWN_TICKS;
                    ent_moves.push((e.eid, kind, dim, pos, e.vel, e.rot, entry));
                }
            }
            None => {
                if e.portal_cooldown > 0 {
                    e.portal_cooldown -= 1;
                }
            }
        }
    }

    for (eid, kind, from_dim, pos, vel, rot, entry) in ent_moves {
        match kind {
            PORTAL_NETHER => {
                // `ServerLevel.isAllowedToEnterPortal` for non-player entities.
                if from_dim != DimensionId::Nether && !allow_nether {
                    continue;
                }
                let (tdim, tpos) = resolve_nether_destination(g, from_dim, pos, entry);
                teleport_entity_dimension(g, eid, tdim, tpos, vel, rot);
            }
            PORTAL_END => {
                if from_dim == DimensionId::End {
                    teleport_entity_dimension(g, eid, DimensionId::Overworld, g.spawn, vel, rot);
                } else {
                    let tick = g.tick;
                    create_end_platform(g.dim_world_mut(DimensionId::End), END_PLATFORM_ORIGIN, tick);
                    let dst = [
                        END_PLATFORM_ORIGIN.x as f64 + 0.5,
                        END_PLATFORM_ORIGIN.y as f64 + 1.0,
                        END_PLATFORM_ORIGIN.z as f64 + 0.5,
                    ];
                    teleport_entity_dimension(g, eid, DimensionId::End, dst, vel, [90.0, 0.0]);
                }
            }
            PORTAL_GATEWAY => {
                let dst = resolve_gateway_destination(g, from_dim, entry);
                teleport_entity_dimension(g, eid, from_dim, dst, vel, rot);
            }
            _ => {}
        }
    }
}
