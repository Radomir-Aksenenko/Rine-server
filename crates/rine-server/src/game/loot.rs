//! Block loot-table evaluation for vanilla 26.3 (`rine_data::raw::BLOCK_LOOT`).
//!
//! The JSON is parsed once (see [`loot`]) into compact trees indexed by block
//! index. Supports full `Stack` tool evaluation (`minecraft:silk_touch`,
//! `minecraft:fortune` via `apply_bonus`/`table_bonus`, `minecraft:tool` rules,
//! `match_tool` enchantment/component predicates, `survives_explosion`,
//! `explosion_decay`, and `copy_state`) with zero heap allocations on plain tools.

use crate::components::{self, item_behavior::ComponentOverride};
use crate::stack::Stack;
use ahash::AHashMap;
use rine_data::blocks::flag;
use rine_data::Data;
use rine_protocol::nbt::Tag;
use serde_json::{Map, Value};
use std::cell::Cell;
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
// Compiled representation
// ---------------------------------------------------------------------------

/// Tool kinds, in the order of `TOOL_KINDS`.
const KIND_SWORD: usize = 4;
const TOOL_KINDS: [(&str, &str, &str); 5] = [
    ("minecraft:pickaxes", "_pickaxe", "minecraft:mineable/pickaxe"),
    ("minecraft:axes", "_axe", "minecraft:mineable/axe"),
    ("minecraft:shovels", "_shovel", "minecraft:mineable/shovel"),
    ("minecraft:hoes", "_hoe", "minecraft:mineable/hoe"),
    ("minecraft:swords", "_sword", "minecraft:sword_efficient"),
];

/// Tool tiers (name prefix, block tag of blocks this tier cannot harvest).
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
    /// Indexed by block index (`BlockState::block`); `None` = no loot table.
    tables: Vec<Option<Table>>,
    /// Indexed by item id.
    tools: Vec<ToolInfo>,
    /// Sorted block indices per tool kind (`TOOL_KINDS`).
    mineable: Vec<Vec<u32>>,
    /// Sorted block indices per tier (`TIERS`).
    incorrect: Vec<Vec<u32>>,
    /// Sorted block indices the shears speed up.
    shears_blocks: Vec<u32>,
    /// Item id of `minecraft:shears`, `u32::MAX` if absent.
    shears: u32,
    /// Shears mining speed per block index (minor 2, major 5, extreme 15).
    shears_speed: AHashMap<u32, f32>,
    /// Block index of `minecraft:cobweb` (swords mine at 15.0 and harvest drops).
    cobweb_block: u32,
    /// Sorted block indices in `#minecraft:sword_instantly_mines` (bamboo, bamboo_sapling).
    sword_instant_blocks: Vec<u32>,
}

static LOOT: OnceLock<Loot> = OnceLock::new();

fn loot() -> &'static Loot {
    LOOT.get_or_init(|| Loot::build(rine_data::get()))
}

impl Loot {
    fn build(d: &Data) -> Loot {
        let items: AHashMap<String, u32> = d.items.items.iter().map(|i| (i.name.clone(), i.id)).collect();
        let b = Builder { d, items: &items };

        let raw: Map<String, Value> =
            serde_json::from_str(rine_data::raw::BLOCK_LOOT).expect("block_loot.json");
        let mut tables: Vec<Option<Table>> = (0..d.blocks.blocks.len()).map(|_| None).collect();
        for (name, v) in &raw {
            if let Some(&idx) = d.blocks.by_name.get(name.as_str()) {
                tables[idx as usize] = Some(b.table(v));
            }
        }

        let mut tools = vec![ToolInfo::default(); d.items.items.len()];
        for it in &d.items.items {
            if let Some(slot) = tools.get_mut(it.id as usize) {
                *slot = tool_info(d, &it.name);
            }
        }

        let mineable = TOOL_KINDS
            .iter()
            .map(|k| b.block_names(tag_members(d, "minecraft:block", k.2)))
            .collect();
        let incorrect = TIERS
            .iter()
            .map(|t| b.block_names(tag_members(d, "minecraft:block", t.1)))
            .collect();
        let shears_blocks = sorted(
            SHEARS_TAGS
                .iter()
                .flat_map(|t| b.block_names(tag_members(d, "minecraft:block", t)))
                .collect(),
        );
        let shears = items.get("minecraft:shears").copied().unwrap_or(u32::MAX);

        let mut shears_speed = AHashMap::new();
        for (t, sp) in SHEARS_TAGS.iter().zip([2.0f32, 5.0, 15.0]) {
            for blk in b.block_names(tag_members(d, "minecraft:block", t)) {
                shears_speed.insert(blk, sp);
            }
        }
        let cobweb_block = d.blocks.by_name.get("minecraft:cobweb").copied().unwrap_or(u32::MAX);
        let sword_instant_blocks = b.block_names(tag_members(d, "minecraft:block", "minecraft:sword_instantly_mines"));
        Loot { tables, tools, mineable, incorrect, shears_blocks, shears, shears_speed, cobweb_block, sword_instant_blocks }
    }

    /// Whether `tool` may harvest `block` when the block requires a correct tool.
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

    /// Whether `tool` stack may harvest `block` (respects `minecraft:tool` override).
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
        let Some(Some(table)) = self.tables.get(block as usize) else {
            return;
        };
        // Vanilla `BlockBehaviour.onExplosionHit` calls `Block.getDrops` directly without
        // `Player.hasCorrectToolForDrops`, so explosions drop `TOOL_REQUIRED` blocks (e.g. stone).
        if explosion_radius.is_none()
            && d.blocks.has(state, flag::TOOL_REQUIRED)
            && !self.tool_correct_stack(d, block, tool)
        {
            return;
        }
        let ctx = Ctx { d, state, block, tool, shears: self.shears, explosion_radius, be_components, be_nbt };
        table.run(&ctx, out);
        out.retain(|s| !s.is_empty());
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
                            // Vanilla `ToolMaterial.applySwordProperties`: cobweb 15.0, sword_instantly_mines MAX, sword_efficient 1.5.
                            if block == self.cobweb_block {
                                speed = 15.0;
                            } else if self.sword_instant_blocks.binary_search(&block).is_ok() {
                                speed = f32::MAX;
                            } else if self.mineable[kind].binary_search(&block).is_ok() {
                                speed = 1.5;
                            }
                        } else if self.mineable[kind].binary_search(&block).is_ok() {
                            // wooden, stone, copper, iron, golden, diamond, netherite
                            const SPEED: [f32; 7] = [2.0, 4.0, 5.0, 6.0, 12.0, 8.0, 9.0];
                            speed = info.tier.map(|t| SPEED[t]).unwrap_or(1.0);
                        }
                    }
                }
            }
        }
        // Vanilla `Player.getDestroySpeed`
        if speed > 1.0 {
            speed += ctx.mining_efficiency;
        }
        if let Some(amp) = ctx.dig_speed_amp {
            speed *= 1.0 + (amp + 1) as f32 * 0.2;
        }
        if let Some(amp) = ctx.mining_fatigue_amp {
            // Vanilla 26.3 `Player.getDestroySpeed`: `(float)Math.pow(0.3, amplifier + 1)`.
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

fn as_list(v: &Value) -> Vec<&Value> {
    match v {
        Value::Array(a) => a.iter().collect(),
        _ => vec![v],
    }
}

/// Values of the first present keys, flattening arrays.
fn fields_list<'a>(o: &'a Map<String, Value>, keys: &[&str]) -> Vec<&'a Value> {
    let mut out = Vec::new();
    for k in keys {
        if let Some(v) = o.get(*k) {
            out.extend(as_list(v));
        }
    }
    out
}

struct Builder<'a> {
    d: &'a Data,
    items: &'a AHashMap<String, u32>,
}

impl Builder<'_> {
    fn block_names(&self, names: &[String]) -> Vec<u32> {
        sorted(names.iter().filter_map(|n| self.d.blocks.by_name.get(n.as_str()).copied()).collect())
    }

    fn item_names(&self, names: &[String]) -> Vec<u32> {
        sorted(names.iter().filter_map(|n| self.items.get(n.as_str()).copied()).collect())
    }

    /// Block indices from a name, `#tag`, or list of either.
    fn block_ids(&self, v: &Value) -> Vec<u32> {
        let mut out = Vec::new();
        for s in as_list(v).into_iter().filter_map(Value::as_str) {
            if let Some(tag) = s.strip_prefix('#') {
                out.extend(self.block_names(tag_members(self.d, "minecraft:block", tag)));
            } else if let Some(&i) = self.d.blocks.by_name.get(s) {
                out.push(i);
            }
        }
        sorted(out)
    }

    /// Item ids from a name, `#tag`, or list of either.
    fn item_ids(&self, v: &Value) -> Vec<u32> {
        let mut out = Vec::new();
        for s in as_list(v).into_iter().filter_map(Value::as_str) {
            if let Some(tag) = s.strip_prefix('#') {
                out.extend(self.item_names(tag_members(self.d, "minecraft:item", tag)));
            } else if let Some(&i) = self.items.get(s) {
                out.push(i);
            }
        }
        sorted(out)
    }

    fn table(&self, v: &Value) -> Table {
        let Some(o) = v.as_object() else {
            return Table::default();
        };
        Table {
            pools: o.get("pools").map(as_list).unwrap_or_default().into_iter().map(|p| self.pool(p)).collect(),
            funcs: self.funcs(o),
        }
    }

    fn pool(&self, v: &Value) -> Pool {
        let Some(o) = v.as_object() else {
            return Pool::default();
        };
        Pool {
            rolls: o.get("rolls").map(provider).unwrap_or_default(),
            conds: self.conds(o),
            funcs: self.funcs(o),
            entries: o.get("entries").map(as_list).unwrap_or_default().into_iter().map(|e| self.entry(e)).collect(),
        }
    }

    fn children(&self, o: &Map<String, Value>) -> Vec<Entry> {
        o.get("children")
            .or_else(|| o.get("entries"))
            .map(as_list)
            .unwrap_or_default()
            .into_iter()
            .map(|e| self.entry(e))
            .collect()
    }

    fn entry(&self, v: &Value) -> Entry {
        let Some(o) = v.as_object() else {
            return Entry::new(Kind::Empty);
        };
        let kind = match o.get("type").and_then(Value::as_str).unwrap_or("") {
            "minecraft:item" => o
                .get("name")
                .and_then(Value::as_str)
                .and_then(|n| self.items.get(n).copied())
                .map_or(Kind::Empty, Kind::Item),
            "minecraft:tag" => match o.get("name").and_then(Value::as_str) {
                Some(n) => Kind::Tag(self.item_names(tag_members(self.d, "minecraft:item", n.trim_start_matches('#')))),
                None => Kind::Empty,
            },
            "minecraft:alternatives" => Kind::Alt(self.children(o)),
            "minecraft:group" => Kind::Group(self.children(o)),
            "minecraft:sequence" => Kind::Seq(self.children(o)),
            // loot_table, dynamic (container contents) and unknown types are not evaluated.
            _ => Kind::Empty,
        };
        Entry {
            conds: self.conds(o),
            funcs: self.funcs(o),
            weight: o.get("weight").and_then(Value::as_u64).unwrap_or(1) as u32,
            kind,
        }
    }

    fn conds(&self, o: &Map<String, Value>) -> Vec<Cond> {
        fields_list(o, &["condition", "conditions"]).into_iter().map(|c| self.cond(c)).collect()
    }

    fn funcs(&self, o: &Map<String, Value>) -> Vec<Func> {
        fields_list(o, &["modifier", "functions"]).into_iter().map(|f| self.func(f)).collect()
    }

    fn terms(&self, o: &Map<String, Value>) -> Vec<Cond> {
        o.get("terms").map(as_list).unwrap_or_default().into_iter().map(|t| self.cond(t)).collect()
    }

    fn cond(&self, v: &Value) -> Cond {
        // String form refers to a built-in predicate by id (26.3 `minecraft:tool/*`).
        if let Some(s) = v.as_str() {
            return match s {
                "minecraft:tool/can_shear" => Cond::ToolIsShears,
                "minecraft:tool/can_silk_touch" => Cond::ToolEnchant {
                    enchant: "silk_touch".to_string(),
                    min: 1,
                    max: None,
                    stored: false,
                },
                _ => Cond::Never,
            };
        }
        let Some(o) = v.as_object() else {
            return Cond::Never;
        };
        let num = |k: &str| o.get(k).and_then(Value::as_f64);
        match o.get("type").and_then(Value::as_str).unwrap_or("") {
            "minecraft:survives_explosion" => Cond::SurvivesExplosion,
            "minecraft:inverted" => match o.get("term") {
                Some(t) => Cond::Not(Box::new(self.cond(t))),
                None => Cond::Never,
            },
            "minecraft:any_of" => Cond::Any(self.terms(o)),
            "minecraft:all_of" => Cond::All(self.terms(o)),
            "minecraft:random_chance" => Cond::Chance(num("chance").unwrap_or(0.0) as f32),
            "minecraft:random_chance_with_enchanted_bonus" => {
                let unenchanted = num("unenchanted_chance").unwrap_or(0.0) as f32;
                let enchant = o
                    .get("enchantment")
                    .and_then(Value::as_str)
                    .map(|s| s.strip_prefix("minecraft:").unwrap_or(s).to_string())
                    .unwrap_or_default();
                let (base, per_level) = match o.get("enchanted_chance") {
                    Some(Value::Number(n)) => (n.as_f64().unwrap_or(0.0) as f32, 0.0),
                    Some(Value::Object(ec)) => (
                        ec.get("base").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                        ec.get("per_level_above_first").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    ),
                    _ => (unenchanted, 0.0),
                };
                Cond::ChanceWithBonus { unenchanted, enchant, base, per_level }
            }
            "minecraft:table_bonus" => {
                let enchant = o
                    .get("enchantment")
                    .and_then(Value::as_str)
                    .map(|s| s.strip_prefix("minecraft:").unwrap_or(s).to_string())
                    .unwrap_or_default();
                let chances: Vec<f32> = o
                    .get("chances")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_f64).map(|x| x as f32).collect())
                    .unwrap_or_default();
                Cond::TableBonus { enchant, chances }
            }
            "minecraft:match_block" | "minecraft:block_state_property" => {
                let blocks = o.get("blocks").or_else(|| o.get("block")).map(|b| self.block_ids(b));
                let props = o
                    .get("state")
                    .or_else(|| o.get("properties"))
                    .and_then(Value::as_object)
                    .map(|m| {
                        m.iter()
                            .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                            .collect()
                    })
                    .unwrap_or_default();
                Cond::Block { blocks, props }
            }
            "minecraft:match_tool" => {
                let pred = o.get("predicate").and_then(Value::as_object);
                let items = pred.and_then(|p| p.get("items")).map(|v| self.item_ids(v));
                let mut enchants = Vec::new();
                let mut required_comps = Vec::new();
                if let Some(p) = pred {
                    if let Some(preds) = p.get("predicates").and_then(Value::as_object) {
                        for (pk, pv) in preds {
                            let stored = pk == "minecraft:stored_enchantments" || pk == "stored_enchantments";
                            if stored || pk == "minecraft:enchantments" || pk == "enchantments" {
                                if let Some(arr) = pv.as_array() {
                                    for e in arr {
                                        let Some(eo) = e.as_object() else { continue };
                                        let ench = eo
                                            .get("enchantments")
                                            .and_then(Value::as_str)
                                            .map(|s| s.strip_prefix("minecraft:").unwrap_or(s).to_string())
                                            .unwrap_or_default();
                                        let (min, max) = match eo.get("levels") {
                                            Some(Value::Number(n)) => {
                                                let v = n.as_i64().unwrap_or(1) as i32;
                                                (v, Some(v))
                                            }
                                            Some(Value::Object(lo)) => (
                                                lo.get("min").and_then(Value::as_i64).map_or(1, |x| x as i32),
                                                lo.get("max").and_then(Value::as_i64).map(|x| x as i32),
                                            ),
                                            _ => (1, None),
                                        };
                                        if !ench.is_empty() {
                                            enchants.push((ench, min, max, stored));
                                        }
                                    }
                                }
                            } else {
                                return Cond::Never;
                            }
                        }
                    }
                    if let Some(comps) = p.get("components").and_then(Value::as_object) {
                        let reg = self.d.registries.reg("minecraft:data_component_type");
                        for ck in comps.keys() {
                            if let Some(cid) = reg.id_with_default_ns(ck) {
                                required_comps.push(cid);
                            } else {
                                return Cond::Never;
                            }
                        }
                    }
                }
                Cond::Tool { items, enchants, required_comps }
            }
            // "this" is the breaking player; other entities are absent.
            "minecraft:entity_properties" => {
                if o.get("entity").and_then(Value::as_str) == Some("this") {
                    Cond::Always
                } else {
                    Cond::Never
                }
            }
            _ => Cond::Never,
        }
    }

    fn func(&self, v: &Value) -> Func {
        let Some(o) = v.as_object() else {
            return Func { conds: Vec::new(), op: Op::Noop };
        };
        let op = match o.get("type").and_then(Value::as_str).unwrap_or("") {
            "minecraft:set_count" => Op::SetCount {
                count: o.get("count").map(provider).unwrap_or(Provider::Const(1)),
                add: o.get("add").and_then(Value::as_bool).unwrap_or(false),
            },
            "minecraft:limit_count" => {
                let lim = o.get("limit").and_then(Value::as_object);
                let bound = |k: &str| {
                    lim.and_then(|l| l.get(k)).and_then(Value::as_f64).map(|x| x as i32)
                };
                Op::LimitCount { min: bound("min"), max: bound("max") }
            }
            "minecraft:apply_bonus" => {
                let enchant = o
                    .get("enchantment")
                    .and_then(Value::as_str)
                    .map(|s| s.strip_prefix("minecraft:").unwrap_or(s).to_string())
                    .unwrap_or_default();
                let params = o.get("parameters").and_then(Value::as_object);
                let formula = match o.get("formula").and_then(Value::as_str).unwrap_or("") {
                    "minecraft:ore_drops" | "ore_drops" => Some(BonusFormula::OreDrops),
                    "minecraft:binomial_with_bonus_count" | "binomial_with_bonus_count" => {
                        let extra = params.and_then(|p| p.get("extra")).and_then(Value::as_i64).unwrap_or(0) as i32;
                        let probability = params.and_then(|p| p.get("probability")).and_then(Value::as_f64).unwrap_or(0.0) as f32;
                        Some(BonusFormula::BinomialWithBonusCount { extra, probability })
                    }
                    "minecraft:uniform_bonus_count" | "uniform_bonus_count" => {
                        let bonus_multiplier = params.and_then(|p| p.get("bonusMultiplier")).and_then(Value::as_i64).unwrap_or(1) as i32;
                        Some(BonusFormula::UniformBonusCount { bonus_multiplier })
                    }
                    _ => None,
                };
                match formula {
                    Some(f) if !enchant.is_empty() => Op::ApplyBonus { enchant, formula: f },
                    _ => Op::Noop,
                }
            }
            "minecraft:explosion_decay" => Op::ExplosionDecay,
            "minecraft:copy_state" => {
                let block = o
                    .get("block")
                    .and_then(Value::as_str)
                    .and_then(|n| self.d.blocks.by_name.get(n).copied());
                let properties: Vec<String> = o
                    .get("properties")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default();
                if let Some(block) = block {
                    Op::CopyState { block, properties }
                } else {
                    Op::Noop
                }
            }
            "minecraft:copy_components" => {
                let reg = self.d.registries.reg("minecraft:data_component_type");
                let include = o.get("include").and_then(Value::as_array).map(|a| {
                    a.iter().filter_map(Value::as_str).filter_map(|s| reg.id_with_default_ns(s)).collect()
                });
                let exclude = o
                    .get("exclude")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).filter_map(|s| reg.id_with_default_ns(s)).collect())
                    .unwrap_or_default();
                Op::CopyComponents { include, exclude }
            }
            "minecraft:copy_name" => Op::CopyName,
            "minecraft:set_contents" => {
                let reg = self.d.registries.reg("minecraft:data_component_type");
                let component = o
                    .get("component")
                    .and_then(Value::as_str)
                    .and_then(|s| reg.id_with_default_ns(s))
                    .unwrap_or_else(|| components::ids().container);
                let entries = o
                    .get("entries")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().map(|e| self.entry(e)).collect())
                    .unwrap_or_default();
                Op::SetContents { component, entries }
            }
            "minecraft:copy_custom_data" => {
                let ops = o
                    .get("ops")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|e| Some((e.get("source")?.as_str()?.to_string(), e.get("target")?.as_str()?.to_string())))
                            .collect()
                    })
                    .unwrap_or_default();
                Op::CopyCustomData { ops }
            }
            "minecraft:set_components" => Op::SetComponents {
                patch_nbt: o.get("components").map(components::loot_cond::json_to_tag).unwrap_or_else(Tag::compound),
            },
            _ => Op::Noop,
        };
        Func { conds: self.conds(o), op }
    }
}

fn provider(v: &Value) -> Provider {
    if let Some(n) = v.as_f64() {
        return Provider::Const(n as i32);
    }
    let Some(o) = v.as_object() else {
        return Provider::Const(1);
    };
    let f = |k: &str| o.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    match o.get("type").and_then(Value::as_str).unwrap_or("") {
        "minecraft:uniform" => Provider::Uniform(f("min") as i32, f("max") as i32),
        "minecraft:binomial" => Provider::Binomial(f("n") as u32, f("p") as f32),
        "minecraft:constant" => Provider::Const(f("value") as i32),
        _ => Provider::Const(1),
    }
}

#[derive(Clone, Copy)]
enum Provider {
    Const(i32),
    Uniform(i32, i32),
    Binomial(u32, f32),
}

impl Default for Provider {
    fn default() -> Self {
        Provider::Const(1)
    }
}

impl Provider {
    fn sample(&self) -> i32 {
        match *self {
            Provider::Const(c) => c,
            Provider::Uniform(lo, hi) => {
                if hi <= lo {
                    lo
                } else {
                    lo + rand_below((hi - lo) as u32 + 1) as i32
                }
            }
            Provider::Binomial(n, p) => (0..n).filter(|_| rand_f32() < p).count() as i32,
        }
    }
}

#[derive(Default)]
struct Table {
    pools: Vec<Pool>,
    funcs: Vec<Func>,
}

#[derive(Default)]
struct Pool {
    rolls: Provider,
    conds: Vec<Cond>,
    funcs: Vec<Func>,
    entries: Vec<Entry>,
}

struct Entry {
    conds: Vec<Cond>,
    funcs: Vec<Func>,
    weight: u32,
    kind: Kind,
}

enum Kind {
    Item(u32),
    /// Item ids of a tag; one is picked uniformly.
    Tag(Vec<u32>),
    /// First child whose conditions pass.
    Alt(Vec<Entry>),
    /// Every child whose conditions pass.
    Group(Vec<Entry>),
    /// Children in order, stopping at the first failing one.
    Seq(Vec<Entry>),
    Empty,
}

impl Default for Kind {
    fn default() -> Self {
        Kind::Empty
    }
}

impl Entry {
    fn new(kind: Kind) -> Self {
        Entry { conds: Vec::new(), funcs: Vec::new(), weight: 1, kind }
    }

    /// Emit this entry's stacks. The entry's own conditions were checked by the caller.
    fn gen(&self, ctx: &Ctx<'_>, out: &mut Vec<Stack>) {
        let start = out.len();
        match &self.kind {
            Kind::Item(id) => out.push(Stack::new(*id, 1)),
            Kind::Tag(ids) => {
                if !ids.is_empty() {
                    let id = ids[rand_below(ids.len() as u32) as usize];
                    out.push(Stack::new(id, 1));
                }
            }
            Kind::Alt(ch) => {
                if let Some(c) = ch.iter().find(|c| pass(&c.conds, ctx)) {
                    c.gen(ctx, out);
                }
            }
            Kind::Group(ch) => {
                for c in ch.iter().filter(|c| pass(&c.conds, ctx)) {
                    c.gen(ctx, out);
                }
            }
            Kind::Seq(ch) => {
                for c in ch {
                    if !pass(&c.conds, ctx) {
                        break;
                    }
                    c.gen(ctx, out);
                }
            }
            Kind::Empty => {}
        }
        apply_all(&self.funcs, ctx, &mut out[start..]);
    }
}

impl Table {
    fn run(&self, ctx: &Ctx<'_>, out: &mut Vec<Stack>) {
        let start = out.len();
        for p in &self.pools {
            p.run(ctx, out);
        }
        apply_all(&self.funcs, ctx, &mut out[start..]);
    }
}

impl Pool {
    fn run(&self, ctx: &Ctx<'_>, out: &mut Vec<Stack>) {
        if !pass(&self.conds, ctx) {
            return;
        }
        let start = out.len();
        let rolls = self.rolls.sample();
        if self.entries.len() == 1 {
            let entry = &self.entries[0];
            for _ in 0..rolls {
                if entry.weight > 0 && pass(&entry.conds, ctx) {
                    let _ = rand_below(entry.weight);
                    entry.gen(ctx, out);
                }
            }
            apply_all(&self.funcs, ctx, &mut out[start..]);
            return;
        }
        let mut stack_cands = [0usize; 16];
        let mut heap_cands = Vec::new();
        for _ in 0..rolls {
            let cands: &[usize] = if self.entries.len() <= stack_cands.len() {
                let mut len = 0usize;
                for (i, e) in self.entries.iter().enumerate() {
                    if pass(&e.conds, ctx) {
                        stack_cands[len] = i;
                        len += 1;
                    }
                }
                &stack_cands[..len]
            } else {
                heap_cands.clear();
                heap_cands.extend((0..self.entries.len()).filter(|&i| pass(&self.entries[i].conds, ctx)));
                &heap_cands
            };
            let total: u32 = cands.iter().map(|&i| self.entries[i].weight).sum();
            if total == 0 {
                continue;
            }
            let mut r = rand_below(total);
            let mut chosen = cands[0];
            for &i in cands {
                let w = self.entries[i].weight;
                if r < w {
                    chosen = i;
                    break;
                }
                r -= w;
            }
            self.entries[chosen].gen(ctx, out);
        }
        apply_all(&self.funcs, ctx, &mut out[start..]);
    }
}

struct Func {
    conds: Vec<Cond>,
    op: Op,
}

#[derive(Clone, Copy)]
enum BonusFormula {
    OreDrops,
    BinomialWithBonusCount { extra: i32, probability: f32 },
    UniformBonusCount { bonus_multiplier: i32 },
}

enum Op {
    SetCount { count: Provider, add: bool },
    LimitCount { min: Option<i32>, max: Option<i32> },
    ApplyBonus { enchant: String, formula: BonusFormula },
    ExplosionDecay,
    CopyState { block: u32, properties: Vec<String> },
    CopyComponents { include: Option<Vec<u32>>, exclude: Vec<u32> },
    CopyName,
    SetContents { component: u32, entries: Vec<Entry> },
    CopyCustomData { ops: Vec<(String, String)> },
    SetComponents { patch_nbt: Tag },
    Noop,
}

/// Zero-allocation enchantment level reader on `Stack` (`minecraft:enchantments` or `stored_enchantments`).
#[inline]
fn stack_enchant_level(stack: &Stack, short_name: &str, stored: bool) -> i32 {
    if stack.is_empty() || stack.patch.is_none() {
        return 0;
    }
    let cid = if stored {
        components::ids().stored_enchantments
    } else {
        components::ids().enchantments
    };
    let Some(Tag::Compound(fields)) = stack.component_nbt(cid) else {
        return 0;
    };
    for (k, v) in fields {
        let ks = k.strip_prefix("minecraft:").unwrap_or(k.as_str());
        if ks == short_name {
            return v.as_int().unwrap_or(0).max(0);
        }
    }
    0
}

impl Func {
    fn apply(&self, s: &mut Stack, ctx: &Ctx<'_>) {
        if !pass(&self.conds, ctx) {
            return;
        }
        match &self.op {
            Op::SetCount { count, add } => {
                let n = count.sample();
                s.count = if *add { s.count.saturating_add(n) } else { n };
            }
            Op::LimitCount { min, max } => {
                if let Some(m) = min {
                    s.count = s.count.max(*m);
                }
                if let Some(m) = max {
                    s.count = s.count.min(*m);
                }
            }
            Op::ApplyBonus { enchant, formula } => {
                let lvl = stack_enchant_level(ctx.tool, enchant, false);
                match *formula {
                    BonusFormula::OreDrops => {
                        if lvl > 0 {
                            let bonus = (rand_below((lvl + 2) as u32) as i32 - 1).max(0);
                            s.count = s.count.saturating_mul(bonus + 1);
                        }
                    }
                    BonusFormula::BinomialWithBonusCount { extra, probability } => {
                        let rounds = lvl.saturating_add(extra).max(0);
                        for _ in 0..rounds {
                            if rand_f32() < probability {
                                s.count = s.count.saturating_add(1);
                            }
                        }
                    }
                    BonusFormula::UniformBonusCount { bonus_multiplier } => {
                        let bound = bonus_multiplier.saturating_mul(lvl).saturating_add(1).max(1) as u32;
                        s.count = s.count.saturating_add(rand_below(bound) as i32);
                    }
                }
            }
            Op::ExplosionDecay => {
                if let Some(radius) = ctx.explosion_radius {
                    let prob = if radius > 0.0 { 1.0 / radius } else { 0.0 };
                    let mut kept = 0i32;
                    for _ in 0..s.count.max(0) {
                        if rand_f32() <= prob {
                            kept += 1;
                        }
                    }
                    s.count = kept;
                }
            }
            Op::CopyState { block, properties } => {
                if ctx.block == *block && !properties.is_empty() && !s.is_empty() {
                    let cid = components::ids().block_state;
                    let mut comp = match s.component_nbt(cid) {
                        Some(Tag::Compound(existing)) => existing.clone(),
                        _ => Vec::new(),
                    };
                    for prop in properties {
                        if let Some(val) = ctx.d.blocks.get_prop(ctx.state, prop) {
                            if let Some((_, slot)) = comp.iter_mut().find(|(k, _)| k == prop) {
                                *slot = Tag::String(val.to_string());
                            } else {
                                comp.push((prop.clone(), Tag::String(val.to_string())));
                            }
                        }
                    }
                    if !comp.is_empty() {
                        s.set_component_nbt(cid, Tag::Compound(comp));
                    }
                }
            }
            Op::CopyComponents { include, exclude } => {
                let allows = |ty: u32| !exclude.contains(&ty) && include.as_ref().is_none_or(|inc| inc.contains(&ty));
                if let Some(src) = ctx.be_components {
                    let p = s.patch.get_or_insert_with(|| std::sync::Arc::new(components::ComponentPatch::default()));
                    std::sync::Arc::make_mut(p).merge_added_from(src, allows);
                } else if let Some(be) = ctx.be_nbt {
                    if let Some(ctag) = be.get("components") {
                        let (_, parsed) = components::patch_from_nbt(ctag);
                        if let Some(src) = parsed {
                            let p = s.patch.get_or_insert_with(|| std::sync::Arc::new(components::ComponentPatch::default()));
                            std::sync::Arc::make_mut(p).merge_added_from(&src, allows);
                        }
                    }
                    let cn_id = components::ids().custom_name;
                    if allows(cn_id) {
                        if let Some(cn) = be.get("CustomName") {
                            s.set_component_nbt(cn_id, cn.clone());
                        }
                    }
                }
            }
            Op::CopyName => {
                let cn_id = components::ids().custom_name;
                if let Some(cn) = ctx.be_nbt.and_then(|t| t.get("CustomName")) {
                    s.set_component_nbt(cn_id, cn.clone());
                } else if let Some(cn) = ctx.be_components.and_then(|p| p.get_nbt(cn_id)) {
                    s.set_component_nbt(cn_id, cn.clone());
                }
            }
            Op::SetContents { component, entries } => {
                let mut generated = Vec::new();
                for e in entries {
                    if pass(&e.conds, ctx) {
                        e.gen(ctx, &mut generated);
                    }
                }
                let c = components::ids();
                if *component == c.container && !generated.is_empty() {
                    let slots: Vec<Option<components::ItemTemplate>> = generated.iter().map(stack_to_template).map(Some).collect();
                    let p = s.patch.get_or_insert_with(|| std::sync::Arc::new(components::ComponentPatch::default()));
                    std::sync::Arc::make_mut(p).set_container(c.container, std::sync::Arc::new(components::ContainerContents::from_slots(slots)));
                }
            }
            Op::CopyCustomData { ops } => {
                if let Some(src) = ctx.be_nbt {
                    let cid = components::ids().custom_data;
                    let mut cd = match s.component_nbt(cid) {
                        Some(Tag::Compound(existing)) => existing.clone(),
                        _ => Vec::new(),
                    };
                    for (skey, tkey) in ops {
                        let mut cur = Some(src);
                        for seg in skey.split('.') {
                            cur = cur.and_then(|t| t.get(seg));
                        }
                        if let Some(val) = cur {
                            if let Some((_, slot)) = cd.iter_mut().find(|(k, _)| k == tkey) {
                                *slot = val.clone();
                            } else {
                                cd.push((tkey.clone(), val.clone()));
                            }
                        }
                    }
                    if !cd.is_empty() {
                        s.set_component_nbt(cid, Tag::Compound(cd));
                    }
                }
            }
            Op::SetComponents { patch_nbt } => {
                let (dmg, patch) = components::patch_from_nbt(patch_nbt);
                if dmg > 0 {
                    s.damage = dmg;
                }
                if let Some(src) = patch {
                    let p = s.patch.get_or_insert_with(|| std::sync::Arc::new(components::ComponentPatch::default()));
                    std::sync::Arc::make_mut(p).apply_patch(&src);
                }
            }
            Op::Noop => {}
        }
    }
}

fn apply_all(funcs: &[Func], ctx: &Ctx<'_>, stacks: &mut [Stack]) {
    if funcs.is_empty() {
        return;
    }
    for s in stacks.iter_mut() {
        for f in funcs {
            f.apply(s, ctx);
        }
    }
}

enum Cond {
    Always,
    Never,
    /// `ExplosionCondition`: survives with probability `1 / explosion_radius` when exploding.
    SurvivesExplosion,
    /// Tool is `minecraft:shears`.
    ToolIsShears,
    /// Tool carries enchantment within `[min, max]`.
    ToolEnchant { enchant: String, min: i32, max: Option<i32>, stored: bool },
    Not(Box<Cond>),
    Any(Vec<Cond>),
    All(Vec<Cond>),
    Chance(f32),
    ChanceWithBonus { unenchanted: f32, enchant: String, base: f32, per_level: f32 },
    TableBonus { enchant: String, chances: Vec<f32> },
    /// Broken block is in `blocks` (None = any) and has the given properties.
    Block { blocks: Option<Vec<u32>>, props: Vec<(String, String)> },
    /// Tool item matches items, enchantment predicates, and required components.
    Tool {
        items: Option<Vec<u32>>,
        enchants: Vec<(String, i32, Option<i32>, bool)>,
        required_comps: Vec<u32>,
    },
}

impl Cond {
    fn test(&self, ctx: &Ctx<'_>) -> bool {
        match self {
            Cond::Always => true,
            Cond::Never => false,
            Cond::SurvivesExplosion => match ctx.explosion_radius {
                Some(r) => r > 0.0 && rand_f32() < (1.0 / r),
                None => true,
            },
            Cond::ToolIsShears => ctx.tool.item == ctx.shears,
            Cond::ToolEnchant { enchant, min, max, stored } => {
                let lvl = stack_enchant_level(ctx.tool, enchant, *stored);
                lvl >= *min && max.map_or(true, |hi| lvl <= hi)
            }
            Cond::Not(c) => !c.test(ctx),
            Cond::Any(cs) => cs.iter().any(|c| c.test(ctx)),
            Cond::All(cs) => cs.iter().all(|c| c.test(ctx)),
            Cond::Chance(p) => rand_f32() < *p,
            Cond::ChanceWithBonus { unenchanted, enchant, base, per_level } => {
                let lvl = stack_enchant_level(ctx.tool, enchant, false);
                let p = if lvl == 0 {
                    *unenchanted
                } else {
                    *base + *per_level * (lvl - 1) as f32
                };
                rand_f32() < p
            }
            Cond::TableBonus { enchant, chances } => {
                if chances.is_empty() {
                    return false;
                }
                let lvl = stack_enchant_level(ctx.tool, enchant, false).max(0) as usize;
                let p = chances[lvl.min(chances.len() - 1)];
                rand_f32() < p
            }
            Cond::Block { blocks, props } => {
                blocks.as_ref().map_or(true, |s| s.binary_search(&ctx.block).is_ok())
                    && props
                        .iter()
                        .all(|(k, v)| ctx.d.blocks.get_prop(ctx.state, k) == Some(v.as_str()))
            }
            Cond::Tool { items, enchants, required_comps } => {
                if let Some(list) = items {
                    if list.binary_search(&ctx.tool.item).is_err() {
                        return false;
                    }
                }
                for (ench, min, max, stored) in enchants {
                    let lvl = stack_enchant_level(ctx.tool, ench, *stored);
                    if lvl < *min || max.is_some_and(|hi| lvl > hi) {
                        return false;
                    }
                }
                for &cid in required_comps {
                    if !ctx.tool.has_component(cid) {
                        return false;
                    }
                }
                true
            }
        }
    }
}

fn pass(conds: &[Cond], ctx: &Ctx<'_>) -> bool {
    conds.iter().all(|c| c.test(ctx))
}

struct Ctx<'a> {
    d: &'static Data,
    state: u16,
    /// Block index.
    block: u32,
    /// Breaking tool stack (`Stack::EMPTY` for empty hand).
    tool: &'a Stack,
    shears: u32,
    /// Optional explosion radius for `survives_explosion` and `explosion_decay`.
    explosion_radius: Option<f32>,
    /// Optional block-entity components for `copy_components` / `copy_name`.
    be_components: Option<&'a components::ComponentPatch>,
    /// Optional block-entity NBT for `copy_name` / `copy_custom_data` / `copy_components`.
    be_nbt: Option<&'a Tag>,
}

// ---------------------------------------------------------------------------
// RNG: per-thread xorshift64, seeded from the clock and a stack address.
// ---------------------------------------------------------------------------

thread_local! {
    static RNG: Cell<u64> = Cell::new(seed());
}

fn seed() -> u64 {
    let t = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let marker = 0u8;
    let addr = &marker as *const u8 as u64;
    let s = mix(t ^ addr.rotate_left(29));
    if s == 0 {
        1
    } else {
        s
    }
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

/// Uniform in `0..n`; `n` must be non-zero.
fn rand_below(n: u32) -> u32 {
    (next_u64() % n as u64) as u32
}

/// Uniform in `[0, 1)`.
fn rand_f32() -> f32 {
    (next_u64() >> 40) as f32 * (1.0 / 16_777_216.0)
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

        // 1. OreDrops: diamond_ore with fortune 3 yields 1..=4 diamonds, average ~2.2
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

        // 2. TableBonus: gravel with fortune 3 has 100% flint chance (chances = [0.1, 0.1428, 0.25, 1.0])
        let gravel = state("minecraft:gravel");
        let flint_id = item("minecraft:flint");
        for _ in 0..50 {
            let drops = block_drops_with_stack(gravel, &pick3);
            assert_eq!(tuples(&drops), vec![(flint_id, 1)]);
        }

        // 3. UniformBonusCount + LimitCount: melon with fortune 3 yields up to 9 slices
        let melon = state("minecraft:melon");
        let mut melon_max = 0i32;
        for _ in 0..100 {
            let drops = block_drops_with_stack(melon, &pick3);
            assert_eq!(drops.len(), 1);
            assert!(drops[0].count <= 9);
            melon_max = melon_max.max(drops[0].count);
        }
        assert_eq!(melon_max, 9, "fortune 3 melon should reach limit_count 9");

        // 4. BinomialWithBonusCount: mature wheat drops > 1 wheat_seeds on average with fortune 3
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

        // Removing minecraft:tool from a diamond pickaxe prevents harvesting stone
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
        // Expected ~100/400 (25% survival at radius 4.0)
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
        // Sword harvests cobweb at speed 15.0 (hardness 4.0 -> 15 / 4 / 30 = 0.125) and drops string
        assert!(tool_correct_for_stack(cobweb, &sword));
        let web_prog = destroy_progress_with_tool(cobweb, &DigContext::basic(sword_id), &sword);
        assert!((web_prog - 0.125).abs() < 1e-5, "expected 0.125, got {web_prog}");
        assert_eq!(tuples(&block_drops_with_stack(cobweb, &sword)), vec![(item("minecraft:string"), 1)]);
        // Sword instantly breaks bamboo and speeds up sword_efficient blocks (1.5x on melon)
        assert!(destroy_progress_with_tool(bamboo, &DigContext::basic(sword_id), &sword) >= 1.0);
        let melon_sword = destroy_progress_with_tool(melon, &DigContext::basic(sword_id), &sword);
        let melon_hand = destroy_progress(melon, 0);
        assert!((melon_sword - melon_hand * 1.5).abs() < 1e-5);

        // `copy_components` preserves `custom_name` on shulker_box via `block_drops_with_be`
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
