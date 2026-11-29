//! Loaded chunks, async generation/loading, block access and per-tick
//! batching of block changes into one packet per changed section.

use crate::out;
use ahash::{AHashMap, AHashSet};
use bytes::{Bytes, BytesMut};
use crossbeam_channel::{Receiver, Sender};
use rine_protocol::BlockPos;
use rine_world::{gen::Generator, storage::RegionStore, Chunk, ChunkPos, MAX_Y, MIN_Y};
use std::sync::Arc;

pub struct ChunkSlot {
    pub chunk: Box<Chunk>,
    /// Cached framed chunk packet and the chunk version it was built from.
    pub frame: Option<(u64, Bytes)>,
    /// Cached `C_FORGET_LEVEL_CHUNK` frame keyed by compression threshold.
    pub forget_frame: Option<(i32, Bytes)>,
    /// Player slots that currently have this chunk loaded on their client.
    pub viewers: Vec<usize>,
    /// Tick when the last viewer left (for unloading).
    pub idle_since: u64,
    /// Unique per insertion into `chunks`, so a late lighting result for an
    /// unloaded and reloaded chunk is never applied to the new instance.
    pub uid: u64,
}

impl ChunkSlot {
    #[inline]
    pub fn forget_frame(&mut self, pos: ChunkPos, th: i32) -> Bytes {
        if let Some((cached_th, f)) = &self.forget_frame {
            if *cached_th == th {
                return f.clone();
            }
        }
        let f = encode_forget_frame(pos, th);
        self.forget_frame = Some((th, f.clone()));
        f
    }
}

/// Lighting computed off the game thread for one chunk snapshot.
struct LightDone {
    pos: ChunkPos,
    uid: u64,
    version: u64,
    sections: Vec<(Option<Arc<[u8; 2048]>>, Option<Arc<[u8; 2048]>>)>,
}

pub struct Loaded {
    pub chunk: Box<Chunk>,
    pub frame: Bytes,
    /// Redstone blocks that need block entity data rebuilt (see
    /// `redstone::load_scan`).
    pub rs_scan: Vec<BlockPos>,
    pub block_ticks: Vec<(BlockPos, u16)>,
    /// Entities loaded from `entities/r.<rx>.<rz>.mca` off-tick.
    pub entities: Vec<rine_protocol::nbt::Tag>,
}

pub struct World {
    pub chunks: AHashMap<ChunkPos, ChunkSlot>,
    viewer_idx: AHashMap<ChunkPos, AHashMap<usize, usize>>,
    pending: AHashSet<ChunkPos>,
    /// Unloaded chunks whose background save has not finished: a request in that window reads them from
    /// here, since a generated chunk cannot be generated again (vanilla decoration).
    saving: Arc<parking_lot::Mutex<AHashMap<ChunkPos, Arc<Chunk>>>>,
    /// A background write of the decoration frontier is running.
    persisting: Arc<std::sync::atomic::AtomicBool>,
    tx: Sender<Loaded>,
    rx: Receiver<Loaded>,
    pub generator: Arc<Generator>,
    pub store: Arc<RegionStore>,
    /// Vanilla 26.3 Anvil entity region storage (`dimensions/minecraft/overworld/entities` or `entities`).
    entity_store: Arc<rine_world::anvil::AnvilStore>,
    /// Latest queued entity chunk snapshots awaiting background disk write.
    saving_entities: Arc<parking_lot::Mutex<AHashMap<ChunkPos, Arc<Vec<rine_protocol::nbt::Tag>>>>>,
    /// Decoded entity NBT batches from chunks collected this tick.
    entity_loaded: Vec<(ChunkPos, Vec<rine_protocol::nbt::Tag>)>,
    /// Chunks known to have non-empty entity records on disk (avoids empty writes, like vanilla `emptyChunks`).
    entity_nonempty_on_disk: AHashSet<ChunkPos>,
    /// Block changes this tick, keyed by section (cx, sy, cz).
    pub changes: AHashMap<(i32, i32, i32), Vec<(u16, u16)>>,
    /// Positions changed since the last neighbor pass (see `neighbors::settle`).
    pub touched: Vec<BlockPos>,
    /// Positions changed since the last fluid pass (see `fluids::tick`).
    pub fluid_touched: Vec<BlockPos>,
    /// Positions changed since the last entity tick (wakes resting TNT).
    pub wake: Vec<BlockPos>,
    /// Scheduled fluid ticks.
    pub fluids: super::fluids::Sched,
    /// Redstone engine state: scheduled block ticks, block events, moving pistons.
    pub redstone: super::redstone::Rs,
    /// Block changes made outside the redstone engine, waiting for their
    /// vanilla side effects (`redstone::process`).
    pub rs_events: Vec<super::redstone::RsEvent>,
    /// Positions whose block entity was dropped by a block change; their
    /// typed container state is forgotten on the next container tick.
    pub be_removed: Vec<BlockPos>,
    /// Positions that got a new block entity (hoppers start ticking).
    pub be_added: Vec<BlockPos>,
    /// Set while the redstone engine writes, so its own writes are not queued.
    pub rs_mute: bool,
    /// Game time the redstone engine sees: the time of the last level tick
    /// (vanilla `getGameTime` between ticks, when packets are handled).
    pub rs_time: u64,
    /// Redstone positions from chunks loaded this tick (`Loaded::rs_scan`).
    pub rs_loaded: Vec<BlockPos>,
    /// Chunks whose lighting must be recomputed (after block changes).
    pub relight: AHashSet<ChunkPos>,
    /// Chunks with a lighting job running on the background pool.
    light_jobs: AHashSet<ChunkPos>,
    light_tx: Sender<LightDone>,
    light_rx: Receiver<LightDone>,
    light_buf: BytesMut,
    next_uid: u64,
}

static BACKGROUND: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();

/// Run `f` on the background pool: chunk generation, lighting, chunk saves and
/// player data writes. It is deliberately not the global rayon pool. The game
/// thread's `par_iter` calls queue behind whatever sits in the global pool, so
/// a join that queued hundreds of chunk jobs stalled the next tick for as long
/// as they took. Half the cores (at least one) serve background work.
pub fn spawn_background(f: impl FnOnce() + Send + 'static) {
    BACKGROUND
        .get_or_init(|| {
            let n = std::thread::available_parallelism().map_or(2, |n| n.get()) / 2;
            rayon::ThreadPoolBuilder::new().num_threads(n.max(1)).thread_name(|i| format!("bg-{i}")).build().expect("background pool")
        })
        .spawn(f);
}

impl World {
    pub fn new(seed: i64, dir: &str, vanilla_vegetation: bool) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (light_tx, light_rx) = crossbeam_channel::unbounded();
        Self {
            chunks: AHashMap::with_capacity(16384),
            viewer_idx: AHashMap::new(),
            pending: AHashSet::new(),
            saving: Default::default(),
            persisting: Default::default(),
            tx,
            rx,
            generator: Arc::new(Generator::for_world(seed, vanilla_vegetation, dir)),
            store: Arc::new(RegionStore::open(dir)),
            entity_store: Arc::new(rine_world::anvil::AnvilStore::open_entities(dir)),
            saving_entities: Default::default(),
            entity_loaded: Vec::new(),
            entity_nonempty_on_disk: AHashSet::new(),
            changes: AHashMap::new(),
            touched: Vec::new(),
            fluid_touched: Vec::new(),
            wake: Vec::new(),
            fluids: Default::default(),
            redstone: Default::default(),
            rs_events: Vec::new(),
            be_removed: Vec::new(),
            be_added: Vec::new(),
            rs_mute: false,
            rs_time: 0,
            rs_loaded: Vec::new(),
            relight: AHashSet::new(),
            light_jobs: AHashSet::new(),
            light_tx,
            light_rx,
            light_buf: BytesMut::new(),
            next_uid: 0,
        }
    }

    /// Spawn search over the saved chunks first, the generator for the rest.
    pub fn find_spawn(&self) -> (i32, i32, i32) {
        let store = self.store.clone();
        self.generator.find_spawn_with(move |pos| store.load(pos))
    }

    /// Ask for a chunk to be loaded or generated on the worker pool.
    pub fn request(&mut self, pos: ChunkPos) {
        if self.chunks.contains_key(&pos) || !self.pending.insert(pos) {
            return;
        }
        let tx = self.tx.clone();
        let gen = self.generator.clone();
        let store = self.store.clone();
        let saving = self.saving.clone();
        let entity_store = self.entity_store.clone();
        let saving_entities = self.saving_entities.clone();
        spawn_background(move || {
            let in_flight = saving.lock().get(&pos).map(|c| Chunk::clone(c));
            // `dirty` means "differs from disk": a loaded chunk, one whose queued write is
            // still running, and a freshly saved generated chunk are all clean. Otherwise
            // every save rewrote every loaded chunk.
            let (chunk, block_ticks) = match in_flight.or_else(|| store.load(pos)) {
                Some(mut c) => {
                    c.dirty = false;
                    (c, Vec::new())
                }
                None => {
                    let (mut c, block_ticks) = gen.generate_with_ticks(pos);
                    rine_world::light::light_chunk(&mut c);
                    // Saved here, off the tick. Vanilla decoration depends on request order,
                    // so such a chunk is never regenerated; the legacy generator's chunk
                    // would be written at its first save or unload anyway.
                    store.save(&c);
                    c.dirty = false;
                    if gen.saves_generated() {
                        gen.chunk_saved(pos);
                    }
                    (c, block_ticks)
                }
            };
            let in_flight_ents = saving_entities.lock().get(&pos).map(|v| (**v).clone());
            let entities = in_flight_ents
                .or_else(|| entity_store.load_raw_nbt(pos).map(|t| super::entity_data::decode_entity_chunk_nbt(&t)))
                .unwrap_or_default();
            let rs_scan = super::redstone::load_scan(&chunk);
            let frame = encode_chunk_frame(&chunk);
            let _ = tx.send(Loaded { chunk: Box::new(chunk), frame, rs_scan, block_ticks, entities });
        });
    }

    /// Move finished chunks into the map. Returns their positions.
    pub fn collect_loaded(&mut self, tick: u64) -> Vec<ChunkPos> {
        let mut done = Vec::new();
        while let Ok(l) = self.rx.try_recv() {
            let pos = l.chunk.pos;
            self.pending.remove(&pos);
            let v = l.chunk.version;
            self.rs_loaded.extend_from_slice(&l.rs_scan);
            self.redstone.chunk_loaded(pos.x, pos.z, self.rs_time);
            for (p, block) in l.block_ticks {
                self.redstone.schedule_at(p, block, self.rs_time + 1, super::redstone::engine::prio::NORMAL);
            }
            if !l.entities.is_empty() {
                self.entity_nonempty_on_disk.insert(pos);
                self.entity_loaded.push((pos, l.entities));
            }
            self.next_uid += 1;
            let uid = self.next_uid;
            self.chunks.insert(pos, ChunkSlot { chunk: l.chunk, frame: Some((v, l.frame)), forget_frame: None, viewers: Vec::new(), idle_since: tick, uid });
            done.push(pos);
        }
        done
    }

    /// Spawns entities loaded from Anvil entity regions on recently collected chunks.
    pub fn apply_loaded_entities(
        &mut self,
        ents: &mut super::entity::Entities,
        next_eid: &mut i32,
        ent_meta: &mut AHashMap<i32, super::cmd::EntMeta>,
    ) {
        if self.entity_loaded.is_empty() {
            return;
        }
        let batch = std::mem::take(&mut self.entity_loaded);
        super::entity_data::spawn_loaded_entities(ents, next_eid, ent_meta, batch);
    }

    /// Queues an off-tick Anvil entity chunk write (skips empty writes when disk is already empty).
    pub fn queue_entity_save(&mut self, pos: ChunkPos, entities: Vec<rine_protocol::nbt::Tag>) {
        if entities.is_empty() {
            if !self.entity_nonempty_on_disk.remove(&pos) {
                return;
            }
        } else {
            self.entity_nonempty_on_disk.insert(pos);
        }
        let batch = Arc::new(entities);
        if self.saving_entities.lock().insert(pos, batch).is_some() {
            return;
        }
        let entity_store = self.entity_store.clone();
        let saving = self.saving_entities.clone();
        spawn_background(move || loop {
            let Some(cur) = saving.lock().get(&pos).cloned() else { return };
            let tag = super::entity_data::encode_entity_chunk_nbt(pos, (*cur).clone());
            let _ = entity_store.save_raw_nbt(pos, &tag);
            let mut g = saving.lock();
            if g.get(&pos).is_some_and(|n| Arc::ptr_eq(n, &cur)) {
                g.remove(&pos);
                return;
            }
        });
    }

    pub fn is_pending(&self, pos: &ChunkPos) -> bool {
        self.pending.contains(pos)
    }

    /// Record `player_slot` as a viewer of chunk `pos`, maintaining an O(1) index for crowded chunks.
    #[inline]
    pub fn add_viewer(&mut self, pos: ChunkPos, player_slot: usize) {
        let Some(s) = self.chunks.get_mut(&pos) else { return };
        let idx = s.viewers.len();
        s.viewers.push(player_slot);
        if let Some(m) = self.viewer_idx.get_mut(&pos) {
            m.insert(player_slot, idx);
        } else if idx >= 32 {
            let mut m = AHashMap::with_capacity(s.viewers.len() * 2);
            for (i, &v) in s.viewers.iter().enumerate() {
                m.insert(v, i);
            }
            self.viewer_idx.insert(pos, m);
        }
    }

    /// Remove `player_slot` from chunk `pos` viewers in O(1) for crowded chunks, returning the slot.
    #[inline]
    pub fn remove_viewer(&mut self, pos: ChunkPos, player_slot: usize, tick: u64) -> Option<&mut ChunkSlot> {
        let s = self.chunks.get_mut(&pos)?;
        let (pos_in_vec, stale) = if let Some(m) = self.viewer_idx.get(&pos) {
            match m.get(&player_slot).copied() {
                Some(i) if s.viewers.get(i) == Some(&player_slot) => (Some(i), false),
                _ => (s.viewers.iter().position(|&v| v == player_slot), true),
            }
        } else {
            (s.viewers.iter().position(|&v| v == player_slot), false)
        };
        if stale {
            self.viewer_idx.remove(&pos);
        }
        if let Some(i) = pos_in_vec {
            let last_slot = *s.viewers.last().unwrap_or(&player_slot);
            s.viewers.swap_remove(i);
            if let Some(m) = self.viewer_idx.get_mut(&pos) {
                m.remove(&player_slot);
                if i < s.viewers.len() {
                    m.insert(last_slot, i);
                }
                if s.viewers.len() <= 16 {
                    self.viewer_idx.remove(&pos);
                }
            }
        }
        if s.viewers.is_empty() {
            s.idle_since = tick;
        }
        Some(s)
    }

    /// Framed chunk packet, re-encoding if the chunk changed since caching.
    pub fn chunk_frame(&mut self, pos: ChunkPos) -> Option<Bytes> {
        let slot = self.chunks.get_mut(&pos)?;
        let v = slot.chunk.version;
        match &slot.frame {
            Some((cv, f)) if *cv == v => Some(f.clone()),
            _ => {
                // A pending lighting job applies later and re-sends light to
                // the viewers; encode the current light now.
                let f = encode_chunk_frame(&slot.chunk);
                slot.frame = Some((slot.chunk.version, f.clone()));
                Some(f)
            }
        }
    }

    #[inline]
    pub fn get_block(&self, x: i32, y: i32, z: i32) -> u16 {
        if !(MIN_Y..=MAX_Y).contains(&y) {
            return 0;
        }
        match self.chunks.get(&ChunkPos::new(x >> 4, z >> 4)) {
            Some(s) => s.chunk.get(x & 15, y, z & 15),
            None => 0,
        }
    }

    pub fn is_loaded(&self, x: i32, z: i32) -> bool {
        self.chunks.contains_key(&ChunkPos::new(x >> 4, z >> 4))
    }

    /// Set a block and queue the client update. Returns the old state.
    pub fn set_block(&mut self, p: BlockPos, state: u16) -> u16 {
        if !(MIN_Y..=MAX_Y).contains(&p.y) {
            return 0;
        }
        let cp = ChunkPos::new(p.x >> 4, p.z >> 4);
        let Some(slot) = self.chunks.get_mut(&cp) else { return 0 };
        let old = slot.chunk.set(p.x & 15, p.y, p.z & 15, state);
        if old != state {
            let rel = (((p.x & 15) << 8) | ((p.z & 15) << 4) | (p.y & 15)) as u16;
            self.changes.entry((cp.x, p.y >> 4, cp.z)).or_default().push((rel, state));
            self.touched.push(p);
            self.fluid_touched.push(p);
            self.wake.push(p);
            if !self.rs_mute {
                self.rs_events.push(super::redstone::RsEvent::Set(p, old, state));
            }
            let b = &rine_data::get().blocks;
            let (so, sn) = (b.state(old), b.state(state));
            // `LevelChunk.setBlockState`: a different block drops the old
            // block entity (same block, other properties, keeps it)
            if so.block != sn.block {
                if !slot.chunk.block_entities.is_empty() {
                    let (lx, lz) = ((p.x & 15) as u8, (p.z & 15) as u8);
                    let before = slot.chunk.block_entities.len();
                    slot.chunk.block_entities.retain(|e| !(e.x == lx && e.z == lz && e.y as i32 == p.y));
                    if slot.chunk.block_entities.len() != before {
                        slot.chunk.dirty = true;
                        self.be_removed.push(p);
                    }
                }
                // a block with a block entity gets an empty one (its system
                // fills in the data); same-block property changes keep the old one
                if let Some(ty) = super::blockent::type_of_block(sn.block as u32) {
                    slot.chunk.block_entities.push(rine_world::chunk::BlockEntity {
                        x: (p.x & 15) as u8,
                        y: p.y as i16,
                        z: (p.z & 15) as u8,
                        type_id: ty,
                        nbt: super::blocks::signs::fresh_nbt(state),
                    });
                    slot.chunk.dirty = true;
                    self.be_added.push(p);
                }
            }
            if so.light_emit != sn.light_emit || so.light_block != sn.light_block {
                self.relight.insert(cp);
                let max_reach = if so.light_block != sn.light_block {
                    14
                } else {
                    (so.light_emit.max(sn.light_emit) as i32).saturating_sub(1)
                };
                let (lx, lz) = (p.x & 15, p.z & 15);
                for (dx, dz) in rine_world::light::NB_OFFSETS {
                    let dist_x = if dx < 0 { lx + 1 } else if dx > 0 { 16 - lx } else { 0 };
                    let dist_z = if dz < 0 { lz + 1 } else if dz > 0 { 16 - lz } else { 0 };
                    if dist_x + dist_z <= max_reach {
                        let ncp = ChunkPos::new(cp.x + dx, cp.z + dz);
                        if self.chunks.contains_key(&ncp) {
                            self.relight.insert(ncp);
                        }
                    }
                }
            }
        }
        old
    }

    /// Encode this tick's block changes: one frame per section with target chunk.
    /// Also refreshes lighting of changed chunks.
    pub fn drain_changes(&mut self) -> Vec<(Bytes, ChunkPos)> {
        let mut outv = Vec::with_capacity(self.changes.len());
        for ((cx, sy, cz), mut list) in self.changes.drain() {
            let cp = ChunkPos::new(cx, cz);
            if !self.chunks.get(&cp).is_some_and(|s| !s.viewers.is_empty()) {
                continue;
            }
            if list.len() > 1 {
                // keep the last write per position
                let mut seen = AHashSet::with_capacity(list.len());
                list.reverse();
                list.retain(|(rel, _)| seen.insert(*rel));
            }
            let p = if list.len() == 1 {
                let (rel, st) = list[0];
                let x = cx * 16 + ((rel >> 8) & 15) as i32;
                let z = cz * 16 + ((rel >> 4) & 15) as i32;
                let y = sy * 16 + (rel & 15) as i32;
                out::block_update(BlockPos::new(x, y, z), st)
            } else {
                out::section_blocks(cx, sy, cz, &list)
            };
            outv.push((out::frame(p), cp));
        }
        // Lighting runs on the background pool from a snapshot of each changed
        // chunk. Blocks go out now; the light arrives a tick or more later, and
        // is applied only if the chunk is still the same instance and version.
        while let Ok(done) = self.light_rx.try_recv() {
            self.light_jobs.remove(&done.pos);
            let Some(slot) = self.chunks.get_mut(&done.pos) else { continue };
            if slot.uid != done.uid {
                continue;
            }
            if slot.chunk.version != done.version {
                self.relight.insert(done.pos);
                continue;
            }
            for (s, (sky, bl)) in slot.chunk.sections.iter_mut().zip(done.sections) {
                s.sky = sky;
                s.block_light = bl;
            }
            // light is stored with the chunk; a save between the block change and this
            // result must not leave the old light on disk
            slot.chunk.dirty = true;
            slot.frame = None;
            if !slot.viewers.is_empty() {
                if self.light_buf.capacity() == 0 {
                    self.light_buf.reserve(8 * 1024);
                } else {
                    self.light_buf.clear();
                }
                b_light_update(&mut self.light_buf, &slot.chunk);
                let th = out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed);
                outv.push((rine_protocol::frame::encode_frame(&self.light_buf, th).0, done.pos));
            }
        }
        if !self.relight.is_empty() {
            let relight: Vec<ChunkPos> = self.relight.drain().collect();
            for cp in relight {
                let Some(slot) = self.chunks.get(&cp) else { continue };
                if self.light_jobs.contains(&cp) {
                    self.relight.insert(cp);
                    continue;
                }
                let mut tmp = light_snapshot(&slot.chunk);
                let nb_snaps: [Option<Chunk>; 8] = std::array::from_fn(|i| {
                    let (dx, dz) = rine_world::light::NB_OFFSETS[i];
                    self.chunks.get(&ChunkPos::new(cp.x + dx, cp.z + dz)).map(|s| light_snapshot(&s.chunk))
                });
                let (uid, version) = (slot.uid, slot.chunk.version);
                self.light_jobs.insert(cp);
                let tx = self.light_tx.clone();
                spawn_background(move || {
                    let nb_refs: [Option<&Chunk>; 8] = std::array::from_fn(|i| nb_snaps[i].as_ref());
                    rine_world::light::light_chunk_with_neighbors(&mut tmp, &nb_refs);
                    let sections = tmp.sections.into_iter().map(|s| (s.sky, s.block_light)).collect();
                    let _ = tx.send(LightDone { pos: cp, uid, version, sections });
                });
            }
        }
        outv
    }

    pub fn unload_idle(&mut self, tick: u64, keep: impl Fn(ChunkPos) -> bool) -> Vec<ChunkPos> {
        let mut victims = Vec::new();
        for (p, s) in &self.chunks {
            if s.viewers.is_empty() && tick.saturating_sub(s.idle_since) > 20 * 30 && !keep(*p) {
                victims.push(*p);
            }
        }
        for &p in &victims {
            super::blockinv::chunk_unloading(self, p);
            self.viewer_idx.remove(&p);
            if let Some(mut s) = self.chunks.remove(&p) {
                self.redstone.chunk_unloaded(p.x, p.z, &mut s.chunk);
                if s.chunk.dirty {
                    self.queue_save(Arc::from(s.chunk));
                }
            }
        }
        victims
    }

    /// Write `chunk` on the background pool. `saving` holds the newest snapshot per
    /// position, and an entry exists exactly while one writer for it runs: a newer
    /// snapshot replaces the entry and that writer writes again, so two writes of one
    /// chunk never overlap and the last one always lands.
    fn queue_save(&self, chunk: Arc<Chunk>) {
        let pos = chunk.pos;
        if self.saving.lock().insert(pos, chunk).is_some() {
            return;
        }
        let store = self.store.clone();
        let saving = self.saving.clone();
        spawn_background(move || loop {
            let Some(c) = saving.lock().get(&pos).cloned() else { return };
            store.save(&c);
            let mut g = saving.lock();
            if g.get(&pos).is_some_and(|n| Arc::ptr_eq(n, &c)) {
                g.remove(&pos);
                return;
            }
        });
    }

    /// Saves the changed chunks, then writes the decoration frontier in the background.
    pub fn save_all(&mut self) {
        self.save_chunks();
        if self.persisting.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return;
        }
        let gen = self.generator.clone();
        let busy = self.persisting.clone();
        spawn_background(move || {
            gen.persist();
            busy.store(false, std::sync::atomic::Ordering::Release);
        });
    }

    /// `save_all` that returns once everything is on disk (server stop, `save-all flush`).
    pub fn save_all_blocking(&mut self) {
        self.save_chunks();
        while self.persisting.load(std::sync::atomic::Ordering::Acquire) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.generator.persist();
        let saving = self.saving.clone();
        while !saving.lock().is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let saving_ents = self.saving_entities.clone();
        while !saving_ents.lock().is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        self.store.flush();
        self.entity_store.flush();
    }

    /// Queue every changed chunk for a background write. The game thread only takes
    /// a snapshot of each (vanilla serializes the chunk on its main thread too and
    /// leaves the disk to its IO worker); `save-all` used to write them all here and
    /// stalled the tick for seconds after a burst of new chunks.
    pub(super) fn save_chunks(&mut self) {
        super::blockinv::flush_all(self);
        let mut snaps = Vec::new();
        for s in self.chunks.values_mut() {
            if s.chunk.dirty {
                s.chunk.dirty = false;
                snaps.push(Arc::new(Chunk::clone(&s.chunk)));
            }
        }
        for c in snaps {
            self.queue_save(c);
        }
    }

    #[inline]
    pub fn has_settle_work(&self) -> bool {
        !self.rs_events.is_empty()
            || !self.touched.is_empty()
            || !self.changes.is_empty()
            || !self.relight.is_empty()
            || !self.light_jobs.is_empty()
    }
}

impl super::blockinv::ChunkAccess for World {
    #[inline]
    fn chunk_mut(&mut self, cp: ChunkPos) -> Option<&mut Chunk> {
        self.chunks.get_mut(&cp).map(|s| &mut *s.chunk)
    }
}

#[inline]
fn light_snapshot(c: &Chunk) -> Chunk {
    let mut tmp = Chunk::new(c.pos);
    for (dst, src) in tmp.sections.iter_mut().zip(&c.sections) {
        dst.blocks = src.blocks.clone();
        dst.single = src.single;
        dst.non_air = src.non_air;
    }
    tmp
}

pub fn encode_forget_frame(pos: ChunkPos, th: i32) -> Bytes {
    rine_protocol::frame::encode_packet(rine_protocol::ids::play::C_FORGET_LEVEL_CHUNK, th, |b| {
        use rine_protocol::Writer;
        b.w_i64((pos.x as u32 as i64) | ((pos.z as u32 as i64) << 32));
    })
    .0
}

/// light_update packet (id 49): VarInt chunkX, VarInt chunkZ, light data.
fn b_light_update(b: &mut BytesMut, c: &Chunk) {
    use rine_protocol::Writer;
    b.w_varint(rine_protocol::ids::play::C_LIGHT_UPDATE);
    b.w_varint(c.pos.x);
    b.w_varint(c.pos.z);
    rine_world::encode::write_light(c, b);
}

fn encode_chunk_frame(chunk: &Chunk) -> Bytes {
    thread_local! {
        static PKT_BUF: std::cell::RefCell<BytesMut> = std::cell::RefCell::new(BytesMut::with_capacity(64 * 1024));
    }
    PKT_BUF.with(|cell| match cell.try_borrow_mut() {
        Ok(mut b) => {
            b.clear();
            rine_world::encode::encode_chunk_packet(chunk, &mut b);
            let f = rine_protocol::frame::encode_frame(&b, out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed)).0;
            if b.capacity() > 512 * 1024 {
                *b = BytesMut::with_capacity(64 * 1024);
            }
            f
        }
        Err(_) => {
            let mut b = BytesMut::with_capacity(16 * 1024);
            rine_world::encode::encode_chunk_packet(chunk, &mut b);
            out::frame(b)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(w: &mut World, pos: ChunkPos) {
        w.request(pos);
        while !w.chunks.contains_key(&pos) {
            w.collect_loaded(0);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// A chunk equal to what is on disk is clean, so a save writes only edited chunks
    /// (`save-all` used to rewrite every loaded chunk on the game thread).
    #[test]
    fn only_edited_chunks_are_saved() {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dir_s = dir.to_string_lossy().into_owned();
        let stone = rine_data::get().blocks.parse_state("minecraft:stone").expect("stone");
        let (a, b) = (ChunkPos::new(40, 40), ChunkPos::new(41, 40));
        let p = BlockPos::new(a.x * 16 + 3, 250, a.z * 16 + 5);
        {
            let mut w = World::new(1, &dir_s, false);
            load(&mut w, a);
            load(&mut w, b);
            // generated chunks are written by the worker and come back clean
            assert!(!w.chunks[&a].chunk.dirty && !w.chunks[&b].chunk.dirty);
            assert!(w.store.load(b).is_some());
            w.set_block(p, stone);
            assert!(w.chunks[&a].chunk.dirty && !w.chunks[&b].chunk.dirty);
            w.save_all();
            assert!(!w.chunks[&a].chunk.dirty);
            w.save_all_blocking();
        }
        let mut w = World::new(1, &dir_s, false);
        load(&mut w, a);
        assert!(!w.chunks[&a].chunk.dirty, "a loaded chunk is clean");
        assert_eq!(w.get_block(p.x, p.y, p.z), stone, "the edit reached the disk");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Snapshots queued while a write runs end with the newest one on disk.
    #[test]
    fn newest_queued_snapshot_lands() {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-saveq-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let w = World::new(1, &dir.to_string_lossy(), false);
        let pos = ChunkPos::new(-7, 3);
        for i in 1..=50u16 {
            let mut c = Chunk::new(pos);
            c.set(0, 0, 0, i);
            w.queue_save(Arc::new(c));
        }
        while !w.saving.lock().is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(w.store.load(pos).expect("saved").get(0, 0, 0), 50);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cross_chunk_relight_updates_neighbor_chunk() {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-relight-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut w = World::new(1, &dir.to_string_lossy(), false);
        let c00 = ChunkPos::new(0, 0);
        let c10 = ChunkPos::new(1, 0);
        load(&mut w, c00);
        load(&mut w, c10);

        let glow = rine_data::get().blocks.default_state("minecraft:glowstone");
        w.set_block(BlockPos::new(15, 70, 8), glow);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let _ = w.drain_changes();
            if !w.relight.is_empty() || !w.light_jobs.is_empty() {
                assert!(std::time::Instant::now() < deadline, "relight timed out");
                std::thread::sleep(std::time::Duration::from_millis(2));
            } else {
                break;
            }
        }
        let sy = ((70 - MIN_Y) >> 4) as usize;
        let ly = ((70 - MIN_Y) & 15) as usize;
        let bl = w.chunks[&c10].chunk.sections[sy].block_light.as_ref().expect("neighbor (1,0) receives block light");
        let cell = (ly << 8) | (8 << 4);
        assert_eq!(bl[cell >> 1] & 15, 14);

        w.set_block(BlockPos::new(15, 70, 8), 0);
        let deadline2 = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let _ = w.drain_changes();
            if !w.relight.is_empty() || !w.light_jobs.is_empty() {
                assert!(std::time::Instant::now() < deadline2, "clear relight timed out");
                std::thread::sleep(std::time::Duration::from_millis(2));
            } else {
                break;
            }
        }
        let cleared = w.chunks[&c10].chunk.sections[sy]
            .block_light
            .as_ref()
            .map_or(0, |arr| arr[cell >> 1] & 15);
        assert!(cleared < 14, "removing glowstone clears neighbor light (got {cleared})");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn anvil_entity_chunk_round_trip_and_clear() {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-ent-persist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dir_s = dir.to_string_lossy().into_owned();
        let cp = ChunkPos::new(1, -2);
        let base_pos = [cp.x as f64 * 16.0 + 4.5, 70.0, cp.z as f64 * 16.0 + 8.5];

        let data = rine_data::get();
        let zombie_ty = data.entities.id("zombie").unwrap() as u16;
        let item_ty = super::super::entity_data::ids().item;
        let orb_ty = super::super::entity_data::ids().experience_orb;
        let arrow_ty = super::super::entity_data::ids().arrow;
        let diamond_id = data.items.by_name("diamond").unwrap().id;

        // 1. Save zombie (hp 11.5, baby), item stack (diamond x3), XP orb (val 17), and stuck arrow
        {
            let mut w = World::new(7, &dir_s, false);
            load(&mut w, cp);
            let mut ents = super::super::entity::Entities::default();
            let mut meta: AHashMap<i32, super::super::cmd::EntMeta> = AHashMap::new();
            let mut next_eid = 100;

            let mut z = super::super::entity::Ent::new(
                next_eid,
                uuid::Uuid::new_v4(),
                zombie_ty,
                super::super::entity_data::other_kind(zombie_ty),
                base_pos,
                [0.0; 3],
            );
            next_eid += 1;
            if let super::super::entity::Kind::Mob(m) = &mut z.kind {
                m.health = 11.5;
                m.is_baby = true;
                m.persistence_required = true;
            }
            let z_uuid = z.uuid;
            ents.spawn(z);

            let it = super::super::entity::Ent::new(
                next_eid,
                uuid::Uuid::new_v4(),
                item_ty,
                super::super::entity::Kind::Item { stack: crate::stack::Stack::new(diamond_id, 3), pickup_delay: 5 },
                [base_pos[0] + 1.0, base_pos[1], base_pos[2]],
                [0.0; 3],
            );
            next_eid += 1;
            ents.spawn(it);

            let orb = super::super::entity::Ent::new(
                next_eid,
                uuid::Uuid::new_v4(),
                orb_ty,
                super::super::entity::Kind::XpOrb { value: 17, count: 2 },
                [base_pos[0] + 2.0, base_pos[1], base_pos[2]],
                [0.0; 3],
            );
            next_eid += 1;
            ents.spawn(orb);

            let arr = super::super::entity::Ent::new(
                next_eid,
                uuid::Uuid::new_v4(),
                arrow_ty,
                super::super::entity::Kind::Arrow { kind: super::super::projectile::ArrowKind::Normal, owner_eid: 0, damage: 2.5, in_ground: true, in_ground_time: 12, pickup: 1, crit: true },
                [base_pos[0] + 3.0, base_pos[1], base_pos[2]],
                [0.0; 3],
            );
            ents.spawn(arr);

            for (c, tags) in super::super::entity_data::snapshot_chunk_entities(&ents, &meta, [cp]) {
                w.queue_entity_save(c, tags);
            }
            w.save_all_blocking();

            // Verify .mca exists under vanilla 26.3 entities directory
            let mca = dir.join("dimensions").join("minecraft").join("overworld").join("entities").join("r.0.-1.mca");
            assert!(mca.is_file(), "expected entity region file at {}", mca.display());

            // 2. Restart fresh World and reload chunk -> verify all 4 entities restored with exact state
            let mut w2 = World::new(7, &dir_s, false);
            load(&mut w2, cp);
            let mut ents2 = super::super::entity::Entities::default();
            let mut next_eid2 = 500;
            w2.apply_loaded_entities(&mut ents2, &mut next_eid2, &mut meta);
            assert_eq!(ents2.list.len(), 4);

            let z2 = ents2.list.iter().find(|e| e.uuid == z_uuid).expect("zombie restored");
            assert!(matches!(&z2.kind, super::super::entity::Kind::Mob(m) if (m.health - 11.5).abs() < 1e-4 && m.is_baby && m.persistence_required));
            assert!(ents2.list.iter().any(|e| matches!(&e.kind, super::super::entity::Kind::Item { stack, pickup_delay: 5 } if stack.item == diamond_id && stack.count == 3)));
            assert!(ents2.list.iter().any(|e| matches!(&e.kind, super::super::entity::Kind::XpOrb { value: 17, count: 2 })));
            assert!(ents2.list.iter().any(|e| matches!(&e.kind, super::super::entity::Kind::Arrow { in_ground: true, pickup: 1, crit: true, .. })));

            // 3. Unload/clear all entities and save -> next reload should have 0 entities
            let batches = super::super::entity_data::unload_chunk_entities(&mut ents2, &meta, &[cp]);
            assert!(ents2.list.iter().all(|e| e.removed));
            assert_eq!(batches[0].1.len(), 4);
            for (c, tags) in super::super::entity_data::snapshot_chunk_entities(&ents2, &meta, [cp]) {
                w2.queue_entity_save(c, tags);
            }
            w2.save_all_blocking();
        }

        let mut w3 = World::new(7, &dir_s, false);
        load(&mut w3, cp);
        let mut ents3 = super::super::entity::Entities::default();
        let mut meta3 = AHashMap::new();
        let mut next_eid3 = 900;
        w3.apply_loaded_entities(&mut ents3, &mut next_eid3, &mut meta3);
        assert!(ents3.list.is_empty(), "cleared entity chunk should reload empty");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
