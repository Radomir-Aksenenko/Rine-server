//! Modular main-thread side-effect helpers extracted from `effects.rs` to keep
//! `effects.rs` concise and cohesive: arrow deflection/Enderman dodge, Shulker
//! valid-neighbor duplication, Piglin bartering completion, Beehive entry,
//! Warden Darkness/Sonic Boom, and Nautilus rider Breath of the Nautilus.

use super::super::mobs::{next_f32, next_int, profile, MobArchetype, ROLE_SHULKER};
use super::super::path_type::{table, PT_SOLID};
use super::super::sense::dist_sq;
use super::super::spatial::MobSpatialGrid;
use super::super::behaviors::bosses::{BreezeState, ShulkerState};
use super::EffectHost;
use crate::game::entity::Kind;
use crate::game::projectile::ArrowKind;
use crate::out;
use crate::stack::Stack;
use rine_protocol::BlockPos;
use rine_world::DimensionId;
use uuid::Uuid;

/// Handles Vanilla projectile deflection (Breeze, closed Shulker, <=50% HP Wither)
/// and Enderman projectile dodge/teleport (`AbstractArrow.java:541`, `EnderMan.java`).
/// Returns `true` if the hit was deflected/dodged and direct damage should be skipped.
pub(super) fn handle_arrow_deflect_or_dodge<H: EffectHost>(
    h: &mut H,
    midx: usize,
    arrow_eid: i32,
    kind: ArrowKind,
    pos: [f64; 3],
    vel: [f64; 3],
) -> bool {
    let deflect_kind = h.entities().list.get(midx).and_then(|e| {
        if let Kind::Mob(mob) = &e.kind {
            let arch = profile(e.ty).archetype;
            if arch == MobArchetype::Breeze {
                Some((0u8, e.dim, e.eid, e.pos, mob.rng))
            } else if arch == MobArchetype::Enderman {
                Some((1u8, e.dim, e.eid, e.pos, mob.rng))
            } else if (arch == MobArchetype::WitherBoss && mob.health <= mob.max_health * 0.5)
                || (arch == MobArchetype::Shulker && mob.shulker_peek == 0)
                || mob.behavior.ender_dragon_is_sitting()
            {
                Some((2u8, e.dim, e.eid, e.pos, mob.rng))
            } else {
                None
            }
        } else {
            None
        }
    });
    let Some((mode, dim, mob_eid, mob_pos, mut rng)) = deflect_kind else {
        return false;
    };

    if mode == 1 {
        // Enderman dodges projectiles by teleporting away (`EnderMan.hurtServer` -> `teleport`).
        let tb = table();
        let mut landed: Option<[f64; 3]> = None;
        for _ in 0..64 {
            let tx = mob_pos[0] + (next_f32(&mut rng) as f64 - 0.5) * 64.0;
            let ty = mob_pos[1] + (next_int(&mut rng, 64) - 32) as f64;
            let tz = mob_pos[2] + (next_f32(&mut rng) as f64 - 0.5) * 64.0;
            let bx = tx.floor() as i32;
            let bz = tz.floor() as i32;
            let mut by = ty.floor() as i32;
            let min_y = dim.min_y() + 1;
            while by > min_y && (tb.flags(h.world_block_in(dim, bx, by - 1, bz)) & PT_SOLID) == 0 {
                by -= 1;
            }
            if by <= min_y {
                continue;
            }
            let b0 = h.world_block_in(dim, bx, by, bz);
            let b1 = h.world_block_in(dim, bx, by + 1, bz);
            let b2 = h.world_block_in(dim, bx, by + 2, bz);
            if b0 == 0 && b1 == 0 && b2 == 0 {
                landed = Some([tx, by as f64, tz]);
                break;
            }
        }
        if let Some(np) = landed {
            if let Some(e) = h.entities_mut().list.get_mut(midx) {
                e.pos = np;
                e.vel = [0.0; 3];
                if let Kind::Mob(m) = &mut e.kind {
                    m.rng = rng;
                    m.fall_distance = 0.0;
                    m.nav.stop();
                }
            }
            h.sound_near_dim(dim, "minecraft:entity.enderman.teleport", 5, mob_pos, 1.0, 1.0);
            h.sound_near_dim(dim, "minecraft:entity.enderman.teleport", 5, np, 1.0, 1.0);
        }
        // Un-remove arrow so it continues flying past where the Enderman stood.
        if let Some(ai) = h.entities().slot_of(arrow_eid) {
            if let Some(ae) = h.entities_mut().list.get_mut(ai) {
                ae.removed = false;
                ae.pos = [pos[0] + vel[0] * 0.25, pos[1] + vel[1] * 0.25, pos[2] + vel[2] * 0.25];
                ae.vel = vel;
                if let Kind::Arrow { in_ground, .. } = &mut ae.kind {
                    *in_ground = false;
                }
            }
        }
        if kind == ArrowKind::Trident {
            crate::game::projectile::reset_trident_dealt(arrow_eid);
        }
        let _ = mob_eid;
        return true;
    }

    // Breeze (`-0.5x`), closed Shulker / <=50% Wither (`-0.2x` `ProjectileDeflection.REVERSE`).
    let new_vel = if mode == 0 {
        BreezeState::deflect_projectile_velocity(vel)
    } else {
        [-vel[0] * 0.2, (-vel[1] * 0.2).max(0.05), -vel[2] * 0.2]
    };
    if let Some(ai) = h.entities().slot_of(arrow_eid) {
        if let Some(ae) = h.entities_mut().list.get_mut(ai) {
            ae.removed = false;
            ae.pos = [pos[0] + new_vel[0] * 0.5, pos[1] + new_vel[1] * 0.5, pos[2] + new_vel[2] * 0.5];
            ae.vel = new_vel;
            let horiz = (new_vel[0] * new_vel[0] + new_vel[2] * new_vel[2]).sqrt();
            ae.rot = [
                new_vel[0].atan2(new_vel[2]).to_degrees() as f32,
                new_vel[1].atan2(horiz).to_degrees() as f32,
            ];
            if let Kind::Arrow { in_ground, owner_eid, .. } = &mut ae.kind {
                *in_ground = false;
                *owner_eid = mob_eid;
            }
        }
        h.entities_mut().extra.push((
            arrow_eid,
            out::frame(out::entity_motion(arrow_eid, new_vel[0], new_vel[1], new_vel[2])),
        ));
    }
    if kind == ArrowKind::Trident {
        crate::game::projectile::reset_trident_dealt(arrow_eid);
    }
    if mode == 0 {
        h.sound_near_dim(dim, "minecraft:entity.breeze.deflect", 5, pos, 1.0, 1.0);
    }
    true
}

/// Duplicates a Shulker in `dim` at a valid free neighbor block with an adjacent solid face.
pub(super) fn duplicate_shulker_in_dim<H: EffectHost>(
    h: &mut H,
    dim: DimensionId,
    sty: u16,
    spos: [f64; 3],
    mut rng: u64,
    spatial_grid: &MobSpatialGrid,
) {
    let mut count = 0usize;
    spatial_grid.for_each_in_radius(dim, spos, 8.0, ROLE_SHULKER, 0, |_, _| count += 1);
    if next_f32(&mut rng) < (count.saturating_sub(1)) as f32 / 5.0 {
        return;
    }
    let origin = BlockPos::new(spos[0].floor() as i32, spos[1].floor() as i32, spos[2].floor() as i32);
    let tb = table();
    // Search valid empty block with solid anchor face in `dim` (`Shulker.hitByShulkerBullet`).
    let mut chosen: Option<(BlockPos, u8)> = None;
    const DIRS: [(i32, i32, i32, u8); 6] = [
        (0, -1, 0, 0), (0, 1, 0, 1), (0, 0, -1, 2), (0, 0, 1, 3), (-1, 0, 0, 4), (1, 0, 0, 5),
    ];
    for _ in 0..17 {
        let cand = BlockPos::new(
            origin.x + 8 - next_int(&mut rng, 17),
            origin.y + 8 - next_int(&mut rng, 17),
            origin.z + 8 - next_int(&mut rng, 17),
        );
        if cand == origin || h.world_block_in(dim, cand.x, cand.y, cand.z) != 0 {
            continue;
        }
        for (dx, dy, dz, face) in DIRS {
            if (tb.flags(h.world_block_in(dim, cand.x + dx, cand.y + dy, cand.z + dz)) & PT_SOLID) != 0 {
                chosen = Some((cand, face));
                break;
            }
        }
        if chosen.is_some() {
            break;
        }
    }
    let _ = ShulkerState::default();
    if let Some((bp, _face)) = chosen {
        h.spawn_mob_in_dim(dim, sty, [bp.x as f64 + 0.5, bp.y as f64, bp.z as f64 + 0.5]);
        h.sound_near_dim(dim, "minecraft:entity.shulker.teleport", 5, spos, 1.0, 1.0);
    }
}

/// Completes a Piglin barter using the real `minecraft:gameplay/piglin_bartering` loot table.
pub(super) fn complete_piglin_barter<H: EffectHost>(h: &mut H, eid: i32, dim: DimensionId, pos: [f64; 3]) {
    let mut rng = h.tick_now().wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (eid as u64);
    let mut dirty_eq = None;
    if let Some(si) = h.entities().slot_of(eid) {
        if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
            rng = m.rng;
            if let Some(eq) = m.equip.as_deref_mut() {
                eq.set_slot(1, Stack::EMPTY); // clear offhand gold ingot
                dirty_eq = super::equip::take_dirty_equipment_packet(eid, eq);
            }
        }
    }
    if let Some(pkt) = dirty_eq {
        h.entities_mut().extra.push((eid, out::frame(pkt)));
    }
    let stacks = super::riding::taming::roll_piglin_barter_stacks(&mut rng);
    if let Some(si) = h.entities().slot_of(eid) {
        if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
            m.rng = rng;
        }
    }
    for st in stacks {
        let vx = (next_f32(&mut rng) as f64 - 0.5) * 0.2;
        let vz = (next_f32(&mut rng) as f64 - 0.5) * 0.2;
        h.spawn_item_in(dim, [pos[0], pos[1] + 1.0, pos[2]], [vx, 0.2, vz], st, 10);
    }
    h.sound_near_dim(dim, "minecraft:entity.piglin.admiring_item", 5, pos, 1.0, 1.0);
}

/// Attempts to insert a returning Bee into its beehive/bee_nest block entity.
pub(super) fn enter_beehive_for_bee<H: EffectHost>(h: &mut H, eid: i32, dim: DimensionId, hive: [i32; 3]) {
    let has_nectar = h.entities().get(eid).is_some_and(|e| match &e.kind {
        Kind::Mob(m) => m.behavior.bee_has_nectar(),
        _ => false,
    });
    if h.try_enter_beehive(dim, BlockPos::new(hive[0], hive[1], hive[2]), has_nectar) {
        if let Some(si) = h.entities().slot_of(eid) {
            h.entities_mut().list[si].removed = true;
        }
        h.sound_near_dim(
            dim,
            "minecraft:block.beehive.enter",
            4,
            [hive[0] as f64 + 0.5, hive[1] as f64 + 0.5, hive[2] as f64 + 0.5],
            1.0,
            1.0,
        );
    }
}

/// Applies Vanilla `Warden.applyDarknessAround`: 260t Darkness to players within 20 blocks.
pub(super) fn apply_warden_darkness<H: EffectHost>(h: &mut H, dim: DimensionId, pos: [f64; 3]) {
    for pslot in 0..h.player_count() {
        if let Some(ppos) = h.player_pos_in_dim_if_vulnerable(pslot, dim) {
            if dist_sq(ppos, pos) <= 400.0 {
                h.apply_effect_player(pslot, "minecraft:darkness", 260, 0, false, true, true);
            }
        }
    }
}

/// Fires a Warden sonic boom at `target_uuid` (10.0 damage ignoring armor, sonic_boom particles).
pub(super) fn apply_warden_sonic_boom<H: EffectHost>(
    h: &mut H,
    warden_eid: i32,
    dim: DimensionId,
    pos: [f64; 3],
    target_uuid: Uuid,
) {
    if let Some(pslot) = h.player_slot_by_uuid(target_uuid) {
        if let Some(ppos) = h.player_pos_in_dim_if_vulnerable(pslot, dim) {
            h.damage_player_from_sonic_boom(pslot, 10.0, warden_eid, pos);
            if let Some(pid) = rine_data::get().registries.id("minecraft:particle_type", "minecraft:sonic_boom") {
                let mid = [(pos[0] + ppos[0]) * 0.5, (pos[1] + ppos[1]) * 0.5 + 1.0, (pos[2] + ppos[2]) * 0.5];
                let pkt = out::frame(out::level_particles(pid, true, mid, [0.0, 0.0, 0.0], 0.0, 1));
                h.send_near_dim(dim, mid, 64.0, &pkt);
            }
        }
    }
}

/// Vanilla `AbstractNautilus.java:265-273`: grants `minecraft:breath_of_the_nautilus` (60t, refreshed every 40t)
/// to the first passenger when riding a `nautilus` or `zombie_nautilus`.
pub(super) fn apply_nautilus_rider_breath<H: EffectHost>(h: &mut H, vty: u16, passengers: &[i32]) {
    let is_nautilus = rine_data::get()
        .entities
        .list
        .get(vty as usize)
        .is_some_and(|e| matches!(e.name.as_str(), "nautilus" | "zombie_nautilus"));
    if !is_nautilus {
        return;
    }
    let Some(&first_pid) = passengers.first() else { return };
    let Some(pslot) = h.player_slot_of(first_pid) else { return };
    if !h.has_player_effect(pslot, "minecraft:breath_of_the_nautilus") || h.tick_now() % 40 == 0 {
        h.apply_effect_player(pslot, "minecraft:breath_of_the_nautilus", 60, 0, true, true, true);
    }
}

/// Ticks a MinecartSpawner spawn trigger in `dim`.
pub(super) fn spawn_spawner_cart_mob<H: EffectHost>(h: &mut H, dim: DimensionId, pos: [f64; 3], mut seed: u64) {
    let Some(pig_ty) = rine_data::get().entities.id("pig") else { return };
    let ox = (next_f32(&mut seed) as f64 - 0.5) * 4.0;
    let oz = (next_f32(&mut seed) as f64 - 0.5) * 4.0;
    let sp = [pos[0] + ox, pos[1] + 0.5, pos[2] + oz];
    let (bx, by, bz) = (sp[0].floor() as i32, sp[1].floor() as i32, sp[2].floor() as i32);
    if h.world_block_in(dim, bx, by, bz) == 0 && h.world_block_in(dim, bx, by + 1, bz) == 0 {
        h.spawn_mob_in_dim(dim, pig_ty as u16, sp);
    }
}

pub(super) fn villager_work_step<H: EffectHost>(h: &mut H, eid: i32, pos: [f64; 3]) {
    let Some(si) = h.entities().slot_of(eid) else { return };
    let (dim, prof, level, villager_xp, job_site, is_trading, is_baby, removed) = {
        let e = &h.entities().list[si];
        let Kind::Mob(mob) = &e.kind else { return };
        let Some(m) = mob.merchant.as_deref() else { return };
        (e.dim, m.data.prof, m.data.level, m.villager_xp, m.job_site, m.trading_player.is_some(), mob.is_baby, e.removed)
    };
    if removed || is_baby || prof == crate::trading::PROF_NITWIT {
        return;
    }

    // 1. Validate existing claimed job site; reset novice profession if block broke.
    let mut valid_site = job_site.filter(|(bp, jdim)| {
        *jdim == dim && crate::trading::job_site_profession(h.world_block_in(dim, bp[0], bp[1], bp[2])) == Some(prof)
    });
    if job_site.is_some() && valid_site.is_none() {
        let mut reset_prof = false;
        if let Kind::Mob(mob) = &mut h.entities_mut().list[si].kind {
            if let Some(m) = mob.merchant.as_deref_mut() {
                m.job_site = None;
                if villager_xp == 0 && level <= 1 && !is_trading {
                    m.data.prof = crate::trading::PROF_NONE;
                    m.data.level = 1;
                    m.offers = None;
                    reset_prof = true;
                }
            }
        }
        if reset_prof {
            return;
        }
    }

    // 2. Acquire nearest unclaimed workstation within 4 blocks (`AcquirePoi` / `AssignProfessionFromJobSite`).
    let mut current_prof = prof;
    if valid_site.is_none() && !is_trading {
        let (ox, oy, oz) = (pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
        let mut best: Option<([i32; 3], u8, i32)> = None;
        for dx in -4..=4 {
            for dz in -4..=4 {
                for dy in -2..=3 {
                    let (bx, by, bz) = (ox + dx, oy + dy, oz + dz);
                    let st = h.world_block_in(dim, bx, by, bz);
                    let Some(site_prof) = crate::trading::job_site_profession(st) else { continue };
                    if current_prof != crate::trading::PROF_NONE && site_prof != current_prof {
                        continue;
                    }
                    let claimed = h.entities().list.iter().any(|other| {
                        other.eid != eid
                            && !other.removed
                            && other.dim == dim
                            && matches!(&other.kind, Kind::Mob(om) if om.merchant.as_deref().and_then(|m| m.job_site) == Some(([bx, by, bz], dim)))
                    });
                    if claimed {
                        continue;
                    }
                    let d2 = dx * dx + dy * dy + dz * dz;
                    if best.is_none_or(|b| d2 < b.2) {
                        best = Some(([bx, by, bz], site_prof, d2));
                    }
                }
            }
        }
        if let Some((best_bp, new_prof, _)) = best {
            let mut acquired = false;
            if let Kind::Mob(mob) = &mut h.entities_mut().list[si].kind {
                if let Some(m) = mob.merchant.as_deref_mut() {
                    m.job_site = Some((best_bp, dim));
                    valid_site = Some((best_bp, dim));
                    if m.data.prof == crate::trading::PROF_NONE {
                        m.data.prof = new_prof;
                        m.data.level = 1;
                        m.offers = None;
                        crate::trading::ensure_offers(m, &mut mob.rng, None);
                        current_prof = new_prof;
                        acquired = true;
                    }
                }
            }
            if acquired {
                h.broadcast_entity_event_trackers(eid, 14);
                if let Some(snd) = crate::trading::profession_work_sound(current_prof) {
                    h.sound_near_dim(dim, snd, 7, pos, 1.0, 1.0);
                }
            }
        }
    }

    // 3. Work & restock during vanilla villager work hours (daytime 2000..=9000).
    if valid_site.is_some() && current_prof != crate::trading::PROF_NONE && current_prof != crate::trading::PROF_NITWIT {
        let dt = h.day_time();
        let tod = dt.rem_euclid(24_000);
        if (2000..=9000).contains(&tod) {
            let game_time = h.tick_now() as i64;
            let day = dt.div_euclid(24_000) + 1;
            let mut restocked = false;
            if let Kind::Mob(mob) = &mut h.entities_mut().list[si].kind {
                if let Some(m) = mob.merchant.as_deref_mut() {
                    if crate::trading::should_restock(m, game_time, day) {
                        crate::trading::restock(m, game_time);
                        crate::trading::ensure_offers(m, &mut mob.rng, None);
                        restocked = true;
                    }
                }
            }
            if restocked {
                if let Some(snd) = crate::trading::profession_work_sound(current_prof) {
                    h.sound_near_dim(dim, snd, 7, pos, 1.0, 1.0);
                }
                if is_trading {
                    h.refresh_merchant_offers(eid);
                }
            }
        }
    }

    // 4. Villager gossip sharing (`GossipContainer::transfer_from`), food sharing, breeding, and Hero of the Village gifts.
    let now_tick = h.tick_now() as i64;
    let can_gossip = h.entities().list.get(si).is_some_and(|e| {
        matches!(&e.kind, Kind::Mob(m) if m.behavior.villager_can_gossip(now_tick))
    });
    if can_gossip {
        let vty = h.entities().list[si].ty;
        let peer_idx = h.entities().list.iter().enumerate().find_map(|(i, other)| {
            (i != si && !other.removed && other.dim == dim && other.ty == vty && dist_sq(other.pos, pos) <= 25.0)
                .then_some(i)
        });
        if let Some(pi) = peer_idx {
            let (g_self, g_peer, mut rng_s, mut rng_p) = {
                let g1 = match &h.entities().list[si].kind {
                    Kind::Mob(m) => m.merchant.as_deref().map(|mc| (mc.gossips.clone(), m.rng)),
                    _ => None,
                };
                let g2 = match &h.entities().list[pi].kind {
                    Kind::Mob(m) => m.merchant.as_deref().map(|mc| (mc.gossips.clone(), m.rng)),
                    _ => None,
                };
                match (g1, g2) {
                    (Some((a, ra)), Some((b, rb))) => (Some(a), Some(b), ra, rb),
                    _ => (None, None, 1, 1),
                }
            };
            if let (Some(mut gs), Some(mut gp)) = (g_self, g_peer) {
                let gs_snap = gs.clone();
                let gp_snap = gp.clone();
                gs.transfer_from(&gp_snap, &mut rng_s, 5);
                gp.transfer_from(&gs_snap, &mut rng_p, 5);
                if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
                    if let Some(mc) = m.merchant.as_deref_mut() { mc.gossips = gs; }
                    m.rng = rng_s;
                    m.behavior.villager_mark_gossiped(now_tick);
                }
                if let Kind::Mob(m) = &mut h.entities_mut().list[pi].kind {
                    if let Some(mc) = m.merchant.as_deref_mut() { mc.gossips = gp; }
                    m.rng = rng_p;
                    m.behavior.villager_mark_gossiped(now_tick);
                }
            }
        }
    }

    // 4b. Food sharing (`excess >= 24` -> hungry peer `< 12`) & VillagerMakeLove breeding (`both >= 12` + unclaimed bed).
    {
        let vty = h.entities().list[si].ty;
        let my_food = match &h.entities().list[si].kind {
            Kind::Mob(m) => m.behavior.villager_food_points(),
            _ => 0,
        };
        if my_food >= 24 {
            let hungry_peer = h.entities().list.iter().enumerate().find_map(|(i, other)| {
                if i != si && !other.removed && other.dim == dim && other.ty == vty && dist_sq(other.pos, pos) <= 25.0 {
                    if let Kind::Mob(om) = &other.kind {
                        if !om.dead && om.behavior.villager_food_points() < 12 {
                            return Some(i);
                        }
                    }
                }
                None
            });
            if let Some(pi) = hungry_peer {
                let shared = if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
                    m.behavior.villager_take_shareable_food()
                } else {
                    None
                };
                if let Some(st) = shared {
                    if let Kind::Mob(om) = &mut h.entities_mut().list[pi].kind {
                        om.behavior.villager_try_pickup_food(&st);
                    }
                }
            }
        }
        let can_breed = match &h.entities().list[si].kind {
            Kind::Mob(m) => !m.is_baby && m.behavior.villager_can_breed(),
            _ => false,
        };
        if can_breed && h.is_near_village_bed(dim, pos).is_some() {
            let partner = h.entities().list.iter().enumerate().find_map(|(i, other)| {
                if i != si && !other.removed && other.dim == dim && other.ty == vty && dist_sq(other.pos, pos) <= 25.0 {
                    if let Kind::Mob(om) = &other.kind {
                        if !om.dead && !om.is_baby && om.behavior.villager_can_breed() {
                            return Some((i, om.merchant.as_deref().map_or(crate::trading::VTYPE_PLAINS, |mc| mc.data.vtype)));
                        }
                    }
                }
                None
            });
            if let Some((pi, p2_vtype)) = partner {
                let (p1_vtype, mut rng) = match &mut h.entities_mut().list[si].kind {
                    Kind::Mob(m) => {
                        if !m.behavior.villager_consume_breed_food() {
                            return;
                        }
                        (m.merchant.as_deref().map_or(crate::trading::VTYPE_PLAINS, |mc| mc.data.vtype), m.rng)
                    }
                    _ => return,
                };
                if let Kind::Mob(om) = &mut h.entities_mut().list[pi].kind {
                    om.behavior.villager_consume_breed_food();
                }
                let child_eid = h.spawn_mob_in_dim(dim, vty, pos);
                let bname = h.biome_name_in(dim, pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
                let biome_vtype = if bname.contains("desert") || bname.contains("badlands") {
                    crate::trading::types::VTYPE_DESERT
                } else if bname.contains("jungle") || bname.contains("bamboo") {
                    crate::trading::types::VTYPE_JUNGLE
                } else if bname.contains("savanna") {
                    crate::trading::types::VTYPE_SAVANNA
                } else if bname.contains("snow") || bname.contains("ice") || bname.contains("frozen") || bname.contains("grove") {
                    crate::trading::types::VTYPE_SNOW
                } else if bname.contains("swamp") {
                    crate::trading::types::VTYPE_SWAMP
                } else if bname.contains("taiga") {
                    crate::trading::types::VTYPE_TAIGA
                } else {
                    crate::trading::types::VTYPE_PLAINS
                };
                // Vanilla `Villager.getBreedOffspring`: 50% biome, 25% parent1, 25% parent2.
                let roll = next_int(&mut rng, 4);
                let child_vtype = match roll {
                    0 | 1 => biome_vtype,
                    2 => p1_vtype,
                    _ => p2_vtype,
                };
                if let Some(ci) = h.entities().slot_of(child_eid) {
                    if let Kind::Mob(cm) = &mut h.entities_mut().list[ci].kind {
                        cm.is_baby = true;
                        cm.baby_age = -24000;
                        cm.sent_is_baby = true;
                        cm.variant = i32::from(child_vtype);
                        if let Some(mc) = cm.merchant.as_deref_mut() {
                            mc.data.vtype = child_vtype;
                        }
                    }
                }
                if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
                    m.rng = rng;
                }
                h.broadcast_entity_event_trackers(eid, 12); // VILLAGER_HEARTS
            }
        }
    }

    // 4c. Vanilla `GiveGiftToHero`: toss profession gift to nearby player with `hero_of_the_village`.
    let can_gift = h.entities().list.get(si).is_some_and(|e| {
        matches!(&e.kind, Kind::Mob(m) if m.behavior.villager_can_give_hero_gift())
    });
    if can_gift && current_prof != crate::trading::PROF_NONE && current_prof != crate::trading::PROF_NITWIT {
        for pslot in 0..h.player_count() {
            if !h.has_player_effect(pslot, "minecraft:hero_of_the_village") {
                continue;
            }
            if let Some(ppos) = h.player_pos_in_dim_if_vulnerable(pslot, dim) {
                if dist_sq(ppos, pos) <= 25.0 {
                    let mut rng = match &h.entities().list[si].kind {
                        Kind::Mob(m) => m.rng,
                        _ => 1,
                    };
                    let prof_short = match current_prof {
                        crate::trading::types::PROF_ARMORER => "armorer",
                        crate::trading::types::PROF_BUTCHER => "butcher",
                        crate::trading::types::PROF_CARTOGRAPHER => "cartographer",
                        crate::trading::types::PROF_CLERIC => "cleric",
                        crate::trading::types::PROF_FARMER => "farmer",
                        crate::trading::types::PROF_FISHERMAN => "fisherman",
                        crate::trading::types::PROF_FLETCHER => "fletcher",
                        crate::trading::types::PROF_LEATHERWORKER => "leatherworker",
                        crate::trading::types::PROF_LIBRARIAN => "librarian",
                        crate::trading::types::PROF_MASON => "mason",
                        crate::trading::types::PROF_SHEPHERD => "shepherd",
                        crate::trading::types::PROF_TOOLSMITH => "toolsmith",
                        crate::trading::types::PROF_WEAPONSMITH => "weaponsmith",
                        _ => "farmer",
                    };
                    let gifts = crate::components::loot_catalog::roll_hero_of_the_village_gift(prof_short, &mut rng);
                    let cd = 600 + next_int(&mut rng, 6000);
                    if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
                        m.rng = rng;
                        m.behavior.villager_reset_hero_gift_cooldown(cd);
                    }
                    let dx = ppos[0] - pos[0];
                    let dz = ppos[2] - pos[2];
                    let len = (dx * dx + dz * dz).sqrt().max(0.1);
                    for tpl in gifts {
                        h.spawn_item_in(
                            dim,
                            [pos[0], pos[1] + 1.3, pos[2]],
                            [dx / len * 0.25, 0.2, dz / len * 0.25],
                            Stack { item: tpl.item, count: tpl.count, damage: tpl.damage, patch: tpl.patch },
                            10,
                        );
                    }
                    break;
                }
            }
        }
    }
}
