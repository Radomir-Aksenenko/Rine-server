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
    spatial_grid.for_each_in_radius(spos, 8.0, ROLE_SHULKER, 0, |_, _| count += 1);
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
