//! Vanilla 26.3 per-species state machines for Nether, End, and Aquatic Guardian mobs:
//! `blaze`, `ghast`, `magma_cube`, `piglin`, `piglin_brute`, `hoglin`, `zoglin`,
//! `zombified_piglin`, `wither_skeleton`, `enderman`, `endermite`, `guardian`, `elder_guardian`.

use super::{BehaviorTickCtx, BehaviorTickOut, HurtBehaviorCtx, HurtBehaviorOut, MobQuery};
use crate::game::entity::ai::mobs::{next_f32, next_f64, next_int, ROLE_ZOMBIFIED_PIGLIN};
use crate::game::entity::ai::path_type::{table, BlockLookup, PT_SOLID, PT_WATER};
use crate::game::entity::ai::sense::{
    dist_sq, mob_block_flags, MobTarget, BLK_ENDERMAN_HOLDABLE, BLK_HOGLIN_REPELLENT, BLK_SOUL_REPELLENT,
};
use crate::out;

// ---- Blaze (`net.minecraft.world.entity.monster.Blaze`) ----

#[derive(Clone, Debug)]
pub(super) struct BlazeBehavior {
    charged: bool,
    allowed_height_offset: f32,
    next_height_change_tick: i32,
    attack_step: u8,
    attack_time: i32,
}

impl BlazeBehavior {
    pub(super) fn new() -> Self {
        Self {
            charged: false,
            allowed_height_offset: 0.5,
            next_height_change_tick: 100,
            attack_step: 0,
            attack_time: 0,
        }
    }

    #[inline]
    pub(super) fn is_charged(&self) -> bool {
        self.charged
    }

    #[inline]
    pub(super) fn set_charged(&mut self, v: bool) {
        self.charged = v;
    }

    /// Vanilla `Snowball.onHitEntity`: deals 3.0 damage to Blazes.
    #[inline]
    pub fn snowball_damage() -> f32 {
        3.0
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if !*ctx.on_ground && ctx.vel[1] < 0.0 {
            ctx.vel[1] *= 0.6;
        }
        if ctx.no_ai {
            return out;
        }
        self.next_height_change_tick -= 1;
        if self.next_height_change_tick <= 0 {
            self.next_height_change_tick = 100;
            // Vanilla triangle(0.5, 6.891)
            let tri = (next_f32(ctx.rng) - next_f32(ctx.rng)) * 6.891;
            self.allowed_height_offset = 0.5 + tri;
        }
        if let Some(MobTarget::Player(slot)) = *ctx.target {
            if let Some(p) = ctx.players.by_slot(slot) {
                let d2 = dist_sq(*ctx.pos, p.pos);
                if p.eye_y > ctx.pos[1] + 1.5 + self.allowed_height_offset as f64 {
                    ctx.vel[1] += (0.3 - ctx.vel[1]) * 0.3;
                }
                if (4.0..=2304.0).contains(&d2) {
                    self.attack_time -= 1;
                    if self.attack_time <= 0 {
                        self.attack_step += 1;
                        if self.attack_step == 1 {
                            self.attack_time = 60;
                            self.charged = true;
                        } else if self.attack_step <= 4 {
                            self.attack_time = 6;
                            out.level_event = Some((
                                1018,
                                [ctx.pos[0].floor() as i32, ctx.pos[1].floor() as i32, ctx.pos[2].floor() as i32],
                                0,
                            ));
                        } else {
                            self.attack_time = 100;
                            self.attack_step = 0;
                            self.charged = false;
                        }
                    }
                } else {
                    self.charged = false;
                    self.attack_step = 0;
                }
            } else {
                self.charged = false;
                self.attack_step = 0;
            }
        } else {
            self.charged = false;
            self.attack_step = 0;
        }
        out
    }

    pub(super) fn meta_hash(&self) -> u64 {
        self.charged as u64
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let flags = u8::from(self.charged);
        if !only_non_default || flags != 0 {
            b = b.byte(16, flags); // Blaze.DATA_FLAGS_ID
            (b, true)
        } else {
            (b, false)
        }
    }
}

// ---- Ghast (`net.minecraft.world.entity.monster.Ghast`) ----

#[derive(Clone, Debug)]
pub(super) struct GhastBehavior {
    charging: bool,
    charge_time: i32,
    explosion_power: u8,
}

impl GhastBehavior {
    pub(super) fn new() -> Self {
        Self {
            charging: false,
            charge_time: 0,
            explosion_power: 1,
        }
    }

    #[inline]
    pub(super) fn is_charging(&self) -> bool {
        self.charging
    }

    #[inline]
    pub(super) fn explosion_power(&self) -> u8 {
        self.explosion_power
    }

    #[inline]
    pub(super) fn set_explosion_power(&mut self, power: u8) {
        self.explosion_power = power.max(1);
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.no_ai {
            self.charging = false;
            return out;
        }
        let has_close_target = match *ctx.target {
            Some(MobTarget::Player(slot)) => ctx
                .players
                .by_slot(slot)
                .is_some_and(|p| dist_sq(*ctx.pos, p.pos) < 4096.0),
            _ => false,
        };
        if has_close_target {
            self.charge_time += 1;
            if self.charge_time == 10 {
                out.level_event = Some((
                    1015,
                    [ctx.pos[0].floor() as i32, ctx.pos[1].floor() as i32, ctx.pos[2].floor() as i32],
                    0,
                ));
            }
            if self.charge_time >= 20 {
                self.charge_time = -40;
                out.level_event = Some((
                    1016,
                    [ctx.pos[0].floor() as i32, ctx.pos[1].floor() as i32, ctx.pos[2].floor() as i32],
                    0,
                ));
            }
        } else if self.charge_time > 0 {
            self.charge_time -= 1;
        }
        self.charging = self.charge_time > 10;
        out
    }

    pub(super) fn meta_hash(&self) -> u64 {
        self.charging as u64
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        if !only_non_default || self.charging {
            b = b.boolean(16, self.charging); // Ghast.DATA_IS_CHARGING
            (b, true)
        } else {
            (b, false)
        }
    }
}

// ---- MagmaCube (`net.minecraft.world.entity.monster.MagmaCube`) ----

/// Exact Vanilla `MagmaCube.setSize` stats: `(max_health, armor, attack_damage, jump_vy)`.
#[inline]
pub fn magma_cube_stats_for_size(size: u8) -> (f32, f32, f32, f64) {
    let s = size.clamp(1, 127) as f32;
    (s * s, s * 3.0, s + 2.0, 0.42 + (s as f64) * 0.1)
}

// ---- Piglin & PiglinBrute (`Piglin.java`, `PiglinAi.java`, `PiglinBrute.java`) ----

/// Exact Vanilla 26.3 `gameplay/piglin_bartering` weighted loot table (total weight 459).
pub fn roll_piglin_barter(rng: &mut u64) -> (&'static str, u8) {
    let r = next_int(rng, 459);
    if r < 5 {
        ("enchanted_book", 1)
    } else if r < 13 {
        ("iron_boots", 1)
    } else if r < 21 {
        ("splash_potion", 1)
    } else if r < 29 {
        ("potion", 1)
    } else if r < 39 {
        // Vanilla `gameplay/piglin_bartering`: item `minecraft:potion` with `potion_contents: "water"`.
        ("potion", 1)
    } else if r < 49 {
        ("iron_nugget", (10 + next_int(rng, 27)) as u8)
    } else if r < 59 {
        ("ender_pearl", (2 + next_int(rng, 3)) as u8)
    } else if r < 79 {
        ("string", (3 + next_int(rng, 7)) as u8)
    } else if r < 99 {
        ("quartz", (5 + next_int(rng, 8)) as u8)
    } else if r < 139 {
        ("obsidian", 1)
    } else if r < 179 {
        ("crying_obsidian", (1 + next_int(rng, 3)) as u8)
    } else if r < 219 {
        ("fire_charge", 1)
    } else if r < 259 {
        ("leather", (2 + next_int(rng, 3)) as u8)
    } else if r < 299 {
        ("soul_sand", (2 + next_int(rng, 7)) as u8)
    } else if r < 339 {
        ("nether_brick", (2 + next_int(rng, 7)) as u8)
    } else if r < 379 {
        ("spectral_arrow", (6 + next_int(rng, 7)) as u8)
    } else if r < 419 {
        ("gravel", (8 + next_int(rng, 9)) as u8)
    } else {
        ("blackstone", (8 + next_int(rng, 9)) as u8)
    }
}

#[derive(Clone, Debug)]
pub(super) struct PiglinBehavior {
    is_brute: bool,
    immune_to_zombification: bool,
    charging_crossbow: bool,
    dancing: bool,
    admiring_ticks: i32,
    dance_ticks: i32,
    charge_ticks: i32,
    crossbow_cd: i32,
    has_crossbow: bool,
    time_in_overworld: i32,
    home_pos: Option<[i32; 3]>,
}

impl PiglinBehavior {
    pub(super) fn new(is_brute: bool, rng: &mut u64) -> Self {
        Self {
            is_brute,
            immune_to_zombification: false,
            charging_crossbow: false,
            dancing: false,
            admiring_ticks: 0,
            dance_ticks: 0,
            charge_ticks: 0,
            crossbow_cd: 0,
            has_crossbow: !is_brute && next_int(rng, 2) == 0,
            time_in_overworld: 0,
            home_pos: None,
        }
    }

    #[inline]
    pub(super) fn set_immune_to_zombification(&mut self, v: bool) {
        self.immune_to_zombification = v;
    }

    #[inline]
    pub(super) fn is_immune_to_zombification(&self) -> bool {
        self.immune_to_zombification
    }

    #[inline]
    pub(super) fn is_charging_crossbow(&self) -> bool {
        self.charging_crossbow
    }

    #[inline]
    pub(super) fn is_dancing(&self) -> bool {
        self.dancing
    }

    #[inline]
    pub(super) fn set_home_pos(&mut self, pos: [i32; 3]) {
        self.home_pos = Some(pos);
    }

    /// Starts the Vanilla 6-second (120-tick) gold ingot admiration / bartering timer.
    pub(super) fn start_admiring_gold(&mut self) -> bool {
        if self.is_brute || self.admiring_ticks > 0 {
            return false;
        }
        self.admiring_ticks = 120;
        true
    }

    /// Starts the victory dance (300 ticks) after hunting a hoglin.
    pub(super) fn start_dancing(&mut self) {
        if !self.is_brute {
            self.dancing = true;
            self.dance_ticks = 300;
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
        // Overworld zombification (300t unless immune_to_zombification or in_nether).
        if !ctx.in_nether && !self.immune_to_zombification {
            self.time_in_overworld += 1;
            if self.time_in_overworld > 300 {
                out.convert_to = Some(("zombified_piglin", "minecraft:entity.piglin.converted_to_zombified"));
                return out;
            }
        } else {
            self.time_in_overworld = 0;
        }
        if self.is_brute {
            // PiglinBrute: ignores gold armor, patrols near home_pos bastion tether.
            if let Some(hp) = self.home_pos {
                if ctx.target.is_none()
                    && dist_sq(*ctx.pos, [hp[0] as f64 + 0.5, hp[1] as f64, hp[2] as f64 + 0.5]) > 400.0
                    && ctx.nav.is_done()
                {
                    ctx.move_ctrl
                        .set_wanted_pos(hp[0] as f64 + 0.5, hp[1] as f64, hp[2] as f64 + 0.5, 0.6);
                }
            }
            return out;
        }
        // Admiring gold -> barter drop at tick 0.
        if self.admiring_ticks > 0 {
            self.admiring_ticks -= 1;
            ctx.nav.stop();
            out.skip_goals = true;
            if self.admiring_ticks == 0 {
                let (item, count) = roll_piglin_barter(ctx.rng);
                out.drop_item = Some((item, count));
                out.sound = Some(("minecraft:entity.piglin.admiring_item", 5, 1.0, 1.0));
            }
            return out;
        }
        // Victory dance timer.
        if self.dance_ticks > 0 {
            self.dance_ticks -= 1;
            if self.dance_ticks == 0 {
                self.dancing = false;
            }
        }
        // Flee soul fire/torch/lantern/campfire (`BLK_SOUL_REPELLENT` within 8 blocks).
        if (ctx.tick & 7) == 0 && ctx.target.is_none() {
            let bx = ctx.pos[0].floor() as i32;
            let by = ctx.pos[1].floor() as i32;
            let bz = ctx.pos[2].floor() as i32;
            if let Some(rp) = find_repellent(ctx.lookup, bx, by, bz, 6, 2, BLK_SOUL_REPELLENT) {
                let dx = ctx.pos[0] - (rp[0] as f64 + 0.5);
                let dz = ctx.pos[2] - (rp[2] as f64 + 0.5);
                let len = (dx * dx + dz * dz).sqrt().max(1e-3);
                ctx.move_ctrl
                    .set_wanted_pos(ctx.pos[0] + (dx / len) * 6.0, ctx.pos[1], ctx.pos[2] + (dz / len) * 6.0, 1.2);
                out.sound = Some(("minecraft:entity.piglin.retreat", 5, 1.0, 1.0));
                return out;
            }
        }
        // Crossbow attack charge state (`DATA_IS_CHARGING_CROSSBOW`).
        if self.has_crossbow && !ctx.is_baby && ctx.target.is_some() {
            if self.crossbow_cd > 0 {
                self.crossbow_cd -= 1;
                self.charging_crossbow = false;
            } else if !self.charging_crossbow {
                self.charging_crossbow = true;
                self.charge_ticks = 0;
            } else {
                self.charge_ticks += 1;
                if self.charge_ticks >= 25 {
                    self.charging_crossbow = false;
                    self.charge_ticks = 0;
                    self.crossbow_cd = 20 + next_int(ctx.rng, 21);
                    out.sound = Some(("minecraft:item.crossbow.shoot", 5, 1.0, 1.0));
                }
            }
        } else {
            self.charging_crossbow = false;
            self.charge_ticks = 0;
        }
        out
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.immune_to_zombification as u64)
            | ((self.charging_crossbow as u64) << 1)
            | ((self.dancing as u64) << 2)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let mut wrote = false;
        if !only_non_default || self.immune_to_zombification {
            b = b.boolean(16, self.immune_to_zombification); // AbstractPiglin.DATA_IMMUNE_TO_ZOMBIFICATION
            wrote = true;
        }
        if !self.is_brute {
            if !only_non_default || self.charging_crossbow {
                b = b.boolean(18, self.charging_crossbow); // Piglin.DATA_IS_CHARGING_CROSSBOW
                wrote = true;
            }
            if !only_non_default || self.dancing {
                b = b.boolean(19, self.dancing); // Piglin.DATA_IS_DANCING
                wrote = true;
            }
        }
        (b, wrote)
    }
}

// ---- Hoglin & Zoglin (`Hoglin.java`, `Zoglin.java`, `HoglinBase.java`) ----

/// Exact Vanilla `HoglinBase.throwTarget` upward knockback vector.
pub fn hoglin_throw_velocity(
    attacker_pos: [f64; 3],
    target_pos: [f64; 3],
    target_kb_res: f64,
    rng: &mut u64,
) -> [f64; 3] {
    let eff = (1.0 - target_kb_res).max(0.0);
    if eff <= 0.0 {
        return [0.0; 3];
    }
    let dx = target_pos[0] - attacker_pos[0];
    let dz = target_pos[2] - attacker_pos[2];
    let len = (dx * dx + dz * dz).sqrt().max(1e-4);
    let h_scale = eff * (next_f32(rng) as f64 * 0.5 + 0.2);
    let v_scale = eff * next_f32(rng) as f64 * 0.5;
    [(dx / len) * h_scale, v_scale, (dz / len) * h_scale]
}

#[derive(Clone, Debug)]
pub(super) struct HoglinBehavior {
    is_zoglin: bool,
    immune_to_zombification: bool,
    cannot_be_hunted: bool,
    time_in_overworld: i32,
}

impl HoglinBehavior {
    pub(super) fn new(is_zoglin: bool) -> Self {
        Self {
            is_zoglin,
            immune_to_zombification: false,
            cannot_be_hunted: false,
            time_in_overworld: 0,
        }
    }

    #[inline]
    pub(super) fn set_immune_to_zombification(&mut self, v: bool) {
        self.immune_to_zombification = v;
    }

    #[inline]
    pub(super) fn is_immune_to_zombification(&self) -> bool {
        self.immune_to_zombification
    }

    #[inline]
    pub(super) fn set_cannot_be_hunted(&mut self, v: bool) {
        self.cannot_be_hunted = v;
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.no_ai || self.is_zoglin {
            return out;
        }
        // Overworld zombification (300t -> Zoglin unless immune_to_zombification).
        if !ctx.in_nether && !self.immune_to_zombification {
            self.time_in_overworld += 1;
            if self.time_in_overworld > 300 {
                out.convert_to = Some(("zoglin", "minecraft:entity.hoglin.converted_to_zombified"));
                return out;
            }
        } else {
            self.time_in_overworld = 0;
        }
        // Flee warped_fungus, nether_portal, respawn_anchor (`BLK_HOGLIN_REPELLENT` within 8 blocks).
        if (ctx.tick & 7) == 0 {
            let bx = ctx.pos[0].floor() as i32;
            let by = ctx.pos[1].floor() as i32;
            let bz = ctx.pos[2].floor() as i32;
            if let Some(rp) = find_repellent(ctx.lookup, bx, by, bz, 6, 2, BLK_HOGLIN_REPELLENT) {
                let dx = ctx.pos[0] - (rp[0] as f64 + 0.5);
                let dz = ctx.pos[2] - (rp[2] as f64 + 0.5);
                let len = (dx * dx + dz * dz).sqrt().max(1e-3);
                *ctx.target = None;
                ctx.move_ctrl
                    .set_wanted_pos(ctx.pos[0] + (dx / len) * 6.0, ctx.pos[1], ctx.pos[2] + (dz / len) * 6.0, 1.3);
                out.sound = Some(("minecraft:entity.hoglin.retreat", 5, 1.0, 1.0));
                out.skip_goals = true;
                return out;
            }
        }
        // Baby hoglin flees attacking players when hurt.
        if ctx.is_baby && ctx.hurt_time > 0 {
            if let Some((p, _)) = ctx.players.nearest(*ctx.pos, 12.0) {
                let dx = ctx.pos[0] - p.pos[0];
                let dz = ctx.pos[2] - p.pos[2];
                let len = (dx * dx + dz * dz).sqrt().max(1e-3);
                *ctx.target = None;
                ctx.move_ctrl
                    .set_wanted_pos(ctx.pos[0] + (dx / len) * 8.0, ctx.pos[1], ctx.pos[2] + (dz / len) * 8.0, 1.3);
                out.skip_goals = true;
            }
        }
        out
    }

    pub(super) fn meta_hash(&self) -> u64 {
        self.immune_to_zombification as u64
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        if !self.is_zoglin && (!only_non_default || self.immune_to_zombification) {
            b = b.boolean(18, self.immune_to_zombification); // Hoglin.DATA_IMMUNE_TO_ZOMBIFICATION
            (b, true)
        } else {
            (b, false)
        }
    }
}

// ---- ZombifiedPiglin (`net.minecraft.world.entity.monster.zombie.ZombifiedPiglin`) ----

#[derive(Clone, Debug)]
pub(super) struct ZombifiedPiglinBehavior {
    anger_ticks: i32,
    alert_cooldown: i32,
}

impl ZombifiedPiglinBehavior {
    pub(super) fn new() -> Self {
        Self {
            anger_ticks: 0,
            alert_cooldown: 0,
        }
    }

    #[inline]
    pub(super) fn anger_ticks(&self) -> i32 {
        self.anger_ticks
    }

    pub(super) fn start_anger(&mut self, rng: &mut u64) {
        self.anger_ticks = 400 + next_int(rng, 381); // 20..39 seconds
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if self.alert_cooldown > 0 {
            self.alert_cooldown -= 1;
        }
        if self.anger_ticks > 0 {
            self.anger_ticks -= 1;
            if self.anger_ticks == 0 {
                *ctx.target = None;
            } else if self.alert_cooldown == 0 {
                if let Some(tgt) = *ctx.target {
                    self.alert_cooldown = 80 + next_int(ctx.rng, 41);
                    out.alert_others = Some((ROLE_ZOMBIFIED_PIGLIN, tgt));
                }
            }
        }
        out
    }

    pub(super) fn on_hurt(&mut self, ctx: HurtBehaviorCtx<'_>) -> HurtBehaviorOut {
        if ctx.has_living_attacker {
            self.start_anger(ctx.rng);
        }
        HurtBehaviorOut::default()
    }
}

// ---- WitherSkeleton (`WitherSkeleton.java`) ----

/// Vanilla `WitherSkeleton` wither hit duration (200 ticks = 10s) and skull drop chance (`2.5% + 1%*looting`).
#[inline]
pub fn wither_skeleton_skull_chance(looting_level: u8) -> f32 {
    0.025 + 0.01 * f32::from(looting_level)
}

// ---- Enderman (`net.minecraft.world.entity.monster.EnderMan`) ----

#[derive(Clone, Debug)]
pub(super) struct EndermanBehavior {
    carried_block: Option<u16>,
    anger_ticks: i32,
    take_cd: i32,
    leave_cd: i32,
    target_set_tick: u64,
    had_target: bool,
}

impl EndermanBehavior {
    pub(super) fn new() -> Self {
        Self {
            carried_block: None,
            anger_ticks: 0,
            take_cd: 20,
            leave_cd: 200,
            target_set_tick: 0,
            had_target: false,
        }
    }

    #[inline]
    pub(super) fn carried_block(&self) -> Option<u16> {
        self.carried_block
    }

    #[inline]
    pub(super) fn set_carried_block(&mut self, st: Option<u16>) {
        self.carried_block = st.filter(|&s| s != 0);
    }

    /// Vanilla `EnderMan.teleport`: attempts up to 64 random teleports within 32 blocks,
    /// avoiding liquids and solid headroom. Used for projectile dodge and water escape.
    pub fn try_random_teleport<L: BlockLookup>(
        lookup: &mut L,
        pos: [f64; 3],
        rng: &mut u64,
    ) -> Option<[f64; 3]> {
        let tb = table();
        for _ in 0..64 {
            let x = pos[0] + (next_f64(rng) - 0.5) * 64.0;
            let mut y = (pos[1] + (next_int(rng, 64) - 32) as f64).floor() as i32;
            let z = pos[2] + (next_f64(rng) - 0.5) * 64.0;
            let bx = x.floor() as i32;
            let bz = z.floor() as i32;
            if !lookup.is_chunk_loaded(bx >> 4, bz >> 4) {
                continue;
            }
            while y > -60 && (tb.flags(lookup.get_block(bx, y - 1, bz)) & PT_SOLID) == 0 {
                y -= 1;
            }
            if y <= -60 {
                continue;
            }
            let f0 = tb.flags(lookup.get_block(bx, y, bz));
            let f1 = tb.flags(lookup.get_block(bx, y + 1, bz));
            let f2 = tb.flags(lookup.get_block(bx, y + 2, bz));
            if (f0 & (PT_SOLID | PT_WATER)) == 0 && (f1 & (PT_SOLID | PT_WATER)) == 0 && (f2 & PT_SOLID) == 0 {
                return Some([x, y as f64, z]);
            }
        }
        None
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if self.anger_ticks > 0 {
            self.anger_ticks -= 1;
            if self.anger_ticks == 0 {
                *ctx.target = None;
            }
        }
        if ctx.target.is_some() && !self.had_target {
            self.target_set_tick = ctx.tick;
        }
        self.had_target = ctx.target.is_some();
        if ctx.no_ai {
            return out;
        }
        // Daytime deaggression after 600 ticks (`EnderMan.customServerAiStep`).
        let tod = ctx.day_time.rem_euclid(24000);
        if tod < 12000 && ctx.target.is_some() && ctx.tick >= self.target_set_tick + 600 && next_int(ctx.rng, 60) == 0 {
            *ctx.target = None;
            if let Some(tp) = Self::try_random_teleport(ctx.lookup, *ctx.pos, ctx.rng) {
                *ctx.pos = tp;
                out.sound = Some(("minecraft:entity.enderman.teleport", 5, 1.0, 1.0));
            }
            return out;
        }
        if !ctx.mob_griefing {
            return out;
        }
        // EndermanTakeBlockGoal / EndermanLeaveBlockGoal.
        if self.carried_block.is_none() {
            self.take_cd -= 1;
            if self.take_cd <= 0 {
                self.take_cd = 20;
                if next_int(ctx.rng, 20) == 0 {
                    let tx = (ctx.pos[0] - 2.0 + next_f64(ctx.rng) * 4.0).floor() as i32;
                    let ty = (ctx.pos[1] + next_f64(ctx.rng) * 3.0).floor() as i32;
                    let tz = (ctx.pos[2] - 2.0 + next_f64(ctx.rng) * 4.0).floor() as i32;
                    let st = ctx.lookup.get_block(tx, ty, tz);
                    if (mob_block_flags(st) & BLK_ENDERMAN_HOLDABLE) != 0 {
                        self.carried_block = Some(st);
                        out.set_block = Some(([tx, ty, tz], 0));
                    }
                }
            }
        } else {
            self.leave_cd -= 1;
            if self.leave_cd <= 0 {
                self.leave_cd = 40;
                if next_int(ctx.rng, 50) == 0 {
                    let tx = (ctx.pos[0] - 1.0 + next_f64(ctx.rng) * 2.0).floor() as i32;
                    let ty = (ctx.pos[1] + next_f64(ctx.rng) * 2.0).floor() as i32;
                    let tz = (ctx.pos[2] - 1.0 + next_f64(ctx.rng) * 2.0).floor() as i32;
                    if ctx.lookup.get_block(tx, ty, tz) == 0
                        && (table().flags(ctx.lookup.get_block(tx, ty - 1, tz)) & PT_SOLID) != 0
                    {
                        if let Some(st) = self.carried_block.take() {
                            out.set_block = Some(([tx, ty, tz], st));
                        }
                    }
                }
            }
        }
        out
    }

    pub(super) fn on_hurt(&mut self, ctx: HurtBehaviorCtx<'_>) -> HurtBehaviorOut {
        if ctx.has_living_attacker {
            self.anger_ticks = 400 + next_int(ctx.rng, 381);
        }
        HurtBehaviorOut::default()
    }

    pub(super) fn meta_hash(&self) -> u64 {
        u64::from(self.carried_block.unwrap_or(0))
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        if !only_non_default || self.carried_block.is_some() {
            // Enderman.DATA_CARRY_STATE (index 16, serializer 15 = OPTIONAL_BLOCK_STATE: 0 = absent).
            b = b.typed_varint(16, 15, i32::from(self.carried_block.unwrap_or(0)));
            (b, true)
        } else {
            (b, false)
        }
    }
}

// ---- Endermite (`net.minecraft.world.entity.monster.Endermite`) ----

pub const ENDERMITE_MAX_LIFE: i32 = 2400;

#[derive(Clone, Debug)]
pub(super) struct EndermiteBehavior {
    lifetime: i32,
}

impl EndermiteBehavior {
    pub(super) fn new() -> Self {
        Self { lifetime: 0 }
    }

    #[inline]
    pub(super) fn lifetime(&self) -> i32 {
        self.lifetime
    }

    #[inline]
    pub(super) fn set_lifetime(&mut self, t: i32) {
        self.lifetime = t;
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if !ctx.no_ai {
            self.lifetime += 1;
            if self.lifetime >= ENDERMITE_MAX_LIFE {
                out.discard = true;
            }
        }
        out
    }
}

// ---- Guardian & ElderGuardian (`Guardian.java`, `ElderGuardian.java`) ----

#[derive(Clone, Debug)]
pub(super) struct GuardianBehavior {
    is_elder: bool,
    elder_effect_cd: i32,
}

impl GuardianBehavior {
    pub(super) fn new(is_elder: bool) -> Self {
        Self {
            is_elder,
            elder_effect_cd: 1200,
        }
    }

    /// Vanilla `Guardian.hurtServer`: thorns (2.0 magic) triggers ONLY when spikes extended
    /// (`!is_moving`) AND damage is direct melee (not projectile/thorns/indirect).
    #[inline]
    pub fn should_trigger_thorns(is_moving: bool, is_indirect_or_projectile: bool) -> bool {
        !is_moving && !is_indirect_or_projectile
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.no_ai {
            return out;
        }
        // Vanilla `GuardianAttackGoal`: back away if target player approaches within <3 blocks.
        if let Some(MobTarget::Player(slot)) = *ctx.target {
            if let Some(p) = ctx.players.by_slot(slot) {
                let d2 = dist_sq(*ctx.pos, p.pos);
                if d2 < 9.0 && ctx.in_water {
                    let dx = ctx.pos[0] - p.pos[0];
                    let dz = ctx.pos[2] - p.pos[2];
                    let len = (dx * dx + dz * dz).sqrt().max(1e-3);
                    ctx.vel[0] += (dx / len * 0.15 - ctx.vel[0]) * 0.25;
                    ctx.vel[2] += (dz / len * 0.15 - ctx.vel[2]) * 0.25;
                }
            }
        }
        // Elder Guardian Mining Fatigue III aura every 1200 ticks within 50 blocks.
        if self.is_elder {
            self.elder_effect_cd -= 1;
            if self.elder_effect_cd <= 0 {
                self.elder_effect_cd = 1200;
                if let Some((p, _)) = ctx.players.nearest(*ctx.pos, 50.0) {
                    out.grant_player_effect = Some((p.slot, 4, 6000, 2)); // Mining Fatigue III for 5m
                }
            }
        }
        out
    }
}

// ---- Shared repellent block scan helper ----

fn find_repellent<L: BlockLookup>(
    lookup: &mut L,
    bx: i32,
    by: i32,
    bz: i32,
    hr: i32,
    vr: i32,
    mask: u16,
) -> Option<[i32; 3]> {
    for dy in -vr..=vr {
        for dx in -hr..=hr {
            for dz in -hr..=hr {
                if (mob_block_flags(lookup.get_block(bx + dx, by + dy, bz + dz)) & mask) != 0 {
                    return Some([bx + dx, by + dy, bz + dz]);
                }
            }
        }
    }
    None
}
