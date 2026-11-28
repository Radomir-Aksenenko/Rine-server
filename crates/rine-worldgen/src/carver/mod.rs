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
use std::sync::OnceLock;

use crate::overworld::aquifer::Aquifer;
use crate::overworld::blocks::{Blk, AIR};
use crate::overworld::{top_material, BiomeMap, Overworld, Samplers};
use crate::random::Legacy;

pub use mask::CarvingMask;

use carvers::{Carver, Env, CANYON, CAVE, CAVE_EXTRA_UNDERGROUND};

thread_local! {
    static CARVING_MASK_POOL: RefCell<Vec<CarvingMask>> = const { RefCell::new(Vec::new()) };
}

/// `overworld_carvers.txt`: carvers of every overworld biome, bundled from the 26.3 biome json.
const CARVERS_TXT: &str = include_str!("../../assets/worldgen/overworld_carvers.txt");

/// Carver list shared by every overworld biome. The bundled table has one list for all biomes (checked
/// here): then the list does not depend on the source biome, and the biome lookups of `generateCarvers`
/// are not needed. A table with different lists panics, since the per-source biome lookup is not ported.
pub(crate) fn overworld_carvers() -> &'static [Carver] {
    static LIST: OnceLock<Vec<Carver>> = OnceLock::new();
    LIST.get_or_init(|| {
        let mut common: Option<Vec<Carver>> = None;
        for line in CARVERS_TXT.lines().filter(|l| !l.starts_with('#')) {
            let mut parts = line.split(' ');
            let _biome = parts.next().expect("biome name");
            let list = parts.next().unwrap_or("");
            let carvers: Vec<Carver> = list
                .split(',')
                .filter(|s| !s.is_empty())
                .map(|name| match name {
                    "cave" => Carver::Cave(&CAVE),
                    "cave_extra_underground" => Carver::Cave(&CAVE_EXTRA_UNDERGROUND),
                    "canyon" => Carver::Canyon(&CANYON),
                    other => panic!("carver {other} is not ported"),
                })
                .collect();
            match &common {
                None => common = Some(carvers),
                Some(first) => assert!(
                    first.len() == carvers.len() && first.iter().zip(&carvers).all(|(a, b)| same_carver(a, b)),
                    "overworld biomes have different carver lists; per-source biome lookup is required"
                ),
            }
        }
        common.expect("overworld carver table")
    })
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
    let min_gen_y = o.min_y();
    let gen_depth = o.height();
    let env = Env { cx, cz, min_gen_y, gen_depth };
    let carvers = overworld_carvers();
    let carver_seeds = o.carver_seeds();
    let mut rng = Legacy::new(0);

    for dx in -8..=8 {
        let sx = cx + dx;
        for dz in -8..=8 {
            let sz = cz + dz;
            for (carver, &(feature_seed, x_scale, z_scale)) in carvers.iter().zip(carver_seeds.iter()) {
                // random.setLargeFeatureSeed(seed + index, sourcePos.x(), sourcePos.z())
                rng.set_seed(((sx as i64).wrapping_mul(x_scale)) ^ ((sz as i64).wrapping_mul(z_scale)) ^ feature_seed);
                if carver.is_start_chunk(&mut rng) {
                    carver.carve(&env, &mut rng, (sx, sz), mask);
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
    let min_gen_y = o.min_y();
    let gen_depth = o.height();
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
    let min_y = o.min_y() + 1;
    let max_y = o.min_y() + o.height() - 1 - 7;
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
