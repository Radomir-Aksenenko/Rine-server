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
#[allow(dead_code)]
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
    Bundle,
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
    compass_item: u32,
    carved_pumpkin_item: u32,
    /// Vanilla `Items` default `VillagerFood.nutrition` (bread=4, carrot=1, potato=1, beetroot=1).
    villager_food_default: Vec<i32>,
    /// Vanilla mob head default `MobVisibility` target entity name (skeleton/zombie/creeper/piglin -> 0.5).
    head_mob_target: Vec<Option<&'static str>>,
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
    let mut compass_item = 0;
    let mut carved_pumpkin_item = 0;
    let mut villager_food_default = vec![0i32; n];
    let mut head_mob_target: Vec<Option<&'static str>> = vec![None; n];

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
            "bundle" => by_item[id] = ItemUseKind::Bundle,
            "milk_bucket" => milk_bucket_item = it.id,
            "mushroom_stew" => mushroom_stew_item = it.id,
            "pumpkin_seeds" => pumpkin_seeds_item = it.id,
            "honeycomb" => honeycomb_item = it.id,
            "honey_bottle" => honey_bottle_item = it.id,
            "compass" => compass_item = it.id,
            "bread" => villager_food_default[id] = 4,
            "carrot" | "potato" | "beetroot" => villager_food_default[id] = 1,
            "skeleton_skull" => {
                head_mob_target[id] = Some("skeleton");
                by_item[id] = ItemUseKind::Equippable(EquipSpec { slot: SLOT_HEAD as u8, sound: "minecraft:item.armor.equip_generic" });
            }
            "zombie_head" => {
                head_mob_target[id] = Some("zombie");
                by_item[id] = ItemUseKind::Equippable(EquipSpec { slot: SLOT_HEAD as u8, sound: "minecraft:item.armor.equip_generic" });
            }
            "creeper_head" => {
                head_mob_target[id] = Some("creeper");
                by_item[id] = ItemUseKind::Equippable(EquipSpec { slot: SLOT_HEAD as u8, sound: "minecraft:item.armor.equip_generic" });
            }
            "piglin_head" => {
                head_mob_target[id] = Some("piglin");
                by_item[id] = ItemUseKind::Equippable(EquipSpec { slot: SLOT_HEAD as u8, sound: "minecraft:item.armor.equip_generic" });
            }
            "arrow" | "spectral_arrow" | "tipped_arrow" => arrow_items[id] = true,
            "item_frame" | "glow_item_frame" | "painting" => {
                if let Some(eid) = d.entities.id(s) {
                    by_item[id] = ItemUseKind::Hanging(eid as u16);
                }
            }
            "carved_pumpkin" => {
                carved_pumpkin_item = it.id;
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
                } else if s.ends_with("_bundle") {
                    by_item[id] = ItemUseKind::Bundle;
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
        compass_item,
        carved_pumpkin_item,
        villager_food_default,
        head_mob_target,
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
    } else if short.starts_with("copper_") {
        "minecraft:item.armor.equip_copper"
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

/// Vanilla `LivingEntity.canGlideUsing(ItemStack, EquipmentSlot)`:
/// requires `DataComponents.GLIDER` (default on `elytra`, overridable via component patch),
/// a matching `DataComponents.EQUIPPABLE` slot, and `!itemStack.nextDamageWillBreak()`.
#[inline]
pub fn can_glide_using(stack: &Stack, player_slot: usize) -> bool {
    if stack.is_empty() {
        return false;
    }
    let c = components::ids();
    if stack.is_component_removed(c.glider) {
        return false;
    }
    let has_glider = stack.has_component(c.glider) || is_elytra(stack.item);
    if !has_glider {
        return false;
    }
    let slot_matches = match components::item_behavior::equippable_override(stack.patch.as_deref()) {
        components::item_behavior::ComponentOverride::Removed => false,
        components::item_behavior::ComponentOverride::Custom(eq) => eq.player_slot == Some(player_slot),
        components::item_behavior::ComponentOverride::Default => {
            matches!(kind(stack.item), ItemUseKind::Equippable(spec) if spec.slot as usize == player_slot)
        }
    };
    slot_matches && !stack.next_damage_will_break()
}

/// Vanilla `LivingEntity.canGlide`: chestplate slot can glide using `DataComponents.GLIDER`
/// and `minecraft:max_damage` (default 432 on elytra).
#[inline]
pub fn can_elytra_glide(chest: &Stack) -> bool {
    can_glide_using(chest, SLOT_CHEST)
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

/// Vanilla `FireworkRocketEntity(Level, double, double, double, ItemStack)` initial velocity:
/// `(random.triangle(0.0, 0.002297), 0.05, random.triangle(0.0, 0.002297))`.
#[inline]
pub fn firework_launch_velocity(seed: u64) -> [f64; 3] {
    let mut s = seed ^ 0x9E37_79B9_7F4A_7C15;
    let mut next_u = || {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((s >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    };
    let tx = 0.002297 * (next_u() - next_u());
    let tz = 0.002297 * (next_u() - next_u());
    [tx, 0.05, tz]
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
    stack.item_list_stacks(c.charged_projectiles).unwrap_or_default()
}

/// Stores `projectiles` into `minecraft:charged_projectiles`.
pub fn set_crossbow_charged(stack: &mut Stack, projectiles: &[Stack]) {
    let c = components::ids();
    if projectiles.is_empty() {
        stack.clear_component(c.charged_projectiles);
    } else {
        stack.set_item_list(c.charged_projectiles, projectiles);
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

// ------------------------------------------------------------------ Goat Horn / Instrument

/// Full resolved Vanilla 26.3 `Instrument` spec (`InstrumentItem.java`, `Instrument.java`).
#[derive(Clone, Debug, PartialEq)]
pub struct InstrumentSpec {
    pub sound: std::borrow::Cow<'static, str>,
    /// `range / 16.0F` (`InstrumentItem.play`).
    pub volume: f32,
    /// `Mth.floor(useDuration * 20.0F)` (`InstrumentItem.use`).
    pub cooldown_ticks: u32,
    /// `instrument.durabilityDamage()` (0 for all vanilla goat horns; >=0 for custom datapack instruments).
    pub durability_damage: i32,
}

/// Resolves `minecraft:instrument` supporting both all 8 vanilla registry goat horns
/// and custom inline `Instrument` compounds (`sound_event`, `use_duration`, `range`, `durability_damage`).
pub fn instrument_spec(stack: &Stack) -> InstrumentSpec {
    let c = components::ids();
    let tag = stack.component_nbt(c.instrument);
    let inner = match tag {
        Some(Tag::Compound(_)) if tag.and_then(|t| t.get("instrument")).is_some() => tag.and_then(|t| t.get("instrument")),
        other => other,
    };
    if let Some(Tag::Compound(_)) = inner {
        let t = inner.unwrap_or(&Tag::Byte(0));
        let sound_raw = match t.get("sound_event") {
            Some(Tag::String(s)) => s.as_str(),
            Some(Tag::Compound(_)) => t.get("sound_event").and_then(|se| se.get_str("sound_id")).unwrap_or("minecraft:item.goat_horn.sound.0"),
            _ => "minecraft:item.goat_horn.sound.0",
        };
        let sound = if sound_raw.contains(':') {
            std::borrow::Cow::Owned(sound_raw.to_string())
        } else {
            std::borrow::Cow::Owned(format!("minecraft:{sound_raw}"))
        };
        let use_dur = match t.get("use_duration") {
            Some(Tag::Float(f)) => *f,
            Some(Tag::Double(d)) => *d as f32,
            Some(Tag::Int(i)) => *i as f32,
            _ => 7.0,
        };
        let range = match t.get("range") {
            Some(Tag::Float(f)) => *f,
            Some(Tag::Double(d)) => *d as f32,
            Some(Tag::Int(i)) => *i as f32,
            _ => 256.0,
        };
        let durability_damage = t.get_int_or("durability_damage", 0).max(0);
        return InstrumentSpec {
            sound,
            volume: (range / 16.0).max(0.0),
            cooldown_ticks: (use_dur.max(0.0) * 20.0).floor() as u32,
            durability_damage,
        };
    }
    let name = inner.and_then(Tag::as_str).unwrap_or("minecraft:ponder_goat_horn");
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
    InstrumentSpec {
        sound: std::borrow::Cow::Borrowed(sound),
        volume: 16.0,
        cooldown_ticks: 140,
        durability_damage: 0,
    }
}

/// Returns `(sound_id, volume, cooldown_ticks)` for a goat horn (`Instruments.java`).
pub fn goat_horn_spec(stack: &Stack) -> (&'static str, f32, u32) {
    let spec = instrument_spec(stack);
    let sound = match spec.sound {
        std::borrow::Cow::Borrowed(s) => s,
        std::borrow::Cow::Owned(ref s) => match s.as_str() {
            "minecraft:item.goat_horn.sound.1" => "minecraft:item.goat_horn.sound.1",
            "minecraft:item.goat_horn.sound.2" => "minecraft:item.goat_horn.sound.2",
            "minecraft:item.goat_horn.sound.3" => "minecraft:item.goat_horn.sound.3",
            "minecraft:item.goat_horn.sound.4" => "minecraft:item.goat_horn.sound.4",
            "minecraft:item.goat_horn.sound.5" => "minecraft:item.goat_horn.sound.5",
            "minecraft:item.goat_horn.sound.6" => "minecraft:item.goat_horn.sound.6",
            "minecraft:item.goat_horn.sound.7" => "minecraft:item.goat_horn.sound.7",
            _ => "minecraft:item.goat_horn.sound.0",
        },
    };
    (sound, spec.volume, spec.cooldown_ticks)
}

// ------------------------------------------------------------------ Lodestone Compass / VillagerFood / MobVisibility

#[inline]
pub fn is_compass(item: u32) -> bool {
    let id = lut().compass_item;
    id != 0 && item == id
}

#[inline]
pub fn is_carved_pumpkin_mask(head: &Stack) -> bool {
    let id = lut().carved_pumpkin_item;
    id != 0 && !head.is_empty() && head.item == id
}

/// Vanilla `CompassItem.useOn`: binds a compass to a `lodestone` at `(dimension, pos)`.
/// If `!creative && stack.count == 1`, mutates `stack` in place and returns `None`.
/// Otherwise decrements `stack` by 1 (when `!creative`) and returns `Some(bound_single_compass)`.
pub fn bind_lodestone_compass(stack: &mut Stack, dimension: &str, pos: BlockPos, creative: bool) -> Option<Stack> {
    if !is_compass(stack.item) || stack.is_empty() {
        return None;
    }
    let dim_id = if dimension.contains(':') {
        dimension.to_string()
    } else {
        format!("minecraft:{dimension}")
    };
    let tracker = Tag::compound()
        .with(
            "target",
            Tag::compound()
                .with("dimension", Tag::String(dim_id))
                .with("pos", Tag::IntArray(vec![pos.x, pos.y, pos.z])),
        )
        .with("tracked", Tag::bool(true));
    let cid = components::ids().lodestone_tracker;
    if !creative && stack.count == 1 {
        stack.set_component_nbt(cid, tracker);
        None
    } else {
        let mut bound = stack.with_count(1);
        bound.set_component_nbt(cid, tracker);
        if !creative {
            stack.count -= 1;
            if stack.count <= 0 {
                *stack = Stack::EMPTY;
            }
        }
        Some(bound)
    }
}

/// Vanilla `LodestoneTracker.tick`: if `tracked && target.dimension == current_dim`
/// and `!is_lodestone_at(target.pos)`, clears `target` while keeping `tracked: true`.
/// Returns `true` if `stack` was modified.
pub fn tick_lodestone_tracker(stack: &mut Stack, current_dim: &str, is_lodestone_at: impl Fn(BlockPos) -> bool) -> bool {
    let components::item_behavior::ComponentOverride::Custom(spec) = stack.lodestone_tracker() else {
        return false;
    };
    if !spec.tracked {
        return false;
    }
    let Some((ref dim, pos)) = spec.target else {
        return false;
    };
    let cur_short = current_dim.strip_prefix("minecraft:").unwrap_or(current_dim);
    let tgt_short = dim.strip_prefix("minecraft:").unwrap_or(dim);
    if cur_short != tgt_short {
        return false;
    }
    if is_lodestone_at(pos) {
        return false;
    }
    let cid = components::ids().lodestone_tracker;
    stack.set_component_nbt(cid, Tag::compound().with("tracked", Tag::bool(true)));
    true
}

/// Vanilla 26.3 `VillagerFood` (`minecraft:villager_food`): returns breeding food value (`0` if not villager food).
#[inline]
pub fn villager_food_value(stack: &Stack) -> i32 {
    if stack.is_empty() {
        return 0;
    }
    let cid = components::ids().villager_food;
    if stack.is_component_removed(cid) {
        return 0;
    }
    if let Some(n) = stack.villager_food_nutrition() {
        return n.max(0);
    }
    lut().villager_food_default.get(stack.item as usize).copied().unwrap_or(0)
}

/// Vanilla 26.3 `MobVisibility` (`minecraft:mob_visibility`) + vanilla mob heads (`0.5` for matching mob).
#[inline]
pub fn mob_visibility_factor(head_stack: &Stack, targeting_entity: &str) -> f32 {
    if head_stack.is_empty() {
        return 1.0;
    }
    match head_stack.mob_visibility_override(targeting_entity) {
        components::item_behavior::ComponentOverride::Removed => 1.0,
        components::item_behavior::ComponentOverride::Custom(v) => v,
        components::item_behavior::ComponentOverride::Default => {
            let short = targeting_entity.strip_prefix("minecraft:").unwrap_or(targeting_entity);
            match lut().head_mob_target.get(head_stack.item as usize).copied().flatten() {
                Some(target) if target == short => 0.5,
                _ => 1.0,
            }
        }
    }
}

// ------------------------------------------------------------------ DebugStick / KnowledgeBook / FoodOnAStick

/// Outcome of `DebugStickItem.handleInteraction` (`items-inv.md` §1.3, §5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DebugStickOutcome {
    /// Block has no state properties (`item.minecraft.debug_stick.empty`).
    Empty { block_name: String },
    /// Selected a property on LMB (`item.minecraft.debug_stick.select`, updates `debug_stick_state`).
    Selected { prop: String, value: String },
    /// Cycled a property value on RMB (`item.minecraft.debug_stick.update`, returns new block state).
    Updated { new_state: u16, prop: String, value: String },
}

/// Vanilla 26.3 `DebugStickItem.handleInteraction` (`cycle = false` for LMB select, `cycle = true` for RMB update).
pub fn debug_stick_interact(stack: &mut Stack, state: u16, cycle: bool, backward: bool) -> DebugStickOutcome {
    let b = &rine_data::get().blocks;
    let info = b.block_of(state);
    if info.props.is_empty() {
        return DebugStickOutcome::Empty { block_name: info.name.clone() };
    }
    let cid = components::ids().debug_stick_state;
    let saved_prop = stack.component_nbt(cid).and_then(|t| t.get_str(&info.name)).map(str::to_string);
    let cur_idx = saved_prop
        .as_deref()
        .and_then(|pname| info.props.iter().position(|p| p.name == pname));

    if cycle {
        let p = &info.props[cur_idx.unwrap_or(0)];
        let cur_val = b.get_prop(state, &p.name).unwrap_or("");
        let vi = p.values.iter().position(|v| v == cur_val).unwrap_or(0);
        let next_vi = if backward {
            if vi == 0 { p.values.len() - 1 } else { vi - 1 }
        } else {
            (vi + 1) % p.values.len()
        };
        let next_val = &p.values[next_vi];
        let new_state = b.with_prop(state, &p.name, next_val).unwrap_or(state);
        DebugStickOutcome::Updated { new_state, prop: p.name.clone(), value: next_val.clone() }
    } else {
        let next_pi = match cur_idx {
            None => if backward { info.props.len() - 1 } else { 0 },
            Some(i) if backward => if i == 0 { info.props.len() - 1 } else { i - 1 },
            Some(i) => (i + 1) % info.props.len(),
        };
        let p = &info.props[next_pi];
        let cur_val = b.get_prop(state, &p.name).unwrap_or("").to_string();
        let mut map = match stack.component_nbt(cid) {
            Some(Tag::Compound(f)) => f.clone(),
            _ => Vec::new(),
        };
        if let Some((_, existing)) = map.iter_mut().find(|(k, _)| k == &info.name) {
            *existing = Tag::String(p.name.clone());
        } else {
            map.push((info.name.clone(), Tag::String(p.name.clone())));
        }
        stack.set_component_nbt(cid, Tag::Compound(map));
        DebugStickOutcome::Selected { prop: p.name.clone(), value: cur_val }
    }
}

/// Vanilla 26.3 `KnowledgeBookItem.use`: extracts recipe IDs from `minecraft:recipes`.
pub fn knowledge_book_recipes(stack: &Stack) -> Vec<String> {
    let cid = components::ids().recipes;
    let Some(Tag::List(list)) = stack.component_nbt(cid) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(Tag::as_str)
        .map(|s| if s.contains(':') { s.to_string() } else { format!("minecraft:{s}") })
        .collect()
}

/// Vanilla 26.3 `FoodOnAStickItem`: returns `(steerable_entity_name, durability_cost)`
/// (`carrot_on_a_stick` -> `("pig", 7)`, `warped_fungus_on_a_stick` -> `("strider", 1)`).
#[inline]
pub fn food_on_a_stick_spec(item: u32) -> Option<(&'static str, u16)> {
    let it = rine_data::get().items.get(item)?;
    match it.name.strip_prefix("minecraft:").unwrap_or(&it.name) {
        "carrot_on_a_stick" => Some(("pig", 7)),
        "warped_fungus_on_a_stick" => Some(("strider", 1)),
        _ => None,
    }
}

// ------------------------------------------------------------------ Golems & Wither

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GolemSpawn {
    SnowGolem { blocks: Vec<BlockPos>, spawn_pos: BlockPos },
    IronGolem { blocks: Vec<BlockPos>, spawn_pos: BlockPos },
    CopperGolem { blocks: Vec<BlockPos>, spawn_pos: BlockPos, chest_pos: BlockPos, chest_state: u16 },
    Wither { blocks: Vec<BlockPos>, spawn_pos: BlockPos, forwards_x: bool },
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
        // Vanilla `WitherSkullBlock.getOrCreateWitherFull()` + `BlockPattern.find()`:
        // tests all 24 `(forwards, up)` orientations (upright, upside-down, sideways, flat).
        const DIRS: [(i32, i32, i32); 6] = [(0, -1, 0), (0, 1, 0), (0, 0, -1), (0, 0, 1), (-1, 0, 0), (1, 0, 0)];
        for &(fx, fy, fz) in &DIRS {
            for &(ux, uy, uz) in &DIRS {
                if (fx == ux && fy == uy && fz == uz) || (fx == -ux && fy == -uy && fz == -uz) {
                    continue;
                }
                // `right = forwards.cross(up)`, `down = -up` (`BlockPattern.translateAndRotate`)
                let rx = fy * uz - fz * uy;
                let ry = fz * ux - fx * uz;
                let rz = fx * uy - fy * ux;
                // Placed skull can be at index 0 (left), 1 (center), or 2 (right) of row 0 (`^^^`).
                for shift in 0..=2i32 {
                    let origin = pos.offset(-rx * shift, -ry * shift, -rz * shift);
                    let at = |right: i32, down: i32| {
                        origin.offset(rx * right - ux * down, ry * right - uy * down, rz * right - uz * down)
                    };
                    let s0 = at(0, 0);
                    let s1 = at(1, 0);
                    let s2 = at(2, 0);
                    if !is_wither_skull(get(s0)) || !is_wither_skull(get(s1)) || !is_wither_skull(get(s2)) {
                        continue;
                    }
                    let b0 = at(0, 1);
                    let b1 = at(1, 1);
                    let b2 = at(2, 1);
                    let foot = at(1, 2);
                    if is_wither_base(get(b0))
                        && is_wither_base(get(b1))
                        && is_wither_base(get(b2))
                        && is_wither_base(get(foot))
                        && is_air(at(0, 2))
                        && is_air(at(2, 2))
                    {
                        return Some(GolemSpawn::Wither {
                            blocks: vec![s0, s1, s2, b0, b1, b2, foot],
                            spawn_pos: foot,
                            forwards_x: fx != 0,
                        });
                    }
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

/// Returns `true` if `item_id` is `minecraft:debug_stick`.
#[inline]
pub fn is_debug_stick(item_id: u32) -> bool {
    static ID: OnceLock<u32> = OnceLock::new();
    let id = *ID.get_or_init(|| {
        rine_data::get().registries.reg("minecraft:item").id_with_default_ns("debug_stick").unwrap_or(u32::MAX)
    });
    item_id != 0 && item_id == id
}

/// Vanilla `Tool.canDestroyBlocksInCreative` (`minecraft:tool` component).
/// Returns `false` if the stack explicitly sets `can_destroy_blocks_in_creative: false`
/// or is a default non-creative-breaking item (`debug_stick`, swords, trident, mace).
#[inline]
pub fn can_destroy_blocks_in_creative(stack: &Stack) -> bool {
    if stack.is_empty() {
        return true;
    }
    if is_debug_stick(stack.item) {
        return false;
    }
    let c = components::ids();
    if let Some(tag) = stack.component_nbt(c.tool) {
        return tag.get_bool_or("can_destroy_blocks_in_creative", true);
    }
    true
}

/// Extracts `minecraft:compostable` override for `UseCtx`:
/// `-1` = use built-in item table, `-2` = explicitly removed (`!compostable`), `0..=100` = custom percent.
#[inline]
pub fn compost_override_for_stack(stack: &Stack) -> i8 {
    if stack.is_empty() {
        return -1;
    }
    let c = components::ids();
    if stack.is_component_removed(c.compostable) {
        return -2;
    }
    if let Some(tag) = stack.component_nbt(c.compostable) {
        let chance = match tag {
            Tag::Float(v) => *v,
            Tag::Double(v) => *v as f32,
            Tag::Compound(_) => match tag.get("chance") {
                Some(Tag::Float(v)) => *v,
                Some(Tag::Double(v)) => *v as f32,
                _ => 0.0,
            },
            _ => 0.0,
        };
        return (chance.clamp(0.0, 1.0) * 100.0).round() as i8;
    }
    -1
}

/// Extracts `minecraft:block_transformer` override for `UseCtx`:
/// `-1` = use built-in item table, `-2` = explicitly removed, `0` = shovel, `1` = hoe, `2` = axe.
#[inline]
pub fn block_transformer_override_for_stack(stack: &Stack) -> i8 {
    if stack.is_empty() {
        return -1;
    }
    let c = components::ids();
    if stack.is_component_removed(c.block_transformer) {
        return -2;
    }
    if let Some(tag) = stack.component_nbt(c.block_transformer) {
        let s = match tag {
            Tag::String(s) => s.as_str(),
            _ => return -1,
        };
        return match s.strip_prefix("minecraft:").unwrap_or(s) {
            "shovel" | "flatten" => 0,
            "hoe" | "till" => 1,
            "axe" | "strip" | "scrape" | "wax_off" => 2,
            _ => -1,
        };
    }
    -1
}

/// Pure port of `DebugStickItem.handleInteraction` (Vanilla 26.3).
pub fn debug_stick_step(stack: &mut Stack, state: u16, cycle: bool, sneaking: bool) -> Option<DebugStickOutcome> {
    let blocks = &rine_data::get().blocks;
    let info = blocks.block_of(state);
    let block_key = if info.name.contains(':') {
        info.name.clone()
    } else {
        format!("minecraft:{}", info.name)
    };
    if info.props.is_empty() {
        return Some(DebugStickOutcome::Empty { block_name: block_key });
    }
    let c = components::ids();
    let cur_prop_name: Option<String> = stack
        .component_nbt(c.debug_stick_state)
        .and_then(|t| t.get_str(&block_key).map(str::to_string));

    if cycle {
        let prop_idx = cur_prop_name
            .as_deref()
            .and_then(|pn| info.props.iter().position(|p| p.name == pn))
            .unwrap_or(0);
        let prop = &info.props[prop_idx];
        let cur_val = blocks.get_prop(state, &prop.name)?;
        let val_idx = prop.values.iter().position(|v| v == cur_val).unwrap_or(0);
        let next_idx = if sneaking {
            if val_idx == 0 { prop.values.len() - 1 } else { val_idx - 1 }
        } else {
            (val_idx + 1) % prop.values.len()
        };
        let next_val = &prop.values[next_idx];
        let new_state = blocks.with_prop(state, &prop.name, next_val)?;
        Some(DebugStickOutcome::Updated {
            new_state,
            prop: prop.name.clone(),
            value: next_val.clone(),
        })
    } else {
        let next_prop_idx = match cur_prop_name
            .as_deref()
            .and_then(|pn| info.props.iter().position(|p| p.name == pn))
        {
            Some(i) => {
                if sneaking {
                    if i == 0 { info.props.len() - 1 } else { i - 1 }
                } else {
                    (i + 1) % info.props.len()
                }
            }
            None => {
                if sneaking { info.props.len() - 1 } else { 0 }
            }
        };
        let prop = &info.props[next_prop_idx];
        let mut map = stack
            .component_nbt(c.debug_stick_state)
            .cloned()
            .filter(|t| matches!(t, Tag::Compound(_)))
            .unwrap_or_else(Tag::compound);
        map.put(&block_key, Tag::String(prop.name.clone()));
        stack.set_component_nbt(c.debug_stick_state, map);
        let cur_val = blocks.get_prop(state, &prop.name).unwrap_or("").to_string();
        Some(DebugStickOutcome::Selected {
            prop: prop.name.clone(),
            value: cur_val,
        })
    }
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
    fn glider_and_max_damage_control_can_elytra_glide() {
        rine_data::init();
        let items = &rine_data::get().items;
        let elytra_id = items.by_name("elytra").unwrap().id;
        let chest_id = items.by_name("diamond_chestplate").unwrap().id;
        let stick_id = items.by_name("stick").unwrap().id;
        let c = components::ids();

        // Vanilla elytra: glides while damage < 431, stops at 431
        assert!(can_elytra_glide(&Stack::damaged(elytra_id, 1, 0)));
        assert!(can_elytra_glide(&Stack::damaged(elytra_id, 1, 430)));
        assert!(!can_elytra_glide(&Stack::damaged(elytra_id, 1, 431)));

        // Elytra with !minecraft:glider cannot glide
        let mut no_glide = Stack::new(elytra_id, 1);
        no_glide.remove_component(c.glider);
        assert!(!can_elytra_glide(&no_glide));

        // Elytra with custom max_damage=10 stops at damage=9
        let mut custom_max = Stack::damaged(elytra_id, 1, 8);
        custom_max.set_component_nbt(c.max_damage, Tag::Int(10));
        assert!(can_elytra_glide(&custom_max));
        custom_max.damage = 9;
        assert!(!can_elytra_glide(&custom_max));

        // Unbreakable elytra glides even at damage=431
        let mut unbreakable = Stack::damaged(elytra_id, 1, 431);
        unbreakable.set_component_nbt(c.unbreakable, Tag::compound());
        assert!(can_elytra_glide(&unbreakable));

        // Diamond chestplate with minecraft:glider={} glides until max_damage - 1 (527)
        let mut glide_chest = Stack::new(chest_id, 1);
        assert!(!can_elytra_glide(&glide_chest));
        glide_chest.set_component_nbt(c.glider, Tag::compound());
        assert!(can_elytra_glide(&glide_chest));
        glide_chest.damage = 527;
        assert!(!can_elytra_glide(&glide_chest));

        // Non-armor item needs both glider and matching equippable slot
        let mut glide_stick = Stack::new(stick_id, 1);
        glide_stick.set_component_nbt(c.glider, Tag::compound());
        assert!(!can_elytra_glide(&glide_stick));
        glide_stick.set_component_nbt(c.equippable, Tag::compound().with("slot", Tag::String("chest".into())));
        assert!(can_elytra_glide(&glide_stick));
        glide_stick.set_component_nbt(c.equippable, Tag::compound().with("slot", Tag::String("head".into())));
        assert!(!can_elytra_glide(&glide_stick));
        assert!(can_glide_using(&glide_stick, SLOT_HEAD));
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

    #[test]
    fn copper_armor_sound_goat_horn_lodestone_villager_food_and_mob_visibility() {
        rine_data::init();
        let items = &rine_data::get().items;
        let c = components::ids();

        // 1. Copper armor equip sound (Vanilla 26.3 ArmorMaterials.COPPER)
        for piece in ["copper_helmet", "copper_chestplate", "copper_leggings", "copper_boots"] {
            if let Some(it) = items.by_name(piece) {
                assert!(
                    matches!(kind(it.id), ItemUseKind::Equippable(e) if e.sound == "minecraft:item.armor.equip_copper"),
                    "{piece} must use item.armor.equip_copper"
                );
            }
        }

        // 2. Goat horn registry & inline custom Instrument
        let horn_id = items.by_name("goat_horn").unwrap().id;
        let mut reg_horn = Stack::new(horn_id, 1);
        reg_horn.set_component_nbt(c.instrument, Tag::String("minecraft:admire_goat_horn".into()));
        let (snd, vol, cd) = goat_horn_spec(&reg_horn);
        assert_eq!(snd, "minecraft:item.goat_horn.sound.4");
        assert_eq!(vol, 16.0);
        assert_eq!(cd, 140);

        let mut custom_horn = Stack::new(horn_id, 1);
        custom_horn.set_component_nbt(
            c.instrument,
            Tag::compound()
                .with("sound_event", Tag::String("minecraft:entity.ender_dragon.growl".into()))
                .with("use_duration", Tag::Float(3.5))
                .with("range", Tag::Float(128.0))
                .with("durability_damage", Tag::Int(2)),
        );
        let spec = instrument_spec(&custom_horn);
        assert_eq!(spec.sound.as_ref(), "minecraft:entity.ender_dragon.growl");
        assert_eq!(spec.volume, 8.0);
        assert_eq!(spec.cooldown_ticks, 70);
        assert_eq!(spec.durability_damage, 2);

        // 3. Compass + Lodestone binding & tracking tick
        let compass_id = items.by_name("compass").unwrap().id;
        assert!(is_compass(compass_id));
        let mut single = Stack::new(compass_id, 1);
        let pos = BlockPos::new(100, 64, -200);
        assert!(bind_lodestone_compass(&mut single, "minecraft:the_nether", pos, false).is_none());
        let components::item_behavior::ComponentOverride::Custom(lt) = single.lodestone_tracker() else {
            panic!("expected lodestone_tracker");
        };
        assert_eq!(lt.target, Some(("minecraft:the_nether".to_string(), pos)));
        assert!(lt.tracked);
        // Different dimension keeps target intact
        assert!(!tick_lodestone_tracker(&mut single, "minecraft:overworld", |_| false));
        // Same dimension with lodestone present keeps target intact
        assert!(!tick_lodestone_tracker(&mut single, "minecraft:the_nether", |p| p == pos));
        // Same dimension with lodestone broken clears target, preserves tracked=true
        assert!(tick_lodestone_tracker(&mut single, "minecraft:the_nether", |_| false));
        let components::item_behavior::ComponentOverride::Custom(lt2) = single.lodestone_tracker() else {
            panic!("expected lodestone_tracker after break");
        };
        assert_eq!(lt2.target, None);
        assert!(lt2.tracked);

        // Multi-stack survival binding consumes 1 and returns bound copy
        let mut multi = Stack::new(compass_id, 4);
        let bound = bind_lodestone_compass(&mut multi, "overworld", pos, false).expect("bound copy");
        assert_eq!(multi.count, 3);
        assert_eq!(bound.count, 1);
        assert!(bound.has_component(c.lodestone_tracker));

        // 4. VillagerFood (defaults + custom component + removal)
        let bread = Stack::new(items.by_name("bread").unwrap().id, 1);
        let carrot = Stack::new(items.by_name("carrot").unwrap().id, 1);
        let mut apple = Stack::new(items.by_name("apple").unwrap().id, 1);
        assert_eq!(villager_food_value(&bread), 4);
        assert_eq!(villager_food_value(&carrot), 1);
        assert_eq!(villager_food_value(&apple), 0);
        apple.set_component_nbt(c.villager_food, Tag::compound().with("nutrition", Tag::Int(6)));
        assert_eq!(villager_food_value(&apple), 6);
        let mut no_bread = bread.clone();
        no_bread.remove_component(c.villager_food);
        assert_eq!(villager_food_value(&no_bread), 0);

        // 5. MobVisibility (vanilla heads + custom component)
        let skel_skull = Stack::new(items.by_name("skeleton_skull").unwrap().id, 1);
        assert_eq!(mob_visibility_factor(&skel_skull, "skeleton"), 0.5);
        assert_eq!(mob_visibility_factor(&skel_skull, "zombie"), 1.0);
        let mut custom_helm = Stack::new(items.by_name("iron_helmet").unwrap().id, 1);
        custom_helm.set_component_nbt(
            c.mob_visibility,
            Tag::compound()
                .with("targeting_entity_types", Tag::List(vec![Tag::String("minecraft:creeper".into())]))
                .with("visibility", Tag::Float(0.25)),
        );
        assert_eq!(mob_visibility_factor(&custom_helm, "creeper"), 0.25);
        assert_eq!(mob_visibility_factor(&custom_helm, "skeleton"), 1.0);

        // 6. Full EquippableSpec fields + sulfur_cube_content
        let mut eq_item = Stack::new(items.by_name("stick").unwrap().id, 1);
        eq_item.set_component_nbt(
            c.equippable,
            Tag::compound()
                .with("slot", Tag::String("body".into()))
                .with("dispensable", Tag::bool(false))
                .with("damage_on_hurt", Tag::bool(false))
                .with("equip_on_interact", Tag::bool(true))
                .with("can_be_sheared", Tag::bool(true))
                .with("shearing_sound", Tag::String("minecraft:item.shears.snip".into()))
                .with("allowed_entities", Tag::String("minecraft:wolf".into())),
        );
        let components::item_behavior::ComponentOverride::Custom(eq) = eq_item.equippable_spec() else {
            panic!("expected equippable");
        };
        assert_eq!(eq.slot, "body");
        assert!(!eq.dispensable);
        assert!(!eq.damage_on_hurt);
        assert!(eq.equip_on_interact);
        assert!(eq.can_be_sheared);
        assert!(eq.allows_entity("wolf"));
        assert!(!eq.allows_entity("player"));
        assert!(!eq_item.equippable_damage_on_hurt());
        assert!(!eq_item.equippable_dispensable());

        let mut cube = Stack::new(items.by_name("stick").unwrap().id, 1);
        let inner = Stack::new(items.by_name("diamond").unwrap().id, 3);
        cube.set_sulfur_cube_content(Some(&inner));
        assert_eq!(cube.sulfur_cube_content(), Some(inner));
        cube.set_sulfur_cube_content(None);
        assert_eq!(cube.sulfur_cube_content(), None);

        // 7. DebugStickItem select & cycle (`debug_stick_state`)
        let b = &rine_data::get().blocks;
        let stairs = b.parse_state("minecraft:oak_stairs[facing=north,half=bottom,shape=straight]").unwrap();
        let mut stick = Stack::new(items.by_name("debug_stick").unwrap().id, 1);
        let sel = debug_stick_interact(&mut stick, stairs, false, false);
        assert!(matches!(sel, DebugStickOutcome::Selected { ref prop, .. } if prop == "facing"));
        let upd = debug_stick_interact(&mut stick, stairs, true, false);
        let DebugStickOutcome::Updated { new_state, prop, value } = upd else { panic!("expected Updated") };
        assert_eq!(prop, "facing");
        assert_ne!(new_state, stairs);
        assert_eq!(b.get_prop(new_state, "facing"), Some(value.as_str()));
        let stone = b.default_state("stone");
        assert!(matches!(debug_stick_interact(&mut stick, stone, true, false), DebugStickOutcome::Empty { .. }));

        // 8. KnowledgeBookItem & FoodOnAStickItem
        let mut kb = Stack::new(items.by_name("knowledge_book").unwrap().id, 1);
        kb.set_component_nbt(c.recipes, Tag::List(vec![Tag::String("minecraft:chest".into())]));
        assert_eq!(knowledge_book_recipes(&kb), vec!["minecraft:chest"]);
        assert_eq!(food_on_a_stick_spec(items.by_name("carrot_on_a_stick").unwrap().id), Some(("pig", 7)));
        assert_eq!(food_on_a_stick_spec(items.by_name("warped_fungus_on_a_stick").unwrap().id), Some(("strider", 1)));
    }
}

/// Vanilla 26.3 `BundleItem`, `BundleContents`, and `AbstractContainerMenu`
/// bundle click-override mechanics.
pub mod bundle {
    use crate::components;
    use crate::stack::Stack;
    use std::sync::OnceLock;

    pub const NO_SELECTED_ITEM: i32 = -1;
    pub const BUNDLE_USE_DURATION: u32 = 200;

    struct BundleLut {
        bundle_item: Vec<bool>,
        shulker_item: Vec<bool>,
    }

    fn lut() -> &'static BundleLut {
        static LUT: OnceLock<BundleLut> = OnceLock::new();
        LUT.get_or_init(|| {
            let items = &rine_data::get().items.items;
            let mut bundle_item = vec![false; items.len()];
            let mut shulker_item = vec![false; items.len()];
            for it in items {
                let id = it.id as usize;
                let short = it.name.strip_prefix("minecraft:").unwrap_or(&it.name);
                if short == "bundle" || short.ends_with("_bundle") {
                    bundle_item[id] = true;
                }
                if short.ends_with("shulker_box") {
                    shulker_item[id] = true;
                }
            }
            BundleLut { bundle_item, shulker_item }
        })
    }

    #[inline]
    pub fn is_bundle(item: u32) -> bool {
        lut().bundle_item.get(item as usize).copied().unwrap_or(false)
    }

    /// Vanilla `BundleContents.canItemBeInBundle` (`Item.canFitInsideContainerItems` /
    /// `BlockItem.canFitInsideContainerItems`): non-empty and not a shulker box.
    #[inline]
    pub fn can_be_in_bundle(stack: &Stack) -> bool {
        !stack.is_empty() && !lut().shulker_item.get(stack.item as usize).copied().unwrap_or(false)
    }

    /// Exact reduced rational matching Apache Commons `Fraction` used by `BundleContents`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Fraction {
        pub num: i64,
        pub den: i64,
    }

    impl Fraction {
        pub const ZERO: Self = Self { num: 0, den: 1 };
        pub const ONE: Self = Self { num: 1, den: 1 };
        pub const BUNDLE_OVERHEAD: Self = Self { num: 1, den: 16 };

        #[inline]
        pub fn new(num: i64, den: i64) -> Option<Self> {
            if den <= 0 {
                return None;
            }
            if num == 0 {
                return Some(Self::ZERO);
            }
            let g = gcd(num.unsigned_abs(), den as u64) as i64;
            Some(Self { num: num / g, den: den / g })
        }

        #[inline]
        pub fn checked_add(self, rhs: Self) -> Option<Self> {
            if self.num == 0 {
                return Some(rhs);
            }
            if rhs.num == 0 {
                return Some(self);
            }
            let g = gcd(self.den as u64, rhs.den as u64) as i64;
            let lcm_den = (self.den / g).checked_mul(rhs.den)?;
            let a = self.num.checked_mul(rhs.den / g)?;
            let b = rhs.num.checked_mul(self.den / g)?;
            Self::new(a.checked_add(b)?, lcm_den)
        }

        #[inline]
        pub fn checked_sub(self, rhs: Self) -> Option<Self> {
            self.checked_add(Self { num: -rhs.num, den: rhs.den })
        }

        #[inline]
        pub fn checked_mul_int(self, count: i32) -> Option<Self> {
            Self::new(self.num.checked_mul(count as i64)?, self.den)
        }

        /// `Math.max(remainingWeight.divideBy(itemWeight).intValue(), 0)`
        #[inline]
        pub fn floor_div(self, divisor: Self) -> i32 {
            if self.num <= 0 || divisor.num <= 0 {
                return 0;
            }
            let n = (self.num as i128) * (divisor.den as i128);
            let d = (self.den as i128) * (divisor.num as i128);
            (n / d).clamp(0, i32::MAX as i128) as i32
        }

        #[cfg(test)]
        #[inline]
        pub fn as_f32(self) -> f32 {
            self.num as f32 / self.den as f32
        }
    }

    #[inline]
    fn gcd(mut a: u64, mut b: u64) -> u64 {
        while b != 0 {
            let t = a % b;
            a = b;
            b = t;
        }
        a.max(1)
    }

    /// Vanilla `BundleContents.getWeight(ItemInstance)`:
    /// - item with `bundle_contents` component (not removed): `1/16 + contents.weight()`
    /// - item with non-empty `bees` component: `1`
    /// - otherwise: `1 / stack.effective_max_stack()`
    pub fn item_weight(stack: &Stack) -> Option<Fraction> {
        let c = components::ids();
        if !stack.is_component_removed(c.bundle_contents)
            && (stack.has_component(c.bundle_contents) || is_bundle(stack.item))
        {
            return contents_weight(stack)?.checked_add(Fraction::BUNDLE_OVERHEAD);
        }
        if stack.has_non_empty_bees() {
            return Some(Fraction::ONE);
        }
        Fraction::new(1, stack.effective_max_stack().max(1) as i64)
    }

    /// Vanilla `BundleContents.computeContentWeight`: sum of `item_weight(s) * s.count`.
    pub fn contents_weight(bundle: &Stack) -> Option<Fraction> {
        let c = components::ids();
        let Some(items) = bundle.item_list_stacks(c.bundle_contents) else {
            return Some(Fraction::ZERO);
        };
        let mut weight = Fraction::ZERO;
        for s in &items {
            if s.is_empty() {
                continue;
            }
            let iw = item_weight(s)?;
            let sw = iw.checked_mul_int(s.count)?;
            weight = weight.checked_add(sw)?;
        }
        Some(weight)
    }

    #[cfg(test)]
    #[inline]
    pub fn fullness(bundle: &Stack) -> f32 {
        contents_weight(bundle).unwrap_or(Fraction::ONE).as_f32()
    }

    #[cfg(test)]
    #[inline]
    pub fn selected_index(bundle: &Stack) -> i32 {
        let c = components::ids();
        if bundle.is_component_removed(c.bundle_contents) {
            return NO_SELECTED_ITEM;
        }
        bundle.bundle_selected()
    }

    #[inline]
    fn has_bundle_component(stack: &Stack) -> bool {
        let c = components::ids();
        is_bundle(stack.item) && !stack.is_component_removed(c.bundle_contents)
    }

    fn read_bundle(stack: &Stack) -> Option<(Vec<Stack>, i32)> {
        if !has_bundle_component(stack) {
            return None;
        }
        let c = components::ids();
        let items = stack.item_list_stacks(c.bundle_contents).unwrap_or_default();
        Some((items, stack.bundle_selected()))
    }

    /// Vanilla `BundleContents.Mutable.getMaxAmountToAdd`.
    pub fn max_amount_to_add(bundle: &Stack, item: &Stack) -> i32 {
        if !can_be_in_bundle(item) {
            return 0;
        }
        let Some(cur_w) = contents_weight(bundle) else { return 0 };
        let Some(item_w) = item_weight(item) else { return 0 };
        let Some(rem) = Fraction::ONE.checked_sub(cur_w) else { return 0 };
        rem.floor_div(item_w)
    }

    /// Vanilla `BundleItem.toggleSelectedItem` + `BundleContents.Mutable.toggleSelectedItem`.
    pub fn toggle_selected(bundle: &mut Stack, selected_item: i32) {
        let Some((items, cur)) = read_bundle(bundle) else { return };
        let next = if cur != selected_item && selected_item >= 0 && (selected_item as usize) < items.len() {
            selected_item
        } else {
            NO_SELECTED_ITEM
        };
        if next != cur {
            bundle.set_bundle_contents(&items, next);
        }
    }

    /// Vanilla `BundleContents.Mutable.tryInsert`: inserts as many items from `to_add`
    /// as fit under weight 1, merging matching stackable items to the front (`index 0`).
    /// Returns the number of items moved.
    pub fn try_insert(bundle: &mut Stack, to_add: &mut Stack) -> i32 {
        let Some((mut items, sel)) = read_bundle(bundle) else { return 0 };
        if !can_be_in_bundle(to_add) {
            return 0;
        }
        let Some(cur_w) = contents_weight(bundle) else { return 0 };
        let Some(item_w) = item_weight(to_add) else { return 0 };
        let Some(rem) = Fraction::ONE.checked_sub(cur_w) else { return 0 };
        let amount = to_add.count.min(rem.floor_div(item_w));
        if amount <= 0 {
            return 0;
        }

        let stack_idx = if to_add.is_stackable() {
            items.iter().position(|s| s.same_kind(to_add))
        } else {
            None
        };

        if let Some(idx) = stack_idx {
            let mut merged = items.remove(idx);
            merged.count += amount;
            items.insert(0, merged);
        } else {
            items.insert(0, to_add.with_count(amount));
        }

        to_add.count -= amount;
        if to_add.count <= 0 {
            *to_add = Stack::EMPTY;
        }
        bundle.set_bundle_contents(&items, sel);
        amount
    }

    /// Vanilla `BundleContents.Mutable.removeOne`: removes the selected item (or index 0)
    /// and clears `selected_item` to `-1`.
    pub fn remove_one(bundle: &mut Stack) -> Option<Stack> {
        let (mut items, sel) = read_bundle(bundle)?;
        if items.is_empty() {
            return None;
        }
        let idx = if sel >= 0 && (sel as usize) < items.len() { sel as usize } else { 0 };
        let removed = items.remove(idx);
        bundle.set_bundle_contents(&items, NO_SELECTED_ITEM);
        Some(removed)
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum BundleSound {
        Insert,
        InsertFail,
        RemoveOne,
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct ClickOutcome {
        pub handled: bool,
        pub consumed_result: bool,
        pub sound: Option<BundleSound>,
    }

    /// Vanilla `AbstractContainerMenu.tryItemClickBehaviourOverride`:
    /// tries `carried.overrideStackedOnOther`, then `slot.overrideOtherStackedOnMe`.
    #[allow(clippy::too_many_arguments)]
    pub fn try_click_override(
        slot_stack: &mut Stack,
        cursor: &mut Stack,
        primary: bool,
        may_pickup: bool,
        may_place_slot_item: bool,
        is_result_slot: bool,
        may_place_fn: impl Fn(&Stack) -> bool,
        max_for_fn: impl Fn(u32) -> i32,
    ) -> ClickOutcome {
        if has_bundle_component(cursor) {
            if primary && !slot_stack.is_empty() {
                let allow_mod = may_pickup && may_place_slot_item;
                let max_amt = if may_pickup { max_amount_to_add(cursor, slot_stack) } else { 0 };
                if max_amt > 0 && (allow_mod || max_amt >= slot_stack.count) {
                    let take = slot_stack.count.min(max_amt);
                    let mut taken = slot_stack.with_count(take);
                    let inserted = try_insert(cursor, &mut taken);
                    if inserted > 0 {
                        if is_result_slot {
                            *slot_stack = Stack::EMPTY;
                            return ClickOutcome { handled: true, consumed_result: true, sound: Some(BundleSound::Insert) };
                        }
                        slot_stack.count -= inserted;
                        if slot_stack.count <= 0 {
                            *slot_stack = Stack::EMPTY;
                        }
                        return ClickOutcome { handled: true, consumed_result: false, sound: Some(BundleSound::Insert) };
                    }
                }
                return ClickOutcome { handled: true, consumed_result: false, sound: Some(BundleSound::InsertFail) };
            }
            if !primary && slot_stack.is_empty() {
                if let Some(removed) = remove_one(cursor) {
                    if may_place_fn(&removed) {
                        let cap = max_for_fn(removed.item).min(removed.effective_max_stack());
                        let n = removed.count.min(cap).max(0);
                        if n > 0 {
                            *slot_stack = removed.with_count(n);
                            if n < removed.count {
                                let mut rem = removed.with_count(removed.count - n);
                                try_insert(cursor, &mut rem);
                                return ClickOutcome { handled: true, consumed_result: false, sound: None };
                            }
                            return ClickOutcome { handled: true, consumed_result: false, sound: Some(BundleSound::RemoveOne) };
                        }
                    }
                    let mut rem = removed;
                    try_insert(cursor, &mut rem);
                }
                return ClickOutcome { handled: true, consumed_result: false, sound: None };
            }
        }

        if has_bundle_component(slot_stack) {
            if primary && cursor.is_empty() {
                toggle_selected(slot_stack, NO_SELECTED_ITEM);
                return ClickOutcome::default();
            }
            let allow_mod = may_pickup && may_place_slot_item;
            if primary && !cursor.is_empty() {
                let sound = if allow_mod && try_insert(slot_stack, cursor) > 0 {
                    BundleSound::Insert
                } else {
                    BundleSound::InsertFail
                };
                return ClickOutcome { handled: true, consumed_result: false, sound: Some(sound) };
            }
            if !primary && cursor.is_empty() {
                let sound = if allow_mod {
                    if let Some(removed) = remove_one(slot_stack) {
                        *cursor = removed;
                        Some(BundleSound::RemoveOne)
                    } else {
                        None
                    }
                } else {
                    None
                };
                return ClickOutcome { handled: true, consumed_result: false, sound };
            }
            toggle_selected(slot_stack, NO_SELECTED_ITEM);
        }

        ClickOutcome::default()
    }

    /// Vanilla `BundleItem.onUseTick`: drops on tick 0 (`ticksRemaining == 200`),
    /// then every 2 ticks after 10 ticks (`ticksRemaining < 190 && ticksRemaining % 2 == 0`).
    #[inline]
    pub fn use_tick_should_drop(elapsed: u64) -> bool {
        if elapsed >= BUNDLE_USE_DURATION as u64 {
            return false;
        }
        let remaining = BUNDLE_USE_DURATION as u64 - elapsed;
        remaining == BUNDLE_USE_DURATION as u64 || (remaining < 190 && remaining % 2 == 0)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use rine_protocol::nbt::Tag;

        fn item(name: &str) -> u32 {
            rine_data::get().items.by_name(name).unwrap().id
        }

        #[test]
        fn bundle_lut_and_weight_rules() {
            rine_data::init();
            let bundle_id = item("bundle");
            let red_bundle_id = item("red_bundle");
            let shulker_id = item("shulker_box");
            let dirt_id = item("dirt");
            let pearl_id = item("ender_pearl");
            let sword_id = item("diamond_sword");
            let beehive_id = item("beehive");

            assert!(is_bundle(bundle_id));
            assert!(is_bundle(red_bundle_id));
            assert!(!is_bundle(dirt_id));
            assert!(!can_be_in_bundle(&Stack::new(shulker_id, 1)));
            assert!(can_be_in_bundle(&Stack::new(bundle_id, 1)));

            let mut b = Stack::new(bundle_id, 1);
            let mut p8 = Stack::new(pearl_id, 8);
            assert_eq!(try_insert(&mut b, &mut p8), 8);
            assert!(p8.is_empty());
            assert_eq!(contents_weight(&b), Fraction::new(1, 2));

            let mut dirt = Stack::new(dirt_id, 40);
            assert_eq!(try_insert(&mut b, &mut dirt), 32);
            assert_eq!(dirt.count, 8);
            assert_eq!(contents_weight(&b), Some(Fraction::ONE));

            let mut sword = Stack::new(sword_id, 1);
            assert_eq!(try_insert(&mut b, &mut sword), 0);

            let mut outer = Stack::new(red_bundle_id, 1);
            let mut inner = Stack::new(bundle_id, 1);
            let mut d16 = Stack::new(dirt_id, 16);
            assert_eq!(try_insert(&mut inner, &mut d16), 16);
            assert_eq!(item_weight(&inner), Fraction::new(5, 16));
            assert_eq!(try_insert(&mut outer, &mut inner), 1);
            assert_eq!(contents_weight(&outer), Fraction::new(5, 16));

            let mut hive = Stack::new(beehive_id, 1);
            hive.set_component_nbt(
                components::ids().bees,
                Tag::List(vec![Tag::compound()
                    .with("ticks_in_hive", Tag::Int(0))
                    .with("min_ticks_in_hive", Tag::Int(600))
                    .with("entity_data", Tag::compound().with("id", Tag::String("minecraft:bee".into())))]),
            );
            assert_eq!(item_weight(&hive), Some(Fraction::ONE));
            assert_eq!(try_insert(&mut outer, &mut hive), 0);

            let mut empty_b = Stack::new(bundle_id, 1);
            assert_eq!(try_insert(&mut empty_b, &mut hive), 1);
            assert_eq!(contents_weight(&empty_b), Some(Fraction::ONE));
        }

        #[test]
        fn bundle_merge_order_selection_and_remove_one() {
            rine_data::init();
            let mut b = Stack::new(item("bundle"), 1);
            let mut stone = Stack::new(item("stone"), 4);
            let mut dirt = Stack::new(item("dirt"), 3);
            let mut more_stone = Stack::new(item("stone"), 5);

            assert_eq!(try_insert(&mut b, &mut stone), 4);
            assert_eq!(try_insert(&mut b, &mut dirt), 3);
            assert_eq!(try_insert(&mut b, &mut more_stone), 5);
            let list = b.item_list_stacks(components::ids().bundle_contents).unwrap();
            assert_eq!(list.len(), 2);
            assert_eq!(list[0].item, item("stone"));
            assert_eq!(list[0].count, 9);
            assert_eq!(list[1].item, item("dirt"));

            toggle_selected(&mut b, 1);
            assert_eq!(selected_index(&b), 1);
            let popped = remove_one(&mut b).unwrap();
            assert_eq!(popped.item, item("dirt"));
            assert_eq!(popped.count, 3);
            assert_eq!(selected_index(&b), NO_SELECTED_ITEM);

            let popped2 = remove_one(&mut b).unwrap();
            assert_eq!(popped2.count, 9);
            assert!(b.patch.is_none());
        }

        #[test]
        fn bundle_use_tick_schedule_matches_vanilla() {
            assert!(use_tick_should_drop(0));
            for t in 1..=11 {
                assert!(!use_tick_should_drop(t), "tick {t} must not drop");
            }
            assert!(use_tick_should_drop(12));
            assert!(!use_tick_should_drop(13));
            assert!(use_tick_should_drop(14));
            assert!(use_tick_should_drop(198));
            assert!(!use_tick_should_drop(199));
            assert!(!use_tick_should_drop(200));
        }
    }
}
