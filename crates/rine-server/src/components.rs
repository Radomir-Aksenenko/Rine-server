//! ItemStack data components (`DataComponentPatch`, vanilla 26.3).
//!
//! Stores non-damage component patches on `Stack` with both canonical NBT
//! representation (for gameplay inspection, commands, block entities and disk
//! persistence) and an opaque wire-bytes fallback (so any exotic component
//! received from a creative client round-trips over the network losslessly).

use bytes::{Bytes, BytesMut};
use rine_protocol::nbt::{self, Tag};
use rine_protocol::{ProtoError, Reader, Writer};
use std::sync::OnceLock;

const MAX_DEPTH: u8 = 8;
const MAX_PATCH_ENTRIES: i32 = 256;

/// DyeColor registry order (`DyeColor.values()`).
pub const DYE_COLORS: [&str; 16] = [
    "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray",
    "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black",
];

const RARITIES: [&str; 4] = ["common", "uncommon", "rare", "epic"];
const FW_SHAPES: [&str; 5] = ["small_ball", "large_ball", "star", "creeper", "burst"];

/// Cached `minecraft:data_component_type` registry ids resolved once at startup.
pub struct ComponentIds {
    pub custom_data: u32,
    pub max_stack_size: u32,
    pub max_damage: u32,
    pub damage: u32,
    pub unbreakable: u32,
    pub custom_name: u32,
    pub minimum_attack_charge: u32,
    pub item_name: u32,
    pub item_model: u32,
    pub lore: u32,
    pub rarity: u32,
    pub enchantments: u32,
    pub repair_cost: u32,
    pub creative_slot_lock: u32,
    pub enchantment_glint_override: u32,
    pub intangible_projectile: u32,
    pub glider: u32,
    pub tooltip_style: u32,
    pub additional_trade_cost: u32,
    pub stored_enchantments: u32,
    pub dye: u32,
    pub dyed_color: u32,
    pub map_id: u32,
    pub map_decorations: u32,
    pub map_post_processing: u32,
    pub charged_projectiles: u32,
    pub bundle_contents: u32,
    pub potion_contents: u32,
    pub potion_duration_scale: u32,
    pub instrument: u32,
    pub writable_book_content: u32,
    pub written_book_content: u32,
    pub debug_stick_state: u32,
    pub entity_data: u32,
    pub bucket_entity_data: u32,
    pub block_entity_data: u32,
    pub ominous_bottle_amplifier: u32,
    pub recipes: u32,
    pub firework_explosion: u32,
    pub fireworks: u32,
    pub note_block_sound: u32,
    pub base_color: u32,
    pub pot_decorations: u32,
    pub container: u32,
    pub block_state: u32,
    pub lock: u32,
    pub container_loot: u32,
    pub wolf_collar: u32,
    pub tropical_fish_base_color: u32,
    pub tropical_fish_pattern_color: u32,
    pub cat_collar: u32,
    pub sheep_color: u32,
    pub shulker_color: u32,
    pub sign_text_front: u32,
    pub sign_text_back: u32,
    pub waxed: u32,
    pub cushion_color: u32,
}

pub fn ids() -> &'static ComponentIds {
    static IDS: OnceLock<ComponentIds> = OnceLock::new();
    IDS.get_or_init(|| {
        let reg = rine_data::get().registries.reg("minecraft:data_component_type");
        let get = |k: &str| reg.id(k).unwrap_or(u32::MAX);
        ComponentIds {
            custom_data: get("minecraft:custom_data"),
            max_stack_size: get("minecraft:max_stack_size"),
            max_damage: get("minecraft:max_damage"),
            damage: get("minecraft:damage"),
            unbreakable: get("minecraft:unbreakable"),
            custom_name: get("minecraft:custom_name"),
            minimum_attack_charge: get("minecraft:minimum_attack_charge"),
            item_name: get("minecraft:item_name"),
            item_model: get("minecraft:item_model"),
            lore: get("minecraft:lore"),
            rarity: get("minecraft:rarity"),
            enchantments: get("minecraft:enchantments"),
            repair_cost: get("minecraft:repair_cost"),
            creative_slot_lock: get("minecraft:creative_slot_lock"),
            enchantment_glint_override: get("minecraft:enchantment_glint_override"),
            intangible_projectile: get("minecraft:intangible_projectile"),
            glider: get("minecraft:glider"),
            tooltip_style: get("minecraft:tooltip_style"),
            additional_trade_cost: get("minecraft:additional_trade_cost"),
            stored_enchantments: get("minecraft:stored_enchantments"),
            dye: get("minecraft:dye"),
            dyed_color: get("minecraft:dyed_color"),
            map_id: get("minecraft:map_id"),
            map_decorations: get("minecraft:map_decorations"),
            map_post_processing: get("minecraft:map_post_processing"),
            charged_projectiles: get("minecraft:charged_projectiles"),
            bundle_contents: get("minecraft:bundle_contents"),
            potion_contents: get("minecraft:potion_contents"),
            potion_duration_scale: get("minecraft:potion_duration_scale"),
            instrument: get("minecraft:instrument"),
            writable_book_content: get("minecraft:writable_book_content"),
            written_book_content: get("minecraft:written_book_content"),
            debug_stick_state: get("minecraft:debug_stick_state"),
            entity_data: get("minecraft:entity_data"),
            bucket_entity_data: get("minecraft:bucket_entity_data"),
            block_entity_data: get("minecraft:block_entity_data"),
            ominous_bottle_amplifier: get("minecraft:ominous_bottle_amplifier"),
            recipes: get("minecraft:recipes"),
            firework_explosion: get("minecraft:firework_explosion"),
            fireworks: get("minecraft:fireworks"),
            note_block_sound: get("minecraft:note_block_sound"),
            base_color: get("minecraft:base_color"),
            pot_decorations: get("minecraft:pot_decorations"),
            container: get("minecraft:container"),
            block_state: get("minecraft:block_state"),
            lock: get("minecraft:lock"),
            container_loot: get("minecraft:container_loot"),
            wolf_collar: get("minecraft:wolf/collar"),
            tropical_fish_base_color: get("minecraft:tropical_fish/base_color"),
            tropical_fish_pattern_color: get("minecraft:tropical_fish/pattern_color"),
            cat_collar: get("minecraft:cat/collar"),
            sheep_color: get("minecraft:sheep/color"),
            shulker_color: get("minecraft:shulker/color"),
            sign_text_front: get("minecraft:sign_text_front"),
            sign_text_back: get("minecraft:sign_text_back"),
            waxed: get("minecraft:waxed"),
            cushion_color: get("minecraft:cushion/color"),
        }
    })
}

/// Value of an added data component in a `ComponentPatch`.
#[derive(Clone, Debug)]
pub enum ComponentVal {
    Nbt(Tag),
    Wire(Bytes),
}

fn tags_eq(a: &Tag, b: &Tag) -> bool {
    match (a, b) {
        (Tag::Byte(x), Tag::Byte(y)) => x == y,
        (Tag::Short(x), Tag::Short(y)) => x == y,
        (Tag::Int(x), Tag::Int(y)) => x == y,
        (Tag::Long(x), Tag::Long(y)) => x == y,
        (Tag::Float(x), Tag::Float(y)) => x.to_bits() == y.to_bits(),
        (Tag::Double(x), Tag::Double(y)) => x.to_bits() == y.to_bits(),
        (Tag::ByteArray(x), Tag::ByteArray(y)) => x == y,
        (Tag::String(x), Tag::String(y)) => x == y,
        (Tag::IntArray(x), Tag::IntArray(y)) => x == y,
        (Tag::LongArray(x), Tag::LongArray(y)) => x == y,
        (Tag::List(x), Tag::List(y)) => x.len() == y.len() && x.iter().zip(y).all(|(u, v)| tags_eq(u, v)),
        (Tag::Compound(x), Tag::Compound(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.iter().find(|(k2, _)| k2 == k).is_some_and(|(_, v2)| tags_eq(v, v2)))
        }
        _ => false,
    }
}

impl PartialEq for ComponentVal {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (ComponentVal::Nbt(a), ComponentVal::Nbt(b)) => tags_eq(a, b),
            (ComponentVal::Wire(a), ComponentVal::Wire(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for ComponentVal {}

/// Sparse component patch stored on `Stack` (everything except positive `minecraft:damage`,
/// which lives inline on `Stack.damage` for zero-allocation wear updates).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComponentPatch {
    pub added: Vec<(u32, ComponentVal)>,
    pub removed: Vec<u32>,
}

impl ComponentPatch {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty()
    }

    pub fn get(&self, ty: u32) -> Option<&ComponentVal> {
        self.added.binary_search_by_key(&ty, |(k, _)| *k).ok().map(|i| &self.added[i].1)
    }

    pub fn get_nbt(&self, ty: u32) -> Option<&Tag> {
        match self.get(ty)? {
            ComponentVal::Nbt(t) => Some(t),
            ComponentVal::Wire(_) => None,
        }
    }

    pub fn is_removed(&self, ty: u32) -> bool {
        self.removed.binary_search(&ty).is_ok()
    }

    pub fn set(&mut self, ty: u32, val: ComponentVal) {
        if let Ok(i) = self.removed.binary_search(&ty) {
            self.removed.remove(i);
        }
        match self.added.binary_search_by_key(&ty, |(k, _)| *k) {
            Ok(i) => self.added[i].1 = val,
            Err(i) => self.added.insert(i, (ty, val)),
        }
    }

    pub fn set_nbt(&mut self, ty: u32, tag: Tag) {
        self.set(ty, ComponentVal::Nbt(tag));
    }

    pub fn remove(&mut self, ty: u32) {
        if let Ok(i) = self.added.binary_search_by_key(&ty, |(k, _)| *k) {
            self.added.remove(i);
        }
        if let Err(i) = self.removed.binary_search(&ty) {
            self.removed.insert(i, ty);
        }
    }

    pub fn clear(&mut self, ty: u32) {
        if let Ok(i) = self.added.binary_search_by_key(&ty, |(k, _)| *k) {
            self.added.remove(i);
        }
        if let Ok(i) = self.removed.binary_search(&ty) {
            self.removed.remove(i);
        }
    }
}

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

    // Pre-encode added components into a scratch buffer so the written count always matches.
    let mut scratch = BytesMut::new();
    let mut added_count = 0i32;
    if has_damage {
        scratch.w_varint(c.damage as i32);
        scratch.w_varint(damage as i32);
        added_count += 1;
    }
    let mut item_buf = BytesMut::new();
    for (ty, val) in &p.added {
        if *ty == c.damage {
            continue;
        }
        item_buf.clear();
        if encode_value(&mut item_buf, *ty, val, 0) {
            scratch.w_varint(*ty as i32);
            scratch.w_slice(&item_buf);
            added_count += 1;
        }
    }
    b.w_varint(added_count);
    b.w_varint(p.removed.len() as i32);
    b.w_slice(&scratch);
    for &ty in &p.removed {
        b.w_varint(ty as i32);
    }
}

/// Encodes `ItemStackTemplate.STREAM_CODEC`: item id (VarInt), count (VarInt), patch.
pub fn write_item_stack_template(b: &mut BytesMut, item: u32, count: i32, damage: u16, patch: Option<&ComponentPatch>) {
    b.w_varint(item as i32);
    b.w_varint(count.max(1));
    write_patch(b, damage, patch);
}

fn nbt_item_parts(t: &Tag) -> Option<(u32, i32, u16, Option<ComponentPatch>)> {
    let reg = rine_data::get().registries.reg("minecraft:item");
    if let Tag::String(s) = t {
        let item = reg.id_with_default_ns(s)?;
        return (item != 0).then_some((item, 1, 0, None));
    }
    let item = reg.id_with_default_ns(t.get_str("id")?)?;
    let count = t.get_int_or("count", 1);
    if item == 0 || !(1..=99).contains(&count) {
        return None;
    }
    let (damage, patch) = t.get("components").map(patch_from_nbt).unwrap_or((0, None));
    Some((item, count, damage, patch))
}

fn item_parts_to_nbt(item: u32, count: i32, damage: u16, patch: Option<&ComponentPatch>) -> Tag {
    let reg = rine_data::get().registries.reg("minecraft:item");
    let mut c = Tag::compound()
        .with("id", Tag::String(reg.name(item).unwrap_or("minecraft:air").to_string()))
        .with("count", Tag::Int(count));
    if let Some(comps) = patch_to_nbt(damage, patch) {
        c.put("components", comps);
    }
    c
}

fn encode_value(b: &mut BytesMut, ty: u32, val: &ComponentVal, depth: u8) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    match val {
        ComponentVal::Wire(raw) => {
            b.w_slice(raw);
            true
        }
        ComponentVal::Nbt(tag) => encode_nbt_value(b, ty, tag, depth),
    }
}

fn encode_nbt_value(b: &mut BytesMut, ty: u32, tag: &Tag, depth: u8) -> bool {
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
        return encode_container(b, tag, depth);
    }
    if ty == c.bundle_contents || ty == c.charged_projectiles {
        let Tag::List(items) = tag else { return false };
        let stacks: Vec<(u32, i32, u16, Option<ComponentPatch>)> = items.iter().filter_map(nbt_item_parts).take(256).collect();
        b.w_varint(stacks.len() as i32);
        for (item, count, dmg, patch) in &stacks {
            write_item_stack_template(b, *item, *count, *dmg, patch.as_ref());
        }
        return true;
    }
    if ty == c.pot_decorations {
        let Tag::List(items) = tag else { return false };
        for i in 0..4 {
            match items.get(i).and_then(nbt_item_parts) {
                Some((item, count, dmg, patch)) => {
                    b.w_bool(true);
                    write_item_stack_template(b, item, count, dmg, patch.as_ref());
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
    false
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

fn encode_container(b: &mut BytesMut, tag: &Tag, depth: u8) -> bool {
    if depth >= MAX_DEPTH {
        return false;
    }
    let Tag::List(entries) = tag else { return false };
    let mut max_slot: Option<usize> = None;
    let mut parsed: Vec<(usize, (u32, i32, u16, Option<ComponentPatch>))> = Vec::with_capacity(entries.len());
    for e in entries {
        let Some(slot) = e.get("slot").and_then(|t| t.as_int()) else { continue };
        if !(0..256).contains(&slot) {
            continue;
        }
        let Some(item_tag) = e.get("item") else { continue };
        let Some(parts) = nbt_item_parts(item_tag) else { continue };
        let s = slot as usize;
        max_slot = Some(max_slot.map_or(s, |m| m.max(s)));
        parsed.push((s, parts));
    }
    let Some(last) = max_slot else {
        b.w_varint(0);
        return true;
    };
    let len = (last + 1).min(256);
    let mut slots: Vec<Option<(u32, i32, u16, Option<ComponentPatch>)>> = vec![None; len];
    for (s, st) in parsed {
        if s < len {
            slots[s] = Some(st);
        }
    }
    b.w_varint(len as i32);
    for opt in &slots {
        match opt {
            Some((item, count, dmg, patch)) => {
                b.w_bool(true);
                write_item_stack_template(b, *item, *count, *dmg, patch.as_ref());
            }
            None => b.w_bool(false),
        }
    }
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
        if let Ok(Some(tag)) = decode_nbt_value(&mut br, ty, 0) {
            if br.pos == body.len() {
                patch.set_nbt(ty, tag);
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

fn read_patch_inline(r: &mut Reader, depth: u8) -> Result<(u16, Option<ComponentPatch>), ProtoError> {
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
        let Some(tag) = decode_nbt_value(r, ty, depth)? else {
            return Err(ProtoError::Invalid("unsupported nested component"));
        };
        patch.set_nbt(ty, tag);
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

fn read_item_stack_template_nbt(r: &mut Reader, depth: u8) -> Result<Tag, ProtoError> {
    let item = r.varint()?;
    let count = r.varint()?;
    if item < 0 || count <= 0 {
        return Err(ProtoError::Invalid("invalid item stack template"));
    }
    let (damage, patch) = read_patch_inline(r, depth + 1)?;
    Ok(item_parts_to_nbt(item as u32, count.min(99), damage, patch.as_ref()))
}

fn decode_nbt_value(r: &mut Reader, ty: u32, depth: u8) -> Result<Option<Tag>, ProtoError> {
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
    if ty == c.container {
        let n = r.varint()?;
        if !(0..=256).contains(&n) {
            return Err(ProtoError::Invalid("container length"));
        }
        let mut entries = Vec::new();
        for slot in 0..n {
            if r.bool()? {
                let item_nbt = read_item_stack_template_nbt(r, depth)?;
                entries.push(Tag::compound().with("slot", Tag::Int(slot)).with("item", item_nbt));
            }
        }
        return Ok(Some(Tag::List(entries)));
    }
    if ty == c.bundle_contents || ty == c.charged_projectiles {
        let n = r.varint()?;
        if !(0..=256).contains(&n) {
            return Err(ProtoError::Invalid("bundle length"));
        }
        let mut list = Vec::with_capacity(n as usize);
        for _ in 0..n {
            list.push(read_item_stack_template_nbt(r, depth)?);
        }
        return Ok(Some(Tag::List(list)));
    }
    if ty == c.pot_decorations {
        let mut list = Vec::with_capacity(4);
        for _ in 0..4 {
            if r.bool()? {
                list.push(read_item_stack_template_nbt(r, depth)?);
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
    Ok(None)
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

// ---------------------------------------------------------------- NBT helpers

/// Encodes `damage` + `patch` into the vanilla `components` compound tag.
pub fn patch_to_nbt(damage: u16, patch: Option<&ComponentPatch>) -> Option<Tag> {
    let c = ids();
    let reg = rine_data::get().registries.reg("minecraft:data_component_type");
    let dmg_removed = patch.is_some_and(|p| p.is_removed(c.damage));
    let mut fields: Vec<(String, Tag)> = Vec::new();
    if damage > 0 && !dmg_removed {
        fields.push(("minecraft:damage".to_string(), Tag::Int(i32::from(damage))));
    }
    if let Some(p) = patch {
        for (ty, val) in &p.added {
            if *ty == c.damage {
                continue;
            }
            if let (Some(name), ComponentVal::Nbt(tag)) = (reg.name(*ty), val) {
                fields.push((name.to_string(), tag.clone()));
            }
        }
        for &ty in &p.removed {
            if let Some(name) = reg.name(ty) {
                fields.push((format!("!{name}"), Tag::compound()));
            }
        }
    }
    if fields.is_empty() { None } else { Some(Tag::Compound(fields)) }
}

/// Decodes a vanilla `components` compound tag into `(damage, Option<ComponentPatch>)`.
pub fn patch_from_nbt(tag: &Tag) -> (u16, Option<ComponentPatch>) {
    let Tag::Compound(fields) = tag else { return (0, None) };
    let c = ids();
    let reg = rine_data::get().registries.reg("minecraft:data_component_type");
    let mut damage = 0u16;
    let mut patch = ComponentPatch::default();
    for (k, v) in fields {
        if let Some(rest) = k.strip_prefix('!') {
            if let Some(ty) = reg.id_with_default_ns(rest) {
                patch.remove(ty);
            }
            continue;
        }
        let Some(ty) = reg.id_with_default_ns(k) else { continue };
        if ty == c.damage {
            damage = v.as_int().unwrap_or(0).clamp(0, u16::MAX as i32) as u16;
        } else {
            patch.set_nbt(ty, v.clone());
        }
    }
    let out = if patch.is_empty() { None } else { Some(patch) };
    (damage, out)
}

/// Builds a `ComponentPatch` from parsed command item components (`[(name, Option<Tag>)]`).
pub fn patch_from_cmd_args(comps: &[(String, Option<Tag>)]) -> Result<(u16, Option<ComponentPatch>), String> {
    let c = ids();
    let reg = rine_data::get().registries.reg("minecraft:data_component_type");
    let mut damage = 0u16;
    let mut patch = ComponentPatch::default();
    for (k, val) in comps {
        let Some(ty) = reg.id_with_default_ns(k) else {
            return Err(k.clone());
        };
        match val {
            None => {
                if ty == c.damage {
                    damage = 0;
                }
                patch.remove(ty);
            }
            Some(tag) => {
                if ty == c.damage {
                    damage = tag.as_int().unwrap_or(0).clamp(0, u16::MAX as i32) as u16;
                } else {
                    patch.set_nbt(ty, tag.clone());
                }
            }
        }
    }
    let out = if patch.is_empty() { None } else { Some(patch) };
    Ok((damage, out))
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
        patch.set_nbt(c.container, Tag::List(vec![Tag::compound().with("slot", Tag::Int(1)).with("item", inner_item.clone())]));
        patch.set_nbt(
            c.block_entity_data,
            Tag::compound().with("id", Tag::String("minecraft:barrel".into())).with("CustomFlag", Tag::Byte(1)),
        );

        let mut delimited = BytesMut::new();
        delimited.w_varint(patch.added.len() as i32);
        delimited.w_varint(0);
        for (ty, val) in &patch.added {
            let mut body = BytesMut::new();
            assert!(encode_value(&mut body, *ty, val, 0));
            delimited.w_varint(*ty as i32);
            delimited.w_varint(body.len() as i32);
            delimited.w_slice(&body);
        }
        let mut r = Reader::new(&delimited);
        let (dmg, decoded) = read_delimited_patch(&mut r).unwrap();
        assert_eq!(dmg, 0);
        assert_eq!(decoded.unwrap(), patch);
    }

    #[test]
    fn nbt_round_trip_preserves_components() {
        rine_data::init();
        let c = ids();
        let mut patch = ComponentPatch::default();
        patch.set_nbt(c.custom_name, Tag::String("Excalibur".into()));
        patch.set_nbt(c.enchantments, Tag::compound().with("minecraft:sharpness", Tag::Int(5)));
        patch.set_nbt(c.unbreakable, Tag::compound());
        let nbt = patch_to_nbt(12, Some(&patch)).unwrap();
        let (dmg, back) = patch_from_nbt(&nbt);
        assert_eq!(dmg, 12);
        assert_eq!(back.unwrap(), patch);
    }
}
