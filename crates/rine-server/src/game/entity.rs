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

pub use super::projectile::ThrowableKind;
use super::projectile::{ArrowStepOut, MobHitSnap, ThrowableHit};

#[derive(Clone, Debug)]
pub enum Kind {
    Item { stack: Stack, pickup_delay: i32 },
    Tnt { fuse: i32 },
    Falling { state: u16 },
    /// Simulated arrow projectile (`AbstractArrow`).
    Arrow { owner_eid: i32, damage: f32, in_ground: bool, in_ground_time: u16, pickup: u8, crit: bool },
    /// Simulated thrown projectile (`Snowball`, `ThrownEgg`, `ThrownEnderpearl`).
    Throwable { kind: ThrowableKind, owner_eid: i32 },
    /// Simulated experience orb (`ExperienceOrb`).
    XpOrb { value: i32, count: u16 },
    /// Simulated living mob with vanilla AI, pathfinding, and combat state.
    Mob(Box<ai::MobState>),
    /// Non-mob types (or non-AI living entities such as armor stands / mannequins).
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
    pub vel: [f64; 3],
    pub on_ground: bool,
    pub age: i32,
    pub removed: bool,
    pub sent_pos: [f64; 3],
    pub sent_vel: [f64; 3],
    /// Resting TNT: physics is skipped until a block under it changes or a blast
    /// pushes it. Its fuse still counts down.
    pub asleep: bool,
    /// Base synched data that differs from the defaults (custom name, flags),
    /// encoded once for every new viewer. See `entity_data::refresh_meta`.
    pub spawn_meta: Option<Bytes>,
    /// `data` of the spawn packet for types other than falling blocks.
    pub spawn_data: i32,
}

const NO_SLOT: u32 = u32::MAX;

impl Ent {
    pub fn new(eid: i32, uuid: Uuid, ty: u16, mut kind: Kind, pos: [f64; 3], vel: [f64; 3]) -> Self {
        if let Kind::Mob(m) = &mut kind {
            m.reseed(eid);
        }
        Ent { eid, uuid, ty, kind, rot: [0.0; 2], no_gravity: false, pos, vel, on_ground: false, age: 0, removed: false, sent_pos: pos, sent_vel: vel, asleep: false, spawn_meta: None, spawn_data: 0 }
    }
    pub fn info(&self) -> &'static rine_data::entities::EntityType {
        &rine_data::get().entities.list[self.ty as usize]
    }
    /// `clientTrackingRange`, in chunks.
    pub fn track_range(&self) -> i32 {
        self.info().track_range
    }
    /// `(width, height)` of the bounding box.
    pub fn size(&self) -> (f64, f64) {
        let t = self.info();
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

/// Reusable scratch for O(P + C) chunk-near-players collection across ticks and spawner.
#[derive(Default)]
pub(super) struct MacroGridScratch {
    pub(super) player_chunks: AHashSet<ChunkPos>,
    pub(super) pc_vec: Vec<ChunkPos>,
    seen: AHashSet<ChunkPos>,
    map: AHashMap<(i32, i32), u32>,
    counts: Vec<u32>,
    starts: Vec<u32>,
    cursors: Vec<u32>,
    items: Vec<ChunkPos>,
}

/// Collects loaded chunks within Chebyshev `radius` of any player chunk in `sc.pc_vec` in O(P + C).
pub(super) fn collect_chunks_near_players(
    world: &super::world::World,
    radius: i32,
    sc: &mut MacroGridScratch,
    mut emit: impl FnMut(ChunkPos),
) {
    let pc_vec = &sc.pc_vec;
    if pc_vec.is_empty() {
        return;
    }
    let side = (2 * radius + 1).max(1) as usize;
    let area = pc_vec.len().saturating_mul(side.saturating_mul(side));
    if pc_vec.len() <= 16 && world.chunks.len() <= area {
        for &cp in world.chunks.keys() {
            if pc_vec.iter().any(|p| (p.x - cp.x).abs() <= radius && (p.z - cp.z).abs() <= radius) {
                emit(cp);
            }
        }
        return;
    }
    if area < world.chunks.len() {
        let single = pc_vec.len() == 1;
        if !single {
            sc.seen.clear();
            let need = area.saturating_sub(sc.seen.capacity());
            if need > 0 {
                sc.seen.reserve(need);
            }
        }
        for &pc in pc_vec {
            for dx in -radius..=radius {
                for dz in -radius..=radius {
                    let q = ChunkPos::new(pc.x + dx, pc.z + dz);
                    if world.chunks.contains_key(&q) && (single || sc.seen.insert(q)) {
                        emit(q);
                    }
                }
            }
        }
        return;
    }
    // Coarse 2D CSR grid guarantees O(P + C) even for thousands of spread players
    let shift = ((radius as u32).max(1) + 1).next_power_of_two().trailing_zeros();
    sc.map.clear();
    sc.counts.clear();
    for &pc in pc_vec {
        let k = (pc.x >> shift, pc.z >> shift);
        let cid = match sc.map.get(&k) {
            Some(&id) => id,
            None => {
                let id = sc.counts.len() as u32;
                sc.map.insert(k, id);
                sc.counts.push(0);
                id
            }
        };
        sc.counts[cid as usize] += 1;
    }
    sc.starts.clear();
    sc.starts.reserve(sc.counts.len() + 1);
    let mut sum = 0u32;
    sc.starts.push(0);
    for &c in &sc.counts {
        sum += c;
        sc.starts.push(sum);
    }
    sc.cursors.clear();
    sc.cursors.extend_from_slice(&sc.starts[..sc.counts.len()]);
    sc.items.resize(sum as usize, ChunkPos::new(0, 0));
    for &pc in pc_vec {
        let cid = sc.map[&(pc.x >> shift, pc.z >> shift)] as usize;
        let dst = &mut sc.cursors[cid];
        sc.items[*dst as usize] = pc;
        *dst += 1;
    }
    for &cp in world.chunks.keys() {
        let bx = cp.x >> shift;
        let bz = cp.z >> shift;
        'hit: for dx in -1..=1 {
            for dz in -1..=1 {
                let Some(&cid) = sc.map.get(&(bx + dx, bz + dz)) else { continue };
                let slice = &sc.items[sc.starts[cid as usize] as usize..sc.starts[cid as usize + 1] as usize];
                for p in slice {
                    if (p.x - cp.x).abs() <= radius && (p.z - cp.z).abs() <= radius {
                        emit(cp);
                        break 'hit;
                    }
                }
            }
        }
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
    /// Per-`MobCategory` live non-persistent mob counts for O(1) `NaturalSpawner` caps.
    pub mob_counts: [i32; 8],
    /// Total live `Kind::Mob` entities (fast skip for push/cramming).
    pub(super) mob_total: usize,
    /// Reusable scratch buffer for `ItemIndex` across ticks.
    item_cells: Vec<([i32; 3], usize)>,
    /// Reusable scratch buffer for item merging across ticks.
    merge_scratch: Vec<usize>,
    /// Reusable scratch buffers for wakes, push/cramming, tracking, and chunk filters.
    wakes_scratch: AHashSet<[i32; 3]>,
    push_scratch: ai::push::PushScratch,
    near_scratch: MacroGridScratch,
    sim_chunks_scratch: AHashSet<ChunkPos>,
    pub(super) spawn_near_scratch: MacroGridScratch,
    pub(super) spawn_chunks: Vec<ChunkPos>,
    pub(super) spawn_pending: Vec<(u16, [f64; 3], f32)>,
    pub(super) track_scratch: super::track::TrackScratch,
    /// Reusable snapshot of alive mobs for projectile raycasts (empty when no projectiles are airborne).
    mob_hit_snaps: Vec<MobHitSnap>,
}

impl Entities {
    pub fn slot_of(&self, eid: i32) -> Option<usize> {
        let s = *self.slot.get(eid as usize)?;
        (s != NO_SLOT).then_some(s as usize)
    }
    pub fn get(&self, eid: i32) -> Option<&Ent> {
        self.slot_of(eid).map(|i| &self.list[i])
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
    pub fn spawn_xp_orbs(&mut self, next_eid: &mut i32, pos: [f64; 3], mut amount: i32, mut seed: u64) {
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
            e.rot[0] = (r1 * 360.0) as f32;
            self.spawn(e);
        }
    }

    /// Vanilla `BowItem.releaseUsing` -> `Projectile.shootFromRotation` for player-fired arrows.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_player_arrow(
        &mut self,
        next_eid: &mut i32,
        owner_eid: i32,
        eye: [f64; 3],
        yaw_deg: f32,
        pitch_deg: f32,
        owner_vel: [f64; 3],
        owner_on_ground: bool,
        power: f32,
        pickup: u8,
        crit: bool,
        seed: u64,
    ) -> i32 {
        let vel = super::projectile::shoot_from_rotation(yaw_deg, pitch_deg, 0.0, power * 3.0, 1.0, owner_vel, owner_on_ground, seed);
        let pos = [eye[0], eye[1] - 0.1, eye[2]];
        let horiz = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
        let yaw = vel[0].atan2(vel[2]).to_degrees() as f32;
        let pitch = vel[1].atan2(horiz).to_degrees() as f32;
        let eid = *next_eid;
        *next_eid += 1;
        let mut e = Ent::new(
            eid,
            Uuid::new_v4(),
            super::entity_data::ids().arrow,
            Kind::Arrow { owner_eid, damage: 2.0, in_ground: false, in_ground_time: 0, pickup, crit },
            pos,
            vel,
        );
        e.rot = [yaw, pitch];
        e.sent_pos = pos;
        e.sent_vel = vel;
        e.spawn_data = owner_eid;
        self.spawn(e);
        eid
    }

    /// Vanilla `SnowballItem`/`EggItem`/`EnderpearlItem.use` -> `Projectile.shootFromRotation`.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_throwable(
        &mut self,
        next_eid: &mut i32,
        kind: ThrowableKind,
        owner_eid: i32,
        eye: [f64; 3],
        yaw_deg: f32,
        pitch_deg: f32,
        owner_vel: [f64; 3],
        owner_on_ground: bool,
        seed: u64,
    ) -> i32 {
        let vel = super::projectile::shoot_from_rotation(yaw_deg, pitch_deg, 0.0, 1.5, 1.0, owner_vel, owner_on_ground, seed);
        let pos = [eye[0], eye[1] - 0.1, eye[2]];
        let ids = super::entity_data::ids();
        let ty = match kind {
            ThrowableKind::Snowball => ids.snowball,
            ThrowableKind::Egg => ids.egg,
            ThrowableKind::EnderPearl => ids.ender_pearl,
        };
        let horiz = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
        let yaw = vel[0].atan2(vel[2]).to_degrees() as f32;
        let pitch = vel[1].atan2(horiz).to_degrees() as f32;
        let eid = *next_eid;
        *next_eid += 1;
        let mut e = Ent::new(eid, Uuid::new_v4(), ty, Kind::Throwable { kind, owner_eid }, pos, vel);
        e.rot = [yaw, pitch];
        e.sent_pos = pos;
        e.sent_vel = vel;
        e.spawn_data = owner_eid;
        self.spawn(e);
        eid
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

/// Packs spawn + metadata frames for an entity into a single contiguous `Bytes` buffer.
pub fn spawn_frame_packed(e: &Ent) -> Bytes {
    let mut buf = BytesMut::with_capacity(128);
    let v = (e.vel[0], e.vel[1], e.vel[2]);
    // `getAddEntityPacket`: falling blocks carry their state in `data`
    let data = match e.kind {
        Kind::Falling { state } => state as i32,
        _ => e.spawn_data,
    };
    let (yaw, pitch) = (e.rot[0], e.rot[1]);
    let head_yaw = match &e.kind {
        Kind::Mob(m) => m.y_head_rot,
        _ => yaw,
    };
    let add = out::add_entity(e.eid, e.uuid, e.ty as u32, e.pos[0], e.pos[1], e.pos[2], v, pitch, yaw, head_yaw, data);
    push_framed(&mut buf, &add);
    match &e.kind {
        Kind::Item { stack, .. } => push_framed(&mut buf, &out::Meta::new(e.eid).item(8, stack).finish()),
        Kind::Tnt { fuse } => {
            let tnt = rine_data::get().blocks.default_state("tnt");
            push_framed(&mut buf, &out::Meta::new(e.eid).varint(8, *fuse).block_state(9, tnt).finish());
        }
        Kind::Mob(m) => {
            if let Some(raw) = m.spawn_metadata_raw(e.eid) {
                push_framed(&mut buf, &raw);
            }
        }
        Kind::XpOrb { value, .. } => {
            push_framed(&mut buf, &out::Meta::new(e.eid).varint(8, *value).finish());
        }
        Kind::Arrow { crit: true, .. } => {
            push_framed(&mut buf, &out::Meta::new(e.eid).byte(8, 1).finish());
        }
        Kind::Falling { .. } | Kind::Arrow { .. } | Kind::Throwable { .. } | Kind::Other { .. } => {}
    }
    if let Some(m) = &e.spawn_meta {
        buf.extend_from_slice(m);
    }
    buf.freeze()
}

pub fn spawn_item(g: &mut Game, pos: [f64; 3], vel: [f64; 3], stack: Stack, pickup_delay: i32) {
    if stack.is_empty() {
        return;
    }
    let eid = g.alloc_eid();
    g.entities.spawn(Ent::new(eid, Uuid::new_v4(), super::entity_data::ids().item, Kind::Item { stack, pickup_delay }, pos, vel));
}

pub fn spawn_tnt(g: &mut Game, pos: [f64; 3], fuse: i32) {
    let eid = g.alloc_eid();
    let a = rand_f64(eid as u64) * std::f64::consts::TAU;
    let vel = [-a.sin() * 0.02, 0.2, -a.cos() * 0.02];
    g.entities.spawn(Ent::new(eid, Uuid::new_v4(), super::entity_data::ids().tnt, Kind::Tnt { fuse }, pos, vel));
}

pub fn spawn_falling(g: &mut Game, pos: [f64; 3], state: u16) {
    let eid = g.alloc_eid();
    g.entities.spawn(Ent::new(eid, Uuid::new_v4(), super::entity_data::ids().falling_block, Kind::Falling { state }, pos, [0.0; 3]));
}

pub fn spawn_mob(g: &mut Game, ty: u16, pos: [f64; 3]) -> i32 {
    let eid = g.alloc_eid();
    let kind = super::entity_data::other_kind(ty);
    let mut e = Ent::new(eid, Uuid::new_v4(), ty, kind, pos, [0.0; 3]);
    e.sent_pos = pos;
    g.entities.spawn(e);
    g.ent_meta.entry(eid).or_default();
    eid
}

pub fn spawn_arrow(g: &mut Game, owner_eid: i32, pos: [f64; 3], vel: [f64; 3], damage: f32, pickup: u8, crit: bool) -> i32 {
    let eid = g.alloc_eid();
    let horiz = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
    let yaw = (vel[0].atan2(vel[2]).to_degrees()) as f32;
    let pitch = (vel[1].atan2(horiz).to_degrees()) as f32;
    let mut e = Ent::new(
        eid,
        Uuid::new_v4(),
        super::entity_data::ids().arrow,
        Kind::Arrow { owner_eid, damage, in_ground: false, in_ground_time: 0, pickup, crit },
        pos,
        vel,
    );
    e.rot = [yaw, pitch];
    e.sent_pos = pos;
    e.sent_vel = vel;
    e.spawn_data = owner_eid;
    g.entities.spawn(e);
    eid
}

/// Drop an item from a player's view direction (Q key / creative drop).
pub fn drop_from_player(g: &mut Game, slot: usize, stack: Stack, thrown: bool) {
    let Some(p) = g.player(slot) else { return };
    let eye = p.eye();
    let (yaw, pitch) = (p.yaw.to_radians() as f64, p.pitch.to_radians() as f64);
    let sp = if thrown { 0.3 } else { 0.1 };
    let vel = [-yaw.sin() * pitch.cos() * sp, -pitch.sin() * sp + 0.1, yaw.cos() * pitch.cos() * sp];
    spawn_item(g, [eye[0], eye[1] - 0.3, eye[2]], vel, stack, 40);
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
    let y0 = ((r[1] - 1.0).floor() as i32).max(rine_world::MIN_Y);
    let y1 = ((r[4] + 1e-7).floor() as i32).min(rine_world::MAX_Y);
    let z0 = (r[2] - 1e-7).floor() as i32;
    let z1 = (r[5] + 1e-7).floor() as i32;
    if x0 > x1 || y0 > y1 || z0 > z1 {
        return;
    }
    let cx0 = x0 >> 4;
    let cx1 = x1 >> 4;
    let cz0 = z0 >> 4;
    let cz1 = z1 >> 4;
    let sy0 = ((y0 - rine_world::MIN_Y) >> 4) as usize;
    let sy1 = ((y1 - rine_world::MIN_Y) >> 4) as usize;
    if cx0 == cx1 && cz0 == cz1 {
        if let Some(chunk) = chunk_at(cx0, cz0) {
            boxes_in_chunk(chunk, b, cx0, cz0, x0, x1, y0, y1, z0, z1, sy0, sy1, out);
        }
        return;
    }
    for cx in cx0..=cx1 {
        for cz in cz0..=cz1 {
            let Some(chunk) = chunk_at(cx, cz) else { continue };
            boxes_in_chunk(chunk, b, cx, cz, x0, x1, y0, y1, z0, z1, sy0, sy1, out);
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
    sy0: usize,
    sy1: usize,
    out: &mut Vec<[f64; 6]>,
) {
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
        let sec_y = rine_world::MIN_Y + (sy as i32) * 16;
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
    let _ = move_box_inner(w, &mut e.pos, &mut e.vel, e.eid, e.age, width, height, &mut e.on_ground, 0.0);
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
    thread_local! {
        static BOXES: std::cell::RefCell<Vec<[f64; 6]>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut chunk_at = |cx, cz| cache.chunk_of(cx, cz);
    BOXES.with(|b| match b.try_borrow_mut() {
        Ok(mut boxes) => move_with(&mut chunk_at, pos, vel, 0, 0, width, height, on_ground, step_height, &mut boxes),
        Err(_) => move_with(&mut chunk_at, pos, vel, 0, 0, width, height, on_ground, step_height, &mut Vec::new()),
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
) -> ([f64; 3], bool) {
    // one collision buffer per worker thread: no allocation per entity
    thread_local! {
        static BOXES: std::cell::RefCell<Vec<[f64; 6]>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut chunk_at = |cx, cz| w.chunks.get(&ChunkPos::new(cx, cz)).map(|s| &*s.chunk);
    BOXES.with(|b| match b.try_borrow_mut() {
        Ok(mut boxes) => move_with(&mut chunk_at, pos, vel, eid, age, width, height, on_ground, step_height, &mut boxes),
        Err(_) => move_with(&mut chunk_at, pos, vel, eid, age, width, height, on_ground, step_height, &mut Vec::new()),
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
    if inside(boxes, &bb) {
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
    let h_collided = d[0] != v[0] || d[2] != v[2];
    let now_ground = v[1] < 0.0 && d[1] != v[1];
    if step_up > 0.0 && (*on_ground || now_ground) && h_collided {
        // Vanilla `Entity.collide` step-up probe
        let up = clip(boxes, &bb, 1, step_up);
        let mut s_bb = bb;
        s_bb[1] += up;
        s_bb[4] += up;
        let s_horiz = if v[0].abs() < v[2].abs() {
            let m2 = clip(boxes, &s_bb, 2, v[2]);
            s_bb[2] += m2;
            s_bb[5] += m2;
            let m0 = clip(boxes, &s_bb, 0, v[0]);
            s_bb[0] += m0;
            s_bb[3] += m0;
            [m0, up, m2]
        } else {
            let m0 = clip(boxes, &s_bb, 0, v[0]);
            s_bb[0] += m0;
            s_bb[3] += m0;
            let m2 = clip(boxes, &s_bb, 2, v[2]);
            s_bb[2] += m2;
            s_bb[5] += m2;
            [m0, up, m2]
        };
        let drop = clip(boxes, &s_bb, 1, -up + v[1]);
        let sd = [s_horiz[0], up + drop, s_horiz[2]];
        if sd[0] * sd[0] + sd[2] * sd[2] > d[0] * d[0] + d[2] * d[2] {
            d = sd;
        }
    }

    pos[0] += d[0];
    pos[1] += d[1];
    pos[2] += d[2];
    *on_ground = v[1] < 0.0 && d[1] != v[1];
    for i in 0..3 {
        if d[i] != v[i] {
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

pub fn tick(g: &mut Game) {
    let mut pt = Instant::now();
    let mut pf: Vec<(&'static str, f64)> = Vec::new();
    // Blocks changed since the last entity tick. A sleeping TNT wakes when the
    // block it rests on (cell below) or the cell it is in changed.
    let mut wakes = std::mem::take(&mut g.entities.wakes_scratch);
    wakes.clear();
    for p in g.world.wake.drain(..) {
        wakes.insert([p.x, p.y, p.z]);
    }
    pf.push(("wake", lap_ms(&mut pt)));

    // ---- O(P + C) simulation chunk set (used for both pushing and physics)
    let sim_r = g.shared.config.simulation_distance as i32 + 2;
    let mut near_sc = std::mem::take(&mut g.entities.near_scratch);
    near_sc.player_chunks.clear();
    near_sc.pc_vec.clear();
    for p in g.players.iter().flatten() {
        let pc = p.chunk();
        if near_sc.player_chunks.insert(pc) {
            near_sc.pc_vec.push(pc);
        }
    }
    let mut sim_chunks = std::mem::take(&mut g.entities.sim_chunks_scratch);
    sim_chunks.clear();
    collect_chunks_near_players(&g.world, sim_r, &mut near_sc, |cp| {
        sim_chunks.insert(cp);
    });

    // ---- parallel mob-mob pushing and max_entity_cramming
    if g.entities.mob_total > 0 {
        let max_cramming = g.rules.int("max_entity_cramming");
        let mut push_scratch = std::mem::take(&mut g.entities.push_scratch);
        let cram_hits = ai::push::run_push_and_cramming(&mut g.entities.list, &g.players, Some(&sim_chunks), &mut push_scratch, max_cramming);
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

    // ---- parallel physics
    let world = &g.world;
    let player_idx = ai::goals::PlayerIndex::from_players(&g.players);
    let day_time = g.day_time;
    let tick_num = g.tick;
    let difficulty = super::cmd::commands::world::difficulty(g);
    let mob_rules = ai::MobRules {
        fall_damage: g.rules.bool("fall_damage"),
        fire_damage: g.rules.bool("fire_damage"),
        drowning_damage: g.rules.bool("drowning_damage"),
    };
    let ent_meta = &g.ent_meta;

    let mut mob_snaps = std::mem::take(&mut g.entities.mob_hit_snaps);
    mob_snaps.clear();
    let has_airborne_proj = g.entities.list.iter().any(|e| {
        !e.removed && matches!(e.kind, Kind::Arrow { in_ground: false, .. } | Kind::Throwable { .. })
    });
    if has_airborne_proj {
        for (idx, e) in g.entities.list.iter().enumerate() {
            if e.removed {
                continue;
            }
            if let Kind::Mob(m) = &e.kind {
                if !m.dead && m.health > 0.0 {
                    let (w, h) = e.size();
                    mob_snaps.push(MobHitSnap { ent_idx: idx, eid: e.eid, pos: e.pos, hw: w * 0.5 + 0.3, h: h + 0.3 });
                }
            }
        }
    }

    #[derive(Default)]
    struct Fx {
        explode: Vec<[f64; 3]>,
        land: Vec<(BlockPos, u16, i32)>,
        path_reqs: Vec<ai::pathfind::PathRequest>,
        mob_attacks: Vec<(usize, f32, i32, [f64; 3])>,
        shoot_arrows: Vec<(i32, ai::goals::ArrowShoot)>,
        arrow_hits_player: Vec<(usize, f32, i32, [f64; 3])>,
        arrow_hits_mob: Vec<(usize, f32, i32, [f64; 3], [f64; 3])>,
        arrow_block_hits: Vec<[f64; 3]>,
        throwable_hits: Vec<ThrowableHit>,
        deaths: Vec<(i32, u16, [f64; 3], u64)>,
        poofs: Vec<i32>,
        hurt_events: Vec<(i32, &'static str)>,
        meta_frames: Vec<(i32, Bytes)>,
    }
    let fx: Fx = g
        .entities
        .list
        .par_iter_mut()
        .enumerate()
        .fold(
            || (Fx::default(), ai::path_type::ChunkBlockCache::new(world)),
            |(mut fx, mut cache), (ent_idx, e)| {
                if e.removed {
                    return (fx, cache);
                }
                let c = e.chunk();
                if !sim_chunks.contains(&c) {
                    return (fx, cache); // frozen outside simulation distance or unloaded chunk
                }
                // ItemEntity.tick: Age -32768 never ages (and never despawns)
                if !(e.age == -32768 && matches!(e.kind, Kind::Item { .. })) {
                    e.age += 1;
                }
                if let Kind::Mob(_) = e.kind {
                    let info = e.info();
                    let (width, height, eye_height) = (info.width as f64, info.height as f64, info.eye_height);
                    let (glowing, invuln) = ent_meta.get(&e.eid).map_or((false, false), |m| (m.glowing, m.invulnerable));
                    let mut pos = e.pos;
                    let mut vel = e.vel;
                    let mut rot = e.rot;
                    let mut on_ground = e.on_ground;
                    let mut removed = e.removed;
                    let Kind::Mob(mob) = &mut e.kind else { unreachable!() };
                    let out = ai::tick_mob(
                        &mut cache,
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
                        tick_num,
                        day_time,
                        difficulty,
                        mob_rules,
                        width,
                        height,
                        eye_height,
                    );
                    e.pos = pos;
                    e.vel = vel;
                    e.rot = rot;
                    e.on_ground = on_ground;
                    e.removed = removed;
                    if let Some(req) = out.path_req {
                        fx.path_reqs.push(req);
                    }
                    if let Some(atk) = out.attack_player {
                        fx.mob_attacks.push(atk);
                    }
                    if let Some(shoot) = out.shoot_arrow {
                        fx.shoot_arrows.push((e.eid, shoot));
                    }
                    if let Some(exp) = out.explode {
                        fx.explode.push(exp);
                    }
                    if let Some(cause) = out.hurt_event {
                        fx.hurt_events.push((e.eid, cause));
                    }
                    if let Some(mf) = out.meta_frame {
                        fx.meta_frames.push((e.eid, mf));
                    }
                    if out.died {
                        fx.deaths.push((e.eid, e.ty, pos, mob.rng));
                    }
                    if out.poof {
                        fx.poofs.push(e.eid);
                    }
                    return (fx, cache);
                }
                if let Kind::Arrow { owner_eid, damage, in_ground, in_ground_time, crit, .. } = &mut e.kind {
                    use ai::path_type::BlockLookup as _;
                    let vel_before = e.vel;
                    let pos_before = e.pos;
                    let out = super::projectile::step_arrow(
                        e.eid,
                        e.age,
                        e.no_gravity,
                        &mut e.pos,
                        &mut e.vel,
                        &mut e.rot,
                        &mut e.removed,
                        *owner_eid,
                        *damage,
                        in_ground,
                        in_ground_time,
                        crit,
                        tick_num,
                        &mob_snaps,
                        |x, y, z| cache.get_block(x, y, z),
                        |st| (ai::path_type::table().flags(st) & ai::path_type::PT_WATER) != 0,
                        |s, v, mt, skip| player_idx.raycast_player(s, v, mt, skip, super::projectile::ray_aabb_t),
                    );
                    match out {
                        ArrowStepOut::None => {}
                        ArrowStepOut::HitPlayer { slot, damage } => fx.arrow_hits_player.push((slot, damage, *owner_eid, pos_before)),
                        ArrowStepOut::HitMob { ent_idx, damage } => fx.arrow_hits_mob.push((ent_idx, damage, *owner_eid, pos_before, vel_before)),
                        ArrowStepOut::HitBlock { pos, cleared_crit } => {
                            if cleared_crit {
                                fx.meta_frames.push((e.eid, out::frame(out::Meta::new(e.eid).byte(8, 0).finish())));
                            }
                            fx.arrow_block_hits.push(pos);
                        }
                    }
                    return (fx, cache);
                }
                if let Kind::Throwable { kind, owner_eid } = e.kind {
                    use ai::path_type::BlockLookup as _;
                    if let Some(hit) = super::projectile::step_throwable(
                        e.eid,
                        e.age,
                        e.no_gravity,
                        &mut e.pos,
                        &mut e.vel,
                        &mut e.removed,
                        kind,
                        owner_eid,
                        tick_num,
                        &mob_snaps,
                        |x, y, z| cache.get_block(x, y, z),
                        |st| (ai::path_type::table().flags(st) & ai::path_type::PT_WATER) != 0,
                        |s, v, mt, skip| player_idx.raycast_player(s, v, mt, skip, super::projectile::ray_aabb_t),
                    ) {
                        fx.throwable_hits.push(hit);
                    }
                    return (fx, cache);
                }
                if e.asleep && !wakes.is_empty() {
                    let k = cell(e.pos);
                    if wakes.contains(&k) || wakes.contains(&[k[0], k[1] - 1, k[2]]) {
                        e.asleep = false;
                    }
                }
                if e.asleep {
                    // resting TNT: only the fuse counts down
                    if let Kind::Tnt { fuse } = &mut e.kind {
                        *fuse -= 1;
                        if *fuse <= 0 {
                            e.removed = true;
                            fx.explode.push([e.pos[0], e.pos[1] + 0.06125, e.pos[2]]);
                        }
                    }
                    return (fx, cache);
                }
                if let Kind::Item { pickup_delay, .. } = &mut e.kind {
                    // 32767 means never: it does not count down
                    if *pickup_delay > 0 && *pickup_delay != 32767 {
                        *pickup_delay -= 1;
                    }
                }
                if let Kind::XpOrb { .. } = e.kind {
                    use ai::path_type::BlockLookup as _;
                    let bx = e.pos[0].floor() as i32;
                    let by = (e.pos[1] + 0.25).floor() as i32;
                    let bz = e.pos[2].floor() as i32;
                    let in_water = rine_data::get().blocks.has(cache.get_block(bx, by, bz), rine_data::blocks::flag::WATER);
                    if in_water {
                        e.vel[0] *= 0.99;
                        e.vel[1] = (e.vel[1] + 0.0005).min(0.06);
                        e.vel[2] *= 0.99;
                    } else if !e.no_gravity {
                        e.vel[1] -= 0.03;
                    }
                    if let Some((ps, _d2)) = player_idx.nearest_player(e.pos, 8.0, false) {
                        let ppos = ps.pos;
                        let dx = ppos[0] - e.pos[0];
                        let dy = ppos[1] + 0.81 - e.pos[1];
                        let dz = ppos[2] - e.pos[2];
                        let d2 = dx * dx + dy * dy + dz * dz;
                        if d2 > 1e-8 && d2 < 64.0 {
                            let dist = d2.sqrt();
                            let power = 1.0 - dist / 8.0;
                            let scale = power * power * 0.1 / dist;
                            e.vel[0] += dx * scale;
                            e.vel[1] += dy * scale;
                            e.vel[2] += dz * scale;
                        }
                    }
                    let fall_speed = e.vel[1];
                    let _ = move_box_cached(&mut cache, &mut e.pos, &mut e.vel, e.rot[0], 0.5, 0.5, &mut e.on_ground, 0.0);
                    let fr = if e.on_ground { 0.6 * 0.98 } else { 0.98 };
                    e.vel[0] *= fr;
                    e.vel[1] *= 0.98;
                    e.vel[2] *= fr;
                    if e.on_ground && fall_speed < -0.03 {
                        e.vel[1] = -fall_speed * 0.4;
                    }
                    if e.age >= 6000 {
                        e.removed = true;
                    }
                    return (fx, cache);
                }
                if let Kind::Other { living } = e.kind {
                    if living {
                        super::entity_data::travel_no_ai(world, e);
                    }
                    return (fx, cache);
                }
                // All kinds gravity + collide first; the kind-specific tail runs after
                // (kept out of the match so `move_ent(e)` never overlaps a kind borrow).
                if !e.no_gravity {
                    e.vel[1] -= 0.04;
                }
                let (w, h) = e.size();
                let _ = move_box_cached(&mut cache, &mut e.pos, &mut e.vel, e.rot[0], w, h, &mut e.on_ground, 0.0);
                match &mut e.kind {
                    Kind::Item { .. } => {
                        let fr = if e.on_ground { 0.6 * 0.98 } else { 0.98 };
                        e.vel[0] *= fr;
                        e.vel[1] *= 0.98;
                        e.vel[2] *= fr;
                        if e.on_ground {
                            e.vel[1] *= -0.5;
                        }
                        if e.age >= 6000 {
                            e.removed = true;
                        }
                    }
                    Kind::Tnt { fuse } => {
                        e.vel[0] *= 0.98;
                        e.vel[1] *= 0.98;
                        e.vel[2] *= 0.98;
                        if e.on_ground {
                            e.vel[0] *= 0.7;
                            e.vel[2] *= 0.7;
                            e.vel[1] *= -0.5;
                        }
                        *fuse -= 1;
                        if *fuse <= 0 {
                            e.removed = true;
                            fx.explode.push([e.pos[0], e.pos[1] + 0.06125, e.pos[2]]);
                        }
                    }
                    Kind::Falling { state } => {
                        use ai::path_type::BlockLookup as _;
                        e.vel[1] *= 0.98;
                        // concrete powder in water stops in the water cell (`isStuckInWater`)
                        let cell = BlockPos::new(e.pos[0].floor() as i32, e.pos[1].floor() as i32, e.pos[2].floor() as i32);
                        let stuck = crate::game::blocks::falling::stuck_in_water(*state, cache.get_block(cell.x, cell.y, cell.z));
                        if e.on_ground || stuck || e.pos[1] < rine_world::MIN_Y as f64 - 64.0 {
                            e.removed = true;
                            let y = if stuck { cell.y } else { e.pos[1].round() as i32 };
                            fx.land.push((BlockPos::new(cell.x, y, cell.z), *state, e.eid));
                        }
                    }
                    Kind::Mob(_) | Kind::Arrow { .. } | Kind::Throwable { .. } | Kind::XpOrb { .. } | Kind::Other { .. } => {}
                }
                // TNT on the ground with no velocity is at rest: sleep it
                if matches!(e.kind, Kind::Tnt { .. }) && !e.removed && e.on_ground && e.vel == [0.0; 3] {
                    e.asleep = true;
                }
                (fx, cache)
            },
        )
        .map(|(fx, _)| fx)
        .reduce(Fx::default, |mut a, b| {
            a.explode.extend(b.explode);
            a.land.extend(b.land);
            a.path_reqs.extend(b.path_reqs);
            a.mob_attacks.extend(b.mob_attacks);
            a.shoot_arrows.extend(b.shoot_arrows);
            a.arrow_hits_player.extend(b.arrow_hits_player);
            a.arrow_hits_mob.extend(b.arrow_hits_mob);
            a.arrow_block_hits.extend(b.arrow_block_hits);
            a.throwable_hits.extend(b.throwable_hits);
            a.deaths.extend(b.deaths);
            a.poofs.extend(b.poofs);
            a.hurt_events.extend(b.hurt_events);
            a.meta_frames.extend(b.meta_frames);
            a
        });

    g.entities.wakes_scratch = wakes;
    g.entities.near_scratch = near_sc;
    g.entities.sim_chunks_scratch = sim_chunks;
    g.entities.mob_hit_snaps = mob_snaps;

    pf.push(("physics", lap_ms(&mut pt)));

    // ---- parallel A* batch solve
    if !fx.path_reqs.is_empty() {
        let solved = ai::pathfind::solve_paths_parallel(&g.world, &fx.path_reqs);
        for (req, res) in fx.path_reqs.iter().zip(solved.into_iter()) {
            if let Some(e) = g.entities.list.get_mut(req.ent_idx) {
                let pos = e.pos;
                if let Kind::Mob(mob) = &mut e.kind {
                    ai::apply_path(mob, pos, res);
                }
            }
        }
    }
    pf.push(("pathfind", lap_ms(&mut pt)));

    // ---- mob side effects on main thread
    if !fx.meta_frames.is_empty() {
        g.entities.extra.extend(fx.meta_frames);
    }
    for (eid, cause) in fx.hurt_events {
        super::interact::broadcast_entity_damage(g, eid, cause, None);
    }
    let mob_loot = g.rules.bool("mob_drops");
    for (eid, ty, pos, mut seed) in fx.deaths {
        g.entities.extra.push((eid, out::frame(out::entity_event(eid, 3))));
        if mob_loot {
            for st in ai::mob_drops(ty, &mut seed) {
                spawn_item(g, [pos[0], pos[1] + 0.5, pos[2]], [(rand_f64(seed) - 0.5) * 0.2, 0.2, (rand_f64(seed ^ 1) - 0.5) * 0.2], st, 10);
            }
        }
    }
    for eid in fx.poofs {
        g.entities.extra.push((eid, out::frame(out::entity_event(eid, 60))));
    }
    for (pslot, dmg, meid, mpos) in fx.mob_attacks {
        super::interact::damage_from_mob(g, pslot, dmg, meid, mpos);
    }
    for (shooter_eid, s) in fx.shoot_arrows {
        spawn_arrow(g, shooter_eid, s.start, s.vel, s.damage, 2, false);
        super::track::sound_near(g, "minecraft:entity.skeleton.shoot", 7, s.start, 1.0, 1.0, None);
    }
    for (pslot, dmg, owner_eid, pos) in fx.arrow_hits_player {
        super::interact::damage_from_projectile(g, pslot, dmg, owner_eid, pos);
        super::track::sound_near(g, "minecraft:entity.arrow.hit_player", 0, pos, 1.0, 1.2, None);
    }
    for (midx, dmg, owner_eid, pos, _vel) in fx.arrow_hits_mob {
        let shooter_slot = g.by_eid.get(&owner_eid).copied();
        let tick_now = g.tick;
        let Some((mid, mty, mpos, mut rng_seed, res)) = g.entities.list.get_mut(midx).and_then(|e| {
            if e.removed {
                return None;
            }
            let mid = e.eid;
            let mty = e.ty;
            let mpos = e.pos;
            let on_g = e.on_ground;
            let mut v = e.vel;
            let inv = g.ent_meta.get(&mid).is_some_and(|m| m.invulnerable);
            let Kind::Mob(mob) = &mut e.kind else { return None };
            let res = ai::hurt_mob(mob, mpos, &mut v, on_g, inv, dmg, "arrow", shooter_slot, Some(pos), tick_now);
            e.vel = v;
            Some((mid, mty, mpos, mob.rng, res))
        }) else {
            continue;
        };
        if res.applied {
            if res.took_full {
                super::interact::broadcast_entity_damage(g, mid, "arrow", (owner_eid != 0).then_some(owner_eid));
                g.entities.extra.push((mid, out::frame(out::entity_motion(mid, res.knock_vel[0], res.knock_vel[1], res.knock_vel[2]))));
            }
            if res.died {
                g.entities.extra.push((mid, out::frame(out::entity_event(mid, 3))));
                if mob_loot {
                    for st in ai::mob_drops(mty, &mut rng_seed) {
                        spawn_item(
                            g,
                            [mpos[0], mpos[1] + 0.5, mpos[2]],
                            [(rand_f64(rng_seed) - 0.5) * 0.2, 0.2, (rand_f64(rng_seed ^ 1) - 0.5) * 0.2],
                            st,
                            10,
                        );
                    }
                    if shooter_slot.is_some() {
                        let xp = crate::combat_data::mob_xp_drop(mty, rng_seed);
                        if xp > 0 {
                            g.entities.spawn_xp_orbs(&mut g.next_eid, mpos, xp, rng_seed);
                        }
                    }
                }
            }
        }
        super::track::sound_near(g, "minecraft:entity.arrow.hit", 0, pos, 1.0, 1.2, None);
    }
    for pos in fx.arrow_block_hits {
        super::track::sound_near(g, "minecraft:entity.arrow.hit", 0, pos, 1.0, 1.2, None);
    }
    let ids = super::entity_data::ids();
    for hit in fx.throwable_hits {
        match hit.kind {
            ThrowableKind::Snowball => {
                g.entities.extra.push((hit.eid, out::frame(out::entity_event(hit.eid, 3))));
                if let Some(midx) = hit.hit_mob {
                    let shooter_slot = g.by_eid.get(&hit.owner_eid).copied();
                    let tick_now = g.tick;
                    if let Some((mid, mty, mpos, mut rng_seed, res)) = g.entities.list.get_mut(midx).and_then(|e| {
                        if e.removed {
                            return None;
                        }
                        let dmg = if e.ty == ids.blaze { 3.0 } else { 0.0 };
                        let mid = e.eid;
                        let mty = e.ty;
                        let mpos = e.pos;
                        let on_g = e.on_ground;
                        let mut v = e.vel;
                        let inv = g.ent_meta.get(&mid).is_some_and(|m| m.invulnerable);
                        let Kind::Mob(mob) = &mut e.kind else { return None };
                        let res = ai::hurt_mob(mob, mpos, &mut v, on_g, inv, dmg, "thrown", shooter_slot, Some(hit.hit_pos), tick_now);
                        e.vel = v;
                        Some((mid, mty, mpos, mob.rng, res))
                    }) {
                        if res.applied && res.took_full {
                            super::interact::broadcast_entity_damage(g, mid, "thrown", (hit.owner_eid != 0).then_some(hit.owner_eid));
                            g.entities.extra.push((mid, out::frame(out::entity_motion(mid, res.knock_vel[0], res.knock_vel[1], res.knock_vel[2]))));
                        }
                        if res.died {
                            g.entities.extra.push((mid, out::frame(out::entity_event(mid, 3))));
                            if mob_loot {
                                for st in ai::mob_drops(mty, &mut rng_seed) {
                                    spawn_item(g, [mpos[0], mpos[1] + 0.5, mpos[2]], [(rand_f64(rng_seed) - 0.5) * 0.2, 0.2, (rand_f64(rng_seed ^ 1) - 0.5) * 0.2], st, 10);
                                }
                                if shooter_slot.is_some() {
                                    let xp = crate::combat_data::mob_xp_drop(mty, rng_seed);
                                    if xp > 0 {
                                        g.entities.spawn_xp_orbs(&mut g.next_eid, mpos, xp, rng_seed);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            ThrowableKind::Egg => {
                g.entities.extra.push((hit.eid, out::frame(out::entity_event(hit.eid, 3))));
                // Vanilla `ThrownEgg.onHit`: 1/8 chance to hatch 1 baby chicken; 1/32 of that -> 4 baby chickens
                if (hit.seed % 8) == 0 && ids.chicken != 0 {
                    let count = if ((hit.seed >> 3) % 32) == 0 { 4 } else { 1 };
                    for _ in 0..count {
                        let cid = spawn_mob(g, ids.chicken, hit.hit_pos);
                        if let Some(slot_i) = g.entities.slot_of(cid) {
                            if let Kind::Mob(m) = &mut g.entities.list[slot_i].kind {
                                m.is_baby = true;
                            }
                        }
                    }
                }
            }
            ThrowableKind::EnderPearl => {
                let Some(&owner_slot) = g.by_eid.get(&hit.owner_eid) else { continue };
                let Some((pre_pos, yaw, pitch)) = g.players.get(owner_slot).and_then(|o| o.as_ref()).and_then(|p| {
                    if !p.dead && p.gamemode != 3 {
                        Some((p.pos, p.yaw, p.pitch))
                    } else {
                        None
                    }
                }) else {
                    continue;
                };
                if let Some(p) = g.player(owner_slot) {
                    p.teleport(hit.old_pos[0], hit.old_pos[1], hit.old_pos[2], yaw, pitch);
                }
                super::track::sound_near(g, "minecraft:entity.player.teleport", 7, hit.old_pos, 1.0, 1.0, None);
                static PORTAL_PARTICLE: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
                if let Some(pid) = *PORTAL_PARTICLE.get_or_init(|| rine_data::get().registries.id("minecraft:particle_type", "minecraft:portal")) {
                    let f = out::frame(out::level_particles(pid, false, hit.old_pos, [0.5, 1.0, 0.5], 0.5, 32));
                    super::track::send_near(g, hit.old_pos, 32.0, None, &f);
                }
                if rand_f64(hit.seed) < 0.05 && g.rules.bool("spawn_mobs") && difficulty > 0 && ids.endermite != 0 {
                    spawn_mob(g, ids.endermite, pre_pos);
                }
                super::interact::damage(g, owner_slot, 5.0, "ender_pearl");
                let _ = hit.hit_player;
            }
        }
    }

    // ---- item merging (every 10 ticks) and pickup, both via one item index
    let mut item_cells = std::mem::take(&mut g.entities.item_cells);
    fill_item_cells(&mut item_cells, &g.entities.list);
    if !item_cells.is_empty() {
        let idx = ItemIndex { cells: &item_cells };
        if g.tick % 10 == 0 {
            let mut scratch = std::mem::take(&mut g.entities.merge_scratch);
            merge_items(&mut g.entities, &idx, &mut scratch);
            g.entities.merge_scratch = scratch;
        }
        pickup(g, &idx);
    }
    g.entities.item_cells = item_cells;

    pf.push(("items", lap_ms(&mut pt)));
    // ---- falling blocks land
    for (bp, st, _) in fx.land {
        let cur = g.world.get_block(bp.x, bp.y, bp.z);
        let b = &rine_data::get().blocks;
        if crate::game::blocks::falling::breaks_on_landing(st) {
            // cancelDrop: the entity breaks where it lands (BrushableBlock.onBrokenAfterFall)
            let f = out::frame(out::level_event(2001, bp, st as i32));
            g.send_chunk_viewers(ChunkPos::new(bp.x >> 4, bp.z >> 4), &f);
            continue;
        }
        if b.is_air(cur) || b.has(cur, rine_data::blocks::flag::REPLACEABLE) {
            // FallingBlockEntity.tick: setBlockAndUpdate, then Fallable.onLand
            crate::game::redstone::set_block(g, bp, st);
            if let Some(solid) = crate::game::blocks::falling::solidify_after_land(st, cur, |p| g.world.get_block(p.x, p.y, p.z), bp) {
                crate::game::redstone::set_block(g, bp, solid);
            }
            if let Some(ev) = crate::game::blocks::falling::land_event(st) {
                let f = out::frame(out::level_event(ev, bp, 0));
                g.send_chunk_viewers(ChunkPos::new(bp.x >> 4, bp.z >> 4), &f);
            }
        } else {
            let item = b.state(st).item;
            spawn_item(g, [bp.x as f64 + 0.5, bp.y as f64 + 0.5, bp.z as f64 + 0.5], [0.0, 0.1, 0.0], Stack::new(item, 1), 10);
        }
    }

    // ---- explosions (batched, parallel)
    g.pending_blasts.extend(fx.explode);
    pf.push(("land", lap_ms(&mut pt)));
    super::explosion::process_pending(g);
    pf.push(("explode", lap_ms(&mut pt)));

    // ---- movement packets: one encode per moved entity
    let moves: Vec<(i32, Bytes)> = g
        .entities
        .list
        .par_iter_mut()
        .filter_map(|e| {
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
            // Vanilla update intervals (EntityType.updateInterval): the client
            // simulates these entities itself between syncs. A sudden impulse
            // (explosion knockback) is sent immediately.
            let info = e.info();
            let interval = info.update_interval.clamp(1, 1 << 20);
            let dv = (0..3).map(|i| (e.vel[i] - e.sent_vel[i]).abs()).fold(0.0, f64::max);
            let impulse = dv > 0.3;
            if !impulse && (e.age + e.eid) % interval != 0 {
                return None;
            }
            let mut buf = bytes::BytesMut::with_capacity(64);
            let old = (e.sent_pos[0], e.sent_pos[1], e.sent_pos[2]);
            let new = (e.pos[0], e.pos[1], e.pos[2]);
            let rot_arg = if matches!(e.kind, Kind::Mob(_)) { Some((e.rot[0], e.rot[1])) } else { None };
            if moved {
                let mv = if ((e.age + e.eid) / interval) % 6 == 0 { None } else { out::move_entity(e.eid, old, new, rot_arg, e.on_ground) };
                let mv = mv.unwrap_or_else(|| out::position_sync(e.eid, new.0, new.1, new.2, e.rot[0], e.rot[1], e.on_ground));
                push_framed(&mut buf, &mv);
            } else if rot_changed {
                let r = out::rotate_entity(e.eid, e.rot[0], e.rot[1], e.on_ground);
                push_framed(&mut buf, &r);
            }
            if let Some(hy) = head_rot {
                if head_changed {
                    let h = out::head_rot(e.eid, hy);
                    push_framed(&mut buf, &h);
                }
            }
            if vel_changed && info.track_deltas && !matches!(e.kind, Kind::Item { .. }) {
                let m = out::entity_motion(e.eid, e.vel[0], e.vel[1], e.vel[2]);
                push_framed(&mut buf, &m);
                e.sent_vel = e.vel;
            }
            e.sent_pos = e.pos;
            if let Kind::Mob(m) = &mut e.kind {
                m.sent_rot = e.rot;
                m.sent_head_rot = m.y_head_rot;
            }
            Some((e.eid, buf.freeze()))
        })
        .collect();
    g.entities.moves.extend(moves);
    pf.push(("moves", lap_ms(&mut pt)));
    let gone = g.entities.removed.len();
    g.entities.compact();
    for eid in &g.entities.removed[gone..] {
        g.ent_meta.remove(eid);
    }
    ai::spawn::tick_spawner(g);
    pf.push(("compact", lap_ms(&mut pt)));
    let total: f64 = pf.iter().map(|x| x.1).sum();
    if total > 30.0 && std::env::var_os("RINE_PROFILE").is_some() {
        eprintln!("ENTITY {:.1} {:?}", total, pf.iter().map(|(n, m)| format!("{n}={m:.1}")).collect::<Vec<_>>());
    }
}

/// Item entities bucketed by 2x2-block cells. Built once per tick; sorted
/// `(cell, list index)` pairs, so lookups are binary searches and no per-cell
/// allocation happens. Entries may point at removed entities: callers check.
struct ItemIndex<'a> {
    cells: &'a [([i32; 3], usize)],
}

fn item_cell(p: [f64; 3]) -> [i32; 3] {
    [(p[0] / 2.0).floor() as i32, (p[1] / 2.0).floor() as i32, (p[2] / 2.0).floor() as i32]
}

fn fill_item_cells(cells: &mut Vec<([i32; 3], usize)>, list: &[Ent]) {
    cells.clear();
    for (i, e) in list.iter().enumerate() {
        if !e.removed
            && matches!(
                e.kind,
                Kind::Item { .. } | Kind::XpOrb { .. } | Kind::Arrow { in_ground: true, pickup: 1 | 2, .. }
            )
        {
            cells.push((item_cell(e.pos), i));
        }
    }
    if cells.len() > 1 {
        cells.sort_unstable();
    }
}

impl<'a> ItemIndex<'a> {
    /// Calls `f` with the list index of every item in cells `lo..=hi`.
    fn range(&self, lo: [i32; 3], hi: [i32; 3], mut f: impl FnMut(usize)) {
        for x in lo[0]..=hi[0] {
            for y in lo[1]..=hi[1] {
                for z in lo[2]..=hi[2] {
                    let key = [x, y, z];
                    let start = self.cells.partition_point(|(k, _)| *k < key);
                    for (k, i) in &self.cells[start..] {
                        if *k != key {
                            break;
                        }
                        f(*i);
                    }
                }
            }
        }
    }
}

/// `ItemEntity.isMergable` plus the stack and position of an item entity.
fn mergeable(e: &Ent) -> Option<(Stack, i32, [f64; 3])> {
    match &e.kind {
        Kind::Item { stack, pickup_delay } if !e.removed && stack.count < max_stack(stack.item) => Some((*stack, *pickup_delay, e.pos)),
        _ => None,
    }
}

/// `ItemEntity.mergeWithNeighbours`: items of the same kind (item and wear)
/// within 0.5 blocks horizontally and overlapping vertically merge when the
/// combined count fits in one stack. The smaller stack is absorbed into the
/// other one (ties: this entity is absorbed). The receiver takes the larger
/// pickup delay and the younger age, and its count is sent as metadata.
fn merge_items(ents: &mut Entities, idx: &ItemIndex<'_>, scratch: &mut Vec<usize>) {
    for i in 0..ents.list.len() {
        if let Kind::XpOrb { value: vi, .. } = ents.list[i].kind {
            if ents.list[i].removed {
                continue;
            }
            let pos = ents.list[i].pos;
            let eidi = ents.list[i].eid;
            scratch.clear();
            idx.range(item_cell([pos[0] - 0.5, pos[1] - 0.5, pos[2] - 0.5]), item_cell([pos[0] + 0.5, pos[1] + 0.5, pos[2] + 0.5]), |j| scratch.push(j));
            for &j in scratch.iter() {
                if j <= i || ents.list[i].removed || ents.list[j].removed {
                    continue;
                }
                let Kind::XpOrb { value: vj, count: cj } = ents.list[j].kind else { continue };
                if vi != vj || (ents.list[j].eid - eidi).rem_euclid(40) != 0 {
                    continue;
                }
                let pj = ents.list[j].pos;
                if (pj[0] - pos[0]).abs() > 0.5 || (pj[1] - pos[1]).abs() > 0.5 || (pj[2] - pos[2]).abs() > 0.5 {
                    continue;
                }
                let age_j = ents.list[j].age;
                ents.list[j].removed = true;
                if let Kind::XpOrb { count: ci, .. } = &mut ents.list[i].kind {
                    *ci = ci.saturating_add(cj);
                }
                ents.list[i].age = ents.list[i].age.min(age_j);
            }
            continue;
        }
        let Some((_, _, pos)) = mergeable(&ents.list[i]) else { continue };
        scratch.clear();
        idx.range(item_cell([pos[0] - 0.5, pos[1] - 0.25, pos[2] - 0.5]), item_cell([pos[0] + 0.5, pos[1] + 0.25, pos[2] + 0.5]), |j| scratch.push(j));
        for &j in scratch.iter() {
            if j == i {
                continue;
            }
            let Some((si, _, pi)) = mergeable(&ents.list[i]) else { break };
            let Some((sj, _, pj)) = mergeable(&ents.list[j]) else { continue };
            if !si.same_kind(&sj) || (pj[0] - pi[0]).abs() > 0.5 || (pj[2] - pi[2]).abs() > 0.5 || (pj[1] - pi[1]).abs() >= 0.25 {
                continue;
            }
            if si.count + sj.count > max_stack(si.item) {
                continue;
            }
            // the smaller stack is absorbed; ties absorb `i` into `j`
            let (donor, recv) = if sj.count < si.count { (j, i) } else { (i, j) };
            let (sd, sr) = (if donor == i { si } else { sj }, if recv == i { si } else { sj });
            let total = sr.count + sd.count;
            let (dd, rd) = (donor_delay(&ents.list[donor]), donor_delay(&ents.list[recv]));
            let (da, ra) = (ents.list[donor].age, ents.list[recv].age);
            ents.list[donor].removed = true;
            let r = &mut ents.list[recv];
            r.kind = Kind::Item { stack: sr.with_count(total), pickup_delay: rd.max(dd) };
            r.age = ra.min(da);
            let eid = r.eid;
            ents.extra.push((eid, out::frame(out::Meta::new(eid).item(8, &sr.with_count(total)).finish())));
            if donor == i {
                break;
            }
        }
    }
}

fn donor_delay(e: &Ent) -> i32 {
    match &e.kind {
        Kind::Item { pickup_delay, .. } => *pickup_delay,
        _ => 0,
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
                if e.removed {
                    return;
                }
                match &e.kind {
                    Kind::Item { stack, pickup_delay } => {
                        if *pickup_delay > 0 {
                            return;
                        }
                        let dx = e.pos[0] - p.pos[0];
                        let dy = e.pos[1] - (p.pos[1] + 0.9);
                        let dz = e.pos[2] - p.pos[2];
                        if dx.abs() < 1.425 && dy.abs() < 1.5 && dz.abs() < 1.425 {
                            picks.push((p.slot, e.eid, *stack));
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
        let left = p.inv.add(stack);
        let got = stack.count - left;
        if got <= 0 {
            taken.remove(&eid);
            continue;
        }
        let collector = p.eid;
        let inv = p.inventory_packet();
        p.send(inv);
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
                    *s = rest;
                }
                g.entities.extra.push((eid, out::frame(out::Meta::new(eid).item(8, &rest).finish())));
                taken.remove(&eid);
            } else {
                e.removed = true;
            }
        }
        super::track::equipment_changed(g, slot);
    }

    // `AbstractArrow.playerTouch`: pick up in-ground arrows
    if !arrow_picks.is_empty() {
        static ARROW_ITEM: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        let arrow_item = *ARROW_ITEM.get_or_init(|| rine_data::get().items.by_name("arrow").map_or(0, |i| i.id));
        for (slot, arrow_eid, mode) in arrow_picks {
            if !taken.insert(arrow_eid) {
                continue;
            }
            let Some(p) = g.player(slot) else { continue };
            let creative = p.gamemode == 1;
            let picked = if mode == 1 {
                if creative {
                    true
                } else {
                    arrow_item != 0 && p.inv.add(Stack::new(arrow_item, 1)) == 0
                }
            } else {
                creative
            };
            if !picked {
                taken.remove(&arrow_eid);
                continue;
            }
            let collector = p.eid;
            if mode == 1 && !creative {
                let inv = p.inventory_packet();
                p.send(inv);
            }
            let f = out::frame(out::take_item(arrow_eid, collector, 1));
            g.entities.extra.push((arrow_eid, f.clone()));
            if let Some(p) = g.player(slot) {
                p.out.push(f);
            }
            if let Some(i) = g.entities.slot_of(arrow_eid) {
                g.entities.list[i].removed = true;
            }
            super::track::equipment_changed(g, slot);
        }
    }

    // `ExperienceOrb.playerTouch`: takeXpDelay = 2, take packet, award XP, pickup sound
    for (slot, orb_eid, val) in xp_picks {
        let Some((peid, ppos)) = g.players.get(slot).and_then(|o| o.as_ref()).and_then(|p| {
            if !p.dead && p.gamemode != 3 && p.xp_pickup_cooldown == 0 {
                Some((p.eid, p.pos))
            } else {
                None
            }
        }) else {
            continue;
        };
        let Some(orb_idx) = g.entities.slot_of(orb_eid) else { continue };
        {
            let e = &mut g.entities.list[orb_idx];
            if e.removed {
                continue;
            }
            if let Kind::XpOrb { count, .. } = &mut e.kind {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    e.removed = true;
                }
            } else {
                continue;
            }
        }
        let (xp_pkt, level_sounds) = super::cmd::commands::experience::award_points_pure(peid, val, g.tick as i64);
        let take_f = out::frame(out::take_item(orb_eid, peid, 1));
        g.entities.extra.push((orb_eid, take_f.clone()));
        if let Some(p) = g.player(slot) {
            p.xp_pickup_cooldown = 2;
            p.out.push(take_f);
            p.send(xp_pkt);
        }
        let pitch = 0.55 + (rand_f64(g.tick ^ (orb_eid as u64)) as f32) * 0.7;
        super::track::sound_near(g, "minecraft:entity.experience_orb.pickup", 7, ppos, 0.1, pitch, None);
        for lvl in level_sounds {
            let vol = if lvl > 30 { 1.0 } else { lvl as f32 / 30.0 };
            super::track::sound_near(g, "minecraft:entity.player.levelup", 7, ppos, vol * 0.75, 1.0, None);
        }
    }
}

impl Ent {
    #[cfg(test)]
    fn count(&self) -> i32 {
        match &self.kind {
            Kind::Item { stack, .. } => stack.count,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(eid: i32, kind_item: u32, count: i32, damage: u16, x: f64) -> Ent {
        Ent::new(eid, Uuid::nil(), 0, Kind::Item { stack: Stack::damaged(kind_item, count, damage), pickup_delay: 0 }, [x, 0.0, 0.0], [0.0; 3])
    }

    #[test]
    fn merge_only_when_the_total_fits_and_wear_matches() {
        rine_data::init();
        let cobble = crate::game::items::id("minecraft:cobblestone").unwrap();
        let mut ents = Entities::default();
        ents.list = vec![
            item(1, cobble, 40, 0, 0.0),
            item(2, cobble, 20, 0, 0.2), // 40 + 20 fits: absorbed into eid 1
            item(3, cobble, 30, 0, 0.1), // 60 + 30 does not fit
            item(4, cobble, 5, 1, 0.1),  // different wear: no merge
        ];
        let mut cells = Vec::new();
        fill_item_cells(&mut cells, &ents.list);
        let idx = ItemIndex { cells: &cells };
        let mut scratch = Vec::new();
        merge_items(&mut ents, &idx, &mut scratch);
        assert_eq!(ents.list[0].count(), 60);
        assert!(ents.list[1].removed);
        assert_eq!(ents.list[2].count(), 30);
        assert!(!ents.list[2].removed);
        assert_eq!(ents.list[3].count(), 5);
        assert!(ents.extra.iter().any(|(eid, _)| *eid == 1));
    }
}
