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

pub(super) fn upsert_compound_field(fields: &mut Vec<(String, Tag)>, key: String, val: Tag) {
    if let Some((_, existing)) = fields.iter_mut().find(|(k, _)| *k == key) {
        *existing = val;
    } else {
        fields.push((key, val));
    }
}

pub(super) fn nbt_subset_matches(expected: &Tag, actual: &Tag) -> bool {
    match (expected, actual) {
        (Tag::Compound(ef), Tag::Compound(_)) => ef
            .iter()
            .all(|(k, ev)| actual.get(k).is_some_and(|av| nbt_subset_matches(ev, av))),
        (Tag::List(el), Tag::List(al)) => el
            .iter()
            .all(|ev| al.iter().any(|av| nbt_subset_matches(ev, av))),
        (Tag::Byte(a), Tag::Byte(b)) => a == b,
        (Tag::Short(a), Tag::Short(b)) => a == b,
        (Tag::Int(a), Tag::Int(b)) => a == b,
        (Tag::Long(a), Tag::Long(b)) => a == b,
        (Tag::Float(a), Tag::Float(b)) => a.to_bits() == b.to_bits(),
        (Tag::Double(a), Tag::Double(b)) => a.to_bits() == b.to_bits(),
        (Tag::String(a), Tag::String(b)) => a == b,
        (Tag::ByteArray(a), Tag::ByteArray(b)) => a == b,
        (Tag::IntArray(a), Tag::IntArray(b)) => a == b,
        (Tag::LongArray(a), Tag::LongArray(b)) => a == b,
        _ => false,
    }
}

pub(super) fn tag_as_f32(t: &Tag) -> Option<f32> {
    match t {
        Tag::Byte(v) => Some(*v as f32),
        Tag::Short(v) => Some(*v as f32),
        Tag::Int(v) => Some(*v as f32),
        Tag::Long(v) => Some(*v as f32),
        Tag::Float(v) => Some(*v),
        Tag::Double(v) => Some(*v as f32),
        _ => None,
    }
}

pub(super) fn get_nbt_path<'a>(root: &'a Tag, path: &str) -> Option<&'a Tag> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return Some(root);
    }
    let mut cur = root;
    for part in trimmed.split('.') {
        if let Some((key, rest)) = part.split_once('[') {
            if !key.is_empty() {
                cur = cur.get(key)?;
            }
            let idx_str = rest.strip_suffix(']')?;
            let idx: usize = idx_str.parse().ok()?;
            match cur {
                Tag::List(l) => cur = l.get(idx)?,
                _ => return None,
            }
        } else {
            cur = cur.get(part)?;
        }
    }
    Some(cur)
}

// ------------------------------------------------------------------ Context & Number Providers

/// Active mob effect entry for `EntityPredicate.effects`.
#[derive(Clone, Copy, Debug)]
pub struct EntityEffectInfo<'a> {
    pub id: &'a str,
    pub amplifier: i32,
    pub duration: i32,
    pub ambient: bool,
    pub visible: bool,
}

/// Evaluation context carrying all vanilla `LootContextParams` needed by the
/// 20+ `LootItemCondition` and 42 `LootItemFunction` types.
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
    pub damage_is_direct: Option<bool>,
    pub attacker_looting: i32,
    pub time_of_day: i64,
    pub is_raining: bool,
    pub is_thundering: bool,
    pub enchantment_active: bool,
    pub enchantment_level: Option<i32>,
    pub biome: Option<&'a str>,
    pub dimension: Option<&'a str>,
    pub pos: Option<[i32; 3]>,
    pub entity_scores: &'a [(&'a str, i32)],
    pub entity_name: Option<&'a str>,
    pub entity_custom_name: Option<&'a Tag>,
    pub entity_on_fire: bool,
    pub entity_is_baby: bool,
    pub entity_pos: Option<[f64; 3]>,
    pub entity_nbt: Option<&'a Tag>,
    pub entity_components: Option<&'a ComponentPatch>,
    pub entity_effects: &'a [EntityEffectInfo<'a>],
    pub fishing_in_open_water: Option<bool>,
    pub attacker_entity_type: Option<&'a str>,
    pub attacker_nbt: Option<&'a Tag>,
    pub attacker_pos: Option<[f64; 3]>,
    pub attacker_smelts_loot: bool,
    pub direct_attacker_entity_type: Option<&'a str>,
    pub direct_attacker_nbt: Option<&'a Tag>,
    pub direct_attacker_pos: Option<[f64; 3]>,
    pub sheep_color: Option<&'a str>,
    pub sheep_sheared: Option<bool>,
    pub origin: Option<[f64; 3]>,
    pub player_profile: Option<(&'a str, [i32; 4])>,
    pub dynamic_drops: &'a [ItemTemplate],
    pub slot_items: &'a [ItemTemplate],
    pub env_attributes: &'a [(&'a str, Tag)],
    pub structures: &'a [&'a str],
    pub fluid_state: Option<u16>,
    pub light_level: Option<i32>,
    pub is_smokey: Option<bool>,
    pub can_see_sky: Option<bool>,
    pub allow_additional_cost: bool,
    pub storage_lookup: Option<&'a dyn Fn(&str) -> Option<Tag>>,
    pub predicate_lookup: Option<&'a dyn Fn(&str) -> Option<&'a CompiledCondition>>,
    pub locate_structure: Option<&'a dyn Fn([f64; 3], &str, i32, bool) -> Option<(i32, i32)>>,
    pub create_exploration_map: Option<&'a dyn Fn(i32, i32, u8) -> i32>,
}

/// Vanilla 26.3 `LevelBasedValue` curves (`Constant`, `Linear`, `Clamped`, `Fraction`,
/// `LevelsSquared`, `Exponent`, `Lookup`).
#[derive(Clone, Debug)]
pub enum LevelBasedValue {
    Constant(f32),
    Linear { base: f32, per_level_above_first: f32 },
    Clamped { value: Box<LevelBasedValue>, min: f32, max: f32 },
    Fraction { numerator: Box<LevelBasedValue>, denominator: Box<LevelBasedValue> },
    LevelsSquared { added: f32 },
    Exponent { base: Box<LevelBasedValue>, power: Box<LevelBasedValue> },
    Lookup { values: Vec<f32>, fallback: Box<LevelBasedValue> },
}

impl LevelBasedValue {
    pub fn parse(v: &Value) -> Self {
        if let Some(n) = v.as_f64() {
            return Self::Constant(n as f32);
        }
        let Some(o) = v.as_object() else {
            return Self::Constant(0.0);
        };
        let f = |k: &str, d: f32| o.get(k).and_then(Value::as_f64).map_or(d, |x| x as f32);
        let ty = o.get("type").and_then(Value::as_str).map(short_id).unwrap_or("");
        match ty {
            "constant" => Self::Constant(f("value", 0.0)),
            "linear" => Self::Linear {
                base: f("base", 0.0),
                per_level_above_first: f("per_level_above_first", 0.0),
            },
            "clamped" => Self::Clamped {
                value: Box::new(o.get("value").map(Self::parse).unwrap_or(Self::Constant(0.0))),
                min: f("min", f32::NEG_INFINITY),
                max: f("max", f32::INFINITY),
            },
            "fraction" => Self::Fraction {
                numerator: Box::new(o.get("numerator").map(Self::parse).unwrap_or(Self::Constant(0.0))),
                denominator: Box::new(o.get("denominator").map(Self::parse).unwrap_or(Self::Constant(1.0))),
            },
            "levels_squared" => Self::LevelsSquared { added: f("added", 0.0) },
            "exponent" => Self::Exponent {
                base: Box::new(o.get("base").map(Self::parse).unwrap_or(Self::Constant(1.0))),
                power: Box::new(o.get("power").map(Self::parse).unwrap_or(Self::Constant(1.0))),
            },
            "lookup" => Self::Lookup {
                values: o
                    .get("values")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_f64).map(|x| x as f32).collect())
                    .unwrap_or_default(),
                fallback: Box::new(o.get("fallback").map(Self::parse).unwrap_or(Self::Constant(0.0))),
            },
            _ => {
                if o.contains_key("base") || o.contains_key("per_level_above_first") {
                    Self::Linear {
                        base: f("base", 0.0),
                        per_level_above_first: f("per_level_above_first", 0.0),
                    }
                } else {
                    Self::Constant(f("value", 0.0))
                }
            }
        }
    }

    pub fn calculate(&self, level: i32) -> f32 {
        match self {
            Self::Constant(c) => *c,
            Self::Linear { base, per_level_above_first } => *base + *per_level_above_first * (level - 1) as f32,
            Self::Clamped { value, min, max } => value.calculate(level).clamp(*min, *max),
            Self::Fraction { numerator, denominator } => {
                let d = denominator.calculate(level);
                if d == 0.0 { 0.0 } else { numerator.calculate(level) / d }
            }
            Self::LevelsSquared { added } => (level * level) as f32 + *added,
            Self::Exponent { base, power } => base.calculate(level).powf(power.calculate(level)),
            Self::Lookup { values, fallback } => {
                if level >= 1 && (level as usize) <= values.len() {
                    values[(level - 1) as usize]
                } else {
                    fallback.calculate(level)
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum NumProvider {
    Const(f32),
    Uniform(f32, f32),
    Binomial(i32, f32),
    Score { objective: String, scale: f32 },
    EnchantmentLevel(LevelBasedValue),
    Storage { storage: String, path: String, fallback: Box<NumProvider> },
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
        match o.get("type").and_then(Value::as_str).map(short_id).unwrap_or("") {
            "constant" => Self::Const(f("value", 1.0)),
            "uniform" => Self::Uniform(
                o.get("min").or_else(|| o.get("min_inclusive")).and_then(Value::as_f64).map_or(0.0, |x| x as f32),
                o.get("max").or_else(|| o.get("max_inclusive")).and_then(Value::as_f64).map_or(1.0, |x| x as f32),
            ),
            "binomial" => Self::Binomial(f("n", 1.0) as i32, f("p", 0.5)),
            "score" => Self::Score {
                objective: o.get("score").and_then(Value::as_str).unwrap_or("").to_string(),
                scale: f("scale", 1.0),
            },
            "enchantment_level" => Self::EnchantmentLevel(
                o.get("amount").map(LevelBasedValue::parse).unwrap_or(LevelBasedValue::Constant(0.0)),
            ),
            "storage" => Self::Storage {
                storage: o.get("storage").and_then(Value::as_str).map(ensure_ns).unwrap_or_default(),
                path: o.get("path").and_then(Value::as_str).unwrap_or("").to_string(),
                fallback: Box::new(o.get("fallback").map(Self::parse).unwrap_or(Self::Const(0.0))),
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
            Self::EnchantmentLevel(lbv) => lbv.calculate(ctx.enchantment_level.unwrap_or(0)),
            Self::Storage { storage, path, fallback } => {
                if let Some(lookup) = ctx.storage_lookup {
                    if let Some(root) = lookup(storage) {
                        if let Some(val) = get_nbt_path(&root, path).and_then(tag_as_f32) {
                            return val;
                        }
                    }
                }
                fallback.sample_f32(ctx, rng)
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

// ------------------------------------------------------------------ Predicate Sub-Types

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntityRole {
    This,
    Attacker,
    DirectAttacker,
    AttackingPlayer,
}

#[derive(Clone, Debug, Default)]
pub struct DistancePred {
    pub x: FloatRange,
    pub y: FloatRange,
    pub z: FloatRange,
    pub horizontal: FloatRange,
    pub absolute: FloatRange,
}

impl DistancePred {
    fn parse(v: &Value) -> Self {
        let Some(o) = v.as_object() else { return Self::default() };
        Self {
            x: o.get("x").map(FloatRange::parse).unwrap_or_default(),
            y: o.get("y").map(FloatRange::parse).unwrap_or_default(),
            z: o.get("z").map(FloatRange::parse).unwrap_or_default(),
            horizontal: o.get("horizontal").map(FloatRange::parse).unwrap_or_default(),
            absolute: o.get("absolute").map(FloatRange::parse).unwrap_or_default(),
        }
    }

    fn matches(&self, a: [f64; 3], b: [f64; 3]) -> bool {
        let dx = (a[0] - b[0]).abs() as f32;
        let dy = (a[1] - b[1]).abs() as f32;
        let dz = (a[2] - b[2]).abs() as f32;
        let horiz = (dx * dx + dz * dz).sqrt();
        let abs = (dx * dx + dy * dy + dz * dz).sqrt();
        self.x.contains(dx)
            && self.y.contains(dy)
            && self.z.contains(dz)
            && self.horizontal.contains(horiz)
            && self.absolute.contains(abs)
    }
}

#[derive(Clone, Debug, Default)]
pub struct EffectPred {
    pub amplifier: IntRange,
    pub duration: IntRange,
    pub ambient: Option<bool>,
    pub visible: Option<bool>,
}

impl EffectPred {
    fn parse(v: &Value) -> Self {
        let Some(o) = v.as_object() else { return Self::default() };
        Self {
            amplifier: o.get("amplifier").map(IntRange::parse).unwrap_or_default(),
            duration: o.get("duration").map(IntRange::parse).unwrap_or_default(),
            ambient: o.get("ambient").and_then(Value::as_bool),
            visible: o.get("visible").and_then(Value::as_bool),
        }
    }

    fn matches(&self, info: &EntityEffectInfo<'_>) -> bool {
        self.amplifier.contains(info.amplifier)
            && self.duration.contains(info.duration)
            && self.ambient.map_or(true, |a| a == info.ambient)
            && self.visible.map_or(true, |v| v == info.visible)
    }
}

#[derive(Clone, Debug)]
pub struct BlockPred {
    pub blocks: Option<Vec<u32>>,
    pub props: Vec<(String, String)>,
}

impl BlockPred {
    fn parse(v: &Value) -> Self {
        let Some(o) = v.as_object() else {
            return Self { blocks: None, props: Vec::new() };
        };
        let blocks = o.get("blocks").or_else(|| o.get("block")).map(resolve_block_ids);
        let props = o
            .get("state")
            .or_else(|| o.get("properties"))
            .and_then(Value::as_object)
            .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
            .unwrap_or_default();
        Self { blocks, props }
    }

    fn matches(&self, state: Option<u16>) -> bool {
        let Some(st) = state else { return false };
        let d = rine_data::get();
        let bid = d.blocks.state(st).block as u32;
        self.blocks.as_ref().map_or(true, |s| s.binary_search(&bid).is_ok())
            && self.props.iter().all(|(k, v)| d.blocks.get_prop(st, k) == Some(v.as_str()))
    }
}

#[derive(Clone, Debug)]
pub struct FluidPred {
    pub fluids: Option<Vec<String>>,
    pub props: Vec<(String, String)>,
}

impl FluidPred {
    fn parse(v: &Value) -> Self {
        let Some(o) = v.as_object() else {
            return Self { fluids: None, props: Vec::new() };
        };
        let fluids = o.get("fluids").or_else(|| o.get("fluid")).map(|fv| resolve_registry_names("minecraft:fluid", fv));
        let props = o
            .get("state")
            .and_then(Value::as_object)
            .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
            .unwrap_or_default();
        Self { fluids, props }
    }

    fn matches(&self, ctx: &LootEvalCtx<'_>) -> bool {
        let Some(st) = ctx.fluid_state.or(ctx.block_state) else { return false };
        let d = rine_data::get();
        let bname = d.blocks.block_of(st).name.as_str();
        let waterlogged = d.blocks.get_prop(st, "waterlogged") == Some("true");
        let fluid_name = if bname == "minecraft:water" || waterlogged {
            "minecraft:water"
        } else if bname == "minecraft:lava" {
            "minecraft:lava"
        } else {
            "minecraft:empty"
        };
        let fluid_ok = self.fluids.as_ref().map_or(true, |list| {
            list.iter().any(|f| {
                let fs = short_id(f);
                fs == short_id(fluid_name)
                    || (fs == "flowing_water" && fluid_name == "minecraft:water")
                    || (fs == "flowing_lava" && fluid_name == "minecraft:lava")
            })
        });
        fluid_ok && self.props.iter().all(|(k, v)| d.blocks.get_prop(st, k) == Some(v.as_str()))
    }
}

#[derive(Clone, Debug, Default)]
pub struct LocationPred {
    pub x: FloatRange,
    pub y: FloatRange,
    pub z: FloatRange,
    pub biomes: Option<Vec<String>>,
    pub structures: Option<Vec<String>>,
    pub dimension: Option<String>,
    pub smokey: Option<bool>,
    pub light: Option<IntRange>,
    pub block: Option<BlockPred>,
    pub fluid: Option<FluidPred>,
    pub can_see_sky: Option<bool>,
}

impl LocationPred {
    fn parse(v: &Value) -> Self {
        let Some(p) = v.as_object() else { return Self::default() };
        let pos = p.get("position").and_then(Value::as_object);
        let x = pos.and_then(|o| o.get("x")).map(FloatRange::parse).unwrap_or_default();
        let y = pos.and_then(|o| o.get("y")).map(FloatRange::parse).unwrap_or_default();
        let z = pos.and_then(|o| o.get("z")).map(FloatRange::parse).unwrap_or_default();
        let biomes = p
            .get("biomes")
            .or_else(|| p.get("biome"))
            .map(|bv| resolve_registry_names("minecraft:worldgen/biome", bv));
        let structures = p
            .get("structures")
            .or_else(|| p.get("structure"))
            .map(|sv| resolve_registry_names("minecraft:worldgen/structure", sv));
        let dimension = p.get("dimension").and_then(Value::as_str).map(ensure_ns);
        let smokey = p.get("smokey").and_then(Value::as_bool);
        let light = p.get("light").and_then(|l| l.get("light")).map(IntRange::parse);
        let block = p.get("block").map(BlockPred::parse);
        let fluid = p.get("fluid").map(FluidPred::parse);
        let can_see_sky = p.get("can_see_sky").and_then(Value::as_bool);
        Self { x, y, z, biomes, structures, dimension, smokey, light, block, fluid, can_see_sky }
    }

    fn matches(&self, ctx: &LootEvalCtx<'_>, offset: [i32; 3]) -> bool {
        if let Some(ref dim) = self.dimension {
            if ctx.dimension.map(ensure_ns).as_deref() != Some(dim.as_str()) {
                return false;
            }
        }
        let coords = ctx
            .origin
            .map(|o| [o[0] as f32 + offset[0] as f32, o[1] as f32 + offset[1] as f32, o[2] as f32 + offset[2] as f32])
            .or_else(|| ctx.pos.map(|p| [(p[0] + offset[0]) as f32, (p[1] + offset[1]) as f32, (p[2] + offset[2]) as f32]));
        if let Some([cx, cy, cz]) = coords {
            if !self.x.contains(cx) || !self.y.contains(cy) || !self.z.contains(cz) {
                return false;
            }
        } else if self.x.min.is_some()
            || self.x.max.is_some()
            || self.y.min.is_some()
            || self.y.max.is_some()
            || self.z.min.is_some()
            || self.z.max.is_some()
        {
            return false;
        }
        if let Some(ref biomes) = self.biomes {
            let Some(actual_b) = ctx.biome.map(ensure_ns) else { return false };
            if !biomes.iter().any(|b| b == &actual_b) {
                return false;
            }
        }
        if let Some(ref structs) = self.structures {
            if !ctx.structures.iter().any(|s| {
                let ns = ensure_ns(s);
                structs.iter().any(|want| want == &ns)
            }) {
                return false;
            }
        }
        if let Some(sm) = self.smokey {
            if ctx.is_smokey != Some(sm) {
                return false;
            }
        }
        if let Some(lr) = self.light {
            if !ctx.light_level.is_some_and(|l| lr.contains(l)) {
                return false;
            }
        }
        if let Some(ref bp) = self.block {
            if !bp.matches(ctx.block_state) {
                return false;
            }
        }
        if let Some(ref fp) = self.fluid {
            if !fp.matches(ctx) {
                return false;
            }
        }
        if let Some(sky) = self.can_see_sky {
            if ctx.can_see_sky != Some(sky) {
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Debug, Default)]
pub struct EntityPred {
    pub on_fire: Option<bool>,
    pub is_baby: Option<bool>,
    pub entity_types: Option<Vec<String>>,
    pub sheep_color: Option<String>,
    pub sheep_sheared: Option<bool>,
    pub requires_smelts_loot: bool,
    pub location: Option<Box<LocationPred>>,
    pub effects: Vec<(String, EffectPred)>,
    pub distance: Option<DistancePred>,
    pub nbt: Option<Tag>,
    pub fishing_in_open_water: Option<bool>,
}

impl EntityPred {
    fn parse(v: &Value) -> Self {
        let Some(p) = v.as_object() else { return Self::default() };
        let flags = p.get("minecraft:flags").or_else(|| p.get("flags")).and_then(Value::as_object);
        let on_fire = flags.and_then(|f| f.get("is_on_fire")).and_then(Value::as_bool);
        let is_baby = flags.and_then(|f| f.get("is_baby")).and_then(Value::as_bool);
        let entity_types = p
            .get("minecraft:entity_type")
            .or_else(|| p.get("type"))
            .map(|tv| resolve_registry_names("minecraft:entity_type", tv));
        let sheep_color = p
            .get("minecraft:components")
            .or_else(|| p.get("components"))
            .and_then(|c| c.get("minecraft:sheep/color"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let sheep_sheared = p
            .get("minecraft:type_specific/sheep")
            .or_else(|| p.get("type_specific").filter(|ts| ts.get("type").and_then(Value::as_str).map(short_id) == Some("sheep")))
            .and_then(|s| s.get("sheared"))
            .and_then(Value::as_bool);
        let requires_smelts_loot = p
            .get("minecraft:equipment")
            .or_else(|| p.get("equipment"))
            .is_some_and(|eq| eq.to_string().contains("smelts_loot"));
        let location = p
            .get("minecraft:location")
            .or_else(|| p.get("location"))
            .map(|lv| Box::new(LocationPred::parse(lv)));
        let effects = p
            .get("minecraft:effects")
            .or_else(|| p.get("effects"))
            .and_then(Value::as_object)
            .map(|m| m.iter().map(|(k, ev)| (ensure_ns(k), EffectPred::parse(ev))).collect())
            .unwrap_or_default();
        let distance = p
            .get("minecraft:distance")
            .or_else(|| p.get("distance"))
            .map(DistancePred::parse);
        let nbt = p
            .get("minecraft:nbt")
            .or_else(|| p.get("nbt"))
            .and_then(|nv| match nv {
                Value::String(s) => rine_command::args::snbt::parse_str(s).ok(),
                other => Some(json_to_tag(other)),
            });
        let fishing_in_open_water = p
            .get("minecraft:type_specific/fishing_hook")
            .or_else(|| {
                p.get("type_specific")
                    .filter(|ts| ts.get("type").and_then(Value::as_str).map(short_id) == Some("fishing_hook"))
            })
            .and_then(|fh| fh.get("in_open_water"))
            .and_then(Value::as_bool);
        Self {
            on_fire,
            is_baby,
            entity_types,
            sheep_color,
            sheep_sheared,
            requires_smelts_loot,
            location,
            effects,
            distance,
            nbt,
            fishing_in_open_water,
        }
    }

    fn matches(&self, ctx: &LootEvalCtx<'_>, role: EntityRole) -> bool {
        if self.requires_smelts_loot && !ctx.attacker_smelts_loot {
            return false;
        }
        let is_this = role == EntityRole::This;
        if is_this {
            if self.on_fire.is_some_and(|f| f != ctx.entity_on_fire) {
                return false;
            }
            if self.is_baby.is_some_and(|b| b != ctx.entity_is_baby) {
                return false;
            }
            if let Some(ref sc) = self.sheep_color {
                if ctx.sheep_color != Some(sc.as_str()) {
                    return false;
                }
            }
            if let Some(sh) = self.sheep_sheared {
                if ctx.sheep_sheared != Some(sh) {
                    return false;
                }
            }
            if let Some(open) = self.fishing_in_open_water {
                if ctx.fishing_in_open_water != Some(open) {
                    return false;
                }
            }
        }
        if let Some(ref types) = self.entity_types {
            let actual = match role {
                EntityRole::This => ctx.entity_name,
                EntityRole::Attacker | EntityRole::AttackingPlayer => ctx.attacker_entity_type,
                EntityRole::DirectAttacker => ctx.direct_attacker_entity_type.or(ctx.attacker_entity_type),
            };
            let Some(actual_name) = actual else { return false };
            let actual_ns = ensure_ns(actual_name);
            if !types.iter().any(|t| t == &actual_ns) {
                return false;
            }
        }
        if let Some(ref loc) = self.location {
            if !loc.matches(ctx, [0, 0, 0]) {
                return false;
            }
        }
        if !self.effects.is_empty() {
            let all_ok = self.effects.iter().all(|(want_id, ep)| {
                ctx.entity_effects
                    .iter()
                    .find(|info| ensure_ns(info.id) == *want_id)
                    .is_some_and(|info| ep.matches(info))
            });
            if !all_ok {
                return false;
            }
        }
        if let Some(ref dist) = self.distance {
            let origin = ctx.origin.or_else(|| ctx.pos.map(|p| [p[0] as f64, p[1] as f64, p[2] as f64]));
            let ent_pos = match role {
                EntityRole::This => ctx.entity_pos.or(origin),
                EntityRole::Attacker | EntityRole::AttackingPlayer => ctx.attacker_pos,
                EntityRole::DirectAttacker => ctx.direct_attacker_pos.or(ctx.attacker_pos),
            };
            let (Some(o), Some(ep)) = (origin, ent_pos) else { return false };
            if !dist.matches(o, ep) {
                return false;
            }
        }
        if let Some(ref expected_nbt) = self.nbt {
            let actual_nbt = match role {
                EntityRole::This => ctx.entity_nbt,
                EntityRole::Attacker | EntityRole::AttackingPlayer => ctx.attacker_nbt,
                EntityRole::DirectAttacker => ctx.direct_attacker_nbt.or(ctx.attacker_nbt),
            };
            let Some(an) = actual_nbt else { return false };
            if !nbt_subset_matches(expected_nbt, an) {
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Debug)]
pub struct EnchantPred {
    /// `None` matches any enchantment on the item; `Some(list)` matches any short enchant id in `list`.
    pub enchants: Option<Vec<String>>,
    pub levels: IntRange,
    pub stored: bool,
}

// ------------------------------------------------------------------ 20+ LootItemConditions

/// All Vanilla 26.3 `minecraft:loot_condition_type` entries (including `reference`).
#[derive(Clone, Debug)]
pub enum CompiledCondition {
    Always,
    Never,
    Reference(String),
    AllOf(Vec<CompiledCondition>),
    AnyOf(Vec<CompiledCondition>),
    Inverted(Box<CompiledCondition>),
    RandomChance(f32),
    RandomChanceWithEnchantedBonus {
        unenchanted: f32,
        enchant: String,
        enchanted_chance: LevelBasedValue,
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
        is_direct: Option<bool>,
        direct_entity: Option<Box<EntityPred>>,
        source_entity: Option<Box<EntityPred>>,
    },
    EntityProperties {
        role: EntityRole,
        pred: Box<EntityPred>,
    },
    LocationCheck {
        offset: [i32; 3],
        pred: Box<LocationPred>,
    },
    MatchBlock {
        blocks: Option<Vec<u32>>,
        props: Vec<(String, String)>,
    },
    MatchTool {
        items: Option<Vec<u32>>,
        count: IntRange,
        enchants: Vec<EnchantPred>,
        required_comps: Vec<(u32, Tag)>,
    },
    EnvironmentAttributeCheck {
        attribute: String,
        expected: Tag,
    },
}

pub(super) fn resolve_registry_names(reg_name: &str, v: &Value) -> Vec<String> {
    let regs = &rine_data::get().registries;
    let mut out = Vec::new();
    let list: Vec<&Value> = match v {
        Value::Array(a) => a.iter().collect(),
        _ => vec![v],
    };
    for s in list.into_iter().filter_map(Value::as_str) {
        if let Some(tag) = s.strip_prefix('#') {
            if let Some(names) = regs.tag(reg_name, tag) {
                out.extend(names.iter().map(|n| ensure_ns(n)));
            }
        } else {
            out.push(ensure_ns(s));
        }
    }
    out.sort();
    out.dedup();
    out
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
            if let Some(names) = regs.tag("minecraft:item", tag) {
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
            if let Some(names) = d.registries.tag("minecraft:block", tag) {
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

fn eval_builtin_predicate(name: &str, ctx: &LootEvalCtx<'_>) -> Option<bool> {
    match name {
        "minecraft:tool/can_shear" => {
            let shears = rine_data::get().registries.id("minecraft:item", "minecraft:shears")?;
            Some(ctx.tool.is_some_and(|t| t.item == shears))
        }
        "minecraft:tool/can_silk_touch" => {
            Some(ctx.tool.is_some_and(|t| tpl_enchant_level(t, "silk_touch", false) >= 1))
        }
        _ => None,
    }
}

impl CompiledCondition {
    pub fn parse(v: &Value) -> Self {
        if let Some(s) = v.as_str() {
            return match s {
                "minecraft:tool/can_shear" => {
                    let shears = rine_data::get().registries.id("minecraft:item", "minecraft:shears");
                    Self::MatchTool {
                        items: shears.map(|id| vec![id]),
                        count: IntRange::default(),
                        enchants: Vec::new(),
                        required_comps: Vec::new(),
                    }
                }
                "minecraft:tool/can_silk_touch" => Self::MatchTool {
                    items: None,
                    count: IntRange::default(),
                    enchants: vec![EnchantPred {
                        enchants: Some(vec!["silk_touch".to_string()]),
                        levels: IntRange { min: Some(1), max: None },
                        stored: false,
                    }],
                    required_comps: Vec::new(),
                },
                other => Self::Reference(ensure_ns(other)),
            };
        }
        let Some(o) = v.as_object() else { return Self::Never };
        let ty = o
            .get("type")
            .or_else(|| o.get("condition"))
            .and_then(Value::as_str)
            .unwrap_or("");
        match short_id(ty) {
            "reference" => o
                .get("name")
                .and_then(Value::as_str)
                .map(|s| Self::Reference(ensure_ns(s)))
                .unwrap_or(Self::Never),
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
                let enchanted_chance = o
                    .get("enchanted_chance")
                    .map(LevelBasedValue::parse)
                    .unwrap_or(LevelBasedValue::Constant(unenchanted));
                Self::RandomChanceWithEnchantedBonus { unenchanted, enchant, enchanted_chance }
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
                let pred = o.get("predicate");
                let tags = pred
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
                let is_direct = pred.and_then(|p| p.get("is_direct")).and_then(Value::as_bool);
                let direct_entity = pred.and_then(|p| p.get("direct_entity")).map(|v| Box::new(EntityPred::parse(v)));
                let source_entity = pred.and_then(|p| p.get("source_entity")).map(|v| Box::new(EntityPred::parse(v)));
                Self::DamageSourceProperties { tags, is_direct, direct_entity, source_entity }
            }
            "entity_properties" => {
                let role = match o.get("entity").and_then(Value::as_str).unwrap_or("this") {
                    "attacker" => EntityRole::Attacker,
                    "direct_attacker" => EntityRole::DirectAttacker,
                    "attacking_player" => EntityRole::AttackingPlayer,
                    _ => EntityRole::This,
                };
                let pred = o.get("predicate").map(EntityPred::parse).unwrap_or_default();
                Self::EntityProperties { role, pred: Box::new(pred) }
            }
            "location_check" => {
                let offset = [
                    o.get("offsetX").and_then(Value::as_i64).unwrap_or(0) as i32,
                    o.get("offsetY").and_then(Value::as_i64).unwrap_or(0) as i32,
                    o.get("offsetZ").and_then(Value::as_i64).unwrap_or(0) as i32,
                ];
                let pred = o.get("predicate").map(LocationPred::parse).unwrap_or_default();
                Self::LocationCheck { offset, pred: Box::new(pred) }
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
                let count = pred.and_then(|p| p.get("count")).map(IntRange::parse).unwrap_or_default();
                let mut enchants = Vec::new();
                let mut required_comps = Vec::new();
                if let Some(p) = pred {
                    if let Some(preds) = p.get("predicates").and_then(Value::as_object) {
                        for (pk, pv) in preds {
                            let stored = short_id(pk) == "stored_enchantments";
                            if stored || short_id(pk) == "enchantments" {
                                if let Some(arr) = pv.as_array() {
                                    for e in arr {
                                        let ench_list = e.get("enchantments").map(|ev| {
                                            resolve_registry_names("minecraft:enchantment", ev)
                                                .into_iter()
                                                .map(|n| short_id(&n).to_string())
                                                .collect::<Vec<_>>()
                                        });
                                        let levels = e
                                            .get("levels")
                                            .map(IntRange::parse)
                                            .unwrap_or(IntRange { min: Some(1), max: None });
                                        enchants.push(EnchantPred { enchants: ench_list, levels, stored });
                                    }
                                }
                            }
                        }
                    }
                    if let Some(comps) = p.get("components").and_then(Value::as_object) {
                        let reg = rine_data::get().registries.reg("minecraft:data_component_type");
                        for (ck, cv) in comps {
                            if let Some(cid) = reg.id_with_default_ns(ck) {
                                required_comps.push((cid, json_to_tag(cv)));
                            }
                        }
                    }
                }
                Self::MatchTool { items, count, enchants, required_comps }
            }
            "environment_attribute_check" => Self::EnvironmentAttributeCheck {
                attribute: o.get("attribute").and_then(Value::as_str).map(ensure_ns).unwrap_or_default(),
                expected: o.get("value").map(json_to_tag).unwrap_or(Tag::Byte(0)),
            },
            _ => Self::Never,
        }
    }

    pub fn eval(&self, ctx: &LootEvalCtx<'_>, rng: &mut u64) -> bool {
        self.eval_at(ctx, rng, 0)
    }

    fn eval_at(&self, ctx: &LootEvalCtx<'_>, rng: &mut u64, depth: u8) -> bool {
        if depth >= 32 {
            return false;
        }
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::Reference(name) => {
                if let Some(lookup) = ctx.predicate_lookup {
                    if let Some(target) = lookup(name) {
                        return target.eval_at(ctx, rng, depth + 1);
                    }
                }
                eval_builtin_predicate(name, ctx).unwrap_or(false)
            }
            Self::AllOf(cs) => cs.iter().all(|c| c.eval_at(ctx, rng, depth + 1)),
            Self::AnyOf(cs) => cs.iter().any(|c| c.eval_at(ctx, rng, depth + 1)),
            Self::Inverted(c) => !c.eval_at(ctx, rng, depth + 1),
            Self::RandomChance(p) => rand_f32(rng) < *p,
            Self::RandomChanceWithEnchantedBonus { unenchanted, enchant, enchanted_chance } => {
                let lvl = if let Some(t) = ctx.tool {
                    tpl_enchant_level(t, enchant, false)
                } else if enchant == "looting" {
                    ctx.attacker_looting
                } else {
                    ctx.enchantment_level.unwrap_or(0)
                };
                let p = if lvl <= 0 { *unenchanted } else { enchanted_chance.calculate(lvl) };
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
            Self::DamageSourceProperties { tags, is_direct, direct_entity, source_entity } => {
                let Some(cause) = ctx.damage_type else { return false };
                if !tags.iter().all(|(tag, expected)| {
                    let m = super::item_behavior::DamageTypeMatcher::Tag(tag.clone());
                    m.matches(cause) == *expected
                }) {
                    return false;
                }
                if let Some(want_direct) = is_direct {
                    if ctx.damage_is_direct != Some(*want_direct) {
                        return false;
                    }
                }
                if let Some(de) = direct_entity {
                    if !de.matches(ctx, EntityRole::DirectAttacker) {
                        return false;
                    }
                }
                if let Some(se) = source_entity {
                    if !se.matches(ctx, EntityRole::Attacker) {
                        return false;
                    }
                }
                true
            }
            Self::EntityProperties { role, pred } => pred.matches(ctx, *role),
            Self::LocationCheck { offset, pred } => pred.matches(ctx, *offset),
            Self::MatchBlock { blocks, props } => {
                let Some(state) = ctx.block_state else { return false };
                let d = rine_data::get();
                let bid = d.blocks.state(state).block as u32;
                blocks.as_ref().map_or(true, |s| s.binary_search(&bid).is_ok())
                    && props.iter().all(|(k, v)| d.blocks.get_prop(state, k) == Some(v.as_str()))
            }
            Self::MatchTool { items, count, enchants, required_comps } => {
                let Some(tool) = ctx.tool else { return false };
                if let Some(list) = items {
                    if list.binary_search(&tool.item).is_err() {
                        return false;
                    }
                }
                if !count.contains(tool.count) {
                    return false;
                }
                for ep in enchants {
                    let matched = match &ep.enchants {
                        Some(names) => names.iter().any(|e| {
                            let lvl = tpl_enchant_level(tool, e, ep.stored);
                            lvl > 0 && ep.levels.contains(lvl)
                        }),
                        None => {
                            let cid = if ep.stored { ids().stored_enchantments } else { ids().enchantments };
                            match tpl_nbt(tool, cid) {
                                Some(Tag::Compound(fields)) => fields
                                    .iter()
                                    .any(|(_, v)| {
                                        let lvl = v.as_int().unwrap_or(0);
                                        lvl > 0 && ep.levels.contains(lvl)
                                    }),
                                _ => false,
                            }
                        }
                    };
                    if !matched {
                        return false;
                    }
                }
                let c = ids();
                for (cid, expected_val) in required_comps {
                    if *cid == c.damage {
                        if expected_val.as_int() != Some(i32::from(tool.damage)) {
                            return false;
                        }
                        continue;
                    }
                    let Some(actual) = tool.patch.as_deref().and_then(|p| p.get_nbt_cow(*cid)) else {
                        return false;
                    };
                    if actual.as_ref() != expected_val && !nbt_subset_matches(expected_val, actual.as_ref()) {
                        return false;
                    }
                }
                true
            }
            Self::EnvironmentAttributeCheck { attribute, expected } => {
                if let Some((_, v)) = ctx.env_attributes.iter().find(|(k, _)| ensure_ns(k) == *attribute) {
                    return v == expected;
                }
                let Some(attr) = rine_world::systems::timeline::EnvironmentAttribute::from_id(attribute) else {
                    return false;
                };
                let dim = match ctx.dimension.map(short_id) {
                    Some("the_nether") => rine_world::DimensionId::Nether,
                    Some("the_end") => rine_world::DimensionId::End,
                    _ => rine_world::DimensionId::Overworld,
                };
                let rain = if ctx.is_raining { 1.0 } else { 0.0 };
                let thunder = if ctx.is_thundering { 1.0 } else { 0.0 };
                let actual = rine_world::systems::timeline::EnvironmentAttributeSystem::sample_at(
                    dim,
                    ctx.time_of_day,
                    rain,
                    thunder,
                    attr,
                );
                match actual {
                    rine_world::systems::timeline::AttributeValue::Bool(b) => matches!(expected, Tag::Byte(v) if (*v != 0) == b),
                    rine_world::systems::timeline::AttributeValue::Float(f) => tag_as_f32(expected).is_some_and(|e| (f - e).abs() < 1e-4),
                    rine_world::systems::timeline::AttributeValue::MoonPhase(mp) => matches!(expected, Tag::String(s) if short_id(s) == mp.as_str()),
                    rine_world::systems::timeline::AttributeValue::Activity(act) => matches!(expected, Tag::String(s) if short_id(s) == short_id(act.as_str())),
                    rine_world::systems::timeline::AttributeValue::TriState(ts) => match ts {
                        Some(b) => matches!(expected, Tag::Byte(v) if (*v != 0) == b)
                            || matches!(expected, Tag::String(s) if (s == "true") == b),
                        None => matches!(expected, Tag::String(s) if s == "default"),
                    },
                }
            }
        }
    }
}

