//! Vanilla 26.3 `VillagerTrades`, `TradeSets`, `VillagerProfession`, `VillagerType`,
//! and `PoiTypes` job-site lookup tables.
//!
//! All item IDs, profession IDs, enchantment specs, potion IDs, and workstation block states
//! are precomputed once at startup in `TradeLut` for O(1) zero-string runtime lookups.

use super::types::{
    item_max_stack, ItemCost, MerchantOffer, PROF_ARMORER, PROF_BUTCHER, PROF_CARTOGRAPHER, PROF_CLERIC,
    PROF_FARMER, PROF_FISHERMAN, PROF_FLETCHER, PROF_LEATHERWORKER, PROF_LIBRARIAN, PROF_MASON, PROF_NITWIT,
    PROF_SHEPHERD, PROF_TOOLSMITH, PROF_WEAPONSMITH, VTYPE_DESERT, VTYPE_JUNGLE, VTYPE_PLAINS,
    VTYPE_SAVANNA, VTYPE_SNOW, VTYPE_SWAMP, VTYPE_TAIGA,
};
use crate::components::{self, ComponentPatch};
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::OnceLock;

static NEXT_MAP_ID: AtomicI32 = AtomicI32::new(1);

const COLORS: [&str; 16] = [
    "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray",
    "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black",
];

// `DyeColor.textureDiffuseColor` (`DyeColor.java`)
const DYE_RGB: [i32; 16] = [
    16383998, 16351261, 13061821, 3847130, 16701501, 8439583, 15961002, 4673362,
    10329495, 1481884, 8991416, 3949738, 8606770, 6192150, 11546150, 1908001,
];

const PROF_NAMES: [&str; 15] = [
    "minecraft:none",
    "minecraft:armorer",
    "minecraft:butcher",
    "minecraft:cartographer",
    "minecraft:cleric",
    "minecraft:farmer",
    "minecraft:fisherman",
    "minecraft:fletcher",
    "minecraft:leatherworker",
    "minecraft:librarian",
    "minecraft:mason",
    "minecraft:nitwit",
    "minecraft:shepherd",
    "minecraft:toolsmith",
    "minecraft:weaponsmith",
];

const VTYPE_NAMES: [&str; 7] = [
    "minecraft:desert",
    "minecraft:jungle",
    "minecraft:plains",
    "minecraft:savanna",
    "minecraft:snow",
    "minecraft:swamp",
    "minecraft:taiga",
];

#[inline]
pub fn profession_name(id: u8) -> &'static str {
    PROF_NAMES.get(id as usize).copied().unwrap_or("minecraft:none")
}

#[inline]
pub fn profession_id(name: &str) -> Option<u8> {
    let full = if name.contains(':') { name } else { return PROF_NAMES.iter().position(|&n| n.ends_with(name) && n.len() == 10 + name.len()).map(|i| i as u8) };
    PROF_NAMES.iter().position(|&n| n == full).map(|i| i as u8)
}

#[inline]
pub fn villager_type_name(id: u8) -> &'static str {
    VTYPE_NAMES.get(id as usize).copied().unwrap_or("minecraft:plains")
}

#[inline]
pub fn villager_type_id(name: &str) -> Option<u8> {
    let short = name.strip_prefix("minecraft:").unwrap_or(name);
    match short {
        "desert" => Some(VTYPE_DESERT),
        "jungle" => Some(VTYPE_JUNGLE),
        "plains" => Some(VTYPE_PLAINS),
        "savanna" => Some(VTYPE_SAVANNA),
        "snow" => Some(VTYPE_SNOW),
        "swamp" => Some(VTYPE_SWAMP),
        "taiga" => Some(VTYPE_TAIGA),
        _ => None,
    }
}

#[inline]
pub fn profession_work_sound(prof: u8) -> Option<&'static str> {
    match prof {
        PROF_ARMORER => Some("minecraft:entity.villager.work_armorer"),
        PROF_BUTCHER => Some("minecraft:entity.villager.work_butcher"),
        PROF_CARTOGRAPHER => Some("minecraft:entity.villager.work_cartographer"),
        PROF_CLERIC => Some("minecraft:entity.villager.work_cleric"),
        PROF_FARMER => Some("minecraft:entity.villager.work_farmer"),
        PROF_FISHERMAN => Some("minecraft:entity.villager.work_fisherman"),
        PROF_FLETCHER => Some("minecraft:entity.villager.work_fletcher"),
        PROF_LEATHERWORKER => Some("minecraft:entity.villager.work_leatherworker"),
        PROF_LIBRARIAN => Some("minecraft:entity.villager.work_librarian"),
        PROF_MASON => Some("minecraft:entity.villager.work_mason"),
        PROF_SHEPHERD => Some("minecraft:entity.villager.work_shepherd"),
        PROF_TOOLSMITH => Some("minecraft:entity.villager.work_toolsmith"),
        PROF_WEAPONSMITH => Some("minecraft:entity.villager.work_weaponsmith"),
        _ => None,
    }
}

#[inline]
pub fn profession_display_key(prof: u8) -> &'static str {
    match prof {
        PROF_ARMORER => "entity.minecraft.villager.armorer",
        PROF_BUTCHER => "entity.minecraft.villager.butcher",
        PROF_CARTOGRAPHER => "entity.minecraft.villager.cartographer",
        PROF_CLERIC => "entity.minecraft.villager.cleric",
        PROF_FARMER => "entity.minecraft.villager.farmer",
        PROF_FISHERMAN => "entity.minecraft.villager.fisherman",
        PROF_FLETCHER => "entity.minecraft.villager.fletcher",
        PROF_LEATHERWORKER => "entity.minecraft.villager.leatherworker",
        PROF_LIBRARIAN => "entity.minecraft.villager.librarian",
        PROF_MASON => "entity.minecraft.villager.mason",
        PROF_NITWIT => "entity.minecraft.villager.nitwit",
        PROF_SHEPHERD => "entity.minecraft.villager.shepherd",
        PROF_TOOLSMITH => "entity.minecraft.villager.toolsmith",
        PROF_WEAPONSMITH => "entity.minecraft.villager.weaponsmith",
        _ => "entity.minecraft.villager.none",
    }
}

/// O(1) lookup from block state ID to `VillagerProfession` ID (`PoiTypes`).
#[inline]
pub fn job_site_profession(block_state: u16) -> Option<u8> {
    let p = lut().job_site_by_state.get(block_state as usize).copied().unwrap_or(0);
    (p != 0).then_some(p)
}

#[inline]
fn next_int(rng: &mut u64, bound: i32) -> i32 {
    if bound <= 1 {
        return 0;
    }
    *rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    let r = ((*rng >> 16) as u32) % (bound as u32);
    r as i32
}

#[inline]
fn next_f32(rng: &mut u64) -> f32 {
    *rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    ((*rng >> 40) as f32) / 16_777_216.0
}

// Bitmask of equipment categories for `EnchantWithLevelsFunction` (`ON_TRADED_EQUIPMENT`).
const EQ_HELM: u16 = 1 << 0;
const EQ_CHEST: u16 = 1 << 1;
const EQ_LEGS: u16 = 1 << 2;
const EQ_BOOTS: u16 = 1 << 3;
const EQ_SWORD: u16 = 1 << 4;
const EQ_AXE: u16 = 1 << 5;
const EQ_MINING: u16 = 1 << 6;
const EQ_BOW: u16 = 1 << 7;
const EQ_CROSSBOW: u16 = 1 << 8;
const EQ_FISHING: u16 = 1 << 9;
const EQ_ARMOR: u16 = EQ_HELM | EQ_CHEST | EQ_LEGS | EQ_BOOTS;
const EQ_DURABILITY: u16 = EQ_ARMOR | EQ_SWORD | EQ_AXE | EQ_MINING | EQ_BOW | EQ_CROSSBOW | EQ_FISHING;
const EQ_ALL_EQUIP: u16 = EQ_DURABILITY;

const EX_NONE: u8 = 0;
const EX_ARMOR: u8 = 1;
const EX_BOOTS: u8 = 2;
const EX_DAMAGE: u8 = 3;
const EX_MINING: u8 = 4;
const EX_BOW: u8 = 5;
const EX_CROSSBOW: u8 = 6;

struct EnchDef {
    id: &'static str,
    weight: i32,
    max_level: i32,
    min_base: i32,
    min_step: i32,
    max_base: i32,
    max_step: i32,
    eq_mask: u16,
    exclusive: u8,
    treasure: bool,
}

// All 40 `EnchantmentTags.TRADEABLE` enchantments (`Enchantments.java` + `tradeable.json`).
const TRADEABLE_ENCHANTS: &[EnchDef] = &[
    EnchDef { id: "minecraft:protection", weight: 10, max_level: 4, min_base: 1, min_step: 11, max_base: 12, max_step: 11, eq_mask: EQ_ARMOR, exclusive: EX_ARMOR, treasure: false },
    EnchDef { id: "minecraft:fire_protection", weight: 5, max_level: 4, min_base: 10, min_step: 8, max_base: 18, max_step: 8, eq_mask: EQ_ARMOR, exclusive: EX_ARMOR, treasure: false },
    EnchDef { id: "minecraft:feather_falling", weight: 5, max_level: 4, min_base: 5, min_step: 6, max_base: 11, max_step: 6, eq_mask: EQ_BOOTS, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:blast_protection", weight: 2, max_level: 4, min_base: 5, min_step: 8, max_base: 13, max_step: 8, eq_mask: EQ_ARMOR, exclusive: EX_ARMOR, treasure: false },
    EnchDef { id: "minecraft:projectile_protection", weight: 5, max_level: 4, min_base: 3, min_step: 6, max_base: 9, max_step: 6, eq_mask: EQ_ARMOR, exclusive: EX_ARMOR, treasure: false },
    EnchDef { id: "minecraft:respiration", weight: 2, max_level: 3, min_base: 10, min_step: 10, max_base: 40, max_step: 10, eq_mask: EQ_HELM, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:aqua_affinity", weight: 2, max_level: 1, min_base: 1, min_step: 0, max_base: 41, max_step: 0, eq_mask: EQ_HELM, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:thorns", weight: 1, max_level: 3, min_base: 10, min_step: 20, max_base: 60, max_step: 20, eq_mask: EQ_ARMOR, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:depth_strider", weight: 2, max_level: 3, min_base: 10, min_step: 10, max_base: 25, max_step: 10, eq_mask: EQ_BOOTS, exclusive: EX_BOOTS, treasure: false },
    EnchDef { id: "minecraft:sharpness", weight: 10, max_level: 5, min_base: 1, min_step: 11, max_base: 21, max_step: 11, eq_mask: EQ_SWORD | EQ_AXE, exclusive: EX_DAMAGE, treasure: false },
    EnchDef { id: "minecraft:smite", weight: 5, max_level: 5, min_base: 5, min_step: 8, max_base: 25, max_step: 8, eq_mask: EQ_SWORD | EQ_AXE, exclusive: EX_DAMAGE, treasure: false },
    EnchDef { id: "minecraft:bane_of_arthropods", weight: 5, max_level: 5, min_base: 5, min_step: 8, max_base: 25, max_step: 8, eq_mask: EQ_SWORD | EQ_AXE, exclusive: EX_DAMAGE, treasure: false },
    EnchDef { id: "minecraft:knockback", weight: 5, max_level: 2, min_base: 5, min_step: 20, max_base: 55, max_step: 20, eq_mask: EQ_SWORD, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:fire_aspect", weight: 2, max_level: 2, min_base: 10, min_step: 20, max_base: 60, max_step: 20, eq_mask: EQ_SWORD, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:looting", weight: 2, max_level: 3, min_base: 15, min_step: 9, max_base: 65, max_step: 9, eq_mask: EQ_SWORD, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:sweeping_edge", weight: 2, max_level: 3, min_base: 5, min_step: 9, max_base: 20, max_step: 9, eq_mask: EQ_SWORD, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:efficiency", weight: 10, max_level: 5, min_base: 1, min_step: 10, max_base: 51, max_step: 10, eq_mask: EQ_MINING | EQ_AXE, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:silk_touch", weight: 1, max_level: 1, min_base: 15, min_step: 0, max_base: 65, max_step: 0, eq_mask: EQ_MINING | EQ_AXE, exclusive: EX_MINING, treasure: false },
    EnchDef { id: "minecraft:unbreaking", weight: 5, max_level: 3, min_base: 5, min_step: 8, max_base: 55, max_step: 8, eq_mask: EQ_DURABILITY, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:fortune", weight: 2, max_level: 3, min_base: 15, min_step: 9, max_base: 65, max_step: 9, eq_mask: EQ_MINING | EQ_AXE, exclusive: EX_MINING, treasure: false },
    EnchDef { id: "minecraft:power", weight: 10, max_level: 5, min_base: 1, min_step: 10, max_base: 16, max_step: 10, eq_mask: EQ_BOW, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:punch", weight: 2, max_level: 2, min_base: 12, min_step: 20, max_base: 37, max_step: 20, eq_mask: EQ_BOW, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:flame", weight: 2, max_level: 1, min_base: 20, min_step: 0, max_base: 50, max_step: 0, eq_mask: EQ_BOW, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:infinity", weight: 1, max_level: 1, min_base: 20, min_step: 0, max_base: 50, max_step: 0, eq_mask: EQ_BOW, exclusive: EX_BOW, treasure: false },
    EnchDef { id: "minecraft:luck_of_the_sea", weight: 2, max_level: 3, min_base: 15, min_step: 9, max_base: 65, max_step: 9, eq_mask: EQ_FISHING, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:lure", weight: 2, max_level: 3, min_base: 15, min_step: 9, max_base: 65, max_step: 9, eq_mask: EQ_FISHING, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:loyalty", weight: 5, max_level: 3, min_base: 12, min_step: 7, max_base: 50, max_step: 0, eq_mask: 0, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:impaling", weight: 2, max_level: 5, min_base: 1, min_step: 8, max_base: 21, max_step: 8, eq_mask: 0, exclusive: EX_DAMAGE, treasure: false },
    EnchDef { id: "minecraft:riptide", weight: 2, max_level: 3, min_base: 17, min_step: 7, max_base: 50, max_step: 0, eq_mask: 0, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:channeling", weight: 1, max_level: 1, min_base: 25, min_step: 0, max_base: 50, max_step: 0, eq_mask: 0, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:multishot", weight: 2, max_level: 1, min_base: 20, min_step: 0, max_base: 50, max_step: 0, eq_mask: EQ_CROSSBOW, exclusive: EX_CROSSBOW, treasure: false },
    EnchDef { id: "minecraft:quick_charge", weight: 5, max_level: 3, min_base: 12, min_step: 20, max_base: 50, max_step: 0, eq_mask: EQ_CROSSBOW, exclusive: EX_NONE, treasure: false },
    EnchDef { id: "minecraft:piercing", weight: 10, max_level: 4, min_base: 1, min_step: 10, max_base: 50, max_step: 0, eq_mask: EQ_CROSSBOW, exclusive: EX_CROSSBOW, treasure: false },
    EnchDef { id: "minecraft:density", weight: 5, max_level: 5, min_base: 5, min_step: 8, max_base: 25, max_step: 8, eq_mask: 0, exclusive: EX_DAMAGE, treasure: false },
    EnchDef { id: "minecraft:breach", weight: 2, max_level: 4, min_base: 15, min_step: 9, max_base: 65, max_step: 9, eq_mask: 0, exclusive: EX_DAMAGE, treasure: false },
    EnchDef { id: "minecraft:lunge", weight: 5, max_level: 3, min_base: 5, min_step: 8, max_base: 25, max_step: 8, eq_mask: 0, exclusive: EX_NONE, treasure: false },
    // Treasure enchantments included in `#minecraft:tradeable` (`DOUBLE_TRADE_PRICE`)
    EnchDef { id: "minecraft:binding_curse", weight: 1, max_level: 1, min_base: 25, min_step: 0, max_base: 50, max_step: 0, eq_mask: 0, exclusive: EX_NONE, treasure: true },
    EnchDef { id: "minecraft:vanishing_curse", weight: 1, max_level: 1, min_base: 25, min_step: 0, max_base: 50, max_step: 0, eq_mask: EQ_ALL_EQUIP, exclusive: EX_NONE, treasure: true },
    EnchDef { id: "minecraft:frost_walker", weight: 2, max_level: 2, min_base: 10, min_step: 10, max_base: 25, max_step: 10, eq_mask: 0, exclusive: EX_BOOTS, treasure: true },
    EnchDef { id: "minecraft:mending", weight: 2, max_level: 1, min_base: 25, min_step: 25, max_base: 75, max_step: 25, eq_mask: 0, exclusive: EX_NONE, treasure: true },
];

const TRADEABLE_POTIONS: [&str; 41] = [
    "minecraft:wind_charged", "minecraft:oozing", "minecraft:infested", "minecraft:weaving",
    "minecraft:night_vision", "minecraft:long_night_vision", "minecraft:invisibility", "minecraft:long_invisibility",
    "minecraft:fire_resistance", "minecraft:long_fire_resistance", "minecraft:leaping", "minecraft:long_leaping",
    "minecraft:strong_leaping", "minecraft:slowness", "minecraft:long_slowness", "minecraft:strong_slowness",
    "minecraft:turtle_master", "minecraft:long_turtle_master", "minecraft:strong_turtle_master", "minecraft:swiftness",
    "minecraft:long_swiftness", "minecraft:strong_swiftness", "minecraft:water_breathing", "minecraft:long_water_breathing",
    "minecraft:healing", "minecraft:strong_healing", "minecraft:harming", "minecraft:strong_harming",
    "minecraft:poison", "minecraft:long_poison", "minecraft:strong_poison", "minecraft:regeneration",
    "minecraft:long_regeneration", "minecraft:strong_regeneration", "minecraft:strength", "minecraft:long_strength",
    "minecraft:strong_strength", "minecraft:weakness", "minecraft:long_weakness", "minecraft:slow_falling",
    "minecraft:long_slow_falling",
];

// `SetStewEffectFunction` in `VillagerTrades.FARMER_4_EMERALD_SUSPICIOUS_STEW`
const STEW_EFFECTS: [(&str, i32); 6] = [
    ("minecraft:night_vision", 100),
    ("minecraft:jump_boost", 160),
    ("minecraft:weakness", 140),
    ("minecraft:blindness", 120),
    ("minecraft:poison", 280),
    ("minecraft:saturation", 7),
];

#[derive(Clone, Copy)]
enum TradeMod {
    None,
    StewEffect,
    RandomTippedPotion,
    EnchantedBook,
    EnchantEquip { eq_mask: u16, enchantability: i32 },
    DyedLeather,
    ExplorerMap { structure: &'static str, deco: &'static str },
}

struct TradeSpec {
    want_a: u32,
    want_a_count: i32,
    want_a_water: bool,
    want_b: u32,
    want_b_count: i32,
    gives: u32,
    gives_count: i32,
    gives_long_invis: bool,
    max_uses: i32,
    xp: i32,
    price_mult: f32,
    vtype_mask: u8, // bitmask of `1 << vtype` (`0x7F` = all)
    mod_kind: TradeMod,
}

struct TradeLut {
    job_site_by_state: Vec<u8>,
    villager_pools: [[Vec<TradeSpec>; 5]; 15],
    wt_buying: Vec<TradeSpec>,
    wt_uncommon: Vec<TradeSpec>,
    wt_common: Vec<TradeSpec>,
    enchanted_book: u32,
    potion: u32,
}

static LUT: OnceLock<TradeLut> = OnceLock::new();

fn lut() -> &'static TradeLut {
    LUT.get_or_init(build_lut)
}

fn item_id(name: &str) -> u32 {
    rine_data::get().items.by_name(name).map_or(0, |i| i.id)
}

fn build_lut() -> TradeLut {
    let data = rine_data::get();
    let n_states = data.blocks.states.len();
    let mut job_site_by_state = vec![0u8; n_states];
    for (st_id, _st) in data.blocks.states.iter().enumerate() {
        let short = data.blocks.block_of(st_id as u16).name.strip_prefix("minecraft:").unwrap_or("");
        let prof = match short {
            "blast_furnace" => PROF_ARMORER,
            "smoker" => PROF_BUTCHER,
            "cartography_table" => PROF_CARTOGRAPHER,
            "brewing_stand" => PROF_CLERIC,
            "composter" => PROF_FARMER,
            "barrel" => PROF_FISHERMAN,
            "fletching_table" => PROF_FLETCHER,
            "cauldron" | "water_cauldron" | "lava_cauldron" | "powder_snow_cauldron" => PROF_LEATHERWORKER,
            "lectern" => PROF_LIBRARIAN,
            "stonecutter" => PROF_MASON,
            "loom" => PROF_SHEPHERD,
            "smithing_table" => PROF_TOOLSMITH,
            "grindstone" => PROF_WEAPONSMITH,
            _ => 0,
        };
        job_site_by_state[st_id] = prof;
    }

    let em = item_id("emerald");
    let plain = |wa: &str, wac: i32, g: &str, gc: i32, mu: i32, xp: i32, pm: f32| -> TradeSpec {
        TradeSpec {
            want_a: item_id(wa),
            want_a_count: wac,
            want_a_water: false,
            want_b: 0,
            want_b_count: 0,
            gives: item_id(g),
            gives_count: gc,
            gives_long_invis: false,
            max_uses: mu,
            xp,
            price_mult: pm,
            vtype_mask: 0x7F,
            mod_kind: TradeMod::None,
        }
    };
    let two = |wa: &str, wac: i32, wb: &str, wbc: i32, g: &str, gc: i32, mu: i32, xp: i32, pm: f32| -> TradeSpec {
        TradeSpec {
            want_a: item_id(wa),
            want_a_count: wac,
            want_a_water: false,
            want_b: item_id(wb),
            want_b_count: wbc,
            gives: item_id(g),
            gives_count: gc,
            gives_long_invis: false,
            max_uses: mu,
            xp,
            price_mult: pm,
            vtype_mask: 0x7F,
            mod_kind: TradeMod::None,
        }
    };
    let buy = |wa: &str, wac: i32, mu: i32, xp: i32| plain(wa, wac, "emerald", 1, mu, xp, 0.05);
    let sell = |ec: i32, g: &str, gc: i32, mu: i32, xp: i32, pm: f32| TradeSpec {
        want_a: em,
        want_a_count: ec,
        want_a_water: false,
        want_b: 0,
        want_b_count: 0,
        gives: item_id(g),
        gives_count: gc,
        gives_long_invis: false,
        max_uses: mu,
        xp,
        price_mult: pm,
        vtype_mask: 0x7F,
        mod_kind: TradeMod::None,
    };

    let mut pools: [[Vec<TradeSpec>; 5]; 15] = std::array::from_fn(|_| std::array::from_fn(|_| Vec::new()));

    // FARMER (`VillagerTradesTagsProvider.FARMER_LEVEL_1..5`)
    pools[PROF_FARMER as usize][0] = vec![
        buy("wheat", 20, 16, 2),
        buy("potato", 26, 16, 2),
        buy("carrot", 22, 16, 2),
        buy("beetroot", 15, 16, 2),
        sell(1, "bread", 6, 16, 1, 0.05),
    ];
    pools[PROF_FARMER as usize][1] = vec![
        buy("pumpkin", 6, 12, 10),
        sell(1, "pumpkin_pie", 4, 12, 5, 0.05),
        sell(1, "apple", 4, 16, 5, 0.05),
    ];
    pools[PROF_FARMER as usize][2] = vec![
        sell(3, "cookie", 18, 12, 10, 0.05),
        buy("melon", 4, 12, 20),
    ];
    pools[PROF_FARMER as usize][3] = vec![
        sell(3, "cake", 1, 12, 15, 0.05),
        TradeSpec { mod_kind: TradeMod::StewEffect, ..sell(1, "suspicious_stew", 1, 12, 15, 0.05) },
    ];
    pools[PROF_FARMER as usize][4] = vec![
        sell(3, "golden_carrot", 3, 12, 30, 0.05),
        sell(4, "glistering_melon_slice", 3, 12, 30, 0.05),
    ];

    // FISHERMAN
    pools[PROF_FISHERMAN as usize][0] = vec![
        buy("string", 20, 16, 2),
        buy("coal", 10, 16, 2),
        two("cod", 6, "emerald", 1, "cooked_cod", 6, 16, 1, 0.05),
        sell(3, "cod_bucket", 1, 16, 1, 0.05),
    ];
    pools[PROF_FISHERMAN as usize][1] = vec![
        buy("cod", 15, 16, 10),
        two("salmon", 6, "emerald", 1, "cooked_salmon", 6, 16, 5, 0.05),
        sell(2, "campfire", 1, 12, 5, 0.05),
    ];
    pools[PROF_FISHERMAN as usize][2] = vec![
        buy("salmon", 13, 16, 20),
        TradeSpec { mod_kind: TradeMod::EnchantEquip { eq_mask: EQ_FISHING, enchantability: 1 }, ..sell(3, "fishing_rod", 1, 3, 10, 0.2) },
    ];
    pools[PROF_FISHERMAN as usize][3] = vec![buy("tropical_fish", 6, 12, 30)];
    pools[PROF_FISHERMAN as usize][4] = vec![
        buy("pufferfish", 4, 12, 30),
        TradeSpec { vtype_mask: 1 << VTYPE_PLAINS, ..buy("oak_boat", 1, 12, 30) },
        TradeSpec { vtype_mask: (1 << VTYPE_TAIGA) | (1 << VTYPE_SNOW), ..buy("spruce_boat", 1, 12, 30) },
        TradeSpec { vtype_mask: (1 << VTYPE_DESERT) | (1 << VTYPE_JUNGLE), ..buy("jungle_boat", 1, 12, 30) },
        TradeSpec { vtype_mask: 1 << VTYPE_SAVANNA, ..buy("acacia_boat", 1, 12, 30) },
        TradeSpec { vtype_mask: 1 << VTYPE_SWAMP, ..buy("dark_oak_boat", 1, 12, 30) },
    ];

    // SHEPHERD
    pools[PROF_SHEPHERD as usize][0] = vec![
        buy("white_wool", 18, 16, 2),
        buy("brown_wool", 18, 16, 2),
        buy("gray_wool", 18, 16, 2),
        buy("black_wool", 18, 16, 2),
        sell(2, "shears", 1, 12, 1, 0.05),
    ];
    pools[PROF_SHEPHERD as usize][1] = vec![
        buy("white_dye", 12, 16, 10),
        buy("gray_dye", 12, 16, 10),
        buy("black_dye", 12, 16, 10),
        buy("light_blue_dye", 12, 16, 10),
        buy("lime_dye", 12, 16, 10),
    ];
    for c in COLORS {
        pools[PROF_SHEPHERD as usize][1].push(sell(1, &format!("{c}_wool"), 1, 16, 5, 0.05));
        pools[PROF_SHEPHERD as usize][1].push(sell(1, &format!("{c}_carpet"), 4, 16, 5, 0.05));
    }
    pools[PROF_SHEPHERD as usize][2] = vec![
        buy("yellow_dye", 12, 16, 20),
        buy("light_gray_dye", 12, 16, 20),
        buy("orange_dye", 12, 16, 20),
        buy("red_dye", 12, 16, 20),
        buy("pink_dye", 12, 16, 20),
    ];
    for c in COLORS {
        pools[PROF_SHEPHERD as usize][2].push(sell(3, &format!("{c}_bed"), 1, 12, 10, 0.05));
    }
    pools[PROF_SHEPHERD as usize][3] = vec![
        buy("brown_dye", 12, 16, 30),
        buy("purple_dye", 12, 16, 30),
        buy("blue_dye", 12, 16, 30),
        buy("green_dye", 12, 16, 30),
        buy("magenta_dye", 12, 16, 30),
        buy("cyan_dye", 12, 16, 30),
    ];
    for c in COLORS {
        pools[PROF_SHEPHERD as usize][3].push(sell(3, &format!("{c}_banner"), 1, 12, 15, 0.05));
    }
    pools[PROF_SHEPHERD as usize][4] = vec![sell(2, "painting", 3, 12, 30, 0.05)];

    // FLETCHER
    pools[PROF_FLETCHER as usize][0] = vec![
        buy("stick", 32, 16, 2),
        sell(1, "arrow", 16, 12, 1, 0.05),
        two("gravel", 10, "emerald", 1, "flint", 10, 12, 1, 0.05),
    ];
    pools[PROF_FLETCHER as usize][1] = vec![
        buy("flint", 26, 12, 10),
        sell(2, "bow", 1, 12, 5, 0.05),
    ];
    pools[PROF_FLETCHER as usize][2] = vec![
        buy("string", 14, 16, 20),
        sell(3, "crossbow", 1, 12, 10, 0.05),
    ];
    pools[PROF_FLETCHER as usize][3] = vec![
        buy("feather", 24, 16, 30),
        TradeSpec { mod_kind: TradeMod::EnchantEquip { eq_mask: EQ_BOW, enchantability: 1 }, ..sell(2, "bow", 1, 3, 15, 0.05) },
    ];
    pools[PROF_FLETCHER as usize][4] = vec![
        buy("tripwire_hook", 8, 12, 30),
        TradeSpec { mod_kind: TradeMod::EnchantEquip { eq_mask: EQ_CROSSBOW, enchantability: 1 }, ..sell(3, "crossbow", 1, 3, 15, 0.05) },
        TradeSpec { mod_kind: TradeMod::RandomTippedPotion, ..two("emerald", 2, "arrow", 5, "tipped_arrow", 5, 12, 30, 0.05) },
    ];

    // LIBRARIAN
    let book_trade = |xp: i32| TradeSpec {
        mod_kind: TradeMod::EnchantedBook,
        ..two("emerald", 0, "book", 1, "enchanted_book", 1, 12, xp, 0.2)
    };
    pools[PROF_LIBRARIAN as usize][0] = vec![
        buy("paper", 24, 16, 2),
        book_trade(1),
        sell(9, "bookshelf", 1, 12, 1, 0.05),
    ];
    pools[PROF_LIBRARIAN as usize][1] = vec![
        buy("book", 4, 12, 10),
        book_trade(5),
        sell(1, "lantern", 1, 12, 5, 0.05),
    ];
    pools[PROF_LIBRARIAN as usize][2] = vec![
        buy("ink_sac", 5, 12, 20),
        book_trade(10),
        sell(1, "glass", 4, 12, 10, 0.05),
    ];
    pools[PROF_LIBRARIAN as usize][3] = vec![
        buy("writable_book", 2, 12, 30),
        book_trade(15),
        sell(5, "clock", 1, 12, 15, 0.05),
        sell(4, "compass", 1, 12, 15, 0.05),
    ];
    pools[PROF_LIBRARIAN as usize][4] = vec![
        sell(3, "yellow_candle", 1, 12, 30, 0.05),
        sell(3, "red_candle", 1, 12, 30, 0.05),
    ];

    // CARTOGRAPHER
    let map_trade = |ec: i32, map_item: &str, xp: i32, vtype_mask: u8, structure: &'static str, deco: &'static str| TradeSpec {
        vtype_mask,
        mod_kind: TradeMod::ExplorerMap { structure, deco },
        ..two("emerald", ec, "compass", 1, map_item, 1, 12, xp, 0.2)
    };
    let banner_trade = |item: &str, vtype_mask: u8| TradeSpec {
        vtype_mask,
        ..sell(2, item, 1, 12, 15, 0.05)
    };
    pools[PROF_CARTOGRAPHER as usize][0] = vec![
        buy("paper", 24, 12, 2),
        sell(7, "map", 1, 12, 1, 0.05),
    ];
    pools[PROF_CARTOGRAPHER as usize][1] = vec![
        buy("glass_pane", 11, 12, 10),
        map_trade(8, "taiga_village_map", 5, (1 << VTYPE_SWAMP) | (1 << VTYPE_SNOW) | (1 << VTYPE_PLAINS), "village_taiga", "village_taiga"),
        map_trade(8, "swamp_hut_map", 5, (1 << VTYPE_TAIGA) | (1 << VTYPE_SNOW) | (1 << VTYPE_JUNGLE), "swamp_hut", "swamp_hut"),
        map_trade(8, "snowy_village_map", 5, (1 << VTYPE_TAIGA) | (1 << VTYPE_SWAMP), "village_snowy", "village_snowy"),
        map_trade(8, "savanna_village_map", 5, (1 << VTYPE_PLAINS) | (1 << VTYPE_JUNGLE) | (1 << VTYPE_DESERT), "village_savanna", "village_savanna"),
        map_trade(8, "plains_village_map", 5, (1 << VTYPE_TAIGA) | (1 << VTYPE_SNOW) | (1 << VTYPE_SAVANNA) | (1 << VTYPE_DESERT), "village_plains", "village_plains"),
        map_trade(8, "jungle_pyramid_map", 5, (1 << VTYPE_SWAMP) | (1 << VTYPE_SAVANNA) | (1 << VTYPE_DESERT), "jungle_pyramid", "jungle_temple"),
        map_trade(8, "desert_village_map", 5, (1 << VTYPE_SAVANNA) | (1 << VTYPE_JUNGLE), "village_desert", "village_desert"),
    ];
    pools[PROF_CARTOGRAPHER as usize][2] = vec![
        buy("compass", 1, 12, 20),
        map_trade(13, "ocean_monument_map", 10, 0x7F, "monument", "monument"),
        map_trade(12, "buried_trial_chambers_map", 10, 0x7F, "trial_chambers", "trial_chambers"),
    ];
    pools[PROF_CARTOGRAPHER as usize][3] = vec![
        sell(7, "item_frame", 1, 12, 15, 0.05),
        banner_trade("white_banner", (1 << VTYPE_SNOW) | (1 << VTYPE_PLAINS)),
        banner_trade("orange_banner", (1 << VTYPE_SAVANNA) | (1 << VTYPE_DESERT)),
        banner_trade("magenta_banner", 1 << VTYPE_SAVANNA),
        banner_trade("blue_banner", (1 << VTYPE_SNOW) | (1 << VTYPE_TAIGA)),
        banner_trade("light_blue_banner", (1 << VTYPE_SNOW) | (1 << VTYPE_SWAMP)),
        banner_trade("yellow_banner", (1 << VTYPE_PLAINS) | (1 << VTYPE_JUNGLE)),
        banner_trade("lime_banner", (1 << VTYPE_DESERT) | (1 << VTYPE_TAIGA)),
        banner_trade("pink_banner", (1 << VTYPE_TAIGA) | (1 << VTYPE_PLAINS)),
        banner_trade("gray_banner", 1 << VTYPE_DESERT),
        banner_trade("cyan_banner", (1 << VTYPE_DESERT) | (1 << VTYPE_SNOW)),
        banner_trade("purple_banner", (1 << VTYPE_TAIGA) | (1 << VTYPE_SWAMP)),
        banner_trade("brown_banner", (1 << VTYPE_PLAINS) | (1 << VTYPE_JUNGLE)),
        banner_trade("green_banner", (1 << VTYPE_DESERT) | (1 << VTYPE_SAVANNA) | (1 << VTYPE_JUNGLE)),
        banner_trade("red_banner", (1 << VTYPE_SNOW) | (1 << VTYPE_SAVANNA)),
        banner_trade("black_banner", 1 << VTYPE_SWAMP),
    ];
    pools[PROF_CARTOGRAPHER as usize][4] = vec![
        sell(8, "globe_banner_pattern", 1, 12, 30, 0.05),
        map_trade(14, "woodland_mansion_map", 30, 0x7F, "mansion", "mansion"),
    ];

    // CLERIC
    pools[PROF_CLERIC as usize][0] = vec![
        buy("rotten_flesh", 32, 16, 2),
        sell(1, "redstone", 2, 12, 1, 0.05),
    ];
    pools[PROF_CLERIC as usize][1] = vec![
        buy("gold_ingot", 3, 12, 10),
        sell(1, "lapis_lazuli", 1, 12, 5, 0.05),
    ];
    pools[PROF_CLERIC as usize][2] = vec![
        buy("rabbit_foot", 2, 12, 20),
        sell(4, "glowstone", 1, 12, 10, 0.05),
    ];
    pools[PROF_CLERIC as usize][3] = vec![
        buy("turtle_scute", 4, 12, 30),
        buy("glass_bottle", 9, 12, 30),
        sell(5, "ender_pearl", 1, 12, 15, 0.05),
    ];
    pools[PROF_CLERIC as usize][4] = vec![
        buy("nether_wart", 22, 12, 30),
        sell(3, "experience_bottle", 1, 12, 30, 0.05),
    ];

    // ARMORER
    pools[PROF_ARMORER as usize][0] = vec![
        buy("coal", 15, 16, 2),
        sell(7, "iron_leggings", 1, 12, 1, 0.2),
        sell(4, "iron_boots", 1, 12, 1, 0.2),
        sell(5, "iron_helmet", 1, 12, 1, 0.2),
        sell(9, "iron_chestplate", 1, 12, 1, 0.2),
    ];
    pools[PROF_ARMORER as usize][1] = vec![
        buy("iron_ingot", 4, 12, 10),
        sell(36, "bell", 1, 12, 5, 0.2),
        sell(1, "chainmail_boots", 1, 12, 5, 0.2),
        sell(3, "chainmail_leggings", 1, 12, 5, 0.2),
    ];
    pools[PROF_ARMORER as usize][2] = vec![
        buy("lava_bucket", 1, 12, 20),
        sell(1, "chainmail_helmet", 1, 12, 10, 0.2),
        sell(4, "chainmail_chestplate", 1, 12, 10, 0.2),
        sell(5, "shield", 1, 12, 10, 0.2),
        buy("diamond", 1, 12, 20),
    ];
    pools[PROF_ARMORER as usize][3] = vec![
        TradeSpec { mod_kind: TradeMod::EnchantEquip { eq_mask: EQ_LEGS, enchantability: 10 }, ..sell(14, "diamond_leggings", 1, 3, 15, 0.2) },
        TradeSpec { mod_kind: TradeMod::EnchantEquip { eq_mask: EQ_BOOTS, enchantability: 10 }, ..sell(8, "diamond_boots", 1, 3, 15, 0.2) },
    ];
    pools[PROF_ARMORER as usize][4] = vec![
        TradeSpec { mod_kind: TradeMod::EnchantEquip { eq_mask: EQ_HELM, enchantability: 10 }, ..sell(8, "diamond_helmet", 1, 3, 30, 0.2) },
        TradeSpec { mod_kind: TradeMod::EnchantEquip { eq_mask: EQ_CHEST, enchantability: 10 }, ..sell(16, "diamond_chestplate", 1, 3, 30, 0.2) },
    ];

    // WEAPONSMITH
    pools[PROF_WEAPONSMITH as usize][0] = vec![
        buy("coal", 15, 16, 2),
        sell(3, "iron_axe", 1, 12, 1, 0.2),
        TradeSpec { mod_kind: TradeMod::EnchantEquip { eq_mask: EQ_SWORD, enchantability: 14 }, ..sell(2, "iron_sword", 1, 12, 1, 0.2) },
    ];
    pools[PROF_WEAPONSMITH as usize][1] = vec![
        buy("iron_ingot", 4, 12, 10),
        sell(36, "bell", 1, 12, 5, 0.2),
    ];
    pools[PROF_WEAPONSMITH as usize][2] = vec![buy("flint", 24, 12, 20)];
    pools[PROF_WEAPONSMITH as usize][3] = vec![
        TradeSpec { mod_kind: TradeMod::EnchantEquip { eq_mask: EQ_AXE, enchantability: 10 }, ..sell(12, "diamond_axe", 1, 3, 15, 0.2) },
        buy("diamond", 1, 12, 30),
    ];
    pools[PROF_WEAPONSMITH as usize][4] = vec![
        TradeSpec { mod_kind: TradeMod::EnchantEquip { eq_mask: EQ_SWORD, enchantability: 10 }, ..sell(8, "diamond_sword", 1, 3, 30, 0.2) },
    ];

    // TOOLSMITH
    pools[PROF_TOOLSMITH as usize][0] = vec![
        buy("coal", 15, 16, 2),
        sell(1, "stone_axe", 1, 12, 1, 0.2),
        sell(1, "stone_shovel", 1, 12, 1, 0.2),
        sell(1, "stone_pickaxe", 1, 12, 1, 0.2),
        sell(1, "stone_hoe", 1, 12, 1, 0.2),
    ];
    pools[PROF_TOOLSMITH as usize][1] = vec![
        buy("iron_ingot", 4, 12, 10),
        sell(36, "bell", 1, 12, 5, 0.2),
    ];
    pools[PROF_TOOLSMITH as usize][2] = vec![
        buy("flint", 30, 12, 20),
        TradeSpec { mod_kind: TradeMod::EnchantEquip { eq_mask: EQ_AXE, enchantability: 14 }, ..sell(1, "iron_axe", 1, 3, 10, 0.2) },
        TradeSpec { mod_kind: TradeMod::EnchantEquip { eq_mask: EQ_MINING, enchantability: 14 }, ..sell(2, "iron_shovel", 1, 3, 10, 0.2) },
        TradeSpec { mod_kind: TradeMod::EnchantEquip { eq_mask: EQ_MINING, enchantability: 14 }, ..sell(3, "iron_pickaxe", 1, 3, 10, 0.2) },
        sell(4, "diamond_hoe", 1, 3, 10, 0.2),
    ];
    pools[PROF_TOOLSMITH as usize][3] = vec![
        TradeSpec { mod_kind: TradeMod::EnchantEquip { eq_mask: EQ_AXE, enchantability: 10 }, ..sell(12, "diamond_axe", 1, 3, 15, 0.2) },
        TradeSpec { mod_kind: TradeMod::EnchantEquip { eq_mask: EQ_MINING, enchantability: 10 }, ..sell(5, "diamond_shovel", 1, 3, 15, 0.2) },
        buy("diamond", 1, 12, 30),
    ];
    pools[PROF_TOOLSMITH as usize][4] = vec![
        TradeSpec { mod_kind: TradeMod::EnchantEquip { eq_mask: EQ_MINING, enchantability: 10 }, ..sell(13, "diamond_pickaxe", 1, 3, 30, 0.2) },
    ];

    // BUTCHER
    pools[PROF_BUTCHER as usize][0] = vec![
        buy("chicken", 14, 16, 2),
        buy("porkchop", 7, 16, 2),
        buy("rabbit", 4, 16, 2),
        sell(1, "rabbit_stew", 1, 12, 1, 0.05),
    ];
    pools[PROF_BUTCHER as usize][1] = vec![
        buy("coal", 15, 16, 2),
        sell(1, "cooked_porkchop", 5, 16, 5, 0.05),
        sell(1, "cooked_chicken", 8, 16, 5, 0.05),
    ];
    pools[PROF_BUTCHER as usize][2] = vec![
        buy("mutton", 7, 16, 20),
        buy("beef", 10, 16, 20),
    ];
    pools[PROF_BUTCHER as usize][3] = vec![buy("dried_kelp_block", 10, 12, 30)];
    pools[PROF_BUTCHER as usize][4] = vec![buy("sweet_berries", 10, 12, 30)];

    // LEATHERWORKER
    let dyed = |ec: i32, item: &str, xp: i32| TradeSpec {
        mod_kind: TradeMod::DyedLeather,
        ..sell(ec, item, 1, 12, xp, 0.2)
    };
    pools[PROF_LEATHERWORKER as usize][0] = vec![
        buy("leather", 6, 16, 2),
        dyed(3, "leather_leggings", 1),
        dyed(7, "leather_chestplate", 1),
    ];
    pools[PROF_LEATHERWORKER as usize][1] = vec![
        buy("flint", 26, 12, 10),
        dyed(5, "leather_helmet", 5),
        dyed(4, "leather_boots", 5),
    ];
    pools[PROF_LEATHERWORKER as usize][2] = vec![
        buy("rabbit_hide", 9, 12, 20),
        dyed(7, "leather_chestplate", 1),
    ];
    pools[PROF_LEATHERWORKER as usize][3] = vec![
        buy("turtle_scute", 4, 12, 30),
        dyed(6, "leather_horse_armor", 15),
    ];
    pools[PROF_LEATHERWORKER as usize][4] = vec![
        sell(6, "saddle", 1, 12, 30, 0.2),
        dyed(5, "leather_helmet", 5),
    ];

    // MASON
    pools[PROF_MASON as usize][0] = vec![
        buy("clay_ball", 10, 16, 2),
        sell(1, "brick", 10, 16, 1, 0.05),
    ];
    pools[PROF_MASON as usize][1] = vec![
        buy("stone", 20, 16, 10),
        sell(1, "chiseled_stone_bricks", 4, 16, 5, 0.05),
    ];
    pools[PROF_MASON as usize][2] = vec![
        buy("granite", 16, 16, 20),
        buy("andesite", 16, 16, 20),
        buy("diorite", 16, 16, 20),
        sell(1, "dripstone_block", 4, 16, 10, 0.05),
        sell(1, "polished_andesite", 4, 16, 10, 0.05),
        sell(1, "polished_diorite", 4, 16, 10, 0.05),
        sell(1, "polished_granite", 4, 16, 10, 0.05),
    ];
    pools[PROF_MASON as usize][3] = vec![buy("quartz", 12, 12, 30)];
    for c in COLORS {
        pools[PROF_MASON as usize][3].push(sell(1, &format!("{c}_terracotta"), 1, 12, 15, 0.05));
        pools[PROF_MASON as usize][3].push(sell(1, &format!("{c}_glazed_terracotta"), 1, 12, 15, 0.05));
    }
    pools[PROF_MASON as usize][4] = vec![
        sell(1, "quartz_pillar", 1, 12, 30, 0.05),
        sell(1, "quartz_block", 1, 12, 30, 0.05),
    ];

    // WANDERING TRADER
    let wt_buying = vec![
        TradeSpec { want_a_water: true, ..buy("potion", 1, 2, 1) },
        plain("water_bucket", 1, "emerald", 2, 2, 1, 0.05),
        plain("milk_bucket", 1, "emerald", 2, 2, 1, 0.05),
        plain("fermented_spider_eye", 1, "emerald", 3, 2, 1, 0.05),
        plain("baked_potato", 4, "emerald", 1, 2, 1, 0.05),
        buy("hay_block", 1, 2, 1),
    ];

    let wt_uncommon = vec![
        sell(1, "packed_ice", 1, 6, 1, 0.05),
        sell(6, "blue_ice", 1, 6, 1, 0.05),
        sell(1, "gunpowder", 4, 2, 1, 0.05),
        sell(3, "podzol", 3, 6, 1, 0.05),
        sell(1, "acacia_log", 8, 4, 1, 0.05),
        sell(1, "birch_log", 8, 4, 1, 0.05),
        sell(1, "dark_oak_log", 8, 4, 1, 0.05),
        sell(1, "jungle_log", 8, 4, 1, 0.05),
        sell(1, "oak_log", 8, 4, 1, 0.05),
        sell(1, "spruce_log", 8, 4, 1, 0.05),
        sell(1, "cherry_log", 8, 4, 1, 0.05),
        sell(1, "mangrove_log", 8, 4, 1, 0.05),
        sell(1, "pale_oak_log", 8, 4, 1, 0.05),
        sell(1, "poplar_log", 8, 4, 1, 0.05),
        TradeSpec { mod_kind: TradeMod::EnchantEquip { eq_mask: EQ_MINING, enchantability: 14 }, ..sell(1, "iron_pickaxe", 1, 1, 1, 0.2) },
        TradeSpec { gives_long_invis: true, ..sell(5, "potion", 1, 1, 1, 0.05) },
    ];

    let mut wt_common = vec![
        sell(3, "tropical_fish_bucket", 1, 4, 1, 0.05),
        sell(3, "pufferfish_bucket", 1, 4, 1, 0.05),
        sell(2, "sea_pickle", 1, 5, 1, 0.05),
        sell(4, "slime_ball", 1, 5, 1, 0.05),
        sell(2, "glowstone", 1, 5, 1, 0.05),
        sell(5, "nautilus_shell", 1, 5, 1, 0.05),
        sell(1, "fern", 1, 12, 1, 0.05),
        sell(1, "sugar_cane", 1, 8, 1, 0.05),
        sell(1, "pumpkin", 1, 4, 1, 0.05),
        sell(3, "kelp", 1, 12, 1, 0.05),
        sell(3, "cactus", 1, 8, 1, 0.05),
        sell(1, "dandelion", 1, 12, 1, 0.05),
        sell(2, "golden_dandelion", 1, 12, 1, 0.05),
        sell(1, "poppy", 1, 12, 1, 0.05),
        sell(1, "blue_orchid", 1, 8, 1, 0.05),
        sell(1, "allium", 1, 12, 1, 0.05),
        sell(1, "azure_bluet", 1, 12, 1, 0.05),
        sell(1, "red_tulip", 1, 12, 1, 0.05),
        sell(1, "orange_tulip", 1, 12, 1, 0.05),
        sell(1, "white_tulip", 1, 12, 1, 0.05),
        sell(1, "pink_tulip", 1, 12, 1, 0.05),
        sell(1, "oxeye_daisy", 1, 12, 1, 0.05),
        sell(1, "cornflower", 1, 12, 1, 0.05),
        sell(1, "lily_of_the_valley", 1, 7, 1, 0.05),
        sell(1, "open_eyeblossom", 1, 7, 1, 0.05),
        sell(1, "wheat_seeds", 1, 12, 1, 0.05),
        sell(1, "beetroot_seeds", 1, 12, 1, 0.05),
        sell(1, "pumpkin_seeds", 1, 12, 1, 0.05),
        sell(1, "melon_seeds", 1, 12, 1, 0.05),
        sell(5, "acacia_sapling", 1, 8, 1, 0.05),
        sell(5, "birch_sapling", 1, 8, 1, 0.05),
        sell(5, "dark_oak_sapling", 1, 8, 1, 0.05),
        sell(5, "jungle_sapling", 1, 8, 1, 0.05),
        sell(5, "oak_sapling", 1, 8, 1, 0.05),
        sell(5, "spruce_sapling", 1, 8, 1, 0.05),
        sell(5, "cherry_sapling", 1, 8, 1, 0.05),
        sell(5, "pale_oak_sapling", 1, 8, 1, 0.05),
        sell(5, "poplar_sapling", 1, 8, 1, 0.05),
        sell(5, "mangrove_propagule", 1, 8, 1, 0.05),
        sell(3, "brain_coral_block", 1, 8, 1, 0.05),
        sell(3, "bubble_coral_block", 1, 8, 1, 0.05),
        sell(3, "fire_coral_block", 1, 8, 1, 0.05),
        sell(3, "horn_coral_block", 1, 8, 1, 0.05),
        sell(3, "tube_coral_block", 1, 8, 1, 0.05),
        sell(1, "vine", 3, 4, 1, 0.05),
        sell(1, "pale_hanging_moss", 3, 4, 1, 0.05),
        sell(1, "brown_mushroom", 3, 4, 1, 0.05),
        sell(1, "red_mushroom", 3, 4, 1, 0.05),
        sell(1, "lily_pad", 5, 2, 1, 0.05),
        sell(1, "small_dripleaf", 2, 5, 1, 0.05),
        sell(1, "sand", 8, 8, 1, 0.05),
        sell(1, "red_sand", 4, 6, 1, 0.05),
        sell(1, "pointed_dripstone", 2, 5, 1, 0.05),
        sell(1, "sulfur_spike", 2, 5, 1, 0.05),
        sell(1, "rooted_dirt", 2, 5, 1, 0.05),
        sell(1, "moss_block", 2, 5, 1, 0.05),
        sell(1, "pale_moss_block", 2, 5, 1, 0.05),
        sell(1, "wildflowers", 1, 12, 1, 0.05),
        sell(1, "dry_tall_grass", 1, 12, 1, 0.05),
        sell(3, "firefly_bush", 1, 12, 1, 0.05),
        sell(1, "name_tag", 1, 5, 1, 0.05),
        sell(1, "shelf_mushroom", 3, 12, 1, 0.05),
    ];
    for c in COLORS {
        wt_common.push(sell(1, &format!("{c}_dye"), 3, 12, 1, 0.05));
    }

    TradeLut {
        job_site_by_state,
        villager_pools: pools,
        wt_buying,
        wt_uncommon,
        wt_common,
        enchanted_book: item_id("enchanted_book"),
        potion: item_id("potion"),
    }
}

fn enchant_with_levels(stack: &mut Stack, eq_mask: u16, enchantability: i32, rng: &mut u64) -> i32 {
    // `EnchantWithLevelsFunction` with `between(5, 19)` (`VillagerTrades.enchantedItem`)
    let raw_levels = 5 + next_int(rng, 15); // 5..=19
    let mut cost = raw_levels + 1 + next_int(rng, enchantability / 4 + 1) + next_int(rng, enchantability / 4 + 1);
    let span = (next_f32(rng) + next_f32(rng) - 1.0) * 0.15;
    cost = ((cost as f32) + (cost as f32) * span).round().max(1.0) as i32;

    let mut cands: [(usize, i32, i32, u8); 40] = [(0, 0, 0, 0); 40];
    let mut n = 0usize;
    for (idx, e) in TRADEABLE_ENCHANTS.iter().enumerate() {
        if e.treasure || (e.eq_mask & eq_mask) == 0 {
            continue;
        }
        for lvl in (1..=e.max_level).rev() {
            let min_c = e.min_base + (lvl - 1) * e.min_step;
            let max_c = e.max_base + (lvl - 1) * e.max_step;
            if cost >= min_c && cost <= max_c {
                cands[n] = (idx, lvl, e.weight, e.exclusive);
                n += 1;
                break;
            }
        }
    }
    if n == 0 {
        return 0;
    }

    let pick_weighted = |cands: &[(usize, i32, i32, u8)], count: usize, rng: &mut u64| -> Option<(usize, i32, u8)> {
        let total_w: i32 = cands[..count].iter().map(|c| c.2).sum();
        if total_w <= 0 {
            return None;
        }
        let mut roll = next_int(rng, total_w);
        for &(idx, lvl, w, ex) in &cands[..count] {
            roll -= w;
            if roll < 0 {
                return Some((idx, lvl, ex));
            }
        }
        None
    };

    let mut chosen: [(usize, i32); 8] = [(0, 0); 8];
    let mut c_len = 0usize;
    let Some((first_idx, first_lvl, mut last_ex)) = pick_weighted(&cands, n, rng) else {
        return 0;
    };
    chosen[c_len] = (first_idx, first_lvl);
    c_len += 1;

    while next_int(rng, 50) <= cost && c_len < chosen.len() {
        let last_idx = chosen[c_len - 1].0;
        let mut write = 0usize;
        for read in 0..n {
            let (idx, lvl, w, ex) = cands[read];
            if idx != last_idx && (last_ex == EX_NONE || ex != last_ex) {
                cands[write] = (idx, lvl, w, ex);
                write += 1;
            }
        }
        n = write;
        if n == 0 {
            break;
        }
        let Some((idx, lvl, ex)) = pick_weighted(&cands, n, rng) else {
            break;
        };
        chosen[c_len] = (idx, lvl);
        c_len += 1;
        last_ex = ex;
        cost /= 2;
    }

    let mut map = Tag::compound();
    for &(idx, lvl) in &chosen[..c_len] {
        map = map.with(TRADEABLE_ENCHANTS[idx].id, Tag::Int(lvl));
    }
    stack.set_component_nbt(components::ids().enchantments, map);
    raw_levels
}

fn apply_random_dyes(stack: &mut Stack, rng: &mut u64) {
    // `1 + binomial(2, 0.75)`
    let mut extra = 0;
    for _ in 0..2 {
        if next_f32(rng) < 0.75 {
            extra += 1;
        }
    }
    let rolls = 1 + extra;
    let mut r_tot = 0i32;
    let mut g_tot = 0i32;
    let mut b_tot = 0i32;
    let mut intensity_tot = 0i32;
    for _ in 0..rolls {
        let rgb = DYE_RGB[next_int(rng, 16) as usize];
        let r = (rgb >> 16) & 0xFF;
        let g = (rgb >> 8) & 0xFF;
        let b = rgb & 0xFF;
        intensity_tot += r.max(g).max(b);
        r_tot += r;
        g_tot += g;
        b_tot += b;
    }
    let avg_r = r_tot / rolls;
    let avg_g = g_tot / rolls;
    let avg_b = b_tot / rolls;
    let avg_int = (intensity_tot as f32) / (rolls as f32);
    let res_int = avg_r.max(avg_g).max(avg_b).max(1) as f32;
    let r = ((avg_r as f32) * avg_int / res_int) as i32;
    let g = ((avg_g as f32) * avg_int / res_int) as i32;
    let b = ((avg_b as f32) * avg_int / res_int) as i32;
    let rgb = (r.clamp(0, 255) << 16) | (g.clamp(0, 255) << 8) | b.clamp(0, 255);
    stack.set_component_nbt(components::ids().dyed_color, Tag::Int(rgb));
}

fn instantiate_spec(
    spec: &TradeSpec,
    l: &TradeLut,
    vtype: u8,
    rng: &mut u64,
    locate_structure: Option<&dyn Fn(&str) -> Option<(i32, i32)>>,
) -> Option<MerchantOffer> {
    if (spec.vtype_mask & (1 << vtype)) == 0 {
        return None;
    }
    if spec.want_a == 0 || spec.gives == 0 {
        return None;
    }

    let mut result = Stack::new(spec.gives, spec.gives_count);
    let mut additional_cost = 0i32;

    if spec.gives_long_invis && l.potion != 0 {
        result.set_component_nbt(
            components::ids().potion_contents,
            Tag::compound().with("potion", Tag::String("minecraft:long_invisibility".to_string())),
        );
    }

    match spec.mod_kind {
        TradeMod::None => {}
        TradeMod::StewEffect => {
            let (eff, dur) = STEW_EFFECTS[next_int(rng, STEW_EFFECTS.len() as i32) as usize];
            result.set_component_nbt(
                components::ids().suspicious_stew_effects,
                Tag::List(vec![Tag::compound().with("id", Tag::String(eff.to_string())).with("duration", Tag::Int(dur))]),
            );
        }
        TradeMod::RandomTippedPotion => {
            let pot = TRADEABLE_POTIONS[next_int(rng, TRADEABLE_POTIONS.len() as i32) as usize];
            result.set_component_nbt(
                components::ids().potion_contents,
                Tag::compound().with("potion", Tag::String(pot.to_string())),
            );
        }
        TradeMod::EnchantedBook => {
            let e = &TRADEABLE_ENCHANTS[next_int(rng, TRADEABLE_ENCHANTS.len() as i32) as usize];
            let lvl = 1 + next_int(rng, e.max_level);
            if l.enchanted_book != 0 {
                result.item = l.enchanted_book;
            }
            result.set_component_nbt(components::ids().stored_enchantments, Tag::compound().with(e.id, Tag::Int(lvl)));
            additional_cost = 2 + next_int(rng, 5 + lvl * 10) + 3 * lvl;
            if e.treasure {
                additional_cost *= 2;
            }
        }
        TradeMod::EnchantEquip { eq_mask, enchantability } => {
            let add = enchant_with_levels(&mut result, eq_mask, enchantability, rng);
            if add <= 0 {
                return None;
            }
            additional_cost = add;
        }
        TradeMod::DyedLeather => {
            apply_random_dyes(&mut result, rng);
        }
        TradeMod::ExplorerMap { structure, deco } => {
            let (sx, sz) = locate_structure.and_then(|f| f(structure))?;
            let map_id = NEXT_MAP_ID.fetch_add(1, Ordering::Relaxed);
            let c = components::ids();
            result.set_component_nbt(c.map_id, Tag::Int(map_id));
            result.set_component_nbt(
                c.map_decorations,
                Tag::compound().with(
                    "+",
                    Tag::compound()
                        .with("type", Tag::String(deco.to_string()))
                        .with("x", Tag::Double(sx as f64))
                        .with("z", Tag::Double(sz as f64))
                        .with("rotation", Tag::Float(180.0)),
                ),
            );
        }
    }

    let final_a_count = (spec.want_a_count + additional_cost).clamp(0, item_max_stack(spec.want_a));
    if final_a_count < 1 {
        return None;
    }

    let cost_a = if spec.want_a_water {
        let mut patch = ComponentPatch::default();
        patch.set_nbt(
            components::ids().potion_contents,
            Tag::compound().with("potion", Tag::String("minecraft:water".to_string())),
        );
        ItemCost::with_patch(spec.want_a, final_a_count, patch)
    } else {
        ItemCost::new(spec.want_a, final_a_count)
    };

    let cost_b = if spec.want_b != 0 && spec.want_b_count > 0 {
        Some(ItemCost::new(spec.want_b, spec.want_b_count))
    } else {
        None
    };

    Some(MerchantOffer::new(cost_a, cost_b, result, spec.max_uses, spec.xp, spec.price_mult))
}

fn pick_from_pool(
    pool: &[TradeSpec],
    count: usize,
    l: &TradeLut,
    vtype: u8,
    rng: &mut u64,
    locate_structure: Option<&dyn Fn(&str) -> Option<(i32, i32)>>,
    out: &mut Vec<MerchantOffer>,
) {
    let mut indices: Vec<usize> = (0..pool.len()).collect();
    let mut found = 0usize;
    while found < count && !indices.is_empty() {
        let pick = next_int(rng, indices.len() as i32) as usize;
        let idx = indices.swap_remove(pick);
        if let Some(offer) = instantiate_spec(&pool[idx], l, vtype, rng, locate_structure) {
            out.push(offer);
            found += 1;
        }
    }
}

/// Generates vanilla 26.3 offers for `(profession, level)` (`TradeSets`).
pub fn generate_villager_level_offers(
    prof: u8,
    vtype: u8,
    level: i32,
    rng: &mut u64,
    locate_structure: Option<&dyn Fn(&str) -> Option<(i32, i32)>>,
    out: &mut Vec<MerchantOffer>,
) {
    if !(1..=5).contains(&level) || (prof as usize) >= 15 {
        return;
    }
    let l = lut();
    let pool = &l.villager_pools[prof as usize][(level - 1) as usize];
    if pool.is_empty() {
        return;
    }
    let count = if prof == PROF_LIBRARIAN && level == 5 { 3 } else { 2 };
    pick_from_pool(pool, count, l, vtype, rng, locate_structure, out);
}

/// Generates vanilla 26.3 offers for `WanderingTrader` (2 buying + 2 uncommon + 5 common).
pub fn generate_wandering_trader_offers(rng: &mut u64, out: &mut Vec<MerchantOffer>) {
    let l = lut();
    pick_from_pool(&l.wt_buying, 2, l, VTYPE_PLAINS, rng, None, out);
    pick_from_pool(&l.wt_uncommon, 2, l, VTYPE_PLAINS, rng, None, out);
    pick_from_pool(&l.wt_common, 5, l, VTYPE_PLAINS, rng, None, out);
}
