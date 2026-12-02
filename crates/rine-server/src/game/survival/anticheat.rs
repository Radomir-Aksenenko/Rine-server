//! Vanilla 26.3 anticheat movement validation (`ServerGamePacketListenerImpl`),
//! Spectator entity camera (`ServerPlayer.setCamera` / `C_SET_CAMERA`),
//! `Levitation` & `NetherTravel` advancement tracking (`ServerPlayer.tick`),
//! and vehicle distance `custom_stat` tracking.

use super::combat_fx::entity_has_effect;
use super::core::climbable;
use crate::game::{out, Game};
use crate::out::set_camera;
use rine_protocol::text::Text;
use std::cell::RefCell;

const MAX_FLYING_TICKS: u32 = 80;
const MOVED_WRONGLY_SQ: f64 = 0.0625;
const NORMAL_SPEED_BUDGET: f64 = 100.0;
const ELYTRA_SPEED_BUDGET: f64 = 300.0;

#[derive(Default)]
struct AnticheatSlot {
    eid: i32,
    first_good: Option<[f64; 3]>,
    received_move_packets: u64,
    known_move_packets: u64,
    client_is_floating: bool,
    above_ground_ticks: u32,
    camera_eid: Option<i32>,
    levitation_start: Option<([f64; 3], u64)>,
}

thread_local! {
    static AC_STATE: RefCell<Vec<Option<AnticheatSlot>>> = const { RefCell::new(Vec::new()) };
}

fn with_slot<R>(slot: usize, eid: i32, f: impl FnOnce(&mut AnticheatSlot) -> R) -> R {
    AC_STATE.with(|m| {
        let mut v = m.borrow_mut();
        if v.len() <= slot {
            v.resize_with(slot + 1, || None);
        }
        let need_new = v[slot].as_ref().is_none_or(|s| s.eid != eid);
        if need_new {
            v[slot] = Some(AnticheatSlot { eid, ..Default::default() });
        }
        if let Some(s) = v[slot].as_mut() {
            f(s)
        } else {
            let mut fallback = AnticheatSlot { eid, ..Default::default() };
            f(&mut fallback)
        }
    })
}

pub(crate) fn clear_slot(slot: usize) {
    AC_STATE.with(|m| {
        let mut v = m.borrow_mut();
        if let Some(s) = v.get_mut(slot) {
            *s = None;
        }
    });
}

pub(crate) fn prune(g: &Game) {
    AC_STATE.with(|m| {
        let mut v = m.borrow_mut();
        for (slot, entry) in v.iter_mut().enumerate() {
            if let Some(s) = entry.as_ref() {
                let alive = g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| p.eid == s.eid);
                if !alive {
                    *entry = None;
                }
            }
        }
    });
}

/// Resets anticheat anchors after a server-initiated teleport or dimension change.
pub fn on_server_teleport(slot: usize, eid: i32, pos: [f64; 3]) {
    with_slot(slot, eid, |s| {
        s.first_good = Some(pos);
        s.client_is_floating = false;
        s.above_ground_ticks = 0;
        s.known_move_packets = s.received_move_packets;
    });
}

// -------------------------------------------------- Spectator Camera (C_SET_CAMERA)

/// Returns the active camera entity ID if spectating another entity.
pub fn spectator_camera(slot: usize, eid: i32) -> Option<i32> {
    AC_STATE.with(|m| {
        m.borrow()
            .get(slot)
            .and_then(|o| o.as_ref())
            .filter(|s| s.eid == eid)
            .and_then(|s| s.camera_eid)
    })
}

/// Vanilla `ServerPlayer.setCamera`: sets or clears a Spectator's entity camera and emits `C_SET_CAMERA`.
pub fn set_spectator_camera(g: &mut Game, slot: usize, target_eid: Option<i32>) -> bool {
    let Some((peid, gm)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.eid, p.gamemode)) else {
        return false;
    };
    let next = target_eid.filter(|&t| t != peid && gm == 3);
    let target_pos_dim = if let Some(teid) = next {
        if let Some(&tslot) = g.by_eid.get(&teid) {
            g.players
                .get(tslot)
                .and_then(|o| o.as_ref())
                .filter(|tp| !tp.dead)
                .map(|tp| (tp.dim, tp.pos, tp.yaw, tp.pitch))
        } else {
            g.entities
                .get(teid)
                .filter(|e| !e.removed)
                .map(|e| (e.dim, e.pos, e.rot[0], e.rot[1]))
        }
    } else {
        None
    };
    if next.is_some() && target_pos_dim.is_none() {
        return false;
    }
    let prev = with_slot(slot, peid, |s| {
        let old = s.camera_eid;
        s.camera_eid = next;
        old
    });
    if prev == next {
        return false;
    }
    let cam_eid = next.unwrap_or(peid);
    if let Some((tdim, tpos, tyaw, tpitch)) = target_pos_dim {
        let cur_dim = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.dim);
        if cur_dim == Some(tdim) {
            if let Some(p) = g.player(slot) {
                p.pos = tpos;
                p.yaw = tyaw;
                p.pitch = tpitch;
            }
        } else {
            super::super::dimension::change_dimension(
                g,
                slot,
                tdim,
                tpos,
                tyaw,
                tpitch,
                super::super::dimension::KEEP_ALL_DATA,
                false,
                false,
            );
        }
    }
    if let Some(p) = g.player(slot) {
        p.send(set_camera(cam_eid));
    }
    true
}

/// Per-tick Spectator camera sync & exit on `Shift` (`sneaking`) or target removal/death.
pub(crate) fn tick_spectator_camera(g: &mut Game, slot: usize) {
    let Some((peid, gm, sneaking, pdim)) = g
        .players
        .get(slot)
        .and_then(|o| o.as_ref())
        .map(|p| (p.eid, p.gamemode, p.sneaking, p.dim))
    else {
        return;
    };
    let Some(cam_eid) = spectator_camera(slot, peid) else {
        return;
    };
    if gm != 3 || sneaking {
        set_spectator_camera(g, slot, None);
        return;
    }
    let target = if let Some(&tslot) = g.by_eid.get(&cam_eid) {
        g.players
            .get(tslot)
            .and_then(|o| o.as_ref())
            .filter(|tp| !tp.dead)
            .map(|tp| (tp.dim, tp.pos, tp.yaw, tp.pitch))
    } else {
        g.entities
            .get(cam_eid)
            .filter(|e| !e.removed)
            .map(|e| (e.dim, e.pos, e.rot[0], e.rot[1]))
    };
    let Some((tdim, tpos, tyaw, tpitch)) = target else {
        set_spectator_camera(g, slot, None);
        return;
    };
    if tdim == pdim {
        if let Some(p) = g.player(slot) {
            p.pos = tpos;
            p.yaw = tyaw;
            p.pitch = tpitch;
        }
    } else {
        super::super::dimension::change_dimension(
            g,
            slot,
            tdim,
            tpos,
            tyaw,
            tpitch,
            super::super::dimension::KEEP_ALL_DATA,
            false,
            false,
        );
        if let Some(p) = g.player(slot) {
            p.send(set_camera(cam_eid));
        }
    }
}

// -------------------------------------------------- Movement Anticheat (L42, L43, L47)

/// Checks whether AABB `[min..max]` intersects any solid block collision shape in `world`.
/// Uses a tight shrink epsilon `1e-4` matching Vanilla `VoxelShapes.joinIsNotEmpty`.
#[inline]
pub fn aabb_intersects_solid(world: &crate::game::world::World, min: [f64; 3], max: [f64; 3]) -> bool {
    const EPS: f64 = 1e-4;
    let x0 = (min[0] + EPS).floor() as i32;
    let x1 = (max[0] - EPS).floor() as i32;
    let y0 = (min[1] + EPS).floor() as i32;
    let y1 = (max[1] - EPS).floor() as i32;
    let z0 = (min[2] + EPS).floor() as i32;
    let z1 = (max[2] - EPS).floor() as i32;
    let blocks = &rine_data::get().blocks;
    for bx in x0..=x1 {
        for by in y0..=y1 {
            for bz in z0..=z1 {
                let st = world.get_block(bx, by, bz);
                if st == 0 {
                    continue;
                }
                let sh = blocks.state(st).shape as usize;
                if sh == 0 {
                    continue;
                }
                if sh == 1 {
                    return true;
                }
                for b in &blocks.shapes[sh] {
                    let bmin = [bx as f64 + b[0] as f64, by as f64 + b[1] as f64, bz as f64 + b[2] as f64];
                    let bmax = [bx as f64 + b[3] as f64, by as f64 + b[4] as f64, bz as f64 + b[5] as f64];
                    if min[0] + EPS < bmax[0]
                        && max[0] - EPS > bmin[0]
                        && min[1] + EPS < bmax[1]
                        && max[1] - EPS > bmin[1]
                        && min[2] + EPS < bmax[2]
                        && max[2] - EPS > bmin[2]
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Checks if any solid block, fluid, or climbable block is within/immediately beneath the player's AABB
/// (`ServerGamePacketListenerImpl.noBlocksAround`).
fn no_blocks_around(world: &crate::game::world::World, pos: [f64; 3], hw: f64, h: f64) -> bool {
    let x0 = (pos[0] - hw - 0.0625).floor() as i32;
    let x1 = (pos[0] + hw + 0.0625).floor() as i32;
    let y0 = (pos[1] - 0.55).floor() as i32;
    let y1 = (pos[1] + h + 0.0625).floor() as i32;
    let z0 = (pos[2] - hw - 0.0625).floor() as i32;
    let z1 = (pos[2] + hw + 0.0625).floor() as i32;
    let blocks = &rine_data::get().blocks;
    for bx in x0..=x1 {
        for by in y0..=y1 {
            for bz in z0..=z1 {
                let st = world.get_block(bx, by, bz);
                if st == 0 {
                    continue;
                }
                if blocks.state(st).shape != 0
                    || blocks.has(st, rine_data::blocks::flag::WATER | rine_data::blocks::flag::LAVA)
                    || climbable(&blocks.block_of(st).name)
                {
                    return false;
                }
            }
        }
    }
    true
}

/// Swept wall-collision check for `moved wrongly!`: steps from `start` to `target` in <= 0.25-block
/// increments and rejects if the player enters a newly intersecting solid block beyond `MOVED_WRONGLY_SQ`.
fn moved_wrongly_into_wall(
    world: &crate::game::world::World,
    start: [f64; 3],
    target: [f64; 3],
    hw: f64,
    h: f64,
) -> bool {
    let old_min = [start[0] - hw, start[1], start[2] - hw];
    let old_max = [start[0] + hw, start[1] + h, start[2] + hw];
    if aabb_intersects_solid(world, old_min, old_max) {
        // Already embedded in a block: allow player to move out (Vanilla `hasNewCollision`).
        return false;
    }
    let dx = target[0] - start[0];
    let dy = target[1] - start[1];
    let dz = target[2] - start[2];
    let dist_sq = dx * dx + dy * dy + dz * dz;
    if dist_sq <= MOVED_WRONGLY_SQ {
        // Tiny sub-0.25 move: still reject if target AABB directly clips into a new solid block.
        let new_min = [target[0] - hw, target[1], target[2] - hw];
        let new_max = [target[0] + hw, target[1] + h, target[2] + hw];
        return aabb_intersects_solid(world, new_min, new_max);
    }
    let steps = (dist_sq.sqrt() / 0.25).ceil().clamp(1.0, 32.0) as usize;
    for i in 1..=steps {
        let t = (i as f64) / (steps as f64);
        let cx = start[0] + dx * t;
        let cy = start[1] + dy * t;
        let cz = start[2] + dz * t;
        let cmin = [cx - hw, cy, cz - hw];
        let cmax = [cx + hw, cy + h, cz + hw];
        if aabb_intersects_solid(world, cmin, cmax) {
            return true;
        }
    }
    false
}

/// Validates a client movement packet against Vanilla 26.3 anticheat rules:
/// 1. `moved too quickly!` packet-budget speed check (`100.0` normal / `300.0` elytra).
/// 2. `moved wrongly!` solid-block / wall-clip check in Survival & Adventure.
/// 3. Floating state tracking for `aboveGroundTickCount` (`allow-flight`).
///
/// Returns `true` if movement is accepted; returns `false` after sending a corrective teleport.
pub fn validate_player_move(g: &mut Game, slot: usize, target: [f64; 3], on_ground: bool) -> bool {
    let Some((eid, gm, dim, start, yaw, pitch, vel, fall_flying, spin_ticks, may_fly, sleeping, hw, h, name)) =
        g.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
            let (_, mf, _, _) = p.effective_abilities();
            (
                p.eid,
                p.gamemode,
                p.dim,
                p.pos,
                p.yaw,
                p.pitch,
                p.vel,
                p.fall_flying,
                p.spin_attack_ticks,
                mf || p.flying,
                p.sleep.is_some(),
                p.half_width(),
                p.height(),
                p.name.clone(),
            )
        })
    else {
        return false;
    };

    // 1. Packet-budget speed check (`ServerGamePacketListenerImpl.handlePlayerPositionChange`)
    let (first_good, delta_packets) = with_slot(slot, eid, |s| {
        s.received_move_packets = s.received_move_packets.saturating_add(1);
        let mut dp = s.received_move_packets.saturating_sub(s.known_move_packets);
        if dp > 5 {
            dp = 1;
        }
        let fg = *s.first_good.get_or_insert(start);
        (fg, dp.max(1))
    });

    // Vanilla checks speed for Survival/Adventure (and non-Spectator non-flying Creative when not teleporting).
    let check_speed = gm != 3 && !(gm == 1 && may_fly);
    if check_speed {
        let xd = target[0] - first_good[0];
        let yd = target[1] - first_good[1];
        let zd = target[2] - first_good[2];
        let moved_dist = xd * xd + yd * yd + zd * zd;
        let expected_dist = vel[0] * vel[0] + vel[1] * vel[1] + vel[2] * vel[2];
        let budget = if fall_flying { ELYTRA_SPEED_BUDGET } else { NORMAL_SPEED_BUDGET };
        if moved_dist - expected_dist > budget * (delta_packets as f64) {
            tracing::warn!("{name} moved too quickly! {xd:.2},{yd:.2},{zd:.2}");
            if let Some(p) = g.player(slot) {
                p.teleport(start[0], start[1], start[2], yaw, pitch);
            }
            on_server_teleport(slot, eid, start);
            return false;
        }
    }

    // 2. Wall-clip / `moved wrongly!` check (Survival & Adventure, outside post-impulse grace)
    let in_grace = super::current_impulse_impact_pos(slot, eid).is_some();
    if (gm == 0 || gm == 2) && !sleeping && !in_grace && moved_wrongly_into_wall(g.dim_world(dim), start, target, hw, h) {
        tracing::warn!("{name} moved wrongly!");
        if let Some(p) = g.player(slot) {
            p.teleport(start[0], start[1], start[2], yaw, pitch);
        }
        on_server_teleport(slot, eid, start);
        return false;
    }

    // 3. Update `clientIsFloating` (`ServerGamePacketListenerImpl.handlePlayerPositionChange`)
    let oy_dist = target[1] - start[1];
    let has_levitation = entity_has_effect(g, eid, "minecraft:levitation");
    let has_slow_falling = entity_has_effect(g, eid, "minecraft:slow_falling");
    let floating = oy_dist >= -0.03125
        && !on_ground
        && gm != 3
        && !g.shared.config.allow_flight
        && !may_fly
        && !has_levitation
        && !has_slow_falling
        && !fall_flying
        && spin_ticks == 0
        && no_blocks_around(g.dim_world(dim), target, hw, h);

    with_slot(slot, eid, |s| {
        s.client_is_floating = floating;
        if !floating {
            s.above_ground_ticks = 0;
        }
    });
    true
}

/// Returns the vehicle entity ID currently carrying `eid`, if any.
#[inline]
pub(crate) fn vehicle_of_eid(g: &Game, eid: i32) -> Option<i32> {
    g.entities.passengers.iter().find_map(|(&veid, ps)| ps.contains(&eid).then_some(veid))
}

/// Per-tick anticheat + `Levitation` + `NetherTravel` advancement evaluation (`ServerPlayer.tick`
/// and `ServerGamePacketListenerImpl.tick`). Zero heap allocations on idle ticks.
pub(crate) fn tick_player_anticheat_and_motion(g: &mut Game, slot: usize) {
    let now = g.tick;
    let Some((eid, gm, dim, pos, dead, sleeping, may_fly, fall_flying, entered_nether)) =
        g.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
            let (_, mf, _, _) = p.effective_abilities();
            (
                p.eid,
                p.gamemode,
                p.dim,
                p.pos,
                p.dead,
                p.sleep.is_some(),
                mf || p.flying,
                p.fall_flying,
                p.entered_nether_pos,
            )
        })
    else {
        return;
    };
    let vehicle_eid = vehicle_of_eid(g, eid);

    if dead {
        clear_slot(slot);
        return;
    }

    // 1. Levitation advancement (`ServerPlayer.tick` -> `CriteriaTriggers.LEVITATION`)
    let has_levitation = entity_has_effect(g, eid, "minecraft:levitation");
    let lev_check = with_slot(slot, eid, |s| {
        if has_levitation {
            let (start_pos, start_tick) = *s.levitation_start.get_or_insert((pos, now));
            Some((start_pos, now.saturating_sub(start_tick) as i32))
        } else {
            s.levitation_start = None;
            None
        }
    });
    if let Some((start_pos, dur_ticks)) = lev_check {
        g.check_levitation_advancements(slot, start_pos, pos, dur_ticks);
    }

    // 2. Nether travel advancement (`ServerPlayer.triggerDimensionChangeTriggers`)
    if dim == rine_world::DimensionId::Overworld {
        if let Some(np) = entered_nether {
            g.check_nether_travel_advancements(slot, np, pos);
            if let Some(p) = g.player(slot) {
                p.entered_nether_pos = None;
            }
        }
    }

    // 3. Flight anticheat (`ServerGamePacketListenerImpl.tick`: `aboveGroundTickCount > 80`)
    let exempt = gm == 3
        || g.shared.config.allow_flight
        || may_fly
        || sleeping
        || vehicle_eid.is_some()
        || fall_flying
        || has_levitation
        || entity_has_effect(g, eid, "minecraft:slow_falling");
    let kick_flying = with_slot(slot, eid, |s| {
        s.known_move_packets = s.received_move_packets;
        s.first_good = Some(pos);
        if s.client_is_floating && !exempt {
            s.above_ground_ticks = s.above_ground_ticks.saturating_add(1);
            s.above_ground_ticks > MAX_FLYING_TICKS
        } else {
            s.above_ground_ticks = 0;
            false
        }
    });
    if kick_flying {
        super::super::cmd::commands::players::disconnect(g, slot, &Text::key("multiplayer.disconnect.flying"));
        clear_slot(slot);
    }
}

/// Awards the appropriate vanilla 26.3 vehicle travel `custom_stat` (`*_ONE_CM`) when riding.
pub(crate) fn award_vehicle_travel_stat(g: &mut Game, slot: usize, vehicle_eid: i32, delta_blocks: f64) {
    let cm = (delta_blocks * 100.0).round() as i32;
    if cm <= 0 {
        return;
    }
    let Some(vty) = g.entities.get(vehicle_eid).map(|e| e.ty) else {
        return;
    };
    let name = rine_data::get().entities.list.get(vty as usize).map_or("", |e| e.name.as_str());
    let short = name.strip_prefix("minecraft:").unwrap_or(name);
    let stat = if short.ends_with("_boat") || short.ends_with("_raft") || short == "boat" {
        crate::stats::custom::BOAT_ONE_CM
    } else if short.contains("minecart") {
        crate::stats::custom::MINECART_ONE_CM
    } else if short == "pig" {
        crate::stats::custom::PIG_ONE_CM
    } else if matches!(short, "horse" | "donkey" | "mule" | "skeleton_horse" | "zombie_horse" | "llama" | "trader_llama" | "camel") {
        crate::stats::custom::HORSE_ONE_CM
    } else if short == "strider" {
        crate::stats::custom::STRIDER_ONE_CM
    } else if short == "happy_ghast" {
        crate::stats::custom::HAPPY_GHAST_ONE_CM
    } else if short == "nautilus" {
        crate::stats::custom::NAUTILUS_ONE_CM
    } else {
        return;
    };
    g.award_custom_stat(slot, stat, cm);
}

/// Applies main-thread projectile enchantment side effects (`Punch`, `Flame`, `Impaling`,
/// `Channeling`, `Loyalty` trident return/pickup) and syncs player team `friendlyFire` state.
pub(crate) fn tick_enchanted_arrows(g: &mut Game) {
    use super::core::{SOUND_NEUTRAL, SOUND_PLAYERS};
    if g.cs.scoreboard.has_disabled_friendly_fire() {
        let sb = &g.cs.scoreboard;
        super::super::projectile::sync_player_teams(g.players.iter().flatten().filter_map(|p| {
            let tid = sb.team_id_of_holder(&p.name)?;
            let ff = sb.team_of_holder(&p.name).map_or(true, |t| t.friendly_fire);
            Some((p.eid, p.slot, tid, ff))
        }));
    } else {
        super::super::projectile::clear_player_teams();
    }

    let pending = super::super::projectile::drain_pending_effects();
    let thundering = g.cs.world.weather.thundering;
    for fx in pending {
        match fx {
            super::super::projectile::PendingArrowEffect::HitPlayer { owner_eid, slot, vel, pos, punch, flame, channeling, .. } => {
                let Some((peid, pdim)) = g.players.get(slot).and_then(|o| o.as_ref()).and_then(|p| (!p.dead && p.gamemode != 3).then_some((p.eid, p.dim))) else {
                    continue;
                };
                if punch > 0 {
                    let kb_res = g.cs.effect.attr_value(peid, super::super::cmd::commands::effect::ATTR_KNOCKBACK_RES);
                    if let Some(dv) = super::super::projectile::punch_velocity(vel, punch, kb_res) {
                        if let Some(p) = g.player(slot) {
                            p.vel[0] += dv[0];
                            p.vel[1] += dv[1];
                            p.vel[2] += dv[2];
                            let v = p.vel;
                            p.send(out::entity_motion(peid, v[0], v[1], v[2]));
                        }
                    }
                }
                if flame {
                    let burn_mult = g.cs.effect.attr_value(peid, super::super::cmd::commands::effect::ATTR_BURNING_TIME);
                    let fire_ticks = (100.0 * burn_mult).ceil().clamp(0.0, i16::MAX as f64) as i16;
                    if let Some(p) = g.player(slot) {
                        if p.gamemode != 1 && p.fire_ticks < fire_ticks {
                            p.fire_ticks = fire_ticks;
                        }
                    }
                    super::super::track::flags_changed(g, slot);
                }
                if channeling && thundering && pdim.has_skylight() {
                    let bp = rine_protocol::BlockPos::new(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
                    if g.dim_world(pdim).can_see_sky(bp) {
                        super::super::cmd::commands::world::spawn_lightning_bolt(g, pdim, pos, false);
                        super::super::track::sound_near_dim(g, pdim, "minecraft:item.trident.thunder", SOUND_NEUTRAL, pos, 5.0, 1.0, None);
                        if let Some(&oslot) = g.by_eid.get(&owner_eid) {
                            if let Some(pty) = rine_data::get().entities.id("player").map(|v| v as u16) {
                                g.check_channeled_lightning_advancements(oslot, &[pty]);
                            }
                        }
                    }
                }
            }
            super::super::projectile::PendingArrowEffect::HitMob { owner_eid, ent_idx, vel, pos, base_damage, punch, flame, impaling, channeling, .. } => {
                let Some((meid, mty, mdim)) = g.entities.list.get(ent_idx).and_then(|e| (!e.removed).then_some((e.eid, e.ty, e.dim))) else {
                    continue;
                };
                if punch > 0 {
                    let kb_res = g.cs.effect.attr_value(meid, super::super::cmd::commands::effect::ATTR_KNOCKBACK_RES);
                    if let Some(dv) = super::super::projectile::punch_velocity(vel, punch, kb_res) {
                        if let Some(e) = g.entities.list.get_mut(ent_idx) {
                            e.vel[0] += dv[0];
                            e.vel[1] += dv[1];
                            e.vel[2] += dv[2];
                            let v = e.vel;
                            g.entities.extra.push((meid, out::frame(out::entity_motion(meid, v[0], v[1], v[2]))));
                        }
                    }
                }
                if flame {
                    if let Some(e) = g.entities.list.get_mut(ent_idx) {
                        if let super::super::entity::Kind::Mob(m) = &mut e.kind {
                            if m.fire_ticks < 100 {
                                m.fire_ticks = 100;
                            }
                        }
                    }
                }
                if impaling > 0 {
                    let bonus = super::super::projectile::impaling_bonus(impaling, crate::combat_data::entity_vuln(mty));
                    if bonus > 0.0 {
                        let tick_now = g.tick;
                        let inv = g.ent_meta.get(&meid).is_some_and(|m| m.invulnerable);
                        let mut died = false;
                        if let Some(e) = g.entities.list.get_mut(ent_idx) {
                            let epos = e.pos;
                            let mut evel = e.vel;
                            let on_g = e.on_ground;
                            if let super::super::entity::Kind::Mob(m) = &mut e.kind {
                                let r = super::super::entity::ai::hurt_mob(m, epos, &mut evel, on_g, inv, base_damage + bonus, "trident", None, None, tick_now);
                                e.vel = evel;
                                if r.applied {
                                    g.entities.extra.push((meid, out::frame(out::Meta::new(meid).float(9, m.health.max(0.0)).finish())));
                                    died = r.died;
                                }
                            }
                        }
                        if died {
                            g.entities.extra.push((meid, out::frame(out::entity_event(meid, 3))));
                        }
                    }
                }
                if channeling && thundering && mdim.has_skylight() {
                    let bp = rine_protocol::BlockPos::new(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
                    if g.dim_world(mdim).can_see_sky(bp) {
                        super::super::cmd::commands::world::spawn_lightning_bolt(g, mdim, pos, false);
                        super::super::track::sound_near_dim(g, mdim, "minecraft:item.trident.thunder", SOUND_NEUTRAL, pos, 5.0, 1.0, None);
                        if let Some(&oslot) = g.by_eid.get(&owner_eid) {
                            g.check_channeled_lightning_advancements(oslot, &[mty]);
                        }
                    }
                }
            }
            super::super::projectile::PendingArrowEffect::ChannelingBlock { owner_eid, pos } => {
                if thundering {
                    let dim = g
                        .by_eid
                        .get(&owner_eid)
                        .and_then(|&s| g.players.get(s))
                        .and_then(|o| o.as_ref())
                        .map_or(rine_world::DimensionId::Overworld, |p| p.dim);
                    if dim.has_skylight() {
                        let bp = rine_protocol::BlockPos::new(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
                        if g.dim_world(dim).can_see_sky(bp) {
                            super::super::cmd::commands::world::spawn_lightning_bolt(g, dim, pos, false);
                            super::super::track::sound_near_dim(g, dim, "minecraft:item.trident.thunder", SOUND_NEUTRAL, pos, 5.0, 1.0, None);
                        }
                    }
                }
            }
        }
    }

    if !super::super::projectile::has_arrow_meta() {
        return;
    }

    let loyalty_eids = super::super::projectile::loyalty_trident_eids();
    for teid in loyalty_eids {
        let Some(idx) = g.entities.slot_of(teid) else { continue };
        let (owner_eid, dim, pickup, mut pos, mut vel, mut in_ground, in_ground_time) = {
            let e = &g.entities.list[idx];
            if e.removed {
                continue;
            }
            let super::super::entity::Kind::Arrow { owner_eid, pickup, in_ground, in_ground_time, .. } = e.kind else {
                continue;
            };
            (owner_eid, e.dim, pickup, e.pos, e.vel, in_ground, in_ground_time)
        };
        let owner_slot = g.by_eid.get(&owner_eid).copied();
        let (owner_alive, owner_eye) = owner_slot
            .and_then(|s| g.players.get(s))
            .and_then(|o| o.as_ref())
            .map_or((false, None), |p| (!p.dead && p.gamemode != 3 && p.dim == dim, Some(p.eye())));
        match super::super::projectile::step_loyalty_trident(teid, &mut in_ground, in_ground_time, &mut pos, &mut vel, owner_eye, owner_alive) {
            super::super::projectile::LoyaltyStep::NotReturning => {}
            super::super::projectile::LoyaltyStep::DropAndRemove { item } => {
                if let Some(e) = g.entities.list.get_mut(idx) {
                    e.removed = true;
                }
                if pickup == 1 {
                    if let Some(st) = item {
                        super::super::entity::spawn_item_in(g, dim, [pos[0], pos[1] + 0.1, pos[2]], [0.0, 0.2, 0.0], st, 10);
                    }
                }
            }
            super::super::projectile::LoyaltyStep::Returning { first_tick, arrived, pickup_item } => {
                if let Some(e) = g.entities.list.get_mut(idx) {
                    e.pos = pos;
                    e.vel = vel;
                    if let super::super::entity::Kind::Arrow { in_ground: ig, .. } = &mut e.kind {
                        *ig = in_ground;
                    }
                    if arrived {
                        e.removed = true;
                    }
                }
                if first_tick {
                    g.entities.extra.push((teid, out::frame(out::Meta::new(teid).byte(8, 0x02).finish())));
                    super::super::track::sound_near_dim(g, dim, "minecraft:item.trident.return", SOUND_PLAYERS, pos, 10.0, 1.0, None);
                }
                if arrived && pickup == 1 {
                    if let (Some(oslot), Some(st)) = (owner_slot, pickup_item) {
                        let leftover = g.player(oslot).map_or(0, |p| {
                            let rem = p.inv.add(st.clone());
                            let pkt = p.inventory_packet();
                            p.send(pkt);
                            rem
                        });
                        if leftover > 0 {
                            super::super::entity::spawn_item_in(g, dim, pos, [0.0, 0.2, 0.0], st.with_count(leftover), 0);
                        }
                        super::super::track::sound_near_dim(g, dim, "minecraft:entity.item.pickup", SOUND_PLAYERS, pos, 0.2, 1.8, None);
                    }
                }
            }
        }
    }

    super::super::projectile::prune_arrow_meta(|eid| g.entities.slot_of(eid).is_some_and(|i| !g.entities.list[i].removed));
}

#[cfg(test)]
mod anticheat_and_camera_tests {
    use super::*;
    use crate::config::Config;
    use crate::game::cmd::commands::effect::{add_effect, Effect};
    use crate::game::{entity, interact};
    use crate::net::{offline_uuid, ClientInfo, NewPlayer, Out, Shared};
    use rine_protocol::BlockPos;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::Arc;

    fn make_ac_game(tag: &str) -> (Game, usize, std::path::PathBuf) {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-ac-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let config = Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            allow_flight: false,
            ..Config::default()
        };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = Arc::new(Shared {
            config,
            online: AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        let mut g = Game::new(shared.clone(), new_rx, wake_rx, Arc::new(AtomicBool::new(true)));
        let stone = rine_data::get().blocks.default_state("stone");
        for cx in -1..=1 {
            for cz in -1..=1 {
                let cp = rine_world::ChunkPos::new(cx, cz);
                let mut c = rine_world::Chunk::new(cp);
                for x in 0..16 {
                    for z in 0..16 {
                        c.set_raw(x, 63, z, stone);
                    }
                }
                c.finish_bulk();
                g.world.chunks.insert(
                    cp,
                    crate::game::world::ChunkSlot {
                        chunk: Box::new(c),
                        frame: None,
                        forget_frame: None,
                        viewers: Vec::new(),
                        idle_since: 0,
                        uid: 1,
                    },
                );
            }
        }
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
        let _ = shared.new_players.send(NewPlayer {
            uuid: offline_uuid("ac_tester"),
            name: "ac_tester".to_string(),
            properties: Vec::new(),
            info: ClientInfo { view_distance: 2, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();
        let slot = g.players.iter().position(Option::is_some).unwrap();
        {
            let p = g.player(slot).unwrap();
            p.pos = [4.5, 64.0, 4.5];
            p.gamemode = 0;
            p.client_loaded = true;
            p.client_loaded_timeout = 0;
            p.spawn_invulnerable_time = 0;
        }
        (g, slot, dir)
    }

    fn frame_packet_id(frame: &[u8]) -> Option<i32> {
        let mut dec = rine_protocol::FrameDecoder::default();
        dec.set_compression(crate::out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed));
        dec.feed(frame);
        let pkt = dec.next().ok().flatten()?;
        rine_protocol::Reader::new(&pkt).varint().ok()
    }

    #[test]
    fn spectator_camera_enter_follow_and_exit_on_sneak() {
        let (mut g, slot, dir) = make_ac_game("spectator_cam");
        let peid = g.players[slot].as_ref().unwrap().eid;
        let pig_ty = rine_data::get().entities.id("pig").unwrap() as u16;
        let mob = entity::spawn_mob(&mut g, pig_ty, [7.5, 64.0, 4.5]);
        {
            let p = g.player(slot).unwrap();
            p.gamemode = 3; // Spectator
            p.out.clear();
        }
        interact::attack(&mut g, slot, mob);
        assert_eq!(spectator_camera(slot, peid), Some(mob));
        let saw_cam = g.players[slot]
            .as_ref()
            .unwrap()
            .out
            .iter()
            .any(|f| frame_packet_id(f) == Some(rine_protocol::ids::play::C_SET_CAMERA));
        assert!(saw_cam, "Spectator attack must send C_SET_CAMERA(mob_eid)");

        // Follow mob movement
        if let Some(i) = g.entities.slot_of(mob) {
            g.entities.list[i].pos = [9.0, 64.0, 4.5];
        }
        tick_spectator_camera(&mut g, slot);
        assert!((g.players[slot].as_ref().unwrap().pos[0] - 9.0).abs() < 1e-6);

        // Sneaking exits camera back to player
        {
            let p = g.player(slot).unwrap();
            p.sneaking = true;
            p.out.clear();
        }
        tick_spectator_camera(&mut g, slot);
        assert_eq!(spectator_camera(slot, peid), None);
        let saw_reset = g.players[slot]
            .as_ref()
            .unwrap()
            .out
            .iter()
            .any(|f| frame_packet_id(f) == Some(rine_protocol::ids::play::C_SET_CAMERA));
        assert!(saw_reset, "Shift must send C_SET_CAMERA(player_eid)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn anticheat_moved_wrongly_and_moved_too_quickly() {
        let (mut g, slot, dir) = make_ac_game("ac_wall_speed");
        let stone = rine_data::get().blocks.default_state("stone");
        for y in 64..67 {
            g.world.set_block(BlockPos::new(6, y, 4), stone);
        }
        let eid = g.players[slot].as_ref().unwrap().eid;
        on_server_teleport(slot, eid, [4.5, 64.0, 4.5]);

        // 1. Valid step in air/open space passes
        assert!(validate_player_move(&mut g, slot, [5.0, 64.0, 4.5], true));
        g.player(slot).unwrap().pos = [5.0, 64.0, 4.5];

        // 2. Moving through stone wall at x=6 is rejected ("moved wrongly!")
        assert!(!validate_player_move(&mut g, slot, [7.5, 64.0, 4.5], true));
        assert!(g.players[slot].as_ref().unwrap().tp_pending);

        // 3. Moving 15 blocks in a single tick (> sqrt(100)=10) is rejected ("moved too quickly!")
        g.player(slot).unwrap().tp_pending = false;
        g.player(slot).unwrap().pos = [4.5, 64.0, 4.5];
        on_server_teleport(slot, eid, [4.5, 64.0, 4.5]);
        assert!(!validate_player_move(&mut g, slot, [4.5, 64.0, 19.5], true));
        assert!(g.players[slot].as_ref().unwrap().tp_pending);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn anticheat_above_ground_kicks_and_levitation_is_exempt_and_awards_advancement() {
        let (mut g, slot, dir) = make_ac_game("ac_fly_lev");
        let eid = g.players[slot].as_ref().unwrap().eid;
        // 1. Under Levitation: rising 55 blocks awards minecraft:end/levitate and does NOT kick
        g.player(slot).unwrap().pos = [4.5, 75.0, 4.5];
        on_server_teleport(slot, eid, [4.5, 75.0, 4.5]);
        add_effect(&mut g, eid, Effect::new("minecraft:levitation", 200, 0, false, true, true));
        for t in 0..90 {
            g.tick += 1;
            let y = 75.0 + (t as f64) * 0.7;
            assert!(validate_player_move(&mut g, slot, [4.5, y, 4.5], false));
            g.player(slot).unwrap().pos = [4.5, y, 4.5];
            tick_player_anticheat_and_motion(&mut g, slot);
        }
        assert!(g.players[slot].is_some(), "Levitation must be exempt from flight kick");
        let lev_idx = crate::advancements::registry().by_id("minecraft:end/levitate").unwrap();
        assert!(
            g.players[slot].as_ref().unwrap().advancements.is_done(lev_idx),
            "Rising >= 50 blocks under levitation must award minecraft:end/levitate"
        );

        // 2. Without Levitation, hovering in midair > 80 ticks kicks with multiplayer.disconnect.flying
        crate::game::cmd::commands::effect::remove_all(&mut g, eid);
        g.player(slot).unwrap().pos = [4.5, 90.0, 4.5];
        on_server_teleport(slot, eid, [4.5, 90.0, 4.5]);
        for _ in 0..85 {
            g.tick += 1;
            if g.players[slot].is_none() {
                break;
            }
            let _ = validate_player_move(&mut g, slot, [4.5, 90.0, 4.5], false);
            tick_player_anticheat_and_motion(&mut g, slot);
        }
        assert!(
            g.players[slot].is_none() || g.players[slot].as_ref().unwrap().kick.is_some(),
            "Hovering > 80 ticks in Survival with allow-flight=false must disconnect player"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stats_damage_resisted_absorbed_cake_vehicle_and_block_used() {
        let (mut g, slot, dir) = make_ac_game("stats_b4");
        let eid = g.players[slot].as_ref().unwrap().eid;
        // 1. Resistance + Absorption damage stats
        add_effect(&mut g, eid, Effect::new("minecraft:resistance", 200, 0, false, true, true));
        {
            let p = g.player(slot).unwrap();
            p.absorption = 4.0;
            p.health = 20.0;
            p.hurt_cooldown = 0;
        }
        interact::damage(&mut g, slot, 10.0, "cactus");
        let resisted = g.players[slot].as_ref().unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::DAMAGE_RESISTED));
        let absorbed = g.players[slot].as_ref().unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::DAMAGE_ABSORBED));
        assert!(resisted > 0, "DAMAGE_RESISTED must increment when Resistance reduces damage");
        assert!(absorbed > 0, "DAMAGE_ABSORBED must increment when absorption absorbs damage");

        // 2. Cake slice stat
        super::super::eat_block(&mut g, slot, 2, 0.1);
        let cake = g.players[slot].as_ref().unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::EAT_CAKE_SLICE));
        assert_eq!(cake, 1, "EAT_CAKE_SLICE must increment on cake slice");

        // 3. Vehicle travel stat (oak_boat -> BOAT_ONE_CM)
        let boat_ty = rine_data::get().entities.id("oak_boat").unwrap() as u16;
        let beid = entity::spawn_mob(&mut g, boat_ty, [4.5, 64.0, 4.5]);
        award_vehicle_travel_stat(&mut g, slot, beid, 3.5);
        let boat_cm = g.players[slot].as_ref().unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::BOAT_ONE_CM));
        assert_eq!(boat_cm, 350, "BOAT_ONE_CM must record 350 cm for 3.5-block boat ride");

        // 4. Registry `used` stat on block placement
        let stone_item = rine_data::get().items.by_name("stone").unwrap().id;
        {
            let p = g.player(slot).unwrap();
            p.pos = [2.5, 64.0, 4.5];
            p.inv.slots[36] = crate::stack::Stack::new(stone_item, 10);
            p.held = 0;
        }
        interact::use_item_on(&mut g, slot, 0, BlockPos::new(4, 63, 4), 1, (0.5, 1.0, 0.5), 1);
        let used_stone = g.players[slot].as_ref().unwrap().stats.get(crate::stats::StatKey::used(stone_item));
        assert_eq!(used_stone, 1, "placing a block must increment StatKey::used(stone)");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
