//! Extended vanilla 26.3 data component wire codecs (`DataComponentPatch.STREAM_CODEC`).
//!
//! Covers all 4 §1.2 wire codecs (`brewing_fuel`, `enchantable`, `instrument`, `repairable`)
//! and all 46 §1.1 components so all 122 Vanilla 26.3 `DataComponentType` entries round-trip
//! over both wire (`STREAM_CODEC` / `DELIMITED_STREAM_CODEC`) and NBT (`Codec`).

use super::item_behavior::{
    decode_holder_set, decode_sound_holder, encode_holder_set, encode_sound_holder, ensure_ns, get_f32, tag_f32,
};
use super::{ids, ComponentIds, ComponentPatch, ItemTemplate, DEFAULT_NBT_BUDGET, MAX_DEPTH};
use bytes::BytesMut;
use rine_protocol::nbt::{self, Tag};
use rine_protocol::{BlockPos, ProtoError, Reader, Writer};
use uuid::Uuid;

// ------------------------------------------------------------------ canonical tables

/// Canonical sorted fallback order for `minecraft:block_transformer` (`datapack_registries.json`).
const BLOCK_TRANSFORMERS: [&str; 3] = ["minecraft:axe", "minecraft:hoe", "minecraft:shovel"];

/// Canonical sorted fallback order for `minecraft:decorated_pot_pattern` (`DecoratedPotPatterns.java`).
const DECORATED_POT_PATTERNS: [&str; 23] = [
    "minecraft:angler",
    "minecraft:archer",
    "minecraft:arms_up",
    "minecraft:blade",
    "minecraft:brewer",
    "minecraft:burn",
    "minecraft:danger",
    "minecraft:explorer",
    "minecraft:flow",
    "minecraft:friend",
    "minecraft:guster",
    "minecraft:heart",
    "minecraft:heartbreak",
    "minecraft:howl",
    "minecraft:miner",
    "minecraft:mourner",
    "minecraft:plenty",
    "minecraft:prize",
    "minecraft:scrape",
    "minecraft:sheaf",
    "minecraft:shelter",
    "minecraft:skull",
    "minecraft:snort",
];

const SWING_ANIM_TYPES: [&str; 3] = ["none", "whack", "stab"];
const ATTR_OPERATIONS: [&str; 3] = ["add_value", "add_multiplied_base", "add_multiplied_total"];
const EQUIP_SLOT_GROUPS: [&str; 11] = [
    "any", "mainhand", "offhand", "hand", "feet", "legs", "chest", "head", "armor", "body", "saddle",
];

/// Enum-backed mob variant tables (`(wire_id, serialized_name)` matching vanilla `ByIdMap` + `StringRepresentable`).
const AXOLOTL_VARIANTS: &[(i32, &str)] = &[(0, "lucy"), (1, "wild"), (2, "gold"), (3, "cyan"), (4, "blue")];
const FOX_VARIANTS: &[(i32, &str)] = &[(0, "red"), (1, "snow")];
const HORSE_VARIANTS: &[(i32, &str)] = &[
    (0, "white"),
    (1, "creamy"),
    (2, "chestnut"),
    (3, "brown"),
    (4, "black"),
    (5, "gray"),
    (6, "dark_brown"),
];
const LLAMA_VARIANTS: &[(i32, &str)] = &[(0, "creamy"), (1, "white"), (2, "brown"), (3, "gray")];
const MOOSHROOM_VARIANTS: &[(i32, &str)] = &[(0, "red"), (1, "brown")];
const PARROT_VARIANTS: &[(i32, &str)] = &[(0, "red_blue"), (1, "blue"), (2, "green"), (3, "yellow_blue"), (4, "gray")];
const RABBIT_VARIANTS: &[(i32, &str)] = &[
    (0, "brown"),
    (1, "white"),
    (2, "black"),
    (3, "white_splotched"),
    (4, "gold"),
    (5, "salt"),
    (99, "evil"),
];
const SALMON_SIZES: &[(i32, &str)] = &[(0, "small"), (1, "medium"), (2, "large")];
/// `TropicalFish.Pattern`: `packedId = base.id | (index << 8)` (`SMALL = 0`, `LARGE = 1`).
const TROPICAL_FISH_PATTERNS: &[(i32, &str)] = &[
    (0, "kob"),
    (256, "sunstreak"),
    (512, "snooper"),
    (768, "dasher"),
    (1024, "brinely"),
    (1280, "spotty"),
    (1, "flopper"),
    (257, "stripey"),
    (513, "glitter"),
    (769, "blockfish"),
    (1025, "betty"),
    (1281, "clayfish"),
];

#[inline]
fn enum_variant_table(ty: u32, c: &ComponentIds) -> Option<&'static [(i32, &'static str)]> {
    if ty == c.axolotl_variant {
        Some(AXOLOTL_VARIANTS)
    } else if ty == c.fox_variant {
        Some(FOX_VARIANTS)
    } else if ty == c.horse_variant {
        Some(HORSE_VARIANTS)
    } else if ty == c.llama_variant {
        Some(LLAMA_VARIANTS)
    } else if ty == c.mooshroom_variant {
        Some(MOOSHROOM_VARIANTS)
    } else if ty == c.parrot_variant {
        Some(PARROT_VARIANTS)
    } else if ty == c.rabbit_variant {
        Some(RABBIT_VARIANTS)
    } else if ty == c.salmon_size {
        Some(SALMON_SIZES)
    } else if ty == c.tropical_fish_pattern {
        Some(TROPICAL_FISH_PATTERNS)
    } else {
        None
    }
}

/// Returns `(registry_name, optional_fallback_slice)` for all `ByteBufCodecs.holderRegistry` components.
#[inline]
fn holder_registry_info(ty: u32, c: &ComponentIds) -> Option<(&'static str, Option<&'static [&'static str]>)> {
    if ty == c.damage_type {
        Some(("minecraft:damage_type", None))
    } else if ty == c.block_transformer {
        Some(("minecraft:block_transformer", Some(&BLOCK_TRANSFORMERS)))
    } else if ty == c.provides_pottery_pattern {
        Some(("minecraft:decorated_pot_pattern", Some(&DECORATED_POT_PATTERNS)))
    } else if ty == c.villager_variant {
        Some(("minecraft:villager_type", None))
    } else if ty == c.cat_variant {
        Some(("minecraft:cat_variant", None))
    } else if ty == c.cat_sound_variant {
        Some(("minecraft:cat_sound_variant", None))
    } else if ty == c.chicken_variant {
        Some(("minecraft:chicken_variant", None))
    } else if ty == c.chicken_sound_variant {
        Some(("minecraft:chicken_sound_variant", None))
    } else if ty == c.cow_variant {
        Some(("minecraft:cow_variant", None))
    } else if ty == c.cow_sound_variant {
        Some(("minecraft:cow_sound_variant", None))
    } else if ty == c.frog_variant {
        Some(("minecraft:frog_variant", None))
    } else if ty == c.pig_variant {
        Some(("minecraft:pig_variant", None))
    } else if ty == c.pig_sound_variant {
        Some(("minecraft:pig_sound_variant", None))
    } else if ty == c.wolf_variant {
        Some(("minecraft:wolf_variant", None))
    } else if ty == c.wolf_sound_variant {
        Some(("minecraft:wolf_sound_variant", None))
    } else if ty == c.zombie_nautilus_variant {
        Some(("minecraft:zombie_nautilus_variant", None))
    } else {
        None
    }
}

// ------------------------------------------------------------------ shared helpers

/// Encodes `ResolvableInt.STREAM_CODEC` (`Either<Constant(i32), Reference(ResourceKey)>`).
pub(super) fn encode_resolvable_int(b: &mut BytesMut, tag: &Tag) -> bool {
    match tag {
        Tag::String(s) => {
            b.w_bool(false);
            b.w_str(&ensure_ns(s));
            true
        }
        _ => match tag.as_int() {
            Some(v) => {
                b.w_bool(true);
                b.w_i32(v);
                true
            }
            None => false,
        },
    }
}

/// Decodes `ResolvableInt.STREAM_CODEC`.
pub(super) fn decode_resolvable_int(r: &mut Reader) -> Result<Tag, ProtoError> {
    if r.bool()? {
        Ok(Tag::Int(r.i32()?))
    } else {
        Ok(Tag::String(r.string(32767)?.to_string()))
    }
}

/// Encodes `ResolvableFloat.STREAM_CODEC` (`Either<Constant(f32), Reference(ResourceKey)>`).
pub(super) fn encode_resolvable_float(b: &mut BytesMut, tag: &Tag) -> bool {
    match tag {
        Tag::String(s) => {
            b.w_bool(false);
            b.w_str(&ensure_ns(s));
            true
        }
        _ => match tag_f32(tag) {
            Some(v) => {
                b.w_bool(true);
                b.w_f32(v);
                true
            }
            None => false,
        },
    }
}

/// Decodes `ResolvableFloat.STREAM_CODEC`.
pub(super) fn decode_resolvable_float(r: &mut Reader) -> Result<Tag, ProtoError> {
    if r.bool()? {
        Ok(Tag::Float(r.f32()?))
    } else {
        Ok(Tag::String(r.string(32767)?.to_string()))
    }
}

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

fn rgb_from_tag(t: &Tag) -> Option<i32> {
    match t {
        Tag::List(v) if v.len() == 3 => {
            let r = (tag_f32(&v[0])?.clamp(0.0, 1.0) * 255.0).round() as i32;
            let g = (tag_f32(&v[1])?.clamp(0.0, 1.0) * 255.0).round() as i32;
            let b = (tag_f32(&v[2])?.clamp(0.0, 1.0) * 255.0).round() as i32;
            Some((r << 16) | (g << 8) | b)
        }
        _ => t.as_int(),
    }
}

fn uuid_from_tag(t: &Tag) -> Option<Uuid> {
    match t {
        Tag::IntArray(a) if a.len() == 4 => {
            let mut bytes = [0u8; 16];
            bytes[0..4].copy_from_slice(&a[0].to_be_bytes());
            bytes[4..8].copy_from_slice(&a[1].to_be_bytes());
            bytes[8..12].copy_from_slice(&a[2].to_be_bytes());
            bytes[12..16].copy_from_slice(&a[3].to_be_bytes());
            Some(Uuid::from_bytes(bytes))
        }
        Tag::List(l) if l.len() == 4 => {
            let mut bytes = [0u8; 16];
            for (i, elem) in l.iter().enumerate() {
                bytes[i * 4..(i + 1) * 4].copy_from_slice(&elem.as_int()?.to_be_bytes());
            }
            Some(Uuid::from_bytes(bytes))
        }
        Tag::String(s) => Uuid::parse_str(s).ok(),
        _ => None,
    }
}

fn uuid_to_tag(u: Uuid) -> Tag {
    let b = u.as_bytes();
    Tag::IntArray(vec![
        i32::from_be_bytes([b[0], b[1], b[2], b[3]]),
        i32::from_be_bytes([b[4], b[5], b[6], b[7]]),
        i32::from_be_bytes([b[8], b[9], b[10], b[11]]),
        i32::from_be_bytes([b[12], b[13], b[14], b[15]]),
    ])
}

fn encode_holder_registry(b: &mut BytesMut, tag: &Tag, reg_name: &str, fallback: Option<&[&str]>) -> bool {
    let id = match tag {
        Tag::String(s) => {
            if let Some(reg) = rine_data::get().registries.find(reg_name) {
                reg.id_with_default_ns(s)
            } else if let Some(list) = fallback {
                let full = ensure_ns(s);
                list.iter().position(|&e| e == full).map(|i| i as u32)
            } else {
                None
            }
        }
        _ => tag.as_int().and_then(|v| u32::try_from(v).ok()),
    };
    let Some(id) = id else { return false };
    b.w_varint(id as i32);
    true
}

fn decode_holder_registry(r: &mut Reader, reg_name: &str, fallback: Option<&[&str]>) -> Result<Option<Tag>, ProtoError> {
    let raw = r.varint()?;
    if raw < 0 {
        return Err(ProtoError::Invalid("negative holder registry id"));
    }
    let id = raw as u32;
    let name = if let Some(reg) = rine_data::get().registries.find(reg_name) {
        reg.name(id)
    } else if let Some(list) = fallback {
        list.get(id as usize).copied()
    } else {
        None
    };
    Ok(name.map(|n| Tag::String(n.to_string())))
}

// ------------------------------------------------------------------ dispatch

/// Encodes extended vanilla 26.3 data components (`DataComponentPatch.STREAM_CODEC`).
/// Returns `Some(true)` if encoded, `Some(false)` if invalid, `None` if `ty` is not handled here.
#[allow(clippy::too_many_arguments)]
pub(super) fn encode_ext_component(
    b: &mut BytesMut,
    ty: u32,
    tag: &Tag,
    depth: u16,
    budget: u32,
    write_tpl: fn(&mut BytesMut, &ItemTemplate, u16, u32),
    encode_comp: fn(&mut BytesMut, u32, &Tag, u16, u32) -> bool,
) -> Option<bool> {
    let c = ids();
    if let Some(table) = enum_variant_table(ty, c) {
        let id = match tag {
            Tag::String(s) => {
                let short = s.strip_prefix("minecraft:").unwrap_or(s);
                table.iter().find(|(_, n)| *n == short).map(|(id, _)| *id).unwrap_or(table[0].0)
            }
            _ => tag.as_int().unwrap_or(table[0].0),
        };
        b.w_varint(id);
        return Some(true);
    }
    if let Some((reg_name, fallback)) = holder_registry_info(ty, c) {
        return Some(encode_holder_registry(b, tag, reg_name, fallback));
    }
    if ty == c.brewing_fuel {
        return Some(encode_brewing_fuel(b, tag));
    }
    if ty == c.enchantable {
        return Some(encode_enchantable(b, tag));
    }
    if ty == c.instrument {
        return Some(encode_instrument(b, tag));
    }
    if ty == c.repairable {
        return Some(encode_repairable(b, tag));
    }
    if ty == c.attack_animation || ty == c.interact_animation {
        return Some(encode_swing_animation(b, tag));
    }
    if ty == c.use_effects {
        return Some(encode_use_effects(b, tag));
    }
    if ty == c.villager_food {
        return Some(encode_villager_food(b, tag));
    }
    if ty == c.break_sound {
        encode_sound_holder(b, Some(tag), "minecraft:entity.item.break");
        return Some(true);
    }
    if ty == c.compostable {
        return Some(encode_compostable(b, tag));
    }
    if ty == c.cooking_fuel {
        return Some(encode_cooking_fuel(b, tag));
    }
    if ty == c.custom_model_data {
        return Some(encode_custom_model_data(b, tag));
    }
    if ty == c.tooltip_display {
        return Some(encode_tooltip_display(b, tag));
    }
    if ty == c.mob_visibility {
        return Some(encode_mob_visibility(b, tag));
    }
    if ty == c.sulfur_cube_content {
        if depth >= MAX_DEPTH {
            return Some(false);
        }
        let Some(tpl) = ComponentPatch::item_from_nbt(tag, depth.saturating_add(1)) else {
            return Some(false);
        };
        if tpl.wire_size() > budget {
            return Some(false);
        }
        write_tpl(b, &tpl, depth + 1, budget);
        return Some(true);
    }
    if ty == c.damage_resistant {
        return Some(encode_damage_resistant(b, tag));
    }
    if ty == c.attack_range {
        return Some(encode_attack_range(b, tag));
    }
    if ty == c.lodestone_tracker {
        return Some(encode_lodestone_tracker(b, tag));
    }
    if ty == c.piercing_weapon {
        return Some(encode_piercing_weapon(b, tag));
    }
    if ty == c.kinetic_weapon {
        return Some(encode_kinetic_weapon(b, tag));
    }
    if ty == c.tool {
        return Some(encode_tool(b, tag));
    }
    if ty == c.attribute_modifiers {
        return Some(encode_attribute_modifiers(b, tag));
    }
    if ty == c.profile {
        return Some(encode_profile(b, tag));
    }
    if ty == c.can_break || ty == c.can_place_on {
        return Some(encode_adventure_mode_predicate(b, tag, depth, budget, encode_comp));
    }
    None
}

/// Decodes extended vanilla 26.3 data components (`DataComponentPatch.STREAM_CODEC`).
/// Returns `Ok(Some(tag))` if handled, `Ok(None)` if `ty` is not handled here.
pub(super) fn decode_ext_component(
    r: &mut Reader,
    ty: u32,
    depth: u16,
    read_tpl: fn(&mut Reader, u16) -> Result<ItemTemplate, ProtoError>,
    decode_comp: fn(&mut Reader, u32, u16) -> Result<Option<Tag>, ProtoError>,
) -> Result<Option<Tag>, ProtoError> {
    let c = ids();
    if let Some(table) = enum_variant_table(ty, c) {
        let id = r.varint()?;
        let name = table.iter().find(|(vid, _)| *vid == id).map_or(table[0].1, |(_, n)| *n);
        return Ok(Some(Tag::String(name.to_string())));
    }
    if let Some((reg_name, fallback)) = holder_registry_info(ty, c) {
        return decode_holder_registry(r, reg_name, fallback);
    }
    if ty == c.brewing_fuel {
        return decode_brewing_fuel(r);
    }
    if ty == c.enchantable {
        return decode_enchantable(r);
    }
    if ty == c.instrument {
        return decode_instrument(r);
    }
    if ty == c.repairable {
        return decode_repairable(r);
    }
    if ty == c.attack_animation || ty == c.interact_animation {
        return decode_swing_animation(r);
    }
    if ty == c.use_effects {
        return decode_use_effects(r);
    }
    if ty == c.villager_food {
        return decode_villager_food(r);
    }
    if ty == c.break_sound {
        return Ok(Some(decode_sound_holder(r)?));
    }
    if ty == c.compostable {
        return decode_compostable(r);
    }
    if ty == c.cooking_fuel {
        return decode_cooking_fuel(r);
    }
    if ty == c.custom_model_data {
        return decode_custom_model_data(r);
    }
    if ty == c.tooltip_display {
        return decode_tooltip_display(r);
    }
    if ty == c.mob_visibility {
        return decode_mob_visibility(r);
    }
    if ty == c.sulfur_cube_content {
        let tpl = read_tpl(r, depth)?;
        let mut budget = DEFAULT_NBT_BUDGET;
        return Ok(ComponentPatch::item_to_nbt(&tpl, &mut budget));
    }
    if ty == c.damage_resistant {
        return decode_damage_resistant(r);
    }
    if ty == c.attack_range {
        return decode_attack_range(r);
    }
    if ty == c.lodestone_tracker {
        return decode_lodestone_tracker(r);
    }
    if ty == c.piercing_weapon {
        return decode_piercing_weapon(r);
    }
    if ty == c.kinetic_weapon {
        return decode_kinetic_weapon(r);
    }
    if ty == c.tool {
        return decode_tool(r);
    }
    if ty == c.attribute_modifiers {
        return decode_attribute_modifiers(r);
    }
    if ty == c.profile {
        return decode_profile(r);
    }
    if ty == c.can_break || ty == c.can_place_on {
        return decode_adventure_mode_predicate(r, depth, decode_comp);
    }
    Ok(None)
}

// ------------------------------------------------------------------ §1.2 codecs

fn encode_brewing_fuel(b: &mut BytesMut, tag: &Tag) -> bool {
    let (Some(uses), Some(speed)) = (tag.get("uses"), tag.get("speed_multiplier")) else {
        return false;
    };
    encode_resolvable_int(b, uses) && encode_resolvable_float(b, speed)
}

fn decode_brewing_fuel(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let uses = decode_resolvable_int(r)?;
    let speed = decode_resolvable_float(r)?;
    Ok(Some(Tag::compound().with("uses", uses).with("speed_multiplier", speed)))
}

fn encode_enchantable(b: &mut BytesMut, tag: &Tag) -> bool {
    let v = match tag {
        Tag::Compound(_) => tag.get("value").and_then(Tag::as_int),
        _ => tag.as_int(),
    };
    let Some(val) = v else { return false };
    b.w_varint(val.max(1));
    true
}

fn decode_enchantable(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    Ok(Some(Tag::compound().with("value", Tag::Int(r.varint()?))))
}

fn encode_instrument(b: &mut BytesMut, tag: &Tag) -> bool {
    let Some(reg) = rine_data::get().registries.find("minecraft:instrument") else { return false };
    match tag {
        Tag::String(s) => {
            let Some(id) = reg.id_with_default_ns(s) else { return false };
            b.w_varint(id as i32 + 1);
            true
        }
        Tag::Compound(_) => {
            if let Some(inst) = tag.get_str("instrument") {
                if tag.get("sound_event").is_none() {
                    let Some(id) = reg.id_with_default_ns(inst) else { return false };
                    b.w_varint(id as i32 + 1);
                    return true;
                }
            }
            let Some(desc) = tag.get("description") else { return false };
            let use_dur = get_f32(tag, "use_duration", 7.0).max(0.0);
            let range = get_f32(tag, "range", 256.0).max(0.001);
            let dmg = tag.get_int_or("durability_damage", 0).max(0);
            b.w_varint(0);
            encode_sound_holder(b, tag.get("sound_event"), "minecraft:item.goat_horn.sound.0");
            b.w_f32(use_dur);
            b.w_f32(range);
            b.w_varint(dmg);
            desc.write_network(b);
            true
        }
        _ => false,
    }
}

fn decode_instrument(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let raw = r.varint()?;
    if raw == 0 {
        let sound_event = decode_sound_holder(r)?;
        let use_duration = r.f32()?;
        let range = r.f32()?;
        let durability_damage = r.varint()?;
        let description = nbt::read::read_network(r)?.unwrap_or_else(Tag::compound);
        return Ok(Some(
            Tag::compound()
                .with("sound_event", sound_event)
                .with("use_duration", Tag::Float(use_duration))
                .with("range", Tag::Float(range))
                .with("durability_damage", Tag::Int(durability_damage))
                .with("description", description),
        ));
    }
    let reg = rine_data::get().registries.find("minecraft:instrument");
    let Some(name) = reg.and_then(|reg| reg.name((raw - 1) as u32)) else {
        return Ok(None);
    };
    Ok(Some(Tag::String(name.to_string())))
}

fn encode_repairable(b: &mut BytesMut, tag: &Tag) -> bool {
    let items_tag = match tag {
        Tag::Compound(_) => match tag.get("items") {
            Some(t) => t,
            None => return false,
        },
        other @ (Tag::String(_) | Tag::List(_)) => other,
        _ => return false,
    };
    encode_holder_set(b, items_tag, "minecraft:item", false);
    true
}

fn decode_repairable(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let items = decode_holder_set(r, "minecraft:item", false)?;
    Ok(Some(Tag::compound().with("items", items)))
}

// ------------------------------------------------------------------ §1.1 codecs

fn encode_swing_animation(b: &mut BytesMut, tag: &Tag) -> bool {
    let ty_id = match tag.get_str("type") {
        Some(s) => {
            let short = s.strip_prefix("minecraft:").unwrap_or(s);
            SWING_ANIM_TYPES.iter().position(|&n| n == short).unwrap_or(1) as i32
        }
        None => 1, // SwingAnimationType.WHACK
    };
    let duration = tag.get_int_or("duration", 6).max(0);
    b.w_varint(ty_id);
    b.w_varint(duration);
    true
}

fn decode_swing_animation(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let ty_id = r.varint()?;
    let duration = r.varint()?;
    let ty_name = SWING_ANIM_TYPES.get(ty_id as usize).copied().unwrap_or("none");
    Ok(Some(
        Tag::compound()
            .with("type", Tag::String(ty_name.to_string()))
            .with("duration", Tag::Int(duration)),
    ))
}

fn encode_use_effects(b: &mut BytesMut, tag: &Tag) -> bool {
    b.w_bool(tag.get_bool_or("can_sprint", false));
    b.w_bool(tag.get_bool_or("interact_vibrations", true));
    b.w_f32(get_f32(tag, "speed_multiplier", 0.2).clamp(0.0, 1.0));
    true
}

fn decode_use_effects(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let can_sprint = r.bool()?;
    let interact_vibrations = r.bool()?;
    let speed_multiplier = r.f32()?;
    Ok(Some(
        Tag::compound()
            .with("can_sprint", Tag::bool(can_sprint))
            .with("interact_vibrations", Tag::bool(interact_vibrations))
            .with("speed_multiplier", Tag::Float(speed_multiplier)),
    ))
}

fn encode_villager_food(b: &mut BytesMut, tag: &Tag) -> bool {
    let v = match tag {
        Tag::Compound(_) => tag.get("nutrition").and_then(Tag::as_int),
        _ => tag.as_int(),
    };
    let Some(val) = v else { return false };
    b.w_varint(val.max(1));
    true
}

fn decode_villager_food(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    Ok(Some(Tag::compound().with("nutrition", Tag::Int(r.varint()?))))
}

fn encode_compostable(b: &mut BytesMut, tag: &Tag) -> bool {
    let layers = match tag {
        Tag::Compound(_) => match tag.get("layers") {
            Some(t) => t,
            None => return false,
        },
        other => other,
    };
    encode_resolvable_int(b, layers)
}

fn decode_compostable(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let layers = decode_resolvable_int(r)?;
    Ok(Some(Tag::compound().with("layers", layers)))
}

fn encode_cooking_fuel(b: &mut BytesMut, tag: &Tag) -> bool {
    let (Some(burn), Some(speed)) = (tag.get("burn_time"), tag.get("speed_multiplier")) else {
        return false;
    };
    encode_resolvable_int(b, burn) && encode_resolvable_float(b, speed)
}

fn decode_cooking_fuel(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let burn = decode_resolvable_int(r)?;
    let speed = decode_resolvable_float(r)?;
    Ok(Some(Tag::compound().with("burn_time", burn).with("speed_multiplier", speed)))
}

fn encode_custom_model_data(b: &mut BytesMut, tag: &Tag) -> bool {
    let floats = match tag.get("floats") {
        Some(Tag::List(l)) => l.as_slice(),
        _ => &[],
    };
    b.w_varint(floats.len().min(256) as i32);
    for t in floats.iter().take(256) {
        b.w_f32(tag_f32(t).unwrap_or(0.0));
    }
    let flags = match tag.get("flags") {
        Some(Tag::List(l)) => l.as_slice(),
        _ => &[],
    };
    b.w_varint(flags.len().min(256) as i32);
    for t in flags.iter().take(256) {
        b.w_bool(t.as_byte().unwrap_or(0) != 0);
    }
    let strings = match tag.get("strings") {
        Some(Tag::List(l)) => l.as_slice(),
        _ => &[],
    };
    b.w_varint(strings.len().min(256) as i32);
    for t in strings.iter().take(256) {
        b.w_str(t.as_str().unwrap_or(""));
    }
    match tag.get("colors") {
        Some(Tag::IntArray(v)) => {
            b.w_varint(v.len().min(256) as i32);
            for &c in v.iter().take(256) {
                b.w_i32(c);
            }
        }
        Some(Tag::List(l)) => {
            b.w_varint(l.len().min(256) as i32);
            for t in l.iter().take(256) {
                b.w_i32(rgb_from_tag(t).unwrap_or(0));
            }
        }
        _ => b.w_varint(0),
    }
    true
}

fn decode_custom_model_data(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let nf = r.varint()?;
    if !(0..=1024).contains(&nf) {
        return Err(ProtoError::Invalid("custom_model_data floats"));
    }
    let mut floats = Vec::with_capacity(nf as usize);
    for _ in 0..nf {
        floats.push(Tag::Float(r.f32()?));
    }
    let nb = r.varint()?;
    if !(0..=1024).contains(&nb) {
        return Err(ProtoError::Invalid("custom_model_data flags"));
    }
    let mut flags = Vec::with_capacity(nb as usize);
    for _ in 0..nb {
        flags.push(Tag::bool(r.bool()?));
    }
    let ns = r.varint()?;
    if !(0..=1024).contains(&ns) {
        return Err(ProtoError::Invalid("custom_model_data strings"));
    }
    let mut strings = Vec::with_capacity(ns as usize);
    for _ in 0..ns {
        strings.push(Tag::String(r.string(32767)?.to_string()));
    }
    let nc = r.varint()?;
    if !(0..=1024).contains(&nc) {
        return Err(ProtoError::Invalid("custom_model_data colors"));
    }
    let mut colors = Vec::with_capacity(nc as usize);
    for _ in 0..nc {
        colors.push(Tag::Int(r.i32()?));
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
        out.put("colors", Tag::List(colors));
    }
    Ok(Some(out))
}

fn encode_tooltip_display(b: &mut BytesMut, tag: &Tag) -> bool {
    let hide = tag.get_bool_or("hide_tooltip", false);
    b.w_bool(hide);
    let reg = rine_data::get().registries.reg("minecraft:data_component_type");
    let list = match tag.get("hidden_components") {
        Some(Tag::List(l)) => l.as_slice(),
        _ => &[],
    };
    let mut ids_vec = Vec::with_capacity(list.len().min(256));
    for item in list.iter().take(256) {
        if let Some(s) = item.as_str() {
            if let Some(id) = reg.id_with_default_ns(s) {
                ids_vec.push(id as i32);
            }
        }
    }
    b.w_varint(ids_vec.len() as i32);
    for id in ids_vec {
        b.w_varint(id);
    }
    true
}

fn decode_tooltip_display(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let hide = r.bool()?;
    let n = r.varint()?;
    if !(0..=256).contains(&n) {
        return Err(ProtoError::Invalid("tooltip_display hidden_components"));
    }
    let reg = rine_data::get().registries.reg("minecraft:data_component_type");
    let mut hidden = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let id = r.varint()? as u32;
        if let Some(name) = reg.name(id) {
            hidden.push(Tag::String(name.to_string()));
        }
    }
    Ok(Some(
        Tag::compound()
            .with("hide_tooltip", Tag::bool(hide))
            .with("hidden_components", Tag::List(hidden)),
    ))
}

fn encode_mob_visibility(b: &mut BytesMut, tag: &Tag) -> bool {
    let Some(types) = tag.get("targeting_entity_types") else { return false };
    let vis = get_f32(tag, "visibility", 1.0).clamp(0.0, 10.0);
    encode_holder_set(b, types, "minecraft:entity_type", false);
    b.w_f32(vis);
    true
}

fn decode_mob_visibility(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let types = decode_holder_set(r, "minecraft:entity_type", false)?;
    let vis = r.f32()?;
    Ok(Some(
        Tag::compound()
            .with("targeting_entity_types", types)
            .with("visibility", Tag::Float(vis)),
    ))
}

fn encode_damage_resistant(b: &mut BytesMut, tag: &Tag) -> bool {
    let types = match tag {
        Tag::Compound(_) => match tag.get("types") {
            Some(t) => t,
            None => return false,
        },
        other @ (Tag::String(_) | Tag::List(_)) => other,
        _ => return false,
    };
    encode_holder_set(b, types, "minecraft:damage_type", true);
    true
}

fn decode_damage_resistant(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let types = decode_holder_set(r, "minecraft:damage_type", true)?;
    Ok(Some(Tag::compound().with("types", types)))
}

fn encode_attack_range(b: &mut BytesMut, tag: &Tag) -> bool {
    b.w_f32(get_f32(tag, "min_reach", 0.0).clamp(0.0, 64.0));
    b.w_f32(get_f32(tag, "max_reach", 3.0).clamp(0.0, 64.0));
    b.w_f32(get_f32(tag, "min_creative_reach", 0.0).clamp(0.0, 64.0));
    b.w_f32(get_f32(tag, "max_creative_reach", 5.0).clamp(0.0, 64.0));
    b.w_f32(get_f32(tag, "hitbox_margin", 0.3).clamp(0.0, 1.0));
    b.w_f32(get_f32(tag, "mob_factor", 1.0).clamp(0.0, 2.0));
    true
}

fn decode_attack_range(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let min_reach = r.f32()?;
    let max_reach = r.f32()?;
    let min_creative = r.f32()?;
    let max_creative = r.f32()?;
    let margin = r.f32()?;
    let mob_factor = r.f32()?;
    Ok(Some(
        Tag::compound()
            .with("min_reach", Tag::Float(min_reach))
            .with("max_reach", Tag::Float(max_reach))
            .with("min_creative_reach", Tag::Float(min_creative))
            .with("max_creative_reach", Tag::Float(max_creative))
            .with("hitbox_margin", Tag::Float(margin))
            .with("mob_factor", Tag::Float(mob_factor)),
    ))
}

fn encode_lodestone_tracker(b: &mut BytesMut, tag: &Tag) -> bool {
    if let Some(target) = tag.get("target") {
        let Some(dim) = target.get_str("dimension") else { return false };
        let pos = match target.get("pos") {
            Some(Tag::IntArray(a)) if a.len() == 3 => BlockPos::new(a[0], a[1], a[2]),
            Some(Tag::List(l)) if l.len() == 3 => BlockPos::new(
                l[0].as_int().unwrap_or(0),
                l[1].as_int().unwrap_or(0),
                l[2].as_int().unwrap_or(0),
            ),
            _ => return false,
        };
        b.w_bool(true);
        b.w_str(&ensure_ns(dim));
        b.w_pos(pos);
    } else {
        b.w_bool(false);
    }
    b.w_bool(tag.get_bool_or("tracked", true));
    true
}

fn decode_lodestone_tracker(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let mut out = Tag::compound();
    if r.bool()? {
        let dim = r.string(32767)?.to_string();
        let pos = r.block_pos()?;
        out.put(
            "target",
            Tag::compound()
                .with("dimension", Tag::String(dim))
                .with("pos", Tag::IntArray(vec![pos.x, pos.y, pos.z])),
        );
    }
    let tracked = r.bool()?;
    out.put("tracked", Tag::bool(tracked));
    Ok(Some(out))
}

fn encode_piercing_weapon(b: &mut BytesMut, tag: &Tag) -> bool {
    b.w_bool(tag.get_bool_or("deals_knockback", true));
    b.w_bool(tag.get_bool_or("dismounts", false));
    match tag.get("sound") {
        Some(s) => {
            b.w_bool(true);
            encode_sound_holder(b, Some(s), "minecraft:entity.player.attack.sweep");
        }
        None => b.w_bool(false),
    }
    match tag.get("hit_sound") {
        Some(s) => {
            b.w_bool(true);
            encode_sound_holder(b, Some(s), "minecraft:entity.player.attack.strong");
        }
        None => b.w_bool(false),
    }
    true
}

fn decode_piercing_weapon(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let deals_knockback = r.bool()?;
    let dismounts = r.bool()?;
    let mut out = Tag::compound()
        .with("deals_knockback", Tag::bool(deals_knockback))
        .with("dismounts", Tag::bool(dismounts));
    if r.bool()? {
        out.put("sound", decode_sound_holder(r)?);
    }
    if r.bool()? {
        out.put("hit_sound", decode_sound_holder(r)?);
    }
    Ok(Some(out))
}

fn encode_kinetic_condition(b: &mut BytesMut, opt: Option<&Tag>) {
    match opt {
        Some(cond) => {
            b.w_bool(true);
            b.w_varint(cond.get_int_or("max_duration_ticks", 0).max(0));
            b.w_f32(get_f32(cond, "min_speed", 0.0));
            b.w_f32(get_f32(cond, "min_relative_speed", 0.0));
        }
        None => b.w_bool(false),
    }
}

fn decode_kinetic_condition(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    if !r.bool()? {
        return Ok(None);
    }
    let max_dur = r.varint()?;
    let min_spd = r.f32()?;
    let min_rel = r.f32()?;
    Ok(Some(
        Tag::compound()
            .with("max_duration_ticks", Tag::Int(max_dur))
            .with("min_speed", Tag::Float(min_spd))
            .with("min_relative_speed", Tag::Float(min_rel)),
    ))
}

fn encode_kinetic_weapon(b: &mut BytesMut, tag: &Tag) -> bool {
    b.w_varint(tag.get_int_or("contact_cooldown_ticks", 10).max(0));
    b.w_varint(tag.get_int_or("delay_ticks", 0).max(0));
    encode_kinetic_condition(b, tag.get("dismount_conditions"));
    encode_kinetic_condition(b, tag.get("knockback_conditions"));
    encode_kinetic_condition(b, tag.get("damage_conditions"));
    b.w_f32(get_f32(tag, "forward_movement", 0.0));
    b.w_f32(get_f32(tag, "damage_multiplier", 1.0));
    match tag.get("sound") {
        Some(s) => {
            b.w_bool(true);
            encode_sound_holder(b, Some(s), "minecraft:entity.player.attack.sweep");
        }
        None => b.w_bool(false),
    }
    match tag.get("hit_sound") {
        Some(s) => {
            b.w_bool(true);
            encode_sound_holder(b, Some(s), "minecraft:entity.player.attack.strong");
        }
        None => b.w_bool(false),
    }
    true
}

fn decode_kinetic_weapon(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let cooldown = r.varint()?;
    let delay = r.varint()?;
    let dismount = decode_kinetic_condition(r)?;
    let knockback = decode_kinetic_condition(r)?;
    let damage = decode_kinetic_condition(r)?;
    let forward = r.f32()?;
    let mult = r.f32()?;
    let mut out = Tag::compound()
        .with("contact_cooldown_ticks", Tag::Int(cooldown))
        .with("delay_ticks", Tag::Int(delay))
        .with("forward_movement", Tag::Float(forward))
        .with("damage_multiplier", Tag::Float(mult));
    if let Some(c) = dismount {
        out.put("dismount_conditions", c);
    }
    if let Some(c) = knockback {
        out.put("knockback_conditions", c);
    }
    if let Some(c) = damage {
        out.put("damage_conditions", c);
    }
    if r.bool()? {
        out.put("sound", decode_sound_holder(r)?);
    }
    if r.bool()? {
        out.put("hit_sound", decode_sound_holder(r)?);
    }
    Ok(Some(out))
}

fn encode_tool(b: &mut BytesMut, tag: &Tag) -> bool {
    let rules = match tag.get("rules") {
        Some(Tag::List(l)) => l.as_slice(),
        _ => &[],
    };
    b.w_varint(rules.len().min(256) as i32);
    for rule in rules.iter().take(256) {
        if let Some(blocks) = rule.get("blocks") {
            encode_holder_set(b, blocks, "minecraft:block", false);
        } else {
            b.w_varint(1);
        }
        match rule.get("speed").and_then(tag_f32) {
            Some(spd) => {
                b.w_bool(true);
                b.w_f32(spd);
            }
            None => b.w_bool(false),
        }
        match rule.get("correct_for_drops").and_then(Tag::as_byte) {
            Some(v) => {
                b.w_bool(true);
                b.w_bool(v != 0);
            }
            None => b.w_bool(false),
        }
    }
    b.w_f32(get_f32(tag, "default_mining_speed", 1.0));
    b.w_varint(tag.get_int_or("damage_per_block", 1).max(0));
    b.w_bool(tag.get_bool_or("can_destroy_blocks_in_creative", true));
    true
}

fn decode_tool(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let n = r.varint()?;
    if !(0..=256).contains(&n) {
        return Err(ProtoError::Invalid("tool rules count"));
    }
    let mut rules = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let blocks = decode_holder_set(r, "minecraft:block", false)?;
        let mut rule = Tag::compound().with("blocks", blocks);
        if r.bool()? {
            rule.put("speed", Tag::Float(r.f32()?));
        }
        if r.bool()? {
            rule.put("correct_for_drops", Tag::bool(r.bool()?));
        }
        rules.push(rule);
    }
    let default_speed = r.f32()?;
    let damage_per_block = r.varint()?;
    let creative_destroy = r.bool()?;
    Ok(Some(
        Tag::compound()
            .with("rules", Tag::List(rules))
            .with("default_mining_speed", Tag::Float(default_speed))
            .with("damage_per_block", Tag::Int(damage_per_block))
            .with("can_destroy_blocks_in_creative", Tag::bool(creative_destroy)),
    ))
}

fn encode_attribute_modifiers(b: &mut BytesMut, tag: &Tag) -> bool {
    let Some(reg) = rine_data::get().registries.find("minecraft:attribute") else { return false };
    let entries = match tag {
        Tag::List(l) => l.as_slice(),
        Tag::Compound(_) => match tag.get("modifiers") {
            Some(Tag::List(l)) => l.as_slice(),
            _ => return false,
        },
        _ => return false,
    };
    let mut valid = Vec::with_capacity(entries.len().min(256));
    for e in entries.iter().take(256) {
        let Some(attr_str) = e.get_str("type") else { continue };
        let Some(attr_id) = reg.id_with_default_ns(attr_str) else { continue };
        let Some(mod_id) = e.get_str("id") else { continue };
        let amount = e.get("amount").and_then(tag_f64).unwrap_or(0.0);
        let op_str = e.get_str("operation").unwrap_or("add_value");
        let op_id = ATTR_OPERATIONS
            .iter()
            .position(|&n| n == op_str.strip_prefix("minecraft:").unwrap_or(op_str))
            .unwrap_or(0) as i32;
        let slot_str = e.get_str("slot").unwrap_or("any");
        let slot_id = EQUIP_SLOT_GROUPS
            .iter()
            .position(|&n| n == slot_str.strip_prefix("minecraft:").unwrap_or(slot_str))
            .unwrap_or(0) as i32;
        valid.push((attr_id as i32, mod_id, amount, op_id, slot_id, e.get("display")));
    }
    b.w_varint(valid.len() as i32);
    for (attr_id, mod_id, amount, op_id, slot_id, display) in valid {
        b.w_varint(attr_id);
        b.w_str(&ensure_ns(mod_id));
        b.w_f64(amount);
        b.w_varint(op_id);
        b.w_varint(slot_id);
        match display.and_then(|d| d.get_str("type")) {
            Some("hidden") => b.w_varint(1),
            Some("override") => {
                b.w_varint(2);
                let val = display
                    .and_then(|d| d.get("value"))
                    .cloned()
                    .unwrap_or_else(|| Tag::String(String::new()));
                val.write_network(b);
            }
            _ => b.w_varint(0),
        }
    }
    true
}

fn decode_attribute_modifiers(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let n = r.varint()?;
    if !(0..=256).contains(&n) {
        return Err(ProtoError::Invalid("attribute_modifiers count"));
    }
    let reg = rine_data::get().registries.find("minecraft:attribute");
    let mut out = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let attr_id = r.varint()? as u32;
        let mod_id = r.string(32767)?.to_string();
        let amount = r.f64()?;
        let op_id = r.varint()?;
        let slot_id = r.varint()?;
        let disp_ty = r.varint()?;
        let disp = match disp_ty {
            1 => Some(Tag::compound().with("type", Tag::String("hidden".into()))),
            2 => {
                let comp = nbt::read::read_network(r)?.unwrap_or_else(|| Tag::String(String::new()));
                Some(
                    Tag::compound()
                        .with("type", Tag::String("override".into()))
                        .with("value", comp),
                )
            }
            _ => None,
        };
        if let Some(attr_name) = reg.and_then(|rg| rg.name(attr_id)) {
            let op_name = ATTR_OPERATIONS.get(op_id as usize).copied().unwrap_or("add_value");
            let slot_name = EQUIP_SLOT_GROUPS.get(slot_id as usize).copied().unwrap_or("any");
            let mut entry = Tag::compound()
                .with("type", Tag::String(attr_name.to_string()))
                .with("id", Tag::String(mod_id))
                .with("amount", Tag::Double(amount))
                .with("operation", Tag::String(op_name.to_string()))
                .with("slot", Tag::String(slot_name.to_string()));
            if let Some(d) = disp {
                entry.put("display", d);
            }
            out.push(entry);
        }
    }
    Ok(Some(Tag::List(out)))
}

fn encode_profile_properties(b: &mut BytesMut, props_tag: Option<&Tag>) {
    let mut props: Vec<(&str, &str, Option<&str>)> = Vec::new();
    match props_tag {
        Some(Tag::List(list)) => {
            for p in list.iter().take(16) {
                if let (Some(name), Some(value)) = (p.get_str("name"), p.get_str("value")) {
                    props.push((name, value, p.get_str("signature")));
                }
            }
        }
        Some(Tag::Compound(map)) => {
            for (k, v) in map {
                if let Tag::List(vals) = v {
                    for item in vals {
                        if let Some(val) = item.as_str() {
                            if props.len() < 16 {
                                props.push((k.as_str(), val, None));
                            }
                        }
                    }
                }
            }
        }
        _ => {}
    }
    b.w_varint(props.len() as i32);
    for (name, value, sig) in props {
        b.w_str(name);
        b.w_str(value);
        match sig {
            Some(s) => {
                b.w_bool(true);
                b.w_str(s);
            }
            None => b.w_bool(false),
        }
    }
}

fn decode_profile_properties(r: &mut Reader) -> Result<Vec<Tag>, ProtoError> {
    let n = r.varint()?;
    if !(0..=16).contains(&n) {
        return Err(ProtoError::Invalid("profile properties count"));
    }
    let mut out = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let name = r.string(64)?.to_string();
        let value = r.string(32767)?.to_string();
        let mut p = Tag::compound()
            .with("name", Tag::String(name))
            .with("value", Tag::String(value));
        if r.bool()? {
            p.put("signature", Tag::String(r.string(1024)?.to_string()));
        }
        out.push(p);
    }
    Ok(out)
}

fn encode_profile(b: &mut BytesMut, tag: &Tag) -> bool {
    match tag {
        Tag::String(name) => {
            // Partial(Some(name), None, empty) + empty PlayerSkin.Patch
            b.w_bool(false);
            b.w_bool(true);
            b.w_str(name);
            b.w_bool(false);
            b.w_varint(0);
            b.w_bool(false);
            b.w_bool(false);
            b.w_bool(false);
            b.w_bool(false);
            true
        }
        Tag::Compound(_) => {
            let name = tag.get_str("name");
            let id = tag.get("id").and_then(uuid_from_tag);
            if let (Some(u), Some(n)) = (id, name) {
                // Either.left(GameProfile)
                b.w_bool(true);
                b.w_uuid(u);
                b.w_str(n);
                encode_profile_properties(b, tag.get("properties"));
            } else {
                // Either.right(Partial)
                b.w_bool(false);
                match name {
                    Some(n) => {
                        b.w_bool(true);
                        b.w_str(n);
                    }
                    None => b.w_bool(false),
                }
                match id {
                    Some(u) => {
                        b.w_bool(true);
                        b.w_uuid(u);
                    }
                    None => b.w_bool(false),
                }
                encode_profile_properties(b, tag.get("properties"));
            }
            // PlayerSkin.Patch: opt(texture), opt(cape), opt(elytra), opt(model)
            for key in ["texture", "cape", "elytra"] {
                match tag.get_str(key) {
                    Some(tex) => {
                        b.w_bool(true);
                        b.w_str(&ensure_ns(tex));
                    }
                    None => b.w_bool(false),
                }
            }
            match tag.get_str("model") {
                Some(m) => {
                    b.w_bool(true);
                    b.w_bool(m == "slim");
                }
                None => b.w_bool(false),
            }
            true
        }
        _ => false,
    }
}

fn decode_profile(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let mut out = Tag::compound();
    if r.bool()? {
        // Left: GameProfile(id, name, properties)
        let id = r.uuid()?;
        let name = r.string(16)?.to_string();
        let props = decode_profile_properties(r)?;
        out.put("id", uuid_to_tag(id));
        out.put("name", Tag::String(name));
        if !props.is_empty() {
            out.put("properties", Tag::List(props));
        }
    } else {
        // Right: Partial(opt name, opt id, properties)
        if r.bool()? {
            out.put("name", Tag::String(r.string(16)?.to_string()));
        }
        if r.bool()? {
            out.put("id", uuid_to_tag(r.uuid()?));
        }
        let props = decode_profile_properties(r)?;
        if !props.is_empty() {
            out.put("properties", Tag::List(props));
        }
    }
    for key in ["texture", "cape", "elytra"] {
        if r.bool()? {
            out.put(key, Tag::String(r.string(32767)?.to_string()));
        }
    }
    if r.bool()? {
        let slim = r.bool()?;
        out.put("model", Tag::String(if slim { "slim" } else { "wide" }.into()));
    }
    Ok(Some(out))
}

fn encode_adventure_mode_predicate(
    b: &mut BytesMut,
    tag: &Tag,
    depth: u16,
    budget: u32,
    encode_comp: fn(&mut BytesMut, u32, &Tag, u16, u32) -> bool,
) -> bool {
    if depth >= MAX_DEPTH {
        return false;
    }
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
    b.w_varint(preds.len().min(64) as i32);
    for pred in preds.iter().take(64) {
        // 1. Optional<HolderSet<Block>>
        match pred.get("blocks") {
            Some(blks) => {
                b.w_bool(true);
                encode_holder_set(b, blks, "minecraft:block", false);
            }
            None => b.w_bool(false),
        }
        // 2. Optional<StatePropertiesPredicate>
        match pred.get("state") {
            Some(Tag::Compound(props)) => {
                b.w_bool(true);
                b.w_varint(props.len().min(64) as i32);
                for (k, v) in props.iter().take(64) {
                    b.w_str(k);
                    match v {
                        Tag::Compound(_) => {
                            b.w_bool(false);
                            match v.get_str("min") {
                                Some(lo) => {
                                    b.w_bool(true);
                                    b.w_str(lo);
                                }
                                None => b.w_bool(false),
                            }
                            match v.get_str("max") {
                                Some(hi) => {
                                    b.w_bool(true);
                                    b.w_str(hi);
                                }
                                None => b.w_bool(false),
                            }
                        }
                        Tag::String(s) => {
                            b.w_bool(true);
                            b.w_str(s);
                        }
                        Tag::Int(i) => {
                            b.w_bool(true);
                            b.w_str(&i.to_string());
                        }
                        Tag::Byte(v) => {
                            b.w_bool(true);
                            b.w_str(if *v != 0 { "true" } else { "false" });
                        }
                        _ => {
                            b.w_bool(true);
                            b.w_str("");
                        }
                    }
                }
            }
            _ => b.w_bool(false),
        }
        // 3. Optional<NbtPredicate>
        match pred.get("nbt") {
            Some(nbt_tag @ Tag::Compound(_)) => {
                b.w_bool(true);
                nbt_tag.write_network(b);
            }
            _ => b.w_bool(false),
        }
        // 4. DataComponentMatchers: exact + partial
        let comp_reg = rine_data::get().registries.reg("minecraft:data_component_type");
        if let Some(Tag::Compound(exact_map)) = pred.get("components") {
            let mut blobs: Vec<(i32, bytes::Bytes)> = Vec::with_capacity(exact_map.len());
            let mut scratch = BytesMut::new();
            for (k, v) in exact_map {
                let Some(cid) = comp_reg.id_with_default_ns(k) else { continue };
                scratch.clear();
                if encode_comp(&mut scratch, cid, v, depth + 1, budget) {
                    blobs.push((cid as i32, scratch.split().freeze()));
                }
            }
            b.w_varint(blobs.len() as i32);
            for (cid, raw) in blobs {
                b.w_varint(cid);
                b.w_slice(&raw);
            }
        } else {
            b.w_varint(0);
        }
        let pred_reg = rine_data::get().registries.find("minecraft:data_component_predicate_type");
        if let Some(Tag::Compound(partial_map)) = pred.get("predicates") {
            let mut entries: Vec<(bool, i32, &Tag)> = Vec::with_capacity(partial_map.len().min(64));
            for (k, v) in partial_map.iter().take(64) {
                if let Some(pid) = pred_reg.and_then(|r| r.id_with_default_ns(k)) {
                    entries.push((true, pid as i32, v));
                } else if let Some(cid) = comp_reg.id_with_default_ns(k) {
                    entries.push((false, cid as i32, v));
                }
            }
            b.w_varint(entries.len() as i32);
            for (is_concrete, id, val) in entries {
                b.w_bool(is_concrete);
                b.w_varint(id);
                if is_concrete {
                    val.write_network(b);
                } else {
                    Tag::compound().write_network(b);
                }
            }
        } else {
            b.w_varint(0);
        }
    }
    true
}

fn decode_adventure_mode_predicate(
    r: &mut Reader,
    depth: u16,
    decode_comp: fn(&mut Reader, u32, u16) -> Result<Option<Tag>, ProtoError>,
) -> Result<Option<Tag>, ProtoError> {
    if depth >= MAX_DEPTH {
        return Err(ProtoError::Invalid("adventure_mode_predicate depth"));
    }
    let n = r.varint()?;
    if !(0..=64).contains(&n) {
        return Err(ProtoError::Invalid("adventure_mode_predicate count"));
    }
    let comp_reg = rine_data::get().registries.reg("minecraft:data_component_type");
    let pred_reg = rine_data::get().registries.find("minecraft:data_component_predicate_type");
    let mut out = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let mut pred = Tag::compound();
        if r.bool()? {
            pred.put("blocks", decode_holder_set(r, "minecraft:block", false)?);
        }
        if r.bool()? {
            let pn = r.varint()?;
            if !(0..=64).contains(&pn) {
                return Err(ProtoError::Invalid("state properties count"));
            }
            let mut props = Vec::with_capacity(pn as usize);
            for _ in 0..pn {
                let k = r.string(32767)?.to_string();
                let val = if r.bool()? {
                    Tag::String(r.string(32767)?.to_string())
                } else {
                    let mut rng = Tag::compound();
                    if r.bool()? {
                        rng.put("min", Tag::String(r.string(32767)?.to_string()));
                    }
                    if r.bool()? {
                        rng.put("max", Tag::String(r.string(32767)?.to_string()));
                    }
                    rng
                };
                props.push((k, val));
            }
            pred.put("state", Tag::Compound(props));
        }
        if r.bool()? {
            if let Some(nbt_tag) = nbt::read::read_network(r)? {
                pred.put("nbt", nbt_tag);
            }
        }
        // DataComponentExactPredicate
        let en = r.varint()?;
        if !(0..=64).contains(&en) {
            return Err(ProtoError::Invalid("exact component predicate count"));
        }
        if en > 0 {
            let mut exact = Vec::with_capacity(en as usize);
            for _ in 0..en {
                let cid = r.varint()? as u32;
                let Some(val) = decode_comp(r, cid, depth + 1)? else {
                    return Err(ProtoError::Invalid("unsupported exact predicate component"));
                };
                if let Some(name) = comp_reg.name(cid) {
                    exact.push((name.to_string(), val));
                }
            }
            pred.put("components", Tag::Compound(exact));
        }
        // DataComponentPredicate map
        let mn = r.varint()?;
        if !(0..=64).contains(&mn) {
            return Err(ProtoError::Invalid("partial component predicate count"));
        }
        if mn > 0 {
            let mut partial = Vec::with_capacity(mn as usize);
            for _ in 0..mn {
                let is_concrete = r.bool()?;
                let id = r.varint()? as u32;
                let val = nbt::read::read_network(r)?.unwrap_or_else(Tag::compound);
                let key = if is_concrete {
                    pred_reg.and_then(|rg| rg.name(id))
                } else {
                    comp_reg.name(id)
                };
                if let Some(name) = key {
                    partial.push((name.to_string(), val));
                }
            }
            pred.put("predicates", Tag::Compound(partial));
        }
        out.push(pred);
    }
    Ok(Some(Tag::List(out)))
}

#[cfg(test)]
mod tests {
    use super::super::wire::{encode_value_for_test, read_delimited_patch, read_patch_inline_for_test, write_patch};
    use super::*;

    fn round_trip_patch(p: &ComponentPatch) -> ComponentPatch {
        let mut buf = BytesMut::new();
        write_patch(&mut buf, 0, Some(p));
        let mut r = Reader::new(&buf);
        let (dmg, dec) = read_patch_inline_for_test(&mut r, 0).expect("inline decode");
        assert_eq!(r.remaining(), 0, "trailing bytes on inline decode");
        assert_eq!(dmg, 0);
        let dec = dec.expect("non-empty inline patch");

        let mut del = BytesMut::new();
        p.encode_delimited_for_test(&mut del, |body, ty, val| encode_value_for_test(body, ty, val, 0));
        let mut dr = Reader::new(&del);
        let (ddmg, ddec) = read_delimited_patch(&mut dr).expect("delimited decode");
        assert_eq!(dr.remaining(), 0, "trailing bytes on delimited decode");
        assert_eq!(ddmg, 0);
        assert_eq!(ddec.expect("non-empty delimited patch"), dec);

        // NBT round-trip on decoded patch
        let nbt = super::super::patch_to_nbt(0, Some(&dec)).expect("nbt encode");
        let (ndmg, nback) = super::super::patch_from_nbt(&nbt);
        assert_eq!(ndmg, 0);
        assert_eq!(nback.expect("nbt decode"), dec);
        dec
    }

    #[test]
    fn brewing_fuel_enchantable_instrument_repairable_wire_round_trip() {
        rine_data::init();
        let c = ids();

        let mut p = ComponentPatch::default();
        p.set_nbt(
            c.brewing_fuel,
            Tag::compound()
                .with("uses", Tag::Int(20))
                .with("speed_multiplier", Tag::Float(1.5)),
        );
        p.set_nbt(c.enchantable, Tag::compound().with("value", Tag::Int(15)));
        p.set_nbt(c.instrument, Tag::String("minecraft:admire_goat_horn".into()));
        p.set_nbt(c.repairable, Tag::compound().with("items", Tag::String("#minecraft:planks".into())));

        let dec = round_trip_patch(&p);
        assert_eq!(dec.get_nbt(c.brewing_fuel).and_then(|t| t.get("uses")), Some(&Tag::Int(20)));
        assert_eq!(dec.get_nbt(c.enchantable).and_then(|t| t.get("value")), Some(&Tag::Int(15)));
        assert_eq!(dec.get_nbt(c.instrument), Some(&Tag::String("minecraft:admire_goat_horn".into())));
        assert_eq!(dec.get_nbt(c.repairable).and_then(|t| t.get_str("items")), Some("#minecraft:planks"));

        let mut p2 = ComponentPatch::default();
        p2.set_nbt(
            c.brewing_fuel,
            Tag::compound()
                .with("uses", Tag::String("minecraft:custom_uses".into()))
                .with("speed_multiplier", Tag::String("minecraft:custom_speed".into())),
        );
        p2.set_nbt(
            c.instrument,
            Tag::compound()
                .with("sound_event", Tag::String("minecraft:item.goat_horn.sound.2".into()))
                .with("use_duration", Tag::Float(7.5))
                .with("range", Tag::Float(200.0))
                .with("durability_damage", Tag::Int(3))
                .with("description", Tag::String("Battle Horn".into())),
        );
        p2.set_nbt(
            c.repairable,
            Tag::compound().with(
                "items",
                Tag::List(vec![
                    Tag::String("minecraft:diamond".into()),
                    Tag::String("minecraft:iron_ingot".into()),
                ]),
            ),
        );
        let dec2 = round_trip_patch(&p2);
        assert_eq!(dec2.get_nbt(c.brewing_fuel).and_then(|t| t.get_str("uses")), Some("minecraft:custom_uses"));
        assert_eq!(dec2.get_nbt(c.instrument).and_then(|t| t.get_str("description")), Some("Battle Horn"));
    }

    #[test]
    fn all_24_missing_structured_components_wire_and_nbt_round_trip() {
        rine_data::init();
        let c = ids();
        let mut p = ComponentPatch::default();

        p.set_nbt(
            c.custom_model_data,
            Tag::compound()
                .with("floats", Tag::List(vec![Tag::Float(1.25), Tag::Float(-3.5)]))
                .with("flags", Tag::List(vec![Tag::bool(true), Tag::bool(false)]))
                .with("strings", Tag::List(vec![Tag::String("variant_a".into())]))
                .with("colors", Tag::List(vec![Tag::Int(0x112233)])),
        );
        p.set_nbt(
            c.tooltip_display,
            Tag::compound()
                .with("hide_tooltip", Tag::bool(false))
                .with(
                    "hidden_components",
                    Tag::List(vec![
                        Tag::String("minecraft:enchantments".into()),
                        Tag::String("minecraft:attribute_modifiers".into()),
                    ]),
                ),
        );
        p.set_nbt(
            c.attack_animation,
            Tag::compound().with("type", Tag::String("stab".into())).with("duration", Tag::Int(8)),
        );
        p.set_nbt(
            c.interact_animation,
            Tag::compound().with("type", Tag::String("none".into())).with("duration", Tag::Int(4)),
        );
        p.set_nbt(
            c.use_effects,
            Tag::compound()
                .with("can_sprint", Tag::bool(true))
                .with("interact_vibrations", Tag::bool(false))
                .with("speed_multiplier", Tag::Float(0.75)),
        );
        p.set_nbt(
            c.mob_visibility,
            Tag::compound()
                .with("targeting_entity_types", Tag::List(vec![Tag::String("minecraft:skeleton".into())]))
                .with("visibility", Tag::Float(0.5)),
        );
        p.set_nbt(c.villager_food, Tag::compound().with("nutrition", Tag::Int(4)));
        p.set_nbt(
            c.sulfur_cube_content,
            Tag::compound()
                .with("id", Tag::String("minecraft:diamond_block".into()))
                .with("count", Tag::Int(1)),
        );
        p.set_nbt(c.provides_pottery_pattern, Tag::String("minecraft:angler".into()));
        p.set_nbt(
            c.attack_range,
            Tag::compound()
                .with("min_reach", Tag::Float(1.0))
                .with("max_reach", Tag::Float(4.5))
                .with("min_creative_reach", Tag::Float(0.5))
                .with("max_creative_reach", Tag::Float(6.0))
                .with("hitbox_margin", Tag::Float(0.25))
                .with("mob_factor", Tag::Float(0.8)),
        );
        p.set_nbt(
            c.attribute_modifiers,
            Tag::List(vec![
                Tag::compound()
                    .with("type", Tag::String("minecraft:attack_damage".into()))
                    .with("id", Tag::String("minecraft:base_attack_damage".into()))
                    .with("amount", Tag::Double(7.5))
                    .with("operation", Tag::String("add_value".into()))
                    .with("slot", Tag::String("mainhand".into())),
                Tag::compound()
                    .with("type", Tag::String("minecraft:movement_speed".into()))
                    .with("id", Tag::String("custom:boots_boost".into()))
                    .with("amount", Tag::Double(0.2))
                    .with("operation", Tag::String("add_multiplied_base".into()))
                    .with("slot", Tag::String("feet".into()))
                    .with("display", Tag::compound().with("type", Tag::String("hidden".into()))),
            ]),
        );
        p.set_nbt(c.block_transformer, Tag::String("minecraft:axe".into()));
        p.set_nbt(c.break_sound, Tag::String("minecraft:item.shield.break".into()));
        p.set_nbt(
            c.can_break,
            Tag::List(vec![Tag::compound()
                .with("blocks", Tag::String("#minecraft:mineable/pickaxe".into()))
                .with(
                    "state",
                    Tag::compound()
                        .with("lit", Tag::String("true".into()))
                        .with("age", Tag::compound().with("min", Tag::String("1".into())).with("max", Tag::String("3".into()))),
                )
                .with("nbt", Tag::compound().with("Custom", Tag::Int(5)))
                .with("components", Tag::compound().with("minecraft:custom_name", Tag::String("Ore".into())))
                .with("predicates", Tag::compound().with("minecraft:damage", Tag::compound()))]),
        );
        p.set_nbt(
            c.can_place_on,
            Tag::List(vec![Tag::compound().with("blocks", Tag::List(vec![Tag::String("minecraft:stone".into())]))]),
        );
        p.set_nbt(c.compostable, Tag::compound().with("layers", Tag::Int(2)));
        p.set_nbt(
            c.cooking_fuel,
            Tag::compound()
                .with("burn_time", Tag::Int(1600))
                .with("speed_multiplier", Tag::Float(1.25)),
        );
        p.set_nbt(
            c.damage_resistant,
            Tag::compound().with("types", Tag::String("#minecraft:is_fire".into())),
        );
        p.set_nbt(c.damage_type, Tag::String("minecraft:player_attack".into()));
        p.set_nbt(
            c.kinetic_weapon,
            Tag::compound()
                .with("contact_cooldown_ticks", Tag::Int(12))
                .with("delay_ticks", Tag::Int(3))
                .with(
                    "dismount_conditions",
                    Tag::compound()
                        .with("max_duration_ticks", Tag::Int(40))
                        .with("min_speed", Tag::Float(5.0))
                        .with("min_relative_speed", Tag::Float(3.0)),
                )
                .with(
                    "damage_conditions",
                    Tag::compound()
                        .with("max_duration_ticks", Tag::Int(60))
                        .with("min_speed", Tag::Float(2.0))
                        .with("min_relative_speed", Tag::Float(1.5)),
                )
                .with("forward_movement", Tag::Float(0.2))
                .with("damage_multiplier", Tag::Float(1.5))
                .with("sound", Tag::String("minecraft:entity.player.attack.sweep".into()))
                .with("hit_sound", Tag::String("minecraft:entity.player.attack.strong".into())),
        );
        p.set_nbt(
            c.lodestone_tracker,
            Tag::compound()
                .with(
                    "target",
                    Tag::compound()
                        .with("dimension", Tag::String("minecraft:the_nether".into()))
                        .with("pos", Tag::IntArray(vec![123, 64, -456])),
                )
                .with("tracked", Tag::bool(true)),
        );
        p.set_nbt(
            c.piercing_weapon,
            Tag::compound()
                .with("deals_knockback", Tag::bool(true))
                .with("dismounts", Tag::bool(true))
                .with("sound", Tag::String("minecraft:entity.player.attack.sweep".into()))
                .with("hit_sound", Tag::String("minecraft:entity.player.attack.crit".into())),
        );
        p.set_nbt(
            c.profile,
            Tag::compound()
                .with("name", Tag::String("Notch".into()))
                .with("id", Tag::IntArray(vec![102759142, 419549730, -1877328258, -1089983747]))
                .with(
                    "properties",
                    Tag::List(vec![Tag::compound()
                        .with("name", Tag::String("textures".into()))
                        .with("value", Tag::String("eyJ0ZXh0dXJlcyI6e319".into()))
                        .with("signature", Tag::String("sig123".into()))]),
                )
                .with("texture", Tag::String("minecraft:entity/player/wide/steve".into()))
                .with("model", Tag::String("slim".into())),
        );
        p.set_nbt(
            c.tool,
            Tag::compound()
                .with(
                    "rules",
                    Tag::List(vec![
                        Tag::compound()
                            .with("blocks", Tag::String("#minecraft:mineable/pickaxe".into()))
                            .with("speed", Tag::Float(8.0))
                            .with("correct_for_drops", Tag::bool(true)),
                        Tag::compound()
                            .with("blocks", Tag::List(vec![Tag::String("minecraft:obsidian".into())]))
                            .with("correct_for_drops", Tag::bool(false)),
                    ]),
                )
                .with("default_mining_speed", Tag::Float(1.5))
                .with("damage_per_block", Tag::Int(2))
                .with("can_destroy_blocks_in_creative", Tag::bool(false)),
        );

        let dec = round_trip_patch(&p);
        assert_eq!(dec.get_nbt(c.provides_pottery_pattern), Some(&Tag::String("minecraft:angler".into())));
        assert_eq!(dec.get_nbt(c.block_transformer), Some(&Tag::String("minecraft:axe".into())));
        assert_eq!(dec.get_nbt(c.damage_type), Some(&Tag::String("minecraft:player_attack".into())));
        assert_eq!(dec.get_nbt(c.break_sound), Some(&Tag::String("minecraft:item.shield.break".into())));
        assert_eq!(dec.get_nbt(c.villager_food).and_then(|t| t.get("nutrition")), Some(&Tag::Int(4)));
        assert_eq!(dec.get_nbt(c.compostable).and_then(|t| t.get("layers")), Some(&Tag::Int(2)));
        assert_eq!(dec.get_nbt(c.cooking_fuel).and_then(|t| t.get("burn_time")), Some(&Tag::Int(1600)));
        assert_eq!(dec.get_nbt(c.attack_animation).and_then(|t| t.get_str("type")), Some("stab"));
        assert_eq!(dec.get_nbt(c.interact_animation).and_then(|t| t.get_str("type")), Some("none"));
        assert_eq!(dec.get_nbt(c.use_effects).and_then(|t| t.get("can_sprint")), Some(&Tag::Byte(1)));
        assert_eq!(dec.get_nbt(c.profile).and_then(|t| t.get_str("name")), Some("Notch"));
        assert_eq!(dec.get_nbt(c.profile).and_then(|t| t.get_str("model")), Some("slim"));
        assert_eq!(
            dec.get_nbt(c.lodestone_tracker)
                .and_then(|t| t.get("target"))
                .and_then(|t| t.get_str("dimension")),
            Some("minecraft:the_nether")
        );
        assert_eq!(dec.get_nbt(c.tool).and_then(|t| t.get("damage_per_block")), Some(&Tag::Int(2)));
        assert_eq!(dec.get_nbt(c.sulfur_cube_content).and_then(|t| t.get_str("id")), Some("minecraft:diamond_block"));
    }

    #[test]
    fn all_22_mob_variant_components_wire_and_nbt_round_trip() {
        rine_data::init();
        let c = ids();
        let mut p = ComponentPatch::default();

        // 9 enum-backed variants (including sparse Rabbit.Variant.EVIL = 99 and packed TropicalFish.Pattern = 513)
        p.set_nbt(c.axolotl_variant, Tag::String("blue".into()));
        p.set_nbt(c.fox_variant, Tag::String("snow".into()));
        p.set_nbt(c.horse_variant, Tag::String("dark_brown".into()));
        p.set_nbt(c.llama_variant, Tag::String("gray".into()));
        p.set_nbt(c.mooshroom_variant, Tag::String("brown".into()));
        p.set_nbt(c.parrot_variant, Tag::String("yellow_blue".into()));
        p.set_nbt(c.rabbit_variant, Tag::String("evil".into()));
        p.set_nbt(c.salmon_size, Tag::String("large".into()));
        p.set_nbt(c.tropical_fish_pattern, Tag::String("glitter".into()));

        // 13 holderRegistry-backed variants (pick first entry of each registry dynamically)
        let regs = &rine_data::get().registries;
        let reg_cases: [(u32, &str); 13] = [
            (c.cat_variant, "minecraft:cat_variant"),
            (c.cat_sound_variant, "minecraft:cat_sound_variant"),
            (c.chicken_variant, "minecraft:chicken_variant"),
            (c.chicken_sound_variant, "minecraft:chicken_sound_variant"),
            (c.cow_variant, "minecraft:cow_variant"),
            (c.cow_sound_variant, "minecraft:cow_sound_variant"),
            (c.frog_variant, "minecraft:frog_variant"),
            (c.pig_variant, "minecraft:pig_variant"),
            (c.pig_sound_variant, "minecraft:pig_sound_variant"),
            (c.villager_variant, "minecraft:villager_type"),
            (c.wolf_variant, "minecraft:wolf_variant"),
            (c.wolf_sound_variant, "minecraft:wolf_sound_variant"),
            (c.zombie_nautilus_variant, "minecraft:zombie_nautilus_variant"),
        ];
        let mut expected_reg: Vec<(u32, String)> = Vec::new();
        for (cid, reg_name) in reg_cases {
            let reg = regs.find(reg_name).unwrap_or_else(|| panic!("missing registry {reg_name}"));
            let idx = if reg.entries.len() > 1 { 1 } else { 0 };
            let entry = reg.name(idx).unwrap().to_string();
            p.set_nbt(cid, Tag::String(entry.clone()));
            expected_reg.push((cid, entry));
        }

        let dec = round_trip_patch(&p);
        assert_eq!(dec.get_nbt(c.axolotl_variant), Some(&Tag::String("blue".into())));
        assert_eq!(dec.get_nbt(c.fox_variant), Some(&Tag::String("snow".into())));
        assert_eq!(dec.get_nbt(c.horse_variant), Some(&Tag::String("dark_brown".into())));
        assert_eq!(dec.get_nbt(c.llama_variant), Some(&Tag::String("gray".into())));
        assert_eq!(dec.get_nbt(c.mooshroom_variant), Some(&Tag::String("brown".into())));
        assert_eq!(dec.get_nbt(c.parrot_variant), Some(&Tag::String("yellow_blue".into())));
        assert_eq!(dec.get_nbt(c.rabbit_variant), Some(&Tag::String("evil".into())));
        assert_eq!(dec.get_nbt(c.salmon_size), Some(&Tag::String("large".into())));
        assert_eq!(dec.get_nbt(c.tropical_fish_pattern), Some(&Tag::String("glitter".into())));
        for (cid, expected) in expected_reg {
            assert_eq!(dec.get_nbt(cid), Some(&Tag::String(expected)));
        }
    }
}
