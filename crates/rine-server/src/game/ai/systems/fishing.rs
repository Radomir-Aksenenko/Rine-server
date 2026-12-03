//! Vanilla 26.3 `FishingHook` side-effects, open-water/rain biome lookups,
//! `BuiltInLootTables.FISHING` evaluation (`fish` / `junk` / `treasure`), and
//! `EnchantmentHelper.enchantItem` for fishing treasure (`#minecraft:on_random_loot`).

use super::EffectHost;
use crate::components;
use crate::game::entity::Kind;
use crate::game::projectile::{FishingBobberState, FishingStepOut};
use crate::out;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use rine_world::DimensionId;
use std::sync::OnceLock;

/// `EntityEvent.FISHING_ROD_REEL_IN` (`EntityEvent.java:37`).
const EVENT_FISHING_REEL_IN: i8 = 31;

/// Biome precipitation & temperature table matching `blocks/fire.rs` + jungle bamboo loot.
const BIOMES: &[(&str, bool, f32, bool)] = &[
    ("badlands", false, 2.0, false),
    ("bamboo_jungle", true, 0.95, true),
    ("basalt_deltas", false, 2.0, false),
    ("beach", true, 0.8, false),
    ("birch_forest", true, 0.6, false),
    ("cherry_grove", true, 0.5, false),
    ("cold_ocean", true, 0.5, false),
    ("crimson_forest", false, 2.0, false),
    ("dappled_forest", true, 0.6, false),
    ("dark_forest", true, 0.7, false),
    ("deep_cold_ocean", true, 0.5, false),
    ("deep_dark", true, 0.8, false),
    ("deep_frozen_ocean", true, 0.5, false),
    ("deep_lukewarm_ocean", true, 0.5, false),
    ("deep_ocean", true, 0.5, false),
    ("desert", false, 2.0, false),
    ("dripstone_caves", true, 0.8, false),
    ("end_barrens", false, 0.5, false),
    ("end_highlands", false, 0.5, false),
    ("end_midlands", false, 0.5, false),
    ("eroded_badlands", false, 2.0, false),
    ("flower_forest", true, 0.7, false),
    ("forest", true, 0.7, false),
    ("frozen_ocean", true, 0.0, false),
    ("frozen_peaks", true, -0.7, false),
    ("frozen_river", true, 0.0, false),
    ("grove", true, -0.2, false),
    ("ice_spikes", true, 0.0, false),
    ("jagged_peaks", true, -0.7, false),
    ("jungle", true, 0.95, true),
    ("lukewarm_ocean", true, 0.5, false),
    ("lush_caves", true, 0.5, false),
    ("mangrove_swamp", true, 0.8, false),
    ("meadow", true, 0.5, false),
    ("mushroom_fields", true, 0.9, false),
    ("nether_wastes", false, 2.0, false),
    ("ocean", true, 0.5, false),
    ("old_growth_birch_forest", true, 0.6, false),
    ("old_growth_pine_taiga", true, 0.3, false),
    ("old_growth_spruce_taiga", true, 0.25, false),
    ("pale_garden", true, 0.7, false),
    ("plains", true, 0.8, false),
    ("river", true, 0.5, false),
    ("savanna", false, 2.0, false),
    ("savanna_plateau", false, 2.0, false),
    ("small_end_islands", false, 0.5, false),
    ("snowy_beach", true, 0.05, false),
    ("snowy_plains", true, 0.0, false),
    ("snowy_slopes", true, -0.3, false),
    ("snowy_taiga", true, -0.5, false),
    ("soul_sand_valley", false, 2.0, false),
    ("sparse_jungle", true, 0.95, true),
    ("stony_peaks", true, 1.0, false),
    ("stony_shore", true, 0.2, false),
    ("sulfur_caves", true, 0.8, false),
    ("sunflower_plains", true, 0.8, false),
    ("swamp", true, 0.8, false),
    ("taiga", true, 0.25, false),
    ("the_end", false, 0.5, false),
    ("the_void", false, 0.5, false),
    ("warm_ocean", true, 0.5, false),
    ("warped_forest", false, 2.0, false),
    ("windswept_forest", true, 0.2, false),
    ("windswept_gravelly_hills", true, 0.2, false),
    ("windswept_hills", true, 0.2, false),
    ("windswept_savanna", false, 2.0, false),
    ("wooded_badlands", false, 2.0, false),
];

#[derive(Clone, Copy)]
struct BiomeInfo {
    precip: bool,
    temp: f32,
    is_jungle: bool,
}

const NO_BIOME: BiomeInfo = BiomeInfo { precip: true, temp: 0.8, is_jungle: false };

const MASK_BOW: u8 = 1 << 0;
const MASK_FISHING: u8 = 1 << 1;
const MASK_DURABILITY: u8 = 1 << 2;
const MASK_VANISHING: u8 = 1 << 3;

const EX_NONE: u8 = 0;
const EX_ARMOR: u8 = 1;
const EX_BOOTS: u8 = 2;
const EX_DAMAGE: u8 = 3;
const EX_MINING: u8 = 4;
const EX_BOW: u8 = 5;
const EX_RIPTIDE: u8 = 6;
const EX_CROSSBOW: u8 = 7;

struct EnchDef {
    id: &'static str,
    weight: i32,
    max_level: i32,
    min_base: i32,
    min_step: i32,
    max_base: i32,
    max_step: i32,
    exclusive: u8,
    item_mask: u8,
}

/// All 40 `#minecraft:on_random_loot` enchantments from vanilla 26.3 datagen JSONs.
const RANDOM_LOOT_ENCHANTS: &[EnchDef] = &[
    EnchDef { id: "minecraft:protection", weight: 10, max_level: 4, min_base: 1, min_step: 11, max_base: 12, max_step: 11, exclusive: EX_ARMOR, item_mask: 0 },
    EnchDef { id: "minecraft:fire_protection", weight: 5, max_level: 4, min_base: 10, min_step: 8, max_base: 18, max_step: 8, exclusive: EX_ARMOR, item_mask: 0 },
    EnchDef { id: "minecraft:feather_falling", weight: 5, max_level: 4, min_base: 5, min_step: 6, max_base: 11, max_step: 6, exclusive: EX_NONE, item_mask: 0 },
    EnchDef { id: "minecraft:blast_protection", weight: 2, max_level: 4, min_base: 5, min_step: 8, max_base: 13, max_step: 8, exclusive: EX_ARMOR, item_mask: 0 },
    EnchDef { id: "minecraft:projectile_protection", weight: 5, max_level: 4, min_base: 3, min_step: 6, max_base: 9, max_step: 6, exclusive: EX_ARMOR, item_mask: 0 },
    EnchDef { id: "minecraft:respiration", weight: 2, max_level: 3, min_base: 10, min_step: 10, max_base: 40, max_step: 10, exclusive: EX_NONE, item_mask: 0 },
    EnchDef { id: "minecraft:aqua_affinity", weight: 2, max_level: 1, min_base: 1, min_step: 0, max_base: 41, max_step: 0, exclusive: EX_NONE, item_mask: 0 },
    EnchDef { id: "minecraft:thorns", weight: 1, max_level: 3, min_base: 10, min_step: 20, max_base: 60, max_step: 20, exclusive: EX_NONE, item_mask: 0 },
    EnchDef { id: "minecraft:depth_strider", weight: 2, max_level: 3, min_base: 10, min_step: 10, max_base: 25, max_step: 10, exclusive: EX_BOOTS, item_mask: 0 },
    EnchDef { id: "minecraft:sharpness", weight: 10, max_level: 5, min_base: 1, min_step: 11, max_base: 21, max_step: 11, exclusive: EX_DAMAGE, item_mask: 0 },
    EnchDef { id: "minecraft:smite", weight: 5, max_level: 5, min_base: 5, min_step: 8, max_base: 25, max_step: 8, exclusive: EX_DAMAGE, item_mask: 0 },
    EnchDef { id: "minecraft:bane_of_arthropods", weight: 5, max_level: 5, min_base: 5, min_step: 8, max_base: 25, max_step: 8, exclusive: EX_DAMAGE, item_mask: 0 },
    EnchDef { id: "minecraft:knockback", weight: 5, max_level: 2, min_base: 5, min_step: 20, max_base: 55, max_step: 20, exclusive: EX_NONE, item_mask: 0 },
    EnchDef { id: "minecraft:fire_aspect", weight: 2, max_level: 2, min_base: 10, min_step: 20, max_base: 60, max_step: 20, exclusive: EX_NONE, item_mask: 0 },
    EnchDef { id: "minecraft:looting", weight: 2, max_level: 3, min_base: 15, min_step: 9, max_base: 65, max_step: 9, exclusive: EX_NONE, item_mask: 0 },
    EnchDef { id: "minecraft:sweeping_edge", weight: 2, max_level: 3, min_base: 5, min_step: 9, max_base: 20, max_step: 9, exclusive: EX_NONE, item_mask: 0 },
    EnchDef { id: "minecraft:efficiency", weight: 10, max_level: 5, min_base: 1, min_step: 10, max_base: 51, max_step: 10, exclusive: EX_NONE, item_mask: 0 },
    EnchDef { id: "minecraft:silk_touch", weight: 1, max_level: 1, min_base: 15, min_step: 0, max_base: 65, max_step: 0, exclusive: EX_MINING, item_mask: 0 },
    EnchDef { id: "minecraft:unbreaking", weight: 5, max_level: 3, min_base: 5, min_step: 8, max_base: 55, max_step: 8, exclusive: EX_NONE, item_mask: MASK_DURABILITY },
    EnchDef { id: "minecraft:fortune", weight: 2, max_level: 3, min_base: 15, min_step: 9, max_base: 65, max_step: 9, exclusive: EX_MINING, item_mask: 0 },
    EnchDef { id: "minecraft:power", weight: 10, max_level: 5, min_base: 1, min_step: 10, max_base: 16, max_step: 10, exclusive: EX_NONE, item_mask: MASK_BOW },
    EnchDef { id: "minecraft:punch", weight: 2, max_level: 2, min_base: 12, min_step: 20, max_base: 37, max_step: 20, exclusive: EX_NONE, item_mask: MASK_BOW },
    EnchDef { id: "minecraft:flame", weight: 2, max_level: 1, min_base: 20, min_step: 0, max_base: 50, max_step: 0, exclusive: EX_NONE, item_mask: MASK_BOW },
    EnchDef { id: "minecraft:infinity", weight: 1, max_level: 1, min_base: 20, min_step: 0, max_base: 50, max_step: 0, exclusive: EX_BOW, item_mask: MASK_BOW },
    EnchDef { id: "minecraft:luck_of_the_sea", weight: 2, max_level: 3, min_base: 15, min_step: 9, max_base: 65, max_step: 9, exclusive: EX_NONE, item_mask: MASK_FISHING },
    EnchDef { id: "minecraft:lure", weight: 2, max_level: 3, min_base: 15, min_step: 9, max_base: 65, max_step: 9, exclusive: EX_NONE, item_mask: MASK_FISHING },
    EnchDef { id: "minecraft:loyalty", weight: 5, max_level: 3, min_base: 12, min_step: 7, max_base: 50, max_step: 0, exclusive: EX_RIPTIDE, item_mask: 0 },
    EnchDef { id: "minecraft:impaling", weight: 2, max_level: 5, min_base: 1, min_step: 8, max_base: 21, max_step: 8, exclusive: EX_DAMAGE, item_mask: 0 },
    EnchDef { id: "minecraft:riptide", weight: 2, max_level: 3, min_base: 17, min_step: 7, max_base: 50, max_step: 0, exclusive: EX_NONE, item_mask: 0 },
    EnchDef { id: "minecraft:channeling", weight: 1, max_level: 1, min_base: 25, min_step: 0, max_base: 50, max_step: 0, exclusive: EX_RIPTIDE, item_mask: 0 },
    EnchDef { id: "minecraft:multishot", weight: 2, max_level: 1, min_base: 20, min_step: 0, max_base: 50, max_step: 0, exclusive: EX_CROSSBOW, item_mask: 0 },
    EnchDef { id: "minecraft:quick_charge", weight: 5, max_level: 3, min_base: 12, min_step: 20, max_base: 50, max_step: 0, exclusive: EX_NONE, item_mask: 0 },
    EnchDef { id: "minecraft:piercing", weight: 10, max_level: 4, min_base: 1, min_step: 10, max_base: 50, max_step: 0, exclusive: EX_CROSSBOW, item_mask: 0 },
    EnchDef { id: "minecraft:density", weight: 5, max_level: 5, min_base: 5, min_step: 8, max_base: 25, max_step: 8, exclusive: EX_DAMAGE, item_mask: 0 },
    EnchDef { id: "minecraft:breach", weight: 2, max_level: 4, min_base: 15, min_step: 9, max_base: 65, max_step: 9, exclusive: EX_DAMAGE, item_mask: 0 },
    EnchDef { id: "minecraft:lunge", weight: 5, max_level: 3, min_base: 5, min_step: 8, max_base: 25, max_step: 8, exclusive: EX_NONE, item_mask: 0 },
    EnchDef { id: "minecraft:binding_curse", weight: 1, max_level: 1, min_base: 25, min_step: 0, max_base: 50, max_step: 0, exclusive: EX_NONE, item_mask: 0 },
    EnchDef { id: "minecraft:vanishing_curse", weight: 1, max_level: 1, min_base: 25, min_step: 0, max_base: 50, max_step: 0, exclusive: EX_NONE, item_mask: MASK_VANISHING },
    EnchDef { id: "minecraft:frost_walker", weight: 2, max_level: 2, min_base: 10, min_step: 10, max_base: 25, max_step: 10, exclusive: EX_BOOTS, item_mask: 0 },
    EnchDef { id: "minecraft:mending", weight: 2, max_level: 1, min_base: 25, min_step: 25, max_base: 75, max_step: 25, exclusive: EX_BOW, item_mask: MASK_DURABILITY },
];

struct FishingLut {
    biomes: Vec<BiomeInfo>,
    particle_bubble: u32,
    particle_fishing: u32,
    particle_splash: u32,
    cod: u32,
    salmon: u32,
    tropical_fish: u32,
    pufferfish: u32,
    lily_pad: u32,
    leather_boots: u32,
    leather: u32,
    bone: u32,
    potion: u32,
    string: u32,
    fishing_rod: u32,
    bowl: u32,
    stick: u32,
    ink_sac: u32,
    tripwire_hook: u32,
    rotten_flesh: u32,
    bamboo: u32,
    name_tag: u32,
    saddle: u32,
    bow: u32,
    book: u32,
    enchanted_book: u32,
    nautilus_shell: u32,
    leather_boots_max_dmg: i32,
    fishing_rod_max_dmg: i32,
    bow_max_dmg: i32,
}

fn lut() -> &'static FishingLut {
    static LUT: OnceLock<FishingLut> = OnceLock::new();
    LUT.get_or_init(|| {
        let d = rine_data::get();
        let biome_reg = d.registries.synced("minecraft:worldgen/biome");
        let mut biomes = vec![NO_BIOME; biome_reg.entries.len().max(1)];
        for &(name, precip, temp, is_jungle) in BIOMES {
            let full = format!("minecraft:{name}");
            if let Some(id) = biome_reg.id(&full) {
                if let Some(slot) = biomes.get_mut(id as usize) {
                    *slot = BiomeInfo { precip, temp, is_jungle };
                }
            }
        }
        let item = |name: &str| d.items.by_name(name).map_or(0, |i| i.id);
        let max_dmg = |id: u32| d.items.get(id).map_or(0, |i| i.max_damage);
        let pid = |name: &str| d.registries.id("minecraft:particle_type", name).unwrap_or(0);
        let leather_boots = item("minecraft:leather_boots");
        let fishing_rod = item("minecraft:fishing_rod");
        let bow = item("minecraft:bow");
        FishingLut {
            biomes,
            particle_bubble: pid("minecraft:bubble"),
            particle_fishing: pid("minecraft:fishing"),
            particle_splash: pid("minecraft:splash"),
            cod: item("minecraft:cod"),
            salmon: item("minecraft:salmon"),
            tropical_fish: item("minecraft:tropical_fish"),
            pufferfish: item("minecraft:pufferfish"),
            lily_pad: item("minecraft:lily_pad"),
            leather_boots,
            leather: item("minecraft:leather"),
            bone: item("minecraft:bone"),
            potion: item("minecraft:potion"),
            string: item("minecraft:string"),
            fishing_rod,
            bowl: item("minecraft:bowl"),
            stick: item("minecraft:stick"),
            ink_sac: item("minecraft:ink_sac"),
            tripwire_hook: item("minecraft:tripwire_hook"),
            rotten_flesh: item("minecraft:rotten_flesh"),
            bamboo: item("minecraft:bamboo"),
            name_tag: item("minecraft:name_tag"),
            saddle: item("minecraft:saddle"),
            bow,
            book: item("minecraft:book"),
            enchanted_book: item("minecraft:enchanted_book"),
            nautilus_shell: item("minecraft:nautilus_shell"),
            leather_boots_max_dmg: max_dmg(leather_boots),
            fishing_rod_max_dmg: max_dmg(fishing_rod),
            bow_max_dmg: max_dmg(bow),
        }
    })
}

#[inline]
fn next_u64(state: &mut u64) -> u64 {
    let mut z = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    *state = z;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[inline]
fn next_f32(state: &mut u64) -> f32 {
    ((next_u64(state) >> 40) as f32) / ((1u32 << 24) as f32)
}

#[inline]
fn next_int(state: &mut u64, bound: i32) -> i32 {
    if bound <= 0 {
        0
    } else {
        ((next_u64(state) >> 32) % (bound as u64)) as i32
    }
}

/// Vanilla `Level.isRainingAt`: rain falls as rain (not snow) at `(biome_id, y)` when sky is visible.
#[inline]
pub fn is_raining_at(global_rain: bool, biome_id: u8, y: i32, can_see_sky: bool) -> bool {
    if !global_rain || !can_see_sky {
        return false;
    }
    let b = lut().biomes.get(biome_id as usize).copied().unwrap_or(NO_BIOME);
    if !b.precip {
        return false;
    }
    let mut temp = b.temp;
    if y > 80 {
        temp -= (y - 80) as f32 * 0.05 / 40.0;
    }
    temp >= 0.15
}

/// Vanilla `EnchantmentHelper.enchantItem` for `enchant_with_levels(30)` on `bow`, `fishing_rod`, or `book`.
fn enchant_treasure(stack: &mut Stack, is_bow: bool, is_rod: bool, is_book: bool, rng: &mut u64) {
    let l = lut();
    // enchantable == 1 for bow, fishing_rod, book -> + 1 + nextInt(1) + nextInt(1) == +1
    let mut cost = 31_i32;
    let span = (next_f32(rng) + next_f32(rng) - 1.0) * 0.15;
    cost = ((cost as f32) + (cost as f32) * span).round().max(1.0) as i32;

    let item_mask = if is_bow {
        MASK_BOW | MASK_DURABILITY | MASK_VANISHING
    } else if is_rod {
        MASK_FISHING | MASK_DURABILITY | MASK_VANISHING
    } else {
        0xFF
    };

    let mut cands: [(usize, i32, i32, u8); 40] = [(0, 0, 0, 0); 40];
    let mut n = 0usize;
    for (idx, e) in RANDOM_LOOT_ENCHANTS.iter().enumerate() {
        if !is_book && (e.item_mask & item_mask) == 0 {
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
        return;
    }

    let mut chosen: [(usize, i32); 8] = [(0, 0); 8];
    let mut c_len = 0usize;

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

    let Some((first_idx, first_lvl, mut last_ex)) = pick_weighted(&cands, n, rng) else {
        return;
    };
    chosen[c_len] = (first_idx, first_lvl);
    c_len += 1;

    while next_int(rng, 50) <= cost && c_len < chosen.len() {
        let last_idx = chosen[c_len - 1].0;
        let mut write = 0usize;
        for read in 0..n {
            let (idx, lvl, w, ex) = cands[read];
            let compat = idx != last_idx && (last_ex == EX_NONE || ex != last_ex);
            if compat {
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

    let c = components::ids();
    let comp_id = if is_book {
        if l.enchanted_book != 0 {
            stack.item = l.enchanted_book;
        }
        c.stored_enchantments
    } else {
        c.enchantments
    };
    let mut map = Tag::compound();
    for &(idx, lvl) in &chosen[..c_len] {
        map = map.with(RANDOM_LOOT_ENCHANTS[idx].id, Tag::Int(lvl));
    }
    stack.set_component_nbt(comp_id, map);
}

/// Evaluates vanilla `minecraft:gameplay/fishing` loot table (`fish`, `junk`, `treasure`)
/// via the unified Vanilla 26.3 `components::loot_catalog` engine.
pub fn roll_fishing_loot(luck: i32, open_water: bool, biome_id: u8, seed: u64) -> Stack {
    let mut rng = seed ^ 0x5DEECE66D;
    if rng == 0 {
        rng = 1;
    }
    let biome_name = rine_data::get().registries.reg("minecraft:worldgen/biome").name(u32::from(biome_id));
    let rolled = crate::components::loot_catalog::roll_fishing(luck as f32, open_water, biome_name, None, &mut rng);
    rolled
        .into_iter()
        .next()
        .map(crate::game::loot::template_to_stack)
        .unwrap_or(Stack::EMPTY)
}

fn roll_fish(l: &FishingLut, rng: &mut u64) -> Stack {
    let r = next_int(rng, 100);
    let id = if r < 60 {
        l.cod
    } else if r < 85 {
        l.salmon
    } else if r < 87 {
        l.tropical_fish
    } else {
        l.pufferfish
    };
    if id == 0 { Stack::EMPTY } else { Stack::new(id, 1) }
}

fn roll_junk(l: &FishingLut, biome_id: u8, rng: &mut u64) -> Stack {
    let is_jungle = l.biomes.get(biome_id as usize).is_some_and(|b| b.is_jungle);
    let total = 100 + if is_jungle { 10 } else { 0 };
    let mut r = next_int(rng, total);
    let entries: [(u32, i32); 13] = [
        (l.lily_pad, 17),
        (l.leather_boots, 10),
        (l.leather, 10),
        (l.bone, 10),
        (l.potion, 10),
        (l.string, 5),
        (l.fishing_rod, 2),
        (l.bowl, 10),
        (l.stick, 5),
        (l.ink_sac, 1),
        (l.tripwire_hook, 10),
        (l.rotten_flesh, 10),
        (l.bamboo, if is_jungle { 10 } else { 0 }),
    ];
    for (idx, &(id, w)) in entries.iter().enumerate() {
        if w <= 0 {
            continue;
        }
        if r < w {
            if id == 0 {
                return Stack::EMPTY;
            }
            let mut st = Stack::new(id, if idx == 9 { 10 } else { 1 });
            if idx == 1 && l.leather_boots_max_dmg > 0 {
                let frac = 1.0 - next_f32(rng) * 0.9;
                st.damage = (frac * l.leather_boots_max_dmg as f32).floor().clamp(0.0, u16::MAX as f32) as u16;
            } else if idx == 6 && l.fishing_rod_max_dmg > 0 {
                let frac = 1.0 - next_f32(rng) * 0.9;
                st.damage = (frac * l.fishing_rod_max_dmg as f32).floor().clamp(0.0, u16::MAX as f32) as u16;
            } else if idx == 4 {
                let c = components::ids();
                st.set_component_nbt(c.potion_contents, Tag::compound().with("potion", Tag::String("minecraft:water".to_string())));
            }
            return st;
        }
        r -= w;
    }
    Stack::EMPTY
}

fn roll_treasure(l: &FishingLut, rng: &mut u64) -> Stack {
    match next_int(rng, 6) {
        0 => if l.name_tag != 0 { Stack::new(l.name_tag, 1) } else { Stack::EMPTY },
        1 => if l.saddle != 0 { Stack::new(l.saddle, 1) } else { Stack::EMPTY },
        2 => {
            if l.bow == 0 {
                return Stack::EMPTY;
            }
            let mut st = Stack::new(l.bow, 1);
            if l.bow_max_dmg > 0 {
                let frac = 1.0 - next_f32(rng) * 0.25;
                st.damage = (frac * l.bow_max_dmg as f32).floor().clamp(0.0, u16::MAX as f32) as u16;
            }
            enchant_treasure(&mut st, true, false, false, rng);
            st
        }
        3 => {
            if l.fishing_rod == 0 {
                return Stack::EMPTY;
            }
            let mut st = Stack::new(l.fishing_rod, 1);
            if l.fishing_rod_max_dmg > 0 {
                let frac = 1.0 - next_f32(rng) * 0.25;
                st.damage = (frac * l.fishing_rod_max_dmg as f32).floor().clamp(0.0, u16::MAX as f32) as u16;
            }
            enchant_treasure(&mut st, false, true, false, rng);
            st
        }
        4 => {
            if l.book == 0 {
                return Stack::EMPTY;
            }
            let mut st = Stack::new(l.book, 1);
            enchant_treasure(&mut st, false, false, true, rng);
            st
        }
        _ => if l.nautilus_shell != 0 { Stack::new(l.nautilus_shell, 1) } else { Stack::EMPTY },
    }
}

/// Collects live `ItemEntity` snapshots only when a non-bobbing `FishingBobber` needs them.
pub fn collect_bobber_item_snaps(list: &[crate::game::entity::Ent]) -> Vec<(i32, DimensionId, [f64; 3])> {
    let need = list.iter().any(|e| {
        !e.removed
            && matches!(
                e.kind,
                Kind::SpecialProj {
                    kind: crate::game::projectile::SpecialProjKind::FishingBobber(b),
                    ..
                } if b.state != crate::game::projectile::FishHookState::Bobbing
            )
    });
    if !need {
        return Vec::new();
    }
    list.iter()
        .filter_map(|e| (!e.removed && matches!(e.kind, Kind::Item { .. })).then_some((e.eid, e.dim, e.pos)))
        .collect()
}

/// Parallel-physics wrapper for `FishingHook` inside `entity::tick` (`super::super` only, no `Game`).
#[allow(clippy::too_many_arguments)]
pub fn step_bobber_ent(
    e: &mut crate::game::entity::Ent,
    owner_eid: i32,
    bob: &mut FishingBobberState,
    cache: &mut super::super::path_type::ChunkBlockCache<'_>,
    player_idx: &super::super::sense::PlayerIndex,
    spatial_grid: &super::super::spatial::MobSpatialGrid,
    item_snaps: &[(i32, DimensionId, [f64; 3])],
    global_raining: bool,
    tick_num: u64,
    move_fn: impl FnMut(&mut super::super::path_type::ChunkBlockCache<'_>, &mut [f64; 3], &mut [f64; 3], &mut bool) -> bool,
) -> FishingStepOut {
    let fishing_rod_item = lut().fishing_rod;
    struct CacheWorld<'a, 'w, F> {
        cache: &'a mut super::super::path_type::ChunkBlockCache<'w>,
        global_raining: bool,
        move_fn: F,
    }
    impl<'a, 'w, F> crate::game::projectile::FishingWorld for CacheWorld<'a, 'w, F>
    where
        F: FnMut(&mut super::super::path_type::ChunkBlockCache<'w>, &mut [f64; 3], &mut [f64; 3], &mut bool) -> bool,
    {
        #[inline]
        fn get_block(&mut self, x: i32, y: i32, z: i32) -> u16 {
            use super::super::path_type::BlockLookup as _;
            self.cache.get_block(x, y, z)
        }
        #[inline]
        fn water_height_at(&mut self, x: i32, y: i32, z: i32) -> f32 {
            super::super::fluid::water_height_at(self.cache, x, y, z)
        }
        #[inline]
        fn rain_and_sky_above(&mut self, x: i32, y: i32, z: i32) -> (bool, bool) {
            use super::super::path_type::BlockLookup as _;
            let sky = self.cache.can_see_sky(x, y, z);
            let rain = if self.global_raining && sky {
                is_raining_at(true, self.cache.biome_at(x, y, z), y, true)
            } else {
                false
            };
            (rain, sky)
        }
        #[inline]
        fn move_bobber(&mut self, pos: &mut [f64; 3], vel: &mut [f64; 3], on_ground: &mut bool) -> bool {
            (self.move_fn)(self.cache, pos, vel, on_ground)
        }
    }

    let owner = player_idx.by_eid(owner_eid).map(|ps| crate::game::projectile::FishingOwner {
        can_interact: !ps.dead && ps.gamemode != 3 && ps.dim == e.dim,
        holding_rod: fishing_rod_item != 0 && (ps.held_main == fishing_rod_item || ps.held_off == fishing_rod_item),
        pos: ps.pos,
    });
    let edim = e.dim;
    let mut fw = CacheWorld { cache, global_raining, move_fn };
    crate::game::projectile::step_fishing_bobber(
        e.age,
        e.uuid.as_u64_pair().1 ^ tick_num,
        &mut e.pos,
        &mut e.vel,
        &mut e.rot,
        &mut e.on_ground,
        &mut e.removed,
        owner_eid,
        bob,
        owner,
        &mut fw,
        |s, v, mt, skip| {
            let mut best: Option<(i32, f64)> = player_idx
                .raycast_player(s, v, mt, skip, crate::game::projectile::ray_aabb_t)
                .and_then(|(ps, t)| player_idx.by_slot(ps).map(|p| (p.eid, t)));
            let cur_mt = best.map_or(mt, |(_, t)| t);
            if let Some((_, meid, t)) = spatial_grid.raycast_mob(s, v, cur_mt, skip, crate::game::projectile::ray_aabb_t) {
                if best.is_none_or(|(_, bt)| t < bt) {
                    best = Some((meid, t));
                }
            }
            let cur_mt = best.map_or(mt, |(_, t)| t);
            for &(ieid, idim, ip) in item_snaps {
                if idim != edim || (skip != 0 && ieid == skip) {
                    continue;
                }
                let bb = [ip[0] - 0.425, ip[1] - 0.3, ip[2] - 0.425, ip[0] + 0.425, ip[1] + 0.55, ip[2] + 0.425];
                if let Some(t) = crate::game::projectile::ray_aabb_t(s, v, bb) {
                    if t <= cur_mt && best.is_none_or(|(_, bt)| t < bt) {
                        best = Some((ieid, t));
                    }
                }
            }
            best
        },
        |heid| {
            if let Some(ps) = player_idx.by_eid(heid) {
                if !ps.dead && ps.gamemode != 3 && ps.dim == edim {
                    return Some((ps.pos, 1.8));
                }
                return None;
            }
            if let Some(ms) = spatial_grid.by_eid(heid) {
                return Some((ms.pos, ms.h as f64));
            }
            item_snaps.iter().find(|&&(ieid, idim, _)| ieid == heid && idim == edim).map(|&(_, _, ip)| (ip, 0.25))
        },
    )
}

/// Applies one tick of `FishingHook` side-effects collected in parallel physics.
pub fn apply_fishing_tick<H: EffectHost>(h: &mut H, eid: i32, owner_eid: i32, step: FishingStepOut) {
    if step.clear_owner_bobber {
        if let Some(slot) = h.player_slot_of(owner_eid) {
            h.clear_player_fishing_bobber(slot, eid);
        }
    }
    if step.hooked_eid_changed.is_some() || step.biting_changed.is_some() {
        let mut m = out::Meta::new(eid);
        if let Some(he) = step.hooked_eid_changed {
            m = m.varint(8, if he == 0 { 0 } else { he + 1 });
        }
        if let Some(b) = step.biting_changed {
            m = m.boolean(9, b);
        }
        h.entities_mut().extra.push((eid, out::frame(m.finish())));

        if let Some(si) = h.entities().slot_of(eid) {
            if let Some(ent) = h.entities_mut().list.get_mut(si) {
                if let Kind::SpecialProj {
                    kind: crate::game::projectile::SpecialProjKind::FishingBobber(bob),
                    ..
                } = ent.kind
                {
                    ent.spawn_meta = if bob.hooked_eid == 0 && !bob.biting {
                        None
                    } else {
                        let mut sm = out::Meta::new(eid);
                        if bob.hooked_eid != 0 {
                            sm = sm.varint(8, bob.hooked_eid + 1);
                        }
                        if bob.biting {
                            sm = sm.boolean(9, true);
                        }
                        Some(out::frame(sm.finish()))
                    };
                }
            }
        }
    }
    if let Some(pitch) = step.splash_sound_pitch {
        if let Some(bpos) = h.entities().get(eid).map(|e| e.pos) {
            h.sound_near("minecraft:entity.fishing_bobber.splash", 6, bpos, 0.25, pitch);
        }
    }
    if step.particle_count > 0 {
        let l = lut();
        for p in &step.particles[..step.particle_count as usize] {
            let pid = match p.kind {
                0 => l.particle_bubble,
                1 => l.particle_fishing,
                _ => l.particle_splash,
            };
            if pid != 0 {
                h.entities_mut().extra.push((
                    eid,
                    out::frame(out::level_particles(pid, false, p.pos, p.delta, p.speed, p.count)),
                ));
            }
        }
    }
}

/// Vanilla `FishingHook.retrieve`: pulls hooked entity or awards caught fish/loot/XP, returns rod durability wear.
#[allow(clippy::too_many_arguments)]
pub fn retrieve_bobber<H: EffectHost>(
    h: &mut H,
    owner_slot: usize,
    owner_pos: [f64; 3],
    owner_dim: DimensionId,
    owner_luck: f64,
    bobber_eid: i32,
    biome_id: u8,
    seed: u64,
) -> (i32, Option<Stack>, Option<u16>) {
    let Some((bpos, bdim, on_ground, bob)) = h.entities().get(bobber_eid).and_then(|e| {
        if e.removed {
            return None;
        }
        if let Kind::SpecialProj {
            kind: crate::game::projectile::SpecialProjKind::FishingBobber(b),
            ..
        } = e.kind
        {
            Some((e.pos, e.dim, e.on_ground, b))
        } else {
            None
        }
    }) else {
        return (0, None, None);
    };

    if owner_dim != bdim {
        if let Some(si) = h.entities().slot_of(bobber_eid) {
            h.entities_mut().list[si].removed = true;
        }
        h.clear_player_fishing_bobber(owner_slot, bobber_eid);
        return (0, None, None);
    }

    let mut dmg = 0i32;
    let mut caught_item: Option<Stack> = None;
    let mut hooked_entity_ty: Option<u16> = None;
    if bob.hooked_eid != 0 {
        let delta = [
            (owner_pos[0] - bpos[0]) * 0.1,
            (owner_pos[1] - bpos[1]) * 0.1,
            (owner_pos[2] - bpos[2]) * 0.1,
        ];
        if let Some(pslot) = h.player_slot_of(bob.hooked_eid) {
            h.knock_player(pslot, delta);
            hooked_entity_ty = rine_data::get().entities.id("player").map(|v| v as u16);
            dmg = 5;
        } else if let Some(si) = h.entities().slot_of(bob.hooked_eid) {
            let mut is_item = false;
            let mut new_vel = [0.0; 3];
            if let Some(target) = h.entities_mut().list.get_mut(si) {
                if !target.removed {
                    is_item = matches!(target.kind, Kind::Item { .. });
                    hooked_entity_ty = Some(target.ty);
                    target.vel[0] += delta[0];
                    target.vel[1] += delta[1];
                    target.vel[2] += delta[2];
                    new_vel = target.vel;
                }
            }
            h.entities_mut().extra.push((
                bob.hooked_eid,
                out::frame(out::entity_motion(bob.hooked_eid, new_vel[0], new_vel[1], new_vel[2])),
            ));
            dmg = if is_item { 3 } else { 5 };
        }
        h.broadcast_entity_event_trackers(bobber_eid, EVENT_FISHING_REEL_IN);
    } else if bob.nibble > 0 {
        let total_luck = bob.luck as i32 + owner_luck.floor() as i32;
        let stack = roll_fishing_loot(total_luck, bob.open_water, biome_id, seed);
        if !stack.is_empty() {
            caught_item = Some(stack.clone());
            let xa = owner_pos[0] - bpos[0];
            let ya = owner_pos[1] - bpos[1];
            let za = owner_pos[2] - bpos[2];
            let vel = [
                xa * 0.1,
                ya * 0.1 + (xa * xa + ya * ya + za * za).sqrt().sqrt() * 0.08,
                za * 0.1,
            ];
            h.spawn_item_in(bdim, bpos, vel, stack, 10);
            let xp = 1 + ((seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) % 6) as i32;
            h.spawn_xp_in(bdim, [owner_pos[0], owner_pos[1] + 0.5, owner_pos[2] + 0.5], xp, seed ^ 0xA5A5_5A5A);
        }
        dmg = 1;
    }

    if on_ground {
        dmg = 2;
    }

    if let Some(si) = h.entities().slot_of(bobber_eid) {
        h.entities_mut().list[si].removed = true;
    }
    h.clear_player_fishing_bobber(owner_slot, bobber_eid);
    (dmg, caught_item, hooked_entity_ty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::projectile::{
        calculate_open_water, reset_time_until_lured, step_fishing_bobber, FishHookState, FishingOwner,
    };

    #[test]
    fn open_water_requires_5x5_source_water_and_air_or_lily_pad_above() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let water = b.default_state("water");
        let stone = b.default_state("stone");
        let lily = b.default_state("lily_pad");

        // 5x5 water at y=63 and y=64, air at y=65 and y=66 -> open water at y=64
        let open = calculate_open_water(0, 64, 0, |_, y, _| match y {
            63 | 64 => water,
            _ => 0,
        });
        assert!(open);

        // Lily pad on surface layer (y=65) still counts as ABOVE_WATER
        let with_lily = calculate_open_water(0, 64, 0, |x, y, z| match y {
            63 | 64 => water,
            65 if x == 0 && z == 0 => lily,
            _ => 0,
        });
        assert!(with_lily);

        // Any solid block within 5x5 on y=63 or y=65 invalidates open water
        let blocked = calculate_open_water(0, 64, 0, |x, y, z| {
            if x == 2 && y == 63 && z == 2 {
                stone
            } else if y == 63 || y == 64 {
                water
            } else {
                0
            }
        });
        assert!(!blocked);
    }

    #[test]
    fn lure_enchant_reduces_wait_time_and_bite_emits_metadata_and_particles() {
        rine_data::init();
        let water = rine_data::get().blocks.default_state("water");

        let mut no_lure = FishingBobberState::new(0, 0, 42);
        reset_time_until_lured(&mut no_lure);
        let mut lure_3 = FishingBobberState::new(0, 300, 42);
        reset_time_until_lured(&mut lure_3);
        assert!(no_lure.time_until_lured >= 100);
        assert!(lure_3.time_until_lured < no_lure.time_until_lured);

        // Bobber floating in water progresses from Flying -> Bobbing -> Lured -> Hooked -> Biting
        let mut pos = [0.5, 64.8, 0.5];
        let mut vel = [0.0, -0.05, 0.0];
        let mut rot = [0.0; 2];
        let mut on_ground = false;
        let mut removed = false;
        let mut bob = FishingBobberState::new(0, 300, 12345);
        let owner = Some(FishingOwner { can_interact: true, holding_rod: true, pos: [2.0, 65.0, 0.5] });

        struct PoolWorld(u16);
        impl crate::game::projectile::FishingWorld for PoolWorld {
            fn get_block(&mut self, _: i32, y: i32, _: i32) -> u16 { if y <= 64 { self.0 } else { 0 } }
            fn water_height_at(&mut self, _: i32, y: i32, _: i32) -> f32 { if y <= 64 { 8.0 / 9.0 } else { 0.0 } }
            fn rain_and_sky_above(&mut self, _: i32, _: i32, _: i32) -> (bool, bool) { (false, true) }
            fn move_bobber(&mut self, p: &mut [f64; 3], v: &mut [f64; 3], og: &mut bool) -> bool {
                p[0] += v[0];
                p[1] += v[1];
                p[2] += v[2];
                *og = false;
                false
            }
        }
        let mut pw = PoolWorld(water);

        let mut saw_bite_start = false;
        let mut saw_bite_end = false;
        for tick in 0..800u64 {
            let out = step_fishing_bobber(
                tick as i32,
                tick,
                &mut pos,
                &mut vel,
                &mut rot,
                &mut on_ground,
                &mut removed,
                1,
                &mut bob,
                owner,
                &mut pw,
                |_, _, _, _| None,
                |_| None,
            );
            assert!(!removed);
            if out.biting_changed == Some(true) {
                saw_bite_start = true;
                assert!(bob.nibble >= 20 && bob.nibble <= 40);
                assert!(out.splash_sound_pitch.is_some());
                assert_eq!(out.particle_count, 2);
            }
            if out.biting_changed == Some(false) {
                saw_bite_end = true;
                break;
            }
        }
        assert_eq!(bob.state, FishHookState::Bobbing);
        assert!(saw_bite_start, "bobber in water must eventually bite");
        assert!(saw_bite_end, "bobber must clear DATA_BITING after nibble expires");
    }

    #[test]
    fn fishing_loot_tables_and_luck_treasure_gating() {
        rine_data::init();
        let l = lut();
        let mut open_treasures = 0usize;
        let mut closed_treasures = 0usize;
        let mut saw_enchanted_treasure = false;
        let mut saw_bamboo_jungle = false;
        let mut saw_bamboo_plains = false;

        let bamboo_id = l.bamboo;
        let plains_id = rine_data::get().registries.synced("minecraft:worldgen/biome").id("minecraft:plains").unwrap_or(0) as u8;
        let jungle_id = rine_data::get().registries.synced("minecraft:worldgen/biome").id("minecraft:jungle").unwrap_or(0) as u8;

        for seed in 1..=600u64 {
            let st_open = roll_fishing_loot(3, true, plains_id, seed);
            assert!(!st_open.is_empty());
            if st_open.item == l.name_tag
                || st_open.item == l.saddle
                || st_open.item == l.nautilus_shell
                || st_open.item == l.enchanted_book
                || st_open.item == l.bow
                || st_open.item == l.fishing_rod
            {
                if st_open.item == l.enchanted_book {
                    assert!(st_open.component_nbt(components::ids().stored_enchantments).is_some());
                    saw_enchanted_treasure = true;
                }
                if st_open.item == l.bow {
                    assert!(st_open.component_nbt(components::ids().enchantments).is_some());
                    saw_enchanted_treasure = true;
                }
                if st_open.item != l.fishing_rod || st_open.component_nbt(components::ids().enchantments).is_some() {
                    open_treasures += 1;
                }
            }
            if st_open.item == bamboo_id {
                saw_bamboo_plains = true;
            }

            let st_closed = roll_fishing_loot(3, false, jungle_id, seed);
            if st_closed.item == l.name_tag
                || st_closed.item == l.saddle
                || st_closed.item == l.nautilus_shell
                || st_closed.item == l.enchanted_book
                || st_closed.item == l.bow
            {
                closed_treasures += 1;
            }
            if st_closed.item == bamboo_id {
                saw_bamboo_jungle = true;
            }
        }
        assert!(open_treasures > 15, "luck 3 + open_water must roll treasures");
        assert_eq!(closed_treasures, 0, "closed water must never roll treasures");
        assert!(saw_enchanted_treasure, "treasure bows/books must carry enchantments");
        assert!(!saw_bamboo_plains, "bamboo junk must not drop in plains");
        assert!(saw_bamboo_jungle, "bamboo junk must drop in jungle");
    }
}
