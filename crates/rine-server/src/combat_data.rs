//! Precomputed combat, armor, weapon, consumable-effect, and damage-rule tables
//! derived from vanilla 26.3 (`ArmorMaterials`, `ToolMaterial`, `Items`,
//! `CombatRules`, `DamageTypeTagsProvider`, `Consumables`, `DamageSource`).
//!
//! All per-item lookups are O(1) indexed by `item_id: u32` via a single
//! `OnceLock` table built once at startup, with zero heap allocations on tick.

use rine_protocol::text::Text;
use std::sync::OnceLock;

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

    CombatLut { items, consume, block_xp, mob_xp }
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

        // Trident & Mace
        "trident" => { c.attack_damage_mod = 8.0; c.attack_speed_mod = -2.9; }
        "mace" => { c.attack_damage_mod = 5.0; c.attack_speed_mod = -3.4; }

        // Special combat items & projectiles
        "shield" => { c.flags |= F_SHIELD; }
        "totem_of_undying" => { c.flags |= F_TOTEM; }
        "bow" => { c.flags |= F_BOW; }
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

/// Vanilla `CombatRules.getDamageAfterAbsorb`.
#[inline]
pub fn damage_after_armor(damage: f32, total_armor: f32, armor_toughness: f32) -> f32 {
    let toughness = 2.0 + armor_toughness / 4.0;
    let real_armor = (total_armor - damage / toughness).clamp(total_armor * 0.2, 20.0);
    let armor_fraction = real_armor / 25.0;
    damage * (1.0 - armor_fraction)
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
                | "in_fire"
                | "lava"
                | "lightning_bolt"
                | "sweet_berry_bush"
        )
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
        "in_fire" | "campfire" | "on_fire" | "lava" | "hot_floor" | "unattributed_fireball" | "fireball"
    )
}

/// `DamageTypeTags.IS_FALL`.
#[inline]
pub fn is_fall(cause: &str) -> bool {
    matches!(cause, "fall" | "ender_pearl" | "stalagmite")
}

/// `DamageTypeTags.IS_PROJECTILE`.
#[inline]
pub fn is_projectile(cause: &str) -> bool {
    matches!(cause, "arrow" | "trident" | "mob_projectile" | "fireball" | "wither_skull" | "thrown" | "wind_charge")
}

/// `DamageSource.getLocalizedDeathMessage` vanilla translation key & args.
pub fn death_message(victim: &str, cause: &str, attacker: Option<&str>) -> Text {
    let msg_id = match cause {
        "player" | "player_attack" => "player",
        "mob_attack" | "mob_attack_no_aggro" => "mob",
        "ender_pearl" => "fall",
        "void" | "out_of_world" => "outOfWorld",
        "in_fire" | "campfire" => "inFire",
        "on_fire" => "onFire",
        "hot_floor" => "hotFloor",
        "in_wall" => "inWall",
        "fly_into_wall" => "flyIntoWall",
        "sweet_berry_bush" => "sweetBerryBush",
        "falling_anvil" => "anvil",
        "falling_stalactite" => "fallingStalactite",
        "lightning_bolt" => "lightningBolt",
        "outside_border" => "outsideBorder",
        "generic_kill" => "genericKill",
        "explosion" | "player_explosion" => {
            if attacker.is_some() {
                "explosion.player"
            } else {
                "explosion"
            }
        }
        other => other,
    };
    let key = format!("death.attack.{msg_id}");
    match attacker {
        Some(att) => Text::tr(key, vec![Text::plain(victim), Text::plain(att)]),
        None => Text::tr(key, vec![Text::plain(victim)]),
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
}
