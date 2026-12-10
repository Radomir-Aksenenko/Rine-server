//! Vanilla 26.3 `LivingEntity` + `Mob` simulation, physics, combat, and AI orchestration.
//!
//! Each mob tick runs data-parallel across rayon workers against immutable `&World` +
//! `PlayerIndex`. Pathfind requests from all mobs are gathered and solved in parallel via
//! `pathfind::solve_paths_parallel`, then side effects (attacks, explosions, deaths, drops)
//! are applied deterministically on the main game thread.

#[path = "systems/attrs.rs"]
pub mod attrs;
pub use attrs::MobAttrOverrides;
use attrs::tick_guardian_move_control;
pub mod control;
pub mod behaviors;
pub mod fluid;
pub mod goals;
#[allow(unused_imports)]
pub use goals::types as goal_types;
pub mod misc_ent;
pub mod mobs;
pub mod path_type;
pub mod pathfind;
pub mod push;
pub mod sense;
pub mod spatial;
pub mod spawn;
pub mod systems;
pub mod vehicle;

pub use systems::{drops, effects, equip, finalize, interact_mob, wither};

use self::control::{BodyRotationControl, LookControl, MoveControl, PathNavigation};
use self::goals::{
    register_default_goals, tick_selector, GoalMob, GoalSelector, MobTarget, PlayerIndex, ProjectileShot,
};
use self::mobs::{next_f32, next_int, profile, MobArchetype, ROLE_IRON_GOLEM, ROLE_VILLAGER};
use self::path_type::{table, BlockLookup, ChunkBlockCache, PT_CLIMBABLE};
use self::pathfind::{PathRequest, PathResult};
use self::spatial::MobSpatialGrid;
use crate::out;
use crate::stack::Stack;
use bytes::Bytes;
use rine_world::{MAX_Y, MIN_Y};
use std::sync::OnceLock;

/// Per-mob AI, combat, and physics state stored in `Kind::Mob(Box<MobState>)`.
#[derive(Clone, Debug)]
pub struct MobState {
    pub ty: u16,
    pub health: f32,
    pub max_health: f32,
    pub hurt_time: i32,
    pub hurt_cooldown: i32,
    pub last_hurt: f32,
    pub death_time: i32,
    pub dead: bool,
    pub y_head_rot: f32,
    pub y_body_rot: f32,
    pub sent_rot: [f32; 2],
    pub sent_head_rot: f32,
    pub no_ai: bool,
    pub persistence_required: bool,
    pub left_handed: bool,
    pub is_baby: bool,
    pub no_action_time: i32,
    pub fall_distance: f64, pub step_dist: f32, pub fire_ticks: i16, pub air_supply: i16,
    pub in_water: bool, pub in_lava: bool, pub horizontal_collision: bool,
    pub jump_ticks: i32, pub jumping: bool, pub zza: f32, pub xxa: f32, pub speed: f32,
    pub target: Option<MobTarget>,
    pub last_hurt_by: Option<MobTarget>,
    pub last_hurt_by_timestamp: i32,
    // Type-specific & farm fields (Creeper, Spider, Slime, Chicken, Sheep, Villager, Shulker, Wither, Ageable)
    pub swell: i32,
    pub old_swell: i32,
    pub swell_dir: i8,
    pub max_swell: i32,
    pub explosion_radius: u8,
    pub powered: bool,
    pub ignited: bool,
    pub climbing: bool,
    pub slime_size: u8,
    pub egg_time: i32,
    pub sheared: bool,
    pub panic_ticks: i32,
    pub golem_cooldown: i32,
    pub shulker_peek: u8,
    pub guardian_moving: bool,
    pub guardian_attack_target: i32,
    pub guardian_stroll_trigger: bool,
    pub wither: Option<Box<wither::WitherState>>,
    pub baby_age: i32,
    pub in_love: i32,
    pub love_cause: Option<uuid::Uuid>,
    pub ambient_sound_time: i32,
    // Vanilla `Squid` / `GlowSquid` tentacle cycle and dark-ticks state
    pub tentacle_movement: f32,
    pub tentacle_speed: f32,
    pub squid_swim_vec: [f32; 3],
    pub dark_ticks: i32,
    /// Optional 6-slot equipment + drop chances + `CanPickUpLoot` (`None` on unequipped mobs).
    pub equip: Option<Box<equip::MobEquip>>,
    // Compact variant & per-mob visual/behavioral state (sheep color, biome variant, tame, puff, etc.)
    pub variant: i32,
    pub sound_variant: i32,
    /// Brown mooshroom fed small-flower effect (`(effect_id, duration_ticks)` for `suspicious_stew`).
    pub mooshroom_stew: Option<(u8, i32)>,
    pub collar_color: u8,
    pub tamed: bool,
    pub sitting: bool,
    pub owner_uuid: Option<uuid::Uuid>,
    pub puff_state: u8,
    pub armadillo_state: u8,
    pub bee_flags: u8,
    pub sting_death_ticks: i32,
    pub snow_pumpkin: bool,
    pub zombify_ticks: i32,
    pub slowness_ticks: u16,
    pub strider_cold: bool,
    pub enderman_angry: bool,
    pub breed_cooldown: i32,
    pub active_effects: Option<Box<crate::potion::MobActiveEffects>>,
    pub merchant: Option<Box<crate::trading::MerchantState>>,
    pub behavior: behaviors::MobBehavior,
    pub last_lightning_eid: i32,
    pub skeleton_trap: bool,
    pub skeleton_trap_time: u16,
    pub ticks_frozen: i32,
    pub rng: u64,
    pub move_ctrl: MoveControl,
    pub look_ctrl: LookControl,
    pub body_ctrl: BodyRotationControl,
    pub nav: PathNavigation,
    pub goals: GoalSelector<10>,
    pub targets: GoalSelector<4>,
    // Tracked delta state for compact metadata broadcast
    pub sent_shared_flags: u8,
    pub sent_health: f32,
    pub sent_swell_dir: i8,
    pub sent_climbing: bool,
    pub sent_shulker_peek: u8,
    pub sent_guardian_moving: bool,
    pub sent_guardian_attack_target: i32,
    pub sent_is_baby: bool,
    pub sent_dark_ticks: i32,
    pub sent_variant_hash: u64,
    pub attr_overrides: Option<Box<MobAttrOverrides>>,
}

impl MobState {
    pub fn new(ty: u16) -> Self {
        let p = profile(ty);
        let (goals, targets) = register_default_goals(ty, p);
        let mut seed = ((ty as u64).wrapping_add(1)).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xA076_1D64_78BD_642F;
        let slime_size = if p.archetype == MobArchetype::Slime { 2 } else { 0 };
        let max_health = if slime_size > 0 { (slime_size as f32) * (slime_size as f32) } else { p.max_health };
        let egg_time = if p.archetype == MobArchetype::Chicken {
            6000 + next_int(&mut seed, 6000)
        } else {
            0
        };
        let wither = (p.archetype == MobArchetype::WitherBoss).then(|| Box::new(wither::WitherState::default()));
        let tentacle_speed = 1.0 / (next_f32(&mut seed) + 1.0) * 0.2;
        let ent_short = rine_data::get().entities.list.get(ty as usize).map_or("", |e| e.name.as_str());
        let persistence_required = ent_short == "elder_guardian";
        let variant = if ent_short == "villager" { crate::trading::VTYPE_PLAINS as i32 } else { 0 };
        let merchant = match ent_short {
            "villager" => Some(Box::new(crate::trading::MerchantState::new_villager(crate::trading::VTYPE_PLAINS))),
            "wandering_trader" => Some(Box::new(crate::trading::MerchantState::new_wandering_trader())),
            _ => None,
        };
        let behavior = behaviors::MobBehavior::for_mob(ty, &mut seed);
        let mut attr_overrides: Option<Box<MobAttrOverrides>> = None;
        let mut init_max_hp = max_health;
        if ent_short == "panda" {
            if let Some(gene) = behavior.panda_expressed_gene() {
                if gene == behaviors::tameable::PANDA_GENE_WEAK {
                    init_max_hp = 10.0;
                } else if gene == behaviors::tameable::PANDA_GENE_LAZY {
                    let mut ov = MobAttrOverrides::default();
                    ov.movement_speed = Some(0.07);
                    attr_overrides = Some(Box::new(ov));
                }
            }
        }
        Self {
            ty,
            health: init_max_hp,
            max_health: init_max_hp,
            hurt_time: 0,
            hurt_cooldown: 0,
            last_hurt: 0.0,
            death_time: 0,
            dead: false,
            y_head_rot: 0.0,
            y_body_rot: 0.0,
            sent_rot: [0.0; 2],
            sent_head_rot: 0.0,
            no_ai: false,
            persistence_required,
            left_handed: false,
            is_baby: false,
            no_action_time: 0,
            fall_distance: 0.0, step_dist: 0.0, fire_ticks: 0, air_supply: 300,
            in_water: false, in_lava: false, horizontal_collision: false,
            jump_ticks: 0, jumping: false, zza: 0.0, xxa: 0.0, speed: p.movement_speed,
            target: None,
            last_hurt_by: None,
            last_hurt_by_timestamp: 0,
            swell: 0,
            old_swell: 0,
            swell_dir: -1,
            max_swell: 30,
            explosion_radius: 3,
            powered: false,
            ignited: false,
            climbing: false,
            slime_size,
            egg_time,
            sheared: false,
            panic_ticks: 0,
            golem_cooldown: 0,
            shulker_peek: 0,
            guardian_moving: false,
            guardian_attack_target: 0,
            guardian_stroll_trigger: false,
            wither,
            baby_age: 0,
            in_love: 0,
            love_cause: None,
            ambient_sound_time: -mobs::mob_sounds(ty).ambient_interval,
            tentacle_movement: 0.0,
            tentacle_speed,
            squid_swim_vec: [0.0; 3],
            dark_ticks: 0,
            equip: None,
            variant,
            sound_variant: 0,
            collar_color: 14, // vanilla DyeColor.RED
            tamed: false,
            sitting: false,
            owner_uuid: None,
            puff_state: 0,
            armadillo_state: 0,
            bee_flags: 0,
            sting_death_ticks: 0,
            snow_pumpkin: true,
            zombify_ticks: 0,
            slowness_ticks: 0,
            strider_cold: false,
            enderman_angry: false,
            breed_cooldown: 0,
            active_effects: None,
            merchant,
            behavior,
            last_lightning_eid: 0,
            skeleton_trap: false,
            skeleton_trap_time: 0,
            ticks_frozen: 0,
            rng: seed | 1,
            move_ctrl: MoveControl::default(),
            look_ctrl: LookControl::default(),
            body_ctrl: BodyRotationControl::default(),
            nav: PathNavigation::default(),
            goals,
            targets,
            sent_shared_flags: 0,
            mooshroom_stew: None,
            sent_health: max_health,
            sent_swell_dir: -1,
            sent_climbing: false,
            sent_shulker_peek: 0,
            sent_guardian_moving: false,
            sent_guardian_attack_target: 0,
            sent_is_baby: false,
            sent_dark_ticks: 0,
            sent_variant_hash: 0,
            attr_overrides,
        }
    }

    /// Vanilla `WitherBoss.makeInvulnerable`: 220 invuln ticks and 1/3 max health.
    #[inline] pub fn wither_make_invulnerable(&mut self) { if let Some(w) = self.wither.as_deref_mut() { self.health = w.make_invulnerable(self.max_health); } }
    #[inline] pub fn wither_invuln(&self) -> i32 { self.wither.as_deref().map_or(0, |w| w.invuln) }

    #[inline]
    pub fn shared_flags(&self, glowing: bool) -> u8 {
        let mut f = 0u8;
        if self.fire_ticks > 0 {
            f |= 0x01;
        }
        if let Some(fx) = self.active_effects.as_deref() {
            if fx.invisible() {
                f |= 0x20;
            }
            if glowing || fx.glowing() {
                f |= 0x40;
            }
        } else if glowing {
            f |= 0x40;
        }
        f
    }

    pub fn add_effect(&mut self, effect: u8, dur: i32, amp: u8) -> bool {
        let mname = rine_data::get().entities.list.get(self.ty as usize).map_or("", |e| e.name.as_str());
        let is_undead = (profile(self.ty).role_mask & mobs::ROLE_UNDEAD) != 0;
        if !crate::potion::can_mob_be_affected(mname, is_undead, effect) {
            return false;
        }
        let fx = self.active_effects.get_or_insert_with(Box::default);
        let changed = fx.add(effect, dur, amp);
        if effect == crate::potion::EFF_HEALTH_BOOST {
            let bonus = 4.0 * (amp as f32 + 1.0);
            self.max_health = profile(self.ty).max_health + bonus;
        }
        changed
    }

    #[inline]
    pub fn has_effect(&self, effect: u8) -> bool {
        self.active_effects.as_deref().is_some_and(|fx| fx.amp_of(effect).is_some())
    }

    /// Triggers Guardian stroll and returns whether spikes thorns (`!isMoving`) are active (`Guardian.hurtServer`).
    #[inline]
    pub fn on_guardian_hurt(&mut self) -> bool {
        if profile(self.ty).archetype != MobArchetype::Guardian {
            return false;
        }
        self.guardian_stroll_trigger = true;
        !self.guardian_moving
    }

    /// Compact O(1) hash of mob-specific variant / visual synched metadata fields.
    #[inline]
    pub fn variant_meta_hash(&self) -> u64 {
        let mut h = (self.variant as u32 as u64)
            ^ ((self.sound_variant as u32 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
            ^ ((self.sheared as u64) << 32)
            ^ ((self.collar_color as u64) << 33)
            ^ ((self.tamed as u64) << 41)
            ^ ((self.sitting as u64) << 42)
            ^ ((self.puff_state as u64) << 43)
            ^ ((self.armadillo_state as u64) << 46)
            ^ ((self.bee_flags as u64) << 49)
            ^ ((self.snow_pumpkin as u64) << 57)
            ^ ((self.strider_cold as u64) << 58)
            ^ ((self.enderman_angry as u64) << 59);
        if let Some(u) = self.owner_uuid {
            let b = u.as_u128();
            h ^= (b as u64) ^ ((b >> 64) as u64);
        }
        if let Some(m) = self.merchant.as_deref() {
            h ^= (m.unhappy_counter as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
                ^ ((m.data.vtype as u64) << 8)
                ^ ((m.data.prof as u64) << 16)
                ^ ((m.data.level as u64) << 24)
                ^ ((m.data_finalized as u64) << 31);
        }
        h ^= self.behavior.meta_hash().rotate_left(17) ^ ((self.ticks_frozen as u64).wrapping_mul(0x517C_C1B7_2722_0A95));
        h
    }

    /// Writes exact vanilla 26.3 mob-specific variant/state metadata entries into `b`.
    /// Returns `(b, wrote_any)`. All indices and serializer IDs match `Paper-26.3` (`AgeableMob` has 16=baby, 17=age_locked).
    pub fn write_variant_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let name = rine_data::get()
            .entities
            .list
            .get(self.ty as usize)
            .map_or("", |e| e.name.as_str());
        let mut wrote = false;
        if !only_non_default || self.ticks_frozen > 0 {
            b = b.varint(7, self.ticks_frozen);
            wrote = true;
        }
        let emit_tv = |b: out::Meta, w: &mut bool, idx: u8, ser: i32, val: i32| -> out::Meta {
            if !only_non_default || val != 0 { *w = true; b.typed_varint(idx, ser, val) } else { b }
        };
        match name {
            "sheep" => {
                let wool = ((self.variant & 0x0F) as u8) | if self.sheared { 0x10 } else { 0 };
                if !only_non_default || wool != 0 { b = b.byte(18, wool); wrote = true; }
            }
            "cow" => {
                b = emit_tv(b, &mut wrote, 18, 23, self.variant); // COW_VARIANT = 23
                b = emit_tv(b, &mut wrote, 19, 24, self.sound_variant); // COW_SOUND_VARIANT = 24
            }
            "pig" => {
                b = emit_tv(b, &mut wrote, 19, 28, self.variant); // PIG_VARIANT = 28 (18=DATA_BOOST_TIME)
                b = emit_tv(b, &mut wrote, 20, 29, self.sound_variant); // PIG_SOUND_VARIANT = 29
            }
            "chicken" => {
                b = emit_tv(b, &mut wrote, 18, 30, self.variant); // CHICKEN_VARIANT = 30
                b = emit_tv(b, &mut wrote, 19, 31, self.sound_variant); // CHICKEN_SOUND_VARIANT = 31
            }
            "frog" => { b = emit_tv(b, &mut wrote, 18, 27, self.variant); } // FROG_VARIANT = 27
            "wolf" => {
                let tflags = (self.sitting as u8) | ((self.tamed as u8) << 2);
                if !only_non_default || tflags != 0 { b = b.byte(18, tflags); wrote = true; }
                if !only_non_default || self.owner_uuid.is_some() { b = b.optional_uuid(19, self.owner_uuid); wrote = true; }
                if !only_non_default || self.collar_color != 14 { b = b.varint(21, i32::from(self.collar_color)); wrote = true; }
                b = emit_tv(b, &mut wrote, 23, 25, self.variant); // WOLF_VARIANT = 25
                b = emit_tv(b, &mut wrote, 24, 26, self.sound_variant); // WOLF_SOUND_VARIANT = 26
            }
            "cat" => {
                let tflags = (self.sitting as u8) | ((self.tamed as u8) << 2);
                if !only_non_default || tflags != 0 { b = b.byte(18, tflags); wrote = true; }
                if !only_non_default || self.owner_uuid.is_some() { b = b.optional_uuid(19, self.owner_uuid); wrote = true; }
                b = emit_tv(b, &mut wrote, 20, 21, self.variant); // CAT_VARIANT = 21
                if !only_non_default || self.collar_color != 14 { b = b.varint(23, i32::from(self.collar_color)); wrote = true; }
                b = emit_tv(b, &mut wrote, 24, 22, self.sound_variant); // CAT_SOUND_VARIANT = 22
            }
            "zombie_nautilus" => { b = emit_tv(b, &mut wrote, 21, 32, self.variant); } // ZOMBIE_NAUTILUS_VARIANT = 32 (20=DASH)
            "parrot" => {
                let tflags = (self.sitting as u8) | ((self.tamed as u8) << 2);
                if !only_non_default || tflags != 0 {
                    b = b.byte(18, tflags);
                    wrote = true;
                }
                if !only_non_default || self.owner_uuid.is_some() {
                    b = b.optional_uuid(19, self.owner_uuid);
                    wrote = true;
                }
                if !only_non_default || self.variant != 0 {
                    b = b.varint(20, self.variant);
                    wrote = true;
                }
            }
            "fox" | "rabbit" | "mooshroom" | "axolotl" => {
                if !only_non_default || self.variant != 0 {
                    b = b.varint(18, self.variant);
                    wrote = true;
                }
            }
            "horse" => {
                if !only_non_default || self.tamed {
                    b = b.byte(18, if self.tamed { 0x02 } else { 0 });
                    wrote = true;
                }
                if !only_non_default || self.variant != 0 {
                    b = b.varint(19, self.variant);
                    wrote = true;
                }
            }
            "skeleton_horse" | "zombie_horse" | "donkey" | "mule" => {
                if !only_non_default || self.tamed {
                    b = b.byte(18, if self.tamed { 0x02 } else { 0 });
                    wrote = true;
                }
            }
            "copper_golem" => {
                if !only_non_default || self.variant != 0 {
                    b = b.typed_varint(16, 38, self.variant); // WEATHERING_COPPER_STATE = 38
                    wrote = true;
                }
            }
            "llama" | "trader_llama" => {
                if !only_non_default || self.variant != 0 {
                    b = b.varint(21, self.variant);
                    wrote = true;
                }
            }
            "villager" => {
                if let Some(m) = self.merchant.as_deref() {
                    if !only_non_default || m.unhappy_counter != 0 {
                        b = b.varint(18, m.unhappy_counter);
                        wrote = true;
                    }
                    if !only_non_default || m.data.vtype != 2 || m.data.prof != 0 || m.data.level != 1 {
                        b = b.villager_data(19, m.data.vtype as i32, m.data.prof as i32, m.data.level);
                        wrote = true;
                    }
                    if !only_non_default || m.data_finalized {
                        b = b.boolean(20, m.data_finalized);
                        wrote = true;
                    }
                } else if !only_non_default || self.variant != 0 {
                    b = b.villager_data(19, self.variant, 0, 1);
                    wrote = true;
                }
            }
            "wandering_trader" => {
                if let Some(m) = self.merchant.as_deref() {
                    if !only_non_default || m.unhappy_counter != 0 {
                        b = b.varint(18, m.unhappy_counter);
                        wrote = true;
                    }
                }
            }
            "pufferfish" => {
                if !only_non_default || self.puff_state != 0 {
                    b = b.varint(17, i32::from(self.puff_state));
                    wrote = true;
                }
            }
            "salmon" | "tropical_fish" => {
                if !only_non_default || self.variant != 0 {
                    b = b.varint(17, self.variant);
                    wrote = true;
                }
            }
            "strider" => {
                if !only_non_default || self.strider_cold {
                    b = b.boolean(19, self.strider_cold);
                    wrote = true;
                }
            }
            "bee" => {
                if !only_non_default || self.bee_flags != 0 {
                    b = b.byte(18, self.bee_flags);
                    wrote = true;
                }
            }
            "armadillo" => {
                if !only_non_default || self.armadillo_state != 0 {
                    b = b.typed_varint(18, 36, i32::from(self.armadillo_state)); // ARMADILLO_STATE = 36
                    wrote = true;
                }
            }
            "snow_golem" => {
                if !only_non_default || !self.snow_pumpkin {
                    b = b.byte(16, if self.snow_pumpkin { 0x10 } else { 0x00 });
                    wrote = true;
                }
            }
            "enderman" => {
                if !only_non_default || self.enderman_angry {
                    b = b.boolean(17, self.enderman_angry).boolean(18, self.enderman_angry);
                    wrote = true;
                }
            }
            _ => {}
        }
        let (b, bw) = self.behavior.write_metadata(b, only_non_default);
        (b, wrote || bw)
    }

    /// Initial spawn metadata differences from vanilla defaults (unframed payload).
    pub fn spawn_metadata_raw(&self, eid: i32) -> Option<bytes::BytesMut> {
        let p = profile(self.ty);
        let fire = self.fire_ticks > 0;
        let hp_diff = (self.health - self.max_health).abs() > 1e-4;
        let spider_diff = p.archetype == MobArchetype::Spider && self.climbing;
        let slime_diff = p.archetype == MobArchetype::Slime && self.slime_size != 1;
        let baby_diff = self.is_baby && p.baby_meta_idx != 0;
        let dark_diff = p.archetype == MobArchetype::AquaticSquid && self.dark_ticks > 0;
        let no_ai_diff = self.no_ai || self.left_handed;

        let mut b = out::Meta::new(eid);
        let mut any = false;
        if fire {
            b = b.byte(0, 0x01);
            any = true;
        }
        if hp_diff {
            b = b.float(9, self.health.max(0.0));
            any = true;
        }
        if no_ai_diff {
            let mf = (self.no_ai as u8) | ((self.left_handed as u8) << 1);
            b = b.byte(15, mf);
            any = true;
        }
        if p.archetype == MobArchetype::Creeper {
            if self.swell_dir != -1 {
                b = b.varint(16, i32::from(self.swell_dir));
                any = true;
            }
            if self.powered {
                b = b.boolean(17, true);
                any = true;
            }
            if self.ignited {
                b = b.boolean(18, true);
                any = true;
            }
        } else if spider_diff {
            b = b.byte(16, 0x01);
            any = true;
        } else if slime_diff {
            // Vanilla 26.3 `AbstractCubeMob` extends `AgeableMob` (16=DATA_BABY_ID, 17=AGE_LOCKED, 18=ID_SIZE).
            b = b.varint(18, i32::from(self.slime_size));
            any = true;
        } else if p.archetype == MobArchetype::Guardian {
            if self.guardian_moving {
                b = b.boolean(16, true);
                any = true;
            }
            if self.guardian_attack_target != 0 {
                b = b.varint(17, self.guardian_attack_target);
                any = true;
            }
        } else if let Some(w) = self.wither.as_deref() {
            let (nb, w_any) = wither::write_spawn_meta(w, b);
            b = nb;
            any |= w_any;
        }
        if baby_diff {
            b = b.boolean(p.baby_meta_idx, true);
            any = true;
        }
        if dark_diff {
            b = b.varint(18, self.dark_ticks);
            any = true;
        }
        let (b, vw) = self.write_variant_metadata(b, true);
        if !any && !vw {
            return None;
        }
        Some(b.finish())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MobRules {
    pub fall_damage: bool,
    pub fire_damage: bool,
    pub drowning_damage: bool,
    pub freeze_damage: bool,
    pub mob_griefing: bool,
    pub in_nether: bool,
    pub dim: rine_world::DimensionId,
    pub raining: bool,
    pub is_thundering: bool,
    pub has_rider: bool,
}

impl Default for MobRules {
    fn default() -> Self {
        Self {
            fall_damage: true,
            fire_damage: true,
            drowning_damage: true,
            freeze_damage: true,
            mob_griefing: true,
            in_nether: false,
            dim: rine_world::DimensionId::Overworld,
            raining: false,
            is_thundering: false,
            has_rider: false,
        }
    }
}

#[derive(Default)]
pub struct MobTickOut {
    pub path_req: Option<PathRequest>,
    pub attack_player: Option<(usize, f32, i32, [f64; 3])>,
    pub attack_mob: Option<(i32, f32, f32, i32, [f64; 3])>,
    pub shot: Option<ProjectileShot>,
    pub explode: Option<[f64; 3]>,
    pub eat_block: Option<([i32; 3], u8)>,
    pub trample_egg: Option<[i32; 3]>,
    pub trample_farmland: Option<[i32; 3]>,
    pub melt_powder_snow: Option<[i32; 3]>,
    pub lay_egg: bool,
    pub summon_golem: bool,
    pub place_snow: Option<[i32; 3]>,
    pub alert_others: Option<(u64, MobTarget)>,
    pub died: bool,
    pub poof: bool,
    pub entity_event: Option<i8>,
    pub elder_effect: bool,
    pub hurt_event: Option<&'static str>,
    pub sound: Option<(&'static str, i32, f32, f32)>,
    pub meta_frame: Option<Bytes>,
    pub equip_frame: Option<Bytes>,
    pub convert_to: Option<(&'static str, &'static str)>,
    pub infested_silverfish: u8,
    pub discard: bool,
    pub villager_work: bool,
    pub trigger_skeleton_trap: bool,
    pub wither_spawn_explode: Option<[f64; 3]>, pub wither_spawn_sound: bool, pub wither_break_blocks: bool, pub wither_side_shots: [Option<([f64; 3], [f64; 3], bool)>; 2], pub bubble_surface_pos: Option<[i32; 3]>,
    pub drop_item: Option<(&'static str, u8)>, pub set_block: Option<([i32; 3], u16)>, pub grant_player_effect: Option<(usize, u8, i32, u8)>, pub level_event: Option<(i32, [i32; 3], i32)>,
    pub enter_hive: Option<[i32; 3]>, pub barter_complete: bool, pub explode_power: Option<f32>, pub dragon_breath_cloud: Option<[f64; 3]>, pub break_blocks: Vec<[i32; 3]>, pub warden_darkness: bool, pub warden_sonic_boom: Option<uuid::Uuid>,
    pub allay_drop: Option<(uuid::Uuid, [i32; 3], u32, u8)>,
    pub copper_golem_sort: bool,
}

/// Result of `hurt_mob`, handled on the game thread for packets and loot.
#[derive(Clone, Debug)]
pub struct HurtMobResult {
    pub applied: bool,
    pub took_full: bool,
    pub died: bool,
    pub squirt_ink: bool,
    pub infested_silverfish: u8,
    pub wake_silverfish: bool,
    pub knock_vel: [f64; 3],
}

/// Vanilla `LivingEntity.hurtServer` + `LivingEntity.knockback` for mobs.
pub fn hurt_mob(
    mob: &mut MobState,
    pos: [f64; 3],
    vel: &mut [f64; 3],
    on_ground: bool,
    invulnerable: bool,
    amount: f32,
    cause: &'static str,
    attacker_player_slot: Option<usize>,
    attacker_pos: Option<[f64; 3]>,
    tick: u64,
) -> HurtMobResult {
    hurt_mob_with_breach(mob, pos, vel, on_ground, invulnerable, amount, cause, attacker_player_slot, attacker_pos, tick, 0)
}

/// Vanilla `LivingEntity.hurtServer` + `LivingEntity.knockback` for mobs with optional Breach level.
#[allow(clippy::too_many_arguments)]
pub fn hurt_mob_with_breach(
    mob: &mut MobState,
    pos: [f64; 3],
    vel: &mut [f64; 3],
    on_ground: bool,
    invulnerable: bool,
    mut amount: f32,
    cause: &'static str,
    attacker_player_slot: Option<usize>,
    attacker_pos: Option<[f64; 3]>,
    tick: u64,
    breach_lvl: u8,
) -> HurtMobResult {
    if invulnerable || mob.dead || mob.health <= 0.0 {
        return HurtMobResult { applied: false, took_full: false, died: false, squirt_ink: false, infested_silverfish: 0, wake_silverfish: false, knock_vel: *vel };
    }
    if amount < 0.0 || !amount.is_finite() {
        amount = 0.0;
    }

    let prof = profile(mob.ty);
    // Vanilla `WitherBoss.hurtServer`: immune to drown/wither/wither_skull and while invuln > 0.
    if prof.archetype == MobArchetype::WitherBoss && (matches!(cause, "drown" | "wither" | "wither_skull") || (mob.wither_invuln() > 0 && !crate::combat_data::bypasses_invulnerability(cause)))
        || mob.behavior.ender_dragon_is_dying() || (mob.behavior.ender_dragon_is_sitting() && matches!(cause, "arrow" | "trident")) {
        return HurtMobResult { applied: false, took_full: false, died: false, squirt_ink: false, infested_silverfish: 0, wake_silverfish: false, knock_vel: *vel };
    }
    let mut took_full = true;
    let effective_dmg;

    if mob.hurt_cooldown > 10 && !crate::combat_data::bypasses_invulnerability(cause) {
        if amount <= mob.last_hurt {
            return HurtMobResult { applied: false, took_full: false, died: false, squirt_ink: false, infested_silverfish: 0, wake_silverfish: false, knock_vel: *vel };
        }
        effective_dmg = amount - mob.last_hurt;
        mob.last_hurt = amount;
        took_full = false;
    } else {
        mob.last_hurt = amount;
        mob.hurt_cooldown = 20;
        mob.hurt_time = 10;
        effective_dmg = amount;
    }

    let (mut total_armor, mut total_toughness, total_kb_res, epf) =
        equip::armor_stats(mob.eff_armor(prof), mob.eff_knockback_resistance(prof), mob.equip.as_deref(), cause);
    total_toughness += mob.eff_armor_toughness();
    // Vanilla `Shulker.COVERED_ARMOR_MODIFIER`: +20 armor when shell is closed (`shulker_peek == 0`)
    if prof.archetype == MobArchetype::Shulker && mob.shulker_peek == 0 {
        total_armor += 20.0;
    }
    let mut final_dmg = equip::apply_armor_and_protection_ex(
        effective_dmg,
        total_armor,
        total_toughness,
        epf,
        crate::combat_data::bypasses_armor(cause),
        crate::combat_data::bypasses_enchantments(cause),
        breach_lvl,
    );
    // Vanilla `Witch.getDamageAfterMagicAbsorb`: 85% resistance to magic damage
    if prof.archetype == MobArchetype::Witch && cause == "magic" {
        final_dmg *= 0.15;
    }
    if !matches!(cause, "out_of_world" | "void" | "generic_kill") {
        if let Some(fx) = mob.active_effects.as_deref() {
            final_dmg *= fx.resistance_multiplier();
        }
    }
    let hb = mob.behavior.on_hurt(behaviors::HurtBehaviorCtx {
        damage: final_dmg, health: mob.health, max_health: mob.max_health,
        in_water: mob.in_water, in_liquid: mob.in_water || mob.in_lava,
        has_living_attacker: attacker_pos.is_some(),
        is_environmental_panic: matches!(cause, "in_fire" | "on_fire" | "lava" | "drown"),
        attacker_uuid: None, cause, rng: &mut mob.rng,
    });
    if hb.cancel {
        return HurtMobResult { applied: false, took_full: false, died: false, squirt_ink: false, infested_silverfish: 0, wake_silverfish: false, knock_vel: *vel };
    }
    final_dmg = (final_dmg - hb.damage_sub).max(0.0) * hb.damage_mult;
    let is_arrow = matches!(cause, "arrow" | "trident");
    if let Some(ddmg) = mob.behavior.ender_dragon_part_damage_at(pos, attacker_pos, final_dmg, is_arrow, mob.max_health) {
        if ddmg < 0.01 { return HurtMobResult { applied: false, took_full: false, died: false, squirt_ink: false, infested_silverfish: 0, wake_silverfish: false, knock_vel: *vel }; }
        final_dmg = ddmg;
    }
    if let Some((e, d, a)) = hb.grant_self_effect { mob.add_effect(e, d, a); }
    if let Some(s) = mob.behavior.armadillo_state() { mob.armadillo_state = s; }
    if final_dmg <= 0.0 && amount == 0.0 {
        return HurtMobResult { applied: false, took_full: false, died: false, squirt_ink: false, infested_silverfish: 0, wake_silverfish: false, knock_vel: *vel };
    }

    mob.no_action_time = 0;
    if prof.archetype == MobArchetype::Guardian {
        mob.guardian_stroll_trigger = true;
    } else if let Some(w) = mob.wither.as_deref_mut() {
        w.on_hurt();
    }
    mob.health = (mob.health - final_dmg).max(0.0);
    if mob.sitting && rine_data::get().entities.list.get(mob.ty as usize).is_some_and(|e| matches!(e.name.as_str(), "wolf" | "parrot")) {
        mob.sitting = false;
    }

    if let Some(slot) = attacker_player_slot {
        mob.last_hurt_by = Some(MobTarget::Player(slot));
        mob.last_hurt_by_timestamp = tick as i32;
    }

    if took_full {
        mob.ambient_sound_time = -mobs::mob_sounds(mob.ty).ambient_interval;
    }

    if took_full && !matches!(cause, "fall" | "drown" | "on_fire" | "out_of_world" | "void") {
        if let Some(from) = attacker_pos {
            let mut xd = from[0] - pos[0];
            let mut zd = from[2] - pos[2];
            while xd * xd + zd * zd < 1.0E-5 {
                xd = (next_f32(&mut mob.rng) as f64 - next_f32(&mut mob.rng) as f64) * 0.01;
                zd = (next_f32(&mut mob.rng) as f64 - next_f32(&mut mob.rng) as f64) * 0.01;
            }
            let power = 0.4 * (1.0 - total_kb_res as f64).max(0.0);
            if power > 0.0 {
                let len = (xd * xd + zd * zd).sqrt();
                let (ux, uz) = (xd / len, zd / len);
                vel[0] = vel[0] * 0.5 - ux * power;
                if on_ground {
                    vel[1] = (vel[1] * 0.5 + power).min(0.4);
                }
                vel[2] = vel[2] * 0.5 - uz * power;
            }
        }
    }

    let squirt_ink = if prof.archetype == MobArchetype::AquaticSquid {
        if rine_data::get().entities.list.get(mob.ty as usize).is_some_and(|e| e.name == "glow_squid") {
            mob.dark_ticks = 100;
        }
        attacker_pos.is_some()
    } else {
        false
    };

    let infested_silverfish = if took_full
        && final_dmg > 0.0
        && mob.has_effect(crate::potion::EFF_INFESTED)
        && next_f32(&mut mob.rng) <= 0.1
    {
        1 + next_int(&mut mob.rng, 2) as u8
    } else {
        0
    };

    let died = if mob.health <= 0.0 && !mob.dead {
        if mob.behavior.ender_dragon_start_dying() {
            mob.health = 1.0;
            false
        } else {
            mob.dead = true;
            mob.death_time = 0;
            true
        }
    } else {
        false
    };

    HurtMobResult { applied: true, took_full, died, squirt_ink, infested_silverfish, wake_silverfish: hb.wake_silverfish, knock_vel: *vel }
}

/// Extra sprint/knockback impulse on an already-hurt mob.
pub fn knock_mob_dir(mob: &MobState, vel: &mut [f64; 3], on_ground: bool, power: f64, xd: f64, zd: f64) {
    let (_, _, kb_res, _) = equip::armor_stats(0.0, profile(mob.ty).knockback_resistance, mob.equip.as_deref(), "");
    let power = power * (1.0 - kb_res as f64).max(0.0);
    if power <= 0.0 {
        return;
    }
    let len = (xd * xd + zd * zd).sqrt();
    let (ux, uz) = if len < 1e-5 { (1.0, 0.0) } else { (xd / len, zd / len) };
    vel[0] = vel[0] * 0.5 - ux * power;
    if on_ground {
        vel[1] = (vel[1] * 0.5 + power).min(0.4);
    }
    vel[2] = vel[2] * 0.5 - uz * power;
}

/// Block friction helper matching `entity_data::friction_of` (`Block.getFriction`).
#[inline]
pub(crate) fn block_friction(block_id: u16) -> f32 {
    static LUT: OnceLock<Vec<f32>> = OnceLock::new();
    let t = LUT.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let mut v = vec![0.6_f32; b.blocks.len()];
        for (name, f) in [("ice", 0.98), ("packed_ice", 0.98), ("frosted_ice", 0.98), ("blue_ice", 0.989), ("slime_block", 0.8)] {
            if let Some(info) = b.block(name) {
                v[info.id as usize] = f;
            }
        }
        v
    });
    t.get(block_id as usize).copied().unwrap_or(0.6)
}

#[inline]
fn is_daytime(day_time: i64) -> bool {
    rine_world::systems::timeline::EnvironmentAttributeSystem::sample_bool(
        rine_world::DimensionId::Overworld,
        day_time,
        0.0,
        0.0,
        rine_world::systems::timeline::EnvironmentAttribute::MonstersBurn,
    )
}

#[inline]
fn powder_snow_state() -> u16 { static ST: OnceLock<u16> = OnceLock::new(); *ST.get_or_init(|| rine_data::get().blocks.default_state("minecraft:powder_snow")) }

#[inline]
fn move_relative(vel: &mut [f64; 3], speed: f32, xxa: f32, zza: f32, y_rot: f32) {
    let sq = xxa * xxa + zza * zza;
    if sq < 1.0E-7 {
        return;
    }
    let mut scale = speed;
    if sq > 1.0 {
        scale /= sq.sqrt();
    }
    let (ix, iz) = (xxa * scale, zza * scale);
    let rad = (y_rot.to_radians()) as f64;
    let s = rad.sin();
    let c = rad.cos();
    vel[0] += iz as f64 * (-s) + ix as f64 * c;
    vel[2] += iz as f64 * c + ix as f64 * s;
}

/// Runs one vanilla 26.3 tick for a `Kind::Mob` entity.
#[allow(clippy::too_many_arguments)]
fn try_random_teleport<L: BlockLookup>(cache: &mut L, pos: &mut [f64; 3], rng: &mut u64) -> bool {
    let tb = table();
    for _ in 0..16 {
        let tx = pos[0] + (next_f32(rng) as f64 - 0.5) * 64.0;
        let ty = (pos[1] + (next_int(rng, 64) - 32) as f64).clamp((MIN_Y + 2) as f64, (MAX_Y - 4) as f64);
        let tz = pos[2] + (next_f32(rng) as f64 - 0.5) * 64.0;
        let bx = tx.floor() as i32;
        let mut by = ty.floor() as i32;
        let bz = tz.floor() as i32;
        if !cache.is_chunk_loaded(bx >> 4, bz >> 4) {
            continue;
        }
        while by > MIN_Y + 1 && (tb.flags(cache.get_block(bx, by - 1, bz)) & path_type::PT_SOLID) == 0 {
            by -= 1;
        }
        if by <= MIN_Y + 1 {
            continue;
        }
        let s0 = cache.get_block(bx, by, bz);
        let s1 = cache.get_block(bx, by + 1, bz);
        let s2 = cache.get_block(bx, by + 2, bz);
        let ok = |st: u16| (tb.flags(st) & (path_type::PT_SOLID | path_type::PT_WATER | path_type::PT_LAVA)) == 0;
        if ok(s0) && ok(s1) && ok(s2) {
            *pos = [bx as f64 + 0.5, by as f64, bz as f64 + 0.5];
            return true;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub fn tick_mob(
    cache: &mut ChunkBlockCache<'_>,
    ent_idx: usize,
    eid: i32,
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    rot: &mut [f32; 2],
    on_ground: &mut bool,
    no_gravity: bool,
    glowing: bool,
    invulnerable: bool,
    removed: &mut bool,
    mob: &mut MobState,
    players: &PlayerIndex,
    mobs_grid: &MobSpatialGrid,
    tick: u64,
    day_time: i64,
    difficulty: u8,
    rules: MobRules,
    width: f64,
    height: f64,
    eye_height: f32,
) -> MobTickOut {
    let mut out = MobTickOut::default();
    let prof = profile(mob.ty);

    // 1. Peaceful despawn (`Monster.shouldDespawnInPeaceful`)
    if difficulty == 0 && !prof.category.is_friendly() {
        *removed = true;
        return out;
    }

    // 2. Vanilla death animation (20 ticks then POOF)
    if mob.dead {
        mob.death_time += 1;
        if mob.death_time >= 20 {
            *removed = true;
            out.poof = true;
        }
        return out;
    }

    // 3. Vanilla `Mob.checkDespawn` + Endermite 2400-tick lifetime
    let ent_info = &rine_data::get().entities.list[mob.ty as usize];
    let mob_name = ent_info.name.as_str();
    if mob_name == "endermite" && !mob.persistence_required && mob.no_action_time >= 2400 {
        *removed = true;
        return out;
    }
    if !mob.persistence_required
        && !prof.category.is_persistent()
        && systems::world_events::can_despawn_far_away(mob.ty, mob.persistence_required, mob.tamed, mob.behavior.is_from_bucket(), false)
    {
        if let Some(d2) = players.nearest_any_player_d2(rules.dim, *pos) {
            let max_d = prof.category.despawn_distance() as f64;
            if d2 > max_d * max_d {
                *removed = true;
                return out;
            }
            if d2 > 32.0 * 32.0 && mob.no_action_time > 600 && next_int(&mut mob.rng, 800) == 0 {
                *removed = true;
                return out;
            }
            if d2 <= 32.0 * 32.0 {
                mob.no_action_time = 0;
            }
        }
    }

    if mob.hurt_time > 0 {
        mob.hurt_time -= 1;
    }
    if mob.hurt_cooldown > 0 {
        mob.hurt_cooldown -= 1;
    }
    if mob.jump_ticks > 0 {
        mob.jump_ticks -= 1;
    }
    if mob.panic_ticks > 0 {
        mob.panic_ticks -= 1;
    }
    if mob.golem_cooldown > 0 {
        mob.golem_cooldown -= 1;
    }
    if mob.in_love > 0 {
        mob.in_love -= 1;
    }
    if mob.breed_cooldown > 0 {
        mob.breed_cooldown -= 1;
    }
    if mob.is_baby && prof.uses_age_nbt {
        mob.baby_age += 1;
        if mob.baby_age >= 0 {
            mob.is_baby = false;
        }
    }
    if prof.archetype == MobArchetype::AquaticSquid && mob.dark_ticks > 0 {
        mob.dark_ticks -= 1;
    }
    mob.no_action_time += 1;

    // 3b. Active mob potion effects (`MobEffectInstance.tickServer`)
    if let Some(fx) = mob.active_effects.as_deref_mut() {
        let fx_out = fx.tick(tick as i32);
        let empty = fx.list.is_empty();
        if fx_out.heal > 0.0 && mob.health < mob.max_health {
            mob.health = (mob.health + fx_out.heal).min(mob.max_health);
        }
        if fx_out.poison && mob.health > 1.0 && !invulnerable {
            let hr = hurt_mob(mob, *pos, vel, *on_ground, invulnerable, 1.0, "magic", None, None, tick);
            if hr.took_full && out.hurt_event.is_none() {
                out.hurt_event = Some("magic");
            }
        }
        if fx_out.wither && !invulnerable {
            let hr = hurt_mob(mob, *pos, vel, *on_ground, invulnerable, 1.0, "wither", None, None, tick);
            if hr.took_full && out.hurt_event.is_none() {
                out.hurt_event = Some("wither");
            }
            if hr.died {
                out.died = true;
                return out;
            }
        }
        if empty {
            mob.active_effects = None;
            mob.max_health = prof.max_health;
            if mob.health > mob.max_health {
                mob.health = mob.max_health;
            }
        }
    }

    // 4. Special archetype timers (Creeper, Chicken egg, Wither regen/invuln, Witch heal, Villager Iron Golem farm)
    if prof.archetype == MobArchetype::WitherBoss && difficulty == 0 {
        *removed = true;
        return out;
    }
    if !mob.no_ai {
        if prof.archetype == MobArchetype::Creeper {
            mob.old_swell = mob.swell;
            if mob.ignited { mob.swell_dir = 1; }
            mob.swell = (mob.swell + mob.swell_dir as i32).max(0);
            if mob.swell >= mob.max_swell {
                mob.swell = mob.max_swell;
                *removed = true;
                out.explode = Some(*pos);
                return out;
            }
        } else if prof.archetype == MobArchetype::Chicken && !mob.is_baby {
            mob.egg_time -= 1;
            if mob.egg_time <= 0 {
                out.lay_egg = true;
                mob.egg_time = 6000 + next_int(&mut mob.rng, 6000);
            }
        } else if prof.archetype == MobArchetype::WitherBoss {
            if let Some(w) = mob.wither.as_deref_mut() {
                let wout = wither::tick_wither_step(cache, w, eid, rules.dim, *pos, vel, rot, mob.y_body_rot, eye_height as f64, &mut mob.health, mob.max_health, mob.target, &mut mob.rng, players, mobs_grid, tick, difficulty, rules.mob_griefing);
                out.wither_spawn_explode = wout.spawn_explode;
                out.wither_spawn_sound = wout.spawn_sound;
                out.wither_break_blocks = wout.break_blocks;
                out.wither_side_shots = wout.side_shots;
            }
        } else if prof.archetype == MobArchetype::Villager && mob.golem_cooldown == 0 {
            let needed = if mob.panic_ticks > 0 && tick % 20 == 0 { 3 } else if tick % 200 == 0 { 5 } else { 0 };
            if needed > 0 {
                let mut nearby = 1usize;
                mobs_grid.for_each_in_radius(rules.dim, *pos, 10.0, ROLE_VILLAGER, eid, |_, _| nearby += 1);
                if nearby >= needed && mobs_grid.nearest_matching(rules.dim, *pos, 16.0, ROLE_IRON_GOLEM, 0, eid, None).is_none() {
                    out.summon_golem = true;
                    mob.golem_cooldown = 600;
                }
            }
        } else if mob_name == "elder_guardian" && ((tick as i64 + eid as i64) % 1200) == 0 {
            out.elder_effect = true;
        }
    }

    let tb = table();
    let bx = pos[0].floor() as i32;
    let by = pos[1].floor() as i32;
    let bz = pos[2].floor() as i32;
    let feet_st = cache.get_block(bx, by, bz);
    let feet_flags = tb.flags(feet_st);
    let fire_immune = ent_info.fire_immune || mob.active_effects.as_deref().is_some_and(|fx| fx.fire_resistance());
    let fluid = fluid::sample_entity_fluids(cache, *pos, width, height, eye_height as f64, !prof.no_gravity_travel);
    mob.in_water = fluid.in_water();
    mob.in_lava = fluid.in_lava();
    if mob.in_water {
        mob.fall_distance = 0.0;
    }
    if !prof.no_gravity_travel {
        fluid.apply_currents(vel, false);
    }

    // Water sensitivity (Enderman, Blaze, SnowGolem, Strider) + Enderman teleport out of water
    if prof.water_sensitive && mob.in_water {
        if prof.archetype == MobArchetype::Enderman {
            let _ = try_random_teleport(cache, pos, &mut mob.rng);
        }
        if tick % 20 == 0 && !invulnerable {
            let hr = hurt_mob(mob, *pos, vel, *on_ground, invulnerable, 1.0, "drown", None, None, tick);
            if hr.took_full {
                out.hurt_event = Some("drown");
            }
            if hr.died {
                out.died = true;
                return out;
            }
        }
    }

    // Fire / sunburn / void / drowning / aquatic dry-out environmental ticks
    if mob.in_lava && !fire_immune {
        mob.fire_ticks = 300;
        if !invulnerable && rules.fire_damage && tick % 10 == 0 {
            let hr = hurt_mob(mob, *pos, vel, *on_ground, invulnerable, 4.0, "lava", None, None, tick);
            if hr.took_full { out.hurt_event = Some("lava"); }
            if hr.died { out.died = true; return out; }
        }
    }
    let (is_day, raining_ow) = (is_daytime(day_time), rules.raining && rules.dim == rine_world::DimensionId::Overworld);
    let in_rain = raining_ow && {
        let ty_top = (pos[1] + height).floor() as i32;
        (cache.can_see_sky(bx, by, bz) && systems::fishing::is_raining_at(true, cache.biome_at(bx, by, bz), by, true))
            || (ty_top != by && cache.can_see_sky(bx, ty_top, bz) && systems::fishing::is_raining_at(true, cache.biome_at(bx, ty_top, bz), ty_top, true))
    };
    let ps_st = powder_snow_state();
    let in_powder_snow = ps_st != 0 && cache.get_block(bx, by, bz) == ps_st;
    // Vanilla `Entity.baseTick` + `Mob.isSunBurnTick` + `WeatherAttributes.RAIN`:
    if (mob.in_water || in_rain || in_powder_snow) && mob.fire_ticks > 0 { mob.fire_ticks = 0; }
    let sun_eligible = if mob_name == "zombie_nautilus" { mob.behavior.nautilus_burns_in_sun(equip::has_sun_helmet(mob.equip.as_deref()), rules.has_rider) } else { prof.burns_in_sun };
    if sun_eligible && rules.dim == rine_world::DimensionId::Overworld && is_day && !raining_ow && !mob.in_water && !in_rain && !in_powder_snow && cache.can_see_sky(bx, (pos[1] + eye_height as f64).floor() as i32, bz) {
        if next_f32(&mut mob.rng) * 30.0 < 1.2 {
            if equip::has_sun_helmet(mob.equip.as_deref()) {
                if let Some(ev) = mob.equip.as_deref_mut().and_then(|eq| equip::wear_sun_helmet(eq, &mut mob.rng)) { out.entity_event = Some(ev); }
            } else {
                mob.fire_ticks = mob.fire_ticks.max(160);
            }
        }
    }
    if mob.fire_ticks > 0 {
        mob.fire_ticks -= 1;
        if !fire_immune && (mob.fire_ticks % 20) == 0 && !invulnerable && rules.fire_damage {
            let hr = hurt_mob(mob, *pos, vel, *on_ground, invulnerable, 1.0, "on_fire", None, None, tick);
            if hr.took_full && out.hurt_event.is_none() { out.hurt_event = Some("on_fire"); }
            if hr.died { out.died = true; return out; }
        }
    }
    if prof.can_swim_only {
        if !mob.in_water {
            mob.air_supply = (mob.air_supply - 1).max(-20);
            // Vanilla: Fish/Guardians flop on land; Squid (`Squid.aiStep`) does NOT flop.
            if *on_ground && prof.archetype != MobArchetype::AquaticSquid {
                if prof.archetype == MobArchetype::Guardian {
                    vel[1] += 0.5;
                    vel[0] += (next_f32(&mut mob.rng) * 2.0 - 1.0) as f64 * 0.4;
                    vel[2] += (next_f32(&mut mob.rng) * 2.0 - 1.0) as f64 * 0.4;
                    rot[0] = next_f32(&mut mob.rng) * 360.0;
                } else {
                    vel[1] += 0.4;
                    vel[0] += (next_f32(&mut mob.rng) as f64 * 2.0 - 1.0) * 0.05;
                    vel[2] += (next_f32(&mut mob.rng) as f64 * 2.0 - 1.0) * 0.05;
                }
                *on_ground = false;
                let ms = mobs::mob_sounds(mob.ty);
                if let Some(flop) = ms.flop {
                    let pitch = mobs::voice_pitch(mob.is_baby, &mut mob.rng);
                    out.sound = Some((flop, ms.category, ms.volume, pitch));
                }
            }
            if mob.air_supply <= -20 {
                mob.air_supply = 0;
                if rules.drowning_damage {
                    let hr = hurt_mob(mob, *pos, vel, *on_ground, invulnerable, 2.0, "dry_out", None, None, tick);
                    if hr.took_full && out.hurt_event.is_none() {
                        out.hurt_event = Some("dry_out");
                    }
                    if hr.died {
                        out.died = true;
                        return out;
                    }
                }
            }
        } else {
            mob.air_supply = 300;
        }
    } else if fluid.eye_in_water && !fluid.eye_in_bubble_column && !prof.can_breathe_underwater && !mob.active_effects.as_deref().is_some_and(|fx| fx.water_breathing()) {
        mob.air_supply = (mob.air_supply - 1).max(-20);
        if mob.air_supply <= -20 {
            mob.air_supply = 0;
            if rules.drowning_damage {
                let hr = hurt_mob(mob, *pos, vel, *on_ground, invulnerable, 2.0, "drown", None, None, tick);
                if hr.took_full && out.hurt_event.is_none() {
                    out.hurt_event = Some("drown");
                }
                if hr.died {
                    out.died = true;
                    return out;
                }
            }
        }
    } else if mob.air_supply < 300 {
        mob.air_supply = (mob.air_supply + 4).min(300);
    }

    // Vanilla `Entity.isInWall` (suffocation) + `LivingEntity.aiStep` (powder snow freezing)
    if !invulnerable
        && !mob.dead
        && !systems::equip::is_suffocation_exempt(mob.ty)
        && systems::equip::is_in_wall_box(|x, y, z| cache.get_block(x, y, z), *pos, width, eye_height)
    {
        let hr = hurt_mob(mob, *pos, vel, *on_ground, invulnerable, 1.0, "in_wall", None, None, tick);
        if hr.took_full && out.hurt_event.is_none() { out.hurt_event = Some("in_wall"); }
        if hr.died { out.died = true; return out; }
    }
    let leather_worn = systems::equip::mob_has_freeze_immune_wearable(mob.equip.as_deref());
    let freeze_dmg = fluid::mob_tick_freezing(cache, *pos, feet_st, eye_height, mob_name, leather_worn, &mut mob.ticks_frozen, mob.fire_ticks > 0, tick, rules.freeze_damage);
    if freeze_dmg > 0.0 && !invulnerable {
        let hr = hurt_mob(mob, *pos, vel, *on_ground, invulnerable, freeze_dmg, "freeze", None, None, tick);
        if hr.took_full && out.hurt_event.is_none() { out.hurt_event = Some("freeze"); }
        if hr.died { out.died = true; return out; }
    }

    if pos[1] < (MIN_Y - 64) as f64 {
        let hr = hurt_mob(mob, *pos, vel, *on_ground, false, 4.0, "out_of_world", None, None, tick);
        if hr.took_full && out.hurt_event.is_none() {
            out.hurt_event = Some("out_of_world");
        }
        if hr.died {
            out.died = true;
            return out;
        }
    }

    // 5. Tiny velocity clamp (`LivingEntity.aiStep`: < 0.003 -> 0.0)
    for v in vel.iter_mut() {
        if v.abs() < 0.003 {
            *v = 0.0;
        }
    }

    // 5b. Vanilla `Mob.baseTick` ambient sound timer (silenced while Axolotl plays dead or Armadillo is scared)
    if out.sound.is_none() && !mob.no_ai && mob.armadillo_state == 0 && !mob.behavior.axolotl_is_playing_dead() {
        let cur = mob.ambient_sound_time;
        mob.ambient_sound_time = cur.saturating_add(1);
        if next_int(&mut mob.rng, 1000) < cur {
            let ms = mobs::mob_sounds(mob.ty);
            mob.ambient_sound_time = -ms.ambient_interval;
            let snd = if mob.in_water { ms.ambient_water.or(ms.ambient) } else { ms.ambient };
            if let Some(snd) = snd {
                let pitch = mobs::voice_pitch(mob.is_baby, &mut mob.rng);
                out.sound = Some((snd, ms.category, ms.volume, pitch));
            }
        }
    }

    // 5c. Per-species special vanilla mechanics (Bee sting death, Witch, Strider, Enderman, Conversions)
    match mob_name {
        "bee" => {
            if (mob.bee_flags & 0x04) != 0 {
                mob.sting_death_ticks -= 1;
                if mob.sting_death_ticks <= 0 {
                    mob.health = 0.0;
                    mob.dead = true;
                    out.died = true;
                    return out;
                }
            }
        }
        "enderman" => {
            mob.enderman_angry = mob.target.is_some();
        }
        "zombie" if fluid.eye_in_water => {
            mob.zombify_ticks += 1;
            if mob.zombify_ticks >= 600 {
                out.convert_to = Some(("drowned", "minecraft:entity.zombie.converted_to_drowned"));
                return out;
            }
        }
        "husk" if fluid.eye_in_water => {
            mob.zombify_ticks += 1;
            if mob.zombify_ticks >= 600 {
                out.convert_to = Some(("zombie", "minecraft:entity.husk.converted_to_zombie"));
                return out;
            }
        }
        "skeleton_horse" if mob.skeleton_trap => {
            if !mob.persistence_required {
                let t = mob.skeleton_trap_time;
                mob.skeleton_trap_time = t.saturating_add(1);
                if t >= 18000 {
                    out.discard = true;
                    return out;
                }
            }
            if !mob.no_ai && players.nearest_player(rules.dim, *pos, 10.0, false).is_some() {
                out.trigger_skeleton_trap = true;
            }
        }
        "villager" | "wandering_trader" => {
            if let Some(m) = mob.merchant.as_deref_mut() {
                if m.unhappy_counter > 0 {
                    m.unhappy_counter -= 1;
                }
                if m.is_wandering_trader {
                    // `WanderingTrader.maybeDespawn`
                    if m.trading_player.is_none() && m.despawn_delay > 0 {
                        m.despawn_delay -= 1;
                        if m.despawn_delay <= 0 {
                            out.discard = true;
                            return out;
                        }
                    }
                } else {
                    if let Some(u) = m.last_traded_player.take() {
                        m.gossips.add(u, crate::trading::GossipType::Trading, 2);
                        if out.entity_event.is_none() {
                            out.entity_event = Some(14);
                        }
                    }
                    crate::trading::maybe_decay_gossip(m, tick as i64);
                    let is_farmer = m.data.prof == crate::trading::PROF_FARMER;
                    mob.behavior.villager_set_farmer(is_farmer);
                    if !mob.is_baby && !mob.no_ai && tick.wrapping_add(eid as u64) % 40 == 0 {
                        out.villager_work = true;
                    }
                }
            }
        }
        _ => {}
    }

    // 5d. Deep species-specific behavior state machine (`MobBehavior::tick`)
    let in_rain_or_snow = raining_ow && cache.can_see_sky(bx, by + 1, bz);
    let player_standing_on_top = mob_name == "happy_ghast"
        && players.nearest(rules.dim, *pos, 5.0).is_some_and(|(p, _)| {
            p.pos[1] >= pos[1] + height - 0.3 && (p.pos[0] - pos[0]).abs() <= width * 0.6 && (p.pos[2] - pos[2]).abs() <= width * 0.6
        });
    if let Some(w) = mob.behavior.copper_golem_weather_state() {
        if i32::from(w) != mob.variant {
            mob.behavior.copper_golem_set_weather_state(mob.variant.clamp(0, 3) as u8);
        }
    }
    let bout = mob.behavior.tick(&mut behaviors::BehaviorTickCtx {
        lookup: cache, eid, dim: rules.dim, ty: mob.ty, mob_name, pos, vel, rot,
        y_head_rot: &mut mob.y_head_rot, y_body_rot: &mut mob.y_body_rot,
        on_ground, in_water: mob.in_water, in_lava: mob.in_lava,
        is_baby: mob.is_baby, no_ai: mob.no_ai,
        health: &mut mob.health, max_health: mob.max_health, air_supply: &mut mob.air_supply,
        variant: mob.variant, sheared: mob.sheared, tamed: mob.tamed, sitting: mob.sitting,
        in_love: &mut mob.in_love, age_locked: false, fire_ticks: mob.fire_ticks,
        hurt_time: mob.hurt_time, last_hurt_by: mob.last_hurt_by, target: &mut mob.target,
        rng: &mut mob.rng, nav: &mut mob.nav, move_ctrl: &mut mob.move_ctrl, look_ctrl: &mut mob.look_ctrl,
        players, mobs: mobs_grid, tick, day_time, difficulty,
        mob_griefing: rules.mob_griefing, in_nether: rules.in_nether, is_thundering: rules.is_thundering, height, width,
        persistence_required: mob.persistence_required, in_rain_or_snow,
        has_rider: rules.has_rider, player_standing_on_top,
    });
    if let Some(s) = mob.behavior.armadillo_state() { mob.armadillo_state = s; }
    if let Some(s) = mob.behavior.pufferfish_state() { mob.puff_state = s; }
    if let Some(c) = mob.behavior.strider_is_cold() { mob.strider_cold = c; }
    if let Some(w) = mob.behavior.copper_golem_weather_state() { mob.variant = i32::from(w); }
    if mob_name == "bee" { if mob.behavior.bee_has_nectar() { mob.bee_flags |= behaviors::passive::BEE_FLAG_HAS_NECTAR; } else { mob.bee_flags &= !behaviors::passive::BEE_FLAG_HAS_NECTAR; } }
    if let Some(snd) = bout.sound { out.sound = Some(snd); }
    if let Some(ev) = bout.entity_event { if out.entity_event.is_none() { out.entity_event = Some(ev); } }
    if let Some(conv) = bout.convert_to { out.convert_to = Some(conv); return out; }
    if bout.discard { out.discard = true; return out; }
    if let Some(alert) = bout.alert_others { out.alert_others = Some(alert); }
    if let Some((pslot, dmg)) = bout.attack_player { out.attack_player = Some((pslot, dmg, eid, *pos)); }
    if let Some((target_eid, dmg, up)) = bout.attack_mob { out.attack_mob = Some((target_eid, dmg, up, eid, *pos)); }
    if let Some((e, d, a)) = bout.grant_self_effect { mob.add_effect(e, d, a); }
    if bout.drop_item.is_some() { out.drop_item = bout.drop_item; }
    if bout.set_block.is_some() { out.set_block = bout.set_block; }
    if bout.grant_player_effect.is_some() { out.grant_player_effect = bout.grant_player_effect; }
    if bout.level_event.is_some() { out.level_event = bout.level_event; }
    if bout.enter_hive.is_some() { out.enter_hive = bout.enter_hive; }
    if bout.barter_complete { out.barter_complete = true; }
    if bout.explode_power.is_some() { out.explode_power = bout.explode_power; }
    if bout.dragon_breath_cloud.is_some() { out.dragon_breath_cloud = bout.dragon_breath_cloud; }
    if let Some(tp) = bout.dragon_fireball_target {
        let rad = (rot[0] as f64).to_radians();
        let start = [pos[0] + rad.sin() * 6.5, pos[1] + 1.0, pos[2] - rad.cos() * 6.5];
        let (dx, dy, dz) = (tp[0] - start[0], tp[1] + 0.5 - start[1], tp[2] - start[2]);
        let inv = 0.5 / (dx * dx + dy * dy + dz * dz).sqrt().max(1e-3);
        out.shot = Some(ProjectileShot::DragonFireball { start, vel: [dx * inv, dy * inv, dz * inv] });
    }
    if !bout.break_blocks.is_empty() { out.break_blocks = bout.break_blocks; }
    if bout.warden_darkness { out.warden_darkness = true; }
    if bout.warden_sonic_boom.is_some() { out.warden_sonic_boom = bout.warden_sonic_boom; }
    if bout.allay_drop.is_some() { out.allay_drop = bout.allay_drop; }
    if bout.copper_golem_sort { out.copper_golem_sort = true; }
    if let Some((dmg, cause)) = bout.hurt_self {
        if !invulnerable {
            let hr = hurt_mob(mob, *pos, vel, *on_ground, invulnerable, dmg, cause, None, None, tick);
            if hr.took_full && out.hurt_event.is_none() { out.hurt_event = Some(cause); }
            if hr.died { out.died = true; return out; }
        }
    }

    // 6. AI Decision & Control step (`Mob.serverAiStep`)
    mob.jumping = false;
    mob.zza = 0.0;
    mob.xxa = 0.0;
    let is_trading = mob.merchant.as_deref().is_some_and(|m| m.trading_player.is_some());
    if let Some(pslot) = mob.merchant.as_deref().and_then(|m| m.trading_player) {
        mob.nav.stop();
        if let Some(ps) = players.by_slot(pslot) {
            mob.look_ctrl.set_look_at(ps.pos[0], ps.pos[1] + 1.62, ps.pos[2], 30.0, 30.0);
        }
    }
    let creaking_frozen = prof.archetype == MobArchetype::Creaking && players.any_looking_at(rules.dim, *pos, 32.0);
    let armadillo_rolled = mob_name == "armadillo" && mob.armadillo_state == 2;
    if !mob.no_ai && !mob.sitting && !is_trading && !creaking_frozen && !armadillo_rolled && !bout.skip_goals && !(prof.archetype == MobArchetype::WitherBoss && mob.wither_invuln() > 0) {
        mob.nav.avoid_sun = prof.burns_in_sun && is_day && !raining_ow && !equip::has_sun_helmet(mob.equip.as_deref());
        let (weapon_dmg_bonus, _, _) = equip::mainhand_attack_bonus(mob.equip.as_deref());
        let (bow_power, _, _) = equip::bow_enchants(mob.equip.as_deref());
        let bow_power_bonus = if bow_power > 0 { 0.5 * (bow_power as f32) + 0.5 } else { 0.0 };
        let has_bow = equip::holds_bow(mob.equip.as_deref());
        let has_crossbow = equip::holds_crossbow(mob.equip.as_deref());
        let has_trident = equip::holds_trident(mob.equip.as_deref());
        let mut attack_player_out: Option<(usize, f32)> = None;
        let mut attack_mob_out: Option<(i32, f32, f32)> = None;
        let mut eat_start_out = false;
        let mut teleport_out: Option<[f64; 3]> = None;
        let mut blaze_charged_out: Option<bool> = None;
        let mut ghast_charging_out: Option<bool> = None;
        let mut crossbow_charging_out: Option<bool> = None;
        let mut goal_level_event: Option<(i32, [i32; 3], i32)> = None;
        let ghast_explosion_power = mob.behavior.ghast_explosion_power();
        let blaze_height_offset = mob.behavior.blaze_allowed_height_offset();
        let eye_y = pos[1] + eye_height as f64;
        {
            let mut gm = GoalMob {
                eid,
                ty: mob.ty,
                dim: rules.dim,
                pos: *pos,
                eye_y,
                width: width as f32,
                on_ground: *on_ground,
                in_water: mob.in_water,
                in_lava: mob.in_lava,
                is_baby: mob.is_baby,
                in_love: mob.in_love,
                tamed: mob.tamed,
                sitting: mob.sitting,
                owner_uuid: mob.owner_uuid,
                fire_ticks: mob.fire_ticks,
                difficulty,
                sky_darken: spawn::sky_darken(day_time),
                no_action_time: mob.no_action_time,
                mob_name,
                slime_size: mob.slime_size,
                weapon_dmg_bonus,
                bow_power_bonus,
                has_bow,
                has_crossbow,
                has_trident,
                prof,
                rng: &mut mob.rng,
                vel,
                y_rot: &mut rot[0],
                jumping: &mut mob.jumping,
                squid_swim_vec: &mut mob.squid_swim_vec,
                target: &mut mob.target,
                last_hurt_by: mob.last_hurt_by,
                last_hurt_timestamp: mob.last_hurt_by_timestamp,
                swell_dir: &mut mob.swell_dir,
                panic_ticks: &mut mob.panic_ticks,
                shulker_peek: &mut mob.shulker_peek,
                guardian_attack_target: &mut mob.guardian_attack_target,
                guardian_stroll_trigger: &mut mob.guardian_stroll_trigger,
                entity_event_out: &mut out.entity_event,
                move_ctrl: &mut mob.move_ctrl,
                look_ctrl: &mut mob.look_ctrl,
                nav: &mut mob.nav,
                attack_player_out: &mut attack_player_out,
                attack_mob_out: &mut attack_mob_out,
                shot_out: &mut out.shot,
                eat_block_out: &mut out.eat_block,
                eat_start_out: &mut eat_start_out,
                teleport_out: &mut teleport_out,
                trample_egg_out: &mut out.trample_egg,
                alert_others_out: &mut out.alert_others,
                ghast_explosion_power,
                blaze_height_offset,
                blaze_charged_out: &mut blaze_charged_out,
                ghast_charging_out: &mut ghast_charging_out,
                crossbow_charging_out: &mut crossbow_charging_out,
                level_event_out: &mut goal_level_event,
            };
            tick_selector(&mut mob.targets, &mut gm, cache, players, mobs_grid, tick, is_day);
            tick_selector(&mut mob.goals, &mut gm, cache, players, mobs_grid, tick, is_day);
        }
        if let Some(c) = blaze_charged_out { mob.behavior.blaze_set_charged(c); }
        if let Some(c) = ghast_charging_out { mob.behavior.ghast_set_charging(c); }
        if let Some(c) = crossbow_charging_out { mob.behavior.set_charging_crossbow(c); }
        if prof.archetype == MobArchetype::Shulker { mob.behavior.shulker_set_peek(mob.shulker_peek); }
        if goal_level_event.is_some() && out.level_event.is_none() { out.level_event = goal_level_event; }

        if eat_start_out && out.entity_event.is_none() {
            out.entity_event = Some(10); // EntityEvent.EAT_GRASS
        }
        if out.eat_block.is_some() {
            mob.sheared = false;
            if mob.is_baby && mob.baby_age < 0 {
                mob.baby_age = (mob.baby_age + 1200).min(0);
                if mob.baby_age >= 0 {
                    mob.is_baby = false;
                }
            }
        }
        if let Some(tp) = teleport_out {
            *pos = tp;
            *vel = [0.0; 3];
            mob.fall_distance = 0.0;
            mob.nav.stop();
        }
        let atk_delta = mob.active_effects.as_deref().map_or(0.0, |fx| fx.attack_damage_delta())
            + (mob.eff_attack_damage(prof) - prof.attack_damage);
        if let Some((pslot, dmg)) = attack_player_out {
            out.attack_player = Some((pslot, (dmg + atk_delta).max(0.0), eid, *pos));
        }
        if let Some((target_eid, dmg, up_launch)) = attack_mob_out {
            out.attack_mob = Some((target_eid, (dmg + atk_delta).max(0.0), up_launch, eid, *pos));
        }

        let base_move_speed = mob.eff_movement_speed(prof);
        let step_h = mob.eff_step_height(prof);
        if prof.archetype != MobArchetype::Shulker && prof.archetype != MobArchetype::AquaticSquid {
            let eff_speed = mob.active_effects.as_deref().map_or(1.0, |fx| fx.speed_multiplier());
            mob.nav.tick(*pos, width as f32, base_move_speed * eff_speed, &mut mob.move_ctrl);
            if let Some(sb) = mob.nav.take_pending_block_change().or_else(|| mob.nav.step_doors(cache, *pos, prof.can_open_doors)) {
                if out.set_block.is_none() { out.set_block = Some(sb); }
            }
            out.path_req = mob.nav.build_request(ent_idx, rules.dim, *pos, width as f32, height as f32, prof);

            let baby_speed = if mob.is_baby { prof.baby_speed_mult } else { 1.0 };
            let land_mult = if !mob.in_water { prof.land_speed_mult } else { 1.0 };
            let cold_mult = if mob.strider_cold { 0.66 } else { 1.0 };
            let slow_mult = if mob.slowness_ticks > 0 {
                mob.slowness_ticks -= 1;
                0.4
            } else {
                1.0
            };
            let move_speed = (base_move_speed * baby_speed * land_mult * cold_mult * slow_mult * eff_speed * bout.speed_mult.unwrap_or(1.0)
                + systems::equip::freeze_speed_penalty(mob.ticks_frozen))
                .max(0.0);
            if prof.archetype == MobArchetype::Guardian {
                tick_guardian_move_control(mob, eid, tick, *pos, vel, &mut rot[0], move_speed);
            } else {
                mob.move_ctrl.tick(
                    cache,
                    *pos,
                    &mut rot[0],
                    width as f32,
                    move_speed,
                    step_h,
                    *on_ground,
                    mob.in_water || mob.in_lava,
                    &mut mob.zza,
                    &mut mob.xxa,
                    &mut mob.speed,
                    &mut mob.jumping,
                );
            }
        }
        if prof.archetype != MobArchetype::AquaticSquid {
            let nav_active = !mob.nav.is_done();
            mob.look_ctrl.tick([pos[0], eye_y, pos[2]], &mut mob.y_head_rot, mob.y_body_rot, &mut rot[1], nav_active);
            if prof.archetype == MobArchetype::Guardian && mob.guardian_attack_target != 0 {
                rot[0] = mob.y_head_rot;
            }
        }
    }

    // 6b. Exact vanilla `Squid.aiStep` tentacle propulsion cycle
    if prof.archetype == MobArchetype::AquaticSquid {
        mob.tentacle_movement += mob.tentacle_speed;
        if mob.tentacle_movement > std::f32::consts::TAU {
            mob.tentacle_movement -= std::f32::consts::TAU;
            if next_int(&mut mob.rng, 10) == 0 {
                mob.tentacle_speed = 1.0 / (next_f32(&mut mob.rng) + 1.0) * 0.2;
            }
            out.entity_event = Some(19); // EntityEvent.SQUID_ANIM_SYNCH
        }
        if mob.in_water {
            if mob.tentacle_movement < std::f32::consts::PI {
                let scale = mob.tentacle_movement / std::f32::consts::PI;
                if scale > 0.75 && !mob.no_ai {
                    vel[0] = mob.squid_swim_vec[0] as f64;
                    vel[1] = mob.squid_swim_vec[1] as f64;
                    vel[2] = mob.squid_swim_vec[2] as f64;
                }
            } else {
                vel[0] *= 0.9;
                vel[1] *= 0.9;
                vel[2] *= 0.9;
            }
            let target_yaw = -(vel[0].atan2(vel[2]).to_degrees() as f32);
            mob.y_body_rot += control::wrap_degrees(target_yaw - mob.y_body_rot) * 0.1;
            rot[0] = mob.y_body_rot;
            mob.y_head_rot = mob.y_body_rot;
        } else {
            let yd = if no_gravity { vel[1] } else { vel[1] - 0.08 };
            *vel = [0.0, yd * 0.98_f32 as f64, 0.0];
        }
    }

    // 7. Jump trigger (`LivingEntity.aiStep`)
    if mob.jumping {
        if mob.in_water || mob.in_lava {
            vel[1] += if mob.nav.is_done() && prof.can_swim_only { 0.03999999910593033 } else { 0.04 };
        } else if *on_ground && mob.jump_ticks == 0 {
            let jf = fluid::block_jump_factor(cache, *pos) as f64;
            let base_jump = if mob_name == "magma_cube" {
                mob.eff_jump_strength() + (mob.slime_size as f64) * 0.1
            } else {
                mob.eff_jump_strength()
            };
            vel[1] = base_jump * jf;
            mob.jump_ticks = 10;
        }
    } else {
        mob.jump_ticks = 0;
    }

    // 8. Vanilla physics (`LivingEntity.travel`)
    let prev_pos = *pos;
    let step_h_f64 = mob.eff_step_height(prof) as f64;

    if bout.skip_physics {
        // Resting/anchored behavior controls position & velocity directly.
    } else if prof.archetype == MobArchetype::Shulker {
        *vel = [0.0; 3];
    } else if prof.archetype == MobArchetype::AquaticSquid {
        // Exact vanilla `Squid.travel`: only `move(MoverType.SELF, deltaMovement)` (no generic fluid drag).
        let (_delta, hcol) = crate::game::entity::move_box_cached(cache, pos, vel, rot[0], width, height, on_ground, step_h_f64);
        mob.horizontal_collision = hcol;
    } else if prof.archetype == MobArchetype::Vex {
        pos[0] += vel[0];
        pos[1] += vel[1];
        pos[2] += vel[2];
        vel[0] *= 0.91;
        vel[1] *= 0.91;
        vel[2] *= 0.91;
    } else if mob.in_water && !prof.no_gravity_travel {
        let wme = mob.eff_water_movement_efficiency().clamp(0.0, 1.0);
        let swim_accel = if prof.can_swim_only { 0.04 } else { 0.02 + (mob.speed - 0.02).max(0.0) * wme };
        move_relative(vel, swim_accel, mob.xxa, mob.zza, rot[0]);
        let (_delta, hcol) = crate::game::entity::move_box_cached(cache, pos, vel, rot[0], width, height, on_ground, step_h_f64);
        mob.horizontal_collision = hcol;
        let slow = if prof.can_swim_only { 0.9_f64 } else { (0.8_f64 + (0.546 - 0.8) * (wme as f64) * 0.0).max(0.8_f64 + 0.1_f64 * (wme as f64)) };
        vel[0] *= slow;
        vel[1] = if prof.can_swim_only { vel[1] * 0.9 } else { (vel[1] - 0.02) * 0.8 };
        vel[2] *= slow;
        if prof.archetype == MobArchetype::Guardian && !mob.guardian_moving && mob.target.is_none() {
            vel[1] -= 0.005;
        }
    } else if mob.in_lava && !prof.no_gravity_travel {
        move_relative(vel, 0.02, mob.xxa, mob.zza, rot[0]);
        let (_delta, hcol) = crate::game::entity::move_box_cached(cache, pos, vel, rot[0], width, height, on_ground, step_h_f64);
        mob.horizontal_collision = hcol;
        vel[0] *= 0.5;
        vel[1] = (vel[1] - 0.02) * 0.5;
        vel[2] *= 0.5;
    } else {
        let on_climbable = (feet_flags & PT_CLIMBABLE) != 0 || (prof.archetype == MobArchetype::Spider && mob.climbing);
        let blk_below = cache.get_block(bx, (pos[1] - 0.500001).floor() as i32, bz);
        let friction = if *on_ground {
            (block_friction(rine_data::get().blocks.state(blk_below).block) * mob.eff_friction_modifier()).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let friction_factor = if *on_ground {
            if friction > 0.6 {
                mob.speed * (0.21600002 / (friction * friction * friction))
            } else {
                mob.speed
            }
        } else {
            0.02
        };
        if !mob.no_ai && !prof.no_gravity_travel {
            move_relative(vel, friction_factor, mob.xxa, mob.zza, rot[0]);
        }
        if on_climbable {
            mob.fall_distance = 0.0;
            vel[0] = vel[0].clamp(-0.15, 0.15);
            vel[2] = vel[2].clamp(-0.15, 0.15);
            vel[1] = vel[1].max(-0.15);
        }
        let prev_ground = *on_ground;
        let pre_vel_y = vel[1];
        let (delta, hcol) = crate::game::entity::move_box_cached(cache, pos, vel, rot[0], width, height, on_ground, step_h_f64);
        mob.horizontal_collision = hcol;
        // Exact vanilla `LivingEntity.handleRelativeFrictionAndCalculateMovement`: climb upward after `move` on collision/jump.
        if (mob.horizontal_collision || mob.jumping) && on_climbable {
            vel[1] = 0.2;
        }
        if !*on_ground && vel[1] < 0.0 && matches!(prof.archetype, MobArchetype::Chicken | MobArchetype::Blaze) {
            vel[1] *= 0.6;
        }
        let effect_pos = [pos[0].floor() as i32, (pos[1] - 0.2).floor() as i32, pos[2].floor() as i32];
        if *on_ground && !mob.dead && out.sound.is_none() {
            let hdist = (delta[0] * delta[0] + delta[2] * delta[2]).sqrt() as f32;
            if hdist > 1e-4 {
                mob.step_dist += hdist * 0.6;
                if mob.step_dist >= 1.0 {
                    mob.step_dist -= 1.0;
                    if let Some(snd) = mobs::block_step_sound(cache.get_block(effect_pos[0], effect_pos[1], effect_pos[2])) { out.sound = Some((snd, mobs::mob_sounds(mob.ty).category, 0.15, 1.0)); }
                }
            }
        }
        let effect_state = cache.get_block(effect_pos[0], effect_pos[1], effect_pos[2]);
        if *on_ground && !prev_ground {
            let safe = mob.eff_safe_fall_distance(prof) as f64;
            let fall_dist = mob.fall_distance;
            let (eff_fall, dmg_mult, cause) = match fluid::fluid_table().fall_kind(effect_state) {
                fluid::BlockFallKind::Slime => (fall_dist, 0.0_f32, "fall"),
                fluid::BlockFallKind::Hay => (fall_dist, 0.2_f32, "fall"),
                fluid::BlockFallKind::Honey => {
                    if out.entity_event.is_none() {
                        out.entity_event = Some(54); // EntityEvent.HONEY_JUMP
                    }
                    if out.sound.is_none() {
                        out.sound = Some(("minecraft:block.honey_block.slide", 7, 1.0, 1.0));
                    }
                    (fall_dist, 0.2_f32, "fall")
                }
                fluid::BlockFallKind::PowderSnow => (fall_dist, 0.0_f32, "fall"),
                fluid::BlockFallKind::HalfFall => (fall_dist * 0.5, 1.0_f32, "fall"),
                fluid::BlockFallKind::Stalagmite => (fall_dist + 2.5, 2.0_f32, "stalagmite"),
                fluid::BlockFallKind::Farmland => (fall_dist, 1.0_f32, "fall"),
                fluid::BlockFallKind::Normal => (fall_dist, 1.0_f32, "fall"),
            };
            let attr_fall_mult = mob.eff_fall_damage_multiplier().max(0.0);
            if dmg_mult > 0.0
                && attr_fall_mult > 0.0
                && !prof.fall_immune
                && !mob.active_effects.as_deref().is_some_and(|fx| fx.slow_falling())
                && eff_fall > safe
                && !mob.in_water
                && rules.fall_damage
            {
                let raw_dmg = ((eff_fall - safe) * (dmg_mult * attr_fall_mult) as f64).ceil() as f32;
                if raw_dmg > 0.0 {
                    let hr = hurt_mob(mob, *pos, vel, *on_ground, invulnerable, raw_dmg, cause, None, None, tick);
                    if hr.took_full && out.hurt_event.is_none() {
                        out.hurt_event = Some(cause);
                    }
                    if hr.died {
                        out.died = true;
                    }
                }
                if prof.archetype == MobArchetype::Creeper && !mob.dead {
                    mob.swell = (mob.swell + (fall_dist * 1.5) as i32).min(mob.max_swell - 5);
                }
            }
            mob.fall_distance = 0.0;
        } else if delta[1] < 0.0 && !mob.in_water {
            mob.fall_distance -= delta[1];
        } else if delta[1] >= 0.0 && *on_ground {
            mob.fall_distance = 0.0;
        }

        let gravity = if no_gravity || prof.no_gravity_travel { 0.0 } else { mob.eff_gravity() };
        // Vanilla 26.3 `Entity.restituteMovementAfterCollisions` (SlimeBlock, BedBlock, ShelfMushroomBlock, or `minecraft:bounciness`)
        if !mob.dead && *on_ground {
            if let Some((bounce_vy, play_shelf)) = fluid::restitute_vertical_bounce(
                effect_state,
                pre_vel_y,
                delta[1],
                gravity,
                0.98_f32 as f64,
                true,
                false,
            ) {
                vel[1] = bounce_vy;
                if play_shelf && out.sound.is_none() {
                    out.sound = Some(("minecraft:block.shelf_mushroom.bounce", 4, 1.0, 1.0));
                }
            } else {
                let bounciness = mob.eff_bounciness();
                if bounciness > 0.0 && pre_vel_y < -0.1 {
                    vel[1] = -pre_vel_y * (bounciness as f64);
                }
            }
            fluid::apply_slime_step_on(effect_state, vel, false);
        }
        let air_drag = if *on_ground { 1.0 } else { mob.eff_air_drag_modifier() as f64 };
        let drag = ((friction * 0.91) as f64 * air_drag).clamp(0.0, 1.0);
        vel[0] *= drag;
        vel[1] = if prof.no_gravity_travel { vel[1] * 0.91 } else { (vel[1] - gravity) * 0.98_f32 as f64 };
        vel[2] *= drag;
        // Exact vanilla `Spider.tick()`: update climbing flag from this tick's horizontalCollision after `super.tick()`.
        if prof.archetype == MobArchetype::Spider {
            mob.climbing = mob.horizontal_collision;
        }
    }

    if prof.archetype == MobArchetype::SnowGolem && rules.mob_griefing && *on_ground && tick % 4 == 0 {
        let sx = pos[0].floor() as i32;
        let sy = pos[1].floor() as i32;
        let sz = pos[2].floor() as i32;
        if cache.get_block(sx, sy, sz) == 0 && (tb.flags(cache.get_block(sx, sy - 1, sz)) & path_type::PT_SOLID) != 0 {
            out.place_snow = Some([sx, sy, sz]);
        }
    }

    // 8b. Vanilla inside-block & step-on hazards (`LivingEntity.java:3792` -> `applyEffectsFromBlocks`)
    if prof.archetype != MobArchetype::Shulker {
        out.bubble_surface_pos = fluid::apply_bubble_column_effects(cache, prev_pos, *pos, width, height, fluid::BubbleMode::Standard, vel, Some(&mut mob.fall_distance)).above_pos;
    }
    let berry_immune = matches!(mob_name, "fox" | "bee");
    let wither_immune = matches!(mob_name, "wither" | "wither_skeleton");
    let cobweb_immune = prof.archetype == MobArchetype::Spider || prof.archetype == MobArchetype::WitherBoss;
    let hz = fluid::sample_block_hazards(cache, *pos, prev_pos, width, height, *on_ground, fire_immune, berry_immune, wither_immune, cobweb_immune);
    if hz.ground_speed_factor < 1.0 && *on_ground {
        vel[0] *= hz.ground_speed_factor;
        vel[2] *= hz.ground_speed_factor;
    }
    if let Some(sm) = hz.stuck_mul {
        mob.fall_distance = 0.0; // Entity.makeStuckInBlock resets fallDistance
        vel[0] *= sm[0];
        vel[1] *= sm[1];
        vel[2] *= sm[2];
    }
    if hz.in_powder_snow && mob.fire_ticks > 0 {
        mob.fire_ticks = 0; // PowderSnowBlock.entityInside extinguishes fire
        if rules.mob_griefing {
            out.melt_powder_snow = hz.powder_snow_pos;
        }
    }
    if fluid::try_honey_slide(cache, *pos, vel, width, height, *on_ground) {
        mob.fall_distance = 0.0;
        if next_int(&mut mob.rng, 5) == 0 {
            if out.sound.is_none() {
                out.sound = Some(("minecraft:block.honey_block.slide", 7, 1.0, 1.0));
            }
            if out.entity_event.is_none() {
                out.entity_event = Some(53); // EntityEvent.HONEY_SLIDE
            }
        }
    }
    if hz.set_fire_ticks > mob.fire_ticks {
        mob.fire_ticks = hz.set_fire_ticks;
    }
    if hz.damage > 0.0 && !invulnerable {
        let allow_dmg = match hz.cause {
            "in_fire" | "campfire" | "hot_floor" => rules.fire_damage,
            _ => true,
        };
        if allow_dmg {
            let hr = hurt_mob(mob, *pos, vel, *on_ground, invulnerable, hz.damage, hz.cause, None, None, tick);
            if hr.took_full && out.hurt_event.is_none() {
                out.hurt_event = Some(hz.cause);
            }
            if hr.died {
                out.died = true;
                return out;
            }
        }
    }

    // 9. Update body rotation (`BodyRotationControl.clientTick`; Squid manages y_body_rot directly in aiStep)
    if prof.archetype != MobArchetype::AquaticSquid {
        mob.body_ctrl.tick(pos[0] - prev_pos[0], pos[2] - prev_pos[2], rot[0], mob.y_head_rot, &mut mob.y_body_rot);
    }

    // 10. Diff synched metadata (zero alloc if unchanged)
    let cur_flags = mob.shared_flags(glowing);
    let cur_hp = mob.health.max(0.0);
    let flags_dirty = cur_flags != mob.sent_shared_flags;
    let hp_dirty = (cur_hp - mob.sent_health).abs() > 1e-4;
    let swell_dirty = prof.archetype == MobArchetype::Creeper && mob.swell_dir != mob.sent_swell_dir;
    let climb_dirty = prof.archetype == MobArchetype::Spider && mob.climbing != mob.sent_climbing;
    let peek_dirty = prof.archetype == MobArchetype::Shulker && mob.shulker_peek != mob.sent_shulker_peek;
    let g_moving_dirty = prof.archetype == MobArchetype::Guardian && mob.guardian_moving != mob.sent_guardian_moving;
    let g_target_dirty = prof.archetype == MobArchetype::Guardian && mob.guardian_attack_target != mob.sent_guardian_attack_target;
    let wither_dirty = mob.wither.as_deref().is_some_and(wither::is_meta_dirty);
    let baby_dirty = prof.baby_meta_idx != 0 && mob.is_baby != mob.sent_is_baby;
    let dark_dirty = mob_name == "glow_squid" && mob.dark_ticks != mob.sent_dark_ticks;
    let cur_vhash = mob.variant_meta_hash();
    let variant_dirty = cur_vhash != mob.sent_variant_hash;

    if flags_dirty || hp_dirty || swell_dirty || climb_dirty || peek_dirty || g_moving_dirty || g_target_dirty || wither_dirty || baby_dirty || dark_dirty || variant_dirty {
        let mut b = out::Meta::new(eid);
        if flags_dirty { b = b.byte(0, cur_flags); mob.sent_shared_flags = cur_flags; }
        if hp_dirty { b = b.float(9, cur_hp); mob.sent_health = cur_hp; }
        if swell_dirty { b = b.varint(16, i32::from(mob.swell_dir)); mob.sent_swell_dir = mob.swell_dir; }
        if climb_dirty { b = b.byte(16, mob.climbing as u8); mob.sent_climbing = mob.climbing; }
        if peek_dirty { b = b.byte(17, mob.shulker_peek); mob.sent_shulker_peek = mob.shulker_peek; }
        if g_moving_dirty { b = b.boolean(16, mob.guardian_moving); mob.sent_guardian_moving = mob.guardian_moving; }
        if g_target_dirty { b = b.varint(17, mob.guardian_attack_target); mob.sent_guardian_attack_target = mob.guardian_attack_target; }
        if wither_dirty { if let Some(w) = mob.wither.as_deref_mut() { b = wither::write_dirty_meta(w, b); } }
        if baby_dirty { b = b.boolean(prof.baby_meta_idx, mob.is_baby); mob.sent_is_baby = mob.is_baby; }
        if dark_dirty { b = b.varint(18, mob.dark_ticks); mob.sent_dark_ticks = mob.dark_ticks; }
        if variant_dirty { let (nb, _) = mob.write_variant_metadata(b, false); b = nb; mob.sent_variant_hash = cur_vhash; }
        out.meta_frame = Some(out::frame(b.finish()));
    }
    if let Some(eq) = mob.equip.as_deref_mut() {
        if let Some(pkt) = equip::take_dirty_equipment_packet(eid, eq) { out.equip_frame = Some(out::frame(pkt)); }
    }
    out
}

/// Applies solved path to a mob's navigation state.
pub fn apply_path(mob: &mut MobState, pos: [f64; 3], res: Option<PathResult>) { mob.nav.apply_path(res, pos); }
/// Vanilla loot drops for all 90 mob types on death.
pub fn mob_drops(ty: u16, rng: &mut u64) -> Vec<Stack> { drops::mob_drops_full(ty, rng, false, true, 1) }
/// Vanilla loot drops with fire/player/slime-size context.
pub fn mob_drops_ctx(ty: u16, rng: &mut u64, on_fire: bool, killed_by_player: bool, slime_size: u8) -> Vec<Stack> {
    drops::mob_drops_full_with_looting(ty, rng, on_fire, killed_by_player, slime_size, 0)
}
/// Vanilla loot drops with fire/player/slime-size/looting context.
pub fn mob_drops_ctx_with_looting(ty: u16, rng: &mut u64, on_fire: bool, killed_by_player: bool, slime_size: u8, looting_lvl: i32) -> Vec<Stack> {
    drops::mob_drops_full_with_looting(ty, rng, on_fire, killed_by_player, slime_size, looting_lvl)
}

#[cfg(test)]
#[path = "systems/tests.rs"]
mod bench;
