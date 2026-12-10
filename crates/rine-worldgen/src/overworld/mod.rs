//! Phase 3: overworld block states after `fillFromNoise` and `buildSurface` (no carvers, features or
//! structure terrain), plus the biome of every quart cell. Mirrors `NoiseBasedChunkGenerator.doFill`,
//! `MaterialSystem.buildSurface` and `ChunkGenerator.doCreateBiomes` of vanilla 26.3.
//!
//! The biome lookup is the pure form of the `Climate.RTree` search (see `climate.rs`), so the result
//! of one lookup never depends on earlier ones. Every quart cell of a chunk uses the climate volume
//! sampled on the chunk's own 4-block grid, exactly like `createResolverForChunk`.

pub mod aquifer;
pub mod biome;
pub mod blocks;
pub mod climate;
mod rules;
mod sha256;
mod surface;

pub(crate) use surface::top_material;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;

use ahash::AHashMap;
use parking_lot::RwLock;

use serde_json::Value;

use crate::carver::{build_carver_mode, CarverMode, CarvingMask};
use crate::datapack::{normalize_id, BiomeSourceSpec, NoiseWorldSpec, WorldgenOverlay};
use crate::density::build::{bundled, Builder};
use crate::density::tree::{Ctx, Tree};
use crate::volume::Vol;
use crate::random::{AnyRng, Positional, Rng, Xoroshiro};

use aquifer::{AquiferRoots, FluidStatus, GlobalFluid};
use biome::Biomes;
use blocks::{Blk, Interner, AIR};
use rules::{compute_rule_meta, Cond, Rule, RuleCompiler, RuleMeta};

pub use biome::TemperatureModifier;

/// Quart cells of one chunk column: 4 wide, 4 deep, `height / 4` high.
pub(crate) const QUARTS: i32 = 4;

/// One `Ctx` (caching sampler context) plus the tree: the `NoiseChunk.cachingSamplers` of a chunk.
pub(crate) struct Samplers<'a> {
    pub tree: &'a Tree,
    pub ctx: Ctx,
}

impl<'a> Samplers<'a> {
    pub fn value(&mut self, id: u32, x: i32, y: i32, z: i32) -> f32 {
        self.tree.value(id, &mut self.ctx, x, y, z)
    }

    pub fn volume(&mut self, id: u32, vol: &Vol, out: &mut [f32]) {
        self.tree.volume(id, &mut self.ctx, vol, out)
    }
}

/// Generated chunk. `blocks[((y - min_y) * 16 + z) * 16 + x]` indexes `palette` (canonical block states).
/// `biomes[((qy) * 4 + qz) * 4 + qx]` (qy relative to `min_y / 4`) indexes `biome_palette`.
#[derive(Clone, Debug)]
pub struct ChunkBlocks {
    pub min_y: i32,
    pub height: i32,
    pub palette: Vec<String>,
    pub blocks: Vec<u16>,
    pub biome_palette: Vec<String>,
    pub biomes: Vec<u16>,
}

#[derive(Clone, Copy, Debug)]
struct RouterRoots {
    temperature: u32,
    vegetation: u32,
    continents: u32,
    erosion: u32,
    depth: u32,
    ridges: u32,
    preliminary_surface: u32,
    final_density: u32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SurfaceNoises {
    surface: usize,
    surface_secondary: usize,
    clay_bands_offset: usize,
    badlands_pillar: usize,
    badlands_pillar_roof: usize,
    badlands_surface: usize,
    iceberg_pillar: usize,
    iceberg_pillar_roof: usize,
    iceberg_surface: usize,
}

pub(crate) struct Ids {
    pub stone: Blk,
    pub water: Blk,
    pub lava: Blk,
    pub snow_block: Blk,
    pub packed_ice: Blk,
}

/// Vanilla 26.3 noise-based world presets (`WorldPresets` / `NoiseGeneratorSettings`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorldPreset {
    #[default]
    Normal,
    Amplified,
    LargeBiomes,
    SingleBiomeSurface,
    Caves,
    FloatingIslands,
}

impl WorldPreset {
    pub fn from_level_type(level_type: &str) -> Option<Self> {
        let lt = level_type.trim().to_ascii_lowercase();
        let short = lt.strip_prefix("minecraft:").unwrap_or(&lt);
        Some(match short {
            "" | "normal" | "default" => Self::Normal,
            "amplified" => Self::Amplified,
            "large_biomes" | "largebiomes" => Self::LargeBiomes,
            "single_biome_surface" | "single_biome" => Self::SingleBiomeSurface,
            "caves" | "overworld_caves" => Self::Caves,
            "floating_islands" | "overworld_floating_islands" => Self::FloatingIslands,
            _ => return None,
        })
    }

    pub const fn settings_rel(self) -> &'static str {
        match self {
            Self::Normal | Self::SingleBiomeSurface => "noise_settings/overworld.json",
            Self::Amplified => "noise_settings/amplified.json",
            Self::LargeBiomes => "noise_settings/large_biomes.json",
            Self::Caves => "noise_settings/caves.json",
            Self::FloatingIslands => "noise_settings/floating_islands.json",
        }
    }
}

/// Compiled noise-based world generator for one seed (`Overworld`, `Nether`, `The End`,
/// all built-in presets, and custom datapack dimensions). `Sync`: chunks generate in parallel.
pub struct Overworld {
    seed: i64,
    tree: Tree,
    /// Chunk / DimensionType vertical bounds.
    min_y: i32,
    height: i32,
    /// Clamped noise generation vertical bounds (`NoiseSettings.clampToHeightAccessor`).
    noise_min_y: i32,
    noise_height: i32,
    sea_level: i32,
    biomes: Biomes,
    aquifers_enabled: bool,
    router: RouterRoots,
    aquifer: AquiferRoots,
    global_fluid: GlobalFluid,
    aquifer_rng: Positional,
    root_random: Positional,
    rules: Vec<Rule>,
    conds: Vec<Cond>,
    rule_meta: Vec<RuleMeta>,
    root_rule: u32,
    prelim_from_surface_grid: bool,
    noises: SurfaceNoises,
    bands: [Blk; 192],
    interner: Interner,
    ids: Ids,
    carver_flags: Vec<u8>,
    carver_mode: CarverMode,
    eroded_badlands: Option<u16>,
    frozen_ocean: Option<u16>,
    deep_frozen_ocean: Option<u16>,
    /// Quantized `[temperature, humidity, continentalness, erosion, weirdness]` spawn target boxes.
    spawn_targets: Vec<[(i64, i64); 5]>,
    /// Precomputed `FlatLevelSource.getBaseHeight` per `heightmap::Kind` (only set for flat worlds).
    flat_base_heights: Option<[i32; 6]>,
    /// Stored chunk biomes and aquifer surface levels by chunk position. Sharded across 16 RwLocks.
    climate_grids: [RwLock<(AHashMap<(i32, i32), Arc<ChunkClimate>>, VecDeque<(i32, i32)>)>; GRID_SHARDS],
    /// `Tree::y_free` of the six climate roots, in `compute_chunk_climate` order.
    climate_y_free: [bool; 6],
}

pub(crate) struct ChunkClimate {
    pub(crate) biomes: Arc<[u16]>,
    pub(crate) surface: [i32; 16],
    pub(crate) quart_masks: [u128; 16],
    pub(crate) all_under_128: bool,
    pub(crate) biome_mask: [u128; 2],
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn any_gt_zero_8_avx2(ptr: *const f32) -> u32 {
    use std::arch::x86_64::*;
    let v = unsafe { _mm256_loadu_ps(ptr) };
    let cmp = _mm256_cmp_ps(v, _mm256_setzero_ps(), _CMP_GT_OQ);
    _mm256_movemask_ps(cmp) as u32
}

thread_local! {
    static CTX_POOL: RefCell<Vec<(usize, Ctx)>> = const { RefCell::new(Vec::new()) };
    static COL_BLOCKS_POOL: RefCell<Vec<Vec<u16>>> = const { RefCell::new(Vec::new()) };
}

/// Chunk biome grids kept in memory (3 KiB each).
const BIOME_GRIDS: usize = 4096;
const GRID_SHARDS: usize = 16;
const SHARD_GRIDS: usize = BIOME_GRIDS / GRID_SHARDS;

#[inline]
fn grid_shard(gx: i32, gz: i32) -> usize {
    (((gx as u32).wrapping_mul(0x9E37_79B9) ^ (gz as u32).wrapping_mul(0x85EB_CA6B)) as usize) & (GRID_SHARDS - 1)
}

fn load_json(rel: &str) -> Value {
    serde_json::from_str(bundled(rel).expect("bundled json")).expect("valid bundled json")
}

fn clamp_qy(qy: i32, min_qy: i32, count: i32) -> i32 {
    qy.clamp(min_qy, min_qy + count - 1)
}

/// Index of chunk-local quart `(lx, ly, lz)` in a stored biome grid (`Vol::index` of the climate volume).
#[inline]
fn grid_index(qy_count: i32, lx: i32, ly: i32, lz: i32) -> usize {
    (ly + (lx + lz * QUARTS) * qy_count) as usize
}

/// The 3x3 chunk neighbourhood used by the surface step (`WorldGenRegion.getNoiseBiome`).
pub(crate) struct BiomeMap<'a> {
    o: &'a Overworld,
    cx: i32,
    cz: i32,
    pub(crate) climates: [Arc<ChunkClimate>; 9],
}

/// Zero-cost trait for terrain density adjusters (such as structure `Beardifier`).
/// Kept in `overworld` so `structure` depends on `overworld` without a cycle.
pub trait DensityAdjuster {
    fn affected_box(&self) -> Option<(i32, i32, i32, i32, i32, i32)>;
    fn sample(&self, x: i32, y: i32, z: i32) -> f32;
}

/// No-op density adjuster used when generating terrain without structures.
pub struct NoAdjuster;

impl DensityAdjuster for NoAdjuster {
    #[inline]
    fn affected_box(&self) -> Option<(i32, i32, i32, i32, i32, i32)> {
        None
    }
    #[inline]
    fn sample(&self, _x: i32, _y: i32, _z: i32) -> f32 {
        0.0
    }
}

impl Overworld {
    #[inline]
    fn chunk_climate_with<R>(&self, gx: i32, gz: i32, f: impl FnOnce(&Arc<ChunkClimate>) -> R) -> R {
        let shard = &self.climate_grids[grid_shard(gx, gz)];
        if let Some(c) = shard.read().0.get(&(gx, gz)) {
            return f(c);
        }
        let climate = compute_chunk_climate(self, gx, gz);
        let mut guard = shard.write();
        let (map, order) = &mut *guard;
        if let Some(c) = map.get(&(gx, gz)) {
            return f(c);
        }
        while map.len() >= SHARD_GRIDS {
            match order.pop_front() {
                Some(old) => {
                    map.remove(&old);
                }
                None => break,
            }
        }
        let out = f(&climate);
        order.push_back((gx, gz));
        map.insert((gx, gz), climate);
        out
    }

    /// Cached biomes + surface levels of chunk `(gx, gz)`.
    pub(crate) fn chunk_climate(&self, gx: i32, gz: i32) -> Arc<ChunkClimate> {
        self.chunk_climate_with(gx, gz, Arc::clone)
    }

    /// Stored biomes of chunk `(gx, gz)`, indexed by `grid_index`: `noise_biome` of every quart of its climate
    /// volume. Cached together with `chunk_surface_levels`.
    pub(crate) fn chunk_biomes(&self, gx: i32, gz: i32) -> Arc<[u16]> {
        self.chunk_climate_with(gx, gz, |c| Arc::clone(&c.biomes))
    }

    /// Cached 4x4 quart grid of `aquifer.surface_level` for chunk `(gx, gz)`, indexed `(qz & 3) * 4 + (qx & 3)`.
    pub(crate) fn chunk_surface_levels(&self, gx: i32, gz: i32) -> [i32; 16] {
        self.chunk_climate_with(gx, gz, |c| c.surface)
    }
}

/// Evaluates both `aquifer.surface_level` (4x1x4) and the 6 climate roots (sharing `y_free` cached noises)
/// for chunk `(gx, gz)` in a single `Samplers` pass.
fn compute_chunk_climate(o: &Overworld, gx: i32, gz: i32) -> Arc<ChunkClimate> {
    let mut ctx = o.take_samplers();

    let mut surface = [0i32; 16];
    if o.aquifers_enabled {
        let surf_vol = Vol::with_step(QUARTS, 1, QUARTS, gx * 16, 0, gz * 16, 4, 1, 4);
        let mut surf_buf = [0f32; 16];
        ctx.volume(o.aquifer.surface_level, &surf_vol, &mut surf_buf);
        for lz in 0..QUARTS {
            let row = (lz * 4) as usize;
            for lx in 0..QUARTS {
                surface[row + lx as usize] = surf_buf[surf_vol.index(lx, 0, lz)].floor() as i32;
            }
        }
    }

    let qy_count = o.height / 4;
    let vol = Vol::with_step(QUARTS, qy_count, QUARTS, gx * 16, o.min_y, gz * 16, 4, 4, 4);
    let size = vol.size();
    let uniform_climate = |b: u16, surface: [i32; 16]| -> Arc<ChunkClimate> {
        let out = vec![b; size];
        let bi = b as usize;
        let (qm, all_under_128, biome_mask) = if bi < 128 {
            let bit = 1u128 << bi;
            ([bit; 16], true, [bit, 0])
        } else if bi < 256 {
            ([0u128; 16], false, [0, 1u128 << (bi - 128)])
        } else {
            ([0u128; 16], false, [0, 0])
        };
        Arc::new(ChunkClimate {
            biomes: out.into(),
            surface,
            quart_masks: qm,
            all_under_128,
            biome_mask,
        })
    };
    if let Some(res) = o.biomes.sample_non_multi_noise_chunk(
        gx,
        gz,
        o.min_y,
        qy_count,
        o.climate_y_free[3],
        |wx, wy, wz, out| {
            if out.len() == 1 {
                out[0] = ctx.value(o.router.erosion, wx, wy, wz);
            } else {
                let col_vol = Vol::with_step(1, qy_count, 1, wx, wy, wz, 4, 4, 4);
                ctx.volume(o.router.erosion, &col_vol, out);
            }
        },
    ) {
        o.put_samplers(ctx);
        return match res {
            Ok(b) => uniform_climate(b, surface),
            Err(grid) => build_chunk_climate(grid, surface, qy_count as usize),
        };
    }
    let roots = [
        o.router.temperature,
        o.router.vegetation,
        o.router.continents,
        o.router.erosion,
        o.router.depth,
        o.router.ridges,
    ];
    let flat = Vol::with_step(QUARTS, 1, QUARTS, gx * 16, o.min_y, gz * 16, 4, 4, 4);
    let mut flat_vals = [[0f32; 16]; 6];
    let mut vol_bufs: [Option<Vec<f32>>; 6] = [None, None, None, None, None, None];
    for i in 0..6 {
        if o.climate_y_free[i] {
            ctx.volume(roots[i], &flat, &mut flat_vals[i]);
        } else {
            let mut b = ctx.ctx.take_buf(size);
            ctx.volume(roots[i], &vol, &mut b);
            vol_bufs[i] = Some(b);
        }
    }
    debug_assert_eq!(vol.index(1, 2, 3), grid_index(qy_count, 1, 2, 3));
    let mut out = vec![0u16; size];
    if o.climate_y_free == [true; 6] {
        // Fast 2D multi-noise path (Nether and 2D custom dimensions): 16 RTree queries instead of 16*qy_count.
        let qy_usize = qy_count as usize;
        let mut last_leaf = None;
        for lz in 0..QUARTS {
            for lx in 0..QUARTS {
                let fi = flat.index(lx, 0, lz);
                let target = Biomes::target(
                    flat_vals[0][fi],
                    flat_vals[1][fi],
                    flat_vals[2][fi],
                    flat_vals[3][fi],
                    flat_vals[4][fi],
                    flat_vals[5][fi],
                );
                let b = o.biomes.list.find_with_hint(&target, &mut last_leaf);
                let col_base = vol.index(lx, 0, lz);
                out[col_base..col_base + qy_usize].fill(b);
            }
        }
    } else if o.climate_y_free == [true, true, true, true, false, true] {
        if let Some(depth_buf) = &vol_bufs[4] {
            let qy_usize = qy_count as usize;
            let gk = o.biomes.list.depth_group_count();
            let mut hints_stack = [None; 8];
            let mut hints_heap = Vec::new();
            let hints: &mut [Option<u32>] = if gk <= 8 {
                &mut hints_stack[..gk]
            } else {
                hints_heap.resize(gk, None);
                &mut hints_heap
            };
            let mut d_stack = [0i64; 128];
            let mut d_heap = Vec::new();
            let depths: &mut [i64] = if qy_usize <= 128 {
                &mut d_stack[..qy_usize]
            } else {
                d_heap.resize(qy_usize, 0);
                &mut d_heap
            };
            for lz in 0..QUARTS {
                for lx_step in 0..QUARTS {
                    let lx = if (lz & 1) == 0 { lx_step } else { QUARTS - 1 - lx_step };
                    let fi = flat.index(lx, 0, lz);
                    let target: climate::Target = [
                        climate::quantize(flat_vals[0][fi]),
                        climate::quantize(flat_vals[1][fi]),
                        climate::quantize(flat_vals[2][fi]),
                        climate::quantize(flat_vals[3][fi]),
                        0,
                        climate::quantize(flat_vals[5][fi]),
                        0,
                    ];
                    let col_base = vol.index(lx, 0, lz);
                    for (ly, dst) in depths.iter_mut().enumerate() {
                        *dst = climate::quantize(depth_buf[col_base + ly]);
                    }
                    o.biomes.list.find_column_depths(
                        &target,
                        depths,
                        &mut out[col_base..col_base + qy_usize],
                        hints,
                    );
                }
            }
        }
    } else {
        for lz in 0..QUARTS {
            for lx in 0..QUARTS {
                let fi = flat.index(lx, 0, lz);
                let mut last_leaf = None;
                for ly in 0..qy_count {
                    let vi = vol.index(lx, ly, lz);
                    let target = Biomes::target(
                        if let Some(b) = &vol_bufs[0] { b[vi] } else { flat_vals[0][fi] },
                        if let Some(b) = &vol_bufs[1] { b[vi] } else { flat_vals[1][fi] },
                        if let Some(b) = &vol_bufs[2] { b[vi] } else { flat_vals[2][fi] },
                        if let Some(b) = &vol_bufs[3] { b[vi] } else { flat_vals[3][fi] },
                        if let Some(b) = &vol_bufs[4] { b[vi] } else { flat_vals[4][fi] },
                        if let Some(b) = &vol_bufs[5] { b[vi] } else { flat_vals[5][fi] },
                    );
                    out[vi] = o.biomes.list.find_with_hint(&target, &mut last_leaf);
                }
            }
        }
    }
    for b in vol_bufs.into_iter().flatten() {
        ctx.ctx.put_buf(b);
    }
    o.put_samplers(ctx);
    build_chunk_climate(out, surface, qy_count as usize)
}

fn build_chunk_climate(out: Vec<u16>, surface: [i32; 16], qy_usize: usize) -> Arc<ChunkClimate> {
    let mut quart_masks = [0u128; 16];
    let mut all_under_128 = true;
    let mut biome_mask = [0u128; 2];
    for lz in 0..QUARTS as usize {
        for lx in 0..QUARTS as usize {
            let off = (lx + lz * 4) * qy_usize;
            let mut qm = 0u128;
            for &b in &out[off..off + qy_usize] {
                let idx = b as usize;
                if idx < 128 {
                    qm |= 1u128 << idx;
                    biome_mask[0] |= 1u128 << idx;
                } else {
                    all_under_128 = false;
                    if idx < 256 {
                        biome_mask[1] |= 1u128 << (idx - 128);
                    }
                }
            }
            quart_masks[lz * 4 + lx] = qm;
        }
    }
    Arc::new(ChunkClimate {
        biomes: Arc::from(out),
        surface,
        quart_masks,
        all_under_128,
        biome_mask,
    })
}

impl<'a> BiomeMap<'a> {
    pub(crate) fn new(o: &'a Overworld, cx: i32, cz: i32) -> Self {
        let climates = std::array::from_fn(|i| o.chunk_climate(cx + (i % 3) as i32 - 1, cz + (i / 3) as i32 - 1));
        BiomeMap { o, cx, cz, climates }
    }

    #[inline]
    pub(crate) fn surface_levels(&self, gx: i32, gz: i32) -> Option<&[i32; 16]> {
        let dx = gx - self.cx + 1;
        let dz = gz - self.cz + 1;
        if (dx as u32) < 3 && (dz as u32) < 3 {
            Some(&self.climates[(dz * 3 + dx) as usize].surface)
        } else {
            None
        }
    }

    /// `ChunkAccess.getNoiseBiome`: quart coordinates clamp to the chunk's vertical range.
    #[inline]
    pub(crate) fn quart(&self, qx: i32, qy: i32, qz: i32) -> u16 {
        let min_qy = self.o.min_y >> 2;
        let qy = clamp_qy(qy, min_qy, self.o.height / 4);
        let gx = qx >> 2;
        let gz = qz >> 2;
        let (dx, dz) = (gx - self.cx, gz - self.cz);
        debug_assert!((-1..=1).contains(&dx) && (-1..=1).contains(&dz), "quart outside the 3x3 chunk region");
        let grid = &self.climates[((dz + 1) * 3 + (dx + 1)) as usize].biomes;
        grid[grid_index(self.o.height / 4, qx & 3, qy - min_qy, qz & 3)]
    }

    /// Four adjacent quart columns `(px, pz), (px+1, pz), (px, pz+1), (px+1, pz+1)` for `(bx, bz)`.
    #[inline]
    pub(crate) fn column_slices(&self, bx: i32, bz: i32) -> (&[u16], &[u16], &[u16], &[u16]) {
        let qy_count = self.o.height / 4;
        let px = (bx - 2) >> 2;
        let pz = (bz - 2) >> 2;
        let slice_at = |qx: i32, qz: i32| -> &[u16] {
            let gx = qx >> 2;
            let gz = qz >> 2;
            let dx = gx - self.cx + 1;
            let dz = gz - self.cz + 1;
            debug_assert!((0..3).contains(&dx) && (0..3).contains(&dz));
            let grid = &self.climates[(dz * 3 + dx) as usize].biomes;
            let off = grid_index(qy_count, qx & 3, 0, qz & 3);
            &grid[off..off + qy_count as usize]
        };
        (
            slice_at(px, pz),
            slice_at(px + 1, pz),
            slice_at(px, pz + 1),
            slice_at(px + 1, pz + 1),
        )
    }

    #[inline]
    pub(crate) fn fiddled_with_slices(
        &self,
        x: i32,
        y: i32,
        z: i32,
        (s00, s10, s01, s11): (&[u16], &[u16], &[u16], &[u16]),
    ) -> u16 {
        let min_qy = self.o.min_y >> 2;
        let count = self.o.height / 4;
        let py = (y - 2) >> 2;
        let ly0 = (clamp_qy(py, min_qy, count) - min_qy) as usize;
        let ly1 = (clamp_qy(py + 1, min_qy, count) - min_qy) as usize;
        let b = s00[ly0];
        if s00[ly1] == b
            && s10[ly0] == b
            && s10[ly1] == b
            && s01[ly0] == b
            && s01[ly1] == b
            && s11[ly0] == b
            && s11[ly1] == b
        {
            return b;
        }
        self.o.biomes.fiddled(x, y, z, |qx, qy, qz| self.quart(qx, qy, qz))
    }

    /// `BiomeManager.getBiome(x, y, z)` over this region.
    #[inline]
    pub(crate) fn fiddled(&self, x: i32, y: i32, z: i32) -> u16 {
        let slices = self.column_slices(x, z);
        self.fiddled_with_slices(x, y, z, slices)
    }
}

fn generate_bands(random: &mut AnyRng, ids: &[Blk; 7]) -> [Blk; 192] {
    let [terracotta, orange, yellow, brown, red, white, light_gray] = *ids;
    let mut bands = [terracotta; 192];

    let mut i = 0usize;
    while i < 192 {
        i += (random.next_int_bound(5) + 1) as usize;
        if i < 192 {
            bands[i] = orange;
        }
        i += 1;
    }

    let make = |random: &mut AnyRng, bands: &mut [Blk; 192], base_width: i32, state: Blk| {
        let band_count = random.next_int_bound(10) + 6;
        for _ in 0..band_count {
            let width = base_width + random.next_int_bound(3);
            let start = random.next_int_bound(192) as usize;
            let mut p = 0usize;
            while start + p < 192 && (p as i32) < width {
                bands[start + p] = state;
                p += 1;
            }
        }
    };
    make(random, &mut bands, 1, yellow);
    make(random, &mut bands, 2, brown);
    make(random, &mut bands, 1, red);

    let white_count = random.next_int_bound(7) + 9;
    let mut count = 0;
    let mut start = 0usize;
    while count < white_count && start < 192 {
        bands[start] = white;
        if start >= 2 && random.next_bool() {
            bands[start - 1] = light_gray;
        }
        if start + 1 < 192 && random.next_bool() {
            bands[start + 1] = light_gray;
        }
        count += 1;
        start += (random.next_int_bound(16) + 4) as usize;
    }
    bands
}

impl Overworld {
    /// Compiles the overworld density, aquifer and surface rules for `seed` from the bundled 26.3 data.
    pub fn new(seed: i64) -> Self {
        Self::with_preset(seed, WorldPreset::Normal, None)
    }

    /// Compiles Vanilla 26.3 Nether (`noise_settings/nether.json`, `material_rule/nether.json`,
    /// `MultiNoiseBiomeSourceParameterList.Preset.NETHER`, `Carvers.NETHER_CAVE`, `legacy_random_source = true`).
    pub fn nether(seed: i64) -> Self {
        Self::nether_with_overlay(seed, None)
    }

    /// Compiles Nether with an optional datapack worldgen overlay.
    pub fn nether_with_overlay(seed: i64, overlay: Option<Arc<WorldgenOverlay>>) -> Self {
        let spec = NoiseWorldSpec {
            chunk_min_y: 0,
            chunk_height: 256,
            settings: Value::String("minecraft:nether".into()),
            biome_source: BiomeSourceSpec::Nether,
        };
        Self::from_spec(seed, &spec, overlay).expect("bundled nether noise_settings must compile")
    }

    /// Compiles Vanilla 26.3 The End (`noise_settings/end.json`, `material_rule/end.json`,
    /// `TheEndBiomeSource`, `legacy_random_source = true`).
    pub fn the_end(seed: i64) -> Self {
        Self::the_end_with_overlay(seed, None)
    }

    /// Compiles The End with an optional datapack worldgen overlay.
    pub fn the_end_with_overlay(seed: i64, overlay: Option<Arc<WorldgenOverlay>>) -> Self {
        let spec = NoiseWorldSpec {
            chunk_min_y: 0,
            chunk_height: 256,
            settings: Value::String("minecraft:end".into()),
            biome_source: BiomeSourceSpec::TheEnd,
        };
        Self::from_spec(seed, &spec, overlay).expect("bundled end noise_settings must compile")
    }

    /// Compiles a Vanilla 26.3 noise-based world preset (`Normal`, `Amplified`, `LargeBiomes`,
    /// `SingleBiomeSurface`, `Caves`, `FloatingIslands`). For `SingleBiomeSurface`, `fixed_biome`
    /// selects the single biome id (defaulting to `"minecraft:plains"` if absent/unknown).
    pub fn with_preset(seed: i64, preset: WorldPreset, fixed_biome_name: Option<&str>) -> Self {
        Self::with_preset_and_overlay(seed, preset, fixed_biome_name, None)
    }

    /// Compiles a Vanilla 26.3 noise-based world preset with an optional datapack overlay.
    pub fn with_preset_and_overlay(
        seed: i64,
        preset: WorldPreset,
        fixed_biome_name: Option<&str>,
        overlay: Option<Arc<WorldgenOverlay>>,
    ) -> Self {
        let settings_id = match preset {
            WorldPreset::Normal | WorldPreset::SingleBiomeSurface => "minecraft:overworld",
            WorldPreset::Amplified => "minecraft:amplified",
            WorldPreset::LargeBiomes => "minecraft:large_biomes",
            WorldPreset::Caves => "minecraft:caves",
            WorldPreset::FloatingIslands => "minecraft:floating_islands",
        };
        let biome_source = if preset == WorldPreset::SingleBiomeSurface || fixed_biome_name.is_some() {
            BiomeSourceSpec::Fixed(normalize_id(fixed_biome_name.unwrap_or("minecraft:plains")))
        } else {
            BiomeSourceSpec::Overworld
        };
        let spec = NoiseWorldSpec {
            chunk_min_y: -64,
            chunk_height: 384,
            settings: Value::String(settings_id.into()),
            biome_source,
        };
        Self::from_spec(seed, &spec, overlay).expect("bundled preset noise_settings must compile")
    }

    /// Lightweight context for `FlatLevelSource` (`Pipeline::for_flat`): `FixedBiomeSource`,
    /// zero-cost dummy router, `sea_level = -63`, no carvers, no noise evaluation.
    pub fn flat_context(
        seed: i64,
        chunk_min_y: i32,
        chunk_height: i32,
        biome_name: &str,
        overlay: Option<Arc<WorldgenOverlay>>,
        flat_base_heights: Option<[i32; 6]>,
    ) -> Self {
        let settings = serde_json::json!({
            "default_block": "minecraft:stone",
            "default_fluid": "minecraft:water",
            "disable_mob_generation": false,
            "legacy_random_source": false,
            "material_rule": { "type": "minecraft:block", "result_state": "minecraft:stone" },
            "noise": { "min_y": chunk_min_y, "height": 0 },
            "noise_router": {
                "chunk_surface_level": 0.0,
                "continents": 0.0,
                "depth": 0.0,
                "erosion": 0.0,
                "final_density": 0.0,
                "ridges": 0.0,
                "temperature": 0.0,
                "vegetation": 0.0
            },
            "sea_level": -63,
            "spawn_target": []
        });
        let spec = NoiseWorldSpec {
            chunk_min_y,
            chunk_height,
            settings,
            biome_source: BiomeSourceSpec::Fixed(normalize_id(biome_name)),
        };
        let mut ow = Self::from_spec(seed, &spec, overlay).expect("flat_context must compile");
        ow.flat_base_heights = flat_base_heights;
        ow
    }

    /// Compiles any Vanilla 26.3 or custom datapack `NoiseBasedChunkGenerator` specification.
    pub fn from_spec(
        seed: i64,
        spec: &NoiseWorldSpec,
        overlay: Option<Arc<WorldgenOverlay>>,
    ) -> Result<Self, String> {
        let ov_ref = overlay.as_deref();
        let settings = match &spec.settings {
            Value::String(name) => {
                let key = normalize_id(name);
                if let Some(v) = ov_ref.and_then(|o| o.noise_settings.get(&key)) {
                    v.clone()
                } else {
                    let short = key
                        .strip_prefix("minecraft:")
                        .ok_or_else(|| format!("unknown noise_settings {key}"))?;
                    load_json(&format!("noise_settings/{short}.json"))
                }
            }
            Value::Object(_) => spec.settings.clone(),
            other => return Err(format!("invalid noise_settings value: {other}")),
        };
        let raw_noise_min_y = settings["noise"]["min_y"].as_i64().ok_or("noise.min_y")? as i32;
        let raw_noise_height = settings["noise"]["height"].as_i64().ok_or("noise.height")? as i32;
        let min_y = spec.chunk_min_y;
        let height = spec.chunk_height;
        // Exact Vanilla `NoiseSettings.clampToHeightAccessor(chunk)`:
        let noise_min_y = raw_noise_min_y.max(min_y);
        let noise_max_excl = (raw_noise_min_y + raw_noise_height).min(min_y + height);
        let noise_height = (noise_max_excl - noise_min_y).max(0);
        let sea_level = settings["sea_level"].as_i64().ok_or("sea_level")? as i32;
        let legacy_random_source = settings
            .get("legacy_random_source")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let biomes = Biomes::from_spec(seed, &spec.biome_source, ov_ref)?;
        let mut builder = Builder::new_with(seed, legacy_random_source, ov_ref);
        let mut df = |key: &str| -> Result<u32, String> {
            match settings["noise_router"].get(key) {
                Some(v) => builder.df(v),
                None => builder.df(&Value::from(0.0)),
            }
        };
        let router = RouterRoots {
            temperature: df("temperature")?,
            vegetation: df("vegetation")?,
            continents: df("continents")?,
            erosion: df("erosion")?,
            depth: df("depth")?,
            ridges: df("ridges")?,
            preliminary_surface: df("chunk_surface_level")?,
            final_density: df("final_density")?,
        };
        let aquifers_enabled = settings.get("aquifers").is_some_and(|a| a.is_object());
        let zero_node = builder.df(&Value::from(0.0))?;
        let aquifer = if aquifers_enabled {
            let mut aq_df = |key: &str| -> Result<u32, String> { builder.df(&settings["aquifers"][key]) };
            AquiferRoots {
                barrier: aq_df("barrier")?,
                floodedness: aq_df("fluid_level_floodedness")?,
                spread: aq_df("fluid_level_spread")?,
                lava: aq_df("lava")?,
                exclusion: aq_df("exclusion")?,
                surface_level: aq_df("surface_level")?,
            }
        } else {
            AquiferRoots {
                barrier: zero_node,
                floodedness: zero_node,
                spread: zero_node,
                lava: zero_node,
                exclusion: zero_node,
                surface_level: zero_node,
            }
        };
        let mut noise = |name: &str| -> Result<usize, String> { builder.noise(name) };
        let noises = SurfaceNoises {
            surface: noise("minecraft:surface")?,
            surface_secondary: noise("minecraft:surface_secondary")?,
            clay_bands_offset: noise("minecraft:clay_bands_offset")?,
            badlands_pillar: noise("minecraft:badlands_pillar")?,
            badlands_pillar_roof: noise("minecraft:badlands_pillar_roof")?,
            badlands_surface: noise("minecraft:badlands_surface")?,
            iceberg_pillar: noise("minecraft:iceberg_pillar")?,
            iceberg_pillar_roof: noise("minecraft:iceberg_pillar_roof")?,
            iceberg_surface: noise("minecraft:iceberg_surface")?,
        };

        let root_random = if legacy_random_source {
            AnyRng::new_legacy(seed).fork_positional()
        } else {
            Xoroshiro::new(seed).fork_positional()
        };
        let mut interner = Interner::new();
        let default_block = match settings.get("default_block") {
            Some(v) => interner.get_json(v)?,
            None => interner.get("minecraft:stone"),
        };
        let default_fluid = match settings.get("default_fluid") {
            Some(v) => interner.get_json(v)?,
            None => interner.get("minecraft:water"),
        };
        let ids = Ids {
            stone: default_block,
            water: interner.get("minecraft:water"),
            lava: interner.get("minecraft:lava"),
            snow_block: interner.get("minecraft:snow_block"),
            packed_ice: interner.get("minecraft:packed_ice"),
        };
        let terracotta = [
            interner.get("minecraft:terracotta"),
            interner.get("minecraft:orange_terracotta"),
            interner.get("minecraft:yellow_terracotta"),
            interner.get("minecraft:brown_terracotta"),
            interner.get("minecraft:red_terracotta"),
            interner.get("minecraft:white_terracotta"),
            interner.get("minecraft:light_gray_terracotta"),
        ];

        let mat_rule_val = settings
            .get("material_rule")
            .cloned()
            .unwrap_or_else(|| Value::String("minecraft:overworld".into()));
        let (rules, conds, root_rule) = {
            let mut rc = RuleCompiler::new(&mut builder, &mut interner, &biomes.names, root_random, noise_min_y, noise_height);
            let root = rc.rule(&mat_rule_val)?;
            (rc.rules, rc.conds, root)
        };

        let mut clay_random = root_random.from_hash_of("minecraft:clay_bands");
        let bands = generate_bands(&mut clay_random, &terracotta);

        let global_fluid = GlobalFluid {
            lava: FluidStatus {
                level: -54,
                state: ids.lava,
            },
            sea: FluidStatus {
                level: sea_level,
                state: default_fluid,
            },
            sea_level,
        };
        let aquifer_rng = root_random.from_hash_of("minecraft:aquifer").fork_positional();

        let carver_flags = (0..interner.names().len())
            .map(|i| {
                let b = Blk(i as u16);
                let mut f = 0u8;
                if interner.is_block(b, "minecraft:bedrock") {
                    f |= 1;
                }
                if interner.is_block(b, "minecraft:grass_block") || interner.is_block(b, "minecraft:mycelium") {
                    f |= 2;
                }
                if interner.is_block(b, "minecraft:dirt") {
                    f |= 4;
                }
                if interner.is_fluid(b) {
                    f |= 8;
                }
                f
            })
            .collect();

        let tree = builder.into_tree();
        let climate_y_free = [router.temperature, router.vegetation, router.continents, router.erosion, router.depth, router.ridges]
            .map(|r| tree.y_free(r));
        let rule_meta = compute_rule_meta(&rules, &conds);
        let prelim_from_surface_grid = aquifers_enabled
            && tree.is_chunk_surface_from_aquifer(router.preliminary_surface, aquifer.surface_level);
        let biome_of = |name: &str| biomes.names.iter().position(|n| n == name).map(|i| i as u16);
        let eroded_badlands = biome_of("minecraft:eroded_badlands");
        let frozen_ocean = biome_of("minecraft:frozen_ocean");
        let deep_frozen_ocean = biome_of("minecraft:deep_frozen_ocean");
        let carver_mode = build_carver_mode(seed, &biomes.carver_lists);
        let spawn_targets = parse_spawn_targets(settings.get("spawn_target"));
        Ok(Overworld {
            seed,
            tree,
            climate_y_free,
            min_y,
            height,
            noise_min_y,
            noise_height,
            sea_level,
            biomes,
            aquifers_enabled,
            router,
            aquifer,
            global_fluid,
            aquifer_rng,
            root_random,
            rules,
            conds,
            rule_meta,
            root_rule,
            prelim_from_surface_grid,
            noises,
            bands,
            interner,
            ids,
            carver_flags,
            carver_mode,
            eroded_badlands,
            frozen_ocean,
            deep_frozen_ocean,
            spawn_targets,
            flat_base_heights: None,
            climate_grids: std::array::from_fn(|_| RwLock::new((AHashMap::new(), VecDeque::new()))),
        })
    }

    /// Biome names in bundle order (indices used by `ChunkBlocks::biomes` before palette mapping).
    pub fn biome_names(&self) -> &[String] {
        &self.biomes.names
    }

    /// Quantized overworld parameter points with their biome index, in list order.
    pub fn parameter_points(&self) -> Vec<(climate::Space, u16)> {
        self.biomes.points.clone()
    }

    pub fn min_y(&self) -> i32 {
        self.min_y
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    pub fn noise_min_y(&self) -> i32 {
        self.noise_min_y
    }

    pub fn noise_height(&self) -> i32 {
        self.noise_height
    }

    pub fn aquifers_enabled(&self) -> bool {
        self.aquifers_enabled
    }

    pub fn sea_level(&self) -> i32 {
        self.sea_level
    }

    /// `Biome.getTemperature(pos, seaLevel)` for a bundle biome index (`biome_names` order).
    pub fn biome_temperature(&self, biome: u16, x: i32, y: i32, z: i32) -> f32 {
        self.biomes.temperature(biome, x, y, z, self.sea_level)
    }

    #[inline]
    pub(crate) fn biome_can_freeze_below(&self, biome: u16, y: i32) -> bool {
        self.biomes.can_freeze_below(biome, y, self.sea_level)
    }

    #[inline]
    pub(crate) fn biome_can_freeze_in_world(&self, biome: u16, max_y: i32) -> bool {
        self.biomes.can_freeze_in_world(biome, max_y, self.sea_level)
    }

    #[inline]
    pub(crate) fn biome_temperature_pair(&self, biome: u16, x: i32, y: i32, z: i32) -> (f32, f32) {
        self.biomes.temperature_pair(biome, x, y, z, self.sea_level)
    }

    pub(crate) fn biome_has_precipitation(&self, biome: u16) -> bool {
        self.biomes.precipitation[biome as usize]
    }

    pub fn biome_quart(&self, x: i32, y: i32, z: i32) -> (i32, i32, i32) {
        self.biomes.fiddled_quart(x, y, z)
    }

    /// Biome name of quart cell `(qx, qy, qz)` in stored (unfiddled) chunk biomes.
    pub fn biome_at(&self, qx: i32, qy: i32, qz: i32) -> &str {
        let cx = qx.div_euclid(4);
        let cz = qz.div_euclid(4);
        let grid = self.chunk_biomes(cx, cz);
        let min_qy = self.min_y >> 2;
        let qy = clamp_qy(qy, min_qy, self.height / 4);
        let b = grid[grid_index(self.height / 4, qx - cx * 4, qy - min_qy, qz - cz * 4)];
        &self.biomes.names[b as usize]
    }

    /// Approximate surface height (preliminary surface level of the router) at a column. Cheap: one
    /// density sample, no aquifer or surface rules.
    pub fn height_hint(&self, x: i32, z: i32) -> i32 {
        let mut s = Samplers {
            tree: &self.tree,
            ctx: Ctx::uncached(),
        };
        s.value(self.router.preliminary_surface, x, 0, z).floor() as i32
    }

    /// Direct uncached noise-biome index at quart `(qx, qy, qz)` (`BiomeSource.getNoiseBiome`).
    /// Fast single-point query for structure placement, carvers, & Stronghold concentric rings.
    pub fn noise_biome_id(&self, qx: i32, qy: i32, qz: i32) -> u16 {
        if let Some(b) = self.biomes.sample_non_multi_noise_point(qx, qy, qz, |wx, wy, wz| {
            let mut s = Samplers { tree: &self.tree, ctx: Ctx::uncached() };
            s.value(self.router.erosion, wx, wy, wz)
        }) {
            return b;
        }
        let bx = qx << 2;
        let by = qy << 2;
        let bz = qz << 2;
        let mut s = Samplers { tree: &self.tree, ctx: Ctx::uncached() };
        let t = s.value(self.router.temperature, bx, by, bz);
        let h = s.value(self.router.vegetation, bx, by, bz);
        let c = s.value(self.router.continents, bx, by, bz);
        let e = s.value(self.router.erosion, bx, by, bz);
        let d = s.value(self.router.depth, bx, by, bz);
        let w = s.value(self.router.ridges, bx, by, bz);
        let target: climate::Target = [
            climate::quantize(t),
            climate::quantize(h),
            climate::quantize(c),
            climate::quantize(e),
            climate::quantize(d),
            climate::quantize(w),
            0,
        ];
        self.biomes.list.find(&target)
    }

    /// Direct uncached noise-biome name at quart `(qx, qy, qz)`.
    pub fn noise_biome_name(&self, qx: i32, qy: i32, qz: i32) -> &str {
        &self.biomes.names[self.noise_biome_id(qx, qy, qz) as usize]
    }

    /// Batched 2D noise-biome grid at fixed quart `qy` over `qx in qx0..qx0+sx`, `qz in qz0..qz0+sz`.
    /// Indexed as `x + z * sx`. Uses `Samplers::volume` (cached/vectorized) — ~20x faster than scalar sampling.
    pub fn noise_biomes_2d_grid(&self, qx0: i32, qy: i32, qz0: i32, sx: i32, sz: i32) -> Vec<u16> {
        let n = (sx * sz) as usize;
        let mut s = self.take_samplers();
        if let Some(out) = self.biomes.sample_non_multi_noise_2d_grid(qx0, qy, qz0, sx, sz, |wx, wy, wz| {
            s.value(self.router.erosion, wx, wy, wz)
        }) {
            self.put_samplers(s);
            return out;
        }
        let vol = Vol::with_step(sx, 1, sz, qx0 << 2, qy << 2, qz0 << 2, 4, 4, 4);
        let mut t = vec![0.0f32; n];
        let mut h = vec![0.0f32; n];
        let mut c = vec![0.0f32; n];
        let mut e = vec![0.0f32; n];
        let mut d = vec![0.0f32; n];
        let mut w = vec![0.0f32; n];
        s.volume(self.router.temperature, &vol, &mut t);
        s.volume(self.router.vegetation, &vol, &mut h);
        s.volume(self.router.continents, &vol, &mut c);
        s.volume(self.router.erosion, &vol, &mut e);
        s.volume(self.router.depth, &vol, &mut d);
        s.volume(self.router.ridges, &vol, &mut w);
        self.put_samplers(s);
        let mut out = vec![0u16; n];
        let mut last_leaf = None;
        for i in 0..n {
            let target: climate::Target = [
                climate::quantize(t[i]),
                climate::quantize(h[i]),
                climate::quantize(c[i]),
                climate::quantize(e[i]),
                climate::quantize(d[i]),
                climate::quantize(w[i]),
                0,
            ];
            out[i] = self.biomes.list.find_vanilla_cached(&target, &mut last_leaf);
        }
        out
    }

    fn with_density_column<R>(&self, x: i32, z: i32, f: impl FnOnce(&[f32]) -> R) -> R {
        let vol = Vol::new(1, self.noise_height, 1, x, self.noise_min_y, z);
        let mut s = self.take_samplers();
        let mut buf = s.ctx.take_buf(vol.size());
        s.volume(self.router.final_density, &vol, &mut buf);
        let out = f(&buf);
        s.ctx.put_buf(buf);
        self.put_samplers(s);
        out
    }

    /// Exact vanilla 26.3 `NoiseBasedChunkGenerator.getBaseHeight` / `iterateNoiseColumn` for a single `(x, z)` column.
    pub fn base_height(&self, x: i32, z: i32, kind: crate::feature::heightmap::Kind) -> i32 {
        use crate::feature::heightmap::Kind;
        if let Some(h) = self.flat_base_heights { return h[kind as usize]; }
        if self.noise_height <= 0 { return self.min_y; }
        let include_fluid = !matches!(kind, Kind::OceanFloorWg | Kind::OceanFloor);
        self.with_density_column(x, z, |buf| {
            for iy in (0..self.noise_height as usize).rev() {
                let y = self.noise_min_y + iy as i32;
                if buf[iy] > 0.0 || (include_fluid && self.global_fluid.compute(y).at(y) != AIR) {
                    return y + 1;
                }
            }
            self.min_y
        })
    }

    #[inline]
    pub fn first_free_height(&self, x: i32, z: i32, kind: crate::feature::heightmap::Kind) -> i32 {
        self.base_height(x, z, kind)
    }

    #[inline]
    pub fn first_occupied_height(&self, x: i32, z: i32, kind: crate::feature::heightmap::Kind) -> i32 {
        self.base_height(x, z, kind) - 1
    }

    /// Vanilla `NetherFossilStructure.findGenerationPoint` column scan against `getBaseColumn`.
    pub fn find_nether_fossil_y(&self, x: i32, z: i32, start_y: i32) -> Option<i32> {
        if self.noise_height <= 0 || start_y <= self.sea_level { return None; }
        self.with_density_column(x, z, |buf| {
            let (min_y, max_excl) = (self.noise_min_y, self.noise_min_y + self.noise_height);
            let mut y = start_y;
            while y > self.sea_level {
                let cur_air = y < min_y || y >= max_excl
                    || (buf[(y - min_y) as usize] <= 0.0 && self.global_fluid.compute(y).at(y) == AIR);
                y -= 1;
                if cur_air && y >= min_y && y < max_excl && buf[(y - min_y) as usize] > 0.0 {
                    break;
                }
            }
            (y > self.sea_level).then_some(y)
        })
    }

    pub(crate) fn tree(&self) -> &Tree {
        &self.tree
    }

    pub(crate) fn take_samplers(&self) -> Samplers<'_> {
        let need = self.tree.cache_count;
        let ctx = CTX_POOL.with(|p| {
            let mut p = p.borrow_mut();
            if let Some(pos) = p.iter().position(|(n, _)| *n == need) {
                let mut c = p.swap_remove(pos).1;
                c.reset();
                c
            } else {
                Ctx::cached(need)
            }
        });
        Samplers { tree: &self.tree, ctx }
    }

    pub(crate) fn put_samplers(&self, mut s: Samplers<'_>) {
        s.ctx.reset();
        let need = self.tree.cache_count;
        CTX_POOL.with(|p| {
            let mut p = p.borrow_mut();
            if p.len() < 4 {
                p.push((need, s.ctx));
            }
        });
    }

    pub(crate) fn root_random(&self) -> Positional {
        self.root_random
    }

    pub(crate) fn bands(&self) -> &[Blk; 192] {
        &self.bands
    }

    pub(crate) fn ids(&self) -> &Ids {
        &self.ids
    }

    pub(crate) fn interner(&self) -> &Interner {
        &self.interner
    }

    pub(crate) fn biome_source(&self) -> &Biomes {
        &self.biomes
    }

    pub(crate) fn seed(&self) -> i64 {
        self.seed
    }

    pub(crate) fn carver_flags(&self) -> &[u8] {
        &self.carver_flags
    }

    #[inline]
    pub(crate) fn eroded_badlands_id(&self) -> Option<u16> {
        self.eroded_badlands
    }

    #[inline]
    pub(crate) fn frozen_ocean_ids(&self) -> [Option<u16>; 2] {
        [self.frozen_ocean, self.deep_frozen_ocean]
    }

    pub(crate) fn carver_mode(&self) -> &CarverMode {
        &self.carver_mode
    }

    /// Evaluates Vanilla 26.3 `NoiseSpawnFinder.getSpawnPositionAndFitness` at `(block_x, block_z)`
    /// against this world's `spawn_target` (or Overworld default if empty).
    pub fn spawn_fitness_at(&self, block_x: i32, block_z: i32) -> i64 {
        let mut samplers = self.take_samplers();
        let fitness = self.eval_spawn_fitness(&mut samplers, block_x, block_z);
        self.put_samplers(samplers);
        fitness
    }

    /// Vanilla 26.3 `NoiseSpawnFinder.findSpawnPosition`: returns `(0, 0)` when `spawn_target` is empty
    /// (matching `NoiseBasedChunkGenerator.getOrigin`), else two-pass spiral search around `(0, 0)`.
    pub fn find_spawn_position(&self) -> (i32, i32) {
        if self.spawn_targets.is_empty() {
            return (0, 0);
        }
        let mut samplers = self.take_samplers();
        let mut best_loc = (0i32, 0i32);
        let mut best_fit = self.eval_spawn_fitness(&mut samplers, 0, 0);

        for (max_radius, radius_inc) in [(2048.0f32, 512.0f32), (512.0f32, 32.0f32)] {
            let mut angle = 0.0f32;
            let mut radius = radius_inc;
            let (ox, oz) = best_loc;
            while radius <= max_radius {
                let x = ox + ((angle as f64).sin() * (radius as f64)) as i32;
                let z = oz + ((angle as f64).cos() * (radius as f64)) as i32;
                let fit = self.eval_spawn_fitness(&mut samplers, x, z);
                if fit < best_fit {
                    best_fit = fit;
                    best_loc = (x, z);
                }
                angle += radius_inc / radius;
                if (angle as f64) > std::f64::consts::TAU {
                    angle = 0.0f32;
                    radius += radius_inc;
                }
            }
        }

        self.put_samplers(samplers);
        best_loc
    }

    #[inline]
    fn eval_spawn_fitness(&self, samplers: &mut Samplers<'_>, block_x: i32, block_z: i32) -> i64 {
        #[inline(always)]
        fn span_dist(min: i64, max: i64, v: i64) -> i64 {
            let above = v - max;
            if above > 0 { above } else { (min - v).max(0) }
        }
        #[inline(always)]
        fn sq(v: i64) -> i64 {
            v.saturating_mul(v)
        }
        // `QuartPos.toBlock(QuartPos.fromBlock(coord))`
        let qx = (block_x >> 2) << 2;
        let qz = (block_z >> 2) << 2;
        let t = climate::quantize(samplers.value(self.router.temperature, qx, 0, qz));
        let h = climate::quantize(samplers.value(self.router.vegetation, qx, 0, qz));
        let c = climate::quantize(samplers.value(self.router.continents, qx, 0, qz));
        let e = climate::quantize(samplers.value(self.router.erosion, qx, 0, qz));
        let w = climate::quantize(samplers.value(self.router.ridges, qx, 0, qz));

        let min_fitness = if self.spawn_targets.is_empty() {
            0i64
        } else {
            let mut best = i64::MAX;
            for tgt in &self.spawn_targets {
                let f = sq(span_dist(tgt[0].0, tgt[0].1, t))
                    .saturating_add(sq(span_dist(tgt[1].0, tgt[1].1, h)))
                    .saturating_add(sq(span_dist(tgt[2].0, tgt[2].1, c)))
                    .saturating_add(sq(span_dist(tgt[3].0, tgt[3].1, e)))
                    .saturating_add(sq(span_dist(tgt[4].0, tgt[4].1, w)));
                if f < best {
                    best = f;
                }
            }
            best
        };

        let dist_bias = sq(i64::from(block_x)).saturating_add(sq(i64::from(block_z)));
        min_fitness.saturating_mul(2048i64 * 2048i64).saturating_add(dist_bias)
    }

    /// Vanilla `BiomeSource.findClosestBiome3d`: searches outward in concentric rings on an
    /// `h_step`-block horizontal grid and `v_step`-block vertical grid around `(sx, sy, sz)`
    /// within `radius` blocks without generating any chunks. `wanted` is indexed by `biome_names()`.
    pub fn find_closest_biome(
        &self,
        sx: i32,
        sy: i32,
        sz: i32,
        radius: i32,
        h_step: i32,
        v_step: i32,
        wanted: &[bool],
    ) -> Option<([i32; 3], u16)> {
        if let Some(b) = self.biomes.fixed_biome() {
            let clamped_sy = sy.clamp(self.min_y, self.min_y + self.height - 1);
            return wanted.get(b as usize).copied().unwrap_or(false).then_some(([sx, clamped_sy, sz], b));
        }
        let h_step = h_step.max(4);
        let v_step = v_step.max(4);
        let steps = radius / h_step;
        let max_y = self.min_y + self.height - 1;
        // Precompute vertical sample heights ordered closest to `sy`: 0, +v_step, -v_step, ...
        let mut ys = Vec::with_capacity(8);
        let clamped_sy = sy.clamp(self.min_y, max_y);
        ys.push(clamped_sy);
        let mut dy = v_step;
        while clamped_sy + dy <= max_y || clamped_sy - dy >= self.min_y {
            if clamped_sy + dy <= max_y {
                ys.push(clamped_sy + dy);
            }
            if clamped_sy - dy >= self.min_y {
                ys.push(clamped_sy - dy);
            }
            dy += v_step;
        }
        let mut samplers = self.take_samplers();
        let r2_max = i64::from(radius) * i64::from(radius);
        let mut best: Option<(i64, [i32; 3], u16)> = None;
        let mut hint: Option<u32> = None;
        let sample_col = |samplers: &mut Samplers<'_>, hint: &mut Option<u32>, wx: i32, wz: i32| -> Option<(i32, u16)> {
            if let Some(bi) = self.biomes.sample_non_multi_noise_point(wx >> 2, clamped_sy >> 2, wz >> 2, |ex, ey, ez| {
                samplers.value(self.router.erosion, ex, ey, ez)
            }) {
                return wanted.get(bi as usize).copied().unwrap_or(false).then_some((clamped_sy, bi));
            }
            let qx = (wx >> 2) << 2;
            let qz = (wz >> 2) << 2;
            let t = samplers.value(self.router.temperature, qx, 0, qz);
            let h = samplers.value(self.router.vegetation, qx, 0, qz);
            let c = samplers.value(self.router.continents, qx, 0, qz);
            let e = samplers.value(self.router.erosion, qx, 0, qz);
            let w = samplers.value(self.router.ridges, qx, 0, qz);
            if self.climate_y_free[4] {
                let d = samplers.value(self.router.depth, qx, 0, qz);
                let target = Biomes::target(t, h, c, e, d, w);
                let bi = self.biomes.list.find_with_hint(&target, hint);
                return wanted.get(bi as usize).copied().unwrap_or(false).then_some((clamped_sy, bi));
            }
            for &wy in &ys {
                let qy = (wy >> 2) << 2;
                let d = samplers.value(self.router.depth, qx, qy, qz);
                let target = Biomes::target(t, h, c, e, d, w);
                let bi = self.biomes.list.find_with_hint(&target, hint);
                if wanted.get(bi as usize).copied().unwrap_or(false) {
                    return Some((wy, bi));
                }
            }
            None
        };
        for ring in 0..=steps {
            let ring_dist = i64::from(ring) * i64::from(h_step);
            if let Some((best_d2, _, _)) = best {
                if ring_dist * ring_dist >= best_d2 {
                    break;
                }
            }
            for gx in -ring..=ring {
                for gz in -ring..=ring {
                    if gx.abs() != ring && gz.abs() != ring {
                        continue;
                    }
                    let dx = i64::from(gx) * i64::from(h_step);
                    let dz = i64::from(gz) * i64::from(h_step);
                    let d2 = dx * dx + dz * dz;
                    if d2 > r2_max {
                        continue;
                    }
                    if let Some((best_d2, _, _)) = best {
                        if d2 >= best_d2 {
                            continue;
                        }
                    }
                    let wx = sx.saturating_add(dx as i32);
                    let wz = sz.saturating_add(dz as i32);
                    if let Some((wy, bi)) = sample_col(&mut samplers, &mut hint, wx, wz) {
                        best = Some((d2, [wx, wy, wz], bi));
                    }
                }
            }
        }
        self.put_samplers(samplers);
        best.map(|(_, pos, bi)| (pos, bi))
    }

    /// Generates chunk `(cx, cz)`.
    pub fn generate(&self, cx: i32, cz: i32) -> ChunkBlocks {
        self.generate_stages(cx, cz, false, false, true).0
    }

    /// Generates chunk `(cx, cz)` using an active chunk-boundary [`crate::blending::Blender`].
    pub fn generate_with_blender(&self, cx: i32, cz: i32, blender: Option<Arc<crate::blending::Blender>>) -> ChunkBlocks {
        self.generate_stages_with_blender::<NoAdjuster>(cx, cz, false, false, true, None, None, blender).0
    }

    /// `generate` plus `applyCarvers` (see `crate::carver`). Returns the carved chunk and its carving mask.
    pub fn generate_carved(&self, cx: i32, cz: i32) -> (ChunkBlocks, CarvingMask) {
        let (chunk, mask, _, _) = self.generate_stages(cx, cz, true, true, true);
        (chunk, mask.expect("carving mask"))
    }

    pub(crate) fn generate_carved_with_heights(
        &self,
        cx: i32,
        cz: i32,
        tags: &crate::feature::region::Tags,
        include_palettes: bool,
    ) -> (ChunkBlocks, [u128; 2], Arc<[i32; 512]>, Box<[i32; 1024]>, i32) {
        self.generate_carved_with_heights_and_beardifier::<NoAdjuster>(cx, cz, tags, include_palettes, None)
    }

    pub(crate) fn generate_carved_with_heights_and_beardifier<A: DensityAdjuster>(
        &self,
        cx: i32,
        cz: i32,
        tags: &crate::feature::region::Tags,
        include_palettes: bool,
        beardifier: Option<&A>,
    ) -> (ChunkBlocks, [u128; 2], Arc<[i32; 512]>, Box<[i32; 1024]>, i32) {
        self.generate_carved_with_heights_and_beardifier_and_blender(cx, cz, tags, include_palettes, beardifier, None)
    }

    pub(crate) fn generate_carved_with_heights_and_beardifier_and_blender<A: DensityAdjuster>(
        &self,
        cx: i32,
        cz: i32,
        tags: &crate::feature::region::Tags,
        include_palettes: bool,
        beardifier: Option<&A>,
        blender: Option<Arc<crate::blending::Blender>>,
    ) -> (ChunkBlocks, [u128; 2], Arc<[i32; 512]>, Box<[i32; 1024]>, i32) {
        let (chunk, _, biome_mask, primed) =
            self.generate_stages_with_blender(cx, cz, true, false, include_palettes, Some(tags), beardifier, blender);
        let (wg, finals, max_ocean) = primed.expect("primed heights");
        (chunk, biome_mask, wg, finals, max_ocean)
    }

    fn generate_stages(
        &self,
        cx: i32,
        cz: i32,
        carve: bool,
        keep_mask: bool,
        include_palettes: bool,
    ) -> (ChunkBlocks, Option<CarvingMask>, [u128; 2], Option<(Arc<[i32; 512]>, Box<[i32; 1024]>, i32)>) {
        self.generate_stages_inner::<NoAdjuster>(cx, cz, carve, keep_mask, include_palettes, None, None)
    }

    /// Shared body of `generate` and `generate_carved`. With `carve`, the carver step runs after the
    /// surface step, on the same blocks and heights (`ChunkGenerator.applyCarvers`).
    #[allow(clippy::too_many_arguments)]
    fn generate_stages_inner<A: DensityAdjuster>(
        &self,
        cx: i32,
        cz: i32,
        carve: bool,
        keep_mask: bool,
        include_palettes: bool,
        height_tags: Option<&crate::feature::region::Tags>,
        beardifier: Option<&A>,
    ) -> (ChunkBlocks, Option<CarvingMask>, [u128; 2], Option<(Arc<[i32; 512]>, Box<[i32; 1024]>, i32)>) {
        self.generate_stages_with_blender(cx, cz, carve, keep_mask, include_palettes, height_tags, beardifier, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn generate_stages_with_blender<A: DensityAdjuster>(
        &self,
        cx: i32,
        cz: i32,
        carve: bool,
        keep_mask: bool,
        include_palettes: bool,
        height_tags: Option<&crate::feature::region::Tags>,
        beardifier: Option<&A>,
        blender: Option<Arc<crate::blending::Blender>>,
    ) -> (ChunkBlocks, Option<CarvingMask>, [u128; 2], Option<(Arc<[i32; 512]>, Box<[i32; 1024]>, i32)>) {
        let mut samplers = self.take_samplers();
        let has_blender = blender.is_some();
        if let Some(ref b) = blender {
            samplers.ctx.attach_samplers(Some(Arc::clone(b)), None);
        }
        let noise_min_y = self.noise_min_y;
        let noise_height = self.noise_height;
        let noise_max_y = noise_min_y + noise_height - 1;
        let full = Vol::new(16, noise_height.max(1), 16, cx * 16, noise_min_y, cz * 16);
        let column_count = (self.height as usize) * 256;
        let biome_map = BiomeMap::new(self, cx, cz);

        // NoiseChunk: the aquifer prefills its surface-level grid from cached per-chunk surface levels.
        let mut aq = aquifer::Aquifer::new(self, &biome_map, &self.aquifer, &self.global_fluid, self.aquifer_rng, &full);

        // doFill: final density over the clamped noise volume, then the aquifer picks each block.
        let mut density = samplers.ctx.take_buf(full.size());
        if noise_height > 0 {
            samplers.volume(self.router.final_density, &full, &mut density);
            if let Some(b) = beardifier {
                if let Some((min_x, b_min_y, min_z, max_x, b_max_y, max_z)) = b.affected_box() {
                    let bx0 = (min_x - cx * 16).max(0);
                    let bx1 = (max_x - cx * 16).min(15);
                    let bz0 = (min_z - cz * 16).max(0);
                    let bz1 = (max_z - cz * 16).min(15);
                    let by0 = b_min_y.max(noise_min_y);
                    let by1 = b_max_y.min(noise_max_y);
                    if bx0 <= bx1 && bz0 <= bz1 && by0 <= by1 {
                        for z in bz0..=bz1 {
                            let wz = cz * 16 + z;
                            for x in bx0..=bx1 {
                                let wx = cx * 16 + x;
                                let col_base = full.index(x, 0, z);
                                for y in by0..=by1 {
                                    let d = b.sample(wx, y, wz);
                                    if d != 0.0 {
                                        density[col_base + (y - noise_min_y) as usize] += d;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let mut col_blocks = COL_BLOCKS_POOL
            .try_with(|p| p.borrow_mut().pop())
            .ok()
            .flatten()
            .unwrap_or_else(|| vec![AIR.0; column_count]);
        if col_blocks.len() != column_count {
            col_blocks.resize(column_count, AIR.0);
        }
        // WORLD_SURFACE_WG first-available heights, indexed x * 16 + z.
        let mut heights = [self.min_y; 256];
        let lava_y = (-54).min(self.sea_level);
        let min_y = self.min_y;
        let stone = self.ids.stone.0;
        let water = self.global_fluid.sea.state.0;
        let has_sea_fluid = self.global_fluid.sea.state != AIR;
        let lava = self.ids.lava.0;
        let h_usize = self.height as usize;
        let nh_usize = noise_height as usize;
        let y_shift = (noise_min_y - min_y).max(0) as usize;
        #[cfg(target_arch = "x86_64")]
        let avx2 = crate::noise::has_avx2();

        if noise_height <= 0 {
            col_blocks.fill(AIR.0);
        } else {
            for z in 0..16 {
                for x in 0..16 {
                    let col = (x * 16 + z) as usize;
                    let col_base = full.index(x, 0, z);
                    let col_dens = &density[col_base..col_base + nh_usize];
                    let xz_off = z as usize * 16 + x as usize;
                    let col_slice = &mut col_blocks[xz_off * h_usize..(xz_off + 1) * h_usize];
                    if y_shift > 0 {
                        col_slice[..y_shift].fill(AIR.0);
                    }
                    if y_shift + nh_usize < h_usize {
                        col_slice[y_shift + nh_usize..h_usize].fill(AIR.0);
                    }
                    let wx = cx * 16 + x;
                    let wz = cz * 16 + z;
                    let col_skip = if self.aquifers_enabled { aq.column_skip_y(wx, wz) } else { noise_min_y - 1 };
                    let mut top_y = min_y;

                    let sea_top_bound = if has_sea_fluid { self.sea_level - 1 } else { lava_y - 1 };
                    let sky_start = (col_skip.max(sea_top_bound) + 1).max(noise_min_y);
                    let sky_nrel = (sky_start - noise_min_y).max(0) as usize;
                    if sky_nrel < nh_usize {
                        col_slice[y_shift + sky_nrel..y_shift + nh_usize].fill(AIR.0);
                    }
                    let mut y = noise_max_y;
                    while y >= sky_start + 7 {
                        let nrel = (y - noise_min_y) as usize;
                        #[cfg(target_arch = "x86_64")]
                        let mask = if avx2 {
                            unsafe { any_gt_zero_8_avx2(col_dens.as_ptr().add(nrel - 7)) }
                        } else {
                            let s = &col_dens[nrel - 7..=nrel];
                            ((s[0] > 0.0) as u32)
                                | (((s[1] > 0.0) as u32) << 1)
                                | (((s[2] > 0.0) as u32) << 2)
                                | (((s[3] > 0.0) as u32) << 3)
                                | (((s[4] > 0.0) as u32) << 4)
                                | (((s[5] > 0.0) as u32) << 5)
                                | (((s[6] > 0.0) as u32) << 6)
                                | (((s[7] > 0.0) as u32) << 7)
                        };
                        #[cfg(not(target_arch = "x86_64"))]
                        let mask = {
                            let s = &col_dens[nrel - 7..=nrel];
                            ((s[0] > 0.0) as u32)
                                | (((s[1] > 0.0) as u32) << 1)
                                | (((s[2] > 0.0) as u32) << 2)
                                | (((s[3] > 0.0) as u32) << 3)
                                | (((s[4] > 0.0) as u32) << 4)
                                | (((s[5] > 0.0) as u32) << 5)
                                | (((s[6] > 0.0) as u32) << 6)
                                | (((s[7] > 0.0) as u32) << 7)
                        };
                        if mask != 0 {
                            for k in 0..8 {
                                if (mask & (1u32 << (7 - k))) != 0 {
                                    let yy = y - k as i32;
                                    col_slice[y_shift + nrel - k] = stone;
                                    if yy >= top_y {
                                        top_y = yy + 1;
                                    }
                                }
                            }
                        }
                        y -= 8;
                    }
                    while y >= sky_start {
                        let nrel = (y - noise_min_y) as usize;
                        if col_dens[nrel] > 0.0 {
                            col_slice[y_shift + nrel] = stone;
                            if y >= top_y {
                                top_y = y + 1;
                            }
                        }
                        y -= 1;
                    }

                    if has_sea_fluid {
                        let water_top = (self.sea_level - 1).min(noise_max_y);
                        let water_bot = (col_skip + 1).max(lava_y).max(noise_min_y);
                        if water_top >= water_bot {
                            if water_top >= top_y {
                                top_y = water_top + 1;
                            }
                            let r0 = (water_bot - noise_min_y) as usize;
                            let r1 = (water_top - noise_min_y) as usize;
                            for nrel in r0..=r1 {
                                col_slice[y_shift + nrel] = if col_dens[nrel] > 0.0 { stone } else { water };
                            }
                        }
                    }

                    let mid_top = col_skip.min(noise_max_y);
                    let mid_bot = lava_y.max(noise_min_y);
                    if mid_top >= mid_bot {
                        for y in (mid_bot..=mid_top).rev() {
                            let nrel = (y - noise_min_y) as usize;
                            let d = col_dens[nrel];
                            if d > 0.0 {
                                col_slice[y_shift + nrel] = stone;
                                if y >= top_y {
                                    top_y = y + 1;
                                }
                            } else if let Some(st) = aq.compute_substance_mid(self, &mut samplers, wx, y, wz, d as f64) {
                                col_slice[y_shift + nrel] = st.0;
                                if st != AIR && y >= top_y {
                                    top_y = y + 1;
                                }
                            } else {
                                col_slice[y_shift + nrel] = stone;
                                if y >= top_y {
                                    top_y = y + 1;
                                }
                            }
                        }
                    }

                    let bot_top = (lava_y - 1).min(noise_max_y);
                    if bot_top >= noise_min_y {
                        if bot_top >= top_y {
                            top_y = bot_top + 1;
                        }
                        let r1 = (bot_top - noise_min_y) as usize;
                        for nrel in 0..=r1 {
                            col_slice[y_shift + nrel] = if col_dens[nrel] > 0.0 { stone } else { lava };
                        }
                    }
                    heights[col] = top_y;
                }
            }
        }
        samplers.ctx.put_buf(density);

        let mut prelim: Option<Vec<f32>> = None;
        surface::build(self, &mut samplers, &biome_map, cx, cz, &mut col_blocks, &mut heights, &mut prelim);

        let mask = if carve {
            if keep_mask {
                Some(crate::carver::apply_carvers(self, &mut aq, &mut samplers, &mut prelim, cx, cz, &mut col_blocks, &mut heights, &biome_map))
            } else {
                crate::carver::apply_carvers_discard_mask(self, &mut aq, &mut samplers, &mut prelim, cx, cz, &mut col_blocks, &mut heights, &biome_map);
                None
            }
        } else {
            None
        };
        let max_surface_y = heights.iter().copied().max().unwrap_or(min_y);
        let max_rel = (max_surface_y - min_y).clamp(0, self.height) as usize;
        let primed = height_tags.map(|tags| {
            crate::feature::heightmap::prime_proto_heights_col_major(&col_blocks, &heights, tags, min_y, self.height)
        });
        let mut blocks = Vec::with_capacity(column_count);
        #[allow(clippy::uninit_vec)]
        unsafe {
            blocks.set_len(column_count);
        }
        let mut tile = [[0u16; 16]; 16];
        for c0 in (0..256).step_by(16) {
            for y0 in (0..max_rel).step_by(16) {
                let ny = (max_rel - y0).min(16);
                for dc in 0..16 {
                    let src = &col_blocks[(c0 + dc) * h_usize + y0..(c0 + dc) * h_usize + y0 + ny];
                    for dy in 0..ny {
                        tile[dy][dc] = src[dy];
                    }
                }
                for dy in 0..ny {
                    let dst = (y0 + dy) * 256 + c0;
                    blocks[dst..dst + 16].copy_from_slice(&tile[dy]);
                }
            }
        }
        blocks[max_rel * 256..column_count].fill(AIR.0);
        let _ = COL_BLOCKS_POOL.try_with(|p| {
            let mut p = p.borrow_mut();
            if p.len() < 4 {
                p.push(col_blocks);
            }
        });
        if let Some(buf) = prelim {
            samplers.ctx.put_buf(buf);
        }
        drop(aq);
        if has_blender {
            samplers.ctx.attach_samplers(None, None);
        }
        self.put_samplers(samplers);

        // Output.
        let mut biomes = vec![0u16; (self.height as usize / 4) * 16];
        let own = &biome_map.climates[4].biomes;
        let mut center_biome_mask = biome_map.climates[4].biome_mask;
        let qy_count = self.height / 4;
        let min_qy = self.min_y / 4;
        for qy in 0..qy_count {
            for qz in 0..4 {
                for qx in 0..4 {
                    let mut b = own[grid_index(qy_count, qx, qy, qz)];
                    if let Some(ref bl) = blender {
                        if let Some(name) = bl.blend_biome(cx * 4 + qx, min_qy + qy, cz * 4 + qz) {
                            let short = name.strip_prefix("minecraft:").unwrap_or(name);
                            if let Some(idx) = self.biomes.names.iter().position(|n| {
                                let ns = n.strip_prefix("minecraft:").unwrap_or(n);
                                ns == short
                            }) {
                                b = idx as u16;
                                let bit = idx;
                                if bit < 128 {
                                    center_biome_mask[0] |= 1u128 << bit;
                                } else if bit < 256 {
                                    center_biome_mask[1] |= 1u128 << (bit - 128);
                                }
                            }
                        }
                    }
                    biomes[((qy * 4 + qz) * 4 + qx) as usize] = b;
                }
            }
        }
        let chunk = ChunkBlocks {
            min_y: self.min_y,
            height: self.height,
            palette: if include_palettes { self.interner.names().to_vec() } else { Vec::new() },
            blocks,
            biome_palette: if include_palettes { self.biomes.names.clone() } else { Vec::new() },
            biomes,
        };
        (chunk, mask, center_biome_mask, primed)
    }
}

fn parse_spawn_targets(v: Option<&Value>) -> Vec<[(i64, i64); 5]> {
    let Some(arr) = v.and_then(Value::as_array) else { return Vec::new() };
    let mut out = Vec::with_capacity(arr.len());
    let parse_span = |obj: &Value, key: &str| -> (i64, i64) {
        match obj.get(key) {
            Some(Value::Number(n)) => {
                let q = climate::quantize(n.as_f64().unwrap_or(0.0) as f32);
                (q, q)
            }
            Some(Value::Array(a)) if a.len() == 2 => (
                climate::quantize(a[0].as_f64().unwrap_or(0.0) as f32),
                climate::quantize(a[1].as_f64().unwrap_or(0.0) as f32),
            ),
            _ => (-10_000, 10_000),
        }
    };
    for item in arr {
        out.push([
            parse_span(item, "temperature"),
            parse_span(item, "humidity"),
            parse_span(item, "continentalness"),
            parse_span(item, "erosion"),
            parse_span(item, "weirdness"),
        ]);
    }
    out
}

#[cfg(test)]
mod identity_test {
    /// Proto output (blocks, biomes, palette) of a few chunks across the seed space, pinned by SHA-256.
    /// Proto speedups must keep these digests: the values were taken before the biome-grid cache, the flat
    /// climate layer and the surface memo, and stayed the same through them.
    #[test]
    fn proto_digests_are_pinned() {
        let o = super::Overworld::new(-4172144997902289642);
        let mut got = Vec::new();
        for (cx, cz) in [(-100, -150), (11, -150), (159, -97), (-63, 9), (85, 115), (122, 168)] {
            let (c, _mask) = o.generate_carved(cx, cz);
            let mut bytes = Vec::with_capacity(c.blocks.len() * 2 + c.biomes.len() * 2);
            for v in c.blocks.iter().chain(&c.biomes) {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            for n in c.palette.iter().chain(&c.biome_palette) {
                bytes.extend_from_slice(n.as_bytes());
                bytes.push(0);
            }
            let d = super::sha256::digest(&bytes);
            got.push(d[..8].iter().map(|b| format!("{b:02x}")).collect::<String>());
        }
        let expect: [&str; 6] = EXPECT;
        assert_eq!(got, expect);
    }

    const EXPECT: [&str; 6] = [
        "89ce27308f973a84",
        "d1dc17a7246728c4",
        "80001516c4240c5d",
        "20065323724d1e95",
        "cfa449213e22e488",
        "0f2aaa8caa75aa1b",
    ];
}

#[cfg(test)]
mod y_free_test {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn climate_fields_except_depth_are_flat() {
        let o = Overworld::new(1);
        assert_eq!(o.climate_y_free, [true, true, true, true, false, true]);
    }

    #[test]
    fn world_presets_compile_and_generate_distinct_terrain() {
        let normal = Overworld::with_preset(42, WorldPreset::Normal, None);
        let amplified = Overworld::with_preset(42, WorldPreset::Amplified, None);
        let large = Overworld::with_preset(42, WorldPreset::LargeBiomes, None);
        let single = Overworld::with_preset(42, WorldPreset::SingleBiomeSurface, Some("minecraft:desert"));
        let caves = Overworld::with_preset(42, WorldPreset::Caves, None);
        let floating = Overworld::with_preset(42, WorldPreset::FloatingIslands, None);

        let cn = normal.generate(0, 0);
        let ca = amplified.generate(0, 0);
        let cl = large.generate(0, 0);
        let cs = single.generate(0, 0);
        let cc = caves.generate(0, 0);
        let cf = floating.generate(0, 0);

        assert_eq!(cn.height, 384);
        assert_eq!(ca.height, 384);
        assert_eq!(cl.height, 384);
        assert_eq!(caves.noise_height(), 192);
        assert_eq!(floating.noise_height(), 256);
        assert_eq!(cc.height, 384);
        assert_eq!(cf.height, 384);
        assert_ne!(cn.blocks, ca.blocks, "amplified terrain must differ from normal");
        assert_ne!(cn.blocks, cl.blocks, "large_biomes terrain must differ from normal");
        assert!(cs.biomes.iter().all(|&b| cs.biome_palette[b as usize] == "minecraft:desert"));
    }

    #[test]
    fn blender_and_beardifier_density_nodes_evaluate_dynamically() {
        let mut b = Builder::new(7);
        let alpha = b.df(&serde_json::json!({"type": "minecraft:blend_alpha"})).unwrap();
        let offset = b.df(&serde_json::json!({"type": "minecraft:blend_offset"})).unwrap();
        let bdens = b.df(&serde_json::json!({"type": "minecraft:blend_density", "input": -1.0})).unwrap();
        let beard = b.df(&serde_json::json!({"type": "minecraft:beardifier"})).unwrap();
        let tree = b.into_tree();

        // Plain context matches vanilla defaults (1.0 / 0.0 / passthrough / 0.0).
        let mut ctx = Ctx::uncached();
        assert_eq!(tree.value(alpha, &mut ctx, 16, 64, 8), 1.0);
        assert_eq!(tree.value(offset, &mut ctx, 16, 64, 8), 0.0);
        assert_eq!(tree.value(bdens, &mut ctx, 16, 64, 8), -1.0);
        assert_eq!(tree.value(beard, &mut ctx, 0, 64, 0), 0.0);

        // Active Blender modifies alpha, offset, and blend_density smoothly near old chunk (0, 0).
        let mut bd = crate::blending::BlendingData::from_surface_heights(-4, 20, [96.0; 16]);
        let col = vec![1.0f64; bd.cell_count_per_column()];
        for s in &mut bd.densities {
            *s = Some(col.clone());
        }
        let mut blender = crate::blending::Blender::empty();
        blender.insert(0, 0, bd);
        let blender = Arc::new(blender);
        ctx.attach_samplers(Some(Arc::clone(&blender)), None);
        assert!(tree.value(alpha, &mut ctx, 16, 64, 8) < 0.5);
        assert!((tree.value(offset, &mut ctx, 16, 64, 8) - crate::blending::Blender::height_to_offset(96.0) as f32).abs() < 1e-6);
        assert!(tree.value(bdens, &mut ctx, 16, 64, 8) > -0.5);

        // Active Beardifier modifies the `beardifier` node dynamically!
        let bf = crate::structure::beardifier::Beardifier::from_parts(
            vec![crate::structure::beardifier::Rigid {
                bb: crate::structure::geom::BoundingBox::new(0, 60, 0, 4, 64, 4),
                adjustment: crate::structure::beardifier::TerrainAdjustment::BeardThin,
                ground_level_delta: 0,
            }],
            Vec::new(),
        );
        ctx.attach_samplers(Some(blender), Some(Arc::new(bf)));
        assert!(tree.value(beard, &mut ctx, 2, 59, 2) > 0.0);
    }
}
