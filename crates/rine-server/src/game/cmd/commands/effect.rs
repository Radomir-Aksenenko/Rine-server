//! /effect, /attribute (`EffectCommands`, `AttributeCommand`) and the
//! vanilla 26.3 mob effect / attribute engine (`MobEffects`, `MobEffectInstance`,
//! `LivingEntity.tickEffects`, equipment attribute modifiers).

use crate::combat_data;
use crate::game::cmd::{lit, Commands, Ctx};
use crate::game::Game;
use crate::out;
use ahash::AHashMap;
use bytes::Bytes;
use rine_command::error::java_double;
use rine_command::{CmdError, CmdResult};
use rine_protocol::ids::play::{C_REMOVE_MOB_EFFECT, C_UPDATE_ATTRIBUTES, C_UPDATE_MOB_EFFECT};
use rine_protocol::text::Text;
use rine_protocol::Writer;

const FLAG_AMBIENT: u8 = 1;
const FLAG_VISIBLE: u8 = 2;
const FLAG_SHOW_ICON: u8 = 4;

// Attribute indices in `SPECS` (verified by unit test `attr_idx_constants_match`).
pub const ATTR_MAX_HEALTH: usize = 0;
pub const ATTR_KNOCKBACK_RES: usize = 1;
pub const ATTR_MOVEMENT_SPEED: usize = 2;
pub const ATTR_ARMOR: usize = 3;
pub const ATTR_ARMOR_TOUGHNESS: usize = 4;
pub const ATTR_MAX_ABSORPTION: usize = 5;
pub const ATTR_SAFE_FALL_DISTANCE: usize = 9;
pub const ATTR_FALL_DAMAGE_MULT: usize = 10;
pub const ATTR_WAYPOINT_TRANSMIT_RANGE: usize = 20;
pub const ATTR_ATTACK_DAMAGE: usize = 26;
pub const ATTR_ATTACK_SPEED: usize = 27;
pub const ATTR_LUCK: usize = 28;
pub const ATTR_SWEEPING_DAMAGE_RATIO: usize = 34;

/// Compact effect discriminator cached on `Effect` so `tick()` does zero
/// string comparisons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum EffectKind {
    Other = 0,
    Speed,
    Slowness,
    Haste,
    MiningFatigue,
    Strength,
    Weakness,
    JumpBoost,
    Regeneration,
    Resistance,
    FireResistance,
    WaterBreathing,
    Invisibility,
    Hunger,
    Poison,
    Wither,
    HealthBoost,
    Absorption,
    Saturation,
    Glowing,
    Luck,
    Unluck,
    SlowFalling,
    ConduitPower,
    BreathOfTheNautilus,
    InstantHealth,
    InstantDamage,
}

impl EffectKind {
    fn from_id(id: &str) -> Self {
        let short = id.strip_prefix("minecraft:").unwrap_or(id);
        match short {
            "speed" => Self::Speed,
            "slowness" => Self::Slowness,
            "haste" => Self::Haste,
            "mining_fatigue" => Self::MiningFatigue,
            "strength" => Self::Strength,
            "weakness" => Self::Weakness,
            "jump_boost" => Self::JumpBoost,
            "regeneration" => Self::Regeneration,
            "resistance" => Self::Resistance,
            "fire_resistance" => Self::FireResistance,
            "water_breathing" => Self::WaterBreathing,
            "invisibility" => Self::Invisibility,
            "hunger" => Self::Hunger,
            "poison" => Self::Poison,
            "wither" => Self::Wither,
            "health_boost" => Self::HealthBoost,
            "absorption" => Self::Absorption,
            "saturation" => Self::Saturation,
            "glowing" => Self::Glowing,
            "luck" => Self::Luck,
            "unluck" => Self::Unluck,
            "slow_falling" => Self::SlowFalling,
            "conduit_power" => Self::ConduitPower,
            "breath_of_the_nautilus" => Self::BreathOfTheNautilus,
            "instant_health" => Self::InstantHealth,
            "instant_damage" => Self::InstantDamage,
            _ => Self::Other,
        }
    }

    /// Vanilla `MobEffects.java` attribute modifier `(attr_idx, mod_id, per_level_amount, op)`.
    fn attr_mod(self) -> Option<(usize, &'static str, f64, u8)> {
        match self {
            Self::Speed => Some((ATTR_MOVEMENT_SPEED, "minecraft:effect.speed", 0.2f32 as f64, 2)),
            Self::Slowness => Some((ATTR_MOVEMENT_SPEED, "minecraft:effect.slowness", -0.15f32 as f64, 2)),
            Self::Haste => Some((ATTR_ATTACK_SPEED, "minecraft:effect.haste", 0.1f32 as f64, 2)),
            Self::MiningFatigue => Some((ATTR_ATTACK_SPEED, "minecraft:effect.mining_fatigue", -0.1f32 as f64, 2)),
            Self::Strength => Some((ATTR_ATTACK_DAMAGE, "minecraft:effect.strength", 3.0, 0)),
            Self::Weakness => Some((ATTR_ATTACK_DAMAGE, "minecraft:effect.weakness", -4.0, 0)),
            Self::JumpBoost => Some((ATTR_SAFE_FALL_DISTANCE, "minecraft:effect.jump_boost", 1.0, 0)),
            Self::Invisibility => Some((ATTR_WAYPOINT_TRANSMIT_RANGE, "minecraft:effect.waypoint_transmit_range_hide", -1.0, 2)),
            Self::HealthBoost => Some((ATTR_MAX_HEALTH, "minecraft:effect.health_boost", 4.0, 0)),
            Self::Absorption => Some((ATTR_MAX_ABSORPTION, "minecraft:effect.absorption", 4.0, 0)),
            Self::Luck => Some((ATTR_LUCK, "minecraft:effect.luck", 1.0, 0)),
            Self::Unluck => Some((ATTR_LUCK, "minecraft:effect.unluck", -1.0, 0)),
            _ => None,
        }
    }
}

const SUM_FIRE_RES: u8 = 1 << 0;
const SUM_WATER_BREATH: u8 = 1 << 1;
const SUM_SLOW_FALLING: u8 = 1 << 2;
const SUM_INVISIBLE: u8 = 1 << 3;
const SUM_GLOWING: u8 = 1 << 4;

/// Cached O(1) summary of active combat/survival effects on an entity.
#[derive(Clone, Copy, Debug)]
pub struct EffectSummary {
    flags: u8,
    resistance_amp: i8,
}

impl Default for EffectSummary {
    fn default() -> Self {
        Self { flags: 0, resistance_amp: -1 }
    }
}

impl EffectSummary {
    #[inline]
    pub const fn fire_resistance(self) -> bool {
        self.flags & SUM_FIRE_RES != 0
    }
    #[inline]
    pub const fn water_breathing(self) -> bool {
        self.flags & SUM_WATER_BREATH != 0
    }
    #[inline]
    pub const fn slow_falling(self) -> bool {
        self.flags & SUM_SLOW_FALLING != 0
    }
    #[inline]
    pub const fn invisible(self) -> bool {
        self.flags & SUM_INVISIBLE != 0
    }
    #[inline]
    pub const fn glowing(self) -> bool {
        self.flags & SUM_GLOWING != 0
    }
    #[inline]
    pub const fn resistance_amp(self) -> Option<i32> {
        if self.resistance_amp >= 0 {
            Some(self.resistance_amp as i32)
        } else {
            None
        }
    }
}

/// `MobEffectInstance` without the hidden-effect chain.
#[derive(Clone, Debug)]
pub struct Effect {
    /// `minecraft:speed`.
    pub id: String,
    pub kind: EffectKind,
    pub amp: i32,
    /// Ticks left, -1 = infinite.
    pub dur: i32,
    pub ambient: bool,
    pub visible: bool,
    pub show_icon: bool,
}

impl Effect {
    pub fn new(id: impl Into<String>, dur: i32, amp: i32, ambient: bool, visible: bool, show_icon: bool) -> Self {
        let id = id.into();
        let kind = EffectKind::from_id(&id);
        Self { id, kind, amp, dur, ambient, visible, show_icon }
    }
}

/// Base value and modifiers of one attribute.
#[derive(Clone, Debug)]
pub struct AttrInst {
    pub base: f64,
    pub mods: Vec<Modifier>,
}

#[derive(Clone, Debug)]
pub struct Modifier {
    pub id: String,
    pub amount: f64,
    /// `AttributeModifier.Operation` id: 0 add_value, 1 multiplied_base, 2 multiplied_total.
    pub op: u8,
}

#[derive(Clone, Copy, Debug)]
enum TickAction {
    Heal(i32, f32),
    Poison(i32),
    Wither(i32),
    MagicDamage(i32, f32),
    Exhaust(i32, f32),
    Saturate(i32, i32),
}

/// Active effects and attribute modifiers per entity id.
#[derive(Default)]
pub struct State {
    pub effects: AHashMap<i32, Vec<Effect>>,
    /// Indexed like `SPECS`, created on first use.
    pub attrs: AHashMap<i32, Vec<AttrInst>>,
    /// O(1) cached combat/survival flags per entity id.
    summaries: AHashMap<i32, EffectSummary>,
    /// Reusable buffers for `tick` (zero allocations per tick).
    expired_buf: Vec<(i32, u32, EffectKind)>,
    action_buf: Vec<TickAction>,
}

impl State {
    /// O(1) read of cached active combat/survival effect flags.
    #[inline]
    pub fn summary(&self, eid: i32) -> EffectSummary {
        self.summaries.get(&eid).copied().unwrap_or_default()
    }

    /// O(1) read of the computed value of attribute `attr_idx` for `eid`.
    #[inline]
    pub fn attr_value(&self, eid: i32, attr_idx: usize) -> f64 {
        match self.attrs.get(&eid).and_then(|v| v.get(attr_idx)) {
            Some(inst) => calc(attr_idx, inst),
            None => SPECS[attr_idx].default,
        }
    }

    /// Active effects slice for persistence (`playerdata`).
    #[inline]
    pub fn active_effects(&self, eid: i32) -> &[Effect] {
        self.effects.get(&eid).map_or(&[], |v| v.as_slice())
    }

    fn attrs_mut_self(&mut self, eid: i32) -> &mut Vec<AttrInst> {
        self.attrs.entry(eid).or_insert_with(|| SPECS.iter().map(|s| AttrInst { base: s.default, mods: Vec::new() }).collect())
    }

    /// Builds a `C_UPDATE_ATTRIBUTES` frame for `idx` if syncable.
    pub fn attr_frame(&self, eid: i32, idx: usize) -> Option<Bytes> {
        if !SPECS[idx].sync {
            return None;
        }
        let h = attr_holder(idx);
        let inst = self.attrs.get(&eid)?.get(idx)?;
        Some(attr_pkt(eid, h, inst.base, &inst.mods))
    }

    /// Updates equipment attribute modifiers (head, chest, legs, feet, mainhand)
    /// and returns dirty flags for `[armor, toughness, kb_res, attack_dmg, attack_spd]`.
    pub fn update_equipment_mods(&mut self, eid: i32, armor_items: [u32; 4], held_item: u32) -> [(bool, usize); 5] {
        let slots = [
            (5u8, "minecraft:armor.helmet", armor_items[0]),
            (6u8, "minecraft:armor.chestplate", armor_items[1]),
            (7u8, "minecraft:armor.leggings", armor_items[2]),
            (8u8, "minecraft:armor.boots", armor_items[3]),
        ];
        let mut d = [false; 5];
        let attrs = self.attrs_mut_self(eid);
        for (expected_slot, mod_id, item_id) in slots {
            let ic = combat_data::item(item_id);
            let worn = ic.armor_slot() == expected_slot;
            let a = if worn && ic.armor() > 0.0 { Some(ic.armor() as f64) } else { None };
            let t = if worn && ic.toughness() > 0.0 { Some(ic.toughness() as f64) } else { None };
            let k = if worn && ic.knockback_res() > 0.0 { Some(ic.knockback_res() as f64) } else { None };
            d[0] |= set_or_clear_mod(&mut attrs[ATTR_ARMOR], mod_id, a, 0);
            d[1] |= set_or_clear_mod(&mut attrs[ATTR_ARMOR_TOUGHNESS], mod_id, t, 0);
            d[2] |= set_or_clear_mod(&mut attrs[ATTR_KNOCKBACK_RES], mod_id, k, 0);
        }
        let hc = combat_data::item(held_item);
        let dmg = if hc.attack_damage_mod() != 0.0 { Some(hc.attack_damage_mod() as f64) } else { None };
        let spd = if hc.attack_speed_mod() != 0.0 { Some(hc.attack_speed_mod() as f64) } else { None };
        d[3] |= set_or_clear_mod(&mut attrs[ATTR_ATTACK_DAMAGE], "minecraft:base_attack_damage", dmg, 0);
        d[4] |= set_or_clear_mod(&mut attrs[ATTR_ATTACK_SPEED], "minecraft:base_attack_speed", spd, 0);
        [
            (d[0], ATTR_ARMOR),
            (d[1], ATTR_ARMOR_TOUGHNESS),
            (d[2], ATTR_KNOCKBACK_RES),
            (d[3], ATTR_ATTACK_DAMAGE),
            (d[4], ATTR_ATTACK_SPEED),
        ]
    }

    fn apply_effect_mod(&mut self, eid: i32, kind: EffectKind, amp: i32) -> Option<usize> {
        let (attr_idx, mod_id, per_level, op) = kind.attr_mod()?;
        let amt = per_level * (amp + 1) as f64;
        if set_or_clear_mod(&mut self.attrs_mut_self(eid)[attr_idx], mod_id, Some(amt), op) {
            Some(attr_idx)
        } else {
            None
        }
    }

    fn remove_effect_mod(&mut self, eid: i32, kind: EffectKind) -> Option<usize> {
        let (attr_idx, mod_id, _, _) = kind.attr_mod()?;
        if set_or_clear_mod(&mut self.attrs_mut_self(eid)[attr_idx], mod_id, None, 0) {
            Some(attr_idx)
        } else {
            None
        }
    }

    fn rebuild_summary(&mut self, eid: i32) -> EffectSummary {
        let mut sum = EffectSummary::default();
        if let Some(list) = self.effects.get(&eid) {
            for e in list {
                match e.kind {
                    EffectKind::Resistance => {
                        let amp = e.amp.clamp(0, 127) as i8;
                        if amp > sum.resistance_amp {
                            sum.resistance_amp = amp;
                        }
                    }
                    EffectKind::FireResistance => sum.flags |= SUM_FIRE_RES,
                    EffectKind::WaterBreathing | EffectKind::ConduitPower | EffectKind::BreathOfTheNautilus => {
                        sum.flags |= SUM_WATER_BREATH;
                    }
                    EffectKind::SlowFalling => sum.flags |= SUM_SLOW_FALLING,
                    EffectKind::Invisibility => sum.flags |= SUM_INVISIBLE,
                    EffectKind::Glowing => sum.flags |= SUM_GLOWING,
                    _ => {}
                }
            }
        }
        if sum.flags == 0 && sum.resistance_amp < 0 {
            self.summaries.remove(&eid);
        } else {
            self.summaries.insert(eid, sum);
        }
        sum
    }
}

/// Attribute of the player supplier: registry path, default, range, and
/// whether `setSyncable(true)` (sent to clients).
struct Spec {
    name: &'static str,
    default: f64,
    min: f64,
    max: f64,
    sync: bool,
}

/// `LivingEntity.createLivingAttributes` plus `Player.createAttributes`
/// (later entries override earlier ones there). Spigot max values.
const SPECS: &[Spec] = &[
    Spec { name: "max_health", default: 20.0, min: 1.0, max: 1024.0, sync: true },
    Spec { name: "knockback_resistance", default: 0.0, min: -2.0, max: 1.0, sync: false },
    Spec { name: "movement_speed", default: 0.1f32 as f64, min: 0.0, max: 1024.0, sync: true },
    Spec { name: "armor", default: 0.0, min: 0.0, max: 30.0, sync: true },
    Spec { name: "armor_toughness", default: 0.0, min: 0.0, max: 20.0, sync: true },
    Spec { name: "max_absorption", default: 0.0, min: 0.0, max: 2048.0, sync: true },
    Spec { name: "step_height", default: 0.6, min: 0.0, max: 10.0, sync: true },
    Spec { name: "scale", default: 1.0, min: 0.0625, max: 16.0, sync: true },
    Spec { name: "gravity", default: 0.08, min: -1.0, max: 1.0, sync: true },
    Spec { name: "safe_fall_distance", default: 3.0, min: -1024.0, max: 1024.0, sync: true },
    Spec { name: "fall_damage_multiplier", default: 1.0, min: 0.0, max: 100.0, sync: true },
    Spec { name: "jump_strength", default: 0.42f32 as f64, min: 0.0, max: 32.0, sync: true },
    Spec { name: "entity_interaction_range", default: 3.0, min: 0.0, max: 64.0, sync: true },
    Spec { name: "oxygen_bonus", default: 0.0, min: 0.0, max: 1024.0, sync: true },
    Spec { name: "burning_time", default: 1.0, min: 0.0, max: 1024.0, sync: true },
    Spec { name: "explosion_knockback_resistance", default: 0.0, min: 0.0, max: 1.0, sync: true },
    Spec { name: "water_movement_efficiency", default: 0.0, min: 0.0, max: 1.0, sync: true },
    Spec { name: "movement_efficiency", default: 0.0, min: 0.0, max: 1.0, sync: true },
    Spec { name: "attack_knockback", default: 0.0, min: 0.0, max: 5.0, sync: false },
    Spec { name: "camera_distance", default: 4.0, min: 0.0, max: 32.0, sync: true },
    Spec { name: "waypoint_transmit_range", default: 6.0E7, min: 0.0, max: 6.0E7, sync: false },
    Spec { name: "bounciness", default: 0.0, min: 0.0, max: 1.0, sync: true },
    Spec { name: "air_drag_modifier", default: 1.0, min: 0.0, max: 2048.0, sync: true },
    Spec { name: "friction_modifier", default: 1.0, min: 0.0, max: 2048.0, sync: true },
    Spec { name: "name_tag_distance", default: 64.0, min: 0.0, max: 512.0, sync: true },
    Spec { name: "below_name_distance", default: 10.0, min: 0.0, max: 512.0, sync: true },
    Spec { name: "attack_damage", default: 1.0, min: 0.0, max: 2048.0, sync: false },
    Spec { name: "attack_speed", default: 4.0, min: 0.0, max: 1024.0, sync: true },
    Spec { name: "luck", default: 0.0, min: -1024.0, max: 1024.0, sync: true },
    Spec { name: "block_interaction_range", default: 4.5, min: 0.0, max: 64.0, sync: true },
    Spec { name: "block_break_speed", default: 1.0, min: 0.0, max: 1024.0, sync: true },
    Spec { name: "submerged_mining_speed", default: 0.2, min: 0.0, max: 20.0, sync: true },
    Spec { name: "sneaking_speed", default: 0.3, min: 0.0, max: 1.0, sync: true },
    Spec { name: "mining_efficiency", default: 0.0, min: 0.0, max: 1024.0, sync: true },
    Spec { name: "sweeping_damage_ratio", default: 0.0, min: 0.0, max: 1.0, sync: true },
    Spec { name: "waypoint_receive_range", default: 6.0E7, min: 0.0, max: 6.0E7, sync: false },
];

pub fn register(c: &mut Commands) {
    c.exec("effect clear", |x| {
        let e = x.source_entity()?;
        clear_all(x, vec![e])
    });
    c.exec("effect clear targets", |x| {
        let e = x.entities("targets")?;
        clear_all(x, e)
    });
    c.exec("effect clear targets effect", |x| {
        let e = x.entities("targets")?;
        let id = x.id("effect").to_string();
        clear_one(x, e, id)
    });
    c.exec("effect give targets effect", |x| give(x, None, 0, true));
    c.exec("effect give targets effect seconds", |x| {
        let s = x.int("seconds");
        give(x, Some(s), 0, true)
    });
    c.exec("effect give targets effect seconds amplifier", |x| {
        let s = x.int("seconds");
        let a = x.int("amplifier");
        give(x, Some(s), a, true)
    });
    c.exec("effect give targets effect seconds amplifier hideParticles", |x| {
        let s = x.int("seconds");
        let a = x.int("amplifier");
        let hide = x.bool("hideParticles");
        give(x, Some(s), a, !hide)
    });
    c.exec("effect give targets effect infinite", |x| give(x, Some(-1), 0, true));
    c.exec("effect give targets effect infinite amplifier", |x| {
        let a = x.int("amplifier");
        give(x, Some(-1), a, true)
    });
    c.exec("effect give targets effect infinite amplifier hideParticles", |x| {
        let a = x.int("amplifier");
        let hide = x.bool("hideParticles");
        give(x, Some(-1), a, !hide)
    });

    c.exec("attribute target attribute get", |x| get_value(x, 1.0));
    c.exec("attribute target attribute get scale", |x| {
        let s = x.double("scale");
        get_value(x, s)
    });
    c.exec("attribute target attribute base get", |x| base_get(x, 1.0));
    c.exec("attribute target attribute base get scale", |x| {
        let s = x.double("scale");
        base_get(x, s)
    });
    c.exec("attribute target attribute base set value", base_set);
    c.exec("attribute target attribute base reset", base_reset);
    c.exec("attribute target attribute modifier add id value add_value", |x| add_mod(x, 0));
    c.exec("attribute target attribute modifier add id value add_multiplied_base", |x| add_mod(x, 1));
    c.exec("attribute target attribute modifier add id value add_multiplied_total", |x| add_mod(x, 2));
    c.exec("attribute target attribute modifier remove id", remove_mod);
    c.exec("attribute target attribute modifier value get id", |x| mod_get(x, 1.0));
    c.exec("attribute target attribute modifier value get id scale", |x| {
        let s = x.double("scale");
        mod_get(x, s)
    });
}

/// Drop the effects and attributes of a player that left.
pub fn on_quit(g: &mut Game, eid: i32) {
    g.cs.effect.effects.remove(&eid);
    g.cs.effect.attrs.remove(&eid);
    g.cs.effect.summaries.remove(&eid);
    super::experience::forget(eid);
}

/// Vanilla `LivingEntity.tickEffects` + `MobEffectInstance.tickServer`:
/// runs periodic/instant effect ticks, decrements durations, removes expired
/// effects (including their attribute modifiers and metadata flags).
pub fn tick(g: &mut Game) {
    if g.cs.effect.effects.is_empty() {
        return;
    }
    let now_tick = g.tick as i32;
    let mut expired = std::mem::take(&mut g.cs.effect.expired_buf);
    let mut actions = std::mem::take(&mut g.cs.effect.action_buf);
    expired.clear();
    actions.clear();

    for (&eid, list) in g.cs.effect.effects.iter_mut() {
        let player_absorption = g
            .by_eid
            .get(&eid)
            .and_then(|&s| g.players.get(s))
            .and_then(|o| o.as_ref())
            .map(|p| p.absorption)
            .unwrap_or(0.0);

        list.retain_mut(|e| {
            // `MobEffectInstance.tickServer`: check tick effect before decrementing duration
            let tick_count = if e.dur < 0 { now_tick } else { e.dur };
            let keep = match e.kind {
                EffectKind::Absorption => player_absorption > 0.0,
                EffectKind::Regeneration => {
                    let interval = 50i32.checked_shr(e.amp.clamp(0, 31) as u32).unwrap_or(0);
                    if interval <= 0 || tick_count % interval == 0 {
                        actions.push(TickAction::Heal(eid, 1.0));
                    }
                    true
                }
                EffectKind::Poison => {
                    let interval = 25i32.checked_shr(e.amp.clamp(0, 31) as u32).unwrap_or(0);
                    if interval <= 0 || tick_count % interval == 0 {
                        actions.push(TickAction::Poison(eid));
                    }
                    true
                }
                EffectKind::Wither => {
                    let interval = 40i32.checked_shr(e.amp.clamp(0, 31) as u32).unwrap_or(0);
                    if interval <= 0 || tick_count % interval == 0 {
                        actions.push(TickAction::Wither(eid));
                    }
                    true
                }
                EffectKind::Hunger => {
                    actions.push(TickAction::Exhaust(eid, 0.005 * (e.amp + 1) as f32));
                    true
                }
                EffectKind::Saturation => {
                    actions.push(TickAction::Saturate(eid, e.amp + 1));
                    true
                }
                EffectKind::InstantHealth => {
                    let amt = 4i32.wrapping_shl(e.amp.clamp(0, 27) as u32).max(0) as f32;
                    actions.push(TickAction::Heal(eid, amt));
                    true
                }
                EffectKind::InstantDamage => {
                    let amt = 6i32.wrapping_shl(e.amp.clamp(0, 27) as u32).max(0) as f32;
                    actions.push(TickAction::MagicDamage(eid, amt));
                    true
                }
                _ => true,
            };

            if !keep {
                expired.push((eid, holder("minecraft:mob_effect", &e.id), e.kind));
                return false;
            }
            if e.dur < 0 {
                return true;
            }
            e.dur -= 1;
            if e.dur <= 0 {
                expired.push((eid, holder("minecraft:mob_effect", &e.id), e.kind));
                false
            } else {
                true
            }
        });
    }
    g.cs.effect.effects.retain(|_, v| !v.is_empty());

    // Apply collected tick actions
    for &act in &actions {
        match act {
            TickAction::Heal(eid, amount) => {
                if let Some(&slot) = g.by_eid.get(&eid) {
                    let max_hp = g.cs.effect.attr_value(eid, ATTR_MAX_HEALTH) as f32;
                    if let Some(p) = g.player(slot) {
                        if !p.dead && p.health > 0.0 && p.health < max_hp {
                            p.health = (p.health + amount).min(max_hp);
                            let (h, f, s) = (p.health, p.food, p.saturation);
                            p.send(out::set_health(h, f, s));
                        }
                    }
                }
            }
            TickAction::Poison(eid) => {
                if let Some(&slot) = g.by_eid.get(&eid) {
                    if g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| !p.dead && p.health > 1.0) {
                        crate::game::interact::damage(g, slot, 1.0, "magic");
                    }
                }
            }
            TickAction::Wither(eid) => {
                if let Some(&slot) = g.by_eid.get(&eid) {
                    crate::game::interact::damage(g, slot, 1.0, "wither");
                }
            }
            TickAction::MagicDamage(eid, amt) => {
                if let Some(&slot) = g.by_eid.get(&eid) {
                    crate::game::interact::damage(g, slot, amt, "magic");
                }
            }
            TickAction::Exhaust(eid, amt) => {
                if let Some(&slot) = g.by_eid.get(&eid) {
                    crate::game::survival::exhaust(g, slot, amt);
                }
            }
            TickAction::Saturate(eid, levels) => {
                if let Some(&slot) = g.by_eid.get(&eid) {
                    crate::game::survival::eat_block(g, slot, levels, 1.0);
                }
            }
        }
    }

    // Finalize expired effects (remove packet, attribute modifiers, summary & flags)
    for &(eid, hid, kind) in &expired {
        let f = remove_pkt(eid, hid);
        to_viewers(g, eid, f);
        if let Some(attr_idx) = g.cs.effect.remove_effect_mod(eid, kind) {
            sync_attr(g, eid, attr_idx);
        }
        let sum = g.cs.effect.rebuild_summary(eid);
        if let Some(&slot) = g.by_eid.get(&eid) {
            let max_hp = g.cs.effect.attr_value(eid, ATTR_MAX_HEALTH) as f32;
            let max_abs = g.cs.effect.attr_value(eid, ATTR_MAX_ABSORPTION) as f32;
            let mut meta_dirty = false;
            if let Some(p) = g.player(slot) {
                if kind == EffectKind::HealthBoost && p.health > max_hp {
                    p.health = max_hp;
                    let (h, f, s) = (p.health, p.food, p.saturation);
                    p.send(out::set_health(h, f, s));
                }
                if kind == EffectKind::Absorption && p.absorption > max_abs {
                    p.absorption = max_abs;
                    meta_dirty = true;
                }
                if p.invisible != sum.invisible() {
                    p.invisible = sum.invisible();
                    meta_dirty = true;
                }
                if p.glowing != sum.glowing() {
                    p.glowing = sum.glowing();
                    meta_dirty = true;
                }
            }
            if meta_dirty {
                crate::game::track::flags_changed(g, slot);
            }
        }
    }

    expired.clear();
    actions.clear();
    g.cs.effect.expired_buf = expired;
    g.cs.effect.action_buf = actions;
}

// ---- helpers ----

#[inline]
fn holder(registry: &str, id: &str) -> u32 {
    rine_data::get().registries.id(registry, id).unwrap_or(0)
}

/// Frame to the player `eid` itself and to the players that track it.
fn to_viewers(g: &mut Game, eid: i32, f: Bytes) {
    for p in g.players.iter_mut().flatten() {
        if p.eid == eid || p.tracked.contains(&eid) {
            p.out.push(f.clone());
        }
    }
}

fn effect_pkt(eid: i32, holder: u32, e: &Effect) -> Bytes {
    let mut flags = 0u8;
    if e.ambient {
        flags |= FLAG_AMBIENT;
    }
    if e.visible {
        flags |= FLAG_VISIBLE;
    }
    if e.show_icon {
        flags |= FLAG_SHOW_ICON;
    }
    out::frame_packet(C_UPDATE_MOB_EFFECT, |b| {
        b.w_varint(eid);
        b.w_varint(holder as i32);
        b.w_varint(e.amp);
        b.w_varint(e.dur);
        b.w_u8(flags);
    })
}

fn remove_pkt(eid: i32, holder: u32) -> Bytes {
    out::frame_packet(C_REMOVE_MOB_EFFECT, |b| {
        b.w_varint(eid);
        b.w_varint(holder as i32);
    })
}

/// `ClientboundUpdateAttributesPacket` with one attribute snapshot.
fn attr_pkt(eid: i32, holder: u32, base: f64, mods: &[Modifier]) -> Bytes {
    out::frame_packet(C_UPDATE_ATTRIBUTES, |b| {
        b.w_varint(eid);
        b.w_varint(1);
        b.w_varint(holder as i32);
        b.w_f64(base);
        b.w_varint(mods.len() as i32);
        for m in mods {
            b.w_str(&m.id);
            b.w_f64(m.amount);
            b.w_varint(m.op as i32);
        }
    })
}

fn effect_display(id: &str) -> Text {
    Text::key(format!("effect.{}", id.replace(':', ".")))
}

fn is_instant(id: &str) -> bool {
    id == "minecraft:instant_health" || id == "minecraft:instant_damage"
}

/// `EffectCommands.computeDurationInTicks`.
fn duration_ticks(seconds: Option<i32>, instant: bool) -> i32 {
    match seconds {
        Some(s) if instant => s,
        Some(-1) => -1,
        Some(s) => s * 20,
        None if instant => 1,
        None => 600,
    }
}

/// `MobEffectInstance.isShorterDurationThan`.
fn shorter(this: i32, other: i32) -> bool {
    this != -1 && (this < other || other == -1)
}

/// `MobEffectInstance.update` (hidden effects are not kept). True when
/// anything changed.
fn update(old: &mut Effect, new: &Effect) -> bool {
    let mut changed = false;
    if new.amp > old.amp {
        old.amp = new.amp;
        old.dur = new.dur;
        changed = true;
    } else if shorter(old.dur, new.dur) && new.amp == old.amp {
        old.dur = new.dur;
        changed = true;
    }
    if (!new.ambient && old.ambient) || changed {
        old.ambient = new.ambient;
        changed = true;
    }
    if new.visible != old.visible {
        old.visible = new.visible;
        changed = true;
    }
    if new.show_icon != old.show_icon {
        old.show_icon = new.show_icon;
        changed = true;
    }
    changed
}

/// `LivingEntity.addEffect` for a player. False when nothing changed.
pub fn add_effect(g: &mut Game, eid: i32, new: Effect) -> bool {
    let list = g.cs.effect.effects.entry(eid).or_default();
    let (changed, stored) = match list.iter().position(|e| e.id == new.id) {
        Some(i) => {
            let c = update(&mut list[i], &new);
            (c, list[i].clone())
        }
        None => {
            list.push(new);
            (true, list[list.len() - 1].clone())
        }
    };
    if changed {
        let f = effect_pkt(eid, holder("minecraft:mob_effect", &stored.id), &stored);
        to_viewers(g, eid, f);
        if let Some(attr_idx) = g.cs.effect.apply_effect_mod(eid, stored.kind, stored.amp) {
            sync_attr(g, eid, attr_idx);
        }
        let sum = g.cs.effect.rebuild_summary(eid);
        if let Some(&slot) = g.by_eid.get(&eid) {
            let max_abs = g.cs.effect.attr_value(eid, ATTR_MAX_ABSORPTION) as f32;
            let mut meta_dirty = false;
            if let Some(p) = g.player(slot) {
                if stored.kind == EffectKind::Absorption {
                    let grant = (4 * (1 + stored.amp)).max(0) as f32;
                    let next = p.absorption.max(grant).min(max_abs);
                    if (next - p.absorption).abs() > 1e-5 {
                        p.absorption = next;
                        meta_dirty = true;
                    }
                }
                if p.invisible != sum.invisible() {
                    p.invisible = sum.invisible();
                    meta_dirty = true;
                }
                if p.glowing != sum.glowing() {
                    p.glowing = sum.glowing();
                    meta_dirty = true;
                }
            }
            if meta_dirty {
                crate::game::track::flags_changed(g, slot);
            }
        }
    }
    changed
}

/// Remove one effect; sends the removal to the viewers.
pub fn remove_one(g: &mut Game, eid: i32, id: &str) -> bool {
    let Some(list) = g.cs.effect.effects.get_mut(&eid) else { return false };
    let Some(i) = list.iter().position(|e| e.id == id) else { return false };
    let removed = list.remove(i);
    if list.is_empty() {
        g.cs.effect.effects.remove(&eid);
    }
    let f = remove_pkt(eid, holder("minecraft:mob_effect", id));
    to_viewers(g, eid, f);
    if let Some(attr_idx) = g.cs.effect.remove_effect_mod(eid, removed.kind) {
        sync_attr(g, eid, attr_idx);
    }
    let sum = g.cs.effect.rebuild_summary(eid);
    if let Some(&slot) = g.by_eid.get(&eid) {
        let max_hp = g.cs.effect.attr_value(eid, ATTR_MAX_HEALTH) as f32;
        let max_abs = g.cs.effect.attr_value(eid, ATTR_MAX_ABSORPTION) as f32;
        let mut meta_dirty = false;
        if let Some(p) = g.player(slot) {
            if removed.kind == EffectKind::HealthBoost && p.health > max_hp {
                p.health = max_hp;
                let (h, f, s) = (p.health, p.food, p.saturation);
                p.send(out::set_health(h, f, s));
            }
            if removed.kind == EffectKind::Absorption && p.absorption > max_abs {
                p.absorption = max_abs;
                meta_dirty = true;
            }
            if p.invisible != sum.invisible() {
                p.invisible = sum.invisible();
                meta_dirty = true;
            }
            if p.glowing != sum.glowing() {
                p.glowing = sum.glowing();
                meta_dirty = true;
            }
        }
        if meta_dirty {
            crate::game::track::flags_changed(g, slot);
        }
    }
    true
}

pub fn remove_all(g: &mut Game, eid: i32) -> bool {
    let Some(list) = g.cs.effect.effects.remove(&eid) else { return false };
    for e in &list {
        let f = remove_pkt(eid, holder("minecraft:mob_effect", &e.id));
        to_viewers(g, eid, f);
    }
    let mut had_hb = false;
    let mut had_abs = false;
    for e in &list {
        if e.kind == EffectKind::HealthBoost {
            had_hb = true;
        } else if e.kind == EffectKind::Absorption {
            had_abs = true;
        }
        if let Some(attr_idx) = g.cs.effect.remove_effect_mod(eid, e.kind) {
            sync_attr(g, eid, attr_idx);
        }
    }
    let sum = g.cs.effect.rebuild_summary(eid);
    if let Some(&slot) = g.by_eid.get(&eid) {
        let max_hp = g.cs.effect.attr_value(eid, ATTR_MAX_HEALTH) as f32;
        let max_abs = g.cs.effect.attr_value(eid, ATTR_MAX_ABSORPTION) as f32;
        let mut meta_dirty = false;
        if let Some(p) = g.player(slot) {
            if had_hb && p.health > max_hp {
                p.health = max_hp;
                let (h, f, s) = (p.health, p.food, p.saturation);
                p.send(out::set_health(h, f, s));
            }
            if had_abs && p.absorption > max_abs {
                p.absorption = max_abs;
                meta_dirty = true;
            }
            if p.invisible != sum.invisible() {
                p.invisible = sum.invisible();
                meta_dirty = true;
            }
            if p.glowing != sum.glowing() {
                p.glowing = sum.glowing();
                meta_dirty = true;
            }
        }
        if meta_dirty {
            crate::game::track::flags_changed(g, slot);
        }
    }
    !list.is_empty()
}

fn set_or_clear_mod(inst: &mut AttrInst, mod_id: &str, amount: Option<f64>, op: u8) -> bool {
    match amount {
        Some(amt) => {
            if let Some(m) = inst.mods.iter_mut().find(|m| m.id == mod_id) {
                if m.amount == amt && m.op == op {
                    return false;
                }
                m.amount = amt;
                m.op = op;
                true
            } else {
                inst.mods.push(Modifier { id: mod_id.to_string(), amount: amt, op });
                true
            }
        }
        None => {
            let before = inst.mods.len();
            inst.mods.retain(|m| m.id != mod_id);
            inst.mods.len() != before
        }
    }
}

/// Entities that are players (the only living entities here).
fn living(g: &Game, eid: i32) -> bool {
    g.by_eid.contains_key(&eid)
}

fn clear_all(x: &mut Ctx, eids: Vec<i32>) -> CmdResult<i32> {
    let mut hit = Vec::new();
    for eid in eids {
        if living(x.g, eid) && remove_all(x.g, eid) {
            hit.push(eid);
        }
    }
    if hit.is_empty() {
        return Err(CmdError::key("commands.effect.clear.everything.failed"));
    }
    let n = hit.len() as i32;
    let msg = if n == 1 {
        Text::tr("commands.effect.clear.everything.success.single", vec![x.name_of(hit[0])])
    } else {
        Text::tr("commands.effect.clear.everything.success.multiple", vec![lit(n)])
    };
    x.success(msg, true);
    Ok(n)
}

fn clear_one(x: &mut Ctx, eids: Vec<i32>, id: String) -> CmdResult<i32> {
    let mut hit = Vec::new();
    for eid in eids {
        if living(x.g, eid) && remove_one(x.g, eid, &id) {
            hit.push(eid);
        }
    }
    if hit.is_empty() {
        return Err(CmdError::key("commands.effect.clear.specific.failed"));
    }
    let n = hit.len() as i32;
    let display = effect_display(&id);
    let msg = if n == 1 {
        Text::tr("commands.effect.clear.specific.success.single", vec![display, x.name_of(hit[0])])
    } else {
        Text::tr("commands.effect.clear.specific.success.multiple", vec![display, lit(n)])
    };
    x.success(msg, true);
    Ok(n)
}

/// `EffectCommands.giveEffect`.
fn give(x: &mut Ctx, seconds: Option<i32>, amp: i32, particles: bool) -> CmdResult<i32> {
    let eids = x.entities("targets")?;
    let id = x.id("effect").to_string();
    let duration = duration_ticks(seconds, is_instant(&id));
    let mut hit = Vec::new();
    for eid in eids {
        if !living(x.g, eid) {
            continue;
        }
        let e = Effect {
            id: id.clone(),
            kind: EffectKind::from_id(&id),
            amp,
            dur: duration,
            ambient: false,
            visible: particles,
            show_icon: particles,
        };
        if add_effect(x.g, eid, e) {
            hit.push(eid);
        }
    }
    if hit.is_empty() {
        return Err(CmdError::key("commands.effect.give.failed"));
    }
    let n = hit.len() as i32;
    let display = effect_display(&id);
    let secs = lit(duration / 20);
    let msg = if n == 1 {
        Text::tr("commands.effect.give.success.single", vec![display, x.name_of(hit[0]), secs])
    } else {
        Text::tr("commands.effect.give.success.multiple", vec![display, lit(n), secs])
    };
    x.success(msg, true);
    Ok(n)
}

// ---- attributes ----

fn spec_index(attr: &str) -> Option<usize> {
    let path = attr.strip_prefix("minecraft:")?;
    SPECS.iter().position(|s| s.name == path)
}

fn attr_desc(attr: &str) -> Text {
    let path = attr.strip_prefix("minecraft:").unwrap_or(attr);
    Text::key(format!("attribute.name.{path}"))
}

fn attr_holder(idx: usize) -> u32 {
    holder("minecraft:attribute", &format!("minecraft:{}", SPECS[idx].name))
}

/// Attribute instances of an entity, created at the defaults.
fn attrs_mut(g: &mut Game, eid: i32) -> &mut Vec<AttrInst> {
    g.cs.effect.attrs.entry(eid).or_insert_with(|| SPECS.iter().map(|s| AttrInst { base: s.default, mods: Vec::new() }).collect())
}

/// `AttributeInstance.calculateValue`, clamped to the attribute range.
fn calc(idx: usize, inst: &AttrInst) -> f64 {
    let mut base = inst.base;
    for m in inst.mods.iter().filter(|m| m.op == 0) {
        base += m.amount;
    }
    let mut result = base;
    for m in inst.mods.iter().filter(|m| m.op == 1) {
        result += base * m.amount;
    }
    for m in inst.mods.iter().filter(|m| m.op == 2) {
        result *= 1.0 + m.amount;
    }
    let s = &SPECS[idx];
    if result.is_nan() {
        s.min
    } else {
        result.max(s.min).min(s.max)
    }
}

/// `getLivingEntity` then `getEntityWithAttribute`: attribute index.
fn need_attr(x: &Ctx, eid: i32, attr: &str) -> CmdResult<usize> {
    if !living(x.g, eid) {
        return Err(CmdError::tr("commands.attribute.failed.entity", vec![x.name_of(eid)]));
    }
    spec_index(attr).ok_or_else(|| CmdError::tr("commands.attribute.failed.no_attribute", vec![x.name_of(eid), attr_desc(attr)]))
}

/// Target entity, attribute name and index, as the executors need them.
fn target_attr(x: &mut Ctx) -> CmdResult<(i32, String, usize)> {
    let eid = x.entity("target")?;
    let attr = x.id("attribute").to_string();
    let idx = need_attr(x, eid, &attr)?;
    Ok((eid, attr, idx))
}

/// Send the attribute to the viewers when clients see it.
fn sync_attr(g: &mut Game, eid: i32, idx: usize) {
    if !SPECS[idx].sync {
        return;
    }
    let f = {
        let h = attr_holder(idx);
        let inst = &attrs_mut(g, eid)[idx];
        attr_pkt(eid, h, inst.base, &inst.mods)
    };
    to_viewers(g, eid, f);
}

fn get_value(x: &mut Ctx, scale: f64) -> CmdResult<i32> {
    let (eid, attr, idx) = target_attr(x)?;
    let v = calc(idx, &attrs_mut(x.g, eid)[idx]);
    let msg = Text::tr("commands.attribute.value.get.success", vec![attr_desc(&attr), x.name_of(eid), lit(java_double(v))]);
    x.success(msg, false);
    Ok((v * scale) as i32)
}

fn base_get(x: &mut Ctx, scale: f64) -> CmdResult<i32> {
    let (eid, attr, idx) = target_attr(x)?;
    let v = attrs_mut(x.g, eid)[idx].base;
    let msg = Text::tr("commands.attribute.base_value.get.success", vec![attr_desc(&attr), x.name_of(eid), lit(java_double(v))]);
    x.success(msg, false);
    Ok((v * scale) as i32)
}

fn base_set(x: &mut Ctx) -> CmdResult<i32> {
    let (eid, attr, idx) = target_attr(x)?;
    let v = x.double("value");
    let changed = {
        let inst = &mut attrs_mut(x.g, eid)[idx];
        let differs = inst.base != v;
        inst.base = v;
        differs
    };
    if changed {
        sync_attr(x.g, eid, idx);
    }
    let msg = Text::tr("commands.attribute.base_value.set.success", vec![attr_desc(&attr), x.name_of(eid), lit(java_double(v))]);
    x.success(msg, false);
    Ok(1)
}

fn base_reset(x: &mut Ctx) -> CmdResult<i32> {
    let (eid, attr, idx) = target_attr(x)?;
    let def = SPECS[idx].default;
    let changed = {
        let inst = &mut attrs_mut(x.g, eid)[idx];
        let differs = inst.base != def;
        inst.base = def;
        differs
    };
    if changed {
        sync_attr(x.g, eid, idx);
    }
    let msg = Text::tr("commands.attribute.base_value.reset.success", vec![attr_desc(&attr), x.name_of(eid), lit(java_double(def))]);
    x.success(msg, false);
    Ok(1)
}

fn add_mod(x: &mut Ctx, op: u8) -> CmdResult<i32> {
    let (eid, attr, idx) = target_attr(x)?;
    let id = x.id("id").to_string();
    let amount = x.double("value");
    if attrs_mut(x.g, eid)[idx].mods.iter().any(|m| m.id == id) {
        return Err(CmdError::tr(
            "commands.attribute.failed.modifier_already_present",
            vec![Text::plain(id), attr_desc(&attr), x.name_of(eid)],
        ));
    }
    attrs_mut(x.g, eid)[idx].mods.push(Modifier { id: id.clone(), amount, op });
    sync_attr(x.g, eid, idx);
    let msg = Text::tr("commands.attribute.modifier.add.success", vec![Text::plain(id), attr_desc(&attr), x.name_of(eid)]);
    x.success(msg, false);
    Ok(1)
}

fn remove_mod(x: &mut Ctx) -> CmdResult<i32> {
    let (eid, attr, idx) = target_attr(x)?;
    let id = x.id("id").to_string();
    let removed = {
        let mods = &mut attrs_mut(x.g, eid)[idx].mods;
        let before = mods.len();
        mods.retain(|m| m.id != id);
        mods.len() != before
    };
    if !removed {
        return Err(CmdError::tr("commands.attribute.failed.no_modifier", vec![attr_desc(&attr), x.name_of(eid), Text::plain(id)]));
    }
    sync_attr(x.g, eid, idx);
    let msg = Text::tr("commands.attribute.modifier.remove.success", vec![Text::plain(id), attr_desc(&attr), x.name_of(eid)]);
    x.success(msg, false);
    Ok(1)
}

fn mod_get(x: &mut Ctx, scale: f64) -> CmdResult<i32> {
    let (eid, attr, idx) = target_attr(x)?;
    let id = x.id("id").to_string();
    let found = attrs_mut(x.g, eid)[idx].mods.iter().find(|m| m.id == id).map(|m| m.amount);
    let Some(v) = found else {
        return Err(CmdError::tr("commands.attribute.failed.no_modifier", vec![attr_desc(&attr), x.name_of(eid), Text::plain(id)]));
    };
    let msg = Text::tr(
        "commands.attribute.modifier.value.get.success",
        vec![Text::plain(id), attr_desc(&attr), x.name_of(eid), lit(java_double(v))],
    );
    x.success(msg, false);
    Ok((v * scale) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attr_idx_constants_match_specs() {
        assert_eq!(SPECS[ATTR_MAX_HEALTH].name, "max_health");
        assert_eq!(SPECS[ATTR_KNOCKBACK_RES].name, "knockback_resistance");
        assert_eq!(SPECS[ATTR_MOVEMENT_SPEED].name, "movement_speed");
        assert_eq!(SPECS[ATTR_ARMOR].name, "armor");
        assert_eq!(SPECS[ATTR_ARMOR_TOUGHNESS].name, "armor_toughness");
        assert_eq!(SPECS[ATTR_MAX_ABSORPTION].name, "max_absorption");
        assert_eq!(SPECS[ATTR_SAFE_FALL_DISTANCE].name, "safe_fall_distance");
        assert_eq!(SPECS[ATTR_FALL_DAMAGE_MULT].name, "fall_damage_multiplier");
        assert_eq!(SPECS[ATTR_WAYPOINT_TRANSMIT_RANGE].name, "waypoint_transmit_range");
        assert_eq!(SPECS[ATTR_ATTACK_DAMAGE].name, "attack_damage");
        assert_eq!(SPECS[ATTR_ATTACK_SPEED].name, "attack_speed");
        assert_eq!(SPECS[ATTR_LUCK].name, "luck");
        assert_eq!(SPECS[ATTR_SWEEPING_DAMAGE_RATIO].name, "sweeping_damage_ratio");
    }

    #[test]
    fn effect_attr_calc_matches_vanilla() {
        let mut inst = AttrInst { base: SPECS[ATTR_ATTACK_DAMAGE].default, mods: Vec::new() };
        // Diamond sword (+6) + Strength II (+6)
        assert!(set_or_clear_mod(&mut inst, "minecraft:base_attack_damage", Some(6.0), 0));
        assert!(set_or_clear_mod(&mut inst, "minecraft:effect.strength", Some(6.0), 0));
        assert!((calc(ATTR_ATTACK_DAMAGE, &inst) - 13.0).abs() < 1e-6);

        // Speed II (+40% multiplied_total) on base 0.1
        let mut spd = AttrInst { base: SPECS[ATTR_MOVEMENT_SPEED].default, mods: Vec::new() };
        let (_, mid, per, op) = EffectKind::Speed.attr_mod().unwrap();
        set_or_clear_mod(&mut spd, mid, Some(per * 2.0), op);
        assert!((calc(ATTR_MOVEMENT_SPEED, &spd) - (0.1f32 as f64) * 1.4).abs() < 1e-6);
    }
}
