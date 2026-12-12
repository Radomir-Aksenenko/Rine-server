//! Vanilla 26.3 Point of Interest storage (`PoiTypes`, `PoiRecord`, `PoiSection`,
//! `PoiManager`, `SectionStorage` backed by `dimensions/minecraft/<dim>/poi/r.<rx>.<rz>.mca`).

use crate::anvil::AnvilStore;
use crate::chunk::{Chunk, ChunkPos};
use crate::dim::DimensionId;
use crate::level::DATA_VERSION;
use ahash::{AHashMap, AHashSet};
use rine_protocol::nbt::Tag;
use std::sync::{Arc, OnceLock};

/// All 21 Vanilla 26.3 `PoiTypes` (`net.minecraft.world.entity.ai.village.poi.PoiTypes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum PoiType {
    Armorer = 0,
    Butcher = 1,
    Cartographer = 2,
    Cleric = 3,
    Farmer = 4,
    Fisherman = 5,
    Fletcher = 6,
    Leatherworker = 7,
    Librarian = 8,
    Mason = 9,
    Shepherd = 10,
    Toolsmith = 11,
    Weaponsmith = 12,
    Home = 13,
    Meeting = 14,
    Beehive = 15,
    BeeNest = 16,
    NetherPortal = 17,
    Lodestone = 18,
    LightningRod = 19,
    TestInstance = 20,
}

impl PoiType {
    /// Registry name (`minecraft:nether_portal`, `minecraft:home`, etc.).
    pub const fn id(self) -> &'static str {
        match self {
            Self::Armorer => "minecraft:armorer",
            Self::Butcher => "minecraft:butcher",
            Self::Cartographer => "minecraft:cartographer",
            Self::Cleric => "minecraft:cleric",
            Self::Farmer => "minecraft:farmer",
            Self::Fisherman => "minecraft:fisherman",
            Self::Fletcher => "minecraft:fletcher",
            Self::Leatherworker => "minecraft:leatherworker",
            Self::Librarian => "minecraft:librarian",
            Self::Mason => "minecraft:mason",
            Self::Shepherd => "minecraft:shepherd",
            Self::Toolsmith => "minecraft:toolsmith",
            Self::Weaponsmith => "minecraft:weaponsmith",
            Self::Home => "minecraft:home",
            Self::Meeting => "minecraft:meeting",
            Self::Beehive => "minecraft:beehive",
            Self::BeeNest => "minecraft:bee_nest",
            Self::NetherPortal => "minecraft:nether_portal",
            Self::Lodestone => "minecraft:lodestone",
            Self::LightningRod => "minecraft:lightning_rod",
            Self::TestInstance => "minecraft:test_instance",
        }
    }

    pub fn from_id(name: &str) -> Option<Self> {
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        Some(match short {
            "armorer" => Self::Armorer,
            "butcher" => Self::Butcher,
            "cartographer" => Self::Cartographer,
            "cleric" => Self::Cleric,
            "farmer" => Self::Farmer,
            "fisherman" => Self::Fisherman,
            "fletcher" => Self::Fletcher,
            "leatherworker" => Self::Leatherworker,
            "librarian" => Self::Librarian,
            "mason" => Self::Mason,
            "shepherd" => Self::Shepherd,
            "toolsmith" => Self::Toolsmith,
            "weaponsmith" => Self::Weaponsmith,
            "home" => Self::Home,
            "meeting" => Self::Meeting,
            "beehive" => Self::Beehive,
            "bee_nest" => Self::BeeNest,
            "nether_portal" => Self::NetherPortal,
            "lodestone" => Self::Lodestone,
            "lightning_rod" => Self::LightningRod,
            "test_instance" => Self::TestInstance,
            _ => return None,
        })
    }

    /// Vanilla `PoiType.maxTickets`.
    #[inline]
    pub const fn max_tickets(self) -> i32 {
        match self {
            Self::Meeting => 32,
            Self::Beehive | Self::BeeNest | Self::NetherPortal | Self::Lodestone | Self::LightningRod | Self::TestInstance => 0,
            _ => 1,
        }
    }

    /// Vanilla `PoiType.validRange`.
    #[inline]
    pub const fn valid_range(self) -> i32 {
        match self {
            Self::Meeting => 6,
            _ => 1,
        }
    }

    /// O(1) lookup of `PoiTypes.forState(state)` via precomputed per-state LUT.
    #[inline]
    pub fn for_state(state: u16) -> Option<Self> {
        state_poi_lut().get(state as usize).copied().flatten()
    }
}

fn state_poi_lut() -> &'static [Option<PoiType>] {
    static LUT: OnceLock<Vec<Option<PoiType>>> = OnceLock::new();
    LUT.get_or_init(|| {
        let blocks = &rine_data::get().blocks;
        (0..blocks.states.len())
            .map(|i| {
                let sid = i as u16;
                let name = blocks.block_of(sid).name.as_str();
                if name.ends_with("_bed") {
                    return (blocks.get_prop(sid, "part") == Some("head")).then_some(PoiType::Home);
                }
                if name.ends_with("lightning_rod") {
                    return Some(PoiType::LightningRod);
                }
                match name {
                    "minecraft:blast_furnace" => Some(PoiType::Armorer),
                    "minecraft:smoker" => Some(PoiType::Butcher),
                    "minecraft:cartography_table" => Some(PoiType::Cartographer),
                    "minecraft:brewing_stand" => Some(PoiType::Cleric),
                    "minecraft:composter" => Some(PoiType::Farmer),
                    "minecraft:barrel" => Some(PoiType::Fisherman),
                    "minecraft:fletching_table" => Some(PoiType::Fletcher),
                    "minecraft:cauldron"
                    | "minecraft:lava_cauldron"
                    | "minecraft:water_cauldron"
                    | "minecraft:powder_snow_cauldron" => Some(PoiType::Leatherworker),
                    "minecraft:lectern" => Some(PoiType::Librarian),
                    "minecraft:stonecutter" => Some(PoiType::Mason),
                    "minecraft:loom" => Some(PoiType::Shepherd),
                    "minecraft:smithing_table" => Some(PoiType::Toolsmith),
                    "minecraft:grindstone" => Some(PoiType::Weaponsmith),
                    "minecraft:bell" => Some(PoiType::Meeting),
                    "minecraft:beehive" => Some(PoiType::Beehive),
                    "minecraft:bee_nest" => Some(PoiType::BeeNest),
                    "minecraft:nether_portal" => Some(PoiType::NetherPortal),
                    "minecraft:lodestone" => Some(PoiType::Lodestone),
                    "minecraft:test_instance_block" => Some(PoiType::TestInstance),
                    _ => None,
                }
            })
            .collect()
    })
}

/// Vanilla `PoiManager.Occupancy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoiOccupancy {
    HasSpace,
    IsOccupied,
    Any,
}

impl PoiOccupancy {
    #[inline]
    pub fn matches(self, record: &PoiRecord) -> bool {
        match self {
            Self::HasSpace => record.has_space(),
            Self::IsOccupied => record.is_occupied(),
            Self::Any => true,
        }
    }
}

/// Vanilla `PoiRecord` (`pos`, `type`, `free_tickets`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoiRecord {
    pub pos: (i32, i32, i32),
    pub poi_type: PoiType,
    pub free_tickets: i32,
}

impl PoiRecord {
    #[inline]
    pub fn new(pos: (i32, i32, i32), poi_type: PoiType) -> Self {
        Self { pos, poi_type, free_tickets: poi_type.max_tickets() }
    }

    #[inline]
    pub fn has_space(&self) -> bool {
        self.free_tickets > 0
    }

    #[inline]
    pub fn is_occupied(&self) -> bool {
        self.free_tickets != self.poi_type.max_tickets()
    }

    #[inline]
    pub fn acquire_ticket(&mut self) -> bool {
        if self.free_tickets <= 0 {
            return false;
        }
        self.free_tickets -= 1;
        true
    }

    #[inline]
    pub fn release_ticket(&mut self) -> bool {
        if self.free_tickets >= self.poi_type.max_tickets() {
            return false;
        }
        self.free_tickets += 1;
        true
    }

    fn to_nbt(&self) -> Tag {
        Tag::compound()
            .with("pos", Tag::IntArray(vec![self.pos.0, self.pos.1, self.pos.2]))
            .with("type", Tag::String(self.poi_type.id().to_string()))
            .with("free_tickets", Tag::Int(self.free_tickets))
    }

    fn from_nbt(tag: &Tag) -> Option<Self> {
        let pos = match tag.get("pos")? {
            Tag::IntArray(a) if a.len() >= 3 => (a[0], a[1], a[2]),
            _ => return None,
        };
        let type_name = match tag.get("type")? {
            Tag::String(s) => s.as_str(),
            _ => return None,
        };
        let poi_type = PoiType::from_id(type_name)?;
        let free_tickets = match tag.get("free_tickets") {
            Some(Tag::Int(v)) => *v,
            Some(Tag::Short(v)) => i32::from(*v),
            Some(Tag::Byte(v)) => i32::from(*v),
            _ => 0,
        };
        Some(Self { pos, poi_type, free_tickets })
    }
}

/// Vanilla `SectionPos.sectionRelativePos(BlockPos)`: `((x & 15) << 8) | ((z & 15) << 4) | (y & 15)`.
#[inline]
fn section_rel_key((x, y, z): (i32, i32, i32)) -> u16 {
    (((x & 15) as u16) << 8) | (((z & 15) as u16) << 4) | ((y & 15) as u16)
}

/// Vanilla `PoiSection`: records within one 16x16x16 chunk section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoiSection {
    pub is_valid: bool,
    records: AHashMap<u16, PoiRecord>,
}

impl Default for PoiSection {
    fn default() -> Self {
        Self { is_valid: true, records: AHashMap::new() }
    }
}

impl PoiSection {
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn add(&mut self, pos: (i32, i32, i32), poi_type: PoiType) -> bool {
        let key = section_rel_key(pos);
        if let Some(old) = self.records.get(&key) {
            if old.poi_type == poi_type {
                return false;
            }
        }
        self.records.insert(key, PoiRecord::new(pos, poi_type));
        true
    }

    pub fn remove(&mut self, pos: (i32, i32, i32)) -> bool {
        self.records.remove(&section_rel_key(pos)).is_some()
    }

    pub fn get(&self, pos: (i32, i32, i32)) -> Option<&PoiRecord> {
        self.records.get(&section_rel_key(pos))
    }

    pub fn get_mut(&mut self, pos: (i32, i32, i32)) -> Option<&mut PoiRecord> {
        self.records.get_mut(&section_rel_key(pos))
    }

    pub fn iter(&self) -> impl Iterator<Item = &PoiRecord> {
        self.records.values()
    }

    fn to_nbt(&self) -> Tag {
        let mut records: Vec<&PoiRecord> = self.records.values().collect();
        records.sort_by_key(|r| r.pos);
        Tag::compound()
            .with("Valid", Tag::Byte(self.is_valid as i8))
            .with("Records", Tag::List(records.into_iter().map(PoiRecord::to_nbt).collect()))
    }

    fn from_nbt(tag: &Tag) -> Self {
        let is_valid = match tag.get("Valid") {
            Some(Tag::Byte(v)) => *v != 0,
            Some(Tag::Int(v)) => *v != 0,
            _ => false,
        };
        let mut records = AHashMap::new();
        if let Some(Tag::List(list)) = tag.get("Records") {
            for item in list {
                if let Some(rec) = PoiRecord::from_nbt(item) {
                    records.insert(section_rel_key(rec.pos), rec);
                }
            }
        }
        Self { is_valid, records }
    }
}

/// Detached snapshot of dirty POI chunks ready for off-tick persistence on `IO_SAVE_POOL`.
pub struct PoiSaveBatch {
    store: Arc<AnvilStore>,
    chunks: Vec<(ChunkPos, Tag)>,
}

impl PoiSaveBatch {
    #[inline]
    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Writes all snapshotted dirty POI chunks to disk and flushes the region store.
    pub fn write_all(self) -> std::io::Result<usize> {
        let mut written = 0usize;
        for (cpos, root) in self.chunks {
            self.store.save_raw_nbt(cpos, &root)?;
            written += 1;
        }
        self.store.flush();
        Ok(written)
    }
}

/// Vanilla 26.3 `PoiManager` + `SectionStorage` backed by `poi/r.<rx>.<rz>.mca`.
pub struct PoiManager {
    min_sec_y: i32,
    max_sec_y: i32,
    store: Option<Arc<AnvilStore>>,
    /// Loaded sections keyed by `(chunk_x, section_y, chunk_z)`.
    sections: AHashMap<(i32, i32, i32), PoiSection>,
    /// Chunks already loaded from disk (so missing chunks are not re-read on every query).
    loaded_chunks: AHashSet<ChunkPos>,
    /// Chunks modified in memory since the last flush.
    dirty_chunks: AHashSet<ChunkPos>,
}

impl PoiManager {
    /// Opens POI storage for `dim` under `world_dir` (`dimensions/minecraft/<dim>/poi/r.<rx>.<rz>.mca`).
    pub fn open(world_dir: &str, dim: DimensionId) -> Self {
        let min_sec_y = dim.min_y() >> 4;
        Self {
            min_sec_y,
            max_sec_y: min_sec_y + dim.sections() as i32 - 1,
            store: Some(Arc::new(AnvilStore::open_poi_dim(world_dir, dim))),
            sections: AHashMap::new(),
            loaded_chunks: AHashSet::new(),
            dirty_chunks: AHashSet::new(),
        }
    }

    /// Opens a POI manager under an arbitrary custom datapack dimension subpath (`dimensions/<ns>/<path>`).
    pub fn open_subpath(world_dir: &str, subpath: &str) -> Self {
        Self::open_subpath_with_bounds(world_dir, subpath, -64, 384)
    }

    /// Opens a POI manager under an arbitrary custom dimension subpath with explicit vertical bounds.
    pub fn open_subpath_with_bounds(world_dir: &str, subpath: &str, min_y: i32, height: i32) -> Self {
        let min_sec_y = min_y >> 4;
        Self {
            min_sec_y,
            max_sec_y: min_sec_y + (height.max(16) / 16) - 1,
            store: Some(Arc::new(AnvilStore::open_subpath_with_bounds(world_dir, subpath, "poi", min_y, height))),
            sections: AHashMap::new(),
            loaded_chunks: AHashSet::new(),
            dirty_chunks: AHashSet::new(),
        }
    }

    /// Creates an in-memory `PoiManager` without disk backing (useful for tests).
    pub fn in_memory(dim: DimensionId) -> Self {
        let min_sec_y = dim.min_y() >> 4;
        Self {
            min_sec_y,
            max_sec_y: min_sec_y + dim.sections() as i32 - 1,
            store: None,
            sections: AHashMap::new(),
            loaded_chunks: AHashSet::new(),
            dirty_chunks: AHashSet::new(),
        }
    }

    #[inline]
    fn min_sec_y(&self) -> i32 {
        self.min_sec_y
    }

    #[inline]
    fn max_sec_y(&self) -> i32 {
        self.max_sec_y
    }

    fn ensure_chunk_loaded(&mut self, pos: ChunkPos) {
        if !self.loaded_chunks.insert(pos) {
            return;
        }
        let Some(store) = &self.store else { return };
        let Some(root) = store.load_raw_nbt(pos) else { return };
        let Some(Tag::Compound(secs)) = root.get("Sections") else { return };
        let min_sy = self.min_sec_y();
        let max_sy = self.max_sec_y();
        for (y_str, sec_tag) in secs {
            let Ok(sy) = y_str.parse::<i32>() else { continue };
            if sy < min_sy || sy > max_sy {
                continue;
            }
            let sec = PoiSection::from_nbt(sec_tag);
            self.sections.insert((pos.x, sy, pos.z), sec);
        }
    }

    /// Adds a POI at `pos` (`PoiManager.add`). Returns `true` if added or changed.
    pub fn add(&mut self, pos: (i32, i32, i32), poi_type: PoiType) -> bool {
        let cpos = ChunkPos::new(pos.0 >> 4, pos.2 >> 4);
        let sy = pos.1 >> 4;
        if sy < self.min_sec_y() || sy > self.max_sec_y() {
            return false;
        }
        self.ensure_chunk_loaded(cpos);
        let sec = self.sections.entry((cpos.x, sy, cpos.z)).or_default();
        if sec.add(pos, poi_type) {
            self.dirty_chunks.insert(cpos);
            true
        } else {
            false
        }
    }

    /// Removes any POI at `pos` (`PoiManager.remove`). Returns `true` if removed.
    pub fn remove(&mut self, pos: (i32, i32, i32)) -> bool {
        let cpos = ChunkPos::new(pos.0 >> 4, pos.2 >> 4);
        let sy = pos.1 >> 4;
        self.ensure_chunk_loaded(cpos);
        if let Some(sec) = self.sections.get_mut(&(cpos.x, sy, cpos.z)) {
            if sec.remove(pos) {
                self.dirty_chunks.insert(cpos);
                return true;
            }
        }
        false
    }

    /// Updates POI records when a block state changes at `pos`.
    pub fn on_block_change(&mut self, pos: (i32, i32, i32), old_state: u16, new_state: u16) {
        let old_poi = PoiType::for_state(old_state);
        let new_poi = PoiType::for_state(new_state);
        if old_poi == new_poi {
            return;
        }
        if old_poi.is_some() {
            self.remove(pos);
        }
        if let Some(t) = new_poi {
            self.add(pos, t);
        }
    }

    /// Scans `chunk` and synchronizes its POI sections with actual block states
    /// (`PoiManager.checkConsistencyWithBlocks`).
    pub fn check_consistency_with_blocks(&mut self, chunk: &Chunk) {
        let cpos = chunk.pos;
        self.ensure_chunk_loaded(cpos);
        let min_y = chunk.min_y();
        let wx0 = cpos.x * 16;
        let wz0 = cpos.z * 16;

        for (si, section) in chunk.sections.iter().enumerate() {
            let sy = (min_y >> 4) + si as i32;
            let key = (cpos.x, sy, cpos.z);
            let had_sec = self.sections.get(&key).is_some_and(|s| !s.is_empty());
            if section.non_air == 0 && !had_sec {
                continue;
            }
            let mut found = Vec::new();
            if section.non_air > 0 {
                match &section.blocks {
                    None => {
                        if let Some(t) = PoiType::for_state(section.single) {
                            for ly in 0..16i32 {
                                for lz in 0..16i32 {
                                    for lx in 0..16i32 {
                                        found.push(((wx0 + lx, sy * 16 + ly, wz0 + lz), t));
                                    }
                                }
                            }
                        }
                    }
                    Some(arr) => {
                        for (idx, &st) in arr.iter().enumerate() {
                            if let Some(t) = PoiType::for_state(st) {
                                let lx = (idx & 15) as i32;
                                let lz = ((idx >> 4) & 15) as i32;
                                let ly = (idx >> 8) as i32;
                                found.push(((wx0 + lx, sy * 16 + ly, wz0 + lz), t));
                            }
                        }
                    }
                }
            }
            if found.is_empty() && !had_sec {
                continue;
            }
            let mut new_sec = PoiSection::default();
            let old_sec = self.sections.get(&key);
            for (pos, poi_type) in found {
                let rel = section_rel_key(pos);
                let rec = match old_sec.and_then(|s| s.records.get(&rel)) {
                    Some(existing) if existing.poi_type == poi_type => existing.clone(),
                    _ => PoiRecord::new(pos, poi_type),
                };
                new_sec.records.insert(rel, rec);
            }
            if old_sec != Some(&new_sec) {
                self.sections.insert(key, new_sec);
                self.dirty_chunks.insert(cpos);
            }
        }
    }

    pub fn get_type(&mut self, pos: (i32, i32, i32)) -> Option<PoiType> {
        let cpos = ChunkPos::new(pos.0 >> 4, pos.2 >> 4);
        self.ensure_chunk_loaded(cpos);
        self.sections.get(&(cpos.x, pos.1 >> 4, cpos.z))?.get(pos).map(|r| r.poi_type)
    }

    pub fn exists_at_position(&mut self, poi_type: PoiType, pos: (i32, i32, i32)) -> bool {
        self.get_type(pos) == Some(poi_type)
    }

    pub fn acquire_ticket(&mut self, pos: (i32, i32, i32)) -> bool {
        let cpos = ChunkPos::new(pos.0 >> 4, pos.2 >> 4);
        self.ensure_chunk_loaded(cpos);
        if let Some(rec) = self.sections.get_mut(&(cpos.x, pos.1 >> 4, cpos.z)).and_then(|s| s.get_mut(pos)) {
            if rec.acquire_ticket() {
                self.dirty_chunks.insert(cpos);
                return true;
            }
        }
        false
    }

    pub fn release(&mut self, pos: (i32, i32, i32)) -> bool {
        let cpos = ChunkPos::new(pos.0 >> 4, pos.2 >> 4);
        self.ensure_chunk_loaded(cpos);
        if let Some(rec) = self.sections.get_mut(&(cpos.x, pos.1 >> 4, cpos.z)).and_then(|s| s.get_mut(pos)) {
            if rec.release_ticket() {
                self.dirty_chunks.insert(cpos);
                return true;
            }
        }
        false
    }

    /// Returns all matching POI records within Chebyshev horizontal radius `radius` around `center`
    /// (`PoiManager.getInSquare`), lazily loading any unloaded `.mca` chunks in that square.
    pub fn in_square(
        &mut self,
        pred: impl Fn(PoiType) -> bool,
        center: (i32, i32, i32),
        radius: i32,
        occ: PoiOccupancy,
    ) -> Vec<PoiRecord> {
        let min_cx = (center.0 - radius) >> 4;
        let max_cx = (center.0 + radius) >> 4;
        let min_cz = (center.2 - radius) >> 4;
        let max_cz = (center.2 + radius) >> 4;
        let min_sy = self.min_sec_y();
        let max_sy = self.max_sec_y();
        let mut out = Vec::new();
        for cz in min_cz..=max_cz {
            for cx in min_cx..=max_cx {
                let cpos = ChunkPos::new(cx, cz);
                self.ensure_chunk_loaded(cpos);
                for sy in min_sy..=max_sy {
                    let Some(sec) = self.sections.get(&(cx, sy, cz)) else { continue };
                    for rec in sec.iter() {
                        if pred(rec.poi_type)
                            && occ.matches(rec)
                            && (rec.pos.0 - center.0).abs() <= radius
                            && (rec.pos.2 - center.2).abs() <= radius
                        {
                            out.push(rec.clone());
                        }
                    }
                }
            }
        }
        out
    }

    /// Returns all matching POI records within Euclidean distance `<= radius` (`PoiManager.getInRange`).
    pub fn in_range(
        &mut self,
        pred: impl Fn(PoiType) -> bool,
        center: (i32, i32, i32),
        radius: i32,
        occ: PoiOccupancy,
    ) -> Vec<PoiRecord> {
        let r2 = i64::from(radius) * i64::from(radius);
        self.in_square(pred, center, radius, occ)
            .into_iter()
            .filter(|rec| dist_sq(rec.pos, center) <= r2)
            .collect()
    }

    /// Finds the closest matching POI within horizontal square `radius`, breaking ties by lowest Y
    /// (`PortalForcer.findClosestPortalPosition` / `PoiManager.findClosest`).
    pub fn find_closest_in_square(
        &mut self,
        pred: impl Fn(PoiType) -> bool,
        center: (i32, i32, i32),
        radius: i32,
        occ: PoiOccupancy,
    ) -> Option<PoiRecord> {
        self.in_square(pred, center, radius, occ)
            .into_iter()
            .min_by_key(|rec| (dist_sq(rec.pos, center), rec.pos.1, rec.pos.0, rec.pos.2))
    }

    /// Returns Nether Portal POI positions within `radius` inside `border_bounds` and `<= max_y`,
    /// sorted by Vanilla `PortalForcer.findClosestPortalPosition` priority `(dist_sq, y, x, z)`.
    pub fn sorted_nether_portal_candidates(
        &mut self,
        origin: (i32, i32, i32),
        radius: i32,
        border_bounds: (f64, f64, f64, f64),
        max_y: i32,
    ) -> Vec<(i32, i32, i32)> {
        let mut records = self.in_square(|t| t == PoiType::NetherPortal, origin, radius, PoiOccupancy::Any);
        records.retain(|r| {
            let (x, y, z) = r.pos;
            y <= max_y
                && (x as f64) >= border_bounds.0
                && (x as f64) < border_bounds.1
                && (z as f64) >= border_bounds.2
                && (z as f64) < border_bounds.3
        });
        records.sort_by_key(|r| (dist_sq(r.pos, origin), r.pos.1, r.pos.0, r.pos.2));
        records.into_iter().map(|r| r.pos).collect()
    }

    /// Snapshots all dirty POI chunks in memory without performing any disk I/O.
    /// Returns `None` if there are no dirty chunks or no backing store.
    pub fn take_dirty_snapshot(&mut self) -> Option<PoiSaveBatch> {
        let Some(store) = &self.store else {
            self.dirty_chunks.clear();
            return None;
        };
        if self.dirty_chunks.is_empty() {
            return None;
        }
        let min_sy = self.min_sec_y();
        let max_sy = self.max_sec_y();
        let dirty: Vec<ChunkPos> = self.dirty_chunks.drain().collect();
        let mut chunks = Vec::with_capacity(dirty.len());
        for cpos in dirty {
            let mut sec_entries = Vec::new();
            for sy in min_sy..=max_sy {
                if let Some(sec) = self.sections.get(&(cpos.x, sy, cpos.z)) {
                    if !sec.is_empty() || sec.is_valid {
                        sec_entries.push((sy.to_string(), sec.to_nbt()));
                    }
                }
            }
            let root = Tag::compound()
                .with("Sections", Tag::Compound(sec_entries))
                .with("DataVersion", Tag::Int(DATA_VERSION));
            chunks.push((cpos, root));
        }
        Some(PoiSaveBatch { store: Arc::clone(store), chunks })
    }

    /// Writes all dirty POI chunks synchronously to `dimensions/minecraft/<dim>/poi/r.<rx>.<rz>.mca`.
    pub fn flush_all(&mut self) -> std::io::Result<usize> {
        match self.take_dirty_snapshot() {
            Some(batch) => batch.write_all(),
            None => Ok(0),
        }
    }
}

#[inline]
fn dist_sq(a: (i32, i32, i32), b: (i32, i32, i32)) -> i64 {
    let dx = i64::from(a.0 - b.0);
    let dy = i64::from(a.1 - b.1);
    let dz = i64::from(a.2 - b.2);
    dx * dx + dy * dy + dz * dz
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("rine-poi-{tag}-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn poi_types_lut_and_mca_roundtrip_and_queries() {
        rine_data::init();
        let blocks = &rine_data::get().blocks;

        // Verify key PoiTypes block-state mappings.
        let bed_head = blocks.parse_state("minecraft:red_bed[part=head]").unwrap();
        let bed_foot = blocks.parse_state("minecraft:red_bed[part=foot]").unwrap();
        assert_eq!(PoiType::for_state(bed_head), Some(PoiType::Home));
        assert_eq!(PoiType::for_state(bed_foot), None);
        assert_eq!(PoiType::for_state(blocks.default_state("minecraft:beehive")), Some(PoiType::Beehive));
        assert_eq!(PoiType::for_state(blocks.default_state("minecraft:nether_portal")), Some(PoiType::NetherPortal));
        assert_eq!(PoiType::for_state(blocks.default_state("minecraft:lightning_rod")), Some(PoiType::LightningRod));
        assert_eq!(PoiType::for_state(blocks.default_state("minecraft:oxidized_lightning_rod")), Some(PoiType::LightningRod));
        assert_eq!(PoiType::for_state(blocks.default_state("minecraft:bell")), Some(PoiType::Meeting));
        assert_eq!(PoiType::Meeting.max_tickets(), 32);
        assert_eq!(PoiType::Home.max_tickets(), 1);
        assert_eq!(PoiType::NetherPortal.max_tickets(), 0);

        // Write POIs across chunks, flush to dimensions/minecraft/overworld/poi/r.0.0.mca, reopen fresh.
        let dir = temp_dir("mca");
        let wdir = dir.to_string_lossy().to_string();
        {
            let mut mgr = PoiManager::open(&wdir, DimensionId::Overworld);
            let mut chunk = Chunk::new(ChunkPos::new(0, 0));
            chunk.set(4, 64, 5, bed_head);
            chunk.set(6, 65, 7, blocks.default_state("minecraft:beehive"));
            chunk.set(10, 70, 10, blocks.default_state("minecraft:nether_portal"));
            mgr.check_consistency_with_blocks(&chunk);

            // Ticket acquire / occupancy check on Home bed.
            assert!(mgr.acquire_ticket((4, 64, 5)));
            assert!(!mgr.acquire_ticket((4, 64, 5)), "Home has max_tickets=1");

            // Add a second portal in another chunk (3, 0).
            assert!(mgr.add((50, 68, 8), PoiType::NetherPortal));
            let flushed = mgr.flush_all().expect("flush poi");
            assert_eq!(flushed, 2);
        }

        assert!(
            dir.join("dimensions/minecraft/overworld/poi/r.0.0.mca").is_file(),
            "expected dimensions/minecraft/overworld/poi/r.0.0.mca on disk"
        );

        // Fresh PoiManager lazily loads unloaded chunks from r.0.0.mca on query!
        let mut mgr2 = PoiManager::open(&wdir, DimensionId::Overworld);
        assert_eq!(mgr2.get_type((4, 64, 5)), Some(PoiType::Home));
        assert_eq!(mgr2.get_type((6, 65, 7)), Some(PoiType::Beehive));
        assert!(mgr2.exists_at_position(PoiType::NetherPortal, (10, 70, 10)));
        assert!(mgr2.exists_at_position(PoiType::NetherPortal, (50, 68, 8)));

        // Occupied bed must not match HasSpace, must match IsOccupied.
        assert!(mgr2.in_range(|t| t == PoiType::Home, (4, 64, 5), 16, PoiOccupancy::HasSpace).is_empty());
        assert_eq!(mgr2.in_range(|t| t == PoiType::Home, (4, 64, 5), 16, PoiOccupancy::IsOccupied).len(), 1);
        assert!(mgr2.release((4, 64, 5)));
        assert_eq!(mgr2.in_range(|t| t == PoiType::Home, (4, 64, 5), 16, PoiOccupancy::HasSpace).len(), 1);

        // Closest NetherPortal query across chunks (like PortalForcer radius=128).
        let closest = mgr2
            .find_closest_in_square(|t| t == PoiType::NetherPortal, (45, 70, 8), 128, PoiOccupancy::Any)
            .expect("closest portal");
        assert_eq!(closest.pos, (50, 68, 8));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_bounds_poi_above_vanilla_height() {
        let dir = temp_dir("custom-bounds");
        let wdir = dir.to_string_lossy().to_string();
        {
            let mut mgr = PoiManager::open_subpath_with_bounds(&wdir, "dimensions/custom/sky", -64, 768);
            assert!(mgr.add((4, 500, 6), PoiType::NetherPortal));
            assert_eq!(mgr.get_type((4, 500, 6)), Some(PoiType::NetherPortal));
            let found = mgr.in_range(|t| t == PoiType::NetherPortal, (4, 500, 6), 16, PoiOccupancy::Any);
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].pos, (4, 500, 6));
            assert_eq!(mgr.flush_all().expect("flush custom poi"), 1);
        }
        let mut mgr2 = PoiManager::open_subpath_with_bounds(&wdir, "dimensions/custom/sky", -64, 768);
        assert_eq!(mgr2.get_type((4, 500, 6)), Some(PoiType::NetherPortal));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
