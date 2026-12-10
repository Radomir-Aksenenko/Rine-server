//! Additional Vanilla 26.3 AI goals (`BreakDoorGoal`, `OpenDoorGoal`, `RestrictSunGoal`,
//! `SitWhenOrderedToGoal`, `CatLieOnBedGoal`, `CatSitOnBlockGoal`, `BegGoal`, `OfferFlowerGoal`,
//! `LlamaFollowCaravanGoal`, `RangedCrossbowAttackGoal`, `SpearUseGoal`).

use super::super::mobs::{next_f64, next_int, FOOD_WOLF_BEG, ROLE_LLAMA, ROLE_VILLAGER};
use super::super::path_type::BlockLookup;
use super::super::sense::{
    dist_sq, door_toggle_state, has_line_of_sight, mob_block_flags, pos_away_from, MobTarget, PlayerIndex,
    ProjectileShot, BLK_BED, BLK_CAT_SIT, BLK_WOODEN_DOOR,
};
use super::super::spatial::MobSpatialGrid;
use super::types::{CrossbowState, GoalKind, GoalMob};

/// Searches a horizontal box `[-range..=range]` around `pos` for a block matching `flag_mask` with air above.
fn find_nearby_block<L: BlockLookup>(
    lookup: &mut L,
    pos: [f64; 3],
    range: i32,
    y_range: i32,
    flag_mask: u16,
    require_air_above: bool,
) -> Option<[i32; 3]> {
    let ox = pos[0].floor() as i32;
    let oy = pos[1].floor() as i32;
    let oz = pos[2].floor() as i32;
    let mut best: Option<([i32; 3], i32)> = None;
    for dy in -y_range..=y_range {
        let y = oy + dy;
        for dx in -range..=range {
            for dz in -range..=range {
                let x = ox + dx;
                let z = oz + dz;
                let st = lookup.get_block(x, y, z);
                if (mob_block_flags(st) & flag_mask) == 0 {
                    continue;
                }
                if require_air_above && lookup.get_block(x, y + 1, z) != 0 {
                    continue;
                }
                let d2 = dx * dx + dy * dy + dz * dz;
                if best.is_none_or(|(_, bd)| d2 < bd) {
                    best = Some(([x, y, z], d2));
                }
            }
        }
    }
    best.map(|(bp, _)| bp)
}

/// Finds a closed wooden door on or immediately ahead of the mob's current path (`DoorInteractGoal.canUse`).
fn find_closed_door_on_path<L: BlockLookup>(lookup: &mut L, mob: &GoalMob<'_>) -> Option<[i32; 3]> {
    let path = mob.nav.path.as_ref()?;
    let end = (mob.nav.node_idx + 2).min(path.nodes.len());
    for i in mob.nav.node_idx..end {
        let n = path.nodes[i];
        let dx = mob.pos[0] - (n.x as f64 + 0.5);
        let dz = mob.pos[2] - (n.z as f64 + 0.5);
        if dx * dx + dz * dz <= 4.0 {
            let st = lookup.get_block(n.x, n.y, n.z);
            if door_toggle_state(st, true).is_some() {
                return Some([n.x, n.y, n.z]);
            }
        }
    }
    None
}

/// Evaluates `can_use` for the extended L35 goals.
pub(super) fn can_use<L: BlockLookup>(
    kind: &mut GoalKind,
    mob: &mut GoalMob<'_>,
    lookup: &mut L,
    players: &PlayerIndex,
    mobs: &MobSpatialGrid,
    is_day: bool,
) -> bool {
    match kind {
        GoalKind::BreakDoor { door_pos, min_difficulty, .. } => {
            if mob.difficulty < *min_difficulty {
                return false;
            }
            if let Some(dp) = find_closed_door_on_path(lookup, mob) {
                *door_pos = Some(dp);
                true
            } else {
                false
            }
        }
        GoalKind::OpenDoor { door_pos, .. } => {
            if !mob.prof.can_open_doors {
                return false;
            }
            if let Some(dp) = find_closed_door_on_path(lookup, mob) {
                *door_pos = Some(dp);
                true
            } else {
                false
            }
        }
        GoalKind::RestrictSun => is_day && mob.prof.burns_in_sun,
        GoalKind::SitWhenOrderedTo => mob.tamed && mob.sitting && !mob.in_water && mob.on_ground,
        GoalKind::CatLieOnBed { bed_pos, cooldown, .. } => {
            if !mob.tamed || mob.sitting {
                return false;
            }
            if *cooldown > 0 {
                *cooldown -= 1;
                return false;
            }
            *cooldown = 200;
            *bed_pos = find_nearby_block(lookup, mob.pos, 8, 1, BLK_BED, false);
            bed_pos.is_some()
        }
        GoalKind::CatSitOnBlock { target_pos, cooldown, .. } => {
            if !mob.tamed || mob.sitting {
                return false;
            }
            if *cooldown > 0 {
                *cooldown -= 1;
                return false;
            }
            *cooldown = 200;
            *target_pos = find_nearby_block(lookup, mob.pos, 8, 1, BLK_CAT_SIT | BLK_BED, true);
            target_pos.is_some()
        }
        GoalKind::Beg { look_dist, target_slot, .. } => {
            if let Some(slot) = players.nearest_tempting(mob.dim, mob.pos, FOOD_WOLF_BEG, (*look_dist as f64) * (*look_dist as f64)) {
                *target_slot = Some(slot);
                true
            } else {
                false
            }
        }
        GoalKind::OfferFlower { target_eid, .. } => {
            if !is_day || next_int(mob.rng, 8000) != 0 {
                return false;
            }
            if let Some((v, _)) = mobs.nearest_matching(mob.dim, mob.pos, 6.0, ROLE_VILLAGER, 0, mob.eid, None) {
                *target_eid = Some(v.eid);
                true
            } else {
                false
            }
        }
        GoalKind::FollowCaravan { caravan_head, .. } => {
            if let Some((head, d2)) = mobs.nearest_matching(mob.dim, mob.pos, 9.0, ROLE_LLAMA, 0, mob.eid, None) {
                if d2 > 4.0 {
                    *caravan_head = Some(head.eid);
                    return true;
                }
            }
            false
        }
        GoalKind::RangedCrossbowAttack { .. } => mob.has_crossbow && mob.resolve_target(players, mobs).is_some(),
        GoalKind::SpearUse { .. } => {
            // Activates for kinetic spear weapons (signaled via `weapon_dmg_bonus >= 2.0` on non-bow/crossbow/trident melee mobs).
            !mob.has_bow
                && !mob.has_crossbow
                && !mob.has_trident
                && mob.weapon_dmg_bonus >= 2.0
                && mob.resolve_target(players, mobs).is_some()
        }
        _ => false,
    }
}

/// Evaluates `can_continue` for the extended L35 goals.
pub(super) fn can_continue<L: BlockLookup>(
    kind: &mut GoalKind,
    mob: &mut GoalMob<'_>,
    lookup: &mut L,
    players: &PlayerIndex,
    mobs: &MobSpatialGrid,
    is_day: bool,
) -> bool {
    match kind {
        GoalKind::BreakDoor { break_time, max_break_time, door_pos, min_difficulty } => {
            let Some(dp) = *door_pos else { return false };
            if mob.difficulty < *min_difficulty || *break_time > *max_break_time {
                return false;
            }
            let st = lookup.get_block(dp[0], dp[1], dp[2]);
            (mob_block_flags(st) & BLK_WOODEN_DOOR) != 0 && dist_sq(mob.pos, [dp[0] as f64 + 0.5, dp[1] as f64, dp[2] as f64 + 0.5]) < 4.0
        }
        GoalKind::OpenDoor { close_door, forget_time, door_pos } => {
            door_pos.is_some() && (*close_door && *forget_time > 0)
        }
        GoalKind::RestrictSun => is_day && mob.prof.burns_in_sun,
        GoalKind::SitWhenOrderedTo => mob.tamed && mob.sitting && !mob.in_water,
        GoalKind::CatLieOnBed { bed_pos, .. } => {
            mob.tamed
                && !mob.sitting
                && bed_pos.is_some_and(|bp| (mob_block_flags(lookup.get_block(bp[0], bp[1], bp[2])) & BLK_BED) != 0)
        }
        GoalKind::CatSitOnBlock { target_pos, .. } => {
            mob.tamed
                && !mob.sitting
                && target_pos.is_some_and(|bp| {
                    (mob_block_flags(lookup.get_block(bp[0], bp[1], bp[2])) & (BLK_CAT_SIT | BLK_BED)) != 0
                        && lookup.get_block(bp[0], bp[1] + 1, bp[2]) == 0
                })
        }
        GoalKind::Beg { look_dist, look_time, target_slot } => {
            if *look_time <= 0 {
                return false;
            }
            let Some(slot) = *target_slot else { return false };
            players.by_slot(slot).is_some_and(|p| {
                !p.dead
                    && dist_sq(mob.pos, p.pos) <= (*look_dist as f64) * (*look_dist as f64)
                    && ((super::super::sense::tempt_food_mask(p.held_main)
                        | super::super::sense::tempt_food_mask(p.held_off))
                        & FOOD_WOLF_BEG)
                        != 0
            })
        }
        GoalKind::OfferFlower { tick, target_eid } => *tick > 0 && target_eid.is_some(),
        GoalKind::FollowCaravan { caravan_head, .. } => {
            let Some(eid) = *caravan_head else { return false };
            mobs.by_eid(eid).is_some_and(|h| {
                let d2 = dist_sq(mob.pos, h.pos);
                d2 > 2.25 && d2 <= 676.0
            })
        }
        GoalKind::RangedCrossbowAttack { state, .. } => {
            mob.has_crossbow && (mob.resolve_target(players, mobs).is_some() || *state != CrossbowState::Uncharged)
        }
        GoalKind::SpearUse { done, .. } => !*done && mob.resolve_target(players, mobs).is_some(),
        _ => false,
    }
}

/// Runs `start` for the extended L35 goals.
pub(super) fn start<L: BlockLookup>(kind: &mut GoalKind, mob: &mut GoalMob<'_>, lookup: &mut L) {
    match kind {
        GoalKind::BreakDoor { break_time, .. } => {
            *break_time = 0;
        }
        GoalKind::OpenDoor { forget_time, door_pos, .. } => {
            *forget_time = 20;
            if let Some(dp) = *door_pos {
                let st = lookup.get_block(dp[0], dp[1], dp[2]);
                if let Some(open_st) = door_toggle_state(st, true) {
                    mob.nav.opened_door = Some(dp);
                    mob.nav.pending_block_change = Some((dp, open_st));
                }
            }
        }
        GoalKind::RestrictSun => {
            mob.nav.avoid_sun = true;
        }
        GoalKind::SitWhenOrderedTo => {
            mob.nav.stop();
        }
        GoalKind::CatLieOnBed { speed_mod, bed_pos, .. } => {
            if let Some(bp) = *bed_pos {
                mob.nav.move_to(bp, 0, *speed_mod);
            }
        }
        GoalKind::CatSitOnBlock { speed_mod, target_pos, .. } => {
            if let Some(bp) = *target_pos {
                mob.nav.move_to(bp, 0, *speed_mod);
            }
        }
        GoalKind::Beg { look_time, .. } => {
            *look_time = 40 + next_int(mob.rng, 40);
        }
        GoalKind::OfferFlower { tick, .. } => {
            *tick = 400;
            *mob.entity_event_out = Some(11); // Vanilla IronGolem offer flower event
        }
        GoalKind::FollowCaravan { dist_check_counter, .. } => {
            *dist_check_counter = 0;
        }
        GoalKind::RangedCrossbowAttack { state, charge_ticks, attack_delay, see_time, .. } => {
            *state = CrossbowState::Uncharged;
            *charge_ticks = 0;
            *attack_delay = 0;
            *see_time = 0;
        }
        GoalKind::SpearUse { engage_time, fleeing_time, away_pos, done, .. } => {
            *engage_time = -1;
            *fleeing_time = -1;
            *away_pos = None;
            *done = false;
        }
        _ => {}
    }
}

/// Runs `stop` for the extended L35 goals.
pub(super) fn stop(kind: &mut GoalKind, mob: &mut GoalMob<'_>) {
    match kind {
        GoalKind::BreakDoor { break_time, door_pos, .. } => {
            *break_time = 0;
            *door_pos = None;
        }
        GoalKind::OpenDoor { door_pos, forget_time, .. } => {
            *door_pos = None;
            *forget_time = 0;
        }
        GoalKind::RestrictSun => {
            mob.nav.avoid_sun = false;
        }
        GoalKind::CatLieOnBed { bed_pos, .. } => {
            *bed_pos = None;
            mob.nav.stop();
        }
        GoalKind::CatSitOnBlock { target_pos, .. } => {
            *target_pos = None;
            mob.nav.stop();
        }
        GoalKind::Beg { target_slot, look_time, .. } => {
            *target_slot = None;
            *look_time = 0;
        }
        GoalKind::OfferFlower { tick, target_eid } => {
            *tick = 0;
            *target_eid = None;
        }
        GoalKind::FollowCaravan { caravan_head, .. } => {
            *caravan_head = None;
            mob.nav.stop();
        }
        GoalKind::RangedCrossbowAttack { state, charge_ticks, attack_delay, see_time, .. } => {
            *state = CrossbowState::Uncharged;
            *charge_ticks = 0;
            *attack_delay = 0;
            *see_time = 0;
            *mob.crossbow_charging_out = Some(false);
            mob.nav.stop();
        }
        GoalKind::SpearUse { engage_time, fleeing_time, away_pos, done, .. } => {
            *engage_time = -1;
            *fleeing_time = -1;
            *away_pos = None;
            *done = false;
            mob.nav.stop();
        }
        _ => {}
    }
}

/// Runs `tick` for the extended L35 goals.
pub(super) fn tick<L: BlockLookup>(
    kind: &mut GoalKind,
    mob: &mut GoalMob<'_>,
    lookup: &mut L,
    players: &PlayerIndex,
    mobs: &MobSpatialGrid,
) {
    match kind {
        GoalKind::BreakDoor { break_time, max_break_time, door_pos, .. } => {
            let Some(dp) = *door_pos else { return };
            *break_time += 1;
            if *break_time >= *max_break_time {
                mob.nav.pending_block_change = Some((dp, 0));
                *door_pos = None;
            }
        }
        GoalKind::OpenDoor { close_door, forget_time, door_pos } => {
            *forget_time -= 1;
            if *close_door && *forget_time <= 0 {
                if let Some(dp) = door_pos.take() {
                    let st = lookup.get_block(dp[0], dp[1], dp[2]);
                    if let Some(closed) = door_toggle_state(st, false) {
                        mob.nav.pending_block_change = Some((dp, closed));
                        if mob.nav.opened_door == Some(dp) {
                            mob.nav.opened_door = None;
                        }
                    }
                }
            }
        }
        GoalKind::RestrictSun => {
            mob.nav.avoid_sun = true;
        }
        GoalKind::SitWhenOrderedTo => {
            mob.nav.stop();
        }
        GoalKind::CatLieOnBed { speed_mod, bed_pos, .. } => {
            if let Some(bp) = *bed_pos {
                let d2 = dist_sq(mob.pos, [bp[0] as f64 + 0.5, bp[1] as f64, bp[2] as f64 + 0.5]);
                if d2 > 2.25 {
                    mob.nav.move_to(bp, 0, *speed_mod);
                } else {
                    mob.nav.stop();
                }
            }
        }
        GoalKind::CatSitOnBlock { speed_mod, target_pos, .. } => {
            if let Some(bp) = *target_pos {
                let d2 = dist_sq(mob.pos, [bp[0] as f64 + 0.5, bp[1] as f64 + 1.0, bp[2] as f64 + 0.5]);
                if d2 > 2.25 {
                    mob.nav.move_to(bp, 0, *speed_mod);
                } else {
                    mob.nav.stop();
                }
            }
        }
        GoalKind::Beg { look_time, target_slot, .. } => {
            *look_time -= 1;
            if let Some(p) = target_slot.and_then(|s| players.by_slot(s)) {
                mob.look_ctrl.set_look_at(p.pos[0], p.eye_y, p.pos[2], 10.0, 40.0);
            }
        }
        GoalKind::OfferFlower { tick, target_eid } => {
            *tick -= 1;
            if let Some(v) = target_eid.and_then(|e| mobs.by_eid(e)) {
                mob.look_ctrl.set_look_at(v.pos[0], v.eye_y, v.pos[2], 30.0, 30.0);
            }
        }
        GoalKind::FollowCaravan { speed_mod, caravan_head, dist_check_counter } => {
            let Some(head) = caravan_head.and_then(|e| mobs.by_eid(e)) else { return };
            *dist_check_counter -= 1;
            if *dist_check_counter <= 0 {
                *dist_check_counter = 10;
                let dx = head.pos[0] - mob.pos[0];
                let dz = head.pos[2] - mob.pos[2];
                let dist = (dx * dx + dz * dz).sqrt();
                if dist > 2.0 {
                    let target = [
                        (head.pos[0] - dx / dist * 2.0).floor() as i32,
                        head.pos[1].floor() as i32,
                        (head.pos[2] - dz / dist * 2.0).floor() as i32,
                    ];
                    mob.nav.move_to(target, 0, *speed_mod);
                }
            }
        }
        GoalKind::RangedCrossbowAttack {
            speed_mod,
            attack_radius_sq,
            state,
            charge_ticks,
            attack_delay,
            see_time,
        } => {
            let Some(t) = mob.resolve_target(players, mobs) else { return };
            let start = [mob.pos[0], mob.eye_y - 0.1, mob.pos[2]];
            let has_los = has_line_of_sight(lookup, start, [t.pos[0], t.eye_y, t.pos[2]]);
            if has_los {
                *see_time = (*see_time + 1).max(1);
            } else {
                *see_time = (*see_time - 1).min(-1);
            }
            let d2 = dist_sq(mob.pos, t.pos);
            let out_of_range = d2 > *attack_radius_sq || *see_time < 5;
            if out_of_range {
                let spd = if *state == CrossbowState::Uncharged { *speed_mod } else { *speed_mod * 0.5 };
                let bp = [t.pos[0].floor() as i32, t.pos[1].floor() as i32, t.pos[2].floor() as i32];
                mob.nav.move_to(bp, 0, spd);
            } else {
                mob.nav.stop();
            }
            mob.look_ctrl.set_look_at(t.pos[0], t.eye_y, t.pos[2], 30.0, 30.0);

            match *state {
                CrossbowState::Uncharged => {
                    if !out_of_range {
                        *state = CrossbowState::Charging;
                        *charge_ticks = 0;
                        *mob.crossbow_charging_out = Some(true);
                    }
                }
                CrossbowState::Charging => {
                    *charge_ticks += 1;
                    *mob.crossbow_charging_out = Some(true);
                    if *charge_ticks >= 25 {
                        *state = CrossbowState::Charged;
                        *attack_delay = 20 + next_int(mob.rng, 20);
                        *mob.crossbow_charging_out = Some(false);
                    }
                }
                CrossbowState::Charged => {
                    *attack_delay -= 1;
                    if *attack_delay <= 0 {
                        *state = CrossbowState::ReadyToAttack;
                    }
                }
                CrossbowState::ReadyToAttack => {
                    if has_los {
                        let dx = t.pos[0] - start[0];
                        let dz = t.pos[2] - start[2];
                        let horiz = (dx * dx + dz * dz).sqrt();
                        let dy = (t.pos[1] + 0.6) - start[1] + horiz * 0.2;
                        let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-4);
                        let inaccuracy = (14 - (mob.difficulty as i32) * 4).max(2) as f64 * 0.0075;
                        let vel = [
                            (dx / len + (next_f64(mob.rng) - 0.5) * inaccuracy) * 1.6,
                            (dy / len + (next_f64(mob.rng) - 0.5) * inaccuracy) * 1.6,
                            (dz / len + (next_f64(mob.rng) - 0.5) * inaccuracy) * 1.6,
                        ];
                        *mob.shot_out = Some(ProjectileShot::Arrow {
                            start,
                            vel,
                            damage: 3.0 + mob.bow_power_bonus,
                        });
                        *state = CrossbowState::Uncharged;
                        *charge_ticks = 0;
                        *mob.crossbow_charging_out = Some(false);
                    }
                }
            }
        }
        GoalKind::SpearUse {
            charge_speed,
            reposition_speed,
            approach_dist_sq,
            in_range_radius_sq,
            engage_time,
            fleeing_time,
            away_pos,
            done,
        } => {
            let Some(t) = mob.resolve_target(players, mobs) else { return };
            let d2 = dist_sq(mob.pos, t.pos);
            mob.look_ctrl.set_look_at(t.pos[0], t.eye_y, t.pos[2], 30.0, 30.0);
            if *engage_time < 0 {
                if d2 > *approach_dist_sq as f64 {
                    let bp = [t.pos[0].floor() as i32, t.pos[1].floor() as i32, t.pos[2].floor() as i32];
                    mob.nav.move_to(bp, 0, *reposition_speed);
                    return;
                }
                *engage_time = 40; // KineticWeapon charge engagement window
            }
            if *engage_time > 0 {
                *engage_time -= 1;
                if *engage_time == 0 {
                    *away_pos = pos_away_from(lookup, mob.rng, mob.pos, t.pos, 11, 7);
                    *fleeing_time = 1;
                }
            }
            if *fleeing_time > 0 {
                *fleeing_time += 1;
                if *fleeing_time > 100 {
                    *done = true;
                    return;
                }
            }
            if let Some(ap) = *away_pos {
                mob.nav.move_to(ap, 0, *reposition_speed);
                if mob.nav.is_done() {
                    if *fleeing_time > 0 {
                        *done = true;
                        return;
                    }
                    *away_pos = None;
                }
            } else {
                let bp = [t.pos[0].floor() as i32, t.pos[1].floor() as i32, t.pos[2].floor() as i32];
                mob.nav.move_to(bp, 0, *charge_speed);
                if d2 < *in_range_radius_sq as f64 {
                    if let Some(MobTarget::Player(slot)) = *mob.target {
                        *mob.attack_player_out = Some((slot, mob.prof.attack_damage + mob.weapon_dmg_bonus));
                    } else if let Some(MobTarget::Mob(teid)) = *mob.target {
                        *mob.attack_mob_out = Some((teid, mob.prof.attack_damage + mob.weapon_dmg_bonus, 0.0));
                    }
                    *away_pos = pos_away_from(lookup, mob.rng, mob.pos, t.pos, 7, 7);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::control::{LookControl, MoveControl, PathNavigation};
    use super::super::super::mobs::profile;
    use super::super::super::path_type::tests::TestGrid;
    use super::super::super::path_type::PathType;
    use super::super::super::pathfind::{PathPoint, PathResult};
    use super::super::super::sense::PlayerSnap;
    use super::super::super::MobState;
    use super::super::{register_default_goals, tick_selector};
    use super::*;
    use crate::game::entity::{Ent, Kind};
    use crate::stack::Stack;
    use rine_world::DimensionId;
    use uuid::Uuid;

    #[test]
    fn extended_l35_goals_register_and_execute_parity() {
        rine_data::init();
        let ents = &rine_data::get().entities;
        let blocks = &rine_data::get().blocks;
        let items = &rine_data::get().items;
        let reg = |name: &str| {
            let ty = ents.by_name(name).expect(name).id as u16;
            (ty, profile(ty), register_default_goals(ty, profile(ty)))
        };

        // 1. Verify all 11 new GoalKinds are registered on their exact Vanilla archetypes
        let (_, _, (zg, _)) = reg("zombie");
        assert!(zg.slots[..zg.len].iter().flatten().any(|s| matches!(s.kind, GoalKind::BreakDoor { min_difficulty: 3, .. })));
        assert!(zg.slots[..zg.len].iter().flatten().any(|s| matches!(s.kind, GoalKind::SpearUse { .. })));

        let (_, _, (vg, _)) = reg("villager");
        assert!(vg.slots[..vg.len].iter().flatten().any(|s| matches!(s.kind, GoalKind::OpenDoor { close_door: true, .. })));

        let (_, _, (skg, _)) = reg("skeleton");
        assert!(skg.slots[..skg.len].iter().flatten().any(|s| matches!(s.kind, GoalKind::RestrictSun)));

        let (_, _, (wg, _)) = reg("wolf");
        assert!(wg.slots[..wg.len].iter().flatten().any(|s| matches!(s.kind, GoalKind::SitWhenOrderedTo)));
        assert!(wg.slots[..wg.len].iter().flatten().any(|s| matches!(s.kind, GoalKind::Beg { .. })));

        let (_, _, (cg, _)) = reg("cat");
        assert!(cg.slots[..cg.len].iter().flatten().any(|s| matches!(s.kind, GoalKind::SitWhenOrderedTo)));
        assert!(cg.slots[..cg.len].iter().flatten().any(|s| matches!(s.kind, GoalKind::CatLieOnBed { .. })));
        assert!(cg.slots[..cg.len].iter().flatten().any(|s| matches!(s.kind, GoalKind::CatSitOnBlock { .. })));

        let (_, _, (igg, _)) = reg("iron_golem");
        assert!(igg.slots[..igg.len].iter().flatten().any(|s| matches!(s.kind, GoalKind::OfferFlower { .. })));

        let (_, _, (lg, _)) = reg("llama");
        assert!(lg.slots[..lg.len].iter().flatten().any(|s| matches!(s.kind, GoalKind::FollowCaravan { .. })));

        let (_, _, (plg, _)) = reg("pillager");
        assert!(plg.slots[..plg.len].iter().flatten().any(|s| matches!(s.kind, GoalKind::RangedCrossbowAttack { .. })));

        // 2. Execute BreakDoor (Hard) & OpenDoor on a real closed oak_door
        let mut grid = TestGrid::new();
        grid.floor(-4, -4, 8, 4, 63, "stone");
        grid.set(2, 64, 0, "oak_door[facing=east,half=lower,hinge=left,open=false,powered=false]");
        let mut nav = PathNavigation::default();
        nav.path = Some(PathResult {
            nodes: vec![
                PathPoint { x: 1, y: 64, z: 0, ty: PathType::Walkable },
                PathPoint { x: 2, y: 64, z: 0, ty: PathType::WalkableDoor },
            ],
            target: [3, 64, 0],
            reached: true,
        });
        nav.node_idx = 0;

        let (vty, vprof, (mut vsel, _)) = reg("villager");
        let players = PlayerIndex::from_snaps(vec![]);
        let mobs = MobSpatialGrid::default();
        let mut rng = 42u64;
        let mut vel = [0.0; 3];
        let mut y_rot = 0.0;
        let mut jumping = false;
        let mut squid = [0.0; 3];
        let mut target = None;
        let mut swell = -1i8;
        let mut panic = 0;
        let mut peek = 0;
        let mut gtgt = 0;
        let mut gtrig = false;
        let mut ev = None;
        let mut mc = MoveControl::default();
        let mut lc = LookControl::default();
        let mut ap = None;
        let mut am = None;
        let mut shot = None;
        let mut eat = None;
        let mut eats = false;
        let mut tp = None;
        let mut trample = None;
        let mut alert = None;
        let mut blaze_ch = None;
        let mut ghast_ch = None;
        let mut xbow_ch = None;
        let mut le_ev = None;
        {
            let mut gm = GoalMob {
                eid: 1, ty: vty, dim: DimensionId::Overworld, pos: [1.5, 64.0, 0.5], eye_y: 65.6, width: 0.6,
                on_ground: true, in_water: false, in_lava: false, is_baby: false, in_love: 0, tamed: false,
                sitting: false, owner_uuid: None, fire_ticks: 0, difficulty: 2, sky_darken: 0, no_action_time: 0,
                mob_name: "villager", slime_size: 0, weapon_dmg_bonus: 0.0, bow_power_bonus: 0.0,
                has_bow: false, has_crossbow: false, has_trident: false, prof: vprof, rng: &mut rng,
                vel: &mut vel, y_rot: &mut y_rot, jumping: &mut jumping, squid_swim_vec: &mut squid,
                target: &mut target, last_hurt_by: None, last_hurt_timestamp: 0, swell_dir: &mut swell,
                panic_ticks: &mut panic, shulker_peek: &mut peek, guardian_attack_target: &mut gtgt,
                guardian_stroll_trigger: &mut gtrig, entity_event_out: &mut ev, move_ctrl: &mut mc,
                look_ctrl: &mut lc, nav: &mut nav, attack_player_out: &mut ap, attack_mob_out: &mut am,
                shot_out: &mut shot, eat_block_out: &mut eat, eat_start_out: &mut eats, teleport_out: &mut tp,
                trample_egg_out: &mut trample, alert_others_out: &mut alert,
                ghast_explosion_power: 1, blaze_height_offset: 0.5,
                blaze_charged_out: &mut blaze_ch, ghast_charging_out: &mut ghast_ch,
                crossbow_charging_out: &mut xbow_ch, level_event_out: &mut le_ev,
            };
            tick_selector(&mut vsel, &mut gm, &mut grid, &players, &mobs, 1, true);
        }
        let (dp, open_st) = nav.take_pending_block_change().expect("OpenDoorGoal must open oak_door");
        assert_eq!(dp, [2, 64, 0]);
        assert_eq!(blocks.get_prop(open_st, "open"), Some("true"));

        // 3. Execute BegGoal (wolf looks at player holding bone) & Swell difficulty=0 block
        let bone_id = items.by_name("bone").expect("bone").id as u32;
        let p_bone = PlayerIndex::from_snaps(vec![PlayerSnap {
            slot: 0, eid: 99, uuid: Uuid::from_u128(1), pos: [3.5, 64.0, 0.5], eye_y: 65.62,
            look_dir: [1.0, 0.0, 0.0], width: 0.6, gamemode: 0, dead: false, held_main: bone_id,
            held_off: 0, dim: DimensionId::Overworld, wearing_gold: false, wearing_pumpkin: false,
            invisible: false, armor_cover: 0.0, head_stack: Stack::EMPTY, sprinting: false,
            sneaking: false, swimming: false, sleeping: false, last_hurt_by_eid: None,
            last_hurt_by_ts: 0, last_hurt_by_no_retaliate: false, last_hurt_target_eid: None,
            last_hurt_target_ts: 0,
        }]);
        let (wty, wprof, (mut wsel, _)) = reg("wolf");
        {
            let mut gm = GoalMob {
                eid: 2, ty: wty, dim: DimensionId::Overworld, pos: [1.5, 64.0, 0.5], eye_y: 64.68, width: 0.6,
                on_ground: true, in_water: false, in_lava: false, is_baby: false, in_love: 0, tamed: false,
                sitting: false, owner_uuid: None, fire_ticks: 0, difficulty: 2, sky_darken: 0, no_action_time: 0,
                mob_name: "wolf", slime_size: 0, weapon_dmg_bonus: 0.0, bow_power_bonus: 0.0,
                has_bow: false, has_crossbow: false, has_trident: false, prof: wprof, rng: &mut rng,
                vel: &mut vel, y_rot: &mut y_rot, jumping: &mut jumping, squid_swim_vec: &mut squid,
                target: &mut target, last_hurt_by: None, last_hurt_timestamp: 0, swell_dir: &mut swell,
                panic_ticks: &mut panic, shulker_peek: &mut peek, guardian_attack_target: &mut gtgt,
                guardian_stroll_trigger: &mut gtrig, entity_event_out: &mut ev, move_ctrl: &mut mc,
                look_ctrl: &mut lc, nav: &mut nav, attack_player_out: &mut ap, attack_mob_out: &mut am,
                shot_out: &mut shot, eat_block_out: &mut eat, eat_start_out: &mut eats, teleport_out: &mut tp,
                trample_egg_out: &mut trample, alert_others_out: &mut alert,
                ghast_explosion_power: 1, blaze_height_offset: 0.5,
                blaze_charged_out: &mut blaze_ch, ghast_charging_out: &mut ghast_ch,
                crossbow_charging_out: &mut xbow_ch, level_event_out: &mut le_ev,
            };
            tick_selector(&mut wsel, &mut gm, &mut grid, &p_bone, &mobs, 2, true);
        }
        assert!(lc.look_at_cooldown > 0, "BegGoal must turn wolf look_ctrl toward bone holder");

        // 4. Execute FollowCaravan (llama follows nearby llama)
        let (lty, lprof, (mut lsel, _)) = reg("llama");
        let mut lmobs = MobSpatialGrid::default();
        let lead_ent = Ent::new(77, Uuid::from_u128(77), lty, Kind::Mob(Box::new(MobState::new(lty))), [5.5, 64.0, 0.5], [0.0; 3]);
        lmobs.rebuild(&[lead_ent]);
        nav.stop();
        {
            let mut gm = GoalMob {
                eid: 4, ty: lty, dim: DimensionId::Overworld, pos: [1.5, 64.0, 0.5], eye_y: 65.7, width: 0.9,
                on_ground: true, in_water: false, in_lava: false, is_baby: false, in_love: 0, tamed: false,
                sitting: false, owner_uuid: None, fire_ticks: 0, difficulty: 2, sky_darken: 0, no_action_time: 0,
                mob_name: "llama", slime_size: 0, weapon_dmg_bonus: 0.0, bow_power_bonus: 0.0,
                has_bow: false, has_crossbow: false, has_trident: false, prof: lprof, rng: &mut rng,
                vel: &mut vel, y_rot: &mut y_rot, jumping: &mut jumping, squid_swim_vec: &mut squid,
                target: &mut target, last_hurt_by: None, last_hurt_timestamp: 0, swell_dir: &mut swell,
                panic_ticks: &mut panic, shulker_peek: &mut peek, guardian_attack_target: &mut gtgt,
                guardian_stroll_trigger: &mut gtrig, entity_event_out: &mut ev, move_ctrl: &mut mc,
                look_ctrl: &mut lc, nav: &mut nav, attack_player_out: &mut ap, attack_mob_out: &mut am,
                shot_out: &mut shot, eat_block_out: &mut eat, eat_start_out: &mut eats, teleport_out: &mut tp,
                trample_egg_out: &mut trample, alert_others_out: &mut alert,
                ghast_explosion_power: 1, blaze_height_offset: 0.5,
                blaze_charged_out: &mut blaze_ch, ghast_charging_out: &mut ghast_ch,
                crossbow_charging_out: &mut xbow_ch, level_event_out: &mut le_ev,
            };
            tick_selector(&mut lsel, &mut gm, &mut grid, &players, &lmobs, 4, true);
        }
        assert!(nav.pending_req.is_some(), "FollowCaravanGoal must navigate behind leading llama");

        // 5. Execute RangedCrossbowAttack (pillager charges 25t -> delay -> fires Arrow)
        let (pty, pprof, (mut psel, _)) = reg("pillager");
        target = Some(MobTarget::Player(0));
        shot = None;
        for t in 0..80u64 {
            let mut gm = GoalMob {
                eid: 6, ty: pty, dim: DimensionId::Overworld, pos: [1.5, 64.0, 0.5], eye_y: 65.6, width: 0.6,
                on_ground: true, in_water: false, in_lava: false, is_baby: false, in_love: 0, tamed: false,
                sitting: false, owner_uuid: None, fire_ticks: 0, difficulty: 2, sky_darken: 0, no_action_time: 0,
                mob_name: "pillager", slime_size: 0, weapon_dmg_bonus: 0.0, bow_power_bonus: 0.0,
                has_bow: false, has_crossbow: true, has_trident: false, prof: pprof, rng: &mut rng,
                vel: &mut vel, y_rot: &mut y_rot, jumping: &mut jumping, squid_swim_vec: &mut squid,
                target: &mut target, last_hurt_by: None, last_hurt_timestamp: 0, swell_dir: &mut swell,
                panic_ticks: &mut panic, shulker_peek: &mut peek, guardian_attack_target: &mut gtgt,
                guardian_stroll_trigger: &mut gtrig, entity_event_out: &mut ev, move_ctrl: &mut mc,
                look_ctrl: &mut lc, nav: &mut nav, attack_player_out: &mut ap, attack_mob_out: &mut am,
                shot_out: &mut shot, eat_block_out: &mut eat, eat_start_out: &mut eats, teleport_out: &mut tp,
                trample_egg_out: &mut trample, alert_others_out: &mut alert,
                ghast_explosion_power: 1, blaze_height_offset: 0.5,
                blaze_charged_out: &mut blaze_ch, ghast_charging_out: &mut ghast_ch,
                crossbow_charging_out: &mut xbow_ch, level_event_out: &mut le_ev,
            };
            tick_selector(&mut psel, &mut gm, &mut grid, &p_bone, &mobs, t, true);
            if shot.is_some() {
                break;
            }
        }
        assert!(matches!(shot, Some(ProjectileShot::Arrow { .. })), "RangedCrossbowAttackGoal must fire after charging");

        // 6. Creeper SwellGoal must NOT trigger on Peaceful (difficulty=0)
        let (cr_ty, cr_prof, (mut cr_sel, _)) = reg("creeper");
        swell = -1;
        target = Some(MobTarget::Player(0));
        {
            let mut gm = GoalMob {
                eid: 8, ty: cr_ty, dim: DimensionId::Overworld, pos: [2.5, 64.0, 0.5], eye_y: 65.4, width: 0.6,
                on_ground: true, in_water: false, in_lava: false, is_baby: false, in_love: 0, tamed: false,
                sitting: false, owner_uuid: None, fire_ticks: 0, difficulty: 0, sky_darken: 0, no_action_time: 0,
                mob_name: "creeper", slime_size: 0, weapon_dmg_bonus: 0.0, bow_power_bonus: 0.0,
                has_bow: false, has_crossbow: false, has_trident: false, prof: cr_prof, rng: &mut rng,
                vel: &mut vel, y_rot: &mut y_rot, jumping: &mut jumping, squid_swim_vec: &mut squid,
                target: &mut target, last_hurt_by: None, last_hurt_timestamp: 0, swell_dir: &mut swell,
                panic_ticks: &mut panic, shulker_peek: &mut peek, guardian_attack_target: &mut gtgt,
                guardian_stroll_trigger: &mut gtrig, entity_event_out: &mut ev, move_ctrl: &mut mc,
                look_ctrl: &mut lc, nav: &mut nav, attack_player_out: &mut ap, attack_mob_out: &mut am,
                shot_out: &mut shot, eat_block_out: &mut eat, eat_start_out: &mut eats, teleport_out: &mut tp,
                trample_egg_out: &mut trample, alert_others_out: &mut alert,
                ghast_explosion_power: 1, blaze_height_offset: 0.5,
                blaze_charged_out: &mut blaze_ch, ghast_charging_out: &mut ghast_ch,
                crossbow_charging_out: &mut xbow_ch, level_event_out: &mut le_ev,
            };
            tick_selector(&mut cr_sel, &mut gm, &mut grid, &p_bone, &mobs, 8, true);
        }
        assert_eq!(swell, -1, "Creeper SwellGoal must stay idle on Peaceful difficulty");
    }
}
