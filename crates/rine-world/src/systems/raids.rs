//! Vanilla 26.3 `Raids` / `Raid` SavedData (`dimensions/minecraft/<dim>/data/minecraft/raids.dat`)
//! and live per-dimension `RaidsStore` manager (`Raids.java`, `Raid.java`).

use crate::dim::DimensionId;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use rine_protocol::nbt::read::read_named_with;
use rine_protocol::nbt::{Accounter, Tag};
use rine_protocol::Reader;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const DATA_VERSION: i32 = 5023;
const MAX_RAIDS_NBT: usize = 4 * 1024 * 1024;
static RAIDS_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Vanilla 26.3 `Raid.RaidStatus` (`net.minecraft.world.entity.raid.Raid`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RaidStatus {
    #[default]
    Ongoing,
    Victory,
    Loss,
    Stopped,
}

impl RaidStatus {
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ongoing => "ongoing",
            Self::Victory => "victory",
            Self::Loss => "loss",
            Self::Stopped => "stopped",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "victory" => Self::Victory,
            "loss" => Self::Loss,
            "stopped" => Self::Stopped,
            _ => Self::Ongoing,
        }
    }
}

/// Vanilla 26.3 `Raid` persisted record (`Raid.MAP_CODEC` inside `Raids.RaidWithId`).
#[derive(Debug, Clone, PartialEq)]
pub struct RaidMeta {
    pub id: i32,
    pub started: bool,
    pub active: bool,
    pub ticks_active: i64,
    pub raid_omen_level: i32,
    pub groups_spawned: i32,
    pub cooldown_ticks: i32,
    pub post_raid_ticks: i32,
    pub total_health: f32,
    pub group_count: i32,
    pub status: RaidStatus,
    pub center: (i32, i32, i32),
    pub heroes_of_the_village: Vec<[i32; 4]>,
}

impl RaidMeta {
    /// Creates a new raid at `center` with Vanilla wave counts (`easy=3, normal=5, hard=7`).
    pub fn new(id: i32, center: (i32, i32, i32), difficulty: u8) -> Self {
        let group_count = match difficulty {
            1 => 3,
            2 => 5,
            3 => 7,
            _ => 0,
        };
        Self {
            id,
            started: false,
            active: true,
            ticks_active: 0,
            raid_omen_level: 0,
            groups_spawned: 0,
            cooldown_ticks: 300,
            post_raid_ticks: 0,
            total_health: 0.0,
            group_count,
            status: RaidStatus::Ongoing,
            center,
            heroes_of_the_village: Vec::new(),
        }
    }

    #[inline]
    pub const fn is_stopped(&self) -> bool {
        matches!(self.status, RaidStatus::Stopped)
    }

    #[inline]
    pub const fn is_over(&self) -> bool {
        matches!(self.status, RaidStatus::Victory | RaidStatus::Loss)
    }

    /// Vanilla `Raid.absorbRaidOmen`: clamps `raid_omen_level` to `1..=5`.
    pub fn absorb_raid_omen(&mut self, level: i32) {
        self.raid_omen_level = (self.raid_omen_level + level).clamp(1, 5);
    }
}

/// Vanilla 26.3 `Raids` SavedData (`dimensions/minecraft/<dim>/data/minecraft/raids.dat`).
#[derive(Debug, Clone, PartialEq)]
pub struct RaidsMeta {
    pub raids: Vec<RaidMeta>,
    pub next_id: i32,
    pub tick: i32,
}

impl Default for RaidsMeta {
    fn default() -> Self {
        Self { raids: Vec::new(), next_id: 1, tick: 0 }
    }
}

/// Live per-dimension `Raids` manager backed by `raids.dat`.
#[derive(Debug, Clone)]
pub struct RaidsStore {
    pub raids: Vec<RaidMeta>,
    pub next_id: i32,
    pub tick: i32,
    pub dirty: bool,
}

impl Default for RaidsStore {
    fn default() -> Self {
        Self { raids: Vec::new(), next_id: 1, tick: 0, dirty: false }
    }
}

impl RaidsStore {
    pub fn apply_meta(&mut self, meta: &RaidsMeta) {
        self.raids = meta.raids.clone();
        self.next_id = meta.next_id.max(1);
        self.tick = meta.tick;
        self.dirty = false;
    }

    pub fn to_meta(&self) -> RaidsMeta {
        RaidsMeta {
            raids: self.raids.clone(),
            next_id: self.next_id,
            tick: self.tick,
        }
    }

    #[inline]
    pub fn should_save(&self) -> bool {
        self.dirty || !self.raids.is_empty()
    }

    /// Finds the closest active raid within `max_dist_sqr` (`Raids.getNearbyRaid`).
    pub fn get_nearby(&self, pos: (i32, i32, i32), max_dist_sqr: i64) -> Option<&RaidMeta> {
        let mut best: Option<(i64, &RaidMeta)> = None;
        for r in &self.raids {
            if !r.active {
                continue;
            }
            let dx = i64::from(r.center.0 - pos.0);
            let dy = i64::from(r.center.1 - pos.1);
            let dz = i64::from(r.center.2 - pos.2);
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 < max_dist_sqr && best.is_none_or(|(bd, _)| d2 < bd) {
                best = Some((d2, r));
            }
        }
        best.map(|(_, r)| r)
    }

    /// Starts or extends a raid at `center` (`Raids.createOrExtendRaid`), respecting `raids_enabled` gamerule.
    pub fn create_or_extend(&mut self, center: (i32, i32, i32), difficulty: u8, omen_level: i32, raids_enabled: bool) -> Option<i32> {
        if !raids_enabled || difficulty == 0 {
            return None;
        }
        if let Some(existing) = self.raids.iter_mut().find(|r| {
            let dx = i64::from(r.center.0 - center.0);
            let dy = i64::from(r.center.1 - center.1);
            let dz = i64::from(r.center.2 - center.2);
            r.active && dx * dx + dy * dy + dz * dz < 9216
        }) {
            if !existing.started || (!existing.is_over() && existing.raid_omen_level < 5) {
                existing.absorb_raid_omen(omen_level.max(1));
                self.dirty = true;
            }
            return Some(existing.id);
        }
        self.next_id += 1;
        let id = self.next_id;
        let mut raid = RaidMeta::new(id, center, difficulty);
        raid.absorb_raid_omen(omen_level.max(1));
        self.raids.push(raid);
        self.dirty = true;
        Some(id)
    }

    /// Advances active raids by 1 tick (`Raids.tick`). Stops all raids when `raids_enabled == false`.
    pub fn tick(&mut self, raids_enabled: bool) {
        self.tick = self.tick.wrapping_add(1);
        let mut changed = false;
        for r in &mut self.raids {
            if !raids_enabled {
                r.status = RaidStatus::Stopped;
                r.active = false;
                changed = true;
                continue;
            }
            if r.active && !r.is_stopped() {
                r.ticks_active = r.ticks_active.saturating_add(1);
                if r.ticks_active >= 48_000 {
                    r.status = RaidStatus::Stopped;
                    r.active = false;
                    changed = true;
                } else if r.cooldown_ticks > 0 {
                    r.cooldown_ticks -= 1;
                    if r.cooldown_ticks == 0 && !r.started {
                        r.started = true;
                        r.groups_spawned = 1;
                        changed = true;
                    }
                }
            }
        }
        let before = self.raids.len();
        self.raids.retain(|r| !r.is_stopped());
        if self.raids.len() != before || changed || (self.tick % 200 == 0 && !self.raids.is_empty()) {
            self.dirty = true;
        }
    }
}

fn raids_path(root_dir: &Path, dim: DimensionId) -> PathBuf {
    root_dir.join(dim.storage_subpath()).join("data").join("minecraft").join("raids.dat")
}

fn read_nbt_gz(path: &Path) -> Option<Tag> {
    let bytes = fs::read(path).ok()?;
    let raw = if bytes.len() >= 2 && bytes[0] == 0x1F && bytes[1] == 0x8B {
        let mut out = Vec::with_capacity(bytes.len() * 2);
        GzDecoder::new(bytes.as_slice())
            .take(MAX_RAIDS_NBT as u64 + 1)
            .read_to_end(&mut out)
            .ok()?;
        if out.len() > MAX_RAIDS_NBT {
            return None;
        }
        out
    } else {
        if bytes.len() > MAX_RAIDS_NBT {
            return None;
        }
        bytes
    };
    let mut r = Reader::new(&raw);
    let mut acc = Accounter::new(Accounter::UNCOMPRESSED_QUOTA);
    let (_, root) = read_named_with(&mut r, &mut acc).ok()??;
    Some(root)
}

pub(crate) fn load_raids_from_dir(root_dir: &Path, dim: DimensionId) -> Option<RaidsMeta> {
    let path = raids_path(root_dir, dim);
    let root = read_nbt_gz(&path).or_else(|| {
        if dim == DimensionId::Overworld {
            read_nbt_gz(&root_dir.join("data").join("raids.dat"))
        } else {
            None
        }
    })?;
    let d = root.get("data").unwrap_or(&root);
    let get_i = |t: &Tag, k: &str, def: i32| match t.get(k) {
        Some(Tag::Int(v)) => *v,
        Some(Tag::Short(v)) => i32::from(*v),
        Some(Tag::Byte(v)) => i32::from(*v),
        Some(Tag::Long(v)) => *v as i32,
        _ => def,
    };
    let get_l = |t: &Tag, k: &str, def: i64| match t.get(k) {
        Some(Tag::Long(v)) => *v,
        Some(Tag::Int(v)) => i64::from(*v),
        _ => def,
    };
    let get_b = |t: &Tag, k: &str, def: bool| match t.get(k) {
        Some(Tag::Byte(v)) => *v != 0,
        Some(Tag::Int(v)) => *v != 0,
        _ => def,
    };
    let get_f = |t: &Tag, k: &str, def: f32| match t.get(k) {
        Some(Tag::Float(v)) => *v,
        Some(Tag::Double(v)) => *v as f32,
        _ => def,
    };
    let next_id = get_i(d, "next_id", get_i(d, "NextAvailableID", 1));
    let tick = get_i(d, "tick", get_i(d, "Tick", 0));
    let mut raids = Vec::new();
    let list_opt = d.get("raids").or_else(|| d.get("Raids"));
    if let Some(Tag::List(items)) = list_opt {
        for item in items {
            let id = get_i(item, "id", get_i(item, "Id", 1));
            let center = match item.get("center") {
                Some(Tag::IntArray(a)) if a.len() >= 3 => (a[0], a[1], a[2]),
                _ => (get_i(item, "CX", 0), get_i(item, "CY", 0), get_i(item, "CZ", 0)),
            };
            let status = match item.get("status").or_else(|| item.get("Status")) {
                Some(Tag::String(s)) => RaidStatus::from_str(s),
                _ => RaidStatus::Ongoing,
            };
            let heroes = match item.get("heroes_of_the_village").or_else(|| item.get("HeroesOfTheVillage")) {
                Some(Tag::List(hs)) => hs
                    .iter()
                    .filter_map(|h| match h {
                        Tag::IntArray(a) if a.len() >= 4 => Some([a[0], a[1], a[2], a[3]]),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            raids.push(RaidMeta {
                id,
                started: get_b(item, "started", get_b(item, "Started", false)),
                active: get_b(item, "active", get_b(item, "Active", true)),
                ticks_active: get_l(item, "ticks_active", get_l(item, "TicksActive", 0)),
                raid_omen_level: get_i(item, "raid_omen_level", get_i(item, "BadOmenLevel", 0)),
                groups_spawned: get_i(item, "groups_spawned", get_i(item, "GroupsSpawned", 0)),
                cooldown_ticks: get_i(item, "cooldown_ticks", get_i(item, "PreRaidTicks", 300)),
                post_raid_ticks: get_i(item, "post_raid_ticks", get_i(item, "PostRaidTicks", 0)),
                total_health: get_f(item, "total_health", get_f(item, "TotalHealth", 0.0)),
                group_count: get_i(item, "group_count", get_i(item, "NumGroups", 5)),
                status,
                center,
                heroes_of_the_village: heroes,
            });
        }
    }
    Some(RaidsMeta { raids, next_id, tick })
}

pub(crate) fn save_raids_to_dir(root_dir: &Path, dim: DimensionId, meta: &RaidsMeta) -> std::io::Result<()> {
    let path = raids_path(root_dir, dim);
    let list: Vec<Tag> = meta
        .raids
        .iter()
        .map(|r| {
            Tag::compound()
                .with("id", Tag::Int(r.id))
                .with("started", Tag::Byte(r.started as i8))
                .with("active", Tag::Byte(r.active as i8))
                .with("ticks_active", Tag::Long(r.ticks_active))
                .with("raid_omen_level", Tag::Int(r.raid_omen_level))
                .with("groups_spawned", Tag::Int(r.groups_spawned))
                .with("cooldown_ticks", Tag::Int(r.cooldown_ticks))
                .with("post_raid_ticks", Tag::Int(r.post_raid_ticks))
                .with("total_health", Tag::Float(r.total_health))
                .with("group_count", Tag::Int(r.group_count))
                .with("status", Tag::String(r.status.as_str().to_string()))
                .with("center", Tag::IntArray(vec![r.center.0, r.center.1, r.center.2]))
                .with(
                    "heroes_of_the_village",
                    Tag::List(r.heroes_of_the_village.iter().map(|u| Tag::IntArray(u.to_vec())).collect()),
                )
        })
        .collect();
    let data = Tag::compound()
        .with("raids", Tag::List(list))
        .with("next_id", Tag::Int(meta.next_id))
        .with("tick", Tag::Int(meta.tick));
    let root = Tag::compound()
        .with("data", data)
        .with("DataVersion", Tag::Int(DATA_VERSION));
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut raw = Vec::with_capacity(512);
    root.write_named(&mut raw, "");
    let mut enc = GzEncoder::new(Vec::with_capacity(raw.len() / 2 + 32), Compression::fast());
    enc.write_all(&raw)?;
    let compressed = enc.finish()?;
    let seq = RAIDS_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("dat.tmp.{}.{seq}", std::process::id()));
    fs::write(&tmp, &compressed)?;
    if path.exists() {
        let _ = fs::remove_file(&path);
    }
    if let Err(e) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raids_saved_data_roundtrip_and_gamerule_enforcement() {
        let dir = std::env::temp_dir().join(format!("rine-raids-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let mut store = RaidsStore::default();
        assert!(store.create_or_extend((100, 64, -200), 2, 1, false).is_none());
        let rid = store.create_or_extend((100, 64, -200), 2, 2, true).expect("raid created");
        assert_eq!(store.create_or_extend((110, 64, -195), 2, 2, true), Some(rid));
        for _ in 0..300 {
            store.tick(true);
        }
        let meta = store.to_meta();
        assert_eq!(meta.raids.len(), 1);
        assert!(meta.raids[0].started);
        assert_eq!(meta.raids[0].groups_spawned, 1);
        assert_eq!(meta.raids[0].raid_omen_level, 4);

        save_raids_to_dir(&dir, DimensionId::Overworld, &meta).expect("save raids.dat");
        assert!(dir.join("dimensions/minecraft/overworld/data/minecraft/raids.dat").is_file());

        let loaded = load_raids_from_dir(&dir, DimensionId::Overworld).expect("load raids.dat");
        assert_eq!(loaded, meta);

        let mut store2 = RaidsStore::default();
        store2.apply_meta(&loaded);
        store2.tick(false);
        assert!(store2.raids.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
