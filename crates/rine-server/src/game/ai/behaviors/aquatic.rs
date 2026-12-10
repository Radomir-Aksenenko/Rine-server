//! Vanilla 26.3 per-species state machines for aquatic and amphibious mobs:
//! `axolotl`, `dolphin`, `frog`, `pufferfish`, `salmon`, `tadpole`, `tropical_fish`, `cod`.

use super::{
    BehaviorTickCtx, BehaviorTickOut, HurtBehaviorCtx, HurtBehaviorOut, MobQuery, POSE_CROAKING,
    POSE_LONG_JUMPING, POSE_STANDING, POSE_USING_TONGUE,
};
use crate::game::entity::ai::mobs::{
    next_f32, next_int, ROLE_NOT_SCARY_PUFFERFISH, ROLE_SMALL_SLIME,
};
use crate::game::entity::ai::path_type::{table, BlockLookup, PT_NO_COLLISION, PT_WATER};
use crate::game::entity::ai::sense::{dist_sq, frogspawn_default_state};
use crate::out;

// ---- Axolotl (`net.minecraft.world.entity.animal.axolotl.Axolotl`) ----

pub const AXOLOTL_MAX_AIR: i16 = 6000;

#[derive(Clone, Debug)]
pub struct AxolotlBehavior {
    play_dead_ticks: i32,
    from_bucket: bool,
    hunting_cooldown: i32,
    initialized_air: bool,
}

impl AxolotlBehavior {
    pub(super) fn new() -> Self {
        Self {
            play_dead_ticks: 0,
            from_bucket: false,
            hunting_cooldown: 0,
            initialized_air: false,
        }
    }

    #[inline]
    pub(super) fn is_playing_dead(&self) -> bool {
        self.play_dead_ticks > 0
    }

    #[inline]
    pub(super) fn from_bucket(&self) -> bool {
        self.from_bucket
    }

    #[inline]
    pub(super) fn set_from_bucket(&mut self, v: bool) {
        self.from_bucket = v;
    }

    pub(super) fn on_hurt(&mut self, ctx: HurtBehaviorCtx) -> HurtBehaviorOut {
        let mut out = HurtBehaviorOut::default();
        // Exact vanilla `Axolotl.hurtServer`: play dead in water if damage < health and random chance passes.
        if !self.is_playing_dead()
            && ctx.in_water
            && ctx.has_living_attacker
            && ctx.damage < ctx.health
            && next_int(ctx.rng, 3) == 0
            && ((next_int(ctx.rng, 3) as f32) < ctx.damage || (ctx.health / ctx.max_health.max(1.0)) < 0.5)
        {
            self.play_dead_ticks = 200;
            out.grant_self_effect = Some((10, 200, 0)); // Regeneration I for 200 ticks
        }
        out
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.is_playing_dead() as u64) | ((self.from_bucket as u64) << 1)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let mut wrote = false;
        let pd = self.is_playing_dead();
        if !only_non_default || pd {
            b = b.boolean(19, pd); // Axolotl.DATA_PLAYING_DEAD
            wrote = true;
        }
        if !only_non_default || self.from_bucket {
            b = b.boolean(20, self.from_bucket); // Axolotl.FROM_BUCKET
            wrote = true;
        }
        (b, wrote)
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(&mut self, ctx: &mut BehaviorTickCtx<'_, L, M>) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if !self.initialized_air {
            *ctx.air_supply = AXOLOTL_MAX_AIR;
            self.initialized_air = true;
        }
        if self.hunting_cooldown > 0 {
            self.hunting_cooldown -= 1;
        }

        // Vanilla `Axolotl.handleAirSupply`: 6000 ticks out of water/rain before dry-out damage (2.0 HP).
        if !ctx.no_ai {
            if ctx.in_water || ctx.in_rain_or_snow {
                *ctx.air_supply = AXOLOTL_MAX_AIR;
            } else {
                *ctx.air_supply = (*ctx.air_supply - 1).max(-20);
                if *ctx.air_supply <= -20 {
                    *ctx.air_supply = 0;
                    out.hurt_self = Some((2.0, "dry_out"));
                }
                // Vanilla `TryFindWater`: steer back toward water within 6 blocks when stranded on land.
                if !self.is_playing_dead() && ctx.nav.is_done() && ctx.tick % 20 == 0 {
                    let ox = ctx.pos[0].floor() as i32;
                    let oy = ctx.pos[1].floor() as i32;
                    let oz = ctx.pos[2].floor() as i32;
                    let tb = table();
                    let mut best: Option<([i32; 3], i32)> = None;
                    for dx in -6..=6 {
                        for dz in -6..=6 {
                            for dy in -2..=1 {
                                if (tb.flags(ctx.lookup.get_block(ox + dx, oy + dy, oz + dz)) & PT_WATER) != 0 {
                                    let d2 = dx * dx + dy * dy + dz * dz;
                                    if best.is_none_or(|(_, bd)| d2 < bd) {
                                        best = Some(([ox + dx, oy + dy, oz + dz], d2));
                                    }
                                }
                            }
                        }
                    }
                    if let Some((wp, _)) = best {
                        ctx.nav.move_to(wp, 0, 1.0);
                    }
                }
            }
        }

        // Cancel play-dead when entering love mode (`Axolotl.setInLove`).
        if *ctx.in_love > 0 && self.play_dead_ticks > 0 {
            self.play_dead_ticks = 0;
        }
        if self.play_dead_ticks > 0 {
            self.play_dead_ticks -= 1;
            ctx.nav.stop();
            *ctx.target = None;
            out.skip_goals = true;
            // Regeneration I granted in `on_hurt` performs the exact vanilla healing; no extra manual heal.
        }
        out
    }

    #[inline]
    pub(super) fn on_kill_prey(&mut self) {
        self.hunting_cooldown = 2400;
    }

    #[inline]
    pub(super) fn is_hunting_cooldown(&self) -> bool {
        self.hunting_cooldown > 0
    }

    /// Vanilla `Axolotl.applySupportingEffects`: returns `(regen_ticks, clear_mining_fatigue)`.
    #[inline]
    pub fn supporting_effect_duration(existing_regen_ticks: i32) -> i32 {
        (existing_regen_ticks + 100).min(2400)
    }
}

// ---- Dolphin (`net.minecraft.world.entity.animal.dolphin.Dolphin`) ----

pub const DOLPHIN_MAX_AIR: i16 = 4800;
pub const DOLPHIN_MAX_MOISTNESS: i32 = 2400;

#[derive(Clone, Debug)]
pub(super) struct DolphinBehavior {
    got_fish: bool,
    moistness: i32,
    treasure_pos: Option<[i32; 3]>,
    treasure_ticks: i32,
    jump_cooldown: i32,
    initialized_air: bool,
}

impl DolphinBehavior {
    pub(super) fn new() -> Self {
        Self {
            got_fish: false,
            moistness: DOLPHIN_MAX_MOISTNESS,
            treasure_pos: None,
            treasure_ticks: 0,
            jump_cooldown: 40,
            initialized_air: false,
        }
    }

    #[inline]
    pub(super) fn feed_fish(&mut self, treasure_pos: Option<[i32; 3]>) {
        self.got_fish = true;
        self.treasure_pos = treasure_pos;
        self.treasure_ticks = 600;
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.got_fish as u64) ^ ((self.moistness as u32 as u64) << 1)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let mut wrote = false;
        if !only_non_default || self.got_fish {
            b = b.boolean(18, self.got_fish); // Dolphin.GOT_FISH
            wrote = true;
        }
        if !only_non_default || self.moistness != DOLPHIN_MAX_MOISTNESS {
            b = b.varint(19, self.moistness); // Dolphin.MOISTNESS_LEVEL
            wrote = true;
        }
        (b, wrote)
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(&mut self, ctx: &mut BehaviorTickCtx<'_, L, M>) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if !self.initialized_air {
            *ctx.air_supply = DOLPHIN_MAX_AIR;
            self.initialized_air = true;
        }
        if ctx.no_ai {
            *ctx.air_supply = DOLPHIN_MAX_AIR;
            return out;
        }

        // Moistness & dry-out (`Dolphin.tick`: 2400 ticks out of water, then 1.0 dry_out damage/tick + flop).
        if ctx.in_water {
            self.moistness = DOLPHIN_MAX_MOISTNESS;
            // Dolphin breathes air (`TOTAL_AIR_SUPPLY = 4800`); ticks down underwater and refills at surface.
            let bx = ctx.pos[0].floor() as i32;
            let by = (ctx.pos[1] + 0.5).floor() as i32;
            let bz = ctx.pos[2].floor() as i32;
            let at_surface = ctx.lookup.get_block(bx, by + 1, bz) == 0;
            if at_surface {
                *ctx.air_supply = DOLPHIN_MAX_AIR;
            } else {
                *ctx.air_supply = (*ctx.air_supply - 1).max(-20);
                if *ctx.air_supply < 200 {
                    // `BreathAirGoal`: swim upward toward air surface.
                    ctx.vel[1] += (0.12 - ctx.vel[1]) * 0.25;
                }
                if *ctx.air_supply <= -20 {
                    *ctx.air_supply = 0;
                    out.hurt_self = Some((2.0, "drown"));
                }
            }
        } else {
            self.moistness = (self.moistness - 1).max(0);
            if self.moistness <= 0 {
                out.hurt_self = Some((1.0, "dry_out"));
            }
            if *ctx.on_ground {
                ctx.vel[0] += (next_f32(ctx.rng) * 2.0 - 1.0) as f64 * 0.2;
                ctx.vel[1] += 0.5;
                ctx.vel[2] += (next_f32(ctx.rng) * 2.0 - 1.0) as f64 * 0.2;
                ctx.rot[0] = next_f32(ctx.rng) * 360.0;
                *ctx.on_ground = false;
            }
        }

        // `DolphinSwimWithPlayerGoal`: grant `Dolphin's Grace` (effect id 30, 100 ticks) to nearby swimming players.
        if ctx.in_water {
            if let Some((p, d2)) = ctx.players.nearest_swimming_player(ctx.dim, *ctx.pos, 10.0) {
                if d2 <= 100.0 {
                    out.grant_player_effect = Some((p.slot, 30, 100, 0)); // EFF_DOLPHINS_GRACE = 30
                }
            }
        }

        // `DolphinSwimToTreasureGoal`: when fed fish, swim toward treasure_pos and emit happy particles.
        if self.got_fish {
            if self.treasure_ticks > 0 {
                self.treasure_ticks -= 1;
                if self.treasure_ticks % 40 == 0 {
                    out.entity_event = Some(38); // EntityEvent.DOLPHIN_LOOKING_FOR_TREASURE
                }
                if let Some(tp) = self.treasure_pos {
                    let target = [tp[0] as f64 + 0.5, tp[1] as f64 + 0.5, tp[2] as f64 + 0.5];
                    let d2 = dist_sq(*ctx.pos, target);
                    if d2 <= 25.0 {
                        self.got_fish = false;
                        self.treasure_ticks = 0;
                    } else if ctx.in_water {
                        let dx = target[0] - ctx.pos[0];
                        let dy = target[1] - ctx.pos[1];
                        let dz = target[2] - ctx.pos[2];
                        let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-3);
                        ctx.vel[0] += (dx / len * 0.22 - ctx.vel[0]) * 0.15;
                        ctx.vel[1] += (dy / len * 0.12 - ctx.vel[1]) * 0.15;
                        ctx.vel[2] += (dz / len * 0.22 - ctx.vel[2]) * 0.15;
                        ctx.rot[0] = (dz.atan2(dx).to_degrees() as f32) - 90.0;
                    }
                }
            } else {
                self.got_fish = false;
            }
        }

        // `DolphinJumpGoal`: periodically breach out of open water.
        if ctx.in_water {
            if self.jump_cooldown > 0 {
                self.jump_cooldown -= 1;
            } else if next_int(ctx.rng, 60) == 0 {
                let bx = ctx.pos[0].floor() as i32;
                let by = ctx.pos[1].floor() as i32;
                let bz = ctx.pos[2].floor() as i32;
                if ctx.lookup.get_block(bx, by + 1, bz) == 0 && ctx.lookup.get_block(bx, by + 2, bz) == 0 {
                    ctx.vel[1] += 0.7;
                    self.jump_cooldown = 120;
                    out.sound = Some(("minecraft:entity.dolphin.jump", 6, 1.0, 1.0));
                }
            }
        }
        out
    }
}

// ---- Frog (`net.minecraft.world.entity.animal.frog.Frog` + `ShootTongue.java`) ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TonguePhase {
    Idle,
    MoveToTarget,
    Catch,
    Eat,
}

#[derive(Clone, Debug)]
pub(super) struct FrogBehavior {
    pose: u8,
    tongue_target: Option<i32>,
    tongue_phase: TonguePhase,
    tongue_timer: i32,
    croak_cooldown: i32,
    croak_ticks: i32,
    long_jump_cooldown: i32,
    is_pregnant: bool,
    unreachable_targets: [(i32, u64); 5],
}

impl FrogBehavior {
    pub(super) fn new(rng: &mut u64) -> Self {
        Self {
            pose: POSE_STANDING,
            tongue_target: None,
            tongue_phase: TonguePhase::Idle,
            tongue_timer: 0,
            croak_cooldown: 100 + next_int(rng, 100),
            croak_ticks: 0,
            long_jump_cooldown: 100 + next_int(rng, 40),
            is_pregnant: false,
            unreachable_targets: [(0, 0); 5],
        }
    }

    fn is_unreachable(&self, eid: i32, tick: u64) -> bool {
        self.unreachable_targets.iter().any(|&(e, exp)| e == eid && tick < exp)
    }

    fn mark_unreachable(&mut self, eid: i32, tick: u64) {
        let exp = tick.saturating_add(100);
        if let Some(slot) = self.unreachable_targets.iter_mut().find(|(e, t)| *e == 0 || *e == eid || tick >= *t) {
            *slot = (eid, exp);
        } else {
            self.unreachable_targets[0] = (eid, exp);
        }
    }

    #[inline]
    pub(super) fn is_pregnant(&self) -> bool {
        self.is_pregnant
    }

    #[inline]
    pub(super) fn set_pregnant(&mut self, v: bool) {
        self.is_pregnant = v;
    }

    #[inline]
    pub(super) fn pose(&self) -> u8 {
        self.pose
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.pose as u64) ^ ((self.tongue_target.unwrap_or(-1) as u32 as u64) << 8)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let mut wrote = false;
        if !only_non_default || self.pose != POSE_STANDING {
            b = b.pose(6, i32::from(self.pose)); // Entity.DATA_POSE
            wrote = true;
        }
        if !only_non_default || self.tongue_target.is_some() {
            b = b.optional_uint(19, self.tongue_target); // Frog.DATA_TONGUE_TARGET_ID
            wrote = true;
        }
        (b, wrote)
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(&mut self, ctx: &mut BehaviorTickCtx<'_, L, M>) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.no_ai {
            return out;
        }

        // Pregnant frog seeks water surface (`TryFindLandNearLiquid` + `TryLaySpawnOnWaterNearLand`).
        if self.is_pregnant {
            let bx = ctx.pos[0].floor() as i32;
            let by = ctx.pos[1].floor() as i32;
            let bz = ctx.pos[2].floor() as i32;
            let tb = table();
            for &(dx, dz) in &[(1, 0), (-1, 0), (0, 1), (0, -1), (0, 0)] {
                let wx = bx + dx;
                let wz = bz + dz;
                if (tb.flags(ctx.lookup.get_block(wx, by - 1, wz)) & PT_WATER) != 0
                    && ctx.lookup.get_block(wx, by, wz) == 0
                {
                    let fs = frogspawn_default_state();
                    if fs != 0 {
                        out.set_block = Some(([wx, by, wz], fs));
                        out.sound = Some(("minecraft:entity.frog.lay_spawn", 6, 1.0, 1.0));
                        self.is_pregnant = false;
                        return out;
                    }
                }
            }
            if ctx.nav.is_done() && ctx.tick % 20 == 0 {
                let mut best: Option<([i32; 3], i32)> = None;
                for dx in -8..=8 {
                    for dz in -8..=8 {
                        if (tb.flags(ctx.lookup.get_block(bx + dx, by - 1, bz + dz)) & PT_WATER) != 0
                            && ctx.lookup.get_block(bx + dx, by, bz + dz) == 0
                        {
                            let d2 = dx * dx + dz * dz;
                            if best.is_none_or(|(_, bd)| d2 < bd) {
                                best = Some(([bx + dx, by, bz + dz], d2));
                            }
                        }
                    }
                }
                if let Some((wp, _)) = best {
                    ctx.nav.move_to(wp, 1, 1.0);
                }
            }
        }

        // Interrupt tongue on panic / breeding.
        if (ctx.hurt_time > 0 || *ctx.in_love > 0) && !matches!(self.tongue_phase, TonguePhase::Idle) {
            self.tongue_target = None;
            self.tongue_phase = TonguePhase::Idle;
            self.pose = POSE_STANDING;
        }

        // Exact vanilla `ShootTongue` state machine: MoveToTarget (<1.75 blocks) -> Catch (6t) -> Eat (10t).
        match self.tongue_phase {
            TonguePhase::Idle => {
                if self.pose == POSE_LONG_JUMPING && *ctx.on_ground {
                    self.pose = POSE_STANDING;
                }
                if ctx.hurt_time == 0 && *ctx.in_love == 0 && self.croak_ticks == 0 {
                    if let Some((prey, d2)) = ctx.mobs.nearest_matching(ctx.dim, *ctx.pos, 10.0, ROLE_SMALL_SLIME, 0, ctx.eid, None) {
                        if !self.is_unreachable(prey.eid, ctx.tick) {
                            self.tongue_target = Some(prey.eid);
                            self.tongue_phase = TonguePhase::MoveToTarget;
                            self.tongue_timer = 0;
                            if d2 > 1.75 * 1.75 {
                                ctx.nav.move_to(
                                    [prey.pos[0].floor() as i32, prey.pos[1].floor() as i32, prey.pos[2].floor() as i32],
                                    0,
                                    2.0,
                                );
                            }
                            out.skip_goals = true;
                            return out;
                        }
                    }
                }
            }
            TonguePhase::MoveToTarget => {
                self.tongue_timer += 1;
                let Some(teid) = self.tongue_target else {
                    self.tongue_phase = TonguePhase::Idle;
                    return out;
                };
                let Some(prey) = ctx.mobs.by_eid(teid) else {
                    self.tongue_target = None;
                    self.tongue_phase = TonguePhase::Idle;
                    self.pose = POSE_STANDING;
                    return out;
                };
                ctx.look_ctrl.set_look_at(prey.pos[0], prey.eye_y, prey.pos[2], 35.0, 35.0);
                let d2 = dist_sq(*ctx.pos, prey.pos);
                if d2 < 1.75 * 1.75 {
                    self.pose = POSE_USING_TONGUE;
                    self.tongue_phase = TonguePhase::Catch;
                    self.tongue_timer = 0;
                    ctx.nav.stop();
                    out.sound = Some(("minecraft:entity.frog.tongue", 6, 2.0, 1.0));
                } else if self.tongue_timer > 100 {
                    self.mark_unreachable(teid, ctx.tick);
                    self.tongue_target = None;
                    self.tongue_phase = TonguePhase::Idle;
                    self.pose = POSE_STANDING;
                } else if self.tongue_timer % 10 == 0 {
                    ctx.nav.move_to(
                        [prey.pos[0].floor() as i32, prey.pos[1].floor() as i32, prey.pos[2].floor() as i32],
                        0,
                        2.0,
                    );
                }
                out.skip_goals = true;
                return out;
            }
            TonguePhase::Catch => {
                self.tongue_timer += 1;
                out.skip_goals = true;
                if self.tongue_timer >= 6 {
                    self.tongue_phase = TonguePhase::Eat;
                    if let Some(teid) = self.tongue_target {
                        out.attack_mob = Some((teid, 10.0, 0.0)); // lethal to tiny slime/magma_cube -> froglight
                    }
                    out.sound = Some(("minecraft:entity.frog.eat", 6, 2.0, 1.0));
                }
                return out;
            }
            TonguePhase::Eat => {
                self.tongue_timer += 1;
                out.skip_goals = true;
                if self.tongue_timer >= 10 {
                    self.tongue_target = None;
                    self.tongue_phase = TonguePhase::Idle;
                    self.pose = POSE_STANDING;
                }
                return out;
            }
        }

        // Croaking idle behavior (`Croak`: 40 ticks, cooldown 100-200t).
        if self.croak_ticks > 0 {
            self.croak_ticks -= 1;
            out.skip_goals = true;
            if self.croak_ticks == 0 {
                self.pose = POSE_STANDING;
                self.croak_cooldown = 100 + next_int(ctx.rng, 100);
            }
            return out;
        }
        if self.croak_cooldown > 0 {
            self.croak_cooldown -= 1;
        } else if *ctx.on_ground && !ctx.in_water && *ctx.in_love == 0 {
            self.pose = POSE_CROAKING;
            self.croak_ticks = 40;
            out.sound = Some(("minecraft:entity.frog.ambient", 6, 1.0, 1.0));
            out.skip_goals = true;
            return out;
        }

        // Targeted ballistic `LongJumpToPreferredBlock` (radius 4, height +-2, prefers lily_pad / big_dripleaf).
        if self.long_jump_cooldown > 0 {
            self.long_jump_cooldown -= 1;
        } else if *ctx.on_ground && !ctx.in_water && *ctx.in_love == 0 && ctx.hurt_time == 0 {
            let ox = ctx.pos[0].floor() as i32;
            let oy = ctx.pos[1].floor() as i32;
            let oz = ctx.pos[2].floor() as i32;
            let tb = table();
            let blocks = &rine_data::get().blocks;
            let mut best_target: Option<([f64; 3], bool)> = None;
            for _ in 0..8 {
                let dx = next_int(ctx.rng, 9) - 4;
                let dz = next_int(ctx.rng, 9) - 4;
                if dx * dx + dz * dz < 4 {
                    continue;
                }
                for dy in (-2..=2).rev() {
                    let (tx, ty, tz) = (ox + dx, oy + dy, oz + dz);
                    let here = ctx.lookup.get_block(tx, ty, tz);
                    let below = ctx.lookup.get_block(tx, ty - 1, tz);
                    let f_here = tb.flags(here);
                    let f_below = tb.flags(below);
                    if (f_here & PT_WATER) != 0 || here != 0 && (f_here & PT_NO_COLLISION) == 0 {
                        continue;
                    }
                    let bname = if below != 0 { blocks.block_of(below).name.as_str() } else { "" };
                    let hname = if here != 0 { blocks.block_of(here).name.as_str() } else { "" };
                    let preferred = matches!(bname, "minecraft:lily_pad" | "minecraft:big_dripleaf")
                        || matches!(hname, "minecraft:lily_pad" | "minecraft:big_dripleaf");
                    let solid_dry = (f_below & PT_WATER) == 0 && (f_below & PT_NO_COLLISION) == 0 && below != 0;
                    if preferred || solid_dry {
                        let cand = [tx as f64 + 0.5, ty as f64, tz as f64 + 0.5];
                        if preferred || best_target.is_none() {
                            best_target = Some((cand, preferred));
                        }
                        break;
                    }
                }
                if best_target.is_some_and(|(_, pref)| pref) {
                    break;
                }
            }
            if let Some((tgt, _)) = best_target {
                let dx = tgt[0] - ctx.pos[0];
                let dy = tgt[1] - ctx.pos[1];
                let dz = tgt[2] - ctx.pos[2];
                let hdist = (dx * dx + dz * dz).sqrt().max(0.5);
                let vy = (0.55 + dy.max(0.0) * 0.12).clamp(0.45, 0.85);
                let flight_t = ((vy + (vy * vy + 0.16 * (-dy).max(0.0)).sqrt()) / 0.08).max(8.0);
                let hspd = (hdist / flight_t * 1.15).clamp(0.25, 0.65);
                ctx.rot[0] = (dz.atan2(dx).to_degrees() as f32) - 90.0;
                ctx.vel[0] = (dx / hdist) * hspd;
                ctx.vel[1] = vy;
                ctx.vel[2] = (dz / hdist) * hspd;
                *ctx.on_ground = false;
                self.pose = POSE_LONG_JUMPING;
                self.long_jump_cooldown = 100 + next_int(ctx.rng, 40);
                out.sound = Some(("minecraft:entity.frog.long_jump", 6, 1.0, 1.0));
            } else {
                self.long_jump_cooldown = 20;
            }
        }
        out
    }
}

// ---- Pufferfish (`net.minecraft.world.entity.animal.fish.Pufferfish`) ----

#[derive(Clone, Debug)]
pub(super) struct PufferfishBehavior {
    puff_state: u8,
    inflate_counter: i32,
    deflate_timer: i32,
    from_bucket: bool,
}

impl PufferfishBehavior {
    pub(super) fn new() -> Self {
        Self { puff_state: 0, inflate_counter: 0, deflate_timer: 0, from_bucket: false }
    }

    #[inline]
    pub(super) fn puff_state(&self) -> u8 {
        self.puff_state
    }

    #[inline]
    pub(super) fn set_from_bucket(&mut self, v: bool) {
        self.from_bucket = v;
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.puff_state as u64) | ((self.from_bucket as u64) << 3)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        if !only_non_default || self.from_bucket {
            b = b.boolean(16, self.from_bucket); // AbstractFish.FROM_BUCKET
            (b, true)
        } else {
            (b, false)
        }
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(&mut self, ctx: &mut BehaviorTickCtx<'_, L, M>) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.no_ai {
            return out;
        }
        // Vanilla `PufferfishPuffGoal`: detect non-creative/spectator players OR non-aquatic mobs within ~2.5 blocks.
        let near_player = ctx.players.nearest_player(ctx.dim, *ctx.pos, 2.5, true);
        let near_mob = ctx
            .mobs
            .nearest_matching(ctx.dim, *ctx.pos, 2.5, 0, ROLE_NOT_SCARY_PUFFERFISH, ctx.eid, None);
        let threat_present = near_player.is_some() || near_mob.is_some();

        if threat_present {
            if self.inflate_counter == 0 {
                self.inflate_counter = 1;
            }
            self.deflate_timer = 0;
        } else {
            self.inflate_counter = 0;
        }

        // Exact vanilla `Pufferfish.tick` state machine (40t inflate, 60t/100t deflate).
        if self.inflate_counter > 0 {
            if self.puff_state == 0 {
                self.puff_state = 1;
                out.sound = Some(("minecraft:entity.puffer_fish.blow_up", 6, 1.0, 1.0));
            } else if self.inflate_counter > 40 && self.puff_state == 1 {
                self.puff_state = 2;
                out.sound = Some(("minecraft:entity.puffer_fish.blow_up", 6, 1.0, 1.0));
            }
            self.inflate_counter += 1;
        } else if self.puff_state > 0 {
            if self.deflate_timer > 60 && self.puff_state == 2 {
                self.puff_state = 1;
                out.sound = Some(("minecraft:entity.puffer_fish.blow_out", 6, 1.0, 1.0));
            } else if self.deflate_timer > 100 && self.puff_state == 1 {
                self.puff_state = 0;
                out.sound = Some(("minecraft:entity.puffer_fish.blow_out", 6, 1.0, 1.0));
            }
            self.deflate_timer += 1;
        }

        // Contact sting (`Pufferfish.playerTouch` & `aiStep` mob touch): `1 + puff_state` dmg + Poison `60 * puff_state`t.
        if self.puff_state > 0 && ctx.tick % 20 == 0 {
            let dmg = 1.0 + self.puff_state as f32;
            let poison_dur = 60 * i32::from(self.puff_state);
            if let Some((p, d2)) = near_player {
                if d2 <= 1.8 * 1.8 {
                    out.attack_player = Some((p.slot, dmg));
                    out.grant_player_effect = Some((p.slot, 19, poison_dur, 0)); // EFF_POISON = 19
                    out.sound = Some(("minecraft:entity.puffer_fish.sting", 6, 1.0, 1.0));
                    return out;
                }
            }
            if let Some((m, d2)) = near_mob {
                if d2 <= 1.4 * 1.4 {
                    out.attack_mob = Some((m.eid, dmg, 0.0));
                    out.sound = Some(("minecraft:entity.puffer_fish.sting", 6, 1.0, 1.0));
                }
            }
        }
        out
    }
}

// ---- Schooling Fish (`Salmon`, `TropicalFish`, `Cod`) ----

#[derive(Clone, Debug)]
pub(super) struct SchoolingFishBehavior {
    from_bucket: bool,
}

impl SchoolingFishBehavior {
    pub(super) fn new() -> Self {
        Self { from_bucket: false }
    }

    #[inline]
    pub(super) fn set_from_bucket(&mut self, v: bool) {
        self.from_bucket = v;
    }

    pub(super) fn meta_hash(&self) -> u64 {
        self.from_bucket as u64
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        if !only_non_default || self.from_bucket {
            b = b.boolean(16, self.from_bucket); // AbstractFish.FROM_BUCKET
            (b, true)
        } else {
            (b, false)
        }
    }

    /// Vanilla `Salmon.Variant.boundingBoxScale`: 0=small (0.5), 1=medium (1.0), 2=large (1.5).
    #[inline]
    pub fn salmon_scale(variant: i32) -> f32 {
        match variant {
            0 => 0.5,
            2 => 1.5,
            _ => 1.0,
        }
    }

    /// Vanilla `TropicalFish.finalizeSpawn`: 90% one of 22 common presets, 10% completely random packed variant.
    pub fn pick_tropical_variant(rng: &mut u64) -> i32 {
        const COMMON: [i32; 22] = [
            0x0101_0000, 0x0600_0101, 0x0607_0201, 0x0007_0001, 0x0B04_0300,
            0x0E00_0001, 0x0006_0400, 0x0E05_0500, 0x0004_0100, 0x000E_0200,
            0x0F00_0301, 0x000B_0401, 0x0401_0101, 0x0509_0000, 0x000E_0101,
            0x070E_0200, 0x0403_0001, 0x0001_0200, 0x000E_0400, 0x000F_0501,
            0x000B_0501, 0x000E_0500,
        ];
        if next_f32(rng) < 0.9 {
            COMMON[next_int(rng, COMMON.len() as i32) as usize]
        } else {
            let shape = next_int(rng, 2);
            let pattern = next_int(rng, 6);
            let base = next_int(rng, 16);
            let pat_col = next_int(rng, 16);
            shape | (pattern << 8) | (base << 16) | (pat_col << 24)
        }
    }
}

// ---- Tadpole (`net.minecraft.world.entity.animal.frog.Tadpole`) ----

pub const TADPOLE_TICKS_TO_BE_FROG: i32 = 24_000;

#[derive(Clone, Debug)]
pub(crate) struct TadpoleBehavior {
    age: i32,
    age_locked: bool,
    from_bucket: bool,
}

impl TadpoleBehavior {
    pub(super) fn new() -> Self {
        Self { age: 0, age_locked: false, from_bucket: false }
    }

    #[inline]
    pub(super) fn age(&self) -> i32 {
        self.age
    }

    #[inline]
    pub(super) fn set_age_locked(&mut self, v: bool) {
        self.age_locked = v;
        if v {
            self.age = 0;
        }
    }

    /// Vanilla `Tadpole.feed`: speeds up growth by 10% of remaining ticks until adult.
    pub(super) fn feed_slime_ball(&mut self) -> bool {
        if self.age_locked {
            return false;
        }
        let rem = (TADPOLE_TICKS_TO_BE_FROG - self.age).max(0);
        let speed_up_secs = (rem / 20) / 10;
        self.age = (self.age + speed_up_secs * 20).min(TADPOLE_TICKS_TO_BE_FROG);
        true
    }

    /// Vanilla `FrogVariant` selection by biome name: `0`=temperate, `1`=warm, `2`=cold.
    pub fn frog_variant_for_biome(biome_short_name: &str) -> i32 {
        match biome_short_name {
            "desert" | "savanna" | "savanna_plateau" | "windswept_savanna" | "badlands"
            | "wooded_badlands" | "eroded_badlands" | "jungle" | "sparse_jungle" | "bamboo_jungle"
            | "mangrove_swamp" | "warm_ocean" | "lukewarm_ocean" | "deep_lukewarm_ocean"
            | "nether_wastes" | "soul_sand_valley" | "crimson_forest" | "warped_forest" | "basalt_deltas" => 1,
            "snowy_plains" | "ice_spikes" | "snowy_taiga" | "snowy_beach" | "grove" | "snowy_slopes"
            | "jagged_peaks" | "frozen_peaks" | "frozen_river" | "frozen_ocean" | "deep_frozen_ocean"
            | "deep_dark" | "the_end" | "end_highlands" | "end_midlands" | "small_end_islands"
            | "end_barrens" => 2,
            _ => 0,
        }
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.from_bucket as u64) | ((self.age_locked as u64) << 1)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let mut wrote = false;
        if !only_non_default || self.from_bucket {
            b = b.boolean(16, self.from_bucket); // AbstractFish.FROM_BUCKET
            wrote = true;
        }
        if !only_non_default || self.age_locked {
            b = b.boolean(17, self.age_locked); // Tadpole.AGE_LOCKED
            wrote = true;
        }
        (b, wrote)
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(&mut self, ctx: &mut BehaviorTickCtx<'_, L, M>) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if !self.age_locked && !ctx.age_locked {
            self.age += 1;
            if self.age >= TADPOLE_TICKS_TO_BE_FROG {
                out.convert_to = Some(("frog", "minecraft:entity.tadpole.grow_up"));
            }
        }
        out
    }
}

/// Checks whether a block is open water suitable for aquatic swimming/schooling.
#[inline]
pub fn is_open_water<L: BlockLookup>(lookup: &mut L, x: i32, y: i32, z: i32) -> bool {
    let fl = table().flags(lookup.get_block(x, y, z));
    (fl & (PT_WATER | PT_NO_COLLISION)) == (PT_WATER | PT_NO_COLLISION)
}
