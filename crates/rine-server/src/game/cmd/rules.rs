//! Game rules (vanilla `GameRules`, 26.3 snake_case ids). Stored in
//! `<world>/gamerules.txt` as `name=value` lines.

use ahash::AHashMap;
use parking_lot::{Condvar, Mutex};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value {
    Bool(bool),
    Int(i32),
}

pub struct RuleDef {
    pub name: &'static str,
    pub default: Value,
    pub min: i32,
    pub max: i32,
}

const fn b(name: &'static str, v: bool) -> RuleDef {
    RuleDef { name, default: Value::Bool(v), min: 0, max: 0 }
}
const fn i(name: &'static str, v: i32, min: i32, max: i32) -> RuleDef {
    RuleDef { name, default: Value::Int(v), min, max }
}

/// Registration order of `GameRules.java` (minus feature-flagged rules).
pub const RULES: &[RuleDef] = &[
    b("advance_time", true),
    b("advance_weather", true),
    b("allow_entering_nether_using_portals", true),
    b("block_drops", true),
    b("block_explosion_drop_decay", true),
    b("command_blocks_work", true),
    b("command_block_output", true),
    b("drowning_damage", true),
    b("elytra_movement_check", true),
    b("ender_pearls_vanish_on_death", true),
    b("entity_drops", true),
    b("fall_damage", true),
    b("fire_damage", true),
    i("fire_spread_radius_around_player", 128, -1, i32::MAX),
    b("forgive_dead_players", true),
    b("freeze_damage", true),
    b("global_sound_events", true),
    b("immediate_respawn", false),
    b("keep_inventory", false),
    b("lava_source_conversion", false),
    b("limited_crafting", false),
    b("locator_bar", true),
    b("log_admin_commands", true),
    i("max_block_modifications", 32768, 1, i32::MAX),
    i("max_command_forks", 65536, 0, i32::MAX),
    i("max_command_sequence_length", 65536, 0, i32::MAX),
    i("max_entity_cramming", 24, 0, i32::MAX),
    i("max_snow_accumulation_height", 1, 0, 8),
    b("mob_drops", true),
    b("mob_explosion_drop_decay", true),
    b("mob_griefing", true),
    b("natural_health_regeneration", true),
    b("player_movement_check", true),
    i("players_nether_portal_creative_delay", 0, 0, i32::MAX),
    i("players_nether_portal_default_delay", 80, 0, i32::MAX),
    i("players_sleeping_percentage", 100, 0, i32::MAX),
    b("projectiles_can_break_blocks", true),
    b("pvp", true),
    b("raids", true),
    i("random_tick_speed", 3, 0, i32::MAX),
    b("reduced_debug_info", false),
    i("respawn_radius", 10, 0, i32::MAX),
    b("send_command_feedback", true),
    b("show_advancement_messages", true),
    b("show_death_messages", true),
    b("spawner_blocks_work", true),
    b("spawn_mobs", true),
    b("spawn_monsters", true),
    b("spawn_patrols", true),
    b("spawn_phantoms", true),
    b("spawn_wandering_traders", true),
    b("spawn_wardens", true),
    b("spectators_generate_chunks", true),
    b("spread_vines", true),
    b("tnt_explodes", true),
    b("tnt_explosion_drop_decay", false),
    b("universal_anger", false),
    b("water_source_conversion", true),
];

/// Feature-flagged Vanilla 26.3 game rules (not present in the default command
/// tree unless their feature flag is enabled, e.g. `FeatureFlags.MINECART_IMPROVEMENTS`).
pub const FEATURE_RULES: &[RuleDef] = &[
    i("max_minecart_speed", 8, 1, 1000),
];

/// Returns the rule definition for any valid index across `RULES` and `FEATURE_RULES`.
#[inline]
pub fn rule_def(idx: usize) -> Option<&'static RuleDef> {
    if idx < RULES.len() {
        Some(&RULES[idx])
    } else {
        FEATURE_RULES.get(idx - RULES.len())
    }
}

/// Iterates all 59 Vanilla 26.3 game rule definitions (`RULES` + `FEATURE_RULES`).
pub fn all_rules() -> impl Iterator<Item = &'static RuleDef> {
    RULES.iter().chain(FEATURE_RULES.iter())
}

pub struct GameRules {
    values: Vec<Value>,
    path: Option<PathBuf>,
    dirty: bool,
}

struct BgRulesWriter {
    pending: Mutex<HashMap<PathBuf, String>>,
    dirty_gen: AtomicU64,
    saved_gen: AtomicU64,
    wake_lock: Mutex<()>,
    wake_cv: Condvar,
    done_cv: Condvar,
}

impl BgRulesWriter {
    fn spawn() -> Arc<Self> {
        let arc = Arc::new(Self {
            pending: Mutex::new(HashMap::new()),
            dirty_gen: AtomicU64::new(0),
            saved_gen: AtomicU64::new(0),
            wake_lock: Mutex::new(()),
            wake_cv: Condvar::new(),
            done_cv: Condvar::new(),
        });
        let bg = Arc::clone(&arc);
        let _ = std::thread::Builder::new()
            .name("gamerules-io".into())
            .spawn(move || bg.worker_loop());
        arc
    }

    fn enqueue(&self, path: PathBuf, text: String) {
        self.pending.lock().insert(path, text);
        self.dirty_gen.fetch_add(1, Ordering::Release);
        self.wake_cv.notify_one();
    }

    fn worker_loop(&self) {
        loop {
            let mut guard = self.wake_lock.lock();
            while self.dirty_gen.load(Ordering::Acquire) == self.saved_gen.load(Ordering::Acquire) {
                self.wake_cv.wait(&mut guard);
            }
            drop(guard);
            let target = self.dirty_gen.load(Ordering::Acquire);
            let batch: Vec<(PathBuf, String)> = {
                let mut map = self.pending.lock();
                map.drain().collect()
            };
            for (path, text) in batch {
                write_rules_atomic(&path, &text);
            }
            self.saved_gen.store(target, Ordering::Release);
            let _g = self.wake_lock.lock();
            self.done_cv.notify_all();
        }
    }

    fn flush(&self) {
        let target = self.dirty_gen.load(Ordering::Acquire);
        let mut guard = self.wake_lock.lock();
        while self.saved_gen.load(Ordering::Acquire) < target {
            self.done_cv.wait(&mut guard);
        }
    }
}

static RULES_WRITER: OnceLock<Arc<BgRulesWriter>> = OnceLock::new();

#[inline]
fn rules_writer() -> &'static Arc<BgRulesWriter> {
    RULES_WRITER.get_or_init(BgRulesWriter::spawn)
}

fn write_rules_atomic(p: &std::path::Path, text: &str) {
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = p.with_extension("txt.tmp");
    if std::fs::write(&tmp, text).is_ok() {
        if std::fs::rename(&tmp, p).is_ok() {
            return;
        }
        let _ = std::fs::remove_file(&tmp);
    }
    if let Err(e) = std::fs::write(p, text) {
        tracing::warn!("cannot write {}: {e}", p.display());
    }
}

pub const IDX_ADVANCE_TIME: usize = 0;
pub const IDX_ADVANCE_WEATHER: usize = 1;
pub const IDX_ALLOW_ENTERING_NETHER_USING_PORTALS: usize = 2;
pub const IDX_BLOCK_DROPS: usize = 3;
pub const IDX_BLOCK_EXPLOSION_DROP_DECAY: usize = 4;
pub const IDX_COMMAND_BLOCKS_WORK: usize = 5;
pub const IDX_COMMAND_BLOCK_OUTPUT: usize = 6;
pub const IDX_DROWNING_DAMAGE: usize = 7;
pub const IDX_ENTITY_DROPS: usize = 10;
pub const IDX_FALL_DAMAGE: usize = 11;
pub const IDX_FIRE_DAMAGE: usize = 12;
pub const IDX_FREEZE_DAMAGE: usize = 15;
pub const IDX_LAVA_SOURCE_CONVERSION: usize = 19;
pub const IDX_LOCATOR_BAR: usize = 21;
pub const IDX_LOG_ADMIN_COMMANDS: usize = 22;
pub const IDX_MOB_EXPLOSION_DROP_DECAY: usize = 29;
pub const IDX_MOB_GRIEFING: usize = 30;
pub const IDX_PLAYERS_NETHER_PORTAL_CREATIVE_DELAY: usize = 33;
pub const IDX_PLAYERS_NETHER_PORTAL_DEFAULT_DELAY: usize = 34;
pub const IDX_SEND_COMMAND_FEEDBACK: usize = 42;
pub const IDX_SPAWNER_BLOCKS_WORK: usize = 45;
pub const IDX_SPAWN_MOBS: usize = 46;
pub const IDX_SPAWN_WANDERING_TRADERS: usize = 50;
pub const IDX_SPECTATORS_GENERATE_CHUNKS: usize = 52;
pub const IDX_TNT_EXPLODES: usize = 54;
pub const IDX_TNT_EXPLOSION_DROP_DECAY: usize = 55;
pub const IDX_WATER_SOURCE_CONVERSION: usize = 57;
pub const IDX_MAX_MINECART_SPEED: usize = RULES.len();

impl GameRules {
    pub fn load(world_dir: &str) -> Self {
        let path = std::path::Path::new(world_dir).join("gamerules.txt");
        let mut values: Vec<Value> = all_rules().map(|r| r.default).collect();
        if let Ok(t) = std::fs::read_to_string(&path) {
            for l in t.lines() {
                if let Some((k, v)) = l.split_once('=') {
                    if let Some(i) = Self::index(k.trim()) {
                        if let Some(def) = rule_def(i) {
                            values[i] = match def.default {
                                Value::Bool(_) => Value::Bool(v.trim() == "true"),
                                Value::Int(d) => Value::Int(v.trim().parse::<i32>().unwrap_or(d).clamp(def.min, def.max)),
                            };
                        }
                    }
                }
            }
        }
        Self { values, path: Some(path), dirty: false }
    }

    pub fn defaults() -> Self {
        Self { values: all_rules().map(|r| r.default).collect(), path: None, dirty: false }
    }

    /// Returns `true` if rule values have been modified since the last save enqueue.
    #[inline]
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Typed O(1) accessor for Vanilla 26.3 `max_minecart_speed` (`MINECART_IMPROVEMENTS`).
    #[inline]
    pub fn max_minecart_speed(&self) -> i32 {
        self.int_at(IDX_MAX_MINECART_SPEED)
    }

    /// Index of a rule by id, with or without the `minecraft:` prefix.
    #[inline]
    pub fn index(name: &str) -> Option<usize> {
        static INDEX: OnceLock<AHashMap<&'static str, usize>> = OnceLock::new();
        let idx = INDEX.get_or_init(|| all_rules().enumerate().map(|(i, r)| (r.name, i)).collect());
        let n = name.strip_prefix("minecraft:").unwrap_or(name);
        idx.get(n).copied()
    }

    /// Parses a string value according to rule `idx`'s type and `[min, max]` bounds
    /// (`GameRule.deserialize`, used by `S_SET_GAME_RULE`).
    pub fn parse_value(idx: usize, raw: &str) -> Option<Value> {
        let def = rule_def(idx)?;
        match def.default {
            Value::Bool(_) => match raw {
                "true" => Some(Value::Bool(true)),
                "false" => Some(Value::Bool(false)),
                _ => None,
            },
            Value::Int(_) => {
                let n = raw.parse::<i32>().ok()?;
                if (def.min..=def.max).contains(&n) {
                    Some(Value::Int(n))
                } else {
                    None
                }
            }
        }
    }

    /// Formats a rule value as Vanilla `GameRule.serialize`.
    pub fn format_value(v: Value) -> String {
        match v {
            Value::Bool(b) => b.to_string(),
            Value::Int(n) => n.to_string(),
        }
    }

    /// Returns all `(namespaced_key, serialized_value)` pairs for `C_GAME_RULE_VALUES`.
    pub fn serialized_entries(&self) -> Vec<(String, String)> {
        all_rules()
            .zip(&self.values)
            .map(|(r, v)| (format!("minecraft:{}", r.name), Self::format_value(*v)))
            .collect()
    }

    pub fn get(&self, idx: usize) -> Value {
        self.values[idx]
    }

    pub fn set(&mut self, idx: usize, v: Value) {
        if idx < self.values.len() {
            self.values[idx] = v;
            self.dirty = true;
            self.save_async();
        }
    }

    #[inline]
    pub fn bool_at(&self, idx: usize) -> bool {
        matches!(self.values.get(idx), Some(Value::Bool(true)))
    }

    #[inline]
    pub fn int_at(&self, idx: usize) -> i32 {
        match self.values.get(idx) {
            Some(Value::Int(v)) => *v,
            _ => 0,
        }
    }

    pub fn bool(&self, name: &str) -> bool {
        Self::index(name).is_some_and(|i| self.bool_at(i))
    }

    pub fn int(&self, name: &str) -> i32 {
        Self::index(name).map_or(0, |i| self.int_at(i))
    }

    /// Overlay values from vanilla 26.3 `data/minecraft/game_rules.dat` (`GameRuleMap`)
    /// or classic `level.dat` `GameRules` compound.
    pub fn apply_nbt(&mut self, tag: &rine_protocol::nbt::Tag) {
        let rine_protocol::nbt::Tag::Compound(entries) = tag else { return };
        for (k, v) in entries {
            let Some(idx) = Self::index(k) else { continue };
            let Some(def) = rule_def(idx) else { continue };
            match def.default {
                Value::Bool(_) => match v {
                    rine_protocol::nbt::Tag::Byte(b) => self.values[idx] = Value::Bool(*b != 0),
                    rine_protocol::nbt::Tag::Int(n) => self.values[idx] = Value::Bool(*n != 0),
                    rine_protocol::nbt::Tag::String(s) => self.values[idx] = Value::Bool(s == "true"),
                    _ => {}
                },
                Value::Int(d) => match v {
                    rine_protocol::nbt::Tag::Int(n) => self.values[idx] = Value::Int((*n).clamp(def.min, def.max)),
                    rine_protocol::nbt::Tag::Byte(b) => self.values[idx] = Value::Int(i32::from(*b).clamp(def.min, def.max)),
                    rine_protocol::nbt::Tag::Short(s) => self.values[idx] = Value::Int(i32::from(*s).clamp(def.min, def.max)),
                    rine_protocol::nbt::Tag::String(s) => {
                        let parsed = s.parse().unwrap_or(d);
                        self.values[idx] = Value::Int(parsed.clamp(def.min, def.max));
                    }
                    _ => {}
                },
            }
        }
    }

    /// Encode all rules as vanilla 26.3 `GameRuleMap` (`data/minecraft/game_rules.dat`).
    pub fn to_nbt(&self) -> rine_protocol::nbt::Tag {
        let mut entries = Vec::with_capacity(self.values.len());
        for (r, v) in all_rules().zip(&self.values) {
            let key = format!("minecraft:{}", r.name);
            let val = match *v {
                Value::Bool(b) => rine_protocol::nbt::Tag::Byte(b as i8),
                Value::Int(n) => rine_protocol::nbt::Tag::Int(n),
            };
            entries.push((key, val));
        }
        rine_protocol::nbt::Tag::Compound(entries)
    }

    fn encode_text(&self) -> String {
        let mut t = String::new();
        for (r, v) in all_rules().zip(&self.values) {
            if *v != r.default {
                match v {
                    Value::Bool(b) => t.push_str(&format!("{}={b}\n", r.name)),
                    Value::Int(i) => t.push_str(&format!("{}={i}\n", r.name)),
                }
            }
        }
        t
    }

    /// Schedules an off-tick atomic write of `<world>/gamerules.txt` if dirty.
    pub fn save_async(&mut self) {
        if !self.dirty {
            return;
        }
        let Some(p) = self.path.clone() else {
            self.dirty = false;
            return;
        };
        self.dirty = false;
        let text = self.encode_text();
        rules_writer().enqueue(p, text);
    }

    /// Synchronously persists pending dirty rules (used during world save / shutdown).
    pub fn save_sync(&mut self) {
        if self.dirty {
            if let Some(p) = &self.path {
                let text = self.encode_text();
                write_rules_atomic(p, &text);
            }
            self.dirty = false;
        }
        Self::flush_io();
    }

    /// Waits for all queued off-tick `gamerules.txt` writes to complete.
    pub fn flush_io() {
        if let Some(w) = RULES_WRITER.get() {
            w.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_idx_constants_match() {
        assert_eq!(GameRules::index("advance_time"), Some(IDX_ADVANCE_TIME));
        assert_eq!(GameRules::index("advance_weather"), Some(IDX_ADVANCE_WEATHER));
        assert_eq!(GameRules::index("allow_entering_nether_using_portals"), Some(IDX_ALLOW_ENTERING_NETHER_USING_PORTALS));
        assert_eq!(GameRules::index("block_drops"), Some(IDX_BLOCK_DROPS));
        assert_eq!(GameRules::index("block_explosion_drop_decay"), Some(IDX_BLOCK_EXPLOSION_DROP_DECAY));
        assert_eq!(GameRules::index("command_blocks_work"), Some(IDX_COMMAND_BLOCKS_WORK));
        assert_eq!(GameRules::index("command_block_output"), Some(IDX_COMMAND_BLOCK_OUTPUT));
        assert_eq!(GameRules::index("drowning_damage"), Some(IDX_DROWNING_DAMAGE));
        assert_eq!(GameRules::index("entity_drops"), Some(IDX_ENTITY_DROPS));
        assert_eq!(GameRules::index("fall_damage"), Some(IDX_FALL_DAMAGE));
        assert_eq!(GameRules::index("fire_damage"), Some(IDX_FIRE_DAMAGE));
        assert_eq!(GameRules::index("freeze_damage"), Some(IDX_FREEZE_DAMAGE));
        assert_eq!(GameRules::index("lava_source_conversion"), Some(IDX_LAVA_SOURCE_CONVERSION));
        assert_eq!(GameRules::index("locator_bar"), Some(IDX_LOCATOR_BAR));
        assert_eq!(GameRules::index("log_admin_commands"), Some(IDX_LOG_ADMIN_COMMANDS));
        assert_eq!(GameRules::index("mob_explosion_drop_decay"), Some(IDX_MOB_EXPLOSION_DROP_DECAY));
        assert_eq!(GameRules::index("mob_griefing"), Some(IDX_MOB_GRIEFING));
        assert_eq!(GameRules::index("players_nether_portal_creative_delay"), Some(IDX_PLAYERS_NETHER_PORTAL_CREATIVE_DELAY));
        assert_eq!(GameRules::index("players_nether_portal_default_delay"), Some(IDX_PLAYERS_NETHER_PORTAL_DEFAULT_DELAY));
        assert_eq!(GameRules::index("send_command_feedback"), Some(IDX_SEND_COMMAND_FEEDBACK));
        assert_eq!(GameRules::index("minecraft:send_command_feedback"), Some(IDX_SEND_COMMAND_FEEDBACK));
        assert_eq!(GameRules::index("spawner_blocks_work"), Some(IDX_SPAWNER_BLOCKS_WORK));
        assert_eq!(GameRules::index("spawn_mobs"), Some(IDX_SPAWN_MOBS));
        assert_eq!(GameRules::index("spawn_wandering_traders"), Some(IDX_SPAWN_WANDERING_TRADERS));
        assert_eq!(GameRules::index("spectators_generate_chunks"), Some(IDX_SPECTATORS_GENERATE_CHUNKS));
        assert_eq!(GameRules::index("tnt_explodes"), Some(IDX_TNT_EXPLODES));
        assert_eq!(GameRules::index("tnt_explosion_drop_decay"), Some(IDX_TNT_EXPLOSION_DROP_DECAY));
        assert_eq!(GameRules::index("water_source_conversion"), Some(IDX_WATER_SOURCE_CONVERSION));
        assert_eq!(GameRules::index("max_minecart_speed"), Some(IDX_MAX_MINECART_SPEED));
        assert_eq!(GameRules::index("minecraft:max_minecart_speed"), Some(IDX_MAX_MINECART_SPEED));

        let rules = GameRules::defaults();
        assert_eq!(rules.int("max_minecart_speed"), 8);
        assert_eq!(rules.max_minecart_speed(), 8);
        assert!(!rules.is_dirty());
        assert_eq!(GameRules::parse_value(IDX_MAX_MINECART_SPEED, "0"), None);
        assert_eq!(GameRules::parse_value(IDX_MAX_MINECART_SPEED, "1001"), None);
        assert_eq!(GameRules::parse_value(IDX_MAX_MINECART_SPEED, "50"), Some(Value::Int(50)));
    }

    #[test]
    fn set_persists_off_tick_and_reloads() {
        let dir = std::env::temp_dir().join(format!("rine-rules-bg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dir_str = dir.to_string_lossy().into_owned();
        let mut rules = GameRules::load(&dir_str);
        rules.set(IDX_MAX_MINECART_SPEED, Value::Int(42));
        assert_eq!(rules.max_minecart_speed(), 42);
        GameRules::flush_io();

        let reloaded = GameRules::load(&dir_str);
        assert_eq!(reloaded.max_minecart_speed(), 42);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
