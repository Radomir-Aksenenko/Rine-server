//! Chunk persistence. Each 32x32 region is stored in a crash-safe sector-packed
//! region file (`r.<rx>.<rz>.rrg`), while transparently reading legacy per-chunk
//! `r.<rx>.<rz>/c.<cx>.<cz>.bin` files on fallback. Writes write LZ4-compressed
//! blobs to freshly allocated free sectors before updating the header index slot.

use crate::chunk::{Chunk, ChunkPos, Section, SECTIONS};
use ahash::AHashMap;
use parking_lot::{Mutex, RwLock};
use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

const MAGIC: &[u8; 4] = b"RIN1";
const REGION_MAGIC: &[u8; 8] = b"RINR0001";
const SECTOR: usize = 4096;
const HEADER_SECTORS: u32 = 3;
const HEADER_BYTES: usize = HEADER_SECTORS as usize * SECTOR;
const MAX_OPEN_REGIONS: usize = 64;
const MAX_RAW_CHUNK: usize = 16 * 1024 * 1024;
static ZERO_SECTOR: [u8; SECTOR] = [0u8; SECTOR];

struct IoScratch {
    raw: Vec<u8>,
    comp: Vec<u8>,
}

impl IoScratch {
    fn new() -> Self {
        Self { raw: Vec::with_capacity(32 * 1024), comp: Vec::with_capacity(16 * 1024) }
    }
}

fn with_scratch<R>(f: impl FnOnce(&mut IoScratch) -> R) -> R {
    thread_local! {
        static IO_SCRATCH: RefCell<IoScratch> = RefCell::new(IoScratch::new());
    }
    IO_SCRATCH.with(|cell| match cell.try_borrow_mut() {
        Ok(mut s) => f(&mut s),
        Err(_) => {
            let mut s = IoScratch::new();
            f(&mut s)
        }
    })
}

struct RegionFile {
    file: File,
    entries: [(u32, u32); 1024],
    used: Vec<bool>,
    last_touch: u64,
}

impl RegionFile {
    fn open_existing(path: &Path) -> Option<Self> {
        let mut file = OpenOptions::new().read(true).write(true).open(path).ok()?;
        let file_len = file.metadata().ok()?.len();
        if file_len < HEADER_BYTES as u64 {
            return None;
        }
        let mut hdr = vec![0u8; HEADER_BYTES];
        file.read_exact(&mut hdr).ok()?;
        if &hdr[..8] != REGION_MAGIC {
            return None;
        }
        let total_sectors = ((file_len as usize).div_ceil(SECTOR) as u32).max(HEADER_SECTORS);
        let mut used = vec![false; total_sectors as usize];
        used[..HEADER_SECTORS as usize].fill(true);
        let mut entries = [(0u32, 0u32); 1024];
        for (i, slot) in entries.iter_mut().enumerate() {
            let base = 16 + i * 8;
            let off = u32::from_le_bytes([hdr[base], hdr[base + 1], hdr[base + 2], hdr[base + 3]]);
            let len = u32::from_le_bytes([hdr[base + 4], hdr[base + 5], hdr[base + 6], hdr[base + 7]]);
            if off >= HEADER_SECTORS && len > 0 && (len as usize) <= MAX_RAW_CHUNK + 64 {
                let need = len.div_ceil(SECTOR as u32);
                if off.checked_add(need).is_some_and(|end| end <= total_sectors) {
                    used[off as usize..(off + need) as usize].fill(true);
                    *slot = (off, len);
                }
            }
        }
        Some(Self { file, entries, used, last_touch: 0 })
    }

    fn open_or_create(path: &Path) -> Option<Self> {
        if path.exists() {
            if let Some(rf) = Self::open_existing(path) {
                return Some(rf);
            }
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path).ok()?;
        let mut hdr = vec![0u8; HEADER_BYTES];
        hdr[..8].copy_from_slice(REGION_MAGIC);
        file.write_all(&hdr).ok()?;
        Some(Self { file, entries: [(0, 0); 1024], used: vec![true; HEADER_SECTORS as usize], last_touch: 0 })
    }

    fn read_chunk(&mut self, slot: usize, out: &mut Vec<u8>) -> bool {
        let (off, len) = self.entries[slot];
        if off < HEADER_SECTORS || len == 0 || (len as usize) > MAX_RAW_CHUNK + 64 {
            return false;
        }
        out.resize(len as usize, 0);
        if self.file.seek(SeekFrom::Start(off as u64 * SECTOR as u64)).is_err() {
            return false;
        }
        self.file.read_exact(out).is_ok()
    }

    fn write_chunk(&mut self, slot: usize, payload: &[u8]) -> std::io::Result<()> {
        let need = payload.len().div_ceil(SECTOR).max(1) as u32;
        let mut run = 0usize;
        let mut free_off = None;
        for i in HEADER_SECTORS as usize..self.used.len() {
            if !self.used[i] {
                run += 1;
                if run == need as usize {
                    free_off = Some((i + 1 - run) as u32);
                    break;
                }
            } else {
                run = 0;
            }
        }
        let off = match free_off {
            Some(o) => o,
            None => {
                let o = self.used.len() as u32;
                self.used.resize(self.used.len() + need as usize, false);
                o
            }
        };
        // Write payload + padding into free sectors BEFORE updating the header slot.
        self.file.seek(SeekFrom::Start(off as u64 * SECTOR as u64))?;
        self.file.write_all(payload)?;
        let rem = payload.len() % SECTOR;
        if rem != 0 {
            self.file.write_all(&ZERO_SECTOR[..SECTOR - rem])?;
        }
        let mut rec = [0u8; 8];
        rec[..4].copy_from_slice(&off.to_le_bytes());
        rec[4..].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        self.file.seek(SeekFrom::Start(16 + (slot as u64) * 8))?;
        self.file.write_all(&rec)?;

        self.used[off as usize..(off + need) as usize].fill(true);
        let (old_off, old_len) = self.entries[slot];
        if old_off >= HEADER_SECTORS && old_len > 0 {
            let old_need = old_len.div_ceil(SECTOR as u32) as usize;
            let s = old_off as usize;
            let e = (s + old_need).min(self.used.len());
            self.used[s..e].fill(false);
        }
        self.entries[slot] = (off, payload.len() as u32);
        Ok(())
    }
}

pub struct RegionStore {
    root: PathBuf,
    regions: RwLock<AHashMap<(i32, i32), Arc<Mutex<RegionFile>>>>,
    clock: AtomicU64,
}

impl RegionStore {
    pub fn open(dir: &str) -> Self {
        let root = PathBuf::from(dir).join("chunks");
        let _ = std::fs::create_dir_all(&root);
        Self { root, regions: RwLock::new(AHashMap::new()), clock: AtomicU64::new(0) }
    }

    #[inline]
    fn region_key(p: ChunkPos) -> (i32, i32) {
        (p.x >> 5, p.z >> 5)
    }

    #[inline]
    fn slot_of(p: ChunkPos) -> usize {
        ((p.x & 31) as usize) | (((p.z & 31) as usize) << 5)
    }

    fn region_path(&self, (rx, rz): (i32, i32)) -> PathBuf {
        self.root.join(format!("r.{rx}.{rz}.rrg"))
    }

    fn legacy_path(&self, p: ChunkPos) -> PathBuf {
        self.root.join(format!("r.{}.{}", p.x >> 5, p.z >> 5)).join(format!("c.{}.{}.bin", p.x, p.z))
    }

    fn get_region(&self, key: (i32, i32), create: bool) -> Option<Arc<Mutex<RegionFile>>> {
        if let Some(rf) = self.regions.read().get(&key).cloned() {
            return Some(rf);
        }
        let path = self.region_path(key);
        if !create && !path.exists() {
            return None;
        }
        let mut map = self.regions.write();
        if let Some(rf) = map.get(&key).cloned() {
            return Some(rf);
        }
        if map.len() >= MAX_OPEN_REGIONS {
            let victim = map
                .iter()
                .filter(|(_, v)| Arc::strong_count(v) == 1)
                .min_by_key(|(_, v)| v.try_lock().map_or(u64::MAX, |r| r.last_touch))
                .map(|(k, _)| *k);
            if let Some(k) = victim {
                map.remove(&k);
            }
        }
        let rf = if create { RegionFile::open_or_create(&path)? } else { RegionFile::open_existing(&path)? };
        let arc = Arc::new(Mutex::new(rf));
        map.insert(key, arc.clone());
        Some(arc)
    }

    pub fn load(&self, p: ChunkPos) -> Option<Chunk> {
        let key = Self::region_key(p);
        if let Some(rf) = self.get_region(key, false) {
            let touch = self.clock.fetch_add(1, Ordering::Relaxed) + 1;
            let loaded = with_scratch(|sc| {
                let ok = {
                    let mut g = rf.lock();
                    g.last_touch = touch;
                    g.read_chunk(Self::slot_of(p), &mut sc.comp)
                };
                if !ok || sc.comp.len() < 8 || &sc.comp[..4] != MAGIC {
                    return None;
                }
                let raw_len = u32::from_le_bytes([sc.comp[4], sc.comp[5], sc.comp[6], sc.comp[7]]) as usize;
                if raw_len > MAX_RAW_CHUNK {
                    return None;
                }
                sc.raw.resize(raw_len, 0);
                let n = lz4_flex::block::decompress_into(&sc.comp[8..], &mut sc.raw).ok()?;
                if n != raw_len {
                    return None;
                }
                decode(p, &sc.raw)
            });
            if loaded.is_some() {
                return loaded;
            }
        }
        let data = std::fs::read(self.legacy_path(p)).ok()?;
        if data.len() < 8 || &data[..4] != MAGIC {
            return None;
        }
        let raw = lz4_flex::decompress_size_prepended(&data[4..]).ok()?;
        decode(p, &raw)
    }

    pub fn save(&self, c: &Chunk) {
        let Some(rf) = self.get_region(Self::region_key(c.pos), true) else { return };
        let touch = self.clock.fetch_add(1, Ordering::Relaxed) + 1;
        with_scratch(|sc| {
            sc.raw.clear();
            encode_into(c, &mut sc.raw);
            let raw_len = sc.raw.len();
            let max_comp = lz4_flex::block::get_maximum_output_size(raw_len);
            sc.comp.resize(8 + max_comp, 0);
            sc.comp[..4].copy_from_slice(MAGIC);
            sc.comp[4..8].copy_from_slice(&(raw_len as u32).to_le_bytes());
            let Ok(written) = lz4_flex::block::compress_into(&sc.raw, &mut sc.comp[8..]) else { return };
            sc.comp.truncate(8 + written);
            let mut g = rf.lock();
            g.last_touch = touch;
            let _ = g.write_chunk(Self::slot_of(c.pos), &sc.comp);
        });
    }

    pub fn flush(&self) {
        let open: Vec<Arc<Mutex<RegionFile>>> = self.regions.read().values().cloned().collect();
        for rf in open {
            let _ = rf.lock().file.sync_data();
        }
    }
}

#[cfg(test)]
fn encode(c: &Chunk) -> Vec<u8> {
    let mut o = Vec::with_capacity(16 * 1024);
    encode_into(c, &mut o);
    o
}

fn encode_into(c: &Chunk, o: &mut Vec<u8>) {
    o.push(SECTIONS as u8);
    for s in &c.sections {
        match &s.blocks {
            None => {
                o.push(0);
                o.extend_from_slice(&s.single.to_le_bytes());
            }
            Some(arr) => {
                // palette + u8 indices when palette <= 256, else raw
                let mut table = [(u32::MAX, 0u8); 512];
                let mut pal = [0u16; 256];
                let mut pal_len = 0usize;
                let mut idx = [0u8; 4096];
                let mut overflow = false;
                let mut prev_state = u16::MAX;
                let mut prev_idx = 0u8;
                for (i, &st) in arr.iter().enumerate() {
                    if st == prev_state && i > 0 {
                        idx[i] = prev_idx;
                        continue;
                    }
                    let key = st as u32;
                    let mut h = ((key as usize).wrapping_mul(0x9E37)) & 511;
                    let k = loop {
                        let (tk, tv) = table[h];
                        if tk == key {
                            break tv;
                        }
                        if tk == u32::MAX {
                            if pal_len == 256 {
                                overflow = true;
                                break 0;
                            }
                            let n = pal_len as u8;
                            pal[pal_len] = st;
                            pal_len += 1;
                            table[h] = (key, n);
                            break n;
                        }
                        h = (h + 1) & 511;
                    };
                    if overflow {
                        break;
                    }
                    idx[i] = k;
                    prev_state = st;
                    prev_idx = k;
                }
                if !overflow {
                    o.push(1);
                    o.extend_from_slice(&(pal_len as u16).to_le_bytes());
                    for &p in &pal[..pal_len] {
                        o.extend_from_slice(&p.to_le_bytes());
                    }
                    o.extend_from_slice(&idx);
                } else {
                    o.push(2);
                    for st in arr.iter() {
                        o.extend_from_slice(&st.to_le_bytes());
                    }
                }
            }
        }
        o.extend_from_slice(&s.biomes);
    }
    // block entities (optional trailer; chunks written before it end here)
    o.extend_from_slice(BE_MARK);
    o.extend_from_slice(&(c.block_entities.len() as u32).to_le_bytes());
    for be in &c.block_entities {
        o.push(be.x);
        o.extend_from_slice(&be.y.to_le_bytes());
        o.push(be.z);
        o.extend_from_slice(&be.type_id.to_le_bytes());
        match &be.nbt {
            Some(t) => {
                o.push(1);
                t.write_network(o);
            }
            None => o.push(0),
        }
    }
    // precomputed light trailer (optional; chunks written before it recompute on decode)
    let mut sky_mask = 0u32;
    let mut block_mask = 0u32;
    for (sy, s) in c.sections.iter().enumerate() {
        if s.sky.is_some() {
            sky_mask |= 1u32 << sy;
        }
        if s.block_light.is_some() {
            block_mask |= 1u32 << sy;
        }
    }
    o.extend_from_slice(LIGHT_MARK);
    o.extend_from_slice(&sky_mask.to_le_bytes());
    o.extend_from_slice(&block_mask.to_le_bytes());
    for (sy, s) in c.sections.iter().enumerate() {
        if (sky_mask & (1u32 << sy)) != 0 {
            if let Some(sky) = &s.sky {
                o.extend_from_slice(&sky[..]);
            }
        }
    }
    for (sy, s) in c.sections.iter().enumerate() {
        if (block_mask & (1u32 << sy)) != 0 {
            if let Some(bl) = &s.block_light {
                o.extend_from_slice(&bl[..]);
            }
        }
    }
    // precomputed section counts & heightmaps trailer (optional; skips finish_bulk on load)
    o.extend_from_slice(META_MARK);
    for s in &c.sections {
        o.extend_from_slice(&s.non_air.to_le_bytes());
        o.extend_from_slice(&s.fluids.to_le_bytes());
        o.extend_from_slice(&s.ticking.to_le_bytes());
    }
    for map in [&c.world_surface, &c.motion_blocking, &c.motion_blocking_no_leaves] {
        for &v in map {
            o.extend_from_slice(&v.to_le_bytes());
        }
    }
}

const BE_MARK: &[u8; 4] = b"BENT";
const LIGHT_MARK: &[u8; 4] = b"LGHT";
const META_MARK: &[u8; 4] = b"META";
const META_BYTES: usize = 4 + SECTIONS * 6 + 3 * 256 * 2;

fn decode_block_entities(c: &mut Chunk, d: &[u8]) -> Option<usize> {
    if d.len() < 8 || &d[..4] != BE_MARK {
        return None;
    }
    let n = u32::from_le_bytes(d[4..8].try_into().ok()?) as usize;
    let mut r = rine_protocol::Reader::new(&d[8..]);
    for _ in 0..n {
        let x = r.u8().ok()?;
        let y = i16::from_le_bytes(r.bytes(2).ok()?.try_into().ok()?);
        let z = r.u8().ok()?;
        let t = r.bytes(4).ok()?;
        let type_id = u32::from_le_bytes(t.try_into().ok()?);
        let nbt = if r.u8().ok()? != 0 { rine_protocol::nbt::read::read_network(&mut r).ok()? } else { None };
        c.block_entities.push(crate::chunk::BlockEntity { x, y, z, type_id, nbt });
    }
    Some(8 + r.pos)
}

fn decode_light(c: &mut Chunk, d: &[u8]) -> Option<usize> {
    if d.len() < 12 || &d[..4] != LIGHT_MARK {
        return None;
    }
    let sky_mask = u32::from_le_bytes(d[4..8].try_into().ok()?);
    let block_mask = u32::from_le_bytes(d[8..12].try_into().ok()?);
    let need = 12 + (sky_mask.count_ones() + block_mask.count_ones()) as usize * 2048;
    if d.len() < need {
        return None;
    }
    let mut pos = 12usize;
    for sy in 0..SECTIONS {
        if (sky_mask & (1u32 << sy)) != 0 {
            let mut arr = Box::new([0u8; 2048]);
            arr.copy_from_slice(&d[pos..pos + 2048]);
            c.sections[sy].sky = Some(arr);
            pos += 2048;
        }
    }
    for sy in 0..SECTIONS {
        if (block_mask & (1u32 << sy)) != 0 {
            let mut arr = Box::new([0u8; 2048]);
            arr.copy_from_slice(&d[pos..pos + 2048]);
            c.sections[sy].block_light = Some(arr);
            pos += 2048;
        }
    }
    Some(need)
}

fn decode_meta(c: &mut Chunk, d: &[u8]) -> Option<()> {
    if d.len() < META_BYTES || &d[..4] != META_MARK {
        return None;
    }
    let mut pos = 4usize;
    let rd16 = |b: &[u8], pos: &mut usize| -> u16 {
        let v = u16::from_le_bytes([b[*pos], b[*pos + 1]]);
        *pos += 2;
        v
    };
    for s in &mut c.sections {
        s.non_air = rd16(d, &mut pos);
        s.fluids = rd16(d, &mut pos);
        s.ticking = rd16(d, &mut pos);
    }
    for v in &mut c.world_surface {
        *v = rd16(d, &mut pos);
    }
    for v in &mut c.motion_blocking {
        *v = rd16(d, &mut pos);
    }
    for v in &mut c.motion_blocking_no_leaves {
        *v = rd16(d, &mut pos);
    }
    Some(())
}

fn decode(p: ChunkPos, d: &[u8]) -> Option<Chunk> {
    let mut c = Chunk::new(p);
    let mut i = 0usize;
    let rd16 = |d: &[u8], i: &mut usize| -> Option<u16> {
        let v = u16::from_le_bytes(d.get(*i..*i + 2)?.try_into().ok()?);
        *i += 2;
        Some(v)
    };
    let n = *d.get(i)? as usize;
    i += 1;
    for sy in 0..n.min(SECTIONS) {
        let kind = *d.get(i)?;
        i += 1;
        let mut s = Section::default();
        match kind {
            0 => {
                s.single = rd16(d, &mut i)?;
            }
            1 => {
                let pl = rd16(d, &mut i)? as usize;
                if pl > 256 {
                    return None;
                }
                let mut pal = [0u16; 256];
                for slot in &mut pal[..pl] {
                    *slot = rd16(d, &mut i)?;
                }
                let idx = d.get(i..i + 4096)?;
                i += 4096;
                let mut arr = Box::new([0u16; 4096]);
                for (k, &b) in idx.iter().enumerate() {
                    let bi = b as usize;
                    if bi >= pl {
                        return None;
                    }
                    arr[k] = pal[bi];
                }
                s.blocks = Some(arr);
            }
            _ => {
                let mut arr = Box::new([0u16; 4096]);
                for v in arr.iter_mut() {
                    *v = rd16(d, &mut i)?;
                }
                s.blocks = Some(arr);
            }
        }
        s.biomes.copy_from_slice(d.get(i..i + 64)?);
        i += 64;
        c.sections[sy] = s;
    }
    let mut has_light = false;
    let mut has_meta = false;
    if let Some(rest) = d.get(i..) {
        match decode_block_entities(&mut c, rest) {
            Some(consumed) => {
                if let Some(lrest) = rest.get(consumed..) {
                    if let Some(lconsumed) = decode_light(&mut c, lrest) {
                        has_light = true;
                        if let Some(mrest) = lrest.get(lconsumed..) {
                            has_meta = decode_meta(&mut c, mrest).is_some();
                        }
                    }
                }
            }
            None => c.block_entities.clear(),
        }
    }
    if !has_meta {
        c.finish_bulk();
    }
    c.dirty = false;
    if !has_light {
        crate::light::light_chunk(&mut c);
    }
    Some(c)
}

#[cfg(test)]
mod be_tests {
    use super::*;
    use rine_protocol::nbt::Tag;

    /// With vanilla decoration every chunk comes back from disk after a restart (it is never regenerated),
    /// so the stored chunk must equal the generated and lit one: blocks, biomes, light, heightmaps.
    #[test]
    fn generated_chunk_round_trips() {
        rine_data::init();
        let g = crate::gen::Generator::with_options(31337, true);
        for pos in [ChunkPos::new(0, 0), ChunkPos::new(-9, 14)] {
            let mut c = g.generate(pos);
            crate::light::light_chunk(&mut c);
            let back = decode(pos, &encode(&c)).expect("decodes");
            for (sy, (a, b)) in c.sections.iter().zip(&back.sections).enumerate() {
                assert!((0..4096).all(|i| a.get(i) == b.get(i)), "blocks of section {sy}");
                assert_eq!(a.biomes, b.biomes, "biomes of section {sy}");
                assert_eq!(a.sky, b.sky, "sky light of section {sy}");
                assert_eq!(a.block_light, b.block_light, "block light of section {sy}");
                assert_eq!((a.non_air, a.fluids, a.ticking), (b.non_air, b.fluids, b.ticking), "counts of section {sy}");
            }
            assert_eq!(c.motion_blocking, back.motion_blocking);
            assert_eq!(c.world_surface, back.world_surface);
            assert_eq!(c.motion_blocking_no_leaves, back.motion_blocking_no_leaves);
            assert_eq!(c.block_entities.len(), back.block_entities.len());
        }
    }

    #[test]
    fn block_entities_round_trip() {
        rine_data::init();
        let mut c = Chunk::new(ChunkPos::new(3, -2));
        let nbt = Tag::compound().with("Command", Tag::String("say hi".into())).with("auto", Tag::Byte(1));
        c.block_entities.push(crate::chunk::BlockEntity { x: 5, y: -40, z: 15, type_id: 7, nbt: Some(nbt.clone()) });
        c.block_entities.push(crate::chunk::BlockEntity { x: 0, y: 300, z: 0, type_id: 2, nbt: None });
        let back = decode(c.pos, &encode(&c)).unwrap();
        assert_eq!(back.block_entities.len(), 2);
        let a = &back.block_entities[0];
        assert_eq!((a.x, a.y, a.z, a.type_id), (5, -40, 15, 7));
        assert_eq!(a.nbt.as_ref(), Some(&nbt));
        assert_eq!(back.block_entities[1].y, 300);
        assert!(back.block_entities[1].nbt.is_none());
    }

    #[test]
    fn old_chunks_without_trailer_load() {
        rine_data::init();
        let c = Chunk::new(ChunkPos::new(0, 0));
        let mut raw = encode(&c);
        // drop LGHT trailer and BENT trailer
        let bent_pos = raw.windows(4).rposition(|w| w == BE_MARK).unwrap();
        raw.truncate(bent_pos);
        assert!(decode(c.pos, &raw).unwrap().block_entities.is_empty());
    }

    #[test]
    fn light_trailer_round_trips_without_relight_and_legacy_falls_back() {
        rine_data::init();
        let mut c = Chunk::new(ChunkPos::new(1, -2));
        // Put a custom synthetic sky/block_light array that differs from light_chunk's output
        // to prove decode restores LGHT directly instead of running light_chunk.
        let mut custom_sky = Box::new([0u8; 2048]);
        custom_sky[0] = 0x5A;
        let mut custom_blk = Box::new([0u8; 2048]);
        custom_blk[7] = 0x3C;
        c.sections[5].sky = Some(custom_sky.clone());
        c.sections[5].block_light = Some(custom_blk.clone());

        let raw = encode(&c);
        let back = decode(c.pos, &raw).unwrap();
        assert_eq!(back.sections[5].sky.as_deref(), Some(&*custom_sky));
        assert_eq!(back.sections[5].block_light.as_deref(), Some(&*custom_blk));

        // Truncate LGHT trailer (keep BENT) -> fallback computes full open sky (0xFF)
        let lght_pos = raw.windows(4).rposition(|w| w == LIGHT_MARK).unwrap();
        let legacy = decode(c.pos, &raw[..lght_pos]).unwrap();
        assert!(legacy.sections[5].sky.as_ref().unwrap().iter().all(|&b| b == 0xFF));
        assert!(legacy.sections[5].block_light.is_none());
    }

    #[test]
    fn region_store_round_trips_overwrites_and_reuses_sectors() {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-rrg-rt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dir_s = dir.to_string_lossy().into_owned();
        let stone = rine_data::get().blocks.parse_state("minecraft:stone").unwrap();
        let oak = rine_data::get().blocks.parse_state("minecraft:oak_planks").unwrap();
        let p0 = ChunkPos::new(1, 2);
        let p1 = ChunkPos::new(31, 31);
        let mut last_state = stone;
        {
            let store = RegionStore::open(&dir_s);
            let mut c0 = Chunk::new(p0);
            for i in 0..20u16 {
                let st = if i % 2 == 0 { stone + (i % 3) } else { oak };
                for y in 0..((i as i32 % 5) + 1) * 8 {
                    c0.set((i as i32) & 15, y, 0, st);
                }
                crate::light::light_chunk(&mut c0);
                store.save(&c0);
                last_state = st;
            }
            let mut c1 = Chunk::new(p1);
            c1.set(4, 12, 7, oak);
            crate::light::light_chunk(&mut c1);
            store.save(&c1);
            store.flush();
        }
        let rrg_path = dir.join("chunks").join("r.0.0.rrg");
        let meta = std::fs::metadata(&rrg_path).unwrap();
        assert!(meta.len() >= HEADER_BYTES as u64 && meta.len() < 256 * 1024, "unexpected region size {}", meta.len());

        let store = RegionStore::open(&dir_s);
        let b0 = store.load(p0).unwrap();
        let b1 = store.load(p1).unwrap();
        assert_eq!(b0.get(19 & 15, 0, 0), last_state);
        assert_eq!(b1.get(4, 12, 7), oak);
        assert!(store.load(ChunkPos::new(-5, -5)).is_none());
        assert!(!dir.join("chunks").join("r.-1.-1.rrg").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn region_store_falls_back_to_legacy_bin_file() {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-rrg-leg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dir_s = dir.to_string_lossy().into_owned();
        let stone = rine_data::get().blocks.parse_state("minecraft:stone").unwrap();
        let pos = ChunkPos::new(2, 3);
        let mut c = Chunk::new(pos);
        c.set(5, 64, 9, stone);
        crate::light::light_chunk(&mut c);

        let legacy_path = dir.join("chunks").join("r.0.0").join("c.2.3.bin");
        std::fs::create_dir_all(legacy_path.parent().unwrap()).unwrap();
        let raw = encode(&c);
        let mut blob = Vec::new();
        blob.extend_from_slice(MAGIC);
        blob.extend_from_slice(&lz4_flex::compress_prepend_size(&raw));
        std::fs::write(&legacy_path, blob).unwrap();

        let store = RegionStore::open(&dir_s);
        let back = store.load(pos).expect("legacy fallback loads");
        assert_eq!(back.get(5, 64, 9), stone);

        // Saving writes into r.0.0.rrg while removing legacy read dependence.
        store.save(&back);
        drop(store);
        std::fs::remove_file(&legacy_path).unwrap();
        let store2 = RegionStore::open(&dir_s);
        assert_eq!(store2.load(pos).unwrap().get(5, 64, 9), stone);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn region_store_concurrent_saves_and_loads() {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-rrg-conc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dir_s = dir.to_string_lossy().into_owned();
        let store = Arc::new(RegionStore::open(&dir_s));
        let stone = rine_data::get().blocks.parse_state("minecraft:stone").unwrap();
        std::thread::scope(|s| {
            for t in 0..8i32 {
                let st = store.clone();
                s.spawn(move || {
                    for j in 0..8i32 {
                        let pos = ChunkPos::new((t % 4) * 16 + j, t / 4);
                        let mut c = Chunk::new(pos);
                        c.set(1, 10 + t, 2, stone + j as u16);
                        st.save(&c);
                        let got = st.load(pos).unwrap();
                        assert_eq!(got.get(1, 10 + t, 2), stone + j as u16);
                    }
                });
            }
        });
        store.flush();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn meta_trailer_skips_finish_bulk_and_legacy_falls_back() {
        rine_data::init();
        let g = crate::gen::Generator::with_options(1337, true);
        let mut c = g.generate(ChunkPos::new(1, -3));
        crate::light::light_chunk(&mut c);
        let real_non_air = c.sections[4].non_air;
        let real_ws0 = c.world_surface[0];

        // Put distinct sentinel values in META-covered fields to prove decode reads META directly.
        c.sections[4].non_air = real_non_air.wrapping_add(1);
        c.world_surface[0] = real_ws0.wrapping_add(1);
        let raw = encode(&c);
        let back = decode(c.pos, &raw).unwrap();
        assert_eq!(back.sections[4].non_air, real_non_air.wrapping_add(1));
        assert_eq!(back.world_surface[0], real_ws0.wrapping_add(1));

        // Truncate META trailer (keep LGHT) -> fallback recomputes real values via finish_bulk.
        let meta_pos = raw.windows(4).rposition(|w| w == META_MARK).unwrap();
        let legacy = decode(c.pos, &raw[..meta_pos]).unwrap();
        assert_eq!(legacy.sections[4].non_air, real_non_air);
        assert_eq!(legacy.world_surface[0], real_ws0);
    }
}
