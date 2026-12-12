//! Chunk and worldgen-slot persistence. Each 32x32 region is stored in a crash-safe
//! sector-packed region file (`r.<rx>.<rz>.rrg` / `.rwg`), while transparently reading
//! legacy per-chunk `.bin` files on fallback. Writes write LZ4-compressed blobs into free
//! sectors before updating the header index slot.

use crate::chunk::{full_sky_arc, is_full_sky_arc, Chunk, ChunkPos, Section};
use crate::dim::DimensionId;
use ahash::AHashMap;
use parking_lot::{Mutex, RwLock};
use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

const MAGIC: &[u8; 4] = b"RIN1";
const REGION_MAGIC: [u8; 8] = *b"RINR0001";
const SECTOR: usize = 4096;
const HEADER_SECTORS: u32 = 3;
const HEADER_BYTES: usize = HEADER_SECTORS as usize * SECTOR;
const MAX_OPEN_REGIONS: usize = 64;
const MAX_RAW_CHUNK: usize = 16 * 1024 * 1024;
const FLAG_BIT: u32 = 1u32 << 31;
const LEN_MASK: u32 = !FLAG_BIT;
static ZERO_SECTOR: [u8; SECTOR] = [0u8; SECTOR];

pub(crate) struct IoScratch {
    pub raw: Vec<u8>,
    pub comp: Vec<u8>,
}

impl IoScratch {
    fn new() -> Self {
        Self { raw: Vec::with_capacity(32 * 1024), comp: Vec::with_capacity(16 * 1024) }
    }
}

pub(crate) fn with_scratch<R>(f: impl FnOnce(&mut IoScratch) -> R) -> R {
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
    free_hint: usize,
}

impl RegionFile {
    fn open_existing(path: &Path, magic: &[u8; 8]) -> Option<Self> {
        let mut file = OpenOptions::new().read(true).write(true).open(path).ok()?;
        let file_len = file.metadata().ok()?.len();
        if file_len < HEADER_BYTES as u64 {
            return None;
        }
        let mut hdr = vec![0u8; HEADER_BYTES];
        file.read_exact(&mut hdr).ok()?;
        if &hdr[..8] != magic {
            return None;
        }
        let total_sectors = ((file_len as usize).div_ceil(SECTOR) as u32).max(HEADER_SECTORS);
        let mut used = vec![false; total_sectors as usize];
        used[..HEADER_SECTORS as usize].fill(true);
        let mut entries = [(0u32, 0u32); 1024];
        for (i, slot) in entries.iter_mut().enumerate() {
            let base = 16 + i * 8;
            let off = u32::from_le_bytes([hdr[base], hdr[base + 1], hdr[base + 2], hdr[base + 3]]);
            let word = u32::from_le_bytes([hdr[base + 4], hdr[base + 5], hdr[base + 6], hdr[base + 7]]);
            let len = word & LEN_MASK;
            if off >= HEADER_SECTORS && len > 0 && (len as usize) <= MAX_RAW_CHUNK + 64 {
                let need = len.div_ceil(SECTOR as u32);
                if off.checked_add(need).is_some_and(|end| end <= total_sectors) {
                    used[off as usize..(off + need) as usize].fill(true);
                    *slot = (off, word);
                }
            }
        }
        let free_hint = (HEADER_SECTORS as usize..used.len()).find(|&i| !used[i]).unwrap_or(used.len());
        Some(Self { file, entries, used, free_hint })
    }

    fn open_or_create(path: &Path, magic: &[u8; 8]) -> Option<Self> {
        if path.exists() {
            if let Some(rf) = Self::open_existing(path, magic) {
                return Some(rf);
            }
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path).ok()?;
        let mut hdr = vec![0u8; HEADER_BYTES];
        hdr[..8].copy_from_slice(magic);
        file.write_all(&hdr).ok()?;
        Some(Self {
            file,
            entries: [(0, 0); 1024],
            used: vec![true; HEADER_SECTORS as usize],
            free_hint: HEADER_SECTORS as usize,
        })
    }

    fn read_chunk(&mut self, slot: usize, out: &mut Vec<u8>) -> bool {
        let (off, word) = self.entries[slot];
        let len = word & LEN_MASK;
        if off < HEADER_SECTORS || len == 0 || (len as usize) > MAX_RAW_CHUNK + 64 {
            return false;
        }
        out.resize(len as usize, 0);
        if self.file.seek(SeekFrom::Start(off as u64 * SECTOR as u64)).is_err() {
            return false;
        }
        self.file.read_exact(out).is_ok()
    }

    fn write_chunk(&mut self, slot: usize, payload: &[u8], flag: bool) -> std::io::Result<()> {
        let need = payload.len().div_ceil(SECTOR).max(1) as u32;
        self.write_sectors(slot, payload.len(), need, flag, |file| {
            file.write_all(payload)?;
            let rem = payload.len() % SECTOR;
            if rem != 0 {
                file.write_all(&ZERO_SECTOR[..SECTOR - rem])?;
            }
            Ok(())
        })
    }

    fn write_chunk_padded(&mut self, slot: usize, padded: &[u8], payload_len: usize, flag: bool) -> std::io::Result<()> {
        let need = payload_len.div_ceil(SECTOR).max(1) as u32;
        self.write_sectors(slot, payload_len, need, flag, |file| file.write_all(padded))
    }

    fn write_sectors(
        &mut self,
        slot: usize,
        payload_len: usize,
        need: u32,
        flag: bool,
        write_body: impl FnOnce(&mut File) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let start = self.free_hint.max(HEADER_SECTORS as usize);
        let mut run = 0usize;
        let mut free_off = None;
        for i in start..self.used.len() {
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
        write_body(&mut self.file)?;
        let word = ((payload_len as u32) & LEN_MASK) | if flag { FLAG_BIT } else { 0 };
        let mut rec = [0u8; 8];
        rec[..4].copy_from_slice(&off.to_le_bytes());
        rec[4..].copy_from_slice(&word.to_le_bytes());
        self.file.seek(SeekFrom::Start(16 + (slot as u64) * 8))?;
        self.file.write_all(&rec)?;

        self.used[off as usize..(off + need) as usize].fill(true);
        if off as usize == self.free_hint {
            let mut next = off as usize + need as usize;
            while next < self.used.len() && self.used[next] {
                next += 1;
            }
            self.free_hint = next;
        }
        let (old_off, old_word) = self.entries[slot];
        let old_len = old_word & LEN_MASK;
        if old_off >= HEADER_SECTORS && old_len > 0 {
            let old_need = old_len.div_ceil(SECTOR as u32) as usize;
            let s = old_off as usize;
            let e = (s + old_need).min(self.used.len());
            self.used[s..e].fill(false);
            if s < self.free_hint {
                self.free_hint = s;
            }
        }
        self.entries[slot] = (off, word);
        Ok(())
    }

    fn clear_slot(&mut self, slot: usize) {
        let (old_off, old_word) = self.entries[slot];
        if old_off == 0 && old_word == 0 {
            return;
        }
        if self.file.seek(SeekFrom::Start(16 + (slot as u64) * 8)).is_ok() {
            let _ = self.file.write_all(&[0u8; 8]);
        }
        let old_len = old_word & LEN_MASK;
        if old_off >= HEADER_SECTORS && old_len > 0 {
            let old_need = old_len.div_ceil(SECTOR as u32) as usize;
            let s = old_off as usize;
            let e = (s + old_need).min(self.used.len());
            self.used[s..e].fill(false);
            if s < self.free_hint {
                self.free_hint = s;
            }
        }
        self.entries[slot] = (0, 0);
    }

    #[inline]
    fn slot_flag(&self, slot: usize) -> Option<bool> {
        let (off, word) = self.entries[slot];
        if off >= HEADER_SECTORS && (word & LEN_MASK) > 0 {
            Some((word & FLAG_BIT) != 0)
        } else {
            None
        }
    }

    fn sync_data(&self) -> std::io::Result<()> {
        self.file.sync_data()
    }
}

struct CachedRegion {
    file: Mutex<RegionFile>,
    last_touch: AtomicU64,
}

impl CachedRegion {
    fn new(file: RegionFile) -> Self {
        Self { file: Mutex::new(file), last_touch: AtomicU64::new(0) }
    }
}

pub(crate) struct RegionPool {
    root: PathBuf,
    ext: &'static str,
    magic: [u8; 8],
    regions: RwLock<AHashMap<(i32, i32), Arc<CachedRegion>>>,
    clock: AtomicU64,
}

impl RegionPool {
    pub(crate) fn new(root: PathBuf, ext: &'static str, magic: [u8; 8]) -> Self {
        Self { root, ext, magic, regions: RwLock::new(AHashMap::new()), clock: AtomicU64::new(0) }
    }

    #[inline]
    fn key(p: ChunkPos) -> (i32, i32) {
        (p.x >> 5, p.z >> 5)
    }

    #[inline]
    fn slot(p: ChunkPos) -> usize {
        ((p.x & 31) as usize) | (((p.z & 31) as usize) << 5)
    }

    fn path(&self, (rx, rz): (i32, i32)) -> PathBuf {
        self.root.join(format!("r.{rx}.{rz}.{}", self.ext))
    }

    fn get_region(&self, key: (i32, i32), create: bool) -> Option<Arc<CachedRegion>> {
        if let Some(rf) = self.regions.read().get(&key).cloned() {
            return Some(rf);
        }
        let path = self.path(key);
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
                .min_by_key(|(_, v)| v.last_touch.load(Ordering::Relaxed))
                .map(|(k, _)| *k);
            if let Some(k) = victim {
                map.remove(&k);
            }
        }
        let rf = if create { RegionFile::open_or_create(&path, &self.magic)? } else { RegionFile::open_existing(&path, &self.magic)? };
        let arc = Arc::new(CachedRegion::new(rf));
        map.insert(key, arc.clone());
        Some(arc)
    }

    pub(crate) fn load_slot(&self, p: ChunkPos, out: &mut Vec<u8>) -> bool {
        let Some(rf) = self.get_region(Self::key(p), false) else { return false };
        let touch = self.clock.fetch_add(1, Ordering::Relaxed) + 1;
        rf.last_touch.store(touch, Ordering::Relaxed);
        let ok = rf.file.lock().read_chunk(Self::slot(p), out);
        ok
    }

    pub(crate) fn save_slot(&self, p: ChunkPos, payload: &[u8], flag: bool) {
        let Some(rf) = self.get_region(Self::key(p), true) else { return };
        let touch = self.clock.fetch_add(1, Ordering::Relaxed) + 1;
        rf.last_touch.store(touch, Ordering::Relaxed);
        let _ = rf.file.lock().write_chunk(Self::slot(p), payload, flag);
    }

    pub(crate) fn save_slot_padded(&self, p: ChunkPos, buf: &mut Vec<u8>, payload_len: usize, flag: bool) {
        let Some(rf) = self.get_region(Self::key(p), true) else { return };
        let padded_len = payload_len.div_ceil(SECTOR).max(1) * SECTOR;
        if buf.len() < padded_len {
            buf.resize(padded_len, 0);
        }
        let touch = self.clock.fetch_add(1, Ordering::Relaxed) + 1;
        rf.last_touch.store(touch, Ordering::Relaxed);
        let _ = rf.file.lock().write_chunk_padded(Self::slot(p), &buf[..padded_len], payload_len, flag);
    }

    pub(crate) fn slot_flag(&self, p: ChunkPos) -> Option<bool> {
        let rf = self.get_region(Self::key(p), false)?;
        let touch = self.clock.fetch_add(1, Ordering::Relaxed) + 1;
        rf.last_touch.store(touch, Ordering::Relaxed);
        let flag = rf.file.lock().slot_flag(Self::slot(p));
        flag
    }

    pub(crate) fn clear_slot(&self, p: ChunkPos) {
        let Some(rf) = self.get_region(Self::key(p), false) else { return };
        let touch = self.clock.fetch_add(1, Ordering::Relaxed) + 1;
        rf.last_touch.store(touch, Ordering::Relaxed);
        rf.file.lock().clear_slot(Self::slot(p));
    }

    pub(crate) fn flush(&self) {
        let open: Vec<Arc<CachedRegion>> = self.regions.read().values().cloned().collect();
        for rf in open {
            let _ = rf.file.lock().sync_data();
        }
    }
}

pub struct RegionStore {
    dim: DimensionId,
    min_y: i32,
    root: PathBuf,
    pool: RegionPool,
    anvil: crate::anvil::AnvilStore,
}

impl RegionStore {
    pub fn open(dir: &str) -> Self {
        Self::open_dim(dir, DimensionId::Overworld)
    }

    pub fn open_dim(dir: &str, dim: DimensionId) -> Self {
        let root = match dim {
            DimensionId::Overworld => PathBuf::from(dir).join("chunks"),
            _ => PathBuf::from(dir).join(dim.storage_subpath()).join("chunks"),
        };
        Self {
            dim,
            min_y: dim.min_y(),
            root: root.clone(),
            pool: RegionPool::new(root, "rrg", REGION_MAGIC),
            anvil: crate::anvil::AnvilStore::open_dim(dir, dim),
        }
    }

    /// Opens a region store for an arbitrary custom datapack dimension (`dimensions/<ns>/<path>`).
    pub fn open_subpath(dir: &str, subpath: &str) -> Self {
        Self::open_subpath_with_bounds(dir, subpath, -64, 384)
    }

    /// Opens a region store for an arbitrary custom datapack dimension with explicit vertical bounds.
    pub fn open_subpath_with_bounds(dir: &str, subpath: &str, min_y: i32, height: i32) -> Self {
        Self::open_subpath_with_dim_bounds(dir, subpath, DimensionId::Overworld, min_y, height)
    }

    /// Opens a region store for an arbitrary custom datapack dimension with explicit skylight policy (`dim`) and vertical bounds.
    pub fn open_subpath_with_dim_bounds(dir: &str, subpath: &str, dim: DimensionId, min_y: i32, height: i32) -> Self {
        let root = PathBuf::from(dir).join(subpath).join("chunks");
        Self {
            dim,
            min_y,
            root: root.clone(),
            pool: RegionPool::new(root, "rrg", REGION_MAGIC),
            anvil: crate::anvil::AnvilStore::open_subpath_with_dim_bounds(dir, subpath, "region", dim, min_y, height),
        }
    }

    pub fn anvil(&self) -> &crate::anvil::AnvilStore {
        &self.anvil
    }

    /// Configures Vanilla `region-file-compression` and `sync-chunk-writes` for this store.
    pub fn set_io_options(&self, compression: crate::anvil::RegionCompression, sync_writes: bool) {
        self.anvil.set_io_options(compression, sync_writes);
    }

    fn legacy_path(&self, p: ChunkPos) -> PathBuf {
        self.root.join(format!("r.{}.{}", p.x >> 5, p.z >> 5)).join(format!("c.{}.{}.bin", p.x, p.z))
    }

    /// Loads chunk `p`, preferring Vanilla 26.3 Anvil `.mca` first and falling back
    /// to legacy Rine `.rrg` / `.bin` files for backwards compatibility.
    pub fn load(&self, p: ChunkPos) -> Option<Chunk> {
        if let Some(c) = self.anvil.load_chunk(p) {
            return Some(c);
        }
        let loaded = with_scratch(|sc| {
            if !self.pool.load_slot(p, &mut sc.comp) {
                return None;
            }
            if sc.comp.len() < 8 || &sc.comp[..4] != MAGIC {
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
            decode_dim_bounds(p, self.dim, self.min_y, &sc.raw)
        });
        if loaded.is_some() {
            return loaded;
        }
        if let Ok(data) = std::fs::read(self.legacy_path(p)) {
            if data.len() >= 8 && &data[..4] == MAGIC {
                if let Ok(raw) = lz4_flex::decompress_size_prepended(&data[4..]) {
                    if let Some(c) = decode_dim_bounds(p, self.dim, self.min_y, &raw) {
                        return Some(c);
                    }
                }
            }
        }
        None
    }

    /// Saves chunk `c` in Vanilla 26.3 Anvil `.mca` format (`dimensions/minecraft/<dim>/region/r.<rx>.<rz>.mca`)
    /// so worlds created or edited by Rine open cleanly in Vanilla 26.3 without dual-format drift.
    pub fn save(&self, c: &Chunk) {
        let _ = self.anvil.save_chunk(c);
        self.pool.clear_slot(c.pos);
    }

    /// Legacy `.rrg` save path retained for migration/unit tests.
    #[cfg(test)]
    fn save_legacy_rrg(&self, c: &Chunk) {
        with_scratch(|sc| {
            sc.raw.clear();
            encode_into(c, &mut sc.raw);
            let raw_len = sc.raw.len();
            let max_comp = lz4_flex::block::get_maximum_output_size(raw_len);
            sc.comp.resize(8 + max_comp, 0);
            sc.comp[..4].copy_from_slice(MAGIC);
            sc.comp[4..8].copy_from_slice(&(raw_len as u32).to_le_bytes());
            let Ok(written) = lz4_flex::block::compress_into(&sc.raw, &mut sc.comp[8..]) else { return };
            let payload_len = 8 + written;
            sc.comp.truncate(payload_len);
            self.pool.save_slot_padded(c.pos, &mut sc.comp, payload_len, false);
        });
    }

    pub fn flush(&self) {
        self.anvil.flush();
        self.pool.flush();
    }
}

#[cfg(test)]
fn encode(c: &Chunk) -> Vec<u8> {
    let mut o = Vec::with_capacity(16 * 1024);
    encode_into(c, &mut o);
    o
}

fn encode_into(c: &Chunk, o: &mut Vec<u8>) {
    o.push((c.sections.len() & 0xFF) as u8);
    for s in &c.sections {
        match &s.blocks {
            None => {
                o.push(0);
                o.extend_from_slice(&s.single.to_le_bytes());
            }
            Some(arr) => {
                // palette + u8 indices when palette <= 256, else raw
                crate::encode::with_palette_scratch(|sc| {
                    let mut pal = [0u16; 256];
                    match sc.build(arr, &mut pal) {
                        Some(pal_len) => {
                            o.reserve(3 + pal_len * 2 + 4096);
                            o.push(1);
                            o.extend_from_slice(&(pal_len as u16).to_le_bytes());
                            for &p in &pal[..pal_len] {
                                o.extend_from_slice(&p.to_le_bytes());
                            }
                            o.extend_from_slice(&sc.indices);
                        }
                        None => {
                            o.reserve(1 + 4096 * 2);
                            o.push(2);
                            for &st in arr.iter() {
                                o.extend_from_slice(&st.to_le_bytes());
                            }
                        }
                    }
                });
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
    // precomputed light trailer (`LGT3` for <=32 sections, `LGT4` with 256-bit masks for >32 sections)
    if c.sections.len() <= 32 {
        let mut full_sky_mask = 0u32;
        let mut sky_mask = 0u32;
        let mut block_mask = 0u32;
        for (sy, s) in c.sections.iter().enumerate() {
            if let Some(sky) = &s.sky {
                let full = is_full_sky_arc(sky)
                    || sky.chunks_exact(8).all(|w| u64::from_ne_bytes([w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7]]) == u64::MAX);
                if full {
                    full_sky_mask |= 1u32 << sy;
                } else {
                    sky_mask |= 1u32 << sy;
                }
            }
            if s.block_light.is_some() {
                block_mask |= 1u32 << sy;
            }
        }
        o.extend_from_slice(LIGHT3_MARK);
        o.push(u8::from(c.light_complete));
        o.extend_from_slice(&full_sky_mask.to_le_bytes());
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
    } else {
        let mut full_sky_mask = [0u64; 4];
        let mut sky_mask = [0u64; 4];
        let mut block_mask = [0u64; 4];
        for (sy, s) in c.sections.iter().enumerate() {
            if let Some(sky) = &s.sky {
                let full = is_full_sky_arc(sky)
                    || sky.chunks_exact(8).all(|w| u64::from_ne_bytes([w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7]]) == u64::MAX);
                if full {
                    bit_set(&mut full_sky_mask, sy);
                } else {
                    bit_set(&mut sky_mask, sy);
                }
            }
            if s.block_light.is_some() {
                bit_set(&mut block_mask, sy);
            }
        }
        o.extend_from_slice(LIGHT4_MARK);
        o.push(u8::from(c.light_complete));
        for mask in [&full_sky_mask, &sky_mask, &block_mask] {
            for &w in mask {
                o.extend_from_slice(&w.to_le_bytes());
            }
        }
        for (sy, s) in c.sections.iter().enumerate() {
            if bit_get(&sky_mask, sy) {
                if let Some(sky) = &s.sky {
                    o.extend_from_slice(&sky[..]);
                }
            }
        }
        for (sy, s) in c.sections.iter().enumerate() {
            if bit_get(&block_mask, sy) {
                if let Some(bl) = &s.block_light {
                    o.extend_from_slice(&bl[..]);
                }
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
    // scheduled block/fluid ticks + inhabited/last_update trailer (optional)
    if !c.block_ticks.is_empty() || !c.fluid_ticks.is_empty() || c.inhabited_time != 0 || c.last_update != 0 {
        o.extend_from_slice(TICK_MARK);
        o.extend_from_slice(&c.inhabited_time.to_le_bytes());
        o.extend_from_slice(&c.last_update.to_le_bytes());
        encode_tick_list(&c.block_ticks, o);
        encode_tick_list(&c.fluid_ticks, o);
    }
}

const BE_MARK: &[u8; 4] = b"BENT";
const LIGHT_MARK: &[u8; 4] = b"LGHT";
const LIGHT2_MARK: &[u8; 4] = b"LGT2";
const LIGHT3_MARK: &[u8; 4] = b"LGT3";
const LIGHT4_MARK: &[u8; 4] = b"LGT4";
const META_MARK: &[u8; 4] = b"META";
const TICK_MARK: &[u8; 4] = b"TICK";

#[inline]
fn bit_set(mask: &mut [u64; 4], sy: usize) {
    if sy < 256 {
        mask[sy >> 6] |= 1u64 << (sy & 63);
    }
}

#[inline]
fn bit_get(mask: &[u64; 4], sy: usize) -> bool {
    sy < 256 && ((mask[sy >> 6] >> (sy & 63)) & 1) != 0
}

#[inline]
fn read_mask4(d: &[u8]) -> Option<[u64; 4]> {
    if d.len() < 32 {
        return None;
    }
    let mut out = [0u64; 4];
    for (i, w) in out.iter_mut().enumerate() {
        *w = u64::from_le_bytes(d[i * 8..i * 8 + 8].try_into().ok()?);
    }
    Some(out)
}

fn encode_tick_list(list: &[crate::chunk::SavedTick], o: &mut Vec<u8>) {
    o.extend_from_slice(&(list.len() as u32).to_le_bytes());
    for t in list {
        let bytes = t.id.as_bytes();
        o.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        o.extend_from_slice(bytes);
        o.extend_from_slice(&t.x.to_le_bytes());
        o.extend_from_slice(&t.y.to_le_bytes());
        o.extend_from_slice(&t.z.to_le_bytes());
        o.extend_from_slice(&t.delay.to_le_bytes());
        o.extend_from_slice(&t.priority.to_le_bytes());
    }
}

fn decode_tick_list(d: &[u8], pos: &mut usize) -> Option<Vec<crate::chunk::SavedTick>> {
    let n = u32::from_le_bytes(d.get(*pos..*pos + 4)?.try_into().ok()?) as usize;
    *pos += 4;
    if n > 65_536 {
        return None;
    }
    let mut out = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        let slen = u16::from_le_bytes(d.get(*pos..*pos + 2)?.try_into().ok()?) as usize;
        *pos += 2;
        let id = std::str::from_utf8(d.get(*pos..*pos + slen)?).ok()?.to_string();
        *pos += slen;
        let x = i32::from_le_bytes(d.get(*pos..*pos + 4)?.try_into().ok()?);
        let y = i32::from_le_bytes(d.get(*pos + 4..*pos + 8)?.try_into().ok()?);
        let z = i32::from_le_bytes(d.get(*pos + 8..*pos + 12)?.try_into().ok()?);
        let delay = i32::from_le_bytes(d.get(*pos + 12..*pos + 16)?.try_into().ok()?);
        let priority = i32::from_le_bytes(d.get(*pos + 16..*pos + 20)?.try_into().ok()?);
        *pos += 20;
        out.push(crate::chunk::SavedTick { id, x, y, z, delay, priority });
    }
    Some(out)
}

fn decode_ticks(c: &mut Chunk, d: &[u8]) -> Option<usize> {
    if d.len() < 28 || &d[..4] != TICK_MARK {
        return None;
    }
    let mut pos = 4usize;
    c.inhabited_time = i64::from_le_bytes(d.get(pos..pos + 8)?.try_into().ok()?);
    pos += 8;
    c.last_update = i64::from_le_bytes(d.get(pos..pos + 8)?.try_into().ok()?);
    pos += 8;
    c.block_ticks = decode_tick_list(d, &mut pos)?;
    c.fluid_ticks = decode_tick_list(d, &mut pos)?;
    Some(pos)
}

#[inline]
fn meta_bytes(sections: usize) -> usize {
    4 + sections * 6 + 3 * 256 * 2
}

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

fn alloc_nibble_arc(src: &[u8]) -> Arc<[u8; 2048]> {
    let mut arc = Arc::new([0u8; 2048]);
    if let Some(dst) = Arc::get_mut(&mut arc) {
        dst.copy_from_slice(src);
    }
    arc
}

fn decode_light(c: &mut Chunk, d: &[u8]) -> Option<usize> {
    let n_sec = c.sections.len();
    if d.len() >= 101 && &d[..4] == LIGHT4_MARK {
        let flags = d[4];
        let full_sky_mask = read_mask4(&d[5..37])?;
        let sky_mask = read_mask4(&d[37..69])?;
        let block_mask = read_mask4(&d[69..101])?;
        let ones = |m: &[u64; 4]| m.iter().map(|w| w.count_ones() as usize).sum::<usize>();
        let need = 101 + (ones(&sky_mask) + ones(&block_mask)) * 2048;
        if d.len() < need {
            return None;
        }
        let mut pos = 101usize;
        for sy in 0..n_sec {
            if bit_get(&full_sky_mask, sy) {
                c.sections[sy].sky = Some(full_sky_arc());
            } else if bit_get(&sky_mask, sy) {
                c.sections[sy].sky = Some(alloc_nibble_arc(&d[pos..pos + 2048]));
                pos += 2048;
            }
        }
        for sy in 0..n_sec {
            if bit_get(&block_mask, sy) {
                c.sections[sy].block_light = Some(alloc_nibble_arc(&d[pos..pos + 2048]));
                pos += 2048;
            }
        }
        c.light_complete = (flags & 1) != 0;
        return Some(need);
    }
    if d.len() >= 17 && &d[..4] == LIGHT3_MARK {
        let flags = d[4];
        let full_sky_mask = u32::from_le_bytes(d[5..9].try_into().ok()?);
        let sky_mask = u32::from_le_bytes(d[9..13].try_into().ok()?);
        let block_mask = u32::from_le_bytes(d[13..17].try_into().ok()?);
        let need = 17 + (sky_mask.count_ones() + block_mask.count_ones()) as usize * 2048;
        if d.len() < need {
            return None;
        }
        let mut pos = 17usize;
        for sy in 0..n_sec.min(32) {
            if (full_sky_mask & (1u32 << sy)) != 0 {
                c.sections[sy].sky = Some(full_sky_arc());
            } else if (sky_mask & (1u32 << sy)) != 0 {
                c.sections[sy].sky = Some(alloc_nibble_arc(&d[pos..pos + 2048]));
                pos += 2048;
            }
        }
        for sy in 0..n_sec.min(32) {
            if (block_mask & (1u32 << sy)) != 0 {
                c.sections[sy].block_light = Some(alloc_nibble_arc(&d[pos..pos + 2048]));
                pos += 2048;
            }
        }
        c.light_complete = (flags & 1) != 0;
        return Some(need);
    }
    if d.len() >= 16 && &d[..4] == LIGHT2_MARK {
        let full_sky_mask = u32::from_le_bytes(d[4..8].try_into().ok()?);
        let sky_mask = u32::from_le_bytes(d[8..12].try_into().ok()?);
        let block_mask = u32::from_le_bytes(d[12..16].try_into().ok()?);
        let need = 16 + (sky_mask.count_ones() + block_mask.count_ones()) as usize * 2048;
        if d.len() < need {
            return None;
        }
        let mut pos = 16usize;
        for sy in 0..n_sec.min(32) {
            if (full_sky_mask & (1u32 << sy)) != 0 {
                c.sections[sy].sky = Some(full_sky_arc());
            } else if (sky_mask & (1u32 << sy)) != 0 {
                c.sections[sy].sky = Some(alloc_nibble_arc(&d[pos..pos + 2048]));
                pos += 2048;
            }
        }
        for sy in 0..n_sec.min(32) {
            if (block_mask & (1u32 << sy)) != 0 {
                c.sections[sy].block_light = Some(alloc_nibble_arc(&d[pos..pos + 2048]));
                pos += 2048;
            }
        }
        c.light_complete = false;
        return Some(need);
    }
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
    for sy in 0..n_sec.min(32) {
        if (sky_mask & (1u32 << sy)) != 0 {
            c.sections[sy].sky = Some(alloc_nibble_arc(&d[pos..pos + 2048]));
            pos += 2048;
        }
    }
    for sy in 0..n_sec.min(32) {
        if (block_mask & (1u32 << sy)) != 0 {
            c.sections[sy].block_light = Some(alloc_nibble_arc(&d[pos..pos + 2048]));
            pos += 2048;
        }
    }
    c.light_complete = false;
    Some(need)
}

fn decode_meta(c: &mut Chunk, d: &[u8]) -> Option<()> {
    if d.len() < meta_bytes(c.sections.len()) || &d[..4] != META_MARK {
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

#[cfg(test)]
fn decode(p: ChunkPos, d: &[u8]) -> Option<Chunk> {
    decode_dim(p, DimensionId::Overworld, d)
}

#[cfg(test)]
fn decode_dim(p: ChunkPos, dim: DimensionId, d: &[u8]) -> Option<Chunk> {
    decode_dim_bounds(p, dim, dim.min_y(), d)
}

fn decode_dim_bounds(p: ChunkPos, dim: DimensionId, min_y: i32, d: &[u8]) -> Option<Chunk> {
    let mut c = Chunk::new_for(p, dim);
    let mut i = 0usize;
    let rd16 = |d: &[u8], i: &mut usize| -> Option<u16> {
        let v = u16::from_le_bytes(d.get(*i..*i + 2)?.try_into().ok()?);
        *i += 2;
        Some(v)
    };
    let raw_n = *d.get(i)? as usize;
    if d.len() <= 1 {
        return None;
    }
    let n = if raw_n == 0 { 256 } else { raw_n };
    i += 1;
    c.min_y = min_y;
    c.sky_light_sources = [(min_y - 1) as i16; 256];
    if n != c.sections.len() {
        c.sections.resize(n, Section::default());
    }
    for sy in 0..n {
        let kind = *d.get(i)?;
        i += 1;
        let mut s = Section::default();
        match kind {
            0 => {
                s.single = rd16(d, &mut i)?;
            }
            1 => {
                let pl = rd16(d, &mut i)? as usize;
                if pl == 0 || pl > 256 {
                    return None;
                }
                let mut pal = [0u16; 256];
                for slot in &mut pal[..pl] {
                    *slot = rd16(d, &mut i)?;
                }
                let idx = d.get(i..i + 4096)?;
                i += 4096;
                if pl < 256 && (idx.iter().copied().max().unwrap_or(0) as usize) >= pl {
                    return None;
                }
                let mut arc = Arc::new([0u16; 4096]);
                if let Some(arr) = Arc::get_mut(&mut arc) {
                    for (dst, &b) in arr.iter_mut().zip(idx.iter()) {
                        *dst = pal[b as usize];
                    }
                }
                s.blocks = Some(arc);
            }
            _ => {
                let mut arc = Arc::new([0u16; 4096]);
                if let Some(arr) = Arc::get_mut(&mut arc) {
                    for v in arr.iter_mut() {
                        *v = rd16(d, &mut i)?;
                    }
                }
                s.blocks = Some(arc);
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
                            if has_meta {
                                if let Some(trest) = mrest.get(meta_bytes(c.sections.len())..) {
                                    let _ = decode_ticks(&mut c, trest);
                                }
                            }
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
        // to prove decode restores LGT2 directly instead of running light_chunk.
        let mut sky_buf = [0u8; 2048];
        sky_buf[0] = 0x5A;
        let custom_sky = Arc::new(sky_buf);
        let mut blk_buf = [0u8; 2048];
        blk_buf[7] = 0x3C;
        let custom_blk = Arc::new(blk_buf);
        c.sections[5].sky = Some(custom_sky.clone());
        c.sections[5].block_light = Some(custom_blk.clone());
        c.sections[20].sky = Some(full_sky_arc());
        c.light_complete = true;

        let raw = encode(&c);
        let back = decode(c.pos, &raw).unwrap();
        assert_eq!(back.sections[5].sky.as_deref(), Some(&*custom_sky));
        assert_eq!(back.sections[5].block_light.as_deref(), Some(&*custom_blk));
        assert!(back.sections[20].sky.as_ref().is_some_and(is_full_sky_arc));
        assert!(back.light_complete);

        // Legacy LGT2 trailer (16-byte header) must decode cleanly with `light_complete = false`.
        let lgt3_pos = raw.windows(4).rposition(|w| w == LIGHT3_MARK).unwrap();
        let mut with_legacy_lgt2 = raw[..lgt3_pos].to_vec();
        with_legacy_lgt2.extend_from_slice(LIGHT2_MARK);
        with_legacy_lgt2.extend_from_slice(&(1u32 << 20).to_le_bytes());
        with_legacy_lgt2.extend_from_slice(&(1u32 << 5).to_le_bytes());
        with_legacy_lgt2.extend_from_slice(&(1u32 << 5).to_le_bytes());
        with_legacy_lgt2.extend_from_slice(&custom_sky[..]);
        with_legacy_lgt2.extend_from_slice(&custom_blk[..]);
        let back_legacy_lgt2 = decode(c.pos, &with_legacy_lgt2).unwrap();
        assert_eq!(back_legacy_lgt2.sections[5].sky.as_deref(), Some(&*custom_sky));
        assert_eq!(back_legacy_lgt2.sections[5].block_light.as_deref(), Some(&*custom_blk));
        assert!(back_legacy_lgt2.sections[20].sky.as_ref().is_some_and(is_full_sky_arc));
        assert!(!back_legacy_lgt2.light_complete);

        // Legacy LGHT trailer (12-byte header) must also decode cleanly with `light_complete = false`.
        let mut with_legacy_lght = raw[..lgt3_pos].to_vec();
        with_legacy_lght.extend_from_slice(LIGHT_MARK);
        with_legacy_lght.extend_from_slice(&(1u32 << 5).to_le_bytes());
        with_legacy_lght.extend_from_slice(&(1u32 << 5).to_le_bytes());
        with_legacy_lght.extend_from_slice(&custom_sky[..]);
        with_legacy_lght.extend_from_slice(&custom_blk[..]);
        let back_legacy_lght = decode(c.pos, &with_legacy_lght).unwrap();
        assert_eq!(back_legacy_lght.sections[5].sky.as_deref(), Some(&*custom_sky));
        assert_eq!(back_legacy_lght.sections[5].block_light.as_deref(), Some(&*custom_blk));
        assert!(!back_legacy_lght.light_complete);

        // Truncate LGT3 trailer (keep BENT) -> fallback computes full open sky (0xFF)
        let legacy = decode(c.pos, &raw[..lgt3_pos]).unwrap();
        assert!(legacy.sections[5].sky.as_ref().unwrap().iter().all(|&b| b == 0xFF));
        assert!(legacy.sections[5].block_light.is_none());
        assert!(!legacy.light_complete);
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
                store.save_legacy_rrg(&c0);
                last_state = st;
            }
            let mut c1 = Chunk::new(p1);
            c1.set(4, 12, 7, oak);
            crate::light::light_chunk(&mut c1);
            store.save_legacy_rrg(&c1);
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

        // Default `RegionStore::save` writes Vanilla 26.3 Anvil `.mca` directly.
        store.save(&b0);
        store.flush();
        let mca_path = dir.join("dimensions/minecraft/overworld/region/r.0.0.mca");
        assert!(mca_path.is_file(), "RegionStore::save must write Vanilla 26.3 .mca");
        let direct_anvil = crate::anvil::AnvilStore::open_dim(&dir_s, DimensionId::Overworld);
        assert_eq!(direct_anvil.load_chunk(p0).expect("vanilla anvil readable").get(19 & 15, 0, 0), last_state);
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

    #[test]
    fn light4_round_trips_tall_chunk_without_overflow() {
        rine_data::init();
        let mut c = Chunk::new(ChunkPos::new(2, -3));
        // Custom 48-section dimension (min_y = -64, height = 768)
        c.sections.resize(48, Section::default());
        let custom_sky = Arc::new([0x5Au8; 2048]);
        let custom_blk = Arc::new([0x3Cu8; 2048]);
        c.sections[5].sky = Some(custom_sky.clone());
        c.sections[5].block_light = Some(custom_blk.clone());
        c.sections[35].sky = Some(custom_sky.clone());
        c.sections[40].block_light = Some(custom_blk.clone());
        c.sections[47].sky = Some(full_sky_arc());
        c.light_complete = true;

        let raw = encode(&c);
        assert!(raw.windows(4).any(|w| w == LIGHT4_MARK));
        let back = decode(c.pos, &raw).expect("48-section chunk decodes");
        assert_eq!(back.sections.len(), 48);
        assert_eq!(back.sections[5].sky.as_deref(), Some(&*custom_sky));
        assert_eq!(back.sections[5].block_light.as_deref(), Some(&*custom_blk));
        assert_eq!(back.sections[35].sky.as_deref(), Some(&*custom_sky));
        assert_eq!(back.sections[40].block_light.as_deref(), Some(&*custom_blk));
        assert!(back.sections[47].sky.as_ref().is_some_and(is_full_sky_arc));
        assert!(back.light_complete);
    }

    #[test]
    fn custom_short_16_section_chunk_preserves_ticks_and_meta() {
        rine_data::init();
        let stone = rine_data::get().blocks.parse_state("minecraft:stone").unwrap();
        let mut c = Chunk::new_with_bounds(ChunkPos::new(4, -5), DimensionId::Overworld, 0, 16);
        c.set(3, 12, 7, stone);
        c.inhabited_time = 9876;
        c.last_update = 12345;
        c.block_ticks.push(crate::chunk::SavedTick {
            id: "minecraft:stone".into(),
            x: 67,
            y: 12,
            z: -73,
            delay: 5,
            priority: -1,
        });
        crate::light::light_chunk(&mut c);

        let raw = encode(&c);
        let back = decode_dim_bounds(c.pos, DimensionId::Overworld, 0, &raw).expect("16-section chunk decodes");
        assert_eq!(back.min_y(), 0);
        assert_eq!(back.sections.len(), 16);
        assert_eq!(back.get(3, 12, 7), stone);
        assert_eq!(back.inhabited_time, 9876);
        assert_eq!(back.last_update, 12345);
        assert_eq!(back.block_ticks, c.block_ticks);
    }

    #[test]
    fn custom_max_256_section_chunk_round_trips_light_in_top_section() {
        rine_data::init();
        let mut c = Chunk::new_with_bounds(ChunkPos::new(-2, 7), DimensionId::Overworld, -2048, 256);
        let custom_sky = Arc::new([0x6Bu8; 2048]);
        let custom_blk = Arc::new([0x2Eu8; 2048]);
        c.sections[255].sky = Some(custom_sky.clone());
        c.sections[255].block_light = Some(custom_blk.clone());
        c.light_complete = true;

        let raw = encode(&c);
        assert_eq!(raw[0], 0);
        let back = decode_dim_bounds(c.pos, DimensionId::Overworld, -2048, &raw).expect("256-section chunk decodes");
        assert_eq!(back.min_y(), -2048);
        assert_eq!(back.sections.len(), 256);
        assert_eq!(back.sections[255].sky.as_deref(), Some(&*custom_sky));
        assert_eq!(back.sections[255].block_light.as_deref(), Some(&*custom_blk));
        assert!(back.light_complete);
    }
}
