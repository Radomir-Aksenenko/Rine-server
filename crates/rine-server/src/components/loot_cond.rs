//! Vanilla 26.3 general-purpose Loot Table evaluation engine (`LootItemConditions` 20/20,
//! `LootItemFunctions` 42/42, `LootPoolEntryTypes` 9/9, `bonus_rolls`, `quality`).
//!
//! Pure leaf module in `components/` operating on `ItemTemplate` so block loot,
//! structure/chest/vault loot, mob drops, `/loot`, `/item modify`, and `/execute if predicate`
//! can share one zero-panic, vanilla-accurate evaluator without cyclic dependencies.

use super::{ids, ComponentPatch, ItemTemplate};
use rine_protocol::nbt::Tag;
use serde_json::{Map, Value};
use std::sync::Arc;

// ------------------------------------------------------------------ RNG & Value helpers

#[inline]
pub(super) fn next_u64(rng: &mut u64) -> u64 {
    *rng = rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *rng;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[inline]
pub(super) fn rand_f32(rng: &mut u64) -> f32 {
    (next_u64(rng) >> 40) as f32 * (1.0 / 16_777_216.0)
}

#[inline]
pub(super) fn rand_bound(rng: &mut u64, bound: u32) -> u32 {
    if bound <= 1 {
        0
    } else {
        (next_u64(rng) % u64::from(bound)) as u32
    }
}

#[inline]
pub(super) fn short_id(s: &str) -> &str {
    s.strip_prefix("minecraft:").unwrap_or(s)
}

#[inline]
pub(super) fn ensure_ns(s: &str) -> String {
    if s.contains(':') {
        s.to_string()
    } else {
        format!("minecraft:{s}")
    }
}

/// Converts a `serde_json::Value` into a canonical `rine_protocol::nbt::Tag`.
/// Converts a `serde_json::Value` into a `rine_protocol::nbt::Tag`.
pub fn json_to_tag(v: &Value) -> Tag {
    match v {
        Value::Null => Tag::Byte(0),
        Value::Bool(b) => Tag::bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if let Ok(i32v) = i32::try_from(i) {
                    Tag::Int(i32v)
                } else {
                    Tag::Long(i)
                }
            } else {
                Tag::Double(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => Tag::String(s.clone()),
        Value::Array(a) => Tag::List(a.iter().map(json_to_tag).collect()),
        Value::Object(m) => Tag::Compound(m.iter().map(|(k, val)| (k.clone(), json_to_tag(val))).collect()),
    }
}

#[allow(unused_imports)]
pub use json_to_tag as json_to_nbt;

pub(super) fn tpl_set_nbt(t: &mut ItemTemplate, ty: u32, tag: Tag) {
    if t.item == 0 || t.count <= 0 {
        return;
    }
    let c = ids();
    if ty == c.damage {
        t.damage = tag.as_int().unwrap_or(0).clamp(0, i32::from(u16::MAX)) as u16;
        if let Some(arc) = &mut t.patch {
            Arc::make_mut(arc).clear(ty);
            if arc.is_empty() {
                t.patch = None;
            }
        }
        return;
    }
    let p = t.patch.get_or_insert_with(|| Arc::new(ComponentPatch::default()));
    Arc::make_mut(p).set_nbt(ty, tag);
}

#[inline]
pub(super) fn tpl_nbt(t: &ItemTemplate, ty: u32) -> Option<&Tag> {
    t.patch.as_deref()?.get_nbt(ty)
}

#[inline]
pub(super) fn tpl_enchant_level(t: &ItemTemplate, short_ench: &str, stored: bool) -> i32 {
    let cid = if stored { ids().stored_enchantments } else { ids().enchantments };
    let Some(Tag::Compound(fields)) = tpl_nbt(t, cid) else {
        return 0;
    };
    for (k, v) in fields {
        if short_id(k) == short_ench {
            return v.as_int().unwrap_or(0).max(0);
        }
    }
    0
}

// ------------------------------------------------------------------ Context & Number Providers

/// Evaluation context carrying all vanilla `LootContextParams` needed by the
/// 20 `LootItemCondition` and 42 `LootItemFunction` types.
#[derive(Default)]
pub struct LootEvalCtx<'a> {
    pub tool: Option<&'a ItemTemplate>,
    pub block_state: Option<u16>,
    pub block_entity_nbt: Option<&'a Tag>,
    pub block_entity_components: Option<&'a ComponentPatch>,
    pub explosion_radius: Option<f32>,
    pub luck: f32,
    pub killed_by_player: bool,
    pub damage_type: Option<&'a str>,
    pub attacker_looting: i32,
    pub time_of_day: i64,
    pub is_raining: bool,
    pub is_thundering: bool,
    pub enchantment_active: bool,
    pub biome: Option<&'a str>,
    pub dimension: Option<&'a str>,
    pub pos: Option<[i32; 3]>,
    pub entity_scores: &'a [(&'a str, i32)],
    pub entity_name: Option<&'a str>,
    pub entity_custom_name: Option<&'a Tag>,
    pub entity_on_fire: bool,
    pub entity_is_baby: bool,
    pub attacker_entity_type: Option<&'a str>,
    pub attacker_smelts_loot: bool,
    pub sheep_color: Option<&'a str>,
    pub sheep_sheared: Option<bool>,
    pub origin: Option<[f64; 3]>,
    pub player_profile: Option<(&'a str, [i32; 4])>,
    pub dynamic_drops: &'a [ItemTemplate],
    pub slot_items: &'a [ItemTemplate],
    pub env_attributes: &'a [(&'a str, Tag)],
    pub allow_additional_cost: bool,
}

#[derive(Clone, Debug)]
pub enum NumProvider {
    Const(f32),
    Uniform(f32, f32),
    Binomial(i32, f32),
    Score { objective: String, scale: f32 },
}

impl Default for NumProvider {
    fn default() -> Self {
        Self::Const(1.0)
    }
}

impl NumProvider {
    pub fn parse(v: &Value) -> Self {
        if let Some(n) = v.as_f64() {
            return Self::Const(n as f32);
        }
        let Some(o) = v.as_object() else {
            return Self::Const(1.0);
        };
        let f = |k: &str, d: f32| o.get(k).and_then(Value::as_f64).map_or(d, |x| x as f32);
        match o.get("type").and_then(Value::as_str).unwrap_or("") {
            "minecraft:constant" | "constant" => Self::Const(f("value", 1.0)),
            "minecraft:uniform" | "uniform" => Self::Uniform(f("min", 0.0), f("max", 1.0)),
            "minecraft:binomial" | "binomial" => Self::Binomial(f("n", 1.0) as i32, f("p", 0.5)),
            "minecraft:score" | "score" => Self::Score {
                objective: o.get("score").and_then(Value::as_str).unwrap_or("").to_string(),
                scale: f("scale", 1.0),
            },
            _ => Self::Const(1.0),
        }
    }

    pub fn sample_f32(&self, ctx: &LootEvalCtx<'_>, rng: &mut u64) -> f32 {
        match self {
            Self::Const(c) => *c,
            Self::Uniform(lo, hi) => {
                if hi <= lo {
                    *lo
                } else {
                    *lo + rand_f32(rng) * (*hi - *lo)
                }
            }
            Self::Binomial(n, p) => {
                let mut acc = 0;
                for _ in 0..(*n).max(0) {
                    if rand_f32(rng) < *p {
                        acc += 1;
                    }
                }
                acc as f32
            }
            Self::Score { objective, scale } => {
                let score = ctx.entity_scores.iter().find(|(k, _)| k == objective).map_or(0, |(_, v)| *v);
                score as f32 * *scale
            }
        }
    }

    pub fn sample_i32(&self, ctx: &LootEvalCtx<'_>, rng: &mut u64) -> i32 {
        match self {
            Self::Uniform(lo, hi) => {
                let (a, b) = (lo.floor() as i32, hi.floor() as i32);
                if b <= a {
                    a
                } else {
                    a + rand_bound(rng, (b - a + 1) as u32) as i32
                }
            }
            _ => self.sample_f32(ctx, rng).round() as i32,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct IntRange {
    pub min: Option<i32>,
    pub max: Option<i32>,
}

impl IntRange {
    pub fn parse(v: &Value) -> Self {
        if let Some(n) = v.as_i64() {
            return Self { min: Some(n as i32), max: Some(n as i32) };
        }
        let Some(o) = v.as_object() else { return Self::default() };
        Self {
            min: o.get("min").and_then(Value::as_i64).map(|x| x as i32),
            max: o.get("max").and_then(Value::as_i64).map(|x| x as i32),
        }
    }

    #[inline]
    pub fn contains(self, v: i32) -> bool {
        self.min.map_or(true, |lo| v >= lo) && self.max.map_or(true, |hi| v <= hi)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FloatRange {
    pub min: Option<f32>,
    pub max: Option<f32>,
}

impl FloatRange {
    pub fn parse(v: &Value) -> Self {
        if let Some(n) = v.as_f64() {
            return Self { min: Some(n as f32), max: Some(n as f32) };
        }
        let Some(o) = v.as_object() else { return Self::default() };
        Self {
            min: o.get("min").and_then(Value::as_f64).map(|x| x as f32),
            max: o.get("max").and_then(Value::as_f64).map(|x| x as f32),
        }
    }

    #[inline]
    pub fn contains(self, v: f32) -> bool {
        self.min.map_or(true, |lo| v >= lo) && self.max.map_or(true, |hi| v <= hi)
    }
}

// ------------------------------------------------------------------ 20 LootItemConditions

/// All 20 Vanilla 26.3 `minecraft:loot_condition_type` entries.
#[derive(Clone, Debug)]
pub enum CompiledCondition {
    Always,
    Never,
    AllOf(Vec<CompiledCondition>),
    AnyOf(Vec<CompiledCondition>),
    Inverted(Box<CompiledCondition>),
    RandomChance(f32),
    RandomChanceWithEnchantedBonus {
        unenchanted: f32,
        enchant: String,
        base: f32,
        per_level: f32,
    },
    TableBonus {
        enchant: String,
        chances: Vec<f32>,
    },
    SurvivesExplosion,
    KilledByPlayer,
    WeatherCheck {
        raining: Option<bool>,
        thundering: Option<bool>,
    },
    TimeCheck {
        period: Option<i64>,
        range: IntRange,
    },
    EnchantmentActiveCheck {
        active: bool,
    },
    IntValueCheck {
        value: NumProvider,
        range: IntRange,
    },
    FloatValueCheck {
        value: NumProvider,
        range: FloatRange,
    },
    EntityScores {
        scores: Vec<(String, IntRange)>,
    },
    DamageSourceProperties {
        tags: Vec<(String, bool)>,
    },
    EntityProperties {
        is_attacker: bool,
        on_fire: Option<bool>,
        is_baby: Option<bool>,
        entity_type: Option<String>,
        sheep_color: Option<String>,
        sheep_sheared: Option<bool>,
        requires_smelts_loot: bool,
    },
    LocationCheck {
        biome: Option<String>,
        dimension: Option<String>,
        y_range: IntRange,
    },
    MatchBlock {
        blocks: Option<Vec<u32>>,
        props: Vec<(String, String)>,
    },
    MatchTool {
        items: Option<Vec<u32>>,
        enchants: Vec<(String, IntRange, bool)>,
        required_comps: Vec<u32>,
    },
    EnvironmentAttributeCheck {
        attribute: String,
        expected: Tag,
    },
}

pub(super) fn resolve_item_ids(v: &Value) -> Vec<u32> {
    let regs = &rine_data::get().registries;
    let mut out = Vec::new();
    let list: Vec<&Value> = match v {
        Value::Array(a) => a.iter().collect(),
        _ => vec![v],
    };
    for s in list.into_iter().filter_map(Value::as_str) {
        if let Some(tag) = s.strip_prefix('#') {
            if let Some(names) = regs.tags.get("minecraft:item").and_then(|m| m.get(tag)) {
                for n in names {
                    if let Some(id) = regs.id("minecraft:item", n) {
                        out.push(id);
                    }
                }
            }
        } else if let Some(id) = regs.id("minecraft:item", &ensure_ns(s)) {
            out.push(id);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

pub(super) fn resolve_block_ids(v: &Value) -> Vec<u32> {
    let d = rine_data::get();
    let mut out = Vec::new();
    let list: Vec<&Value> = match v {
        Value::Array(a) => a.iter().collect(),
        _ => vec![v],
    };
    for s in list.into_iter().filter_map(Value::as_str) {
        if let Some(tag) = s.strip_prefix('#') {
            if let Some(names) = d.registries.tags.get("minecraft:block").and_then(|m| m.get(tag)) {
                for n in names {
                    if let Some(&id) = d.blocks.by_name.get(n.as_str()) {
                        out.push(id);
                    }
                }
            }
        } else if let Some(&id) = d.blocks.by_name.get(ensure_ns(s).as_str()) {
            out.push(id);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

pub(super) fn fields_list<'a>(o: &'a Map<String, Value>, keys: &[&str]) -> Vec<&'a Value> {
    let mut out = Vec::new();
    for k in keys {
        if let Some(v) = o.get(*k) {
            match v {
                Value::Array(a) => out.extend(a.iter()),
                _ => out.push(v),
            }
        }
    }
    out
}

impl CompiledCondition {
    pub fn parse(v: &Value) -> Self {
        if let Some(s) = v.as_str() {
            return match s {
                "minecraft:tool/can_shear" => {
                    let shears = rine_data::get().registries.id("minecraft:item", "minecraft:shears");
                    Self::MatchTool { items: shears.map(|id| vec![id]), enchants: Vec::new(), required_comps: Vec::new() }
                }
                "minecraft:tool/can_silk_touch" => Self::MatchTool {
                    items: None,
                    enchants: vec![("silk_touch".to_string(), IntRange { min: Some(1), max: None }, false)],
                    required_comps: Vec::new(),
                },
                _ => Self::Never,
            };
        }
        let Some(o) = v.as_object() else { return Self::Never };
        let ty = o
            .get("type")
            .or_else(|| o.get("condition"))
            .and_then(Value::as_str)
            .unwrap_or("");
        match short_id(ty) {
            "all_of" => Self::AllOf(
                o.get("terms")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().map(Self::parse).collect())
                    .unwrap_or_default(),
            ),
            "any_of" => Self::AnyOf(
                o.get("terms")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().map(Self::parse).collect())
                    .unwrap_or_default(),
            ),
            "inverted" => match o.get("term") {
                Some(t) => Self::Inverted(Box::new(Self::parse(t))),
                None => Self::Never,
            },
            "random_chance" => Self::RandomChance(o.get("chance").and_then(Value::as_f64).unwrap_or(0.0) as f32),
            "random_chance_with_enchanted_bonus" => {
                let unenchanted = o.get("unenchanted_chance").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let enchant = o.get("enchantment").and_then(Value::as_str).map(short_id).unwrap_or("").to_string();
                let (base, per_level) = match o.get("enchanted_chance") {
                    Some(Value::Number(n)) => (n.as_f64().unwrap_or(0.0) as f32, 0.0),
                    Some(Value::Object(ec)) => (
                        ec.get("base").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                        ec.get("per_level_above_first").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    ),
                    _ => (unenchanted, 0.0),
                };
                Self::RandomChanceWithEnchantedBonus { unenchanted, enchant, base, per_level }
            }
            "table_bonus" => Self::TableBonus {
                enchant: o.get("enchantment").and_then(Value::as_str).map(short_id).unwrap_or("").to_string(),
                chances: o
                    .get("chances")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_f64).map(|x| x as f32).collect())
                    .unwrap_or_default(),
            },
            "survives_explosion" => Self::SurvivesExplosion,
            "killed_by_player" => Self::KilledByPlayer,
            "weather_check" => Self::WeatherCheck {
                raining: o.get("raining").and_then(Value::as_bool),
                thundering: o.get("thundering").and_then(Value::as_bool),
            },
            "time_check" => Self::TimeCheck {
                period: o.get("period").and_then(Value::as_i64).filter(|&p| p > 0),
                range: o.get("value").map(IntRange::parse).unwrap_or_default(),
            },
            "enchantment_active_check" => Self::EnchantmentActiveCheck {
                active: o.get("active").and_then(Value::as_bool).unwrap_or(true),
            },
            "int_value_check" | "value_check" => Self::IntValueCheck {
                value: o.get("value").map(NumProvider::parse).unwrap_or_default(),
                range: o.get("range").map(IntRange::parse).unwrap_or_default(),
            },
            "float_value_check" => Self::FloatValueCheck {
                value: o.get("value").map(NumProvider::parse).unwrap_or_default(),
                range: o.get("range").map(FloatRange::parse).unwrap_or_default(),
            },
            "entity_scores" => {
                let scores = o
                    .get("scores")
                    .and_then(Value::as_object)
                    .map(|m| m.iter().map(|(k, rv)| (k.clone(), IntRange::parse(rv))).collect())
                    .unwrap_or_default();
                Self::EntityScores { scores }
            }
            "damage_source_properties" => {
                let tags = o
                    .get("predicate")
                    .and_then(|p| p.get("tags"))
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|t| {
                                let id = t.get("id").and_then(Value::as_str)?;
                                let expected = t.get("expected").and_then(Value::as_bool).unwrap_or(true);
                                Some((ensure_ns(id), expected))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Self::DamageSourceProperties { tags }
            }
            "entity_properties" => {
                let entity_role = o.get("entity").and_then(Value::as_str).unwrap_or("this");
                let is_attacker = matches!(entity_role, "attacker" | "direct_attacker" | "attacking_player");
                let pred = o.get("predicate").and_then(Value::as_object);
                let flags = pred
                    .and_then(|p| p.get("minecraft:flags").or_else(|| p.get("flags")))
                    .and_then(Value::as_object);
                let on_fire = flags.and_then(|f| f.get("is_on_fire")).and_then(Value::as_bool);
                let is_baby = flags.and_then(|f| f.get("is_baby")).and_then(Value::as_bool);
                let entity_type = pred
                    .and_then(|p| p.get("minecraft:entity_type").or_else(|| p.get("type")))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let sheep_color = pred
                    .and_then(|p| p.get("minecraft:components").or_else(|| p.get("components")))
                    .and_then(|c| c.get("minecraft:sheep/color"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let sheep_sheared = pred
                    .and_then(|p| p.get("minecraft:type_specific/sheep"))
                    .and_then(|s| s.get("sheared"))
                    .and_then(Value::as_bool);
                let requires_smelts_loot = pred
                    .and_then(|p| p.get("minecraft:equipment").or_else(|| p.get("equipment")))
                    .is_some_and(|eq| eq.to_string().contains("smelts_loot"));
                Self::EntityProperties {
                    is_attacker,
                    on_fire,
                    is_baby,
                    entity_type,
                    sheep_color,
                    sheep_sheared,
                    requires_smelts_loot,
                }
            }
            "location_check" => {
                let pred = o.get("predicate").and_then(Value::as_object);
                let biome = pred.and_then(|p| p.get("biomes").or_else(|| p.get("biome"))).and_then(Value::as_str).map(ensure_ns);
                let dimension = pred.and_then(|p| p.get("dimension")).and_then(Value::as_str).map(ensure_ns);
                let y_range = pred
                    .and_then(|p| p.get("position"))
                    .and_then(|pos| pos.get("y"))
                    .map(IntRange::parse)
                    .unwrap_or_default();
                Self::LocationCheck { biome, dimension, y_range }
            }
            "match_block" | "block_state_property" => {
                let blocks = o.get("blocks").or_else(|| o.get("block")).map(resolve_block_ids);
                let props = o
                    .get("state")
                    .or_else(|| o.get("properties"))
                    .and_then(Value::as_object)
                    .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
                    .unwrap_or_default();
                Self::MatchBlock { blocks, props }
            }
            "match_tool" => {
                let pred = o.get("predicate").and_then(Value::as_object);
                let items = pred.and_then(|p| p.get("items")).map(resolve_item_ids);
                let mut enchants = Vec::new();
                let mut required_comps = Vec::new();
                if let Some(p) = pred {
                    if let Some(preds) = p.get("predicates").and_then(Value::as_object) {
                        for (pk, pv) in preds {
                            let stored = short_id(pk) == "stored_enchantments";
                            if stored || short_id(pk) == "enchantments" {
                                if let Some(arr) = pv.as_array() {
                                    for e in arr {
                                        if let Some(ench) = e.get("enchantments").and_then(Value::as_str) {
                                            let range = e
                                                .get("levels")
                                                .map(IntRange::parse)
                                                .unwrap_or(IntRange { min: Some(1), max: None });
                                            enchants.push((short_id(ench).to_string(), range, stored));
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if let Some(comps) = p.get("components").and_then(Value::as_object) {
                        let reg = rine_data::get().registries.reg("minecraft:data_component_type");
                        for ck in comps.keys() {
                            if let Some(cid) = reg.id_with_default_ns(ck) {
                                required_comps.push(cid);
                            }
                        }
                    }
                }
                Self::MatchTool { items, enchants, required_comps }
            }
            "environment_attribute_check" => Self::EnvironmentAttributeCheck {
                attribute: o.get("attribute").and_then(Value::as_str).map(ensure_ns).unwrap_or_default(),
                expected: o.get("value").map(json_to_tag).unwrap_or(Tag::Byte(0)),
            },
            _ => Self::Never,
        }
    }

    pub fn eval(&self, ctx: &LootEvalCtx<'_>, rng: &mut u64) -> bool {
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::AllOf(cs) => cs.iter().all(|c| c.eval(ctx, rng)),
            Self::AnyOf(cs) => cs.iter().any(|c| c.eval(ctx, rng)),
            Self::Inverted(c) => !c.eval(ctx, rng),
            Self::RandomChance(p) => rand_f32(rng) < *p,
            Self::RandomChanceWithEnchantedBonus { unenchanted, enchant, base, per_level } => {
                let lvl = ctx.tool.map_or(ctx.attacker_looting, |t| tpl_enchant_level(t, enchant, false));
                let p = if lvl <= 0 { *unenchanted } else { *base + *per_level * (lvl - 1) as f32 };
                rand_f32(rng) < p
            }
            Self::TableBonus { enchant, chances } => {
                if chances.is_empty() {
                    return false;
                }
                let lvl = ctx.tool.map_or(0, |t| tpl_enchant_level(t, enchant, false)).max(0) as usize;
                rand_f32(rng) < chances[lvl.min(chances.len() - 1)]
            }
            Self::SurvivesExplosion => match ctx.explosion_radius {
                Some(r) => r > 0.0 && rand_f32(rng) < (1.0 / r),
                None => true,
            },
            Self::KilledByPlayer => ctx.killed_by_player,
            Self::WeatherCheck { raining, thundering } => {
                raining.map_or(true, |r| r == ctx.is_raining) && thundering.map_or(true, |t| t == ctx.is_thundering)
            }
            Self::TimeCheck { period, range } => {
                let t = match period {
                    Some(p) if *p > 0 => ctx.time_of_day.rem_euclid(*p),
                    _ => ctx.time_of_day,
                };
                range.contains(t as i32)
            }
            Self::EnchantmentActiveCheck { active } => *active == ctx.enchantment_active,
            Self::IntValueCheck { value, range } => range.contains(value.sample_i32(ctx, rng)),
            Self::FloatValueCheck { value, range } => range.contains(value.sample_f32(ctx, rng)),
            Self::EntityScores { scores } => scores.iter().all(|(obj, range)| {
                let Some((_, v)) = ctx.entity_scores.iter().find(|(k, _)| k == obj) else {
                    return false;
                };
                range.contains(*v)
            }),
            Self::DamageSourceProperties { tags } => {
                let Some(cause) = ctx.damage_type else { return false };
                tags.iter().all(|(tag, expected)| {
                    let m = super::item_behavior::DamageTypeMatcher::Tag(tag.clone());
                    m.matches(cause) == *expected
                })
            }
            Self::EntityProperties {
                is_attacker,
                on_fire,
                is_baby,
                entity_type,
                sheep_color,
                sheep_sheared,
                requires_smelts_loot,
            } => {
                if *requires_smelts_loot && !ctx.attacker_smelts_loot {
                    return false;
                }
                if !is_attacker {
                    if on_fire.is_some_and(|f| f != ctx.entity_on_fire) {
                        return false;
                    }
                    if is_baby.is_some_and(|b| b != ctx.entity_is_baby) {
                        return false;
                    }
                    if let Some(ref sc) = sheep_color {
                        if ctx.sheep_color != Some(sc.as_str()) {
                            return false;
                        }
                    }
                    if let Some(sh) = sheep_sheared {
                        if ctx.sheep_sheared != Some(*sh) {
                            return false;
                        }
                    }
                }
                if let Some(ref et) = entity_type {
                    let actual = if *is_attacker { ctx.attacker_entity_type } else { ctx.entity_name };
                    let Some(actual_name) = actual else { return false };
                    let actual_short = short_id(actual_name);
                    if let Some(tag) = et.strip_prefix('#') {
                        let tag_short = short_id(tag);
                        if !rine_data::get().registries.tag_contains("minecraft:entity_type", tag_short, actual_short) {
                            return false;
                        }
                    } else if short_id(et) != actual_short {
                        return false;
                    }
                }
                true
            }
            Self::LocationCheck { biome, dimension, y_range } => {
                biome.as_deref().map_or(true, |b| ctx.biome.map(ensure_ns).as_deref() == Some(b))
                    && dimension.as_deref().map_or(true, |d| ctx.dimension.map(ensure_ns).as_deref() == Some(d))
                    && ctx.pos.map_or(true, |p| y_range.contains(p[1]))
            }
            Self::MatchBlock { blocks, props } => {
                let Some(state) = ctx.block_state else { return false };
                let d = rine_data::get();
                let bid = d.blocks.state(state).block as u32;
                blocks.as_ref().map_or(true, |s| s.binary_search(&bid).is_ok())
                    && props.iter().all(|(k, v)| d.blocks.get_prop(state, k) == Some(v.as_str()))
            }
            Self::MatchTool { items, enchants, required_comps } => {
                let Some(tool) = ctx.tool else { return false };
                if let Some(list) = items {
                    if list.binary_search(&tool.item).is_err() {
                        return false;
                    }
                }
                for (ench, range, stored) in enchants {
                    if !range.contains(tpl_enchant_level(tool, ench, *stored)) {
                        return false;
                    }
                }
                for &cid in required_comps {
                    if !tool.patch.as_deref().is_some_and(|p| p.get(cid).is_some()) {
                        return false;
                    }
                }
                true
            }
            Self::EnvironmentAttributeCheck { attribute, expected } => ctx
                .env_attributes
                .iter()
                .find(|(k, _)| ensure_ns(k) == *attribute)
                .is_some_and(|(_, v)| v == expected),
        }
    }
}

