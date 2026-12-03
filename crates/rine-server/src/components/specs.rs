//! Typed runtime accessors and evaluators for vanilla 26.3 data components
//! (`Tool`, `AttackRange`, `ItemAttributeModifiers`, `DamageResistant`,
//! `AdventureModePredicate`, `CookingFuel`, `Compostable`, `UseEffects`,
//! `SwingAnimation`, `KineticWeapon`, `PiercingWeapon`, `LodestoneTracker`,
//! `ResolvableProfile`, `MobVisibility`, `TooltipDisplay`, `CustomModelData`).
#![allow(dead_code)]

use super::item_behavior::{ComponentOverride, DamageTypeMatcher};
use super::{ids, ComponentPatch};
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;

#[inline]
fn tag_f32(t: &Tag) -> Option<f32> {
    match t {
        Tag::Float(f) => Some(*f),
        Tag::Double(d) => Some(*d as f32),
        Tag::Int(i) => Some(*i as f32),
        Tag::Short(s) => Some(*s as f32),
        Tag::Byte(b) => Some(*b as f32),
        Tag::Long(l) => Some(*l as f32),
        _ => None,
    }
}

#[inline]
fn tag_f64(t: &Tag) -> Option<f64> {
    match t {
        Tag::Double(d) => Some(*d),
        Tag::Float(f) => Some(f64::from(*f)),
        Tag::Int(i) => Some(f64::from(*i)),
        Tag::Long(l) => Some(*l as f64),
        Tag::Short(s) => Some(f64::from(*s)),
        Tag::Byte(b) => Some(f64::from(*b)),
        _ => None,
    }
}

#[inline]
fn get_f32(t: &Tag, k: &str, default: f32) -> f32 {
    t.get(k).and_then(tag_f32).unwrap_or(default)
}

#[inline]
fn ensure_ns(s: &str) -> String {
    if s.contains(':') {
        s.to_string()
    } else {
        format!("minecraft:{s}")
    }
}

fn block_matches_holder_set(tag: &Tag, block_name: &str) -> bool {
    let full = ensure_ns(block_name);
    let regs = &rine_data::get().registries;
    match tag {
        Tag::String(s) => {
            if let Some(tag_id) = s.strip_prefix('#') {
                regs.tag("minecraft:block", tag_id)
                    .is_some_and(|list| list.iter().any(|n| n == &full || n == block_name))
            } else {
                ensure_ns(s) == full
            }
        }
        Tag::List(items) => items
            .iter()
            .any(|it| it.as_str().is_some_and(|s| ensure_ns(s) == full)),
        _ => false,
    }
}

// ------------------------------------------------------------------ Tool

/// Single rule inside `minecraft:tool` (`Tool.Rule`).
#[derive(Clone, Debug, PartialEq)]
pub struct ToolRuleSpec {
    pub blocks: Tag,
    pub speed: Option<f32>,
    pub correct_for_drops: Option<bool>,
}

/// `minecraft:tool` (`Tool`).
#[derive(Clone, Debug, PartialEq)]
pub struct ToolSpec {
    pub rules: Vec<ToolRuleSpec>,
    pub default_mining_speed: f32,
    pub damage_per_block: i32,
    pub can_destroy_blocks_in_creative: bool,
}

impl ToolSpec {
    /// Vanilla `Tool.getMiningSpeed(BlockState)`.
    pub fn mining_speed_for(&self, block_name: &str) -> f32 {
        for rule in &self.rules {
            if let Some(spd) = rule.speed {
                if block_matches_holder_set(&rule.blocks, block_name) {
                    return spd;
                }
            }
        }
        self.default_mining_speed
    }

    /// Vanilla `Tool.isCorrectForDrops(BlockState)`.
    pub fn is_correct_for_drops(&self, block_name: &str) -> bool {
        for rule in &self.rules {
            if let Some(ok) = rule.correct_for_drops {
                if block_matches_holder_set(&rule.blocks, block_name) {
                    return ok;
                }
            }
        }
        false
    }
}

pub fn tool_override(patch: Option<&ComponentPatch>) -> ComponentOverride<ToolSpec> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().tool;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    let rules = match tag.get("rules") {
        Some(Tag::List(l)) => l
            .iter()
            .take(256)
            .filter_map(|r| {
                let blocks = r.get("blocks")?.clone();
                let speed = r.get("speed").and_then(tag_f32);
                let correct_for_drops = r.get("correct_for_drops").and_then(Tag::as_byte).map(|b| b != 0);
                Some(ToolRuleSpec { blocks, speed, correct_for_drops })
            })
            .collect(),
        _ => Vec::new(),
    };
    ComponentOverride::Custom(ToolSpec {
        rules,
        default_mining_speed: get_f32(tag, "default_mining_speed", 1.0),
        damage_per_block: tag.get_int_or("damage_per_block", 1).max(0),
        can_destroy_blocks_in_creative: tag.get_bool_or("can_destroy_blocks_in_creative", true),
    })
}

// ------------------------------------------------------------------ AttributeModifiers

/// `AttributeModifier.Operation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AttrOperation {
    AddValue = 0,
    AddMultipliedBase = 1,
    AddMultipliedTotal = 2,
}

/// Single entry inside `minecraft:attribute_modifiers` (`ItemAttributeModifiers.Entry`).
#[derive(Clone, Debug, PartialEq)]
pub struct AttributeModifierSpec {
    pub attribute: String,
    pub id: String,
    pub amount: f64,
    pub operation: AttrOperation,
    pub slot: String,
}

impl AttributeModifierSpec {
    /// Returns true if `slot_name` (e.g. `"mainhand"`, `"offhand"`, `"head"`, `"chest"`, `"legs"`, `"feet"`) matches `self.slot`.
    pub fn matches_slot(&self, slot_name: &str) -> bool {
        match self.slot.as_str() {
            "any" => true,
            "hand" => matches!(slot_name, "mainhand" | "offhand"),
            "armor" => matches!(slot_name, "head" | "chest" | "legs" | "feet"),
            other => other == slot_name,
        }
    }
}

pub fn attribute_modifiers_override(patch: Option<&ComponentPatch>) -> ComponentOverride<Vec<AttributeModifierSpec>> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().attribute_modifiers;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    let list = match tag {
        Tag::List(l) => l.as_slice(),
        Tag::Compound(_) => match tag.get("modifiers") {
            Some(Tag::List(l)) => l.as_slice(),
            _ => return ComponentOverride::Default,
        },
        _ => return ComponentOverride::Default,
    };
    let mut out = Vec::with_capacity(list.len().min(256));
    for e in list.iter().take(256) {
        let Some(attr) = e.get_str("type") else { continue };
        let Some(id) = e.get_str("id") else { continue };
        let amount = e.get("amount").and_then(tag_f64).unwrap_or(0.0);
        let operation = match e.get_str("operation").unwrap_or("add_value") {
            "add_multiplied_base" => AttrOperation::AddMultipliedBase,
            "add_multiplied_total" => AttrOperation::AddMultipliedTotal,
            _ => AttrOperation::AddValue,
        };
        let slot = e.get_str("slot").unwrap_or("any").to_string();
        out.push(AttributeModifierSpec {
            attribute: ensure_ns(attr),
            id: ensure_ns(id),
            amount,
            operation,
            slot,
        });
    }
    ComponentOverride::Custom(out)
}

/// Vanilla `ItemAttributeModifiers.compute(attribute, baseValue, slot)`.
pub fn compute_attribute_modifiers(
    entries: &[AttributeModifierSpec],
    attribute: &str,
    base_value: f64,
    slot_name: &str,
) -> f64 {
    let full_attr = ensure_ns(attribute);
    let mut value = base_value;
    for e in entries {
        if e.matches_slot(slot_name) && e.attribute == full_attr {
            value += match e.operation {
                AttrOperation::AddValue => e.amount,
                AttrOperation::AddMultipliedBase => e.amount * base_value,
                AttrOperation::AddMultipliedTotal => e.amount * value,
            };
        }
    }
    value
}

// ------------------------------------------------------------------ AttackRange / Combat 26.3

/// `minecraft:attack_range` (`AttackRange`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AttackRangeSpec {
    pub min_reach: f32,
    pub max_reach: f32,
    pub min_creative_reach: f32,
    pub max_creative_reach: f32,
    pub hitbox_margin: f32,
    pub mob_factor: f32,
}

impl AttackRangeSpec {
    pub const DEFAULT: Self = Self {
        min_reach: 0.0,
        max_reach: 3.0,
        min_creative_reach: 0.0,
        max_creative_reach: 5.0,
        hitbox_margin: 0.3,
        mob_factor: 1.0,
    };

    #[inline]
    pub fn effective_min(self, creative: bool) -> f32 {
        if creative { self.min_creative_reach } else { self.min_reach }
    }

    #[inline]
    pub fn effective_max(self, creative: bool) -> f32 {
        if creative { self.max_creative_reach } else { self.max_reach }
    }

    #[inline]
    pub fn is_distance_in_range(self, distance: f64, creative: bool, extra_buffer: f64) -> bool {
        let min = f64::from(self.effective_min(creative)) - f64::from(self.hitbox_margin) - extra_buffer;
        let max = f64::from(self.effective_max(creative)) + f64::from(self.hitbox_margin) + extra_buffer;
        distance >= min && distance <= max
    }
}

pub fn attack_range_override(patch: Option<&ComponentPatch>) -> ComponentOverride<AttackRangeSpec> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().attack_range;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    ComponentOverride::Custom(AttackRangeSpec {
        min_reach: get_f32(tag, "min_reach", 0.0).clamp(0.0, 64.0),
        max_reach: get_f32(tag, "max_reach", 3.0).clamp(0.0, 64.0),
        min_creative_reach: get_f32(tag, "min_creative_reach", 0.0).clamp(0.0, 64.0),
        max_creative_reach: get_f32(tag, "max_creative_reach", 5.0).clamp(0.0, 64.0),
        hitbox_margin: get_f32(tag, "hitbox_margin", 0.3).clamp(0.0, 1.0),
        mob_factor: get_f32(tag, "mob_factor", 1.0).clamp(0.0, 2.0),
    })
}

/// `KineticWeapon.Condition`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KineticConditionSpec {
    pub max_duration_ticks: i32,
    pub min_speed: f32,
    pub min_relative_speed: f32,
}

impl KineticConditionSpec {
    /// Vanilla `KineticWeapon.Condition.test`.
    #[inline]
    pub fn test(self, ticks_used: i32, attacker_speed: f64, relative_speed: f64, entity_factor: f64) -> bool {
        ticks_used <= self.max_duration_ticks
            && attacker_speed >= f64::from(self.min_speed) * entity_factor
            && relative_speed >= f64::from(self.min_relative_speed) * entity_factor
    }
}

/// `minecraft:kinetic_weapon` (`KineticWeapon`).
#[derive(Clone, Debug, PartialEq)]
pub struct KineticWeaponSpec {
    pub contact_cooldown_ticks: i32,
    pub delay_ticks: i32,
    pub dismount_conditions: Option<KineticConditionSpec>,
    pub knockback_conditions: Option<KineticConditionSpec>,
    pub damage_conditions: Option<KineticConditionSpec>,
    pub forward_movement: f32,
    pub damage_multiplier: f32,
    pub sound: Option<String>,
    pub hit_sound: Option<String>,
}

fn parse_kinetic_cond(t: Option<&Tag>) -> Option<KineticConditionSpec> {
    let c = t?;
    Some(KineticConditionSpec {
        max_duration_ticks: c.get_int_or("max_duration_ticks", 0).max(0),
        min_speed: get_f32(c, "min_speed", 0.0),
        min_relative_speed: get_f32(c, "min_relative_speed", 0.0),
    })
}

fn sound_str(t: Option<&Tag>) -> Option<String> {
    match t? {
        Tag::String(s) => Some(ensure_ns(s)),
        Tag::Compound(_) => t?.get_str("sound_id").map(ensure_ns),
        _ => None,
    }
}

pub fn kinetic_weapon_override(patch: Option<&ComponentPatch>) -> ComponentOverride<KineticWeaponSpec> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().kinetic_weapon;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    ComponentOverride::Custom(KineticWeaponSpec {
        contact_cooldown_ticks: tag.get_int_or("contact_cooldown_ticks", 10).max(0),
        delay_ticks: tag.get_int_or("delay_ticks", 0).max(0),
        dismount_conditions: parse_kinetic_cond(tag.get("dismount_conditions")),
        knockback_conditions: parse_kinetic_cond(tag.get("knockback_conditions")),
        damage_conditions: parse_kinetic_cond(tag.get("damage_conditions")),
        forward_movement: get_f32(tag, "forward_movement", 0.0),
        damage_multiplier: get_f32(tag, "damage_multiplier", 1.0),
        sound: sound_str(tag.get("sound")),
        hit_sound: sound_str(tag.get("hit_sound")),
    })
}

/// `minecraft:piercing_weapon` (`PiercingWeapon`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PiercingWeaponSpec {
    pub deals_knockback: bool,
    pub dismounts: bool,
    pub sound: Option<String>,
    pub hit_sound: Option<String>,
}

pub fn piercing_weapon_override(patch: Option<&ComponentPatch>) -> ComponentOverride<PiercingWeaponSpec> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().piercing_weapon;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    ComponentOverride::Custom(PiercingWeaponSpec {
        deals_knockback: tag.get_bool_or("deals_knockback", true),
        dismounts: tag.get_bool_or("dismounts", false),
        sound: sound_str(tag.get("sound")),
        hit_sound: sound_str(tag.get("hit_sound")),
    })
}

// ------------------------------------------------------------------ UseEffects / SwingAnimation / Misc

/// `minecraft:use_effects` (`UseEffects`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UseEffectsSpec {
    pub can_sprint: bool,
    pub interact_vibrations: bool,
    pub speed_multiplier: f32,
}

impl UseEffectsSpec {
    pub const DEFAULT: Self = Self {
        can_sprint: false,
        interact_vibrations: true,
        speed_multiplier: 0.2,
    };
}

pub fn use_effects_override(patch: Option<&ComponentPatch>) -> ComponentOverride<UseEffectsSpec> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().use_effects;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    ComponentOverride::Custom(UseEffectsSpec {
        can_sprint: tag.get_bool_or("can_sprint", false),
        interact_vibrations: tag.get_bool_or("interact_vibrations", true),
        speed_multiplier: get_f32(tag, "speed_multiplier", 0.2).clamp(0.0, 1.0),
    })
}

/// `minecraft:attack_animation` / `minecraft:interact_animation` (`SwingAnimation`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwingAnimationSpec {
    pub kind: &'static str,
    pub duration: i32,
}

pub fn swing_animation_override(patch: Option<&ComponentPatch>, attack: bool) -> ComponentOverride<SwingAnimationSpec> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = if attack { ids().attack_animation } else { ids().interact_animation };
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    let kind = match tag.get_str("type").unwrap_or("whack") {
        "none" => "none",
        "stab" => "stab",
        _ => "whack",
    };
    ComponentOverride::Custom(SwingAnimationSpec {
        kind,
        duration: tag.get_int_or("duration", 6).max(0),
    })
}

/// `minecraft:lodestone_tracker` (`LodestoneTracker`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LodestoneTrackerSpec {
    pub target: Option<(String, BlockPos)>,
    pub tracked: bool,
}

pub fn lodestone_tracker_override(patch: Option<&ComponentPatch>) -> ComponentOverride<LodestoneTrackerSpec> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().lodestone_tracker;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    let target = tag.get("target").and_then(|t| {
        let dim = t.get_str("dimension")?.to_string();
        let pos = match t.get("pos")? {
            Tag::IntArray(a) if a.len() == 3 => BlockPos::new(a[0], a[1], a[2]),
            Tag::List(l) if l.len() == 3 => BlockPos::new(l[0].as_int()?, l[1].as_int()?, l[2].as_int()?),
            _ => return None,
        };
        Some((dim, pos))
    });
    ComponentOverride::Custom(LodestoneTrackerSpec {
        target,
        tracked: tag.get_bool_or("tracked", true),
    })
}

/// Checks whether `minecraft:damage_resistant` on `patch` resists `cause`.
pub fn damage_resistant_matches(patch: Option<&ComponentPatch>, cause: &str) -> bool {
    let Some(p) = patch else { return false };
    let cid = ids().damage_resistant;
    if p.is_removed(cid) {
        return false;
    }
    let Some(tag) = p.get_nbt(cid) else { return false };
    let types_tag = match tag {
        Tag::Compound(_) => match tag.get("types") {
            Some(t) => t,
            None => return false,
        },
        other => other,
    };
    let matcher = match types_tag {
        Tag::String(s) => {
            if let Some(rest) = s.strip_prefix('#') {
                DamageTypeMatcher::Tag(ensure_ns(rest))
            } else {
                DamageTypeMatcher::Types(vec![ensure_ns(s)])
            }
        }
        Tag::List(l) => DamageTypeMatcher::Types(
            l.iter()
                .filter_map(|t| t.as_str().map(ensure_ns))
                .collect(),
        ),
        _ => return false,
    };
    matcher.matches(cause)
}

fn nbt_subset_matches(expected: &Tag, actual: &Tag) -> bool {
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

fn partial_component_predicate_matches(pred_key: &str, pred_val: &Tag, actual: &ComponentPatch) -> bool {
    let reg = rine_data::get().registries.reg("minecraft:data_component_type");
    let Some(cid) = reg.id_with_default_ns(pred_key) else {
        return false;
    };
    let Some(actual_nbt) = actual.get_nbt_cow(cid) else {
        return false;
    };
    if let Tag::Compound(fields) = pred_val {
        if fields.is_empty() {
            return true;
        }
    }
    nbt_subset_matches(pred_val, actual_nbt.as_ref())
}

/// Evaluates `minecraft:can_break` (`is_break = true`) or `minecraft:can_place_on` (`is_break = false`)
/// against a block name and optional block-state property lookup (`AdventureModePredicate.test`).
pub fn adventure_predicate_matches(
    patch: Option<&ComponentPatch>,
    is_break: bool,
    block_name: &str,
    prop_of: impl Fn(&str) -> Option<&'static str>,
) -> bool {
    adventure_predicate_matches_full(patch, is_break, block_name, prop_of, None, None)
}

/// Full Vanilla `AdventureModePredicate.test` evaluating `blocks`, `state`, `nbt`, `components`,
/// and `predicates` against block state and optional block-entity NBT / components.
pub fn adventure_predicate_matches_full(
    patch: Option<&ComponentPatch>,
    is_break: bool,
    block_name: &str,
    prop_of: impl Fn(&str) -> Option<&'static str>,
    block_entity_nbt: Option<&Tag>,
    block_entity_components: Option<&ComponentPatch>,
) -> bool {
    let Some(p) = patch else { return false };
    let cid = if is_break { ids().can_break } else { ids().can_place_on };
    if p.is_removed(cid) {
        return false;
    }
    let Some(tag) = p.get_nbt(cid) else { return false };
    let single;
    let preds: &[Tag] = match tag {
        Tag::List(l) => l.as_slice(),
        Tag::Compound(_) => match tag.get("predicates") {
            Some(Tag::List(l)) => l.as_slice(),
            _ => {
                single = [tag.clone()];
                &single
            }
        },
        _ => return false,
    };
    let comp_reg = rine_data::get().registries.reg("minecraft:data_component_type");
    for pred in preds {
        if let Some(blocks) = pred.get("blocks") {
            if !block_matches_holder_set(blocks, block_name) {
                continue;
            }
        }
        if let Some(Tag::Compound(props)) = pred.get("state") {
            let mut state_ok = true;
            for (k, expected) in props {
                let Some(actual) = prop_of(k) else {
                    state_ok = false;
                    break;
                };
                match expected {
                    Tag::String(s) if s == actual => {}
                    Tag::Int(i) if i.to_string() == actual => {}
                    Tag::Byte(b) if (if *b != 0 { "true" } else { "false" }) == actual => {}
                    Tag::Compound(_) => {
                        if let Some(lo) = expected.get_str("min") {
                            if let (Ok(av), Ok(lv)) = (actual.parse::<i32>(), lo.parse::<i32>()) {
                                if av < lv {
                                    state_ok = false;
                                    break;
                                }
                            } else if actual < lo {
                                state_ok = false;
                                break;
                            }
                        }
                        if let Some(hi) = expected.get_str("max") {
                            if let (Ok(av), Ok(hv)) = (actual.parse::<i32>(), hi.parse::<i32>()) {
                                if av > hv {
                                    state_ok = false;
                                    break;
                                }
                            } else if actual > hi {
                                state_ok = false;
                                break;
                            }
                        }
                    }
                    _ => {
                        state_ok = false;
                        break;
                    }
                }
            }
            if !state_ok {
                continue;
            }
        }
        if let Some(expected_nbt) = pred.get("nbt") {
            let Some(actual_nbt) = block_entity_nbt else {
                continue;
            };
            let parsed;
            let expected_ref = match expected_nbt {
                Tag::String(s) => match rine_command::args::snbt::parse_str(s) {
                    Ok(t) => {
                        parsed = t;
                        &parsed
                    }
                    Err(_) => continue,
                },
                other => other,
            };
            if !nbt_subset_matches(expected_ref, actual_nbt) {
                continue;
            }
        }
        if let Some(Tag::Compound(expected_comps)) = pred.get("components") {
            if !expected_comps.is_empty() {
                let Some(actual_comps) = block_entity_components else {
                    continue;
                };
                let all_ok = expected_comps.iter().all(|(k, ev)| {
                    let Some(cid) = comp_reg.id_with_default_ns(k) else { return false };
                    actual_comps.get_nbt_cow(cid).is_some_and(|av| av.as_ref() == ev)
                });
                if !all_ok {
                    continue;
                }
            }
        }
        if let Some(Tag::Compound(partial_preds)) = pred.get("predicates") {
            if !partial_preds.is_empty() {
                let Some(actual_comps) = block_entity_components else {
                    continue;
                };
                let all_ok = partial_preds
                    .iter()
                    .all(|(pk, pv)| partial_component_predicate_matches(pk, pv, actual_comps));
                if !all_ok {
                    continue;
                }
            }
        }
        return true;
    }
    false
}

/// Constant `minecraft:cooking_fuel` override as `(burn_time_ticks, speed_multiplier)`.
pub fn cooking_fuel_override(patch: Option<&ComponentPatch>) -> ComponentOverride<(i32, f32)> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().cooking_fuel;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    let Some(burn) = tag.get("burn_time").and_then(Tag::as_int) else {
        return ComponentOverride::Default;
    };
    let speed = get_f32(tag, "speed_multiplier", 1.0);
    ComponentOverride::Custom((burn.max(0), speed))
}

/// Constant `minecraft:compostable` layers override (`Compostable.layers`).
pub fn compostable_override(patch: Option<&ComponentPatch>) -> ComponentOverride<i32> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().compostable;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    let layers = match tag {
        Tag::Compound(_) => tag.get("layers").and_then(Tag::as_int),
        _ => tag.as_int(),
    };
    match layers {
        Some(v) => ComponentOverride::Custom(v.max(0)),
        None => ComponentOverride::Default,
    }
}

/// Vanilla 26.3 `Compostable(ResolvableInt layers)`: either a constant layer count
/// or a `minecraft:context_int_provider` reference (`compostable/low`, `low_medium`,
/// `medium`, `medium_high`, `always_add_one`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompostableSpec {
    Constant(i32),
    Provider(String),
}

impl CompostableSpec {
    /// Resolves how many layers to add to a composter at `fill_level` (0..7).
    /// `rng_unit` must be in `[0.0, 1.0)`. Matches `ComposterBlock.addLayer` +
    /// `vanilla-data/generated/data/minecraft/context_int_provider/compostable/*.json`.
    pub fn resolve_layers(&self, fill_level: u8, rng_unit: f32) -> i32 {
        match self {
            Self::Constant(n) => (*n).max(0),
            Self::Provider(key) => {
                let short = key.strip_prefix("minecraft:").unwrap_or(key.as_str());
                let chance: u8 = match short {
                    "compostable/always_add_one" => 100,
                    "compostable/medium_high" => 85,
                    "compostable/medium" => 65,
                    "compostable/low_medium" => 50,
                    "compostable/low" => 30,
                    _ => return 0,
                };
                if fill_level == 0 || chance >= 100 || rng_unit * 100.0 < f32::from(chance) {
                    1
                } else {
                    0
                }
            }
        }
    }
}

/// Full `minecraft:compostable` override supporting both constant integers and `ContextIntProvider` keys.
pub fn compostable_spec_override(patch: Option<&ComponentPatch>) -> ComponentOverride<CompostableSpec> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().compostable;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    let val = match tag {
        Tag::Compound(_) => match tag.get("layers") {
            Some(v) => v,
            None => return ComponentOverride::Default,
        },
        other => other,
    };
    match val {
        Tag::String(s) => ComponentOverride::Custom(CompostableSpec::Provider(ensure_ns(s))),
        _ => match val.as_int() {
            Some(v) => ComponentOverride::Custom(CompostableSpec::Constant(v.max(0))),
            None => ComponentOverride::Default,
        },
    }
}

/// `minecraft:block_transformer` override (`DataComponents.BLOCK_TRANSFORMER`).
pub fn block_transformer_override(patch: Option<&ComponentPatch>) -> ComponentOverride<String> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().block_transformer;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    match p.get_nbt(cid) {
        Some(Tag::String(s)) => ComponentOverride::Custom(ensure_ns(s)),
        _ => ComponentOverride::Default,
    }
}

/// Resolves the effective `minecraft:block_transformer` id (`"minecraft:axe"`, `"minecraft:hoe"`,
/// `"minecraft:shovel"`, or custom) for `(item_id, patch)`.
pub fn effective_block_transformer(item_id: u32, patch: Option<&ComponentPatch>) -> Option<String> {
    match block_transformer_override(patch) {
        ComponentOverride::Removed => None,
        ComponentOverride::Custom(s) => Some(s),
        ComponentOverride::Default => {
            let name = rine_data::get().items.get(item_id).map(|i| i.name.as_str())?;
            if name.ends_with("_axe") {
                Some("minecraft:axe".to_string())
            } else if name.ends_with("_hoe") {
                Some("minecraft:hoe".to_string())
            } else if name.ends_with("_shovel") {
                Some("minecraft:shovel".to_string())
            } else {
                None
            }
        }
    }
}

/// `minecraft:damage_type` override (`DataComponents.DAMAGE_TYPE`).
pub fn damage_type_override(patch: Option<&ComponentPatch>) -> ComponentOverride<String> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().damage_type;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    match p.get_nbt(cid) {
        Some(Tag::String(s)) => ComponentOverride::Custom(ensure_ns(s)),
        _ => ComponentOverride::Default,
    }
}

/// Vanilla `ItemStack.getDamageSource`: returns short damage type id override if set
/// (e.g. `"spear"` for vanilla spears or custom `minecraft:damage_type`), or `None` for default attacker damage.
pub fn weapon_damage_type(item_id: u32, patch: Option<&ComponentPatch>) -> Option<String> {
    match damage_type_override(patch) {
        ComponentOverride::Removed => None,
        ComponentOverride::Custom(s) => Some(s.strip_prefix("minecraft:").unwrap_or(&s).to_string()),
        ComponentOverride::Default => {
            let name = rine_data::get().items.get(item_id).map(|i| i.name.as_str())?;
            if name.ends_with("_spear") {
                Some("spear".to_string())
            } else {
                None
            }
        }
    }
}

/// Vanilla `ItemStack.canBeHurtBy` (`DataComponents.DAMAGE_RESISTANT`):
/// returns `true` when the item resists `cause`, respecting custom overrides, removals,
/// and default fire resistance on netherite items (`Item.Properties.fireResistant`).
pub fn stack_resists_damage(item_id: u32, patch: Option<&ComponentPatch>, cause: &str) -> bool {
    if let Some(p) = patch {
        let cid = ids().damage_resistant;
        if p.is_removed(cid) {
            return false;
        }
        if p.get_nbt(cid).is_some() {
            return damage_resistant_matches(Some(p), cause);
        }
    }
    let Some(name) = rine_data::get().items.get(item_id).map(|i| i.name.as_str()) else {
        return false;
    };
    if name == "minecraft:nether_star" {
        return DamageTypeMatcher::Tag("minecraft:is_explosion".to_string()).matches(cause);
    }
    let default_fire_resistant = name.contains("netherite_")
        || matches!(name, "minecraft:ancient_debris" | "minecraft:netherite_block");
    if default_fire_resistant {
        DamageTypeMatcher::Tag("minecraft:is_fire".to_string()).matches(cause)
    } else {
        false
    }
}

/// Vanilla `DataComponents.ADDITIONAL_TRADE_COST` (`0` if absent/removed).
#[inline]
pub fn additional_trade_cost(patch: Option<&ComponentPatch>) -> i32 {
    let Some(p) = patch else { return 0 };
    let cid = ids().additional_trade_cost;
    if p.is_removed(cid) {
        return 0;
    }
    p.get_nbt(cid).and_then(Tag::as_int).unwrap_or(0)
}

/// Vanilla `DataComponents.CONTAINER_LOOT` (`SeededContainerLoot`: `(loot_table, seed)`).
pub fn container_loot_override(patch: Option<&ComponentPatch>) -> Option<(String, i64)> {
    let p = patch?;
    let cid = ids().container_loot;
    if p.is_removed(cid) {
        return None;
    }
    let tag = p.get_nbt(cid)?;
    let table = tag.get_str("loot_table")?;
    let seed = tag.get("seed").and_then(Tag::as_long).unwrap_or(0);
    Some((ensure_ns(table), seed))
}

/// Vanilla `DataComponents.RECIPES` (`List<ResourceKey<Recipe<?>>>`).
pub fn recipes_component(patch: Option<&ComponentPatch>) -> Vec<String> {
    let Some(p) = patch else { return Vec::new() };
    let cid = ids().recipes;
    if p.is_removed(cid) {
        return Vec::new();
    }
    let Some(Tag::List(list)) = p.get_nbt(cid) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(Tag::as_str)
        .map(ensure_ns)
        .collect()
}

/// Reads the currently selected block property name from `minecraft:debug_stick_state`.
pub fn debug_stick_selected_prop(patch: Option<&ComponentPatch>, block_name: &str) -> Option<String> {
    let p = patch?;
    let cid = ids().debug_stick_state;
    if p.is_removed(cid) {
        return None;
    }
    let tag = p.get_nbt(cid)?;
    let full = ensure_ns(block_name);
    tag.get_str(&full)
        .or_else(|| tag.get_str(block_name.strip_prefix("minecraft:").unwrap_or(block_name)))
        .map(str::to_string)
}

/// Returns an updated `minecraft:debug_stick_state` compound tag with `block_name -> prop_name`.
pub fn debug_stick_state_with(patch: Option<&ComponentPatch>, block_name: &str, prop_name: &str) -> Tag {
    let cid = ids().debug_stick_state;
    let mut tag = patch
        .and_then(|p| if p.is_removed(cid) { None } else { p.get_nbt(cid).cloned() })
        .filter(|t| matches!(t, Tag::Compound(_)))
        .unwrap_or_else(Tag::compound);
    tag.put(ensure_ns(block_name).as_str(), Tag::String(prop_name.to_string()));
    tag
}

/// Vanilla `Player.cannotAttackWithItem` check using `minecraft:minimum_attack_charge`
/// (with default `1.0` for 26.3 spears unless overridden/removed).
#[inline]
pub fn cannot_attack_with_stack(
    item_id: u32,
    patch: Option<&ComponentPatch>,
    attack_ticks: i32,
    attack_delay: f32,
    tolerance: i32,
) -> bool {
    let required = match minimum_attack_charge_override(patch) {
        ComponentOverride::Removed => 0.0,
        ComponentOverride::Custom(v) => v,
        ComponentOverride::Default => {
            if rine_data::get().items.get(item_id).is_some_and(|i| i.name.ends_with("_spear")) {
                1.0
            } else {
                0.0
            }
        }
    };
    if required <= 0.0 || attack_delay <= 0.0 {
        return false;
    }
    let optimistic = (attack_ticks + tolerance) as f32 / attack_delay;
    optimistic < required
}

/// Vanilla `LivingEntity.getVisibilityPercent` helmet factor (`DataComponents.MOB_VISIBILITY`
/// plus default 0.5x disguise for matching vanilla mob heads).
pub fn effective_mob_visibility(item_id: u32, patch: Option<&ComponentPatch>, targeting_entity: &str) -> f32 {
    match mob_visibility_override(patch, targeting_entity) {
        ComponentOverride::Removed => 1.0,
        ComponentOverride::Custom(v) => v,
        ComponentOverride::Default => {
            let Some(item_name) = rine_data::get().items.get(item_id).map(|i| i.name.as_str()) else {
                return 1.0;
            };
            let mob = targeting_entity.strip_prefix("minecraft:").unwrap_or(targeting_entity);
            let matches = matches!(
                (item_name, mob),
                ("minecraft:skeleton_skull", "skeleton")
                    | ("minecraft:zombie_head", "zombie")
                    | ("minecraft:piglin_head", "piglin" | "piglin_brute")
                    | ("minecraft:creeper_head", "creeper")
            );
            if matches { 0.5 } else { 1.0 }
        }
    }
}

/// `minecraft:break_sound` override (`Option<String>`).
pub fn break_sound_override(patch: Option<&ComponentPatch>) -> ComponentOverride<String> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().break_sound;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    match sound_str(p.get_nbt(cid)) {
        Some(s) => ComponentOverride::Custom(s),
        None => ComponentOverride::Default,
    }
}

/// Evaluates `minecraft:mob_visibility` (`MobVisibility`: `targeting_entity_types`, `visibility`)
/// for a targeting mob entity name (e.g. `"skeleton"`, `"minecraft:zombie"`).
pub fn mob_visibility_override(patch: Option<&ComponentPatch>, targeting_entity: &str) -> ComponentOverride<f32> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().mob_visibility;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    let Some(types) = tag.get("targeting_entity_types") else { return ComponentOverride::Default };
    let short = targeting_entity.strip_prefix("minecraft:").unwrap_or(targeting_entity);
    let full = ensure_ns(targeting_entity);
    let regs = &rine_data::get().registries;
    let matches = match types {
        Tag::String(s) => {
            if let Some(tag_id) = s.strip_prefix('#') {
                regs.tag("minecraft:entity_type", tag_id)
                    .is_some_and(|list| list.iter().any(|n| n == &full || n == short))
            } else {
                s.strip_prefix("minecraft:").unwrap_or(s) == short
            }
        }
        Tag::List(l) => l.iter().any(|t| {
            matches!(t, Tag::String(s) if s.strip_prefix("minecraft:").unwrap_or(s) == short)
        }),
        _ => false,
    };
    if matches {
        ComponentOverride::Custom(get_f32(tag, "visibility", 1.0).clamp(0.0, 10.0))
    } else {
        ComponentOverride::Custom(1.0)
    }
}

/// `minecraft:minimum_attack_charge` (`DataComponents.MINIMUM_ATTACK_CHARGE`, 0.0..=1.0).
#[inline]
pub fn minimum_attack_charge_override(patch: Option<&ComponentPatch>) -> ComponentOverride<f32> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().minimum_attack_charge;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    match p.get_nbt(cid).and_then(tag_f32) {
        Some(v) => ComponentOverride::Custom(v.clamp(0.0, 1.0)),
        None => ComponentOverride::Default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_attributes_range_and_adventure_evaluators_match_vanilla() {
        rine_data::init();
        let c = ids();
        let mut p = ComponentPatch::default();

        // Tool
        p.set_nbt(
            c.tool,
            Tag::compound()
                .with(
                    "rules",
                    Tag::List(vec![Tag::compound()
                        .with("blocks", Tag::String("#minecraft:mineable/pickaxe".into()))
                        .with("speed", Tag::Float(8.0))
                        .with("correct_for_drops", Tag::bool(true))]),
                )
                .with("default_mining_speed", Tag::Float(1.5))
                .with("damage_per_block", Tag::Int(2)),
        );
        let ComponentOverride::Custom(tool) = tool_override(Some(&p)) else { panic!("tool") };
        assert_eq!(tool.mining_speed_for("minecraft:stone"), 8.0);
        assert_eq!(tool.mining_speed_for("minecraft:dirt"), 1.5);
        assert!(tool.is_correct_for_drops("minecraft:stone"));
        assert!(!tool.is_correct_for_drops("minecraft:dirt"));
        assert_eq!(tool.damage_per_block, 2);

        // Attribute modifiers
        p.set_nbt(
            c.attribute_modifiers,
            Tag::List(vec![
                Tag::compound()
                    .with("type", Tag::String("minecraft:attack_damage".into()))
                    .with("id", Tag::String("minecraft:base".into()))
                    .with("amount", Tag::Double(6.0))
                    .with("operation", Tag::String("add_value".into()))
                    .with("slot", Tag::String("mainhand".into())),
                Tag::compound()
                    .with("type", Tag::String("minecraft:attack_damage".into()))
                    .with("id", Tag::String("custom:mult".into()))
                    .with("amount", Tag::Double(0.5))
                    .with("operation", Tag::String("add_multiplied_base".into()))
                    .with("slot", Tag::String("hand".into())),
            ]),
        );
        let ComponentOverride::Custom(mods) = attribute_modifiers_override(Some(&p)) else { panic!("mods") };
        assert_eq!(compute_attribute_modifiers(&mods, "minecraft:attack_damage", 1.0, "mainhand"), 7.5);
        assert_eq!(compute_attribute_modifiers(&mods, "minecraft:attack_damage", 1.0, "feet"), 1.0);

        // Attack range
        p.set_nbt(
            c.attack_range,
            Tag::compound()
                .with("min_reach", Tag::Float(1.5))
                .with("max_reach", Tag::Float(4.5))
                .with("hitbox_margin", Tag::Float(0.25)),
        );
        let ComponentOverride::Custom(ar) = attack_range_override(Some(&p)) else { panic!("attack_range") };
        assert!(ar.is_distance_in_range(3.0, false, 0.0));
        assert!(!ar.is_distance_in_range(1.0, false, 0.0));
        assert!(!ar.is_distance_in_range(5.0, false, 0.0));

        // Damage resistant
        p.set_nbt(c.damage_resistant, Tag::compound().with("types", Tag::String("#minecraft:is_fire".into())));
        assert!(damage_resistant_matches(Some(&p), "lava"));
        assert!(!damage_resistant_matches(Some(&p), "fall"));

        // Can break / Can place on
        p.set_nbt(
            c.can_break,
            Tag::List(vec![Tag::compound()
                .with("blocks", Tag::String("minecraft:furnace".into()))
                .with("state", Tag::compound().with("lit", Tag::String("true".into())))]),
        );
        assert!(adventure_predicate_matches(Some(&p), true, "minecraft:furnace", |k| (k == "lit").then_some("true")));
        assert!(!adventure_predicate_matches(Some(&p), true, "minecraft:furnace", |k| (k == "lit").then_some("false")));
        assert!(!adventure_predicate_matches(Some(&p), true, "minecraft:stone", |_| None));

        // Nether star resists explosion, NOT fire (Vanilla 26.3 Items.NETHER_STAR)
        let items = &rine_data::get().items;
        let nether_star = items.by_name("nether_star").unwrap().id;
        assert!(stack_resists_damage(nether_star, None, "explosion"));
        assert!(!stack_resists_damage(nether_star, None, "lava"));
        assert!(!stack_resists_damage(nether_star, None, "in_fire"));

        // Piglin head lowers visibility for both piglin and piglin_brute
        let piglin_head = items.by_name("piglin_head").unwrap().id;
        assert_eq!(effective_mob_visibility(piglin_head, None, "minecraft:piglin"), 0.5);
        assert_eq!(effective_mob_visibility(piglin_head, None, "minecraft:piglin_brute"), 0.5);
        assert_eq!(effective_mob_visibility(piglin_head, None, "minecraft:zombie"), 1.0);

        // BlockPredicate nbt, components, and predicates
        let mut p_be = ComponentPatch::default();
        p_be.set_nbt(
            c.can_break,
            Tag::List(vec![Tag::compound()
                .with("blocks", Tag::String("minecraft:chest".into()))
                .with("nbt", Tag::String("{Lock:\"secret\"}".into()))
                .with("components", Tag::compound().with("minecraft:custom_name", Tag::String("Vault".into())))
                .with("predicates", Tag::compound().with("minecraft:custom_data", Tag::compound().with("tier", Tag::Int(2))))]),
        );
        let be_nbt = Tag::compound().with("Lock", Tag::String("secret".into())).with("x", Tag::Int(0));
        let mut be_comps = ComponentPatch::default();
        be_comps.set_nbt(c.custom_name, Tag::String("Vault".into()));
        be_comps.set_nbt(c.custom_data, Tag::compound().with("tier", Tag::Int(2)).with("extra", Tag::Int(9)));
        assert!(!adventure_predicate_matches(Some(&p_be), true, "minecraft:chest", |_| None));
        assert!(adventure_predicate_matches_full(
            Some(&p_be),
            true,
            "minecraft:chest",
            |_| None,
            Some(&be_nbt),
            Some(&be_comps),
        ));
        let wrong_nbt = Tag::compound().with("Lock", Tag::String("other".into()));
        assert!(!adventure_predicate_matches_full(
            Some(&p_be),
            true,
            "minecraft:chest",
            |_| None,
            Some(&wrong_nbt),
            Some(&be_comps),
        ));
    }
}
