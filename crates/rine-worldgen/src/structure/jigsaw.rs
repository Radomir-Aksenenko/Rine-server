//! Vanilla 26.3 `JigsawPlacement`, `StructureTemplatePool`, `StructurePoolElement`,
//! `PoolAliasLookup`, and `PoolElementStructurePiece`.
//!
//! Powers all 28 vanilla Jigsaw structures: Villages (5), Pillager Outpost, Ancient City,
//! Trail Ruins, Trial Chambers, Bastion Remnant, and all 18 Abandoned Camps — plus
//! live `JigsawBlockEntity` & `/place jigsaw`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::OnceLock;

use ahash::AHashMap;
use serde_json::Value;

use crate::feature::heightmap::Kind as HmKind;
use crate::random::{Legacy, Rng};

use super::beardifier::JigsawJunction;
use super::bundle::{self, JigsawBlockInfo, JointType};
use super::geom::{
    add_pos, sub_pos, template_bounding_box, transform_pos, BoundingBox, FreeSpace, FrontAndTop, Mirror, Pos,
    Rotation,
};
use super::template::{
    place_template, processor_list, LiquidSettings, StructureAccess, StructurePlaceSettings, StructureProcessor,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Projection {
    Rigid,
    TerrainMatching,
}

impl Projection {
    pub fn from_name(s: &str) -> Self {
        match s {
            "terrain_matching" => Self::TerrainMatching,
            _ => Self::Rigid,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DimensionPadding {
    pub bottom: i32,
    pub top: i32,
}

impl DimensionPadding {
    pub fn parse(v: &Value) -> Self {
        if let Some(n) = v.as_i64() {
            return Self { bottom: n as i32, top: n as i32 };
        }
        Self {
            bottom: v["bottom"].as_i64().unwrap_or(0) as i32,
            top: v["top"].as_i64().unwrap_or(0) as i32,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaxDistance {
    pub horizontal: i32,
    pub vertical: i32,
}

impl MaxDistance {
    pub fn parse(v: &Value) -> Self {
        if let Some(n) = v.as_i64() {
            return Self { horizontal: n as i32, vertical: n as i32 };
        }
        let h = v["horizontal"].as_i64().unwrap_or(80) as i32;
        let vert = v["vertical"].as_i64().unwrap_or(h as i64) as i32;
        Self { horizontal: h, vertical: vert }
    }
}

#[derive(Clone, Debug)]
pub enum PoolAliasBinding {
    Direct { alias: String, target: String },
    Random { alias: String, targets: Vec<(String, i32)> },
    RandomGroup { groups: Vec<(Vec<PoolAliasBinding>, i32)> },
}

impl PoolAliasBinding {
    pub fn parse(v: &Value) -> Option<Self> {
        match v["type"].as_str()? {
            "minecraft:direct" => Some(Self::Direct {
                alias: v["alias"].as_str()?.to_string(),
                target: v["target"].as_str()?.to_string(),
            }),
            "minecraft:random" => {
                let alias = v["alias"].as_str()?.to_string();
                let mut targets = Vec::new();
                for e in v["targets"].as_array()? {
                    targets.push((e["data"].as_str()?.to_string(), e["weight"].as_i64().unwrap_or(1) as i32));
                }
                Some(Self::Random { alias, targets })
            }
            "minecraft:random_group" => {
                let mut groups = Vec::new();
                for g in v["groups"].as_array()? {
                    let w = g["weight"].as_i64().unwrap_or(1) as i32;
                    let list = g["data"].as_array()?.iter().filter_map(Self::parse).collect();
                    groups.push((list, w));
                }
                Some(Self::RandomGroup { groups })
            }
            _ => None,
        }
    }

    fn resolve(&self, rng: &mut impl Rng, out: &mut AHashMap<String, String>) {
        match self {
            PoolAliasBinding::Direct { alias, target } => {
                out.insert(alias.clone(), target.clone());
            }
            PoolAliasBinding::Random { alias, targets } => {
                let total: i32 = targets.iter().map(|(_, w)| *w).sum();
                if total > 0 {
                    let mut pick = rng.next_int_bound(total);
                    for (t, w) in targets {
                        pick -= *w;
                        if pick < 0 {
                            out.insert(alias.clone(), t.clone());
                            break;
                        }
                    }
                }
            }
            PoolAliasBinding::RandomGroup { groups } => {
                let total: i32 = groups.iter().map(|(_, w)| *w).sum();
                if total > 0 {
                    let mut pick = rng.next_int_bound(total);
                    for (sub, w) in groups {
                        pick -= *w;
                        if pick < 0 {
                            for b in sub {
                                b.resolve(rng, out);
                            }
                            break;
                        }
                    }
                }
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct PoolAliasLookup {
    map: AHashMap<String, String>,
}

impl PoolAliasLookup {
    pub fn create(bindings: &[PoolAliasBinding], start_pos: Pos, seed: i64) -> Self {
        if bindings.is_empty() {
            return Self::default();
        }
        let mut rng = Legacy::new(seed).fork_positional().at(start_pos.0, start_pos.1, start_pos.2);
        let mut map = AHashMap::new();
        for b in bindings {
            b.resolve(&mut rng, &mut map);
        }
        Self { map }
    }

    #[inline]
    pub fn lookup<'a>(&'a self, pool: &'a str) -> &'a str {
        self.map.get(pool).map_or(pool, String::as_str)
    }
}

#[derive(Clone, Debug)]
pub enum PoolElement {
    Empty,
    Single {
        location: String,
        processors: String,
        projection: Projection,
        override_liquid: Option<LiquidSettings>,
        legacy: bool,
    },
    Feature {
        feature_id: String,
        projection: Projection,
    },
    List {
        elements: Vec<PoolElement>,
        projection: Projection,
    },
}

impl PoolElement {
    pub fn projection(&self) -> Projection {
        match self {
            PoolElement::Empty => Projection::Rigid,
            PoolElement::Single { projection, .. }
            | PoolElement::Feature { projection, .. }
            | PoolElement::List { projection, .. } => *projection,
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(self, PoolElement::Empty)
    }

    pub fn bounding_box(&self, pos: Pos, rot: Rotation) -> BoundingBox {
        match self {
            PoolElement::Empty => BoundingBox::from_pos(pos),
            PoolElement::Single { location, .. } => {
                let Some(tpl) = bundle::templates().get(location) else {
                    return BoundingBox::from_pos(pos);
                };
                template_bounding_box(pos, rot, (0, 0, 0), Mirror::None, tpl.size)
            }
            PoolElement::Feature { .. } => BoundingBox::from_pos(pos),
            PoolElement::List { elements, .. } => {
                BoundingBox::encompassing(elements.iter().map(|e| e.bounding_box(pos, rot)))
                    .unwrap_or_else(|| BoundingBox::from_pos(pos))
            }
        }
    }

    pub fn shuffled_jigsaws(&self, pos: Pos, rot: Rotation, rng: &mut impl Rng) -> Vec<JigsawBlockInfo> {
        let blocks = &rine_data::get().blocks;
        match self {
            PoolElement::Empty => Vec::new(),
            PoolElement::Single { location, .. } => {
                let Some(tpl) = bundle::templates().get(location) else {
                    return Vec::new();
                };
                if tpl.palettes.is_empty() {
                    return Vec::new();
                }
                let pal_idx = if tpl.palettes.len() == 1 {
                    0
                } else {
                    let mut prng = Legacy::new(crate::mth::get_seed(pos.0, pos.1, pos.2));
                    prng.next_int_bound(tpl.palettes.len() as i32) as usize
                };
                let mut out: Vec<JigsawBlockInfo> = tpl.palettes[pal_idx]
                    .jigsaws
                    .iter()
                    .map(|j| JigsawBlockInfo {
                        pos: add_pos(transform_pos(j.pos, Mirror::None, rot, (0, 0, 0)), pos),
                        state: blocks.rotate_state(j.state, rot.as_u8()),
                        joint: j.joint,
                        name: j.name.clone(),
                        pool: j.pool.clone(),
                        target: j.target.clone(),
                        placement_priority: j.placement_priority,
                        selection_priority: j.selection_priority,
                    })
                    .collect();
                vanilla_shuffle(&mut out, rng);
                // Stable sort descending by selection_priority (matches Java List.sort)
                out.sort_by(|a, b| b.selection_priority.cmp(&a.selection_priority));
                out
            }
            PoolElement::Feature { .. } => {
                // Vanilla FeaturePoolElement exposes one synthetic downward jigsaw named "minecraft:bottom"
                let jigsaw_st = blocks
                    .parse_state("minecraft:jigsaw[orientation=down_south]")
                    .unwrap_or_else(|| blocks.default_state("minecraft:jigsaw"));
                vec![JigsawBlockInfo {
                    pos,
                    state: jigsaw_st,
                    joint: JointType::Rollable,
                    name: "minecraft:bottom".to_string(),
                    pool: "minecraft:empty".to_string(),
                    target: "minecraft:empty".to_string(),
                    placement_priority: 0,
                    selection_priority: 0,
                }]
            }
            PoolElement::List { elements, .. } => elements
                .first()
                .map(|e| e.shuffled_jigsaws(pos, rot, rng))
                .unwrap_or_default(),
        }
    }

    pub fn place(
        &self,
        world: &mut dyn StructureAccess,
        pos: Pos,
        ref_pos: Pos,
        rot: Rotation,
        chunk_bb: BoundingBox,
        rng: &mut impl Rng,
        liquid_settings: LiquidSettings,
        keep_jigsaws: bool,
    ) -> bool {
        match self {
            PoolElement::Empty => true,
            PoolElement::Single { location, processors, projection, override_liquid, legacy } => {
                let Some(tpl) = bundle::templates().get(location) else {
                    return false;
                };
                let mut settings = StructurePlaceSettings::default()
                    .with_bounding_box(chunk_bb)
                    .with_rotation(rot)
                    .with_known_shape(true)
                    .with_ignore_entities(false)
                    .with_finalize_entities(true)
                    .with_liquid_settings(override_liquid.unwrap_or(liquid_settings));
                settings.keep_jigsaws = keep_jigsaws;
                if *legacy {
                    settings.processors.push(StructureProcessor::ignore_structure_and_air());
                } else {
                    settings.processors.push(StructureProcessor::ignore_structure_blocks());
                }
                if !keep_jigsaws {
                    settings.processors.push(StructureProcessor::JigsawReplacement);
                }
                settings.processors.extend_from_slice(processor_list(processors));
                if *projection == Projection::TerrainMatching {
                    settings.processors.push(StructureProcessor::Gravity {
                        heightmap: HmKind::WorldSurfaceWg,
                        offset: -1,
                    });
                }
                place_template(tpl, world, pos, ref_pos, &settings, rng)
            }
            PoolElement::Feature { feature_id, .. } => {
                if chunk_bb.is_inside(pos) {
                    place_pool_feature(world, feature_id, pos, rng);
                }
                true
            }
            PoolElement::List { elements, .. } => {
                for e in elements {
                    if !e.place(world, pos, ref_pos, rot, chunk_bb, rng, liquid_settings, keep_jigsaws) {
                        return false;
                    }
                }
                true
            }
        }
    }
}

struct StructureLiveRegion<'a> {
    world: &'a mut dyn StructureAccess,
    tags: &'a crate::feature::region::Tags,
    air_global: u16,
}

impl crate::feature::region::LiveRegion for StructureLiveRegion<'_> {
    #[inline]
    fn block(&self, pos: Pos) -> u16 {
        self.tags.pal_of_global(self.world.get_block(pos))
    }

    #[inline]
    fn set(&mut self, pos: Pos, state: u16, _flags: u32) -> bool {
        if let Some(g) = self.tags.global_state(state) {
            self.world.set_block(pos, g)
        } else {
            false
        }
    }

    #[inline]
    fn destroy(&mut self, pos: Pos) {
        self.world.set_block(pos, self.air_global);
    }

    #[inline]
    fn schedule(&mut self, _pos: Pos, _state: u16) {}

    #[inline]
    fn height_of(&self, kind: HmKind, x: i32, z: i32) -> Option<i32> {
        Some(self.world.height_at(kind, x, z))
    }

    #[inline]
    fn world_seed(&self) -> i64 {
        self.world.world_seed()
    }
}

fn jigsaw_decorator() -> Option<&'static crate::feature::Decorator> {
    static DEC: OnceLock<Option<crate::feature::Decorator>> = OnceLock::new();
    DEC.get_or_init(|| crate::feature::Decorator::for_all_placed_features().ok()).as_ref()
}

/// Vanilla `FeaturePoolElement.place`: invokes the full `Decorator` placed/configured feature
/// pipeline for `feature_id`, falling back only when an unknown/unbundled feature id is requested.
fn place_pool_feature(world: &mut dyn StructureAccess, feature_id: &str, pos: Pos, rng: &mut impl Rng) {
    let full_id = if feature_id.contains(':') {
        feature_id.to_string()
    } else {
        format!("minecraft:{feature_id}")
    };
    if let Some(dec) = jigsaw_decorator() {
        if dec.has_grower(&full_id) {
            let min_y = world.min_y();
            let height = (world.max_y() - min_y + 1).max(16);
            let air_global = rine_data::get().blocks.default_state("minecraft:air");
            let seed = rng.next_long();
            let mut wg_rng = crate::feature::rng::WorldgenRng::new(seed);
            let mut live = StructureLiveRegion { world, tags: dec.tags(), air_global };
            let mut region = crate::feature::region::Region::live(dec.tags(), min_y, height, &mut live);
            let _ = dec.place_grower(&full_id, &mut region, &mut wg_rng, pos);
            return;
        }
    }
    let b = &rine_data::get().blocks;
    let short = feature_id.strip_prefix("minecraft:").unwrap_or(feature_id);
    if let Some(pile) = short.strip_prefix("pile_") {
        let blk_name = match pile {
            "hay" => "minecraft:hay_block",
            "melon" => "minecraft:melon",
            "pumpkin" => "minecraft:pumpkin",
            "snow" => "minecraft:snow_block",
            "ice" => "minecraft:packed_ice",
            _ => return,
        };
        let st = b.default_state(blk_name);
        for dx in -1..=1 {
            for dz in -1..=1 {
                if dx == 0 && dz == 0 || rng.next_int_bound(3) == 0 {
                    world.set_block((pos.0 + dx, pos.1, pos.2 + dz), st);
                }
            }
        }
        if rng.next_int_bound(2) == 0 {
            world.set_block((pos.0, pos.1 + 1, pos.2), st);
        }
        return;
    }
    if short == "sculk_patch_ancient_city" {
        let sculk = b.default_state("minecraft:sculk");
        for dx in -2..=2 {
            for dz in -2..=2 {
                if dx * dx + dz * dz <= 5 && rng.next_int_bound(2) == 0 {
                    world.set_block((pos.0 + dx, pos.1 - 1, pos.2 + dz), sculk);
                }
            }
        }
        return;
    }
    if short.starts_with("patch_") || short == "flower_plain" || short == "bamboo_in_structure" {
        let st = match short {
            "patch_cactus" => b.default_state("minecraft:cactus"),
            "patch_berry_bush" => b.parse_state("minecraft:sweet_berry_bush[age=3]").unwrap_or_else(|| b.default_state("minecraft:sweet_berry_bush")),
            "patch_taiga_grass" => b.default_state("minecraft:fern"),
            "bamboo_in_structure" => b.default_state("minecraft:bamboo"),
            _ => b.default_state("minecraft:poppy"),
        };
        world.set_block(pos, st);
        return;
    }
    // Trees in villages / abandoned camps: place a clean vanilla-shaped tree of the matching wood
    let (log_name, leaves_name) = if short.contains("birch") {
        ("minecraft:birch_log", "minecraft:birch_leaves")
    } else if short.contains("spruce") || short.contains("pine") {
        ("minecraft:spruce_log", "minecraft:spruce_leaves")
    } else if short.contains("acacia") {
        ("minecraft:acacia_log", "minecraft:acacia_leaves")
    } else if short.contains("jungle") {
        ("minecraft:jungle_log", "minecraft:jungle_leaves")
    } else if short.contains("cherry") {
        ("minecraft:cherry_log", "minecraft:cherry_leaves")
    } else if short.contains("pale_oak") {
        ("minecraft:pale_oak_log", "minecraft:pale_oak_leaves")
    } else {
        ("minecraft:oak_log", "minecraft:oak_leaves")
    };
    let log = b.default_state(log_name);
    let leaves = b
        .parse_state(&format!("{leaves_name}[distance=1,persistent=false,waterlogged=false]"))
        .unwrap_or_else(|| b.default_state(leaves_name));
    let h = 4 + rng.next_int_bound(3);
    for dy in 0..h {
        world.set_block((pos.0, pos.1 + dy, pos.2), log);
    }
    for dy in (h - 2)..=(h + 1) {
        let rad: i32 = if dy >= h { 1 } else { 2 };
        for dx in -rad..=rad {
            for dz in -rad..=rad {
                if dx == 0 && dz == 0 && dy < h {
                    continue;
                }
                if dx.abs() == rad && dz.abs() == rad && (dy >= h || rng.next_int_bound(2) == 0) {
                    continue;
                }
                let p = (pos.0 + dx, pos.1 + dy, pos.2 + dz);
                if b.is_air(world.get_block(p)) {
                    world.set_block(p, leaves);
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct TemplatePool {
    pub fallback: String,
    pub expanded: Vec<PoolElement>,
    pub max_size: i32,
}

impl TemplatePool {
    pub fn random_element(&self, rng: &mut impl Rng) -> &PoolElement {
        if self.expanded.is_empty() {
            &PoolElement::Empty
        } else {
            &self.expanded[rng.next_int_bound(self.expanded.len() as i32) as usize]
        }
    }

    pub fn shuffled_elements(&self, rng: &mut impl Rng) -> Vec<PoolElement> {
        let mut out = self.expanded.clone();
        vanilla_shuffle(&mut out, rng);
        out
    }
}

pub fn template_pools() -> &'static AHashMap<String, TemplatePool> {
    static POOLS: OnceLock<AHashMap<String, TemplatePool>> = OnceLock::new();
    POOLS.get_or_init(|| {
        let m = bundle::meta();
        let mut out = AHashMap::with_capacity(m.template_pools.len() + 1);
        out.insert(
            "minecraft:empty".to_string(),
            TemplatePool { fallback: "minecraft:empty".to_string(), expanded: Vec::new(), max_size: 0 },
        );
        for (name, v) in &m.template_pools {
            let fallback = v["fallback"].as_str().unwrap_or("minecraft:empty").to_string();
            let mut expanded = Vec::new();
            let mut max_size = 0i32;
            if let Some(arr) = v["elements"].as_array() {
                for entry in arr {
                    let w = entry["weight"].as_i64().unwrap_or(1).max(1) as usize;
                    let elem = parse_pool_element(&entry["element"]);
                    if !elem.is_empty() {
                        max_size = max_size.max(elem.bounding_box((0, 0, 0), Rotation::None).y_span());
                    }
                    for _ in 0..w {
                        expanded.push(elem.clone());
                    }
                }
            }
            out.insert(name.clone(), TemplatePool { fallback, expanded, max_size });
        }
        out
    })
}

fn parse_pool_element(v: &Value) -> PoolElement {
    let proj = Projection::from_name(v["projection"].as_str().unwrap_or("rigid"));
    match v["element_type"].as_str() {
        Some("minecraft:single_pool_element") | Some("minecraft:legacy_single_pool_element") => {
            let legacy = v["element_type"].as_str() == Some("minecraft:legacy_single_pool_element");
            let location = v["location"].as_str().unwrap_or("").to_string();
            let processors = v["processors"].as_str().unwrap_or("minecraft:empty").to_string();
            let override_liquid = v.get("override_liquid_settings").and_then(|x| x.as_str()).map(|s| {
                if s == "ignore_waterlogging" {
                    LiquidSettings::IgnoreWaterlogging
                } else {
                    LiquidSettings::ApplyWaterlogging
                }
            });
            PoolElement::Single { location, processors, projection: proj, override_liquid, legacy }
        }
        Some("minecraft:feature_pool_element") => {
            let feature_id = v["feature"].as_str().unwrap_or("").to_string();
            PoolElement::Feature { feature_id, projection: proj }
        }
        Some("minecraft:list_pool_element") => {
            let elements = v["elements"]
                .as_array()
                .map(|a| a.iter().map(parse_pool_element).collect())
                .unwrap_or_default();
            PoolElement::List { elements, projection: proj }
        }
        _ => PoolElement::Empty,
    }
}

#[derive(Clone, Debug)]
pub struct PoolPiece {
    pub element: PoolElement,
    pub pos: Pos,
    pub ground_level_delta: i32,
    pub rotation: Rotation,
    pub bb: BoundingBox,
    pub liquid_settings: LiquidSettings,
    pub junctions: Vec<JigsawJunction>,
}

/// Height query abstraction so `add_pieces` runs identically on `Overworld` (worldgen) and live `World` (Jigsaw Block).
pub trait HeightProvider {
    fn first_free_height(&self, x: i32, z: i32, hm: HmKind) -> i32;
    fn gen_min_y(&self) -> i32;
    fn gen_max_y(&self) -> i32;
}

/// Vanilla `JigsawBlock.canAttach`.
#[inline]
pub fn can_attach(src: &JigsawBlockInfo, dst: &JigsawBlockInfo) -> bool {
    let Some(sft) = FrontAndTop::of_jigsaw_state(src.state) else { return false };
    let Some(dft) = FrontAndTop::of_jigsaw_state(dst.state) else { return false };
    let rollable = src.joint == JointType::Rollable;
    sft.front == dft.front.opposite() && (rollable || sft.top == dft.top) && src.target == dst.name
}

/// Vanilla `Util.shuffle` (Fisher-Yates backwards).
pub fn vanilla_shuffle<T>(slice: &mut [T], rng: &mut impl Rng) {
    for i in (2..=slice.len()).rev() {
        let j = rng.next_int_bound(i as i32) as usize;
        slice.swap(i - 1, j);
    }
}

/// Vanilla `SequencedPriorityIterator`: higher priority first, FIFO within equal priority.
struct PriorityQueue<T> {
    queues: BTreeMap<i32, VecDeque<T>>,
}

impl<T> PriorityQueue<T> {
    fn new() -> Self {
        Self { queues: BTreeMap::new() }
    }
    fn push(&mut self, item: T, priority: i32) {
        self.queues.entry(priority).or_default().push_back(item);
    }
    fn pop(&mut self) -> Option<T> {
        let (&max_p, q) = self.queues.iter_mut().next_back()?;
        let item = q.pop_front();
        if q.is_empty() {
            self.queues.remove(&max_p);
        }
        item
    }
}

/// Exact vanilla `JigsawPlacement.addPieces`.
#[allow(clippy::too_many_arguments)]
pub fn add_pieces(
    heights: &dyn HeightProvider,
    start_pool_id: &str,
    start_jigsaw: Option<&str>,
    max_depth: i32,
    position: Pos,
    do_expansion_hack: bool,
    project_start_to_heightmap: Option<HmKind>,
    max_distance: MaxDistance,
    alias_lookup: &PoolAliasLookup,
    padding: DimensionPadding,
    liquid_settings: LiquidSettings,
    rng: &mut impl Rng,
) -> Option<(Pos, Vec<PoolPiece>)> {
    let pools = template_pools();
    let center_rot = Rotation::random(rng);
    let resolved_start = alias_lookup.lookup(start_pool_id);
    let start_pool = pools.get(resolved_start).or_else(|| pools.get(start_pool_id))?;
    let center_elem = start_pool.random_element(rng).clone();
    if center_elem.is_empty() {
        return None;
    }

    let anchored_pos = if let Some(target_name) = start_jigsaw {
        let jigsaws = center_elem.shuffled_jigsaws(position, center_rot, rng);
        jigsaws.into_iter().find(|j| j.name == target_name)?.pos
    } else {
        position
    };
    let local_anchor = sub_pos(anchored_pos, position);
    let adjusted_pos = sub_pos(position, local_anchor);
    let center_bb = center_elem.bounding_box(adjusted_pos, center_rot);
    let mut center_piece = PoolPiece {
        element: center_elem,
        pos: adjusted_pos,
        ground_level_delta: 1,
        rotation: center_rot,
        bb: center_bb,
        liquid_settings,
        junctions: Vec::new(),
    };
    let center_x = (center_bb.max_x + center_bb.min_x) / 2;
    let center_z = (center_bb.max_z + center_bb.min_z) / 2;
    let bottom_y = match project_start_to_heightmap {
        None => adjusted_pos.1,
        Some(hm) => position.1 + heights.first_free_height(center_x, center_z, hm),
    };
    let old_ground = center_bb.min_y + center_piece.ground_level_delta;
    let dy_move = bottom_y - old_ground;
    center_piece.pos.1 += dy_move;
    center_piece.bb = center_piece.bb.moved(0, dy_move, 0);

    if padding.bottom != 0 || padding.top != 0 {
        let min_y_pad = heights.gen_min_y() + padding.bottom;
        let max_y_pad = heights.gen_max_y() - padding.top;
        if center_piece.bb.min_y < min_y_pad || center_piece.bb.max_y > max_y_pad {
            return None;
        }
    }

    let center_y = bottom_y + local_anchor.1;
    let mut pieces = vec![center_piece];
    if max_depth <= 0 {
        return Some(((center_x, center_y, center_z), pieces));
    }

    let outer = BoundingBox::new(
        center_x - max_distance.horizontal,
        (center_y - max_distance.vertical).max(heights.gen_min_y() + padding.bottom),
        center_z - max_distance.horizontal,
        center_x + max_distance.horizontal,
        (center_y + max_distance.vertical).min(heights.gen_max_y() - padding.top),
        center_z + max_distance.horizontal,
    );
    // Keep free spaces in a Vec indexed by handle (avoids Rc<RefCell<...>> overhead)
    let mut spaces: Vec<FreeSpace> = vec![FreeSpace::new(outer, pieces[0].bb)];
    let mut queue: PriorityQueue<(usize, usize, i32)> = PriorityQueue::new();
    queue.push((0, 0, 0), 0);

    while let Some((piece_idx, ctx_space_idx, depth)) = queue.pop() {
        let source_elem = pieces[piece_idx].element.clone();
        let source_pos = pieces[piece_idx].pos;
        let source_rot = pieces[piece_idx].rotation;
        let source_proj = source_elem.projection();
        let source_rigid = source_proj == Projection::Rigid;
        let source_bb = pieces[piece_idx].bb;
        let source_box_y = source_bb.min_y;
        let mut source_space_idx: Option<usize> = None;

        'jigsaws: for src_jigsaw in source_elem.shuffled_jigsaws(source_pos, source_rot, rng) {
            let Some(src_ft) = FrontAndTop::of_jigsaw_state(src_jigsaw.state) else { continue };
            let src_dir = src_ft.front;
            let src_jpos = src_jigsaw.pos;
            let dst_jpos = src_dir.offset(src_jpos, 1);
            let src_local_y = src_jpos.1 - source_box_y;
            let mut src_base_height = i32::MIN;

            let pool_name = alias_lookup.lookup(&src_jigsaw.pool);
            let Some(target_pool) = pools.get(pool_name) else { continue };
            if target_pool.expanded.is_empty() && pool_name != "minecraft:empty" {
                continue;
            }
            let Some(fallback_pool) = pools.get(&target_pool.fallback) else { continue };

            let attach_inside = source_bb.is_inside(dst_jpos);
            let child_space_idx = if attach_inside {
                *source_space_idx.get_or_insert_with(|| {
                    let idx = spaces.len();
                    spaces.push(FreeSpace { outer: source_bb, occupied: Vec::new() });
                    idx
                })
            } else {
                ctx_space_idx
            };

            let mut candidates = Vec::new();
            if depth != max_depth {
                candidates.extend(target_pool.shuffled_elements(rng));
            }
            candidates.extend(fallback_pool.shuffled_elements(rng));
            let place_prio = src_jigsaw.placement_priority;

            for target_elem in candidates {
                if target_elem.is_empty() {
                    break;
                }
                for target_rot in Rotation::shuffled(rng) {
                    let target_jigsaws = target_elem.shuffled_jigsaws((0, 0, 0), target_rot, rng);
                    let hack_box = target_elem.bounding_box((0, 0, 0), target_rot);
                    let expand_to = if do_expansion_hack && hack_box.y_span() <= 16 {
                        target_jigsaws
                            .iter()
                            .map(|tj| {
                                let Some(tft) = FrontAndTop::of_jigsaw_state(tj.state) else { return 0 };
                                if !hack_box.is_inside(tft.front.offset(tj.pos, 1)) {
                                    return 0;
                                }
                                let cp_name = alias_lookup.lookup(&tj.pool);
                                let Some(cp) = pools.get(cp_name) else { return 0 };
                                let fb_max = pools.get(&cp.fallback).map_or(0, |p| p.max_size);
                                cp.max_size.max(fb_max)
                            })
                            .max()
                            .unwrap_or(0)
                    } else {
                        0
                    };

                    for dst_jigsaw in &target_jigsaws {
                        if !can_attach(&src_jigsaw, dst_jigsaw) {
                            continue;
                        }
                        let dst_local = dst_jigsaw.pos;
                        let raw_pos = sub_pos(dst_jpos, dst_local);
                        let raw_bb = target_elem.bounding_box(raw_pos, target_rot);
                        let raw_y = raw_bb.min_y;
                        let target_proj = target_elem.projection();
                        let target_rigid = target_proj == Projection::Rigid;
                        let dst_local_y = dst_local.1;
                        let delta_y = src_local_y - dst_local_y + src_dir.step().1;
                        let target_box_y = if source_rigid && target_rigid {
                            source_box_y + delta_y
                        } else {
                            if src_base_height == i32::MIN {
                                src_base_height = heights.first_free_height(src_jpos.0, src_jpos.2, HmKind::WorldSurfaceWg);
                            }
                            src_base_height - dst_local_y
                        };
                        let y_off = target_box_y - raw_y;
                        let mut target_bb = raw_bb.moved(0, y_off, 0);
                        let target_pos = (raw_pos.0, raw_pos.1 + y_off, raw_pos.2);
                        if expand_to > 0 {
                            let new_sz = (expand_to + 1).max(target_bb.max_y - target_bb.min_y);
                            target_bb.encapsulate_pos((target_bb.min_x, target_bb.min_y + new_sz, target_bb.min_z));
                        }
                        if spaces[child_space_idx].fits(target_bb) {
                            spaces[child_space_idx].subtract(target_bb);
                            let src_gld = pieces[piece_idx].ground_level_delta;
                            let dst_gld = if target_rigid { src_gld - delta_y } else { 1 };
                            let junction_y = if source_rigid {
                                source_box_y + src_local_y
                            } else if target_rigid {
                                target_box_y + dst_local_y
                            } else {
                                if src_base_height == i32::MIN {
                                    src_base_height =
                                        heights.first_free_height(src_jpos.0, src_jpos.2, HmKind::WorldSurfaceWg);
                                }
                                src_base_height + delta_y / 2
                            };
                            pieces[piece_idx].junctions.push(JigsawJunction {
                                source_x: dst_jpos.0,
                                source_ground_y: junction_y - src_local_y + src_gld,
                                source_z: dst_jpos.2,
                                delta_y,
                                dest_rigid: target_rigid,
                            });
                            let target_piece = PoolPiece {
                                element: target_elem.clone(),
                                pos: target_pos,
                                ground_level_delta: dst_gld,
                                rotation: target_rot,
                                bb: target_bb,
                                liquid_settings,
                                junctions: vec![JigsawJunction {
                                    source_x: src_jpos.0,
                                    source_ground_y: junction_y - dst_local_y + dst_gld,
                                    source_z: src_jpos.2,
                                    delta_y: -delta_y,
                                    dest_rigid: source_rigid,
                                }],
                            };
                            let new_idx = pieces.len();
                            pieces.push(target_piece);
                            if depth + 1 <= max_depth {
                                queue.push((new_idx, child_space_idx, depth + 1), place_prio);
                            }
                            continue 'jigsaws;
                        }
                    }
                }
            }
        }
    }

    Some(((center_x, center_y, center_z), pieces))
}

/// Convenience helper for live Jigsaw Block & `/place jigsaw` (`JigsawPlacement.generateJigsaw`).
pub fn generate_jigsaw_live(
    world: &mut dyn StructureAccess,
    heights: &dyn HeightProvider,
    pool_id: &str,
    target: &str,
    max_depth: i32,
    pos: Pos,
    keep_jigsaws: bool,
    rng: &mut impl Rng,
) -> bool {
    let Some((_, pieces)) = add_pieces(
        heights,
        pool_id,
        Some(target),
        max_depth,
        pos,
        false,
        None,
        MaxDistance { horizontal: 128, vertical: 128 },
        &PoolAliasLookup::default(),
        DimensionPadding::default(),
        LiquidSettings::ApplyWaterlogging,
        rng,
    ) else {
        return false;
    };
    let inf = BoundingBox::infinite();
    for piece in &pieces {
        piece.element.place(world, piece.pos, pos, piece.rotation, inf, rng, piece.liquid_settings, keep_jigsaws);
    }
    true
}
