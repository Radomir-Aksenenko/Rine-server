//! Data-driven Vanilla 26.3 enchantment definitions (`EnchantmentEffectComponents`).
//!
//! Covers all 43 vanilla 26.3 enchantments with their canonical metadata (max level,
//! weight, anvil cost, min/max cost curves, equipment slots, supported items,
//! exclusive sets, and effect component presence flags) so runtime systems can query
//! enchantment definitions without scattering magic constants.

use ahash::AHashMap;
use std::sync::OnceLock;

/// Bitmask of `EnchantmentEffectComponents` present on an enchantment.
pub mod fx {
    pub const DAMAGE: u32 = 1 << 0;
    pub const DAMAGE_PROTECTION: u32 = 1 << 1;
    pub const KNOCKBACK: u32 = 1 << 2;
    pub const POST_ATTACK: u32 = 1 << 3;
    pub const ATTRIBUTES: u32 = 1 << 4;
    pub const ITEM_DAMAGE: u32 = 1 << 5;
    pub const REPAIR_WITH_XP: u32 = 1 << 6;
    pub const AMMO_USE: u32 = 1 << 7;
    pub const PROJECTILE_COUNT: u32 = 1 << 8;
    pub const PROJECTILE_SPREAD: u32 = 1 << 9;
    pub const PROJECTILE_PIERCING: u32 = 1 << 10;
    pub const PROJECTILE_SPAWNED: u32 = 1 << 11;
    pub const CROSSBOW_CHARGE_TIME: u32 = 1 << 12;
    pub const LOCATION_CHANGED: u32 = 1 << 13;
    pub const TICK: u32 = 1 << 14;
    pub const DAMAGE_IMMUNITY: u32 = 1 << 15;
    pub const TRIDENT_SPIN_ATTACK: u32 = 1 << 16;
    pub const TRIDENT_RETURN_ACCEL: u32 = 1 << 17;
    pub const FISHING_TIME: u32 = 1 << 18;
    pub const FISHING_LUCK: u32 = 1 << 19;
    pub const PREVENT_ARMOR_CHANGE: u32 = 1 << 20;
    pub const PREVENT_EQUIPMENT_DROP: u32 = 1 << 21;
    pub const SMASH_DAMAGE_PER_FALLEN_BLOCK: u32 = 1 << 22;
    pub const ARMOR_EFFECTIVENESS: u32 = 1 << 23;
    pub const EQUIPMENT_DROPS: u32 = 1 << 24;
    pub const POST_PIERCING_ATTACK: u32 = 1 << 25;
}

/// Canonical Vanilla 26.3 enchantment specification (`net.minecraft.world.item.enchantment.Enchantment`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnchantSpec {
    pub id: &'static str,
    pub full_id: &'static str,
    pub max_level: u8,
    pub weight: u8,
    pub anvil_cost: u8,
    pub min_cost_base: i16,
    pub min_cost_step: i16,
    pub max_cost_base: i16,
    pub max_cost_step: i16,
    pub supported_items: &'static str,
    pub primary_items: Option<&'static str>,
    pub exclusive_set: Option<&'static str>,
    pub effect_mask: u32,
}

impl EnchantSpec {
    #[inline]
    pub const fn min_cost(&self, level: i32) -> i32 {
        self.min_cost_base as i32 + self.min_cost_step as i32 * (level - 1)
    }

    #[inline]
    pub const fn max_cost(&self, level: i32) -> i32 {
        self.max_cost_base as i32 + self.max_cost_step as i32 * (level - 1)
    }

    #[inline]
    pub const fn has_effect(&self, bit: u32) -> bool {
        (self.effect_mask & bit) != 0
    }
}

/// All 43 Vanilla 26.3 enchantments (`vanilla-data/generated/data/minecraft/enchantment/*.json`).
pub const ALL_ENCHANTMENTS: &[EnchantSpec] = &[
    EnchantSpec { id: "aqua_affinity", full_id: "minecraft:aqua_affinity", max_level: 1, weight: 2, anvil_cost: 4, min_cost_base: 1, min_cost_step: 0, max_cost_base: 41, max_cost_step: 0, supported_items: "#minecraft:enchantable/head_armor", primary_items: None, exclusive_set: None, effect_mask: fx::ATTRIBUTES },
    EnchantSpec { id: "bane_of_arthropods", full_id: "minecraft:bane_of_arthropods", max_level: 5, weight: 5, anvil_cost: 2, min_cost_base: 5, min_cost_step: 8, max_cost_base: 25, max_cost_step: 8, supported_items: "#minecraft:enchantable/weapon", primary_items: Some("#minecraft:enchantable/melee_weapon"), exclusive_set: Some("#minecraft:exclusive_set/damage"), effect_mask: fx::DAMAGE | fx::POST_ATTACK },
    EnchantSpec { id: "binding_curse", full_id: "minecraft:binding_curse", max_level: 1, weight: 1, anvil_cost: 8, min_cost_base: 25, min_cost_step: 0, max_cost_base: 50, max_cost_step: 0, supported_items: "#minecraft:enchantable/equippable", primary_items: None, exclusive_set: None, effect_mask: fx::PREVENT_ARMOR_CHANGE },
    EnchantSpec { id: "blast_protection", full_id: "minecraft:blast_protection", max_level: 4, weight: 2, anvil_cost: 4, min_cost_base: 5, min_cost_step: 8, max_cost_base: 13, max_cost_step: 8, supported_items: "#minecraft:enchantable/armor", primary_items: None, exclusive_set: Some("#minecraft:exclusive_set/armor"), effect_mask: fx::DAMAGE_PROTECTION | fx::ATTRIBUTES },
    EnchantSpec { id: "breach", full_id: "minecraft:breach", max_level: 4, weight: 2, anvil_cost: 4, min_cost_base: 15, min_cost_step: 9, max_cost_base: 65, max_cost_step: 9, supported_items: "#minecraft:enchantable/mace", primary_items: None, exclusive_set: Some("#minecraft:exclusive_set/damage"), effect_mask: fx::ARMOR_EFFECTIVENESS },
    EnchantSpec { id: "channeling", full_id: "minecraft:channeling", max_level: 1, weight: 1, anvil_cost: 8, min_cost_base: 25, min_cost_step: 0, max_cost_base: 50, max_cost_step: 0, supported_items: "#minecraft:enchantable/trident", primary_items: None, exclusive_set: None, effect_mask: fx::POST_ATTACK },
    EnchantSpec { id: "density", full_id: "minecraft:density", max_level: 5, weight: 5, anvil_cost: 2, min_cost_base: 5, min_cost_step: 8, max_cost_base: 25, max_cost_step: 8, supported_items: "#minecraft:enchantable/mace", primary_items: None, exclusive_set: Some("#minecraft:exclusive_set/damage"), effect_mask: fx::SMASH_DAMAGE_PER_FALLEN_BLOCK },
    EnchantSpec { id: "depth_strider", full_id: "minecraft:depth_strider", max_level: 3, weight: 2, anvil_cost: 4, min_cost_base: 10, min_cost_step: 10, max_cost_base: 25, max_cost_step: 10, supported_items: "#minecraft:enchantable/foot_armor", primary_items: None, exclusive_set: Some("#minecraft:exclusive_set/boots"), effect_mask: fx::ATTRIBUTES },
    EnchantSpec { id: "efficiency", full_id: "minecraft:efficiency", max_level: 5, weight: 10, anvil_cost: 1, min_cost_base: 1, min_cost_step: 10, max_cost_base: 51, max_cost_step: 10, supported_items: "#minecraft:enchantable/mining", primary_items: None, exclusive_set: None, effect_mask: fx::ATTRIBUTES },
    EnchantSpec { id: "feather_falling", full_id: "minecraft:feather_falling", max_level: 4, weight: 5, anvil_cost: 2, min_cost_base: 5, min_cost_step: 6, max_cost_base: 11, max_cost_step: 6, supported_items: "#minecraft:enchantable/foot_armor", primary_items: None, exclusive_set: None, effect_mask: fx::DAMAGE_PROTECTION },
    EnchantSpec { id: "fire_aspect", full_id: "minecraft:fire_aspect", max_level: 2, weight: 2, anvil_cost: 4, min_cost_base: 10, min_cost_step: 20, max_cost_base: 60, max_cost_step: 20, supported_items: "#minecraft:enchantable/fire_aspect", primary_items: Some("#minecraft:enchantable/melee_weapon"), exclusive_set: None, effect_mask: fx::POST_ATTACK },
    EnchantSpec { id: "fire_protection", full_id: "minecraft:fire_protection", max_level: 4, weight: 5, anvil_cost: 2, min_cost_base: 10, min_cost_step: 8, max_cost_base: 18, max_cost_step: 8, supported_items: "#minecraft:enchantable/armor", primary_items: None, exclusive_set: Some("#minecraft:exclusive_set/armor"), effect_mask: fx::DAMAGE_PROTECTION | fx::ATTRIBUTES },
    EnchantSpec { id: "flame", full_id: "minecraft:flame", max_level: 1, weight: 2, anvil_cost: 4, min_cost_base: 20, min_cost_step: 0, max_cost_base: 50, max_cost_step: 0, supported_items: "#minecraft:enchantable/bow", primary_items: None, exclusive_set: None, effect_mask: fx::PROJECTILE_SPAWNED },
    EnchantSpec { id: "fortune", full_id: "minecraft:fortune", max_level: 3, weight: 2, anvil_cost: 4, min_cost_base: 15, min_cost_step: 9, max_cost_base: 65, max_cost_step: 9, supported_items: "#minecraft:enchantable/mining_loot", primary_items: None, exclusive_set: Some("#minecraft:exclusive_set/mining"), effect_mask: 0 },
    EnchantSpec { id: "frost_walker", full_id: "minecraft:frost_walker", max_level: 2, weight: 2, anvil_cost: 4, min_cost_base: 10, min_cost_step: 10, max_cost_base: 25, max_cost_step: 10, supported_items: "#minecraft:enchantable/foot_armor", primary_items: None, exclusive_set: Some("#minecraft:exclusive_set/boots"), effect_mask: fx::LOCATION_CHANGED | fx::DAMAGE_IMMUNITY },
    EnchantSpec { id: "impaling", full_id: "minecraft:impaling", max_level: 5, weight: 2, anvil_cost: 4, min_cost_base: 1, min_cost_step: 8, max_cost_base: 21, max_cost_step: 8, supported_items: "#minecraft:enchantable/trident", primary_items: None, exclusive_set: Some("#minecraft:exclusive_set/damage"), effect_mask: fx::DAMAGE },
    EnchantSpec { id: "infinity", full_id: "minecraft:infinity", max_level: 1, weight: 1, anvil_cost: 8, min_cost_base: 20, min_cost_step: 0, max_cost_base: 50, max_cost_step: 0, supported_items: "#minecraft:enchantable/bow", primary_items: None, exclusive_set: Some("#minecraft:exclusive_set/bow"), effect_mask: fx::AMMO_USE },
    EnchantSpec { id: "knockback", full_id: "minecraft:knockback", max_level: 2, weight: 5, anvil_cost: 2, min_cost_base: 5, min_cost_step: 20, max_cost_base: 55, max_cost_step: 20, supported_items: "#minecraft:enchantable/melee_weapon", primary_items: None, exclusive_set: None, effect_mask: fx::KNOCKBACK },
    EnchantSpec { id: "looting", full_id: "minecraft:looting", max_level: 3, weight: 2, anvil_cost: 4, min_cost_base: 15, min_cost_step: 9, max_cost_base: 65, max_cost_step: 9, supported_items: "#minecraft:enchantable/melee_weapon", primary_items: None, exclusive_set: None, effect_mask: fx::EQUIPMENT_DROPS },
    EnchantSpec { id: "loyalty", full_id: "minecraft:loyalty", max_level: 3, weight: 5, anvil_cost: 2, min_cost_base: 12, min_cost_step: 7, max_cost_base: 50, max_cost_step: 0, supported_items: "#minecraft:enchantable/trident", primary_items: None, exclusive_set: None, effect_mask: fx::TRIDENT_RETURN_ACCEL },
    EnchantSpec { id: "luck_of_the_sea", full_id: "minecraft:luck_of_the_sea", max_level: 3, weight: 2, anvil_cost: 4, min_cost_base: 15, min_cost_step: 9, max_cost_base: 65, max_cost_step: 9, supported_items: "#minecraft:enchantable/fishing", primary_items: None, exclusive_set: None, effect_mask: fx::FISHING_LUCK },
    EnchantSpec { id: "lunge", full_id: "minecraft:lunge", max_level: 3, weight: 5, anvil_cost: 2, min_cost_base: 5, min_cost_step: 8, max_cost_base: 25, max_cost_step: 8, supported_items: "#minecraft:enchantable/lunge", primary_items: None, exclusive_set: None, effect_mask: fx::POST_PIERCING_ATTACK },
    EnchantSpec { id: "lure", full_id: "minecraft:lure", max_level: 3, weight: 2, anvil_cost: 4, min_cost_base: 15, min_cost_step: 9, max_cost_base: 65, max_cost_step: 9, supported_items: "#minecraft:enchantable/fishing", primary_items: None, exclusive_set: None, effect_mask: fx::FISHING_TIME },
    EnchantSpec { id: "mending", full_id: "minecraft:mending", max_level: 1, weight: 2, anvil_cost: 4, min_cost_base: 25, min_cost_step: 25, max_cost_base: 75, max_cost_step: 25, supported_items: "#minecraft:enchantable/durability", primary_items: None, exclusive_set: None, effect_mask: fx::REPAIR_WITH_XP },
    EnchantSpec { id: "multishot", full_id: "minecraft:multishot", max_level: 1, weight: 2, anvil_cost: 4, min_cost_base: 20, min_cost_step: 0, max_cost_base: 50, max_cost_step: 0, supported_items: "#minecraft:enchantable/crossbow", primary_items: None, exclusive_set: Some("#minecraft:exclusive_set/crossbow"), effect_mask: fx::PROJECTILE_COUNT | fx::PROJECTILE_SPREAD },
    EnchantSpec { id: "piercing", full_id: "minecraft:piercing", max_level: 4, weight: 10, anvil_cost: 1, min_cost_base: 1, min_cost_step: 10, max_cost_base: 50, max_cost_step: 0, supported_items: "#minecraft:enchantable/crossbow", primary_items: None, exclusive_set: Some("#minecraft:exclusive_set/crossbow"), effect_mask: fx::PROJECTILE_PIERCING },
    EnchantSpec { id: "power", full_id: "minecraft:power", max_level: 5, weight: 10, anvil_cost: 1, min_cost_base: 1, min_cost_step: 10, max_cost_base: 16, max_cost_step: 10, supported_items: "#minecraft:enchantable/bow", primary_items: None, exclusive_set: None, effect_mask: fx::DAMAGE },
    EnchantSpec { id: "projectile_protection", full_id: "minecraft:projectile_protection", max_level: 4, weight: 5, anvil_cost: 2, min_cost_base: 3, min_cost_step: 6, max_cost_base: 9, max_cost_step: 6, supported_items: "#minecraft:enchantable/armor", primary_items: None, exclusive_set: Some("#minecraft:exclusive_set/armor"), effect_mask: fx::DAMAGE_PROTECTION },
    EnchantSpec { id: "protection", full_id: "minecraft:protection", max_level: 4, weight: 10, anvil_cost: 1, min_cost_base: 1, min_cost_step: 11, max_cost_base: 12, max_cost_step: 11, supported_items: "#minecraft:enchantable/armor", primary_items: None, exclusive_set: Some("#minecraft:exclusive_set/armor"), effect_mask: fx::DAMAGE_PROTECTION },
    EnchantSpec { id: "punch", full_id: "minecraft:punch", max_level: 2, weight: 2, anvil_cost: 4, min_cost_base: 12, min_cost_step: 20, max_cost_base: 37, max_cost_step: 20, supported_items: "#minecraft:enchantable/bow", primary_items: None, exclusive_set: None, effect_mask: fx::KNOCKBACK },
    EnchantSpec { id: "quick_charge", full_id: "minecraft:quick_charge", max_level: 3, weight: 5, anvil_cost: 2, min_cost_base: 12, min_cost_step: 20, max_cost_base: 50, max_cost_step: 0, supported_items: "#minecraft:enchantable/crossbow", primary_items: None, exclusive_set: None, effect_mask: fx::CROSSBOW_CHARGE_TIME },
    EnchantSpec { id: "respiration", full_id: "minecraft:respiration", max_level: 3, weight: 2, anvil_cost: 4, min_cost_base: 10, min_cost_step: 10, max_cost_base: 40, max_cost_step: 10, supported_items: "#minecraft:enchantable/head_armor", primary_items: None, exclusive_set: None, effect_mask: fx::ATTRIBUTES },
    EnchantSpec { id: "riptide", full_id: "minecraft:riptide", max_level: 3, weight: 2, anvil_cost: 4, min_cost_base: 17, min_cost_step: 7, max_cost_base: 50, max_cost_step: 0, supported_items: "#minecraft:enchantable/trident", primary_items: None, exclusive_set: Some("#minecraft:exclusive_set/riptide"), effect_mask: fx::TRIDENT_SPIN_ATTACK },
    EnchantSpec { id: "sharpness", full_id: "minecraft:sharpness", max_level: 5, weight: 10, anvil_cost: 1, min_cost_base: 1, min_cost_step: 11, max_cost_base: 21, max_cost_step: 11, supported_items: "#minecraft:enchantable/sharp_weapon", primary_items: Some("#minecraft:enchantable/melee_weapon"), exclusive_set: Some("#minecraft:exclusive_set/damage"), effect_mask: fx::DAMAGE },
    EnchantSpec { id: "silk_touch", full_id: "minecraft:silk_touch", max_level: 1, weight: 1, anvil_cost: 8, min_cost_base: 15, min_cost_step: 0, max_cost_base: 65, max_cost_step: 0, supported_items: "#minecraft:enchantable/mining_loot", primary_items: None, exclusive_set: Some("#minecraft:exclusive_set/mining"), effect_mask: 0 },
    EnchantSpec { id: "smite", full_id: "minecraft:smite", max_level: 5, weight: 5, anvil_cost: 2, min_cost_base: 5, min_cost_step: 8, max_cost_base: 25, max_cost_step: 8, supported_items: "#minecraft:enchantable/weapon", primary_items: Some("#minecraft:enchantable/melee_weapon"), exclusive_set: Some("#minecraft:exclusive_set/damage"), effect_mask: fx::DAMAGE },
    EnchantSpec { id: "soul_speed", full_id: "minecraft:soul_speed", max_level: 3, weight: 1, anvil_cost: 8, min_cost_base: 10, min_cost_step: 10, max_cost_base: 25, max_cost_step: 10, supported_items: "#minecraft:enchantable/foot_armor", primary_items: None, exclusive_set: None, effect_mask: fx::LOCATION_CHANGED | fx::TICK },
    EnchantSpec { id: "sweeping_edge", full_id: "minecraft:sweeping_edge", max_level: 3, weight: 2, anvil_cost: 4, min_cost_base: 5, min_cost_step: 9, max_cost_base: 20, max_cost_step: 9, supported_items: "#minecraft:enchantable/sweeping", primary_items: None, exclusive_set: None, effect_mask: fx::ATTRIBUTES },
    EnchantSpec { id: "swift_sneak", full_id: "minecraft:swift_sneak", max_level: 3, weight: 1, anvil_cost: 8, min_cost_base: 25, min_cost_step: 25, max_cost_base: 75, max_cost_step: 25, supported_items: "#minecraft:enchantable/leg_armor", primary_items: None, exclusive_set: None, effect_mask: fx::ATTRIBUTES },
    EnchantSpec { id: "thorns", full_id: "minecraft:thorns", max_level: 3, weight: 1, anvil_cost: 8, min_cost_base: 10, min_cost_step: 20, max_cost_base: 60, max_cost_step: 20, supported_items: "#minecraft:enchantable/armor", primary_items: Some("#minecraft:enchantable/chest_armor"), exclusive_set: None, effect_mask: fx::POST_ATTACK },
    EnchantSpec { id: "unbreaking", full_id: "minecraft:unbreaking", max_level: 3, weight: 5, anvil_cost: 2, min_cost_base: 5, min_cost_step: 8, max_cost_base: 55, max_cost_step: 8, supported_items: "#minecraft:enchantable/durability", primary_items: None, exclusive_set: None, effect_mask: fx::ITEM_DAMAGE },
    EnchantSpec { id: "vanishing_curse", full_id: "minecraft:vanishing_curse", max_level: 1, weight: 1, anvil_cost: 8, min_cost_base: 25, min_cost_step: 0, max_cost_base: 50, max_cost_step: 0, supported_items: "#minecraft:enchantable/vanishing", primary_items: None, exclusive_set: None, effect_mask: fx::PREVENT_EQUIPMENT_DROP },
    EnchantSpec { id: "wind_burst", full_id: "minecraft:wind_burst", max_level: 3, weight: 2, anvil_cost: 4, min_cost_base: 15, min_cost_step: 9, max_cost_base: 65, max_cost_step: 9, supported_items: "#minecraft:enchantable/mace", primary_items: None, exclusive_set: None, effect_mask: fx::POST_ATTACK },
];

static BY_ID: OnceLock<AHashMap<&'static str, &'static EnchantSpec>> = OnceLock::new();

/// O(1) lookup of a Vanilla 26.3 enchantment spec by full (`minecraft:...`) or short name.
#[inline]
pub fn spec(name: &str) -> Option<&'static EnchantSpec> {
    let map = BY_ID.get_or_init(|| {
        let mut m = AHashMap::with_capacity(ALL_ENCHANTMENTS.len());
        for s in ALL_ENCHANTMENTS {
            m.insert(s.id, s);
        }
        m
    });
    let short = name.strip_prefix("minecraft:").unwrap_or(name);
    map.get(short).copied()
}

/// Runtime data-driven enchantment definition parsed from `rine_data::raw::ENCHANTMENTS` (all 43 JSONs).
#[derive(Clone, Debug)]
pub struct EnchantDef {
    name: String,
    short: String,
    max_level: i32,
    weight: i32,
    min_base: i32,
    min_step: i32,
    max_base: i32,
    max_step: i32,
    supported_items: Vec<u32>,
    primary_items: Vec<u32>,
    exclusive_mask: u64,
}

impl EnchantDef {
    #[inline]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[inline]
    pub fn short_name(&self) -> &str {
        &self.short
    }

    #[inline]
    pub fn max_level(&self) -> i32 {
        self.max_level
    }

    #[inline]
    pub fn weight(&self) -> i32 {
        self.weight
    }

    #[inline]
    pub fn min_cost(&self, lvl: i32) -> i32 {
        self.min_base + self.min_step * (lvl - 1)
    }

    #[inline]
    pub fn max_cost(&self, lvl: i32) -> i32 {
        self.max_base + self.max_step * (lvl - 1)
    }

    #[inline]
    pub fn supports_item(&self, item_id: u32) -> bool {
        self.supported_items.binary_search(&item_id).is_ok()
    }

    #[inline]
    pub fn is_primary_for(&self, item_id: u32) -> bool {
        if self.primary_items.is_empty() {
            self.supports_item(item_id)
        } else {
            self.primary_items.binary_search(&item_id).is_ok()
        }
    }
}

/// Precomputed Vanilla 26.3 enchantment registry parsed from `rine_data::raw::ENCHANTMENTS`.
pub struct EnchantRegistry {
    defs: Vec<EnchantDef>,
    by_name: AHashMap<String, usize>,
    book_item: u32,
    enchanted_book_item: u32,
}

impl EnchantRegistry {
    fn build() -> Self {
        let d = rine_data::get();
        let book_item = d.items.by_name("minecraft:book").map_or(0, |i| i.id);
        let enchanted_book_item = d.items.by_name("minecraft:enchanted_book").map_or(0, |i| i.id);
        let parsed: serde_json::Value =
            serde_json::from_str(rine_data::raw::ENCHANTMENTS).unwrap_or(serde_json::Value::Null);
        let mut defs = Vec::with_capacity(43);
        let mut by_name = AHashMap::with_capacity(96);
        let mut excl_sets: Vec<Option<String>> = Vec::with_capacity(43);

        if let Some(map) = parsed.as_object() {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for key in keys {
                let Some(obj) = map.get(key).and_then(|v| v.as_object()) else { continue };
                let short = key.strip_prefix("minecraft:").unwrap_or(key).to_string();
                let full = format!("minecraft:{short}");
                let max_level = obj.get("max_level").and_then(|v| v.as_i64()).unwrap_or(1) as i32;
                let weight = obj.get("weight").and_then(|v| v.as_i64()).unwrap_or(1).max(1) as i32;
                let min_c = obj.get("min_cost").and_then(|v| v.as_object());
                let max_c = obj.get("max_cost").and_then(|v| v.as_object());
                let min_base = min_c.and_then(|m| m.get("base")).and_then(|v| v.as_i64()).unwrap_or(1) as i32;
                let min_step = min_c.and_then(|m| m.get("per_level_above_first")).and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                let max_base = max_c.and_then(|m| m.get("base")).and_then(|v| v.as_i64()).unwrap_or(50) as i32;
                let max_step = max_c.and_then(|m| m.get("per_level_above_first")).and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                let mut supported_items = obj
                    .get("supported_items")
                    .map(super::loot_cond::resolve_item_ids)
                    .unwrap_or_default();
                supported_items.sort_unstable();
                supported_items.dedup();
                let mut primary_items = obj
                    .get("primary_items")
                    .map(super::loot_cond::resolve_item_ids)
                    .unwrap_or_default();
                primary_items.sort_unstable();
                primary_items.dedup();
                let excl = obj.get("exclusive_set").and_then(|v| v.as_str()).map(str::to_string);
                let idx = defs.len();
                by_name.insert(full.clone(), idx);
                by_name.insert(short.clone(), idx);
                defs.push(EnchantDef {
                    name: full,
                    short,
                    max_level,
                    weight,
                    min_base,
                    min_step,
                    max_base,
                    max_step,
                    supported_items,
                    primary_items,
                    exclusive_mask: 1u64 << (idx & 63),
                });
                excl_sets.push(excl);
            }
        }
        for i in 0..defs.len() {
            let Some(ref excl) = excl_sets[i] else { continue };
            if let Some(tag) = excl.strip_prefix('#') {
                let mut stack = vec![tag.to_string()];
                let mut seen = ahash::AHashSet::new();
                while let Some(t) = stack.pop() {
                    if !seen.insert(t.clone()) { continue; }
                    if let Some(entries) = d.registries.tag("minecraft:enchantment", &t) {
                        for e in entries {
                            if let Some(sub) = e.strip_prefix('#') {
                                stack.push(sub.to_string());
                            } else if let Some(&j) = by_name.get(e.as_str()) {
                                defs[i].exclusive_mask |= 1u64 << (j & 63);
                                defs[j].exclusive_mask |= 1u64 << (i & 63);
                            }
                        }
                    }
                }
            } else if let Some(&j) = by_name.get(excl.as_str()) {
                defs[i].exclusive_mask |= 1u64 << (j & 63);
                defs[j].exclusive_mask |= 1u64 << (i & 63);
            }
            for j in 0..defs.len() {
                if i != j && excl_sets[j].as_deref() == Some(excl.as_str()) {
                    defs[i].exclusive_mask |= 1u64 << (j & 63);
                    defs[j].exclusive_mask |= 1u64 << (i & 63);
                }
            }
        }
        Self { defs, by_name, book_item, enchanted_book_item }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.defs.len()
    }

    #[inline]
    pub fn get(&self, name: &str) -> Option<&EnchantDef> {
        self.by_name.get(name).map(|&i| &self.defs[i])
    }

    fn expand_options(&self, options: &[String]) -> Vec<usize> {
        if options.is_empty() {
            return (0..self.defs.len()).collect();
        }
        let d = rine_data::get();
        let mut out = Vec::new();
        for opt in options {
            if let Some(tag) = opt.strip_prefix('#') {
                let mut stack = vec![tag.to_string()];
                let mut seen = ahash::AHashSet::new();
                while let Some(t) = stack.pop() {
                    if !seen.insert(t.clone()) { continue; }
                    if let Some(entries) = d.registries.tag("minecraft:enchantment", &t) {
                        for e in entries {
                            if let Some(sub) = e.strip_prefix('#') {
                                stack.push(sub.to_string());
                            } else if let Some(&idx) = self.by_name.get(e.as_str()) {
                                out.push(idx);
                            }
                        }
                    }
                }
            } else if let Some(&idx) = self.by_name.get(opt.as_str()) {
                out.push(idx);
            }
        }
        out.sort_unstable();
        out.dedup();
        if out.is_empty() {
            (0..self.defs.len()).collect()
        } else {
            out
        }
    }

    /// Vanilla `EnchantRandomlyFunction.run`: picks a compatible enchantment and random level `1..=max_level`.
    pub fn pick_random_for_item(
        &self,
        item_id: u32,
        options: &[String],
        rng: &mut u64,
    ) -> Option<(&EnchantDef, i32)> {
        let is_book = item_id == self.book_item || item_id == self.enchanted_book_item;
        let pool: Vec<usize> = self
            .expand_options(options)
            .into_iter()
            .filter(|&i| is_book || self.defs[i].supports_item(item_id))
            .collect();
        if pool.is_empty() {
            return None;
        }
        let pick_idx = pool[next_u32(rng, pool.len() as u32) as usize];
        let def = &self.defs[pick_idx];
        let lvl = 1 + next_u32(rng, def.max_level.max(1) as u32) as i32;
        Some((def, lvl))
    }

    /// Vanilla `EnchantmentHelper.selectEnchantment` (`EnchantWithLevelsFunction`).
    pub fn select_enchantments_with_levels(
        &self,
        item_id: u32,
        cost: i32,
        enchantability: i32,
        options: &[String],
        rng: &mut u64,
    ) -> Vec<(&EnchantDef, i32)> {
        let mut res = Vec::new();
        if enchantability <= 0 {
            return res;
        }
        let is_book = item_id == self.book_item || item_id == self.enchanted_book_item;
        let half = (enchantability / 4).max(0) + 1;
        let mut level = cost + 1 + next_u32(rng, half as u32) as i32 + next_u32(rng, half as u32) as i32;
        let f = (next_f32(rng) + next_f32(rng) - 1.0) * 0.15;
        level = ((level as f32) + (level as f32) * f).round().max(1.0) as i32;

        let mut available: Vec<(usize, i32)> = Vec::new();
        for idx in self.expand_options(options) {
            let def = &self.defs[idx];
            if !is_book && !def.is_primary_for(item_id) {
                continue;
            }
            for l in (1..=def.max_level).rev() {
                if level >= def.min_cost(l) && level <= def.max_cost(l) {
                    available.push((idx, l));
                    break;
                }
            }
        }
        if available.is_empty() {
            return res;
        }
        let mut used_mask = 0u64;
        loop {
            let total_w: u32 = available.iter().map(|&(i, _)| self.defs[i].weight as u32).sum();
            if total_w == 0 {
                break;
            }
            let mut roll = next_u32(rng, total_w);
            let mut chosen = available[0];
            for &cand in &available {
                let w = self.defs[cand.0].weight as u32;
                if roll < w {
                    chosen = cand;
                    break;
                }
                roll -= w;
            }
            res.push((&self.defs[chosen.0], chosen.1));
            used_mask |= self.defs[chosen.0].exclusive_mask;
            available.retain(|&(i, _)| (used_mask & (1u64 << (i & 63))) == 0);
            if available.is_empty() || next_u32(rng, 50) as i32 > level {
                break;
            }
            level /= 2;
        }
        res
    }

    /// Vanilla default enchantability fallback when item has no explicit `minecraft:enchantable` patch
    /// (`EnchantmentHelper.java:564-567`, `ArmorMaterials.java`, `ToolMaterial.java`).
    pub fn default_enchantability(item_id: u32) -> i32 {
        let Some(info) = rine_data::get().items.get(item_id) else { return 0 };
        let s = info.name.strip_prefix("minecraft:").unwrap_or(&info.name);
        if s == "book" || s == "enchanted_book" || s == "bow" || s == "crossbow" || s == "fishing_rod" || s == "trident" {
            return 1;
        }
        if s == "mace" { return 15; }
        let is_armor = s.ends_with("_helmet") || s.ends_with("_chestplate") || s.ends_with("_leggings") || s.ends_with("_boots");
        let is_tool = s.ends_with("_sword") || s.ends_with("_pickaxe") || s.ends_with("_axe") || s.ends_with("_shovel") || s.ends_with("_hoe") || s.ends_with("_spear");
        if s == "turtle_helmet" { return 9; }
        if !is_armor && !is_tool { return 0; }
        if s.starts_with("golden_") { return if is_armor { 25 } else { 22 }; }
        if s.starts_with("netherite_") || s.starts_with("wooden_") || s.starts_with("leather_") { return 15; }
        if s.starts_with("iron_") { return if is_armor { 9 } else { 14 }; }
        if s.starts_with("copper_") { return if is_armor { 8 } else { 13 }; }
        if s.starts_with("chainmail_") { return 12; }
        if s.starts_with("diamond_") { return 10; }
        if s.starts_with("stone_") { return 5; }
        0
    }
}

#[inline]
fn next_u32(rng: &mut u64, bound: u32) -> u32 {
    if bound <= 1 { return 0; }
    *rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    ((*rng >> 32) as u32) % bound
}

#[inline]
fn next_f32(rng: &mut u64) -> f32 {
    *rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    ((*rng >> 40) as f32) * (1.0 / ((1u32 << 24) as f32))
}

/// Process-wide data-driven Vanilla 26.3 enchantment registry.
pub fn registry() -> &'static EnchantRegistry {
    static REG: OnceLock<EnchantRegistry> = OnceLock::new();
    REG.get_or_init(EnchantRegistry::build)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_43_vanilla_enchantments_match_json_specs() {
        assert_eq!(ALL_ENCHANTMENTS.len(), 43);
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../vanilla-data/generated/data/minecraft/enchantment");
        if !dir.is_dir() {
            return;
        }
        let mut count = 0usize;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let stem = path.file_stem().unwrap().to_str().unwrap();
            let raw = std::fs::read_to_string(&path).unwrap();
            let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
            let sp = spec(stem).unwrap_or_else(|| panic!("missing enchantment spec: {stem}"));
            assert_eq!(sp.full_id, format!("minecraft:{stem}"), "{stem}.full_id");
            assert_eq!(sp.max_level as u64, v["max_level"].as_u64().unwrap(), "{stem}.max_level");
            assert_eq!(sp.weight as u64, v["weight"].as_u64().unwrap(), "{stem}.weight");
            assert_eq!(sp.anvil_cost as u64, v["anvil_cost"].as_u64().unwrap(), "{stem}.anvil_cost");
            assert_eq!(sp.min_cost_base as i64, v["min_cost"]["base"].as_i64().unwrap(), "{stem}.min_cost.base");
            assert_eq!(sp.min_cost_step as i64, v["min_cost"]["per_level_above_first"].as_i64().unwrap(), "{stem}.min_cost.step");
            assert_eq!(sp.max_cost_base as i64, v["max_cost"]["base"].as_i64().unwrap(), "{stem}.max_cost.base");
            assert_eq!(sp.max_cost_step as i64, v["max_cost"]["per_level_above_first"].as_i64().unwrap(), "{stem}.max_cost.step");
            assert_eq!(sp.supported_items, v["supported_items"].as_str().unwrap(), "{stem}.supported_items");
            assert_eq!(sp.primary_items, v.get("primary_items").and_then(|x| x.as_str()), "{stem}.primary_items");
            assert_eq!(sp.exclusive_set, v.get("exclusive_set").and_then(|x| x.as_str()), "{stem}.exclusive_set");
            count += 1;
        }
        assert_eq!(count, 43);

        // Verify #96 runtime registry parity: infinity<->mending symmetric exclusion & enchantability
        rine_data::init();
        let reg = registry();
        assert_eq!(reg.len(), 43);
        let inf = reg.get("minecraft:infinity").unwrap();
        let mend = reg.get("minecraft:mending").unwrap();
        let inf_idx = reg.by_name["minecraft:infinity"];
        let mend_idx = reg.by_name["minecraft:mending"];
        assert_ne!(inf.exclusive_mask & (1u64 << (mend_idx & 63)), 0);
        assert_ne!(mend.exclusive_mask & (1u64 << (inf_idx & 63)), 0);
        let items = &rine_data::get().items;
        assert_eq!(EnchantRegistry::default_enchantability(items.by_name("copper_helmet").unwrap().id), 8);
        assert_eq!(EnchantRegistry::default_enchantability(items.by_name("copper_pickaxe").unwrap().id), 13);
        assert_eq!(EnchantRegistry::default_enchantability(items.by_name("stick").unwrap().id), 0);
    }
}
