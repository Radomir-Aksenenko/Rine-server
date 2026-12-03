//! Survival terrain generator. No structures, no dependencies beyond rine-data.
//!
//! A chunk is a pure function of (seed, chunk pos). Trees are the only feature that
//! crosses chunk borders: each chunk recomputes the trees of its 3x3 neighbourhood
//! from hashes and writes only the cells it owns, so chunks can run in parallel.

mod biome;
mod decor;
pub mod end;
mod grid;
pub mod nether;
mod nether_decor;
mod noise;
mod ores;
pub mod presets;
mod slots;
mod terrain;
mod trees;

use crate::chunk::{Chunk, ChunkPos, MIN_Y, SECTIONS};
use crate::dim::DimensionId;
use std::sync::Arc;
use biome::{Biome, BIOME_COUNT};
use grid::Grid;
use terrain::{Column, Noises};

/// Sea level of the survival generator.
pub(crate) const SEA_LEVEL: i32 = 63;

/// Resolved block state ids and biome-independent lookup tables.
pub struct Ids {
    pub air: u16,
    pub stone: u16,
    pub deepslate: u16,
    pub bedrock: u16,
    pub water: u16,
    pub lava: u16,
    pub ice: u16,
    pub grass: u16,
    pub grass_snowy: u16,
    pub dirt: u16,
    pub sand: u16,
    pub sandstone: u16,
    pub gravel: u16,
    pub snow_block: u16,
    pub snow_layer: u16,
    pub short_grass: u16,
    pub tall_lower: u16,
    pub tall_upper: u16,
    pub flowers: [u16; 5],
    pub dead_bush: u16,
    pub cactus: u16,
    pub sugar_cane: u16,
    pub pumpkin: u16,
    /// dirt, gravel, granite, diorite, andesite, tuff
    pub blobs: [u16; 6],
    /// coal, iron, copper, gold, redstone, lapis, diamond, emerald
    pub ore_stone: [u16; 8],
    pub ore_deep: [u16; 8],
    /// Indexed by `trees::Kind`.
    pub logs: [u16; 6],
    pub leaves: [u16; 6],
}

struct OverworldGen {
    /// Bit-exact vanilla terrain, biomes and surface (rine-worldgen).
    vanilla: Arc<rine_worldgen::Overworld>,
    vegetation: Option<rine_worldgen::pipeline::Pipeline>,
    /// Precomputed palette & biome tables when `vegetation` is active.
    vanilla_pal: Vec<u16>,
    vanilla_bmap: Vec<u8>,
    /// rine-worldgen palette string -> state id (same palette for every chunk).
    palette: parking_lot::RwLock<Vec<u16>>,
    /// rine-worldgen biome palette index -> synced biome registry id.
    biome_map: parking_lot::RwLock<Vec<u8>>,
    seed: u64,
    noise: Noises,
    ids: Ids,
    biome_ids: [u8; BIOME_COUNT],
    /// Synced biome id -> index in the rine-worldgen biome list (`u16::MAX` if not an overworld biome).
    biome_vanilla: Vec<u16>,
    /// Synced biome id -> `Biome.hasPrecipitation`.
    biome_precip: Vec<bool>,
    /// Chunks generated before the world asked for them (spawn search). With vanilla decoration a chunk
    /// cannot be generated twice, so they wait here for the world's request.
    reserved: parking_lot::Mutex<
        std::collections::HashMap<ChunkPos, (Chunk, Vec<(rine_protocol::BlockPos, u16)>, Vec<rine_protocol::nbt::Tag>)>,
    >,
}

enum Backend {
    Overworld(Box<OverworldGen>),
    Nether(Box<nether::NetherGenerator>, Arc<rine_worldgen::structure::engine::StructureEngine>),
    End(Box<end::EndGenerator>, Arc<rine_worldgen::structure::engine::StructureEngine>),
    Flat(Box<presets::FlatLevelSource>, Option<Arc<rine_worldgen::structure::engine::StructureEngine>>),
    Debug(Box<presets::DebugLevelSource>),
}

pub struct Generator {
    dim: DimensionId,
    options: presets::WorldOptions,
    backend: Backend,
}

const FLOWERS: [&str; 5] = ["dandelion", "poppy", "cornflower", "oxeye_daisy", "azure_bluet"];
const BLOB_NAMES: [&str; 6] = ["dirt", "gravel", "granite", "diorite", "andesite", "tuff"];
const ORE_NAMES: [&str; 8] = ["coal", "iron", "copper", "gold", "redstone", "lapis", "diamond", "emerald"];
const TREE_WOODS: [&str; 6] = ["oak", "oak", "birch", "spruce", "acacia", "jungle"];

impl Generator {
    /// Legacy fast generator (`vanilla_vegetation = false`) used by lightweight unit tests.
    /// Production server defaults to `vanilla_vegetation = true` (Vanilla 26.3 pipeline in `Config::default()`).
    pub fn new(seed: i64) -> Self {
        Self::with_options(seed, false)
    }

    /// `vanilla_vegetation`: when `true` (default in `Config`), runs the full Vanilla 26.3
    /// `rine-worldgen` decoration + carvers + structures pipeline. `false` selects the legacy
    /// fast test-only generator.
    pub fn with_options(seed: i64, vanilla_vegetation: bool) -> Self {
        Self::build(seed, vanilla_vegetation, None, rine_worldgen::WorldPreset::Normal, None, presets::WorldOptions::default())
    }

    /// As `with_options`, keeping the vanilla decoration frontier under `<world_dir>/worldgen`.
    pub fn for_world(seed: i64, vanilla_vegetation: bool, world_dir: &str) -> Self {
        Self::build(seed, vanilla_vegetation, Some(world_dir), rine_worldgen::WorldPreset::Normal, None, presets::WorldOptions::default())
    }

    /// Creates an Overworld generator for any Vanilla 26.3 noise preset (`Normal`, `Amplified`,
    /// `LargeBiomes`, `SingleBiomeSurface`, `Caves`, `FloatingIslands`) with `WorldOptions`.
    pub fn for_overworld_preset(
        seed: i64,
        vanilla_vegetation: bool,
        world_dir: Option<&str>,
        preset: rine_worldgen::WorldPreset,
        fixed_biome: Option<&str>,
        options: presets::WorldOptions,
    ) -> Self {
        Self::build(seed, vanilla_vegetation, world_dir, preset, fixed_biome, options)
    }

    #[inline]
    pub fn world_options(&self) -> presets::WorldOptions {
        self.options
    }

    /// Creates a Vanilla 26.3 Superflat (`FlatLevelSource`) generator.
    pub fn flat(settings: presets::FlatLevelGeneratorSettings) -> Self {
        Self::flat_with_options(0, settings, presets::WorldOptions::default())
    }

    /// Creates a Vanilla 26.3 Superflat (`FlatLevelSource`) generator with world seed & options.
    pub fn flat_with_options(
        seed: i64,
        settings: presets::FlatLevelGeneratorSettings,
        options: presets::WorldOptions,
    ) -> Self {
        let fl = presets::FlatLevelSource::with_seed(settings, seed);
        let has_overrides = fl.has_structure_overrides();
        let eng = if options.generate_structures && has_overrides {
            Some(Arc::new(rine_worldgen::structure::engine::StructureEngine::for_biomes(
                seed,
                &[fl.biome_name()],
            )))
        } else {
            None
        };
        Self {
            dim: DimensionId::Overworld,
            options,
            backend: Backend::Flat(Box::new(fl), eng),
        }
    }

    /// Creates a Vanilla 26.3 Debug Mode (`DebugLevelSource`) generator.
    pub fn debug() -> Self {
        Self {
            dim: DimensionId::Overworld,
            options: presets::WorldOptions { generate_structures: false, bonus_chest: false },
            backend: Backend::Debug(Box::new(presets::DebugLevelSource::new())),
        }
    }

    /// True if this generator uses `FlatLevelSource` (`CommonPlayerSpawnInfo.isFlat`).
    pub fn is_flat(&self) -> bool {
        matches!(self.backend, Backend::Flat(..))
    }

    /// True if this generator uses `DebugLevelSource` (`CommonPlayerSpawnInfo.isDebug`).
    pub fn is_debug(&self) -> bool {
        matches!(self.backend, Backend::Debug(_))
    }

    /// Creates the generator for `dim` (`Overworld`, `Nether`, or `End`).
    pub fn for_dim(seed: i64, vanilla_vegetation: bool, world_dir: &str, dim: DimensionId) -> Self {
        Self::for_dim_with_options(seed, vanilla_vegetation, world_dir, dim, presets::WorldOptions::default())
    }

    /// Creates the generator for `dim` with explicit `WorldOptions` (`generate_structures`, `bonus_chest`).
    pub fn for_dim_with_options(
        seed: i64,
        vanilla_vegetation: bool,
        world_dir: &str,
        dim: DimensionId,
        options: presets::WorldOptions,
    ) -> Self {
        match dim {
            DimensionId::Overworld => Self::build(seed, vanilla_vegetation, Some(world_dir), rine_worldgen::WorldPreset::Normal, None, options),
            DimensionId::Nether => Self {
                dim,
                options,
                backend: Backend::Nether(
                    Box::new(nether::NetherGenerator::new(seed)),
                    Arc::new(rine_worldgen::structure::engine::StructureEngine::for_biomes(
                        seed,
                        &nether::NetherGenerator::BIOME_NAMES,
                    )),
                ),
            },
            DimensionId::End => Self {
                dim,
                options,
                backend: Backend::End(
                    Box::new(end::EndGenerator::new(seed)),
                    Arc::new(rine_worldgen::structure::engine::StructureEngine::for_biomes(
                        seed,
                        &end::EndGenerator::BIOME_NAMES,
                    )),
                ),
            },
        }
    }

    #[cfg(test)]
    fn ow(&self) -> &OverworldGen {
        match &self.backend {
            Backend::Overworld(ow) => ow,
            _ => panic!("expected Overworld generator"),
        }
    }

    #[inline]
    pub fn dim(&self) -> DimensionId {
        self.dim
    }

    fn build(
        seed: i64,
        vanilla_vegetation: bool,
        world_dir: Option<&str>,
        preset: rine_worldgen::WorldPreset,
        fixed_biome: Option<&str>,
        options: presets::WorldOptions,
    ) -> Self {
        let data = rine_data::init();
        let b = &data.blocks;
        let reg = data.registries.synced("minecraft:worldgen/biome");
        let st = |s: &str| b.parse_state(s).unwrap_or_else(|| panic!("unknown block state {s}"));
        let dft = |n: &str| b.default_state(n);

        let mut biome_ids = [0u8; BIOME_COUNT];
        for (i, bm) in Biome::ALL.iter().enumerate() {
            biome_ids[i] = reg.id(bm.name()).unwrap_or_else(|| panic!("unknown biome {}", bm.name())) as u8;
        }

        let ids = Ids {
            air: dft("air"),
            stone: dft("stone"),
            deepslate: dft("deepslate"),
            bedrock: dft("bedrock"),
            water: dft("water"),
            lava: dft("lava"),
            ice: dft("ice"),
            grass: dft("grass_block"),
            grass_snowy: st("minecraft:grass_block[snowy=true]"),
            dirt: dft("dirt"),
            sand: dft("sand"),
            sandstone: dft("sandstone"),
            gravel: dft("gravel"),
            snow_block: dft("snow_block"),
            snow_layer: st("minecraft:snow[layers=1]"),
            short_grass: dft("short_grass"),
            tall_lower: st("minecraft:tall_grass[half=lower]"),
            tall_upper: st("minecraft:tall_grass[half=upper]"),
            flowers: FLOWERS.map(|n| dft(n)),
            dead_bush: dft("dead_bush"),
            cactus: dft("cactus"),
            sugar_cane: dft("sugar_cane"),
            pumpkin: dft("pumpkin"),
            blobs: BLOB_NAMES.map(|n| dft(n)),
            ore_stone: ORE_NAMES.map(|n| st(&format!("minecraft:{n}_ore"))),
            ore_deep: ORE_NAMES.map(|n| st(&format!("minecraft:deepslate_{n}_ore"))),
            logs: TREE_WOODS.map(|w| st(&format!("minecraft:{w}_log[axis=y]"))),
            leaves: TREE_WOODS
                .map(|w| st(&format!("minecraft:{w}_leaves[distance=1,persistent=false,waterlogged=false]"))),
        };

        // Overworld biomes with `has_precipitation: false` in the 26.3 worldgen/biome JSON.
        const NO_PRECIPITATION: [&str; 7] = [
            "minecraft:badlands",
            "minecraft:desert",
            "minecraft:eroded_badlands",
            "minecraft:savanna",
            "minecraft:savanna_plateau",
            "minecraft:windswept_savanna",
            "minecraft:wooded_badlands",
        ];
        let vanilla = Arc::new(rine_worldgen::Overworld::with_preset(seed, preset, fixed_biome));
        let vegetation = if !vanilla_vegetation {
            None
        } else {
            match rine_worldgen::pipeline::Pipeline::vanilla(Arc::clone(&vanilla)) {
                Ok(mut pipeline) => Some({
                    if !options.generate_structures {
                        pipeline = pipeline.without_structures();
                    }
                    let skipped = pipeline.skipped();
                    if !skipped.is_empty() {
                        let names: Vec<&str> = skipped.iter().map(|s| s.split_once(": ").map_or(s.as_str(), |(n, _)| n)).collect();
                        eprintln!("worldgen: {} vanilla placed features are not ported yet and are skipped: {}", names.len(), names.join(", "));
                    }
                    match world_dir {
                    Some(dir) => pipeline.with_store(Box::new(slots::DiskSlots::open(dir))),
                    None => pipeline,
                    }
                }),
                Err(error) => {
                    // Loud: the world falls back to the legacy generator. `vanilla_pipeline_compiles` guards this.
                    eprintln!("ERROR: failed to compile vanilla decoration, using the legacy generator: {error}");
                    None
                }
            }
        };
        let mut biome_vanilla = vec![u16::MAX; 256];
        let mut biome_precip = vec![true; 256];
        for (i, name) in vanilla.biome_names().iter().enumerate() {
            if let Some(id) = reg.id(name).filter(|&id| id < 256) {
                biome_vanilla[id as usize] = i as u16;
                biome_precip[id as usize] = !NO_PRECIPITATION.contains(&name.as_str());
            }
        }

        let mut vanilla_pal = Vec::new();
        let mut vanilla_bmap = Vec::new();
        if let Some(p) = &vegetation {
            vanilla_pal = p
                .palette()
                .iter()
                .map(|name| {
                    b.parse_state(name).unwrap_or_else(|| {
                        let base = name.split('[').next().unwrap_or(name);
                        b.default_state(base)
                    })
                })
                .collect();
            vanilla_bmap = vanilla
                .biome_names()
                .iter()
                .map(|name| reg.id(name).unwrap_or(0) as u8)
                .collect();
        }

        Self {
            dim: DimensionId::Overworld,
            options,
            backend: Backend::Overworld(Box::new(OverworldGen {
                vanilla,
                vegetation,
                vanilla_pal,
                vanilla_bmap,
                palette: parking_lot::RwLock::new(Vec::new()),
                biome_map: parking_lot::RwLock::new(Vec::new()),
                seed: seed as u64,
                noise: Noises::new(seed as u64),
                ids,
                biome_ids,
                biome_vanilla,
                biome_precip,
                reserved: parking_lot::Mutex::new(std::collections::HashMap::new()),
            })),
        }
    }

    /// Generated chunks depend on the order they were requested in (vanilla decoration): the caller must
    /// save every generated chunk, since asking again does not rebuild the same chunk.
    pub fn saves_generated(&self) -> bool {
        match &self.backend {
            Backend::Overworld(ow) => ow.vegetation.is_some(),
            Backend::Nether(..) | Backend::End(..) | Backend::Flat(..) | Backend::Debug(..) => false,
        }
    }

    /// The world saved generated chunk `pos`: record it as final in the frontier store right away.
    pub fn chunk_saved(&self, pos: ChunkPos) {
        if let Backend::Overworld(ow) = &self.backend {
            if let Some(p) = &ow.vegetation {
                p.mark_stored(pos.x, pos.z);
            }
        }
    }

    /// Writes the decoration frontier. Call after the generated chunks are saved, at every world save.
    pub fn persist(&self) {
        if let Backend::Overworld(ow) = &self.backend {
            if let Some(p) = &ow.vegetation {
                p.persist();
            }
        }
    }

    /// `Biome.getTemperature(pos, seaLevel)` of a synced biome id at a block position (0.8 if unknown).
    pub fn temperature(&self, biome: u8, x: i32, y: i32, z: i32) -> f32 {
        match &self.backend {
            Backend::Overworld(ow) => match ow.biome_vanilla[biome as usize] {
                u16::MAX => 0.8,
                i => ow.vanilla.biome_temperature(i, x, y, z),
            },
            Backend::Nether(..) => 2.0,
            Backend::End(..) => 0.5,
            Backend::Flat(..) | Backend::Debug(..) => 0.8,
        }
    }

    /// `Biome.hasPrecipitation` of a synced biome id.
    pub fn has_precipitation(&self, biome: u8) -> bool {
        match &self.backend {
            Backend::Overworld(ow) => ow.biome_precip[biome as usize],
            Backend::Nether(..) | Backend::End(..) | Backend::Debug(..) => false,
            Backend::Flat(..) => true,
        }
    }

    pub fn bone_meal_biome_sample(&self, x: i32, y: i32, z: i32) -> (i32, i32, i32) {
        match &self.backend {
            Backend::Overworld(ow) => {
                let (qx, qy, qz) = ow.vanilla.biome_quart(x, y, z);
                (qx * 4, qy * 4, qz * 4)
            }
            Backend::Nether(..) | Backend::End(..) | Backend::Flat(..) | Backend::Debug(..) => {
                ((x >> 2) * 4, (y >> 2) * 4, (z >> 2) * 4)
            }
        }
    }

    /// Map palette names to state / biome ids, extending the caches as the
    /// (global, append-only) rine-worldgen palettes grow.
    fn map_palettes(ow: &OverworldGen, cb: &rine_worldgen::ChunkBlocks) -> (Vec<u16>, Vec<u8>) {
        let data = rine_data::get();
        {
            let p = ow.palette.read();
            let bm = ow.biome_map.read();
            if p.len() >= cb.palette.len() && bm.len() >= cb.biome_palette.len() {
                return (p.clone(), bm.clone());
            }
        }
        let mut p = ow.palette.write();
        for name in &cb.palette[p.len().min(cb.palette.len())..] {
            let id = data.blocks.parse_state(name).unwrap_or_else(|| {
                let base = name.split('[').next().unwrap_or(name);
                data.blocks.default_state(base)
            });
            p.push(id);
        }
        let reg = data.registries.synced("minecraft:worldgen/biome");
        let mut bm = ow.biome_map.write();
        for name in &cb.biome_palette[bm.len().min(cb.biome_palette.len())..] {
            bm.push(reg.id(name).unwrap_or(0) as u8);
        }
        (p.clone(), bm.clone())
    }

    /// Pure function of (seed, pos). Thread-safe.
    pub fn generate(&self, pos: ChunkPos) -> Chunk {
        self.generate_full(pos).0
    }

    pub fn generate_with_ticks(&self, pos: ChunkPos) -> (Chunk, Vec<(rine_protocol::BlockPos, u16)>) {
        let (c, ticks, _ents) = self.generate_full(pos);
        (c, ticks)
    }

    /// Generates a chunk along with its scheduled block ticks and any structure-spawned entity NBT tags.
    pub fn generate_full(&self, pos: ChunkPos) -> (Chunk, Vec<(rine_protocol::BlockPos, u16)>, Vec<rine_protocol::nbt::Tag>) {
        match &self.backend {
            Backend::Overworld(ow) => {
                if let Some(c) = ow.reserved.lock().remove(&pos) {
                    return c;
                }
                Self::generate_overworld_fresh(ow, pos)
            }
            Backend::Nether(ng, eng) => {
                if self.options.generate_structures {
                    let heights = DimHeights::Nether(ng);
                    let biome_fn = |p: (i32, i32, i32)| ng.biome_name_at(p.0, p.2);
                    let bf = eng.beardifier_for_chunk_with(&heights, &biome_fn, pos.x, pos.z);
                    let mut chunk = ng.generate_with_beardifier(pos, Some(&bf));
                    let (ticks, ents) = place_dim_structures(&mut chunk, ng.seed(), 32, eng, &heights, &biome_fn);
                    (chunk, ticks, ents)
                } else {
                    (ng.generate(pos), Vec::new(), Vec::new())
                }
            }
            Backend::End(eg, eng) => {
                if self.options.generate_structures {
                    let heights = DimHeights::End(eg);
                    let biome_fn = |p: (i32, i32, i32)| eg.biome_name_at(p.0, p.2);
                    let bf = eng.beardifier_for_chunk_with(&heights, &biome_fn, pos.x, pos.z);
                    // Vanilla step order: terrain & spikes/islands -> SURFACE_STRUCTURES (end_city) -> VEGETAL_DECORATION (chorus_plant).
                    let mut chunk = eg.generate_terrain_and_pre_structures(pos, Some(&bf));
                    let (ticks, ents) = place_dim_structures(&mut chunk, eg.seed(), 0, eng, &heights, &biome_fn);
                    eg.finish_vegetal_decoration(&mut chunk);
                    (chunk, ticks, ents)
                } else {
                    (eg.generate(pos), Vec::new(), Vec::new())
                }
            }
            Backend::Flat(fl, eng) => {
                let mut chunk = fl.generate(pos);
                if self.options.generate_structures {
                    if let Some(eng) = eng {
                        let heights = DimHeights::Flat(fl);
                        let bname = fl.biome_name();
                        let biome_fn = |_: (i32, i32, i32)| bname;
                        let (ticks, ents) = place_dim_structures_filtered(
                            &mut chunk,
                            fl.seed(),
                            SEA_LEVEL,
                            eng,
                            &heights,
                            &biome_fn,
                            &|sid| fl.allows_structure_id(sid),
                        );
                        return (chunk, ticks, ents);
                    }
                }
                (chunk, Vec::new(), Vec::new())
            }
            Backend::Debug(dbg) => (dbg.generate(pos), Vec::new(), Vec::new()),
        }
    }

    pub fn overworld(&self) -> Option<&Arc<rine_worldgen::Overworld>> {
        match &self.backend {
            Backend::Overworld(ow) => Some(&ow.vanilla),
            _ => None,
        }
    }

    /// Vanilla `/locate structure` across Overworld, Nether, The End, and Superflat.
    pub fn locate_structure(
        &self,
        wanted: &[String],
        origin: (i32, i32, i32),
        max_radius_chunks: i32,
    ) -> Option<(String, (i32, i32, i32))> {
        if !self.options.generate_structures {
            return None;
        }
        match &self.backend {
            Backend::Overworld(ow) => ow.vegetation.as_ref()?.locate_structure(wanted, origin, max_radius_chunks),
            Backend::Nether(ng, eng) => eng.locate_structure_with(
                &DimHeights::Nether(ng),
                &|p| ng.biome_name_at(p.0, p.2),
                wanted,
                origin,
                max_radius_chunks,
            ),
            Backend::End(eg, eng) => eng.locate_structure_with(
                &DimHeights::End(eg),
                &|p| eg.biome_name_at(p.0, p.2),
                wanted,
                origin,
                max_radius_chunks,
            ),
            Backend::Flat(fl, Some(eng)) => {
                let filtered: Vec<String> = wanted.iter().filter(|id| fl.allows_structure_id(id)).cloned().collect();
                if filtered.is_empty() {
                    return None;
                }
                let bname = fl.biome_name();
                eng.locate_structure_with(&DimHeights::Flat(fl), &|_| bname, &filtered, origin, max_radius_chunks)
            }
            Backend::Flat(_, None) | Backend::Debug(..) => None,
        }
    }

    /// Vanilla `BiomeSource.findClosestBiome3d` over unloaded terrain in all dimensions.
    /// `wanted_synced` is a 256-entry table indexed by synced biome registry id.
    pub fn find_closest_biome(
        &self,
        origin: [i32; 3],
        radius: i32,
        h_step: i32,
        v_step: i32,
        wanted_synced: &[bool],
    ) -> Option<([i32; 3], u8)> {
        let [sx, sy, sz] = origin;
        match &self.backend {
            Backend::Overworld(ow) => {
                let reg = rine_data::get().registries.synced("minecraft:worldgen/biome");
                let names = ow.vanilla.biome_names();
                let mut wanted_ow = vec![false; names.len()];
                let mut synced_of_ow = vec![0u8; names.len()];
                for (i, name) in names.iter().enumerate() {
                    if let Some(id) = reg.id(name).filter(|&id| id < 256) {
                        synced_of_ow[i] = id as u8;
                        wanted_ow[i] = wanted_synced.get(id as usize).copied().unwrap_or(false);
                    }
                }
                if !wanted_ow.iter().any(|&w| w) {
                    return None;
                }
                ow.vanilla
                    .find_closest_biome(sx, sy, sz, radius, h_step, v_step, &wanted_ow)
                    .map(|(pos, bi)| (pos, synced_of_ow[bi as usize]))
            }
            Backend::Nether(ng, _) => find_closest_biome_2d(origin, radius, h_step, wanted_synced, |x, z| ng.biome_id_at(x, z)),
            Backend::End(eg, _) => find_closest_biome_2d(origin, radius, h_step, wanted_synced, |x, z| eg.biome_id_at(x, z)),
            Backend::Flat(fl, _) => {
                let id = fl.biome_id();
                wanted_synced.get(id as usize).copied().unwrap_or(false).then_some((origin, id))
            }
            Backend::Debug(_) => {
                let id = rine_data::get()
                    .registries
                    .synced("minecraft:worldgen/biome")
                    .id("minecraft:plains")
                    .unwrap_or(0) as u8;
                wanted_synced.get(id as usize).copied().unwrap_or(false).then_some((origin, id))
            }
        }
    }

    fn generate_overworld_fresh(
        ow: &OverworldGen,
        pos: ChunkPos,
    ) -> (Chunk, Vec<(rine_protocol::BlockPos, u16)>, Vec<rine_protocol::nbt::Tag>) {
        let b = &rine_data::get().blocks;
        if let Some(pipeline) = ow.vegetation.as_ref() {
            let generated = pipeline.full_chunk(pos.x, pos.z);
            let cb = &generated.blocks;
            let qh = (cb.height / 4) as usize;
            let pal = &ow.vanilla_pal;
            let mut chunk = Chunk::from_worldgen_blocks_with_min_y(
                pos,
                DimensionId::Overworld,
                cb.min_y,
                &cb.blocks,
                pal,
                &cb.biomes,
                &ow.vanilla_bmap,
                qh,
            );
            let overlapping = pipeline.starts_overlapping_chunk(pos.x, pos.z);
            if !overlapping.is_empty() {
                record_chunk_structures(&mut chunk, &overlapping);
            }
            post_process_bubble_columns(&mut chunk);
            for be in &generated.block_entities {
                if let Some(type_id) = block_entity_type(&be.type_id) {
                    chunk.block_entities.push(crate::chunk::BlockEntity {
                        x: (be.pos.0 & 15) as u8,
                        y: be.pos.1 as i16,
                        z: (be.pos.2 & 15) as u8,
                        type_id,
                        nbt: block_entity_nbt(&be.data),
                    });
                }
            }
            let ticks = generated
                .block_ticks
                .iter()
                .map(|&((x, y, z), state)| (rine_protocol::BlockPos { x, y, z }, b.state(pal[state as usize]).block))
                .collect();
            let mut entities = Vec::with_capacity(generated.entities.len());
            for &((ex, ey, ez), ref raw) in &generated.entities {
                let mut acc = rine_protocol::nbt::Accounter::unlimited();
                if let Ok(mut tag @ rine_protocol::nbt::Tag::Compound(_)) = rine_protocol::nbt::io::read(raw, &mut acc) {
                    tag.put(
                        "Pos",
                        rine_protocol::nbt::Tag::List(vec![
                            rine_protocol::nbt::Tag::Double(ex),
                            rine_protocol::nbt::Tag::Double(ey),
                            rine_protocol::nbt::Tag::Double(ez),
                        ]),
                    );
                    entities.push(tag);
                }
            }
            return (chunk, ticks, entities);
        }

        let raw = ow.vanilla.generate(pos.x, pos.z);
        let (pal, bmap) = Self::map_palettes(ow, &raw);
        let mut grid = Grid::new(ow.ids.air);
        let y_off = (raw.min_y - MIN_Y).max(0) as usize;
        let dst_start = (y_off * 256).min(grid.data.len());
        let copy_len = raw.blocks.len().min(grid.data.len().saturating_sub(dst_start));
        for i in 0..copy_len {
            grid.data[dst_start + i] = pal[raw.blocks[i] as usize];
        }
        let qh = (raw.height / 4).max(1) as usize;
        let top_y = (raw.min_y + raw.height - 1).min(crate::chunk::MAX_Y);
        let bot_y = raw.min_y.max(MIN_Y);
        // columns: surface = highest motion-blocking non-fluid block, biome there
        let mut cols = [Column { surface: bot_y, biome: Biome::Plains }; 256];
        for lz in 0..16i32 {
            for lx in 0..16i32 {
                let mut y = top_y;
                while y > bot_y {
                    let st = grid.get(lx, y, lz);
                    if !b.is_air(st) && !b.has(st, rine_data::blocks::flag::NO_COLLISION) {
                        break;
                    }
                    y -= 1;
                }
                let qy = (((y + 1 - raw.min_y).max(0) >> 2) as usize).min(qh - 1);
                let bi = raw.biomes[(qy * 4 + (lz as usize >> 2)) * 4 + (lx as usize >> 2)];
                let name = raw.biome_palette[bi as usize].as_str();
                cols[(lz * 16 + lx) as usize] = Column { surface: y, biome: biome::from_vanilla(name) };
            }
        }
        ores::place(&mut grid, &ow.ids, ow.seed, pos.x, pos.z, &cols);
        trees::place_local(&mut grid, &ow.ids, ow.seed, pos.x, pos.z, &cols);
        decor::place_local(&mut grid, &ow.ids, ow.seed, pos.x, pos.z, &cols);

        let sec_offset = (raw.min_y - MIN_Y) >> 4;
        let mut chunk = Chunk::new(pos);
        for sy in 0..SECTIONS {
            let slice = &grid.data[sy * 4096..(sy + 1) * 4096];
            let first = slice[0];
            let sec = &mut chunk.sections[sy];
            if slice.iter().all(|&v| v == first) {
                sec.fill(first);
            } else {
                let mut arc = std::sync::Arc::new([0u16; 4096]);
                if let Some(arr) = std::sync::Arc::get_mut(&mut arc) {
                    arr.copy_from_slice(slice);
                }
                sec.blocks = Some(arc);
            }
            let src_sy_i = sy as i32 - sec_offset;
            for qy in 0..4usize {
                let gy = (src_sy_i * 4 + qy as i32).clamp(0, (qh - 1) as i32) as usize;
                for qz in 0..4usize {
                    for qx in 0..4usize {
                        let bi = raw.biomes[(gy * 4 + qz) * 4 + qx];
                        sec.biomes[(qy << 4) | (qz << 2) | qx] = bmap[bi as usize];
                    }
                }
            }
        }
        chunk.finish_bulk();
        post_process_bubble_columns(&mut chunk);
        (chunk, Vec::new(), Vec::new())
    }

    /// Column data for one world position (spawn search, neighbour checks).
    fn column_at(&self, x: i32, z: i32) -> Column {
        match &self.backend {
            Backend::Overworld(ow) => terrain::column_at(&ow.noise, ow.seed, x, z),
            Backend::Nether(..) | Backend::End(..) | Backend::Flat(..) | Backend::Debug(..) => {
                Column { surface: 64, biome: Biome::Plains }
            }
        }
    }

    /// A chunk for the spawn search: a saved one from `load`, else generated. With vanilla decoration a
    /// generated one is kept for the world's later request.
    fn spawn_probe(&self, pos: ChunkPos, load: &dyn Fn(ChunkPos) -> Option<Chunk>) -> Chunk {
        if let Some(c) = load(pos) {
            return c;
        }
        if let Backend::Overworld(ow) = &self.backend {
            let mut reserved = ow.reserved.lock();
            if let Some((c, _, _)) = reserved.get(&pos) {
                return c.clone();
            }
            drop(reserved);
            let (chunk, ticks, ents) = Self::generate_overworld_fresh(ow, pos);
            if self.saves_generated() {
                reserved = ow.reserved.lock();
                reserved.insert(pos, (chunk.clone(), ticks, ents));
            }
            return chunk;
        }
        self.generate(pos)
    }

    /// Vanilla 26.3 `NoiseSpawnFinder.findSpawnPosition` horizontal target `(x, z)`.
    pub fn find_spawn_xz(&self) -> (i32, i32) {
        match &self.backend {
            Backend::Overworld(ow) => ow.vanilla.find_spawn_position(),
            Backend::Nether(..) | Backend::Flat(..) | Backend::Debug(..) => (0, 0),
            Backend::End(..) => (100, 0),
        }
    }

    /// A standing position (feet y) starting from Vanilla 26.3 `NoiseSpawnFinder`
    /// (`Climate.SpawnFinder` spiral suitability search): solid dry ground with two
    /// air blocks above, searched outward chunk by chunk on the real terrain.
    pub fn find_spawn(&self) -> (i32, i32, i32) {
        self.find_spawn_with(|_| None)
    }

    /// `find_spawn` reading already saved chunks through `load` (a generated chunk is never generated twice).
    pub fn find_spawn_with(&self, load: impl Fn(ChunkPos) -> Option<Chunk>) -> (i32, i32, i32) {
        match &self.backend {
            Backend::End(..) => return (100, 49, 0),
            Backend::Nether(..) => return (0, 64, 0),
            Backend::Flat(fl, _) => return (0, fl.spawn_height(), 0),
            Backend::Debug(..) => return (0, presets::DebugLevelSource::BLOCK_HEIGHT + 1, 0),
            Backend::Overworld(..) => {}
        }
        let (target_x, target_z) = self.find_spawn_xz();
        let base_cx = target_x >> 4;
        let base_cz = target_z >> 4;
        let pref_lx = target_x & 15;
        let pref_lz = target_z & 15;
        let b = &rine_data::get().blocks;
        for r in 0..=16i32 {
            for dz in -r..=r {
                for dx in -r..=r {
                    if dx.abs() != r && dz.abs() != r {
                        continue;
                    }
                    let cx = base_cx + dx;
                    let cz = base_cz + dz;
                    let pos = ChunkPos::new(cx, cz);
                    let chunk = self.spawn_probe(pos, &load);
                    let xs = if r == 0 { [pref_lx, 8, 4, 12, 0, 15] } else { [8, 4, 12, 0, 15, 8] };
                    let zs = if r == 0 { [pref_lz, 8, 4, 12, 0, 15] } else { [8, 4, 12, 0, 15, 8] };
                    let n_probe = if r == 0 { 6 } else { 5 };
                    for &lz in &zs[..n_probe] {
                        for &lx in &xs[..n_probe] {
                            let mut y = crate::chunk::MAX_Y - 1;
                            while y > SEA_LEVEL && b.is_air(chunk.get(lx, y, lz)) {
                                y -= 1;
                            }
                            let below = chunk.get(lx, y, lz);
                            if y <= SEA_LEVEL || b.is_air(below) || b.has(below, rine_data::blocks::flag::WATER | rine_data::blocks::flag::LAVA | rine_data::blocks::flag::NO_COLLISION) {
                                continue;
                            }
                            let n = &b.block_of(below).name;
                            if n.ends_with("leaves") || n.ends_with("_log") {
                                continue;
                            }
                            if b.is_air(chunk.get(lx, y + 1, lz)) && b.is_air(chunk.get(lx, y + 2, lz)) {
                                return (cx * 16 + lx, y + 1, cz * 16 + lz);
                            }
                        }
                    }
                }
            }
        }
        (target_x, 100, target_z)
    }
}

/// `minecraft:block_entity_type` registry id of a block entity type name.
fn block_entity_type(name: &str) -> Option<u32> {
    rine_data::get().registries.find("minecraft:block_entity_type").and_then(|r| r.id(name))
}

fn find_closest_biome_2d(
    origin: [i32; 3],
    radius: i32,
    h_step: i32,
    wanted_synced: &[bool],
    sample: impl Fn(i32, i32) -> u8,
) -> Option<([i32; 3], u8)> {
    let [sx, sy, sz] = origin;
    let h_step = h_step.max(4);
    let steps = radius / h_step;
    let r2_max = i64::from(radius) * i64::from(radius);
    let mut best: Option<(i64, [i32; 3], u8)> = None;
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
                let b = sample(wx, wz);
                if wanted_synced.get(b as usize).copied().unwrap_or(false) {
                    best = Some((d2, [wx, sy, wz], b));
                }
            }
        }
    }
    best.map(|(_, pos, b)| (pos, b))
}

/// The NBT vanilla saves for a generated block entity (`saveAdditional` order; `id` and coordinates are added by
/// the chunk writer). See docs/WORLDGEN-BLOCK-ENTITIES.md.
fn block_entity_nbt(data: &rine_worldgen::feature::block_entity::BlockEntityData) -> Option<rine_protocol::nbt::Tag> {
    use rine_protocol::nbt::Tag;
    use rine_worldgen::feature::block_entity::BlockEntityData as D;
    let listener = || Tag::compound().with("selector", Tag::compound().with("tick", Tag::Long(-1))).with("event_delay", Tag::Int(0));
    Some(match data {
        D::Empty => return None,
        D::Loot { table, seed } => {
            let t = Tag::compound().with("LootTable", Tag::String(table.clone()));
            if *seed != 0 { t.with("LootTableSeed", Tag::Long(*seed)) } else { t }
        }
        D::Spawner { entity } => Tag::compound()
            .with("Delay", Tag::Short(20))
            .with("MinSpawnDelay", Tag::Short(200))
            .with("MaxSpawnDelay", Tag::Short(800))
            .with("SpawnCount", Tag::Short(4))
            .with("MaxNearbyEntities", Tag::Short(6))
            .with("RequiredPlayerRange", Tag::Short(16))
            .with("SpawnRange", Tag::Short(4))
            .with("SpawnData", Tag::compound().with("entity", Tag::compound().with("id", Tag::String(entity.clone()))))
            .with("SpawnPotentials", Tag::List(Vec::new())),
        D::Beehive { ticks_in_hive } => Tag::compound().with("bees", Tag::List(ticks_in_hive.iter().map(|&t| {
            Tag::compound()
                .with("entity_data", Tag::compound().with("id", Tag::String("minecraft:bee".into())))
                .with("ticks_in_hive", Tag::Int(t))
                .with("min_ticks_in_hive", Tag::Int(600))
        }).collect())),
        D::SculkCatalyst => Tag::compound().with("cursors", Tag::List(Vec::new())),
        D::SculkSensor => Tag::compound().with("last_vibration_frequency", Tag::Int(0)).with("listener", listener()),
        D::SculkShrieker => Tag::compound().with("warning_level", Tag::Int(0)).with("listener", listener()),
        D::PotentSulfur => Tag::compound().with("countdown", Tag::Int(-1)),
        D::EndGateway { exit, exact } => {
            let t = Tag::compound().with("exit_portal", Tag::IntArray(exit.to_vec()));
            if *exact { t.with("ExactTeleport", Tag::Byte(1)) } else { t }
        }
        D::RawNbt(bytes) => {
            let mut acc = rine_protocol::nbt::Accounter::unlimited();
            match rine_protocol::nbt::io::read(bytes, &mut acc) {
                Ok(mut t @ Tag::Compound(_)) => {
                    t.remove("id");
                    t.remove("x");
                    t.remove("y");
                    t.remove("z");
                    t
                }
                _ => return None,
            }
        }
    })
}

enum DimHeights<'a> {
    Nether(&'a nether::NetherGenerator),
    End(&'a end::EndGenerator),
    Flat(&'a presets::FlatLevelSource),
}

impl rine_worldgen::structure::jigsaw::HeightProvider for DimHeights<'_> {
    fn first_free_height(&self, x: i32, z: i32, _hm: rine_worldgen::feature::heightmap::Kind) -> i32 {
        match self {
            Self::Nether(ng) => ng.surface_height(x, z),
            Self::End(eg) => eg.surface_height(x, z),
            Self::Flat(fl) => fl.base_height(),
        }
    }
    fn gen_min_y(&self) -> i32 {
        match self {
            Self::Nether(_) | Self::End(_) => 0,
            Self::Flat(_) => MIN_Y,
        }
    }
    fn gen_max_y(&self) -> i32 {
        match self {
            Self::Nether(_) => 127,
            Self::End(_) => 255,
            Self::Flat(_) => crate::chunk::MAX_Y,
        }
    }
}

struct ChunkStructureAccess<'a> {
    chunk: &'a mut Chunk,
    seed: i64,
    sea_level: i32,
    heights: &'a DimHeights<'a>,
    ticks: Vec<(rine_protocol::BlockPos, u16)>,
    entities: Vec<rine_protocol::nbt::Tag>,
}

impl rine_worldgen::structure::template::StructureAccess for ChunkStructureAccess<'_> {
    #[inline]
    fn world_seed(&self) -> i64 {
        self.seed
    }
    #[inline]
    fn min_y(&self) -> i32 {
        self.chunk.min_y()
    }
    #[inline]
    fn max_y(&self) -> i32 {
        self.chunk.max_y()
    }
    #[inline]
    fn sea_level(&self) -> i32 {
        self.sea_level
    }
    #[inline]
    fn get_block(&self, (x, y, z): (i32, i32, i32)) -> u16 {
        let lx = x - self.chunk.pos.x * 16;
        let lz = z - self.chunk.pos.z * 16;
        if (0..16).contains(&lx) && (0..16).contains(&lz) && y >= self.chunk.min_y() && y <= self.chunk.max_y() {
            self.chunk.get(lx, y, lz)
        } else {
            0
        }
    }
    #[inline]
    fn set_block(&mut self, (x, y, z): (i32, i32, i32), state: u16) -> bool {
        let lx = x - self.chunk.pos.x * 16;
        let lz = z - self.chunk.pos.z * 16;
        if (0..16).contains(&lx) && (0..16).contains(&lz) && y >= self.chunk.min_y() && y <= self.chunk.max_y() {
            self.chunk.set_raw(lx, y, lz, state);
            true
        } else {
            false
        }
    }
    fn set_block_entity(&mut self, (x, y, z): (i32, i32, i32), nbt: rine_protocol::nbt::Tag) {
        let lx = x - self.chunk.pos.x * 16;
        let lz = z - self.chunk.pos.z * 16;
        if !(0..16).contains(&lx) || !(0..16).contains(&lz) || y < self.chunk.min_y() || y > self.chunk.max_y() {
            return;
        }
        let Some(rine_protocol::nbt::Tag::String(id)) = nbt.get("id") else {
            return;
        };
        let cur = self.chunk.get(lx, y, lz);
        let b = &rine_data::get().blocks;
        if b.is_air(cur) {
            return;
        }
        let bname = &b.block_of(cur).name;
        let expect = match id.as_str() {
            "minecraft:mob_spawner" => "spawner",
            "minecraft:brushable_block" => "suspicious_",
            "minecraft:beehive" => "bee",
            "minecraft:jigsaw" | "minecraft:structure_block" => return,
            other => other.trim_start_matches("minecraft:"),
        };
        if !bname.contains(expect) {
            return;
        }
        if let Some(type_id) = block_entity_type(id) {
            let be_x = lx as u8;
            let be_z = lz as u8;
            self.chunk.block_entities.retain(|be| !(be.x == be_x && be.y == y as i16 && be.z == be_z));
            self.chunk.block_entities.push(crate::chunk::BlockEntity {
                x: be_x,
                y: y as i16,
                z: be_z,
                type_id,
                nbt: Some(nbt),
            });
        }
    }
    fn add_entity(&mut self, (x, _y, z): (f64, f64, f64), nbt: rine_protocol::nbt::Tag) {
        if x.floor() as i32 >> 4 == self.chunk.pos.x && z.floor() as i32 >> 4 == self.chunk.pos.z {
            self.entities.push(nbt);
        }
    }
    #[inline]
    fn height_at(&self, kind: rine_worldgen::feature::heightmap::Kind, x: i32, z: i32) -> i32 {
        use rine_worldgen::structure::jigsaw::HeightProvider;
        self.heights.first_free_height(x, z, kind)
    }
    #[inline]
    fn schedule_tick(&mut self, (x, y, z): (i32, i32, i32), state: u16) {
        self.ticks.push((rine_protocol::BlockPos::new(x, y, z), state));
    }
}

/// Records Vanilla 26.3 `StructureStart` NBT compounds (`starts`) and packed chunk references
/// (`References`) into `chunk.structures` for all generated starts overlapping `chunk.pos`.
fn record_chunk_structures(
    chunk: &mut Chunk,
    starts: &[Arc<rine_worldgen::structure::gen::StructureStart>],
) {
    use rine_protocol::nbt::Tag;
    let cx = chunk.pos.x;
    let cz = chunk.pos.z;
    for start in starts {
        let (sx, sz) = start.start_chunk;
        let packed = ChunkPos::new(sx, sz).pack();
        if let Some((_, list)) = chunk.structures.references.iter_mut().find(|(id, _)| id == &start.structure_id) {
            if !list.contains(&packed) {
                list.push(packed);
            }
        } else {
            chunk.structures.references.push((start.structure_id.clone(), vec![packed]));
        }
        if sx == cx && sz == cz {
            let bb = start.bb;
            let children: Vec<Tag> = start
                .pieces
                .iter()
                .map(|p| {
                    let pbb = p.bounding_box();
                    Tag::compound().with(
                        "BB",
                        Tag::IntArray(vec![pbb.min_x, pbb.min_y, pbb.min_z, pbb.max_x, pbb.max_y, pbb.max_z]),
                    )
                })
                .collect();
            let start_tag = Tag::compound()
                .with("id", Tag::String(start.structure_id.clone()))
                .with("ChunkX", Tag::Int(sx))
                .with("ChunkZ", Tag::Int(sz))
                .with("references", Tag::Int(0))
                .with("bb", Tag::IntArray(vec![bb.min_x, bb.min_y, bb.min_z, bb.max_x, bb.max_y, bb.max_z]))
                .with("Children", Tag::List(children));
            if let Some(slot) = chunk.structures.starts.iter_mut().find(|(id, _)| id == &start.structure_id) {
                slot.1 = start_tag;
            } else {
                chunk.structures.starts.push((start.structure_id.clone(), start_tag));
            }
        }
    }
}

fn place_dim_structures<F>(
    chunk: &mut Chunk,
    seed: i64,
    sea_level: i32,
    engine: &rine_worldgen::structure::engine::StructureEngine,
    heights: &DimHeights<'_>,
    biome_at: &F,
) -> (Vec<(rine_protocol::BlockPos, u16)>, Vec<rine_protocol::nbt::Tag>)
where
    F: Fn((i32, i32, i32)) -> &'static str,
{
    place_dim_structures_filtered(chunk, seed, sea_level, engine, heights, biome_at, &|_| true)
}

fn place_dim_structures_filtered<F, P>(
    chunk: &mut Chunk,
    seed: i64,
    sea_level: i32,
    engine: &rine_worldgen::structure::engine::StructureEngine,
    heights: &DimHeights<'_>,
    biome_at: &F,
    allow_structure: &P,
) -> (Vec<(rine_protocol::BlockPos, u16)>, Vec<rine_protocol::nbt::Tag>)
where
    F: Fn((i32, i32, i32)) -> &'static str,
    P: Fn(&str) -> bool,
{
    let cx = chunk.pos.x;
    let cz = chunk.pos.z;
    let starts: Vec<_> = engine
        .starts_overlapping_chunk_with(heights, biome_at, cx, cz)
        .into_iter()
        .filter(|s| allow_structure(&s.structure_id))
        .collect();
    if starts.is_empty() {
        return (Vec::new(), Vec::new());
    }
    record_chunk_structures(chunk, &starts);
    let chunk_bb = rine_worldgen::structure::geom::BoundingBox::chunk_box(cx, cz, chunk.min_y(), chunk.max_y());
    let deco_seed = {
        use rine_worldgen::random::Rng;
        let mut r = rine_worldgen::random::Legacy::new(seed);
        let a = r.next_long() | 1;
        let b = r.next_long() | 1;
        ((cx * 16) as i64).wrapping_mul(a).wrapping_add(((cz * 16) as i64).wrapping_mul(b)) ^ seed
    };
    let mut access = ChunkStructureAccess {
        chunk,
        seed,
        sea_level,
        heights,
        ticks: Vec::new(),
        entities: Vec::new(),
    };
    for step in 0..11 {
        let step_ids = rine_worldgen::structure::engine::structures_in_step(step);
        for (index, sid) in step_ids.iter().enumerate() {
            if starts.iter().any(|s| s.structure_id == *sid) {
                let fseed = deco_seed
                    .wrapping_add(index as i64)
                    .wrapping_add(10_000i64.wrapping_mul(step as i64));
                let mut srng = rine_worldgen::random::Legacy::new(fseed);
                for start in &starts {
                    if start.structure_id == *sid {
                        start.place_in_chunk(&mut access, chunk_bb, &mut srng);
                    }
                }
            }
        }
    }
    let ticks = access.ticks;
    let entities = access.entities;
    access.chunk.finish_bulk();
    (ticks, entities)
}

struct BubblePostLut {
    water_source: u16,
    enabler_col: Vec<u16>,
}

fn bubble_post_lut() -> &'static BubblePostLut {
    static LUT: std::sync::OnceLock<BubblePostLut> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let d = rine_data::get();
        let b = &d.blocks;
        let water_source = b.default_state("minecraft:water");
        let bubble_def = b.default_state("minecraft:bubble_column");
        let bubble_push_up = b.with_prop(bubble_def, "drag", "false").unwrap_or(bubble_def);
        let bubble_drag_down = b.with_prop(bubble_def, "drag", "true").unwrap_or(bubble_def);
        let mut enabler_col = vec![0u16; b.blocks.len()];
        if let Some(list) = d.registries.tag("minecraft:block", "enables_bubble_column_push_up") {
            for e in list {
                if let Some(blk) = b.block(e) {
                    enabler_col[blk.id as usize] = bubble_push_up;
                }
            }
        }
        if let Some(list) = d.registries.tag("minecraft:block", "enables_bubble_column_drag_down") {
            for e in list {
                if let Some(blk) = b.block(e) {
                    enabler_col[blk.id as usize] = bubble_drag_down;
                }
            }
        }
        BubblePostLut { water_source, enabler_col }
    })
}

/// Vanilla `LevelChunk.postProcessGeneration` + `Blocks::postProcessAbove` -> `LiquidBlock.tick`
/// -> `BubbleColumnBlock.updateColumn` for naturally generated `magma_block` and `soul_sand`.
pub fn post_process_bubble_columns(chunk: &mut Chunk) {
    let lut = bubble_post_lut();
    let blocks = &rine_data::get().blocks;
    let min_y = chunk.min_y();
    let max_y = chunk.max_y();
    let n_sec = chunk.sections.len();
    let mut seeds: Vec<(i32, i32, i32, u16)> = Vec::new();

    for si in 0..n_sec {
        let sec = &chunk.sections[si];
        if sec.non_air == 0 {
            continue;
        }
        let y0 = min_y + (si as i32) * 16;
        match &sec.blocks {
            None => {
                let bid = blocks.state(sec.single).block as usize;
                let col = lut.enabler_col.get(bid).copied().unwrap_or(0);
                if col == 0 || si + 1 >= n_sec {
                    continue;
                }
                let above = &chunk.sections[si + 1];
                match &above.blocks {
                    None => {
                        if above.single == lut.water_source {
                            for i in 0..256usize {
                                seeds.push(((i & 15) as i32, y0 + 16, ((i >> 4) & 15) as i32, col));
                            }
                        }
                    }
                    Some(arr) => {
                        for (i, &ast) in arr.iter().take(256).enumerate() {
                            if ast == lut.water_source {
                                seeds.push(((i & 15) as i32, y0 + 16, ((i >> 4) & 15) as i32, col));
                            }
                        }
                    }
                }
            }
            Some(arr) => {
                for (i, &st) in arr.iter().enumerate() {
                    let bid = blocks.state(st).block as usize;
                    let col = lut.enabler_col.get(bid).copied().unwrap_or(0);
                    if col == 0 {
                        continue;
                    }
                    let is_water_above = if i < 3840 {
                        arr[i + 256] == lut.water_source
                    } else if si + 1 < n_sec {
                        chunk.sections[si + 1].get(i & 255) == lut.water_source
                    } else {
                        false
                    };
                    if is_water_above {
                        let lx = (i & 15) as i32;
                        let ly = (i >> 8) as i32;
                        let lz = ((i >> 4) & 15) as i32;
                        seeds.push((lx, y0 + ly + 1, lz, col));
                    }
                }
            }
        }
    }

    for (lx, start_y, lz, col) in seeds {
        let mut y = start_y;
        while y <= max_y && chunk.get(lx, y, lz) == lut.water_source {
            chunk.set(lx, y, lz, col);
            y += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn blocks_of(c: &Chunk) -> Vec<u16> {
        let mut v = Vec::with_capacity(SECTIONS * 4096);
        for s in &c.sections {
            for i in 0..4096 {
                v.push(s.get(i));
            }
        }
        v
    }

    #[test]
    fn biome_climate_follows_the_vanilla_biome() {
        rine_data::init();
        let g = Generator::new(42);
        let reg = rine_data::get().registries.synced("minecraft:worldgen/biome");
        let id = |n: &str| reg.id(&format!("minecraft:{n}")).expect("biome") as u8;
        assert!(g.temperature(id("snowy_plains"), 0, 70, 0) < 0.15);
        assert!(g.temperature(id("plains"), 0, 70, 0) >= 0.15);
        assert!(!g.has_precipitation(id("desert")));
        assert!(g.has_precipitation(id("snowy_plains")));
        // not a bundled overworld biome: the warm default
        assert_eq!(g.temperature(id("the_end"), 0, 70, 0), 0.8);
    }

    #[test]
    fn generator_builds_and_bedrock_floor() {
        rine_data::init();
        let g = Generator::with_options(12345, true);
        assert!(g.ow().vegetation.is_some());
        assert!(Generator::new(12345).ow().vegetation.is_none(), "off by default");
        let bedrock = g.ow().ids.bedrock;
        let mut total_non_air = 0u32;
        for &(x, z) in &[(0, 0), (5, -3), (-7, 11)] {
            let c = g.generate(ChunkPos::new(x, z));
            for lx in 0..16 {
                for lz in 0..16 {
                    assert_eq!(c.get(lx, MIN_Y, lz), bedrock, "bedrock at chunk {x},{z}");
                }
            }
            let non_air: u32 = c.sections.iter().map(|s| s.non_air as u32).sum();
            assert!(non_air > 1000, "chunk {x},{z} has only {non_air} blocks");
            total_non_air += non_air;
        }
        assert!(total_non_air > 0);
    }

    #[test]
    fn deterministic_same_seed() {
        rine_data::init();
        let a = Generator::new(987654321);
        let b = Generator::new(987654321);
        for &(x, z) in &[(3, 4), (-20, 9)] {
            let ca = a.generate(ChunkPos::new(x, z));
            let cb = b.generate(ChunkPos::new(x, z));
            assert_eq!(blocks_of(&ca), blocks_of(&cb));
            for (sa, sb) in ca.sections.iter().zip(cb.sections.iter()) {
                assert_eq!(sa.biomes, sb.biomes);
            }
        }
    }

    /// With vanilla decoration the spawn search keeps its chunks for the world instead of discarding them.
    #[test]
    fn spawn_chunks_are_handed_to_the_world() {
        rine_data::init();
        let g = Generator::with_options(42, true);
        let (x, _, z) = g.find_spawn();
        let probed = g.ow().reserved.lock().len();
        assert!(probed > 0);
        let pos = ChunkPos::of_block(x, z);
        let expect = blocks_of(&g.ow().reserved.lock()[&pos].0);
        assert_eq!(blocks_of(&g.generate(pos)), expect);
        assert_eq!(g.ow().reserved.lock().len(), probed - 1, "taken once");
    }

    #[test]
    fn spawn_is_safe() {
        rine_data::init();
        let g = Generator::new(42);
        let (x, y, z) = g.find_spawn();
        assert!(y > 62, "spawn y {y}");
        let b = &rine_data::get().blocks;
        let c = g.generate(ChunkPos::of_block(x, z));
        let below = c.get(x, y - 1, z);
        assert!(!b.is_air(below) && !b.has(below, rine_data::blocks::flag::WATER), "no solid ground under spawn");
        assert!(b.is_air(c.get(x, y, z)));
    }

    #[test]
    fn vanilla_pipeline_compiles() {
        rine_data::init();
        assert!(Generator::with_options(7, true).ow().vegetation.is_some(), "vanilla decoration fell back to the legacy generator");
    }

    #[test]
    fn generated_block_entities_sit_on_their_blocks() {
        let data = rine_data::init();
        let reg = data.registries.find("minecraft:block_entity_type").unwrap();
        let g = Generator::with_options(2024, true);
        let mut kinds = std::collections::BTreeMap::new();
        for i in 0..100 {
            let c = g.generate(ChunkPos::new(i % 10 - 5, i / 10 - 5));
            for be in &c.block_entities {
                let name = reg.entries[be.type_id as usize].clone();
                let block = &data.blocks.block_of(c.get(be.x as i32, be.y as i32, be.z as i32)).name;
                let expect = match name.as_str() {
                    "minecraft:mob_spawner" => "spawner",
                    "minecraft:brushable_block" => "suspicious_",
                    "minecraft:beehive" => "bee",
                    other => other.trim_start_matches("minecraft:"),
                };
                assert!(block.contains(expect), "{name} at {},{},{} sits on {block}", be.x, be.y, be.z);
                *kinds.entry(name).or_insert(0) += 1;
            }
        }
        println!("block entities: {kinds:?}");
        assert!(kinds.contains_key("minecraft:chest") && kinds.contains_key("minecraft:mob_spawner"), "{kinds:?}");
    }

    #[test]
    fn timing_64_chunks() {
        timing(false);
        timing(true);
    }

    fn timing(vanilla: bool) {
        rine_data::init();
        let g = Generator::with_options(2024, vanilla);
        let _ = g.generate(ChunkPos::new(100, 100)); // warm-up
        let n = 64;
        let start = Instant::now();
        let mut underground_air = 0u64;
        for i in 0..n {
            let c = g.generate(ChunkPos::new(i % 8, i / 8));
            for y in -50..40 {
                for lx in 0..16 {
                    for lz in 0..16 {
                        if c.get(lx, y, lz) == g.ow().ids.air {
                            underground_air += 1;
                        }
                    }
                }
            }
        }
        let ms = start.elapsed().as_secs_f64() * 1000.0 / n as f64;
        println!("gen (vanilla_vegetation={vanilla}): {ms:.3} ms/chunk over {n} chunks (underground air cells in y -50..40: {underground_air})");
    }

    #[test]
    fn from_worldgen_blocks_matches_grid_and_finish_bulk() {
        rine_data::init();
        let g = Generator::with_options(12345, true);
        let ow = g.ow();
        let pipeline = ow.vegetation.as_ref().unwrap();
        let pos = ChunkPos::new(2, -3);
        let generated = pipeline.full_chunk(pos.x, pos.z);
        let cb = &generated.blocks;
        let qh = (cb.height / 4) as usize;
        let fast = Chunk::from_worldgen_blocks(pos, &cb.blocks, &ow.vanilla_pal, &cb.biomes, &ow.vanilla_bmap, qh);

        let mut legacy = Chunk::new(pos);
        for sy in 0..SECTIONS {
            let slice = &cb.blocks[sy * 4096..(sy + 1) * 4096];
            for (i, &raw) in slice.iter().enumerate() {
                let st = ow.vanilla_pal[raw as usize];
                if st != 0 {
                    let single = legacy.sections[sy].single;
                    let arc = legacy.sections[sy].blocks.get_or_insert_with(|| std::sync::Arc::new([single; 4096]));
                    std::sync::Arc::get_mut(arc).unwrap()[i] = st;
                }
            }
            for qy in 0..4usize {
                for qz in 0..4usize {
                    for qx in 0..4usize {
                        let gy = (sy * 4 + qy).min(qh - 1);
                        let bi = cb.biomes[(gy * 4 + qz) * 4 + qx];
                        legacy.sections[sy].biomes[(qy << 4) | (qz << 2) | qx] = ow.vanilla_bmap[bi as usize];
                    }
                }
            }
        }
        legacy.finish_bulk();

        for (sy, (a, b)) in fast.sections.iter().zip(&legacy.sections).enumerate() {
            assert!((0..4096).all(|i| a.get(i) == b.get(i)), "blocks {sy}");
            assert_eq!((a.non_air, a.fluids, a.ticking), (b.non_air, b.fluids, b.ticking), "counts {sy}");
            assert_eq!(a.biomes, b.biomes, "biomes {sy}");
        }
        assert_eq!(fast.world_surface, legacy.world_surface);
        assert_eq!(fast.motion_blocking, legacy.motion_blocking);
        assert_eq!(fast.motion_blocking_no_leaves, legacy.motion_blocking_no_leaves);
    }

    #[test]
    fn nether_and_end_generate_light_encode_and_roundtrip() {
        let data = rine_data::init();
        let bedrock = data.blocks.default_state("bedrock");
        let end_stone = data.blocks.default_state("end_stone");
        let obsidian = data.blocks.default_state("obsidian");

        let dir = std::env::temp_dir().join(format!("rine-dim-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dir_s = dir.to_string_lossy().to_string();

        // Nether: 16 sections, y 0..255, bedrock floor & roof, no skylight, storage & anvil roundtrip
        let ng = Generator::for_dim(42, false, &dir_s, DimensionId::Nether);
        let mut nc = ng.generate(ChunkPos::new(0, 0));
        assert_eq!(nc.dim, DimensionId::Nether);
        assert_eq!(nc.sections.len(), 16);
        assert_eq!(nc.min_y(), 0);
        assert_eq!(nc.max_y(), 255);
        for lx in 0..16 {
            for lz in 0..16 {
                assert_eq!(nc.get(lx, 0, lz), bedrock, "nether floor bedrock");
                assert_eq!(nc.get(lx, 127, lz), bedrock, "nether roof bedrock");
            }
        }
        crate::light::light_chunk(&mut nc);
        assert!(nc.sections.iter().all(|s| s.sky.is_none()), "nether has no skylight");
        let mut pkt = bytes::BytesMut::new();
        crate::encode::encode_chunk_packet(&nc, &mut pkt);
        assert!(!pkt.is_empty());

        let nstore = crate::storage::RegionStore::open_dim(&dir_s, DimensionId::Nether);
        nstore.save(&nc);
        let loaded_nc = nstore.load(ChunkPos::new(0, 0)).expect("nether chunk loads");
        assert_eq!(loaded_nc.dim, DimensionId::Nether);
        assert_eq!(loaded_nc.sections.len(), 16);
        assert_eq!(loaded_nc.get(0, 0, 0), bedrock);
        assert_eq!(loaded_nc.get(0, 127, 0), bedrock);

        let nbt = crate::anvil::export_chunk_nbt(&nc);
        let imported_nc = crate::anvil::import_chunk_nbt_dim(ChunkPos::new(0, 0), DimensionId::Nether, &nbt).expect("nether anvil roundtrip");
        assert_eq!(imported_nc.sections.len(), 16);
        assert_eq!(imported_nc.get(0, 127, 0), bedrock);

        // End: 16 sections, main island at (0,0), void at (20,0), spikes at radius 42
        let eg = Generator::for_dim(42, false, &dir_s, DimensionId::End);
        let mut ec = eg.generate(ChunkPos::new(0, 0));
        assert_eq!(ec.dim, DimensionId::End);
        assert_eq!(ec.sections.len(), 16);
        let has_end_stone = (0..128).any(|y| (0..16).any(|x| (0..16).any(|z| ec.get(x, y, z) == end_stone)));
        assert!(has_end_stone, "main end island at (0,0) must contain end_stone");
        crate::light::light_chunk(&mut ec);
        assert!(ec.sections[15].sky.is_some(), "end has skylight");

        let void_c = eg.generate(ChunkPos::new(20, 0));
        let void_non_air: u32 = void_c.sections.iter().map(|s| s.non_air as u32).sum();
        assert_eq!(void_non_air, 0, "void ring chunk (20,0) must be empty");

        let spikes = end::end_spikes_for_seed(42);
        let s0 = spikes[0];
        let sc = eg.generate(ChunkPos::of_block(s0.center_x, s0.center_z));
        assert_eq!(sc.get(s0.center_x & 15, s0.height - 1, s0.center_z & 15), obsidian, "obsidian spike");
        assert_eq!(sc.get(s0.center_x & 15, s0.height, s0.center_z & 15), bedrock, "spike bedrock top");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn bench_chunk_pipeline() {
        rine_data::init();
        let g = Generator::with_options(2024, true);
        let chunks: Vec<Chunk> = (0..32)
            .map(|i| g.generate(ChunkPos::new(i % 8, i / 8)))
            .collect();
        let mut lit_chunks = chunks.clone();
        // warm-up
        crate::light::light_chunk(&mut lit_chunks[0]);
        let mut pkt = bytes::BytesMut::with_capacity(64 * 1024);
        crate::encode::encode_chunk_packet(&lit_chunks[0], &mut pkt);

        let t_light = Instant::now();
        for c in &mut lit_chunks {
            crate::light::light_chunk(c);
        }
        let light_us = t_light.elapsed().as_secs_f64() * 1e6 / lit_chunks.len() as f64;

        let t_enc = Instant::now();
        let mut total_bytes = 0usize;
        for c in &lit_chunks {
            pkt.clear();
            crate::encode::encode_chunk_packet(c, &mut pkt);
            total_bytes += pkt.len();
        }
        let enc_us = t_enc.elapsed().as_secs_f64() * 1e6 / lit_chunks.len() as f64;

        let dir = std::env::temp_dir().join(format!("rine-world-bench-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = crate::storage::RegionStore::open(dir.to_str().unwrap());

        let t_save = Instant::now();
        for c in &lit_chunks {
            store.save(c);
        }
        let save_us = t_save.elapsed().as_secs_f64() * 1e6 / lit_chunks.len() as f64;

        let t_load = Instant::now();
        let mut loaded = 0usize;
        for c in &lit_chunks {
            if store.load(c.pos).is_some() {
                loaded += 1;
            }
        }
        let load_us = t_load.elapsed().as_secs_f64() * 1e6 / lit_chunks.len() as f64;
        assert_eq!(loaded, lit_chunks.len());
        let _ = std::fs::remove_dir_all(&dir);

        println!(
            "CHUNK_BENCH n={} light={:.1}us encode_pkt={:.1}us ({}B/chunk) storage_save={:.1}us storage_load={:.1}us",
            lit_chunks.len(),
            light_us,
            enc_us,
            total_bytes / lit_chunks.len(),
            save_us,
            load_us
        );
    }

    #[test]
    fn nether_and_end_structures_generate_and_locate() {
        let nether = Generator::for_dim(1592598566, true, "", DimensionId::Nether);
        let fort = nether
            .locate_structure(&["minecraft:fortress".to_string()], (0, 64, 0), 32)
            .expect("nether fortress located");
        assert_eq!(fort.0, "minecraft:fortress");
        let bastion = nether
            .locate_structure(&["minecraft:bastion_remnant".to_string()], (0, 64, 0), 32)
            .expect("bastion located");
        assert_eq!(bastion.0, "minecraft:bastion_remnant");
        let (fc, _fticks, _fents) = nether.generate_full(ChunkPos::new(fort.1 .0 >> 4, fort.1 .2 >> 4));
        let b = &rine_data::get().blocks;
        let mut nether_bricks = 0usize;
        for y in fc.min_y()..=fc.max_y() {
            for z in 0..16 {
                for x in 0..16 {
                    if b.block_of(fc.get(x, y, z)).name == "minecraft:nether_bricks" {
                        nether_bricks += 1;
                    }
                }
            }
        }
        assert!(nether_bricks > 20, "expected nether_bricks in located fortress chunk, got {nether_bricks}");

        let end = Generator::for_dim(1592598566, true, "", DimensionId::End);
        let city = end
            .locate_structure(&["minecraft:end_city".to_string()], (1500, 64, 1500), 64)
            .expect("end city located");
        assert_eq!(city.0, "minecraft:end_city");
        let (ec, _eticks, _eents) = end.generate_full(ChunkPos::new(city.1 .0 >> 4, city.1 .2 >> 4));
        let mut purpur = 0usize;
        for y in ec.min_y()..=ec.max_y() {
            for z in 0..16 {
                for x in 0..16 {
                    if b.block_of(ec.get(x, y, z)).name.contains("purpur") {
                        purpur += 1;
                    }
                }
            }
        }
        assert!(purpur > 20, "expected purpur blocks in located end_city chunk, got {purpur}");
    }
    #[test]
    fn post_process_bubble_columns_converts_magma_and_soul_sand_columns() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let water = b.default_state("minecraft:water");
        let flowing = b.with_prop(water, "level", "1").unwrap();
        let magma = b.default_state("minecraft:magma_block");
        let soul_sand = b.default_state("minecraft:soul_sand");
        let bubble = b.default_state("minecraft:bubble_column");
        let drag_down = b.with_prop(bubble, "drag", "true").unwrap();
        let push_up = b.with_prop(bubble, "drag", "false").unwrap();

        let mut chunk = Chunk::new(ChunkPos::new(0, 0));
        // Magma at section boundary y=15 with water sources y=16..=18 and flowing water at y=19.
        chunk.set(2, 15, 2, magma);
        chunk.set(2, 16, 2, water);
        chunk.set(2, 17, 2, water);
        chunk.set(2, 18, 2, water);
        chunk.set(2, 19, 2, flowing);
        chunk.set(2, 20, 2, water);

        // Soul sand at y=60 with water sources y=61..=62.
        chunk.set(5, 60, 5, soul_sand);
        chunk.set(5, 61, 5, water);
        chunk.set(5, 62, 5, water);

        post_process_bubble_columns(&mut chunk);

        assert_eq!(chunk.get(2, 16, 2), drag_down);
        assert_eq!(chunk.get(2, 17, 2), drag_down);
        assert_eq!(chunk.get(2, 18, 2), drag_down);
        assert_eq!(chunk.get(2, 19, 2), flowing);
        assert_eq!(chunk.get(2, 20, 2), water);

        assert_eq!(chunk.get(5, 61, 5), push_up);
        assert_eq!(chunk.get(5, 62, 5), push_up);
    }

    #[test]
    fn noise_spawn_finder_matches_vanilla_spiral_across_10_seeds() {
        let seeds: [i64; 10] = [0, 1, 42, 12345, -12345, 2024, 1592598566, 987654321, -7777777, 314159265];
        for seed in seeds {
            let ow = rine_worldgen::Overworld::new(seed);
            let (sx, sz) = ow.find_spawn_position();
            // Spiral search max radius is 2048 + 512 = 2560 around (0, 0).
            assert!(sx.abs() <= 2560 && sz.abs() <= 2560, "seed {seed}: ({sx},{sz}) out of spiral bounds");
            // Selected spawn must have fitness <= origin fitness (never worse than (0, 0)).
            let f_spawn = ow.spawn_fitness_at(sx, sz);
            let f_origin = ow.spawn_fitness_at(0, 0);
            assert!(
                f_spawn <= f_origin,
                "seed {seed}: spawn ({sx},{sz}) fitness {f_spawn} worse than origin {f_origin}"
            );
            // Determinism check.
            assert_eq!(ow.find_spawn_position(), (sx, sz));
        }
        // Also verify Generator::find_spawn lands on solid dry ground near NoiseSpawnFinder target.
        let gen = Generator::with_options(12345, true);
        let (tx, tz) = gen.find_spawn_xz();
        let (sx, sy, sz) = gen.find_spawn();
        assert!((sx - tx).abs() <= 16 * 17 && (sz - tz).abs() <= 16 * 17);
        assert!(sy > SEA_LEVEL);
    }

    #[test]
    fn worldgen_populates_chunk_structures_floating_islands_and_flat_options() {
        rine_data::init();
        // 1. FloatingIslands (`min_y = 0, height = 256`) places terrain at Y >= 0 without panicking or shifting below Y=0.
        let fi = Generator::for_overworld_preset(
            42,
            false,
            None,
            rine_worldgen::WorldPreset::FloatingIslands,
            None,
            presets::WorldOptions::default(),
        );
        let c = fi.generate(ChunkPos::new(0, 0));
        for y in MIN_Y..0 {
            assert_eq!(c.get(8, y, 8), 0, "FloatingIslands must stay air below Y=0");
        }

        // 2. End city generation populates `chunk.structures.starts` + `references` with bounding boxes.
        let end_gen = Generator::for_dim(42, true, "", DimensionId::End);
        if let Some((sid, (wx, _, wz))) = end_gen.locate_structure(&["minecraft:end_city".to_string()], (1000, 64, 1000), 64) {
            let ec = end_gen.generate(ChunkPos::new(wx >> 4, wz >> 4));
            assert!(
                ec.structures.starts.iter().any(|(id, tag)| id == &sid && tag.get("bb").is_some() && tag.get("Children").is_some()),
                "expected StructureStart with bb & Children for {sid}"
            );
            assert!(ec.structures.references.iter().any(|(id, refs)| id == &sid && !refs.is_empty()));
        }

        // 3. Flat preset honors `structure_overrides`, `lakes`, `features`, and `locate_structure`.
        let parsed = presets::FlatLevelGeneratorSettings::from_server_settings(
            r#"{"layers":[{"block":"minecraft:bedrock","height":1},{"block":"minecraft:dirt","height":8},{"block":"minecraft:grass_block","height":1}],"biome":"minecraft:plains","lakes":true,"features":true,"structure_overrides":["minecraft:villages"]}"#,
        );
        assert!(parsed.lakes && parsed.features);
        assert_eq!(parsed.structure_overrides.as_deref(), Some(&["minecraft:villages".to_string()][..]));
        let flat = Generator::flat_with_options(12345, parsed, presets::WorldOptions::default());
        assert!(flat.locate_structure(&["minecraft:village_plains".to_string()], (0, 0, 0), 64).is_some());
        assert!(flat.locate_structure(&["minecraft:desert_pyramid".to_string()], (0, 0, 0), 16).is_none());
    }
}
