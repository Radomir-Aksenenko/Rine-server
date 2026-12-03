//! Vanilla 26.3 chunk generation pyramid (`ChunkStatus`, `ChunkPyramid`,
//! `ChunkStep`, `ProtoChunk`, `BelowZeroRetrogen`, `BlendingData` metadata).
//!
//! Matches `Paper-26.3/.../world/level/chunk/status/{ChunkStatus,ChunkPyramid,ChunkStep}.java`.

use crate::chunk::{Chunk, ChunkPos, ChunkStatus};
use crate::dim::DimensionId;

/// Vanilla `ChunkType` (`ProtoChunk` for stages `Empty..Spawn`, `LevelChunk` for `Full`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkType {
    ProtoChunk,
    LevelChunk,
}

/// One step in `ChunkPyramid` with its direct & accumulated neighbor dependency radii.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkStep {
    pub target_status: ChunkStatus,
    pub chunk_type: ChunkType,
    pub block_state_write_radius: i32,
    /// Direct dependency table indexed by radius `r`: minimum required status at Chebyshev distance `r`.
    /// `direct_deps[0]` = parent status at distance 0; `direct_deps[r]` = required neighbor status at distance `r`.
    pub direct_radius: usize,
    pub direct_deps: [ChunkStatus; 9],
    /// Accumulated dependency radius (transitively closed across parent steps).
    pub accumulated_radius: usize,
    pub accumulated_deps: [ChunkStatus; 12],
}

impl ChunkStep {
    #[inline]
    pub const fn required_at_distance(&self, dist: usize) -> Option<ChunkStatus> {
        if dist <= self.accumulated_radius && dist < self.accumulated_deps.len() {
            Some(self.accumulated_deps[dist])
        } else {
            None
        }
    }

    /// Vanilla `ChunkStep.getAccumulatedRadiusOf(status)`: maximum distance `r` where
    /// `accumulated_deps[r] >= status` (returns `0` if only needed at self).
    pub const fn accumulated_radius_of(&self, status: ChunkStatus) -> i32 {
        let mut r = self.accumulated_radius;
        loop {
            if (self.accumulated_deps[r] as u8) >= (status as u8) {
                return r as i32;
            }
            if r == 0 {
                return 0;
            }
            r -= 1;
        }
    }
}

/// Vanilla 26.3 `ChunkPyramid` (`GENERATION_PYRAMID` and `LOADING_PYRAMID`).
pub struct ChunkPyramid;

const ALL_STATUSES: [ChunkStatus; 10] = [
    ChunkStatus::Empty,
    ChunkStatus::StructureStarts,
    ChunkStatus::StructureReferences,
    ChunkStatus::Biomes,
    ChunkStatus::Terrain,
    ChunkStatus::Features,
    ChunkStatus::InitializeLight,
    ChunkStatus::Light,
    ChunkStatus::Spawn,
    ChunkStatus::Full,
];

const fn max_status(a: ChunkStatus, b: ChunkStatus) -> ChunkStatus {
    if (a as u8) >= (b as u8) { a } else { b }
}

const fn build_generation_pyramid() -> [ChunkStep; 10] {
    let mut steps = [ChunkStep {
        target_status: ChunkStatus::Empty,
        chunk_type: ChunkType::ProtoChunk,
        block_state_write_radius: -1,
        direct_radius: 0,
        direct_deps: [ChunkStatus::Empty; 9],
        accumulated_radius: 0,
        accumulated_deps: [ChunkStatus::Empty; 12],
    }; 10];

    let mut i = 0usize;
    while i < 10 {
        let st = ALL_STATUSES[i];
        let parent = if i == 0 { ChunkStatus::Empty } else { ALL_STATUSES[i - 1] };
        let chunk_type = if matches!(st, ChunkStatus::Full) {
            ChunkType::LevelChunk
        } else {
            ChunkType::ProtoChunk
        };
        let write_radius = match st {
            ChunkStatus::Terrain => 0,
            ChunkStatus::Features => 1,
            _ => -1,
        };
        let mut direct_deps = [ChunkStatus::Empty; 9];
        direct_deps[0] = parent;
        let mut direct_radius = 0usize;
        match st {
            ChunkStatus::StructureReferences | ChunkStatus::Biomes => {
                direct_radius = 8;
                let mut r = 1usize;
                while r <= 8 {
                    direct_deps[r] = ChunkStatus::StructureStarts;
                    r += 1;
                }
            }
            ChunkStatus::Terrain => {
                direct_radius = 8;
                direct_deps[1] = ChunkStatus::Biomes;
                let mut r = 2usize;
                while r <= 8 {
                    direct_deps[r] = ChunkStatus::StructureStarts;
                    r += 1;
                }
            }
            ChunkStatus::Features => {
                direct_radius = 8;
                direct_deps[1] = ChunkStatus::Terrain;
                let mut r = 2usize;
                while r <= 8 {
                    direct_deps[r] = ChunkStatus::StructureStarts;
                    r += 1;
                }
            }
            ChunkStatus::Light => {
                direct_radius = 1;
                direct_deps[1] = ChunkStatus::InitializeLight;
            }
            ChunkStatus::Spawn => {
                direct_radius = 1;
                direct_deps[1] = ChunkStatus::Biomes;
            }
            _ => {}
        }

        // Accumulate transitive dependencies: for each direct req (dist d, req_status s),
        // expand by `steps[s].accumulated_deps[k]` at distance `d + k`.
        let mut acc_deps = [ChunkStatus::Empty; 12];
        acc_deps[0] = st;
        let mut acc_radius = 0usize;
        if i > 0 {
            let mut d = 0usize;
            while d <= direct_radius {
                let req = direct_deps[d];
                let req_step = steps[req as usize];
                let mut k = 0usize;
                while k <= req_step.accumulated_radius {
                    let dist = d + k;
                    if dist < 12 {
                        let cand = req_step.accumulated_deps[k];
                        if dist > acc_radius && (cand as u8) > 0 {
                            acc_radius = dist;
                        }
                        acc_deps[dist] = max_status(acc_deps[dist], cand);
                    }
                    k += 1;
                }
                d += 1;
            }
        }

        steps[i] = ChunkStep {
            target_status: st,
            chunk_type,
            block_state_write_radius: write_radius,
            direct_radius,
            direct_deps,
            accumulated_radius: acc_radius,
            accumulated_deps: acc_deps,
        };
        i += 1;
    }
    steps
}

const GENERATION_STEPS: [ChunkStep; 10] = build_generation_pyramid();

impl ChunkPyramid {
    /// Returns all 10 Vanilla 26.3 `ChunkStatus` stages in pipeline order.
    #[inline]
    pub const fn statuses() -> &'static [ChunkStatus; 10] {
        &ALL_STATUSES
    }

    /// Vanilla `ChunkPyramid.GENERATION_PYRAMID.getStepTo(status)`.
    #[inline]
    pub const fn generation_step(status: ChunkStatus) -> &'static ChunkStep {
        &GENERATION_STEPS[status as usize]
    }

    /// Vanilla `ChunkLevel.getStatusAroundFullChunk(distanceToFullChunk)`.
    #[inline]
    pub const fn status_around_full(distance: i32) -> Option<ChunkStatus> {
        let full_step = &GENERATION_STEPS[ChunkStatus::Full as usize];
        if distance <= 0 {
            Some(ChunkStatus::Full)
        } else if (distance as usize) <= full_step.accumulated_radius {
            Some(full_step.accumulated_deps[distance as usize])
        } else {
            None
        }
    }

    /// Vanilla `ChunkPyramid.LOADING_PYRAMID`: returns whether `status` requires active
    /// re-execution during chunk loading (`StructureStarts`, `InitializeLight`, `Light`, `Full`).
    #[inline]
    pub const fn loading_runs_task(status: ChunkStatus) -> bool {
        matches!(
            status,
            ChunkStatus::StructureStarts | ChunkStatus::InitializeLight | ChunkStatus::Light | ChunkStatus::Full
        )
    }
}

/// Vanilla `BelowZeroRetrogen` metadata (`net.minecraft.world.level.levelgen.BelowZeroRetrogen`)
/// attached to legacy pre-1.18 chunks upgraded to Overworld `Y = -64..319`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BelowZeroRetrogen {
    pub target_status: ChunkStatus,
    /// 256-bit mask of `(lx, lz)` columns missing bedrock at `Y = 0` that need below-zero retrogen.
    pub missing_bedrock: [u64; 4],
}

impl BelowZeroRetrogen {
    pub fn new(target_status: ChunkStatus, missing_bedrock: [u64; 4]) -> Self {
        Self { target_status, missing_bedrock }
    }

    #[inline]
    pub fn has_bedrock_hole(&self, lx: usize, lz: usize) -> bool {
        let bit = (lz & 15) * 16 + (lx & 15);
        ((self.missing_bedrock[bit >> 6] >> (bit & 63)) & 1) != 0
    }

    #[inline]
    pub fn has_any_bedrock_hole(&self) -> bool {
        self.missing_bedrock.iter().any(|&w| w != 0)
    }

    /// Applies Vanilla `BelowZeroRetrogen.replaceOldBedrock` + `applyBedrockMask` and fills below-zero
    /// terrain from `generated` into `chunk` for `Y < 0` when upgrading a 1.17 chunk.
    pub fn apply_below_zero_terrain(&self, chunk: &mut Chunk, generated: &Chunk) {
        if chunk.dim != DimensionId::Overworld || generated.dim != DimensionId::Overworld {
            return;
        }
        let deepslate = rine_data::get().blocks.default_state("minecraft:deepslate");
        let bedrock = rine_data::get().blocks.default_state("minecraft:bedrock");
        // Copy sections 0..4 (`Y = -64..-1`) from newly generated Overworld chunk.
        for sy in 0..4usize.min(chunk.sections.len()).min(generated.sections.len()) {
            chunk.sections[sy] = generated.sections[sy].clone();
        }
        // Vanilla `BelowZeroRetrogen.applyBedrockMask`: columns with missing Y=0 bedrock stay void air below Y=0.
        if self.has_any_bedrock_hole() {
            for lz in 0..16usize {
                for lx in 0..16usize {
                    if self.has_bedrock_hole(lx, lz) {
                        for y in chunk.min_y()..0 {
                            chunk.set_raw(lx as i32, y, lz as i32, 0);
                        }
                    }
                }
            }
        }
        // Replace old Y=0..=4 bedrock with deepslate where retrogen applies (`BelowZeroRetrogen.replaceOldBedrock`).
        for lz in 0..16i32 {
            for lx in 0..16i32 {
                for y in 0..=4 {
                    if chunk.get(lx, y, lz) == bedrock {
                        chunk.set_raw(lx, y, lz, deepslate);
                    }
                }
            }
        }
        chunk.finish_bulk();
    }
}

/// Partial chunk container tracking Vanilla `ChunkStatus` progression from `Empty` to `Full`.
#[derive(Clone)]
pub struct ProtoChunk {
    pub chunk: Chunk,
    pub below_zero_retrogen: Option<BelowZeroRetrogen>,
}

impl ProtoChunk {
    pub fn new(pos: ChunkPos, dim: DimensionId) -> Self {
        let mut chunk = Chunk::new_for(pos, dim);
        chunk.status = ChunkStatus::Empty;
        Self { chunk, below_zero_retrogen: None }
    }

    pub fn from_loaded(chunk: Chunk, below_zero_retrogen: Option<BelowZeroRetrogen>) -> Self {
        Self { chunk, below_zero_retrogen }
    }

    pub fn from_chunk(mut chunk: Chunk) -> Self {
        let bzr = chunk
            .below_zero_retrogen
            .take()
            .map(|(target_status, missing_bedrock)| BelowZeroRetrogen::new(target_status, missing_bedrock));
        Self { chunk, below_zero_retrogen: bzr }
    }

    #[inline]
    pub fn status(&self) -> ChunkStatus {
        self.chunk.status
    }

    #[inline]
    pub fn is_full(&self) -> bool {
        self.chunk.status == ChunkStatus::Full
    }

    /// Advances this `ProtoChunk` through every remaining `ChunkPyramid` step up to `ChunkStatus::Full`,
    /// preserving any already-generated terrain/blocks if `status >= Terrain` and applying
    /// `BelowZeroRetrogen` if present.
    pub fn upgrade_to_full<F>(mut self, generate_full: F) -> Chunk
    where
        F: FnOnce(ChunkPos) -> Chunk,
    {
        if self.chunk.status == ChunkStatus::Full && self.below_zero_retrogen.is_none() {
            return self.chunk;
        }
        if let Some(ref bzr) = self.below_zero_retrogen {
            let fresh = generate_full(self.chunk.pos);
            bzr.apply_below_zero_terrain(&mut self.chunk, &fresh);
            self.chunk.status = ChunkStatus::Full;
            crate::light::light_chunk(&mut self.chunk);
            return self.chunk;
        }
        if !self.chunk.status.is_or_after(ChunkStatus::Features) {
            // Pre-`Features` proto chunk (`Empty`, `StructureStarts`, `StructureReferences`, `Biomes`, `Terrain`):
            // do not skip the `Features` decoration step; run full generation while preserving
            // already-recorded structures, block entities, ticks, and chunk metadata.
            let old_structs = self.chunk.structures.clone();
            let old_bes = std::mem::take(&mut self.chunk.block_entities);
            let old_bt = std::mem::take(&mut self.chunk.block_ticks);
            let old_ft = std::mem::take(&mut self.chunk.fluid_ticks);
            let old_last = self.chunk.last_update;
            let old_inhab = self.chunk.inhabited_time;
            let mut full = generate_full(self.chunk.pos);
            if !old_structs.starts.is_empty() && full.structures.starts.is_empty() {
                full.structures = old_structs;
            }
            if !old_bes.is_empty() && full.block_entities.is_empty() {
                full.block_entities = old_bes;
            }
            if !old_bt.is_empty() && full.block_ticks.is_empty() {
                full.block_ticks = old_bt;
            }
            if !old_ft.is_empty() && full.fluid_ticks.is_empty() {
                full.fluid_ticks = old_ft;
            }
            full.last_update = full.last_update.max(old_last);
            full.inhabited_time = full.inhabited_time.max(old_inhab);
            full.status = ChunkStatus::Full;
            crate::light::light_chunk(&mut full);
            return full;
        }
        // Already decorated (`Features`, `InitializeLight`, `Light`, `Spawn`):
        // preserve existing blocks/entities, ensure heightmaps & lighting, promote to `Full`.
        self.chunk.finish_bulk();
        if (self.chunk.status as u8) < (ChunkStatus::Light as u8) {
            crate::light::light_chunk(&mut self.chunk);
        }
        self.chunk.status = ChunkStatus::Full;
        self.chunk
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_pyramid_matches_vanilla_26_3_dependencies() {
        let full = ChunkPyramid::generation_step(ChunkStatus::Full);
        assert_eq!(full.chunk_type, ChunkType::LevelChunk);
        // Full -> Spawn(0) -> Biomes(1) -> StructureStarts(8) => radius around Full is 11 (matches ChunkLevel.java)!
        assert_eq!(full.accumulated_radius, 11);
        assert_eq!(ChunkPyramid::status_around_full(0), Some(ChunkStatus::Full));
        assert_eq!(ChunkPyramid::status_around_full(1), Some(ChunkStatus::InitializeLight));
        assert_eq!(ChunkPyramid::status_around_full(11), Some(ChunkStatus::StructureStarts));
        assert_eq!(ChunkPyramid::status_around_full(12), None);

        let features = ChunkPyramid::generation_step(ChunkStatus::Features);
        assert_eq!(features.block_state_write_radius, 1);
        assert_eq!(features.direct_deps[1], ChunkStatus::Terrain);
        assert_eq!(features.direct_deps[8], ChunkStatus::StructureStarts);
    }

    #[test]
    fn proto_chunk_upgrades_partial_and_below_zero_retrogen() {
        rine_data::init();
        let bedrock = rine_data::get().blocks.default_state("minecraft:bedrock");
        let deepslate = rine_data::get().blocks.default_state("minecraft:deepslate");
        let stone = rine_data::get().blocks.default_state("minecraft:stone");

        // 1. Pre-1.18 chunk with bedrock at Y=0 and BelowZeroRetrogen -> below-zero sections filled,
        //    Y=0 bedrock replaced, and missing_bedrock hole at (0,0) carved to void air below Y=0.
        let mut old = Chunk::new(ChunkPos::new(0, 0));
        old.set(4, 0, 4, bedrock);
        old.set(4, 64, 4, stone);
        old.status = ChunkStatus::Features;
        let bzr = BelowZeroRetrogen::new(ChunkStatus::Full, [1, 0, 0, 0]);
        assert!(bzr.has_bedrock_hole(0, 0));
        let upgraded = ProtoChunk::from_loaded(old, Some(bzr)).upgrade_to_full(|cp| {
            let mut fresh = Chunk::new(cp);
            fresh.set(0, -64, 0, bedrock);
            fresh.set(0, -1, 0, deepslate);
            fresh.set(4, -64, 4, bedrock);
            fresh.set(4, -32, 4, deepslate);
            fresh
        });
        assert_eq!(upgraded.status, ChunkStatus::Full);
        assert_eq!(upgraded.get(4, 64, 4), stone, "above-zero terrain preserved");
        assert_eq!(upgraded.get(4, 0, 4), deepslate, "old Y=0 bedrock replaced with deepslate");
        assert_eq!(upgraded.get(4, -64, 4), bedrock, "below-zero bedrock generated");
        assert_eq!(upgraded.get(4, -32, 4), deepslate, "below-zero deepslate generated");
        assert_eq!(upgraded.get(0, -64, 0), 0, "missing_bedrock column carved to void air");
        assert_eq!(upgraded.get(0, -1, 0), 0, "missing_bedrock column carved to void air");

        // 2. Terrain-status proto chunk must run `Features` via `generate_full` instead of skipping decoration.
        let mut terrain = Chunk::new(ChunkPos::new(1, 0));
        terrain.status = ChunkStatus::Terrain;
        let oak = rine_data::get().blocks.default_state("minecraft:oak_log");
        let full = ProtoChunk::from_loaded(terrain, None).upgrade_to_full(|cp| {
            let mut gen = Chunk::new(cp);
            gen.set(8, 70, 8, oak);
            gen
        });
        assert_eq!(full.status, ChunkStatus::Full);
        assert_eq!(full.get(8, 70, 8), oak, "Terrain proto chunk must receive Features decoration");
    }
}
