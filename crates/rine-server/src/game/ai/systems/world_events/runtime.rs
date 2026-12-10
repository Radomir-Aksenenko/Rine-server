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
    fn is_in_swamp_hut(&self, pos: BlockPos) -> bool { self.h.is_in_swamp_hut_overworld(pos) }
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
    fn effective_difficulty_at(&self, pos: BlockPos) -> f32 {
        self.h.local_difficulty_effective(DimensionId::Overworld, pos)
    }
    fn players(&self) -> &[SpawnerPlayer] { &self.players }
}

/// Runs once per server tick to drive live Vibrations, Raids, and Overworld Custom Spawners.
pub fn tick_world_events<H: EffectHost>(h: &mut H) {
    let mut we = std::mem::take(&mut h.entities_mut().world_events);
    let tick = h.tick_now();

    // 0. Keep Warden & Allay dynamic vibration listeners synced to live entity positions.
    {
        let ents_data = &rine_data::get().entities;
        let warden_ty = ents_data.id("warden").map_or(u16::MAX, |v| v as u16);
        let allay_ty = ents_data.id("allay").map_or(u16::MAX, |v| v as u16);
        for e in &h.entities().list {
            let kind = if e.ty == warden_ty {
                Some(super::super::super::behaviors::brain::VibrationListenerKind::Warden)
            } else if e.ty == allay_ty {
                Some(super::super::super::behaviors::brain::VibrationListenerKind::Allay)
            } else {
                None
            };
            if let Some(k) = kind {
                if e.removed {
                    we.unregister_vibration_listener(e.eid);
                } else {
                    we.register_vibration_listener(e.eid, e.dim, e.pos, k);
                }
            }
        }
    }

    // 1. Deliver arrived sculk/warden/allay vibrations
    let delivered: Vec<_> = we.tick_vibrations(tick as i64).to_vec();
    for dv in delivered {
        if let Some(si) = h.entities().slot_of(dv.listener_eid) {
            if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
                m.behavior.warden_on_vibration(&dv.info);
                if dv.info.event == super::super::super::behaviors::brain::GameEvent::NoteBlockPlay {
                    m.behavior.allay_set_noteblock([
                        dv.info.pos[0].floor() as i32,
                        dv.info.pos[1].floor() as i32,
                        dv.info.pos[2].floor() as i32,
                    ]);
                }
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

#[cfg(test)]
mod phase1_2_tests {
    use super::*;
    use crate::game::entity::ai::behaviors::brain::{GameEvent, GameEventContext};
    use crate::game::entity::ai::misc_ent::UtilityKind;
    use crate::game::entity::ai::mobs::block_step_sound;
    use crate::game::entity::ai::sense::{PlayerIndex, PlayerSnap};
    use crate::game::entity::ai::spatial::MobSpatialGrid;
    use crate::game::entity::ai::systems::effects::{apply_all_fx, EntityFx};
    use crate::game::entity::ai::MobState;
    use crate::game::entity::{Ent, Entities, Kind};
    use crate::game::projectile::{ArrowKind, SpecialProjOut, ThrowableHit, ThrowableKind};
    use crate::stack::Stack;
    use rine_protocol::BlockPos;
    use rine_world::DimensionId;
    use uuid::Uuid;

    struct MockHost {
        entities: Entities,
        tick: u64,
        next_eid: i32,
        destroyed_crystals: Vec<(DimensionId, i32, [f64; 3])>,
        sounds: Vec<(DimensionId, String, [f64; 3])>,
        level_events: Vec<(DimensionId, i32, BlockPos, i32)>,
        in_swamp_hut: bool,
        local_diff: f32,
    }

    impl MockHost {
        fn new() -> Self {
            Self {
                entities: Entities::default(),
                tick: 100,
                next_eid: 1000,
                destroyed_crystals: Vec::new(),
                sounds: Vec::new(),
                level_events: Vec::new(),
                in_swamp_hut: false,
                local_diff: 2.75,
            }
        }
    }

    impl EffectHost for MockHost {
        fn entities(&self) -> &Entities { &self.entities }
        fn entities_mut(&mut self) -> &mut Entities { &mut self.entities }
        fn alloc_eid(&mut self) -> i32 { self.next_eid += 1; self.next_eid }
        fn tick_now(&self) -> u64 { self.tick }
        fn difficulty(&self) -> u8 { 2 }
        fn rule_bool(&self, _name: &str) -> bool { true }
        fn rule_int(&self, _name: &str) -> i32 { 24 }
        fn is_invulnerable(&self, _eid: i32) -> bool { false }
        fn register_meta(&mut self, _eid: i32) {}
        fn world_block(&self, _x: i32, _y: i32, _z: i32) -> u16 { 0 }
        fn set_block(&mut self, _pos: BlockPos, _st: u16) {}
        fn send_level_event_chunk(&mut self, _ev: i32, _pos: BlockPos, _data: i32) {}
        fn broadcast_entity_damage(&mut self, _eid: i32, _cause: &str, _attacker_eid: Option<i32>) {}
        fn player_slot_of(&self, _eid: i32) -> Option<usize> { None }
        fn player_count(&self) -> usize { 0 }
        fn player_pos_if_vulnerable(&self, _slot: usize) -> Option<[f64; 3]> { None }
        fn player_pose_if_alive(&self, _slot: usize) -> Option<([f64; 3], f32, f32)> { None }
        fn player_info_for_potion(&self, _slot: usize) -> Option<(i32, [f64; 3], bool)> { None }
        fn player_uuid(&self, _slot: usize) -> Option<Uuid> { None }
        fn extinguish_player(&mut self, _slot: usize) {}
        fn heal_player(&mut self, _slot: usize, _amt: f32) {}
        fn feed_player(&mut self, _slot: usize, _nutrition: i32, _sat_mod: f32) {}
        fn apply_effect_player(&mut self, _slot: usize, _id: &'static str, _dur: i32, _amp: i32, _amb: bool, _vis: bool, _icon: bool) {}
        fn teleport_player(&mut self, _slot: usize, _pos: [f64; 3], _yaw: f32, _pitch: f32) {}
        fn damage_player(&mut self, _slot: usize, _dmg: f32, _cause: &'static str) {}
        fn damage_player_from_mob(&mut self, _slot: usize, _dmg: f32, _mob_eid: i32, _mob_pos: [f64; 3]) -> bool { true }
        fn damage_player_from_indirect_magic(&mut self, _slot: usize, _dmg: f32, _mob_eid: i32, _mob_pos: [f64; 3]) -> bool { false }
        fn damage_player_from_proj(&mut self, _slot: usize, _dmg: f32, _owner_eid: i32, _pos: [f64; 3]) -> bool { false }
        fn damage_player_from_proj_ex(&mut self, _slot: usize, _dmg: f32, _cause: &'static str, _s: i32, _d: i32, _pos: [f64; 3]) -> bool { false }
        fn damage_player_from_sonic_boom(&mut self, _slot: usize, _dmg: f32, _w: i32, _p: [f64; 3]) -> bool { false }
        fn on_wind_charge_player_knock(&mut self, _slot: usize, _pos: [f64; 3]) {}
        fn apply_elder_guardian_effect(&mut self, _dim: DimensionId, _pos: [f64; 3], _silent: bool) {}
        fn damage_player_from_thorns(&mut self, _slot: usize, _dmg: f32, _s: i32, _p: [f64; 3]) {}
        fn trigger_player_thorns(&mut self, _slot: usize, _attacker_eid: i32) {}
        fn ignite_player_from_attack(&mut self, _slot: usize, _lvl: u8) {}
        fn spawn_mob_at(&mut self, _ty: u16, _pos: [f64; 3]) -> i32 { 0 }
        fn hurt_mob_idx(&mut self, _midx: usize, _dmg: f32, _cause: &'static str, _o: i32, _fp: Option<[f64; 3]>) -> bool { false }
        fn hurt_mob_eid(&mut self, _eid: i32, _dmg: f32, _cause: &'static str, _a: Option<i32>, _fp: Option<[f64; 3]>) {}
        fn process_blasts(&mut self, _blasts: Vec<[f64; 3]>) {}
        fn send_level_event_global(&mut self, _ev: i32, _pos: BlockPos, _data: i32) {}
        fn boost_player_elytra(&mut self, _slot: usize) {}
        fn knock_player(&mut self, _slot: usize, _dv: [f64; 3]) {}
        fn apply_splash_effect_player(&mut self, _slot: usize, _code: u8, _mult: f32) {}
        fn send_entity_event_to_player(&mut self, _slot: usize, _eid: i32, _ev: i8) {}
        fn clear_player_fishing_bobber(&mut self, _slot: usize, _eid: i32) {}
        fn spawn_item_in(&mut self, _dim: DimensionId, _pos: [f64; 3], _vel: [f64; 3], _stack: Stack, _delay: i32) {}
        fn spawn_xp_in(&mut self, _dim: DimensionId, _pos: [f64; 3], _amt: i32, _seed: u64) {}
        fn broadcast_entity_event_trackers(&mut self, _eid: i32, _ev: i8) {}
        fn sound_near_dim(&mut self, dim: DimensionId, sound: &str, _cat: i32, pos: [f64; 3], _vol: f32, _pitch: f32) {
            self.sounds.push((dim, sound.to_string(), pos));
        }
        fn custom_name_nbt(&self, _eid: i32) -> Option<rine_protocol::nbt::Tag> { None }
        fn notify_comparators(&mut self, _dim: DimensionId, _pos: BlockPos) {}
        fn day_time(&self) -> i64 { 0 }
        fn world_block_in(&self, _dim: DimensionId, _x: i32, _y: i32, _z: i32) -> u16 { 0 }
        fn set_block_in(&mut self, _dim: DimensionId, _pos: BlockPos, _st: u16) {}
        fn send_level_event_chunk_in(&mut self, dim: DimensionId, ev: i32, pos: BlockPos, data: i32) {
            self.level_events.push((dim, ev, pos, data));
        }
        fn locate_structure_2d(&self, _dim: DimensionId, _origin: [f64; 3], _query: &str) -> Option<(i32, i32)> { None }
        fn refresh_merchant_offers(&mut self, _eid: i32) {}
        fn apply_lightning_strike_blocks(&mut self, _dim: DimensionId, _pos: [f64; 3], _i: bool, _v: bool, _f: Option<usize>, _s: u64) {}
        fn ignite_player_lightning(&mut self, _slot: usize) {}
        fn player_pos_in_dim_if_vulnerable(&self, _slot: usize, _dim: DimensionId) -> Option<[f64; 3]> { None }
        fn spawn_lightning_bolt(&mut self, _dim: DimensionId, _pos: [f64; 3], _v: bool) -> i32 { 0 }
        fn spawn_mob_in_dim(&mut self, _dim: DimensionId, _ty: u16, _pos: [f64; 3]) -> i32 { 0 }
        fn on_player_hurt_mob_proj(&mut self, _o: i32, _t: u16, _k: ArrowKind, _d: f32) {}
        fn on_projectile_block_hit(&mut self, _dim: DimensionId, _pos: BlockPos, _face: u8, _hp: [f64; 3], _a: bool) -> bool { false }
        fn send_near_dim(&mut self, _dim: DimensionId, _pos: [f64; 3], _range: f64, _frame: &bytes::Bytes) {}
        fn on_end_crystal_destroyed(&mut self, dim: DimensionId, eid: i32, pos: [f64; 3]) {
            self.destroyed_crystals.push((dim, eid, pos));
        }
        fn process_mob_blasts_in(&mut self, _dim: DimensionId, _blasts: Vec<[f64; 3]>, _power: f32, _wd: bool) {}
        fn is_in_swamp_hut_overworld(&self, _pos: BlockPos) -> bool { self.in_swamp_hut }
        fn local_difficulty_effective(&self, _dim: DimensionId, _pos: BlockPos) -> f32 { self.local_diff }
    }

    #[test]
    fn phase1_2_crystals_warden_allay_swamp_hut_swing_eye_shatter_and_steps() {
        rine_data::init();
        let ents_data = &rine_data::get().entities;
        let crystal_ty = ents_data.id("end_crystal").unwrap() as u16;
        let warden_ty = ents_data.id("warden").unwrap() as u16;
        let allay_ty = ents_data.id("allay").unwrap() as u16;

        let mut h = MockHost::new();

        // 1. EndCrystal shot by arrow & snowball triggers destruction + explosion callback.
        let mut c1 = Ent::new(10, Uuid::nil(), crystal_ty, Kind::Utility(UtilityKind::EndCrystal { show_bottom: true, beam_target: None }), [5.0, 64.0, 0.0], [0.0; 3]);
        c1.dim = DimensionId::End;
        let mut c2 = Ent::new(11, Uuid::nil(), crystal_ty, Kind::Utility(UtilityKind::EndCrystal { show_bottom: true, beam_target: None }), [15.0, 64.0, 0.0], [0.0; 3]);
        c2.dim = DimensionId::End;
        h.entities.spawn(c1);
        h.entities.spawn(c2);

        let grid = MobSpatialGrid::new();
        let mut fx = EntityFx::default();
        fx.arrow_hits_mob.push((0, 6.0, ArrowKind::Normal, 99, 1, [5.0, 65.0, 0.0], [1.0, 0.0, 0.0]));
        fx.throwable_hits.push(ThrowableHit {
            eid: 98, kind: ThrowableKind::Snowball, owner_eid: 1, old_pos: [14.0, 65.0, 0.0],
            hit_pos: [15.0, 65.0, 0.0], hit_player: None, hit_mob: Some(1), hit_block: None, age: 5, seed: 1,
        });
        // 2. Mob melee attack emits C_SWING_ANIMATION (`frame_swing`).
        fx.mob_attacks_player.push((0, 4.0, 777, [0.0, 64.0, 0.0]));
        // 3. Eye of Ender shatter (`survive == false`) emits `entity.ender_eye.death` + LevelEvent 2003.
        fx.special_outs.push((DimensionId::Overworld, SpecialProjOut::EyeDrop { pos: [12.5, 70.0, -4.5], survive: false }));

        apply_all_fx(&mut h, fx, &grid);

        assert_eq!(h.destroyed_crystals.len(), 2, "arrow and snowball must both destroy End Crystals");
        assert!(h.entities.list[0].removed && h.entities.list[1].removed);
        assert!(h.entities.extra.iter().any(|(eid, f)| *eid == 777 && *f == crate::out::frame_swing(777, 0)), "mob melee must emit C_SWING_ANIMATION");
        assert!(h.sounds.iter().any(|(d, s, _)| *d == DimensionId::Overworld && s == "minecraft:entity.ender_eye.death"), "Eye shatter must play ender_eye.death");
        assert!(h.level_events.iter().any(|(d, ev, _, _)| *d == DimensionId::Overworld && *ev == 2003), "Eye shatter must send LevelEvent 2003");

        // 4. Warden emerging + Warden/Allay vibration listener registration & delivery.
        let mut w_state = MobState::new(warden_ty);
        w_state.behavior.warden_start_emerging();
        assert!(w_state.behavior.warden_is_emerging());
        let w_ent = Ent::new(50, Uuid::nil(), warden_ty, Kind::Mob(Box::new(w_state)), [0.5, 64.0, 0.5], [0.0; 3]);
        let a_ent = Ent::new(51, Uuid::nil(), allay_ty, Kind::Mob(Box::new(MobState::new(allay_ty))), [0.5, 64.0, 0.5], [0.0; 3]);
        h.entities.spawn(w_ent);
        h.entities.spawn(a_ent);
        tick_world_events(&mut h);
        assert!(h.entities.world_events.has_vibration_listeners());

        let player_uuid = Uuid::from_u128(0xABCD);
        let accepted = h.entities.world_events.emit_game_event(
            h.tick as i64,
            DimensionId::Overworld,
            [3.5, 64.0, 0.5],
            GameEvent::NoteBlockPlay,
            GameEventContext { source_uuid: Some(player_uuid), ..Default::default() },
            |_, _, _| 0,
        );
        assert_eq!(accepted, 2, "both Warden and Allay must accept NoteBlockPlay vibration");

        // 5. HostSpawnerView delegates swamp hut & local difficulty.
        h.in_swamp_hut = true;
        h.local_diff = 3.25;
        let view = HostSpawnerView { h: &h, players: Vec::new() };
        assert!(view.is_in_swamp_hut(BlockPos::new(0, 64, 0)));
        assert_eq!(view.effective_difficulty_at(BlockPos::new(0, 64, 0)), 3.25);

        // 6. Server-side O(1) block_step_sound LUT.
        let blocks = &rine_data::get().blocks;
        assert_eq!(block_step_sound(0), None);
        assert_eq!(block_step_sound(blocks.default_state("stone")), Some("minecraft:block.stone.step"));
        assert_eq!(block_step_sound(blocks.default_state("grass_block")), Some("minecraft:block.grass.step"));
        assert_eq!(block_step_sound(blocks.default_state("oak_planks")), Some("minecraft:block.wood.step"));
        assert_eq!(block_step_sound(blocks.default_state("sand")), Some("minecraft:block.sand.step"));
        assert_eq!(block_step_sound(blocks.default_state("white_wool")), Some("minecraft:block.wool.step"));
        assert_eq!(block_step_sound(blocks.default_state("sculk")), Some("minecraft:block.sculk.step"));

        // 7. PlayerIndex cross-dimension isolation.
        let pidx = PlayerIndex::from_snaps(vec![PlayerSnap {
            slot: 0, eid: 42, uuid: player_uuid, pos: [2.0, 64.0, 2.0], eye_y: 65.62,
            look_dir: [-1.0, 0.0, 0.0], width: 0.6, gamemode: 0, dead: false,
            held_main: rine_data::get().items.by_name("wheat").unwrap().id, held_off: 0,
            dim: DimensionId::Nether, wearing_gold: false, wearing_pumpkin: false, invisible: false,
            armor_cover: 0.0, head_stack: Stack::EMPTY, sprinting: true, sneaking: false,
            swimming: true, sleeping: false, last_hurt_by_eid: None, last_hurt_by_ts: 0,
            last_hurt_by_no_retaliate: false, last_hurt_target_eid: None, last_hurt_target_ts: 0,
        }]);
        assert!(pidx.nearest_player(DimensionId::Overworld, [2.0, 64.0, 2.0], 16.0, true).is_none());
        assert!(pidx.nearest_player(DimensionId::Nether, [2.0, 64.0, 2.0], 16.0, true).is_some());
        assert!(pidx.nearest_any_player_d2(DimensionId::Overworld, [2.0, 64.0, 2.0]).is_none());
        assert!(pidx.nearest_swimming_player(DimensionId::Overworld, [2.0, 64.0, 2.0], 16.0).is_none());
        assert!(!pidx.any_scary_to_armadillo(DimensionId::Overworld, [2.0, 64.0, 2.0]));
        assert!(pidx.any_scary_to_armadillo(DimensionId::Nether, [2.0, 64.0, 2.0]));
    }
}
