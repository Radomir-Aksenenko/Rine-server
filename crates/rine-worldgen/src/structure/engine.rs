//! Master structure dispatcher (`StructureEngine`): generates, caches, locates, and supplies
//! Beardifier & spawn overrides for all 52 vanilla 26.3 structures across all 21 structure sets.

use std::sync::{Arc, OnceLock};

use ahash::{AHashMap, AHashSet};
use parking_lot::RwLock;
use serde_json::Value;

use crate::feature::heightmap::Kind as HmKind;
use crate::overworld::Overworld;
use crate::random::{Legacy, Rng};

use super::beardifier::{Beardifier, TerrainAdjustment};
use super::bundle;
use super::gen::{
    StructurePiece, StructureStart, coastal, end_city, fortress, mansion, mineshaft, monument, simple, stronghold,
};
use super::geom::{Pos, Rotation};
use super::jigsaw::{
    DimensionPadding, HeightProvider, MaxDistance, PoolAliasBinding, PoolAliasLookup, add_pieces,
};
use super::placement::{
    DecorationStep, PlacementKind, PlacementState, all_structure_sets, large_feature_rng,
};
use super::template::LiquidSettings;

const CACHE_SHARDS: usize = 16;
const MAX_SHARD_ENTRIES: usize = 512;

#[derive(Clone, Debug)]
pub struct SpawnEntry {
    pub entity_type: String,
    pub weight: i32,
    pub min_count: i32,
    pub max_count: i32,
}

#[derive(Clone, Debug)]
pub struct SpawnOverride {
    pub category: String,
    pub piece_only: bool,
    pub spawns: Vec<SpawnEntry>,
}

#[derive(Clone, Debug)]
enum HeightRange {
    Constant(i32),
    Uniform { min: i32, max: i32 },
}

impl HeightRange {
    fn parse(v: &Value, min_y: i32, max_y: i32) -> Self {
        let parse_anchor = |a: &Value| -> i32 {
            if let Some(n) = a.get("absolute").and_then(Value::as_i64) {
                n as i32
            } else if let Some(n) = a.get("above_bottom").and_then(Value::as_i64) {
                min_y + n as i32
            } else if let Some(n) = a.get("below_top").and_then(Value::as_i64) {
                max_y - n as i32
            } else {
                0
            }
        };
        if v.get("type").and_then(Value::as_str) == Some("minecraft:uniform") {
            let lo = parse_anchor(&v["min_inclusive"]);
            let hi = parse_anchor(&v["max_inclusive"]);
            Self::Uniform { min: lo, max: hi }
        } else {
            Self::Constant(parse_anchor(v))
        }
    }

    fn sample(&self, rng: &mut impl Rng) -> i32 {
        match *self {
            Self::Constant(y) => y,
            Self::Uniform { min, max } => {
                if max <= min { min } else { min + rng.next_int_bound(max - min + 1) }
            }
        }
    }
}

#[derive(Clone, Debug)]
struct JigsawSpec {
    start_pool: String,
    start_jigsaw: Option<String>,
    size: i32,
    start_height: HeightRange,
    use_expansion_hack: bool,
    project_hm: Option<HmKind>,
    max_distance: MaxDistance,
    pool_aliases: Vec<PoolAliasBinding>,
    dimension_padding: DimensionPadding,
    liquid_settings: LiquidSettings,
}

#[derive(Clone, Debug)]
enum StructureSpec {
    Jigsaw(Box<JigsawSpec>),
    BuriedTreasure,
    DesertPyramid,
    Igloo,
    JungleTemple,
    SwampHut,
    Shipwreck { is_beached: bool },
    OceanRuin { warm: bool, large_prob: f32, cluster_prob: f32 },
    RuinedPortal(Value),
    NetherFossil { height: HeightRange },
    EndCity,
    Mineshaft { kind: mineshaft::MineshaftKind },
    Stronghold,
    WoodlandMansion,
    OceanMonument,
    NetherFortress,
}

#[derive(Clone, Debug)]
struct CompiledStructure {
    id: String,
    step: DecorationStep,
    terrain_adaptation: TerrainAdjustment,
    biomes: AHashSet<String>,
    spawn_overrides: Vec<SpawnOverride>,
    spec: StructureSpec,
}

struct StructureCatalog {
    structures: AHashMap<String, CompiledStructure>,
    by_step: [Vec<String>; 11],
    set_has_beardifier: Vec<bool>,
    required_monument_biomes: AHashSet<String>,
}

fn parse_hm(s: Option<&str>) -> Option<HmKind> {
    match s? {
        "WORLD_SURFACE_WG" => Some(HmKind::WorldSurfaceWg),
        "WORLD_SURFACE" => Some(HmKind::WorldSurface),
        "OCEAN_FLOOR_WG" => Some(HmKind::OceanFloorWg),
        "OCEAN_FLOOR" => Some(HmKind::OceanFloor),
        "MOTION_BLOCKING" => Some(HmKind::MotionBlocking),
        "MOTION_BLOCKING_NO_LEAVES" => Some(HmKind::MotionBlockingNoLeaves),
        _ => None,
    }
}

fn catalog() -> &'static StructureCatalog {
    static CAT: OnceLock<StructureCatalog> = OnceLock::new();
    CAT.get_or_init(|| {
        let m = bundle::meta();
        let mut structures = AHashMap::with_capacity(m.structures.len());
        let mut by_step: [Vec<String>; 11] = std::array::from_fn(|_| Vec::new());

        let mut keys: Vec<&String> = m.structures.keys().collect();
        keys.sort();
        for sid in keys {
            let v = &m.structures[sid];
            let step = DecorationStep::from_name(v["step"].as_str().unwrap_or("surface_structures"));
            let terrain_adaptation = TerrainAdjustment::from_name(v["terrain_adaptation"].as_str().unwrap_or("none"));
            let biomes: AHashSet<String> = m.resolve_biomes(&v["biomes"]).into_iter().collect();

            let mut spawn_overrides = Vec::new();
            if let Some(obj) = v.get("spawn_overrides").and_then(Value::as_object) {
                for (cat, ov) in obj {
                    let piece_only = ov["bounding_box"].as_str() == Some("piece");
                    let mut spawns = Vec::new();
                    if let Some(arr) = ov["spawns"].as_array() {
                        for s in arr {
                            spawns.push(SpawnEntry {
                                entity_type: s["type"].as_str().unwrap_or("").to_string(),
                                weight: s["weight"].as_i64().unwrap_or(1) as i32,
                                min_count: s["minCount"].as_i64().unwrap_or(1) as i32,
                                max_count: s["maxCount"].as_i64().unwrap_or(1) as i32,
                            });
                        }
                    }
                    spawn_overrides.push(SpawnOverride { category: cat.clone(), piece_only, spawns });
                }
            }

            let ty = v["type"].as_str().unwrap_or("");
            let spec = match ty {
                "minecraft:jigsaw" => {
                    let max_d = match &v["max_distance_from_center"] {
                        Value::Number(n) => {
                            let d = n.as_i64().unwrap_or(80) as i32;
                            MaxDistance { horizontal: d, vertical: d }
                        }
                        Value::Object(o) => MaxDistance {
                            horizontal: o.get("horizontal").and_then(Value::as_i64).unwrap_or(80) as i32,
                            vertical: o.get("vertical").and_then(Value::as_i64).unwrap_or(80) as i32,
                        },
                        _ => MaxDistance { horizontal: 80, vertical: 80 },
                    };
                    let dim_pad = match &v["dimension_padding"] {
                        Value::Number(n) => {
                            let p = n.as_i64().unwrap_or(0) as i32;
                            DimensionPadding { bottom: p, top: p }
                        }
                        Value::Object(o) => DimensionPadding {
                            bottom: o.get("bottom").and_then(Value::as_i64).unwrap_or(0) as i32,
                            top: o.get("top").and_then(Value::as_i64).unwrap_or(0) as i32,
                        },
                        _ => DimensionPadding::default(),
                    };
                    let liquid_settings = match v["liquid_settings"].as_str() {
                        Some("ignore_waterlogging") => LiquidSettings::IgnoreWaterlogging,
                        _ => LiquidSettings::ApplyWaterlogging,
                    };
                    let pool_aliases: Vec<PoolAliasBinding> = v
                        .get("pool_aliases")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(PoolAliasBinding::parse).collect())
                        .unwrap_or_default();
                    StructureSpec::Jigsaw(Box::new(JigsawSpec {
                        start_pool: v["start_pool"].as_str().unwrap_or("").to_string(),
                        start_jigsaw: v["start_jigsaw_name"].as_str().map(String::from),
                        size: v["size"].as_i64().unwrap_or(1) as i32,
                        start_height: HeightRange::parse(&v["start_height"], -64, 319),
                        use_expansion_hack: v["use_expansion_hack"].as_bool().unwrap_or(false),
                        project_hm: parse_hm(v["project_start_to_heightmap"].as_str()),
                        max_distance: max_d,
                        pool_aliases,
                        dimension_padding: dim_pad,
                        liquid_settings,
                    }))
                }
                "minecraft:buried_treasure" => StructureSpec::BuriedTreasure,
                "minecraft:desert_pyramid" => StructureSpec::DesertPyramid,
                "minecraft:igloo" => StructureSpec::Igloo,
                "minecraft:jungle_temple" => StructureSpec::JungleTemple,
                "minecraft:swamp_hut" => StructureSpec::SwampHut,
                "minecraft:shipwreck" => StructureSpec::Shipwreck {
                    is_beached: v["is_beached"].as_bool().unwrap_or(false),
                },
                "minecraft:ocean_ruin" => StructureSpec::OceanRuin {
                    warm: v["biome_temp"].as_str() == Some("warm"),
                    large_prob: v["large_probability"].as_f64().unwrap_or(0.3) as f32,
                    cluster_prob: v["cluster_probability"].as_f64().unwrap_or(0.9) as f32,
                },
                "minecraft:ruined_portal" => StructureSpec::RuinedPortal(v.clone()),
                "minecraft:nether_fossil" => StructureSpec::NetherFossil {
                    // Nether gen_depth=128, min_y=0 -> inclusive max_y = 127 (VerticalAnchor.BelowTop = genDepth - 1 + minGenY - offset).
                    height: HeightRange::parse(&v["height"], 0, 127),
                },
                "minecraft:end_city" => StructureSpec::EndCity,
                "minecraft:mineshaft" => StructureSpec::Mineshaft {
                    kind: if v["mineshaft_type"].as_str() == Some("mesa") {
                        mineshaft::MineshaftKind::Mesa
                    } else {
                        mineshaft::MineshaftKind::Normal
                    },
                },
                "minecraft:stronghold" => StructureSpec::Stronghold,
                "minecraft:woodland_mansion" => StructureSpec::WoodlandMansion,
                "minecraft:ocean_monument" => StructureSpec::OceanMonument,
                "minecraft:fortress" => StructureSpec::NetherFortress,
                _ => continue,
            };

            by_step[step as usize].push(sid.clone());
            structures.insert(
                sid.clone(),
                CompiledStructure { id: sid.clone(), step, terrain_adaptation, biomes, spawn_overrides, spec },
            );
        }

        let sets = all_structure_sets();
        let set_has_beardifier: Vec<bool> = sets
            .iter()
            .map(|s| {
                s.entries.iter().any(|e| {
                    structures
                        .get(&e.structure_id)
                        .is_some_and(|st| st.terrain_adaptation != TerrainAdjustment::None)
                })
            })
            .collect();

        let required_monument_biomes: AHashSet<String> = m
            .biome_tags
            .get("minecraft:required_ocean_monument_surrounding")
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .collect();

        StructureCatalog { structures, by_step, set_has_beardifier, required_monument_biomes }
    })
}

/// Ordered structure IDs registered in a given `DecorationStep` (for `addVanillaDecorations`).
pub fn structures_in_step(step: usize) -> &'static [String] {
    catalog().by_step.get(step).map_or(&[], Vec::as_slice)
}

/// Thread-safe, bounded-cache structure engine for one Overworld seed.
pub struct StructureEngine {
    placement: PlacementState,
    shards: [RwLock<AHashMap<(usize, i32, i32), Option<Arc<StructureStart>>>>; CACHE_SHARDS],
}

impl StructureEngine {
    pub fn for_overworld(overworld: &Overworld) -> Self {
        Self::for_overworld_with_sets(overworld, None)
    }

    pub fn for_overworld_with_sets(overworld: &Overworld, set_filter: Option<&[String]>) -> Self {
        let _ = catalog();
        Self {
            placement: PlacementState::for_overworld_with_sets(overworld, set_filter),
            shards: std::array::from_fn(|_| RwLock::new(AHashMap::new())),
        }
    }

    /// Structure engine for Nether or End dimensions given their vanilla biome names.
    pub fn for_biomes(seed: i64, dim_biomes: &[&str]) -> Self {
        let _ = catalog();
        Self {
            placement: PlacementState::for_biomes(seed, dim_biomes),
            shards: std::array::from_fn(|_| RwLock::new(AHashMap::new())),
        }
    }

    pub fn placement(&self) -> &PlacementState {
        &self.placement
    }

    #[inline]
    fn shard_idx(set_idx: usize, cx: i32, cz: i32) -> usize {
        let h = (set_idx as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (cx as u32 as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
            ^ (cz as u32 as u64).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((h >> 32) as usize) & (CACHE_SHARDS - 1)
    }

    /// Generate or fetch cached `StructureStart` for `(set_idx, cx, cz)`.
    pub fn start_at(&self, ow: &Overworld, set_idx: usize, cx: i32, cz: i32) -> Option<Arc<StructureStart>> {
        let key = (set_idx, cx, cz);
        let sh = &self.shards[Self::shard_idx(set_idx, cx, cz)];
        if let Some(hit) = sh.read().get(&key) {
            return hit.clone();
        }
        let generated = self.try_generate_set(ow, set_idx, cx, cz).map(Arc::new);
        let mut w = sh.write();
        if w.len() >= MAX_SHARD_ENTRIES {
            w.clear();
        }
        w.insert(key, generated.clone());
        generated
    }

    /// Exact vanilla `ChunkGenerator.createStructures` weighted selection for a structure set.
    fn try_generate_set(&self, ow: &Overworld, set_idx: usize, cx: i32, cz: i32) -> Option<StructureStart> {
        let set = &all_structure_sets()[set_idx];
        if set.entries.is_empty() {
            return None;
        }
        if set.entries.len() == 1 {
            return self.try_generate_structure(ow, &set.entries[0].structure_id, cx, cz, true);
        }
        let mut options = set.entries.clone();
        let mut total = set.total_weight;
        let mut rng = large_feature_rng(ow.seed(), cx, cz);
        while !options.is_empty() && total > 0 {
            let mut choice = rng.next_int_bound(total);
            let mut idx = 0usize;
            for (i, opt) in options.iter().enumerate() {
                choice -= opt.weight;
                if choice < 0 {
                    idx = i;
                    break;
                }
            }
            let selected = options.remove(idx);
            total -= selected.weight;
            if let Some(start) = self.try_generate_structure(ow, &selected.structure_id, cx, cz, true) {
                return Some(start);
            }
        }
        None
    }

    /// Generate a specific structure by ID at `(cx, cz)`.
    /// When `check_biome` is true, validates vanilla biome rules; when false (e.g. `/place structure`), skips biome check.
    pub fn try_generate_structure(
        &self,
        ow: &Overworld,
        structure_id: &str,
        cx: i32,
        cz: i32,
        check_biome: bool,
    ) -> Option<StructureStart> {
        let mut rng = large_feature_rng(ow.seed(), cx, cz);
        generate_structure_with_heights(ow, Some(ow), structure_id, ow.seed(), cx, cz, check_biome, &mut rng)
    }

    /// Build the `Beardifier` for chunk `(cx, cz)` from all overlapping beardified structure starts.
    pub fn beardifier_for_chunk(&self, ow: &Overworld, cx: i32, cz: i32) -> Beardifier {
        let cat = catalog();
        let mut candidates = Vec::with_capacity(16);
        self.placement.candidate_starts_near(cx, cz, 8, &mut candidates);
        let mut rigids = Vec::new();
        let mut junctions = Vec::new();
        for (set_idx, sx, sz) in candidates {
            if !cat.set_has_beardifier[set_idx] {
                continue;
            }
            if let Some(start) = self.start_at(ow, set_idx, sx, sz) {
                start.contribute_beardifier(cx, cz, &mut rigids, &mut junctions);
            }
        }
        if rigids.is_empty() && junctions.is_empty() {
            Beardifier::empty()
        } else {
            Beardifier::from_parts(rigids, junctions)
        }
    }

    /// Builds a `Beardifier` for Nether, End, or custom dimensions using generic height/biome providers.
    pub fn beardifier_for_chunk_with<F>(
        &self,
        heights: &dyn HeightProvider,
        biome_at: &F,
        cx: i32,
        cz: i32,
    ) -> Beardifier
    where
        F: Fn(Pos) -> &'static str,
    {
        let cat = catalog();
        let mut candidates = Vec::with_capacity(16);
        self.placement.candidate_starts_near(cx, cz, 8, &mut candidates);
        let mut rigids = Vec::new();
        let mut junctions = Vec::new();
        for (set_idx, sx, sz) in candidates {
            if !cat.set_has_beardifier[set_idx] {
                continue;
            }
            if let Some(start) = self.start_at_with(heights, biome_at, set_idx, sx, sz) {
                start.contribute_beardifier(cx, cz, &mut rigids, &mut junctions);
            }
        }
        if rigids.is_empty() && junctions.is_empty() {
            Beardifier::empty()
        } else {
            Beardifier::from_parts(rigids, junctions)
        }
    }

    /// Return all generated `StructureStart`s whose bounding box overlaps chunk `(cx, cz)`.
    pub fn starts_overlapping_chunk(&self, ow: &Overworld, cx: i32, cz: i32) -> Vec<Arc<StructureStart>> {
        let mut candidates = Vec::with_capacity(16);
        self.placement.candidate_starts_near(cx, cz, 8, &mut candidates);
        let min_x = cx * 16;
        let max_x = min_x + 15;
        let min_z = cz * 16;
        let max_z = min_z + 15;
        let mut out = Vec::new();
        for (set_idx, sx, sz) in candidates {
            if let Some(start) = self.start_at(ow, set_idx, sx, sz) {
                if start.bb.intersects_xz(min_x, min_z, max_x, max_z) {
                    out.push(start);
                }
            }
        }
        out
    }

    /// Exact vanilla `ChunkGenerator.findNearestMapStructure` for `/locate structure`.
    pub fn locate_structure(
        &self,
        ow: &Overworld,
        wanted: &[String],
        origin: Pos,
        max_search_radius: i32,
    ) -> Option<(String, Pos)> {
        if wanted.is_empty() {
            return None;
        }
        let wanted_set: AHashSet<&str> = wanted.iter().map(String::as_str).collect();
        let sets = all_structure_sets();

        let mut ring_sets = Vec::new();
        let mut spread_sets = Vec::new();
        for &set_idx in self.placement.active_sets() {
            let set = &sets[set_idx];
            if !set.entries.iter().any(|e| wanted_set.contains(e.structure_id.as_str())) {
                continue;
            }
            match set.placement.kind {
                PlacementKind::ConcentricRings { .. } => ring_sets.push(set_idx),
                PlacementKind::RandomSpread { .. } => spread_sets.push(set_idx),
            }
        }

        let mut nearest: Option<(String, Pos)> = None;
        let mut best_dist_sq = f64::MAX;

        // 1. Concentric rings (e.g. Strongholds): check all precomputed ring chunks closest-first.
        for set_idx in ring_sets {
            let pl = &sets[set_idx].placement;
            let Some(positions) = self.placement.ring_positions(set_idx) else { continue };
            for &(cx, cz) in positions {
                let p = pl.locate_pos(cx, cz);
                let dx = (p.0 - origin.0) as f64;
                let dz = (p.2 - origin.2) as f64;
                let dsq = dx * dx + dz * dz;
                if dsq < best_dist_sq {
                    if let Some(start) = self.start_at(ow, set_idx, cx, cz) {
                        if wanted_set.contains(start.structure_id.as_str()) {
                            best_dist_sq = dsq;
                            nearest = Some((start.structure_id.clone(), pl.locate_pos(cx, cz)));
                        }
                    }
                }
            }
        }

        // 2. Random spread: spiral cell rings from radius 0..=max_search_radius.
        if !spread_sets.is_empty() {
            let origin_cx = origin.0 >> 4;
            let origin_cz = origin.2 >> 4;
            for radius in 0..=max_search_radius {
                let mut found_in_ring = false;
                for &set_idx in &spread_sets {
                    let pl = &sets[set_idx].placement;
                    let PlacementKind::RandomSpread { spacing, .. } = pl.kind else { continue };
                    let base_gx = origin_cx.div_euclid(spacing);
                    let base_gz = origin_cz.div_euclid(spacing);
                    for dz in -radius..=radius {
                        let edge_z = dz == -radius || dz == radius;
                        for dx in -radius..=radius {
                            let edge_x = dx == -radius || dx == radius;
                            if !edge_x && !edge_z {
                                continue;
                            }
                            let gx = base_gx + dx;
                            let gz = base_gz + dz;
                            let Some((cx, cz)) = pl.potential_chunk(ow.seed(), gx * spacing, gz * spacing) else {
                                continue;
                            };
                            if !self.placement.is_structure_chunk(set_idx, cx, cz) {
                                continue;
                            }
                            if let Some(start) = self.start_at(ow, set_idx, cx, cz) {
                                if wanted_set.contains(start.structure_id.as_str()) {
                                    let p = pl.locate_pos(cx, cz);
                                    let ddx = (p.0 - origin.0) as f64;
                                    let ddz = (p.2 - origin.2) as f64;
                                    let dsq = ddx * ddx + ddz * ddz;
                                    found_in_ring = true;
                                    if dsq < best_dist_sq {
                                        best_dist_sq = dsq;
                                        nearest = Some((start.structure_id.clone(), p));
                                    }
                                }
                            }
                        }
                    }
                }
                if found_in_ring {
                    return nearest;
                }
            }
        }

        nearest
    }

    /// Generate or fetch cached `StructureStart` for any dimension (`Nether` / `End` / custom).
    pub fn start_at_with<F>(
        &self,
        heights: &dyn HeightProvider,
        biome_at: &F,
        set_idx: usize,
        cx: i32,
        cz: i32,
    ) -> Option<Arc<StructureStart>>
    where
        F: Fn(Pos) -> &'static str,
    {
        let key = (set_idx, cx, cz);
        let sh = &self.shards[Self::shard_idx(set_idx, cx, cz)];
        if let Some(hit) = sh.read().get(&key) {
            return hit.clone();
        }
        let generated = self.try_generate_set_with(heights, biome_at, set_idx, cx, cz).map(Arc::new);
        let mut w = sh.write();
        if w.len() >= MAX_SHARD_ENTRIES {
            w.clear();
        }
        w.insert(key, generated.clone());
        generated
    }

    fn try_generate_set_with<F>(
        &self,
        heights: &dyn HeightProvider,
        biome_at: &F,
        set_idx: usize,
        cx: i32,
        cz: i32,
    ) -> Option<StructureStart>
    where
        F: Fn(Pos) -> &'static str,
    {
        let set = &all_structure_sets()[set_idx];
        if set.entries.is_empty() {
            return None;
        }
        let seed = self.placement.seed();
        if set.entries.len() == 1 {
            let mut rng = large_feature_rng(seed, cx, cz);
            return generate_structure_with_provider(
                heights,
                &|p| Some(biome_at(p)),
                None,
                &set.entries[0].structure_id,
                seed,
                cx,
                cz,
                true,
                &mut rng,
            );
        }
        let mut options = set.entries.clone();
        let mut total = set.total_weight;
        let mut rng = large_feature_rng(seed, cx, cz);
        while !options.is_empty() && total > 0 {
            let mut choice = rng.next_int_bound(total);
            let mut idx = 0usize;
            for (i, opt) in options.iter().enumerate() {
                choice -= opt.weight;
                if choice < 0 {
                    idx = i;
                    break;
                }
            }
            let selected = options.remove(idx);
            total -= selected.weight;
            let mut srng = large_feature_rng(seed, cx, cz);
            if let Some(start) = generate_structure_with_provider(
                heights,
                &|p| Some(biome_at(p)),
                None,
                &selected.structure_id,
                seed,
                cx,
                cz,
                true,
                &mut srng,
            ) {
                return Some(start);
            }
        }
        None
    }

    /// Overlapping `StructureStart`s for chunk `(cx, cz)` in Nether/End dimensions.
    pub fn starts_overlapping_chunk_with<F>(
        &self,
        heights: &dyn HeightProvider,
        biome_at: &F,
        cx: i32,
        cz: i32,
    ) -> Vec<Arc<StructureStart>>
    where
        F: Fn(Pos) -> &'static str,
    {
        let mut candidates = Vec::with_capacity(8);
        self.placement.candidate_starts_near(cx, cz, 8, &mut candidates);
        let min_x = cx * 16;
        let max_x = min_x + 15;
        let min_z = cz * 16;
        let max_z = min_z + 15;
        let mut out = Vec::new();
        for (set_idx, sx, sz) in candidates {
            if let Some(start) = self.start_at_with(heights, biome_at, set_idx, sx, sz) {
                if start.bb.intersects_xz(min_x, min_z, max_x, max_z) {
                    out.push(start);
                }
            }
        }
        out
    }

    /// Vanilla `/locate structure` for Nether/End dimensions.
    pub fn locate_structure_with<F>(
        &self,
        heights: &dyn HeightProvider,
        biome_at: &F,
        wanted: &[String],
        origin: Pos,
        max_search_radius: i32,
    ) -> Option<(String, Pos)>
    where
        F: Fn(Pos) -> &'static str,
    {
        if wanted.is_empty() {
            return None;
        }
        let wanted_set: AHashSet<&str> = wanted.iter().map(String::as_str).collect();
        let sets = all_structure_sets();
        let mut spread_sets = Vec::new();
        for &set_idx in self.placement.active_sets() {
            let set = &sets[set_idx];
            if set.entries.iter().any(|e| wanted_set.contains(e.structure_id.as_str()))
                && matches!(set.placement.kind, PlacementKind::RandomSpread { .. })
            {
                spread_sets.push(set_idx);
            }
        }
        if spread_sets.is_empty() {
            return None;
        }
        let seed = self.placement.seed();
        let origin_cx = origin.0 >> 4;
        let origin_cz = origin.2 >> 4;
        let mut nearest: Option<(String, Pos)> = None;
        let mut best_dist_sq = f64::MAX;
        for radius in 0..=max_search_radius {
            let mut found_in_ring = false;
            for &set_idx in &spread_sets {
                let pl = &sets[set_idx].placement;
                let PlacementKind::RandomSpread { spacing, .. } = pl.kind else { continue };
                let base_gx = origin_cx.div_euclid(spacing);
                let base_gz = origin_cz.div_euclid(spacing);
                for dz in -radius..=radius {
                    let edge_z = dz == -radius || dz == radius;
                    for dx in -radius..=radius {
                        let edge_x = dx == -radius || dx == radius;
                        if !edge_x && !edge_z {
                            continue;
                        }
                        let gx = base_gx + dx;
                        let gz = base_gz + dz;
                        let Some((cx, cz)) = pl.potential_chunk(seed, gx * spacing, gz * spacing) else {
                            continue;
                        };
                        if !self.placement.is_structure_chunk(set_idx, cx, cz) {
                            continue;
                        }
                        if let Some(start) = self.start_at_with(heights, biome_at, set_idx, cx, cz) {
                            if wanted_set.contains(start.structure_id.as_str()) {
                                let p = pl.locate_pos(cx, cz);
                                let ddx = (p.0 - origin.0) as f64;
                                let ddz = (p.2 - origin.2) as f64;
                                let dsq = ddx * ddx + ddz * ddz;
                                found_in_ring = true;
                                if dsq < best_dist_sq {
                                    best_dist_sq = dsq;
                                    nearest = Some((start.structure_id.clone(), p));
                                }
                            }
                        }
                    }
                }
            }
            if found_in_ring {
                return nearest;
            }
        }
        nearest
    }

    /// Return active vanilla `spawn_overrides` at `pos` (e.g. Witch/Cat in Swamp Hut, Pillager in Outpost, Guardian in Monument).
    pub fn spawn_overrides_at(&self, ow: &Overworld, pos: Pos) -> Vec<SpawnOverride> {
        let cat = catalog();
        let starts = self.starts_overlapping_chunk(ow, pos.0 >> 4, pos.2 >> 4);
        let mut out = Vec::new();
        for start in starts {
            if !start.bb.is_inside(pos) {
                continue;
            }
            let Some(cs) = cat.structures.get(&start.structure_id) else { continue };
            for ov in &cs.spawn_overrides {
                if !ov.piece_only || start.pieces.iter().any(|p| p.bounding_box().is_inside(pos)) {
                    out.push(ov.clone());
                }
            }
        }
        out
    }
}

/// Generate ANY of the 52 vanilla 26.3 structures using any `HeightProvider` (Overworld or live server world).
#[allow(clippy::too_many_arguments)]
pub fn generate_structure_with_heights(
    heights: &dyn HeightProvider,
    overworld: Option<&Overworld>,
    structure_id: &str,
    seed: i64,
    cx: i32,
    cz: i32,
    check_biome: bool,
    rng: &mut Legacy,
) -> Option<StructureStart> {
    generate_structure_with_provider(
        heights,
        &|pos| overworld.map(|ow| ow.noise_biome_name(pos.0 >> 2, pos.1 >> 2, pos.2 >> 2)),
        overworld,
        structure_id,
        seed,
        cx,
        cz,
        check_biome,
        rng,
    )
}

#[allow(clippy::too_many_arguments)]
fn generate_structure_with_provider<'a>(
    heights: &dyn HeightProvider,
    biome_at: &dyn Fn(Pos) -> Option<&'a str>,
    overworld: Option<&Overworld>,
    structure_id: &str,
    seed: i64,
    cx: i32,
    cz: i32,
    check_biome: bool,
    rng: &mut Legacy,
) -> Option<StructureStart> {
    let cat = catalog();
    let cs = cat.structures.get(structure_id)?;

    let valid_biome_at = |pos: Pos| -> bool {
        if !check_biome {
            return true;
        }
        let Some(bname) = biome_at(pos) else { return true };
        cs.biomes.contains(bname)
    };

    // Matches Structure.getLowestYIn5by5Box -> getCornerHeights -> getFirstOccupiedHeight (first_free - 1).
    let lowest_5x5 = |bx: i32, bz: i32, rot: Rotation| -> i32 {
        let (ox, oz) = match rot {
            Rotation::None => (5, 5),
            Rotation::Cw90 => (-5, 5),
            Rotation::Cw180 => (-5, -5),
            Rotation::Ccw90 => (5, -5),
        };
        let h0 = heights.first_free_height(bx, bz, HmKind::WorldSurfaceWg) - 1;
        let h1 = heights.first_free_height(bx, bz + oz, HmKind::WorldSurfaceWg) - 1;
        let h2 = heights.first_free_height(bx + ox, bz, HmKind::WorldSurfaceWg) - 1;
        let h3 = heights.first_free_height(bx + ox, bz + oz, HmKind::WorldSurfaceWg) - 1;
        h0.min(h1).min(h2).min(h3)
    };

    let (gen_pos, pieces): (Pos, Vec<StructurePiece>) = match &cs.spec {
        StructureSpec::Jigsaw(js) => {
            let sy = js.start_height.sample(rng);
            let start_pos = (cx * 16, sy, cz * 16);
            let aliases = PoolAliasLookup::create(&js.pool_aliases, start_pos, seed);
            let (gp, pool_pieces) = add_pieces(
                heights,
                &js.start_pool,
                js.start_jigsaw.as_deref(),
                js.size,
                start_pos,
                js.use_expansion_hack,
                js.project_hm,
                js.max_distance,
                &aliases,
                js.dimension_padding,
                js.liquid_settings,
                rng,
            )?;
            if !valid_biome_at(gp) {
                return None;
            }
            (gp, pool_pieces.into_iter().map(StructurePiece::Pool).collect())
        }
        StructureSpec::BuriedTreasure => {
            let pos = (cx * 16 + 9, heights.first_free_height(cx * 16 + 9, cz * 16 + 9, HmKind::OceanFloorWg), cz * 16 + 9);
            if !valid_biome_at(pos) { return None; }
            (pos, vec![StructurePiece::BuriedTreasure(simple::BuriedTreasurePiece::new(cx, cz))])
        }
        StructureSpec::DesertPyramid => {
            let pos = (cx * 16 + 8, heights.first_free_height(cx * 16 + 8, cz * 16 + 8, HmKind::WorldSurfaceWg), cz * 16 + 8);
            if !valid_biome_at(pos) { return None; }
            (pos, vec![StructurePiece::DesertPyramid(simple::DesertPyramidPiece::generate(cx, cz, rng))])
        }
        StructureSpec::Igloo => {
            let pos = (cx * 16 + 8, heights.first_free_height(cx * 16 + 8, cz * 16 + 8, HmKind::WorldSurfaceWg), cz * 16 + 8);
            if !valid_biome_at(pos) { return None; }
            (pos, simple::IglooPiece::generate(cx, cz, rng).into_iter().map(StructurePiece::Igloo).collect())
        }
        StructureSpec::JungleTemple => {
            let pos = (cx * 16 + 8, heights.first_free_height(cx * 16 + 8, cz * 16 + 8, HmKind::WorldSurfaceWg), cz * 16 + 8);
            if !valid_biome_at(pos) { return None; }
            (pos, vec![StructurePiece::JungleTemple(simple::JungleTemplePiece::generate(cx, cz, rng))])
        }
        StructureSpec::SwampHut => {
            let pos = (cx * 16 + 8, heights.first_free_height(cx * 16 + 8, cz * 16 + 8, HmKind::WorldSurfaceWg), cz * 16 + 8);
            if !valid_biome_at(pos) { return None; }
            (pos, vec![StructurePiece::SwampHut(simple::SwampHutPiece::generate(cx, cz, rng))])
        }
        StructureSpec::Shipwreck { is_beached } => {
            let hm = if *is_beached { HmKind::WorldSurfaceWg } else { HmKind::OceanFloorWg };
            let pos = (cx * 16 + 8, heights.first_free_height(cx * 16 + 8, cz * 16 + 8, hm), cz * 16 + 8);
            if !valid_biome_at(pos) { return None; }
            (pos, vec![StructurePiece::Shipwreck(coastal::ShipwreckPiece::generate(cx, cz, *is_beached, rng))])
        }
        StructureSpec::OceanRuin { warm, large_prob, cluster_prob } => {
            let pos = (cx * 16 + 8, heights.first_free_height(cx * 16 + 8, cz * 16 + 8, HmKind::OceanFloorWg), cz * 16 + 8);
            if !valid_biome_at(pos) { return None; }
            (
                pos,
                coastal::OceanRuinPiece::generate(cx, cz, *warm, *large_prob, *cluster_prob, rng)
                    .into_iter()
                    .map(StructurePiece::OceanRuin)
                    .collect(),
            )
        }
        StructureSpec::RuinedPortal(cfg) => {
            let cold_at = |p: Pos| -> bool {
                overworld.is_some_and(|ow| {
                    let bid = ow.noise_biome_id(p.0 >> 2, p.1 >> 2, p.2 >> 2);
                    ow.biome_temperature(bid, p.0, p.1, p.2) < 0.15
                })
            };
            let pc = coastal::RuinedPortalPiece::generate(cx, cz, cfg, heights, cold_at, rng)?;
            let gp = pc.pos;
            if !valid_biome_at(gp) { return None; }
            (gp, vec![StructurePiece::RuinedPortal(pc)])
        }
        StructureSpec::NetherFossil { height } => {
            // Vanilla NetherFossilStructure.findGenerationPoint: sample x, z, then height, then scan baseColumn down.
            let bx = cx * 16 + rng.next_int_bound(16);
            let bz = cz * 16 + rng.next_int_bound(16);
            let start_y = height.sample(rng);
            let y = match overworld {
                Some(ow) => ow.find_nether_fossil_y(bx, bz, start_y)?,
                None => start_y,
            };
            let pos = (bx, y, bz);
            if !valid_biome_at(pos) { return None; }
            (pos, vec![StructurePiece::NetherFossil(coastal::NetherFossilPiece::generate(pos, rng))])
        }
        StructureSpec::EndCity => {
            let bx = cx * 16 + 7;
            let bz = cz * 16 + 7;
            let rot = Rotation::random(rng);
            let y = lowest_5x5(bx, bz, rot);
            if check_biome && y < 60 { return None; }
            let pos = (bx, y.max(60), bz);
            if !valid_biome_at(pos) { return None; }
            (pos, end_city::generate_end_city(pos, rot, rng))
        }
        StructureSpec::Mineshaft { kind } => {
            let (pcs, dy) = mineshaft::generate_mineshaft(
                cx,
                cz,
                *kind,
                63,
                heights.gen_min_y(),
                |x, z| heights.first_free_height(x, z, HmKind::WorldSurfaceWg),
                rng,
            );
            let pos = (cx * 16 + 8, 50 + dy, cz * 16);
            if !valid_biome_at(pos) { return None; }
            (pos, pcs)
        }
        StructureSpec::Stronghold => {
            let pos = (cx * 16, 0, cz * 16);
            if !valid_biome_at(pos) { return None; }
            (pos, stronghold::generate_stronghold(seed, cx, cz, 63, heights.gen_min_y()))
        }
        StructureSpec::WoodlandMansion => {
            let bx = cx * 16 + 7;
            let bz = cz * 16 + 7;
            if check_biome && !valid_biome_at((bx, 64, bz)) { return None; }
            let rot = Rotation::random(rng);
            let y = lowest_5x5(bx, bz, rot);
            if check_biome && y < 60 { return None; }
            let pos = (bx, y.max(60), bz);
            if !valid_biome_at(pos) { return None; }
            (pos, mansion::generate_woodland_mansion(pos, rot, rng))
        }
        StructureSpec::OceanMonument => {
            if check_biome {
                if let Some(ow) = overworld {
                    let ox = cx * 16 + 9;
                    let oz = cz * 16 + 9;
                    let qx0 = (ox - 29) >> 2;
                    let qx1 = (ox + 29) >> 2;
                    let qz0 = (oz - 29) >> 2;
                    let qz1 = (oz + 29) >> 2;
                    let qy = 63 >> 2;
                    let w = qx1 - qx0 + 1;
                    let d = qz1 - qz0 + 1;
                    let grid = ow.noise_biomes_2d_grid(qx0, qy, qz0, w, d);
                    let names = ow.biome_names();
                    for &bid in &grid {
                        let bname = names.get(bid as usize).map_or("", String::as_str);
                        if !cat.required_monument_biomes.contains(bname) {
                            return None;
                        }
                    }
                }
            }
            let pos = (cx * 16 + 8, heights.first_free_height(cx * 16 + 8, cz * 16 + 8, HmKind::OceanFloorWg), cz * 16 + 8);
            if !valid_biome_at(pos) { return None; }
            (pos, monument::generate_ocean_monument(cx, cz, rng))
        }
        StructureSpec::NetherFortress => {
            let pos = (cx * 16, 64, cz * 16);
            if !valid_biome_at(pos) { return None; }
            (pos, fortress::generate_nether_fortress(cx, cz, rng))
        }
    };

    let _ = gen_pos;
    StructureStart::from_pieces(cs.id.clone(), cs.step, cs.terrain_adaptation, (cx, cz), pieces)
}

/// Resolve a structure query (`minecraft:village_plains`, `village_plains`, or `#minecraft:village`)
/// into all matching structure IDs.
pub fn resolve_structure_query(query: &str) -> Vec<String> {
    let m = bundle::meta();
    if let Some(tag) = query.strip_prefix('#') {
        let key = if tag.contains(':') { tag.to_string() } else { format!("minecraft:{tag}") };
        m.structure_tags.get(&key).cloned().unwrap_or_default()
    } else {
        let key = if query.contains(':') { query.to_string() } else { format!("minecraft:{query}") };
        if m.structures.contains_key(&key) { vec![key] } else { Vec::new() }
    }
}

/// Collect all unique global `rine_data` block state IDs (including all rotated & mirrored variants)
/// that any bundled template or procedural structure can place. Used by `Decorator` to build an O(1)
/// global <-> decorator palette map.
pub fn all_structure_global_states() -> &'static [u16] {
    static STATES: OnceLock<Vec<u16>> = OnceLock::new();
    STATES.get_or_init(|| {
        let b = &rine_data::init().blocks;
        let mut seen = vec![false; b.states.len()];
        let mut add = |st: u16| {
            let i = st as usize;
            if i < seen.len() && !seen[i] {
                seen[i] = true;
                for m in 0..3u8 {
                    let ms = b.mirror_state(st, m);
                    for r in 0..4u8 {
                        let rs = b.rotate_state(ms, r);
                        if (rs as usize) < seen.len() {
                            seen[rs as usize] = true;
                        }
                    }
                }
            }
        };

        // 1. All states from all 1,511 bundled vanilla templates.
        for tpl in bundle::templates().iter() {
            for pal in &tpl.palettes {
                for blk in &pal.blocks {
                    add(blk.state);
                }
            }
        }
        // 2. All block states for procedural structure blocks (so stairs/fences/frames/doors/etc. are covered).
        for name in [
            "minecraft:air", "minecraft:cave_air", "minecraft:water", "minecraft:lava",
            "minecraft:chest", "minecraft:dispenser", "minecraft:spawner", "minecraft:sandstone",
            "minecraft:cut_sandstone", "minecraft:chiseled_sandstone", "minecraft:sandstone_stairs",
            "minecraft:orange_terracotta", "minecraft:blue_terracotta", "minecraft:tnt",
            "minecraft:stone_pressure_plate", "minecraft:suspicious_sand", "minecraft:suspicious_gravel",
            "minecraft:cobblestone", "minecraft:mossy_cobblestone", "minecraft:cobblestone_stairs",
            "minecraft:chiseled_stone_bricks", "minecraft:stone_bricks", "minecraft:cracked_stone_bricks",
            "minecraft:mossy_stone_bricks", "minecraft:infested_stone_bricks", "minecraft:stone_brick_stairs",
            "minecraft:stone_brick_slab", "minecraft:smooth_stone_slab", "minecraft:vine",
            "minecraft:tripwire_hook", "minecraft:tripwire", "minecraft:redstone_wire", "minecraft:repeater",
            "minecraft:sticky_piston", "minecraft:lever", "minecraft:spruce_planks", "minecraft:oak_log",
            "minecraft:oak_planks", "minecraft:oak_fence", "minecraft:dark_oak_log", "minecraft:dark_oak_planks",
            "minecraft:dark_oak_fence", "minecraft:spruce_stairs", "minecraft:potted_red_mushroom",
            "minecraft:cauldron", "minecraft:crafting_table", "minecraft:cobweb", "minecraft:iron_chain",
            "minecraft:rail", "minecraft:torch", "minecraft:wall_torch", "minecraft:bookshelf",
            "minecraft:oak_door", "minecraft:iron_door", "minecraft:stone_button", "minecraft:iron_bars",
            "minecraft:ladder", "minecraft:end_portal_frame", "minecraft:end_portal",
            "minecraft:nether_bricks", "minecraft:nether_brick_fence", "minecraft:nether_brick_stairs",
            "minecraft:soul_sand", "minecraft:nether_wart", "minecraft:prismarine",
            "minecraft:prismarine_bricks", "minecraft:dark_prismarine", "minecraft:sea_lantern",
            "minecraft:gold_block", "minecraft:wet_sponge", "minecraft:obsidian", "minecraft:crying_obsidian",
            "minecraft:netherrack", "minecraft:magma_block", "minecraft:blackstone",
            "minecraft:polished_blackstone_bricks", "minecraft:cracked_polished_blackstone_bricks",
            "minecraft:gilded_blackstone", "minecraft:dried_ghast", "minecraft:sand", "minecraft:gravel",
            "minecraft:stone", "minecraft:deepslate", "minecraft:dirt", "minecraft:grass_block",
            "minecraft:oak_leaves", "minecraft:jungle_leaves", "minecraft:ice", "minecraft:snow_block",
        ] {
            if let Some(bi) = b.block(name) {
                for st in bi.min_state..(bi.min_state + bi.state_count) {
                    add(st as u16);
                }
            }
        }
        seen.iter().enumerate().filter_map(|(i, &ok)| ok.then_some(i as u16)).collect()
    })
}

/// Zero-allocation adapter bridging `feature::region::Region` (decorator palette) to `StructureAccess` (global `u16`).
struct RegionStructureAccess<'a, 'b> {
    region: &'a mut crate::feature::region::Region<'b>,
    global_to_pal: &'a [u16],
    pal_to_global: &'a [u16],
    air_global: u16,
    sea_level: i32,
}

impl super::template::StructureAccess for RegionStructureAccess<'_, '_> {
    #[inline]
    fn world_seed(&self) -> i64 {
        self.region.world_seed()
    }
    #[inline]
    fn min_y(&self) -> i32 {
        self.region.min_y()
    }
    #[inline]
    fn max_y(&self) -> i32 {
        self.region.min_y() + self.region.height() - 1
    }
    #[inline]
    fn sea_level(&self) -> i32 {
        self.sea_level
    }
    #[inline]
    fn get_block(&self, (x, y, z): Pos) -> u16 {
        let pal = self.region.get_block(x, y, z) as usize;
        self.pal_to_global.get(pal).copied().unwrap_or(self.air_global)
    }
    #[inline]
    fn set_block(&mut self, (x, y, z): Pos, state: u16) -> bool {
        let pal = self.global_to_pal.get(state as usize).copied().unwrap_or(u16::MAX);
        if pal == u16::MAX {
            return false;
        }
        self.region.set_block(x, y, z, pal)
    }
    fn set_block_entity(&mut self, pos: Pos, nbt: rine_protocol::nbt::Tag) {
        let Some(rine_protocol::nbt::Tag::String(id)) = nbt.get("id") else {
            return;
        };
        let cur = self.get_block(pos);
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
        let bytes = rine_protocol::nbt::io::write(&nbt);
        self.region.record_block_entity(pos, id, crate::feature::block_entity::BlockEntityData::RawNbt(bytes));
    }
    fn add_entity(&mut self, pos: (f64, f64, f64), nbt: rine_protocol::nbt::Tag) {
        let bytes = rine_protocol::nbt::io::write(&nbt);
        self.region.record_entity(pos, bytes);
    }
    #[inline]
    fn height_at(&self, kind: HmKind, x: i32, z: i32) -> i32 {
        if self.region.ensure_can_write(x, 0, z) {
            self.region.height_of(kind, x, z)
        } else if let Some(ow) = self.region.overworld() {
            ow.base_height(x, z, kind)
        } else {
            self.sea_level
        }
    }
    #[inline]
    fn schedule_tick(&mut self, pos: Pos, state: u16) {
        let pal = self.global_to_pal.get(state as usize).copied().unwrap_or(u16::MAX);
        if pal != u16::MAX {
            self.region.schedule(pos, pal);
        }
    }
}

/// Zero-cost step placer invoked by `Decorator` during each decoration step before biome features.
pub(crate) struct StructureStepPlacer<'a>(pub &'a [Arc<StructureStart>]);

impl crate::feature::StepPlacer for StructureStepPlacer<'_> {
    fn place_step(
        &self,
        step: usize,
        cx: i32,
        cz: i32,
        min_y: i32,
        max_y: i32,
        decoration_seed: i64,
        sea_level: i32,
        region: &mut crate::feature::region::Region<'_>,
        global_to_pal: &[u16],
        pal_to_global: &[u16],
    ) {
        if self.0.is_empty() {
            return;
        }
        let step_ids = structures_in_step(step);
        let chunk_bb = super::geom::BoundingBox::chunk_box(cx, cz, min_y, max_y);
        let air_global = rine_data::get().blocks.default_state("minecraft:air");
        for (index, sid) in step_ids.iter().enumerate() {
            if self.0.iter().any(|s| s.structure_id == *sid) {
                let fseed = decoration_seed
                    .wrapping_add(index as i64)
                    .wrapping_add(10_000i64.wrapping_mul(step as i64));
                let mut srng = Legacy::new(fseed);
                let mut access = RegionStructureAccess {
                    region,
                    global_to_pal,
                    pal_to_global,
                    air_global,
                    sea_level,
                };
                for start in self.0 {
                    if start.structure_id == *sid {
                        start.place_in_chunk(&mut access, chunk_bb, &mut srng);
                    }
                }
            }
        }
    }
}
