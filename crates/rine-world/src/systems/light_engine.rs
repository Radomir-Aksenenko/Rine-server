//! Vanilla 26.3 incremental lighting engine (`LevelLightEngine`, `BlockLightEngine`,
//! `SkyLightEngine` — `net.minecraft.world.level.lighting.*`).
//!
//! Performs exact synchronous BFS decrease + increase propagation directly on loaded
//! chunks when a block changes, reusing flat scratch queues so steady-state ticks
//! perform zero heap allocations per block edit.

use crate::chunk::{full_sky_arc, idx, Chunk, ChunkPos};
use crate::light::{ensure_sky_light_sources, state_light_props, update_sky_light_sources, ChunkSkyLightSources};
use ahash::{AHashMap, AHashSet};
use std::sync::Arc;

/// Directional occlusion face bits matching `crate::light`.
const OCC_WEST: u8 = 1 << 0;
const OCC_EAST: u8 = 1 << 1;
const OCC_NORTH: u8 = 1 << 2;
const OCC_SOUTH: u8 = 1 << 3;
const OCC_DOWN: u8 = 1 << 4;
const OCC_UP: u8 = 1 << 5;

/// 6 cardinal propagation directions: `(dx, dy, dz, from_face_bit, to_face_bit, opp_dir_idx)`.
const DIRS: [(i32, i32, i32, u8, u8, u8); 6] = [
    (-1,  0,  0, OCC_WEST,  OCC_EAST,  1), // 0: West
    ( 1,  0,  0, OCC_EAST,  OCC_WEST,  0), // 1: East
    ( 0,  0, -1, OCC_NORTH, OCC_SOUTH, 3), // 2: North
    ( 0,  0,  1, OCC_SOUTH, OCC_NORTH, 2), // 3: South
    ( 0, -1,  0, OCC_DOWN,  OCC_UP,    5), // 4: Down
    ( 0,  1,  0, OCC_UP,    OCC_DOWN,  4), // 5: Up
];

const ALL_DIRS: u8 = 0b0011_1111;

/// Minimal chunk-map interface required by [`LevelLightEngine`] so it can operate directly
/// on server `World` chunks or in-memory test maps without copying.
pub trait LightChunkAccess {
    fn chunk(&self, pos: ChunkPos) -> Option<&Chunk>;
    fn chunk_mut(&mut self, pos: ChunkPos) -> Option<&mut Chunk>;
}

impl LightChunkAccess for AHashMap<ChunkPos, Chunk> {
    #[inline]
    fn chunk(&self, pos: ChunkPos) -> Option<&Chunk> {
        self.get(&pos)
    }
    #[inline]
    fn chunk_mut(&mut self, pos: ChunkPos) -> Option<&mut Chunk> {
        self.get_mut(&pos)
    }
}

#[derive(Clone, Copy)]
struct QueueNode {
    x: i32,
    y: i32,
    z: i32,
    level: u8,
    dir_mask: u8,
}

/// Reusable incremental BFS engine for block light and sky light (`LevelLightEngine`).
#[derive(Default)]
pub struct LevelLightEngine {
    block_dec: Vec<QueueNode>,
    block_inc: Vec<QueueNode>,
    sky_dec: Vec<QueueNode>,
    sky_inc: Vec<QueueNode>,
    pending_blocks: Vec<(i32, i32, i32)>,
    dirty_chunks: AHashSet<ChunkPos>,
}

impl LevelLightEngine {
    pub fn new() -> Self {
        Self {
            block_dec: Vec::with_capacity(256),
            block_inc: Vec::with_capacity(256),
            sky_dec: Vec::with_capacity(256),
            sky_inc: Vec::with_capacity(256),
            pending_blocks: Vec::with_capacity(64),
            dirty_chunks: AHashSet::with_capacity(16),
        }
    }

    /// Marks world position `(x, y, z)` for incremental block & sky light re-evaluation
    /// (`LevelLightEngine.checkBlock`).
    #[inline]
    pub fn check_block(&mut self, x: i32, y: i32, z: i32) {
        self.pending_blocks.push((x, y, z));
    }

    #[inline]
    pub fn has_light_work(&self) -> bool {
        !self.pending_blocks.is_empty()
            || !self.block_dec.is_empty()
            || !self.block_inc.is_empty()
            || !self.sky_dec.is_empty()
            || !self.sky_inc.is_empty()
    }

    /// Runs queued block-light and sky-light updates synchronously (`LevelLightEngine.runLightUpdates`),
    /// mutating the affected loaded chunks in place and returning the set of modified chunk positions.
    pub fn run_light_updates<W: LightChunkAccess>(&mut self, world: &mut W, min_y: i32, max_y: i32, has_skylight: bool) -> Vec<ChunkPos> {
        if !self.has_light_work() {
            return Vec::new();
        }
        self.dirty_chunks.clear();

        // 1. Seed block & sky queues from changed block positions.
        let n_pending = self.pending_blocks.len();
        for i in 0..n_pending {
            let (x, y, z) = self.pending_blocks[i];
            if y < min_y || y > max_y {
                continue;
            }
            self.seed_block_node(world, x, y, z);
            if has_skylight {
                self.seed_sky_node(world, x, y, z, min_y, max_y);
            }
        }
        self.pending_blocks.clear();

        // 2. BlockLightEngine: decrease pass followed by increase pass.
        self.run_block_decrease(world, min_y, max_y);
        self.run_block_increase(world, min_y, max_y);

        // 3. SkyLightEngine: decrease pass followed by increase pass.
        if has_skylight {
            self.run_sky_decrease(world, min_y, max_y);
            self.run_sky_increase(world, min_y, max_y);
        }

        // 4. Bump chunk versions & mark dirty for every chunk touched by light writes.
        let mut touched = Vec::with_capacity(self.dirty_chunks.len());
        for cp in self.dirty_chunks.drain() {
            if let Some(c) = world.chunk_mut(cp) {
                c.version = c.version.wrapping_add(1);
                c.dirty = true;
            }
            touched.push(cp);
        }
        touched
    }

    fn seed_block_node<W: LightChunkAccess>(&mut self, world: &mut W, x: i32, y: i32, z: i32) {
        let cp = ChunkPos::of_block(x, z);
        let Some(state) = get_block(world, x, y, z) else { return };
        let props = state_light_props(state);
        let emit = ((props >> 4) & 0x0F) as u8;
        let old = get_block_light(world, x, y, z);
        if emit < old {
            set_block_light(world, x, y, z, 0);
            self.dirty_chunks.insert(cp);
            self.block_dec.push(QueueNode { x, y, z, level: old, dir_mask: ALL_DIRS });
        } else {
            // Pull neighbor light in (vanilla `PULL_LIGHT_IN_ENTRY`: level 0 decrease forces neighbors > 0 to re-increase).
            self.block_dec.push(QueueNode { x, y, z, level: 0, dir_mask: ALL_DIRS });
        }
        if emit > 0 {
            set_block_light(world, x, y, z, emit);
            self.dirty_chunks.insert(cp);
            if emit > 1 {
                self.block_inc.push(QueueNode { x, y, z, level: emit, dir_mask: ALL_DIRS });
            }
        }
    }

    fn run_block_decrease<W: LightChunkAccess>(&mut self, world: &mut W, min_y: i32, max_y: i32) {
        let mut head = 0usize;
        while head < self.block_dec.len() {
            let n = self.block_dec[head];
            head += 1;
            for (di, &(dx, dy, dz, _, _, opp)) in DIRS.iter().enumerate() {
                if (n.dir_mask & (1u8 << di)) == 0 {
                    continue;
                }
                let (nx, ny, nz) = (n.x + dx, n.y + dy, n.z + dz);
                if ny < min_y - 16 || ny > max_y + 16 {
                    continue;
                }
                let to_level = get_block_light(world, nx, ny, nz);
                if to_level == 0 {
                    continue;
                }
                if n.level > 0 && to_level <= n.level - 1 {
                    let to_emit = get_block(world, nx, ny, nz)
                        .map_or(0, |st| ((state_light_props(st) >> 4) & 0x0F) as u8);
                    set_block_light(world, nx, ny, nz, 0);
                    self.dirty_chunks.insert(ChunkPos::of_block(nx, nz));
                    if to_emit < to_level {
                        self.block_dec.push(QueueNode {
                            x: nx,
                            y: ny,
                            z: nz,
                            level: to_level,
                            dir_mask: ALL_DIRS & !(1u8 << opp),
                        });
                    }
                    if to_emit > 0 {
                        set_block_light(world, nx, ny, nz, to_emit);
                        if to_emit > 1 {
                            self.block_inc.push(QueueNode { x: nx, y: ny, z: nz, level: to_emit, dir_mask: ALL_DIRS });
                        }
                    }
                } else {
                    self.block_inc.push(QueueNode {
                        x: nx,
                        y: ny,
                        z: nz,
                        level: to_level,
                        dir_mask: 1u8 << opp,
                    });
                }
            }
        }
        self.block_dec.clear();
    }

    fn run_block_increase<W: LightChunkAccess>(&mut self, world: &mut W, min_y: i32, max_y: i32) {
        let mut head = 0usize;
        while head < self.block_inc.len() {
            let n = self.block_inc[head];
            head += 1;
            if n.level <= 1 {
                continue;
            }
            let cur = get_block_light(world, n.x, n.y, n.z);
            let from_level = cur.max(n.level);
            if from_level <= 1 {
                continue;
            }
            let from_occ = get_block(world, n.x, n.y, n.z)
                .map_or(0, |st| (state_light_props(st) >> 8) as u8);
            for (di, &(dx, dy, dz, from_bit, to_bit, opp)) in DIRS.iter().enumerate() {
                if (n.dir_mask & (1u8 << di)) == 0 {
                    continue;
                }
                if (from_occ & from_bit) != 0 {
                    continue;
                }
                let (nx, ny, nz) = (n.x + dx, n.y + dy, n.z + dz);
                if ny < min_y - 16 || ny > max_y + 16 {
                    continue;
                }
                let to_level = get_block_light(world, nx, ny, nz);
                if from_level - 1 <= to_level {
                    continue;
                }
                let to_props = if ny >= min_y && ny <= max_y {
                    let Some(st) = get_block(world, nx, ny, nz) else { continue };
                    state_light_props(st)
                } else {
                    // Void border section (`sy = -1` or `sy = n_sec`): open air opacity 1.
                    if world.chunk(ChunkPos::of_block(nx, nz)).is_none() {
                        continue;
                    }
                    0
                };
                let to_occ = (to_props >> 8) as u8;
                if (to_occ & to_bit) != 0 {
                    continue;
                }
                let opacity = ((to_props & 0x0F) as u8).max(1);
                let new_level = from_level.saturating_sub(opacity);
                if new_level > to_level {
                    set_block_light(world, nx, ny, nz, new_level);
                    self.dirty_chunks.insert(ChunkPos::of_block(nx, nz));
                    if new_level > 1 {
                        self.block_inc.push(QueueNode {
                            x: nx,
                            y: ny,
                            z: nz,
                            level: new_level,
                            dir_mask: ALL_DIRS & !(1u8 << opp),
                        });
                    }
                }
            }
        }
        self.block_inc.clear();
    }

    fn seed_sky_node<W: LightChunkAccess>(&mut self, world: &mut W, x: i32, y: i32, z: i32, min_y: i32, max_y: i32) {
        let cp = ChunkPos::of_block(x, z);
        let (lx, lz) = ((x & 15) as usize, (z & 15) as usize);
        let lowest_source_y = {
            let Some(c) = world.chunk_mut(cp) else { return };
            update_sky_light_sources(c, lx, y, lz);
            let raw = i32::from(c.sky_light_sources[(lz << 4) | lx]);
            if raw == c.min_y() - 1 {
                ChunkSkyLightSources::NEGATIVE_INFINITY
            } else {
                raw
            }
        };

        // 1. Remove direct sky-15 sources below `lowest_source_y` (`SkyLightEngine.removeSourcesBelow`).
        let void_min_y = min_y - 16;
        if lowest_source_y > void_min_y {
            let start_y = (lowest_source_y - 1).min(max_y);
            for cy in (void_min_y..=start_y).rev() {
                if get_sky_light(world, x, cy, z) != 15 {
                    break;
                }
                set_sky_light(world, x, cy, z, 0);
                self.dirty_chunks.insert(cp);
                let mask = if cy == lowest_source_y - 1 { ALL_DIRS } else { ALL_DIRS & !(1u8 << 5) };
                self.sky_dec.push(QueueNode { x, y: cy, z, level: 15, dir_mask: mask });
            }
        }

        // 2. Add direct sky-15 sources at and above `lowest_source_y` (`SkyLightEngine.addSourcesAbove`).
        let start_add = if lowest_source_y == ChunkSkyLightSources::NEGATIVE_INFINITY {
            void_min_y
        } else {
            lowest_source_y.max(min_y)
        };
        for cy in start_add..=max_y {
            if get_sky_light(world, x, cy, z) == 15 {
                break;
            }
            set_sky_light(world, x, cy, z, 15);
            self.dirty_chunks.insert(cp);
            self.sky_inc.push(QueueNode { x, y: cy, z, level: 15, dir_mask: ALL_DIRS & !(1u8 << 5) });
        }

        // 3. Check the edited node itself (`SkyLightEngine.checkNode`).
        if y >= lowest_source_y {
            self.sky_dec.push(QueueNode { x, y, z, level: 15, dir_mask: ALL_DIRS & !(1u8 << 5) });
            self.sky_inc.push(QueueNode { x, y, z, level: 15, dir_mask: ALL_DIRS & !(1u8 << 5) });
        } else {
            let old = get_sky_light(world, x, y, z);
            if old > 0 {
                set_sky_light(world, x, y, z, 0);
                self.dirty_chunks.insert(cp);
                self.sky_dec.push(QueueNode { x, y, z, level: old, dir_mask: ALL_DIRS });
            } else {
                self.sky_dec.push(QueueNode { x, y, z, level: 0, dir_mask: ALL_DIRS });
            }
        }
    }

    fn run_sky_decrease<W: LightChunkAccess>(&mut self, world: &mut W, min_y: i32, max_y: i32) {
        let mut head = 0usize;
        while head < self.sky_dec.len() {
            let n = self.sky_dec[head];
            head += 1;
            for (di, &(dx, dy, dz, _, _, opp)) in DIRS.iter().enumerate() {
                if (n.dir_mask & (1u8 << di)) == 0 {
                    continue;
                }
                let (nx, ny, nz) = (n.x + dx, n.y + dy, n.z + dz);
                if ny < min_y - 16 || ny > max_y + 16 {
                    continue;
                }
                let to_level = get_sky_light(world, nx, ny, nz);
                if to_level == 0 {
                    continue;
                }
                let is_direct_sky = is_direct_sky_source(world, nx, ny, nz);
                if !is_direct_sky && n.level > 0 && to_level <= n.level - 1 {
                    set_sky_light(world, nx, ny, nz, 0);
                    self.dirty_chunks.insert(ChunkPos::of_block(nx, nz));
                    self.sky_dec.push(QueueNode {
                        x: nx,
                        y: ny,
                        z: nz,
                        level: to_level,
                        dir_mask: ALL_DIRS & !(1u8 << opp),
                    });
                } else {
                    self.sky_inc.push(QueueNode {
                        x: nx,
                        y: ny,
                        z: nz,
                        level: to_level,
                        dir_mask: 1u8 << opp,
                    });
                }
            }
        }
        self.sky_dec.clear();
    }

    fn run_sky_increase<W: LightChunkAccess>(&mut self, world: &mut W, min_y: i32, max_y: i32) {
        let mut head = 0usize;
        while head < self.sky_inc.len() {
            let n = self.sky_inc[head];
            head += 1;
            if n.level <= 1 {
                continue;
            }
            let from_level = get_sky_light(world, n.x, n.y, n.z).max(n.level);
            if from_level <= 1 {
                continue;
            }
            let from_occ = get_block(world, n.x, n.y, n.z)
                .map_or(0, |st| (state_light_props(st) >> 8) as u8);
            for (di, &(dx, dy, dz, from_bit, to_bit, opp)) in DIRS.iter().enumerate() {
                if (n.dir_mask & (1u8 << di)) == 0 {
                    continue;
                }
                if (from_occ & from_bit) != 0 {
                    continue;
                }
                let (nx, ny, nz) = (n.x + dx, n.y + dy, n.z + dz);
                if ny < min_y - 16 || ny > max_y + 16 {
                    continue;
                }
                let to_level = get_sky_light(world, nx, ny, nz);
                let to_props = if ny >= min_y && ny <= max_y {
                    let Some(to_state) = get_block(world, nx, ny, nz) else { continue };
                    state_light_props(to_state)
                } else {
                    if world.chunk(ChunkPos::of_block(nx, nz)).is_none() {
                        continue;
                    }
                    0
                };
                let to_occ = (to_props >> 8) as u8;
                if (to_occ & to_bit) != 0 {
                    continue;
                }
                let raw_ab = (to_props & 0x0F) as u8;
                // Vanilla SkyLightEngine: direct downward propagation of sky 15 through opacity-0 blocks stays 15.
                let new_level = if di == 4 && from_level == 15 && raw_ab == 0 {
                    15
                } else {
                    from_level.saturating_sub(raw_ab.max(1))
                };
                if new_level > to_level {
                    set_sky_light(world, nx, ny, nz, new_level);
                    self.dirty_chunks.insert(ChunkPos::of_block(nx, nz));
                    if new_level > 1 {
                        self.sky_inc.push(QueueNode {
                            x: nx,
                            y: ny,
                            z: nz,
                            level: new_level,
                            dir_mask: ALL_DIRS & !(1u8 << opp),
                        });
                    }
                }
            }
        }
        self.sky_inc.clear();
    }
}

#[inline]
fn get_block<W: LightChunkAccess>(world: &W, x: i32, y: i32, z: i32) -> Option<u16> {
    let c = world.chunk(ChunkPos::of_block(x, z))?;
    if y < c.min_y() || y > c.max_y() {
        return None;
    }
    Some(c.get(x & 15, y, z & 15))
}

#[inline]
fn is_direct_sky_source<W: LightChunkAccess>(world: &mut W, x: i32, y: i32, z: i32) -> bool {
    let Some(c) = world.chunk_mut(ChunkPos::of_block(x, z)) else { return false };
    let sources = ensure_sky_light_sources(c);
    let raw = i32::from(sources[(((z & 15) as usize) << 4) | ((x & 15) as usize)]);
    if raw == c.min_y() - 1 {
        true
    } else {
        y >= raw
    }
}

#[inline]
pub fn get_block_light_from_chunk(c: &Chunk, x: i32, y: i32, z: i32) -> u8 {
    let min_y = c.min_y();
    let max_y = c.max_y();
    let i = idx((x & 15) as usize, (y & 15) as usize, (z & 15) as usize);
    let arr = if y < min_y {
        if y < min_y - 16 {
            return 0;
        }
        c.block_light_below.as_deref()
    } else if y > max_y {
        if y > max_y + 16 {
            return 0;
        }
        c.block_light_above.as_deref()
    } else {
        let si = ((y - min_y) >> 4) as usize;
        c.sections.get(si).and_then(|s| s.block_light.as_deref())
    };
    arr.map_or(0, |a| (a[i >> 1] >> ((i & 1) * 4)) & 15)
}

#[inline]
pub fn get_sky_light_from_chunk(c: &Chunk, x: i32, y: i32, z: i32) -> u8 {
    if !c.dim.has_skylight() {
        return 0;
    }
    let min_y = c.min_y();
    let max_y = c.max_y();
    let i = idx((x & 15) as usize, (y & 15) as usize, (z & 15) as usize);
    if y > max_y {
        if y > max_y + 16 {
            return 15;
        }
        return c.sky_light_above.as_deref().map_or(15, |a| (a[i >> 1] >> ((i & 1) * 4)) & 15);
    }
    if y < min_y {
        if y < min_y - 16 {
            return 0;
        }
        return c.sky_light_below.as_deref().map_or(0, |a| (a[i >> 1] >> ((i & 1) * 4)) & 15);
    }
    let si = ((y - min_y) >> 4) as usize;
    let Some(sec) = c.sections.get(si) else { return 0 };
    let Some(arr) = sec.sky.as_deref() else { return 0 };
    (arr[i >> 1] >> ((i & 1) * 4)) & 15
}

#[inline]
fn get_block_light<W: LightChunkAccess>(world: &W, x: i32, y: i32, z: i32) -> u8 {
    world.chunk(ChunkPos::of_block(x, z)).map_or(0, |c| get_block_light_from_chunk(c, x, y, z))
}

#[inline]
fn get_sky_light<W: LightChunkAccess>(world: &W, x: i32, y: i32, z: i32) -> u8 {
    world.chunk(ChunkPos::of_block(x, z)).map_or(0, |c| get_sky_light_from_chunk(c, x, y, z))
}

#[inline]
fn write_nibble(slot: &mut Option<Arc<[u8; 2048]>>, i: usize, val: u8, default_full: bool) {
    if val == 0 && slot.is_none() {
        return;
    }
    let arc = slot.get_or_insert_with(|| if default_full { full_sky_arc() } else { Arc::new([0u8; 2048]) });
    let arr = Arc::make_mut(arc);
    let byte = &mut arr[i >> 1];
    if (i & 1) == 0 {
        *byte = (*byte & 0xF0) | (val & 0x0F);
    } else {
        *byte = (*byte & 0x0F) | ((val & 0x0F) << 4);
    }
}

#[inline]
fn set_block_light<W: LightChunkAccess>(world: &mut W, x: i32, y: i32, z: i32, val: u8) {
    let Some(c) = world.chunk_mut(ChunkPos::of_block(x, z)) else { return };
    let min_y = c.min_y();
    let max_y = c.max_y();
    let i = idx((x & 15) as usize, (y & 15) as usize, (z & 15) as usize);
    if y < min_y {
        if y >= min_y - 16 {
            write_nibble(&mut c.block_light_below, i, val, false);
        }
    } else if y > max_y {
        if y <= max_y + 16 {
            write_nibble(&mut c.block_light_above, i, val, false);
        }
    } else {
        let si = ((y - min_y) >> 4) as usize;
        if let Some(sec) = c.sections.get_mut(si) {
            write_nibble(&mut sec.block_light, i, val, false);
        }
    }
}

#[inline]
fn set_sky_light<W: LightChunkAccess>(world: &mut W, x: i32, y: i32, z: i32, val: u8) {
    let Some(c) = world.chunk_mut(ChunkPos::of_block(x, z)) else { return };
    let min_y = c.min_y();
    let max_y = c.max_y();
    let i = idx((x & 15) as usize, (y & 15) as usize, (z & 15) as usize);
    if y < min_y {
        if y >= min_y - 16 {
            write_nibble(&mut c.sky_light_below, i, val, false);
        }
    } else if y > max_y {
        if y <= max_y + 16 {
            write_nibble(&mut c.sky_light_above, i, val, true);
        }
    } else {
        let si = ((y - min_y) >> 4) as usize;
        if let Some(sec) = c.sections.get_mut(si) {
            write_nibble(&mut sec.sky, i, val, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::{MAX_Y, MIN_Y};

    #[test]
    fn incremental_torch_place_and_break_updates_light_immediately_across_chunks() {
        rine_data::init();
        let blocks = &rine_data::get().blocks;
        let stone = blocks.default_state("minecraft:stone");
        let torch = blocks.default_state("minecraft:torch");
        let air = 0u16;

        let mut map: AHashMap<ChunkPos, Chunk> = AHashMap::new();
        for cx in 0..=1 {
            let mut c = Chunk::new(ChunkPos::new(cx, 0));
            // Solid floor at Y=60 and ceiling at Y=70 so interior Y=61..69 is dark.
            for z in 0..16 {
                for x in 0..16 {
                    c.set(x, 60, z, stone);
                    c.set(x, 70, z, stone);
                }
            }
            crate::light::light_chunk(&mut c);
            map.insert(c.pos, c);
        }

        let mut engine = LevelLightEngine::new();
        // Place torch on chunk border (15, 62, 8) -> emits 14, propagates into chunk (1, 0) at (16, 62, 8) as 13!
        map.get_mut(&ChunkPos::new(0, 0)).unwrap().set(15, 62, 8, torch);
        engine.check_block(15, 62, 8);
        let touched = engine.run_light_updates(&mut map, MIN_Y, MAX_Y, true);
        assert!(touched.contains(&ChunkPos::new(0, 0)));
        assert!(touched.contains(&ChunkPos::new(1, 0)));
        assert_eq!(get_block_light(&map, 15, 62, 8), 14);
        assert_eq!(get_block_light(&map, 16, 62, 8), 13);
        assert_eq!(get_block_light(&map, 20, 62, 8), 9);

        // Break torch -> light drops cleanly back to 0 in both chunks in the same tick!
        map.get_mut(&ChunkPos::new(0, 0)).unwrap().set(15, 62, 8, air);
        engine.check_block(15, 62, 8);
        let touched2 = engine.run_light_updates(&mut map, MIN_Y, MAX_Y, true);
        assert!(touched2.contains(&ChunkPos::new(0, 0)));
        assert!(touched2.contains(&ChunkPos::new(1, 0)));
        assert_eq!(get_block_light(&map, 15, 62, 8), 0);
        assert_eq!(get_block_light(&map, 16, 62, 8), 0);
        assert_eq!(get_block_light(&map, 20, 62, 8), 0);
    }

    #[test]
    fn incremental_sky_light_roof_place_and_break() {
        rine_data::init();
        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        let mut map: AHashMap<ChunkPos, Chunk> = AHashMap::new();
        let mut c = Chunk::new(ChunkPos::new(0, 0));
        for z in 0..16 {
            for x in 0..16 {
                c.set(x, 60, z, stone);
            }
        }
        crate::light::light_chunk(&mut c);
        map.insert(c.pos, c);
        assert_eq!(get_sky_light(&map, 8, 61, 8), 15);

        let mut engine = LevelLightEngine::new();
        // Place opaque block directly above at (8, 65, 8) -> skylight at (8, 64, 8) drops below 15.
        map.get_mut(&ChunkPos::new(0, 0)).unwrap().set(8, 65, 8, stone);
        engine.check_block(8, 65, 8);
        engine.run_light_updates(&mut map, MIN_Y, MAX_Y, true);
        assert_eq!(get_sky_light(&map, 8, 66, 8), 15);
        assert!(get_sky_light(&map, 8, 64, 8) <= 14, "roof must block direct skylight");

        // Break the roof -> direct skylight 15 restores immediately!
        map.get_mut(&ChunkPos::new(0, 0)).unwrap().set(8, 65, 8, 0);
        engine.check_block(8, 65, 8);
        engine.run_light_updates(&mut map, MIN_Y, MAX_Y, true);
        assert_eq!(get_sky_light(&map, 8, 64, 8), 15);
        assert_eq!(get_sky_light(&map, 8, 61, 8), 15);
    }

    #[test]
    fn void_sky_light_sections_populate_and_update_below_min_y() {
        rine_data::init();
        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        let mut map: AHashMap<ChunkPos, Chunk> = AHashMap::new();
        let mut c = Chunk::new(ChunkPos::new(0, 0));
        // Leave column (8, 8) open to the void while covering the rest of Y=-64 with stone.
        for z in 0..16 {
            for x in 0..16 {
                if x != 8 || z != 8 {
                    c.set(x, MIN_Y, z, stone);
                }
            }
        }
        crate::light::light_chunk(&mut c);
        assert!(c.sky_light_above.is_some());
        assert!(c.sky_light_below.is_some());
        assert_eq!(get_sky_light_from_chunk(&c, 8, MIN_Y - 1, 8), 15);
        assert_eq!(get_sky_light_from_chunk(&c, 8, MIN_Y - 16, 8), 15);
        assert_eq!(get_sky_light_from_chunk(&c, 9, MIN_Y - 1, 8), 14);
        map.insert(c.pos, c);

        // Plugging the hole at (8, MIN_Y, 8) removes direct sky 15 from the void section below.
        let mut engine = LevelLightEngine::new();
        map.get_mut(&ChunkPos::new(0, 0)).unwrap().set(8, MIN_Y, 8, stone);
        engine.check_block(8, MIN_Y, 8);
        engine.run_light_updates(&mut map, MIN_Y, MAX_Y, true);
        assert_eq!(get_sky_light(&map, 8, MIN_Y - 1, 8), 0);
        assert_eq!(get_sky_light(&map, 8, MIN_Y - 16, 8), 0);
    }
}
