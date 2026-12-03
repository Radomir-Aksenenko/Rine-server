//! /effect, /attribute (`EffectCommands`, `AttributeCommand`) and the
//! vanilla 26.3 mob effect / attribute engine (`MobEffects`, `MobEffectInstance`,
//! `LivingEntity.tickEffects`, equipment attribute modifiers).

use crate::combat_data;
use crate::game::cmd::{lit, Commands, Ctx};
use crate::game::Game;
use crate::out;
use crate::stack::Stack;
use ahash::AHashMap;
use bytes::Bytes;
use rine_command::error::java_double;
use rine_command::{CmdError, CmdResult};
use rine_protocol::ids::play::{C_REMOVE_MOB_EFFECT, C_UPDATE_ATTRIBUTES, C_UPDATE_MOB_EFFECT};
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use rine_protocol::Writer;

const FLAG_AMBIENT: u8 = 1;
const FLAG_VISIBLE: u8 = 2;
const FLAG_SHOW_ICON: u8 = 4;

// Attribute indices in `SPECS` (all 40 Vanilla 26.3 attributes; verified by unit test `attr_idx_constants_match`).
pub const ATTR_MAX_HEALTH: usize = 0;
pub const ATTR_KNOCKBACK_RES: usize = 1;
pub const ATTR_MOVEMENT_SPEED: usize = 2;
pub const ATTR_ARMOR: usize = 3;
pub const ATTR_ARMOR_TOUGHNESS: usize = 4;
pub const ATTR_MAX_ABSORPTION: usize = 5;
pub const ATTR_STEP_HEIGHT: usize = 6;
pub const ATTR_SCALE: usize = 7;
pub const ATTR_GRAVITY: usize = 8;
pub const ATTR_SAFE_FALL_DISTANCE: usize = 9;
pub const ATTR_FALL_DAMAGE_MULT: usize = 10;
pub const ATTR_JUMP_STRENGTH: usize = 11;
pub const ATTR_ENTITY_INTERACTION_RANGE: usize = 12;
pub const ATTR_OXYGEN_BONUS: usize = 13;
pub const ATTR_BURNING_TIME: usize = 14;
pub const ATTR_EXPLOSION_KNOCKBACK_RES: usize = 15;
pub const ATTR_WATER_MOVEMENT_EFFICIENCY: usize = 16;
pub const ATTR_MOVEMENT_EFFICIENCY: usize = 17;
pub const ATTR_ATTACK_KNOCKBACK: usize = 18;
pub const ATTR_CAMERA_DISTANCE: usize = 19;
pub const ATTR_WAYPOINT_TRANSMIT_RANGE: usize = 20;
pub const ATTR_BOUNCINESS: usize = 21;
pub const ATTR_AIR_DRAG_MODIFIER: usize = 22;
pub const ATTR_FRICTION_MODIFIER: usize = 23;
pub const ATTR_NAME_TAG_DISTANCE: usize = 24;
pub const ATTR_BELOW_NAME_DISTANCE: usize = 25;
pub const ATTR_ATTACK_DAMAGE: usize = 26;
pub const ATTR_ATTACK_SPEED: usize = 27;
pub const ATTR_LUCK: usize = 28;
pub const ATTR_BLOCK_INTERACTION_RANGE: usize = 29;
pub const ATTR_BLOCK_BREAK_SPEED: usize = 30;
pub const ATTR_SUBMERGED_MINING_SPEED: usize = 31;
pub const ATTR_SNEAKING_SPEED: usize = 32;
pub const ATTR_MINING_EFFICIENCY: usize = 33;
pub const ATTR_SWEEPING_DAMAGE_RATIO: usize = 34;
pub const ATTR_WAYPOINT_RECEIVE_RANGE: usize = 35;
pub const ATTR_FLYING_SPEED: usize = 36;
pub const ATTR_FOLLOW_RANGE: usize = 37;
pub const ATTR_SPAWN_REINFORCEMENTS: usize = 38;
pub const ATTR_TEMPT_RANGE: usize = 39;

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
    BadOmen,
    RaidOmen,
    TrialOmen,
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
            "bad_omen" => Self::BadOmen,
            "raid_omen" => Self::RaidOmen,
            "trial_omen" => Self::TrialOmen,
            _ => Self::Other,
        }
    }

    /// Vanilla `MobEffect.withSoundOnAdded` for omen effects (`MobEffects.java`).
    #[inline]
    pub const fn added_sound(self) -> Option<&'static str> {
        match self {
            Self::BadOmen => Some("minecraft:entity.player.apply_effect.bad_omen"),
            Self::RaidOmen => Some("minecraft:entity.player.apply_effect.raid_omen"),
            Self::TrialOmen => Some("minecraft:entity.player.apply_effect.trial_omen"),
            _ => None,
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
const SUM_NAUTILUS_BREATH: u8 = 1 << 5;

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
    /// Vanilla `MobEffectUtil.hasWaterBreathing`: prevents underwater air drain.
    #[inline]
    pub const fn water_breathing(self) -> bool {
        self.flags & (SUM_WATER_BREATH | SUM_NAUTILUS_BREATH) != 0
    }
    /// Vanilla `MobEffectUtil.shouldEffectsRefillAirsupply`: `BreathOfTheNautilus` alone stops underwater refill.
    #[inline]
    pub const fn refills_air_underwater(self) -> bool {
        (self.flags & SUM_NAUTILUS_BREATH == 0) || (self.flags & SUM_WATER_BREATH != 0)
    }
    #[inline]
    pub const fn breath_of_the_nautilus(self) -> bool {
        self.flags & SUM_NAUTILUS_BREATH != 0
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
    pub const fn invisibility(self) -> bool {
        self.invisible()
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

/// Vanilla `MobEffectInstance`, including the `hiddenEffect` stack.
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
    /// Weaker, longer-duration instance restored when this one expires (`MobEffectInstance.hiddenEffect`).
    pub hidden: Option<Box<Effect>>,
}

impl Effect {
    pub fn new(id: impl Into<String>, dur: i32, amp: i32, ambient: bool, visible: bool, show_icon: bool) -> Self {
        let id = id.into();
        let kind = EffectKind::from_id(&id);
        Self { id, kind, amp, dur, ambient, visible, show_icon, hidden: None }
    }

    /// `MobEffectInstance.tickDownDuration`: decrements this effect and any stacked `hiddenEffect`.
    fn tick_down_duration(&mut self) {
        if let Some(h) = self.hidden.as_mut() {
            h.tick_down_duration();
        }
        if self.dur > 0 {
            self.dur -= 1;
        }
    }

    /// Restores the next live `hiddenEffect` when `self.dur == 0`. Returns `true` if downgraded.
    fn downgrade_to_hidden(&mut self) -> bool {
        while let Some(mut h) = self.hidden.take() {
            if h.dur != 0 {
                let next_hidden = h.hidden.take();
                self.amp = h.amp;
                self.dur = h.dur;
                self.ambient = h.ambient;
                self.visible = h.visible;
                self.show_icon = h.show_icon;
                self.hidden = next_hidden;
                return true;
            }
            self.hidden = h.hidden.take();
        }
        false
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
    InstantHeal(i32, i32),
    InstantHarm(i32, i32),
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
    /// Active custom `minecraft:attribute_modifiers` component entries per entity: `(attr_idx, mod_id)`.
    item_attr_mods: AHashMap<i32, Vec<(usize, String)>>,
    /// Reusable buffers for `tick` (zero allocations per tick).
    expired_buf: Vec<(i32, u32, EffectKind)>,
    downgraded_buf: Vec<(i32, Effect)>,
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

    /// O(1) read of the unmodified base value of attribute `attr_idx` for `eid`.
    #[inline]
    pub fn attr_base_value(&self, eid: i32, attr_idx: usize) -> f64 {
        match self.attrs.get(&eid).and_then(|v| v.get(attr_idx)) {
            Some(inst) => inst.base,
            None => SPECS[attr_idx].default,
        }
    }

    /// Computed value of an attribute by registry name (e.g. `"minecraft:waypoint_transmit_range"`).
    pub fn attr_value_by_name(&self, eid: i32, name: &str) -> Option<f64> {
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        let idx = SPECS.iter().position(|s| s.name == short)?;
        Some(self.attr_value(eid, idx))
    }

    /// Active modifier IDs on `attr_name` for `eid` (used for `/attribute ... modifier remove|value get` tab-completion).
    pub fn attr_modifier_ids(&self, eid: i32, attr_name: &str) -> Vec<String> {
        let short = attr_name.strip_prefix("minecraft:").unwrap_or(attr_name);
        let Some(idx) = SPECS.iter().position(|s| s.name == short) else {
            return Vec::new();
        };
        self.attrs
            .get(&eid)
            .and_then(|v| v.get(idx))
            .map(|inst| inst.mods.iter().map(|m| m.id.clone()).collect())
            .unwrap_or_default()
    }

    /// Active effects slice for persistence (`playerdata`).
    #[inline]
    pub fn active_effects(&self, eid: i32) -> &[Effect] {
        self.effects.get(&eid).map_or(&[], |v| v.as_slice())
    }

    /// True if `eid` currently has a modifier with `mod_id` on attribute `attr_idx`.
    #[inline]
    pub fn has_attr_mod(&self, eid: i32, attr_idx: usize, mod_id: &str) -> bool {
        self.attrs
            .get(&eid)
            .and_then(|v| v.get(attr_idx))
            .is_some_and(|i| i.mods.iter().any(|m| m.id == mod_id))
    }

    #[inline]
    fn has_active_effects(&self) -> bool {
        !self.effects.is_empty()
    }

    fn forget_entity(&mut self, eid: i32) {
        self.effects.remove(&eid);
        self.attrs.remove(&eid);
        self.summaries.remove(&eid);
        self.item_attr_mods.remove(&eid);
    }

    #[inline]
    pub fn has_attrs(&self, eid: i32) -> bool {
        self.attrs.contains_key(&eid)
    }

    /// Fast O(1) lookup of an entity's computed attribute ONLY if it has an explicit attribute map
    /// (zero allocations; allows mob AI/physics hot paths to pay 0 cost for unmodified mobs while
    /// honoring `/attribute` & mob-effect overrides on every mob attribute).
    #[inline]
    pub fn mob_attr_override(&self, eid: i32, idx: usize) -> Option<f64> {
        let inst = self.attrs.get(&eid)?.get(idx)?;
        Some(calc(idx, inst))
    }

    /// Encodes all non-default or modified syncable attributes of `eid` into one
    /// `ClientboundUpdateAttributesPacket` (for join / respawn / entity-track bulk sync).
    pub fn all_synced_attrs_frame(&self, eid: i32) -> Option<Bytes> {
        let list = self.attrs.get(&eid)?;
        let mut entries: Vec<(u32, f64, &[Modifier])> = Vec::new();
        for (idx, inst) in list.iter().enumerate() {
            if !SPECS[idx].sync {
                continue;
            }
            if (inst.base - SPECS[idx].default).abs() > 1e-9 || !inst.mods.is_empty() {
                entries.push((attr_holder(idx), inst.base, &inst.mods));
            }
        }
        if entries.is_empty() {
            return None;
        }
        Some(out::frame_packet(C_UPDATE_ATTRIBUTES, |b| {
            b.w_varint(eid);
            b.w_varint(entries.len() as i32);
            for (h, base, mods) in entries {
                b.w_varint(h as i32);
                b.w_f64(base);
                b.w_varint(mods.len() as i32);
                for m in mods {
                    b.w_str(&m.id);
                    b.w_f64(m.amount);
                    b.w_varint(m.op as i32);
                }
            }
        }))
    }

    fn attrs_mut_seeded(&mut self, eid: i32, mob_seed: Option<&MobAttrSeed>) -> &mut Vec<AttrInst> {
        self.attrs.entry(eid).or_insert_with(|| {
            let mut list: Vec<AttrInst> = SPECS.iter().map(|s| AttrInst { base: s.default, mods: Vec::new() }).collect();
            if let Some(s) = mob_seed {
                list[ATTR_MAX_HEALTH].base = s.max_health;
                list[ATTR_MOVEMENT_SPEED].base = s.movement_speed;
                list[ATTR_ATTACK_DAMAGE].base = s.attack_damage;
                list[ATTR_ARMOR].base = s.armor;
                list[ATTR_KNOCKBACK_RES].base = s.knockback_resistance;
                list[ATTR_FOLLOW_RANGE].base = s.follow_range;
                list[ATTR_FLYING_SPEED].base = s.flying_speed;
                list[ATTR_SAFE_FALL_DISTANCE].base = s.safe_fall_distance;
                list[ATTR_TEMPT_RANGE].base = s.tempt_range;
                list[ATTR_SPAWN_REINFORCEMENTS].base = s.spawn_reinforcements;
                // Vanilla `Attributes.java`: non-player entities default waypoint ranges to 0.0.
                list[ATTR_WAYPOINT_TRANSMIT_RANGE].base = 0.0;
                list[ATTR_WAYPOINT_RECEIVE_RANGE].base = 0.0;
            }
            list
        })
    }

    fn upsert_effect(&mut self, eid: i32, new: Effect) -> (bool, bool, Effect) {
        let list = self.effects.entry(eid).or_default();
        match list.iter().position(|e| e.id == new.id) {
            Some(i) => {
                let c = update(&mut list[i], &new);
                (c, false, list[i].clone())
            }
            None => {
                list.push(new);
                (true, true, list[list.len() - 1].clone())
            }
        }
    }

    fn remove_effect_entry(&mut self, eid: i32, id: &str) -> Option<Effect> {
        let list = self.effects.get_mut(&eid)?;
        let i = list.iter().position(|e| e.id == id)?;
        let removed = list.remove(i);
        if list.is_empty() {
            self.effects.remove(&eid);
        }
        Some(removed)
    }

    fn take_all_effects(&mut self, eid: i32) -> Option<Vec<Effect>> {
        self.effects.remove(&eid)
    }

    fn advance_tick(
        &mut self,
        now_tick: i32,
        player_absorption: impl Fn(i32) -> Option<f32>,
    ) -> (Vec<(i32, u32, EffectKind)>, Vec<(i32, Effect)>, Vec<TickAction>) {
        let mut expired = std::mem::take(&mut self.expired_buf);
        let mut downgraded = std::mem::take(&mut self.downgraded_buf);
        let mut actions = std::mem::take(&mut self.action_buf);
        expired.clear();
        downgraded.clear();
        actions.clear();

        for (&eid, list) in self.effects.iter_mut() {
            let abs = player_absorption(eid);
            let is_player = abs.is_some();
            let player_abs = abs.unwrap_or(0.0);

            list.retain_mut(|e| {
                // `MobEffectInstance.tickServer`: check tick effect before decrementing duration
                let tick_count = if e.dur < 0 { now_tick } else { e.dur };
                let keep = match e.kind {
                    EffectKind::Absorption => !is_player || player_abs > 0.0,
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
                        actions.push(TickAction::InstantHeal(eid, e.amp));
                        true
                    }
                    EffectKind::InstantDamage => {
                        actions.push(TickAction::InstantHarm(eid, e.amp));
                        true
                    }
                    _ => true,
                };

                if !keep {
                    expired.push((eid, holder("minecraft:mob_effect", &e.id), e.kind));
                    return false;
                }
                if e.dur < 0 {
                    if let Some(h) = e.hidden.as_mut() {
                        h.tick_down_duration();
                    }
                    return true;
                }
                e.tick_down_duration();
                if e.dur <= 0 {
                    if e.downgrade_to_hidden() {
                        downgraded.push((eid, e.clone()));
                        true
                    } else {
                        expired.push((eid, holder("minecraft:mob_effect", &e.id), e.kind));
                        false
                    }
                } else {
                    true
                }
            });
        }
        self.effects.retain(|_, v| !v.is_empty());
        (expired, downgraded, actions)
    }

    fn recycle_tick_bufs(
        &mut self,
        mut expired: Vec<(i32, u32, EffectKind)>,
        mut downgraded: Vec<(i32, Effect)>,
        mut actions: Vec<TickAction>,
    ) {
        expired.clear();
        downgraded.clear();
        actions.clear();
        self.expired_buf = expired;
        self.downgraded_buf = downgraded;
        self.action_buf = actions;
    }

    /// Snapshots non-default attribute bases and permanent modifiers (`AttributeMap.pack`).
    pub fn snapshot_attributes(&self, eid: i32) -> Vec<crate::playerdata::AttributeData> {
        let Some(list) = self.attrs.get(&eid) else { return Vec::new() };
        let mut out = Vec::new();
        let item_mods = self.item_attr_mods.get(&eid);
        for (i, inst) in list.iter().enumerate() {
            let spec = &SPECS[i];
            let base_diff = (inst.base - spec.default).abs() > 1e-12;
            let permanent: Vec<crate::playerdata::AttrModData> = inst
                .mods
                .iter()
                .filter(|m| {
                    !is_transient_mod(&m.id)
                        && !item_mods.is_some_and(|im| im.iter().any(|(ai, mid)| *ai == i && mid == &m.id))
                })
                .map(|m| crate::playerdata::AttrModData { id: m.id.clone(), amount: m.amount, op: m.op })
                .collect();
            if base_diff || !permanent.is_empty() {
                out.push(crate::playerdata::AttributeData {
                    id: format!("minecraft:{}", spec.name),
                    base: inst.base,
                    modifiers: permanent,
                });
            }
        }
        out
    }

    /// Restores persisted player attributes (`AttributeMap.apply`).
    pub fn restore_attributes(&mut self, eid: i32, saved: &[crate::playerdata::AttributeData]) {
        if saved.is_empty() {
            return;
        }
        let attrs = self.attrs_mut_self(eid);
        for entry in saved {
            let Some(idx) = spec_index(&entry.id) else { continue };
            let spec = &SPECS[idx];
            let inst = &mut attrs[idx];
            inst.base = if entry.base.is_finite() { entry.base.clamp(spec.min, spec.max) } else { spec.default };
            for m in &entry.modifiers {
                if !inst.mods.iter().any(|ex| ex.id == m.id) {
                    inst.mods.push(Modifier { id: m.id.clone(), amount: m.amount, op: m.op.min(2) });
                }
            }
        }
    }

    fn attrs_mut_self(&mut self, eid: i32) -> &mut Vec<AttrInst> {
        self.attrs.entry(eid).or_insert_with(|| SPECS.iter().map(|s| AttrInst { base: s.default, mods: Vec::new() }).collect())
    }

    /// Sets or removes a transient attribute modifier by id and returns an updated
    /// `C_UPDATE_ATTRIBUTES` frame if the attribute changed and is syncable.
    pub fn set_transient_attr_mod(
        &mut self,
        eid: i32,
        attr_idx: usize,
        mod_id: &str,
        amount: Option<f64>,
        op: u8,
    ) -> Option<Bytes> {
        let attrs = self.attrs_mut_self(eid);
        if set_or_clear_mod(&mut attrs[attr_idx], mod_id, amount, op) {
            self.attr_frame(eid, attr_idx)
        } else {
            None
        }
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

    /// Updates equipment, enchantment, and `minecraft:attribute_modifiers` component
    /// attribute modifiers across all 6 equipment slots (head, chest, legs, feet, mainhand, offhand).
    /// Returns a 64-bit dirty mask over `SPECS` indices (`0..SPECS.len()`).
    pub fn update_equipment_mods(
        &mut self,
        eid: i32,
        armor_stacks: [&Stack; 4],
        held_stack: &Stack,
        offhand_stack: &Stack,
    ) -> u64 {
        let mut dirty_mask: u64 = 0;
        let c = crate::components::ids();

        // 1. Collect previous custom `minecraft:attribute_modifiers` entries to diff cleanly.
        let prev_custom = self.item_attr_mods.remove(&eid).unwrap_or_default();
        let mut new_custom: Vec<(usize, String, f64, u8)> = Vec::new();

        // Vanilla `EquipmentSlotGroup.test(EquipmentSlot)`
        #[inline]
        fn slot_group_matches(group: &str, eq_slot: &str) -> bool {
            let g = group.strip_prefix("minecraft:").unwrap_or(group);
            match g {
                "any" => true,
                "hand" => matches!(eq_slot, "mainhand" | "offhand"),
                "armor" => matches!(eq_slot, "head" | "chest" | "legs" | "feet"),
                "body" => eq_slot == "body",
                other => other == eq_slot,
            }
        }

        let equip_six: [(&str, &Stack); 6] = [
            ("head", armor_stacks[0]),
            ("chest", armor_stacks[1]),
            ("legs", armor_stacks[2]),
            ("feet", armor_stacks[3]),
            ("mainhand", held_stack),
            ("offhand", offhand_stack),
        ];
        let mut has_custom_override = [false; 6];
        for (si, &(eq_slot, st)) in equip_six.iter().enumerate() {
            if st.is_empty() {
                continue;
            }
            if st.is_component_removed(c.attribute_modifiers) {
                has_custom_override[si] = true;
                continue;
            }
            if let Some(tag) = st.component_nbt(c.attribute_modifiers) {
                has_custom_override[si] = true;
                let entries = match tag {
                    Tag::List(l) => Some(l.as_slice()),
                    Tag::Compound(_) => match tag.get("modifiers") {
                        Some(Tag::List(l)) => Some(l.as_slice()),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(list) = entries {
                    for entry in list {
                        let Some(attr_name) = entry.get_str("type") else { continue };
                        let Some(attr_idx) = spec_index(attr_name).or_else(|| {
                            let full = format!("minecraft:{attr_name}");
                            spec_index(&full)
                        }) else {
                            continue;
                        };
                        let slot_grp = entry.get_str("slot").unwrap_or("any");
                        if !slot_group_matches(slot_grp, eq_slot) {
                            continue;
                        }
                        let Some(mod_id) = entry.get_str("id") else { continue };
                        let amount = match entry.get("amount") {
                            Some(Tag::Double(v)) => *v,
                            Some(Tag::Float(v)) => *v as f64,
                            Some(Tag::Int(v)) => *v as f64,
                            _ => continue,
                        };
                        let op = match entry.get("operation") {
                            Some(Tag::String(s)) => match s.as_str() {
                                "add_multiplied_base" => 1,
                                "add_multiplied_total" => 2,
                                _ => 0,
                            },
                            Some(Tag::Int(n)) => (*n).clamp(0, 2) as u8,
                            Some(Tag::Byte(n)) => (*n).clamp(0, 2) as u8,
                            _ => 0,
                        };
                        new_custom.push((attr_idx, mod_id.to_string(), amount, op));
                    }
                }
            }
        }

        let slots = [
            (0usize, 5u8, "minecraft:armor.helmet", "minecraft:enchantment.fire_protection/head", "minecraft:enchantment.blast_protection/head", armor_stacks[0]),
            (1usize, 6u8, "minecraft:armor.chestplate", "minecraft:enchantment.fire_protection/chest", "minecraft:enchantment.blast_protection/chest", armor_stacks[1]),
            (2usize, 7u8, "minecraft:armor.leggings", "minecraft:enchantment.fire_protection/legs", "minecraft:enchantment.blast_protection/legs", armor_stacks[2]),
            (3usize, 8u8, "minecraft:armor.boots", "minecraft:enchantment.fire_protection/feet", "minecraft:enchantment.blast_protection/feet", armor_stacks[3]),
        ];
        let attrs = self.attrs_mut_self(eid);
        for (si, expected_slot, mod_id, fp_id, bp_id, st) in slots {
            let ic = combat_data::item(st.item);
            let worn = !st.is_empty() && !has_custom_override[si] && ic.armor_slot() == expected_slot;
            let a = if worn && ic.armor() > 0.0 { Some(ic.armor() as f64) } else { None };
            let t = if worn && ic.toughness() > 0.0 { Some(ic.toughness() as f64) } else { None };
            let k = if worn && ic.knockback_res() > 0.0 { Some(ic.knockback_res() as f64) } else { None };
            if set_or_clear_mod(&mut attrs[ATTR_ARMOR], mod_id, a, 0) { dirty_mask |= 1u64 << ATTR_ARMOR; }
            if set_or_clear_mod(&mut attrs[ATTR_ARMOR_TOUGHNESS], mod_id, t, 0) { dirty_mask |= 1u64 << ATTR_ARMOR_TOUGHNESS; }
            if set_or_clear_mod(&mut attrs[ATTR_KNOCKBACK_RES], mod_id, k, 0) { dirty_mask |= 1u64 << ATTR_KNOCKBACK_RES; }

            // Armor enchantment attribute modifiers (`Enchantments.java` `EnchantmentAttributeEffect`)
            let ench = if st.is_empty() || st.patch.is_none() {
                combat_data::StackEnchants::default()
            } else {
                combat_data::stack_enchants(st)
            };
            let fp = (ench.fire_protection() > 0).then(|| -0.15 * ench.fire_protection() as f64);
            let bp = (ench.blast_protection() > 0).then(|| 0.15 * ench.blast_protection() as f64);
            if set_or_clear_mod(&mut attrs[ATTR_BURNING_TIME], fp_id, fp, 1) { dirty_mask |= 1u64 << ATTR_BURNING_TIME; }
            if set_or_clear_mod(&mut attrs[ATTR_EXPLOSION_KNOCKBACK_RES], bp_id, bp, 0) { dirty_mask |= 1u64 << ATTR_EXPLOSION_KNOCKBACK_RES; }

            match expected_slot {
                5 => {
                    let resp = (ench.respiration() > 0).then(|| ench.respiration() as f64);
                    let aqua = (ench.aqua_affinity() > 0).then(|| 4.0 * ench.aqua_affinity() as f64);
                    if set_or_clear_mod(&mut attrs[ATTR_OXYGEN_BONUS], "minecraft:enchantment.respiration/head", resp, 0) { dirty_mask |= 1u64 << ATTR_OXYGEN_BONUS; }
                    if set_or_clear_mod(&mut attrs[ATTR_SUBMERGED_MINING_SPEED], "minecraft:enchantment.aqua_affinity/head", aqua, 2) { dirty_mask |= 1u64 << ATTR_SUBMERGED_MINING_SPEED; }
                }
                7 => {
                    let swift = (ench.swift_sneak() > 0).then(|| 0.15 * ench.swift_sneak() as f64);
                    if set_or_clear_mod(&mut attrs[ATTR_SNEAKING_SPEED], "minecraft:enchantment.swift_sneak/legs", swift, 0) { dirty_mask |= 1u64 << ATTR_SNEAKING_SPEED; }
                }
                8 => {
                    let depth = (ench.depth_strider() > 0).then(|| (0.33333334f32 as f64) * ench.depth_strider() as f64);
                    if set_or_clear_mod(&mut attrs[ATTR_WATER_MOVEMENT_EFFICIENCY], "minecraft:enchantment.depth_strider/feet", depth, 0) { dirty_mask |= 1u64 << ATTR_WATER_MOVEMENT_EFFICIENCY; }
                }
                _ => {}
            }
        }
        let hc = combat_data::item(held_stack.item);
        let dmg = if !has_custom_override[4] && hc.attack_damage_mod() != 0.0 { Some(hc.attack_damage_mod() as f64) } else { None };
        let spd = if !has_custom_override[4] && hc.attack_speed_mod() != 0.0 { Some(hc.attack_speed_mod() as f64) } else { None };
        if set_or_clear_mod(&mut attrs[ATTR_ATTACK_DAMAGE], "minecraft:base_attack_damage", dmg, 0) { dirty_mask |= 1u64 << ATTR_ATTACK_DAMAGE; }
        if set_or_clear_mod(&mut attrs[ATTR_ATTACK_SPEED], "minecraft:base_attack_speed", spd, 0) { dirty_mask |= 1u64 << ATTR_ATTACK_SPEED; }

        let held_ench = combat_data::stack_enchants(held_stack);
        let sweep = (held_ench.sweeping_edge() > 0).then(|| {
            let l = held_ench.sweeping_edge() as f64;
            l / (l + 1.0)
        });
        let eff = (held_ench.efficiency() > 0).then(|| {
            let l = held_ench.efficiency() as f64;
            l * l + 1.0
        });
        if set_or_clear_mod(&mut attrs[ATTR_SWEEPING_DAMAGE_RATIO], "minecraft:enchantment.sweeping_edge/mainhand", sweep, 0) { dirty_mask |= 1u64 << ATTR_SWEEPING_DAMAGE_RATIO; }
        if set_or_clear_mod(&mut attrs[ATTR_MINING_EFFICIENCY], "minecraft:enchantment.efficiency/mainhand", eff, 0) { dirty_mask |= 1u64 << ATTR_MINING_EFFICIENCY; }

        // 2. Remove stale custom item modifiers not in `new_custom`.
        for (old_idx, old_id) in prev_custom {
            if !new_custom.iter().any(|(ni, nid, _, _)| *ni == old_idx && nid == &old_id) {
                if set_or_clear_mod(&mut attrs[old_idx], &old_id, None, 0) {
                    dirty_mask |= 1u64 << old_idx;
                }
            }
        }
        // 3. Apply active custom item modifiers and store tracking list.
        if !new_custom.is_empty() {
            let mut tracked = Vec::with_capacity(new_custom.len());
            for (attr_idx, mod_id, amount, op) in new_custom {
                if set_or_clear_mod(&mut attrs[attr_idx], &mod_id, Some(amount), op) {
                    dirty_mask |= 1u64 << attr_idx;
                }
                tracked.push((attr_idx, mod_id));
            }
            self.item_attr_mods.insert(eid, tracked);
        }

        dirty_mask
    }

    /// Sets or removes a transient attribute modifier (e.g. `minecraft:powder_snow`).
    #[inline]
    pub fn set_transient_mod(&mut self, eid: i32, attr_idx: usize, mod_id: &str, amount: Option<f64>, op: u8) -> bool {
        set_or_clear_mod(&mut self.attrs_mut_self(eid)[attr_idx], mod_id, amount, op)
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
                    EffectKind::WaterBreathing | EffectKind::ConduitPower => {
                        sum.flags |= SUM_WATER_BREATH;
                    }
                    EffectKind::BreathOfTheNautilus => sum.flags |= SUM_NAUTILUS_BREATH,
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
    // Mob attributes (`Attributes.java`)
    Spec { name: "flying_speed", default: 0.4, min: 0.0, max: 1024.0, sync: true },
    Spec { name: "follow_range", default: 32.0, min: 0.0, max: 2048.0, sync: false },
    Spec { name: "spawn_reinforcements", default: 0.0, min: 0.0, max: 1.0, sync: false },
    Spec { name: "tempt_range", default: 10.0, min: 0.0, max: 2048.0, sync: false },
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
    g.cs.effect.forget_entity(eid);
    super::experience::forget(g, eid);
}

/// Vanilla `LivingEntity.tickEffects` + `MobEffectInstance.tickServer`:
/// runs periodic/instant effect ticks, decrements durations (including stacked
/// `hiddenEffect`), restores hidden effects on expiry, and removes expired effects.
pub fn tick(g: &mut Game) {
    if !g.cs.effect.has_active_effects() {
        return;
    }
    let now_tick = g.tick as i32;
    let by_eid = &g.by_eid;
    let players = &g.players;
    let (expired, mut downgraded, actions) = g.cs.effect.advance_tick(now_tick, |eid| {
        by_eid.get(&eid).map(|&s| {
            players.get(s).and_then(|o| o.as_ref()).map_or(0.0, |p| p.absorption)
        })
    });

    // Apply collected tick actions (players & non-player mobs)
    for &act in &actions {
        match act {
            TickAction::Heal(eid, amount) => heal_living(g, eid, amount),
            TickAction::Poison(eid) => {
                if let Some(&slot) = g.by_eid.get(&eid) {
                    if g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| !p.dead && p.health > 1.0) {
                        crate::game::interact::damage(g, slot, 1.0, "magic");
                    }
                } else if !is_inverted_healing_and_harm(g, eid) {
                    hurt_mob_effect(g, eid, 1.0, "magic", true);
                }
            }
            TickAction::Wither(eid) => {
                if let Some(&slot) = g.by_eid.get(&eid) {
                    crate::game::interact::damage(g, slot, 1.0, "wither");
                } else {
                    hurt_mob_effect(g, eid, 1.0, "wither", false);
                }
            }
            TickAction::InstantHeal(eid, amp) => apply_instant_effect(g, eid, EffectKind::InstantHealth, amp),
            TickAction::InstantHarm(eid, amp) => apply_instant_effect(g, eid, EffectKind::InstantDamage, amp),
            TickAction::Exhaust(eid, amt) => {
                if let Some(&slot) = g.by_eid.get(&eid) {
                    crate::game::survival::exhaust(g, slot, amt);
                }
            }
            TickAction::Saturate(eid, levels) => {
                if let Some(&slot) = g.by_eid.get(&eid) {
                    crate::game::survival::feed_player(g, slot, levels, 1.0);
                }
            }
        }
    }

    // Finalize downgraded effects (`MobEffectInstance.downgradeToHiddenEffect`)
    for (eid, restored) in downgraded.drain(..) {
        let f = effect_pkt(eid, holder("minecraft:mob_effect", &restored.id), &restored);
        to_viewers(g, eid, f);
        if let Some(attr_idx) = g.cs.effect.apply_effect_mod(eid, restored.kind, restored.amp) {
            sync_attr(g, eid, attr_idx);
            on_attribute_updated(g, eid, attr_idx);
        }
        g.cs.effect.rebuild_summary(eid);
    }

    // Finalize expired effects (remove packet, attribute modifiers, summary & flags)
    for &(eid, hid, kind) in &expired {
        let f = remove_pkt(eid, hid);
        to_viewers(g, eid, f);
        if let Some(attr_idx) = g.cs.effect.remove_effect_mod(eid, kind) {
            sync_attr(g, eid, attr_idx);
            on_attribute_updated(g, eid, attr_idx);
        }
        let sum = g.cs.effect.rebuild_summary(eid);
        if let Some(&slot) = g.by_eid.get(&eid) {
            let mut meta_dirty = false;
            if let Some(p) = g.player(slot) {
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

    g.cs.effect.recycle_tick_bufs(expired, downgraded, actions);
}

/// True if `eid` is in `#minecraft:inverted_healing_and_harm` (undead mobs in 26.3).
fn is_inverted_healing_and_harm(g: &Game, eid: i32) -> bool {
    if g.by_eid.contains_key(&eid) {
        return false;
    }
    g.entities
        .get(eid)
        .is_some_and(|e| combat_data::entity_vuln(e.ty) & combat_data::VULN_SMITE != 0)
}

fn heal_living(g: &mut Game, eid: i32, amount: f32) {
    if amount <= 0.0 {
        return;
    }
    if let Some(&slot) = g.by_eid.get(&eid) {
        let max_hp = g.cs.effect.attr_value(eid, ATTR_MAX_HEALTH) as f32;
        if let Some(p) = g.player(slot) {
            if !p.dead && p.health > 0.0 && p.health < max_hp {
                p.health = (p.health + amount).min(max_hp);
                let (h, f, s) = (p.health, p.food, p.saturation);
                p.send(out::set_health(h, f, s));
            }
        }
    } else if let Some(idx) = g.entities.slot_of(eid) {
        let mut healed_hp = None;
        if let crate::game::entity::Kind::Mob(m) = &mut g.entities.list[idx].kind {
            if !m.dead && m.health > 0.0 && m.health < m.max_health {
                m.health = (m.health + amount).min(m.max_health);
                healed_hp = Some(m.health);
            }
        }
        if let Some(hp) = healed_hp {
            g.entities.extra.push((eid, out::frame(out::Meta::new(eid).float(9, hp).finish())));
        }
    }
}

fn hurt_living_magic(g: &mut Game, eid: i32, amount: f32) {
    if let Some(&slot) = g.by_eid.get(&eid) {
        crate::game::interact::damage(g, slot, amount, "magic");
    } else {
        hurt_mob_effect(g, eid, amount, "magic", false);
    }
}

fn hurt_mob_effect(g: &mut Game, eid: i32, amount: f32, cause: &'static str, non_lethal: bool) {
    let tick_now = g.tick;
    let inv = g.ent_meta.get(&eid).is_some_and(|m| m.invulnerable);
    let Some(idx) = g.entities.slot_of(eid) else { return };
    let Some(res) = g.entities.list.get_mut(idx).and_then(|e| {
        if e.removed {
            return None;
        }
        let pos = e.pos;
        let mut vel = e.vel;
        let on_g = e.on_ground;
        let crate::game::entity::Kind::Mob(m) = &mut e.kind else { return None };
        if non_lethal && m.health <= 1.0 {
            return None;
        }
        let dmg = if non_lethal { amount.min((m.health - 1.0).max(0.0)) } else { amount };
        if dmg <= 0.0 {
            return None;
        }
        let r = crate::game::entity::ai::hurt_mob(m, pos, &mut vel, on_g, inv, dmg, cause, None, None, tick_now);
        e.vel = vel;
        Some((r.applied, r.took_full, r.died, m.health.max(0.0)))
    }) else {
        return;
    };
    let (applied, took_full, died, hp) = res;
    if applied && took_full {
        g.entities.extra.push((eid, out::frame(out::Meta::new(eid).float(9, hp).finish())));
        crate::game::interact::broadcast_entity_damage(g, eid, cause, None);
    }
    if died {
        g.entities.extra.push((eid, out::frame(out::entity_event(eid, 3))));
    }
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

/// Re-sends all active mob effects and non-default synced attributes to player `slot`
/// (used after join, `C_RESPAWN` dimension transitions, and death respawn).
pub fn resend_active(g: &mut Game, slot: usize) {
    let Some(eid) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.eid) else { return };
    let mut frames: Vec<Bytes> = g
        .cs
        .effect
        .active_effects(eid)
        .iter()
        .map(|e| effect_pkt(eid, holder("minecraft:mob_effect", &e.id), e))
        .collect();
    if let Some(attr_f) = g.cs.effect.all_synced_attrs_frame(eid) {
        frames.push(attr_f);
    }
    if let Some(p) = g.player(slot) {
        p.out.extend(frames);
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

/// `MobEffectInstance.update` with `hiddenEffect` stack. True when visible state changed.
fn update(old: &mut Effect, new: &Effect) -> bool {
    let mut changed = false;
    if new.amp > old.amp {
        if shorter(new.dur, old.dur) {
            let prev = old.clone();
            old.hidden = Some(Box::new(prev));
        }
        old.amp = new.amp;
        old.dur = new.dur;
        changed = true;
    } else if shorter(old.dur, new.dur) {
        if new.amp == old.amp {
            old.dur = new.dur;
            changed = true;
        } else if let Some(h) = old.hidden.as_mut() {
            update(h, new);
        } else {
            old.hidden = Some(Box::new(new.clone()));
        }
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

/// Vanilla `ElderGuardian.customServerAiStep` + `MobEffectUtil.addEffectToPlayersAround`:
/// applies Mining Fatigue III (6000 ticks, amp 2) to survival/adventure players within 50 blocks
/// who lack it, have amp < 2, or have <= 1199 ticks remaining, and sends `GUARDIAN_ELDER_EFFECT` (10).
pub fn apply_elder_guardian_effect(g: &mut Game, dim: rine_world::DimensionId, pos: [f64; 3], silent: bool) {
    let count = g.players.len();
    for slot in 0..count {
        let Some(peid) = g.players[slot].as_ref().and_then(|p| {
            if p.dead || (p.gamemode != 0 && p.gamemode != 2) || p.dim != dim {
                return None;
            }
            let dx = p.pos[0] - pos[0];
            let dy = p.pos[1] - pos[1];
            let dz = p.pos[2] - pos[2];
            if dx * dx + dy * dy + dz * dz >= 2500.0 {
                return None;
            }
            let needs = match g.cs.effect.active_effects(p.eid).iter().find(|e| e.kind == EffectKind::MiningFatigue) {
                None => true,
                Some(cur) => cur.amp < 2 || (cur.dur >= 0 && cur.dur <= 1199),
            };
            needs.then_some(p.eid)
        }) else {
            continue;
        };
        add_effect(g, peid, Effect::new("minecraft:mining_fatigue", 6000, 2, false, true, true));
        if let Some(p) = g.player(slot) {
            p.send(out::game_event(10, if silent { 0.0 } else { 1.0 }));
        }
    }
}

/// `HealOrHarmMobEffect.applyEffectTick`: Java wrapping shift `4 << amp` / `6 << amp`, inverted for undead.
fn apply_instant_effect(g: &mut Game, eid: i32, kind: EffectKind, amp: i32) {
    let is_harm = kind == EffectKind::InstantDamage;
    if is_harm == is_inverted_healing_and_harm(g, eid) {
        let amt = 4i32.wrapping_shl(amp as u32).max(0) as f32;
        heal_living(g, eid, amt);
    } else {
        let amt = 6i32.wrapping_shl(amp as u32).max(0) as f32;
        hurt_living_magic(g, eid, amt);
    }
}

/// `LivingEntity.addEffect` for any living entity (player or mob). False when nothing changed.
pub fn add_effect(g: &mut Game, eid: i32, mut new: Effect) -> bool {
    if matches!(new.kind, EffectKind::InstantHealth | EffectKind::InstantDamage) {
        apply_instant_effect(g, eid, new.kind, new.amp);
        if new.dur <= 1 {
            return true;
        }
        new.dur -= 1;
    }
    let (changed, is_new, stored) = g.cs.effect.upsert_effect(eid, new);
    if is_new {
        if let Some(snd) = stored
            .kind
            .added_sound()
            .or_else(|| crate::game::survival::anticheat::mechanics::effect_apply_sound(&stored.id))
        {
            if let Some(&slot) = g.by_eid.get(&eid) {
                if let Some((dim, pos)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.dim, p.pos)) {
                    crate::game::track::sound_near_dim(g, dim, snd, 7, pos, 1.0, 1.0, None);
                }
            } else if let Some((dim, pos)) = g.entities.get(eid).map(|e| (e.dim, e.pos)) {
                crate::game::track::sound_near_dim(g, dim, snd, 7, pos, 1.0, 1.0, None);
            }
        }
    }
    if changed {
        let f = effect_pkt(eid, holder("minecraft:mob_effect", &stored.id), &stored);
        to_viewers(g, eid, f);
        if let Some(attr_idx) = g.cs.effect.apply_effect_mod(eid, stored.kind, stored.amp) {
            sync_attr(g, eid, attr_idx);
            on_attribute_updated(g, eid, attr_idx);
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
            let mut eff_mask = 0u64;
            let mut active_list: Vec<(u16, i32, i32)> = Vec::new();
            for ef in g.cs.effect.active_effects(eid) {
                let id = holder("minecraft:mob_effect", &ef.id);
                if id < 64 { eff_mask |= 1u64 << id; }
                active_list.push((id as u16, ef.amp, ef.dur));
            }
            g.check_effects_changed_ctx_advancements(slot, eff_mask, &active_list, None);
        }
    }
    changed
}

/// Remove one effect; sends the removal to the viewers.
pub fn remove_one(g: &mut Game, eid: i32, id: &str) -> bool {
    let Some(removed) = g.cs.effect.remove_effect_entry(eid, id) else { return false };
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
    let Some(list) = g.cs.effect.take_all_effects(eid) else { return false };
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
            if inst.mods.is_empty() {
                return false;
            }
            let before = inst.mods.len();
            inst.mods.retain(|m| m.id != mod_id);
            inst.mods.len() != before
        }
    }
}

/// Living entities: players and alive mobs (`LivingEntity`).
fn living(g: &Game, eid: i32) -> bool {
    if g.by_eid.contains_key(&eid) {
        return true;
    }
    g.entities.get(eid).is_some_and(|e| {
        !e.removed && matches!(e.kind, crate::game::entity::Kind::Mob(ref m) if !m.dead)
    })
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
        let e = Effect::new(id.clone(), duration, amp, false, particles, particles);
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

/// Transient modifiers managed dynamically by equipment/effects/sprinting (not persisted in `attributes`).
#[inline]
fn is_transient_mod(id: &str) -> bool {
    id.starts_with("minecraft:effect.")
        || id.starts_with("minecraft:armor.")
        || id.starts_with("minecraft:enchantment.")
        || id == "minecraft:base_attack_damage"
        || id == "minecraft:base_attack_speed"
        || id == "minecraft:sprinting"
}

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

struct MobAttrSeed {
    max_health: f64,
    movement_speed: f64,
    attack_damage: f64,
    armor: f64,
    knockback_resistance: f64,
    follow_range: f64,
    flying_speed: f64,
    safe_fall_distance: f64,
    tempt_range: f64,
    spawn_reinforcements: f64,
}

/// Attribute instances of an entity, created at defaults (seeding all mob profile attributes).
fn attrs_mut(g: &mut Game, eid: i32) -> &mut Vec<AttrInst> {
    let mob_seed = if !g.cs.effect.has_attrs(eid) {
        g.entities.get(eid).and_then(|e| match &e.kind {
            crate::game::entity::Kind::Mob(m) => {
                let p = crate::game::entity::ai::mobs::profile(e.ty);
                let spawn_reinf = m.behavior.zombie_reinforcement_chance() as f64;
                Some(MobAttrSeed {
                    max_health: m.max_health as f64,
                    movement_speed: p.movement_speed as f64,
                    attack_damage: p.attack_damage as f64,
                    armor: p.armor as f64,
                    knockback_resistance: p.knockback_resistance as f64,
                    follow_range: p.follow_range as f64,
                    flying_speed: p.flying_speed as f64,
                    safe_fall_distance: p.safe_fall_dist as f64,
                    tempt_range: 10.0,
                    spawn_reinforcements: spawn_reinf,
                })
            }
            _ => None,
        })
    } else {
        None
    };
    g.cs.effect.attrs_mut_seeded(eid, mob_seed.as_ref())
}

/// Vanilla `LivingEntity.onAttributeUpdated`: clamps `health`/`absorption` when
/// `max_health` or `max_absorption` decreases and syncs the updated value to clients.
fn on_attribute_updated(g: &mut Game, eid: i32, idx: usize) {
    match idx {
        ATTR_MAX_HEALTH => {
            let max_hp = g.cs.effect.attr_value(eid, ATTR_MAX_HEALTH) as f32;
            if let Some(&slot) = g.by_eid.get(&eid) {
                if let Some(p) = g.player(slot) {
                    if p.health > max_hp {
                        p.health = max_hp;
                        let (h, f, s) = (p.health, p.food, p.saturation);
                        p.send(out::set_health(h, f, s));
                    }
                }
            } else if let Some(idx) = g.entities.slot_of(eid) {
                let mut clamped_hp = None;
                if let crate::game::entity::Kind::Mob(m) = &mut g.entities.list[idx].kind {
                    m.max_health = max_hp;
                    if m.health > max_hp {
                        m.health = max_hp;
                        clamped_hp = Some(m.health.max(0.0));
                    }
                }
                if let Some(hp) = clamped_hp {
                    g.entities.extra.push((eid, out::frame(out::Meta::new(eid).float(9, hp).finish())));
                }
            }
        }
        ATTR_MAX_ABSORPTION => {
            let max_abs = g.cs.effect.attr_value(eid, ATTR_MAX_ABSORPTION) as f32;
            if let Some(&slot) = g.by_eid.get(&eid) {
                let mut changed = false;
                if let Some(p) = g.player(slot) {
                    if p.absorption > max_abs {
                        p.absorption = max_abs;
                        changed = true;
                    }
                }
                if changed {
                    crate::game::track::flags_changed(g, slot);
                }
            }
        }
        ATTR_SCALE
        | ATTR_MOVEMENT_SPEED
        | ATTR_FLYING_SPEED
        | ATTR_FOLLOW_RANGE
        | ATTR_ATTACK_DAMAGE
        | ATTR_ATTACK_KNOCKBACK
        | ATTR_ARMOR
        | ATTR_ARMOR_TOUGHNESS
        | ATTR_KNOCKBACK_RES
        | ATTR_SAFE_FALL_DISTANCE
        | ATTR_FALL_DAMAGE_MULT
        | ATTR_BURNING_TIME
        | ATTR_GRAVITY
        | ATTR_STEP_HEIGHT
        | ATTR_JUMP_STRENGTH
        | ATTR_TEMPT_RANGE
        | ATTR_WATER_MOVEMENT_EFFICIENCY
        | ATTR_MOVEMENT_EFFICIENCY
        | ATTR_BOUNCINESS
        | ATTR_AIR_DRAG_MODIFIER
        | ATTR_FRICTION_MODIFIER
        | ATTR_SPAWN_REINFORCEMENTS => {
            let val = g.cs.effect.attr_value(eid, idx);
            if let Some(slot_idx) = g.entities.slot_of(eid) {
                if let crate::game::entity::Kind::Mob(m) = &mut g.entities.list[slot_idx].kind {
                    let ov = m.attr_overrides_mut();
                    match idx {
                        ATTR_SCALE => ov.scale = (val as f32).clamp(0.0625, 16.0),
                        ATTR_MOVEMENT_SPEED => ov.movement_speed = Some(val as f32),
                        ATTR_FLYING_SPEED => ov.flying_speed = Some(val as f32),
                        ATTR_FOLLOW_RANGE => ov.follow_range = Some(val as f32),
                        ATTR_ATTACK_DAMAGE => ov.attack_damage = Some(val as f32),
                        ATTR_ATTACK_KNOCKBACK => ov.attack_knockback = val as f32,
                        ATTR_ARMOR => ov.armor = Some(val as f32),
                        ATTR_ARMOR_TOUGHNESS => ov.armor_toughness = val as f32,
                        ATTR_KNOCKBACK_RES => ov.knockback_resistance = Some(val as f32),
                        ATTR_SAFE_FALL_DISTANCE => ov.safe_fall_distance = Some(val as f32),
                        ATTR_FALL_DAMAGE_MULT => ov.fall_damage_multiplier = val as f32,
                        ATTR_BURNING_TIME => ov.burning_time = val as f32,
                        ATTR_GRAVITY => ov.gravity = val,
                        ATTR_STEP_HEIGHT => ov.step_height = Some(val as f32),
                        ATTR_JUMP_STRENGTH => ov.jump_strength = val,
                        ATTR_TEMPT_RANGE => ov.tempt_range = Some(val as f32),
                        ATTR_WATER_MOVEMENT_EFFICIENCY => ov.water_movement_efficiency = val as f32,
                        ATTR_MOVEMENT_EFFICIENCY => ov.movement_efficiency = val as f32,
                        ATTR_BOUNCINESS => ov.bounciness = val as f32,
                        ATTR_AIR_DRAG_MODIFIER => ov.air_drag_modifier = val as f32,
                        ATTR_FRICTION_MODIFIER => ov.friction_modifier = val as f32,
                        ATTR_SPAWN_REINFORCEMENTS => {
                            ov.spawn_reinforcements = Some(val as f32);
                            m.behavior.set_zombie_reinforcement_chance(val as f32);
                        }
                        _ => {}
                    }
                }
            }
        }
        _ => {}
    }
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
pub(crate) fn sync_attr(g: &mut Game, eid: i32, idx: usize) {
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

/// Vanilla `LivingEntity.setSprinting`: toggles the transient `minecraft:sprinting`
/// modifier (`+0.3`, `ADD_MULTIPLIED_TOTAL` = op `2`) on `ATTR_MOVEMENT_SPEED`.
pub fn set_sprinting_mod(g: &mut Game, slot: usize, sprinting: bool) {
    let Some(eid) = g.players.get(slot).and_then(|p| p.as_ref()).map(|p| p.eid) else { return };
    let amt = if sprinting { Some(0.3) } else { None };
    if g.cs.effect.set_transient_mod(eid, ATTR_MOVEMENT_SPEED, "minecraft:sprinting", amt, 2) {
        sync_attr(g, eid, ATTR_MOVEMENT_SPEED);
    }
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
        on_attribute_updated(x.g, eid, idx);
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
        on_attribute_updated(x.g, eid, idx);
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
    on_attribute_updated(x.g, eid, idx);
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
    on_attribute_updated(x.g, eid, idx);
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
#[path = "effect_tests.rs"]
mod tests;
