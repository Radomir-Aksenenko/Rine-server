//! Zero-allocation vanilla 26.3 `GoalSelector` execution for all farm, combat, and boss goals.

mod extra;
pub mod types;

#[allow(unused_imports)]
pub use self::types::{register_default_goals, CrossbowState, GoalKind, GoalMob, GoalSelector, GoalSlot, FLAG_JUMP, FLAG_LOOK, FLAG_MOVE, FLAG_TARGET};
use super::mobs::{
    next_f32, next_f64, next_int, profile, MobArchetype, ROLE_ADULT, ROLE_BREEDING, ROLE_CREEPER,
    ROLE_PANICKING, ROLE_SCHOOLING_FISH, ROLE_SITTING, ROLE_TAMED,
};
use super::path_type::{get_path_type_static, BlockLookup, NavMode};
pub use super::sense::{
    carrot_crop_step, dist_sq, edible_grass_lut, has_line_of_sight, is_being_stared_at, land_random_pos,
    pos_away_from, tempt_food_mask, try_teleport_to_owner, turtle_egg_block_id, water_random_pos, MobTarget,
    PlayerIndex, ProjectileShot, SpecialRangedKind, TargetSnap,
};
use super::behaviors::{MobProbe, MobQuery};
use super::spatial::MobSpatialGrid;
use rine_world::{MAX_Y, MIN_Y};

impl MobQuery for MobSpatialGrid {
    #[inline]
    fn nearest_matching(
        &self,
        dim: rine_world::DimensionId,
        pos: [f64; 3],
        max_dist: f64,
        req_mask: u64,
        forbid_mask: u64,
        exclude_eid: i32,
        same_ty: Option<u16>,
    ) -> Option<(MobProbe, f64)> {
        MobSpatialGrid::nearest_matching(self, dim, pos, max_dist, req_mask, forbid_mask, exclude_eid, same_ty).map(
            |(s, d2)| {
                (
                    MobProbe {
                        eid: s.eid,
                        ty: s.ty,
                        pos: s.pos,
                        eye_y: s.eye_y,
                        role_mask: s.role_mask,
                    },
                    d2,
                )
            },
        )
    }

    #[inline]
    fn nearest_matching_all(
        &self,
        dim: rine_world::DimensionId,
        pos: [f64; 3],
        max_dist: f64,
        req_mask: u64,
        forbid_mask: u64,
        exclude_eid: i32,
        same_ty: Option<u16>,
    ) -> Option<(MobProbe, f64)> {
        MobSpatialGrid::nearest_matching_all(self, dim, pos, max_dist, req_mask, forbid_mask, exclude_eid, same_ty).map(
            |(s, d2)| {
                (
                    MobProbe {
                        eid: s.eid,
                        ty: s.ty,
                        pos: s.pos,
                        eye_y: s.eye_y,
                        role_mask: s.role_mask,
                    },
                    d2,
                )
            },
        )
    }

    #[inline]
    fn by_eid(&self, eid: i32) -> Option<MobProbe> {
        MobSpatialGrid::by_eid(self, eid).map(|s| MobProbe {
            eid: s.eid,
            ty: s.ty,
            pos: s.pos,
            eye_y: s.eye_y,
            role_mask: s.role_mask,
        })
    }

    #[inline]
    fn end_crystal_count(&self, dim: rine_world::DimensionId) -> u32 {
        MobSpatialGrid::end_crystal_count(self, dim)
    }
}

impl GoalMob<'_> {
    #[inline]
    fn resolve_mob_target(&self, tgt: MobTarget, players: &PlayerIndex, mobs: &MobSpatialGrid) -> Option<TargetSnap> {
        match tgt {
            MobTarget::Player(slot) => {
                let p = players.by_slot(slot)?;
                if p.dim != self.dim || p.dead || p.gamemode == 1 || p.gamemode == 3 {
                    return None;
                }
                Some(TargetSnap {
                    pos: p.pos,
                    eye_y: p.eye_y,
                    width: p.width,
                })
            }
            MobTarget::Mob(eid) => {
                let s = mobs.by_eid(eid)?;
                if s.dim != self.dim {
                    return None;
                }
                Some(TargetSnap {
                    pos: s.pos,
                    eye_y: s.eye_y,
                    width: s.hw * 2.0,
                })
            }
        }
    }

    #[inline]
    fn resolve_target(&self, players: &PlayerIndex, mobs: &MobSpatialGrid) -> Option<TargetSnap> {
        self.resolve_mob_target((*self.target)?, players, mobs)
    }

    #[inline]
    fn resolve_target_with_eid(&self, players: &PlayerIndex, mobs: &MobSpatialGrid) -> Option<(i32, TargetSnap)> {
        match (*self.target)? {
            MobTarget::Player(slot) => {
                let p = players.by_slot(slot)?;
                if p.dim != self.dim || p.dead || p.gamemode == 1 || p.gamemode == 3 {
                    return None;
                }
                Some((p.eid, TargetSnap { pos: p.pos, eye_y: p.eye_y, width: p.width }))
            }
            MobTarget::Mob(eid) => {
                let s = mobs.by_eid(eid)?;
                if s.dim != self.dim {
                    return None;
                }
                Some((s.eid, TargetSnap { pos: s.pos, eye_y: s.eye_y, width: s.hw * 2.0 }))
            }
        }
    }
}

/// Vanilla `BreedGoal.getFreePartner` + `Animal.canMate` / `Wolf.canMate` / `Cat.canMate`.
#[inline]
pub fn find_breed_partner(
    mobs: &MobSpatialGrid,
    dim: rine_world::DimensionId,
    eid: i32,
    ty: u16,
    mob_name: &str,
    pos: [f64; 3],
    tamed: bool,
    sitting: bool,
) -> Option<i32> {
    if mob_name == "wolf" && (!tamed || sitting) {
        return None;
    }
    if mob_name == "cat" && !tamed {
        return None;
    }
    let mut req = ROLE_ADULT | ROLE_BREEDING;
    let mut forbid = ROLE_PANICKING;
    if mob_name == "wolf" {
        req |= ROLE_TAMED;
        forbid |= ROLE_SITTING;
    } else if mob_name == "cat" {
        req |= ROLE_TAMED;
    }
    mobs.nearest_matching_all(dim, pos, 8.0, req, forbid, eid, Some(ty)).map(|(s, _)| s.eid)
}

/// Resolves an entity id into a `MobTarget` that a tamed `Wolf` is willing to attack (`Wolf.wantsToAttack`).
#[inline]
pub fn resolve_wolf_retaliate_target(
    target_eid: i32,
    owner_slot: usize,
    mobs: &MobSpatialGrid,
    players: &PlayerIndex,
) -> Option<MobTarget> {
    if let Some(p) = players.by_eid(target_eid) {
        if p.slot != owner_slot && !p.dead && p.gamemode != 1 && p.gamemode != 3 {
            return Some(MobTarget::Player(p.slot));
        }
        return None;
    }
    let s = mobs.by_eid(target_eid)?;
    if (s.role_mask & (ROLE_CREEPER | ROLE_TAMED)) != 0 {
        return None;
    }
    if profile(s.ty).archetype == MobArchetype::Ghast {
        return None;
    }
    Some(MobTarget::Mob(s.eid))
}

pub fn tick_selector<const N: usize, L: BlockLookup>(
    sel: &mut GoalSelector<N>,
    mob: &mut GoalMob<'_>,
    lookup: &mut L,
    players: &PlayerIndex,
    mobs: &MobSpatialGrid,
    tick: u64,
    is_day: bool,
) {
    let full_eval = ((tick as i64 + mob.eid as i64) & 1) == 0;

    if full_eval {
        for i in 0..sel.len {
            let Some(slot) = sel.slots[i].as_mut() else { continue };
            if !slot.running {
                continue;
            }
            let flags = slot.kind.flags();
            let flag_locked_elsewhere = (flags & sel.disabled_flags) != 0 || (0..4).any(|b| (flags & (1 << b)) != 0 && sel.locked_flags[b] != i as u8);
            if flag_locked_elsewhere || !can_continue(&mut slot.kind, mob, lookup, players, mobs, tick, is_day) {
                stop_goal(&mut slot.kind, mob);
                slot.running = false;
                for b in 0..4 {
                    if sel.locked_flags[b] == i as u8 {
                        sel.locked_flags[b] = u8::MAX;
                    }
                }
            }
        }

        for i in 0..sel.len {
            let (flags, prio, already) = match &sel.slots[i] {
                Some(s) => (s.kind.flags(), s.priority, s.running),
                None => continue,
            };
            if already || (flags & sel.disabled_flags) != 0 || !sel.can_replace_all_flags(i, flags, prio) {
                continue;
            }
            let can = match sel.slots[i].as_mut() {
                Some(s) => can_use(&mut s.kind, mob, lookup, players, mobs, tick, is_day),
                None => false,
            };
            if !can {
                continue;
            }
            for b in 0..4 {
                if (flags & (1 << b)) != 0 {
                    let prev = sel.locked_flags[b];
                    if prev != u8::MAX && (prev as usize) != i {
                        let pi = prev as usize;
                        if let Some(ps) = sel.slots[pi].as_mut() {
                            if ps.running {
                                stop_goal(&mut ps.kind, mob);
                                ps.running = false;
                            }
                        }
                        for lb in &mut sel.locked_flags {
                            if *lb == prev {
                                *lb = u8::MAX;
                            }
                        }
                    }
                    sel.locked_flags[b] = i as u8;
                }
            }
            if let Some(s) = sel.slots[i].as_mut() {
                start_goal(&mut s.kind, mob, lookup, players, mobs);
                s.running = true;
            }
        }

        for i in 0..sel.len {
            if let Some(s) = sel.slots[i].as_mut() {
                if s.running {
                    tick_goal(&mut s.kind, mob, lookup, players, mobs, tick);
                }
            }
        }
    } else {
        for i in 0..sel.len {
            if let Some(s) = sel.slots[i].as_mut() {
                if s.running && s.kind.requires_update_every_tick() {
                    tick_goal(&mut s.kind, mob, lookup, players, mobs, tick);
                }
            }
        }
    }
}

/// Vanilla `Spider`: neutral when `getLightLevelDependentMagicValue() >= 0.5F` (raw brightness >= 12).
fn is_day_dark_enough<L: BlockLookup>(lookup: &mut L, pos: [f64; 3], eye_y: f64, sky_darken: u8) -> bool {
    let bx = pos[0].floor() as i32;
    let by = eye_y.floor() as i32;
    let bz = pos[2].floor() as i32;
    lookup.raw_brightness(bx, by, bz, sky_darken) < 12
}

fn can_use<L: BlockLookup>(
    kind: &mut GoalKind,
    mob: &mut GoalMob<'_>,
    lookup: &mut L,
    players: &PlayerIndex,
    mobs: &MobSpatialGrid,
    tick: u64,
    is_day: bool,
) -> bool {
    match kind {
        GoalKind::Float => mob.in_water || mob.in_lava,
        GoalKind::Panic { pos, active, .. } => {
            let hurt_recently = mob.last_hurt_by.is_some() && (tick as i32 - mob.last_hurt_timestamp) < 100;
            if !hurt_recently && mob.fire_ticks <= 0 {
                return false;
            }
            if let Some(p) = land_random_pos(lookup, mob.rng, mob.pos, 5, 4, false) {
                *pos = p;
                *active = true;
                true
            } else {
                false
            }
        }
        GoalKind::AvoidEntity { req_mask, avoid_players, require_untamed, max_dist, threat_pos, dest, active, .. } => {
            if *require_untamed && mob.tamed {
                return false;
            }
            let found = if *avoid_players {
                players.nearest_player(mob.dim, mob.pos, *max_dist as f64, true).map(|(p, _)| p.pos)
            } else {
                mobs.nearest_matching(mob.dim, mob.pos, *max_dist as f64, *req_mask, 0, mob.eid, None)
                    .map(|(s, _)| s.pos)
            };
            let Some(tp) = found else { return false };
            if let Some(dp) = pos_away_from(lookup, mob.rng, mob.pos, tp, 16, 7) {
                *threat_pos = tp;
                *dest = dp;
                *active = true;
                if mob.prof.archetype == MobArchetype::Villager {
                    *mob.panic_ticks = 100;
                }
                true
            } else {
                false
            }
        }
        GoalKind::Swell => {
            if mob.difficulty == 0 {
                return false;
            }
            if *mob.swell_dir > 0 {
                return true;
            }
            if let Some(t) = mob.resolve_target(players, mobs) {
                return dist_sq(mob.pos, t.pos) < 9.0;
            }
            false
        }
        GoalKind::FleeSun { pos, .. } => {
            if mob.target.is_some() || !is_day || mob.fire_ticks <= 0 {
                return false;
            }
            let bx = mob.pos[0].floor() as i32;
            let by = mob.pos[1].floor() as i32;
            let bz = mob.pos[2].floor() as i32;
            if !lookup.can_see_sky(bx, by, bz) {
                return false;
            }
            for _ in 0..10 {
                let rx = bx + next_int(mob.rng, 20) - 10;
                let ry = (by + next_int(mob.rng, 6) - 3).clamp(MIN_Y + 1, MAX_Y - 1);
                let rz = bz + next_int(mob.rng, 20) - 10;
                if !lookup.can_see_sky(rx, ry, rz) && get_path_type_static(lookup, rx, ry, rz).default_malus() == 0.0 {
                    *pos = [rx, ry, rz];
                    return true;
                }
            }
            false
        }
        GoalKind::EatBlock { .. } => {
            let bound = if mob.is_baby { 25 } else { 500 }; // adjustedTickDelay on 2-tick cadence
            if next_int(mob.rng, bound) != 0 {
                return false;
            }
            let bx = mob.pos[0].floor() as i32;
            let by = mob.pos[1].floor() as i32;
            let bz = mob.pos[2].floor() as i32;
            edible_grass_lut(lookup.get_block(bx, by, bz)) == 1 || edible_grass_lut(lookup.get_block(bx, by - 1, bz)) == 2
        }
        GoalKind::TrampleTurtleEgg { cooldown, target, .. } => {
            if *cooldown > 0 {
                *cooldown -= 2;
                return false;
            }
            *cooldown = 200 + next_int(mob.rng, 200);
            let egg_bid = turtle_egg_block_id();
            if egg_bid == u16::MAX {
                return false;
            }
            let blocks = &rine_data::get().blocks;
            let ox = mob.pos[0].floor() as i32;
            let oy = mob.pos[1].floor() as i32;
            let oz = mob.pos[2].floor() as i32;
            // Spiral search within 24x3x24 matching vanilla `RemoveBlockGoal` (bounded fast scan)
            let mut best: Option<([i32; 3], i32)> = None;
            for r in 0..=12 {
                for dy in -1..=1 {
                    let y = oy + dy;
                    for d in -r..=r {
                        let pts = [
                            (ox + r, oz + d),
                            (ox - r, oz + d),
                            (ox + d, oz + r),
                            (ox + d, oz - r),
                        ];
                        for (x, z) in pts {
                            let st = lookup.get_block(x, y, z);
                            if st != 0 && blocks.state(st).block == egg_bid {
                                let d2 = (x - ox) * (x - ox) + (z - oz) * (z - oz);
                                if best.is_none_or(|(_, bd)| d2 < bd) {
                                    best = Some(([x, y, z], d2));
                                }
                            }
                        }
                    }
                }
                if best.is_some() {
                    break;
                }
            }
            if let Some((bp, _)) = best {
                *target = Some(bp);
                true
            } else {
                false
            }
        }
        GoalKind::MeleeAttack { .. }
        | GoalKind::RangedBowAttack { .. }
        | GoalKind::RangedSpecialAttack { .. } => mob.resolve_target(players, mobs).is_some(),
        GoalKind::LeapAtTarget { .. } => {
            if !mob.on_ground {
                return false;
            }
            let Some(t) = mob.resolve_target(players, mobs) else { return false };
            let d2 = dist_sq(mob.pos, t.pos);
            (4.0..=16.0).contains(&d2) && next_int(mob.rng, 3) == 0
        }
        GoalKind::SlimeHop { .. } => true,
        GoalKind::SwimRandom { .. } => mob.in_water,
        GoalKind::SquidRandom => true,
        GoalKind::SquidFlee { .. } => {
            if !mob.in_water {
                return false;
            }
            let Some(last) = mob.last_hurt_by else { return false };
            let Some(t) = mob.resolve_mob_target(last, players, mobs) else { return false };
            dist_sq(mob.pos, t.pos) < 100.0
        }
        GoalKind::FlyRandom { .. } => true,
        GoalKind::Breed { partner_eid, .. } => {
            if mob.is_baby || mob.in_love <= 0 || mob.sitting {
                return false;
            }
            if let Some(peid) = find_breed_partner(mobs, mob.dim, mob.eid, mob.ty, mob.mob_name, mob.pos, mob.tamed, mob.sitting) {
                *partner_eid = Some(peid);
                true
            } else {
                false
            }
        }
        GoalKind::FollowParent { parent_eid, .. } => {
            if !mob.is_baby {
                return false;
            }
            if let Some((p, d2)) = mobs.nearest_matching_parent(mob.dim, mob.pos, 8.0, 4.0, ROLE_ADULT, mob.eid, mob.ty) {
                if d2 >= 9.0 {
                    *parent_eid = Some(p.eid);
                    return true;
                }
            }
            false
        }
        GoalKind::FollowOwner { start_dist_sq, .. } => {
            if !mob.tamed || mob.sitting {
                return false;
            }
            let Some(ouuid) = mob.owner_uuid else { return false };
            let Some(owner) = players.by_uuid(ouuid) else { return false };
            !owner.dead && owner.gamemode != 3 && owner.dim == mob.dim && dist_sq(mob.pos, owner.pos) >= *start_dist_sq
        }
        GoalKind::Tempt { food_mask, target_slot, calm_down, .. } => {
            if *calm_down > 0 {
                *calm_down = (*calm_down - 2).max(0);
                return false;
            }
            if let Some(slot) = players.nearest_tempting(mob.dim, mob.pos, *food_mask, 100.0) {
                *target_slot = Some(slot);
                true
            } else {
                false
            }
        }
        GoalKind::FollowFlockLeader { leader_eid, next_start_tick, .. } => {
            if !mob.in_water {
                return false;
            }
            if let Some(leid) = *leader_eid {
                if mobs.by_eid(leid).is_some_and(|s| dist_sq(mob.pos, s.pos) <= 121.0) {
                    return true;
                }
                *leader_eid = None;
            }
            if *next_start_tick > 0 {
                *next_start_tick -= 2;
                return false;
            }
            *next_start_tick = 200 + next_int(mob.rng, 200);
            if let Some((leader, d2)) =
                mobs.nearest_matching(mob.dim, mob.pos, 8.0, ROLE_SCHOOLING_FISH, 0, mob.eid, Some(mob.ty))
            {
                if d2 > 4.0 && leader.eid < mob.eid {
                    *leader_eid = Some(leader.eid);
                    return true;
                }
            }
            false
        }
        GoalKind::RaidGarden { cooldown, target } => {
            if *cooldown > 0 {
                *cooldown -= 2;
                return false;
            }
            *cooldown = 200 + next_int(mob.rng, 200);
            let ox = mob.pos[0].floor() as i32;
            let oy = mob.pos[1].floor() as i32;
            let oz = mob.pos[2].floor() as i32;
            let mut best: Option<([i32; 3], i32)> = None;
            for r in 0..=8 {
                for dy in -1..=1 {
                    let y = oy + dy;
                    for d in -r..=r {
                        for (x, z) in [(ox + r, oz + d), (ox - r, oz + d), (ox + d, oz + r), (ox + d, oz - r)] {
                            if carrot_crop_step(lookup.get_block(x, y, z)).is_some_and(|(age, _)| age >= 7) {
                                let d2 = (x - ox) * (x - ox) + (z - oz) * (z - oz);
                                if best.is_none_or(|(_, bd)| d2 < bd) {
                                    best = Some(([x, y, z], d2));
                                }
                            }
                        }
                    }
                }
                if best.is_some() {
                    break;
                }
            }
            if let Some((bp, _)) = best {
                *target = Some(bp);
                true
            } else {
                false
            }
        }
        GoalKind::DolphinSwimWithPlayer { target_slot } => {
            if !mob.in_water {
                return false;
            }
            if let Some((p, _)) = players.nearest_swimming_player(mob.dim, mob.pos, 10.0) {
                *target_slot = Some(p.slot);
                true
            } else {
                false
            }
        }
        GoalKind::BreathAir => {
            if !mob.in_water {
                return false;
            }
            let bx = mob.pos[0].floor() as i32;
            let by = (mob.pos[1] + 0.5).floor() as i32;
            let bz = mob.pos[2].floor() as i32;
            lookup.get_block(bx, by + 1, bz) != 0 && next_int(mob.rng, 100) == 0
        }
        GoalKind::WaterAvoidingRandomStroll { interval, wanted, .. } => {
            let chance = (*interval / 2).max(1);
            if next_int(mob.rng, chance) != 0 {
                return false;
            }
            if let Some(p) = land_random_pos(lookup, mob.rng, mob.pos, 10, 7, true) {
                *wanted = p;
                true
            } else {
                false
            }
        }
        GoalKind::WaterStroll { interval, wanted, force_trigger, .. } => {
            if *mob.guardian_stroll_trigger {
                *force_trigger = true;
                *mob.guardian_stroll_trigger = false;
            }
            if !*force_trigger {
                if mob.no_action_time >= 100 {
                    return false;
                }
                let chance = (*interval / 2).max(1);
                if next_int(mob.rng, chance) != 0 {
                    return false;
                }
            }
            if let Some(p) = water_random_pos(lookup, mob.rng, mob.pos, 10, 7) {
                *wanted = p;
                *force_trigger = false;
                true
            } else {
                false
            }
        }
        GoalKind::LookAtPlayer { look_distance, probability, target_slot, .. } => {
            if next_f32(mob.rng) >= *probability * 2.0 {
                return false;
            }
            if let Some((p, _)) = players.nearest_player(mob.dim, mob.pos, *look_distance as f64, false) {
                *target_slot = Some(p.slot);
                true
            } else {
                false
            }
        }
        GoalKind::RandomLookAround { .. } => next_f32(mob.rng) < 0.04,
        GoalKind::OwnerHurtByTarget { timestamp } => {
            if !mob.tamed || mob.sitting {
                return false;
            }
            let Some(ouuid) = mob.owner_uuid else { return false };
            let Some(owner) = players.by_uuid(ouuid) else { return false };
            if owner.dead || owner.dim != mob.dim || owner.last_hurt_by_no_retaliate || owner.last_hurt_by_ts == *timestamp {
                return false;
            }
            if (tick as i32 - owner.last_hurt_by_ts) > 100 {
                return false;
            }
            let Some(aeid) = owner.last_hurt_by_eid else { return false };
            let Some(tgt) = resolve_wolf_retaliate_target(aeid, owner.slot, mobs, players) else { return false };
            *mob.target = Some(tgt);
            true
        }
        GoalKind::OwnerHurtTarget { timestamp } => {
            if !mob.tamed || mob.sitting {
                return false;
            }
            let Some(ouuid) = mob.owner_uuid else { return false };
            let Some(owner) = players.by_uuid(ouuid) else { return false };
            if owner.dead || owner.dim != mob.dim || owner.last_hurt_target_ts == *timestamp {
                return false;
            }
            let Some(teid) = owner.last_hurt_target_eid else { return false };
            let Some(tgt) = resolve_wolf_retaliate_target(teid, owner.slot, mobs, players) else { return false };
            *mob.target = Some(tgt);
            true
        }
        GoalKind::HurtByTarget { last_timestamp, .. } => {
            if mob.last_hurt_timestamp == *last_timestamp {
                return false;
            }
            match mob.last_hurt_by {
                Some(MobTarget::Player(slot)) => players.by_slot(slot).is_some_and(|p| !p.dead && p.gamemode != 1 && p.gamemode != 3),
                Some(MobTarget::Mob(eid)) => mobs.by_eid(eid).is_some(),
                None => false,
            }
        }
        GoalKind::NearestAttackablePlayer { random_interval, must_see, spider_day_check, stare_only, .. } => {
            if *spider_day_check && !is_day_dark_enough(lookup, mob.pos, mob.eye_y, mob.sky_darken) {
                return false;
            }
            let chance = (*random_interval / 2).max(1);
            if !*stare_only && next_int(mob.rng, chance) != 0 {
                return false;
            }
            let viewer_name = rine_data::get().entities.list.get(mob.ty as usize).map_or("", |e| e.name.as_str());
            let Some((p, _)) = players.nearest_visible_player(mob.dim, mob.pos, mob.prof.follow_range as f64, viewer_name) else {
                return false;
            };
            // Vanilla `GuardianAttackSelector`: only targets > 3 blocks away (`d2 > 9.0`)
            if mob.prof.archetype == MobArchetype::Guardian && dist_sq(mob.pos, p.pos) <= 9.0 {
                return false;
            }
            // Exact vanilla `PiglinAi`: Piglins ignore players wearing golden armor unless provoked
            if mob.prof.archetype == MobArchetype::Piglin && p.wearing_gold {
                return false;
            }
            // Exact vanilla `Drowned.okTarget`: during bright daylight, only attacks targets in water
            if mob.mob_name == "drowned" && !is_day_dark_enough(lookup, mob.pos, mob.eye_y, mob.sky_darken) && !mob.in_water {
                return false;
            }
            if *stare_only && !is_being_stared_at(mob.pos, mob.eye_y, p) {
                return false;
            }
            if *must_see && !has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [p.pos[0], p.eye_y, p.pos[2]]) {
                return false;
            }
            *mob.target = Some(MobTarget::Player(p.slot));
            true
        }
        GoalKind::NearestAttackableMob { req_mask, forbid_mask, require_untamed, random_interval, must_see, .. } => {
            if *require_untamed && mob.tamed {
                return false;
            }
            let chance = (*random_interval / 2).max(1);
            if next_int(mob.rng, chance) != 0 {
                return false;
            }
            let Some((s, _)) = mobs.nearest_matching(mob.dim, mob.pos, mob.prof.follow_range as f64, *req_mask, *forbid_mask, mob.eid, None) else {
                return false;
            };
            if mob.prof.archetype == MobArchetype::Guardian && dist_sq(mob.pos, s.pos) <= 9.0 {
                return false;
            }
            if *must_see && !has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [s.pos[0], s.eye_y, s.pos[2]]) {
                return false;
            }
            *mob.target = Some(MobTarget::Mob(s.eid));
            true
        }
        other => extra::can_use(other, mob, lookup, players, mobs, is_day),
    }
}

fn can_continue<L: BlockLookup>(
    kind: &mut GoalKind,
    mob: &mut GoalMob<'_>,
    lookup: &mut L,
    players: &PlayerIndex,
    mobs: &MobSpatialGrid,
    _tick: u64,
    is_day: bool,
) -> bool {
    match kind {
        GoalKind::Float => mob.in_water || mob.in_lava,
        GoalKind::Panic { active, .. } | GoalKind::AvoidEntity { active, .. } => *active && !mob.nav.is_done(),
        GoalKind::Swell => mob.difficulty > 0 && *mob.swell_dir > 0,
        GoalKind::FleeSun { .. } | GoalKind::WaterAvoidingRandomStroll { .. } | GoalKind::WaterStroll { .. } => !mob.nav.is_done(),
        GoalKind::EatBlock { eat_ticks } => *eat_ticks > 0,
        GoalKind::TrampleTurtleEgg { target, .. } => {
            let Some(bp) = *target else { return false };
            let egg_bid = turtle_egg_block_id();
            let st = lookup.get_block(bp[0], bp[1], bp[2]);
            st != 0 && rine_data::get().blocks.state(st).block == egg_bid
        }
        GoalKind::MeleeAttack { following_even_if_not_seen, .. } => {
            let Some(t) = mob.resolve_target(players, mobs) else { return false };
            if !*following_even_if_not_seen && mob.nav.is_done() {
                return true;
            }
            dist_sq(mob.pos, t.pos) <= (mob.prof.follow_range as f64).powi(2) + 16.0
        }
        GoalKind::RangedBowAttack { .. } => mob.resolve_target(players, mobs).is_some() || !mob.nav.is_done(),
        GoalKind::RangedSpecialAttack { kind, .. } => {
            let Some(t) = mob.resolve_target(players, mobs) else { return false };
            if *kind == SpecialRangedKind::Guardian && mob.mob_name != "elder_guardian" && dist_sq(mob.pos, t.pos) <= 9.0 {
                return false;
            }
            true
        }
        GoalKind::LeapAtTarget { .. } => !mob.on_ground,
        GoalKind::SlimeHop { .. } => true,
        GoalKind::SwimRandom { .. } => mob.in_water,
        GoalKind::SquidRandom => true,
        GoalKind::SquidFlee { .. } => {
            if !mob.in_water {
                return false;
            }
            let Some(last) = mob.last_hurt_by else { return false };
            let Some(t) = mob.resolve_mob_target(last, players, mobs) else { return false };
            dist_sq(mob.pos, t.pos) < 100.0
        }
        GoalKind::FlyRandom { .. } => true,
        GoalKind::Breed { partner_eid, love_time, .. } => {
            if mob.is_baby || mob.in_love <= 0 || mob.sitting || *love_time >= 60 {
                return false;
            }
            let Some(peid) = *partner_eid else { return false };
            let Some(p) = mobs.by_eid(peid) else { return false };
            let forbid = ROLE_PANICKING | if mob.mob_name == "wolf" { ROLE_SITTING } else { 0 };
            (p.role_mask & (ROLE_ADULT | ROLE_BREEDING)) == (ROLE_ADULT | ROLE_BREEDING) && (p.role_mask & forbid) == 0
        }
        GoalKind::FollowParent { parent_eid, .. } => {
            if !mob.is_baby {
                return false;
            }
            let Some(peid) = *parent_eid else { return false };
            let Some(p) = mobs.by_eid(peid) else { return false };
            let d2 = dist_sq(mob.pos, p.pos);
            (9.0..=256.0).contains(&d2)
        }
        GoalKind::FollowOwner { stop_dist_sq, .. } => {
            if !mob.tamed || mob.sitting || mob.nav.is_done() {
                return false;
            }
            let Some(ouuid) = mob.owner_uuid else { return false };
            let Some(owner) = players.by_uuid(ouuid) else { return false };
            !owner.dead && owner.gamemode != 3 && owner.dim == mob.dim && dist_sq(mob.pos, owner.pos) > *stop_dist_sq
        }
        GoalKind::Tempt { food_mask, target_slot, .. } => {
            let Some(slot) = *target_slot else { return false };
            let Some(p) = players.by_slot(slot) else { return false };
            !p.dead
                && p.gamemode != 3
                && ((tempt_food_mask(p.held_main) | tempt_food_mask(p.held_off)) & *food_mask) != 0
                && dist_sq(mob.pos, p.pos) <= 100.0
        }
        GoalKind::FollowFlockLeader { leader_eid, .. } => {
            if !mob.in_water {
                return false;
            }
            let Some(leid) = *leader_eid else { return false };
            mobs.by_eid(leid).is_some_and(|s| {
                let d2 = dist_sq(mob.pos, s.pos);
                d2 > 2.25 && d2 <= 121.0
            })
        }
        GoalKind::RaidGarden { target, .. } => {
            let Some(bp) = *target else { return false };
            carrot_crop_step(lookup.get_block(bp[0], bp[1], bp[2])).is_some_and(|(age, _)| age >= 7)
        }
        GoalKind::DolphinSwimWithPlayer { target_slot } => {
            if !mob.in_water {
                return false;
            }
            let Some(slot) = *target_slot else { return false };
            players
                .by_slot(slot)
                .is_some_and(|p| !p.dead && p.gamemode != 3 && p.swimming && dist_sq(mob.pos, p.pos) <= 256.0)
        }
        GoalKind::BreathAir => {
            if !mob.in_water {
                return false;
            }
            let bx = mob.pos[0].floor() as i32;
            let by = (mob.pos[1] + 0.5).floor() as i32;
            let bz = mob.pos[2].floor() as i32;
            lookup.get_block(bx, by + 1, bz) != 0
        }
        GoalKind::LookAtPlayer { look_distance, target_slot, look_time, .. } => {
            if *look_time <= 0 {
                return false;
            }
            let Some(slot) = *target_slot else { return false };
            let Some(p) = players.by_slot(slot) else { return false };
            !p.dead && p.gamemode != 3 && dist_sq(mob.pos, p.pos) <= (*look_distance as f64).powi(2)
        }
        GoalKind::RandomLookAround { look_time, .. } => *look_time >= 0,
        GoalKind::OwnerHurtByTarget { .. } | GoalKind::OwnerHurtTarget { .. } => {
            if !mob.tamed || mob.sitting {
                return false;
            }
            let Some(t) = mob.resolve_target(players, mobs) else { return false };
            dist_sq(mob.pos, t.pos) <= (mob.prof.follow_range as f64).powi(2)
        }
        GoalKind::HurtByTarget { .. } => {
            let Some(t) = mob.resolve_target(players, mobs) else { return false };
            dist_sq(mob.pos, t.pos) <= (mob.prof.follow_range as f64).powi(2)
        }
        GoalKind::NearestAttackablePlayer { must_see, unseen_ticks, spider_day_check, .. } => {
            let Some(MobTarget::Player(slot)) = *mob.target else { return false };
            let Some(p) = players.by_slot(slot) else { return false };
            if p.dead || p.gamemode == 1 || p.gamemode == 3 {
                return false;
            }
            if *spider_day_check && !is_day_dark_enough(lookup, mob.pos, mob.eye_y, mob.sky_darken) && next_int(mob.rng, 50) == 0 {
                return false;
            }
            if dist_sq(mob.pos, p.pos) > (mob.prof.follow_range as f64).powi(2) {
                return false;
            }
            if *must_see {
                if has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [p.pos[0], p.eye_y, p.pos[2]]) {
                    *unseen_ticks = 0;
                } else {
                    *unseen_ticks += 2;
                    if *unseen_ticks > 60 {
                        return false;
                    }
                }
            }
            true
        }
        GoalKind::NearestAttackableMob { must_see, unseen_ticks, .. } => {
            let Some(MobTarget::Mob(eid)) = *mob.target else { return false };
            let Some(s) = mobs.by_eid(eid) else { return false };
            if dist_sq(mob.pos, s.pos) > (mob.prof.follow_range as f64).powi(2) {
                return false;
            }
            if *must_see {
                if has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [s.pos[0], s.eye_y, s.pos[2]]) {
                    *unseen_ticks = 0;
                } else {
                    *unseen_ticks += 2;
                    if *unseen_ticks > 60 {
                        return false;
                    }
                }
            }
            true
        }
        other => extra::can_continue(other, mob, lookup, players, mobs, is_day),
    }
}

fn start_goal<L: BlockLookup>(
    kind: &mut GoalKind,
    mob: &mut GoalMob<'_>,
    lookup: &mut L,
    players: &PlayerIndex,
    mobs: &MobSpatialGrid,
) {
    match kind {
        GoalKind::Float
        | GoalKind::Tempt { .. }
        | GoalKind::SlimeHop { .. }
        | GoalKind::SwimRandom { .. }
        | GoalKind::SquidRandom
        | GoalKind::FlyRandom { .. }
        | GoalKind::DolphinSwimWithPlayer { .. }
        | GoalKind::BreathAir => {}
        GoalKind::FollowFlockLeader { time_to_recalc, .. } => {
            *time_to_recalc = 0;
        }
        GoalKind::RaidGarden { target, .. } => {
            if let Some(bp) = *target {
                mob.nav.move_to(bp, 0, 0.7);
            }
        }
        GoalKind::SquidFlee { flee_ticks } => {
            *flee_ticks = 0;
        }
        GoalKind::Panic { speed_mod, pos, .. } => {
            mob.nav.move_to(*pos, 1, *speed_mod);
        }
        GoalKind::AvoidEntity { walk_speed, dest, .. } => {
            mob.nav.move_to(*dest, 1, *walk_speed);
        }
        GoalKind::Swell => {
            mob.nav.stop();
        }
        GoalKind::FleeSun { speed_mod, pos } => {
            mob.nav.move_to(*pos, 1, *speed_mod);
        }
        GoalKind::EatBlock { eat_ticks } => {
            *eat_ticks = 40;
            *mob.eat_start_out = true;
            mob.nav.stop();
        }
        GoalKind::Breed { love_time, .. } => {
            *love_time = 0;
        }
        GoalKind::FollowParent { recalc_ticks, .. } | GoalKind::FollowOwner { recalc_ticks, .. } => {
            *recalc_ticks = 0;
        }
        GoalKind::OwnerHurtByTarget { timestamp } => {
            if let Some(owner) = mob.owner_uuid.and_then(|u| players.by_uuid(u)) {
                *timestamp = owner.last_hurt_by_ts;
            }
        }
        GoalKind::OwnerHurtTarget { timestamp } => {
            if let Some(owner) = mob.owner_uuid.and_then(|u| players.by_uuid(u)) {
                *timestamp = owner.last_hurt_target_ts;
            }
        }
        GoalKind::TrampleTurtleEgg { target, trample_ticks, .. } => {
            *trample_ticks = 0;
            if let Some(bp) = *target {
                mob.nav.move_to(bp, 1, 1.0);
            }
        }
        GoalKind::MeleeAttack { ticks_until_repath, .. } => {
            *ticks_until_repath = 0;
        }
        GoalKind::RangedBowAttack { attack_time, see_time, strafing_time, pull_ticks, .. } => {
            *attack_time = -1;
            *see_time = 0;
            *strafing_time = -1;
            *pull_ticks = -1;
        }
        GoalKind::RangedSpecialAttack { kind, cooldown, step, charge } => {
            if *kind == SpecialRangedKind::Guardian {
                *cooldown = 0;
                *step = 0;
                *charge = -10;
                mob.nav.stop();
                if let Some(t) = mob.resolve_target(players, mobs) {
                    mob.look_ctrl.set_look_at(t.pos[0], t.eye_y, t.pos[2], 90.0, 90.0);
                }
            } else {
                *cooldown = 20;
                *step = 0;
                *charge = 0;
            }
        }
        GoalKind::LeapAtTarget { yd } => {
            if let Some(t) = mob.resolve_target(players, mobs) {
                let dx = t.pos[0] - mob.pos[0];
                let dz = t.pos[2] - mob.pos[2];
                let len = (dx * dx + dz * dz).sqrt();
                if len > 1e-4 {
                    mob.vel[0] = (dx / len) * 0.4 + mob.vel[0] * 0.2;
                    mob.vel[2] = (dz / len) * 0.4 + mob.vel[2] * 0.2;
                }
                mob.vel[1] = *yd;
            }
        }
        GoalKind::WaterAvoidingRandomStroll { speed_mod, wanted, .. } => {
            mob.nav.move_to(*wanted, 1, *speed_mod);
        }
        GoalKind::WaterStroll { speed_mod, wanted, .. } => {
            mob.nav.move_to(*wanted, 0, *speed_mod);
        }
        GoalKind::LookAtPlayer { look_time, .. } => {
            *look_time = 40 + next_int(mob.rng, 40);
        }
        GoalKind::RandomLookAround { rel_x, rel_z, look_time } => {
            let angle = std::f64::consts::TAU * next_f64(mob.rng);
            *rel_x = angle.cos();
            *rel_z = angle.sin();
            *look_time = 20 + next_int(mob.rng, 20);
        }
        GoalKind::HurtByTarget { last_timestamp, alert_mask } => {
            *mob.target = mob.last_hurt_by;
            *last_timestamp = mob.last_hurt_timestamp;
            if *alert_mask != 0 {
                if let Some(tgt) = mob.last_hurt_by {
                    *mob.alert_others_out = Some((*alert_mask, tgt));
                }
            }
        }
        GoalKind::NearestAttackablePlayer { unseen_ticks, .. } | GoalKind::NearestAttackableMob { unseen_ticks, .. } => {
            *unseen_ticks = 0;
        }
        other => extra::start(other, mob, lookup),
    }
}

fn stop_goal(kind: &mut GoalKind, mob: &mut GoalMob<'_>) {
    match kind {
        GoalKind::Panic { active, .. } | GoalKind::AvoidEntity { active, .. } => {
            *active = false;
            mob.nav.stop();
        }
        GoalKind::EatBlock { eat_ticks } => *eat_ticks = 0,
        GoalKind::TrampleTurtleEgg { target, .. } => {
            *target = None;
            mob.nav.stop();
        }
        GoalKind::MeleeAttack { .. } => mob.nav.stop(),
        GoalKind::RangedBowAttack { see_time, attack_time, strafing_time, pull_ticks, .. } => {
            *see_time = 0;
            *attack_time = -1;
            *strafing_time = -1;
            *pull_ticks = -1;
            mob.nav.stop();
        }
        GoalKind::RangedSpecialAttack { kind, .. } => {
            if *kind == SpecialRangedKind::Shulker {
                *mob.shulker_peek = 0;
            } else if *kind == SpecialRangedKind::Guardian {
                *mob.guardian_attack_target = 0;
                *mob.target = None;
                *mob.guardian_stroll_trigger = true;
            } else if *kind == SpecialRangedKind::Blaze {
                *mob.blaze_charged_out = Some(false);
            } else if *kind == SpecialRangedKind::Ghast {
                *mob.ghast_charging_out = Some(false);
            }
            mob.nav.stop();
        }
        GoalKind::WaterStroll { .. } => mob.nav.stop(),
        GoalKind::Tempt { target_slot, calm_down, .. } => {
            *target_slot = None;
            *calm_down = 100;
            mob.nav.stop();
        }
        GoalKind::FollowFlockLeader { leader_eid, .. } => {
            *leader_eid = None;
            mob.nav.stop();
        }
        GoalKind::RaidGarden { target, .. } => {
            *target = None;
            mob.nav.stop();
        }
        GoalKind::DolphinSwimWithPlayer { target_slot } => {
            *target_slot = None;
            mob.nav.stop();
        }
        GoalKind::Breed { partner_eid, love_time, .. } => {
            *partner_eid = None;
            *love_time = 0;
            mob.nav.stop();
        }
        GoalKind::FollowParent { parent_eid, .. } => {
            *parent_eid = None;
            mob.nav.stop();
        }
        GoalKind::FollowOwner { .. } => {
            mob.nav.stop();
        }
        GoalKind::OwnerHurtByTarget { .. } | GoalKind::OwnerHurtTarget { .. } => {
            *mob.target = None;
        }
        GoalKind::LookAtPlayer { target_slot, .. } => *target_slot = None,
        GoalKind::NearestAttackablePlayer { unseen_ticks, .. }
        | GoalKind::NearestAttackableMob { unseen_ticks, .. }
        | GoalKind::HurtByTarget { last_timestamp: unseen_ticks, .. } => {
            *unseen_ticks = 0;
            *mob.target = None;
        }
        other => extra::stop(other, mob),
    }
}

fn emit_melee_attack(mob: &mut GoalMob<'_>, base_dmg: f32) {
    let total_base = base_dmg + mob.weapon_dmg_bonus;
    let up_launch = if mob.prof.archetype == MobArchetype::IronGolem { 0.4 } else { 0.0 };
    let dmg = if mob.prof.archetype == MobArchetype::IronGolem && total_base as i32 > 0 {
        total_base * 0.5 + next_int(mob.rng, total_base as i32) as f32
    } else {
        total_base
    };
    match *mob.target {
        Some(MobTarget::Player(slot)) => *mob.attack_player_out = Some((slot, dmg)),
        Some(MobTarget::Mob(eid)) => *mob.attack_mob_out = Some((eid, dmg, up_launch)),
        None => {}
    }
}

fn tick_goal<L: BlockLookup>(
    kind: &mut GoalKind,
    mob: &mut GoalMob<'_>,
    lookup: &mut L,
    players: &PlayerIndex,
    mobs: &MobSpatialGrid,
    _tick: u64,
) {
    match kind {
        GoalKind::Float => {
            if next_f32(mob.rng) < 0.8 {
                *mob.jumping = true;
            }
        }
        GoalKind::AvoidEntity { walk_speed, sprint_speed, threat_pos, .. } => {
            let speed = if dist_sq(mob.pos, *threat_pos) < 49.0 { *sprint_speed } else { *walk_speed };
            mob.nav.speed_modifier = speed;
        }
        GoalKind::Swell => {
            if mob.difficulty == 0 {
                *mob.swell_dir = -1;
                return;
            }
            let Some(t) = mob.resolve_target(players, mobs) else {
                *mob.swell_dir = -1;
                return;
            };
            if dist_sq(mob.pos, t.pos) > 49.0 {
                *mob.swell_dir = -1;
            } else if !has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [t.pos[0], t.eye_y, t.pos[2]]) {
                *mob.swell_dir = -1;
            } else {
                *mob.swell_dir = 1;
            }
        }
        GoalKind::EatBlock { eat_ticks } => {
            *eat_ticks = (*eat_ticks - 1).max(0);
            if *eat_ticks == 4 {
                let bx = mob.pos[0].floor() as i32;
                let by = mob.pos[1].floor() as i32;
                let bz = mob.pos[2].floor() as i32;
                if edible_grass_lut(lookup.get_block(bx, by, bz)) == 1 {
                    *mob.eat_block_out = Some(([bx, by, bz], 1));
                } else if edible_grass_lut(lookup.get_block(bx, by - 1, bz)) == 2 {
                    *mob.eat_block_out = Some(([bx, by - 1, bz], 2));
                }
            }
        }
        GoalKind::TrampleTurtleEgg { target, trample_ticks, .. } => {
            let Some(bp) = *target else { return };
            let tpos = [bp[0] as f64 + 0.5, bp[1] as f64, bp[2] as f64 + 0.5];
            let d2 = dist_sq(mob.pos, tpos);
            if d2 > 2.25 {
                if mob.nav.is_done() {
                    mob.nav.move_to(bp, 0, 1.0);
                }
            } else {
                *trample_ticks += 2;
                if *trample_ticks % 10 == 0 {
                    *mob.jumping = true;
                }
                if *trample_ticks >= 60 {
                    *mob.trample_egg_out = Some(bp);
                    *trample_ticks = 0;
                }
            }
        }
        GoalKind::MeleeAttack {
            speed_mod,
            pathed_pos,
            ticks_until_repath,
            ticks_until_attack,
            ..
        } => {
            let Some(t) = mob.resolve_target(players, mobs) else { return };
            mob.look_ctrl.set_look_at(t.pos[0], t.eye_y, t.pos[2], 30.0, 30.0);

            // Vanilla Creaking freezes completely when stared at by its player target!
            if mob.prof.archetype == MobArchetype::Creaking {
                if let Some(MobTarget::Player(slot)) = *mob.target {
                    if let Some(p) = players.by_slot(slot) {
                        if is_being_stared_at(mob.pos, mob.eye_y, p) {
                            mob.nav.stop();
                            return;
                        }
                    }
                }
            }

            *ticks_until_attack = (*ticks_until_attack - 1).max(0);
            *ticks_until_repath -= 1;

            let d2 = dist_sq(mob.pos, t.pos);
            let moved_sq = dist_sq(*pathed_pos, t.pos);
            if mob.prof.no_gravity_travel {
                // Flying melee (Phantom / Vex / Bee): steer directly in 3D toward target
                let dx = t.pos[0] - mob.pos[0];
                let dy = (t.pos[1] + 0.4) - mob.pos[1];
                let dz = t.pos[2] - mob.pos[2];
                let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-3);
                let spd = (mob.prof.flying_speed as f64 * *speed_mod).clamp(0.15, 0.55);
                mob.vel[0] += (dx / len * spd - mob.vel[0]) * 0.25;
                mob.vel[1] += (dy / len * spd - mob.vel[1]) * 0.25;
                mob.vel[2] += (dz / len * spd - mob.vel[2]) * 0.25;
                *mob.y_rot = (dz.atan2(dx).to_degrees() as f32) - 90.0;
            } else if *ticks_until_repath <= 0 && (moved_sq >= 1.0 || mob.nav.is_done() || next_f32(mob.rng) < 0.05) {
                *pathed_pos = t.pos;
                *ticks_until_repath = 4 + next_int(mob.rng, 7);
                if d2 > 1024.0 {
                    *ticks_until_repath += 10;
                } else if d2 > 256.0 {
                    *ticks_until_repath += 5;
                }
                let bp = [t.pos[0].floor() as i32, t.pos[1].floor() as i32, t.pos[2].floor() as i32];
                if mob.prof.archetype == MobArchetype::Spider {
                    mob.nav.wall_target = Some(bp);
                }
                mob.nav.move_to(bp, 0, *speed_mod);
            }

            let reach = (mob.width * 2.0).max(1.2) as f64;
            let reach_sq = reach * reach + t.width as f64;
            let vertical_ok = (t.pos[1] - mob.pos[1]).abs() < 2.5;
            // Exact `Drowned.DrownedTridentAttackGoal` & `Piglin` crossbow ranged attack when holding ranged weapon
            if *ticks_until_attack <= 0 && d2 > 12.25 && d2 <= 100.0 && ((mob.mob_name == "drowned" && mob.has_trident) || (mob.prof.archetype == MobArchetype::Piglin && mob.has_crossbow)) {
                let start = [mob.pos[0], mob.eye_y - 0.1, mob.pos[2]];
                if has_line_of_sight(lookup, start, [t.pos[0], t.eye_y, t.pos[2]]) {
                    let dx = t.pos[0] - start[0];
                    let dz = t.pos[2] - start[2];
                    let horiz = (dx * dx + dz * dz).sqrt();
                    let dy = (t.pos[1] + 0.6) - start[1] + horiz * 0.2;
                    let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-4);
                    let vel = [dx / len * 1.6, dy / len * 1.6, dz / len * 1.6];
                    if mob.has_trident {
                        *mob.shot_out = Some(ProjectileShot::Trident { start, vel });
                        *ticks_until_attack = 40;
                    } else {
                        *mob.shot_out = Some(ProjectileShot::Arrow { start, vel, damage: 3.0 });
                        *ticks_until_attack = 30;
                    }
                    mob.nav.stop();
                    return;
                }
            }
            if d2 <= reach_sq && vertical_ok && *ticks_until_attack <= 0 && mob.prof.attack_damage > 0.0 {
                if mob.prof.no_gravity_travel || has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [t.pos[0], t.eye_y, t.pos[2]]) {
                    *ticks_until_attack = 20;
                    emit_melee_attack(mob, mob.prof.attack_damage);
                }
            }
        }
        GoalKind::RangedBowAttack {
            speed_mod,
            attack_radius_sq,
            attack_time,
            see_time,
            strafing_cw,
            strafing_back,
            strafing_time,
            pull_ticks,
        } => {
            let Some(t) = mob.resolve_target(players, mobs) else { return };
            let d2 = dist_sq(mob.pos, t.pos);
            // Exact vanilla `AbstractSkeleton.reassessWeaponGoal`: unarmed skeletons switch to melee
            if mob.prof.archetype == MobArchetype::Skeleton && !mob.has_bow {
                let bp = [t.pos[0].floor() as i32, t.pos[1].floor() as i32, t.pos[2].floor() as i32];
                mob.nav.move_to(bp, 0, *speed_mod * 1.2);
                mob.look_ctrl.set_look_at(t.pos[0], t.eye_y, t.pos[2], 30.0, 30.0);
                *attack_time -= 1;
                if d2 <= 3.0 && (t.pos[1] - mob.pos[1]).abs() < 2.5 && *attack_time <= 0 {
                    *attack_time = 20;
                    emit_melee_attack(mob, mob.prof.attack_damage.max(2.0));
                }
                return;
            }
            let has_los = has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [t.pos[0], t.eye_y, t.pos[2]]);
            let had_los = *see_time > 0;
            if has_los != had_los {
                *see_time = 0;
            }
            if has_los {
                *see_time += 1;
            } else {
                *see_time -= 1;
            }

            if d2 <= *attack_radius_sq && *see_time >= 20 {
                mob.nav.stop();
                *strafing_time += 1;
            } else {
                let bp = [t.pos[0].floor() as i32, t.pos[1].floor() as i32, t.pos[2].floor() as i32];
                mob.nav.move_to(bp, 0, *speed_mod);
                *strafing_time = -1;
            }

            if *strafing_time >= 20 {
                if next_f32(mob.rng) < 0.3 {
                    *strafing_cw = !*strafing_cw;
                }
                if next_f32(mob.rng) < 0.3 {
                    *strafing_back = !*strafing_back;
                }
                *strafing_time = 0;
            }

            if *strafing_time > -1 {
                if d2 > *attack_radius_sq * 0.75 {
                    *strafing_back = false;
                } else if d2 < *attack_radius_sq * 0.25 {
                    *strafing_back = true;
                }
                mob.move_ctrl.strafe(if *strafing_back { -0.5 } else { 0.5 }, if *strafing_cw { 0.5 } else { -0.5 });
            }
            mob.look_ctrl.set_look_at(t.pos[0], t.eye_y, t.pos[2], 30.0, 30.0);

            if *pull_ticks >= 0 {
                if !has_los && *see_time < -60 {
                    *pull_ticks = -1;
                } else if has_los {
                    *pull_ticks += 1;
                    if *pull_ticks >= 20 {
                        let start = [mob.pos[0], mob.eye_y - 0.1, mob.pos[2]];
                        let dx = t.pos[0] - start[0];
                        let dz = t.pos[2] - start[2];
                        let horiz = (dx * dx + dz * dz).sqrt();
                        let dy = (t.pos[1] + 0.6) - start[1] + horiz * 0.2;
                        let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-4);
                        let inaccuracy = (14 - (mob.difficulty as i32) * 4).max(2) as f64 * 0.0075;
                        let vx = (dx / len + (next_f64(mob.rng) - 0.5) * inaccuracy) * 1.6;
                        let vy = (dy / len + (next_f64(mob.rng) - 0.5) * inaccuracy) * 1.6;
                        let vz = (dz / len + (next_f64(mob.rng) - 0.5) * inaccuracy) * 1.6;
                        *mob.shot_out = Some(ProjectileShot::Arrow {
                            start,
                            vel: [vx, vy, vz],
                            damage: 2.0 + mob.bow_power_bonus,
                        });
                        *pull_ticks = -1;
                        // Exact vanilla 26.3: Bogged & Parched shoot every 50t (Hard) / 70t (Normal/Easy); Skeleton/Stray 20t/40t.
                        *attack_time = if matches!(mob.mob_name, "bogged" | "parched") {
                            if mob.difficulty >= 3 { 50 } else { 70 }
                        } else if mob.difficulty >= 3 {
                            20
                        } else {
                            40
                        };
                    }
                }
            } else {
                *attack_time -= 1;
                if *attack_time <= 0 && *see_time >= -60 {
                    *pull_ticks = 0;
                }
            }
        }
        GoalKind::RangedSpecialAttack { kind, cooldown, step, charge } => {
            let Some(t) = mob.resolve_target(players, mobs) else { return };
            mob.look_ctrl.set_look_at(t.pos[0], t.eye_y, t.pos[2], 30.0, 30.0);
            let d2 = dist_sq(mob.pos, t.pos);
            let start = [mob.pos[0], mob.eye_y - 0.1, mob.pos[2]];
            let dx = t.pos[0] - start[0];
            let dy = (t.pos[1] + 0.6) - start[1];
            let dz = t.pos[2] - start[2];
            let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-4);
            let has_los = has_line_of_sight(lookup, start, [t.pos[0], t.eye_y, t.pos[2]]);
            let (tp, tm) = match *mob.target {
                Some(MobTarget::Player(s)) => (Some(s), None),
                Some(MobTarget::Mob(e)) => (None, Some(e)),
                None => (None, None),
            };

            *cooldown -= 1;
            match *kind {
                SpecialRangedKind::Blaze => {
                    // Single unified hover + charge + fireball volley (`Blaze.aiStep` / `BlazeAttackGoal`).
                    if t.eye_y + mob.blaze_height_offset as f64 > mob.eye_y && mob.vel[1] < 0.25 {
                        mob.vel[1] += (0.3 - mob.vel[1]) * 0.3;
                    }
                    if d2 < 4.0 {
                        *mob.blaze_charged_out = Some(false);
                        if *cooldown <= 0 {
                            *cooldown = 20;
                            emit_melee_attack(mob, mob.prof.attack_damage);
                        }
                    } else if has_los && *cooldown <= 0 {
                        *step += 1;
                        if *step == 1 {
                            *cooldown = 60;
                            *mob.blaze_charged_out = Some(true);
                        } else if *step <= 4 {
                            *cooldown = 6;
                            *mob.blaze_charged_out = Some(true);
                            let spread = d2.sqrt().sqrt() * 0.5 * 0.15;
                            let dir = [
                                dx / len + (next_f64(mob.rng) - 0.5) * spread,
                                dy / len,
                                dz / len + (next_f64(mob.rng) - 0.5) * spread,
                            ];
                            *mob.shot_out = Some(ProjectileShot::SmallFireball {
                                start: [mob.pos[0], mob.pos[1] + 1.0, mob.pos[2]],
                                vel: [dir[0] * 0.9, dir[1] * 0.9, dir[2] * 0.9],
                            });
                            *mob.level_event_out = Some((1018, [mob.pos[0].floor() as i32, mob.pos[1].floor() as i32, mob.pos[2].floor() as i32], 0));
                        } else {
                            *cooldown = 100;
                            *step = 0;
                            *mob.blaze_charged_out = Some(false);
                        }
                    }
                }
                SpecialRangedKind::Ghast => {
                    if has_los && d2 < 64.0 * 64.0 {
                        *charge += 1;
                        let bp = [mob.pos[0].floor() as i32, mob.pos[1].floor() as i32, mob.pos[2].floor() as i32];
                        if *charge == 10 {
                            *mob.level_event_out = Some((1015, bp, 0));
                        }
                        if *charge >= 20 {
                            *mob.shot_out = Some(ProjectileShot::LargeFireball {
                                start: [mob.pos[0] + dx / len * 2.0, mob.pos[1] + 2.0, mob.pos[2] + dz / len * 2.0],
                                vel: [dx / len * 1.0, dy / len * 1.0, dz / len * 1.0],
                                power: mob.ghast_explosion_power.max(1),
                            });
                            *mob.level_event_out = Some((1016, bp, 0));
                            *charge = -40;
                        }
                    } else if *charge > 0 {
                        *charge -= 1;
                    }
                    *mob.ghast_charging_out = Some(*charge > 10);
                }
                SpecialRangedKind::Witch => {
                    if d2 > 64.0 {
                        mob.nav.move_to([t.pos[0].floor() as i32, t.pos[1].floor() as i32, t.pos[2].floor() as i32], 0, 1.0);
                    } else {
                        mob.nav.stop();
                    }
                    if has_los && d2 <= 100.0 && *cooldown <= 0 {
                        *cooldown = 60;
                        let horiz = (dx * dx + dz * dz).sqrt();
                        let potion_id = if d2 > 64.0 {
                            crate::potion::POTION_SLOWNESS
                        } else if next_int(mob.rng, 3) == 0 {
                            crate::potion::POTION_POISON
                        } else {
                            crate::potion::POTION_HARMING
                        };
                        *mob.shot_out = Some(ProjectileShot::SplashPotion {
                            start,
                            vel: [dx / len * 0.75, (dy + horiz * 0.2) / len * 0.75, dz / len * 0.75],
                            potion_id,
                        });
                    }
                }
                SpecialRangedKind::SnowGolem => {
                    if d2 > 100.0 {
                        mob.nav.move_to([t.pos[0].floor() as i32, t.pos[1].floor() as i32, t.pos[2].floor() as i32], 0, 1.25);
                    }
                    if has_los && d2 <= 100.0 && *cooldown <= 0 {
                        *cooldown = 20;
                        let horiz = (dx * dx + dz * dz).sqrt();
                        *mob.shot_out = Some(ProjectileShot::Snowball {
                            start,
                            vel: [dx / len * 1.6, (dy + horiz * 0.2) / len * 1.6, dz / len * 1.6],
                        });
                    }
                }
                SpecialRangedKind::Llama => {
                    if has_los && d2 <= 400.0 && *cooldown <= 0 {
                        *cooldown = 40;
                        *mob.shot_out = Some(ProjectileShot::LlamaSpit {
                            start,
                            vel: [dx / len * 1.5, dy / len * 1.5 + 0.1, dz / len * 1.5],
                        });
                    }
                }
                SpecialRangedKind::Breeze => {
                    if mob.on_ground && next_int(mob.rng, 25) == 0 {
                        *mob.jumping = true;
                        mob.vel[1] = 0.6;
                    }
                    if d2 > 256.0 {
                        mob.nav.move_to([t.pos[0].floor() as i32, t.pos[1].floor() as i32, t.pos[2].floor() as i32], 0, 1.0);
                    }
                    if has_los && d2 <= 256.0 && *cooldown <= 0 {
                        *cooldown = 40;
                        *mob.shot_out = Some(ProjectileShot::BreezeWindCharge {
                            start,
                            vel: [dx / len * 0.7, dy / len * 0.7, dz / len * 0.7],
                        });
                    }
                }
                SpecialRangedKind::Shulker => {
                    *mob.shulker_peek = 30;
                    if has_los && d2 <= 400.0 && *cooldown <= 0 {
                        *cooldown = 20 + next_int(mob.rng, 10) * 10;
                        *mob.shot_out = Some(ProjectileShot::ShulkerBullet {
                            start: [mob.pos[0], mob.pos[1] + 0.5, mob.pos[2]],
                            target_player: tp,
                            target_mob: tm,
                        });
                    }
                }
                SpecialRangedKind::Guardian => {
                    mob.nav.stop();
                    mob.look_ctrl.set_look_at(t.pos[0], t.eye_y, t.pos[2], 90.0, 90.0);
                    let g_los = has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [t.pos[0], t.eye_y, t.pos[2]]);
                    if !g_los || (mob.mob_name != "elder_guardian" && d2 <= 9.0) {
                        *mob.target = None;
                        *mob.guardian_attack_target = 0;
                        return;
                    }
                    *charge += 1;
                    let attack_dur = if mob.mob_name == "elder_guardian" { 60 } else { 80 };
                    if *charge == 0 {
                        if let Some((teid, _)) = mob.resolve_target_with_eid(players, mobs) {
                            *mob.guardian_attack_target = teid;
                            *mob.entity_event_out = Some(21);
                        }
                    } else if *charge >= attack_dur {
                        let mut magic_damage = 1.0_f32;
                        if mob.difficulty >= 3 {
                            magic_damage += 2.0;
                        }
                        if mob.mob_name == "elder_guardian" {
                            magic_damage += 2.0;
                        }
                        *mob.shot_out = Some(ProjectileShot::GuardianLaser {
                            target_player: tp,
                            target_mob: tm,
                            magic_damage,
                            attack_damage: mob.prof.attack_damage,
                        });
                        *mob.target = None;
                        *mob.guardian_attack_target = 0;
                    }
                }
                SpecialRangedKind::Evoker => {
                    if has_los && d2 <= 256.0 && *cooldown <= 0 {
                        *cooldown = 100;
                        if next_int(mob.rng, 3) == 0 {
                            *mob.shot_out = Some(ProjectileShot::SummonVex {
                                pos: [mob.pos[0], mob.pos[1] + 1.0, mob.pos[2]],
                            });
                        } else {
                            *mob.shot_out = Some(ProjectileShot::EvokerFangs { pos: t.pos });
                        }
                    }
                }
                SpecialRangedKind::Warden => {
                    if d2 <= 225.0 && *cooldown <= 0 {
                        *cooldown = 60;
                        *mob.shot_out = Some(ProjectileShot::SonicBoom {
                            target_player: tp,
                            target_mob: tm,
                            damage: 10.0,
                        });
                    }
                }
                SpecialRangedKind::Wither => {
                    // Vanilla `WitherBoss.performRangedAttack(0, target)`: fires from head 0 (y + 3.0)
                    // aimed at `target.y + eyeHeight * 0.5`, 0.1% (`0.001F`) chance of dangerous blue skull.
                    if *cooldown <= 0 && d2 <= 400.0 {
                        *cooldown = 40;
                        let start = [mob.pos[0], mob.pos[1] + 3.0, mob.pos[2]];
                        let aim_y = t.pos[1] + (t.eye_y - t.pos[1]) * 0.5;
                        *mob.shot_out = Some(ProjectileShot::WitherSkull {
                            start,
                            vel: super::wither::skull_vel(start, [t.pos[0], aim_y, t.pos[2]]),
                            dangerous: next_f32(mob.rng) < 0.001,
                        });
                    }
                }
                SpecialRangedKind::EnderDragon => {
                    let desired_y = t.pos[1] + 10.0;
                    mob.vel[1] += ((desired_y - mob.pos[1]).clamp(-0.4, 0.4) - mob.vel[1]) * 0.15;
                    mob.vel[0] += (dx / len * 0.45 - mob.vel[0]) * 0.12;
                    mob.vel[2] += (dz / len * 0.45 - mob.vel[2]) * 0.12;
                    *mob.y_rot = (dz.atan2(dx).to_degrees() as f32) - 90.0;
                    if *cooldown <= 0 && d2 < 4096.0 {
                        *cooldown = 80;
                        *mob.shot_out = Some(ProjectileShot::DragonFireball {
                            start: [mob.pos[0], mob.pos[1] + 2.0, mob.pos[2]],
                            vel: [dx / len * 1.0, dy / len * 1.0, dz / len * 1.0],
                        });
                    }
                }
            }
        }
        GoalKind::SlimeHop { jump_delay, target_yaw, direction_timer } => {
            if let Some(t) = mob.resolve_target(players, mobs) {
                let dx = t.pos[0] - mob.pos[0];
                let dz = t.pos[2] - mob.pos[2];
                *target_yaw = (dz.atan2(dx).to_degrees() as f32) - 90.0;
                *mob.y_rot = *target_yaw;
                let d2 = dist_sq(mob.pos, t.pos);
                let reach = (mob.width as f64 * 0.8 + 0.5).powi(2);
                // Vanilla `Slime.isDealsDamage() = !isTiny()`; `MagmaCube.isDealsDamage() = true` even when tiny.
                let deals_dmg = mob.mob_name != "slime" || mob.slime_size > 1;
                if d2 <= reach && deals_dmg && (*jump_delay % 10) == 0 {
                    let dmg = if mob.mob_name == "magma_cube" {
                        (mob.slime_size as f32) + 2.0
                    } else {
                        mob.slime_size as f32
                    };
                    emit_melee_attack(mob, dmg);
                }
            } else {
                *direction_timer -= 1;
                if *direction_timer <= 0 {
                    *direction_timer = 40 + next_int(mob.rng, 60);
                    *target_yaw = next_f32(mob.rng) * 360.0 - 180.0;
                }
                *mob.y_rot = *target_yaw;
            }
            if mob.on_ground || mob.in_water {
                *jump_delay -= 1;
                if *jump_delay <= 0 {
                    *jump_delay = if mob.target.is_some() { 5 + next_int(mob.rng, 10) } else { 15 + next_int(mob.rng, 25) };
                    *mob.jumping = true;
                    let rad = (*mob.y_rot as f64).to_radians();
                    let spd = mob.prof.movement_speed as f64 * 1.1;
                    mob.vel[0] += -rad.sin() * spd;
                    mob.vel[2] += rad.cos() * spd;
                }
            }
        }
        GoalKind::SwimRandom { dir, timer } => {
            let tb = super::path_type::table();
            let open_water_at = |lookup: &mut L, x: f64, y: f64, z: f64| -> bool {
                let fl = tb.flags(lookup.get_block(x.floor() as i32, y.floor() as i32, z.floor() as i32));
                (fl & (super::path_type::PT_WATER | super::path_type::PT_NO_COLLISION))
                    == (super::path_type::PT_WATER | super::path_type::PT_NO_COLLISION)
            };
            *timer -= 1;
            let ahead_blocked = *timer > 0
                && !open_water_at(lookup, mob.pos[0] + dir[0], mob.pos[1] + dir[1], mob.pos[2] + dir[2]);
            if *timer <= 0 || ahead_blocked {
                *timer = 20 + next_int(mob.rng, 40);
                let mut picked = [0.0; 3];
                for _ in 0..6 {
                    let ang = next_f64(mob.rng) * std::f64::consts::TAU;
                    let vy = (next_f64(mob.rng) - 0.5) * 0.3;
                    let cand = [ang.cos(), vy, ang.sin()];
                    if open_water_at(lookup, mob.pos[0] + cand[0], mob.pos[1] + cand[1], mob.pos[2] + cand[2]) {
                        picked = cand;
                        break;
                    }
                }
                *dir = picked;
            }
            let spd = (mob.prof.movement_speed as f64 * 0.12).clamp(0.04, 0.18);
            mob.vel[0] += (dir[0] * spd - mob.vel[0]) * 0.15;
            mob.vel[1] += (dir[1] * spd - mob.vel[1]) * 0.15;
            mob.vel[2] += (dir[2] * spd - mob.vel[2]) * 0.15;
            if dir[0] != 0.0 || dir[2] != 0.0 {
                *mob.y_rot = (dir[2].atan2(dir[0]).to_degrees() as f32) - 90.0;
            }
        }
        GoalKind::SquidRandom => {
            // Exact vanilla `Squid.SquidRandomMovementGoal.tick` (runs on 2-tick cadence -> reducedTickDelay(50) = 25).
            let has_vec = mob.squid_swim_vec[0] * mob.squid_swim_vec[0]
                + mob.squid_swim_vec[1] * mob.squid_swim_vec[1]
                + mob.squid_swim_vec[2] * mob.squid_swim_vec[2]
                > 1.0E-5;
            if mob.no_action_time > 100 {
                *mob.squid_swim_vec = [0.0; 3];
            } else if next_int(mob.rng, 25) == 0 || !mob.in_water || !has_vec {
                let angle = next_f32(mob.rng) * std::f32::consts::TAU;
                *mob.squid_swim_vec = [angle.cos() * 0.2, -0.1 + next_f32(mob.rng) * 0.2, angle.sin() * 0.2];
            }
        }
        GoalKind::SquidFlee { flee_ticks } => {
            // Exact vanilla `Squid.SquidFleeGoal.tick`: bursts away from attacker through water/air.
            *flee_ticks += 1;
            if let Some(last) = mob.last_hurt_by {
                if let Some(t) = mob.resolve_mob_target(last, players, mobs) {
                    let mut fx = mob.pos[0] - t.pos[0];
                    let mut fy = mob.pos[1] - t.pos[1];
                    let mut fz = mob.pos[2] - t.pos[2];
                    let bx = (mob.pos[0] + fx).floor() as i32;
                    let by = (mob.pos[1] + fy).floor() as i32;
                    let bz = (mob.pos[2] + fz).floor() as i32;
                    let st = lookup.get_block(bx, by, bz);
                    let is_air = st == 0;
                    let fl = super::path_type::table().flags(st);
                    let is_water = (fl & (super::path_type::PT_WATER | super::path_type::PT_NO_COLLISION))
                        == (super::path_type::PT_WATER | super::path_type::PT_NO_COLLISION);
                    if is_water || is_air {
                        let length = (fx * fx + fy * fy + fz * fz).sqrt();
                        if length > 0.0 {
                            let mut avoid_speed = 3.0_f64;
                            if length > 5.0 {
                                avoid_speed -= (length - 5.0) / 5.0;
                            }
                            if avoid_speed > 0.0 {
                                // Preserves vanilla `SquidFleeGoal` scaling (`fleeTo.normalize()` discarded in vanilla).
                                fx *= avoid_speed;
                                fy *= avoid_speed;
                                fz *= avoid_speed;
                            }
                        }
                        if is_air {
                            fy = 0.0;
                        }
                        *mob.squid_swim_vec = [(fx / 20.0) as f32, (fy / 20.0) as f32, (fz / 20.0) as f32];
                    }
                }
            }
        }
        GoalKind::FlyRandom { target, timer, high_orbit } => {
            *timer -= 1;
            if *timer <= 0 || dist_sq(mob.pos, *target) < 4.0 {
                *timer = 40 + next_int(mob.rng, 60);
                let r = if *high_orbit { 20.0 } else { 10.0 };
                let dy_bias = if *high_orbit { 4.0 } else { 0.0 };
                *target = [
                    mob.pos[0] + (next_f64(mob.rng) - 0.5) * r * 2.0,
                    (mob.pos[1] + (next_f64(mob.rng) - 0.5) * 8.0 + dy_bias).clamp((MIN_Y + 4) as f64, (MAX_Y - 8) as f64),
                    mob.pos[2] + (next_f64(mob.rng) - 0.5) * r * 2.0,
                ];
            }
            let dx = target[0] - mob.pos[0];
            let dy = target[1] - mob.pos[1];
            let dz = target[2] - mob.pos[2];
            let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-3);
            let spd = (mob.prof.flying_speed as f64 * 0.5).clamp(0.05, 0.35);
            mob.vel[0] += (dx / len * spd - mob.vel[0]) * 0.12;
            mob.vel[1] += (dy / len * spd - mob.vel[1]) * 0.12;
            mob.vel[2] += (dz / len * spd - mob.vel[2]) * 0.12;
            *mob.y_rot = (dz.atan2(dx).to_degrees() as f32) - 90.0;
        }
        GoalKind::Breed { speed_mod, partner_eid, love_time } => {
            if let Some(p) = partner_eid.and_then(|id| mobs.by_eid(id)) {
                mob.look_ctrl.set_look_at(p.pos[0], p.eye_y, p.pos[2], 10.0, 40.0);
                let bp = [p.pos[0].floor() as i32, p.pos[1].floor() as i32, p.pos[2].floor() as i32];
                mob.nav.move_to(bp, 0, *speed_mod);
                *love_time += 2;
            }
        }
        GoalKind::FollowParent { speed_mod, parent_eid, recalc_ticks } => {
            *recalc_ticks -= 2;
            if *recalc_ticks <= 0 {
                *recalc_ticks = 10;
                if let Some(p) = parent_eid.and_then(|id| mobs.by_eid(id)) {
                    let bp = [p.pos[0].floor() as i32, p.pos[1].floor() as i32, p.pos[2].floor() as i32];
                    mob.nav.move_to(bp, 0, *speed_mod);
                }
            }
        }
        GoalKind::FollowOwner { speed_mod, recalc_ticks, .. } => {
            if let Some(owner) = mob.owner_uuid.and_then(|u| players.by_uuid(u)) {
                let d2 = dist_sq(mob.pos, owner.pos);
                let far = d2 >= 144.0;
                if !far && d2 <= 256.0 {
                    mob.look_ctrl.set_look_at(owner.pos[0], owner.eye_y, owner.pos[2], 10.0, 40.0);
                }
                *recalc_ticks -= 2;
                if *recalc_ticks <= 0 {
                    *recalc_ticks = 10;
                    if far {
                        if let Some(tp) = try_teleport_to_owner(lookup, mob.rng, owner.pos, mob.prof.nav_mode == NavMode::Fly) {
                            *mob.teleport_out = Some(tp);
                            mob.nav.stop();
                        }
                    } else {
                        let bp = [owner.pos[0].floor() as i32, owner.pos[1].floor() as i32, owner.pos[2].floor() as i32];
                        mob.nav.move_to(bp, 0, *speed_mod);
                    }
                }
            }
        }
        GoalKind::Tempt { speed_mod, target_slot, .. } => {
            if let Some(slot) = *target_slot {
                if let Some(p) = players.by_slot(slot) {
                    mob.look_ctrl.set_look_at(p.pos[0], p.eye_y, p.pos[2], 30.0, 30.0);
                    if dist_sq(mob.pos, p.pos) < 6.25 {
                        mob.nav.stop();
                    } else {
                        let bp = [p.pos[0].floor() as i32, p.pos[1].floor() as i32, p.pos[2].floor() as i32];
                        mob.nav.move_to(bp, 1, *speed_mod);
                    }
                }
            }
        }
        GoalKind::FollowFlockLeader { leader_eid, time_to_recalc, .. } => {
            *time_to_recalc -= 2;
            if *time_to_recalc <= 0 {
                *time_to_recalc = 10;
                if let Some(leader) = leader_eid.and_then(|id| mobs.by_eid(id)) {
                    let dx = leader.pos[0] - mob.pos[0];
                    let dy = leader.pos[1] - mob.pos[1];
                    let dz = leader.pos[2] - mob.pos[2];
                    let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-3);
                    let spd = (mob.prof.movement_speed as f64 * 0.14).clamp(0.05, 0.2);
                    mob.vel[0] += (dx / len * spd - mob.vel[0]) * 0.25;
                    mob.vel[1] += (dy / len * spd - mob.vel[1]) * 0.25;
                    mob.vel[2] += (dz / len * spd - mob.vel[2]) * 0.25;
                    *mob.y_rot = (dz.atan2(dx).to_degrees() as f32) - 90.0;
                }
            }
        }
        GoalKind::RaidGarden { target, .. } => {
            if let Some(bp) = *target {
                mob.look_ctrl.set_look_at(bp[0] as f64 + 0.5, bp[1] as f64 + 0.5, bp[2] as f64 + 0.5, 10.0, 40.0);
                if dist_sq(mob.pos, [bp[0] as f64 + 0.5, bp[1] as f64, bp[2] as f64 + 0.5]) > 2.25 && mob.nav.is_done() {
                    mob.nav.move_to(bp, 0, 0.7);
                }
            }
        }
        GoalKind::DolphinSwimWithPlayer { target_slot } => {
            if let Some(p) = target_slot.and_then(|slot| players.by_slot(slot)) {
                mob.look_ctrl.set_look_at(p.pos[0], p.eye_y, p.pos[2], 30.0, 30.0);
                let d2 = dist_sq(mob.pos, p.pos);
                if d2 < 6.25 {
                    mob.nav.stop();
                } else {
                    let dx = p.pos[0] - mob.pos[0];
                    let dy = p.pos[1] - mob.pos[1];
                    let dz = p.pos[2] - mob.pos[2];
                    let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-3);
                    mob.vel[0] += (dx / len * 0.24 - mob.vel[0]) * 0.2;
                    mob.vel[1] += (dy / len * 0.18 - mob.vel[1]) * 0.2;
                    mob.vel[2] += (dz / len * 0.24 - mob.vel[2]) * 0.2;
                    *mob.y_rot = (dz.atan2(dx).to_degrees() as f32) - 90.0;
                }
            }
        }
        GoalKind::BreathAir => {
            mob.vel[1] += (0.14 - mob.vel[1]) * 0.25;
        }
        GoalKind::LookAtPlayer { target_slot, look_time, .. } => {
            if let Some(slot) = *target_slot {
                if let Some(p) = players.by_slot(slot) {
                    mob.look_ctrl.set_look_at(p.pos[0], p.eye_y, p.pos[2], 10.0, 40.0);
                }
            }
            *look_time -= 2;
        }
        GoalKind::RandomLookAround { rel_x, rel_z, look_time } => {
            *look_time -= 2;
            mob.look_ctrl.set_look_at(mob.pos[0] + *rel_x, mob.eye_y, mob.pos[2] + *rel_z, 10.0, 40.0);
        }
        other => extra::tick(other, mob, lookup, players, mobs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::path_type::tests::TestGrid;

    #[test]
    fn line_of_sight_dda_detects_walls() {
        rine_data::init();
        let mut g = TestGrid::new();
        g.floor(-2, -2, 10, 2, 63, "stone");
        assert!(has_line_of_sight(&mut g, [0.5, 65.5, 0.5], [8.5, 65.5, 0.5]));
        g.set(4, 65, 0, "stone");
        assert!(!has_line_of_sight(&mut g, [0.5, 65.5, 0.5], [8.5, 65.5, 0.5]));
        g.set(4, 65, 0, "glass");
        assert!(has_line_of_sight(&mut g, [0.5, 65.5, 0.5], [8.5, 65.5, 0.5]));
    }

    #[test]
    fn wave1_wave2_goal_registration_parity() {
        use super::super::mobs::{ROLE_ARMADILLO, ROLE_GUARDIAN, ROLE_LLAMA, ROLE_POLAR_BEAR, ROLE_ZOGLIN};
        rine_data::init();
        let ents = &rine_data::get().entities;
        let regs = |name: &str| {
            let ty = ents.by_name(name).expect(name).id as u16;
            register_default_goals(ty, profile(ty))
        };
        // Zoglin must forbid both CREEPER and ZOGLIN
        let (_, zt) = regs("zoglin");
        assert!(zt.slots[..zt.len as usize].iter().flatten().any(|s| matches!(
            s.kind,
            GoalKind::NearestAttackableMob { forbid_mask, .. }
                if (forbid_mask & ROLE_ZOGLIN) != 0 && (forbid_mask & ROLE_CREEPER) != 0
        )));
        // Spider avoids armadillo
        let (sg, _) = regs("spider");
        assert!(sg.slots[..sg.len as usize].iter().flatten().any(|s| matches!(
            s.kind,
            GoalKind::AvoidEntity { req_mask, .. } if (req_mask & ROLE_ARMADILLO) != 0
        )));
        // Rabbit avoids players/wolves and raids carrot gardens
        let (rg, _) = regs("rabbit");
        assert!(rg.slots[..rg.len as usize].iter().flatten().any(|s| matches!(s.kind, GoalKind::RaidGarden { .. })));
        // Dolphin swims with player and avoids guardians
        let (dg, _) = regs("dolphin");
        assert!(dg.slots[..dg.len as usize].iter().flatten().any(|s| matches!(s.kind, GoalKind::DolphinSwimWithPlayer { .. })));
        assert!(dg.slots[..dg.len as usize].iter().flatten().any(|s| matches!(
            s.kind,
            GoalKind::AvoidEntity { req_mask, .. } if (req_mask & ROLE_GUARDIAN) != 0
        )));
        // Schooling fish follow flock leader
        let (cg, _) = regs("cod");
        assert!(cg.slots[..cg.len as usize].iter().flatten().any(|s| matches!(s.kind, GoalKind::FollowFlockLeader { .. })));
        // Wolf avoids llamas; Fox avoids polar bears; PolarBear alerts polar bears
        let (wg, _) = regs("wolf");
        assert!(wg.slots[..wg.len as usize].iter().flatten().any(|s| matches!(
            s.kind,
            GoalKind::AvoidEntity { req_mask, .. } if (req_mask & ROLE_LLAMA) != 0
        )));
        let (fg, _) = regs("fox");
        assert!(fg.slots[..fg.len as usize].iter().flatten().any(|s| matches!(
            s.kind,
            GoalKind::AvoidEntity { req_mask, .. } if (req_mask & ROLE_POLAR_BEAR) != 0
        )));
        let (_, pbt) = regs("polar_bear");
        assert!(pbt.slots[..pbt.len as usize].iter().flatten().any(|s| matches!(
            s.kind,
            GoalKind::HurtByTarget { alert_mask, .. } if (alert_mask & ROLE_POLAR_BEAR) != 0
        )));
    }

    #[test]
    fn wave3_wave4_goal_registration_and_profile_parity() {
        use super::super::mobs::{ROLE_IRON_GOLEM, ROLE_PIGLIN, ROLE_RAIDER, ROLE_VILLAGER, ROLE_ZOMBIFIED_PIGLIN};
        rine_data::init();
        let ents = &rine_data::get().entities;
        let regs = |name: &str| {
            let ty = ents.by_name(name).expect(name).id as u16;
            (profile(ty), register_default_goals(ty, profile(ty)))
        };
        // CamelHusk is PassiveAnimal (not Zombie), 0 attack damage
        let (ch_p, _) = regs("camel_husk");
        assert_eq!(ch_p.archetype, MobArchetype::PassiveAnimal);
        assert_eq!(ch_p.attack_damage, 0.0);
        // Parched does not burn in sun and omits FleeSun goal
        let (pa_p, (pa_g, _)) = regs("parched");
        assert!(!pa_p.burns_in_sun);
        assert_eq!(pa_p.max_health, 16.0);
        assert!(!pa_g.slots[..pa_g.len as usize].iter().flatten().any(|s| matches!(s.kind, GoalKind::FleeSun { .. })));
        // PiglinBrute alerts ROLE_PIGLIN and does NOT target villagers/iron golems
        let (_, (_, pb_t)) = regs("piglin_brute");
        assert!(pb_t.slots[..pb_t.len as usize].iter().flatten().any(|s| matches!(
            s.kind,
            GoalKind::HurtByTarget { alert_mask, .. } if (alert_mask & ROLE_PIGLIN) != 0
        )));
        assert!(!pb_t.slots[..pb_t.len as usize].iter().flatten().any(|s| matches!(
            s.kind,
            GoalKind::NearestAttackableMob { req_mask, .. } if (req_mask & (ROLE_VILLAGER | ROLE_IRON_GOLEM)) != 0
        )));
        // TraderLlama targets zombies (excluding zombified_piglin) and raiders
        let (_, (_, tl_t)) = regs("trader_llama");
        assert!(tl_t.slots[..tl_t.len as usize].iter().flatten().any(|s| matches!(
            s.kind,
            GoalKind::NearestAttackableMob { req_mask, forbid_mask, .. }
                if (req_mask & ROLE_RAIDER) != 0 && (forbid_mask & ROLE_ZOMBIFIED_PIGLIN) != 0
        )));
        // MagmaCube default size 2 armor = 6.0 (size * 3)
        let (mc_p, _) = regs("magma_cube");
        assert_eq!(mc_p.armor, 6.0);
    }
}
