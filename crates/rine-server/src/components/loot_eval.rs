//! Vanilla 26.3 LootItemFunctions (42/42) and LootPool/LootTable evaluator (9/9 entry types).
//!
//! Companion to [super::loot_cond] (20/20 conditions + context/providers).

use super::loot_cond::{
    ensure_ns, fields_list, json_to_tag, rand_bound, rand_f32, resolve_item_ids, short_id,
    tpl_enchant_level, tpl_nbt, tpl_set_nbt,
};
pub use super::loot_cond::{CompiledCondition, LootEvalCtx, NumProvider};
use super::{ids, patch_from_nbt, ComponentPatch, ContainerContents, ItemTemplate, DYE_COLORS};
use rine_protocol::nbt::Tag;
use serde_json::{Map, Value};
use std::sync::{Arc, OnceLock};

// ------------------------------------------------------------------ 42 LootItemFunctions

#[derive(Clone, Copy, Debug)]
pub enum BonusFormula {
    OreDrops,
    BinomialWithBonusCount { extra: i32, probability: f32 },
    UniformBonusCount { bonus_multiplier: i32 },
}

/// Vanilla 26.3 enchantment metadata for `enchant_randomly` and `enchant_with_levels`.
struct EnchDef {
    name: &'static str,
    max_level: i32,
    weight: u32,
    is_curse: bool,
}

const LOOT_ENCHANTS: &[EnchDef] = &[
    EnchDef { name: "minecraft:protection", max_level: 4, weight: 10, is_curse: false },
    EnchDef { name: "minecraft:fire_protection", max_level: 4, weight: 5, is_curse: false },
    EnchDef { name: "minecraft:feather_falling", max_level: 4, weight: 5, is_curse: false },
    EnchDef { name: "minecraft:blast_protection", max_level: 4, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:projectile_protection", max_level: 4, weight: 5, is_curse: false },
    EnchDef { name: "minecraft:respiration", max_level: 3, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:aqua_affinity", max_level: 1, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:thorns", max_level: 3, weight: 1, is_curse: false },
    EnchDef { name: "minecraft:depth_strider", max_level: 3, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:frost_walker", max_level: 2, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:sharpness", max_level: 5, weight: 10, is_curse: false },
    EnchDef { name: "minecraft:smite", max_level: 5, weight: 5, is_curse: false },
    EnchDef { name: "minecraft:bane_of_arthropods", max_level: 5, weight: 5, is_curse: false },
    EnchDef { name: "minecraft:knockback", max_level: 2, weight: 5, is_curse: false },
    EnchDef { name: "minecraft:fire_aspect", max_level: 2, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:looting", max_level: 3, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:sweeping_edge", max_level: 3, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:efficiency", max_level: 5, weight: 10, is_curse: false },
    EnchDef { name: "minecraft:silk_touch", max_level: 1, weight: 1, is_curse: false },
    EnchDef { name: "minecraft:unbreaking", max_level: 3, weight: 5, is_curse: false },
    EnchDef { name: "minecraft:fortune", max_level: 3, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:power", max_level: 5, weight: 10, is_curse: false },
    EnchDef { name: "minecraft:punch", max_level: 2, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:flame", max_level: 1, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:infinity", max_level: 1, weight: 1, is_curse: false },
    EnchDef { name: "minecraft:luck_of_the_sea", max_level: 3, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:lure", max_level: 3, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:loyalty", max_level: 3, weight: 5, is_curse: false },
    EnchDef { name: "minecraft:impaling", max_level: 5, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:riptide", max_level: 3, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:channeling", max_level: 1, weight: 1, is_curse: false },
    EnchDef { name: "minecraft:multishot", max_level: 1, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:quick_charge", max_level: 3, weight: 5, is_curse: false },
    EnchDef { name: "minecraft:piercing", max_level: 4, weight: 10, is_curse: false },
    EnchDef { name: "minecraft:mending", max_level: 1, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:density", max_level: 5, weight: 5, is_curse: false },
    EnchDef { name: "minecraft:breach", max_level: 4, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:wind_burst", max_level: 3, weight: 2, is_curse: false },
    EnchDef { name: "minecraft:lunge", max_level: 3, weight: 5, is_curse: false },
    EnchDef { name: "minecraft:binding_curse", max_level: 1, weight: 1, is_curse: true },
    EnchDef { name: "minecraft:vanishing_curse", max_level: 1, weight: 1, is_curse: true },
];

/// Smelting recipe lookup table built once from `rine_data::raw::RECIPES` for `furnace_smelt`.
fn smelt_table() -> &'static ahash::AHashMap<u32, u32> {
    static SMELT: OnceLock<ahash::AHashMap<u32, u32>> = OnceLock::new();
    SMELT.get_or_init(|| {
        let mut map = ahash::AHashMap::new();
        let Ok(root) = serde_json::from_str::<Value>(rine_data::raw::RECIPES) else { return map };
        let Some(obj) = root.as_object() else { return map };
        let regs = &rine_data::get().registries;
        for (_, r) in obj {
            if r.get("type").and_then(Value::as_str) != Some("minecraft:smelting") {
                continue;
            }
            let Some(res_id) = r
                .get("result")
                .and_then(|rv| rv.get("id"))
                .and_then(Value::as_str)
                .and_then(|s| regs.id("minecraft:item", s))
            else {
                continue;
            };
            if let Some(ing) = r.get("ingredient") {
                for id in resolve_item_ids(ing) {
                    map.entry(id).or_insert(res_id);
                }
            }
        }
        map
    })
}

/// All 42 Vanilla 26.3 `minecraft:loot_function_type` entries.
#[derive(Clone, Debug)]
pub enum CompiledOp {
    ApplyBonus { enchant: String, formula: BonusFormula },
    CopyComponents { include: Option<Vec<u32>>, exclude: Vec<u32> },
    CopyCustomData { ops: Vec<(String, String)> },
    CopyName,
    CopyState { block: u32, properties: Vec<String> },
    Discard,
    EnchantRandomly { options: Vec<String>, include_additional_cost: bool },
    EnchantWithLevels { levels: NumProvider, options: Vec<String>, include_additional_cost: bool },
    EnchantedCountIncrease { enchant: String, count: NumProvider, limit: Option<i32> },
    ExplorationMap { decoration: String },
    ExplosionDecay,
    FillPlayerHead,
    Filtered { item_filter: CompiledCondition, modifier: Box<CompiledFunction> },
    FurnaceSmelt,
    LimitCount { min: Option<i32>, max: Option<i32> },
    ModifyContents { component: u32, modifier: Box<CompiledFunction> },
    Sequence(Vec<CompiledFunction>),
    SetAttributes { modifiers: Tag, replace: bool },
    SetBannerPattern { patterns: Tag, append: bool },
    SetBookCover { title: Option<String>, author: Option<String>, generation: Option<i32> },
    SetComponents { patch_nbt: Tag },
    SetContents { component: u32, entries: Vec<CompiledEntry> },
    SetCount { count: NumProvider, add: bool },
    SetCustomData(Tag),
    SetCustomModelData(Tag),
    SetDamage { damage: NumProvider, add: bool },
    SetEnchantments { enchants: Vec<(String, NumProvider)>, add: bool },
    SetFireworkExplosion(Tag),
    SetFireworks { flight_duration: Option<i32>, explosions: Option<Tag> },
    SetInstrument(String),
    SetItem(u32),
    SetLootTable { table_id: String, seed: i64 },
    SetLore { lore: Vec<Tag>, replace: bool },
    SetName { name: Tag, target_custom_name: bool },
    SetOminousBottleAmplifier(NumProvider),
    SetPotion(String),
    SetRandomDyes { rolls: NumProvider },
    SetRandomPotion { options: Vec<String> },
    SetStewEffect { effects: Vec<(String, NumProvider)> },
    SetWritableBookPages { pages: Vec<Tag>, replace: bool },
    SetWrittenBookPages { pages: Vec<Tag>, replace: bool },
    ToggleTooltips { toggles: Vec<(u32, bool)> },
    Noop,
}

#[derive(Clone, Debug)]
pub struct CompiledFunction {
    pub conds: Vec<CompiledCondition>,
    pub op: CompiledOp,
}

fn parse_enchant_options(v: Option<&Value>) -> Vec<String> {
    let Some(val) = v else { return Vec::new() };
    let regs = &rine_data::get().registries;
    let mut out = Vec::new();
    let list: Vec<&Value> = match val {
        Value::Array(a) => a.iter().collect(),
        _ => vec![val],
    };
    for s in list.into_iter().filter_map(Value::as_str) {
        if let Some(tag) = s.strip_prefix('#') {
            if let Some(members) = regs.tags.get("minecraft:enchantment").and_then(|m| m.get(tag)) {
                out.extend(members.iter().cloned());
            }
        } else {
            out.push(ensure_ns(s));
        }
    }
    out
}

impl CompiledFunction {
    pub fn parse(v: &Value) -> Self {
        let Some(o) = v.as_object() else {
            return Self { conds: Vec::new(), op: CompiledOp::Noop };
        };
        let conds: Vec<CompiledCondition> = fields_list(o, &["condition", "conditions"])
            .into_iter()
            .map(CompiledCondition::parse)
            .collect();
        let ty = o
            .get("type")
            .or_else(|| o.get("function"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let reg_comp = rine_data::get().registries.reg("minecraft:data_component_type");
        let op = match short_id(ty) {
            "apply_bonus" => {
                let enchant = o.get("enchantment").and_then(Value::as_str).map(short_id).unwrap_or("").to_string();
                let params = o.get("parameters").and_then(Value::as_object);
                let formula = match o.get("formula").and_then(Value::as_str).map(short_id).unwrap_or("") {
                    "ore_drops" => BonusFormula::OreDrops,
                    "binomial_with_bonus_count" => BonusFormula::BinomialWithBonusCount {
                        extra: params.and_then(|p| p.get("extra")).and_then(Value::as_i64).unwrap_or(0) as i32,
                        probability: params.and_then(|p| p.get("probability")).and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    },
                    _ => BonusFormula::UniformBonusCount {
                        bonus_multiplier: params.and_then(|p| p.get("bonusMultiplier")).and_then(Value::as_i64).unwrap_or(1) as i32,
                    },
                };
                CompiledOp::ApplyBonus { enchant, formula }
            }
            "copy_components" => {
                let include = o.get("include").and_then(Value::as_array).map(|a| {
                    a.iter().filter_map(Value::as_str).filter_map(|s| reg_comp.id_with_default_ns(s)).collect()
                });
                let exclude = o
                    .get("exclude")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).filter_map(|s| reg_comp.id_with_default_ns(s)).collect())
                    .unwrap_or_default();
                CompiledOp::CopyComponents { include, exclude }
            }
            "copy_custom_data" => {
                let ops = o
                    .get("ops")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|e| Some((e.get("source")?.as_str()?.to_string(), e.get("target")?.as_str()?.to_string())))
                            .collect()
                    })
                    .unwrap_or_default();
                CompiledOp::CopyCustomData { ops }
            }
            "copy_name" => CompiledOp::CopyName,
            "copy_state" => {
                let block = o
                    .get("block")
                    .and_then(Value::as_str)
                    .and_then(|n| rine_data::get().blocks.by_name.get(&ensure_ns(n)).copied())
                    .unwrap_or(u32::MAX);
                let properties = o
                    .get("properties")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default();
                CompiledOp::CopyState { block, properties }
            }
            "discard" => CompiledOp::Discard,
            "enchant_randomly" => CompiledOp::EnchantRandomly {
                options: parse_enchant_options(o.get("options")),
                include_additional_cost: o.get("include_additional_cost_component").and_then(Value::as_bool).unwrap_or(false),
            },
            "enchant_with_levels" => CompiledOp::EnchantWithLevels {
                levels: o.get("levels").map(NumProvider::parse).unwrap_or(NumProvider::Const(20.0)),
                options: parse_enchant_options(o.get("options")),
                include_additional_cost: o.get("include_additional_cost_component").and_then(Value::as_bool).unwrap_or(false),
            },
            "enchanted_count_increase" => CompiledOp::EnchantedCountIncrease {
                enchant: o.get("enchantment").and_then(Value::as_str).map(short_id).unwrap_or("looting").to_string(),
                count: o.get("count").map(NumProvider::parse).unwrap_or(NumProvider::Const(1.0)),
                limit: o.get("limit").and_then(Value::as_i64).map(|x| x as i32),
            },
            "exploration_map" => CompiledOp::ExplorationMap {
                decoration: o.get("decoration").and_then(Value::as_str).unwrap_or("minecraft:mansion").to_string(),
            },
            "explosion_decay" => CompiledOp::ExplosionDecay,
            "fill_player_head" => CompiledOp::FillPlayerHead,
            "filtered" => {
                let item_filter = o.get("item_filter").map(|p| {
                    let mut m = Map::new();
                    m.insert("type".into(), Value::String("minecraft:match_tool".into()));
                    m.insert("predicate".into(), p.clone());
                    CompiledCondition::parse(&Value::Object(m))
                }).unwrap_or(CompiledCondition::Always);
                let modifier = o.get("modifier").map(Self::parse).unwrap_or(Self { conds: Vec::new(), op: CompiledOp::Noop });
                CompiledOp::Filtered { item_filter, modifier: Box::new(modifier) }
            }
            "furnace_smelt" => CompiledOp::FurnaceSmelt,
            "limit_count" => {
                let lim = o.get("limit").and_then(Value::as_object);
                CompiledOp::LimitCount {
                    min: lim.and_then(|l| l.get("min")).and_then(Value::as_i64).map(|x| x as i32),
                    max: lim.and_then(|l| l.get("max")).and_then(Value::as_i64).map(|x| x as i32),
                }
            }
            "modify_contents" => {
                let component = o
                    .get("component")
                    .and_then(Value::as_str)
                    .and_then(|s| reg_comp.id_with_default_ns(s))
                    .unwrap_or_else(|| ids().container);
                let modifier = o.get("modifier").map(Self::parse).unwrap_or(Self { conds: Vec::new(), op: CompiledOp::Noop });
                CompiledOp::ModifyContents { component, modifier: Box::new(modifier) }
            }
            "sequence" => CompiledOp::Sequence(
                fields_list(o, &["functions", "modifiers"])
                    .into_iter()
                    .map(Self::parse)
                    .collect(),
            ),
            "set_attributes" => CompiledOp::SetAttributes {
                modifiers: o.get("modifiers").map(json_to_tag).unwrap_or(Tag::List(Vec::new())),
                replace: o.get("replace").and_then(Value::as_bool).unwrap_or(true),
            },
            "set_banner_pattern" => CompiledOp::SetBannerPattern {
                patterns: o.get("patterns").map(json_to_tag).unwrap_or(Tag::List(Vec::new())),
                append: o.get("append").and_then(Value::as_bool).unwrap_or(false),
            },
            "set_book_cover" => CompiledOp::SetBookCover {
                title: o.get("title").and_then(|v| v.as_str().or_else(|| v.get("raw").and_then(Value::as_str))).map(str::to_string),
                author: o.get("author").and_then(Value::as_str).map(str::to_string),
                generation: o.get("generation").and_then(Value::as_i64).map(|x| x as i32),
            },
            "set_components" => CompiledOp::SetComponents {
                patch_nbt: o.get("components").map(json_to_tag).unwrap_or_else(Tag::compound),
            },
            "set_contents" => {
                let component = o
                    .get("component")
                    .and_then(Value::as_str)
                    .and_then(|s| reg_comp.id_with_default_ns(s))
                    .unwrap_or_else(|| ids().container);
                let entries = o
                    .get("entries")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().map(CompiledEntry::parse).collect())
                    .unwrap_or_default();
                CompiledOp::SetContents { component, entries }
            }
            "set_count" => CompiledOp::SetCount {
                count: o.get("count").map(NumProvider::parse).unwrap_or(NumProvider::Const(1.0)),
                add: o.get("add").and_then(Value::as_bool).unwrap_or(false),
            },
            "set_custom_data" => CompiledOp::SetCustomData(o.get("tag").map(json_to_tag).unwrap_or_else(Tag::compound)),
            "set_custom_model_data" => CompiledOp::SetCustomModelData(json_to_tag(v)),
            "set_damage" => CompiledOp::SetDamage {
                damage: o.get("damage").map(NumProvider::parse).unwrap_or(NumProvider::Const(1.0)),
                add: o.get("add").and_then(Value::as_bool).unwrap_or(false),
            },
            "set_enchantments" => {
                let enchants = o
                    .get("enchantments")
                    .and_then(Value::as_object)
                    .map(|m| m.iter().map(|(k, pv)| (ensure_ns(k), NumProvider::parse(pv))).collect())
                    .unwrap_or_default();
                CompiledOp::SetEnchantments {
                    enchants,
                    add: o.get("add").and_then(Value::as_bool).unwrap_or(false),
                }
            }
            "set_firework_explosion" => CompiledOp::SetFireworkExplosion(json_to_tag(v)),
            "set_fireworks" => CompiledOp::SetFireworks {
                flight_duration: o.get("flight_duration").and_then(Value::as_i64).map(|x| x as i32),
                explosions: o.get("explosions").map(json_to_tag),
            },
            "set_instrument" => CompiledOp::SetInstrument(
                o.get("options").and_then(Value::as_str).unwrap_or("minecraft:ponder_goat_horn").to_string(),
            ),
            "set_item" => {
                let id = o
                    .get("item")
                    .and_then(Value::as_str)
                    .and_then(|s| rine_data::get().registries.id("minecraft:item", &ensure_ns(s)))
                    .unwrap_or(0);
                CompiledOp::SetItem(id)
            }
            "set_loot_table" => CompiledOp::SetLootTable {
                table_id: o.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                seed: o.get("seed").and_then(Value::as_i64).unwrap_or(0),
            },
            "set_lore" => CompiledOp::SetLore {
                lore: o.get("lore").and_then(Value::as_array).map(|a| a.iter().map(json_to_tag).collect()).unwrap_or_default(),
                replace: o.get("mode").and_then(Value::as_str) == Some("replace_all"),
            },
            "set_name" => CompiledOp::SetName {
                name: o.get("name").map(json_to_tag).unwrap_or_else(|| Tag::String(String::new())),
                target_custom_name: o.get("target").and_then(Value::as_str) != Some("item_name"),
            },
            "set_ominous_bottle_amplifier" => CompiledOp::SetOminousBottleAmplifier(
                o.get("amplifier").map(NumProvider::parse).unwrap_or(NumProvider::Const(0.0)),
            ),
            "set_potion" => CompiledOp::SetPotion(
                o.get("id").and_then(Value::as_str).map(ensure_ns).unwrap_or_else(|| "minecraft:water".to_string()),
            ),
            "set_random_dyes" => CompiledOp::SetRandomDyes {
                rolls: o.get("number_of_dyes").map(NumProvider::parse).unwrap_or(NumProvider::Const(1.0)),
            },
            "set_random_potion" => CompiledOp::SetRandomPotion {
                options: o
                    .get("options")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(ensure_ns).collect())
                    .unwrap_or_default(),
            },
            "set_stew_effect" => {
                let effects = o
                    .get("effects")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|e| {
                                let id = ensure_ns(e.get("type")?.as_str()?);
                                let dur = e.get("duration").map(NumProvider::parse).unwrap_or(NumProvider::Const(1.0));
                                Some((id, dur))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                CompiledOp::SetStewEffect { effects }
            }
            "set_writable_book_pages" => CompiledOp::SetWritableBookPages {
                pages: o.get("pages").and_then(Value::as_array).map(|a| a.iter().map(json_to_tag).collect()).unwrap_or_default(),
                replace: o.get("mode").and_then(Value::as_str) == Some("replace_all"),
            },
            "set_written_book_pages" => CompiledOp::SetWrittenBookPages {
                pages: o.get("pages").and_then(Value::as_array).map(|a| a.iter().map(json_to_tag).collect()).unwrap_or_default(),
                replace: o.get("mode").and_then(Value::as_str) == Some("replace_all"),
            },
            "toggle_tooltips" => {
                let toggles = o
                    .get("toggles")
                    .and_then(Value::as_object)
                    .map(|m| {
                        m.iter()
                            .filter_map(|(k, v)| Some((reg_comp.id_with_default_ns(k)?, v.as_bool()?)))
                            .collect()
                    })
                    .unwrap_or_default();
                CompiledOp::ToggleTooltips { toggles }
            }
            _ => CompiledOp::Noop,
        };
        Self { conds, op }
    }

    /// Applies this loot function to `item`. Returns `false` if the item is discarded.
    pub fn apply(&self, item: &mut ItemTemplate, ctx: &LootEvalCtx<'_>, rng: &mut u64) -> bool {
        if !self.conds.iter().all(|c| c.eval(ctx, rng)) {
            return true;
        }
        let c = ids();
        let d = rine_data::get();
        match &self.op {
            CompiledOp::Discard => {
                item.count = 0;
                return false;
            }
            CompiledOp::SetCount { count, add } => {
                let n = count.sample_i32(ctx, rng);
                item.count = if *add { item.count.saturating_add(n) } else { n };
            }
            CompiledOp::LimitCount { min, max } => {
                if let Some(m) = min {
                    item.count = item.count.max(*m);
                }
                if let Some(m) = max {
                    item.count = item.count.min(*m);
                }
            }
            CompiledOp::ApplyBonus { enchant, formula } => {
                let lvl = ctx.tool.map_or(0, |t| tpl_enchant_level(t, enchant, false));
                match *formula {
                    BonusFormula::OreDrops => {
                        if lvl > 0 {
                            let bonus = (rand_bound(rng, (lvl + 2) as u32) as i32 - 1).max(0);
                            item.count = item.count.saturating_mul(bonus + 1);
                        }
                    }
                    BonusFormula::BinomialWithBonusCount { extra, probability } => {
                        for _ in 0..lvl.saturating_add(extra).max(0) {
                            if rand_f32(rng) < probability {
                                item.count = item.count.saturating_add(1);
                            }
                        }
                    }
                    BonusFormula::UniformBonusCount { bonus_multiplier } => {
                        let bound = bonus_multiplier.saturating_mul(lvl).saturating_add(1).max(1) as u32;
                        item.count = item.count.saturating_add(rand_bound(rng, bound) as i32);
                    }
                }
            }
            CompiledOp::EnchantedCountIncrease { enchant, count, limit } => {
                let lvl = ctx.tool.map_or(ctx.attacker_looting, |t| tpl_enchant_level(t, enchant, false));
                if lvl > 0 {
                    let bonus = (lvl as f32 * count.sample_f32(ctx, rng)).round() as i32;
                    item.count = item.count.saturating_add(bonus);
                    if let Some(lim) = limit {
                        item.count = item.count.min(*lim);
                    }
                }
            }
            CompiledOp::ExplosionDecay => {
                if let Some(r) = ctx.explosion_radius {
                    let prob = if r > 0.0 { 1.0 / r } else { 0.0 };
                    let mut kept = 0;
                    for _ in 0..item.count.max(0) {
                        if rand_f32(rng) <= prob {
                            kept += 1;
                        }
                    }
                    item.count = kept;
                }
            }
            CompiledOp::SetDamage { damage, add } => {
                let max_d = d.items.get(item.item).map_or(0, |i| i.max_damage);
                if max_d > 0 {
                    let frac = damage.sample_f32(ctx, rng);
                    let cur_frac = if *add { 1.0 - (f32::from(item.damage) / max_d as f32) } else { 0.0 };
                    let next_frac = (cur_frac + frac).clamp(0.0, 1.0);
                    item.damage = ((1.0 - next_frac) * max_d as f32).floor().clamp(0.0, max_d as f32) as u16;
                }
            }
            CompiledOp::SetPotion(pot) => {
                tpl_set_nbt(item, c.potion_contents, Tag::compound().with("potion", Tag::String(pot.clone())));
            }
            CompiledOp::SetRandomPotion { options } => {
                const DEFAULT_POTIONS: [&str; 6] = [
                    "minecraft:healing",
                    "minecraft:swiftness",
                    "minecraft:strength",
                    "minecraft:regeneration",
                    "minecraft:fire_resistance",
                    "minecraft:night_vision",
                ];
                let pot = if !options.is_empty() {
                    options[rand_bound(rng, options.len() as u32) as usize].clone()
                } else {
                    DEFAULT_POTIONS[rand_bound(rng, DEFAULT_POTIONS.len() as u32) as usize].to_string()
                };
                tpl_set_nbt(item, c.potion_contents, Tag::compound().with("potion", Tag::String(pot)));
            }
            CompiledOp::SetOminousBottleAmplifier(prov) => {
                let amp = prov.sample_i32(ctx, rng).clamp(0, 4);
                tpl_set_nbt(item, c.ominous_bottle_amplifier, Tag::Int(amp));
            }
            CompiledOp::SetStewEffect { effects } => {
                if !effects.is_empty() {
                    let (ref eff, ref dur) = effects[rand_bound(rng, effects.len() as u32) as usize];
                    let ticks = (dur.sample_f32(ctx, rng) * 20.0).round().max(1.0) as i32;
                    let mut list = match tpl_nbt(item, c.suspicious_stew_effects) {
                        Some(Tag::List(l)) => l.clone(),
                        _ => Vec::new(),
                    };
                    list.push(Tag::compound().with("id", Tag::String(eff.clone())).with("duration", Tag::Int(ticks)));
                    tpl_set_nbt(item, c.suspicious_stew_effects, Tag::List(list));
                }
            }
            CompiledOp::EnchantRandomly { options, include_additional_cost } => {
                let candidates: Vec<&EnchDef> = if options.is_empty() {
                    LOOT_ENCHANTS.iter().filter(|e| !e.is_curse).collect()
                } else {
                    LOOT_ENCHANTS
                        .iter()
                        .filter(|e| options.iter().any(|o| short_id(o) == short_id(e.name)))
                        .collect()
                };
                if !candidates.is_empty() {
                    let pick = candidates[rand_bound(rng, candidates.len() as u32) as usize];
                    let lvl = 1 + rand_bound(rng, pick.max_level.max(1) as u32) as i32;
                    apply_enchant_to_item(item, pick.name, lvl, false);
                    if *include_additional_cost && ctx.allow_additional_cost {
                        let cost = 2 + rand_bound(rng, (5 + lvl * 10).max(1) as u32) as i32 + 3 * lvl;
                        tpl_set_nbt(item, c.additional_trade_cost, Tag::Int(cost));
                    }
                }
            }
            CompiledOp::EnchantWithLevels { levels, options, include_additional_cost } => {
                let cost = levels.sample_i32(ctx, rng).max(1);
                let pool: Vec<&EnchDef> = if options.is_empty() {
                    LOOT_ENCHANTS.iter().filter(|e| !e.is_curse).collect()
                } else {
                    LOOT_ENCHANTS
                        .iter()
                        .filter(|e| options.iter().any(|o| short_id(o) == short_id(e.name)))
                        .collect()
                };
                if !pool.is_empty() {
                    let total_w: u32 = pool.iter().map(|e| e.weight).sum();
                    let mut rem_level = cost;
                    let mut chosen: Vec<&str> = Vec::new();
                    loop {
                        let mut r = rand_bound(rng, total_w.max(1));
                        let mut pick = pool[0];
                        for &e in &pool {
                            if r < e.weight {
                                pick = e;
                                break;
                            }
                            r = r.saturating_sub(e.weight);
                        }
                        if !chosen.contains(&pick.name) {
                            let scaled = ((rem_level as f32 / 30.0) * pick.max_level as f32).ceil() as i32;
                            let lvl = scaled.clamp(1, pick.max_level);
                            apply_enchant_to_item(item, pick.name, lvl, false);
                            chosen.push(pick.name);
                        }
                        if rand_bound(rng, 50) > rem_level as u32 || chosen.len() >= 4 {
                            break;
                        }
                        rem_level /= 2;
                    }
                    if *include_additional_cost && ctx.allow_additional_cost {
                        tpl_set_nbt(item, c.additional_trade_cost, Tag::Int(cost));
                    }
                }
            }
            CompiledOp::SetEnchantments { enchants, add } => {
                for (name, prov) in enchants {
                    let lvl = prov.sample_i32(ctx, rng);
                    apply_enchant_to_item(item, name, lvl, *add);
                }
            }
            CompiledOp::CopyComponents { include, exclude } => {
                if let Some(src) = ctx.block_entity_components {
                    let p = item.patch.get_or_insert_with(|| Arc::new(ComponentPatch::default()));
                    let dst = Arc::make_mut(p);
                    for &(ty, ref val) in &src.added {
                        if exclude.contains(&ty) {
                            continue;
                        }
                        if let Some(inc) = include {
                            if !inc.contains(&ty) {
                                continue;
                            }
                        }
                        dst.set(ty, val.clone());
                    }
                }
            }
            CompiledOp::CopyName => {
                if let Some(cn) = ctx.entity_custom_name {
                    tpl_set_nbt(item, c.custom_name, cn.clone());
                } else if let Some(cn) = ctx.block_entity_nbt.and_then(|t| t.get("CustomName")) {
                    tpl_set_nbt(item, c.custom_name, cn.clone());
                }
            }
            CompiledOp::CopyState { block, properties } => {
                if let Some(st) = ctx.block_state {
                    let bid = d.blocks.state(st).block as u32;
                    if bid == *block {
                        let mut comp = match tpl_nbt(item, c.block_state) {
                            Some(Tag::Compound(existing)) => existing.clone(),
                            _ => Vec::new(),
                        };
                        for prop in properties {
                            if let Some(val) = d.blocks.get_prop(st, prop) {
                                comp.push((prop.clone(), Tag::String(val.to_string())));
                            }
                        }
                        if !comp.is_empty() {
                            tpl_set_nbt(item, c.block_state, Tag::Compound(comp));
                        }
                    }
                }
            }
            CompiledOp::CopyCustomData { ops } => {
                if let Some(src) = ctx.block_entity_nbt {
                    let mut cd = match tpl_nbt(item, c.custom_data) {
                        Some(Tag::Compound(existing)) => existing.clone(),
                        _ => Vec::new(),
                    };
                    for (skey, tkey) in ops {
                        if let Some(val) = src.get(skey) {
                            cd.push((tkey.clone(), val.clone()));
                        }
                    }
                    if !cd.is_empty() {
                        tpl_set_nbt(item, c.custom_data, Tag::Compound(cd));
                    }
                }
            }
            CompiledOp::FillPlayerHead => {
                if let Some((name, uuid)) = ctx.player_profile {
                    tpl_set_nbt(
                        item,
                        c.profile,
                        Tag::compound()
                            .with("name", Tag::String(name.to_string()))
                            .with("id", Tag::IntArray(uuid.to_vec())),
                    );
                }
            }
            CompiledOp::Filtered { item_filter, modifier } => {
                let mut sub = LootEvalCtx::default();
                sub.tool = Some(item);
                if item_filter.eval(&sub, rng) {
                    return modifier.apply(item, ctx, rng);
                }
            }
            CompiledOp::FurnaceSmelt => {
                if let Some(&smelted) = smelt_table().get(&item.item) {
                    item.item = smelted;
                }
            }
            CompiledOp::ModifyContents { component, modifier } => {
                if *component == c.container {
                    if let Some(cc) = item.patch.as_deref().and_then(|p| p.get_container(c.container)) {
                        let mut slots: Vec<Option<ItemTemplate>> = cc.slots().to_vec();
                        for opt in &mut slots {
                            if let Some(mut inner) = opt.take() {
                                if modifier.apply(&mut inner, ctx, rng) && inner.count > 0 {
                                    *opt = Some(inner);
                                }
                            }
                        }
                        let p = item.patch.get_or_insert_with(|| Arc::new(ComponentPatch::default()));
                        Arc::make_mut(p).set_container(c.container, Arc::new(ContainerContents::from_slots(slots)));
                    }
                }
            }
            CompiledOp::Sequence(funcs) => {
                for f in funcs {
                    if !f.apply(item, ctx, rng) {
                        return false;
                    }
                }
            }
            CompiledOp::SetAttributes { modifiers, replace } => {
                if *replace {
                    tpl_set_nbt(item, c.attribute_modifiers, modifiers.clone());
                } else if let Tag::List(extra) = modifiers {
                    let mut list = match tpl_nbt(item, c.attribute_modifiers) {
                        Some(Tag::List(l)) => l.clone(),
                        _ => Vec::new(),
                    };
                    list.extend(extra.iter().cloned());
                    tpl_set_nbt(item, c.attribute_modifiers, Tag::List(list));
                }
            }
            CompiledOp::SetBannerPattern { patterns, append } => {
                if *append {
                    if let Tag::List(extra) = patterns {
                        let mut list = match tpl_nbt(item, c.banner_patterns) {
                            Some(Tag::List(l)) => l.clone(),
                            _ => Vec::new(),
                        };
                        list.extend(extra.iter().cloned());
                        tpl_set_nbt(item, c.banner_patterns, Tag::List(list));
                    }
                } else {
                    tpl_set_nbt(item, c.banner_patterns, patterns.clone());
                }
            }
            CompiledOp::SetBookCover { title, author, generation } => {
                let mut cur = match tpl_nbt(item, c.written_book_content) {
                    Some(Tag::Compound(f)) => f.clone(),
                    _ => Vec::new(),
                };
                if let Some(t) = title {
                    cur.push(("title".into(), Tag::compound().with("raw", Tag::String(t.clone()))));
                }
                if let Some(a) = author {
                    cur.push(("author".into(), Tag::String(a.clone())));
                }
                if let Some(g) = generation {
                    cur.push(("generation".into(), Tag::Int(*g)));
                }
                tpl_set_nbt(item, c.written_book_content, Tag::Compound(cur));
            }
            CompiledOp::SetComponents { patch_nbt } => {
                let (dmg, patch) = patch_from_nbt(patch_nbt);
                if dmg > 0 {
                    item.damage = dmg;
                }
                if let Some(src) = patch {
                    let p = item.patch.get_or_insert_with(|| Arc::new(ComponentPatch::default()));
                    let dst = Arc::make_mut(p);
                    for &(ty, ref val) in &src.added {
                        dst.set(ty, val.clone());
                    }
                    for &ty in &src.removed {
                        dst.remove(ty);
                    }
                }
            }
            CompiledOp::SetContents { component, entries } => {
                let mut generated = Vec::new();
                let no_tbl = |_: &str| -> Option<&CompiledTable> { None };
                for e in entries {
                    e.expand_and_roll(ctx, rng, &no_tbl, &mut generated);
                }
                if *component == c.container {
                    let slots = generated.into_iter().map(Some).collect();
                    let p = item.patch.get_or_insert_with(|| Arc::new(ComponentPatch::default()));
                    Arc::make_mut(p).set_container(c.container, Arc::new(ContainerContents::from_slots(slots)));
                }
            }
            CompiledOp::SetCustomData(tag) => tpl_set_nbt(item, c.custom_data, tag.clone()),
            CompiledOp::SetCustomModelData(tag) => tpl_set_nbt(item, c.custom_model_data, tag.clone()),
            CompiledOp::SetFireworkExplosion(tag) => tpl_set_nbt(item, c.firework_explosion, tag.clone()),
            CompiledOp::SetFireworks { flight_duration, explosions } => {
                let mut fw = Tag::compound();
                if let Some(fd) = flight_duration {
                    fw.put("flight_duration", Tag::Byte(*fd as i8));
                }
                if let Some(ex) = explosions {
                    fw.put("explosions", ex.clone());
                }
                tpl_set_nbt(item, c.fireworks, fw);
            }
            CompiledOp::SetInstrument(inst) => tpl_set_nbt(item, c.instrument, Tag::String(inst.clone())),
            CompiledOp::SetItem(new_id) => {
                if *new_id != 0 {
                    item.item = *new_id;
                }
            }
            CompiledOp::SetLootTable { table_id, seed } => {
                let mut t = Tag::compound().with("loot_table", Tag::String(table_id.clone()));
                if *seed != 0 {
                    t.put("seed", Tag::Long(*seed));
                }
                tpl_set_nbt(item, c.container_loot, t);
            }
            CompiledOp::SetLore { lore, replace } => {
                let mut list = if *replace {
                    Vec::new()
                } else {
                    match tpl_nbt(item, c.lore) {
                        Some(Tag::List(l)) => l.clone(),
                        _ => Vec::new(),
                    }
                };
                list.extend(lore.iter().cloned());
                tpl_set_nbt(item, c.lore, Tag::List(list));
            }
            CompiledOp::SetName { name, target_custom_name } => {
                let cid = if *target_custom_name { c.custom_name } else { c.item_name };
                tpl_set_nbt(item, cid, name.clone());
            }
            CompiledOp::SetRandomDyes { rolls } => {
                let n = rolls.sample_i32(ctx, rng).max(1);
                let mut r_sum = 0u32;
                let mut g_sum = 0u32;
                let mut b_sum = 0u32;
                const RGB: [u32; 16] = [
                    0xF9FFFE, 0xF9801D, 0xC74EBD, 0x3AB3DA, 0xFED83D, 0x80C71F, 0xF38BAA, 0x474F52,
                    0x9D9D97, 0x169C9C, 0x8932B8, 0x3C44AA, 0x835432, 0x5E7C16, 0xB02E26, 0x1D1D21,
                ];
                for _ in 0..n {
                    let rgb = RGB[rand_bound(rng, DYE_COLORS.len() as u32) as usize];
                    r_sum += (rgb >> 16) & 0xFF;
                    g_sum += (rgb >> 8) & 0xFF;
                    b_sum += rgb & 0xFF;
                }
                let avg = ((r_sum / n as u32) << 16) | ((g_sum / n as u32) << 8) | (b_sum / n as u32);
                tpl_set_nbt(item, c.dyed_color, Tag::Int(avg as i32));
            }
            CompiledOp::SetWritableBookPages { pages, replace } => {
                let mut list = if *replace {
                    Vec::new()
                } else {
                    match tpl_nbt(item, c.writable_book_content).and_then(|t| t.get("pages")) {
                        Some(Tag::List(l)) => l.clone(),
                        _ => Vec::new(),
                    }
                };
                list.extend(pages.iter().cloned());
                tpl_set_nbt(item, c.writable_book_content, Tag::compound().with("pages", Tag::List(list)));
            }
            CompiledOp::SetWrittenBookPages { pages, replace } => {
                let mut cur = match tpl_nbt(item, c.written_book_content) {
                    Some(Tag::Compound(f)) => f.clone(),
                    _ => Vec::new(),
                };
                let mut list = if *replace {
                    Vec::new()
                } else {
                    cur.iter()
                        .find(|(k, _)| k == "pages")
                        .and_then(|(_, v)| match v {
                            Tag::List(l) => Some(l.clone()),
                            _ => None,
                        })
                        .unwrap_or_default()
                };
                list.extend(pages.iter().cloned());
                cur.retain(|(k, _)| k != "pages");
                cur.push(("pages".into(), Tag::List(list)));
                tpl_set_nbt(item, c.written_book_content, Tag::Compound(cur));
            }
            CompiledOp::ToggleTooltips { toggles } => {
                let reg = d.registries.reg("minecraft:data_component_type");
                let mut hidden = Vec::new();
                for &(cid, show) in toggles {
                    if !show {
                        if let Some(name) = reg.name(cid) {
                            hidden.push(Tag::String(name.to_string()));
                        }
                    }
                }
                tpl_set_nbt(
                    item,
                    c.tooltip_display,
                    Tag::compound()
                        .with("hide_tooltip", Tag::bool(false))
                        .with("hidden_components", Tag::List(hidden)),
                );
            }
            CompiledOp::ExplorationMap { decoration } => {
                if let Some(fmap) = d.registries.id("minecraft:item", "minecraft:filled_map") {
                    item.item = fmap;
                    let decs = Tag::compound().with(
                        "+",
                        Tag::compound()
                            .with("type", Tag::String(decoration.clone()))
                            .with("x", Tag::Double(0.0))
                            .with("z", Tag::Double(0.0))
                            .with("rotation", Tag::Float(180.0)),
                    );
                    tpl_set_nbt(item, c.map_decorations, decs);
                }
            }
            CompiledOp::Noop => {}
        }
        item.count > 0
    }
}

fn apply_enchant_to_item(item: &mut ItemTemplate, ench_name: &str, level: i32, add: bool) {
    let c = ids();
    let d = rine_data::get();
    let book_id = d.registries.id("minecraft:item", "minecraft:book").unwrap_or(u32::MAX);
    let ebk_id = d.registries.id("minecraft:item", "minecraft:enchanted_book").unwrap_or(u32::MAX);
    if item.item == book_id && ebk_id != u32::MAX {
        item.item = ebk_id;
    }
    let cid = if item.item == ebk_id { c.stored_enchantments } else { c.enchantments };
    let key = ensure_ns(ench_name);
    let mut entries = match tpl_nbt(item, cid) {
        Some(Tag::Compound(f)) => f.clone(),
        _ => Vec::new(),
    };
    if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| ensure_ns(k) == key) {
        let next = if add { existing.as_int().unwrap_or(0) + level } else { level };
        *existing = Tag::Int(next.max(0));
    } else if level > 0 {
        entries.push((key, Tag::Int(level)));
    }
    entries.retain(|(_, v)| v.as_int().unwrap_or(0) > 0);
    tpl_set_nbt(item, cid, Tag::Compound(entries));
}

// ------------------------------------------------------------------ 9 LootPoolEntry types + Pool + Table

#[derive(Clone, Debug)]
pub enum CompiledEntryKind {
    Empty,
    Item(u32),
    Tag { items: Vec<u32>, expand: bool },
    LootTable(String),
    Dynamic(String),
    Slots,
    Alternatives(Vec<CompiledEntry>),
    Group(Vec<CompiledEntry>),
    /// Vanilla `SequentialEntry`: expands children in order, stopping at the FIRST failing child.
    Sequence(Vec<CompiledEntry>),
}

#[derive(Clone, Debug)]
pub struct CompiledEntry {
    pub kind: CompiledEntryKind,
    pub weight: i32,
    pub quality: i32,
    pub conds: Vec<CompiledCondition>,
    pub funcs: Vec<CompiledFunction>,
}

impl CompiledEntry {
    pub fn parse(v: &Value) -> Self {
        let Some(o) = v.as_object() else {
            return Self { kind: CompiledEntryKind::Empty, weight: 1, quality: 0, conds: Vec::new(), funcs: Vec::new() };
        };
        let children = |o: &Map<String, Value>| -> Vec<Self> {
            o.get("children")
                .or_else(|| o.get("entries"))
                .and_then(Value::as_array)
                .map(|a| a.iter().map(Self::parse).collect())
                .unwrap_or_default()
        };
        let ty = o.get("type").and_then(Value::as_str).unwrap_or("");
        let kind = match short_id(ty) {
            "item" => o
                .get("name")
                .and_then(Value::as_str)
                .and_then(|n| rine_data::get().registries.id("minecraft:item", &ensure_ns(n)))
                .map_or(CompiledEntryKind::Empty, CompiledEntryKind::Item),
            "tag" => {
                let items = o.get("name").and_then(Value::as_str).map(|n| {
                    let s = format!("#{}", n.trim_start_matches('#'));
                    resolve_item_ids(&Value::String(s))
                }).unwrap_or_default();
                CompiledEntryKind::Tag { items, expand: o.get("expand").and_then(Value::as_bool).unwrap_or(false) }
            }
            "loot_table" => CompiledEntryKind::LootTable(o.get("value").and_then(Value::as_str).unwrap_or("").to_string()),
            "dynamic" => CompiledEntryKind::Dynamic(o.get("name").and_then(Value::as_str).unwrap_or("").to_string()),
            "slots" => CompiledEntryKind::Slots,
            "alternatives" => CompiledEntryKind::Alternatives(children(o)),
            "group" => CompiledEntryKind::Group(children(o)),
            "sequence" => CompiledEntryKind::Sequence(children(o)),
            _ => CompiledEntryKind::Empty,
        };
        Self {
            kind,
            weight: o.get("weight").and_then(Value::as_i64).unwrap_or(1) as i32,
            quality: o.get("quality").and_then(Value::as_i64).unwrap_or(0) as i32,
            conds: fields_list(o, &["condition", "conditions"]).into_iter().map(CompiledCondition::parse).collect(),
            funcs: fields_list(o, &["modifier", "functions"]).into_iter().map(CompiledFunction::parse).collect(),
        }
    }

    #[inline]
    pub fn effective_weight(&self, luck: f32) -> i32 {
        ((self.weight as f32 + self.quality as f32 * luck).floor() as i32).max(0)
    }

    /// Expands this entry into leaf entries for weighted pool selection, enforcing exact
    /// vanilla `Alternatives` (first passing), `Group` (all passing), and `Sequence` (stop on first fail).
    fn expand<'a>(&'a self, ctx: &LootEvalCtx<'_>, rng: &mut u64, out: &mut Vec<&'a CompiledEntry>) -> bool {
        if !self.conds.iter().all(|c| c.eval(ctx, rng)) {
            return false;
        }
        match &self.kind {
            CompiledEntryKind::Alternatives(ch) => {
                for c in ch {
                    if c.expand(ctx, rng, out) {
                        return true;
                    }
                }
                false
            }
            CompiledEntryKind::Group(ch) => {
                let mut any = false;
                for c in ch {
                    if c.expand(ctx, rng, out) {
                        any = true;
                    }
                }
                any
            }
            CompiledEntryKind::Sequence(ch) => {
                let mut any = false;
                for c in ch {
                    if !c.expand(ctx, rng, out) {
                        break;
                    }
                    any = true;
                }
                any
            }
            _ => {
                out.push(self);
                true
            }
        }
    }

    fn expand_and_roll<'t, F: Fn(&str) -> Option<&'t CompiledTable>>(
        &self,
        ctx: &LootEvalCtx<'_>,
        rng: &mut u64,
        table_lookup: &F,
        out: &mut Vec<ItemTemplate>,
    ) {
        let mut leaves = Vec::new();
        self.expand(ctx, rng, &mut leaves);
        for leaf in leaves {
            leaf.roll_leaf(ctx, rng, table_lookup, out);
        }
    }

    fn roll_leaf<'t, F: Fn(&str) -> Option<&'t CompiledTable>>(
        &self,
        ctx: &LootEvalCtx<'_>,
        rng: &mut u64,
        table_lookup: &F,
        out: &mut Vec<ItemTemplate>,
    ) {
        let start = out.len();
        match &self.kind {
            CompiledEntryKind::Empty => {}
            CompiledEntryKind::Item(id) => out.push(ItemTemplate { item: *id, count: 1, damage: 0, patch: None }),
            CompiledEntryKind::Tag { items, expand } => {
                if !items.is_empty() {
                    if *expand {
                        let pick = items[rand_bound(rng, items.len() as u32) as usize];
                        out.push(ItemTemplate { item: pick, count: 1, damage: 0, patch: None });
                    } else {
                        for &id in items {
                            out.push(ItemTemplate { item: id, count: 1, damage: 0, patch: None });
                        }
                    }
                }
            }
            CompiledEntryKind::LootTable(id) => {
                if let Some(sub) = table_lookup(id) {
                    sub.roll(ctx, rng, table_lookup, out);
                }
            }
            CompiledEntryKind::Dynamic(_) => out.extend(ctx.dynamic_drops.iter().cloned()),
            CompiledEntryKind::Slots => out.extend(ctx.slot_items.iter().cloned()),
            CompiledEntryKind::Alternatives(_) | CompiledEntryKind::Group(_) | CompiledEntryKind::Sequence(_) => {}
        }
        apply_funcs(&self.funcs, ctx, rng, out, start);
    }
}

fn apply_funcs(
    funcs: &[CompiledFunction],
    ctx: &LootEvalCtx<'_>,
    rng: &mut u64,
    out: &mut Vec<ItemTemplate>,
    start: usize,
) {
    if funcs.is_empty() || start >= out.len() {
        return;
    }
    let mut i = start;
    while i < out.len() {
        let mut keep = true;
        for f in funcs {
            if !f.apply(&mut out[i], ctx, rng) {
                keep = false;
                break;
            }
        }
        if keep && out[i].count > 0 && out[i].item != 0 {
            i += 1;
        } else {
            out.remove(i);
        }
    }
}

#[derive(Clone, Debug)]
pub struct CompiledPool {
    pub rolls: NumProvider,
    pub bonus_rolls: NumProvider,
    pub conds: Vec<CompiledCondition>,
    pub funcs: Vec<CompiledFunction>,
    pub entries: Vec<CompiledEntry>,
}

impl CompiledPool {
    pub fn parse(v: &Value) -> Self {
        let Some(o) = v.as_object() else {
            return Self {
                rolls: NumProvider::Const(1.0),
                bonus_rolls: NumProvider::Const(0.0),
                conds: Vec::new(),
                funcs: Vec::new(),
                entries: Vec::new(),
            };
        };
        Self {
            rolls: o.get("rolls").map(NumProvider::parse).unwrap_or(NumProvider::Const(1.0)),
            bonus_rolls: o.get("bonus_rolls").map(NumProvider::parse).unwrap_or(NumProvider::Const(0.0)),
            conds: fields_list(o, &["condition", "conditions"]).into_iter().map(CompiledCondition::parse).collect(),
            funcs: fields_list(o, &["modifier", "functions"]).into_iter().map(CompiledFunction::parse).collect(),
            entries: o
                .get("entries")
                .and_then(Value::as_array)
                .map(|a| a.iter().map(CompiledEntry::parse).collect())
                .unwrap_or_default(),
        }
    }

    pub fn roll<'t, F: Fn(&str) -> Option<&'t CompiledTable>>(
        &self,
        ctx: &LootEvalCtx<'_>,
        rng: &mut u64,
        table_lookup: &F,
        out: &mut Vec<ItemTemplate>,
    ) {
        if !self.conds.iter().all(|c| c.eval(ctx, rng)) {
            return;
        }
        let start = out.len();
        // Vanilla `LootPool.addRandomItems`: `rolls.getInt + floor(bonus_rolls.getFloat * luck)`
        let total_rolls = self
            .rolls
            .sample_i32(ctx, rng)
            .saturating_add((self.bonus_rolls.sample_f32(ctx, rng) * ctx.luck).floor() as i32)
            .max(0);
        let mut leaves = Vec::new();
        for _ in 0..total_rolls {
            leaves.clear();
            for e in &self.entries {
                e.expand(ctx, rng, &mut leaves);
            }
            let total_w: i32 = leaves.iter().map(|e| e.effective_weight(ctx.luck)).sum();
            if total_w <= 0 || leaves.is_empty() {
                continue;
            }
            let mut pick_w = rand_bound(rng, total_w as u32) as i32;
            for leaf in &leaves {
                let w = leaf.effective_weight(ctx.luck);
                if w <= 0 {
                    continue;
                }
                if pick_w < w {
                    leaf.roll_leaf(ctx, rng, table_lookup, out);
                    break;
                }
                pick_w -= w;
            }
        }
        apply_funcs(&self.funcs, ctx, rng, out, start);
    }
}

#[derive(Clone, Debug, Default)]
pub struct CompiledTable {
    pub pools: Vec<CompiledPool>,
    pub funcs: Vec<CompiledFunction>,
}

impl CompiledTable {
    pub fn parse(v: &Value) -> Self {
        let Some(o) = v.as_object() else { return Self::default() };
        Self {
            pools: o
                .get("pools")
                .and_then(Value::as_array)
                .map(|a| a.iter().map(CompiledPool::parse).collect())
                .unwrap_or_default(),
            funcs: fields_list(o, &["modifier", "functions"]).into_iter().map(CompiledFunction::parse).collect(),
        }
    }

    pub fn roll<'t, F: Fn(&str) -> Option<&'t CompiledTable>>(
        &self,
        ctx: &LootEvalCtx<'_>,
        rng: &mut u64,
        table_lookup: &F,
        out: &mut Vec<ItemTemplate>,
    ) {
        let start = out.len();
        for p in &self.pools {
            p.roll(ctx, rng, table_lookup, out);
        }
        apply_funcs(&self.funcs, ctx, rng, out, start);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn all_20_loot_item_conditions_evaluate_accurately() {
        rine_data::init();
        let c = ids();
        let d = rine_data::get();
        let pick_id = d.items.by_name("diamond_pickaxe").unwrap().id;
        let mut tool = ItemTemplate { item: pick_id, count: 1, damage: 0, patch: None };
        tpl_set_nbt(&mut tool, c.enchantments, Tag::compound().with("minecraft:fortune", Tag::Int(3)));
        let stone = d.blocks.parse_state("minecraft:wheat[age=7]").unwrap();
        let scores = [("kills", 5)];
        let env = [("minecraft:sky_light", Tag::Int(15))];

        let ctx = LootEvalCtx {
            tool: Some(&tool),
            block_state: Some(stone),
            explosion_radius: Some(1.0),
            killed_by_player: true,
            damage_type: Some("lava"),
            time_of_day: 25000,
            is_raining: true,
            is_thundering: false,
            enchantment_active: true,
            biome: Some("minecraft:plains"),
            dimension: Some("minecraft:overworld"),
            pos: Some([10, 64, 20]),
            entity_scores: &scores,
            entity_name: Some("minecraft:zombie"),
            entity_on_fire: true,
            entity_is_baby: false,
            env_attributes: &env,
            ..Default::default()
        };
        let mut rng = 42u64;

        let passing = [
            json!({"type": "minecraft:all_of", "terms": [{"type": "minecraft:killed_by_player"}]}),
            json!({"type": "minecraft:any_of", "terms": [{"type": "minecraft:random_chance", "chance": 0.0}, {"type": "minecraft:killed_by_player"}]}),
            json!({"type": "minecraft:inverted", "term": {"type": "minecraft:random_chance", "chance": 0.0}}),
            json!({"type": "minecraft:random_chance", "chance": 1.0}),
            json!({"type": "minecraft:random_chance_with_enchanted_bonus", "unenchanted_chance": 0.0, "enchantment": "minecraft:fortune", "enchanted_chance": {"base": 0.5, "per_level_above_first": 0.25}}),
            json!({"type": "minecraft:table_bonus", "enchantment": "minecraft:fortune", "chances": [0.0, 0.0, 0.0, 1.0]}),
            json!({"type": "minecraft:survives_explosion"}),
            json!({"type": "minecraft:killed_by_player"}),
            json!({"type": "minecraft:weather_check", "raining": true, "thundering": false}),
            json!({"type": "minecraft:time_check", "period": 24000, "value": {"min": 500, "max": 1500}}),
            json!({"type": "minecraft:enchantment_active_check", "active": true}),
            json!({"type": "minecraft:int_value_check", "value": 7, "range": {"min": 5, "max": 10}}),
            json!({"type": "minecraft:float_value_check", "value": 2.5, "range": {"min": 2.0, "max": 3.0}}),
            json!({"type": "minecraft:entity_scores", "scores": {"kills": {"min": 5, "max": 10}}}),
            json!({"type": "minecraft:damage_source_properties", "predicate": {"tags": [{"id": "minecraft:is_fire", "expected": true}]}}),
            json!({"type": "minecraft:entity_properties", "predicate": {"type": "minecraft:zombie", "flags": {"is_on_fire": true, "is_baby": false}}}),
            json!({"type": "minecraft:location_check", "predicate": {"biomes": "minecraft:plains", "dimension": "minecraft:overworld", "position": {"y": {"min": 60, "max": 70}}}}),
            json!({"type": "minecraft:match_block", "blocks": "minecraft:wheat", "state": {"age": "7"}}),
            json!({"type": "minecraft:match_tool", "predicate": {"items": "minecraft:diamond_pickaxe", "predicates": {"minecraft:enchantments": [{"enchantments": "minecraft:fortune", "levels": {"min": 2}}]}}}),
            json!({"type": "minecraft:environment_attribute_check", "attribute": "minecraft:sky_light", "value": 15}),
        ];
        assert_eq!(passing.len(), 20);
        for (i, cond_json) in passing.iter().enumerate() {
            let cond = CompiledCondition::parse(cond_json);
            assert!(cond.eval(&ctx, &mut rng), "condition #{i} failed: {cond_json}");
        }
    }

    #[test]
    fn key_loot_functions_enchant_smelt_copy_stew_and_discard_work() {
        rine_data::init();
        let c = ids();
        let d = rine_data::get();
        let book_id = d.items.by_name("book").unwrap().id;
        let ebk_id = d.items.by_name("enchanted_book").unwrap().id;
        let raw_iron = d.items.by_name("raw_iron").unwrap().id;
        let iron_ingot = d.items.by_name("iron_ingot").unwrap().id;
        let stew_id = d.items.by_name("suspicious_stew").unwrap().id;
        let mut rng = 12345u64;

        // 1. enchant_randomly & enchant_with_levels actually add enchantments on books/tools
        let mut book1 = ItemTemplate { item: book_id, count: 1, damage: 0, patch: None };
        let fn_rand = CompiledFunction::parse(&json!({"type": "minecraft:enchant_randomly"}));
        assert!(fn_rand.apply(&mut book1, &LootEvalCtx::default(), &mut rng));
        assert_eq!(book1.item, ebk_id);
        assert!(tpl_nbt(&book1, c.stored_enchantments).is_some());

        let mut book2 = ItemTemplate { item: book_id, count: 1, damage: 0, patch: None };
        let fn_lvl = CompiledFunction::parse(&json!({"type": "minecraft:enchant_with_levels", "levels": 30}));
        assert!(fn_lvl.apply(&mut book2, &LootEvalCtx::default(), &mut rng));
        assert_eq!(book2.item, ebk_id);
        assert!(tpl_nbt(&book2, c.stored_enchantments).is_some());

        // 2. furnace_smelt converts raw_iron -> iron_ingot
        let mut ore = ItemTemplate { item: raw_iron, count: 1, damage: 0, patch: None };
        let fn_smelt = CompiledFunction::parse(&json!({"type": "minecraft:furnace_smelt"}));
        assert!(fn_smelt.apply(&mut ore, &LootEvalCtx::default(), &mut rng));
        assert_eq!(ore.item, iron_ingot);

        // 3. set_stew_effect, set_enchantments, set_name, copy_components, discard
        let mut stew = ItemTemplate { item: stew_id, count: 1, damage: 0, patch: None };
        let fn_stew = CompiledFunction::parse(&json!({"type": "minecraft:set_stew_effect", "effects": [{"type": "minecraft:saturation", "duration": 7}]}));
        assert!(fn_stew.apply(&mut stew, &LootEvalCtx::default(), &mut rng));
        assert!(tpl_nbt(&stew, c.suspicious_stew_effects).is_some());

        let fn_name = CompiledFunction::parse(&json!({"type": "minecraft:set_name", "name": "Magic Stew"}));
        assert!(fn_name.apply(&mut stew, &LootEvalCtx::default(), &mut rng));
        assert_eq!(tpl_nbt(&stew, c.custom_name), Some(&Tag::String("Magic Stew".into())));

        let mut src_patch = ComponentPatch::default();
        src_patch.set_nbt(c.custom_name, Tag::String("Copied".into()));
        let mut copy_ctx = LootEvalCtx::default();
        copy_ctx.block_entity_components = Some(&src_patch);
        let mut dst = ItemTemplate { item: iron_ingot, count: 1, damage: 0, patch: None };
        let fn_copy = CompiledFunction::parse(&json!({"type": "minecraft:copy_components", "include": ["minecraft:custom_name"]}));
        assert!(fn_copy.apply(&mut dst, &copy_ctx, &mut rng));
        assert_eq!(tpl_nbt(&dst, c.custom_name), Some(&Tag::String("Copied".into())));

        let fn_discard = CompiledFunction::parse(&json!({"type": "minecraft:discard"}));
        assert!(!fn_discard.apply(&mut dst, &LootEvalCtx::default(), &mut rng));
    }

    #[test]
    fn pool_sequence_stops_on_first_failure_and_bonus_rolls_quality_dynamic_slots_work() {
        rine_data::init();
        let d = rine_data::get();
        let diamond = d.items.by_name("diamond").unwrap().id;
        let gold = d.items.by_name("gold_ingot").unwrap().id;
        let emerald = d.items.by_name("emerald").unwrap().id;
        let mut rng = 777u64;

        // 1. Sequence stops at failing middle child (only diamond emitted, NOT emerald)
        let seq_tbl = CompiledTable::parse(&json!({
            "pools": [{
                "rolls": 1,
                "entries": [{
                    "type": "minecraft:sequence",
                    "children": [
                        {"type": "minecraft:item", "name": "minecraft:diamond"},
                        {"type": "minecraft:item", "name": "minecraft:gold_ingot", "conditions": [{"type": "minecraft:killed_by_player"}]},
                        {"type": "minecraft:item", "name": "minecraft:emerald"}
                    ]
                }]
            }]
        }));
        let mut out = Vec::new();
        let no_tbl = |_: &str| -> Option<&CompiledTable> { None };
        seq_tbl.roll(&LootEvalCtx { killed_by_player: false, ..Default::default() }, &mut rng, &no_tbl, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].item, diamond);

        // 2. bonus_rolls + quality respond to Luck
        let luck_tbl = CompiledTable::parse(&json!({
            "pools": [{
                "rolls": 1,
                "bonus_rolls": 2.0,
                "entries": [
                    {"type": "minecraft:item", "name": "minecraft:gold_ingot", "weight": 1, "quality": -1},
                    {"type": "minecraft:item", "name": "minecraft:emerald", "weight": 0, "quality": 2}
                ]
            }]
        }));
        out.clear();
        luck_tbl.roll(&LootEvalCtx { luck: 2.0, ..Default::default() }, &mut rng, &no_tbl, &mut out);
        // rolls = 1 + floor(2.0 * 2.0) = 5; gold weight = max(1 + -2, 0) = 0; emerald weight = 4 -> all 5 are emerald!
        assert_eq!(out.len(), 5);
        assert!(out.iter().all(|t| t.item == emerald));

        // 3. dynamic and slots entries emit context items
        let dyn_tbl = CompiledTable::parse(&json!({
            "pools": [
                {"rolls": 1, "entries": [{"type": "minecraft:dynamic", "name": "minecraft:contents"}]},
                {"rolls": 1, "entries": [{"type": "minecraft:slots"}]}
            ]
        }));
        let dyn_items = [ItemTemplate { item: diamond, count: 2, damage: 0, patch: None }];
        let slot_items = [ItemTemplate { item: gold, count: 3, damage: 0, patch: None }];
        out.clear();
        dyn_tbl.roll(
            &LootEvalCtx { dynamic_drops: &dyn_items, slot_items: &slot_items, ..Default::default() },
            &mut rng,
            &no_tbl,
            &mut out,
        );
        assert_eq!(out.len(), 2);
        assert_eq!((out[0].item, out[0].count), (diamond, 2));
        assert_eq!((out[1].item, out[1].count), (gold, 3));
    }
}
