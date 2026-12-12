//! Vanilla 26.3 potion impact, `AreaEffectCloud` pulsing, tipped/spectral arrow
//! status effects, and `Infested` / `Oozing` / `Weaving` / `WindCharged` mob triggers.

use super::super::mobs::{next_int, profile, ROLE_UNDEAD};
use super::super::sense::dist_sq;
use super::super::spatial::MobSpatialGrid;
use super::EffectHost;
use crate::game::entity::{rand_f64, Ent, Kind};
use crate::game::projectile::{ArrowKind, ThrowableHit};
use crate::potion::{
    aabb_distance_sq, aabb_intersects, can_mob_be_affected, effect_def, heal_or_harm, scale_splash_duration,
    AreaCloudPulse, AreaEffectCloudState, HealOrHarm, PotionRef, ResolvedEffect, EFF_GLOWING,
    EFF_INSTANT_DAMAGE, EFF_INSTANT_HEALTH, EFF_OOZING, EFF_SATURATION, EFF_WEAVING, EFF_WIND_CHARGED,
};
use rine_data::blocks::flag;
use rine_protocol::BlockPos;
use std::sync::OnceLock;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DouseKind {
    None,
    Fire,
    Extinguish { next_state: u16, is_campfire: bool },
}

struct PotionBlockLut {
    douse_by_state: Vec<DouseKind>,
    replaceable: Vec<bool>,
    sturdy_below: Vec<bool>,
    cobweb_state: u16,
}

static BLOCK_LUT: OnceLock<PotionBlockLut> = OnceLock::new();

fn block_lut() -> &'static PotionBlockLut {
    BLOCK_LUT.get_or_init(|| {
        let d = rine_data::get();
        let b = &d.blocks;
        let is_candle_tag = |name: &str| {
            d.registries
                .tags
                .get("minecraft:block")
                .is_some_and(|t| {
                    t.get("minecraft:candles").is_some_and(|v| v.iter().any(|x| x == name))
                        || t.get("minecraft:candle_cakes").is_some_and(|v| v.iter().any(|x| x == name))
                })
        };
        let is_campfire_tag = |name: &str| {
            d.registries
                .tags
                .get("minecraft:block")
                .and_then(|t| t.get("minecraft:campfires"))
                .is_some_and(|v| v.iter().any(|x| x == name))
        };
        let mut douse_by_state = vec![DouseKind::None; b.states.len()];
        let mut replaceable = vec![false; b.states.len()];
        let mut sturdy_below = vec![false; b.states.len()];
        for s in 0..b.states.len() {
            let st = s as u16;
            let bi = b.block_of(st);
            let si = b.state(st);
            let full_name = if bi.name.contains(':') { bi.name.clone() } else { format!("minecraft:{}", bi.name) };
            let short = bi.name.strip_prefix("minecraft:").unwrap_or(bi.name.as_str());
            replaceable[s] = (si.flags & (flag::AIR | flag::REPLACEABLE | flag::WATER | flag::LAVA)) != 0;
            sturdy_below[s] = (si.flags & flag::SOLID) != 0 && (si.flags & flag::FULL_CUBE) != 0;
            if short == "fire" || short == "soul_fire" {
                douse_by_state[s] = DouseKind::Fire;
            } else if is_candle_tag(&full_name) && b.get_prop(st, "lit") == Some("true") {
                if let Some(next_state) = b.with_prop(st, "lit", "false") {
                    douse_by_state[s] = DouseKind::Extinguish { next_state, is_campfire: false };
                }
            } else if is_campfire_tag(&full_name) && b.get_prop(st, "lit") == Some("true") {
                if let Some(next_state) = b.with_prop(st, "lit", "false") {
                    douse_by_state[s] = DouseKind::Extinguish { next_state, is_campfire: true };
                }
            }
        }
        PotionBlockLut {
            douse_by_state,
            replaceable,
            sturdy_below,
            cobweb_state: b.default_state("cobweb"),
        }
    })
}

#[inline]
fn dir_step(dir: u8) -> [i32; 3] {
    match dir {
        0 => [0, -1, 0],
        1 => [0, 1, 0],
        2 => [0, 0, -1],
        3 => [0, 0, 1],
        4 => [-1, 0, 0],
        _ => [1, 0, 0],
    }
}

#[inline]
fn opposite_dir(dir: u8) -> u8 {
    dir ^ 1
}

fn douse_fire<H: EffectHost>(h: &mut H, dim: rine_world::DimensionId, pos: BlockPos) {
    let st = h.world_block_in(dim, pos.x, pos.y, pos.z);
    let kind = block_lut().douse_by_state.get(st as usize).copied().unwrap_or(DouseKind::None);
    match kind {
        DouseKind::None => {}
        DouseKind::Fire => {
            h.set_block_in(dim, pos, 0);
        }
        DouseKind::Extinguish { next_state, is_campfire } => {
            h.set_block_in(dim, pos, next_state);
            if is_campfire {
                h.send_level_event_chunk_in(dim, 1009, pos, 0);
            } else {
                h.sound_near_dim(
                    dim,
                    "minecraft:block.candle.extinguish",
                    4,
                    [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5],
                    1.0,
                    1.0,
                );
            }
        }
    }
}

#[inline]
fn player_aabb(pos: [f64; 3]) -> [f64; 6] {
    [pos[0] - 0.3, pos[1], pos[2] - 0.3, pos[0] + 0.3, pos[1] + 1.8, pos[2] + 0.3]
}

#[inline]
fn inflate_aabb(bb: [f64; 6], dx: f64, dy: f64, dz: f64) -> [f64; 6] {
    [bb[0] - dx, bb[1] - dy, bb[2] - dz, bb[3] + dx, bb[4] + dy, bb[5] + dz]
}

#[inline]
fn mob_aabb(e: &Ent) -> [f64; 6] {
    let (w, h) = e.size();
    let hw = w * 0.5;
    [e.pos[0] - hw, e.pos[1], e.pos[2] - hw, e.pos[0] + hw, e.pos[1] + h, e.pos[2] + hw]
}

fn apply_resolved_to_player<H: EffectHost>(
    h: &mut H,
    slot: usize,
    eff: ResolvedEffect,
    owner_eid: i32,
    source_pos: [f64; 3],
    instant_scale: f64,
    splash_dist_scale: Option<f64>,
    duration_scale: f32,
) {
    match eff.effect {
        EFF_INSTANT_HEALTH | EFF_INSTANT_DAMAGE => {
            match heal_or_harm(eff.effect == EFF_INSTANT_DAMAGE, false, eff.amplifier, instant_scale) {
                HealOrHarm::Heal(amt) if amt > 0.0 => h.heal_player(slot, amt),
                HealOrHarm::Hurt(amt) if amt > 0.0 => {
                    h.damage_player_from_proj(slot, amt, owner_eid, source_pos);
                }
                _ => {}
            }
        }
        EFF_SATURATION => {
            h.feed_player(slot, eff.amplifier as i32 + 1, 1.0);
        }
        _ => {
            let Some(edef) = effect_def(eff.effect) else { return };
            let dur = if let Some(dscale) = splash_dist_scale {
                let Some(d) = scale_splash_duration(eff.duration, dscale, duration_scale) else { return };
                d
            } else {
                eff.duration
            };
            h.apply_effect_player(slot, edef.id, dur, eff.amplifier as i32, eff.ambient, eff.visible, eff.show_icon);
        }
    }
}

fn apply_resolved_to_mob<H: EffectHost>(
    h: &mut H,
    mob_eid: i32,
    eff: ResolvedEffect,
    owner_eid: i32,
    source_pos: [f64; 3],
    instant_scale: f64,
    splash_dist_scale: Option<f64>,
    duration_scale: f32,
) {
    let Some(midx) = h.entities().slot_of(mob_eid) else { return };
    let (ty, is_undead) = {
        let Some(e) = h.entities().list.get(midx) else { return };
        if e.removed {
            return;
        }
        let Kind::Mob(m) = &e.kind else { return };
        if m.dead || m.health <= 0.0 {
            return;
        }
        let mname = rine_data::get().entities.list.get(e.ty as usize).map_or("", |t| t.name.as_str());
        let und = (profile(e.ty).role_mask & ROLE_UNDEAD) != 0 && mname != "giant";
        (e.ty, und)
    };
    let _ = ty;
    match eff.effect {
        EFF_INSTANT_HEALTH | EFF_INSTANT_DAMAGE => {
            match heal_or_harm(eff.effect == EFF_INSTANT_DAMAGE, is_undead, eff.amplifier, instant_scale) {
                HealOrHarm::Heal(amt) if amt > 0.0 => {
                    if let Some(e) = h.entities_mut().list.get_mut(midx) {
                        if let Kind::Mob(m) = &mut e.kind {
                            m.health = (m.health + amt).min(m.max_health);
                        }
                    }
                }
                HealOrHarm::Hurt(amt) if amt > 0.0 => {
                    h.hurt_mob_idx(midx, amt, "magic", owner_eid, Some(source_pos));
                }
                _ => {}
            }
        }
        EFF_SATURATION => {}
        _ => {
            let dur = if let Some(dscale) = splash_dist_scale {
                let Some(d) = scale_splash_duration(eff.duration, dscale, duration_scale) else { return };
                d
            } else {
                eff.duration
            };
            if let Some(e) = h.entities_mut().list.get_mut(midx) {
                if let Kind::Mob(m) = &mut e.kind {
                    m.add_effect(eff.effect, dur, eff.amplifier);
                }
            }
        }
    }
}

/// Vanilla `AbstractThrownPotion.onHit`, `ThrownSplashPotion.onHitAsPotion`,
/// and `ThrownLingeringPotion.onHitAsPotion`.
pub(super) fn apply_thrown_potion<H: EffectHost>(
    h: &mut H,
    dim: rine_world::DimensionId,
    hit: &ThrowableHit,
    pref: PotionRef,
    is_lingering: bool,
    spatial_grid: &MobSpatialGrid,
) {
    let contents = pref.resolve(h.entities().custom_potions.get(&hit.eid));
    let duration_scale = pref.duration_scale();

    // `AbstractThrownPotion.onHitBlock`: douse fires when `PotionTags.DOUSES_FIRE`
    if contents.is_water_tag() {
        if let Some((bpos, hit_dir)) = hit.hit_block {
            let eff_pos = BlockPos::new(
                bpos[0] + dir_step(hit_dir)[0],
                bpos[1] + dir_step(hit_dir)[1],
                bpos[2] + dir_step(hit_dir)[2],
            );
            douse_fire(h, dim, eff_pos);
            let opp = dir_step(opposite_dir(hit_dir));
            douse_fire(h, dim, eff_pos.offset(opp[0], opp[1], opp[2]));
            for horiz in [2u8, 3, 4, 5] {
                let s = dir_step(horiz);
                douse_fire(h, dim, eff_pos.offset(s[0], s[1], s[2]));
            }
        }
    }

    // `AbstractThrownPotion.affectEntitiesAround`: water extinguishes entities & hurts water-sensitive mobs
    if contents.is_water_tag() {
        let mut water_mobs = Vec::new();
        spatial_grid.for_each_in_radius(dim, hit.hit_pos, 4.5, u64::MAX, 0, |s, _| water_mobs.push((s.eid, s.pos)));
        for (meid, mpos) in water_mobs {
            if dist_sq(mpos, hit.hit_pos) < 16.0 {
                let mut hurts_water = false;
                if let Some(si) = h.entities().slot_of(meid) {
                    if let Some(e) = h.entities_mut().list.get_mut(si) {
                        if let Kind::Mob(m) = &mut e.kind {
                            if !m.dead && m.fire_ticks > 0 {
                                m.fire_ticks = 0;
                            }
                            hurts_water = profile(e.ty).water_sensitive;
                        }
                    }
                }
                if hurts_water {
                    h.hurt_mob_eid(meid, 1.0, "magic", Some(hit.owner_eid), Some(hit.hit_pos));
                }
            }
        }
        for pslot in 0..h.player_count() {
            if let Some((_, pdim, ppos, on_fire)) = h.player_info_for_potion(pslot) {
                if pdim == dim && on_fire && dist_sq(ppos, hit.hit_pos) < 16.0 {
                    h.extinguish_player(pslot);
                }
            }
        }
    }

    // `if (potion.hasEffects()) onHitAsPotion(...)`
    if contents.has_effects() {
        if is_lingering {
            let spawn_pos = if let Some(pslot) = hit.hit_player {
                h.player_info_for_potion(pslot)
                    .filter(|&(_, pdim, _, _)| pdim == dim)
                    .map_or(hit.hit_pos, |(_, _, p, _)| p)
            } else if let Some(midx) = hit.hit_mob {
                h.entities().list.get(midx).map_or(hit.hit_pos, |e| e.pos)
            } else {
                hit.hit_pos
            };
            let owner_uuid = h.player_slot_of(hit.owner_eid).and_then(|s| h.player_uuid(s));
            let cloud = AreaEffectCloudState::lingering(contents.clone(), duration_scale, hit.owner_eid, owner_uuid);
            spawn_area_effect_cloud_in(h, dim, spawn_pos, cloud);
        } else {
            let potion_aabb = [
                hit.hit_pos[0] - 0.125,
                hit.hit_pos[1],
                hit.hit_pos[2] - 0.125,
                hit.hit_pos[0] + 0.125,
                hit.hit_pos[1] + 0.25,
                hit.hit_pos[2] + 0.125,
            ];
            let margin = (((hit.age - 2) as f32) / 20.0).clamp(0.0, 0.3) as f64;
            let mut effects_buf = Vec::new();
            contents.collect_scaled(1.0, &mut effects_buf);

            for pslot in 0..h.player_count() {
                if let Some((_, pdim, ppos, _)) = h.player_info_for_potion(pslot) {
                    if pdim != dim {
                        continue;
                    }
                    let ebb = inflate_aabb(player_aabb(ppos), margin, margin, margin);
                    let d2 = aabb_distance_sq(potion_aabb, ebb);
                    if d2 < 16.0 {
                        let scale = 1.0 - d2.sqrt() / 4.0;
                        for &eff in &effects_buf {
                            apply_resolved_to_player(h, pslot, eff, hit.owner_eid, hit.hit_pos, scale, Some(scale), duration_scale);
                        }
                    }
                }
            }

            let mut mob_eids = Vec::new();
            spatial_grid.for_each_in_radius(dim, hit.hit_pos, 4.5 + margin, u64::MAX, 0, |s, _| mob_eids.push(s.eid));
            for meid in mob_eids {
                let Some(si) = h.entities().slot_of(meid) else { continue };
                let ebb = {
                    let e = &h.entities().list[si];
                    if e.removed {
                        continue;
                    }
                    inflate_aabb(mob_aabb(e), margin, margin, margin)
                };
                let d2 = aabb_distance_sq(potion_aabb, ebb);
                if d2 < 16.0 {
                    let scale = 1.0 - d2.sqrt() / 4.0;
                    for &eff in &effects_buf {
                        apply_resolved_to_mob(h, meid, eff, hit.owner_eid, hit.hit_pos, scale, Some(scale), duration_scale);
                    }
                }
            }
        }
    }

    let bp = BlockPos::new(
        hit.hit_pos[0].floor() as i32,
        hit.hit_pos[1].floor() as i32,
        hit.hit_pos[2].floor() as i32,
    );
    let color = contents.color();
    if contents.has_instant_effects() {
        h.send_level_event_chunk_in(dim, 2007, bp, color);
        h.send_level_event_chunk_in(dim, 1054, bp, 0);
    } else {
        h.send_level_event_chunk_in(dim, 2002, bp, color);
        h.send_level_event_chunk_in(dim, 1053, bp, 0);
    }
}

pub(super) fn spawn_area_effect_cloud<H: EffectHost>(h: &mut H, pos: [f64; 3], cloud: AreaEffectCloudState) -> i32 {
    spawn_area_effect_cloud_in(h, rine_world::DimensionId::Overworld, pos, cloud)
}

pub(super) fn spawn_area_effect_cloud_in<H: EffectHost>(
    h: &mut H,
    dim: rine_world::DimensionId,
    pos: [f64; 3],
    cloud: AreaEffectCloudState,
) -> i32 {
    let eid = h.alloc_eid();
    let ty = rine_data::get().entities.id("area_effect_cloud").map_or(0, |v| v as u16);
    let mut e = Ent::new(eid, Uuid::new_v4(), ty, Kind::AreaEffectCloud(Box::new(cloud)), pos, [0.0; 3]);
    e.dim = dim;
    e.no_gravity = true;
    h.entities_mut().spawn(e);
    eid
}

/// Vanilla `AreaEffectCloud.serverTick` application pass on main thread.
pub(super) fn apply_area_cloud_pulse<H: EffectHost>(h: &mut H, pulse: AreaCloudPulse, spatial_grid: &MobSpatialGrid) {
    let (dim, age, owner_eid, mut effects_buf) = {
        let Some(si) = h.entities().slot_of(pulse.eid) else { return };
        let e = &h.entities().list[si];
        if e.removed {
            return;
        }
        let Kind::AreaEffectCloud(cloud) = &e.kind else { return };
        if !cloud.potion.has_effects() {
            return;
        }
        let mut buf = Vec::new();
        cloud.potion.collect_scaled(cloud.duration_scale, &mut buf);
        (e.dim, e.age, cloud.owner_eid, buf)
    };
    if effects_buf.is_empty() {
        return;
    }
    let r = pulse.radius as f64;
    let r2 = r * r;
    let cloud_aabb = [
        pulse.pos[0] - r,
        pulse.pos[1],
        pulse.pos[2] - r,
        pulse.pos[0] + r,
        pulse.pos[1] + 0.5,
        pulse.pos[2] + r,
    ];

    // Players
    for pslot in 0..h.player_count() {
        let Some((peid, pdim, ppos, _)) = h.player_info_for_potion(pslot) else { continue };
        if pdim != dim {
            continue;
        }
        let already = h
            .entities()
            .get(pulse.eid)
            .is_some_and(|e| matches!(&e.kind, Kind::AreaEffectCloud(c) if !e.removed && c.is_victim(peid)));
        if already {
            continue;
        }
        if !aabb_intersects(cloud_aabb, player_aabb(ppos)) {
            continue;
        }
        let dx = ppos[0] - pulse.pos[0];
        let dz = ppos[2] - pulse.pos[2];
        if dx * dx + dz * dz > r2 {
            continue;
        }
        let Some((still_alive, meta_pkt)) = apply_cloud_victim_state(h, pulse.eid, age, peid) else {
            return;
        };
        if let Some(pkt) = meta_pkt {
            h.entities_mut().extra.push((pulse.eid, pkt));
        }
        for &eff in &effects_buf {
            apply_resolved_to_player(h, pslot, eff, owner_eid, pulse.pos, 0.5, None, 1.0);
        }
        if !still_alive {
            mark_entity_removed(h, pulse.eid);
            return;
        }
    }

    // Mobs
    let mut mob_eids = Vec::new();
    spatial_grid.for_each_in_radius(dim, pulse.pos, r + 1.5, u64::MAX, 0, |s, _| mob_eids.push(s.eid));
    for meid in mob_eids {
        let Some(si) = h.entities().slot_of(meid) else { continue };
        let (mpos, mbb, mname, is_undead) = {
            let e = &h.entities().list[si];
            if e.removed {
                continue;
            }
            let Kind::Mob(m) = &e.kind else { continue };
            if m.dead || m.health <= 0.0 {
                continue;
            }
            let mn = rine_data::get().entities.list.get(e.ty as usize).map_or("", |t| t.name.as_str());
            let und = (profile(e.ty).role_mask & ROLE_UNDEAD) != 0 && mn != "giant";
            (e.pos, mob_aabb(e), mn, und)
        };
        let already = h
            .entities()
            .get(pulse.eid)
            .is_some_and(|e| matches!(&e.kind, Kind::AreaEffectCloud(c) if !e.removed && c.is_victim(meid)));
        if already || !aabb_intersects(cloud_aabb, mbb) {
            continue;
        }
        let dx = mpos[0] - pulse.pos[0];
        let dz = mpos[2] - pulse.pos[2];
        if dx * dx + dz * dz > r2 {
            continue;
        }
        if !effects_buf.iter().any(|eff| can_mob_be_affected(mname, is_undead, eff.effect)) {
            continue;
        }
        let Some((still_alive, meta_pkt)) = apply_cloud_victim_state(h, pulse.eid, age, meid) else {
            return;
        };
        if let Some(pkt) = meta_pkt {
            h.entities_mut().extra.push((pulse.eid, pkt));
        }
        for &eff in &effects_buf {
            apply_resolved_to_mob(h, meid, eff, owner_eid, pulse.pos, 0.5, None, 1.0);
        }
        if !still_alive {
            mark_entity_removed(h, pulse.eid);
            return;
        }
    }
    effects_buf.clear();
}

fn apply_cloud_victim_state<H: EffectHost>(h: &mut H, cloud_eid: i32, age: i32, victim_eid: i32) -> Option<(bool, Option<bytes::Bytes>)> {
    let si = h.entities().slot_of(cloud_eid)?;
    let e = h.entities_mut().list.get_mut(si)?;
    if e.removed {
        return None;
    }
    let Kind::AreaEffectCloud(cloud) = &mut e.kind else { return None };
    let (alive, dirty_radius) = cloud.on_apply_victim(age, victim_eid);
    let pkt = dirty_radius.map(|r| crate::out::frame(crate::out::Meta::new(cloud_eid).float(8, r).finish()));
    Some((alive, pkt))
}

fn mark_entity_removed<H: EffectHost>(h: &mut H, eid: i32) {
    if let Some(si) = h.entities().slot_of(eid) {
        if let Some(e) = h.entities_mut().list.get_mut(si) {
            e.removed = true;
        }
    }
}

/// Vanilla `SpectralArrow.doPostHurtEffects` & `Arrow.doPostHurtEffects`.
pub(super) fn apply_arrow_effects_player<H: EffectHost>(
    h: &mut H,
    pslot: usize,
    kind: ArrowKind,
    arrow_eid: i32,
    owner_eid: i32,
    pos: [f64; 3],
) {
    match kind {
        ArrowKind::Spectral => {
            h.apply_effect_player(pslot, "minecraft:glowing", 200, 0, false, true, true);
        }
        ArrowKind::Tipped(pr) => {
            let contents = pr.resolve(h.entities().custom_potions.get(&arrow_eid));
            let mut buf = Vec::new();
            contents.collect_scaled(pr.duration_scale(), &mut buf);
            for eff in buf {
                apply_resolved_to_player(h, pslot, eff, owner_eid, pos, 1.0, None, 1.0);
            }
        }
        _ => {}
    }
}

pub(super) fn apply_arrow_effects_mob<H: EffectHost>(
    h: &mut H,
    midx: usize,
    kind: ArrowKind,
    arrow_eid: i32,
    owner_eid: i32,
    pos: [f64; 3],
) {
    let Some(meid) = h.entities().list.get(midx).map(|e| e.eid) else { return };
    match kind {
        ArrowKind::Spectral => {
            if let Some(e) = h.entities_mut().list.get_mut(midx) {
                if let Kind::Mob(m) = &mut e.kind {
                    m.add_effect(EFF_GLOWING, 200, 0);
                }
            }
        }
        ArrowKind::Tipped(pr) => {
            let contents = pr.resolve(h.entities().custom_potions.get(&arrow_eid));
            let mut buf = Vec::new();
            contents.collect_scaled(pr.duration_scale(), &mut buf);
            for eff in buf {
                apply_resolved_to_mob(h, meid, eff, owner_eid, pos, 1.0, None, 1.0);
            }
        }
        _ => {}
    }
}

/// Vanilla `InfestedMobEffect.onMobHurt`: spawns 1-2 silverfish near hurt mob.
pub(crate) fn spawn_infested_silverfish<H: EffectHost>(h: &mut H, dim: rine_world::DimensionId, mob_pos: [f64; 3], count: u8, seed: &mut u64) {
    let Some(sf_ty) = rine_data::get().entities.id("silverfish").map(|v| v as u16) else { return };
    for _ in 0..count {
        let sx = mob_pos[0];
        let sy = mob_pos[1] + 0.5;
        let sz = mob_pos[2];
        let sid = h.spawn_mob_in_dim(dim, sf_ty, [sx, sy, sz]);
        if let Some(si) = h.entities().slot_of(sid) {
            let angle = (rand_f64(*seed) * std::f64::consts::PI - std::f64::consts::FRAC_PI_2) as f32;
            *seed = seed.wrapping_add(1);
            let yaw = rand_f64(*seed) as f32 * 360.0;
            *seed = seed.wrapping_add(1);
            let e = &mut h.entities_mut().list[si];
            e.rot[0] = yaw;
            e.vel = [angle.sin() as f64 * 0.3, 0.45, angle.cos() as f64 * 0.3];
        }
        h.sound_near_dim(dim, "minecraft:entity.silverfish.hurt", 6, mob_pos, 1.0, 1.0);
    }
}

/// Vanilla `OozingMobEffect`, `WeavingMobEffect`, and `WindChargedMobEffect` on mob death.
pub(super) fn apply_mob_death_effects<H: EffectHost>(
    h: &mut H,
    mob_eid: i32,
    pos: [f64; 3],
    seed: &mut u64,
) {
    let (dim, has_oozing, has_weaving, has_wind) = {
        let Some(si) = h.entities().slot_of(mob_eid) else { return };
        let Some(e) = h.entities().list.get(si) else { return };
        let Kind::Mob(m) = &e.kind else { return };
        (
            e.dim,
            m.has_effect(EFF_OOZING),
            m.has_effect(EFF_WEAVING),
            m.has_effect(EFF_WIND_CHARGED),
        )
    };

    if has_oozing {
        if let Some(slime_ty) = rine_data::get().entities.id("slime").map(|v| v as u16) {
            let max_cram = h.rule_int("max_entity_cramming");
            let to_spawn = if max_cram < 1 {
                2
            } else {
                let mut nearby = 0i32;
                for e in &h.entities().list {
                    if !e.removed && e.dim == dim && e.eid != mob_eid && e.ty == slime_ty {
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
                let sid = h.spawn_mob_in_dim(dim, slime_ty, [pos[0], pos[1] + 0.5, pos[2]]);
                if let Some(si) = h.entities().slot_of(sid) {
                    let yaw = rand_f64(*seed) as f32 * 360.0;
                    *seed = seed.wrapping_add(1);
                    h.entities_mut().list[si].rot[0] = yaw;
                    if let Kind::Mob(cm) = &mut h.entities_mut().list[si].kind {
                        cm.set_slime_size(2);
                    }
                }
            }
        }
    }

    if has_weaving && h.rule_bool("mob_griefing") {
        let lut = block_lut();
        if lut.cobweb_state != 0 {
            let max_webs = 2 + next_int(seed, 2);
            let ox = pos[0].floor() as i32;
            let oy = pos[1].floor() as i32;
            let oz = pos[2].floor() as i32;
            let mut placed = 0i32;
            for _ in 0..15 {
                if placed >= max_webs {
                    break;
                }
                let bx = ox + next_int(seed, 3) - 1;
                let by = oy + next_int(seed, 3) - 1;
                let bz = oz + next_int(seed, 3) - 1;
                let cur = h.world_block_in(dim, bx, by, bz);
                let below = h.world_block_in(dim, bx, by - 1, bz);
                if lut.replaceable.get(cur as usize).copied().unwrap_or(false)
                    && lut.sturdy_below.get(below as usize).copied().unwrap_or(false)
                {
                    let bp = BlockPos::new(bx, by, bz);
                    h.set_block_in(dim, bp, lut.cobweb_state);
                    h.send_level_event_chunk_in(dim, 3018, bp, 0);
                    placed += 1;
                }
            }
        }
    }

    if has_wind {
        let radius = 3.0 + rand_f64(*seed) as f32 * 2.0;
        *seed = seed.wrapping_add(1);
        let p_rad = radius as f64;
        for pslot in 0..h.player_count() {
            if let Some(ppos) = h.player_pos_in_dim_if_vulnerable(pslot, dim) {
                let (dx, dy, dz) = (ppos[0] - pos[0], ppos[1] + 0.5 - pos[1], ppos[2] - pos[2]);
                let dist = (dx * dx + dy * dy + dz * dz).sqrt();
                if dist <= p_rad {
                    let inv = 1.0 / dist.max(0.1);
                    let str_k = (1.0 - dist / p_rad) * 1.22;
                    h.knock_player(pslot, [dx * inv * str_k, (dy * inv * str_k).max(0.5), dz * inv * str_k]);
                }
            }
        }
        h.sound_near_dim(dim, "minecraft:entity.breeze.wind_burst", 7, pos, 1.0, 1.0);
    }
}
