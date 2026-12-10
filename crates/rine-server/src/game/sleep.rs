//! Sleeping in beds, the player side: `ServerPlayer.startSleepInBed` with
//! `getBedResult`, `LivingEntity.startSleeping` / `stopSleeping`,
//! `ServerPlayer.stopSleepInBed`, the sleep part of `Player.tick`, the sleep
//! block of `ServerLevel.tick`, `SleepStatus` and the respawn point.
//! The block side (click, occupied bit, stand-up cell) is `blocks/bed.rs`.
//!
//! Hooks: `level_tick` and `player_tick` run from `cmd::commands::world::tick`
//! (weather, then this, then `tickTime`); `bed_use` from `interact::use_item_on`;
//! `leave_bed` from the player command packet (action 0); `stop_sleep` when a
//! sleeper is hurt; `on_leave` and `update_status` around join and leave.

use super::blocks::bed::{self, BedUse};
use super::track;
use super::Game;
use crate::game::cmd::commands::world::Respawn;
use crate::out;
use rine_data::blocks::flag;
use rine_protocol::text::Text;
use rine_protocol::BlockPos;

/// `ServerboundPlayerCommandPacket.Action.STOP_SLEEPING` (action id 0).
pub const ACTION_STOP_SLEEPING: i32 = 0;
/// `ClientboundAnimatePacket.WAKE_UP`.
const ANIM_WAKE_UP: u8 = 2;
/// `Player.SLEEP_DURATION`: ticks in bed before the sleeper counts as deep asleep.
const SLEEP_DURATION: i32 = 100;
/// `Player.tick`: the wake-up counter after leaving the bed resets at 110.
const WAKE_UP_COUNTER_END: i32 = 110;
/// `Pose.SLEEPING` id in entity data index 6.
pub const POSE_SLEEPING: i32 = 2;
/// `Player.stopSleepInBed` countdown after a normal wake-up.
const AWAKE_COUNTDOWN: i32 = 100;

/// `SleepStatus`: the counts of the last update.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    active: i32,
    sleeping: i32,
}

impl Status {
    pub fn sleeping(&self) -> i32 {
        self.sleeping
    }
    /// `sleepersNeeded`.
    pub fn needed(&self, pct: i32) -> i32 {
        sleepers_needed(self.active, pct)
    }
    /// `areEnoughSleeping`.
    pub fn enough_sleeping(&self, pct: i32) -> bool {
        self.sleeping >= self.needed(pct)
    }
    /// `areEnoughDeepSleeping`, with the count of players asleep 100 ticks or more.
    pub fn enough_deep(&self, pct: i32, deep: i32) -> bool {
        deep >= self.needed(pct)
    }
    /// `removeAllSleepers`.
    pub fn remove_all_sleepers(&mut self) {
        self.sleeping = 0;
    }
}

/// `SleepStatus.sleepersNeeded`: `max(1, ceil(active * pct / 100f))`, with the
/// Java int product (it wraps on overflow) divided as a float.
pub fn sleepers_needed(active: i32, pct: i32) -> i32 {
    let f = active.wrapping_mul(pct) as f32 / 100.0;
    (f.ceil() as i32).max(1)
}

/// `SleepStatus.update` on new counts. Returns the new status and whether
/// someone is asleep and a count moved (then the action bar is updated).
fn recount(old: Status, active: i32, sleeping: i32) -> (Status, bool) {
    let changed = (old.sleeping > 0 || sleeping > 0) && (old.active != active || old.sleeping != sleeping);
    (Status { active, sleeping }, changed)
}

fn sleep_percentage(g: &Game) -> i32 {
    g.rules.int("players_sleeping_percentage")
}

/// `Level.isDarkOutside` for the overworld (`BedRule` `when_dark`).
fn dark_now(g: &Game) -> bool {
    let w = &g.cs.world.weather;
    bed::dark_outside(super::blocks::sky_darken(g.day_time, w.rain_level, w.thunder_level))
}

/// `BlockState.isSuffocating` for the cell above a bed (`Player.freeAt`), matching
/// vanilla 26.3 (`survival::is_suffocating`: glass/leaves allowed, solid opaque/soul_sand/farmland blocked).
fn suffocates(g: &Game, p: BlockPos) -> bool {
    super::survival::is_suffocating(g.world.get_block(p.x, p.y, p.z))
}

/// Vanilla `ServerPlayer.getBedResult` (`BedSleepingProblem.NOT_SAFE`):
/// returns true when any living hostile `Monster` (excluding calm `zombified_piglin`)
/// intersects the `16x10x16` AABB (`±8` horizontal, `±5` vertical) centered at the bed head's bottom center.
fn has_nearby_hostile_monster(g: &Game, dim: rine_world::DimensionId, head: BlockPos) -> bool {
    let cx = head.x as f64 + 0.5;
    let cy = head.y as f64;
    let cz = head.z as f64 + 0.5;
    let (min_x, max_x) = (cx - 8.0, cx + 8.0);
    let (min_y, max_y) = (cy - 5.0, cy + 5.0);
    let (min_z, max_z) = (cz - 8.0, cz + 8.0);
    let zpiglin_ty = rine_data::get().entities.id("zombified_piglin").map_or(u16::MAX, |i| i as u16);
    for e in &g.entities.list {
        if e.removed || e.dim != dim {
            continue;
        }
        let super::entity::Kind::Mob(m) = &e.kind else { continue };
        if m.dead {
            continue;
        }
        let prof = super::entity::ai::mobs::profile(e.ty);
        if prof.category != super::entity::ai::mobs::MobCategory::Monster {
            continue;
        }
        // `ZombifiedPiglin.isPreventingPlayerRest`: only when angry/targeting.
        if e.ty == zpiglin_ty && m.target.is_none() {
            continue;
        }
        let (w, h) = e.size();
        let hw = w * 0.5;
        if e.pos[0] + hw > min_x
            && e.pos[0] - hw < max_x
            && e.pos[1] + h > min_y
            && e.pos[1] < max_y
            && e.pos[2] + hw > min_z
            && e.pos[2] - hw < max_z
        {
            return true;
        }
    }
    false
}

#[inline]
fn is_straw_bed(st: u16) -> bool {
    static STRAW_BED_BLK: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    let id = *STRAW_BED_BLK.get_or_init(|| {
        rine_data::get().blocks.block("minecraft:straw_bed").map_or(u16::MAX, |b| b.id as u16)
    });
    id != u16::MAX && rine_data::get().blocks.state(st).block == id
}

fn overlay(g: &mut Game, slot: usize, key: &'static str) {
    if let Some(p) = g.player(slot) {
        p.send(out::action_bar(&Text::key(key)));
    }
}

/// `ServerLevel.updateSleepingPlayerList`: recount, and announce on the action
/// bar when someone sleeps and a count moved. Call after every join, leave,
/// sleep start and wake-up that records a change (`update_list`).
pub fn update_status(g: &mut Game) {
    if !g.players.iter().any(|p| p.is_some()) {
        return;
    }
    let (mut active, mut sleeping) = (0, 0);
    for p in g.players.iter().flatten() {
        if p.dim == rine_world::DimensionId::Overworld && p.gamemode != 3 {
            active += 1;
            if p.sleep.is_some() {
                sleeping += 1;
            }
        }
    }
    let (next, changed) = recount(g.sleep, active, sleeping);
    g.sleep = next;
    if changed {
        announce(g);
    }
}

/// `ServerLevel.announceSleepStatus`: skipped when the rule is above 100 (no skipping at all).
fn announce(g: &mut Game) {
    let pct = sleep_percentage(g);
    if pct > 100 {
        return;
    }
    let text = if g.sleep.enough_sleeping(pct) {
        Text::key("sleep.skipping_night")
    } else {
        Text::tr("sleep.players_sleeping", vec![Text::plain(g.sleep.sleeping().to_string()), Text::plain(g.sleep.needed(pct).to_string())])
    };
    let f = out::frame(out::action_bar(&text));
    for p in g.players.iter_mut().flatten() {
        if p.dim == rine_world::DimensionId::Overworld {
            p.send_frame(f.clone());
        }
    }
}

/// Right click on a bed half, after `BedBlock.useWithoutItem` decided what to do.
/// In dimensions where `!dim.bed_works()` (Nether & End), removes the bed and explodes (power 5.0, fire).
pub fn bed_use(g: &mut Game, slot: usize, b: BedUse) {
    let dim = g.player(slot).map_or(rine_world::DimensionId::Overworld, |p| p.dim);
    if !dim.bed_works() {
        if let BedUse::Sleep { head, facing } = b {
            let foot = bed::step_pos(head, crate::game::redstone::data::opposite(facing));
            g.dim_world_mut(dim).set_block(head, 0);
            g.dim_world_mut(dim).set_block(foot, 0);
            let center = [head.x as f64 + 0.5, head.y as f64 + 0.5, head.z as f64 + 0.5];
            super::explosion::explode_batch_cause(
                g,
                dim,
                vec![center],
                5.0,
                true,
                super::explosion::ExplosionKind::Block,
                "bad_respawn_point",
            );
        }
        return;
    }
    match b {
        BedUse::Occupied => overlay(g, slot, "block.minecraft.bed.occupied"),
        BedUse::Sleep { head, facing } => start_sleep(g, slot, head, facing),
    }
}

/// `ServerPlayer.startSleepInBed` with `getBedResult`, then `Player.startSleepInBed`.
fn start_sleep(g: &mut Game, slot: usize, head: BlockPos, facing: u8) {
    let (feet, dead, asleep, yaw, pitch, creative, dim) = match g.player(slot) {
        Some(p) => (p.pos, p.dead || p.health <= 0.0, p.sleep.is_some(), p.yaw, p.pitch, p.gamemode == 1, p.dim),
        None => return,
    };
    // OTHER_PROBLEM (dead, or already asleep): no message
    if dead || asleep {
        return;
    }
    if !bed::in_range(feet, head, facing) {
        return overlay(g, slot, "block.minecraft.bed.too_far_away");
    }
    let above = bed::step_pos(head, crate::game::redstone::data::UP);
    let blocked = suffocates(g, above) || suffocates(g, bed::step_pos(above, crate::game::redstone::data::opposite(facing)));
    if blocked {
        return overlay(g, slot, "block.minecraft.bed.obstructed");
    }
    // the overworld rule can set the spawn at any time (before the night check)
    set_respawn(g, slot, Respawn { dim: rine_world::DimensionId::Overworld, pos: [head.x, head.y, head.z], yaw, pitch, forced: false }, true);
    if !dark_now(g) {
        return overlay(g, slot, "block.minecraft.bed.no_sleep");
    }
    if !creative && has_nearby_hostile_monster(g, dim, head) {
        return overlay(g, slot, "block.minecraft.bed.not_safe");
    }

    // LivingEntity.startSleeping: occupied bit, pose, sleeping position, no motion
    let st = g.world.get_block(head.x, head.y, head.z);
    if !bed::is_bed(st) {
        return;
    }
    super::redstone::set_block(g, head, bed::with_occupied(st, true));
    let at = [head.x as f64 + 0.5, head.y as f64 + bed::SLEEP_HEIGHT + 0.125, head.z as f64 + 0.5];
    if let Some(p) = g.player(slot) {
        p.sleep = Some(head);
        p.pose = super::player::POSE_SLEEPING;
        p.sleep_timer = 0;
        p.vel = [0.0; 3];
        p.teleport(at[0], at[1], at[2], yaw, pitch);
    }
    track::flags_changed(g, slot);
    let stat = if is_straw_bed(st) {
        crate::stats::custom::SLEEP_IN_STRAW_BED
    } else {
        crate::stats::custom::SLEEP_IN_BED
    };
    g.award_custom_stat(slot, stat, 1);
    g.reset_stat(slot, crate::stats::StatKey::custom(crate::stats::custom::TIME_SINCE_REST));
    g.check_slept_advancements(slot);
    if sleep_percentage(g) > 100 {
        overlay(g, slot, "sleep.not_possible");
    }
    update_status(g);
}

/// `ServerPlayer.setRespawnPosition(config, showMessage)`: the chat line only
/// when the point actually moved.
pub(crate) fn set_respawn(g: &mut Game, slot: usize, r: Respawn, show: bool) {
    let Some(p) = g.player(slot) else { return };
    let moved = p.respawn.map_or(true, |o| o.pos != r.pos || o.dim != r.dim);
    p.respawn = Some(r);
    if show && moved {
        p.msg(&Text::key("block.minecraft.set_spawn"));
    }
}

/// `ServerPlayer.stopSleepInBed` with `LivingEntity.stopSleeping`: the wake-up
/// animation, the bed's occupied bit off, the stand-up cell and its yaw.
/// `forceful` leaves the countdown at 0 (else 100), as `Player.stopSleepInBed`.
pub fn stop_sleep(g: &mut Game, slot: usize, forceful: bool, update_list: bool) {
    let Some(p) = g.player(slot) else { return };
    let Some(head) = p.sleep else { return };
    let (eid, yaw) = (p.eid, p.yaw);
    let anim = out::frame(out::animate(eid, ANIM_WAKE_UP));
    track::send_to_trackers(g, eid, &anim);
    if let Some(p) = g.player(slot) {
        p.send_frame(anim);
    }
    let st = g.world.get_block(head.x, head.y, head.z);
    let (stand, new_yaw) = if bed::is_bed(st) {
        super::redstone::set_block(g, head, bed::with_occupied(st, false));
        match bed::stand_up(|q| g.world.get_block(q.x, q.y, q.z), head, bed::facing(st), yaw) {
            Some(feet) => (feet, bed::look_at_yaw(feet, head)),
            None => fallback_stand(head, yaw),
        }
    } else {
        fallback_stand(head, yaw)
    };
    let Some(p) = g.player(slot) else { return };
    p.sleep = None;
    p.pose = p.desired_pose();
    p.sleep_timer = countdown(forceful);
    p.teleport(stand[0], stand[1], stand[2], new_yaw, 0.0);
    track::flags_changed(g, slot);
    if update_list {
        update_status(g);
    }
}

/// `Player.stopSleepInBed` countdown: 0 after a forceful wake, else 100.
fn countdown(forceful: bool) -> i32 {
    if forceful {
        0
    } else {
        AWAKE_COUNTDOWN
    }
}

/// `LivingEntity.stopSleeping` when no stand-up cell is found: the cell above the bed.
fn fallback_stand(head: BlockPos, yaw: f32) -> ([f64; 3], f32) {
    let feet = [head.x as f64 + 0.5, head.y as f64 + 1.1, head.z as f64 + 0.5];
    (feet, yaw)
}

/// Packet action 0 (`STOP_SLEEPING`): wake up if asleep.
pub fn leave_bed(g: &mut Game, slot: usize) {
    if g.player(slot).is_some_and(|p| p.sleep.is_some()) {
        stop_sleep(g, slot, false, true);
    }
}

/// Disconnect (`ServerPlayer.disconnect`): wake up without a status update;
/// `Game::leave` recounts once the player is gone.
pub fn on_leave(g: &mut Game, slot: usize) {
    if g.player(slot).is_some_and(|p| p.sleep.is_some()) {
        stop_sleep(g, slot, true, false);
    }
}

/// `Player.tick` sleep part and `LivingEntity.checkBedExists`, once per tick.
/// Runs after the clock step, as `tickTime` comes before entity ticks in vanilla.
pub fn player_tick(g: &mut Game) {
    let slots: Vec<usize> = g.players.iter().enumerate().filter_map(|(i, p)| p.as_ref().map(|_| i)).collect();
    for slot in slots {
        let Some(p) = g.player(slot) else { continue };
        let (head, timer) = (p.sleep, p.sleep_timer);
        match head {
            Some(h) => {
                if let Some(p) = g.player(slot) {
                    p.sleep_timer = (timer + 1).min(SLEEP_DURATION);
                }
                let st = g.world.get_block(h.x, h.y, h.z);
                if bed::is_bed(st) {
                    // Player.tick: the bed no longer allows sleeping (morning came)
                    if !dark_now(g) {
                        stop_sleep(g, slot, false, true);
                    }
                } else {
                    // checkBedExists fails: the bed was removed
                    stop_sleep(g, slot, true, true);
                }
            }
            None => {
                if timer > 0 {
                    let next = timer + 1;
                    if let Some(p) = g.player(slot) {
                        p.sleep_timer = if next >= WAKE_UP_COUNTER_END { 0 } else { next };
                    }
                }
            }
        }
    }
}

/// `ServerLevel.tick` sleep block: when enough players sleep (and deep sleep
/// reached), skip to the next morning, wake everyone and reset the weather.
/// Runs after the weather step and before `tickTime`.
pub fn level_tick(g: &mut Game) {
    let pct = sleep_percentage(g);
    let deep = g.players.iter().flatten().filter(|p| p.sleep.is_some() && p.sleep_timer >= SLEEP_DURATION).count() as i32;
    if !(g.sleep.enough_sleeping(pct) && g.sleep.enough_deep(pct, deep)) {
        return;
    }
    if g.rules.bool("advance_time") {
        // moveToTimeMarker: an exact marker tick does not move; the clock is broadcast either way
        if let Some(t) = bed::skip_target(g.day_time) {
            g.day_time = t;
            g.cs.world.clock.partial = 0.0;
        }
        super::cmd::commands::world::broadcast_clock(g);
    }
    wake_all(g);
    if g.rules.bool("advance_weather") && g.cs.world.weather.rain_level > 0.2 {
        reset_weather(g);
    }
}

/// `ServerLevel.wakeUpAllPlayers`: no status update, each sleeper wakes with `stopSleepInBed(false, false)`.
/// Also runs Vanilla `CatRelaxOnOwnerGoal.giveMorningGift` for tamed non-sitting cats near woken players.
fn wake_all(g: &mut Game) {
    g.sleep.remove_all_sleepers();
    let slots: Vec<usize> = g.players.iter().enumerate().filter_map(|(i, p)| p.as_ref().filter(|p| p.sleep.is_some()).map(|_| i)).collect();
    let mut woken_owners: Vec<(uuid::Uuid, rine_world::DimensionId, [f64; 3])> = Vec::new();
    for s in slots {
        if let Some(p) = g.players.get(s).and_then(|o| o.as_ref()) {
            woken_owners.push((p.uuid, p.dim, p.pos));
        }
        stop_sleep(g, s, false, false);
    }
    // Vanilla `CatRelaxOnOwnerGoal.giveMorningGift`: `EnvironmentAttributes.CAT_WAKING_UP_GIFT_CHANCE` (0.7).
    if !woken_owners.is_empty() && g.rules.bool("mob_drops") {
        let cat_ty = rine_data::get().entities.id("cat").map_or(u16::MAX, |v| v as u16);
        let gift_chance = rine_world::systems::timeline::EnvironmentAttributeSystem::sample_float(
            rine_world::DimensionId::Overworld,
            g.day_time,
            g.cs.world.weather.rain_level,
            g.cs.world.weather.thunder_level,
            rine_world::systems::timeline::EnvironmentAttribute::CatWakingUpGiftChance,
        );
        let mut drops: Vec<(rine_world::DimensionId, [f64; 3], crate::stack::Stack)> = Vec::new();
        for e in &mut g.entities.list {
            if e.removed || e.ty != cat_ty {
                continue;
            }
            let super::entity::Kind::Mob(m) = &mut e.kind else { continue };
            if m.dead || m.is_baby || !m.tamed || m.sitting {
                continue;
            }
            let Some(owner) = m.owner_uuid else { continue };
            let Some(&(_, pdim, ppos)) = woken_owners.iter().find(|&&(u, d, _)| u == owner && d == e.dim) else {
                continue;
            };
            let dx = e.pos[0] - ppos[0];
            let dy = e.pos[1] - ppos[1];
            let dz = e.pos[2] - ppos[2];
            if dx * dx + dy * dy + dz * dz <= 100.0 {
                let roll = super::entity::ai::mobs::next_f32(&mut m.rng);
                if roll < gift_chance {
                    for tpl in crate::components::loot_catalog::roll_cat_morning_gift(&mut m.rng) {
                        drops.push((pdim, [ppos[0], ppos[1] + 0.5, ppos[2]], crate::stack::Stack {
                            item: tpl.item,
                            count: tpl.count,
                            damage: tpl.damage,
                            patch: tpl.patch,
                        }));
                    }
                }
            }
        }
        for (dim, pos, st) in drops {
            super::entity::spawn_item_in(g, dim, pos, [0.0, 0.2, 0.0], st, 10);
        }
    }
}

/// `ServerLevel.resetWeatherCycle`: no rain or thunder, and new random timers.
/// (Rine's weather flags flip at the next weather step; vanilla keys the
/// game event on the rain level, which is not modelled here.)
fn reset_weather(g: &mut Game) {
    let w = &mut g.cs.world.weather;
    w.raining = false;
    w.rain = 0;
    w.thundering = false;
    w.thunder = 0;
}

/// Where a respawning player appears: dimension, feet, yaw, pitch.
/// Consumes 1 Respawn Anchor charge on death respawn.
pub fn spawn_for(g: &mut Game, slot: usize) -> (rine_world::DimensionId, [f64; 3], f32, f32) {
    spawn_for_inner(g, slot, true)
}

/// Same as `spawn_for`, without consuming a Respawn Anchor charge (vanilla End exit portal).
pub fn spawn_for_end_exit(g: &mut Game, slot: usize) -> (rine_world::DimensionId, [f64; 3], f32, f32) {
    spawn_for_inner(g, slot, false)
}

fn gcd_i64(mut a: i64, mut b: i64) -> i64 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a.abs()
}

/// Vanilla `PlayerSpawnFinder.findSpawn` / `ServerPlayer.adjustSpawnLocation`:
/// samples random `(dx, dz)` inside `[-radius, radius]` around `g.spawn` (with `radius`
/// clamped to world border distance and 0 for Adventure mode), landing on a safe surface block.
pub fn adjust_world_spawn(g: &mut Game, slot: usize) -> [f64; 3] {
    let base = g.spawn;
    let is_adventure = g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| p.gamemode == 2);
    if is_adventure {
        return base;
    }
    let mut radius = g.rules.int("respawn_radius").max(0);
    if radius == 0 {
        return base;
    }
    let sx = base[0].floor() as i32;
    let sz = base[2].floor() as i32;
    let dist_to_border = g.cs.world.border.distance_to_border(sx as f64, sz as f64, g.tick).floor() as i32;
    if dist_to_border < radius {
        radius = dist_to_border;
    }
    if dist_to_border <= 1 {
        radius = 1;
    }
    if radius <= 0 {
        return base;
    }
    let side = (radius as i64) * 2 + 1;
    let area = (side * side).min(i32::MAX as i64).max(1);
    let attempts = area.min(64);
    let coprime = if area <= 16 {
        (area - 1).max(1)
    } else {
        let mut c = 17i64;
        while gcd_i64(c, area) != 1 {
            c += 1;
        }
        c
    };
    static SPAWN_NONCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let nonce = SPAWN_NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut rng = g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (slot as u64).wrapping_mul(0x517C_C1B7_2722_0A95)
        ^ nonce.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    rng = (rng ^ (rng >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    rng = (rng ^ (rng >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    rng ^= rng >> 31;
    let offset = (rng % (area as u64)) as i64;
    let b = &rine_data::get().blocks;
    let min_y = rine_world::DimensionId::Overworld.min_y();
    let max_y = rine_world::DimensionId::Overworld.max_y();
    for i in 0..attempts {
        let val = (offset + coprime * i) % area;
        let tx = sx + (val % side) as i32 - radius;
        let tz = sz + (val / side) as i32 - radius;
        if !g.world.is_loaded(tx, tz) {
            continue;
        }
        let top_y = g.world.height_motion_blocking(tx, tz).clamp(min_y, max_y);
        for y in (min_y..=top_y.min(max_y - 2)).rev() {
            let floor = g.world.get_block(tx, y, tz);
            if b.has(floor, flag::WATER | flag::LAVA) {
                break;
            }
            if b.has(floor, flag::SOLID) {
                let feet = g.world.get_block(tx, y + 1, tz);
                let head = g.world.get_block(tx, y + 2, tz);
                if !b.has(feet, flag::SOLID | flag::WATER | flag::LAVA)
                    && !b.has(head, flag::SOLID | flag::WATER | flag::LAVA)
                {
                    return [tx as f64 + 0.5, (y + 1) as f64, tz as f64 + 0.5];
                }
                break;
            }
        }
    }
    base
}

fn spawn_for_inner(g: &mut Game, slot: usize, consume_anchor: bool) -> (rine_world::DimensionId, [f64; 3], f32, f32) {
    let respawn = g.player(slot).and_then(|p| p.respawn);
    let Some(r) = respawn else {
        let pos = adjust_world_spawn(g, slot);
        return (rine_world::DimensionId::Overworld, pos, 0.0, 0.0);
    };
    match resolve_respawn(g, r, consume_anchor) {
        Some(v) => v,
        None => {
            if let Some(p) = g.player(slot) {
                p.respawn = None;
                p.send(out::game_event(0, 0.0));
            }
            let pos = adjust_world_spawn(g, slot);
            (rine_world::DimensionId::Overworld, pos, 0.0, 0.0)
        }
    }
}

/// `ServerPlayer.findRespawnAndUseSpawnBlock` for a bed, respawn anchor, or forced `/spawnpoint`.
fn resolve_respawn(g: &mut Game, r: Respawn, consume_anchor: bool) -> Option<(rine_world::DimensionId, [f64; 3], f32, f32)> {
    let head = BlockPos::new(r.pos[0], r.pos[1], r.pos[2]);
    let tick = g.tick;
    let cp = rine_world::ChunkPos::of_block(head.x, head.z);
    g.dim_world_mut(r.dim).ensure_chunk(cp, tick);
    let st = g.dim_world(r.dim).get_block(head.x, head.y, head.z);
    if r.forced {
        // `/spawnpoint`: the cell and the one above must not be solid (`isPossibleToRespawnInThis`)
        let above = g.dim_world(r.dim).get_block(head.x, head.y + 1, head.z);
        let b = &rine_data::get().blocks;
        if b.has(st, flag::SOLID) || b.has(above, flag::SOLID) {
            return None;
        }
        return Some((r.dim, [head.x as f64 + 0.5, head.y as f64 + 0.1, head.z as f64 + 0.5], r.yaw, r.pitch));
    }
    let b = &rine_data::get().blocks;
    // Respawn Anchor in Nether (`respawn_anchor_works`)
    if r.dim.respawn_anchor_works() && b.block_of(st).name == "minecraft:respawn_anchor" {
        let charges = crate::game::blocks::props::geti(st, crate::game::blocks::props::Pr::Charges);
        if charges <= 0 {
            return None;
        }
        let feet = find_anchor_stand_up(g.dim_world(r.dim), head)?;
        if consume_anchor {
            let next_st = crate::game::blocks::props::seti(st, crate::game::blocks::props::Pr::Charges, charges - 1);
            g.dim_world_mut(r.dim).set_block(head, next_st);
            let upd = out::frame(out::block_update(head, next_st));
            for p in g.players.iter_mut().flatten() {
                if p.dim == r.dim {
                    p.send_frame(upd.clone());
                }
            }
            let at = [head.x as f64 + 0.5, head.y as f64 + 0.5, head.z as f64 + 0.5];
            track::sound_near_dim(g, r.dim, "minecraft:block.respawn_anchor.deplete", 4, at, 1.0, 1.0, None);
        }
        return Some((r.dim, feet, bed::look_at_yaw(feet, head), 0.0));
    }
    if !r.dim.bed_works() || !bed::is_bed(st) {
        return None;
    }
    let feet = bed::stand_up(|q| g.dim_world(r.dim).get_block(q.x, q.y, q.z), head, bed::facing(st), r.yaw)?;
    Some((r.dim, feet, bed::look_at_yaw(feet, head), 0.0))
}

fn find_anchor_stand_up(w: &crate::game::world::World, pos: BlockPos) -> Option<[f64; 3]> {
    let b = &rine_data::get().blocks;
    const OFFSETS: [(i32, i32, i32); 26] = [
        (0, 0, -1), (-1, 0, 0), (0, 0, 1), (1, 0, 0),
        (-1, 0, -1), (1, 0, -1), (-1, 0, 1), (1, 0, 1),
        (0, -1, -1), (-1, -1, 0), (0, -1, 1), (1, -1, 0),
        (-1, -1, -1), (1, -1, -1), (-1, -1, 1), (1, -1, 1),
        (0, 1, -1), (-1, 1, 0), (0, 1, 1), (1, 1, 0),
        (-1, 1, -1), (1, 1, -1), (-1, 1, 1), (1, 1, 1),
        (0, 1, 0), (0, 2, 0),
    ];
    for (dx, dy, dz) in OFFSETS {
        let (x, y, z) = (pos.x + dx, pos.y + dy, pos.z + dz);
        let floor = w.get_block(x, y - 1, z);
        let feet = w.get_block(x, y, z);
        let head = w.get_block(x, y + 1, z);
        if b.has(floor, flag::SOLID)
            && !b.has(feet, flag::SOLID | flag::LAVA)
            && !b.has(head, flag::SOLID | flag::LAVA)
        {
            return Some([x as f64 + 0.5, y as f64, z as f64 + 0.5]);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleepers_needed_rounds_up_and_keeps_one() {
        assert_eq!(sleepers_needed(2, 50), 1);
        assert_eq!(sleepers_needed(3, 50), 2);
        assert_eq!(sleepers_needed(10, 100), 10);
        assert_eq!(sleepers_needed(0, 100), 1);
        // above 100 nobody can reach the count
        assert!(sleepers_needed(4, 101) > 4);
    }

    #[test]
    fn one_of_two_players_skips_at_fifty_percent_once_deep() {
        let mut s = Status::default();
        (s, _) = recount(s, 2, 1);
        assert!(s.enough_sleeping(50));
        // not deep yet: nobody has been in bed 100 ticks
        assert!(!s.enough_deep(50, 0));
        assert!(s.enough_deep(50, 1));
        // at 100 percent the one sleeper is not enough
        assert!(!s.enough_sleeping(100));
    }

    #[test]
    fn status_announces_only_while_someone_sleeps() {
        let none = Status { active: 2, sleeping: 0 };
        assert!(recount(none, 2, 1).1, "first sleeper");
        let one = Status { active: 2, sleeping: 1 };
        assert!(!recount(one, 2, 1).1, "no change");
        assert!(recount(one, 2, 0).1, "sleeper got up");
        assert!(!recount(none, 3, 0).1, "join with nobody asleep is silent");
        assert!(recount(one, 3, 1).1, "join while someone sleeps");
    }

    #[test]
    fn leave_packet_action_is_stop_sleeping() {
        // ServerboundPlayerCommandPacket.Action: STOP_SLEEPING is the first constant
        assert_eq!(ACTION_STOP_SLEEPING, 0);
    }

    #[test]
    fn awake_countdown_depends_on_how_it_ended() {
        // stopSleepInBed(true, _) -> 0, stopSleepInBed(false, _) -> 100
        assert_eq!(countdown(true), 0);
        assert_eq!(countdown(false), 100);
    }

    fn make_sleep_game(dim: rine_world::DimensionId, pos: [f64; 3]) -> (Game, usize) {
        rine_data::init();
        let mut cfg = crate::config::Config::default();
        cfg.vanilla_vegetation = false;
        cfg.generate_structures = false;
        cfg.view_distance = 2;
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = std::sync::Arc::new(crate::net::Shared {
            config: cfg,
            online: std::sync::atomic::AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        let mut g = Game::new(shared, new_rx, wake_rx, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
        let cp = rine_world::ChunkPos::of_block(pos[0].floor() as i32, pos[2].floor() as i32);
        let mut chunk = rine_world::Chunk::new_for(cp, dim);
        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        for lx in 0..16 {
            for lz in 0..16 {
                chunk.set(lx, 63, lz, stone);
            }
        }
        g.dim_world_mut(dim).chunks.insert(
            cp,
            crate::game::world::ChunkSlot {
                chunk: Box::new(chunk),
                frame: None,
                forget_frame: None,
                viewers: Vec::new(),
                idle_since: 0,
                uid: 1,
            },
        );
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let (out_tx, _out_rx) = tokio::sync::mpsc::unbounded_channel();
        let np = crate::net::NewPlayer {
            name: "Sleeper".into(),
            uuid: uuid::Uuid::new_v4(),
            properties: Vec::new(),
            info: crate::net::ClientInfo::default(),
            inbound: in_rx,
            outbound: out_tx,
            alive: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            backlog: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            addr: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
            saved: None,
        };
        let eid = g.alloc_eid();
        let mut p = crate::game::player::Player::new(np, 0, eid, pos, 0, 8);
        p.dim = dim;
        p.on_ground = true;
        g.by_eid.insert(eid, 0);
        g.players.push(Some(p));
        (g, 0)
    }

    #[test]
    fn suffocates_allows_glass_and_blocks_stone() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let glass = b.default_state("minecraft:glass");
        let stone = b.default_state("minecraft:stone");
        let air = b.default_state("minecraft:air");
        assert!(!super::super::survival::is_suffocating(air));
        assert!(!super::super::survival::is_suffocating(glass), "glass does not suffocate above a bed");
        assert!(super::super::survival::is_suffocating(stone), "stone suffocates above a bed");
    }

    #[test]
    fn not_safe_hostile_monster_check_and_straw_bed_stat() {
        let (mut g, slot) = make_sleep_game(rine_world::DimensionId::Overworld, [8.5, 64.0, 8.5]);
        let head = BlockPos::new(8, 64, 8);
        assert!(!has_nearby_hostile_monster(&g, rine_world::DimensionId::Overworld, head));

        // Spawn a zombie 4 blocks away (inside 8x5x8 box) -> blocks sleep
        let zombie_ty = rine_data::get().entities.id("zombie").unwrap() as u16;
        let z_eid = crate::game::entity::spawn_mob(&mut g, zombie_ty, [12.0, 64.0, 8.5]);
        assert!(has_nearby_hostile_monster(&g, rine_world::DimensionId::Overworld, head));
        if let Some(idx) = g.entities.slot_of(z_eid) {
            g.entities.list[idx].removed = true;
        }

        // Calm zombified_piglin (not angry at player) does NOT block sleep
        if let Some(zp_ty) = rine_data::get().entities.id("zombified_piglin") {
            let _ = crate::game::entity::spawn_mob(&mut g, zp_ty as u16, [10.0, 64.0, 8.5]);
            assert!(!has_nearby_hostile_monster(&g, rine_world::DimensionId::Overworld, head));
        }

        // straw_bed detection & Respawn Anchor deplete sends block update + sound
        let b = &rine_data::get().blocks;
        if let Some(sb) = b.block("minecraft:straw_bed") {
            assert!(is_straw_bed(sb.default_state as u16));
        }
        assert!(!is_straw_bed(b.default_state("minecraft:red_bed")));

        // Respawn Anchor deplete in Nether decrements charge and sends packets
        let (mut ng, nslot) = make_sleep_game(rine_world::DimensionId::Nether, [8.5, 64.0, 8.5]);
        let anchor_base = b.default_state("minecraft:respawn_anchor");
        let anchor_charged = crate::game::blocks::props::seti(anchor_base, crate::game::blocks::props::Pr::Charges, 2);
        let apos = BlockPos::new(8, 64, 8);
        ng.dim_world_mut(rine_world::DimensionId::Nether).set_block(apos, anchor_charged);
        ng.player(nslot).unwrap().out.clear();
        let res = resolve_respawn(
            &mut ng,
            Respawn { dim: rine_world::DimensionId::Nether, pos: [8, 64, 8], yaw: 0.0, pitch: 0.0, forced: false },
            true,
        );
        assert!(res.is_some(), "charged respawn anchor must resolve respawn");
        let after = ng.dim_world(rine_world::DimensionId::Nether).get_block(8, 64, 8);
        assert_eq!(crate::game::blocks::props::geti(after, crate::game::blocks::props::Pr::Charges), 1);
        assert!(ng.player(nslot).unwrap().out.len() >= 2, "must send block update + deplete sound");

        // respawn_radius stays 0 in Adventure mode
        g.player(slot).unwrap().gamemode = 2;
        let adv = adjust_world_spawn(&mut g, slot);
        assert_eq!(adv, g.spawn, "adventure mode disables spawn radius");
    }
}
