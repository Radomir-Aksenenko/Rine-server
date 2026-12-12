//! Chunk lighting matching vanilla 26.3 (`SkyLightEngine`, `BlockLightEngine`,
//! `LightEngine`, `ChunkSkyLightSources`).
//!
//! Supports single-chunk lighting ([`light_chunk`], used as a fast initial pass)
//! and full 3x3 cross-chunk halo lighting ([`light_chunk_with_neighbors`], where
//! light propagates seamlessly up to 14 blocks across chunk borders).
//!
//! Flat cell index `g = sy * 4096 + ((y & 15) << 8) | (z << 4) | x`, where `sy`
//! is the section index (0 = bottom).

use crate::chunk::{full_sky_arc, Chunk, Section, SECTIONS};
use std::sync::Arc;

pub const SECTION_CELLS: usize = 4096;
const VOL: usize = SECTIONS * SECTION_CELLS;

/// Canonical 8-neighbor chunk offset order accepted by [`light_chunk_with_neighbors`].
pub const NB_OFFSETS: [(i32, i32); 8] = [
    (-1, -1), (0, -1), (1, -1),
    (-1,  0),          (1,  0),
    (-1,  1), (0,  1), (1,  1),
];

const HALO: usize = 14;
const HALO_W: usize = 16 + 2 * HALO; // 44
const HALO_STRIDE_Z: usize = 64; // power-of-two stride for division-free flood addressing
const HALO_AREA: usize = 4096; // 64 * 64 per Y row
const HALO_VOL: usize = SECTIONS * 16 * HALO_AREA;

/// Directional full-face occlusion bits for blocks with `useShapeForLightOcclusion`.
const OCC_WEST: u8 = 1 << 0;  // -X
const OCC_EAST: u8 = 1 << 1;  // +X
const OCC_NORTH: u8 = 1 << 2; // -Z
const OCC_SOUTH: u8 = 1 << 3; // +Z
const OCC_DOWN: u8 = 1 << 4;  // -Y
const OCC_UP: u8 = 1 << 5;    // +Y

struct LightScratch {
    absorb: Vec<u8>,
    occ: Vec<u8>,
    sky: Vec<u8>,
    block: Vec<u8>,
    emitters: Vec<(u32, u8)>,
    buckets: [Vec<u32>; 16],
}

impl Default for LightScratch {
    fn default() -> Self {
        Self {
            absorb: vec![0u8; VOL],
            occ: vec![0u8; VOL],
            sky: vec![0u8; VOL],
            block: vec![0u8; VOL],
            emitters: Vec::with_capacity(256),
            buckets: std::array::from_fn(|i| if i >= 2 { Vec::with_capacity(1024) } else { Vec::new() }),
        }
    }
}

impl LightScratch {
    #[inline]
    fn ensure_sections(&mut self, n_sec: usize) {
        let needed = n_sec * SECTION_CELLS;
        if needed > self.absorb.len() {
            self.absorb.resize(needed, 0);
            self.occ.resize(needed, 0);
            self.sky.resize(needed, 0);
            self.block.resize(needed, 0);
        }
    }
}

struct HaloScratch {
    absorb: Vec<u8>,
    occ: Vec<u8>,
    sky: Vec<u8>,
    block: Vec<u8>,
    emitters: Vec<(u32, u8)>,
    buckets: [Vec<u32>; 16],
    out_sec: [u8; SECTION_CELLS],
}

impl Default for HaloScratch {
    fn default() -> Self {
        Self {
            absorb: vec![0u8; HALO_VOL],
            occ: vec![0u8; HALO_VOL],
            sky: vec![0u8; HALO_VOL],
            block: vec![0u8; HALO_VOL],
            emitters: Vec::with_capacity(512),
            buckets: std::array::from_fn(|i| if i >= 2 { Vec::with_capacity(2048) } else { Vec::new() }),
            out_sec: [0u8; SECTION_CELLS],
        }
    }
}

impl HaloScratch {
    #[inline]
    fn ensure_sections(&mut self, n_sec: usize) {
        let needed = n_sec * 16 * HALO_AREA;
        if needed > self.absorb.len() {
            self.absorb.resize(needed, 0);
            self.occ.resize(needed, 0);
            self.sky.resize(needed, 0);
            self.block.resize(needed, 0);
        }
    }
}

/// Returns whether `state` overrides `BlockBehaviour.useShapeForLightOcclusion(state)` to `true`
/// in Vanilla 26.3 (`DaylightDetectorBlock`, `EnchantingTableBlock`, `EndPortalFrameBlock`,
/// `FarmlandBlock`, `LecternBlock`, `PathBlock`, `SculkSensorBlock`/`CalibratedSculkSensorBlock`,
/// `SculkShriekerBlock`, `ShelfBlock`, `SlabBlock`/`WeatheringCopperSlabBlock`, `SnowLayerBlock`,
/// `StairBlock`/`WeatheringCopperStairBlock`, `StonecutterBlock`, `PistonBaseBlock`, `PistonHeadBlock`).
fn state_uses_shape_for_light_occlusion(blocks: &rine_data::blocks::Blocks, state_id: u16, name: &str) -> bool {
    if name.ends_with("_slab") {
        // `SlabBlock.useShapeForLightOcclusion`: `state.getValue(TYPE) != SlabType.DOUBLE`
        return blocks.get_prop(state_id, "type") != Some("double");
    }
    if name == "minecraft:piston" || name == "minecraft:sticky_piston" {
        // `PistonBaseBlock.useShapeForLightOcclusion`: `state.getValue(EXTENDED)`
        return blocks.get_prop(state_id, "extended") == Some("true");
    }
    name.ends_with("_stairs")
        || name.ends_with("_shelf")
        || matches!(
            name,
            "minecraft:snow"
                | "minecraft:farmland"
                | "minecraft:dirt_path"
                | "minecraft:piston_head"
                | "minecraft:daylight_detector"
                | "minecraft:enchanting_table"
                | "minecraft:end_portal_frame"
                | "minecraft:lectern"
                | "minecraft:sculk_sensor"
                | "minecraft:calibrated_sculk_sensor"
                | "minecraft:sculk_shrieker"
                | "minecraft:stonecutter"
        )
}

/// Public query matching Vanilla 26.3 `BlockStateBase.useShapeForLightOcclusion()`.
#[inline]
pub fn uses_shape_for_light_occlusion(state: u16) -> bool {
    let blocks = &rine_data::get().blocks;
    let Some(st) = blocks.states.get(state as usize) else { return false };
    let name = blocks.blocks[st.block as usize].name.as_str();
    state_uses_shape_for_light_occlusion(blocks, state, name)
}

/// Computes the exact 6-bit full-face occlusion mask from a block state's AABB list.
/// A face is occluded iff the union of boxes flush against that face covers 100% of `[0, 1]^2`
/// (matching Vanilla `Shapes.faceShapeOccludes(shape.getFaceShape(dir), Shapes.empty())`).
fn occ_mask_from_boxes(boxes: &[[f32; 6]]) -> u8 {
    if boxes.is_empty() {
        return 0;
    }
    const EPS: f32 = 1e-4;
    let covered = |axis: usize, val: f32, u: usize, v: usize| -> bool {
        let mut us = [0.0f32; 34];
        let mut vs = [0.0f32; 34];
        us[0] = 0.0;
        us[1] = 1.0;
        vs[0] = 0.0;
        vs[1] = 1.0;
        let mut nu = 2usize;
        let mut nv = 2usize;
        let mut on_face_count = 0usize;
        let mut on_face = [[0.0f32; 4]; 16];
        for b in boxes {
            let flush = if val == 0.0 {
                b[axis] <= EPS && b[axis + 3] > EPS
            } else {
                b[axis + 3] >= 1.0 - EPS && b[axis] < 1.0 - EPS
            };
            if !flush {
                continue;
            }
            let u0 = b[u].clamp(0.0, 1.0);
            let u1 = b[u + 3].clamp(0.0, 1.0);
            let v0 = b[v].clamp(0.0, 1.0);
            let v1 = b[v + 3].clamp(0.0, 1.0);
            if u1 - u0 <= EPS || v1 - v0 <= EPS {
                continue;
            }
            if on_face_count < on_face.len() {
                on_face[on_face_count] = [u0, u1, v0, v1];
                on_face_count += 1;
            }
            if nu + 2 <= us.len() {
                us[nu] = u0;
                us[nu + 1] = u1;
                nu += 2;
            }
            if nv + 2 <= vs.len() {
                vs[nv] = v0;
                vs[nv + 1] = v1;
                nv += 2;
            }
        }
        if on_face_count == 0 {
            return false;
        }
        us[..nu].sort_by(|a, b| a.total_cmp(b));
        vs[..nv].sort_by(|a, b| a.total_cmp(b));
        for i in 0..nu - 1 {
            if us[i + 1] - us[i] <= EPS {
                continue;
            }
            let mu = 0.5 * (us[i] + us[i + 1]);
            for j in 0..nv - 1 {
                if vs[j + 1] - vs[j] <= EPS {
                    continue;
                }
                let mv = 0.5 * (vs[j] + vs[j + 1]);
                let hit = on_face[..on_face_count]
                    .iter()
                    .any(|r| r[0] <= mu + EPS && mu <= r[1] + EPS && r[2] <= mv + EPS && mv <= r[3] + EPS);
                if !hit {
                    return false;
                }
            }
        }
        true
    };
    let mut mask = 0u8;
    if covered(0, 0.0, 1, 2) { mask |= OCC_WEST; }
    if covered(0, 1.0, 1, 2) { mask |= OCC_EAST; }
    if covered(2, 0.0, 0, 1) { mask |= OCC_NORTH; }
    if covered(2, 1.0, 0, 1) { mask |= OCC_SOUTH; }
    if covered(1, 0.0, 0, 2) { mask |= OCC_DOWN; }
    if covered(1, 1.0, 0, 2) { mask |= OCC_UP; }
    mask
}

/// Precomputed per-state LUT: `absorb | (emit << 4) | (occ_faces << 8)`.
fn light_lut() -> &'static [u16] {
    static LUT: std::sync::OnceLock<Vec<u16>> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let blocks = &rine_data::get().blocks;
        (0..blocks.states.len())
            .map(|i| {
                let sid = i as u16;
                let st = blocks.state(sid);
                let ab = st.light_block & 0x0F;
                let em = st.light_emit & 0x0F;
                let occ = if ab < 15 && (st.flags & rine_data::blocks::flag::OPAQUE) != 0 {
                    let name = blocks.blocks[st.block as usize].name.as_str();
                    if name == "minecraft:snow" {
                        // Snow layers 1..7 have a full bottom face in `getOcclusionShape`
                        // (layers=1 has an empty collision shape in `rine-data`).
                        OCC_DOWN
                    } else if state_uses_shape_for_light_occlusion(blocks, sid, name) {
                        occ_mask_from_boxes(&blocks.shapes[st.shape as usize])
                    } else {
                        0
                    }
                } else {
                    0
                };
                (ab as u16) | ((em as u16) << 4) | ((occ as u16) << 8)
            })
            .collect()
    })
}

/// Vanilla 26.3 `ChunkSkyLightSources`: 256-entry cache storing the lowest Y per `(x, z)` column
/// that still receives direct unobstructed skylight (`15`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkSkyLightSources {
    min_y_sentinel: i32,
    heights: [i16; 256],
}

impl ChunkSkyLightSources {
    /// Vanilla `ChunkSkyLightSources.NEGATIVE_INFINITY` returned when a column is open below `min_y`.
    pub const NEGATIVE_INFINITY: i32 = i32::MIN;

    #[inline]
    pub fn new(min_y: i32) -> Self {
        let sentinel = min_y - 1;
        Self {
            min_y_sentinel: sentinel,
            heights: [sentinel as i16; 256],
        }
    }

    #[inline]
    fn idx(lx: usize, lz: usize) -> usize {
        (lz << 4) | lx
    }

    #[inline]
    fn extend_below_world(&self, y: i32) -> i32 {
        if y == self.min_y_sentinel {
            Self::NEGATIVE_INFINITY
        } else {
            y
        }
    }

    #[inline]
    fn is_edge_occluded(top_props: u16, bottom_props: u16) -> bool {
        if (bottom_props & 0x0F) != 0 {
            return true;
        }
        let top_occ = (top_props >> 8) as u8;
        let bot_occ = (bottom_props >> 8) as u8;
        (top_occ & OCC_DOWN) != 0 || (bot_occ & OCC_UP) != 0
    }

    /// Recomputes all 256 columns from `chunk` (`ChunkSkyLightSources.fillFrom`).
    pub fn fill_from(&mut self, chunk: &Chunk) {
        let lut = light_lut();
        let min_y = chunk.min_y();
        self.min_y_sentinel = min_y - 1;
        let max_sec = chunk.sections.iter().rposition(|s| s.non_air > 0);
        let Some(top_sec) = max_sec else {
            self.heights.fill(self.min_y_sentinel as i16);
            return;
        };
        for lz in 0..16usize {
            for lx in 0..16usize {
                let lowest = Self::find_lowest_source_y(chunk, lut, top_sec, lx, lz, self.min_y_sentinel);
                self.heights[Self::idx(lx, lz)] = lowest as i16;
            }
        }
    }

    fn find_lowest_source_y(
        chunk: &Chunk,
        lut: &[u16],
        top_sec: usize,
        lx: usize,
        lz: usize,
        min_y_sentinel: i32,
    ) -> i32 {
        let min_y = chunk.min_y();
        let mut top_y = min_y + ((top_sec + 1) * 16) as i32;
        let mut top_props = 0u16; // air above `top_sec`
        let xz = (lz << 4) | lx;

        for sy in (0..=top_sec).rev() {
            let s = &chunk.sections[sy];
            if s.non_air == 0 {
                if Self::is_edge_occluded(top_props, 0) {
                    return top_y;
                }
                top_props = 0;
                top_y = min_y + (sy * 16) as i32;
                continue;
            }
            let sec_base_y = min_y + (sy * 16) as i32;
            for ly in (0..16usize).rev() {
                let state = s.get((ly << 8) | xz);
                let bot_props = lut.get(state as usize).copied().unwrap_or(0);
                if Self::is_edge_occluded(top_props, bot_props) {
                    return top_y;
                }
                top_props = bot_props;
                top_y = sec_base_y + ly as i32;
            }
        }
        min_y_sentinel
    }

    /// Incrementally updates `(lx, lz)` after block at `y` changed (`ChunkSkyLightSources.update`).
    /// Returns `true` iff the lowest sky-source Y changed.
    pub fn update(&mut self, chunk: &Chunk, lx: usize, y: i32, lz: usize) -> bool {
        let upper_edge_y = y + 1;
        let idx = Self::idx(lx, lz);
        let cur = i32::from(self.heights[idx]);
        if upper_edge_y < cur {
            return false;
        }
        let lut = light_lut();
        let props_at = |wy: i32| -> u16 {
            if wy < chunk.min_y() || wy > chunk.max_y() {
                0
            } else {
                let st = chunk.get(lx as i32, wy, lz as i32);
                lut.get(st as usize).copied().unwrap_or(0)
            }
        };
        let top_props = props_at(y + 1);
        let mid_props = props_at(y);
        if self.update_edge(chunk, lut, idx, cur, y + 1, top_props, y, mid_props, lx, lz) {
            return true;
        }
        let bot_props = props_at(y - 1);
        self.update_edge(chunk, lut, idx, cur, y, mid_props, y - 1, bot_props, lx, lz)
    }

    #[allow(clippy::too_many_arguments)]
    fn update_edge(
        &mut self,
        chunk: &Chunk,
        lut: &[u16],
        idx: usize,
        old_top_edge_y: i32,
        top_y: i32,
        top_props: u16,
        bot_y: i32,
        bot_props: u16,
        lx: usize,
        lz: usize,
    ) -> bool {
        if Self::is_edge_occluded(top_props, bot_props) {
            if top_y > old_top_edge_y {
                self.heights[idx] = top_y as i16;
                return true;
            }
        } else if top_y == old_top_edge_y {
            let lowest = self.find_lowest_source_below(chunk, lut, bot_y, bot_props, lx, lz);
            self.heights[idx] = lowest as i16;
            return true;
        }
        false
    }

    fn find_lowest_source_below(
        &self,
        chunk: &Chunk,
        lut: &[u16],
        start_y: i32,
        start_props: u16,
        lx: usize,
        lz: usize,
    ) -> i32 {
        let mut top_y = start_y;
        let mut top_props = start_props;
        let mut bot_y = start_y - 1;
        let min_y = chunk.min_y();
        while bot_y >= min_y {
            let st = chunk.get(lx as i32, bot_y, lz as i32);
            let bot_props = lut.get(st as usize).copied().unwrap_or(0);
            if Self::is_edge_occluded(top_props, bot_props) {
                return top_y;
            }
            top_props = bot_props;
            top_y = bot_y;
            bot_y -= 1;
        }
        self.min_y_sentinel
    }

    #[inline]
    pub fn get_lowest_source_y(&self, lx: usize, lz: usize) -> i32 {
        self.extend_below_world(i32::from(self.heights[Self::idx(lx, lz)]))
    }

    #[inline]
    pub fn get_highest_lowest_source_y(&self) -> i32 {
        let mut max_v = i32::MIN;
        for &h in &self.heights {
            max_v = max_v.max(i32::from(h));
        }
        self.extend_below_world(max_v)
    }

    #[inline]
    pub fn raw(&self) -> &[i16; 256] {
        &self.heights
    }
}

/// Ensures `chunk.sky_light_sources` matches `chunk.version`, recomputing via `ChunkSkyLightSources::fill_from`
/// only when stale.
pub fn ensure_sky_light_sources(chunk: &mut Chunk) -> &[i16; 256] {
    if chunk.sky_sources_version != chunk.version || chunk.sky_sources_version == 0 {
        let mut src = ChunkSkyLightSources::new(chunk.min_y());
        src.fill_from(chunk);
        chunk.sky_light_sources = src.heights;
        chunk.sky_sources_version = chunk.version;
    }
    &chunk.sky_light_sources
}

/// Incrementally updates `chunk.sky_light_sources` for a single changed block at `(lx, y, lz)`
/// when the cache is current, falling back to `fill_from` if stale.
pub fn update_sky_light_sources(chunk: &mut Chunk, lx: usize, y: i32, lz: usize) -> bool {
    let mut src = ChunkSkyLightSources {
        min_y_sentinel: chunk.min_y() - 1,
        heights: chunk.sky_light_sources,
    };
    let changed = if chunk.sky_sources_version == chunk.version
        || chunk.sky_sources_version.wrapping_add(1) == chunk.version
    {
        src.update(chunk, lx, y, lz)
    } else {
        src.fill_from(chunk);
        true
    };
    chunk.sky_light_sources = src.heights;
    chunk.sky_sources_version = chunk.version;
    changed
}

/// Creates a lightweight block-only shallow snapshot of `c` for off-tick neighbor halo lighting.
#[inline]
pub fn light_snapshot(c: &Chunk) -> Chunk {
    let mut tmp = Chunk::new_with_bounds(c.pos, c.dim, c.min_y, c.sections.len());
    for (dst, src) in tmp.sections.iter_mut().zip(&c.sections) {
        dst.blocks = src.blocks.clone();
        dst.single = src.single;
        dst.non_air = src.non_air;
    }
    tmp
}

/// Packed light properties (`absorb | (emit << 4) | (occ_faces << 8)`) for a block state.
/// Mirrors vanilla `LightEngine.hasDifferentLightProperties`.
#[inline]
pub fn state_light_props(state: u16) -> u16 {
    light_lut().get(state as usize).copied().unwrap_or(0)
}

/// Compute sky light and block light for a single chunk without neighbor data.
/// Marks `chunk.light_complete = false` so the world relights it once neighbors load.
pub fn light_chunk(chunk: &mut Chunk) {
    thread_local! {
        static SCRATCH: std::cell::RefCell<LightScratch> = std::cell::RefCell::new(LightScratch::default());
    }
    SCRATCH.with(|cell| match cell.try_borrow_mut() {
        Ok(mut sc) => light_chunk_with(chunk, &mut sc),
        Err(_) => light_chunk_with(chunk, &mut LightScratch::default()),
    });
    chunk.light_complete = false;
}

/// Compute sky light and block light for `chunk` with its 3x3 horizontal neighbor halo (`NB_OFFSETS`).
/// Missing neighbors are treated as opaque bedrock (matching vanilla `LightEngine.getState`),
/// never as open sky. Sets `chunk.light_complete = true` iff all 8 neighbors were present.
pub fn light_chunk_with_neighbors(chunk: &mut Chunk, neighbors: &[Option<&Chunk>; 8]) {
    if neighbors.iter().all(Option::is_none) {
        light_chunk(chunk);
        return;
    }
    let all_present = neighbors.iter().all(Option::is_some);
    thread_local! {
        static HALO_SCRATCH: std::cell::RefCell<HaloScratch> = std::cell::RefCell::new(HaloScratch::default());
    }
    HALO_SCRATCH.with(|cell| match cell.try_borrow_mut() {
        Ok(mut sc) => light_chunk_halo_with(chunk, neighbors, all_present, &mut sc),
        Err(_) => light_chunk_halo_with(chunk, neighbors, all_present, &mut HaloScratch::default()),
    });
    chunk.light_complete = all_present;
}

#[inline]
fn clear_halo_rows(buf: &mut [u8], row_lo: usize, row_hi: usize) {
    for row in row_lo..row_hi {
        let rbase = row * HALO_AREA;
        for hz in 0..HALO_W {
            let off = rbase + hz * HALO_STRIDE_Z;
            buf[off..off + HALO_W].fill(0);
        }
    }
}

fn light_chunk_halo_with(chunk: &mut Chunk, neighbors: &[Option<&Chunk>; 8], all_present: bool, sc: &mut HaloScratch) {
    let lut = light_lut();
    let n_sec = chunk.sections.len();
    let has_sky = chunk.dim.has_skylight();
    let mut top = 0usize;
    for (sy, s) in chunk.sections.iter().enumerate() {
        if s.non_air > 0 {
            top = top.max(sy + 1);
        }
    }
    for nb in neighbors.iter().flatten() {
        for (sy, s) in nb.sections.iter().enumerate().take(n_sec) {
            if s.non_air > 0 {
                top = top.max(sy + 1);
            }
        }
    }
    if top == 0 {
        for s in &mut chunk.sections {
            s.sky = if has_sky { Some(full_sky_arc()) } else { None };
            s.block_light = None;
        }
        chunk.block_light_below = None;
        chunk.block_light_above = None;
        chunk.sky_light_below = if has_sky { Some(full_sky_arc()) } else { None };
        chunk.sky_light_above = if has_sky { Some(full_sky_arc()) } else { None };
        let sentinel = (chunk.min_y() - 1) as i16;
        chunk.sky_light_sources.fill(sentinel);
        chunk.sky_sources_version = chunk.version;
        return;
    }

    sc.ensure_sections(n_sec);
    sc.emitters.clear();
    let mut has_occ = false;
    let grid_chunks: [Option<&Chunk>; 9] = [
        neighbors[0], neighbors[1], neighbors[2],
        neighbors[3], Some(chunk),  neighbors[4],
        neighbors[5], neighbors[6], neighbors[7],
    ];

    // Fill 44x44 horizontal slice per row `[0..top*16]`, leaving padding `[44..64]` untouched.
    // Missing neighbor chunks or sections are filled with absorb=15 (vanilla `LightEngine.getState` -> BEDROCK).
    for sy in 0..top {
        let mut all_uniform_air = all_present;
        if all_uniform_air {
            for c in grid_chunks.iter().flatten() {
                let Some(s) = c.sections.get(sy) else {
                    all_uniform_air = false;
                    break;
                };
                if s.blocks.is_some() || lut.get(s.single as usize).copied().unwrap_or(0) != 0 {
                    all_uniform_air = false;
                    break;
                }
            }
        }
        if all_uniform_air {
            clear_halo_rows(&mut sc.absorb[..], sy * 16, (sy + 1) * 16);
            if has_occ {
                clear_halo_rows(&mut sc.occ[..], sy * 16, (sy + 1) * 16);
            }
            continue;
        }

        for g_idx in 0..9usize {
            let (ox, oz) = ((g_idx % 3) as i32 - 1, (g_idx / 3) as i32 - 1);
            let (lx0, lx1, hx0): (usize, usize, usize) = match ox {
                -1 => (2, 16, 0),
                0 => (0, 16, HALO),
                _ => (0, 14, HALO + 16),
            };
            let (lz0, lz1, hz0): (usize, usize, usize) = match oz {
                -1 => (2, 16, 0),
                0 => (0, 16, HALO),
                _ => (0, 14, HALO + 16),
            };
            let nx = lx1 - lx0;
            let nz = lz1 - lz0;
            let Some(s) = grid_chunks[g_idx].and_then(|c| c.sections.get(sy)) else {
                for ly in 0..16usize {
                    let rbase = (sy * 16 + ly) * HALO_AREA;
                    for dz in 0..nz {
                        let off = rbase + (hz0 + dz) * HALO_STRIDE_Z + hx0;
                        sc.absorb[off..off + nx].fill(15);
                        if has_occ {
                            sc.occ[off..off + nx].fill(0);
                        }
                    }
                }
                continue;
            };
            match &s.blocks {
                None => {
                    let v = lut.get(s.single as usize).copied().unwrap_or(0);
                    let ab = (v & 0x0F) as u8;
                    let em = ((v >> 4) & 0x0F) as u8;
                    let oc = (v >> 8) as u8;
                    if oc != 0 && !has_occ {
                        clear_halo_rows(&mut sc.occ[..], 0, top * 16);
                        has_occ = true;
                    }
                    for ly in 0..16usize {
                        let rbase = (sy * 16 + ly) * HALO_AREA;
                        for dz in 0..nz {
                            let off = rbase + (hz0 + dz) * HALO_STRIDE_Z + hx0;
                            sc.absorb[off..off + nx].fill(ab);
                            if has_occ {
                                sc.occ[off..off + nx].fill(oc);
                            }
                            if em > 0 {
                                for dx in 0..nx {
                                    sc.emitters.push(((off + dx) as u32, em));
                                }
                            }
                        }
                    }
                }
                Some(arr) => {
                    for ly in 0..16usize {
                        let rbase = (sy * 16 + ly) * HALO_AREA;
                        let ly_base = ly << 8;
                        for dz in 0..nz {
                            let lz = lz0 + dz;
                            let src_off = ly_base | (lz << 4) | lx0;
                            let dst_off = rbase + (hz0 + dz) * HALO_STRIDE_Z + hx0;
                            for dx in 0..nx {
                                let v = lut.get(arr[src_off + dx] as usize).copied().unwrap_or(0);
                                sc.absorb[dst_off + dx] = (v & 0x0F) as u8;
                                let oc = (v >> 8) as u8;
                                if oc != 0 {
                                    if !has_occ {
                                        clear_halo_rows(&mut sc.occ[..], 0, top * 16);
                                        has_occ = true;
                                    }
                                    sc.occ[dst_off + dx] = oc;
                                } else if has_occ {
                                    sc.occ[dst_off + dx] = 0;
                                }
                                if (v & 0x00F0) != 0 {
                                    sc.emitters.push(((dst_off + dx) as u32, ((v >> 4) & 0x0F) as u8));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Direct sky-source sweep over the 44x44 halo (`ChunkSkyLightSources.isEdgeOccluded`):
    // direct sky light stays 15 down to the first dampening or face-occluding boundary, then drops to 0
    // so the subsequent flood attenuates by `max(1, absorb)` in every direction (including downward).
    let mut sky_max_row: Option<usize> = None;
    if has_sky {
        let mut col_sky = [15u8; HALO_AREA];
        let mut sky_min_row = top * 16;
        'sky_halo: for sy in (0..top).rev() {
            for ly in (0..16).rev() {
                let row = sy * 16 + ly;
                let rbase = row * HALO_AREA;
                let mut row_or = 0u8;
                let mut row_and = 0xFFu8;
                if !has_occ {
                    for hz in 0..HALO_W {
                        let zoff = hz * HALO_STRIDE_Z;
                        let dst_z = rbase + zoff;
                        for hx in 0..HALO_W {
                            let mut l = col_sky[zoff + hx];
                            if l != 0 && sc.absorb[dst_z + hx] != 0 {
                                l = 0;
                                col_sky[zoff + hx] = 0;
                            }
                            sc.sky[dst_z + hx] = l;
                            row_or |= l;
                            row_and &= l;
                        }
                    }
                } else {
                    for hz in 0..HALO_W {
                        let zoff = hz * HALO_STRIDE_Z;
                        let dst_z = rbase + zoff;
                        for hx in 0..HALO_W {
                            let mut l = col_sky[zoff + hx];
                            if l != 0 {
                                let oc = sc.occ[dst_z + hx];
                                if sc.absorb[dst_z + hx] != 0 || (oc & OCC_UP) != 0 {
                                    l = 0;
                                    col_sky[zoff + hx] = 0;
                                } else if (oc & OCC_DOWN) != 0 {
                                    col_sky[zoff + hx] = 0;
                                }
                            }
                            sc.sky[dst_z + hx] = l;
                            row_or |= l;
                            row_and &= l;
                        }
                    }
                }
                if row_and != 15 && sky_max_row.is_none() {
                    sky_max_row = Some(row);
                }
                if row_or != 0 {
                    sky_min_row = row;
                } else {
                    clear_halo_rows(&mut sc.sky[..], 0, row);
                    break 'sky_halo;
                }
            }
        }

        for b in &mut sc.buckets[2..] {
            b.clear();
        }
        if let Some(max_row) = sky_max_row {
            if !has_occ {
                seed_sky_halo::<false>(&mut sc.sky[..], &sc.absorb[..], &sc.occ[..], &mut sc.buckets, sky_min_row, max_row, top * 16);
                spread_dial_halo::<false>(&mut sc.sky[..], &sc.absorb[..], &sc.occ[..], &mut sc.buckets, max_row);
            } else {
                seed_sky_halo::<true>(&mut sc.sky[..], &sc.absorb[..], &sc.occ[..], &mut sc.buckets, sky_min_row, max_row, top * 16);
                spread_dial_halo::<true>(&mut sc.sky[..], &sc.absorb[..], &sc.occ[..], &mut sc.buckets, max_row);
            }
        }
    } else {
        for b in &mut sc.buckets[2..] {
            b.clear();
        }
    }

    let any_emit = !sc.emitters.is_empty();
    let (bl_lo_sec, bl_hi_sec) = if any_emit {
        let mut min_row = usize::MAX;
        let mut max_row = 0usize;
        for &(g, _) in &sc.emitters {
            let r = (g as usize) >> 12;
            min_row = min_row.min(r);
            max_row = max_row.max(r);
        }
        let lo = min_row.saturating_sub(14) >> 4;
        let hi = ((max_row + 14) >> 4).min(n_sec - 1) + 1;
        if hi > top {
            clear_halo_rows(&mut sc.absorb[..], top * 16, hi * 16);
            if has_occ {
                clear_halo_rows(&mut sc.occ[..], top * 16, hi * 16);
            }
        }
        clear_halo_rows(&mut sc.block[..], lo * 16, hi * 16);
        for &(g, e) in &sc.emitters {
            sc.block[g as usize] = e;
            if e > 1 {
                sc.buckets[e as usize].push(g);
            }
        }
        if !has_occ {
            spread_dial_halo::<false>(&mut sc.block[..], &sc.absorb[..], &sc.occ[..], &mut sc.buckets, hi * 16 - 1);
        } else {
            spread_dial_halo::<true>(&mut sc.block[..], &sc.absorb[..], &sc.occ[..], &mut sc.buckets, hi * 16 - 1);
        }
        (lo, hi)
    } else {
        (0, 0)
    };

    let sky_pack_top = sky_max_row.map_or(0, |r| (r >> 4) + 1);
    for (sy, s) in chunk.sections.iter_mut().enumerate() {
        s.sky = if !has_sky {
            None
        } else if sy < sky_pack_top {
            extract_center_section(&sc.sky[..], sy, &mut sc.out_sec);
            pack_nibbles(&sc.out_sec)
        } else {
            Some(full_sky_arc())
        };
        s.block_light = if any_emit && sy >= bl_lo_sec && sy < bl_hi_sec {
            extract_center_section(&sc.block[..], sy, &mut sc.out_sec);
            pack_nibbles(&sc.out_sec)
        } else {
            None
        };
    }

    // Extreme void block-light & sky-light sections (`sy = -1` below `min_y` and `sy = n_sec` above `max_y`).
    chunk.block_light_below = if any_emit && bl_lo_sec == 0 {
        build_extreme_block_light_halo(&sc.block[..], &sc.occ[..], has_occ, 0, true)
    } else {
        None
    };
    chunk.block_light_above = if any_emit && bl_hi_sec == n_sec {
        build_extreme_block_light_halo(&sc.block[..], &sc.occ[..], has_occ, n_sec * 16 - 1, false)
    } else {
        None
    };
    chunk.sky_light_above = if has_sky { Some(full_sky_arc()) } else { None };
    chunk.sky_light_below = if !has_sky {
        None
    } else if sky_max_row.is_none() {
        Some(full_sky_arc())
    } else {
        build_extreme_sky_light_below_halo(&sc.sky[..], &sc.occ[..], has_occ)
    };

    // Keep chunk's `ChunkSkyLightSources` cache synchronized with the current chunk version.
    if has_sky && (chunk.sky_sources_version != chunk.version || chunk.sky_sources_version == 0) {
        let mut src = ChunkSkyLightSources::new(chunk.min_y());
        src.fill_from(chunk);
        chunk.sky_light_sources = src.heights;
        chunk.sky_sources_version = chunk.version;
    }
}

fn seed_sky_halo<const CHECK_OCC: bool>(
    sky: &mut [u8],
    absorb: &[u8],
    occ: &[u8],
    buckets: &mut [Vec<u32>; 16],
    sky_min_row: usize,
    max_row: usize,
    top_rows: usize,
) {
    #[inline(always)]
    fn can_spread<const CHECK_OCC: bool>(
        l: u8,
        from: usize,
        nb: usize,
        dir_bit: u8,
        opp_bit: u8,
        sky: &[u8],
        absorb: &[u8],
        occ: &[u8],
    ) -> bool {
        if sky[nb] + 1 >= l {
            return false;
        }
        if CHECK_OCC && ((occ[from] & dir_bit) != 0 || (occ[nb] & opp_bit) != 0) {
            return false;
        }
        let cost = absorb[nb].max(1);
        l > cost && (l - cost) > sky[nb]
    }

    if sky_min_row <= max_row {
        for row in sky_min_row..=max_row {
            let rbase = row * HALO_AREA;
            for hz in 0..HALO_W {
                let zoff = rbase + hz * HALO_STRIDE_Z;
                for hx in 0..HALO_W {
                    let g = zoff + hx;
                    let l = sky[g];
                    if l <= 1 {
                        continue;
                    }
                    let seed = (hx > 0 && can_spread::<CHECK_OCC>(l, g, g - 1, OCC_WEST, OCC_EAST, sky, absorb, occ))
                        || (hx + 1 < HALO_W && can_spread::<CHECK_OCC>(l, g, g + 1, OCC_EAST, OCC_WEST, sky, absorb, occ))
                        || (hz > 0 && can_spread::<CHECK_OCC>(l, g, g - HALO_STRIDE_Z, OCC_NORTH, OCC_SOUTH, sky, absorb, occ))
                        || (hz + 1 < HALO_W && can_spread::<CHECK_OCC>(l, g, g + HALO_STRIDE_Z, OCC_SOUTH, OCC_NORTH, sky, absorb, occ))
                        || (row > 0 && can_spread::<CHECK_OCC>(l, g, g - HALO_AREA, OCC_DOWN, OCC_UP, sky, absorb, occ));
                    if seed {
                        buckets[l as usize].push(g as u32);
                    }
                }
            }
        }
    }

    // Propagate downward from the uniform-15 row immediately above `max_row` (including virtual sky above Y=319).
    let rbase = max_row * HALO_AREA;
    let has_row_above = max_row + 1 < top_rows;
    for hz in 0..HALO_W {
        let zoff = rbase + hz * HALO_STRIDE_Z;
        for hx in 0..HALO_W {
            let g = zoff + hx;
            if sky[g] != 0 {
                continue;
            }
            if CHECK_OCC {
                if (occ[g] & OCC_UP) != 0 {
                    continue;
                }
                if has_row_above && (occ[g + HALO_AREA] & OCC_DOWN) != 0 {
                    continue;
                }
            }
            let cost = absorb[g].max(1);
            if 15 > cost {
                let nl = 15 - cost;
                sky[g] = nl;
                if nl > 1 {
                    buckets[nl as usize].push(g as u32);
                }
            }
        }
    }
}

fn extract_center_section(field: &[u8], sy: usize, out: &mut [u8; SECTION_CELLS]) {
    let base_row = sy * 16;
    for ly in 0..16usize {
        let rbase = (base_row + ly) * HALO_AREA;
        let ly_off = ly << 8;
        for lz in 0..16usize {
            let src = rbase + (HALO + lz) * HALO_STRIDE_Z + HALO;
            let dst = ly_off | (lz << 4);
            out[dst..dst + 16].copy_from_slice(&field[src..src + 16]);
        }
    }
}

fn spread_dial_halo<const CHECK_OCC: bool>(
    light: &mut [u8],
    absorb: &[u8],
    occ: &[u8],
    buckets: &mut [Vec<u32>; 16],
    top_row: usize,
) {
    #[inline(always)]
    fn relax<const CHECK_OCC: bool>(
        from_occ: u8,
        nb: usize,
        dir_bit: u8,
        opp_bit: u8,
        l: u8,
        light: &mut [u8],
        absorb: &[u8],
        occ: &[u8],
        buckets: &mut [Vec<u32>; 16],
    ) {
        if CHECK_OCC && ((from_occ & dir_bit) != 0 || (occ[nb] & opp_bit) != 0) {
            return;
        }
        let cost = absorb[nb].max(1);
        if l > cost {
            let nl = l - cost;
            if nl > light[nb] {
                light[nb] = nl;
                if nl > 1 {
                    buckets[nl as usize].push(nb as u32);
                }
            }
        }
    }

    for lvl in (2..=15usize).rev() {
        let l = lvl as u8;
        while let Some(g_u32) = buckets[lvl].pop() {
            let g = g_u32 as usize;
            if light[g] != l {
                continue;
            }
            let fo = if CHECK_OCC { occ[g] } else { 0 };
            let hx = g & 63;
            let hz = (g >> 6) & 63;
            let row = g >> 12;
            if hx > 0 {
                relax::<CHECK_OCC>(fo, g - 1, OCC_WEST, OCC_EAST, l, light, absorb, occ, buckets);
            }
            if hx + 1 < HALO_W {
                relax::<CHECK_OCC>(fo, g + 1, OCC_EAST, OCC_WEST, l, light, absorb, occ, buckets);
            }
            if hz > 0 {
                relax::<CHECK_OCC>(fo, g - HALO_STRIDE_Z, OCC_NORTH, OCC_SOUTH, l, light, absorb, occ, buckets);
            }
            if hz + 1 < HALO_W {
                relax::<CHECK_OCC>(fo, g + HALO_STRIDE_Z, OCC_SOUTH, OCC_NORTH, l, light, absorb, occ, buckets);
            }
            if row > 0 {
                relax::<CHECK_OCC>(fo, g - HALO_AREA, OCC_DOWN, OCC_UP, l, light, absorb, occ, buckets);
            }
            if row < top_row {
                relax::<CHECK_OCC>(fo, g + HALO_AREA, OCC_UP, OCC_DOWN, l, light, absorb, occ, buckets);
            }
        }
    }
}

fn light_chunk_with(chunk: &mut Chunk, sc: &mut LightScratch) {
    let lut = light_lut();
    let n_sec = chunk.sections.len();
    let has_sky = chunk.dim.has_skylight();
    let mut top: usize = 0; // number of sections up to and including the highest non-air one
    for (sy, s) in chunk.sections.iter().enumerate() {
        if s.non_air > 0 {
            top = sy + 1;
        }
    }
    if top == 0 {
        for s in &mut chunk.sections {
            s.sky = if has_sky { Some(full_sky_arc()) } else { None };
            s.block_light = None;
        }
        chunk.block_light_below = None;
        chunk.block_light_above = None;
        chunk.sky_light_below = if has_sky { Some(full_sky_arc()) } else { None };
        chunk.sky_light_above = if has_sky { Some(full_sky_arc()) } else { None };
        let sentinel = (chunk.min_y() - 1) as i16;
        chunk.sky_light_sources.fill(sentinel);
        chunk.sky_sources_version = chunk.version;
        return;
    }

    sc.ensure_sections(n_sec);
    sc.emitters.clear();
    let mut has_occ = false;
    for sy in 0..top {
        let base = sy * SECTION_CELLS;
        fill_props(
            &chunk.sections[sy],
            lut,
            base,
            top * SECTION_CELLS,
            &mut sc.absorb[base..base + SECTION_CELLS],
            &mut sc.occ[..],
            &mut has_occ,
            &mut sc.emitters,
        );
    }

    // Direct sky-source initialization from the 256-entry `ChunkSkyLightSources` cache.
    let mut sky_max_row: Option<usize> = None;
    if has_sky {
        let min_y = chunk.min_y();
        let sources = ensure_sky_light_sources(chunk);
        let mut lowest_rows = [0usize; 256];
        let mut min_lowest_row = top * 16;
        let mut max_lowest_row = 0usize;
        for xz in 0..256 {
            let lr = (i32::from(sources[xz]) - min_y).max(0) as usize;
            let lr = lr.min(top * 16);
            lowest_rows[xz] = lr;
            min_lowest_row = min_lowest_row.min(lr);
            max_lowest_row = max_lowest_row.max(lr);
        }

        if max_lowest_row > 0 {
            let max_row = max_lowest_row - 1;
            let sky_min_row = min_lowest_row.min(max_row + 1);
            sky_max_row = Some(max_row);
            if sky_min_row > 0 {
                sc.sky[..sky_min_row * 256].fill(0);
            }
            for row in sky_min_row..=max_row {
                let base = row * 256;
                for xz in 0..256 {
                    sc.sky[base + xz] = if row >= lowest_rows[xz] { 15 } else { 0 };
                }
            }
            let pack_end_row = ((max_row >> 4) + 1) * 16;
            if max_row + 1 < pack_end_row {
                sc.sky[(max_row + 1) * 256..pack_end_row * 256].fill(15);
            }
        }

        for b in &mut sc.buckets[2..] {
            b.clear();
        }
        if let Some(max_row) = sky_max_row {
            let sky_min_row = min_lowest_row.min(max_row + 1);
            if !has_occ {
                seed_sky_single::<false>(&mut sc.sky[..], &sc.absorb[..], &sc.occ[..], &mut sc.buckets, sky_min_row, max_row, top * 16);
                spread_dial::<false>(&mut sc.sky[..], &sc.absorb[..], &sc.occ[..], &mut sc.buckets, max_row);
            } else {
                seed_sky_single::<true>(&mut sc.sky[..], &sc.absorb[..], &sc.occ[..], &mut sc.buckets, sky_min_row, max_row, top * 16);
                spread_dial::<true>(&mut sc.sky[..], &sc.absorb[..], &sc.occ[..], &mut sc.buckets, max_row);
            }
        }
    } else {
        for b in &mut sc.buckets[2..] {
            b.clear();
        }
    }

    // Block light: bounded section span around actual emitters; skip entirely when no emitters exist.
    let any_emit = !sc.emitters.is_empty();
    let (bl_lo_sec, bl_hi_sec) = if any_emit {
        let mut min_row = usize::MAX;
        let mut max_row = 0usize;
        for &(g, _) in &sc.emitters {
            let r = (g as usize) >> 8;
            min_row = min_row.min(r);
            max_row = max_row.max(r);
        }
        let lo = min_row.saturating_sub(14) >> 4;
        let hi = ((max_row + 14) >> 4).min(n_sec - 1) + 1;
        if hi > top {
            sc.absorb[top * SECTION_CELLS..hi * SECTION_CELLS].fill(0);
            if has_occ {
                sc.occ[top * SECTION_CELLS..hi * SECTION_CELLS].fill(0);
            }
        }
        sc.block[lo * SECTION_CELLS..hi * SECTION_CELLS].fill(0);
        for &(g, e) in &sc.emitters {
            let gi = g as usize;
            sc.block[gi] = e;
            if e > 1 {
                sc.buckets[e as usize].push(g);
            }
        }
        if !has_occ {
            spread_dial::<false>(&mut sc.block[..], &sc.absorb[..], &sc.occ[..], &mut sc.buckets, hi * 16 - 1);
        } else {
            spread_dial::<true>(&mut sc.block[..], &sc.absorb[..], &sc.occ[..], &mut sc.buckets, hi * 16 - 1);
        }
        (lo, hi)
    } else {
        (0, 0)
    };

    let sky_pack_top = sky_max_row.map_or(0, |r| (r >> 4) + 1);
    for (sy, s) in chunk.sections.iter_mut().enumerate() {
        let base = sy * SECTION_CELLS;
        s.sky = if !has_sky {
            None
        } else if sy < sky_pack_top {
            pack_nibbles(&sc.sky[base..base + SECTION_CELLS])
        } else {
            Some(full_sky_arc())
        };
        s.block_light = if any_emit && sy >= bl_lo_sec && sy < bl_hi_sec { pack_nibbles(&sc.block[base..base + SECTION_CELLS]) } else { None };
    }

    chunk.block_light_below = if any_emit && bl_lo_sec == 0 {
        build_extreme_block_light_single(&sc.block[..], &sc.occ[..], has_occ, 0, true)
    } else {
        None
    };
    chunk.block_light_above = if any_emit && bl_hi_sec == n_sec {
        build_extreme_block_light_single(&sc.block[..], &sc.occ[..], has_occ, n_sec * 16 - 1, false)
    } else {
        None
    };
    chunk.sky_light_above = if has_sky { Some(full_sky_arc()) } else { None };
    chunk.sky_light_below = if !has_sky {
        None
    } else if sky_max_row.is_none() {
        Some(full_sky_arc())
    } else {
        build_extreme_sky_light_below_single(&sc.sky[..], &sc.occ[..], has_occ)
    };
}

fn pack_void_sky_below(direct_center: &[u8; 256], indirect_center: &[u8; 256], has_direct: bool, has_indirect: bool) -> Option<Arc<[u8; 2048]>> {
    if !has_direct && !has_indirect {
        return None;
    }
    if has_direct && direct_center.iter().all(|&v| v == 15) {
        return Some(full_sky_arc());
    }
    let mut sec = [0u8; SECTION_CELLS];
    for ly in 0..16usize {
        let decay = (15 - ly) as u8;
        let base = ly << 8;
        for xz in 0..256 {
            let d = if has_direct { direct_center[xz] } else { 0 };
            let ind = if has_indirect { indirect_center[xz].saturating_sub(decay) } else { 0 };
            sec[base + xz] = d.max(ind);
        }
    }
    pack_nibbles(&sec)
}

fn build_extreme_sky_light_below_single(sky: &[u8], occ: &[u8], has_occ: bool) -> Option<Arc<[u8; 2048]>> {
    let mut direct = [0u8; 256];
    let mut indirect = [0u8; 256];
    let mut has_direct = false;
    let mut has_indirect = false;
    for xz in 0..256 {
        let l = sky[xz];
        if l <= 1 || (has_occ && (occ[xz] & OCC_DOWN) != 0) {
            continue;
        }
        if l == 15 {
            direct[xz] = 15;
            has_direct = true;
        } else {
            indirect[xz] = l - 1;
            has_indirect = true;
        }
    }
    if !has_direct && !has_indirect {
        return None;
    }
    if has_direct {
        spread_void_plane_2d(&mut direct, 16);
    }
    if has_indirect {
        spread_void_plane_2d(&mut indirect, 16);
    }
    pack_void_sky_below(&direct, &indirect, has_direct, has_indirect)
}

fn build_extreme_sky_light_below_halo(sky: &[u8], occ: &[u8], has_occ: bool) -> Option<Arc<[u8; 2048]>> {
    let mut direct = [0u8; HALO_W * HALO_W];
    let mut indirect = [0u8; HALO_W * HALO_W];
    let mut has_direct = false;
    let mut has_indirect = false;
    for hz in 0..HALO_W {
        let zoff = hz * HALO_STRIDE_Z;
        let poff = hz * HALO_W;
        for hx in 0..HALO_W {
            let l = sky[zoff + hx];
            if l <= 1 || (has_occ && (occ[zoff + hx] & OCC_DOWN) != 0) {
                continue;
            }
            if l == 15 {
                direct[poff + hx] = 15;
                has_direct = true;
            } else {
                indirect[poff + hx] = l - 1;
                has_indirect = true;
            }
        }
    }
    if !has_direct && !has_indirect {
        return None;
    }
    if has_direct {
        spread_void_plane_2d(&mut direct, HALO_W);
    }
    if has_indirect {
        spread_void_plane_2d(&mut indirect, HALO_W);
    }
    let mut d_center = [0u8; 256];
    let mut i_center = [0u8; 256];
    let mut any_d = false;
    let mut any_i = false;
    for lz in 0..16usize {
        let src = (HALO + lz) * HALO_W + HALO;
        let dst = lz << 4;
        for lx in 0..16usize {
            let dv = direct[src + lx];
            let iv = indirect[src + lx];
            d_center[dst + lx] = dv;
            i_center[dst + lx] = iv;
            any_d |= dv != 0;
            any_i |= iv != 0;
        }
    }
    pack_void_sky_below(&d_center, &i_center, any_d, any_i)
}

/// Exact 2D L1-distance light transform on a `w x w` empty air plane (O(w^2), zero allocs).
fn spread_void_plane_2d(plane: &mut [u8], w: usize) {
    for z in 0..w {
        let row = z * w;
        for x in 1..w {
            let v = plane[row + x - 1].saturating_sub(1);
            if v > plane[row + x] {
                plane[row + x] = v;
            }
        }
        for x in (0..w - 1).rev() {
            let v = plane[row + x + 1].saturating_sub(1);
            if v > plane[row + x] {
                plane[row + x] = v;
            }
        }
    }
    for z in 1..w {
        let prev = (z - 1) * w;
        let cur = z * w;
        for x in 0..w {
            let v = plane[prev + x].saturating_sub(1);
            if v > plane[cur + x] {
                plane[cur + x] = v;
            }
        }
    }
    for z in (0..w - 1).rev() {
        let next = (z + 1) * w;
        let cur = z * w;
        for x in 0..w {
            let v = plane[next + x].saturating_sub(1);
            if v > plane[cur + x] {
                plane[cur + x] = v;
            }
        }
    }
}

fn pack_void_section(center_plane: &[u8; 256], below: bool) -> Option<Arc<[u8; 2048]>> {
    let mut sec = [0u8; SECTION_CELLS];
    for ly in 0..16usize {
        let decay = if below { (15 - ly) as u8 } else { ly as u8 };
        let base = ly << 8;
        for xz in 0..256 {
            sec[base + xz] = center_plane[xz].saturating_sub(decay);
        }
    }
    pack_nibbles(&sec)
}

fn build_extreme_block_light_single(
    block: &[u8],
    occ: &[u8],
    has_occ: bool,
    boundary_row: usize,
    below: bool,
) -> Option<Arc<[u8; 2048]>> {
    let dir_bit = if below { OCC_DOWN } else { OCC_UP };
    let rbase = boundary_row * 256;
    let mut plane = [0u8; 256];
    let mut any = false;
    for xz in 0..256 {
        let l = block[rbase + xz];
        if l > 1 && (!has_occ || (occ[rbase + xz] & dir_bit) == 0) {
            plane[xz] = l - 1;
            any = true;
        }
    }
    if !any {
        return None;
    }
    spread_void_plane_2d(&mut plane, 16);
    pack_void_section(&plane, below)
}

fn build_extreme_block_light_halo(
    block: &[u8],
    occ: &[u8],
    has_occ: bool,
    boundary_row: usize,
    below: bool,
) -> Option<Arc<[u8; 2048]>> {
    let dir_bit = if below { OCC_DOWN } else { OCC_UP };
    let rbase = boundary_row * HALO_AREA;
    let mut plane = [0u8; HALO_W * HALO_W];
    let mut any = false;
    for hz in 0..HALO_W {
        let zoff = rbase + hz * HALO_STRIDE_Z;
        let poff = hz * HALO_W;
        for hx in 0..HALO_W {
            let l = block[zoff + hx];
            if l > 1 && (!has_occ || (occ[zoff + hx] & dir_bit) == 0) {
                plane[poff + hx] = l - 1;
                any = true;
            }
        }
    }
    if !any {
        return None;
    }
    spread_void_plane_2d(&mut plane, HALO_W);
    let mut center = [0u8; 256];
    let mut any_center = false;
    for lz in 0..16usize {
        let src = (HALO + lz) * HALO_W + HALO;
        let dst = lz << 4;
        for lx in 0..16usize {
            let v = plane[src + lx];
            center[dst + lx] = v;
            any_center |= v != 0;
        }
    }
    if !any_center {
        return None;
    }
    pack_void_section(&center, below)
}

fn seed_sky_single<const CHECK_OCC: bool>(
    sky: &mut [u8],
    absorb: &[u8],
    occ: &[u8],
    buckets: &mut [Vec<u32>; 16],
    sky_min_row: usize,
    max_row: usize,
    top_rows: usize,
) {
    #[inline(always)]
    fn can_spread<const CHECK_OCC: bool>(
        l: u8,
        from: usize,
        nb: usize,
        dir_bit: u8,
        opp_bit: u8,
        sky: &[u8],
        absorb: &[u8],
        occ: &[u8],
    ) -> bool {
        if sky[nb] + 1 >= l {
            return false;
        }
        if CHECK_OCC && ((occ[from] & dir_bit) != 0 || (occ[nb] & opp_bit) != 0) {
            return false;
        }
        let cost = absorb[nb].max(1);
        l > cost && (l - cost) > sky[nb]
    }

    if sky_min_row <= max_row {
        let sky_scan_end = (max_row + 1) * 256;
        for g in (sky_min_row * 256)..sky_scan_end {
            let l = sky[g];
            if l <= 1 {
                continue;
            }
            let x = g & 15;
            let z = (g >> 4) & 15;
            let y = g >> 8;
            let seed = (x > 0 && can_spread::<CHECK_OCC>(l, g, g - 1, OCC_WEST, OCC_EAST, sky, absorb, occ))
                || (x < 15 && can_spread::<CHECK_OCC>(l, g, g + 1, OCC_EAST, OCC_WEST, sky, absorb, occ))
                || (z > 0 && can_spread::<CHECK_OCC>(l, g, g - 16, OCC_NORTH, OCC_SOUTH, sky, absorb, occ))
                || (z < 15 && can_spread::<CHECK_OCC>(l, g, g + 16, OCC_SOUTH, OCC_NORTH, sky, absorb, occ))
                || (y > 0 && can_spread::<CHECK_OCC>(l, g, g - 256, OCC_DOWN, OCC_UP, sky, absorb, occ));
            if seed {
                buckets[l as usize].push(g as u32);
            }
        }
    }

    let rbase = max_row * 256;
    let has_row_above = max_row + 1 < top_rows;
    for xz in 0..256 {
        let g = rbase + xz;
        if sky[g] != 0 {
            continue;
        }
        if CHECK_OCC {
            if (occ[g] & OCC_UP) != 0 {
                continue;
            }
            if has_row_above && (occ[g + 256] & OCC_DOWN) != 0 {
                continue;
            }
        }
        let cost = absorb[g].max(1);
        if 15 > cost {
            let nl = 15 - cost;
            sky[g] = nl;
            if nl > 1 {
                buckets[nl as usize].push(g as u32);
            }
        }
    }
}

fn fill_props(
    s: &Section,
    lut: &[u16],
    base: usize,
    total_cells: usize,
    absorb: &mut [u8],
    occ_all: &mut [u8],
    has_occ: &mut bool,
    emitters: &mut Vec<(u32, u8)>,
) {
    match &s.blocks {
        None => {
            let v = lut.get(s.single as usize).copied().unwrap_or(0);
            let e = ((v >> 4) & 0x0F) as u8;
            let oc = (v >> 8) as u8;
            absorb.fill((v & 0x0F) as u8);
            if oc != 0 && !*has_occ {
                occ_all[..total_cells].fill(0);
                *has_occ = true;
            }
            if *has_occ {
                occ_all[base..base + SECTION_CELLS].fill(oc);
            }
            if e > 0 {
                emitters.reserve(SECTION_CELLS);
                for i in 0..SECTION_CELLS {
                    emitters.push(((base + i) as u32, e));
                }
            }
        }
        Some(arr) => {
            for i in 0..SECTION_CELLS {
                let v = lut.get(arr[i] as usize).copied().unwrap_or(0);
                absorb[i] = (v & 0x0F) as u8;
                let oc = (v >> 8) as u8;
                if oc != 0 {
                    if !*has_occ {
                        occ_all[..total_cells].fill(0);
                        *has_occ = true;
                    }
                    occ_all[base + i] = oc;
                } else if *has_occ {
                    occ_all[base + i] = 0;
                }
                if (v & 0x00F0) != 0 {
                    emitters.push(((base + i) as u32, ((v >> 4) & 0x0F) as u8));
                }
            }
        }
    }
}

/// Dial's 15-bucket flood: pops brighter levels first so every cell relaxes at most once.
fn spread_dial<const CHECK_OCC: bool>(
    light: &mut [u8],
    absorb: &[u8],
    occ: &[u8],
    buckets: &mut [Vec<u32>; 16],
    top_row: usize,
) {
    #[inline(always)]
    fn relax<const CHECK_OCC: bool>(
        from_occ: u8,
        nb: usize,
        dir_bit: u8,
        opp_bit: u8,
        l: u8,
        light: &mut [u8],
        absorb: &[u8],
        occ: &[u8],
        buckets: &mut [Vec<u32>; 16],
    ) {
        if CHECK_OCC && ((from_occ & dir_bit) != 0 || (occ[nb] & opp_bit) != 0) {
            return;
        }
        let cost = absorb[nb].max(1);
        if l > cost {
            let nl = l - cost;
            if nl > light[nb] {
                light[nb] = nl;
                if nl > 1 {
                    buckets[nl as usize].push(nb as u32);
                }
            }
        }
    }

    for lvl in (2..=15usize).rev() {
        let l = lvl as u8;
        while let Some(g_u32) = buckets[lvl].pop() {
            let g = g_u32 as usize;
            if light[g] != l {
                continue;
            }
            let fo = if CHECK_OCC { occ[g] } else { 0 };
            let x = g & 15;
            let z = (g >> 4) & 15;
            let y = g >> 8;
            if x > 0 {
                relax::<CHECK_OCC>(fo, g - 1, OCC_WEST, OCC_EAST, l, light, absorb, occ, buckets);
            }
            if x < 15 {
                relax::<CHECK_OCC>(fo, g + 1, OCC_EAST, OCC_WEST, l, light, absorb, occ, buckets);
            }
            if z > 0 {
                relax::<CHECK_OCC>(fo, g - 16, OCC_NORTH, OCC_SOUTH, l, light, absorb, occ, buckets);
            }
            if z < 15 {
                relax::<CHECK_OCC>(fo, g + 16, OCC_SOUTH, OCC_NORTH, l, light, absorb, occ, buckets);
            }
            if y > 0 {
                relax::<CHECK_OCC>(fo, g - 256, OCC_DOWN, OCC_UP, l, light, absorb, occ, buckets);
            }
            if y < top_row {
                relax::<CHECK_OCC>(fo, g + 256, OCC_UP, OCC_DOWN, l, light, absorb, occ, buckets);
            }
        }
    }
}

/// Pack 4096 values (0..15) into the vanilla nibble layout. None when all zero.
/// Shares the static `FULL_SKY` singleton when every cell is 15.
fn pack_nibbles(vals: &[u8]) -> Option<Arc<[u8; 2048]>> {
    let mut or_acc = 0u64;
    let mut and_acc = u64::MAX;
    for c in vals.chunks_exact(8) {
        let w = u64::from_ne_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]);
        or_acc |= w;
        and_acc &= w;
    }
    if or_acc == 0 {
        return None;
    }
    if and_acc == 0x0F0F_0F0F_0F0F_0F0F {
        return Some(full_sky_arc());
    }
    let mut arc = Arc::new([0u8; 2048]);
    if let Some(out) = Arc::get_mut(&mut arc) {
        for i in 0..2048 {
            out[i] = (vals[2 * i] & 15) | ((vals[2 * i + 1] & 15) << 4);
        }
    }
    Some(arc)
}

#[cfg(test)]
#[path = "light_tests.rs"]
mod tests;

#[cfg(test)]
mod custom_dim_tests {
    use super::*;
    use crate::chunk::{Chunk, ChunkPos};
    use crate::dim::DimensionId;

    fn nibble(arr: &[u8; 2048], i: usize) -> u8 {
        let b = arr[i >> 1];
        if i & 1 == 0 { b & 15 } else { b >> 4 }
    }

    fn sec_light(sec: Option<&Arc<[u8; 2048]>>, x: usize, ly: usize, z: usize) -> u8 {
        sec.map_or(0, |a| nibble(a, (ly << 8) | (z << 4) | x))
    }

    #[test]
    fn tall_48_section_chunk_single_and_halo_lighting() {
        rine_data::init();
        let stone = rine_data::get().blocks.default_state("stone");
        let glow = rine_data::get().blocks.default_state("glowstone");

        let mut chunk = Chunk::new_with_bounds(ChunkPos::new(0, 0), DimensionId::Overworld, -64, 48);
        chunk.set(8, 660, 8, glow);
        chunk.set(8, 662, 8, stone);

        light_chunk(&mut chunk);
        assert!(!chunk.light_complete);
        let ly_660 = (660 - (-64)) as usize & 15;
        let ly_661 = (661 - (-64)) as usize & 15;
        let s45 = &chunk.sections[45];
        assert_eq!(sec_light(s45.block_light.as_ref(), 9, ly_660, 8), 14);
        assert_eq!(sec_light(s45.sky.as_ref(), 9, ly_660, 8), 15);
        assert_eq!(sec_light(s45.sky.as_ref(), 8, ly_661, 8), 14);

        let mut nb = Chunk::new_with_bounds(ChunkPos::new(1, 0), DimensionId::Overworld, -64, 48);
        nb.set(0, 660, 8, stone);
        let nbs: [Option<&Chunk>; 8] = [None, None, None, None, Some(&nb), None, None, None];
        let mut chunk2 = Chunk::new_with_bounds(ChunkPos::new(0, 0), DimensionId::Overworld, -64, 48);
        chunk2.set(8, 660, 8, glow);
        chunk2.set(8, 662, 8, stone);

        light_chunk_with_neighbors(&mut chunk2, &nbs);
        let s45_halo = &chunk2.sections[45];
        assert_eq!(sec_light(s45_halo.block_light.as_ref(), 9, ly_660, 8), 14);
        assert_eq!(sec_light(s45_halo.sky.as_ref(), 9, ly_660, 8), 15);
        assert_eq!(sec_light(s45_halo.sky.as_ref(), 8, ly_661, 8), 14);
    }
}
