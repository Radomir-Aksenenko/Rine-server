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

use crate::chunk::{full_sky_arc, BlockEntity, Chunk, ChunkPos, ChunkStatus, ChunkStructures, SavedTick, Section};
use crate::dim::DimensionId;
use ahash::AHashMap;
use parking_lot::{Mutex, RwLock};
use rine_data::blocks::flag;
use rine_protocol::nbt::read::read_named_with;
use rine_protocol::nbt::{Accounter, Tag};
use rine_protocol::Reader;
use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "saved/anvil_codec.rs"]
mod anvil_codec;
pub use anvil_codec::RegionCompression;
use anvil_codec::{compress_anvil, decompress_anvil};
#[cfg(test)]
use anvil_codec::{LZ4_BLOCK_MAGIC, LZ4_METHOD_LZ4, LZ4_METHOD_RAW, VER_GZIP, VER_LZ4, VER_NONE, VER_ZLIB};
#[cfg(test)]
use flate2::{write::ZlibEncoder, Compression};

/// Vanilla 26.3 `DataVersion` (`DetectedVersion.java`).
pub const DATA_VERSION_26_3: i32 = 5023;

const SECTOR: usize = 4096;
const HEADER_SECTORS: usize = 2;
const HEADER_BYTES: usize = HEADER_SECTORS * SECTOR;
const MAX_OPEN_REGIONS: usize = 64;
const MAX_COMPRESSED_CHUNK: usize = 32 * 1024 * 1024;
const HEIGHTMAP_LONGS: usize = 37;
const EXTERNAL_FLAG: u8 = 0x80;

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

    fn write_chunk_nbt(
        &mut self,
        pos: ChunkPos,
        nbt_bytes: &[u8],
        comp: &mut Vec<u8>,
        compression: RegionCompression,
        sync_writes: bool,
    ) -> std::io::Result<()> {
        if !self.writable {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "region opened read-only"));
        }
        comp.clear();
        comp.resize(5, 0);
        compress_anvil(compression, nbt_bytes, comp)?;
        let ver_byte = compression.version_byte();
        let total_len = comp.len();
        let stream_len = total_len - 5;
        let declared_len = (stream_len + 1) as u32;
        comp[..4].copy_from_slice(&declared_len.to_be_bytes());
        comp[4] = ver_byte;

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
            stub[4] = ver_byte | EXTERNAL_FLAG;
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
        if sync_writes {
            self.file.sync_data()?;
        }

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
    dim: DimensionId,
    min_y: i32,
    n_sec: usize,
    dirs: Vec<PathBuf>,
    regions: RwLock<AHashMap<(i32, i32), Option<Arc<CachedAnvilRegion>>>>,
    clock: AtomicU64,
    compression: AtomicU8,
    sync_writes: AtomicBool,
}

impl AnvilStore {
    fn new_store(dim: DimensionId, dirs: Vec<PathBuf>) -> Self {
        Self {
            dim,
            min_y: dim.min_y(),
            n_sec: dim.sections(),
            dirs,
            regions: RwLock::new(AHashMap::new()),
            clock: AtomicU64::new(0),
            compression: AtomicU8::new(RegionCompression::Deflate.version_byte()),
            sync_writes: AtomicBool::new(false),
        }
    }

    /// Configures `region-file-compression` and `sync-chunk-writes` (`DedicatedServerProperties`).
    pub fn set_io_options(&self, compression: RegionCompression, sync_writes: bool) {
        self.compression.store(compression.version_byte(), Ordering::Relaxed);
        self.sync_writes.store(sync_writes, Ordering::Relaxed);
    }

    #[inline]
    pub fn compression(&self) -> RegionCompression {
        RegionCompression::from_u8(self.compression.load(Ordering::Relaxed))
    }

    #[inline]
    pub fn sync_writes(&self) -> bool {
        self.sync_writes.load(Ordering::Relaxed)
    }
    /// Opens Anvil overworld region directories under `world_dir`.
    /// Checks vanilla 26.3 (`dimensions/minecraft/overworld/region`) first, then `region`.
    pub fn open(world_dir: &str) -> Self {
        Self::open_dim(world_dir, DimensionId::Overworld)
    }

    /// Opens Anvil region directories for `dim` under `world_dir`.
    /// Checks vanilla 26.3 (`dimensions/minecraft/<dim>/region`) first, then legacy (`region`, `DIM-1/region`, `DIM1/region`).
    pub fn open_dim(world_dir: &str, dim: DimensionId) -> Self {
        let base = PathBuf::from(world_dir);
        let mut dirs = vec![base.join(dim.storage_subpath()).join("region")];
        match dim.legacy_dir() {
            Some(legacy) => dirs.push(base.join(legacy).join("region")),
            None => dirs.push(base.join("region")),
        }
        Self::new_store(dim, dirs)
    }

    /// Opens Anvil overworld entity region directories under `world_dir`.
    /// Checks vanilla 26.3 (`dimensions/minecraft/overworld/entities`) first, then `entities`.
    pub fn open_entities(world_dir: &str) -> Self {
        Self::open_entities_dim(world_dir, DimensionId::Overworld)
    }

    /// Opens Anvil entity region directories for `dim` under `world_dir`.
    pub fn open_entities_dim(world_dir: &str, dim: DimensionId) -> Self {
        let base = PathBuf::from(world_dir);
        let mut dirs = vec![base.join(dim.storage_subpath()).join("entities")];
        match dim.legacy_dir() {
            Some(legacy) => dirs.push(base.join(legacy).join("entities")),
            None => dirs.push(base.join("entities")),
        }
        Self::new_store(dim, dirs)
    }

    /// Opens an Anvil region/entities/poi store under an arbitrary custom dimension subpath
    /// (e.g. `subpath = "dimensions/sky/aether"`, `leaf = "region" | "entities" | "poi"`).
    pub fn open_subpath(world_dir: &str, subpath: &str, leaf: &str) -> Self {
        Self::open_subpath_with_bounds(world_dir, subpath, leaf, -64, 384)
    }

    /// Opens an Anvil store under an arbitrary custom dimension subpath with explicit vertical bounds.
    pub fn open_subpath_with_bounds(world_dir: &str, subpath: &str, leaf: &str, min_y: i32, height: i32) -> Self {
        Self::open_subpath_with_dim_bounds(world_dir, subpath, leaf, DimensionId::Overworld, min_y, height)
    }

    /// Opens an Anvil store under a custom dimension subpath with explicit `dim` (skylight policy) and vertical bounds.
    pub fn open_subpath_with_dim_bounds(world_dir: &str, subpath: &str, leaf: &str, dim: DimensionId, min_y: i32, height: i32) -> Self {
        let mut store = Self::new_store(dim, vec![PathBuf::from(world_dir).join(subpath).join(leaf)]);
        store.min_y = min_y;
        store.n_sec = (height.max(16) / 16) as usize;
        store
    }

    /// Opens Anvil overworld POI region directories (`poi/r.<rx>.<rz>.mca`).
    pub fn open_poi(world_dir: &str) -> Self {
        Self::open_poi_dim(world_dir, DimensionId::Overworld)
    }

    /// Opens Anvil POI region directories (`dimensions/minecraft/<dim>/poi/r.<rx>.<rz>.mca`).
    pub fn open_poi_dim(world_dir: &str, dim: DimensionId) -> Self {
        let base = PathBuf::from(world_dir);
        let mut dirs = vec![base.join(dim.storage_subpath()).join("poi")];
        match dim.legacy_dir() {
            Some(legacy) => dirs.push(base.join(legacy).join("poi")),
            None => dirs.push(base.join("poi")),
        }
        Self::new_store(dim, dirs)
    }

    /// Opens a single `.mca` region directory directly.
    pub fn open_region_dir(dir: impl Into<PathBuf>) -> Self {
        Self::new_store(DimensionId::Overworld, vec![dir.into()])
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
            let (_, mut root) = read_named_with(&mut r, &mut acc).ok()??;
            let dv = nbt_data_version(&root);
            if (dv > 0 && dv < DATA_VERSION_26_3) || root.get("Level").is_some() {
                upgrade_chunk_nbt_in_place(&mut root, false);
            }
            import_chunk_nbt_with(pos, self.dim, self.min_y, self.n_sec, &root, sc)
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
            rf.file.lock().write_chunk_nbt(chunk.pos, &sc.raw, &mut sc.comp, self.compression(), self.sync_writes())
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
            rf.file.lock().write_chunk_nbt(pos, &sc.raw, &mut sc.comp, self.compression(), self.sync_writes())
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
    import_chunk_nbt_dim(pos, DimensionId::Overworld, root)
}

/// Decodes a parsed Anvil chunk root NBT compound for `dim` into a `Chunk`.
pub fn import_chunk_nbt_dim(pos: ChunkPos, dim: DimensionId, root: &Tag) -> Option<Chunk> {
    with_anvil_scratch(|sc| import_chunk_nbt_with(pos, dim, dim.min_y(), dim.sections(), root, sc))
}

fn import_chunk_nbt_with(pos: ChunkPos, dim: DimensionId, min_y: i32, n_sec: usize, root: &Tag, sc: &mut AnvilScratch) -> Option<Chunk> {
    let mut upgraded_owned: Option<Tag> = None;
    let dv = nbt_data_version(root);
    if (dv > 0 && dv < DATA_VERSION_26_3) || root.get("Level").is_some() {
        let mut cloned = root.clone();
        if upgrade_chunk_nbt_in_place(&mut cloned, false) {
            upgraded_owned = Some(cloned);
        }
    }
    let root = upgraded_owned.as_ref().unwrap_or(root);

    let status_str = match root.get("Status")? {
        Tag::String(s) => s.as_str(),
        _ => return None,
    };
    let chunk_status = ChunkStatus::parse(status_str)?;
    // Pre-terrain proto chunks (`empty`, `structure_starts`, `structure_references`, `biomes`) have
    // no generated terrain yet; returning `None` lets the generator build them cleanly.
    // Post-terrain statuses (`terrain`, `features`, `initialize_light`, `light`, `spawn`, `full`)
    // preserve all blocks, biomes, structures, ticks, and block entities without discarding data.
    if !chunk_status.has_terrain() {
        return None;
    }

    let n_sec = n_sec.max(1);
    let min_sec_y = min_y >> 4;
    let max_y = min_y + (n_sec as i32) * 16 - 1;
    let plains = lut().plains_biome;
    let mut sections = Vec::with_capacity(n_sec);
    for _ in 0..n_sec {
        sections.push(Section { biomes: [plains; 64], ..Section::default() });
    }

    let data = rine_data::get();
    let biome_reg = data.registries.find("minecraft:worldgen/biome");
    let mut has_starlight = root.get("starlight.light_version").is_some();
    let mut loaded_light_sections = 0usize;
    let mut block_light_below: Option<Arc<[u8; 2048]>> = None;
    let mut block_light_above: Option<Arc<[u8; 2048]>> = None;
    let mut sky_light_below: Option<Arc<[u8; 2048]>> = None;
    let mut sky_light_above: Option<Arc<[u8; 2048]>> = None;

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
            let sy_idx = sy_world - min_sec_y;
            if sy_idx == -1 || sy_idx == n_sec as i32 {
                if let Some(Tag::ByteArray(bl)) = st_tag.get("BlockLight") {
                    if bl.len() == 2048 {
                        let bytes: &[u8; 2048] = unsafe { &*(bl.as_ptr() as *const [u8; 2048]) };
                        if !is_all_byte(bytes, 0x00) {
                            let arc = alloc_nibble_arc(bytes);
                            if sy_idx == -1 {
                                block_light_below = Some(arc);
                            } else {
                                block_light_above = Some(arc);
                            }
                        }
                        loaded_light_sections += 1;
                    }
                }
                if dim.has_skylight() {
                    if let Some(Tag::ByteArray(sky)) = st_tag.get("SkyLight") {
                        if sky.len() == 2048 {
                            let bytes: &[u8; 2048] = unsafe { &*(sky.as_ptr() as *const [u8; 2048]) };
                            let arc = if is_all_byte(bytes, 0xFF) {
                                Some(full_sky_arc())
                            } else if !is_all_byte(bytes, 0x00) {
                                Some(alloc_nibble_arc(bytes))
                            } else {
                                None
                            };
                            if sy_idx == -1 {
                                sky_light_below = arc;
                            } else {
                                sky_light_above = arc;
                            }
                            loaded_light_sections += 1;
                        }
                    }
                }
                continue;
            }
            if sy_idx < 0 || sy_idx >= n_sec as i32 {
                continue;
            }
            let sec = &mut sections[sy_idx as usize];

            if let Some(bs) = st_tag.get("block_states") {
                decode_block_states(bs, sec, sc, &data.blocks);
            }
            if let Some(biomes) = st_tag.get("biomes") {
                decode_biomes(biomes, &mut sec.biomes, &mut sc.biome_pal, biome_reg, plains);
            }
            if dim.has_skylight() {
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

    let last_update = long_field(root, "LastUpdate").unwrap_or(0);
    let inhabited_time = long_field(root, "InhabitedTime").unwrap_or(0);
    let block_ticks = decode_saved_ticks(root.get("block_ticks"), pos);
    let fluid_ticks = decode_saved_ticks(root.get("fluid_ticks"), pos);
    let structures = decode_structures(root.get("structures"), pos);

    let mut chunk = Chunk {
        pos,
        dim,
        min_y,
        sections,
        motion_blocking: [0; 256],
        world_surface: [0; 256],
        motion_blocking_no_leaves: [0; 256],
        ocean_floor: [0; 256],
        version: 1,
        dirty: chunk_status != ChunkStatus::Full,
        light_complete: false,
        block_entities: Vec::new(),
        last_update,
        inhabited_time,
        status: chunk_status,
        block_ticks,
        fluid_ticks,
        structures,
        block_light_below,
        block_light_above,
        sky_light_below,
        sky_light_above,
        sky_light_sources: [(min_y - 1) as i16; 256],
        sky_sources_version: u64::MAX,
        blending_data: None,
        below_zero_retrogen: None,
        post_processing: root.get("PostProcessing").cloned(),
        upgrade_data: root.get("UpgradeData").cloned(),
    };

    let height = (n_sec as u64) * 16;
    let hm_ok = if let Some(hm_tag) = root.get("Heightmaps") {
        unpack_heightmap(hm_tag, "WORLD_SURFACE", height, &mut chunk.world_surface)
            && unpack_heightmap(hm_tag, "MOTION_BLOCKING", height, &mut chunk.motion_blocking)
            && unpack_heightmap(hm_tag, "MOTION_BLOCKING_NO_LEAVES", height, &mut chunk.motion_blocking_no_leaves)
            && unpack_heightmap(hm_tag, "OCEAN_FLOOR", height, &mut chunk.ocean_floor)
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
                if wx - chunk_min_x < 0 || wx - chunk_min_x >= 16 || wz - chunk_min_z < 0 || wz - chunk_min_z >= 16 || !(min_y..=max_y).contains(&wy) {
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

    if let Some(bd) = decode_blending_data(root.get("blending_data")) {
        chunk.blending_data = Some(bd);
    }
    if let Some(bzr) = decode_below_zero_retrogen(root.get("below_zero_retrogen")) {
        chunk.below_zero_retrogen = Some(bzr);
    }

    let is_light_on = chunk_status.is_or_after(ChunkStatus::Light)
        && matches!(root.get("isLightOn"), Some(Tag::Byte(v)) if *v != 0);
    if !is_light_on || has_starlight || loaded_light_sections == 0 {
        crate::light::light_chunk(&mut chunk);
        chunk.light_complete = false;
    } else {
        chunk.light_complete = true;
    }

    Some(chunk)
}

#[inline]
fn long_field(tag: &Tag, key: &str) -> Option<i64> {
    match tag.get(key)? {
        Tag::Long(v) => Some(*v),
        Tag::Int(v) => Some(i64::from(*v)),
        Tag::Short(v) => Some(i64::from(*v)),
        Tag::Byte(v) => Some(i64::from(*v)),
        _ => None,
    }
}

/// `SavedTick.filterTickListForChunk` (`world/ticks/SavedTick.java`).
fn decode_saved_ticks(tag: Option<&Tag>, pos: ChunkPos) -> Vec<SavedTick> {
    let Some(Tag::List(list)) = tag else { return Vec::new() };
    let mut out = Vec::with_capacity(list.len());
    for entry in list {
        let Some(id) = entry.get_str("i") else { continue };
        let (Some(x), Some(y), Some(z)) = (int_field(entry, "x"), int_field(entry, "y"), int_field(entry, "z")) else {
            continue;
        };
        if (x >> 4) != pos.x || (z >> 4) != pos.z {
            continue;
        }
        let delay = int_field(entry, "t").unwrap_or(0);
        let priority = int_field(entry, "p").unwrap_or(0);
        out.push(SavedTick { id: id.to_string(), x, y, z, delay, priority });
    }
    out
}

fn encode_saved_ticks(ticks: &[SavedTick]) -> Tag {
    let mut list = Vec::with_capacity(ticks.len());
    for t in ticks {
        list.push(
            Tag::compound()
                .with("i", Tag::String(t.id.clone()))
                .with("x", Tag::Int(t.x))
                .with("y", Tag::Int(t.y))
                .with("z", Tag::Int(t.z))
                .with("t", Tag::Int(t.delay))
                .with("p", Tag::Int(t.priority)),
        );
    }
    Tag::List(list)
}

/// `SerializableChunkData.unpackStructureStart` + `unpackStructureReferences`.
fn decode_structures(tag: Option<&Tag>, pos: ChunkPos) -> ChunkStructures {
    let Some(s_tag) = tag else { return ChunkStructures::default() };
    let mut starts = Vec::new();
    if let Some(Tag::Compound(entries)) = s_tag.get("starts") {
        for (k, v) in entries {
            if matches!(v, Tag::Compound(_)) {
                starts.push((k.clone(), v.clone()));
            }
        }
    }
    let mut references = Vec::new();
    if let Some(Tag::Compound(entries)) = s_tag.get("References") {
        for (k, v) in entries {
            if let Tag::LongArray(arr) = v {
                let valid: Vec<i64> = arr
                    .iter()
                    .copied()
                    .filter(|&packed| {
                        let rx = (packed & 0xFFFF_FFFF) as i32;
                        let rz = ((packed as u64) >> 32) as i32;
                        (rx - pos.x).abs().max((rz - pos.z).abs()) <= 8
                    })
                    .collect();
                if !valid.is_empty() {
                    references.push((k.clone(), valid));
                }
            }
        }
    }
    ChunkStructures { starts, references }
}

/// `SerializableChunkData.packStructureData`.
fn encode_structures(structures: &ChunkStructures) -> Tag {
    let starts_tag = Tag::Compound(structures.starts.clone());
    let mut ref_entries = Vec::with_capacity(structures.references.len());
    for (k, arr) in &structures.references {
        if !arr.is_empty() {
            ref_entries.push((k.clone(), Tag::LongArray(arr.clone())));
        }
    }
    Tag::compound()
        .with("starts", starts_tag)
        .with("References", Tag::Compound(ref_entries))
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

fn unpack_heightmap(hm_tag: &Tag, key: &str, max_height: u64, dst: &mut [u16; 256]) -> bool {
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
            dst[col] = (w & 0x1FF).min(max_height) as u16;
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

    let min_sec_y = chunk.min_section_y();
    let mut is_light_on = false;
    let mut section_tags = Vec::with_capacity(chunk.sections.len() + 2);
    if chunk.block_light_below.is_some() || chunk.sky_light_below.is_some() {
        is_light_on = true;
        let mut t = Tag::compound().with("Y", Tag::Byte((min_sec_y - 1) as i8));
        if let Some(sky) = &chunk.sky_light_below {
            t = t.with("SkyLight", Tag::ByteArray(sky.iter().map(|&b| b as i8).collect()));
        }
        if let Some(bl) = &chunk.block_light_below {
            t = t.with("BlockLight", Tag::ByteArray(bl.iter().map(|&b| b as i8).collect()));
        }
        section_tags.push(t);
    }
    for (sy, s) in chunk.sections.iter().enumerate() {
        let mut fields = Vec::with_capacity(5);
        fields.push(("Y".into(), Tag::Byte((min_sec_y + sy as i32) as i8)));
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
    if chunk.block_light_above.is_some() || chunk.sky_light_above.is_some() {
        is_light_on = true;
        let mut t = Tag::compound().with("Y", Tag::Byte((min_sec_y + chunk.sections.len() as i32) as i8));
        if let Some(sky) = &chunk.sky_light_above {
            t = t.with("SkyLight", Tag::ByteArray(sky.iter().map(|&b| b as i8).collect()));
        }
        if let Some(bl) = &chunk.block_light_above {
            t = t.with("BlockLight", Tag::ByteArray(bl.iter().map(|&b| b as i8).collect()));
        }
        section_tags.push(t);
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
        .with("MOTION_BLOCKING_NO_LEAVES", Tag::LongArray(pack_heightmap(&chunk.motion_blocking_no_leaves)))
        .with("OCEAN_FLOOR", Tag::LongArray(pack_heightmap(&chunk.ocean_floor)));

    let mut root = Tag::compound()
        .with("DataVersion", Tag::Int(DATA_VERSION_26_3))
        .with("xPos", Tag::Int(chunk.pos.x))
        .with("yPos", Tag::Int(min_sec_y))
        .with("zPos", Tag::Int(chunk.pos.z))
        .with("LastUpdate", Tag::Long(chunk.last_update))
        .with("InhabitedTime", Tag::Long(chunk.inhabited_time))
        .with("Status", Tag::String(chunk.status.as_str().into()))
        .with("sections", Tag::List(section_tags))
        .with("block_entities", Tag::List(be_tags))
        .with("block_ticks", encode_saved_ticks(&chunk.block_ticks))
        .with("fluid_ticks", encode_saved_ticks(&chunk.fluid_ticks))
        .with("Heightmaps", heightmaps)
        .with("structures", encode_structures(&chunk.structures));
    if chunk.light_complete && is_light_on {
        root = root.with("isLightOn", Tag::Byte(1));
    }
    if let Some(bd) = &chunk.blending_data {
        root = root.with("blending_data", encode_blending_data(bd));
    }
    if let Some((target_status, missing_bedrock)) = &chunk.below_zero_retrogen {
        root = root.with("below_zero_retrogen", encode_below_zero_retrogen(*target_status, missing_bedrock));
    }
    if let Some(pp) = &chunk.post_processing {
        root = root.with("PostProcessing", pp.clone());
    }
    if let Some(ud) = &chunk.upgrade_data {
        root = root.with("UpgradeData", ud.clone());
    }
    root
}

fn decode_blending_data(tag: Option<&Tag>) -> Option<rine_worldgen::blending::BlendingData> {
    let t = tag?;
    let min_sec = int_field(t, "min_section")?;
    let max_sec = int_field(t, "max_section")?;
    let mut bd = rine_worldgen::blending::BlendingData::new(min_sec, max_sec);
    if let Some(Tag::List(hs)) = t.get("heights") {
        let mut parsed = Vec::with_capacity(hs.len());
        for h in hs {
            match h {
                Tag::Double(v) => parsed.push(*v),
                Tag::Float(v) => parsed.push(f64::from(*v)),
                Tag::Int(v) => parsed.push(f64::from(*v)),
                _ => parsed.push(f64::MAX),
            }
        }
        if !parsed.is_empty() {
            bd.heights = parsed;
        }
    }
    if let Some(Tag::List(cols)) = t.get("densities") {
        for (idx, col_tag) in cols.iter().enumerate().take(bd.densities.len()) {
            if let Tag::List(vals) = unwrap_list_wrapper(col_tag) {
                if !vals.is_empty() {
                    let mut col = Vec::with_capacity(vals.len());
                    for v in vals {
                        match unwrap_list_wrapper(v) {
                            Tag::Double(d) => col.push(*d),
                            Tag::Float(f) => col.push(f64::from(*f)),
                            Tag::Int(i) => col.push(f64::from(*i)),
                            _ => col.push(0.0),
                        }
                    }
                    bd.densities[idx] = Some(col);
                }
            }
        }
    }
    if let Some(Tag::List(cols)) = t.get("biomes") {
        for (idx, col_tag) in cols.iter().enumerate().take(bd.biomes.len()) {
            if let Tag::List(vals) = unwrap_list_wrapper(col_tag) {
                if !vals.is_empty() {
                    let mut col = Vec::with_capacity(vals.len());
                    for v in vals {
                        if let Tag::String(s) = unwrap_list_wrapper(v) {
                            col.push(s.clone());
                        }
                    }
                    if !col.is_empty() {
                        bd.biomes[idx] = Some(col);
                    }
                }
            }
        }
    }
    Some(bd)
}

fn encode_blending_data(bd: &rine_worldgen::blending::BlendingData) -> Tag {
    let mut t = Tag::compound()
        .with("min_section", Tag::Int(bd.min_section))
        .with("max_section", Tag::Int(bd.max_section));
    if bd.heights.iter().any(|h| h.is_finite() && *h < 1.0e9) {
        t = t.with("heights", Tag::List(bd.heights.iter().map(|&h| Tag::Double(h)).collect()));
    }
    if bd.densities.iter().any(|c| c.is_some()) {
        let cols: Vec<Tag> = bd
            .densities
            .iter()
            .map(|c| match c {
                Some(vals) => Tag::List(vals.iter().map(|&d| Tag::Double(d)).collect()),
                None => Tag::List(Vec::new()),
            })
            .collect();
        t = t.with("densities", Tag::List(cols));
    }
    if bd.biomes.iter().any(|c| c.is_some()) {
        let cols: Vec<Tag> = bd
            .biomes
            .iter()
            .map(|c| match c {
                Some(vals) => Tag::List(vals.iter().map(|s| Tag::String(s.clone())).collect()),
                None => Tag::List(Vec::new()),
            })
            .collect();
        t = t.with("biomes", Tag::List(cols));
    }
    t
}

/// Returns the `DataVersion` integer inside an NBT compound, or `0` if absent.
#[inline]
pub(crate) fn nbt_data_version(tag: &Tag) -> i32 {
    match tag.get("DataVersion") {
        Some(Tag::Int(v)) => *v,
        Some(Tag::Compound(_)) => 0,
        _ => match tag.get("Data").and_then(|d| d.get("DataVersion")) {
            Some(Tag::Int(v)) => *v,
            _ => 0,
        },
    }
}

/// Renames pre-26.3 block ids to Vanilla 26.3 canonical ids (1.13–26.3).
#[inline]
pub(crate) fn fix_block_id_ver(id: &str, from_version: i32) -> &str {
    crate::legacy_datafix::fix_block_id_ver(id, from_version)
}

/// Renames pre-26.3 item ids to Vanilla 26.3 canonical ids (1.13–26.3).
#[inline]
pub(crate) fn fix_item_id_ver(id: &str, from_version: i32) -> &str {
    crate::legacy_datafix::fix_item_id_ver(id, from_version)
}

fn fix_enchantment_id_ver(id: &str, from_version: i32) -> &str {
    let short = id.strip_prefix("minecraft:").unwrap_or(id);
    if from_version < 3803 && short == "sweeping" { "minecraft:sweeping_edge" } else { id }
}

fn convert_enchantment_list_to_map(raw: Tag, from_ver: i32) -> Tag {
    match raw {
        Tag::List(entries) => {
            let mut map = Vec::with_capacity(entries.len());
            for ent in entries {
                let Some(id_raw) = ent.get_str("id") else { continue };
                let fixed_raw = fix_enchantment_id_ver(id_raw, from_ver);
                let id = if fixed_raw.contains(':') { fixed_raw.to_string() } else { format!("minecraft:{fixed_raw}") };
                map.push((id, Tag::Int(int_field(&ent, "lvl").unwrap_or(1).clamp(1, 255))));
            }
            Tag::Compound(map)
        }
        Tag::Compound(mut fields) => {
            if let Some(pos) = fields.iter().position(|(k, _)| k == "levels") {
                if let (_, Tag::Compound(inner)) = fields.remove(pos) {
                    return convert_enchantment_list_to_map(Tag::Compound(inner), from_ver);
                }
            }
            for (k, _) in fields.iter_mut() {
                let fixed = fix_enchantment_id_ver(k, from_ver);
                if fixed != k.as_str() { *k = fixed.to_string(); }
            }
            Tag::Compound(fields)
        }
        other => other,
    }
}

fn upgrade_palette_entry_in_place(entry: &mut Tag, from_ver: i32) {
    match entry {
        Tag::String(s) => {
            let fixed = fix_block_id_ver(s, from_ver);
            if fixed != s.as_str() { *s = fixed.to_string(); }
        }
        Tag::Compound(fields) => {
            let (mut id_val, mut props_val) = (None, None);
            for (k, v) in fields.drain(..) {
                match k.as_str() {
                    "Name" | "id" => if let Tag::String(s) = v { id_val = Some(fix_block_id_ver(&s, from_ver).to_string()); },
                    "Properties" | "properties" => if matches!(&v, Tag::Compound(p) if !p.is_empty()) { props_val = Some(v); },
                    _ => {}
                }
            }
            let Some(id) = id_val else { return };
            match props_val {
                Some(props) => { fields.push(("id".into(), Tag::String(id))); fields.push(("properties".into(), props)); }
                None => *entry = Tag::String(id),
            }
        }
        _ => {}
    }
}

#[inline]
fn custom_model_data_float(t: &Tag) -> Option<f32> {
    match t {
        Tag::Byte(v) => Some(f32::from(*v)),
        Tag::Short(v) => Some(f32::from(*v)),
        Tag::Int(v) => Some(*v as f32),
        Tag::Long(v) => Some(*v as f32),
        Tag::Float(v) => Some(*v),
        Tag::Double(v) => Some(*v as f32),
        _ => None,
    }
}

/// Migrates a pre-26.3 item stack (`tag` -> `components`, enchantment list -> flat map, item renames).
pub(crate) fn upgrade_item_stack_nbt_in_place(stack: &mut Tag, from_ver: i32) {
    let Tag::Compound(fields) = stack else { return };
    let flattened = crate::legacy_datafix::flatten_legacy_1_12_item(fields, from_ver);
    if !flattened {
        for (k, v) in fields.iter_mut() {
            if k == "id" {
                if let Tag::String(s) = v {
                    let fixed = fix_item_id_ver(s, from_ver);
                    if fixed != s.as_str() { *s = fixed.to_string(); }
                }
            }
        }
    }
    if let Some(pos) = fields.iter().position(|(k, _)| k == "Count") {
        let count_i32 = match &fields[pos].1 { Tag::Byte(b) => i32::from(*b), Tag::Int(i) => *i, Tag::Short(s) => i32::from(*s), _ => 1 };
        fields.remove(pos);
        if !fields.iter().any(|(k, _)| k == "count") { fields.push(("count".into(), Tag::Int(count_i32.max(1)))); }
    }
    if from_ver < 3837 {
        if let Some(pos) = fields.iter().position(|(k, _)| k == "tag") {
            if let (_, Tag::Compound(legacy)) = fields.remove(pos) {
                let mut comps = Vec::new();
                let mut custom_data = Vec::new();
                for (lk, lv) in legacy {
                    match lk.as_str() {
                        "Damage" => comps.push(("minecraft:damage".into(), lv)),
                        "RepairCost" => comps.push(("minecraft:repair_cost".into(), lv)),
                        "CustomModelData" => {
                            let val = if let Some(f) = custom_model_data_float(&lv) {
                                Tag::compound().with("floats", Tag::List(vec![Tag::Float(f)]))
                            } else {
                                lv
                            };
                            comps.push(("minecraft:custom_model_data".into(), val));
                        }
                        "Potion" => if let Tag::String(p) = lv { comps.push(("minecraft:potion_contents".into(), Tag::compound().with("potion", Tag::String(p)))); },
                        "Unbreakable" => if matches!(lv, Tag::Byte(b) if b != 0) || matches!(lv, Tag::Int(i) if i != 0) { comps.push(("minecraft:unbreakable".into(), Tag::compound())); },
                        "display" => if let Tag::Compound(disp) = lv {
                            for (dk, dv) in disp {
                                if dk == "Name" { comps.push(("minecraft:custom_name".into(), dv)); }
                                else if dk == "Lore" { comps.push(("minecraft:lore".into(), dv)); }
                                else if dk == "color" { comps.push(("minecraft:dyed_color".into(), Tag::compound().with("rgb", dv))); }
                            }
                        },
                        "Enchantments" => comps.push(("minecraft:enchantments".into(), convert_enchantment_list_to_map(lv, from_ver))),
                        "StoredEnchantments" => comps.push(("minecraft:stored_enchantments".into(), convert_enchantment_list_to_map(lv, from_ver))),
                        "AttributeModifiers" => comps.push(("minecraft:attribute_modifiers".into(), lv)),
                        "SkullOwner" => comps.push(("minecraft:profile".into(), lv)),
                        "BlockEntityTag" => {
                            let mut bet = lv;
                            if let Tag::Compound(ref mut bf) = bet {
                                if let Some((_, Tag::List(items))) = bf.iter_mut().find(|(k, _)| k == "Items") {
                                    for it in items.iter_mut() {
                                        upgrade_item_stack_nbt_in_place(it, from_ver);
                                    }
                                }
                            }
                            comps.push(("minecraft:block_entity_data".into(), bet));
                        }
                        "EntityTag" => comps.push(("minecraft:entity_data".into(), lv)),
                        "Trim" => comps.push(("minecraft:trim".into(), lv)),
                        "ChargedProjectiles" => comps.push(("minecraft:charged_projectiles".into(), lv)),
                        "Fireworks" => comps.push(("minecraft:fireworks".into(), lv)),
                        "map" => comps.push(("minecraft:map_id".into(), lv)),
                        "HideFlags" => comps.push(("minecraft:tooltip_display".into(), Tag::compound())),
                        _ => custom_data.push((lk, lv)),
                    }
                }
                if !custom_data.is_empty() {
                    comps.push(("minecraft:custom_data".into(), Tag::Compound(custom_data)));
                }
                if !comps.is_empty() && !fields.iter().any(|(k, _)| k == "components") {
                    fields.push(("components".into(), Tag::Compound(comps)));
                }
            }
        }
    }
    if let Some((_, Tag::Compound(comps))) = fields.iter_mut().find(|(k, _)| k == "components") {
        for (ck, cv) in comps.iter_mut() {
            if ck == "minecraft:enchantments" || ck == "minecraft:stored_enchantments" {
                let taken = std::mem::replace(cv, Tag::compound());
                *cv = convert_enchantment_list_to_map(taken, from_ver);
            } else if ck == "minecraft:custom_model_data" && from_ver < 4175 {
                if let Some(f) = custom_model_data_float(cv) {
                    *cv = Tag::compound().with("floats", Tag::List(vec![Tag::Float(f)]));
                }
            }
        }
    }
}

/// Upgrades a Chunk NBT compound (`DataFixTypes.CHUNK`) from pre-26.3 `DataVersion` to `DATA_VERSION_26_3`.
pub(crate) fn upgrade_chunk_nbt_in_place(root: &mut Tag, erase_cache: bool) -> bool {
    let from_ver = nbt_data_version(root);
    if from_ver >= DATA_VERSION_26_3 && !erase_cache {
        return false;
    }
    if let Tag::Compound(entries) = root {
        if let Some(pos) = entries.iter().position(|(k, _)| k == "Level") {
            if let (_, Tag::Compound(level_fields)) = entries.remove(pos) {
                for (k, v) in level_fields {
                    let mapped_k = match k.as_str() {
                        "Sections" => "sections".to_string(),
                        "TileEntities" => "block_entities".to_string(),
                        "TileTicks" => "block_ticks".to_string(),
                        "LiquidTicks" => "fluid_ticks".to_string(),
                        "Structures" => "structures".to_string(),
                        _ => k,
                    };
                    if !entries.iter().any(|(ek, _)| ek == &mapped_k) {
                        entries.push((mapped_k, v));
                    }
                }
            }
        }
        for (k, v) in entries.iter_mut() {
            if k == "Status" {
                if let Tag::String(s) = v {
                    let short = s.strip_prefix("minecraft:").unwrap_or(s.as_str());
                    match short {
                        "noise" | "surface" | "carvers" | "liquid_carvers" | "protochunk" => *s = "minecraft:terrain".to_string(),
                        "postprocessed" => *s = "minecraft:full".to_string(),
                        other if !s.contains(':') => *s = format!("minecraft:{other}"),
                        _ => {}
                    }
                }
            }
        }
        if let Some((_, Tag::List(sections))) = entries.iter_mut().find(|(k, _)| k == "sections") {
            for sec in sections.iter_mut() {
                if let Tag::Compound(sec_fields) = sec {
                    crate::legacy_datafix::upgrade_legacy_1_12_section(sec_fields);
                    crate::legacy_datafix::upgrade_legacy_1_13_to_1_17_section(sec_fields, from_ver);
                    if let Some((_, Tag::Compound(bs_fields))) = sec_fields.iter_mut().find(|(k, _)| k == "block_states") {
                        if let Some((_, Tag::List(pal))) = bs_fields.iter_mut().find(|(k, _)| k == "palette") {
                            for entry in pal.iter_mut() {
                                upgrade_palette_entry_in_place(entry, from_ver);
                            }
                        }
                    }
                    if erase_cache {
                        sec_fields.retain(|(k, _)| k != "BlockLight" && k != "SkyLight");
                    }
                }
            }
        }
        crate::legacy_datafix::upgrade_legacy_biomes(entries);
        if let Some((_, Tag::List(bes))) = entries.iter_mut().find(|(k, _)| k == "block_entities") {
            for be in bes.iter_mut() {
                if let Tag::Compound(be_fields) = be {
                    if let Some((_, Tag::String(id))) = be_fields.iter_mut().find(|(k, _)| k == "id") {
                        let fixed = crate::legacy_datafix::fix_block_entity_id_ver(id);
                        if fixed != id.as_str() {
                            *id = fixed.to_string();
                        }
                    }
                    if let Some((_, Tag::List(items))) = be_fields.iter_mut().find(|(k, _)| k == "Items") {
                        for item in items.iter_mut() {
                            upgrade_item_stack_nbt_in_place(item, from_ver);
                        }
                    }
                    if let Some((_, item)) = be_fields.iter_mut().find(|(k, _)| k == "item" || k == "Book" || k == "RecordItem") {
                        upgrade_item_stack_nbt_in_place(item, from_ver);
                    }
                }
            }
        }
        if erase_cache {
            entries.retain(|(k, _)| k != "Heightmaps" && k != "isLightOn");
        }
        if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| k == "DataVersion") {
            *existing = Tag::Int(DATA_VERSION_26_3);
        } else {
            entries.push(("DataVersion".to_string(), Tag::Int(DATA_VERSION_26_3)));
        }
    }
    true
}

fn decode_below_zero_retrogen(tag: Option<&Tag>) -> Option<(ChunkStatus, [u64; 4])> {
    let t = tag?;
    let target = t
        .get_str("target_status")
        .and_then(ChunkStatus::parse)
        .unwrap_or(ChunkStatus::Empty);
    let mut mask = [0u64; 4];
    if let Some(Tag::LongArray(arr)) = t.get("missing_bedrock") {
        for (dst, &src) in mask.iter_mut().zip(arr.iter()) {
            *dst = src as u64;
        }
    }
    Some((target, mask))
}

fn encode_below_zero_retrogen(target: ChunkStatus, missing_bedrock: &[u64; 4]) -> Tag {
    let mut t = Tag::compound().with("target_status", Tag::String(target.as_str().into()));
    if missing_bedrock.iter().any(|&w| w != 0) {
        t = t.with(
            "missing_bedrock",
            Tag::LongArray(missing_bedrock.iter().map(|&w| w as i64).collect()),
        );
    }
    t
}

#[cfg(test)]
#[path = "anvil_tests.rs"]
mod tests;
