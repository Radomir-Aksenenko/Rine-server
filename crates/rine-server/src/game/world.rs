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
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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

    fn pop_next(
        &self,
        alive: &std::sync::atomic::AtomicBool,
        cancelled: &mut Vec<ChunkPos>,
    ) -> Option<ChunkPos> {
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

    fn pop_next_guarded(
        &self,
        alive: &std::sync::atomic::AtomicBool,
        cancelled: &mut Vec<ChunkPos>,
        guard: &mut GenQueueGuard,
    ) -> Option<ChunkPos> {
        let res = self.pop_next(alive, cancelled);
        guard.armed = res.is_some();
        res
    }

    fn finish_worker(&self) {
        let mut g = self.state.lock();
        g.active_workers = g.active_workers.saturating_sub(1);
    }

    fn drain_cancellable(&self, pending: &mut AHashSet<ChunkPos>) {
        let mut g = self.state.lock();
        if g.heap.is_empty() {
            return;
        }
        let mut scratch = std::mem::take(&mut g.scratch);
        scratch.clear();
        while let Some(Reverse((_, seq, x, z, cancellable))) = g.heap.pop() {
            let pos = ChunkPos::new(x, z);
            if cancellable {
                pending.remove(&pos);
            } else {
                scratch.push((seq, pos, false));
            }
        }
        for &(seq, pos, cancellable) in &scratch {
            let (d2, _) = anchor_priority(pos, &g.anchors);
            g.heap.push(Reverse((d2, seq, pos.x, pos.z, cancellable)));
        }
        g.scratch = scratch;
    }
}

struct WorkerGuard(Arc<AtomicUsize>);

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

struct GenQueueGuard {
    queue: Arc<GenQueue>,
    armed: bool,
}

impl GenQueueGuard {
    fn new(queue: Arc<GenQueue>) -> Self {
        Self { queue, armed: true }
    }
}

impl Drop for GenQueueGuard {
    fn drop(&mut self) {
        if self.armed {
            self.queue.finish_worker();
        }
    }
}

fn wait_until(timeout: std::time::Duration, mut pred: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while !pred() {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    true
}

pub struct World {
    dim: DimensionId,
    min_y: i32,
    height: i32,
    logical_height: i32,
    has_skylight: bool,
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
    /// Number of in-flight asynchronous POI save batches running on `IO_SAVE_POOL`.
    poi_saving: Arc<std::sync::atomic::AtomicUsize>,
    /// Vanilla 26.3 `TicketStorage` + `DistanceManager` (`FULL` / `BLOCK_TICKING` / `ENTITY_TICKING`).
    tickets: rine_world::DistanceManager,
    simulation_distance: i32,
    /// Vanilla `ServerLevel.emptyTime`: ticks elapsed with no `FLAG_KEEP_DIMENSION_ACTIVE` ticket;
    /// once `>= 300`, entity/BE/dragon ticking pauses for this dimension.
    pub empty_time: u32,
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
    alive: Arc<AtomicBool>,
    active_workers: Arc<AtomicUsize>,
    inhabited_scratch: AHashSet<ChunkPos>,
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
            .num_threads(4)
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
    alive: Arc<AtomicBool>,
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
        if !alive.load(Ordering::Relaxed) {
            saving.lock().remove(&pos);
            return;
        }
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
        Self::new_overworld_with_overlay(seed, dir, vanilla_vegetation, level_type, generator_settings, options, None)
    }

    /// Creates the Overworld with optional datapack `WorldgenOverlay`.
    pub fn new_overworld_with_overlay(
        seed: i64, dir: &str, vanilla_vegetation: bool, level_type: &str, generator_settings: &str,
        options: rine_world::gen::presets::WorldOptions,
        overlay: Option<Arc<rine_worldgen::datapack::WorldgenOverlay>>,
    ) -> Self {
        let lt = level_type.trim().to_ascii_lowercase();
        let short = lt.strip_prefix("minecraft:").unwrap_or(&lt);
        let generator = match short {
            "flat" => Generator::flat_with_overlay(
                seed,
                DimensionId::Overworld,
                rine_world::gen::presets::FlatLevelGeneratorSettings::from_server_settings(generator_settings),
                options,
                Some(dir),
                overlay,
            ),
            "debug_all_block_states" | "debug" => Generator::debug(),
            _ => match rine_worldgen::WorldPreset::from_level_type(short) {
                Some(preset) if preset != rine_worldgen::WorldPreset::Normal => {
                    let fixed = (preset == rine_worldgen::WorldPreset::SingleBiomeSurface)
                        .then(|| rine_world::gen::presets::parse_single_biome(generator_settings))
                        .flatten();
                    Generator::for_overworld_preset_with_overlay(seed, vanilla_vegetation, Some(dir), preset, fixed.as_deref(), options, overlay)
                }
                _ => Generator::for_dim_with_overlay(seed, vanilla_vegetation, Some(dir), DimensionId::Overworld, options, overlay),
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
        Self::new_dim_with_overlay(seed, dir, vanilla_vegetation, dim, options, None)
    }

    pub fn new_dim_with_overlay(
        seed: i64, dir: &str, vanilla_vegetation: bool, dim: DimensionId,
        options: rine_world::gen::presets::WorldOptions,
        overlay: Option<Arc<rine_worldgen::datapack::WorldgenOverlay>>,
    ) -> Self {
        Self::with_generator(Generator::for_dim_with_overlay(seed, vanilla_vegetation, Some(dir), dim, options, overlay), dir, dim)
    }

    /// Creates a live `World` for an arbitrary custom datapack dimension (`data/<ns>/dimension/<path>.json`).
    pub fn new_custom(
        seed: i64,
        dir: &str,
        vanilla_vegetation: bool,
        stem: &rine_world::dim::LevelStem,
        dim_type: &rine_world::dim::DimensionTypeDef,
        options: rine_world::gen::presets::WorldOptions,
        overlay: Option<Arc<rine_worldgen::datapack::WorldgenOverlay>>,
    ) -> Self {
        let subpath = stem.storage_subpath();
        let sky_dim = if dim_type.has_skylight { DimensionId::Overworld } else { DimensionId::Nether };
        let generator = Generator::for_custom_dimension(seed, stem, dim_type, vanilla_vegetation, Some(dir), options, overlay);
        let mut w = Self::with_generator(generator, dir, sky_dim);
        w.min_y = dim_type.min_y;
        w.height = dim_type.height;
        w.logical_height = dim_type.logical_height;
        w.has_skylight = dim_type.has_skylight;
        w.store = Arc::new(RegionStore::open_subpath_with_dim_bounds(dir, &subpath, sky_dim, dim_type.min_y, dim_type.height));
        w.entity_store = Arc::new(rine_world::anvil::AnvilStore::open_subpath(dir, &subpath, "entities"));
        w.poi = rine_world::PoiManager::open_subpath_with_bounds(dir, &subpath, dim_type.min_y, dim_type.height);
        w
    }

    fn with_generator(generator: Generator, dir: &str, dim: DimensionId) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (light_tx, light_rx) = crossbeam_channel::unbounded();
        let init_cap = if dim == DimensionId::Overworld { 16384 } else { 256 };
        Self {
            dim, min_y: dim.min_y(), height: dim.height(), logical_height: dim.logical_height(), has_skylight: dim.has_skylight(), chunks: AHashMap::with_capacity(init_cap), viewer_idx: AHashMap::new(), pending: AHashSet::new(),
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
            poi_saving: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            tickets: rine_world::DistanceManager::new(), simulation_distance: 10, empty_time: 0,
            raids: rine_world::saved::RaidsStore::default(), end_gateways: AHashMap::new(),
            light_engine: rine_world::light_engine::LevelLightEngine::new(), inc_light_chunks: AHashSet::new(),
            relight: AHashSet::new(), relight_scratch: Vec::new(), light_jobs: AHashSet::new(),
            light_tx, light_rx, light_buf: BytesMut::new(),
            alive: Arc::new(AtomicBool::new(true)),
            active_workers: Arc::new(AtomicUsize::new(0)),
            inhabited_scratch: AHashSet::new(),
            next_uid: 0,
        }
    }

    #[inline]
    pub fn min_y(&self) -> i32 { self.min_y }
    #[inline]
    pub fn height(&self) -> i32 { self.height }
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
        let max_y = (self.min_y + self.logical_height - 1).min(self.min_y + self.height - 1);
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
    /// Advances timed tickets, flushes propagated chunk levels, and updates `ServerLevel.emptyTime`.
    pub fn tick_tickets_and_activity(&mut self, runs: bool) {
        self.tickets.tick();
        self.tickets.flush_updates();
        if self.tickets.should_keep_dimension_active() {
            self.empty_time = 0;
        } else if runs && self.tickets.ever_had_tickets() {
            self.empty_time = self.empty_time.saturating_add(1);
        }
    }
    #[inline]
    pub fn flush_tickets(&mut self) { self.tickets.flush_updates(); }
    #[inline]
    pub fn is_dimension_idle_frozen(&self) -> bool { self.tickets.ever_had_tickets() && self.empty_time >= 300 }
    #[inline]
    pub fn ticket_revision(&self) -> u64 { self.tickets.revision() }
    #[inline]
    pub fn is_chunk_block_ticking_cached(&self, pos: ChunkPos) -> bool {
        if !self.chunks.contains_key(&pos) { return false; }
        if !self.tickets.ever_had_tickets() { return true; }
        self.tickets.is_block_ticking_cached(pos)
    }
    #[inline]
    pub fn is_chunk_entity_ticking_cached(&self, pos: ChunkPos) -> bool {
        self.chunks.contains_key(&pos) && self.tickets.is_entity_ticking_cached(pos)
    }
    #[inline]
    pub fn add_portal_ticket(&mut self, pos: ChunkPos) { self.tickets.add_portal_ticket(pos); }
    pub fn add_ender_pearl_ticket(&mut self, pos: ChunkPos) { self.tickets.add_ender_pearl_ticket(pos); }
    pub fn set_dragon_ticket(&mut self, pos: ChunkPos, active: bool) { self.tickets.set_dragon_ticket(pos, active); }
    #[inline]
    pub fn set_simulation_distance(&mut self, sim_dist: i32) { self.simulation_distance = sim_dist.clamp(2, 32); }
    /// Configures `region-file-compression`, `sync-chunk-writes`, and `max-chained-neighbor-updates` for this world.
    pub fn apply_server_io_config(
        &mut self,
        compression: rine_world::anvil::RegionCompression,
        sync_chunk_writes: bool,
        max_chained_neighbor_updates: i32,
    ) {
        self.store.set_io_options(compression, sync_chunk_writes);
        self.entity_store.set_io_options(compression, sync_chunk_writes);
        self.redstone.max_chained = max_chained_neighbor_updates;
    }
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
        if self.end_gateways.is_empty() || self.is_dimension_idle_frozen() { return; }
        let gw_ty = end_gateway_be_type();
        let ever_tickets = self.tickets.ever_had_tickets();
        let tickets = &self.tickets;
        let chunks = &mut self.chunks;
        self.end_gateways.retain(|&bp, cd| {
            let cp = ChunkPos::of_block(bp.x, bp.z);
            let Some(slot) = chunks.get_mut(&cp) else { return false };
            if ever_tickets && !tickets.is_block_ticking_cached(cp) { return true; }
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
                if c.blending_data.is_some() {
                    self.generator.register_chunk_for_blending(&c);
                }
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
        self.schedule_generated_ticks(block_ticks);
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
            Some(s) => s.chunk.motion_blocking[(x & 15) as usize + (z & 15) as usize * 16] as i32 + self.min_y,
            None => self.min_y,
        }
    }

    #[inline]
    pub fn can_see_sky(&self, p: BlockPos) -> bool {
        if !self.has_skylight || p.y < self.min_y {
            return false;
        }
        if p.y >= self.min_y + self.height {
            return true;
        }
        let Some(slot) = self.chunks.get(&ChunkPos::new(p.x >> 4, p.z >> 4)) else { return false };
        let c = &slot.chunk;
        let si = ((p.y - self.min_y) >> 4) as usize;
        let Some(sec) = c.sections.get(si) else { return false };
        let (lx, ly, lz) = ((p.x & 15) as usize, (p.y & 15) as usize, (p.z & 15) as usize);
        match &sec.sky {
            Some(arr) => {
                let i = rine_world::chunk::idx(lx, ly, lz);
                ((arr[i >> 1] >> ((i & 1) * 4)) & 15) >= 15
            }
            None => {
                if c.light_complete {
                    false
                } else {
                    let h = c.motion_blocking[lx + lz * 16] as i32 + self.min_y;
                    p.y >= h
                }
            }
        }
    }

    /// Vanilla `Level.isRainingAt(pos)`: true when rain (not snow) falls at `pos`.
    pub fn is_raining_at(&self, p: BlockPos, global_raining: bool) -> bool {
        if !global_raining || !self.has_skylight || !self.can_see_sky(p) || self.height_motion_blocking(p.x, p.z) > p.y {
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
        let min_y = self.min_y;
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

    /// Routes ticks scheduled during worldgen (`SpringFeature`, `NetherFortress`, `SimpleBlock`)
    /// to either the fluid scheduler (delay 0, vanilla `SpringFeature.java`) or the block scheduler.
    fn schedule_generated_ticks(&mut self, ticks: Vec<(BlockPos, u16)>) {
        for (p, block) in ticks {
            if let Some(kind) = super::fluids::fluid_kind_of_block(block) {
                self.fluids.schedule_at(p, kind, self.rs_time);
            } else {
                self.redstone.schedule_at(p, block, self.rs_time + 1, super::redstone::engine::prio::NORMAL);
            }
        }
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
        let active_workers = self.active_workers.clone();
        active_workers.fetch_add(1, Ordering::AcqRel);
        gen_pool().spawn(move || {
            let _worker_guard = WorkerGuard(active_workers);
            let mut gen_queue_guard = GenQueueGuard::new(gen_queue.clone());
            let mut cancelled = Vec::new();
            while let Some(pos) = gen_queue.pop_next_guarded(&alive, &mut cancelled, &mut gen_queue_guard) {
                for cp in cancelled.drain(..) {
                    let _ = tx.send(GenMsg::Cancelled(cp));
                }
                let in_flight = saving.lock().get(&pos).map(|e| e.snap.materialize());
                // `dirty` means "differs from disk": a loaded chunk, one whose queued write is
                // still running, and a freshly generated chunk handed off to `IO_SAVE_POOL` are
                // all clean.
                let (chunk, block_ticks, gen_entities, newly_generated) = match in_flight.or_else(|| store.load(pos)) {
                    Some(mut c) => {
                        if c.blending_data.is_some() {
                            gen.register_chunk_for_blending(&c);
                        }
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
                                alive.clone(),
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
            self.schedule_generated_ticks(l.block_ticks);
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
        let alive = self.alive.clone();
        io_save_pool().spawn(move || loop {
            if !alive.load(Ordering::Relaxed) {
                saving.lock().remove(&pos);
                return;
            }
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
        if y < self.min_y || y >= self.min_y + self.height {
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
        if p.y < self.min_y || p.y >= self.min_y + self.height {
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
                        self.min_y,
                        self.min_y + self.height - 1,
                        self.has_skylight,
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

    fn drain_light_results(&mut self, mut outv: Option<&mut Vec<(Bytes, ChunkPos)>>) {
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
            if let Some(outv) = outv.as_deref_mut() {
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
        }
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
        self.drain_light_results(Some(outv));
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
                let active_workers = self.active_workers.clone();
                active_workers.fetch_add(1, Ordering::AcqRel);
                light_pool().spawn(move || {
                    let _worker_guard = WorkerGuard(active_workers);
                    if !alive.load(Ordering::Relaxed) {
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
        enqueue_chunk_save(snap, false, self.store.clone(), self.saving.clone(), self.generator.clone(), self.alive.clone());
    }

    /// Saves the changed chunks, snapshots dirty POIs, and writes the decoration frontier on `IO_SAVE_POOL`.
    pub fn save_all(&mut self) {
        self.save_chunks();
        if let Some(poi_batch) = self.poi.take_dirty_snapshot() {
            let in_flight = self.poi_saving.clone();
            in_flight.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            io_save_pool().spawn(move || {
                let _ = poi_batch.write_all();
                in_flight.fetch_sub(1, std::sync::atomic::Ordering::Release);
            });
        }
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
        const WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
        self.gen_queue.drain_cancellable(&mut self.pending);
        wait_until(WAIT_TIMEOUT, || self.active_workers.load(Ordering::Acquire) == 0);
        // Drain completed light jobs before snapshotting dirty chunks so fresh light reaches disk.
        self.drain_light_results(None);
        self.save_chunks();
        let saving = self.saving.clone();
        wait_until(WAIT_TIMEOUT, || saving.lock().is_empty());
        wait_until(WAIT_TIMEOUT, || !self.persisting.load(Ordering::Acquire));
        self.generator.persist();
        wait_until(WAIT_TIMEOUT, || !self.persisting.load(Ordering::Acquire));
        let saving_ents = self.saving_entities.clone();
        wait_until(WAIT_TIMEOUT, || saving_ents.lock().is_empty());
        wait_until(WAIT_TIMEOUT, || self.poi_saving.load(Ordering::Acquire) == 0);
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
        let disjoint = player_chunks.len() == 1
            || (player_chunks.len() <= 16
                && player_chunks.iter().enumerate().all(|(i, a)| {
                    player_chunks[i + 1..]
                        .iter()
                        .all(|b| (a.x - b.x).abs() > 16 || (a.z - b.z).abs() > 16)
                }));
        if disjoint {
            for &pc in player_chunks {
                for dz in -8..=8 {
                    let dz2 = dz * dz;
                    for dx in -8..=8 {
                        if dx * dx + dz2 <= 64 {
                            if let Some(slot) = self.chunks.get_mut(&ChunkPos::new(pc.x + dx, pc.z + dz)) {
                                slot.chunk.inhabited_time = slot.chunk.inhabited_time.saturating_add(1);
                                slot.chunk.last_update = game_time;
                                slot.chunk.dirty = true;
                            }
                        }
                    }
                }
            }
            return;
        }
        self.inhabited_scratch.clear();
        for &pc in player_chunks {
            for dz in -8..=8 {
                let dz2 = dz * dz;
                for dx in -8..=8 {
                    if dx * dx + dz2 <= 64 {
                        self.inhabited_scratch.insert(ChunkPos::new(pc.x + dx, pc.z + dz));
                    }
                }
            }
        }
        for cp in &self.inhabited_scratch {
            if let Some(slot) = self.chunks.get_mut(cp) {
                slot.chunk.inhabited_time = slot.chunk.inhabited_time.saturating_add(1);
                slot.chunk.last_update = game_time;
                slot.chunk.dirty = true;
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

    pub fn clear_custom_settle_queues(&mut self) {
        self.rs_events.clear();
        self.touched.clear();
        self.fluid_touched.clear();
        self.wake.clear();
        self.be_removed.clear();
        self.be_added.clear();
        self.sculk_changed.clear();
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
#[path = "world_tests.rs"]
mod tests;
