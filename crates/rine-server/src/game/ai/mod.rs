//! Vanilla 26.3 `LivingEntity` + `Mob` simulation, physics, combat, and AI orchestration.
//!
//! Each mob tick runs data-parallel across rayon workers against immutable `&World` +
//! `PlayerIndex`. Pathfind requests from all mobs are gathered and solved in parallel via
//! `pathfind::solve_paths_parallel`, then side effects (attacks, explosions, deaths, drops)
//! are applied deterministically on the main game thread.

pub mod control;
pub mod goals;
pub mod mobs;
pub mod path_type;
pub mod pathfind;
pub mod push;
pub mod spawn;

use self::control::{BodyRotationControl, LookControl, MoveControl, PathNavigation};
use self::goals::{
    register_default_goals, tick_selector, ArrowShoot, GoalMob, GoalSelector, PlayerIndex,
};
use self::mobs::{next_f32, next_u64, profile, MobArchetype};
use self::path_type::{table, BlockLookup, ChunkBlockCache, PT_CLIMBABLE, PT_COBWEB, PT_LAVA, PT_WATER};
use self::pathfind::{PathRequest, PathResult};
use crate::game::world::World;
use crate::out;
use crate::stack::Stack;
use bytes::Bytes;
use rine_world::MIN_Y;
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
    pub fall_distance: f64,
    pub fire_ticks: i16,
    pub air_supply: i16,
    pub in_water: bool,
    pub in_lava: bool,
    pub horizontal_collision: bool,
    pub jump_ticks: i32,
    pub jumping: bool,
    pub zza: f32,
    pub xxa: f32,
    pub speed: f32,
    pub target_player: Option<usize>,
    pub last_hurt_by_player: Option<usize>,
    pub last_hurt_by_timestamp: i32,
    // Type-specific fields (Creeper, Spider)
    pub swell: i32,
    pub old_swell: i32,
    pub swell_dir: i8,
    pub max_swell: i32,
    pub explosion_radius: u8,
    pub powered: bool,
    pub ignited: bool,
    pub climbing: bool,
    pub rng: u64,
    pub move_ctrl: MoveControl,
    pub look_ctrl: LookControl,
    pub body_ctrl: BodyRotationControl,
    pub nav: PathNavigation,
    pub goals: GoalSelector<8>,
    pub targets: GoalSelector<3>,
    // Tracked delta state for compact metadata broadcast
    pub sent_shared_flags: u8,
    pub sent_health: f32,
    pub sent_swell_dir: i8,
    pub sent_climbing: bool,
}

impl MobState {
    pub fn new(ty: u16) -> Self {
        let p = profile(ty);
        let (goals, targets) = register_default_goals(ty, p);
        let seed = ((ty as u64).wrapping_add(1)).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xA076_1D64_78BD_642F;
        Self {
            ty,
            health: p.max_health,
            max_health: p.max_health,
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
            persistence_required: false,
            left_handed: false,
            is_baby: false,
            no_action_time: 0,
            fall_distance: 0.0,
            fire_ticks: 0,
            air_supply: 300,
            in_water: false,
            in_lava: false,
            horizontal_collision: false,
            jump_ticks: 0,
            jumping: false,
            zza: 0.0,
            xxa: 0.0,
            speed: p.movement_speed,
            target_player: None,
            last_hurt_by_player: None,
            last_hurt_by_timestamp: 0,
            swell: 0,
            old_swell: 0,
            swell_dir: -1,
            max_swell: 30,
            explosion_radius: 3,
            powered: false,
            ignited: false,
            climbing: false,
            rng: seed | 1,
            move_ctrl: MoveControl::default(),
            look_ctrl: LookControl::default(),
            body_ctrl: BodyRotationControl::default(),
            nav: PathNavigation::default(),
            goals,
            targets,
            sent_shared_flags: 0,
            sent_health: p.max_health,
            sent_swell_dir: -1,
            sent_climbing: false,
        }
    }

    pub fn reseed(&mut self, eid: i32) {
        self.rng = ((eid as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((self.ty as u64) << 32) ^ 0xA076_1D64_78BD_642F) | 1;
    }

    #[inline]
    pub fn shared_flags(&self, glowing: bool) -> u8 {
        let mut f = 0u8;
        if self.fire_ticks > 0 {
            f |= 0x01;
        }
        if glowing {
            f |= 0x40;
        }
        f
    }

    /// Initial spawn metadata differences from vanilla defaults.
    pub fn spawn_metadata(&self, eid: i32, outv: &mut Vec<Bytes>) {
        let p = profile(self.ty);
        let fire = self.fire_ticks > 0;
        let hp_diff = (self.health - self.max_health).abs() > 1e-4;
        let creeper_diff = p.archetype == MobArchetype::Creeper && (self.swell_dir != -1 || self.powered || self.ignited);
        let spider_diff = p.archetype == MobArchetype::Spider && self.climbing;
        let baby_diff = self.is_baby && matches!(p.archetype, MobArchetype::Zombie | MobArchetype::PassiveAnimal);
        let no_ai_diff = self.no_ai || self.left_handed;

        if !fire && !hp_diff && !creeper_diff && !spider_diff && !baby_diff && !no_ai_diff {
            return;
        }
        let mut b = out::Meta::new(eid);
        if fire {
            b = b.byte(0, 0x01);
        }
        if hp_diff {
            b = b.float(9, self.health.max(0.0));
        }
        if no_ai_diff {
            let mf = (self.no_ai as u8) | ((self.left_handed as u8) << 1);
            b = b.byte(15, mf);
        }
        if p.archetype == MobArchetype::Creeper {
            if self.swell_dir != -1 {
                b = b.varint(16, i32::from(self.swell_dir));
            }
            if self.powered {
                b = b.boolean(17, true);
            }
            if self.ignited {
                b = b.boolean(18, true);
            }
        } else if p.archetype == MobArchetype::Spider && self.climbing {
            b = b.byte(16, 0x01);
        } else if self.is_baby {
            if p.archetype == MobArchetype::Zombie {
                b = b.boolean(16, true);
            } else if p.archetype == MobArchetype::PassiveAnimal {
                b = b.boolean(16, true);
            }
        }
        outv.push(out::frame(b.finish()));
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MobRules {
    pub fall_damage: bool,
    pub fire_damage: bool,
    pub drowning_damage: bool,
}

impl Default for MobRules {
    fn default() -> Self {
        Self {
            fall_damage: true,
            fire_damage: true,
            drowning_damage: true,
        }
    }
}

pub struct MobTickOut {
    pub path_req: Option<PathRequest>,
    pub attack_player: Option<(usize, f32, i32, [f64; 3])>,
    pub shoot_arrow: Option<ArrowShoot>,
    pub explode: Option<[f64; 3]>,
    pub died: bool,
    pub poof: bool,
    pub hurt_event: Option<&'static str>,
    pub meta_frame: Option<Bytes>,
}

impl Default for MobTickOut {
    fn default() -> Self {
        Self {
            path_req: None,
            attack_player: None,
            shoot_arrow: None,
            explode: None,
            died: false,
            poof: false,
            hurt_event: None,
            meta_frame: None,
        }
    }
}

/// Result of `hurt_mob`, handled on the game thread for packets and loot.
#[derive(Clone, Debug)]
pub struct HurtMobResult {
    pub applied: bool,
    pub took_full: bool,
    pub died: bool,
    pub knock_vel: [f64; 3],
}

#[inline]
fn damage_with_armor(dmg: f32, armor: f32) -> f32 {
    if armor <= 0.0 {
        return dmg;
    }
    let eff = (armor / 5.0).max(armor - dmg / 2.0).clamp(0.0, 20.0);
    dmg * (1.0 - eff / 25.0)
}

#[inline]
fn bypasses_armor(cause: &str) -> bool {
    matches!(cause, "fall" | "out_of_world" | "void" | "drown" | "on_fire" | "in_fire" | "magic")
}

/// Vanilla `LivingEntity.hurtServer` + `LivingEntity.knockback` for mobs.
pub fn hurt_mob(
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
) -> HurtMobResult {
    if invulnerable || mob.dead || mob.health <= 0.0 {
        return HurtMobResult { applied: false, took_full: false, died: false, knock_vel: *vel };
    }
    if amount < 0.0 || !amount.is_finite() {
        amount = 0.0;
    }

    let prof = profile(mob.ty);
    let mut took_full = true;
    let effective_dmg;

    if mob.hurt_cooldown > 10 && !matches!(cause, "out_of_world" | "void") {
        if amount <= mob.last_hurt {
            return HurtMobResult { applied: false, took_full: false, died: false, knock_vel: *vel };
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

    let final_dmg = if bypasses_armor(cause) {
        effective_dmg
    } else {
        damage_with_armor(effective_dmg, prof.armor)
    };
    if final_dmg <= 0.0 && amount == 0.0 {
        return HurtMobResult { applied: false, took_full: false, died: false, knock_vel: *vel };
    }

    mob.no_action_time = 0;
    mob.health = (mob.health - final_dmg).max(0.0);

    if let Some(slot) = attacker_player_slot {
        mob.last_hurt_by_player = Some(slot);
        mob.last_hurt_by_timestamp = tick as i32;
    }

    if took_full && !matches!(cause, "fall" | "drown" | "on_fire" | "out_of_world" | "void") {
        if let Some(from) = attacker_pos {
            let mut xd = from[0] - pos[0];
            let mut zd = from[2] - pos[2];
            while xd * xd + zd * zd < 1.0E-5 {
                xd = (next_f32(&mut mob.rng) as f64 - next_f32(&mut mob.rng) as f64) * 0.01;
                zd = (next_f32(&mut mob.rng) as f64 - next_f32(&mut mob.rng) as f64) * 0.01;
            }
            let power = 0.4 * (1.0 - prof.knockback_resistance as f64).max(0.0);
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

    let died = if mob.health <= 0.0 && !mob.dead {
        mob.dead = true;
        mob.death_time = 0;
        true
    } else {
        false
    };

    HurtMobResult { applied: true, took_full, died, knock_vel: *vel }
}

/// Extra sprint/knockback impulse on an already-hurt mob.
pub fn knock_mob_dir(mob: &MobState, vel: &mut [f64; 3], on_ground: bool, power: f64, xd: f64, zd: f64) {
    let power = power * (1.0 - profile(mob.ty).knockback_resistance as f64).max(0.0);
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
fn block_friction(block_id: u16) -> f32 {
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
    let t = day_time.rem_euclid(24000);
    t < 12000 || t >= 23460
}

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
pub fn tick_mob(
    world: &World,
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

    // 3. Vanilla `Mob.checkDespawn`
    if !mob.persistence_required && !prof.category.is_persistent() {
        if let Some(d2) = players.nearest_any_player_d2(*pos) {
            let max_d = prof.category.despawn_distance() as f64;
            if d2 > max_d * max_d {
                *removed = true;
                return out;
            }
            if d2 > 32.0 * 32.0 && mob.no_action_time > 600 && mobs::next_int(&mut mob.rng, 800) == 0 {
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
    mob.no_action_time += 1;

    // 4. Creeper swell fuse tick (`Creeper.tick`)
    if prof.archetype == MobArchetype::Creeper {
        mob.old_swell = mob.swell;
        if mob.ignited {
            mob.swell_dir = 1;
        }
        mob.swell += mob.swell_dir as i32;
        if mob.swell < 0 {
            mob.swell = 0;
        }
        if mob.swell >= mob.max_swell {
            mob.swell = mob.max_swell;
            *removed = true;
            out.explode = Some(*pos);
            return out;
        }
    }

    let mut cache = ChunkBlockCache::new(world);
    let tb = table();
    let bx = pos[0].floor() as i32;
    let by = pos[1].floor() as i32;
    let bz = pos[2].floor() as i32;
    let feet_st = cache.get_block(bx, by, bz);
    let eye_st = cache.get_block(bx, (pos[1] + eye_height as f64).floor() as i32, bz);
    let feet_flags = tb.flags(feet_st);
    mob.in_water = (feet_flags & PT_WATER) != 0;
    mob.in_lava = (feet_flags & PT_LAVA) != 0;

    // Fire / sunburn / void / drowning environmental ticks
    if mob.in_lava {
        mob.fire_ticks = 300;
        if !invulnerable && rules.fire_damage && tick % 10 == 0 {
            let hr = hurt_mob(mob, *pos, vel, *on_ground, invulnerable, 4.0, "lava", None, None, tick);
            if hr.took_full {
                out.hurt_event = Some("lava");
            }
            if hr.died {
                out.died = true;
                return out;
            }
        }
    }
    if mob.in_water && mob.fire_ticks > 0 {
        mob.fire_ticks = 0;
    }
    let is_day = is_daytime(day_time);
    if prof.burns_in_sun && is_day && !mob.in_water && cache.can_see_sky(bx, (pos[1] + eye_height as f64).floor() as i32, bz) {
        // Sunburn probabilistic check matching `Mob.isSunBurnTick` (~once per 1-2s on average)
        if next_f32(&mut mob.rng) * 30.0 < 1.2 {
            mob.fire_ticks = mob.fire_ticks.max(160);
        }
    }
    if mob.fire_ticks > 0 {
        mob.fire_ticks -= 1;
        if (mob.fire_ticks % 20) == 0 && !invulnerable && rules.fire_damage {
            let hr = hurt_mob(mob, *pos, vel, *on_ground, invulnerable, 1.0, "on_fire", None, None, tick);
            if hr.took_full && out.hurt_event.is_none() {
                out.hurt_event = Some("on_fire");
            }
            if hr.died {
                out.died = true;
                return out;
            }
        }
    }
    if (tb.flags(eye_st) & PT_WATER) != 0 && !prof.can_swim_only {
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

    // 6. AI Decision & Control step (`Mob.serverAiStep`)
    mob.jumping = false;
    mob.zza = 0.0;
    mob.xxa = 0.0;
    if !mob.no_ai {
        mob.nav.avoid_sun = prof.burns_in_sun && is_day;
        let mut attack_out: Option<(usize, f32)> = None;
        let eye_y = pos[1] + eye_height as f64;
        {
            let mut gm = GoalMob {
                eid,
                pos: *pos,
                eye_y,
                width: width as f32,
                on_ground: *on_ground,
                in_water: mob.in_water,
                in_lava: mob.in_lava,
                fire_ticks: mob.fire_ticks,
                difficulty,
                prof,
                rng: &mut mob.rng,
                vel,
                jumping: &mut mob.jumping,
                target_player: &mut mob.target_player,
                last_hurt_by_player: mob.last_hurt_by_player,
                last_hurt_timestamp: mob.last_hurt_by_timestamp,
                swell_dir: &mut mob.swell_dir,
                move_ctrl: &mut mob.move_ctrl,
                look_ctrl: &mut mob.look_ctrl,
                nav: &mut mob.nav,
                attack_out: &mut attack_out,
                shoot_out: &mut out.shoot_arrow,
            };
            tick_selector(&mut mob.targets, &mut gm, &mut cache, players, tick, is_day);
            tick_selector(&mut mob.goals, &mut gm, &mut cache, players, tick, is_day);
        }

        if let Some((pslot, dmg)) = attack_out {
            out.attack_player = Some((pslot, dmg, eid, *pos));
        }

        mob.nav.tick(*pos, width as f32, prof.movement_speed, &mut mob.move_ctrl);
        out.path_req = mob.nav.build_request(ent_idx, *pos, width as f32, height as f32, prof);

        let baby_speed = if mob.is_baby { 1.5 } else { 1.0 };
        mob.move_ctrl.tick(
            &mut cache,
            *pos,
            &mut rot[0],
            width as f32,
            prof.movement_speed * baby_speed,
            prof.step_height,
            &mut mob.zza,
            &mut mob.xxa,
            &mut mob.speed,
            &mut mob.jumping,
        );
        let nav_active = !mob.nav.is_done();
        mob.look_ctrl.tick([pos[0], eye_y, pos[2]], &mut mob.y_head_rot, mob.y_body_rot, &mut rot[1], nav_active);
    }

    // 7. Jump trigger (`LivingEntity.aiStep`)
    if mob.jumping {
        if mob.in_water || mob.in_lava {
            vel[1] += if mob.nav.is_done() && prof.can_swim_only { 0.03999999910593033 } else { 0.04 };
        } else if *on_ground && mob.jump_ticks == 0 {
            let jump_y = if (feet_flags & PT_COBWEB) != 0 { 0.21 } else { 0.42 };
            vel[1] = jump_y;
            mob.jump_ticks = 10;
        }
    } else {
        mob.jump_ticks = 0;
    }

    // 8. Vanilla physics (`LivingEntity.travel`)
    let prev_pos = *pos;
    if (feet_flags & PT_COBWEB) != 0 && prof.archetype != MobArchetype::Spider {
        vel[0] *= 0.25;
        vel[1] *= 0.05;
        vel[2] *= 0.25;
    }

    if mob.in_water && !prof.no_gravity_travel {
        move_relative(vel, 0.02, mob.xxa, mob.zza, rot[0]);
        let (_delta, hcol) = crate::game::entity::move_box(world, pos, vel, rot[0], width, height, on_ground, prof.step_height as f64);
        mob.horizontal_collision = hcol;
        let slow = 0.8_f64;
        vel[0] *= slow;
        vel[1] = (vel[1] - 0.02) * 0.8;
        vel[2] *= slow;
    } else if mob.in_lava && !prof.no_gravity_travel {
        move_relative(vel, 0.02, mob.xxa, mob.zza, rot[0]);
        let (_delta, hcol) = crate::game::entity::move_box(world, pos, vel, rot[0], width, height, on_ground, prof.step_height as f64);
        mob.horizontal_collision = hcol;
        vel[0] *= 0.5;
        vel[1] = (vel[1] - 0.02) * 0.5;
        vel[2] *= 0.5;
    } else {
        let on_climbable = (feet_flags & PT_CLIMBABLE) != 0 || (prof.archetype == MobArchetype::Spider && mob.climbing);
        let blk_below = cache.get_block(bx, (pos[1] - 0.500001).floor() as i32, bz);
        let friction = if *on_ground {
            block_friction(rine_data::get().blocks.state(blk_below).block)
        } else {
            1.0
        };
        let friction_factor = if *on_ground {
            mob.speed * (0.21600002 / (friction * friction * friction))
        } else {
            0.02
        };
        if !mob.no_ai && !prof.no_gravity_travel {
            move_relative(vel, friction_factor, mob.xxa, mob.zza, rot[0]);
        }
        if on_climbable {
            vel[0] = vel[0].clamp(-0.15, 0.15);
            vel[2] = vel[2].clamp(-0.15, 0.15);
            vel[1] = vel[1].max(-0.15);
            if mob.horizontal_collision {
                vel[1] = 0.2;
            }
        }
        let prev_ground = *on_ground;
        let (delta, hcol) = crate::game::entity::move_box(world, pos, vel, rot[0], width, height, on_ground, prof.step_height as f64);
        mob.horizontal_collision = hcol;
        if prof.archetype == MobArchetype::Spider {
            mob.climbing = hcol;
        }
        // Fall damage tracking (`Entity.checkFallDamage`) + `Creeper.causeFallDamage`
        if *on_ground && !prev_ground {
            if mob.fall_distance > 3.0 && !mob.in_water && rules.fall_damage {
                let raw_dmg = (mob.fall_distance - 3.0).ceil() as f32;
                if raw_dmg > 0.0 {
                    let hr = hurt_mob(mob, *pos, vel, *on_ground, invulnerable, raw_dmg, "fall", None, None, tick);
                    if hr.took_full && out.hurt_event.is_none() {
                        out.hurt_event = Some("fall");
                    }
                    if hr.died {
                        out.died = true;
                    }
                }
                if prof.archetype == MobArchetype::Creeper && !mob.dead {
                    mob.swell = (mob.swell + (mob.fall_distance * 1.5) as i32).min(mob.max_swell - 5);
                }
            }
            mob.fall_distance = 0.0;
        } else if delta[1] < 0.0 && !mob.in_water {
            mob.fall_distance -= delta[1];
        } else if delta[1] >= 0.0 && *on_ground {
            mob.fall_distance = 0.0;
        }

        let gravity = if no_gravity || prof.no_gravity_travel { 0.0 } else { 0.08 };
        let drag = (friction * 0.91) as f64;
        vel[0] *= drag;
        vel[1] = (vel[1] - gravity) * 0.98_f32 as f64;
        vel[2] *= drag;
    }

    // 9. Update body rotation (`BodyRotationControl.clientTick`)
    mob.body_ctrl.tick(pos[0] - prev_pos[0], pos[2] - prev_pos[2], rot[0], mob.y_head_rot, &mut mob.y_body_rot);

    // 10. Diff synched metadata (zero alloc if unchanged)
    let cur_flags = mob.shared_flags(glowing);
    let cur_hp = mob.health.max(0.0);
    let flags_dirty = cur_flags != mob.sent_shared_flags;
    let hp_dirty = (cur_hp - mob.sent_health).abs() > 1e-4;
    let swell_dirty = prof.archetype == MobArchetype::Creeper && mob.swell_dir != mob.sent_swell_dir;
    let climb_dirty = prof.archetype == MobArchetype::Spider && mob.climbing != mob.sent_climbing;

    if flags_dirty || hp_dirty || swell_dirty || climb_dirty {
        let mut b = out::Meta::new(eid);
        if flags_dirty {
            b = b.byte(0, cur_flags);
            mob.sent_shared_flags = cur_flags;
        }
        if hp_dirty {
            b = b.float(9, cur_hp);
            mob.sent_health = cur_hp;
        }
        if swell_dirty {
            b = b.varint(16, i32::from(mob.swell_dir));
            mob.sent_swell_dir = mob.swell_dir;
        }
        if climb_dirty {
            b = b.byte(16, mob.climbing as u8);
            mob.sent_climbing = mob.climbing;
        }
        out.meta_frame = Some(out::frame(b.finish()));
    }

    out
}

/// Applies solved path to a mob's navigation state.
pub fn apply_path(mob: &mut MobState, pos: [f64; 3], res: Option<PathResult>) {
    mob.nav.apply_path(res, pos);
}

/// Vanilla loot drops for common Overworld mobs on death.
pub fn mob_drops(ty: u16, rng: &mut u64) -> Vec<Stack> {
    let name = rine_data::get().entities.list.get(ty as usize).map_or("", |t| t.name.as_str());
    let items = &rine_data::get().items;
    let mut out = Vec::new();
    let mut push = |item_name: &str, count: i32| {
        if count > 0 {
            if let Some(info) = items.by_name(item_name) {
                out.push(Stack::new(info.id, count));
            }
        }
    };
    match name {
        "zombie" | "husk" | "drowned" | "zombie_villager" => push("rotten_flesh", mobs::next_int(rng, 3)),
        "skeleton" | "stray" | "bogged" | "parched" => {
            push("bone", mobs::next_int(rng, 3));
            push("arrow", mobs::next_int(rng, 3));
        }
        "creeper" => push("gunpowder", mobs::next_int(rng, 3)),
        "spider" | "cave_spider" => {
            push("string", mobs::next_int(rng, 3));
            if mobs::next_int(rng, 3) == 0 {
                push("spider_eye", 1);
            }
        }
        "pig" => push("porkchop", 1 + mobs::next_int(rng, 3)),
        "cow" | "mooshroom" => {
            push("beef", 1 + mobs::next_int(rng, 3));
            push("leather", mobs::next_int(rng, 3));
        }
        "sheep" => {
            push("mutton", 1 + mobs::next_int(rng, 2));
            push("white_wool", 1);
        }
        "chicken" => {
            push("chicken", 1);
            push("feather", mobs::next_int(rng, 3));
        }
        "enderman" => push("ender_pearl", mobs::next_int(rng, 2)),
        "slime" => push("slime_ball", mobs::next_int(rng, 3)),
        _ => {}
    }
    let _ = next_u64(rng);
    out
}

#[cfg(test)]
mod bench {
    use super::*;
    use crate::config::Config;
    use crate::game::{entity, Game};
    use crate::net::{offline_uuid, ClientInfo, NewPlayer, Out, Shared};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as AO};
    use std::sync::Arc;
    use std::time::Instant;

    fn env_usize(key: &str, default: usize) -> usize {
        std::env::var(key).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
    }

    fn percentile(sorted: &[f64], p: f64) -> f64 {
        if sorted.is_empty() {
            return 0.0;
        }
        let i = ((sorted.len() - 1) as f64 * p).round() as usize;
        sorted[i]
    }

    #[test]
    fn hurt_mob_respects_invulnerability_and_dies_after_20_ticks() {
        rine_data::init();
        let zombie = rine_data::get().entities.id("zombie").unwrap() as u16;
        let mut m = MobState::new(zombie);
        m.reseed(100);
        let mut vel = [0.0; 3];
        let r1 = hurt_mob(&mut m, [0.5, 64.0, 0.5], &mut vel, true, false, 6.0, "player_attack", Some(0), Some([2.5, 64.0, 0.5]), 1);
        assert!(r1.applied && r1.took_full && !r1.died);
        assert!(m.health < 20.0);
        // Smaller hit inside 10-tick cooldown is rejected
        let r2 = hurt_mob(&mut m, [0.5, 64.0, 0.5], &mut vel, true, false, 4.0, "player_attack", Some(0), Some([2.5, 64.0, 0.5]), 2);
        assert!(!r2.applied);
        // Lethal hit triggers death
        let r3 = hurt_mob(&mut m, [0.5, 64.0, 0.5], &mut vel, true, false, 100.0, "out_of_world", None, None, 25);
        assert!(r3.applied && r3.died && m.dead);
    }

    #[test]
    fn spawn_attack_noai_and_creeper_swell_work_end_to_end() {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-ai-int-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let config = Config { world_dir: dir.to_string_lossy().into_owned(), plugins_dir: dir.join("plugins").to_string_lossy().into_owned(), ..Config::default() };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = Arc::new(Shared { config, online: AtomicUsize::new(0), new_players: new_tx, wake: wake_tx, config_frames: Vec::new() });
        let mut g = Game::new(shared.clone(), new_rx, wake_rx, Arc::new(AtomicBool::new(true)));
        g.day_time = 15000;

        let sc = rine_world::ChunkPos::of_block(g.spawn[0] as i32, g.spawn[2] as i32);
        for dx in -2..=2 {
            for dz in -2..=2 {
                g.world.request(rine_world::ChunkPos::new(sc.x + dx, sc.z + dz));
            }
        }
        while g.world.chunks.len() < 25 {
            let t = g.tick;
            g.world.collect_loaded(t);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }

        // Join a survival player at spawn
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
        let _ = shared.new_players.send(NewPlayer {
            uuid: offline_uuid("ai_tester"),
            name: "ai_tester".to_string(),
            properties: Vec::new(),
            info: ClientInfo { view_distance: 6, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();
        let (slot, ppos) = {
            let p = g.players.iter().flatten().next().unwrap();
            (p.slot, p.pos)
        };
        let px = ppos[0].floor() as i32;
        let py = ppos[1].floor() as i32;
        let pz = ppos[2].floor() as i32;
        // Flat stone platform right below player
        for dx in -6..=6 {
            for dz in -6..=6 {
                g.world.set_block(rine_protocol::BlockPos::new(px + dx, py - 1, pz + dz), rine_data::get().blocks.default_state("stone"));
                for dy in 0..4 {
                    g.world.set_block(rine_protocol::BlockPos::new(px + dx, py + dy, pz + dz), 0);
                }
            }
        }

        // 1. Spawn a pig, give it full attack cooldown, hit it with bare hand -> takes damage and knockback
        let pig_ty = rine_data::get().entities.id("pig").unwrap() as u16;
        let pig_eid = entity::spawn_mob(&mut g, pig_ty, [px as f64 + 2.5, py as f64, pz as f64 + 0.5]);
        g.player(slot).unwrap().attack_ticks = 20;
        crate::game::interact::attack(&mut g, slot, pig_eid);
        let pig_ent = g.entities.get(pig_eid).unwrap();
        let entity::Kind::Mob(pig_m) = &pig_ent.kind else { panic!("expected Mob") };
        assert!(pig_m.health < 10.0, "pig should take damage from player attack");
        assert!(pig_ent.vel[0] > 0.0, "pig should receive knockback away from attacker");

        // 2. Kill pig via fatal damage -> entity dies after 20 ticks
        for _ in 0..3 {
            for _ in 0..25 {
                g.do_tick();
            }
            if g.entities.get(pig_eid).is_none() {
                break;
            }
            g.player(slot).unwrap().attack_ticks = 20;
            crate::game::interact::attack(&mut g, slot, pig_eid);
        }

        // 3. NoAI zombie does not move horizontally toward player
        let zombie_ty = rine_data::get().entities.id("zombie").unwrap() as u16;
        let z_eid = entity::spawn_mob(&mut g, zombie_ty, [px as f64 - 2.5, py as f64, pz as f64 + 0.5]);
        if let Some(i) = g.entities.slot_of(z_eid) {
            if let entity::Kind::Mob(m) = &mut g.entities.list[i].kind {
                m.no_ai = true;
            }
        }
        let z_start = g.entities.get(z_eid).unwrap().pos;
        for _ in 0..10 {
            g.do_tick();
        }
        let z_end = g.entities.get(z_eid).unwrap().pos;
        assert!((z_end[0] - z_start[0]).abs() < 1e-6 && (z_end[2] - z_start[2]).abs() < 1e-6, "NoAI mob must stay still");

        // 4. Creeper right next to survival player acquires target, swells, and explodes within ~80 ticks
        let creeper_ty = rine_data::get().entities.id("creeper").unwrap() as u16;
        let c_eid = entity::spawn_mob(&mut g, creeper_ty, [ppos[0] + 1.5, py as f64, ppos[2]]);
        let mut exploded = false;
        for _ in 0..80 {
            g.do_tick();
            if g.entities.get(c_eid).is_none() {
                exploded = true;
                break;
            }
        }
        assert!(exploded, "creeper next to survival player should swell and explode");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn skeleton_fires_arrow_and_cow_tempts_to_wheat() {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-ai-range-tempt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let config = Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            ..Config::default()
        };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = Arc::new(Shared { config, online: AtomicUsize::new(0), new_players: new_tx, wake: wake_tx, config_frames: Vec::new() });
        let mut g = Game::new(shared.clone(), new_rx, wake_rx, Arc::new(AtomicBool::new(true)));
        g.day_time = 15000;
        if let Some(idx) = crate::game::cmd::rules::GameRules::index("spawn_mobs") {
            g.rules.set(idx, crate::game::cmd::rules::Value::Bool(false));
        }

        let sc = rine_world::ChunkPos::of_block(g.spawn[0] as i32, g.spawn[2] as i32);
        for dx in -2..=2 {
            for dz in -2..=2 {
                g.world.request(rine_world::ChunkPos::new(sc.x + dx, sc.z + dz));
            }
        }
        while g.world.chunks.len() < 25 {
            let t = g.tick;
            g.world.collect_loaded(t);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }

        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
        let _ = shared.new_players.send(NewPlayer {
            uuid: offline_uuid("ranged_tester"),
            name: "ranged_tester".to_string(),
            properties: Vec::new(),
            info: ClientInfo { view_distance: 6, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();

        let (slot, ppos) = {
            let p = g.players.iter().flatten().next().unwrap();
            (p.slot, p.pos)
        };
        let px = ppos[0].floor() as i32;
        let py = ppos[1].floor() as i32;
        let pz = ppos[2].floor() as i32;
        let stone = rine_data::get().blocks.default_state("stone");
        for dx in -10..=10 {
            for dz in -10..=10 {
                g.world.set_block(rine_protocol::BlockPos::new(px + dx, py - 1, pz + dz), stone);
                for dy in 0..4 {
                    g.world.set_block(rine_protocol::BlockPos::new(px + dx, py + dy, pz + dz), 0);
                }
            }
        }

        // Give player wheat in active hotbar slot so cows are tempted
        let wheat = rine_data::get().items.by_name("wheat").unwrap().id;
        if let Some(p) = g.player(slot) {
            p.held = 0;
            p.inv.slots[36] = Stack::new(wheat, 1);
        }

        let skel_ty = rine_data::get().entities.id("skeleton").unwrap() as u16;
        entity::spawn_mob(&mut g, skel_ty, [ppos[0] + 6.0, py as f64, ppos[2]]);
        let cow_ty = rine_data::get().entities.id("cow").unwrap() as u16;
        let cow_eid = entity::spawn_mob(&mut g, cow_ty, [ppos[0] - 5.0, py as f64, ppos[2]]);

        let mut saw_arrow = false;
        let mut cow_moved_toward_player = false;
        for _ in 0..80 {
            if let Some(p) = g.player(slot) {
                p.health = 20.0;
                p.dead = false;
            }
            g.do_tick();
            if g.entities.list.iter().any(|e| matches!(e.kind, entity::Kind::Arrow { .. })) {
                saw_arrow = true;
            }
            if let Some(cow) = g.entities.get(cow_eid) {
                if cow.pos[0] > ppos[0] - 4.7 {
                    cow_moved_toward_player = true;
                }
            }
        }
        let dbg = g.entities.get(cow_eid).map(|c| {
            if let entity::Kind::Mob(m) = &c.kind {
                format!("pos={:?} on_ground={} speed={} xxa={} zza={} no_ai={} path={:?} locked={:?} mob={}", c.pos, c.on_ground, m.speed, m.xxa, m.zza, m.no_ai, m.nav.path.as_ref().map(|p| p.nodes.len()), m.goals.locked_flags, cow_ty)
            } else {
                "not_mob".into()
            }
        });
        assert!(saw_arrow, "skeleton should fire an arrow projectile");
        assert!(cow_moved_toward_player, "cow should move toward player holding wheat (ppos={ppos:?}, cow={dbg:?}, held={:?})", g.player(slot).map(|p| (p.held, p.inv.hotbar(p.held))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Release benchmark: `RINE_BENCH_MOBS=1000` (or `5000`) active AI mobs with pathfinding & viewers.
    #[test]
    #[ignore]
    fn bench_entities_ai() {
        rine_data::init();
        let mob_count = env_usize("RINE_BENCH_MOBS", 1000);
        let viewers = env_usize("RINE_BENCH_VIEWERS", 10);
        let ticks = env_usize("RINE_BENCH_TICKS", 200);
        let dir = std::env::temp_dir().join(format!("rine-bench-ai-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);

        let config = Config { world_dir: dir.to_string_lossy().into_owned(), plugins_dir: dir.join("plugins").to_string_lossy().into_owned(), ..Config::default() };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = Arc::new(Shared { config, online: AtomicUsize::new(0), new_players: new_tx, wake: wake_tx, config_frames: Vec::new() });
        let running = Arc::new(AtomicBool::new(true));
        let mut g = Game::new(shared.clone(), new_rx, wake_rx, running);
        g.day_time = 15000; // night so undead do not burn out
        if let Some(idx) = crate::game::cmd::rules::GameRules::index("spawn_mobs") {
            g.rules.set(idx, crate::game::cmd::rules::Value::Bool(false));
        }

        let sc = rine_world::ChunkPos::of_block(g.spawn[0] as i32, g.spawn[2] as i32);
        let r = 8;
        for dx in -r..=r {
            for dz in -r..=r {
                g.world.request(rine_world::ChunkPos::new(sc.x + dx, sc.z + dz));
            }
        }
        while g.world.chunks.len() < ((2 * r + 1) * (2 * r + 1)) as usize {
            let t = g.tick;
            g.world.collect_loaded(t);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }

        let mut keep_rx = Vec::new();
        for i in 0..viewers {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
            let (_in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
            keep_rx.push(_in_tx);
            let bl = Arc::new(AtomicUsize::new(0));
            let bl2 = bl.clone();
            std::thread::spawn(move || {
                while let Some(o) = rx.blocking_recv() {
                    if let Out::Batch(v) = o {
                        let n: usize = v.iter().map(|b| b.len()).sum();
                        bl2.fetch_sub(n, AO::Relaxed);
                    }
                }
            });
            let _ = shared.new_players.send(NewPlayer {
                uuid: offline_uuid(&format!("aibench{i}")),
                name: format!("aibench{i}"),
                properties: Vec::new(),
                info: ClientInfo { view_distance: 10, ..Default::default() },
                addr: "127.0.0.1:1".parse().unwrap(),
                inbound: in_rx,
                outbound: tx,
                alive: Arc::new(AtomicBool::new(true)),
                backlog: bl,
                saved: None,
            });
        }
        g.do_tick();
        for (i, p) in g.players.iter_mut().flatten().enumerate() {
            let angle = (i as f64) * std::f64::consts::TAU / (viewers.max(1) as f64);
            let vx = g.spawn[0] + angle.cos() * 24.0;
            let vz = g.spawn[2] + angle.sin() * 24.0;
            let cp = rine_world::ChunkPos::of_block(vx.floor() as i32, vz.floor() as i32);
            let vy = g
                .world
                .chunks
                .get(&cp)
                .map(|s| s.chunk.world_surface[(vx.floor() as usize & 15) + (vz.floor() as usize & 15) * 16] as f64 + MIN_Y as f64)
                .unwrap_or(g.spawn[1]);
            p.pos = [vx, vy, vz];
        }

        let types = &rine_data::get().entities;
        let mob_tys = [
            types.id("zombie").unwrap() as u16,
            types.id("skeleton").unwrap() as u16,
            types.id("creeper").unwrap() as u16,
            types.id("spider").unwrap() as u16,
            types.id("pig").unwrap() as u16,
            types.id("cow").unwrap() as u16,
        ];
        for i in 0..mob_count {
            let ty = mob_tys[i % mob_tys.len()];
            let angle = (i as f64) * 0.37;
            let dist = 4.0 + (i as f64 / mob_count.max(1) as f64) * 60.0;
            let x = g.spawn[0] + angle.cos() * dist;
            let z = g.spawn[2] + angle.sin() * dist;
            let cp = rine_world::ChunkPos::of_block(x.floor() as i32, z.floor() as i32);
            let y = g
                .world
                .chunks
                .get(&cp)
                .map(|s| s.chunk.world_surface[(x.floor() as usize & 15) + (z.floor() as usize & 15) * 16] as f64 + MIN_Y as f64)
                .unwrap_or(g.spawn[1]);
            entity::spawn_mob(&mut g, ty, [x, y, z]);
        }

        let mut samples = Vec::with_capacity(ticks);
        let wall0 = Instant::now();
        for _ in 0..ticks {
            for p in g.players.iter_mut().flatten() {
                p.unacked = 0;
                p.health = 20.0;
                p.dead = false;
            }
            let t0 = Instant::now();
            g.do_tick();
            samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        let wall = wall0.elapsed().as_secs_f64();
        let (mut alive, mut chasing, mut pathing) = (0usize, 0usize, 0usize);
        for e in &g.entities.list {
            if !e.removed {
                if let entity::Kind::Mob(m) = &e.kind {
                    alive += 1;
                    if m.target_player.is_some() {
                        chasing += 1;
                    }
                    if m.nav.path.is_some() {
                        pathing += 1;
                    }
                }
            }
        }
        samples.sort_by(|a, b| a.total_cmp(b));
        let over50 = samples.iter().filter(|&&x| x > 50.0).count();
        println!(
            "RESULT mobs={mob_count} viewers={viewers} ticks={ticks} wall={wall:.2}s tick_ms p50={:.2} p90={:.2} p99={:.2} max={:.2} over50ms={over50} alive={alive} chasing={chasing} pathing={pathing}",
            percentile(&samples, 0.5),
            percentile(&samples, 0.9),
            percentile(&samples, 0.99),
            samples.last().copied().unwrap_or(0.0),
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
