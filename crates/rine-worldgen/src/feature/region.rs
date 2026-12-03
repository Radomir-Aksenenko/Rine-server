//! The decoration view of a 3x3 chunk region (`WorldGenRegion` with write radius 1): block reads and
//! writes over nine chunks, the heightmaps of those chunks (`heightmap.rs` documents which are frozen and
//! which are maintained), and the biome lookups used by `biome` placement filters.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

thread_local! {
    static RUN_SCRATCH_POOL: RefCell<Vec<(Vec<((i32, i32, i32), usize)>, Vec<(i32, i32, i32)>)>> = const { RefCell::new(Vec::new()) };
}

use super::heightmap::{self, Kind, FINAL};
#[cfg(test)]
use super::heightmap::WgHeights;
use super::state::{Fluid, Palette};
use crate::overworld::{ChunkBlocks, Overworld};

/// Sorted tag names of the bundle: tag ids are indices into this list.
pub fn tag_names(block_tags: &HashMap<String, Vec<String>>) -> Vec<String> {
    let mut names: Vec<String> = block_tags.keys().cloned().collect();
    names.sort();
    names
}

/// Block tag membership, block identity, fluid kind and heightmap predicates per palette index.
pub struct Tags {
    names: Vec<String>,
    words: usize,
    bits: Vec<u64>,
    air: Vec<bool>,
    block_of: Vec<u16>,
    fluid_of: Vec<Fluid>,
    /// `Heightmap.Types` predicates as bit masks (see `heightmap::Kind::bit`).
    opaque: Vec<u8>,
    shapes: Vec<[u8; 4]>,
    /// Palette state id -> `rine_data` global block state id (`u16::MAX` if unknown).
    pal_to_global: Vec<u16>,
    /// `rine_data` global block state id -> palette state id.
    global_to_pal: HashMap<u16, u16>,
    /// Vegetation survival tables (`vegetation::VegTable`), installed after the palette is final.
    pub(crate) veg: super::vegetation::VegTable,
}

impl Tags {
    /// Builds the tables for every palette entry. `block_tags` maps tag name to block ids.
    pub fn new(palette: &Palette, block_tags: &HashMap<String, Vec<String>>) -> Self {
        let names = tag_names(block_tags);
        let words = names.len().div_ceil(64).max(1);
        // Membership per block first (tags name blocks, not states), then copied to every state.
        let mut block_bits = vec![0u64; palette.block_count() * words];
        for (t, tag) in names.iter().enumerate() {
            for b in &block_tags[tag] {
                if let Some(bi) = palette.block_id(b) {
                    block_bits[bi as usize * words + t / 64] |= 1 << (t % 64);
                }
            }
        }
        let block_of = palette.block_of().to_vec();
        let mut bits = vec![0u64; block_of.len() * words];
        let mut air = vec![false; block_of.len()];
        for (i, &b) in block_of.iter().enumerate() {
            bits[i * words..(i + 1) * words].copy_from_slice(&block_bits[b as usize * words..(b as usize + 1) * words]);
            air[i] = matches!(palette.block_name(b), "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air");
        }
        let fluid_of = palette.fluid_of().to_vec();
        let tag_of = |name: &str| names.binary_search_by(|n| n.as_str().cmp(name)).ok();
        let motion_tag = tag_of("minecraft:blocks_motion_in_heightmap");
        let no_leaves_tag = tag_of("minecraft:blocks_motion_in_heightmap_no_leaves");
        let has = |s: usize, t: Option<usize>| t.is_some_and(|t| bits[s * words + t / 64] & (1 << (t % 64)) != 0);
        let n = block_of.len();
        let motion: Vec<bool> = (0..n).map(|s| has(s, motion_tag)).collect();
        let no_leaves: Vec<bool> = (0..n).map(|s| has(s, no_leaves_tag)).collect();
        let fluid_nonempty: Vec<bool> = fluid_of.iter().map(|&f| f != Fluid::Empty).collect();
        let opaque = heightmap::opaque_masks(&air, &fluid_nonempty, &motion, &no_leaves);
        let shapes = super::shape::palette_shapes(palette);
        let blocks = &rine_data::init().blocks;
        let mut pal_to_global = vec![u16::MAX; n];
        let mut global_to_pal = HashMap::with_capacity(n);
        for (i, state_str) in palette.states().iter().enumerate() {
            if let Some(gid) = blocks.parse_state(state_str) {
                pal_to_global[i] = gid;
                global_to_pal.entry(gid).or_insert(i as u16);
            }
        }
        Tags { names, words, bits, air, block_of, fluid_of, opaque, shapes, pal_to_global, global_to_pal, veg: Default::default() }
    }

    /// Tag id for a tag name, if the bundle has it.
    pub fn id(&self, name: &str) -> Option<u16> {
        self.names.binary_search_by(|n| n.as_str().cmp(name)).ok().map(|i| i as u16)
    }

    #[inline]
    pub fn has(&self, blk: u16, tag: u16) -> bool {
        let t = tag as usize;
        self.bits[blk as usize * self.words + t / 64] & (1 << (t % 64)) != 0
    }

    #[inline]
    pub fn is_air(&self, blk: u16) -> bool {
        self.air[blk as usize]
    }

    /// `Heightmap.Types.isOpaque` of a palette state.
    #[inline]
    pub fn is_opaque(&self, blk: u16, kind: Kind) -> bool {
        self.opaque[blk as usize] & kind.bit() != 0
    }

    /// Combined `Kind::bit()` mask for `blk`.
    #[inline]
    pub fn opaque_mask(&self, blk: u16) -> u8 {
        self.opaque[blk as usize]
    }

    /// `BlockState.is(block)` for a block index (`Palette::block`).
    #[inline]
    pub fn is_block(&self, blk: u16, block: u16) -> bool {
        self.block_of[blk as usize] == block
    }

    /// Block index of a palette state.
    #[inline]
    pub fn block_of(&self, blk: u16) -> u16 {
        self.block_of[blk as usize]
    }

    /// `FluidState.getType()` of a palette state.
    #[inline]
    pub fn fluid(&self, blk: u16) -> Fluid {
        self.fluid_of[blk as usize]
    }

    /// `BlockState.withPropertiesOf(existing)` (`CopyPropertiesProvider.getState`).
    /// Copies every shared property value from `existing` onto `src` without heap allocations.
    #[inline]
    pub fn with_properties_of(&self, src: u16, existing: u16) -> u16 {
        let src_g = self.pal_to_global[src as usize];
        let ext_g = self.pal_to_global[existing as usize];
        if src_g == u16::MAX || ext_g == u16::MAX {
            return src;
        }
        let blocks = &rine_data::init().blocks;
        let ext_block = blocks.block_of(ext_g);
        let mut cur = src_g;
        for prop in &ext_block.props {
            if let Some(val) = blocks.get_prop(ext_g, &prop.name) {
                if let Some(next) = blocks.with_prop(cur, &prop.name, val) {
                    cur = next;
                }
            }
        }
        self.global_to_pal.get(&cur).copied().unwrap_or(src)
    }

    /// Global `rine_data` block state id of a palette state, if known.
    #[inline]
    pub fn global_state(&self, blk: u16) -> Option<u16> {
        let g = self.pal_to_global[blk as usize];
        if g == u16::MAX { None } else { Some(g) }
    }

    /// Palette index for a `rine_data` global block state id, defaulting to `0` (`minecraft:air`).
    #[inline]
    pub fn pal_of_global(&self, global: u16) -> u16 {
        self.global_to_pal.get(&global).copied().unwrap_or(0)
    }

    #[inline]
    pub fn face_full(&self, state: u16, face: usize) -> bool {
        self.shapes[state as usize][0] & (1 << face) != 0
    }

    #[inline]
    pub fn sturdy(&self, state: u16, face: usize) -> bool {
        self.shapes[state as usize][1] & (1 << face) != 0
    }

    #[inline]
    pub fn full_collision(&self, state: u16) -> bool {
        self.shapes[state as usize][0] & 64 != 0
    }

    #[inline]
    pub fn solid(&self, state: u16) -> bool {
        self.shapes[state as usize][1] & 64 != 0
    }

    #[inline]
    pub fn replaceable(&self, state: u16) -> bool {
        self.shapes[state as usize][0] & 128 != 0
    }

    pub fn solid_render(&self, state: u16) -> bool {
        self.shapes[state as usize][2] & 1 != 0
    }

    pub fn liquid(&self, state: u16) -> bool {
        self.shapes[state as usize][2] & 2 != 0
    }

    pub fn collision_full_up(&self, state: u16) -> bool {
        self.shapes[state as usize][2] & 4 != 0
    }

    pub fn sturdy_down_center(&self, state: u16) -> bool {
        self.shapes[state as usize][2] & 8 != 0
    }

    pub fn fluid_full(&self, state: u16) -> bool {
        self.shapes[state as usize][2] & 16 != 0
    }

    pub(crate) fn snowy(&self, state: u16) -> Option<u16> {
        self.veg.snowy[state as usize]
    }

    #[inline]
    pub(super) fn face_occluding(&self, state: u16, face: usize) -> bool {
        self.shapes[state as usize][3] & (1 << face) != 0
    }

    #[inline]
    pub(super) fn collision_top(&self, state: u16) -> bool {
        self.shapes[state as usize][3] & 64 != 0
    }
}

pub type Pos = (i32, i32, i32);
pub type BlockWrite = (i32, i32, i32, u16, Option<u32>);
pub(crate) type ChunkBlockEntities = std::collections::BTreeMap<Pos, super::block_entity::BlockEntity>;
pub(crate) type WindowBlockEntities = [ChunkBlockEntities; 9];
pub type GeneratedEntity = ((f64, f64, f64), Vec<u8>);
pub(crate) type WindowEntities = [Vec<GeneratedEntity>; 9];

/// Deferred effects emitted by a FEATURES pass, in emission order within each list.
#[derive(Default)]
pub struct DecorationEffects {
    /// Block identities are represented by their palette state.
    pub block_ticks: Vec<(Pos, u16)>,
    /// Fluid identities retain the source/flowing distinction.
    pub fluid_ticks: Vec<(Pos, Fluid)>,
    pub post_processing: Vec<Pos>,
}

/// Live placement performs each write immediately, including its neighbor updates.
pub trait LiveRegion {
    fn block(&self, pos: Pos) -> u16;
    fn set(&mut self, pos: Pos, state: u16, flags: u32) -> bool;
    fn destroy(&mut self, pos: Pos);
    fn schedule(&mut self, pos: Pos, state: u16);
    fn raw_brightness(&self, _pos: Pos) -> u8 {
        15
    }
    fn set_block_entity(&mut self, _pos: Pos, _type_id: &str, _data: &super::block_entity::BlockEntityData) {}
    fn height_of(&self, _kind: Kind, _x: i32, _z: i32) -> Option<i32> {
        None
    }
    fn biome_name(&self, _pos: Pos) -> Option<&str> {
        None
    }
    fn is_unobstructed(&self, _pos: Pos) -> bool {
        true
    }
    fn world_seed(&self) -> i64 {
        0
    }
}

struct DecorationBiomes<'a> {
    overworld: &'a Overworld,
    quarts: [&'a [u16]; 9],
}

pub(crate) struct ChunkHeights {
    pub(crate) wg: [Arc<[i32; 512]>; 9],
    pub(crate) fin: [Box<[i32; 1024]>; 9],
}

/// Mutable 3x3 chunk region around the chunk being decorated.
pub struct Region<'a> {
    pub tags: &'a Tags,
    live: Option<&'a mut dyn LiveRegion>,
    level_random: Option<super::rng::WorldgenRng>,
    effects: DecorationEffects,
    pub(crate) block_entities: WindowBlockEntities,
    entities: WindowEntities,
    /// `placed_in_biome[biome][placed]`: `Biome.hasFeature` over the biome's full feature lists.
    placed_in_biome: &'a [Vec<bool>],
    placed_biome_mask: &'a [[u128; 2]],
    present_biomes: [u128; 2],
    present_biomes_complete: bool,
    uniform_biome: Option<u16>,
    /// `None` for the grower views (`grower_region`), which have no overworld biomes.
    biomes: Option<DecorationBiomes<'a>>,
    min_y: i32,
    height: i32,
    cx: i32,
    cz: i32,
    /// Nine chunks in raster order: index `(dz + 1) * 3 + (dx + 1)`.
    blocks: [Vec<u16>; 9],
    heights: Option<ChunkHeights>,
    max_ocean_floor_wg: i32,
    /// Ordered writes since `start_log`. A missing flag uses the caller's update flags.
    log: Option<Vec<BlockWrite>>,
    pub(crate) run_stack: Vec<((i32, i32, i32), usize)>,
    pub(crate) run_out: Vec<(i32, i32, i32)>,
}

impl<'a> Region<'a> {
    pub fn live(tags: &'a Tags, min_y: i32, height: i32, live: &'a mut dyn LiveRegion) -> Self {
        Self {
            tags, live: Some(live), level_random: None, effects: DecorationEffects::default(), block_entities: Default::default(), entities: Default::default(), min_y, height, cx: 0, cz: 0,
            placed_in_biome: &[], placed_biome_mask: &[], present_biomes: [0; 2], present_biomes_complete: false, uniform_biome: None, biomes: None, blocks: std::array::from_fn(|_| Vec::new()),
            heights: None, max_ocean_floor_wg: i32::MAX, log: None, run_stack: Vec::new(), run_out: Vec::new(),
        }
    }

    pub(crate) fn set_level_random(&mut self, rng: super::rng::WorldgenRng) {
        self.level_random = Some(rng);
    }

    pub(crate) fn level_next_bool(&mut self, rng: &mut super::rng::WorldgenRng) -> bool {
        self.level_random.as_mut().unwrap_or(rng).next_bool()
    }

    pub fn write(&mut self, (x, y, z): Pos, state: u16, flags: u32) -> bool {
        if self.outside_build_height(y) {
            return false;
        }
        match self.live.as_mut() {
            Some(live) => live.set((x, y, z), state, flags),
            None => self.set_chunk_block(x, y, z, state, Some(flags)),
        }
    }

    pub fn destroy(&mut self, pos: Pos, air: u16) {
        if let Some(live) = self.live.as_mut() {
            live.destroy(pos);
        } else if !self.is_air(pos.0, pos.1, pos.2) {
            self.write(pos, air, 3);
        }
    }

    pub fn schedule(&mut self, pos: Pos, state: u16) {
        if let Some(live) = self.live.as_mut() {
            live.schedule(pos, state);
        } else if !self.outside_build_height(pos.1) && self.ensure_can_write(pos.0, pos.1, pos.2) {
            self.effects.block_ticks.push((pos, state));
        }
    }

    pub fn take_effects(&mut self) -> DecorationEffects {
        std::mem::take(&mut self.effects)
    }

    pub(super) fn mark_post_process(&mut self, pos: Pos) {
        if self.slot(pos.0, pos.1, pos.2).is_some() {
            self.effects.post_processing.push(pos);
        }
    }

    pub(super) fn schedule_fluid(&mut self, pos: Pos, fluid: Fluid) {
        if self.slot(pos.0, pos.1, pos.2).is_some() {
            self.effects.fluid_ticks.push((pos, fluid));
        }
    }

    pub(crate) fn world_seed(&self) -> i64 {
        if let Some(live) = self.live.as_ref() {
            return live.world_seed();
        }
        self.biomes.as_ref().map_or(0, |b| b.overworld.seed())
    }

    pub(super) fn mark_above(&mut self, (x, y, z): Pos) {
        for py in y + 1..=y + 2 {
            if self.is_air(x, py, z) {
                break;
            }
            self.mark_post_process((x, py, z));
        }
    }

    pub(crate) fn has_scheduled(&self, pos: Pos, state: u16) -> bool {
        let block = self.tags.block_of(state);
        self.effects.block_ticks.iter().any(|&(p, s)| p == pos && self.tags.is_block(s, block))
    }

    pub(crate) fn schedule_once(&mut self, pos: Pos, state: u16) {
        if !self.has_scheduled(pos, state) {
            self.schedule(pos, state);
        }
    }

    pub(crate) fn record_block_entity(&mut self, pos: Pos, type_id: &str, data: super::block_entity::BlockEntityData) {
        if let Some(live) = self.live.as_mut() {
            live.set_block_entity(pos, type_id, &data);
            return;
        }
        if let Some((chunk, _)) = self.slot(pos.0, pos.1, pos.2) {
            self.block_entities[chunk].insert(pos, super::block_entity::BlockEntity {
                pos, type_id: type_id.into(), data,
            });
        }
    }

    /// A region for single-feature placement on the live world (saplings): `blocks` are the nine chunks in
    /// raster order, the caller fills the cells it needs and leaves the rest as air (palette id 0 in the live
    /// palette). Heightmaps are not primed: tree placement reads no heights.
    pub fn for_growers(tags: &'a Tags, min_y: i32, height: i32, cx: i32, cz: i32, blocks: Vec<Vec<u16>>) -> Self {
        assert_eq!(blocks.len(), 9, "region needs the 3x3 chunks");
        let n = (height as usize) * 256;
        assert!(blocks.iter().all(|b| b.len() == n), "chunk arrays must be full height");
        static ZERO_WG: std::sync::OnceLock<Arc<[i32; 512]>> = std::sync::OnceLock::new();
        let zero_wg = ZERO_WG.get_or_init(|| Arc::new([0i32; 512]));
        let blocks: [Vec<u16>; 9] = blocks.try_into().map_err(|_| ()).expect("region needs the 3x3 chunks");
        Region {
            tags,
            live: None,
            level_random: None,
            effects: DecorationEffects::default(),
            block_entities: Default::default(),
            entities: Default::default(),
            placed_in_biome: &[],
            placed_biome_mask: &[],
            present_biomes: [0; 2],
            present_biomes_complete: false,
            uniform_biome: None,
            biomes: None,
            min_y,
            height,
            cx,
            cz,
            blocks,
            heights: Some(ChunkHeights {
                wg: std::array::from_fn(|_| Arc::clone(zero_wg)),
                fin: std::array::from_fn(|_| Box::new([0i32; 1024])),
            }),
            max_ocean_floor_wg: i32::MAX,
            log: None,
            run_stack: Vec::new(),
            run_out: Vec::new(),
        }
    }

    /// Starts recording every block write (`set_block` and `set_block_in_section`) in order.
    pub fn start_log(&mut self) {
        self.log = Some(Vec::new());
    }

    /// Stops recording and returns the writes in the order they happened.
    pub fn take_log(&mut self) -> Vec<BlockWrite> {
        self.log.take().unwrap_or_default()
    }

    /// Takes ownership of the nine chunk block buffers until decoration returns them.
    #[cfg(test)]
    pub(crate) fn new(
        tags: &'a Tags,
        placed_in_biome: &'a [Vec<bool>],
        overworld: &'a Overworld,
        min_y: i32,
        height: i32,
        cx: i32,
        cz: i32,
        chunks: &'a mut [ChunkBlocks],
        wg: &[WgHeights],
        fin: Vec<i32>,
    ) -> Self {
        assert_eq!(wg.len(), 9, "region needs the 3x3 worldgen heights");
        let wg_packed: [Arc<[i32; 512]>; 9] = std::array::from_fn(|i| {
            let mut arr = [0i32; 512];
            arr[..256].copy_from_slice(&wg[i][0]);
            arr[256..512].copy_from_slice(&wg[i][1]);
            Arc::new(arr)
        });
        let fin_packed = if fin.is_empty() {
            None
        } else {
            Some(std::array::from_fn(|i| {
                let mut arr = Box::new([0i32; 1024]);
                arr.copy_from_slice(&fin[i * 1024..(i + 1) * 1024]);
                arr
            }))
        };
        Self::new_packed(tags, placed_in_biome, &[], [0; 2], false, i32::MAX, overworld, min_y, height, cx, cz, chunks, wg_packed, fin_packed, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_packed(
        tags: &'a Tags,
        placed_in_biome: &'a [Vec<bool>],
        placed_biome_mask: &'a [[u128; 2]],
        present_biomes: [u128; 2],
        all_biomes_in_mask: bool,
        max_ocean_floor_wg: i32,
        overworld: &'a Overworld,
        min_y: i32,
        height: i32,
        cx: i32,
        cz: i32,
        chunks: &'a mut [ChunkBlocks],
        wg: [Arc<[i32; 512]>; 9],
        fin: Option<[Box<[i32; 1024]>; 9]>,
        entities: Option<&mut WindowEntities>,
    ) -> Self {
        assert_eq!(chunks.len(), 9, "region needs the 3x3 chunks");
        let blocks: [Vec<u16>; 9] = std::array::from_fn(|i| std::mem::take(&mut chunks[i].blocks));
        let fin = fin.unwrap_or_else(|| {
            std::array::from_fn(|i| heightmap::prime_final_heights(&blocks[i], tags, min_y, height))
        });
        let uniform_biome = if all_biomes_in_mask && present_biomes[0].count_ones() + present_biomes[1].count_ones() == 1 {
            if present_biomes[0] != 0 {
                Some(present_biomes[0].trailing_zeros() as u16)
            } else {
                Some(128 + present_biomes[1].trailing_zeros() as u16)
            }
        } else {
            None
        };
        let (mut run_stack, mut run_out) = RUN_SCRATCH_POOL
            .try_with(|p| p.borrow_mut().pop())
            .ok()
            .flatten()
            .unwrap_or_default();
        run_stack.clear();
        run_out.clear();
        let quarts = std::array::from_fn(|i| chunks[i].biomes.as_slice());
        let biomes = Some(DecorationBiomes { overworld, quarts });
        Region {
            tags,
            live: None,
            level_random: None,
            effects: DecorationEffects::default(),
            block_entities: Default::default(),
            entities: entities.map(std::mem::take).unwrap_or_default(),
            placed_in_biome,
            placed_biome_mask,
            present_biomes,
            present_biomes_complete: all_biomes_in_mask && (present_biomes[0] | present_biomes[1]) != 0,
            uniform_biome,
            biomes,
            min_y,
            height,
            cx,
            cz,
            blocks,
            heights: Some(ChunkHeights { wg, fin }),
            max_ocean_floor_wg,
            log: None,
            run_stack,
            run_out,
        }
    }

    pub(crate) fn take_final_heights_packed(&mut self) -> Option<[Box<[i32; 1024]>; 9]> {
        self.heights.take().map(|h| h.fin)
    }

    #[cfg(test)]
    pub(crate) fn fill_wg_heights(&mut self, height: i32) {
        if let Some(h) = self.heights.as_mut() {
            let filled = Arc::new([height; 512]);
            for w in &mut h.wg {
                *w = Arc::clone(&filled);
            }
        }
    }

    /// Consumes the region and returns the nine (mutated) block arrays in raster order.
    pub fn into_blocks(self) -> Vec<Vec<u16>> {
        self.blocks.into_iter().collect()
    }

    pub(crate) fn finish_window(
        mut self,
        block_entities: &mut WindowBlockEntities,
        entities: Option<&mut WindowEntities>,
        final_heights: &mut Option<[Box<[i32; 1024]>; 9]>,
    ) -> (DecorationEffects, [Vec<u16>; 9]) {
        let effects = self.take_effects();
        *block_entities = std::mem::take(&mut self.block_entities);
        if let Some(ents) = entities {
            *ents = std::mem::take(&mut self.entities);
        }
        *final_heights = self.take_final_heights_packed();
        (effects, self.into_blocks_array())
    }

    pub(crate) fn into_blocks_array(mut self) -> [Vec<u16>; 9] {
        if self.run_stack.capacity() > 0 || self.run_out.capacity() > 0 {
            let mut rs = std::mem::take(&mut self.run_stack);
            let mut ro = std::mem::take(&mut self.run_out);
            rs.clear();
            ro.clear();
            let _ = RUN_SCRATCH_POOL.try_with(|p| {
                let mut p = p.borrow_mut();
                if p.len() < 4 {
                    p.push((rs, ro));
                }
            });
        }
        self.blocks
    }

    #[inline]
    pub fn min_y(&self) -> i32 {
        self.min_y
    }

    #[inline]
    pub fn height(&self) -> i32 {
        self.height
    }

    /// `WorldGenerationContext.getMinGenY()`: clamped noise min Y (equals `min_y` for flat/live).
    #[inline]
    pub fn min_gen_y(&self) -> i32 {
        self.biomes.as_ref().map_or(self.min_y, |b| b.overworld.noise_min_y())
    }

    /// `WorldGenerationContext.getGenDepth()`: clamped noise height (falls back to `height` for flat worlds where `noise_height == 0`).
    #[inline]
    pub fn gen_depth(&self) -> i32 {
        self.biomes.as_ref().map_or(self.height, |b| {
            let nh = b.overworld.noise_height();
            if nh > 0 { nh } else { self.height }
        })
    }

    /// `WorldGenerationContext.seaLevel()`.
    #[inline]
    pub fn sea_level(&self) -> i32 {
        self.biomes.as_ref().map_or(63, |b| b.overworld.sea_level())
    }

    #[inline]
    pub fn max_y(&self) -> i32 {
        self.min_y + self.height - 1
    }

    #[inline]
    pub fn outside_build_height(&self, y: i32) -> bool {
        y < self.min_y || y >= self.min_y + self.height
    }

    /// `WorldGenRegion.ensureCanWrite` for the FEATURES step (write radius 1).
    #[inline]
    pub fn is_live(&self) -> bool {
        self.live.is_some()
    }

    #[inline]
    pub(crate) fn has_primed_heights(&self) -> bool {
        self.biomes.is_some() && self.heights.is_some()
    }

    #[inline]
    pub fn bounds_xz(&self) -> (i32, i32, i32, i32) {
        (
            (self.cx - 1) * 16,
            (self.cx + 1) * 16 + 15,
            (self.cz - 1) * 16,
            (self.cz + 1) * 16 + 15,
        )
    }

    #[inline]
    pub(crate) fn chunk_coords(&self) -> (i32, i32) {
        (self.cx, self.cz)
    }

    #[inline]
    pub(crate) fn block_at_slot(&self, c: usize, idx: usize) -> u16 {
        self.blocks[c][idx]
    }

    #[inline]
    pub(crate) fn set_block_at_slot(&mut self, c: usize, idx: usize, pos: Pos, blk: u16) {
        let old = self.blocks[c][idx];
        self.remove_replaced_entity(c, pos, old, blk);
        self.blocks[c][idx] = blk;
        if let Some(log) = self.log.as_mut() {
            log.push((pos.0, pos.1, pos.2, blk, None));
        }
    }

    #[inline]
    pub fn is_adjacent_to_air(&self, x: i32, y: i32, z: i32) -> bool {
        if self.live.is_none() {
            if let Some((c, i)) = self.slot(x, y, z) {
                return self.is_adjacent_to_air_at(c, i, x, y, z);
            }
        }
        self.is_air(x, y - 1, z)
            || self.is_air(x, y + 1, z)
            || self.is_air(x, y, z - 1)
            || self.is_air(x, y, z + 1)
            || self.is_air(x - 1, y, z)
            || self.is_air(x + 1, y, z)
    }

    #[inline]
    pub(crate) fn is_adjacent_to_air_at(&self, c: usize, i: usize, x: i32, y: i32, z: i32) -> bool {
        let lx = x & 15;
        let lz = z & 15;
        if (1..=14).contains(&lx) && (1..=14).contains(&lz) && y > self.min_y && y < self.min_y + self.height - 1 {
            let b = &self.blocks[c];
            let t = self.tags;
            return t.is_air(b[i - 256])
                || t.is_air(b[i + 256])
                || t.is_air(b[i - 16])
                || t.is_air(b[i + 16])
                || t.is_air(b[i - 1])
                || t.is_air(b[i + 1]);
        }
        self.is_air(x, y - 1, z)
            || self.is_air(x, y + 1, z)
            || self.is_air(x, y, z - 1)
            || self.is_air(x, y, z + 1)
            || self.is_air(x - 1, y, z)
            || self.is_air(x + 1, y, z)
    }

    #[inline]
    pub(crate) fn present_biomes_for_chunk(&self, origin_x: i32, origin_z: i32) -> Option<(&Overworld, [u128; 2])> {
        if !self.present_biomes_complete
            || !self.in_biome_interior(origin_x, origin_z)
            || !self.in_biome_interior(origin_x + 15, origin_z + 15)
        {
            return None;
        }
        self.biomes.as_ref().map(|b| (b.overworld, self.present_biomes))
    }

    #[inline]
    pub(crate) fn max_ocean_floor_wg(&self) -> i32 {
        self.max_ocean_floor_wg
    }

    #[inline]
    pub(crate) fn interior_slot(&self, x: i32, y: i32, z: i32) -> Option<(usize, usize)> {
        let lx = x & 15;
        let lz = z & 15;
        if (1..=14).contains(&lx) && (1..=14).contains(&lz) && y > self.min_y && y < self.min_y + self.height - 1 {
            self.slot(x, y, z)
        } else {
            None
        }
    }

    #[inline]
    pub(crate) fn column_slot(&self, x: i32, z: i32) -> Option<(usize, usize)> {
        self.chunk_index(x, z).map(|c| (c, ((z & 15) * 16 + (x & 15)) as usize))
    }

    #[inline]
    pub fn ensure_can_write(&self, x: i32, _y: i32, z: i32) -> bool {
        self.live.is_some() || self.chunk_index(x, z).is_some()
    }

    #[inline]
    fn chunk_index(&self, x: i32, z: i32) -> Option<usize> {
        let dx = ((x >> 4) - self.cx + 1) as u32;
        let dz = ((z >> 4) - self.cz + 1) as u32;
        if dx < 3 && dz < 3 {
            Some((dz * 3 + dx) as usize)
        } else {
            None
        }
    }

    #[inline]
    fn slot(&self, x: i32, y: i32, z: i32) -> Option<(usize, usize)> {
        let c = self.chunk_index(x, z)?;
        let rel_y = (y - self.min_y) as u32;
        if rel_y < self.height as u32 {
            Some((c, ((rel_y as usize) * 16 + (z & 15) as usize) * 16 + (x & 15) as usize))
        } else {
            None
        }
    }

    /// Block palette index at a position inside the region. Outside the build height vanilla returns
    /// `VOID_AIR`; the palette id 0 (air) stands in for it, which every ported check treats the same.
    #[inline]
    pub fn get_block(&self, x: i32, y: i32, z: i32) -> u16 {
        if let Some(live) = self.live.as_ref() {
            return live.block((x, y, z));
        }
        match self.slot(x, y, z) {
            Some((c, i)) => self.blocks[c][i],
            None => 0,
        }
    }

    /// `WorldGenRegion.setBlock` for the FEATURES step: writes when the position is inside the region
    /// and build height, otherwise the write is dropped and `false` is returned. The final heightmaps of
    /// the chunk are updated as `ProtoChunk.setBlockState` does (`Heightmap.update`).
    #[inline]
    pub fn set_block(&mut self, x: i32, y: i32, z: i32, blk: u16) -> bool {
        if self.live.is_some() {
            return self.write((x, y, z), blk, 2);
        }
        self.set_chunk_block(x, y, z, blk, None)
    }

    #[inline]
    fn set_chunk_block(&mut self, x: i32, y: i32, z: i32, blk: u16, flags: Option<u32>) -> bool {
        match self.slot(x, y, z) {
            Some((c, i)) => {
                let old = self.blocks[c][i];
                self.blocks[c][i] = blk;
                if old != blk {
                    self.remove_replaced_entity(c, (x, y, z), old, blk);
                    if self.tags.opaque_mask(old) != self.tags.opaque_mask(blk) {
                        self.update_heights(c, x, y, z, blk);
                    }
                }
                if let Some(log) = self.log.as_mut() {
                    log.push((x, y, z, blk, flags));
                }
                true
            }
            None => false,
        }
    }

    #[inline]
    fn remove_replaced_entity(&mut self, chunk: usize, pos: Pos, old: u16, new: u16) {
        let entities = &mut self.block_entities[chunk];
        if !entities.is_empty() && self.tags.block_of(old) != self.tags.block_of(new) {
            entities.remove(&pos);
        }
    }

    /// `Heightmap.update` of the four final types for a block that became `blk` at `(x, y, z)` in chunk `c`.
    fn update_heights(&mut self, c: usize, x: i32, y: i32, z: i32, blk: u16) {
        let Some(h) = self.heights.as_mut() else { return };
        let fin = &mut h.fin[c];
        let col = ((z & 15) * 16 + (x & 15)) as usize;
        let (xl, zl) = ((x & 15) as usize, (z & 15) as usize);
        let mask = self.tags.opaque_mask(blk);
        let block_col = &self.blocks[c];
        for (t, &kind) in FINAL.iter().enumerate() {
            let idx = t * 256 + col;
            let first = fin[idx];
            if y <= first - 2 {
                continue;
            }
            if (mask & kind.bit()) != 0 {
                if y >= first {
                    fin[idx] = y + 1;
                }
            } else if first - 1 == y {
                fin[idx] = heightmap::update_column_down(block_col, self.tags, kind, self.min_y, xl, y, zl);
            }
        }
    }

    /// `isAir()` of the block at a position. Outside the build height vanilla reads `VOID_AIR`, which is air.
    #[inline]
    pub fn is_air(&self, x: i32, y: i32, z: i32) -> bool {
        if let Some(live) = self.live.as_ref() {
            return self.tags.is_air(live.block((x, y, z)));
        }
        match self.slot(x, y, z) {
            Some((c, i)) => self.tags.is_air(self.blocks[c][i]),
            None => self.outside_build_height(y) && self.chunk_index(x, z).is_some(),
        }
    }

    /// `LevelChunkSection.setBlockState(..., false)` via a bulk section: writes the block only, no heightmap
    /// update (`BulkSectionAccess` in `OreFeature`).
    #[inline]
    pub fn set_block_in_section(&mut self, x: i32, y: i32, z: i32, blk: u16) {
        if self.live.is_some() {
            self.write((x, y, z), blk, 2);
            return;
        }
        let (c, i) = self.slot(x, y, z).expect("write outside the 3x3 region or build height");
        self.remove_replaced_entity(c, (x, y, z), self.blocks[c][i], blk);
        self.blocks[c][i] = blk;
        if let Some(log) = self.log.as_mut() {
            log.push((x, y, z, blk, None));
        }
    }

    /// `WorldGenRegion.getHeight(kind, x, z)`: the first-available height of the column (top + 1).
    #[inline]
    pub fn height_of(&self, kind: Kind, x: i32, z: i32) -> i32 {
        if let Some(live) = self.live.as_ref() {
            if let Some(h) = live.height_of(kind, x, z) {
                return h;
            }
            let bit = kind.bit();
            for y in (self.min_y..self.min_y + self.height).rev() {
                if (self.tags.opaque_mask(live.block((x, y, z))) & bit) != 0 {
                    return y + 1;
                }
            }
            return self.min_y;
        }
        let c = self.chunk_index(x, z).expect("height outside the 3x3 region");
        let col = ((z & 15) * 16 + (x & 15)) as usize;
        let h = self.heights.as_ref().expect("chunk heights");
        match kind.final_index() {
            Some(t) => h.fin[c][t * 256 + col],
            None => {
                let off = if kind == Kind::WorldSurfaceWg { 0 } else { 256 };
                h.wg[c][off + col]
            }
        }
    }

    /// `WorldGenRegion.getHeight(OCEAN_FLOOR_WG, x, z)` (first-available height).
    #[inline]
    pub fn ocean_floor_wg(&self, x: i32, z: i32) -> i32 {
        self.height_of(Kind::OceanFloorWg, x, z)
    }

    #[inline]
    fn in_biome_interior(&self, x: i32, z: i32) -> bool {
        ((x.wrapping_sub(self.cx * 16 - 14)) as u32) <= 43
            && ((z.wrapping_sub(self.cz * 16 - 14)) as u32) <= 43
    }

    /// `level.getBiome(pos).hasFeature(top)`.
    pub fn biome_has_feature(&self, x: i32, y: i32, z: i32, placed: usize) -> bool {
        if self.biomes.is_some() && placed < self.placed_biome_mask.len() && self.in_biome_interior(x, z) {
            let m = self.placed_biome_mask[placed];
            if ((self.present_biomes[0] & !m[0]) | (self.present_biomes[1] & !m[1])) == 0 {
                return true;
            }
            if ((self.present_biomes[0] & m[0]) | (self.present_biomes[1] & m[1])) == 0 {
                return false;
            }
        }
        self.biome_at(x, y, z).is_some_and(|(_, biome)| self.placed_in_biome[biome as usize][placed])
    }

    #[inline]
    pub(crate) fn biome_at(&self, x: i32, y: i32, z: i32) -> Option<(&Overworld, u16)> {
        let b = self.biomes.as_ref()?;
        if let Some(ub) = self.uniform_biome {
            if self.in_biome_interior(x, z) {
                return Some((b.overworld, ub));
            }
        }
        let px = (x - 2) >> 2;
        let pz = (z - 2) >> 2;
        let dx0 = (px >> 2) - self.cx + 1;
        let dx1 = ((px + 1) >> 2) - self.cx + 1;
        let dz0 = (pz >> 2) - self.cz + 1;
        let dz1 = ((pz + 1) >> 2) - self.cz + 1;
        if (dx0 as u32) < 3 && (dx1 as u32) < 3 && (dz0 as u32) < 3 && (dz1 as u32) < 3 {
            let py = (y - 2) >> 2;
            let min_qy = self.min_y >> 2;
            let max_ly = (self.height >> 2) - 1;
            let ly0 = (py - min_qy).clamp(0, max_ly) as usize;
            let ly1 = (py + 1 - min_qy).clamp(0, max_ly) as usize;
            let c00 = b.quarts[(dz0 * 3 + dx0) as usize];
            let c10 = b.quarts[(dz0 * 3 + dx1) as usize];
            let c01 = b.quarts[(dz1 * 3 + dx0) as usize];
            let c11 = b.quarts[(dz1 * 3 + dx1) as usize];
            let ix0 = (px & 3) as usize;
            let ix1 = ((px + 1) & 3) as usize;
            let iz0 = (pz & 3) as usize;
            let iz1 = ((pz + 1) & 3) as usize;
            let idx = |iy: usize, ix: usize, iz: usize| (iy * 4 + iz) * 4 + ix;
            let v = c00[idx(ly0, ix0, iz0)];
            if c00[idx(ly1, ix0, iz0)] == v
                && c10[idx(ly0, ix1, iz0)] == v
                && c10[idx(ly1, ix1, iz0)] == v
                && c01[idx(ly0, ix0, iz1)] == v
                && c01[idx(ly1, ix0, iz1)] == v
                && c11[idx(ly0, ix1, iz1)] == v
                && c11[idx(ly1, ix1, iz1)] == v
            {
                return Some((b.overworld, v));
            }
        }
        let (qx, qy, qz) = b.overworld.biome_quart(x, y, z);
        let chunk = self.chunk_index(qx * 4, qz * 4)?;
        let local_y = (qy - (self.min_y >> 2)).clamp(0, (self.height >> 2) - 1);
        let index = ((local_y * 4 + (qz & 3)) * 4 + (qx & 3)) as usize;
        Some((b.overworld, b.quarts[chunk][index]))
    }

    // FEATURES precedes INITIALIZE_LIGHT. The visible block light is zero and the
    // uninitialized Overworld sky light is 15 (SkyLightSectionStorage.getLightValue).
    pub(crate) fn feature_raw_brightness(&self, pos: Pos) -> u8 {
        self.live.as_ref().map_or(15, |live| live.raw_brightness(pos))

    }

    pub(super) fn should_freeze_water(&self, p: Pos, water: u16) -> bool {
        let (x, y, z) = p;
        let state = self.get_block(x, y, z);
        !self.outside_build_height(y) && self.tags.is_block(state, water) && self.tags.fluid(state) == Fluid::Water
            && self.biome_at(x, y, z).is_some_and(|(o, biome)| o.biome_temperature(biome, x, y, z) < 0.15)
    }

    pub(crate) fn record_entity(&mut self, pos: (f64, f64, f64), nbt_bytes: Vec<u8>) {
        if let Some(c) = self.chunk_index(pos.0.floor() as i32, pos.2.floor() as i32) {
            self.entities[c].push((pos, nbt_bytes));
        }
    }

    pub(crate) fn overworld(&self) -> Option<&Overworld> {
        self.biomes.as_ref().map(|b| b.overworld)
    }

    /// Biome resource name (e.g. `"minecraft:plains"`) at `(x, y, z)`, if known.
    #[inline]
    pub fn biome_name_at(&self, x: i32, y: i32, z: i32) -> Option<&str> {
        if let Some(live) = self.live.as_ref() {
            return live.biome_name((x, y, z));
        }
        self.biome_at(x, y, z)
            .map(|(ow, idx)| ow.biome_names()[idx as usize].as_str())
    }

    /// `CollisionGetter.isUnobstructed(null, Shapes.block().move(pos))`.
    #[inline]
    pub fn is_unobstructed(&self, x: i32, y: i32, z: i32) -> bool {
        self.live.as_ref().map_or(true, |live| live.is_unobstructed((x, y, z)))
    }
}
