//! Vanilla 26.3 Anvil mechanics (`AnvilMenu`, `AnvilBlock`, `Enchantment`,
//! `ItemStack.isValidRepairItem`, `StringUtil.filterText`).
//!
//! All enchantment metadata, item enchantability masks, repair material groups,
//! default hover names, and anvil block damage transitions are precomputed once
//! into flat startup LUTs (`OnceLock`) for O(1), zero-allocation lookups.

use crate::components;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use std::sync::OnceLock;

/// `LevelEvent.SOUND_ANVIL_BROKEN`.
pub const SOUND_ANVIL_BROKEN: i32 = 1029;
/// `LevelEvent.SOUND_ANVIL_USED`.
pub const SOUND_ANVIL_USED: i32 = 1030;

/// `AnvilMenu.MAX_NAME_LENGTH`.
pub const MAX_NAME_LENGTH: usize = 50;
/// Vanilla maximum repair cost threshold (`>= 40` is "Too Expensive!" in survival).
pub const MAX_REPAIR_COST: i32 = 40;

#[derive(Clone, Copy, Debug, Default)]
struct EnchantSpec {
    max_level: u8,
    anvil_cost: u8,
    supported_bit: u8,
    exclusive_mask: u64,
    valid: bool,
}

struct AnvilLut {
    enchanted_book_id: u32,
    enchants: Vec<EnchantSpec>,
    enchant_names: Vec<&'static str>,
    item_enchantable_mask: Vec<u64>,
    item_repair_group: Vec<u8>,
    repair_material_mask: Vec<u32>,
    default_hover_name: Vec<&'static str>,
    anvil_flag: Vec<bool>,
    anvil_damage_next: Vec<u16>,
}

static LUT: OnceLock<AnvilLut> = OnceLock::new();

/// `(short_name, max_level, anvil_cost, supported_items_tag, exclusive_set_tag)`
/// extracted from `vanilla-data/generated/data/minecraft/enchantment/*.json` (26.3).
const ENCHANT_DEFS: &[(&str, u8, u8, &str, Option<&str>)] = &[
    ("aqua_affinity", 1, 4, "minecraft:enchantable/head_armor", None),
    ("bane_of_arthropods", 5, 2, "minecraft:enchantable/weapon", Some("minecraft:exclusive_set/damage")),
    ("binding_curse", 1, 8, "minecraft:enchantable/equippable", None),
    ("blast_protection", 4, 4, "minecraft:enchantable/armor", Some("minecraft:exclusive_set/armor")),
    ("breach", 4, 4, "minecraft:enchantable/mace", Some("minecraft:exclusive_set/damage")),
    ("channeling", 1, 8, "minecraft:enchantable/trident", None),
    ("density", 5, 2, "minecraft:enchantable/mace", Some("minecraft:exclusive_set/damage")),
    ("depth_strider", 3, 4, "minecraft:enchantable/foot_armor", Some("minecraft:exclusive_set/boots")),
    ("efficiency", 5, 1, "minecraft:enchantable/mining", None),
    ("feather_falling", 4, 2, "minecraft:enchantable/foot_armor", None),
    ("fire_aspect", 2, 4, "minecraft:enchantable/fire_aspect", None),
    ("fire_protection", 4, 2, "minecraft:enchantable/armor", Some("minecraft:exclusive_set/armor")),
    ("flame", 1, 4, "minecraft:enchantable/bow", None),
    ("fortune", 3, 4, "minecraft:enchantable/mining_loot", Some("minecraft:exclusive_set/mining")),
    ("frost_walker", 2, 4, "minecraft:enchantable/foot_armor", Some("minecraft:exclusive_set/boots")),
    ("impaling", 5, 4, "minecraft:enchantable/trident", Some("minecraft:exclusive_set/damage")),
    ("infinity", 1, 8, "minecraft:enchantable/bow", Some("minecraft:exclusive_set/bow")),
    ("knockback", 2, 2, "minecraft:enchantable/melee_weapon", None),
    ("looting", 3, 4, "minecraft:enchantable/melee_weapon", None),
    ("loyalty", 3, 2, "minecraft:enchantable/trident", None),
    ("luck_of_the_sea", 3, 4, "minecraft:enchantable/fishing", None),
    ("lunge", 3, 2, "minecraft:enchantable/lunge", None),
    ("lure", 3, 4, "minecraft:enchantable/fishing", None),
    ("mending", 1, 4, "minecraft:enchantable/durability", None),
    ("multishot", 1, 4, "minecraft:enchantable/crossbow", Some("minecraft:exclusive_set/crossbow")),
    ("piercing", 4, 1, "minecraft:enchantable/crossbow", Some("minecraft:exclusive_set/crossbow")),
    ("power", 5, 1, "minecraft:enchantable/bow", None),
    ("projectile_protection", 4, 2, "minecraft:enchantable/armor", Some("minecraft:exclusive_set/armor")),
    ("protection", 4, 1, "minecraft:enchantable/armor", Some("minecraft:exclusive_set/armor")),
    ("punch", 2, 4, "minecraft:enchantable/bow", None),
    ("quick_charge", 3, 2, "minecraft:enchantable/crossbow", None),
    ("respiration", 3, 4, "minecraft:enchantable/head_armor", None),
    ("riptide", 3, 4, "minecraft:enchantable/trident", Some("minecraft:exclusive_set/riptide")),
    ("sharpness", 5, 1, "minecraft:enchantable/sharp_weapon", Some("minecraft:exclusive_set/damage")),
    ("silk_touch", 1, 8, "minecraft:enchantable/mining_loot", Some("minecraft:exclusive_set/mining")),
    ("smite", 5, 2, "minecraft:enchantable/weapon", Some("minecraft:exclusive_set/damage")),
    ("soul_speed", 3, 8, "minecraft:enchantable/foot_armor", None),
    ("sweeping_edge", 3, 4, "minecraft:enchantable/sweeping", None),
    ("swift_sneak", 3, 8, "minecraft:enchantable/leg_armor", None),
    ("thorns", 3, 8, "minecraft:enchantable/armor", None),
    ("unbreaking", 3, 2, "minecraft:enchantable/durability", None),
    ("vanishing_curse", 1, 8, "minecraft:enchantable/vanishing", None),
    ("wind_burst", 3, 4, "minecraft:enchantable/mace", None),
];

/// Repair material group definitions (`ToolMaterial`, `ArmorMaterials`, `Items`).
/// Group index `g` (1-based) maps to bit `1u32 << (g - 1)` in `repair_material_mask`.
enum RepairSource {
    Tag(&'static str),
    Item(&'static str),
}

const REPAIR_GROUPS: &[RepairSource] = &[
    RepairSource::Tag("minecraft:wooden_tool_materials"),    // 1
    RepairSource::Tag("minecraft:stone_tool_materials"),     // 2
    RepairSource::Tag("minecraft:copper_tool_materials"),    // 3
    RepairSource::Tag("minecraft:iron_tool_materials"),      // 4
    RepairSource::Tag("minecraft:diamond_tool_materials"),   // 5
    RepairSource::Tag("minecraft:gold_tool_materials"),      // 6
    RepairSource::Tag("minecraft:netherite_tool_materials"), // 7
    RepairSource::Tag("minecraft:repairs_leather_armor"),    // 8
    RepairSource::Tag("minecraft:repairs_copper_armor"),     // 9
    RepairSource::Tag("minecraft:repairs_chain_armor"),      // 10
    RepairSource::Tag("minecraft:repairs_iron_armor"),       // 11
    RepairSource::Tag("minecraft:repairs_gold_armor"),       // 12
    RepairSource::Tag("minecraft:repairs_diamond_armor"),    // 13
    RepairSource::Tag("minecraft:repairs_netherite_armor"),  // 14
    RepairSource::Tag("minecraft:repairs_turtle_helmet"),    // 15
    RepairSource::Tag("minecraft:repairs_wolf_armor"),       // 16
    RepairSource::Item("minecraft:phantom_membrane"),        // 17 (elytra)
    RepairSource::Item("minecraft:breeze_rod"),              // 18 (mace)
];

fn repair_group_for_item(short_name: &str) -> u8 {
    match short_name {
        "wooden_sword" | "wooden_shovel" | "wooden_pickaxe" | "wooden_axe" | "wooden_hoe" | "wooden_spear" | "shield" => 1,
        "stone_sword" | "stone_shovel" | "stone_pickaxe" | "stone_axe" | "stone_hoe" | "stone_spear" => 2,
        "copper_sword" | "copper_shovel" | "copper_pickaxe" | "copper_axe" | "copper_hoe" | "copper_spear" => 3,
        "iron_sword" | "iron_shovel" | "iron_pickaxe" | "iron_axe" | "iron_hoe" | "iron_spear" => 4,
        "diamond_sword" | "diamond_shovel" | "diamond_pickaxe" | "diamond_axe" | "diamond_hoe" | "diamond_spear" => 5,
        "golden_sword" | "golden_shovel" | "golden_pickaxe" | "golden_axe" | "golden_hoe" | "golden_spear" => 6,
        "netherite_sword" | "netherite_shovel" | "netherite_pickaxe" | "netherite_axe" | "netherite_hoe" | "netherite_spear" => 7,
        "leather_helmet" | "leather_chestplate" | "leather_leggings" | "leather_boots" => 8,
        "copper_helmet" | "copper_chestplate" | "copper_leggings" | "copper_boots" => 9,
        "chainmail_helmet" | "chainmail_chestplate" | "chainmail_leggings" | "chainmail_boots" => 10,
        "iron_helmet" | "iron_chestplate" | "iron_leggings" | "iron_boots" => 11,
        "golden_helmet" | "golden_chestplate" | "golden_leggings" | "golden_boots" => 12,
        "diamond_helmet" | "diamond_chestplate" | "diamond_leggings" | "diamond_boots" => 13,
        "netherite_helmet" | "netherite_chestplate" | "netherite_leggings" | "netherite_boots" => 14,
        "turtle_helmet" => 15,
        "wolf_armor" => 16,
        "elytra" => 17,
        "mace" => 18,
        _ => 0,
    }
}

fn lut() -> &'static AnvilLut {
    LUT.get_or_init(|| {
        let data = rine_data::get();
        let item_count = data.items.items.len();
        let enchanted_book_id = data.items.by_name("minecraft:enchanted_book").map_or(u32::MAX, |i| i.id);

        // Build enchantability tag bitmasks per item.
        let mut sup_tags: Vec<&'static str> = Vec::new();
        for &(_, _, _, tag, _) in ENCHANT_DEFS {
            if !sup_tags.contains(&tag) {
                sup_tags.push(tag);
            }
        }
        let item_tags = data.registries.tags.get("minecraft:item");
        let mut item_enchantable_mask = vec![0u64; item_count];
        for (bit, &tag_name) in sup_tags.iter().enumerate() {
            if bit >= 64 {
                break;
            }
            if let Some(names) = item_tags.and_then(|t| t.get(tag_name)) {
                let mask = 1u64 << bit;
                for name in names {
                    if let Some(info) = data.items.by_name(name) {
                        if let Some(slot) = item_enchantable_mask.get_mut(info.id as usize) {
                            *slot |= mask;
                        }
                    }
                }
            }
        }

        // Build enchantment spec table indexed by `minecraft:enchantment` registry id.
        let ench_reg = data.registries.find("minecraft:enchantment");
        let ench_tags = data.registries.tags.get("minecraft:enchantment");
        let ench_len = ench_reg.map_or(0, |r| r.entries.len());
        let mut enchants = vec![EnchantSpec::default(); ench_len];
        let mut enchant_names = vec![""; ench_len];
        if let Some(reg) = ench_reg {
            for id in 0..ench_len {
                if let Some(name) = reg.name(id as u32) {
                    enchant_names[id] = name;
                }
            }
            for &(short, max_level, anvil_cost, sup_tag, excl_tag) in ENCHANT_DEFS {
                let Some(id) = reg.id_with_default_ns(short) else { continue };
                let supported_bit = sup_tags.iter().position(|&t| t == sup_tag).unwrap_or(63) as u8;
                let mut exclusive_mask = 0u64;
                if let Some(etag) = excl_tag {
                    if let Some(members) = ench_tags.and_then(|t| t.get(etag)) {
                        for m in members {
                            if let Some(mid) = reg.id_with_default_ns(m) {
                                if (mid as usize) < 64 {
                                    exclusive_mask |= 1u64 << mid;
                                }
                            }
                        }
                    }
                }
                if let Some(spec) = enchants.get_mut(id as usize) {
                    *spec = EnchantSpec {
                        max_level,
                        anvil_cost,
                        supported_bit,
                        exclusive_mask,
                        valid: true,
                    };
                }
            }
        }

        // Build repair material tables.
        let mut item_repair_group = vec![0u8; item_count];
        let mut default_hover_name = vec![""; item_count];
        for id in 0..item_count {
            if let Some(info) = data.items.get(id as u32) {
                let short = info.name.strip_prefix("minecraft:").unwrap_or(info.name.as_str());
                item_repair_group[id] = repair_group_for_item(short);
                let item_key = format!("item.minecraft.{short}");
                let block_key = format!("block.minecraft.{short}");
                if let Some(tr) = rine_command::lang::translate(&item_key)
                    .or_else(|| rine_command::lang::translate(&block_key))
                {
                    default_hover_name[id] = tr;
                }
            }
        }
        let mut repair_material_mask = vec![0u32; item_count];
        for (idx, src) in REPAIR_GROUPS.iter().enumerate() {
            let bit = 1u32 << idx;
            match *src {
                RepairSource::Tag(tag_name) => {
                    if let Some(names) = item_tags.and_then(|t| t.get(tag_name)) {
                        for name in names {
                            if let Some(info) = data.items.by_name(name) {
                                if let Some(slot) = repair_material_mask.get_mut(info.id as usize) {
                                    *slot |= bit;
                                }
                            }
                        }
                    }
                }
                RepairSource::Item(item_name) => {
                    if let Some(info) = data.items.by_name(item_name) {
                        if let Some(slot) = repair_material_mask.get_mut(info.id as usize) {
                            *slot |= bit;
                        }
                    }
                }
            }
        }

        // Build anvil block state LUT (`AnvilBlock.damage`).
        let blocks = &data.blocks;
        let state_len = blocks.states.len();
        let mut anvil_flag = vec![false; state_len];
        let mut anvil_damage_next = vec![0u16; state_len];
        let chipped_blk = blocks.block("minecraft:chipped_anvil");
        let damaged_blk = blocks.block("minecraft:damaged_anvil");
        for s in 0..state_len {
            let st = s as u16;
            let name = blocks.block_of(st).name.as_str();
            let short = name.strip_prefix("minecraft:").unwrap_or(name);
            let facing = blocks.get_prop(st, "facing").unwrap_or("north");
            match short {
                "anvil" => {
                    anvil_flag[s] = true;
                    if let Some(cb) = chipped_blk {
                        let base = cb.default_state as u16;
                        anvil_damage_next[s] = blocks.with_prop(base, "facing", facing).unwrap_or(base);
                    }
                }
                "chipped_anvil" => {
                    anvil_flag[s] = true;
                    if let Some(db) = damaged_blk {
                        let base = db.default_state as u16;
                        anvil_damage_next[s] = blocks.with_prop(base, "facing", facing).unwrap_or(base);
                    }
                }
                "damaged_anvil" => {
                    anvil_flag[s] = true;
                    anvil_damage_next[s] = u16::MAX; // breaks to air
                }
                _ => {}
            }
        }

        AnvilLut {
            enchanted_book_id,
            enchants,
            enchant_names,
            item_enchantable_mask,
            item_repair_group,
            repair_material_mask,
            default_hover_name,
            anvil_flag,
            anvil_damage_next,
        }
    })
}

/// Whether `state` belongs to `BlockTags.ANVIL` (`anvil`, `chipped_anvil`, `damaged_anvil`).
#[inline]
pub fn is_anvil_state(state: u16) -> bool {
    lut().anvil_flag.get(state as usize).copied().unwrap_or(false)
}

/// Vanilla `AnvilBlock.damage(BlockState)`: `anvil -> chipped_anvil -> damaged_anvil -> None`.
#[inline]
pub fn damage_anvil_state(state: u16) -> Option<u16> {
    let next = lut().anvil_damage_next.get(state as usize).copied().unwrap_or(0);
    if next == 0 || next == u16::MAX {
        None
    } else {
        Some(next)
    }
}

/// Vanilla `StringUtil.isAllowedChatCharacter(int)`.
#[inline]
fn is_allowed_chat_char(c: char) -> bool {
    c != '\u{00A7}' && (c as u32) >= 32 && (c as u32) != 127
}

/// Vanilla `AnvilMenu.validateName(String)`: filters disallowed chat chars and
/// enforces UTF-16 length `<= 50`.
pub fn validate_name(name: &str) -> Option<String> {
    let mut filtered = String::with_capacity(name.len().min(MAX_NAME_LENGTH * 3));
    let mut utf16_len = 0usize;
    for c in name.chars() {
        if is_allowed_chat_char(c) {
            utf16_len += c.len_utf16();
            if utf16_len > MAX_NAME_LENGTH {
                return None;
            }
            filtered.push(c);
        }
    }
    Some(filtered)
}

/// Vanilla `AnvilMenu.calculateIncreasedRepairCost(int)`.
#[inline]
pub fn calculate_increased_repair_cost(base_cost: i32) -> i32 {
    ((base_cost as i64) * 2 + 1).min(i32::MAX as i64) as i32
}

/// Result of `AnvilMenu.createResult()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnvilResult {
    pub output: Stack,
    pub cost: i32,
    pub repair_item_count_cost: i32,
    pub only_renaming: bool,
}

impl AnvilResult {
    const EMPTY: Self = Self {
        output: Stack::EMPTY,
        cost: 0,
        repair_item_count_cost: 0,
        only_renaming: false,
    };
}

/// Vanilla `ItemStack.getMaxDamage()` including `minecraft:max_damage` patch.
#[inline]
fn effective_max_damage(stack: &Stack) -> i32 {
    let c = components::ids();
    if stack.is_component_removed(c.max_damage) {
        return 0;
    }
    if let Some(Tag::Int(n)) = stack.component_nbt(c.max_damage) {
        return (*n).max(0);
    }
    rine_data::get().items.get(stack.item).map_or(0, |i| i.max_damage as i32)
}

/// Vanilla `ItemStack.isDamageableItem()`: `has(MAX_DAMAGE) && !has(UNBREAKABLE) && has(DAMAGE)`.
#[inline]
fn is_damageable(stack: &Stack) -> bool {
    let c = components::ids();
    effective_max_damage(stack) > 0
        && !stack.has_component(c.unbreakable)
        && !stack.is_component_removed(c.damage)
}

/// Vanilla `EnchantmentHelper.getComponentType(ItemStack)`.
#[inline]
fn enchant_component_type(stack: &Stack, book_id: u32) -> u32 {
    let c = components::ids();
    if stack.item == book_id {
        c.stored_enchantments
    } else {
        c.enchantments
    }
}

/// Vanilla `EnchantmentHelper.canStoreEnchantments(ItemStack)`.
#[inline]
fn can_store_enchantments(stack: &Stack, book_id: u32) -> bool {
    !stack.is_component_removed(enchant_component_type(stack, book_id))
}

/// Vanilla `ItemStack.has(DataComponents.STORED_ENCHANTMENTS)`.
#[inline]
fn has_stored_enchantments(stack: &Stack, book_id: u32) -> bool {
    let c = components::ids();
    if stack.is_component_removed(c.stored_enchantments) {
        return false;
    }
    stack.item == book_id || stack.has_component(c.stored_enchantments)
}

/// Vanilla `ItemStack.getOrDefault(DataComponents.REPAIR_COST, 0)`.
#[inline]
fn repair_cost_of(stack: &Stack) -> i32 {
    if stack.is_empty() {
        return 0;
    }
    let c = components::ids();
    stack.component_nbt(c.repair_cost).and_then(Tag::as_int).unwrap_or(0).max(0)
}

fn repair_item_matches_holder_set(tag: &Tag, item_id: u32) -> bool {
    let data = rine_data::get();
    let Some(item_info) = data.items.get(item_id) else {
        return false;
    };
    let item_full = item_info.name.as_str();
    let item_short = item_full.strip_prefix("minecraft:").unwrap_or(item_full);
    match tag {
        Tag::String(s) => {
            if let Some(t) = s.strip_prefix('#') {
                let t_short = t.strip_prefix("minecraft:").unwrap_or(t);
                data.registries.tag_contains("minecraft:item", t_short, item_short)
            } else {
                let s_short = s.strip_prefix("minecraft:").unwrap_or(s);
                s_short == item_short
            }
        }
        Tag::List(entries) => entries.iter().any(|e| repair_item_matches_holder_set(e, item_id)),
        _ => false,
    }
}

/// Vanilla `ItemStack.isValidRepairItem(ItemStack)`.
#[inline]
pub fn is_valid_repair_item(input: &Stack, addition: &Stack) -> bool {
    if input.is_empty() || addition.is_empty() {
        return false;
    }
    let c = components::ids();
    if input.is_component_removed(c.repairable) {
        return false;
    }
    if let Some(tag) = input.component_nbt(c.repairable) {
        let items_tag = match tag {
            Tag::Compound(_) => match tag.get("items") {
                Some(v) => v,
                None => return false,
            },
            other => other,
        };
        return repair_item_matches_holder_set(items_tag, addition.item);
    }
    let l = lut();
    let group = l.item_repair_group.get(input.item as usize).copied().unwrap_or(0);
    if group == 0 {
        return false;
    }
    let mask = l.repair_material_mask.get(addition.item as usize).copied().unwrap_or(0);
    (mask & (1u32 << (group - 1))) != 0
}

#[inline]
fn can_enchant(l: &AnvilLut, ench_id: u32, item_id: u32) -> bool {
    let Some(spec) = l.enchants.get(ench_id as usize) else { return false };
    if !spec.valid || spec.supported_bit >= 64 {
        return false;
    }
    let mask = l.item_enchantable_mask.get(item_id as usize).copied().unwrap_or(0);
    (mask & (1u64 << spec.supported_bit)) != 0
}

#[inline]
fn are_compatible(l: &AnvilLut, a: u32, b: u32) -> bool {
    if a == b {
        return false;
    }
    let sa = l.enchants.get(a as usize).copied().unwrap_or_default();
    let sb = l.enchants.get(b as usize).copied().unwrap_or_default();
    let a_excl_b = (b as usize) < 64 && (sa.exclusive_mask & (1u64 << b)) != 0;
    let b_excl_a = (a as usize) < 64 && (sb.exclusive_mask & (1u64 << a)) != 0;
    !a_excl_b && !b_excl_a
}

/// Read `(enchant_id, level)` pairs from `EnchantmentHelper.getEnchantmentsForCrafting`.
fn read_enchantments(stack: &Stack, book_id: u32) -> Vec<(u32, i32)> {
    if stack.is_empty() || stack.patch.is_none() {
        return Vec::new();
    }
    let ty = enchant_component_type(stack, book_id);
    let Some(tag) = stack.component_nbt(ty) else {
        return Vec::new();
    };
    let entries = match tag.get("levels") {
        Some(Tag::Compound(f)) => f,
        _ => match tag {
            Tag::Compound(f) => f,
            _ => return Vec::new(),
        },
    };
    let Some(reg) = rine_data::get().registries.find("minecraft:enchantment") else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(entries.len());
    for (k, v) in entries {
        if let (Some(id), Some(lvl)) = (reg.id_with_default_ns(k), v.as_int()) {
            if lvl > 0 {
                out.push((id, lvl.min(255)));
            }
        }
    }
    out
}

/// Write `ItemEnchantments` onto `stack` (`EnchantmentHelper.setEnchantments`).
fn write_enchantments(l: &AnvilLut, stack: &mut Stack, enchants: &[(u32, i32)]) {
    let ty = enchant_component_type(stack, l.enchanted_book_id);
    if enchants.is_empty() {
        if stack.has_component(ty) {
            stack.clear_component(ty);
        }
        return;
    }
    let mut fields = Vec::with_capacity(enchants.len());
    for &(id, lvl) in enchants {
        if let Some(&name) = l.enchant_names.get(id as usize) {
            if !name.is_empty() && lvl > 0 {
                fields.push((name.to_string(), Tag::Int(lvl.min(255))));
            }
        }
    }
    if fields.is_empty() {
        if stack.has_component(ty) {
            stack.clear_component(ty);
        }
    } else {
        stack.set_component_nbt(ty, Tag::Compound(fields));
    }
}

/// Plain-text `Component.getString()` from a text NBT tag.
fn tag_plain_text(tag: &Tag) -> String {
    let mut out = String::new();
    append_tag_text(tag, &mut out);
    out
}

fn append_tag_text(tag: &Tag, out: &mut String) {
    match tag {
        Tag::String(s) => out.push_str(s),
        Tag::Compound(fields) => {
            for (k, v) in fields {
                if k == "text" {
                    if let Tag::String(s) = v {
                        out.push_str(s);
                    }
                } else if k == "translate" {
                    if let Tag::String(key) = v {
                        out.push_str(rine_command::lang::translate(key).unwrap_or(key));
                    }
                }
            }
            for (k, v) in fields {
                if k == "extra" {
                    if let Tag::List(items) = v {
                        for item in items {
                            append_tag_text(item, out);
                        }
                    }
                }
            }
        }
        Tag::List(items) => {
            for item in items {
                append_tag_text(item, out);
            }
        }
        _ => {}
    }
}

/// Vanilla `ItemStack.getHoverName().getString()`.
fn hover_name_matches(l: &AnvilLut, stack: &Stack, candidate: &str) -> bool {
    let c = components::ids();
    if let Some(tag) = stack.component_nbt(c.custom_name) {
        return tag_plain_text(tag) == candidate;
    }
    if let Some(tag) = stack.component_nbt(c.item_name) {
        return tag_plain_text(tag) == candidate;
    }
    let default_name = l.default_hover_name.get(stack.item as usize).copied().unwrap_or("");
    default_name == candidate
}

/// Pure vanilla `AnvilMenu.createResult()` computation.
pub fn compute_result(
    input: &Stack,
    addition: &Stack,
    item_name: Option<&str>,
    creative: bool,
) -> AnvilResult {
    let l = lut();
    if input.is_empty() || !can_store_enchantments(input, l.enchanted_book_id) {
        return AnvilResult::EMPTY;
    }

    let c = components::ids();
    let mut result = input.clone();
    let mut enchantments = read_enchantments(&result, l.enchanted_book_id);
    let mut price: i32 = 0;
    let tax: i64 = repair_cost_of(input) as i64 + repair_cost_of(addition) as i64;
    let mut naming_cost: i32 = 0;
    let mut repair_item_count_cost: i32 = 0;
    let mut only_renaming = false;

    if !addition.is_empty() {
        let using_book = has_stored_enchantments(addition, l.enchanted_book_id);
        if is_damageable(&result) && is_valid_repair_item(input, addition) {
            let max_dmg = effective_max_damage(&result);
            let mut repair_amount = (result.damage as i32).min(max_dmg / 4);
            if repair_amount <= 0 {
                return AnvilResult::EMPTY;
            }
            let mut count = 0i32;
            while repair_amount > 0 && count < addition.count {
                let result_damage = (result.damage as i32) - repair_amount;
                result.damage = result_damage.max(0) as u16;
                price += 1;
                count += 1;
                repair_amount = (result.damage as i32).min(max_dmg / 4);
            }
            repair_item_count_cost = count;
        } else {
            if !using_book && (result.item != addition.item || !is_damageable(&result)) {
                return AnvilResult::EMPTY;
            }

            if is_damageable(&result) && !using_book {
                let max_dmg = effective_max_damage(&result);
                let remaining1 = max_dmg - input.damage as i32;
                let remaining2 = effective_max_damage(addition) - addition.damage as i32;
                let additional = remaining2 + max_dmg * 12 / 100;
                let remaining = remaining1 + additional;
                let result_damage = (max_dmg - remaining).max(0);
                if result_damage < result.damage as i32 {
                    result.damage = result_damage as u16;
                    price += 2;
                }
            }

            let additional_enchantments = read_enchantments(addition, l.enchanted_book_id);
            let mut any_compatible = false;
            let mut any_not_compatible = false;

            for (ench_id, add_level) in additional_enchantments {
                let Some(spec) = l.enchants.get(ench_id as usize).copied() else { continue };
                if !spec.valid {
                    continue;
                }
                let current = enchantments
                    .iter()
                    .find(|&&(id, _)| id == ench_id)
                    .map_or(0, |&(_, lvl)| lvl);
                let mut level = if current == add_level {
                    add_level + 1
                } else {
                    add_level.max(current)
                };
                let mut compatible = can_enchant(l, ench_id, input.item)
                    || creative
                    || input.item == l.enchanted_book_id;

                for &(other_id, _) in &enchantments {
                    if other_id != ench_id && !are_compatible(l, ench_id, other_id) {
                        compatible = false;
                        price += 1;
                    }
                }

                if !compatible {
                    any_not_compatible = true;
                } else {
                    any_compatible = true;
                    if level > spec.max_level as i32 {
                        level = spec.max_level as i32;
                    }
                    if let Some(entry) = enchantments.iter_mut().find(|(id, _)| *id == ench_id) {
                        entry.1 = level;
                    } else {
                        enchantments.push((ench_id, level));
                    }
                    let mut fee = spec.anvil_cost as i32;
                    if using_book {
                        fee = (fee / 2).max(1);
                    }
                    price += fee * level;
                    if input.count > 1 {
                        price = MAX_REPAIR_COST;
                    }
                }
            }

            if any_not_compatible && !any_compatible {
                return AnvilResult::EMPTY;
            }
        }
    }

    let name_blank = item_name.is_none_or(|s| s.trim().is_empty());
    if let Some(name) = item_name.filter(|_| !name_blank) {
        if !hover_name_matches(l, input, name) {
            naming_cost = 1;
            price += naming_cost;
            result.set_component_nbt(c.custom_name, Tag::String(name.to_string()));
        }
    } else if input.has_component(c.custom_name) {
        naming_cost = 1;
        price += naming_cost;
        result.clear_component(c.custom_name);
    }

    let mut cost = if price <= 0 {
        0
    } else {
        (tax + price as i64).clamp(0, i32::MAX as i64) as i32
    };
    if price <= 0 {
        result = Stack::EMPTY;
    }

    if naming_cost == price && naming_cost > 0 {
        if cost >= MAX_REPAIR_COST {
            cost = MAX_REPAIR_COST - 1;
        }
        only_renaming = true;
    }

    if cost >= MAX_REPAIR_COST && !creative {
        result = Stack::EMPTY;
    }

    if !result.is_empty() {
        let mut base_cost = repair_cost_of(&result);
        let add_rc = repair_cost_of(addition);
        if base_cost < add_rc {
            base_cost = add_rc;
        }
        if naming_cost != price || naming_cost == 0 {
            base_cost = calculate_increased_repair_cost(base_cost);
        }
        if base_cost > 0 {
            result.set_component_nbt(c.repair_cost, Tag::Int(base_cost));
        } else if result.has_component(c.repair_cost) {
            result.clear_component(c.repair_cost);
        }
        write_enchantments(l, &mut result, &enchantments);
    }

    AnvilResult {
        output: result,
        cost,
        repair_item_count_cost,
        only_renaming,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item_id(name: &str) -> u32 {
        rine_data::init();
        rine_data::get().items.by_name(name).unwrap().id
    }

    fn book_with(enchants: &[(&str, i32)]) -> Stack {
        let mut s = Stack::new(item_id("minecraft:enchanted_book"), 1);
        let fields = enchants
            .iter()
            .map(|&(k, v)| (k.to_string(), Tag::Int(v)))
            .collect();
        s.set_component_nbt(components::ids().stored_enchantments, Tag::Compound(fields));
        s
    }

    fn item_with_enchants(name: &str, damage: u16, enchants: &[(&str, i32)]) -> Stack {
        let mut s = Stack::damaged(item_id(name), 1, damage);
        let fields = enchants
            .iter()
            .map(|&(k, v)| (k.to_string(), Tag::Int(v)))
            .collect();
        s.set_component_nbt(components::ids().enchantments, Tag::Compound(fields));
        s
    }

    #[test]
    fn rename_basic_clear_and_default_noop() {
        let sword = Stack::new(item_id("minecraft:diamond_sword"), 1);

        // Renaming to its own default hover name ("Diamond Sword") produces no result.
        let noop = compute_result(&sword, &Stack::EMPTY, Some("Diamond Sword"), false);
        assert!(noop.output.is_empty());
        assert_eq!(noop.cost, 0);

        // Renaming to a custom name costs 1 level, sets custom_name, and does not increase repair_cost.
        let renamed = compute_result(&sword, &Stack::EMPTY, Some("Excalibur"), false);
        assert!(!renamed.output.is_empty());
        assert_eq!(renamed.cost, 1);
        assert!(renamed.only_renaming);
        assert_eq!(
            renamed.output.component_nbt(components::ids().custom_name),
            Some(&Tag::String("Excalibur".to_string()))
        );
        assert_eq!(repair_cost_of(&renamed.output), 0);

        // Clearing custom name with blank string costs 1 level and removes custom_name.
        let cleared = compute_result(&renamed.output, &Stack::EMPTY, Some(""), false);
        assert!(!cleared.output.is_empty());
        assert_eq!(cleared.cost, 1);
        assert!(cleared.only_renaming);
        assert!(!cleared.output.has_component(components::ids().custom_name));
    }

    #[test]
    fn rename_only_caps_cost_at_39_even_with_high_repair_cost() {
        let mut sword = Stack::new(item_id("minecraft:diamond_sword"), 1);
        sword.set_component_nbt(components::ids().repair_cost, Tag::Int(50));
        let res = compute_result(&sword, &Stack::EMPTY, Some("Expensive"), false);
        assert!(!res.output.is_empty());
        assert_eq!(res.cost, 39);
        assert!(res.only_renaming);
        assert_eq!(repair_cost_of(&res.output), 50);
    }

    #[test]
    fn material_repair_uses_quarter_max_damage_per_item() {
        // Diamond sword max_damage = 1561 -> quarter = 390 per diamond.
        let sword = Stack::damaged(item_id("minecraft:diamond_sword"), 1, 900);
        let diamonds = Stack::new(item_id("minecraft:diamond"), 10);
        let res = compute_result(&sword, &diamonds, None, false);
        assert!(!res.output.is_empty());
        // 900 -> 510 (1) -> 120 (2) -> 0 (3): 3 diamonds, cost 3, repair_cost = 1.
        assert_eq!(res.output.damage, 0);
        assert_eq!(res.repair_item_count_cost, 3);
        assert_eq!(res.cost, 3);
        assert_eq!(repair_cost_of(&res.output), 1);

        // Undamaged sword + diamond -> rejected.
        let full = Stack::new(item_id("minecraft:diamond_sword"), 1);
        let no_repair = compute_result(&full, &diamonds, None, false);
        assert!(no_repair.output.is_empty());
        assert_eq!(no_repair.cost, 0);
    }

    #[test]
    fn sacrifice_repair_applies_12_percent_bonus() {
        // Iron pickaxe max_damage = 250 -> 12% bonus = 30.
        // remaining1 = 100 (damage 150), remaining2 = 50 (damage 200) -> total = 180 -> damage = 70.
        let a = Stack::damaged(item_id("minecraft:iron_pickaxe"), 1, 150);
        let b = Stack::damaged(item_id("minecraft:iron_pickaxe"), 1, 200);
        let res = compute_result(&a, &b, None, false);
        assert!(!res.output.is_empty());
        assert_eq!(res.output.damage, 70);
        assert_eq!(res.cost, 2);
        assert_eq!(res.repair_item_count_cost, 0);
        assert_eq!(repair_cost_of(&res.output), 1);
    }

    #[test]
    fn enchantment_combining_levels_books_and_exclusivity() {
        // Sharpness III sword + Sharpness III book -> Sharpness IV, book fee = max(1, 1/2)=1 -> cost 4.
        let sword = item_with_enchants("minecraft:diamond_sword", 0, &[("minecraft:sharpness", 3)]);
        let book = book_with(&[("minecraft:sharpness", 3)]);
        let res = compute_result(&sword, &book, None, false);
        assert!(!res.output.is_empty());
        assert_eq!(res.cost, 4);
        assert_eq!(repair_cost_of(&res.output), 1);
        let ench = read_enchantments(&res.output, lut().enchanted_book_id);
        let sharp_id = rine_data::get().registries.find("minecraft:enchantment").unwrap().id("minecraft:sharpness").unwrap();
        assert_eq!(ench, vec![(sharp_id, 4)]);

        // Incompatible: Sharpness V sword + Smite V book -> rejected!
        let sharp5 = item_with_enchants("minecraft:diamond_sword", 0, &[("minecraft:sharpness", 5)]);
        let smite5 = book_with(&[("minecraft:smite", 5)]);
        let rej = compute_result(&sharp5, &smite5, None, false);
        assert!(rej.output.is_empty());
        assert_eq!(rej.cost, 0);

        // Mixed compatible + incompatible: Sharpness V sword + (Smite V + Unbreaking III) book.
        // Smite adds +1 penalty, Unbreaking III book fee = max(1, 2/2) = 1 -> 1*3 = 3 -> total cost = 4.
        let mixed = book_with(&[("minecraft:smite", 5), ("minecraft:unbreaking", 3)]);
        let ok = compute_result(&sharp5, &mixed, None, false);
        assert!(!ok.output.is_empty());
        assert_eq!(ok.cost, 4);

        // Bow Infinity + Mending mutual incompatibility in both directions.
        let inf_bow = item_with_enchants("minecraft:bow", 0, &[("minecraft:infinity", 1)]);
        let mend_book = book_with(&[("minecraft:mending", 1)]);
        assert!(compute_result(&inf_bow, &mend_book, None, false).output.is_empty());
        let mend_bow = item_with_enchants("minecraft:bow", 0, &[("minecraft:mending", 1)]);
        let inf_book = book_with(&[("minecraft:infinity", 1)]);
        assert!(compute_result(&mend_bow, &inf_book, None, false).output.is_empty());
    }

    #[test]
    fn too_expensive_blocked_in_survival_allowed_in_creative() {
        let mut sword = Stack::new(item_id("minecraft:diamond_sword"), 1);
        sword.set_component_nbt(components::ids().repair_cost, Tag::Int(39));
        let book = book_with(&[("minecraft:unbreaking", 1)]); // price = 1, tax = 39 -> total = 40
        let surv = compute_result(&sword, &book, None, false);
        assert!(surv.output.is_empty());
        assert_eq!(surv.cost, 40);

        let crea = compute_result(&sword, &book, None, true);
        assert!(!crea.output.is_empty());
        assert_eq!(crea.cost, 40);
        assert_eq!(repair_cost_of(&crea.output), 79);
    }

    #[test]
    fn validate_name_filters_section_and_enforces_50_utf16_limit() {
        assert_eq!(validate_name("§aHello\x00World\x7f"), Some("aHelloWorld".to_string()));
        assert_eq!(validate_name(&"a".repeat(50)), Some("a".repeat(50)));
        assert_eq!(validate_name(&"a".repeat(51)), None);
    }

    #[test]
    fn anvil_damage_progression_preserves_facing() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let a_west = b.with_prop(b.block("minecraft:anvil").unwrap().default_state as u16, "facing", "west").unwrap();
        assert!(is_anvil_state(a_west));
        let chipped = damage_anvil_state(a_west).unwrap();
        assert_eq!(b.block_of(chipped).name, "minecraft:chipped_anvil");
        assert_eq!(b.get_prop(chipped, "facing"), Some("west"));
        let damaged = damage_anvil_state(chipped).unwrap();
        assert_eq!(b.block_of(damaged).name, "minecraft:damaged_anvil");
        assert_eq!(b.get_prop(damaged, "facing"), Some("west"));
        assert_eq!(damage_anvil_state(damaged), None);
    }

    #[test]
    fn custom_repairable_component_overrides_default_lut() {
        rine_data::init();
        let c = components::ids();
        let mut sword = Stack::damaged(item_id("minecraft:iron_sword"), 1, 100);
        sword.set_component_nbt(c.repairable, Tag::compound().with("items", Tag::String("minecraft:diamond".into())));
        let iron = Stack::new(item_id("minecraft:iron_ingot"), 1);
        let diamond = Stack::new(item_id("minecraft:diamond"), 1);
        assert!(!is_valid_repair_item(&sword, &iron));
        assert!(is_valid_repair_item(&sword, &diamond));

        // Tag-based repairable
        sword.set_component_nbt(c.repairable, Tag::compound().with("items", Tag::String("#minecraft:planks".into())));
        let oak = Stack::new(item_id("minecraft:oak_planks"), 1);
        assert!(is_valid_repair_item(&sword, &oak));
        assert!(!is_valid_repair_item(&sword, &diamond));

        // List-based repairable
        sword.set_component_nbt(
            c.repairable,
            Tag::compound().with("items", Tag::List(vec![Tag::String("minecraft:emerald".into()), Tag::String("minecraft:gold_ingot".into())])),
        );
        assert!(is_valid_repair_item(&sword, &Stack::new(item_id("minecraft:emerald"), 1)));
        assert!(!is_valid_repair_item(&sword, &oak));
    }
}
