//! Vanilla 26.3 Villager Schedules (`Timelines.VILLAGER_ACTIVITY` / `BABY_VILLAGER_ACTIVITY`)
//! and `PoiManager` (`net.minecraft.world.entity.ai.village.poi.PoiManager`).
//!
//! Features:
//! - Exact Vanilla 26.3 day-time activity schedules (Adult Villager, Baby Villager, Simple)
//! - Precomputed O(1) `poi_type_of_block(state_id)` table covering beds, all 13 job sites,
//!   bell (`Meeting`), beehives/nests, nether portals, lodestones, and lightning rods
//! - Spatial section-indexed `PoiManager` supporting 48-block radius search, occupancy ticket
//!   claiming/releasing, and exact 0..=6 `sections_to_village` distance computation

use super::Activity;
use ahash::AHashMap;
use rine_protocol::BlockPos;
use rine_world::{Chunk, DimensionId};
use std::collections::VecDeque;
use std::sync::OnceLock;

/// Schedule kinds matching Vanilla 26.3 `Timelines` / `Schedule`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BrainSchedule {
    #[default]
    None,
    /// `Timelines.VILLAGER_ACTIVITY` (10: Idle, 2000: Work, 9000: Meet, 11000: Idle, 12000: Rest).
    VillagerAdult,
    /// `Timelines.BABY_VILLAGER_ACTIVITY` (10: Idle, 3000: Play, 6000: Idle, 10000: Play, 12000: Rest).
    VillagerBaby,
    /// `Schedule.SIMPLE` (5000: Work, 11000: Rest).
    Simple,
}

impl BrainSchedule {
    /// Evaluates the scheduled `Activity` for `day_time` (`day_time.rem_euclid(24000)`).
    #[inline]
    pub fn activity_at(self, day_time: i64) -> Option<Activity> {
        let t = day_time.rem_euclid(24_000) as u32;
        match self {
            Self::None => None,
            Self::VillagerAdult => {
                use rine_world::systems::timeline::{AttributeValue, EnvironmentAttribute, EnvironmentAttributeSystem, ScheduleActivity};
                match EnvironmentAttributeSystem::sample_at(rine_world::DimensionId::Overworld, day_time, 0.0, 0.0, EnvironmentAttribute::VillagerActivity) {
                    AttributeValue::Activity(ScheduleActivity::Work) => Some(Activity::Work),
                    AttributeValue::Activity(ScheduleActivity::Meet) => Some(Activity::Meet),
                    AttributeValue::Activity(ScheduleActivity::Rest) => Some(Activity::Rest),
                    AttributeValue::Activity(ScheduleActivity::Play) => Some(Activity::Play),
                    _ => Some(Activity::Idle),
                }
            }
            Self::VillagerBaby => {
                use rine_world::systems::timeline::{AttributeValue, EnvironmentAttribute, EnvironmentAttributeSystem, ScheduleActivity};
                match EnvironmentAttributeSystem::sample_at(rine_world::DimensionId::Overworld, day_time, 0.0, 0.0, EnvironmentAttribute::BabyVillagerActivity) {
                    AttributeValue::Activity(ScheduleActivity::Work) => Some(Activity::Work),
                    AttributeValue::Activity(ScheduleActivity::Meet) => Some(Activity::Meet),
                    AttributeValue::Activity(ScheduleActivity::Rest) => Some(Activity::Rest),
                    AttributeValue::Activity(ScheduleActivity::Play) => Some(Activity::Play),
                    _ => Some(Activity::Idle),
                }
            }
            Self::Simple => Some(if (5000..11_000).contains(&t) {
                Activity::Work
            } else {
                Activity::Rest
            }),
        }
    }
}

/// Vanilla 26.3 `PoiTypes` registry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
}

impl PoiType {
    /// Vanilla `PoiType.maxTickets`.
    #[inline]
    pub const fn max_tickets(self) -> u8 {
        match self {
            Self::Meeting => 32,
            _ => 1,
        }
    }

    /// True if this POI belongs to `#minecraft:village` (beds, bell, all 13 job sites).
    #[inline]
    pub const fn is_village(self) -> bool {
        (self as u8) <= (Self::Meeting as u8)
    }

    /// True if this POI belongs to `#minecraft:acquirable_job_site`.
    #[inline]
    pub const fn is_job_site(self) -> bool {
        (self as u8) <= (Self::Weaponsmith as u8)
    }

    /// Maps a job-site POI to its vanilla villager profession index (`1..=13`).
    #[inline]
    pub const fn villager_profession_id(self) -> Option<u8> {
        match self {
            Self::Armorer => Some(1),
            Self::Butcher => Some(2),
            Self::Cartographer => Some(3),
            Self::Cleric => Some(4),
            Self::Farmer => Some(5),
            Self::Fisherman => Some(6),
            Self::Fletcher => Some(7),
            Self::Leatherworker => Some(8),
            Self::Librarian => Some(9),
            Self::Mason => Some(10),
            Self::Shepherd => Some(12),
            Self::Toolsmith => Some(13),
            Self::Weaponsmith => Some(14),
            _ => None,
        }
    }
}

/// Vanilla `PoiManager.Occupancy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Occupancy {
    HasSpace,
    IsOccupied,
    Any,
}

/// A single POI record stored in `PoiManager`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoiRecord {
    pub pos: BlockPos,
    pub kind: PoiType,
    pub free_tickets: u8,
    pub max_tickets: u8,
}

impl PoiRecord {
    #[inline]
    fn matches_occupancy(&self, occ: Occupancy) -> bool {
        match occ {
            Occupancy::HasSpace => self.free_tickets > 0,
            Occupancy::IsOccupied => self.free_tickets < self.max_tickets,
            Occupancy::Any => true,
        }
    }
}

struct PoiBlockLut {
    /// Indexed by block state id: `0xFF` = none, otherwise `PoiType as u8`.
    by_state: Vec<u8>,
}

static POI_LUT: OnceLock<PoiBlockLut> = OnceLock::new();

fn poi_lut() -> &'static PoiBlockLut {
    POI_LUT.get_or_init(|| {
        let blocks = &rine_data::get().blocks;
        let mut by_state = vec![0xFFu8; blocks.states.len()];
        for (sid, st) in blocks.states.iter().enumerate() {
            let name = blocks.blocks[st.block as usize].name.as_str();
            let kind = match name {
                "blast_furnace" => Some(PoiType::Armorer),
                "smoker" => Some(PoiType::Butcher),
                "cartography_table" => Some(PoiType::Cartographer),
                "brewing_stand" => Some(PoiType::Cleric),
                "composter" => Some(PoiType::Farmer),
                "barrel" => Some(PoiType::Fisherman),
                "fletching_table" => Some(PoiType::Fletcher),
                "cauldron" | "water_cauldron" | "lava_cauldron" | "powder_snow_cauldron" => {
                    Some(PoiType::Leatherworker)
                }
                "lectern" => Some(PoiType::Librarian),
                "stonecutter" => Some(PoiType::Mason),
                "loom" => Some(PoiType::Shepherd),
                "smithing_table" => Some(PoiType::Toolsmith),
                "grindstone" => Some(PoiType::Weaponsmith),
                "bell" => Some(PoiType::Meeting),
                "beehive" => Some(PoiType::Beehive),
                "bee_nest" => Some(PoiType::BeeNest),
                "nether_portal" => Some(PoiType::NetherPortal),
                "lodestone" => Some(PoiType::Lodestone),
                _ if name.ends_with("_bed") => {
                    // Vanilla `PoiTypes.BEDS`: only head part of bed is a HOME POI!
                    if blocks.get_prop(sid as u16, "part") == Some("head") {
                        Some(PoiType::Home)
                    } else {
                        None
                    }
                }
                _ if name.contains("lightning_rod") => Some(PoiType::LightningRod),
                _ => None,
            };
            if let Some(k) = kind {
                by_state[sid] = k as u8;
            }
        }
        PoiBlockLut { by_state }
    })
}

/// O(1) lookup of `PoiType` for a block state ID.
#[inline]
pub fn poi_type_of_state(state_id: u16) -> Option<PoiType> {
    let raw = poi_lut().by_state.get(state_id as usize).copied().unwrap_or(0xFF);
    if raw <= PoiType::LightningRod as u8 {
        // SAFETY: `raw` is bounded by the `#[repr(u8)]` enum discriminant max.
        Some(match raw {
            0 => PoiType::Armorer,
            1 => PoiType::Butcher,
            2 => PoiType::Cartographer,
            3 => PoiType::Cleric,
            4 => PoiType::Farmer,
            5 => PoiType::Fisherman,
            6 => PoiType::Fletcher,
            7 => PoiType::Leatherworker,
            8 => PoiType::Librarian,
            9 => PoiType::Mason,
            10 => PoiType::Shepherd,
            11 => PoiType::Toolsmith,
            12 => PoiType::Weaponsmith,
            13 => PoiType::Home,
            14 => PoiType::Meeting,
            15 => PoiType::Beehive,
            16 => PoiType::BeeNest,
            17 => PoiType::NetherPortal,
            18 => PoiType::Lodestone,
            _ => PoiType::LightningRod,
        })
    } else {
        None
    }
}

#[inline]
fn section_key(dim: DimensionId, pos: BlockPos) -> (DimensionId, i32, i32, i32) {
    (dim, pos.x >> 4, pos.y >> 4, pos.z >> 4)
}

/// Section-indexed Point of Interest manager (`net.minecraft.world.entity.ai.village.poi.PoiManager`).
#[derive(Default)]
pub struct PoiManager {
    sections: AHashMap<(DimensionId, i32, i32, i32), Vec<PoiRecord>>,
}

impl PoiManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds or replaces a POI at `(dim, pos)`.
    pub fn add(&mut self, dim: DimensionId, pos: BlockPos, kind: PoiType) {
        let key = section_key(dim, pos);
        let list = self.sections.entry(key).or_default();
        if let Some(rec) = list.iter_mut().find(|r| r.pos == pos) {
            if rec.kind == kind {
                return;
            }
            rec.kind = kind;
            rec.max_tickets = kind.max_tickets();
            rec.free_tickets = rec.max_tickets;
            return;
        }
        let max_t = kind.max_tickets();
        list.push(PoiRecord {
            pos,
            kind,
            free_tickets: max_t,
            max_tickets: max_t,
        });
    }

    /// Removes any POI at `(dim, pos)`.
    pub fn remove(&mut self, dim: DimensionId, pos: BlockPos) -> bool {
        let key = section_key(dim, pos);
        let Some(list) = self.sections.get_mut(&key) else {
            return false;
        };
        let before = list.len();
        list.retain(|r| r.pos != pos);
        let removed = list.len() != before;
        if list.is_empty() {
            self.sections.remove(&key);
        }
        removed
    }

    /// Synchronizes a single block state change into the POI table.
    #[inline]
    pub fn on_block_changed(&mut self, dim: DimensionId, pos: BlockPos, new_state: u16) {
        match poi_type_of_state(new_state) {
            Some(kind) => self.add(dim, pos, kind),
            None => {
                self.remove(dim, pos);
            }
        }
    }

    /// Scans a loaded chunk and registers all POIs in its non-empty sections.
    pub fn scan_chunk(&mut self, dim: DimensionId, chunk: &Chunk) {
        let bx0 = chunk.pos.x * 16;
        let bz0 = chunk.pos.z * 16;
        let min_y = chunk.min_y();
        let lut = poi_lut();
        for (sy_idx, sec) in chunk.sections.iter().enumerate() {
            if sec.non_air == 0 {
                continue;
            }
            let by0 = min_y + (sy_idx as i32) * 16;
            for ly in 0..16 {
                for lz in 0..16 {
                    for lx in 0..16 {
                        let st = sec.get(rine_world::chunk::idx(lx, ly, lz));
                        if st == 0 {
                            continue;
                        }
                        if lut.by_state.get(st as usize).copied().unwrap_or(0xFF) != 0xFF {
                            if let Some(kind) = poi_type_of_state(st) {
                                self.add(dim, BlockPos::new(bx0 + lx as i32, by0 + ly as i32, bz0 + lz as i32), kind);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Claims one ticket at `(dim, pos)` if matching predicate and free ticket > 0.
    pub fn take<F>(&mut self, dim: DimensionId, pos: BlockPos, mut pred: F) -> bool
    where
        F: FnMut(PoiType) -> bool,
    {
        let key = section_key(dim, pos);
        let Some(list) = self.sections.get_mut(&key) else {
            return false;
        };
        if let Some(rec) = list.iter_mut().find(|r| r.pos == pos && pred(r.kind)) {
            if rec.free_tickets > 0 {
                rec.free_tickets -= 1;
                return true;
            }
        }
        false
    }

    /// Releases one ticket at `(dim, pos)`.
    pub fn release(&mut self, dim: DimensionId, pos: BlockPos) -> bool {
        let key = section_key(dim, pos);
        let Some(list) = self.sections.get_mut(&key) else {
            return false;
        };
        if let Some(rec) = list.iter_mut().find(|r| r.pos == pos) {
            if rec.free_tickets < rec.max_tickets {
                rec.free_tickets += 1;
                return true;
            }
        }
        false
    }

    pub fn get(&self, dim: DimensionId, pos: BlockPos) -> Option<PoiRecord> {
        let key = section_key(dim, pos);
        self.sections.get(&key)?.iter().copied().find(|r| r.pos == pos)
    }

    /// Finds the closest matching POI within Euclidean `radius` blocks (`PoiManager.findClosest`).
    pub fn find_closest<F>(
        &self,
        dim: DimensionId,
        origin: BlockPos,
        radius: i32,
        mut pred: F,
        occ: Occupancy,
    ) -> Option<PoiRecord>
    where
        F: FnMut(PoiType) -> bool,
    {
        let r2 = i64::from(radius) * i64::from(radius);
        let sx0 = (origin.x - radius) >> 4;
        let sx1 = (origin.x + radius) >> 4;
        let sy0 = (origin.y - radius) >> 4;
        let sy1 = (origin.y + radius) >> 4;
        let sz0 = (origin.z - radius) >> 4;
        let sz1 = (origin.z + radius) >> 4;
        let mut best: Option<(i64, PoiRecord)> = None;
        for sx in sx0..=sx1 {
            for sy in sy0..=sy1 {
                for sz in sz0..=sz1 {
                    let Some(list) = self.sections.get(&(dim, sx, sy, sz)) else {
                        continue;
                    };
                    for &rec in list {
                        if !rec.matches_occupancy(occ) || !pred(rec.kind) {
                            continue;
                        }
                        let dx = i64::from(rec.pos.x - origin.x);
                        let dy = i64::from(rec.pos.y - origin.y);
                        let dz = i64::from(rec.pos.z - origin.z);
                        let d2 = dx * dx + dy * dy + dz * dz;
                        if d2 <= r2 && best.is_none_or(|(bd, _)| d2 < bd) {
                            best = Some((d2, rec));
                        }
                    }
                }
            }
        }
        best.map(|(_, r)| r)
    }

    /// Counts matching POIs within Euclidean `radius` blocks (`PoiManager.getCountInRange`).
    pub fn count_in_range<F>(&self, dim: DimensionId, origin: BlockPos, radius: i32, mut pred: F, occ: Occupancy) -> usize
    where
        F: FnMut(PoiType) -> bool,
    {
        let r2 = i64::from(radius) * i64::from(radius);
        let sx0 = (origin.x - radius) >> 4;
        let sx1 = (origin.x + radius) >> 4;
        let sy0 = (origin.y - radius) >> 4;
        let sy1 = (origin.y + radius) >> 4;
        let sz0 = (origin.z - radius) >> 4;
        let sz1 = (origin.z + radius) >> 4;
        let mut count = 0usize;
        for sx in sx0..=sx1 {
            for sy in sy0..=sy1 {
                for sz in sz0..=sz1 {
                    let Some(list) = self.sections.get(&(dim, sx, sy, sz)) else {
                        continue;
                    };
                    for &rec in list {
                        if !rec.matches_occupancy(occ) || !pred(rec.kind) {
                            continue;
                        }
                        let dx = i64::from(rec.pos.x - origin.x);
                        let dy = i64::from(rec.pos.y - origin.y);
                        let dz = i64::from(rec.pos.z - origin.z);
                        if dx * dx + dy * dy + dz * dz <= r2 {
                            count += 1;
                        }
                    }
                }
            }
        }
        count
    }

    /// True if the given 16x16x16 section directly holds at least one occupied village POI.
    #[inline]
    pub fn is_village_section(&self, dim: DimensionId, sx: i32, sy: i32, sz: i32) -> bool {
        self.sections.get(&(dim, sx, sy, sz)).is_some_and(|list| {
            list.iter()
                .any(|r| r.kind.is_village() && r.matches_occupancy(Occupancy::IsOccupied))
        })
    }

    /// Vanilla `PoiManager.sectionsToVillage` (returns `0..=6`, where `<= 1` is `ServerLevel.isVillage`,
    /// `<= 2` is `isCloseToVillage(..., 2)`).
    pub fn sections_to_village(&self, dim: DimensionId, pos: BlockPos) -> i32 {
        let cx = pos.x >> 4;
        let cy = pos.y >> 4;
        let cz = pos.z >> 4;
        if self.is_village_section(dim, cx, cy, cz) {
            return 0;
        }
        let mut best = 6;
        for dx in -5i32..=5 {
            for dy in -5i32..=5 {
                for dz in -5i32..=5 {
                    let dist = dx.abs().max(dy.abs()).max(dz.abs());
                    if dist >= best {
                        continue;
                    }
                    if self.is_village_section(dim, cx + dx, cy + dy, cz + dz) {
                        best = dist;
                    }
                }
            }
        }
        best
    }

    /// Vanilla `ServerLevel.isVillage(BlockPos)`: `sectionsToVillage <= 1`.
    #[inline]
    pub fn is_village(&self, dim: DimensionId, pos: BlockPos) -> bool {
        self.sections_to_village(dim, pos) <= 1
    }

    /// Vanilla `ServerLevel.isCloseToVillage(BlockPos, maxDistance)`.
    #[inline]
    pub fn is_close_to_village(&self, dim: DimensionId, pos: BlockPos, max_sections: i32) -> bool {
        self.sections_to_village(dim, pos) <= max_sections
    }

    /// Finds the nearest village section center within `section_radius` (used by `Raid::move_raid_center`).
    pub fn find_nearest_village_section_center(&self, dim: DimensionId, center: BlockPos, section_radius: i32) -> Option<BlockPos> {
        let sx0 = center.x >> 4;
        let sy0 = center.y >> 4;
        let sz0 = center.z >> 4;
        let mut best: Option<(i64, BlockPos)> = None;
        let mut queue = VecDeque::new();
        queue.push_back((sx0, sy0, sz0));
        for dx in -section_radius..=section_radius {
            for dy in -section_radius..=section_radius {
                for dz in -section_radius..=section_radius {
                    let sx = sx0 + dx;
                    let sy = sy0 + dy;
                    let sz = sz0 + dz;
                    if self.is_village_section(dim, sx, sy, sz) {
                        let p = BlockPos::new(sx * 16 + 8, sy * 16 + 8, sz * 16 + 8);
                        let d2 = i64::from(p.x - center.x).pow(2)
                            + i64::from(p.y - center.y).pow(2)
                            + i64::from(p.z - center.z).pow(2);
                        if best.is_none_or(|(bd, _)| d2 < bd) {
                            best = Some((d2, p));
                        }
                    }
                }
            }
        }
        best.map(|(_, p)| p)
    }
}
