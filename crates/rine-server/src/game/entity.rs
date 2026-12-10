//! Non-player entities. Items, primed TNT and falling blocks are simulated;
//! every other type (`Kind::Other`) exists with its vanilla type data, NBT and
//! base physics (see `entity_data`), without type-specific behaviour yet.
//!
//! Physics runs data-parallel (rayon) against an immutable world view;
//! side effects (explosions, pickups, block placement) are collected and
//! applied afterwards on the game thread. Network updates are encoded once
//! per entity per tick and fanned out by the tracker.

use super::player::max_stack;
use crate::stack::Stack;
use super::Game;
use crate::out;
use ahash::{AHashMap, AHashSet};
use bytes::{Bytes, BytesMut};
use rayon::prelude::*;
use rine_protocol::{BlockPos, Writer};
use rine_world::ChunkPos;
use std::sync::atomic::Ordering;
use std::time::Instant;
use uuid::Uuid;

#[path = "ai/mod.rs"]
pub mod ai;

pub use super::projectile::{ArrowKind, HurtingProjKind, SpecialProjKind, ThrowableKind};
use super::projectile::ArrowStepOut;

#[derive(Clone, Debug)]
pub enum Kind {
    Item { stack: Stack, pickup_delay: i32, health: i16 },
    Tnt { fuse: i32 },
    Falling { state: u16 },
    /// Simulated arrow projectile (`AbstractArrow`: arrow, spectral_arrow, trident).
    Arrow { kind: ArrowKind, owner_eid: i32, damage: f32, in_ground: bool, in_ground_time: u16, pickup: u8, crit: bool },
    /// Simulated thrown projectile (`Snowball`, `Egg`, `EnderPearl`, `ExperienceBottle`, `SplashPotion`, `LingeringPotion`, `LlamaSpit`).
    Throwable { kind: ThrowableKind, owner_eid: i32 },
    /// Simulated hurting projectile (`SmallFireball`, `LargeFireball`, `DragonFireball`, `WitherSkull`, `WindCharge`, `BreezeWindCharge`).
    HurtingProj { kind: HurtingProjKind, owner_eid: i32 },
    /// Simulated special projectile (`ShulkerBullet`, `EvokerFangs`, `FireworkRocket`, `EyeOfEnder`, `FishingBobber`).
    SpecialProj { kind: SpecialProjKind, owner_eid: i32 },
    /// Simulated boat / chest boat / raft (`AbstractBoat`).
    Boat(ai::vehicle::BoatState),
    /// Simulated minecart (`AbstractMinecart` and all 7 variants).
    Minecart(ai::vehicle::MinecartState),
    /// Simulated decoration / utility entity (`EndCrystal`, `LightningBolt`, `ArmorStand`, `ItemFrame`, `Painting`, displays, etc.).
    Utility(ai::misc_ent::UtilityKind),
    /// Simulated `AreaEffectCloud` entity (`net.minecraft.world.entity.AreaEffectCloud`).
    AreaEffectCloud(Box<crate::potion::AreaEffectCloudState>),
    /// Simulated experience orb (`ExperienceOrb`).
    XpOrb { value: i32, count: u16 },
    /// Simulated living mob with vanilla AI, pathfinding, and combat state.
    Mob(Box<ai::MobState>),
    /// Fallback non-simulated type (reserved).
    Other { living: bool },
}

#[derive(Clone, Debug)]
pub struct Ent {
    pub eid: i32,
    pub uuid: Uuid,
    /// Entity type id (registry order, `rine_data::entities`).
    pub ty: u16,
    pub kind: Kind,
    /// `[yRot, xRot]` in degrees.
    pub rot: [f32; 2],
    pub no_gravity: bool,
    pub pos: [f64; 3],
    pub dim: rine_world::DimensionId,
    pub vel: [f64; 3],
    pub on_ground: bool,
    pub age: i32,
    pub removed: bool,
    pub sent_pos: [f64; 3],
    pub sent_vel: [f64; 3],
    /// Vehicle entity ID when riding another entity (`0` if not riding).
    pub vehicle_eid: i32,
    /// Resting TNT: physics is skipped until a block under it changes or a blast
    /// pushes it. Its fuse still counts down.
    pub asleep: bool,
    /// Base synched data that differs from the defaults (custom name, flags),
    /// encoded once for every new viewer. See `entity_data::refresh_meta`.
    pub spawn_meta: Option<Bytes>,
    /// `data` of the spawn packet for types other than falling blocks.
    pub spawn_data: i32,
    /// Vanilla `Entity.portalCooldown` (300 ticks after portal travel).
    pub portal_cooldown: i32,
    /// Accumulated downward fall distance (used by `FallingBlockEntity.causeFallDamage`).
    pub fall_dist: f32,
}

const NO_SLOT: u32 = u32::MAX;

impl Ent {
    pub fn new(eid: i32, uuid: Uuid, ty: u16, mut kind: Kind, pos: [f64; 3], vel: [f64; 3]) -> Self {
        if let Kind::Mob(m) = &mut kind {
            m.reseed(eid);
        }
        Ent { eid, uuid, ty, kind, rot: [0.0; 2], no_gravity: false, pos, dim: rine_world::DimensionId::Overworld, vel, on_ground: false, age: 0, removed: false, sent_pos: pos, sent_vel: vel, vehicle_eid: 0, asleep: false, spawn_meta: None, spawn_data: 0, portal_cooldown: 0, fall_dist: 0.0 }
    }
    pub fn info(&self) -> &'static rine_data::entities::EntityType {
        &rine_data::get().entities.list[self.ty as usize]
    }
    /// `clientTrackingRange`, in chunks.
    pub fn track_range(&self) -> i32 {
        self.info().track_range
    }
    /// `(width, height)` of the bounding box (vanilla baby, slime, and `minecraft:scale` attribute scaling).
    pub fn size(&self) -> (f64, f64) {
        let t = self.info();
        if let Kind::Mob(m) = &self.kind {
            let sc = m.scale() as f64;
            if ai::mobs::profile(self.ty).archetype == ai::mobs::MobArchetype::Slime && m.slime_size > 0 {
                let s = 0.5202 * (m.slime_size as f64) * sc;
                return (s, s);
            }
            if m.is_baby {
                return (t.width as f64 * 0.5 * sc, t.height as f64 * 0.5 * sc);
            }
            return (t.width as f64 * sc, t.height as f64 * sc);
        }
        if let Kind::Utility(ai::misc_ent::UtilityKind::ArmorStand(s)) = &self.kind { return s.dimensions(); }
        (t.width as f64, t.height as f64)
    }
    pub fn chunk(&self) -> ChunkPos {
        ChunkPos::new((self.pos[0].floor() as i32) >> 4, (self.pos[2].floor() as i32) >> 4)
    }
    /// Approximate visual center (used for explosion exposure and knockback).
    pub fn mid(&self) -> [f64; 3] {
        let h = self.size().1 * 0.5;
        [self.pos[0], self.pos[1] + h, self.pos[2]]
    }
}

#[path = "entity_grid.rs"]
mod entity_grid;
pub(super) use entity_grid::{collect_chunks_near_players, MacroGridScratch};

/// Encapsulated per-entity advancement context (thrown-item attribution and piercing arrow kills).
#[derive(Default)]
pub struct EntityAdvTracker {
    item_throwers: AHashMap<i32, (u16, i32)>,
    arrow_kills: AHashMap<i32, Vec<u16>>,
}

impl EntityAdvTracker {
    #[inline]
    pub fn record_item_thrower(&mut self, item_eid: i32, thrower_ty: u16, thrower_eid: i32) {
        self.item_throwers.insert(item_eid, (thrower_ty, thrower_eid));
    }

    #[inline]
    pub fn item_thrower(&self, item_eid: i32) -> Option<(u16, i32)> {
        self.item_throwers.get(&item_eid).copied()
    }

    #[inline]
    pub fn remove_item_thrower(&mut self, item_eid: i32) {
        self.item_throwers.remove(&item_eid);
    }

    #[inline]
    pub fn record_arrow_kill(&mut self, arrow_eid: i32, victim_ty: u16) -> Vec<u16> {
        let entry = self.arrow_kills.entry(arrow_eid).or_default();
        entry.push(victim_ty);
        entry.clone()
    }

    #[inline]
    pub fn on_removed(&mut self, eid: i32) {
        self.item_throwers.remove(&eid);
        self.arrow_kills.remove(&eid);
    }
}

#[derive(Default)]
pub struct Entities {
    pub list: Vec<Ent>,
    /// Slot in `list` by entity id (ids are dense), `NO_SLOT` when absent.
    pub slot: Vec<u32>,
    /// (eid, frame) movement updates produced this tick.
    pub moves: Vec<(i32, Bytes)>,
    /// Entities removed this tick (despawned by the tracker).
    pub removed: Vec<i32>,
    /// Extra per-entity frames (metadata changes, pickups...).
    pub extra: Vec<(i32, Bytes)>,
    /// Entities spawned since the tracker last ran; their spawn packets go out
    /// right away (between ticks) instead of waiting for the periodic tracker pass.
    pub fresh: Vec<i32>,
    /// Entity ids by chunk, rebuilt on the tracker's periodic pass. Entries can
    /// be stale (an entity may have moved): the tracker checks positions.
    pub grid: AHashMap<ChunkPos, Vec<i32>>,
    /// Per-dimension, per-`MobCategory` live non-persistent mob counts for O(1) `NaturalSpawner` caps.
    pub mob_counts: [[i32; 8]; 3],
    /// Total live `Kind::Mob` entities (fast skip for push/cramming).
    pub(super) mob_total: usize,
    /// Reusable scratch buffer for `ItemIndex` across ticks.
    item_cells: Vec<([i32; 3], usize)>,
    /// Reusable scratch buffer for item merging across ticks.
    merge_scratch: Vec<usize>,
    /// Reusable scratch buffers for wakes, push/cramming, tracking, and chunk filters.
    wakes_scratch: AHashSet<[i32; 3]>,
    push_scratch: ai::push::PushScratch,
    pub(super) spawn_near_scratch: MacroGridScratch,
    pub(super) spawn_chunks: Vec<ChunkPos>,
    pub(super) spawn_pending: Vec<(u16, [f64; 3], f32)>,
    pub(super) track_scratch: super::track::TrackScratch,
    /// O(1) CSR spatial grid of alive mobs with 64-bit role bitmasks (reused every tick, zero alloc).
    pub(super) spatial_grid: ai::spatial::MobSpatialGrid,
    /// Active vehicle -> passenger EID lists (`ClientboundSetPassengersPacket`).
    pub(super) passengers: AHashMap<i32, Vec<i32>>,
    /// Reusable O(N) spatial hash scratch for stacked minecart collision physics.
    cart_grid_scratch: AHashMap<(i32, i32), Vec<usize>>,
    /// Reusable snapshot scratch for minecart collision physics.
    cart_snaps_scratch: Vec<ai::vehicle::CartSnap>,
    /// O(1) spatial index of live `ItemFrame` / `GlowItemFrame` entities.
    pub item_frames: ai::misc_ent::ItemFrameGrid,
    /// Custom potion contents/colors/names keyed by entity id (only populated when custom).
    pub custom_potions: AHashMap<i32, crate::potion::PotionContentsData>,
    /// Active `WitherBoss` `ServerBossEvent` boss bar tracker (zero cost when no Withers exist).
    pub wither_bars: ai::wither::WitherBossBarTracker,
    /// Encapsulated world-level entity systems (Raids, Custom Spawners, POI, Vibrations).
    pub world_events: ai::systems::world_events::WorldEventsState,
    /// Active entity leashes and fence knots across all dimensions.
    pub leashes: ai::systems::riding::leash::LeashManager,
    /// Per-entity advancement metadata (thrown items & piercing arrow kills).
    pub adv: EntityAdvTracker,
}

impl Entities {
    pub fn slot_of(&self, eid: i32) -> Option<usize> {
        let s = *self.slot.get(eid as usize)?;
        (s != NO_SLOT).then_some(s as usize)
    }
    pub fn get(&self, eid: i32) -> Option<&Ent> {
        self.slot_of(eid).map(|i| &self.list[i])
    }

    pub fn get_mut(&mut self, eid: i32) -> Option<&mut Ent> {
        self.slot_of(eid).map(|i| &mut self.list[i])
    }
    pub fn spawn(&mut self, e: Ent) {
        let id = e.eid as usize;
        if id >= self.slot.len() {
            self.slot.resize(id + 1, NO_SLOT);
        }
        if matches!(e.kind, Kind::Mob(_)) {
            self.mob_total += 1;
        }
        ai::spawn::on_mob_added(&mut self.mob_counts, &e);
        if let Kind::Utility(ai::misc_ent::UtilityKind::ItemFrame(f)) = &e.kind { let (a, b) = f.bounding_box(); self.item_frames.register(e.eid, e.dim, a, b); }
        else if matches!(e.kind, Kind::Utility(ai::misc_ent::UtilityKind::Painting(_))) { self.item_frames.register_painting(); }
        self.slot[id] = self.list.len() as u32;
        self.fresh.push(e.eid);
        self.list.push(e);
    }
    /// Drop removed entities. Swap-remove touches only the moved entity's slot,
    /// so the cost is one pass over the flags, not a rebuild of the index.
    fn compact(&mut self) {
        let mut i = 0;
        while i < self.list.len() {
            if self.list[i].removed {
                let e = self.list.swap_remove(i);
                if matches!(e.kind, Kind::Mob(_)) {
                    self.mob_total = self.mob_total.saturating_sub(1);
                }
                if matches!(e.kind, Kind::Utility(ai::misc_ent::UtilityKind::ItemFrame(_))) { self.item_frames.unregister(e.eid); }
                else if matches!(e.kind, Kind::Utility(ai::misc_ent::UtilityKind::Painting(_))) { self.item_frames.unregister_painting(); }
                self.passengers.remove(&e.eid);
                self.custom_potions.remove(&e.eid);
                self.adv.on_removed(e.eid);
                ai::spawn::on_mob_removed(&mut self.mob_counts, &e);
                self.removed.push(e.eid);
                self.slot[e.eid as usize] = NO_SLOT;
                if let Some(m) = self.list.get(i) {
                    self.slot[m.eid as usize] = i as u32;
                }
            } else {
                i += 1;
            }
        }
    }

    /// Vanilla `ExperienceOrb.award`: splits `amount` into orb tiers and spawns
    /// each orb at `pos` with vanilla random outward velocity.
    pub fn spawn_xp_orbs(&mut self, next_eid: &mut i32, pos: [f64; 3], amount: i32, seed: u64) {
        self.spawn_xp_orbs_in(next_eid, rine_world::DimensionId::Overworld, pos, amount, seed);
    }

    pub fn spawn_xp_orbs_in(&mut self, next_eid: &mut i32, dim: rine_world::DimensionId, pos: [f64; 3], mut amount: i32, mut seed: u64) {
        if amount <= 0 {
            return;
        }
        let ty = super::entity_data::ids().experience_orb;
        while amount > 0 {
            let val = crate::combat_data::xp_orb_split(amount);
            amount -= val;
            seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let r1 = rand_f64(seed);
            let r2 = rand_f64(seed ^ 0x5555_AAAA);
            let r3 = rand_f64(seed ^ 0xAAAA_5555);
            let vel = [(r1 * 0.2 - 0.1) * 2.0, r2 * 0.2 * 2.0, (r3 * 0.2 - 0.1) * 2.0];
            let eid = *next_eid;
            *next_eid += 1;
            let mut e = Ent::new(eid, Uuid::new_v4(), ty, Kind::XpOrb { value: val, count: 1 }, pos, vel);
            e.dim = dim;
            e.rot[0] = (r1 * 360.0) as f32;
            self.spawn(e);
        }
    }

    /// Discards all in-flight ender pearls belonging to `owner_eid` (`ender_pearls_vanish_on_death`).
    pub fn discard_ender_pearls_of(&mut self, owner_eid: i32) {
        for e in &mut self.list {
            if !e.removed && matches!(e.kind, Kind::Throwable { kind: ThrowableKind::EnderPearl, owner_eid: oe } if oe == owner_eid) {
                e.removed = true;
            }
        }
    }
}

pub use super::entity_data::spawn_frame_packed;

#[inline] pub fn spawn_item(g: &mut Game, pos: [f64; 3], vel: [f64; 3], stack: Stack, pickup_delay: i32) { spawn_item_in(g, rine_world::DimensionId::Overworld, pos, vel, stack, pickup_delay); }

pub fn spawn_item_in(g: &mut Game, dim: rine_world::DimensionId, pos: [f64; 3], vel: [f64; 3], stack: Stack, pickup_delay: i32) {
    if stack.is_empty() {
        return;
    }
    let eid = g.alloc_eid();
    let mut e = Ent::new(eid, Uuid::new_v4(), super::entity_data::ids().item, Kind::Item { stack, pickup_delay, health: 5 }, pos, vel);
    e.dim = dim;
    e.rot[0] = (crate::item_drops::next_f64() * 360.0) as f32;
    g.entities.spawn(e);
}

#[inline] pub fn spawn_tnt(g: &mut Game, pos: [f64; 3], fuse: i32) { spawn_tnt_in(g, rine_world::DimensionId::Overworld, pos, fuse); }

pub fn spawn_tnt_in(g: &mut Game, dim: rine_world::DimensionId, pos: [f64; 3], fuse: i32) {
    let eid = g.alloc_eid();
    let a = rand_f64(eid as u64) * std::f64::consts::TAU;
    let vel = [-a.sin() * 0.02, 0.2, -a.cos() * 0.02];
    let mut e = Ent::new(eid, Uuid::new_v4(), super::entity_data::ids().tnt, Kind::Tnt { fuse }, pos, vel);
    e.dim = dim;
    g.entities.spawn(e);
}

#[inline] pub fn spawn_falling(g: &mut Game, pos: [f64; 3], state: u16) { spawn_falling_in(g, rine_world::DimensionId::Overworld, pos, state); }

pub fn spawn_falling_in(g: &mut Game, dim: rine_world::DimensionId, pos: [f64; 3], state: u16) {
    let eid = g.alloc_eid();
    let mut e = Ent::new(eid, Uuid::new_v4(), super::entity_data::ids().falling_block, Kind::Falling { state }, pos, [0.0; 3]);
    e.dim = dim;
    g.entities.spawn(e);
}

#[inline] pub fn spawn_mob(g: &mut Game, ty: u16, pos: [f64; 3]) -> i32 { spawn_mob_in(g, rine_world::DimensionId::Overworld, ty, pos) }

pub fn spawn_mob_in(g: &mut Game, dim: rine_world::DimensionId, ty: u16, pos: [f64; 3]) -> i32 {
    let eid = g.alloc_eid();
    let kind = super::entity_data::other_kind(ty);
    let mut e = Ent::new(eid, Uuid::new_v4(), ty, kind, pos, [0.0; 3]);
    e.dim = dim;
    e.sent_pos = pos;
    g.entities.spawn(e);
    g.ent_meta.entry(eid).or_default();
    eid
}

pub fn spawn_arrow(g: &mut Game, owner_eid: i32, pos: [f64; 3], vel: [f64; 3], damage: f32, pickup: u8, crit: bool) -> i32 {
    let eid = g.alloc_eid();
    let horiz = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
    let mut e = Ent::new(eid, Uuid::new_v4(), super::entity_data::ids().arrow, Kind::Arrow { kind: ArrowKind::Normal, owner_eid, damage, in_ground: false, in_ground_time: 0, pickup, crit }, pos, vel);
    e.rot = [vel[0].atan2(vel[2]).to_degrees() as f32, vel[1].atan2(horiz).to_degrees() as f32];
    e.spawn_data = owner_eid;
    g.entities.spawn(e);
    eid
}

impl ai::effects::EffectHost for Game {
    #[inline] fn entities(&self) -> &Entities { &self.entities }
    #[inline] fn entities_mut(&mut self) -> &mut Entities { &mut self.entities }
    #[inline] fn alloc_eid(&mut self) -> i32 { Game::alloc_eid(self) }
    #[inline] fn tick_now(&self) -> u64 { self.tick }
    #[inline] fn difficulty(&self) -> u8 { super::cmd::commands::world::difficulty(self) }
    #[inline] fn rule_bool(&self, name: &str) -> bool { self.rules.bool(name) }
    #[inline] fn rule_int(&self, name: &str) -> i32 { self.rules.int(name) }
    #[inline] fn player_info_for_potion(&self, slot: usize) -> Option<(i32, [f64; 3], bool)> {
        self.players.get(slot)?.as_ref().and_then(|p| (!p.dead && p.gamemode != 3).then_some((p.eid, p.pos, p.fire_ticks > 0)))
    }
    #[inline] fn player_uuid(&self, slot: usize) -> Option<Uuid> {
        self.players.get(slot)?.as_ref().map(|p| p.uuid)
    }
    #[inline] fn extinguish_player(&mut self, slot: usize) {
        let changed = self.player(slot).is_some_and(|p| { let was = p.fire_ticks > 0; p.fire_ticks = 0; was });
        if changed { super::track::flags_changed(self, slot); }
    }
    #[inline] fn heal_player(&mut self, slot: usize, amt: f32) {
        let Some(eid) = self.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.eid) else { return };
        let max_hp = self.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_MAX_HEALTH) as f32;
        if let Some(p) = self.player(slot).filter(|p| !p.dead && p.health > 0.0 && p.health < max_hp) {
            p.health = (p.health + amt).min(max_hp);
            let (h, f, s) = (p.health, p.food, p.saturation);
            p.send(out::set_health(h, f, s));
        }
    }
    #[inline] fn feed_player(&mut self, slot: usize, nutrition: i32, sat_mod: f32) {
        super::survival::eat_block(self, slot, nutrition, sat_mod);
    }
    #[inline] fn apply_effect_player(&mut self, slot: usize, effect_id: &'static str, dur: i32, amp: i32, ambient: bool, visible: bool, show_icon: bool) {
        let Some(eid) = self.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.eid) else { return };
        let eff = super::cmd::commands::effect::Effect::new(effect_id, dur, amp, ambient, visible, show_icon);
        super::cmd::commands::effect::add_effect(self, eid, eff);
    }
    #[inline] fn is_invulnerable(&self, eid: i32) -> bool { self.ent_meta.get(&eid).is_some_and(|m| m.invulnerable) }
    #[inline] fn register_meta(&mut self, eid: i32) { self.ent_meta.entry(eid).or_default(); }
    #[inline] fn world_block(&self, x: i32, y: i32, z: i32) -> u16 { self.world.get_block(x, y, z) }
    #[inline] fn set_block(&mut self, pos: BlockPos, st: u16) { super::redstone::set_block(self, pos, st); }
    #[inline] fn send_level_event_chunk(&mut self, ev: i32, pos: BlockPos, data: i32) {
        let f = out::frame(out::level_event(ev, pos, data));
        self.send_chunk_viewers(ChunkPos::new(pos.x >> 4, pos.z >> 4), &f);
    }
    #[inline] fn broadcast_entity_damage(&mut self, eid: i32, cause: &str, attacker_eid: Option<i32>) {
        super::interact::broadcast_entity_damage(self, eid, cause, attacker_eid);
    }
    #[inline] fn on_entity_death(&mut self, eid: i32, ty: u16) { if let Some(h) = self.plugins.as_ref() { super::plugins::emit_entity_death(Some(h), eid, rine_data::get().entities.list.get(ty as usize).map_or("pig", |et| et.name.as_str()), None); } }
    #[inline] fn player_slot_of(&self, eid: i32) -> Option<usize> { self.by_eid.get(&eid).copied() }
    #[inline] fn player_count(&self) -> usize { self.players.len() }
    #[inline] fn player_pos_if_vulnerable(&self, slot: usize) -> Option<[f64; 3]> {
        self.players.get(slot)?.as_ref().and_then(|p| (!p.dead && p.gamemode != 1 && p.gamemode != 3).then_some(p.pos))
    }
    #[inline] fn player_pose_if_alive(&self, slot: usize) -> Option<([f64; 3], f32, f32)> {
        self.players.get(slot)?.as_ref().and_then(|p| (!p.dead && p.gamemode != 3).then_some((p.pos, p.yaw, p.pitch)))
    }
    #[inline] fn teleport_player(&mut self, slot: usize, pos: [f64; 3], yaw: f32, pitch: f32) {
        if let Some(p) = self.player(slot) { p.teleport(pos[0], pos[1], pos[2], yaw, pitch); }
    }
    #[inline] fn damage_player(&mut self, slot: usize, dmg: f32, cause: &'static str) { super::interact::damage(self, slot, dmg, cause); }
    #[inline] fn damage_player_from_mob(&mut self, slot: usize, dmg: f32, mob_eid: i32, mob_pos: [f64; 3]) -> bool { super::interact::damage_from_mob(self, slot, dmg, mob_eid, mob_pos) }
    #[inline] fn damage_player_from_indirect_magic(&mut self, slot: usize, dmg: f32, mob_eid: i32, mob_pos: [f64; 3]) -> bool { super::interact::damage_from_indirect_magic(self, slot, dmg, mob_eid, mob_pos) }
    #[inline] fn damage_player_from_proj(&mut self, slot: usize, dmg: f32, owner_eid: i32, pos: [f64; 3]) -> bool { super::interact::damage_from_projectile(self, slot, dmg, owner_eid, pos) }
    #[inline] fn damage_player_from_proj_ex(&mut self, slot: usize, dmg: f32, cause: &'static str, shooter_eid: i32, direct_eid: i32, pos: [f64; 3]) -> bool { super::interact::damage_from_projectile_ex(self, slot, dmg, cause, shooter_eid, direct_eid, pos) }
    #[inline] fn damage_player_from_sonic_boom(&mut self, slot: usize, dmg: f32, warden_eid: i32, warden_pos: [f64; 3]) -> bool { super::interact::damage_from_sonic_boom(self, slot, dmg, warden_eid, warden_pos) }
    #[inline] fn on_wind_charge_player_knock(&mut self, slot: usize, impact_pos: [f64; 3]) { super::survival::on_wind_charge_knock(self, slot, impact_pos); }
    #[inline] fn apply_elder_guardian_effect(&mut self, dim: rine_world::DimensionId, pos: [f64; 3], silent: bool) { super::cmd::commands::effect::apply_elder_guardian_effect(self, dim, pos, silent); }
    #[inline] fn damage_player_from_thorns(&mut self, slot: usize, dmg: f32, source_eid: i32, source_pos: [f64; 3]) { super::interact::damage_from_thorns(self, slot, dmg, source_eid, source_pos); }
    #[inline] fn trigger_player_thorns(&mut self, victim_slot: usize, attacker_eid: i32) { super::interact::trigger_player_thorns(self, victim_slot, attacker_eid); }
    #[inline] fn ignite_player_from_attack(&mut self, slot: usize, fire_aspect_lvl: u8) { super::interact::ignite_player_from_attack(self, slot, fire_aspect_lvl); }
    #[inline] fn spawn_mob_at(&mut self, ty: u16, pos: [f64; 3]) -> i32 { spawn_mob(self, ty, pos) }
    #[inline] fn hurt_mob_idx(&mut self, midx: usize, dmg: f32, cause: &'static str, owner_eid: i32, from_pos: Option<[f64; 3]>) -> bool {
        ai::systems::effects::hurt_mob_by_idx(self, midx, dmg, cause, owner_eid, from_pos)
    }
    #[inline] fn hurt_mob_eid(&mut self, eid: i32, dmg: f32, cause: &'static str, attacker_eid: Option<i32>, from_pos: Option<[f64; 3]>) {
        ai::systems::effects::hurt_mob_by_eid(self, eid, dmg, cause, attacker_eid, from_pos);
    }
    #[inline] fn process_blasts(&mut self, blasts: Vec<[f64; 3]>) { self.pending_blasts.extend(blasts); super::explosion::process_pending(self); }
    #[inline] fn send_level_event_global(&mut self, ev: i32, pos: BlockPos, data: i32) { if self.rules.bool("global_sound_events") { let pkt = out::frame(out::level_event_global(ev, pos, data)); for p in self.players.iter_mut().flatten() { p.out.push(pkt.clone()); } } else { self.send_chunk_viewers(ChunkPos::new(pos.x >> 4, pos.z >> 4), &out::frame(out::level_event(ev, pos, data))); } }
    #[inline] fn boost_player_elytra(&mut self, slot: usize) { if let Some(p) = self.player(slot) { if p.fall_flying { p.vel = crate::item_use::firework_boost_velocity(p.vel, p.yaw, p.pitch); } } }
    #[inline] fn knock_player(&mut self, slot: usize, dv: [f64; 3]) {
        if let Some(p) = self.player(slot) {
            p.vel = [p.vel[0] + dv[0], p.vel[1] + dv[1], p.vel[2] + dv[2]];
            let (eid, [vx, vy, vz]) = (p.eid, p.vel);
            p.send(out::entity_motion(eid, vx, vy, vz));
        }
    }
    #[inline] fn apply_splash_effect_player(&mut self, slot: usize, effect_code: u8, mult: f32) {
        let Some(eid) = self.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.eid) else { return };
        if effect_code == 6 {
            if let Some(p) = self.player(slot) { p.health = (p.health + 4.0 * mult).min(20.0); let (h, f, s) = (p.health, p.food, p.saturation); p.send(out::set_health(h, f, s)); }
            return;
        }
        let Some((id, dur)) = ai::effects::splash_effect_spec(effect_code) else { return };
        let d = ((dur as f32) * mult).round() as i32;
        if d >= 20 { super::cmd::commands::effect::add_effect(self, eid, super::cmd::commands::effect::Effect::new(id, d, 0, false, true, true)); }
    }
    #[inline] fn send_entity_event_to_player(&mut self, slot: usize, eid: i32, ev: i8) { if let Some(p) = self.player(slot) { p.send(out::entity_event(eid, ev)); } }
    #[inline] fn clear_player_fishing_bobber(&mut self, slot: usize, bobber_eid: i32) { if let Some(p) = self.player(slot) { if p.fishing_bobber == Some(bobber_eid) { p.fishing_bobber = None; } } }
    #[inline] fn spawn_item_in(&mut self, dim: rine_world::DimensionId, pos: [f64; 3], vel: [f64; 3], stack: Stack, pickup_delay: i32) { spawn_item_in(self, dim, pos, vel, stack, pickup_delay); }
    #[inline] fn spawn_xp_in(&mut self, dim: rine_world::DimensionId, pos: [f64; 3], amount: i32, seed: u64) { if !super::redstone::on_entity_die_near_catalyst(self, dim, pos, amount, None, None) { self.entities.spawn_xp_orbs_in(&mut self.next_eid, dim, pos, amount, seed); } }
    #[inline] fn broadcast_entity_event_trackers(&mut self, eid: i32, ev: i8) { super::track::send_to_trackers(self, eid, &out::frame(out::entity_event(eid, ev))); }
    #[inline] fn sound_near_dim(&mut self, dim: rine_world::DimensionId, sound: &str, cat: i32, pos: [f64; 3], vol: f32, pitch: f32) { super::track::sound_near_dim(self, dim, sound, cat, pos, vol, pitch, None); }
    #[inline] fn custom_name_nbt(&self, eid: i32) -> Option<rine_protocol::nbt::Tag> { self.ent_meta.get(&eid).and_then(|m| m.custom_name.as_ref()).map(|t| t.to_nbt()) }
    #[inline] fn notify_comparators(&mut self, dim: rine_world::DimensionId, pos: BlockPos) { super::redstone::container_changed(self.dim_world_mut(dim), pos); }
    #[inline] fn day_time(&self) -> i64 { self.day_time }
    #[inline] fn world_block_in(&self, dim: rine_world::DimensionId, x: i32, y: i32, z: i32) -> u16 { self.dim_world(dim).get_block(x, y, z) }
    #[inline] fn set_block_in(&mut self, dim: rine_world::DimensionId, pos: BlockPos, st: u16) { if dim == rine_world::DimensionId::Overworld { super::redstone::set_block(self, pos, st); } else { self.dim_world_mut(dim).set_block(pos, st); self.send_chunk_viewers_dim(dim, ChunkPos::new(pos.x >> 4, pos.z >> 4), &out::frame(out::block_update(pos, st))); } }
    #[inline] fn send_level_event_chunk_in(&mut self, dim: rine_world::DimensionId, ev: i32, pos: BlockPos, data: i32) { self.send_chunk_viewers_dim(dim, ChunkPos::new(pos.x >> 4, pos.z >> 4), &out::frame(out::level_event(ev, pos, data))); }
    #[inline] fn locate_structure_2d(&self, dim: rine_world::DimensionId, origin: [f64; 3], query: &str) -> Option<(i32, i32)> { (dim == rine_world::DimensionId::Overworld).then(|| self.world.locate_structure_2d(origin, query)).flatten() }
    #[inline] fn refresh_merchant_offers(&mut self, eid: i32) { super::containers::refresh_merchant_offers(self, eid); }
    #[inline] fn apply_lightning_strike_blocks(&mut self, dim: rine_world::DimensionId, pos: [f64; 3], initial_strike: bool, visual_only: bool, fire_sources: Option<usize>, seed: u64) { super::redstone::on_lightning_strike_blocks(self, dim, pos, initial_strike, visual_only, fire_sources, seed); }
    #[inline] fn ignite_player_lightning(&mut self, slot: usize) { super::interact::ignite_player_lightning(self, slot); }
    #[inline] fn player_pos_in_dim_if_vulnerable(&self, slot: usize, dim: rine_world::DimensionId) -> Option<[f64; 3]> { self.players.get(slot)?.as_ref().and_then(|p| (p.dim == dim && !p.dead && p.gamemode != 1 && p.gamemode != 3).then_some(p.pos)) }
    #[inline] fn spawn_lightning_bolt(&mut self, dim: rine_world::DimensionId, pos: [f64; 3], visual_only: bool) -> i32 { super::cmd::commands::world::spawn_lightning_bolt(self, dim, pos, visual_only) }
    #[inline] fn spawn_mob_in_dim(&mut self, dim: rine_world::DimensionId, ty: u16, pos: [f64; 3]) -> i32 { spawn_mob_in(self, dim, ty, pos) }
    #[inline] fn on_player_hurt_mob_proj(&mut self, owner_eid: i32, target_ty: u16, kind: super::projectile::ArrowKind, dmg: f32) { self.check_proj_hurt_mob_advancements(owner_eid, target_ty, kind, dmg); }
    #[inline] fn on_projectile_block_hit(&mut self, dim: rine_world::DimensionId, pos: BlockPos, face: u8, hit_pos: [f64; 3], is_arrow: bool) -> bool { super::redstone::on_projectile_block_hit_dim(self, dim, pos, face, hit_pos, is_arrow) }
    #[inline] fn send_near_dim(&mut self, dim: rine_world::DimensionId, pos: [f64; 3], range: f64, frame: &bytes::Bytes) { super::track::send_near_dim(self, dim, pos, range, None, frame); }
    #[inline] fn chunk_inhabited_time(&self, dim: rine_world::DimensionId, x: i32, z: i32) -> i64 { self.dim_world(dim).chunks.get(&rine_world::ChunkPos::of_block(x, z)).map_or(0, |s| s.chunk.inhabited_time) }
    #[inline] fn border_bounds(&self, dim: rine_world::DimensionId) -> (f64, f64, f64, f64) { self.cs.world.border_of(dim).bounds_at(self.tick) }
    #[inline] fn explode_wind_charge_in(&mut self, dim: rine_world::DimensionId, center: [f64; 3], radius: f32, kb_mult: f32, owner_eid: i32, is_breeze: bool) -> bool { super::explosion::explode_wind_charge(self, dim, center, radius, kb_mult as f64, owner_eid, is_breeze); true }
    #[inline] fn land_falling_block_in(&mut self, eid: i32, dim: rine_world::DimensionId, pos: BlockPos, state: u16, fall_dist: f32, seed: u64) -> bool {
        let extra = self.ent_meta.get(&eid).and_then(|m| m.extra.as_ref());
        if extra.and_then(|t| t.get("CancelDrop")).and_then(rine_protocol::nbt::Tag::as_int).is_some_and(|v| v != 0) {
            self.send_chunk_viewers_dim(dim, rine_world::ChunkPos::new(pos.x >> 4, pos.z >> 4), &out::frame(out::level_event(2001, pos, state as i32)));
            return true;
        }
        let be_nbt = extra.and_then(|t| t.get("TileEntityData")).cloned();
        super::blocks::falling::land_falling_block_in_game(self, dim, pos, state, fall_dist as f64, be_nbt, seed);
        true
    }
    #[inline] fn insert_vehicle_container_item(&mut self, vehicle_eid: i32, stack: Stack) -> Stack { let mut items = super::containers::entity_store_items(vehicle_eid, 5); let rem = ai::systems::riding::insert_stack_into_slots(&mut items, stack); super::containers::set_entity_store_items(vehicle_eid, items); rem }
    #[inline] fn biome_name_in(&self, dim: rine_world::DimensionId, x: i32, y: i32, z: i32) -> &'static str { let bid = self.dim_world(dim).biome_at(x, y, z); rine_data::get().registries.find("minecraft:worldgen/biome").and_then(|r| r.entries.get(bid as usize)).map_or("minecraft:plains", String::as_str) }
    #[inline] fn process_mob_blasts_in(&mut self, dim: rine_world::DimensionId, blasts: Vec<[f64; 3]>, power: f32, wd: bool) { if wd { super::explosion::explode_batch_wither_dangerous(self, dim, blasts, power); } else { super::explosion::explode_batch_kind(self, dim, blasts, power, false, super::explosion::ExplosionKind::Mob); } }
    #[inline] fn process_tnt_blasts_in(&mut self, dim: rine_world::DimensionId, blasts: Vec<([f64; 3], f32)>) { for (p, r) in blasts { super::explosion::explode_batch_kind(self, dim, vec![p], r, false, super::explosion::ExplosionKind::Tnt); } }
    #[inline] fn on_creaking_hurt_in(&mut self, dim: rine_world::DimensionId, _pos: [f64; 3], eid: i32) -> bool { let Some(hp) = self.blocks.creaking_hearts.find_by_creaking(dim, eid) else { return false }; super::redstone::be_runtime::on_creaking_hurt(self, dim, hp); true }
    #[inline] fn try_enter_beehive(&mut self, dim: rine_world::DimensionId, pos: BlockPos, has_nectar: bool) -> bool { super::redstone::be_runtime::beehive_add_occupant(self, dim, pos, super::blocks::beehive::BeeOccupant::with_nectar(has_nectar, 0)) }
    #[inline] fn activate_command_block_minecart(&mut self, eid: i32) { super::cmd::cmdblock::activate_minecart(self, eid); }
    #[inline] fn on_cured_zombie_villager(&mut self, starter: Option<Uuid>, zombie_ty: u16, villager_ty: u16) { if let Some(u) = starter { if let Some(s) = self.players.iter().position(|o| o.as_ref().is_some_and(|p| p.uuid == u)) { self.check_cured_zombie_villager_advancements(s, zombie_ty, villager_ty); } } }
    #[inline] fn on_allay_drop_item_on_block(&mut self, dim: rine_world::DimensionId, liked_player: Uuid, nb_pos: [i32; 3], stack: &Stack) {
        if let Some(slot) = self.players.iter().position(|o| o.as_ref().is_some_and(|p| p.uuid == liked_player)) {
            let (st, biome_id) = {
                let w = self.dim_world(dim);
                (w.get_block(nb_pos[0], nb_pos[1], nb_pos[2]), w.biome_at(nb_pos[0], nb_pos[1], nb_pos[2]) as u16)
            };
            self.check_allay_drop_item_on_block_advancements(slot, st, stack, false, biome_id);
        }
    }
    #[inline] fn on_player_arrow_kill_mob(&mut self, owner_eid: i32, arrow_eid: i32, victim_ty: u16, victim_pos: [f64; 3]) {
        let Some(&slot) = self.by_eid.get(&owner_eid) else { return };
        let Some((ppos, weapon)) = self.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
            let main = p.inv.slots[36 + p.held as usize].clone();
            let wep = if !main.is_empty() { main } else { p.inv.slots[45].clone() };
            (p.pos, wep)
        }) else { return };
        let victims = self.entities.adv.record_arrow_kill(arrow_eid, victim_ty);
        let wep_ref = (!weapon.is_empty()).then_some(&weapon);
        self.check_killed_by_arrow_advancements(slot, &victims, wep_ref);
        let arrow_ty = self.entities.get(arrow_eid).map(|e| e.ty);
        let kctx = crate::advancements::KillCtx {
            entity_ty: victim_ty,
            direct_entity_ty: arrow_ty,
            is_projectile: true,
            is_fire: false,
            is_explosion: false,
            attacker_pos: ppos,
            target_pos: victim_pos,
        };
        self.check_kill_ctx_advancements(slot, victim_ty, &kctx);
    }
    #[inline] fn try_copper_golem_sort(&mut self, eid: i32, dim: rine_world::DimensionId, pos: [f64; 3]) {
        let w = match dim {
            rine_world::DimensionId::Overworld => &mut self.world,
            rine_world::DimensionId::Nether => &mut self.extra_worlds[0],
            rine_world::DimensionId::End => &mut self.extra_worlds[1],
        };
        if super::containers::copper_golem_sort_near(w, &mut self.entities, eid, dim, pos) {
            super::track::sound_near_dim(self, dim, "minecraft:entity.copper_golem.item_drop", 6, pos, 1.0, 1.0, None);
        }
    }
    #[inline] fn has_player_effect(&self, slot: usize, effect_id: &str) -> bool { self.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| self.cs.effect.active_effects(p.eid).iter().any(|ef| ef.id == effect_id)) }
    #[inline] fn get_player_effect_amp(&self, slot: usize, effect_id: &str) -> Option<u8> { let eid = self.players.get(slot)?.as_ref()?.eid; self.cs.effect.active_effects(eid).iter().find(|ef| ef.id == effect_id).map(|ef| ef.amp.clamp(0, 255) as u8) }
    #[inline] fn get_player_effect_rem(&self, slot: usize, effect_id: &str) -> Option<(i32, i32)> { let eid = self.players.get(slot)?.as_ref()?.eid; self.cs.effect.active_effects(eid).iter().find(|ef| ef.id == effect_id).map(|ef| (ef.amp, ef.dur)) }
    #[inline] fn remove_player_effect(&mut self, slot: usize, effect_id: &str) { if let Some(eid) = self.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.eid) { super::cmd::commands::effect::remove_one(self, eid, effect_id); } }
    #[inline] fn send_packet_to_player(&mut self, slot: usize, frame: &Bytes) { if let Some(p) = self.player(slot) { p.out.push(frame.clone()); } }
    #[inline] fn player_slot_by_uuid(&self, uuid: Uuid) -> Option<usize> { self.players.iter().position(|o| o.as_ref().is_some_and(|p| p.uuid == uuid)) }
    #[inline] fn award_custom_stat(&mut self, slot: usize, stat: u32, delta: i32) { if let Some(p) = self.player(slot) { p.stats.increment(crate::stats::StatKey::custom(stat), delta); } }
    #[inline] fn on_raid_advancement(&mut self, slot: usize, hero: bool) { let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return }; let c = if hero { p.advancements.on_hero_of_the_village() } else { p.advancements.on_voluntary_exile() }; if !c.is_empty() { self.finish_advancements(slot, c, true); } }
    #[inline] fn player_time_since_rest(&self, slot: usize) -> i32 { self.players.get(slot).and_then(|o| o.as_ref()).map_or(0, |p| p.stats.get(crate::stats::StatKey::custom(crate::stats::custom::TIME_SINCE_REST))) }
    #[inline] fn player_spawner_snap(&self, slot: usize) -> Option<ai::systems::world_events::SpawnerPlayer> { let p = self.players.get(slot)?.as_ref()?; (!p.dead && p.dim == rine_world::DimensionId::Overworld).then_some(ai::systems::world_events::SpawnerPlayer { eid: p.eid, uuid: p.uuid, pos: p.pos, is_spectator: p.gamemode == 3, is_creative: p.gamemode == 1, time_since_rest: p.stats.get(crate::stats::StatKey::custom(crate::stats::custom::TIME_SINCE_REST)) }) }
    #[inline] fn overworld_surface_y(&self, x: i32, z: i32) -> i32 { self.world.chunks.get(&ChunkPos::new(x >> 4, z >> 4)).map_or(64, |sc| sc.chunk.surface_y(x & 15, z & 15)) }
    #[inline] fn has_overworld_chunks_around(&self, x: i32, z: i32, r: i32) -> bool { let (cr, cx, cz) = ((r >> 4).max(1), x >> 4, z >> 4); self.world.chunks.contains_key(&ChunkPos::new(cx, cz)) && self.world.chunks.contains_key(&ChunkPos::new(cx + cr, cz)) && self.world.chunks.contains_key(&ChunkPos::new(cx - cr, cz)) }
    #[inline] fn is_near_village_bed(&self, dim: rine_world::DimensionId, pos: [f64; 3]) -> Option<BlockPos> { let (bx, by, bz) = (pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32); let (w, blocks) = (self.dim_world(dim), &rine_data::get().blocks); for dx in (-16..=16).step_by(2) { for dz in (-16..=16).step_by(2) { for dy in -4..=4 { let st = w.get_block(bx + dx, by + dy, bz + dz); if st != 0 && blocks.block_of(st).name.ends_with("_bed") { return Some(BlockPos::new(bx + dx, by + dy, bz + dz)); } }}} None }
    #[inline] fn is_raining_overworld(&self) -> bool { self.cs.world.weather.raining }
    #[inline] fn is_thundering_overworld(&self) -> bool { self.cs.world.weather.thundering }
    #[inline] fn on_end_crystal_destroyed(&mut self, dim: rine_world::DimensionId, eid: i32, pos: [f64; 3]) { super::explosion::explode_batch_kind(self, dim, vec![pos], 6.0, false, super::explosion::ExplosionKind::Block); if dim == rine_world::DimensionId::End { super::dimension::dragon::on_crystal_destroyed(self, eid, pos); } }
    #[inline] fn is_in_swamp_hut_overworld(&self, pos: BlockPos) -> bool { self.world.chunks.get(&ChunkPos::of_block(pos.x, pos.z)).is_some_and(|s| { let mut b = Vec::new(); ai::systems::world_events::spawners::collect_chunk_structure_boxes(&s.chunk, &mut b); b.iter().any(|x| x.kind == ai::systems::world_events::spawners::StructureOverrideKind::SwampHut && x.is_piece && x.contains(pos.x, pos.y, pos.z)) }) }
    #[inline] fn local_difficulty_effective(&self, dim: rine_world::DimensionId, pos: BlockPos) -> f32 { super::cmd::commands::world::local_difficulty_at(self, dim, pos).effective }
}

/// Updates boat paddle metadata from `ServerboundPaddleBoatPacket` (`BoatState::set_paddles`).
pub fn handle_paddle_boat(g: &mut Game, slot: usize, left: bool, right: bool) {
    let Some(peid) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.eid) else { return };
    let Some(&veid) = g.entities.passengers.iter().find(|(_, ps)| ps.contains(&peid)).map(|(v, _)| v) else { return };
    if let Some(si) = g.entities.slot_of(veid) { if let Kind::Boat(boat) = &mut g.entities.list[si].kind { if boat.set_paddles(left, right) { let f = boat.paddle_meta_frame(veid); g.entities.extra.push((veid, f)); } } }
}

/// Drop an item from a player's view direction (`LivingEntity.createItemStackToDrop`, `randomly = false`).
pub fn drop_from_player(g: &mut Game, slot: usize, stack: Stack, thrown: bool) {
    if stack.is_empty() { return; }
    let (item_id, item_count) = (stack.item, stack.count);
    let Some((peid, dim, eye, yaw, pitch)) = g.player(slot).map(|p| (p.eid, p.dim, p.eye(), p.yaw, p.pitch)) else { return };
    let (at, vel) = crate::item_drops::player_drop_pos_vel(eye, yaw, pitch, false);
    let eid = g.alloc_eid();
    let mut e = Ent::new(eid, Uuid::new_v4(), super::entity_data::ids().item, Kind::Item { stack, pickup_delay: 40, health: 5 }, at, vel);
    e.dim = dim;
    e.rot[0] = (crate::item_drops::next_f64() * 360.0) as f32;
    g.entities.spawn(e);
    if let Some(pty) = rine_data::get().entities.id("player").map(|v| v as u16) {
        g.entities.adv.record_item_thrower(eid, pty, peid);
    }
    g.award_stat(slot, crate::stats::StatKey::dropped(item_id), item_count);
    if thrown { g.award_custom_stat(slot, crate::stats::custom::DROP, 1); }
}

pub fn rand_f64(seed: u64) -> f64 {
    let mut z = seed.wrapping_add(0x9E3779B97F4A7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64
}

/// Collision boxes using a chunk lookup callback (world or thread-local `ChunkBlockCache`).
fn boxes_in_with<'a, F>(chunk_at: &mut F, r: [f64; 6], out: &mut Vec<[f64; 6]>)
where
    F: FnMut(i32, i32) -> Option<&'a rine_world::Chunk>,
{
    let b = &rine_data::get().blocks;
    out.clear();
    let x0 = (r[0] - 1e-7).floor() as i32;
    let x1 = (r[3] + 1e-7).floor() as i32;
    // one extra layer below: fences and walls are 1.5 blocks tall
    let y0 = (r[1] - 1.0).floor() as i32;
    let y1 = (r[4] + 1e-7).floor() as i32;
    let z0 = (r[2] - 1e-7).floor() as i32;
    let z1 = (r[5] + 1e-7).floor() as i32;
    if x0 > x1 || y0 > y1 || z0 > z1 {
        return;
    }
    let cx0 = x0 >> 4;
    let cx1 = x1 >> 4;
    let cz0 = z0 >> 4;
    let cz1 = z1 >> 4;
    if cx0 == cx1 && cz0 == cz1 {
        if let Some(chunk) = chunk_at(cx0, cz0) {
            boxes_in_chunk(chunk, b, cx0, cz0, x0, x1, y0, y1, z0, z1, out);
        }
        return;
    }
    for cx in cx0..=cx1 {
        for cz in cz0..=cz1 {
            let Some(chunk) = chunk_at(cx, cz) else { continue };
            boxes_in_chunk(chunk, b, cx, cz, x0, x1, y0, y1, z0, z1, out);
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn boxes_in_chunk(
    chunk: &rine_world::Chunk,
    b: &rine_data::blocks::Blocks,
    cx: i32,
    cz: i32,
    x0: i32,
    x1: i32,
    y0: i32,
    y1: i32,
    z0: i32,
    z1: i32,
    out: &mut Vec<[f64; 6]>,
) {
    let min_y = chunk.dim.min_y();
    let max_y = chunk.dim.max_y();
    let y0 = y0.max(min_y);
    let y1 = y1.min(max_y);
    if y0 > y1 {
        return;
    }
    let sy0 = ((y0 - min_y) >> 4) as usize;
    let sy1 = (((y1 - min_y) >> 4) as usize).min(chunk.sections.len().saturating_sub(1));
    let bx_base = cx * 16;
    let lx0 = (x0.max(bx_base) & 15) as usize;
    let lx1 = (x1.min(bx_base + 15) & 15) as usize;
    let bz_base = cz * 16;
    let lz0 = (z0.max(bz_base) & 15) as usize;
    let lz1 = (z1.min(bz_base + 15) & 15) as usize;
    for sy in sy0..=sy1 {
        let sec = &chunk.sections[sy];
        if sec.is_empty() {
            continue;
        }
        let sec_y = min_y + (sy as i32) * 16;
        let ly0 = (y0 - sec_y).max(0) as usize;
        let ly1 = (y1 - sec_y).min(15) as usize;
        match &sec.blocks {
            None => {
                let st = sec.single;
                if b.is_air(st) {
                    continue;
                }
                let si = b.state(st);
                if si.shape == 0 {
                    continue;
                }
                let shapes = &b.shapes[si.shape as usize];
                for ly in ly0..=ly1 {
                    let fy = (sec_y + ly as i32) as f64;
                    for lz in lz0..=lz1 {
                        let fz = (bz_base + lz as i32) as f64;
                        for lx in lx0..=lx1 {
                            let fx = (bx_base + lx as i32) as f64;
                            if si.shape == 1 {
                                out.push([fx, fy, fz, fx + 1.0, fy + 1.0, fz + 1.0]);
                            } else {
                                for bx in shapes {
                                    out.push([
                                        fx + bx[0] as f64,
                                        fy + bx[1] as f64,
                                        fz + bx[2] as f64,
                                        fx + bx[3] as f64,
                                        fy + bx[4] as f64,
                                        fz + bx[5] as f64,
                                    ]);
                                }
                            }
                        }
                    }
                }
            }
            Some(arr) => {
                for ly in ly0..=ly1 {
                    let fy = (sec_y + ly as i32) as f64;
                    let row_y = ly << 8;
                    for lz in lz0..=lz1 {
                        let fz = (bz_base + lz as i32) as f64;
                        let row_yz = row_y | (lz << 4);
                        for lx in lx0..=lx1 {
                            let st = arr[row_yz | lx];
                            if st == 0 || b.is_air(st) {
                                continue;
                            }
                            let si = b.state(st);
                            if si.shape == 0 {
                                continue;
                            }
                            let fx = (bx_base + lx as i32) as f64;
                            if si.shape == 1 {
                                out.push([fx, fy, fz, fx + 1.0, fy + 1.0, fz + 1.0]);
                            } else {
                                for bx in &b.shapes[si.shape as usize] {
                                    out.push([
                                        fx + bx[0] as f64,
                                        fy + bx[1] as f64,
                                        fz + bx[2] as f64,
                                        fx + bx[3] as f64,
                                        fy + bx[4] as f64,
                                        fz + bx[5] as f64,
                                    ]);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Clip movement `d` along `axis` (0..3) of box `bb` against `boxes`
/// (vanilla `Shapes.collide`: boxes must overlap on the other two axes).
fn clip(boxes: &[[f64; 6]], bb: &[f64; 6], axis: usize, mut d: f64) -> f64 {
    const EPS: f64 = 1e-7;
    let (a1, a2) = match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    for bx in boxes {
        if bx[a1 + 3] <= bb[a1] + EPS || bx[a1] >= bb[a1 + 3] - EPS || bx[a2 + 3] <= bb[a2] + EPS || bx[a2] >= bb[a2 + 3] - EPS {
            continue;
        }
        if d > 0.0 && bx[axis] >= bb[axis + 3] - EPS {
            d = d.min(bx[axis] - bb[axis + 3]);
        } else if d < 0.0 && bx[axis + 3] <= bb[axis] + EPS {
            d = d.max(bx[axis + 3] - bb[axis]);
        }
    }
    d
}

fn inside(boxes: &[[f64; 6]], bb: &[f64; 6]) -> bool {
    const EPS: f64 = 1e-7;
    boxes.iter().any(|bx| (0..3).all(|i| bx[i] < bb[i + 3] - EPS && bx[i + 3] > bb[i] + EPS))
}

/// Swept AABB movement against real block collision shapes. Y first, then
/// the larger of X/Z, as vanilla `Entity.collide`. An entity stuck inside a
/// block is nudged toward the nearest open neighbor (`moveTowardsClosestSpace`).
pub(super) fn move_ent(w: &super::world::World, e: &mut Ent) {
    let (width, height) = e.size();
    let nudge = matches!(e.kind, Kind::Item { .. } | Kind::XpOrb { .. });
    let _ = move_box_inner(w, &mut e.pos, &mut e.vel, e.eid, e.age, width, height, &mut e.on_ground, 0.0, nudge);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn move_box_cached(
    cache: &mut ai::path_type::ChunkBlockCache<'_>,
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    _y_rot: f32,
    width: f64,
    height: f64,
    on_ground: &mut bool,
    step_height: f64,
) -> ([f64; 3], bool) {
    move_box_cached_opt(cache, pos, vel, width, height, on_ground, step_height, false)
}

#[allow(clippy::too_many_arguments)]
fn move_box_cached_opt(
    cache: &mut ai::path_type::ChunkBlockCache<'_>,
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    width: f64,
    height: f64,
    on_ground: &mut bool,
    step_height: f64,
    nudge_out: bool,
) -> ([f64; 3], bool) {
    thread_local! {
        static BOXES: std::cell::RefCell<Vec<[f64; 6]>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut chunk_at = |cx, cz| cache.chunk_of(cx, cz);
    BOXES.with(|b| match b.try_borrow_mut() {
        Ok(mut boxes) => move_with(&mut chunk_at, pos, vel, 0, 0, width, height, on_ground, step_height, nudge_out, &mut boxes),
        Err(_) => move_with(&mut chunk_at, pos, vel, 0, 0, width, height, on_ground, step_height, nudge_out, &mut Vec::new()),
    })
}

#[allow(clippy::too_many_arguments)]
fn move_box_inner(
    w: &super::world::World,
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    eid: i32,
    age: i32,
    width: f64,
    height: f64,
    on_ground: &mut bool,
    step_height: f64,
    nudge_out: bool,
) -> ([f64; 3], bool) {
    // one collision buffer per worker thread: no allocation per entity
    thread_local! {
        static BOXES: std::cell::RefCell<Vec<[f64; 6]>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut chunk_at = |cx, cz| w.chunks.get(&ChunkPos::new(cx, cz)).map(|s| &*s.chunk);
    BOXES.with(|b| match b.try_borrow_mut() {
        Ok(mut boxes) => move_with(&mut chunk_at, pos, vel, eid, age, width, height, on_ground, step_height, nudge_out, &mut boxes),
        Err(_) => move_with(&mut chunk_at, pos, vel, eid, age, width, height, on_ground, step_height, nudge_out, &mut Vec::new()),
    })
}

fn clip_axes(boxes: &[[f64; 6]], mut bb: [f64; 6], v: [f64; 3]) -> [f64; 3] {
    let dy = clip(boxes, &bb, 1, v[1]);
    bb[1] += dy;
    bb[4] += dy;
    let order = if v[0].abs() < v[2].abs() { [2usize, 0] } else { [0, 2] };
    let mut d = [0.0, dy, 0.0];
    for axis in order {
        let m = clip(boxes, &bb, axis, v[axis]);
        bb[axis] += m;
        bb[axis + 3] += m;
        d[axis] = m;
    }
    d
}

#[allow(clippy::too_many_arguments)]
fn move_with<'a, F>(
    chunk_at: &mut F,
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    eid: i32,
    age: i32,
    width: f64,
    height: f64,
    on_ground: &mut bool,
    step_height: f64,
    nudge_out: bool,
    boxes: &mut Vec<[f64; 6]>,
) -> ([f64; 3], bool)
where
    F: FnMut(i32, i32) -> Option<&'a rine_world::Chunk>,
{
    let hw = width * 0.5;
    let bb = [pos[0] - hw, pos[1], pos[2] - hw, pos[0] + hw, pos[1] + height, pos[2] + hw];
    let v = *vel;
    let step_up = if step_height > 0.0 && (v[0] != 0.0 || v[2] != 0.0) && (*on_ground || v[1] < 0.0) { step_height } else { 0.0 };
    let reach = [
        bb[0] + v[0].min(0.0),
        bb[1] + v[1].min(0.0),
        bb[2] + v[2].min(0.0),
        bb[3] + v[0].max(0.0),
        bb[4] + v[1].max(0.0) + step_up,
        bb[5] + v[2].max(0.0),
    ];
    // Single pass covers both `bb`, swept volume, and step-up ceiling.
    boxes_in_with(chunk_at, reach, boxes);
    // Vanilla: `moveTowardsClosestSpace` runs ONLY for `ItemEntity`/`ExperienceOrb`, NEVER for `Mob`s
    // (skipping `clip_axes` for wide mobs like spiders causes them to sink through floors and fly wildly).
    if nudge_out && inside(boxes, &bb) {
        let (cx, cy, cz) = (pos[0].floor() as i32, ((bb[1] + bb[4]) * 0.5).floor() as i32, pos[2].floor() as i32);
        let mut free = |x: i32, y: i32, z: i32| {
            let st = if (rine_world::MIN_Y..=rine_world::MAX_Y).contains(&y) {
                chunk_at(x >> 4, z >> 4).map_or(0, |c| c.get(x & 15, y, z & 15))
            } else {
                0
            };
            let b = &rine_data::get().blocks;
            b.shapes[b.state(st).shape as usize].is_empty()
        };
        let (fx, fz) = (pos[0] - cx as f64, pos[2] - cz as f64);
        let mut best: Option<(f64, [f64; 3])> = None;
        for (dist, dir, (dx, dy, dz)) in [
            (fx, [-1.0, 0.0, 0.0], (-1, 0, 0)),
            (1.0 - fx, [1.0, 0.0, 0.0], (1, 0, 0)),
            (fz, [0.0, 0.0, -1.0], (0, 0, -1)),
            (1.0 - fz, [0.0, 0.0, 1.0], (0, 0, 1)),
            (1.0 - ((bb[1] + bb[4]) * 0.5 - cy as f64), [0.0, 1.0, 0.0], (0, 1, 0)),
        ] {
            if free(cx + dx, cy + dy, cz + dz) && best.map_or(true, |(d, _)| dist < d) {
                best = Some((dist, dir));
            }
        }
        let dir = best.map(|b| b.1).unwrap_or([0.0, 1.0, 0.0]);
        let push = 0.1 + 0.1 * rand_f64(eid as u64 ^ ((age as u64) << 16));
        for i in 0..3 {
            if dir[i] != 0.0 {
                vel[i] = dir[i] * push;
            }
        }
        pos[0] += vel[0];
        pos[1] += vel[1];
        pos[2] += vel[2];
        *on_ground = false;
        return (*vel, false);
    }

    let mut d = clip_axes(boxes, bb, v);
    let pre_h_collided = (d[0] - v[0]).abs() >= 1e-5 || (d[2] - v[2]).abs() >= 1e-5;
    let now_ground = v[1] < 0.0 && (d[1] - v[1]).abs() >= 1e-5;
    if step_up > 0.0 && (*on_ground || now_ground) && pre_h_collided {
        // Exact vanilla `Entity.collide` step-up probe (start from `collidedYBox` if falling onto ground).
        let base_y = if now_ground { d[1] } else { 0.0 };
        let mut s_bb = bb;
        s_bb[1] += base_y;
        s_bb[4] += base_y;
        let up = clip(boxes, &s_bb, 1, step_up);
        s_bb[1] += up;
        s_bb[4] += up;
        let s_horiz = if v[0].abs() < v[2].abs() {
            let m2 = clip(boxes, &s_bb, 2, v[2]);
            s_bb[2] += m2;
            s_bb[5] += m2;
            let m0 = clip(boxes, &s_bb, 0, v[0]);
            s_bb[0] += m0;
            s_bb[3] += m0;
            [m0, base_y + up, m2]
        } else {
            let m0 = clip(boxes, &s_bb, 0, v[0]);
            s_bb[0] += m0;
            s_bb[3] += m0;
            let m2 = clip(boxes, &s_bb, 2, v[2]);
            s_bb[2] += m2;
            s_bb[5] += m2;
            [m0, base_y + up, m2]
        };
        let drop = clip(boxes, &s_bb, 1, -up);
        let sd = [s_horiz[0], s_horiz[1] + drop, s_horiz[2]];
        if sd[0] * sd[0] + sd[2] * sd[2] > d[0] * d[0] + d[2] * d[2] {
            d = sd;
        }
    }

    pos[0] += d[0];
    pos[1] += d[1];
    pos[2] += d[2];
    // Recompute horizontalCollision from final post-step-up delta (`Mth.equal` 1e-5 tolerance).
    let h_collided = (d[0] - v[0]).abs() >= 1e-5 || (d[2] - v[2]).abs() >= 1e-5;
    *on_ground = v[1] < 0.0 && (d[1] - v[1]).abs() >= 1e-5;
    for i in 0..3 {
        if (d[i] - v[i]).abs() >= 1e-5 {
            vel[i] = 0.0;
        }
    }
    (d, h_collided)
}

/// Milliseconds since `t`; restarts the clock.
fn lap_ms(t: &mut Instant) -> f64 {
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    *t = Instant::now();
    ms
}

/// Cell (block coordinates) an entity's position falls in.
fn cell(p: [f64; 3]) -> [i32; 3] {
    [p[0].floor() as i32, p[1].floor() as i32, p[2].floor() as i32]
}

#[inline]
pub(super) fn push_framed(dst: &mut BytesMut, payload: &[u8]) {
    let th = out::THRESHOLD.load(Ordering::Relaxed);
    if th < 0 {
        dst.w_varint(payload.len() as i32);
        dst.w_slice(payload);
    } else if (payload.len() as i32) < th {
        dst.w_varint(payload.len() as i32 + 1);
        dst.w_u8(0);
        dst.w_slice(payload);
    } else {
        dst.extend_from_slice(&rine_protocol::frame::encode_frame(payload, th).0);
    }
}

/// Vanilla `ServerLevel.tick`: entity simulation + AI + pickups.
pub fn tick(g: &mut Game) {
    g.sync_world_anchors();
    for dim in rine_world::DimensionId::ALL { g.dim_world_mut(dim).flush_tickets(); }
    let mut pt = Instant::now();
    let mut pf: Vec<(&'static str, f64)> = Vec::new();
    // Blocks changed since the last entity tick. A sleeping TNT wakes when the
    // block it rests on (cell below) or the cell it is in changed.
    let mut wakes = std::mem::take(&mut g.entities.wakes_scratch);
    wakes.clear();
    for dim in rine_world::DimensionId::ALL {
        for p in g.dim_world_mut(dim).wake.drain(..) {
            wakes.insert([p.x, p.y, p.z]);
        }
    }
    pf.push(("wake", lap_ms(&mut pt)));

    // ---- parallel mob-mob pushing and max_entity_cramming (EntityTicking chunks only)
    if g.entities.mob_total > 0 {
        let max_cramming = g.rules.int("max_entity_cramming");
        let mut push_scratch = std::mem::take(&mut g.entities.push_scratch);
        let (w_ow, w_ex) = (&g.world, &g.extra_worlds);
        let cram_hits = ai::push::run_push_and_cramming_ticking(
            &mut g.entities.list,
            &g.players,
            &mut push_scratch,
            max_cramming,
            |dim, pos| {
                let w = match dim { rine_world::DimensionId::Overworld => w_ow, rine_world::DimensionId::Nether => &w_ex[0], rine_world::DimensionId::End => &w_ex[1] };
                ai::push::is_climbable_block(rine_data::get().blocks.state(w.get_block(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32)).block)
            },
            |dim, cp| {
                let w = match dim { rine_world::DimensionId::Overworld => w_ow, rine_world::DimensionId::Nether => &w_ex[0], rine_world::DimensionId::End => &w_ex[1] };
                !w.is_dimension_idle_frozen() && w.is_chunk_entity_ticking_cached(cp)
            },
        );
        for &(ent_idx, dmg) in cram_hits {
            let tick_now = g.tick;
            let (eid, died) = {
                let e = &mut g.entities.list[ent_idx];
                let inv = g.ent_meta.get(&e.eid).is_some_and(|m| m.invulnerable);
                let pos = e.pos;
                let mut vel = e.vel;
                let on_g = e.on_ground;
                let died = if let Kind::Mob(m) = &mut e.kind {
                    let res = ai::hurt_mob(m, pos, &mut vel, on_g, inv, dmg, "cramming", None, None, tick_now);
                    e.vel = vel;
                    if res.took_full {
                        g.entities.extra.push((e.eid, out::frame(out::Meta::new(e.eid).float(9, m.health.max(0.0)).finish())));
                    }
                    res.died
                } else {
                    false
                };
                (e.eid, died)
            };
            super::interact::broadcast_entity_damage(g, eid, "cramming", None);
            if died {
                g.entities.extra.push((eid, out::frame(out::entity_event(eid, 3))));
            }
        }
        g.entities.push_scratch = push_scratch;
    }
    pf.push(("push", lap_ms(&mut pt)));

    // ---- O(N) stacked minecart collision physics (preserves vanilla infinite self-propulsion!)
    {
        let mut snaps = std::mem::take(&mut g.entities.cart_snaps_scratch);
        snaps.clear();
        for (i, e) in g.entities.list.iter().enumerate() {
            if !e.removed {
                if let Kind::Minecart(mc) = e.kind {
                    let w = g.dim_world(e.dim);
                    if !w.is_dimension_idle_frozen() && w.is_chunk_entity_ticking_cached(e.chunk()) {
                        snaps.push(ai::vehicle::CartSnap {
                            ent_idx: i,
                            pos: e.pos,
                            vel: e.vel,
                            yaw: e.rot[0],
                            is_furnace: mc.kind == ai::vehicle::MinecartKind::Furnace,
                        });
                    }
                }
            }
        }
        if snaps.len() >= 2 {
            let mut cart_grid = std::mem::take(&mut g.entities.cart_grid_scratch);
            ai::vehicle::run_minecart_collisions(&mut snaps, &mut cart_grid);
            g.entities.cart_grid_scratch = cart_grid;
            for c in &snaps {
                g.entities.list[c.ent_idx].vel = c.vel;
            }
        }
        g.entities.cart_snaps_scratch = snaps;
    }

    // ---- parallel physics across all 3 dimensions
    let worlds = [&g.world, &g.extra_worlds[0], &g.extra_worlds[1]];
    let player_idx = ai::goals::PlayerIndex::from_players_with_invis(&g.players, |eid| {
        g.cs.effect.summary(eid).invisible()
    });
    let day_time = g.day_time;
    let tick_num = g.tick;
    let difficulty = super::cmd::commands::world::difficulty(g);
    let tnt_explodes = g.rules.bool_at(super::cmd::rules::IDX_TNT_EXPLODES);
    let minecart_improvements = g.enabled_features.contains(rine_data::flags::FeatureFlags::MINECART_IMPROVEMENTS);
    let max_cart_speed = g.rules.max_minecart_speed().max(1) as f64;
    let mob_rules = ai::MobRules {
        fall_damage: g.rules.bool_at(super::cmd::rules::IDX_FALL_DAMAGE),
        fire_damage: g.rules.bool_at(super::cmd::rules::IDX_FIRE_DAMAGE),
        drowning_damage: g.rules.bool_at(super::cmd::rules::IDX_DROWNING_DAMAGE),
        freeze_damage: g.rules.bool("freeze_damage"),
        mob_griefing: g.rules.bool_at(super::cmd::rules::IDX_MOB_GRIEFING),
        in_nether: false,
        dim: rine_world::DimensionId::Overworld,
        raining: g.cs.world.weather.is_raining() || g.cs.world.weather.raining,
        is_thundering: g.cs.world.weather.thundering,
        has_rider: false,
    };
    let ent_meta = &g.ent_meta;
    let passengers_ref = &g.entities.passengers;

    let mut spatial_grid = std::mem::take(&mut g.entities.spatial_grid);
    if !g.entities.list.is_empty() {
        spatial_grid.rebuild(&g.entities.list);
    } else {
        spatial_grid.rebuild(&[]);
    }

    let global_raining = g.cs.world.weather.raining;
    let dim_borders = [
        g.cs.world.border_of(rine_world::DimensionId::Overworld).bounds_at(g.tick),
        g.cs.world.border_of(rine_world::DimensionId::Nether).bounds_at(g.tick),
        g.cs.world.border_of(rine_world::DimensionId::End).bounds_at(g.tick),
    ];
    let clamp_border = |dim: rine_world::DimensionId, prev: [f64; 3], pos: &mut [f64; 3], vel: &mut [f64; 3], half_w: f64| {
        let (clamped, hit) = rine_world::border::BorderBounds::from_tuple(dim_borders[dim.index()]).clamp_movement(prev, *pos, half_w);
        if hit {
            if clamped[0] != pos[0] { vel[0] = 0.0; }
            if clamped[2] != pos[2] { vel[2] = 0.0; }
            *pos = clamped;
        }
    };
    let item_snaps = ai::systems::fishing::collect_bobber_item_snaps(&g.entities.list);
    let mut item_frames = std::mem::take(&mut g.entities.item_frames);
    let hanging_snaps = item_frames.fill_snaps(g.entities.list.iter().filter(|e| !e.removed).filter_map(|e| match &e.kind {
        Kind::Utility(ai::misc_ent::UtilityKind::ItemFrame(f)) => { let (min, max) = f.bounding_box(); Some(ai::misc_ent::HangingSnap { eid: e.eid, dim: e.dim, facing: f.facing(), is_painting: false, min, max }) }
        Kind::Utility(ai::misc_ent::UtilityKind::Painting(p)) => { let (min, max) = p.bounding_box(); Some(ai::misc_ent::HangingSnap { eid: e.eid, dim: e.dim, facing: p.facing(), is_painting: true, min, max }) }
        _ => None,
    }));

    let make_caches = || [ai::path_type::ChunkBlockCache::new(worlds[0]), ai::path_type::ChunkBlockCache::new(worlds[1]), ai::path_type::ChunkBlockCache::new(worlds[2])];
    let step_ent = |fx: &mut ai::effects::EntityFx, tramples: &mut Vec<(rine_world::DimensionId, BlockPos, f32, f32, f32, u64)>, caches: &mut [ai::path_type::ChunkBlockCache<'_>; 3], ent_idx: usize, e: &mut Ent| {
                if e.removed {
                    return;
                }
                let c = e.chunk();
                let w_dim = worlds[e.dim.index()];
                if w_dim.is_dimension_idle_frozen() || !w_dim.is_chunk_entity_ticking_cached(c) {
                    return; // Vanilla `ServerLevel`: entities only tick in `FullChunkStatus::EntityTicking` (`level <= 31`)
                }
                let cache = &mut caches[e.dim.index()];
                // ItemEntity.tick: Age -32768 never ages (and never despawns)
                if !(e.age == -32768 && matches!(e.kind, Kind::Item { .. })) {
                    e.age += 1;
                }
                if let Kind::Mob(_) = e.kind {
                    let info = e.info();
                    let (width, height) = e.size();
                    let eye_height = match &e.kind {
                        Kind::Mob(m) if m.is_baby => info.eye_height * 0.5,
                        Kind::Mob(m) if ai::mobs::profile(e.ty).archetype == ai::mobs::MobArchetype::Slime && m.slime_size > 0 => {
                            0.625 * (height as f32)
                        }
                        _ => info.eye_height,
                    };
                    let (glowing, invuln, silent) = ent_meta.get(&e.eid).map_or((false, false, false), |m| (m.glowing, m.invulnerable, m.silent));
                    let mut pos = e.pos;
                    let mut vel = e.vel;
                    let mut rot = e.rot;
                    let mut on_ground = e.on_ground;
                    let mut removed = e.removed;
                    let mut rules = mob_rules;
                    rules.dim = e.dim;
                    rules.in_nether = e.dim == rine_world::DimensionId::Nether;
                    rules.has_rider = passengers_ref.get(&e.eid).is_some_and(|v| !v.is_empty());
                    let Kind::Mob(mob) = &mut e.kind else { unreachable!() };
                    let (prev_ground, prev_fall) = (e.on_ground, mob.fall_distance);
                    let out = ai::tick_mob(
                        cache,
                        ent_idx,
                        e.eid,
                        &mut pos,
                        &mut vel,
                        &mut rot,
                        &mut on_ground,
                        e.no_gravity,
                        glowing,
                        invuln,
                        &mut removed,
                        mob,
                        &player_idx,
                        &spatial_grid,
                        tick_num,
                        day_time,
                        difficulty,
                        rules,
                        width,
                        height,
                        eye_height,
                    );
                    clamp_border(e.dim, e.pos, &mut pos, &mut vel, width * 0.5);
                    if !prev_ground && on_ground && prev_fall > 0.5 && !removed {
                        tramples.push((e.dim, BlockPos::new(pos[0].floor() as i32, (pos[1] - 0.2).floor() as i32, pos[2].floor() as i32), prev_fall as f32, width as f32, height as f32, mob.rng));
                    }
                    e.pos = pos;
                    e.vel = vel;
                    e.rot = rot;
                    e.on_ground = on_ground;
                    e.removed = removed;
                    fx.push_mob_tick_out(e.eid, e.dim, e.ty, pos, silent, mob, out);
                    return;
                }
                if let Kind::Arrow { kind, owner_eid, damage, in_ground, in_ground_time, crit, .. } = &mut e.kind {
                    use ai::path_type::BlockLookup as _;
                    let (vel_before, pos_before) = (e.vel, e.pos);
                    let out = super::projectile::step_arrow(
                        e.eid, e.age, e.no_gravity, &mut e.pos, &mut e.vel, &mut e.rot, &mut e.removed,
                        *owner_eid, *kind, *damage, in_ground, in_ground_time, crit, tick_num,
                        |x, y, z| cache.get_block(x, y, z),
                        |st| (ai::path_type::table().flags(st) & ai::path_type::PT_WATER) != 0,
                        |s, v, mt, skip| player_idx.raycast_player(e.dim, s, v, mt, skip, super::projectile::ray_aabb_t),
                        |s, v, mt, skip| spatial_grid.raycast_mob(e.dim, s, v, mt, skip, super::projectile::ray_aabb_t).map(|(idx, _, t)| (idx, t)),
                    );
                    match out {
                        ArrowStepOut::None if !e.removed && !*in_ground => {
                            ai::fluid::step_bubble_column(cache, pos_before, e.pos, 0.5, 0.5, ai::fluid::BubbleMode::Projectile, &mut e.vel, e.dim, &mut fx.bubble_surface_particles);
                        }
                        ArrowStepOut::None => {}
                        ArrowStepOut::HitPlayer { slot, damage, kind } => fx.arrow_hits_player.push((slot, damage, kind, e.eid, *owner_eid, pos_before)),
                        ArrowStepOut::HitMob { ent_idx, damage, kind } => fx.arrow_hits_mob.push((ent_idx, damage, kind, e.eid, *owner_eid, pos_before, vel_before)),
                        ArrowStepOut::HitBlock { pos, cleared_crit } => {
                            if cleared_crit { fx.meta_frames.push((e.eid, out::frame(out::Meta::new(e.eid).byte(8, 0).finish()))); }
                            let len = (vel_before[0] * vel_before[0] + vel_before[1] * vel_before[1] + vel_before[2] * vel_before[2]).sqrt().max(1e-6);
                            let bx = (pos[0] + vel_before[0] / len * 1e-3).floor() as i32;
                            let by = (pos[1] + vel_before[1] / len * 1e-3).floor() as i32;
                            let bz = (pos[2] + vel_before[2] / len * 1e-3).floor() as i32;
                            let ds = [(pos[1] - by as f64).abs(), (pos[1] - (by + 1) as f64).abs(), (pos[2] - bz as f64).abs(), (pos[2] - (bz + 1) as f64).abs(), (pos[0] - bx as f64).abs(), (pos[0] - (bx + 1) as f64).abs()];
                            let mut face = 1u8;
                            let mut best = f64::MAX;
                            for (fi, &d) in ds.iter().enumerate() { if d < best { best = d; face = fi as u8; } }
                            fx.arrow_block_hits.push((e.dim, BlockPos::new(bx, by, bz), face, pos));
                        }
                    }
                    return;
                }
                if let Kind::Throwable { kind, owner_eid } = e.kind {
                    use ai::path_type::BlockLookup as _;
                    let pos_before = e.pos;
                    if let Some(hit) = super::projectile::step_throwable(
                        e.eid, e.age, e.no_gravity, &mut e.pos, &mut e.vel, &mut e.removed, kind, owner_eid, tick_num,
                        |x, y, z| cache.get_block(x, y, z),
                        |st| (ai::path_type::table().flags(st) & ai::path_type::PT_WATER) != 0,
                        |s, v, mt, skip| player_idx.raycast_player(e.dim, s, v, mt, skip, super::projectile::ray_aabb_t),
                        |s, v, mt, skip| spatial_grid.raycast_mob(e.dim, s, v, mt, skip, super::projectile::ray_aabb_t).map(|(idx, _, t)| (idx, t)),
                    ) {
                        fx.throwable_hits.push(hit);
                    } else if !e.removed {
                        let mode = if matches!(kind, super::projectile::ThrowableKind::EnderPearl) { ai::fluid::BubbleMode::Standard } else { ai::fluid::BubbleMode::Projectile };
                        ai::fluid::step_bubble_column(cache, pos_before, e.pos, 0.25, 0.25, mode, &mut e.vel, e.dim, &mut fx.bubble_surface_particles);
                    }
                    return;
                }
                if let Kind::HurtingProj { kind, owner_eid } = e.kind {
                    use ai::path_type::BlockLookup as _;
                    let (pos_before, (w, h)) = (e.pos, e.size());
                    if let Some(hit) = super::projectile::step_hurting_proj(
                        e.eid, e.age, &mut e.pos, &mut e.vel, &mut e.removed, kind, owner_eid,
                        |x, y, z| cache.get_block(x, y, z),
                        |st| (ai::path_type::table().flags(st) & ai::path_type::PT_WATER) != 0,
                        |s, v, mt, skip| player_idx.raycast_player(e.dim, s, v, mt, skip, super::projectile::ray_aabb_t),
                        |s, v, mt, skip| spatial_grid.raycast_mob(e.dim, s, v, mt, skip, super::projectile::ray_aabb_t).map(|(idx, _, t)| (idx, t)),
                    ) {
                        fx.hurting_hits.push(hit);
                    } else if !e.removed {
                        ai::fluid::step_bubble_column(cache, pos_before, e.pos, w, h, ai::fluid::BubbleMode::Projectile, &mut e.vel, e.dim, &mut fx.bubble_surface_particles);
                    }
                    return;
                }
                if let Kind::SpecialProj { .. } = &e.kind {
                    let pos_before = e.pos;
                    let (w, h) = e.size();
                    if let Kind::SpecialProj { kind, owner_eid } = &mut e.kind {
                        if let super::projectile::SpecialProjKind::FishingBobber(bob) = kind {
                            let mut bob_copy = *bob;
                            let oeid = *owner_eid;
                            let bob_out = ai::systems::fishing::step_bobber_ent(
                                e,
                                oeid,
                                &mut bob_copy,
                                cache,
                                &player_idx,
                                &spatial_grid,
                                &item_snaps,
                                global_raining,
                                tick_num,
                                |c, p, v, og| move_box_cached_opt(c, p, v, 0.25, 0.25, og, 0.0, false).1,
                            );
                            if let Kind::SpecialProj { kind: super::projectile::SpecialProjKind::FishingBobber(b), .. } = &mut e.kind {
                                *b = bob_copy;
                            }
                            if !e.removed && bob_copy.state != super::projectile::FishHookState::HookedInEntity {
                                ai::fluid::step_bubble_column(cache, pos_before, e.pos, 0.25, 0.25, ai::fluid::BubbleMode::Projectile, &mut e.vel, e.dim, &mut fx.bubble_surface_particles);
                            }
                            if !bob_out.is_empty() {
                                fx.special_outs.push((e.dim, super::projectile::SpecialProjOut::FishingTick {
                                    eid: e.eid,
                                    owner_eid: oeid,
                                    out: bob_out,
                                }));
                            }
                            return;
                        }
                        use ai::path_type::BlockLookup as _;
                        let apply_bubble = matches!(kind, super::projectile::SpecialProjKind::ShulkerBullet { .. } | super::projectile::SpecialProjKind::FireworkRocket { attached_player: None, .. });
                        let out = super::projectile::step_special_proj(
                            e.eid,
                            e.age,
                            &mut e.pos,
                            &mut e.vel,
                            &mut e.removed,
                            kind,
                            *owner_eid,
                            |x, y, z| cache.get_block(x, y, z),
                            |st| (ai::path_type::table().flags(st) & ai::path_type::PT_WATER) != 0,
                            |tp, tm| {
                                if let Some(ps) = tp {
                                    player_idx.by_slot(ps).map(|p| p.pos)
                                } else if let Some(meid) = tm {
                                    spatial_grid.by_eid(meid).map(|s| s.pos)
                                } else {
                                    None
                                }
                            },
                            |s, v, mt, skip| player_idx.raycast_player(e.dim, s, v, mt, skip, super::projectile::ray_aabb_t),
                            |s, v, mt, skip| spatial_grid.raycast_mob(e.dim, s, v, mt, skip, super::projectile::ray_aabb_t).map(|(idx, _, t)| (idx, t)),
                        );
                        if !e.removed && apply_bubble {
                            ai::fluid::step_bubble_column(cache, pos_before, e.pos, w, h, ai::fluid::BubbleMode::Projectile, &mut e.vel, e.dim, &mut fx.bubble_surface_particles);
                        }
                        if !matches!(out, super::projectile::SpecialProjOut::None) {
                            fx.special_outs.push((e.dim, out));
                        }
                    }
                    return;
                }
                let half_w = e.size().0 * 0.5;
                if let Kind::Boat(boat) = &mut e.kind {
                    let prev = e.pos;
                    fx.push_boat_tick_out(e.eid, ai::vehicle::step_boat(cache, &mut e.pos, &mut e.vel, &mut e.rot, &mut e.on_ground, e.no_gravity, boat));
                    clamp_border(e.dim, prev, &mut e.pos, &mut e.vel, half_w);
                    return;
                }
                if let Kind::Minecart(mc) = &mut e.kind {
                    let prev = e.pos;
                    let has_p = passengers_ref.get(&e.eid).is_some_and(|v| !v.is_empty());
                    mc.new_behavior = minecart_improvements;
                    mc.max_speed_bps = max_cart_speed;
                    let vout = ai::vehicle::step_minecart(cache, &mut e.pos, &mut e.vel, &mut e.rot, &mut e.on_ground, e.no_gravity, has_p, mc);
                    clamp_border(e.dim, prev, &mut e.pos, &mut e.vel, half_w);
                    if let Some(exp) = vout.explode { e.removed = true; if tnt_explodes { fx.explode.push((e.dim, exp, vout.explode_radius.max(1.0))); } }
                    if vout.hopper_suck { fx.hopper_carts.push((e.eid, e.pos)); }
                    if vout.eject_passengers { fx.eject_vehicles.push(e.eid); }
                    if vout.command_block_activated { fx.cmdblock_carts.push(e.eid); }
                    if let Some(lit) = vout.fuel_changed { fx.meta_frames.push((e.eid, out::frame(out::Meta::new(e.eid).boolean(13, lit).finish()))); }
                    if vout.spawner_spawn { fx.spawner_carts.push((e.dim, e.pos, tick_num ^ (e.eid as u64))); }
                    if let Some(bp) = vout.bubble_surface_pos { fx.bubble_surface_particles.push((e.dim, bp)); }
                    return;
                }
                if let Kind::AreaEffectCloud(cloud) = &mut e.kind {
                    let (pulse, dirty_radius, dirty_wait) = cloud.step(e.eid, e.age, e.pos, &mut e.removed);
                    if dirty_radius.is_some() || dirty_wait.is_some() {
                        let mut m = out::Meta::new(e.eid);
                        if let Some(r) = dirty_radius { m = m.float(8, r); }
                        if let Some(w) = dirty_wait { m = m.boolean(9, w); }
                        fx.meta_frames.push((e.eid, out::frame(m.finish())));
                    }
                    if let Some(pulse) = pulse { fx.cloud_pulses.push((e.dim, pulse)); }
                    return;
                }
                if let Kind::Utility(uk) = &mut e.kind {
                    let uout = ai::misc_ent::step_utility(cache, e.eid, e.dim, e.age, &mut e.pos, &mut e.vel, &mut e.on_ground, e.no_gravity, &mut e.removed, dim_borders[e.dim.index()], &hanging_snaps, uk);
                    match uout {
                        ai::misc_ent::UtilityTickOut::None => {}
                        ai::misc_ent::UtilityTickOut::BubbleSurface { dim, pos } => fx.bubble_surface_particles.push((dim, pos)),
                        other => fx.utility_outs.push((e.dim, other)),
                    }
                    return;
                }
                if e.asleep && !wakes.is_empty() {
                    let k = cell(e.pos);
                    if wakes.contains(&k) || wakes.contains(&[k[0], k[1] - 1, k[2]]) { e.asleep = false; }
                }
                if e.asleep {
                    // resting TNT: only the fuse counts down
                    if let Kind::Tnt { fuse } = &mut e.kind {
                        *fuse -= 1;
                        if *fuse <= 0 { e.removed = true; if tnt_explodes { fx.explode.push((e.dim, [e.pos[0], e.pos[1] + 0.06125, e.pos[2]], 4.0)); } }
                    }
                    return;
                }
                if let Kind::Item { pickup_delay, .. } = &mut e.kind {
                    // 32767 means never: it does not count down
                    if *pickup_delay > 0 && *pickup_delay != 32767 {
                        *pickup_delay -= 1;
                    }
                }
                if let Kind::XpOrb { .. } = e.kind {
                    let fluid = ai::fluid::sample_entity_fluids(cache, e.pos, 0.5, 0.5, 0.25, true);
                    fluid.apply_currents(&mut e.vel, false);
                    let near = player_idx.nearest_player(e.dim, e.pos, 8.0, false).map(|(ps, _)| ps.pos);
                    crate::item_drops::apply_xp_orb_accel(e.pos, &mut e.vel, fluid.eye_in_water, e.no_gravity, near);
                    let (prev_pos, fall_speed) = (e.pos, e.vel[1]);
                    let _ = move_box_cached_opt(cache, &mut e.pos, &mut e.vel, 0.5, 0.5, &mut e.on_ground, 0.0, true);
                    clamp_border(e.dim, prev_pos, &mut e.pos, &mut e.vel, 0.25);
                    ai::fluid::step_bubble_column(cache, prev_pos, e.pos, 0.5, 0.5, ai::fluid::BubbleMode::Standard, &mut e.vel, e.dim, &mut fx.bubble_surface_particles);
                    crate::item_drops::apply_xp_orb_drag(&mut e.vel, e.on_ground, fall_speed);
                    if e.age >= 6000 { e.removed = true; }
                    return;
                }
                if let Kind::Other { living } = e.kind {
                    if living {
                        let (prev_pos, (w, h)) = (e.pos, e.size());
                        super::entity_data::travel_no_ai(worlds[e.dim.index()], e);
                        clamp_border(e.dim, prev_pos, &mut e.pos, &mut e.vel, w * 0.5);
                        if ai::fluid::step_bubble_column(cache, prev_pos, e.pos, w, h, ai::fluid::BubbleMode::Standard, &mut e.vel, e.dim, &mut fx.bubble_surface_particles) { e.asleep = false; }
                    }
                    return;
                }
                // ItemEntity, PrimedTnt, FallingBlock: vanilla fluid currents + bubble columns + gravity + collision
                let (w, h) = e.size();
                if matches!(e.kind, Kind::Item { .. }) {
                    use ai::path_type::BlockLookup as _;
                    let empty_stack = match &e.kind {
                        Kind::Item { stack, .. } => stack.is_empty(),
                        _ => true,
                    };
                    if empty_stack || e.pos[1] < e.dim.min_y() as f64 - 64.0 {
                        e.removed = true;
                        return;
                    }
                    let fluid = ai::fluid::sample_entity_fluids(cache, e.pos, w, h, 0.11, true);
                    crate::item_drops::apply_item_fluid_step(&mut e.vel, fluid.in_water(), fluid.water_height, fluid.in_lava(), fluid.lava_height, e.no_gravity);
                    let prev_pos = e.pos;
                    let pre_vy = e.vel[1];
                    let (delta, _) = move_box_cached_opt(cache, &mut e.pos, &mut e.vel, w, h, &mut e.on_ground, 0.0, true);
                    clamp_border(e.dim, prev_pos, &mut e.pos, &mut e.vel, w * 0.5);
                    ai::fluid::apply_non_living_bounce(cache, e.pos, &mut e.vel, pre_vy, delta[1], e.on_ground);
                    fluid.apply_currents(&mut e.vel, false);
                    ai::fluid::step_bubble_column(cache, prev_pos, e.pos, w, h, ai::fluid::BubbleMode::Standard, &mut e.vel, e.dim, &mut fx.bubble_surface_particles);
                    let fr = if e.on_ground {
                        let below = cache.get_block(e.pos[0].floor() as i32, (e.pos[1] - 0.999999).floor() as i32, e.pos[2].floor() as i32);
                        ai::block_friction(rine_data::get().blocks.state(below).block) as f64
                    } else { 1.0 };
                    crate::item_drops::apply_item_drag(&mut e.vel, e.on_ground, fr);
                    if !ent_meta.get(&e.eid).is_some_and(|m| m.invulnerable) {
                        let hz = ai::fluid::fluid_table().hazard(cache.get_block(e.pos[0].floor() as i32, e.pos[1].floor() as i32, e.pos[2].floor() as i32));
                        let (dmg, lava_hurt) = match &e.kind {
                            Kind::Item { stack, .. } => crate::item_drops::stack_hazard_damage(stack, fluid.in_lava(), (hz & ai::fluid::HZ_CACTUS) != 0, (hz & ai::fluid::HZ_FIRE) != 0, (hz & ai::fluid::HZ_SOUL_FIRE) != 0),
                            _ => (0, false),
                        };
                        if dmg > 0 {
                            if let Kind::Item { stack, health, .. } = &mut e.kind {
                                *health = health.saturating_sub(dmg);
                                if lava_hurt && (*health <= 0 || e.age % 10 == 0) {
                                    fx.sounds.push((e.dim, "minecraft:entity.generic.burn", 3, e.pos, 0.4, 2.0 + (rand_f64(tick_num ^ (e.eid as u64)) as f32) * 0.4));
                                }
                                if *health <= 0 {
                                    e.removed = true;
                                    if stack.patch.is_some() { fx.destroyed_containers.push((e.dim, e.pos, stack.clone())); }
                                }
                            }
                        }
                    }
                    if e.age >= 6000 { e.removed = true; }
                    return;
                }
                if !e.no_gravity { e.vel[1] -= 0.04; }
                let (prev_pos, pre_vy) = (e.pos, e.vel[1]);
                let (delta, _) = move_box_cached(cache, &mut e.pos, &mut e.vel, e.rot[0], w, h, &mut e.on_ground, 0.0);
                clamp_border(e.dim, prev_pos, &mut e.pos, &mut e.vel, w * 0.5);
                let block_bounced = matches!(e.kind, Kind::Tnt { .. }) && ai::fluid::apply_non_living_bounce(cache, e.pos, &mut e.vel, pre_vy, delta[1], e.on_ground);
                let in_bubble = ai::fluid::step_bubble_column(cache, prev_pos, e.pos, w, h, ai::fluid::BubbleMode::Standard, &mut e.vel, e.dim, &mut fx.bubble_surface_particles);
                match &mut e.kind {
                    Kind::Tnt { fuse } => {
                        e.vel = [e.vel[0] * 0.98, e.vel[1] * 0.98, e.vel[2] * 0.98];
                        if e.on_ground {
                            e.vel[0] *= 0.7; e.vel[2] *= 0.7;
                            if !block_bounced { e.vel[1] *= -0.5; }
                        }
                        let fluid = ai::fluid::sample_entity_fluids(cache, e.pos, w, h, 0.15, true);
                        fluid.apply_currents(&mut e.vel, false);
                        *fuse -= 1;
                        if *fuse <= 0 { e.removed = true; if tnt_explodes { fx.explode.push((e.dim, [e.pos[0], e.pos[1] + 0.06125, e.pos[2]], 4.0)); } }
                    }
                    Kind::Falling { state } => {
                        use ai::path_type::BlockLookup as _;
                        if prev_pos[1] > e.pos[1] { e.fall_dist += (prev_pos[1] - e.pos[1]) as f32; }
                        e.vel[1] *= 0.98;
                        let cell = BlockPos::new(e.pos[0].floor() as i32, e.pos[1].floor() as i32, e.pos[2].floor() as i32);
                        let clipped = crate::game::blocks::falling::water_clip_step(*state, prev_pos, e.pos, |bp| worlds[e.dim.index()].get_block(bp.x, bp.y, bp.z));
                        let stuck = clipped.is_some() || crate::game::blocks::falling::stuck_in_water(*state, cache.get_block(cell.x, cell.y, cell.z));
                        if ai::misc_ent::FallingBlockConfig::should_despawn_age(e.age) { e.removed = true; }
                        else if e.on_ground || stuck || e.pos[1] < e.dim.min_y() as f64 - 64.0 {
                            e.removed = true;
                            let land_bp = clipped.unwrap_or_else(|| BlockPos::new(cell.x, if stuck { cell.y } else { e.pos[1].round() as i32 }, cell.z));
                            fx.land.push((e.eid, land_bp, *state, e.dim, e.fall_dist));
                        }
                    }
                    _ => {}
                }
                // TNT on the ground with no velocity is at rest: sleep it (unless inside a bubble column)
                if matches!(e.kind, Kind::Tnt { .. }) && !e.removed && !in_bubble && e.on_ground && e.vel == [0.0; 3] {
                    e.asleep = true;
                }
            };
    let (fx, tramples): (ai::effects::EntityFx, Vec<_>) = if g.entities.list.len() < 1536 {
        let (mut fx, mut tramples, mut caches) = (ai::effects::EntityFx::default(), Vec::new(), make_caches());
        for (ent_idx, e) in g.entities.list.iter_mut().enumerate() { step_ent(&mut fx, &mut tramples, &mut caches, ent_idx, e); }
        (fx, tramples)
    } else {
        g.entities.list.par_iter_mut().enumerate().fold(|| (ai::effects::EntityFx::default(), Vec::new(), make_caches()), |(mut fx, mut tr, mut caches), (ent_idx, e)| { step_ent(&mut fx, &mut tr, &mut caches, ent_idx, e); (fx, tr, caches) }).map(|(fx, tr, _)| (fx, tr)).reduce(|| (ai::effects::EntityFx::default(), Vec::new()), |(fx1, mut tr1), (fx2, tr2)| { tr1.extend(tr2); (ai::effects::EntityFx::merge(fx1, fx2), tr1) })
    };

    g.entities.wakes_scratch = wakes;

    // Vanilla `ThrownEnderpearl.tick`: keep a 40-tick radius-2 (`ENDER_PEARL`) ticket on active ender pearls.
    for e in &g.entities.list {
        if !e.removed && matches!(e.kind, Kind::Throwable { kind: super::projectile::ThrowableKind::EnderPearl, .. }) {
            let w = match e.dim {
                rine_world::DimensionId::Overworld => &mut g.world,
                rine_world::DimensionId::Nether => &mut g.extra_worlds[0],
                rine_world::DimensionId::End => &mut g.extra_worlds[1],
            };
            w.add_ender_pearl_ticket(e.chunk());
        }
    }

    pf.push(("physics", lap_ms(&mut pt)));

    // ---- parallel A* batch solve across all 3 dimensions
    if !fx.path_reqs.is_empty() {
        let solved = ai::pathfind::solve_paths_parallel([&g.world, &g.extra_worlds[0], &g.extra_worlds[1]], &fx.path_reqs);
        for (req, res) in fx.path_reqs.iter().zip(solved.into_iter()) {
            if let Some(e) = g.entities.list.get_mut(req.ent_idx) {
                let pos = e.pos;
                if let Kind::Mob(mob) = &mut e.kind { ai::apply_path(mob, pos, res); }
            }
        }
    }
    pf.push(("pathfind", lap_ms(&mut pt)));

    // ---- deterministic main-thread side effects (mobs, projectiles, vehicles, utilities, falling, blasts)
    if !tramples.is_empty() {
        let mob_grief = g.rules.bool("mob_griefing");
        for (dim, bp, fall, w, h, seed) in tramples {
            super::blocks::misc::trample_by_entity(g, dim, bp, fall, w, h, false, mob_grief, seed);
        }
    }
    ai::effects::apply_all_fx(g, fx, &spatial_grid);
    g.entities.spatial_grid = spatial_grid;
    g.entities.item_frames = item_frames;
    ai::systems::world_events::runtime::tick_world_events(g);
    ai::systems::world_events::runtime::tick_leashes(g);
    if g.entities.list.iter().any(|e| !e.removed && ai::push::can_be_collided_with(e)) {
        for p in g.players.iter_mut().flatten() {
            if !p.dead && p.gamemode != 3 {
                let prev_y = p.pos[1] - p.vel[1];
                ai::push::resolve_solid_entity_standing(&mut p.pos, &mut p.vel, &mut p.on_ground, 0.3, prev_y, p.eid, &g.entities.list);
            }
        }
    }
    pf.push(("effects", lap_ms(&mut pt)));

    // ---- item merging (vanilla: every 2 ticks while moving, 40 ticks at rest) and pickup
    let mut item_cells = std::mem::take(&mut g.entities.item_cells);
    fill_item_cells(&mut item_cells, &g.entities.list);
    if !item_cells.is_empty() {
        let idx = ItemIndex { cells: &item_cells };
        if g.tick % 2 == 0 {
            let full_pass = g.tick % 40 == 0;
            let mut scratch = std::mem::take(&mut g.entities.merge_scratch);
            merge_items(&mut g.entities, &idx, &mut scratch, full_pass);
            g.entities.merge_scratch = scratch;
        }
        pickup(g, &idx);
    }
    g.entities.item_cells = item_cells;
    for (puuid, parent_ty, partner_ty, child_ty) in ai::interact_mob::tick_mob_breeding(&mut g.entities, &mut g.next_eid, &mut g.ent_meta) {
        if let Some(slot) = g.players.iter().position(|o| o.as_ref().is_some_and(|p| p.uuid == puuid)) {
            if let Some(p) = g.player(slot) { p.stats.increment(crate::stats::StatKey::custom(crate::stats::custom::ANIMALS_BRED), 1); }
            g.check_bred_animals_advancements(slot, parent_ty, partner_ty, child_ty);
        }
    }
    pf.push(("items", lap_ms(&mut pt)));

    // ---- movement packets: one encode per moved entity (sequential below 512 to avoid rayon stalls)
    let encode_move = |scratch: &mut bytes::BytesMut, e: &mut Ent| {
                if e.removed {
                    return None;
                }
                let moved = e.pos != e.sent_pos;
                let vel_changed = e.vel != e.sent_vel;
                let (rot_changed, head_changed, head_rot) = match &e.kind {
                    Kind::Mob(m) => (
                        out::angle(e.rot[0]) != out::angle(m.sent_rot[0]) || out::angle(e.rot[1]) != out::angle(m.sent_rot[1]),
                        out::angle(m.y_head_rot) != out::angle(m.sent_head_rot),
                        Some(m.y_head_rot),
                    ),
                    _ => (false, false, None),
                };
                if !moved && !vel_changed && !rot_changed && !head_changed {
                    return None;
                }
                let info = e.info();
                let interval = info.update_interval.clamp(1, 1 << 20);
                let dv = (0..3).map(|i| (e.vel[i] - e.sent_vel[i]).abs()).fold(0.0, f64::max);
                let dv_sq: f64 = (0..3).map(|i| { let d = e.vel[i] - e.sent_vel[i]; d * d }).sum();
                let impulse = dv > 0.3 || (matches!(e.kind, Kind::Item { .. }) && dv_sq > 0.01);
                if !impulse && (e.age + e.eid) % interval != 0 {
                    return None;
                }
                if scratch.capacity() < 128 {
                    scratch.reserve(4096);
                }
                let old = (e.sent_pos[0], e.sent_pos[1], e.sent_pos[2]);
                let new = (e.pos[0], e.pos[1], e.pos[2]);
                let rot_arg = if matches!(e.kind, Kind::Mob(_) | Kind::Boat(_) | Kind::Minecart(_)) {
                    Some((e.rot[0], e.rot[1]))
                } else {
                    None
                };
                if moved {
                    let mv = if ((e.age + e.eid) / interval) % 6 == 0 { None } else { out::move_entity(e.eid, old, new, rot_arg, e.on_ground) };
                    let mv = mv.unwrap_or_else(|| out::position_sync(e.eid, new.0, new.1, new.2, e.rot[0], e.rot[1], e.on_ground));
                    push_framed(scratch, &mv);
                } else if rot_changed {
                    let r = out::rotate_entity(e.eid, e.rot[0], e.rot[1], e.on_ground);
                    push_framed(scratch, &r);
                }
                if let Some(hy) = head_rot {
                    if head_changed {
                        let h = out::head_rot(e.eid, hy);
                        push_framed(scratch, &h);
                    }
                }
                let is_item = matches!(e.kind, Kind::Item { .. });
                let dv_sq = (e.vel[0] - e.sent_vel[0]).powi(2)
                    + (e.vel[1] - e.sent_vel[1]).powi(2)
                    + (e.vel[2] - e.sent_vel[2]).powi(2);
                let send_vel = vel_changed && info.track_deltas && (!is_item || dv_sq > 0.01);
                if send_vel {
                    let m = out::entity_motion(e.eid, e.vel[0], e.vel[1], e.vel[2]);
                    push_framed(scratch, &m);
                    e.sent_vel = e.vel;
                }
                e.sent_pos = e.pos;
                if let Kind::Mob(m) = &mut e.kind {
                    m.sent_rot = e.rot;
                    m.sent_head_rot = m.y_head_rot;
                }
                Some((e.eid, scratch.split().freeze()))
            };
    if g.entities.list.len() < 1536 {
        let mut scratch = bytes::BytesMut::with_capacity(4096);
        for e in g.entities.list.iter_mut() { if let Some(m) = encode_move(&mut scratch, e) { g.entities.moves.push(m); } }
    } else {
        g.entities.moves.extend(g.entities.list.par_iter_mut().map_init(|| bytes::BytesMut::with_capacity(4096), encode_move).filter_map(|x| x).collect::<Vec<_>>());
    }
    pf.push(("moves", lap_ms(&mut pt)));
    let removed_stores: Vec<(i32, rine_world::DimensionId, [f64; 3])> = g.entities.list.iter().filter(|e| e.removed && matches!(e.kind, Kind::Boat(b) if b.has_chest) || (e.removed && matches!(e.kind, Kind::Minecart(mc) if matches!(mc.kind, ai::vehicle::MinecartKind::Chest | ai::vehicle::MinecartKind::Hopper)))).map(|e| (e.eid, e.dim, e.pos)).collect();
    for (veid, dim, pos) in removed_stores {
        for st in super::containers::close_and_remove_entity_store(g, veid) {
            if !st.is_empty() { spawn_item_in(g, dim, [pos[0], pos[1] + 0.5, pos[2]], [0.0, 0.2, 0.0], st, 10); }
        }
    }
    let gone = g.entities.removed.len();
    g.entities.compact();
    for eid in &g.entities.removed[gone..] { g.ent_meta.remove(eid); g.entities.world_events.unregister_vibration_listener(*eid); }
    ai::spawn::tick_spawner(g);
    pf.push(("compact", lap_ms(&mut pt)));
    let total: f64 = pf.iter().map(|x| x.1).sum();
    if total > 30.0 && std::env::var_os("RINE_PROFILE").is_some() {
        eprintln!("ENTITY {:.1} {:?}", total, pf.iter().map(|(n, m)| format!("{n}={m:.1}")).collect::<Vec<_>>());
    }
}

use crate::item_drops::{item_cell, ItemIndex};

fn fill_item_cells(cells: &mut Vec<([i32; 3], usize)>, list: &[Ent]) {
    cells.clear();
    for (i, e) in list.iter().enumerate() {
        if !e.removed && matches!(e.kind, Kind::Item { .. } | Kind::XpOrb { .. } | Kind::Arrow { in_ground: true, pickup: 1 | 2, .. }) {
            cells.push((item_cell(e.pos), i));
        }
    }
    if cells.len() > 1 {
        cells.sort_unstable();
    }
}

/// `ItemEntity.isMergable` plus the stack, pickup delay, health, and position.
fn mergeable(e: &Ent) -> Option<(Stack, i32, i16, [f64; 3])> {
    match &e.kind {
        Kind::Item { stack, pickup_delay, health }
            if !e.removed && *pickup_delay != 32767 && e.age != -32768 && e.age < 6000 && stack.count < max_stack(stack.item) =>
        {
            Some((stack.clone(), *pickup_delay, *health, e.pos))
        }
        _ => None,
    }
}

/// `ItemEntity.mergeWithNeighbours`: items of the same kind (item and components)
/// within 0.5 blocks horizontally and overlapping vertically merge when the
/// combined count fits in one stack. The smaller stack is absorbed into the
/// other one (ties: this entity is absorbed). The receiver takes the larger
/// pickup delay and the younger age, and its count is sent as metadata.
fn merge_items(ents: &mut Entities, idx: &ItemIndex<'_>, scratch: &mut Vec<usize>, full_pass: bool) {
    for i in 0..ents.list.len() {
        if let Kind::XpOrb { value: vi, .. } = ents.list[i].kind {
            if !full_pass || ents.list[i].removed {
                continue;
            }
            let dim_i = ents.list[i].dim;
            let pos = ents.list[i].pos;
            let eidi = ents.list[i].eid;
            scratch.clear();
            idx.range(item_cell([pos[0] - 0.5, pos[1] - 0.5, pos[2] - 0.5]), item_cell([pos[0] + 0.5, pos[1] + 0.5, pos[2] + 0.5]), |j| scratch.push(j));
            for &j in scratch.iter() {
                if j <= i || ents.list[i].removed || ents.list[j].removed || ents.list[j].dim != dim_i { continue; }
                let Kind::XpOrb { value: vj, count: cj } = ents.list[j].kind else { continue };
                if vi != vj || (ents.list[j].eid - eidi).rem_euclid(40) != 0 { continue; }
                let pj = ents.list[j].pos;
                if (pj[0] - pos[0]).abs() > 0.5 || (pj[1] - pos[1]).abs() > 0.5 || (pj[2] - pos[2]).abs() > 0.5 { continue; }
                let age_j = ents.list[j].age;
                ents.list[j].removed = true;
                if let Kind::XpOrb { count: ci, .. } = &mut ents.list[i].kind { *ci = ci.saturating_add(cj); }
                ents.list[i].age = ents.list[i].age.min(age_j);
            }
            continue;
        }
        let Some((_, _, _, pos)) = mergeable(&ents.list[i]) else { continue };
        let dim_i = ents.list[i].dim;
        if !full_pass {
            let e = &ents.list[i];
            if e.on_ground && (e.vel[0] * e.vel[0] + e.vel[2] * e.vel[2]) <= 1e-6 && e.age >= 40 { continue; }
        }
        scratch.clear();
        idx.range(item_cell([pos[0] - 0.5, pos[1] - 0.25, pos[2] - 0.5]), item_cell([pos[0] + 0.5, pos[1] + 0.25, pos[2] + 0.5]), |j| scratch.push(j));
        for &j in scratch.iter() {
            if j == i || ents.list[j].dim != dim_i { continue; }
            let Some((si, _, _, pi)) = mergeable(&ents.list[i]) else { break };
            let Some((sj, _, _, pj)) = mergeable(&ents.list[j]) else { continue };
            if !si.same_kind(&sj) || (pj[0] - pi[0]).abs() > 0.5 || (pj[2] - pi[2]).abs() > 0.5 || (pj[1] - pi[1]).abs() >= 0.25 || si.count + sj.count > max_stack(si.item) { continue; }
            // the smaller stack is absorbed; ties absorb `i` into `j`
            let (donor, recv, sd, sr) = if sj.count < si.count { (j, i, sj, si) } else { (i, j, si, sj) };
            let total = sr.count + sd.count;
            let dd = match &ents.list[donor].kind { Kind::Item { pickup_delay, .. } => *pickup_delay, _ => 0 };
            let (rd, rh) = match &ents.list[recv].kind { Kind::Item { pickup_delay, health, .. } => (*pickup_delay, *health), _ => (0, 5) };
            let (da, ra) = (ents.list[donor].age, ents.list[recv].age);
            ents.list[donor].removed = true;
            let r = &mut ents.list[recv];
            r.kind = Kind::Item { stack: sr.with_count(total), pickup_delay: rd.max(dd), health: rh };
            r.age = ra.min(da);
            let eid = r.eid;
            ents.extra.push((eid, out::frame(out::Meta::new(eid).item(8, &sr.with_count(total)).finish())));
            if donor == i {
                break;
            }
        }
    }
}

fn pickup(g: &mut Game, idx: &ItemIndex<'_>) {
    for p in g.players.iter_mut().flatten() {
        p.xp_pickup_cooldown = p.xp_pickup_cooldown.saturating_sub(1);
    }
    let mut picks: Vec<(usize, i32, Stack)> = Vec::new();
    let mut xp_picks: Vec<(usize, i32, i32)> = Vec::new();
    let mut arrow_picks: Vec<(usize, i32, u8)> = Vec::new();
    {
        let ents = &g.entities;
        for p in g.players.iter().flatten() {
            if p.dead || p.gamemode == 3 {
                continue;
            }
            let can_xp = p.xp_pickup_cooldown == 0;
            let lo = item_cell([p.pos[0] - 1.425, p.pos[1] - 0.6, p.pos[2] - 1.425]);
            let hi = item_cell([p.pos[0] + 1.425, p.pos[1] + 2.4, p.pos[2] + 1.425]);
            idx.range(lo, hi, |i| {
                let e = &ents.list[i];
                if e.removed || e.dim != p.dim {
                    return;
                }
                match &e.kind {
                    Kind::Item { stack, pickup_delay, .. } => {
                        if *pickup_delay > 0 {
                            return;
                        }
                        let dx = e.pos[0] - p.pos[0];
                        let dy = e.pos[1] - (p.pos[1] + 0.9);
                        let dz = e.pos[2] - p.pos[2];
                        if dx.abs() < 1.425 && dy.abs() < 1.5 && dz.abs() < 1.425 {
                            picks.push((p.slot, e.eid, stack.clone()));
                        }
                    }
                    Kind::XpOrb { value, .. } if can_xp => {
                        let dx = e.pos[0] - p.pos[0];
                        let dy = e.pos[1] - p.pos[1];
                        let dz = e.pos[2] - p.pos[2];
                        if dx.abs() < 0.85 && dy >= -0.35 && dy <= 2.1 && dz.abs() < 0.85 {
                            xp_picks.push((p.slot, e.eid, *value));
                        }
                    }
                    Kind::Arrow { in_ground: true, pickup, .. } if *pickup == 1 || (*pickup == 2 && p.gamemode == 1) => {
                        let dx = e.pos[0] - p.pos[0];
                        let dy = e.pos[1] - p.pos[1];
                        let dz = e.pos[2] - p.pos[2];
                        if dx.abs() < 0.7 && dy >= -0.3 && dy <= 2.0 && dz.abs() < 0.7 {
                            arrow_picks.push((p.slot, e.eid, *pickup));
                        }
                    }
                    _ => {}
                }
            });
        }
    }
    let mut taken = ahash::AHashSet::new();
    for (slot, eid, stack) in picks {
        if !taken.insert(eid) {
            continue;
        }
        let Some(p) = g.player(slot) else { continue };
        let orig_count = stack.count;
        let picked_item = stack.item;
        let left = p.inv.add(stack.clone());
        let got = orig_count - left;
        if got <= 0 {
            taken.remove(&eid);
            continue;
        }
        let collector = p.eid;
        let inv = p.inventory_packet();
        p.send(inv);
        let (unlocked_recipes, pkt) = p.recipe_book.unlock_for_item(picked_item);
        if let Some(pkt) = pkt { p.send(pkt); }
        g.award_stat(slot, crate::stats::StatKey::picked_up(picked_item), got);
        let f = out::frame(out::take_item(eid, collector, got));
        g.entities.extra.push((eid, f.clone()));
        if let Some(p) = g.player(slot) {
            p.out.push(f);
        }
        if let Some(i) = g.entities.slot_of(eid) {
            let e = &mut g.entities.list[i];
            if left > 0 {
                let rest = stack.with_count(left);
                if let Kind::Item { stack: s, .. } = &mut e.kind {
                    *s = rest.clone();
                }
                g.entities.extra.push((eid, out::frame(out::Meta::new(eid).item(8, &rest).finish())));
                taken.remove(&eid);
            } else {
                e.removed = true;
            }
        }
        if !unlocked_recipes.is_empty() {
            let rcat = crate::components::recipe_book::catalog();
            for rid in unlocked_recipes {
                if let Some(entry) = rcat.get(rid) {
                    g.check_recipe_unlocked_advancements(slot, entry.key());
                }
            }
        }
        if let Some((thrower_ty, thrower_eid)) = g.entities.adv.item_thrower(eid) {
            if thrower_eid != collector {
                g.check_thrown_item_picked_up_by_player_advancements(slot, &stack.with_count(got), thrower_ty);
            }
            if left == 0 {
                g.entities.adv.remove_item_thrower(eid);
            }
        }
        super::track::equipment_changed(g, slot);
        g.check_inventory_advancements(slot);
    }

    // `AbstractArrow.playerTouch`: pick up in-ground arrows
    if !arrow_picks.is_empty() {
        static ARROW_ITEM: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        let arrow_item = *ARROW_ITEM.get_or_init(|| rine_data::get().items.by_name("arrow").map_or(0, |i| i.id));
        static SPECTRAL_ITEM: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        let spectral_item = *SPECTRAL_ITEM.get_or_init(|| rine_data::get().items.by_name("spectral_arrow").map_or(0, |i| i.id));
        for (slot, arrow_eid, mode) in arrow_picks {
            if !taken.insert(arrow_eid) {
                continue;
            }
            let pickup_stack = g.entities.slot_of(arrow_eid).and_then(|idx| {
                if let Kind::Arrow { kind, .. } = g.entities.list[idx].kind {
                    match kind {
                        ArrowKind::Spectral => (spectral_item != 0).then(|| Stack::new(spectral_item, 1)),
                        ArrowKind::Tipped(pr) => {
                            let st = Stack::from_potion("tipped_arrow", pr, g.entities.custom_potions.get(&arrow_eid));
                            (!st.is_empty()).then_some(st)
                        }
                        _ => (arrow_item != 0).then(|| Stack::new(arrow_item, 1)),
                    }
                } else {
                    None
                }
            });
            let Some(p) = g.player(slot) else { continue };
            let creative = p.gamemode == 1;
            let picked = if mode == 1 { creative || pickup_stack.is_some_and(|st| p.inv.add(st) == 0) } else { creative };
            if !picked { taken.remove(&arrow_eid); continue; }
            let collector = p.eid;
            if mode == 1 && !creative { let inv = p.inventory_packet(); p.send(inv); }
            let f = out::frame(out::take_item(arrow_eid, collector, 1));
            g.entities.extra.push((arrow_eid, f.clone()));
            if let Some(p) = g.player(slot) { p.out.push(f); }
            if let Some(i) = g.entities.slot_of(arrow_eid) { g.entities.list[i].removed = true; }
            super::track::equipment_changed(g, slot);
            g.check_inventory_advancements(slot);
        }
    }

    // `ExperienceOrb.playerTouch`: takeXpDelay = 2, take packet, award XP, pickup sound
    for (slot, orb_eid, val) in xp_picks {
        let Some((peid, ppos)) = g.players.get(slot).and_then(|o| o.as_ref()).and_then(|p| (!p.dead && p.gamemode != 3 && p.xp_pickup_cooldown == 0).then_some((p.eid, p.pos))) else { continue };
        let Some(orb_idx) = g.entities.slot_of(orb_eid) else { continue };
        {
            let e = &mut g.entities.list[orb_idx];
            if e.removed { continue; }
            if let Kind::XpOrb { count, .. } = &mut e.kind {
                *count = count.saturating_sub(1);
                if *count == 0 { e.removed = true; }
            } else { continue; }
        }
        let xp_left = super::durability::mending_repair_player(g, slot, val);
        let (xp_pkt, level_sounds) = if xp_left > 0 {
            let (pkt, sounds) = super::cmd::commands::experience::award_points_pure(g, peid, xp_left, g.tick as i64);
            (Some(pkt), sounds)
        } else { (None, Vec::new()) };
        let take_f = out::frame(out::take_item(orb_eid, peid, 1));
        g.entities.extra.push((orb_eid, take_f.clone()));
        if let Some(p) = g.player(slot) {
            p.xp_pickup_cooldown = 2;
            p.out.push(take_f);
            if let Some(pkt) = xp_pkt { p.send(pkt); }
        }
        let pitch = 0.55 + (rand_f64(g.tick ^ (orb_eid as u64)) as f32) * 0.7;
        super::track::sound_near(g, "minecraft:entity.experience_orb.pickup", 7, ppos, 0.1, pitch, None);
        for lvl in level_sounds {
            let vol = if lvl > 30 { 1.0 } else { lvl as f32 / 30.0 };
            super::track::sound_near(g, "minecraft:entity.player.levelup", 7, ppos, vol * 0.75, 1.0, None);
        }
    }
    let mob_pickups = ai::equip::tick_mob_item_pickup(&mut g.entities, &mut g.next_eid, g.rules.bool("mob_griefing"));
    for (ieid, picked_stack, mob_ty) in mob_pickups {
        if let Some((_, thrower_eid)) = g.entities.adv.item_thrower(ieid) {
            if let Some(&owner_slot) = g.by_eid.get(&thrower_eid) {
                g.check_thrown_item_picked_up_by_entity_advancements(owner_slot, &picked_stack, mob_ty);
            }
        }
    }
}

#[cfg(test)]
#[path = "entity_tests.rs"]
mod tests;
