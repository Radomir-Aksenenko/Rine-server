//! Vanilla 26.3 JSON interpreter for `EnchantmentEffectComponents`
//! (`net.minecraft.world.item.enchantment.{Enchantment,LevelBasedValue,EnchantmentEffectComponents,effects/*}`).
//!
//! Parses bundled `rine-data/assets/enchantments.json` and datapack `data/<ns>/enchantment/*.json`
//! overlays into compact pre-compiled structs for allocation-free runtime evaluation.

use ahash::AHashMap;
use serde_json::Value;
use std::sync::OnceLock;

/// Canonical Vanilla 26.3 `LevelBasedValue` (`net.minecraft.world.item.enchantment.LevelBasedValue`).
#[derive(Debug, Clone, PartialEq)]
pub enum LevelBasedValue {
    Constant(f32),
    Linear { base: f32, per_level_above_first: f32 },
    Clamped { value: Box<LevelBasedValue>, min: f32, max: f32 },
    Fraction { numerator: Box<LevelBasedValue>, denominator: Box<LevelBasedValue> },
    LevelsSquared { added: f32 },
    Lookup { values: Vec<f32>, fallback: Box<LevelBasedValue> },
    Exponent { base: Box<LevelBasedValue>, power: Box<LevelBasedValue> },
}

impl LevelBasedValue {
    #[inline]
    pub fn calculate(&self, level: i32) -> f32 {
        match self {
            Self::Constant(v) => *v,
            Self::Linear { base, per_level_above_first } => {
                *base + *per_level_above_first * (level - 1) as f32
            }
            Self::Clamped { value, min, max } => value.calculate(level).clamp(*min, *max),
            Self::Fraction { numerator, denominator } => {
                let d = denominator.calculate(level);
                if d == 0.0 { 0.0 } else { numerator.calculate(level) / d }
            }
            Self::LevelsSquared { added } => (level * level) as f32 + *added,
            Self::Lookup { values, fallback } => {
                if level >= 1 && (level as usize) <= values.len() {
                    values[(level - 1) as usize]
                } else {
                    fallback.calculate(level)
                }
            }
            Self::Exponent { base, power } => base.calculate(level).powf(power.calculate(level)),
        }
    }

    pub fn parse(v: &Value) -> Option<Self> {
        if let Some(n) = v.as_f64() {
            return Some(Self::Constant(n as f32));
        }
        let obj = v.as_object()?;
        let ty = short_id(obj.get("type")?.as_str()?);
        match ty {
            "constant" => Some(Self::Constant(obj.get("value")?.as_f64()? as f32)),
            "linear" => Some(Self::Linear {
                base: obj.get("base")?.as_f64()? as f32,
                per_level_above_first: obj.get("per_level_above_first")?.as_f64()? as f32,
            }),
            "clamped" => Some(Self::Clamped {
                value: Box::new(Self::parse(obj.get("value")?)?),
                min: obj.get("min")?.as_f64()? as f32,
                max: obj.get("max")?.as_f64()? as f32,
            }),
            "fraction" => Some(Self::Fraction {
                numerator: Box::new(Self::parse(obj.get("numerator")?)?),
                denominator: Box::new(Self::parse(obj.get("denominator")?)?),
            }),
            "levels_squared" => Some(Self::LevelsSquared {
                added: obj.get("added")?.as_f64()? as f32,
            }),
            "lookup" => {
                let values = obj
                    .get("values")?
                    .as_array()?
                    .iter()
                    .filter_map(|x| x.as_f64().map(|f| f as f32))
                    .collect();
                let fallback = Box::new(Self::parse(obj.get("fallback")?)?);
                Some(Self::Lookup { values, fallback })
            }
            "exponent" => Some(Self::Exponent {
                base: Box::new(Self::parse(obj.get("base")?)?),
                power: Box::new(Self::parse(obj.get("power")?)?),
            }),
            _ => None,
        }
    }
}

/// Vanilla `FloatProvider` subset used in enchantment sound/chance fields.
#[derive(Debug, Clone, PartialEq)]
pub enum FloatProvider {
    Constant(f32),
    Uniform { min_inclusive: f32, max_exclusive: f32 },
}

impl FloatProvider {
    pub fn parse(v: &Value) -> Self {
        if let Some(n) = v.as_f64() {
            return Self::Constant(n as f32);
        }
        if let Some(obj) = v.as_object() {
            if let Some(ty) = obj.get("type").and_then(Value::as_str).map(short_id) {
                if ty == "uniform" {
                    let min = obj.get("min_inclusive").and_then(Value::as_f64).unwrap_or(1.0) as f32;
                    let max = obj.get("max_exclusive").and_then(Value::as_f64).unwrap_or(min as f64) as f32;
                    return Self::Uniform { min_inclusive: min, max_exclusive: max };
                }
            }
            if let Some(val) = obj.get("value").and_then(Value::as_f64) {
                return Self::Constant(val as f32);
            }
        }
        Self::Constant(1.0)
    }

    #[inline]
    pub fn sample(&self, rng: &mut u64) -> f32 {
        match *self {
            Self::Constant(v) => v,
            Self::Uniform { min_inclusive, max_exclusive } => {
                min_inclusive + next_f32(rng) * (max_exclusive - min_inclusive)
            }
        }
    }
}

/// Vanilla `NumberProvider` subset used in `random_chance` enchantment conditions.
#[derive(Debug, Clone, PartialEq)]
pub enum ChanceProvider {
    Constant(f32),
    EnchantmentLevel(LevelBasedValue),
}

impl ChanceProvider {
    pub fn parse(v: &Value) -> Option<Self> {
        if let Some(n) = v.as_f64() {
            return Some(Self::Constant(n as f32));
        }
        let obj = v.as_object()?;
        let ty = short_id(obj.get("type")?.as_str()?);
        match ty {
            "constant" => Some(Self::Constant(obj.get("value")?.as_f64()? as f32)),
            "enchantment_level" => Some(Self::EnchantmentLevel(LevelBasedValue::parse(obj.get("amount")?)?)),
            _ => None,
        }
    }

    #[inline]
    pub fn value(&self, level: i32) -> f32 {
        match self {
            Self::Constant(v) => *v,
            Self::EnchantmentLevel(lbv) => lbv.calculate(level),
        }
    }
}

/// Vanilla `EnchantmentValueEffect` (`effects/{SetValue,AddValue,MultiplyValue,RemoveBinomial,AllOf}.java`).
#[derive(Debug, Clone, PartialEq)]
pub enum EnchantmentValueEffect {
    Set(LevelBasedValue),
    Add(LevelBasedValue),
    Multiply(LevelBasedValue),
    RemoveBinomial(LevelBasedValue),
    AllOf(Vec<EnchantmentValueEffect>),
}

impl EnchantmentValueEffect {
    pub fn parse(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let ty = short_id(obj.get("type")?.as_str()?);
        match ty {
            "set" => Some(Self::Set(LevelBasedValue::parse(obj.get("value")?)?)),
            "add" => Some(Self::Add(LevelBasedValue::parse(obj.get("value")?)?)),
            "multiply" => Some(Self::Multiply(LevelBasedValue::parse(obj.get("factor")?)?)),
            "remove_binomial" => Some(Self::RemoveBinomial(LevelBasedValue::parse(obj.get("chance")?)?)),
            "all_of" => {
                let list = obj
                    .get("effects")?
                    .as_array()?
                    .iter()
                    .filter_map(Self::parse)
                    .collect();
                Some(Self::AllOf(list))
            }
            _ => None,
        }
    }

    #[inline]
    pub fn process(&self, level: i32, value: f32, rng: &mut u64) -> f32 {
        match self {
            Self::Set(lbv) => lbv.calculate(level),
            Self::Add(lbv) => value + lbv.calculate(level),
            Self::Multiply(lbv) => value * lbv.calculate(level),
            Self::RemoveBinomial(lbv) => {
                let p = lbv.calculate(level).clamp(0.0, 1.0);
                let n = value.max(0.0) as i32;
                let mut removed = 0i32;
                for _ in 0..n {
                    if next_f32(rng) < p {
                        removed += 1;
                    }
                }
                (n - removed) as f32
            }
            Self::AllOf(effects) => {
                let mut cur = value;
                for eff in effects {
                    cur = eff.process(level, cur, rng);
                }
                cur
            }
        }
    }
}

/// Vanilla `AttributeModifier.Operation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributeOp {
    AddValue,
    AddMultipliedBase,
    AddMultipliedTotal,
}

impl AttributeOp {
    pub fn parse(s: &str) -> Option<Self> {
        match short_id(s) {
            "add_value" => Some(Self::AddValue),
            "add_multiplied_base" => Some(Self::AddMultipliedBase),
            "add_multiplied_total" => Some(Self::AddMultipliedTotal),
            _ => None,
        }
    }
}

/// Vanilla `EnchantmentAttributeEffect`.
#[derive(Debug, Clone, PartialEq)]
pub struct EnchantmentAttributeEffect {
    pub id: String,
    pub attribute: String,
    pub amount: LevelBasedValue,
    pub operation: AttributeOp,
}

impl EnchantmentAttributeEffect {
    pub fn parse(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        Some(Self {
            id: obj.get("id")?.as_str()?.to_owned(),
            attribute: obj.get("attribute")?.as_str()?.to_owned(),
            amount: LevelBasedValue::parse(obj.get("amount")?)?,
            operation: AttributeOp::parse(obj.get("operation")?.as_str()?)?,
        })
    }
}

/// Vanilla `EnchantmentEntityEffect` + `EnchantmentLocationBasedEffect`.
#[derive(Debug, Clone, PartialEq)]
pub enum EnchantmentEntityEffect {
    AllOf(Vec<EnchantmentEntityEffect>),
    Ignite { duration: LevelBasedValue },
    DamageEntity { min_damage: LevelBasedValue, max_damage: LevelBasedValue, damage_type: String },
    ApplyMobEffect {
        to_apply: Vec<String>,
        min_duration: LevelBasedValue,
        max_duration: LevelBasedValue,
        min_amplifier: LevelBasedValue,
        max_amplifier: LevelBasedValue,
    },
    ChangeItemDamage { amount: LevelBasedValue },
    ApplyExhaustion { amount: LevelBasedValue },
    ApplyImpulse { direction: [f32; 3], coordinate_scale: [f32; 3], magnitude: LevelBasedValue },
    Explode {
        attribute_to_user: bool,
        damage_type: Option<String>,
        knockback_multiplier: Option<LevelBasedValue>,
        immune_blocks: Option<String>,
        offset: [f32; 3],
        radius: LevelBasedValue,
        create_fire: bool,
        block_interaction: String,
        small_particle: Option<String>,
        large_particle: Option<String>,
        sound: Option<String>,
    },
    SummonEntity { entity: Vec<String>, join_team: bool },
    PlaySound { sound: Vec<String>, volume: FloatProvider, pitch: FloatProvider },
    ReplaceDisk {
        radius: LevelBasedValue,
        height: LevelBasedValue,
        offset: [i32; 3],
        block_state: String,
        trigger_game_event: Option<String>,
    },
    ReplaceBlock { offset: [i32; 3], block_state: String, trigger_game_event: Option<String> },
    SetBlockProperties { properties: Vec<(String, String)>, offset: [i32; 3], trigger_game_event: Option<String> },
    SpawnParticles { particle: String, speed: f32 },
    RunFunction { function: String },
    Attribute(EnchantmentAttributeEffect),
}

impl EnchantmentEntityEffect {
    pub fn parse(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let ty = short_id(obj.get("type")?.as_str()?);
        match ty {
            "all_of" => {
                let list = obj
                    .get("effects")?
                    .as_array()?
                    .iter()
                    .filter_map(Self::parse)
                    .collect();
                Some(Self::AllOf(list))
            }
            "ignite" => Some(Self::Ignite {
                duration: LevelBasedValue::parse(obj.get("duration")?)?,
            }),
            "damage_entity" => Some(Self::DamageEntity {
                min_damage: LevelBasedValue::parse(obj.get("min_damage")?)?,
                max_damage: LevelBasedValue::parse(obj.get("max_damage")?)?,
                damage_type: obj.get("damage_type")?.as_str()?.to_owned(),
            }),
            "apply_mob_effect" => Some(Self::ApplyMobEffect {
                to_apply: parse_string_or_list(obj.get("to_apply")?),
                min_duration: LevelBasedValue::parse(obj.get("min_duration")?)?,
                max_duration: LevelBasedValue::parse(obj.get("max_duration")?)?,
                min_amplifier: LevelBasedValue::parse(obj.get("min_amplifier")?)?,
                max_amplifier: LevelBasedValue::parse(obj.get("max_amplifier")?)?,
            }),
            "change_item_damage" => Some(Self::ChangeItemDamage {
                amount: LevelBasedValue::parse(obj.get("amount")?)?,
            }),
            "apply_exhaustion" => Some(Self::ApplyExhaustion {
                amount: LevelBasedValue::parse(obj.get("amount")?)?,
            }),
            "apply_impulse" => Some(Self::ApplyImpulse {
                direction: parse_vec3_f32(obj.get("direction"), [0.0, 0.0, 1.0]),
                coordinate_scale: parse_vec3_f32(obj.get("coordinate_scale"), [1.0, 1.0, 1.0]),
                magnitude: LevelBasedValue::parse(obj.get("magnitude")?)?,
            }),
            "explode" => Some(Self::Explode {
                attribute_to_user: obj.get("attribute_to_user").and_then(Value::as_bool).unwrap_or(false),
                damage_type: obj.get("damage_type").and_then(Value::as_str).map(str::to_owned),
                knockback_multiplier: obj.get("knockback_multiplier").and_then(LevelBasedValue::parse),
                immune_blocks: obj.get("immune_blocks").and_then(Value::as_str).map(str::to_owned),
                offset: parse_vec3_f32(obj.get("offset"), [0.0, 0.0, 0.0]),
                radius: LevelBasedValue::parse(obj.get("radius")?)?,
                create_fire: obj.get("create_fire").and_then(Value::as_bool).unwrap_or(false),
                block_interaction: obj
                    .get("block_interaction")
                    .and_then(Value::as_str)
                    .unwrap_or("none")
                    .to_owned(),
                small_particle: obj
                    .get("small_particle")
                    .and_then(|p| p.get("type"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                large_particle: obj
                    .get("large_particle")
                    .and_then(|p| p.get("type"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                sound: obj.get("sound").and_then(Value::as_str).map(str::to_owned),
            }),
            "summon_entity" => Some(Self::SummonEntity {
                entity: parse_string_or_list(obj.get("entity")?),
                join_team: obj.get("join_team").and_then(Value::as_bool).unwrap_or(false),
            }),
            "play_sound" => Some(Self::PlaySound {
                sound: parse_string_or_list(obj.get("sound")?),
                volume: obj.get("volume").map(FloatProvider::parse).unwrap_or(FloatProvider::Constant(1.0)),
                pitch: obj.get("pitch").map(FloatProvider::parse).unwrap_or(FloatProvider::Constant(1.0)),
            }),
            "replace_disk" => {
                let block_state = obj
                    .get("block_state")
                    .and_then(|b| b.get("id").or_else(|| b.get("state").and_then(|s| s.get("Name"))))
                    .and_then(Value::as_str)
                    .unwrap_or("minecraft:air")
                    .to_owned();
                Some(Self::ReplaceDisk {
                    radius: LevelBasedValue::parse(obj.get("radius")?)?,
                    height: LevelBasedValue::parse(obj.get("height")?)?,
                    offset: parse_vec3_i32(obj.get("offset"), [0, 0, 0]),
                    block_state,
                    trigger_game_event: obj.get("trigger_game_event").and_then(Value::as_str).map(str::to_owned),
                })
            }
            "replace_block" => {
                let block_state = obj
                    .get("block_state")
                    .and_then(|b| b.get("id").or_else(|| b.get("state").and_then(|s| s.get("Name"))))
                    .and_then(Value::as_str)
                    .unwrap_or("minecraft:air")
                    .to_owned();
                Some(Self::ReplaceBlock {
                    offset: parse_vec3_i32(obj.get("offset"), [0, 0, 0]),
                    block_state,
                    trigger_game_event: obj.get("trigger_game_event").and_then(Value::as_str).map(str::to_owned),
                })
            }
            "set_block_properties" => {
                let mut properties = Vec::new();
                if let Some(map) = obj.get("properties").and_then(Value::as_object) {
                    for (k, val) in map {
                        if let Some(s) = val.as_str() {
                            properties.push((k.clone(), s.to_owned()));
                        }
                    }
                }
                Some(Self::SetBlockProperties {
                    properties,
                    offset: parse_vec3_i32(obj.get("offset"), [0, 0, 0]),
                    trigger_game_event: obj.get("trigger_game_event").and_then(Value::as_str).map(str::to_owned),
                })
            }
            "spawn_particles" => Some(Self::SpawnParticles {
                particle: obj
                    .get("particle")
                    .and_then(|p| p.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("minecraft:crit")
                    .to_owned(),
                speed: obj.get("speed").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            }),
            "run_function" => Some(Self::RunFunction {
                function: obj.get("function")?.as_str()?.to_owned(),
            }),
            "attribute" => Some(Self::Attribute(EnchantmentAttributeEffect::parse(v)?)),
            _ => None,
        }
    }
}

/// Vanilla `EnchantmentTarget` (`attacker`, `damaging_entity`, `victim`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnchantTarget {
    Attacker,
    DamagingEntity,
    Victim,
}

impl EnchantTarget {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "attacker" => Some(Self::Attacker),
            "damaging_entity" => Some(Self::DamagingEntity),
            "victim" => Some(Self::Victim),
            _ => None,
        }
    }
}

/// Vanilla `LootContext.EntityTarget`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConditionEntityTarget {
    This,
    Attacker,
    DirectAttacker,
}

impl ConditionEntityTarget {
    pub fn parse(s: &str) -> Self {
        match s {
            "attacker" => Self::Attacker,
            "direct_attacker" => Self::DirectAttacker,
            _ => Self::This,
        }
    }
}

/// Compiled `LootItemCondition` subset covering all vanilla 26.3 and custom enchantment predicates.
#[derive(Debug, Clone, PartialEq)]
pub enum EnchantmentCondition {
    AllOf(Vec<EnchantmentCondition>),
    AnyOf(Vec<EnchantmentCondition>),
    Inverted(Box<EnchantmentCondition>),
    DamageSourceProperties {
        is_direct: Option<bool>,
        tags: Vec<(String, bool)>,
    },
    EntityProperties {
        entity: ConditionEntityTarget,
        entity_type: Option<String>,
        is_on_ground: Option<bool>,
        is_flying: Option<bool>,
        is_fall_flying: Option<bool>,
        is_in_water: Option<bool>,
        has_vehicle: Option<bool>,
        can_see_sky: Option<bool>,
        fall_distance_min: Option<f32>,
        horizontal_speed_min: Option<f32>,
        movement_block: Option<String>,
        periodic_tick: Option<u32>,
        gamemodes: Option<Vec<String>>,
        food_level_min: Option<i32>,
        require_player: bool,
    },
    WeatherCheck {
        raining: Option<bool>,
        thundering: Option<bool>,
    },
    LocationCheck {
        block: Option<String>,
        can_see_sky: Option<bool>,
    },
    MatchTool {
        items: String,
    },
    RandomChance {
        chance: ChanceProvider,
    },
    EnchantmentActiveCheck {
        active: bool,
    },
    TimeCheck {
        value_min: Option<i64>,
        value_max: Option<i64>,
        period: Option<i64>,
    },
}

impl EnchantmentCondition {
    pub fn parse(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let ty = short_id(obj.get("condition").or_else(|| obj.get("type"))?.as_str()?);
        match ty {
            "all_of" => Some(Self::AllOf(
                obj.get("terms")?.as_array()?.iter().filter_map(Self::parse).collect(),
            )),
            "any_of" => Some(Self::AnyOf(
                obj.get("terms")?.as_array()?.iter().filter_map(Self::parse).collect(),
            )),
            "inverted" => Some(Self::Inverted(Box::new(Self::parse(obj.get("term")?)?))),
            "damage_source_properties" => {
                let pred = obj.get("predicate")?.as_object()?;
                let is_direct = pred.get("is_direct").and_then(Value::as_bool);
                let mut tags = Vec::new();
                if let Some(arr) = pred.get("tags").and_then(Value::as_array) {
                    for t in arr {
                        if let (Some(id), Some(exp)) = (
                            t.get("id").and_then(Value::as_str),
                            t.get("expected").and_then(Value::as_bool),
                        ) {
                            tags.push((id.to_owned(), exp));
                        }
                    }
                }
                Some(Self::DamageSourceProperties { is_direct, tags })
            }
            "entity_properties" => {
                let entity = ConditionEntityTarget::parse(
                    obj.get("entity").and_then(Value::as_str).unwrap_or("this"),
                );
                let pred = obj.get("predicate").and_then(Value::as_object);
                let entity_type = pred
                    .and_then(|p| p.get("minecraft:entity_type").or_else(|| p.get("type")))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let flags = pred
                    .and_then(|p| p.get("minecraft:flags").or_else(|| p.get("flags")))
                    .and_then(Value::as_object);
                let is_on_ground = flags.and_then(|f| f.get("is_on_ground")).and_then(Value::as_bool);
                let is_flying = flags.and_then(|f| f.get("is_flying")).and_then(Value::as_bool);
                let is_fall_flying = flags.and_then(|f| f.get("is_fall_flying")).and_then(Value::as_bool);
                let is_in_water = flags.and_then(|f| f.get("is_in_water")).and_then(Value::as_bool);
                let has_vehicle = pred
                    .and_then(|p| p.get("minecraft:vehicle").or_else(|| p.get("vehicle")))
                    .map(|_| true);
                let can_see_sky = pred
                    .and_then(|p| p.get("minecraft:location").or_else(|| p.get("location")))
                    .and_then(|l| l.get("can_see_sky"))
                    .and_then(Value::as_bool);
                let mv = pred
                    .and_then(|p| p.get("minecraft:movement").or_else(|| p.get("movement")))
                    .and_then(Value::as_object);
                let fall_distance_min = mv
                    .and_then(|m| m.get("fall_distance"))
                    .and_then(|r| r.get("min"))
                    .and_then(Value::as_f64)
                    .map(|x| x as f32);
                let horizontal_speed_min = mv
                    .and_then(|m| m.get("horizontal_speed"))
                    .and_then(|r| r.get("min"))
                    .and_then(Value::as_f64)
                    .map(|x| x as f32);
                let movement_block = pred
                    .and_then(|p| p.get("minecraft:movement_affected_by"))
                    .and_then(|m| m.get("block"))
                    .and_then(|b| b.get("blocks"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let periodic_tick = pred
                    .and_then(|p| p.get("minecraft:periodic_tick"))
                    .and_then(Value::as_u64)
                    .map(|x| x as u32);
                let player_sub = pred
                    .and_then(|p| p.get("minecraft:type_specific/player"))
                    .and_then(Value::as_object);
                let require_player = player_sub.is_some();
                let gamemodes = player_sub
                    .and_then(|ps| ps.get("gamemode"))
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(str::to_owned))
                            .collect()
                    });
                let food_level_min = player_sub
                    .and_then(|ps| ps.get("food"))
                    .and_then(|f| f.get("level"))
                    .and_then(|l| l.get("min"))
                    .and_then(Value::as_i64)
                    .map(|x| x as i32);
                Some(Self::EntityProperties {
                    entity,
                    entity_type,
                    is_on_ground,
                    is_flying,
                    is_fall_flying,
                    is_in_water,
                    has_vehicle,
                    can_see_sky,
                    fall_distance_min,
                    horizontal_speed_min,
                    movement_block,
                    periodic_tick,
                    gamemodes,
                    food_level_min,
                    require_player,
                })
            }
            "weather_check" => Some(Self::WeatherCheck {
                raining: obj.get("raining").and_then(Value::as_bool),
                thundering: obj.get("thundering").and_then(Value::as_bool),
            }),
            "location_check" => {
                let pred = obj.get("predicate").and_then(Value::as_object);
                let block = pred
                    .and_then(|p| p.get("block"))
                    .and_then(|b| b.get("blocks"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let can_see_sky = pred.and_then(|p| p.get("can_see_sky")).and_then(Value::as_bool);
                Some(Self::LocationCheck { block, can_see_sky })
            }
            "match_tool" => Some(Self::MatchTool {
                items: obj
                    .get("predicate")
                    .and_then(|p| p.get("items"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
            }),
            "random_chance" => Some(Self::RandomChance {
                chance: ChanceProvider::parse(obj.get("chance")?)?,
            }),
            "enchantment_active_check" => Some(Self::EnchantmentActiveCheck {
                active: obj.get("active").and_then(Value::as_bool).unwrap_or(true),
            }),
            "time_check" => {
                let val = obj.get("value");
                let (value_min, value_max) = if let Some(n) = val.and_then(Value::as_i64) {
                    (Some(n), Some(n))
                } else if let Some(vo) = val.and_then(Value::as_object) {
                    (
                        vo.get("min").and_then(Value::as_i64),
                        vo.get("max").and_then(Value::as_i64),
                    )
                } else {
                    (None, None)
                };
                Some(Self::TimeCheck {
                    value_min,
                    value_max,
                    period: obj.get("period").and_then(Value::as_i64),
                })
            }
            _ => None,
        }
    }
}

/// Conditional wrapper (`ConditionalEffect<T>`).
#[derive(Debug, Clone, PartialEq)]
pub struct ConditionalEffect<T> {
    pub effect: T,
    pub requirements: Option<EnchantmentCondition>,
}

/// Targeted conditional wrapper (`TargetedConditionalEffect<T>`).
#[derive(Debug, Clone, PartialEq)]
pub struct TargetedConditionalEffect<T> {
    pub enchanted: EnchantTarget,
    pub affected: EnchantTarget,
    pub effect: T,
    pub requirements: Option<EnchantmentCondition>,
}

/// Full parsed Vanilla 26.3 / datapack enchantment definition.
#[derive(Debug, Clone)]
pub struct EnchantmentDef {
    pub id: String,
    pub max_level: u8,
    pub weight: u8,
    pub anvil_cost: u8,
    pub min_cost_base: i16,
    pub min_cost_step: i16,
    pub max_cost_base: i16,
    pub max_cost_step: i16,
    pub supported_items: String,
    pub primary_items: Option<String>,
    pub exclusive_set: Option<String>,
    pub slots: Vec<String>,
    // Value effect components
    pub damage: Vec<ConditionalEffect<EnchantmentValueEffect>>,
    pub damage_protection: Vec<ConditionalEffect<EnchantmentValueEffect>>,
    pub knockback: Vec<ConditionalEffect<EnchantmentValueEffect>>,
    pub armor_effectiveness: Vec<ConditionalEffect<EnchantmentValueEffect>>,
    pub smash_damage_per_fallen_block: Vec<ConditionalEffect<EnchantmentValueEffect>>,
    pub item_damage: Vec<ConditionalEffect<EnchantmentValueEffect>>,
    pub repair_with_xp: Vec<ConditionalEffect<EnchantmentValueEffect>>,
    pub ammo_use: Vec<ConditionalEffect<EnchantmentValueEffect>>,
    pub projectile_count: Vec<ConditionalEffect<EnchantmentValueEffect>>,
    pub projectile_spread: Vec<ConditionalEffect<EnchantmentValueEffect>>,
    pub projectile_piercing: Vec<ConditionalEffect<EnchantmentValueEffect>>,
    pub crossbow_charge_time: Option<EnchantmentValueEffect>,
    pub trident_spin_attack_strength: Option<EnchantmentValueEffect>,
    pub trident_return_acceleration: Vec<ConditionalEffect<EnchantmentValueEffect>>,
    pub fishing_time_reduction: Vec<ConditionalEffect<EnchantmentValueEffect>>,
    pub fishing_luck_bonus: Vec<ConditionalEffect<EnchantmentValueEffect>>,
    pub block_experience: Vec<ConditionalEffect<EnchantmentValueEffect>>,
    pub mob_experience: Vec<ConditionalEffect<EnchantmentValueEffect>>,
    pub equipment_drops: Vec<ConditionalEffect<EnchantmentValueEffect>>,
    // Attribute & entity/location effect components
    pub attributes: Vec<EnchantmentAttributeEffect>,
    pub post_attack: Vec<TargetedConditionalEffect<EnchantmentEntityEffect>>,
    pub post_piercing_attack: Vec<ConditionalEffect<EnchantmentEntityEffect>>,
    pub hit_block: Vec<ConditionalEffect<EnchantmentEntityEffect>>,
    pub projectile_spawned: Vec<ConditionalEffect<EnchantmentEntityEffect>>,
    pub location_changed: Vec<ConditionalEffect<EnchantmentEntityEffect>>,
    pub tick: Vec<ConditionalEffect<EnchantmentEntityEffect>>,
    pub damage_immunity: Vec<Option<EnchantmentCondition>>,
    pub prevent_armor_change: bool,
    pub prevent_equipment_drop: bool,
}

impl EnchantmentDef {
    pub fn parse(id: &str, v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let min_cost = obj.get("min_cost").and_then(Value::as_object);
        let max_cost = obj.get("max_cost").and_then(Value::as_object);
        let effects = obj.get("effects").and_then(Value::as_object);

        let parse_val_list = |key: &str| -> Vec<ConditionalEffect<EnchantmentValueEffect>> {
            effects
                .and_then(|e| e.get(key))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            let eff = EnchantmentValueEffect::parse(item.get("effect")?)?;
                            let req = item.get("requirements").and_then(EnchantmentCondition::parse);
                            Some(ConditionalEffect { effect: eff, requirements: req })
                        })
                        .collect()
                })
                .unwrap_or_default()
        };

        let parse_ent_list = |key: &str| -> Vec<ConditionalEffect<EnchantmentEntityEffect>> {
            effects
                .and_then(|e| e.get(key))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            let eff = EnchantmentEntityEffect::parse(item.get("effect")?)?;
                            let req = item.get("requirements").and_then(EnchantmentCondition::parse);
                            Some(ConditionalEffect { effect: eff, requirements: req })
                        })
                        .collect()
                })
                .unwrap_or_default()
        };

        let post_attack = effects
            .and_then(|e| e.get("minecraft:post_attack"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        let enchanted = EnchantTarget::parse(item.get("enchanted")?.as_str()?)?;
                        let affected = EnchantTarget::parse(item.get("affected")?.as_str()?)?;
                        let eff = EnchantmentEntityEffect::parse(item.get("effect")?)?;
                        let req = item.get("requirements").and_then(EnchantmentCondition::parse);
                        Some(TargetedConditionalEffect {
                            enchanted,
                            affected,
                            effect: eff,
                            requirements: req,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let attributes = effects
            .and_then(|e| e.get("minecraft:attributes"))
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(EnchantmentAttributeEffect::parse).collect())
            .unwrap_or_default();

        let damage_immunity = effects
            .and_then(|e| e.get("minecraft:damage_immunity"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|item| item.get("requirements").and_then(EnchantmentCondition::parse))
                    .collect()
            })
            .unwrap_or_default();

        let slots = obj
            .get("slots")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();

        Some(Self {
            id: normalize_id(id),
            max_level: obj.get("max_level").and_then(Value::as_u64).unwrap_or(1) as u8,
            weight: obj.get("weight").and_then(Value::as_u64).unwrap_or(1) as u8,
            anvil_cost: obj.get("anvil_cost").and_then(Value::as_u64).unwrap_or(1) as u8,
            min_cost_base: min_cost.and_then(|c| c.get("base")).and_then(Value::as_i64).unwrap_or(1) as i16,
            min_cost_step: min_cost
                .and_then(|c| c.get("per_level_above_first"))
                .and_then(Value::as_i64)
                .unwrap_or(0) as i16,
            max_cost_base: max_cost.and_then(|c| c.get("base")).and_then(Value::as_i64).unwrap_or(50) as i16,
            max_cost_step: max_cost
                .and_then(|c| c.get("per_level_above_first"))
                .and_then(Value::as_i64)
                .unwrap_or(0) as i16,
            supported_items: obj
                .get("supported_items")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            primary_items: obj.get("primary_items").and_then(Value::as_str).map(str::to_owned),
            exclusive_set: obj.get("exclusive_set").and_then(Value::as_str).map(str::to_owned),
            slots,
            damage: parse_val_list("minecraft:damage"),
            damage_protection: parse_val_list("minecraft:damage_protection"),
            knockback: parse_val_list("minecraft:knockback"),
            armor_effectiveness: parse_val_list("minecraft:armor_effectiveness"),
            smash_damage_per_fallen_block: parse_val_list("minecraft:smash_damage_per_fallen_block"),
            item_damage: parse_val_list("minecraft:item_damage"),
            repair_with_xp: parse_val_list("minecraft:repair_with_xp"),
            ammo_use: parse_val_list("minecraft:ammo_use"),
            projectile_count: parse_val_list("minecraft:projectile_count"),
            projectile_spread: parse_val_list("minecraft:projectile_spread"),
            projectile_piercing: parse_val_list("minecraft:projectile_piercing"),
            crossbow_charge_time: effects
                .and_then(|e| e.get("minecraft:crossbow_charge_time"))
                .and_then(EnchantmentValueEffect::parse),
            trident_spin_attack_strength: effects
                .and_then(|e| e.get("minecraft:trident_spin_attack_strength"))
                .and_then(EnchantmentValueEffect::parse),
            trident_return_acceleration: parse_val_list("minecraft:trident_return_acceleration"),
            fishing_time_reduction: parse_val_list("minecraft:fishing_time_reduction"),
            fishing_luck_bonus: parse_val_list("minecraft:fishing_luck_bonus"),
            block_experience: parse_val_list("minecraft:block_experience"),
            mob_experience: parse_val_list("minecraft:mob_experience"),
            equipment_drops: parse_val_list("minecraft:equipment_drops"),
            attributes,
            post_attack,
            post_piercing_attack: parse_ent_list("minecraft:post_piercing_attack"),
            hit_block: parse_ent_list("minecraft:hit_block"),
            projectile_spawned: parse_ent_list("minecraft:projectile_spawned"),
            location_changed: parse_ent_list("minecraft:location_changed"),
            tick: parse_ent_list("minecraft:tick"),
            damage_immunity,
            prevent_armor_change: effects.is_some_and(|e| e.contains_key("minecraft:prevent_armor_change")),
            prevent_equipment_drop: effects.is_some_and(|e| e.contains_key("minecraft:prevent_equipment_drop")),
        })
    }
}

/// Entity snapshot passed into zero-allocation condition evaluation.
#[derive(Debug, Clone, Copy, Default)]
pub struct EntitySnapshot<'a> {
    pub entity_type: &'a str,
    pub is_player: bool,
    pub is_on_ground: bool,
    pub is_flying: bool,
    pub is_fall_flying: bool,
    pub is_in_water: bool,
    pub has_vehicle: bool,
    pub can_see_sky: bool,
    pub fall_distance: f32,
    pub horizontal_speed: f32,
    pub movement_block: &'a str,
    pub tick_count: u64,
    pub gamemode: &'a str,
    pub food_level: i32,
}

/// Allocation-free context for evaluating `EnchantmentEffectComponents` and `EnchantmentCondition`.
#[derive(Debug, Clone, Copy, Default)]
pub struct EnchantEvalContext<'a> {
    pub this_entity: EntitySnapshot<'a>,
    pub attacker: Option<EntitySnapshot<'a>>,
    pub direct_attacker: Option<EntitySnapshot<'a>>,
    pub is_direct_damage: bool,
    pub damage_tags: &'a [&'a str],
    pub tool_item: &'a str,
    pub location_block: &'a str,
    pub location_can_see_sky: bool,
    pub is_raining: bool,
    pub is_thundering: bool,
    pub enchantment_active: bool,
    pub day_time: i64,
}

impl<'a> EnchantEvalContext<'a> {
    #[inline]
    pub fn matches(&self, cond: &EnchantmentCondition, level: i32, rng: &mut u64) -> bool {
        match cond {
            EnchantmentCondition::AllOf(terms) => terms.iter().all(|t| self.matches(t, level, rng)),
            EnchantmentCondition::AnyOf(terms) => terms.iter().any(|t| self.matches(t, level, rng)),
            EnchantmentCondition::Inverted(inner) => !self.matches(inner, level, rng),
            EnchantmentCondition::DamageSourceProperties { is_direct, tags } => {
                if let Some(d) = is_direct {
                    if self.is_direct_damage != *d {
                        return false;
                    }
                }
                for (tag, expected) in tags {
                    let has = self.damage_tags.iter().any(|t| tag_matches(t, tag));
                    if has != *expected {
                        return false;
                    }
                }
                true
            }
            EnchantmentCondition::EntityProperties {
                entity,
                entity_type,
                is_on_ground,
                is_flying,
                is_fall_flying,
                is_in_water,
                has_vehicle,
                can_see_sky,
                fall_distance_min,
                horizontal_speed_min,
                movement_block,
                periodic_tick,
                gamemodes,
                food_level_min,
                require_player,
            } => {
                let Some(snap) = (match entity {
                    ConditionEntityTarget::This => Some(self.this_entity),
                    ConditionEntityTarget::Attacker => self.attacker,
                    ConditionEntityTarget::DirectAttacker => self.direct_attacker,
                }) else {
                    return false;
                };
                if *require_player && !snap.is_player {
                    return false;
                }
                if let Some(et) = entity_type {
                    if !entity_type_matches(snap.entity_type, et) {
                        return false;
                    }
                }
                if let Some(v) = is_on_ground {
                    if snap.is_on_ground != *v { return false; }
                }
                if let Some(v) = is_flying {
                    if snap.is_flying != *v { return false; }
                }
                if let Some(v) = is_fall_flying {
                    if snap.is_fall_flying != *v { return false; }
                }
                if let Some(v) = is_in_water {
                    if snap.is_in_water != *v { return false; }
                }
                if let Some(v) = has_vehicle {
                    if snap.has_vehicle != *v { return false; }
                }
                if let Some(v) = can_see_sky {
                    if snap.can_see_sky != *v { return false; }
                }
                if let Some(min) = fall_distance_min {
                    if snap.fall_distance < *min { return false; }
                }
                if let Some(min) = horizontal_speed_min {
                    if snap.horizontal_speed < *min { return false; }
                }
                if let Some(mb) = movement_block {
                    if !block_matches(snap.movement_block, mb) { return false; }
                }
                if let Some(period) = periodic_tick {
                    if *period == 0 || (snap.tick_count % (*period as u64)) != 0 { return false; }
                }
                if let Some(gms) = gamemodes {
                    if !gms.iter().any(|g| g.eq_ignore_ascii_case(snap.gamemode)) { return false; }
                }
                if let Some(min_food) = food_level_min {
                    if snap.food_level < *min_food { return false; }
                }
                true
            }
            EnchantmentCondition::WeatherCheck { raining, thundering } => {
                if let Some(r) = raining {
                    if self.is_raining != *r { return false; }
                }
                if let Some(t) = thundering {
                    if self.is_thundering != *t { return false; }
                }
                true
            }
            EnchantmentCondition::LocationCheck { block, can_see_sky } => {
                if let Some(b) = block {
                    if !block_matches(self.location_block, b) { return false; }
                }
                if let Some(sky) = can_see_sky {
                    if self.location_can_see_sky != *sky { return false; }
                }
                true
            }
            EnchantmentCondition::MatchTool { items } => item_matches(self.tool_item, items),
            EnchantmentCondition::RandomChance { chance } => next_f32(rng) < chance.value(level),
            EnchantmentCondition::EnchantmentActiveCheck { active } => self.enchantment_active == *active,
            EnchantmentCondition::TimeCheck { value_min, value_max, period } => {
                let t = match period {
                    Some(p) if *p > 0 => self.day_time.rem_euclid(*p),
                    _ => self.day_time,
                };
                if let Some(lo) = value_min {
                    if t < *lo { return false; }
                }
                if let Some(hi) = value_max {
                    if t > *hi { return false; }
                }
                true
            }
        }
    }
}

/// Runtime registry of parsed Vanilla 26.3 + datapack `EnchantmentDef` entries.
#[derive(Debug, Clone)]
pub struct DynamicEnchantRegistry {
    defs: AHashMap<String, EnchantmentDef>,
}

impl DynamicEnchantRegistry {
    /// Builds the baseline registry from bundled `rine-data/assets/enchantments.json`.
    pub fn vanilla() -> Self {
        let mut defs = AHashMap::with_capacity(64);
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(rine_data::raw::ENCHANTMENTS) {
            for (k, v) in &map {
                if let Some(def) = EnchantmentDef::parse(k, v) {
                    defs.insert(def.id.clone(), def);
                }
            }
        }
        Self { defs }
    }

    /// Inserts or overrides an enchantment definition from a datapack JSON document.
    pub fn insert_json(&mut self, id: &str, json: &Value) -> bool {
        if let Some(def) = EnchantmentDef::parse(id, json) {
            self.defs.insert(def.id.clone(), def);
            true
        } else {
            false
        }
    }

    #[inline]
    pub fn get(&self, id: &str) -> Option<&EnchantmentDef> {
        if id.contains(':') {
            self.defs.get(id)
        } else {
            self.defs.get(&format!("minecraft:{id}"))
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.defs.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }

    /// Evaluates a list of conditional value effects over `(enchant_id, level)` pairs.
    #[inline]
    pub fn eval_value_list<'a, F>(
        &self,
        enchants: &[(&str, i32)],
        base: f32,
        ctx: &EnchantEvalContext<'a>,
        rng: &mut u64,
        pick: F,
    ) -> f32
    where
        F: Fn(&EnchantmentDef) -> &[ConditionalEffect<EnchantmentValueEffect>],
    {
        let mut val = base;
        for &(id, lvl) in enchants {
            if lvl <= 0 {
                continue;
            }
            if let Some(def) = self.get(id) {
                for ce in pick(def) {
                    if ce.requirements.as_ref().is_none_or(|c| ctx.matches(c, lvl, rng)) {
                        val = ce.effect.process(lvl, val, rng);
                    }
                }
            }
        }
        val
    }

    #[inline]
    pub fn eval_damage(&self, enchants: &[(&str, i32)], base: f32, ctx: &EnchantEvalContext<'_>, rng: &mut u64) -> f32 {
        self.eval_value_list(enchants, base, ctx, rng, |d| &d.damage)
    }

    #[inline]
    pub fn eval_damage_protection(&self, enchants: &[(&str, i32)], ctx: &EnchantEvalContext<'_>, rng: &mut u64) -> f32 {
        self.eval_value_list(enchants, 0.0, ctx, rng, |d| &d.damage_protection)
    }

    #[inline]
    pub fn eval_knockback(&self, enchants: &[(&str, i32)], base: f32, ctx: &EnchantEvalContext<'_>, rng: &mut u64) -> f32 {
        self.eval_value_list(enchants, base, ctx, rng, |d| &d.knockback)
    }

    #[inline]
    pub fn eval_armor_effectiveness(&self, enchants: &[(&str, i32)], base: f32, ctx: &EnchantEvalContext<'_>, rng: &mut u64) -> f32 {
        self.eval_value_list(enchants, base, ctx, rng, |d| &d.armor_effectiveness)
    }

    #[inline]
    pub fn eval_smash_damage(&self, enchants: &[(&str, i32)], base: f32, ctx: &EnchantEvalContext<'_>, rng: &mut u64) -> f32 {
        self.eval_value_list(enchants, base, ctx, rng, |d| &d.smash_damage_per_fallen_block)
    }

    #[inline]
    pub fn eval_item_damage(&self, enchants: &[(&str, i32)], base: i32, ctx: &EnchantEvalContext<'_>, rng: &mut u64) -> i32 {
        self.eval_value_list(enchants, base as f32, ctx, rng, |d| &d.item_damage).max(0.0) as i32
    }

    #[inline]
    pub fn eval_repair_with_xp(&self, enchants: &[(&str, i32)], xp: i32, ctx: &EnchantEvalContext<'_>, rng: &mut u64) -> i32 {
        self.eval_value_list(enchants, xp as f32, ctx, rng, |d| &d.repair_with_xp).max(0.0) as i32
    }

    #[inline]
    pub fn eval_ammo_use(&self, enchants: &[(&str, i32)], base: i32, ctx: &EnchantEvalContext<'_>, rng: &mut u64) -> i32 {
        self.eval_value_list(enchants, base as f32, ctx, rng, |d| &d.ammo_use).max(0.0) as i32
    }

    #[inline]
    pub fn eval_projectile_count(&self, enchants: &[(&str, i32)], base: i32, ctx: &EnchantEvalContext<'_>, rng: &mut u64) -> i32 {
        self.eval_value_list(enchants, base as f32, ctx, rng, |d| &d.projectile_count).max(0.0) as i32
    }

    #[inline]
    pub fn eval_projectile_spread(&self, enchants: &[(&str, i32)], base: f32, ctx: &EnchantEvalContext<'_>, rng: &mut u64) -> f32 {
        self.eval_value_list(enchants, base, ctx, rng, |d| &d.projectile_spread)
    }

    #[inline]
    pub fn eval_projectile_piercing(&self, enchants: &[(&str, i32)], base: i32, ctx: &EnchantEvalContext<'_>, rng: &mut u64) -> i32 {
        self.eval_value_list(enchants, base as f32, ctx, rng, |d| &d.projectile_piercing).max(0.0) as i32
    }

    #[inline]
    pub fn eval_crossbow_charge_time(&self, enchants: &[(&str, i32)], base: f32, rng: &mut u64) -> f32 {
        let mut val = base;
        for &(id, lvl) in enchants {
            if lvl <= 0 { continue; }
            if let Some(def) = self.get(id) {
                if let Some(ref eff) = def.crossbow_charge_time {
                    val = eff.process(lvl, val, rng);
                }
            }
        }
        val
    }

    /// Collects all attribute modifiers produced by `enchants`.
    pub fn eval_attributes<'a>(&'a self, enchants: &[(&str, i32)], out: &mut Vec<(&'a str, &'a str, f32, AttributeOp)>) {
        for &(id, lvl) in enchants {
            if lvl <= 0 { continue; }
            if let Some(def) = self.get(id) {
                for attr in &def.attributes {
                    out.push((&attr.id, &attr.attribute, attr.amount.calculate(lvl), attr.operation));
                }
            }
        }
    }

    /// Collects matching `post_attack` entity effects for a given `enchanted` role.
    pub fn collect_post_attack<'a>(
        &'a self,
        enchants: &[(&str, i32)],
        enchanted: EnchantTarget,
        ctx: &EnchantEvalContext<'_>,
        rng: &mut u64,
        out: &mut Vec<(EnchantTarget, i32, &'a EnchantmentEntityEffect)>,
    ) {
        for &(id, lvl) in enchants {
            if lvl <= 0 { continue; }
            if let Some(def) = self.get(id) {
                for tce in &def.post_attack {
                    if tce.enchanted == enchanted
                        && tce.requirements.as_ref().is_none_or(|c| ctx.matches(c, lvl, rng))
                    {
                        out.push((tce.affected, lvl, &tce.effect));
                    }
                }
            }
        }
    }

    /// True if any enchantment grants `damage_immunity` for the given context.
    pub fn has_damage_immunity(&self, enchants: &[(&str, i32)], ctx: &EnchantEvalContext<'_>, rng: &mut u64) -> bool {
        for &(id, lvl) in enchants {
            if lvl <= 0 { continue; }
            if let Some(def) = self.get(id) {
                for req in &def.damage_immunity {
                    if req.as_ref().is_none_or(|c| ctx.matches(c, lvl, rng)) {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// Process-wide baseline Vanilla 26.3 `DynamicEnchantRegistry`.
pub fn vanilla_effects_registry() -> &'static DynamicEnchantRegistry {
    static REG: OnceLock<DynamicEnchantRegistry> = OnceLock::new();
    REG.get_or_init(DynamicEnchantRegistry::vanilla)
}

#[inline]
fn short_id(s: &str) -> &str {
    s.strip_prefix("minecraft:").unwrap_or(s)
}

#[inline]
fn normalize_id(s: &str) -> String {
    if s.contains(':') { s.to_owned() } else { format!("minecraft:{s}") }
}

fn parse_string_or_list(v: &Value) -> Vec<String> {
    if let Some(s) = v.as_str() {
        vec![s.to_owned()]
    } else if let Some(arr) = v.as_array() {
        arr.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()
    } else {
        Vec::new()
    }
}

fn parse_vec3_f32(v: Option<&Value>, default: [f32; 3]) -> [f32; 3] {
    let Some(arr) = v.and_then(Value::as_array) else { return default };
    if arr.len() != 3 { return default; }
    [
        arr[0].as_f64().unwrap_or(default[0] as f64) as f32,
        arr[1].as_f64().unwrap_or(default[1] as f64) as f32,
        arr[2].as_f64().unwrap_or(default[2] as f64) as f32,
    ]
}

fn parse_vec3_i32(v: Option<&Value>, default: [i32; 3]) -> [i32; 3] {
    let Some(arr) = v.and_then(Value::as_array) else { return default };
    if arr.len() != 3 { return default; }
    [
        arr[0].as_i64().unwrap_or(default[0] as i64) as i32,
        arr[1].as_i64().unwrap_or(default[1] as i64) as i32,
        arr[2].as_i64().unwrap_or(default[2] as i64) as i32,
    ]
}

#[inline]
fn next_f32(rng: &mut u64) -> f32 {
    *rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    ((*rng >> 40) as f32) * (1.0 / ((1u32 << 24) as f32))
}

#[inline]
fn tag_matches(actual: &str, expected: &str) -> bool {
    let a = short_id(actual.trim_start_matches('#'));
    let e = short_id(expected.trim_start_matches('#'));
    a == e
}

fn tag_has(registry: &str, tag: &str, full_actual: &str) -> bool {
    let data = rine_data::init();
    let tag_key = normalize_id(tag);
    data.registries
        .tags
        .get(registry)
        .and_then(|m| m.get(&tag_key))
        .is_some_and(|list| list.iter().any(|e| e == full_actual))
}

fn entity_type_matches(actual: &str, expected: &str) -> bool {
    if let Some(tag) = expected.strip_prefix('#') {
        tag_has("minecraft:entity_type", tag, &normalize_id(actual))
    } else {
        short_id(actual) == short_id(expected)
    }
}

fn block_matches(actual: &str, expected: &str) -> bool {
    if let Some(tag) = expected.strip_prefix('#') {
        tag_has("minecraft:block", tag, &normalize_id(actual))
    } else {
        short_id(actual) == short_id(expected)
    }
}

fn item_matches(actual: &str, expected: &str) -> bool {
    if let Some(tag) = expected.strip_prefix('#') {
        tag_has("minecraft:item", tag, &normalize_id(actual))
    } else {
        short_id(actual) == short_id(expected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_43_vanilla_enchantments_and_evaluates_formulas() {
        rine_data::init();
        let reg = vanilla_effects_registry();
        assert_eq!(reg.len(), 43, "all 43 vanilla 26.3 enchantments must parse");

        let mut rng = 0x1234_5678_9abc_def0u64;
        let ctx = EnchantEvalContext::default();

        // Sharpness I..V: 1.0 + 0.5*(lvl-1)
        for lvl in 1..=5 {
            let dmg = reg.eval_damage(&[("minecraft:sharpness", lvl)], 0.0, &ctx, &mut rng);
            let expected = 1.0 + 0.5 * (lvl - 1) as f32;
            assert!((dmg - expected).abs() < 1e-5, "sharpness {lvl}: {dmg} != {expected}");
        }

        // Smite V: +12.5 vs zombie, +0 vs pig
        let zombie_ctx = EnchantEvalContext {
            this_entity: EntitySnapshot { entity_type: "minecraft:zombie", ..Default::default() },
            ..Default::default()
        };
        let pig_ctx = EnchantEvalContext {
            this_entity: EntitySnapshot { entity_type: "minecraft:pig", ..Default::default() },
            ..Default::default()
        };
        assert!((reg.eval_damage(&[("smite", 5)], 0.0, &zombie_ctx, &mut rng) - 12.5).abs() < 1e-5);
        assert!((reg.eval_damage(&[("smite", 5)], 0.0, &pig_ctx, &mut rng) - 0.0).abs() < 1e-5);

        // Bane of Arthropods III: +7.5 vs spider + slowness post_attack
        let spider_ctx = EnchantEvalContext {
            this_entity: EntitySnapshot { entity_type: "minecraft:spider", ..Default::default() },
            is_direct_damage: true,
            ..Default::default()
        };
        assert!((reg.eval_damage(&[("bane_of_arthropods", 3)], 0.0, &spider_ctx, &mut rng) - 7.5).abs() < 1e-5);
        let mut post = Vec::new();
        reg.collect_post_attack(&[("bane_of_arthropods", 3)], EnchantTarget::Attacker, &spider_ctx, &mut rng, &mut post);
        assert_eq!(post.len(), 1);
        assert!(matches!(post[0].2, EnchantmentEntityEffect::ApplyMobEffect { .. }));

        // Protection IV: 4 EPF; Fire Protection IV vs fire: 8 EPF; Feather Falling IV vs fall: 12 EPF
        let fire_ctx = EnchantEvalContext { damage_tags: &["minecraft:is_fire"], ..Default::default() };
        let fall_ctx = EnchantEvalContext { damage_tags: &["minecraft:is_fall"], ..Default::default() };
        assert!((reg.eval_damage_protection(&[("protection", 4)], &ctx, &mut rng) - 4.0).abs() < 1e-5);
        assert!((reg.eval_damage_protection(&[("fire_protection", 4)], &fire_ctx, &mut rng) - 8.0).abs() < 1e-5);
        assert!((reg.eval_damage_protection(&[("feather_falling", 4)], &fall_ctx, &mut rng) - 12.0).abs() < 1e-5);

        // Efficiency V: levels_squared + 1 = 26.0
        let mut attrs = Vec::new();
        reg.eval_attributes(&[("efficiency", 5)], &mut attrs);
        assert_eq!(attrs.len(), 1);
        assert!((attrs[0].2 - 26.0).abs() < 1e-5);

        // Sweeping Edge III: fraction (3)/(4) = 0.75
        attrs.clear();
        reg.eval_attributes(&[("sweeping_edge", 3)], &mut attrs);
        assert!((attrs[0].2 - 0.75).abs() < 1e-5);

        // Infinity: ammo_use = 0 for minecraft:arrow, 1 for spectral_arrow
        let arrow_ctx = EnchantEvalContext { tool_item: "minecraft:arrow", ..Default::default() };
        let spectral_ctx = EnchantEvalContext { tool_item: "minecraft:spectral_arrow", ..Default::default() };
        assert_eq!(reg.eval_ammo_use(&[("infinity", 1)], 1, &arrow_ctx, &mut rng), 0);
        assert_eq!(reg.eval_ammo_use(&[("infinity", 1)], 1, &spectral_ctx, &mut rng), 1);

        // Mending: repair_with_xp multiplies by 2
        assert_eq!(reg.eval_repair_with_xp(&[("mending", 1)], 5, &ctx, &mut rng), 10);

        // Multishot / Piercing / Quick Charge / Density / Breach
        assert_eq!(reg.eval_projectile_count(&[("multishot", 1)], 1, &ctx, &mut rng), 3);
        assert!((reg.eval_projectile_spread(&[("multishot", 1)], 0.0, &ctx, &mut rng) - 10.0).abs() < 1e-5);
        assert_eq!(reg.eval_projectile_piercing(&[("piercing", 4)], 0, &ctx, &mut rng), 4);
        assert!((reg.eval_crossbow_charge_time(&[("quick_charge", 3)], 1.25, &mut rng) - 0.5).abs() < 1e-5);
        assert!((reg.eval_smash_damage(&[("density", 5)], 0.0, &ctx, &mut rng) - 2.5).abs() < 1e-5);
        assert!((reg.eval_armor_effectiveness(&[("breach", 4)], 1.0, &ctx, &mut rng) - 0.4).abs() < 1e-5);

        // Frost Walker damage_immunity vs burn_from_stepping
        let step_ctx = EnchantEvalContext { damage_tags: &["minecraft:burn_from_stepping"], ..Default::default() };
        assert!(reg.has_damage_immunity(&[("frost_walker", 1)], &step_ctx, &mut rng));
        assert!(!reg.has_damage_immunity(&[("frost_walker", 1)], &ctx, &mut rng));
    }

    #[test]
    fn custom_datapack_enchantment_json_evaluates_at_runtime() {
        rine_data::init();
        let mut reg = DynamicEnchantRegistry::vanilla();
        let custom_json: Value = serde_json::json!({
            "description": {"text": "Venom Blade"},
            "supported_items": "#minecraft:enchantable/sword",
            "weight": 2,
            "max_level": 3,
            "min_cost": {"base": 10, "per_level_above_first": 10},
            "max_cost": {"base": 30, "per_level_above_first": 10},
            "anvil_cost": 4,
            "slots": ["mainhand"],
            "effects": {
                "minecraft:damage": [{
                    "effect": {
                        "type": "minecraft:add",
                        "value": {"type": "minecraft:linear", "base": 3.0, "per_level_above_first": 2.0}
                    }
                }],
                "minecraft:attributes": [{
                    "id": "custom:venom_blade_health",
                    "attribute": "minecraft:max_health",
                    "amount": {"type": "minecraft:linear", "base": 2.0, "per_level_above_first": 2.0},
                    "operation": "add_value"
                }],
                "minecraft:post_attack": [{
                    "enchanted": "attacker",
                    "affected": "victim",
                    "effect": {
                        "type": "minecraft:apply_mob_effect",
                        "to_apply": "minecraft:poison",
                        "min_duration": 3.0,
                        "max_duration": {"type": "minecraft:linear", "base": 3.0, "per_level_above_first": 1.5},
                        "min_amplifier": 0.0,
                        "max_amplifier": 1.0
                    }
                }]
            }
        });
        assert!(reg.insert_json("custom:venom_blade", &custom_json));
        assert_eq!(reg.len(), 44);

        let mut rng = 42u64;
        let ctx = EnchantEvalContext::default();
        assert!((reg.eval_damage(&[("custom:venom_blade", 3)], 7.0, &ctx, &mut rng) - 14.0).abs() < 1e-5);
        let mut attrs = Vec::new();
        reg.eval_attributes(&[("custom:venom_blade", 2)], &mut attrs);
        assert_eq!(attrs.len(), 1);
        assert_eq!(attrs[0].1, "minecraft:max_health");
        assert!((attrs[0].2 - 4.0).abs() < 1e-5);
        let mut post = Vec::new();
        reg.collect_post_attack(&[("custom:venom_blade", 2)], EnchantTarget::Attacker, &ctx, &mut rng, &mut post);
        assert_eq!(post.len(), 1);
        assert!(matches!(post[0].2, EnchantmentEntityEffect::ApplyMobEffect { .. }));
    }

    #[test]
    fn datapack_store_loads_custom_enchantment_json_into_runtime_registry() {
        rine_data::init();
        let tmp = std::env::temp_dir().join(format!("rine_dp_ench_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let ench_dir = tmp.join("datapacks/testpack/data/demo/enchantment");
        std::fs::create_dir_all(&ench_dir).unwrap();
        std::fs::write(
            tmp.join("datapacks/testpack/pack.mcmeta"),
            r#"{"pack":{"pack_format":80,"description":"ench test"}}"#,
        )
        .unwrap();
        std::fs::write(
            ench_dir.join("frostbite.json"),
            r##"{
                "description": {"text": "Frostbite"},
                "supported_items": "#minecraft:enchantable/sword",
                "weight": 2,
                "max_level": 2,
                "min_cost": {"base": 10, "per_level_above_first": 10},
                "max_cost": {"base": 30, "per_level_above_first": 10},
                "anvil_cost": 4,
                "slots": ["mainhand"],
                "effects": {
                    "minecraft:damage": [{
                        "effect": {
                            "type": "minecraft:add",
                            "value": {"type": "minecraft:linear", "base": 4.0, "per_level_above_first": 4.0}
                        }
                    }]
                }
            }"##,
        )
        .unwrap();

        let snap = crate::game::cmd::datapack_store::load_snapshot(tmp.to_str().unwrap(), None);
        let reg = snap.store.enchant_effects();
        assert!(reg.get("demo:frostbite").is_some(), "datapack enchantment must load into DynamicEnchantRegistry");
        let mut rng = 7u64;
        let ctx = EnchantEvalContext::default();
        assert!((reg.eval_damage(&[("demo:frostbite", 2)], 0.0, &ctx, &mut rng) - 8.0).abs() < 1e-5);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
