//! Vanilla 26.3 LootItemFunctions (42/42) and LootPool/LootTable evaluator (9/9 entry types).
//!
//! Companion to [super::loot_cond] (20/20 conditions + context/providers).

use super::loot_cond::{
    ensure_ns, fields_list, get_nbt_path, json_to_tag, rand_bound, rand_f32, resolve_item_ids,
    resolve_registry_names, short_id, tpl_enchant_level, tpl_nbt, tpl_set_nbt,
    upsert_compound_field,
};
pub use super::loot_cond::{CompiledCondition, LootEvalCtx, NumProvider};
use super::{
    ids, patch_from_nbt, ComponentPatch, ComponentVal, ContainerContents, ItemListContents,
    ItemTemplate, DYE_COLORS,
};
use rine_protocol::nbt::Tag;
use serde_json::{Map, Value};
use std::sync::{Arc, OnceLock};

/// Vanilla `DyeColor.textureDiffuseColor` (RGB) indexed by `DyeColor.id` (`0..16`).
const DYE_DIFFUSE: [u32; 16] = [
    16383998, 16351261, 13061821, 3847130, 16701501, 8439583, 15961002, 4673362,
    10329495, 1481884, 8991416, 3949738, 8606770, 6192150, 11546150, 1908001,
];

#[derive(Clone, Copy, Debug)]
pub enum ListOp {
    ReplaceAll,
    ReplaceSection { offset: usize, size: Option<usize> },
    Insert { offset: usize },
    Append,
}

impl ListOp {
    fn parse(o: &Map<String, Value>) -> Self {
        match o.get("mode").and_then(Value::as_str).unwrap_or("replace_all") {
            "replace_section" => Self::ReplaceSection {
                offset: o.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize,
                size: o.get("size").and_then(Value::as_u64).map(|x| x as usize),
            },
            "insert" => Self::Insert {
                offset: o.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize,
            },
            "append" => Self::Append,
            _ => Self::ReplaceAll,
        }
    }

    fn apply<T>(self, mut cur: Vec<T>, vals: Vec<T>) -> Vec<T> {
        match self {
            Self::ReplaceAll => vals,
            Self::Append => {
                cur.extend(vals);
                cur
            }
            Self::Insert { offset } => {
                let idx = offset.min(cur.len());
                cur.splice(idx..idx, vals);
                cur
            }
            Self::ReplaceSection { offset, size } => {
                let start = offset.min(cur.len());
                let end = start.saturating_add(size.unwrap_or(vals.len())).min(cur.len());
                cur.splice(start..end, vals);
                cur
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum CopyCompSource {
    BlockEntity,
    This,
    Tool,
}

#[derive(Clone, Debug)]
pub enum CopyNbtSource {
    BlockEntity,
    This,
    Attacker,
    DirectAttacker,
    Storage(String),
}

#[derive(Clone, Copy, Debug)]
pub enum CopyNbtMerge {
    Replace,
    Append,
    Merge,
}

#[derive(Clone, Debug)]
pub struct CustomModelDataOp {
    pub floats: Option<(Vec<NumProvider>, ListOp)>,
    pub flags: Option<(Vec<bool>, ListOp)>,
    pub strings: Option<(Vec<String>, ListOp)>,
    pub colors: Option<(Vec<NumProvider>, ListOp)>,
}

#[derive(Clone, Debug)]
pub struct FireworkExplosionOp {
    pub shape: Option<String>,
    pub colors: Option<Vec<i32>>,
    pub fade_colors: Option<Vec<i32>>,
    pub trail: Option<bool>,
    pub twinkle: Option<bool>,
}

// ------------------------------------------------------------------ 42 LootItemFunctions

#[derive(Clone, Copy, Debug)]
pub enum BonusFormula {
    OreDrops,
    BinomialWithBonusCount { extra: i32, probability: f32 },
    UniformBonusCount { bonus_multiplier: i32 },
}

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
    CopyComponents { source: CopyCompSource, include: Option<Vec<u32>>, exclude: Vec<u32> },
    CopyCustomData { source: CopyNbtSource, ops: Vec<(String, String, CopyNbtMerge)> },
    CopyName,
    CopyState { block: u32, properties: Vec<String> },
    Discard,
    EnchantRandomly { options: Vec<String>, include_additional_cost: bool },
    EnchantWithLevels { levels: NumProvider, options: Vec<String>, include_additional_cost: bool },
    EnchantedCountIncrease { enchant: String, count: NumProvider, limit: Option<i32> },
    ExplorationMap { destination: String, decoration: String, zoom: u8, search_radius: i32, skip_existing_chunks: bool },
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
    SetCustomModelData(CustomModelDataOp),
    SetDamage { damage: NumProvider, add: bool },
    SetEnchantments { enchants: Vec<(String, NumProvider)>, add: bool },
    SetFireworkExplosion(FireworkExplosionOp),
    SetFireworks { flight_duration: Option<i32>, explosions: Option<Tag> },
    SetInstrument(Vec<String>),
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

fn parse_color_provider(v: &Value) -> NumProvider {
    if let Some(arr) = v.as_array() {
        if arr.len() == 3 {
            let ch = |i: usize| (arr[i].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) * 255.0).round() as i32;
            return NumProvider::Const(((ch(0) << 16) | (ch(1) << 8) | ch(2)) as f32);
        }
    }
    NumProvider::parse(v)
}

fn parse_cmd_list<T>(v: &Value, f: impl Fn(&Value) -> Option<T>) -> (Vec<T>, ListOp) {
    match v {
        Value::Array(a) => (a.iter().filter_map(f).collect(), ListOp::ReplaceAll),
        Value::Object(o) => {
            let vals = o
                .get("values")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(f).collect())
                .unwrap_or_default();
            (vals, ListOp::parse(o))
        }
        _ => (Vec::new(), ListOp::ReplaceAll),
    }
}

fn parse_int_color_list(v: &Value) -> Vec<i32> {
    v.as_array()
        .map(|a| a.iter().filter_map(|e| e.as_i64().map(|x| x as i32)).collect())
        .unwrap_or_default()
}

fn merge_nbt_compound(dst: &mut Vec<(String, Tag)>, src: &[(String, Tag)]) {
    for (k, sv) in src {
        if let Tag::Compound(sf) = sv {
            if let Some((_, Tag::Compound(df))) = dst.iter_mut().find(|(dk, _)| dk == k) {
                merge_nbt_compound(df, sf);
                continue;
            }
        }
        upsert_compound_field(dst, k.clone(), sv.clone());
    }
}

fn apply_nbt_path_op(root: &mut Vec<(String, Tag)>, target_path: &str, val: Tag, op: CopyNbtMerge) {
    let trimmed = target_path.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        if let Tag::Compound(sf) = val {
            match op {
                CopyNbtMerge::Replace => *root = sf,
                CopyNbtMerge::Merge => merge_nbt_compound(root, &sf),
                CopyNbtMerge::Append => {}
            }
        }
        return;
    }
    let parts: Vec<&str> = trimmed.split('.').collect();
    let mut cur = root;
    for &seg in &parts[..parts.len() - 1] {
        let idx = if let Some(pos) = cur.iter().position(|(k, _)| k == seg) {
            if !matches!(cur[pos].1, Tag::Compound(_)) {
                cur[pos].1 = Tag::Compound(Vec::new());
            }
            pos
        } else {
            cur.push((seg.to_string(), Tag::Compound(Vec::new())));
            cur.len() - 1
        };
        if let Tag::Compound(ref mut next) = cur[idx].1 {
            cur = next;
        } else {
            return;
        }
    }
    let leaf = parts[parts.len() - 1].to_string();
    match op {
        CopyNbtMerge::Replace => upsert_compound_field(cur, leaf, val),
        CopyNbtMerge::Append => {
            if let Some((_, existing)) = cur.iter_mut().find(|(k, _)| *k == leaf) {
                if let Tag::List(ref mut list) = existing {
                    list.push(val);
                } else {
                    *existing = Tag::List(vec![val]);
                }
            } else {
                cur.push((leaf, Tag::List(vec![val])));
            }
        }
        CopyNbtMerge::Merge => {
            if let Tag::Compound(sf) = val {
                if let Some((_, Tag::Compound(ref mut df))) = cur.iter_mut().find(|(k, _)| *k == leaf) {
                    merge_nbt_compound(df, &sf);
                } else {
                    upsert_compound_field(cur, leaf, Tag::Compound(sf));
                }
            } else {
                upsert_compound_field(cur, leaf, val);
            }
        }
    }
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
                let source = match o.get("source").and_then(Value::as_str).unwrap_or("block_entity") {
                    "this" => CopyCompSource::This,
                    "tool" => CopyCompSource::Tool,
                    _ => CopyCompSource::BlockEntity,
                };
                let include = o.get("include").and_then(Value::as_array).map(|a| {
                    a.iter().filter_map(Value::as_str).filter_map(|s| reg_comp.id_with_default_ns(s)).collect()
                });
                let exclude = o
                    .get("exclude")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).filter_map(|s| reg_comp.id_with_default_ns(s)).collect())
                    .unwrap_or_default();
                CompiledOp::CopyComponents { source, include, exclude }
            }
            "copy_custom_data" => {
                let source = match o.get("source") {
                    Some(Value::String(s)) => match s.as_str() {
                        "this" => CopyNbtSource::This,
                        "attacker" | "attacking_player" => CopyNbtSource::Attacker,
                        "direct_attacker" => CopyNbtSource::DirectAttacker,
                        _ => CopyNbtSource::BlockEntity,
                    },
                    Some(Value::Object(so)) => match so.get("type").and_then(Value::as_str).map(short_id).unwrap_or("") {
                        "storage" => CopyNbtSource::Storage(
                            so.get("source").and_then(Value::as_str).map(ensure_ns).unwrap_or_default(),
                        ),
                        _ => match so.get("target").and_then(Value::as_str).unwrap_or("block_entity") {
                            "this" => CopyNbtSource::This,
                            "attacker" | "attacking_player" => CopyNbtSource::Attacker,
                            "direct_attacker" => CopyNbtSource::DirectAttacker,
                            _ => CopyNbtSource::BlockEntity,
                        },
                    },
                    _ => CopyNbtSource::BlockEntity,
                };
                let ops = o
                    .get("ops")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|e| {
                                let s = e.get("source")?.as_str()?.to_string();
                                let t = e.get("target")?.as_str()?.to_string();
                                let op = match e.get("op").and_then(Value::as_str).unwrap_or("replace") {
                                    "append" => CopyNbtMerge::Append,
                                    "merge" => CopyNbtMerge::Merge,
                                    _ => CopyNbtMerge::Replace,
                                };
                                Some((s, t, op))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                CompiledOp::CopyCustomData { source, ops }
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
                destination: o
                    .get("destination")
                    .and_then(|dv| match dv {
                        Value::String(s) => Some(s.clone()),
                        Value::Array(a) => a.first().and_then(Value::as_str).map(str::to_string),
                        _ => None,
                    })
                    .unwrap_or_else(|| "#minecraft:on_woodland_mansions_maps".to_string()),
                decoration: o.get("decoration").and_then(Value::as_str).unwrap_or("minecraft:mansion").to_string(),
                zoom: o.get("zoom").and_then(Value::as_i64).unwrap_or(2).clamp(0, 4) as u8,
                search_radius: o.get("search_radius").and_then(Value::as_i64).unwrap_or(50).clamp(1, 500) as i32,
                skip_existing_chunks: o.get("skip_existing_chunks").and_then(Value::as_bool).unwrap_or(true),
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
            "set_custom_model_data" => CompiledOp::SetCustomModelData(CustomModelDataOp {
                floats: o.get("floats").map(|fv| parse_cmd_list(fv, |x| Some(NumProvider::parse(x)))),
                flags: o.get("flags").map(|fv| parse_cmd_list(fv, Value::as_bool)),
                strings: o.get("strings").map(|sv| parse_cmd_list(sv, |x| x.as_str().map(str::to_string))),
                colors: o.get("colors").map(|cv| parse_cmd_list(cv, |x| Some(parse_color_provider(x)))),
            }),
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
            "set_firework_explosion" => CompiledOp::SetFireworkExplosion(FireworkExplosionOp {
                shape: o.get("shape").and_then(Value::as_str).map(|s| short_id(s).to_string()),
                colors: o.get("colors").map(parse_int_color_list),
                fade_colors: o.get("fade_colors").map(parse_int_color_list),
                trail: o.get("trail").and_then(Value::as_bool),
                twinkle: o.get("twinkle").and_then(Value::as_bool),
            }),
            "set_fireworks" => CompiledOp::SetFireworks {
                flight_duration: o.get("flight_duration").and_then(Value::as_i64).map(|x| x as i32),
                explosions: o.get("explosions").map(json_to_tag),
            },
            "set_instrument" => CompiledOp::SetInstrument(
                o.get("options")
                    .map(|ov| resolve_registry_names("minecraft:instrument", ov))
                    .unwrap_or_else(|| vec!["minecraft:ponder_goat_horn".to_string()]),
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
                    .map(|ov| resolve_registry_names("minecraft:potion", ov))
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
}

/// Zero-cost table-rolling hook so `CompiledFunction`/`CompiledEntry`/`CompiledPool` stay acyclic with `CompiledTable`.
pub trait TableRoller {
    fn roll_table(&self, id: &str, ctx: &LootEvalCtx<'_>, rng: &mut u64, out: &mut Vec<ItemTemplate>);
}

struct NoopRoller;
impl TableRoller for NoopRoller {
    #[inline]
    fn roll_table(&self, _id: &str, _ctx: &LootEvalCtx<'_>, _rng: &mut u64, _out: &mut Vec<ItemTemplate>) {}
}

impl CompiledFunction {
    /// Applies this loot function to `item`. Returns `false` if the item is discarded.
    pub fn apply(&self, item: &mut ItemTemplate, ctx: &LootEvalCtx<'_>, rng: &mut u64) -> bool {
        self.apply_with_roller(item, ctx, rng, &NoopRoller)
    }

    /// Applies this loot function with a loot-table roller (used by `set_contents`).
    pub fn apply_with_roller<R: TableRoller>(
        &self,
        item: &mut ItemTemplate,
        ctx: &LootEvalCtx<'_>,
        rng: &mut u64,
        roller: &R,
    ) -> bool {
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
                let chosen = if !options.is_empty() {
                    Some(options[rand_bound(rng, options.len() as u32) as usize].clone())
                } else {
                    d.registries.find("minecraft:potion").and_then(|reg| {
                        (!reg.entries.is_empty())
                            .then(|| reg.entries[rand_bound(rng, reg.entries.len() as u32) as usize].clone())
                    })
                };
                if let Some(pot) = chosen {
                    tpl_set_nbt(item, c.potion_contents, Tag::compound().with("potion", Tag::String(pot)));
                }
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
                let reg = super::enchant_data::registry();
                if let Some((pick, lvl)) = reg.pick_random_for_item(item.item, options, rng) {
                    apply_enchant_to_item(item, pick.name(), lvl, false);
                    if *include_additional_cost && ctx.allow_additional_cost {
                        let cost = 2 + rand_bound(rng, (5 + lvl * 10).max(1) as u32) as i32 + 3 * lvl;
                        tpl_set_nbt(item, c.additional_trade_cost, Tag::Int(cost));
                    }
                }
            }
            CompiledOp::EnchantWithLevels { levels, options, include_additional_cost } => {
                let cost = levels.sample_i32(ctx, rng).max(1);
                let reg = super::enchant_data::registry();
                let enchantability = tpl_nbt(item, c.enchantable)
                    .and_then(|t| match t {
                        Tag::Compound(_) => t.get("value").and_then(Tag::as_int),
                        _ => t.as_int(),
                    })
                    .unwrap_or_else(|| super::enchant_data::EnchantRegistry::default_enchantability(item.item));
                let chosen = reg.select_enchantments_with_levels(item.item, cost, enchantability, options, rng);
                for (def, lvl) in &chosen {
                    apply_enchant_to_item(item, def.name(), *lvl, false);
                }
                if !chosen.is_empty() && *include_additional_cost && ctx.allow_additional_cost {
                    tpl_set_nbt(item, c.additional_trade_cost, Tag::Int(cost));
                }
            }
            CompiledOp::SetEnchantments { enchants, add } => {
                for (name, prov) in enchants {
                    let lvl = prov.sample_i32(ctx, rng);
                    apply_enchant_to_item(item, name, lvl, *add);
                }
            }
            CompiledOp::CopyComponents { source, include, exclude } => {
                let src_opt = match source {
                    CopyCompSource::BlockEntity => ctx.block_entity_components,
                    CopyCompSource::This => ctx.entity_components,
                    CopyCompSource::Tool => ctx.tool.and_then(|t| t.patch.as_deref()),
                };
                if let Some(src) = src_opt {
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
                                upsert_compound_field(&mut comp, prop.clone(), Tag::String(val.to_string()));
                            }
                        }
                        if !comp.is_empty() {
                            tpl_set_nbt(item, c.block_state, Tag::Compound(comp));
                        }
                    }
                }
            }
            CompiledOp::CopyCustomData { source, ops } => {
                let owned_storage;
                let src_opt: Option<&Tag> = match source {
                    CopyNbtSource::BlockEntity => ctx.block_entity_nbt,
                    CopyNbtSource::This => ctx.entity_nbt,
                    CopyNbtSource::Attacker => ctx.attacker_nbt,
                    CopyNbtSource::DirectAttacker => ctx.direct_attacker_nbt.or(ctx.attacker_nbt),
                    CopyNbtSource::Storage(id) => {
                        owned_storage = ctx.storage_lookup.and_then(|f| f(id));
                        owned_storage.as_ref()
                    }
                };
                if let Some(src) = src_opt {
                    let mut cd = match tpl_nbt(item, c.custom_data) {
                        Some(Tag::Compound(existing)) => existing.clone(),
                        _ => Vec::new(),
                    };
                    let mut modified = false;
                    for (skey, tkey, op) in ops {
                        if let Some(val) = get_nbt_path(src, skey) {
                            apply_nbt_path_op(&mut cd, tkey, val.clone(), *op);
                            modified = true;
                        }
                    }
                    if modified {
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
                    return modifier.apply_with_roller(item, ctx, rng, roller);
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
                                if modifier.apply_with_roller(&mut inner, ctx, rng, roller) && inner.count > 0 {
                                    *opt = Some(inner);
                                }
                            }
                        }
                        let p = item.patch.get_or_insert_with(|| Arc::new(ComponentPatch::default()));
                        Arc::make_mut(p).set_container(c.container, Arc::new(ContainerContents::from_slots(slots)));
                    }
                } else if *component == c.bundle_contents || *component == c.charged_projectiles {
                    if let Some(il) = item.patch.as_deref().and_then(|p| p.get_item_list(*component)) {
                        let sel = il.selected_item();
                        let mut next = Vec::with_capacity(il.items().len());
                        for mut inner in il.items().iter().cloned() {
                            if modifier.apply_with_roller(&mut inner, ctx, rng, roller) && inner.count > 0 {
                                next.push(inner);
                            }
                        }
                        let p = item.patch.get_or_insert_with(|| Arc::new(ComponentPatch::default()));
                        Arc::make_mut(p).set(
                            *component,
                            ComponentVal::ItemList(Arc::new(ItemListContents::from_items_selected(next, sel))),
                        );
                    }
                }
            }
            CompiledOp::Sequence(funcs) => {
                for f in funcs {
                    if !f.apply_with_roller(item, ctx, rng, roller) {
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
                    upsert_compound_field(&mut cur, "title".into(), Tag::compound().with("raw", Tag::String(t.clone())));
                }
                if let Some(a) = author {
                    upsert_compound_field(&mut cur, "author".into(), Tag::String(a.clone()));
                }
                if let Some(g) = generation {
                    upsert_compound_field(&mut cur, "generation".into(), Tag::Int(*g));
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
                for e in entries {
                    e.expand_and_roll(ctx, rng, roller, &mut generated);
                }
                if *component == c.container {
                    let slots = generated.into_iter().map(Some).collect();
                    let p = item.patch.get_or_insert_with(|| Arc::new(ComponentPatch::default()));
                    Arc::make_mut(p).set_container(c.container, Arc::new(ContainerContents::from_slots(slots)));
                } else if *component == c.bundle_contents || *component == c.charged_projectiles {
                    let p = item.patch.get_or_insert_with(|| Arc::new(ComponentPatch::default()));
                    Arc::make_mut(p).set(
                        *component,
                        ComponentVal::ItemList(Arc::new(ItemListContents::from_items(generated))),
                    );
                }
            }
            CompiledOp::SetCustomData(tag) => tpl_set_nbt(item, c.custom_data, tag.clone()),
            CompiledOp::SetCustomModelData(op) => {
                let cur = tpl_nbt(item, c.custom_model_data);
                let mut floats: Vec<Tag> = cur
                    .and_then(|t| match t.get("floats") {
                        Some(Tag::List(l)) => Some(l.clone()),
                        _ => None,
                    })
                    .unwrap_or_default();
                let mut flags: Vec<Tag> = cur
                    .and_then(|t| match t.get("flags") {
                        Some(Tag::List(l)) => Some(l.clone()),
                        _ => None,
                    })
                    .unwrap_or_default();
                let mut strings: Vec<Tag> = cur
                    .and_then(|t| match t.get("strings") {
                        Some(Tag::List(l)) => Some(l.clone()),
                        _ => None,
                    })
                    .unwrap_or_default();
                let mut colors: Vec<i32> = cur
                    .and_then(|t| match t.get("colors") {
                        Some(Tag::IntArray(v)) => Some(v.clone()),
                        Some(Tag::List(l)) => Some(l.iter().filter_map(Tag::as_int).collect()),
                        _ => None,
                    })
                    .unwrap_or_default();
                if let Some((provs, lop)) = &op.floats {
                    let vals = provs.iter().map(|p| Tag::Float(p.sample_f32(ctx, rng))).collect();
                    floats = lop.apply(floats, vals);
                }
                if let Some((bs, lop)) = &op.flags {
                    let vals = bs.iter().map(|&b| Tag::bool(b)).collect();
                    flags = lop.apply(flags, vals);
                }
                if let Some((ss, lop)) = &op.strings {
                    let vals = ss.iter().map(|s| Tag::String(s.clone())).collect();
                    strings = lop.apply(strings, vals);
                }
                if let Some((provs, lop)) = &op.colors {
                    let vals = provs.iter().map(|p| p.sample_i32(ctx, rng)).collect();
                    colors = lop.apply(colors, vals);
                }
                let mut out = Tag::compound();
                if !floats.is_empty() {
                    out.put("floats", Tag::List(floats));
                }
                if !flags.is_empty() {
                    out.put("flags", Tag::List(flags));
                }
                if !strings.is_empty() {
                    out.put("strings", Tag::List(strings));
                }
                if !colors.is_empty() {
                    out.put("colors", Tag::IntArray(colors));
                }
                tpl_set_nbt(item, c.custom_model_data, out);
            }
            CompiledOp::SetFireworkExplosion(op) => {
                let cur = tpl_nbt(item, c.firework_explosion);
                let shape = op
                    .shape
                    .clone()
                    .or_else(|| cur.and_then(|t| t.get_str("shape")).map(str::to_string))
                    .unwrap_or_else(|| "small_ball".to_string());
                let extract_ints = |t: Option<&Tag>, key: &str| -> Vec<i32> {
                    match t.and_then(|x| x.get(key)) {
                        Some(Tag::IntArray(v)) => v.clone(),
                        Some(Tag::List(l)) => l.iter().filter_map(Tag::as_int).collect(),
                        _ => Vec::new(),
                    }
                };
                let colors = op.colors.clone().unwrap_or_else(|| extract_ints(cur, "colors"));
                let fade_colors = op.fade_colors.clone().unwrap_or_else(|| extract_ints(cur, "fade_colors"));
                let has_trail = op
                    .trail
                    .unwrap_or_else(|| cur.is_some_and(|t| t.get_bool_or("has_trail", false)));
                let has_twinkle = op
                    .twinkle
                    .unwrap_or_else(|| cur.is_some_and(|t| t.get_bool_or("has_twinkle", false)));
                let fw = Tag::compound()
                    .with("shape", Tag::String(shape))
                    .with("colors", Tag::IntArray(colors))
                    .with("fade_colors", Tag::IntArray(fade_colors))
                    .with("has_trail", Tag::bool(has_trail))
                    .with("has_twinkle", Tag::bool(has_twinkle));
                tpl_set_nbt(item, c.firework_explosion, fw);
            }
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
            CompiledOp::SetInstrument(options) => {
                if !options.is_empty() {
                    let chosen = options[rand_bound(rng, options.len() as u32) as usize].clone();
                    tpl_set_nbt(item, c.instrument, Tag::String(chosen));
                }
            }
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
                let n = rolls.sample_i32(ctx, rng).max(0);
                if n > 0 {
                    let mut r_total = 0u32;
                    let mut g_total = 0u32;
                    let mut b_total = 0u32;
                    let mut intensity_total = 0u32;
                    let mut count = 0u32;
                    if let Some(cur) = tpl_nbt(item, c.dyed_color).and_then(|t| match t {
                        Tag::Compound(_) => t.get("rgb").and_then(Tag::as_int),
                        _ => t.as_int(),
                    }) {
                        let cur = cur as u32;
                        let (r, g, b) = ((cur >> 16) & 0xFF, (cur >> 8) & 0xFF, cur & 0xFF);
                        intensity_total += r.max(g).max(b);
                        r_total += r;
                        g_total += g;
                        b_total += b;
                        count += 1;
                    }
                    for _ in 0..n {
                        let rgb = DYE_DIFFUSE[rand_bound(rng, DYE_COLORS.len() as u32) as usize];
                        let (r, g, b) = ((rgb >> 16) & 0xFF, (rgb >> 8) & 0xFF, rgb & 0xFF);
                        intensity_total += r.max(g).max(b);
                        r_total += r;
                        g_total += g;
                        b_total += b;
                        count += 1;
                    }
                    if count > 0 {
                        let mut r = r_total / count;
                        let mut g = g_total / count;
                        let mut b = b_total / count;
                        let avg_intensity = intensity_total as f32 / count as f32;
                        let res_intensity = r.max(g).max(b) as f32;
                        if res_intensity > 0.0 {
                            r = ((r as f32 * avg_intensity / res_intensity) as u32).min(255);
                            g = ((g as f32 * avg_intensity / res_intensity) as u32).min(255);
                            b = ((b as f32 * avg_intensity / res_intensity) as u32).min(255);
                        }
                        let rgb = (r << 16) | (g << 8) | b;
                        tpl_set_nbt(item, c.dyed_color, Tag::Int(rgb as i32));
                    }
                }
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
            CompiledOp::ExplorationMap { destination, decoration, zoom, search_radius, skip_existing_chunks } => {
                if let Some(fmap) = d.registries.id("minecraft:item", "minecraft:filled_map") {
                    let target = if let Some(origin) = ctx.origin {
                        if let Some(locator) = ctx.locate_structure {
                            match locator(origin, destination, *search_radius, *skip_existing_chunks) {
                                Some(pos) => Some(pos),
                                None => None,
                            }
                        } else {
                            let dx = rand_bound(rng, 512) as i32 - 256;
                            let dz = rand_bound(rng, 512) as i32 - 256;
                            Some(((origin[0].round() as i32) + dx, (origin[2].round() as i32) + dz))
                        }
                    } else if ctx.locate_structure.is_some() {
                        None
                    } else {
                        Some((0, 0))
                    };
                    if let Some((tx, tz)) = target {
                        item.item = fmap;
                        // High non-colliding fallback range when no MapStorage allocator hook is provided.
                        static NEXT_FALLBACK_EXPLORATION_MAP_ID: std::sync::atomic::AtomicI32 =
                            std::sync::atomic::AtomicI32::new(1_000_000_000);
                        let map_id = match ctx.create_exploration_map {
                            Some(alloc) => alloc(tx, tz, *zoom),
                            None => NEXT_FALLBACK_EXPLORATION_MAP_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                        };
                        tpl_set_nbt(item, c.map_id, Tag::Int(map_id));
                        let decs = Tag::compound().with(
                            "+",
                            Tag::compound()
                                .with("type", Tag::String(ensure_ns(decoration)))
                                .with("x", Tag::Double(tx as f64))
                                .with("z", Tag::Double(tz as f64))
                                .with("rotation", Tag::Float(180.0)),
                        );
                        tpl_set_nbt(item, c.map_decorations, decs);
                    }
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
                let items = o.get("items").or_else(|| o.get("name")).and_then(Value::as_str).map(|n| {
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

    /// Expands this entry into weighted leaf entries for pool selection, enforcing exact
    /// vanilla `TagEntry` (`expand: true` = one weighted entry per tag item), `Alternatives`
    /// (first passing), `Group` (all passing), and `Sequence` (stop on first fail).
    fn expand<'a>(&'a self, ctx: &LootEvalCtx<'_>, rng: &mut u64, out: &mut Vec<ExpandedLeaf<'a>>) -> bool {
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
            CompiledEntryKind::Tag { items, expand: true } => {
                for &id in items {
                    out.push(ExpandedLeaf { entry: self, tag_item: Some(id) });
                }
                !items.is_empty()
            }
            _ => {
                out.push(ExpandedLeaf { entry: self, tag_item: None });
                true
            }
        }
    }

    fn expand_and_roll<R: TableRoller>(
        &self,
        ctx: &LootEvalCtx<'_>,
        rng: &mut u64,
        roller: &R,
        out: &mut Vec<ItemTemplate>,
    ) {
        let mut leaves = Vec::new();
        self.expand(ctx, rng, &mut leaves);
        for leaf in leaves {
            leaf.entry.roll_leaf(leaf.tag_item, ctx, rng, roller, out);
        }
    }

    fn roll_leaf<R: TableRoller>(
        &self,
        tag_item: Option<u32>,
        ctx: &LootEvalCtx<'_>,
        rng: &mut u64,
        roller: &R,
        out: &mut Vec<ItemTemplate>,
    ) {
        let start = out.len();
        if let Some(id) = tag_item {
            out.push(ItemTemplate { item: id, count: 1, damage: 0, patch: None });
        } else {
            match &self.kind {
                CompiledEntryKind::Empty => {}
                CompiledEntryKind::Item(id) => out.push(ItemTemplate { item: *id, count: 1, damage: 0, patch: None }),
                CompiledEntryKind::Tag { items, .. } => {
                    for &id in items {
                        out.push(ItemTemplate { item: id, count: 1, damage: 0, patch: None });
                    }
                }
                CompiledEntryKind::LootTable(id) => roller.roll_table(id, ctx, rng, out),
                CompiledEntryKind::Dynamic(_) => out.extend(ctx.dynamic_drops.iter().cloned()),
                CompiledEntryKind::Slots => out.extend(ctx.slot_items.iter().cloned()),
                CompiledEntryKind::Alternatives(_) | CompiledEntryKind::Group(_) | CompiledEntryKind::Sequence(_) => {}
            }
        }
        apply_funcs(&self.funcs, ctx, rng, roller, out, start);
    }
}

#[derive(Clone, Copy)]
struct ExpandedLeaf<'a> {
    entry: &'a CompiledEntry,
    tag_item: Option<u32>,
}

fn apply_funcs<R: TableRoller>(
    funcs: &[CompiledFunction],
    ctx: &LootEvalCtx<'_>,
    rng: &mut u64,
    roller: &R,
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
            if !f.apply_with_roller(&mut out[i], ctx, rng, roller) {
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

    pub fn roll<R: TableRoller>(
        &self,
        ctx: &LootEvalCtx<'_>,
        rng: &mut u64,
        roller: &R,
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
            let total_w: i32 = leaves.iter().map(|e| e.entry.effective_weight(ctx.luck)).sum();
            if total_w <= 0 || leaves.is_empty() {
                continue;
            }
            let mut pick_w = rand_bound(rng, total_w as u32) as i32;
            for leaf in &leaves {
                let w = leaf.entry.effective_weight(ctx.luck);
                if w <= 0 {
                    continue;
                }
                if pick_w < w {
                    leaf.entry.roll_leaf(leaf.tag_item, ctx, rng, roller, out);
                    break;
                }
                pick_w -= w;
            }
        }
        apply_funcs(&self.funcs, ctx, rng, roller, out, start);
    }
}

#[derive(Clone, Debug, Default)]
pub struct CompiledTable {
    pub pools: Vec<CompiledPool>,
    pub funcs: Vec<CompiledFunction>,
}

struct LookupRoller<'a, 't, F: Fn(&str) -> Option<&'t CompiledTable>>(&'a F);

impl<'t, F: Fn(&str) -> Option<&'t CompiledTable>> TableRoller for LookupRoller<'_, 't, F> {
    fn roll_table(&self, id: &str, ctx: &LootEvalCtx<'_>, rng: &mut u64, out: &mut Vec<ItemTemplate>) {
        if let Some(sub) = (self.0)(id) {
            sub.roll(ctx, rng, self.0, out);
        }
    }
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
        let roller = LookupRoller(table_lookup);
        let start = out.len();
        for p in &self.pools {
            p.roll(ctx, rng, &roller, out);
        }
        apply_funcs(&self.funcs, ctx, rng, &roller, out, start);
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

    #[test]
    fn loot_eval_and_cond_parity_fixes_work() {
        rine_data::init();
        let (c, d) = (ids(), rine_data::get());
        let stick = d.items.by_name("stick").unwrap().id;
        let bundle = d.items.by_name("bundle").unwrap().id;
        let (map_item, fmap_item) = (d.items.by_name("map").unwrap().id, d.items.by_name("filled_map").unwrap().id);
        let mut rng = 99u64;

        // 1. set_custom_model_data & set_firework_explosion strip wrapper fields
        let mut item = ItemTemplate { item: stick, count: 1, damage: 0, patch: None };
        let fn_cmd = CompiledFunction::parse(&json!({
            "function": "minecraft:set_custom_model_data",
            "conditions": [{"condition": "minecraft:random_chance", "chance": 1.0}],
            "floats": {"values": [1.5], "mode": "replace_all"},
            "strings": {"values": ["alpha"], "mode": "replace_all"}
        }));
        assert!(fn_cmd.apply(&mut item, &LootEvalCtx::default(), &mut rng));
        let cmd_tag = tpl_nbt(&item, c.custom_model_data).unwrap();
        assert!(cmd_tag.get("function").is_none() && cmd_tag.get("conditions").is_none() && cmd_tag.get("floats").is_some());

        let fn_fw = CompiledFunction::parse(&json!({"function": "minecraft:set_firework_explosion", "shape": "star", "colors": [0xFF0000], "trail": true}));
        assert!(fn_fw.apply(&mut item, &LootEvalCtx::default(), &mut rng));
        let fw_tag = tpl_nbt(&item, c.firework_explosion).unwrap();
        assert!(fw_tag.get("function").is_none() && fw_tag.get_str("shape") == Some("star") && fw_tag.get_bool_or("has_trail", false));

        // 2. set_instrument resolves #minecraft:goat_horns & set_book_cover deduplicates keys
        assert!(CompiledFunction::parse(&json!({"function": "minecraft:set_instrument", "options": "#minecraft:goat_horns"})).apply(&mut item, &LootEvalCtx::default(), &mut rng));
        let inst = tpl_nbt(&item, c.instrument).and_then(Tag::as_str).unwrap();
        assert!(!inst.starts_with('#') && inst.starts_with("minecraft:"));
        assert!(CompiledFunction::parse(&json!({"function": "minecraft:set_book_cover", "title": "A", "author": "X"})).apply(&mut item, &LootEvalCtx::default(), &mut rng));
        assert!(CompiledFunction::parse(&json!({"function": "minecraft:set_book_cover", "title": "B"})).apply(&mut item, &LootEvalCtx::default(), &mut rng));
        let Tag::Compound(bc_fields) = tpl_nbt(&item, c.written_book_content).unwrap() else { panic!("book cover") };
        assert_eq!(bc_fields.iter().filter(|(k, _)| k == "title").count(), 1);
        assert_eq!(bc_fields.iter().find(|(k, _)| k == "title").and_then(|(_, v)| v.get_str("raw")), Some("B"));

        // 3. set_contents & modify_contents support bundle_contents + table resolver
        let sub_tbl = CompiledTable::parse(&json!({"pools": [{"rolls": 1, "entries": [{"type": "minecraft:item", "name": "minecraft:stick"}]}]}));
        let lookup = |name: &str| (name == "test:sub").then_some(&sub_tbl);
        let roller = LookupRoller(&lookup);
        let mut b_item = ItemTemplate { item: bundle, count: 1, damage: 0, patch: None };
        let fn_sc = CompiledFunction::parse(&json!({"function": "minecraft:set_contents", "component": "minecraft:bundle_contents", "entries": [{"type": "minecraft:loot_table", "value": "test:sub"}]}));
        assert!(fn_sc.apply_with_roller(&mut b_item, &LootEvalCtx::default(), &mut rng, &roller));
        assert_eq!(b_item.patch.as_deref().and_then(|p| p.get_item_list(c.bundle_contents)).unwrap().items()[0].item, stick);
        let fn_mc = CompiledFunction::parse(&json!({"function": "minecraft:modify_contents", "component": "minecraft:bundle_contents", "modifier": {"function": "minecraft:set_count", "count": 5}}));
        assert!(fn_mc.apply_with_roller(&mut b_item, &LootEvalCtx::default(), &mut rng, &roller));
        assert_eq!(b_item.patch.as_deref().and_then(|p| p.get_item_list(c.bundle_contents)).unwrap().items()[0].count, 5);

        // 4. copy_custom_data respects source + replace/append/merge & exploration_map uses hooks
        let src_nbt = Tag::compound().with("k", Tag::Int(7)).with("e", Tag::String("hi".into())).with("sub", Tag::compound().with("a", Tag::Int(1)));
        let fn_ccd = CompiledFunction::parse(&json!({
            "function": "minecraft:copy_custom_data", "source": "this",
            "ops": [{"source": "k", "target": "k", "op": "replace"}, {"source": "e", "target": "list", "op": "append"}, {"source": "sub", "target": "nested", "op": "merge"}]
        }));
        let mut d_item = ItemTemplate { item: stick, count: 1, damage: 0, patch: None };
        assert!(fn_ccd.apply(&mut d_item, &LootEvalCtx { entity_nbt: Some(&src_nbt), ..Default::default() }, &mut rng));
        let cd = tpl_nbt(&d_item, c.custom_data).unwrap();
        assert_eq!(cd.get("k").and_then(Tag::as_int), Some(7));
        assert!(matches!(cd.get("list"), Some(Tag::List(l)) if l.len() == 1));
        assert_eq!(cd.get("nested").and_then(|t| t.get("a")).and_then(Tag::as_int), Some(1));

        let mut m_item = ItemTemplate { item: map_item, count: 1, damage: 0, patch: None };
        let loc_fn = |_o: [f64; 3], _d: &str, _r: i32, _s: bool| Some((320, -480));
        let alloc_fn = |_x: i32, _z: i32, _z2: u8| 777;
        let map_ctx = LootEvalCtx { origin: Some([0.0, 64.0, 0.0]), locate_structure: Some(&loc_fn), create_exploration_map: Some(&alloc_fn), ..Default::default() };
        assert!(CompiledFunction::parse(&json!({"function": "minecraft:exploration_map", "destination": "minecraft:buried_treasure", "decoration": "minecraft:red_x", "zoom": 1})).apply(&mut m_item, &map_ctx, &mut rng));
        assert_eq!((m_item.item, tpl_nbt(&m_item, c.map_id)), (fmap_item, Some(&Tag::Int(777))));

        // 5. loot_cond: reference, expanded location_check, damage_source_properties, entity_properties, NumProvider storage + enchantment_level
        let ref_target = CompiledCondition::parse(&json!({"condition": "minecraft:killed_by_player"}));
        let pred_lookup = |id: &str| (id == "test:was_player").then_some(&ref_target);
        let storage_fn = |id: &str| (id == "test:vars").then(|| Tag::compound().with("bonus", Tag::Int(9)));
        let effects = [crate::components::loot_cond::EntityEffectInfo { id: "minecraft:speed", amplifier: 1, duration: 200, ambient: false, visible: true }];
        let structs = ["minecraft:village_plains"];
        let cond_ctx = LootEvalCtx {
            killed_by_player: true, origin: Some([10.0, 60.0, 20.0]), entity_pos: Some([13.0, 60.0, 24.0]),
            entity_effects: &effects, fishing_in_open_water: Some(true), structures: &structs, light_level: Some(12),
            is_smokey: Some(false), can_see_sky: Some(true), damage_type: Some("arrow"), damage_is_direct: Some(false),
            direct_attacker_entity_type: Some("minecraft:arrow"), enchantment_level: Some(3),
            predicate_lookup: Some(&pred_lookup), storage_lookup: Some(&storage_fn), ..Default::default()
        };
        assert!(CompiledCondition::parse(&json!({"condition": "minecraft:reference", "name": "test:was_player"})).eval(&cond_ctx, &mut rng));
        assert!(CompiledCondition::parse(&json!({"condition": "minecraft:location_check", "offsetX": 5, "predicate": {"position": {"x": {"min": 14, "max": 16}}, "structures": "minecraft:village_plains", "light": {"light": {"min": 10}}, "smokey": false, "can_see_sky": true}})).eval(&cond_ctx, &mut rng));
        assert!(CompiledCondition::parse(&json!({"condition": "minecraft:damage_source_properties", "predicate": {"is_direct": false, "direct_entity": {"type": "minecraft:arrow"}}})).eval(&cond_ctx, &mut rng));
        assert!(CompiledCondition::parse(&json!({"condition": "minecraft:entity_properties", "predicate": {"effects": {"minecraft:speed": {"amplifier": {"min": 1}}}, "distance": {"horizontal": {"min": 4.9, "max": 5.1}}, "minecraft:type_specific/fishing_hook": {"in_open_water": true}}})).eval(&cond_ctx, &mut rng));
        assert_eq!(NumProvider::parse(&json!({"type": "minecraft:storage", "storage": "test:vars", "path": "bonus"})).sample_i32(&cond_ctx, &mut rng), 9);
        assert_eq!(NumProvider::parse(&json!({"type": "minecraft:enchantment_level", "amount": {"type": "minecraft:levels_squared", "added": 1.0}})).sample_i32(&cond_ctx, &mut rng), 10);
    }
}
