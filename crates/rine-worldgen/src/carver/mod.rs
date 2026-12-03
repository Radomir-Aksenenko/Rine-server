//! Phase 4: the overworld carvers (`ChunkGenerator.applyCarvers` of vanilla 26.3, i.e.
//! `NoiseBasedChunkGenerator.generateCarvers` + `applyCarvingMask`).
//!
//! Two parts, as in vanilla:
//! 1. `carve`: for every source chunk within 8 chunks, each configured carver of its biome (`cave`,
//!    `cave_extra_underground`, `canyon`) draws from a random seeded by the world seed, the source chunk
//!    and the carver index, and sets bits of the `CarvingMask`. No block is touched.
//! 2. `apply_mask`: the bits are walked in mask order (`CarvingMask.visit`), and each carved block takes
//!    the aquifer's substance (air, water or lava) unless it is bedrock. Dirt under a carved grass or
//!    mycelium column becomes the surface top material (`topMaterial`).
//!
//! The blocks are changed in place, and the WORLD_SURFACE_WG heights are updated as `ProtoChunk.setBlockState`
//! does, because the top material reads them.

pub mod carvers;
pub mod mask;

use std::cell::RefCell;

use crate::overworld::aquifer::Aquifer;
use crate::overworld::blocks::{Blk, AIR};
use crate::overworld::{top_material, BiomeMap, Overworld, Samplers};
use crate::random::{Legacy, Rng};

pub use mask::CarvingMask;

use carvers::{Carver, Env, CANYON, CAVE, CAVE_EXTRA_UNDERGROUND, NETHER_CAVE};

thread_local! {
    static CARVING_MASK_POOL: RefCell<Vec<CarvingMask>> = const { RefCell::new(Vec::new()) };
}

/// Nether carver list (`Carvers.NETHER_CAVE`), shared by all 5 vanilla Nether biomes.
pub fn nether_carvers() -> &'static [Carver] {
    static LIST: [Carver; 1] = [Carver::Cave(&NETHER_CAVE)];
    &LIST
}

/// Runs `Carvers.NETHER_CAVE` (`NoiseBasedChunkGenerator.generateCarvers`) for Nether chunk `(cx, cz)`,
/// writing carved cells into `mask` (which should span `min_y = 1`, `max_y = 120` for Nether `0..128`).
pub fn carve_nether_into(seed: i64, cx: i32, cz: i32, mask: &mut CarvingMask) {
    let env = Env { cx, cz, min_gen_y: 0, gen_depth: 128 };
    // `random.setLargeFeatureSeed(seed + 0, sourcePos.x(), sourcePos.z())`.
    let mut seed_rng = Legacy::new(seed);
    let x_scale = seed_rng.next_long();
    let z_scale = seed_rng.next_long();
    let mut rng = Legacy::new(0);
    let carver = Carver::Cave(&NETHER_CAVE);
    for dx in -8..=8 {
        let sx = cx + dx;
        for dz in -8..=8 {
            let sz = cz + dz;
            rng.set_seed(((sx as i64).wrapping_mul(x_scale)) ^ ((sz as i64).wrapping_mul(z_scale)) ^ seed);
            if carver.is_start_chunk(&mut rng) {
                carver.carve(&env, &mut rng, (sx, sz), mask);
            }
        }
    }
}

/// Runs `Carvers.NETHER_CAVE` using a pooled `CarvingMask` and invokes `f` if any blocks were carved.
pub fn with_nether_carving_mask<F: FnOnce(&CarvingMask)>(seed: i64, cx: i32, cz: i32, f: F) {
    // Nether: min_gen_y = 0, gen_depth = 128, protectedBlocksOnTop = 7 -> min_y = 1, max_y = 120.
    let mut mask = CARVING_MASK_POOL
        .try_with(|p| p.borrow_mut().pop())
        .ok()
        .flatten()
        .unwrap_or_else(|| CarvingMask::new(1, 120));
    mask.reset(1, 120);
    carve_nether_into(seed, cx, cz, &mut mask);
    if !mask.is_empty() {
        f(&mask);
    }
    let _ = CARVING_MASK_POOL.try_with(|p| {
        let mut p = p.borrow_mut();
        if p.len() < 4 {
            p.push(mask);
        }
    });
}

fn same_carver(a: &Carver, b: &Carver) -> bool {
    match (a, b) {
        (Carver::Cave(x), Carver::Cave(y)) => std::ptr::eq(*x, *y),
        (Carver::Canyon(x), Carver::Canyon(y)) => std::ptr::eq(*x, *y),
        _ => false,
    }
}

/// `Heightmap.Types.WORLD_SURFACE_WG` update for one block change (`Heightmap.update` with the NOT_AIR
/// predicate). `heights` holds the first available y (highest block + 1) per column, `x * 16 + z`.
#[inline]
fn update_world_surface(blocks: &[u16], heights: &mut [i32; 256], min_y: i32, h: usize, x: i32, y: i32, z: i32, state: Blk) {
    let col = (x * 16 + z) as usize;
    let first = heights[col];
    if y <= first - 2 {
        return;
    }
    if state != AIR {
        if y >= first {
            heights[col] = y + 1;
        }
    } else if first - 1 == y {
        let col_base = (z * 16 + x) as usize * h;
        let mut yy = y - 1;
        while yy >= min_y {
            if blocks[col_base + (yy - min_y) as usize] != AIR.0 {
                heights[col] = yy + 1;
                return;
            }
            yy -= 1;
        }
        heights[col] = min_y;
    }
}

/// `ProtoChunk.setBlockState` for the carver step: writes the block, then updates the heightmap.
#[inline]
fn set_block(blocks: &mut [u16], heights: &mut [i32; 256], min_y: i32, h: usize, x: i32, y: i32, z: i32, state: Blk) {
    let col_base = (z * 16 + x) as usize * h;
    blocks[col_base + (y - min_y) as usize] = state.0;
    update_world_surface(blocks, heights, min_y, h, x, y, z, state);
}

/// Resolved carver configuration for a dimension/world.
pub enum CarverMode {
    /// No biomes in this dimension have carvers (e.g. The End).
    None,
    /// Every biome shares the exact same carver list (Overworld, Nether): O(1) without biome lookups.
    Uniform {
        carvers: Vec<Carver>,
        seeds: Vec<(i64, i64, i64)>,
    },
    /// Per-biome carver lists (custom dimensions): exact `NoiseBasedChunkGenerator.getBiomeGenerationSettingsForCarver`.
    PerBiome {
        biome_carvers: Vec<Vec<usize>>,
        carvers: Vec<Carver>,
        seeds: Vec<(i64, i64, i64)>,
    },
}

fn carver_by_name(name: &str) -> Option<Carver> {
    let short = name.strip_prefix("minecraft:").unwrap_or(name);
    match short {
        "cave" => Some(Carver::Cave(&CAVE)),
        "cave_extra_underground" => Some(Carver::Cave(&CAVE_EXTRA_UNDERGROUND)),
        "canyon" => Some(Carver::Canyon(&CANYON)),
        "nether_cave" => Some(Carver::Cave(&NETHER_CAVE)),
        _ => None,
    }
}

fn make_carver_seeds(seed: i64, count: usize) -> Vec<(i64, i64, i64)> {
    let mut carver_rng = Legacy::new(0);
    (0..count)
        .map(|index| {
            let feature_seed = seed.wrapping_add(index as i64);
            carver_rng.set_seed(feature_seed);
            let x_scale = carver_rng.next_long();
            let z_scale = carver_rng.next_long();
            (feature_seed, x_scale, z_scale)
        })
        .collect()
}

/// Builds a [`CarverMode`] from per-biome configured carver names (matching `Biome.carvers` order).
pub fn build_carver_mode(seed: i64, biome_carver_names: &[Vec<String>]) -> CarverMode {
    let resolved: Vec<Vec<Carver>> = biome_carver_names
        .iter()
        .map(|list| list.iter().filter_map(|n| carver_by_name(n)).collect())
        .collect();
    if resolved.iter().all(Vec::is_empty) {
        return CarverMode::None;
    }
    let first = &resolved[0];
    let uniform = resolved
        .iter()
        .all(|l| l.len() == first.len() && l.iter().zip(first).all(|(a, b)| same_carver(a, b)));
    if uniform {
        let seeds = make_carver_seeds(seed, first.len());
        return CarverMode::Uniform { carvers: first.clone(), seeds };
    }
    let mut unique: Vec<Carver> = Vec::new();
    let mut biome_carvers = Vec::with_capacity(resolved.len());
    let mut max_len = 0usize;
    for list in &resolved {
        max_len = max_len.max(list.len());
        let mut idxs = Vec::with_capacity(list.len());
        for c in list {
            let id = match unique.iter().position(|u| same_carver(u, c)) {
                Some(i) => i,
                None => {
                    unique.push(*c);
                    unique.len() - 1
                }
            };
            idxs.push(id);
        }
        biome_carvers.push(idxs);
    }
    let seeds = make_carver_seeds(seed, max_len);
    CarverMode::PerBiome { biome_carvers, carvers: unique, seeds }
}

/// `NoiseBasedChunkGenerator.generateCarvers` + `applyCarvingMask` for chunk `(cx, cz)`. `blocks` and
/// `heights` are the surface-stage result and are updated in place. Returns the carving mask.
#[allow(clippy::too_many_arguments)]
fn apply_carvers_into<'a>(
    o: &'a Overworld,
    aquifer: &mut Aquifer<'a>,
    samplers: &mut Samplers<'a>,
    prelim: &mut Option<Vec<f32>>,
    cx: i32,
    cz: i32,
    blocks: &mut [u16],
    heights: &mut [i32; 256],
    biomes: &BiomeMap<'a>,
    mask: &mut CarvingMask,
) {
    let min_gen_y = o.noise_min_y();
    let gen_depth = o.noise_height();
    let env = Env { cx, cz, min_gen_y, gen_depth };
    let mut rng = Legacy::new(0);

    match o.carver_mode() {
        CarverMode::None => return,
        CarverMode::Uniform { carvers, seeds } => {
            for dx in -8..=8 {
                let sx = cx + dx;
                for dz in -8..=8 {
                    let sz = cz + dz;
                    for (carver, &(feature_seed, x_scale, z_scale)) in carvers.iter().zip(seeds.iter()) {
                        // random.setLargeFeatureSeed(seed + index, sourcePos.x(), sourcePos.z())
                        rng.set_seed(((sx as i64).wrapping_mul(x_scale)) ^ ((sz as i64).wrapping_mul(z_scale)) ^ feature_seed);
                        if carver.is_start_chunk(&mut rng) {
                            carver.carve(&env, &mut rng, (sx, sz), mask);
                        }
                    }
                }
            }
        }
        CarverMode::PerBiome { biome_carvers, carvers, seeds } => {
            for dx in -8..=8 {
                let sx = cx + dx;
                for dz in -8..=8 {
                    let sz = cz + dz;
                    let bi = o.noise_biome_id(sx << 2, 0, sz << 2) as usize;
                    let list = &biome_carvers[bi];
                    for (index, &cid) in list.iter().enumerate() {
                        let (feature_seed, x_scale, z_scale) = seeds[index];
                        rng.set_seed(((sx as i64).wrapping_mul(x_scale)) ^ ((sz as i64).wrapping_mul(z_scale)) ^ feature_seed);
                        let carver = &carvers[cid];
                        if carver.is_start_chunk(&mut rng) {
                            carver.carve(&env, &mut rng, (sx, sz), mask);
                        }
                    }
                }
            }
        }
    }

    if !mask.is_empty() {
        apply_mask(o, aquifer, samplers, prelim, cx, cz, blocks, heights, biomes, mask);
    }
}

/// `NoiseBasedChunkGenerator.generateCarvers` + `applyCarvingMask` for chunk `(cx, cz)`. `blocks` and
/// `heights` are the surface-stage result and are updated in place. Returns the carving mask.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_carvers<'a>(
    o: &'a Overworld,
    aquifer: &mut Aquifer<'a>,
    samplers: &mut Samplers<'a>,
    prelim: &mut Option<Vec<f32>>,
    cx: i32,
    cz: i32,
    blocks: &mut [u16],
    heights: &mut [i32; 256],
    biomes: &BiomeMap<'a>,
) -> CarvingMask {
    let min_gen_y = o.noise_min_y();
    let gen_depth = o.noise_height();
    // `new CarvingMask(minGenY + 1, maxY)`, maxY = minGenY + genDepth - 1 - 7 (protected blocks on top).
    let mut mask = CarvingMask::new(min_gen_y + 1, min_gen_y + gen_depth - 1 - 7);
    apply_carvers_into(o, aquifer, samplers, prelim, cx, cz, blocks, heights, biomes, &mut mask);
    mask
}

/// Same as `apply_carvers`, pooling the `CarvingMask` allocation when the caller discards it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_carvers_discard_mask<'a>(
    o: &'a Overworld,
    aquifer: &mut Aquifer<'a>,
    samplers: &mut Samplers<'a>,
    prelim: &mut Option<Vec<f32>>,
    cx: i32,
    cz: i32,
    blocks: &mut [u16],
    heights: &mut [i32; 256],
    biomes: &BiomeMap<'a>,
) {
    if matches!(o.carver_mode(), CarverMode::None) {
        return;
    }
    let min_y = o.noise_min_y() + 1;
    let max_y = o.noise_min_y() + o.noise_height() - 1 - 7;
    let mut mask = CARVING_MASK_POOL
        .try_with(|p| p.borrow_mut().pop())
        .ok()
        .flatten()
        .unwrap_or_else(|| CarvingMask::new(min_y, max_y));
    mask.reset(min_y, max_y);
    apply_carvers_into(o, aquifer, samplers, prelim, cx, cz, blocks, heights, biomes, &mut mask);
    let _ = CARVING_MASK_POOL.try_with(|p| {
        let mut p = p.borrow_mut();
        if p.len() < 4 {
            p.push(mask);
        }
    });
}

const FLAG_BEDROCK: u8 = 1;
const FLAG_GRASS_OR_MYCELIUM: u8 = 2;
const FLAG_DIRT: u8 = 4;
const FLAG_FLUID: u8 = 8;

/// `applyCarvingMask`, reusing the chunk's `Aquifer`, `Samplers`, and `prelim` surface cache.
#[allow(clippy::too_many_arguments)]
fn apply_mask<'a>(
    o: &'a Overworld,
    aquifer: &mut Aquifer<'a>,
    samplers: &mut Samplers<'a>,
    prelim: &mut Option<Vec<f32>>,
    cx: i32,
    cz: i32,
    blocks: &mut [u16],
    heights: &mut [i32; 256],
    biomes: &BiomeMap<'a>,
    mask: &CarvingMask,
) {
    let min_y = o.min_y();
    let h = o.height() as usize;
    let flags = o.carver_flags();

    mask.visit(|x, z, bottom_y, top_y| {
        let mut has_grass = false;
        let world_x = cx * 16 + x;
        let world_z = cz * 16 + z;
        let col_base = (z * 16 + x) as usize * h;
        let mut world_y = top_y;
        while world_y >= bottom_y {
            let state = blocks[col_base + (world_y - min_y) as usize];
            let f = flags[state as usize];
            if (f & FLAG_BEDROCK) == 0 {
                if (f & FLAG_GRASS_OR_MYCELIUM) != 0 {
                    has_grass = true;
                }
                if let Some(new_state) = aquifer.compute_substance(o, samplers, world_x, world_y, world_z, 0.0) {
                    set_block(blocks, heights, min_y, h, x, world_y, z, new_state);
                    if has_grass {
                        let below = world_y - 1;
                        let under = blocks[col_base + (below - min_y) as usize];
                        if (flags[under as usize] & FLAG_DIRT) != 0 {
                            let under_fluid = (flags[new_state.0 as usize] & FLAG_FLUID) != 0;
                            if let Some(top) = top_material(o, samplers, biomes, cx, cz, blocks, heights, prelim, world_x, below, world_z, under_fluid) {
                                set_block(blocks, heights, min_y, h, x, below, z, top);
                            }
                        }
                    }
                }
            }
            world_y -= 1;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nether_cave_carver_carves_tunnels() {
        assert_eq!(nether_carvers().len(), 1);
        let mut carved_blocks = 0usize;
        let mut mask = CarvingMask::new(1, 120);
        for cx in 0..8 {
            for cz in 0..8 {
                mask.reset(1, 120);
                carve_nether_into(12345, cx, cz, &mut mask);
                mask.visit(|_x, _z, bottom_y, top_y| {
                    assert!(bottom_y >= 1 && top_y <= 120);
                    carved_blocks += (top_y - bottom_y + 1) as usize;
                });
            }
        }
        assert!(carved_blocks > 1000, "expected nether_cave to carve significant tunnels, got {carved_blocks}");

        // Determinism check.
        let mut m1 = CarvingMask::new(1, 120);
        let mut m2 = CarvingMask::new(1, 120);
        carve_nether_into(987654, 2, -3, &mut m1);
        carve_nether_into(987654, 2, -3, &mut m2);
        let mut v1 = Vec::new();
        let mut v2 = Vec::new();
        m1.visit(|x, z, b, t| v1.push((x, z, b, t)));
        m2.visit(|x, z, b, t| v2.push((x, z, b, t)));
        assert_eq!(v1, v2);
    }
}
