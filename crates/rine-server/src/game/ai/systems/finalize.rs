//! Vanilla 26.3 `Mob.finalizeSpawn`, `DifficultyInstance`, `populateDefaultEquipmentSlots`,
//! `populateDefaultEquipmentEnchantments`, biome/color variants, and jockey/rider generation.
//!
//! Precomputes all item IDs and per-biome variant mappings into a single flat `OnceLock` table
//! for O(1) zero-string lookups during natural spawning, chunk generation, spawn eggs, and `/summon`.

use super::equip::{
    add_enchantment, MobEquip, SLOT_CHEST, SLOT_FEET, SLOT_HEAD, SLOT_LEGS, SLOT_MAINHAND, SLOT_OFFHAND,
};
use super::super::mobs::{next_f32, next_int, profile, MobArchetype};
use super::super::MobState;
use crate::stack::Stack;
use std::sync::OnceLock;

/// Exact vanilla `DimensionType.MOON_BRIGHTNESS_PER_PHASE`.
const MOON_BRIGHTNESS: [f32; 8] = [1.0, 0.75, 0.5, 0.25, 0.0, 0.25, 0.5, 0.75];

/// Exact vanilla `Mob.EQUIPMENT_POPULATION_ORDER`.
const ARMOR_POPULATION_SLOTS: [usize; 4] = [SLOT_HEAD, SLOT_CHEST, SLOT_LEGS, SLOT_FEET];

/// Exact vanilla 26.3 `DifficultyInstance`.
#[derive(Clone, Copy, Debug)]
pub struct DifficultyInstance {
    pub base: u8,
    pub effective: f32,
    pub moon_brightness: f32,
}

impl DifficultyInstance {
    /// Exact vanilla `DimensionType.MOON_BRIGHTNESS_PER_PHASE` for `day_time`.
    #[inline]
    pub fn moon_brightness_for_day_time(day_time: i64) -> f32 {
        let moon_phase = ((day_time.div_euclid(24_000)).rem_euclid(8)) as usize;
        MOON_BRIGHTNESS[moon_phase]
    }

    /// Computes exact vanilla regional difficulty from `(difficulty, day_time, chunk_inhabited_time)`.
    #[inline]
    pub fn new(base: u8, day_time: i64, local_time: i64) -> Self {
        let moon = Self::moon_brightness_for_day_time(day_time);
        if base == 0 {
            return Self { base: 0, effective: 0.0, moon_brightness: moon };
        }
        let is_hard = base == 3;
        let mut scale = 0.75_f32;
        let global_scale = ((day_time as f32 - 72_000.0) / 1_440_000.0).clamp(0.0, 1.0) * 0.25;
        scale += global_scale;
        let mut local_scale = 0.0_f32;
        local_scale += ((local_time as f32) / 3_600_000.0).clamp(0.0, 1.0) * if is_hard { 1.0 } else { 0.75 };
        local_scale += (moon * 0.25).clamp(0.0, global_scale);
        if base == 1 {
            local_scale *= 0.5;
        }
        scale += local_scale;
        Self { base, effective: (base as f32) * scale, moon_brightness: moon }
    }

    #[inline]
    pub fn special_multiplier(self) -> f32 {
        if self.effective < 2.0 {
            0.0
        } else if self.effective > 4.0 {
            1.0
        } else {
            (self.effective - 2.0) / 2.0
        }
    }
}

/// Optional companion entity spawned alongside a finalized mob (Spider Jockey, Chicken Jockey,
/// Drowned Zombie Nautilus rider, or Strider Zombified Piglin / Baby Strider rider).
#[derive(Clone, Debug)]
pub struct ExtraMount {
    /// Entity type id (`u16`) of the companion mob.
    pub ty: u16,
    /// `true` if the companion is the VEHICLE and the finalized mob rides it (e.g. Chicken / ZombieNautilus);
    /// `false` if the companion is the PASSENGER riding the finalized mob (e.g. Skeleton on Spider / ZombifiedPiglin on Strider).
    pub companion_is_vehicle: bool,
    pub force_baby: bool,
    pub mainhand_override: u32,
}

#[derive(Clone, Copy)]
struct BiomeVariantRow {
    cow_variant: i32,
    pig_variant: i32,
    chicken_variant: i32,
    frog_variant: i32,
    wolf_variant: i32,
    villager_type: i32,
    /// `0` = temperate, `1` = warm, `2` = cold (`SheepColorSpawnRules`).
    sheep_climate: u8,
    fox_is_snow: bool,
    /// `0` = default, `1` = snowy, `2` = desert (`Rabbit.getRandomRabbitVariant`).
    rabbit_climate: u8,
    more_drowned: bool,
}

struct FinalizeLut {
    /// `[tier 0..6][slot 0=head, 1=chest, 2=legs, 3=feet]`
    armor: [[u32; 4]; 6],
    iron_sword: u32,
    iron_spear: u32,
    iron_shovel: u32,
    bow: u32,
    crossbow: u32,
    stone_sword: u32,
    golden_sword: u32,
    golden_spear: u32,
    golden_axe: u32,
    iron_axe: u32,
    trident: u32,
    fishing_rod: u32,
    nautilus_shell: u32,
    warped_fungus_stick: u32,
    fox_items: [u32; 7],
    skeleton_ty: u16,
    chicken_ty: u16,
    zombie_nautilus_ty: u16,
    zombified_piglin_ty: u16,
    strider_ty: u16,
    cat_variant_count: i32,
    biomes: Vec<BiomeVariantRow>,
}

static LUT: OnceLock<FinalizeLut> = OnceLock::new();

fn lut() -> &'static FinalizeLut {
    LUT.get_or_init(build_lut)
}

fn item_id(name: &str) -> u32 {
    rine_data::get().items.by_name(name).map_or(0, |i| i.id)
}

fn reg_id(reg: &str, name: &str) -> i32 {
    rine_data::get().registries.synced(reg).id(name).unwrap_or(0) as i32
}

fn builtin_id(reg: &str, name: &str) -> i32 {
    rine_data::get()
        .registries
        .find(reg)
        .and_then(|r| r.id(name))
        .unwrap_or(0) as i32
}

fn build_lut() -> FinalizeLut {
    let data = rine_data::get();
    let regs = &data.registries;
    let ents = &data.entities;

    let tiers = ["leather", "copper", "golden", "chainmail", "iron", "diamond"];
    let pieces = ["helmet", "chestplate", "leggings", "boots"];
    let mut armor = [[0u32; 4]; 6];
    for (ti, t) in tiers.iter().enumerate() {
        for (pi, p) in pieces.iter().enumerate() {
            armor[ti][pi] = item_id(&format!("{t}_{p}"));
        }
    }

    let cow_temp = reg_id("minecraft:cow_variant", "minecraft:temperate");
    let cow_warm = reg_id("minecraft:cow_variant", "minecraft:warm");
    let cow_cold = reg_id("minecraft:cow_variant", "minecraft:cold");
    let pig_temp = reg_id("minecraft:pig_variant", "minecraft:temperate");
    let pig_warm = reg_id("minecraft:pig_variant", "minecraft:warm");
    let pig_cold = reg_id("minecraft:pig_variant", "minecraft:cold");
    let chk_temp = reg_id("minecraft:chicken_variant", "minecraft:temperate");
    let chk_warm = reg_id("minecraft:chicken_variant", "minecraft:warm");
    let chk_cold = reg_id("minecraft:chicken_variant", "minecraft:cold");
    let frog_temp = reg_id("minecraft:frog_variant", "minecraft:temperate");
    let frog_warm = reg_id("minecraft:frog_variant", "minecraft:warm");
    let frog_cold = reg_id("minecraft:frog_variant", "minecraft:cold");

    let wolf_pale = reg_id("minecraft:wolf_variant", "minecraft:pale");
    let wolf_woods = reg_id("minecraft:wolf_variant", "minecraft:woods");
    let wolf_ashen = reg_id("minecraft:wolf_variant", "minecraft:ashen");
    let wolf_black = reg_id("minecraft:wolf_variant", "minecraft:black");
    let wolf_chestnut = reg_id("minecraft:wolf_variant", "minecraft:chestnut");
    let wolf_rusty = reg_id("minecraft:wolf_variant", "minecraft:rusty");
    let wolf_snowy = reg_id("minecraft:wolf_variant", "minecraft:snowy");
    let wolf_spotted = reg_id("minecraft:wolf_variant", "minecraft:spotted");
    let wolf_striped = reg_id("minecraft:wolf_variant", "minecraft:striped");

    let vt_plains = builtin_id("minecraft:villager_type", "minecraft:plains");
    let vt_desert = builtin_id("minecraft:villager_type", "minecraft:desert");
    let vt_jungle = builtin_id("minecraft:villager_type", "minecraft:jungle");
    let vt_savanna = builtin_id("minecraft:villager_type", "minecraft:savanna");
    let vt_snow = builtin_id("minecraft:villager_type", "minecraft:snow");
    let vt_swamp = builtin_id("minecraft:villager_type", "minecraft:swamp");
    let vt_taiga = builtin_id("minecraft:villager_type", "minecraft:taiga");

    let biome_reg = regs.synced("minecraft:worldgen/biome");
    let mut biomes = Vec::with_capacity(biome_reg.entries.len().max(1));
    for bname in &biome_reg.entries {
        let short = bname.strip_prefix("minecraft:").unwrap_or(bname);
        let warm_farm = regs.tag_contains("minecraft:worldgen/biome", "spawns_warm_variant_farm_animals", bname);
        let cold_farm = regs.tag_contains("minecraft:worldgen/biome", "spawns_cold_variant_farm_animals", bname);
        let warm_frog = regs.tag_contains("minecraft:worldgen/biome", "spawns_warm_variant_frogs", bname);
        let cold_frog = regs.tag_contains("minecraft:worldgen/biome", "spawns_cold_variant_frogs", bname);
        let snow_fox = regs.tag_contains("minecraft:worldgen/biome", "spawns_snow_foxes", bname);
        let white_rabbit = regs.tag_contains("minecraft:worldgen/biome", "spawns_white_rabbits", bname);
        let gold_rabbit = regs.tag_contains("minecraft:worldgen/biome", "spawns_gold_rabbits", bname);
        let more_drowned = regs.tag_contains("minecraft:worldgen/biome", "more_frequent_drowned_spawns", bname);

        let (cow_v, pig_v, chk_v, sheep_c) = if warm_farm {
            (cow_warm, pig_warm, chk_warm, 1)
        } else if cold_farm {
            (cow_cold, pig_cold, chk_cold, 2)
        } else {
            (cow_temp, pig_temp, chk_temp, 0)
        };
        let frog_v = if warm_frog {
            frog_warm
        } else if cold_frog {
            frog_cold
        } else {
            frog_temp
        };
        let wolf_v = match short {
            "forest" => wolf_woods,
            "snowy_taiga" => wolf_ashen,
            "old_growth_pine_taiga" => wolf_black,
            "old_growth_spruce_taiga" => wolf_chestnut,
            "sparse_jungle" | "jungle" | "bamboo_jungle" => wolf_rusty,
            "grove" => wolf_snowy,
            "savanna_plateau" | "savanna" | "windswept_savanna" => wolf_spotted,
            "wooded_badlands" | "badlands" | "eroded_badlands" => wolf_striped,
            _ => wolf_pale,
        };
        let villager_type = match short {
            "desert" | "badlands" | "wooded_badlands" | "eroded_badlands" => vt_desert,
            "jungle" | "sparse_jungle" | "bamboo_jungle" => vt_jungle,
            "savanna" | "savanna_plateau" | "windswept_savanna" => vt_savanna,
            "swamp" | "mangrove_swamp" => vt_swamp,
            "snowy_plains" | "ice_spikes" | "snowy_taiga" | "snowy_beach" | "snowy_slopes" | "frozen_peaks"
            | "jagged_peaks" | "grove" | "frozen_river" | "frozen_ocean" | "deep_frozen_ocean" => vt_snow,
            "taiga" | "old_growth_pine_taiga" | "old_growth_spruce_taiga" | "windswept_hills"
            | "windswept_gravelly_hills" | "windswept_forest" => vt_taiga,
            _ => vt_plains,
        };
        let rabbit_climate = if gold_rabbit {
            2
        } else if white_rabbit {
            1
        } else {
            0
        };
        biomes.push(BiomeVariantRow {
            cow_variant: cow_v,
            pig_variant: pig_v,
            chicken_variant: chk_v,
            frog_variant: frog_v,
            wolf_variant: wolf_v,
            villager_type,
            sheep_climate: sheep_c,
            fox_is_snow: snow_fox,
            rabbit_climate,
            more_drowned,
        });
    }

    FinalizeLut {
        armor,
        iron_sword: item_id("iron_sword"),
        iron_spear: item_id("iron_spear"),
        iron_shovel: item_id("iron_shovel"),
        bow: item_id("bow"),
        crossbow: item_id("crossbow"),
        stone_sword: item_id("stone_sword"),
        golden_sword: item_id("golden_sword"),
        golden_spear: item_id("golden_spear"),
        golden_axe: item_id("golden_axe"),
        iron_axe: item_id("iron_axe"),
        trident: item_id("trident"),
        fishing_rod: item_id("fishing_rod"),
        nautilus_shell: item_id("nautilus_shell"),
        warped_fungus_stick: item_id("warped_fungus_on_a_stick"),
        fox_items: [
            item_id("emerald"),
            item_id("egg"),
            item_id("rabbit_foot"),
            item_id("rabbit_hide"),
            item_id("wheat"),
            item_id("leather"),
            item_id("feather"),
        ],
        skeleton_ty: ents.id("skeleton").unwrap_or(0) as u16,
        chicken_ty: ents.id("chicken").unwrap_or(0) as u16,
        zombie_nautilus_ty: ents.id("zombie_nautilus").unwrap_or(0) as u16,
        zombified_piglin_ty: ents.id("zombified_piglin").unwrap_or(0) as u16,
        strider_ty: ents.id("strider").unwrap_or(0) as u16,
        cat_variant_count: regs.synced("minecraft:cat_variant").entries.len().max(1) as i32,
        biomes,
    }
}

/// Exact vanilla 26.3 `SheepColorSpawnRules.getSheepColor`.
fn random_sheep_color(climate: u8, rng: &mut u64) -> i32 {
    // DyeColor IDs: white=0, gray=7, light_gray=8, pink=6, brown=12, black=15
    let roll = next_int(rng, 100);
    let (c1, c2, c3, c4, common) = match climate {
        1 => (7, 8, 0, 15, 12), // warm: brown common
        2 => (8, 7, 0, 12, 15), // cold: black common
        _ => (15, 7, 8, 12, 0), // temperate: white common
    };
    if roll < 5 {
        c1
    } else if roll < 10 {
        c2
    } else if roll < 15 {
        c3
    } else if roll < 18 {
        c4
    } else if next_int(rng, 500) == 0 {
        6 // pink (0.164%)
    } else {
        common
    }
}

/// Exact vanilla `TropicalFish.COMMON_VARIANTS` packed `int`s `(pattern_color << 24 | base_color << 16 | pattern << 8 | base)`.
const COMMON_TROPICAL_FISH: [i32; 22] = [
    0x0001_0001, 0x0700_0101, 0x0708_0100, 0x0700_0401, 0x040B_0100, 0x0001_0200, 0x0603_0401,
    0x0A04_0501, 0x0E00_0201, 0x0400_0101, 0x070E_0500, 0x0100_0001, 0x0906_0300, 0x0503_0101,
    0x0E00_0000, 0x080E_0200, 0x0100_0100, 0x0004_0000, 0x0E00_0001, 0x0700_0301, 0x0009_0300,
    0x0409_0400,
];

/// Exact vanilla `Mob.populateDefaultEquipmentSlots` armor population.
fn populate_mob_armor(eq: &mut MobEquip, diff: DifficultyInstance, rng: &mut u64, l: &FinalizeLut) {
    if next_f32(rng) >= 0.15 * diff.special_multiplier() {
        return;
    }
    let mut tier = next_int(rng, 3) as usize; // 0=leather, 1=copper, 2=golden
    for _ in 0..3 {
        if next_f32(rng) < 0.1087 {
            tier = (tier + 1).min(5);
        }
    }
    let partial_chance = if diff.base == 3 { 0.10_f32 } else { 0.25_f32 };
    for (idx, &slot) in ARMOR_POPULATION_SLOTS.iter().enumerate() {
        if idx > 0 && next_f32(rng) < partial_chance {
            break;
        }
        if eq.slots[slot].is_empty() {
            let id = l.armor[tier][idx];
            if id != 0 {
                eq.set_slot(slot, Stack::new(id, 1));
            }
        }
    }
}

/// Approximates vanilla `EnchantmentsByCostWithDifficulty(ON_MOB_SPAWN_EQUIPMENT, 5, 17)`.
pub fn enchant_spawned_stack(st: &mut Stack, slot: usize, diff: DifficultyInstance, rng: &mut u64) {
    if st.is_empty() {
        return;
    }
    let cost = 5 + ((next_int(rng, 18) as f32) * diff.special_multiplier()) as i32;
    let lvl_std = if cost >= 20 { 3 } else if cost >= 12 { 2 } else { 1 };
    let ic = crate::combat_data::item(st.item);
    if slot == SLOT_MAINHAND {
        if ic.is_bow() {
            let r = next_int(rng, 10);
            if r < 6 {
                add_enchantment(st, "minecraft:power", lvl_std.min(4));
            } else if r < 8 {
                add_enchantment(st, "minecraft:punch", (lvl_std - 1).max(1).min(2));
            } else if r == 8 {
                add_enchantment(st, "minecraft:flame", 1);
            } else {
                add_enchantment(st, "minecraft:unbreaking", lvl_std.min(3));
            }
        } else if ic.is_crossbow() {
            let r = next_int(rng, 4);
            match r {
                0 => add_enchantment(st, "minecraft:quick_charge", lvl_std.min(2)),
                1 => add_enchantment(st, "minecraft:piercing", lvl_std.min(3)),
                2 => add_enchantment(st, "minecraft:multishot", 1),
                _ => add_enchantment(st, "minecraft:unbreaking", lvl_std.min(3)),
            }
        } else if ic.is_trident() {
            if next_int(rng, 2) == 0 {
                add_enchantment(st, "minecraft:impaling", lvl_std.min(3));
            } else {
                add_enchantment(st, "minecraft:unbreaking", lvl_std.min(3));
            }
        } else {
            let r = next_int(rng, 10);
            if r < 5 {
                add_enchantment(st, "minecraft:sharpness", lvl_std.min(4));
            } else if r < 7 {
                add_enchantment(st, "minecraft:knockback", (lvl_std - 1).max(1).min(2));
            } else if r == 7 {
                add_enchantment(st, "minecraft:fire_aspect", 1);
            } else {
                add_enchantment(st, "minecraft:unbreaking", lvl_std.min(3));
            }
        }
    } else {
        let r = next_int(rng, 10);
        if r < 5 {
            add_enchantment(st, "minecraft:protection", lvl_std.min(4));
        } else if r < 7 {
            add_enchantment(st, "minecraft:projectile_protection", lvl_std.min(4));
        } else if r == 7 {
            add_enchantment(st, "minecraft:blast_protection", lvl_std.min(3));
        } else if r == 8 {
            add_enchantment(st, "minecraft:fire_protection", lvl_std.min(3));
        } else if slot == SLOT_FEET {
            add_enchantment(st, "minecraft:feather_falling", lvl_std.min(3));
        } else {
            add_enchantment(st, "minecraft:unbreaking", lvl_std.min(3));
        }
    }
}

fn populate_default_enchants(eq: &mut MobEquip, diff: DifficultyInstance, rng: &mut u64) {
    let sm = diff.special_multiplier();
    if sm <= 0.0 {
        return;
    }
    if !eq.slots[SLOT_MAINHAND].is_empty() && next_f32(rng) < 0.25 * sm {
        enchant_spawned_stack(&mut eq.slots[SLOT_MAINHAND], SLOT_MAINHAND, diff, rng);
        eq.dirty_mask |= 1 << SLOT_MAINHAND;
    }
    for slot in SLOT_FEET..=SLOT_HEAD {
        if !eq.slots[slot].is_empty() && next_f32(rng) < 0.5 * sm {
            enchant_spawned_stack(&mut eq.slots[slot], slot, diff, rng);
            eq.dirty_mask |= 1 << slot;
        }
    }
}

/// Applies exact vanilla 26.3 `Mob.finalizeSpawn` to a newly spawned mob:
/// left-handedness, random armor & weapons, spawn enchantments, biome/color variants,
/// slime sizes, baby rolls, and optional jockey/rider companion descriptors.
pub fn finalize_mob_spawn(
    mob: &mut MobState,
    biome_id: u8,
    diff: DifficultyInstance,
    natural_spawn: bool,
    group_index: i32,
) -> Option<ExtraMount> {
    let l = lut();
    let prof = profile(mob.ty);
    let name = rine_data::get()
        .entities
        .list
        .get(mob.ty as usize)
        .map_or("", |e| e.name.as_str());
    let brow = l.biomes.get(biome_id as usize).copied().unwrap_or(l.biomes[0]);
    let mut rng_val = mob.rng;
    let rng = &mut rng_val;

    // `Mob.finalizeSpawn`: 5% left-handed
    mob.left_handed = next_f32(rng) < 0.05;

    let mut extra_mount: Option<ExtraMount> = None;

    match name {
        "zombie" | "husk" | "zombie_villager" => {
            let sm = diff.special_multiplier();
            let mut eq = MobEquip::default();
            eq.can_pick_up_loot = next_f32(rng) < 0.55 * sm;
            if !mob.is_baby && next_f32(rng) < 0.05 {
                mob.is_baby = true;
                mob.sent_is_baby = true;
                if natural_spawn && next_f32(rng) < 0.05 && l.chicken_ty != 0 {
                    extra_mount = Some(ExtraMount {
                        ty: l.chicken_ty,
                        companion_is_vehicle: true,
                        force_baby: false,
                        mainhand_override: 0,
                    });
                }
            }
            populate_mob_armor(&mut eq, diff, rng, l);
            let weapon_chance = if diff.base == 3 { 0.05_f32 } else { 0.01_f32 };
            if next_f32(rng) < weapon_chance {
                let w = match next_int(rng, 6) {
                    0 => l.iron_sword,
                    1 => l.iron_spear,
                    _ => l.iron_shovel,
                };
                if w != 0 {
                    eq.set_slot(SLOT_MAINHAND, Stack::new(w, 1));
                }
            }
            populate_default_enchants(&mut eq, diff, rng);
            // Leader zombie bonus (`Zombie.handleAttributes`): 5% * sm -> 2x..4x max HP
            if next_f32(rng) < sm * 0.05 {
                let bonus = 1.0 + next_f32(rng) * 3.0;
                mob.max_health = (mob.max_health * (1.0 + bonus)).min(100.0);
                mob.health = mob.max_health;
                mob.sent_health = mob.health;
            }
            if !eq.is_all_empty() || eq.can_pick_up_loot {
                eq.dirty_mask = 0;
                mob.equip = Some(Box::new(eq));
            }
            if name == "zombie_villager" {
                mob.variant = brow.villager_type;
            }
        }
        "drowned" => {
            let sm = diff.special_multiplier();
            let mut eq = MobEquip::default();
            eq.can_pick_up_loot = next_f32(rng) < 0.55 * sm;
            if !mob.is_baby && next_f32(rng) < 0.05 {
                mob.is_baby = true;
                mob.sent_is_baby = true;
            }
            if next_f32(rng) > 0.9 {
                let id = if next_int(rng, 16) < 10 { l.trident } else { l.fishing_rod };
                if id != 0 {
                    eq.set_slot(SLOT_MAINHAND, Stack::new(id, 1));
                }
            }
            if next_f32(rng) < 0.03 && l.nautilus_shell != 0 {
                eq.set_slot(SLOT_OFFHAND, Stack::new(l.nautilus_shell, 1));
                eq.set_guaranteed_drop(SLOT_OFFHAND);
            }
            populate_default_enchants(&mut eq, diff, rng);
            if natural_spawn
                && !mob.is_baby
                && !brow.more_drowned
                && eq.mainhand().item == l.trident
                && l.trident != 0
                && l.zombie_nautilus_ty != 0
                && next_f32(rng) < 0.5
            {
                extra_mount = Some(ExtraMount {
                    ty: l.zombie_nautilus_ty,
                    companion_is_vehicle: true,
                    force_baby: false,
                    mainhand_override: 0,
                });
            }
            if !eq.is_all_empty() || eq.can_pick_up_loot {
                eq.dirty_mask = 0;
                mob.equip = Some(Box::new(eq));
            }
        }
        "zombified_piglin" => {
            let sm = diff.special_multiplier();
            let mut eq = MobEquip::default();
            eq.can_pick_up_loot = next_f32(rng) < 0.55 * sm;
            if !mob.is_baby && next_f32(rng) < 0.05 {
                mob.is_baby = true;
                mob.sent_is_baby = true;
            }
            let w = if next_int(rng, 20) == 0 { l.golden_spear } else { l.golden_sword };
            if w != 0 {
                eq.set_slot(SLOT_MAINHAND, Stack::new(w, 1));
            }
            populate_default_enchants(&mut eq, diff, rng);
            eq.dirty_mask = 0;
            mob.equip = Some(Box::new(eq));
        }
        "skeleton" | "stray" | "bogged" | "parched" => {
            let sm = diff.special_multiplier();
            let mut eq = MobEquip::default();
            eq.can_pick_up_loot = next_f32(rng) < 0.55 * sm;
            populate_mob_armor(&mut eq, diff, rng, l);
            if l.bow != 0 {
                eq.set_slot(SLOT_MAINHAND, Stack::new(l.bow, 1));
            }
            populate_default_enchants(&mut eq, diff, rng);
            eq.dirty_mask = 0;
            mob.equip = Some(Box::new(eq));
        }
        "wither_skeleton" => {
            let mut eq = MobEquip::default();
            if l.stone_sword != 0 {
                eq.set_slot(SLOT_MAINHAND, Stack::new(l.stone_sword, 1));
            }
            eq.dirty_mask = 0;
            mob.equip = Some(Box::new(eq));
        }
        "piglin" => {
            let mut eq = MobEquip::default();
            eq.can_pick_up_loot = true;
            if !mob.is_baby && next_f32(rng) < 0.20 {
                mob.is_baby = true;
                mob.sent_is_baby = true;
            } else if !mob.is_baby {
                let w = if next_f32(rng) < 0.5 {
                    l.crossbow
                } else if next_int(rng, 10) == 0 {
                    l.golden_spear
                } else {
                    l.golden_sword
                };
                if w != 0 {
                    eq.set_slot(SLOT_MAINHAND, Stack::new(w, 1));
                }
                for (pi, &slot) in ARMOR_POPULATION_SLOTS.iter().enumerate() {
                    if next_f32(rng) < 0.10 {
                        let id = l.armor[2][pi]; // golden armor tier = 2
                        if id != 0 {
                            eq.set_slot(slot, Stack::new(id, 1));
                        }
                    }
                }
            }
            populate_default_enchants(&mut eq, diff, rng);
            eq.dirty_mask = 0;
            mob.equip = Some(Box::new(eq));
        }
        "piglin_brute" => {
            let mut eq = MobEquip::default();
            if l.golden_axe != 0 {
                eq.set_slot(SLOT_MAINHAND, Stack::new(l.golden_axe, 1));
            }
            eq.dirty_mask = 0;
            mob.equip = Some(Box::new(eq));
        }
        "pillager" => {
            let mut eq = MobEquip::default();
            if l.crossbow != 0 {
                let mut cb = Stack::new(l.crossbow, 1);
                if next_int(rng, 300) == 0 {
                    add_enchantment(&mut cb, "minecraft:piercing", 1);
                }
                eq.set_slot(SLOT_MAINHAND, cb);
            }
            populate_default_enchants(&mut eq, diff, rng);
            eq.dirty_mask = 0;
            mob.equip = Some(Box::new(eq));
        }
        "vindicator" => {
            let mut eq = MobEquip::default();
            if l.iron_axe != 0 {
                eq.set_slot(SLOT_MAINHAND, Stack::new(l.iron_axe, 1));
            }
            populate_default_enchants(&mut eq, diff, rng);
            eq.dirty_mask = 0;
            mob.equip = Some(Box::new(eq));
        }
        "vex" => {
            let mut eq = MobEquip::default();
            if l.iron_sword != 0 {
                eq.set_slot(SLOT_MAINHAND, Stack::new(l.iron_sword, 1));
                eq.set_drop_chance(SLOT_MAINHAND, 0.0);
            }
            populate_default_enchants(&mut eq, diff, rng);
            eq.dirty_mask = 0;
            mob.equip = Some(Box::new(eq));
        }
        "illusioner" => {
            let mut eq = MobEquip::default();
            if l.bow != 0 {
                eq.set_slot(SLOT_MAINHAND, Stack::new(l.bow, 1));
            }
            eq.dirty_mask = 0;
            mob.equip = Some(Box::new(eq));
        }
        "spider" => {
            if natural_spawn && next_int(rng, 100) == 0 && l.skeleton_ty != 0 {
                extra_mount = Some(ExtraMount {
                    ty: l.skeleton_ty,
                    companion_is_vehicle: false,
                    force_baby: false,
                    mainhand_override: 0,
                });
            }
        }
        "slime" | "magma_cube" => {
            let mut scale = next_int(rng, 3);
            if scale < 2 && next_f32(rng) < 0.5 * diff.special_multiplier() {
                scale += 1;
            }
            let sz = (1u8 << (scale as u8)).clamp(1, 4);
            mob.set_slime_size(sz);
            mob.sent_health = mob.health;
        }
        "sheep" => {
            mob.variant = random_sheep_color(brow.sheep_climate, rng);
        }
        "cow" => {
            mob.variant = brow.cow_variant;
        }
        "pig" => {
            mob.variant = brow.pig_variant;
        }
        "chicken" => {
            mob.variant = brow.chicken_variant;
        }
        "frog" => {
            mob.variant = brow.frog_variant;
        }
        "wolf" => {
            mob.variant = brow.wolf_variant;
        }
        "fox" => {
            mob.variant = i32::from(brow.fox_is_snow);
            let mut eq = MobEquip::default();
            eq.can_pick_up_loot = true;
            if next_f32(rng) < 0.20 {
                let odds = next_f32(rng);
                let idx = if odds < 0.05 {
                    0
                } else if odds < 0.20 {
                    1
                } else if odds < 0.40 {
                    if next_int(rng, 2) == 0 { 2 } else { 3 }
                } else if odds < 0.60 {
                    4
                } else if odds < 0.80 {
                    5
                } else {
                    6
                };
                let id = l.fox_items[idx];
                if id != 0 {
                    eq.set_slot(SLOT_MAINHAND, Stack::new(id, 1));
                }
            }
            eq.dirty_mask = 0;
            mob.equip = Some(Box::new(eq));
        }
        "rabbit" => {
            mob.variant = match brow.rabbit_climate {
                2 => 4, // gold (desert)
                1 => if next_int(rng, 10) < 8 { 1 } else { 3 }, // white / white_splotched (snowy)
                _ => {
                    let r = next_int(rng, 100);
                    if r < 50 { 0 } else if r < 90 { 5 } else { 2 } // brown / salt / black
                }
            };
        }
        "cat" => {
            // Vanilla `Cat.finalizeSpawn`: during full moon (`moon_brightness > 0.9`), 50% chance to spawn `all_black`.
            if diff.moon_brightness > 0.9 && next_f32(rng) < 0.5 {
                let all_black = rine_data::get()
                    .registries
                    .synced("minecraft:cat_variant")
                    .entries
                    .iter()
                    .position(|n| n.ends_with("all_black"))
                    .map(|i| i as i32)
                    .unwrap_or(10);
                mob.variant = all_black;
            } else {
                mob.variant = next_int(rng, l.cat_variant_count);
            }
        }
        "parrot" => {
            mob.variant = next_int(rng, 5);
        }
        "axolotl" => {
            mob.variant = if next_int(rng, 1200) == 0 { 4 } else { next_int(rng, 4) };
        }
        "horse" => {
            let color = next_int(rng, 7);
            let markings = next_int(rng, 5);
            mob.variant = (markings << 8) | color;
        }
        "llama" | "trader_llama" => {
            mob.variant = next_int(rng, 4);
        }
        "salmon" => {
            // Exact 26.3 Salmon.finalizeSpawn: small 30%, medium 50%, large 20%
            let r = next_f32(rng);
            mob.variant = if r < 0.30 { 0 } else if r < 0.80 { 1 } else { 2 };
        }
        "tropical_fish" => {
            if next_f32(rng) < 0.90 {
                mob.variant = COMMON_TROPICAL_FISH[next_int(rng, COMMON_TROPICAL_FISH.len() as i32) as usize];
            } else {
                let base = next_int(rng, 2);
                let pat = next_int(rng, 6);
                let bc = next_int(rng, 15);
                let pc = next_int(rng, 15);
                mob.variant = (pc << 24) | (bc << 16) | (pat << 8) | base;
            }
        }
        "villager" => {
            mob.variant = brow.villager_type;
            if let Some(m) = mob.merchant.as_deref_mut() {
                m.data.vtype = brow.villager_type as u8;
                m.data_finalized = true;
            }
        }
        "strider" => {
            if natural_spawn && !mob.is_baby {
                if next_int(rng, 30) == 0 && l.zombified_piglin_ty != 0 {
                    extra_mount = Some(ExtraMount {
                        ty: l.zombified_piglin_ty,
                        companion_is_vehicle: false,
                        force_baby: false,
                        mainhand_override: l.warped_fungus_stick,
                    });
                } else if next_int(rng, 10) == 0 && l.strider_ty != 0 {
                    extra_mount = Some(ExtraMount {
                        ty: l.strider_ty,
                        companion_is_vehicle: false,
                        force_baby: true,
                        mainhand_override: 0,
                    });
                }
            }
        }
        _ => {}
    }

    // AgeableMob pack baby spawn (`AgeableMob.finalizeSpawn`: 5% baby after group leader)
    if natural_spawn
        && group_index > 0
        && !mob.is_baby
        && prof.uses_age_nbt
        && prof.archetype != MobArchetype::Slime
        && next_f32(rng) <= 0.05
    {
        mob.is_baby = true;
        mob.baby_age = -24_000;
        mob.sent_is_baby = true;
    }

    mob.rng = rng_val;
    mob.sent_variant_hash = mob.variant_meta_hash();
    extra_mount
}
