//! Survival terrain generator. No structures, no dependencies beyond rine-data.
//!
//! A chunk is a pure function of (seed, chunk pos). Trees are the only feature that
//! crosses chunk borders: each chunk recomputes the trees of its 3x3 neighbourhood
//! from hashes and writes only the cells it owns, so chunks can run in parallel.

mod biome;
mod decor;
mod grid;
mod noise;
mod ores;
mod slots;
mod terrain;
mod trees;

use crate::chunk::{Chunk, ChunkPos, MIN_Y, SECTIONS};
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

pub struct Generator {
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
    reserved: parking_lot::Mutex<std::collections::HashMap<ChunkPos, (Chunk, Vec<(rine_protocol::BlockPos, u16)>)>>,
}

const FLOWERS: [&str; 5] = ["dandelion", "poppy", "cornflower", "oxeye_daisy", "azure_bluet"];
const BLOB_NAMES: [&str; 6] = ["dirt", "gravel", "granite", "diorite", "andesite", "tuff"];
const ORE_NAMES: [&str; 8] = ["coal", "iron", "copper", "gold", "redstone", "lapis", "diamond", "emerald"];
const TREE_WOODS: [&str; 6] = ["oak", "oak", "birch", "spruce", "acacia", "jungle"];

impl Generator {
    /// Generator with the long-standing live decoration (no vanilla vegetation pass).
    pub fn new(seed: i64) -> Self {
        Self::with_options(seed, false)
    }

    /// `vanilla_vegetation`: decorate through `rine-worldgen` (carved terrain plus vanilla
    /// grass, flowers and moss). Changes newly generated chunks and is about 3x slower
    /// per chunk, so it is off unless the owner turns it on (`rine.toml`).
    pub fn with_options(seed: i64, vanilla_vegetation: bool) -> Self {
        Self::build(seed, vanilla_vegetation, None)
    }

    /// As `with_options`, keeping the vanilla decoration frontier under `<world_dir>/worldgen`.
    pub fn for_world(seed: i64, vanilla_vegetation: bool, world_dir: &str) -> Self {
        Self::build(seed, vanilla_vegetation, Some(world_dir))
    }

    fn build(seed: i64, vanilla_vegetation: bool, world_dir: Option<&str>) -> Self {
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
        let vanilla = Arc::new(rine_worldgen::Overworld::new(seed));
        let vegetation = if !vanilla_vegetation {
            None
        } else {
            match rine_worldgen::pipeline::Pipeline::vanilla(Arc::clone(&vanilla)) {
                Ok(pipeline) => Some({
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
        }
    }

    /// Generated chunks depend on the order they were requested in (vanilla decoration): the caller must
    /// save every generated chunk, since asking again does not rebuild the same chunk.
    pub fn saves_generated(&self) -> bool {
        self.vegetation.is_some()
    }

    /// The world saved generated chunk `pos`: record it as final in the frontier store right away.
    pub fn chunk_saved(&self, pos: ChunkPos) {
        if let Some(p) = &self.vegetation {
            p.mark_stored(pos.x, pos.z);
        }
    }

    /// Writes the decoration frontier. Call after the generated chunks are saved, at every world save.
    pub fn persist(&self) {
        if let Some(p) = &self.vegetation {
            p.persist();
        }
    }

    /// `Biome.getTemperature(pos, seaLevel)` of a synced biome id at a block position (0.8 if unknown).
    pub fn temperature(&self, biome: u8, x: i32, y: i32, z: i32) -> f32 {
        match self.biome_vanilla[biome as usize] {
            u16::MAX => 0.8,
            i => self.vanilla.biome_temperature(i, x, y, z),
        }
    }

    /// `Biome.hasPrecipitation` of a synced biome id.
    pub fn has_precipitation(&self, biome: u8) -> bool {
        self.biome_precip[biome as usize]
    }

    pub fn bone_meal_biome_sample(&self, x: i32, y: i32, z: i32) -> (i32, i32, i32) {
        let (qx, qy, qz) = self.vanilla.biome_quart(x, y, z);
        (qx * 4, qy * 4, qz * 4)
    }

    /// Map palette names to state / biome ids, extending the caches as the
    /// (global, append-only) rine-worldgen palettes grow.
    fn map_palettes(&self, cb: &rine_worldgen::ChunkBlocks) -> (Vec<u16>, Vec<u8>) {
        let data = rine_data::get();
        {
            let p = self.palette.read();
            let bm = self.biome_map.read();
            if p.len() >= cb.palette.len() && bm.len() >= cb.biome_palette.len() {
                return (p.clone(), bm.clone());
            }
        }
        let mut p = self.palette.write();
        for name in &cb.palette[p.len().min(cb.palette.len())..] {
            let id = data.blocks.parse_state(name).unwrap_or_else(|| {
                let base = name.split('[').next().unwrap_or(name);
                data.blocks.default_state(base)
            });
            p.push(id);
        }
        let reg = data.registries.synced("minecraft:worldgen/biome");
        let mut bm = self.biome_map.write();
        for name in &cb.biome_palette[bm.len().min(cb.biome_palette.len())..] {
            bm.push(reg.id(name).unwrap_or(0) as u8);
        }
        (p.clone(), bm.clone())
    }

    /// Pure function of (seed, pos). Thread-safe.
    pub fn generate(&self, pos: ChunkPos) -> Chunk {
        self.generate_with_ticks(pos).0
    }

    pub fn generate_with_ticks(&self, pos: ChunkPos) -> (Chunk, Vec<(rine_protocol::BlockPos, u16)>) {
        if let Some(c) = self.reserved.lock().remove(&pos) {
            return c;
        }
        self.generate_fresh(pos)
    }

    fn generate_fresh(&self, pos: ChunkPos) -> (Chunk, Vec<(rine_protocol::BlockPos, u16)>) {
        let b = &rine_data::get().blocks;
        if let Some(pipeline) = self.vegetation.as_ref() {
            let generated = pipeline.full_chunk(pos.x, pos.z);
            let cb = &generated.blocks;
            debug_assert_eq!(cb.min_y, MIN_Y);
            let qh = (cb.height / 4) as usize;
            let pal = &self.vanilla_pal;
            let mut chunk = Chunk::from_worldgen_blocks(pos, &cb.blocks, pal, &cb.biomes, &self.vanilla_bmap, qh);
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
            return (chunk, ticks);
        }

        let raw = self.vanilla.generate(pos.x, pos.z);
        let (pal, bmap) = self.map_palettes(&raw);
        debug_assert_eq!(raw.min_y, MIN_Y);
        let mut grid = Grid::new(self.ids.air);
        for (i, &v) in raw.blocks.iter().enumerate().take(grid.data.len()) {
            grid.data[i] = pal[v as usize];
        }
        let qh = (raw.height / 4) as usize;
        // columns: surface = highest motion-blocking non-fluid block, biome there
        let mut cols = [Column { surface: MIN_Y, biome: Biome::Plains }; 256];
        for lz in 0..16i32 {
            for lx in 0..16i32 {
                let mut y = MIN_Y + raw.height - 1;
                while y > MIN_Y {
                    let st = grid.get(lx, y, lz);
                    if !b.is_air(st) && !b.has(st, rine_data::blocks::flag::NO_COLLISION) {
                        break;
                    }
                    y -= 1;
                }
                let qy = (((y + 1 - MIN_Y) >> 2) as usize).min(qh - 1);
                let bi = raw.biomes[(qy * 4 + (lz as usize >> 2)) * 4 + (lx as usize >> 2)];
                let name = raw.biome_palette[bi as usize].as_str();
                cols[(lz * 16 + lx) as usize] = Column { surface: y, biome: biome::from_vanilla(name) };
            }
        }
        ores::place(&mut grid, &self.ids, self.seed, pos.x, pos.z, &cols);
        trees::place_local(&mut grid, &self.ids, self.seed, pos.x, pos.z, &cols);
        decor::place_local(&mut grid, &self.ids, self.seed, pos.x, pos.z, &cols);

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
            for qy in 0..4usize {
                for qz in 0..4usize {
                    for qx in 0..4usize {
                        let gy = (sy * 4 + qy).min(qh - 1);
                        let bi = raw.biomes[(gy * 4 + qz) * 4 + qx];
                        sec.biomes[(qy << 4) | (qz << 2) | qx] = bmap[bi as usize];
                    }
                }
            }
        }
        chunk.finish_bulk();
        (chunk, Vec::new())
    }

    /// Column data for one world position (spawn search, neighbour checks).
    fn column_at(&self, x: i32, z: i32) -> Column {
        terrain::column_at(&self.noise, self.seed, x, z)
    }

    /// A chunk for the spawn search: a saved one from `load`, else generated. With vanilla decoration a
    /// generated one is kept for the world's later request.
    fn spawn_probe(&self, pos: ChunkPos, load: &dyn Fn(ChunkPos) -> Option<Chunk>) -> Chunk {
        if let Some(c) = load(pos) {
            return c;
        }
        let mut reserved = self.reserved.lock();
        if let Some((c, _)) = reserved.get(&pos) {
            return c.clone();
        }
        drop(reserved);
        let (chunk, ticks) = self.generate_fresh(pos);
        if self.saves_generated() {
            reserved = self.reserved.lock();
            reserved.insert(pos, (chunk.clone(), ticks));
        }
        chunk
    }

    /// A standing position (feet y) near (0, 0): solid dry ground with two
    /// air blocks above, searched outward chunk by chunk on the real terrain.
    pub fn find_spawn(&self) -> (i32, i32, i32) {
        self.find_spawn_with(|_| None)
    }

    /// `find_spawn` reading already saved chunks through `load` (a generated chunk is never generated twice).
    pub fn find_spawn_with(&self, load: impl Fn(ChunkPos) -> Option<Chunk>) -> (i32, i32, i32) {
        let b = &rine_data::get().blocks;
        for r in 0..=16i32 {
            for cz in -r..=r {
                for cx in -r..=r {
                    if cx.abs() != r && cz.abs() != r {
                        continue;
                    }
                    let pos = ChunkPos::new(cx, cz);
                    let chunk = self.spawn_probe(pos, &load);
                    for lz in [8, 4, 12, 0, 15] {
                        for lx in [8, 4, 12, 0, 15] {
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
        (0, 100, 0)
    }
}

/// `minecraft:block_entity_type` registry id of a block entity type name.
fn block_entity_type(name: &str) -> Option<u32> {
    rine_data::get().registries.find("minecraft:block_entity_type").and_then(|r| r.id(name))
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
    })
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
        assert!(g.vegetation.is_some());
        assert!(Generator::new(12345).vegetation.is_none(), "off by default");
        let bedrock = g.ids.bedrock;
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
        let probed = g.reserved.lock().len();
        assert!(probed > 0);
        let pos = ChunkPos::of_block(x, z);
        let expect = blocks_of(&g.reserved.lock()[&pos].0);
        assert_eq!(blocks_of(&g.generate(pos)), expect);
        assert_eq!(g.reserved.lock().len(), probed - 1, "taken once");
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
        assert!(Generator::with_options(7, true).vegetation.is_some(), "vanilla decoration fell back to the legacy generator");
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
                        if c.get(lx, y, lz) == g.ids.air {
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
        let pipeline = g.vegetation.as_ref().unwrap();
        let pos = ChunkPos::new(2, -3);
        let generated = pipeline.full_chunk(pos.x, pos.z);
        let cb = &generated.blocks;
        let qh = (cb.height / 4) as usize;
        let fast = Chunk::from_worldgen_blocks(pos, &cb.blocks, &g.vanilla_pal, &cb.biomes, &g.vanilla_bmap, qh);

        let mut legacy = Chunk::new(pos);
        for sy in 0..SECTIONS {
            let slice = &cb.blocks[sy * 4096..(sy + 1) * 4096];
            for (i, &raw) in slice.iter().enumerate() {
                let st = g.vanilla_pal[raw as usize];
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
                        legacy.sections[sy].biomes[(qy << 4) | (qz << 2) | qx] = g.vanilla_bmap[bi as usize];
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
}
