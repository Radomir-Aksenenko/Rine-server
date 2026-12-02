//! Wire codec (`DataComponentPatch.STREAM_CODEC` / `DELIMITED_STREAM_CODEC`, vanilla 26.3).
//! Streams DAG-shared `ContainerContents` / `ItemListContents` directly into the output
//! buffer without NBT round-trips, reusing cached encoded bytes on small child patches.

use super::{
    ids, ComponentIds, ComponentPatch, ComponentVal, ContainerContents, ItemListContents, ItemTemplate,
    DEFAULT_NBT_BUDGET, DYE_COLORS, FW_SHAPES, MAX_DEPTH, MAX_ITEM_WIRE_BYTES, MAX_PATCH_ENTRIES, RARITIES,
};
use bytes::{Bytes, BytesMut};
use rine_protocol::nbt::{self, Tag};
use rine_protocol::{ProtoError, Reader, Writer};
use std::sync::Arc;

fn is_dye_component(ty: u32, c: &ComponentIds) -> bool {
    ty == c.dye
        || ty == c.base_color
        || ty == c.wolf_collar
        || ty == c.tropical_fish_base_color
        || ty == c.tropical_fish_pattern_color
        || ty == c.cat_collar
        || ty == c.sheep_color
        || ty == c.shulker_color
        || ty == c.cushion_color
}

fn is_nbt_wire_component(ty: u32, c: &ComponentIds) -> bool {
    ty == c.custom_data
        || ty == c.bucket_entity_data
        || ty == c.custom_name
        || ty == c.item_name
        || ty == c.intangible_projectile
        || ty == c.map_decorations
        || ty == c.debug_stick_state
        || ty == c.recipes
        || ty == c.lock
        || ty == c.container_loot
}

fn is_unit_component(ty: u32, c: &ComponentIds) -> bool {
    ty == c.unbreakable || ty == c.creative_slot_lock || ty == c.glider || ty == c.waxed
}

fn is_varint_component(ty: u32, c: &ComponentIds) -> bool {
    ty == c.max_stack_size
        || ty == c.max_damage
        || ty == c.damage
        || ty == c.repair_cost
        || ty == c.additional_trade_cost
        || ty == c.map_id
        || ty == c.ominous_bottle_amplifier
        || ty == c.map_post_processing
}

fn is_float_component(ty: u32, c: &ComponentIds) -> bool {
    ty == c.minimum_attack_charge || ty == c.potion_duration_scale
}

fn is_id_component(ty: u32, c: &ComponentIds) -> bool {
    ty == c.item_model || ty == c.tooltip_style || ty == c.note_block_sound
}

fn dye_id(s: &str) -> i32 {
    DYE_COLORS.iter().position(|&c| c == s).unwrap_or(0) as i32
}

fn dye_name(id: i32) -> &'static str {
    DYE_COLORS.get(id as usize).copied().unwrap_or("white")
}

// ---------------------------------------------------------------- wire encode

/// Encodes `DataComponentPatch.STREAM_CODEC` (vanilla 26.3).
pub fn write_patch(b: &mut BytesMut, damage: u16, patch: Option<&ComponentPatch>) {
    write_patch_at(b, damage, patch, 0, MAX_ITEM_WIRE_BYTES);
}

/// Encodes `DataComponentPatch.STREAM_CODEC` with explicit nesting depth and wire-byte budget.
fn write_patch_at(b: &mut BytesMut, damage: u16, patch: Option<&ComponentPatch>, depth: u16, budget: u32) {
    let c = ids();
    let dmg_removed = patch.is_some_and(|p| p.is_removed(c.damage));
    let has_damage = damage > 0 && !dmg_removed;

    let Some(p) = patch else {
        if has_damage {
            b.w_varint(1);
            b.w_varint(0);
            b.w_varint(c.damage as i32);
            b.w_varint(damage as i32);
        } else {
            b.w_varint(0);
            b.w_varint(0);
        }
        return;
    };

    // Fast path: reuse cached wire bytes for `damage == 0` patches that fit depth + budget.
    if !has_damage && p.depth().saturating_add(depth) <= MAX_DEPTH && p.wire_size() <= budget {
        if let Some(cached) = p.get_or_init_wire(|buf| write_patch_uncached(buf, 0, p, 0, MAX_ITEM_WIRE_BYTES)) {
            b.w_slice(cached);
            return;
        }
    }

    write_patch_uncached(b, damage, p, depth, budget);
}

fn write_patch_uncached(b: &mut BytesMut, damage: u16, p: &ComponentPatch, depth: u16, budget: u32) {
    p.encode_wire_entries(
        b,
        damage,
        depth,
        budget,
        encode_nbt_value,
        encode_container_typed,
        encode_item_list_typed,
    );
}

/// Encodes `ItemCost.STREAM_CODEC`: item id (VarInt), count (VarInt), `DataComponentExactPredicate`.
pub fn write_item_cost(b: &mut BytesMut, item: u32, count: i32, patch: Option<&ComponentPatch>) {
    b.w_varint(item as i32);
    b.w_varint(count.max(1));
    match patch {
        Some(p) if !p.is_empty() => p.encode_exact_predicate_entries(
            b,
            encode_nbt_value,
            encode_container_typed,
            encode_item_list_typed,
        ),
        _ => b.w_varint(0),
    }
}

/// Encodes `ItemStackTemplate.STREAM_CODEC`: item id (VarInt), count (VarInt), patch.
pub fn write_item_stack_template(b: &mut BytesMut, item: u32, count: i32, damage: u16, patch: Option<&ComponentPatch>) {
    write_item_stack_template_at(b, item, count, damage, patch, 0, MAX_ITEM_WIRE_BYTES);
}

#[inline]
pub(super) fn write_item_stack_template_at(
    b: &mut BytesMut,
    item: u32,
    count: i32,
    damage: u16,
    patch: Option<&ComponentPatch>,
    depth: u16,
    budget: u32,
) {
    b.w_varint(item as i32);
    b.w_varint(count.max(1));
    write_patch_at(b, damage, patch, depth, budget);
}

#[inline]
fn encode_container_typed(b: &mut BytesMut, cc: &ContainerContents, depth: u16, budget: u32) {
    let slots = cc.slots();
    b.w_varint(slots.len() as i32);
    let child_depth = depth.saturating_add(1);
    let mut rem = budget;
    for opt in slots {
        match opt {
            Some(tpl) => {
                b.w_bool(true);
                let sz = tpl.wire_size();
                write_item_stack_template_at(b, tpl.item, tpl.count, tpl.damage, tpl.patch.as_deref(), child_depth, rem);
                rem = rem.saturating_sub(sz);
            }
            None => b.w_bool(false),
        }
    }
}

#[inline]
fn encode_item_list_typed(b: &mut BytesMut, il: &ItemListContents, depth: u16, budget: u32) {
    let items = il.items();
    b.w_varint(items.len() as i32);
    let child_depth = depth.saturating_add(1);
    let mut rem = budget;
    for tpl in items {
        let sz = tpl.wire_size();
        write_item_stack_template_at(b, tpl.item, tpl.count, tpl.damage, tpl.patch.as_deref(), child_depth, rem);
        rem = rem.saturating_sub(sz);
    }
}

#[cfg(test)]
pub(super) fn encode_value_for_test(b: &mut BytesMut, ty: u32, val: &ComponentVal, depth: u16) -> bool {
    encode_value(b, ty, val, depth)
}

#[cfg(test)]
pub(super) fn read_patch_inline_for_test(r: &mut Reader, depth: u16) -> Result<(u16, Option<ComponentPatch>), ProtoError> {
    read_patch_inline(r, depth)
}

#[cfg(test)]
fn encode_value(b: &mut BytesMut, ty: u32, val: &ComponentVal, depth: u16) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    match val {
        ComponentVal::Wire(raw) => {
            b.w_slice(raw);
            true
        }
        ComponentVal::Container(cc) => {
            if depth >= MAX_DEPTH || cc.wire_size() > MAX_ITEM_WIRE_BYTES {
                return false;
            }
            encode_container_typed(b, cc, depth, MAX_ITEM_WIRE_BYTES);
            true
        }
        ComponentVal::ItemList(il) => {
            if depth >= MAX_DEPTH || il.wire_size() > MAX_ITEM_WIRE_BYTES {
                return false;
            }
            encode_item_list_typed(b, il, depth, MAX_ITEM_WIRE_BYTES);
            true
        }
        ComponentVal::Nbt(tag) => encode_nbt_value(b, ty, tag, depth, MAX_ITEM_WIRE_BYTES),
    }
}

fn encode_nbt_value(b: &mut BytesMut, ty: u32, tag: &Tag, depth: u16, budget: u32) -> bool {
    let c = ids();
    if is_nbt_wire_component(ty, c) {
        tag.write_network(b);
        return true;
    }
    if is_unit_component(ty, c) {
        return true;
    }
    if is_varint_component(ty, c) {
        let v = tag.as_int().unwrap_or(0);
        b.w_varint(v);
        return true;
    }
    if is_float_component(ty, c) {
        let v = match tag {
            Tag::Float(f) => *f,
            Tag::Double(d) => *d as f32,
            _ => tag.as_int().unwrap_or(0) as f32,
        };
        b.w_f32(v);
        return true;
    }
    if is_id_component(ty, c) {
        if let Tag::String(s) = tag {
            b.w_str(s);
            return true;
        }
        return false;
    }
    if is_dye_component(ty, c) {
        let id = match tag {
            Tag::String(s) => dye_id(s),
            _ => tag.as_int().unwrap_or(0).clamp(0, 15),
        };
        b.w_varint(id);
        return true;
    }
    if ty == c.enchantment_glint_override {
        b.w_bool(tag.as_byte().unwrap_or(0) != 0);
        return true;
    }
    if ty == c.rarity {
        let id = match tag {
            Tag::String(s) => RARITIES.iter().position(|&r| r == s).unwrap_or(0) as i32,
            _ => tag.as_int().unwrap_or(0).clamp(0, 3),
        };
        b.w_varint(id);
        return true;
    }
    if ty == c.dyed_color {
        let rgb = match tag {
            Tag::Compound(_) => tag.get_int_or("rgb", 0),
            _ => tag.as_int().unwrap_or(0),
        };
        b.w_i32(rgb);
        return true;
    }
    if ty == c.lore {
        let Tag::List(lines) = tag else { return false };
        b.w_varint(lines.len().min(256) as i32);
        for line in lines.iter().take(256) {
            line.write_network(b);
        }
        return true;
    }
    if ty == c.enchantments || ty == c.stored_enchantments {
        return encode_enchantments(b, tag);
    }
    if ty == c.block_state {
        let Tag::Compound(props) = tag else { return false };
        b.w_varint(props.len() as i32);
        for (k, v) in props {
            b.w_str(k);
            let s = match v {
                Tag::String(s) => s.as_str(),
                _ => "",
            };
            b.w_str(s);
        }
        return true;
    }
    if ty == c.block_entity_data {
        return encode_typed_entity(b, tag, "minecraft:block_entity_type");
    }
    if ty == c.entity_data {
        return encode_typed_entity(b, tag, "minecraft:entity_type");
    }
    if ty == c.container {
        if depth >= MAX_DEPTH {
            return false;
        }
        let Some(cc) = ComponentPatch::container_from_nbt(tag, depth) else { return false };
        if cc.wire_size() > budget {
            return false;
        }
        encode_container_typed(b, &cc, depth, budget);
        return true;
    }
    if ty == c.bundle_contents || ty == c.charged_projectiles {
        if depth >= MAX_DEPTH {
            return false;
        }
        let Some(il) = ComponentPatch::item_list_from_nbt(tag, depth) else { return false };
        if il.wire_size() > budget {
            return false;
        }
        encode_item_list_typed(b, &il, depth, budget);
        return true;
    }
    if ty == c.pot_decorations {
        if depth >= MAX_DEPTH {
            return false;
        }
        let Tag::List(items) = tag else { return false };
        for i in 0..4 {
            match items.get(i).and_then(|t| ComponentPatch::item_from_nbt(t, depth.saturating_add(1))) {
                Some(tpl) => {
                    b.w_bool(true);
                    write_item_stack_template_at(b, tpl.item, tpl.count, tpl.damage, tpl.patch.as_deref(), depth + 1, budget);
                }
                None => b.w_bool(false),
            }
        }
        return true;
    }
    if ty == c.sign_text_front || ty == c.sign_text_back {
        return encode_sign_text(b, tag);
    }
    if ty == c.firework_explosion {
        return encode_firework_explosion(b, tag);
    }
    if ty == c.fireworks {
        let flight = tag.get_int_or("flight_duration", 0);
        b.w_varint(flight);
        let exps = match tag.get("explosions") {
            Some(Tag::List(l)) => l.as_slice(),
            _ => &[],
        };
        b.w_varint(exps.len().min(256) as i32);
        for e in exps.iter().take(256) {
            if !encode_firework_explosion(b, e) {
                return false;
            }
        }
        return true;
    }
    if ty == c.writable_book_content {
        let pages = match tag.get("pages") {
            Some(Tag::List(l)) => l.as_slice(),
            _ => &[],
        };
        b.w_varint(pages.len().min(100) as i32);
        for p in pages.iter().take(100) {
            write_filterable_str(b, p);
        }
        return true;
    }
    if ty == c.written_book_content {
        let title = tag.get("title").cloned().unwrap_or_else(|| Tag::String(String::new()));
        write_filterable_str(b, &title);
        b.w_str(tag.get_str("author").unwrap_or(""));
        b.w_varint(tag.get_int_or("generation", 0));
        let pages = match tag.get("pages") {
            Some(Tag::List(l)) => l.as_slice(),
            _ => &[],
        };
        b.w_varint(pages.len() as i32);
        for p in pages {
            write_filterable_comp(b, p);
        }
        b.w_bool(tag.get("resolved").and_then(|t| t.as_byte()).unwrap_or(0) != 0);
        return true;
    }
    if ty == c.bees {
        let bees = match tag {
            Tag::List(l) => l.as_slice(),
            _ => &[],
        };
        b.w_varint(bees.len().min(256) as i32);
        for bee in bees.iter().take(256) {
            let Some(ed) = bee.get("entity_data") else { return false };
            if !encode_typed_entity(b, ed, "minecraft:entity_type") {
                return false;
            }
            b.w_varint(bee.get_int_or("ticks_in_hive", 0));
            b.w_varint(bee.get_int_or("min_ticks_in_hive", 0));
        }
        return true;
    }
    if ty == c.potion_contents {
        return encode_potion_contents(b, tag);
    }
    if ty == c.suspicious_stew_effects {
        return encode_suspicious_stew_effects(b, tag);
    }
    if ty == c.trim {
        return encode_armor_trim(b, tag);
    }
    if ty == c.provides_trim_material {
        return encode_trim_material_holder(b, tag);
    }
    if ty == c.jukebox_playable {
        return encode_jukebox_playable(b, tag);
    }
    if ty == c.banner_patterns {
        return encode_banner_patterns(b, tag);
    }
    if ty == c.provides_banner_patterns {
        return encode_banner_pattern_holder_set(b, tag);
    }
    if ty == c.painting_variant {
        return encode_painting_variant(b, tag);
    }
    if let Some(ok) = super::wire_ext::encode_ext_component(
        b,
        ty,
        tag,
        depth,
        budget,
        |buf, tpl, d, rem| write_item_stack_template_at(buf, tpl.item, tpl.count, tpl.damage, tpl.patch.as_deref(), d, rem),
        encode_nbt_value,
    ) {
        return ok;
    }
    if let Some(ok) = super::item_behavior::encode_behavior_component(
        b,
        ty,
        tag,
        depth,
        budget,
        |buf, tpl, d, rem| write_item_stack_template_at(buf, tpl.item, tpl.count, tpl.damage, tpl.patch.as_deref(), d, rem),
    ) {
        return ok;
    }
    false
}

/// Encodes `TrimMaterial.STREAM_CODEC` (`ByteBufCodecs.holder(Registries.TRIM_MATERIAL, ...)`).
fn encode_trim_material_holder(b: &mut BytesMut, tag: &Tag) -> bool {
    let Some(reg) = rine_data::get().registries.find("minecraft:trim_material") else { return false };
    match tag {
        Tag::String(s) => {
            let Some(id) = reg.id_with_default_ns(s) else { return false };
            b.w_varint(id as i32 + 1);
            true
        }
        Tag::Compound(_) => {
            let Some(palette_id) = tag.get_str("palette_id") else { return false };
            let Some(desc) = tag.get("description") else { return false };
            b.w_varint(0);
            b.w_str(palette_id);
            desc.write_network(b);
            true
        }
        _ => false,
    }
}

/// Encodes `TrimPattern.STREAM_CODEC` (`ByteBufCodecs.holder(Registries.TRIM_PATTERN, ...)`).
fn encode_trim_pattern_holder(b: &mut BytesMut, tag: &Tag) -> bool {
    let Some(reg) = rine_data::get().registries.find("minecraft:trim_pattern") else { return false };
    match tag {
        Tag::String(s) => {
            let Some(id) = reg.id_with_default_ns(s) else { return false };
            b.w_varint(id as i32 + 1);
            true
        }
        Tag::Compound(_) => {
            let Some(asset_id) = tag.get_str("asset_id") else { return false };
            let Some(desc) = tag.get("description") else { return false };
            let decal = tag.get("decal").and_then(Tag::as_byte).unwrap_or(0) != 0;
            b.w_varint(0);
            b.w_str(asset_id);
            desc.write_network(b);
            b.w_bool(decal);
            true
        }
        _ => false,
    }
}

/// Encodes `ArmorTrim.STREAM_CODEC` (`material`, `pattern`).
fn encode_armor_trim(b: &mut BytesMut, tag: &Tag) -> bool {
    let (Some(mat), Some(pat)) = (tag.get("material"), tag.get("pattern")) else { return false };
    encode_trim_material_holder(b, mat) && encode_trim_pattern_holder(b, pat)
}

fn encode_suspicious_stew_effects(b: &mut BytesMut, tag: &Tag) -> bool {
    let Tag::List(entries) = tag else { return false };
    let Some(reg) = rine_data::get().registries.find("minecraft:mob_effect") else { return false };
    let mut valid: Vec<(u32, i32)> = Vec::with_capacity(entries.len().min(256));
    for e in entries.iter().take(256) {
        if let Some(id) = e.get_str("id").and_then(|s| reg.id_with_default_ns(s)) {
            let dur = e.get_int_or("duration", 160);
            valid.push((id, dur));
        }
    }
    b.w_varint(valid.len() as i32);
    for (id, dur) in valid {
        b.w_varint(id as i32);
        b.w_varint(dur);
    }
    true
}

fn encode_potion_contents(b: &mut BytesMut, tag: &Tag) -> bool {
    let potion_reg = rine_data::get().registries.find("minecraft:potion");
    let effect_reg = rine_data::get().registries.find("minecraft:mob_effect");
    let (potion_str, custom_color, custom_effects, custom_name) = match tag {
        Tag::String(s) => (Some(s.as_str()), None, &[][..], None),
        Tag::Compound(_) => {
            let ce = match tag.get("custom_effects") {
                Some(Tag::List(l)) => l.as_slice(),
                _ => &[],
            };
            (
                tag.get_str("potion"),
                tag.get("custom_color").and_then(Tag::as_int),
                ce,
                tag.get_str("custom_name"),
            )
        }
        _ => return false,
    };
    let pid = potion_str.and_then(|s| potion_reg.and_then(|r| r.id_with_default_ns(s)));
    match pid {
        Some(id) => {
            b.w_bool(true);
            b.w_varint(id as i32);
        }
        None => b.w_bool(false),
    }
    match custom_color {
        Some(c) => {
            b.w_bool(true);
            b.w_i32(c);
        }
        None => b.w_bool(false),
    }
    let mut valid_effects: Vec<(u32, &Tag)> = Vec::new();
    if let Some(reg) = effect_reg {
        for e in custom_effects.iter().take(256) {
            if let Some(id) = e.get_str("id").and_then(|s| reg.id_with_default_ns(s)) {
                valid_effects.push((id, e));
            }
        }
    }
    b.w_varint(valid_effects.len() as i32);
    for (id, e) in valid_effects {
        b.w_varint(id as i32);
        encode_mob_effect_details(b, e, 0);
    }
    match custom_name {
        Some(n) => {
            b.w_bool(true);
            b.w_str(n);
        }
        None => b.w_bool(false),
    }
    true
}

pub(super) fn encode_mob_effect_details(b: &mut BytesMut, e: &Tag, depth: u16) {
    let amp = e.get_int_or("amplifier", 0).clamp(0, 255);
    let dur = e.get_int_or("duration", 0);
    let ambient = e.get_bool_or("ambient", false);
    let show_particles = e.get_bool_or("show_particles", true);
    let show_icon = e.get_bool_or("show_icon", show_particles);
    b.w_varint(amp);
    b.w_varint(dur);
    b.w_bool(ambient);
    b.w_bool(show_particles);
    b.w_bool(show_icon);
    if depth < MAX_DEPTH {
        if let Some(hidden) = e.get("hidden_effect") {
            b.w_bool(true);
            encode_mob_effect_details(b, hidden, depth + 1);
            return;
        }
    }
    b.w_bool(false);
}

fn encode_enchantments(b: &mut BytesMut, tag: &Tag) -> bool {
    let Some(reg) = rine_data::get().registries.find("minecraft:enchantment") else { return false };
    let map = match tag.get("levels") {
        Some(Tag::Compound(c)) => c,
        _ => match tag {
            Tag::Compound(c) => c,
            _ => return false,
        },
    };
    let mut entries: Vec<(u32, i32)> = Vec::with_capacity(map.len());
    for (k, v) in map {
        if let Some(id) = reg.id_with_default_ns(k) {
            let lvl = v.as_int().unwrap_or(1).clamp(1, 255);
            entries.push((id, lvl));
        }
    }
    b.w_varint(entries.len() as i32);
    for (id, lvl) in entries {
        b.w_varint(id as i32);
        b.w_varint(lvl);
    }
    true
}

fn encode_typed_entity(b: &mut BytesMut, tag: &Tag, registry: &str) -> bool {
    let Tag::Compound(fields) = tag else { return false };
    let Some(id_str) = tag.get_str("id") else { return false };
    let Some(reg) = rine_data::get().registries.find(registry) else { return false };
    let Some(type_id) = reg.id_with_default_ns(id_str) else { return false };
    let stripped = Tag::Compound(fields.iter().filter(|(k, _)| k != "id").cloned().collect());
    b.w_varint(type_id as i32);
    stripped.write_network(b);
    true
}

fn encode_sign_text(b: &mut BytesMut, tag: &Tag) -> bool {
    let msgs = match tag.get("messages") {
        Some(Tag::List(l)) => l.as_slice(),
        _ => &[],
    };
    let empty = Tag::String(String::new());
    for i in 0..4 {
        msgs.get(i).unwrap_or(&empty).write_network(b);
    }
    if let Some(Tag::List(fl)) = tag.get("filtered_messages") {
        b.w_bool(true);
        for i in 0..4 {
            fl.get(i).unwrap_or(&empty).write_network(b);
        }
    } else {
        b.w_bool(false);
    }
    let color = tag.get_str("color").map(dye_id).unwrap_or(15); // DyeColor.BLACK = 15
    b.w_varint(color);
    let glow = tag.get("has_glowing_text").and_then(|t| t.as_byte()).unwrap_or(0) != 0;
    b.w_bool(glow);
    true
}

fn encode_firework_explosion(b: &mut BytesMut, tag: &Tag) -> bool {
    let shape = match tag.get_str("shape") {
        Some(s) => FW_SHAPES.iter().position(|&n| n == s).unwrap_or(0) as i32,
        None => 0,
    };
    b.w_varint(shape);
    write_int_list(b, tag.get("colors"));
    write_int_list(b, tag.get("fade_colors"));
    b.w_bool(tag.get("has_trail").and_then(|t| t.as_byte()).unwrap_or(0) != 0);
    b.w_bool(tag.get("has_twinkle").and_then(|t| t.as_byte()).unwrap_or(0) != 0);
    true
}

fn write_int_list(b: &mut BytesMut, tag: Option<&Tag>) {
    match tag {
        Some(Tag::IntArray(v)) => {
            b.w_varint(v.len() as i32);
            for &x in v {
                b.w_i32(x);
            }
        }
        Some(Tag::List(l)) => {
            b.w_varint(l.len() as i32);
            for t in l {
                b.w_i32(t.as_int().unwrap_or(0));
            }
        }
        _ => b.w_varint(0),
    }
}

fn write_filterable_str(b: &mut BytesMut, tag: &Tag) {
    match tag {
        Tag::String(s) => {
            b.w_str(s);
            b.w_bool(false);
        }
        Tag::Compound(_) => {
            b.w_str(tag.get_str("raw").unwrap_or(""));
            if let Some(f) = tag.get_str("filtered") {
                b.w_bool(true);
                b.w_str(f);
            } else {
                b.w_bool(false);
            }
        }
        _ => {
            b.w_str("");
            b.w_bool(false);
        }
    }
}

fn write_filterable_comp(b: &mut BytesMut, tag: &Tag) {
    if let Some(raw) = tag.get("raw") {
        raw.write_network(b);
        if let Some(filtered) = tag.get("filtered") {
            b.w_bool(true);
            filtered.write_network(b);
        } else {
            b.w_bool(false);
        }
    } else {
        tag.write_network(b);
        b.w_bool(false);
    }
}

// ---------------------------------------------------------------- wire decode

/// Decodes `DataComponentPatch.DELIMITED_STREAM_CODEC` (used by `ServerboundSetCreativeModeSlotPacket`).
pub fn read_delimited_patch(r: &mut Reader) -> Result<(u16, Option<ComponentPatch>), ProtoError> {
    let added = r.varint()?;
    let removed = r.varint()?;
    if !(0..=MAX_PATCH_ENTRIES).contains(&added) || !(0..=MAX_PATCH_ENTRIES).contains(&removed) {
        return Err(ProtoError::Invalid("component patch count"));
    }
    let c = ids();
    let mut damage = 0u16;
    let mut patch = ComponentPatch::default();
    for _ in 0..added {
        let ty = r.varint()?;
        let len = r.varint()?;
        if ty < 0 || len < 0 {
            return Err(ProtoError::Invalid("negative component header"));
        }
        let body = r.bytes(len as usize)?;
        let ty = ty as u32;
        if ty == c.damage {
            let mut br = Reader::new(body);
            let d = br.varint()?;
            damage = d.clamp(0, u16::MAX as i32) as u16;
            continue;
        }
        let mut br = Reader::new(body);
        if let Ok(Some(val)) = decode_component_val(&mut br, ty, 0) {
            if br.pos == body.len() {
                patch.set(ty, val);
                continue;
            }
        }
        patch.set(ty, ComponentVal::Wire(Bytes::copy_from_slice(body)));
    }
    for _ in 0..removed {
        let ty = r.varint()?;
        if ty < 0 {
            return Err(ProtoError::Invalid("negative removed component"));
        }
        patch.remove(ty as u32);
    }
    let out = if patch.is_empty() { None } else { Some(patch) };
    Ok((damage, out))
}

fn read_patch_inline(r: &mut Reader, depth: u16) -> Result<(u16, Option<ComponentPatch>), ProtoError> {
    if depth > MAX_DEPTH {
        return Err(ProtoError::Invalid("component patch nesting too deep"));
    }
    let added = r.varint()?;
    let removed = r.varint()?;
    if !(0..=MAX_PATCH_ENTRIES).contains(&added) || !(0..=MAX_PATCH_ENTRIES).contains(&removed) {
        return Err(ProtoError::Invalid("component patch count"));
    }
    let c = ids();
    let mut damage = 0u16;
    let mut patch = ComponentPatch::default();
    for _ in 0..added {
        let ty = r.varint()?;
        if ty < 0 {
            return Err(ProtoError::Invalid("negative component type"));
        }
        let ty = ty as u32;
        if ty == c.damage {
            let d = r.varint()?;
            damage = d.clamp(0, u16::MAX as i32) as u16;
            continue;
        }
        let Some(val) = decode_component_val(r, ty, depth)? else {
            return Err(ProtoError::Invalid("unsupported nested component"));
        };
        patch.set(ty, val);
    }
    for _ in 0..removed {
        let ty = r.varint()?;
        if ty < 0 {
            return Err(ProtoError::Invalid("negative removed component"));
        }
        patch.remove(ty as u32);
    }
    let out = if patch.is_empty() { None } else { Some(patch) };
    Ok((damage, out))
}

pub(super) fn read_item_stack_template(r: &mut Reader, depth: u16) -> Result<ItemTemplate, ProtoError> {
    let item = r.varint()?;
    let count = r.varint()?;
    if item < 0 || count <= 0 {
        return Err(ProtoError::Invalid("invalid item stack template"));
    }
    let (damage, patch) = read_patch_inline(r, depth + 1)?;
    Ok(ItemTemplate {
        item: item as u32,
        count: count.min(99),
        damage,
        patch: patch.map(Arc::new),
    })
}

fn decode_component_val(r: &mut Reader, ty: u32, depth: u16) -> Result<Option<ComponentVal>, ProtoError> {
    if depth > MAX_DEPTH {
        return Err(ProtoError::Invalid("component depth exceeded"));
    }
    let c = ids();
    if ty == c.container {
        let n = r.varint()?;
        if !(0..=256).contains(&n) {
            return Err(ProtoError::Invalid("container length"));
        }
        let mut slots = Vec::with_capacity(n as usize);
        for _ in 0..n {
            if r.bool()? {
                slots.push(Some(read_item_stack_template(r, depth)?));
            } else {
                slots.push(None);
            }
        }
        return Ok(Some(ComponentVal::Container(Arc::new(ContainerContents::from_slots(slots)))));
    }
    if ty == c.bundle_contents || ty == c.charged_projectiles {
        let n = r.varint()?;
        if !(0..=256).contains(&n) {
            return Err(ProtoError::Invalid("bundle length"));
        }
        let mut items = Vec::with_capacity(n as usize);
        for _ in 0..n {
            items.push(read_item_stack_template(r, depth)?);
        }
        return Ok(Some(ComponentVal::ItemList(Arc::new(ItemListContents::from_items(items)))));
    }
    Ok(decode_nbt_value(r, ty, depth)?.map(ComponentVal::Nbt))
}

fn decode_nbt_value(r: &mut Reader, ty: u32, depth: u16) -> Result<Option<Tag>, ProtoError> {
    if depth > MAX_DEPTH {
        return Err(ProtoError::Invalid("component depth exceeded"));
    }
    let c = ids();
    if is_nbt_wire_component(ty, c) {
        return Ok(Some(nbt::read::read_network(r)?.unwrap_or_else(Tag::compound)));
    }
    if is_unit_component(ty, c) {
        return Ok(Some(Tag::compound()));
    }
    if is_varint_component(ty, c) {
        return Ok(Some(Tag::Int(r.varint()?)));
    }
    if is_float_component(ty, c) {
        return Ok(Some(Tag::Float(r.f32()?)));
    }
    if is_id_component(ty, c) {
        return Ok(Some(Tag::String(r.string(32767)?.to_string())));
    }
    if is_dye_component(ty, c) {
        return Ok(Some(Tag::String(dye_name(r.varint()?).to_string())));
    }
    if ty == c.enchantment_glint_override {
        return Ok(Some(Tag::Byte(i8::from(r.bool()?))));
    }
    if ty == c.rarity {
        let id = r.varint()?;
        return Ok(Some(Tag::String(RARITIES.get(id as usize).copied().unwrap_or("common").to_string())));
    }
    if ty == c.dyed_color {
        return Ok(Some(Tag::Int(r.i32()?)));
    }
    if ty == c.lore {
        let n = r.varint()?;
        if !(0..=256).contains(&n) {
            return Err(ProtoError::Invalid("lore length"));
        }
        let mut list = Vec::with_capacity(n as usize);
        for _ in 0..n {
            list.push(nbt::read::read_network(r)?.unwrap_or_else(|| Tag::String(String::new())));
        }
        return Ok(Some(Tag::List(list)));
    }
    if ty == c.enchantments || ty == c.stored_enchantments {
        let Some(reg) = rine_data::get().registries.find("minecraft:enchantment") else { return Ok(None) };
        let n = r.varint()?;
        if !(0..=256).contains(&n) {
            return Err(ProtoError::Invalid("enchantments length"));
        }
        let mut fields = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let id = r.varint()?;
            let lvl = r.varint()?;
            if let Some(name) = reg.name(id as u32) {
                fields.push((name.to_string(), Tag::Int(lvl.clamp(1, 255))));
            }
        }
        return Ok(Some(Tag::Compound(fields)));
    }
    if ty == c.block_state {
        let n = r.varint()?;
        if !(0..=256).contains(&n) {
            return Err(ProtoError::Invalid("block_state length"));
        }
        let mut fields = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let k = r.string(32767)?.to_string();
            let v = r.string(32767)?.to_string();
            fields.push((k, Tag::String(v)));
        }
        return Ok(Some(Tag::Compound(fields)));
    }
    if ty == c.block_entity_data {
        return decode_typed_entity(r, "minecraft:block_entity_type");
    }
    if ty == c.entity_data {
        return decode_typed_entity(r, "minecraft:entity_type");
    }
    if ty == c.pot_decorations {
        let mut list = Vec::with_capacity(4);
        let mut budget = DEFAULT_NBT_BUDGET;
        for _ in 0..4 {
            if r.bool()? {
                let tpl = read_item_stack_template(r, depth)?;
                list.push(ComponentPatch::item_to_nbt(&tpl, &mut budget).unwrap_or_else(|| Tag::String("minecraft:brick".into())));
            } else {
                list.push(Tag::String("minecraft:brick".into()));
            }
        }
        return Ok(Some(Tag::List(list)));
    }
    if ty == c.sign_text_front || ty == c.sign_text_back {
        let mut msgs = Vec::with_capacity(4);
        for _ in 0..4 {
            msgs.push(nbt::read::read_network(r)?.unwrap_or_else(|| Tag::String(String::new())));
        }
        let filtered = if r.bool()? {
            let mut fl = Vec::with_capacity(4);
            for _ in 0..4 {
                fl.push(nbt::read::read_network(r)?.unwrap_or_else(|| Tag::String(String::new())));
            }
            Some(fl)
        } else {
            None
        };
        let color = dye_name(r.varint()?);
        let glow = r.bool()?;
        let mut t = Tag::compound()
            .with("messages", Tag::List(msgs))
            .with("color", Tag::String(color.to_string()))
            .with("has_glowing_text", Tag::Byte(i8::from(glow)));
        if let Some(fl) = filtered {
            t.put("filtered_messages", Tag::List(fl));
        }
        return Ok(Some(t));
    }
    if ty == c.firework_explosion {
        return Ok(Some(decode_firework_explosion(r)?));
    }
    if ty == c.fireworks {
        let flight = r.varint()?;
        let n = r.varint()?;
        if !(0..=256).contains(&n) {
            return Err(ProtoError::Invalid("fireworks count"));
        }
        let mut exps = Vec::with_capacity(n as usize);
        for _ in 0..n {
            exps.push(decode_firework_explosion(r)?);
        }
        return Ok(Some(Tag::compound().with("flight_duration", Tag::Byte(flight as i8)).with("explosions", Tag::List(exps))));
    }
    if ty == c.writable_book_content {
        let n = r.varint()?;
        if !(0..=100).contains(&n) {
            return Err(ProtoError::Invalid("book pages"));
        }
        let mut pages = Vec::with_capacity(n as usize);
        for _ in 0..n {
            pages.push(read_filterable_str(r, 1024)?);
        }
        return Ok(Some(Tag::compound().with("pages", Tag::List(pages))));
    }
    if ty == c.written_book_content {
        let title = read_filterable_str(r, 32)?;
        let author = r.string(32767)?.to_string();
        let generation = r.varint()?;
        let n = r.varint()?;
        if !(0..=100).contains(&n) {
            return Err(ProtoError::Invalid("written book pages"));
        }
        let mut pages = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let raw = nbt::read::read_network(r)?.unwrap_or_else(|| Tag::String(String::new()));
            if r.bool()? {
                let filt = nbt::read::read_network(r)?.unwrap_or_else(|| Tag::String(String::new()));
                pages.push(Tag::compound().with("raw", raw).with("filtered", filt));
            } else {
                pages.push(raw);
            }
        }
        let resolved = r.bool()?;
        return Ok(Some(
            Tag::compound()
                .with("title", title)
                .with("author", Tag::String(author))
                .with("generation", Tag::Int(generation))
                .with("pages", Tag::List(pages))
                .with("resolved", Tag::Byte(i8::from(resolved))),
        ));
    }
    if ty == c.bees {
        let n = r.varint()?;
        if !(0..=256).contains(&n) {
            return Err(ProtoError::Invalid("bees list"));
        }
        let mut bees = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let Some(ed) = decode_typed_entity(r, "minecraft:entity_type")? else { return Ok(None) };
            let ticks_in_hive = r.varint()?;
            let min_ticks_in_hive = r.varint()?;
            bees.push(
                Tag::compound()
                    .with("entity_data", ed)
                    .with("ticks_in_hive", Tag::Int(ticks_in_hive))
                    .with("min_ticks_in_hive", Tag::Int(min_ticks_in_hive)),
            );
        }
        return Ok(Some(Tag::List(bees)));
    }
    if ty == c.potion_contents {
        return decode_potion_contents(r, depth);
    }
    if ty == c.suspicious_stew_effects {
        return decode_suspicious_stew_effects(r);
    }
    if ty == c.trim {
        return decode_armor_trim(r);
    }
    if ty == c.provides_trim_material {
        return decode_trim_material_holder(r);
    }
    if ty == c.jukebox_playable {
        return decode_jukebox_playable(r);
    }
    if ty == c.banner_patterns {
        return decode_banner_patterns(r);
    }
    if ty == c.provides_banner_patterns {
        return decode_banner_pattern_holder_set(r);
    }
    if ty == c.painting_variant {
        return decode_painting_variant(r);
    }
    if let Some(tag) = super::wire_ext::decode_ext_component(r, ty, depth, read_item_stack_template, decode_nbt_value)? {
        return Ok(Some(tag));
    }
    super::item_behavior::decode_behavior_component(r, ty, depth, read_item_stack_template)
}

/// Encodes `BannerPatternLayers.STREAM_CODEC` (vanilla 26.3).
fn encode_banner_patterns(b: &mut BytesMut, tag: &Tag) -> bool {
    let Tag::List(layers) = tag else { return false };
    let Some(reg) = rine_data::get().registries.find("minecraft:banner_pattern") else { return false };
    b.w_varint(layers.len() as i32);
    for layer in layers {
        let Some(pat) = layer.get("pattern") else { return false };
        match pat {
            Tag::String(s) => {
                let Some(id) = reg.id_with_default_ns(s) else { return false };
                b.w_varint(id as i32 + 1);
            }
            Tag::Compound(_) => {
                let Some(asset) = pat.get("asset_id").and_then(Tag::as_str) else { return false };
                let Some(tkey) = pat.get("translation_key").and_then(Tag::as_str) else { return false };
                b.w_varint(0);
                b.w_str(asset);
                b.w_str(tkey);
            }
            _ => return false,
        }
        let color = layer.get("color").and_then(Tag::as_str).unwrap_or("white");
        b.w_varint(dye_id(color));
    }
    true
}

/// Decodes `BannerPatternLayers.STREAM_CODEC` (vanilla 26.3).
fn decode_banner_patterns(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let n = r.varint()?;
    if !(0..=256).contains(&n) {
        return Err(ProtoError::Invalid("banner_patterns length"));
    }
    let reg = rine_data::get().registries.find("minecraft:banner_pattern");
    let mut out = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let raw = r.varint()?;
        let pat = if raw == 0 {
            let asset = r.string(32767)?.to_string();
            let tkey = r.string(32767)?.to_string();
            Tag::compound()
                .with("asset_id", Tag::String(asset))
                .with("translation_key", Tag::String(tkey))
        } else {
            let id = (raw - 1) as u32;
            let name = reg.and_then(|rg| rg.name(id)).unwrap_or("minecraft:base").to_string();
            Tag::String(name)
        };
        let color = dye_name(r.varint()?).to_string();
        out.push(Tag::compound().with("pattern", pat).with("color", Tag::String(color)));
    }
    Ok(Some(Tag::List(out)))
}

/// Encodes `ByteBufCodecs.holderSet(Registries.BANNER_PATTERN)` (`DataComponents.PROVIDES_BANNER_PATTERNS`).
fn encode_banner_pattern_holder_set(b: &mut BytesMut, tag: &Tag) -> bool {
    let Some(reg) = rine_data::get().registries.find("minecraft:banner_pattern") else { return false };
    match tag {
        Tag::String(s) => {
            if let Some(tag_id) = s.strip_prefix('#') {
                b.w_varint(0);
                b.w_str(tag_id);
                true
            } else {
                let Some(id) = reg.id_with_default_ns(s) else { return false };
                b.w_varint(2);
                b.w_varint(id as i32);
                true
            }
        }
        Tag::List(items) => {
            let mut ids = Vec::with_capacity(items.len());
            for item in items {
                let Some(s) = item.as_str() else { return false };
                let Some(id) = reg.id_with_default_ns(s) else { return false };
                ids.push(id as i32);
            }
            b.w_varint(ids.len() as i32 + 1);
            for id in ids {
                b.w_varint(id);
            }
            true
        }
        _ => false,
    }
}

/// Decodes `ByteBufCodecs.holderSet(Registries.BANNER_PATTERN)`.
fn decode_banner_pattern_holder_set(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let raw = r.varint()?;
    if raw == 0 {
        let tag_id = r.string(32767)?;
        return Ok(Some(Tag::String(format!("#{tag_id}"))));
    }
    let count = raw - 1;
    if !(0..=4096).contains(&count) {
        return Err(ProtoError::Invalid("provides_banner_patterns length"));
    }
    let reg = rine_data::get().registries.find("minecraft:banner_pattern");
    let mut out = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let id = r.varint()? as u32;
        if let Some(name) = reg.and_then(|rg| rg.name(id)) {
            out.push(Tag::String(name.to_string()));
        }
    }
    Ok(Some(Tag::List(out)))
}

/// Encodes `JukeboxPlayable.STREAM_CODEC` (`JukeboxSong.STREAM_CODEC`).
fn encode_jukebox_playable(b: &mut BytesMut, tag: &Tag) -> bool {
    let Some(reg) = rine_data::get().registries.find("minecraft:jukebox_song") else { return false };
    match tag {
        Tag::String(s) => {
            let Some(id) = reg.id_with_default_ns(s) else { return false };
            b.w_varint(id as i32 + 1);
            true
        }
        Tag::Compound(_) => {
            let Some(desc) = tag.get("description") else { return false };
            let len_sec = match tag.get("length_in_seconds") {
                Some(Tag::Float(f)) => *f,
                Some(Tag::Double(d)) => *d as f32,
                Some(Tag::Int(i)) => *i as f32,
                _ => return false,
            };
            let comp = match tag.get("comparator_output") {
                Some(Tag::Int(i)) => *i,
                Some(Tag::Byte(v)) => *v as i32,
                _ => 0,
            };
            b.w_varint(0);
            super::item_behavior::encode_sound_holder(b, tag.get("sound_event"), "minecraft:music_disc.13");
            desc.write_network(b);
            b.w_f32(len_sec);
            b.w_varint(comp);
            true
        }
        _ => false,
    }
}

/// Decodes `JukeboxPlayable.STREAM_CODEC` (`JukeboxSong.STREAM_CODEC`).
fn decode_jukebox_playable(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let raw = r.varint()?;
    if raw == 0 {
        let sound = super::item_behavior::decode_sound_holder(r)?;
        let desc = nbt::read::read_network(r)?.unwrap_or_else(Tag::compound);
        let len_sec = r.f32()?;
        let comp = r.varint()?;
        return Ok(Some(
            Tag::compound()
                .with("sound_event", sound)
                .with("description", desc)
                .with("length_in_seconds", Tag::Float(len_sec))
                .with("comparator_output", Tag::Int(comp)),
        ));
    }
    let reg = rine_data::get().registries.find("minecraft:jukebox_song");
    let Some(name) = reg.and_then(|reg| reg.name((raw - 1) as u32)) else {
        return Ok(None);
    };
    Ok(Some(Tag::String(name.to_string())))
}

/// Encodes `PaintingVariant.STREAM_CODEC` (`ByteBufCodecs.holder(Registries.PAINTING_VARIANT, DIRECT_STREAM_CODEC)`).
fn encode_painting_variant(b: &mut BytesMut, tag: &Tag) -> bool {
    let Some(reg) = rine_data::get().registries.find("minecraft:painting_variant") else { return false };
    match tag {
        Tag::String(s) => {
            let Some(id) = reg.id_with_default_ns(s) else { return false };
            b.w_varint(id as i32 + 1);
            true
        }
        Tag::Compound(_) => {
            let Some(asset_id) = tag.get_str("asset_id") else { return false };
            let width = tag.get("width").and_then(Tag::as_int).unwrap_or(1).clamp(1, 16);
            let height = tag.get("height").and_then(Tag::as_int).unwrap_or(1).clamp(1, 16);
            b.w_varint(0);
            b.w_varint(width);
            b.w_varint(height);
            b.w_str(asset_id);
            if let Some(title) = tag.get("title") {
                b.w_bool(true);
                title.write_network(b);
            } else {
                b.w_bool(false);
            }
            if let Some(author) = tag.get("author") {
                b.w_bool(true);
                author.write_network(b);
            } else {
                b.w_bool(false);
            }
            true
        }
        _ => false,
    }
}

/// Decodes `PaintingVariant.STREAM_CODEC`.
fn decode_painting_variant(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let raw = r.varint()?;
    if raw == 0 {
        let width = r.varint()?;
        let height = r.varint()?;
        let asset_id = r.string(32767)?.to_string();
        let mut c = Tag::compound()
            .with("width", Tag::Int(width))
            .with("height", Tag::Int(height))
            .with("asset_id", Tag::String(asset_id));
        if r.bool()? {
            if let Some(title) = nbt::read::read_network(r)? {
                c = c.with("title", title);
            }
        }
        if r.bool()? {
            if let Some(author) = nbt::read::read_network(r)? {
                c = c.with("author", author);
            }
        }
        return Ok(Some(c));
    }
    let reg = rine_data::get().registries.find("minecraft:painting_variant");
    let Some(name) = reg.and_then(|reg| reg.name((raw - 1) as u32)) else {
        return Ok(None);
    };
    Ok(Some(Tag::String(name.to_string())))
}

fn decode_trim_material_holder(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let raw = r.varint()?;
    if raw == 0 {
        let palette_id = r.string(32767)?.to_string();
        let desc = nbt::read::read_network(r)?.unwrap_or_else(Tag::compound);
        return Ok(Some(
            Tag::compound()
                .with("palette_id", Tag::String(palette_id))
                .with("description", desc),
        ));
    }
    let reg = rine_data::get().registries.find("minecraft:trim_material");
    let Some(name) = reg.and_then(|reg| reg.name((raw - 1) as u32)) else {
        return Ok(None);
    };
    Ok(Some(Tag::String(name.to_string())))
}

fn decode_trim_pattern_holder(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let raw = r.varint()?;
    if raw == 0 {
        let asset_id = r.string(32767)?.to_string();
        let desc = nbt::read::read_network(r)?.unwrap_or_else(Tag::compound);
        let decal = r.bool()?;
        return Ok(Some(
            Tag::compound()
                .with("asset_id", Tag::String(asset_id))
                .with("description", desc)
                .with("decal", Tag::bool(decal)),
        ));
    }
    let reg = rine_data::get().registries.find("minecraft:trim_pattern");
    let Some(name) = reg.and_then(|reg| reg.name((raw - 1) as u32)) else {
        return Ok(None);
    };
    Ok(Some(Tag::String(name.to_string())))
}

fn decode_armor_trim(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let mat = decode_trim_material_holder(r)?;
    let pat = decode_trim_pattern_holder(r)?;
    match (mat, pat) {
        (Some(m), Some(p)) => Ok(Some(Tag::compound().with("material", m).with("pattern", p))),
        _ => Ok(None),
    }
}

fn decode_suspicious_stew_effects(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
    let n = r.varint()?;
    if !(0..=256).contains(&n) {
        return Err(ProtoError::Invalid("suspicious_stew_effects count"));
    }
    let reg = rine_data::get().registries.find("minecraft:mob_effect");
    let mut out = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let eid = r.varint()?;
        let dur = r.varint()?;
        if let Some(name) = reg.and_then(|reg| reg.name(eid as u32)) {
            out.push(Tag::compound().with("id", Tag::String(name.to_string())).with("duration", Tag::Int(dur)));
        }
    }
    Ok(Some(Tag::List(out)))
}

fn decode_potion_contents(r: &mut Reader, depth: u16) -> Result<Option<Tag>, ProtoError> {
    let potion_reg = rine_data::get().registries.find("minecraft:potion");
    let effect_reg = rine_data::get().registries.find("minecraft:mob_effect");
    let mut fields = Vec::new();
    if r.bool()? {
        let pid = r.varint()?;
        if let Some(name) = potion_reg.and_then(|reg| reg.name(pid as u32)) {
            fields.push(("potion".to_string(), Tag::String(name.to_string())));
        }
    }
    if r.bool()? {
        fields.push(("custom_color".to_string(), Tag::Int(r.i32()?)));
    }
    let n = r.varint()?;
    if !(0..=256).contains(&n) {
        return Err(ProtoError::Invalid("potion custom_effects count"));
    }
    if n > 0 {
        let mut list = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let eid = r.varint()?;
            let mut det = decode_mob_effect_details(r, depth)?;
            if let Some(name) = effect_reg.and_then(|reg| reg.name(eid as u32)) {
                det.put("id", Tag::String(name.to_string()));
                list.push(det);
            }
        }
        if !list.is_empty() {
            fields.push(("custom_effects".to_string(), Tag::List(list)));
        }
    } else {
        for _ in 0..n {}
    }
    if r.bool()? {
        fields.push(("custom_name".to_string(), Tag::String(r.string(32767)?.to_string())));
    }
    Ok(Some(Tag::Compound(fields)))
}

pub(super) fn decode_mob_effect_details(r: &mut Reader, depth: u16) -> Result<Tag, ProtoError> {
    if depth > MAX_DEPTH {
        return Err(ProtoError::Invalid("mob effect depth exceeded"));
    }
    let amp = r.varint()?;
    let dur = r.varint()?;
    let ambient = r.bool()?;
    let show_particles = r.bool()?;
    let show_icon = r.bool()?;
    let hidden = if r.bool()? { Some(decode_mob_effect_details(r, depth + 1)?) } else { None };
    let mut t = Tag::compound()
        .with("amplifier", Tag::Int(amp))
        .with("duration", Tag::Int(dur))
        .with("ambient", Tag::bool(ambient))
        .with("show_particles", Tag::bool(show_particles))
        .with("show_icon", Tag::bool(show_icon));
    if let Some(h) = hidden {
        t.put("hidden_effect", h);
    }
    Ok(t)
}

fn decode_typed_entity(r: &mut Reader, registry: &str) -> Result<Option<Tag>, ProtoError> {
    let type_id = r.varint()?;
    let Some(reg) = rine_data::get().registries.find(registry) else { return Ok(None) };
    let Some(type_name) = reg.name(type_id as u32) else { return Ok(None) };
    let mut tag = nbt::read::read_network(r)?.unwrap_or_else(Tag::compound);
    tag.put("id", Tag::String(type_name.to_string()));
    Ok(Some(tag))
}

fn decode_firework_explosion(r: &mut Reader) -> Result<Tag, ProtoError> {
    let shape = FW_SHAPES.get(r.varint()? as usize).copied().unwrap_or("small_ball");
    let cn = r.varint()?;
    if !(0..=256).contains(&cn) {
        return Err(ProtoError::Invalid("firework colors"));
    }
    let mut colors = Vec::with_capacity(cn as usize);
    for _ in 0..cn {
        colors.push(r.i32()?);
    }
    let fn_ = r.varint()?;
    if !(0..=256).contains(&fn_) {
        return Err(ProtoError::Invalid("firework fade colors"));
    }
    let mut fade = Vec::with_capacity(fn_ as usize);
    for _ in 0..fn_ {
        fade.push(r.i32()?);
    }
    let trail = r.bool()?;
    let twinkle = r.bool()?;
    Ok(Tag::compound()
        .with("shape", Tag::String(shape.to_string()))
        .with("colors", Tag::IntArray(colors))
        .with("fade_colors", Tag::IntArray(fade))
        .with("has_trail", Tag::Byte(i8::from(trail)))
        .with("has_twinkle", Tag::Byte(i8::from(twinkle))))
}

fn read_filterable_str(r: &mut Reader, max_len: usize) -> Result<Tag, ProtoError> {
    let raw = r.string(max_len)?.to_string();
    if r.bool()? {
        let filt = r.string(max_len)?.to_string();
        Ok(Tag::compound().with("raw", Tag::String(raw)).with("filtered", Tag::String(filt)))
    } else {
        Ok(Tag::String(raw))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_and_block_entity_data_wire_round_trip() {
        rine_data::init();
        let c = ids();
        let inner_item = Tag::compound()
            .with("id", Tag::String("minecraft:diamond".into()))
            .with("count", Tag::Int(17))
            .with("components", Tag::compound().with("minecraft:custom_name", Tag::String("Gem".into())));
        let mut patch = ComponentPatch::default();
        patch.set_nbt(c.container, Tag::List(vec![Tag::compound().with("slot", Tag::Int(1)).with("item", inner_item)]));
        patch.set_nbt(
            c.block_entity_data,
            Tag::compound().with("id", Tag::String("minecraft:barrel".into())).with("CustomFlag", Tag::Byte(1)),
        );

        let mut delimited = BytesMut::new();
        patch.encode_delimited_for_test(&mut delimited, |body, ty, val| encode_value(body, ty, val, 0));
        let mut r = Reader::new(&delimited);
        let (dmg, decoded) = read_delimited_patch(&mut r).unwrap();
        assert_eq!(dmg, 0);
        assert_eq!(decoded.unwrap(), patch);
    }

    #[test]
    fn deep_linear_container_round_trip_depth_24() {
        rine_data::init();
        let c = ids();
        let chest = rine_data::get().items.by_name("chest").unwrap().id;
        let diamond = rine_data::get().items.by_name("diamond").unwrap().id;

        let mut cur = crate::stack::Stack::new(diamond, 5);
        for _ in 0..24 {
            let cc = crate::stack::Stack::build_container(&[cur]);
            let mut next = crate::stack::Stack::new(chest, 1);
            next.set_container(Arc::new(cc));
            cur = next;
        }
        let patch = cur.patch.as_deref().unwrap();
        assert_eq!(patch.depth(), 24);

        // Wire round-trip via delimited patch (creative slot format)
        let mut delimited = BytesMut::new();
        patch.encode_delimited_for_test(&mut delimited, |body, ty, val| encode_value(body, ty, val, 0));
        let mut r = Reader::new(&delimited);
        let (_, decoded) = read_delimited_patch(&mut r).unwrap();
        assert_eq!(decoded.as_ref().unwrap(), patch);

        // NBT round-trip
        let nbt = cur.to_nbt();
        let back = crate::stack::Stack::from_nbt(&nbt).unwrap();
        assert_eq!(back, cur);
        assert!(back.has_component(c.container));
    }

    #[test]
    fn potion_contents_wire_round_trip() {
        rine_data::init();
        let c = ids();
        let mut patch = ComponentPatch::default();
        patch.set_nbt(
            c.potion_contents,
            Tag::compound()
                .with("potion", Tag::String("minecraft:turtle_master".into()))
                .with("custom_color", Tag::Int(0x336699))
                .with(
                    "custom_effects",
                    Tag::List(vec![Tag::compound()
                        .with("id", Tag::String("minecraft:regeneration".into()))
                        .with("amplifier", Tag::Int(2))
                        .with("duration", Tag::Int(400))
                        .with("ambient", Tag::Byte(0))
                        .with("show_particles", Tag::Byte(1))
                        .with("show_icon", Tag::Byte(1))]),
                )
                .with("custom_name", Tag::String("elixir".into())),
        );
        patch.set_nbt(c.potion_duration_scale, Tag::Float(0.25));

        let mut delimited = BytesMut::new();
        patch.encode_delimited_for_test(&mut delimited, |body, ty, val| encode_value(body, ty, val, 0));
        let mut r = Reader::new(&delimited);
        let (_, decoded) = read_delimited_patch(&mut r).unwrap();
        let dec = decoded.unwrap();
        let pc = dec.get_nbt(c.potion_contents).unwrap();
        assert_eq!(pc.get_str("potion"), Some("minecraft:turtle_master"));
        assert_eq!(pc.get("custom_color").and_then(Tag::as_int), Some(0x336699));
        assert_eq!(pc.get_str("custom_name"), Some("elixir"));
        let ce = pc.get_list("custom_effects");
        assert_eq!(ce.len(), 1);
        assert_eq!(ce[0].get_str("id"), Some("minecraft:regeneration"));
        assert_eq!(ce[0].get_int_or("amplifier", 0), 2);
        assert_eq!(ce[0].get_int_or("duration", 0), 400);
        assert_eq!(dec.get_nbt(c.potion_duration_scale).and_then(Tag::as_float), Some(0.25));
    }

    #[test]
    fn dag_branching_27x4_fast_encode_eq_and_split_packets() {
        rine_data::init();
        let chest = rine_data::get().items.by_name("chest").unwrap().id;

        // 27^4 = 531,441 logical chests in a compact 4-node DAG.
        let mut cur = crate::stack::Stack::new(chest, 1);
        for _ in 0..4 {
            let slots = vec![cur.clone(); 27];
            let cc = crate::stack::Stack::build_container(&slots);
            let mut next = crate::stack::Stack::new(chest, 1);
            next.set_container(Arc::new(cc));
            cur = next;
        }
        let wire_est = cur.estimated_wire_size();
        assert!(wire_est > 2_000_000 && wire_est < MAX_ITEM_WIRE_BYTES, "wire_est={wire_est}");

        // Equality across identical DAG clones is O(1) via Arc::ptr_eq / hash.
        let clone = cur.clone();
        assert!(cur.same_kind(&clone));

        // Direct wire encoding + zlib framing succeeds well within protocol bounds.
        let mut buf = BytesMut::new();
        crate::out::write_stack(&mut buf, &cur);
        assert!(buf.len() < rine_protocol::frame::MAX_UNCOMPRESSED, "wire len={}", buf.len());
        let framed = rine_protocol::frame::encode_frame(&buf, 256);
        assert!(framed.0.len() < rine_protocol::frame::MAX_PACKET, "compressed={}", framed.0.len());

        // 27 copies of that 3.4 MiB chest in one container window (~91 MiB total) must auto-split
        // into per-slot packets that each stay strictly below Minecraft's 8 MiB uncompressed limit.
        let window_slots = vec![cur.clone(); 27];
        let pkts = crate::out::container_content_packets(1, 1, &window_slots, &crate::stack::Stack::EMPTY);
        assert_eq!(pkts.len(), 28, "1 base content + 27 split slot packets");
        for pk in &pkts {
            assert!(pk.len() < rine_protocol::frame::MAX_UNCOMPRESSED, "pkt len={}", pk.len());
            let f = rine_protocol::frame::encode_frame(pk, 256);
            assert!(f.0.len() < rine_protocol::frame::MAX_PACKET, "framed len={}", f.0.len());
        }
    }

    #[test]
    fn extreme_27x6_bomb_is_bounded_and_fast() {
        rine_data::init();
        let chest = rine_data::get().items.by_name("chest").unwrap().id;

        // 27^6 = 387,420,489 logical chests (~2.46 GiB if expanded).
        let mut cur = crate::stack::Stack::new(chest, 1);
        for _ in 0..6 {
            let slots = vec![cur.clone(); 27];
            let cc = crate::stack::Stack::build_container(&slots);
            let mut next = crate::stack::Stack::new(chest, 1);
            next.set_container(Arc::new(cc));
            cur = next;
        }
        assert!(cur.estimated_wire_size() > MAX_ITEM_WIRE_BYTES);

        // Wire encoding skips oversized component in O(1) without allocating gigabytes.
        let mut buf = BytesMut::new();
        crate::out::write_stack(&mut buf, &cur);
        assert!(buf.len() < 64, "oversized bomb component must be skipped, got {} bytes", buf.len());

        // NBT conversion stops cleanly at DEFAULT_NBT_BUDGET without OOM.
        let mut budget = 10_000usize;
        let _nbt = cur.to_nbt_budgeted(&mut budget);
        assert!(budget < 10_000);
    }

    #[test]
    #[ignore]
    fn bench_nested_chest_recursion() {
        rine_data::init();
        let chest = rine_data::get().items.by_name("chest").unwrap().id;
        let t0 = std::time::Instant::now();
        let mut cur5 = crate::stack::Stack::new(chest, 1);
        for _ in 0..6 {
            let cc = crate::stack::Stack::build_container(&vec![cur5.clone(); 5]);
            let mut next = crate::stack::Stack::new(chest, 1);
            next.set_container(Arc::new(cc));
            cur5 = next;
        }
        let build_5x6 = t0.elapsed();
        let t1 = std::time::Instant::now();
        let mut buf = BytesMut::new();
        for _ in 0..100 {
            buf.clear();
            crate::out::write_stack(&mut buf, &cur5);
        }
        let enc_5x6_100 = t1.elapsed();
        let len_5x6 = buf.len();

        let t2 = std::time::Instant::now();
        let mut cur27 = crate::stack::Stack::new(chest, 1);
        for _ in 0..4 {
            let cc = crate::stack::Stack::build_container(&vec![cur27.clone(); 27]);
            let mut next = crate::stack::Stack::new(chest, 1);
            next.set_container(Arc::new(cc));
            cur27 = next;
        }
        let build_27x4 = t2.elapsed();
        let t3 = std::time::Instant::now();
        buf.clear();
        crate::out::write_stack(&mut buf, &cur27);
        let enc_27x4 = t3.elapsed();
        let len_27x4 = buf.len();
        let t4 = std::time::Instant::now();
        let framed_27x4 = rine_protocol::frame::encode_frame(&buf, 256);
        let comp_27x4 = t4.elapsed();

        let t5 = std::time::Instant::now();
        let mut cur_bomb = cur27.clone();
        for _ in 0..2 {
            let cc = crate::stack::Stack::build_container(&vec![cur_bomb.clone(); 27]);
            let mut next = crate::stack::Stack::new(chest, 1);
            next.set_container(Arc::new(cc));
            cur_bomb = next;
        }
        buf.clear();
        crate::out::write_stack(&mut buf, &cur_bomb);
        let bomb_27x6 = t5.elapsed();
        println!(
            "5^6 (15,625 chests, {len_5x6} B): build={build_5x6:?}, 100x encode={enc_5x6_100:?}\n\
             27^4 (531,441 chests, {len_27x4} B -> {} B zlib): build={build_27x4:?}, encode={enc_27x4:?}, zlib={comp_27x4:?}\n\
             27^6 (387M chests bomb): build+guarded_encode={bomb_27x6:?} (wire={} B)",
            framed_27x4.0.len(),
            buf.len()
        );
    }

    #[test]
    fn wire_round_trip_all_behavior_components() {
        rine_data::init();
        use super::super::item_behavior::{
            blocks_attacks_override, consumable_override, death_protection_override,
            equippable_override, food_override, use_cooldown_override, use_remainder_override,
            weapon_disable_blocking_seconds, ComponentOverride, ConsumeAnim,
        };
        let c = ids();
        let mut p = ComponentPatch::default();
        p.set_nbt(
            c.food,
            Tag::compound()
                .with("nutrition", Tag::Int(8))
                .with("saturation", Tag::Float(12.8))
                .with("can_always_eat", Tag::bool(true)),
        );
        p.set_nbt(
            c.consumable,
            Tag::compound()
                .with("consume_seconds", Tag::Float(0.5))
                .with("animation", Tag::String("drink".into()))
                .with("sound", Tag::String("minecraft:item.honey_bottle.drink".into()))
                .with("has_consume_particles", Tag::bool(false))
                .with(
                    "on_consume_effects",
                    Tag::List(vec![
                        Tag::compound()
                            .with("type", Tag::String("minecraft:apply_effects".into()))
                            .with(
                                "effects",
                                Tag::List(vec![Tag::compound()
                                    .with("id", Tag::String("minecraft:speed".into()))
                                    .with("duration", Tag::Int(200))
                                    .with("amplifier", Tag::Int(1))]),
                            )
                            .with("probability", Tag::Float(0.75)),
                        Tag::compound()
                            .with("type", Tag::String("minecraft:remove_effects".into()))
                            .with("effects", Tag::String("minecraft:poison".into())),
                        Tag::compound().with("type", Tag::String("minecraft:clear_all_effects".into())),
                        Tag::compound()
                            .with("type", Tag::String("minecraft:teleport_randomly".into()))
                            .with("diameter", Tag::Float(24.0))
                            .with("directional_particles", Tag::bool(false)),
                        Tag::compound()
                            .with("type", Tag::String("minecraft:play_sound".into()))
                            .with("sound", Tag::String("minecraft:entity.player.burp".into())),
                    ]),
                ),
        );
        p.set_nbt(
            c.use_remainder,
            Tag::compound()
                .with("id", Tag::String("minecraft:gold_nugget".into()))
                .with("count", Tag::Int(2)),
        );
        p.set_nbt(
            c.use_cooldown,
            Tag::compound()
                .with("seconds", Tag::Float(2.5))
                .with("cooldown_group", Tag::String("custom:snack".into())),
        );
        p.set_nbt(
            c.weapon,
            Tag::compound()
                .with("item_damage_per_attack", Tag::Int(2))
                .with("disable_blocking_for_seconds", Tag::Float(3.5)),
        );
        p.set_nbt(
            c.equippable,
            Tag::compound()
                .with("slot", Tag::String("head".into()))
                .with("equip_sound", Tag::String("minecraft:item.armor.equip_diamond".into()))
                .with("asset_id", Tag::String("minecraft:diamond".into()))
                .with("allowed_entities", Tag::List(vec![Tag::String("minecraft:player".into())]))
                .with("swappable", Tag::bool(true)),
        );
        p.set_nbt(
            c.death_protection,
            Tag::compound().with(
                "death_effects",
                Tag::List(vec![
                    Tag::compound().with("type", Tag::String("minecraft:clear_all_effects".into())),
                    Tag::compound()
                        .with("type", Tag::String("minecraft:play_sound".into()))
                        .with("sound", Tag::String("minecraft:item.totem.use".into())),
                ]),
            ),
        );
        p.set_nbt(
            c.blocks_attacks,
            Tag::compound()
                .with("block_delay_seconds", Tag::Float(0.25))
                .with("disable_cooldown_scale", Tag::Float(0.5))
                .with(
                    "damage_reductions",
                    Tag::List(vec![Tag::compound()
                        .with("horizontal_blocking_angle", Tag::Float(60.0))
                        .with("base", Tag::Float(2.0))
                        .with("factor", Tag::Float(0.5))]),
                )
                .with(
                    "item_damage",
                    Tag::compound()
                        .with("threshold", Tag::Float(2.0))
                        .with("base", Tag::Float(1.0))
                        .with("factor", Tag::Float(0.5)),
                )
                .with("bypassed_by", Tag::String("#minecraft:bypasses_shield".into()))
                .with("block_sound", Tag::String("minecraft:item.shield.block".into()))
                .with("disabled_sound", Tag::String("minecraft:item.shield.break".into())),
        );

        // Non-delimited wire round-trip (`DataComponentPatch.STREAM_CODEC`)
        let mut buf = BytesMut::new();
        write_patch(&mut buf, 0, Some(&p));
        let mut r = Reader::new(&buf);
        let (_dmg, dec) = read_patch_inline(&mut r, 0).expect("decode inline patch");
        assert_eq!(r.remaining(), 0, "trailing bytes after inline patch decode");
        let dec = dec.expect("non-empty decoded patch");

        // Delimited wire round-trip (`DataComponentPatch.DELIMITED_STREAM_CODEC`)
        let mut del = BytesMut::new();
        p.encode_delimited_for_test(&mut del, |body, ty, val| encode_value(body, ty, val, 0));
        let mut dr = Reader::new(&del);
        let (_ddmg, ddec) = read_delimited_patch(&mut dr).expect("decode delimited patch");
        assert_eq!(dr.remaining(), 0, "trailing bytes after delimited patch decode");
        assert!(ddec.is_some());

        let ComponentOverride::Custom(food) = food_override(Some(&dec)) else { panic!("food") };
        assert_eq!(food.nutrition, 8);
        assert!((food.saturation - 12.8).abs() < 1e-4);
        assert!(food.can_always_eat);

        let ComponentOverride::Custom(cons) = consumable_override(Some(&dec)) else { panic!("consumable") };
        assert_eq!(cons.consume_ticks(), 10);
        assert_eq!(cons.animation, ConsumeAnim::Drink);
        assert!(!cons.has_consume_particles);
        assert_eq!(cons.on_consume_effects.len(), 5);

        let ComponentOverride::Custom(rem) = use_remainder_override(Some(&dec)) else { panic!("use_remainder") };
        assert_eq!(rem.count, 2);

        let ComponentOverride::Custom(cd) = use_cooldown_override(Some(&dec)) else { panic!("use_cooldown") };
        assert_eq!(cd.ticks(), 50);
        assert_eq!(cd.cooldown_group.as_deref(), Some("custom:snack"));

        assert_eq!(weapon_disable_blocking_seconds(Some(&dec)), Some(3.5));

        let ComponentOverride::Custom(eq) = equippable_override(Some(&dec)) else { panic!("equippable") };
        assert_eq!(eq.player_slot, Some(5));
        assert!(eq.swappable);
        assert!(eq.allows_player);

        let ComponentOverride::Custom(dp) = death_protection_override(Some(&dec)) else { panic!("death_protection") };
        assert_eq!(dp.len(), 2);

        let ComponentOverride::Custom(ba) = blocks_attacks_override(Some(&dec)) else { panic!("blocks_attacks") };
        assert_eq!(ba.block_delay_ticks(), 5);
        assert_eq!(ba.disable_blocking_for_ticks(5.0), 50);
        assert!(ba.is_bypassed_by("starve"));
        assert!(!ba.is_bypassed_by("mob_attack"));
        assert!((ba.resolve_blocked_damage("mob_attack", 10.0, 0.0) - 7.0).abs() < 1e-4);
        assert_eq!(ba.resolve_blocked_damage("mob_attack", 10.0, 70.0_f64.to_radians()), 0.0);
        assert_eq!(ba.item_damage.apply(1.5), 0);
        assert_eq!(ba.item_damage.apply(7.0), 4);
    }

    #[test]
    fn armor_trim_and_provides_trim_material_wire_round_trip() {
        rine_data::init();
        let c = ids();
        let mut p = ComponentPatch::default();
        p.set_nbt(
            c.trim,
            Tag::compound()
                .with("material", Tag::String("minecraft:amethyst".into()))
                .with("pattern", Tag::String("minecraft:ward".into())),
        );
        p.set_nbt(c.provides_trim_material, Tag::String("minecraft:diamond".into()));

        let mut buf = BytesMut::new();
        write_patch(&mut buf, 0, Some(&p));
        let mut r = Reader::new(&buf);
        let (dmg, dec) = read_patch_inline(&mut r, 0).expect("decode inline trim patch");
        assert_eq!(r.remaining(), 0);
        assert_eq!(dmg, 0);
        let dec = dec.expect("non-empty patch");
        let trim = dec.get_nbt(c.trim).expect("trim decoded");
        assert_eq!(trim.get_str("material"), Some("minecraft:amethyst"));
        assert_eq!(trim.get_str("pattern"), Some("minecraft:ward"));
        assert_eq!(dec.get_nbt(c.provides_trim_material), Some(&Tag::String("minecraft:diamond".into())));

        let mut del = BytesMut::new();
        p.encode_delimited_for_test(&mut del, |body, ty, val| encode_value(body, ty, val, 0));
        let mut dr = Reader::new(&del);
        let (ddmg, ddec) = read_delimited_patch(&mut dr).expect("decode delimited trim patch");
        assert_eq!(dr.remaining(), 0);
        assert_eq!(ddmg, 0);
        let ddec = ddec.expect("non-empty delimited patch");
        assert_eq!(ddec.get_nbt(c.trim).and_then(|t| t.get_str("pattern")), Some("minecraft:ward"));
    }

    #[test]
    fn jukebox_playable_wire_round_trip() {
        rine_data::init();
        let c = ids();
        // Registry song holder
        let mut p = ComponentPatch::default();
        p.set_nbt(c.jukebox_playable, Tag::String("minecraft:cat".into()));
        let mut buf = BytesMut::new();
        write_patch(&mut buf, 0, Some(&p));
        let mut r = Reader::new(&buf);
        let (_dmg, dec) = read_patch_inline(&mut r, 0).expect("decode jukebox_playable holder");
        assert_eq!(r.remaining(), 0);
        assert_eq!(
            dec.as_ref().and_then(|d| d.get_nbt(c.jukebox_playable)),
            Some(&Tag::String("minecraft:cat".into()))
        );

        // Direct inline JukeboxSong
        let mut p2 = ComponentPatch::default();
        p2.set_nbt(
            c.jukebox_playable,
            Tag::compound()
                .with("sound_event", Tag::String("minecraft:music_disc.pigstep".into()))
                .with("description", Tag::String("Custom".into()))
                .with("length_in_seconds", Tag::Float(42.5))
                .with("comparator_output", Tag::Int(9)),
        );
        let mut buf2 = BytesMut::new();
        write_patch(&mut buf2, 0, Some(&p2));
        let mut r2 = Reader::new(&buf2);
        let (_dmg2, dec2) = read_patch_inline(&mut r2, 0).expect("decode direct jukebox_playable");
        assert_eq!(r2.remaining(), 0);
        let tag = dec2.as_ref().and_then(|d| d.get_nbt(c.jukebox_playable)).expect("direct tag");
        assert_eq!(tag.get_str("sound_event"), Some("minecraft:music_disc.pigstep"));
        assert_eq!(tag.get("length_in_seconds"), Some(&Tag::Float(42.5)));
        assert_eq!(tag.get("comparator_output"), Some(&Tag::Int(9)));
    }

    #[test]
    fn painting_variant_wire_round_trip() {
        rine_data::init();
        let c = ids();
        let mut p = ComponentPatch::default();
        p.set_nbt(c.painting_variant, Tag::String("minecraft:kebab".into()));
        let mut buf = BytesMut::new();
        write_patch(&mut buf, 0, Some(&p));
        let mut r = Reader::new(&buf);
        let (_dmg, dec) = read_patch_inline(&mut r, 0).expect("decode painting_variant");
        assert_eq!(r.remaining(), 0);
        assert_eq!(
            dec.as_ref().and_then(|d| d.get_nbt(c.painting_variant)),
            Some(&Tag::String("minecraft:kebab".into()))
        );
    }
}
