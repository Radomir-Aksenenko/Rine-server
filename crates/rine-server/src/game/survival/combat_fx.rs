//! Vanilla 26.3 special combat mechanics:
//! - `MaceItem` smash attack, `Density`, `Wind Burst`, AoE knockback
//! - `Infested` / `Oozing` / `Weaving` / `Wind Charged` player triggers
//! - Warden `SonicBoom` damage, beam particles, sound, and knockback
//! - Elytra `FLY_INTO_WALL` impact and WindCharge impulse fall-damage context

use super::super::entity;
use super::super::interact;
use super::super::track;
use super::super::Game;
use crate::out;
use rine_protocol::BlockPos;
use std::sync::OnceLock;

/// Checks whether entity `eid` currently has an active status effect with `id` (zero-alloc scan).
#[inline]
pub(crate) fn entity_has_effect(g: &Game, eid: i32, id: &str) -> bool {
    g.cs.effect.active_effects(eid).iter().any(|fx| fx.id == id)
}

/// Vanilla `DebugStickItem.handleInteraction`: creative + OP (`op_level >= 2`) block-state inspector/editor.
pub(crate) fn use_debug_stick(
    g: &mut Game,
    slot: usize,
    dim: rine_world::DimensionId,
    pos: BlockPos,
    inv_slot: usize,
    cycle: bool,
) -> bool {
    let Some((gm, op_level, sneaking, mut stack, sid)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
        (p.gamemode, g.op_level_of(&p.name), p.sneaking, p.inv.slots[inv_slot].clone(), p.inv.state_id)
    }) else {
        return false;
    };
    if gm != 1 || op_level < 2 {
        return false;
    }
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let Some(outcome) = crate::item_use::debug_stick_step(&mut stack, st, cycle, sneaking) else {
        return false;
    };
    let msg = match outcome {
        crate::item_use::DebugStickOutcome::Empty { block_name } => {
            rine_protocol::text::Text::tr("item.minecraft.debug_stick.empty", vec![rine_protocol::text::Text::plain(block_name)])
        }
        crate::item_use::DebugStickOutcome::Selected { prop, value } => {
            if let Some(p) = g.player(slot) {
                p.inv.slots[inv_slot] = stack.clone();
                p.send(out::container_slot(0, sid, inv_slot as i16, &stack));
            }
            rine_protocol::text::Text::tr(
                "item.minecraft.debug_stick.select",
                vec![rine_protocol::text::Text::plain(prop), rine_protocol::text::Text::plain(value)],
            )
        }
        crate::item_use::DebugStickOutcome::Updated { new_state, prop, value } => {
            g.dim_world_mut(dim).set_block(pos, new_state);
            let f = out::frame(out::block_update(pos, new_state));
            track::send_near_dim(g, dim, [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5], 64.0, None, &f);
            rine_protocol::text::Text::tr(
                "item.minecraft.debug_stick.update",
                vec![rine_protocol::text::Text::plain(prop), rine_protocol::text::Text::plain(value)],
            )
        }
    };
    if let Some(p) = g.player(slot) {
        p.send(out::system_chat(&msg, true));
    }
    true
}

/// `ServerPlayer.awardKillScore` + `Player.killedEntity` for a mob killed by a player.
pub(crate) fn record_player_mob_kill(g: &mut Game, killer_slot: usize, mob_eid: i32, mob_ty: u16) {
    let Some((kname, keid)) = g.players.get(killer_slot).and_then(|o| o.as_ref()).map(|p| (p.name.clone(), p.eid)) else {
        return;
    };
    let (mob_holder, mob_dim_pos) = g
        .entities
        .get(mob_eid)
        .map(|e| (e.uuid.to_string(), Some((e.dim, e.pos, e.uuid))))
        .unwrap_or_else(|| (String::new(), None));
    g.award_stat(killer_slot, crate::stats::StatKey::killed(mob_ty as u32), 1);
    g.award_custom_stat(killer_slot, crate::stats::custom::MOB_KILLS, 1);
    super::super::cmd::commands::scoreboard::on_player_kill(g, &kname, keid, &mob_holder, Some(mob_eid), false);
    if let Some((mdim, mpos, muuid)) = mob_dim_pos {
        let xp = super::super::entity::ai::mobs::profile(mob_ty).xp_reward;
        super::super::redstone::on_entity_die_near_catalyst(g, mdim, mpos, xp, Some(killer_slot), Some(mob_ty));
        let die_ctx = super::super::blocks::sculk::EventContext {
            source_eid: Some(mob_eid),
            source_uuid: Some(muuid),
            ..Default::default()
        };
        super::super::blocks::sculk::emit_game_event(g, mdim, super::super::blocks::sculk::GameEvent::EntityDie, mpos, die_ctx);
    }
}

/// Vanilla `ServerGamePacketListenerImpl.handleClientCommand(PERFORM_RESPAWN)`.
pub(crate) fn respawn_player(g: &mut Game, slot: usize) {
    let Some((dead, won_game, eid)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.dead, p.won_game, p.eid)) else { return };
    if won_game {
        let (rdim, spawn, spawn_yaw, spawn_pitch) = super::super::sleep::spawn_for_end_exit(g, slot);
        super::super::dimension::change_dimension(g, slot, rdim, spawn, spawn_yaw, spawn_pitch, super::super::dimension::KEEP_ALL_DATA, false, true);
        return;
    }
    if !dead {
        return;
    }
    let (rdim, spawn, spawn_yaw, spawn_pitch) = super::super::sleep::spawn_for(g, slot);
    let max_hp = g.cs.effect.attr_value(eid, super::super::cmd::commands::effect::ATTR_MAX_HEALTH) as f32;
    if let Some(p) = g.player(slot) {
        p.dead = false;
        p.health = max_hp;
        p.absorption = 0.0;
        p.fire_ticks = 0;
        p.ticks_frozen = 0;
        p.swimming = false;
        p.fall_flying = false;
        p.fall_flying_ticks = 0;
        p.spin_attack_ticks = 0;
        p.pose = super::super::player::POSE_STANDING;
        p.food = 20;
        p.saturation = 5.0;
        p.spawn_invulnerable_time = 60;
        p.client_loaded = false;
        p.client_loaded_timeout = 60;
    }
    super::super::dimension::change_dimension(g, slot, rdim, spawn, spawn_yaw, spawn_pitch, 0, false, true);
    if g.plugins.is_some() {
        if let Some(pname) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.name.clone()) {
            super::super::plugins::emit_player_respawn(g.plugins.as_ref(), &pname, rdim, spawn);
        }
    }
    if g.cs.world.hardcore {
        super::super::cmd::commands::gamemode::set_self(g, slot, 3);
    }
}

/// Vanilla `SonicBoom.tick`: particle beam, `entity.warden.sonic_boom` sound, `sonic_boom` damage
/// (bypasses armor, shield, enchantments; respects Resistance; `DamageScaling.ALWAYS`), and
/// knockback (`2.5` horizontal, `0.5` vertical scaled by `1 - knockback_resistance`).
pub(crate) fn damage_from_sonic_boom(
    g: &mut Game,
    slot: usize,
    base_dmg: f32,
    warden_eid: i32,
    warden_pos: [f64; 3],
) -> bool {
    let Some((peid, pdim, peye)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.eid, p.dim, p.eye())) else {
        return false;
    };
    let source = [warden_pos[0], warden_pos[1] + 1.6, warden_pos[2]];
    let delta = [peye[0] - source[0], peye[1] - source[1], peye[2] - source[2]];
    let dist = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
    let norm = if dist > 1e-6 {
        [delta[0] / dist, delta[1] / dist, delta[2] / dist]
    } else {
        [0.0, 0.0, 1.0]
    };
    static SONIC_PARTICLE: OnceLock<Option<u32>> = OnceLock::new();
    if let Some(pid) = *SONIC_PARTICLE.get_or_init(|| {
        rine_data::get().registries.id("minecraft:particle_type", "minecraft:sonic_boom")
    }) {
        let steps = (dist.floor() as i32 + 7).clamp(1, 32);
        for i in 1..steps {
            let fi = i as f64;
            let pt = [source[0] + norm[0] * fi, source[1] + norm[1] * fi, source[2] + norm[2] * fi];
            let f = out::frame(out::level_particles(pid, false, pt, [0.0, 0.0, 0.0], 0.0, 1));
            track::send_near_dim(g, pdim, pt, 32.0, None, &f);
        }
    }
    track::sound_near_dim(g, pdim, "minecraft:entity.warden.sonic_boom", 6, warden_pos, 3.0, 1.0, None);
    let scaled = match super::super::cmd::commands::world::difficulty(g) {
        0 => 0.0,
        1 => (base_dmg * 0.5 + 1.0).min(base_dmg),
        3 => base_dmg * 1.5,
        _ => base_dmg,
    };
    let cause_eid = (warden_eid > 0).then_some(warden_eid);
    if !interact::damage_with_source(g, slot, scaled, "sonic_boom", cause_eid, cause_eid, Some(warden_pos)) {
        return false;
    }
    let kb_res = g
        .cs
        .effect
        .attr_value(peid, super::super::cmd::commands::effect::ATTR_KNOCKBACK_RES)
        .clamp(0.0, 1.0);
    let kv = 0.5 * (1.0 - kb_res);
    let kh = 2.5 * (1.0 - kb_res);
    if let Some(p) = g.player(slot) {
        p.vel[0] += norm[0] * kh;
        p.vel[1] += norm[1] * kv;
        p.vel[2] += norm[2] * kh;
        let m = p.vel;
        p.send(out::entity_motion(peid, m[0], m[1], m[2]));
    }
    true
}

/// Vanilla `InfestedMobEffect.onMobHurt`: 10% chance on non-silverfish damage to spawn 1-2 silverfish.
pub(crate) fn try_trigger_player_infested(
    g: &mut Game,
    eid: i32,
    dim: rine_world::DimensionId,
    pos: [f64; 3],
    height: f64,
    cause_eid: Option<i32>,
) {
    if !entity_has_effect(g, eid, "minecraft:infested") {
        return;
    }
    static SILVERFISH_TY: OnceLock<Option<u16>> = OnceLock::new();
    let Some(sf_ty) = *SILVERFISH_TY.get_or_init(|| {
        rine_data::get().entities.id("silverfish").map(|v| v as u16)
    }) else {
        return;
    };
    if let Some(ce) = cause_eid {
        if g.entities.get(ce).is_some_and(|e| e.ty == sf_ty) {
            return;
        }
    }
    let mut seed = g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (eid as u64);
    let r = entity::rand_f64(seed) as f32;
    seed = seed.wrapping_add(1);
    if r > 0.1 {
        return;
    }
    let count = 1 + (entity::rand_f64(seed) < 0.5) as u8;
    seed = seed.wrapping_add(1);
    for _ in 0..count {
        let spawn_pos = [pos[0], pos[1] + height * 0.5, pos[2]];
        let sid = entity::spawn_mob_in(g, dim, sf_ty, spawn_pos);
        if let Some(si) = g.entities.slot_of(sid) {
            let angle = (entity::rand_f64(seed) * std::f64::consts::PI - std::f64::consts::FRAC_PI_2) as f32;
            seed = seed.wrapping_add(1);
            let yaw = entity::rand_f64(seed) as f32 * 360.0;
            seed = seed.wrapping_add(1);
            let e = &mut g.entities.list[si];
            e.rot[0] = yaw;
            e.vel = [angle.sin() as f64 * 0.3, 0.45, angle.cos() as f64 * 0.3];
        }
        track::sound_near_dim(g, dim, "minecraft:entity.silverfish.hurt", 6, pos, 1.0, 1.0, None);
    }
}

/// Vanilla `OozingMobEffect`, `WeavingMobEffect`, and `WindChargedMobEffect` on player death.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_player_death_effects(
    g: &mut Game,
    victim_eid: i32,
    dim: rine_world::DimensionId,
    pos: [f64; 3],
    height: f64,
    has_oozing: bool,
    has_weaving: bool,
    has_wind_charged: bool,
) {
    if !has_oozing && !has_weaving && !has_wind_charged {
        return;
    }
    let mut seed = g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (victim_eid as u64);

    if has_oozing {
        static SLIME_TY: OnceLock<Option<u16>> = OnceLock::new();
        if let Some(slime_ty) = *SLIME_TY.get_or_init(|| {
            rine_data::get().entities.id("slime").map(|v| v as u16)
        }) {
            let max_cram = g.rules.int("max_entity_cramming");
            let to_spawn = if max_cram < 1 {
                2
            } else {
                let mut nearby = 0i32;
                for e in &g.entities.list {
                    if !e.removed && e.dim == dim && e.ty == slime_ty {
                        if (e.pos[0] - pos[0]).abs() <= 2.5
                            && (e.pos[1] - pos[1]).abs() <= 2.5
                            && (e.pos[2] - pos[2]).abs() <= 2.5
                        {
                            nearby += 1;
                            if nearby >= max_cram {
                                break;
                            }
                        }
                    }
                }
                (max_cram - nearby).clamp(0, 2)
            };
            for _ in 0..to_spawn {
                let sid = entity::spawn_mob_in(g, dim, slime_ty, [pos[0], pos[1] + 0.5, pos[2]]);
                if let Some(si) = g.entities.slot_of(sid) {
                    let yaw = entity::rand_f64(seed) as f32 * 360.0;
                    seed = seed.wrapping_add(1);
                    let e = &mut g.entities.list[si];
                    e.rot[0] = yaw;
                    if let entity::Kind::Mob(m) = &mut e.kind {
                        m.set_slime_size(2);
                    }
                }
            }
        }
    }

    // Vanilla `WeavingMobEffect.onMobRemoved`: players ALWAYS place 2-3 cobwebs on death (ignoring `mobGriefing`).
    if has_weaving {
        let blocks = &rine_data::get().blocks;
        let cobweb_st = blocks.default_state("minecraft:cobweb");
        if cobweb_st != 0 {
            let max_webs = 2 + (entity::rand_f64(seed) < 0.5) as usize;
            seed = seed.wrapping_add(1);
            let ox = pos[0].floor() as i32;
            let oy = pos[1].floor() as i32;
            let oz = pos[2].floor() as i32;
            let mut chosen = [BlockPos::new(0, 0, 0); 3];
            let mut n_chosen = 0usize;
            for _ in 0..15 {
                if n_chosen >= max_webs {
                    break;
                }
                let dx = (entity::rand_f64(seed) * 3.0).floor() as i32 - 1;
                seed = seed.wrapping_add(1);
                let dy = (entity::rand_f64(seed) * 3.0).floor() as i32 - 1;
                seed = seed.wrapping_add(1);
                let dz = (entity::rand_f64(seed) * 3.0).floor() as i32 - 1;
                seed = seed.wrapping_add(1);
                let bp = BlockPos::new(ox + dx, oy + dy, oz + dz);
                if chosen[..n_chosen].contains(&bp) {
                    continue;
                }
                let cur = g.dim_world(dim).get_block(bp.x, bp.y, bp.z);
                let below = g.dim_world(dim).get_block(bp.x, bp.y - 1, bp.z);
                let replaceable = blocks.has(
                    cur,
                    rine_data::blocks::flag::AIR
                        | rine_data::blocks::flag::REPLACEABLE
                        | rine_data::blocks::flag::WATER
                        | rine_data::blocks::flag::LAVA,
                );
                let sturdy_below = blocks.has(below, rine_data::blocks::flag::SOLID)
                    && blocks.has(below, rine_data::blocks::flag::FULL_CUBE);
                if replaceable && sturdy_below {
                    chosen[n_chosen] = bp;
                    n_chosen += 1;
                }
            }
            for &bp in &chosen[..n_chosen] {
                g.dim_world_mut(dim).set_block(bp, cobweb_st);
                let ev = out::frame(out::level_event(3018, bp, 0));
                g.send_chunk_viewers_dim(dim, rine_world::ChunkPos::new(bp.x >> 4, bp.z >> 4), &ev);
            }
        }
    }

    // Vanilla `WindChargedMobEffect.onMobRemoved`: wind burst impulse radius `3.0..5.0`.
    if has_wind_charged {
        let center = [pos[0], pos[1] + height * 0.5, pos[2]];
        let radius = 3.0 + entity::rand_f64(seed) * 2.0;
        for p in g.players.iter_mut().flatten() {
            if p.eid == victim_eid || p.dead || p.gamemode == 3 || p.dim != dim {
                continue;
            }
            let (dx, dy, dz) = (p.pos[0] - center[0], p.pos[1] + 0.5 - center[1], p.pos[2] - center[2]);
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            if dist <= radius {
                let inv = 1.0 / dist.max(0.1);
                let str_k = (1.0 - dist / radius) * 1.22;
                p.vel[0] += dx * inv * str_k;
                p.vel[1] += (dy * inv * str_k).max(0.5);
                p.vel[2] += dz * inv * str_k;
                let (peid, v) = (p.eid, p.vel);
                p.send(out::entity_motion(peid, v[0], v[1], v[2]));
            }
        }
        for e in &mut g.entities.list {
            if e.removed || e.dim != dim || !matches!(e.kind, entity::Kind::Mob(_)) {
                continue;
            }
            let (dx, dy, dz) = (e.pos[0] - center[0], e.pos[1] + 0.5 - center[1], e.pos[2] - center[2]);
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            if dist <= radius {
                let inv = 1.0 / dist.max(0.1);
                let str_k = (1.0 - dist / radius) * 1.22;
                e.vel[0] += dx * inv * str_k;
                e.vel[1] += (dy * inv * str_k).max(0.45);
                e.vel[2] += dz * inv * str_k;
                let (meid, v) = (e.eid, e.vel);
                g.entities.extra.push((meid, out::frame(out::entity_motion(meid, v[0], v[1], v[2]))));
            }
        }
        static GUST_PARTICLE: OnceLock<Option<u32>> = OnceLock::new();
        if let Some(pid) = *GUST_PARTICLE.get_or_init(|| {
            rine_data::get().registries.id("minecraft:particle_type", "minecraft:gust_emitter_large")
        }) {
            let pf = out::frame(out::level_particles(pid, false, center, [0.0; 3], 0.0, 1));
            track::send_near_dim(g, dim, center, 32.0, None, &pf);
        }
        track::sound_near_dim(g, dim, "minecraft:entity.breeze.wind_burst", 7, center, 1.0, 1.0, None);
    }
}

/// Vanilla `MaceItem.hurtEnemy` + `MaceItem.postHurtEnemy` + `Enchantments.WIND_BURST`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_mace_smash(
    g: &mut Game,
    attacker_slot: usize,
    attacker_eid: i32,
    attacker_name: &str,
    dim: rine_world::DimensionId,
    attacker_pos: [f64; 3],
    fall_distance: f64,
    target_eid: i32,
    target_pos: [f64; 3],
    target_on_ground: bool,
    wind_burst_lvl: u8,
) {
    let impact_pos = super::calculate_mace_impact_pos(attacker_slot, attacker_eid, attacker_pos);
    super::set_ignore_fall_damage_from_current_impulse(attacker_slot, attacker_eid, true, impact_pos, false);

    if let Some(a) = g.player(attacker_slot) {
        a.vel[1] = 0.01;
        a.fall_distance = 0.0;
        let v = a.vel;
        a.send(out::entity_motion(attacker_eid, v[0], v[1], v[2]));
    }

    let smash_sound = if target_on_ground {
        if fall_distance > 5.0 {
            "minecraft:item.mace.smash_ground_heavy"
        } else {
            "minecraft:item.mace.smash_ground"
        }
    } else {
        "minecraft:item.mace.smash_air"
    };
    track::sound_near_dim(g, dim, smash_sound, super::SOUND_PLAYERS, attacker_pos, 1.0, 1.0, None);

    // `LevelEvent.PARTICLES_SMASH_ATTACK = 2013` at target's supporting block position.
    let on_pos = BlockPos::new(
        target_pos[0].floor() as i32,
        (target_pos[1] - 0.2).floor() as i32,
        target_pos[2].floor() as i32,
    );
    let ev = out::frame(out::level_event(2013, on_pos, 750));
    g.send_chunk_viewers_dim(dim, rine_world::ChunkPos::new(on_pos.x >> 4, on_pos.z >> 4), &ev);

    // `MaceItem.knockback`: AoE push within 3.5 blocks of `target_pos`.
    let attacker_tid = g.cs.scoreboard.team_id_of_holder(attacker_name);
    let r2 = 3.5_f64 * 3.5_f64;
    let mut push_players: Vec<(usize, [f64; 3])> = Vec::new();
    for (ps, op) in g.players.iter().enumerate() {
        let Some(p) = op.as_ref() else { continue };
        if p.eid == attacker_eid || p.eid == target_eid || p.dead || p.gamemode == 3 || p.dim != dim {
            continue;
        }
        if p.gamemode == 1 && p.flying {
            continue;
        }
        if attacker_tid.is_some() && attacker_tid == g.cs.scoreboard.team_id_of_holder(&p.name) {
            continue;
        }
        let dx = p.pos[0] - target_pos[0];
        let dy = p.pos[1] - target_pos[1];
        let dz = p.pos[2] - target_pos[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        if d2 > r2 {
            continue;
        }
        let dist = d2.sqrt();
        let kb_res = g.cs.effect.attr_value(p.eid, super::super::cmd::commands::effect::ATTR_KNOCKBACK_RES);
        let power = crate::combat_data::mace_knockback_power(fall_distance, dist, kb_res);
        if power > 0.0 {
            let (nx, nz) = if dist > 1e-6 { (dx / dist, dz / dist) } else { (1.0, 0.0) };
            push_players.push((ps, [nx * power, 0.7, nz * power]));
        }
    }
    for (ps, dv) in push_players {
        if let Some(p) = g.player(ps) {
            p.vel[0] += dv[0];
            p.vel[1] += dv[1];
            p.vel[2] += dv[2];
            let (peid, v) = (p.eid, p.vel);
            p.send(out::entity_motion(peid, v[0], v[1], v[2]));
        }
    }
    for e in &mut g.entities.list {
        if e.removed || e.eid == target_eid || e.dim != dim || !matches!(e.kind, entity::Kind::Mob(_)) {
            continue;
        }
        if attacker_tid.is_some() && attacker_tid == g.cs.scoreboard.team_id_of_holder(&e.uuid.to_string()) {
            continue;
        }
        let dx = e.pos[0] - target_pos[0];
        let dy = e.pos[1] - target_pos[1];
        let dz = e.pos[2] - target_pos[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        if d2 > r2 {
            continue;
        }
        let dist = d2.sqrt();
        let kb_res = g.cs.effect.attr_value(e.eid, super::super::cmd::commands::effect::ATTR_KNOCKBACK_RES);
        let power = crate::combat_data::mace_knockback_power(fall_distance, dist, kb_res);
        if power > 0.0 {
            let (nx, nz) = if dist > 1e-6 { (dx / dist, dz / dist) } else { (1.0, 0.0) };
            e.vel[0] += nx * power;
            e.vel[1] += 0.7;
            e.vel[2] += nz * power;
            let (meid, v) = (e.eid, e.vel);
            g.entities.extra.push((meid, out::frame(out::entity_motion(meid, v[0], v[1], v[2]))));
        }
    }

    // `Enchantments.WIND_BURST` (`ExplodeEffect` centered on attacker, radius 3.5, upward launch).
    if wind_burst_lvl > 0 {
        let mult = crate::combat_data::wind_burst_knockback_mult(wind_burst_lvl) as f64;
        if let Some(a) = g.player(attacker_slot) {
            a.vel[1] = (a.vel[1] + 0.58 * mult).max(0.58 * mult);
            let v = a.vel;
            a.send(out::entity_motion(attacker_eid, v[0], v[1], v[2]));
        }
        super::set_ignore_fall_damage_from_current_impulse(attacker_slot, attacker_eid, true, attacker_pos, true);
        static WIND_PARTICLE: OnceLock<Option<u32>> = OnceLock::new();
        if let Some(pid) = *WIND_PARTICLE.get_or_init(|| {
            rine_data::get().registries.id("minecraft:particle_type", "minecraft:gust_emitter_large")
        }) {
            let pf = out::frame(out::level_particles(pid, false, attacker_pos, [0.0; 3], 0.0, 1));
            track::send_near_dim(g, dim, attacker_pos, 32.0, None, &pf);
        }
        track::sound_near_dim(g, dim, "minecraft:entity.wind_charge.wind_burst", 7, attacker_pos, 1.0, 1.0, None);
    }
}

/// Vanilla `Enchantments.THORNS` (`POST_ATTACK` victim->attacker) for a player victim.
pub(crate) fn trigger_player_thorns(g: &mut Game, victim_slot: usize, attacker_eid: i32) {
    if attacker_eid == 0 {
        return;
    }
    let Some((victim_eid, victim_pos, check_slots)) = g.players.get(victim_slot).and_then(|o| o.as_ref()).map(|p| {
        let held = 36 + p.held as usize;
        let slots = [held, 45, 8, 7, 6, 5];
        let lvls = slots.map(|idx| crate::combat_data::stack_enchants(&p.inv.slots[idx]).thorns());
        (p.eid, p.pos, [
            (slots[0], lvls[0]),
            (slots[1], lvls[1]),
            (slots[2], lvls[2]),
            (slots[3], lvls[3]),
            (slots[4], lvls[4]),
            (slots[5], lvls[5]),
        ])
    }) else {
        return;
    };
    if victim_eid == attacker_eid {
        return;
    }
    let mut seed = g.tick ^ (victim_eid as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (attacker_eid as u64);
    let mut total_dmg = 0.0_f32;
    let mut wear_indices = [0usize; 6];
    let mut wear_len = 0usize;
    for (inv_idx, lvl) in check_slots {
        if let Some(tdmg) = crate::combat_data::roll_thorns(lvl, &mut seed) {
            total_dmg += tdmg;
            wear_indices[wear_len] = inv_idx;
            wear_len += 1;
        }
    }
    for &inv_idx in &wear_indices[..wear_len] {
        super::super::durability::wear(g, victim_slot, inv_idx, 2);
    }
    if total_dmg <= 0.0 {
        return;
    }
    if let Some(&att_slot) = g.by_eid.get(&attacker_eid) {
        interact::damage_from_thorns(g, att_slot, total_dmg, victim_eid, victim_pos);
    } else if let Some(midx) = g.entities.slot_of(attacker_eid) {
        let invuln = g.ent_meta.get(&attacker_eid).is_some_and(|m| m.invulnerable);
        let tick_now = g.tick;
        let (res, mdim, m_pos_exact, mut rng_seed, on_fire, slime_sz, mty) = {
            let e = &mut g.entities.list[midx];
            if e.removed {
                return;
            }
            let p = e.pos;
            let dim = e.dim;
            let on_g = e.on_ground;
            let ty = e.ty;
            let mut v = e.vel;
            let entity::Kind::Mob(mob) = &mut e.kind else { return };
            let (on_fire, slime_sz) = (mob.fire_ticks > 0, mob.slime_size);
            let res = entity::ai::hurt_mob(mob, p, &mut v, on_g, invuln, total_dmg, "thorns", Some(victim_slot), Some(victim_pos), tick_now);
            e.vel = v;
            (res, dim, p, mob.rng, on_fire, slime_sz, ty)
        };
        if res.applied && res.took_full {
            interact::broadcast_entity_damage(g, attacker_eid, "thorns", Some(victim_eid));
            g.entities.extra.push((attacker_eid, out::frame(out::entity_motion(attacker_eid, res.knock_vel[0], res.knock_vel[1], res.knock_vel[2]))));
        }
        if res.squirt_ink {
            let is_glow = rine_data::get().entities.list.get(mty as usize).is_some_and(|e| e.name == "glow_squid");
            let snd = if is_glow { "minecraft:entity.glow_squid.squirt" } else { "minecraft:entity.squid.squirt" };
            let pname = if is_glow { "minecraft:glow_squid_ink" } else { "minecraft:squid_ink" };
            track::sound_near_dim(g, mdim, snd, 6, m_pos_exact, 0.4, 1.0, None);
            if let Some(pid) = rine_data::get().registries.id("minecraft:particle_type", pname) {
                let pkt = out::frame(out::level_particles(pid, false, [m_pos_exact[0], m_pos_exact[1] + 0.5, m_pos_exact[2]], [0.35, 0.35, 0.35], 0.1, 30));
                track::send_near_dim(g, mdim, m_pos_exact, 32.0, None, &pkt);
            }
        }
        if res.infested_silverfish > 0 {
            entity::ai::systems::potion_fx::spawn_infested_silverfish(g, mdim, m_pos_exact, res.infested_silverfish, &mut rng_seed);
        }
        if res.died {
            entity::ai::effects::handle_mob_death(g, attacker_eid, mty, m_pos_exact, &mut rng_seed, on_fire, true, slime_sz);
            interact::record_player_mob_kill(g, victim_slot, attacker_eid, mty);
            g.check_kill_advancements(victim_slot, mty);
        }
    }
}

/// Applies Bane of Arthropods Slowness IV (`30..=30+10*lvl` ticks) to an arthropod mob.
pub(crate) fn apply_bane_slowness_mob(g: &mut Game, mob_eid: i32, mob_idx: usize, bane_lvl: u8) {
    if bane_lvl == 0 {
        return;
    }
    let mut seed = g.tick ^ (mob_eid as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let r = ((seed >> 40) as f32) * (1.0 / ((1u32 << 24) as f32));
    let ticks = ((1.5 + r * (0.5 * bane_lvl as f32)) * 20.0).round() as i32;
    if let Some(e) = g.entities.list.get_mut(mob_idx) {
        if let entity::Kind::Mob(mob) = &mut e.kind {
            mob.slowness_ticks = mob.slowness_ticks.max(ticks.clamp(0, u16::MAX as i32) as u16);
        }
    }
    super::super::cmd::commands::effect::add_effect(
        g,
        mob_eid,
        super::super::cmd::commands::effect::Effect::new("minecraft:slowness", ticks, 3, false, true, true),
    );
}

/// Vanilla `LivingEntity.pushEntities` player cramming (`DamageTypes.CRAMMING`, 6.0 damage
/// when `>= max_entity_cramming` pushable entities overlap). Delegates spatial scan to `ai::push`.
pub(crate) fn tick_player_cramming(g: &mut Game) {
    thread_local! {
        static PLAYER_CRAM_HITS: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let max_cramming = g.rules.int("max_entity_cramming");
    if max_cramming <= 0 {
        return;
    }
    let mut n = 0usize;
    PLAYER_CRAM_HITS.with(|buf| {
        let mut hits = buf.borrow_mut();
        entity::ai::push::find_crammed_players(
            &g.entities.list,
            &g.players,
            max_cramming,
            g.tick,
            |slot| {
                g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| {
                    super::core::Probe::at_world(g.dim_world(p.dim), p.dim, p.pos, p.eye()).feet_climbable
                })
            },
            &mut hits,
        );
        n = hits.len();
    });
    for i in 0..n {
        let slot = PLAYER_CRAM_HITS.with(|buf| buf.borrow()[i]);
        interact::damage(g, slot, 6.0, "cramming");
    }
}

/// Vanilla `LivingEntity.handleFallFlyingCollisions`: checks horizontal deceleration against
/// a solid wall while fall-flying and applies `DamageTypes.FLY_INTO_WALL` + fall sound.
pub fn check_elytra_wall_impact(g: &mut Game, slot: usize, prev_horiz: f64, cur_horiz: f64) -> bool {
    let Some((dim, pos, scale, fall_flying, mortal)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
        (p.dim, p.pos, p.scale, p.fall_flying, p.gamemode == 0 || p.gamemode == 2)
    }) else {
        return false;
    };
    if !fall_flying || !mortal || cur_horiz >= prev_horiz {
        return false;
    }
    if !super::has_horizontal_wall_collision(g.dim_world(dim), pos, scale) {
        return false;
    }
    let dmg = super::elytra_wall_damage(prev_horiz, cur_horiz);
    if dmg <= 0.0 {
        return false;
    }
    let sound = if dmg > 4.0 { super::core::BIG_FALL } else { super::core::SMALL_FALL };
    track::sound_near_dim(g, dim, sound, super::SOUND_NEUTRAL, pos, 1.0, 1.0, None);
    interact::damage(g, slot, dmg, "fly_into_wall")
}

// -------------------------------------------------- CombatTracker & combat packets

struct CombatSlot {
    eid: i32,
    tracker: crate::combat_data::CombatTracker,
    last_climbable: Option<crate::combat_data::FallLocation>,
}

thread_local! {
    static COMBAT_TRACKERS: std::cell::RefCell<Vec<Option<CombatSlot>>> = const { std::cell::RefCell::new(Vec::new()) };
    static SPEAR_STABS: std::cell::RefCell<ahash::AHashMap<i32, Vec<(i32, u64)>>> = std::cell::RefCell::new(ahash::AHashMap::new());
}

fn encode_combat_enter() -> bytes::Bytes {
    out::frame(rine_protocol::frame::packet(
        rine_protocol::ids::play::C_PLAYER_COMBAT_ENTER,
        |_| {},
    ))
}

fn encode_combat_end(duration: i32) -> bytes::Bytes {
    out::frame(rine_protocol::frame::packet(
        rine_protocol::ids::play::C_PLAYER_COMBAT_END,
        |b| {
            use rine_protocol::Writer;
            b.w_varint(duration);
        },
    ))
}

/// Updates cached `FallLocation` when the player is on a climbable block (`LivingEntity.onClimbable`).
pub(crate) fn update_player_climbable_location(g: &Game, slot: usize, eid: i32, dim: rine_world::DimensionId, pos: [f64; 3], on_ground: bool) {
    let bx = pos[0].floor() as i32;
    let by = pos[1].floor() as i32;
    let bz = pos[2].floor() as i32;
    let st = g.dim_world(dim).get_block(bx, by, bz);
    let b = &rine_data::get().blocks;
    let name = b.block_of(st).name.as_str();
    let loc = if super::core::climbable(name) {
        Some(crate::combat_data::FallLocation::from_block_name(name))
    } else if on_ground {
        None
    } else {
        return;
    };
    COMBAT_TRACKERS.with(|m| {
        let mut v = m.borrow_mut();
        if loc.is_none() && v.get(slot).and_then(|o| o.as_ref()).is_none() {
            return;
        }
        if v.len() <= slot {
            v.resize_with(slot + 1, || None);
        }
        match v[slot].as_mut() {
            Some(cs) if cs.eid == eid => cs.last_climbable = loc,
            _ if loc.is_some() => {
                v[slot] = Some(CombatSlot {
                    eid,
                    tracker: crate::combat_data::CombatTracker::default(),
                    last_climbable: loc,
                });
            }
            _ => {}
        }
    });
}

fn extract_plain_text(txt: &rine_protocol::text::Text, out: &mut String) {
    match &txt.content {
        rine_protocol::text::Content::Text => out.push_str(&txt.text),
        rine_protocol::text::Content::Translate { key, fallback, .. } => {
            out.push_str(fallback.as_deref().unwrap_or(key));
        }
        _ => {}
    }
    for e in &txt.extra {
        extract_plain_text(e, out);
    }
}

/// Extracts plain display text of a renamed weapon (`DataComponents.CUSTOM_NAME`).
fn renamed_weapon_of(g: &Game, attacker_eid: i32) -> Option<String> {
    let c_name = crate::components::ids().custom_name;
    let stack = if let Some(&si) = g.by_eid.get(&attacker_eid) {
        g.players.get(si).and_then(|o| o.as_ref()).map(|p| p.inv.hotbar(p.held))
    } else {
        None
    }?;
    if stack.is_empty() {
        return None;
    }
    let tag = stack.component_nbt(c_name)?;
    let txt = super::super::cmd::select::text_from_tag(tag);
    let mut plain = String::new();
    extract_plain_text(&txt, &mut plain);
    (!plain.is_empty()).then_some(plain)
}

/// Index of a damage type in the synced `damage_type` registry.
pub(crate) fn damage_type_id(cause: &str) -> i32 {
    let name = match cause {
        "player" => "player_attack",
        "void" => "out_of_world",
        c => c,
    };
    let reg = rine_data::get().registries.synced("minecraft:damage_type");
    reg.id(&format!("minecraft:{name}")).or_else(|| reg.id("minecraft:generic")).unwrap_or(0) as i32
}

pub(crate) fn attacker_display_name(
    players: &[Option<super::super::player::Player>],
    by_eid: &ahash::AHashMap<i32, usize>,
    entities: &super::super::entity::Entities,
    att_eid: i32,
) -> Option<String> {
    if let Some(&si) = by_eid.get(&att_eid) {
        return players.get(si).and_then(|o| o.as_ref()).map(|p| p.name.clone());
    }
    entities.slot_of(att_eid).and_then(|idx| {
        let e = entities.list.get(idx)?;
        let n = e.info().name.strip_prefix("minecraft:").unwrap_or(&e.info().name);
        Some(n.replace('_', " "))
    })
}

/// Vanilla `ServerPlayer.die`: broadcast death message respecting `Team.deathMessageVisibility`.
pub(crate) fn broadcast_death_msg(g: &mut Game, victim_name: &str, msg: &rine_protocol::text::Text) {
    let victim_tid = g.cs.scoreboard.team_id_of_holder(victim_name);
    let vis = g.cs.scoreboard.team_of_holder(victim_name).map_or(0, |t| t.death_msg);
    match vis {
        0 => g.broadcast_msg(msg),
        1 => {}
        2 | 3 => {
            let only_own = vis == 2;
            let mut colored: Option<bytes::Bytes> = None;
            let mut plain: Option<bytes::Bytes> = None;
            for p in g.players.iter_mut().flatten() {
                if !p.accepts_system(false) {
                    continue;
                }
                let same_team = victim_tid.is_some() && g.cs.scoreboard.team_id_of_holder(&p.name) == victim_tid;
                if only_own != same_team {
                    continue;
                }
                let f = if p.info.chat_colors {
                    colored.get_or_insert_with(|| out::frame(out::system_chat(msg, false))).clone()
                } else {
                    plain
                        .get_or_insert_with(|| out::frame(out::system_chat(&super::super::player::strip_chat_colors(msg), false)))
                        .clone()
                };
                p.send_frame(f);
            }
        }
        _ => g.broadcast_msg(msg),
    }
}

/// Records a damage hit in `CombatTracker` and sends `C_PLAYER_COMBAT_ENTER` on combat start.
pub(crate) fn record_player_damage(
    g: &mut Game,
    slot: usize,
    victim_eid: i32,
    dim: rine_world::DimensionId,
    pos: [f64; 3],
    fall_distance: f64,
    alive: bool,
    damage: f32,
    cause: &str,
    cause_eid: Option<i32>,
    attacker_name: Option<String>,
) {
    let now = g.tick;
    let weapon_name = cause_eid.and_then(|ae| renamed_weapon_of(g, ae));
    let in_water = rine_data::get().blocks.has(
        g.dim_world(dim).get_block(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32),
        rine_data::blocks::flag::WATER,
    );
    let ev = COMBAT_TRACKERS.with(|m| {
        let mut v = m.borrow_mut();
        if v.len() <= slot {
            v.resize_with(slot + 1, || None);
        }
        let need_new = v[slot].as_ref().is_none_or(|c| c.eid != victim_eid);
        let cs = if need_new {
            v[slot].insert(CombatSlot {
                eid: victim_eid,
                tracker: crate::combat_data::CombatTracker::default(),
                last_climbable: None,
            })
        } else {
            v[slot].get_or_insert_with(|| CombatSlot {
                eid: victim_eid,
                tracker: crate::combat_data::CombatTracker::default(),
                last_climbable: None,
            })
        };
        let fall_location = cs.last_climbable.or_else(|| in_water.then_some(crate::combat_data::FallLocation::Water));
        cs.tracker.record_damage(
            now,
            alive,
            crate::combat_data::CombatEntry {
                cause: cause.to_string(),
                damage,
                attacker_eid: cause_eid,
                attacker_name,
                weapon_name,
                fall_location,
                fall_distance: fall_distance as f32,
            },
        )
    });
    if ev == crate::combat_data::CombatEvent::Enter {
        if let Some(p) = g.player(slot) {
            p.send_frame(encode_combat_enter());
        }
    }
}

/// Computes the full `CombatTracker.getDeathMessage` and resets combat state (`C_PLAYER_COMBAT_END`).
pub(crate) fn combat_death_message_and_reset(
    g: &mut Game,
    slot: usize,
    victim_eid: i32,
    victim_name: &str,
    fallback_cause: &str,
    fallback_att: Option<&str>,
) -> rine_protocol::text::Text {
    let now = g.tick;
    let (msg, ev) = COMBAT_TRACKERS.with(|m| {
        let mut v = m.borrow_mut();
        if let Some(cs) = v.get_mut(slot).and_then(|o| o.as_mut()).filter(|c| c.eid == victim_eid) {
            let msg = cs.tracker.death_message(victim_name);
            let ev = cs.tracker.reset_combat_state(now);
            cs.last_climbable = None;
            (msg, ev)
        } else {
            (crate::combat_data::death_message(victim_name, fallback_cause, fallback_att), crate::combat_data::CombatEvent::None)
        }
    });
    if let crate::combat_data::CombatEvent::Leave { duration } = ev {
        if let Some(p) = g.player(slot) {
            p.send_frame(encode_combat_end(duration));
        }
    }
    msg
}

/// Per-tick `CombatTracker.recheckStatus`: sends `C_PLAYER_COMBAT_END` when combat times out.
pub(crate) fn tick_combat_trackers(g: &mut Game) {
    let now = g.tick;
    let mut leaves: [(usize, i32); 16] = [(0, 0); 16];
    let mut n_leaves = 0usize;
    COMBAT_TRACKERS.with(|m| {
        let mut v = m.borrow_mut();
        for (slot, entry) in v.iter_mut().enumerate() {
            let Some(cs) = entry.as_mut() else { continue };
            let alive = g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| p.eid == cs.eid && !p.dead);
            if !alive && g.players.get(slot).and_then(|o| o.as_ref()).is_none_or(|p| p.eid != cs.eid) {
                *entry = None;
                continue;
            }
            if !cs.tracker.is_active() {
                continue;
            }
            if let crate::combat_data::CombatEvent::Leave { duration } = cs.tracker.recheck_status(now, alive) {
                if n_leaves < leaves.len() {
                    leaves[n_leaves] = (slot, duration);
                    n_leaves += 1;
                }
            }
        }
    });
    for &(slot, dur) in &leaves[..n_leaves] {
        if let Some(p) = g.player(slot) {
            p.send_frame(encode_combat_end(dur));
        }
    }
}

// -------------------------------------------------- Adventure can_break / can_place_on

/// Vanilla `Player.blockActionRestricted`: Adventure (`gamemode == 2`) allows mining only
/// when the held tool carries a matching `minecraft:can_break` predicate.
pub(crate) fn can_adventure_break(g: &Game, slot: usize, dim: rine_world::DimensionId, pos: BlockPos) -> bool {
    let Some(p) = g.players.get(slot).and_then(|o| o.as_ref()) else {
        return false;
    };
    if p.gamemode != 2 {
        return p.gamemode != 3;
    }
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let b = &rine_data::get().blocks;
    if b.is_air(st) {
        return false;
    }
    let held = p.inv.hotbar(p.held);
    if held.is_empty() {
        return false;
    }
    let name = b.block_of(st).name.as_str();
    held.can_break_block(name, |k| b.get_prop(st, k))
}

/// Vanilla `ItemStack.useOn`: Adventure (`gamemode == 2`) allows placing/using on a block
/// only when the stack carries a matching `minecraft:can_place_on` predicate.
pub(crate) fn can_adventure_place_on(stack: &crate::stack::Stack, clicked_state: u16) -> bool {
    if stack.is_empty() {
        return false;
    }
    let b = &rine_data::get().blocks;
    let name = b.block_of(clicked_state).name.as_str();
    stack.can_place_on_block(name, |k| b.get_prop(clicked_state, k))
}

// -------------------------------------------------- Spear 26.3 (PiercingWeapon + KineticWeapon + Lunge)

#[inline]
pub(crate) fn is_piercing_weapon(stack: &crate::stack::Stack) -> bool {
    use crate::components::item_behavior::ComponentOverride;
    match stack.piercing_weapon() {
        ComponentOverride::Removed => false,
        ComponentOverride::Custom(_) => true,
        ComponentOverride::Default => crate::combat_data::item(stack.item).is_spear(),
    }
}

#[inline]
pub(crate) fn is_kinetic_weapon(stack: &crate::stack::Stack) -> bool {
    use crate::components::item_behavior::ComponentOverride;
    match stack.kinetic_weapon() {
        ComponentOverride::Removed => false,
        ComponentOverride::Custom(_) => true,
        ComponentOverride::Default => crate::combat_data::item(stack.item).is_spear(),
    }
}

fn spear_attack_range(stack: &crate::stack::Stack, creative: bool) -> (f64, f64, f64) {
    use crate::components::item_behavior::ComponentOverride;
    match stack.attack_range() {
        ComponentOverride::Custom(r) => {
            if creative {
                (f64::from(r.min_creative_reach), f64::from(r.max_creative_reach), f64::from(r.hitbox_margin))
            } else {
                (f64::from(r.min_reach), f64::from(r.max_reach), f64::from(r.hitbox_margin))
            }
        }
        _ => {
            if crate::combat_data::item(stack.item).is_spear() {
                (2.0, if creative { 5.0 } else { 4.5 }, 0.125)
            } else {
                (0.0, if creative { 5.0 } else { 3.0 }, 0.3)
            }
        }
    }
}

/// Collects all living targets (players & mobs) intersected along a player's spear ray (`ProjectileUtil.getHitEntitiesAlong`).
fn collect_spear_targets(
    g: &Game,
    attacker_slot: usize,
    attacker_eid: i32,
    attacker_name: &str,
    dim: rine_world::DimensionId,
    eye: [f64; 3],
    dir: [f64; 3],
    min_r: f64,
    max_r: f64,
    margin: f64,
) -> (Vec<usize>, Vec<usize>) {
    let w = g.dim_world(dim);
    let ray_vec = [dir[0] * max_r, dir[1] * max_r, dir[2] * max_r];
    let block_t = super::super::projectile::raycast_block(eye, ray_vec, |x, y, z| w.get_block(x, y, z));
    let eff_max = block_t.map_or(max_r, |t| (t * max_r).min(max_r));
    let seg = [dir[0] * eff_max, dir[1] * eff_max, dir[2] * eff_max];
    let pvp = g.rules.bool("pvp");

    let mut players = Vec::new();
    if pvp {
        for (ps, op) in g.players.iter().enumerate() {
            let Some(p) = op.as_ref() else { continue };
            if ps == attacker_slot || p.dead || p.gamemode == 3 || p.dim != dim {
                continue;
            }
            if !g.cs.scoreboard.can_harm_player(attacker_name, &p.name) {
                continue;
            }
            let hw = p.half_width() + margin;
            let h = p.height();
            let bb = [p.pos[0] - hw, p.pos[1] - margin, p.pos[2] - hw, p.pos[0] + hw, p.pos[1] + h + margin, p.pos[2] + hw];
            if let Some(t) = super::super::projectile::ray_aabb_t(eye, seg, bb) {
                let d = t * eff_max;
                if d + margin >= min_r && d <= eff_max {
                    players.push(ps);
                }
            }
        }
    }

    let mut mobs = Vec::new();
    for (idx, e) in g.entities.list.iter().enumerate() {
        if e.removed || e.eid == attacker_eid || e.dim != dim || !matches!(e.kind, entity::Kind::Mob(_)) {
            continue;
        }
        let (ew, eh) = e.size();
        let hw = ew * 0.5 + margin;
        let bb = [e.pos[0] - hw, e.pos[1] - margin, e.pos[2] - hw, e.pos[0] + hw, e.pos[1] + eh + margin, e.pos[2] + hw];
        if let Some(t) = super::super::projectile::ray_aabb_t(eye, seg, bb) {
            let d = t * eff_max;
            if d + margin >= min_r && d <= eff_max {
                mobs.push(idx);
            }
        }
    }
    (players, mobs)
}

/// Dismounts `target_eid` from its current vehicle (`Entity.stopRiding`), broadcasting `C_SET_PASSENGERS`.
fn dismount_entity(g: &mut Game, target_eid: i32) -> bool {
    let Some((veh_eid, _)) = super::anticheat::ridden_vehicle_of(g, target_eid) else {
        return false;
    };
    let remaining = if let Some(ps) = g.entities.passengers.get_mut(&veh_eid) {
        ps.retain(|&id| id != target_eid);
        let rem = ps.clone();
        if ps.is_empty() {
            g.entities.passengers.remove(&veh_eid);
        }
        rem
    } else {
        return false;
    };
    let pkt = out::frame(super::anticheat::encode_set_passengers(veh_eid, &remaining));
    if let Some(&pslot) = g.by_eid.get(&target_eid) {
        let dim_pos = g.players.get(pslot).and_then(|o| o.as_ref()).map(|p| (p.dim, p.pos));
        if let Some(p) = g.player(pslot) {
            p.out.push(pkt.clone());
        }
        if let Some((dim, pos)) = dim_pos {
            let ctx = super::super::blocks::sculk::EventContext::from_player(g, pslot, None);
            super::super::blocks::sculk::emit_game_event(g, dim, super::super::blocks::sculk::GameEvent::EntityDismount, pos, ctx);
        }
    }
    track::send_to_trackers(g, veh_eid, &pkt);
    true
}

/// Vanilla 26.3 `PiercingWeapon.attack` + `Enchantments.LUNGE`: multi-target jab along look ray with `DamageTypes.SPEAR`.
pub(crate) fn piercing_spear_attack(g: &mut Game, slot: usize, weapon_stack: &crate::stack::Stack) -> bool {
    let Some((aeid, aname, adim, apos, eye, ayaw, apitch, ticks, creative, food, fall_flying, on_water)) =
        g.players.get(slot).and_then(|o| o.as_ref()).and_then(|a| {
            if a.dead || a.gamemode == 3 {
                return None;
            }
            let water = rine_data::get().blocks.has(
                g.dim_world(a.dim).get_block(a.pos[0].floor() as i32, a.pos[1].floor() as i32, a.pos[2].floor() as i32),
                rine_data::blocks::flag::WATER,
            );
            Some((a.eid, a.name.clone(), a.dim, a.pos, a.eye(), a.yaw, a.pitch, a.attack_ticks, a.gamemode == 1, a.food, a.fall_flying, water))
        })
    else {
        return false;
    };
    let (yr, pr) = ((ayaw as f64).to_radians(), (apitch as f64).to_radians());
    let dir = [-yr.sin() * pr.cos(), -pr.sin(), yr.cos() * pr.cos()];
    let (min_r, max_r, margin) = spear_attack_range(weapon_stack, creative);
    let (hit_players, hit_mobs) = collect_spear_targets(g, slot, aeid, &aname, adim, eye, dir, min_r, max_r, margin);

    let base_dmg = g.cs.effect.attr_value(aeid, super::super::cmd::commands::effect::ATTR_ATTACK_DAMAGE) as f32;
    let spd = g.cs.effect.attr_value(aeid, super::super::cmd::commands::effect::ATTR_ATTACK_SPEED) as f32;
    let delay = if spd <= 0.001 { 20.0 } else { 20.0 / spd };
    let scale = ((ticks as f32 + 0.5) / delay).clamp(0.0, 1.0);
    let scaled_base = base_dmg * (0.2 + scale * scale * 0.8);
    let ench = crate::combat_data::stack_enchants(weapon_stack);
    let (deals_kb, dismounts, atk_snd, hit_snd) = match weapon_stack.piercing_weapon() {
        crate::components::item_behavior::ComponentOverride::Custom(pw) => (
            pw.deals_knockback,
            pw.dismounts,
            pw.sound.unwrap_or_else(|| "minecraft:item.spear.attack".to_string()),
            pw.hit_sound.unwrap_or_else(|| "minecraft:item.spear.hit".to_string()),
        ),
        _ => {
            let wood = crate::combat_data::spear_defaults(weapon_stack.item).is_some_and(|d| d.is_wood);
            (
                true,
                false,
                if wood { "minecraft:item.spear_wood.attack" } else { "minecraft:item.spear.attack" }.to_string(),
                if wood { "minecraft:item.spear_wood.hit" } else { "minecraft:item.spear.hit" }.to_string(),
            )
        }
    };

    if let Some(a) = g.player(slot) {
        a.attack_ticks = 0;
    }

    let mut hit_count = 0i32;
    let (kx, kz) = (yr.sin(), -yr.cos());
    for ps in hit_players {
        let Some(teid) = g.players.get(ps).and_then(|o| o.as_ref()).map(|p| p.eid) else { continue };
        let dmg = scaled_base + scale * crate::combat_data::melee_enchant_bonus(ench, 0);
        let dealt = interact::damage_with_source(g, ps, dmg, "spear", Some(aeid), Some(aeid), Some(apos));
        let dismounted = dismounts && dismount_entity(g, teid);
        if dealt || dismounted {
            hit_count += 1;
        }
        if dealt {
            if deals_kb {
                if let Some(v) = g.players[ps].as_mut() {
                    let kb_res = g.cs.effect.attr_value(v.eid, super::super::cmd::commands::effect::ATTR_KNOCKBACK_RES);
                    let power = (0.4 + 0.5 * ench.knockback() as f64) * (1.0 - kb_res).max(0.0);
                    if power > 0.0 {
                        interact::knock(v, power, kx, kz);
                        let (veid, m) = (v.eid, v.vel);
                        v.send(out::entity_motion(veid, m[0], m[1], m[2]));
                    }
                }
            }
            if ench.fire_aspect() > 0 {
                interact::ignite_player_from_attack(g, ps, ench.fire_aspect());
            }
        }
    }

    let tick_now = g.tick;
    for idx in hit_mobs {
        let (mid, mty, on_g) = {
            let e = &g.entities.list[idx];
            if e.removed { continue; }
            (e.eid, e.ty, e.on_ground)
        };
        let vuln = crate::combat_data::entity_vuln(mty);
        let dmg = scaled_base + scale * crate::combat_data::melee_enchant_bonus(ench, vuln);
        let invuln = g.ent_meta.get(&mid).is_some_and(|m| m.invulnerable);
        let (res, mpos, mut rng_seed, on_fire, slime_sz) = {
            let e = &mut g.entities.list[idx];
            let p = e.pos;
            let mut v = e.vel;
            let entity::Kind::Mob(mob) = &mut e.kind else { continue };
            let (on_fire, slime_sz) = (mob.fire_ticks > 0, mob.slime_size);
            let res = entity::ai::hurt_mob_with_breach(mob, p, &mut v, on_g, invuln, dmg, "spear", Some(slot), Some(apos), tick_now, ench.breach());
            if res.applied {
                if deals_kb {
                    entity::ai::knock_mob_dir(mob, &mut v, on_g, 0.4 + 0.5 * ench.knockback() as f64, kx, kz);
                }
                if ench.fire_aspect() > 0 {
                    let mult = entity::ai::equip::burning_time_mult(mob.equip.as_deref());
                    let ft = (80.0 * ench.fire_aspect() as f32 * mult).ceil().clamp(0.0, i16::MAX as f32) as i16;
                    mob.fire_ticks = mob.fire_ticks.max(ft);
                }
            }
            e.vel = v;
            (res, p, mob.rng, on_fire, slime_sz)
        };
        let dismounted = dismounts && dismount_entity(g, mid);
        if !res.applied && !dismounted { continue; }
        hit_count += 1;
        if res.applied && res.took_full {
            interact::broadcast_entity_damage(g, mid, "spear", Some(aeid));
            let v = g.entities.list[idx].vel;
            g.entities.extra.push((mid, out::frame(out::entity_motion(mid, v[0], v[1], v[2]))));
        }
        if res.applied && res.died {
            entity::ai::effects::handle_mob_death_with_looting(g, mid, mty, mpos, &mut rng_seed, on_fire, true, slime_sz, ench.looting() as i32);
            interact::record_player_mob_kill(g, slot, mid, mty);
            g.check_kill_advancements(slot, mty);
        }
    }

    if hit_count > 0 {
        track::sound_near_dim(g, adim, &hit_snd, super::SOUND_PLAYERS, apos, 1.0, 1.0, None);
        super::super::durability::on_attack(g, slot);
        super::exhaust(g, slot, super::EXHAUSTION_ATTACK);
        g.check_spear_mobs_advancements(slot, hit_count);
    }
    track::sound_near_dim(g, adim, &atk_snd, super::SOUND_PLAYERS, apos, 1.0, 1.0, None);

    // Vanilla `Enchantments.LUNGE`: forward impulse `0.458 * lvl` when not riding/gliding/in-water & food > 6 (or creative).
    let lunge = ench.lunge();
    if lunge > 0 && !fall_flying && !on_water && (creative || food > 6) {
        let imp = 0.458 * f64::from(lunge);
        if let Some(a) = g.player(slot) {
            a.vel[0] += -yr.sin() * imp;
            a.vel[2] += yr.cos() * imp;
            let v = a.vel;
            a.send(out::entity_motion(aeid, v[0], v[1], v[2]));
        }
        if !creative {
            super::exhaust(g, slot, 4.0 * f32::from(lunge));
        }
        let lsnd = match lunge.clamp(1, 3) {
            1 => "minecraft:item.spear.lunge_1",
            2 => "minecraft:item.spear.lunge_2",
            _ => "minecraft:item.spear.lunge_3",
        };
        track::sound_near_dim(g, adim, lsnd, super::SOUND_PLAYERS, apos, 1.0, 1.0, None);
    }
    true
}

/// Clears per-charge stabbed entity history when a player stops charging a spear.
pub(crate) fn reset_spear_charge(eid: i32) {
    SPEAR_STABS.with(|m| {
        m.borrow_mut().remove(&eid);
    });
}

/// Vanilla 26.3 `KineticWeapon.damageEntities`: continuous spear charge hitting targets based on relative velocity.
pub(crate) fn tick_kinetic_spear(g: &mut Game, slot: usize, inv_slot: usize, elapsed_ticks: u64) {
    let Some((aeid, aname, adim, apos, eye, ayaw, apitch, avel, creative, stack)) =
        g.players.get(slot).and_then(|o| o.as_ref()).and_then(|a| {
            if a.dead || a.gamemode == 3 { return None; }
            Some((a.eid, a.name.clone(), a.dim, a.pos, a.eye(), a.yaw, a.pitch, a.vel, a.gamemode == 1, a.inv.slots[inv_slot].clone()))
        })
    else {
        return;
    };
    let now = g.tick;
    let (delay, cd, dmg_mult, dismount_cond, dmg_cond, kb_cond, hit_snd) = match stack.kinetic_weapon() {
        crate::components::item_behavior::ComponentOverride::Removed => return,
        crate::components::item_behavior::ComponentOverride::Custom(kw) => (
            kw.delay_ticks,
            kw.contact_cooldown_ticks.max(1) as u64,
            kw.damage_multiplier,
            kw.dismount_conditions,
            kw.damage_conditions,
            kw.knockback_conditions,
            kw.hit_sound.unwrap_or_else(|| "minecraft:item.spear.hit".to_string()),
        ),
        crate::components::item_behavior::ComponentOverride::Default => {
            let Some(def) = crate::combat_data::spear_defaults(stack.item) else { return };
            (
                def.delay_ticks,
                def.contact_cooldown_ticks as u64,
                def.damage_multiplier,
                Some(crate::components::specs::KineticConditionSpec {
                    max_duration_ticks: def.dismount_max_ticks,
                    min_speed: def.dismount_min_speed,
                    min_relative_speed: 0.0,
                }),
                Some(crate::components::specs::KineticConditionSpec {
                    max_duration_ticks: def.damage_max_ticks,
                    min_speed: 0.0,
                    min_relative_speed: def.damage_min_rel_speed,
                }),
                Some(crate::components::specs::KineticConditionSpec {
                    max_duration_ticks: def.knockback_max_ticks,
                    min_speed: def.knockback_min_speed,
                    min_relative_speed: 0.0,
                }),
                if def.is_wood { "minecraft:item.spear_wood.hit" } else { "minecraft:item.spear.hit" }.to_string(),
            )
        }
    };
    if (elapsed_ticks as i32) < delay {
        return;
    }
    let ticks_used = (elapsed_ticks as i32) - delay;
    let (yr, pr) = ((ayaw as f64).to_radians(), (apitch as f64).to_radians());
    let dir = [-yr.sin() * pr.cos(), -pr.sin(), yr.cos() * pr.cos()];
    // Vanilla `KineticWeapon.getMotion`: `knownSpeed * 20.0` (blocks/sec)
    let att_speed = (avel[0] * dir[0] + avel[1] * dir[1] + avel[2] * dir[2]) * 20.0;
    let (min_r, max_r, margin) = spear_attack_range(&stack, creative);
    let (hit_players, hit_mobs) = collect_spear_targets(g, slot, aeid, &aname, adim, eye, dir, min_r, max_r, margin);
    // Vanilla `KineticWeapon.java:110,134`: uses unmodified `getAttributeBaseValue(Attributes.ATTACK_DAMAGE)`.
    let base_dmg = g.cs.effect.attr_base_value(aeid, super::super::cmd::commands::effect::ATTR_ATTACK_DAMAGE) as f32;
    let ench = crate::combat_data::stack_enchants(&stack);
    let mut affected = false;

    for ps in hit_players {
        let Some((teid, tvel)) = g.players.get(ps).and_then(|o| o.as_ref()).map(|p| (p.eid, p.vel)) else { continue };
        let recently = SPEAR_STABS.with(|m| {
            m.borrow().get(&aeid).is_some_and(|v| v.iter().any(|&(e, ts)| e == teid && now.saturating_sub(ts) < cd))
        });
        if recently { continue; }
        let tgt_speed = (tvel[0] * dir[0] + tvel[1] * dir[1] + tvel[2] * dir[2]) * 20.0;
        let rel_speed = (att_speed - tgt_speed).max(0.0);
        let deals_dismount = dismount_cond.is_some_and(|c| c.test(ticks_used, att_speed, rel_speed, 1.0));
        let deals_dmg = dmg_cond.is_some_and(|c| c.test(ticks_used, att_speed, rel_speed, 1.0));
        let deals_kb = kb_cond.is_some_and(|c| c.test(ticks_used, att_speed, rel_speed, 1.0));
        if !deals_dismount && !deals_dmg && !deals_kb { continue; }
        SPEAR_STABS.with(|m| m.borrow_mut().entry(aeid).or_default().push((teid, now)));
        let dmg = if deals_dmg { crate::combat_data::spear_kinetic_damage(base_dmg, rel_speed, dmg_mult) + crate::combat_data::melee_enchant_bonus(ench, 0) } else { 0.0 };
        if deals_dmg && interact::damage_with_source(g, ps, dmg, "spear", Some(aeid), Some(aeid), Some(apos)) {
            affected = true;
        }
        if deals_kb {
            if let Some(p) = g.player(ps) {
                interact::knock(p, 0.5, yr.sin(), -yr.cos());
                let (peid, m) = (p.eid, p.vel);
                p.send(out::entity_motion(peid, m[0], m[1], m[2]));
            }
            affected = true;
        }
        if deals_dismount && dismount_entity(g, teid) {
            affected = true;
        }
    }

    for idx in hit_mobs {
        let (mid, mty, on_g, mvel) = {
            let e = &g.entities.list[idx];
            if e.removed { continue; }
            (e.eid, e.ty, e.on_ground, e.vel)
        };
        let recently = SPEAR_STABS.with(|m| {
            m.borrow().get(&aeid).is_some_and(|v| v.iter().any(|&(e, ts)| e == mid && now.saturating_sub(ts) < cd))
        });
        if recently { continue; }
        let tgt_speed = (mvel[0] * dir[0] + mvel[1] * dir[1] + mvel[2] * dir[2]) * 20.0;
        let rel_speed = (att_speed - tgt_speed).max(0.0);
        let deals_dismount = dismount_cond.is_some_and(|c| c.test(ticks_used, att_speed, rel_speed, 1.0));
        let deals_dmg = dmg_cond.is_some_and(|c| c.test(ticks_used, att_speed, rel_speed, 1.0));
        let deals_kb = kb_cond.is_some_and(|c| c.test(ticks_used, att_speed, rel_speed, 1.0));
        if !deals_dismount && !deals_dmg && !deals_kb { continue; }
        SPEAR_STABS.with(|m| m.borrow_mut().entry(aeid).or_default().push((mid, now)));
        let vuln = crate::combat_data::entity_vuln(mty);
        let dmg = if deals_dmg { crate::combat_data::spear_kinetic_damage(base_dmg, rel_speed, dmg_mult) + crate::combat_data::melee_enchant_bonus(ench, vuln) } else { 0.0 };
        let invuln = g.ent_meta.get(&mid).is_some_and(|m| m.invulnerable);
        let (res, mpos, mut rng_seed, on_fire, slime_sz) = {
            let e = &mut g.entities.list[idx];
            let p = e.pos;
            let mut v = e.vel;
            let entity::Kind::Mob(mob) = &mut e.kind else { continue };
            let (on_fire, slime_sz) = (mob.fire_ticks > 0, mob.slime_size);
            let res = if deals_dmg {
                entity::ai::hurt_mob_with_breach(mob, p, &mut v, on_g, invuln, dmg, "spear", Some(slot), Some(apos), now, ench.breach())
            } else {
                entity::ai::HurtMobResult { applied: false, took_full: false, died: false, squirt_ink: false, infested_silverfish: 0, wake_silverfish: false, knock_vel: v }
            };
            if deals_kb {
                entity::ai::knock_mob_dir(mob, &mut v, on_g, 0.5, yr.sin(), -yr.cos());
            }
            e.vel = v;
            (res, p, mob.rng, on_fire, slime_sz)
        };
        let dismounted = deals_dismount && dismount_entity(g, mid);
        if !res.applied && !deals_kb && !dismounted { continue; }
        affected = true;
        if res.applied && res.took_full {
            interact::broadcast_entity_damage(g, mid, "spear", Some(aeid));
            let v = g.entities.list[idx].vel;
            g.entities.extra.push((mid, out::frame(out::entity_motion(mid, v[0], v[1], v[2]))));
        }
        if res.applied && res.died {
            entity::ai::effects::handle_mob_death_with_looting(g, mid, mty, mpos, &mut rng_seed, on_fire, true, slime_sz, ench.looting() as i32);
            interact::record_player_mob_kill(g, slot, mid, mty);
            g.check_kill_advancements(slot, mty);
        }
    }

    if affected {
        // `EntityEvent.KINETIC_HIT = 2`
        let ev = out::frame(out::entity_event(aeid, 2));
        if let Some(p) = g.player(slot) {
            p.send_frame(ev.clone());
        }
        track::send_to_trackers(g, aeid, &ev);
        track::sound_near_dim(g, adim, &hit_snd, super::SOUND_PLAYERS, apos, 1.0, 1.0, None);
        super::super::durability::wear(g, slot, inv_slot, 1);
        let stabbed_total = SPEAR_STABS.with(|m| {
            let map = m.borrow();
            let Some(list) = map.get(&aeid) else { return 0 };
            let mut uniq: Vec<i32> = list.iter().map(|&(e, _)| e).collect();
            uniq.sort_unstable();
            uniq.dedup();
            uniq.len() as i32
        });
        g.check_spear_mobs_advancements(slot, stabbed_total);
    }
}

#[cfg(test)]
mod batch1_tests {
    use super::*;
    use crate::config::Config;
    use crate::game::cmd::commands::effect::{add_effect, Effect};
    use crate::net::{offline_uuid, ClientInfo, NewPlayer, Out, Shared};
    use crate::stack::Stack;
    use rine_protocol::nbt::Tag;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::Arc;

    fn make_batch_game(tag: &str) -> (Game, usize, usize, std::path::PathBuf) {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-b1-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let config = Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            vanilla_vegetation: false,
            generate_structures: false,
            view_distance: 2,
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
                    super::super::super::world::ChunkSlot {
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
        let mut _keep_channels = Vec::new();
        for name in ["alice", "bob"] {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
            let (in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
            _keep_channels.push((rx, in_tx));
            let _ = shared.new_players.send(NewPlayer {
                uuid: offline_uuid(name),
                name: name.to_string(),
                properties: Vec::new(),
                info: ClientInfo { view_distance: 2, ..Default::default() },
                addr: "127.0.0.1:1".parse().unwrap(),
                inbound: in_rx,
                outbound: tx,
                alive: Arc::new(AtomicBool::new(true)),
                backlog: Arc::new(AtomicUsize::new(0)),
                saved: None,
            });
        }
        g.do_tick();
        for p in g.players.iter_mut().flatten() {
            p.client_loaded = true;
            p.client_loaded_timeout = 0;
            p.spawn_invulnerable_time = 0;
            p.pos = [4.5, 64.0, 4.5];
            p.on_ground = true;
        }
        let mut slots = g.players.iter().flatten().map(|p| p.slot);
        let s0 = slots.next().unwrap();
        let s1 = slots.next().unwrap();
        (g, s0, s1, dir)
    }

    fn enchanted_stack(item_name: &str, enchants: &[(&str, i32)]) -> Stack {
        let id = rine_data::get().items.by_name(item_name).unwrap().id;
        let mut st = Stack::new(id, 1);
        let mut levels = Vec::new();
        for &(k, v) in enchants {
            levels.push((k.to_string(), Tag::Int(v)));
        }
        st.set_component_nbt(crate::components::ids().enchantments, Tag::Compound(levels));
        st
    }

    #[test]
    fn mace_smash_density_wind_burst_aoe_and_overoverkill() {
        let (mut g, s0, s1, dir) = make_batch_game("mace");
        let cow_ty = rine_data::get().entities.id("cow").unwrap() as u16;
        let iron_golem_ty = rine_data::get().entities.id("iron_golem").unwrap() as u16;

        let golem_eid = entity::spawn_mob(&mut g, iron_golem_ty, [4.5, 64.0, 6.0]);
        let cow_eid = entity::spawn_mob(&mut g, cow_ty, [6.0, 64.0, 6.0]);
        if let Some(gi) = g.entities.slot_of(golem_eid) {
            g.entities.list[gi].on_ground = true;
        }

        g.player(s1).unwrap().pos = [20.5, 64.0, 20.5];
        let mace = enchanted_stack("mace", &[("minecraft:density", 5), ("minecraft:wind_burst", 2)]);
        {
            let p = g.player(s0).unwrap();
            p.held = 0;
            p.inv.slots[36] = mace;
            p.pos = [4.5, 66.0, 5.0];
            p.on_ground = false;
            p.fall_distance = 25.0;
            p.attack_ticks = 40;
        }
        track::equipment_changed(&mut g, s0);
        interact::attack(&mut g, s0, golem_eid);

        let golem_dead = g.entities.get(golem_eid).is_none_or(|e| match &e.kind {
            entity::Kind::Mob(m) => m.dead || m.health <= 0.0,
            _ => true,
        });
        assert!(golem_dead, "mace smash from 25 blocks with Density V must kill 100 HP iron golem");

        let cow_vel = g.entities.get(cow_eid).unwrap().vel;
        assert!(cow_vel[0] > 0.1 && cow_vel[1] > 0.5, "bystander cow must get mace AoE knockback, got {cow_vel:?}");

        let alice = g.players[s0].as_ref().unwrap();
        assert_eq!(alice.fall_distance, 0.0);
        assert!(alice.vel[1] > 0.9, "Wind Burst II must launch attacker upward, got vy={}", alice.vel[1]);

        let adv_idx = crate::advancements::registry()
            .by_id("minecraft:adventure/overoverkill")
            .expect("overoverkill in registry");
        assert!(alice.advancements.is_done(adv_idx), "overoverkill advancement must unlock on >=100 mace smash");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wind_charge_impulse_resets_fall_damage_at_same_height() {
        let (mut g, s0, _s1, dir) = make_batch_game("wind_fall");
        let eid = g.players[s0].as_ref().unwrap().eid;
        {
            let p = g.player(s0).unwrap();
            p.pos = [4.5, 64.0, 4.5];
            p.health = 20.0;
            p.hurt_cooldown = 0;
            p.on_ground = false;
        }
        super::super::on_wind_charge_knock(&mut g, s0, [4.5, 64.0, 4.5]);
        assert!(super::super::current_impulse_impact_pos(s0, eid).is_some());
        g.player(s0).unwrap().fall_distance = 10.0;
        super::super::check_fall(&mut g, s0, -1.0, true);
        assert!(
            (g.players[s0].as_ref().unwrap().health - 20.0).abs() < 1e-4,
            "landing at same Y after wind charge must deal 0 fall damage"
        );
        assert!(super::super::current_impulse_impact_pos(s0, eid).is_none());

        super::super::on_wind_charge_knock(&mut g, s0, [4.5, 64.0, 4.5]);
        {
            let p = g.player(s0).unwrap();
            p.pos = [4.5, 58.0, 4.5];
            p.fall_distance = 15.0;
            p.hurt_cooldown = 0;
        }
        super::super::check_fall(&mut g, s0, -1.0, true);
        assert!(
            (g.players[s0].as_ref().unwrap().health - 17.0).abs() < 1e-4,
            "landing 6 blocks below wind charge impact should take 3 dmg (hp=17), got {}",
            g.players[s0].as_ref().unwrap().health
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn elytra_fly_into_wall_and_scale_hitbox() {
        let (mut g, s0, _s1, dir) = make_batch_game("elytra_scale");
        let stone = rine_data::get().blocks.default_state("stone");
        for y in 64..67 {
            g.world.set_block(BlockPos::new(5, y, 4), stone);
        }
        {
            let p = g.player(s0).unwrap();
            p.pos = [4.68, 64.0, 4.5];
            p.fall_flying = true;
            p.on_ground = false;
            p.health = 20.0;
            p.hurt_cooldown = 0;
        }
        assert!(check_elytra_wall_impact(&mut g, s0, 1.5, 0.2));
        assert!(
            (g.players[s0].as_ref().unwrap().health - 10.0).abs() < 1e-4,
            "expected 10.0 fly_into_wall damage, got hp={}",
            g.players[s0].as_ref().unwrap().health
        );

        g.world.set_block(BlockPos::new(2, 65, 2), stone);
        assert!(!super::super::can_player_fit_scaled(&g.world, [2.5, 64.0, 2.5], super::super::super::player::POSE_STANDING, 1.0));
        assert!(super::super::can_player_fit_scaled(&g.world, [2.5, 64.0, 2.5], super::super::super::player::POSE_STANDING, 0.5));
        let eye_small = [2.5, 64.0 + super::super::super::player::scaled_pose_eye_height(super::super::super::player::POSE_STANDING, 0.5), 2.5];
        assert!(!super::super::is_in_wall_scaled(&g.world, eye_small, 0.5));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn trial_effects_on_player_hurt_and_death() {
        let (mut g, s0, s1, dir) = make_batch_game("trial_fx");
        let eid0 = g.players[s0].as_ref().unwrap().eid;
        let slime_ty = rine_data::get().entities.id("slime").unwrap() as u16;
        let sf_ty = rine_data::get().entities.id("silverfish").unwrap() as u16;

        add_effect(&mut g, eid0, Effect::new("minecraft:infested", 400, 0, false, true, true));
        for _ in 0..80 {
            g.tick += 1;
            {
                let p = g.player(s0).unwrap();
                p.health = 20.0;
                p.hurt_cooldown = 0;
            }
            interact::damage(&mut g, s0, 1.0, "cactus");
            if g.entities.list.iter().any(|e| !e.removed && e.ty == sf_ty) {
                break;
            }
        }
        assert!(
            g.entities.list.iter().any(|e| !e.removed && e.ty == sf_ty),
            "Infested player must spawn silverfish when hurt"
        );

        let mg_idx = super::super::super::cmd::rules::GameRules::index("mob_griefing").unwrap();
        g.rules.set(mg_idx, super::super::super::cmd::rules::Value::Bool(false));
        g.player(s0).unwrap().pos = [8.5, 64.0, 8.5];
        g.player(s1).unwrap().pos = [9.5, 64.0, 8.5];
        g.player(s1).unwrap().vel = [0.0; 3];
        add_effect(&mut g, eid0, Effect::new("minecraft:oozing", 400, 0, false, true, true));
        add_effect(&mut g, eid0, Effect::new("minecraft:weaving", 400, 0, false, true, true));
        add_effect(&mut g, eid0, Effect::new("minecraft:wind_charged", 400, 0, false, true, true));
        g.player(s0).unwrap().hurt_cooldown = 0;
        interact::damage(&mut g, s0, 100.0, "magic");
        assert!(g.players[s0].as_ref().unwrap().dead);

        let spawned_slimes = g.entities.list.iter().filter(|e| !e.removed && e.ty == slime_ty).count();
        assert_eq!(spawned_slimes, 2, "Oozing player death must spawn 2 size-2 slimes");

        let cobweb_st = rine_data::get().blocks.default_state("minecraft:cobweb");
        let mut cobwebs = 0;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if g.world.get_block(8 + dx, 64 + dy, 8 + dz) == cobweb_st {
                        cobwebs += 1;
                    }
                }
            }
        }
        assert!(cobwebs >= 2, "Weaving player death must place 2-3 cobwebs even with mob_griefing=false, got {cobwebs}");

        let bob_vel = g.players[s1].as_ref().unwrap().vel;
        assert!(bob_vel[1] > 0.3, "Wind Charged player death must knock back nearby players, got {bob_vel:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn warden_sonic_boom_bypasses_armor_enchants_shield_respects_resistance() {
        let (mut g, s0, _s1, dir) = make_batch_game("sonic");
        g.cs.world.difficulty = Some(2); // Normal: Sonic Boom deals unscaled 10.0 (Easy scales to 6.0)
        let eid0 = g.players[s0].as_ref().unwrap().eid;
        let shield_id = rine_data::get().items.by_name("shield").unwrap().id;
        {
            let p = g.player(s0).unwrap();
            p.inv.slots[5] = enchanted_stack("netherite_helmet", &[("minecraft:protection", 4)]);
            p.inv.slots[6] = enchanted_stack("netherite_chestplate", &[("minecraft:protection", 4)]);
            p.inv.slots[7] = enchanted_stack("netherite_leggings", &[("minecraft:protection", 4)]);
            p.inv.slots[8] = enchanted_stack("netherite_boots", &[("minecraft:protection", 4)]);
            p.inv.slots[45] = Stack::new(shield_id, 1);
            p.pos = [4.5, 64.0, 4.5];
            p.yaw = 0.0;
            p.health = 20.0;
            p.hurt_cooldown = 0;
        }
        track::equipment_changed(&mut g, s0);
        super::super::use_item(&mut g, s0, 1, 1);
        g.tick += 6;

        assert!(damage_from_sonic_boom(&mut g, s0, 10.0, 9999, [4.5, 64.0, 10.5]));
        assert!(
            (g.players[s0].as_ref().unwrap().health - 10.0).abs() < 1e-4,
            "Sonic Boom must bypass netherite+Prot4+shield and deal exact 10.0 dmg, got hp={}",
            g.players[s0].as_ref().unwrap().health
        );

        g.player(s0).unwrap().hurt_cooldown = 0;
        add_effect(&mut g, eid0, Effect::new("minecraft:resistance", 200, 1, false, true, true));
        assert!(damage_from_sonic_boom(&mut g, s0, 10.0, 9999, [4.5, 64.0, 10.5]));
        assert!(
            (g.players[s0].as_ref().unwrap().health - 4.0).abs() < 1e-4,
            "Sonic Boom must respect Resistance II (6.0 dmg -> hp=4.0), got hp={}",
            g.players[s0].as_ref().unwrap().health
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn combat_tracker_live_enter_end_and_assisted_fall() {
        let (mut g, s0, s1, dir) = make_batch_game("combat_tracker");
        let eid0 = g.players[s0].as_ref().unwrap().eid;
        let eid1 = g.players[s1].as_ref().unwrap().eid;
        let ladder = rine_data::get().blocks.default_state("ladder");
        g.world.set_block(BlockPos::new(4, 64, 4), ladder);

        let mut sword = enchanted_stack("diamond_sword", &[]);
        sword.set_component_nbt(crate::components::ids().custom_name, Tag::String("Excalibur".into()));
        {
            let p1 = g.player(s1).unwrap();
            p1.inv.slots[36] = sword;
            p1.held = 0;
            p1.pos = [4.5, 64.0, 5.5];
            p1.attack_ticks = 40;
        }
        {
            let p0 = g.player(s0).unwrap();
            p0.pos = [4.5, 64.0, 4.5];
            p0.health = 20.0;
            p0.hurt_cooldown = 0;
            p0.out.clear();
        }
        update_player_climbable_location(&g, s0, eid0, rine_world::DimensionId::Overworld, [4.5, 64.0, 4.5], false);
        interact::attack(&mut g, s1, eid0);

        let saw_enter = g.players[s0]
            .as_ref()
            .unwrap()
            .out
            .iter()
            .any(|f| frame_packet_id(f) == Some(rine_protocol::ids::play::C_PLAYER_COMBAT_ENTER));
        assert!(saw_enter, "first hit must emit C_PLAYER_COMBAT_ENTER");

        // Now victim dies from fall -> death message uses death.fell.assist.item with Excalibur.
        g.tick += 20;
        {
            let p0 = g.player(s0).unwrap();
            p0.hurt_cooldown = 0;
            p0.fall_distance = 10.0;
            p0.out.clear();
        }
        interact::damage(&mut g, s0, 25.0, "fall");
        assert!(g.players[s0].as_ref().unwrap().dead);
        let saw_kill = g.players[s0]
            .as_ref()
            .unwrap()
            .out
            .iter()
            .any(|f| frame_packet_id(f) == Some(rine_protocol::ids::play::C_PLAYER_COMBAT_KILL));
        assert!(saw_kill, "death must emit C_PLAYER_COMBAT_KILL");

        // Also test combat timeout -> C_PLAYER_COMBAT_END after 300 ticks (living attacker enters combat).
        g.player(s1).unwrap().out.clear();
        g.tick = 100;
        let zty = rine_data::get().entities.id("zombie").unwrap() as u16;
        let zeid = entity::spawn_mob(&mut g, zty, [4.5, 64.0, 6.0]);
        interact::damage_with_source(&mut g, s1, 2.0, "mob_attack", Some(zeid), Some(zeid), Some([4.5, 64.0, 6.0]));
        g.tick = 405;
        tick_combat_trackers(&mut g);
        let saw_end = g.players[s1]
            .as_ref()
            .unwrap()
            .out
            .iter()
            .any(|f| frame_packet_id(f) == Some(rine_protocol::ids::play::C_PLAYER_COMBAT_END));
        assert!(saw_end, "combat timeout must emit C_PLAYER_COMBAT_END");
        let _ = eid1;
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn frame_packet_id(frame: &[u8]) -> Option<i32> {
        let mut dec = rine_protocol::FrameDecoder::default();
        dec.set_compression(crate::out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed));
        dec.feed(frame);
        let pkt = dec.next().ok().flatten()?;
        rine_protocol::Reader::new(&pkt).varint().ok()
    }

    fn mob_hp(g: &Game, eid: i32) -> f32 {
        match &g.entities.get(eid).unwrap().kind {
            entity::Kind::Mob(m) => m.health,
            _ => panic!("expected mob"),
        }
    }

    #[test]
    fn spear_piercing_lunge_and_kinetic_charge() {
        let (mut g, s0, _s1, dir) = make_batch_game("spear_26_3");
        g.cs.world.difficulty = Some(2); // Normal so food exhaustion ticks
        let spear = enchanted_stack("iron_spear", &[("minecraft:lunge", 2)]);
        {
            let p0 = g.player(s0).unwrap();
            p0.pos = [4.5, 64.0, 4.5];
            p0.yaw = 0.0; // facing +Z
            p0.pitch = 0.0;
            p0.food = 20;
            p0.saturation = 0.0;
            p0.inv.slots[36] = spear;
            p0.held = 0;
            p0.attack_ticks = 40;
            p0.vel = [0.0; 3];
        }
        let zombie_ty = rine_data::get().entities.id("zombie").unwrap() as u16;
        let m1 = entity::spawn_mob(&mut g, zombie_ty, [4.5, 64.0, 7.0]);
        let m2 = entity::spawn_mob(&mut g, zombie_ty, [4.5, 64.0, 8.2]);
        let hp1_before = mob_hp(&g, m1);
        let hp2_before = mob_hp(&g, m2);

        // 1. PiercingWeapon jab hits both lined-up mobs and triggers Lunge dash + food cost.
        interact::attack(&mut g, s0, m1);
        let hp1_after = mob_hp(&g, m1);
        let hp2_after = mob_hp(&g, m2);
        assert!(hp1_after < hp1_before, "piercing spear must damage first target");
        assert!(hp2_after < hp2_before, "piercing spear must pierce through to second target");
        assert!(g.players[s0].as_ref().unwrap().vel[2] > 0.8, "Lunge II must apply forward dash impulse");
        // Drain exhaustion into food (saturation == 0.0) via survival tick.
        for _ in 0..3 {
            super::super::tick(&mut g);
        }
        assert!(g.players[s0].as_ref().unwrap().food < 20, "Lunge II exhaustion must consume food");

        // 2. KineticWeapon charge hit when moving forward into a mob.
        let m3 = entity::spawn_mob(&mut g, zombie_ty, [4.5, 64.0, 7.5]);
        let hp3_before = mob_hp(&g, m3);
        {
            let p0 = g.player(s0).unwrap();
            p0.pos = [4.5, 64.0, 4.5];
            p0.vel = [0.0, 0.0, 0.9];
            p0.yaw = 0.0;
            p0.pitch = 0.0;
        }
        super::super::use_item(&mut g, s0, 0, 1);
        tick_kinetic_spear(&mut g, s0, 36, 15);
        let hp3_after = mob_hp(&g, m3);
        assert!(hp3_after < hp3_before, "kinetic spear charge must deal velocity-scaled damage");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adventure_can_break_and_can_place_on() {
        let (mut g, s0, s1, dir) = make_batch_game("adventure_preds");
        g.player(s1).unwrap().pos = [10.5, 64.0, 10.5]; // move bob clear of placement target (4,64,4)
        let stone_st = rine_data::get().blocks.default_state("stone");
        let dirt_st = rine_data::get().blocks.default_state("dirt");
        g.world.set_block(BlockPos::new(4, 63, 4), stone_st);
        g.world.set_block(BlockPos::new(5, 63, 4), dirt_st);

        let mut pick = Stack::new(rine_data::get().items.by_name("iron_pickaxe").unwrap().id, 1);
        pick.set_component_nbt(
            crate::components::ids().can_break,
            Tag::Compound(vec![("blocks".into(), Tag::String("minecraft:stone".into()))]),
        );
        {
            let p = g.player(s0).unwrap();
            p.gamemode = 2; // Adventure
            p.inv.slots[36] = pick;
            p.held = 0;
        }
        assert!(can_adventure_break(&g, s0, rine_world::DimensionId::Overworld, BlockPos::new(4, 63, 4)));
        assert!(!can_adventure_break(&g, s0, rine_world::DimensionId::Overworld, BlockPos::new(5, 63, 4)));
        g.player(s0).unwrap().inv.slots[36] = Stack::EMPTY;
        assert!(!can_adventure_break(&g, s0, rine_world::DimensionId::Overworld, BlockPos::new(4, 63, 4)));

        // Adventure placement: plain stone block cannot be placed; stone with can_place_on=stone can.
        let stone_item = rine_data::get().items.by_name("stone").unwrap().id;
        let plain_stone = Stack::new(stone_item, 4);
        let mut allowed_stone = Stack::new(stone_item, 4);
        allowed_stone.set_component_nbt(
            crate::components::ids().can_place_on,
            Tag::Compound(vec![("blocks".into(), Tag::String("minecraft:stone".into()))]),
        );
        {
            let p = g.player(s0).unwrap();
            p.gamemode = 2; // Adventure
            p.pos = [2.5, 64.0, 4.5];
            p.inv.slots[36] = plain_stone;
            p.held = 0;
        }
        interact::use_item_on(&mut g, s0, 0, BlockPos::new(4, 63, 4), 1, (0.5, 1.0, 0.5), 1);
        assert_eq!(g.world.get_block(4, 64, 4), 0, "Adventure must block placement without can_place_on");

        g.player(s0).unwrap().inv.slots[36] = allowed_stone;
        interact::use_item_on(&mut g, s0, 0, BlockPos::new(4, 63, 4), 1, (0.5, 1.0, 0.5), 2);
        assert_eq!(g.world.get_block(4, 64, 4), stone_st, "Adventure must allow placement with matching can_place_on");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hardcore_death_transitions_to_spectator() {
        let (mut g, s0, _s1, dir) = make_batch_game("hardcore_respawn");
        g.cs.world.hardcore = true;
        {
            let p = g.player(s0).unwrap();
            p.gamemode = 0;
            p.health = 20.0;
            p.hurt_cooldown = 0;
        }
        interact::damage(&mut g, s0, 40.0, "out_of_world");
        assert!(g.players[s0].as_ref().unwrap().dead);
        interact::respawn(&mut g, s0);
        let p = g.players[s0].as_ref().unwrap();
        assert!(!p.dead);
        assert_eq!(p.gamemode, 3, "Hardcore respawn must switch player to Spectator");
        assert_eq!(p.previous_gamemode, Some(0), "Hardcore respawn must preserve previousPlayerGameType");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
