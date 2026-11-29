//! Vanilla 26.3 Anvil (`.mca` / `.mcc`) region loader and writer.
//!
//! Reads and writes standard Minecraft Java 1.18–26.3+ Anvil region files:
//! - Both vanilla 26.3 layout (`<world>/dimensions/minecraft/overworld/region/r.<rx>.<rz>.mca`)
//!   and classic pre-26.3 layout (`<world>/region/r.<rx>.<rz>.mca`).
//! - All vanilla compression codecs: GZip (`1`), Zlib/Deflate (`2`), Uncompressed (`3`),
//!   and `lz4-java` `LZ4Block` (`4`), plus external `c.<cx>.<cz>.mcc` chunk files (`| 0x80`)
//!   and Spigot/Paper oversized-sector (`255`) stubs.
//! - Both vanilla 26.3 block-state palette entries (`"minecraft:stone"` or
//!   `{ id, properties }`) and 1.18–1.21.x entries (`{ Name, Properties }`).

use crate::chunk::{full_sky_arc, BlockEntity, Chunk, ChunkPos, Section, HEIGHT, MAX_Y, MIN_Y, SECTIONS};
use ahash::AHashMap;
use flate2::read::{GzDecoder, ZlibDecoder};
use flate2::write::ZlibEncoder;
use flate2::Compression;
use parking_lot::{Mutex, RwLock};
use rine_data::blocks::flag;
use rine_protocol::nbt::read::read_named_with;
use rine_protocol::nbt::{Accounter, Tag};
use rine_protocol::Reader;
use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Vanilla 26.3 `DataVersion` (`DetectedVersion.java`).
pub const DATA_VERSION_26_3: i32 = 5023;

const SECTOR: usize = 4096;
const HEADER_SECTORS: usize = 2;
const HEADER_BYTES: usize = HEADER_SECTORS * SECTOR;
const MAX_OPEN_REGIONS: usize = 64;
const MAX_COMPRESSED_CHUNK: usize = 32 * 1024 * 1024;
const MAX_UNCOMPRESSED_NBT: usize = 16 * 1024 * 1024;
const MIN_SECTION_Y: i32 = MIN_Y >> 4; // -4
const HEIGHTMAP_LONGS: usize = 37;

const VER_GZIP: u8 = 1;
const VER_ZLIB: u8 = 2;
const VER_NONE: u8 = 3;
const VER_LZ4: u8 = 4;
const EXTERNAL_FLAG: u8 = 0x80;

const LZ4_BLOCK_MAGIC: &[u8; 8] = b"LZ4Block";
const LZ4_METHOD_RAW: u8 = 0x10;
const LZ4_METHOD_LZ4: u8 = 0x20;
const LZ4_HEADER_BYTES: usize = 21;

struct AnvilLut {
    plains_biome: u8,
}

fn lut() -> &'static AnvilLut {
    static LUT: OnceLock<AnvilLut> = OnceLock::new();
    LUT.get_or_init(|| {
        let biome_id = rine_data::get()
            .registries
            .find("minecraft:worldgen/biome")
            .and_then(|r| r.id_with_default_ns("minecraft:plains"))
            .unwrap_or(0) as u8;
        AnvilLut { plains_biome: biome_id }
    })
}

struct AnvilScratch {
    comp: Vec<u8>,
    raw: Vec<u8>,
    block_pal: Vec<u16>,
    biome_pal: Vec<u8>,
    blocks_buf: [u16; 4096],
}

impl AnvilScratch {
    fn new() -> Self {
        Self {
            comp: Vec::with_capacity(64 * 1024),
            raw: Vec::with_capacity(128 * 1024),
            block_pal: Vec::with_capacity(64),
            biome_pal: Vec::with_capacity(16),
            blocks_buf: [0u16; 4096],
        }
    }
}

fn with_anvil_scratch<R>(f: impl FnOnce(&mut AnvilScratch) -> R) -> R {
    thread_local! {
        static SCRATCH: RefCell<AnvilScratch> = RefCell::new(AnvilScratch::new());
    }
    SCRATCH.with(|cell| match cell.try_borrow_mut() {
        Ok(mut sc) => f(&mut sc),
        Err(_) => {
            let mut sc = AnvilScratch::new();
            f(&mut sc)
        }
    })
}

#[inline]
fn ceil_log2(n: usize) -> usize {
    if n <= 1 {
        0
    } else {
        (usize::BITS - (n - 1).leading_zeros()) as usize
    }
}

#[inline]
fn region_key(p: ChunkPos) -> (i32, i32) {
    (p.x >> 5, p.z >> 5)
}

#[inline]
fn region_slot(p: ChunkPos) -> usize {
    ((p.x & 31) as usize) | (((p.z & 31) as usize) << 5)
}

#[inline]
fn unix_timestamp_secs() -> u32 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as u32)
}

struct AnvilRegionFile {
    file: File,
    dir: PathBuf,
    writable: bool,
    offsets: [u32; 1024],
    timestamps: [u32; 1024],
    used: Vec<bool>,
    free_hint: usize,
}

impl AnvilRegionFile {
    fn open_existing(path: &Path) -> Option<Self> {
        let (mut file, writable) = match OpenOptions::new().read(true).write(true).open(path) {
            Ok(f) => (f, true),
            Err(_) => (File::open(path).ok()?, false),
        };
        let file_len = file.metadata().ok()?.len();
        if file_len < HEADER_BYTES as u64 {
            return None;
        }
        let mut hdr = vec![0u8; HEADER_BYTES];
        file.read_exact(&mut hdr).ok()?;
        let total_sectors = ((file_len as usize).div_ceil(SECTOR)).max(HEADER_SECTORS);
        let mut used = vec![false; total_sectors];
        used[..HEADER_SECTORS].fill(true);
        let mut offsets = [0u32; 1024];
        let mut timestamps = [0u32; 1024];
        for i in 0..1024 {
            let b = i * 4;
            let loc = u32::from_be_bytes([hdr[b], hdr[b + 1], hdr[b + 2], hdr[b + 3]]);
            let ts = u32::from_be_bytes([hdr[4096 + b], hdr[4096 + b + 1], hdr[4096 + b + 2], hdr[4096 + b + 3]]);
            timestamps[i] = ts;
            if loc == 0 {
                continue;
            }
            let sector_off = (loc >> 8) as usize;
            let mut sector_cnt = (loc & 0xFF) as usize;
            if sector_cnt == 255 && sector_off >= HEADER_SECTORS && (sector_off * SECTOR + 4) as u64 <= file_len {
                let mut len_buf = [0u8; 4];
                if file.seek(SeekFrom::Start(sector_off as u64 * SECTOR as u64)).is_ok() && file.read_exact(&mut len_buf).is_ok() {
                    let real_len = u32::from_be_bytes(len_buf) as usize;
                    sector_cnt = (real_len.saturating_add(4)).div_ceil(SECTOR);
                }
            }
            if sector_off >= HEADER_SECTORS && sector_cnt > 0 && sector_off.checked_add(sector_cnt).is_some_and(|e| e <= total_sectors) {
                used[sector_off..sector_off + sector_cnt].fill(true);
                offsets[i] = loc;
            }
        }
        let free_hint = (HEADER_SECTORS..used.len()).find(|&i| !used[i]).unwrap_or(used.len());
        let dir = path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
        Some(Self { file, dir, writable, offsets, timestamps, used, free_hint })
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
        let hdr = vec![0u8; HEADER_BYTES];
        file.write_all(&hdr).ok()?;
        let dir = path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
        Some(Self {
            file,
            dir,
            writable: true,
            offsets: [0u32; 1024],
            timestamps: [0u32; 1024],
            used: vec![true; HEADER_SECTORS],
            free_hint: HEADER_SECTORS,
        })
    }

    fn external_path(&self, pos: ChunkPos) -> PathBuf {
        self.dir.join(format!("c.{}.{}.mcc", pos.x, pos.z))
    }

    fn read_chunk_nbt(&mut self, pos: ChunkPos, sc: &mut AnvilScratch) -> bool {
        let loc = self.offsets[region_slot(pos)];
        if loc == 0 {
            return false;
        }
        let sector_off = (loc >> 8) as usize;
        let mut sector_cnt = (loc & 0xFF) as usize;
        if sector_off < HEADER_SECTORS || sector_cnt == 0 {
            return false;
        }
        if sector_cnt == 255 {
            let mut len_buf = [0u8; 4];
            if self.file.seek(SeekFrom::Start(sector_off as u64 * SECTOR as u64)).is_err() || self.file.read_exact(&mut len_buf).is_err() {
                return false;
            }
            let real_len = u32::from_be_bytes(len_buf) as usize;
            sector_cnt = (real_len.saturating_add(4)).div_ceil(SECTOR);
        }
        let byte_cap = sector_cnt.saturating_mul(SECTOR);
        if byte_cap == 0 || byte_cap > MAX_COMPRESSED_CHUNK {
            return false;
        }
        if self.file.seek(SeekFrom::Start(sector_off as u64 * SECTOR as u64)).is_err() {
            return false;
        }
        sc.comp.resize(byte_cap, 0);
        let read_n = match read_up_to(&mut self.file, &mut sc.comp) {
            Some(n) => n,
            None => return false,
        };
        sc.comp.truncate(read_n);
        if sc.comp.len() < 5 {
            return false;
        }
        let declared_len = u32::from_be_bytes([sc.comp[0], sc.comp[1], sc.comp[2], sc.comp[3]]) as usize;
        let version = sc.comp[4];
        if declared_len == 0 {
            return false;
        }
        sc.raw.clear();
        if (version & EXTERNAL_FLAG) != 0 {
            let ext_ver = version & !EXTERNAL_FLAG;
            let ext_path = self.external_path(pos);
            let Ok(ext_bytes) = std::fs::read(&ext_path) else {
                return false;
            };
            if ext_bytes.len() > MAX_COMPRESSED_CHUNK {
                return false;
            }
            decompress_anvil(ext_ver, &ext_bytes, &mut sc.raw)
        } else {
            let stream_len = declared_len - 1;
            if 5 + stream_len > sc.comp.len() {
                return false;
            }
            decompress_anvil(version, &sc.comp[5..5 + stream_len], &mut sc.raw)
        }
    }

    fn write_chunk_nbt(&mut self, pos: ChunkPos, nbt_bytes: &[u8], comp: &mut Vec<u8>) -> std::io::Result<()> {
        if !self.writable {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "region opened read-only"));
        }
        comp.clear();
        comp.resize(5, 0);
        {
            let mut enc = ZlibEncoder::new(&mut *comp, Compression::fast());
            enc.write_all(nbt_bytes)?;
            enc.finish()?;
        }
        let total_len = comp.len();
        let stream_len = total_len - 5;
        let declared_len = (stream_len + 1) as u32;
        comp[..4].copy_from_slice(&declared_len.to_be_bytes());
        comp[4] = VER_ZLIB;

        let slot = region_slot(pos);
        let old_loc = self.offsets[slot];
        let old_off = (old_loc >> 8) as usize;
        let old_cnt = (old_loc & 0xFF) as usize;
        let mut need = total_len.div_ceil(SECTOR).max(1);
        let ext_path = self.external_path(pos);

        let new_off;
        if need >= 256 {
            let tmp_path = self.dir.join(format!("tmp.{}.{}.{}.mcc", pos.x, pos.z, unix_timestamp_secs()));
            std::fs::write(&tmp_path, &comp[5..total_len])?;
            std::fs::rename(&tmp_path, &ext_path)?;
            need = 1;
            new_off = self.alloc_sectors(need);
            let mut stub = [0u8; SECTOR];
            stub[..4].copy_from_slice(&1u32.to_be_bytes());
            stub[4] = VER_ZLIB | EXTERNAL_FLAG;
            self.file.seek(SeekFrom::Start(new_off as u64 * SECTOR as u64))?;
            self.file.write_all(&stub)?;
        } else {
            let padded_len = need * SECTOR;
            if comp.len() < padded_len {
                comp.resize(padded_len, 0);
            }
            new_off = self.alloc_sectors(need);
            self.file.seek(SeekFrom::Start(new_off as u64 * SECTOR as u64))?;
            self.file.write_all(&comp[..padded_len])?;
            let _ = std::fs::remove_file(&ext_path);
        }

        let new_loc = ((new_off as u32) << 8) | (need as u32);
        let ts = unix_timestamp_secs();
        self.file.seek(SeekFrom::Start((slot * 4) as u64))?;
        self.file.write_all(&new_loc.to_be_bytes())?;
        self.file.seek(SeekFrom::Start((4096 + slot * 4) as u64))?;
        self.file.write_all(&ts.to_be_bytes())?;

        self.used[new_off..new_off + need].fill(true);
        if new_off == self.free_hint {
            let mut next = new_off + need;
            while next < self.used.len() && self.used[next] {
                next += 1;
            }
            self.free_hint = next;
        }
        if old_loc != 0 && old_off >= HEADER_SECTORS && old_cnt > 0 && old_cnt < 255 {
            let end = (old_off + old_cnt).min(self.used.len());
            self.used[old_off..end].fill(false);
            if old_off < self.free_hint {
                self.free_hint = old_off;
            }
        }
        self.offsets[slot] = new_loc;
        self.timestamps[slot] = ts;
        Ok(())
    }

    fn alloc_sectors(&mut self, need: usize) -> usize {
        let start = self.free_hint.max(HEADER_SECTORS);
        let mut run = 0usize;
        for i in start..self.used.len() {
            if !self.used[i] {
                run += 1;
                if run == need {
                    return i + 1 - run;
                }
            } else {
                run = 0;
            }
        }
        let off = self.used.len();
        self.used.resize(off + need, false);
        off
    }

    fn sync_if_writable(&self) {
        if self.writable {
            let _ = self.file.sync_data();
        }
    }

    fn allocated_chunks(&self, rx: i32, rz: i32) -> Vec<ChunkPos> {
        let mut out = Vec::new();
        for slot in 0..1024 {
            if self.offsets[slot] != 0 {
                let lx = (slot & 31) as i32;
                let lz = (slot >> 5) as i32;
                out.push(ChunkPos::new(rx * 32 + lx, rz * 32 + lz));
            }
        }
        out
    }
}

fn read_up_to(file: &mut File, buf: &mut [u8]) -> Option<usize> {
    let mut read_total = 0usize;
    while read_total < buf.len() {
        match file.read(&mut buf[read_total..]) {
            Ok(0) => break,
            Ok(n) => read_total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    Some(read_total)
}

fn decompress_anvil(ver: u8, src: &[u8], dst: &mut Vec<u8>) -> bool {
    match ver {
        VER_GZIP => {
            let mut dec = GzDecoder::new(src).take(MAX_UNCOMPRESSED_NBT as u64 + 1);
            dec.read_to_end(dst).is_ok() && dst.len() <= MAX_UNCOMPRESSED_NBT
        }
        VER_ZLIB => {
            let mut dec = ZlibDecoder::new(src).take(MAX_UNCOMPRESSED_NBT as u64 + 1);
            dec.read_to_end(dst).is_ok() && dst.len() <= MAX_UNCOMPRESSED_NBT
        }
        VER_NONE => {
            if src.len() > MAX_UNCOMPRESSED_NBT {
                return false;
            }
            dst.extend_from_slice(src);
            true
        }
        VER_LZ4 => decompress_lz4_java(src, dst),
        _ => false,
    }
}

/// Decompresses `net.jpountz.lz4.LZ4BlockInputStream` frames.
fn decompress_lz4_java(src: &[u8], dst: &mut Vec<u8>) -> bool {
    let mut cur = 0usize;
    while cur < src.len() {
        if cur + LZ4_HEADER_BYTES > src.len() || &src[cur..cur + 8] != LZ4_BLOCK_MAGIC {
            return false;
        }
        let token = src[cur + 8];
        let method = token & 0xF0;
        let comp_len = u32::from_le_bytes([src[cur + 9], src[cur + 10], src[cur + 11], src[cur + 12]]) as usize;
        let decomp_len = u32::from_le_bytes([src[cur + 13], src[cur + 14], src[cur + 15], src[cur + 16]]) as usize;
        cur += LZ4_HEADER_BYTES;
        if decomp_len == 0 && comp_len == 0 {
            break;
        }
        if cur.checked_add(comp_len).is_none_or(|e| e > src.len()) {
            return false;
        }
        if dst.len().checked_add(decomp_len).is_none_or(|e| e > MAX_UNCOMPRESSED_NBT) {
            return false;
        }
        match method {
            LZ4_METHOD_RAW => {
                if comp_len != decomp_len {
                    return false;
                }
                dst.extend_from_slice(&src[cur..cur + comp_len]);
            }
            LZ4_METHOD_LZ4 => {
                let old_len = dst.len();
                dst.resize(old_len + decomp_len, 0);
                let Ok(n) = lz4_flex::block::decompress_into(&src[cur..cur + comp_len], &mut dst[old_len..]) else {
                    return false;
                };
                if n != decomp_len {
                    return false;
                }
            }
            _ => return false,
        }
        cur += comp_len;
    }
    !dst.is_empty()
}

struct CachedAnvilRegion {
    file: Mutex<AnvilRegionFile>,
    last_touch: AtomicU64,
}

impl CachedAnvilRegion {
    fn new(file: AnvilRegionFile) -> Self {
        Self { file: Mutex::new(file), last_touch: AtomicU64::new(0) }
    }
}

/// Thread-safe bounded cache of open vanilla Anvil `.mca` region files.
pub struct AnvilStore {
    dirs: Vec<PathBuf>,
    regions: RwLock<AHashMap<(i32, i32), Option<Arc<CachedAnvilRegion>>>>,
    clock: AtomicU64,
}

impl AnvilStore {
    /// Opens Anvil overworld region directories under `world_dir`.
    /// Checks vanilla 26.3 (`dimensions/minecraft/overworld/region`) first, then `region`.
    pub fn open(world_dir: &str) -> Self {
        let base = PathBuf::from(world_dir);
        let dirs = vec![
            base.join("dimensions").join("minecraft").join("overworld").join("region"),
            base.join("region"),
        ];
        Self { dirs, regions: RwLock::new(AHashMap::new()), clock: AtomicU64::new(0) }
    }

    /// Opens Anvil overworld entity region directories under `world_dir`.
    /// Checks vanilla 26.3 (`dimensions/minecraft/overworld/entities`) first, then `entities`.
    pub fn open_entities(world_dir: &str) -> Self {
        let base = PathBuf::from(world_dir);
        let dirs = vec![
            base.join("dimensions").join("minecraft").join("overworld").join("entities"),
            base.join("entities"),
        ];
        Self { dirs, regions: RwLock::new(AHashMap::new()), clock: AtomicU64::new(0) }
    }

    /// Opens a single `.mca` region directory directly.
    pub fn open_region_dir(dir: impl Into<PathBuf>) -> Self {
        Self { dirs: vec![dir.into()], regions: RwLock::new(AHashMap::new()), clock: AtomicU64::new(0) }
    }

    fn resolve_existing_path(&self, (rx, rz): (i32, i32)) -> Option<PathBuf> {
        let name = format!("r.{rx}.{rz}.mca");
        for dir in &self.dirs {
            let candidate = dir.join(&name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    }

    fn resolve_write_path(&self, (rx, rz): (i32, i32)) -> PathBuf {
        let name = format!("r.{rx}.{rz}.mca");
        for dir in &self.dirs {
            let candidate = dir.join(&name);
            if candidate.exists() {
                return candidate;
            }
        }
        for dir in &self.dirs {
            if dir.is_dir() {
                return dir.join(&name);
            }
        }
        self.dirs[0].join(name)
    }

    fn get_region(&self, key: (i32, i32), create: bool) -> Option<Arc<CachedAnvilRegion>> {
        if !create {
            if let Some(entry) = self.regions.read().get(&key) {
                return entry.clone();
            }
        } else if let Some(Some(rf)) = self.regions.read().get(&key) {
            return Some(rf.clone());
        }

        let mut map = self.regions.write();
        if !create {
            if let Some(entry) = map.get(&key) {
                return entry.clone();
            }
        } else if let Some(Some(rf)) = map.get(&key) {
            return Some(rf.clone());
        }

        let open_count = map.values().filter(|v| v.is_some()).count();
        if open_count >= MAX_OPEN_REGIONS {
            let victim = map
                .iter()
                .filter_map(|(k, v)| v.as_ref().map(|arc| (*k, arc)))
                .filter(|(_, arc)| Arc::strong_count(arc) == 1)
                .min_by_key(|(_, arc)| arc.last_touch.load(Ordering::Relaxed))
                .map(|(k, _)| k);
            if let Some(k) = victim {
                map.remove(&k);
            }
        }

        let opened = if create {
            let path = self.resolve_write_path(key);
            AnvilRegionFile::open_or_create(&path).map(|rf| Arc::new(CachedAnvilRegion::new(rf)))
        } else {
            self.resolve_existing_path(key)
                .and_then(|path| AnvilRegionFile::open_existing(&path))
                .map(|rf| Arc::new(CachedAnvilRegion::new(rf)))
        };
        let ret = opened.clone();
        map.insert(key, opened);
        ret
    }

    /// Loads one chunk from vanilla `.mca` / `.mcc` if present and in `full` status.
    pub fn load_chunk(&self, pos: ChunkPos) -> Option<Chunk> {
        let rf = self.get_region(region_key(pos), false)?;
        with_anvil_scratch(|sc| {
            let ok = {
                let touch = self.clock.fetch_add(1, Ordering::Relaxed) + 1;
                rf.last_touch.store(touch, Ordering::Relaxed);
                rf.file.lock().read_chunk_nbt(pos, sc)
            };
            if !ok {
                return None;
            }
            let mut r = Reader::new(&sc.raw);
            let mut acc = Accounter::new(Accounter::UNCOMPRESSED_QUOTA);
            let (_, root) = read_named_with(&mut r, &mut acc).ok()??;
            import_chunk_nbt_with(pos, &root, sc)
        })
    }

    /// Serializes and writes `chunk` into the target `.mca` region file.
    pub fn save_chunk(&self, chunk: &Chunk) -> std::io::Result<()> {
        let Some(rf) = self.get_region(region_key(chunk.pos), true) else {
            return Err(std::io::Error::new(std::io::ErrorKind::Other, "cannot open anvil region"));
        };
        let tag = export_chunk_nbt(chunk);
        with_anvil_scratch(|sc| {
            sc.raw.clear();
            tag.write_named(&mut sc.raw, "");
            let touch = self.clock.fetch_add(1, Ordering::Relaxed) + 1;
            rf.last_touch.store(touch, Ordering::Relaxed);
            rf.file.lock().write_chunk_nbt(chunk.pos, &sc.raw, &mut sc.comp)
        })
    }

    /// Loads raw root NBT compound for `pos` from `.mca` / `.mcc` (used by entity/POI regions).
    pub fn load_raw_nbt(&self, pos: ChunkPos) -> Option<Tag> {
        let rf = self.get_region(region_key(pos), false)?;
        with_anvil_scratch(|sc| {
            let ok = {
                let touch = self.clock.fetch_add(1, Ordering::Relaxed) + 1;
                rf.last_touch.store(touch, Ordering::Relaxed);
                rf.file.lock().read_chunk_nbt(pos, sc)
            };
            if !ok {
                return None;
            }
            let mut r = Reader::new(&sc.raw);
            let mut acc = Accounter::new(Accounter::UNCOMPRESSED_QUOTA);
            let (_, root) = read_named_with(&mut r, &mut acc).ok()??;
            Some(root)
        })
    }

    /// Writes a raw root NBT compound for `pos` into `.mca` (used by entity/POI regions).
    pub fn save_raw_nbt(&self, pos: ChunkPos, tag: &Tag) -> std::io::Result<()> {
        let Some(rf) = self.get_region(region_key(pos), true) else {
            return Err(std::io::Error::new(std::io::ErrorKind::Other, "cannot open anvil region"));
        };
        with_anvil_scratch(|sc| {
            sc.raw.clear();
            tag.write_named(&mut sc.raw, "");
            let touch = self.clock.fetch_add(1, Ordering::Relaxed) + 1;
            rf.last_touch.store(touch, Ordering::Relaxed);
            rf.file.lock().write_chunk_nbt(pos, &sc.raw, &mut sc.comp)
        })
    }

    /// Flushes any writable open `.mca` region files to disk.
    pub fn flush(&self) {
        let open: Vec<Arc<CachedAnvilRegion>> = self.regions.read().values().filter_map(|v| v.as_ref().cloned()).collect();
        for rf in open {
            rf.file.lock().sync_if_writable();
        }
    }

    /// Lists chunk coordinates currently allocated in region `(rx, rz)`.
    pub fn list_chunks_in_region(&self, rx: i32, rz: i32) -> Vec<ChunkPos> {
        let probe = ChunkPos::new(rx * 32, rz * 32);
        let Some(rf) = self.get_region(region_key(probe), false) else {
            return Vec::new();
        };
        let out = rf.file.lock().allocated_chunks(rx, rz);
        out
    }
}

/// Decodes a parsed Anvil chunk root NBT compound into a `Chunk`.
pub fn import_chunk_nbt(pos: ChunkPos, root: &Tag) -> Option<Chunk> {
    with_anvil_scratch(|sc| import_chunk_nbt_with(pos, root, sc))
}

fn import_chunk_nbt_with(pos: ChunkPos, root: &Tag, sc: &mut AnvilScratch) -> Option<Chunk> {
    let status = match root.get("Status")? {
        Tag::String(s) => s.as_str(),
        _ => return None,
    };
    if status != "minecraft:full" && status != "full" {
        return None;
    }

    let plains = lut().plains_biome;
    let mut sections = Vec::with_capacity(SECTIONS);
    for _ in 0..SECTIONS {
        sections.push(Section { biomes: [plains; 64], ..Section::default() });
    }

    let data = rine_data::get();
    let biome_reg = data.registries.find("minecraft:worldgen/biome");
    let mut has_starlight = root.get("starlight.light_version").is_some();
    let mut loaded_light_sections = 0usize;

    if let Some(Tag::List(sec_tags)) = root.get("sections") {
        for st_tag in sec_tags {
            let sy_world = match st_tag.get("Y") {
                Some(Tag::Byte(y)) => i32::from(*y),
                Some(Tag::Int(y)) => *y,
                _ => continue,
            };
            if st_tag.get("starlight.skylight_state").is_some() || st_tag.get("starlight.blocklight_state").is_some() {
                has_starlight = true;
            }
            let sy_idx = sy_world - MIN_SECTION_Y;
            if sy_idx < 0 || sy_idx >= SECTIONS as i32 {
                continue;
            }
            let sec = &mut sections[sy_idx as usize];

            if let Some(bs) = st_tag.get("block_states") {
                decode_block_states(bs, sec, sc, &data.blocks);
            }
            if let Some(biomes) = st_tag.get("biomes") {
                decode_biomes(biomes, &mut sec.biomes, &mut sc.biome_pal, biome_reg, plains);
            }
            if let Some(Tag::ByteArray(sky)) = st_tag.get("SkyLight") {
                if sky.len() == 2048 {
                    let bytes: &[u8; 2048] = unsafe { &*(sky.as_ptr() as *const [u8; 2048]) };
                    if is_all_byte(bytes, 0xFF) {
                        sec.sky = Some(full_sky_arc());
                    } else if !is_all_byte(bytes, 0x00) {
                        sec.sky = Some(alloc_nibble_arc(bytes));
                    }
                    loaded_light_sections += 1;
                }
            }
            if let Some(Tag::ByteArray(bl)) = st_tag.get("BlockLight") {
                if bl.len() == 2048 {
                    let bytes: &[u8; 2048] = unsafe { &*(bl.as_ptr() as *const [u8; 2048]) };
                    if !is_all_byte(bytes, 0x00) {
                        sec.block_light = Some(alloc_nibble_arc(bytes));
                    }
                    loaded_light_sections += 1;
                }
            }
        }
    }

    let mut chunk = Chunk {
        pos,
        sections,
        motion_blocking: [0; 256],
        world_surface: [0; 256],
        motion_blocking_no_leaves: [0; 256],
        version: 1,
        dirty: false,
        block_entities: Vec::new(),
    };

    let hm_ok = if let Some(hm_tag) = root.get("Heightmaps") {
        unpack_heightmap(hm_tag, "WORLD_SURFACE", &mut chunk.world_surface)
            && unpack_heightmap(hm_tag, "MOTION_BLOCKING", &mut chunk.motion_blocking)
            && unpack_heightmap(hm_tag, "MOTION_BLOCKING_NO_LEAVES", &mut chunk.motion_blocking_no_leaves)
    } else {
        false
    };
    if !hm_ok {
        chunk.recalc_heightmaps();
    }

    if let Some(Tag::List(be_list)) = root.get("block_entities") {
        if let Some(be_reg) = data.registries.find("minecraft:block_entity_type") {
            let chunk_min_x = pos.x * 16;
            let chunk_min_z = pos.z * 16;
            for raw_be in be_list {
                let Some(id_str) = (match raw_be.get("id") {
                    Some(Tag::String(s)) => Some(s.as_str()),
                    _ => None,
                }) else {
                    continue;
                };
                let Some(type_id) = be_reg.id_with_default_ns(id_str) else {
                    continue;
                };
                let (Some(wx), Some(wy), Some(wz)) = (int_field(raw_be, "x"), int_field(raw_be, "y"), int_field(raw_be, "z")) else {
                    continue;
                };
                if wx - chunk_min_x < 0 || wx - chunk_min_x >= 16 || wz - chunk_min_z < 0 || wz - chunk_min_z >= 16 || !(MIN_Y..=MAX_Y).contains(&wy) {
                    continue;
                }
                let nbt = match raw_be {
                    Tag::Compound(fields) => {
                        let kept: Vec<(String, Tag)> = fields
                            .iter()
                            .filter(|(k, _)| !matches!(k.as_str(), "id" | "x" | "y" | "z" | "keepPacked"))
                            .cloned()
                            .collect();
                        if kept.is_empty() { None } else { Some(Tag::Compound(kept)) }
                    }
                    _ => None,
                };
                chunk.block_entities.push(BlockEntity {
                    x: (wx - chunk_min_x) as u8,
                    y: wy as i16,
                    z: (wz - chunk_min_z) as u8,
                    type_id,
                    nbt,
                });
            }
        }
    }

    let is_light_on = matches!(root.get("isLightOn"), Some(Tag::Byte(v)) if *v != 0);
    if !is_light_on || has_starlight || loaded_light_sections == 0 {
        crate::light::light_chunk(&mut chunk);
    }

    Some(chunk)
}

#[inline]
fn is_all_byte(arr: &[u8; 2048], target: u8) -> bool {
    let pat = u64::from_ne_bytes([target; 8]);
    let mut off = 0usize;
    while off < 2048 {
        let w = u64::from_ne_bytes([
            arr[off],
            arr[off + 1],
            arr[off + 2],
            arr[off + 3],
            arr[off + 4],
            arr[off + 5],
            arr[off + 6],
            arr[off + 7],
        ]);
        if w != pat {
            return false;
        }
        off += 8;
    }
    true
}

#[inline]
fn alloc_nibble_arc(src: &[u8; 2048]) -> Arc<[u8; 2048]> {
    let mut arc = Arc::new([0u8; 2048]);
    if let Some(dst) = Arc::get_mut(&mut arc) {
        dst.copy_from_slice(src);
    }
    arc
}

#[inline]
fn int_field(tag: &Tag, key: &str) -> Option<i32> {
    match tag.get(key)? {
        Tag::Int(v) => Some(*v),
        Tag::Short(v) => Some(i32::from(*v)),
        Tag::Byte(v) => Some(i32::from(*v)),
        Tag::Long(v) => Some(*v as i32),
        _ => None,
    }
}

fn unwrap_list_wrapper(mut t: &Tag) -> &Tag {
    while let Tag::Compound(fields) = t {
        if fields.len() == 1 && fields[0].0.is_empty() {
            t = &fields[0].1;
        } else {
            break;
        }
    }
    t
}

fn resolve_block_palette_entry(entry: &Tag, blocks: &rine_data::blocks::Blocks) -> u16 {
    let entry = unwrap_list_wrapper(entry);
    match entry {
        Tag::String(name) => blocks.block(name).map_or(0, |b| b.default_state as u16),
        Tag::Compound(_) => {
            let name = match entry.get("id").or_else(|| entry.get("Name")) {
                Some(Tag::String(s)) => s.as_str(),
                _ => return 0,
            };
            let mut st = match blocks.block(name) {
                Some(b) => b.default_state as u16,
                None => return 0,
            };
            if let Some(Tag::Compound(props)) = entry.get("properties").or_else(|| entry.get("Properties")) {
                for (k, val) in props {
                    match val {
                        Tag::String(v) => {
                            if let Some(next) = blocks.with_prop(st, k, v) {
                                st = next;
                            }
                        }
                        Tag::Byte(b) => {
                            let v = if *b == 0 { "false" } else { "true" };
                            if let Some(next) = blocks.with_prop(st, k, v) {
                                st = next;
                            }
                        }
                        Tag::Int(n) => {
                            let s = n.to_string();
                            if let Some(next) = blocks.with_prop(st, k, &s) {
                                st = next;
                            }
                        }
                        _ => {}
                    }
                }
            }
            st
        }
        _ => 0,
    }
}

fn decode_block_states(bs: &Tag, sec: &mut Section, sc: &mut AnvilScratch, blocks: &rine_data::blocks::Blocks) {
    let Some(Tag::List(pal_list)) = bs.get("palette") else {
        return;
    };
    if pal_list.is_empty() {
        return;
    }
    sc.block_pal.clear();
    sc.block_pal.reserve(pal_list.len());
    for entry in pal_list {
        sc.block_pal.push(resolve_block_palette_entry(entry, blocks));
    }

    let pal_len = sc.block_pal.len();
    if pal_len == 1 {
        sec.fill(sc.block_pal[0]);
        return;
    }
    let Some(Tag::LongArray(longs)) = bs.get("data") else {
        sec.fill(sc.block_pal[0]);
        return;
    };

    let bits = ceil_log2(pal_len).max(4);
    let values_per_long = 64 / bits;
    let expected_longs = 4096usize.div_ceil(values_per_long);
    if longs.len() < expected_longs {
        sec.fill(sc.block_pal[0]);
        return;
    }

    let fl_mask = flag::WATER | flag::LAVA;
    let rt_mask = flag::RANDOM_TICK;

    if pal_len <= 256 {
        let mut counts = [0u16; 256];
        let pal = &sc.block_pal;
        let dst = &mut sc.blocks_buf;

        if bits == 4 {
            // Fast 16-values-per-long decode for <=16-entry section palettes (vast majority of chunks).
            for (li, &raw_word) in longs[..256].iter().enumerate() {
                let w = raw_word as u64;
                let base = li * 16;
                for k in 0..16usize {
                    let pidx = ((w >> (k * 4)) & 0x0F) as usize;
                    let safe_idx = if pidx < pal_len { pidx } else { 0 };
                    counts[safe_idx] += 1;
                    dst[base + k] = pal[safe_idx];
                }
            }
        } else {
            let mask = (1u64 << bits) - 1;
            let mut idx = 0usize;
            for &raw_word in &longs[..expected_longs] {
                let mut w = raw_word as u64;
                let take = (4096 - idx).min(values_per_long);
                for _ in 0..take {
                    let pidx = (w & mask) as usize;
                    let safe_idx = if pidx < pal_len { pidx } else { 0 };
                    counts[safe_idx] += 1;
                    dst[idx] = pal[safe_idx];
                    idx += 1;
                    w >>= bits;
                }
            }
        }

        let mut na = 0u16;
        let mut fc = 0u16;
        let mut tc = 0u16;
        let mut distinct_states = 0usize;
        let mut only_state = 0u16;
        let mut has_only = true;
        for (pidx, &cnt) in counts[..pal_len].iter().enumerate() {
            if cnt == 0 {
                continue;
            }
            let st = pal[pidx];
            if distinct_states == 0 {
                only_state = st;
            } else if st != only_state {
                has_only = false;
            }
            distinct_states += 1;
            let flags = blocks.state(st).flags;
            if flags & flag::AIR == 0 {
                na += cnt;
            }
            if flags & fl_mask != 0 {
                fc += cnt;
            }
            if flags & rt_mask != 0 {
                tc += cnt;
            }
        }

        sec.non_air = na;
        sec.fluids = fc;
        sec.ticking = tc;
        if has_only {
            sec.blocks = None;
            sec.single = only_state;
        } else {
            sec.single = 0;
            sec.blocks = Some(Arc::new(sc.blocks_buf));
        }
    } else {
        let mask = (1u64 << bits) - 1;
        let pal = &sc.block_pal;
        let dst = &mut sc.blocks_buf;
        let mut na = 0u16;
        let mut fc = 0u16;
        let mut tc = 0u16;
        let mut idx = 0usize;
        let mut first = 0u16;
        let mut uniform = true;
        for &raw_word in &longs[..expected_longs] {
            let mut w = raw_word as u64;
            let take = (4096 - idx).min(values_per_long);
            for _ in 0..take {
                let pidx = (w & mask) as usize;
                let st = pal.get(pidx).copied().unwrap_or(0);
                if idx == 0 {
                    first = st;
                } else {
                    uniform &= st == first;
                }
                dst[idx] = st;
                let flags = blocks.state(st).flags;
                if flags & flag::AIR == 0 {
                    na += 1;
                }
                if flags & fl_mask != 0 {
                    fc += 1;
                }
                if flags & rt_mask != 0 {
                    tc += 1;
                }
                idx += 1;
                w >>= bits;
            }
        }
        sec.non_air = na;
        sec.fluids = fc;
        sec.ticking = tc;
        if uniform {
            sec.blocks = None;
            sec.single = first;
        } else {
            sec.single = 0;
            sec.blocks = Some(Arc::new(sc.blocks_buf));
        }
    }
}

fn decode_biomes(
    biomes_tag: &Tag,
    dst: &mut [u8; 64],
    pal: &mut Vec<u8>,
    biome_reg: Option<&rine_data::registry::Registry>,
    plains: u8,
) {
    let Some(Tag::List(pal_list)) = biomes_tag.get("palette") else {
        return;
    };
    if pal_list.is_empty() {
        return;
    }
    pal.clear();
    pal.reserve(pal_list.len());
    for entry in pal_list {
        let entry = unwrap_list_wrapper(entry);
        let id = match entry {
            Tag::String(name) => biome_reg.and_then(|r| r.id_with_default_ns(name)).unwrap_or(plains as u32) as u8,
            _ => plains,
        };
        pal.push(id);
    }

    if pal.len() == 1 {
        dst.fill(pal[0]);
        return;
    }
    let Some(Tag::LongArray(longs)) = biomes_tag.get("data") else {
        dst.fill(pal[0]);
        return;
    };
    let bits = ceil_log2(pal.len()).max(1);
    let values_per_long = 64 / bits;
    let expected_longs = 64usize.div_ceil(values_per_long);
    if longs.len() < expected_longs {
        dst.fill(pal[0]);
        return;
    }
    let mask = (1u64 << bits) - 1;
    let mut idx = 0usize;
    for &raw_word in &longs[..expected_longs] {
        let mut w = raw_word as u64;
        let take = (64 - idx).min(values_per_long);
        for _ in 0..take {
            let pidx = (w & mask) as usize;
            dst[idx] = pal.get(pidx).copied().unwrap_or(pal[0]);
            idx += 1;
            w >>= bits;
        }
    }
}

fn unpack_heightmap(hm_tag: &Tag, key: &str, dst: &mut [u16; 256]) -> bool {
    let Some(Tag::LongArray(longs)) = hm_tag.get(key) else {
        return false;
    };
    if longs.len() != HEIGHTMAP_LONGS {
        return false;
    }
    for (j, &raw_word) in longs.iter().enumerate() {
        let mut w = raw_word as u64;
        for k in 0..7 {
            let col = j * 7 + k;
            if col >= 256 {
                break;
            }
            dst[col] = (w & 0x1FF).min(HEIGHT as u64) as u16;
            w >>= 9;
        }
    }
    true
}

fn pack_heightmap(src: &[u16; 256]) -> Vec<i64> {
    let mut out = Vec::with_capacity(HEIGHTMAP_LONGS);
    for j in 0..HEIGHTMAP_LONGS {
        let mut v = 0u64;
        for k in 0..7 {
            let col = j * 7 + k;
            if col < 256 {
                v |= ((src[col] as u64) & 0x1FF) << (k * 9);
            }
        }
        out.push(v as i64);
    }
    out
}

fn encode_block_state_tag(state: u16, blocks: &rine_data::blocks::Blocks) -> Tag {
    let b = blocks.block_of(state);
    if state as u32 == b.default_state || b.props.is_empty() {
        return Tag::String(b.name.clone());
    }
    let local = state as u32 - b.min_state;
    let mut props = Vec::with_capacity(b.props.len());
    for p in &b.props {
        let idx = (local / p.stride) % p.values.len() as u32;
        props.push((p.name.clone(), Tag::String(p.values[idx as usize].clone())));
    }
    Tag::Compound(vec![
        ("id".into(), Tag::String(b.name.clone())),
        ("properties".into(), Tag::Compound(props)),
    ])
}

fn encode_block_states_nbt(sec: &Section, blocks: &rine_data::blocks::Blocks) -> Tag {
    let Some(arr) = &sec.blocks else {
        return Tag::Compound(vec![("palette".into(), Tag::List(vec![encode_block_state_tag(sec.single, blocks)]))]);
    };

    let (pal_tags, packed) = crate::encode::with_palette_scratch(|sc| {
        let mut pal = [0u16; 256];
        if let Some(pal_len) = sc.build(arr, &mut pal) {
            let pal_tags: Vec<Tag> = pal[..pal_len].iter().map(|&st| encode_block_state_tag(st, blocks)).collect();
            if pal_len == 1 {
                return (pal_tags, None);
            }
            let bits = ceil_log2(pal_len).max(4);
            let per_long = 64 / bits;
            let mut longs = Vec::with_capacity(4096usize.div_ceil(per_long));
            for chunk in sc.indices.chunks(per_long) {
                let mut v = 0u64;
                let mut shift = 0usize;
                for &k in chunk {
                    v |= (k as u64) << shift;
                    shift += bits;
                }
                longs.push(v as i64);
            }
            return (pal_tags, Some(longs));
        }

        // Rare >256 distinct block states in one section: build exact full palette.
        let mut map: AHashMap<u16, u16> = AHashMap::with_capacity(320);
        let mut pal_tags = Vec::with_capacity(320);
        let mut indices = Vec::with_capacity(4096);
        for &st in arr.iter() {
            let idx = match map.get(&st) {
                Some(&idx) => idx,
                None => {
                    let idx = pal_tags.len() as u16;
                    map.insert(st, idx);
                    pal_tags.push(encode_block_state_tag(st, blocks));
                    idx
                }
            };
            indices.push(idx);
        }
        let bits = ceil_log2(pal_tags.len()).max(4);
        let per_long = 64 / bits;
        let mut longs = Vec::with_capacity(4096usize.div_ceil(per_long));
        for chunk in indices.chunks(per_long) {
            let mut v = 0u64;
            let mut shift = 0usize;
            for &k in chunk {
                v |= (k as u64) << shift;
                shift += bits;
            }
            longs.push(v as i64);
        }
        (pal_tags, Some(longs))
    });

    match packed {
        None => Tag::Compound(vec![("palette".into(), Tag::List(pal_tags))]),
        Some(longs) => Tag::Compound(vec![
            ("palette".into(), Tag::List(pal_tags)),
            ("data".into(), Tag::LongArray(longs)),
        ]),
    }
}

fn encode_biomes_nbt(biomes: &[u8; 64], biome_reg: Option<&rine_data::registry::Registry>) -> Tag {
    let mut pal = Vec::with_capacity(8);
    let mut indices = [0u8; 64];
    for (i, &b) in biomes.iter().enumerate() {
        let idx = match pal.iter().position(|&p| p == b) {
            Some(pos) => pos as u8,
            None => {
                let pos = pal.len() as u8;
                pal.push(b);
                pos
            }
        };
        indices[i] = idx;
    }
    let pal_tags: Vec<Tag> = pal
        .iter()
        .map(|&b| {
            let name = biome_reg.and_then(|r| r.name(b as u32)).unwrap_or("minecraft:plains");
            Tag::String(name.to_string())
        })
        .collect();
    if pal_tags.len() == 1 {
        return Tag::Compound(vec![("palette".into(), Tag::List(pal_tags))]);
    }
    let bits = ceil_log2(pal_tags.len()).max(1);
    let per_long = 64 / bits;
    let mut longs = Vec::with_capacity(64usize.div_ceil(per_long));
    for chunk in indices.chunks(per_long) {
        let mut v = 0u64;
        let mut shift = 0usize;
        for &k in chunk {
            v |= (k as u64) << shift;
            shift += bits;
        }
        longs.push(v as i64);
    }
    Tag::Compound(vec![
        ("palette".into(), Tag::List(pal_tags)),
        ("data".into(), Tag::LongArray(longs)),
    ])
}

/// Encodes a `Chunk` into a vanilla 26.3 Anvil root NBT `Tag::Compound`.
pub fn export_chunk_nbt(chunk: &Chunk) -> Tag {
    let data = rine_data::get();
    let biome_reg = data.registries.find("minecraft:worldgen/biome");
    let be_reg = data.registries.find("minecraft:block_entity_type");

    let mut is_light_on = false;
    let mut section_tags = Vec::with_capacity(SECTIONS);
    for (sy, s) in chunk.sections.iter().enumerate() {
        let mut fields = Vec::with_capacity(5);
        fields.push(("Y".into(), Tag::Byte((MIN_SECTION_Y + sy as i32) as i8)));
        fields.push(("block_states".into(), encode_block_states_nbt(s, &data.blocks)));
        fields.push(("biomes".into(), encode_biomes_nbt(&s.biomes, biome_reg)));
        if let Some(sky) = &s.sky {
            is_light_on = true;
            fields.push(("SkyLight".into(), Tag::ByteArray(sky.iter().map(|&b| b as i8).collect())));
        }
        if let Some(bl) = &s.block_light {
            is_light_on = true;
            fields.push(("BlockLight".into(), Tag::ByteArray(bl.iter().map(|&b| b as i8).collect())));
        }
        section_tags.push(Tag::Compound(fields));
    }

    let mut be_tags = Vec::with_capacity(chunk.block_entities.len());
    for be in &chunk.block_entities {
        let ty = be_reg.and_then(|r| r.name(be.type_id)).unwrap_or("minecraft:chest").to_string();
        let mut fields = match &be.nbt {
            Some(Tag::Compound(existing)) => existing
                .iter()
                .filter(|(k, _)| !matches!(k.as_str(), "id" | "x" | "y" | "z" | "keepPacked"))
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
        fields.push(("id".into(), Tag::String(ty)));
        fields.push(("x".into(), Tag::Int(chunk.pos.x * 16 + be.x as i32)));
        fields.push(("y".into(), Tag::Int(i32::from(be.y))));
        fields.push(("z".into(), Tag::Int(chunk.pos.z * 16 + be.z as i32)));
        fields.push(("keepPacked".into(), Tag::Byte(0)));
        be_tags.push(Tag::Compound(fields));
    }

    let heightmaps = Tag::compound()
        .with("WORLD_SURFACE", Tag::LongArray(pack_heightmap(&chunk.world_surface)))
        .with("MOTION_BLOCKING", Tag::LongArray(pack_heightmap(&chunk.motion_blocking)))
        .with("MOTION_BLOCKING_NO_LEAVES", Tag::LongArray(pack_heightmap(&chunk.motion_blocking_no_leaves)));

    let mut root = Tag::compound()
        .with("DataVersion", Tag::Int(DATA_VERSION_26_3))
        .with("xPos", Tag::Int(chunk.pos.x))
        .with("yPos", Tag::Int(MIN_SECTION_Y))
        .with("zPos", Tag::Int(chunk.pos.z))
        .with("LastUpdate", Tag::Long(0))
        .with("InhabitedTime", Tag::Long(0))
        .with("Status", Tag::String("minecraft:full".into()))
        .with("sections", Tag::List(section_tags))
        .with("block_entities", Tag::List(be_tags))
        .with("block_ticks", Tag::List(Vec::new()))
        .with("fluid_ticks", Tag::List(Vec::new()))
        .with("Heightmaps", heightmaps)
        .with("structures", Tag::compound().with("starts", Tag::compound()).with("References", Tag::compound()));
    if is_light_on {
        root = root.with("isLightOn", Tag::Byte(1));
    }
    root
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::{is_full_sky_arc, idx};
    use crate::encode::encode_chunk_packet;
    use crate::storage::RegionStore;
    use bytes::BytesMut;
    use flate2::write::GzEncoder;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("rine-anvil-{tag}-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn vanilla_world_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("vanilla-data")
            .join("run")
            .join("world")
    }

    fn assert_chunks_equal(a: &Chunk, b: &Chunk) {
        assert_eq!(a.pos, b.pos);
        assert_eq!(a.world_surface, b.world_surface);
        assert_eq!(a.motion_blocking, b.motion_blocking);
        assert_eq!(a.motion_blocking_no_leaves, b.motion_blocking_no_leaves);
        assert_eq!(a.block_entities.len(), b.block_entities.len());
        for (be_a, be_b) in a.block_entities.iter().zip(b.block_entities.iter()) {
            assert_eq!((be_a.x, be_a.y, be_a.z, be_a.type_id), (be_b.x, be_b.y, be_b.z, be_b.type_id));
            assert_eq!(be_a.nbt, be_b.nbt);
        }
        for (sy, (sa, sb)) in a.sections.iter().zip(b.sections.iter()).enumerate() {
            assert_eq!(sa.non_air, sb.non_air, "section {sy} non_air");
            assert_eq!(sa.fluids, sb.fluids, "section {sy} fluids");
            assert_eq!(sa.ticking, sb.ticking, "section {sy} ticking");
            assert_eq!(sa.biomes, sb.biomes, "section {sy} biomes");
            for i in 0..4096 {
                assert_eq!(sa.get(i), sb.get(i), "section {sy} cell {i}");
            }
            assert_eq!(sa.sky.as_deref(), sb.sky.as_deref(), "section {sy} sky light");
            assert_eq!(sa.block_light.as_deref(), sb.block_light.as_deref(), "section {sy} block light");
        }
    }

    fn write_custom_mca_entry(mca_path: &Path, pos: ChunkPos, version_byte: u8, payload: &[u8]) {
        let mut rf = AnvilRegionFile::open_or_create(mca_path).unwrap();
        let slot = region_slot(pos);
        let total = 5 + payload.len();
        let need = total.div_ceil(SECTOR).max(1);
        let off = rf.alloc_sectors(need);
        let mut sec_buf = vec![0u8; need * SECTOR];
        sec_buf[..4].copy_from_slice(&((payload.len() + 1) as u32).to_be_bytes());
        sec_buf[4] = version_byte;
        sec_buf[5..5 + payload.len()].copy_from_slice(payload);
        rf.file.seek(SeekFrom::Start(off as u64 * SECTOR as u64)).unwrap();
        rf.file.write_all(&sec_buf).unwrap();
        let loc = ((off as u32) << 8) | (need as u32);
        rf.file.seek(SeekFrom::Start((slot * 4) as u64)).unwrap();
        rf.file.write_all(&loc.to_be_bytes()).unwrap();
        rf.file.sync_all().unwrap();
    }

    fn encode_lz4_java_stream(raw: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for chunk in raw.chunks(16 * 1024) {
            let comp = lz4_flex::block::compress(chunk);
            out.extend_from_slice(LZ4_BLOCK_MAGIC);
            out.push(LZ4_METHOD_LZ4 | 0x06);
            out.extend_from_slice(&(comp.len() as u32).to_le_bytes());
            out.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&comp);
        }
        // Append one empty-raw-block terminator frame.
        out.extend_from_slice(LZ4_BLOCK_MAGIC);
        out.push(LZ4_METHOD_RAW);
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out
    }

    #[test]
    fn vanilla_26_3_real_region_loads_and_encodes_and_roundtrips() {
        rine_data::init();
        let wdir = vanilla_world_dir();
        if !wdir.is_dir() {
            return;
        }
        let store = AnvilStore::open(&wdir.to_string_lossy());
        let coords = store.list_chunks_in_region(0, 0);
        assert!(coords.len() > 100, "expected real vanilla chunks in r.0.0.mca, got {}", coords.len());

        let bedrock = rine_data::get().blocks.default_state("minecraft:bedrock");
        let blocks = &rine_data::get().blocks;
        let mut full_loaded = 0usize;
        let mut saw_prop_state = false;
        let mut saw_be = false;
        let mut sample_chunk = None;
        let mut pkt_buf = BytesMut::with_capacity(64 * 1024);

        for pos in coords {
            if let Some(chunk) = store.load_chunk(pos) {
                full_loaded += 1;
                assert_eq!(chunk.get(0, MIN_Y, 0), bedrock, "chunk {pos:?} missing bedrock floor at y=-64");
                assert!(chunk.sections.iter().any(|s| s.non_air > 0), "chunk {pos:?} decoded empty");
                assert!(chunk.world_surface.iter().any(|&h| h > 0), "chunk {pos:?} empty heightmap");
                assert!(chunk.sections.iter().any(|s| s.sky.is_some()), "chunk {pos:?} missing sky light");
                for sec in &chunk.sections {
                    if let Some(arr) = &sec.blocks {
                        for &st in arr.iter() {
                            if st != blocks.block_of(st).default_state as u16 {
                                saw_prop_state = true;
                                break;
                            }
                        }
                    }
                    if saw_prop_state {
                        break;
                    }
                }
                if !chunk.block_entities.is_empty() {
                    saw_be = true;
                }
                pkt_buf.clear();
                encode_chunk_packet(&chunk, &mut pkt_buf);
                assert!(pkt_buf.len() > 256);
                if sample_chunk.is_none() || (!chunk.block_entities.is_empty() && full_loaded < 64) {
                    sample_chunk = Some(chunk);
                }
            }
        }
        assert!(full_loaded >= 64, "only loaded {full_loaded} full chunks from vanilla 26.3 r.0.0.mca");
        assert!(saw_prop_state, "expected non-default block states in vanilla 26.3 region");
        assert!(saw_be || full_loaded >= 64);

        // Save the real vanilla chunk into a fresh temp AnvilStore and verify full roundtrip fidelity.
        let orig = sample_chunk.expect("sample chunk");
        let tmp = temp_dir("real-rt");
        let out_store = AnvilStore::open(&tmp.to_string_lossy());
        out_store.save_chunk(&orig).unwrap();
        out_store.flush();

        let reloaded_store = AnvilStore::open(&tmp.to_string_lossy());
        let reloaded = reloaded_store.load_chunk(orig.pos).expect("reloaded chunk");
        assert_chunks_equal(&orig, &reloaded);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn anvil_codecs_gzip_zlib_none_lz4_and_external_mcc() {
        rine_data::init();
        let dir = temp_dir("codecs");
        let region_dir = dir.join("region");
        std::fs::create_dir_all(&region_dir).unwrap();
        let mca = region_dir.join("r.0.0.mca");

        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        let oak_log_x = rine_data::get().blocks.parse_state("minecraft:oak_log[axis=x]").unwrap();

        for (idx_case, ver) in [VER_GZIP, VER_ZLIB, VER_NONE, VER_LZ4, VER_ZLIB | EXTERNAL_FLAG].into_iter().enumerate() {
            let pos = ChunkPos::new(idx_case as i32, 0);
            let mut c = Chunk::new(pos);
            c.set(1, 0, 1, stone);
            c.set(2, 1, 2, oak_log_x);
            c.finish_bulk();
            crate::light::light_chunk(&mut c);

            let mut raw = Vec::new();
            export_chunk_nbt(&c).write_named(&mut raw, "");

            match ver {
                VER_GZIP => {
                    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
                    gz.write_all(&raw).unwrap();
                    let payload = gz.finish().unwrap();
                    write_custom_mca_entry(&mca, pos, VER_GZIP, &payload);
                }
                VER_ZLIB => {
                    let mut zl = ZlibEncoder::new(Vec::new(), Compression::fast());
                    zl.write_all(&raw).unwrap();
                    let payload = zl.finish().unwrap();
                    write_custom_mca_entry(&mca, pos, VER_ZLIB, &payload);
                }
                VER_NONE => {
                    write_custom_mca_entry(&mca, pos, VER_NONE, &raw);
                }
                VER_LZ4 => {
                    let payload = encode_lz4_java_stream(&raw);
                    write_custom_mca_entry(&mca, pos, VER_LZ4, &payload);
                }
                v if v == (VER_ZLIB | EXTERNAL_FLAG) => {
                    let mut zl = ZlibEncoder::new(Vec::new(), Compression::fast());
                    zl.write_all(&raw).unwrap();
                    let ext_payload = zl.finish().unwrap();
                    let ext_path = region_dir.join(format!("c.{}.{}.mcc", pos.x, pos.z));
                    std::fs::write(&ext_path, &ext_payload).unwrap();
                    write_custom_mca_entry(&mca, pos, v, &[]);
                }
                _ => unreachable!(),
            }
        }

        let store = AnvilStore::open(&dir.to_string_lossy());
        for idx_case in 0..5i32 {
            let loaded = store.load_chunk(ChunkPos::new(idx_case, 0)).unwrap_or_else(|| panic!("codec idx {idx_case} failed"));
            assert_eq!(loaded.get(1, 0, 1), stone);
            assert_eq!(loaded.get(2, 1, 2), oak_log_x);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn anvil_block_palettes_26_3_legacy_and_wide_plus_biomes() {
        rine_data::init();
        let pos = ChunkPos::new(-2, 5);
        let reg = &rine_data::get().blocks;
        let biome_reg = rine_data::get().registries.synced("minecraft:worldgen/biome");
        let desert_id = biome_reg.id("minecraft:desert").unwrap() as u8;
        let forest_id = biome_reg.id("minecraft:forest").unwrap() as u8;
        let taiga_id = biome_reg.id("minecraft:taiga").unwrap() as u8;
        let plains_id = biome_reg.id("minecraft:plains").unwrap() as u8;

        // Build >260 distinct block states in section Y=-4 (idx 0) to force 9-bit block palette,
        // legacy { Name, Properties } in section Y=-3 (idx 1), single-entry stone in Y=-2 (idx 2),
        // and 2-bit biomes in Y=-3.
        let mut wide_states = Vec::with_capacity(300);
        for blk in &reg.blocks {
            if wide_states.len() >= 280 {
                break;
            }
            if !blk.name.contains("air") {
                wide_states.push(blk.default_state as u16);
            }
        }
        let pal_9_tags: Vec<Tag> = wide_states.iter().map(|&st| encode_block_state_tag(st, reg)).collect();
        let bits9 = 9usize;
        let per_long9 = 64 / bits9;
        let mut data9 = Vec::with_capacity(4096usize.div_ceil(per_long9));
        let mut cell = 0usize;
        for _ in 0..4096usize.div_ceil(per_long9) {
            let mut w = 0u64;
            for k in 0..per_long9 {
                if cell >= 4096 {
                    break;
                }
                let pidx = (cell % wide_states.len()) as u64;
                w |= pidx << (k * bits9);
                cell += 1;
            }
            data9.push(w as i64);
        }

        // Legacy 1.20 section: Name/Properties.
        let oak_log_z = reg.parse_state("minecraft:oak_log[axis=z]").unwrap();
        let stone = reg.default_state("minecraft:stone");
        let legacy_pal = Tag::List(vec![
            Tag::compound().with("Name", Tag::String("minecraft:stone".into())),
            Tag::compound()
                .with("Name", Tag::String("minecraft:oak_log".into()))
                .with("Properties", Tag::compound().with("axis", Tag::String("z".into()))),
        ]);
        let mut data4 = vec![0i64; 256];
        data4[0] = 1i64; // index 0 -> palette[1] = oak_log[axis=z], rest stone

        let mut biome_longs = Vec::with_capacity(2);
        for half in 0..2 {
            let mut w = 0u64;
            for k in 0..32 {
                let q = half * 32 + k;
                let pidx = (q & 3) as u64;
                w |= pidx << (k * 2);
            }
            biome_longs.push(w as i64);
        }

        let sec0 = Tag::compound()
            .with("Y", Tag::Byte(-4))
            .with("block_states", Tag::compound().with("palette", Tag::List(pal_9_tags)).with("data", Tag::LongArray(data9)))
            .with("biomes", Tag::compound().with("palette", Tag::List(vec![Tag::String("minecraft:desert".into())])));
        let sec1 = Tag::compound()
            .with("Y", Tag::Byte(-3))
            .with("block_states", Tag::compound().with("palette", legacy_pal).with("data", Tag::LongArray(data4)))
            .with(
                "biomes",
                Tag::compound()
                    .with(
                        "palette",
                        Tag::List(vec![
                            Tag::String("minecraft:plains".into()),
                            Tag::String("minecraft:desert".into()),
                            Tag::String("minecraft:forest".into()),
                            Tag::String("minecraft:taiga".into()),
                        ]),
                    )
                    .with("data", Tag::LongArray(biome_longs)),
            );
        let sec2 = Tag::compound()
            .with("Y", Tag::Byte(-2))
            .with("block_states", Tag::compound().with("palette", Tag::List(vec![Tag::String("minecraft:stone".into())])))
            .with("biomes", Tag::compound().with("palette", Tag::List(vec![Tag::String("taiga".into())])));

        let root = Tag::compound()
            .with("Status", Tag::String("minecraft:full".into()))
            .with("isLightOn", Tag::Byte(0))
            .with("sections", Tag::List(vec![sec0, sec1, sec2]));

        let chunk = import_chunk_nbt(pos, &root).expect("import chunk");
        assert_eq!(chunk.get(0, -64, 0), wide_states[0]);
        assert_eq!(chunk.get(5, -64, 10), wide_states[idx(5, 0, 10) % wide_states.len()]);
        assert_eq!(chunk.get(0, -48, 0), oak_log_z);
        assert_eq!(chunk.get(1, -48, 0), stone);
        assert_eq!(chunk.sections[2].blocks.as_ref().map(|_| 1), None);
        assert_eq!(chunk.sections[2].single, stone);
        assert_eq!(chunk.biome_at(0, -64, 0), desert_id);
        assert_eq!(chunk.biome_at(0, -48, 0), plains_id);
        assert_eq!(chunk.biome_at(4, -48, 0), desert_id);
        assert_eq!(chunk.biome_at(8, -48, 0), forest_id);
        assert_eq!(chunk.biome_at(12, -48, 0), taiga_id);
        assert_eq!(chunk.biome_at(0, -32, 0), taiga_id);
        // `isLightOn: 0` must trigger relighting so open air at top is 15 via shared FULL_SKY.
        assert!(is_full_sky_arc(chunk.sections[SECTIONS - 1].sky.as_ref().unwrap()));

        // Also verify Export -> Import preserves wide 9-bit palette cleanly.
        let exported = export_chunk_nbt(&chunk);
        let reimported = import_chunk_nbt(pos, &exported).unwrap();
        assert_chunks_equal(&chunk, &reimported);
    }

    #[test]
    fn anvil_skips_proto_relights_starlight_and_handles_corrupt_safely() {
        rine_data::init();
        for status in ["minecraft:empty", "minecraft:features", "minecraft:light"] {
            let root = Tag::compound().with("Status", Tag::String(status.into())).with("sections", Tag::List(Vec::new()));
            assert!(import_chunk_nbt(ChunkPos::new(0, 0), &root).is_none(), "{status} must not load");
        }

        // Paper Starlight tag should ignore partial SkyLight and trigger `light_chunk`.
        let root_starlight = Tag::compound()
            .with("Status", Tag::String("minecraft:full".into()))
            .with("isLightOn", Tag::Byte(1))
            .with("starlight.light_version", Tag::Int(8))
            .with("sections", Tag::List(Vec::new()));
        let lit = import_chunk_nbt(ChunkPos::new(0, 0), &root_starlight).unwrap();
        assert!(is_full_sky_arc(lit.sections[SECTIONS - 1].sky.as_ref().unwrap()));

        // Corrupt `.mca` files must return None without panicking.
        let dir = temp_dir("corrupt");
        let region_dir = dir.join("region");
        std::fs::create_dir_all(&region_dir).unwrap();
        let mca = region_dir.join("r.0.0.mca");
        std::fs::write(&mca, b"too-short").unwrap();
        let store = AnvilStore::open(&dir.to_string_lossy());
        assert!(store.load_chunk(ChunkPos::new(0, 0)).is_none());

        drop(store);
        write_custom_mca_entry(&mca, ChunkPos::new(1, 0), 99, b"bad-codec");
        write_custom_mca_entry(&mca, ChunkPos::new(2, 0), VER_ZLIB, b"not-valid-zlib");
        let store2 = AnvilStore::open(&dir.to_string_lossy());
        assert!(store2.load_chunk(ChunkPos::new(1, 0)).is_none());
        assert!(store2.load_chunk(ChunkPos::new(2, 0)).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn anvil_block_entities_and_region_store_overlay() {
        rine_data::init();
        let dir = temp_dir("overlay");
        let anvil = AnvilStore::open(&dir.to_string_lossy());
        let pos = ChunkPos::new(3, -1);
        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        let chest = rine_data::get().blocks.default_state("minecraft:chest");
        let cmd_blk = rine_data::get().blocks.default_state("minecraft:command_block");
        let be_reg = rine_data::get().registries.find("minecraft:block_entity_type").unwrap();
        let chest_ty = be_reg.id("minecraft:chest").unwrap();
        let cmd_ty = be_reg.id("minecraft:command_block").unwrap();

        let mut c = Chunk::new(pos);
        c.set(2, 64, 3, stone);
        c.set(4, 65, 5, chest);
        c.set(6, 65, 7, cmd_blk);
        c.block_entities.push(BlockEntity {
            x: 4,
            y: 65,
            z: 5,
            type_id: chest_ty,
            nbt: Some(Tag::compound().with("Items", Tag::List(vec![Tag::compound().with("id", Tag::String("minecraft:diamond".into())).with("count", Tag::Int(5)).with("Slot", Tag::Byte(0))]))),
        });
        c.block_entities.push(BlockEntity {
            x: 6,
            y: 65,
            z: 7,
            type_id: cmd_ty,
            nbt: Some(Tag::compound().with("Command", Tag::String("say hi".into())).with("auto", Tag::Byte(1))),
        });
        c.finish_bulk();
        crate::light::light_chunk(&mut c);

        anvil.save_chunk(&c).unwrap();
        anvil.flush();
        let mca_path = dir.join("dimensions").join("minecraft").join("overworld").join("region").join("r.0.-1.mca");
        let mca_bytes_before = std::fs::read(&mca_path).unwrap();

        // Opening via `RegionStore` must transparently load the chunk from `.mca`,
        // persist subsequent modifications to `.rrg`, and never mutate the original `.mca`.
        let store = RegionStore::open(&dir.to_string_lossy());
        let loaded = store.load(pos).expect("loaded from anvil via RegionStore");
        assert_chunks_equal(&c, &loaded);
        assert_eq!(loaded.block_entities.len(), 2);

        let mut modified = loaded;
        let gold = rine_data::get().blocks.default_state("minecraft:gold_block");
        modified.set(8, 70, 9, gold);
        store.save(&modified);
        store.flush();

        let from_rrg = store.load(pos).expect("reloaded from rrg overlay");
        assert_eq!(from_rrg.get(8, 70, 9), gold);
        assert_eq!(from_rrg.block_entities.len(), 2);
        assert_eq!(std::fs::read(&mca_path).unwrap(), mca_bytes_before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn bench_anvil_load_vanilla_region() {
        use rayon::prelude::*;
        use std::time::Instant;

        rine_data::init();
        let wdir = vanilla_world_dir();
        if !wdir.is_dir() {
            println!("ANVIL_BENCH skipped: vanilla-data/run/world missing");
            return;
        }
        let store = AnvilStore::open(&wdir.to_string_lossy());
        let coords = store.list_chunks_in_region(0, 0);

        let t_seq = Instant::now();
        let mut seq_count = 0usize;
        for &pos in &coords {
            if store.load_chunk(pos).is_some() {
                seq_count += 1;
            }
        }
        let seq_ms = t_seq.elapsed().as_secs_f64() * 1000.0;

        // Open a fresh store so handle table & caches start cold on parallel load.
        let store_par = AnvilStore::open(&wdir.to_string_lossy());
        let t_par = Instant::now();
        let par_count: usize = coords.par_iter().filter(|&&pos| store_par.load_chunk(pos).is_some()).count();
        let par_ms = t_par.elapsed().as_secs_f64() * 1000.0;

        assert_eq!(seq_count, par_count);
        println!(
            "ANVIL_BENCH slots={} full_chunks={seq_count} seq_ms={seq_ms:.2} seq_us={:.1} par_ms={par_ms:.2} par_us={:.1}",
            coords.len(),
            (seq_ms * 1000.0) / seq_count.max(1) as f64,
            (par_ms * 1000.0) / par_count.max(1) as f64,
        );
    }
}
