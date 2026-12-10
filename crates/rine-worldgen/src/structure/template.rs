//! Vanilla 26.3 `StructureTemplate.placeInWorld`, `StructurePlaceSettings`,
//! and all `StructureProcessor` / `RuleTest` / `PosRuleTest` / `RuleBlockEntityModifier` types.
//!
//! Uses `rine_data` global `u16` block state IDs and a narrow `StructureAccess` trait so the exact
//! same engine drives both `rine-worldgen` chunk generation and `rine-server` Structure Blocks / `/place`.

use std::sync::{Arc, OnceLock};

use ahash::{AHashMap, AHashSet};
use rine_data::blocks::flag;
use rine_protocol::nbt::Tag;
use serde_json::Value;

use crate::feature::heightmap::Kind as HmKind;
use crate::mth::get_seed;
use crate::random::{Legacy, Rng};

use super::bundle::{self, StructureTemplate, TemplateBlock, TemplateEntity, TemplatePalette};
use super::geom::{
    add_pos, template_bounding_box, transform_pos, transform_vec3, Axis, BoundingBox, Dir, Mirror, Pos, Rotation,
};

/// Narrow world view for placing structures/templates in either worldgen (`Region`) or live server (`World`).
/// All block states are global `rine_data::Blocks` state IDs (`u16`).
pub trait StructureAccess {
    fn world_seed(&self) -> i64;
    fn min_y(&self) -> i32;
    fn max_y(&self) -> i32;
    fn get_block(&self, pos: Pos) -> u16;
    fn set_block(&mut self, pos: Pos, state: u16) -> bool;
    fn set_block_entity(&mut self, pos: Pos, nbt: Tag);
    fn add_entity(&mut self, pos: (f64, f64, f64), nbt: Tag);
    /// Heightmap Y (one above highest matching block, matching vanilla `LevelReader.getHeight`).
    fn height_at(&self, kind: HmKind, x: i32, z: i32) -> i32;
    /// True if this is a live `ServerLevel` (affects `GravityProcessor` WG->final heightmap mapping).
    fn is_live_level(&self) -> bool {
        false
    }
    /// Optional block entity lookup for `StructureTemplate::fill_from_world`.
    fn get_block_entity(&self, _pos: Pos) -> Option<Tag> {
        None
    }
    /// Optional scheduled fluid/block tick during placement.
    fn schedule_tick(&mut self, _pos: Pos, _state: u16) {}
    /// Sea level of the dimension (defaults to Overworld 63).
    fn sea_level(&self) -> i32 {
        63
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LiquidSettings {
    #[default]
    ApplyWaterlogging,
    IgnoreWaterlogging,
}

#[derive(Clone, Debug)]
pub struct StructurePlaceSettings {
    pub mirror: Mirror,
    pub rotation: Rotation,
    pub pivot: Pos,
    pub ignore_entities: bool,
    pub bounding_box: Option<BoundingBox>,
    pub liquid_settings: LiquidSettings,
    pub known_shape: bool,
    pub finalize_entities: bool,
    pub keep_jigsaws: bool,
    pub palette_index: Option<usize>,
    pub processors: Vec<StructureProcessor>,
    /// Optional explicit seed override (used by Structure Blocks & `/place template`).
    pub explicit_seed: Option<i64>,
}

impl Default for StructurePlaceSettings {
    fn default() -> Self {
        Self {
            mirror: Mirror::None,
            rotation: Rotation::None,
            pivot: (0, 0, 0),
            ignore_entities: false,
            bounding_box: None,
            liquid_settings: LiquidSettings::ApplyWaterlogging,
            known_shape: false,
            finalize_entities: false,
            keep_jigsaws: false,
            palette_index: None,
            processors: Vec::new(),
            explicit_seed: None,
        }
    }
}

impl StructurePlaceSettings {
    pub fn with_rotation(mut self, rot: Rotation) -> Self {
        self.rotation = rot;
        self
    }
    pub fn with_mirror(mut self, mirror: Mirror) -> Self {
        self.mirror = mirror;
        self
    }
    pub fn with_pivot(mut self, pivot: Pos) -> Self {
        self.pivot = pivot;
        self
    }
    pub fn with_bounding_box(mut self, bb: BoundingBox) -> Self {
        self.bounding_box = Some(bb);
        self
    }
    pub fn with_liquid_settings(mut self, ls: LiquidSettings) -> Self {
        self.liquid_settings = ls;
        self
    }
    pub fn with_ignore_entities(mut self, v: bool) -> Self {
        self.ignore_entities = v;
        self
    }
    pub fn with_known_shape(mut self, v: bool) -> Self {
        self.known_shape = v;
        self
    }
    pub fn with_finalize_entities(mut self, v: bool) -> Self {
        self.finalize_entities = v;
        self
    }
    pub fn add_processor(mut self, p: StructureProcessor) -> Self {
        self.processors.push(p);
        self
    }
    pub fn add_processors(mut self, ps: &[StructureProcessor]) -> Self {
        self.processors.extend_from_slice(ps);
        self
    }
    #[inline]
    pub fn rng_for(&self, pos: Pos) -> Legacy {
        match self.explicit_seed {
            Some(s) => Legacy::new(s),
            None => Legacy::new(get_seed(pos.0, pos.1, pos.2)),
        }
    }
    #[inline]
    pub fn should_apply_waterlogging(&self) -> bool {
        self.liquid_settings == LiquidSettings::ApplyWaterlogging
    }
}

/// Fast sorted set of `rine_data` block IDs (`u16`).
#[derive(Clone, Debug)]
pub struct BlockSet(pub Arc<[u16]>);

impl BlockSet {
    pub fn from_ids(mut ids: Vec<u16>) -> Self {
        ids.sort_unstable();
        ids.dedup();
        Self(Arc::from(ids))
    }

    pub fn from_tag(tag: &str) -> Self {
        Self::from_ids(bundle::meta().block_tag_ids(tag))
    }

    #[inline]
    pub fn contains_block(&self, block_id: u16) -> bool {
        self.0.binary_search(&block_id).is_ok()
    }

    #[inline]
    pub fn contains_state(&self, state: u16) -> bool {
        let blk = rine_data::get().blocks.state(state).block;
        self.contains_block(blk)
    }
}

#[derive(Clone, Debug)]
pub enum RuleTest {
    AlwaysTrue,
    BlockMatch(u16),
    BlockStateMatch(u16),
    TagMatch(BlockSet),
    RandomBlockMatch { block: u16, probability: f32 },
    RandomBlockStateMatch { state: u16, probability: f32 },
    AllOf(Vec<RuleTest>),
    AnyOf(Vec<RuleTest>),
    /// `NotRuleTest` (`minecraft:not`): negates inner rule test.
    Not(Box<RuleTest>),
}

impl RuleTest {
    #[inline]
    pub fn test(&self, state: u16, rng: &mut Legacy) -> bool {
        let b = &rine_data::get().blocks;
        match self {
            RuleTest::AlwaysTrue => true,
            RuleTest::BlockMatch(blk) => b.state(state).block == *blk,
            RuleTest::BlockStateMatch(st) => state == *st,
            RuleTest::TagMatch(set) => set.contains_block(b.state(state).block),
            RuleTest::RandomBlockMatch { block, probability } => {
                b.state(state).block == *block && rng.next_float() < *probability
            }
            RuleTest::RandomBlockStateMatch { state: st, probability } => {
                state == *st && rng.next_float() < *probability
            }
            RuleTest::AllOf(list) => list.iter().all(|t| t.test(state, rng)),
            RuleTest::AnyOf(list) => list.iter().any(|t| t.test(state, rng)),
            RuleTest::Not(inner) => !inner.test(state, rng),
        }
    }
}

#[derive(Clone, Debug)]
pub enum PosRuleTest {
    AlwaysTrue,
    LinearPos { min_chance: f32, max_chance: f32, min_dist: i32, max_dist: i32 },
    AxisAlignedLinearPos { min_chance: f32, max_chance: f32, min_dist: i32, max_dist: i32, axis: Axis },
    HeightMatch { min_y: i32, max_y: i32 },
}

impl PosRuleTest {
    #[inline]
    pub fn test(&self, _in_tpl: Pos, world: Pos, reference: Pos, rng: &mut Legacy) -> bool {
        match self {
            PosRuleTest::AlwaysTrue => true,
            PosRuleTest::LinearPos { min_chance, max_chance, min_dist, max_dist } => {
                let dx = (world.0 - reference.0) as f64;
                let dy = (world.1 - reference.1) as f64;
                let dz = (world.2 - reference.2) as f64;
                let dist = (dx * dx + dy * dy + dz * dz).sqrt() as i32;
                let t = inverse_lerp(dist as f32, *min_dist as f32, *max_dist as f32);
                rng.next_float() <= clamped_lerp(t, *min_chance, *max_chance)
            }
            PosRuleTest::AxisAlignedLinearPos { min_chance, max_chance, min_dist, max_dist, axis } => {
                let dist = match axis {
                    Axis::X => (world.0 - reference.0).abs(),
                    Axis::Y => (world.1 - reference.1).abs(),
                    Axis::Z => (world.2 - reference.2).abs(),
                };
                let t = inverse_lerp(dist as f32, *min_dist as f32, *max_dist as f32);
                rng.next_float() <= clamped_lerp(t, *min_chance, *max_chance)
            }
            PosRuleTest::HeightMatch { min_y, max_y } => world.1 >= *min_y && world.1 <= *max_y,
        }
    }
}

#[inline]
fn inverse_lerp(v: f32, min: f32, max: f32) -> f32 {
    if (max - min).abs() < f32::EPSILON {
        0.0
    } else {
        (v - min) / (max - min)
    }
}

#[inline]
fn clamped_lerp(t: f32, a: f32, b: f32) -> f32 {
    if t < 0.0 {
        a
    } else if t > 1.0 {
        b
    } else {
        a + t * (b - a)
    }
}

#[derive(Clone, Debug)]
pub enum BlockEntityModifier {
    Passthrough,
    Clear,
    AppendStatic(Arc<Tag>),
    AppendLoot(String),
}

impl BlockEntityModifier {
    pub fn apply(&self, rng: &mut Legacy, existing: Option<Tag>) -> Option<Tag> {
        match self {
            BlockEntityModifier::Passthrough => existing,
            BlockEntityModifier::Clear => None,
            BlockEntityModifier::AppendStatic(extra) => {
                let mut out = existing.unwrap_or_else(Tag::compound);
                if let Tag::Compound(fields) = extra.as_ref() {
                    for (k, v) in fields {
                        out.put(k, v.clone());
                    }
                }
                Some(out)
            }
            BlockEntityModifier::AppendLoot(table) => {
                let mut out = existing.unwrap_or_else(Tag::compound);
                out.put("LootTable", Tag::String(table.clone()));
                let seed = rng.next_long();
                if seed != 0 {
                    out.put("LootTableSeed", Tag::Long(seed));
                }
                Some(out)
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProcessorRule {
    pub input: RuleTest,
    pub location: RuleTest,
    pub position: PosRuleTest,
    pub output_state: u16,
    pub be_modifier: BlockEntityModifier,
}

#[derive(Clone, Copy, Debug)]
pub enum IntRange {
    Constant(i32),
    Uniform(i32, i32),
}

impl IntRange {
    pub fn max_inclusive(self) -> i32 {
        match self {
            IntRange::Constant(v) => v,
            IntRange::Uniform(_, hi) => hi,
        }
    }
    pub fn sample(self, rng: &mut impl Rng) -> i32 {
        match self {
            IntRange::Constant(v) => v,
            IntRange::Uniform(lo, hi) => lo + rng.next_int_bound((hi - lo + 1).max(1)),
        }
    }
}

#[derive(Clone, Debug)]
pub enum StructureProcessor {
    BlockIgnore(BlockSet),
    BlockRot { rottable: Option<BlockSet>, integrity: f32 },
    BlockAge { mossiness: f32 },
    BlackstoneReplace,
    Gravity { heightmap: HmKind, offset: i32 },
    JigsawReplacement,
    LavaSubmerged,
    ProtectedBlocks(BlockSet),
    Rule(Arc<[ProcessorRule]>),
    Capped { delegate: Box<StructureProcessor>, limit: IntRange },
}

impl StructureProcessor {
    pub fn evaluates_entire_piece(&self) -> bool {
        matches!(self, StructureProcessor::Capped { .. })
    }

    pub fn ignore_structure_blocks() -> Self {
        let b = &rine_data::init().blocks;
        let ids = ["minecraft:structure_block", "minecraft:structure_void"]
            .into_iter()
            .filter_map(|n| b.block(n).map(|bi| bi.id as u16))
            .collect();
        StructureProcessor::BlockIgnore(BlockSet::from_ids(ids))
    }

    pub fn ignore_structure_and_air() -> Self {
        let b = &rine_data::init().blocks;
        let ids = ["minecraft:structure_block", "minecraft:structure_void", "minecraft:air"]
            .into_iter()
            .filter_map(|n| b.block(n).map(|bi| bi.id as u16))
            .collect();
        StructureProcessor::BlockIgnore(BlockSet::from_ids(ids))
    }

    pub fn ignore_air() -> Self {
        let b = &rine_data::init().blocks;
        let ids = ["minecraft:air"].into_iter().filter_map(|n| b.block(n).map(|bi| bi.id as u16)).collect();
        StructureProcessor::BlockIgnore(BlockSet::from_ids(ids))
    }
}

#[derive(Clone, Debug)]
struct WorkingBlock {
    pos: Pos,
    state: u16,
    nbt: Option<Tag>,
}

impl PartialEq for WorkingBlock {
    fn eq(&self, other: &Self) -> bool {
        self.pos == other.pos && self.state == other.state && self.nbt == other.nbt
    }
}

struct CommonIds {
    barrier: u16,
    jigsaw_blk: u16,
    structure_void_blk: u16,
    lava: u16,
    lava_blk: u16,
    stone_bricks_blk: u16,
    stone_blk: u16,
    chiseled_stone_bricks_blk: u16,
    obsidian_blk: u16,
    cracked_stone_bricks: u16,
    mossy_stone_bricks: u16,
    crying_obsidian: u16,
    stone_slab: u16,
    stone_brick_slab: u16,
    mossy_stone_brick_slab_blk: u32,
    mossy_stone_brick_stairs_blk: u32,
    stone_brick_stairs_blk: u32,
    mossy_stone_brick_wall_blk: u32,
    stairs_tag: BlockSet,
    slabs_tag: BlockSet,
    walls_tag: BlockSet,
    blackstone_map: AHashMap<u16, u32>,
    randomizable_bes: AHashSet<&'static str>,
}

fn common_ids() -> &'static CommonIds {
    static IDS: OnceLock<CommonIds> = OnceLock::new();
    IDS.get_or_init(|| {
        let d = rine_data::init();
        let b = &d.blocks;
        let blk = |n: &str| b.block(n).map_or(u16::MAX, |bi| bi.id as u16);
        let blk32 = |n: &str| b.block(n).map_or(u32::MAX, |bi| bi.id);
        let dft = |n: &str| b.block(n).map_or(0, |bi| bi.default_state as u16);
        let mut bm = AHashMap::new();
        for (src, dst) in [
            ("minecraft:cobblestone", "minecraft:blackstone"),
            ("minecraft:mossy_cobblestone", "minecraft:blackstone"),
            ("minecraft:stone", "minecraft:polished_blackstone"),
            ("minecraft:stone_bricks", "minecraft:polished_blackstone_bricks"),
            ("minecraft:mossy_stone_bricks", "minecraft:polished_blackstone_bricks"),
            ("minecraft:cobblestone_stairs", "minecraft:blackstone_stairs"),
            ("minecraft:mossy_cobblestone_stairs", "minecraft:blackstone_stairs"),
            ("minecraft:stone_stairs", "minecraft:polished_blackstone_stairs"),
            ("minecraft:stone_brick_stairs", "minecraft:polished_blackstone_brick_stairs"),
            ("minecraft:mossy_stone_brick_stairs", "minecraft:polished_blackstone_brick_stairs"),
            ("minecraft:cobblestone_slab", "minecraft:blackstone_slab"),
            ("minecraft:mossy_cobblestone_slab", "minecraft:blackstone_slab"),
            ("minecraft:smooth_stone_slab", "minecraft:polished_blackstone_slab"),
            ("minecraft:stone_slab", "minecraft:polished_blackstone_slab"),
            ("minecraft:stone_brick_slab", "minecraft:polished_blackstone_brick_slab"),
            ("minecraft:mossy_stone_brick_slab", "minecraft:polished_blackstone_brick_slab"),
            ("minecraft:stone_brick_wall", "minecraft:polished_blackstone_brick_wall"),
            ("minecraft:mossy_stone_brick_wall", "minecraft:polished_blackstone_brick_wall"),
            ("minecraft:cobblestone_wall", "minecraft:blackstone_wall"),
            ("minecraft:mossy_cobblestone_wall", "minecraft:blackstone_wall"),
            ("minecraft:chiseled_stone_bricks", "minecraft:chiseled_polished_blackstone"),
            ("minecraft:cracked_stone_bricks", "minecraft:cracked_polished_blackstone_bricks"),
            ("minecraft:iron_bars", "minecraft:iron_chain"),
        ] {
            let s = blk(src);
            let t = blk32(dst);
            if s != u16::MAX && t != u32::MAX {
                bm.insert(s, t);
            }
        }
        let mut rbes = AHashSet::new();
        for k in [
            "minecraft:chest",
            "minecraft:trapped_chest",
            "minecraft:barrel",
            "minecraft:dispenser",
            "minecraft:dropper",
            "minecraft:hopper",
            "minecraft:shulker_box",
            "minecraft:decorated_pot",
            "minecraft:brushable_block",
        ] {
            rbes.insert(k);
        }
        CommonIds {
            barrier: dft("minecraft:barrier"),
            jigsaw_blk: blk("minecraft:jigsaw"),
            structure_void_blk: blk("minecraft:structure_void"),
            lava: dft("minecraft:lava"),
            lava_blk: blk("minecraft:lava"),
            stone_bricks_blk: blk("minecraft:stone_bricks"),
            stone_blk: blk("minecraft:stone"),
            chiseled_stone_bricks_blk: blk("minecraft:chiseled_stone_bricks"),
            obsidian_blk: blk("minecraft:obsidian"),
            cracked_stone_bricks: dft("minecraft:cracked_stone_bricks"),
            mossy_stone_bricks: dft("minecraft:mossy_stone_bricks"),
            crying_obsidian: dft("minecraft:crying_obsidian"),
            stone_slab: dft("minecraft:stone_slab"),
            stone_brick_slab: dft("minecraft:stone_brick_slab"),
            mossy_stone_brick_slab_blk: blk32("minecraft:mossy_stone_brick_slab"),
            mossy_stone_brick_stairs_blk: blk32("minecraft:mossy_stone_brick_stairs"),
            stone_brick_stairs_blk: blk32("minecraft:stone_brick_stairs"),
            mossy_stone_brick_wall_blk: blk32("minecraft:mossy_stone_brick_wall"),
            stairs_tag: BlockSet::from_tag("minecraft:stairs"),
            slabs_tag: BlockSet::from_tag("minecraft:slabs"),
            walls_tag: BlockSet::from_tag("minecraft:walls"),
            blackstone_map: bm,
            randomizable_bes: rbes,
        }
    })
}

fn copy_props(dst_block: u32, src_state: u16) -> u16 {
    let b = &rine_data::get().blocks;
    let Some(dst_info) = b.blocks.get(dst_block as usize) else {
        return src_state;
    };
    let mut out = dst_info.default_state as u16;
    let src_info = b.block_of(src_state);
    for p in &src_info.props {
        if let Some(val) = b.get_prop(src_state, &p.name) {
            if let Some(next) = b.with_prop(out, &p.name, val) {
                out = next;
            }
        }
    }
    out
}

fn random_facing_stairs(rng: &mut Legacy, block_id: u32) -> u16 {
    let b = &rine_data::get().blocks;
    let mut st = b.blocks[block_id as usize].default_state as u16;
    let dir = Dir::random_horizontal(rng);
    let half = if rng.next_int_bound(2) == 0 { "top" } else { "bottom" };
    if let Some(s) = b.with_prop(st, "facing", dir.as_name()) {
        st = s;
    }
    if let Some(s) = b.with_prop(st, "half", half) {
        st = s;
    }
    st
}

fn process_block(
    proc: &StructureProcessor,
    world: &dyn StructureAccess,
    _target_pos: Pos,
    ref_pos: Pos,
    rel_pos: Pos,
    info: WorkingBlock,
    settings: &StructurePlaceSettings,
) -> Option<WorkingBlock> {
    let b = &rine_data::get().blocks;
    let ids = common_ids();
    match proc {
        StructureProcessor::BlockIgnore(set) => {
            if set.contains_block(b.state(info.state).block) {
                None
            } else {
                Some(info)
            }
        }
        StructureProcessor::BlockRot { rottable, integrity } => {
            let mut rng = settings.rng_for(info.pos);
            let applicable = rottable.as_ref().is_none_or(|s| s.contains_block(b.state(info.state).block));
            if applicable && !(rng.next_float() <= *integrity) {
                None
            } else {
                Some(info)
            }
        }
        StructureProcessor::ProtectedBlocks(set) => {
            let existing = world.get_block(info.pos);
            if set.contains_block(b.state(existing).block) {
                None
            } else {
                Some(info)
            }
        }
        StructureProcessor::JigsawReplacement => {
            if b.state(info.state).block != ids.jigsaw_blk || settings.keep_jigsaws {
                return Some(info);
            }
            let Some(nbt) = &info.nbt else {
                return Some(info);
            };
            let final_str = match nbt.get("final_state") {
                Some(Tag::String(s)) => s.as_str(),
                _ => "minecraft:air",
            };
            let Some(parsed) = b.parse_state(final_str) else {
                return None;
            };
            if b.state(parsed).block == ids.structure_void_blk {
                None
            } else {
                Some(WorkingBlock { pos: info.pos, state: parsed, nbt: None })
            }
        }
        StructureProcessor::Gravity { heightmap, offset } => {
            let hm = if world.is_live_level() {
                match heightmap {
                    HmKind::WorldSurfaceWg => HmKind::WorldSurface,
                    HmKind::OceanFloorWg => HmKind::OceanFloor,
                    other => *other,
                }
            } else {
                *heightmap
            };
            let h = world.height_at(hm, info.pos.0, info.pos.2) + *offset;
            Some(WorkingBlock { pos: (info.pos.0, h + rel_pos.1, info.pos.2), state: info.state, nbt: info.nbt })
        }
        StructureProcessor::LavaSubmerged => {
            let was_lava = b.state(world.get_block(info.pos)).block == ids.lava_blk;
            if was_lava && !b.has(info.state, flag::FULL_CUBE) {
                Some(WorkingBlock { pos: info.pos, state: ids.lava, nbt: info.nbt })
            } else {
                Some(info)
            }
        }
        StructureProcessor::BlackstoneReplace => {
            let src_blk = b.state(info.state).block;
            let Some(&dst_blk) = ids.blackstone_map.get(&src_blk) else {
                return Some(info);
            };
            let mut new_st = b.blocks[dst_blk as usize].default_state as u16;
            for prop in ["facing", "half", "type"] {
                if let Some(v) = b.get_prop(info.state, prop) {
                    if let Some(next) = b.with_prop(new_st, prop, v) {
                        new_st = next;
                    }
                }
            }
            Some(WorkingBlock { pos: info.pos, state: new_st, nbt: info.nbt })
        }
        StructureProcessor::BlockAge { mossiness } => {
            let mut rng = settings.rng_for(info.pos);
            let blk = b.state(info.state).block;
            let new_st = if blk == ids.stone_bricks_blk || blk == ids.stone_blk || blk == ids.chiseled_stone_bricks_blk
            {
                if rng.next_float() < 0.5 {
                    let non_mossy = [ids.cracked_stone_bricks, random_facing_stairs(&mut rng, ids.stone_brick_stairs_blk)];
                    let mossy = [ids.mossy_stone_bricks, random_facing_stairs(&mut rng, ids.mossy_stone_brick_stairs_blk)];
                    let pick = if rng.next_float() < *mossiness { &mossy } else { &non_mossy };
                    Some(pick[rng.next_int_bound(2) as usize])
                } else {
                    None
                }
            } else if ids.stairs_tag.contains_block(blk) {
                if rng.next_float() < 0.5 {
                    let non_mossy = [ids.stone_slab, ids.stone_brick_slab];
                    let mossy = [
                        copy_props(ids.mossy_stone_brick_stairs_blk, info.state),
                        b.blocks[ids.mossy_stone_brick_slab_blk as usize].default_state as u16,
                    ];
                    let pick = if rng.next_float() < *mossiness { &mossy } else { &non_mossy };
                    Some(pick[rng.next_int_bound(2) as usize])
                } else {
                    None
                }
            } else if ids.slabs_tag.contains_block(blk) {
                (rng.next_float() < *mossiness).then(|| copy_props(ids.mossy_stone_brick_slab_blk, info.state))
            } else if ids.walls_tag.contains_block(blk) {
                (rng.next_float() < *mossiness).then(|| copy_props(ids.mossy_stone_brick_wall_blk, info.state))
            } else if blk == ids.obsidian_blk {
                (rng.next_float() < 0.15).then_some(ids.crying_obsidian)
            } else {
                None
            };
            match new_st {
                Some(st) => Some(WorkingBlock { pos: info.pos, state: st, nbt: info.nbt }),
                None => Some(info),
            }
        }
        StructureProcessor::Rule(rules) => {
            let mut rng = Legacy::new(get_seed(info.pos.0, info.pos.1, info.pos.2));
            let world_state = world.get_block(info.pos);
            for r in rules.iter() {
                if r.input.test(info.state, &mut rng)
                    && r.location.test(world_state, &mut rng)
                    && r.position.test(rel_pos, info.pos, ref_pos, &mut rng)
                {
                    let nbt = r.be_modifier.apply(&mut rng, info.nbt);
                    return Some(WorkingBlock { pos: info.pos, state: r.output_state, nbt });
                }
            }
            Some(info)
        }
        StructureProcessor::Capped { .. } => Some(info),
    }
}

/// Vanilla `StructureTemplate.placeInWorld`.
pub fn place_template(
    tpl: &StructureTemplate,
    world: &mut dyn StructureAccess,
    pos: Pos,
    ref_pos: Pos,
    settings: &StructurePlaceSettings,
    rng: &mut impl Rng,
) -> bool {
    if tpl.palettes.is_empty() {
        return false;
    }
    let pal_idx = match settings.palette_index {
        Some(i) if i < tpl.palettes.len() => i,
        _ => {
            let mut prng = settings.rng_for(pos);
            prng.next_int_bound(tpl.palettes.len() as i32) as usize
        }
    };
    let palette = &tpl.palettes[pal_idx];
    if (palette.blocks.is_empty() && (settings.ignore_entities || tpl.entities.is_empty()))
        || tpl.size.0 < 1
        || tpl.size.1 < 1
        || tpl.size.2 < 1
    {
        return false;
    }

    let bb = settings.bounding_box;
    let process_only_in_chunk = !settings.processors.iter().any(|p| p.evaluates_entire_piece());

    let mut originals: Vec<&TemplateBlock> = Vec::with_capacity(palette.blocks.len());
    let mut processed: Vec<WorkingBlock> = Vec::with_capacity(palette.blocks.len());

    for blk in &palette.blocks {
        let wpos = add_pos(transform_pos(blk.pos, settings.mirror, settings.rotation, settings.pivot), pos);
        if !process_only_in_chunk || bb.is_none_or(|b| b.is_inside(wpos)) {
            let mut cur = Some(WorkingBlock {
                pos: wpos,
                state: blk.state,
                nbt: blk.nbt.as_ref().map(|t| (**t).clone()),
            });
            for proc in &settings.processors {
                let Some(w) = cur else { break };
                cur = process_block(proc, world, pos, ref_pos, blk.pos, w, settings);
            }
            if let Some(w) = cur {
                originals.push(blk);
                processed.push(w);
            }
        }
    }

    // `finalizeProcessing` (CappedProcessor)
    for proc in &settings.processors {
        if let StructureProcessor::Capped { delegate, limit } = proc {
            if limit.max_inclusive() != 0 && !processed.is_empty() {
                let mut cap_rng = Legacy::new(world.world_seed()).fork_positional().at(pos.0, pos.1, pos.2);
                let max_replace = (limit.sample(&mut cap_rng) as usize).min(processed.len());
                if max_replace > 0 {
                    let mut indices: Vec<usize> = (0..processed.len()).collect();
                    // Vanilla Util.toShuffledList Fisher-Yates
                    for i in (2..=indices.len()).rev() {
                        let j = cap_rng.next_int_bound(i as i32) as usize;
                        indices.swap(i - 1, j);
                    }
                    let mut replaced = 0usize;
                    for idx in indices {
                        if replaced >= max_replace {
                            break;
                        }
                        let orig = originals[idx];
                        let cur = processed[idx].clone();
                        if let Some(altered) = process_block(delegate, world, pos, ref_pos, orig.pos, cur.clone(), settings)
                        {
                            if altered != cur {
                                processed[idx] = altered;
                                replaced += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    let blocks = &rine_data::get().blocks;
    let ids = common_ids();
    let apply_water = settings.should_apply_waterlogging();
    let track_edges = !settings.known_shape;
    let mut to_fill: Vec<Pos> = Vec::new();
    let mut locked_fluids: AHashSet<Pos> = AHashSet::new();
    let mut placed_set: AHashSet<Pos> = if track_edges {
        AHashSet::with_capacity(processed.len())
    } else {
        AHashSet::new()
    };

    for mut info in processed {
        let bpos = info.pos;
        if let Some(b) = bb {
            if !b.is_inside(bpos) {
                continue;
            }
        }
        let prev_water_source = if apply_water {
            let old = world.get_block(bpos);
            blocks.has(old, flag::WATER) && blocks.has(old, flag::FLUID_SOURCE)
        } else {
            false
        };
        let mut st = info.state;
        if settings.mirror != Mirror::None {
            st = blocks.mirror_state(st, settings.mirror.as_u8());
        }
        if settings.rotation != Rotation::None {
            st = blocks.rotate_state(st, settings.rotation.as_u8());
        }
        if info.nbt.is_some() {
            world.set_block(bpos, ids.barrier);
        }
        if !world.set_block(bpos, st) {
            continue;
        }
        if track_edges {
            placed_set.insert(bpos);
        }
        if let Some(mut nbt) = info.nbt.take() {
            if let Some(Tag::String(id)) = nbt.get("id") {
                if ids.randomizable_bes.contains(id.as_str()) {
                    if nbt.get("LootTable").is_some() {
                        nbt.put("LootTableSeed", Tag::Long(rng.next_long()));
                    }
                }
            }
            world.set_block_entity(bpos, nbt);
        }
        if apply_water {
            let is_src = blocks.has(st, flag::WATER | flag::LAVA) && blocks.has(st, flag::FLUID_SOURCE);
            if is_src {
                locked_fluids.insert(bpos);
            } else if let Some(wet) = waterlogged_state(blocks, st) {
                if prev_water_source {
                    world.set_block(bpos, wet);
                } else {
                    to_fill.push(bpos);
                }
            }
        }
    }

    // Waterlogging propagation loop matching `StructureTemplate.placeInWorld`
    if apply_water && !to_fill.is_empty() {
        const DIRS: [Dir; 5] = [Dir::Up, Dir::North, Dir::East, Dir::South, Dir::West];
        loop {
            let before = to_fill.len();
            to_fill.retain(|&p| {
                let st = world.get_block(p);
                let Some(wet) = waterlogged_state(blocks, st) else {
                    return false;
                };
                let mut found = false;
                for d in DIRS {
                    let np = d.offset(p, 1);
                    if !locked_fluids.contains(&np) {
                        let ns = world.get_block(np);
                        if blocks.has(ns, flag::WATER) && blocks.has(ns, flag::FLUID_SOURCE) {
                            found = true;
                            break;
                        }
                    }
                }
                if found {
                    world.set_block(p, wet);
                    false
                } else {
                    true
                }
            });
            if to_fill.len() == before {
                break;
            }
        }
    }

    if track_edges && !placed_set.is_empty() {
        update_stair_shapes_at_edge(blocks, world, &placed_set, bb);
    }

    if !settings.ignore_entities {
        place_entities(tpl, world, pos, settings.mirror, settings.rotation, settings.pivot, bb);
    }

    true
}

/// Vanilla `StructureTemplate.updateShapeAtEdge` for stairs (`StairBlock.updateShape`).
fn update_stair_shapes_at_edge(
    blocks: &rine_data::blocks::Blocks,
    world: &mut dyn StructureAccess,
    placed_set: &AHashSet<Pos>,
    bb: Option<BoundingBox>,
) {
    const HORIZ: [Dir; 4] = [Dir::North, Dir::South, Dir::West, Dir::East];
    for &p in placed_set {
        for d in HORIZ {
            let np = d.offset(p, 1);
            if placed_set.contains(&np) {
                continue;
            }
            let st = world.get_block(p);
            if let Some(new_st) = updated_stair_state(blocks, world, p, st) {
                if new_st != st {
                    world.set_block(p, new_st);
                }
            }
            if bb.is_none_or(|b| b.is_inside(np)) {
                let nst = world.get_block(np);
                if let Some(new_nst) = updated_stair_state(blocks, world, np, nst) {
                    if new_nst != nst {
                        world.set_block(np, new_nst);
                    }
                }
            }
        }
    }
}

#[inline]
fn stair_props<'a>(blocks: &'a rine_data::blocks::Blocks, state: u16) -> Option<(Dir, &'a str)> {
    let _shape = blocks.get_prop(state, "shape")?;
    let half = blocks.get_prop(state, "half")?;
    let facing = match blocks.get_prop(state, "facing")? {
        "north" => Dir::North,
        "south" => Dir::South,
        "east" => Dir::East,
        "west" => Dir::West,
        _ => return None,
    };
    Some((facing, half))
}

#[inline]
fn dir_ccw(d: Dir) -> Dir {
    match d {
        Dir::North => Dir::West,
        Dir::West => Dir::South,
        Dir::South => Dir::East,
        Dir::East => Dir::North,
        other => other,
    }
}

#[inline]
fn same_axis_xz(a: Dir, b: Dir) -> bool {
    matches!(
        (a, b),
        (Dir::North | Dir::South, Dir::North | Dir::South)
            | (Dir::East | Dir::West, Dir::East | Dir::West)
    )
}

#[inline]
fn stair_can_take_shape(
    blocks: &rine_data::blocks::Blocks,
    world: &dyn StructureAccess,
    pos: Pos,
    facing: Dir,
    half: &str,
    neighbour: Dir,
) -> bool {
    let nst = world.get_block(neighbour.offset(pos, 1));
    match stair_props(blocks, nst) {
        Some((nf, nh)) => nf != facing || nh != half,
        None => true,
    }
}

/// Vanilla `StairBlock.getStairsShape`.
fn updated_stair_state(
    blocks: &rine_data::blocks::Blocks,
    world: &dyn StructureAccess,
    pos: Pos,
    state: u16,
) -> Option<u16> {
    let (facing, half) = stair_props(blocks, state)?;
    let behind_st = world.get_block(facing.offset(pos, 1));
    if let Some((bf, bh)) = stair_props(blocks, behind_st) {
        if bh == half && !same_axis_xz(bf, facing) && stair_can_take_shape(blocks, world, pos, facing, half, bf.opposite()) {
            let shape = if bf == dir_ccw(facing) { "outer_left" } else { "outer_right" };
            return blocks.with_prop(state, "shape", shape);
        }
    }
    let front_st = world.get_block(facing.opposite().offset(pos, 1));
    if let Some((ff, fh)) = stair_props(blocks, front_st) {
        if fh == half && !same_axis_xz(ff, facing) && stair_can_take_shape(blocks, world, pos, facing, half, ff) {
            let shape = if ff == dir_ccw(facing) { "inner_left" } else { "inner_right" };
            return blocks.with_prop(state, "shape", shape);
        }
    }
    blocks.with_prop(state, "shape", "straight")
}

#[inline]
fn waterlogged_state(blocks: &rine_data::blocks::Blocks, state: u16) -> Option<u16> {
    if blocks.get_prop(state, "waterlogged") == Some("false") {
        // Double slabs cannot be waterlogged
        if blocks.get_prop(state, "type") == Some("double") {
            return None;
        }
        blocks.with_prop(state, "waterlogged", "true")
    } else {
        None
    }
}

fn place_entities(
    tpl: &StructureTemplate,
    world: &mut dyn StructureAccess,
    origin: Pos,
    mirror: Mirror,
    rot: Rotation,
    pivot: Pos,
    bb: Option<BoundingBox>,
) {
    for ent in &tpl.entities {
        let bpos = add_pos(transform_pos(ent.block_pos, mirror, rot, pivot), origin);
        if let Some(b) = bb {
            if !b.is_inside(bpos) {
                continue;
            }
        }
        let rel = transform_vec3(ent.pos, mirror, rot, pivot);
        let wpos = (rel.0 + origin.0 as f64, rel.1 + origin.1 as f64, rel.2 + origin.2 as f64);
        let mut tag = (*ent.nbt).clone();
        tag.put("Pos", Tag::List(vec![Tag::Double(wpos.0), Tag::Double(wpos.1), Tag::Double(wpos.2)]));
        if let Tag::Compound(ref mut f) = tag {
            f.retain(|(k, _)| k != "UUID");
        }
        if tag.get("block_pos").is_some() {
            tag.put("block_pos", Tag::IntArray(vec![bpos.0, bpos.1, bpos.2]));
        }
        // Rotate & mirror entity yaw
        if let Some(Tag::List(rot_list)) = tag.get("Rotation") {
            let yaw = match rot_list.first() {
                Some(Tag::Float(v)) => *v,
                _ => 0.0,
            };
            let pitch = match rot_list.get(1) {
                Some(Tag::Float(v)) => *v,
                _ => 0.0,
            };
            let mut y = rot.rotate_yaw(yaw);
            y += mirror.mirror_yaw(yaw) - yaw;
            tag.put("Rotation", Tag::List(vec![Tag::Float(y), Tag::Float(pitch)]));
        }
        world.add_entity(wpos, tag);
    }
}

/// Capture blocks from a world region into a `StructureTemplate` (`StructureTemplate.fillFromWorld`).
pub fn fill_template_from_world(
    world: &dyn StructureAccess,
    origin: Pos,
    size: Pos,
    ignore_blocks: &[u16],
    entities: Vec<TemplateEntity>,
) -> StructureTemplate {
    let b = &rine_data::get().blocks;
    if size.0 < 1 || size.1 < 1 || size.2 < 1 {
        return StructureTemplate { size: (0, 0, 0), palettes: Vec::new(), entities: Vec::new() };
    }
    let mut full = Vec::new();
    let mut other = Vec::new();
    let mut bes = Vec::new();
    for dy in 0..size.1 {
        for dx in 0..size.0 {
            for dz in 0..size.2 {
                let wpos = (origin.0 + dx, origin.1 + dy, origin.2 + dz);
                let st = world.get_block(wpos);
                let blk_id = b.state(st).block;
                if ignore_blocks.contains(&blk_id) {
                    continue;
                }
                let nbt = world.get_block_entity(wpos).map(Arc::new);
                let tb = TemplateBlock { pos: (dx, dy, dz), state: st, nbt };
                if tb.nbt.is_some() {
                    bes.push(tb);
                } else if b.has(st, flag::FULL_CUBE) {
                    full.push(tb);
                } else {
                    other.push(tb);
                }
            }
        }
    }
    let mut blocks = Vec::with_capacity(full.len() + other.len() + bes.len());
    blocks.extend(full);
    blocks.extend(other);
    blocks.extend(bes);
    StructureTemplate { size, palettes: vec![TemplatePalette::build(blocks)], entities }
}

/// Compute `BoundingBox` of a template with settings at `origin`.
#[inline]
pub fn template_box(tpl: &StructureTemplate, origin: Pos, settings: &StructurePlaceSettings) -> BoundingBox {
    template_bounding_box(origin, settings.rotation, settings.pivot, settings.mirror, tpl.size)
}

/// Compiled vanilla processor lists (`minecraft:empty`, `minecraft:street_plains`, etc.).
pub fn processor_list(name: &str) -> &'static [StructureProcessor] {
    static CACHE: OnceLock<AHashMap<String, Vec<StructureProcessor>>> = OnceLock::new();
    let map = CACHE.get_or_init(|| {
        let m = bundle::meta();
        let mut out = AHashMap::with_capacity(m.processor_lists.len());
        for (k, v) in &m.processor_lists {
            let compiled = compile_processor_list(v).unwrap_or_default();
            out.insert(k.clone(), compiled);
        }
        out
    });
    if let Some(v) = map.get(name) {
        return v.as_slice();
    }
    if !name.contains(':') {
        if let Some(v) = map.get(&format!("minecraft:{name}")) {
            return v.as_slice();
        }
    }
    &[]
}

pub fn compile_processor_list(v: &Value) -> Result<Vec<StructureProcessor>, String> {
    if let Some(name) = v.as_str() {
        return Ok(processor_list(name).to_vec());
    }
    let Some(arr) = v.get("processors").and_then(|x| x.as_array()) else {
        return Ok(Vec::new());
    };
    arr.iter().map(compile_processor).collect()
}

fn compile_processor(v: &Value) -> Result<StructureProcessor, String> {
    let meta = bundle::meta();
    let b = &rine_data::init().blocks;
    match v["processor_type"].as_str() {
        Some("minecraft:block_ignore") => {
            let mut ids = Vec::new();
            if let Some(arr) = v["blocks"].as_array() {
                for e in arr {
                    if let Some(name) = e["Name"].as_str().or_else(|| e["id"].as_str()) {
                        if let Some(bi) = b.block(name) {
                            ids.push(bi.id as u16);
                        }
                    }
                }
            }
            Ok(StructureProcessor::BlockIgnore(BlockSet::from_ids(ids)))
        }
        Some("minecraft:block_rot") => {
            let integrity = v["integrity"].as_f64().unwrap_or(1.0) as f32;
            let rottable = v.get("rottable_blocks").map(|rb| BlockSet::from_ids(meta.resolve_block_ids(rb)));
            Ok(StructureProcessor::BlockRot { rottable, integrity })
        }
        Some("minecraft:block_age") => {
            let mossiness = v["mossiness"].as_f64().unwrap_or(0.0) as f32;
            Ok(StructureProcessor::BlockAge { mossiness })
        }
        Some("minecraft:blackstone_replace") => Ok(StructureProcessor::BlackstoneReplace),
        Some("minecraft:gravity") => {
            let hm = parse_heightmap(v["heightmap"].as_str().unwrap_or("WORLD_SURFACE_WG"));
            let offset = v["offset"].as_i64().unwrap_or(0) as i32;
            Ok(StructureProcessor::Gravity { heightmap: hm, offset })
        }
        Some("minecraft:jigsaw_replacement") => Ok(StructureProcessor::JigsawReplacement),
        Some("minecraft:lava_submerged_block") => Ok(StructureProcessor::LavaSubmerged),
        Some("minecraft:protected_blocks") => {
            let set = BlockSet::from_ids(meta.resolve_block_ids(&v["value"]));
            Ok(StructureProcessor::ProtectedBlocks(set))
        }
        Some("minecraft:rule") => {
            let arr = v["rules"].as_array().ok_or("missing rule list")?;
            let rules: Vec<ProcessorRule> = arr.iter().map(compile_rule).collect::<Result<_, _>>()?;
            Ok(StructureProcessor::Rule(Arc::from(rules)))
        }
        Some("minecraft:capped") => {
            let delegate = Box::new(compile_processor(&v["delegate"])?);
            let limit = parse_int_range(&v["limit"]);
            Ok(StructureProcessor::Capped { delegate, limit })
        }
        other => Err(format!("unsupported structure processor: {other:?}")),
    }
}

fn compile_rule(v: &Value) -> Result<ProcessorRule, String> {
    let input = compile_rule_test(&v["input_predicate"])?;
    let location = compile_rule_test(&v["location_predicate"])?;
    let position = match v.get("position_predicate") {
        Some(p) => compile_pos_test(p)?,
        None => PosRuleTest::AlwaysTrue,
    };
    let output_state = parse_json_state(&v["output_state"])?;
    let be_modifier = match v.get("block_entity_modifier") {
        Some(m) => compile_be_modifier(m)?,
        None => BlockEntityModifier::Passthrough,
    };
    Ok(ProcessorRule { input, location, position, output_state, be_modifier })
}

fn compile_rule_test(v: &Value) -> Result<RuleTest, String> {
    let b = &rine_data::init().blocks;
    match v["predicate_type"].as_str() {
        Some("minecraft:always_true") => Ok(RuleTest::AlwaysTrue),
        Some("minecraft:block_match") => {
            let name = v["block"].as_str().ok_or("missing block")?;
            let id = b.block(name).ok_or_else(|| format!("unknown block {name}"))?.id as u16;
            Ok(RuleTest::BlockMatch(id))
        }
        Some("minecraft:blockstate_match") => {
            let st = parse_json_state(&v["block_state"])?;
            Ok(RuleTest::BlockStateMatch(st))
        }
        Some("minecraft:tag_match") => {
            let tag = v["tag"].as_str().ok_or("missing tag")?;
            Ok(RuleTest::TagMatch(BlockSet::from_tag(tag)))
        }
        Some("minecraft:random_block_match") => {
            let name = v["block"].as_str().ok_or("missing block")?;
            let id = b.block(name).ok_or_else(|| format!("unknown block {name}"))?.id as u16;
            let probability = v["probability"].as_f64().unwrap_or(1.0) as f32;
            Ok(RuleTest::RandomBlockMatch { block: id, probability })
        }
        Some("minecraft:random_blockstate_match") => {
            let st = parse_json_state(&v["block_state"])?;
            let probability = v["probability"].as_f64().unwrap_or(1.0) as f32;
            Ok(RuleTest::RandomBlockStateMatch { state: st, probability })
        }
        Some("minecraft:all_of") => {
            let arr = v["predicates"].as_array().ok_or("missing predicates")?;
            Ok(RuleTest::AllOf(arr.iter().map(compile_rule_test).collect::<Result<_, _>>()?))
        }
        Some("minecraft:any_of") => {
            let arr = v["predicates"].as_array().ok_or("missing predicates")?;
            Ok(RuleTest::AnyOf(arr.iter().map(compile_rule_test).collect::<Result<_, _>>()?))
        }
        Some("minecraft:not") => {
            Ok(RuleTest::Not(Box::new(compile_rule_test(&v["rule"])?)))
        }
        other => Err(format!("unsupported rule_test: {other:?}")),
    }
}

fn compile_pos_test(v: &Value) -> Result<PosRuleTest, String> {
    match v["predicate_type"].as_str() {
        Some("minecraft:always_true") => Ok(PosRuleTest::AlwaysTrue),
        Some("minecraft:linear_pos") => Ok(PosRuleTest::LinearPos {
            min_chance: v["min_chance"].as_f64().unwrap_or(0.0) as f32,
            max_chance: v["max_chance"].as_f64().unwrap_or(0.0) as f32,
            min_dist: v["min_dist"].as_i64().unwrap_or(0) as i32,
            max_dist: v["max_dist"].as_i64().unwrap_or(0) as i32,
        }),
        Some("minecraft:axis_aligned_linear_pos") => Ok(PosRuleTest::AxisAlignedLinearPos {
            min_chance: v["min_chance"].as_f64().unwrap_or(0.0) as f32,
            max_chance: v["max_chance"].as_f64().unwrap_or(0.0) as f32,
            min_dist: v["min_dist"].as_i64().unwrap_or(0) as i32,
            max_dist: v["max_dist"].as_i64().unwrap_or(0) as i32,
            axis: v["axis"].as_str().and_then(Axis::from_name).unwrap_or(Axis::Y),
        }),
        Some("minecraft:height_match") => Ok(PosRuleTest::HeightMatch {
            min_y: v["min_y"].as_i64().unwrap_or(-64) as i32,
            max_y: v["max_y"].as_i64().unwrap_or(320) as i32,
        }),
        other => Err(format!("unsupported pos_rule_test: {other:?}")),
    }
}

fn compile_be_modifier(v: &Value) -> Result<BlockEntityModifier, String> {
    match v["type"].as_str() {
        Some("minecraft:passthrough") => Ok(BlockEntityModifier::Passthrough),
        Some("minecraft:clear") => Ok(BlockEntityModifier::Clear),
        Some("minecraft:append_loot") => {
            let table = v["loot_table"].as_str().ok_or("missing loot_table")?.to_string();
            Ok(BlockEntityModifier::AppendLoot(table))
        }
        Some("minecraft:append_static") => {
            let tag = json_to_nbt(&v["data"]);
            Ok(BlockEntityModifier::AppendStatic(Arc::new(tag)))
        }
        other => Err(format!("unsupported block_entity_modifier: {other:?}")),
    }
}

fn parse_json_state(v: &Value) -> Result<u16, String> {
    let b = &rine_data::init().blocks;
    if let Some(s) = v.as_str() {
        return b
            .parse_state(s)
            .or_else(|| b.block(s).map(|bi| bi.default_state as u16))
            .ok_or_else(|| format!("unknown block state {s}"));
    }
    let name = v["Name"].as_str().or_else(|| v["id"].as_str()).ok_or("missing block state name")?;
    let mut st = b.block(name).ok_or_else(|| format!("unknown block {name}"))?.default_state as u16;
    if let Some(props) = v.get("Properties").or_else(|| v.get("properties")).and_then(|p| p.as_object()) {
        for (k, val) in props {
            if let Some(vs) = val.as_str() {
                if let Some(next) = b.with_prop(st, k, vs) {
                    st = next;
                }
            }
        }
    }
    Ok(st)
}

fn parse_heightmap(s: &str) -> HmKind {
    match s {
        "WORLD_SURFACE_WG" => HmKind::WorldSurfaceWg,
        "WORLD_SURFACE" => HmKind::WorldSurface,
        "OCEAN_FLOOR_WG" => HmKind::OceanFloorWg,
        "OCEAN_FLOOR" => HmKind::OceanFloor,
        "MOTION_BLOCKING" => HmKind::MotionBlocking,
        "MOTION_BLOCKING_NO_LEAVES" => HmKind::MotionBlockingNoLeaves,
        _ => HmKind::WorldSurfaceWg,
    }
}

fn parse_int_range(v: &Value) -> IntRange {
    if let Some(n) = v.as_i64() {
        return IntRange::Constant(n as i32);
    }
    match v["type"].as_str() {
        Some("minecraft:constant") => IntRange::Constant(v["value"].as_i64().unwrap_or(0) as i32),
        Some("minecraft:uniform") => IntRange::Uniform(
            v["min_inclusive"].as_i64().unwrap_or(0) as i32,
            v["max_inclusive"].as_i64().unwrap_or(0) as i32,
        ),
        _ => IntRange::Constant(v["value"].as_i64().unwrap_or(0) as i32),
    }
}

fn json_to_nbt(v: &Value) -> Tag {
    match v {
        Value::Null => Tag::Byte(0),
        Value::Bool(b) => Tag::Byte(if *b { 1 } else { 0 }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if i32::try_from(i).is_ok() {
                    Tag::Int(i as i32)
                } else {
                    Tag::Long(i)
                }
            } else {
                Tag::Double(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => Tag::String(s.clone()),
        Value::Array(a) => Tag::List(a.iter().map(json_to_nbt).collect()),
        Value::Object(m) => Tag::Compound(m.iter().map(|(k, val)| (k.clone(), json_to_nbt(val))).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn not_rule_test_in_rule_processor() {
        let blocks = &rine_data::init().blocks;
        let stone = blocks.default_state("minecraft:stone");
        let dirt = blocks.default_state("minecraft:dirt");
        let cobble = blocks.default_state("minecraft:cobblestone");

        let rule_test = compile_rule_test(&json!({
            "predicate_type": "minecraft:not",
            "rule": {
                "predicate_type": "minecraft:block_match",
                "block": "minecraft:stone"
            }
        })).unwrap();
        let mut rng = Legacy::new(42);
        assert!(!rule_test.test(stone, &mut rng));
        assert!(rule_test.test(dirt, &mut rng));

        let proc = compile_processor(&json!({
            "processor_type": "minecraft:rule",
            "rules": [{
                "input_predicate": {
                    "predicate_type": "minecraft:not",
                    "rule": {"predicate_type": "minecraft:block_match", "block": "minecraft:stone"}
                },
                "location_predicate": {"predicate_type": "minecraft:always_true"},
                "output_state": {"Name": "minecraft:cobblestone"}
            }]
        })).unwrap();
        let StructureProcessor::Rule(rules) = proc else { panic!("expected rule processor") };
        assert!(!rules[0].input.test(stone, &mut rng));
        assert!(rules[0].input.test(dirt, &mut rng));
        assert_eq!(rules[0].output_state, cobble);
    }
}
