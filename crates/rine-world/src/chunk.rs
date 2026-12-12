//! Chunk storage. A section stores block states as a flat `[u16; 4096]`
//! (index `(y << 8) | (z << 4) | x`, same as vanilla) so get/set are a single
//! array access. All-air (or any single-state) sections keep no array at all.
//! Palettes only exist transiently when encoding for the network or disk.

pub const MIN_Y: i32 = -64;
pub const HEIGHT: i32 = 384;
pub const MAX_Y: i32 = MIN_Y + HEIGHT - 1; // 319
pub const SECTIONS: usize = (HEIGHT / 16) as usize; // 24

use crate::dim::DimensionId;
use std::sync::{Arc, OnceLock};

pub fn full_sky_ref() -> &'static Arc<[u8; 2048]> {
    static FULL: OnceLock<Arc<[u8; 2048]>> = OnceLock::new();
    FULL.get_or_init(|| Arc::new([0xFF; 2048]))
}

#[inline]
pub fn full_sky_arc() -> Arc<[u8; 2048]> {
    Arc::clone(full_sky_ref())
}

#[inline]
pub fn is_full_sky_arc(a: &Arc<[u8; 2048]>) -> bool {
    Arc::ptr_eq(a, full_sky_ref())
}

/// Lazily cached distance-sorted chunk offsets `(dx, dz)` for view distances `0..=64`.
pub fn spiral_offsets(r: i32) -> std::borrow::Cow<'static, [(i32, i32)]> {
    const MAX_CACHED_R: usize = 64;
    static TABLE: [OnceLock<Vec<(i32, i32)>>; MAX_CACHED_R + 1] = [const { OnceLock::new() }; MAX_CACHED_R + 1];
    let make = |rad: i32| -> Vec<(i32, i32)> {
        let side = (rad * 2 + 1) as usize;
        let mut v = Vec::with_capacity(side * side);
        for dx in -rad..=rad {
            for dz in -rad..=rad {
                v.push((dx, dz));
            }
        }
        v.sort_by_key(|&(dx, dz)| (dx * dx + dz * dz, dx, dz));
        v
    };
    if r >= 0 && (r as usize) <= MAX_CACHED_R {
        std::borrow::Cow::Borrowed(TABLE[r as usize].get_or_init(|| make(r)).as_slice())
    } else {
        std::borrow::Cow::Owned(make(r.max(0)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ChunkPos {
    pub x: i32,
    pub z: i32,
}

impl ChunkPos {
    pub const fn new(x: i32, z: i32) -> Self {
        Self { x, z }
    }
    pub fn of_block(bx: i32, bz: i32) -> Self {
        Self { x: bx >> 4, z: bz >> 4 }
    }
    /// vanilla ChunkPos.pack(): x low 32 bits, z high 32 bits
    pub fn pack(self) -> i64 {
        (self.x as u32 as i64) | ((self.z as u32 as i64) << 32)
    }
    pub fn dist2(self, o: ChunkPos) -> i32 {
        let dx = self.x - o.x;
        let dz = self.z - o.z;
        dx * dx + dz * dz
    }
}

#[derive(Clone)]
pub struct Section {
    /// None => every block equals `single`.
    pub blocks: Option<Arc<[u16; 4096]>>,
    pub single: u16,
    /// Count of non-air blocks (vanilla nonEmptyBlockCount).
    pub non_air: u16,
    /// Count of blocks with a fluid (vanilla fluidCount).
    pub fluids: u16,
    /// Count of randomly ticking states (vanilla tickingBlockCount); random
    /// ticks skip sections where it is zero.
    pub ticking: u16,
    /// Biome ids (index into synced worldgen/biome registry), 4x4x4 quarts,
    /// index `(qy << 4) | (qz << 2) | qx`.
    pub biomes: [u8; 64],
    /// Nibble arrays, vanilla layout (index = block index, low nibble first).
    pub sky: Option<Arc<[u8; 2048]>>,
    pub block_light: Option<Arc<[u8; 2048]>>,
}

impl Default for Section {
    fn default() -> Self {
        Self { blocks: None, single: 0, non_air: 0, fluids: 0, ticking: 0, biomes: [0; 64], sky: None, block_light: None }
    }
}

#[inline]
pub fn idx(x: usize, y: usize, z: usize) -> usize {
    (y << 8) | (z << 4) | x
}

impl Section {
    #[inline]
    pub fn get(&self, i: usize) -> u16 {
        match &self.blocks {
            Some(b) => b[i],
            None => self.single,
        }
    }

    /// Set block at index; returns the old state. Keeps counts up to date.
    pub fn set(&mut self, i: usize, state: u16) -> u16 {
        let old = self.get(i);
        if old == state {
            return old;
        }
        let arr = self.blocks.get_or_insert_with(|| Arc::new([self.single; 4096]));
        Arc::make_mut(arr)[i] = state;
        let b = &rine_data::get().blocks;
        if !b.is_air(old) {
            self.non_air -= 1;
        }
        if !b.is_air(state) {
            self.non_air += 1;
        }
        let fl = rine_data::blocks::flag::WATER | rine_data::blocks::flag::LAVA;
        if b.has(old, fl) {
            self.fluids -= 1;
        }
        if b.has(state, fl) {
            self.fluids += 1;
        }
        let rt = rine_data::blocks::flag::RANDOM_TICK;
        if b.has(old, rt) {
            self.ticking -= 1;
        }
        if b.has(state, rt) {
            self.ticking += 1;
        }
        old
    }

    /// Fill the whole section with one state (cheap: drops the array).
    pub fn fill(&mut self, state: u16) {
        self.blocks = None;
        self.single = state;
        let b = &rine_data::get().blocks;
        self.non_air = if b.is_air(state) { 0 } else { 4096 };
        let fl = rine_data::blocks::flag::WATER | rine_data::blocks::flag::LAVA;
        self.fluids = if b.has(state, fl) { 4096 } else { 0 };
        self.ticking = if b.has(state, rine_data::blocks::flag::RANDOM_TICK) { 4096 } else { 0 };
    }

    pub fn is_empty(&self) -> bool {
        self.non_air == 0
    }

    /// Recompute counts and collapse to single-value if possible.
    pub fn recount(&mut self) {
        let b = &rine_data::get().blocks;
        let fl = rine_data::blocks::flag::WATER | rine_data::blocks::flag::LAVA;
        if let Some(arr) = &self.blocks {
            let first = arr[0];
            let mut uniform = true;
            let mut na = 0u16;
            let mut fc = 0u16;
            let mut tc = 0u16;
            let rt = rine_data::blocks::flag::RANDOM_TICK;
            for &s in arr.iter() {
                uniform &= s == first;
                if !b.is_air(s) {
                    na += 1;
                }
                if b.has(s, fl) {
                    fc += 1;
                }
                if b.has(s, rt) {
                    tc += 1;
                }
            }
            self.non_air = na;
            self.fluids = fc;
            self.ticking = tc;
            if uniform {
                self.blocks = None;
                self.single = first;
            }
        } else {
            self.fill(self.single);
        }
    }
}

/// Vanilla 26.3 `ChunkStatus` (`world/level/chunk/status/ChunkStatus.java`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
#[repr(u8)]
pub enum ChunkStatus {
    Empty = 0,
    StructureStarts = 1,
    StructureReferences = 2,
    Biomes = 3,
    /// `minecraft:terrain` (26.3 merged status; also maps legacy `noise`/`surface`/`carvers`).
    Terrain = 4,
    Features = 5,
    InitializeLight = 6,
    Light = 7,
    Spawn = 8,
    #[default]
    Full = 9,
}

impl ChunkStatus {
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.strip_prefix("minecraft:").unwrap_or(raw);
        match s {
            "empty" => Some(Self::Empty),
            "structure_starts" => Some(Self::StructureStarts),
            "structure_references" => Some(Self::StructureReferences),
            "biomes" => Some(Self::Biomes),
            "terrain" | "noise" | "surface" | "carvers" => Some(Self::Terrain),
            "features" => Some(Self::Features),
            "initialize_light" => Some(Self::InitializeLight),
            "light" => Some(Self::Light),
            "spawn" => Some(Self::Spawn),
            "full" => Some(Self::Full),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Empty => "minecraft:empty",
            Self::StructureStarts => "minecraft:structure_starts",
            Self::StructureReferences => "minecraft:structure_references",
            Self::Biomes => "minecraft:biomes",
            Self::Terrain => "minecraft:terrain",
            Self::Features => "minecraft:features",
            Self::InitializeLight => "minecraft:initialize_light",
            Self::Light => "minecraft:light",
            Self::Spawn => "minecraft:spawn",
            Self::Full => "minecraft:full",
        }
    }

    #[inline]
    pub const fn has_terrain(self) -> bool {
        (self as u8) >= (Self::Terrain as u8)
    }

    #[inline]
    pub const fn is_or_after(self, other: Self) -> bool {
        (self as u8) >= (other as u8)
    }
}

/// Scheduled block or fluid tick persisted in Anvil `block_ticks` / `fluid_ticks` (`SavedTick.java`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedTick {
    /// Registry resource id (e.g. `"minecraft:repeater"` or `"minecraft:water"`).
    pub id: String,
    pub x: i32,
    pub y: i32,
    pub z: i32,
    /// Relative delay in ticks (`t`).
    pub delay: i32,
    /// `TickPriority` value (`p`, `-3..=3`, `0` = normal).
    pub priority: i32,
}

/// Chunk structure metadata persisted in Anvil `structures` (`starts` and `References`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChunkStructures {
    /// `structures.starts`: structure resource id -> `StructureStart` NBT compound.
    pub starts: Vec<(String, rine_protocol::nbt::Tag)>,
    /// `structures.References`: structure resource id -> packed `ChunkPos` longs (`(x & 0xFFFF_FFFF) | (z << 32)`).
    pub references: Vec<(String, Vec<i64>)>,
}

#[derive(Clone)]
pub struct Chunk {
    pub pos: ChunkPos,
    pub dim: DimensionId,
    pub min_y: i32,
    pub sections: Vec<Section>,
    /// Highest Y+1 of a motion-blocking block per column (x + z*16), as
    /// vanilla heightmap values (0 = nothing, value = y - min_y + 1).
    pub motion_blocking: [u16; 256],
    pub world_surface: [u16; 256],
    pub motion_blocking_no_leaves: [u16; 256],
    /// `Heightmap.Types.OCEAN_FLOOR`: highest Y+1 of a solid motion-blocking block (excludes fluids).
    pub ocean_floor: [u16; 256],
    /// Bumped on every modification; encoders cache by version.
    pub version: u64,
    /// Needs saving.
    pub dirty: bool,
    /// True once lighting was computed with all 8 horizontal neighbors (or loaded from vanilla `isLightOn`).
    pub light_complete: bool,
    /// Block entity data (chests, signs...), keyed by packed local index.
    pub block_entities: Vec<BlockEntity>,
    /// World game tick when this chunk was last saved (`LastUpdate`).
    pub last_update: i64,
    /// Cumulative ticks players have spent near this chunk (`InhabitedTime`).
    pub inhabited_time: i64,
    /// Chunk generation status (`Status`); non-full proto chunks loaded from Anvil are promoted to `Full`.
    pub status: ChunkStatus,
    /// Persisted scheduled block ticks (`block_ticks`).
    pub block_ticks: Vec<SavedTick>,
    /// Persisted scheduled fluid ticks (`fluid_ticks`).
    pub fluid_ticks: Vec<SavedTick>,
    /// Persisted structure starts & references (`structures`).
    pub structures: ChunkStructures,
    /// Extreme block light section below `min_y` (`sy = -1`, `min_section_y - 1`).
    pub block_light_below: Option<Arc<[u8; 2048]>>,
    /// Extreme block light section above `max_y` (`sy = n_sec`, `min_section_y + n_sec`).
    pub block_light_above: Option<Arc<[u8; 2048]>>,
    /// Extreme sky light section below `min_y` (`sy = -1`, `min_section_y - 1`).
    pub sky_light_below: Option<Arc<[u8; 2048]>>,
    /// Extreme sky light section above `max_y` (`sy = n_sec`, `min_section_y + n_sec`).
    pub sky_light_above: Option<Arc<[u8; 2048]>>,
    /// Cached `ChunkSkyLightSources` lowest sky-source Y per column (`x + z*16`, `min_y - 1` = open to void).
    pub sky_light_sources: [i16; 256],
    /// `version` at which `sky_light_sources` was computed (`u64::MAX` = uninitialized).
    pub sky_sources_version: u64,
    /// Optional Vanilla 26.3 `blending_data` persisted in Anvil for chunk-boundary blending.
    pub blending_data: Option<rine_worldgen::blending::BlendingData>,
    /// Optional Vanilla 26.3 `below_zero_retrogen` (`(target_status, missing_bedrock)`).
    pub below_zero_retrogen: Option<(ChunkStatus, [u64; 4])>,
    /// Persisted Anvil `PostProcessing` list (proto-chunk post-processing block positions).
    pub post_processing: Option<rine_protocol::nbt::Tag>,
    /// Persisted Anvil `UpgradeData` compound (legacy chunk upgrade metadata).
    pub upgrade_data: Option<rine_protocol::nbt::Tag>,
}

#[derive(Clone, Debug)]
pub struct BlockEntity {
    pub x: u8,
    pub y: i16,
    pub z: u8,
    pub type_id: u32,
    pub nbt: Option<rine_protocol::nbt::Tag>,
}

impl Chunk {
    pub fn new(pos: ChunkPos) -> Self {
        Self::new_for(pos, DimensionId::Overworld)
    }

    pub fn new_for(pos: ChunkPos, dim: DimensionId) -> Self {
        Self::new_with_bounds(pos, dim, dim.min_y(), dim.sections())
    }

    /// Creates an empty chunk with explicit vertical bounds `(min_y, n_sections)`.
    pub fn new_with_bounds(pos: ChunkPos, dim: DimensionId, min_y: i32, n_sections: usize) -> Self {
        Self {
            pos,
            dim,
            min_y,
            sections: vec![Section::default(); n_sections.max(1)],
            motion_blocking: [0; 256],
            world_surface: [0; 256],
            motion_blocking_no_leaves: [0; 256],
            ocean_floor: [0; 256],
            version: 0,
            dirty: true,
            light_complete: false,
            block_entities: Vec::new(),
            last_update: 0,
            inhabited_time: 0,
            status: ChunkStatus::Full,
            block_ticks: Vec::new(),
            fluid_ticks: Vec::new(),
            structures: ChunkStructures::default(),
            block_light_below: None,
            block_light_above: None,
            sky_light_below: None,
            sky_light_above: None,
            sky_light_sources: [(min_y - 1) as i16; 256],
            sky_sources_version: u64::MAX,
            blending_data: None,
            below_zero_retrogen: None,
            post_processing: None,
            upgrade_data: None,
        }
    }

    /// Increment `InhabitedTime` by `ticks` (`LevelChunk.incrementInhabitedTime`).
    #[inline]
    pub fn add_inhabited_time(&mut self, ticks: i64) {
        self.inhabited_time = self.inhabited_time.saturating_add(ticks);
    }

    #[inline]
    pub fn min_y(&self) -> i32 {
        self.min_y
    }

    #[inline]
    pub fn max_y(&self) -> i32 {
        self.min_y + self.height() - 1
    }

    #[inline]
    pub fn height(&self) -> i32 {
        (self.sections.len() as i32) * 16
    }

    #[inline]
    pub fn min_section_y(&self) -> i32 {
        self.min_y >> 4
    }

    /// Local x/z in 0..16, world y in min_y..=max_y.
    #[inline]
    pub fn get(&self, x: i32, y: i32, z: i32) -> u16 {
        let min_y = self.min_y();
        if y < min_y || y > self.max_y() {
            return 0;
        }
        let sy = ((y - min_y) >> 4) as usize;
        self.sections[sy].get(idx(x as usize & 15, (y & 15) as usize, z as usize & 15))
    }

    /// Set a block. Returns old state. Updates heightmaps incrementally.
    pub fn set(&mut self, x: i32, y: i32, z: i32, state: u16) -> u16 {
        let min_y = self.min_y();
        if y < min_y || y > self.max_y() {
            return 0;
        }
        let sy = ((y - min_y) >> 4) as usize;
        let (lx, lz) = (x as usize & 15, z as usize & 15);
        let old = self.sections[sy].set(idx(lx, (y & 15) as usize, lz), state);
        if old != state {
            self.version += 1;
            self.dirty = true;
            self.update_height(lx, lz, y, state);
        }
        old
    }

    /// Set without heightmap/version bookkeeping (bulk generation). Call
    /// `finish_bulk()` afterwards.
    #[inline]
    pub fn set_raw(&mut self, x: i32, y: i32, z: i32, state: u16) {
        let min_y = self.min_y();
        if y < min_y || y > self.max_y() {
            return;
        }
        let sy = ((y - min_y) >> 4) as usize;
        let s = &mut self.sections[sy];
        let i = idx(x as usize & 15, (y & 15) as usize, z as usize & 15);
        if s.blocks.is_none() && s.single == state {
            return;
        }
        let arr = s.blocks.get_or_insert_with(|| Arc::new([s.single; 4096]));
        Arc::make_mut(arr)[i] = state;
    }

    pub fn finish_bulk(&mut self) {
        for s in &mut self.sections {
            s.recount();
        }
        self.recalc_heightmaps();
        self.version += 1;
        self.dirty = true;
    }

    pub fn biome_at(&self, x: i32, y: i32, z: i32) -> u8 {
        let min_y = self.min_y();
        let y = y.clamp(min_y, self.max_y());
        let sy = ((y - min_y) >> 4) as usize;
        let (qx, qy, qz) = ((x as usize & 15) >> 2, ((y & 15) as usize) >> 2, (z as usize & 15) >> 2);
        self.sections[sy].biomes[(qy << 4) | (qz << 2) | qx]
    }

    pub fn fill_biome(&mut self, biome: u8) {
        for s in &mut self.sections {
            s.biomes = [biome; 64];
        }
    }

    fn blocks_motion(state: u16) -> bool {
        let b = &rine_data::get().blocks;
        use rine_data::blocks::flag::*;
        b.has(state, SOLID | WATER | LAVA)
    }

    /// `Heightmap.MATERIAL_MOTION_BLOCKING`: solid blocks only (excludes fluids), used for `OCEAN_FLOOR`.
    #[inline]
    fn blocks_motion_solid(state: u16) -> bool {
        rine_data::get().blocks.has(state, rine_data::blocks::flag::SOLID)
    }

    fn update_height(&mut self, lx: usize, lz: usize, y: i32, state: u16) {
        let col = lx + lz * 16;
        let hv = (y - self.min_y() + 1) as u16;
        let b = &rine_data::get().blocks;
        let air = b.is_air(state);
        let solid = Self::blocks_motion_solid(state);
        let mb = Self::blocks_motion(state);
        if !air && hv > self.world_surface[col] {
            self.world_surface[col] = hv;
        }
        if mb && hv > self.motion_blocking[col] {
            self.motion_blocking[col] = hv;
        }
        if mb && !is_leaves(state) && hv > self.motion_blocking_no_leaves[col] {
            self.motion_blocking_no_leaves[col] = hv;
        }
        if solid && hv > self.ocean_floor[col] {
            self.ocean_floor[col] = hv;
        }
        // block removed at the top: rescan the column downward
        if hv == self.world_surface[col] && air
            || hv == self.motion_blocking[col] && !mb
            || hv == self.motion_blocking_no_leaves[col] && (!mb || is_leaves(state))
            || hv == self.ocean_floor[col] && !solid
        {
            self.recalc_column(lx, lz);
        }
    }

    fn recalc_column(&mut self, lx: usize, lz: usize) {
        self.recalc_column_from(lx, lz, self.max_y());
    }

    pub fn recalc_heightmaps(&mut self) {
        for lz in 0..16 {
            for lx in 0..16 {
                self.recalc_column(lx, lz);
            }
        }
    }

    /// Highest non-air block Y at local column, or min_y-1.
    pub fn surface_y(&self, lx: i32, lz: i32) -> i32 {
        self.world_surface[(lx as usize & 15) + (lz as usize & 15) * 16] as i32 + self.min_y() - 1
    }

    /// Highest solid motion-blocking block Y (`OCEAN_FLOOR`, excluding fluids), or min_y-1.
    pub fn ocean_floor_y(&self, lx: i32, lz: i32) -> i32 {
        self.ocean_floor[(lx as usize & 15) + (lz as usize & 15) * 16] as i32 + self.min_y() - 1
    }

    /// Build a chunk directly from `rine-worldgen` flat `(blocks, biomes)` buffers
    /// without an intermediate `Grid` or redundant recount/heightmap sweeps.
    pub fn from_worldgen_blocks(pos: ChunkPos, raw_blocks: &[u16], pal: &[u16], raw_biomes: &[u16], bmap: &[u8], qh: usize) -> Self {
        Self::from_worldgen_blocks_dim(pos, DimensionId::Overworld, raw_blocks, pal, raw_biomes, bmap, qh)
    }

    /// Dimension-aware variant of `from_worldgen_blocks`.
    pub fn from_worldgen_blocks_dim(
        pos: ChunkPos,
        dim: DimensionId,
        raw_blocks: &[u16],
        pal: &[u16],
        raw_biomes: &[u16],
        bmap: &[u8],
        qh: usize,
    ) -> Self {
        Self::from_worldgen_blocks_with_min_y(pos, dim, dim.min_y(), raw_blocks, pal, raw_biomes, bmap, qh)
    }

    /// Dimension-aware variant supporting presets whose generator `raw_min_y` differs from `dim.min_y()`
    /// (e.g. `FloatingIslands` with `raw_min_y = 0, height = 256` inside an Overworld chunk `min_y = -64`).
    #[allow(clippy::too_many_arguments)]
    pub fn from_worldgen_blocks_with_min_y(
        pos: ChunkPos,
        dim: DimensionId,
        raw_min_y: i32,
        raw_blocks: &[u16],
        pal: &[u16],
        raw_biomes: &[u16],
        bmap: &[u8],
        qh: usize,
    ) -> Self {
        Self::from_worldgen_blocks_with_bounds(
            pos,
            dim,
            dim.min_y(),
            dim.sections(),
            raw_min_y,
            raw_blocks,
            pal,
            raw_biomes,
            bmap,
            qh,
        )
    }

    /// Builds a chunk directly from `rine-worldgen` flat buffers with explicit chunk bounds `(chunk_min_y, n_sec)`.
    #[allow(clippy::too_many_arguments)]
    pub fn from_worldgen_blocks_with_bounds(
        pos: ChunkPos,
        dim: DimensionId,
        chunk_min_y: i32,
        n_sec: usize,
        raw_min_y: i32,
        raw_blocks: &[u16],
        pal: &[u16],
        raw_biomes: &[u16],
        bmap: &[u8],
        qh: usize,
    ) -> Self {
        let b = &rine_data::get().blocks;
        let fl = rine_data::blocks::flag::WATER | rine_data::blocks::flag::LAVA;
        let rt = rine_data::blocks::flag::RANDOM_TICK;
        let n_sec = n_sec.max(1);
        let sec_offset = (raw_min_y - chunk_min_y) >> 4;
        let raw_n_sec = raw_blocks.len() / 4096;
        let mut sections = Vec::with_capacity(n_sec);
        let mut top_non_air_sy: Option<usize> = None;
        for sy in 0..n_sec {
            let src_sy_i = sy as i32 - sec_offset;
            let mut biomes = [0u8; 64];
            if qh > 0 {
                let q_max = qh - 1;
                for qy in 0..4usize {
                    let gy = (src_sy_i * 4 + qy as i32).clamp(0, q_max as i32) as usize;
                    for qz in 0..4usize {
                        for qx in 0..4usize {
                            let bi = raw_biomes.get((gy * 4 + qz) * 4 + qx).copied().unwrap_or(0);
                            biomes[(qy << 4) | (qz << 2) | qx] = bmap.get(bi as usize).copied().unwrap_or(0);
                        }
                    }
                }
            }
            if src_sy_i < 0 || (src_sy_i as usize) >= raw_n_sec {
                sections.push(Section { biomes, ..Section::default() });
                continue;
            }
            let src_sy = src_sy_i as usize;
            let slice = &raw_blocks[src_sy * 4096..(src_sy + 1) * 4096];
            let first = pal[slice[0] as usize];
            let mut buf = [0u16; 4096];
            let mut uniform = true;
            let mut na = 0u16;
            let mut fc = 0u16;
            let mut tc = 0u16;
            for (dst, &raw) in buf.iter_mut().zip(slice.iter()) {
                let st = pal[raw as usize];
                *dst = st;
                uniform &= st == first;
                let info = b.state(st);
                if info.flags & rine_data::blocks::flag::AIR == 0 {
                    na += 1;
                }
                if info.flags & fl != 0 {
                    fc += 1;
                }
                if info.flags & rt != 0 {
                    tc += 1;
                }
            }
            if na > 0 {
                top_non_air_sy = Some(sy);
            }
            let (blocks, single) = if uniform { (None, first) } else { (Some(Arc::new(buf)), 0) };
            sections.push(Section { blocks, single, non_air: na, fluids: fc, ticking: tc, biomes, sky: None, block_light: None });
        }
        let mut chunk = Self {
            pos,
            dim,
            min_y: chunk_min_y,
            sections,
            motion_blocking: [0; 256],
            world_surface: [0; 256],
            motion_blocking_no_leaves: [0; 256],
            ocean_floor: [0; 256],
            version: 1,
            dirty: true,
            light_complete: false,
            block_entities: Vec::new(),
            last_update: 0,
            inhabited_time: 0,
            status: ChunkStatus::Full,
            block_ticks: Vec::new(),
            fluid_ticks: Vec::new(),
            structures: ChunkStructures::default(),
            block_light_below: None,
            block_light_above: None,
            sky_light_below: None,
            sky_light_above: None,
            sky_light_sources: [(chunk_min_y - 1) as i16; 256],
            sky_sources_version: u64::MAX,
            blending_data: None,
            below_zero_retrogen: None,
            post_processing: None,
            upgrade_data: None,
        };
        if let Some(top_sy) = top_non_air_sy {
            let top_y = chunk_min_y + (top_sy as i32) * 16 + 15;
            for lz in 0..16 {
                for lx in 0..16 {
                    chunk.recalc_column_from(lx, lz, top_y);
                }
            }
        }
        chunk
    }

    fn recalc_column_from(&mut self, lx: usize, lz: usize, start_y: i32) {
        let min_y = self.min_y();
        let col = lx + lz * 16;
        let b = &rine_data::get().blocks;
        let (mut ws, mut mb, mut mbnl, mut of) = (0u16, 0u16, 0u16, 0u16);
        let mut y = start_y;
        while y >= min_y && (ws == 0 || mb == 0 || mbnl == 0 || of == 0) {
            let sy = ((y - min_y) >> 4) as usize;
            let s = &self.sections[sy];
            if s.blocks.is_none() && b.is_air(s.single) {
                y = min_y + (sy as i32) * 16 - 1;
                continue;
            }
            let st = s.get(idx(lx, (y & 15) as usize, lz));
            let hv = (y - min_y + 1) as u16;
            if ws == 0 && !b.is_air(st) {
                ws = hv;
            }
            if mb == 0 && Self::blocks_motion(st) {
                mb = hv;
            }
            if mbnl == 0 && Self::blocks_motion(st) && !is_leaves(st) {
                mbnl = hv;
            }
            if of == 0 && Self::blocks_motion_solid(st) {
                of = hv;
            }
            y -= 1;
        }
        self.world_surface[col] = ws;
        self.motion_blocking[col] = mb;
        self.motion_blocking_no_leaves[col] = mbnl;
        self.ocean_floor[col] = of;
    }
}

pub fn is_leaves(state: u16) -> bool {
    static TABLE: std::sync::OnceLock<Vec<bool>> = std::sync::OnceLock::new();
    let b = &rine_data::get().blocks;
    let t = TABLE.get_or_init(|| b.blocks.iter().map(|blk| blk.name.ends_with("_leaves")).collect());
    t.get(b.state(state).block as usize).copied().unwrap_or(false)
}
