//! Entity tracking and movement broadcast.
//!
//! A client only knows a bounded set of entities (`Player::tracked`): at most
//! `MAX_TRACKED`, nearest chunks first, and at most `SPAWN_PER_TICK` spawns per
//! tick. Entities outside that set are still simulated, just never sent.
//! Moves and metadata of tracked entities are skipped while a client's
//! outbound backlog is over `BACKLOG_SOFT`: they are low priority and the next
//! sync catches the client up. Keepalive and the player's own position are
//! sent elsewhere and always go out.
//!
//! Visibility is recomputed when a viewer changes chunk and on every 10th
//! tick. The entity grid (`Entities::grid`) is rebuilt on those 10th ticks;
//! between rebuilds each candidate is checked at its current position.

use super::entity;
use super::player::Player;
use crate::stack::Stack;
use super::Game;
use crate::out;
use ahash::{AHashMap, AHashSet};
use bytes::Bytes;
use rayon::prelude::*;
use rine_world::ChunkPos;
use std::borrow::Cow;
use std::sync::atomic::Ordering;
use std::sync::OnceLock;

/// Entities a client may track at once. Nearest chunks are chosen first.
pub const MAX_TRACKED: usize = 2000;

impl super::durability::DurabilityHost for Game {
    #[inline]
    fn tick(&self) -> u64 {
        self.tick
    }
    #[inline]
    fn player_mut(&mut self, slot: usize) -> Option<&mut Player> {
        self.player(slot)
    }
    #[inline]
    fn send_to_trackers(&mut self, eid: i32, frame: &Bytes) {
        send_to_trackers(self, eid, frame);
    }
    #[inline]
    fn send_near_dim(&mut self, dim: rine_world::DimensionId, pos: [f64; 3], range: f64, except: Option<usize>, frame: &Bytes) {
        send_near_dim(self, dim, pos, range, except, frame);
    }
    #[inline]
    fn award_broken_stat(&mut self, slot: usize, item: u32) {
        self.award_stat(slot, crate::stats::StatKey::broken(item), 1);
    }
    #[inline]
    fn check_durability_advancements(&mut self, slot: usize, worn_snapshot: &Stack, total: i32, delta: i32) {
        self.check_item_durability_changed_advancements(slot, worn_snapshot, total, delta);
    }
    #[inline]
    fn equipment_changed(&mut self, slot: usize) {
        equipment_changed(self, slot);
    }
}

impl super::place::PlaceWorld for super::world::World {
    #[inline]
    fn block_at_in(&self, _dim: rine_world::DimensionId, pos: rine_protocol::BlockPos) -> u16 {
        self.get_block(pos.x, pos.y, pos.z)
    }
}

impl super::place::PlaceWorld for Game {
    #[inline]
    fn block_at_in(&self, dim: rine_world::DimensionId, pos: rine_protocol::BlockPos) -> u16 {
        self.dim_world(dim).get_block(pos.x, pos.y, pos.z)
    }
}

impl super::place::PlaceHost for Game {
    #[inline]
    fn set_block_in(&mut self, dim: rine_world::DimensionId, pos: rine_protocol::BlockPos, state: u16) {
        self.dim_world_mut(dim).set_block(pos, state);
    }
    #[inline]
    fn use_redstone_block(&mut self, slot: usize, pos: rine_protocol::BlockPos, state: u16) -> bool {
        super::redstone::use_block(self, slot, pos, state)
    }
    #[inline]
    fn tnt_explodes(&self) -> bool {
        self.rules.bool_at(super::cmd::rules::IDX_TNT_EXPLODES)
    }
    #[inline]
    fn player_dim(&self, slot: usize) -> rine_world::DimensionId {
        self.players.get(slot).and_then(|o| o.as_ref()).map_or(rine_world::DimensionId::Overworld, |p| p.dim)
    }
    #[inline]
    fn notify_tnt_disabled(&mut self, slot: usize) {
        if let Some(p) = self.player(slot) {
            p.send(out::action_bar(&rine_protocol::text::Text::key("block.minecraft.tnt.disabled")));
        }
    }
    #[inline]
    fn wear_flint_and_steel(&mut self, slot: usize, inv_slot: usize) {
        super::durability::wear(self, slot, inv_slot, 1);
    }
    #[inline]
    fn consume_fire_charge(&mut self, slot: usize, inv_slot: usize) {
        if let Some(p) = self.player(slot) {
            if p.gamemode != 1 {
                let s = &mut p.inv.slots[inv_slot];
                s.count -= 1;
                if s.count <= 0 {
                    *s = Stack::EMPTY;
                }
                let (sid, it) = (p.inv.state_id, p.inv.slots[inv_slot].clone());
                p.send(out::container_slot(0, sid, inv_slot as i16, &it));
                equipment_changed(self, slot);
            }
        }
    }
    #[inline]
    fn spawn_primed_tnt(&mut self, dim: rine_world::DimensionId, pos: rine_protocol::BlockPos) {
        let at = [pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5];
        entity::spawn_tnt_in(self, dim, at, 80);
        sound_near_dim(self, dim, "minecraft:entity.tnt.primed", 4, at, 1.0, 1.0, None);
        super::blocks::sculk::emit_block_event(
            self,
            dim,
            super::blocks::sculk::GameEvent::PrimeFuse,
            pos,
            super::blocks::sculk::EventContext::default(),
        );
    }
}
/// Entity spawns (each one or two packets) sent to one client per tick.
pub const SPAWN_PER_TICK: u32 = 200;
/// Entities checked per between-tick spawn pass; the rest of a bulk spawn
/// (`/tnt`) waits for the periodic pass.
const FRESH_SCAN: usize = 256;
/// Outbound bytes not yet written above which low-priority updates are dropped.
pub const BACKLOG_SOFT: usize = 1 << 20;
/// Player visibility range in chunks (vanilla default tracking).
const PLAYER_RANGE: i32 = 32;
const MAX_OFFSET_R: i32 = 32;

#[inline]
fn scale_range(chunks: i32, pct: u32) -> i32 {
    if pct == 100 {
        chunks
    } else {
        (((chunks.max(1) as u64) * (pct as u64)) / 100).max(1) as i32
    }
}

fn lagging(p: &Player) -> bool {
    p.backlog.load(Ordering::Relaxed) > BACKLOG_SOFT
}

/// Vanilla `Marker.getAddEntityPacket`: markers are server-only and must never
/// be tracked or sent to clients (`clientTrackingRange == 0`).
#[inline]
fn is_untracked_type(type_id: u16) -> bool {
    static MARKER_ID: OnceLock<Option<u16>> = OnceLock::new();
    let marker = *MARKER_ID.get_or_init(|| {
        rine_data::get()
            .registries
            .id("minecraft:entity_type", "minecraft:marker")
            .map(|id| id as u16)
    });
    marker == Some(type_id)
}

/// Chunk offsets within `r`, nearest (Chebyshev distance) first.
fn offsets(r: i32) -> Cow<'static, [(i32, i32)]> {
    static LUT: OnceLock<Vec<Vec<(i32, i32)>>> = OnceLock::new();
    let lut = LUT.get_or_init(|| {
        (0..=MAX_OFFSET_R)
            .map(|rad| {
                let mut v: Vec<(i32, i32)> = (-rad..=rad).flat_map(|dx| (-rad..=rad).map(move |dz| (dx, dz))).collect();
                v.sort_by_key(|(dx, dz)| dx.abs().max(dz.abs()));
                v
            })
            .collect()
    });
    if (0..=MAX_OFFSET_R).contains(&r) {
        Cow::Borrowed(&lut[r as usize])
    } else {
        let mut v: Vec<(i32, i32)> = (-r..=r).flat_map(|dx| (-r..=r).map(move |dz| (dx, dz))).collect();
        v.sort_by_key(|(dx, dz)| dx.abs().max(dz.abs()));
        Cow::Owned(v)
    }
}

/// True if chunk `q` is within the viewer's view `view` and the entity's `range`
/// around chunk `c`.
fn in_view(q: ChunkPos, c: ChunkPos, view: i32, range: i32) -> bool {
    let (dx, dz) = ((q.x - c.x).abs(), (q.z - c.z).abs());
    dx <= view && dz <= view && dx <= range && dz <= range
}

/// Encodes Vanilla pairing packet (`ClientboundSetPassengersPacket`, ID 109) when spawning
/// an entity that already carries passengers so new viewers see mounted riders immediately.
#[inline]
fn spawn_frame_with_pairing(entities: &entity::Entities, e: &entity::Ent) -> Bytes {
    let base = entity::spawn_frame_packed(e);
    let Some(passengers) = entities.passengers.get(&e.eid).filter(|ps| !ps.is_empty()) else {
        return base;
    };
    use rine_protocol::Writer;
    let mut pkt = bytes::BytesMut::with_capacity(16 + passengers.len() * 5);
    pkt.w_varint(rine_protocol::ids::play::C_SET_PASSENGERS);
    pkt.w_varint(e.eid);
    pkt.w_varint(passengers.len() as i32);
    for &p in passengers {
        pkt.w_varint(p);
    }
    let mut combined = bytes::BytesMut::with_capacity(base.len() + pkt.len() + 5);
    combined.extend_from_slice(&base);
    entity::push_framed(&mut combined, &pkt);
    combined.freeze()
}

/// Spawn packets for entities created since the last tracker pass, sent to
/// every player that can see them. Runs between ticks too, so a dropped item
/// appears when the drop packet is handled instead of up to ten ticks later.
/// Bounded: at most `FRESH_SCAN` entities per call.
pub fn spawn_fresh(g: &mut Game) {
    if g.entities.fresh.is_empty() {
        return;
    }
    let mut fresh = std::mem::take(&mut g.entities.fresh);
    fresh.truncate(FRESH_SCAN);
    let broadcast_pct = g.shared.config.clamped_entity_broadcast_range_percentage();
    let Game { entities, players, .. } = g;
    for eid in fresh {
        let Some(i) = entities.slot_of(eid) else { continue };
        let Some(e) = entities.list.get(i) else { continue };
        if e.removed || e.eid != eid || is_untracked_type(e.ty) {
            continue;
        }
        let c = e.chunk();
        let edim = e.dim;
        let range = scale_range(e.track_range(), broadcast_pct);
        let mut encoded: Option<Bytes> = None;
        for p in players.iter_mut().flatten() {
            if p.dim != edim || p.tracked.contains(&eid) || p.tracked.len() >= MAX_TRACKED || p.spawned_tick >= SPAWN_PER_TICK || lagging(p) {
                continue;
            }
            if !in_view(c, p.chunk(), p.view, range) || !p.loaded.contains(&c) {
                continue;
            }
            let frame = encoded.get_or_insert_with(|| spawn_frame_with_pairing(entities, e));
            p.out.push(frame.clone());
            p.tracked.insert(eid);
            p.spawned_tick += 1;
        }
    }
}

const NONE: u32 = u32::MAX;

/// Sparse frames grouped by entity id. Each active entity id gets one head
/// index into `items` (a linked list): O(events) memory instead of O(next_eid),
/// and frames of one id come back in push order without heap allocation up to 8.
#[derive(Default)]
struct FrameLists {
    head: AHashMap<i32, u32>,
    items: Vec<(u32, Bytes)>,
}

impl FrameLists {
    fn clear(&mut self) {
        self.head.clear();
        self.items.clear();
    }

    fn push(&mut self, eid: i32, f: Bytes) {
        let idx = self.items.len() as u32;
        let e = self.head.entry(eid).or_insert(NONE);
        self.items.push((*e, f));
        *e = idx;
    }

    fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn for_each(&self, eid: i32, mut f: impl FnMut(&Bytes)) {
        let Some(&h) = self.head.get(&eid) else { return };
        if h == NONE {
            return;
        }
        // the chain is newest first; collect on stack for common short chains
        let mut stack: [Option<&Bytes>; 8] = [None; 8];
        let mut len = 0usize;
        let mut cur = h;
        while cur != NONE && len < 8 {
            let (next, b) = &self.items[cur as usize];
            stack[len] = Some(b);
            len += 1;
            cur = *next;
        }
        if cur == NONE {
            for i in (0..len).rev() {
                if let Some(b) = stack[i] {
                    f(b);
                }
            }
            return;
        }
        let mut chain: Vec<&Bytes> = Vec::with_capacity(16);
        for item in stack.iter().take(len).flatten() {
            chain.push(*item);
        }
        while cur != NONE {
            let (next, b) = &self.items[cur as usize];
            chain.push(b);
            cur = *next;
        }
        for b in chain.iter().rev() {
            f(b);
        }
    }
}

/// Sharded per-tick cache of packed spawn packets for non-player entities,
/// so an entity appearing to N viewers is encoded once instead of N times.
struct SpawnCache {
    shards: [parking_lot::Mutex<AHashMap<i32, Bytes>>; 64],
}

impl SpawnCache {
    fn new() -> Self {
        Self {
            shards: std::array::from_fn(|_| parking_lot::Mutex::new(AHashMap::new())),
        }
    }

    fn get_or_encode(&self, entities: &entity::Entities, en: &entity::Ent) -> Bytes {
        let shard = &self.shards[(en.eid as usize) & 63];
        if let Some(cached) = shard.lock().get(&en.eid) {
            return cached.clone();
        }
        let packed = spawn_frame_with_pairing(entities, en);
        let mut g = shard.lock();
        g.entry(en.eid).or_insert_with(|| packed.clone()).clone()
    }
}

/// Lightweight snapshot of a player for lazy packed spawn-packet encoding.
struct PlayerSpawnEntry {
    eid: i32,
    uuid: uuid::Uuid,
    pos: [f64; 3],
    yaw: f32,
    pitch: f32,
    flags: u8,
    pose: i32,
    ticks_frozen: i32,
    health: f32,
    sleep: Option<rine_protocol::BlockPos>,
    main_hand: i32,
    skin_parts: u8,
    equip: [(u8, Stack); 6],
    frame: OnceLock<Bytes>,
}

impl PlayerSpawnEntry {
    fn from_player(p: &Player) -> Self {
        let pose = p.pose as i32;
        let main = p.inv.hotbar(p.held);
        let off = p.inv.slots[45].clone();
        let [a0, a1, a2, a3] = [
            p.inv.slots[8].clone(),
            p.inv.slots[7].clone(),
            p.inv.slots[6].clone(),
            p.inv.slots[5].clone(),
        ];
        Self {
            eid: p.eid,
            uuid: p.uuid,
            pos: p.pos,
            yaw: p.yaw,
            pitch: p.pitch,
            flags: shared_flags(p),
            pose,
            ticks_frozen: p.ticks_frozen,
            health: p.health.max(0.0),
            sleep: p.sleep,
            main_hand: p.info.main_hand.clamp(0, 1),
            skin_parts: p.info.skin_parts,
            equip: [(0, main), (1, off), (2, a0), (3, a1), (4, a2), (5, a3)],
            frame: OnceLock::new(),
        }
    }

    fn get_frame(&self) -> &Bytes {
        self.frame.get_or_init(|| {
            use rine_protocol::Writer;
            let ty = super::entity_data::ids().player as u32;
            let add = out::add_entity(
                self.eid,
                self.uuid,
                ty,
                self.pos[0],
                self.pos[1],
                self.pos[2],
                (0.0, 0.0, 0.0),
                self.pitch,
                self.yaw,
                self.yaw,
                0,
            );
            let mut mb = out::Meta::new(self.eid)
                .byte(0, self.flags)
                .pose(6, self.pose);
            if self.ticks_frozen > 0 {
                mb = mb.varint(7, self.ticks_frozen);
            }
            let meta = mb
                .float(9, self.health)
                .optional_block_pos(14, self.sleep)
                .humanoid_arm(15, self.main_hand)
                .byte(16, self.skin_parts)
                .finish();
            let head = out::head_rot(self.eid, self.yaw);
            let equip = rine_protocol::frame::packet(rine_protocol::ids::play::C_SET_EQUIPMENT, |b| {
                b.w_varint(self.eid);
                for (i, (slot, it)) in self.equip.iter().enumerate() {
                    let more = if i + 1 < self.equip.len() { 0x80 } else { 0 };
                    b.w_u8(*slot | more);
                    out::write_stack(b, it);
                }
            });
            let mut buf = bytes::BytesMut::with_capacity(256);
            entity::push_framed(&mut buf, &add);
            entity::push_framed(&mut buf, &meta);
            entity::push_framed(&mut buf, &head);
            entity::push_framed(&mut buf, &equip);
            buf.freeze()
        })
    }
}

/// Reusable per-tick tracking scratch stored in `Entities` for zero-alloc ticks.
#[derive(Default)]
pub(super) struct TrackScratch {
    moves: FrameLists,
    extra_map: FrameLists,
    removed: AHashSet<i32>,
    player_chunk: AHashMap<i32, (rine_world::DimensionId, ChunkPos, u32)>,
    player_snaps: Vec<PlayerSpawnEntry>,
    player_grid: AHashMap<(rine_world::DimensionId, ChunkPos), Vec<(i32, u32)>>,
}

pub fn tick(g: &mut Game) {
    for p in g.players.iter_mut().flatten() {
        p.spawned_tick = 0;
    }
    spawn_fresh(g);
    let active_players = g.players.iter().flatten().count();
    let mut sc = std::mem::take(&mut g.entities.track_scratch);
    sc.moves.clear();
    sc.removed.clear();
    sc.extra_map.clear();
    sc.player_chunk.clear();
    sc.player_snaps.clear();
    for bucket in sc.player_grid.values_mut() {
        bucket.clear();
    }

    // ---- 1. movement frames for players (reused scratch buffer, zero per-player heap allocs)
    let mut move_scratch = bytes::BytesMut::with_capacity(4096);
    for p in g.players.iter_mut().flatten() {
        let moved = p.pos != p.sent_pos;
        let rotated = (p.yaw, p.pitch) != p.sent_rot;
        p.sync_timer += 1;
        if !moved && !rotated && p.sync_timer < 60 {
            continue;
        }
        let old = (p.sent_pos[0], p.sent_pos[1], p.sent_pos[2]);
        let new = (p.pos[0], p.pos[1], p.pos[2]);
        // Vanilla `ServerEntity.java:301-307`: force full position sync when wall-sliding
        // (`horizontal_collision`) so relative quantization does not drift through walls.
        let force_sync = p.sync_timer >= 60 || (moved && p.horizontal_collision);
        let pk = if force_sync {
            None
        } else if moved {
            out::move_entity(p.eid, old, new, Some((p.yaw, p.pitch)), p.on_ground)
        } else {
            Some(out::rotate_entity(p.eid, p.yaw, p.pitch, p.on_ground))
        };
        let pk = pk.unwrap_or_else(|| {
            p.sync_timer = 0;
            out::position_sync(p.eid, new.0, new.1, new.2, p.yaw, p.pitch, p.on_ground)
        });
        if rotated {
            if move_scratch.capacity() < 96 {
                move_scratch.reserve(4096);
            }
            entity::push_framed(&mut move_scratch, &pk);
            entity::push_framed(&mut move_scratch, &out::head_rot(p.eid, p.yaw));
            sc.moves.push(p.eid, move_scratch.split().freeze());
        } else {
            sc.moves.push(p.eid, out::frame(pk));
        }
        p.sent_pos = p.pos;
        p.sent_rot = (p.yaw, p.pitch);
    }
    // non-player entity moves (encoded by the entity system)
    for (eid, f) in g.entities.moves.drain(..) {
        sc.moves.push(eid, f);
    }
    for eid in g.entities.removed.drain(..) {
        sc.removed.insert(eid);
    }
    let any_removed = !sc.removed.is_empty();
    for (e, f) in g.entities.extra.drain(..) {
        sc.extra_map.push(e, f);
    }

    // ---- 2. spatial grid of entities, rebuilt on the periodic pass (reusing bucket capacities)
    let full = g.tick % 10 == 0;
    {
        let ents = &mut g.entities;
        if full || ents.grid.is_empty() {
            for bucket in ents.grid.values_mut() {
                bucket.clear();
            }
            for e in ents.list.iter().filter(|e| !e.removed && !is_untracked_type(e.ty)) {
                ents.grid.entry(e.chunk()).or_default().push(e.eid);
            }
            ents.grid.retain(|_, v| !v.is_empty());
        }
    }
    // players are indexed per tick; use a spatial grid when player count > 64
    let any_recompute = full || g.players.iter().flatten().any(|p| p.vis_chunk != Some(p.chunk()));
    if any_recompute {
        sc.player_snaps.reserve(active_players.saturating_sub(sc.player_snaps.len()));
        for p in g.players.iter().flatten() {
            let idx = sc.player_snaps.len() as u32;
            sc.player_chunk.insert(p.eid, (p.dim, p.chunk(), idx));
            sc.player_snaps.push(PlayerSpawnEntry::from_player(p));
        }
        if sc.player_chunk.len() > 64 {
            for (&eid, &(pdim, pc, idx)) in &sc.player_chunk {
                sc.player_grid.entry((pdim, pc)).or_default().push((eid, idx));
            }
            sc.player_grid.retain(|_, v| !v.is_empty());
        }
    } else {
        for p in g.players.iter().flatten() {
            sc.player_chunk.insert(p.eid, (p.dim, p.chunk(), u32::MAX));
        }
    }
    let spawn_cache = SpawnCache::new();
    let player_chunk = &sc.player_chunk;
    let removed_ref = &sc.removed;
    let moves_ref = &sc.moves;
    let extra_ref = &sc.extra_map;
    let ents = &g.entities;
    let grid = &ents.grid;
    let player_snaps_ref = &sc.player_snaps;
    let player_grid_ref = &sc.player_grid;
    let spawn_cache_ref = &spawn_cache;
    let has_moves = !moves_ref.is_empty();
    let has_extra = !extra_ref.is_empty();

    // ---- 3. per-viewer pass (sequential below 128 players to avoid rayon barrier jitter)
    let broadcast_pct = g.shared.config.clamped_entity_broadcast_range_percentage();
    let player_range = scale_range(PLAYER_RANGE, broadcast_pct);
    let step_viewer = |p: &mut Player| {
        let mut despawn: Vec<i32> = Vec::new();
        // removed entities
        if any_removed && !p.tracked.is_empty() {
            p.tracked.retain(|e| {
                if removed_ref.contains(e) {
                    despawn.push(*e);
                    false
                } else {
                    true
                }
            });
        }
        let c = p.chunk();
        let pdim = p.dim;
        let view = p.view;
        if full || p.vis_chunk != Some(c) {
            p.vis_chunk = Some(c);
            let loaded = &p.loaded;
            // despawn whatever left the view or changed dimension (checked at current positions)
            if !p.tracked.is_empty() {
                p.tracked.retain(|&e| {
                    let at = match player_chunk.get(&e) {
                        Some(&(edim, pc, _)) if edim == pdim => Some((pc, player_range)),
                        Some(_) => None,
                        None => ents.slot_of(e).and_then(|i| {
                            let en = &ents.list[i];
                            (en.dim == pdim).then(|| (en.chunk(), scale_range(en.track_range(), broadcast_pct)))
                        }),
                    };
                    let keep = matches!(at, Some((q, r)) if in_view(q, c, view, r) && loaded.contains(&q));
                    if !keep {
                        despawn.push(e);
                    }
                    keep
                });
            }
            if !loaded.is_empty() {
                // players first: they are few and never count against the entity cap
                if player_chunk.len() <= 64 {
                    for (&e, &(edim, pc, idx)) in player_chunk.iter() {
                        if edim != pdim || e == p.eid || p.tracked.contains(&e) || !in_view(pc, c, view, player_range) || !loaded.contains(&pc) {
                            continue;
                        }
                        p.out.push(player_snaps_ref[idx as usize].get_frame().clone());
                        p.tracked.insert(e);
                    }
                } else {
                    let p_offs = offsets(view.min(player_range));
                    if player_grid_ref.len() < p_offs.len() {
                        for (&(gdim, q), list) in player_grid_ref {
                            if gdim != pdim || !in_view(q, c, view, player_range) || !loaded.contains(&q) {
                                continue;
                            }
                            p.out.reserve(list.len());
                            p.tracked.reserve(list.len());
                            for &(e, idx) in list {
                                if e == p.eid || p.tracked.contains(&e) {
                                    continue;
                                }
                                p.out.push(player_snaps_ref[idx as usize].get_frame().clone());
                                p.tracked.insert(e);
                            }
                        }
                    } else {
                        for &(dx, dz) in p_offs.iter() {
                            let q = ChunkPos::new(c.x + dx, c.z + dz);
                            if !loaded.contains(&q) {
                                continue;
                            }
                            if let Some(list) = player_grid_ref.get(&(pdim, q)) {
                                p.out.reserve(list.len());
                                p.tracked.reserve(list.len());
                                for &(e, idx) in list {
                                    if e == p.eid || p.tracked.contains(&e) {
                                        continue;
                                    }
                                    p.out.push(player_snaps_ref[idx as usize].get_frame().clone());
                                    p.tracked.insert(e);
                                }
                            }
                        }
                    }
                }
                // entities: budgeted, nearest chunks first (skipped cleanly when world has 0 entities)
                if !grid.is_empty() && !lagging(p) {
                    let entities_tracked = p.tracked.iter().filter(|e| !player_chunk.contains_key(e)).count();
                    let mut room = MAX_TRACKED.saturating_sub(entities_tracked).min(SPAWN_PER_TICK.saturating_sub(p.spawned_tick) as usize);
                    'scan: for &(dx, dz) in offsets(view).iter() {
                        if room == 0 {
                            break;
                        }
                        let q = ChunkPos::new(c.x + dx, c.z + dz);
                        if !loaded.contains(&q) {
                            continue;
                        }
                        if let Some(list) = grid.get(&q) {
                            for &e in list {
                                if room == 0 {
                                    break 'scan;
                                }
                                if p.tracked.contains(&e) {
                                    continue;
                                }
                                let Some(i) = ents.slot_of(e) else { continue };
                                let en = &ents.list[i];
                                if en.removed || en.dim != pdim || is_untracked_type(en.ty) {
                                    continue;
                                }
                                let ca = en.chunk();
                                if !in_view(ca, c, view, scale_range(en.track_range(), broadcast_pct)) || !loaded.contains(&ca) {
                                    continue;
                                }
                                p.out.push(spawn_cache_ref.get_or_encode(ents, en));
                                p.tracked.insert(e);
                                p.spawned_tick += 1;
                                room -= 1;
                            }
                        }
                    }
                }
            }
        }
        if !despawn.is_empty() {
            p.out.push(out::frame(out::remove_entities(&despawn)));
        }
        // movement of tracked entities (skipped while the client is backlogged)
        if !lagging(p) && !p.tracked.is_empty() {
            if has_moves && has_extra {
                for &e in p.tracked.iter() {
                    moves_ref.for_each(e, |f| p.out.push(f.clone()));
                    extra_ref.for_each(e, |f| p.out.push(f.clone()));
                }
            } else if has_moves {
                for &e in p.tracked.iter() {
                    moves_ref.for_each(e, |f| p.out.push(f.clone()));
                }
            } else if has_extra {
                for &e in p.tracked.iter() {
                    extra_ref.for_each(e, |f| p.out.push(f.clone()));
                }
            }
        }
    };
    if active_players < 128 {
        g.players.iter_mut().flatten().for_each(step_viewer);
    } else {
        g.players.par_iter_mut().flatten().for_each(step_viewer);
    }

    g.entities.track_scratch = sc;
}

fn shared_flags(p: &super::player::Player) -> u8 {
    let mut f = 0u8;
    if p.fire_ticks > 0 {
        f |= 0x01;
    }
    if p.sneaking {
        f |= 0x02;
    }
    if p.sprinting {
        f |= 0x08;
    }
    if p.swimming {
        f |= 0x10;
    }
    if p.invisible {
        f |= 0x20;
    }
    if p.glowing {
        f |= 0x40;
    }
    if p.fall_flying {
        f |= 0x80;
    }
    f
}

fn meta_for(p: &super::player::Player) -> bytes::BytesMut {
    out::Meta::new(p.eid)
        .byte(0, shared_flags(p))
        .pose(6, p.pose as i32)
        .varint(7, p.ticks_frozen)
        .float(9, p.health.max(0.0))
        .optional_block_pos(14, p.sleep)
        .humanoid_arm(15, p.info.main_hand.clamp(0, 1))
        .byte(16, p.info.skin_parts)
        .float(17, p.absorption.max(0.0))
        .finish()
}

fn equipment_packet(p: &super::player::Player) -> bytes::BytesMut {
    use rine_protocol::Writer;
    // set_equipment: VarInt eid, then entries (u8 slot | 0x80 if more follow, ItemStack)
    let main = p.inv.hotbar(p.held);
    let off = p.inv.slots[45].clone();
    let [a0, a1, a2, a3] = [
        p.inv.slots[8].clone(),
        p.inv.slots[7].clone(),
        p.inv.slots[6].clone(),
        p.inv.slots[5].clone(),
    ];
    rine_protocol::frame::packet(rine_protocol::ids::play::C_SET_EQUIPMENT, |b| {
        b.w_varint(p.eid);
        // slots: 0 mainhand, 1 offhand, 2 feet, 3 legs, 4 chest, 5 head
        let entries: [(u8, Stack); 6] = [(0, main), (1, off), (2, a0), (3, a1), (4, a2), (5, a3)];
        for (i, (slot, it)) in entries.iter().enumerate() {
            let more = if i + 1 < entries.len() { 0x80 } else { 0 };
            b.w_u8(*slot | more);
            out::write_stack(b, it);
        }
    })
}

/// Send a frame to every player that tracks entity `eid`.
/// Above 32 players, queues into `g.entities.extra` (O(1)) so `track::tick` distributes
/// all swings/flags/equipment/events in parallel in one pass instead of O(N^2) during inbound.
pub fn send_to_trackers(g: &mut Game, eid: i32, f: &Bytes) {
    if g.players.len() > 32 {
        g.entities.extra.push((eid, f.clone()));
        return;
    }
    for p in g.players.iter_mut().flatten() {
        if p.tracked.contains(&eid) {
            p.out.push(f.clone());
        }
    }
}

/// Frame to every player in `dim` within `range` blocks of `at` (vanilla
/// `PlayerList.broadcast`: squared distance below range², `except` skipped).
pub fn send_near_dim(g: &mut Game, dim: rine_world::DimensionId, at: [f64; 3], range: f64, except: Option<usize>, f: &Bytes) {
    let r2 = range * range;
    for p in g.players.iter_mut().flatten() {
        if p.dim != dim || Some(p.slot) == except {
            continue;
        }
        let d2: f64 = (0..3).map(|i| (p.pos[i] - at[i]).powi(2)).sum();
        if d2 < r2 {
            p.out.push(f.clone());
        }
    }
}

/// Frame to every Overworld player within `range` blocks of `at`.
pub fn send_near(g: &mut Game, at: [f64; 3], range: f64, except: Option<usize>, f: &Bytes) {
    send_near_dim(g, rine_world::DimensionId::Overworld, at, range, except, f);
}

/// Vanilla `Level.playSound` in `dim`: heard by everyone within 16 blocks
/// (`16 * volume` for loud sounds), the source player included unless excepted.
pub fn sound_near_dim(g: &mut Game, dim: rine_world::DimensionId, name: &str, category: i32, at: [f64; 3], volume: f32, pitch: f32, except: Option<usize>) {
    let Some(id) = rine_data::get().registries.id("minecraft:sound_event", name) else { return };
    let f = out::frame(out::sound(id, category, at[0], at[1], at[2], volume, pitch, g.tick as i64));
    let range = if volume > 1.0 { 16.0 * volume as f64 } else { 16.0 };
    send_near_dim(g, dim, at, range, except, &f);
}

/// Vanilla `Level.playSound(null, ...)` in the Overworld.
pub fn sound_near(g: &mut Game, name: &str, category: i32, at: [f64; 3], volume: f32, pitch: f32, except: Option<usize>) {
    sound_near_dim(g, rine_world::DimensionId::Overworld, name, category, at, volume, pitch, except);
}

pub fn equipment_changed(g: &mut Game, slot: usize) {
    let Some((eid, armor_stacks, held_stack, offhand_stack)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
        (
            p.eid,
            [
                p.inv.slots[5].clone(),
                p.inv.slots[6].clone(),
                p.inv.slots[7].clone(),
                p.inv.slots[8].clone(),
            ],
            p.inv.hotbar(p.held),
            p.inv.slots[45].clone(),
        )
    }) else {
        return;
    };
    // Skip encoding when no other player tracks this entity (O(1) bypass above 32 players;
    // `send_to_trackers` queues into `entities.extra` for parallel distribution in `track::tick`).
    let has_trackers = g.players.len() > 32 || g.players.iter().flatten().any(|p| p.tracked.contains(&eid));
    if has_trackers {
        if let Some(p) = g.players.get(slot).and_then(|o| o.as_ref()) {
            let f = out::frame(equipment_packet(p));
            send_to_trackers(g, eid, &f);
        }
    }
    let dirty_mask = g.cs.effect.update_equipment_mods(
        eid,
        [&armor_stacks[0], &armor_stacks[1], &armor_stacks[2], &armor_stacks[3]],
        &held_stack,
        &offhand_stack,
    );
    let mut m = dirty_mask;
    while m != 0 {
        let idx = m.trailing_zeros() as usize;
        m &= m - 1;
        if let Some(af) = g.cs.effect.attr_frame(eid, idx) {
            if let Some(p) = g.player(slot) {
                p.out.push(af.clone());
            }
            send_to_trackers(g, eid, &af);
        }
    }
    let max_hp_idx = super::cmd::commands::effect::ATTR_MAX_HEALTH;
    let max_abs_idx = super::cmd::commands::effect::ATTR_MAX_ABSORPTION;
    if (dirty_mask & ((1u64 << max_hp_idx) | (1u64 << max_abs_idx))) != 0 {
        let max_hp = g.cs.effect.attr_value(eid, max_hp_idx) as f32;
        let max_abs = g.cs.effect.attr_value(eid, max_abs_idx) as f32;
        if let Some(p) = g.player(slot) {
            let mut clamped = false;
            if p.health > max_hp {
                p.health = max_hp;
                clamped = true;
            }
            if p.absorption > max_abs {
                p.absorption = max_abs;
                clamped = true;
            }
            if clamped {
                let (h, f, s) = (p.health, p.food, p.saturation);
                p.send(out::set_health(h, f, s));
            }
        }
    }
}

pub fn flags_changed(g: &mut Game, slot: usize) {
    let Some(p) = g.player(slot) else { return };
    let eid = p.eid;
    let f = out::frame(meta_for(p));
    p.out.push(f.clone());
    send_to_trackers(g, eid, &f);
}
