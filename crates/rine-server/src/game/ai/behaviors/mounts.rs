//! Vanilla 26.3 per-species state machines for rideable mount mobs:
//! `camel`, `camel_husk`, `horse`, `donkey`, `mule`, `skeleton_horse`, `zombie_horse`,
//! `llama`, `trader_llama`, `strider`.

use super::{
    BehaviorTickCtx, BehaviorTickOut, HurtBehaviorCtx, HurtBehaviorOut, MobQuery, POSE_SITTING,
    POSE_STANDING,
};
use crate::game::entity::ai::mobs::{next_f32, next_f64, next_int};
use crate::game::entity::ai::path_type::{table, BlockLookup, PT_LAVA};
use crate::game::entity::ai::sense::dist_sq;
use crate::out;

// ---- Camel & CamelHusk (`Camel.java`, `CamelHusk.java`) ----

pub const CAMEL_DASH_COOLDOWN: i32 = 55;
const CAMEL_SIT_TRANSITION_TICKS: i64 = 40;
const CAMEL_STAND_TRANSITION_TICKS: i64 = 52;

#[derive(Clone, Debug)]
pub(super) struct CamelBehavior {
    is_husk: bool,
    dashing: bool,
    dash_cooldown: i32,
    sitting: bool,
    saddled: bool,
    last_pose_change_tick: i64,
    idle_pose_timer: i32,
    pose: u8,
}

impl CamelBehavior {
    pub(super) fn new(is_husk: bool, rng: &mut u64) -> Self {
        Self {
            is_husk,
            dashing: false,
            dash_cooldown: 0,
            sitting: false,
            saddled: false,
            last_pose_change_tick: -100,
            idle_pose_timer: 200 + next_int(rng, 400),
            pose: POSE_STANDING,
        }
    }

    #[inline]
    pub(super) fn is_sitting(&self) -> bool {
        self.sitting
    }

    #[inline]
    pub(super) fn is_dashing(&self) -> bool {
        self.dashing
    }

    #[inline]
    pub(super) fn dash_cooldown(&self) -> i32 {
        self.dash_cooldown
    }

    #[inline]
    pub(super) fn is_husk(&self) -> bool {
        self.is_husk
    }

    #[inline]
    pub(super) fn is_saddled(&self) -> bool {
        self.saddled
    }

    #[inline]
    pub(super) fn set_saddled(&mut self, v: bool) {
        self.saddled = v;
    }

    #[inline]
    pub(super) fn last_pose_change_tick(&self) -> i64 {
        self.last_pose_change_tick
    }

    #[inline]
    pub(super) fn set_last_pose_change_tick(&mut self, t: i64) {
        self.last_pose_change_tick = t;
    }

    #[inline]
    pub(super) fn is_refusing_to_move(&self, tick: u64) -> bool {
        let elapsed = (tick as i64).saturating_sub(self.last_pose_change_tick);
        self.sitting || elapsed < CAMEL_STAND_TRANSITION_TICKS
    }

    pub(super) fn sit_down(&mut self, tick: u64) -> &'static str {
        if !self.sitting {
            self.sitting = true;
            self.pose = POSE_SITTING;
            self.last_pose_change_tick = tick as i64;
        }
        if self.is_husk { "minecraft:entity.camel_husk.sit" } else { "minecraft:entity.camel.sit" }
    }

    pub(super) fn stand_up(&mut self, tick: u64) -> &'static str {
        if self.sitting {
            self.sitting = false;
            self.pose = POSE_STANDING;
            self.last_pose_change_tick = tick as i64;
        }
        if self.is_husk { "minecraft:entity.camel_husk.stand" } else { "minecraft:entity.camel.stand" }
    }

    pub(super) fn trigger_dash(
        &mut self,
        power: f32,
        yaw_deg: f32,
        move_speed: f64,
        on_ground: bool,
        vel: &mut [f64; 3],
    ) -> Option<&'static str> {
        if self.dash_cooldown > 0 || self.sitting || !on_ground {
            return None;
        }
        let p = power.clamp(0.0, 1.0) as f64;
        let rad = (yaw_deg as f64).to_radians();
        let horiz = 22.2222 * p * move_speed;
        vel[0] += -rad.sin() * horiz;
        vel[1] += 1.4285 * p * 0.35;
        vel[2] += rad.cos() * horiz;
        self.dashing = true;
        self.dash_cooldown = CAMEL_DASH_COOLDOWN;
        Some(if self.is_husk { "minecraft:entity.camel_husk.dash" } else { "minecraft:entity.camel.dash" })
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if self.dash_cooldown > 0 {
            self.dash_cooldown -= 1;
            if self.dash_cooldown == 0 {
                let s = if self.is_husk { "minecraft:entity.camel_husk.dash_ready" } else { "minecraft:entity.camel.dash_ready" };
                out.sound = Some((s, 6, 1.0, 1.0));
            }
        }
        if self.dashing && *ctx.on_ground && self.dash_cooldown <= CAMEL_DASH_COOLDOWN - 5 {
            self.dashing = false;
        }
        if ctx.no_ai {
            return out;
        }
        if *ctx.health < ctx.max_health && next_int(ctx.rng, 900) == 0 {
            *ctx.health = (*ctx.health + 1.0).min(ctx.max_health);
        }
        if self.sitting && (ctx.in_water || ctx.hurt_time > 0) {
            let snd = self.stand_up(ctx.tick);
            self.last_pose_change_tick = (ctx.tick as i64) - CAMEL_STAND_TRANSITION_TICKS;
            out.sound = Some((snd, 6, 1.0, 1.0));
        } else if !ctx.in_water && *ctx.on_ground {
            self.idle_pose_timer -= 1;
            if self.idle_pose_timer <= 0 {
                let elapsed = (ctx.tick as i64).saturating_sub(self.last_pose_change_tick);
                if self.sitting && elapsed >= CAMEL_SIT_TRANSITION_TICKS + 40 {
                    out.sound = Some((self.stand_up(ctx.tick), 6, 1.0, 1.0));
                    self.idle_pose_timer = 240 + next_int(ctx.rng, 400);
                } else if !self.sitting && elapsed >= CAMEL_STAND_TRANSITION_TICKS + 80 {
                    out.sound = Some((self.sit_down(ctx.tick), 6, 1.0, 1.0));
                    self.idle_pose_timer = 160 + next_int(ctx.rng, 320);
                } else {
                    self.idle_pose_timer = 40;
                }
            }
        }
        if self.is_refusing_to_move(ctx.tick) {
            ctx.nav.stop();
            ctx.vel[0] *= 0.2;
            ctx.vel[2] *= 0.2;
            out.skip_goals = true;
        }
        out
    }

    pub(super) fn on_hurt(&mut self) -> HurtBehaviorOut {
        if self.sitting {
            self.sitting = false;
            self.pose = POSE_STANDING;
            self.last_pose_change_tick = -100;
        }
        HurtBehaviorOut::default()
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.dashing as u64)
            | ((self.pose as u64) << 1)
            | ((self.saddled as u64) << 6)
            ^ (self.last_pose_change_tick as u64).rotate_left(19)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let mut wrote = false;
        if !only_non_default || self.pose != POSE_STANDING {
            b = b.pose(6, i32::from(self.pose));
            wrote = true;
        }
        if !only_non_default || self.dashing {
            b = b.boolean(19, self.dashing); // Camel.DASH
            wrote = true;
        }
        if !only_non_default || self.last_pose_change_tick != 0 {
            b = b.varlong(20, self.last_pose_change_tick); // Camel.LAST_POSE_CHANGE_TICK
            wrote = true;
        }
        (b, wrote)
    }
}

// ---- Equines (`AbstractHorse`, `Horse`, `Donkey`, `Mule`, `SkeletonHorse`, `ZombieHorse`) ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EquineKind {
    Horse,
    Donkey,
    Mule,
    SkeletonHorse,
    ZombieHorse,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct EquineFeedResult {
    pub accepted: bool,
    pub heal: f32,
    pub age_up_secs: i32,
    pub temper_delta: i32,
    pub triggers_love: bool,
}

#[derive(Clone, Debug)]
pub(super) struct EquineBehavior {
    kind: EquineKind,
    temper: i32,
    max_temper: i32,
    has_chest: bool,
    saddled: bool,
    has_body_armor: bool,
    eating_grass: bool,
    eating_counter: i32,
    stand_counter: i32,
    mouth_counter: i32,
    bred: bool,
    max_health_attr: f32,
    speed_attr: f64,
    jump_strength: f64,
}

impl EquineBehavior {
    pub(super) fn new(kind: EquineKind, rng: &mut u64) -> Self {
        let (max_health_attr, speed_attr, jump_strength) = match kind {
            EquineKind::Horse => (
                generate_horse_max_health(rng),
                generate_horse_speed(rng),
                generate_horse_jump_strength(rng),
            ),
            EquineKind::Donkey | EquineKind::Mule => (generate_horse_max_health(rng), 0.175, 0.5),
            EquineKind::SkeletonHorse => (15.0, 0.2, generate_horse_jump_strength(rng)),
            EquineKind::ZombieHorse => (
                25.0,
                (0.45 + (next_f64(rng) + next_f64(rng) + next_f64(rng)) * 0.2) * 0.25,
                0.5 + (next_f64(rng) + next_f64(rng) + next_f64(rng)) * 0.1,
            ),
        };
        Self {
            kind,
            temper: 0,
            max_temper: 100,
            has_chest: false,
            saddled: false,
            has_body_armor: false,
            eating_grass: false,
            eating_counter: 0,
            stand_counter: 0,
            mouth_counter: 0,
            bred: false,
            max_health_attr,
            speed_attr,
            jump_strength,
        }
    }

    #[inline]
    pub(super) fn has_chest(&self) -> bool {
        self.has_chest
    }

    #[inline]
    pub(super) fn set_chest(&mut self, v: bool) {
        if matches!(self.kind, EquineKind::Donkey | EquineKind::Mule) {
            self.has_chest = v;
        }
    }

    #[inline]
    pub(super) fn is_saddled(&self) -> bool {
        self.saddled
    }

    #[inline]
    pub(super) fn set_saddled(&mut self, v: bool) {
        self.saddled = v;
    }

    #[inline]
    pub(super) fn has_body_armor(&self) -> bool {
        self.has_body_armor
    }

    #[inline]
    pub(super) fn set_body_armor(&mut self, v: bool) {
        self.has_body_armor = v;
    }

    #[inline]
    pub(super) fn temper(&self) -> i32 {
        self.temper
    }

    #[inline]
    pub(super) fn set_temper(&mut self, t: i32) {
        self.temper = t.clamp(0, self.max_temper);
    }

    #[inline]
    pub(super) fn attributes(&self) -> (f32, f64, f64) {
        (self.max_health_attr, self.speed_attr, self.jump_strength)
    }

    #[inline]
    pub(super) fn set_attributes(&mut self, max_hp: f32, speed: f64, jump: f64) {
        self.max_health_attr = max_hp.clamp(15.0, 30.0);
        self.speed_attr = speed.clamp(0.1125, 0.3375);
        self.jump_strength = jump.clamp(0.4, 1.0);
    }

    pub(super) fn modify_temper(&mut self, amount: i32) -> i32 {
        self.temper = (self.temper + amount).clamp(0, self.max_temper);
        self.temper
    }

    pub(super) fn try_tame_ride(&mut self, rng: &mut u64) -> bool {
        if next_int(rng, self.max_temper.max(1)) < self.temper {
            true
        } else {
            self.modify_temper(5);
            self.stand_counter = 20;
            false
        }
    }

    pub fn evaluate_food(item_name: &str) -> EquineFeedResult {
        match item_name {
            "wheat" => EquineFeedResult { accepted: true, heal: 2.0, age_up_secs: 20, temper_delta: 3, triggers_love: false },
            "sugar" => EquineFeedResult { accepted: true, heal: 1.0, age_up_secs: 30, temper_delta: 3, triggers_love: false },
            "hay_block" => EquineFeedResult { accepted: true, heal: 20.0, age_up_secs: 180, temper_delta: 0, triggers_love: false },
            "apple" => EquineFeedResult { accepted: true, heal: 3.0, age_up_secs: 60, temper_delta: 3, triggers_love: false },
            "red_mushroom" => EquineFeedResult { accepted: true, heal: 3.0, age_up_secs: 0, temper_delta: 3, triggers_love: false },
            "carrot" => EquineFeedResult { accepted: true, heal: 3.0, age_up_secs: 60, temper_delta: 3, triggers_love: false },
            "golden_carrot" => EquineFeedResult { accepted: true, heal: 4.0, age_up_secs: 60, temper_delta: 5, triggers_love: true },
            "golden_apple" | "enchanted_golden_apple" => {
                EquineFeedResult { accepted: true, heal: 10.0, age_up_secs: 240, temper_delta: 10, triggers_love: true }
            }
            _ => EquineFeedResult::default(),
        }
    }

    pub fn breed_offspring_name(a: EquineKind, b: EquineKind) -> Option<&'static str> {
        match (a, b) {
            (EquineKind::Horse, EquineKind::Horse) => Some("horse"),
            (EquineKind::Donkey, EquineKind::Donkey) => Some("donkey"),
            (EquineKind::Horse, EquineKind::Donkey) | (EquineKind::Donkey, EquineKind::Horse) => Some("mule"),
            _ => None,
        }
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if self.mouth_counter > 0 {
            self.mouth_counter += 1;
            if self.mouth_counter > 30 {
                self.mouth_counter = 0;
            }
        }
        if self.stand_counter > 0 {
            self.stand_counter -= 1;
        }
        if ctx.no_ai {
            return out;
        }
        if *ctx.health < ctx.max_health && next_int(ctx.rng, 900) == 0 {
            *ctx.health = (*ctx.health + 1.0).min(ctx.max_health);
        }
        if !self.eating_grass && self.stand_counter == 0 && next_int(ctx.rng, 300) == 0 {
            let bx = ctx.pos[0].floor() as i32;
            let by = (ctx.pos[1] - 0.5).floor() as i32;
            let bz = ctx.pos[2].floor() as i32;
            let st = ctx.lookup.get_block(bx, by, bz);
            if super::super::sense::edible_grass_lut(st) == 2 {
                self.eating_grass = true;
                self.eating_counter = 0;
            }
        }
        if self.eating_grass {
            self.eating_counter += 1;
            if self.eating_counter > 50 {
                self.eating_grass = false;
                self.eating_counter = 0;
            } else {
                ctx.nav.stop();
                out.skip_goals = true;
            }
        }
        if self.stand_counter > 0 {
            ctx.nav.stop();
            out.skip_goals = true;
        }
        out
    }

    pub(super) fn on_hurt(&mut self, ctx: HurtBehaviorCtx<'_>) -> HurtBehaviorOut {
        if next_int(ctx.rng, 3) == 0 {
            self.eating_grass = false;
            self.stand_counter = 20;
        }
        HurtBehaviorOut::default()
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.has_chest as u64)
            | ((self.eating_grass as u64) << 1)
            | (((self.stand_counter > 0) as u64) << 2)
            | ((self.bred as u64) << 3)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        if matches!(self.kind, EquineKind::Donkey | EquineKind::Mule) && (!only_non_default || self.has_chest) {
            b = b.boolean(19, self.has_chest);
            (b, true)
        } else {
            (b, false)
        }
    }
}

#[inline]
pub fn generate_horse_max_health(rng: &mut u64) -> f32 {
    15.0 + next_int(rng, 8) as f32 + next_int(rng, 9) as f32
}

#[inline]
pub fn generate_horse_speed(rng: &mut u64) -> f64 {
    (0.45 + next_f64(rng) * 0.3 + next_f64(rng) * 0.3 + next_f64(rng) * 0.3) * 0.25
}

#[inline]
pub fn generate_horse_jump_strength(rng: &mut u64) -> f64 {
    0.4 + next_f64(rng) * 0.2 + next_f64(rng) * 0.2 + next_f64(rng) * 0.2
}

pub fn create_offspring_attribute(
    parent_a: f64,
    parent_b: f64,
    min: f64,
    max: f64,
    rng: &mut u64,
) -> f64 {
    let a = parent_a.clamp(min, max);
    let b = parent_b.clamp(min, max);
    let margin = 0.15 * (max - min);
    let range = (a - b).abs() + margin * 2.0;
    let avg = (a + b) * 0.5;
    let quality = (next_f64(rng) + next_f64(rng) + next_f64(rng)) / 3.0 - 0.5;
    let val = avg + range * quality;
    if val > max {
        (max - (val - max)).max(min)
    } else if val < min {
        (min + (min - val)).min(max)
    } else {
        val
    }
}

// ---- Llama & TraderLlama (`Llama.java`, `TraderLlama.java`) ----

pub const TRADER_LLAMA_DEFAULT_DESPAWN: i32 = 47999;

#[derive(Clone, Debug)]
pub(crate) struct LlamaBehavior {
    is_trader: bool,
    strength: u8,
    has_chest: bool,
    carpet_color: Option<u8>,
    temper: i32,
    despawn_delay: i32,
    leashed_to_trader: bool,
    caravan_head: Option<i32>,
}

impl LlamaBehavior {
    pub(super) fn new(is_trader: bool, rng: &mut u64) -> Self {
        let max_s = if next_f32(rng) < 0.04 { 5 } else { 3 };
        let strength = (1 + next_int(rng, max_s)) as u8;
        Self {
            is_trader,
            strength,
            has_chest: false,
            carpet_color: None,
            temper: 0,
            despawn_delay: TRADER_LLAMA_DEFAULT_DESPAWN,
            leashed_to_trader: is_trader,
            caravan_head: None,
        }
    }

    #[inline]
    pub(super) fn strength(&self) -> u8 {
        self.strength
    }

    #[inline]
    pub(super) fn set_strength(&mut self, s: u8) {
        self.strength = s.clamp(1, 5);
    }

    #[inline]
    pub(super) fn has_chest(&self) -> bool {
        self.has_chest
    }

    #[inline]
    pub(super) fn carpet_color(&self) -> Option<u8> {
        self.carpet_color
    }

    #[inline]
    pub(super) fn temper(&self) -> i32 {
        self.temper
    }

    #[inline]
    pub(super) fn set_temper(&mut self, t: i32) {
        self.temper = t.clamp(0, 30);
    }

    #[inline]
    pub(super) fn despawn_delay(&self) -> i32 {
        self.despawn_delay
    }

    #[inline]
    pub(super) fn set_despawn_delay(&mut self, d: i32) {
        self.despawn_delay = d.max(0);
    }

    #[inline]
    pub(super) fn inventory_slots(&self) -> usize {
        if self.has_chest { usize::from(self.strength) * 3 } else { 0 }
    }

    #[inline]
    pub(super) fn set_chest(&mut self, v: bool) {
        self.has_chest = v;
    }

    #[inline]
    pub(super) fn set_carpet(&mut self, color: Option<u8>) {
        self.carpet_color = color.map(|c| c & 0x0F);
    }

    pub(crate) fn inherit_strength(a: u8, b: u8, rng: &mut u64) -> u8 {
        let base = a.max(b).clamp(1, 5);
        if next_f32(rng) < 0.04 { (base + 1).min(5) } else { base }
    }

    pub(super) fn try_tame_ride(&mut self, rng: &mut u64) -> bool {
        if next_int(rng, 30) < self.temper {
            true
        } else {
            self.temper = (self.temper + 6).min(30);
            false
        }
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.no_ai {
            return out;
        }
        if self.is_trader && !ctx.tamed && !self.leashed_to_trader {
            self.despawn_delay -= 1;
            if self.despawn_delay <= 0 {
                out.discard = true;
                return out;
            }
        }
        if let Some(head_eid) = self.caravan_head {
            if let Some(head) = ctx.mobs.by_eid(head_eid) {
                let d2 = dist_sq(*ctx.pos, head.pos);
                if d2 > 676.0 {
                    self.caravan_head = None;
                } else if d2 > 4.0 {
                    let dx = head.pos[0] - ctx.pos[0];
                    let dz = head.pos[2] - ctx.pos[2];
                    let len = (dx * dx + dz * dz).sqrt().max(1e-4);
                    ctx.move_ctrl
                        .set_wanted_pos(head.pos[0] - (dx / len) * 2.0, head.pos[1], head.pos[2] - (dz / len) * 2.0, 2.1);
                }
            } else {
                self.caravan_head = None;
            }
        }
        out
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.has_chest as u64) | ((self.strength as u64) << 1)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let mut wrote = false;
        if !only_non_default || self.has_chest {
            b = b.boolean(19, self.has_chest);
            wrote = true;
        }
        if !only_non_default || self.strength != 0 {
            b = b.varint(20, i32::from(self.strength));
            wrote = true;
        }
        (b, wrote)
    }
}

// ---- Strider (`net.minecraft.world.entity.monster.Strider`) ----

#[derive(Clone, Debug)]
pub(super) struct StriderBehavior {
    boost_time: i32,
    boost_total: i32,
    saddled: bool,
    cold: bool,
}

impl StriderBehavior {
    pub(super) fn new() -> Self {
        Self {
            boost_time: 0,
            boost_total: 0,
            saddled: false,
            cold: false,
        }
    }

    #[inline]
    pub(super) fn is_cold(&self) -> bool {
        self.cold
    }

    #[inline]
    pub(super) fn is_saddled(&self) -> bool {
        self.saddled
    }

    #[inline]
    pub(super) fn set_saddled(&mut self, v: bool) {
        self.saddled = v;
    }

    pub(super) fn boost(&mut self, rng: &mut u64) -> bool {
        if self.boost_time > 0 {
            return false;
        }
        let dur = 140 + next_int(rng, 841);
        self.boost_time = dur;
        self.boost_total = dur;
        true
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let out = BehaviorTickOut::default();
        if self.boost_time > 0 {
            self.boost_time -= 1;
            if self.boost_time == 0 {
                self.boost_total = 0;
            }
        }
        let bx = ctx.pos[0].floor() as i32;
        let by = ctx.pos[1].floor() as i32;
        let bz = ctx.pos[2].floor() as i32;
        let tb = table();
        let in_lava_here = (tb.flags(ctx.lookup.get_block(bx, by, bz)) & PT_LAVA) != 0;
        let in_lava_below = (tb.flags(ctx.lookup.get_block(bx, by - 1, bz)) & PT_LAVA) != 0;
        let on_lava = ctx.in_lava || in_lava_here || in_lava_below;

        if in_lava_here {
            let in_lava_above = (tb.flags(ctx.lookup.get_block(bx, by + 1, bz)) & PT_LAVA) != 0;
            let target_y = if in_lava_above { (by + 1) as f64 + 0.5 } else { by as f64 + 0.88 };
            if ctx.pos[1] < target_y {
                ctx.vel[1] = 0.08_f64.max(ctx.vel[1]);
            } else {
                ctx.pos[1] = target_y;
                ctx.vel[1] = 0.0_f64.max(ctx.vel[1]);
                *ctx.on_ground = true;
            }
        } else if in_lava_below && (ctx.pos[1] - by as f64) <= 0.15 {
            ctx.vel[1] = 0.0_f64.max(ctx.vel[1]);
            *ctx.on_ground = true;
        }

        // `ai/mod.rs` syncs `mob.strider_cold = strider_is_cold()` and applies `cold_mult = 0.66` once.
        self.cold = !on_lava;
        out
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.boost_total as u64) | ((self.cold as u64) << 16)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        if !only_non_default || self.boost_total != 0 {
            b = b.varint(18, self.boost_total); // Strider.DATA_BOOST_TIME
            (b, true)
        } else {
            (b, false)
        }
    }
}
