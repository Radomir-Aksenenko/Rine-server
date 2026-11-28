//! Precomputed vanilla 26.3 mob attribute, category, and behavior profiles.
//!
//! Indexed directly by entity type id (`u16`) via `OnceLock<Vec<MobProfile>>` for
//! O(1) zero-allocation lookups during tick simulation and AI goal registration.

use std::sync::OnceLock;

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

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MobArchetype {
    PassiveAnimal,
    Zombie,
    Skeleton,
    Creeper,
    Spider,
    GenericHostile,
    GenericPassive,
    FlyingAmbient,
    Aquatic,
}

#[derive(Copy, Clone, Debug)]
pub struct MobProfile {
    pub is_mob: bool,
    pub category: MobCategory,
    pub archetype: MobArchetype,
    pub max_health: f32,
    pub movement_speed: f32,
    pub follow_range: f32,
    pub attack_damage: f32,
    pub armor: f32,
    pub knockback_resistance: f32,
    pub step_height: f32,
    pub max_fall_dist: i32,
    pub burns_in_sun: bool,
    pub can_float: bool,
    pub can_swim_only: bool,
    pub no_gravity_travel: bool,
    pub xp_reward: i32,
    pub attack_speed_mod: f32,
    pub stroll_speed_mod: f32,
    pub tempt_food_mask: u8,
}

impl MobProfile {
    const NON_MOB: Self = Self {
        is_mob: false,
        category: MobCategory::Misc,
        archetype: MobArchetype::GenericPassive,
        max_health: 20.0,
        movement_speed: 0.25,
        follow_range: 16.0,
        attack_damage: 0.0,
        armor: 0.0,
        knockback_resistance: 0.0,
        step_height: 0.6,
        max_fall_dist: 3,
        burns_in_sun: false,
        can_float: true,
        can_swim_only: false,
        no_gravity_travel: false,
        xp_reward: 0,
        attack_speed_mod: 1.0,
        stroll_speed_mod: 1.0,
        tempt_food_mask: 0,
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

    let mut p = MobProfile {
        is_mob: true,
        category,
        archetype: if category == MobCategory::Monster {
            MobArchetype::GenericHostile
        } else if matches!(category, MobCategory::WaterCreature | MobCategory::WaterAmbient | MobCategory::UndergroundWaterCreature | MobCategory::Axolotls) {
            MobArchetype::Aquatic
        } else {
            MobArchetype::PassiveAnimal
        },
        max_health: base_health,
        movement_speed: if category == MobCategory::Monster { 0.25 } else { 0.2 },
        follow_range: if category == MobCategory::Monster { 16.0 } else { 16.0 },
        attack_damage: if category == MobCategory::Monster { 3.0 } else { 0.0 },
        armor: 0.0,
        knockback_resistance: 0.0,
        step_height: 0.6,
        max_fall_dist: 3,
        burns_in_sun: false,
        can_float: true,
        can_swim_only: matches!(category, MobCategory::WaterCreature | MobCategory::WaterAmbient | MobCategory::UndergroundWaterCreature),
        no_gravity_travel: matches!(name, "ender_dragon" | "wither" | "ghast" | "happy_ghast" | "phantom" | "vex" | "shulker" | "bat" | "bee" | "parrot" | "allay" | "blaze" | "breeze"),
        xp_reward: if category == MobCategory::Monster { 5 } else { 1 },
        attack_speed_mod: 1.0,
        stroll_speed_mod: 1.0,
        tempt_food_mask: 0,
    };

    match name {
        // Passive farm / land animals
        "pig" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 10.0;
            p.movement_speed = 0.25;
            p.stroll_speed_mod = 1.0;
            p.tempt_food_mask = 1 << 1;
        }
        "cow" | "mooshroom" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 10.0;
            p.movement_speed = 0.2;
            p.stroll_speed_mod = 1.0;
            p.tempt_food_mask = 1 << 0;
        }
        "sheep" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 8.0;
            p.movement_speed = 0.23;
            p.stroll_speed_mod = 1.0;
            p.tempt_food_mask = 1 << 0;
        }
        "chicken" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 4.0;
            p.movement_speed = 0.25;
            p.stroll_speed_mod = 1.0;
            p.tempt_food_mask = 1 << 2;
        }
        "rabbit" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.max_health = 3.0;
            p.movement_speed = 0.3;
            p.tempt_food_mask = 1 << 3;
        }
        "horse" | "donkey" | "mule" | "llama" | "trader_llama" | "camel" | "sniffer" => {
            p.archetype = MobArchetype::PassiveAnimal;
            p.step_height = 1.0;
            p.movement_speed = 0.225;
        }
        "wolf" => {
            p.archetype = MobArchetype::GenericPassive;
            p.max_health = 8.0;
            p.movement_speed = 0.3;
            p.attack_damage = 4.0;
        }
        "villager" | "wandering_trader" => {
            p.archetype = MobArchetype::GenericPassive;
            p.max_health = 20.0;
            p.movement_speed = 0.5;
            p.xp_reward = 0;
        }
        "iron_golem" => {
            p.archetype = MobArchetype::GenericPassive;
            p.max_health = 100.0;
            p.movement_speed = 0.25;
            p.attack_damage = 15.0;
            p.knockback_resistance = 1.0;
            p.step_height = 1.0;
            p.xp_reward = 0;
        }
        "bat" | "allay" | "bee" | "parrot" => {
            p.archetype = MobArchetype::FlyingAmbient;
            p.xp_reward = 0;
        }

        // Core Overworld hostiles (exact vanilla 26.3 attributes)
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
            p.burns_in_sun = true;
            p.can_float = false;
        }
        "skeleton" | "stray" | "bogged" | "parched" => {
            p.archetype = MobArchetype::Skeleton;
            p.max_health = if name == "bogged" { 16.0 } else { 20.0 };
            p.follow_range = 16.0;
            p.movement_speed = 0.25;
            p.attack_damage = 2.0;
            p.burns_in_sun = name != "parched";
        }
        "wither_skeleton" => {
            p.archetype = MobArchetype::GenericHostile;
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
            p.archetype = MobArchetype::GenericHostile;
            p.max_health = 40.0;
            p.follow_range = 64.0;
            p.movement_speed = 0.3;
            p.attack_damage = 7.0;
            p.step_height = 1.0;
        }
        "witch" => {
            p.archetype = MobArchetype::GenericHostile;
            p.max_health = 26.0;
            p.movement_speed = 0.25;
            p.attack_damage = 0.0;
        }
        "slime" | "magma_cube" => {
            p.archetype = MobArchetype::GenericHostile;
            p.max_health = 16.0;
            p.movement_speed = 0.2;
            p.attack_damage = 4.0;
        }
        "phantom" | "vex" | "ghast" | "blaze" | "breeze" => {
            p.archetype = MobArchetype::FlyingAmbient;
            p.burns_in_sun = name == "phantom";
        }
        "pillager" | "vindicator" | "evoker" | "ravager" => {
            p.archetype = MobArchetype::GenericHostile;
            p.step_height = if name == "ravager" { 1.0 } else { 0.6 };
            p.xp_reward = if name == "ravager" { 20 } else { 5 };
        }
        "warden" => {
            p.archetype = MobArchetype::GenericHostile;
            p.max_health = 500.0;
            p.movement_speed = 0.3;
            p.attack_damage = 30.0;
            p.knockback_resistance = 1.0;
            p.step_height = 1.0;
        }
        _ => {}
    }

    p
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
    (next_u64(state) >> 40) as f32 / (1u64 << 24) as f32
}

#[inline]
pub fn next_f64(state: &mut u64) -> f64 {
    (next_u64(state) >> 11) as f64 / (1u64 << 53) as f64
}

#[inline]
pub fn next_int(state: &mut u64, bound: i32) -> i32 {
    if bound <= 1 {
        return 0;
    }
    (next_u64(state) % (bound as u64)) as i32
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
        assert!(z.burns_in_sun);

        let p = profile(e.id("pig").unwrap() as u16);
        assert!(p.is_mob && p.archetype == MobArchetype::PassiveAnimal);
        assert_eq!(p.max_health, 10.0);

        let sp = profile(e.id("spider").unwrap() as u16);
        assert!(sp.is_mob && sp.max_health == 16.0);

        let item = profile(e.id("item").unwrap() as u16);
        assert!(!item.is_mob);
        let armor_stand = profile(e.id("armor_stand").unwrap() as u16);
        assert!(!armor_stand.is_mob);
    }
}
