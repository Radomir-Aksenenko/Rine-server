//! Vanilla 26.3 per-species state machines for passive, ambient, and farm mobs:
//! `allay`, `armadillo`, `bat`, `bee`, `chicken`, `cow`/`mooshroom`, `pig`, `rabbit`, `sheep`, `sniffer`, `turtle`.

use super::{BehaviorTickCtx, BehaviorTickOut, HurtBehaviorCtx, HurtBehaviorOut, MobQuery};
use crate::game::entity::ai::mobs::{next_f32, next_f64, next_int, ROLE_UNDEAD};
use crate::game::entity::ai::path_type::{table, BlockLookup, PT_SOLID, PT_WATER};
use crate::game::entity::ai::sense::{
    carrot_crop_step, dist_sq, grow_crop_next_state, mob_block_flags, turtle_egg_state_for_count, BLK_BEEHIVE,
    BLK_FLOWER, BLK_JUKEBOX, BLK_SAND, BLK_SNIFFER_DIGGABLE,
};
use crate::out;
use uuid::Uuid;

// ---- Allay (`net.minecraft.world.entity.animal.allay.Allay`) ----

#[derive(Clone, Debug)]
pub(super) struct AllayBehavior {
    dancing: bool,
    duplication_cooldown: i32,
    jukebox_pos: Option<[i32; 3]>,
    liked_player: Option<Uuid>,
    liked_noteblock: Option<[i32; 3]>,
    noteblock_cooldown: i32,
    held_item: u32,
    carried_item: u32,
    carried_count: u8,
    pickup_cooldown: i32,
}

impl AllayBehavior {
    pub(super) fn new() -> Self {
        Self {
            dancing: false,
            duplication_cooldown: 0,
            jukebox_pos: None,
            liked_player: None,
            liked_noteblock: None,
            noteblock_cooldown: 0,
            held_item: 0,
            carried_item: 0,
            carried_count: 0,
            pickup_cooldown: 0,
        }
    }

    #[inline]
    pub(super) fn can_duplicate(&self) -> bool {
        self.duplication_cooldown == 0
    }

    #[inline]
    pub(super) fn is_dancing(&self) -> bool {
        self.dancing
    }

    pub(super) fn set_jukebox(&mut self, pos: [i32; 3], playing: bool) {
        if playing {
            self.jukebox_pos = Some(pos);
            self.dancing = true;
        } else if self.jukebox_pos == Some(pos) || self.jukebox_pos.is_none() {
            self.jukebox_pos = None;
            self.dancing = false;
        }
    }

    pub(super) fn set_liked_noteblock(&mut self, pos: [i32; 3]) {
        self.liked_noteblock = Some(pos);
        self.noteblock_cooldown = 600;
    }

    pub(super) fn give_item(&mut self, item_id: u32, player_uuid: Uuid) -> bool {
        if self.held_item != 0 || item_id == 0 {
            return false;
        }
        self.held_item = item_id;
        self.liked_player = Some(player_uuid);
        true
    }

    pub(super) fn take_item(&mut self) -> (u32, u32, u8) {
        let held = self.held_item;
        let carried = self.carried_item;
        let count = self.carried_count;
        self.held_item = 0;
        self.carried_item = 0;
        self.carried_count = 0;
        self.liked_player = None;
        (held, carried, count)
    }

    #[inline]
    pub(super) fn held_item(&self) -> u32 {
        self.held_item
    }

    pub(super) fn try_pickup_item(&mut self, item_id: u32, avail_count: u8) -> u8 {
        if self.held_item == 0 || self.held_item != item_id || self.pickup_cooldown > 0 || avail_count == 0 {
            return 0;
        }
        if self.carried_item != 0 && self.carried_item != item_id {
            return 0;
        }
        let max_s = crate::game::player::max_stack(item_id).clamp(1, 64) as u8;
        let space = max_s.saturating_sub(self.carried_count);
        let take = avail_count.min(space);
        if take > 0 {
            self.carried_item = item_id;
            self.carried_count = self.carried_count.saturating_add(take);
        }
        take
    }

    pub(super) fn try_duplicate(&mut self) -> bool {
        if self.dancing && self.duplication_cooldown == 0 {
            self.duplication_cooldown = 6000;
            true
        } else {
            false
        }
    }

    pub(super) fn on_hurt(&self, ctx: HurtBehaviorCtx) -> HurtBehaviorOut {
        if let (Some(liked), Some(atk)) = (self.liked_player, ctx.attacker_uuid) {
            if liked == atk {
                return HurtBehaviorOut { cancel: true, ..Default::default() };
            }
        }
        HurtBehaviorOut::default()
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.dancing as u64) | ((self.can_duplicate() as u64) << 1)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let mut wrote = false;
        if !only_non_default || self.dancing {
            b = b.boolean(16, self.dancing);
            wrote = true;
        }
        let can_dup = self.can_duplicate();
        if !only_non_default || !can_dup {
            b = b.boolean(17, can_dup);
            wrote = true;
        }
        (b, wrote)
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(&mut self, ctx: &mut BehaviorTickCtx<'_, L, M>) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        // Vanilla `Allay.aiStep`: regenerates 1.0 HP every 10 ticks (2 HP/s).
        if ctx.tick % 10 == 0 && *ctx.health > 0.0 && *ctx.health < ctx.max_health {
            *ctx.health = (*ctx.health + 1.0).min(ctx.max_health);
        }
        if self.duplication_cooldown > 0 {
            self.duplication_cooldown -= 1;
        }
        if self.pickup_cooldown > 0 {
            self.pickup_cooldown -= 1;
        }
        if self.noteblock_cooldown > 0 {
            self.noteblock_cooldown -= 1;
            if self.noteblock_cooldown == 0 {
                self.liked_noteblock = None;
            }
        }
        if ctx.hurt_time > 0 && self.dancing {
            self.dancing = false;
        }
        if self.dancing && ctx.tick % 20 == 0 {
            let still_valid = self.jukebox_pos.is_some_and(|jp| {
                let d2 = dist_sq(*ctx.pos, [jp[0] as f64 + 0.5, jp[1] as f64 + 0.5, jp[2] as f64 + 0.5]);
                d2 <= 64.0 * 64.0 && (mob_block_flags(ctx.lookup.get_block(jp[0], jp[1], jp[2])) & BLK_JUKEBOX) != 0
            });
            if !still_valid {
                self.dancing = false;
                self.jukebox_pos = None;
            }
        }
        // Fly toward liked noteblock or liked player when carrying matching items or holding an item.
        if !ctx.no_ai && self.held_item != 0 {
            let anchor = self
                .liked_noteblock
                .map(|nb| [nb[0] as f64 + 0.5, nb[1] as f64 + 1.0, nb[2] as f64 + 0.5])
                .or_else(|| {
                    self.liked_player
                        .and_then(|u| ctx.players.by_uuid(u))
                        .map(|p| [p.pos[0], p.eye_y, p.pos[2]])
                });
            if let Some(target) = anchor {
                let d2 = dist_sq(*ctx.pos, target);
                if self.carried_count > 0 && d2 <= 9.0 {
                    // Deliver carried item stack at anchor (`AllayAi.throwItems`).
                    if let Some(item_name) = rine_data::get()
                        .items
                        .items
                        .get(self.carried_item as usize)
                        .map(|i| i.name.as_str())
                    {
                        let short = item_name.strip_prefix("minecraft:").unwrap_or(item_name);
                        out.drop_item = Some((short, self.carried_count));
                    }
                    if let (Some(nb), Some(puuid)) = (self.liked_noteblock, self.liked_player) {
                        out.allay_drop = Some((puuid, nb, self.carried_item, self.carried_count));
                    }
                    self.carried_item = 0;
                    self.carried_count = 0;
                    self.pickup_cooldown = 60;
                    out.sound = Some(("minecraft:entity.allay.item_thrown", 6, 0.4, 1.0));
                } else if d2 > 9.0 && d2 <= 1024.0 {
                    let dx = target[0] - ctx.pos[0];
                    let dy = target[1] - ctx.pos[1];
                    let dz = target[2] - ctx.pos[2];
                    let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-3);
                    let spd = 0.22;
                    ctx.vel[0] += (dx / len * spd - ctx.vel[0]) * 0.2;
                    ctx.vel[1] += (dy / len * spd - ctx.vel[1]) * 0.2;
                    ctx.vel[2] += (dz / len * spd - ctx.vel[2]) * 0.2;
                    ctx.rot[0] = (dz.atan2(dx).to_degrees() as f32) - 90.0;
                    out.skip_goals = true;
                }
            }
        }
        out
    }
}

// ---- Armadillo (`net.minecraft.world.entity.animal.armadillo.Armadillo`) ----

pub const ARMADILLO_IDLE: u8 = 0;
pub const ARMADILLO_ROLLING: u8 = 1;
pub const ARMADILLO_SCARED: u8 = 2;
pub const ARMADILLO_UNROLLING: u8 = 3;

#[derive(Clone, Debug)]
pub(super) struct ArmadilloBehavior {
    state: u8,
    in_state_ticks: i32,
    scute_time: i32,
    danger_ticks: i32,
    peek_ticks: i32,
}

impl ArmadilloBehavior {
    pub(super) fn new(rng: &mut u64) -> Self {
        Self {
            state: ARMADILLO_IDLE,
            in_state_ticks: 0,
            scute_time: 6000 + next_int(rng, 6000), // 5-10 minutes (`pickNextScuteDropTime`)
            danger_ticks: 0,
            peek_ticks: 150 + next_int(rng, 301),
        }
    }

    #[inline]
    pub(super) fn state(&self) -> u8 {
        self.state
    }

    #[inline]
    pub(super) fn is_scared(&self) -> bool {
        self.state != ARMADILLO_IDLE
    }

    pub(super) fn on_hurt(&mut self, ctx: HurtBehaviorCtx) -> HurtBehaviorOut {
        let mut out = HurtBehaviorOut::default();
        if self.is_scared() {
            out.damage_sub = 1.0;
            out.damage_mult = 0.5;
            out.sound = Some("minecraft:entity.armadillo.hurt_reduced");
        }
        if ctx.is_environmental_panic {
            if self.is_scared() {
                self.state = ARMADILLO_IDLE;
                self.in_state_ticks = 0;
            }
        } else if ctx.has_living_attacker && !ctx.in_liquid {
            self.danger_ticks = 80;
            if self.state == ARMADILLO_IDLE {
                self.state = ARMADILLO_ROLLING;
                self.in_state_ticks = 0;
            }
        }
        out
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(&mut self, ctx: &mut BehaviorTickCtx<'_, L, M>) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        self.in_state_ticks = self.in_state_ticks.saturating_add(1);
        if self.danger_ticks > 0 {
            self.danger_ticks -= 1;
        }

        // Passive scute shedding (`Armadillo.customServerAiStep`: every 5-10 minutes when adult & alive).
        if !ctx.is_baby && *ctx.health > 0.0 && !ctx.no_ai {
            self.scute_time -= 1;
            if self.scute_time <= 0 {
                self.scute_time = 6000 + next_int(ctx.rng, 6000);
                out.drop_item = Some(("armadillo_scute", 1));
                let pitch = (next_f32(ctx.rng) - next_f32(ctx.rng)) * 0.2 + 1.0;
                out.sound = Some(("minecraft:entity.armadillo.scute_drop", 6, 1.0, pitch));
            }
        }

        if ctx.no_ai {
            return out;
        }

        let can_stay_rolled = !ctx.in_water && !ctx.in_lava && ctx.fire_ticks <= 0 && !ctx.has_rider;
        if !can_stay_rolled && self.is_scared() {
            self.state = ARMADILLO_IDLE;
            self.in_state_ticks = 0;
            out.sound = Some(("minecraft:entity.armadillo.unroll_finish", 6, 1.0, 1.0));
            return out;
        }

        // Scare detection: sprinting/mounted player, nearby undead (7x2x7), or recent living attacker.
        let threatened = self.danger_ticks > 0
            || ctx.players.any_scary_to_armadillo(ctx.dim, *ctx.pos)
            || ctx
                .mobs
                .nearest_matching(ctx.dim, *ctx.pos, 7.0, ROLE_UNDEAD, 0, ctx.eid, None)
                .is_some_and(|(s, _)| (s.pos[1] - ctx.pos[1]).abs() <= 2.0);
        if threatened {
            self.danger_ticks = self.danger_ticks.max(80);
        }

        match self.state {
            ARMADILLO_IDLE => {
                if threatened && can_stay_rolled {
                    self.state = ARMADILLO_ROLLING;
                    self.in_state_ticks = 0;
                    *ctx.in_love = 0;
                    ctx.nav.stop();
                    out.sound = Some(("minecraft:entity.armadillo.roll", 6, 1.0, 1.0));
                }
            }
            ARMADILLO_ROLLING => {
                out.skip_goals = true;
                ctx.nav.stop();
                if self.in_state_ticks > 10 {
                    self.state = ARMADILLO_SCARED;
                    self.in_state_ticks = 0;
                    self.peek_ticks = 150 + next_int(ctx.rng, 301);
                    out.sound = Some(("minecraft:entity.armadillo.land", 6, 1.0, 1.0));
                }
            }
            ARMADILLO_SCARED => {
                out.skip_goals = true;
                ctx.nav.stop();
                // Exact vanilla `ArmadilloAi.ArmadilloBallUp`: peek timer 150..=450t while danger > 75.
                self.peek_ticks -= 1;
                if self.peek_ticks <= 0 {
                    self.peek_ticks = 150 + next_int(ctx.rng, 301);
                    if *ctx.on_ground && self.danger_ticks > 75 {
                        out.entity_event = Some(64); // EntityEvent.ARMADILLO_PEEK
                        out.sound = Some(("minecraft:entity.armadillo.peek", 6, 1.0, 1.0));
                    }
                }
                if self.in_state_ticks >= 80 && !threatened {
                    self.state = ARMADILLO_UNROLLING;
                    self.in_state_ticks = 0;
                    out.sound = Some(("minecraft:entity.armadillo.unroll_start", 6, 1.0, 1.0));
                }
            }
            ARMADILLO_UNROLLING => {
                out.skip_goals = true;
                ctx.nav.stop();
                if threatened {
                    if self.in_state_ticks > 30 {
                        self.state = ARMADILLO_SCARED;
                    } else {
                        self.state = ARMADILLO_ROLLING;
                    }
                    self.in_state_ticks = 0;
                    out.sound = Some(("minecraft:entity.armadillo.roll", 6, 1.0, 1.0));
                } else if self.in_state_ticks >= 30 {
                    self.state = ARMADILLO_IDLE;
                    self.in_state_ticks = 0;
                    out.sound = Some(("minecraft:entity.armadillo.unroll_finish", 6, 1.0, 1.0));
                }
            }
            _ => {
                self.state = ARMADILLO_IDLE;
                self.in_state_ticks = 0;
            }
        }
        out
    }
}

// ---- Bat (`net.minecraft.world.entity.ambient.Bat`) ----

#[derive(Clone, Debug)]
pub(super) struct BatBehavior {
    resting: bool,
    target_pos: Option<[i32; 3]>,
}

impl BatBehavior {
    pub(super) fn new() -> Self {
        Self { resting: true, target_pos: None }
    }

    #[inline]
    pub(super) fn is_resting(&self) -> bool {
        self.resting
    }

    pub(super) fn on_hurt(&mut self) -> HurtBehaviorOut {
        self.resting = false;
        HurtBehaviorOut::default()
    }

    pub(super) fn meta_hash(&self) -> u64 {
        self.resting as u64
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let flags = self.resting as u8;
        if !only_non_default || flags != 0 {
            b = b.byte(16, flags);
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
        let bx = ctx.pos[0].floor() as i32;
        let by = ctx.pos[1].floor() as i32;
        let bz = ctx.pos[2].floor() as i32;
        let tb = table();
        let ceiling_solid = (tb.flags(ctx.lookup.get_block(bx, by + 1, bz)) & PT_SOLID) != 0;

        if self.resting {
            *ctx.vel = [0.0; 3];
            ctx.pos[1] = by as f64 + 1.0 - ctx.height;
            if ceiling_solid {
                if next_int(ctx.rng, 200) == 0 {
                    *ctx.y_head_rot = next_int(ctx.rng, 360) as f32;
                }
                if ctx.players.nearest_player(ctx.dim, *ctx.pos, 4.0, false).is_some() {
                    self.resting = false;
                    out.level_event = Some((1025, [bx, by, bz], 0)); // LevelEvent.SOUND_BAT_LIFTOFF
                }
            } else {
                self.resting = false;
                out.level_event = Some((1025, [bx, by, bz], 0));
            }
            out.skip_goals = true;
            out.skip_physics = self.resting;
            return out;
        }

        // Vanilla `Bat.tick` vertical damping + `customServerAiStep` flight steering.
        ctx.vel[1] *= 0.6;
        if let Some(tp) = self.target_pos {
            if ctx.lookup.get_block(tp[0], tp[1], tp[2]) != 0 || tp[1] <= rine_world::MIN_Y {
                self.target_pos = None;
            }
        }
        let need_new = self.target_pos.is_none_or(|tp| {
            next_int(ctx.rng, 30) == 0
                || dist_sq(*ctx.pos, [tp[0] as f64 + 0.5, tp[1] as f64 + 0.5, tp[2] as f64 + 0.5]) < 4.0
        });
        if need_new {
            let tx = (ctx.pos[0] + (next_int(ctx.rng, 7) - next_int(ctx.rng, 7)) as f64).floor() as i32;
            let ty = (ctx.pos[1] + next_int(ctx.rng, 6) as f64 - 2.0).floor() as i32;
            let tz = (ctx.pos[2] + (next_int(ctx.rng, 7) - next_int(ctx.rng, 7)) as f64).floor() as i32;
            self.target_pos = Some([tx, ty.clamp(rine_world::MIN_Y + 1, rine_world::MAX_Y - 2), tz]);
        }
        if let Some(tp) = self.target_pos {
            let dx = tp[0] as f64 + 0.5 - ctx.pos[0];
            let dy = tp[1] as f64 + 0.1 - ctx.pos[1];
            let dz = tp[2] as f64 + 0.5 - ctx.pos[2];
            ctx.vel[0] += (dx.signum() * 0.5 - ctx.vel[0]) * 0.1;
            ctx.vel[1] += (dy.signum() * 0.7 - ctx.vel[1]) * 0.1;
            ctx.vel[2] += (dz.signum() * 0.5 - ctx.vel[2]) * 0.1;
            ctx.rot[0] = (ctx.vel[2].atan2(ctx.vel[0]).to_degrees() as f32) - 90.0;
        }
        if next_int(ctx.rng, 100) == 0 && ceiling_solid {
            self.resting = true;
        }
        out.skip_goals = true;
        out
    }
}

// ---- Bee (`net.minecraft.world.entity.animal.bee.Bee`) ----

pub const BEE_FLAG_HAS_STUNG: u8 = 0x04;
pub const BEE_FLAG_HAS_NECTAR: u8 = 0x08;

#[derive(Clone, Debug)]
pub(super) struct BeeBehavior {
    hive_pos: Option<[i32; 3]>,
    flower_pos: Option<[i32; 3]>,
    pollinating_ticks: i32,
    ticks_without_nectar: i32,
    stay_out_of_hive: i32,
    crops_grown: u8,
    locate_cooldown: i32,
    anger_ticks: i32,
    has_nectar: bool,
}

impl BeeBehavior {
    pub(super) fn new(rng: &mut u64) -> Self {
        Self {
            hive_pos: None,
            flower_pos: None,
            pollinating_ticks: 0,
            ticks_without_nectar: 0,
            stay_out_of_hive: 0,
            crops_grown: 0,
            locate_cooldown: 20 + next_int(rng, 40),
            anger_ticks: 0,
            has_nectar: false,
        }
    }

    #[inline]
    pub(super) fn has_nectar(&self) -> bool {
        self.has_nectar
    }

    #[inline]
    pub(super) fn set_has_nectar(&mut self, v: bool) {
        self.has_nectar = v;
    }

    #[inline]
    pub(super) fn hive_pos(&self) -> Option<[i32; 3]> {
        self.hive_pos
    }

    #[inline]
    pub(super) fn set_hive_pos(&mut self, pos: Option<[i32; 3]>) {
        self.hive_pos = pos;
    }

    #[inline]
    pub(super) fn anger_ticks(&self) -> i32 {
        self.anger_ticks
    }

    #[inline]
    pub(super) fn set_anger_ticks(&mut self, t: i32) {
        self.anger_ticks = t.max(0);
    }

    pub(super) fn on_hurt(&mut self, rng: &mut u64) -> HurtBehaviorOut {
        self.anger_ticks = 400 + next_int(rng, 381); // 20-39s (`PERSISTENT_ANGER_TIME`)
        self.pollinating_ticks = 0;
        HurtBehaviorOut::default()
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(&mut self, ctx: &mut BehaviorTickCtx<'_, L, M>) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.no_ai {
            return out;
        }
        if self.stay_out_of_hive > 0 {
            self.stay_out_of_hive -= 1;
        }
        if self.locate_cooldown > 0 {
            self.locate_cooldown -= 1;
        }
        if self.anger_ticks > 0 {
            self.anger_ticks -= 1;
            if self.anger_ticks == 0 {
                *ctx.target = None;
            }
        }
        if !self.has_nectar {
            self.ticks_without_nectar = self.ticks_without_nectar.saturating_add(1);
        }

        // Crop fertilization while carrying nectar (`BeeGrowCropGoal`: up to 10 crops per pollination).
        if self.has_nectar && self.crops_grown < 10 && ctx.tick % 30 == 0 && ctx.mob_griefing {
            let bx = ctx.pos[0].floor() as i32;
            let by = ctx.pos[1].floor() as i32;
            let bz = ctx.pos[2].floor() as i32;
            for dy in 1..=2 {
                let st = ctx.lookup.get_block(bx, by - dy, bz);
                if let Some(next_st) = grow_crop_next_state(st) {
                    self.crops_grown += 1;
                    out.set_block = Some(([bx, by - dy, bz], next_st));
                    out.level_event = Some((2005, [bx, by - dy, bz], 0)); // bonemeal particles
                    break;
                }
            }
        }

        // Locate nearby hive (radius 8) or flower (radius 5) when cooldown reaches 0.
        if self.locate_cooldown == 0 {
            self.locate_cooldown = 200;
            let ox = ctx.pos[0].floor() as i32;
            let oy = ctx.pos[1].floor() as i32;
            let oz = ctx.pos[2].floor() as i32;
            if self.hive_pos.is_none_or(|hp| (mob_block_flags(ctx.lookup.get_block(hp[0], hp[1], hp[2])) & BLK_BEEHIVE) == 0) {
                self.hive_pos = scan_block_flag(ctx.lookup, [ox, oy, oz], 8, 4, BLK_BEEHIVE);
            }
            if !self.has_nectar
                && self.flower_pos.is_none_or(|fp| (mob_block_flags(ctx.lookup.get_block(fp[0], fp[1], fp[2])) & BLK_FLOWER) == 0)
            {
                self.flower_pos = scan_block_flag(ctx.lookup, [ox, oy, oz], 5, 3, BLK_FLOWER);
            }
        }

        // If angry / attacking, let combat goals run.
        if ctx.target.is_some() {
            return out;
        }

        let day_t = ctx.day_time.rem_euclid(24000);
        let is_night = (12000..23460).contains(&day_t);
        let wants_hive = self.stay_out_of_hive == 0 && (self.has_nectar || is_night || self.ticks_without_nectar > 3600);

        if wants_hive {
            if let Some(hp) = self.hive_pos {
                let target = [hp[0] as f64 + 0.5, hp[1] as f64 + 0.5, hp[2] as f64 + 0.5];
                let d2 = dist_sq(*ctx.pos, target);
                if d2 <= 4.0 {
                    out.enter_hive = Some(hp);
                    return out;
                }
                if d2 <= 48.0 * 48.0 {
                    steer_flying_toward(ctx, target, 0.25);
                    out.skip_goals = true;
                    return out;
                }
            }
        }

        // Pollinate flower (`BeePollinateGoal`: hover 400 ticks -> has_nectar = true).
        if !self.has_nectar && !is_night {
            if let Some(fp) = self.flower_pos {
                if (mob_block_flags(ctx.lookup.get_block(fp[0], fp[1], fp[2])) & BLK_FLOWER) == 0 {
                    self.flower_pos = None;
                    self.pollinating_ticks = 0;
                } else {
                    let target = [fp[0] as f64 + 0.5, fp[1] as f64 + 0.6, fp[2] as f64 + 0.5];
                    let d2 = dist_sq(*ctx.pos, target);
                    steer_flying_toward(ctx, target, if d2 < 2.25 { 0.1 } else { 0.25 });
                    if d2 <= 2.25 {
                        self.pollinating_ticks += 1;
                        if self.pollinating_ticks >= 400 {
                            self.has_nectar = true;
                            self.crops_grown = 0;
                            self.ticks_without_nectar = 0;
                            self.pollinating_ticks = 0;
                            out.sound = Some(("minecraft:entity.bee.pollinate", 6, 1.0, 1.0));
                        }
                    }
                    out.skip_goals = true;
                }
            }
        }
        out
    }
}

// ---- Chicken (`net.minecraft.world.entity.animal.chicken.Chicken`) ----

#[derive(Clone, Debug)]
pub(super) struct ChickenBehavior {
    is_chicken_jockey: bool,
}

impl ChickenBehavior {
    pub(super) fn new() -> Self {
        Self { is_chicken_jockey: false }
    }

    #[inline]
    pub(super) fn is_jockey(&self) -> bool {
        self.is_chicken_jockey
    }

    #[inline]
    pub(super) fn set_jockey(&mut self, v: bool) {
        self.is_chicken_jockey = v;
    }

    /// Vanilla 26.3 egg item name by chicken variant (`temperate`->`egg`, `warm`->`brown_egg`, `cold`->`blue_egg`).
    #[inline]
    pub fn egg_item_for_variant(variant: i32) -> &'static str {
        match variant {
            1 => "brown_egg",
            2 => "blue_egg",
            _ => "egg",
        }
    }
}

// ---- Mooshroom (`net.minecraft.world.entity.animal.cow.MushroomCow`) ----

#[derive(Clone, Debug)]
pub(super) struct MooshroomBehavior {
    stew_effect_id: u8,
    stew_effect_dur: i32,
}

impl MooshroomBehavior {
    pub(super) fn new() -> Self {
        Self { stew_effect_id: 0, stew_effect_dur: 0 }
    }

    /// Resolves vanilla 26.3 suspicious stew flower effect `(effect_id, duration_ticks)`.
    pub fn flower_stew_effect(item_short_name: &str) -> Option<(u8, i32)> {
        Some(match item_short_name {
            "dandelion" | "blue_orchid" => (23, 7),  // Saturation 0.35s
            "poppy" | "torchflower" => (16, 100),    // Night Vision 5s
            "allium" => (12, 80),                    // Fire Resistance 4s
            "azure_bluet" => (15, 160),              // Blindness 8s
            "red_tulip" | "orange_tulip" | "white_tulip" | "pink_tulip" => (18, 180), // Weakness 9s
            "oxeye_daisy" => (10, 160),              // Regeneration 8s
            "cornflower" => (8, 120),                // Jump Boost 6s
            "lily_of_the_valley" => (19, 240),       // Poison 12s
            "wither_rose" => (20, 160),              // Wither 8s
            "open_eyeblossom" => (15, 220),          // Blindness 11s
            "closed_eyeblossom" => (9, 140),         // Nausea 7s
            _ => return None,
        })
    }

    pub(super) fn feed_flower(&mut self, item_short_name: &str) -> bool {
        if self.stew_effect_id != 0 {
            return false;
        }
        if let Some((eff, dur)) = Self::flower_stew_effect(item_short_name) {
            self.stew_effect_id = eff;
            self.stew_effect_dur = dur;
            true
        } else {
            false
        }
    }

    pub(super) fn take_stew_effect(&mut self) -> Option<(u8, i32)> {
        if self.stew_effect_id == 0 {
            return None;
        }
        let res = (self.stew_effect_id, self.stew_effect_dur);
        self.stew_effect_id = 0;
        self.stew_effect_dur = 0;
        Some(res)
    }
}

// ---- Pig (`net.minecraft.world.entity.animal.pig.Pig`) ----

#[derive(Clone, Debug)]
pub(super) struct PigBehavior {
    saddled: bool,
    boost_time: i32,
    boost_total: i32,
}

impl PigBehavior {
    pub(super) fn new() -> Self {
        Self { saddled: false, boost_time: 0, boost_total: 0 }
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
        if self.boost_total > 0 {
            return false;
        }
        self.boost_time = 0;
        self.boost_total = 140 + next_int(rng, 841); // Vanilla `ItemBasedSteering.boost`: 140..=980 ticks
        true
    }

    pub(super) fn boost_factor(&self) -> f32 {
        if self.boost_total <= 0 {
            return 1.0;
        }
        let frac = (self.boost_time as f32 / self.boost_total as f32).clamp(0.0, 1.0);
        1.0 + 1.15 * (frac * std::f32::consts::PI).sin()
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.boost_total as u32 as u64) ^ ((self.saddled as u64) << 32)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        if !only_non_default || self.boost_total != 0 {
            b = b.varint(18, self.boost_total); // Pig.DATA_BOOST_TIME
            (b, true)
        } else {
            (b, false)
        }
    }

    pub(super) fn tick(&mut self) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if self.boost_total > 0 {
            self.boost_time += 1;
            if self.boost_time > self.boost_total {
                self.boost_time = 0;
                self.boost_total = 0;
            } else {
                out.speed_mult = Some(self.boost_factor());
            }
        }
        out
    }
}

// ---- Rabbit (`net.minecraft.world.entity.animal.rabbit.Rabbit`) ----

pub const RABBIT_VARIANT_EVIL: i32 = 99;

#[derive(Clone, Debug)]
pub(super) struct RabbitBehavior {
    jump_delay_ticks: i32,
    jump_ticks: i32,
    jump_duration: i32,
    was_on_ground: bool,
    more_carrot_ticks: i32,
}

impl RabbitBehavior {
    pub(super) fn new() -> Self {
        Self {
            jump_delay_ticks: 0,
            jump_ticks: 0,
            jump_duration: 0,
            was_on_ground: false,
            more_carrot_ticks: 0,
        }
    }

    #[inline]
    pub(super) fn wants_more_food(&self) -> bool {
        self.more_carrot_ticks <= 0
    }

    #[inline]
    pub(super) fn on_ate_carrot(&mut self) {
        self.more_carrot_ticks = 40;
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(&mut self, ctx: &mut BehaviorTickCtx<'_, L, M>) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if self.jump_ticks != self.jump_duration {
            self.jump_ticks += 1;
        } else if self.jump_duration != 0 {
            self.jump_ticks = 0;
            self.jump_duration = 0;
        }
        if ctx.no_ai {
            return out;
        }
        if self.jump_delay_ticks > 0 {
            self.jump_delay_ticks -= 1;
        }
        if self.more_carrot_ticks > 0 {
            self.more_carrot_ticks = (self.more_carrot_ticks - next_int(ctx.rng, 3)).max(0);
        }

        let is_evil = ctx.variant == RABBIT_VARIANT_EVIL;
        if !is_evil && ctx.mob_griefing && self.more_carrot_ticks <= 0 {
            let bx = ctx.pos[0].floor() as i32;
            let by = ctx.pos[1].floor() as i32;
            let bz = ctx.pos[2].floor() as i32;
            for &(dx, dz) in &[(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
                let st = ctx.lookup.get_block(bx + dx, by, bz + dz);
                if let Some((age, next_st)) = carrot_crop_step(st) {
                    if age >= 7 {
                        out.set_block = Some(([bx + dx, by, bz + dz], next_st));
                        out.level_event = Some((2001, [bx + dx, by, bz + dz], i32::from(st)));
                        self.more_carrot_ticks = 40;
                        break;
                    }
                }
            }
        }
        if is_evil {
            // Killer Bunny (`Rabbit.Variant.EVIL`): targets players & wolves, deals 8 dmg (base 3 + 5).
            if ctx.target.is_none() {
                if let Some((p, _)) = ctx.players.nearest_player(ctx.dim, *ctx.pos, 16.0, true) {
                    *ctx.target = Some(crate::game::entity::ai::sense::MobTarget::Player(p.slot));
                } else if let Some((w, _)) =
                    ctx.mobs.nearest_matching(ctx.dim, *ctx.pos, 16.0, crate::game::entity::ai::mobs::ROLE_WOLF, 0, ctx.eid, None)
                {
                    *ctx.target = Some(crate::game::entity::ai::sense::MobTarget::Mob(w.eid));
                }
            }
            if let Some(tgt) = *ctx.target {
                let tpos = match tgt {
                    crate::game::entity::ai::sense::MobTarget::Player(slot) => ctx.players.by_slot(slot).map(|p| p.pos),
                    crate::game::entity::ai::sense::MobTarget::Mob(eid) => ctx.mobs.by_eid(eid).map(|s| s.pos),
                };
                if let Some(tp) = tpos {
                    let d2 = dist_sq(*ctx.pos, tp);
                    ctx.nav.move_to([tp[0].floor() as i32, tp[1].floor() as i32, tp[2].floor() as i32], 0, 1.4);
                    if d2 <= 2.25 && ctx.tick % 20 == 0 {
                        match tgt {
                            crate::game::entity::ai::sense::MobTarget::Player(slot) => out.attack_player = Some((slot, 8.0)),
                            crate::game::entity::ai::sense::MobTarget::Mob(eid) => out.attack_mob = Some((eid, 8.0, 0.0)),
                        }
                        out.sound = Some(("minecraft:entity.rabbit.attack", 5, 1.0, 1.0));
                    }
                } else {
                    *ctx.target = None;
                }
            }
        }

        // Vanilla `Rabbit.customServerAiStep` hop cadence (`RabbitJumpControl`/`RabbitMoveControl`).
        if *ctx.on_ground {
            if !self.was_on_ground {
                self.jump_delay_ticks = if ctx.move_ctrl.speed_modifier < 2.2 { 10 } else { 3 };
            }
            if !ctx.nav.is_done() && self.jump_delay_ticks == 0 {
                let dx = ctx.move_ctrl.wanted_x - ctx.pos[0];
                let dz = ctx.move_ctrl.wanted_z - ctx.pos[2];
                if dx * dx + dz * dz > 1e-4 {
                    ctx.rot[0] = (dz.atan2(dx).to_degrees() as f32) - 90.0;
                }
                let jump_y = if ctx.move_ctrl.wanted_y > ctx.pos[1] + 0.5 {
                    0.5
                } else if ctx.move_ctrl.speed_modifier <= 0.6 {
                    0.2
                } else {
                    0.3
                };
                ctx.vel[1] = jump_y;
                let rad = (ctx.rot[0] as f64).to_radians();
                let hspd = (ctx.move_ctrl.speed_modifier * 0.16).clamp(0.08, 0.38);
                ctx.vel[0] += -rad.sin() * hspd;
                ctx.vel[2] += rad.cos() * hspd;
                *ctx.on_ground = false;
                self.jump_duration = 15;
                self.jump_ticks = 0;
                out.entity_event = Some(1); // EntityEvent.JUMP
                let pitch = ((next_f32(ctx.rng) - next_f32(ctx.rng)) * 0.2 + 1.0) * 0.8;
                out.sound = Some(("minecraft:entity.rabbit.jump", 6, 1.0, pitch));
            }
        }
        self.was_on_ground = *ctx.on_ground;
        out
    }
}

// ---- Sniffer (`net.minecraft.world.entity.animal.sniffer.Sniffer`) ----

pub const SNIFFER_IDLING: u8 = 0;
pub const SNIFFER_FEELING_HAPPY: u8 = 1;
pub const SNIFFER_SCENTING: u8 = 2;
pub const SNIFFER_SNIFFING: u8 = 3;
pub const SNIFFER_SEARCHING: u8 = 4;
pub const SNIFFER_DIGGING: u8 = 5;
pub const SNIFFER_RISING: u8 = 6;

#[derive(Clone, Debug)]
pub(super) struct SnifferBehavior {
    state: u8,
    state_ticks: i32,
    state_duration: i32,
    drop_seed_at_tick: i32,
    sniff_cooldown: i32,
    dig_target: Option<[i32; 3]>,
    explored: [[i32; 3]; 20],
    explored_len: u8,
    explored_cursor: u8,
}

impl SnifferBehavior {
    pub(super) fn new(rng: &mut u64) -> Self {
        Self {
            state: SNIFFER_IDLING,
            state_ticks: 0,
            state_duration: 40,
            drop_seed_at_tick: 0,
            sniff_cooldown: 100 + next_int(rng, 200),
            dig_target: None,
            explored: [[0; 3]; 20],
            explored_len: 0,
            explored_cursor: 0,
        }
    }

    #[inline]
    pub(super) fn state(&self) -> u8 {
        self.state
    }

    fn is_explored(&self, pos: [i32; 3]) -> bool {
        let len = (self.explored_len as usize).min(20);
        self.explored[..len].contains(&pos)
    }

    fn store_explored(&mut self, pos: [i32; 3]) {
        let idx = (self.explored_cursor as usize) % 20;
        self.explored[idx] = pos;
        self.explored_cursor = ((idx + 1) % 20) as u8;
        if self.explored_len < 20 {
            self.explored_len += 1;
        }
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.state as u64) ^ ((self.drop_seed_at_tick as u32 as u64) << 8)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let mut wrote = false;
        if !only_non_default || self.state != SNIFFER_IDLING {
            b = b.typed_varint(18, 35, i32::from(self.state)); // SNIFFER_STATE = 35
            wrote = true;
        }
        if !only_non_default || self.drop_seed_at_tick != 0 {
            b = b.varint(19, self.drop_seed_at_tick); // DATA_DROP_SEED_AT_TICK
            wrote = true;
        }
        (b, wrote)
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(&mut self, ctx: &mut BehaviorTickCtx<'_, L, M>) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.no_ai {
            return out;
        }
        if self.sniff_cooldown > 0 {
            self.sniff_cooldown -= 1;
        }
        self.state_ticks = self.state_ticks.saturating_add(1);

        // Interrupt digging/sniffing if hurt, in water, or in love.
        if (ctx.hurt_time > 0 || ctx.in_water || *ctx.in_love > 0) && self.state != SNIFFER_IDLING {
            self.state = SNIFFER_IDLING;
            self.state_ticks = 0;
            self.dig_target = None;
            return out;
        }

        match self.state {
            SNIFFER_IDLING => {
                if !ctx.is_baby && *ctx.on_ground && !ctx.has_rider && self.sniff_cooldown == 0 {
                    self.state = SNIFFER_SCENTING;
                    self.state_ticks = 0;
                    self.state_duration = 40 + next_int(ctx.rng, 41); // Vanilla 40..=80t
                    out.sound = Some(("minecraft:entity.sniffer.scenting", 6, 1.0, 1.0));
                }
            }
            SNIFFER_SCENTING => {
                if self.state_ticks >= self.state_duration {
                    self.state = SNIFFER_SNIFFING;
                    self.state_ticks = 0;
                    self.state_duration = 40 + next_int(ctx.rng, 41); // Vanilla 40..=80t
                    out.sound = Some(("minecraft:entity.sniffer.sniffing", 6, 1.0, 1.0));
                }
            }
            SNIFFER_SNIFFING => {
                out.skip_goals = true;
                ctx.nav.stop();
                if self.state_ticks >= self.state_duration {
                    // Find a diggable non-explored ground block within 10..18 blocks (`calculateDigPosition`).
                    let ox = ctx.pos[0].floor() as i32;
                    let oy = ctx.pos[1].floor() as i32;
                    let oz = ctx.pos[2].floor() as i32;
                    let mut found = None;
                    for attempt in 0..8 {
                        let range = 6 + attempt * 2;
                        let rx = ox + next_int(ctx.rng, range * 2 + 1) - range;
                        let rz = oz + next_int(ctx.rng, range * 2 + 1) - range;
                        for dy in -2..=2 {
                            let ry = oy + dy;
                            let below = ctx.lookup.get_block(rx, ry - 1, rz);
                            if ctx.lookup.get_block(rx, ry, rz) == 0
                                && (mob_block_flags(below) & BLK_SNIFFER_DIGGABLE) != 0
                                && !self.is_explored([rx, ry - 1, rz])
                            {
                                found = Some([rx, ry, rz]);
                                break;
                            }
                        }
                        if found.is_some() {
                            break;
                        }
                    }
                    if let Some(pos) = found {
                        self.dig_target = Some(pos);
                        self.state = SNIFFER_SEARCHING;
                        self.state_ticks = 0;
                        ctx.nav.move_to(pos, 1, 1.0);
                    } else {
                        self.state = SNIFFER_IDLING;
                        self.state_ticks = 0;
                        self.sniff_cooldown = 400;
                    }
                }
            }
            SNIFFER_SEARCHING => {
                out.skip_goals = true;
                let Some(dp) = self.dig_target else {
                    self.state = SNIFFER_IDLING;
                    return out;
                };
                // Vanilla `Sniffer.getHeadBlock()`: check diggable ground at head offset (2.25 blocks forward) or target.
                let yaw_rad = (ctx.rot[0] as f64).to_radians();
                let hx = (ctx.pos[0] - yaw_rad.sin() * 2.25).floor() as i32;
                let hy = ctx.pos[1].floor() as i32;
                let hz = (ctx.pos[2] + yaw_rad.cos() * 2.25).floor() as i32;
                let d2 = dist_sq(*ctx.pos, [dp[0] as f64 + 0.5, dp[1] as f64, dp[2] as f64 + 0.5]);
                if d2 <= 6.25 && *ctx.on_ground {
                    let head_ok = (mob_block_flags(ctx.lookup.get_block(hx, hy - 1, hz)) & BLK_SNIFFER_DIGGABLE) != 0;
                    let target_ok = (mob_block_flags(ctx.lookup.get_block(dp[0], dp[1] - 1, dp[2])) & BLK_SNIFFER_DIGGABLE) != 0;
                    if head_ok || target_ok {
                        self.state = SNIFFER_DIGGING;
                        self.state_ticks = 0;
                        self.state_duration = 160 + next_int(ctx.rng, 21); // Vanilla 160..=180t
                        self.drop_seed_at_tick = (ctx.tick as i32).wrapping_add(120);
                        ctx.nav.stop();
                        out.entity_event = Some(63); // EntityEvent.SNIFFER_DIGGING_SOUND
                        return out;
                    }
                }
                if self.state_ticks > 600 || ctx.nav.is_done() {
                    self.state = SNIFFER_IDLING;
                    self.state_ticks = 0;
                    self.dig_target = None;
                    self.sniff_cooldown = 400;
                }
            }
            SNIFFER_DIGGING => {
                out.skip_goals = true;
                ctx.nav.stop();
                if self.state_ticks == 120 {
                    // Exact vanilla `BuiltInLootTables.SNIFFER_DIGGING` via unified `components::loot_catalog`.
                    let rolled = crate::components::loot_catalog::roll_sniffer_digging(ctx.rng);
                    let seed = rolled
                        .first()
                        .and_then(|t| rine_data::get().items.get(t.item))
                        .map(|i| i.name.strip_prefix("minecraft:").unwrap_or(&i.name))
                        .unwrap_or("torchflower_seeds");
                    out.drop_item = Some((seed, 1));
                    out.sound = Some(("minecraft:entity.sniffer.drop_seed", 6, 1.0, 1.0));
                }
                if self.state_ticks >= self.state_duration {
                    if let Some(dp) = self.dig_target.take() {
                        self.store_explored([dp[0], dp[1] - 1, dp[2]]);
                    }
                    self.state = SNIFFER_RISING;
                    self.state_ticks = 0;
                    out.sound = Some(("minecraft:entity.sniffer.digging_stop", 6, 1.0, 1.0));
                }
            }
            SNIFFER_RISING => {
                out.skip_goals = true;
                ctx.nav.stop();
                if self.state_ticks >= 40 {
                    self.state = SNIFFER_FEELING_HAPPY;
                    self.state_ticks = 0;
                    self.state_duration = 40 + next_int(ctx.rng, 61); // Vanilla 40..=100t
                    out.sound = Some(("minecraft:entity.sniffer.happy", 6, 1.0, 1.0));
                }
            }
            SNIFFER_FEELING_HAPPY => {
                out.skip_goals = true;
                ctx.nav.stop();
                if self.state_ticks >= self.state_duration {
                    self.state = SNIFFER_IDLING;
                    self.state_ticks = 0;
                    self.sniff_cooldown = 9600; // Vanilla 8 minutes cooldown after digging
                }
            }
            _ => {
                self.state = SNIFFER_IDLING;
                self.state_ticks = 0;
            }
        }
        out
    }
}

// ---- Turtle (`net.minecraft.world.entity.animal.turtle.Turtle`) ----

#[derive(Clone, Debug)]
pub(super) struct TurtleBehavior {
    home_pos: Option<[i32; 3]>,
    has_egg: bool,
    laying_egg: bool,
    lay_egg_counter: i32,
    going_home: bool,
    was_baby: bool,
}

impl TurtleBehavior {
    pub(super) fn new() -> Self {
        Self {
            home_pos: None,
            has_egg: false,
            laying_egg: false,
            lay_egg_counter: 0,
            going_home: false,
            was_baby: false,
        }
    }

    #[inline]
    pub(super) fn has_egg(&self) -> bool {
        self.has_egg
    }

    #[inline]
    pub(super) fn set_has_egg(&mut self, v: bool) {
        self.has_egg = v;
        if !v {
            self.laying_egg = false;
            self.lay_egg_counter = 0;
        }
    }

    #[inline]
    pub(super) fn set_home_pos(&mut self, pos: [i32; 3]) {
        self.home_pos = Some(pos);
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.has_egg as u64) | ((self.laying_egg as u64) << 1)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let mut wrote = false;
        if !only_non_default || self.has_egg {
            b = b.boolean(18, self.has_egg); // Turtle.HAS_EGG
            wrote = true;
        }
        if !only_non_default || self.laying_egg {
            b = b.boolean(19, self.laying_egg); // Turtle.LAYING_EGG
            wrote = true;
        }
        (b, wrote)
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(&mut self, ctx: &mut BehaviorTickCtx<'_, L, M>) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        let bx = ctx.pos[0].floor() as i32;
        let by = ctx.pos[1].floor() as i32;
        let bz = ctx.pos[2].floor() as i32;
        if self.home_pos.is_none() {
            self.home_pos = Some([bx, by, bz]);
        }

        // Vanilla `Turtle.ageBoundaryReached`: baby growing into adult drops `turtle_scute`!
        if self.was_baby && !ctx.is_baby {
            out.drop_item = Some(("turtle_scute", 1));
        }
        self.was_baby = ctx.is_baby;

        if ctx.no_ai {
            return out;
        }

        // Pregnant turtle returns home and lays 1-4 `turtle_egg` on sand.
        if self.has_egg {
            let hp = self.home_pos.unwrap_or([bx, by, bz]);
            let home_d2 = dist_sq(*ctx.pos, [hp[0] as f64 + 0.5, hp[1] as f64, hp[2] as f64 + 0.5]);
            if home_d2 > 81.0 {
                self.going_home = true;
                if ctx.nav.is_done() {
                    ctx.nav.move_to(hp, 1, 1.0);
                }
                out.skip_goals = true;
                return out;
            }
            self.going_home = false;
            let on_sand = !ctx.in_water
                && (mob_block_flags(ctx.lookup.get_block(bx, by - 1, bz)) & BLK_SAND) != 0
                && ctx.lookup.get_block(bx, by, bz) == 0;
            if on_sand {
                ctx.nav.stop();
                if !self.laying_egg {
                    self.laying_egg = true;
                    self.lay_egg_counter = 1;
                } else {
                    self.lay_egg_counter += 1;
                    if self.lay_egg_counter % 5 == 0 {
                        let sand_st = ctx.lookup.get_block(bx, by - 1, bz);
                        out.level_event = Some((2001, [bx, by, bz], i32::from(sand_st)));
                    }
                    if self.lay_egg_counter > 200 {
                        let count = (1 + next_int(ctx.rng, 4)) as u8;
                        out.set_block = Some(([bx, by, bz], turtle_egg_state_for_count(count)));
                        let pitch = 0.9 + next_f32(ctx.rng) * 0.2;
                        out.sound = Some(("minecraft:entity.turtle.lay_egg", 4, 0.3, pitch));
                        self.has_egg = false;
                        self.laying_egg = false;
                        self.lay_egg_counter = 0;
                        *ctx.in_love = 600;
                    }
                }
                out.skip_goals = true;
                return out;
            }
            // Walk to nearest sand block near home.
            if ctx.nav.is_done() {
                if let Some(sp) = scan_block_flag(ctx.lookup, [bx, by, bz], 8, 3, BLK_SAND) {
                    if ctx.lookup.get_block(sp[0], sp[1] + 1, sp[2]) == 0 {
                        ctx.nav.move_to([sp[0], sp[1] + 1, sp[2]], 0, 1.0);
                    }
                }
            }
            out.skip_goals = true;
            return out;
        }

        // Baby turtles or non-pregnant turtles on land seek nearby water (`TurtleGoToWaterGoal`).
        if !ctx.in_water && ctx.nav.is_done() && ctx.tick % 20 == 0 {
            let tb = table();
            let mut water = None;
            'scan: for r in 1..=12 {
                for dy in -2..=1 {
                    for &(dx, dz) in &[(r, 0), (-r, 0), (0, r), (0, -r), (r, r), (-r, -r)] {
                        let wx = bx + dx;
                        let wy = by + dy;
                        let wz = bz + dz;
                        if (tb.flags(ctx.lookup.get_block(wx, wy, wz)) & PT_WATER) != 0 {
                            water = Some([wx, wy, wz]);
                            break 'scan;
                        }
                    }
                }
            }
            if let Some(wp) = water {
                ctx.nav.move_to(wp, 0, if ctx.is_baby { 2.0 } else { 1.0 });
            }
        }
        out
    }
}

// ---- Shared zero-allocation helpers ----

#[inline]
fn steer_flying_toward<L: BlockLookup, M: MobQuery>(ctx: &mut BehaviorTickCtx<'_, L, M>, target: [f64; 3], spd: f64) {
    let dx = target[0] - ctx.pos[0];
    let dy = target[1] - ctx.pos[1];
    let dz = target[2] - ctx.pos[2];
    let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-3);
    let jitter = (next_f64(ctx.rng) - 0.5) * 0.02;
    ctx.vel[0] += (dx / len * spd - ctx.vel[0]) * 0.2 + jitter;
    ctx.vel[1] += (dy / len * spd - ctx.vel[1]) * 0.2;
    ctx.vel[2] += (dz / len * spd - ctx.vel[2]) * 0.2 + jitter;
    ctx.rot[0] = (dz.atan2(dx).to_degrees() as f32) - 90.0;
}

pub(super) fn scan_block_flag<L: BlockLookup>(
    lookup: &mut L,
    origin: [i32; 3],
    xz_r: i32,
    y_r: i32,
    flag: u16,
) -> Option<[i32; 3]> {
    let mut best: Option<([i32; 3], i32)> = None;
    for dx in -xz_r..=xz_r {
        for dz in -xz_r..=xz_r {
            let x = origin[0] + dx;
            let z = origin[2] + dz;
            if !lookup.is_chunk_loaded(x >> 4, z >> 4) {
                continue;
            }
            for dy in -y_r..=y_r {
                let y = origin[1] + dy;
                if (mob_block_flags(lookup.get_block(x, y, z)) & flag) != 0 {
                    let d2 = dx * dx + dy * dy + dz * dz;
                    if best.is_none_or(|(_, bd)| d2 < bd) {
                        best = Some(([x, y, z], d2));
                    }
                }
            }
        }
    }
    best.map(|(p, _)| p)
}
