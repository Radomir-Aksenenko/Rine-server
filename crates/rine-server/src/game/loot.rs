//! Unified block loot-table facade and Vanilla 26.3 block-mining/harvest rules.
//!
//! All block drop evaluation delegates directly to the single Vanilla 26.3 loot
//! engine (`components::loot_catalog` + `components::loot_eval`) via an O(1)
//! pre-indexed `block_id -> CompiledTable` table with zero string allocations
//! on the hot tick path.

use crate::components::{self, item_behavior::ComponentOverride, loot_catalog, loot_cond::LootEvalCtx};
use crate::stack::Stack;
use ahash::AHashMap;
use rine_data::blocks::flag;
use rine_data::Data;
use rine_protocol::nbt::Tag;
use std::cell::{Cell, RefCell};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// Drops of a block broken in `state` by `tool_item` (0 = empty hand).
pub fn block_drops(state: u16, tool_item: u32) -> Vec<Stack> {
    let mut out = Vec::new();
    block_drops_into(state, tool_item, &mut out);
    out
}

/// Drops of a block broken in `state` by `tool_item`, reusing `out`.
pub fn block_drops_into(state: u16, tool_item: u32, out: &mut Vec<Stack>) {
    let tool = Stack::new(tool_item, 1);
    block_drops_into_with_stack(state, &tool, out);
}

/// Drops of a block broken in `state` by full `tool` stack (respects `silk_touch`,
/// `fortune`, `minecraft:tool`, and `match_tool` enchantment/component predicates).
pub fn block_drops_with_stack(state: u16, tool: &Stack) -> Vec<Stack> {
    let mut out = Vec::new();
    block_drops_into_with_stack(state, tool, &mut out);
    out
}

/// Drops of a block broken in `state` by full `tool` stack, reusing `out`.
pub fn block_drops_into_with_stack(state: u16, tool: &Stack, out: &mut Vec<Stack>) {
    out.clear();
    loot().drops_into(rine_data::get(), state, tool, None, None, None, out);
}

/// Drops of a block broken in `state` by full `tool` stack with optional block-entity components/NBT
/// (enables `copy_components`, `copy_name`, and `copy_custom_data`).
pub fn block_drops_with_be(
    state: u16,
    tool: &Stack,
    be_components: Option<&components::ComponentPatch>,
    be_nbt: Option<&Tag>,
) -> Vec<Stack> {
    let mut out = Vec::new();
    loot().drops_into(rine_data::get(), state, tool, None, be_components, be_nbt, &mut out);
    out
}

/// Drops of a block broken by an explosion of `explosion_radius`, reusing `out`
/// (`ExplosionCondition` / `ApplyExplosionDecay`).
pub fn block_drops_explosion_into(state: u16, explosion_radius: f32, out: &mut Vec<Stack>) {
    out.clear();
    loot().drops_into(rine_data::get(), state, &Stack::EMPTY, Some(explosion_radius), None, None, out);
}

/// Returns whether `tool` may harvest `state` (checks `minecraft:tool` component override
/// before falling back to vanilla tier/mineable LUTs).
pub fn tool_correct_for_stack(state: u16, tool: &Stack) -> bool {
    let d = rine_data::get();
    let block = d.blocks.state(state).block as u32;
    loot().tool_correct_stack(d, block, tool)
}

/// Vanilla `BlockStateBase.getDestroyProgress` + `Player.getDestroySpeed` with full
/// `minecraft:tool` component support.
pub fn destroy_progress_with_tool(state: u16, ctx: &DigContext, tool: &Stack) -> f32 {
    loot().destroy_progress_with_tool(rine_data::get(), state, ctx, Some(tool))
}

/// Converts a `Stack` into an `ItemTemplate` for `components::loot_eval`.
#[inline]
pub fn stack_to_template(s: &Stack) -> components::ItemTemplate {
    components::ItemTemplate {
        item: s.item,
        count: s.count,
        damage: s.damage,
        patch: s.patch.clone(),
    }
}

/// Converts an `ItemTemplate` back into a `Stack`.
#[inline]
pub fn template_to_stack(t: components::ItemTemplate) -> Stack {
    if t.item == 0 || t.count <= 0 {
        Stack::EMPTY
    } else {
        Stack { item: t.item, count: t.count, damage: t.damage, patch: t.patch }
    }
}

/// Applies a compiled Vanilla 26.3 `LootItemFunction` directly to a live `Stack`.
/// Returns `false` if the stack was discarded.
pub fn apply_loot_function_to_stack(
    func: &components::loot_eval::CompiledFunction,
    stack: &mut Stack,
    ctx: &components::loot_eval::LootEvalCtx<'_>,
    rng: &mut u64,
) -> bool {
    let mut tpl = stack_to_template(stack);
    let keep = func.apply(&mut tpl, ctx, rng);
    *stack = if keep { template_to_stack(tpl) } else { Stack::EMPTY };
    keep && !stack.is_empty()
}

/// Rolls a compiled Vanilla 26.3 `LootTable` (`components::loot_eval::CompiledTable`)
/// directly into `Vec<Stack>`.
pub fn roll_compiled_table<'t, F: Fn(&str) -> Option<&'t components::loot_eval::CompiledTable>>(
    table: &components::loot_eval::CompiledTable,
    ctx: &components::loot_eval::LootEvalCtx<'_>,
    rng: &mut u64,
    table_lookup: &F,
) -> Vec<Stack> {
    let mut raw = Vec::new();
    table.roll(ctx, rng, table_lookup, &mut raw);
    raw.into_iter().map(template_to_stack).filter(|s| !s.is_empty()).collect()
}

/// Per-tick break progress of `state` mined by `tool_item`, as vanilla's
/// `BlockState.getDestroyProgress` (no enchantments or effects; the player is
/// assumed on the ground and dry). A value >= 1 means instant break.
pub fn destroy_progress(state: u16, tool_item: u32) -> f32 {
    destroy_progress_with(state, &DigContext::basic(tool_item))
}

/// Full player mining context matching Vanilla `Player.getDestroySpeed`.
#[derive(Clone, Copy, Debug)]
pub struct DigContext {
    pub tool_item: u32,
    /// `Attributes.MINING_EFFICIENCY` (includes Efficiency `lvl*lvl + 1`).
    pub mining_efficiency: f32,
    /// `Attributes.BLOCK_BREAK_SPEED` (default `1.0`).
    pub block_break_speed: f32,
    /// Highest amplifier of `Haste` / `Conduit Power` (`None` if absent; `0` = level I).
    pub dig_speed_amp: Option<i32>,
    /// Amplifier of `Mining Fatigue` (`None` if absent; `0` = level I).
    pub mining_fatigue_amp: Option<i32>,
    /// `Entity.isEyeInFluid(FluidTags.WATER)`.
    pub eye_in_water: bool,
    /// `Attributes.SUBMERGED_MINING_SPEED` (default `0.2`; `1.0` with Aqua Affinity).
    pub submerged_mining_speed: f32,
    /// `Entity.onGround()`.
    pub on_ground: bool,
}

impl DigContext {
    #[inline]
    pub const fn basic(tool_item: u32) -> Self {
        Self {
            tool_item,
            mining_efficiency: 0.0,
            block_break_speed: 1.0,
            dig_speed_amp: None,
            mining_fatigue_amp: None,
            eye_in_water: false,
            submerged_mining_speed: 0.2,
            on_ground: true,
        }
    }
}

/// Vanilla `BlockStateBase.getDestroyProgress` + `Player.getDestroySpeed`.
pub fn destroy_progress_with(state: u16, ctx: &DigContext) -> f32 {
    loot().destroy_progress_with(rine_data::get(), state, ctx)
}

// ---------------------------------------------------------------------------
// Mining & harvest LUTs
// ---------------------------------------------------------------------------

const KIND_SWORD: usize = 4;
const TOOL_KINDS: [(&str, &str, &str); 5] = [
    ("minecraft:pickaxes", "_pickaxe", "minecraft:mineable/pickaxe"),
    ("minecraft:axes", "_axe", "minecraft:mineable/axe"),
    ("minecraft:shovels", "_shovel", "minecraft:mineable/shovel"),
    ("minecraft:hoes", "_hoe", "minecraft:mineable/hoe"),
    ("minecraft:swords", "_sword", "minecraft:sword_efficient"),
];

const TIERS: [(&str, &str); 7] = [
    ("wooden_", "minecraft:incorrect_for_wooden_tool"),
    ("stone_", "minecraft:incorrect_for_stone_tool"),
    ("copper_", "minecraft:incorrect_for_copper_tool"),
    ("iron_", "minecraft:incorrect_for_iron_tool"),
    ("golden_", "minecraft:incorrect_for_gold_tool"),
    ("diamond_", "minecraft:incorrect_for_diamond_tool"),
    ("netherite_", "minecraft:incorrect_for_netherite_tool"),
];

const SHEARS_TAGS: [&str; 3] = [
    "minecraft:shears_minor_breaking_speed",
    "minecraft:shears_major_breaking_speed",
    "minecraft:shears_extreme_breaking_speed",
];

#[derive(Clone, Copy, Default)]
struct ToolInfo {
    kind: Option<usize>,
    tier: Option<usize>,
}

struct Loot {
    tools: Vec<ToolInfo>,
    mineable: Vec<Vec<u32>>,
    incorrect: Vec<Vec<u32>>,
    shears_blocks: Vec<u32>,
    shears: u32,
    shears_speed: AHashMap<u32, f32>,
    cobweb_block: u32,
    sword_instant_blocks: Vec<u32>,
}

static LOOT: OnceLock<Loot> = OnceLock::new();

fn loot() -> &'static Loot {
    LOOT.get_or_init(|| Loot::build(rine_data::get()))
}

fn block_names(d: &Data, names: &[String]) -> Vec<u32> {
    sorted(names.iter().filter_map(|n| d.blocks.by_name.get(n.as_str()).copied()).collect())
}

impl Loot {
    fn build(d: &Data) -> Loot {
        let mut tools = vec![ToolInfo::default(); d.items.items.len()];
        let mut shears = u32::MAX;
        for it in &d.items.items {
            if it.name == "minecraft:shears" {
                shears = it.id;
            }
            if let Some(slot) = tools.get_mut(it.id as usize) {
                *slot = tool_info(d, &it.name);
            }
        }
        let mineable = TOOL_KINDS
            .iter()
            .map(|k| block_names(d, tag_members(d, "minecraft:block", k.2)))
            .collect();
        let incorrect = TIERS
            .iter()
            .map(|t| block_names(d, tag_members(d, "minecraft:block", t.1)))
            .collect();
        let shears_blocks = sorted(
            SHEARS_TAGS
                .iter()
                .flat_map(|t| block_names(d, tag_members(d, "minecraft:block", t)))
                .collect(),
        );
        let mut shears_speed = AHashMap::new();
        for (t, sp) in SHEARS_TAGS.iter().zip([2.0f32, 5.0, 15.0]) {
            for blk in block_names(d, tag_members(d, "minecraft:block", t)) {
                shears_speed.insert(blk, sp);
            }
        }
        let cobweb_block = d.blocks.by_name.get("minecraft:cobweb").copied().unwrap_or(u32::MAX);
        let sword_instant_blocks = block_names(d, tag_members(d, "minecraft:block", "minecraft:sword_instantly_mines"));
        Loot { tools, mineable, incorrect, shears_blocks, shears, shears_speed, cobweb_block, sword_instant_blocks }
    }

    fn tool_correct(&self, block: u32, tool: u32) -> bool {
        if tool == self.shears {
            return self.shears_blocks.binary_search(&block).is_ok();
        }
        let Some(info) = self.tools.get(tool as usize) else {
            return false;
        };
        let Some(kind) = info.kind else {
            return false;
        };
        if kind == KIND_SWORD {
            return block == self.cobweb_block;
        }
        if self.mineable[kind].binary_search(&block).is_err() {
            return false;
        }
        match info.tier {
            Some(tier) => self.incorrect[tier].binary_search(&block).is_err(),
            None => true,
        }
    }

    fn tool_correct_stack(&self, d: &Data, block: u32, tool: &Stack) -> bool {
        if !tool.is_empty() && tool.patch.is_some() {
            match tool.tool_spec() {
                ComponentOverride::Removed => return false,
                ComponentOverride::Custom(spec) => {
                    let bname = d.blocks.blocks.get(block as usize).map_or("", |b| b.name.as_str());
                    return spec.is_correct_for_drops(bname);
                }
                ComponentOverride::Default => {}
            }
        }
        self.tool_correct(block, tool.item)
    }

    fn drops_into(
        &self,
        d: &'static Data,
        state: u16,
        tool: &Stack,
        explosion_radius: Option<f32>,
        be_components: Option<&components::ComponentPatch>,
        be_nbt: Option<&Tag>,
        out: &mut Vec<Stack>,
    ) {
        let block = d.blocks.state(state).block as u32;
        // Vanilla `BlockBehaviour.onExplosionHit` calls `Block.getDrops` directly without
        // `Player.hasCorrectToolForDrops`, so explosions drop `TOOL_REQUIRED` blocks (e.g. stone).
        if explosion_radius.is_none()
            && d.blocks.has(state, flag::TOOL_REQUIRED)
            && !self.tool_correct_stack(d, block, tool)
        {
            return;
        }
        let tool_tpl = (!tool.is_empty()).then(|| stack_to_template(tool));
        let ctx = LootEvalCtx {
            tool: tool_tpl.as_ref(),
            block_state: Some(state),
            block_entity_components: be_components,
            block_entity_nbt: be_nbt,
            explosion_radius,
            ..LootEvalCtx::default()
        };
        let mut rng = next_u64();
        TPL_SCRATCH.with(|cell| {
            let mut buf = cell.borrow_mut();
            loot_catalog::catalog().roll_block_templates(block as usize, &ctx, &mut rng, &mut buf);
            for tpl in buf.drain(..) {
                let s = template_to_stack(tpl);
                if !s.is_empty() {
                    out.push(s);
                }
            }
        });
    }

    fn destroy_progress_with(&self, d: &Data, state: u16, ctx: &DigContext) -> f32 {
        self.destroy_progress_with_tool(d, state, ctx, None)
    }

    fn destroy_progress_with_tool(&self, d: &Data, state: u16, ctx: &DigContext, tool_stack: Option<&Stack>) -> f32 {
        let st = d.blocks.state(state);
        let hard = st.hardness;
        if hard < 0.0 {
            return 0.0;
        }
        if hard == 0.0 {
            return 1.0;
        }
        let block = st.block as u32;
        let tool_item = tool_stack.map_or(ctx.tool_item, |s| s.item);
        let mut speed = 1.0f32;
        let custom_tool = tool_stack.filter(|s| !s.is_empty() && s.patch.is_some()).map(Stack::tool_spec);
        match custom_tool {
            Some(ComponentOverride::Removed) => {
                speed = 1.0;
            }
            Some(ComponentOverride::Custom(ref spec)) => {
                let bname = d.blocks.blocks.get(block as usize).map_or("", |b| b.name.as_str());
                speed = spec.mining_speed_for(bname);
            }
            _ => {
                if tool_item == self.shears {
                    speed = self.shears_speed.get(&block).copied().unwrap_or(1.0);
                } else if let Some(info) = self.tools.get(tool_item as usize) {
                    if let Some(kind) = info.kind {
                        if kind == KIND_SWORD {
                            if block == self.cobweb_block {
                                speed = 15.0;
                            } else if self.sword_instant_blocks.binary_search(&block).is_ok() {
                                speed = f32::MAX;
                            } else if self.mineable[kind].binary_search(&block).is_ok() {
                                speed = 1.5;
                            }
                        } else if self.mineable[kind].binary_search(&block).is_ok() {
                            const SPEED: [f32; 7] = [2.0, 4.0, 5.0, 6.0, 12.0, 8.0, 9.0];
                            speed = info.tier.map(|t| SPEED[t]).unwrap_or(1.0);
                        }
                    }
                }
            }
        }
        if speed > 1.0 {
            speed += ctx.mining_efficiency;
        }
        if let Some(amp) = ctx.dig_speed_amp {
            speed *= 1.0 + (amp + 1) as f32 * 0.2;
        }
        if let Some(amp) = ctx.mining_fatigue_amp {
            speed *= 0.3_f64.powi(amp.saturating_add(1)) as f32;
        }
        speed *= ctx.block_break_speed;
        if ctx.eye_in_water {
            speed *= ctx.submerged_mining_speed;
        }
        if !ctx.on_ground {
            speed /= 5.0;
        }
        let harvest = !d.blocks.has(state, flag::TOOL_REQUIRED)
            || match tool_stack {
                Some(ts) => self.tool_correct_stack(d, block, ts),
                None => self.tool_correct(block, tool_item),
            };
        speed / hard / if harvest { 30.0 } else { 100.0 }
    }
}

fn tag_members<'a>(d: &'a Data, reg: &str, tag: &str) -> &'a [String] {
    d.registries
        .tags
        .get(reg)
        .and_then(|m| m.get(tag))
        .map(|v| v.as_slice())
        .unwrap_or(&[])
}

fn tool_info(d: &Data, name: &str) -> ToolInfo {
    let kind = TOOL_KINDS.iter().position(|(tag, suffix, _)| {
        tag_members(d, "minecraft:item", tag).iter().any(|n| n.as_str() == name) || name.ends_with(suffix)
    });
    let Some(kind) = kind else {
        return ToolInfo::default();
    };
    let short = name.strip_prefix("minecraft:").unwrap_or(name);
    let tier = TIERS.iter().position(|(prefix, _)| short.starts_with(prefix));
    ToolInfo { kind: Some(kind), tier }
}

fn sorted(mut v: Vec<u32>) -> Vec<u32> {
    v.sort_unstable();
    v.dedup();
    v
}

// ---------------------------------------------------------------------------
// Per-thread RNG & template scratch buffer (zero per-break heap allocations)
// ---------------------------------------------------------------------------

thread_local! {
    static RNG: Cell<u64> = Cell::new(seed());
    static TPL_SCRATCH: RefCell<Vec<components::ItemTemplate>> = RefCell::new(Vec::with_capacity(8));
}

fn seed() -> u64 {
    let t = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let marker = 0u8;
    let addr = &marker as *const u8 as u64;
    let s = mix(t ^ addr.rotate_left(29));
    if s == 0 { 1 } else { s }
}

fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn next_u64() -> u64 {
    RNG.with(|c| {
        let mut x = c.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        c.set(x);
        x
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn init() {
        rine_data::init();
    }

    fn item(name: &str) -> u32 {
        rine_data::get().items.by_name(name).unwrap_or_else(|| panic!("no item {name}")).id
    }

    fn state(s: &str) -> u16 {
        rine_data::get().blocks.parse_state(s).unwrap_or_else(|| panic!("no state {s}"))
    }

    fn tuples(v: &[Stack]) -> Vec<(u32, i32)> {
        v.iter().map(|s| (s.item, s.count)).collect()
    }

    #[test]
    fn loot_stone_wooden_pickaxe_gives_cobblestone() {
        init();
        let r = block_drops(state("minecraft:stone"), item("minecraft:wooden_pickaxe"));
        assert_eq!(tuples(&r), vec![(item("minecraft:cobblestone"), 1)]);
    }

    #[test]
    fn loot_stone_without_tool_gives_nothing() {
        init();
        assert!(block_drops(state("minecraft:stone"), 0).is_empty());
    }

    #[test]
    fn loot_grass_block_gives_dirt() {
        init();
        let r = block_drops(state("minecraft:grass_block"), 0);
        assert_eq!(tuples(&r), vec![(item("minecraft:dirt"), 1)]);
    }

    #[test]
    fn loot_diamond_ore_needs_iron_pickaxe() {
        init();
        let s = state("minecraft:diamond_ore");
        let r = block_drops(s, item("minecraft:iron_pickaxe"));
        assert_eq!(tuples(&r), vec![(item("minecraft:diamond"), 1)]);
        assert!(block_drops(s, item("minecraft:stone_pickaxe")).is_empty());
    }

    #[test]
    fn loot_oak_slab_double_gives_two() {
        init();
        let r = block_drops(state("minecraft:oak_slab[type=double]"), 0);
        assert_eq!(tuples(&r), vec![(item("minecraft:oak_slab"), 2)]);
    }

    #[test]
    fn loot_oak_door_halves() {
        init();
        assert!(block_drops(state("minecraft:oak_door[half=upper]"), 0).is_empty());
        let r = block_drops(state("minecraft:oak_door[half=lower]"), 0);
        assert_eq!(tuples(&r), vec![(item("minecraft:oak_door"), 1)]);
    }

    #[test]
    fn loot_short_grass_sometimes_drops_seeds() {
        init();
        let s = state("minecraft:short_grass");
        let seeds = item("minecraft:wheat_seeds");
        let hits = (0..1000)
            .filter(|_| block_drops(s, 0).iter().any(|st| st.item == seeds))
            .count();
        assert!(hits > 0, "expected some wheat seeds in 1000 breaks");
        assert!(hits < 1000, "expected some breaks without seeds");
    }

    #[test]
    fn loot_oak_leaves_with_shears_drop_leaves() {
        init();
        let r = block_drops(state("minecraft:oak_leaves"), item("minecraft:shears"));
        assert_eq!(tuples(&r), vec![(item("minecraft:oak_leaves"), 1)]);
    }

    #[test]
    fn loot_silk_touch_drops_original_blocks() {
        init();
        let c = components::ids();
        let mut pick = Stack::new(item("minecraft:diamond_pickaxe"), 1);
        pick.set_component_nbt(c.enchantments, Tag::compound().with("minecraft:silk_touch", Tag::Int(1)));

        assert_eq!(tuples(&block_drops_with_stack(state("minecraft:stone"), &pick)), vec![(item("minecraft:stone"), 1)]);
        assert_eq!(
            tuples(&block_drops_with_stack(state("minecraft:diamond_ore"), &pick)),
            vec![(item("minecraft:diamond_ore"), 1)]
        );
        assert_eq!(tuples(&block_drops_with_stack(state("minecraft:glass"), &pick)), vec![(item("minecraft:glass"), 1)]);
        assert_eq!(
            tuples(&block_drops_with_stack(state("minecraft:grass_block"), &pick)),
            vec![(item("minecraft:grass_block"), 1)]
        );
        assert_eq!(
            tuples(&block_drops_with_stack(state("minecraft:oak_leaves"), &pick)),
            vec![(item("minecraft:oak_leaves"), 1)]
        );
    }

    #[test]
    fn loot_fortune_applies_ore_drops_table_bonus_binomial_and_uniform() {
        init();
        let c = components::ids();
        let mut pick3 = Stack::new(item("minecraft:diamond_pickaxe"), 1);
        pick3.set_component_nbt(c.enchantments, Tag::compound().with("minecraft:fortune", Tag::Int(3)));

        let diamond_ore = state("minecraft:diamond_ore");
        let diamond_id = item("minecraft:diamond");
        let mut total = 0i32;
        let mut max_drop = 0i32;
        for _ in 0..400 {
            let drops = block_drops_with_stack(diamond_ore, &pick3);
            assert_eq!(drops.len(), 1);
            assert_eq!(drops[0].item, diamond_id);
            assert!((1..=4).contains(&drops[0].count), "unexpected count {}", drops[0].count);
            total += drops[0].count;
            max_drop = max_drop.max(drops[0].count);
        }
        assert!(max_drop >= 3, "expected fortune 3 ore bonus >= 3, got max {max_drop}");
        assert!(total > 600, "expected fortune 3 diamond mean > 1.5, got {}", total as f32 / 400.0);

        let gravel = state("minecraft:gravel");
        let flint_id = item("minecraft:flint");
        for _ in 0..50 {
            let drops = block_drops_with_stack(gravel, &pick3);
            assert_eq!(tuples(&drops), vec![(flint_id, 1)]);
        }

        let melon = state("minecraft:melon");
        let mut melon_max = 0i32;
        for _ in 0..100 {
            let drops = block_drops_with_stack(melon, &pick3);
            assert_eq!(drops.len(), 1);
            assert!(drops[0].count <= 9);
            melon_max = melon_max.max(drops[0].count);
        }
        assert_eq!(melon_max, 9, "fortune 3 melon should reach limit_count 9");

        let wheat = state("minecraft:wheat[age=7]");
        let seeds_id = item("minecraft:wheat_seeds");
        let seed_total: i32 = (0..200)
            .map(|_| {
                block_drops_with_stack(wheat, &pick3)
                    .iter()
                    .filter(|s| s.item == seeds_id)
                    .map(|s| s.count)
                    .sum::<i32>()
            })
            .sum();
        assert!(seed_total > 400, "fortune 3 wheat seeds expected > 2/break, got {}", seed_total as f32 / 200.0);
    }

    #[test]
    fn loot_custom_tool_component_controls_mining_speed_and_drops() {
        init();
        let c = components::ids();
        let stone = state("minecraft:stone");
        let diamond_ore = state("minecraft:diamond_ore");
        let mut stick = Stack::new(item("minecraft:stick"), 1);
        assert!(block_drops_with_stack(stone, &stick).is_empty());
        let bare_prog = destroy_progress_with_tool(stone, &DigContext::basic(stick.item), &stick);

        stick.set_component_nbt(
            c.tool,
            Tag::compound()
                .with(
                    "rules",
                    Tag::List(vec![Tag::compound()
                        .with("blocks", Tag::String("#minecraft:mineable/pickaxe".into()))
                        .with("speed", Tag::Float(10.0))
                        .with("correct_for_drops", Tag::bool(true))]),
                )
                .with("default_mining_speed", Tag::Float(1.0))
                .with("damage_per_block", Tag::Int(2)),
        );
        assert!(tool_correct_for_stack(stone, &stick));
        assert!(tool_correct_for_stack(diamond_ore, &stick));
        assert_eq!(
            tuples(&block_drops_with_stack(stone, &stick)),
            vec![(item("minecraft:cobblestone"), 1)]
        );
        assert_eq!(
            tuples(&block_drops_with_stack(diamond_ore, &stick)),
            vec![(item("minecraft:diamond"), 1)]
        );
        let fast_prog = destroy_progress_with_tool(stone, &DigContext::basic(stick.item), &stick);
        assert!(fast_prog > bare_prog * 20.0, "custom tool speed+harvest should boost progress: {bare_prog} -> {fast_prog}");

        let mut broken_pick = Stack::new(item("minecraft:diamond_pickaxe"), 1);
        broken_pick.remove_component(c.tool);
        assert!(!tool_correct_for_stack(stone, &broken_pick));
        assert!(block_drops_with_stack(stone, &broken_pick).is_empty());
    }

    #[test]
    fn loot_explosion_survives_and_decay_probabilistic() {
        init();
        let stone = state("minecraft:stone");
        let mut buf = Vec::new();
        let mut drops = 0;
        for _ in 0..400 {
            block_drops_explosion_into(stone, 4.0, &mut buf);
            if !buf.is_empty() {
                drops += 1;
            }
        }
        assert!(drops > 40 && drops < 180, "expected ~25% explosion survival, got {drops}/400");
    }

    #[test]
    fn loot_copy_state_preserves_bee_nest_honey_level() {
        init();
        let c = components::ids();
        let mut pick = Stack::new(item("minecraft:diamond_pickaxe"), 1);
        pick.set_component_nbt(c.enchantments, Tag::compound().with("minecraft:silk_touch", Tag::Int(1)));
        let nest = state("minecraft:bee_nest[honey_level=5]");
        let drops = block_drops_with_stack(nest, &pick);
        assert_eq!(drops.len(), 1);
        assert_eq!(drops[0].item, item("minecraft:bee_nest"));
        assert_eq!(
            drops[0].component_nbt(c.block_state).and_then(|t| t.get_str("honey_level")),
            Some("5")
        );
    }

    #[test]
    fn loot_sword_cobweb_speed_drops_and_block_entity_copy_components() {
        init();
        let sword_id = item("minecraft:diamond_sword");
        let sword = Stack::new(sword_id, 1);
        let cobweb = state("minecraft:cobweb");
        let bamboo = state("minecraft:bamboo");
        let melon = state("minecraft:melon");
        assert!(tool_correct_for_stack(cobweb, &sword));
        let web_prog = destroy_progress_with_tool(cobweb, &DigContext::basic(sword_id), &sword);
        assert!((web_prog - 0.125).abs() < 1e-5, "expected 0.125, got {web_prog}");
        assert_eq!(tuples(&block_drops_with_stack(cobweb, &sword)), vec![(item("minecraft:string"), 1)]);
        assert!(destroy_progress_with_tool(bamboo, &DigContext::basic(sword_id), &sword) >= 1.0);
        let melon_sword = destroy_progress_with_tool(melon, &DigContext::basic(sword_id), &sword);
        let melon_hand = destroy_progress(melon, 0);
        assert!((melon_sword - melon_hand * 1.5).abs() < 1e-5);

        let c = components::ids();
        let mut be_patch = components::ComponentPatch::default();
        be_patch.set_nbt(c.custom_name, Tag::String("\"Stash\"".into()));
        let shulker = state("minecraft:shulker_box");
        let pick = Stack::new(item("minecraft:diamond_pickaxe"), 1);
        let drops = block_drops_with_be(shulker, &pick, Some(&be_patch), None);
        assert_eq!(drops.len(), 1);
        assert_eq!(drops[0].component_nbt(c.custom_name), Some(&Tag::String("\"Stash\"".into())));
    }
}
