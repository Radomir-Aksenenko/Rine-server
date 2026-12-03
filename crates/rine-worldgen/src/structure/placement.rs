//! Vanilla 26.3 structure placement (`RandomSpreadStructurePlacement`,
//! `ConcentricRingsStructurePlacement`, `ChunkGeneratorStructureState`) and
//! exact nearest-structure locator (`ChunkGenerator.findNearestMapStructure`).

use std::sync::OnceLock;

use ahash::{AHashMap, AHashSet};
use serde_json::Value;

use crate::overworld::Overworld;
use crate::random::{Legacy, Rng};

use super::bundle;
use super::geom::Pos;

/// Vanilla `GenerationStep.Decoration` indices (0..=10).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DecorationStep {
    RawGeneration = 0,
    Lakes = 1,
    LocalModifications = 2,
    UndergroundStructures = 3,
    SurfaceStructures = 4,
    Strongholds = 5,
    UndergroundOres = 6,
    UndergroundDecoration = 7,
    FluidSprings = 8,
    VegetalDecoration = 9,
    TopLayerModification = 10,
}

impl DecorationStep {
    pub fn from_name(s: &str) -> Self {
        match s {
            "raw_generation" => Self::RawGeneration,
            "lakes" => Self::Lakes,
            "local_modifications" => Self::LocalModifications,
            "underground_structures" => Self::UndergroundStructures,
            "surface_structures" => Self::SurfaceStructures,
            "strongholds" => Self::Strongholds,
            "underground_ores" => Self::UndergroundOres,
            "underground_decoration" => Self::UndergroundDecoration,
            "fluid_springs" => Self::FluidSprings,
            "vegetal_decoration" => Self::VegetalDecoration,
            "top_layer_modification" => Self::TopLayerModification,
            _ => Self::SurfaceStructures,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpreadType {
    Linear,
    Triangular,
}

impl SpreadType {
    #[inline]
    pub fn evaluate(self, rng: &mut Legacy, limit: i32) -> i32 {
        match self {
            SpreadType::Linear => rng.next_int_bound(limit),
            SpreadType::Triangular => (rng.next_int_bound(limit) + rng.next_int_bound(limit)) / 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrequencyReduction {
    Default,
    LegacyType1,
    LegacyType2,
    LegacyType3,
}

#[derive(Clone, Debug)]
pub struct ExclusionZone {
    pub other_set: String,
    pub chunk_count: i32,
}

#[derive(Clone, Debug)]
pub enum PlacementKind {
    RandomSpread {
        spacing: i32,
        separation: i32,
        spread_type: SpreadType,
    },
    ConcentricRings {
        distance: i32,
        spread: i32,
        count: i32,
        preferred_biomes: AHashSet<String>,
    },
}

#[derive(Clone, Debug)]
pub struct PlacementConfig {
    pub locate_offset: Pos,
    pub frequency_reduction: FrequencyReduction,
    pub frequency: f32,
    pub salt: i32,
    pub exclusion_zone: Option<ExclusionZone>,
    pub kind: PlacementKind,
}

#[derive(Clone, Debug)]
pub struct SetEntry {
    pub structure_id: String,
    pub weight: i32,
}

#[derive(Clone, Debug)]
pub struct StructureSetDef {
    pub id: String,
    pub entries: Vec<SetEntry>,
    pub total_weight: i32,
    pub placement: PlacementConfig,
}

/// Exact vanilla `WorldgenRandom.setLargeFeatureSeed(seed, cx, cz)`.
#[inline]
pub fn large_feature_rng(seed: i64, cx: i32, cz: i32) -> Legacy {
    let mut r = Legacy::new(seed);
    let xs = r.next_long();
    let zs = r.next_long();
    let combined = (cx as i64).wrapping_mul(xs) ^ (cz as i64).wrapping_mul(zs) ^ seed;
    Legacy::new(combined)
}

/// Exact vanilla `WorldgenRandom.setLargeFeatureWithSalt(seed, x, z, salt)`.
#[inline]
pub fn large_feature_salt_rng(seed: i64, x: i32, z: i32, salt: i32) -> Legacy {
    let res = (x as i64)
        .wrapping_mul(341_873_128_712)
        .wrapping_add((z as i64).wrapping_mul(132_897_987_541))
        .wrapping_add(seed)
        .wrapping_add(salt as i64);
    Legacy::new(res)
}

impl PlacementConfig {
    #[inline]
    pub fn potential_chunk(&self, seed: i64, cx: i32, cz: i32) -> Option<(i32, i32)> {
        let PlacementKind::RandomSpread { spacing, separation, spread_type } = self.kind else {
            return None;
        };
        let gx = cx.div_euclid(spacing);
        let gz = cz.div_euclid(spacing);
        let mut rng = large_feature_salt_rng(seed, gx, gz, self.salt);
        let limit = spacing - separation;
        let sx = spread_type.evaluate(&mut rng, limit);
        let sz = spread_type.evaluate(&mut rng, limit);
        Some((gx * spacing + sx, gz * spacing + sz))
    }

    /// Exact vanilla `AbstractSpreadingStructurePlacement.applyAdditionalChunkRestrictions`.
    #[inline]
    pub fn passes_frequency(&self, seed: i64, cx: i32, cz: i32) -> bool {
        if self.frequency >= 1.0 {
            return true;
        }
        match self.frequency_reduction {
            FrequencyReduction::Default => {
                // Note exact vanilla arg order: (seed, salt, cx, cz)
                let mut rng = large_feature_salt_rng(seed, self.salt, cx, cz);
                rng.next_float() < self.frequency
            }
            FrequencyReduction::LegacyType1 => {
                let rx = (cx >> 4) as i64;
                let rz = (cz >> 4) as i64;
                let mut rng = Legacy::new(rx ^ (rz << 4) ^ seed);
                rng.next_int();
                rng.next_int_bound((1.0f32 / self.frequency) as i32) == 0
            }
            FrequencyReduction::LegacyType2 => {
                let mut rng = large_feature_salt_rng(seed, cx, cz, 10_387_320);
                rng.next_float() < self.frequency
            }
            FrequencyReduction::LegacyType3 => {
                let mut rng = large_feature_rng(seed, cx, cz);
                rng.next_double() < self.frequency as f64
            }
        }
    }

    #[inline]
    pub fn locate_pos(&self, cx: i32, cz: i32) -> Pos {
        (cx * 16 + self.locate_offset.0, self.locate_offset.1, cz * 16 + self.locate_offset.2)
    }
}

/// Global compiled catalog of all 21 vanilla structure sets.
pub fn all_structure_sets() -> &'static [StructureSetDef] {
    static SETS: OnceLock<Vec<StructureSetDef>> = OnceLock::new();
    SETS.get_or_init(|| {
        let m = bundle::meta();
        let mut keys: Vec<&String> = m.structure_sets.keys().collect();
        keys.sort();
        keys.into_iter().map(|k| parse_structure_set(k, &m.structure_sets[k])).collect()
    })
}

fn parse_structure_set(id: &str, v: &Value) -> StructureSetDef {
    let m = bundle::meta();
    let mut entries = Vec::new();
    let mut total_weight = 0i32;
    if let Some(arr) = v["structures"].as_array() {
        for e in arr {
            let sid = e["structure"].as_str().unwrap_or("").to_string();
            let w = e["weight"].as_i64().unwrap_or(1) as i32;
            total_weight += w;
            entries.push(SetEntry { structure_id: sid, weight: w });
        }
    }
    let pl = &v["placement"];
    let locate_offset = pl["locate_offset"]
        .as_array()
        .filter(|a| a.len() >= 3)
        .map_or((0, 0, 0), |a| {
            (
                a[0].as_i64().unwrap_or(0) as i32,
                a[1].as_i64().unwrap_or(0) as i32,
                a[2].as_i64().unwrap_or(0) as i32,
            )
        });
    let frequency_reduction = match pl["frequency_reduction_method"].as_str() {
        Some("legacy_type_1") => FrequencyReduction::LegacyType1,
        Some("legacy_type_2") => FrequencyReduction::LegacyType2,
        Some("legacy_type_3") => FrequencyReduction::LegacyType3,
        _ => FrequencyReduction::Default,
    };
    let frequency = pl["frequency"].as_f64().unwrap_or(1.0) as f32;
    let salt = pl["salt"].as_i64().unwrap_or(0) as i32;
    let exclusion_zone = pl.get("exclusion_zone").map(|ez| ExclusionZone {
        other_set: ez["other_set"].as_str().unwrap_or("").to_string(),
        chunk_count: ez["chunk_count"].as_i64().unwrap_or(1) as i32,
    });
    let kind = match pl["type"].as_str() {
        Some("minecraft:concentric_rings") => {
            let preferred_biomes: AHashSet<String> = m.resolve_biomes(&pl["preferred_biomes"]).into_iter().collect();
            PlacementKind::ConcentricRings {
                distance: pl["distance"].as_i64().unwrap_or(32) as i32,
                spread: pl["spread"].as_i64().unwrap_or(3) as i32,
                count: pl["count"].as_i64().unwrap_or(128) as i32,
                preferred_biomes,
            }
        }
        _ => {
            let spread_type = match pl["spread_type"].as_str() {
                Some("triangular") => SpreadType::Triangular,
                _ => SpreadType::Linear,
            };
            PlacementKind::RandomSpread {
                spacing: pl["spacing"].as_i64().unwrap_or(32) as i32,
                separation: pl["separation"].as_i64().unwrap_or(8) as i32,
                spread_type,
            }
        }
    };
    StructureSetDef {
        id: id.to_string(),
        entries,
        total_weight,
        placement: PlacementConfig { locate_offset, frequency_reduction, frequency, salt, exclusion_zone, kind },
    }
}

/// Per-world placement state (caches concentric rings like Strongholds once per seed).
pub struct PlacementState {
    seed: i64,
    set_index: AHashMap<String, usize>,
    /// Indices of structure sets active in the Overworld.
    overworld_sets: Vec<usize>,
    /// Precomputed concentric ring chunks (`set_idx -> Vec<(cx, cz)>` + fast lookup set).
    ring_positions: AHashMap<usize, (Vec<(i32, i32)>, AHashSet<(i32, i32)>)>,
    /// Fast map `structure_id -> allowed overworld biome names`.
    structure_biomes: AHashMap<String, AHashSet<String>>,
}

impl PlacementState {
    pub fn for_overworld(overworld: &Overworld) -> Self {
        Self::for_overworld_with_sets(overworld, None)
    }

    /// Build placement state for `overworld`, optionally restricted to `set_filter` structure set IDs
    /// (used by `FlatLevelSource.createState` when `structure_overrides` is present).
    pub fn for_overworld_with_sets(overworld: &Overworld, set_filter: Option<&[String]>) -> Self {
        let sets = all_structure_sets();
        let m = bundle::meta();
        let ow_biomes: AHashSet<&str> = overworld.biome_names().iter().map(String::as_str).collect();
        let filter_set: Option<AHashSet<String>> = set_filter.map(|ids| {
            ids.iter().map(|s| crate::datapack::normalize_id(s)).collect()
        });
        let mut set_index = AHashMap::with_capacity(sets.len());
        let mut overworld_sets = Vec::new();
        let mut structure_biomes = AHashMap::new();

        for (sid, sval) in &m.structures {
            let bs: AHashSet<String> = m.resolve_biomes(&sval["biomes"]).into_iter().collect();
            structure_biomes.insert(sid.clone(), bs);
        }

        for (idx, set) in sets.iter().enumerate() {
            set_index.insert(set.id.clone(), idx);
            if let Some(ref f) = filter_set {
                if !f.contains(&set.id) {
                    continue;
                }
            }
            let active = set.entries.iter().any(|e| {
                structure_biomes
                    .get(&e.structure_id)
                    .is_some_and(|bs| bs.iter().any(|b| ow_biomes.contains(b.as_str())))
            });
            if active {
                overworld_sets.push(idx);
            }
        }

        let mut ring_positions = AHashMap::new();
        for &idx in &overworld_sets {
            if let PlacementKind::ConcentricRings { distance, spread, count, ref preferred_biomes } =
                sets[idx].placement.kind
            {
                let pos_list = generate_ring_positions(overworld, distance, spread, count, preferred_biomes);
                let pos_set: AHashSet<(i32, i32)> = pos_list.iter().copied().collect();
                ring_positions.insert(idx, (pos_list, pos_set));
            }
        }

        Self { seed: overworld.seed(), set_index, overworld_sets, ring_positions, structure_biomes }
    }

    /// Build placement state for a non-Overworld dimension (Nether or The End) given its biome IDs.
    pub fn for_biomes(seed: i64, dim_biomes: &[&str]) -> Self {
        let sets = all_structure_sets();
        let m = bundle::meta();
        let allowed: AHashSet<&str> = dim_biomes.iter().copied().collect();
        let mut set_index = AHashMap::with_capacity(sets.len());
        let mut active_sets = Vec::new();
        let mut structure_biomes = AHashMap::new();

        for (sid, sval) in &m.structures {
            let bs: AHashSet<String> = m.resolve_biomes(&sval["biomes"]).into_iter().collect();
            structure_biomes.insert(sid.clone(), bs);
        }

        for (idx, set) in sets.iter().enumerate() {
            set_index.insert(set.id.clone(), idx);
            let active = set.entries.iter().any(|e| {
                structure_biomes
                    .get(&e.structure_id)
                    .is_some_and(|bs| bs.iter().any(|b| allowed.contains(b.as_str())))
            });
            if active {
                active_sets.push(idx);
            }
        }

        Self {
            seed,
            set_index,
            overworld_sets: active_sets,
            ring_positions: AHashMap::new(),
            structure_biomes,
        }
    }

    #[inline]
    pub fn seed(&self) -> i64 {
        self.seed
    }

    pub fn active_sets(&self) -> &[usize] {
        &self.overworld_sets
    }

    pub fn structure_allows_biome(&self, structure_id: &str, biome: &str) -> bool {
        self.structure_biomes.get(structure_id).is_some_and(|s| s.contains(biome))
    }

    pub fn ring_positions(&self, set_idx: usize) -> Option<&[(i32, i32)]> {
        self.ring_positions.get(&set_idx).map(|(v, _)| v.as_slice())
    }

    /// Exact vanilla `StructurePlacement.isStructureChunk`.
    pub fn is_structure_chunk(&self, set_idx: usize, cx: i32, cz: i32) -> bool {
        let set = &all_structure_sets()[set_idx];
        let pl = &set.placement;
        let is_cell = match pl.kind {
            PlacementKind::RandomSpread { .. } => pl.potential_chunk(self.seed, cx, cz) == Some((cx, cz)),
            PlacementKind::ConcentricRings { .. } => {
                self.ring_positions.get(&set_idx).is_some_and(|(_, s)| s.contains(&(cx, cz)))
            }
        };
        if !is_cell || !pl.passes_frequency(self.seed, cx, cz) {
            return false;
        }
        if let Some(ez) = &pl.exclusion_zone {
            if let Some(&other_idx) = self.set_index.get(&ez.other_set) {
                if self.has_structure_chunk_in_range(other_idx, cx, cz, ez.chunk_count) {
                    return false;
                }
            }
        }
        true
    }

    fn has_structure_chunk_in_range(&self, set_idx: usize, cx: i32, cz: i32, range: i32) -> bool {
        let set = &all_structure_sets()[set_idx];
        // Fast path for RandomSpread: check only grid cells overlapping [cx-range..=cx+range]
        if let PlacementKind::RandomSpread { spacing, .. } = set.placement.kind {
            let min_gx = (cx - range).div_euclid(spacing);
            let max_gx = (cx + range).div_euclid(spacing);
            let min_gz = (cz - range).div_euclid(spacing);
            let max_gz = (cz + range).div_euclid(spacing);
            for gx in min_gx..=max_gx {
                for gz in min_gz..=max_gz {
                    if let Some((px, pz)) = set.placement.potential_chunk(self.seed, gx * spacing, gz * spacing) {
                        if (px - cx).abs() <= range && (pz - cz).abs() <= range && self.is_structure_chunk(set_idx, px, pz)
                        {
                            return true;
                        }
                    }
                }
            }
            return false;
        }
        for tx in (cx - range)..=(cx + range) {
            for tz in (cz - range)..=(cz + range) {
                if self.is_structure_chunk(set_idx, tx, tz) {
                    return true;
                }
            }
        }
        false
    }

    /// Fast O(sets) lookup of all `(set_idx, start_cx, start_cz)` whose start chunk lies within
    /// `radius` chunks (vanilla `STRUCTURE_REFERENCES` range = 8) of `(cx, cz)`.
    pub fn candidate_starts_near(&self, cx: i32, cz: i32, radius: i32, out: &mut Vec<(usize, i32, i32)>) {
        out.clear();
        let sets = all_structure_sets();
        for &set_idx in &self.overworld_sets {
            let pl = &sets[set_idx].placement;
            match pl.kind {
                PlacementKind::RandomSpread { spacing, .. } => {
                    let min_gx = (cx - radius).div_euclid(spacing);
                    let max_gx = (cx + radius).div_euclid(spacing);
                    let min_gz = (cz - radius).div_euclid(spacing);
                    let max_gz = (cz + radius).div_euclid(spacing);
                    for gx in min_gx..=max_gx {
                        for gz in min_gz..=max_gz {
                            if let Some((px, pz)) = pl.potential_chunk(self.seed, gx * spacing, gz * spacing) {
                                if (px - cx).abs() <= radius
                                    && (pz - cz).abs() <= radius
                                    && self.is_structure_chunk(set_idx, px, pz)
                                {
                                    out.push((set_idx, px, pz));
                                }
                            }
                        }
                    }
                }
                PlacementKind::ConcentricRings { .. } => {
                    if let Some((list, _)) = self.ring_positions.get(&set_idx) {
                        for &(px, pz) in list {
                            if (px - cx).abs() <= radius && (pz - cz).abs() <= radius {
                                out.push((set_idx, px, pz));
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn set_index_of(&self, set_id: &str) -> Option<usize> {
        self.set_index.get(set_id).copied()
    }
}

/// Exact vanilla `ChunkGeneratorStructureState.generateRingPositions` (for 128 Strongholds in 8 rings).
fn generate_ring_positions(
    overworld: &Overworld,
    distance: i32,
    mut spread: i32,
    count: i32,
    preferred_biomes: &AHashSet<String>,
) -> Vec<(i32, i32)> {
    if count == 0 {
        return Vec::new();
    }
    let mut allowed = vec![false; overworld.biome_names().len()];
    for (i, name) in overworld.biome_names().iter().enumerate() {
        if preferred_biomes.contains(name) {
            allowed[i] = true;
        }
    }
    let mut rng = Legacy::new(overworld.seed());
    let mut angle = rng.next_double() * std::f64::consts::PI * 2.0;
    let mut pos_in_circle = 0i32;
    let mut circle = 0i32;

    // Fork per-stronghold RNGs in exact vanilla loop order BEFORE evaluating biome search
    let mut specs = Vec::with_capacity(count as usize);
    for i in 0..count {
        let dist = (4 * distance + distance * circle * 6) as f64
            + (rng.next_double() - 0.5) * (distance as f64 * 2.5);
        // Java `Math.round(double)` rounds halves toward +inf: `floor(x + 0.5)`.
        let init_x = (angle.cos() * dist + 0.5).floor() as i32;
        let init_z = (angle.sin() * dist + 0.5).floor() as i32;
        let forked_seed = rng.next_long();
        specs.push((init_x, init_z, forked_seed));
        angle += (std::f64::consts::PI * 2.0) / spread as f64;
        pos_in_circle += 1;
        if pos_in_circle == spread {
            circle += 1;
            pos_in_circle = 0;
            spread += 2 * spread / (circle + 1);
            spread = spread.min(count - i);
            angle += rng.next_double() * std::f64::consts::PI * 2.0;
        }
    }

    // Evaluate biome searches in parallel with deterministic output order (each spec has its own forked RNG).
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(specs.len().max(1));
    let mut results = vec![(0i32, 0i32); specs.len()];
    let chunk_size = specs.len().div_ceil(threads);
    std::thread::scope(|scope| {
        for (spec_chunk, out_chunk) in specs.chunks(chunk_size).zip(results.chunks_mut(chunk_size)) {
            let allowed = &allowed;
            scope.spawn(move || {
                for (&(ix, iz, fseed), slot) in spec_chunk.iter().zip(out_chunk.iter_mut()) {
                    let mut brng = Legacy::new(fseed);
                    let bx = ix * 16 + 8;
                    let bz = iz * 16 + 8;
                    *slot = if let Some((fx, fz)) = find_biome_horizontal(overworld, bx, 0, bz, 112, allowed, &mut brng) {
                        (fx.div_euclid(16), fz.div_euclid(16))
                    } else {
                        (ix, iz)
                    };
                }
            });
        }
    });
    results
}

/// Exact vanilla `BiomeSource.findBiomeHorizontal(..., skipSteps=1, findClosest=false)`
/// using batched 2D climate volume sampling (identical output, ~20x faster).
fn find_biome_horizontal(
    overworld: &Overworld,
    origin_x: i32,
    origin_y: i32,
    origin_z: i32,
    search_radius: i32,
    allowed: &[bool],
    rng: &mut Legacy,
) -> Option<(i32, i32)> {
    let ncx = origin_x >> 2;
    let ncz = origin_z >> 2;
    let nr = search_radius >> 2;
    let ny = origin_y >> 2;
    let side = nr * 2 + 1;
    let grid = overworld.noise_biomes_2d_grid(ncx - nr, ny, ncz - nr, side, side);
    let mut found = 0i32;
    let mut result: Option<(i32, i32)> = None;
    for iz in 0..side {
        let row = (iz * side) as usize;
        for ix in 0..side {
            let bid = grid[row + ix as usize] as usize;
            if allowed.get(bid).copied().unwrap_or(false) {
                if result.is_none() || rng.next_int_bound(found + 1) == 0 {
                    result = Some(((ncx - nr + ix) << 2, (ncz - nr + iz) << 2));
                }
                found += 1;
            }
        }
    }
    result
}
