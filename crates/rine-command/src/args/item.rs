//! `item_stack` and `item_predicate` (`ItemParser`, `ItemPredicateArgument`,
//! `ComponentPredicateParser`).
//!
//! The predicate grammar is a packrat grammar in Java. It is ported as a
//! hand-written parser with the same alternatives, cuts and error stores
//! in the same order, so the reported error is the one vanilla reports
//! (the error stored at the furthest cursor, first one wins).
//!
//! Transient components (`creative_slot_lock`, `additional_trade_cost`,
//! `map_post_processing`) are rejected per `DataComponents.java`, and
//! component / sub-predicate values are validated against their Vanilla 26.3
//! codecs (`arguments.item.component.malformed` / `arguments.item.predicate.malformed`).

use super::block::{parse_id, read_identifier};
use super::ParseEnv;
use crate::error::{lit, CmdError, CmdResult};
use crate::reader::Reader;
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;

/// `count` is a pseudo component and predicate (not in the registries).
const COUNT: &str = "minecraft:count";

/// Components registered in `DataComponents.java` without `.persistent(...)` (`isTransient() == true`).
const TRANSIENT_COMPONENTS: [&str; 3] = [
    "minecraft:creative_slot_lock",
    "minecraft:additional_trade_cost",
    "minecraft:map_post_processing",
];

const DYE_COLORS: [&str; 16] = [
    "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray", "light_gray", "cyan", "purple", "blue", "brown", "green", "red",
    "black",
];

const RARITIES: [&str; 4] = ["common", "uncommon", "rare", "epic"];

#[inline]
fn is_transient_component(id: &str) -> bool {
    TRANSIENT_COMPONENTS.contains(&id)
}

#[inline]
fn tag_as_i64(t: &Tag) -> Option<i64> {
    match t {
        Tag::Byte(v) => Some(*v as i64),
        Tag::Short(v) => Some(*v as i64),
        Tag::Int(v) => Some(*v as i64),
        Tag::Long(v) => Some(*v),
        _ => None,
    }
}

#[inline]
fn tag_as_f64(t: &Tag) -> Option<f64> {
    match t {
        Tag::Byte(v) => Some(*v as f64),
        Tag::Short(v) => Some(*v as f64),
        Tag::Int(v) => Some(*v as f64),
        Tag::Long(v) => Some(*v as f64),
        Tag::Float(v) => Some(*v as f64),
        Tag::Double(v) => Some(*v),
        _ => None,
    }
}

#[inline]
fn tag_as_bool(t: &Tag) -> Option<bool> {
    match t {
        Tag::Byte(v) => Some(*v != 0),
        Tag::Short(v) => Some(*v != 0),
        Tag::Int(v) => Some(*v != 0),
        Tag::Long(v) => Some(*v != 0),
        _ => None,
    }
}

#[inline]
fn field<'a>(fields: &'a [(String, Tag)], key: &str) -> Option<&'a Tag> {
    fields.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn validate_int_bounds(t: &Tag) -> Result<(), String> {
    if tag_as_i64(t).is_some() {
        return Ok(());
    }
    let Tag::Compound(f) = t else {
        return Err("Expected integer or min/max bounds".into());
    };
    let min = match field(f, "min") {
        Some(v) => Some(tag_as_i64(v).ok_or_else(|| "'min' is not an integer".to_string())?),
        None => None,
    };
    let max = match field(f, "max") {
        Some(v) => Some(tag_as_i64(v).ok_or_else(|| "'max' is not an integer".to_string())?),
        None => None,
    };
    if let (Some(a), Some(b)) = (min, max) {
        if a > b {
            return Err("Bounds min cannot be greater than max".into());
        }
    }
    Ok(())
}

/// Validates a Vanilla 26.3 persistent data component SNBT value against its codec.
pub fn validate_component_value(id: &str, t: &Tag) -> Result<(), String> {
    let short = id.strip_prefix("minecraft:").unwrap_or(id);
    match short {
        "count" => validate_int_bounds(t),
        "max_stack_size" => match tag_as_i64(t) {
            Some(v) if (1..=99).contains(&v) => Ok(()),
            Some(v) => Err(format!("Value {v} outside of range [1, 99]")),
            None => Err("Not a number".into()),
        },
        "max_damage" => match tag_as_i64(t) {
            Some(v) if v >= 1 => Ok(()),
            Some(v) => Err(format!("Value {v} must be positive")),
            None => Err("Not a number".into()),
        },
        "damage" | "repair_cost" => match tag_as_i64(t) {
            Some(v) if v >= 0 => Ok(()),
            Some(v) => Err(format!("Value {v} must be non-negative")),
            None => Err("Not a number".into()),
        },
        "map_id" => match tag_as_i64(t) {
            Some(_) => Ok(()),
            None => Err("Not a number".into()),
        },
        "ominous_bottle_amplifier" => match tag_as_i64(t) {
            Some(v) if (0..=4).contains(&v) => Ok(()),
            Some(v) => Err(format!("Value {v} outside of range [0, 4]")),
            None => Err("Not a number".into()),
        },
        "minimum_attack_charge" => match tag_as_f64(t) {
            Some(v) if v.is_finite() && (0.0..=1.0).contains(&v) => Ok(()),
            Some(v) => Err(format!("Value {v} outside of range [0.0, 1.0]")),
            None => Err("Not a number".into()),
        },
        "potion_duration_scale" => match tag_as_f64(t) {
            Some(v) if v.is_finite() && v >= 0.0 => Ok(()),
            Some(v) => Err(format!("Value {v} must be non-negative")),
            None => Err("Not a number".into()),
        },
        "unbreakable" | "intangible_projectile" | "glider" | "waxed" => match t {
            Tag::Compound(f) if f.is_empty() => Ok(()),
            _ => Err("Expected empty compound {}".into()),
        },
        "enchantment_glint_override" => match tag_as_bool(t) {
            Some(_) => Ok(()),
            None => Err("Not a boolean".into()),
        },
        "custom_name" | "item_name" => super::component::validate_component(t),
        "lore" => match t {
            Tag::List(items) if items.len() <= 256 => items.iter().try_for_each(super::component::validate_component),
            Tag::List(_) => Err("Lore list exceeds maximum size 256".into()),
            _ => Err("Not a list".into()),
        },
        "item_model" | "tooltip_style" | "note_block_sound" => match t {
            Tag::String(s) if parse_id(s).is_some() => Ok(()),
            _ => Err("Not a valid identifier".into()),
        },
        "rarity" => match t {
            Tag::String(s) if RARITIES.contains(&s.as_str()) => Ok(()),
            _ => Err("Invalid rarity".into()),
        },
        "dye"
        | "base_color"
        | "wolf/collar"
        | "cat/collar"
        | "sheep/color"
        | "shulker/color"
        | "cushion/color"
        | "tropical_fish/base_color"
        | "tropical_fish/pattern_color" => match t {
            Tag::String(s) if DYE_COLORS.contains(&s.as_str()) => Ok(()),
            _ => Err("Invalid dye color".into()),
        },
        "dyed_color" => match t {
            Tag::Int(_) => Ok(()),
            Tag::List(l) if l.len() == 3 && l.iter().all(|x| tag_as_f64(x).is_some()) => Ok(()),
            Tag::Compound(f) => match field(f, "rgb") {
                Some(Tag::Int(_)) => Ok(()),
                Some(Tag::List(l)) if l.len() == 3 && l.iter().all(|x| tag_as_f64(x).is_some()) => Ok(()),
                _ => Err("Invalid dyed_color rgb".into()),
            },
            _ => Err("Invalid dyed_color".into()),
        },
        "custom_data" | "bucket_entity_data" => match t {
            Tag::Compound(_) => Ok(()),
            Tag::String(s) => super::snbt::parse_str(s)
                .ok()
                .filter(|v| matches!(v, Tag::Compound(_)))
                .map(|_| ())
                .ok_or_else(|| "Invalid SNBT compound in custom_data".to_string()),
            _ => Err("Not a compound or SNBT string".into()),
        },
        "enchantments" | "stored_enchantments" => {
            let Tag::Compound(entries) = t else {
                return Err("Not a map".into());
            };
            for (k, v) in entries {
                if parse_id(k).is_none() {
                    return Err(format!("Invalid enchantment id '{k}'"));
                }
                match tag_as_i64(v) {
                    Some(lvl) if (1..=255).contains(&lvl) => {}
                    _ => return Err(format!("Invalid enchantment level for '{k}'")),
                }
            }
            Ok(())
        }
        "entity_data" => match t {
            Tag::Compound(f) => match field(f, "id") {
                Some(Tag::String(s)) if parse_id(s).is_some_and(|n| has_entry("minecraft:entity_type", &n)) => Ok(()),
                _ => Err("Missing or invalid entity type 'id'".into()),
            },
            _ => Err("Not a map".into()),
        },
        "block_entity_data" => match t {
            Tag::Compound(f) => match field(f, "id") {
                Some(Tag::String(s)) if parse_id(s).is_some_and(|n| has_entry("minecraft:block_entity_type", &n)) => Ok(()),
                _ => Err("Missing or invalid block entity type 'id'".into()),
            },
            _ => Err("Not a map".into()),
        },
        "food" => {
            let Tag::Compound(f) = t else { return Err("Not a map".into()) };
            if !field(f, "nutrition").and_then(tag_as_i64).is_some_and(|v| v >= 0) {
                return Err("Missing or invalid 'nutrition'".into());
            }
            if !field(f, "saturation").and_then(tag_as_f64).is_some_and(f64::is_finite) {
                return Err("Missing or invalid 'saturation'".into());
            }
            Ok(())
        }
        "enchantable" => {
            let Tag::Compound(f) = t else { return Err("Not a map".into()) };
            if !field(f, "value").and_then(tag_as_i64).is_some_and(|v| v >= 1) {
                return Err("Missing or invalid positive 'value'".into());
            }
            Ok(())
        }
        "use_cooldown" => {
            let Tag::Compound(f) = t else { return Err("Not a map".into()) };
            if !field(f, "seconds").and_then(tag_as_f64).is_some_and(|v| v.is_finite() && v > 0.0) {
                return Err("Missing or invalid positive 'seconds'".into());
            }
            Ok(())
        }
        "damage_resistant" => {
            let Tag::Compound(f) = t else { return Err("Not a map".into()) };
            match field(f, "types") {
                Some(Tag::String(s)) if s.starts_with('#') && parse_id(&s[1..]).is_some() => Ok(()),
                _ => Err("Missing or invalid tag 'types'".into()),
            }
        }
        "tool" => {
            let Tag::Compound(f) = t else { return Err("Not a map".into()) };
            if !matches!(field(f, "rules"), Some(Tag::List(_))) {
                return Err("Missing or invalid 'rules' list".into());
            }
            Ok(())
        }
        "equippable" => {
            let Tag::Compound(f) = t else { return Err("Not a map".into()) };
            match field(f, "slot") {
                Some(Tag::String(s)) if matches!(s.as_str(), "mainhand" | "offhand" | "feet" | "legs" | "chest" | "head" | "body" | "saddle") => Ok(()),
                _ => Err("Missing or invalid equipment 'slot'".into()),
            }
        }
        "trim" => {
            let Tag::Compound(f) = t else { return Err("Not a map".into()) };
            if !matches!(field(f, "material"), Some(Tag::String(_) | Tag::Compound(_))) {
                return Err("Missing 'material'".into());
            }
            if !matches!(field(f, "pattern"), Some(Tag::String(_) | Tag::Compound(_))) {
                return Err("Missing 'pattern'".into());
            }
            Ok(())
        }
        "attribute_modifiers" => match t {
            Tag::List(items) => {
                for item in items {
                    let Tag::Compound(f) = item else { return Err("Attribute modifier entry is not a map".into()) };
                    if !matches!(field(f, "type"), Some(Tag::String(_)))
                        || !matches!(field(f, "id"), Some(Tag::String(_)))
                        || field(f, "amount").and_then(tag_as_f64).is_none()
                        || !matches!(field(f, "operation"), Some(Tag::String(_)))
                    {
                        return Err("Malformed attribute modifier entry".into());
                    }
                }
                Ok(())
            }
            _ => Err("Not a list".into()),
        },
        "potion_contents" => match t {
            Tag::String(s) if parse_id(s).is_some() => Ok(()),
            Tag::Compound(_) => Ok(()),
            _ => Err("Not a potion id or compound".into()),
        },
        "firework_explosion" => {
            let Tag::Compound(f) = t else { return Err("Not a map".into()) };
            match field(f, "shape") {
                Some(Tag::String(s)) if matches!(s.as_str(), "small_ball" | "large_ball" | "star" | "creeper" | "burst") => Ok(()),
                _ => Err("Missing or invalid firework 'shape'".into()),
            }
        }
        "container" | "bundle_contents" | "charged_projectiles" | "suspicious_stew_effects" | "banner_patterns" | "pot_decorations" | "bees"
        | "recipes" => match t {
            Tag::List(_) => Ok(()),
            _ => Err("Not a list".into()),
        },
        "profile" | "instrument" | "jukebox_playable" | "break_sound" | "damage_type" | "provides_trim_material" | "provides_pottery_pattern"
        | "block_transformer" => match t {
            Tag::String(s) if parse_id(s).is_some() || short == "profile" => Ok(()),
            Tag::Compound(_) => Ok(()),
            _ => Err("Expected identifier or compound".into()),
        },
        "provides_banner_patterns" => match t {
            Tag::String(_) | Tag::List(_) => Ok(()),
            _ => Err("Expected tag, id, or list".into()),
        },
        "can_place_on" | "can_break" => match t {
            Tag::Compound(_) | Tag::List(_) => Ok(()),
            _ => Err("Expected block predicate or list".into()),
        },
        "weapon"
        | "attack_range"
        | "custom_model_data"
        | "tooltip_display"
        | "use_effects"
        | "consumable"
        | "use_remainder"
        | "repairable"
        | "death_protection"
        | "blocks_attacks"
        | "piercing_weapon"
        | "kinetic_weapon"
        | "attack_animation"
        | "interact_animation"
        | "villager_food"
        | "map_decorations"
        | "writable_book_content"
        | "written_book_content"
        | "debug_stick_state"
        | "lodestone_tracker"
        | "fireworks"
        | "block_state"
        | "sulfur_cube_content"
        | "lock"
        | "container_loot"
        | "compostable"
        | "cooking_fuel"
        | "brewing_fuel"
        | "mob_visibility"
        | "sign_text_front"
        | "sign_text_back" => match t {
            Tag::Compound(_) => Ok(()),
            _ => Err("Not a map".into()),
        },
        // Variant/enum components (fox/variant, wolf/variant, etc.)
        s if s.contains('/') => match t {
            Tag::String(v) if !v.is_empty() => Ok(()),
            _ => Err("Expected variant string".into()),
        },
        _ => Ok(()),
    }
}

/// Validates a `DataComponentPredicate` sub-predicate value (`component~value`).
fn validate_predicate_value(id: &str, t: &Tag) -> Result<(), String> {
    let short = id.strip_prefix("minecraft:").unwrap_or(id);
    if id == COUNT {
        return validate_int_bounds(t);
    }
    if has_entry("minecraft:data_component_predicate_type", id) {
        return match short {
            "damage" => {
                let Tag::Compound(f) = t else { return Err("Not a map".into()) };
                if let Some(d) = field(f, "damage") {
                    validate_int_bounds(d)?;
                }
                if let Some(d) = field(f, "durability") {
                    validate_int_bounds(d)?;
                }
                Ok(())
            }
            "enchantments" | "stored_enchantments" => match t {
                Tag::List(_) => Ok(()),
                _ => Err("Not a list".into()),
            },
            "potion_contents" => match t {
                Tag::String(_) | Tag::List(_) => Ok(()),
                _ => Err("Expected potion id, tag, or list".into()),
            },
            "custom_data" => validate_component_value("minecraft:custom_data", t),
            "villager/variant" => match t {
                Tag::String(_) => Ok(()),
                _ => Err("Expected villager variant id".into()),
            },
            "container"
            | "bundle_contents"
            | "firework_explosion"
            | "fireworks"
            | "writable_book_content"
            | "written_book_content"
            | "attribute_modifiers"
            | "trim"
            | "jukebox_playable" => match t {
                Tag::Compound(_) => Ok(()),
                _ => Err("Not a map".into()),
            },
            _ => Ok(()),
        };
    }
    // Component existence predicate fallback (`createComponentExistencePredicate`): `Unit.CODEC` (`{}`).
    match t {
        Tag::Compound(f) if f.is_empty() => Ok(()),
        _ => Err("Expected empty compound {} for existence predicate".into()),
    }
}

/// `ItemInput`: item id and component patch (`None` = removed with `!`).
#[derive(Debug, Clone, PartialEq)]
pub struct ItemInput {
    pub item: String,
    pub components: Vec<(String, Option<Tag>)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ItemTest {
    /// `component_id` presence or `component_id=value` exact match.
    Component { id: String, value: Option<Tag>, negated: bool },
    /// `predicate_id~value` sub-predicate.
    Predicate { id: String, value: Tag, negated: bool },
    /// `a|b|c` alternatives.
    Any(Vec<ItemTest>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ItemPredicate {
    /// `*`, `#tag`, or an item id.
    pub item: ItemMatch,
    pub tests: Vec<ItemTest>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ItemMatch {
    Any,
    Tag(String),
    Item(String),
}

fn has_entry(registry: &str, id: &str) -> bool {
    rine_data::get().registries.id(registry, id).is_some()
}

fn repeated(id: &str) -> CmdError {
    // Java creates this one without reader context.
    CmdError::new(Text::tr("arguments.item.component.repeated", vec![lit(id)]))
}

pub fn parse_item_stack(r: &mut Reader) -> CmdResult<ItemInput> {
    let start = r.cursor;
    let res = item_stack(r);
    if res.is_err() {
        r.cursor = start;
    }
    res
}

fn item_stack(r: &mut Reader) -> CmdResult<ItemInput> {
    let start = r.cursor;
    let item = read_identifier(r, false)?;
    if !has_entry("minecraft:item", &item) {
        r.cursor = start;
        return Err(CmdError::at(Text::tr("argument.item.id.invalid", vec![lit(&item)]), r));
    }
    let mut components = Vec::new();
    if r.can_read() && r.peek() == '[' {
        read_components(r, &mut components)?;
    }
    Ok(ItemInput { item, components })
}

/// `ItemParser.State.readComponents`.
fn read_components(r: &mut Reader, out: &mut Vec<(String, Option<Tag>)>) -> CmdResult<()> {
    r.expect('[')?;
    let mut seen: Vec<String> = Vec::new();
    while r.can_read() && r.peek() != ']' {
        r.skip_whitespace();
        if r.can_read() && r.peek() == '!' {
            r.skip();
            let id = read_component_type(r)?;
            if seen.contains(&id) {
                return Err(repeated(&id));
            }
            seen.push(id.clone());
            out.push((id, None));
            r.skip_whitespace();
        } else {
            let id = read_component_type(r)?;
            if seen.contains(&id) {
                return Err(repeated(&id));
            }
            seen.push(id.clone());
            r.skip_whitespace();
            r.expect('=')?;
            r.skip_whitespace();
            let val_start = r.cursor;
            let value = super::snbt::parse_tag(r)?;
            if let Err(msg) = validate_component_value(&id, &value) {
                r.cursor = val_start;
                return Err(CmdError::at(Text::tr("arguments.item.component.malformed", vec![lit(&id), lit(&msg)]), r));
            }
            out.push((id, Some(value)));
            r.skip_whitespace();
        }
        if !r.can_read() || r.peek() != ',' {
            break;
        }
        r.skip();
        r.skip_whitespace();
        if !r.can_read() {
            return Err(CmdError::at(Text::key("arguments.item.component.expected"), r));
        }
    }
    r.expect(']')
}

/// `ItemParser.State.readComponentType`: rejects unknown and transient component types.
fn read_component_type(r: &mut Reader) -> CmdResult<String> {
    if !r.can_read() {
        return Err(CmdError::at(Text::key("arguments.item.component.expected"), r));
    }
    let start = r.cursor;
    let id = read_identifier(r, false)?;
    if is_transient_component(&id) || !has_entry("minecraft:data_component_type", &id) {
        r.cursor = start;
        return Err(CmdError::at(Text::tr("arguments.item.component.unknown", vec![lit(&id)]), r));
    }
    Ok(id)
}

// ---------------------------------------------------------------------------
// item_predicate: packrat grammar with the LongestOnly error collector.
// ---------------------------------------------------------------------------

/// `DelayedException` reasons: created at the furthest cursor when the
/// grammar fails, so they only carry the kind of failure.
#[derive(Clone, Copy)]
enum Delayed {
    IdInvalid,
    Literal(char),
}

enum Reason {
    Delayed(Delayed),
    Exact(CmdError),
}

struct Grammar<'a> {
    r: Reader,
    env: &'a ParseEnv,
    /// Furthest cursor with an error, -1 if none.
    last: i64,
    reasons: Vec<Reason>,
}

impl Grammar<'_> {
    fn store(&mut self, cursor: usize, reason: Reason) {
        let c = cursor as i64;
        if c > self.last {
            self.last = c;
            self.reasons.clear();
        }
        if c == self.last {
            self.reasons.push(reason);
        }
    }

    fn mark(&self) -> usize {
        self.r.cursor
    }

    fn restore(&mut self, m: usize) {
        self.r.cursor = m;
    }

    /// `TerminalCharacters`: one character after whitespace.
    fn lit(&mut self, c: char) -> bool {
        self.r.skip_whitespace();
        let cursor = self.r.cursor;
        if self.r.can_read() && self.r.peek() == c {
            self.r.skip();
            return true;
        }
        self.store(cursor, Reason::Delayed(Delayed::Literal(c)));
        false
    }

    /// `ResourceLookupRule`: an identifier that passes `check`.
    fn lookup(&mut self, check: fn(&Reader, &ParseEnv, &str) -> CmdResult<()>) -> Option<String> {
        self.r.skip_whitespace();
        let mark = self.r.cursor;
        self.r.skip_whitespace();
        match read_identifier(&mut self.r, true) {
            Ok(id) => match check(&self.r, self.env, &id) {
                Ok(()) => Some(id),
                Err(e) => {
                    self.store(mark, Reason::Exact(e));
                    None
                }
            },
            Err(_) => {
                self.store(mark, Reason::Delayed(Delayed::IdInvalid));
                None
            }
        }
    }

    /// `TagParseRule`: one SNBT value, failures are stored at its start.
    fn tag(&mut self) -> Option<Tag> {
        self.r.skip_whitespace();
        let mark = self.r.cursor;
        match super::snbt::parse_tag(&mut self.r) {
            Ok(t) => Some(t),
            Err(e) => {
                self.store(mark, Reason::Exact(e));
                None
            }
        }
    }

    /// `top`: `type [ conditions ]` (cut after `[`), or a bare `type`.
    fn top(&mut self) -> Option<ItemPredicate> {
        let m = self.mark();
        if let Some(ty) = self.type_rule() {
            if self.lit('[') {
                // Cut: a failure here does not fall back to the bare type.
                let conds = self.conditions().unwrap_or_default();
                if self.lit(']') {
                    return Some(ItemPredicate { item: ty, tests: conds });
                }
                self.restore(m);
                return None;
            }
        }
        self.restore(m);
        if let Some(ty) = self.type_rule() {
            return Some(ItemPredicate { item: ty, tests: Vec::new() });
        }
        self.restore(m);
        None
    }

    /// `type`: element id, `#tag` (cut), or `*`.
    fn type_rule(&mut self) -> Option<ItemMatch> {
        let m = self.mark();
        if let Some(id) = self.lookup(check_item) {
            return Some(ItemMatch::Item(id));
        }
        self.restore(m);
        if self.lit('#') {
            // Cut: a missing tag does not try `*`.
            if let Some(id) = self.lookup(check_item_tag) {
                return Some(ItemMatch::Tag(id));
            }
            self.restore(m);
            return None;
        }
        self.restore(m);
        if self.lit('*') {
            return Some(ItemMatch::Any);
        }
        self.restore(m);
        None
    }

    /// `conditions`: `alternatives (, conditions)?`.
    fn conditions(&mut self) -> Option<Vec<ItemTest>> {
        let m = self.mark();
        let alts = match self.alternatives() {
            Some(a) => a,
            None => {
                self.restore(m);
                return None;
            }
        };
        let mut out = vec![any_of(alts)];
        let m2 = self.mark();
        if self.lit(',') {
            match self.conditions() {
                Some(rest) => out.extend(rest),
                None => self.restore(m2),
            }
        } else {
            self.restore(m2);
        }
        Some(out)
    }

    /// `alternatives`: `term (| alternatives)?`.
    fn alternatives(&mut self) -> Option<Vec<ItemTest>> {
        let m = self.mark();
        let first = match self.term() {
            Some(t) => t,
            None => {
                self.restore(m);
                return None;
            }
        };
        let mut out = vec![first];
        let m2 = self.mark();
        if self.lit('|') {
            match self.alternatives() {
                Some(rest) => out.extend(rest),
                None => self.restore(m2),
            }
        } else {
            self.restore(m2);
        }
        Some(out)
    }

    /// `term`: `test` or `! test`.
    fn term(&mut self) -> Option<ItemTest> {
        let m = self.mark();
        if let Some(t) = self.test_rule() {
            return Some(t);
        }
        self.restore(m);
        if self.lit('!') {
            if let Some(t) = self.test_rule() {
                return Some(negate(t));
            }
        }
        self.restore(m);
        None
    }

    /// `test`: `component=value` (cut), `predicate~value` (cut), or `component`.
    fn test_rule(&mut self) -> Option<ItemTest> {
        let m = self.mark();
        if let Some(id) = self.lookup(check_component) {
            if self.lit('=') {
                // Cut: a bad value fails the whole test.
                self.r.skip_whitespace();
                let val_start = self.r.cursor;
                return match self.tag() {
                    Some(v) => match validate_component_value(&id, &v) {
                        Ok(()) => Some(ItemTest::Component { id, value: Some(v), negated: false }),
                        Err(msg) => {
                            let err = CmdError::at_cursor(
                                Text::tr("arguments.item.component.malformed", vec![lit(&id), lit(&msg)]),
                                &self.r,
                                val_start,
                            );
                            self.store(self.r.cursor, Reason::Exact(err));
                            self.restore(m);
                            None
                        }
                    },
                    None => {
                        self.restore(m);
                        None
                    }
                };
            }
        }
        self.restore(m);
        if let Some(id) = self.lookup(check_predicate) {
            if self.lit('~') {
                self.r.skip_whitespace();
                let val_start = self.r.cursor;
                return match self.tag() {
                    Some(v) => match validate_predicate_value(&id, &v) {
                        Ok(()) => Some(ItemTest::Predicate { id, value: v, negated: false }),
                        Err(msg) => {
                            let err = CmdError::at_cursor(
                                Text::tr("arguments.item.predicate.malformed", vec![lit(&id), lit(&msg)]),
                                &self.r,
                                val_start,
                            );
                            self.store(self.r.cursor, Reason::Exact(err));
                            self.restore(m);
                            None
                        }
                    },
                    None => {
                        self.restore(m);
                        None
                    }
                };
            }
        }
        self.restore(m);
        if let Some(id) = self.lookup(check_component) {
            return Some(ItemTest::Component { id, value: None, negated: false });
        }
        self.restore(m);
        None
    }

    /// Error vanilla throws: the first stored reason at the furthest cursor.
    fn error(&self) -> CmdError {
        match self.reasons.first() {
            Some(Reason::Exact(e)) => e.clone(),
            Some(Reason::Delayed(d)) => {
                let msg = match d {
                    Delayed::IdInvalid => Text::key("argument.id.invalid"),
                    Delayed::Literal(c) => Text::tr("argument.literal.incorrect", vec![lit(c)]),
                };
                CmdError::at_cursor(msg, &self.r, self.last.max(0) as usize)
            }
            None => CmdError::at(Text::key("command.failed"), &self.r),
        }
    }
}

fn any_of(mut alts: Vec<ItemTest>) -> ItemTest {
    if alts.len() == 1 {
        alts.pop().expect("one alternative")
    } else {
        ItemTest::Any(alts)
    }
}

fn negate(t: ItemTest) -> ItemTest {
    match t {
        ItemTest::Component { id, value, negated } => ItemTest::Component { id, value, negated: !negated },
        ItemTest::Predicate { id, value, negated } => ItemTest::Predicate { id, value, negated: !negated },
        other => other,
    }
}

fn check_item(r: &Reader, _env: &ParseEnv, id: &str) -> CmdResult<()> {
    if has_entry("minecraft:item", id) {
        Ok(())
    } else {
        Err(CmdError::at(Text::tr("argument.item.id.invalid", vec![lit(id)]), r))
    }
}

fn check_item_tag(r: &Reader, env: &ParseEnv, id: &str) -> CmdResult<()> {
    if env.has_tag("minecraft:item", id) {
        Ok(())
    } else {
        Err(CmdError::at(Text::tr("arguments.item.tag.unknown", vec![lit(id)]), r))
    }
}

fn check_component(r: &Reader, _env: &ParseEnv, id: &str) -> CmdResult<()> {
    if id == COUNT || (!is_transient_component(id) && has_entry("minecraft:data_component_type", id)) {
        Ok(())
    } else {
        Err(CmdError::at(Text::tr("arguments.item.component.unknown", vec![lit(id)]), r))
    }
}

fn check_predicate(r: &Reader, _env: &ParseEnv, id: &str) -> CmdResult<()> {
    if id == COUNT
        || has_entry("minecraft:data_component_predicate_type", id)
        || (!is_transient_component(id) && has_entry("minecraft:data_component_type", id))
    {
        Ok(())
    } else {
        Err(CmdError::at(Text::tr("arguments.item.predicate.unknown", vec![lit(id)]), r))
    }
}

/// `item_predicate`. On failure the reader is reset to the start.
pub fn parse_item_predicate(r: &mut Reader, env: &ParseEnv) -> CmdResult<ItemPredicate> {
    let start = r.cursor;
    let mut g = Grammar { r: r.clone(), env, last: -1, reasons: Vec::new() };
    match g.top() {
        Some(p) => {
            r.cursor = g.r.cursor;
            Ok(p)
        }
        None => {
            r.cursor = start;
            Err(g.error())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::DynamicRegistries;
    use rine_protocol::text::Content;
    use std::sync::Arc;

    /// Translation key and its arguments (literal args are plain texts).
    fn parts(e: &CmdError) -> (String, Vec<String>) {
        match &e.msg.content {
            Content::Translate { key, with, .. } => (key.to_string(), with.iter().map(|t| t.text.clone()).collect()),
            other => panic!("not a translation: {other:?}"),
        }
    }

    fn stack(s: &str) -> CmdResult<(ItemInput, usize)> {
        rine_data::init();
        let mut r = Reader::new(s);
        parse_item_stack(&mut r).map(|v| (v, r.cursor))
    }

    fn pred(s: &str) -> CmdResult<(ItemPredicate, usize)> {
        rine_data::init();
        let mut r = Reader::new(s);
        parse_item_predicate(&mut r, &ParseEnv::new(2)).map(|v| (v, r.cursor))
    }

    fn stack_err(s: &str) -> (String, Vec<String>, usize) {
        let e = stack(s).expect_err(s);
        let (k, a) = parts(&e);
        (k, a, e.cursor)
    }

    fn pred_err(s: &str) -> (String, Vec<String>, usize) {
        let e = pred(s).expect_err(s);
        let (k, a) = parts(&e);
        (k, a, e.cursor)
    }

    fn comp(id: &str, negated: bool) -> ItemTest {
        ItemTest::Component { id: id.to_string(), value: None, negated }
    }

    #[test]
    fn stack_plain_id() {
        let (v, cur) = stack("stone").unwrap();
        assert_eq!(v, ItemInput { item: "minecraft:stone".into(), components: vec![] });
        assert_eq!(cur, 5);
        assert_eq!(stack("minecraft:stick x").unwrap().1, 15);
    }

    #[test]
    fn stack_id_errors() {
        // Identifier.read on an empty read gives `minecraft:`, which is not an item
        assert_eq!(stack_err("Stone"), ("argument.item.id.invalid".into(), vec!["minecraft:".into()], 0));
        assert_eq!(stack_err("minecraft:nope"), ("argument.item.id.invalid".into(), vec!["minecraft:nope".into()], 0));
        // a second colon makes the identifier itself invalid
        assert_eq!(stack_err("a:b:c"), ("argument.id.invalid".into(), vec![], 0));
    }

    #[test]
    fn stack_component_removal() {
        let (v, cur) = stack("stone[!minecraft:damage]").unwrap();
        assert_eq!(v.components, vec![("minecraft:damage".to_string(), None)]);
        assert_eq!(cur, 24);
    }

    #[test]
    fn stack_component_errors() {
        assert_eq!(stack_err("stone["), ("parsing.expected".into(), vec!["]".into()], 6));
        assert_eq!(stack_err("stone[!"), ("arguments.item.component.expected".into(), vec![], 7));
        assert_eq!(stack_err("stone[!minecraft:nope]"), ("arguments.item.component.unknown".into(), vec!["minecraft:nope".into()], 7));
        assert_eq!(stack_err("stone[ ]"), ("arguments.item.component.unknown".into(), vec!["minecraft:".into()], 7));
        let e = stack("stone[!minecraft:damage,!minecraft:damage]").unwrap_err();
        assert_eq!(parts(&e), ("arguments.item.component.repeated".into(), vec!["minecraft:damage".into()]));
        assert!(e.input.is_none());
    }

    #[test]
    fn predicate_forms() {
        let (p, cur) = pred("*").unwrap();
        assert_eq!(p, ItemPredicate { item: ItemMatch::Any, tests: vec![] });
        assert_eq!(cur, 1);

        let (p, cur) = pred("stone").unwrap();
        assert_eq!(p, ItemPredicate { item: ItemMatch::Item("minecraft:stone".into()), tests: vec![] });
        assert_eq!(cur, 5);

        let (p, _) = pred("#minecraft:acacia_logs").unwrap();
        assert_eq!(p.item, ItemMatch::Tag("minecraft:acacia_logs".into()));
    }

    #[test]
    fn predicate_presence_tests() {
        let (p, cur) = pred("stone[minecraft:damage]").unwrap();
        assert_eq!(p.tests, vec![comp("minecraft:damage", false)]);
        assert_eq!(cur, 23);

        let (p, _) = pred("stone[!minecraft:damage]").unwrap();
        assert_eq!(p.tests, vec![comp("minecraft:damage", true)]);

        // pseudo component `count` is always known
        let (p, _) = pred("stone[count]").unwrap();
        assert_eq!(p.tests, vec![comp("minecraft:count", false)]);
    }

    #[test]
    fn predicate_alternatives_and_conditions() {
        let (p, _) = pred("stone[minecraft:damage|minecraft:max_damage]").unwrap();
        assert_eq!(p.tests, vec![ItemTest::Any(vec![comp("minecraft:damage", false), comp("minecraft:max_damage", false)])]);

        let (p, _) = pred("stone[minecraft:damage,!minecraft:max_damage]").unwrap();
        assert_eq!(p.tests, vec![comp("minecraft:damage", false), comp("minecraft:max_damage", true)]);
    }

    #[test]
    fn predicate_errors() {
        // unknown item: the element lookup error, cursor after the id
        assert_eq!(pred_err("nope"), ("argument.item.id.invalid".into(), vec!["minecraft:nope".into()], 4));
        // no identifier after `[`: the first stored error is "Invalid ID" at the cursor
        assert_eq!(pred_err("stone["), ("argument.id.invalid".into(), vec![], 6));
        // unknown component: the first stored error, cursor after the id
        assert_eq!(pred_err("stone[minecraft:nope]"), ("arguments.item.component.unknown".into(), vec!["minecraft:nope".into()], 20));
        assert_eq!(pred_err("#minecraft:nope"), ("arguments.item.tag.unknown".into(), vec!["minecraft:nope".into()], 15));
    }

    #[test]
    fn codec_and_transient_validation() {
        // Transient components rejected as unknown (Vanilla DataComponents.java)
        assert_eq!(
            stack_err("stone[creative_slot_lock={}]"),
            ("arguments.item.component.unknown".into(), vec!["minecraft:creative_slot_lock".into()], 6)
        );
        assert_eq!(
            stack_err("stone[additional_trade_cost=1]"),
            ("arguments.item.component.unknown".into(), vec!["minecraft:additional_trade_cost".into()], 6)
        );
        assert_eq!(
            stack_err("stone[map_post_processing=0]"),
            ("arguments.item.component.unknown".into(), vec!["minecraft:map_post_processing".into()], 6)
        );
        // Codec validation in item_stack
        assert!(stack("stone[damage=5]").is_ok());
        assert_eq!(stack_err("stone[damage=\"not_an_int\"]").0, "arguments.item.component.malformed");
        assert_eq!(stack_err("stone[damage=-1]").0, "arguments.item.component.malformed");
        assert_eq!(stack_err("stone[max_stack_size=100]").0, "arguments.item.component.malformed");
        assert!(stack("stone[max_stack_size=16,unbreakable={}]").is_ok());
        assert_eq!(stack_err("stone[custom_name={selector:\"@z\"}]").0, "arguments.item.component.malformed");
        assert!(stack("stone[custom_name={text:\"Hi\",color:\"gold\"}]").is_ok());
        // Codec validation in item_predicate
        assert!(pred("stone[damage=5]").is_ok());
        assert_eq!(pred_err("stone[damage=\"not_an_int\"]").0, "arguments.item.component.malformed");
        assert!(pred("stone[damage~{damage:{min:1,max:10}}]").is_ok());
        assert_eq!(pred_err("stone[damage~{damage:{min:10,max:1}}]").0, "arguments.item.predicate.malformed");
        assert!(pred("stone[count~{min:1,max:64}]").is_ok());
        assert_eq!(pred_err("stone[creative_slot_lock]").0, "arguments.item.component.unknown");
    }

    #[test]
    fn dynamic_datapack_item_tag_is_accepted() {
        rine_data::init();
        let mut dyn_regs = DynamicRegistries::default();
        dyn_regs.tags.entry("minecraft:item".into()).or_default().insert("custom:special_items".into());
        let env = ParseEnv::new(2).with_dynamic(Arc::new(dyn_regs));

        let mut r = Reader::new("#custom:special_items[count=1]");
        let p = parse_item_predicate(&mut r, &env).unwrap();
        assert_eq!(p.item, ItemMatch::Tag("custom:special_items".into()));
        assert_eq!(p.tests.len(), 1);

        // Without dynamic registries, the custom tag is still rejected.
        let mut r2 = Reader::new("#custom:special_items");
        assert!(parse_item_predicate(&mut r2, &ParseEnv::new(2)).is_err());
    }
}
