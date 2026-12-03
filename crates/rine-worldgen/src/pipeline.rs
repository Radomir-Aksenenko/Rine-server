//! Thread-safe chunk pipeline for the server: carved proto chunks (`Overworld::generate_carved` with their
//! worldgen heightmaps) and decorated final chunks.
//!
//! Decoration runs once per chunk, as in vanilla's FEATURES step: a chunk is decorated when the 3x3 protos
//! around it exist, its writes land in those nine chunks, and a chunk is final once all nine chunks around
//! it have been decorated. So a final chunk costs one decoration plus its proto, not the 25 decorations a
//! request-independent 5x5 window needs.
//!
//! The cost is the one vanilla pays too: the result at chunk borders depends on the order chunks are
//! requested in, and the partial frontier (chunks that neighbours decorated into but that are not final yet)
//! cannot be rebuilt from the seed. It lives in memory, spills to a `SlotStore` under memory pressure and is
//! written there by `persist`, which the server calls with every world save. A final chunk is handed over
//! once and the server must save it; asking for it again after it left the `finals` cache rebuilds it from
//! its proto without the features its neighbours wrote (see `full_chunk`). A handed-over chunk leaves a
//! final marker (in memory and, at `persist`, in the store) so its decoration never runs a second time.

pub mod slot_codec;

use std::collections::VecDeque;
use std::sync::{Arc, OnceLock};

use ahash::{AHashMap, AHashSet};
use parking_lot::{Condvar, Mutex, MutexGuard};

use crate::feature::allow::generation;
use crate::feature::heightmap::WgHeights;
use crate::feature::region::{ChunkBlockEntities, GeneratedEntity, Pos, WindowBlockEntities, WindowEntities};
pub use crate::feature::block_entity::{BlockEntity, BlockEntityData};
use crate::feature::Decorator;
use crate::overworld::{ChunkBlocks, Overworld};
use crate::structure::engine::StructureEngine;

/// Final chunks kept in memory after hand-over (a re-request inside this window is served from here).
pub const FINAL_CAPACITY: usize = 1024;
/// Partial chunks kept in memory before the oldest unpinned ones spill to the store.
pub const SLOT_CAPACITY: usize = 4096;
/// Final markers kept in memory once they are in the store; older ones are read back from the store.
pub const FINAL_MARKERS: usize = 1 << 16;
const HEIGHT_VALUES: usize = 256 * crate::feature::heightmap::FINAL.len();

/// A carved proto chunk and its worldgen heights (computed once, on the terrain-end blocks).
pub struct Proto {
    pub chunk: ChunkBlocks,
    pub wg: WgHeights,
    #[cfg(test)]
    heights: Vec<i32>,
}

struct RawProto {
    chunk: ChunkBlocks,
    biome_mask: [u128; 2],
    wg: Arc<[i32; 512]>,
    max_ocean_floor_wg: i32,
    heights: Box<[i32; 1024]>,
}

/// A decorated chunk. `blocks.palette` is the decorator's output palette.
pub struct FullChunk {
    pub cx: i32,
    pub cz: i32,
    pub blocks: ChunkBlocks,
    pub block_ticks: Vec<(Pos, u16)>,
    pub block_entities: Vec<BlockEntity>,
    /// Entities spawned during structure generation: `((x, y, z), binary NBT compound)`.
    pub entities: Vec<GeneratedEntity>,
}

/// Sentinel `BlockEntity::type_id` used to carry `Slot.entities` inside `SavedSlot.block_entities`
/// without breaking external `SavedSlot` struct literals or binary `slot_codec` records.
const SAVED_ENTITY_SENTINEL: &str = "rine:saved_structure_entity";

fn encode_saved_entity(entity: &GeneratedEntity) -> BlockEntity {
    let ((x, y, z), nbt) = entity;
    let mut raw = Vec::with_capacity(24 + nbt.len());
    raw.extend_from_slice(&x.to_le_bytes());
    raw.extend_from_slice(&y.to_le_bytes());
    raw.extend_from_slice(&z.to_le_bytes());
    raw.extend_from_slice(nbt);
    BlockEntity {
        pos: (x.floor() as i32, y.floor() as i32, z.floor() as i32),
        type_id: SAVED_ENTITY_SENTINEL.to_owned(),
        data: BlockEntityData::RawNbt(raw),
    }
}

fn decode_saved_entity(be: &BlockEntity) -> Option<GeneratedEntity> {
    if be.type_id != SAVED_ENTITY_SENTINEL {
        return None;
    }
    let BlockEntityData::RawNbt(raw) = &be.data else { return None };
    if raw.len() < 24 {
        return None;
    }
    let x = f64::from_le_bytes(raw[0..8].try_into().ok()?);
    let y = f64::from_le_bytes(raw[8..16].try_into().ok()?);
    let z = f64::from_le_bytes(raw[16..24].try_into().ok()?);
    Some(((x, y, z), raw[24..].to_vec()))
}

fn compute_flat_heights(
    layers: &[Option<u16>],
    tags: &crate::feature::region::Tags,
    min_y: i32,
    height: i32,
) -> [i32; 6] {
    use crate::feature::heightmap::Kind;
    let kinds = [
        Kind::WorldSurfaceWg,
        Kind::OceanFloorWg,
        Kind::WorldSurface,
        Kind::OceanFloor,
        Kind::MotionBlocking,
        Kind::MotionBlockingNoLeaves,
    ];
    let mut out = [min_y; 6];
    let limit = layers.len().min(height.max(0) as usize);
    for (idx, kind) in kinds.iter().enumerate() {
        for rel in (0..limit).rev() {
            if let Some(st) = layers[rel] {
                if tags.is_opaque(st, *kind) {
                    out[idx] = min_y + rel as i32 + 1;
                    break;
                }
            }
        }
    }
    out
}

/// A partial chunk as written to a `SlotStore`. Block and tick states index `palette`, biomes index
/// `biome_palette`; both are name lists so a record survives palette changes between builds.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedSlot {
    /// The chunk was handed over as final: only this flag is meaningful, the vectors are empty.
    pub final_chunk: bool,
    pub decorated: bool,
    pub palette: Vec<String>,
    pub blocks: Vec<u16>,
    pub biome_palette: Vec<String>,
    pub biomes: Vec<u16>,
    pub wg: WgHeights,
    pub heights: Vec<i32>,
    pub ticks: Vec<(Pos, u16)>,
    pub block_entities: Vec<BlockEntity>,
}

/// Append after the tick list in a persisted partial slot. Empty lists have no suffix.
pub fn write_block_entity_suffix(out: &mut Vec<u8>, entities: &[BlockEntity]) -> serde_json::Result<()> {
    if !entities.is_empty() {
        serde_json::to_writer(out, entities)?;
    }
    Ok(())
}

/// Read the bytes left after the tick list. Old slot data ends there.
pub fn read_block_entity_suffix(rest: &[u8]) -> serde_json::Result<Vec<BlockEntity>> {
    if rest.is_empty() {
        Ok(Vec::new())
    } else {
        serde_json::from_slice(rest)
    }
}

/// Durable storage of partial chunks, keyed by chunk position.
pub trait SlotStore: Send + Sync {
    fn load(&self, cx: i32, cz: i32) -> Option<SavedSlot>;
    /// Whether the record is a final marker; stores override it to skip decoding a partial record.
    fn is_final(&self, cx: i32, cz: i32) -> bool {
        self.load(cx, cz).is_some_and(|s| s.final_chunk)
    }
    fn save(&self, cx: i32, cz: i32, slot: &SavedSlot);
    fn delete(&self, cx: i32, cz: i32);
}

struct Slot {
    /// `None` while a decoration holds this chunk.
    blocks: Option<Vec<u16>>,
    biomes: Vec<u16>,
    biome_mask: [u128; 2],
    wg: Arc<[i32; 512]>,
    max_ocean_floor_wg: i32,
    heights: Option<Box<[i32; 1024]>>,
    decorated: bool,
    /// A decoration wrote through this chunk's window: the state is no longer a function of the seed.
    touched: bool,
    /// Changed since it was last written to the store.
    dirty: bool,
    /// Requests that need this chunk in memory (spilling skips it).
    pins: u32,
    ticks: Vec<(Pos, u16)>,
    block_entities: ChunkBlockEntities,
    entities: Vec<GeneratedEntity>,
    /// Stand-in proto of a handed-over chunk, only read by a neighbour's decoration after a hard stop lost the
    /// frontier. Its writes are dropped (the real chunk is saved), it is never stored.
    ghost: bool,
}

#[derive(Default)]
struct State {
    slots: AHashMap<(i32, i32), Slot>,
    /// Positions a thread is building (proto or store load); others wait for them.
    loading: AHashSet<(i32, i32)>,
    /// Records being written by a spill, readable until the write is done.
    spilling: AHashMap<(i32, i32), Arc<SavedSlot>>,
    /// Insertion order, for choosing spill victims (stale entries are skipped).
    order: VecDeque<(i32, i32)>,
    /// Handed-over finals: their decoration ran, they are never resident again. `true` once the final
    /// marker is in the store (with the server's own chunk save, at `persist`).
    finals: AHashMap<(i32, i32), bool>,
    final_order: VecDeque<(i32, i32)>,
    /// Finals being built by a `full_chunk` call; a second request for the same chunk waits for it.
    requests: AHashSet<(i32, i32)>,
    #[cfg(test)]
    decorations: AHashMap<(i32, i32), u32>,
}

/// The overworld generator with its compiled decoration and the decoration scheduler.
pub struct Pipeline {
    seed: i64,
    overworld: Arc<Overworld>,
    decorator: Decorator,
    structures: Option<Arc<StructureEngine>>,
    state: Mutex<State>,
    changed: Condvar,
    finals: Mutex<(AHashMap<(i32, i32), Arc<FullChunk>>, VecDeque<(i32, i32)>)>,
    store: Option<Box<dyn SlotStore>>,
    capacity: usize,
    /// Decorator palette name -> index, for importing store records.
    palette_index: OnceLock<AHashMap<String, u16>>,
    biome_names: Vec<String>,
    /// Counter of stored finals since the last incremental frontier flush (`DEBT-002`).
    since_frontier_flush: std::sync::atomic::AtomicU32,
    /// Active old-chunk boundary blending registry (zero-overhead fast path when empty).
    blending: crate::blending::BlendingRegistry,
    /// When `Some`, proto chunks are generated directly from flat layers (`FlatLevelSource.buildTerrain`).
    flat_layers: Option<Vec<Option<u16>>>,
}

impl Pipeline {
    /// Builds the generator for `seed`: the overworld, and the decoration of the ported placed features.
    pub fn new(seed: i64) -> Result<Self, String> {
        Self::with_features(Arc::new(Overworld::new(seed)), &generation)
    }

    pub fn with_features(overworld: Arc<Overworld>, allow: &dyn Fn(&str) -> bool) -> Result<Self, String> {
        let decorator = Decorator::production(&overworld, allow)?;
        Ok(Self::from_decorator(overworld, decorator))
    }

    /// The full vanilla decoration (`Decorator::vanilla_with_extra_states`) including all vanilla structures
    /// and Beardifier terrain adaptation.
    pub fn vanilla(overworld: Arc<Overworld>) -> Result<Self, String> {
        Self::vanilla_with_overlay(overworld, None)
    }

    /// Like [`Pipeline::vanilla`], applying an optional datapack [`crate::datapack::WorldgenOverlay`]
    /// to biomes, placed/configured features, block state providers, and block tags.
    pub fn vanilla_with_overlay(
        overworld: Arc<Overworld>,
        overlay: Option<&crate::datapack::WorldgenOverlay>,
    ) -> Result<Self, String> {
        let decorator = Decorator::vanilla_with_extra_states(
            &overworld,
            overlay,
            crate::structure::engine::all_structure_global_states(),
        )?;
        let structures = Arc::new(StructureEngine::for_overworld(&overworld));
        let mut p = Self::from_decorator(overworld, decorator);
        p.structures = Some(structures);
        Ok(p)
    }

    /// Full vanilla `FlatLevelSource` pipeline (`FlatLevelGeneratorSettings.adjustGenerationSettings`
    /// + `FlatLevelSource.buildTerrain` + optional structure sets).
    pub fn for_flat(
        seed: i64,
        flat: crate::datapack::FlatWorldSpec,
        generate_structures: bool,
        overlay: Option<Arc<crate::datapack::WorldgenOverlay>>,
    ) -> Result<Self, String> {
        let extra = if generate_structures {
            crate::structure::engine::all_structure_global_states()
        } else {
            &[]
        };
        let (decorator, flat_layers) = Decorator::for_flat(seed, &flat, overlay.as_deref(), extra)?;
        let flat_heights = compute_flat_heights(&flat_layers, decorator.tags(), flat.chunk_min_y, flat.chunk_height);
        let overworld = Arc::new(Overworld::flat_context(
            seed,
            flat.chunk_min_y,
            flat.chunk_height,
            &flat.biome,
            overlay,
            Some(flat_heights),
        ));
        let structures = if generate_structures {
            Some(Arc::new(StructureEngine::for_overworld_with_sets(
                &overworld,
                flat.structure_overrides.as_deref(),
            )))
        } else {
            None
        };
        let mut p = Self::from_decorator(overworld, decorator);
        p.structures = structures;
        p.flat_layers = Some(flat_layers);
        Ok(p)
    }

    /// Vanilla `/locate structure` over this pipeline's structure engine.
    pub fn locate_structure(
        &self,
        wanted: &[String],
        origin: (i32, i32, i32),
        max_radius_chunks: i32,
    ) -> Option<(String, (i32, i32, i32))> {
        self.structures
            .as_ref()?
            .locate_structure(&self.overworld, wanted, origin, max_radius_chunks)
    }

    /// Placed features left out of the decoration (`name: error`).
    pub fn skipped(&self) -> &[String] {
        self.decorator.skipped()
    }

    fn from_decorator(overworld: Arc<Overworld>, decorator: Decorator) -> Self {
        let seed = overworld.seed();
        let biome_names = overworld.biome_names().to_vec();
        Pipeline {
            seed,
            overworld,
            decorator,
            structures: None,
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            finals: Mutex::new((AHashMap::new(), VecDeque::new())),
            store: None,
            capacity: SLOT_CAPACITY,
            palette_index: OnceLock::new(),
            biome_names,
            since_frontier_flush: std::sync::atomic::AtomicU32::new(0),
            blending: crate::blending::BlendingRegistry::new(),
            flat_layers: None,
        }
    }

    /// Registers an old chunk's [`crate::blending::BlendingData`] so newly generated neighbors
    /// smoothly blend terrain heights, densities, and biomes across the version boundary.
    pub fn register_blending_data(&self, cx: i32, cz: i32, data: crate::blending::BlendingData) {
        self.blending.register(cx, cz, data);
    }

    /// True if at least one legacy chunk with blending data is registered in this pipeline.
    #[inline]
    pub fn has_blending_data(&self) -> bool {
        self.blending.has_any()
    }

    /// Keeps the partial frontier in `store` (spills and `persist`). Without a store partial chunks stay
    /// in memory.
    pub fn with_store(mut self, store: Box<dyn SlotStore>) -> Self {
        self.store = Some(store);
        self
    }

    /// Disables structure generation (`WorldOptions.generateStructures == false`).
    pub fn without_structures(mut self) -> Self {
        self.structures = None;
        self
    }

    #[cfg(test)]
    fn with_capacity(mut self, capacity: usize) -> Self {
        self.capacity = capacity;
        self
    }

    /// Output palette of the decorated chunks.
    pub fn palette(&self) -> &[String] {
        self.decorator.palette()
    }

    /// Ordered biome names used by this pipeline (`ChunkBlocks::biome_palette`).
    pub fn biome_names(&self) -> &[String] {
        &self.biome_names
    }

    /// `Biome.getTemperature(pos, seaLevel)` for a biome index in `biome_names`.
    pub fn biome_temperature(&self, biome_idx: u16, x: i32, y: i32, z: i32) -> f32 {
        self.overworld.biome_temperature(biome_idx, x, y, z)
    }

    /// Structure starts whose bounding box overlaps chunk `(cx, cz)`.
    pub fn starts_overlapping_chunk(&self, cx: i32, cz: i32) -> Vec<Arc<crate::structure::gen::StructureStart>> {
        self.structures
            .as_ref()
            .map(|e| e.starts_overlapping_chunk(&self.overworld, cx, cz))
            .unwrap_or_default()
    }

    /// The carved proto chunk and its worldgen heights. Not cached: the scheduler keeps each chunk once.
    pub fn proto(&self, cx: i32, cz: i32) -> Proto {
        if let Some(ref layers) = self.flat_layers {
            let raw = self.proto_flat(layers, true);
            return Proto {
                chunk: raw.chunk,
                wg: [raw.wg[..256].to_vec(), raw.wg[256..512].to_vec()],
                #[cfg(test)]
                heights: raw.heights.to_vec(),
            };
        }
        let (chunk, _mask, wg, heights, _) = self.overworld.generate_carved_with_heights(cx, cz, self.decorator.tags(), true);
        #[cfg(not(test))]
        let _ = heights;
        Proto {
            chunk,
            wg: [wg[..256].to_vec(), wg[256..512].to_vec()],
            #[cfg(test)]
            heights: heights.to_vec(),
        }
    }

    fn proto_flat(&self, layers: &[Option<u16>], include_palette: bool) -> RawProto {
        let min_y = self.overworld.min_y();
        let height = self.overworld.height() as usize;
        let mut blocks = vec![0u16; height * 256];
        for (rel_y, opt) in layers.iter().take(height).enumerate() {
            if let Some(st) = *opt {
                blocks[rel_y * 256..(rel_y + 1) * 256].fill(st);
            }
        }
        let biomes = vec![0u16; (height / 4) * 16];
        let h = compute_flat_heights(layers, self.decorator.tags(), min_y, height as i32);
        let mut wg = [0i32; 512];
        wg[..256].fill(h[0]);
        wg[256..512].fill(h[1]);
        let mut heights = Box::new([0i32; 1024]);
        heights[0..256].fill(h[2]);
        heights[256..512].fill(h[3]);
        heights[512..768].fill(h[4]);
        heights[768..1024].fill(h[5]);
        let chunk = ChunkBlocks {
            min_y,
            height: height as i32,
            palette: if include_palette {
                self.decorator.palette().to_vec()
            } else {
                Vec::new()
            },
            blocks,
            biome_palette: if include_palette {
                self.biome_names.clone()
            } else {
                Vec::new()
            },
            biomes,
        };
        RawProto {
            chunk,
            biome_mask: [1u128, 0u128],
            wg: Arc::new(wg),
            max_ocean_floor_wg: h[1],
            heights,
        }
    }

    fn proto_raw(&self, cx: i32, cz: i32) -> RawProto {
        if let Some(ref layers) = self.flat_layers {
            return self.proto_flat(layers, false);
        }
        let beard = self.structures.as_ref().map(|e| e.beardifier_for_chunk(&self.overworld, cx, cz));
        let blender = self.blending.blender_for_chunk(cx, cz);
        let (chunk, biome_mask, wg, heights, max_ocean_floor_wg) = self
            .overworld
            .generate_carved_with_heights_and_beardifier_and_blender(cx, cz, self.decorator.tags(), false, beard.as_ref(), blender);
        RawProto { chunk, biome_mask, wg, max_ocean_floor_wg, heights }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock()
    }

    /// The final (carved and decorated) chunk `(cx, cz)`. Decorates the chunks around it that are not
    /// decorated yet. The chunk is handed over once: it leaves the scheduler, and a request after it left the
    /// `finals` cache would rebuild it from the proto without its neighbours' features, so the caller saves it.
    pub fn full_chunk(&self, cx: i32, cz: i32) -> Arc<FullChunk> {
        let cached = || self.finals.lock().0.get(&(cx, cz)).cloned();
        if let Some(c) = cached() {
            return c;
        }
        {
            let mut g = self.lock();
            while g.requests.contains(&(cx, cz)) {
                self.changed.wait(&mut g);
            }
            // The request that just finished cached its result before releasing the chunk.
            if let Some(c) = cached() {
                return c;
            }
            g.requests.insert((cx, cz));
        }
        let chunk = self.build_final(cx, cz);
        let mut g = self.lock();
        g.requests.remove(&(cx, cz));
        self.changed.notify_all();
        chunk
    }

    /// `full_chunk` without the cache and request bookkeeping.
    fn build_final(&self, cx: i32, cz: i32) -> Arc<FullChunk> {
        if self.is_final(cx, cz) {
            // Handed over before and no longer cached: the neighbours' features are gone. The server saves
            // every generated chunk, so this only happens after a lost save.
            eprintln!("worldgen: chunk {cx},{cz} was already handed over; rebuilding it without decoration");
            let p = self.proto(cx, cz);
            let mut blocks = p.chunk;
            blocks.palette = self.decorator.palette().to_vec();
            return Arc::new(FullChunk {
                cx,
                cz,
                blocks,
                block_ticks: Vec::new(),
                block_entities: Vec::new(),
                entities: Vec::new(),
            });
        }
        let mut area = [(0i32, 0i32); 25];
        let mut idx = 0;
        for dz in -2..=2 {
            for dx in -2..=2 {
                area[idx] = (cx + dx, cz + dz);
                idx += 1;
            }
        }
        let pinned = self.ensure(&area);
        let mut pending: Vec<(i32, i32)> = Vec::with_capacity(9);
        for dz in -1..=1 {
            for dx in -1..=1 {
                pending.push((cx + dx, cz + dz));
            }
        }
        while !pending.is_empty() {
            self.decorate_next_pending(&mut pending);
        }
        let chunk = Arc::new(self.take(cx, cz, &pinned));
        let mut f = self.finals.lock();
        if let Some(existing) = f.0.get(&(cx, cz)) {
            return Arc::clone(existing);
        }
        while f.0.len() >= FINAL_CAPACITY {
            match f.1.pop_front() {
                Some(old) => {
                    f.0.remove(&old);
                }
                None => break,
            }
        }
        f.1.push_back((cx, cz));
        f.0.insert((cx, cz), Arc::clone(&chunk));
        chunk
    }

    fn is_final(&self, cx: i32, cz: i32) -> bool {
        let g = self.lock();
        if g.finals.contains_key(&(cx, cz)) {
            return true;
        }
        if g.slots.contains_key(&(cx, cz)) {
            return false;
        }
        drop(g);
        self.store.as_ref().is_some_and(|s| s.is_final(cx, cz))
    }

    /// The caller saved final chunk `(cx, cz)`: its final marker goes to the store now, so markers never lag
    /// behind saved chunks (a hard stop between saves would otherwise decorate it a second time).
    /// Every 16 stored chunks, also flushes dirty unpinned frontier slots incrementally off-tick (`DEBT-002`).
    pub fn mark_stored(&self, cx: i32, cz: i32) {
        let Some(store) = self.store.as_ref() else { return };
        store.save(cx, cz, &final_marker());
        let mut g = self.lock();
        if let Some(stored) = g.finals.get_mut(&(cx, cz)) {
            *stored = true;
        }
        let n = self.since_frontier_flush.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        if (n & 15) != 0 {
            return;
        }
        let mut batch = Vec::new();
        for (&p, s) in g.slots.iter_mut() {
            if s.touched && s.dirty && s.pins == 0 && s.blocks.is_some() {
                s.dirty = false;
                batch.push((p, self.export(s)));
            }
        }
        drop(g);
        for (p, saved) in &batch {
            store.save(p.0, p.1, saved);
        }
    }

    /// Makes every position of `area` resident and pins the slots it holds (returned). Claims one missing
    /// chunk at a time outside the lock so concurrent requests fan out across the 5x5 grid immediately.
    fn ensure(&self, area: &[(i32, i32)]) -> Vec<(i32, i32)> {
        let mut g = self.lock();
        loop {
            let mut next_claim: Option<(i32, i32)> = None;
            let mut waiting = false;
            for &p in area {
                if g.slots.contains_key(&p) || g.finals.contains_key(&p) {
                    continue;
                }
                if let Some(saved) = g.spilling.get(&p).cloned() {
                    if g.loading.contains(&p) {
                        waiting = true;
                        continue;
                    }
                    g.loading.insert(p);
                    drop(g);
                    let slot = self.import(&saved);
                    g = self.lock();
                    g.loading.remove(&p);
                    g.slots.insert(p, slot);
                    g.order.push_back(p);
                    self.changed.notify_all();
                    continue;
                }
                if g.loading.contains(&p) {
                    waiting = true;
                } else {
                    next_claim = Some(p);
                    break;
                }
            }
            if let Some(p) = next_claim {
                g.loading.insert(p);
                drop(g);
                let built = self.build_one(p);
                g = self.lock();
                g.loading.remove(&p);
                match built {
                    Some(slot) => {
                        g.slots.insert(p, slot);
                        g.order.push_back(p);
                    }
                    None => self.note_final(&mut g, p, true),
                }
                self.changed.notify_all();
                continue;
            }
            if !waiting {
                let mut pinned = Vec::with_capacity(area.len());
                for p in area {
                    if let Some(s) = g.slots.get_mut(p).filter(|s| !s.ghost) {
                        s.pins += 1;
                        pinned.push(*p);
                    }
                }
                return pinned;
            }
            self.changed.wait(&mut g);
        }
    }

    /// Store record or fresh proto for one position. `None` for a chunk the store marks final.
    fn build_one(&self, (cx, cz): (i32, i32)) -> Option<Slot> {
        if let Some(saved) = self.store.as_ref().and_then(|s| s.load(cx, cz)) {
            return (!saved.final_chunk).then(|| self.import(&saved));
        }
        let p = self.proto_raw(cx, cz);
        Some(Slot {
            blocks: Some(p.chunk.blocks),
            biomes: p.chunk.biomes,
            biome_mask: p.biome_mask,
            wg: p.wg,
            max_ocean_floor_wg: p.max_ocean_floor_wg,
            heights: Some(p.heights),
            decorated: false,
            touched: false,
            dirty: false,
            pins: 0,
            ticks: Vec::new(),
            block_entities: Default::default(),
            entities: Vec::new(),
            ghost: false,
        })
    }

    /// Decorates the first ready window from `pending`, avoiding head-of-line blocking under parallel contention.
    fn decorate_next_pending(&self, pending: &mut Vec<(i32, i32)>) {
        let (cx, cz, mut chunks, wg, mut fin, mut block_entities, mut entities, presence, max_ocean_floor_wg, ghosts) = {
            let mut g = self.lock();
            let mut ghosts: Vec<(i32, i32)> = Vec::new();
            loop {
                pending.retain(|p| !g.finals.contains_key(p) && g.slots.get(p).is_some_and(|s| !s.decorated));
                if pending.is_empty() {
                    for p in &ghosts {
                        if let Some(s) = g.slots.get_mut(p) {
                            s.pins -= 1;
                        }
                    }
                    return;
                }
                let mut chosen = None;
                let mut missing_target = None;
                for (idx, &(nx, nz)) in pending.iter().enumerate() {
                    let mut all_present = true;
                    let mut all_free = true;
                    for i in 0..9 {
                        let p = (nx + (i % 3) as i32 - 1, nz + (i / 3) as i32 - 1);
                        match g.slots.get(&p) {
                            None => {
                                all_present = false;
                                all_free = false;
                                if missing_target.is_none() {
                                    missing_target = Some((nx, nz));
                                }
                                break;
                            }
                            Some(s) if s.blocks.is_none() => {
                                all_free = false;
                            }
                            Some(_) => {}
                        }
                    }
                    if all_present && all_free {
                        chosen = Some(idx);
                        break;
                    }
                }
                if let Some(idx) = chosen {
                    let (nx, nz) = pending.remove(idx);
                    let window: [(i32, i32); 9] = std::array::from_fn(|i| (nx + (i % 3) as i32 - 1, nz + (i / 3) as i32 - 1));
                    let mut presence = [0u128; 2];
                    let mut max_ocean = i32::MIN;
                    let mut block_entities = WindowBlockEntities::default();
                    let mut entities = WindowEntities::default();
                    let wg: [Arc<[i32; 512]>; 9] = std::array::from_fn(|j| Arc::clone(&g.slots[&window[j]].wg));
                    let fin: [Box<[i32; 1024]>; 9] = std::array::from_fn(|j| {
                        g.slots.get_mut(&window[j]).expect("pinned").heights.take().expect("free")
                    });
                    let chunks: [ChunkBlocks; 9] = std::array::from_fn(|j| {
                        let s = g.slots.get_mut(&window[j]).expect("pinned");
                        presence[0] |= s.biome_mask[0];
                        presence[1] |= s.biome_mask[1];
                        max_ocean = max_ocean.max(s.max_ocean_floor_wg);
                        block_entities[j] = std::mem::take(&mut s.block_entities);
                        entities[j] = std::mem::take(&mut s.entities);
                        ChunkBlocks {
                            min_y: self.overworld_min_y(),
                            height: self.overworld_height(),
                            palette: Vec::new(),
                            blocks: s.blocks.take().expect("free"),
                            biome_palette: Vec::new(),
                            biomes: std::mem::take(&mut s.biomes),
                        }
                    });
                    #[cfg(test)]
                    {
                        *g.decorations.entry((nx, nz)).or_default() += 1;
                    }
                    break (nx, nz, chunks, wg, Some(fin), block_entities, entities, presence, max_ocean, ghosts);
                }
                if let Some((nx, nz)) = missing_target {
                    let window: [(i32, i32); 9] = std::array::from_fn(|i| (nx + (i % 3) as i32 - 1, nz + (i / 3) as i32 - 1));
                    let missing: Vec<(i32, i32)> = window.iter().copied().filter(|p| !g.slots.contains_key(p)).collect();
                    if !missing.is_empty() {
                        drop(g);
                        eprintln!("worldgen: chunk {nx},{nz} decorates next to handed-over chunks {missing:?}; their part of its features is lost");
                        let built: Vec<Slot> = missing
                            .iter()
                            .map(|&(x, z)| {
                                let p = self.proto_raw(x, z);
                                Slot {
                                    blocks: Some(p.chunk.blocks),
                                    biomes: p.chunk.biomes,
                                    biome_mask: p.biome_mask,
                                    wg: p.wg,
                                    max_ocean_floor_wg: p.max_ocean_floor_wg,
                                    heights: Some(p.heights),
                                    decorated: true,
                                    touched: false,
                                    dirty: false,
                                    pins: 0,
                                    ticks: Vec::new(),
                                    block_entities: Default::default(),
                                    entities: Vec::new(),
                                    ghost: true,
                                }
                            })
                            .collect();
                        g = self.lock();
                        for (p, slot) in missing.into_iter().zip(built) {
                            let s = g.slots.entry(p).or_insert(slot);
                            s.pins += 1;
                            ghosts.push(p);
                        }
                        continue;
                    }
                }
                self.changed.wait(&mut g);
            }
        };

        let window: [(i32, i32); 9] = std::array::from_fn(|i| (cx + (i % 3) as i32 - 1, cz + (i / 3) as i32 - 1));
        let overlapping = self
            .structures
            .as_ref()
            .map(|e| e.starts_overlapping_chunk(&self.overworld, cx, cz));
        let placer = overlapping.as_deref().map(crate::structure::engine::StructureStepPlacer);
        let scheduled = self.decorator.decorate_window_packed(
            &self.overworld,
            self.seed,
            cx,
            cz,
            &mut chunks,
            wg,
            &mut fin,
            &mut block_entities,
            Some(&mut entities),
            placer.as_ref(),
            Some(presence),
            max_ocean_floor_wg,
        );
        let fin = fin.expect("returned packed heights");
        let mut g = self.lock();
        for (((p, chunk), (bes, ents)), h) in window
            .iter()
            .zip(chunks)
            .zip(block_entities.into_iter().zip(entities))
            .zip(fin)
        {
            let s = g.slots.get_mut(p).expect("pinned");
            s.blocks = Some(chunk.blocks);
            s.biomes = chunk.biomes;
            s.heights = Some(h);
            if !s.ghost {
                s.block_entities = bes;
                s.entities = ents;
                s.touched = true;
                s.dirty = true;
            }
        }
        for (pos, state) in scheduled {
            if let Some(s) = g.slots.get_mut(&(pos.0 >> 4, pos.2 >> 4)).filter(|s| !s.ghost) {
                s.ticks.push((pos, state));
            }
        }
        for p in &ghosts {
            if let Some(s) = g.slots.get_mut(p) {
                s.pins -= 1;
            }
        }
        g.slots.get_mut(&(cx, cz)).expect("pinned").decorated = true;
        self.changed.notify_all();
    }

    fn overworld_min_y(&self) -> i32 {
        self.overworld.min_y()
    }

    fn overworld_height(&self) -> i32 {
        self.overworld.height()
    }

    /// Removes the final chunk from the scheduler, unpins the positions `ensure` pinned (`pinned`; stand-ins
    /// that decoration created afterwards were never pinned by it) and spills if over capacity.
    fn take(&self, cx: i32, cz: i32, pinned: &[(i32, i32)]) -> FullChunk {
        let mut g = self.lock();
        let slot = g.slots.remove(&(cx, cz)).expect("pinned");
        for p in pinned {
            if let Some(s) = g.slots.get_mut(p) {
                s.pins -= 1;
            }
        }
        self.note_final(&mut g, (cx, cz), false);
        let victims = self.pick_victims(&mut g);
        drop(g);
        self.spill(victims);
        FullChunk {
            cx,
            cz,
            blocks: ChunkBlocks {
                min_y: self.overworld_min_y(),
                height: self.overworld_height(),
                palette: self.decorator.palette().to_vec(),
                blocks: slot.blocks.expect("all neighbours decorated"),
                biome_palette: self.biome_names.clone(),
                biomes: slot.biomes,
            },
            block_ticks: slot.ticks,
            block_entities: slot.block_entities.into_values().collect(),
            entities: slot.entities,
        }
    }

    /// Records a handed-over chunk; `stored` when its final marker is already in the store. Stored markers
    /// beyond `FINAL_MARKERS` are forgotten (the store answers for them).
    fn note_final(&self, g: &mut State, p: (i32, i32), stored: bool) {
        if g.finals.insert(p, stored).is_none() {
            g.final_order.push_back(p);
        }
        if self.store.is_none() {
            return;
        }
        let mut rounds = g.final_order.len();
        while g.finals.len() > FINAL_MARKERS && rounds > 0 {
            rounds -= 1;
            let Some(q) = g.final_order.pop_front() else { break };
            if g.finals.get(&q) == Some(&true) {
                g.finals.remove(&q);
            } else if g.finals.contains_key(&q) {
                g.final_order.push_back(q);
            }
        }
    }

    /// Oldest unpinned, free chunks until the scheduler is back to 3/4 of capacity. Untouched chunks are
    /// dropped (rebuilt from the seed when needed); touched ones move to `spilling` for the store. Without a
    /// store touched chunks stay.
    fn pick_victims(&self, g: &mut State) -> Vec<((i32, i32), Arc<SavedSlot>)> {
        let mut out = Vec::new();
        if g.slots.len() <= self.capacity {
            return out;
        }
        let target = self.capacity * 3 / 4;
        let mut keep = VecDeque::new();
        while g.slots.len() > target {
            let Some(p) = g.order.pop_front() else { break };
            let Some(s) = g.slots.get(&p) else { continue };
            if s.pins > 0 || s.blocks.is_none() || (s.touched && !s.ghost && self.store.is_none()) {
                keep.push_back(p);
                continue;
            }
            let s = g.slots.remove(&p).expect("present");
            if s.touched && s.dirty {
                let saved = Arc::new(self.export_owned(s));
                g.spilling.insert(p, Arc::clone(&saved));
                out.push((p, saved));
            }
        }
        // Skipped entries stay in age order ahead of the rest.
        while let Some(p) = keep.pop_back() {
            g.order.push_front(p);
        }
        out
    }

    fn spill(&self, victims: Vec<((i32, i32), Arc<SavedSlot>)>) {
        let Some(store) = self.store.as_ref() else { return };
        if victims.is_empty() {
            return;
        }
        for (p, saved) in &victims {
            store.save(p.0, p.1, saved);
        }
        let mut g = self.lock();
        for (p, saved) in victims {
            // A newer record may have replaced this one meanwhile.
            if g.spilling.get(&p).is_some_and(|s| Arc::ptr_eq(s, &saved)) {
                g.spilling.remove(&p);
            }
        }
    }

    /// Writes every changed partial chunk to the store and replaces the records of finals handed over since
    /// the last call with final markers. The server calls it after saving its own chunks, so both land at the same save point.
    pub fn persist(&self) {
        let Some(store) = self.store.as_ref() else { return };
        let mut g = self.lock();
        let mut batch = Vec::new();
        let mut keys: Vec<(i32, i32)> = g.slots.keys().copied().collect();
        keys.sort_unstable();
        for p in keys {
            let s = g.slots.get_mut(&p).expect("present");
            if s.touched && s.dirty && s.blocks.is_some() {
                s.dirty = false;
                let s = &g.slots[&p];
                batch.push((p, self.export(s)));
            }
        }
        let mut finals: Vec<(i32, i32)> = g.finals.iter().filter(|(_, &stored)| !stored).map(|(&p, _)| p).collect();
        finals.sort_unstable();
        drop(g);
        // Two writers: enough for the disk, little CPU taken from the tick and the generator.
        let threads = 2;
        let per = batch.len().div_ceil(threads).max(1);
        std::thread::scope(|s| {
            for part in batch.chunks(per) {
                s.spawn(move || {
                    for (p, saved) in part {
                        store.save(p.0, p.1, saved);
                    }
                });
            }
        });
        let marker = final_marker();
        for p in &finals {
            store.save(p.0, p.1, &marker);
        }
        // Only now may `note_final` forget these markers: they are on disk.
        let mut g = self.lock();
        for p in finals {
            if let Some(stored) = g.finals.get_mut(&p) {
                *stored = true;
            }
        }
    }

    fn export_owned(&self, s: Slot) -> SavedSlot {
        let h = s.heights.as_ref().expect("free");
        let mut block_entities: Vec<BlockEntity> = Vec::with_capacity(s.block_entities.len() + s.entities.len());
        block_entities.extend(s.block_entities.into_values());
        for ent in &s.entities {
            block_entities.push(encode_saved_entity(ent));
        }
        SavedSlot {
            final_chunk: false,
            decorated: s.decorated,
            palette: self.decorator.palette().to_vec(),
            blocks: s.blocks.expect("free"),
            biome_palette: self.biome_names.clone(),
            biomes: s.biomes,
            wg: [s.wg[..256].to_vec(), s.wg[256..512].to_vec()],
            heights: h[..HEIGHT_VALUES].to_vec(),
            ticks: s.ticks,
            block_entities,
        }
    }

    fn export(&self, s: &Slot) -> SavedSlot {
        let h = s.heights.as_ref().expect("free");
        let mut block_entities: Vec<BlockEntity> = Vec::with_capacity(s.block_entities.len() + s.entities.len());
        block_entities.extend(s.block_entities.values().cloned());
        for ent in &s.entities {
            block_entities.push(encode_saved_entity(ent));
        }
        SavedSlot {
            final_chunk: false,
            decorated: s.decorated,
            palette: self.decorator.palette().to_vec(),
            blocks: s.blocks.clone().expect("free"),
            biome_palette: self.biome_names.clone(),
            biomes: s.biomes.clone(),
            wg: [s.wg[..256].to_vec(), s.wg[256..512].to_vec()],
            heights: h[..HEIGHT_VALUES].to_vec(),
            ticks: s.ticks.clone(),
            block_entities,
        }
    }

    fn import(&self, saved: &SavedSlot) -> Slot {
        let index = self.palette_index.get_or_init(|| {
            self.decorator.palette().iter().enumerate().map(|(i, n)| (n.clone(), i as u16)).collect()
        });
        let remap: Vec<u16> = saved.palette.iter().map(|n| index.get(n).copied().unwrap_or(0)).collect();
        let biome_remap: Vec<u16> = saved
            .biome_palette
            .iter()
            .map(|n| self.biome_names.iter().position(|b| b == n).unwrap_or(0) as u16)
            .collect();
        let map = |v: u16, r: &[u16]| r.get(v as usize).copied().unwrap_or(0);
        let mut wg_arr = [0i32; 512];
        wg_arr[..256].copy_from_slice(&saved.wg[0]);
        wg_arr[256..512].copy_from_slice(&saved.wg[1]);
        let mut h_box = Box::new([0i32; 1024]);
        let copy_len = saved.heights.len().min(1024);
        h_box[..copy_len].copy_from_slice(&saved.heights[..copy_len]);
        let biomes: Vec<u16> = saved.biomes.iter().map(|&v| map(v, &biome_remap)).collect();
        let biome_mask = crate::feature::chunk_biome_mask(&biomes);
        let max_ocean_floor_wg = crate::feature::heightmap::wg_ocean_floor_max(&wg_arr);
        let mut block_entities = ChunkBlockEntities::default();
        let mut entities = Vec::new();
        for entity in &saved.block_entities {
            if let Some(gen_ent) = decode_saved_entity(entity) {
                entities.push(gen_ent);
            } else {
                block_entities.insert(entity.pos, entity.clone());
            }
        }
        Slot {
            blocks: Some(saved.blocks.iter().map(|&v| map(v, &remap)).collect()),
            biomes,
            biome_mask,
            wg: Arc::new(wg_arr),
            max_ocean_floor_wg,
            heights: Some(h_box),
            decorated: saved.decorated,
            touched: true,
            dirty: false,
            pins: 0,
            ticks: saved.ticks.iter().map(|&(p, v)| (p, map(v, &remap))).collect(),
            block_entities,
            entities,
            ghost: false,
        }
    }
}

fn final_marker() -> SavedSlot {
    SavedSlot {
        final_chunk: true,
        decorated: true,
        palette: Vec::new(),
        blocks: Vec::new(),
        biome_palette: Vec::new(),
        biomes: Vec::new(),
        wg: [Vec::new(), Vec::new()],
        heights: Vec::new(),
        ticks: Vec::new(),
        block_entities: Vec::new(),
    }
}

// The pipeline is shared across server threads.
const _: fn() = || {
    fn shared<T: Send + Sync>() {}
    shared::<Pipeline>();
};

#[cfg(test)]
mod tests {
    use super::*;
    fn pipe(seed: i64) -> Pipeline {
        Pipeline::vanilla(Arc::new(Overworld::new(seed))).expect("pipeline")
    }

    #[test]
    fn vanilla_decoration_runs_trees_and_ores() {
        let p = pipe(1);
        let skipped: Vec<&str> = p.skipped().iter().map(|s| s.split_once(": ").map_or(s.as_str(), |(name, _)| name)).collect();
        for name in ["minecraft:trees_plains", "minecraft:trees_birch", "minecraft:trees_jungle", "minecraft:trees_taiga",
            "minecraft:trees_savanna", "minecraft:trees_mangrove", "minecraft:trees_cherry", "minecraft:dark_forest_vegetation",
            "minecraft:ore_iron_upper", "minecraft:ore_diamond", "minecraft:ore_coal_upper", "minecraft:flower_plains"] {
            assert!(!skipped.contains(&name), "{name} skipped: {:?}", p.skipped());
        }
        assert!(skipped.is_empty(), "every vanilla placed feature compiles; skipped: {:?}", p.skipped());
    }

    /// Store in memory, shared between pipelines to model a restart.
    #[derive(Default, Clone)]
    struct MemStore(Arc<Mutex<AHashMap<(i32, i32), SavedSlot>>>);

    impl SlotStore for MemStore {
        fn load(&self, cx: i32, cz: i32) -> Option<SavedSlot> {
            self.0.lock().get(&(cx, cz)).cloned()
        }
        fn save(&self, cx: i32, cz: i32, slot: &SavedSlot) {
            self.0.lock().insert((cx, cz), slot.clone());
        }
        fn delete(&self, cx: i32, cz: i32) {
            self.0.lock().remove(&(cx, cz));
        }
    }

    const REQUESTS: [(i32, i32); 6] = [(0, 0), (1, 0), (0, 1), (3, 0), (1, 1), (2, 2)];

    #[test]
    fn block_entity_suffix_reads_legacy_slots_and_preserves_signed_loot_seed() {
        let entity = BlockEntity {
            pos: (-1, 64, 16),
            type_id: "minecraft:chest".into(),
            data: BlockEntityData::Loot { table: "minecraft:chests/simple_dungeon".into(), seed: i64::MIN + 1 },
        };
        let mut bytes = vec![0, 1];
        let start = bytes.len();
        write_block_entity_suffix(&mut bytes, std::slice::from_ref(&entity)).unwrap();
        assert_eq!(read_block_entity_suffix(&bytes[start..]).unwrap(), [entity]);
        assert!(read_block_entity_suffix(&[]).unwrap().is_empty());
        assert!(read_block_entity_suffix(&bytes[start..bytes.len() - 1]).is_err());
    }

    #[test]
    fn slot_block_entities_survive_restart_and_reach_full_chunk() {
        let make = || Pipeline::with_features(Arc::new(Overworld::new(8)), &|id| id == "minecraft:monster_room").unwrap();
        let store = MemStore::default();
        let pos = (16, 300, 0);
        let p = make().with_store(Box::new(store.clone()));
        p.ensure(&[(1, 0)]);
        let chest = p.palette().iter().position(|s| s.starts_with("minecraft:chest[facing=north")).unwrap() as u16;
        let entity = BlockEntity {
            pos,
            type_id: "minecraft:chest".into(),
            data: BlockEntityData::Loot { table: "minecraft:chests/simple_dungeon".into(), seed: -199 },
        };
        {
            let mut g = p.lock();
            let slot = g.slots.get_mut(&(1, 0)).unwrap();
            slot.blocks.as_mut().unwrap()[((pos.1 - p.overworld_min_y()) * 256) as usize] = chest;
            slot.block_entities.insert(pos, entity.clone());
            slot.touched = true;
            slot.dirty = true;
            slot.pins -= 1;
        }
        p.persist();
        drop(p);
        let resumed = make().with_store(Box::new(store));
        assert!(resumed.full_chunk(1, 0).block_entities.contains(&entity));
    }

    #[test]
    fn slot_structure_entities_survive_restart_and_slot_codec() {
        let make = || Pipeline::with_features(Arc::new(Overworld::new(8)), &|id| id == "minecraft:monster_room").unwrap();
        let store = MemStore::default();
        let p = make().with_store(Box::new(store.clone()));
        p.ensure(&[(1, 0)]);
        let gen_entity: GeneratedEntity = ((18.5, 65.0, 4.5), vec![10, 0, 0, 0]);
        {
            let mut g = p.lock();
            let slot = g.slots.get_mut(&(1, 0)).unwrap();
            slot.entities.push(gen_entity.clone());
            slot.touched = true;
            slot.dirty = true;
            slot.pins -= 1;
        }
        p.persist();
        let saved = store.0.lock().get(&(1, 0)).cloned().expect("saved slot");
        let encoded = slot_codec::encode(&saved).expect("encode slot");
        let decoded = slot_codec::decode(&encoded).expect("decode slot");
        assert_eq!(decoded.block_entities, saved.block_entities);
        assert_eq!(slot_codec::decode(&slot_codec::encode(&decoded).expect("re-encode")).expect("re-decode"), decoded);
        store.0.lock().insert((1, 0), decoded);
        drop(p);
        let resumed = make().with_store(Box::new(store));
        let full = resumed.full_chunk(1, 0);
        assert!(full.entities.contains(&gen_entity));
        assert!(full.block_entities.iter().all(|be| be.type_id != SAVED_ENTITY_SENTINEL));
    }

    /// Each chunk is decorated exactly once, and a final has all nine neighbours decorated.
    #[test]
    fn decorates_each_chunk_once() {
        let p = pipe(2024);
        for &(x, z) in &REQUESTS {
            p.full_chunk(x, z);
        }
        let g = p.lock();
        assert!(g.decorations.values().all(|&n| n == 1), "{:?}", g.decorations);
        for &(x, z) in &REQUESTS {
            for dz in -1..=1 {
                for dx in -1..=1 {
                    assert_eq!(g.decorations.get(&(x + dx, z + dz)), Some(&1));
                }
            }
        }
        assert!(g.slots.values().all(|s| s.pins == 0));
    }

    /// The scheduler's finals match a hand-driven sequential decoration in the same order.
    #[test]
    fn matches_sequential_reference() {
        let p = pipe(77);
        let finals: Vec<_> = REQUESTS.iter().map(|&(x, z)| p.full_chunk(x, z)).collect();

        let r = pipe(77);
        let mut world: AHashMap<(i32, i32), (ChunkBlocks, WgHeights, Vec<i32>, bool, Vec<(Pos, u16)>)> = AHashMap::new();
        let mut out = Vec::new();
        let mut taken = AHashSet::new();
        for &(cx, cz) in &REQUESTS {
            for dz in -2..=2 {
                for dx in -2..=2 {
                    if taken.contains(&(cx + dx, cz + dz)) {
                        continue;
                    }
                    world.entry((cx + dx, cz + dz)).or_insert_with(|| {
                        let pr = r.proto(cx + dx, cz + dz);
                        (pr.chunk, pr.wg, pr.heights, false, Vec::new())
                    });
                }
            }
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let (nx, nz) = (cx + dx, cz + dz);
                    if taken.contains(&(nx, nz)) || world[&(nx, nz)].3 {
                        continue;
                    }
                    let win: Vec<(i32, i32)> = (0..9).map(|i| (nx + i % 3 - 1, nz + i / 3 - 1)).collect();
                    let mut chunks: Vec<ChunkBlocks> = win.iter().map(|q| world[q].0.clone()).collect();
                    let wg: Vec<WgHeights> = win.iter().map(|q| world[q].1.clone()).collect();
                    let mut heights: Vec<i32> = win.iter().flat_map(|q| world[q].2.clone()).collect();
                    let ticks = r.decorator.decorate_window(&r.overworld, r.seed, nx, nz, &mut chunks, &wg, &mut heights, &mut Default::default());
                    for (j, q) in win.iter().enumerate() {
                        let e = world.get_mut(q).unwrap();
                        e.0.blocks = std::mem::take(&mut chunks[j].blocks);
                        e.2.copy_from_slice(&heights[j * HEIGHT_VALUES..(j + 1) * HEIGHT_VALUES]);
                    }
                    for (pos, st) in ticks {
                        world.get_mut(&(pos.0 >> 4, pos.2 >> 4)).unwrap().4.push((pos, st));
                    }
                    world.get_mut(&(nx, nz)).unwrap().3 = true;
                }
            }
            let e = world.remove(&(cx, cz)).unwrap();
            taken.insert((cx, cz));
            out.push((e.0.blocks, e.0.biomes, e.4));
        }
        for (f, (blocks, biomes, ticks)) in finals.iter().zip(out) {
            assert!(f.blocks.blocks == blocks, "blocks of {},{}", f.cx, f.cz);
            assert_eq!(f.blocks.biomes, biomes);
            assert_eq!(f.block_ticks, ticks);
        }
    }

    /// A restart in the middle (persist, new pipeline on the same store) gives the same finals as one run.
    #[test]
    fn persist_survives_restart() {
        let one = pipe(5);
        let expect: Vec<_> = REQUESTS.iter().map(|&(x, z)| one.full_chunk(x, z)).collect();

        let store = MemStore::default();
        let a = pipe(5).with_store(Box::new(store.clone()));
        let mut got: Vec<_> = REQUESTS[..3].iter().map(|&(x, z)| a.full_chunk(x, z)).collect();
        a.persist();
        assert!(store.0.lock()[&REQUESTS[0]].final_chunk, "a handed-over final leaves a marker");
        drop(a);
        let b = pipe(5).with_store(Box::new(store.clone()));
        got.extend(REQUESTS[3..].iter().map(|&(x, z)| b.full_chunk(x, z)));
        for (e, g) in expect.iter().zip(&got) {
            assert!(e.blocks.blocks == g.blocks.blocks, "blocks of {},{}", e.cx, e.cz);
            assert_eq!(e.block_ticks, g.block_ticks);
        }
    }

    /// A hard stop after the world saved a chunk (no `persist`): its marker is already stored, so the next
    /// run does not decorate it again.
    #[test]
    fn marker_survives_a_hard_stop() {
        let store = MemStore::default();
        let a = pipe(8).with_store(Box::new(store.clone()));
        a.full_chunk(0, 0);
        a.mark_stored(0, 0);
        drop(a);
        let b = pipe(8).with_store(Box::new(store.clone()));
        b.full_chunk(1, 0);
        assert!(!b.lock().decorations.contains_key(&(0, 0)), "decorated twice");
        // (1, 0) itself was decorated against a stand-in of (0, 0), which never becomes a stored record.
        assert!(b.lock().slots.get(&(0, 0)).is_none_or(|s| s.ghost && !s.touched));
    }

    /// Every 16 `mark_stored` calls, dirty unpinned frontier slots flush incrementally to the store
    /// without calling `persist()`, so adjacent fringe chunks match a continuous run after a hard drop (`DEBT-002`).
    #[test]
    fn incremental_frontier_flush_survives_hard_stop_without_persist() {
        let grid: Vec<(i32, i32)> = (0..4).flat_map(|x| (0..4).map(move |z| (x, z))).collect();
        let ref_pipe = pipe(11);
        for &(x, z) in &grid {
            let _ = ref_pipe.full_chunk(x, z);
        }
        let expected_fringe = ref_pipe.full_chunk(4, 1);

        let store = MemStore::default();
        let a = pipe(11).with_store(Box::new(store.clone()));
        for &(x, z) in &grid {
            let _ = a.full_chunk(x, z);
            a.mark_stored(x, z);
        }
        let flushed_frontier = store.0.lock().values().filter(|s| !s.final_chunk).count();
        assert!(flushed_frontier > 0, "16th mark_stored must flush dirty frontier slots without persist()");
        drop(a);

        let b = pipe(11).with_store(Box::new(store.clone()));
        let recovered_fringe = b.full_chunk(4, 1);
        assert!(
            expected_fringe.blocks.blocks == recovered_fringe.blocks.blocks,
            "fringe chunk (4,1) must match continuous run after hard drop"
        );
        assert_eq!(expected_fringe.block_ticks, recovered_fringe.block_ticks);
    }

    /// Spilling under a tiny capacity changes nothing in the result.
    #[test]
    fn spill_is_transparent() {
        let one = pipe(9);
        let expect: Vec<_> = REQUESTS.iter().map(|&(x, z)| one.full_chunk(x, z)).collect();
        let store = MemStore::default();
        let small = pipe(9).with_store(Box::new(store.clone())).with_capacity(30);
        let got: Vec<_> = REQUESTS.iter().map(|&(x, z)| small.full_chunk(x, z)).collect();
        assert!(small.lock().slots.len() <= 40);
        assert!(!store.0.lock().is_empty(), "something spilled");
        for (e, g) in expect.iter().zip(&got) {
            assert!(e.blocks.blocks == g.blocks.blocks, "blocks of {},{}", e.cx, e.cz);
        }
    }

    /// Many threads asking for the same chunks get one build each, never a second one without decoration.
    #[test]
    fn same_chunk_from_many_threads() {
        let p = pipe(12);
        let got: Vec<Arc<FullChunk>> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..6).map(|_| s.spawn(|| p.full_chunk(4, 4))).collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert!(got.iter().all(|c| Arc::ptr_eq(c, &got[0])));
        assert!(p.lock().decorations.values().all(|&n| n == 1));
    }

    /// Requests from many threads finish, each chunk is decorated once.
    #[test]
    fn parallel_requests() {
        let p = pipe(31);
        std::thread::scope(|s| {
            for t in 0..4 {
                let p = &p;
                s.spawn(move || {
                    for i in 0..4 {
                        p.full_chunk(t * 2 + i % 2, i / 2 * 3);
                    }
                });
            }
        });
        assert!(p.lock().decorations.values().all(|&n| n == 1));
    }

    #[test]
    #[ignore]
    fn timing() {
        let p = pipe(2024);
        let _ = p.full_chunk(-20, -20);
        let t = std::time::Instant::now();
        let n = 64;
        for i in 0..n {
            p.full_chunk(i % 8, i / 8);
        }
        println!("scheduler: {:.2} ms/chunk over {n} sequential requests", t.elapsed().as_secs_f64() * 1e3 / n as f64);
    }
}
