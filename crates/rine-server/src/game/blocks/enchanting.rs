//! Vanilla 26.3 Enchanting Table & Bookshelf mechanics (`EnchantmentMenu`,
//! `EnchantingTableBlock`, `EnchantmentHelper`, `LegacyRandomSource`).
//!
//! All enchantment table candidates (`#minecraft:in_enchanting_table` in exact
//! tag order), item `DataComponents.ENCHANTABLE` values, primary-item bitmasks,
//! exclusivity bitmasks, and bookshelf provider/transmitter block-state flags
//! are precomputed once into flat startup LUTs (`OnceLock`) for O(1),
//! zero-allocation offer computation and button clicks.

use crate::components;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use std::sync::OnceLock;

/// `EnchantingTableBlock.BOOKSHELF_OFFSETS`: 32 `(dx, dy, dz)` offsets in
/// `[-2..=2] x [0..=1] x [-2..=2]` with `|dx| == 2 || |dz| == 2`.
pub const BOOKSHELF_OFFSETS: [(i32, i32, i32); 32] = build_bookshelf_offsets();

const fn build_bookshelf_offsets() -> [(i32, i32, i32); 32] {
    let mut out = [(0, 0, 0); 32];
    let mut idx = 0;
    let mut dx = -2;
    while dx <= 2 {
        let mut dy = 0;
        while dy <= 1 {
            let mut dz = -2;
            while dz <= 2 {
                if dx == -2 || dx == 2 || dz == -2 || dz == 2 {
                    out[idx] = (dx, dy, dz);
                    idx += 1;
                }
                dz += 1;
            }
            dy += 1;
        }
        dx += 1;
    }
    out
}

/// Vanilla `LegacyRandomSource` (Java 48-bit LCG) used by `EnchantmentMenu`.
#[derive(Clone, Copy, Debug)]
pub struct LegacyRng {
    seed: u64,
}

impl LegacyRng {
    const MULTIPLIER: u64 = 25_214_903_917;
    const INCREMENT: u64 = 11;
    const MASK: u64 = (1u64 << 48) - 1;

    #[inline]
    pub const fn new(seed: i64) -> Self {
        Self { seed: ((seed as u64) ^ Self::MULTIPLIER) & Self::MASK }
    }

    #[inline]
    pub fn set_seed(&mut self, seed: i64) {
        self.seed = ((seed as u64) ^ Self::MULTIPLIER) & Self::MASK;
    }

    /// `LegacyRandomSource.next(int bits)`.
    #[inline]
    fn next(&mut self, bits: u32) -> i32 {
        self.seed = self.seed.wrapping_mul(Self::MULTIPLIER).wrapping_add(Self::INCREMENT) & Self::MASK;
        (self.seed >> (48 - bits)) as i32
    }

    /// `BitRandomSource.nextInt(int bound)`.
    #[inline]
    pub fn next_int(&mut self, bound: i32) -> i32 {
        debug_assert!(bound > 0);
        if bound <= 0 {
            return 0;
        }
        if (bound & (bound - 1)) == 0 {
            return (((bound as i64) * (self.next(31) as i64)) >> 31) as i32;
        }
        loop {
            let sample = self.next(31);
            let modulo = sample % bound;
            if sample.wrapping_sub(modulo).wrapping_add(bound - 1) >= 0 {
                return modulo;
            }
        }
    }

    /// `BitRandomSource.nextFloat()`.
    #[inline]
    pub fn next_float(&mut self) -> f32 {
        (self.next(24) as f32) * 5.960_464_5e-8_f32
    }
}

/// Java `Math.round(float)` for finite non-NaN inputs (rounds half toward +inf).
#[inline]
fn java_round_f32(v: f32) -> i32 {
    (v + 0.5_f32).floor() as i32
}

#[derive(Clone, Copy, Debug)]
struct EnchSpecDef {
    short: &'static str,
    full: &'static str,
    weight: i32,
    max_level: i32,
    min_base: i32,
    min_step: i32,
    max_base: i32,
    max_step: i32,
    supported_tag: &'static str,
    primary_tag: Option<&'static str>,
    exclusive_tag: Option<&'static str>,
}

/// Vanilla 26.3 enchantment definitions from `vanilla-data/generated/data/minecraft/enchantment/*.json`.
const ENCH_DEFS: &[EnchSpecDef] = &[
    EnchSpecDef { short: "aqua_affinity", full: "minecraft:aqua_affinity", weight: 2, max_level: 1, min_base: 1, min_step: 0, max_base: 41, max_step: 0, supported_tag: "minecraft:enchantable/head_armor", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "bane_of_arthropods", full: "minecraft:bane_of_arthropods", weight: 5, max_level: 5, min_base: 5, min_step: 8, max_base: 25, max_step: 8, supported_tag: "minecraft:enchantable/weapon", primary_tag: Some("minecraft:enchantable/melee_weapon"), exclusive_tag: Some("minecraft:exclusive_set/damage") },
    EnchSpecDef { short: "binding_curse", full: "minecraft:binding_curse", weight: 1, max_level: 1, min_base: 25, min_step: 0, max_base: 50, max_step: 0, supported_tag: "minecraft:enchantable/equippable", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "blast_protection", full: "minecraft:blast_protection", weight: 2, max_level: 4, min_base: 5, min_step: 8, max_base: 13, max_step: 8, supported_tag: "minecraft:enchantable/armor", primary_tag: None, exclusive_tag: Some("minecraft:exclusive_set/armor") },
    EnchSpecDef { short: "breach", full: "minecraft:breach", weight: 2, max_level: 4, min_base: 15, min_step: 9, max_base: 65, max_step: 9, supported_tag: "minecraft:enchantable/mace", primary_tag: None, exclusive_tag: Some("minecraft:exclusive_set/damage") },
    EnchSpecDef { short: "channeling", full: "minecraft:channeling", weight: 1, max_level: 1, min_base: 25, min_step: 0, max_base: 50, max_step: 0, supported_tag: "minecraft:enchantable/trident", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "density", full: "minecraft:density", weight: 5, max_level: 5, min_base: 5, min_step: 8, max_base: 25, max_step: 8, supported_tag: "minecraft:enchantable/mace", primary_tag: None, exclusive_tag: Some("minecraft:exclusive_set/damage") },
    EnchSpecDef { short: "depth_strider", full: "minecraft:depth_strider", weight: 2, max_level: 3, min_base: 10, min_step: 10, max_base: 25, max_step: 10, supported_tag: "minecraft:enchantable/foot_armor", primary_tag: None, exclusive_tag: Some("minecraft:exclusive_set/boots") },
    EnchSpecDef { short: "efficiency", full: "minecraft:efficiency", weight: 10, max_level: 5, min_base: 1, min_step: 10, max_base: 51, max_step: 10, supported_tag: "minecraft:enchantable/mining", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "feather_falling", full: "minecraft:feather_falling", weight: 5, max_level: 4, min_base: 5, min_step: 6, max_base: 11, max_step: 6, supported_tag: "minecraft:enchantable/foot_armor", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "fire_aspect", full: "minecraft:fire_aspect", weight: 2, max_level: 2, min_base: 10, min_step: 20, max_base: 60, max_step: 20, supported_tag: "minecraft:enchantable/fire_aspect", primary_tag: Some("minecraft:enchantable/melee_weapon"), exclusive_tag: None },
    EnchSpecDef { short: "fire_protection", full: "minecraft:fire_protection", weight: 5, max_level: 4, min_base: 10, min_step: 8, max_base: 18, max_step: 8, supported_tag: "minecraft:enchantable/armor", primary_tag: None, exclusive_tag: Some("minecraft:exclusive_set/armor") },
    EnchSpecDef { short: "flame", full: "minecraft:flame", weight: 2, max_level: 1, min_base: 20, min_step: 0, max_base: 50, max_step: 0, supported_tag: "minecraft:enchantable/bow", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "fortune", full: "minecraft:fortune", weight: 2, max_level: 3, min_base: 15, min_step: 9, max_base: 65, max_step: 9, supported_tag: "minecraft:enchantable/mining_loot", primary_tag: None, exclusive_tag: Some("minecraft:exclusive_set/mining") },
    EnchSpecDef { short: "frost_walker", full: "minecraft:frost_walker", weight: 2, max_level: 2, min_base: 10, min_step: 10, max_base: 25, max_step: 10, supported_tag: "minecraft:enchantable/foot_armor", primary_tag: None, exclusive_tag: Some("minecraft:exclusive_set/boots") },
    EnchSpecDef { short: "impaling", full: "minecraft:impaling", weight: 2, max_level: 5, min_base: 1, min_step: 8, max_base: 21, max_step: 8, supported_tag: "minecraft:enchantable/trident", primary_tag: None, exclusive_tag: Some("minecraft:exclusive_set/damage") },
    EnchSpecDef { short: "infinity", full: "minecraft:infinity", weight: 1, max_level: 1, min_base: 20, min_step: 0, max_base: 50, max_step: 0, supported_tag: "minecraft:enchantable/bow", primary_tag: None, exclusive_tag: Some("minecraft:exclusive_set/bow") },
    EnchSpecDef { short: "knockback", full: "minecraft:knockback", weight: 5, max_level: 2, min_base: 5, min_step: 20, max_base: 55, max_step: 20, supported_tag: "minecraft:enchantable/melee_weapon", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "looting", full: "minecraft:looting", weight: 2, max_level: 3, min_base: 15, min_step: 9, max_base: 65, max_step: 9, supported_tag: "minecraft:enchantable/melee_weapon", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "loyalty", full: "minecraft:loyalty", weight: 5, max_level: 3, min_base: 12, min_step: 7, max_base: 50, max_step: 0, supported_tag: "minecraft:enchantable/trident", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "luck_of_the_sea", full: "minecraft:luck_of_the_sea", weight: 2, max_level: 3, min_base: 15, min_step: 9, max_base: 65, max_step: 9, supported_tag: "minecraft:enchantable/fishing", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "lunge", full: "minecraft:lunge", weight: 5, max_level: 3, min_base: 5, min_step: 8, max_base: 25, max_step: 8, supported_tag: "minecraft:enchantable/lunge", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "lure", full: "minecraft:lure", weight: 2, max_level: 3, min_base: 15, min_step: 9, max_base: 65, max_step: 9, supported_tag: "minecraft:enchantable/fishing", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "mending", full: "minecraft:mending", weight: 2, max_level: 1, min_base: 25, min_step: 25, max_base: 75, max_step: 25, supported_tag: "minecraft:enchantable/durability", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "multishot", full: "minecraft:multishot", weight: 2, max_level: 1, min_base: 20, min_step: 0, max_base: 50, max_step: 0, supported_tag: "minecraft:enchantable/crossbow", primary_tag: None, exclusive_tag: Some("minecraft:exclusive_set/crossbow") },
    EnchSpecDef { short: "piercing", full: "minecraft:piercing", weight: 10, max_level: 4, min_base: 1, min_step: 10, max_base: 50, max_step: 0, supported_tag: "minecraft:enchantable/crossbow", primary_tag: None, exclusive_tag: Some("minecraft:exclusive_set/crossbow") },
    EnchSpecDef { short: "power", full: "minecraft:power", weight: 10, max_level: 5, min_base: 1, min_step: 10, max_base: 16, max_step: 10, supported_tag: "minecraft:enchantable/bow", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "projectile_protection", full: "minecraft:projectile_protection", weight: 5, max_level: 4, min_base: 3, min_step: 6, max_base: 9, max_step: 6, supported_tag: "minecraft:enchantable/armor", primary_tag: None, exclusive_tag: Some("minecraft:exclusive_set/armor") },
    EnchSpecDef { short: "protection", full: "minecraft:protection", weight: 10, max_level: 4, min_base: 1, min_step: 11, max_base: 12, max_step: 11, supported_tag: "minecraft:enchantable/armor", primary_tag: None, exclusive_tag: Some("minecraft:exclusive_set/armor") },
    EnchSpecDef { short: "punch", full: "minecraft:punch", weight: 2, max_level: 2, min_base: 12, min_step: 20, max_base: 37, max_step: 20, supported_tag: "minecraft:enchantable/bow", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "quick_charge", full: "minecraft:quick_charge", weight: 5, max_level: 3, min_base: 12, min_step: 20, max_base: 50, max_step: 0, supported_tag: "minecraft:enchantable/crossbow", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "respiration", full: "minecraft:respiration", weight: 2, max_level: 3, min_base: 10, min_step: 10, max_base: 40, max_step: 10, supported_tag: "minecraft:enchantable/head_armor", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "riptide", full: "minecraft:riptide", weight: 2, max_level: 3, min_base: 17, min_step: 7, max_base: 50, max_step: 0, supported_tag: "minecraft:enchantable/trident", primary_tag: None, exclusive_tag: Some("minecraft:exclusive_set/riptide") },
    EnchSpecDef { short: "sharpness", full: "minecraft:sharpness", weight: 10, max_level: 5, min_base: 1, min_step: 11, max_base: 21, max_step: 11, supported_tag: "minecraft:enchantable/sharp_weapon", primary_tag: Some("minecraft:enchantable/melee_weapon"), exclusive_tag: Some("minecraft:exclusive_set/damage") },
    EnchSpecDef { short: "silk_touch", full: "minecraft:silk_touch", weight: 1, max_level: 1, min_base: 15, min_step: 0, max_base: 65, max_step: 0, supported_tag: "minecraft:enchantable/mining_loot", primary_tag: None, exclusive_tag: Some("minecraft:exclusive_set/mining") },
    EnchSpecDef { short: "smite", full: "minecraft:smite", weight: 5, max_level: 5, min_base: 5, min_step: 8, max_base: 25, max_step: 8, supported_tag: "minecraft:enchantable/weapon", primary_tag: Some("minecraft:enchantable/melee_weapon"), exclusive_tag: Some("minecraft:exclusive_set/damage") },
    EnchSpecDef { short: "soul_speed", full: "minecraft:soul_speed", weight: 1, max_level: 3, min_base: 10, min_step: 10, max_base: 25, max_step: 10, supported_tag: "minecraft:enchantable/foot_armor", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "sweeping_edge", full: "minecraft:sweeping_edge", weight: 2, max_level: 3, min_base: 5, min_step: 9, max_base: 20, max_step: 9, supported_tag: "minecraft:enchantable/sweeping", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "swift_sneak", full: "minecraft:swift_sneak", weight: 1, max_level: 3, min_base: 25, min_step: 25, max_base: 75, max_step: 25, supported_tag: "minecraft:enchantable/leg_armor", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "thorns", full: "minecraft:thorns", weight: 1, max_level: 3, min_base: 10, min_step: 20, max_base: 60, max_step: 20, supported_tag: "minecraft:enchantable/armor", primary_tag: Some("minecraft:enchantable/chest_armor"), exclusive_tag: None },
    EnchSpecDef { short: "unbreaking", full: "minecraft:unbreaking", weight: 5, max_level: 3, min_base: 5, min_step: 8, max_base: 55, max_step: 8, supported_tag: "minecraft:enchantable/durability", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "vanishing_curse", full: "minecraft:vanishing_curse", weight: 1, max_level: 1, min_base: 25, min_step: 0, max_base: 50, max_step: 0, supported_tag: "minecraft:enchantable/vanishing", primary_tag: None, exclusive_tag: None },
    EnchSpecDef { short: "wind_burst", full: "minecraft:wind_burst", weight: 2, max_level: 3, min_base: 15, min_step: 9, max_base: 65, max_step: 9, supported_tag: "minecraft:enchantable/mace", primary_tag: None, exclusive_tag: None },
];

/// Vanilla 26.3 `DataComponents.ENCHANTABLE` defaults (`Items.java`, `ToolMaterial.java`, `ArmorMaterials.java`).
fn default_item_enchantable(short_name: &str) -> u8 {
    match short_name {
        // Explicit `.enchantable(...)` items
        "bow" | "book" | "fishing_rod" | "trident" | "crossbow" => 1,
        "mace" => 15,
        // Turtle helmet (`ArmorMaterials.TURTLE_SCUTE`)
        "turtle_helmet" => 9,
        // Armor (`Item.Properties.humanoidArmor`)
        "leather_helmet" | "leather_chestplate" | "leather_leggings" | "leather_boots" => 15,
        "copper_helmet" | "copper_chestplate" | "copper_leggings" | "copper_boots" => 8,
        "chainmail_helmet" | "chainmail_chestplate" | "chainmail_leggings" | "chainmail_boots" => 12,
        "iron_helmet" | "iron_chestplate" | "iron_leggings" | "iron_boots" => 9,
        "golden_helmet" | "golden_chestplate" | "golden_leggings" | "golden_boots" => 25,
        "diamond_helmet" | "diamond_chestplate" | "diamond_leggings" | "diamond_boots" => 10,
        "netherite_helmet" | "netherite_chestplate" | "netherite_leggings" | "netherite_boots" => 15,
        // Tools & spears (`ToolMaterial.applyCommonProperties` / `Item.Properties.spear`)
        "wooden_sword" | "wooden_pickaxe" | "wooden_axe" | "wooden_shovel" | "wooden_hoe" | "wooden_spear" => 15,
        "stone_sword" | "stone_pickaxe" | "stone_axe" | "stone_shovel" | "stone_hoe" | "stone_spear" => 5,
        "copper_sword" | "copper_pickaxe" | "copper_axe" | "copper_shovel" | "copper_hoe" | "copper_spear" => 13,
        "iron_sword" | "iron_pickaxe" | "iron_axe" | "iron_shovel" | "iron_hoe" | "iron_spear" => 14,
        "diamond_sword" | "diamond_pickaxe" | "diamond_axe" | "diamond_shovel" | "diamond_hoe" | "diamond_spear" => 10,
        "golden_sword" | "golden_pickaxe" | "golden_axe" | "golden_shovel" | "golden_hoe" | "golden_spear" => 22,
        "netherite_sword" | "netherite_pickaxe" | "netherite_axe" | "netherite_shovel" | "netherite_hoe" | "netherite_spear" => 15,
        _ => 0,
    }
}

#[derive(Clone, Copy, Debug)]
struct TableEnchant {
    reg_id: u32,
    full_name: &'static str,
    weight: i32,
    max_level: i32,
    min_base: i32,
    min_step: i32,
    max_base: i32,
    max_step: i32,
    /// Bitmask over `table_enchants` indices `0..len` that are mutually exclusive with this enchantment.
    exclusive_mask: u64,
}

struct EnchantLut {
    book_id: u32,
    enchanted_book_id: u32,
    lapis_id: u32,
    enchanting_table_flag: Vec<bool>,
    power_provider_flag: Vec<bool>,
    power_transmitter_flag: Vec<bool>,
    item_enchantable_value: Vec<u8>,
    /// Enchantments in `#minecraft:in_enchanting_table`, in exact tag order.
    table_enchants: Vec<TableEnchant>,
    /// Per-item bitmask over `table_enchants` indices where `Enchantment.isPrimaryItem(item)` is true.
    item_primary_mask: Vec<u64>,
    /// `(min_base, min_step)` indexed by `minecraft:enchantment` registry id (`Enchantment.getMinCost`).
    min_cost_by_id: Vec<(i32, i32)>,
}

static LUT: OnceLock<EnchantLut> = OnceLock::new();

fn lut() -> &'static EnchantLut {
    LUT.get_or_init(|| {
        let d = rine_data::get();
        let item_reg = d.registries.reg("minecraft:item");
        let n_items = item_reg.entries.len();
        let book_id = item_reg.id("minecraft:book").unwrap_or(u32::MAX);
        let enchanted_book_id = item_reg.id("minecraft:enchanted_book").unwrap_or(u32::MAX);
        let lapis_id = item_reg.id("minecraft:lapis_lazuli").unwrap_or(u32::MAX);

        let n_states = d.blocks.states.len();
        let mut enchanting_table_flag = vec![false; n_states];
        let mut power_provider_flag = vec![false; n_states];
        let mut power_transmitter_flag = vec![false; n_states];
        for s in 0..n_states {
            let bname = d.blocks.block_of(s as u16).name.as_str();
            if bname == "minecraft:enchanting_table" {
                enchanting_table_flag[s] = true;
            }
            if d.registries.tag_contains("minecraft:block", "minecraft:enchantment_power_provider", bname) {
                power_provider_flag[s] = true;
            }
            if d.registries.tag_contains("minecraft:block", "minecraft:enchantment_power_transmitter", bname) {
                power_transmitter_flag[s] = true;
            }
        }

        let mut item_enchantable_value = vec![0u8; n_items];
        for (id, name) in item_reg.entries.iter().enumerate() {
            let short = name.strip_prefix("minecraft:").unwrap_or(name.as_str());
            item_enchantable_value[id] = default_item_enchantable(short);
        }

        // Build `table_enchants` in exact `#minecraft:in_enchanting_table` tag order.
        let ench_reg = d.registries.find("minecraft:enchantment");
        let mut min_cost_by_id = vec![(0i32, 0i32); ench_reg.map_or(0, |r| r.entries.len())];
        if let Some(reg) = ench_reg {
            for def in ENCH_DEFS {
                if let Some(id) = reg.id_with_default_ns(def.short) {
                    if let Some(slot) = min_cost_by_id.get_mut(id as usize) {
                        *slot = (def.min_base, def.min_step);
                    }
                }
            }
        }
        let mut table_enchants = Vec::new();
        let mut table_defs: Vec<&'static EnchSpecDef> = Vec::new();
        if let (Some(reg), Some(ench_tags)) = (ench_reg, d.registries.tags.get("minecraft:enchantment")) {
            if let Some(in_table) = ench_tags.get("minecraft:in_enchanting_table") {
                for entry in in_table {
                    let short = entry.strip_prefix("minecraft:").unwrap_or(entry.as_str());
                    if let (Some(reg_id), Some(def)) = (
                        reg.id_with_default_ns(entry),
                        ENCH_DEFS.iter().find(|e| e.short == short),
                    ) {
                        table_enchants.push(TableEnchant {
                            reg_id,
                            full_name: def.full,
                            weight: def.weight,
                            max_level: def.max_level,
                            min_base: def.min_base,
                            min_step: def.min_step,
                            max_base: def.max_base,
                            max_step: def.max_step,
                            exclusive_mask: 0,
                        });
                        table_defs.push(def);
                    }
                }
            }
            // Populate symmetric exclusive_mask over `table_enchants` indices.
            for i in 0..table_enchants.len() {
                if let Some(ex_tag) = table_defs[i].exclusive_tag {
                    let mut mask = 0u64;
                    for (j, te) in table_enchants.iter().enumerate() {
                        if j < 64 && d.registries.tag_contains("minecraft:enchantment", ex_tag, te.full_name) {
                            mask |= 1u64 << j;
                        }
                    }
                    table_enchants[i].exclusive_mask = mask;
                }
            }
            // Enforce symmetry (`Enchantment.areCompatible`: !a.exclusiveSet.contains(b) && !b.exclusiveSet.contains(a)).
            for i in 0..table_enchants.len() {
                let mi = table_enchants[i].exclusive_mask;
                for j in 0..table_enchants.len() {
                    if j < 64 && (mi & (1u64 << j)) != 0 && i < 64 {
                        table_enchants[j].exclusive_mask |= 1u64 << i;
                    }
                }
            }
        }

        // Precompute `item_primary_mask[item_id]` (`Enchantment.isPrimaryItem`).
        let mut item_primary_mask = vec![0u64; n_items];
        for (i, def) in table_defs.iter().enumerate() {
            if i >= 64 {
                break;
            }
            let bit = 1u64 << i;
            for (item_id, name) in item_reg.entries.iter().enumerate() {
                if !d.registries.tag_contains("minecraft:item", def.supported_tag, name) {
                    continue;
                }
                if let Some(pri) = def.primary_tag {
                    if !d.registries.tag_contains("minecraft:item", pri, name) {
                        continue;
                    }
                }
                item_primary_mask[item_id] |= bit;
            }
        }

        EnchantLut {
            book_id,
            enchanted_book_id,
            lapis_id,
            enchanting_table_flag,
            power_provider_flag,
            power_transmitter_flag,
            item_enchantable_value,
            table_enchants,
            item_primary_mask,
            min_cost_by_id,
        }
    })
}

#[inline]
pub fn is_enchanting_table_state(state: u16) -> bool {
    lut().enchanting_table_flag.get(state as usize).copied().unwrap_or(false)
}

#[inline]
pub fn is_lapis(item: u32) -> bool {
    item == lut().lapis_id
}
/// Vanilla `Enchantment.getMinCost(int level)` (`min_base + min_step * (level - 1)`).
#[inline]
pub fn enchantment_min_cost(reg_id: u32, level: i32) -> i32 {
    let (base, step) = lut().min_cost_by_id.get(reg_id as usize).copied().unwrap_or((0, 0));
    base + step * (level - 1)
}

/// Vanilla `EnchantingTableBlock.isValidBookShelf(level, pos, offset)` summed over `BOOKSHELF_OFFSETS`.
#[inline]
pub fn count_bookshelves<F: Fn(i32, i32, i32) -> u16>(pos: BlockPos, get_block: F) -> i32 {
    let l = lut();
    let mut count = 0i32;
    for &(dx, dy, dz) in &BOOKSHELF_OFFSETS {
        let shelf = get_block(pos.x + dx, pos.y + dy, pos.z + dz);
        if !l.power_provider_flag.get(shelf as usize).copied().unwrap_or(false) {
            continue;
        }
        let between = get_block(pos.x + dx / 2, pos.y + dy, pos.z + dz / 2);
        if l.power_transmitter_flag.get(between as usize).copied().unwrap_or(false) {
            count += 1;
        }
    }
    count
}

/// Vanilla `DataComponents.ENCHANTABLE` value (`0` when absent or removed).
#[inline]
pub fn enchantable_value(stack: &Stack) -> i32 {
    if stack.is_empty() {
        return 0;
    }
    let c = components::ids();
    if stack.is_component_removed(c.enchantable) {
        return 0;
    }
    if let Some(tag) = stack.component_nbt(c.enchantable) {
        if let Some(v) = tag.get("value").and_then(Tag::as_int).or_else(|| tag.as_int()) {
            return v.max(0);
        }
    }
    lut().item_enchantable_value.get(stack.item as usize).copied().unwrap_or(0) as i32
}

/// Vanilla `ItemStack.isEnchantable()`: `has(ENCHANTABLE) && enchantments != null && enchantments.isEmpty()`.
#[inline]
pub fn is_enchantable(stack: &Stack) -> bool {
    if enchantable_value(stack) <= 0 {
        return false;
    }
    let c = components::ids();
    if stack.is_component_removed(c.enchantments) {
        return false;
    }
    match stack.component_nbt(c.enchantments) {
        None => true,
        Some(tag) => match tag.get("levels") {
            Some(Tag::Compound(f)) => f.is_empty(),
            _ => match tag {
                Tag::Compound(f) => f.is_empty(),
                _ => true,
            },
        },
    }
}

/// Vanilla `EnchantmentHelper.getEnchantmentCost(random, slot, bookcases, itemStack)`.
#[inline]
pub fn get_enchantment_cost(rng: &mut LegacyRng, slot: usize, bookcases: i32, enchantable: i32) -> i32 {
    if enchantable <= 0 {
        return 0;
    }
    let b = bookcases.min(15);
    let selected = rng.next_int(8) + 1 + (b >> 1) + rng.next_int(b + 1);
    if slot == 0 {
        (selected / 3).max(1)
    } else if slot == 1 {
        selected * 2 / 3 + 1
    } else {
        selected.max(b * 2)
    }
}

/// Chosen `(table_idx, reg_id, level)` entry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChosenEnchant {
    pub table_idx: u8,
    pub reg_id: u32,
    pub level: i32,
}

/// Stack-allocated candidate list (max 44 > 43 total vanilla enchantments).
const MAX_CANDS: usize = 44;
const MAX_RESULTS: usize = 16;

#[derive(Clone, Copy, Default)]
struct Cand {
    table_idx: u8,
    reg_id: u32,
    level: i32,
    weight: i32,
    exclusive_mask: u64,
}

/// Vanilla `EnchantmentHelper.selectEnchantment(random, itemStack, enchantmentCost, source)`
/// using `#minecraft:in_enchanting_table` with zero heap allocations.
fn select_enchantment(
    rng: &mut LegacyRng,
    item_id: u32,
    enchantable: i32,
    mut cost: i32,
    out: &mut [ChosenEnchant; MAX_RESULTS],
) -> usize {
    if enchantable <= 0 {
        return 0;
    }
    let l = lut();
    let is_book = item_id == l.book_id;
    let primary_mask = l.item_primary_mask.get(item_id as usize).copied().unwrap_or(0);

    let bonus_bound = enchantable / 4 + 1;
    cost += 1 + rng.next_int(bonus_bound) + rng.next_int(bonus_bound);
    let random_span = (rng.next_float() + rng.next_float() - 1.0_f32) * 0.15_f32;
    cost = java_round_f32((cost as f32) + (cost as f32) * random_span).clamp(1, i32::MAX);

    // `EnchantmentHelper.getAvailableEnchantmentResults`
    let mut cands = [Cand::default(); MAX_CANDS];
    let mut n = 0usize;
    for (idx, te) in l.table_enchants.iter().enumerate() {
        if !is_book && (idx >= 64 || (primary_mask & (1u64 << idx)) == 0) {
            continue;
        }
        for level in (1..=te.max_level).rev() {
            let min_c = te.min_base + te.min_step * (level - 1);
            let max_c = te.max_base + te.max_step * (level - 1);
            if cost >= min_c && cost <= max_c {
                if n < MAX_CANDS {
                    cands[n] = Cand {
                        table_idx: idx as u8,
                        reg_id: te.reg_id,
                        level,
                        weight: te.weight,
                        exclusive_mask: te.exclusive_mask,
                    };
                    n += 1;
                }
                break;
            }
        }
    }
    if n == 0 {
        return 0;
    }

    let mut res_len = 0usize;
    if let Some(pick) = pick_weighted(rng, &cands[..n]) {
        out[res_len] = ChosenEnchant { table_idx: pick.table_idx, reg_id: pick.reg_id, level: pick.level };
        res_len += 1;
    }

    while rng.next_int(50) <= cost {
        if res_len > 0 {
            let last = out[res_len - 1];
            let last_idx = last.table_idx as usize;
            let last_mask = l.table_enchants[last_idx].exclusive_mask;
            let mut w = 0usize;
            for r in 0..n {
                let c = cands[r];
                let ci = c.table_idx as usize;
                let compat = ci != last_idx
                    && (ci >= 64 || (last_mask & (1u64 << ci)) == 0)
                    && (last_idx >= 64 || (c.exclusive_mask & (1u64 << last_idx)) == 0);
                if compat {
                    cands[w] = c;
                    w += 1;
                }
            }
            n = w;
        }
        if n == 0 {
            break;
        }
        if let Some(pick) = pick_weighted(rng, &cands[..n]) {
            if res_len < MAX_RESULTS {
                out[res_len] = ChosenEnchant { table_idx: pick.table_idx, reg_id: pick.reg_id, level: pick.level };
                res_len += 1;
            }
        }
        cost /= 2;
    }

    res_len
}

/// Vanilla `WeightedRandom.getRandomItem`.
#[inline]
fn pick_weighted(rng: &mut LegacyRng, cands: &[Cand]) -> Option<Cand> {
    let total: i32 = cands.iter().map(|c| c.weight).sum();
    if total <= 0 {
        return None;
    }
    let mut roll = rng.next_int(total);
    for &c in cands {
        roll -= c.weight;
        if roll < 0 {
            return Some(c);
        }
    }
    None
}

/// Vanilla `EnchantmentMenu.getEnchantmentList(access, itemStack, slot, enchantmentCost)`.
fn get_enchantment_list(
    rng: &mut LegacyRng,
    seed: i32,
    item_id: u32,
    enchantable: i32,
    slot: usize,
    cost: i32,
    out: &mut [ChosenEnchant; MAX_RESULTS],
) -> usize {
    rng.set_seed(seed.wrapping_add(slot as i32) as i64);
    let mut len = select_enchantment(rng, item_id, enchantable, cost, out);
    if item_id == lut().book_id && len > 1 {
        let remove_idx = rng.next_int(len as i32) as usize;
        for i in remove_idx..len - 1 {
            out[i] = out[i + 1];
        }
        len -= 1;
    }
    len
}

/// Apply enchantments onto `item` (`ItemStack.enchant` + `BOOK -> ENCHANTED_BOOK` transmute).
fn apply_enchantments(item: &mut Stack, chosen: &[ChosenEnchant]) {
    let l = lut();
    let c = components::ids();
    let target_comp = if item.item == l.book_id {
        item.item = l.enchanted_book_id;
        c.stored_enchantments
    } else if item.item == l.enchanted_book_id {
        c.stored_enchantments
    } else {
        c.enchantments
    };

    let mut fields: Vec<(String, Tag)> = Vec::with_capacity(chosen.len());
    for &ch in chosen {
        if let Some(te) = l.table_enchants.get(ch.table_idx as usize) {
            if let Some(existing) = fields.iter_mut().find(|(k, _)| k == te.full_name) {
                let prev = existing.1.as_int().unwrap_or(0);
                existing.1 = Tag::Int(prev.max(ch.level).min(255));
            } else {
                fields.push((te.full_name.to_string(), Tag::Int(ch.level.min(255))));
            }
        }
    }
    if !fields.is_empty() {
        item.set_component_nbt(target_comp, Tag::Compound(fields));
    }
}

/// Per-open-window `EnchantmentMenu` state.
#[derive(Clone, Copy, Debug)]
pub struct EnchantingState {
    seed: i32,
    costs: [i32; 3],
    enchant_clue: [i32; 3],
    level_clue: [i32; 3],
}

impl Default for EnchantingState {
    fn default() -> Self {
        Self::new(0)
    }
}

impl EnchantingState {
    #[inline]
    pub const fn new(seed: i32) -> Self {
        Self {
            seed,
            costs: [0; 3],
            enchant_clue: [-1; 3],
            level_clue: [-1; 3],
        }
    }

    #[inline]
    pub const fn costs(&self) -> [i32; 3] {
        self.costs
    }

    #[inline]
    pub const fn enchant_clue(&self) -> [i32; 3] {
        self.enchant_clue
    }

    #[inline]
    pub const fn level_clue(&self) -> [i32; 3] {
        self.level_clue
    }

    #[inline]
    pub const fn seed(&self) -> i32 {
        self.seed
    }

    /// Vanilla `EnchantmentMenu` 10 `DataSlot`s for `ClientboundContainerSetDataPacket`.
    /// Slot 3 (`enchantmentSeed`) uses low-16-bit truncation matching Java `FriendlyByteBuf.writeShort`.
    #[inline]
    pub const fn data_slots(&self) -> [(i32, i32); 10] {
        [
            (0, self.costs[0]),
            (1, self.costs[1]),
            (2, self.costs[2]),
            (3, (self.seed as i16) as i32),
            (4, self.enchant_clue[0]),
            (5, self.enchant_clue[1]),
            (6, self.enchant_clue[2]),
            (7, self.level_clue[0]),
            (8, self.level_clue[1]),
            (9, self.level_clue[2]),
        ]
    }

    /// Vanilla `EnchantmentMenu.slotsChanged` + `fillEnchantmentOffers`.
    pub fn recompute(&mut self, item: &Stack, bookcases: i32) {
        if item.is_empty() || !is_enchantable(item) {
            self.costs = [0; 3];
            self.enchant_clue = [-1; 3];
            self.level_clue = [-1; 3];
            return;
        }
        let ench_val = enchantable_value(item);
        let mut rng = LegacyRng::new(self.seed as i64);
        for slot in 0..3 {
            let mut cost = get_enchantment_cost(&mut rng, slot, bookcases, ench_val);
            self.enchant_clue[slot] = -1;
            self.level_clue[slot] = -1;
            if cost < slot as i32 + 1 {
                cost = 0;
            }
            self.costs[slot] = cost;
        }
        let mut buf = [ChosenEnchant::default(); MAX_RESULTS];
        for slot in 0..3 {
            if self.costs[slot] > 0 {
                let len = get_enchantment_list(&mut rng, self.seed, item.item, ench_val, slot, self.costs[slot], &mut buf);
                if len > 0 {
                    let pick = buf[rng.next_int(len as i32) as usize];
                    self.enchant_clue[slot] = pick.reg_id as i32;
                    self.level_clue[slot] = pick.level;
                }
            }
        }
    }

    /// Vanilla `EnchantmentMenu.clickMenuButton(player, buttonId)`.
    /// Returns `Some(enchantment_cost)` (1, 2, or 3) if the enchant succeeded.
    pub fn perform_enchant(
        &mut self,
        item: &mut Stack,
        lapis: &mut Stack,
        button_id: usize,
        xp_level: i32,
        creative: bool,
        new_seed: i32,
        bookcases: i32,
    ) -> Option<i32> {
        if button_id >= 3 {
            return None;
        }
        let enchantment_cost = button_id as i32 + 1;
        if (lapis.is_empty() || lapis.count < enchantment_cost) && !creative {
            return None;
        }
        if self.costs[button_id] <= 0
            || item.is_empty()
            || ((xp_level < enchantment_cost || xp_level < self.costs[button_id]) && !creative)
        {
            return None;
        }
        let ench_val = enchantable_value(item);
        if ench_val <= 0 {
            return None;
        }
        let mut rng = LegacyRng::new(0);
        let mut chosen = [ChosenEnchant::default(); MAX_RESULTS];
        let len = get_enchantment_list(
            &mut rng,
            self.seed,
            item.item,
            ench_val,
            button_id,
            self.costs[button_id],
            &mut chosen,
        );
        if len == 0 {
            return None;
        }

        apply_enchantments(item, &chosen[..len]);
        if !creative {
            lapis.count -= enchantment_cost;
            if lapis.count <= 0 {
                *lapis = Stack::EMPTY;
            }
        }
        self.seed = new_seed;
        self.recompute(item, bookcases);
        Some(enchantment_cost)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn item_id(name: &str) -> u32 {
        rine_data::get().registries.reg("minecraft:item").id(name).unwrap()
    }

    #[test]
    fn legacy_rng_and_cost_formula_match_vanilla_bounds() {
        rine_data::init();
        let sword = Stack::new(item_id("minecraft:diamond_sword"), 1);
        let mut st0 = EnchantingState::new(12345);
        st0.recompute(&sword, 0);
        assert!(st0.costs()[0] >= 1 && st0.costs()[0] <= 8);
        assert!(st0.costs()[2] <= 8);

        let mut st15 = EnchantingState::new(12345);
        st15.recompute(&sword, 15);
        assert_eq!(st15.costs()[2], 30, "15 bookshelves always yield level 30 in slot 2");

        // Bookshelves above 15 are capped to 15 (`EnchantmentHelper.getEnchantmentCost`).
        let mut st30 = EnchantingState::new(12345);
        st30.recompute(&sword, 30);
        assert_eq!(st15.costs(), st30.costs());
        assert_eq!(st15.enchant_clue(), st30.enchant_clue());
        assert_eq!(st15.level_clue(), st30.level_clue());
    }

    #[test]
    fn bookshelf_offsets_and_transmitter_blocking() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let air = 0u16;
        let shelf = b.default_state("minecraft:bookshelf");
        let torch = b.default_state("minecraft:torch");
        let grass = b.default_state("minecraft:short_grass");
        let pos = BlockPos::new(10, 64, 10);

        // Place bookshelves at all 32 offsets: count == 32 when air is between.
        let all_shelves = count_bookshelves(pos, |x, y, z| {
            let (dx, dy, dz) = (x - pos.x, y - pos.y, z - pos.z);
            if (0..=1).contains(&dy) && (dx.abs() == 2 || dz.abs() == 2) && dx.abs() <= 2 && dz.abs() <= 2 {
                shelf
            } else {
                air
            }
        });
        assert_eq!(all_shelves, 32);

        // A torch at (11, 64, 10) blocks bookshelves whose midpoint (dx/2, dy, dz/2) is (1, 0, 0):
        // that's (2, 0, -1), (2, 0, 0), (2, 0, 1) -> 3 bookshelves blocked.
        let blocked = count_bookshelves(pos, |x, y, z| {
            let (dx, dy, dz) = (x - pos.x, y - pos.y, z - pos.z);
            if dx == 1 && dy == 0 && dz == 0 {
                torch
            } else if (0..=1).contains(&dy) && (dx.abs() == 2 || dz.abs() == 2) && dx.abs() <= 2 && dz.abs() <= 2 {
                shelf
            } else {
                air
            }
        });
        assert_eq!(blocked, 29);

        // Short grass is in `#minecraft:enchantment_power_transmitter`, so it does NOT block.
        let transmitted = count_bookshelves(pos, |x, y, z| {
            let (dx, dy, dz) = (x - pos.x, y - pos.y, z - pos.z);
            if dx == 1 && dy == 0 && dz == 0 {
                grass
            } else if (0..=1).contains(&dy) && (dx.abs() == 2 || dz.abs() == 2) && dx.abs() <= 2 && dz.abs() <= 2 {
                shelf
            } else {
                air
            }
        });
        assert_eq!(transmitted, 32);
    }

    #[test]
    fn primary_items_exclude_axe_sharpness_and_boots_thorns() {
        rine_data::init();
        let axe = Stack::new(item_id("minecraft:diamond_axe"), 1);
        let boots = Stack::new(item_id("minecraft:diamond_boots"), 1);
        let reg = rine_data::get().registries.find("minecraft:enchantment").unwrap();
        let sharp_id = reg.id("minecraft:sharpness").unwrap() as i32;
        let smite_id = reg.id("minecraft:smite").unwrap() as i32;
        let boa_id = reg.id("minecraft:bane_of_arthropods").unwrap() as i32;
        let thorns_id = reg.id("minecraft:thorns").unwrap() as i32;

        for seed in 1..200 {
            let mut st_axe = EnchantingState::new(seed);
            st_axe.recompute(&axe, 15);
            for clue in st_axe.enchant_clue() {
                assert_ne!(clue, sharp_id);
                assert_ne!(clue, smite_id);
                assert_ne!(clue, boa_id);
            }

            let mut st_boots = EnchantingState::new(seed);
            st_boots.recompute(&boots, 15);
            for clue in st_boots.enchant_clue() {
                assert_ne!(clue, thorns_id);
            }
        }
    }

    #[test]
    fn book_transmutes_to_enchanted_book_and_clue_matches_result() {
        rine_data::init();
        let book_id = item_id("minecraft:book");
        let ench_book_id = item_id("minecraft:enchanted_book");
        let lapis_id = item_id("minecraft:lapis_lazuli");
        let c = components::ids();
        let reg = rine_data::get().registries.find("minecraft:enchantment").unwrap();

        let mut book = Stack::new(book_id, 1);
        book.set_component_nbt(c.custom_name, Tag::String("My Spellbook".into()));
        let mut lapis = Stack::new(lapis_id, 5);
        let mut st = EnchantingState::new(424242);
        st.recompute(&book, 15);
        assert_eq!(st.costs()[2], 30);
        let clue_id = st.enchant_clue()[2];
        let clue_lvl = st.level_clue()[2];
        assert!(clue_id >= 0 && clue_lvl >= 1);
        let clue_name = reg.name(clue_id as u32).unwrap();

        // Survival with insufficient XP is rejected.
        assert_eq!(st.perform_enchant(&mut book, &mut lapis, 2, 29, false, 999, 15), None);
        assert_eq!(book.item, book_id);
        assert_eq!(lapis.count, 5);

        // Survival with 30 XP succeeds, consumes 3 lapis, transmutes book -> enchanted_book.
        let cost = st.perform_enchant(&mut book, &mut lapis, 2, 30, false, 999, 15);
        assert_eq!(cost, Some(3));
        assert_eq!(book.item, ench_book_id);
        assert_eq!(lapis.count, 2);
        assert_eq!(book.component_nbt(c.custom_name), Some(&Tag::String("My Spellbook".into())));
        let stored = book.component_nbt(c.stored_enchantments).expect("stored_enchantments set");
        assert_eq!(stored.get(clue_name).and_then(Tag::as_int), Some(clue_lvl));

        // After enchanting, enchanted_book is not enchantable -> offers cleared & seed updated.
        assert_eq!(st.seed(), 999);
        assert_eq!(st.costs(), [0, 0, 0]);
        assert_eq!(st.enchant_clue(), [-1, -1, -1]);
    }

    #[test]
    fn creative_mode_allows_enchanting_without_lapis_or_xp() {
        rine_data::init();
        let mut sword = Stack::new(item_id("minecraft:diamond_sword"), 1);
        let mut lapis = Stack::EMPTY;
        let mut st = EnchantingState::new(777);
        st.recompute(&sword, 15);
        assert_eq!(st.costs()[2], 30);

        let cost = st.perform_enchant(&mut sword, &mut lapis, 2, 0, true, 888, 15);
        assert_eq!(cost, Some(3));
        assert!(lapis.is_empty());
        assert!(!is_enchantable(&sword), "already-enchanted sword is no longer enchantable");
        assert_eq!(st.costs(), [0, 0, 0]);
    }
}
