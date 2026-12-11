//! Vanilla 26.3 player statistics (`Stats`, `StatType`, `Stat`, `StatsCounter`,
//! `ServerStatsCounter`, `ClientboundAwardStatsPacket`).
//!
//! Pure leaf subsystem below `game`: stores the 78 hot custom stats in a flat
//! `[i32; 78]` array with a `u128` dirty bitmask (zero hashing or allocations
//! in tick hot paths) and sparse registry stats (`mined`, `crafted`, `used`,
//! `broken`, `picked_up`, `dropped`, `killed`, `killed_by`) in an `AHashMap`.
//! Persistence uses vanilla `stats/<uuid>.json` off-tick.

use ahash::{AHashMap, AHashSet};
use bytes::BytesMut;
use rine_protocol::frame::packet;
use rine_protocol::ids::play::C_AWARD_STATS;
use rine_protocol::Writer;
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use uuid::Uuid;

/// `DataVersion` of vanilla 26.3 saves.
pub const DATA_VERSION: i32 = 5023;

/// `minecraft:stat_type` protocol IDs (`vanilla-data/generated/reports/registries.json`).
pub const TYPE_MINED: u8 = 0;
pub const TYPE_CRAFTED: u8 = 1;
pub const TYPE_USED: u8 = 2;
pub const TYPE_BROKEN: u8 = 3;
pub const TYPE_PICKED_UP: u8 = 4;
pub const TYPE_DROPPED: u8 = 5;
pub const TYPE_KILLED: u8 = 6;
pub const TYPE_KILLED_BY: u8 = 7;
pub const TYPE_CUSTOM: u8 = 8;

/// Serialized names of `BuiltInRegistries.STAT_TYPE`, indexed by protocol ID.
pub const TYPE_NAMES: [&str; 9] = [
    "minecraft:mined",
    "minecraft:crafted",
    "minecraft:used",
    "minecraft:broken",
    "minecraft:picked_up",
    "minecraft:dropped",
    "minecraft:killed",
    "minecraft:killed_by",
    "minecraft:custom",
];

/// `minecraft:custom_stat` protocol IDs (`Stats.java` / `registries.json`, 78 entries).
#[allow(dead_code)]
pub mod custom {
    pub const COUNT: usize = 78;

    pub const LEAVE_GAME: u32 = 0;
    pub const PLAY_TIME: u32 = 1;
    pub const TOTAL_WORLD_TIME: u32 = 2;
    pub const TIME_SINCE_DEATH: u32 = 3;
    pub const TIME_SINCE_REST: u32 = 4;
    pub const SNEAK_TIME: u32 = 5;
    pub const WALK_ONE_CM: u32 = 6;
    pub const CROUCH_ONE_CM: u32 = 7;
    pub const SPRINT_ONE_CM: u32 = 8;
    pub const WALK_ON_WATER_ONE_CM: u32 = 9;
    pub const FALL_ONE_CM: u32 = 10;
    pub const CLIMB_ONE_CM: u32 = 11;
    pub const FLY_ONE_CM: u32 = 12;
    pub const WALK_UNDER_WATER_ONE_CM: u32 = 13;
    pub const MINECART_ONE_CM: u32 = 14;
    pub const BOAT_ONE_CM: u32 = 15;
    pub const PIG_ONE_CM: u32 = 16;
    pub const HAPPY_GHAST_ONE_CM: u32 = 17;
    pub const HORSE_ONE_CM: u32 = 18;
    pub const AVIATE_ONE_CM: u32 = 19;
    pub const SWIM_ONE_CM: u32 = 20;
    pub const STRIDER_ONE_CM: u32 = 21;
    pub const NAUTILUS_ONE_CM: u32 = 22;
    pub const JUMP: u32 = 23;
    pub const DROP: u32 = 24;
    pub const DAMAGE_DEALT: u32 = 25;
    pub const DAMAGE_DEALT_ABSORBED: u32 = 26;
    pub const DAMAGE_DEALT_RESISTED: u32 = 27;
    pub const DAMAGE_TAKEN: u32 = 28;
    pub const DAMAGE_BLOCKED_BY_SHIELD: u32 = 29;
    pub const DAMAGE_ABSORBED: u32 = 30;
    pub const DAMAGE_RESISTED: u32 = 31;
    pub const DEATHS: u32 = 32;
    pub const MOB_KILLS: u32 = 33;
    pub const ANIMALS_BRED: u32 = 34;
    pub const PLAYER_KILLS: u32 = 35;
    pub const FISH_CAUGHT: u32 = 36;
    pub const TALKED_TO_VILLAGER: u32 = 37;
    pub const TRADED_WITH_VILLAGER: u32 = 38;
    pub const EAT_CAKE_SLICE: u32 = 39;
    pub const FILL_CAULDRON: u32 = 40;
    pub const USE_CAULDRON: u32 = 41;
    pub const CLEAN_ARMOR: u32 = 42;
    pub const CLEAN_BANNER: u32 = 43;
    pub const CLEAN_SHULKER_BOX: u32 = 44;
    pub const INTERACT_WITH_BREWINGSTAND: u32 = 45;
    pub const INTERACT_WITH_BEACON: u32 = 46;
    pub const INSPECT_DROPPER: u32 = 47;
    pub const INSPECT_HOPPER: u32 = 48;
    pub const INSPECT_DISPENSER: u32 = 49;
    pub const PLAY_NOTEBLOCK: u32 = 50;
    pub const TUNE_NOTEBLOCK: u32 = 51;
    pub const POT_FLOWER: u32 = 52;
    pub const TRIGGER_TRAPPED_CHEST: u32 = 53;
    pub const OPEN_ENDERCHEST: u32 = 54;
    pub const ENCHANT_ITEM: u32 = 55;
    pub const PLAY_RECORD: u32 = 56;
    pub const INTERACT_WITH_FURNACE: u32 = 57;
    pub const INTERACT_WITH_CRAFTING_TABLE: u32 = 58;
    pub const OPEN_CHEST: u32 = 59;
    pub const SLEEP_IN_BED: u32 = 60;
    pub const SLEEP_IN_STRAW_BED: u32 = 61;
    pub const OPEN_SHULKER_BOX: u32 = 62;
    pub const OPEN_BARREL: u32 = 63;
    pub const INTERACT_WITH_BLAST_FURNACE: u32 = 64;
    pub const INTERACT_WITH_SMOKER: u32 = 65;
    pub const INTERACT_WITH_LECTERN: u32 = 66;
    pub const INTERACT_WITH_CAMPFIRE: u32 = 67;
    pub const INTERACT_WITH_CARTOGRAPHY_TABLE: u32 = 68;
    pub const INTERACT_WITH_LOOM: u32 = 69;
    pub const INTERACT_WITH_STONECUTTER: u32 = 70;
    pub const BELL_RING: u32 = 71;
    pub const RAID_TRIGGER: u32 = 72;
    pub const RAID_WIN: u32 = 73;
    pub const INTERACT_WITH_ANVIL: u32 = 74;
    pub const INTERACT_WITH_GRINDSTONE: u32 = 75;
    pub const TARGET_HIT: u32 = 76;
    pub const INTERACT_WITH_SMITHING_TABLE: u32 = 77;
}

/// Custom stat names without namespace, indexed by `minecraft:custom_stat` protocol ID.
pub const CUSTOM_NAMES: [&str; custom::COUNT] = [
    "leave_game",
    "play_time",
    "total_world_time",
    "time_since_death",
    "time_since_rest",
    "sneak_time",
    "walk_one_cm",
    "crouch_one_cm",
    "sprint_one_cm",
    "walk_on_water_one_cm",
    "fall_one_cm",
    "climb_one_cm",
    "fly_one_cm",
    "walk_under_water_one_cm",
    "minecart_one_cm",
    "boat_one_cm",
    "pig_one_cm",
    "happy_ghast_one_cm",
    "horse_one_cm",
    "aviate_one_cm",
    "swim_one_cm",
    "strider_one_cm",
    "nautilus_one_cm",
    "jump",
    "drop",
    "damage_dealt",
    "damage_dealt_absorbed",
    "damage_dealt_resisted",
    "damage_taken",
    "damage_blocked_by_shield",
    "damage_absorbed",
    "damage_resisted",
    "deaths",
    "mob_kills",
    "animals_bred",
    "player_kills",
    "fish_caught",
    "talked_to_villager",
    "traded_with_villager",
    "eat_cake_slice",
    "fill_cauldron",
    "use_cauldron",
    "clean_armor",
    "clean_banner",
    "clean_shulker_box",
    "interact_with_brewingstand",
    "interact_with_beacon",
    "inspect_dropper",
    "inspect_hopper",
    "inspect_dispenser",
    "play_noteblock",
    "tune_noteblock",
    "pot_flower",
    "trigger_trapped_chest",
    "open_enderchest",
    "enchant_item",
    "play_record",
    "interact_with_furnace",
    "interact_with_crafting_table",
    "open_chest",
    "sleep_in_bed",
    "sleep_in_straw_bed",
    "open_shulker_box",
    "open_barrel",
    "interact_with_blast_furnace",
    "interact_with_smoker",
    "interact_with_lectern",
    "interact_with_campfire",
    "interact_with_cartography_table",
    "interact_with_loom",
    "interact_with_stonecutter",
    "bell_ring",
    "raid_trigger",
    "raid_win",
    "interact_with_anvil",
    "interact_with_grindstone",
    "target_hit",
    "interact_with_smithing_table",
];

fn custom_by_name() -> &'static AHashMap<&'static str, u32> {
    static MAP: OnceLock<AHashMap<&'static str, u32>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut m = AHashMap::with_capacity(CUSTOM_NAMES.len());
        for (i, &name) in CUSTOM_NAMES.iter().enumerate() {
            m.insert(name, i as u32);
        }
        m
    })
}

/// Compact numeric stat identifier matching `Stat<T>` wire encoding `(stat_type, value_id)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StatKey {
    pub stat_type: u8,
    pub value_id: u32,
}

#[allow(dead_code)]
impl StatKey {
    #[inline]
    const fn new(stat_type: u8, value_id: u32) -> Self {
        Self { stat_type, value_id }
    }
    #[inline]
    pub const fn mined(block_id: u32) -> Self {
        Self::new(TYPE_MINED, block_id)
    }
    #[inline]
    pub const fn crafted(item_id: u32) -> Self {
        Self::new(TYPE_CRAFTED, item_id)
    }
    #[inline]
    pub const fn used(item_id: u32) -> Self {
        Self::new(TYPE_USED, item_id)
    }
    #[inline]
    pub const fn broken(item_id: u32) -> Self {
        Self::new(TYPE_BROKEN, item_id)
    }
    #[inline]
    pub const fn picked_up(item_id: u32) -> Self {
        Self::new(TYPE_PICKED_UP, item_id)
    }
    #[inline]
    pub const fn dropped(item_id: u32) -> Self {
        Self::new(TYPE_DROPPED, item_id)
    }
    #[inline]
    pub const fn killed(entity_type_id: u32) -> Self {
        Self::new(TYPE_KILLED, entity_type_id)
    }
    #[inline]
    pub const fn killed_by(entity_type_id: u32) -> Self {
        Self::new(TYPE_KILLED_BY, entity_type_id)
    }
    #[inline]
    pub const fn custom(custom_id: u32) -> Self {
        Self::new(TYPE_CUSTOM, custom_id)
    }

    /// Parses a vanilla `ObjectiveCriteria` stat name (e.g. `"minecraft.mined:minecraft.stone"`
    /// or `"mined:stone"`) into a `StatKey` (`ObjectiveCriteria.byName`).
    pub fn parse_criteria(name: &str) -> Option<Self> {
        let (raw_type, raw_val) = name.split_once(':')?;
        let st_type = parse_stat_type(raw_type, '.')?;
        let val_id = parse_stat_value(st_type, raw_val, '.')?;
        Some(Self::new(st_type, val_id))
    }

    /// Parses JSON `(stat_type_id, value_id)` with `:` namespace separator (`ServerStatsCounter.STATS_CODEC`).
    fn from_names(stat_type: &str, value_name: &str) -> Option<Self> {
        let st_type = parse_stat_type(stat_type, ':')?;
        let val_id = parse_stat_value(st_type, value_name, ':')?;
        Some(Self::new(st_type, val_id))
    }
}

fn strip_minecraft_ns(s: &str, sep: char) -> Option<&str> {
    match s.split_once(sep) {
        Some(("minecraft", path)) => Some(path),
        Some(_) => None,
        None => Some(s),
    }
}

fn parse_stat_type(raw: &str, sep: char) -> Option<u8> {
    let path = strip_minecraft_ns(raw, sep)?;
    match path {
        "mined" => Some(TYPE_MINED),
        "crafted" => Some(TYPE_CRAFTED),
        "used" => Some(TYPE_USED),
        "broken" => Some(TYPE_BROKEN),
        "picked_up" => Some(TYPE_PICKED_UP),
        "dropped" => Some(TYPE_DROPPED),
        "killed" => Some(TYPE_KILLED),
        "killed_by" => Some(TYPE_KILLED_BY),
        "custom" => Some(TYPE_CUSTOM),
        _ => None,
    }
}

fn parse_stat_value(stat_type: u8, raw: &str, sep: char) -> Option<u32> {
    let path = strip_minecraft_ns(raw, sep)?;
    let d = rine_data::get();
    match stat_type {
        TYPE_MINED => d.blocks.block(path).map(|b| b.id),
        TYPE_CRAFTED | TYPE_USED | TYPE_BROKEN | TYPE_PICKED_UP | TYPE_DROPPED => {
            d.items.by_name(path).map(|i| i.id)
        }
        TYPE_KILLED | TYPE_KILLED_BY => d.entities.id(path),
        TYPE_CUSTOM => custom_by_name().get(path).copied(),
        _ => None,
    }
}

fn value_name(stat_type: u8, value_id: u32) -> Option<String> {
    let d = rine_data::get();
    match stat_type {
        TYPE_MINED => d.blocks.blocks.get(value_id as usize).map(|b| b.name.clone()),
        TYPE_CRAFTED | TYPE_USED | TYPE_BROKEN | TYPE_PICKED_UP | TYPE_DROPPED => {
            d.items.get(value_id).map(|i| i.name.clone())
        }
        TYPE_KILLED | TYPE_KILLED_BY => d
            .entities
            .get(value_id)
            .map(|e| format!("minecraft:{}", e.name)),
        TYPE_CUSTOM => CUSTOM_NAMES
            .get(value_id as usize)
            .map(|&n| format!("minecraft:{n}")),
        _ => None,
    }
}

/// Per-player statistics counter (`StatsCounter` + `ServerStatsCounter`).
#[derive(Clone, Debug)]
pub struct PlayerStats {
    custom: [i32; custom::COUNT],
    custom_dirty: u128,
    other: AHashMap<StatKey, i32>,
    other_dirty: AHashSet<StatKey>,
    save_dirty: bool,
}

impl Default for PlayerStats {
    fn default() -> Self {
        Self {
            custom: [0; custom::COUNT],
            custom_dirty: 0,
            other: AHashMap::new(),
            other_dirty: AHashSet::new(),
            save_dirty: false,
        }
    }
}

impl PlayerStats {
    /// `StatsCounter.getValue(stat)`.
    #[inline]
    pub fn get(&self, key: StatKey) -> i32 {
        if key.stat_type == TYPE_CUSTOM && (key.value_id as usize) < custom::COUNT {
            return self.custom[key.value_id as usize];
        }
        self.other.get(&key).copied().unwrap_or(0)
    }

    /// `StatsCounter.increment(player, stat, count)`: saturating add clamped to `i32::MAX`.
    #[inline]
    pub fn increment(&mut self, key: StatKey, count: i32) -> i32 {
        let cur = self.get(key);
        let next = ((cur as i64) + (count as i64)).min(i32::MAX as i64) as i32;
        self.set_value(key, next);
        next
    }

    /// `ServerStatsCounter.setValue(player, stat, count)`.
    #[inline]
    pub fn set_value(&mut self, key: StatKey, value: i32) {
        if key.stat_type == TYPE_CUSTOM && (key.value_id as usize) < custom::COUNT {
            self.custom[key.value_id as usize] = value;
            self.custom_dirty |= 1u128 << key.value_id;
        } else {
            self.other.insert(key, value);
            self.other_dirty.insert(key);
        }
        self.save_dirty = true;
    }

    /// `ServerPlayer.resetStat(stat)` counter half: sets value to 0 and marks dirty.
    #[inline]
    fn reset(&mut self, key: StatKey) {
        self.set_value(key, 0);
    }

    /// `ServerStatsCounter.markAllDirty()`: marks all stored non-zero stats dirty for next `sendStats`.
    fn mark_all_dirty(&mut self) {
        for (i, &v) in self.custom.iter().enumerate() {
            if v != 0 {
                self.custom_dirty |= 1u128 << i;
            }
        }
        for &k in self.other.keys() {
            self.other_dirty.insert(k);
        }
    }

    #[inline]
    fn write_wire_entry(b: &mut BytesMut, stat_type: u8, value_id: u32, value: i32) {
        b.w_varint(stat_type as i32);
        b.w_varint(value_id as i32);
        b.w_varint(value);
    }

    /// `ServerStatsCounter.sendStats(player)` -> `ClientboundAwardStatsPacket` (`C_AWARD_STATS = 3`).
    /// Wire format: `VarInt(count)` followed by `(VarInt(stat_type), VarInt(value_id), VarInt(value))`.
    pub fn encode_dirty_packet(&mut self) -> BytesMut {
        let custom_bits = self.custom_dirty;
        self.custom_dirty = 0;
        let custom_count = custom_bits.count_ones() as usize;
        let other_count = self.other_dirty.len();
        let total = custom_count + other_count;

        let pkt = packet(C_AWARD_STATS, |b| {
            b.w_varint(total as i32);
            let mut bits = custom_bits;
            while bits != 0 {
                let id = bits.trailing_zeros();
                bits &= bits - 1;
                if (id as usize) < custom::COUNT {
                    Self::write_wire_entry(b, TYPE_CUSTOM, id, self.custom[id as usize]);
                }
            }
            for k in self.other_dirty.drain() {
                let v = self.other.get(&k).copied().unwrap_or(0);
                Self::write_wire_entry(b, k.stat_type, k.value_id, v);
            }
        });
        pkt
    }

    fn group_for_json(&self) -> [Map<String, Value>; 9] {
        let mut grouped: [Map<String, Value>; 9] = std::array::from_fn(|_| Map::new());
        for (i, &v) in self.custom.iter().enumerate() {
            if v != 0 {
                grouped[TYPE_CUSTOM as usize].insert(format!("minecraft:{}", CUSTOM_NAMES[i]), Value::from(v));
            }
        }
        for (&k, &v) in &self.other {
            if v != 0 && (k.stat_type as usize) < grouped.len() {
                if let Some(name) = value_name(k.stat_type, k.value_id) {
                    grouped[k.stat_type as usize].insert(name, Value::from(v));
                }
            }
        }
        grouped
    }

    /// Serializes to vanilla `stats/<uuid>.json` (`ServerStatsCounter.toJson`).
    fn to_json_string(&self) -> String {
        let grouped = self.group_for_json();
        let mut stats_obj = Map::new();
        for (ty, entries) in grouped.into_iter().enumerate() {
            if !entries.is_empty() {
                stats_obj.insert(TYPE_NAMES[ty].to_string(), Value::Object(entries));
            }
        }
        let mut root = Map::new();
        root.insert("stats".to_string(), Value::Object(stats_obj));
        root.insert("DataVersion".to_string(), Value::from(DATA_VERSION));
        serde_json::to_string_pretty(&Value::Object(root)).unwrap_or_else(|_| "{}".to_string())
    }

    #[inline]
    fn apply_loaded_entry(&mut self, key: StatKey, count: i32) {
        if key.stat_type == TYPE_CUSTOM && (key.value_id as usize) < custom::COUNT {
            self.custom[key.value_id as usize] = count;
        } else {
            self.other.insert(key, count);
        }
    }

    /// Parses vanilla `stats/<uuid>.json` (`ServerStatsCounter.parse`).
    fn from_json_str(raw: &str) -> Self {
        let mut out = Self::default();
        let Ok(Value::Object(root)) = serde_json::from_str::<Value>(raw) else { return out };
        let Some(Value::Object(stats_obj)) = root.get("stats") else { return out };
        for (ty_name, entries) in stats_obj {
            let Value::Object(map) = entries else { continue };
            for (val_name, val) in map {
                let Some(count) = val.as_i64().map(|n| n.clamp(i32::MIN as i64, i32::MAX as i64) as i32) else {
                    continue;
                };
                if let Some(key) = StatKey::from_names(ty_name, val_name) {
                    out.apply_loaded_entry(key, count);
                }
            }
        }
        out.save_dirty = false;
        out
    }

    fn load_from_disk(world_dir: &str, uuid: Uuid) -> Self {
        let path = file_path(world_dir, uuid);
        let raw = fs::read_to_string(&path)
            .or_else(|_| fs::read_to_string(legacy_file_path(world_dir, uuid)));
        match raw {
            Ok(raw) => Self::from_json_str(&raw),
            Err(_) => Self::default(),
        }
    }

    /// Returns cached preloaded stats (from login worker) and calls `mark_all_dirty()`.
    pub fn take_preloaded(uuid: Uuid) -> Self {
        let mut st = cache().remove(&uuid).unwrap_or_default();
        st.mark_all_dirty();
        st
    }

    fn snapshot_for_save(&mut self, uuid: Uuid, keep_in_cache: bool) -> Option<String> {
        if !self.save_dirty {
            if keep_in_cache {
                cache().insert(uuid, self.clone());
            }
            return None;
        }
        self.save_dirty = false;
        let json = self.to_json_string();
        if keep_in_cache {
            cache().insert(uuid, self.clone());
        }
        Some(json)
    }
}

fn cache() -> parking_lot::MutexGuard<'static, AHashMap<Uuid, PlayerStats>> {
    static CACHE: OnceLock<parking_lot::Mutex<AHashMap<Uuid, PlayerStats>>> = OnceLock::new();
    CACHE.get_or_init(|| parking_lot::Mutex::new(AHashMap::new())).lock()
}

fn file_path(world_dir: &str, uuid: Uuid) -> PathBuf {
    Path::new(world_dir).join("players").join("stats").join(format!("{uuid}.json"))
}

fn legacy_file_path(world_dir: &str, uuid: Uuid) -> PathBuf {
    Path::new(world_dir).join("stats").join(format!("{uuid}.json"))
}

fn save_json_to_disk(world_dir: &str, uuid: Uuid, json: &str) {
    let path = file_path(world_dir, uuid);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, json.as_bytes()).is_ok() {
        let _ = fs::rename(&tmp, &path);
    }
}

/// Off-tick preload called during login before handing the player to the game loop.
pub fn preload(world_dir: &str, uuid: Uuid) {
    if cache().contains_key(&uuid) {
        return;
    }
    let loaded = PlayerStats::load_from_disk(world_dir, uuid);
    cache().insert(uuid, loaded);
}

/// Saves dirty statistics either synchronously (shutdown) or via `spawn` (`IO_SAVE_POOL`).
pub fn save_for(
    world_dir: &str,
    uuid: Uuid,
    ps: &mut PlayerStats,
    sync: bool,
    keep_in_cache: bool,
    spawn: impl FnOnce(Box<dyn FnOnce() + Send + 'static>),
) {
    let Some(json) = ps.snapshot_for_save(uuid, keep_in_cache) else { return };
    if sync {
        save_json_to_disk(world_dir, uuid, &json);
    } else {
        let dir = world_dir.to_string();
        spawn(Box::new(move || save_json_to_disk(&dir, uuid, &json)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rine_protocol::Reader;

    #[test]
    fn custom_stat_ids_match_vanilla_registry() {
        rine_data::init();
        let reg = &rine_data::get().registries;
        for (i, &name) in CUSTOM_NAMES.iter().enumerate() {
            let full = format!("minecraft:{name}");
            let expected = reg.id("minecraft:custom_stat", &full);
            assert_eq!(expected, Some(i as u32), "mismatch for custom stat {full}");
        }
        for (i, &name) in TYPE_NAMES.iter().enumerate() {
            let expected = reg.id("minecraft:stat_type", name);
            assert_eq!(expected, Some(i as u32), "mismatch for stat type {name}");
        }
    }

    #[test]
    fn increment_clamps_and_packet_encodes_only_dirty() {
        rine_data::init();
        let mut ps = PlayerStats::default();
        let play = StatKey::custom(custom::PLAY_TIME);
        let stone_id = rine_data::get().blocks.block("stone").unwrap().id;
        let mined_stone = StatKey::mined(stone_id);

        assert_eq!(ps.increment(play, 10), 10);
        assert_eq!(ps.increment(play, i32::MAX), i32::MAX);
        assert_eq!(ps.increment(mined_stone, 3), 3);

        let pkt = ps.encode_dirty_packet();
        let mut r = Reader::new(&pkt);
        assert_eq!(r.varint().unwrap(), C_AWARD_STATS);
        let count = r.varint().unwrap();
        assert_eq!(count, 2);
        let mut seen = AHashMap::new();
        for _ in 0..count {
            let ty = r.varint().unwrap() as u8;
            let val_id = r.varint().unwrap() as u32;
            let val = r.varint().unwrap();
            seen.insert(StatKey::new(ty, val_id), val);
        }
        assert_eq!(seen.get(&play), Some(&i32::MAX));
        assert_eq!(seen.get(&mined_stone), Some(&3));

        // Second encode with no changes sends 0 entries.
        let pkt2 = ps.encode_dirty_packet();
        let mut r2 = Reader::new(&pkt2);
        assert_eq!(r2.varint().unwrap(), C_AWARD_STATS);
        assert_eq!(r2.varint().unwrap(), 0);
    }

    #[test]
    fn json_round_trip_matches_vanilla_format() {
        rine_data::init();
        let mut ps = PlayerStats::default();
        let stone_id = rine_data::get().blocks.block("stone").unwrap().id;
        let zombie_id = rine_data::get().entities.id("zombie").unwrap();
        ps.increment(StatKey::custom(custom::JUMP), 7);
        ps.increment(StatKey::mined(stone_id), 12);
        ps.increment(StatKey::killed(zombie_id), 4);

        let json = ps.to_json_string();
        assert!(json.contains("\"DataVersion\": 5023"));
        assert!(json.contains("\"minecraft:custom\""));
        assert!(json.contains("\"minecraft:jump\": 7"));
        assert!(json.contains("\"minecraft:mined\""));
        assert!(json.contains("\"minecraft:stone\": 12"));
        assert!(json.contains("\"minecraft:killed\""));
        assert!(json.contains("\"minecraft:zombie\": 4"));

        let parsed = PlayerStats::from_json_str(&json);
        assert_eq!(parsed.get(StatKey::custom(custom::JUMP)), 7);
        assert_eq!(parsed.get(StatKey::mined(stone_id)), 12);
        assert_eq!(parsed.get(StatKey::killed(zombie_id)), 4);
    }

    #[test]
    fn parse_criteria_supports_full_and_short_forms() {
        rine_data::init();
        let stone_id = rine_data::get().blocks.block("stone").unwrap().id;
        assert_eq!(StatKey::parse_criteria("minecraft.mined:minecraft.stone"), Some(StatKey::mined(stone_id)));
        assert_eq!(StatKey::parse_criteria("mined:stone"), Some(StatKey::mined(stone_id)));
        assert_eq!(
            StatKey::parse_criteria("minecraft.custom:minecraft.play_time"),
            Some(StatKey::custom(custom::PLAY_TIME))
        );
        assert_eq!(StatKey::parse_criteria("dummy"), None);
    }

    #[test]
    fn save_for_dispatches_to_spawn_callback_off_tick() {
        rine_data::init();
        let uuid = Uuid::new_v4();
        let dir = std::env::temp_dir().join(format!("rine-stats-async-{}-{uuid}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let wdir = dir.to_string_lossy().to_string();

        let mut ps = PlayerStats::default();
        ps.increment(StatKey::custom(custom::JUMP), 3);

        let mut queued: Vec<Box<dyn FnOnce() + Send + 'static>> = Vec::new();
        save_for(&wdir, uuid, &mut ps, false, false, |job| queued.push(job));
        assert_eq!(queued.len(), 1, "async save_for must enqueue 1 job on the save pool");
        assert!(!file_path(&wdir, uuid).exists(), "disk write must not occur synchronously on tick");

        queued.pop().unwrap()();
        assert!(file_path(&wdir, uuid).exists(), "running the queued job must persist stats JSON");
        let _ = fs::remove_dir_all(&dir);
    }
}
