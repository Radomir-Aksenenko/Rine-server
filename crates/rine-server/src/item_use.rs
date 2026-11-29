//! Vanilla 26.3 item-use tables and pure domain helpers (`FireworkRocketItem`,
//! `Equippable`, `CrossbowItem`, `TridentItem`, `WindChargeItem`, `PotionItem`,
//! `InstrumentItem`, `CarvedPumpkinBlock` golems, `WitherSkullBlock`,
//! `EndPortalFrameBlock`).
//!
//! Pure leaf module below `game`: compiles all item classifications into a flat
//! `Vec<ItemUseKind>` indexed by item registry id once at startup so hot-path
//! lookups are O(1) with zero string comparisons or allocations.

use crate::components;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use std::sync::OnceLock;

/// Armor / equipment window-0 slot indices (vanilla `InventoryMenu`).
pub const SLOT_HEAD: usize = 5;
pub const SLOT_CHEST: usize = 6;
pub const SLOT_LEGS: usize = 7;
pub const SLOT_FEET: usize = 8;

/// Elytra max durability (`Items.ELYTRA`).
pub const ELYTRA_MAX_DAMAGE: u16 = 432;

/// Equipment spec for right-click equip (`Equippable.swapWithEquipmentSlot`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EquipSpec {
    pub slot: u8,
    pub sound: &'static str,
}

/// O(1) item-use classification indexed by `item_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemUseKind {
    None,
    FireworkRocket,
    Equippable(EquipSpec),
    Crossbow,
    Trident,
    WindCharge,
    ExperienceBottle,
    SplashPotion,
    LingeringPotion,
    DrinkPotion,
    OminousBottle,
    EnderEye,
    FishingRod,
    Spyglass,
    GoatHorn,
    GlassBottle,
    ArmorStand,
    EndCrystal,
    Minecart(u16),
    Boat(u16),
    Hanging(u16),
    Shears,
    NameTag,
    Bucket,
    Bowl,
    FlintAndSteel,
    FireCharge,
    Saddle,
    Brush,
}

struct ItemUseLut {
    by_item: Vec<ItemUseKind>,
    elytra_item: u32,
    firework_item: u32,
    arrow_items: Vec<bool>,
    chorus_fruit_item: u32,
    glass_bottle_item: u32,
    potion_item: u32,
    milk_bucket_item: u32,
    mushroom_stew_item: u32,
    pumpkin_seeds_item: u32,
    honeycomb_item: u32,
    honey_bottle_item: u32,
}

fn build_lut() -> ItemUseLut {
    let d = rine_data::get();
    let n = d.items.items.len();
    let mut by_item = vec![ItemUseKind::None; n];
    let mut arrow_items = vec![false; n];
    let mut elytra_item = 0;
    let mut firework_item = 0;
    let mut chorus_fruit_item = 0;
    let mut glass_bottle_item = 0;
    let mut potion_item = 0;
    let mut milk_bucket_item = 0;
    let mut mushroom_stew_item = 0;
    let mut pumpkin_seeds_item = 0;
    let mut honeycomb_item = 0;
    let mut honey_bottle_item = 0;

    for it in &d.items.items {
        let id = it.id as usize;
        let s = it.name.strip_prefix("minecraft:").unwrap_or(&it.name);
        match s {
            "elytra" => {
                elytra_item = it.id;
                by_item[id] = ItemUseKind::Equippable(EquipSpec { slot: SLOT_CHEST as u8, sound: "minecraft:item.armor.equip_elytra" });
            }
            "firework_rocket" => {
                firework_item = it.id;
                by_item[id] = ItemUseKind::FireworkRocket;
            }
            "chorus_fruit" => chorus_fruit_item = it.id,
            "glass_bottle" => {
                glass_bottle_item = it.id;
                by_item[id] = ItemUseKind::GlassBottle;
            }
            "potion" => {
                potion_item = it.id;
                by_item[id] = ItemUseKind::DrinkPotion;
            }
            "ominous_bottle" => by_item[id] = ItemUseKind::OminousBottle,
            "splash_potion" => by_item[id] = ItemUseKind::SplashPotion,
            "lingering_potion" => by_item[id] = ItemUseKind::LingeringPotion,
            "experience_bottle" => by_item[id] = ItemUseKind::ExperienceBottle,
            "crossbow" => by_item[id] = ItemUseKind::Crossbow,
            "trident" => by_item[id] = ItemUseKind::Trident,
            "wind_charge" => by_item[id] = ItemUseKind::WindCharge,
            "ender_eye" => by_item[id] = ItemUseKind::EnderEye,
            "fishing_rod" => by_item[id] = ItemUseKind::FishingRod,
            "spyglass" => by_item[id] = ItemUseKind::Spyglass,
            "goat_horn" => by_item[id] = ItemUseKind::GoatHorn,
            "armor_stand" => by_item[id] = ItemUseKind::ArmorStand,
            "end_crystal" => by_item[id] = ItemUseKind::EndCrystal,
            "shears" => by_item[id] = ItemUseKind::Shears,
            "name_tag" => by_item[id] = ItemUseKind::NameTag,
            "bucket" => by_item[id] = ItemUseKind::Bucket,
            "bowl" => by_item[id] = ItemUseKind::Bowl,
            "flint_and_steel" => by_item[id] = ItemUseKind::FlintAndSteel,
            "fire_charge" => by_item[id] = ItemUseKind::FireCharge,
            "saddle" => by_item[id] = ItemUseKind::Saddle,
            "brush" => by_item[id] = ItemUseKind::Brush,
            "milk_bucket" => milk_bucket_item = it.id,
            "mushroom_stew" => mushroom_stew_item = it.id,
            "pumpkin_seeds" => pumpkin_seeds_item = it.id,
            "honeycomb" => honeycomb_item = it.id,
            "honey_bottle" => honey_bottle_item = it.id,
            "arrow" | "spectral_arrow" | "tipped_arrow" => arrow_items[id] = true,
            "item_frame" | "glow_item_frame" | "painting" => {
                if let Some(eid) = d.entities.id(s) {
                    by_item[id] = ItemUseKind::Hanging(eid as u16);
                }
            }
            "carved_pumpkin" => {
                by_item[id] = ItemUseKind::Equippable(EquipSpec { slot: SLOT_HEAD as u8, sound: "minecraft:item.armor.equip_generic" });
            }
            _ => {
                if s.ends_with("minecart") {
                    if let Some(eid) = d.entities.id(s) {
                        by_item[id] = ItemUseKind::Minecart(eid as u16);
                    }
                } else if s.ends_with("_boat") || s.ends_with("_raft") {
                    if let Some(eid) = d.entities.id(s) {
                        by_item[id] = ItemUseKind::Boat(eid as u16);
                    }
                } else if let Some(spec) = classify_equippable(s) {
                    by_item[id] = ItemUseKind::Equippable(spec);
                }
            }
        }
    }

    ItemUseLut {
        by_item,
        elytra_item,
        firework_item,
        arrow_items,
        chorus_fruit_item,
        glass_bottle_item,
        potion_item,
        milk_bucket_item,
        mushroom_stew_item,
        pumpkin_seeds_item,
        honeycomb_item,
        honey_bottle_item,
    }
}

fn classify_equippable(short: &str) -> Option<EquipSpec> {
    if short.ends_with("_skull") || short.ends_with("_head") {
        return Some(EquipSpec { slot: SLOT_HEAD as u8, sound: "minecraft:item.armor.equip_generic" });
    }
    let slot = if short.ends_with("_helmet") {
        SLOT_HEAD as u8
    } else if short.ends_with("_chestplate") {
        SLOT_CHEST as u8
    } else if short.ends_with("_leggings") {
        SLOT_LEGS as u8
    } else if short.ends_with("_boots") {
        SLOT_FEET as u8
    } else {
        return None;
    };
    let sound = if short.starts_with("leather_") {
        "minecraft:item.armor.equip_leather"
    } else if short.starts_with("chainmail_") {
        "minecraft:item.armor.equip_chain"
    } else if short.starts_with("iron_") {
        "minecraft:item.armor.equip_iron"
    } else if short.starts_with("golden_") {
        "minecraft:item.armor.equip_gold"
    } else if short.starts_with("diamond_") {
        "minecraft:item.armor.equip_diamond"
    } else if short.starts_with("netherite_") {
        "minecraft:item.armor.equip_netherite"
    } else if short.starts_with("turtle_") {
        "minecraft:item.armor.equip_turtle"
    } else {
        "minecraft:item.armor.equip_generic"
    };
    Some(EquipSpec { slot, sound })
}

fn lut() -> &'static ItemUseLut {
    static LUT: OnceLock<ItemUseLut> = OnceLock::new();
    LUT.get_or_init(build_lut)
}

#[inline]
pub fn kind(item: u32) -> ItemUseKind {
    lut().by_item.get(item as usize).copied().unwrap_or(ItemUseKind::None)
}

#[inline]
pub fn is_elytra(item: u32) -> bool {
    let id = lut().elytra_item;
    id != 0 && item == id
}

/// Vanilla `LivingEntity.canGlide`: chestplate is an elytra with durability remaining (`damage < 431`).
#[inline]
pub fn can_elytra_glide(chest: &Stack) -> bool {
    !chest.is_empty() && is_elytra(chest.item) && chest.damage + 1 < ELYTRA_MAX_DAMAGE
}

#[inline]
pub fn is_firework(item: u32) -> bool {
    let id = lut().firework_item;
    id != 0 && item == id
}

#[inline]
pub fn is_arrow_item(item: u32) -> bool {
    lut().arrow_items.get(item as usize).copied().unwrap_or(false)
}

#[inline]
pub fn is_chorus_fruit(item: u32) -> bool {
    let id = lut().chorus_fruit_item;
    id != 0 && item == id
}

#[inline]
pub fn glass_bottle_id() -> u32 {
    lut().glass_bottle_item
}

#[inline]
pub fn potion_id() -> u32 {
    lut().potion_item
}

#[inline]
pub fn milk_bucket_id() -> u32 {
    lut().milk_bucket_item
}

#[inline]
pub fn mushroom_stew_id() -> u32 {
    lut().mushroom_stew_item
}

#[inline]
pub fn pumpkin_seeds_id() -> u32 {
    lut().pumpkin_seeds_item
}

#[inline]
pub fn honeycomb_id() -> u32 {
    lut().honeycomb_item
}

#[inline]
pub fn honey_bottle_id() -> u32 {
    lut().honey_bottle_item
}

/// Creates a vanilla water potion stack (`minecraft:potion[potion_contents={potion:"minecraft:water"}]`).
pub fn water_potion_stack() -> Stack {
    let mut s = Stack::new(potion_id(), 1);
    let c = components::ids();
    s.set_component_nbt(c.potion_contents, Tag::compound().with("potion", Tag::String("minecraft:water".into())));
    s
}

// ------------------------------------------------------------------ RNG helper

#[inline]
fn next_u64(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *seed;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[inline]
fn next_f64(seed: &mut u64) -> f64 {
    (next_u64(seed) >> 11) as f64 * (1.0 / ((1u64 << 53) as f64))
}

// ------------------------------------------------------------------ Fireworks

/// Extracts `(flight_duration, explosion_count)` from `minecraft:fireworks`.
pub fn firework_params(stack: &Stack) -> (u8, u8) {
    let c = components::ids();
    let Some(fw) = stack.component_nbt(c.fireworks) else {
        return (1, 0);
    };
    let flight = fw.get_int_or("flight_duration", 1).clamp(0, 127) as u8;
    let exps = match fw.get("explosions") {
        Some(Tag::List(l)) => l.len().min(255) as u8,
        _ => 0,
    };
    (flight, exps)
}

/// Vanilla `FireworkRocketEntity` lifetime: `10 * (1 + flight_duration) + rng.nextInt(6) + rng.nextInt(7)`.
pub fn firework_lifetime(flight_duration: u8, mut seed: u64) -> i16 {
    let r1 = (next_u64(&mut seed) % 6) as i32;
    let r2 = (next_u64(&mut seed) % 7) as i32;
    (10 * (1 + flight_duration as i32) + r1 + r2).min(i16::MAX as i32) as i16
}

/// Vanilla `FireworkRocketEntity` vertical launch initial velocity:
/// `(triangle(0.0, 0.002297), 0.05, triangle(0.0, 0.002297))`.
pub fn firework_initial_vel(mut seed: u64) -> [f64; 3] {
    let tx = (next_f64(&mut seed) - next_f64(&mut seed)) * 0.002297;
    let tz = (next_f64(&mut seed) - next_f64(&mut seed)) * 0.002297;
    [tx, 0.05, tz]
}

/// Vanilla `FireworkRocketEntity.dealExplosionDamage`: `5.0 + explosions * 2.0` (0 when no stars).
#[inline]
pub fn firework_damage(explosions: u8) -> f32 {
    if explosions == 0 {
        0.0
    } else {
        5.0 + 2.0 * explosions as f32
    }
}

/// Vanilla `FireworkRocketEntity.tick` attached boost velocity delta applied to a fall-flying player.
#[inline]
pub fn firework_boost_velocity(vel: [f64; 3], yaw_deg: f32, pitch_deg: f32) -> [f64; 3] {
    let yr = (yaw_deg as f64).to_radians();
    let pr = (pitch_deg as f64).to_radians();
    let lx = -yr.sin() * pr.cos();
    let ly = -pr.sin();
    let lz = yr.cos() * pr.cos();
    [
        vel[0] + lx * 0.1 + (lx * 1.5 - vel[0]) * 0.5,
        vel[1] + ly * 0.1 + (ly * 1.5 - vel[1]) * 0.5,
        vel[2] + lz * 0.1 + (lz * 1.5 - vel[2]) * 0.5,
    ]
}

// ------------------------------------------------------------------ Enchantments & Weapons

/// Reads an enchantment level from `minecraft:enchantments` on `stack`.
pub fn enchantment_level(stack: &Stack, short_name: &str) -> u8 {
    let c = components::ids();
    let Some(Tag::Compound(fields)) = stack.component_nbt(c.enchantments) else {
        return 0;
    };
    let full = format!("minecraft:{short_name}");
    for (k, v) in fields {
        if k == short_name || k == &full {
            return v.as_int().unwrap_or(0).clamp(0, 255) as u8;
        }
    }
    0
}

/// True when `stack` carries `minecraft:binding_curse` (`PREVENT_ARMOR_CHANGE`).
#[inline]
pub fn has_binding_curse(stack: &Stack) -> bool {
    enchantment_level(stack, "binding_curse") > 0
}

/// `CrossbowItem.getChargeDuration`: `25 - 5 * quick_charge` ticks (clamped >= 5).
#[inline]
pub fn crossbow_charge_ticks(stack: &Stack) -> u32 {
    let qc = enchantment_level(stack, "quick_charge") as u32;
    25u32.saturating_sub(qc * 5).max(5)
}

/// `TridentItem` / `EnchantmentHelper.getTridentSpinAttackStrength`: `3.0 * (1 + level) / 4.0`.
#[inline]
pub fn trident_riptide_strength(stack: &Stack) -> f32 {
    let lvl = enchantment_level(stack, "riptide");
    if lvl == 0 {
        0.0
    } else {
        3.0 * (1.0 + lvl as f32) / 4.0
    }
}

/// Returns charged projectiles stored in `minecraft:charged_projectiles`.
pub fn crossbow_charged(stack: &Stack) -> Vec<Stack> {
    let c = components::ids();
    let Some(Tag::List(list)) = stack.component_nbt(c.charged_projectiles) else {
        return Vec::new();
    };
    list.iter().filter_map(Stack::from_nbt).filter(|s| !s.is_empty()).collect()
}

/// Stores `projectiles` into `minecraft:charged_projectiles`.
pub fn set_crossbow_charged(stack: &mut Stack, projectiles: &[Stack]) {
    let c = components::ids();
    if projectiles.is_empty() {
        stack.clear_component(c.charged_projectiles);
    } else {
        let list = Tag::List(projectiles.iter().map(Stack::to_nbt).collect());
        stack.set_component_nbt(c.charged_projectiles, list);
    }
}

/// Rotates a direction vector `(vx, vy, vz)` around the shooter's local up axis by `angle_deg`
/// (vanilla `CrossbowItem.shootProjectile` multishot spread `-10 / 0 / +10` degrees).
pub fn multishot_direction(yaw_deg: f32, pitch_deg: f32, angle_deg: f32) -> [f64; 3] {
    let yr = (yaw_deg as f64).to_radians();
    let pr = (pitch_deg as f64).to_radians();
    // Forward look vector
    let fx = -yr.sin() * pr.cos();
    let fy = -pr.sin();
    let fz = yr.cos() * pr.cos();
    if angle_deg == 0.0 {
        return [fx, fy, fz];
    }
    // Local up vector (pitch - 90 deg)
    let pr_up = ((pitch_deg - 90.0) as f64).to_radians();
    let ux = -yr.sin() * pr_up.cos();
    let uy = -pr_up.sin();
    let uz = yr.cos() * pr_up.cos();
    // Rodrigues rotation of F around U by angle_deg
    let a = (angle_deg as f64).to_radians();
    let ca = a.cos();
    let sa = a.sin();
    let cx = uy * fz - uz * fy;
    let cy = uz * fx - ux * fz;
    let cz = ux * fy - uy * fx;
    let dot = ux * fx + uy * fy + uz * fz;
    [
        fx * ca + cx * sa + ux * dot * (1.0 - ca),
        fy * ca + cy * sa + uy * dot * (1.0 - ca),
        fz * ca + cz * sa + uz * dot * (1.0 - ca),
    ]
}

// ------------------------------------------------------------------ Goat Horn

/// Returns `(sound_id, volume, cooldown_ticks)` for a goat horn (`Instruments.java`).
pub fn goat_horn_spec(stack: &Stack) -> (&'static str, f32, u32) {
    let c = components::ids();
    let name = stack
        .component_nbt(c.instrument)
        .and_then(|t| match t {
            Tag::String(s) => Some(s.as_str()),
            Tag::Compound(_) => t.get_str("instrument"),
            _ => None,
        })
        .unwrap_or("minecraft:ponder_goat_horn");
    let short = name.strip_prefix("minecraft:").unwrap_or(name);
    let sound = match short {
        "sing_goat_horn" => "minecraft:item.goat_horn.sound.1",
        "seek_goat_horn" => "minecraft:item.goat_horn.sound.2",
        "feel_goat_horn" => "minecraft:item.goat_horn.sound.3",
        "admire_goat_horn" => "minecraft:item.goat_horn.sound.4",
        "call_goat_horn" => "minecraft:item.goat_horn.sound.5",
        "yearn_goat_horn" => "minecraft:item.goat_horn.sound.6",
        "dream_goat_horn" => "minecraft:item.goat_horn.sound.7",
        _ => "minecraft:item.goat_horn.sound.0",
    };
    (sound, 16.0, 140)
}

// ------------------------------------------------------------------ Potions

#[derive(Clone, Debug, PartialEq)]
pub struct PotionEffectSpec {
    pub id: String,
    pub duration: i32,
    pub amplifier: u8,
}

/// Resolves all status effects for a potion / splash potion / lingering potion / ominous bottle.
pub fn potion_effects(stack: &Stack) -> Vec<PotionEffectSpec> {
    let c = components::ids();
    if kind(stack.item) == ItemUseKind::OminousBottle {
        let amp = stack.component_nbt(c.ominous_bottle_amplifier).and_then(|t| t.as_int()).unwrap_or(0).clamp(0, 4) as u8;
        return vec![PotionEffectSpec { id: "minecraft:bad_omen".into(), duration: 120_000, amplifier: amp }];
    }
    let Some(pc) = stack.component_nbt(c.potion_contents) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(pot) = pc.get_str("potion") {
        let short = pot.strip_prefix("minecraft:").unwrap_or(pot);
        let push = |out: &mut Vec<PotionEffectSpec>, id: &str, dur: i32, amp: u8| {
            out.push(PotionEffectSpec { id: id.into(), duration: dur, amplifier: amp });
        };
        match short {
            "night_vision" => push(&mut out, "minecraft:night_vision", 3600, 0),
            "long_night_vision" => push(&mut out, "minecraft:night_vision", 9600, 0),
            "invisibility" => push(&mut out, "minecraft:invisibility", 3600, 0),
            "long_invisibility" => push(&mut out, "minecraft:invisibility", 9600, 0),
            "leaping" => push(&mut out, "minecraft:jump_boost", 3600, 0),
            "long_leaping" => push(&mut out, "minecraft:jump_boost", 9600, 0),
            "strong_leaping" => push(&mut out, "minecraft:jump_boost", 1800, 1),
            "fire_resistance" => push(&mut out, "minecraft:fire_resistance", 3600, 0),
            "long_fire_resistance" => push(&mut out, "minecraft:fire_resistance", 9600, 0),
            "swiftness" => push(&mut out, "minecraft:speed", 3600, 0),
            "long_swiftness" => push(&mut out, "minecraft:speed", 9600, 0),
            "strong_swiftness" => push(&mut out, "minecraft:speed", 1800, 1),
            "slowness" => push(&mut out, "minecraft:slowness", 1800, 0),
            "long_slowness" => push(&mut out, "minecraft:slowness", 4800, 0),
            "strong_slowness" => push(&mut out, "minecraft:slowness", 400, 3),
            "turtle_master" => {
                push(&mut out, "minecraft:slowness", 400, 3);
                push(&mut out, "minecraft:resistance", 400, 2);
            }
            "long_turtle_master" => {
                push(&mut out, "minecraft:slowness", 800, 3);
                push(&mut out, "minecraft:resistance", 800, 2);
            }
            "strong_turtle_master" => {
                push(&mut out, "minecraft:slowness", 400, 5);
                push(&mut out, "minecraft:resistance", 400, 3);
            }
            "water_breathing" => push(&mut out, "minecraft:water_breathing", 3600, 0),
            "long_water_breathing" => push(&mut out, "minecraft:water_breathing", 9600, 0),
            "healing" => push(&mut out, "minecraft:instant_health", 1, 0),
            "strong_healing" => push(&mut out, "minecraft:instant_health", 1, 1),
            "harming" => push(&mut out, "minecraft:instant_damage", 1, 0),
            "strong_harming" => push(&mut out, "minecraft:instant_damage", 1, 1),
            "poison" => push(&mut out, "minecraft:poison", 900, 0),
            "long_poison" => push(&mut out, "minecraft:poison", 1800, 0),
            "strong_poison" => push(&mut out, "minecraft:poison", 432, 1),
            "regeneration" => push(&mut out, "minecraft:regeneration", 900, 0),
            "long_regeneration" => push(&mut out, "minecraft:regeneration", 1800, 0),
            "strong_regeneration" => push(&mut out, "minecraft:regeneration", 450, 1),
            "strength" => push(&mut out, "minecraft:strength", 3600, 0),
            "long_strength" => push(&mut out, "minecraft:strength", 9600, 0),
            "strong_strength" => push(&mut out, "minecraft:strength", 1800, 1),
            "weakness" => push(&mut out, "minecraft:weakness", 1800, 0),
            "long_weakness" => push(&mut out, "minecraft:weakness", 4800, 0),
            "luck" => push(&mut out, "minecraft:luck", 6000, 0),
            "slow_falling" => push(&mut out, "minecraft:slow_falling", 1800, 0),
            "long_slow_falling" => push(&mut out, "minecraft:slow_falling", 4800, 0),
            "wind_charged" => push(&mut out, "minecraft:wind_charged", 3600, 0),
            "weaving" => push(&mut out, "minecraft:weaving", 3600, 0),
            "oozing" => push(&mut out, "minecraft:oozing", 3600, 0),
            "infested" => push(&mut out, "minecraft:infested", 3600, 0),
            _ => {}
        }
    }
    if let Some(Tag::List(custom)) = pc.get("custom_effects") {
        for e in custom {
            if let Some(id) = e.get_str("id") {
                let dur = e.get_int_or("duration", 1);
                let amp = e.get_int_or("amplifier", 0).clamp(0, 255) as u8;
                let full = if id.contains(':') { id.to_string() } else { format!("minecraft:{id}") };
                out.push(PotionEffectSpec { id: full, duration: dur, amplifier: amp });
            }
        }
    }
    out
}

/// Maps a splash/lingering potion stack to the compact `u8` effect code used by `ThrowableKind`.
pub fn potion_effect_code(stack: &Stack) -> u8 {
    let effects = potion_effects(stack);
    let Some(first) = effects.first() else { return 0 };
    match first.id.as_str() {
        "minecraft:instant_damage" => 7,
        "minecraft:instant_health" => 6,
        "minecraft:poison" => 19,
        "minecraft:regeneration" => 10,
        "minecraft:speed" => 1,
        "minecraft:slowness" => 2,
        "minecraft:strength" => 5,
        "minecraft:weakness" => 18,
        "minecraft:fire_resistance" => 12,
        "minecraft:water_breathing" => 13,
        "minecraft:invisibility" => 14,
        "minecraft:night_vision" => 16,
        "minecraft:jump_boost" => 8,
        "minecraft:slow_falling" => 28,
        _ => 0,
    }
}

// ------------------------------------------------------------------ Golems & Wither

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GolemSpawn {
    SnowGolem { blocks: Vec<BlockPos>, spawn_pos: BlockPos },
    IronGolem { blocks: Vec<BlockPos>, spawn_pos: BlockPos },
    CopperGolem { blocks: Vec<BlockPos>, spawn_pos: BlockPos, chest_pos: BlockPos, chest_state: u16 },
    Wither { blocks: Vec<BlockPos>, spawn_pos: BlockPos },
}

fn is_pumpkin_head(st: u16) -> bool {
    let name = rine_data::get().blocks.block_of(st).name.as_str();
    name == "minecraft:carved_pumpkin" || name == "minecraft:jack_o_lantern"
}

fn is_wither_skull(st: u16) -> bool {
    let name = rine_data::get().blocks.block_of(st).name.as_str();
    name == "minecraft:wither_skeleton_skull" || name == "minecraft:wither_skeleton_wall_skull"
}

fn is_wither_base(st: u16) -> bool {
    let name = rine_data::get().blocks.block_of(st).name.as_str();
    name == "minecraft:soul_sand" || name == "minecraft:soul_soil"
}

fn copper_chest_for_block(st: u16, facing: &str) -> Option<u16> {
    let b = &rine_data::get().blocks;
    let name = b.block_of(st).name.as_str();
    let short = name.strip_prefix("minecraft:").unwrap_or(name);
    let chest_name = match short {
        "copper_block" => "copper_chest",
        "exposed_copper" => "exposed_copper_chest",
        "weathered_copper" => "weathered_copper_chest",
        "oxidized_copper" => "oxidized_copper_chest",
        "waxed_copper_block" => "waxed_copper_chest",
        "waxed_exposed_copper" => "waxed_exposed_copper_chest",
        "waxed_weathered_copper" => "waxed_weathered_copper_chest",
        "waxed_oxidized_copper" => "waxed_oxidized_copper_chest",
        _ => return None,
    };
    let base = b.default_state(chest_name);
    if base == 0 {
        return None;
    }
    Some(b.with_prop(base, "facing", facing).unwrap_or(base))
}

/// Checks if placing a carved pumpkin / jack o'lantern / wither skull at `pos`
/// completes a vanilla Snow Golem, Iron Golem, Copper Golem, or Wither pattern.
pub fn match_golem_pattern(pos: BlockPos, placed: u16, get: impl Fn(BlockPos) -> u16) -> Option<GolemSpawn> {
    let b = &rine_data::get().blocks;
    if is_pumpkin_head(placed) {
        let snow = b.block("snow_block").map_or(u32::MAX, |bk| bk.id);
        let iron = b.block("iron_block").map_or(u32::MAX, |bk| bk.id);
        let is_snow = |p: BlockPos| b.block_of(get(p)).id == snow;
        let is_iron = |p: BlockPos| b.block_of(get(p)).id == iron;
        let is_air = |p: BlockPos| b.is_air(get(p));

        // Vertical & horizontal orientations: `down` is the body axis from head toward feet.
        const AXES: [(i32, i32, i32); 6] = [(0, -1, 0), (0, 1, 0), (1, 0, 0), (-1, 0, 0), (0, 0, 1), (0, 0, -1)];
        const ARMS: [[(i32, i32, i32); 2]; 6] = [
            [(1, 0, 0), (0, 0, 1)],
            [(1, 0, 0), (0, 0, 1)],
            [(0, 1, 0), (0, 0, 1)],
            [(0, 1, 0), (0, 0, 1)],
            [(1, 0, 0), (0, 1, 0)],
            [(1, 0, 0), (0, 1, 0)],
        ];

        // 1. Snow Golem: head + 2 snow blocks along axis
        for &(dx, dy, dz) in &AXES {
            let p1 = pos.offset(dx, dy, dz);
            let p2 = pos.offset(dx * 2, dy * 2, dz * 2);
            if is_snow(p1) && is_snow(p2) {
                return Some(GolemSpawn::SnowGolem { blocks: vec![pos, p1, p2], spawn_pos: p2 });
            }
        }

        // 2. Iron Golem: T-shape of 4 iron blocks + 4 air corners
        for (ai, &(dx, dy, dz)) in AXES.iter().enumerate() {
            let mid = pos.offset(dx, dy, dz);
            let foot = pos.offset(dx * 2, dy * 2, dz * 2);
            if !is_iron(mid) || !is_iron(foot) {
                continue;
            }
            for &(ax, ay, az) in &ARMS[ai] {
                let arm1 = mid.offset(ax, ay, az);
                let arm2 = mid.offset(-ax, -ay, -az);
                if is_iron(arm1)
                    && is_iron(arm2)
                    && is_air(pos.offset(ax, ay, az))
                    && is_air(pos.offset(-ax, -ay, -az))
                    && is_air(foot.offset(ax, ay, az))
                    && is_air(foot.offset(-ax, -ay, -az))
                {
                    return Some(GolemSpawn::IronGolem {
                        blocks: vec![pos, mid, foot, arm1, arm2],
                        spawn_pos: foot,
                    });
                }
            }
        }

        // 3. Copper Golem (26.3): pumpkin + copper block -> spawns copper_golem & copper_chest
        let facing = b.get_prop(placed, "facing").unwrap_or("north");
        for &(dx, dy, dz) in &AXES {
            let body = pos.offset(dx, dy, dz);
            let body_st = get(body);
            if let Some(chest_state) = copper_chest_for_block(body_st, facing) {
                return Some(GolemSpawn::CopperGolem {
                    blocks: vec![pos, body],
                    spawn_pos: pos,
                    chest_pos: body,
                    chest_state,
                });
            }
        }
        return None;
    }

    if is_wither_skull(placed) {
        let is_air = |p: BlockPos| b.is_air(get(p));
        // Placed skull can be left, center, or right of the 3-skull row (in X or Z plane, upright or sideways).
        for &(ax, az) in &[(1, 0), (0, 1)] {
            for shift in -1..=1 {
                let center_head = pos.offset(ax * shift, 0, az * shift);
                let left_head = center_head.offset(-ax, 0, -az);
                let right_head = center_head.offset(ax, 0, az);
                if !is_wither_skull(get(left_head)) || !is_wither_skull(get(center_head)) || !is_wither_skull(get(right_head)) {
                    continue;
                }
                let mid = center_head.offset(0, -1, 0);
                let arm1 = mid.offset(-ax, 0, -az);
                let arm2 = mid.offset(ax, 0, az);
                let foot = center_head.offset(0, -2, 0);
                if is_wither_base(get(mid))
                    && is_wither_base(get(arm1))
                    && is_wither_base(get(arm2))
                    && is_wither_base(get(foot))
                    && is_air(foot.offset(-ax, 0, -az))
                    && is_air(foot.offset(ax, 0, az))
                {
                    return Some(GolemSpawn::Wither {
                        blocks: vec![left_head, center_head, right_head, arm1, mid, arm2, foot],
                        spawn_pos: foot,
                    });
                }
            }
        }
    }
    None
}

// ------------------------------------------------------------------ End Portal Ring

/// Checks whether filling the `end_portal_frame` at `pos` completes a vanilla
/// 3x3 End Portal ring (12 frames with `eye=true` and inward facing).
/// Returns the NW corner `(x0, y, z0)` of the 3x3 portal interior when complete.
pub fn match_end_portal_ring(pos: BlockPos, get: impl Fn(BlockPos) -> u16) -> Option<BlockPos> {
    let b = &rine_data::get().blocks;
    let frame_id = b.block("end_portal_frame")?.id;
    let is_eye_frame = |p: BlockPos, want_facing: &str| -> bool {
        let st = get(p);
        b.block_of(st).id == frame_id && b.get_prop(st, "eye") == Some("true") && b.get_prop(st, "facing") == Some(want_facing)
    };
    // Try every possible NW interior corner within [-4..=1] around `pos`.
    for ox in -4..=1 {
        for oz in -4..=1 {
            let nw = BlockPos::new(pos.x + ox, pos.y, pos.z + oz);
            let mut ok = true;
            for i in 0..3 {
                // North edge (z = nw.z - 1) faces south
                // South edge (z = nw.z + 3) faces north
                // West edge  (x = nw.x - 1) faces east
                // East edge  (x = nw.x + 3) faces west
                if !is_eye_frame(BlockPos::new(nw.x + i, nw.y, nw.z - 1), "south")
                    || !is_eye_frame(BlockPos::new(nw.x + i, nw.y, nw.z + 3), "north")
                    || !is_eye_frame(BlockPos::new(nw.x - 1, nw.y, nw.z + i), "east")
                    || !is_eye_frame(BlockPos::new(nw.x + 3, nw.y, nw.z + i), "west")
                {
                    ok = false;
                    break;
                }
            }
            if ok {
                return Some(nw);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_use_lut_classifies_key_vanilla_items() {
        rine_data::init();
        let items = &rine_data::get().items;
        let id = |n: &str| items.by_name(n).unwrap().id;

        assert_eq!(kind(id("firework_rocket")), ItemUseKind::FireworkRocket);
        assert_eq!(kind(id("crossbow")), ItemUseKind::Crossbow);
        assert_eq!(kind(id("trident")), ItemUseKind::Trident);
        assert_eq!(kind(id("wind_charge")), ItemUseKind::WindCharge);
        assert_eq!(kind(id("experience_bottle")), ItemUseKind::ExperienceBottle);
        assert_eq!(kind(id("splash_potion")), ItemUseKind::SplashPotion);
        assert_eq!(kind(id("lingering_potion")), ItemUseKind::LingeringPotion);
        assert_eq!(kind(id("ender_eye")), ItemUseKind::EnderEye);
        assert_eq!(kind(id("fishing_rod")), ItemUseKind::FishingRod);
        assert_eq!(kind(id("spyglass")), ItemUseKind::Spyglass);
        assert_eq!(kind(id("goat_horn")), ItemUseKind::GoatHorn);
        assert_eq!(kind(id("shears")), ItemUseKind::Shears);
        assert_eq!(kind(id("armor_stand")), ItemUseKind::ArmorStand);
        assert_eq!(kind(id("end_crystal")), ItemUseKind::EndCrystal);
        assert!(matches!(kind(id("carved_pumpkin")), ItemUseKind::Equippable(e) if e.slot == SLOT_HEAD as u8));
        assert!(matches!(kind(id("elytra")), ItemUseKind::Equippable(e) if e.slot == SLOT_CHEST as u8));
        assert!(matches!(kind(id("diamond_chestplate")), ItemUseKind::Equippable(e) if e.slot == SLOT_CHEST as u8));
        assert!(matches!(kind(id("oak_boat")), ItemUseKind::Boat(_)));
        assert!(matches!(kind(id("minecart")), ItemUseKind::Minecart(_)));
        assert!(matches!(kind(id("item_frame")), ItemUseKind::Hanging(_)));
    }

    #[test]
    fn firework_math_and_components() {
        rine_data::init();
        let fw_id = rine_data::get().items.by_name("firework_rocket").unwrap().id;
        let mut s = Stack::new(fw_id, 1);
        let c = components::ids();
        s.set_component_nbt(
            c.fireworks,
            Tag::compound()
                .with("flight_duration", Tag::Byte(2))
                .with("explosions", Tag::List(vec![Tag::compound(), Tag::compound()])),
        );
        let (flight, exps) = firework_params(&s);
        assert_eq!((flight, exps), (2, 2));
        assert_eq!(firework_damage(exps), 9.0);
        assert_eq!(firework_damage(0), 0.0);
        for seed in 0..50 {
            let lt = firework_lifetime(flight, seed);
            assert!((30..=41).contains(&lt), "lifetime {lt}");
        }
        // Elytra boost pushes forward along look vector
        let v = firework_boost_velocity([0.0, 0.0, 0.0], 0.0, 0.0);
        assert!(v[2] > 0.8 && v[0].abs() < 1e-6 && v[1].abs() < 1e-6);
    }

    #[test]
    fn golem_and_end_portal_patterns_match_vanilla() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let pumpkin = b.default_state("carved_pumpkin");
        let snow = b.default_state("snow_block");
        let iron = b.default_state("iron_block");
        let copper = b.default_state("copper_block");

        // Snow golem
        let head = BlockPos::new(0, 66, 0);
        let m = match_golem_pattern(head, pumpkin, |p| match (p.x, p.y, p.z) {
            (0, 66, 0) => pumpkin,
            (0, 65, 0) | (0, 64, 0) => snow,
            _ => 0,
        });
        assert!(matches!(m, Some(GolemSpawn::SnowGolem { spawn_pos, .. }) if spawn_pos == BlockPos::new(0, 64, 0)));

        // Iron golem
        let m2 = match_golem_pattern(head, pumpkin, |p| match (p.x, p.y, p.z) {
            (0, 66, 0) => pumpkin,
            (0, 65, 0) | (-1, 65, 0) | (1, 65, 0) | (0, 64, 0) => iron,
            _ => 0,
        });
        assert!(matches!(m2, Some(GolemSpawn::IronGolem { spawn_pos, .. }) if spawn_pos == BlockPos::new(0, 64, 0)));

        // Copper golem (26.3)
        let m3 = match_golem_pattern(head, pumpkin, |p| match (p.x, p.y, p.z) {
            (0, 66, 0) => pumpkin,
            (0, 65, 0) => copper,
            _ => 0,
        });
        assert!(matches!(m3, Some(GolemSpawn::CopperGolem { chest_pos, .. }) if chest_pos == BlockPos::new(0, 65, 0)));

        // End portal ring
        let frame = b.default_state("end_portal_frame");
        let mk = |f: &str| b.with_prop(b.with_prop(frame, "eye", "true").unwrap(), "facing", f).unwrap();
        let nw = BlockPos::new(10, 40, 10);
        let hit = match_end_portal_ring(BlockPos::new(10, 40, 9), |p| {
            if p.y != 40 {
                return 0;
            }
            if p.z == 9 && (10..=12).contains(&p.x) {
                mk("south")
            } else if p.z == 13 && (10..=12).contains(&p.x) {
                mk("north")
            } else if p.x == 9 && (10..=12).contains(&p.z) {
                mk("east")
            } else if p.x == 13 && (10..=12).contains(&p.z) {
                mk("west")
            } else {
                0
            }
        });
        assert_eq!(hit, Some(nw));
    }
}
