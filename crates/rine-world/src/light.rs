//! Lighting for a single chunk. Only data inside the chunk is used: block light
//! treats neighbours as dark, sky light treats the space above as open sky.
//!
//! Flat cell index `g = sy * 4096 + ((y & 15) << 8) | (z << 4) | x`, where `sy`
//! is the section index (0 = bottom). This is the section-local index shifted by
//! the section base, so `g >> 8` is the global row `sy * 16 + (y & 15)`.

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

struct LightScratch {
    absorb: Box<[u8; VOL]>,
    sky: Box<[u8; VOL]>,
    block: Box<[u8; VOL]>,
    emitters: Vec<(u32, u8)>,
    buckets: [Vec<u32>; 16],
}

impl Default for LightScratch {
    fn default() -> Self {
        Self {
            absorb: Box::new([0u8; VOL]),
            sky: Box::new([0u8; VOL]),
            block: Box::new([0u8; VOL]),
            emitters: Vec::with_capacity(256),
            buckets: std::array::from_fn(|i| if i >= 2 { Vec::with_capacity(1024) } else { Vec::new() }),
        }
    }
}

fn light_lut() -> &'static [u8] {
    static LUT: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let blocks = &rine_data::get().blocks;
        (0..blocks.states.len())
            .map(|i| {
                let st = blocks.state(i as u16);
                (st.light_emit << 4) | (st.light_block & 0x0F)
            })
            .collect()
    })
}

/// Compute sky light and block light for all sections of a chunk, using only data inside this chunk (treat neighbors as dark for block light, and as open sky above for sky light). Fills section.sky and section.block_light (Some(Box<[u8;2048]>) or None when all zero).
pub fn light_chunk(chunk: &mut Chunk) {
    thread_local! {
        static SCRATCH: std::cell::RefCell<LightScratch> = std::cell::RefCell::new(LightScratch::default());
    }
    SCRATCH.with(|cell| match cell.try_borrow_mut() {
        Ok(mut sc) => light_chunk_with(chunk, &mut sc),
        Err(_) => light_chunk_with(chunk, &mut LightScratch::default()),
    });
}

struct HaloScratch {
    absorb: Box<[u8; HALO_VOL]>,
    sky: Box<[u8; HALO_VOL]>,
    block: Box<[u8; HALO_VOL]>,
    emitters: Vec<(u32, u8)>,
    buckets: [Vec<u32>; 16],
    out_sec: [u8; SECTION_CELLS],
}

impl Default for HaloScratch {
    fn default() -> Self {
        Self {
            absorb: Box::new([0u8; HALO_VOL]),
            sky: Box::new([0u8; HALO_VOL]),
            block: Box::new([0u8; HALO_VOL]),
            emitters: Vec::with_capacity(512),
            buckets: std::array::from_fn(|i| if i >= 2 { Vec::with_capacity(2048) } else { Vec::new() }),
            out_sec: [0u8; SECTION_CELLS],
        }
    }
}

/// Compute sky light and block light for `chunk` with its 3x3 horizontal neighbor halo (`NB_OFFSETS`).
/// Light within `14` blocks of any chunk border propagates seamlessly from/to neighbors without stale ghost light.
pub fn light_chunk_with_neighbors(chunk: &mut Chunk, neighbors: &[Option<&Chunk>; 8]) {
    if neighbors.iter().all(Option::is_none) {
        light_chunk(chunk);
        return;
    }
    thread_local! {
        static HALO_SCRATCH: std::cell::RefCell<HaloScratch> = std::cell::RefCell::new(HaloScratch::default());
    }
    HALO_SCRATCH.with(|cell| match cell.try_borrow_mut() {
        Ok(mut sc) => light_chunk_halo_with(chunk, neighbors, &mut sc),
        Err(_) => light_chunk_halo_with(chunk, neighbors, &mut HaloScratch::default()),
    });
}

fn light_chunk_halo_with(chunk: &mut Chunk, neighbors: &[Option<&Chunk>; 8], sc: &mut HaloScratch) {
    let lut = light_lut();
    let mut top = 0usize;
    for (sy, s) in chunk.sections.iter().enumerate() {
        if s.non_air > 0 {
            top = top.max(sy + 1);
        }
    }
    for nb in neighbors.iter().flatten() {
        for (sy, s) in nb.sections.iter().enumerate() {
            if s.non_air > 0 {
                top = top.max(sy + 1);
            }
        }
    }
    if top == 0 {
        for s in &mut chunk.sections {
            s.sky = Some(full_sky_arc());
            s.block_light = None;
        }
        return;
    }

    sc.emitters.clear();
    let mut grid_chunks: [Option<&Chunk>; 9] = [None; 9];
    grid_chunks[0] = neighbors[0];
    grid_chunks[1] = neighbors[1];
    grid_chunks[2] = neighbors[2];
    grid_chunks[3] = neighbors[3];
    grid_chunks[4] = Some(chunk);
    grid_chunks[5] = neighbors[4];
    grid_chunks[6] = neighbors[5];
    grid_chunks[7] = neighbors[6];
    grid_chunks[8] = neighbors[7];

    // Fill 44x44 horizontal slice per row `[0..top*16]`, leaving padding `[44..64]` untouched.
    for sy in 0..top {
        let mut all_uniform_air = true;
        for g_idx in 0..9usize {
            let Some(c) = grid_chunks[g_idx] else { continue };
            let s = &c.sections[sy];
            if s.blocks.is_some() || lut.get(s.single as usize).copied().unwrap_or(0) != 0 {
                all_uniform_air = false;
                break;
            }
        }
        if all_uniform_air {
            for ly in 0..16usize {
                let rbase = (sy * 16 + ly) * HALO_AREA;
                for hz in 0..HALO_W {
                    let zbase = rbase + hz * HALO_STRIDE_Z;
                    sc.absorb[zbase..zbase + HALO_W].fill(0);
                }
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
            let Some(c) = grid_chunks[g_idx] else {
                for ly in 0..16usize {
                    let rbase = (sy * 16 + ly) * HALO_AREA;
                    for dz in 0..(lz1 - lz0) {
                        let off = rbase + (hz0 + dz) * HALO_STRIDE_Z + hx0;
                        sc.absorb[off..off + nx].fill(0);
                    }
                }
                continue;
            };
            let s = &c.sections[sy];
            match &s.blocks {
                None => {
                    let v = lut.get(s.single as usize).copied().unwrap_or(0);
                    let ab = v & 0x0F;
                    let em = v >> 4;
                    for ly in 0..16usize {
                        let row = sy * 16 + ly;
                        let rbase = row * HALO_AREA;
                        for dz in 0..(lz1 - lz0) {
                            let off = rbase + (hz0 + dz) * HALO_STRIDE_Z + hx0;
                            sc.absorb[off..off + nx].fill(ab);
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
                        let row = sy * 16 + ly;
                        let rbase = row * HALO_AREA;
                        let ly_base = ly << 8;
                        for dz in 0..(lz1 - lz0) {
                            let lz = lz0 + dz;
                            let src_off = ly_base | (lz << 4) | lx0;
                            let dst_off = rbase + (hz0 + dz) * HALO_STRIDE_Z + hx0;
                            for dx in 0..nx {
                                let v = lut.get(arr[src_off + dx] as usize).copied().unwrap_or(0);
                                sc.absorb[dst_off + dx] = v & 0x0F;
                                if v >= 16 {
                                    sc.emitters.push(((dst_off + dx) as u32, v >> 4));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Sky light sweep over the 44x44 halo.
    let mut col_sky = [15u8; HALO_AREA];
    let mut all_15 = true;
    let mut sky_min_row = top * 16;
    let mut sky_max_row: Option<usize> = None;
    'sky_halo: for sy in (0..top).rev() {
        for ly in (0..16).rev() {
            let row = sy * 16 + ly;
            let rbase = row * HALO_AREA;
            let mut row_or = 0u8;
            let mut row_and = 0xFFu8;
            for hz in 0..HALO_W {
                let zoff = hz * HALO_STRIDE_Z;
                let dst_z = rbase + zoff;
                for hx in 0..HALO_W {
                    let a = sc.absorb[dst_z + hx];
                    if a > 0 {
                        col_sky[zoff + hx] = col_sky[zoff + hx].saturating_sub(a);
                    }
                    let l = col_sky[zoff + hx];
                    sc.sky[dst_z + hx] = l;
                    row_or |= l;
                    row_and &= l;
                }
            }
            if row_and != 15 {
                if sky_max_row.is_none() {
                    sky_max_row = Some(row);
                }
                all_15 = false;
            }
            if row_or != 0 {
                sky_min_row = row;
            } else {
                for clr_row in 0..row {
                    let cbase = clr_row * HALO_AREA;
                    for hz in 0..HALO_W {
                        let off = cbase + hz * HALO_STRIDE_Z;
                        sc.sky[off..off + HALO_W].fill(0);
                    }
                }
                break 'sky_halo;
            }
        }
    }

    for b in &mut sc.buckets[2..] {
        b.clear();
    }
    #[inline(always)]
    fn can_spread_halo(l: u8, nb: usize, sky: &[u8], absorb: &[u8]) -> bool {
        if sky[nb] + 1 >= l {
            return false;
        }
        let cost = absorb[nb].max(1);
        l > cost && (l - cost) > sky[nb]
    }
    if let Some(max_row) = sky_max_row {
        let _ = all_15;
        if sky_min_row <= max_row {
            for row in sky_min_row..=max_row {
                let rbase = row * HALO_AREA;
                for hz in 0..HALO_W {
                    let zoff = rbase + hz * HALO_STRIDE_Z;
                    for hx in 0..HALO_W {
                        let g = zoff + hx;
                        let l = sc.sky[g];
                        if l <= 1 {
                            continue;
                        }
                        let seed = (hx > 0 && can_spread_halo(l, g - 1, &sc.sky[..], &sc.absorb[..]))
                            || (hx + 1 < HALO_W && can_spread_halo(l, g + 1, &sc.sky[..], &sc.absorb[..]))
                            || (hz > 0 && can_spread_halo(l, g - HALO_STRIDE_Z, &sc.sky[..], &sc.absorb[..]))
                            || (hz + 1 < HALO_W && can_spread_halo(l, g + HALO_STRIDE_Z, &sc.sky[..], &sc.absorb[..]))
                            || (row > 0 && can_spread_halo(l, g - HALO_AREA, &sc.sky[..], &sc.absorb[..]));
                        if seed {
                            sc.buckets[l as usize].push(g as u32);
                        }
                    }
                }
            }
            spread_dial_halo(&mut sc.sky[..], &sc.absorb[..], &mut sc.buckets, max_row);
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
        let hi = ((max_row + 14) >> 4).min(SECTIONS - 1) + 1;
        if hi > top {
            for row in (top * 16)..(hi * 16) {
                let rbase = row * HALO_AREA;
                for hz in 0..HALO_W {
                    let off = rbase + hz * HALO_STRIDE_Z;
                    sc.absorb[off..off + HALO_W].fill(0);
                }
            }
        }
        for row in (lo * 16)..(hi * 16) {
            let rbase = row * HALO_AREA;
            for hz in 0..HALO_W {
                let off = rbase + hz * HALO_STRIDE_Z;
                sc.block[off..off + HALO_W].fill(0);
            }
        }
        for &(g, e) in &sc.emitters {
            sc.block[g as usize] = e;
            if e > 1 {
                sc.buckets[e as usize].push(g);
            }
        }
        spread_dial_halo(&mut sc.block[..], &sc.absorb[..], &mut sc.buckets, hi * 16 - 1);
        (lo, hi)
    } else {
        (0, 0)
    };

    let sky_pack_top = sky_max_row.map_or(0, |r| (r >> 4) + 1);
    for (sy, s) in chunk.sections.iter_mut().enumerate() {
        s.sky = if sy < sky_pack_top {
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

fn spread_dial_halo(light: &mut [u8], absorb: &[u8], buckets: &mut [Vec<u32>; 16], top_row: usize) {
    #[inline(always)]
    fn relax(nb: usize, l: u8, light: &mut [u8], absorb: &[u8], buckets: &mut [Vec<u32>; 16]) {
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
            let hx = g & 63;
            let hz = (g >> 6) & 63;
            let row = g >> 12;
            if hx > 0 {
                relax(g - 1, l, light, absorb, buckets);
            }
            if hx + 1 < HALO_W {
                relax(g + 1, l, light, absorb, buckets);
            }
            if hz > 0 {
                relax(g - HALO_STRIDE_Z, l, light, absorb, buckets);
            }
            if hz + 1 < HALO_W {
                relax(g + HALO_STRIDE_Z, l, light, absorb, buckets);
            }
            if row > 0 {
                relax(g - HALO_AREA, l, light, absorb, buckets);
            }
            if row < top_row {
                relax(g + HALO_AREA, l, light, absorb, buckets);
            }
        }
    }
}

fn light_chunk_with(chunk: &mut Chunk, sc: &mut LightScratch) {
    let lut = light_lut();
    let mut top: usize = 0; // number of sections up to and including the highest non-air one
    for (sy, s) in chunk.sections.iter().enumerate() {
        if s.non_air > 0 {
            top = sy + 1;
        }
    }
    if top == 0 {
        for s in &mut chunk.sections {
            s.sky = Some(full_sky_arc());
            s.block_light = None;
        }
        return;
    }

    sc.emitters.clear();
    for sy in 0..top {
        let base = sy * SECTION_CELLS;
        fill_props(
            &chunk.sections[sy],
            lut,
            base,
            &mut sc.absorb[base..base + SECTION_CELLS],
            &mut sc.emitters,
        );
    }

    // Sky light: uniform-air section skip + row-sequential top-down column sweep with early zero-extinction break.
    let mut col_sky = [15u8; 256];
    let mut all_15 = true;
    let mut sky_min_row = top * 16;
    let mut sky_max_row: Option<usize> = None;
    'sky_sweep: for sy in (0..top).rev() {
        let s = &chunk.sections[sy];
        let sbase = sy * SECTION_CELLS;
        if s.blocks.is_none() && sc.absorb[sbase] == 0 {
            if !all_15 {
                for y in 0..16 {
                    let rbase = sbase + y * 256;
                    sc.sky[rbase..rbase + 256].copy_from_slice(&col_sky);
                }
                sky_min_row = sy * 16;
            }
            continue;
        }
        for y in (0..16).rev() {
            let row = sy * 16 + y;
            let base = row * 256;
            let mut row_or = 0u8;
            let mut row_and = 0xFFu8;
            for xz in 0..256 {
                let a = sc.absorb[base + xz];
                if a > 0 {
                    col_sky[xz] = col_sky[xz].saturating_sub(a);
                }
                let l = col_sky[xz];
                sc.sky[base + xz] = l;
                row_or |= l;
                row_and &= l;
            }
            if row_and != 15 {
                if sky_max_row.is_none() {
                    sky_max_row = Some(row);
                }
                all_15 = false;
            }
            if row_or != 0 {
                sky_min_row = row;
            } else {
                sc.sky[..base].fill(0);
                break 'sky_sweep;
            }
        }
    }

    // Frontier-only seeding into Dial's 15-bucket queue using inlined 5-dir checks (skipping y + 1 since col_sky is non-increasing downward).
    for b in &mut sc.buckets[2..] {
        b.clear();
    }
    #[inline(always)]
    fn can_spread(l: u8, nb: usize, sky: &[u8], absorb: &[u8]) -> bool {
        if sky[nb] + 1 >= l {
            return false;
        }
        let cost = absorb[nb].max(1);
        l > cost && (l - cost) > sky[nb]
    }
    if let Some(max_row) = sky_max_row {
        if sky_min_row <= max_row {
            let sky_scan_end = (max_row + 1) * 256;
            for g in (sky_min_row * 256)..sky_scan_end {
                let l = sc.sky[g];
                if l <= 1 {
                    continue;
                }
                let x = g & 15;
                let z = (g >> 4) & 15;
                let y = g >> 8;
                let seed = (x > 0 && can_spread(l, g - 1, &sc.sky[..], &sc.absorb[..]))
                    || (x < 15 && can_spread(l, g + 1, &sc.sky[..], &sc.absorb[..]))
                    || (z > 0 && can_spread(l, g - 16, &sc.sky[..], &sc.absorb[..]))
                    || (z < 15 && can_spread(l, g + 16, &sc.sky[..], &sc.absorb[..]))
                    || (y > 0 && can_spread(l, g - 256, &sc.sky[..], &sc.absorb[..]));
                if seed {
                    sc.buckets[l as usize].push(g as u32);
                }
            }
            spread_dial(&mut sc.sky[..], &sc.absorb[..], &mut sc.buckets, max_row);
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
        let hi = ((max_row + 14) >> 4).min(SECTIONS - 1) + 1;
        if hi > top {
            sc.absorb[top * SECTION_CELLS..hi * SECTION_CELLS].fill(0);
        }
        sc.block[lo * SECTION_CELLS..hi * SECTION_CELLS].fill(0);
        for &(g, e) in &sc.emitters {
            let gi = g as usize;
            sc.block[gi] = e;
            if e > 1 {
                sc.buckets[e as usize].push(g);
            }
        }
        spread_dial(&mut sc.block[..], &sc.absorb[..], &mut sc.buckets, hi * 16 - 1);
        (lo, hi)
    } else {
        (0, 0)
    };

    let sky_pack_top = sky_max_row.map_or(0, |r| (r >> 4) + 1);
    for (sy, s) in chunk.sections.iter_mut().enumerate() {
        let base = sy * SECTION_CELLS;
        s.sky = if sy < sky_pack_top { pack_nibbles(&sc.sky[base..base + SECTION_CELLS]) } else { Some(full_sky_arc()) };
        s.block_light = if any_emit && sy >= bl_lo_sec && sy < bl_hi_sec { pack_nibbles(&sc.block[base..base + SECTION_CELLS]) } else { None };
    }
}

fn fill_props(s: &Section, lut: &[u8], base: usize, absorb: &mut [u8], emitters: &mut Vec<(u32, u8)>) {
    match &s.blocks {
        None => {
            let v = lut.get(s.single as usize).copied().unwrap_or(0);
            let e = v >> 4;
            absorb.fill(v & 0x0F);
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
                absorb[i] = v & 0x0F;
                if v >= 16 {
                    emitters.push(((base + i) as u32, v >> 4));
                }
            }
        }
    }
}

/// Neighbours of flat cell `g` inside `[0, top_row]` (6 directions).
#[cfg(test)]
#[inline]
fn neighbors_bounded(g: usize, top_row: usize) -> ([usize; 6], usize) {
    let mut out = [0usize; 6];
    let mut n = 0;
    let x = g & 15;
    let z = (g >> 4) & 15;
    let y = g >> 8;
    if x > 0 {
        out[n] = g - 1;
        n += 1;
    }
    if x < 15 {
        out[n] = g + 1;
        n += 1;
    }
    if z > 0 {
        out[n] = g - 16;
        n += 1;
    }
    if z < 15 {
        out[n] = g + 16;
        n += 1;
    }
    if y > 0 {
        out[n] = g - 256;
        n += 1;
    }
    if y < top_row {
        out[n] = g + 256;
        n += 1;
    }
    (out, n)
}

/// Dial's 15-bucket flood: pops brighter levels first so every cell relaxes at most once.
fn spread_dial(light: &mut [u8], absorb: &[u8], buckets: &mut [Vec<u32>; 16], top_row: usize) {
    #[inline(always)]
    fn relax(nb: usize, l: u8, light: &mut [u8], absorb: &[u8], buckets: &mut [Vec<u32>; 16]) {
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
            let x = g & 15;
            let z = (g >> 4) & 15;
            let y = g >> 8;
            if x > 0 {
                relax(g - 1, l, light, absorb, buckets);
            }
            if x < 15 {
                relax(g + 1, l, light, absorb, buckets);
            }
            if z > 0 {
                relax(g - 16, l, light, absorb, buckets);
            }
            if z < 15 {
                relax(g + 16, l, light, absorb, buckets);
            }
            if y > 0 {
                relax(g - 256, l, light, absorb, buckets);
            }
            if y < top_row {
                relax(g + 256, l, light, absorb, buckets);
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
mod tests {
    use super::*;
    use crate::chunk::{Chunk, ChunkPos, MIN_Y};

    fn nibble(arr: &[u8; 2048], i: usize) -> u8 {
        let b = arr[i >> 1];
        if i & 1 == 0 {
            b & 15
        } else {
            b >> 4
        }
    }

    #[test]
    fn empty_chunk_is_full_sky() {
        rine_data::init();
        let mut chunk = Chunk::new(ChunkPos::new(0, 0));
        light_chunk(&mut chunk);
        for s in &chunk.sections {
            let sky = s.sky.as_ref().expect("sky present");
            assert!(sky.iter().all(|&b| b == 0xFF));
            assert!(s.block_light.is_none());
        }
    }

    #[test]
    fn glowstone_block_light_spreads() {
        rine_data::init();
        let glow = rine_data::get().blocks.default_state("glowstone");
        let mut chunk = Chunk::new(ChunkPos::new(0, 0));
        chunk.set(8, 50, 8, glow);
        light_chunk(&mut chunk);

        let sy = ((50 - MIN_Y) >> 4) as usize;
        let ly = ((50 - MIN_Y) & 15) as usize;
        let s = &chunk.sections[sy];
        let bl = s.block_light.as_ref().expect("block light present");
        let at = |x: usize, z: usize| (ly << 8) | (z << 4) | x;
        assert_eq!(nibble(bl, at(8, 8)), 15);
        assert_eq!(nibble(bl, at(9, 8)), 14);
        assert_eq!(nibble(bl, at(10, 8)), 13);
    }

    fn ref_fill_props(s: &Section, blocks: &rine_data::blocks::Blocks, emit: &mut [u8], absorb: &mut [u8]) {
        match &s.blocks {
            None => {
                let st = blocks.state(s.single);
                emit.fill(st.light_emit);
                absorb.fill(st.light_block);
            }
            Some(arr) => {
                for i in 0..SECTION_CELLS {
                    let st = blocks.state(arr[i]);
                    emit[i] = st.light_emit;
                    absorb[i] = st.light_block;
                }
            }
        }
    }

    fn ref_spread(light: &mut [u8], absorb: &[u8], queue: &mut Vec<u32>, top_row: usize) {
        let mut head = 0;
        while head < queue.len() {
            let g = queue[head] as usize;
            head += 1;
            let l = light[g];
            if l <= 1 {
                continue;
            }
            let (nbs, n) = neighbors_bounded(g, top_row);
            for &nb in &nbs[..n] {
                let cost = absorb[nb].max(1);
                if l > cost {
                    let nl = l - cost;
                    if nl > light[nb] {
                        light[nb] = nl;
                        queue.push(nb as u32);
                    }
                }
            }
        }
        queue.clear();
    }

    /// Naive reference implementation matching the original full-queue algorithm.
    fn light_chunk_ref(chunk: &mut Chunk) {
        let blocks = &rine_data::get().blocks;
        let mut emit = vec![0u8; VOL];
        let mut absorb = vec![0u8; VOL];
        let mut top = 0usize;
        for (sy, s) in chunk.sections.iter().enumerate() {
            if s.non_air > 0 {
                top = sy + 1;
            }
            ref_fill_props(s, blocks, &mut emit[sy * SECTION_CELLS..(sy + 1) * SECTION_CELLS], &mut absorb[sy * SECTION_CELLS..(sy + 1) * SECTION_CELLS]);
        }
        let mut sky = vec![0u8; VOL];
        sky[top * SECTION_CELLS..].fill(15);
        for z in 0..16 {
            for x in 0..16 {
                let mut l = 15u8;
                for sy in (0..top).rev() {
                    for y in (0..16).rev() {
                        let g = sy * SECTION_CELLS + (y << 8) + (z << 4) + x;
                        let a = absorb[g];
                        if a > 0 {
                            l = l.saturating_sub(a);
                        }
                        sky[g] = l;
                    }
                }
            }
        }
        let top_row = SECTIONS * 16 - 1;
        let mut queue: Vec<u32> = (0..VOL).filter(|&g| sky[g] > 1).map(|g| g as u32).collect();
        ref_spread(&mut sky, &absorb, &mut queue, top_row);

        let mut block = vec![0u8; VOL];
        for g in 0..VOL {
            if emit[g] > 0 {
                block[g] = emit[g];
                queue.push(g as u32);
            }
        }
        ref_spread(&mut block, &absorb, &mut queue, top_row);
        for (sy, s) in chunk.sections.iter_mut().enumerate() {
            let base = sy * SECTION_CELLS;
            s.sky = pack_nibbles(&sky[base..base + SECTION_CELLS]);
            s.block_light = pack_nibbles(&block[base..base + SECTION_CELLS]);
        }
    }

    #[test]
    fn optimized_light_matches_reference_across_generated_and_edge_chunks() {
        rine_data::init();
        let glow = rine_data::get().blocks.default_state("glowstone");
        // Edge case: glowstone at top row of section 4 (spills upward into all-air section 5)
        let mut edge = Chunk::new(ChunkPos::new(0, 0));
        edge.set(8, MIN_Y + 4 * 16 + 15, 8, glow);
        let mut edge_ref = edge.clone();
        light_chunk(&mut edge);
        light_chunk_ref(&mut edge_ref);
        for sy in 0..SECTIONS {
            assert_eq!(edge.sections[sy].sky, edge_ref.sections[sy].sky, "edge sky {sy}");
            assert_eq!(edge.sections[sy].block_light, edge_ref.sections[sy].block_light, "edge block {sy}");
        }

        let g = crate::gen::Generator::with_options(2024, true);
        for &(cx, cz) in &[(0, 0), (1, 0), (0, 1), (-3, 5), (7, -4)] {
            let mut c = g.generate(ChunkPos::new(cx, cz));
            c.set(4, 70, 4, glow);
            let mut c_ref = c.clone();
            light_chunk(&mut c);
            light_chunk_ref(&mut c_ref);
            for sy in 0..SECTIONS {
                assert_eq!(c.sections[sy].sky, c_ref.sections[sy].sky, "gen ({cx},{cz}) sky {sy}");
                assert_eq!(c.sections[sy].block_light, c_ref.sections[sy].block_light, "gen ({cx},{cz}) block {sy}");
            }
        }
    }

    #[test]
    fn sparse_emitters_and_sky_cutoff_match_reference_at_section_boundaries() {
        rine_data::init();
        let blocks = &rine_data::get().blocks;
        let stone = blocks.default_state("stone");
        let glass = blocks.default_state("glass");
        let glow = blocks.default_state("glowstone");

        let assert_matches = |label: &str, mut c: Chunk| {
            let mut c_ref = c.clone();
            light_chunk(&mut c);
            light_chunk_ref(&mut c_ref);
            for sy in 0..SECTIONS {
                assert_eq!(c.sections[sy].sky, c_ref.sections[sy].sky, "{label} sky {sy}");
                assert_eq!(c.sections[sy].block_light, c_ref.sections[sy].block_light, "{label} block {sy}");
            }
        };

        // 1. Solid opaque roof at y=0 of section 4 (sky_min_row > sky_max_row).
        let mut roof = Chunk::new(ChunkPos::new(2, 2));
        for x in 0..16 {
            for z in 0..16 {
                roof.set(x, MIN_Y + 4 * 16, z, stone);
            }
        }
        assert_matches("opaque_roof", roof);

        // 2. All-transparent non-air glass section (`non_air > 0`, `all_15 == true`).
        let mut transparent = Chunk::new(ChunkPos::new(3, 3));
        transparent.set(4, MIN_Y + 5 * 16 + 7, 9, glass);
        assert_matches("all_transparent", transparent);

        // 3. Emitters at section boundaries + uniform glowstone section.
        let mut bounds = Chunk::new(ChunkPos::new(4, 4));
        for &(x, y, z) in &[(0, MIN_Y, 0), (15, MIN_Y + 14, 15), (8, MIN_Y + 15, 8), (8, MIN_Y + 16, 8), (1, MIN_Y + 30, 1), (2, MIN_Y + 31, 2)] {
            bounds.set(x, y, z, glow);
        }
        assert_matches("section_boundary_emitters", bounds);

        let mut uniform_glow = Chunk::new(ChunkPos::new(5, 5));
        uniform_glow.sections[6] = Section {
            non_air: 4096,
            fluids: 0,
            ticking: 0,
            single: glow,
            blocks: None,
            biomes: [0; 64],
            sky: None,
            block_light: None,
        };
        assert_matches("uniform_glow_section", uniform_glow);
    }

    #[test]
    fn cross_chunk_neighbors_none_matches_single_chunk() {
        rine_data::init();
        let g = crate::gen::Generator::with_options(4242, true);
        let mut c1 = g.generate(ChunkPos::new(0, 0));
        let mut c2 = c1.clone();
        light_chunk(&mut c1);
        light_chunk_with_neighbors(&mut c2, &[None; 8]);
        for sy in 0..SECTIONS {
            assert_eq!(c1.sections[sy].sky, c2.sections[sy].sky, "none sky {sy}");
            assert_eq!(c1.sections[sy].block_light, c2.sections[sy].block_light, "none block {sy}");
        }
    }

    #[test]
    fn cross_chunk_torch_and_overhang_propagate_and_clear_without_ghost_light() {
        rine_data::init();
        let blocks = &rine_data::get().blocks;
        let glow = blocks.default_state("glowstone");
        let stone = blocks.default_state("stone");

        let mut c00 = Chunk::new(ChunkPos::new(0, 0));
        let mut c10 = Chunk::new(ChunkPos::new(1, 0));
        let c01 = Chunk::new(ChunkPos::new(0, 1));
        let mut c11 = Chunk::new(ChunkPos::new(1, 1));

        // Glowstone at the (15, 70, 15) corner of (0,0) plus an opaque overhang roof in (0,0) at y=80.
        c00.set(15, 70, 15, glow);
        for x in 0..16 {
            for z in 0..16 {
                c00.set(x, 80, z, stone);
            }
        }

        // Neighbors of (1, 0): (0, 0) is offset (-1, 0) => index 3 in NB_OFFSETS.
        let mut nb_10: [Option<&Chunk>; 8] = [None; 8];
        nb_10[3] = Some(&c00);
        light_chunk_with_neighbors(&mut c10, &nb_10);

        let sy70 = ((70 - MIN_Y) >> 4) as usize;
        let ly70 = ((70 - MIN_Y) & 15) as usize;
        let bl10 = c10.sections[sy70].block_light.as_ref().expect("neighbor (1,0) receives block light");
        assert_eq!(nibble(bl10, (ly70 << 8) | (15 << 4) | 0), 14);
        assert_eq!(nibble(bl10, (ly70 << 8) | (15 << 4) | 12), 2);
        assert_eq!(nibble(bl10, (ly70 << 8) | (15 << 4) | 13), 1);

        // Diagonal corner (1, 1): (0, 0) is offset (-1, -1) => index 0 in NB_OFFSETS.
        let mut nb_11: [Option<&Chunk>; 8] = [None; 8];
        nb_11[0] = Some(&c00);
        nb_11[1] = Some(&c10);
        nb_11[3] = Some(&c01);
        light_chunk_with_neighbors(&mut c11, &nb_11);
        let bl11 = c11.sections[sy70].block_light.as_ref().expect("diagonal (1,1) receives block light");
        assert_eq!(nibble(bl11, (ly70 << 8) | (0 << 4) | 0), 13);

        // Overhang in (0, 0): (1, 0) has open sky at (0, 79, 8) (index 4 in NB_OFFSETS -> +1,0),
        // so (0, 0) under roof at (15, 79, 8) must receive sky light 14 from (1, 0).
        let mut nb_00: [Option<&Chunk>; 8] = [None; 8];
        nb_00[4] = Some(&c10);
        light_chunk_with_neighbors(&mut c00, &nb_00);
        let sy79 = ((79 - MIN_Y) >> 4) as usize;
        let ly79 = ((79 - MIN_Y) & 15) as usize;
        let sky00 = c00.sections[sy79].sky.as_ref().expect("sky under overhang");
        assert_eq!(nibble(sky00, (ly79 << 8) | (8 << 4) | 15), 14);

        // Remove the glowstone -> relighting leaves zero ghost light in (1, 0) and (1, 1).
        c00.set(15, 70, 15, 0);
        let mut nb_10_after: [Option<&Chunk>; 8] = [None; 8];
        nb_10_after[3] = Some(&c00);
        light_chunk_with_neighbors(&mut c10, &nb_10_after);
        assert!(c10.sections[sy70].block_light.is_none(), "no ghost block light after source removal");
    }

    #[test]
    #[ignore]
    fn bench_cross_chunk_light() {
        use std::time::Instant;

        rine_data::init();
        let g = crate::gen::Generator::with_options(2024, true);
        let glow = rine_data::get().blocks.default_state("glowstone");
        let mut center = g.generate(ChunkPos::new(0, 0));
        center.set(15, 70, 8, glow);
        let nbs: [Chunk; 8] = std::array::from_fn(|i| {
            let (dx, dz) = NB_OFFSETS[i];
            g.generate(ChunkPos::new(dx, dz))
        });
        let nb_refs: [Option<&Chunk>; 8] = std::array::from_fn(|i| Some(&nbs[i]));

        light_chunk_with_neighbors(&mut center, &nb_refs);
        let t0 = Instant::now();
        for _ in 0..32 {
            light_chunk_with_neighbors(&mut center, &nb_refs);
        }
        let us = t0.elapsed().as_secs_f64() * 1e6 / 32.0;
        println!("CROSS_LIGHT_BENCH n=32 {us:.1}us/chunk");
    }
}
