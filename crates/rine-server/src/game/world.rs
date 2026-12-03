//! Loaded chunks, async generation/loading, block access and per-tick
//! batching of block changes into one packet per changed section.

use crate::out;
use ahash::{AHashMap, AHashSet};
use bytes::{Bytes, BytesMut};
use crossbeam_channel::{Receiver, Sender};
use rine_protocol::BlockPos;
use rine_world::{gen::Generator, storage::RegionStore, Chunk, ChunkPos, DimensionId};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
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

/// Lighting computed off the game thread for one chunk snapshot, including the
/// pre-encoded network frame so `Game::stream` never encodes or compresses on tick.
struct LightDone {
    pos: ChunkPos,
    uid: u64,
    version: u64,
    complete: bool,
    sections: Vec<(Option<Arc<[u8; 2048]>>, Option<Arc<[u8; 2048]>>)>,
    extreme_light: [Option<Arc<[u8; 2048]>>; 4],
    sky_light_sources: [i16; 256],
    sky_sources_version: u64,
    frame: Option<Bytes>,
}

enum GenMsg {
    Loaded(Loaded),
    Cancelled(ChunkPos),
}

pub struct Loaded {
    pub chunk: Box<Chunk>,
    pub frame: Option<Bytes>,
    /// Redstone positions from `redstone::load_scan`.
    pub rs_scan: Vec<BlockPos>,
    pub rod_scan: Vec<BlockPos>,
    pub bubble_scan: Vec<BlockPos>,
    pub block_ticks: Vec<(BlockPos, u16)>,
    /// Entities loaded from `entities/r.<rx>.<rz>.mca` off-tick.
    pub entities: Vec<rine_protocol::nbt::Tag>,
    /// True when the chunk was freshly generated (never loaded from disk); triggers vanilla
    /// `NaturalSpawner.spawnMobsForChunkGeneration`.
    pub newly_generated: bool,
}

/// Chunk + cheap `Arc`-cloned live container contents awaiting background NBT materialization and disk save.
struct PendingChunkSave {
    chunk: Chunk,
    containers: super::blockinv::ChunkContainerSnap,
}

impl PendingChunkSave {
    fn materialize(&self) -> Chunk {
        let mut c = self.chunk.clone();
        super::blockinv::apply_chunk_snapshot(&mut c, &self.containers);
        c
    }
}

/// In-flight disk save entry coalescing newer snapshots and preserving `mark_gen_saved`.
struct SavingEntry {
    snap: Arc<PendingChunkSave>,
    mark_gen_saved: bool,
}

/// Returns `(min_dist_sq, within_range)` for `pos` against active player anchors.
/// When `anchors` is empty (spawn preload or unit tests), returns `(0, true)` so
/// explicit requests are never cancelled.
#[inline]
fn anchor_priority(pos: ChunkPos, anchors: &[(ChunkPos, i32)]) -> (i64, bool) {
    if anchors.is_empty() {
        return (0, true);
    }
    let mut min_d2 = i64::MAX;
    let mut in_range = false;
    for &(ac, view) in anchors {
        let dx = i64::from(pos.x) - i64::from(ac.x);
        let dz = i64::from(pos.z) - i64::from(ac.z);
        let d2 = dx * dx + dz * dz;
        if d2 < min_d2 {
            min_d2 = d2;
        }
        let limit = i64::from(view) + 2;
        if dx.abs() <= limit && dz.abs() <= limit {
            in_range = true;
        }
    }
    (min_d2, in_range)
}

#[derive(Default)]
struct GenQueueState {
    heap: BinaryHeap<Reverse<(i64, u64, i32, i32, bool)>>,
    scratch: Vec<(u64, ChunkPos, bool)>,
    anchors: Vec<(ChunkPos, i32)>,
    dirty: bool,
    next_seq: u64,
    active_workers: usize,
}

#[derive(Default)]
struct GenQueue {
    state: parking_lot::Mutex<GenQueueState>,
}

impl GenQueue {
    fn push(&self, pos: ChunkPos, cancellable: bool) -> bool {
        let mut g = self.state.lock();
        let (d2, _) = anchor_priority(pos, &g.anchors);
        let seq = g.next_seq;
        g.next_seq = seq.wrapping_add(1);
        g.heap.push(Reverse((d2, seq, pos.x, pos.z, cancellable)));
        let max_workers = gen_pool_threads();
        if g.active_workers < max_workers {
            g.active_workers += 1;
            true
        } else {
            false
        }
    }

    fn update_anchors(&self, anchors: &[(ChunkPos, i32)]) {
        let mut g = self.state.lock();
        g.anchors.clear();
        g.anchors.extend_from_slice(anchors);
        g.dirty = true;
    }

    fn pop_next(&self, alive: &std::sync::atomic::AtomicBool, cancelled: &mut Vec<ChunkPos>) -> Option<ChunkPos> {
        let mut g = self.state.lock();
        if !alive.load(std::sync::atomic::Ordering::Relaxed) {
            g.heap.clear();
            g.active_workers = g.active_workers.saturating_sub(1);
            return None;
        }
        if g.dirty {
            g.dirty = false;
            if !g.anchors.is_empty() && !g.heap.is_empty() {
                let mut scratch = std::mem::take(&mut g.scratch);
                scratch.clear();
                while let Some(Reverse((_, seq, x, z, cancellable))) = g.heap.pop() {
                    scratch.push((seq, ChunkPos::new(x, z), cancellable));
                }
                for &(seq, pos, cancellable) in &scratch {
                    let (d2, in_range) = anchor_priority(pos, &g.anchors);
                    if !cancellable || in_range {
                        g.heap.push(Reverse((d2, seq, pos.x, pos.z, cancellable)));
                    } else {
                        cancelled.push(pos);
                    }
                }
                g.scratch = scratch;
            }
        }
        while let Some(Reverse((_, _, x, z, cancellable))) = g.heap.pop() {
            let pos = ChunkPos::new(x, z);
            if !cancellable || anchor_priority(pos, &g.anchors).1 {
                return Some(pos);
            }
            cancelled.push(pos);
        }
        g.active_workers = g.active_workers.saturating_sub(1);
        None
    }
}

pub struct World {
    dim: DimensionId,
    pub chunks: AHashMap<ChunkPos, ChunkSlot>,
    viewer_idx: AHashMap<ChunkPos, AHashMap<usize, usize>>,
    pending: AHashSet<ChunkPos>,
    /// Unloaded chunks whose background save has not finished: a request in that window reads them from
    /// here, since a generated chunk cannot be generated again (vanilla decoration).
    saving: Arc<parking_lot::Mutex<AHashMap<ChunkPos, SavingEntry>>>,
    /// A background write of the decoration frontier is running.
    persisting: Arc<std::sync::atomic::AtomicBool>,
    gen_queue: Arc<GenQueue>,
    /// Main-thread mirror of active deduplicated player anchors for zero-lock change checks and light priority.
    anchors: Vec<(ChunkPos, i32)>,
    anchor_dedup: Vec<(ChunkPos, i32)>,
    prepared_tick: AHashSet<ChunkPos>,
    tx: Sender<GenMsg>,
    rx: Receiver<GenMsg>,
    pub generator: Arc<Generator>,
    pub store: Arc<RegionStore>,
    /// Vanilla 26.3 Anvil entity region storage (`dimensions/minecraft/overworld/entities` or `entities`).
    entity_store: Arc<rine_world::anvil::AnvilStore>,
    /// Latest queued entity chunk snapshots awaiting background disk write.
    saving_entities: Arc<parking_lot::Mutex<AHashMap<ChunkPos, Arc<Vec<rine_protocol::nbt::Tag>>>>>,
    /// Decoded entity NBT batches from chunks collected this tick.
    entity_loaded: Vec<(ChunkPos, Vec<rine_protocol::nbt::Tag>)>,
    /// Freshly generated chunks collected this tick that need vanilla `spawnMobsForChunkGeneration`.
    newly_generated: Vec<ChunkPos>,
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
    /// Sculk listener blocks added or removed by `set_block`: `(pos, old_state, new_state)`.
    sculk_changed: Vec<(BlockPos, u16, u16)>,
    /// Set while the redstone engine writes, so its own writes are not queued.
    pub rs_mute: bool,
    /// Game time the redstone engine sees: the time of the last level tick
    /// (vanilla `getGameTime` between ticks, when packets are handled).
    pub rs_time: u64,
    /// Redstone positions from chunks loaded this tick (`Loaded::rs_scan`).
    pub rs_loaded: Vec<BlockPos>,
    /// Loaded lightning rod positions indexed by chunk for O(1) lookup (`findLightningRod`).
    lightning_rods: AHashMap<ChunkPos, Vec<BlockPos>>,
    /// Active transient archaeology brushing states (`BrushableBlockEntity`).
    brushable: AHashMap<BlockPos, super::structures::brush::BrushState>,
    /// Vanilla `PoiManager` backed by `dimensions/minecraft/<dim>/poi/r.<rx>.<rz>.mca`.
    poi: rine_world::PoiManager,
    /// Vanilla 26.3 `TicketStorage` + `DistanceManager` (`FULL` / `BLOCK_TICKING` / `ENTITY_TICKING`).
    tickets: rine_world::DistanceManager,
    simulation_distance: i32,
    /// Vanilla 26.3 per-dimension `Raids` SavedData state (`raids.dat`).
    raids: rine_world::saved::RaidsStore,
    /// Active End Gateway BE positions in loaded chunks mapped to `teleportCooldown` (0 = ready).
    end_gateways: AHashMap<BlockPos, i32>,
    /// Vanilla 26.3 synchronous incremental `LevelLightEngine` (block & sky BFS).
    light_engine: rine_world::light_engine::LevelLightEngine,
    /// Chunks touched by synchronous incremental lighting awaiting `C_LIGHT_UPDATE` broadcast.
    inc_light_chunks: AHashSet<ChunkPos>,
    /// Chunks whose lighting must be recomputed (after block changes).
    pub relight: AHashSet<ChunkPos>,
    /// Reusable scratch buffer for selecting closest relight jobs without per-tick allocs.
    relight_scratch: Vec<(i64, ChunkPos)>,
    /// Chunks with a lighting job running on the background pool.
    light_jobs: AHashSet<ChunkPos>,
    light_tx: Sender<LightDone>,
    light_rx: Receiver<LightDone>,
    light_buf: BytesMut,
    alive: Arc<std::sync::atomic::AtomicBool>,
    next_uid: u64,
}

static GEN_POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
static LIGHT_POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
static IO_SAVE_POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();

#[inline]
fn gen_pool_threads() -> usize {
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    cores.saturating_sub(2).clamp(2, 32)
}

fn gen_pool() -> &'static rayon::ThreadPool {
    GEN_POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(gen_pool_threads())
            .thread_name(|i| format!("gen-{i}"))
            .build()
            .expect("gen pool")
    })
}

fn light_pool() -> &'static rayon::ThreadPool {
    LIGHT_POOL.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        let n = (cores / 3).clamp(2, 8);
        rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .thread_name(|i| format!("light-{i}"))
            .build()
            .expect("light pool")
    })
}

fn io_save_pool() -> &'static rayon::ThreadPool {
    IO_SAVE_POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .thread_name(|i| format!("io-save-{i}"))
            .build()
            .expect("io-save pool")
    })
}

/// Run `f` on the dedicated disk I/O pool (player data saves, etc.), isolated from
/// chunk generation and lighting workers.
pub fn spawn_background(f: impl FnOnce() + Send + 'static) {
    io_save_pool().spawn(f);
}

fn enqueue_chunk_save(
    snap: Arc<PendingChunkSave>,
    mark_gen_saved: bool,
    store: Arc<RegionStore>,
    saving: Arc<parking_lot::Mutex<AHashMap<ChunkPos, SavingEntry>>>,
    gen: Arc<Generator>,
) {
    let pos = snap.chunk.pos;
    {
        let mut g = saving.lock();
        if let Some(entry) = g.get_mut(&pos) {
            entry.snap = snap;
            entry.mark_gen_saved |= mark_gen_saved;
            return;
        }
        g.insert(pos, SavingEntry { snap, mark_gen_saved });
    }
    io_save_pool().spawn(move || loop {
        let (s, mark) = {
            let g = saving.lock();
            let Some(e) = g.get(&pos) else { return };
            (Arc::clone(&e.snap), e.mark_gen_saved)
        };
        let c = s.materialize();
        store.save(&c);
        if mark {
            gen.chunk_saved(pos);
        }
        let mut g = saving.lock();
        if let Some(e) = g.get_mut(&pos) {
            if Arc::ptr_eq(&e.snap, &s) {
                g.remove(&pos);
                return;
            }
            if mark {
                e.mark_gen_saved = false;
            }
        } else {
            return;
        }
    });
}

impl Drop for World {
    fn drop(&mut self) {
        self.alive.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

struct SlotMapAccess<'a>(&'a mut AHashMap<ChunkPos, ChunkSlot>);

impl rine_world::light_engine::LightChunkAccess for SlotMapAccess<'_> {
    #[inline]
    fn chunk(&self, pos: ChunkPos) -> Option<&Chunk> { self.0.get(&pos).map(|s| s.chunk.as_ref()) }
    #[inline]
    fn chunk_mut(&mut self, pos: ChunkPos) -> Option<&mut Chunk> { self.0.get_mut(&pos).map(|s| s.chunk.as_mut()) }
}

impl World {
    pub fn new(seed: i64, dir: &str, vanilla_vegetation: bool) -> Self {
        Self::new_dim(seed, dir, vanilla_vegetation, DimensionId::Overworld)
    }

    /// Creates the Overworld with Vanilla 26.3 `level-type` and default `WorldOptions`.
    pub fn new_overworld(seed: i64, dir: &str, vanilla_vegetation: bool, level_type: &str, generator_settings: &str) -> Self {
        Self::new_overworld_with_options(seed, dir, vanilla_vegetation, level_type, generator_settings, rine_world::gen::presets::WorldOptions::default())
    }

    /// Creates the Overworld with Vanilla 26.3 `level-type` and explicit `WorldOptions` (`generate_structures`, `bonus_chest`).
    pub fn new_overworld_with_options(
        seed: i64, dir: &str, vanilla_vegetation: bool, level_type: &str, generator_settings: &str,
        options: rine_world::gen::presets::WorldOptions,
    ) -> Self {
        let lt = level_type.trim().to_ascii_lowercase();
        let short = lt.strip_prefix("minecraft:").unwrap_or(&lt);
        let generator = match short {
            "flat" => Generator::flat_with_options(seed, rine_world::gen::presets::FlatLevelGeneratorSettings::from_server_settings(generator_settings), options),
            "debug_all_block_states" | "debug" => Generator::debug(),
            _ => match rine_worldgen::WorldPreset::from_level_type(short) {
                Some(preset) if preset != rine_worldgen::WorldPreset::Normal => {
                    let fixed = (preset == rine_worldgen::WorldPreset::SingleBiomeSurface)
                        .then(|| rine_world::gen::presets::parse_single_biome(generator_settings))
                        .flatten();
                    Generator::for_overworld_preset(seed, vanilla_vegetation, Some(dir), preset, fixed.as_deref(), options)
                }
                _ => Generator::for_dim_with_options(seed, vanilla_vegetation, dir, DimensionId::Overworld, options),
            },
        };
        Self::with_generator(generator, dir, DimensionId::Overworld)
    }

    /// Places a Vanilla 26.3 bonus chest + torches near `spawn` (`WorldOptions.bonus_chest`).
    pub fn place_bonus_chest_near(&mut self, spawn: (i32, i32, i32), seed: i64, tick: u64) -> Option<BlockPos> {
        let cp = ChunkPos::of_block(spawn.0, spawn.2);
        self.ensure_chunk(cp, tick);
        let slot = self.chunks.get_mut(&cp)?;
        let (x, y, z) = rine_world::gen::presets::place_bonus_chest_in_chunk(&mut slot.chunk, spawn.0, spawn.1, spawn.2, seed)?;
        slot.frame = None;
        Some(BlockPos::new(x, y, z))
    }

    pub fn new_dim(seed: i64, dir: &str, vanilla_vegetation: bool, dim: DimensionId) -> Self {
        Self::new_dim_with_options(seed, dir, vanilla_vegetation, dim, rine_world::gen::presets::WorldOptions::default())
    }

    pub fn new_dim_with_options(seed: i64, dir: &str, vanilla_vegetation: bool, dim: DimensionId, options: rine_world::gen::presets::WorldOptions) -> Self {
        Self::with_generator(Generator::for_dim_with_options(seed, vanilla_vegetation, dir, dim, options), dir, dim)
    }

    fn with_generator(generator: Generator, dir: &str, dim: DimensionId) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (light_tx, light_rx) = crossbeam_channel::unbounded();
        let init_cap = if dim == DimensionId::Overworld { 16384 } else { 256 };
        Self {
            dim, chunks: AHashMap::with_capacity(init_cap), viewer_idx: AHashMap::new(), pending: AHashSet::new(),
            saving: Default::default(), persisting: Default::default(), gen_queue: Default::default(),
            anchors: Vec::new(), anchor_dedup: Vec::new(), prepared_tick: AHashSet::new(), tx, rx,
            generator: Arc::new(generator),
            store: Arc::new(RegionStore::open_dim(dir, dim)),
            entity_store: Arc::new(rine_world::anvil::AnvilStore::open_entities_dim(dir, dim)),
            saving_entities: Default::default(), entity_loaded: Vec::new(), newly_generated: Vec::new(),
            entity_nonempty_on_disk: AHashSet::new(), changes: AHashMap::new(), touched: Vec::new(),
            fluid_touched: Vec::new(), wake: Vec::new(), fluids: Default::default(), redstone: Default::default(),
            rs_events: Vec::new(), be_removed: Vec::new(), be_added: Vec::new(), sculk_changed: Vec::new(),
            rs_mute: false, rs_time: 0, rs_loaded: Vec::new(), lightning_rods: AHashMap::new(),
            brushable: AHashMap::new(), poi: rine_world::PoiManager::open(dir, dim),
            tickets: rine_world::DistanceManager::new(), simulation_distance: 10,
            raids: rine_world::saved::RaidsStore::default(), end_gateways: AHashMap::new(),
            light_engine: rine_world::light_engine::LevelLightEngine::new(), inc_light_chunks: AHashSet::new(),
            relight: AHashSet::new(), relight_scratch: Vec::new(), light_jobs: AHashSet::new(),
            light_tx, light_rx, light_buf: BytesMut::new(),
            alive: Arc::new(std::sync::atomic::AtomicBool::new(true)), next_uid: 0,
        }
    }

    #[inline]
    pub fn has_pending_light(&self) -> bool {
        !self.relight.is_empty() || !self.light_jobs.is_empty() || !self.inc_light_chunks.is_empty()
    }
    #[inline]
    pub fn block_light_at(&self, x: i32, y: i32, z: i32) -> u8 {
        self.chunks.get(&ChunkPos::of_block(x, z)).map_or(0, |s| rine_world::light_engine::get_block_light_from_chunk(&s.chunk, x, y, z))
    }
    #[inline]
    pub fn sky_light_at(&self, x: i32, y: i32, z: i32) -> u8 {
        self.chunks.get(&ChunkPos::of_block(x, z)).map_or(0, |s| rine_world::light_engine::get_sky_light_from_chunk(&s.chunk, x, y, z))
    }
    #[inline]
    pub fn raw_brightness_at(&self, x: i32, y: i32, z: i32, sky_darken: u8) -> u8 {
        self.sky_light_at(x, y, z).saturating_sub(sky_darken).max(self.block_light_at(x, y, z))
    }
    #[inline]
    pub fn chunk_inhabited_time(&self, x: i32, z: i32) -> i64 {
        self.chunks.get(&ChunkPos::of_block(x, z)).map_or(0, |s| s.chunk.inhabited_time)
    }
    #[inline]
    pub fn dim(&self) -> DimensionId {
        self.dim
    }

    /// Drain sculk listener block additions/removals recorded by `set_block`.
    #[inline]
    pub fn take_sculk_changed(&mut self) -> Vec<(BlockPos, u16, u16)> {
        if self.sculk_changed.is_empty() {
            Vec::new()
        } else {
            std::mem::take(&mut self.sculk_changed)
        }
    }

    #[inline]
    pub fn brush_state(&self, pos: BlockPos) -> Option<super::structures::brush::BrushState> {
        self.brushable.get(&pos).copied()
    }

    #[inline]
    pub fn set_brush_state(&mut self, pos: BlockPos, state: super::structures::brush::BrushState) {
        self.brushable.insert(pos, state);
    }

    #[inline]
    pub fn remove_brush_state(&mut self, pos: BlockPos) {
        self.brushable.remove(&pos);
    }

    /// Finds the closest matching POI in this dimension within `radius` blocks (`PoiManager.findClosestWithType`).
    pub fn locate_poi(
        &mut self,
        pred: impl Fn(rine_world::poi::PoiType) -> bool,
        origin: (i32, i32, i32),
        radius: i32,
    ) -> Option<rine_world::poi::PoiRecord> {
        self.poi.find_closest_in_square(pred, origin, radius, rine_world::poi::PoiOccupancy::Any)
    }

    /// Vanilla `PortalForcer.findClosestPortalPosition`: queries `PoiManager` across both loaded
    /// and unloaded chunks (`poi/r.<rx>.<rz>.mca`) within Chebyshev `radius`, verifying each candidate
    /// block state and pruning stale POI records.
    pub fn find_closest_portal_poi(
        &mut self,
        origin: BlockPos,
        radius: i32,
        border_bounds: (f64, f64, f64, f64),
        tick: u64,
    ) -> Option<BlockPos> {
        let max_y = (self.dim.min_y() + self.dim.logical_height() - 1).min(self.dim.max_y());
        for pos in self.poi.sorted_nether_portal_candidates((origin.x, origin.y, origin.z), radius, border_bounds, max_y) {
            let bp = BlockPos::new(pos.0, pos.1, pos.2);
            self.ensure_chunk(ChunkPos::of_block(bp.x, bp.z), tick);
            if super::dimension::portal::is_nether_portal(self.get_block(bp.x, bp.y, bp.z)) {
                return Some(bp);
            }
            self.poi.remove(pos);
        }
        None
    }

    #[inline]
    pub fn import_persistent_tickets(&mut self, saved: &[rine_world::level::ChunkTicketMeta]) { self.tickets.import_persistent(saved); }
    #[inline]
    pub fn export_persistent_tickets(&self) -> Vec<rine_world::level::ChunkTicketMeta> { self.tickets.export_persistent() }
    #[inline]
    pub fn tick_tickets(&mut self) -> bool { self.tickets.tick() }
    pub fn add_portal_ticket(&mut self, pos: ChunkPos) { self.tickets.add_portal_ticket(pos); }
    pub fn add_ender_pearl_ticket(&mut self, pos: ChunkPos) { self.tickets.add_ender_pearl_ticket(pos); }
    pub fn set_dragon_ticket(&mut self, pos: ChunkPos, active: bool) { self.tickets.set_dragon_ticket(pos, active); }
    #[inline]
    pub fn set_simulation_distance(&mut self, sim_dist: i32) { self.simulation_distance = sim_dist.clamp(2, 32); }
    pub fn set_forced_ticket(&mut self, pos: ChunkPos, forced: bool) -> bool { self.tickets.set_chunk_forced(pos, forced) }
    #[inline]
    pub fn full_chunk_status(&mut self, pos: ChunkPos) -> rine_world::FullChunkStatus { self.tickets.full_status(pos) }
    #[inline]
    pub fn is_chunk_block_ticking(&mut self, pos: ChunkPos) -> bool { self.tickets.is_block_ticking(pos) }
    #[inline]
    pub fn is_chunk_entity_ticking(&mut self, pos: ChunkPos) -> bool { self.tickets.is_entity_ticking(pos) }
    #[inline]
    pub fn tick_raids(&mut self, raids_enabled: bool) { self.raids.tick(raids_enabled); }
    pub fn apply_raids_meta(&mut self, meta: &rine_world::raids::RaidsMeta) { self.raids.apply_meta(meta); }
    pub fn snapshot_raids_meta(&self) -> Option<rine_world::raids::RaidsMeta> { self.raids.should_save().then(|| self.raids.to_meta()) }
    pub fn create_or_extend_raid(&mut self, center: (i32, i32, i32), difficulty: u8, omen_level: i32, raids_enabled: bool) -> Option<i32> {
        self.raids.create_or_extend(center, difficulty, omen_level, raids_enabled)
    }
    #[inline]
    pub fn register_end_gateway(&mut self, pos: BlockPos) { self.end_gateways.entry(pos).or_insert(0); }
    #[inline]
    pub fn set_end_gateway_cooldown(&mut self, pos: BlockPos, ticks: i32) { self.end_gateways.insert(pos, ticks); }
    #[inline]
    pub fn is_end_gateway_cooling_down(&self, pos: BlockPos) -> bool { self.end_gateways.get(&pos).copied().unwrap_or(0) > 0 }
    /// Vanilla `TheEndGatewayBlockEntity.portalTick`: zero work when no gateways are loaded; checks
    /// pre-tick `isCoolingDown` BEFORE decrementing so `cooldown == 1` at `age % 2400 == 0` does not re-trigger.
    pub fn tick_end_gateways(&mut self, mut on_beam: impl FnMut(BlockPos)) {
        if self.end_gateways.is_empty() { return; }
        let gw_ty = end_gateway_be_type();
        let chunks = &mut self.chunks;
        self.end_gateways.retain(|&bp, cd| {
            let Some(slot) = chunks.get_mut(&ChunkPos::of_block(bp.x, bp.z)) else { return false };
            let (lx, lz) = ((bp.x & 15) as u8, (bp.z & 15) as u8);
            let Some(be) = slot.chunk.block_entities.iter_mut().find(|e| e.type_id == gw_ty && e.x == lx && e.z == lz && e.y as i32 == bp.y) else { return false };
            let was_cooling = *cd > 0;
            let age = increment_gateway_age(be);
            if was_cooling { *cd -= 1; } else if age % 2400 == 0 { *cd = 40; on_beam(bp); }
            true
        });
    }

    /// Resolves a structure or `#tag` query in this dimension's generator within 100 chunks.
    pub fn locate_structure_2d(&self, pos: [f64; 3], query: &str) -> Option<(i32, i32)> {
        let wanted = rine_worldgen::structure::engine::resolve_structure_query(query);
        if wanted.is_empty() {
            return None;
        }
        self.generator
            .locate_structure(&wanted, (pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32), 100)
            .map(|(_, p)| (p.0, p.2))
    }

    /// Synchronously ensures chunk `pos` is loaded (used for portal destination search/creation
    /// and End platform/podium placement so players never land in unloaded terrain).
    pub fn ensure_chunk(&mut self, pos: ChunkPos, tick: u64) {
        if self.chunks.contains_key(&pos) {
            return;
        }
        self.pending.remove(&pos);
        let in_flight = self.saving.lock().get(&pos).map(|e| e.snap.materialize());
        let (mut chunk, block_ticks, gen_ents, is_new) = match in_flight.or_else(|| self.store.load(pos)) {
            Some(mut c) => {
                if c.status != rine_world::ChunkStatus::Full || c.below_zero_retrogen.is_some() {
                    let gen = &self.generator;
                    c = rine_world::chunk_pyramid::ProtoChunk::from_chunk(c).upgrade_to_full(|p| gen.generate(p));
                }
                c.dirty = false;
                (c, Vec::new(), Vec::new(), false)
            }
            None => {
                let (mut c, ticks, gen_ents) = self.generator.generate_full(pos);
                rine_world::light::light_chunk(&mut c);
                self.store.save(&c);
                c.dirty = false;
                if self.generator.saves_generated() {
                    self.generator.chunk_saved(pos);
                }
                (c, ticks, gen_ents, true)
            }
        };
        let in_flight_ents = self.saving_entities.lock().get(&pos).map(|v| (**v).clone());
        let mut ents = in_flight_ents
            .or_else(|| self.entity_store.load_raw_nbt(pos).map(|t| super::entity_data::decode_entity_chunk_nbt(&t)))
            .unwrap_or_default();
        if !gen_ents.is_empty() { ents.extend(gen_ents); }
        if !ents.is_empty() {
            self.entity_nonempty_on_disk.insert(pos);
            self.entity_loaded.push((pos, ents));
        }
        if is_new {
            self.poi.check_consistency_with_blocks(&chunk);
            self.newly_generated.push(pos);
        }
        if !chunk.light_complete {
            rine_world::light::light_chunk(&mut chunk);
        }
        let scan = super::redstone::load_scan(&chunk);
        self.rs_loaded.extend_from_slice(&scan.rs);
        if !scan.rods.is_empty() {
            self.lightning_rods.insert(pos, scan.rods);
        }
        self.redstone.chunk_loaded(pos.x, pos.z, self.rs_time);
        self.restore_saved_ticks(&mut chunk);
        for (p, block) in block_ticks {
            self.redstone.schedule_at(p, block, self.rs_time + 1, super::redstone::engine::prio::NORMAL);
        }
        if !scan.bubbles.is_empty() {
            let water_block = super::blocks::bubble::water_block_id();
            let due = self.rs_time + super::blocks::bubble::BUBBLE_COLUMN_CHECK_DELAY;
            for p in scan.bubbles {
                self.redstone.schedule_at(p, water_block, due, super::redstone::engine::prio::NORMAL);
            }
        }
        let v = chunk.version;
        let frame = if chunk.light_complete { Some((v, encode_chunk_frame(&chunk))) } else { None };
        self.next_uid += 1;
        let uid = self.next_uid;
        let gw_ty = end_gateway_be_type();
        for be in &chunk.block_entities {
            if be.type_id == gw_ty {
                self.end_gateways.entry(BlockPos::new(pos.x * 16 + be.x as i32, be.y as i32, pos.z * 16 + be.z as i32)).or_insert(0);
            }
        }
        self.chunks.insert(pos, ChunkSlot { chunk: Box::new(chunk), frame, forget_frame: None, viewers: Vec::new(), idle_since: tick, uid });
        self.maybe_queue_cross_light(pos);
        for (dx, dz) in rine_world::light::NB_OFFSETS {
            self.maybe_queue_cross_light(ChunkPos::new(pos.x + dx, pos.z + dz));
        }
    }

    /// Biome registry id at world coordinates `(x, y, z)`, or 0 if chunk not loaded.
    #[inline]
    pub fn biome_at(&self, x: i32, y: i32, z: i32) -> u8 {
        match self.chunks.get(&ChunkPos::new(x >> 4, z >> 4)) {
            Some(s) => s.chunk.biome_at(x & 15, y, z & 15),
            None => 0,
        }
    }

    #[inline]
    pub fn height_motion_blocking(&self, x: i32, z: i32) -> i32 {
        match self.chunks.get(&ChunkPos::new(x >> 4, z >> 4)) {
            Some(s) => s.chunk.motion_blocking[(x & 15) as usize + (z & 15) as usize * 16] as i32 + self.dim.min_y(),
            None => self.dim.min_y(),
        }
    }

    #[inline]
    pub fn can_see_sky(&self, p: BlockPos) -> bool {
        if !self.dim.has_skylight() || p.y < self.dim.min_y() {
            return false;
        }
        if p.y > self.dim.max_y() {
            return true;
        }
        let Some(slot) = self.chunks.get(&ChunkPos::new(p.x >> 4, p.z >> 4)) else { return false };
        let c = &slot.chunk;
        let si = ((p.y - self.dim.min_y()) >> 4) as usize;
        let Some(sec) = c.sections.get(si) else { return false };
        let (lx, ly, lz) = ((p.x & 15) as usize, (p.y & 15) as usize, (p.z & 15) as usize);
        match &sec.sky {
            Some(arr) => {
                let i = rine_world::chunk::idx(lx, ly, lz);
                ((arr[i >> 1] >> ((i & 1) * 4)) & 15) >= 15
            }
            None => {
                let h = c.motion_blocking[lx + lz * 16] as i32 + self.dim.min_y() - 1;
                p.y >= h
            }
        }
    }

    /// Vanilla `Level.isRainingAt(pos)`: true when rain (not snow) falls at `pos`.
    pub fn is_raining_at(&self, p: BlockPos, global_raining: bool) -> bool {
        if !global_raining || !self.dim.has_skylight() || !self.can_see_sky(p) || self.height_motion_blocking(p.x, p.z) > p.y {
            return false;
        }
        let biome = self.biome_at(p.x, p.y, p.z);
        self.generator.has_precipitation(biome) && self.generator.temperature(biome, p.x, p.y, p.z) >= 0.15
    }

    /// Vanilla `ServerLevel.findLightningRod(center)`: closest sky-exposed lightning rod
    /// within 128 blocks (`distSqr <= 16384`), returning `rod_pos.above(1)`.
    pub fn find_lightning_rod(&self, center: BlockPos) -> Option<BlockPos> {
        if self.lightning_rods.is_empty() {
            return None;
        }
        let min_y = self.dim.min_y();
        let mut best: Option<(i64, BlockPos)> = None;
        for rods in self.lightning_rods.values() {
            for &rp in rods {
                let dx = i64::from(rp.x - center.x);
                let dy = i64::from(rp.y - center.y);
                let dz = i64::from(rp.z - center.z);
                let d2 = dx * dx + dy * dy + dz * dz;
                if d2 > 128 * 128 {
                    continue;
                }
                let Some(slot) = self.chunks.get(&ChunkPos::new(rp.x >> 4, rp.z >> 4)) else { continue };
                let ws_y = slot.chunk.world_surface[(rp.x & 15) as usize + (rp.z & 15) as usize * 16] as i32 + min_y;
                if rp.y != ws_y - 1 {
                    continue;
                }
                if best.is_none_or(|(bd, bp)| (d2, rp.x, rp.y, rp.z) < (bd, bp.x, bp.y, bp.z)) {
                    best = Some((d2, rp));
                }
            }
        }
        best.map(|(_, p)| BlockPos::new(p.x, p.y + 1, p.z))
    }

    /// Spawn search over the saved chunks first, the generator for the rest.
    pub fn find_spawn(&self) -> (i32, i32, i32) {
        let store = self.store.clone();
        self.generator.find_spawn_with(move |pos| store.load(pos))
    }

    /// Updates active player anchors `(center_chunk, view_distance)` for this dimension.
    /// Zero allocations when anchors are unchanged; triggers priority re-ordering and
    /// stale cancellation in `GEN_POOL` only when players move or join/leave.
    pub fn update_player_anchors(&mut self, anchors: &[(ChunkPos, i32)]) {
        self.prepared_tick.clear();
        self.anchor_dedup.clear();
        self.anchor_dedup.extend_from_slice(anchors);
        if self.anchor_dedup.len() > 1 {
            self.anchor_dedup.sort_unstable_by_key(|&(c, _)| (c.x, c.z));
            let mut w = 0usize;
            for r in 1..self.anchor_dedup.len() {
                if self.anchor_dedup[r].0 == self.anchor_dedup[w].0 {
                    self.anchor_dedup[w].1 = self.anchor_dedup[w].1.max(self.anchor_dedup[r].1);
                } else {
                    w += 1;
                    self.anchor_dedup[w] = self.anchor_dedup[r];
                }
            }
            self.anchor_dedup.truncate(w + 1);
        }
        if self.anchors.as_slice() == self.anchor_dedup.as_slice() {
            return;
        }
        self.anchors.clear();
        self.anchors.extend_from_slice(&self.anchor_dedup);
        self.gen_queue.update_anchors(&self.anchors);
        self.tickets.update_player_tickets(&self.anchors, self.simulation_distance);
    }

    pub fn update_player_anchors_with_sim(&mut self, anchors: &[(ChunkPos, i32)], sim_dist: i32) {
        self.set_simulation_distance(sim_dist);
        self.update_player_anchors(anchors);
    }

    /// Ask for a chunk to be loaded or generated on the priority `GEN_POOL`.
    /// Explicit requests are never cancelled as stale (used for spawn preload, forceload, tests).
    pub fn request(&mut self, pos: ChunkPos) {
        self.request_inner(pos, false);
    }

    /// Streaming request on `GEN_POOL` that is automatically cancelled if it falls
    /// outside `view + 2` of all active players before generation starts.
    pub fn request_for_stream(&mut self, pos: ChunkPos) {
        self.request_inner(pos, true);
    }

    fn request_inner(&mut self, pos: ChunkPos, cancellable: bool) {
        if self.chunks.contains_key(&pos) || !self.pending.insert(pos) {
            return;
        }
        if !self.gen_queue.push(pos, cancellable) {
            return;
        }
        let gen_queue = self.gen_queue.clone();
        let tx = self.tx.clone();
        let gen = self.generator.clone();
        let store = self.store.clone();
        let saving = self.saving.clone();
        let entity_store = self.entity_store.clone();
        let saving_entities = self.saving_entities.clone();
        let alive = self.alive.clone();
        gen_pool().spawn(move || {
            let mut cancelled = Vec::new();
            while let Some(pos) = gen_queue.pop_next(&alive, &mut cancelled) {
                for cp in cancelled.drain(..) {
                    let _ = tx.send(GenMsg::Cancelled(cp));
                }
                let in_flight = saving.lock().get(&pos).map(|e| e.snap.materialize());
                // `dirty` means "differs from disk": a loaded chunk, one whose queued write is
                // still running, and a freshly generated chunk handed off to `IO_SAVE_POOL` are
                // all clean.
                let (chunk, block_ticks, gen_entities, newly_generated) = match in_flight.or_else(|| store.load(pos)) {
                    Some(mut c) => {
                        if c.status != rine_world::ChunkStatus::Full || c.below_zero_retrogen.is_some() {
                            c = rine_world::chunk_pyramid::ProtoChunk::from_chunk(c).upgrade_to_full(|p| gen.generate(p));
                        }
                        c.dirty = false;
                        (c, Vec::new(), Vec::new(), false)
                    }
                    None => {
                        let (mut c, block_ticks, gen_entities) = gen.generate_full(pos);
                        rine_world::light::light_chunk(&mut c);
                        c.dirty = false;
                        // Hand off persistence asynchronously to `IO_SAVE_POOL` so `GEN_POOL`
                        // never stalls on region locks or disk writes.
                        if alive.load(std::sync::atomic::Ordering::Relaxed) {
                            let snap = Arc::new(PendingChunkSave {
                                chunk: Chunk::clone(&c),
                                containers: super::blockinv::ChunkContainerSnap::default(),
                            });
                            enqueue_chunk_save(
                                snap,
                                gen.saves_generated(),
                                store.clone(),
                                saving.clone(),
                                gen.clone(),
                            );
                        }
                        (c, block_ticks, gen_entities, true)
                    }
                };
                let in_flight_ents = saving_entities.lock().get(&pos).map(|v| (**v).clone());
                let mut entities = in_flight_ents
                    .or_else(|| entity_store.load_raw_nbt(pos).map(|t| super::entity_data::decode_entity_chunk_nbt(&t)))
                    .unwrap_or_default();
                if !gen_entities.is_empty() {
                    entities.extend(gen_entities);
                }
                let scan = super::redstone::load_scan(&chunk);
                let frame = if chunk.light_complete { Some(encode_chunk_frame(&chunk)) } else { None };
                let _ = tx.send(GenMsg::Loaded(Loaded {
                    chunk: Box::new(chunk),
                    frame,
                    rs_scan: scan.rs,
                    rod_scan: scan.rods,
                    bubble_scan: scan.bubbles,
                    block_ticks,
                    entities,
                    newly_generated,
                }));
            }
            for cp in cancelled.drain(..) {
                let _ = tx.send(GenMsg::Cancelled(cp));
            }
        });
    }

    /// Move finished chunks into the map. Returns their positions.
    pub fn collect_loaded(&mut self, tick: u64) -> Vec<ChunkPos> {
        let mut done = Vec::new();
        while let Ok(msg) = self.rx.try_recv() {
            let l = match msg {
                GenMsg::Cancelled(pos) => {
                    self.pending.remove(&pos);
                    continue;
                }
                GenMsg::Loaded(l) => l,
            };
            let pos = l.chunk.pos;
            self.pending.remove(&pos);
            if self.chunks.contains_key(&pos) {
                continue;
            }
            let mut chunk = l.chunk;
            let v = chunk.version;
            self.rs_loaded.extend_from_slice(&l.rs_scan);
            if !l.rod_scan.is_empty() {
                self.lightning_rods.insert(pos, l.rod_scan);
            }
            self.redstone.chunk_loaded(pos.x, pos.z, self.rs_time);
            self.restore_saved_ticks(&mut chunk);
            for (p, block) in l.block_ticks {
                self.redstone.schedule_at(p, block, self.rs_time + 1, super::redstone::engine::prio::NORMAL);
            }
            if !l.bubble_scan.is_empty() {
                let water_block = super::blocks::bubble::water_block_id();
                let due = self.rs_time + super::blocks::bubble::BUBBLE_COLUMN_CHECK_DELAY;
                for p in l.bubble_scan {
                    self.redstone.schedule_at(p, water_block, due, super::redstone::engine::prio::NORMAL);
                }
            }
            if !l.entities.is_empty() {
                self.entity_nonempty_on_disk.insert(pos);
                self.entity_loaded.push((pos, l.entities));
            }
            if l.newly_generated {
                self.poi.check_consistency_with_blocks(&chunk);
                self.newly_generated.push(pos);
            }
            self.next_uid += 1;
            let uid = self.next_uid;
            let frame = l.frame.map(|f| (v, f));
            let gw_ty = end_gateway_be_type();
            for be in &chunk.block_entities {
                if be.type_id == gw_ty {
                    self.end_gateways.entry(BlockPos::new(pos.x * 16 + be.x as i32, be.y as i32, pos.z * 16 + be.z as i32)).or_insert(0);
                }
            }
            self.chunks.insert(pos, ChunkSlot { chunk, frame, forget_frame: None, viewers: Vec::new(), idle_since: tick, uid });
            done.push(pos);
        }
        for &pos in &done {
            self.maybe_queue_cross_light(pos);
            for (dx, dz) in rine_world::light::NB_OFFSETS {
                self.maybe_queue_cross_light(ChunkPos::new(pos.x + dx, pos.z + dz));
            }
        }
        done
    }

    /// Queue a loaded chunk for initial 3x3 cross-chunk lighting once all 8 neighbors are present.
    #[inline]
    fn maybe_queue_cross_light(&mut self, pos: ChunkPos) {
        let Some(slot) = self.chunks.get(&pos) else { return };
        if slot.chunk.light_complete || self.light_jobs.contains(&pos) || self.relight.contains(&pos) {
            return;
        }
        for (dx, dz) in rine_world::light::NB_OFFSETS {
            if !self.chunks.contains_key(&ChunkPos::new(pos.x + dx, pos.z + dz)) {
                return;
            }
        }
        self.relight.insert(pos);
    }

    /// Fast check: true when `pos` is loaded and has complete 3x3 cross-chunk lighting.
    #[inline]
    pub fn is_ready_for_stream(&self, pos: ChunkPos) -> bool {
        self.chunks.get(&pos).is_some_and(|s| s.chunk.light_complete)
    }

    /// Returns true when `pos` is loaded and has complete 3x3 cross-chunk lighting ready to stream.
    /// Otherwise requests `pos` (or missing 8-neighbors of an incomplete chunk) and returns false.
    pub fn prepare_chunk_for_stream(&mut self, pos: ChunkPos) -> bool {
        if !self.prepared_tick.insert(pos) {
            return self.chunks.get(&pos).is_some_and(|s| s.chunk.light_complete);
        }
        let Some(slot) = self.chunks.get(&pos) else {
            if !self.is_pending(&pos) {
                self.request_for_stream(pos);
            }
            return false;
        };
        if slot.chunk.light_complete {
            return true;
        }
        let mut all_nbs = true;
        for (dx, dz) in rine_world::light::NB_OFFSETS {
            let nq = ChunkPos::new(pos.x + dx, pos.z + dz);
            if !self.chunks.contains_key(&nq) {
                all_nbs = false;
                if !self.is_pending(&nq) {
                    self.request_for_stream(nq);
                }
            }
        }
        if all_nbs && !self.light_jobs.contains(&pos) {
            self.relight.insert(pos);
        }
        false
    }

    /// Spawns entities loaded from Anvil entity regions and runs vanilla chunk-gen
    /// passive creature spawning on freshly generated chunks.
    pub fn apply_loaded_entities(
        &mut self,
        ents: &mut super::entity::Entities,
        next_eid: &mut i32,
        ent_meta: &mut AHashMap<i32, super::cmd::EntMeta>,
        spawn_mobs: bool,
        world_seed: i64,
    ) {
        if !self.entity_loaded.is_empty() {
            let batch = std::mem::take(&mut self.entity_loaded);
            super::entity_data::spawn_loaded_entities_in(ents, next_eid, ent_meta, self.dim, batch);
        }
        if !self.newly_generated.is_empty() {
            let gen = std::mem::take(&mut self.newly_generated);
            if spawn_mobs {
                for cp in gen {
                    if let Some(slot) = self.chunks.get(&cp) {
                        super::entity::ai::spawn::spawn_chunk_gen_mobs(&slot.chunk, self.dim, world_seed, ents, next_eid, ent_meta);
                    }
                }
            }
        }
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
        io_save_pool().spawn(move || loop {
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
    #[cfg(test)]
    pub fn pending_count(&self) -> usize {
        self.pending.len()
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
        if y < self.dim.min_y() || y > self.dim.max_y() {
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
        if p.y < self.dim.min_y() || p.y > self.dim.max_y() {
            return 0;
        }
        let cp = ChunkPos::new(p.x >> 4, p.z >> 4);
        let Some(slot) = self.chunks.get_mut(&cp) else { return 0 };
        let old = slot.chunk.set(p.x & 15, p.y, p.z & 15, state);
        if old != state {
            self.poi.on_block_change((p.x, p.y, p.z), old, state);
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
                if super::blocks::sculk::is_listener_state(old) || super::blocks::sculk::is_listener_state(state) {
                    self.sculk_changed.push((p, old, state));
                }
                if super::redstone::data::is_lightning_rod_block(so.block) {
                    if let Some(rods) = self.lightning_rods.get_mut(&cp) {
                        rods.retain(|&q| q != p);
                        if rods.is_empty() {
                            self.lightning_rods.remove(&cp);
                        }
                    }
                }
                if super::redstone::data::is_lightning_rod_block(sn.block) {
                    let rods = self.lightning_rods.entry(cp).or_default();
                    if !rods.contains(&p) {
                        rods.push(p);
                    }
                }
                if !self.brushable.is_empty() {
                    self.brushable.remove(&p);
                }
                if !slot.chunk.block_entities.is_empty() {
                    let (lx, lz) = ((p.x & 15) as u8, (p.z & 15) as u8);
                    let before = slot.chunk.block_entities.len();
                    slot.chunk.block_entities.retain(|e| !(e.x == lx && e.z == lz && e.y as i32 == p.y));
                    if slot.chunk.block_entities.len() != before {
                        slot.chunk.dirty = true;
                        self.be_removed.push(p);
                        if !self.end_gateways.is_empty() { self.end_gateways.remove(&p); }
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
                    if ty == end_gateway_be_type() { self.end_gateways.entry(p).or_insert(0); }
                    slot.chunk.dirty = true;
                    self.be_added.push(p);
                }
            }
            let po = rine_world::light::state_light_props(old);
            let pn = rine_world::light::state_light_props(state);
            if po != pn {
                let use_incremental = self.chunks.get(&cp).is_some_and(|s| s.chunk.light_complete)
                    && !self.relight.contains(&cp)
                    && !self.light_jobs.contains(&cp);
                if use_incremental {
                    self.light_engine.check_block(p.x, p.y, p.z);
                    let touched = self.light_engine.run_light_updates(
                        &mut SlotMapAccess(&mut self.chunks),
                        self.dim.min_y(),
                        self.dim.max_y(),
                        self.dim.has_skylight(),
                    );
                    for tcp in touched {
                        if let Some(s) = self.chunks.get_mut(&tcp) { s.frame = None; }
                        self.inc_light_chunks.insert(tcp);
                    }
                } else {
                    self.relight.insert(cp);
                    let max_reach = if (po & !0x00F0) != (pn & !0x00F0) { 14 } else { (so.light_emit.max(sn.light_emit) as i32).saturating_sub(1) };
                    let (lx, lz) = (p.x & 15, p.z & 15);
                    for (dx, dz) in rine_world::light::NB_OFFSETS {
                        let dist_x = if dx < 0 { lx + 1 } else if dx > 0 { 16 - lx } else { 0 };
                        let dist_z = if dz < 0 { lz + 1 } else if dz > 0 { 16 - lz } else { 0 };
                        if dist_x + dist_z <= max_reach {
                            let ncp = ChunkPos::new(cp.x + dx, cp.z + dz);
                            if self.chunks.contains_key(&ncp) { self.relight.insert(ncp); }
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
        self.pump_light_into(&mut outv);
        outv
    }

    /// Apply completed background lighting jobs and launch queued relight jobs.
    /// Returns `C_LIGHT_UPDATE` frames for chunks that already have viewers.
    pub fn pump_light(&mut self) -> Vec<(Bytes, ChunkPos)> {
        let mut outv = Vec::new();
        self.pump_light_into(&mut outv);
        outv
    }

    fn pump_light_into(&mut self, outv: &mut Vec<(Bytes, ChunkPos)>) {
        // Flush synchronous incremental light updates to chunk viewers immediately.
        if !self.inc_light_chunks.is_empty() {
            let th = out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed);
            for cp in self.inc_light_chunks.drain() {
                let Some(slot) = self.chunks.get(&cp) else { continue };
                if !slot.viewers.is_empty() {
                    if self.light_buf.capacity() == 0 { self.light_buf.reserve(8 * 1024); } else { self.light_buf.clear(); }
                    b_light_update(&mut self.light_buf, &slot.chunk);
                    outv.push((rine_protocol::frame::encode_frame(&self.light_buf, th).0, cp));
                }
            }
        }
        // Cap light job submissions per tick so main-thread snapshot work never spikes MSPT.
        const MAX_LIGHT_JOBS_PER_TICK: usize = 64;
        // Lighting runs on the dedicated `LIGHT_POOL` from a snapshot of each changed
        // chunk, and also pre-encodes the compressed chunk frame off-tick.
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
            let [bl_b, bl_a, sky_b, sky_a] = done.extreme_light;
            slot.chunk.block_light_below = bl_b;
            slot.chunk.block_light_above = bl_a;
            slot.chunk.sky_light_below = sky_b;
            slot.chunk.sky_light_above = sky_a;
            slot.chunk.sky_light_sources = done.sky_light_sources;
            slot.chunk.sky_sources_version = done.sky_sources_version;
            slot.chunk.light_complete = done.complete;
            // light is stored with the chunk; a save between the block change and this
            // result must not leave the old light on disk
            slot.chunk.dirty = true;
            slot.frame = done.frame.map(|f| (done.version, f));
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
            self.relight_scratch.clear();
            let chunks = &self.chunks;
            let light_jobs = &self.light_jobs;
            let anchors = &self.anchors;
            let scratch = &mut self.relight_scratch;
            self.relight.retain(|&cp| {
                if !chunks.contains_key(&cp) {
                    return false;
                }
                if !light_jobs.contains(&cp) {
                    let (d2, _) = anchor_priority(cp, anchors);
                    scratch.push((d2, cp));
                }
                true
            });
            if scratch.len() > MAX_LIGHT_JOBS_PER_TICK {
                scratch.select_nth_unstable_by_key(MAX_LIGHT_JOBS_PER_TICK - 1, |&(d, _)| d);
                scratch.truncate(MAX_LIGHT_JOBS_PER_TICK);
                scratch.sort_unstable_by_key(|&(d, _)| d);
            }
            for i in 0..self.relight_scratch.len() {
                let cp = self.relight_scratch[i].1;
                self.relight.remove(&cp);
                let Some(slot) = self.chunks.get(&cp) else { continue };
                // Shallow CoW clone keeps biomes, heightmaps, fluids and block entities so
                // `encode_chunk_frame(&tmp)` runs accurately off-tick inside `LIGHT_POOL`.
                let mut tmp = Chunk::clone(&slot.chunk);
                let nb_snaps: [Option<Chunk>; 8] = std::array::from_fn(|j| {
                    let (dx, dz) = rine_world::light::NB_OFFSETS[j];
                    self.chunks.get(&ChunkPos::new(cp.x + dx, cp.z + dz)).map(|s| rine_world::light::light_snapshot(&s.chunk))
                });
                let (uid, version) = (slot.uid, slot.chunk.version);
                self.light_jobs.insert(cp);
                let tx = self.light_tx.clone();
                let alive = self.alive.clone();
                light_pool().spawn(move || {
                    if !alive.load(std::sync::atomic::Ordering::Relaxed) {
                        return;
                    }
                    let nb_refs: [Option<&Chunk>; 8] = std::array::from_fn(|j| nb_snaps[j].as_ref());
                    rine_world::light::light_chunk_with_neighbors(&mut tmp, &nb_refs);
                    let complete = tmp.light_complete;
                    let frame = Some(encode_chunk_frame(&tmp));
                    let extreme_light = [tmp.block_light_below, tmp.block_light_above, tmp.sky_light_below, tmp.sky_light_above];
                    let (sky_light_sources, sky_sources_version) = (tmp.sky_light_sources, tmp.sky_sources_version);
                    let sections = tmp.sections.into_iter().map(|s| (s.sky, s.block_light)).collect();
                    let _ = tx.send(LightDone { pos: cp, uid, version, complete, sections, extreme_light, sky_light_sources, sky_sources_version, frame });
                });
            }
        }
    }

    pub fn unload_idle(&mut self, tick: u64, keep: impl Fn(ChunkPos) -> bool) -> Vec<ChunkPos> {
        self.tickets.flush_updates();
        let mut victims = Vec::new();
        for (p, s) in &self.chunks {
            if s.viewers.is_empty()
                && tick.saturating_sub(s.idle_since) > 20 * 30
                && self.tickets.full_status_cached(*p) == rine_world::FullChunkStatus::Inaccessible
                && !keep(*p)
            {
                victims.push(*p);
            }
        }
        let dim = self.dim;
        super::blockinv::mark_dirty_all_in(dim, self);
        for &p in &victims {
            let containers = super::blockinv::snapshot_and_forget_chunk_in(dim, p);
            self.viewer_idx.remove(&p);
            self.lightning_rods.remove(&p);
            if let Some(mut s) = self.chunks.remove(&p) {
                let bt = self.redstone.snapshot_chunk_ticks(p.x, p.z, self.rs_time);
                let ft = self.fluids.snapshot_chunk_ticks(p.x, p.z, self.rs_time);
                self.redstone.clear_chunk_ticks(p.x, p.z);
                self.fluids.clear_chunk_ticks(p.x, p.z);
                self.redstone.chunk_unloaded(p.x, p.z, &mut s.chunk);
                if !bt.is_empty() || !ft.is_empty() {
                    s.chunk.dirty = true;
                }
                s.chunk.block_ticks = bt;
                s.chunk.fluid_ticks = ft;
                if s.chunk.dirty {
                    s.chunk.last_update = tick as i64;
                    self.queue_save(Arc::new(PendingChunkSave { chunk: *s.chunk, containers }));
                }
            }
        }
        victims
    }

    /// Write `chunk` on the dedicated `IO_SAVE_POOL`. `saving` holds the newest snapshot
    /// per position, and an entry exists exactly while one writer for it runs: a newer
    /// snapshot replaces the entry and that writer writes again, so two writes of one
    /// chunk never overlap and the last one always lands.
    fn queue_save(&self, snap: Arc<PendingChunkSave>) {
        enqueue_chunk_save(snap, false, self.store.clone(), self.saving.clone(), self.generator.clone());
    }

    /// Saves the changed chunks, flushes POIs, and writes the decoration frontier on `IO_SAVE_POOL`.
    pub fn save_all(&mut self) {
        self.save_chunks();
        let _ = self.poi.flush_all();
        if self.persisting.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return;
        }
        let gen = self.generator.clone();
        let busy = self.persisting.clone();
        io_save_pool().spawn(move || {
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
        let _ = self.poi.flush_all();
    }

    /// Queue every changed chunk for a background write. The game thread only takes
    /// a snapshot of each (vanilla serializes the chunk on its main thread too and
    /// leaves the disk to its IO worker); `save-all` used to write them all here and
    /// stalled the tick for seconds after a burst of new chunks.
    /// Restores persisted Anvil/region `block_ticks` and `fluid_ticks` (`LevelChunkTicks.unpack`).
    fn restore_saved_ticks(&mut self, chunk: &mut Chunk) {
        if !chunk.block_ticks.is_empty() {
            let blocks = &rine_data::get().blocks;
            for st in chunk.block_ticks.drain(..) {
                if let Some(info) = blocks.block(&st.id) {
                    let due = self.rs_time.saturating_add(st.delay.max(0) as u64);
                    self.redstone.schedule_at(
                        BlockPos::new(st.x, st.y, st.z),
                        info.id as u16,
                        due,
                        st.priority.clamp(-3, 3) as i8,
                    );
                }
            }
        }
        if !chunk.fluid_ticks.is_empty() {
            for st in chunk.fluid_ticks.drain(..) {
                let kind = match st.id.strip_prefix("minecraft:").unwrap_or(&st.id) {
                    "water" | "flowing_water" => super::fluids::Kind::Water,
                    "lava" | "flowing_lava" => super::fluids::Kind::Lava,
                    _ => continue,
                };
                let due = self.rs_time.saturating_add(st.delay.max(0) as u64);
                self.fluids.schedule_at(BlockPos::new(st.x, st.y, st.z), kind, due);
            }
        }
    }

    pub(super) fn save_chunks(&mut self) {
        let dim = self.dim;
        super::blockinv::mark_dirty_all_in(dim, self);
        let mut snaps = Vec::new();
        let last_update = self.rs_time as i64;
        for (&cp, s) in self.chunks.iter_mut() {
            let bt = self.redstone.snapshot_chunk_ticks(cp.x, cp.z, self.rs_time);
            let ft = self.fluids.snapshot_chunk_ticks(cp.x, cp.z, self.rs_time);
            if s.chunk.dirty || !bt.is_empty() || !ft.is_empty() {
                s.chunk.dirty = false;
                s.chunk.last_update = last_update;
                let containers = super::blockinv::snapshot_chunk_in(dim, cp);
                let mut snap_chunk = Chunk::clone(&s.chunk);
                snap_chunk.block_ticks = bt;
                snap_chunk.fluid_ticks = ft;
                snaps.push(Arc::new(PendingChunkSave { chunk: snap_chunk, containers }));
            }
        }
        for c in snaps { self.queue_save(c); }
    }

    /// Vanilla `ServerChunkCache.tickSpawningChunk`: increments `chunk.inhabited_time`
    /// and updates `chunk.last_update` once per tick for loaded chunks within spawning
    /// distance (radius 8 chunks) of any non-spectator player in this dimension.
    pub fn tick_inhabited_time(&mut self, player_chunks: &[ChunkPos], game_time: i64) {
        if player_chunks.is_empty() || self.chunks.is_empty() {
            return;
        }
        for slot in self.chunks.values_mut() {
            let cp = slot.chunk.pos;
            if player_chunks.iter().any(|pc| {
                let dx = cp.x - pc.x;
                let dz = cp.z - pc.z;
                dx * dx + dz * dz <= 64
            }) {
                slot.chunk.inhabited_time = slot.chunk.inhabited_time.saturating_add(1);
                slot.chunk.last_update = game_time;
            }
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

pub use rine_world::chunk::spiral_offsets;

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

fn end_gateway_be_type() -> u32 {
    static ID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *ID.get_or_init(|| rine_data::get().registries.find("minecraft:block_entity_type").and_then(|r| r.id("minecraft:end_gateway")).unwrap_or(u32::MAX))
}

fn increment_gateway_age(be: &mut rine_world::chunk::BlockEntity) -> i64 {
    use rine_protocol::nbt::Tag;
    let age = match be.nbt.as_ref().and_then(|t| t.get("Age")) { Some(Tag::Long(v)) => v.saturating_add(1), _ => 1 };
    if let Some(Tag::Compound(entries)) = be.nbt.as_mut() {
        if let Some((_, v)) = entries.iter_mut().find(|(k, _)| k == "Age") { *v = Tag::Long(age); } else { entries.push(("Age".to_string(), Tag::Long(age))); }
    } else {
        be.nbt = Some(Tag::compound().with("Age", Tag::Long(age)));
    }
    age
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
    use rine_world::MIN_Y;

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
            // generated chunks are handed off to IO_SAVE_POOL and come back clean
            assert!(!w.chunks[&a].chunk.dirty && !w.chunks[&b].chunk.dirty);
            while !w.saving.lock().is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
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
            w.queue_save(Arc::new(PendingChunkSave {
                chunk: c,
                containers: crate::game::blockinv::ChunkContainerSnap::default(),
            }));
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
                super::super::entity::Kind::Item { stack: crate::stack::Stack::new(diamond_id, 3), pickup_delay: 5, health: 5 },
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
            w2.apply_loaded_entities(&mut ents2, &mut next_eid2, &mut meta, false, 7);
            assert_eq!(ents2.list.len(), 4);

            let z2 = ents2.list.iter().find(|e| e.uuid == z_uuid).expect("zombie restored");
            assert!(matches!(&z2.kind, super::super::entity::Kind::Mob(m) if (m.health - 11.5).abs() < 1e-4 && m.is_baby && m.persistence_required));
            assert!(ents2.list.iter().any(|e| matches!(&e.kind, super::super::entity::Kind::Item { stack, pickup_delay: 5, .. } if stack.item == diamond_id && stack.count == 3)));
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
        w3.apply_loaded_entities(&mut ents3, &mut next_eid3, &mut meta3, false, 7);
        assert!(ents3.list.is_empty(), "cleared entity chunk should reload empty");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn initial_3x3_load_propagates_cave_skylight_and_persists_complete_flag() {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-cave-light-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dir_s = dir.to_string_lossy().into_owned();
        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        let slab_top = rine_data::get().blocks.parse_state("minecraft:oak_slab[type=top]").unwrap();

        // Seed 3x3 chunks on disk with single-chunk lighting (`light_complete = false`):
        // (0, 0) has a solid cave roof at y=80 (dark cave underneath); (1, 0) is open sky to y=0.
        let store = RegionStore::open(&dir_s);
        for dz in -1..=1 {
            for dx in -1..=1 {
                let mut c = Chunk::new(ChunkPos::new(dx, dz));
                if !(dx == 1 && dz == 0) {
                    for x in 0..16 {
                        for z in 0..16 {
                            c.set(x, 80, z, stone);
                        }
                    }
                }
                rine_world::light::light_chunk(&mut c);
                assert!(!c.light_complete);
                store.save(&c);
            }
        }
        store.flush();

        let sky_at = |c: &Chunk, x: usize, y: i32, z: usize| -> u8 {
            let sy = ((y - MIN_Y) >> 4) as usize;
            let ly = ((y - MIN_Y) & 15) as usize;
            c.sections[sy].sky.as_ref().map_or(0, |a| {
                let idx = (ly << 8) | (z << 4) | x;
                let b = a[idx >> 1];
                if idx & 1 == 0 { b & 15 } else { b >> 4 }
            })
        };

        let center = ChunkPos::new(0, 0);
        {
            let mut w = World::new(1, &dir_s, false);
            for dz in -1..=1 {
                for dx in -1..=1 {
                    load(&mut w, ChunkPos::new(dx, dz));
                }
            }
            // Wait for automatic 3x3 cross-chunk relight queued by `collect_loaded`.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let _ = w.pump_light();
                if w.chunks[&center].chunk.light_complete && w.light_jobs.is_empty() && w.relight.is_empty() {
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "3x3 initial relight timed out");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            let c00 = &w.chunks[&center].chunk;
            assert!(c00.light_complete);
            // Smooth skylight gradient across the chunk border into the cave under y=80.
            assert_eq!(sky_at(c00, 15, 79, 8), 14);
            assert_eq!(sky_at(c00, 14, 79, 8), 13);
            assert_eq!(sky_at(c00, 2, 79, 8), 1);
            assert_eq!(sky_at(c00, 1, 79, 8), 0);

            w.save_all_blocking();
        }

        // Reloading (0, 0) alone in a fresh World restores `light_complete = true` and streams immediately.
        {
            let mut w2 = World::new(1, &dir_s, false);
            load(&mut w2, center);
            assert!(w2.chunks[&center].chunk.light_complete);
            assert!(w2.prepare_chunk_for_stream(center));
            assert_eq!(sky_at(&w2.chunks[&center].chunk, 15, 79, 8), 14);

            // Placing a top slab triggers lighting update (shape occlusion change even though `light_block == 0`).
            w2.set_block(BlockPos::new(8, 90, 8), slab_top);
            assert!(w2.relight.contains(&center) || w2.inc_light_chunks.contains(&center), "top slab must trigger light update via state_light_props");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gen_queue_prioritizes_closest_and_cancels_stale() {
        let q = GenQueue::default();
        let alive = std::sync::atomic::AtomicBool::new(true);
        let mut cancelled = Vec::new();
        let (p_far, p_mid, p_near) = (ChunkPos::new(50, 50), ChunkPos::new(3, 0), ChunkPos::new(0, 1));
        q.push(p_far, true); q.push(p_mid, true); q.push(p_near, true);
        assert_eq!(q.pop_next(&alive, &mut cancelled), Some(p_far));
        assert_eq!(q.pop_next(&alive, &mut cancelled), Some(p_mid));
        assert_eq!(q.pop_next(&alive, &mut cancelled), Some(p_near));
        assert!(cancelled.is_empty());
        q.update_anchors(&[(ChunkPos::new(0, 0), 4)]);
        q.push(ChunkPos::new(20, 20), true);
        q.push(ChunkPos::new(30, 30), false);
        q.push(ChunkPos::new(4, 4), true);
        q.push(ChunkPos::new(1, 0), true);
        q.push(ChunkPos::new(6, 0), true);
        assert_eq!(q.pop_next(&alive, &mut cancelled), Some(ChunkPos::new(1, 0)));
        assert_eq!(q.pop_next(&alive, &mut cancelled), Some(ChunkPos::new(4, 4)));
        assert_eq!(q.pop_next(&alive, &mut cancelled), Some(ChunkPos::new(6, 0)));
        assert_eq!(q.pop_next(&alive, &mut cancelled), Some(ChunkPos::new(30, 30)));
        assert_eq!(q.pop_next(&alive, &mut cancelled), None);
        assert_eq!(cancelled, vec![ChunkPos::new(20, 20)]);
    }
}
