//! Deterministic main-thread runtime wiring for `WorldEventsState` (Raids, Custom Spawners,
//! Vibrations) and `LeashManager` using static zero-cost `<H: EffectHost>` dispatch.

use super::super::super::path_type::{table, PT_SOLID};
use super::super::riding::leash::LeashTickOut;
use super::super::EffectHost;
use super::{
    CustomSpawnCmd, CustomSpawnerView, LiveRaiderInfo, RaidPlayerInfo, RaidTickEffects, SpawnerPlayer,
    WorldEventsState,
};
use crate::game::entity::Kind;
use crate::stack::Stack;
use ahash::AHashMap;
use rine_protocol::BlockPos;
use rine_world::DimensionId;

/// Ticks all active entity leashes (`LeashManager::tick`): elastic pull, snap at >12 blocks,
/// fence survival, `C_SET_ENTITY_LINK` unlink packets, lead item drops, and empty knot cleanup.
pub fn tick_leashes<H: EffectHost>(h: &mut H) {
    let mut leashes = std::mem::take(&mut h.entities_mut().leashes);
    let entity_drops = h.rule_bool("entity_drops");
    let mut out = LeashTickOut::default();
    leashes.tick(
        entity_drops,
        |eid| {
            if let Some(e) = h.entities().get(eid) {
                if !e.removed {
                    return Some((e.dim, e.pos, e.size().0));
                }
            }
            if let Some(pslot) = h.player_slot_of(eid) {
                if let Some((ppos, _, _)) = h.player_pose_if_alive(pslot) {
                    // Resolve player's dimension via dimension check (defaults to Overworld).
                    let dim = [DimensionId::Overworld, DimensionId::Nether, DimensionId::End]
                        .into_iter()
                        .find(|&d| h.player_pos_in_dim_if_vulnerable(pslot, d).is_some())
                        .unwrap_or(DimensionId::Overworld);
                    return Some((dim, ppos, 0.6));
                }
            }
            None
        },
        |dim, bp| h.world_block_in(dim, bp.x, bp.y, bp.z),
        &mut out,
    );
    h.entities_mut().leashes = leashes;

    for (eid, dv) in out.impulses {
        if let Some(si) = h.entities().slot_of(eid) {
            let e = &mut h.entities_mut().list[si];
            e.vel[0] += dv[0];
            e.vel[1] += dv[1];
            e.vel[2] += dv[2];
        }
    }
    if !out.link_packets.is_empty() {
        h.entities_mut().extra.extend(out.link_packets);
    }
    for keid in out.empty_knots {
        if let Some(si) = h.entities().slot_of(keid) {
            h.entities_mut().list[si].removed = true;
        }
    }
    if !out.broken.is_empty() {
        let lead_id = rine_data::get().items.by_name("lead").map_or(0, |i| i.id);
        for (_eid, dim, pos, drop_lead) in out.broken {
            if drop_lead && lead_id != 0 {
                h.spawn_item_in(dim, [pos[0], pos[1] + 0.5, pos[2]], [0.0, 0.2, 0.0], Stack::new(lead_id, 1), 10);
            }
            h.sound_near_dim(dim, "minecraft:entity.leash_knot.break", 7, pos, 1.0, 1.0);
        }
    }
}

struct HostSpawnerView<'a, H: EffectHost> {
    h: &'a H,
    players: Vec<SpawnerPlayer>,
}

impl<H: EffectHost> CustomSpawnerView for HostSpawnerView<'_, H> {
    fn rule_bool(&self, name: &str) -> bool { self.h.rule_bool(name) }
    fn difficulty(&self) -> u8 { self.h.difficulty() }
    fn day_time(&self) -> i64 { self.h.day_time() }
    fn sky_darken(&self) -> u8 {
        let frac = ((self.h.day_time().rem_euclid(24000) as f64) / 24000.0 - 0.25).rem_euclid(1.0);
        let celestial = (frac * std::f64::consts::TAU).cos().clamp(-0.25, 0.25);
        let brightness = (0.5 + 2.0 * celestial).clamp(0.0, 1.0);
        ((1.0 - brightness) * 11.0).round() as u8
    }
    fn sea_level(&self) -> i32 { 63 }
    fn can_see_sky(&self, pos: BlockPos) -> bool {
        let top = self.h.overworld_surface_y(pos.x, pos.z);
        pos.y >= top
    }
    fn height_motion_blocking_no_leaves(&self, x: i32, z: i32) -> i32 {
        self.h.overworld_surface_y(x, z)
    }
    fn has_chunks_around(&self, x: i32, z: i32, radius_blocks: i32) -> bool {
        self.h.has_overworld_chunks_around(x, z, radius_blocks)
    }
    fn is_valid_empty_spawn_block(&self, pos: BlockPos) -> bool {
        self.h.world_block_in(DimensionId::Overworld, pos.x, pos.y, pos.z) == 0
    }
    fn is_solid_ground_spawn(&self, pos: BlockPos) -> bool {
        let st = self.h.world_block_in(DimensionId::Overworld, pos.x, pos.y, pos.z);
        (table().flags(st) & PT_SOLID) != 0
    }
    fn is_mushroom_or_no_patrol_biome(&self, pos: BlockPos) -> bool {
        let b = self.h.biome_name_in(DimensionId::Overworld, pos.x, pos.y, pos.z);
        b.ends_with("mushroom_fields")
    }
    fn is_without_wandering_trader_biome(&self, pos: BlockPos) -> bool {
        let b = self.h.biome_name_in(DimensionId::Overworld, pos.x, pos.y, pos.z);
        b.ends_with("the_void")
    }
    fn is_in_swamp_hut(&self, _pos: BlockPos) -> bool { false }
    fn count_cats_in_box(&self, center: BlockPos, horiz: f64, vert: f64) -> usize {
        let cat_ty = rine_data::get().entities.id("cat").map_or(u16::MAX, |v| v as u16);
        let cx = center.x as f64 + 0.5;
        let cy = center.y as f64;
        let cz = center.z as f64 + 0.5;
        self.h
            .entities()
            .list
            .iter()
            .filter(|e| {
                !e.removed
                    && e.dim == DimensionId::Overworld
                    && e.ty == cat_ty
                    && (e.pos[0] - cx).abs() <= horiz
                    && (e.pos[1] - cy).abs() <= vert
                    && (e.pos[2] - cz).abs() <= horiz
            })
            .count()
    }
    fn effective_difficulty_at(&self, _pos: BlockPos) -> f32 {
        match self.h.difficulty() { 0 => 0.0, 1 => 0.75, 2 => 1.5, _ => 2.25 }
    }
    fn players(&self) -> &[SpawnerPlayer] { &self.players }
}

/// Runs once per server tick to drive live Vibrations, Raids, and Overworld Custom Spawners.
pub fn tick_world_events<H: EffectHost>(h: &mut H) {
    let mut we = std::mem::take(&mut h.entities_mut().world_events);
    let tick = h.tick_now();

    // 1. Deliver arrived sculk/warden vibrations
    let delivered: Vec<_> = we.tick_vibrations(tick as i64).to_vec();
    for dv in delivered {
        if let Some(si) = h.entities().slot_of(dv.listener_eid) {
            if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
                m.behavior.warden_on_vibration(&dv.info);
            }
        }
    }

    // 2. Raids: Bad Omen -> Raid Omen -> Active Raid waves, bossbars, Hero of the Village
    let active_raids = we.raids().active_count();
    if active_raids > 0 || tick % 20 == 0 {
        tick_raids_step(h, &mut we);
    }

    // 3. Overworld Custom Spawners (Phantom, Patrol, WanderingTrader + leashed TraderLlamas, Cat)
    if h.player_count() > 0 && h.rule_bool("spawn_mobs") {
        let mut sp_players = Vec::new();
        for s in 0..h.player_count() {
            if let Some(sp) = h.player_spawner_snap(s) {
                sp_players.push(sp);
            }
        }
        if !sp_players.is_empty() {
            let cmds: Vec<CustomSpawnCmd> = {
                let view = HostSpawnerView { h, players: sp_players };
                let spawn_enemies = h.difficulty() > 0 && h.rule_bool("spawn_monsters");
                we.tick_custom_spawners(&view, spawn_enemies).to_vec()
            };
            execute_custom_spawns(h, &cmds);
        }
    }

    h.entities_mut().world_events = we;
}

fn tick_raids_step<H: EffectHost>(h: &mut H, we: &mut WorldEventsState) {
    let diff = h.difficulty();
    let raids_disabled = h.rule_bool("disable_raids");
    let pcount = h.player_count();
    let mut rplayers: Vec<(usize, RaidPlayerInfo)> = Vec::new();
    for slot in 0..pcount {
        let Some(ppos) = h.player_pos_in_dim_if_vulnerable(slot, DimensionId::Overworld) else { continue };
        let Some(uuid) = h.player_uuid(slot) else { continue };
        let bad_omen_amp = h.get_player_effect_amp(slot, "minecraft:bad_omen").map(i32::from);
        let raid_omen = h.get_player_effect_rem(slot, "minecraft:raid_omen");
        let bp = BlockPos::new(ppos[0].floor() as i32, ppos[1].floor() as i32, ppos[2].floor() as i32);
        // Ensure a nearby bed block is registered as a village POI if scanned lazily.
        if (bad_omen_amp.is_some() || raid_omen.is_some()) && !we.is_village(DimensionId::Overworld, bp) {
            if let Some(bed_bp) = h.is_near_village_bed(DimensionId::Overworld, ppos) {
                let st = h.world_block_in(DimensionId::Overworld, bed_bp.x, bed_bp.y, bed_bp.z);
                we.on_block_changed(DimensionId::Overworld, bed_bp, st);
            }
        }
        rplayers.push((
            slot,
            RaidPlayerInfo { uuid, pos: bp, alive: true, spectator: false, bad_omen_amp, raid_omen },
        ));
    }

    // Bad Omen -> Raid Omen conversion & Raid Omen expiration -> Raid start
    for (slot, rp) in &rplayers {
        if let Some((dur, amp)) = we.check_bad_omen_trigger(DimensionId::Overworld, rp, diff, raids_disabled) {
            h.remove_player_effect(*slot, "minecraft:bad_omen");
            h.apply_effect_player(*slot, "minecraft:raid_omen", dur, amp, false, true, true);
            h.on_raid_advancement(*slot, false);
        }
        if let Some((amp, rem)) = rp.raid_omen {
            if rem <= 2 {
                if we.create_or_extend_raid(DimensionId::Overworld, rp.uuid, rp.pos, amp, diff, raids_disabled).is_some() {
                    h.award_custom_stat(*slot, crate::stats::custom::RAID_TRIGGER, 1);
                }
            }
        }
    }

    if !we.has_active_raids() {
        return;
    }

    let mut live_raiders: AHashMap<i32, LiveRaiderInfo> = AHashMap::new();
    for e in &h.entities().list {
        if e.dim != DimensionId::Overworld { continue; }
        if let Kind::Mob(m) = &e.kind {
            live_raiders.insert(e.eid, LiveRaiderInfo {
                eid: e.eid,
                health: m.health,
                pos: BlockPos::new(e.pos[0].floor() as i32, e.pos[1].floor() as i32, e.pos[2].floor() as i32),
                alive: !e.removed && !m.dead && m.health > 0.0,
            });
        }
    }
    let rp_slice: Vec<RaidPlayerInfo> = rplayers.iter().map(|(_, rp)| *rp).collect();
    let mut fx = RaidTickEffects::default();
    we.tick_raids(
        DimensionId::Overworld,
        diff,
        raids_disabled,
        &rp_slice,
        &live_raiders,
        |x, z| h.overworld_surface_y(x, z),
        &mut fx,
    );

    // Spawn wave raiders & register them on the raid
    let ents = &rine_data::get().entities;
    for sp in fx.spawns {
        let Some(ty) = ents.id(sp.entity_name) else { continue };
        let reid = h.spawn_mob_in_dim(DimensionId::Overworld, ty as u16, sp.pos);
        let hp = h.entities().get(reid).and_then(|e| match &e.kind {
            Kind::Mob(m) => Some(m.health),
            _ => None,
        }).unwrap_or(24.0);
        if let Some(si) = h.entities().slot_of(reid) {
            if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
                m.persistence_required = true;
                if sp.is_leader {
                    let eq = m.equip.get_or_insert_with(|| Box::new(super::super::equip::MobEquip::default()));
                    eq.set_slot(super::super::equip::SLOT_HEAD, super::ominous_banner_stack());
                }
            }
        }
        we.register_raid_member(sp.raid_id, reid, sp.wave, hp, sp.is_leader);
        if let Some(rider_name) = sp.rider_name {
            if let Some(rty) = ents.id(rider_name) {
                let rider_eid = h.spawn_mob_in_dim(DimensionId::Overworld, rty as u16, sp.pos);
                let _ = super::super::effects::mount_entity(h.entities_mut(), |_| false, rider_eid, reid);
                we.register_raid_member(sp.raid_id, rider_eid, sp.wave, 24.0, false);
            }
        }
    }
    for (_rid, hp) in fx.horn_sounds {
        h.sound_near_dim(DimensionId::Overworld, "minecraft:event.raid.horn", 7, [hp.x as f64 + 0.5, hp.y as f64, hp.z as f64 + 0.5], 64.0, 1.0);
    }
    for (puuid, frame) in fx.bossbar_packets {
        if let Some(slot) = h.player_slot_by_uuid(puuid) {
            h.send_packet_to_player(slot, &frame);
        }
    }
    for (puuid, dur, amp) in fx.hero_awards {
        if let Some(slot) = h.player_slot_by_uuid(puuid) {
            h.apply_effect_player(slot, "minecraft:hero_of_the_village", dur, amp, false, false, true);
            h.award_custom_stat(slot, crate::stats::custom::RAID_WIN, 1);
            h.on_raid_advancement(slot, true);
        }
    }
}

fn execute_custom_spawns<H: EffectHost>(h: &mut H, cmds: &[CustomSpawnCmd]) {
    let ents = &rine_data::get().entities;
    let mut last_trader: Option<(i32, uuid::Uuid)> = None;
    for cmd in cmds {
        let Some(ty) = ents.id(cmd.entity_name) else { continue };
        let eid = h.spawn_mob_in_dim(cmd.dim, ty as u16, cmd.pos);
        let euuid = h.entities().get(eid).map(|e| e.uuid);
        if let Some(si) = h.entities().slot_of(eid) {
            if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
                if cmd.persistence_required { m.persistence_required = true; }
                if cmd.force_cat_black { m.variant = 10; }
                if cmd.patrol_leader {
                    let eq = m.equip.get_or_insert_with(|| Box::new(super::super::equip::MobEquip::default()));
                    eq.set_slot(super::super::equip::SLOT_HEAD, super::ominous_banner_stack());
                }
                if let Some(dd) = cmd.despawn_delay {
                    if let Some(merch) = m.merchant.as_deref_mut() {
                        merch.despawn_delay = dd;
                    }
                }
            }
        }
        if cmd.entity_name == "wandering_trader" {
            if let Some(u) = euuid { last_trader = Some((eid, u)); }
        } else if cmd.leash_to_prev_trader {
            if let Some((teid, tuuid)) = last_trader {
                if let Some(pkt) = h.entities_mut().leashes.attach_to_entity(eid, cmd.dim, teid, Some(tuuid), false) {
                    h.entities_mut().extra.push((eid, pkt));
                }
            }
        }
    }
}
