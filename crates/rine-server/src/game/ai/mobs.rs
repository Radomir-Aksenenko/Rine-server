//! Precomputed vanilla 26.3 mob attribute, category, role bitmask, and archetype profiles
//! covering ALL 90 vanilla mob types (verified against `DefaultAttributes.java` and mob classes).
//!
//! Indexed directly by entity type id (`u16`) via `OnceLock<Vec<MobProfile>>` for
//! O(1) zero-allocation lookups during tick simulation, spatial sensing, and AI goal registration.

use super::path_type::NavMode;
use std::sync::OnceLock;

// Static & runtime entity role bitflags (up to 64 distinct roles) for O(1) spatial grid filtering.
pub const ROLE_MONSTER: u64 = 1 << 0;
pub const ROLE_UNDEAD: u64 = 1 << 1;
pub const ROLE_VILLAGER: u64 = 1 << 2;
pub const ROLE_IRON_GOLEM: u64 = 1 << 3;
pub const ROLE_SNOW_GOLEM: u64 = 1 << 4;
pub const ROLE_CAT_OCELOT: u64 = 1 << 5;
pub const ROLE_WOLF: u64 = 1 << 6;
pub const ROLE_CREEPER: u64 = 1 << 7;
pub const ROLE_ENDERMITE: u64 = 1 << 8;
pub const ROLE_ZOMBIE_GROUP: u64 = 1 << 9;
pub const ROLE_ILLAGER: u64 = 1 << 10;
pub const ROLE_ZOMBIFIED_PIGLIN: u64 = 1 << 11;
pub const ROLE_PIGLIN: u64 = 1 << 12;
pub const ROLE_HOGLIN: u64 = 1 << 13;
pub const ROLE_SHEEP: u64 = 1 << 14;
pub const ROLE_RABBIT: u64 = 1 << 15;
pub const ROLE_SKELETON_GROUP: u64 = 1 << 16;
pub const ROLE_SMALL_SLIME: u64 = 1 << 17;
pub const ROLE_AQUATIC_PREY: u64 = 1 << 18;
pub const ROLE_DROWNED_GUARDIAN: u64 = 1 << 19;
pub const ROLE_SHULKER: u64 = 1 << 20;
pub const ROLE_NON_UNDEAD: u64 = 1 << 21;
pub const ROLE_PASSIVE_ANIMAL: u64 = 1 << 22;
pub const ROLE_BEE: u64 = 1 << 23;
pub const ROLE_SILVERFISH: u64 = 1 << 24;
pub const ROLE_TURTLE: u64 = 1 << 25;
pub const ROLE_WITCH: u64 = 1 << 26;
pub const ROLE_BLAZE: u64 = 1 << 27;
pub const ROLE_ENDERMAN: u64 = 1 << 28;
pub const ROLE_FOX: u64 = 1 << 29;
pub const ROLE_CHICKEN: u64 = 1 << 30;
pub const ROLE_SPIDER: u64 = 1 << 31;
pub const ROLE_GUARDIAN_PREY: u64 = 1 << 32;
pub const ROLE_ARMADILLO: u64 = 1 << 33;
pub const ROLE_DOLPHIN: u64 = 1 << 34;
pub const ROLE_GUARDIAN: u64 = 1 << 35;
pub const ROLE_ZOGLIN: u64 = 1 << 36;
pub const ROLE_SCHOOLING_FISH: u64 = 1 << 37;
pub const ROLE_LLAMA: u64 = 1 << 38;
pub const ROLE_POLAR_BEAR: u64 = 1 << 39;
pub const ROLE_WANDERING_TRADER: u64 = 1 << 40;
pub const ROLE_MAGMA_CUBE: u64 = 1 << 41;
pub const ROLE_NOT_SCARY_PUFFERFISH: u64 = 1 << 42;
pub const ROLE_ALLAY: u64 = 1 << 43;
pub const ROLE_RAIDER: u64 = 1 << 44;
pub const ROLE_PANDA: u64 = 1 << 45;
// Runtime state bits (bits 48..63)
pub const ROLE_BABY: u64 = 1 << 48;
pub const ROLE_ADULT: u64 = 1 << 49;
pub const ROLE_BREEDING: u64 = 1 << 50;
pub const ROLE_ANGRY: u64 = 1 << 51;
pub const ROLE_TAMED: u64 = 1 << 52;
pub const ROLE_PANICKING: u64 = 1 << 53;
pub const ROLE_SITTING: u64 = 1 << 54;
pub const ROLE_LIVING_ANY: u64 = 1 << 63;

pub const FOOD_WHEAT: u32 = 1 << 0;
pub const FOOD_PIG: u32 = 1 << 1;
pub const FOOD_SEEDS: u32 = 1 << 2;
pub const FOOD_RABBIT: u32 = 1 << 3;
pub const FOOD_HORSE: u32 = 1 << 4;
pub const FOOD_LLAMA: u32 = 1 << 5;
pub const FOOD_FISH: u32 = 1 << 6;
pub const FOOD_FLOWER: u32 = 1 << 7;
pub const FOOD_SEAGRASS: u32 = 1 << 8;
pub const FOOD_BAMBOO: u32 = 1 << 9;
pub const FOOD_STRIDER: u32 = 1 << 10;
pub const FOOD_CARROT_STICK: u32 = 1 << 11;
pub const FOOD_RED_MUSHROOM: u32 = 1 << 12;
pub const FOOD_ARMADILLO: u32 = 1 << 13;
pub const FOOD_CAMEL: u32 = 1 << 14;
pub const FOOD_SLIME_BALL: u32 = 1 << 15;
pub const FOOD_RABBIT_FOOT: u32 = 1 << 16;
pub const FOOD_BERRIES: u32 = 1 << 17;
pub const FOOD_TROPICAL_FISH_BUCKET: u32 = 1 << 18;
pub const FOOD_SNOWBALL: u32 = 1 << 19;
pub const FOOD_WOLF_BEG: u32 = 1 << 20;

/// Per-mob pathfinding malus profile selector (`Mob.setPathfindingMalus`).
pub const MALUS_DEFAULT: u8 = 0;
pub const MALUS_STRIDER: u8 = 1;
pub const MALUS_ENDERMAN: u8 = 2;
pub const MALUS_BLAZE: u8 = 3;
pub const MALUS_SNOW_GOLEM: u8 = 4;
pub const MALUS_COPPER_GOLEM: u8 = 5;
pub const MALUS_GOAT: u8 = 6;
pub const MALUS_FOX: u8 = 7;
pub const MALUS_NETHER_FIRE: u8 = 8;

/// Vanilla `net.minecraft.world.entity.MobCategory`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MobCategory {
    Monster,
    Creature,
    Ambient,
    Axolotls,
    UndergroundWaterCreature,
    WaterCreature,
    WaterAmbient,
    Misc,
}

impl MobCategory {
    #[inline]
    pub const fn from_str_name(s: &str) -> Self {
        match s.as_bytes() {
            b"monster" => MobCategory::Monster,
            b"creature" => MobCategory::Creature,
            b"ambient" => MobCategory::Ambient,
            b"axolotls" => MobCategory::Axolotls,
            b"underground_water_creature" => MobCategory::UndergroundWaterCreature,
            b"water_creature" => MobCategory::WaterCreature,
            b"water_ambient" => MobCategory::WaterAmbient,
            _ => MobCategory::Misc,
        }
    }

    #[inline]
    pub const fn despawn_distance(self) -> i32 {
        match self {
            MobCategory::WaterAmbient => 64,
            _ => 128,
        }
    }

    #[inline]
    pub const fn is_friendly(self) -> bool {
        !matches!(self, MobCategory::Monster)
    }

    #[inline]
    pub const fn is_persistent(self) -> bool {
        matches!(self, MobCategory::Creature | MobCategory::Misc)
    }

    #[inline]
    pub const fn max_per_chunk(self) -> i32 {
        match self {
            MobCategory::Monster => 70,
            MobCategory::Creature => 10,
            MobCategory::Ambient => 15,
            MobCategory::Axolotls => 5,
            MobCategory::UndergroundWaterCreature => 5,
            MobCategory::WaterCreature => 5,
            MobCategory::WaterAmbient => 20,
            MobCategory::Misc => -1,
        }
    }
}

/// Complete vanilla 26.3 behavioral archetype taxonomy covering all 90 mob types.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MobArchetype {
    PassiveAnimal,
    Sheep,
    Chicken,
    Villager,
    IronGolem,
    SnowGolem,
    CopperGolem,
    Wolf,
    CatOcelot,
    Fox,
    PolarBear,
    Llama,
    Frog,
    Zombie,
    ZombifiedPiglin,
    Piglin,
    PiglinBrute,
    Hoglin,
    Zoglin,
    Skeleton,
    WitherSkeleton,
    Creeper,
    Spider,
    Enderman,
    Slime,
    Witch,
    Pillager,
    Vindicator,
    Evoker,
    Illusioner,
    Ravager,
    Blaze,
    Ghast,
    Phantom,
    Breeze,
    Vex,
    Shulker,
    Silverfish,
    Guardian,
    AquaticFish,
    AquaticSquid,
    AquaticSmart,
    FlyingPassive,
    Warden,
    Creaking,
    WitherBoss,
    EnderDragon,
    Giant,
}

#[derive(Copy, Clone, Debug)]
pub struct MobProfile {
    pub is_mob: bool,
    pub category: MobCategory,
    pub archetype: MobArchetype,
    pub max_health: f32,
    pub movement_speed: f32,
    pub flying_speed: f32,
    pub follow_range: f32,
    pub attack_damage: f32,
    pub attack_knockback: f32,
    pub armor: f32,
    pub knockback_resistance: f32,
    pub step_height: f32,
    pub safe_fall_dist: f32,
    pub fall_immune: bool,
    pub max_fall_dist: i32,
    pub burns_in_sun: bool,
    pub water_sensitive: bool,
    pub can_breathe_underwater: bool,
    pub can_float: bool,
    pub can_swim_only: bool,
    pub no_gravity_travel: bool,
    pub xp_reward: i32,
    #[allow(dead_code)]
    pub attack_speed_mod: f32,
    pub stroll_speed_mod: f32,
    /// Vanilla `SmoothSwimmingMoveControl` outside-water speed multiplier (`1.0` for regular land mobs,
    /// `0.1` for Frog/Dolphin/Tadpole, `0.5` for Axolotl, `0.0` for pure swimmers/fish/squid).
    pub land_speed_mult: f32,
    /// SynchedEntityData index for `DATA_BABY_ID` (`0` = cannot be baby, `16` = AgeableMob/Zombie/Zoglin, `17` = Piglin).
    pub baby_meta_idx: u8,
    /// True for baby-capable `AgeableMob` subclasses that serialize `Age` (int, -24000..0) and grow up;
    /// false for `Zombie`/`Piglin`/`Zoglin` which serialize `IsBaby` (bool) and never grow up.
    pub uses_age_nbt: bool,
    /// Vanilla `SPEED_MODIFIER_BABY`: `1.5` for Zombie family, `1.2` for Piglin, `1.0` for all other mobs.
    pub baby_speed_mult: f32,
    pub tempt_food_mask: u32,
    pub nav_mode: NavMode,
    pub role_mask: u64,
    pub path_malus_kind: u8,
    pub can_open_doors: bool,
    pub allow_breaching: bool,
}

impl MobProfile {
    const NON_MOB: Self = Self {
        is_mob: false,
        category: MobCategory::Misc,
        archetype: MobArchetype::PassiveAnimal,
        max_health: 20.0,
        movement_speed: 0.25,
        flying_speed: 0.4,
        follow_range: 16.0,
        attack_damage: 0.0,
        attack_knockback: 0.0,
        armor: 0.0,
        knockback_resistance: 0.0,
        step_height: 0.6,
        safe_fall_dist: 3.0,
        fall_immune: false,
        max_fall_dist: 3,
        burns_in_sun: false,
        water_sensitive: false,
        can_breathe_underwater: false,
        can_float: true,
        can_swim_only: false,
        no_gravity_travel: false,
        xp_reward: 0,
        attack_speed_mod: 1.0,
        stroll_speed_mod: 1.0,
        land_speed_mult: 1.0,
        baby_meta_idx: 0,
        uses_age_nbt: false,
        baby_speed_mult: 1.0,
        tempt_food_mask: 0,
        nav_mode: NavMode::Ground,
        role_mask: 0,
        path_malus_kind: MALUS_DEFAULT,
        can_open_doors: false,
        allow_breaching: false,
    };
}

/// Vanilla non-mob living entities (`armor_stand`, `mannequin`, `player`).
const NON_MOB_LIVING: &[&str] = &["armor_stand", "player", "mannequin"];

fn parse_health_from_snbt(snbt: &str) -> Option<f32> {
    let idx = snbt.find("Health:")?;
    let rest = snbt[idx + 7..].trim_start();
    let end = rest.find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-').unwrap_or(rest.len());
    rest[..end].parse::<f32>().ok()
}

fn build_profile(t: &rine_data::entities::EntityType, snbt: Option<&str>) -> MobProfile {
    let name = t.name.as_str();
    let is_living = snbt.is_some_and(|s| s.contains("attributes:"));
    if !is_living || NON_MOB_LIVING.contains(&name) {
        return MobProfile::NON_MOB;
    }

    let category = MobCategory::from_str_name(&t.category);
    let base_health = snbt.and_then(parse_health_from_snbt).unwrap_or(20.0);
    let role_mask = compute_role_mask(name, category);
    let is_undead = (role_mask & ROLE_UNDEAD) != 0;

    let mut p = MobProfile {
        is_mob: true,
        category,
        archetype: MobArchetype::PassiveAnimal,
        max_health: base_health,
        movement_speed: if category == MobCategory::Monster { 0.25 } else { 0.2 },
        flying_speed: 0.4,
        follow_range: 16.0,
        attack_damage: if category == MobCategory::Monster { 3.0 } else { 0.0 },
        attack_knockback: 0.0,
        armor: 0.0,
        knockback_resistance: 0.0,
        step_height: 0.6,
        safe_fall_dist: 3.0,
        fall_immune: false,
        max_fall_dist: 3,
        burns_in_sun: false,
        water_sensitive: false,
        can_breathe_underwater: is_undead,
        can_float: true,
        can_swim_only: false,
        no_gravity_travel: false,
        xp_reward: if category == MobCategory::Monster { 5 } else { 1 },
        attack_speed_mod: 1.0,
        stroll_speed_mod: 1.0,
        land_speed_mult: 1.0,
        baby_meta_idx: 0,
        uses_age_nbt: false,
        baby_speed_mult: 1.0,
        tempt_food_mask: 0,
        nav_mode: NavMode::Ground,
        role_mask,
        path_malus_kind: MALUS_DEFAULT,
        can_open_doors: false,
        allow_breaching: false,
    };

    // Vanilla 26.3 baby capability (`AgeableMob.canBeABaby`, `Zombie`, `Piglin`, `Zoglin`).
    match name {
        "cow" | "mooshroom" | "pig" | "sheep" | "chicken" | "rabbit" | "horse" | "donkey"
        | "mule" | "skeleton_horse" | "zombie_horse" | "camel" | "llama" | "trader_llama"
        | "wolf" | "cat" | "ocelot" | "fox" | "polar_bear" | "panda" | "turtle" | "goat"
        | "sniffer" | "armadillo" | "strider" | "bee" | "hoglin" | "villager" | "squid"
        | "glow_squid" | "dolphin" | "axolotl" | "nautilus" | "happy_ghast" | "sulfur_cube" => {
            p.baby_meta_idx = 16;
            p.uses_age_nbt = true;
        }
        "zombie" | "zombie_villager" | "husk" | "drowned" | "zombified_piglin" => {
            p.baby_meta_idx = 16;
            p.baby_speed_mult = 1.5;
        }
        "piglin" => {
            // `Piglin` extends `AbstractPiglin` (16=DATA_IMMUNE_TO_ZOMBIFICATION, 17=DATA_BABY_ID).
            p.baby_meta_idx = 17;
            p.baby_speed_mult = 1.2;
        }
        "zoglin" => {
            p.baby_meta_idx = 16;
        }
        _ => {}
    }

    match name {
        // ---- Passive farm & land animals ----
        "pig" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 10.0;
            p.movement_speed = 0.25;
            p.tempt_food_mask = FOOD_PIG | FOOD_CARROT_STICK;
        }
        "cow" | "mooshroom" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 10.0;
            p.movement_speed = 0.2;
            p.tempt_food_mask = FOOD_WHEAT;
        }
        "sheep" => {
            p.archetype = MobArchetype::Sheep;
            p.max_health = 8.0;
            p.movement_speed = 0.23;
            p.tempt_food_mask = FOOD_WHEAT;
        }
        "chicken" => {
            p.archetype = MobArchetype::Chicken;
            p.max_health = 4.0;
            p.movement_speed = 0.25;
            p.fall_immune = true;
            p.tempt_food_mask = FOOD_SEEDS;
        }
        "rabbit" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 3.0;
            p.movement_speed = 0.3;
            p.stroll_speed_mod = 0.6;
            p.attack_damage = 3.0;
            p.tempt_food_mask = FOOD_RABBIT;
        }
        "horse" | "donkey" | "mule" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = if name == "horse" { 22.0 } else { 20.0 };
            p.movement_speed = if name == "horse" { 0.225 } else { 0.175 };
            p.step_height = 1.0;
            p.safe_fall_dist = 6.0;
            p.tempt_food_mask = FOOD_HORSE;
        }
        "skeleton_horse" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 15.0;
            p.movement_speed = 0.2;
            p.step_height = 1.0;
            p.can_breathe_underwater = true;
        }
        "zombie_horse" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 25.0;
            p.movement_speed = 0.2;
            p.step_height = 1.0;
            p.can_breathe_underwater = true;
            p.tempt_food_mask = FOOD_RED_MUSHROOM;
        }
        "camel" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 32.0;
            p.movement_speed = 0.09;
            p.step_height = 1.5;
            p.tempt_food_mask = FOOD_CAMEL;
        }
        "camel_husk" => {
            // Vanilla 26.3 `CamelHusk` extends `Camel` (rideable undead camel, does not attack players, tempted by rabbit foot).
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 32.0;
            p.movement_speed = 0.09;
            p.step_height = 1.5;
            p.attack_damage = 0.0;
            p.burns_in_sun = false;
            p.tempt_food_mask = FOOD_RABBIT_FOOT;
        }
        "llama" | "trader_llama" => {
            p.archetype = MobArchetype::Llama;
            p.max_health = 22.0;
            p.movement_speed = 0.225;
            p.step_height = 1.0;
            p.follow_range = 40.0;
            p.tempt_food_mask = FOOD_LLAMA;
        }
        "sniffer" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 14.0;
            p.movement_speed = 0.1;
            p.tempt_food_mask = FOOD_SEEDS;
        }
        "armadillo" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 12.0;
            p.movement_speed = 0.14;
            p.tempt_food_mask = FOOD_ARMADILLO;
        }
        "strider" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 20.0;
            p.movement_speed = 0.175;
            p.water_sensitive = true;
            p.tempt_food_mask = FOOD_STRIDER;
        }
        "turtle" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 30.0;
            p.movement_speed = 0.25;
            p.step_height = 1.0;
            p.can_breathe_underwater = true;
            p.nav_mode = NavMode::Amphibious;
            p.tempt_food_mask = FOOD_SEAGRASS;
        }
        "goat" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 10.0;
            p.movement_speed = 0.2;
            p.attack_damage = 2.0;
            p.safe_fall_dist = 10.0;
            p.tempt_food_mask = FOOD_WHEAT;
        }
        "panda" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 20.0;
            p.movement_speed = 0.15;
            p.attack_damage = 6.0;
            p.tempt_food_mask = FOOD_BAMBOO;
        }
        "wolf" => {
            p.archetype = MobArchetype::Wolf;
            p.max_health = 8.0;
            p.movement_speed = 0.3;
            p.attack_damage = 4.0;
        }
        "cat" | "ocelot" => {
            p.archetype = MobArchetype::CatOcelot;
            p.max_health = 10.0;
            p.movement_speed = 0.3;
            p.attack_damage = 3.0;
            p.fall_immune = true;
            p.tempt_food_mask = FOOD_FISH;
        }
        "fox" => {
            p.archetype = MobArchetype::Fox;
            p.max_health = 10.0;
            p.movement_speed = 0.3;
            p.attack_damage = 2.0;
            p.safe_fall_dist = 5.0;
            p.follow_range = 32.0;
            p.tempt_food_mask = FOOD_BERRIES;
        }
        "polar_bear" => {
            p.archetype = MobArchetype::PolarBear;
            p.max_health = 30.0;
            p.movement_speed = 0.25;
            p.follow_range = 20.0;
            p.attack_damage = 6.0;
        }
        "frog" => {
            p.archetype = MobArchetype::Frog;
            p.max_health = 10.0;
            p.movement_speed = 1.0;
            p.land_speed_mult = 0.1; // SmoothSwimmingMoveControl outsideWaterSpeedModifier=0.1F
            p.attack_damage = 10.0;
            p.step_height = 1.0;
            p.safe_fall_dist = 5.0;
            p.can_breathe_underwater = true;
            p.nav_mode = NavMode::Amphibious;
            p.tempt_food_mask = FOOD_SLIME_BALL;
        }

        // ---- NPCs & Golems ----
        "villager" => {
            p.archetype = MobArchetype::Villager;
            p.max_health = 20.0;
            p.movement_speed = 0.5;
            p.stroll_speed_mod = 0.5;
            p.xp_reward = 0;
        }
        "wandering_trader" => {
            // Vanilla `DefaultAttributes`: uses `Mob.createMobAttributes()` (MOVEMENT_SPEED=0.7), stroll 0.35.
            p.archetype = MobArchetype::Villager;
            p.max_health = 20.0;
            p.movement_speed = 0.7;
            p.stroll_speed_mod = 0.35;
            p.xp_reward = 0;
        }
        "iron_golem" => {
            p.archetype = MobArchetype::IronGolem;
            p.max_health = 100.0;
            p.movement_speed = 0.25;
            p.attack_damage = 15.0;
            p.knockback_resistance = 1.0;
            p.step_height = 1.0;
            p.fall_immune = true;
            p.can_breathe_underwater = true;
            p.xp_reward = 0;
        }
        "snow_golem" => {
            p.archetype = MobArchetype::SnowGolem;
            p.max_health = 4.0;
            p.movement_speed = 0.2;
            p.water_sensitive = true;
            p.xp_reward = 0;
        }
        "copper_golem" => {
            p.archetype = MobArchetype::CopperGolem;
            p.max_health = 12.0;
            p.movement_speed = 0.2;
            p.step_height = 1.0;
            p.xp_reward = 0;
        }

        // ---- Flying Passive / Ambient ----
        "bat" => {
            p.archetype = MobArchetype::FlyingPassive;
            p.max_health = 6.0;
            p.movement_speed = 0.25;
            p.flying_speed = 0.4;
            p.no_gravity_travel = true;
            p.fall_immune = true;
            p.nav_mode = NavMode::Fly;
            p.xp_reward = 0;
        }
        "bee" => {
            p.archetype = MobArchetype::FlyingPassive;
            p.max_health = 10.0;
            p.movement_speed = 0.3;
            p.flying_speed = 0.6;
            p.attack_damage = 2.0;
            p.no_gravity_travel = true;
            p.fall_immune = true;
            p.nav_mode = NavMode::Fly;
            p.tempt_food_mask = FOOD_FLOWER;
        }
        "parrot" => {
            p.archetype = MobArchetype::FlyingPassive;
            p.max_health = 6.0;
            p.movement_speed = 0.2;
            p.flying_speed = 0.4;
            p.attack_damage = 3.0;
            p.no_gravity_travel = true;
            p.fall_immune = true;
            p.nav_mode = NavMode::Fly;
        }
        "allay" => {
            p.archetype = MobArchetype::FlyingPassive;
            p.max_health = 20.0;
            p.movement_speed = 0.1;
            p.flying_speed = 0.1;
            p.attack_damage = 2.0;
            p.no_gravity_travel = true;
            p.fall_immune = true;
            p.nav_mode = NavMode::Fly;
            p.xp_reward = 0;
        }
        "happy_ghast" => {
            p.archetype = MobArchetype::FlyingPassive;
            p.max_health = 20.0;
            p.movement_speed = 0.05;
            p.flying_speed = 0.05;
            p.no_gravity_travel = true;
            p.fall_immune = true;
            p.nav_mode = NavMode::Fly;
            p.xp_reward = 0;
            p.tempt_food_mask = FOOD_SNOWBALL;
        }

        // ---- Aquatic mobs ----
        "cod" | "salmon" | "pufferfish" | "tropical_fish" => {
            p.archetype = MobArchetype::AquaticFish;
            p.max_health = 3.0;
            p.movement_speed = 0.7;
            p.land_speed_mult = 0.0;
            p.can_swim_only = true;
            p.can_breathe_underwater = true;
            p.can_float = false;
            p.nav_mode = NavMode::Swim;
        }
        "tadpole" => {
            p.archetype = MobArchetype::AquaticFish;
            p.max_health = 6.0;
            p.movement_speed = 1.0;
            p.land_speed_mult = 0.1;
            p.can_swim_only = true;
            p.can_breathe_underwater = true;
            p.can_float = false;
            p.nav_mode = NavMode::Swim;
            p.xp_reward = 0;
            p.tempt_food_mask = FOOD_SLIME_BALL;
        }
        "squid" | "glow_squid" => {
            p.archetype = MobArchetype::AquaticSquid;
            p.max_health = 10.0;
            p.movement_speed = 0.7;
            p.land_speed_mult = 0.0;
            p.can_swim_only = true;
            p.can_breathe_underwater = true;
            p.can_float = false;
            p.nav_mode = NavMode::Swim;
        }
        "dolphin" => {
            p.archetype = MobArchetype::AquaticSmart;
            p.max_health = 10.0;
            p.movement_speed = 1.2;
            p.land_speed_mult = 0.1;
            p.attack_damage = 3.0;
            p.can_swim_only = true;
            p.can_breathe_underwater = false;
            p.can_float = false;
            p.nav_mode = NavMode::Swim;
        }
        "axolotl" => {
            p.archetype = MobArchetype::AquaticSmart;
            p.max_health = 14.0;
            p.movement_speed = 1.0;
            p.land_speed_mult = 0.5;
            p.stroll_speed_mod = 0.5;
            p.attack_damage = 2.0;
            p.step_height = 1.0;
            p.can_breathe_underwater = true;
            p.can_float = false;
            p.nav_mode = NavMode::Amphibious;
            p.tempt_food_mask = FOOD_TROPICAL_FISH_BUCKET;
        }
        "nautilus" | "zombie_nautilus" => {
            p.archetype = MobArchetype::AquaticSmart;
            p.max_health = 15.0;
            p.movement_speed = if name == "zombie_nautilus" { 1.1 } else { 1.0 };
            p.land_speed_mult = 0.0;
            p.attack_damage = 3.0;
            p.knockback_resistance = 0.3;
            p.burns_in_sun = name == "zombie_nautilus";
            p.can_swim_only = true;
            p.can_breathe_underwater = true;
            p.can_float = false;
            p.nav_mode = NavMode::Swim;
        }
        "guardian" => {
            p.archetype = MobArchetype::Guardian;
            p.max_health = 30.0;
            p.movement_speed = 0.5;
            p.land_speed_mult = 0.0;
            p.attack_damage = 6.0;
            p.can_swim_only = true;
            p.can_breathe_underwater = true;
            p.can_float = false;
            p.nav_mode = NavMode::Swim;
            p.xp_reward = 10;
        }
        "elder_guardian" => {
            p.archetype = MobArchetype::Guardian;
            p.max_health = 80.0;
            p.movement_speed = 0.3;
            p.land_speed_mult = 0.0;
            p.attack_damage = 8.0;
            p.can_swim_only = true;
            p.can_breathe_underwater = true;
            p.can_float = false;
            p.nav_mode = NavMode::Swim;
            p.xp_reward = 10;
        }

        // ---- Core Overworld Hostiles ----
        "zombie" | "zombie_villager" | "husk" => {
            p.archetype = MobArchetype::Zombie;
            p.max_health = 20.0;
            p.follow_range = 35.0;
            p.movement_speed = 0.23;
            p.attack_damage = 3.0;
            p.armor = 2.0;
            p.burns_in_sun = name != "husk";
        }
        "drowned" => {
            p.archetype = MobArchetype::Zombie;
            p.max_health = 20.0;
            p.follow_range = 35.0;
            p.movement_speed = 0.23;
            p.attack_damage = 3.0;
            p.armor = 2.0;
            p.step_height = 1.0;
            p.burns_in_sun = true;
            p.can_float = false;
            p.nav_mode = NavMode::Amphibious;
        }
        "giant" => {
            p.archetype = MobArchetype::Giant;
            p.max_health = 100.0;
            p.movement_speed = 0.5;
            p.attack_damage = 50.0;
        }
        "skeleton" | "stray" | "bogged" | "parched" => {
            p.archetype = MobArchetype::Skeleton;
            p.max_health = if matches!(name, "bogged" | "parched") { 16.0 } else { 20.0 };
            p.follow_range = 16.0;
            p.movement_speed = 0.25;
            p.attack_damage = 2.0;
            p.burns_in_sun = name != "parched";
        }
        "wither_skeleton" => {
            p.archetype = MobArchetype::WitherSkeleton;
            p.max_health = 20.0;
            p.follow_range = 16.0;
            p.movement_speed = 0.25;
            p.attack_damage = 8.0;
        }
        "creeper" => {
            p.archetype = MobArchetype::Creeper;
            p.max_health = 20.0;
            p.follow_range = 16.0;
            p.movement_speed = 0.25;
            p.attack_damage = 0.0;
            p.stroll_speed_mod = 0.8;
        }
        "spider" => {
            p.archetype = MobArchetype::Spider;
            p.max_health = 16.0;
            p.follow_range = 16.0;
            p.movement_speed = 0.3;
            p.attack_damage = 2.0;
            p.stroll_speed_mod = 0.8;
        }
        "cave_spider" => {
            p.archetype = MobArchetype::Spider;
            p.max_health = 12.0;
            p.follow_range = 16.0;
            p.movement_speed = 0.3;
            p.attack_damage = 2.0;
            p.stroll_speed_mod = 0.8;
        }
        "enderman" => {
            p.archetype = MobArchetype::Enderman;
            p.max_health = 40.0;
            p.follow_range = 64.0;
            p.movement_speed = 0.3;
            p.attack_damage = 7.0;
            p.step_height = 1.0;
            p.water_sensitive = true;
        }
        "slime" | "magma_cube" | "sulfur_cube" => {
            p.archetype = MobArchetype::Slime;
            p.max_health = 16.0;
            p.movement_speed = 0.2;
            p.attack_damage = 4.0;
            p.fall_immune = name == "magma_cube";
            // Vanilla `MagmaCube.setSize`: armor = size * 3 (base default size 2 => 6.0, scaled dynamically by size).
            p.armor = if name == "magma_cube" { 6.0 } else { 0.0 };
        }
        "witch" => {
            p.archetype = MobArchetype::Witch;
            p.max_health = 26.0;
            p.movement_speed = 0.25;
            p.attack_damage = 0.0;
        }
        "silverfish" => {
            p.archetype = MobArchetype::Silverfish;
            p.max_health = 8.0;
            p.movement_speed = 0.25;
            p.attack_damage = 1.0;
        }
        "endermite" => {
            p.archetype = MobArchetype::Silverfish;
            p.max_health = 8.0;
            p.movement_speed = 0.25;
            p.attack_damage = 2.0;
            p.xp_reward = 3;
        }

        // ---- Nether & Piglins ----
        "zombified_piglin" => {
            p.archetype = MobArchetype::ZombifiedPiglin;
            p.max_health = 20.0;
            p.movement_speed = 0.23;
            p.attack_damage = 5.0;
            p.armor = 2.0;
        }
        "piglin" => {
            p.archetype = MobArchetype::Piglin;
            p.max_health = 16.0;
            p.movement_speed = 0.35;
            p.attack_damage = 5.0;
        }
        "piglin_brute" => {
            p.archetype = MobArchetype::PiglinBrute;
            p.max_health = 50.0;
            p.movement_speed = 0.35;
            p.attack_damage = 7.0;
            p.follow_range = 12.0;
            p.xp_reward = 20;
        }
        "hoglin" => {
            p.archetype = MobArchetype::Hoglin;
            p.max_health = 40.0;
            p.movement_speed = 0.3;
            p.stroll_speed_mod = 0.4;
            p.attack_damage = 6.0;
            p.attack_knockback = 1.0;
            p.knockback_resistance = 0.6;
        }
        "zoglin" => {
            p.archetype = MobArchetype::Zoglin;
            p.max_health = 40.0;
            p.movement_speed = 0.3;
            p.stroll_speed_mod = 0.4;
            p.attack_damage = 6.0;
            p.attack_knockback = 1.0;
            p.knockback_resistance = 0.6;
        }
        "blaze" => {
            p.archetype = MobArchetype::Blaze;
            p.max_health = 20.0;
            p.movement_speed = 0.23;
            p.flying_speed = 0.3;
            p.follow_range = 48.0;
            p.attack_damage = 6.0;
            p.water_sensitive = true;
            p.fall_immune = true;
            p.nav_mode = NavMode::Fly;
            p.xp_reward = 10;
        }
        "ghast" => {
            p.archetype = MobArchetype::Ghast;
            p.max_health = 10.0;
            p.movement_speed = 0.1;
            p.flying_speed = 0.06;
            p.follow_range = 100.0;
            p.attack_damage = 0.0;
            p.no_gravity_travel = true;
            p.fall_immune = true;
            p.nav_mode = NavMode::Fly;
        }

        // ---- Illagers & Raids ----
        "pillager" => {
            p.archetype = MobArchetype::Pillager;
            p.max_health = 24.0;
            p.movement_speed = 0.35;
            p.attack_damage = 5.0;
            p.follow_range = 32.0;
        }
        "vindicator" => {
            p.archetype = MobArchetype::Vindicator;
            p.max_health = 24.0;
            p.movement_speed = 0.35;
            p.attack_damage = 5.0;
            p.follow_range = 12.0;
        }
        "evoker" => {
            p.archetype = MobArchetype::Evoker;
            p.max_health = 24.0;
            p.movement_speed = 0.5;
            p.follow_range = 12.0;
            p.attack_damage = 0.0;
            p.xp_reward = 10;
        }
        "illusioner" => {
            p.archetype = MobArchetype::Illusioner;
            p.max_health = 32.0;
            p.movement_speed = 0.5;
            p.follow_range = 18.0;
            p.attack_damage = 2.0;
        }
        "ravager" => {
            p.archetype = MobArchetype::Ravager;
            p.max_health = 100.0;
            p.movement_speed = 0.3;
            p.attack_damage = 12.0;
            p.attack_knockback = 1.5;
            p.knockback_resistance = 0.75;
            p.follow_range = 32.0;
            p.step_height = 1.0;
            p.xp_reward = 20;
        }
        "vex" => {
            p.archetype = MobArchetype::Vex;
            p.max_health = 14.0;
            p.movement_speed = 0.3;
            p.flying_speed = 0.4;
            p.attack_damage = 4.0;
            p.no_gravity_travel = true;
            p.fall_immune = true;
            p.nav_mode = NavMode::Fly;
            p.xp_reward = 3;
        }

        // ---- Special / Flying / End / Bosses ----
        "phantom" => {
            p.archetype = MobArchetype::Phantom;
            p.max_health = 20.0;
            p.movement_speed = 0.3;
            p.flying_speed = 0.4;
            p.attack_damage = 2.0;
            p.follow_range = 64.0;
            p.burns_in_sun = true;
            p.no_gravity_travel = true;
            p.fall_immune = true;
            p.nav_mode = NavMode::Fly;
        }
        "breeze" => {
            p.archetype = MobArchetype::Breeze;
            p.max_health = 30.0;
            p.movement_speed = 0.63;
            p.stroll_speed_mod = 0.6;
            p.follow_range = 24.0;
            p.attack_damage = 3.0;
            p.fall_immune = true;
            p.xp_reward = 10;
        }
        "shulker" => {
            p.archetype = MobArchetype::Shulker;
            p.max_health = 30.0;
            p.movement_speed = 0.0;
            // Base armor is 0; `COVERED_ARMOR_MODIFIER` (+20) is applied dynamically in `hurt_mob` when closed (`shulker_peek == 0`).
            p.armor = 0.0;
            p.no_gravity_travel = true;
            p.fall_immune = true;
        }
        "warden" => {
            p.archetype = MobArchetype::Warden;
            p.max_health = 500.0;
            p.movement_speed = 0.3;
            p.stroll_speed_mod = 0.5;
            p.attack_damage = 30.0;
            p.attack_knockback = 1.5;
            p.knockback_resistance = 1.0;
            p.follow_range = 24.0;
            p.step_height = 1.0;
            p.xp_reward = 5;
        }
        "creaking" => {
            p.archetype = MobArchetype::Creaking;
            p.max_health = 1.0;
            p.movement_speed = 0.4;
            p.stroll_speed_mod = 0.3;
            p.attack_damage = 3.0;
            p.follow_range = 32.0;
            p.step_height = 1.0625;
            p.xp_reward = 0;
        }
        "wither" => {
            p.archetype = MobArchetype::WitherBoss;
            p.max_health = 300.0;
            p.movement_speed = 0.6;
            p.flying_speed = 0.6;
            p.follow_range = 40.0;
            p.armor = 4.0;
            p.no_gravity_travel = true;
            p.fall_immune = true;
            p.nav_mode = NavMode::Fly;
            p.xp_reward = 50;
        }
        "ender_dragon" => {
            p.archetype = MobArchetype::EnderDragon;
            p.max_health = 200.0;
            p.movement_speed = 0.7;
            p.flying_speed = 0.7;
            p.follow_range = 128.0;
            p.attack_damage = 10.0;
            p.no_gravity_travel = true;
            p.fall_immune = true;
            p.nav_mode = NavMode::Fly;
            p.xp_reward = 500;
        }
        _ => {}
    }

    // Per-mob pathfinding malus & door/breach flags (`CopperGolem.java`, `Strider.java`, `EnderMan.java`, `Goat.java`, `Fox.java`, `Dolphin.java`)
    p.path_malus_kind = match name {
        "strider" => MALUS_STRIDER,
        "enderman" => MALUS_ENDERMAN,
        "blaze" => MALUS_BLAZE,
        "snow_golem" => MALUS_SNOW_GOLEM,
        "copper_golem" => MALUS_COPPER_GOLEM,
        "goat" => MALUS_GOAT,
        "fox" => MALUS_FOX,
        "zombified_piglin" | "wither_skeleton" | "magma_cube" | "piglin" | "piglin_brute" | "hoglin" => MALUS_NETHER_FIRE,
        _ => MALUS_DEFAULT,
    };
    p.can_open_doors = matches!(
        name,
        "villager" | "wandering_trader" | "vindicator" | "pillager" | "evoker" | "illusioner"
            | "piglin" | "piglin_brute" | "copper_golem"
    );
    p.allow_breaching = name == "dolphin";

    p
}

fn compute_role_mask(name: &str, category: MobCategory) -> u64 {
    let mut m = 0u64;
    if category == MobCategory::Monster {
        m |= ROLE_MONSTER;
    }
    let is_undead = matches!(
        name,
        "zombie"
            | "zombie_villager"
            | "husk"
            | "drowned"
            | "zombified_piglin"
            | "zoglin"
            | "skeleton"
            | "stray"
            | "bogged"
            | "parched"
            | "wither_skeleton"
            | "wither"
            | "phantom"
            | "skeleton_horse"
            | "zombie_horse"
            | "zombie_nautilus"
            | "camel_husk"
            | "giant"
    );
    if is_undead {
        m |= ROLE_UNDEAD;
    } else {
        m |= ROLE_NON_UNDEAD;
    }
    match name {
        "villager" => m |= ROLE_VILLAGER,
        "wandering_trader" => m |= ROLE_VILLAGER | ROLE_WANDERING_TRADER,
        "iron_golem" => m |= ROLE_IRON_GOLEM,
        "snow_golem" => m |= ROLE_SNOW_GOLEM,
        "cat" | "ocelot" => m |= ROLE_CAT_OCELOT,
        "wolf" => m |= ROLE_WOLF,
        "creeper" => m |= ROLE_CREEPER,
        "endermite" => m |= ROLE_ENDERMITE,
        "zombie" | "husk" | "drowned" | "zombie_villager" => {
            m |= ROLE_ZOMBIE_GROUP;
            if name == "drowned" {
                m |= ROLE_DROWNED_GUARDIAN | ROLE_NOT_SCARY_PUFFERFISH;
            }
        }
        "camel_husk" => m |= ROLE_PASSIVE_ANIMAL,
        "pillager" | "vindicator" | "evoker" | "illusioner" | "ravager" => m |= ROLE_ILLAGER | ROLE_RAIDER,
        "vex" => m |= ROLE_ILLAGER,
        "zombified_piglin" => m |= ROLE_ZOMBIFIED_PIGLIN,
        "piglin" | "piglin_brute" => m |= ROLE_PIGLIN,
        "hoglin" => m |= ROLE_HOGLIN,
        "zoglin" => m |= ROLE_ZOGLIN,
        "magma_cube" => m |= ROLE_MAGMA_CUBE,
        "sheep" => m |= ROLE_SHEEP | ROLE_PASSIVE_ANIMAL,
        "rabbit" => m |= ROLE_RABBIT | ROLE_PASSIVE_ANIMAL,
        "skeleton" | "stray" | "bogged" | "wither_skeleton" | "parched" => m |= ROLE_SKELETON_GROUP,
        "cod" | "salmon" | "tropical_fish" => m |= ROLE_AQUATIC_PREY | ROLE_SCHOOLING_FISH | ROLE_NOT_SCARY_PUFFERFISH,
        "pufferfish" | "tadpole" => m |= ROLE_AQUATIC_PREY | ROLE_NOT_SCARY_PUFFERFISH,
        "squid" | "glow_squid" => m |= ROLE_AQUATIC_PREY | ROLE_GUARDIAN_PREY | ROLE_NOT_SCARY_PUFFERFISH,
        "axolotl" => m |= ROLE_GUARDIAN_PREY | ROLE_NOT_SCARY_PUFFERFISH,
        "dolphin" => m |= ROLE_DOLPHIN | ROLE_NOT_SCARY_PUFFERFISH,
        "nautilus" | "zombie_nautilus" => m |= ROLE_NOT_SCARY_PUFFERFISH,
        "guardian" | "elder_guardian" => m |= ROLE_DROWNED_GUARDIAN | ROLE_GUARDIAN | ROLE_NOT_SCARY_PUFFERFISH,
        "shulker" => m |= ROLE_SHULKER,
        "bee" => m |= ROLE_BEE,
        "allay" => m |= ROLE_ALLAY,
        "silverfish" => m |= ROLE_SILVERFISH,
        "turtle" => m |= ROLE_TURTLE | ROLE_NOT_SCARY_PUFFERFISH,
        "witch" => m |= ROLE_WITCH | ROLE_RAIDER,
        "blaze" => m |= ROLE_BLAZE,
        "enderman" => m |= ROLE_ENDERMAN,
        "fox" => m |= ROLE_FOX,
        "chicken" => m |= ROLE_CHICKEN | ROLE_PASSIVE_ANIMAL,
        "spider" | "cave_spider" => m |= ROLE_SPIDER,
        "armadillo" => m |= ROLE_ARMADILLO | ROLE_PASSIVE_ANIMAL,
        "polar_bear" => m |= ROLE_POLAR_BEAR | ROLE_PASSIVE_ANIMAL,
        "llama" | "trader_llama" => m |= ROLE_LLAMA | ROLE_PASSIVE_ANIMAL,
        "panda" => m |= ROLE_PANDA | ROLE_PASSIVE_ANIMAL,
        "pig" | "cow" | "mooshroom" | "horse" | "donkey" | "mule" | "camel" | "goat" | "sniffer" => {
            m |= ROLE_PASSIVE_ANIMAL;
        }
        _ => {}
    }
    m
}

pub fn profile(ty: u16) -> &'static MobProfile {
    static TABLE: OnceLock<Vec<MobProfile>> = OnceLock::new();
    let tbl = TABLE.get_or_init(|| {
        let e = &rine_data::get().entities;
        e.list
            .iter()
            .enumerate()
            .map(|(i, t)| build_profile(t, e.defaults_snbt.get(i).and_then(|s| *s)))
            .collect()
    });
    tbl.get(ty as usize).unwrap_or(&MobProfile::NON_MOB)
}

#[inline]
pub fn next_u64(state: &mut u64) -> u64 {
    let mut x = *state;
    if x == 0 {
        x = 0x9E37_79B9_7F4A_7C15;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

#[inline]
pub fn next_f32(state: &mut u64) -> f32 {
    ((next_u64(state) >> 40) as f32) * (1.0 / ((1u32 << 24) as f32))
}

#[inline]
pub fn next_f64(state: &mut u64) -> f64 {
    ((next_u64(state) >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
}

#[inline]
pub fn next_int(state: &mut u64, bound: i32) -> i32 {
    if bound <= 1 {
        return 0;
    }
    (next_u64(state) % (bound as u64)) as i32
}

/// Precomputed vanilla 26.3 sound events per entity type (`Mob.getAmbientSound`,
/// `LivingEntity.getHurtSound`, `LivingEntity.getDeathSound`, `AbstractFish.getFlopSound`).
#[derive(Clone, Copy, Debug)]
pub struct MobSounds {
    pub ambient: Option<&'static str>,
    pub ambient_water: Option<&'static str>,
    pub hurt: Option<&'static str>,
    pub death: Option<&'static str>,
    pub flop: Option<&'static str>,
    pub ambient_interval: i32,
    /// Protocol `SoundSource`: 5 = hostile, 6 = neutral.
    pub category: i32,
    pub volume: f32,
}

fn leak_str(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn build_mob_sounds(ty: u16, name: &str, cat: MobCategory) -> MobSounds {
    let sounds = rine_data::get().registries.reg("minecraft:sound_event");
    let has = |k: &str| sounds.id(k).is_some();
    let resolve = |cand: &str| -> Option<&'static str> {
        if has(cand) {
            Some(leak_str(cand.to_string()))
        } else {
            None
        }
    };

    let stem = match name {
        "pufferfish" => "puffer_fish",
        "mooshroom" => "cow",
        "cave_spider" => "spider",
        "trader_llama" => "llama",
        "giant" => "zombie",
        other => other,
    };

    let ambient = match name {
        "creeper" | "iron_golem" | "snow_golem" | "slime" | "magma_cube" | "cod" | "salmon"
        | "tropical_fish" | "pufferfish" | "tadpole" | "armor_stand" | "mannequin" => None,
        "allay" => resolve("minecraft:entity.allay.ambient_without_item"),
        "axolotl" => resolve("minecraft:entity.axolotl.idle_air"),
        "bee" => resolve("minecraft:entity.bee.loop"),
        "breeze" => resolve("minecraft:entity.breeze.idle_ground"),
        "sniffer" => resolve("minecraft:entity.sniffer.idle"),
        "turtle" => resolve("minecraft:entity.turtle.ambient_land"),
        "guardian" | "elder_guardian" => resolve(&format!("minecraft:entity.{stem}.ambient_land")),
        _ => resolve(&format!("minecraft:entity.{stem}.ambient")),
    };

    let ambient_water = match name {
        "axolotl" => resolve("minecraft:entity.axolotl.idle_water"),
        "dolphin" => resolve("minecraft:entity.dolphin.ambient_water"),
        "drowned" => resolve("minecraft:entity.drowned.ambient_water"),
        "skeleton_horse" => resolve("minecraft:entity.skeleton_horse.ambient_water"),
        "guardian" | "elder_guardian" => resolve(&format!("minecraft:entity.{stem}.ambient")),
        _ => None,
    };

    let hurt = resolve(&format!("minecraft:entity.{stem}.hurt"));
    let death = resolve(&format!("minecraft:entity.{stem}.death"));
    let flop = resolve(&format!("minecraft:entity.{stem}.flop"));

    let volume = match name {
        "ghast" => 10.0,
        "ender_dragon" => 5.0,
        "warden" => 4.0,
        "cow" | "mooshroom" => 0.4,
        "bat" => 0.1,
        _ => 1.0,
    };
    let category = if !cat.is_friendly() { 5 } else { 6 };
    let ambient_interval = match name {
        "villager" | "wandering_trader" | "pig" | "cow" | "sheep" | "chicken" => 80,
        "cat" | "wolf" | "fox" | "horse" | "donkey" | "mule" | "llama" => 120,
        "guardian" | "elder_guardian" => 160,
        _ => 80,
    };
    let _ = ty;

    MobSounds { ambient, ambient_water, hurt, death, flop, ambient_interval, category, volume }
}

/// O(1) lookup of vanilla 26.3 sound events for entity type `ty`.
#[inline]
pub fn mob_sounds(ty: u16) -> &'static MobSounds {
    static SOUNDS: OnceLock<Vec<MobSounds>> = OnceLock::new();
    let table = SOUNDS.get_or_init(|| {
        let ents = &rine_data::get().entities;
        ents.list
            .iter()
            .enumerate()
            .map(|(i, e)| build_mob_sounds(i as u16, &e.name, MobCategory::from_str_name(&e.category)))
            .collect()
    });
    static EMPTY: MobSounds = MobSounds {
        ambient: None,
        ambient_water: None,
        hurt: None,
        death: None,
        flop: None,
        ambient_interval: 80,
        category: 6,
        volume: 1.0,
    };
    table.get(ty as usize).unwrap_or(&EMPTY)
}

/// Vanilla `LivingEntity.getVoicePitch()`: `(rand - rand) * 0.2 + (baby ? 1.5 : 1.0)`.
#[inline]
pub fn voice_pitch(is_baby: bool, rng: &mut u64) -> f32 {
    let base = if is_baby { 1.5 } else { 1.0 };
    (next_f32(rng) - next_f32(rng)) * 0.2 + base
}

/// Precomputed O(1) block-id -> vanilla `SoundType.getStepSound()` table (`Entity.playStepSound`).
/// Built once on first use; zero allocations and zero string comparisons on the hot tick path.
pub fn block_step_sound(state_id: u16) -> Option<&'static str> {
    static LUT: OnceLock<Vec<Option<&'static str>>> = OnceLock::new();
    let blocks = &rine_data::get().blocks;
    let table = LUT.get_or_init(|| {
        blocks
            .blocks
            .iter()
            .map(|b| {
                let n = b.name.strip_prefix("minecraft:").unwrap_or(&b.name);
                if n == "air" || n == "cave_air" || n == "void_air" || n == "water" || n == "lava" {
                    None
                } else if n.contains("wool") || n.contains("carpet") {
                    Some("minecraft:block.wool.step")
                } else if n.contains("sand") && !n.contains("sandstone") {
                    Some("minecraft:block.sand.step")
                } else if n == "gravel" || n == "dirt" || n == "coarse_dirt" || n == "rooted_dirt" || n == "farmland" || n == "dirt_path" || n == "clay" || n == "mud" {
                    Some("minecraft:block.gravel.step")
                } else if n.contains("grass") || n.contains("leaves") || n.contains("moss") || n == "podzol" || n == "mycelium" {
                    Some("minecraft:block.grass.step")
                } else if n.contains("snow") {
                    Some("minecraft:block.snow.step")
                } else if n.contains("glass") || n.contains("ice") {
                    Some("minecraft:block.glass.step")
                } else if n.contains("plank") || n.contains("log") || n.contains("wood") || n.contains("fence") || n.contains("chest") || n.contains("barrel") || n.contains("crafting_table") || n.contains("bookshelf") {
                    Some("minecraft:block.wood.step")
                } else if n.contains("iron") || n.contains("gold") || n.contains("copper") || n.contains("anvil") || n.contains("chain") || n.contains("cauldron") {
                    Some("minecraft:block.metal.step")
                } else if n.contains("netherrack") || n.contains("nylium") {
                    Some("minecraft:block.netherrack.step")
                } else if n.contains("deepslate") {
                    Some("minecraft:block.deepslate.step")
                } else if n.contains("sculk") {
                    Some("minecraft:block.sculk.step")
                } else if n.contains("amethyst") {
                    Some("minecraft:block.amethyst_block.step")
                } else {
                    Some("minecraft:block.stone.step")
                }
            })
            .collect()
    });
    let bid = blocks.state(state_id).block as usize;
    table.get(bid).copied().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mob_profiles_match_vanilla_stats() {
        rine_data::init();
        let e = &rine_data::get().entities;

        let z = profile(e.id("zombie").unwrap() as u16);
        assert!(z.is_mob && z.archetype == MobArchetype::Zombie);
        assert_eq!(z.max_health, 20.0);
        assert_eq!(z.follow_range, 35.0);
        assert_eq!(z.armor, 2.0);
        assert!(z.burns_in_sun);

        let p = profile(e.id("pig").unwrap() as u16);
        assert!(p.is_mob && p.archetype == MobArchetype::PassiveAnimal);
        assert_eq!(p.max_health, 10.0);

        let w = profile(e.id("warden").unwrap() as u16);
        assert!(w.is_mob && w.archetype == MobArchetype::Warden);
        assert_eq!(w.max_health, 500.0);
        assert_eq!(w.attack_damage, 30.0);

        let g = profile(e.id("ghast").unwrap() as u16);
        assert!(g.is_mob && g.archetype == MobArchetype::Ghast && g.nav_mode == NavMode::Fly);
        assert_eq!(g.follow_range, 100.0);

        let mob_count = e.list.iter().enumerate().filter(|(i, _)| profile(*i as u16).is_mob).count();
        assert!(mob_count >= 90, "expected >= 90 mob profiles, got {mob_count}");

        let item = profile(e.id("item").unwrap() as u16);
        assert!(!item.is_mob);
        let stand = profile(e.id("armor_stand").unwrap() as u16);
        assert!(!stand.is_mob);

        let tadpole = mob_sounds(e.id("tadpole").unwrap() as u16);
        assert_eq!(tadpole.ambient, None);
        assert_eq!(tadpole.flop, Some("minecraft:entity.tadpole.flop"));
        assert_eq!(tadpole.hurt, Some("minecraft:entity.tadpole.hurt"));
        assert_eq!(tadpole.death, Some("minecraft:entity.tadpole.death"));

        let cow = mob_sounds(e.id("cow").unwrap() as u16);
        assert_eq!(cow.ambient, Some("minecraft:entity.cow.ambient"));
        assert_eq!(cow.hurt, Some("minecraft:entity.cow.hurt"));
        assert_eq!(cow.death, Some("minecraft:entity.cow.death"));

        let puff = mob_sounds(e.id("pufferfish").unwrap() as u16);
        assert_eq!(puff.flop, Some("minecraft:entity.puffer_fish.flop"));
        assert_eq!(puff.hurt, Some("minecraft:entity.puffer_fish.hurt"));

        let z_snd = mob_sounds(e.id("zombie").unwrap() as u16);
        assert_eq!(z_snd.ambient, Some("minecraft:entity.zombie.ambient"));
        assert_eq!(z_snd.category, 5);
    }
}
