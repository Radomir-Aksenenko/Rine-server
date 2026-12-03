//! Vanilla 26.3 and classic Java `level.dat` / `data/minecraft/*.dat` world metadata
//! persistence (`PrimaryLevelData`, `LevelStorageSource`, `SavedDataStorage`,
//! `WeatherData`, `ServerClockManager`, `WorldBorder.Settings`, `GameRuleMap`,
//! `CustomBossEvents`, `CommandStorage`, `DirectoryLock`).
//!
//! Reads and writes world seed, spawn coordinates/rotation, day time/clock, game time,
//! gamemode, difficulty, weather, world border, game rules, custom bossbars, command
//! storage, and `session.lock` without panicking or mutating unrelated vanilla fields.

use crate::dim::DimensionId;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use parking_lot::Mutex;
use rine_protocol::nbt::read::read_named_with;
use rine_protocol::nbt::{Accounter, Tag};
use rine_protocol::Reader;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_META_NBT: usize = 16 * 1024 * 1024;

/// `SharedConstants.WORLD_VERSION` for Minecraft 26.3.
pub const DATA_VERSION: i32 = 5023;
/// `WorldData.ANVIL_VERSION_ID`.
pub const ANVIL_VERSION_ID: i32 = 19133;
/// `SharedConstants` version name for 26.3.
pub const VERSION_NAME: &str = "26.3";
/// `SharedConstants.SERIES`.
pub const VERSION_SERIES: &str = "main";

/// `WeatherData` (`data/minecraft/weather.dat`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeatherMeta {
    pub clear_weather_time: i32,
    pub rain_time: i32,
    pub thunder_time: i32,
    pub raining: bool,
    pub thundering: bool,
}

impl Default for WeatherMeta {
    fn default() -> Self {
        Self {
            clear_weather_time: 0,
            rain_time: 100_000,
            thunder_time: 100_000,
            raining: false,
            thundering: false,
        }
    }
}

/// `ClockState` for `minecraft:overworld` (`data/minecraft/world_clocks.dat`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockMeta {
    pub total_ticks: i64,
    pub partial_tick: f32,
    pub rate: f32,
    pub paused: bool,
}

impl Default for ClockMeta {
    fn default() -> Self {
        Self {
            total_ticks: 1000,
            partial_tick: 0.0,
            rate: 1.0,
            paused: false,
        }
    }
}

/// `WorldBorder.Settings` (`dimensions/minecraft/overworld/data/minecraft/world_border.dat`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BorderMeta {
    pub center_x: f64,
    pub center_z: f64,
    pub damage_per_block: f64,
    pub safe_zone: f64,
    pub warning_blocks: i32,
    pub warning_time: i32,
    pub size: f64,
    pub lerp_time: i64,
    pub lerp_target: f64,
}

impl Default for BorderMeta {
    fn default() -> Self {
        Self {
            center_x: 0.0,
            center_z: 0.0,
            damage_per_block: 0.2,
            safe_zone: 5.0,
            warning_blocks: 5,
            warning_time: 15,
            size: 59_999_968.0,
            lerp_time: 0,
            lerp_target: 59_999_968.0,
        }
    }
}

/// `LevelSettings.DifficultySettings` (`level.dat` -> `Data.difficulty_settings`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DifficultyMeta {
    /// 0 = peaceful, 1 = easy, 2 = normal, 3 = hard.
    pub difficulty: u8,
    pub hardcore: bool,
    pub locked: bool,
}

impl Default for DifficultyMeta {
    fn default() -> Self {
        Self { difficulty: 2, hardcore: false, locked: false }
    }
}

/// Extra `PrimaryLevelData` fields in `level.dat` (`ServerBrands`, `WasModded`, `initialized`, `DataPacks`).
#[derive(Debug, Clone, PartialEq)]
pub struct PrimaryLevelExtras {
    pub server_brands: Vec<String>,
    pub was_modded: bool,
    pub initialized: bool,
    pub data_packs: Option<Tag>,
    pub enabled_features: Vec<String>,
    pub removed_features: Vec<String>,
}

impl Default for PrimaryLevelExtras {
    fn default() -> Self {
        Self {
            server_brands: vec!["vanilla".to_string(), "rine".to_string()],
            was_modded: false,
            initialized: true,
            data_packs: Some(default_datapacks_tag()),
            enabled_features: vec!["minecraft:vanilla".to_string()],
            removed_features: Vec::new(),
        }
    }
}

/// Vanilla 26.3 `WorldGenSettings` (`data/minecraft/world_gen_settings.dat`).
#[derive(Debug, Clone, PartialEq)]
pub struct WorldGenSettingsMeta {
    pub seed: i64,
    /// `WorldOptions.generateStructures` (`generate_structures`, fallback legacy `generate_features`).
    pub generate_structures: bool,
    pub bonus_chest: bool,
    pub legacy_custom_options: Option<String>,
    /// `WorldDimensions.dimensions`: dimension key (`minecraft:overworld`, etc.) -> `LevelStem` NBT.
    pub dimensions: BTreeMap<String, Tag>,
}

impl WorldGenSettingsMeta {
    /// Vanilla 26.3 `WorldPresets.NORMAL` settings for Overworld, Nether, and End.
    pub fn default_normal(seed: i64) -> Self {
        Self {
            seed,
            generate_structures: true,
            bonus_chest: false,
            legacy_custom_options: None,
            dimensions: default_vanilla_dimensions(),
        }
    }
}

/// Vanilla 26.3 `EnderDragonFight` (`dimensions/minecraft/the_end/data/minecraft/ender_dragon_fight.dat`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnderDragonFightMeta {
    pub needs_state_scanning: bool,
    pub dragon_killed: bool,
    pub previously_killed: bool,
    pub respawn_stage: Option<String>,
    pub respawn_time: i32,
    pub dragon_uuid: Option<[i32; 4]>,
    pub exit_portal_location: Option<(i32, i32, i32)>,
    pub gateways: Vec<i32>,
    pub respawn_crystals: Vec<[i32; 4]>,
}

impl Default for EnderDragonFightMeta {
    fn default() -> Self {
        Self {
            needs_state_scanning: true,
            dragon_killed: false,
            previously_killed: false,
            respawn_stage: None,
            respawn_time: 0,
            dragon_uuid: None,
            exit_portal_location: None,
            gateways: Vec::new(),
            respawn_crystals: Vec::new(),
        }
    }
}

/// Vanilla 26.3 `TicketStorage` entry (`dimensions/minecraft/<dim>/data/minecraft/chunk_tickets.dat`).
pub use crate::systems::tickets::ChunkTicketMeta;

/// Vanilla 26.3 `RandomSequences` (`data/minecraft/random_sequences.dat`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RandomSequencesMeta {
    pub salt: i32,
    pub include_world_seed: bool,
    pub include_sequence_id: bool,
    /// Sequence ID (`minecraft:blocks/fire`, etc.) -> Xoroshiro128++ `[seed_lo, seed_hi]`.
    pub sequences: BTreeMap<String, [i64; 2]>,
}

impl Default for RandomSequencesMeta {
    fn default() -> Self {
        Self {
            salt: 0,
            include_world_seed: true,
            include_sequence_id: true,
            sequences: BTreeMap::new(),
        }
    }
}

/// Vanilla 26.3 `TimerQueue.Event.Packed` (`data/minecraft/scheduled_events.dat`).
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduledEventMeta {
    pub trigger_time: i64,
    pub id: String,
    pub callback: Tag,
}

/// Vanilla 26.3 `MapBanner` (`MapItemSavedData.banners`).
#[derive(Debug, Clone, PartialEq)]
pub struct MapBannerMeta {
    pub pos: (i32, i32, i32),
    pub color: String,
    pub name: Option<Tag>,
}

/// Vanilla 26.3 `MapFrame` (`MapItemSavedData.frames`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapFrameMeta {
    pub pos: (i32, i32, i32),
    pub rotation: i32,
    pub entity_id: i32,
}

/// Vanilla 26.3 `MapItemSavedData` (`data/minecraft/maps/<id>.dat`).
#[derive(Debug, Clone, PartialEq)]
pub struct MapSavedData {
    pub dimension: String,
    pub x_center: i32,
    pub z_center: i32,
    pub scale: i8,
    pub colors: Vec<u8>,
    pub tracking_position: bool,
    pub unlimited_tracking: bool,
    pub locked: bool,
    pub banners: Vec<MapBannerMeta>,
    pub frames: Vec<MapFrameMeta>,
}

impl Default for MapSavedData {
    fn default() -> Self {
        Self {
            dimension: "minecraft:overworld".to_string(),
            x_center: 0,
            z_center: 0,
            scale: 0,
            colors: vec![0u8; 16384],
            tracking_position: true,
            unlimited_tracking: false,
            locked: false,
            banners: Vec::new(),
            frames: Vec::new(),
        }
    }
}

/// Vanilla 26.3 `WanderingTraderData` (`data/minecraft/wandering_trader.dat`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WanderingTraderMeta {
    pub spawn_delay: i32,
    pub spawn_chance: i32,
    /// Legacy pre-26.3 `WanderingTraderId` (preserved when loaded from older `level.dat`).
    pub wandering_trader_id: Option<[i32; 4]>,
}

impl Default for WanderingTraderMeta {
    fn default() -> Self {
        Self {
            spawn_delay: 24000,
            spawn_chance: 25,
            wandering_trader_id: None,
        }
    }
}

/// Bundle of extended Vanilla 26.3 SavedData files kept separate from `LevelMeta`
/// to preserve full struct-literal backwards compatibility on `LevelMeta`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorldSavedData {
    pub primary_extras: Option<PrimaryLevelExtras>,
    pub world_gen_settings: Option<WorldGenSettingsMeta>,
    pub borders: BTreeMap<DimensionId, BorderMeta>,
    pub dragon_fight: Option<EnderDragonFightMeta>,
    pub chunk_tickets: BTreeMap<DimensionId, Vec<ChunkTicketMeta>>,
    pub random_sequences: Option<RandomSequencesMeta>,
    pub scheduled_events: Option<Vec<ScheduledEventMeta>>,
    pub stopwatches: Option<BTreeMap<String, i64>>,
    pub last_map_id: Option<i32>,
    pub wandering_trader: Option<WanderingTraderMeta>,
    pub raids: BTreeMap<DimensionId, crate::raids::RaidsMeta>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LevelMeta {
    pub seed: Option<i64>,
    pub spawn: Option<(i32, i32, i32)>,
    pub spawn_dimension: Option<String>,
    pub spawn_yaw: f32,
    pub spawn_pitch: f32,
    pub day_time: Option<i64>,
    pub game_time: Option<i64>,
    pub gamemode: Option<u8>,
    pub level_name: Option<String>,
    pub allow_commands: Option<bool>,
    pub difficulty: Option<DifficultyMeta>,
    pub weather: Option<WeatherMeta>,
    pub clock: Option<ClockMeta>,
    pub border: Option<BorderMeta>,
    pub boss_events: Option<Tag>,
    pub game_rules: Option<Tag>,
    pub command_storage: Vec<(String, Tag)>,
    pub version_history: Vec<i32>,
}

/// Exclusive `session.lock` guard (`DirectoryLock.java`).
pub struct SessionLock {
    _file: File,
}

impl SessionLock {
    /// Creates `<world_dir>/session.lock`, writes UTF-8 snowman (`U+2603`), syncs,
    /// and acquires an exclusive OS file lock.
    pub fn acquire(world_dir: &Path) -> std::io::Result<Self> {
        fs::create_dir_all(world_dir)?;
        let lock_path = world_dir.join("session.lock");
        let mut file = OpenOptions::new().create(true).write(true).open(&lock_path)?;
        file.write_all("\u{2603}".as_bytes())?;
        file.sync_all()?;
        file.try_lock().map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                format!("{}: already locked (possibly by other Minecraft instance?)", lock_path.display()),
            )
        })?;
        Ok(Self { _file: file })
    }
}

static SAVE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) fn save_lock() -> &'static Mutex<()> {
    SAVE_LOCK.get_or_init(|| Mutex::new(()))
}

/// Waits for any background `LevelMeta::save_async` writes to finish.
pub fn flush_saves() {
    while IN_FLIGHT.load(Ordering::Acquire) > 0 {
        std::thread::sleep(Duration::from_millis(2));
    }
}

impl LevelMeta {
    /// Loads world metadata from vanilla 26.3 `level.dat` (falling back to `level.dat_old`)
    /// and `data/minecraft/*.dat` / `dimensions/minecraft/overworld/data/minecraft/world_border.dat`
    /// / `data/*/command_storage.dat`, with classic pre-26.3 `level.dat` fallbacks.
    pub fn load(world_dir: &str) -> Option<Self> {
        let root_dir = Path::new(world_dir);
        let level_path = root_dir.join("level.dat");
        let level_old_path = root_dir.join("level.dat_old");
        let data_mc = root_dir.join("data").join("minecraft");
        let wgs_path = data_mc.join("world_gen_settings.dat");
        let clocks_path = data_mc.join("world_clocks.dat");
        let weather_path = data_mc.join("weather.dat");
        let rules_path = data_mc.join("game_rules.dat");
        let boss_path = data_mc.join("custom_boss_events.dat");
        let border_path = root_dir
            .join("dimensions")
            .join("minecraft")
            .join("overworld")
            .join("data")
            .join("minecraft")
            .join("world_border.dat");

        let mut meta = Self::default();
        let mut any = false;

        // LevelStorageSource: try level.dat, then level.dat_old fallback.
        if let Some(level_root) = read_nbt_file(&level_path).or_else(|| read_nbt_file(&level_old_path)) {
            any = true;
            let data = level_root.get("Data").unwrap_or(&level_root);
            if let Some(t) = long_field(data, "Time") {
                meta.game_time = Some(t);
            }
            if let Some(dt) = long_field(data, "DayTime") {
                meta.day_time = Some(dt);
            }
            if let Some(gm) = int_field(data, "GameType") {
                if (0..=3).contains(&gm) {
                    meta.gamemode = Some(gm as u8);
                }
            }
            if let Some(Tag::String(name)) = data.get("LevelName") {
                meta.level_name = Some(name.clone());
            }
            if let Some(ac) = bool_field(data, "allowCommands") {
                meta.allow_commands = Some(ac);
            }
            if let Some(Tag::List(vh)) = data.get("version_history") {
                meta.version_history = vh.iter().filter_map(|t| match t {
                    Tag::Int(v) => Some(*v),
                    _ => None,
                }).collect();
            }

            // Vanilla 26.3 `difficulty_settings` (`LevelSettings.DifficultySettings`), with classic fallback.
            if let Some(ds) = data.get("difficulty_settings") {
                let diff = match ds.get("difficulty") {
                    Some(Tag::String(s)) => difficulty_from_name(s).unwrap_or(2),
                    _ => int_field(ds, "difficulty").map_or(2, |v| v.clamp(0, 3) as u8),
                };
                meta.difficulty = Some(DifficultyMeta {
                    difficulty: diff,
                    hardcore: bool_field(ds, "hardcore").unwrap_or(false),
                    locked: bool_field(ds, "locked").unwrap_or(false),
                });
            } else if let Some(d) = int_field(data, "Difficulty") {
                meta.difficulty = Some(DifficultyMeta {
                    difficulty: d.clamp(0, 3) as u8,
                    hardcore: bool_field(data, "hardcore").unwrap_or(false),
                    locked: bool_field(data, "DifficultyLocked").unwrap_or(false),
                });
            }

            // Vanilla 26.3 spawn (`LevelData.RespawnData`: `{ dimension, pos: int[3], yaw, pitch }`).
            if let Some(sp) = data.get("spawn") {
                let dim_str = match sp.get("dimension") {
                    Some(Tag::String(dim)) => Some(dim.as_str()),
                    _ => None,
                };
                if let Some(Tag::IntArray(pos)) = sp.get("pos") {
                    if pos.len() >= 3 {
                        meta.spawn = Some((pos[0], pos[1], pos[2]));
                        meta.spawn_dimension = dim_str.map(ToOwned::to_owned);
                        meta.spawn_yaw = float_field(sp, "yaw").unwrap_or(0.0);
                        meta.spawn_pitch = float_field(sp, "pitch").unwrap_or(0.0);
                    }
                }
            } else if let (Some(sx), Some(sy), Some(sz)) = (int_field(data, "SpawnX"), int_field(data, "SpawnY"), int_field(data, "SpawnZ")) {
                meta.spawn = Some((sx, sy, sz));
                meta.spawn_yaw = float_field(data, "SpawnAngle").unwrap_or(0.0);
            }

            if let Some(seed) = data
                .get("WorldGenSettings")
                .and_then(|w| long_field(w, "seed"))
                .or_else(|| long_field(data, "RandomSeed"))
            {
                meta.seed = Some(seed);
            }

            // Classic pre-26.3 fallbacks inside level.dat.
            if data.get("raining").is_some() || data.get("rainTime").is_some() {
                meta.weather = Some(WeatherMeta {
                    clear_weather_time: int_field(data, "clearWeatherTime").unwrap_or(0),
                    rain_time: int_field(data, "rainTime").unwrap_or(100_000),
                    thunder_time: int_field(data, "thunderTime").unwrap_or(100_000),
                    raining: bool_field(data, "raining").unwrap_or(false),
                    thundering: bool_field(data, "thundering").unwrap_or(false),
                });
            }
            if data.get("BorderSize").is_some() || data.get("BorderCenterX").is_some() {
                let size = double_field(data, "BorderSize").unwrap_or(59_999_968.0);
                meta.border = Some(BorderMeta {
                    center_x: double_field(data, "BorderCenterX").unwrap_or(0.0),
                    center_z: double_field(data, "BorderCenterZ").unwrap_or(0.0),
                    damage_per_block: double_field(data, "BorderDamagePerBlock").unwrap_or(0.2),
                    safe_zone: double_field(data, "BorderSafeZone").unwrap_or(5.0),
                    warning_blocks: int_field(data, "BorderWarningBlocks").unwrap_or(5),
                    warning_time: int_field(data, "BorderWarningTime").unwrap_or(15),
                    size,
                    lerp_time: long_field(data, "BorderSizeLerpTime").unwrap_or(0),
                    lerp_target: double_field(data, "BorderSizeLerpTarget").unwrap_or(size),
                });
            }
            if let Some(gr) = data.get("GameRules") {
                meta.game_rules = Some(gr.clone());
            }
            if let Some(be) = data.get("CustomBossEvents") {
                meta.boss_events = Some(be.clone());
            }
        }

        // Vanilla 26.3 split saved data: `data/minecraft/world_gen_settings.dat` -> `data.seed`.
        if let Some(wgs_root) = read_nbt_file(&wgs_path) {
            any = true;
            if let Some(seed) = wgs_root.get("data").and_then(|d| long_field(d, "seed")).or_else(|| long_field(&wgs_root, "seed")) {
                meta.seed = Some(seed);
            }
        }

        // Vanilla 26.3 split saved data: `data/minecraft/world_clocks.dat` -> `data."minecraft:overworld"`.
        if let Some(clocks_root) = read_nbt_file(&clocks_path) {
            any = true;
            let data = clocks_root.get("data").unwrap_or(&clocks_root);
            if let Some(ov) = data.get("minecraft:overworld").or_else(|| data.get("overworld")) {
                if let Some(ticks) = long_field(ov, "total_ticks") {
                    meta.day_time = Some(ticks);
                    meta.clock = Some(ClockMeta {
                        total_ticks: ticks,
                        partial_tick: float_field(ov, "partial_tick").unwrap_or(0.0),
                        rate: float_field(ov, "rate").unwrap_or(1.0).max(0.0),
                        paused: bool_field(ov, "paused").unwrap_or(false),
                    });
                }
            }
        }

        // Vanilla 26.3 split saved data: `data/minecraft/weather.dat`.
        if let Some(weather_root) = read_nbt_file(&weather_path) {
            any = true;
            let d = weather_root.get("data").unwrap_or(&weather_root);
            meta.weather = Some(WeatherMeta {
                clear_weather_time: int_field(d, "clear_weather_time").unwrap_or(0),
                rain_time: int_field(d, "rain_time").unwrap_or(100_000),
                thunder_time: int_field(d, "thunder_time").unwrap_or(100_000),
                raining: bool_field(d, "raining").unwrap_or(false),
                thundering: bool_field(d, "thundering").unwrap_or(false),
            });
        }

        // Vanilla 26.3 split saved data: `dimensions/minecraft/overworld/data/minecraft/world_border.dat`.
        if let Some(border_root) = read_nbt_file(&border_path) {
            any = true;
            let d = border_root.get("data").unwrap_or(&border_root);
            let size = double_field(d, "size").unwrap_or(59_999_968.0);
            meta.border = Some(BorderMeta {
                center_x: double_field(d, "center_x").unwrap_or(0.0),
                center_z: double_field(d, "center_z").unwrap_or(0.0),
                damage_per_block: double_field(d, "damage_per_block").unwrap_or(0.2),
                safe_zone: double_field(d, "safe_zone").unwrap_or(5.0),
                warning_blocks: int_field(d, "warning_blocks").unwrap_or(5),
                warning_time: int_field(d, "warning_time").unwrap_or(15),
                size,
                lerp_time: long_field(d, "lerp_time").unwrap_or(0),
                lerp_target: double_field(d, "lerp_target").unwrap_or(size),
            });
        }

        // Vanilla 26.3 split saved data: `data/minecraft/game_rules.dat`.
        if let Some(rules_root) = read_nbt_file(&rules_path) {
            any = true;
            if let Some(d) = rules_root.get("data") {
                meta.game_rules = Some(d.clone());
            }
        }

        // Vanilla 26.3 split saved data: `data/minecraft/custom_boss_events.dat`.
        if let Some(boss_root) = read_nbt_file(&boss_path) {
            any = true;
            if let Some(d) = boss_root.get("data") {
                meta.boss_events = Some(d.clone());
            }
        }

        // Vanilla 26.3 `CommandStorage`: `data/<namespace>/command_storage.dat`.
        let data_dir = root_dir.join("data");
        if let Ok(entries) = fs::read_dir(&data_dir) {
            for entry in entries.flatten() {
                let ns_path = entry.path();
                if !ns_path.is_dir() {
                    continue;
                }
                let Some(ns) = ns_path.file_name().and_then(|s| s.to_str()) else { continue };
                let cs_path = ns_path.join("command_storage.dat");
                if let Some(cs_root) = read_nbt_file(&cs_path) {
                    any = true;
                    if let Some(Tag::Compound(contents)) = cs_root.get("data").and_then(|d| d.get("contents")) {
                        for (path, val) in contents {
                            meta.command_storage.push((format!("{ns}:{path}"), val.clone()));
                        }
                    }
                }
            }
        }

        if any { Some(meta) } else { None }
    }

    /// Saves `level.dat` (with atomic `level.dat_old` rotation) and vanilla 26.3
    /// `SavedDataStorage` files synchronously.
    pub fn save_sync(&self, world_dir: &str) -> std::io::Result<()> {
        let _guard = save_lock().lock();
        self.write_all(Path::new(world_dir))
    }

    /// Dispatches a background save on the rayon pool (zero I/O on the tick thread).
    pub fn save_async(self, world_dir: String) {
        IN_FLIGHT.fetch_add(1, Ordering::AcqRel);
        rayon::spawn(move || {
            let _ = self.save_sync(&world_dir);
            IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
        });
    }

    fn write_all(&self, root_dir: &Path) -> std::io::Result<()> {
        fs::create_dir_all(root_dir)?;

        // 1. PrimaryLevelData -> level.dat (with level.dat_old rotation, LevelStorageSource.saveLevelData).
        // Preserve existing ServerBrands / WasModded / initialized / DataPacks / enabled_features / version_history if present.
        let existing_extras = load_primary_extras_from_dir(root_dir);
        let existing_vh = load_version_history_from_dir(root_dir);
        let level_root = Tag::compound().with("Data", self.build_primary_level_tag(existing_extras.as_ref(), &existing_vh));
        write_nbt_atomic(&root_dir.join("level.dat"), Some(&root_dir.join("level.dat_old")), &level_root)?;

        let data_mc = root_dir.join("data").join("minecraft");

        // 2. WorldGenSettings -> data/minecraft/world_gen_settings.dat (preserve existing dimensions or emit full 26.3 defaults).
        if let Some(seed) = self.seed {
            let wgs_path = data_mc.join("world_gen_settings.dat");
            let existing = read_nbt_file(&wgs_path);
            let existing_data = existing.as_ref().and_then(|r| r.get("data"));
            let has_dims = existing_data
                .and_then(|d| d.get("dimensions"))
                .is_some_and(|t| matches!(t, Tag::Compound(m) if !m.is_empty()));
            let same_seed = existing_data.and_then(|d| long_field(d, "seed")) == Some(seed);
            if !same_seed || !has_dims {
                let mut data = match existing.and_then(|r| match r {
                    Tag::Compound(mut entries) => entries.drain(..).find(|(k, _)| k == "data").map(|(_, v)| v),
                    _ => None,
                }) {
                    Some(Tag::Compound(entries)) => Tag::Compound(entries),
                    _ => Tag::compound()
                        .with("bonus_chest", Tag::Byte(0))
                        .with("generate_structures", Tag::Byte(1)),
                };
                set_compound_field(&mut data, "seed", Tag::Long(seed));
                if data.get("bonus_chest").is_none() {
                    set_compound_field(&mut data, "bonus_chest", Tag::Byte(0));
                }
                if data.get("generate_structures").is_none() {
                    set_compound_field(&mut data, "generate_structures", Tag::Byte(1));
                }
                if !has_dims {
                    let dims = Tag::Compound(default_vanilla_dimensions().into_iter().collect());
                    set_compound_field(&mut data, "dimensions", dims);
                }
                write_saved_data(&wgs_path, data)?;
            }
        }

        // 3. ServerClockManager -> data/minecraft/world_clocks.dat (preserve non-overworld clocks).
        if let Some(clock) = self.clock.or_else(|| {
            self.day_time.map(|total_ticks| ClockMeta { total_ticks, ..ClockMeta::default() })
        }) {
            let clocks_path = data_mc.join("world_clocks.dat");
            let mut clocks = load_world_clocks_from_dir(root_dir).unwrap_or_default();
            clocks.insert("minecraft:overworld".to_string(), clock);
            let mut entries = Vec::with_capacity(clocks.len());
            for (k, c) in clocks {
                entries.push((
                    k,
                    Tag::compound()
                        .with("total_ticks", Tag::Long(c.total_ticks))
                        .with("partial_tick", Tag::Float(c.partial_tick))
                        .with("rate", Tag::Float(c.rate))
                        .with("paused", Tag::Byte(c.paused as i8)),
                ));
            }
            write_saved_data(&clocks_path, Tag::Compound(entries))?;
        }

        // 4. WeatherData -> data/minecraft/weather.dat.
        if let Some(w) = self.weather {
            let data = Tag::compound()
                .with("clear_weather_time", Tag::Int(w.clear_weather_time))
                .with("rain_time", Tag::Int(w.rain_time))
                .with("thunder_time", Tag::Int(w.thunder_time))
                .with("raining", Tag::Byte(w.raining as i8))
                .with("thundering", Tag::Byte(w.thundering as i8));
            write_saved_data(&data_mc.join("weather.dat"), data)?;
        }

        // 5. WorldBorder -> dimensions/minecraft/overworld/data/minecraft/world_border.dat.
        if let Some(b) = self.border {
            let border_path = root_dir
                .join("dimensions")
                .join("minecraft")
                .join("overworld")
                .join("data")
                .join("minecraft")
                .join("world_border.dat");
            let data = Tag::compound()
                .with("center_x", Tag::Double(b.center_x))
                .with("center_z", Tag::Double(b.center_z))
                .with("damage_per_block", Tag::Double(b.damage_per_block))
                .with("safe_zone", Tag::Double(b.safe_zone))
                .with("warning_blocks", Tag::Int(b.warning_blocks))
                .with("warning_time", Tag::Int(b.warning_time))
                .with("size", Tag::Double(b.size))
                .with("lerp_time", Tag::Long(b.lerp_time))
                .with("lerp_target", Tag::Double(b.lerp_target));
            write_saved_data(&border_path, data)?;
        }

        // 6. GameRuleMap -> data/minecraft/game_rules.dat.
        if let Some(gr) = &self.game_rules {
            write_saved_data(&data_mc.join("game_rules.dat"), gr.clone())?;
        }

        // 7. CustomBossEvents -> data/minecraft/custom_boss_events.dat.
        if let Some(boss) = &self.boss_events {
            write_saved_data(&data_mc.join("custom_boss_events.dat"), boss.clone())?;
        }

        // 8. CommandStorage -> data/<namespace>/command_storage.dat.
        if !self.command_storage.is_empty() {
            let mut by_ns: BTreeMap<&str, Vec<(String, Tag)>> = BTreeMap::new();
            for (id, tag) in &self.command_storage {
                let (ns, path) = id.split_once(':').unwrap_or(("minecraft", id.as_str()));
                if is_safe_namespace(ns) {
                    by_ns.entry(ns).or_default().push((path.to_string(), tag.clone()));
                }
            }
            for (ns, contents) in by_ns {
                let data = Tag::compound().with("contents", Tag::Compound(contents));
                let path = root_dir.join("data").join(ns).join("command_storage.dat");
                write_saved_data(&path, data)?;
            }
        }

        Ok(())
    }

    fn build_primary_level_tag(&self, extras: Option<&PrimaryLevelExtras>, existing_vh: &[i32]) -> Tag {
        let mut merged_vh: Vec<i32> = if !self.version_history.is_empty() {
            let mut v = existing_vh.to_vec();
            for &ver in &self.version_history {
                if !v.contains(&ver) {
                    v.push(ver);
                }
            }
            v
        } else {
            existing_vh.to_vec()
        };
        if merged_vh.last().copied() != Some(DATA_VERSION) {
            merged_vh.push(DATA_VERSION);
        }
        let vh: Vec<Tag> = merged_vh.into_iter().map(Tag::Int).collect();

        let (sx, sy, sz) = self.spawn.unwrap_or((0, 64, 0));
        let spawn_dim = self.spawn_dimension.as_deref().unwrap_or("minecraft:overworld");
        let spawn_tag = Tag::compound()
            .with("dimension", Tag::String(spawn_dim.to_string()))
            .with("pos", Tag::IntArray(vec![sx, sy, sz]))
            .with("yaw", Tag::Float(self.spawn_yaw))
            .with("pitch", Tag::Float(self.spawn_pitch));

        let diff = self.difficulty.unwrap_or_default();
        let diff_tag = Tag::compound()
            .with("difficulty", Tag::String(difficulty_name(diff.difficulty).to_string()))
            .with("hardcore", Tag::Byte(diff.hardcore as i8))
            .with("locked", Tag::Byte(diff.locked as i8));

        let version_tag = Tag::compound()
            .with("Name", Tag::String(VERSION_NAME.to_string()))
            .with("Id", Tag::Int(DATA_VERSION))
            .with("Snapshot", Tag::Byte(0))
            .with("Series", Tag::String(VERSION_SERIES.to_string()));

        let server_brands = match extras {
            Some(ex) if !ex.server_brands.is_empty() => ex.server_brands.iter().cloned().map(Tag::String).collect(),
            _ => vec![Tag::String("vanilla".to_string()), Tag::String("rine".to_string())],
        };
        let was_modded = extras.is_some_and(|ex| ex.was_modded);
        let initialized = extras.map_or(true, |ex| ex.initialized);
        let datapacks_tag = extras
            .and_then(|ex| ex.data_packs.clone())
            .unwrap_or_else(default_datapacks_tag);
        let enabled_features = match extras {
            Some(ex) if !ex.enabled_features.is_empty() => ex.enabled_features.iter().cloned().map(Tag::String).collect(),
            _ => vec![Tag::String("minecraft:vanilla".to_string())],
        };

        let last_played = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);

        let mut root = Tag::compound()
            .with("ServerBrands", Tag::List(server_brands))
            .with("WasModded", Tag::Byte(was_modded as i8))
            .with("Version", version_tag)
            .with("version_history", Tag::List(vh))
            .with("DataVersion", Tag::Int(DATA_VERSION))
            .with("GameType", Tag::Int(i32::from(self.gamemode.unwrap_or(0))))
            .with("spawn", spawn_tag)
            .with("Time", Tag::Long(self.game_time.unwrap_or(0)))
            .with("LastPlayed", Tag::Long(last_played))
            .with("LevelName", Tag::String(self.level_name.clone().unwrap_or_else(|| "world".to_string())))
            .with("version", Tag::Int(ANVIL_VERSION_ID))
            .with("allowCommands", Tag::Byte(self.allow_commands.unwrap_or(true) as i8))
            .with("initialized", Tag::Byte(initialized as i8))
            .with("difficulty_settings", diff_tag)
            .with("DataPacks", datapacks_tag)
            .with("enabled_features", Tag::List(enabled_features));

        if let Some(ex) = extras {
            if !ex.removed_features.is_empty() {
                root = root.with(
                    "removed_features",
                    Tag::List(ex.removed_features.iter().cloned().map(Tag::String).collect()),
                );
            }
        }
        root
    }

    /// Reads `PrimaryLevelExtras` (`ServerBrands`, `WasModded`, `initialized`, `DataPacks`,
    /// `enabled_features`, `removed_features`) from `level.dat` (or `level.dat_old`).
    pub fn load_primary_extras(world_dir: &str) -> Option<PrimaryLevelExtras> {
        load_primary_extras_from_dir(Path::new(world_dir))
    }

    /// Updates `PrimaryLevelExtras` fields inside `level.dat`, preserving all other fields.
    pub fn save_primary_extras(world_dir: &str, extras: &PrimaryLevelExtras) -> std::io::Result<()> {
        let _guard = save_lock().lock();
        save_primary_extras_to_dir(Path::new(world_dir), extras)
    }

    /// Loads all clocks from `data/minecraft/world_clocks.dat` (`minecraft:overworld`, `minecraft:the_end`, etc.).
    pub fn load_world_clocks(world_dir: &str) -> Option<BTreeMap<String, ClockMeta>> {
        load_world_clocks_from_dir(Path::new(world_dir))
    }

    /// Saves all clocks into `data/minecraft/world_clocks.dat`.
    pub fn save_world_clocks(world_dir: &str, clocks: &BTreeMap<String, ClockMeta>) -> std::io::Result<()> {
        let _guard = save_lock().lock();
        let path = Path::new(world_dir).join("data").join("minecraft").join("world_clocks.dat");
        let entries: Vec<(String, Tag)> = clocks
            .iter()
            .map(|(k, c)| {
                (
                    k.clone(),
                    Tag::compound()
                        .with("total_ticks", Tag::Long(c.total_ticks))
                        .with("partial_tick", Tag::Float(c.partial_tick))
                        .with("rate", Tag::Float(c.rate))
                        .with("paused", Tag::Byte(c.paused as i8)),
                )
            })
            .collect();
        write_saved_data(&path, Tag::Compound(entries))
    }

    /// Loads `data/minecraft/world_gen_settings.dat` (`WorldGenSettings`).
    pub fn load_world_gen_settings(world_dir: &str) -> Option<WorldGenSettingsMeta> {
        load_world_gen_settings_from_dir(Path::new(world_dir))
    }

    /// Saves `data/minecraft/world_gen_settings.dat` (`WorldGenSettings`).
    pub fn save_world_gen_settings(world_dir: &str, wgs: &WorldGenSettingsMeta) -> std::io::Result<()> {
        let _guard = save_lock().lock();
        save_world_gen_settings_to_dir(Path::new(world_dir), wgs)
    }

    /// Loads per-dimension `dimensions/minecraft/<dim>/data/minecraft/world_border.dat`.
    pub fn load_world_border(world_dir: &str, dim: DimensionId) -> Option<BorderMeta> {
        load_world_border_from_dir(Path::new(world_dir), dim)
    }

    /// Saves per-dimension `dimensions/minecraft/<dim>/data/minecraft/world_border.dat`.
    pub fn save_world_border(world_dir: &str, dim: DimensionId, border: BorderMeta) -> std::io::Result<()> {
        let _guard = save_lock().lock();
        save_world_border_to_dir(Path::new(world_dir), dim, border)
    }

    /// Loads `dimensions/minecraft/the_end/data/minecraft/ender_dragon_fight.dat` (with legacy `level.dat` fallback).
    pub fn load_ender_dragon_fight(world_dir: &str) -> Option<EnderDragonFightMeta> {
        load_ender_dragon_fight_from_dir(Path::new(world_dir))
    }

    /// Saves `dimensions/minecraft/the_end/data/minecraft/ender_dragon_fight.dat`.
    pub fn save_ender_dragon_fight(world_dir: &str, fight: &EnderDragonFightMeta) -> std::io::Result<()> {
        let _guard = save_lock().lock();
        save_ender_dragon_fight_to_dir(Path::new(world_dir), fight)
    }

    /// Loads per-dimension `chunk_tickets.dat` (`TicketStorage`), falling back to legacy `chunks.dat`.
    pub fn load_chunk_tickets(world_dir: &str, dim: DimensionId) -> Option<Vec<ChunkTicketMeta>> {
        load_chunk_tickets_from_dir(Path::new(world_dir), dim)
    }

    /// Saves per-dimension `dimensions/minecraft/<dim>/data/minecraft/chunk_tickets.dat` (`TicketStorage`).
    pub fn save_chunk_tickets(world_dir: &str, dim: DimensionId, tickets: &[ChunkTicketMeta]) -> std::io::Result<()> {
        let _guard = save_lock().lock();
        save_chunk_tickets_to_dir(Path::new(world_dir), dim, tickets)
    }

    /// Loads `data/minecraft/random_sequences.dat` (`RandomSequences`).
    pub fn load_random_sequences(world_dir: &str) -> Option<RandomSequencesMeta> {
        load_random_sequences_from_dir(Path::new(world_dir))
    }

    /// Saves `data/minecraft/random_sequences.dat` (`RandomSequences`).
    pub fn save_random_sequences(world_dir: &str, rs: &RandomSequencesMeta) -> std::io::Result<()> {
        let _guard = save_lock().lock();
        save_random_sequences_to_dir(Path::new(world_dir), rs)
    }

    /// Loads `data/minecraft/scheduled_events.dat` (`TimerQueue`), with legacy `level.dat` fallback.
    pub fn load_scheduled_events(world_dir: &str) -> Option<Vec<ScheduledEventMeta>> {
        load_scheduled_events_from_dir(Path::new(world_dir))
    }

    /// Saves `data/minecraft/scheduled_events.dat` (`TimerQueue`).
    pub fn save_scheduled_events(world_dir: &str, events: &[ScheduledEventMeta]) -> std::io::Result<()> {
        let _guard = save_lock().lock();
        save_scheduled_events_to_dir(Path::new(world_dir), events)
    }

    /// Loads `data/minecraft/maps/last_id.dat` (`MapIndex`), with legacy `idcounts.dat` fallback.
    pub fn load_map_index(world_dir: &str) -> Option<i32> {
        load_map_index_from_dir(Path::new(world_dir))
    }

    /// Saves `data/minecraft/maps/last_id.dat` (`MapIndex`).
    pub fn save_map_index(world_dir: &str, last_map_id: i32) -> std::io::Result<()> {
        let _guard = save_lock().lock();
        save_map_index_to_dir(Path::new(world_dir), last_map_id)
    }

    /// Loads `data/minecraft/maps/<id>.dat` (`MapItemSavedData`), with legacy `map_<id>.dat` fallback.
    pub fn load_map(world_dir: &str, id: i32) -> Option<MapSavedData> {
        load_map_from_dir(Path::new(world_dir), id)
    }

    /// Saves `data/minecraft/maps/<id>.dat` (`MapItemSavedData`).
    pub fn save_map(world_dir: &str, id: i32, map: &MapSavedData) -> std::io::Result<()> {
        let _guard = save_lock().lock();
        save_map_to_dir(Path::new(world_dir), id, map)
    }

    /// Loads `data/minecraft/wandering_trader.dat` (`WanderingTraderData`), with legacy `level.dat` fallback.
    pub fn load_wandering_trader(world_dir: &str) -> Option<WanderingTraderMeta> {
        load_wandering_trader_from_dir(Path::new(world_dir))
    }

    /// Saves `data/minecraft/wandering_trader.dat` (`WanderingTraderData`).
    pub fn save_wandering_trader(world_dir: &str, wt: &WanderingTraderMeta) -> std::io::Result<()> {
        let _guard = save_lock().lock();
        save_wandering_trader_to_dir(Path::new(world_dir), wt)
    }

    /// Loads `data/minecraft/stopwatches.dat` (`Stopwatches`: id -> accumulated elapsed ms).
    pub fn load_stopwatches(world_dir: &str) -> Option<BTreeMap<String, i64>> {
        load_stopwatches_from_dir(Path::new(world_dir))
    }

    /// Saves `data/minecraft/stopwatches.dat` (`Stopwatches`).
    pub fn save_stopwatches(world_dir: &str, watches: &BTreeMap<String, i64>) -> std::io::Result<()> {
        let _guard = save_lock().lock();
        save_stopwatches_to_dir(Path::new(world_dir), watches)
    }

    /// Loads per-dimension `dimensions/minecraft/<dim>/data/minecraft/raids.dat` (`Raids`).
    pub fn load_raids(world_dir: &str, dim: DimensionId) -> Option<crate::raids::RaidsMeta> {
        crate::raids::load_raids_from_dir(Path::new(world_dir), dim)
    }

    /// Saves per-dimension `dimensions/minecraft/<dim>/data/minecraft/raids.dat` (`Raids`).
    pub fn save_raids(world_dir: &str, dim: DimensionId, raids: &crate::raids::RaidsMeta) -> std::io::Result<()> {
        let _guard = save_lock().lock();
        crate::raids::save_raids_to_dir(Path::new(world_dir), dim, raids)
    }
}

impl WorldSavedData {
    /// Loads all extended Vanilla 26.3 SavedData files present in `world_dir`.
    pub fn load(world_dir: &str) -> Self {
        let root = Path::new(world_dir);
        let mut out = Self {
            primary_extras: load_primary_extras_from_dir(root),
            world_gen_settings: load_world_gen_settings_from_dir(root),
            borders: BTreeMap::new(),
            dragon_fight: load_ender_dragon_fight_from_dir(root),
            chunk_tickets: BTreeMap::new(),
            random_sequences: load_random_sequences_from_dir(root),
            scheduled_events: load_scheduled_events_from_dir(root),
            stopwatches: load_stopwatches_from_dir(root),
            last_map_id: load_map_index_from_dir(root),
            wandering_trader: load_wandering_trader_from_dir(root),
            raids: BTreeMap::new(),
        };
        for dim in [DimensionId::Overworld, DimensionId::Nether, DimensionId::End] {
            if let Some(b) = load_world_border_from_dir(root, dim) {
                out.borders.insert(dim, b);
            }
            if let Some(t) = load_chunk_tickets_from_dir(root, dim) {
                out.chunk_tickets.insert(dim, t);
            }
            if let Some(r) = crate::raids::load_raids_from_dir(root, dim) {
                out.raids.insert(dim, r);
            }
        }
        out
    }

    /// Saves all populated fields of `WorldSavedData` synchronously.
    pub fn save_sync(&self, world_dir: &str) -> std::io::Result<()> {
        let _guard = save_lock().lock();
        let root = Path::new(world_dir);
        if let Some(ex) = &self.primary_extras {
            save_primary_extras_to_dir(root, ex)?;
        }
        if let Some(wgs) = &self.world_gen_settings {
            save_world_gen_settings_to_dir(root, wgs)?;
        }
        for (&dim, &b) in &self.borders {
            save_world_border_to_dir(root, dim, b)?;
        }
        if let Some(df) = &self.dragon_fight {
            save_ender_dragon_fight_to_dir(root, df)?;
        }
        for (&dim, tickets) in &self.chunk_tickets {
            save_chunk_tickets_to_dir(root, dim, tickets)?;
        }
        if let Some(rs) = &self.random_sequences {
            save_random_sequences_to_dir(root, rs)?;
        }
        if let Some(ev) = &self.scheduled_events {
            save_scheduled_events_to_dir(root, ev)?;
        }
        if let Some(sw) = &self.stopwatches {
            save_stopwatches_to_dir(root, sw)?;
        }
        if let Some(last_id) = self.last_map_id {
            save_map_index_to_dir(root, last_id)?;
        }
        if let Some(wt) = &self.wandering_trader {
            save_wandering_trader_to_dir(root, wt)?;
        }
        for (&dim, r) in &self.raids {
            crate::raids::save_raids_to_dir(root, dim, r)?;
        }
        Ok(())
    }
}

fn default_datapacks_tag() -> Tag {
    Tag::compound()
        .with("Enabled", Tag::List(vec![Tag::String("vanilla".to_string())]))
        .with("Disabled", Tag::List(Vec::new()))
}

/// Vanilla 26.3 `WorldPresets.NORMAL` `dimensions` compound (`overworld`, `the_nether`, `the_end`).
fn default_vanilla_dimensions() -> BTreeMap<String, Tag> {
    let mut dims = BTreeMap::new();
    dims.insert(
        "minecraft:overworld".to_string(),
        Tag::compound()
            .with("type", Tag::String("minecraft:overworld".to_string()))
            .with(
                "generator",
                Tag::compound()
                    .with("type", Tag::String("minecraft:noise".to_string()))
                    .with("settings", Tag::String("minecraft:overworld".to_string()))
                    .with(
                        "biome_source",
                        Tag::compound()
                            .with("type", Tag::String("minecraft:multi_noise".to_string()))
                            .with("preset", Tag::String("minecraft:overworld".to_string())),
                    ),
            ),
    );
    dims.insert(
        "minecraft:the_nether".to_string(),
        Tag::compound()
            .with("type", Tag::String("minecraft:the_nether".to_string()))
            .with(
                "generator",
                Tag::compound()
                    .with("type", Tag::String("minecraft:noise".to_string()))
                    .with("settings", Tag::String("minecraft:nether".to_string()))
                    .with(
                        "biome_source",
                        Tag::compound()
                            .with("type", Tag::String("minecraft:multi_noise".to_string()))
                            .with("preset", Tag::String("minecraft:nether".to_string())),
                    ),
            ),
    );
    dims.insert(
        "minecraft:the_end".to_string(),
        Tag::compound()
            .with("type", Tag::String("minecraft:the_end".to_string()))
            .with(
                "generator",
                Tag::compound()
                    .with("type", Tag::String("minecraft:noise".to_string()))
                    .with("settings", Tag::String("minecraft:end".to_string()))
                    .with(
                        "biome_source",
                        Tag::compound().with("type", Tag::String("minecraft:the_end".to_string())),
                    ),
            ),
    );
    dims
}

pub(crate) fn dim_data_dir(root_dir: &Path, dim: DimensionId) -> PathBuf {
    let folder = match dim {
        DimensionId::Overworld => "overworld",
        DimensionId::Nether => "the_nether",
        DimensionId::End => "the_end",
    };
    root_dir
        .join("dimensions")
        .join("minecraft")
        .join(folder)
        .join("data")
        .join("minecraft")
}

fn string_list_field(t: &Tag, k: &str) -> Vec<String> {
    match t.get(k) {
        Some(Tag::List(items)) => items
            .iter()
            .filter_map(|v| match v {
                Tag::String(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn int_array_4(t: &Tag) -> Option<[i32; 4]> {
    match t {
        Tag::IntArray(a) if a.len() >= 4 => Some([a[0], a[1], a[2], a[3]]),
        _ => None,
    }
}

fn int_array_3(t: &Tag) -> Option<(i32, i32, i32)> {
    match t {
        Tag::IntArray(a) if a.len() >= 3 => Some((a[0], a[1], a[2])),
        Tag::Compound(_) => Some((int_field(t, "X")?, int_field(t, "Y")?, int_field(t, "Z")?)),
        _ => None,
    }
}

impl WorldGenSettingsMeta {
    /// Builds Vanilla 26.3 `WorldGenSettingsMeta` matching `server.properties` `level-type`,
    /// `generator-settings`, `generate-structures`, and `bonus_chest`.
    pub fn for_level_type(
        seed: i64, level_type: &str, generator_settings: &str, generate_structures: bool, bonus_chest: bool,
    ) -> Self {
        let mut dimensions = default_vanilla_dimensions();
        let norm = level_type.trim().to_ascii_lowercase();
        let short = norm.strip_prefix("minecraft:").unwrap_or(&norm);
        let noise_gen = |settings: &str, biome_source: Tag| {
            Tag::compound()
                .with("type", Tag::String("minecraft:noise".into()))
                .with("settings", Tag::String(settings.into()))
                .with("biome_source", biome_source)
        };
        let multi_ow = || {
            Tag::compound()
                .with("type", Tag::String("minecraft:multi_noise".into()))
                .with("preset", Tag::String("minecraft:overworld".into()))
        };
        let ow_gen = match short {
            "flat" | "superflat" => {
                let fl = crate::gen::presets::FlatLevelGeneratorSettings::from_server_settings(generator_settings);
                let layers = fl.layers.iter().map(|l| {
                    Tag::compound().with("block", Tag::String(l.block.clone())).with("height", Tag::Int(l.height as i32))
                }).collect();
                let mut settings = Tag::compound()
                    .with("biome", Tag::String(fl.biome))
                    .with("layers", Tag::List(layers))
                    .with("lakes", Tag::Byte(fl.lakes as i8))
                    .with("features", Tag::Byte(fl.features as i8));
                if let Some(ovs) = fl.structure_overrides {
                    settings = settings.with("structure_overrides", Tag::List(ovs.into_iter().map(Tag::String).collect()));
                }
                Tag::compound().with("type", Tag::String("minecraft:flat".into())).with("settings", settings)
            }
            "debug" | "debug_all_block_states" => Tag::compound().with("type", Tag::String("minecraft:debug".into())),
            "amplified" => noise_gen("minecraft:amplified", multi_ow()),
            "large_biomes" | "largebiomes" => noise_gen("minecraft:large_biomes", multi_ow()),
            "floating_islands" => noise_gen("minecraft:floating_islands", multi_ow()),
            "caves" => noise_gen("minecraft:caves", multi_ow()),
            "single_biome_surface" | "single_biome" => {
                let biome = if generator_settings.trim().is_empty() { "minecraft:plains" } else { generator_settings.trim() };
                noise_gen("minecraft:overworld", Tag::compound().with("type", Tag::String("minecraft:fixed".into())).with("biome", Tag::String(biome.into())))
            }
            _ => noise_gen("minecraft:overworld", multi_ow()),
        };
        dimensions.insert(
            "minecraft:overworld".into(),
            Tag::compound().with("type", Tag::String("minecraft:overworld".into())).with("generator", ow_gen),
        );
        Self { seed, generate_structures, bonus_chest, legacy_custom_options: None, dimensions }
    }
}

fn load_version_history_from_dir(root_dir: &Path) -> Vec<i32> {
    let Some(root) = read_nbt_file(&root_dir.join("level.dat")).or_else(|| read_nbt_file(&root_dir.join("level.dat_old"))) else {
        return Vec::new();
    };
    let data = root.get("Data").unwrap_or(&root);
    match data.get("version_history") {
        Some(Tag::List(items)) => items.iter().filter_map(|t| if let Tag::Int(v) = t { Some(*v) } else { None }).collect(),
        _ => Vec::new(),
    }
}

fn load_world_clocks_from_dir(root_dir: &Path) -> Option<BTreeMap<String, ClockMeta>> {
    let root = read_nbt_file(&root_dir.join("data").join("minecraft").join("world_clocks.dat"))?;
    let Tag::Compound(entries) = root.get("data").unwrap_or(&root) else { return None };
    let mut out = BTreeMap::new();
    for (k, v) in entries {
        if let Some(total_ticks) = long_field(v, "total_ticks") {
            let key = if k.contains(':') { k.clone() } else { format!("minecraft:{k}") };
            out.insert(key, ClockMeta {
                total_ticks,
                partial_tick: float_field(v, "partial_tick").unwrap_or(0.0),
                rate: float_field(v, "rate").unwrap_or(1.0).max(0.0),
                paused: bool_field(v, "paused").unwrap_or(false),
            });
        }
    }
    (!out.is_empty()).then_some(out)
}

fn load_primary_extras_from_dir(root_dir: &Path) -> Option<PrimaryLevelExtras> {
    let root = read_nbt_file(&root_dir.join("level.dat"))
        .or_else(|| read_nbt_file(&root_dir.join("level.dat_old")))?;
    let data = root.get("Data").unwrap_or(&root);
    Some(PrimaryLevelExtras {
        server_brands: string_list_field(data, "ServerBrands"),
        was_modded: bool_field(data, "WasModded").unwrap_or(false),
        initialized: bool_field(data, "initialized").unwrap_or(true),
        data_packs: data.get("DataPacks").cloned(),
        enabled_features: string_list_field(data, "enabled_features"),
        removed_features: string_list_field(data, "removed_features"),
    })
}

fn save_primary_extras_to_dir(root_dir: &Path, extras: &PrimaryLevelExtras) -> std::io::Result<()> {
    let level_path = root_dir.join("level.dat");
    let mut level_root = read_nbt_file(&level_path).unwrap_or_else(|| Tag::compound().with("Data", Tag::compound()));
    let mut data = match level_root.get("Data").cloned() {
        Some(Tag::Compound(entries)) => Tag::Compound(entries),
        _ => Tag::compound(),
    };
    set_compound_field(
        &mut data,
        "ServerBrands",
        Tag::List(extras.server_brands.iter().cloned().map(Tag::String).collect()),
    );
    set_compound_field(&mut data, "WasModded", Tag::Byte(extras.was_modded as i8));
    set_compound_field(&mut data, "initialized", Tag::Byte(extras.initialized as i8));
    if let Some(dp) = &extras.data_packs {
        set_compound_field(&mut data, "DataPacks", dp.clone());
    }
    if !extras.enabled_features.is_empty() {
        set_compound_field(
            &mut data,
            "enabled_features",
            Tag::List(extras.enabled_features.iter().cloned().map(Tag::String).collect()),
        );
    }
    if !extras.removed_features.is_empty() {
        set_compound_field(
            &mut data,
            "removed_features",
            Tag::List(extras.removed_features.iter().cloned().map(Tag::String).collect()),
        );
    }
    set_compound_field(&mut level_root, "Data", data);
    write_nbt_atomic(&level_path, Some(&root_dir.join("level.dat_old")), &level_root)
}

fn load_world_gen_settings_from_dir(root_dir: &Path) -> Option<WorldGenSettingsMeta> {
    let path = root_dir.join("data").join("minecraft").join("world_gen_settings.dat");
    let root = read_nbt_file(&path)?;
    let d = root.get("data").unwrap_or(&root);
    let seed = long_field(d, "seed")?;
    let generate_structures = bool_field(d, "generate_structures")
        .or_else(|| bool_field(d, "generate_features"))
        .unwrap_or(true);
    let bonus_chest = bool_field(d, "bonus_chest").unwrap_or(false);
    let legacy_custom_options = match d.get("legacy_custom_options") {
        Some(Tag::String(s)) => Some(s.clone()),
        _ => None,
    };
    let mut dimensions = BTreeMap::new();
    if let Some(Tag::Compound(entries)) = d.get("dimensions") {
        for (k, v) in entries {
            dimensions.insert(k.clone(), v.clone());
        }
    }
    Some(WorldGenSettingsMeta {
        seed,
        generate_structures,
        bonus_chest,
        legacy_custom_options,
        dimensions,
    })
}

fn save_world_gen_settings_to_dir(root_dir: &Path, wgs: &WorldGenSettingsMeta) -> std::io::Result<()> {
    let path = root_dir.join("data").join("minecraft").join("world_gen_settings.dat");
    let dims = if wgs.dimensions.is_empty() {
        default_vanilla_dimensions()
    } else {
        wgs.dimensions.clone()
    };
    let mut data = Tag::compound()
        .with("seed", Tag::Long(wgs.seed))
        .with("generate_structures", Tag::Byte(wgs.generate_structures as i8))
        .with("bonus_chest", Tag::Byte(wgs.bonus_chest as i8))
        .with("dimensions", Tag::Compound(dims.into_iter().collect()));
    if let Some(ref legacy) = wgs.legacy_custom_options {
        data = data.with("legacy_custom_options", Tag::String(legacy.clone()));
    }
    write_saved_data(&path, data)
}

fn load_world_border_from_dir(root_dir: &Path, dim: DimensionId) -> Option<BorderMeta> {
    let path = dim_data_dir(root_dir, dim).join("world_border.dat");
    let root = read_nbt_file(&path)?;
    let d = root.get("data").unwrap_or(&root);
    let size = double_field(d, "size").unwrap_or(59_999_968.0);
    Some(BorderMeta {
        center_x: double_field(d, "center_x").unwrap_or(0.0),
        center_z: double_field(d, "center_z").unwrap_or(0.0),
        damage_per_block: double_field(d, "damage_per_block").unwrap_or(0.2),
        safe_zone: double_field(d, "safe_zone").unwrap_or(5.0),
        warning_blocks: int_field(d, "warning_blocks").unwrap_or(5),
        warning_time: int_field(d, "warning_time").unwrap_or(15),
        size,
        lerp_time: long_field(d, "lerp_time").unwrap_or(0),
        lerp_target: double_field(d, "lerp_target").unwrap_or(size),
    })
}

fn save_world_border_to_dir(root_dir: &Path, dim: DimensionId, b: BorderMeta) -> std::io::Result<()> {
    let path = dim_data_dir(root_dir, dim).join("world_border.dat");
    let data = Tag::compound()
        .with("center_x", Tag::Double(b.center_x))
        .with("center_z", Tag::Double(b.center_z))
        .with("damage_per_block", Tag::Double(b.damage_per_block))
        .with("safe_zone", Tag::Double(b.safe_zone))
        .with("warning_blocks", Tag::Int(b.warning_blocks))
        .with("warning_time", Tag::Int(b.warning_time))
        .with("size", Tag::Double(b.size))
        .with("lerp_time", Tag::Long(b.lerp_time))
        .with("lerp_target", Tag::Double(b.lerp_target));
    write_saved_data(&path, data)
}

fn load_ender_dragon_fight_from_dir(root_dir: &Path) -> Option<EnderDragonFightMeta> {
    let path = dim_data_dir(root_dir, DimensionId::End).join("ender_dragon_fight.dat");
    let root = read_nbt_file(&path);
    let d_storage;
    let d = if let Some(ref r) = root {
        r.get("data").unwrap_or(r)
    } else {
        // Legacy pre-26.3 fallback inside `level.dat` -> `Data.DragonFight`.
        d_storage = read_nbt_file(&root_dir.join("level.dat"))?;
        d_storage.get("Data").unwrap_or(&d_storage).get("DragonFight")?
    };

    let gateways = match d.get("gateways").or_else(|| d.get("Gateways")) {
        Some(Tag::List(items)) => items
            .iter()
            .filter_map(|v| match v {
                Tag::Int(i) => Some(*i),
                _ => None,
            })
            .collect(),
        Some(Tag::IntArray(arr)) => arr.clone(),
        _ => Vec::new(),
    };
    let respawn_crystals = match d.get("respawn_crystals") {
        Some(Tag::List(items)) => items.iter().filter_map(int_array_4).collect(),
        _ => Vec::new(),
    };
    let respawn_stage = match d.get("respawn_stage") {
        Some(Tag::String(s)) => Some(s.clone()),
        _ => None,
    };
    Some(EnderDragonFightMeta {
        needs_state_scanning: bool_field(d, "needs_state_scanning")
            .or_else(|| bool_field(d, "NeedsStateScanning"))
            .unwrap_or(true),
        dragon_killed: bool_field(d, "dragon_killed")
            .or_else(|| bool_field(d, "DragonKilled"))
            .unwrap_or(false),
        previously_killed: bool_field(d, "previously_killed")
            .or_else(|| bool_field(d, "PreviouslyKilled"))
            .unwrap_or(false),
        respawn_stage,
        respawn_time: int_field(d, "respawn_time").unwrap_or(0),
        dragon_uuid: d.get("dragon_uuid").or_else(|| d.get("Dragon")).and_then(int_array_4),
        exit_portal_location: d
            .get("exit_portal_location")
            .or_else(|| d.get("ExitPortalLocation"))
            .and_then(int_array_3),
        gateways,
        respawn_crystals,
    })
}

fn save_ender_dragon_fight_to_dir(root_dir: &Path, fight: &EnderDragonFightMeta) -> std::io::Result<()> {
    let path = dim_data_dir(root_dir, DimensionId::End).join("ender_dragon_fight.dat");
    let mut data = Tag::compound()
        .with("needs_state_scanning", Tag::Byte(fight.needs_state_scanning as i8))
        .with("dragon_killed", Tag::Byte(fight.dragon_killed as i8))
        .with("previously_killed", Tag::Byte(fight.previously_killed as i8))
        .with("respawn_time", Tag::Int(fight.respawn_time))
        .with("gateways", Tag::List(fight.gateways.iter().map(|&g| Tag::Int(g)).collect()));
    if let Some(ref stage) = fight.respawn_stage {
        data = data.with("respawn_stage", Tag::String(stage.clone()));
    }
    if let Some(uuid) = fight.dragon_uuid {
        data = data.with("dragon_uuid", Tag::IntArray(uuid.to_vec()));
    }
    if let Some((x, y, z)) = fight.exit_portal_location {
        data = data.with("exit_portal_location", Tag::IntArray(vec![x, y, z]));
    }
    if !fight.respawn_crystals.is_empty() {
        data = data.with(
            "respawn_crystals",
            Tag::List(fight.respawn_crystals.iter().map(|u| Tag::IntArray(u.to_vec())).collect()),
        );
    }
    write_saved_data(&path, data)
}

fn load_chunk_tickets_from_dir(root_dir: &Path, dim: DimensionId) -> Option<Vec<ChunkTicketMeta>> {
    let dir = dim_data_dir(root_dir, dim);
    let root = read_nbt_file(&dir.join("chunk_tickets.dat"))
        .or_else(|| read_nbt_file(&dir.join("chunks.dat")))?;
    let d = root.get("data").unwrap_or(&root);
    let mut out = Vec::new();
    if let Some(Tag::List(tickets)) = d.get("tickets") {
        for item in tickets {
            let Some(Tag::String(ticket_type)) = item.get("type") else { continue };
            let Some(Tag::IntArray(pos)) = item.get("chunk_pos") else { continue };
            if pos.len() < 2 {
                continue;
            }
            let level = int_field(item, "level").unwrap_or(31).max(0);
            let ticks_left = long_field(item, "ticks_left").unwrap_or(0);
            out.push(ChunkTicketMeta {
                ticket_type: ticket_type.clone(),
                chunk_x: pos[0],
                chunk_z: pos[1],
                level,
                ticks_left,
            });
        }
    } else if let Some(Tag::LongArray(forced)) = d.get("Forced") {
        // Legacy pre-26.3 `ForcedChunksSavedData` format.
        for &packed in forced {
            let cx = (packed & 0xFFFF_FFFF) as i32;
            let cz = ((packed >> 32) & 0xFFFF_FFFF) as i32;
            out.push(ChunkTicketMeta {
                ticket_type: "minecraft:forced".to_string(),
                chunk_x: cx,
                chunk_z: cz,
                level: 31,
                ticks_left: 0,
            });
        }
    }
    Some(out)
}

fn save_chunk_tickets_to_dir(root_dir: &Path, dim: DimensionId, tickets: &[ChunkTicketMeta]) -> std::io::Result<()> {
    let path = dim_data_dir(root_dir, dim).join("chunk_tickets.dat");
    let list: Vec<Tag> = tickets
        .iter()
        .map(|t| {
            let mut item = Tag::compound()
                .with("type", Tag::String(t.ticket_type.clone()))
                .with("chunk_pos", Tag::IntArray(vec![t.chunk_x, t.chunk_z]))
                .with("level", Tag::Int(t.level.max(0)));
            if t.ticks_left != 0 {
                item = item.with("ticks_left", Tag::Long(t.ticks_left));
            }
            item
        })
        .collect();
    let data = if list.is_empty() {
        Tag::compound()
    } else {
        Tag::compound().with("tickets", Tag::List(list))
    };
    write_saved_data(&path, data)
}

fn load_random_sequences_from_dir(root_dir: &Path) -> Option<RandomSequencesMeta> {
    let path = root_dir.join("data").join("minecraft").join("random_sequences.dat");
    let root = read_nbt_file(&path)?;
    let d = root.get("data").unwrap_or(&root);
    let mut sequences = BTreeMap::new();
    if let Some(Tag::Compound(entries)) = d.get("sequences") {
        for (id, seq_tag) in entries {
            if let Some(Tag::LongArray(seed)) = seq_tag.get("source") {
                if seed.len() >= 2 {
                    sequences.insert(id.clone(), [seed[0], seed[1]]);
                }
            }
        }
    }
    Some(RandomSequencesMeta {
        salt: int_field(d, "salt").unwrap_or(0),
        include_world_seed: bool_field(d, "include_world_seed").unwrap_or(true),
        include_sequence_id: bool_field(d, "include_sequence_id").unwrap_or(true),
        sequences,
    })
}

fn save_random_sequences_to_dir(root_dir: &Path, rs: &RandomSequencesMeta) -> std::io::Result<()> {
    let path = root_dir.join("data").join("minecraft").join("random_sequences.dat");
    let seq_entries: Vec<(String, Tag)> = rs
        .sequences
        .iter()
        .map(|(id, &[lo, hi])| (id.clone(), Tag::compound().with("source", Tag::LongArray(vec![lo, hi]))))
        .collect();
    let mut data = Tag::compound()
        .with("salt", Tag::Int(rs.salt))
        .with("sequences", Tag::Compound(seq_entries));
    if !rs.include_world_seed {
        data = data.with("include_world_seed", Tag::Byte(0));
    }
    if !rs.include_sequence_id {
        data = data.with("include_sequence_id", Tag::Byte(0));
    }
    write_saved_data(&path, data)
}

fn load_scheduled_events_from_dir(root_dir: &Path) -> Option<Vec<ScheduledEventMeta>> {
    let path = root_dir.join("data").join("minecraft").join("scheduled_events.dat");
    if let Some(root) = read_nbt_file(&path) {
        let d = root.get("data").unwrap_or(&root);
        let mut out = Vec::new();
        if let Some(Tag::List(events)) = d.get("events") {
            for ev in events {
                let Some(trigger_time) = long_field(ev, "trigger_time") else { continue };
                let Some(Tag::String(id)) = ev.get("id") else { continue };
                let Some(callback) = ev.get("callback") else { continue };
                out.push(ScheduledEventMeta {
                    trigger_time,
                    id: id.clone(),
                    callback: callback.clone(),
                });
            }
        }
        return Some(out);
    }
    // Legacy pre-26.3 fallback inside `level.dat` -> `Data.ScheduledEvents`.
    let level_root = read_nbt_file(&root_dir.join("level.dat"))?;
    let data = level_root.get("Data").unwrap_or(&level_root);
    let Tag::List(events) = data.get("ScheduledEvents")? else { return None };
    let mut out = Vec::new();
    for ev in events {
        let Some(trigger_time) = long_field(ev, "TriggerTime") else { continue };
        let Some(Tag::String(id)) = ev.get("Name") else { continue };
        let Some(callback) = ev.get("Callback") else { continue };
        out.push(ScheduledEventMeta {
            trigger_time,
            id: id.clone(),
            callback: callback.clone(),
        });
    }
    Some(out)
}

fn save_scheduled_events_to_dir(root_dir: &Path, events: &[ScheduledEventMeta]) -> std::io::Result<()> {
    let path = root_dir.join("data").join("minecraft").join("scheduled_events.dat");
    let list: Vec<Tag> = events
        .iter()
        .map(|ev| {
            Tag::compound()
                .with("trigger_time", Tag::Long(ev.trigger_time))
                .with("id", Tag::String(ev.id.clone()))
                .with("callback", ev.callback.clone())
        })
        .collect();
    let data = Tag::compound().with("events", Tag::List(list));
    write_saved_data(&path, data)
}

fn load_map_index_from_dir(root_dir: &Path) -> Option<i32> {
    let data_mc = root_dir.join("data").join("minecraft");
    let root = read_nbt_file(&data_mc.join("maps").join("last_id.dat"))
        .or_else(|| read_nbt_file(&data_mc.join("idcounts.dat")))
        .or_else(|| read_nbt_file(&root_dir.join("data").join("idcounts.dat")))?;
    let d = root.get("data").unwrap_or(&root);
    Some(int_field(d, "map").unwrap_or(-1))
}

fn save_map_index_to_dir(root_dir: &Path, last_map_id: i32) -> std::io::Result<()> {
    let path = root_dir.join("data").join("minecraft").join("maps").join("last_id.dat");
    let data = Tag::compound().with("map", Tag::Int(last_map_id));
    write_saved_data(&path, data)
}

fn load_map_from_dir(root_dir: &Path, id: i32) -> Option<MapSavedData> {
    let data_mc = root_dir.join("data").join("minecraft");
    let root = read_nbt_file(&data_mc.join("maps").join(format!("{id}.dat")))
        .or_else(|| read_nbt_file(&data_mc.join(format!("map_{id}.dat"))))
        .or_else(|| read_nbt_file(&root_dir.join("data").join(format!("map_{id}.dat"))))?;
    let d = root.get("data").unwrap_or(&root);
    let dimension = match d.get("dimension") {
        Some(Tag::String(s)) => s.clone(),
        _ => "minecraft:overworld".to_string(),
    };
    let x_center = int_field(d, "xCenter")?;
    let z_center = int_field(d, "zCenter")?;
    let scale = int_field(d, "scale").unwrap_or(0).clamp(0, 4) as i8;
    let colors = match d.get("colors") {
        Some(Tag::ByteArray(bytes)) if bytes.len() == 16384 => bytes.iter().map(|&b| b as u8).collect(),
        _ => vec![0u8; 16384],
    };
    let tracking_position = bool_field(d, "trackingPosition").unwrap_or(true);
    let unlimited_tracking = bool_field(d, "unlimitedTracking").unwrap_or(false);
    let locked = bool_field(d, "locked").unwrap_or(false);
    let mut banners = Vec::new();
    if let Some(Tag::List(items)) = d.get("banners") {
        for item in items {
            let Some(pos) = item.get("pos").and_then(int_array_3) else { continue };
            let color = match item.get("color") {
                Some(Tag::String(s)) => s.clone(),
                _ => "white".to_string(),
            };
            banners.push(MapBannerMeta {
                pos,
                color,
                name: item.get("name").cloned(),
            });
        }
    }
    let mut frames = Vec::new();
    if let Some(Tag::List(items)) = d.get("frames") {
        for item in items {
            let Some(pos) = item.get("pos").and_then(int_array_3) else { continue };
            let Some(rotation) = int_field(item, "rotation") else { continue };
            let Some(entity_id) = int_field(item, "entity_id") else { continue };
            frames.push(MapFrameMeta { pos, rotation, entity_id });
        }
    }
    Some(MapSavedData {
        dimension,
        x_center,
        z_center,
        scale,
        colors,
        tracking_position,
        unlimited_tracking,
        locked,
        banners,
        frames,
    })
}

fn save_map_to_dir(root_dir: &Path, id: i32, map: &MapSavedData) -> std::io::Result<()> {
    let path = root_dir.join("data").join("minecraft").join("maps").join(format!("{id}.dat"));
    let mut colors_i8 = vec![0i8; 16384];
    for (dst, &src) in colors_i8.iter_mut().zip(map.colors.iter()) {
        *dst = src as i8;
    }
    let banners: Vec<Tag> = map
        .banners
        .iter()
        .map(|b| {
            let mut t = Tag::compound()
                .with("pos", Tag::IntArray(vec![b.pos.0, b.pos.1, b.pos.2]))
                .with("color", Tag::String(b.color.clone()));
            if let Some(ref name) = b.name {
                t = t.with("name", name.clone());
            }
            t
        })
        .collect();
    let frames: Vec<Tag> = map
        .frames
        .iter()
        .map(|f| {
            Tag::compound()
                .with("pos", Tag::IntArray(vec![f.pos.0, f.pos.1, f.pos.2]))
                .with("rotation", Tag::Int(f.rotation))
                .with("entity_id", Tag::Int(f.entity_id))
        })
        .collect();
    let mut data = Tag::compound()
        .with("dimension", Tag::String(map.dimension.clone()))
        .with("xCenter", Tag::Int(map.x_center))
        .with("zCenter", Tag::Int(map.z_center))
        .with("scale", Tag::Byte(map.scale.clamp(0, 4)))
        .with("colors", Tag::ByteArray(colors_i8))
        .with("trackingPosition", Tag::Byte(map.tracking_position as i8))
        .with("unlimitedTracking", Tag::Byte(map.unlimited_tracking as i8))
        .with("locked", Tag::Byte(map.locked as i8));
    if !banners.is_empty() {
        data = data.with("banners", Tag::List(banners));
    }
    if !frames.is_empty() {
        data = data.with("frames", Tag::List(frames));
    }
    write_saved_data(&path, data)
}

fn load_wandering_trader_from_dir(root_dir: &Path) -> Option<WanderingTraderMeta> {
    let path = root_dir.join("data").join("minecraft").join("wandering_trader.dat");
    if let Some(root) = read_nbt_file(&path) {
        let d = root.get("data").unwrap_or(&root);
        return Some(WanderingTraderMeta {
            spawn_delay: int_field(d, "spawn_delay").unwrap_or(24000),
            spawn_chance: int_field(d, "spawn_chance").unwrap_or(25),
            wandering_trader_id: d.get("wandering_trader_id").and_then(int_array_4),
        });
    }
    // Legacy pre-26.3 fallback inside `level.dat`.
    let level_root = read_nbt_file(&root_dir.join("level.dat"))?;
    let data = level_root.get("Data").unwrap_or(&level_root);
    if data.get("WanderingTraderSpawnDelay").is_none()
        && data.get("WanderingTraderSpawnChance").is_none()
        && data.get("WanderingTraderId").is_none()
    {
        return None;
    }
    Some(WanderingTraderMeta {
        spawn_delay: int_field(data, "WanderingTraderSpawnDelay").unwrap_or(24000),
        spawn_chance: int_field(data, "WanderingTraderSpawnChance").unwrap_or(25),
        wandering_trader_id: data.get("WanderingTraderId").and_then(int_array_4),
    })
}

fn save_wandering_trader_to_dir(root_dir: &Path, wt: &WanderingTraderMeta) -> std::io::Result<()> {
    let path = root_dir.join("data").join("minecraft").join("wandering_trader.dat");
    let mut data = Tag::compound()
        .with("spawn_delay", Tag::Int(wt.spawn_delay))
        .with("spawn_chance", Tag::Int(wt.spawn_chance));
    if let Some(id) = wt.wandering_trader_id {
        data = data.with("wandering_trader_id", Tag::IntArray(id.to_vec()));
    }
    write_saved_data(&path, data)
}

fn load_stopwatches_from_dir(root_dir: &Path) -> Option<BTreeMap<String, i64>> {
    let data_mc = root_dir.join("data").join("minecraft");
    let root = read_nbt_file(&data_mc.join("stopwatches.dat"))
        .or_else(|| read_nbt_file(&root_dir.join("data").join("stopwatches.dat")))?;
    let d = root.get("data").unwrap_or(&root);
    let mut out = BTreeMap::new();
    if let Some(Tag::Compound(entries)) = d.get("stopwatches") {
        for (id, val) in entries {
            let ms = match val {
                Tag::Long(v) => *v,
                Tag::Int(v) => i64::from(*v),
                _ => continue,
            };
            out.insert(id.clone(), ms);
        }
    }
    Some(out)
}

fn save_stopwatches_to_dir(root_dir: &Path, watches: &BTreeMap<String, i64>) -> std::io::Result<()> {
    let path = root_dir.join("data").join("minecraft").join("stopwatches.dat");
    let entries: Vec<(String, Tag)> = watches.iter().map(|(id, &ms)| (id.clone(), Tag::Long(ms))).collect();
    let data = Tag::compound().with("stopwatches", Tag::Compound(entries));
    write_saved_data(&path, data)
}

fn is_safe_namespace(ns: &str) -> bool {
    !ns.is_empty() && ns.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-' || b == b'.')
}

#[inline]
pub fn difficulty_name(id: u8) -> &'static str {
    match id {
        0 => "peaceful",
        1 => "easy",
        3 => "hard",
        _ => "normal",
    }
}

#[inline]
pub fn difficulty_from_name(name: &str) -> Option<u8> {
    match name {
        "peaceful" => Some(0),
        "easy" => Some(1),
        "normal" => Some(2),
        "hard" => Some(3),
        _ => None,
    }
}

fn set_compound_field(tag: &mut Tag, key: &str, value: Tag) {
    if let Tag::Compound(entries) = tag {
        if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| k == key) {
            *existing = value;
        } else {
            entries.push((key.to_string(), value));
        }
    }
}

/// `SavedDataStorage.encodeUnchecked`: wraps `data` with `DataVersion` and writes gzip NBT atomically.
pub(crate) fn write_saved_data(path: &Path, data: Tag) -> std::io::Result<()> {
    let root = Tag::compound()
        .with("data", data)
        .with("DataVersion", Tag::Int(DATA_VERSION));
    write_nbt_atomic(path, None, &root)
}

/// Writes gzip NBT to a temp file and atomically replaces `target`, optionally rotating
/// the previous `target` to `backup` (`Util.safeReplaceFile`).
fn write_nbt_atomic(target: &Path, backup: Option<&Path>, root: &Tag) -> std::io::Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut raw = Vec::with_capacity(512);
    root.write_named(&mut raw, "");
    let mut enc = GzEncoder::new(Vec::with_capacity(raw.len() / 2 + 32), Compression::fast());
    enc.write_all(&raw)?;
    let compressed = enc.finish()?;

    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = target.with_extension(format!("dat.tmp.{}.{seq}", std::process::id()));
    fs::write(&tmp, &compressed)?;

    if let Some(old) = backup {
        if target.exists() {
            let _ = fs::remove_file(old);
            let _ = fs::rename(target, old);
        }
    } else if target.exists() {
        let _ = fs::remove_file(target);
    }
    if let Err(e) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

pub(crate) fn read_nbt_file(path: &Path) -> Option<Tag> {
    let bytes = fs::read(path).ok()?;
    let raw = if bytes.len() >= 2 && bytes[0] == 0x1F && bytes[1] == 0x8B {
        let mut out = Vec::with_capacity(bytes.len() * 2);
        GzDecoder::new(bytes.as_slice())
            .take(MAX_META_NBT as u64 + 1)
            .read_to_end(&mut out)
            .ok()?;
        if out.len() > MAX_META_NBT {
            return None;
        }
        out
    } else {
        if bytes.len() > MAX_META_NBT {
            return None;
        }
        bytes
    };
    let mut r = Reader::new(&raw);
    let mut acc = Accounter::new(Accounter::UNCOMPRESSED_QUOTA);
    let (_, root) = read_named_with(&mut r, &mut acc).ok()??;
    Some(root)
}

#[inline]
fn bool_field(t: &Tag, k: &str) -> Option<bool> {
    match t.get(k)? {
        Tag::Byte(v) => Some(*v != 0),
        Tag::Int(v) => Some(*v != 0),
        Tag::String(s) => Some(s == "true"),
        _ => None,
    }
}

#[inline]
fn int_field(t: &Tag, k: &str) -> Option<i32> {
    match t.get(k)? {
        Tag::Int(v) => Some(*v),
        Tag::Byte(v) => Some(i32::from(*v)),
        Tag::Short(v) => Some(i32::from(*v)),
        Tag::Long(v) => Some(*v as i32),
        _ => None,
    }
}

#[inline]
fn long_field(t: &Tag, k: &str) -> Option<i64> {
    match t.get(k)? {
        Tag::Long(v) => Some(*v),
        Tag::Int(v) => Some(i64::from(*v)),
        Tag::Short(v) => Some(i64::from(*v)),
        Tag::Byte(v) => Some(i64::from(*v)),
        _ => None,
    }
}

#[inline]
fn float_field(t: &Tag, k: &str) -> Option<f32> {
    match t.get(k)? {
        Tag::Float(v) => Some(*v),
        Tag::Double(v) => Some(*v as f32),
        Tag::Int(v) => Some(*v as f32),
        _ => None,
    }
}

#[inline]
fn double_field(t: &Tag, k: &str) -> Option<f64> {
    match t.get(k)? {
        Tag::Double(v) => Some(*v),
        Tag::Float(v) => Some(f64::from(*v)),
        Tag::Int(v) => Some(f64::from(*v)),
        Tag::Long(v) => Some(*v as f64),
        _ => None,
    }
}

#[cfg(test)]
#[path = "level_tests.rs"]
mod tests;
