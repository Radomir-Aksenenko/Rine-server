//! `Heightmap.Types` (vanilla 26.3, predicates checked against the server jar bytecode) and the
//! `Heightmap.update` / `primeHeightmaps` semantics the decoration needs.
//!
//! Which types a block write updates depends on the chunk's persisted status (`ProtoChunk.setBlockState`
//! uses `getPersistedStatus().heightmapsAfter()`): `ChunkStatus.BIOMES` (persisted while the terrain
//! task runs, so carver writes) maintains only the two `*_WG` types, and `ChunkStatus.TERRAIN` onward
//! maintains the four final types. The final types are primed at the end of the terrain task
//! (`ChunkStatusTasks.buildTerrain`), so during FEATURES they are exact for the current blocks. The `*_WG`
//! types are never touched after terrain: during decoration they hold the terrain-end values, which is
//! why `WORLD_SURFACE_WG`/`OCEAN_FLOOR_WG` placements see the pre-decoration surface.

use std::sync::Arc;

use super::region::Tags;

/// The six `Heightmap.Types`. Discriminants are the bit positions of `Tags::opaque` masks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    WorldSurfaceWg = 0,
    OceanFloorWg = 1,
    WorldSurface = 2,
    OceanFloor = 3,
    MotionBlocking = 4,
    MotionBlockingNoLeaves = 5,
}

/// `ChunkStatus.FINAL_HEIGHTMAPS` (the non-`WG` types), in region table order.
pub const FINAL: [Kind; 4] = [Kind::WorldSurface, Kind::OceanFloor, Kind::MotionBlocking, Kind::MotionBlockingNoLeaves];

/// Terrain-end heights of the worldgen types, `[WORLD_SURFACE_WG, OCEAN_FLOOR_WG]`, 256 columns each,
/// absolute first-available heights (`getFirstAvailable`), column `(z & 15) * 16 + (x & 15)`.
pub type WgHeights = [Vec<i32>; 2];

impl Kind {
    /// Parses a `Heightmap.Types` name as written in the placement JSON.
    pub fn from_name(name: &str) -> Result<Kind, String> {
        Ok(match name {
            "WORLD_SURFACE_WG" => Kind::WorldSurfaceWg,
            "OCEAN_FLOOR_WG" => Kind::OceanFloorWg,
            "WORLD_SURFACE" => Kind::WorldSurface,
            "OCEAN_FLOOR" => Kind::OceanFloor,
            "MOTION_BLOCKING" => Kind::MotionBlocking,
            "MOTION_BLOCKING_NO_LEAVES" => Kind::MotionBlockingNoLeaves,
            other => return Err(format!("unsupported heightmap {other}")),
        })
    }

    /// Mask bit of this type in `Tags::opaque`.
    #[inline]
    pub fn bit(self) -> u8 {
        1 << (self as u8)
    }

    /// Index among the four final types, if this is one.
    #[inline]
    pub fn final_index(self) -> Option<usize> {
        match self {
            Kind::WorldSurface => Some(0),
            Kind::OceanFloor => Some(1),
            Kind::MotionBlocking => Some(2),
            Kind::MotionBlockingNoLeaves => Some(3),
            Kind::WorldSurfaceWg | Kind::OceanFloorWg => None,
        }
    }
}

/// Predicate masks per palette state: bit `Kind::bit()` set when the state is `isOpaque` for that type.
/// `NOT_AIR` for the surface types, `BLOCKS_MOTION_IN_HEIGHTMAP` tag (`is`) for the ocean floor, and
/// tag-or-fluid for the motion-blocking types (`!getFluidState().isEmpty()`).
pub fn opaque_masks(air: &[bool], fluid_nonempty: &[bool], motion: &[bool], motion_no_leaves: &[bool]) -> Vec<u8> {
    (0..air.len())
        .map(|i| {
            let mut m = 0u8;
            if !air[i] {
                m |= Kind::WorldSurfaceWg.bit() | Kind::WorldSurface.bit();
            }
            if motion[i] {
                m |= Kind::OceanFloorWg.bit() | Kind::OceanFloor.bit() | Kind::MotionBlocking.bit();
            }
            if motion[i] || fluid_nonempty[i] {
                m |= Kind::MotionBlocking.bit();
            }
            if motion_no_leaves[i] || fluid_nonempty[i] {
                m |= Kind::MotionBlockingNoLeaves.bit();
            }
            m
        })
        .collect()
}

/// `Heightmap.primeHeightmaps` for one column: the first-available height above the topmost opaque block,
/// or `min_y` when no block is opaque. `blocks` is one chunk's block array, `(rel_y * 16 + z) * 16 + x`.
pub fn prime_column(blocks: &[u16], tags: &Tags, kind: Kind, min_y: i32, height: i32, col: usize) -> i32 {
    let (z, x) = (col / 16, col % 16);
    for rel in (0..height as usize).rev() {
        if tags.is_opaque(blocks[(rel * 16 + z) * 16 + x], kind) {
            return min_y + rel as i32 + 1;
        }
    }
    min_y
}

/// Worldgen heights of one chunk from its blocks (done once, on the terrain-end blocks).
pub fn wg_heights(blocks: &[u16], tags: &Tags, min_y: i32, height: i32) -> WgHeights {
    let surface = (0..256).map(|c| prime_column(blocks, tags, Kind::WorldSurfaceWg, min_y, height, c)).collect();
    let ocean = (0..256).map(|c| prime_column(blocks, tags, Kind::OceanFloorWg, min_y, height, c)).collect();
    [surface, ocean]
}

#[inline]
fn layer_all_zero(layer: &[u16]) -> bool {
    let mut acc = 0u16;
    for chunk in layer.chunks_exact(8) {
        acc |= chunk[0] | chunk[1] | chunk[2] | chunk[3] | chunk[4] | chunk[5] | chunk[6] | chunk[7];
    }
    for &b in layer.chunks_exact(8).remainder() {
        acc |= b;
    }
    acc == 0
}

#[inline]
pub(crate) fn wg_ocean_floor_max(wg: &[i32; 512]) -> i32 {
    wg[256..512].iter().copied().max().unwrap_or(i32::MIN)
}

/// Primes both worldgen heightmaps (`wg_heights`) and all four `FINAL` heightmaps in a single top-down pass.
pub(crate) fn prime_proto_heights_packed(blocks: &[u16], tags: &Tags, min_y: i32, height: i32) -> (Arc<[i32; 512]>, Box<[i32; 1024]>) {
    let (wg, finals, _) = prime_proto_heights_packed_from(blocks, tags, min_y, height, height as usize);
    (wg, finals)
}

pub(crate) fn prime_proto_heights_packed_from(
    blocks: &[u16],
    tags: &Tags,
    min_y: i32,
    height: i32,
    start_rel_exclusive: usize,
) -> (Arc<[i32; 512]>, Box<[i32; 1024]>, i32) {
    let mut wg = [min_y; 512];
    let mut finals = Box::new([min_y; 1024]);
    let mut done = [0u8; 256];
    let mut active: [u8; 256] = std::array::from_fn(|i| i as u8);
    let mut active_len = 256usize;
    let air_opaque = tags.opaque_mask(0);
    let start = if air_opaque == 0 {
        start_rel_exclusive.min(height as usize)
    } else {
        height as usize
    };
    let mut max_ocean = min_y;
    let mut seen_ocean = false;

    for rel in (0..start).rev() {
        let layer = &blocks[rel * 256..(rel + 1) * 256];
        if air_opaque == 0 && layer_all_zero(layer) {
            continue;
        }
        let y1 = min_y + rel as i32 + 1;
        let mut k = 0usize;
        while k < active_len {
            let col = active[k] as usize;
            let new_bits = tags.opaque_mask(layer[col]) & !done[col] & 0x3F;
            if new_bits != 0 {
                if new_bits & 1 != 0 {
                    wg[col] = y1;
                }
                if new_bits & 2 != 0 {
                    wg[256 + col] = y1;
                    if !seen_ocean {
                        max_ocean = y1;
                        seen_ocean = true;
                    }
                }
                if new_bits & 4 != 0 {
                    finals[col] = y1;
                }
                if new_bits & 8 != 0 {
                    finals[256 + col] = y1;
                }
                if new_bits & 16 != 0 {
                    finals[512 + col] = y1;
                }
                if new_bits & 32 != 0 {
                    finals[768 + col] = y1;
                }
                done[col] |= new_bits;
                if done[col] == 0x3F {
                    active_len -= 1;
                    active[k] = active[active_len];
                    continue;
                }
            }
            k += 1;
        }
        if active_len == 0 {
            break;
        }
    }

    (Arc::new(wg), finals, max_ocean)
}

/// Primes both worldgen heightmaps (`wg`) and all four `FINAL` heightmaps from column-major `col_blocks`
/// (`col * h + rel`) using `heights` (`x * 16 + z`) as upper bound.
pub(crate) fn prime_proto_heights_col_major(
    col_blocks: &[u16],
    heights: &[i32; 256],
    tags: &Tags,
    min_y: i32,
    height: i32,
) -> (Arc<[i32; 512]>, Box<[i32; 1024]>, i32) {
    let mut wg = [min_y; 512];
    let mut finals = Box::new([min_y; 1024]);
    let h = height as usize;
    let air_opaque = tags.opaque_mask(0);
    let mut max_ocean = min_y;

    for z in 0..16usize {
        for x in 0..16usize {
            let col = z * 16 + x;
            let start_rel = if air_opaque == 0 {
                (heights[x * 16 + z] - min_y).clamp(0, height) as usize
            } else {
                h
            };
            let slice = &col_blocks[col * h..col * h + start_rel];
            let mut done = 0u8;
            for rel in (0..start_rel).rev() {
                let new_bits = tags.opaque_mask(slice[rel]) & !done & 0x3F;
                if new_bits != 0 {
                    let y1 = min_y + rel as i32 + 1;
                    if new_bits & 1 != 0 {
                        wg[col] = y1;
                    }
                    if new_bits & 2 != 0 {
                        wg[256 + col] = y1;
                        if y1 > max_ocean {
                            max_ocean = y1;
                        }
                    }
                    if new_bits & 4 != 0 {
                        finals[col] = y1;
                    }
                    if new_bits & 8 != 0 {
                        finals[256 + col] = y1;
                    }
                    if new_bits & 16 != 0 {
                        finals[512 + col] = y1;
                    }
                    if new_bits & 32 != 0 {
                        finals[768 + col] = y1;
                    }
                    done |= new_bits;
                    if done == 0x3F {
                        break;
                    }
                }
            }
        }
    }

    (Arc::new(wg), finals, max_ocean)
}

/// Primes the four `FINAL` heightmaps in a single top-down pass.
pub(crate) fn prime_final_heights(blocks: &[u16], tags: &Tags, min_y: i32, height: i32) -> Box<[i32; 1024]> {
    let mut finals = Box::new([min_y; 1024]);
    let mut done = [0u8; 256];
    let mut active: [u8; 256] = std::array::from_fn(|i| i as u8);
    let mut active_len = 256usize;
    let air_opaque = tags.opaque_mask(0);

    for rel in (0..height as usize).rev() {
        let layer = &blocks[rel * 256..(rel + 1) * 256];
        if air_opaque == 0 && layer_all_zero(layer) {
            continue;
        }
        let y1 = min_y + rel as i32 + 1;
        let mut k = 0usize;
        while k < active_len {
            let col = active[k] as usize;
            let new_bits = tags.opaque_mask(layer[col]) & !done[col] & 0x3C;
            if new_bits != 0 {
                if new_bits & 4 != 0 {
                    finals[col] = y1;
                }
                if new_bits & 8 != 0 {
                    finals[256 + col] = y1;
                }
                if new_bits & 16 != 0 {
                    finals[512 + col] = y1;
                }
                if new_bits & 32 != 0 {
                    finals[768 + col] = y1;
                }
                done[col] |= new_bits;
                if done[col] == 0x3C {
                    active_len -= 1;
                    active[k] = active[active_len];
                    continue;
                }
            }
            k += 1;
        }
        if active_len == 0 {
            break;
        }
    }
    finals
}

/// Primes both worldgen heightmaps (`wg_heights`) and all four `FINAL` heightmaps in a single top-down pass.
pub fn prime_proto_heights(blocks: &[u16], tags: &Tags, min_y: i32, height: i32) -> (WgHeights, Vec<i32>) {
    let (wg, finals) = prime_proto_heights_packed(blocks, tags, min_y, height);
    ([wg[..256].to_vec(), wg[256..512].to_vec()], finals.to_vec())
}

/// Scans downward from `y - 1` to `min_y` after removing the top block for `kind`.
#[inline]
pub(crate) fn update_column_down(column: &[u16], tags: &Tags, kind: Kind, min_y: i32, x: usize, y: i32, z: usize) -> i32 {
    for yy in (min_y..y).rev() {
        let rel = (yy - min_y) as usize;
        if tags.is_opaque(column[(rel * 16 + z) * 16 + x], kind) {
            return yy + 1;
        }
    }
    min_y
}

/// `Heightmap.update` for one final-type column after the block at `y` became `blk`. `column` holds the
/// chunk's blocks; `first` is the current first-available height. Returns the new height.
pub fn update_column(column: &[u16], tags: &Tags, kind: Kind, min_y: i32, first: i32, x: usize, y: i32, z: usize, blk: u16) -> i32 {
    if y <= first - 2 {
        return first;
    }
    if tags.is_opaque(blk, kind) {
        if y >= first {
            return y + 1;
        }
    } else if first - 1 == y {
        return update_column_down(column, tags, kind, min_y, x, y, z);
    }
    first
}
