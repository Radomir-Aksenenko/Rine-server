//! Precomputed combat, armor, weapon, consumable-effect, and damage-rule tables
//! derived from vanilla 26.3 (`ArmorMaterials`, `ToolMaterial`, `Items`,
//! `CombatRules`, `DamageTypeTagsProvider`, `Consumables`, `DamageSource`).
//!
//! All per-item lookups are O(1) indexed by `item_id: u32` via a single
//! `OnceLock` table built once at startup, with zero heap allocations on tick.

use crate::components;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use std::sync::OnceLock;

/// Entity vulnerability bitflags (`EntityTypeTags.SENSITIVE_TO_*`).
pub const VULN_SMITE: u8 = 1 << 0;
pub const VULN_ARTHROPOD: u8 = 1 << 1;
pub const VULN_IMPALING: u8 = 1 << 2;

/// Bit flags on `ItemCombat`.
const F_SWORD: u16 = 1 << 0;
const F_SHIELD: u16 = 1 << 1;
const F_DISABLES_SHIELD: u16 = 1 << 2;
const F_TOTEM: u16 = 1 << 3;
const F_BOW: u16 = 1 << 4;
const F_ARROW: u16 = 1 << 5;
const F_SNOWBALL: u16 = 1 << 6;
const F_EGG: u16 = 1 << 7;
const F_ENDER_PEARL: u16 = 1 << 8;
const F_CROSSBOW: u16 = 1 << 9;
const F_TRIDENT: u16 = 1 << 10;
const F_MACE: u16 = 1 << 11;
const F_SPEAR: u16 = 1 << 12;

/// Precomputed combat & equipment attributes for one item type.
#[derive(Clone, Copy, Debug, Default)]
pub struct ItemCombat {
    /// Mainhand `ATTACK_DAMAGE` modifier (`ADD_VALUE` on top of player base 1.0).
    attack_damage_mod: f32,
    /// Mainhand `ATTACK_SPEED` modifier (`ADD_VALUE` on top of player base 4.0).
    attack_speed_mod: f32,
    /// Armor slot index in player inventory (`5` head, `6` chest, `7` legs, `8` feet, `0` none).
    armor_slot: u8,
    /// `ARMOR` defense value when worn in `armor_slot`.
    armor: f32,
    /// `ARMOR_TOUGHNESS` value when worn in `armor_slot`.
    toughness: f32,
    /// `KNOCKBACK_RESISTANCE` value when worn in `armor_slot`.
    knockback_res: f32,
    flags: u16,
}

impl ItemCombat {
    #[inline]
    pub const fn attack_damage_mod(self) -> f32 {
        self.attack_damage_mod
    }

    #[inline]
    pub const fn attack_speed_mod(self) -> f32 {
        self.attack_speed_mod
    }

    #[inline]
    pub const fn armor_slot(self) -> u8 {
        self.armor_slot
    }

    #[inline]
    pub const fn armor(self) -> f32 {
        self.armor
    }

    #[inline]
    pub const fn toughness(self) -> f32 {
        self.toughness
    }

    #[inline]
    pub const fn knockback_res(self) -> f32 {
        self.knockback_res
    }

    #[inline]
    pub const fn is_sword(self) -> bool {
        self.flags & F_SWORD != 0
    }

    #[inline]
    pub const fn is_shield(self) -> bool {
        self.flags & F_SHIELD != 0
    }

    #[inline]
    pub const fn disables_shield(self) -> bool {
        self.flags & F_DISABLES_SHIELD != 0
    }

    #[inline]
    pub const fn is_totem(self) -> bool {
        self.flags & F_TOTEM != 0
    }

    #[inline]
    pub const fn is_bow(self) -> bool {
        self.flags & F_BOW != 0
    }

    #[inline]
    pub const fn is_arrow(self) -> bool {
        self.flags & F_ARROW != 0
    }

    #[inline]
    pub const fn is_snowball(self) -> bool {
        self.flags & F_SNOWBALL != 0
    }

    #[inline]
    pub const fn is_egg(self) -> bool {
        self.flags & F_EGG != 0
    }

    #[inline]
    pub const fn is_ender_pearl(self) -> bool {
        self.flags & F_ENDER_PEARL != 0
    }

    #[inline]
    pub const fn is_crossbow(self) -> bool {
        self.flags & F_CROSSBOW != 0
    }

    #[inline]
    pub const fn is_trident(self) -> bool {
        self.flags & F_TRIDENT != 0
    }

    #[inline]
    pub const fn is_mace(self) -> bool {
        self.flags & F_MACE != 0
    }

    #[inline]
    pub const fn is_spear(self) -> bool {
        self.flags & F_SPEAR != 0
    }
}

/// Vanilla `MaceItem.canSmashAttack`: `fallDistance > 1.5 && !isFallFlying`.
#[inline]
pub fn mace_can_smash(fall_distance: f64, fall_flying: bool) -> bool {
    fall_distance > 1.5 && !fall_flying
}

/// Vanilla `MaceItem.getAttackDamageBonus` + `Enchantments.DENSITY` (`0.5 * level * fallDistance`).
#[inline]
pub fn mace_smash_bonus(fall_distance: f64, density_lvl: u8) -> f32 {
    if fall_distance <= 1.5 {
        return 0.0;
    }
    let base = if fall_distance <= 3.0 {
        4.0 * fall_distance
    } else if fall_distance <= 8.0 {
        12.0 + 2.0 * (fall_distance - 3.0)
    } else {
        22.0 + (fall_distance - 8.0)
    };
    let density = 0.5 * f64::from(density_lvl) * fall_distance;
    (base + density) as f32
}

/// Vanilla `MaceItem.getKnockbackPower`: `(3.5 - dist) * 0.7 * (fall > 5 ? 2 : 1) * (1 - kb_res)`.
#[inline]
pub fn mace_knockback_power(fall_distance: f64, dist: f64, target_kb_res: f64) -> f64 {
    let mult = if fall_distance > 5.0 { 2.0 } else { 1.0 };
    (3.5 - dist) * 0.7 * mult * (1.0 - target_kb_res.clamp(0.0, 1.0))
}

/// Vanilla `Enchantments.WIND_BURST` (`LevelBasedValue.lookup([1.2, 1.75, 2.2], perLevel(1.5, 0.35))`).
#[inline]
pub fn wind_burst_knockback_mult(level: u8) -> f32 {
    match level {
        0 => 0.0,
        1 => 1.2,
        2 => 1.75,
        3 => 2.2,
        l => 1.5 + 0.35 * (l.saturating_sub(1)) as f32,
    }
}

/// Vanilla 26.3 `Item.Properties.spear` defaults (`Items.java:2471-2494`).
#[derive(Clone, Copy, Debug)]
pub struct SpearDefaults {
    pub delay_ticks: i32,
    pub contact_cooldown_ticks: i32,
    pub dismount_max_ticks: i32,
    pub dismount_min_speed: f32,
    pub knockback_max_ticks: i32,
    pub knockback_min_speed: f32,
    pub damage_max_ticks: i32,
    pub damage_min_rel_speed: f32,
    pub damage_multiplier: f32,
    pub is_wood: bool,
}

/// Vanilla 26.3 spear parameters by item id (`Items.java:2471-2494`), `None` for non-spears.
pub fn spear_defaults(item_id: u32) -> Option<SpearDefaults> {
    if !item(item_id).is_spear() {
        return None;
    }
    let name = rine_data::get().items.get(item_id)?.name.as_str();
    let short = name.strip_prefix("minecraft:").unwrap_or(name);
    let mk = |mult: f32, delay: f32, dm_t: f32, dm_s: f32, kb_t: f32, kb_s: f32, dmg_t: f32, dmg_s: f32, is_wood: bool| SpearDefaults {
        delay_ticks: (delay * 20.0) as i32,
        contact_cooldown_ticks: 10,
        dismount_max_ticks: (dm_t * 20.0) as i32,
        dismount_min_speed: dm_s,
        knockback_max_ticks: (kb_t * 20.0) as i32,
        knockback_min_speed: kb_s,
        damage_max_ticks: (dmg_t * 20.0) as i32,
        damage_min_rel_speed: dmg_s,
        damage_multiplier: mult,
        is_wood,
    };
    match short {
        "wooden_spear" => Some(mk(0.7, 0.75, 5.0, 14.0, 10.0, 5.1, 15.0, 4.6, true)),
        "stone_spear" => Some(mk(0.82, 0.7, 4.5, 13.0, 9.0, 5.1, 13.75, 4.6, false)),
        "copper_spear" => Some(mk(0.82, 0.65, 4.0, 12.0, 8.25, 5.1, 12.5, 4.6, false)),
        "iron_spear" => Some(mk(0.95, 0.6, 2.5, 11.0, 6.75, 5.1, 11.25, 4.6, false)),
        "golden_spear" => Some(mk(0.7, 0.7, 3.5, 13.0, 8.5, 5.1, 13.75, 4.6, false)),
        "diamond_spear" => Some(mk(1.075, 0.5, 3.0, 10.0, 6.5, 5.1, 10.0, 4.6, false)),
        "netherite_spear" => Some(mk(1.2, 0.4, 2.5, 9.0, 5.5, 5.1, 8.75, 4.6, false)),
        _ => None,
    }
}

/// Vanilla `KineticWeapon.damageEntities`: `baseDamage + floor(relativeSpeed * damageMultiplier)`.
#[inline]
pub fn spear_kinetic_damage(base_damage: f32, relative_speed: f64, damage_multiplier: f32) -> f32 {
    base_damage + (relative_speed * f64::from(damage_multiplier)).floor() as f32
}

/// Vanilla `BowItem.getPowerForTime(int timeHeld)`.
#[inline]
pub fn bow_power_for_time(ticks: u32) -> f32 {
    let mut f = ticks as f32 / 20.0;
    f = (f * f + f * 2.0) / 3.0;
    f.min(1.0)
}

/// One status effect granted upon finishing a consumable item (`Consumables.java`).
#[derive(Clone, Copy, Debug)]
pub struct ConsumeEffectEntry {
    pub effect_id: &'static str,
    pub duration: i32,
    pub amplifier: i32,
    pub probability: f32,
}

/// Consumable side effects besides nutrition/saturation (`Consumables.java`).
#[derive(Clone, Copy, Debug)]
pub struct ConsumeSpec {
    pub effects: &'static [ConsumeEffectEntry],
    pub clear_all: bool,
    pub remove_effect: Option<&'static str>,
    pub remainder_item: u32,
    pub drink_ticks: u32,
    pub is_drink: bool,
    pub drink_sound: &'static str,
}

struct CombatLut {
    items: Vec<ItemCombat>,
    consume: Vec<Option<ConsumeSpec>>,
    block_xp: Vec<(u8, u8)>,
    mob_xp: Vec<(u8, u8)>,
    entity_vuln: Vec<u8>,
}

static LUT: OnceLock<CombatLut> = OnceLock::new();

const GOLDEN_APPLE_FX: &[ConsumeEffectEntry] = &[
    ConsumeEffectEntry { effect_id: "minecraft:regeneration", duration: 100, amplifier: 1, probability: 1.0 },
    ConsumeEffectEntry { effect_id: "minecraft:absorption", duration: 2400, amplifier: 0, probability: 1.0 },
];

const ENCHANTED_GOLDEN_APPLE_FX: &[ConsumeEffectEntry] = &[
    ConsumeEffectEntry { effect_id: "minecraft:regeneration", duration: 400, amplifier: 1, probability: 1.0 },
    ConsumeEffectEntry { effect_id: "minecraft:resistance", duration: 6000, amplifier: 0, probability: 1.0 },
    ConsumeEffectEntry { effect_id: "minecraft:fire_resistance", duration: 6000, amplifier: 0, probability: 1.0 },
    ConsumeEffectEntry { effect_id: "minecraft:absorption", duration: 2400, amplifier: 3, probability: 1.0 },
];

const ROTTEN_FLESH_FX: &[ConsumeEffectEntry] = &[
    ConsumeEffectEntry { effect_id: "minecraft:hunger", duration: 600, amplifier: 0, probability: 0.8 },
];

const RAW_CHICKEN_FX: &[ConsumeEffectEntry] = &[
    ConsumeEffectEntry { effect_id: "minecraft:hunger", duration: 600, amplifier: 0, probability: 0.3 },
];

const SPIDER_EYE_FX: &[ConsumeEffectEntry] = &[
    ConsumeEffectEntry { effect_id: "minecraft:poison", duration: 100, amplifier: 0, probability: 1.0 },
];

const POISONOUS_POTATO_FX: &[ConsumeEffectEntry] = &[
    ConsumeEffectEntry { effect_id: "minecraft:poison", duration: 100, amplifier: 0, probability: 0.6 },
];

const PUFFERFISH_FX: &[ConsumeEffectEntry] = &[
    ConsumeEffectEntry { effect_id: "minecraft:poison", duration: 1200, amplifier: 1, probability: 1.0 },
    ConsumeEffectEntry { effect_id: "minecraft:hunger", duration: 300, amplifier: 2, probability: 1.0 },
    ConsumeEffectEntry { effect_id: "minecraft:nausea", duration: 300, amplifier: 0, probability: 1.0 },
];

fn build_lut() -> CombatLut {
    let data = rine_data::get();
    let bowl_id = data.items.by_name("bowl").map(|i| i.id).unwrap_or(0);
    let bucket_id = data.items.by_name("bucket").map(|i| i.id).unwrap_or(0);
    let bottle_id = data.items.by_name("glass_bottle").map(|i| i.id).unwrap_or(0);

    let mut items = Vec::with_capacity(data.items.items.len());
    let mut consume = Vec::with_capacity(data.items.items.len());

    for info in &data.items.items {
        let short = info.name.strip_prefix("minecraft:").unwrap_or(&info.name);
        items.push(classify_item(short));
        consume.push(classify_consume(short, bowl_id, bucket_id, bottle_id));
    }

    // Block XP ranges (`Blocks.java` `DropExperienceBlock`, `RedStoneOreBlock`, `SpawnerBlock`, `Sculk*`)
    let mut block_xp = Vec::with_capacity(data.blocks.states.len());
    for s in 0..data.blocks.states.len() {
        let name = data.blocks.block_of(s as u16).name.as_str();
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        let range = match short {
            "coal_ore" | "deepslate_coal_ore" => (0, 2),
            "nether_gold_ore" => (0, 1),
            "lapis_ore" | "deepslate_lapis_ore" | "nether_quartz_ore" => (2, 5),
            "diamond_ore" | "deepslate_diamond_ore" | "emerald_ore" | "deepslate_emerald_ore" => (3, 7),
            "redstone_ore" | "deepslate_redstone_ore" => (1, 5),
            "spawner" => (15, 43),
            "sculk" => (1, 1),
            "sculk_catalyst" | "sculk_sensor" | "calibrated_sculk_sensor" | "sculk_shrieker" => (5, 5),
            _ => (0, 0),
        };
        block_xp.push(range);
    }

    // Mob base XP reward ranges (`Mob.java`, `Monster.java`, `Animal.java`)
    let mut mob_xp = Vec::with_capacity(data.entities.list.len());
    for ent in &data.entities.list {
        let short = ent.name.strip_prefix("minecraft:").unwrap_or(&ent.name);
        let range = match short {
            "blaze" | "guardian" | "elder_guardian" | "evoker" => (10, 10),
            "ravager" | "piglin_brute" => (20, 20),
            "wither" => (50, 50),
            "ender_dragon" => (255, 255),
            "zombie" | "skeleton" | "creeper" | "spider" | "cave_spider" | "enderman" | "witch"
            | "drowned" | "husk" | "stray" | "bogged" | "parched" | "pillager" | "vindicator"
            | "slime" | "magma_cube" | "phantom" | "silverfish" | "endermite" | "ghast" | "shulker"
            | "breeze" | "warden" | "piglin" | "zombified_piglin" | "hoglin" | "zoglin"
            | "wither_skeleton" | "vex" | "creaking" | "zombie_villager" => (5, 5),
            "cow" | "pig" | "sheep" | "chicken" | "rabbit" | "horse" | "donkey" | "mule"
            | "llama" | "trader_llama" | "fox" | "wolf" | "cat" | "ocelot" | "parrot"
            | "polar_bear" | "panda" | "turtle" | "bee" | "goat" | "axolotl" | "frog"
            | "camel" | "sniffer" | "armadillo" | "mooshroom" | "squid" | "glow_squid"
            | "cod" | "salmon" | "pufferfish" | "tropical_fish" | "dolphin" | "strider" => (1, 3),
            _ => (0, 0),
        };
        mob_xp.push(range);
    }

    let mut entity_vuln = vec![0u8; data.entities.list.len()];
    for (tag_name, bit) in [
        ("minecraft:sensitive_to_smite", VULN_SMITE),
        ("minecraft:sensitive_to_bane_of_arthropods", VULN_ARTHROPOD),
        ("minecraft:sensitive_to_impaling", VULN_IMPALING),
    ] {
        if let Some(entries) = data.registries.tag("minecraft:entity_type", tag_name) {
            for entry in entries {
                let short = entry.strip_prefix("minecraft:").unwrap_or(entry);
                if let Some(id) = data.entities.id(short) {
                    if let Some(slot) = entity_vuln.get_mut(id as usize) {
                        *slot |= bit;
                    }
                }
            }
        }
    }

    CombatLut { items, consume, block_xp, mob_xp, entity_vuln }
}

fn classify_item(n: &str) -> ItemCombat {
    let mut c = ItemCombat::default();

    // Weapons & tools (`Items.java` + `ToolMaterial.java` + `TridentItem.java` + `MaceItem.java`)
    match n {
        // Swords (baseline 3.0 + material bonus, speed -2.4)
        "wooden_sword" | "golden_sword" => { c.attack_damage_mod = 3.0; c.attack_speed_mod = -2.4; c.flags |= F_SWORD; }
        "stone_sword" | "copper_sword" => { c.attack_damage_mod = 4.0; c.attack_speed_mod = -2.4; c.flags |= F_SWORD; }
        "iron_sword" => { c.attack_damage_mod = 5.0; c.attack_speed_mod = -2.4; c.flags |= F_SWORD; }
        "diamond_sword" => { c.attack_damage_mod = 6.0; c.attack_speed_mod = -2.4; c.flags |= F_SWORD; }
        "netherite_sword" => { c.attack_damage_mod = 7.0; c.attack_speed_mod = -2.4; c.flags |= F_SWORD; }

        // Axes (all disable shield for 5.0s = 100 ticks)
        "wooden_axe" => { c.attack_damage_mod = 6.0; c.attack_speed_mod = -3.2; c.flags |= F_DISABLES_SHIELD; }
        "golden_axe" => { c.attack_damage_mod = 6.0; c.attack_speed_mod = -3.0; c.flags |= F_DISABLES_SHIELD; }
        "stone_axe" | "copper_axe" => { c.attack_damage_mod = 8.0; c.attack_speed_mod = -3.2; c.flags |= F_DISABLES_SHIELD; }
        "iron_axe" => { c.attack_damage_mod = 8.0; c.attack_speed_mod = -3.1; c.flags |= F_DISABLES_SHIELD; }
        "diamond_axe" => { c.attack_damage_mod = 8.0; c.attack_speed_mod = -3.0; c.flags |= F_DISABLES_SHIELD; }
        "netherite_axe" => { c.attack_damage_mod = 9.0; c.attack_speed_mod = -3.0; c.flags |= F_DISABLES_SHIELD; }

        // Pickaxes (baseline 1.0 + material bonus, speed -2.8)
        "wooden_pickaxe" | "golden_pickaxe" => { c.attack_damage_mod = 1.0; c.attack_speed_mod = -2.8; }
        "stone_pickaxe" | "copper_pickaxe" => { c.attack_damage_mod = 2.0; c.attack_speed_mod = -2.8; }
        "iron_pickaxe" => { c.attack_damage_mod = 3.0; c.attack_speed_mod = -2.8; }
        "diamond_pickaxe" => { c.attack_damage_mod = 4.0; c.attack_speed_mod = -2.8; }
        "netherite_pickaxe" => { c.attack_damage_mod = 5.0; c.attack_speed_mod = -2.8; }

        // Shovels (baseline 1.5 + material bonus, speed -3.0)
        "wooden_shovel" | "golden_shovel" => { c.attack_damage_mod = 1.5; c.attack_speed_mod = -3.0; }
        "stone_shovel" | "copper_shovel" => { c.attack_damage_mod = 2.5; c.attack_speed_mod = -3.0; }
        "iron_shovel" => { c.attack_damage_mod = 3.5; c.attack_speed_mod = -3.0; }
        "diamond_shovel" => { c.attack_damage_mod = 4.5; c.attack_speed_mod = -3.0; }
        "netherite_shovel" => { c.attack_damage_mod = 5.5; c.attack_speed_mod = -3.0; }

        // Hoes (damage mod 0.0, speeds vary by tier)
        "wooden_hoe" | "golden_hoe" => { c.attack_speed_mod = -3.0; }
        "stone_hoe" | "copper_hoe" => { c.attack_speed_mod = -2.0; }
        "iron_hoe" => { c.attack_speed_mod = -1.0; }
        "diamond_hoe" | "netherite_hoe" => {}

        // Spears (26.3 `Item.Properties.spear`: `Items.java:2471-2493`, `Item.java:565`: `1.0 / attackDuration - 4.0`)
        "wooden_spear" => { c.attack_damage_mod = 0.0; c.attack_speed_mod = 1.0 / 0.65 - 4.0; c.flags |= F_SPEAR; }
        "golden_spear" => { c.attack_damage_mod = 0.0; c.attack_speed_mod = 1.0 / 0.95 - 4.0; c.flags |= F_SPEAR; }
        "stone_spear" => { c.attack_damage_mod = 1.0; c.attack_speed_mod = 1.0 / 0.75 - 4.0; c.flags |= F_SPEAR; }
        "copper_spear" => { c.attack_damage_mod = 1.0; c.attack_speed_mod = 1.0 / 0.85 - 4.0; c.flags |= F_SPEAR; }
        "iron_spear" => { c.attack_damage_mod = 2.0; c.attack_speed_mod = 1.0 / 0.95 - 4.0; c.flags |= F_SPEAR; }
        "diamond_spear" => { c.attack_damage_mod = 3.0; c.attack_speed_mod = 1.0 / 1.05 - 4.0; c.flags |= F_SPEAR; }
        "netherite_spear" => { c.attack_damage_mod = 4.0; c.attack_speed_mod = 1.0 / 1.15 - 4.0; c.flags |= F_SPEAR; }

        // Trident & Mace
        "trident" => { c.attack_damage_mod = 8.0; c.attack_speed_mod = -2.9; c.flags |= F_TRIDENT; }
        "mace" => { c.attack_damage_mod = 5.0; c.attack_speed_mod = -3.4; c.flags |= F_MACE; }

        // Special combat items & projectiles
        "shield" => { c.flags |= F_SHIELD; }
        "totem_of_undying" => { c.flags |= F_TOTEM; }
        "bow" => { c.flags |= F_BOW; }
        "crossbow" => { c.flags |= F_CROSSBOW; }
        "arrow" | "spectral_arrow" | "tipped_arrow" => { c.flags |= F_ARROW; }
        "snowball" => { c.flags |= F_SNOWBALL; }
        "egg" | "brown_egg" | "blue_egg" => { c.flags |= F_EGG; }
        "ender_pearl" => { c.flags |= F_ENDER_PEARL; }

        // Armor (`ArmorMaterials.java`: boots, legs, chest, helm; toughness; knockback_resistance)
        "leather_helmet" => { c.armor_slot = 5; c.armor = 1.0; }
        "leather_chestplate" => { c.armor_slot = 6; c.armor = 3.0; }
        "leather_leggings" => { c.armor_slot = 7; c.armor = 2.0; }
        "leather_boots" => { c.armor_slot = 8; c.armor = 1.0; }

        "copper_helmet" => { c.armor_slot = 5; c.armor = 2.0; }
        "copper_chestplate" => { c.armor_slot = 6; c.armor = 4.0; }
        "copper_leggings" => { c.armor_slot = 7; c.armor = 3.0; }
        "copper_boots" => { c.armor_slot = 8; c.armor = 1.0; }

        "chainmail_helmet" => { c.armor_slot = 5; c.armor = 2.0; }
        "chainmail_chestplate" => { c.armor_slot = 6; c.armor = 5.0; }
        "chainmail_leggings" => { c.armor_slot = 7; c.armor = 4.0; }
        "chainmail_boots" => { c.armor_slot = 8; c.armor = 1.0; }

        "iron_helmet" => { c.armor_slot = 5; c.armor = 2.0; }
        "iron_chestplate" => { c.armor_slot = 6; c.armor = 6.0; }
        "iron_leggings" => { c.armor_slot = 7; c.armor = 5.0; }
        "iron_boots" => { c.armor_slot = 8; c.armor = 2.0; }

        "golden_helmet" => { c.armor_slot = 5; c.armor = 2.0; }
        "golden_chestplate" => { c.armor_slot = 6; c.armor = 5.0; }
        "golden_leggings" => { c.armor_slot = 7; c.armor = 3.0; }
        "golden_boots" => { c.armor_slot = 8; c.armor = 1.0; }

        "turtle_helmet" => { c.armor_slot = 5; c.armor = 2.0; }

        "diamond_helmet" => { c.armor_slot = 5; c.armor = 3.0; c.toughness = 2.0; }
        "diamond_chestplate" => { c.armor_slot = 6; c.armor = 8.0; c.toughness = 2.0; }
        "diamond_leggings" => { c.armor_slot = 7; c.armor = 6.0; c.toughness = 2.0; }
        "diamond_boots" => { c.armor_slot = 8; c.armor = 3.0; c.toughness = 2.0; }

        "netherite_helmet" => { c.armor_slot = 5; c.armor = 3.0; c.toughness = 3.0; c.knockback_res = 0.1; }
        "netherite_chestplate" => { c.armor_slot = 6; c.armor = 8.0; c.toughness = 3.0; c.knockback_res = 0.1; }
        "netherite_leggings" => { c.armor_slot = 7; c.armor = 6.0; c.toughness = 3.0; c.knockback_res = 0.1; }
        "netherite_boots" => { c.armor_slot = 8; c.armor = 3.0; c.toughness = 3.0; c.knockback_res = 0.1; }

        _ => {}
    }

    c
}

fn classify_consume(n: &str, bowl: u32, bucket: u32, bottle: u32) -> Option<ConsumeSpec> {
    let base_food = |effects: &'static [ConsumeEffectEntry], rem: u32| ConsumeSpec {
        effects,
        clear_all: false,
        remove_effect: None,
        remainder_item: rem,
        drink_ticks: 32,
        is_drink: false,
        drink_sound: "minecraft:entity.generic.eat",
    };

    match n {
        "golden_apple" => Some(base_food(GOLDEN_APPLE_FX, 0)),
        "enchanted_golden_apple" => Some(base_food(ENCHANTED_GOLDEN_APPLE_FX, 0)),
        "rotten_flesh" => Some(base_food(ROTTEN_FLESH_FX, 0)),
        "chicken" => Some(base_food(RAW_CHICKEN_FX, 0)),
        "spider_eye" => Some(base_food(SPIDER_EYE_FX, 0)),
        "poisonous_potato" => Some(base_food(POISONOUS_POTATO_FX, 0)),
        "pufferfish" => Some(base_food(PUFFERFISH_FX, 0)),
        "mushroom_stew" | "beetroot_soup" | "rabbit_stew" | "suspicious_stew" => Some(base_food(&[], bowl)),
        "honey_bottle" => Some(ConsumeSpec {
            effects: &[],
            clear_all: false,
            remove_effect: Some("minecraft:poison"),
            remainder_item: bottle,
            drink_ticks: 40,
            is_drink: true,
            drink_sound: "minecraft:item.honey_bottle.drink",
        }),
        "milk_bucket" => Some(ConsumeSpec {
            effects: &[],
            clear_all: true,
            remove_effect: None,
            remainder_item: bucket,
            drink_ticks: 32,
            is_drink: true,
            drink_sound: "minecraft:entity.generic.drink",
        }),
        _ => None,
    }
}

/// O(1) combat & equipment properties for an item id.
#[inline]
pub fn item(item_id: u32) -> ItemCombat {
    let lut = LUT.get_or_init(build_lut);
    lut.items.get(item_id as usize).copied().unwrap_or_default()
}

/// O(1) consumable effect/remainder spec for an item id.
#[inline]
pub fn consume(item_id: u32) -> Option<ConsumeSpec> {
    let lut = LUT.get_or_init(build_lut);
    lut.consume.get(item_id as usize).copied().flatten()
}

/// Vanilla `ExperienceOrb.getExperienceValue(maxValue)` tier splitter.
#[inline]
pub fn xp_orb_split(max_value: i32) -> i32 {
    if max_value >= 2477 {
        2477
    } else if max_value >= 1237 {
        1237
    } else if max_value >= 617 {
        617
    } else if max_value >= 307 {
        307
    } else if max_value >= 149 {
        149
    } else if max_value >= 73 {
        73
    } else if max_value >= 37 {
        37
    } else if max_value >= 17 {
        17
    } else if max_value >= 7 {
        7
    } else if max_value >= 3 {
        3
    } else {
        1
    }
}

/// O(1) rolled block-break XP reward (`DropExperienceBlock`, `RedStoneOreBlock`,
/// `SpawnerBlock`, `Sculk*`). Returns 0 for blocks that drop no XP.
#[inline]
pub fn block_xp_drop(state_id: u16, seed: u64) -> i32 {
    let lut = LUT.get_or_init(build_lut);
    let (lo, hi) = lut.block_xp.get(state_id as usize).copied().unwrap_or((0, 0));
    if hi == 0 {
        return 0;
    }
    if lo == 15 && hi == 43 {
        let a = (seed % 15) as i32;
        let b = ((seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) % 15) as i32;
        return 15 + a + b;
    }
    if lo == hi {
        return lo as i32;
    }
    let span = (hi - lo) as u64 + 1;
    lo as i32 + (seed % span) as i32
}

/// O(1) rolled mob XP reward (`Mob.getBaseExperienceReward`).
#[inline]
pub fn mob_xp_drop(entity_ty: u16, seed: u64) -> i32 {
    let lut = LUT.get_or_init(build_lut);
    let (lo, hi) = lut.mob_xp.get(entity_ty as usize).copied().unwrap_or((0, 0));
    if hi == 0 {
        return 0;
    }
    if lo == 255 {
        return 500;
    }
    if lo == hi {
        return lo as i32;
    }
    let span = (hi - lo) as u64 + 1;
    lo as i32 + (seed % span) as i32
}

/// O(1) entity vulnerability bitmask (`EntityTypeTags.SENSITIVE_TO_*`).
#[inline]
pub fn entity_vuln(entity_ty: u16) -> u8 {
    let lut = LUT.get_or_init(build_lut);
    lut.entity_vuln.get(entity_ty as usize).copied().unwrap_or(0)
}

/// Compact stack-allocated enchantment summary parsed in a single zero-allocation pass
/// over `minecraft:enchantments` (`EnchantmentHelper`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StackEnchants {
    protection: u8,
    fire_protection: u8,
    feather_falling: u8,
    blast_protection: u8,
    projectile_protection: u8,
    thorns: u8,
    respiration: u8,
    aqua_affinity: u8,
    depth_strider: u8,
    swift_sneak: u8,
    sharpness: u8,
    smite: u8,
    bane_of_arthropods: u8,
    impaling: u8,
    knockback: u8,
    fire_aspect: u8,
    looting: u8,
    sweeping_edge: u8,
    efficiency: u8,
    breach: u8,
    density: u8,
    wind_burst: u8,
    lunge: u8,
    unbreaking: u8,
    power: u8,
    punch: u8,
    flame: u8,
    infinity: u8,
    piercing: u8,
    loyalty: u8,
    channeling: u8,
}

impl StackEnchants {
    #[inline] pub const fn protection(self) -> u8 { self.protection }
    #[inline] pub const fn fire_protection(self) -> u8 { self.fire_protection }
    #[inline] pub const fn feather_falling(self) -> u8 { self.feather_falling }
    #[inline] pub const fn blast_protection(self) -> u8 { self.blast_protection }
    #[inline] pub const fn projectile_protection(self) -> u8 { self.projectile_protection }
    #[inline] pub const fn thorns(self) -> u8 { self.thorns }
    #[inline] pub const fn respiration(self) -> u8 { self.respiration }
    #[inline] pub const fn aqua_affinity(self) -> u8 { self.aqua_affinity }
    #[inline] pub const fn depth_strider(self) -> u8 { self.depth_strider }
    #[inline] pub const fn swift_sneak(self) -> u8 { self.swift_sneak }
    #[inline] pub const fn sharpness(self) -> u8 { self.sharpness }
    #[inline] pub const fn smite(self) -> u8 { self.smite }
    #[inline] pub const fn bane_of_arthropods(self) -> u8 { self.bane_of_arthropods }
    #[inline] pub const fn impaling(self) -> u8 { self.impaling }
    #[inline] pub const fn knockback(self) -> u8 { self.knockback }
    #[inline] pub const fn fire_aspect(self) -> u8 { self.fire_aspect }
    #[inline] pub const fn looting(self) -> u8 { self.looting }
    #[inline] pub const fn sweeping_edge(self) -> u8 { self.sweeping_edge }
    #[inline] pub const fn efficiency(self) -> u8 { self.efficiency }
    #[inline] pub const fn breach(self) -> u8 { self.breach }
    #[inline] pub const fn density(self) -> u8 { self.density }
    #[inline] pub const fn wind_burst(self) -> u8 { self.wind_burst }
    #[inline] pub const fn lunge(self) -> u8 { self.lunge }
    #[inline] pub const fn unbreaking(self) -> u8 { self.unbreaking }
    #[inline] pub const fn power(self) -> u8 { self.power }
    #[inline] pub const fn punch(self) -> u8 { self.punch }
    #[inline] pub const fn flame(self) -> u8 { self.flame }
    #[inline] pub const fn infinity(self) -> u8 { self.infinity }
    #[inline] pub const fn piercing(self) -> u8 { self.piercing }
    #[inline] pub const fn loyalty(self) -> u8 { self.loyalty }
    #[inline] pub const fn channeling(self) -> u8 { self.channeling }

    /// Lookup by short enchantment name (zero allocation).
    #[inline]
    pub fn get(self, short_name: &str) -> u8 {
        let short = short_name.strip_prefix("minecraft:").unwrap_or(short_name);
        match short {
            "protection" => self.protection,
            "fire_protection" => self.fire_protection,
            "feather_falling" => self.feather_falling,
            "blast_protection" => self.blast_protection,
            "projectile_protection" => self.projectile_protection,
            "thorns" => self.thorns,
            "respiration" => self.respiration,
            "aqua_affinity" => self.aqua_affinity,
            "depth_strider" => self.depth_strider,
            "swift_sneak" => self.swift_sneak,
            "sharpness" => self.sharpness,
            "smite" => self.smite,
            "bane_of_arthropods" => self.bane_of_arthropods,
            "impaling" => self.impaling,
            "knockback" => self.knockback,
            "fire_aspect" => self.fire_aspect,
            "looting" => self.looting,
            "sweeping_edge" => self.sweeping_edge,
            "efficiency" => self.efficiency,
            "breach" => self.breach,
            "density" => self.density,
            "wind_burst" => self.wind_burst,
            "lunge" => self.lunge,
            "unbreaking" => self.unbreaking,
            "power" => self.power,
            "punch" => self.punch,
            "flame" => self.flame,
            "infinity" => self.infinity,
            "piercing" => self.piercing,
            "loyalty" => self.loyalty,
            "channeling" => self.channeling,
            _ => 0,
        }
    }
}

/// Extracts all combat/attribute enchantments from `st` in one pass with zero heap allocations.
#[inline]
pub fn stack_enchants(st: &Stack) -> StackEnchants {
    if st.is_empty() || st.patch.is_none() {
        return StackEnchants::default();
    }
    let c = components::ids();
    let Some(tag) = st.component_nbt(c.enchantments) else {
        return StackEnchants::default();
    };
    let entries = match tag.get("levels") {
        Some(Tag::Compound(f)) => f,
        _ => match tag {
            Tag::Compound(f) => f,
            _ => return StackEnchants::default(),
        },
    };
    let mut out = StackEnchants::default();
    for (k, v) in entries {
        let Some(raw) = v.as_int() else { continue };
        if raw <= 0 {
            continue;
        }
        let lvl = raw.min(255) as u8;
        let short = k.strip_prefix("minecraft:").unwrap_or(k);
        match short {
            "protection" => out.protection = lvl,
            "fire_protection" => out.fire_protection = lvl,
            "feather_falling" => out.feather_falling = lvl,
            "blast_protection" => out.blast_protection = lvl,
            "projectile_protection" => out.projectile_protection = lvl,
            "thorns" => out.thorns = lvl,
            "respiration" => out.respiration = lvl,
            "aqua_affinity" => out.aqua_affinity = lvl,
            "depth_strider" => out.depth_strider = lvl,
            "swift_sneak" => out.swift_sneak = lvl,
            "sharpness" => out.sharpness = lvl,
            "smite" => out.smite = lvl,
            "bane_of_arthropods" => out.bane_of_arthropods = lvl,
            "impaling" => out.impaling = lvl,
            "knockback" => out.knockback = lvl,
            "fire_aspect" => out.fire_aspect = lvl,
            "looting" => out.looting = lvl,
            "sweeping_edge" => out.sweeping_edge = lvl,
            "efficiency" => out.efficiency = lvl,
            "breach" => out.breach = lvl,
            "density" => out.density = lvl,
            "wind_burst" => out.wind_burst = lvl,
            "lunge" => out.lunge = lvl,
            "unbreaking" => out.unbreaking = lvl,
            "power" => out.power = lvl,
            "punch" => out.punch = lvl,
            "flame" => out.flame = lvl,
            "infinity" => out.infinity = lvl,
            "piercing" => out.piercing = lvl,
            "loyalty" => out.loyalty = lvl,
            "channeling" => out.channeling = lvl,
            _ => {}
        }
    }
    out
}

/// Vanilla `CombatRules.getDamageAfterAbsorb` with `EnchantmentHelper.modifyArmorEffectiveness` (Breach).
#[inline]
pub fn damage_after_armor_with_breach(damage: f32, total_armor: f32, armor_toughness: f32, breach_lvl: u8) -> f32 {
    let toughness = 2.0 + armor_toughness / 4.0;
    let real_armor = (total_armor - damage / toughness).clamp(total_armor * 0.2, 20.0);
    let armor_fraction = real_armor / 25.0;
    let modified = (armor_fraction - 0.15 * breach_lvl as f32).clamp(0.0, 1.0);
    damage * (1.0 - modified)
}

/// Vanilla `CombatRules.getDamageAfterAbsorb`.
#[inline]
pub fn damage_after_armor(damage: f32, total_armor: f32, armor_toughness: f32) -> f32 {
    damage_after_armor_with_breach(damage, total_armor, armor_toughness, 0)
}

/// `EnchantmentHelper.getDamageProtection` across all 4 worn armor slots (`Enchantments.java`).
#[inline]
pub fn armor_protection_epf(armor_slots: [&Stack; 4], cause: &str) -> i32 {
    if bypasses_invulnerability(cause) {
        return 0;
    }
    let fire = is_fire(cause);
    let fall = is_fall(cause);
    let explosion = is_explosion(cause);
    let projectile = is_projectile(cause);
    let mut epf = 0i32;
    for st in armor_slots {
        if st.is_empty() || st.patch.is_none() {
            continue;
        }
        let e = stack_enchants(st);
        epf += e.protection as i32;
        if fire {
            epf += e.fire_protection as i32 * 2;
        }
        if fall {
            epf += e.feather_falling as i32 * 3;
        }
        if explosion {
            epf += e.blast_protection as i32 * 2;
        }
        if projectile {
            epf += e.projectile_protection as i32 * 2;
        }
    }
    epf
}

/// Vanilla `LivingEntity.getDamageAfterMagicAbsorb` + `CombatRules.getDamageAfterMagicAbsorb`.
#[inline]
pub fn damage_after_magic_absorb(mut dmg: f32, cause: &str, resistance_amp: Option<i32>, epf: i32) -> f32 {
    if bypasses_effects(cause) {
        return dmg;
    }
    if !bypasses_resistance(cause) {
        dmg = damage_after_resistance(dmg, resistance_amp);
    }
    if dmg <= 0.0 {
        return 0.0;
    }
    if bypasses_enchantments(cause) || epf <= 0 {
        return dmg;
    }
    let real_armor = (epf as f32).clamp(0.0, 20.0);
    dmg * (1.0 - real_armor / 25.0)
}

/// Vanilla `EnchantmentHelper.modifyDamage` bonus (`Sharpness`, `Smite`, `Bane of Arthropods`, `Impaling`).
#[inline]
pub fn melee_enchant_bonus(weapon: StackEnchants, target_vuln: u8) -> f32 {
    let mut bonus = 0.0_f32;
    if weapon.sharpness > 0 {
        bonus += 0.5 * weapon.sharpness as f32 + 0.5;
    }
    if weapon.smite > 0 && (target_vuln & VULN_SMITE) != 0 {
        bonus += 2.5 * weapon.smite as f32;
    }
    if weapon.bane_of_arthropods > 0 && (target_vuln & VULN_ARTHROPOD) != 0 {
        bonus += 2.5 * weapon.bane_of_arthropods as f32;
    }
    if weapon.impaling > 0 && (target_vuln & VULN_IMPALING) != 0 {
        bonus += 2.5 * weapon.impaling as f32;
    }
    bonus
}

/// Vanilla `Enchantments.THORNS` (`0.15 * level` chance, `1.0..5.0` damage).
#[inline]
pub fn roll_thorns(thorns_lvl: u8, rng: &mut u64) -> Option<f32> {
    if thorns_lvl == 0 {
        return None;
    }
    let next_f32 = |s: &mut u64| -> f32 {
        *s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *s;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        ((z >> 40) as f32) * (1.0 / ((1u32 << 24) as f32))
    };
    if next_f32(rng) >= 0.15 * thorns_lvl as f32 {
        return None;
    }
    Some(1.0 + next_f32(rng) * 4.0)
}

/// Vanilla `LivingEntity.getDamageAfterMagicAbsorb` Resistance portion.
/// Level `amp` (0 = Resistance I = 20%, 4 = Resistance V = 100%).
#[inline]
pub fn damage_after_resistance(damage: f32, resistance_amp: Option<i32>) -> f32 {
    let Some(amp) = resistance_amp else { return damage };
    let absorb_value = (amp.saturating_add(1)).saturating_mul(5);
    let absorb = 25 - absorb_value;
    ((damage * absorb as f32) / 25.0).max(0.0)
}

/// `DamageTypeTags.BYPASSES_ARMOR` (`DamageTypeTagsProvider.java`).
#[inline]
pub fn bypasses_armor(cause: &str) -> bool {
    matches!(
        cause,
        "on_fire"
            | "in_wall"
            | "cramming"
            | "drown"
            | "fly_into_wall"
            | "generic"
            | "wither"
            | "dragon_breath"
            | "starve"
            | "fall"
            | "ender_pearl"
            | "freeze"
            | "stalagmite"
            | "magic"
            | "indirect_magic"
            | "void"
            | "out_of_world"
            | "generic_kill"
            | "sonic_boom"
            | "outside_border"
    )
}

/// `DamageTypeTags.BYPASSES_SHIELD` (`DamageTypeTagsProvider.java`).
#[inline]
pub fn bypasses_shield(cause: &str) -> bool {
    bypasses_armor(cause)
        || matches!(
            cause,
            "cactus"
                | "campfire"
                | "dry_out"
                | "falling_anvil"
                | "falling_stalactite"
                | "hot_floor"
                | "sulfur_cube_hot"
                | "in_fire"
                | "lava"
                | "lightning_bolt"
                | "sweet_berry_bush"
        )
}

/// `DamageTypeTags.DAMAGES_HELMET` (`DamageTypeTagsProvider.java`).
#[inline]
pub fn damages_helmet(cause: &str) -> bool {
    matches!(cause, "falling_anvil" | "falling_block" | "falling_stalactite")
}

/// `DamageTypeTags.ALWAYS_MOST_SIGNIFICANT_FALL` (`DamageTypeTagsProvider.java`).
#[inline]
pub fn always_most_significant_fall(cause: &str) -> bool {
    matches!(cause, "void" | "out_of_world")
}

/// `DamageType.deathMessageType() == DeathMessageType.FALL_VARIANTS` (`DamageTypes.java`).
#[inline]
pub fn uses_fall_death_variants(cause: &str) -> bool {
    matches!(cause, "fall" | "ender_pearl" | "stalagmite" | "void" | "out_of_world")
}

/// `DamageType.deathMessageType() == DeathMessageType.INTENTIONAL_GAME_DESIGN` (`DamageTypes.java`).
#[inline]
pub fn uses_intentional_game_design_death(cause: &str) -> bool {
    cause == "bad_respawn_point"
}

/// `DamageTypeTags.BYPASSES_INVULNERABILITY`.
#[inline]
pub fn bypasses_invulnerability(cause: &str) -> bool {
    matches!(cause, "void" | "out_of_world" | "generic_kill")
}

/// `DamageTypeTags.BYPASSES_EFFECTS`.
#[inline]
pub fn bypasses_effects(cause: &str) -> bool {
    cause == "starve"
}

/// `DamageTypeTags.BYPASSES_RESISTANCE`.
#[inline]
pub fn bypasses_resistance(cause: &str) -> bool {
    matches!(cause, "void" | "out_of_world" | "generic_kill")
}

/// `DamageTypeTags.IS_FIRE`.
#[inline]
pub fn is_fire(cause: &str) -> bool {
    matches!(
        cause,
        "in_fire" | "campfire" | "on_fire" | "lava" | "hot_floor" | "sulfur_cube_hot" | "unattributed_fireball" | "fireball"
    )
}

/// `DamageTypeTags.IS_FALL`.
#[inline]
pub fn is_fall(cause: &str) -> bool {
    matches!(cause, "fall" | "ender_pearl" | "stalagmite")
}

/// `DamageTypeTags.IS_EXPLOSION`.
#[inline]
pub fn is_explosion(cause: &str) -> bool {
    matches!(cause, "fireworks" | "explosion" | "player_explosion" | "bad_respawn_point")
}

/// `DamageTypeTags.IS_PROJECTILE`.
#[inline]
pub fn is_projectile(cause: &str) -> bool {
    matches!(
        cause,
        "arrow" | "trident" | "mob_projectile" | "unattributed_fireball" | "fireball" | "wither_skull" | "thrown" | "wind_charge"
    )
}

/// `DamageTypeTags.BYPASSES_ENCHANTMENTS`.
#[inline]
pub fn bypasses_enchantments(cause: &str) -> bool {
    cause == "sonic_boom"
}

/// Maps any of the 51 vanilla 26.3 `DamageTypes` to its `DamageType.msgId()`.
#[inline]
pub fn damage_msg_id(cause: &str, has_attacker: bool) -> &'static str {
    match cause {
        "player" | "player_attack" => "player",
        "mob_attack" | "mob_attack_no_aggro" | "mob_projectile" | "wind_charge" | "spit" => "mob",
        "ender_pearl" | "fall" => "fall",
        "void" | "out_of_world" => "outOfWorld",
        "in_fire" | "campfire" => "inFire",
        "on_fire" => "onFire",
        "hot_floor" | "sulfur_cube_hot" => "hotFloor",
        "in_wall" => "inWall",
        "fly_into_wall" => "flyIntoWall",
        "sweet_berry_bush" => "sweetBerryBush",
        "falling_block" => "fallingBlock",
        "falling_anvil" => "anvil",
        "falling_stalactite" => "fallingStalactite",
        "lightning_bolt" => "lightningBolt",
        "outside_border" => "outsideBorder",
        "generic_kill" => "genericKill",
        "dragon_breath" => "dragonBreath",
        "dry_out" => "dryout",
        "wither_skull" => "witherSkull",
        "indirect_magic" => "indirectMagic",
        "bad_respawn_point" => "badRespawnPoint",
        "mace_smash" => "mace_smash",
        "spear" => "spear",
        "sonic_boom" => "sonic_boom",
        "arrow" => "arrow",
        "trident" => "trident",
        "fireball" | "unattributed_fireball" => "fireball",
        "fireworks" => "fireworks",
        "thrown" => "thrown",
        "sting" => "sting",
        "thorns" => "thorns",
        "stalagmite" => "stalagmite",
        "cactus" => "cactus",
        "cramming" => "cramming",
        "drown" => "drown",
        "starve" => "starve",
        "lava" => "lava",
        "magic" => "magic",
        "wither" => "wither",
        "freeze" => "freeze",
        "explosion" | "player_explosion" => {
            if has_attacker {
                "explosion.player"
            } else {
                "explosion"
            }
        }
        _ => "generic",
    }
}

/// `DamageSource.getLocalizedDeathMessage` vanilla translation key & args.
pub fn death_message(victim: &str, cause: &str, attacker: Option<&str>) -> Text {
    death_message_with_item(victim, cause, attacker, None, None)
}

/// `DamageSource.getLocalizedDeathMessage` with optional renamed weapon & fallback kill-credit attacker.
pub fn death_message_with_item(
    victim: &str,
    cause: &str,
    attacker: Option<&str>,
    weapon_name: Option<&str>,
    kill_credit: Option<&str>,
) -> Text {
    if uses_intentional_game_design_death(cause) {
        let link = Text::tr(
            "chat.square_brackets",
            vec![Text::key("death.attack.badRespawnPoint.link")],
        )
        .on_hover(rine_protocol::text::hover_text(&Text::plain("MCPE-28723")));
        return Text::tr("death.attack.badRespawnPoint.message", vec![Text::plain(victim), link]);
    }
    let msg_id = damage_msg_id(cause, attacker.is_some());
    match attacker {
        Some(att) => {
            if let Some(item) = weapon_name {
                let item_txt = Text::tr("chat.square_brackets", vec![Text::plain(item)]);
                Text::tr(
                    format!("death.attack.{msg_id}.item"),
                    vec![Text::plain(victim), Text::plain(att), item_txt],
                )
            } else {
                Text::tr(
                    format!("death.attack.{msg_id}"),
                    vec![Text::plain(victim), Text::plain(att)],
                )
            }
        }
        None => {
            if let Some(credit) = kill_credit {
                Text::tr(
                    format!("death.attack.{msg_id}.player"),
                    vec![Text::plain(victim), Text::plain(credit)],
                )
            } else {
                Text::tr(format!("death.attack.{msg_id}"), vec![Text::plain(victim)])
            }
        }
    }
}

/// Vanilla `FallLocation` (`net.minecraft.world.damagesource.FallLocation`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FallLocation {
    Generic = 0,
    Ladder = 1,
    Vines = 2,
    WeepingVines = 3,
    TwistingVines = 4,
    Scaffolding = 5,
    OtherClimbable = 6,
    Water = 7,
}

impl FallLocation {
    /// Vanilla `FallLocation.blockToFallLocation`.
    #[inline]
    pub fn from_block_name(name: &str) -> Self {
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        if short == "ladder" || short.ends_with("_trapdoor") {
            Self::Ladder
        } else if short == "vine" {
            Self::Vines
        } else if short == "weeping_vines" || short == "weeping_vines_plant" {
            Self::WeepingVines
        } else if short == "twisting_vines" || short == "twisting_vines_plant" {
            Self::TwistingVines
        } else if short == "scaffolding" {
            Self::Scaffolding
        } else {
            Self::OtherClimbable
        }
    }

    #[inline]
    pub const fn language_key(self) -> &'static str {
        match self {
            Self::Generic => "death.fell.accident.generic",
            Self::Ladder => "death.fell.accident.ladder",
            Self::Vines => "death.fell.accident.vines",
            Self::WeepingVines => "death.fell.accident.weeping_vines",
            Self::TwistingVines => "death.fell.accident.twisting_vines",
            Self::Scaffolding => "death.fell.accident.scaffolding",
            Self::OtherClimbable => "death.fell.accident.other_climbable",
            Self::Water => "death.fell.accident.water",
        }
    }
}

/// Vanilla `CombatEntry` (`net.minecraft.world.damagesource.CombatEntry`).
#[derive(Clone, Debug)]
pub struct CombatEntry {
    pub cause: String,
    pub damage: f32,
    pub attacker_eid: Option<i32>,
    pub attacker_name: Option<String>,
    pub weapon_name: Option<String>,
    pub fall_location: Option<FallLocation>,
    pub fall_distance: f32,
}

/// Vanilla `CombatTracker` (`net.minecraft.world.damagesource.CombatTracker`).
/// Tracks hit history, 100/300-tick combat windows, fall-location attribution,
/// and `C_PLAYER_COMBAT_ENTER`/`C_PLAYER_COMBAT_END` state transitions.
#[derive(Clone, Debug, Default)]
pub struct CombatTracker {
    entries: Vec<CombatEntry>,
    last_damage_tick: u64,
    combat_start_tick: u64,
    combat_end_tick: u64,
    in_combat: bool,
    taking_damage: bool,
}

/// State transition returned by `CombatTracker` methods so caller can emit combat packets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CombatEvent {
    None,
    Enter,
    Leave { duration: i32 },
}

impl CombatTracker {
    pub const RESET_DAMAGE_STATUS_TIME: u64 = 100;
    pub const RESET_COMBAT_STATUS_TIME: u64 = 300;
    const MAX_ENTRIES: usize = 64;

    #[inline]
    pub fn is_active(&self) -> bool {
        self.taking_damage || self.in_combat || !self.entries.is_empty()
    }

    #[inline]
    pub fn in_combat(&self) -> bool {
        self.in_combat
    }

    /// Vanilla `CombatTracker.getCombatDuration`.
    #[inline]
    pub fn combat_duration(&self, now: u64) -> i32 {
        let end = if self.in_combat { now } else { self.combat_end_tick };
        end.saturating_sub(self.combat_start_tick).min(i32::MAX as u64) as i32
    }

    /// Vanilla `CombatTracker.recordDamage`: appends entry and returns `CombatEvent::Enter`
    /// if the player just entered combat with a living attacker.
    /// Note: in Vanilla `LivingEntity.actuallyHurt`, `recordDamage` runs BEFORE `setHealth`, so
    /// `recheckStatus` only expires stale entries by timeout (never wiping history on the killing blow).
    pub fn record_damage(&mut self, now: u64, alive: bool, entry: CombatEntry) -> CombatEvent {
        let _ = self.recheck_status(now, true);
        if self.entries.len() >= Self::MAX_ENTRIES {
            self.entries.remove(0);
        }
        let has_living_attacker = entry.attacker_eid.is_some();
        self.entries.push(entry);
        self.last_damage_tick = now;
        self.taking_damage = true;
        if !self.in_combat && alive && has_living_attacker {
            self.in_combat = true;
            self.combat_start_tick = now;
            self.combat_end_tick = now;
            return CombatEvent::Enter;
        }
        CombatEvent::None
    }

    /// Vanilla `CombatTracker.recheckStatus`: resets after 100 ticks (or 300 ticks in combat).
    pub fn recheck_status(&mut self, now: u64, alive: bool) -> CombatEvent {
        let reset = if self.in_combat {
            Self::RESET_COMBAT_STATUS_TIME
        } else {
            Self::RESET_DAMAGE_STATUS_TIME
        };
        if self.taking_damage && (!alive || now.saturating_sub(self.last_damage_tick) > reset) {
            return self.reset_combat_state(now);
        }
        CombatEvent::None
    }

    /// Vanilla `CombatTracker.resetCombatState`.
    pub fn reset_combat_state(&mut self, now: u64) -> CombatEvent {
        let was_in_combat = self.in_combat;
        self.taking_damage = false;
        self.in_combat = false;
        self.combat_end_tick = now;
        self.entries.clear();
        if was_in_combat {
            CombatEvent::Leave { duration: self.combat_duration(now) }
        } else {
            CombatEvent::None
        }
    }

    /// Vanilla `CombatTracker.getMostSignificantFall`.
    pub fn most_significant_fall(&self) -> Option<&CombatEntry> {
        let mut result: Option<&CombatEntry> = None;
        let mut alternative: Option<&CombatEntry> = None;
        let mut alt_damage = 0.0_f32;
        let mut best_fall = 0.0_f32;

        for (i, entry) in self.entries.iter().enumerate() {
            let previous = if i > 0 { self.entries.get(i - 1) } else { None };
            let is_fake_fall = always_most_significant_fall(&entry.cause);
            let fall_dist = if is_fake_fall { f32::MAX } else { entry.fall_distance };
            if (is_fall(&entry.cause) || is_fake_fall)
                && fall_dist > 0.0
                && (result.is_none() || fall_dist > best_fall)
            {
                result = if i > 0 { previous } else { Some(entry) };
                best_fall = fall_dist;
            }
            if entry.fall_location.is_some() && (alternative.is_none() || entry.damage > alt_damage) {
                alternative = Some(entry);
                alt_damage = entry.damage;
            }
        }
        if best_fall > 5.0 && result.is_some() {
            result
        } else if alt_damage > 5.0 && alternative.is_some() {
            alternative
        } else {
            None
        }
    }

    /// Most recent living attacker name in combat history (`LivingEntity.getKillCredit`).
    pub fn kill_credit_name(&self) -> Option<&str> {
        self.entries.iter().rev().find_map(|e| e.attacker_name.as_deref())
    }

    fn assisted_fall_msg(
        victim: &str,
        attacker: &str,
        weapon: Option<&str>,
        with_item: &'static str,
        without_item: &'static str,
    ) -> Text {
        if let Some(item) = weapon {
            let item_txt = Text::tr("chat.square_brackets", vec![Text::plain(item)]);
            Text::tr(with_item, vec![Text::plain(victim), Text::plain(attacker), item_txt])
        } else {
            Text::tr(without_item, vec![Text::plain(victim), Text::plain(attacker)])
        }
    }

    /// Vanilla `CombatTracker.getDeathMessage`.
    pub fn death_message(&self, victim: &str) -> Text {
        let Some(killing) = self.entries.last() else {
            return Text::tr("death.attack.generic", vec![Text::plain(victim)]);
        };
        if uses_fall_death_variants(&killing.cause) {
            if let Some(knock_off) = self.most_significant_fall() {
                if !is_fall(&knock_off.cause) && !always_most_significant_fall(&knock_off.cause) {
                    let killer_name = killing.attacker_name.as_deref();
                    let att_name = knock_off.attacker_name.as_deref();
                    if let Some(att) = att_name {
                        if Some(att) != killer_name {
                            return Self::assisted_fall_msg(
                                victim,
                                att,
                                knock_off.weapon_name.as_deref(),
                                "death.fell.assist.item",
                                "death.fell.assist",
                            );
                        }
                    }
                    return if let Some(k) = killer_name {
                        Self::assisted_fall_msg(
                            victim,
                            k,
                            killing.weapon_name.as_deref(),
                            "death.fell.finish.item",
                            "death.fell.finish",
                        )
                    } else {
                        Text::tr("death.fell.killer", vec![Text::plain(victim)])
                    };
                } else {
                    let loc = knock_off.fall_location.unwrap_or(FallLocation::Generic);
                    return Text::tr(loc.language_key(), vec![Text::plain(victim)]);
                }
            }
        }
        let credit = if killing.attacker_name.is_none() {
            self.kill_credit_name()
        } else {
            None
        };
        death_message_with_item(
            victim,
            &killing.cause,
            killing.attacker_name.as_deref(),
            killing.weapon_name.as_deref(),
            credit,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combat_rules_match_vanilla_26_3() {
        // Full diamond armor: 20 armor, 8 toughness vs 10 damage
        // toughness factor = 2 + 8/4 = 4; real_armor = clamp(20 - 10/4, 4, 20) = 17.5
        // reduction = 17.5 / 25 = 0.70 -> damage = 3.0
        let d = damage_after_armor(10.0, 20.0, 8.0);
        assert!((d - 3.0).abs() < 1e-5, "expected 3.0, got {d}");
    }

    #[test]
    fn mace_smash_density_knockback_and_wind_burst_match_vanilla_26_3() {
        assert!(!mace_can_smash(1.5, false));
        assert!(mace_can_smash(1.51, false));
        assert!(!mace_can_smash(10.0, true));

        // 3 blocks: 4 * 3 = 12.0
        assert!((mace_smash_bonus(3.0, 0) - 12.0).abs() < 1e-4);
        // 6 blocks: 12 + 2 * 3 = 18.0; with Density V (+2.5 * 6 = 15.0) => 33.0
        assert!((mace_smash_bonus(6.0, 0) - 18.0).abs() < 1e-4);
        assert!((mace_smash_bonus(6.0, 5) - 33.0).abs() < 1e-4);
        // 12 blocks: 22 + 4 = 26.0
        assert!((mace_smash_bonus(12.0, 0) - 26.0).abs() < 1e-4);

        // Knockback power: fall > 5 doubles factor
        let p_light = mace_knockback_power(4.0, 1.5, 0.0);
        let p_heavy = mace_knockback_power(6.0, 1.5, 0.0);
        assert!((p_light - 1.4).abs() < 1e-6);
        assert!((p_heavy - 2.8).abs() < 1e-6);
        assert!((mace_knockback_power(6.0, 1.5, 0.5) - 1.4).abs() < 1e-6);

        // Wind Burst lookup table
        assert!((wind_burst_knockback_mult(1) - 1.2).abs() < 1e-5);
        assert!((wind_burst_knockback_mult(2) - 1.75).abs() < 1e-5);
        assert!((wind_burst_knockback_mult(3) - 2.2).abs() < 1e-5);
    }

    #[test]
    fn combat_tracker_assisted_fall_renamed_weapon_and_bad_respawn_point() {
        let mut tr = CombatTracker::default();
        // 1. Knocked off ladder by Bob with renamed sword "Excalibur", then dies from 8-block fall
        let ev1 = tr.record_damage(10, true, CombatEntry {
            cause: "player".into(),
            damage: 6.0,
            attacker_eid: Some(2),
            attacker_name: Some("Bob".into()),
            weapon_name: Some("Excalibur".into()),
            fall_location: Some(FallLocation::Ladder),
            fall_distance: 0.0,
        });
        assert_eq!(ev1, CombatEvent::Enter);
        assert!(tr.in_combat());
        let _ = tr.record_damage(35, false, CombatEntry {
            cause: "fall".into(),
            damage: 14.0,
            attacker_eid: None,
            attacker_name: None,
            weapon_name: None,
            fall_location: None,
            fall_distance: 8.0,
        });
        let msg = tr.death_message("Alice");
        match msg.content {
            rine_protocol::text::Content::Translate { key, with, .. } => {
                assert_eq!(key, "death.fell.assist.item");
                assert_eq!(with.len(), 3);
            }
            other => panic!("expected Translate, got {other:?}"),
        }

        // 2. Combat ends after 300 ticks
        let mut tr2 = CombatTracker::default();
        assert_eq!(tr2.record_damage(100, true, CombatEntry {
            cause: "mob_attack".into(),
            damage: 4.0,
            attacker_eid: Some(5),
            attacker_name: Some("Zombie".into()),
            weapon_name: None,
            fall_location: None,
            fall_distance: 0.0,
        }), CombatEvent::Enter);
        assert_eq!(tr2.recheck_status(350, true), CombatEvent::None);
        assert_eq!(tr2.recheck_status(401, true), CombatEvent::Leave { duration: 301 });

        // 3. Escaping lava after zombie hit -> death.attack.lava.player
        let mut tr3 = CombatTracker::default();
        tr3.record_damage(10, true, CombatEntry {
            cause: "mob_attack".into(),
            damage: 2.0,
            attacker_eid: Some(5),
            attacker_name: Some("Zombie".into()),
            weapon_name: None,
            fall_location: None,
            fall_distance: 0.0,
        });
        tr3.record_damage(20, false, CombatEntry {
            cause: "lava".into(),
            damage: 20.0,
            attacker_eid: None,
            attacker_name: None,
            weapon_name: None,
            fall_location: None,
            fall_distance: 0.0,
        });
        match tr3.death_message("Alice").content {
            rine_protocol::text::Content::Translate { key, with, .. } => {
                assert_eq!(key, "death.attack.lava.player");
                assert_eq!(with.len(), 2);
            }
            other => panic!("expected lava.player, got {other:?}"),
        }

        // 4. Bad respawn point -> Intentional Game Design link
        let brp = death_message("Alice", "bad_respawn_point", None);
        match brp.content {
            rine_protocol::text::Content::Translate { key, with, .. } => {
                assert_eq!(key, "death.attack.badRespawnPoint.message");
                assert_eq!(with.len(), 2);
            }
            other => panic!("expected badRespawnPoint.message, got {other:?}"),
        }

        // 5. All key 26.3 damage types map cleanly
        assert_eq!(damage_msg_id("mace_smash", true), "mace_smash");
        assert_eq!(damage_msg_id("spear", true), "spear");
        assert_eq!(damage_msg_id("trident", true), "trident");
        assert_eq!(damage_msg_id("sonic_boom", true), "sonic_boom");
        assert_eq!(damage_msg_id("fly_into_wall", false), "flyIntoWall");
        assert_eq!(damage_msg_id("cramming", false), "cramming");
        assert_eq!(damage_msg_id("wind_charge", true), "mob");
        assert!(bypasses_shield("sulfur_cube_hot"));
        assert!(damages_helmet("falling_anvil"));
        assert!(damages_helmet("falling_stalactite"));
    }

    #[test]
    fn spear_defaults_and_kinetic_damage_match_vanilla_26_3() {
        rine_data::init();
        let netherite = rine_data::get().items.by_name("netherite_spear").unwrap().id;
        assert!(item(netherite).is_spear());
        let def = spear_defaults(netherite).expect("netherite spear defaults");
        assert_eq!(def.delay_ticks, 8);
        assert!((def.damage_multiplier - 1.2).abs() < 1e-5);
        // base 5.0 + floor(10.0 * 1.2) = 17.0
        assert!((spear_kinetic_damage(5.0, 10.0, def.damage_multiplier) - 17.0).abs() < 1e-5);

        // Exact Vanilla 26.3 per-tier spear attack_speed_mod (`1.0 / attackDuration - 4.0`).
        for (name, dur) in [
            ("wooden_spear", 0.65_f32),
            ("stone_spear", 0.75),
            ("copper_spear", 0.85),
            ("iron_spear", 0.95),
            ("golden_spear", 0.95),
            ("diamond_spear", 1.05),
            ("netherite_spear", 1.15),
        ] {
            let id = rine_data::get().items.by_name(name).unwrap().id;
            let got = item(id).attack_speed_mod();
            let want = 1.0_f32 / dur - 4.0;
            assert!((got - want).abs() < 1e-5, "{name}: expected {want}, got {got}");
        }
    }

    #[test]
    fn combat_rules_netherite_check() {
        // Full netherite: 20 armor, 12 toughness vs 10 damage
        // toughness factor = 2 + 12/4 = 5; real_armor = clamp(20 - 2, 4, 20) = 18.0
        // reduction = 18/25 = 0.72 -> damage = 2.8
        let d2 = damage_after_armor(10.0, 20.0, 12.0);
        assert!((d2 - 2.8).abs() < 1e-5, "expected 2.8, got {d2}");

        // Resistance I (amp 0): -20%
        assert!((damage_after_resistance(10.0, Some(0)) - 8.0).abs() < 1e-5);
        // Resistance V (amp 4): immune
        assert!((damage_after_resistance(10.0, Some(4)) - 0.0).abs() < 1e-5);
        // No resistance
        assert!((damage_after_resistance(10.0, None) - 10.0).abs() < 1e-5);
    }

    #[test]
    fn item_lut_resolves_vanilla_weapons_and_armor() {
        let data = rine_data::init();
        let dia_sword = item(data.items.by_name("diamond_sword").unwrap().id);
        assert!(dia_sword.is_sword());
        assert_eq!(dia_sword.attack_damage_mod(), 6.0);
        assert_eq!(dia_sword.attack_speed_mod(), -2.4);

        let neth_axe = item(data.items.by_name("netherite_axe").unwrap().id);
        assert!(neth_axe.disables_shield());
        assert_eq!(neth_axe.attack_damage_mod(), 9.0);
        assert_eq!(neth_axe.attack_speed_mod(), -3.0);

        let neth_chest = item(data.items.by_name("netherite_chestplate").unwrap().id);
        assert_eq!(neth_chest.armor_slot(), 6);
        assert_eq!(neth_chest.armor(), 8.0);
        assert_eq!(neth_chest.toughness(), 3.0);
        assert_eq!(neth_chest.knockback_res(), 0.1);

        let shield = item(data.items.by_name("shield").unwrap().id);
        assert!(shield.is_shield());

        let gapple = consume(data.items.by_name("golden_apple").unwrap().id).unwrap();
        assert_eq!(gapple.effects.len(), 2);

        // XP orb tiers & drops
        assert_eq!(xp_orb_split(2500), 2477);
        assert_eq!(xp_orb_split(10), 7);
        assert_eq!(xp_orb_split(2), 1);
        let dia_ore = data.blocks.default_state("diamond_ore");
        let stone = data.blocks.default_state("stone");
        let spawner = data.blocks.default_state("spawner");
        for s in 0..20 {
            assert!((3..=7).contains(&block_xp_drop(dia_ore, s)));
            assert_eq!(block_xp_drop(stone, s), 0);
            assert!((15..=43).contains(&block_xp_drop(spawner, s)));
        }
        let zombie_ty = data.entities.id("zombie").unwrap() as u16;
        let cow_ty = data.entities.id("cow").unwrap() as u16;
        let villager_ty = data.entities.id("villager").unwrap() as u16;
        assert_eq!(mob_xp_drop(zombie_ty, 0), 5);
        assert!((1..=3).contains(&mob_xp_drop(cow_ty, 1)));
        assert_eq!(mob_xp_drop(villager_ty, 0), 0);

        // Bow power curve & projectile flags (`BowItem.getPowerForTime`)
        assert!(item(data.items.by_name("bow").unwrap().id).is_bow());
        assert!(item(data.items.by_name("arrow").unwrap().id).is_arrow());
        assert!(item(data.items.by_name("snowball").unwrap().id).is_snowball());
        assert!(item(data.items.by_name("egg").unwrap().id).is_egg());
        assert!(item(data.items.by_name("ender_pearl").unwrap().id).is_ender_pearl());
        assert!(bow_power_for_time(0) == 0.0);
        assert!(bow_power_for_time(2) < 0.1);
        assert!((bow_power_for_time(20) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn enchants_breach_protection_epf_and_entity_vuln() {
        let data = rine_data::init();
        let c = components::ids();
        let sword_id = data.items.by_name("diamond_sword").unwrap().id;
        let boots_id = data.items.by_name("diamond_boots").unwrap().id;

        // 1. Breach IV reduces diamond armor absorption (0.70 -> 0.10 -> 9.0 dmg out of 10.0)
        let breached = damage_after_armor_with_breach(10.0, 20.0, 8.0, 4);
        assert!((breached - 9.0).abs() < 1e-5, "expected 9.0, got {breached}");
        assert!((damage_after_armor_with_breach(10.0, 4.0, 0.0, 4) - 10.0).abs() < 1e-5);

        // 2. Protection EPF & damage_after_magic_absorb (vanilla LivingEntity.getDamageAfterMagicAbsorb)
        let mut boots = Stack::new(boots_id, 1);
        boots.set_component_nbt(
            c.enchantments,
            Tag::compound()
                .with("minecraft:protection", Tag::Int(4))
                .with("minecraft:feather_falling", Tag::Int(4))
                .with("minecraft:fire_protection", Tag::Int(4)),
        );
        let empty = Stack::EMPTY;
        // Fall: 4 (prot) + 12 (feather falling) = 16 EPF -> 1 - 16/25 = 0.36
        let epf_fall = armor_protection_epf([&empty, &empty, &empty, &boots], "fall");
        assert_eq!(epf_fall, 16);
        assert!((damage_after_magic_absorb(10.0, "fall", None, epf_fall) - 3.6).abs() < 1e-5);
        // Sonic boom bypasses enchantments; void bypasses invulnerability
        assert!((damage_after_magic_absorb(10.0, "sonic_boom", None, 20) - 10.0).abs() < 1e-5);
        assert_eq!(armor_protection_epf([&empty, &empty, &empty, &boots], "out_of_world"), 0);
        // Fireball is both IS_FIRE and IS_PROJECTILE -> fire_protection applies (+8 EPF) + prot (+4) = 12
        assert_eq!(armor_protection_epf([&empty, &empty, &empty, &boots], "fireball"), 12);

        // 3. Weapon melee enchantments & entity vulnerability tags
        let mut sword = Stack::new(sword_id, 1);
        sword.set_component_nbt(
            c.enchantments,
            Tag::compound()
                .with("minecraft:sharpness", Tag::Int(5))
                .with("minecraft:smite", Tag::Int(5))
                .with("minecraft:bane_of_arthropods", Tag::Int(5))
                .with("minecraft:impaling", Tag::Int(5)),
        );
        let ench = stack_enchants(&sword);
        assert_eq!(ench.sharpness(), 5);
        assert_eq!(ench.smite(), 5);
        assert_eq!(ench.bane_of_arthropods(), 5);
        assert_eq!(ench.impaling(), 5);

        let zombie_ty = data.entities.id("zombie").unwrap() as u16;
        let spider_ty = data.entities.id("spider").unwrap() as u16;
        let guardian_ty = data.entities.id("guardian").unwrap() as u16;
        let cow_ty = data.entities.id("cow").unwrap() as u16;
        assert_ne!(entity_vuln(zombie_ty) & VULN_SMITE, 0);
        assert_ne!(entity_vuln(spider_ty) & VULN_ARTHROPOD, 0);
        assert_ne!(entity_vuln(guardian_ty) & VULN_IMPALING, 0);
        assert_eq!(entity_vuln(cow_ty), 0);
        assert!((melee_enchant_bonus(ench, 0) - 3.0).abs() < 1e-5); // Sharpness V = 0.5*5 + 0.5 = 3.0
        assert!((melee_enchant_bonus(ench, entity_vuln(zombie_ty)) - 15.5).abs() < 1e-5); // 3.0 + 12.5
        assert!((melee_enchant_bonus(ench, entity_vuln(spider_ty)) - 15.5).abs() < 1e-5);
        assert!((melee_enchant_bonus(ench, entity_vuln(guardian_ty)) - 15.5).abs() < 1e-5);
    }
}
