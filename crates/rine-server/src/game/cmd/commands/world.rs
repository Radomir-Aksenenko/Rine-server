//! /time, /weather, /worldborder, /forceload, /setworldspawn, /spawnpoint,
//! /tick, /difficulty (`TimeCommand`, `WeatherCommand`, `WorldBorderCommand`,
//! `ForceLoadCommand`, `SetWorldSpawnCommand`, `SetSpawnCommand`, `TickCommand`,
//! `DifficultyCommand`).
//!
//! Hooks the game loop must call (see the `pub fn` docs): `world::tick` once per
//! tick, `world::tick_should_run` to honour `/tick freeze`, `world::on_join`
//! for a new player, `world::difficulty_frame` / `default_spawn_frame` /
//! `ticking_state_frame` for join, `world::is_forced` for chunk unloading.

use crate::game::cmd::{lit, rules, Commands, Ctx};
use crate::game::{entity, Game};
use crate::out;
use ahash::AHashMap;
use bytes::{Bytes, BytesMut};
use rine_command::error::{java_double, java_float};
use rine_command::{CmdError, CmdResult};
use rine_protocol::text::Text;
use rine_protocol::BlockPos;
use rine_world::{ChunkPos, DimensionId};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};
use uuid::Uuid;

const CLOCK: &str = "minecraft:overworld";
const DAY_PERIOD: i64 = 24000;
/// Vanilla `ServerLevel` weather duration/delay uniform ranges (inclusive ticks).
pub const RAIN_DELAY: (i32, i32) = (12_000, 180_000);
pub const RAIN_DURATION: (i32, i32) = (12_000, 24_000);
pub const THUNDER_DELAY: (i32, i32) = (12_000, 180_000);
pub const THUNDER_DURATION: (i32, i32) = (3_600, 15_600);
/// Overworld time markers from `timeline/day.json`.
const MARKERS: &[(&str, i32)] = &[
    ("minecraft:day", 1000),
    ("minecraft:midnight", 18000),
    ("minecraft:night", 13000),
    ("minecraft:noon", 6000),
    ("minecraft:roll_village_siege", 18000),
    ("minecraft:wake_up_from_sleep", 0),
];
const MAX_WORLD_BORDER: f32 = 5.999997E7;
const BORDER_LIMIT: f64 = 2.9999984E7;
const FORCELOAD_MAX_CHUNKS: i64 = 256;
const MIN_TICK_RATE: f32 = 1.0;
const MAX_TICK_RATE: f32 = 10_000.0;

// Clientbound packet ids (vanilla-data/generated/reports/packets.json, 26.3).
const C_SET_BORDER_CENTER: i32 = 90;
const C_SET_BORDER_LERP_SIZE: i32 = 91;
const C_SET_BORDER_SIZE: i32 = 92;
const C_SET_BORDER_WARNING_DELAY: i32 = 93;
const C_SET_BORDER_WARNING_DISTANCE: i32 = 94;

pub fn register(c: &mut Commands) {
    for cmd in ["time", "weather", "worldborder", "forceload", "setworldspawn", "spawnpoint", "tick", "difficulty"] {
        for p in paths(c, cmd) {
            c.exec(p, dispatch);
        }
    }
}

fn paths(c: &Commands, cmd: &str) -> Vec<&'static str> {
    c.tree.nodes.iter().filter(|n| n.executable && n.path.split(' ').next() == Some(cmd)).map(|n| n.path).collect()
}

/// One executor for every command here: picks the handler by the first
/// word of the path.
fn dispatch(x: &mut Ctx) -> CmdResult<i32> {
    let path = x.path();
    match path.split(' ').next().unwrap_or("") {
        "time" => time_cmd(x),
        "weather" => weather_cmd(x),
        "worldborder" => worldborder_cmd(x),
        "forceload" => forceload_cmd(x),
        "setworldspawn" => setworldspawn_cmd(x),
        "spawnpoint" => spawnpoint_cmd(x),
        "tick" => tick_cmd(x),
        _ => difficulty_cmd(x),
    }
}

// ---- state ---------------------------------------------------------------

/// Vanilla `WorldBorder` plus the lerp in progress.
pub struct Border {
    pub center: [f64; 2],
    pub size: f64,
    /// (from, to, start tick, duration in ticks)
    pub lerp: Option<(f64, f64, u64, i64)>,
    pub warning_blocks: i32,
    pub warning_time: i32,
    pub safe_zone: f32,
    pub damage_per_block: f32,
    pub absolute_max: i32,
}

impl Default for Border {
    fn default() -> Self {
        Self {
            center: [0.0, 0.0],
            size: 59_999_968.0,
            lerp: None,
            warning_blocks: 5,
            warning_time: 15,
            safe_zone: 5.0,
            damage_per_block: 0.2,
            absolute_max: 29_999_984,
        }
    }
}

impl Border {
    /// Ticks left in the lerp (0 when none).
    fn remaining(&self, now: u64) -> i64 {
        match self.lerp {
            Some((_, _, start, dur)) => (start as i64 + dur - now as i64).max(0),
            None => 0,
        }
    }
    /// `getSize()`: interpolated while a lerp runs.
    pub fn size_at(&self, now: u64) -> f64 {
        match self.lerp {
            Some((from, to, start, dur)) => {
                let rem = self.remaining(now);
                if rem <= 0 || dur <= 0 {
                    return to;
                }
                let progress = (dur - rem) as f64 / dur as f64;
                let _ = start;
                from + (to - from) * progress
            }
            None => self.size,
        }
    }
    /// `getLerpTarget()`.
    fn target(&self) -> f64 {
        self.lerp.map(|(_, to, _, _)| to).unwrap_or(self.size)
    }
    /// `(min_x, max_x, min_z, max_z)` clamped to `[-absolute_max, absolute_max]`.
    #[inline]
    pub fn bounds_at(&self, now: u64) -> (f64, f64, f64, f64) {
        let half = self.size_at(now) * 0.5;
        let lim = self.absolute_max as f64;
        let min_x = (self.center[0] - half).clamp(-lim, lim);
        let max_x = (self.center[0] + half).clamp(-lim, lim);
        let min_z = (self.center[1] - half).clamp(-lim, lim);
        let max_z = (self.center[1] + half).clamp(-lim, lim);
        (min_x, max_x, min_z, max_z)
    }
    /// `WorldBorder.isWithinBounds(AABB)` for half-width `hw`.
    #[inline]
    pub fn is_within_bounds(&self, x: f64, z: f64, hw: f64, now: u64) -> bool {
        let (min_x, max_x, min_z, max_z) = self.bounds_at(now);
        let eps = 1.0E-5;
        (x - hw) >= min_x && (x + hw - eps) < max_x && (z - hw) >= min_z && (z + hw - eps) < max_z
    }
    /// `WorldBorder.getDistanceToBorder(x, z)`: positive inside, negative outside.
    #[inline]
    pub fn distance_to_border(&self, x: f64, z: f64, now: u64) -> f64 {
        let (min_x, max_x, min_z, max_z) = self.bounds_at(now);
        (x - min_x).min(max_x - x).min(z - min_z).min(max_z - z)
    }
    /// `WorldBorder.clampToBounds(x, z)`: clamps `(x, z)` inside `[min, max)`.
    #[inline]
    pub fn clamp_to_bounds(&self, x: f64, z: f64, now: u64) -> (f64, f64) {
        let (min_x, max_x, min_z, max_z) = self.bounds_at(now);
        let eps = 1.0E-5;
        let hi_x = (max_x - eps).max(min_x);
        let hi_z = (max_z - eps).max(min_z);
        (x.clamp(min_x, hi_x), z.clamp(min_z, hi_z))
    }
    /// Encodes `WorldBorder.Settings` for persistence (`world_border.dat`).
    pub fn to_meta(&self, now: u64) -> rine_world::level::BorderMeta {
        let (lerp_time, lerp_target) = match self.lerp {
            Some((_, to, start, dur)) => {
                let rem = (start as i64 + dur - now as i64).max(0);
                if rem > 0 { (rem, to) } else { (0, to) }
            }
            None => (0, self.size),
        };
        rine_world::level::BorderMeta {
            center_x: self.center[0],
            center_z: self.center[1],
            damage_per_block: f64::from(self.damage_per_block),
            safe_zone: f64::from(self.safe_zone),
            warning_blocks: self.warning_blocks,
            warning_time: self.warning_time,
            size: self.size_at(now),
            lerp_time,
            lerp_target,
        }
    }
    /// Applies persisted `WorldBorder.Settings` (`world_border.dat`).
    pub fn apply_meta(&mut self, b: &rine_world::level::BorderMeta, now: u64) {
        self.center = [b.center_x, b.center_z];
        self.damage_per_block = b.damage_per_block as f32;
        self.safe_zone = b.safe_zone as f32;
        self.warning_blocks = b.warning_blocks;
        self.warning_time = b.warning_time;
        self.size = b.size;
        self.lerp = if b.lerp_time > 0 { Some((b.size, b.lerp_target, now, b.lerp_time)) } else { None };
    }
    /// Advances lerp completion when `now` reaches `start + dur`.
    #[inline]
    pub fn tick_lerp(&mut self, now: u64) {
        if let Some((_, to, start, dur)) = self.lerp {
            if (start as i64 + dur - now as i64) <= 0 {
                self.size = to;
                self.lerp = None;
            }
        }
    }
    /// Vanilla `LivingEntity.baseTick` border damage when outside bounds + safe zone.
    #[inline]
    pub fn damage_at(&self, pos: [f64; 3], now: u64) -> Option<f32> {
        if self.is_within_bounds(pos[0], pos[2], 0.3, now) {
            return None;
        }
        let dist = self.distance_to_border(pos[0], pos[2], now) + f64::from(self.safe_zone);
        if dist < 0.0 && self.damage_per_block > 0.0 {
            Some((-dist * f64::from(self.damage_per_block)).floor().max(1.0) as f32)
        } else {
            None
        }
    }
}

pub use rine_world::saved::{MapStore, WanderingTraderState};

pub struct Weather {
    pub clear: i32,
    pub rain: i32,
    pub thunder: i32,
    pub raining: bool,
    pub thundering: bool,
    pub rain_level: f32,
    pub thunder_level: f32,
    /// Per-world RNG state (`ServerLevel.random` stand-in) for `UniformInt.sample`.
    pub rng: u64,
}

impl Weather {
    /// Vanilla `Level.isRaining()`: true when `rainLevel > 0.2`.
    #[inline]
    pub fn is_raining(&self) -> bool {
        self.rain_level > 0.2
    }

    /// Vanilla `Level.isThundering()`: true when `thunderLevel > 0.9`.
    #[inline]
    pub fn is_thundering(&self) -> bool {
        self.thunder_level > 0.9
    }

    /// Samples an inclusive uniform integer in `[min, max]` (`UniformInt.sample`).
    #[inline]
    pub fn sample_range(&mut self, (min, max): (i32, i32)) -> i32 {
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let span = (max as i64 - min as i64 + 1).max(1) as u64;
        min + (z % span) as i32
    }
}

impl Default for Weather {
    fn default() -> Self {
        // Vanilla `WeatherData`: starts at 0 so first `advanceWeatherCycle` samples `RAIN_DELAY`/`THUNDER_DELAY`.
        Self {
            clear: 0,
            rain: 0,
            thunder: 0,
            raining: false,
            thundering: false,
            rain_level: 0.0,
            thunder_level: 0.0,
            rng: 0x5EED_CAFE_BABE_1234,
        }
    }
}

pub struct Clock {
    pub paused: bool,
    pub rate: f32,
    /// Fraction of a tick carried over when the rate is not 1.
    pub partial: f64,
}

impl Default for Clock {
    fn default() -> Self {
        Self { paused: false, rate: 1.0, partial: 0.0 }
    }
}

/// Additional `minecraft:world_clock` instances (e.g. `minecraft:the_end`).
#[derive(Clone, Debug)]
pub struct ExtraClock {
    pub total_ticks: i64,
    pub paused: bool,
    pub rate: f32,
    pub partial: f64,
}

impl Default for ExtraClock {
    fn default() -> Self {
        Self { total_ticks: 0, paused: false, rate: 1.0, partial: 0.0 }
    }
}

pub struct TickState {
    pub rate: f32,
    pub frozen: bool,
    pub step_left: i32,
    pub sprint_left: i64,
    /// Vanilla `ServerTickRateManager.scheduledCurrentSprintTicks`.
    pub scheduled_sprint_ticks: i64,
    /// Accumulated sprint work time in nanoseconds (`sprintTimeSpend`).
    pub sprint_time_ns: u64,
    /// Saved frozen state before sprint started (`previousIsFrozen`).
    pub previous_is_frozen: bool,
    /// Start timestamp of the current sprint tick (`sprintTickStartTime`).
    pub sprint_tick_start: Option<Instant>,
    /// Last sprint report `(ticks_per_second, formatted_mspt)` for observability/tests.
    pub last_sprint_report: Option<(i32, String)>,
    /// Recent tick durations in ms (for the percentiles of `/tick query`).
    pub samples: std::collections::VecDeque<f64>,
}

impl Default for TickState {
    fn default() -> Self {
        Self {
            rate: 20.0,
            frozen: false,
            step_left: 0,
            sprint_left: 0,
            scheduled_sprint_ticks: 0,
            sprint_time_ns: 0,
            previous_is_frozen: false,
            sprint_tick_start: None,
            last_sprint_report: None,
            samples: std::collections::VecDeque::from(vec![0.0; 100]),
        }
    }
}

/// `LevelData.RespawnData` of one player (`/spawnpoint`, bed, or respawn anchor).
#[derive(Clone, Copy, Debug)]
pub struct Respawn {
    pub dim: rine_world::DimensionId,
    pub pos: [i32; 3],
    pub yaw: f32,
    pub pitch: f32,
    /// `forced`: used even without a bed or anchor (`/spawnpoint`).
    pub forced: bool,
}

/// World border, weather, clock, forced chunks, tick rate, difficulty and
/// per-player spawn points.
#[derive(Default)]
pub struct State {
    pub border: Border,
    pub nether_border: Border,
    pub end_border: Border,
    pub weather: Weather,
    pub clock: Clock,
    /// Per-clock state for non-overworld `minecraft:world_clock` entries (e.g. `minecraft:the_end`).
    pub extra_clocks: AHashMap<String, ExtraClock>,
    pub tick: TickState,
    /// Per-dimension forced chunks, packed (`ChunkPos::pack`), sorted like the vanilla list.
    pub forced: AHashMap<DimensionId, BTreeSet<i64>>,
    /// Difficulty id (0..=3). None = normal, the value the join packet sends.
    pub difficulty: Option<u8>,
    /// Vanilla `PrimaryLevelData.difficultyLocked` (`ClientboundChangeDifficultyPacket.locked`).
    pub difficulty_locked: bool,
    /// Vanilla `LevelSettings.hardcore` (forces Hard difficulty + Spectator on death).
    pub hardcore: bool,
    /// World spawn rotation: [yaw, pitch].
    pub spawn_rot: [f32; 2],
    /// World spawn dimension (`LevelData.RespawnData.dimension`, default Overworld).
    pub spawn_dim: DimensionId,
    /// Vanilla 26.3 `PrimaryLevelData` extras (`ServerBrands`, `WasModded`, `initialized`, `DataPacks`).
    pub primary_extras: rine_world::level::PrimaryLevelExtras,
    /// Tracks whether `GameRules.LOCATOR_BAR` was active on the previous tick.
    pub locator_bar_enabled: bool,
    /// Map index & saved maps (`maps/last_id.dat`, `maps/<id>.dat`).
    pub maps: MapStore,
    /// Wandering trader spawner state (`data/minecraft/wandering_trader.dat`).
    pub trader: WanderingTraderState,
}

impl State {
    #[inline]
    pub fn border_of(&self, dim: DimensionId) -> &Border {
        match dim {
            DimensionId::Overworld => &self.border,
            DimensionId::Nether => &self.nether_border,
            DimensionId::End => &self.end_border,
        }
    }

    #[inline]
    pub fn border_for(&self, dim: DimensionId) -> &Border {
        self.border_of(dim)
    }

    #[inline]
    pub fn border_of_mut(&mut self, dim: DimensionId) -> &mut Border {
        match dim {
            DimensionId::Overworld => &mut self.border,
            DimensionId::Nether => &mut self.nether_border,
            DimensionId::End => &mut self.end_border,
        }
    }
}

// ---- hooks for the game loop ----------------------------------------------

/// Vanilla `Level.canHaveWeather()`: `hasSkyLight && !hasCeiling && dim != END`.
#[inline]
pub fn dim_can_have_weather(dim: DimensionId) -> bool {
    dim.has_skylight() && !dim.has_ceiling() && dim != DimensionId::End
}

/// Parses a difficulty name (`peaceful`, `easy`, `normal`, `hard`) into `0..=3`.
pub fn parse_difficulty_name(name: &str) -> u8 {
    match name.trim().to_ascii_lowercase().as_str() {
        "peaceful" | "0" => 0,
        "easy" | "1" => 1,
        "hard" | "3" => 3,
        _ => 2,
    }
}

/// Immediately marks all non-peaceful mobs for despawn when difficulty is Peaceful (`Mob.checkDespawn`).
pub fn despawn_peaceful_mobs(g: &mut Game) {
    if difficulty(g) != 0 {
        return;
    }
    for e in &mut g.entities.list {
        if !e.removed && matches!(e.kind, entity::Kind::Mob(_)) && !e.info().peaceful {
            e.removed = true;
        }
    }
}

/// Updates world difficulty (`MinecraftServer.setDifficulty`), enforcing Hardcore and lock rules.
/// Returns `true` if difficulty changed.
pub fn set_difficulty(g: &mut Game, new: u8, ignore_lock: bool) -> bool {
    if g.cs.world.hardcore {
        return false;
    }
    if g.cs.world.difficulty_locked && !ignore_lock {
        return false;
    }
    let new = new.min(3);
    if difficulty(g) == new {
        return false;
    }
    g.cs.world.difficulty = Some(new);
    if new == 0 {
        despawn_peaceful_mobs(g);
    }
    let f = difficulty_frame(g);
    g.broadcast.push(f);
    true
}

/// Locks world difficulty (`MinecraftServer.setDifficultyLocked`).
pub fn set_difficulty_locked(g: &mut Game, locked: bool) {
    if g.cs.world.difficulty_locked == locked {
        return;
    }
    g.cs.world.difficulty_locked = locked;
    let f = difficulty_frame(g);
    g.broadcast.push(f);
}

/// Once per tick: clock, weather, peaceful mob despawn, border lerp end. Replace the
/// `self.day_time += 1` in `do_tick` with this call.
pub fn tick(g: &mut Game) {
    // vanilla order: weather, the sleep block of ServerLevel.tick, then tickTime
    advance_weather(g);
    despawn_peaceful_mobs(g);
    crate::game::sleep::level_tick(g);
    advance_clock(g);
    crate::game::sleep::player_tick(g);
    let now = g.tick;
    g.cs.world.border.tick_lerp(now);
    g.cs.world.nether_border.tick_lerp(now);
    g.cs.world.end_border.tick_lerp(now);
    tick_wandering_trader(g);
}

/// Vanilla `WanderingTraderSpawner.tick`: advances `tick_delay` / `spawn_delay` / `spawn_chance`
/// when `GameRules.SPAWN_WANDERING_TRADERS` is true and attempts spawning a trader + 2 llamas.
pub fn tick_wandering_trader(g: &mut Game) {
    if !g.rules.bool_at(rules::IDX_SPAWN_WANDERING_TRADERS) || !g.cs.world.trader.advance_tick() {
        return;
    }
    // Pick a random Overworld player (`level.getRandomPlayer`).
    let mut ov_pos: Option<[f64; 3]> = None;
    let mut seen = 0i32;
    for p in g.players.iter().flatten() {
        if p.dim == DimensionId::Overworld && !p.dead && p.gamemode != 3 {
            seen += 1;
            if g.cs.world.trader.next_int(seen) == 0 {
                ov_pos = Some(p.pos);
            }
        }
    }
    let Some(base) = ov_pos else { return };
    let (bx, bz) = (base[0].floor() as i32, base[2].floor() as i32);
    let mut spawn_pos = None;
    for _ in 0..10 {
        let tx = bx + g.cs.world.trader.next_int(96) - 48;
        let tz = bz + g.cs.world.trader.next_int(96) - 48;
        if !g.world.is_loaded(tx, tz) {
            continue;
        }
        let ty = g.world.height_motion_blocking(tx, tz);
        if g.world.get_block(tx, ty, tz) == 0 && g.world.get_block(tx, ty + 1, tz) == 0 {
            spawn_pos = Some([tx as f64 + 0.5, ty as f64, tz as f64 + 0.5]);
            break;
        }
    }
    let Some(pos) = spawn_pos else { return };
    let ents = &rine_data::get().entities;
    if let Some(wt_ty) = ents.id("wandering_trader") {
        let eid = entity::spawn_mob_in(g, DimensionId::Overworld, wt_ty as u16, pos);
        if let Some(si) = g.entities.slot_of(eid) {
            let uuid = g.entities.list[si].uuid.as_u128();
            g.cs.world.trader.wandering_trader_id = Some([
                (uuid >> 96) as i32,
                (uuid >> 64) as i32,
                (uuid >> 32) as i32,
                uuid as i32,
            ]);
        }
        if let Some(ll_ty) = ents.id("trader_llama") {
            for dx in [-2.0, 2.0] {
                let _ = entity::spawn_mob_in(g, DimensionId::Overworld, ll_ty as u16, [pos[0] + dx, pos[1], pos[2]]);
            }
        }
        g.cs.world.trader.spawn_chance = 25;
    }
}

/// False while `/tick freeze` holds the game (step and sprint let ticks run).
/// Call before the world phases of `do_tick`; skip them when it returns false.
pub fn tick_should_run(g: &mut Game) -> bool {
    let t = &mut g.cs.world.tick;
    if t.scheduled_sprint_ticks > 0 {
        if t.sprint_left > 0 {
            t.sprint_tick_start = Some(Instant::now());
            t.sprint_left -= 1;
            return true;
        }
        finish_tick_sprint(g);
    }
    let t = &mut g.cs.world.tick;
    if !t.frozen {
        return true;
    }
    if t.step_left > 0 {
        t.step_left -= 1;
        return true;
    }
    false
}

/// Records sprint tick work time at end of `do_tick` (`ServerTickRateManager.endTickWork`),
/// and finishes the sprint immediately once the final scheduled sprint tick completes.
pub fn end_tick_sprint_work(g: &mut Game) {
    let finished = {
        let t = &mut g.cs.world.tick;
        if let Some(start) = t.sprint_tick_start.take() {
            t.sprint_time_ns = t.sprint_time_ns.saturating_add(start.elapsed().as_nanos() as u64);
        }
        t.scheduled_sprint_ticks > 0 && t.sprint_left <= 0
    };
    if finished {
        finish_tick_sprint(g);
    }
}

/// Vanilla `ServerTickRateManager.finishTickSprint`: emits `commands.tick.sprint.report`,
/// restores `previousIsFrozen`, and broadcasts `ClientboundTickingStatePacket`.
fn finish_tick_sprint(g: &mut Game) {
    let (completed, ms_total, fallback_mspt, prev_frozen) = {
        let t = &mut g.cs.world.tick;
        let completed = (t.scheduled_sprint_ticks - t.sprint_left).max(0);
        let ms_total = (t.sprint_time_ns as f64).max(1.0) / 1_000_000.0;
        let fallback_mspt = 1000.0 / t.rate.max(MIN_TICK_RATE) as f64;
        let prev_frozen = t.previous_is_frozen;
        t.scheduled_sprint_ticks = 0;
        t.sprint_time_ns = 0;
        t.sprint_left = 0;
        t.sprint_tick_start = None;
        t.frozen = prev_frozen;
        (completed, ms_total, fallback_mspt, prev_frozen)
    };
    let tps = (1000.0 * completed as f64 / ms_total) as i32;
    let mspt_str = format!("{:.2}", if completed == 0 { fallback_mspt } else { ms_total / completed as f64 });
    g.cs.world.tick.last_sprint_report = Some((tps, mspt_str.clone()));
    let report = Text::tr("commands.tick.sprint.report", vec![lit(tps), lit(mspt_str)]);
    let console = crate::game::cmd::source::Source::console(g);
    crate::game::cmd::feedback::send_success(g, &console, &report, true);
    let _ = prev_frozen;
    let f = ticking_state_frame(g);
    g.broadcast.push(f);
}

/// Time between ticks for the current `/tick rate` (zero during `/tick sprint`).
pub fn tick_interval(g: &Game) -> Duration {
    let t = &g.cs.world.tick;
    if t.sprint_left > 0 {
        return Duration::ZERO;
    }
    if t.frozen {
        return crate::game::TICK;
    }
    Duration::from_secs_f64(1.0 / t.rate.clamp(MIN_TICK_RATE, MAX_TICK_RATE) as f64)
}

/// Target TPS configured by `/tick rate` (default `20.0`, range `1.0..=10000.0`).
#[inline]
pub fn target_tick_rate(g: &Game) -> f64 {
    g.cs.world.tick.rate.clamp(MIN_TICK_RATE, MAX_TICK_RATE) as f64
}

/// Record one tick's duration in ms (for `/tick query` percentiles).
pub fn record_tick_time(g: &mut Game, ms: f64) {
    let s = &mut g.cs.world.tick.samples;
    if s.len() >= 100 {
        s.pop_front();
    }
    s.push_back(ms);
}

/// Current difficulty id (0 peaceful, 1 easy, 2 normal, 3 hard). Hardcore always forces Hard (3).
pub fn difficulty(g: &Game) -> u8 {
    if g.cs.world.hardcore {
        3
    } else {
        g.cs.world.difficulty.unwrap_or(2)
    }
}

/// `ClientboundChangeDifficultyPacket` for the current difficulty and locked state.
pub fn difficulty_frame(g: &Game) -> Bytes {
    let d = difficulty(g) as i32;
    let locked = g.cs.world.difficulty_locked || g.cs.world.hardcore;
    out::frame_packet(rine_protocol::ids::play::C_CHANGE_DIFFICULTY, |b| {
        use rine_protocol::Writer;
        b.w_varint(d);
        b.w_bool(locked);
    })
}

/// `ClientboundSetDefaultSpawnPositionPacket` for the world spawn.
pub fn default_spawn_frame(g: &Game) -> Bytes {
    let p = BlockPos::new(g.spawn[0] as i32, g.spawn[1] as i32, g.spawn[2] as i32);
    let [yaw, pitch] = g.cs.world.spawn_rot;
    let dim_key = g.cs.world.spawn_dim.key();
    out::frame_packet(rine_protocol::ids::play::C_SET_DEFAULT_SPAWN_POSITION, |b| {
        use rine_protocol::Writer;
        b.w_str(dim_key);
        b.w_pos(p);
        b.w_f32(yaw);
        b.w_f32(pitch);
    })
}

fn default_spawn_packet(g: &Game) -> bytes::BytesMut {
    let p = BlockPos::new(g.spawn[0] as i32, g.spawn[1] as i32, g.spawn[2] as i32);
    let [yaw, pitch] = g.cs.world.spawn_rot;
    let dim_key = g.cs.world.spawn_dim.key();
    rine_protocol::frame::packet(rine_protocol::ids::play::C_SET_DEFAULT_SPAWN_POSITION, |b| {
        use rine_protocol::Writer;
        b.w_str(dim_key);
        b.w_pos(p);
        b.w_f32(yaw);
        b.w_f32(pitch);
    })
}

/// Vanilla `ServerLevel.getCurrentDifficultyAt(BlockPos)`: computes regional difficulty
/// using the chunk's `inhabited_time` (`ChunkAccess.getInhabitedTime`).
pub fn local_difficulty_at(g: &Game, dim: DimensionId, pos: BlockPos) -> entity::ai::systems::finalize::DifficultyInstance {
    let local_time = g
        .dim_world(dim)
        .chunks
        .get(&ChunkPos::of_block(pos.x, pos.z))
        .map_or(0, |s| s.chunk.inhabited_time);
    entity::ai::systems::finalize::DifficultyInstance::new(difficulty(g), g.day_time, local_time)
}

/// Vanilla `PlayerSpawnFinder.findSpawn` + `WorldBorder.clampToBounds`: clamps the base spawn
/// position into the dimension's border and spreads within `respawn_radius` when loaded terrain
/// has a safe standing column.
pub fn adjust_spawn_location(g: &Game, dim: DimensionId, base: [i32; 3], respawn_radius: i32, nonce: u64) -> [f64; 3] {
    let border = g.cs.world.border_of(dim);
    let now = g.tick;
    let (cx, cz) = border.clamp_to_bounds(base[0] as f64, base[2] as f64, now);
    let (bx, by, bz) = (cx.floor() as i32, base[1], cz.floor() as i32);
    let mut radius = respawn_radius.max(0);
    let dist_to_border = border.distance_to_border(bx as f64 + 0.5, bz as f64 + 0.5, now).floor() as i32;
    if dist_to_border < radius {
        radius = dist_to_border.max(0);
    }
    if radius <= 0 || g.shared.config.gamemode.eq_ignore_ascii_case("adventure") {
        return [bx as f64 + 0.5, by as f64, bz as f64 + 0.5];
    }
    let side = (radius as i64) * 2 + 1;
    let area = (side * side).min(1024) as u64;
    let coprime: u64 = if area <= 16 { (area - 1).max(1) } else { 17 };
    let mut hash = nonce.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ g.tick.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    hash ^= hash >> 30;
    let offset = hash % area;
    let w = g.dim_world(dim);
    let bdata = &rine_data::get().blocks;
    for i in 0..area.min(64) {
        let val = ((offset + coprime * i) % area) as i64;
        let tx = bx + (val % side) as i32 - radius;
        let tz = bz + (val / side) as i32 - radius;
        if !border.is_within_bounds(tx as f64 + 0.5, tz as f64 + 0.5, 0.3, now) {
            continue;
        }
        let Some(slot) = w.chunks.get(&ChunkPos::of_block(tx, tz)) else { continue };
        let (lx, lz) = ((tx & 15) as usize, (tz & 15) as usize);
        if let Some(y) = rine_world::gen::level_respawn_pos_in_chunk(&slot.chunk, lx, lz, bdata) {
            let s1 = slot.chunk.get(lx as i32, y, lz as i32);
            let s2 = slot.chunk.get(lx as i32, y + 1, lz as i32);
            let no_coll = bdata.state(s1).shape == 0 && bdata.state(s2).shape == 0
                && !bdata.has(s1, rine_data::blocks::flag::WATER | rine_data::blocks::flag::LAVA)
                && !bdata.has(s2, rine_data::blocks::flag::WATER | rine_data::blocks::flag::LAVA);
            if no_coll {
                return [tx as f64 + 0.5, y as f64, tz as f64 + 0.5];
            }
        }
    }
    [bx as f64 + 0.5, by as f64, bz as f64 + 0.5]
}

/// Vanilla `ServerCommonPacketListenerImpl.keepConnectionAlive`: wall-clock `Instant`
/// Play keepalive polling across all online players (immune to `/tick rate` and `/tick freeze`).
pub fn tick_keep_alives(g: &mut Game) {
    let now = g.tick_started;
    let mut timed_out: Vec<usize> = Vec::new();
    for p in g.players.iter_mut().flatten() {
        match p.keep_alive.poll(now) {
            crate::net::KeepAliveAction::None => {}
            crate::net::KeepAliveAction::Send(id) => {
                p.send(out::keep_alive(id));
            }
            crate::net::KeepAliveAction::Timeout => {
                timed_out.push(p.slot);
            }
        }
    }
    for slot in timed_out {
        super::players::disconnect(g, slot, &Text::key("disconnect.timeout"));
    }
}

/// `ClientboundTickingStatePacket` (rate and frozen flag).
pub fn ticking_state_frame(g: &Game) -> Bytes {
    let t = &g.cs.world.tick;
    let (rate, frozen) = (t.rate, t.frozen);
    out::frame_packet(rine_protocol::ids::play::C_TICKING_STATE, |b| {
        use rine_protocol::Writer;
        b.w_f32(rate);
        b.w_bool(frozen);
    })
}

/// `ClientboundTickingStepPacket` (current remaining frozen step ticks).
pub fn ticking_step_frame(g: &Game) -> Bytes {
    let steps = g.cs.world.tick.step_left.max(0);
    out::frame_packet(rine_protocol::ids::play::C_TICKING_STEP, |b| {
        use rine_protocol::Writer;
        b.w_varint(steps);
    })
}

/// Whether a chunk in `dim` is forced (never unloaded).
pub fn is_forced_in(g: &Game, dim: DimensionId, pos: ChunkPos) -> bool {
    g.cs.world.forced.get(&dim).is_some_and(|set| set.contains(&pos.pack()))
}

/// Whether an Overworld chunk is forced (backwards-compatible wrapper).
pub fn is_forced(g: &Game, pos: ChunkPos) -> bool {
    is_forced_in(g, DimensionId::Overworld, pos)
}

/// Spawn point set by `/spawnpoint` for a player, if any.
pub fn respawn_point(g: &Game, uuid: Uuid) -> Option<Respawn> {
    g.players.iter().flatten().find(|p| p.uuid == uuid).and_then(|p| p.respawn)
}

/// Join packets for the world border and weather. Call from `Game::join`
/// in place of the inline border packet.
pub fn on_join(g: &mut Game, slot: usize) {
    sync_border_to(g, slot);
    if g.cs.world.weather.raining
        && g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| dim_can_have_weather(p.dim))
    {
        sync_weather_to(g, slot);
    }
}

pub fn sync_border_to(g: &mut Game, slot: usize) {
    let Some(dim) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.dim) else { return };
    let init = init_border_packet_for(g, dim);
    if let Some(p) = g.player(slot) {
        p.send(init);
    }
}

fn broadcast_border_dim(g: &mut Game, dim: DimensionId, f: Bytes) {
    for p in g.players.iter_mut().flatten() {
        if p.dim == dim {
            p.out.push(f.clone());
        }
    }
}

/// Vanilla `PlayerList.sendLevelInfo`: `START_RAINING = 1`, `STOP_RAINING = 2`.
pub fn sync_weather_to(g: &mut Game, slot: usize) {
    let (raining, rain, thunder) = (g.cs.world.weather.raining, g.cs.world.weather.rain_level, g.cs.world.weather.thunder_level);
    let Some(p) = g.player(slot) else { return };
    if raining {
        p.send(out::game_event(1, 0.0)); // ClientboundGameEventPacket.START_RAINING = 1
        p.send(out::game_event(7, rain));
        p.send(out::game_event(8, thunder));
    } else {
        p.send(out::game_event(2, 0.0)); // ClientboundGameEventPacket.STOP_RAINING = 2
        p.send(out::game_event(7, 0.0));
        p.send(out::game_event(8, 0.0));
    }
}

fn init_border_packet_for(g: &Game, dim: DimensionId) -> BytesMut {
    let now = g.tick;
    let b = g.cs.world.border_of(dim);
    let (x, z) = (b.center[0], b.center[1]);
    let old = b.size_at(now);
    let new = b.target();
    let lerp = b.remaining(now);
    let (abs, wb, wt) = (b.absolute_max, b.warning_blocks, b.warning_time);
    rine_protocol::frame::packet(rine_protocol::ids::play::C_INITIALIZE_BORDER, |w| {
        use rine_protocol::Writer;
        w.w_f64(x);
        w.w_f64(z);
        w.w_f64(old);
        w.w_f64(new);
        w.w_varlong(lerp);
        w.w_varint(abs);
        w.w_varint(wb);
        w.w_varint(wt);
    })
}

/// Returns `(total_ticks, effective_rate)` for `dim`'s default world clock.
pub fn dim_clock_state(g: &Game, dim: DimensionId) -> (i64, f32) {
    let advance = g.rules.bool_at(rules::IDX_ADVANCE_TIME);
    match dim.default_clock_key() {
        Some(CLOCK) | None => {
            let c = &g.cs.world.clock;
            let rate = if !advance || c.paused { 0.0 } else { c.rate };
            (g.day_time, rate)
        }
        Some(key) => match g.cs.world.extra_clocks.get(key) {
            Some(c) => {
                let rate = if !advance || c.paused { 0.0 } else { c.rate };
                (c.total_ticks, rate)
            }
            None => (0, if advance { 1.0 } else { 0.0 }),
        },
    }
}

fn advance_clock(g: &mut Game) {
    if !g.rules.bool_at(rules::IDX_ADVANCE_TIME) {
        return;
    }
    if !g.cs.world.clock.paused {
        let c = &mut g.cs.world.clock;
        c.partial += c.rate as f64;
        let whole = c.partial.floor();
        c.partial -= whole;
        g.day_time += whole as i64;
    }
    for c in g.cs.world.extra_clocks.values_mut() {
        if !c.paused {
            c.partial += c.rate as f64;
            let whole = c.partial.floor();
            c.partial -= whole;
            c.total_ticks += whole as i64;
        }
    }
}

pub fn broadcast_clock(g: &mut Game) {
    broadcast_clock_for(g, CLOCK);
}

fn broadcast_clock_for(g: &mut Game, clock_key: &str) {
    let advance = g.rules.bool_at(rules::IDX_ADVANCE_TIME);
    let (ticks, rate, ids): (i64, f32, Vec<u32>) = if clock_key == CLOCK {
        let c = &g.cs.world.clock;
        let r = if !advance || c.paused { 0.0 } else { c.rate };
        (g.day_time, r, g.clock_ids.clone())
    } else {
        let id = rine_data::get().registries.synced("minecraft:world_clock").id(clock_key);
        let c = g.cs.world.extra_clocks.get(clock_key);
        let ticks = c.map_or(0, |v| v.total_ticks);
        let paused = c.is_some_and(|v| v.paused);
        let raw_rate = c.map_or(1.0, |v| v.rate);
        let r = if !advance || paused { 0.0 } else { raw_rate };
        (ticks, r, id.into_iter().collect())
    };
    if !ids.is_empty() {
        let f = out::frame(out::set_time(g.tick as i64, ticks, &ids, rate));
        g.broadcast.push(f);
    }
}

/// Sends a pre-encoded weather `C_GAME_EVENT` frame only to players in dimensions that can have weather.
fn broadcast_weather_frame(g: &mut Game, f: Bytes) {
    for p in g.players.iter_mut().flatten() {
        if dim_can_have_weather(p.dim) {
            p.out.push(f.clone());
        }
    }
}

/// `ServerLevel.advanceWeatherCycle`, client updates sent only to dimensions with weather.
fn advance_weather(g: &mut Game) {
    let advance = g.rules.bool_at(rules::IDX_ADVANCE_WEATHER);
    let w = &mut g.cs.world.weather;
    let was_raining = w.raining;
    if advance {
        if w.clear > 0 {
            w.clear -= 1;
            w.thunder = if w.thundering { 0 } else { 1 };
            w.rain = if w.raining { 0 } else { 1 };
            w.thundering = false;
            w.raining = false;
        } else {
            if w.thunder > 0 {
                w.thunder -= 1;
                if w.thunder == 0 {
                    w.thundering = !w.thundering;
                }
            } else if w.thundering {
                w.thunder = w.sample_range(THUNDER_DURATION);
            } else {
                w.thunder = w.sample_range(THUNDER_DELAY);
            }
            if w.rain > 0 {
                w.rain -= 1;
                if w.rain == 0 {
                    w.raining = !w.raining;
                }
            } else if w.raining {
                w.rain = w.sample_range(RAIN_DURATION);
            } else {
                w.rain = w.sample_range(RAIN_DELAY);
            }
        }
    }
    let old_thunder = w.thunder_level;
    w.thunder_level = (w.thunder_level + if w.thundering { 0.01 } else { -0.01 }).clamp(0.0, 1.0);
    let old_rain = w.rain_level;
    w.rain_level = (w.rain_level + if w.raining { 0.01 } else { -0.01 }).clamp(0.0, 1.0);
    let (rain_level, thunder_level, raining) = (w.rain_level, w.thunder_level, w.raining);

    if old_rain != rain_level {
        broadcast_weather_frame(g, out::frame(out::game_event(7, rain_level)));
    }
    if old_thunder != thunder_level {
        broadcast_weather_frame(g, out::frame(out::game_event(8, thunder_level)));
    }
    if was_raining != raining {
        // Matches `ServerLevel.java:1301-1305`: stopping sends STOP_RAINING (2), starting sends START_RAINING (1).
        let ev = if was_raining { 2 } else { 1 };
        broadcast_weather_frame(g, out::frame(out::game_event(ev, 0.0)));
    }
}

pub fn spawn_lightning_bolt(g: &mut Game, dim: rine_world::DimensionId, pos: [f64; 3], visual_only: bool) -> i32 {
    let ty = rine_data::get().entities.id("lightning_bolt").map_or(0, |v| v as u16);
    let eid = entity::spawn_mob_in(g, dim, ty, pos);
    if let Some(si) = g.entities.slot_of(eid) {
        if let entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::LightningBolt { visual_only: vo, .. }) = &mut g.entities.list[si].kind {
            *vo = visual_only;
        }
    }
    eid
}

/// Vanilla `ServerLevel.findLightningTargetAround`: prefers sky-exposed lightning rods
/// within 128 blocks, else an exposed alive `LivingEntity` in the 3-block column, else `MOTION_BLOCKING`.
fn find_lightning_target_around(g: &Game, pos: BlockPos, rng: &mut u64) -> BlockPos {
    let min_y = rine_world::DimensionId::Overworld.min_y();
    let max_y = rine_world::DimensionId::Overworld.max_y();
    let mut center = BlockPos::new(pos.x, g.world.height_motion_blocking(pos.x, pos.z), pos.z);
    if let Some(rod_above) = g.world.find_lightning_rod(center) {
        return rod_above;
    }
    let min_x = center.x as f64 - 3.0;
    let max_x = center.x as f64 + 4.0;
    let min_yb = center.y as f64 - 3.0;
    let max_yb = max_y as f64 + 5.0;
    let min_z = center.z as f64 - 3.0;
    let max_z = center.z as f64 + 4.0;
    let mut candidates: Vec<BlockPos> = Vec::new();
    for e in &g.entities.list {
        if e.removed || e.dim != rine_world::DimensionId::Overworld {
            continue;
        }
        let entity::Kind::Mob(m) = &e.kind else { continue };
        if m.dead {
            continue;
        }
        let info = e.info();
        let hw = f64::from(info.width) * 0.5;
        let h = f64::from(info.height);
        if e.pos[0] + hw >= min_x
            && e.pos[0] - hw <= max_x
            && e.pos[1] + h >= min_yb
            && e.pos[1] <= max_yb
            && e.pos[2] + hw >= min_z
            && e.pos[2] - hw <= max_z
        {
            let bp = BlockPos::new(e.pos[0].floor() as i32, e.pos[1].floor() as i32, e.pos[2].floor() as i32);
            if g.world.can_see_sky(bp) {
                candidates.push(bp);
            }
        }
    }
    for p in g.players.iter().flatten() {
        if p.dead || p.gamemode == 3 || p.dim != rine_world::DimensionId::Overworld {
            continue;
        }
        if p.pos[0] + 0.3 >= min_x
            && p.pos[0] - 0.3 <= max_x
            && p.pos[1] + 1.8 >= min_yb
            && p.pos[1] <= max_yb
            && p.pos[2] + 0.3 >= min_z
            && p.pos[2] - 0.3 <= max_z
        {
            let bp = BlockPos::new(p.pos[0].floor() as i32, p.pos[1].floor() as i32, p.pos[2].floor() as i32);
            if g.world.can_see_sky(bp) {
                candidates.push(bp);
            }
        }
    }
    if !candidates.is_empty() {
        let idx = entity::ai::mobs::next_int(rng, candidates.len() as i32) as usize;
        return candidates[idx];
    }
    if center.y == min_y - 1 {
        center.y += 2;
    }
    center
}

/// Vanilla `ServerLevel.tickThunder` across Overworld spawning chunks (radius 8).
pub fn tick_thunder(g: &mut Game) {
    if !g.cs.world.weather.is_raining() || !g.cs.world.weather.is_thundering() {
        return;
    }
    let mut sc = std::mem::take(&mut g.entities.spawn_near_scratch);
    sc.player_chunks.clear();
    sc.pc_vec.clear();
    for p in g.players.iter().flatten() {
        if p.dim == rine_world::DimensionId::Overworld && p.gamemode != 3 {
            let pc = p.chunk();
            if sc.player_chunks.insert(pc) {
                sc.pc_vec.push(pc);
            }
        }
    }
    if sc.pc_vec.is_empty() {
        g.entities.spawn_near_scratch = sc;
        return;
    }
    let mut chunks = std::mem::take(&mut g.entities.spawn_chunks);
    chunks.clear();
    entity::collect_chunks_near_players(&g.world, 8, &mut sc, |cp| chunks.push(cp));
    g.entities.spawn_near_scratch = sc;

    let mut rng = (g.tick.wrapping_add(1)).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xA076_1D64_78BD_642F;
    let spawn_mobs = g.rules.bool("spawn_mobs");
    let mut strikes: Vec<(BlockPos, bool)> = Vec::new();
    for &cp in &chunks {
        if entity::ai::mobs::next_int(&mut rng, 100_000) != 0 {
            continue;
        }
        let rx = cp.x * 16 + entity::ai::mobs::next_int(&mut rng, 16);
        let rz = cp.z * 16 + entity::ai::mobs::next_int(&mut rng, 16);
        let target = find_lightning_target_around(g, BlockPos::new(rx, 0, rz), &mut rng);
        if !g.world.is_raining_at(target, true) {
            continue;
        }
        let diff = local_difficulty_at(g, DimensionId::Overworld, target);
        let below_st = g.world.get_block(target.x, target.y - 1, target.z);
        let is_trap = spawn_mobs
            && entity::ai::mobs::next_f64(&mut rng) < f64::from(diff.effective) * 0.01
            && !crate::game::redstone::data::is_lightning_rod(below_st);
        strikes.push((target, is_trap));
    }
    g.entities.spawn_chunks = chunks;

    if !strikes.is_empty() {
        let sk_horse_ty = rine_data::get().entities.id("skeleton_horse").map(|v| v as u16);
        for (target, is_trap) in strikes {
            if is_trap {
                if let Some(hty) = sk_horse_ty {
                    let eid = entity::spawn_mob(g, hty, [target.x as f64, target.y as f64, target.z as f64]);
                    if let Some(si) = g.entities.slot_of(eid) {
                        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
                            m.skeleton_trap = true;
                            m.baby_age = 0;
                        }
                    }
                }
            }
            spawn_lightning_bolt(
                g,
                rine_world::DimensionId::Overworld,
                [target.x as f64 + 0.5, target.y as f64, target.z as f64 + 0.5],
                is_trap,
            );
        }
    }
}

// ---- formatting helpers ---------------------------------------------------

fn fmt_secs(ticks: i64) -> String {
    format!("{:.2}", ticks as f64 / 20.0)
}

/// `TimeCommand.wrapTime`: `ticks % 2147483647` as an int.
fn wrap_time(t: i64) -> i32 {
    (t % 2147483647) as i32
}

/// `ChunkPos.toString()`.
fn chunk_str(x: i32, z: i32) -> String {
    format!("[{x}, {z}]")
}

/// `Mth.wrapDegrees(float)`.
fn wrap_degrees(v: f32) -> f32 {
    let mut f = v % 360.0;
    if f >= 180.0 {
        f -= 360.0;
    }
    if f < -180.0 {
        f += 360.0;
    }
    f
}

fn path_tokens(x: &Ctx) -> Vec<&'static str> {
    x.path().split(' ').collect()
}

// ---- /time ----------------------------------------------------------------

fn resolve_clock_key(x: &Ctx, of: bool) -> CmdResult<String> {
    if of {
        let id = x.id("clock")?;
        if rine_data::get().registries.synced("minecraft:world_clock").id(id).is_none() {
            return Err(CmdError::tr("argument.resource.not_found", vec![lit(id), lit("minecraft:world_clock")]));
        }
        Ok(id.to_string())
    } else {
        let dim = x.src.dim_id();
        match dim.default_clock_key() {
            Some(k) => Ok(k.to_string()),
            None => Err(CmdError::tr("commands.time.no_default_clock", vec![lit(dim.dim_type_key())])),
        }
    }
}

fn clock_total_ticks(g: &Game, clock_key: &str) -> i64 {
    if clock_key == CLOCK {
        g.day_time
    } else {
        g.cs.world.extra_clocks.get(clock_key).map_or(0, |c| c.total_ticks)
    }
}

fn time_cmd(x: &mut Ctx) -> CmdResult<i32> {
    let toks = path_tokens(x);
    let of = toks.get(1) == Some(&"of");
    let i = if of { 3 } else { 1 };
    let sub = toks[i];
    if !of && sub == "query" && toks.get(i + 1).copied() == Some("gametime") {
        let t = x.g.tick as i64;
        x.success(Text::tr("commands.time.query.gametime", vec![lit(t)]), false);
        return Ok(wrap_time(t));
    }
    let clock_key = resolve_clock_key(x, of)?;
    match sub {
        "set" => {
            if toks[i + 1] == "time" {
                let t = x.int("time")? as i64;
                time_set_total(x, &clock_key, t)
            } else {
                let id = x.id("timemarker")?.to_string();
                time_set_marker(x, &clock_key, &id)
            }
        }
        "add" => {
            let t = x.int("time")? as i64;
            let g = &mut *x.g;
            let total = if clock_key == CLOCK {
                g.day_time = (g.day_time + t).max(0);
                g.day_time
            } else {
                let c = g.cs.world.extra_clocks.entry(clock_key.clone()).or_default();
                c.total_ticks = (c.total_ticks + t).max(0);
                c.total_ticks
            };
            broadcast_clock_for(g, &clock_key);
            x.success(Text::tr("commands.time.set.absolute", vec![lit(&clock_key), lit(total)]), true);
            Ok(wrap_time(total))
        }
        "pause" | "resume" => {
            let paused = sub == "pause";
            let g = &mut *x.g;
            let cur_paused = if clock_key == CLOCK {
                g.cs.world.clock.paused
            } else {
                g.cs.world.extra_clocks.get(&clock_key).is_some_and(|c| c.paused)
            };
            if cur_paused == paused {
                let key = if paused { "commands.time.pause.already_paused" } else { "commands.time.pause.already_running" };
                return Err(CmdError::tr(key, vec![lit(&clock_key)]));
            }
            if clock_key == CLOCK {
                g.cs.world.clock.paused = paused;
            } else {
                g.cs.world.extra_clocks.entry(clock_key.clone()).or_default().paused = paused;
            }
            broadcast_clock_for(g, &clock_key);
            let key = if paused { "commands.time.pause" } else { "commands.time.resume" };
            x.success(Text::tr(key, vec![lit(&clock_key)]), true);
            Ok(1)
        }
        "rate" => {
            let rate = x.float("rate")?;
            let g = &mut *x.g;
            let cur_rate = if clock_key == CLOCK {
                g.cs.world.clock.rate
            } else {
                g.cs.world.extra_clocks.get(&clock_key).map_or(1.0, |c| c.rate)
            };
            if cur_rate == rate {
                return Err(CmdError::tr("commands.time.rate.already_same", vec![lit(&clock_key), lit(java_float(rate))]));
            }
            if clock_key == CLOCK {
                g.cs.world.clock.rate = rate;
            } else {
                g.cs.world.extra_clocks.entry(clock_key.clone()).or_default().rate = rate;
            }
            broadcast_clock_for(g, &clock_key);
            x.success(Text::tr("commands.time.rate", vec![lit(&clock_key), lit(java_float(rate))]), true);
            Ok(1)
        }
        _ => {
            // query
            match toks.get(i + 1).copied() {
                Some("gametime") => {
                    let t = x.g.tick as i64;
                    x.success(Text::tr("commands.time.query.gametime", vec![lit(t)]), false);
                    Ok(wrap_time(t))
                }
                Some("time") => {
                    let t = clock_total_ticks(x.g, &clock_key);
                    x.success(Text::tr("commands.time.query.absolute", vec![lit(&clock_key), lit(t)]), false);
                    Ok(wrap_time(t))
                }
                _ => {
                    let id = x.id("timeline")?.to_string();
                    let (tl_clock, period) = timeline_info(&id)?;
                    if tl_clock != clock_key {
                        return Err(CmdError::tr("commands.time.wrong_timeline_for_clock", vec![lit(&id), lit(&clock_key)]));
                    }
                    let day = clock_total_ticks(x.g, &clock_key);
                    if toks.get(i + 3) == Some(&"repetition") {
                        let reps = period.map(|p| day.div_euclid(p)).unwrap_or(0);
                        x.success(Text::tr("commands.time.query.timeline.repetitions", vec![lit(&id), lit(reps)]), false);
                        Ok(wrap_time(reps))
                    } else {
                        let cur = period.map(|p| day.rem_euclid(p)).unwrap_or(day);
                        x.success(Text::tr("commands.time.query.timeline", vec![lit(&id), lit(cur)]), false);
                        Ok(wrap_time(cur))
                    }
                }
            }
        }
    }
}

/// `(clock_id, period)` of a vanilla timeline (`None` = not periodic); unknown ids fail.
fn timeline_info(id: &str) -> CmdResult<(&'static str, Option<i64>)> {
    match id {
        "minecraft:day" => Ok((CLOCK, Some(DAY_PERIOD))),
        "minecraft:moon" => Ok((CLOCK, Some(192_000))),
        "minecraft:villager_schedule" => Ok((CLOCK, Some(DAY_PERIOD))),
        "minecraft:early_game" => Ok((CLOCK, None)),
        _ => Err(CmdError::tr("argument.resource.not_found", vec![lit(id), lit("minecraft:timeline")])),
    }
}

/// `TimeCommand.setTotalTicks`.
fn time_set_total(x: &mut Ctx, clock_key: &str, t: i64) -> CmdResult<i32> {
    let g = &mut *x.g;
    let cur = clock_total_ticks(g, clock_key);
    if cur == t {
        return Err(CmdError::tr("commands.time.set.already_at_time", vec![lit(clock_key), lit(t)]));
    }
    if clock_key == CLOCK {
        g.day_time = t;
        g.cs.world.clock.partial = 0.0;
    } else {
        let c = g.cs.world.extra_clocks.entry(clock_key.to_string()).or_default();
        c.total_ticks = t;
        c.partial = 0.0;
    }
    broadcast_clock_for(g, clock_key);
    x.success(Text::tr("commands.time.set.absolute", vec![lit(clock_key), lit(t)]), true);
    Ok(wrap_time(t))
}

/// `TimeCommand.setTimeToTimeMarker`: next occurrence of the marker in the
/// day period (approximation of `ClockTimeMarker.resolveTimeToMoveTo`).
fn time_set_marker(x: &mut Ctx, clock_key: &str, id: &str) -> CmdResult<i32> {
    if clock_key != CLOCK {
        return Err(CmdError::tr("commands.time.no_time_marker_found", vec![lit(id), lit(clock_key)]));
    }
    let Some(&(_, ticks)) = MARKERS.iter().find(|(n, _)| *n == id) else {
        return Err(CmdError::tr("commands.time.no_time_marker_found", vec![lit(id), lit(clock_key)]));
    };
    let g = &mut *x.g;
    let cur = g.day_time;
    let delta = (ticks as i64 - cur.rem_euclid(DAY_PERIOD)).rem_euclid(DAY_PERIOD);
    if delta == 0 {
        return Err(CmdError::tr("commands.time.set.already_at_time_marker", vec![lit(clock_key), lit(id)]));
    }
    g.day_time = cur + delta;
    g.cs.world.clock.partial = 0.0;
    broadcast_clock_for(g, clock_key);
    x.success(Text::tr("commands.time.set.time_marker", vec![lit(clock_key), lit(id)]), true);
    Ok(wrap_time(x.g.day_time))
}

// ---- /weather -------------------------------------------------------------

fn weather_cmd(x: &mut Ctx) -> CmdResult<i32> {
    let toks = path_tokens(x);
    let input = if x.has("duration") { x.int("duration")? } else { -1 };
    let w = &mut x.g.cs.world.weather;
    let (key, clear, rain, raining, thundering) = match toks[1] {
        "clear" => ("commands.weather.set.clear", if input == -1 { w.sample_range(RAIN_DELAY) } else { input }, 0, false, false),
        "rain" => ("commands.weather.set.rain", 0, if input == -1 { w.sample_range(RAIN_DURATION) } else { input }, true, false),
        _ => ("commands.weather.set.thunder", 0, if input == -1 { w.sample_range(THUNDER_DURATION) } else { input }, true, true),
    };
    if crate::game::plugins::emit_weather_change(x.g.plugins.as_ref(), x.src.dim_id(), raining, thundering) {
        return Ok(0);
    }
    let w = &mut x.g.cs.world.weather;
    w.clear = clear;
    w.rain = rain;
    w.thunder = rain;
    w.raining = raining;
    w.thundering = thundering;
    x.success(Text::tr(key, vec![]), true);
    Ok(input)
}

// ---- /worldborder ---------------------------------------------------------

fn worldborder_cmd(x: &mut Ctx) -> CmdResult<i32> {
    let toks = path_tokens(x);
    let now = x.g.tick;
    let dim = x.src.dim_id();
    match toks[1] {
        "get" => {
            let size = x.g.cs.world.border_of(dim).size_at(now);
            x.success(Text::tr("commands.worldborder.get", vec![lit(format!("{size:.0}"))]), false);
            Ok((size + 0.5).floor() as i32)
        }
        "add" => {
            let dist = x.double("distance")?;
            let cur = x.g.cs.world.border_of(dim).size_at(now);
            let ticks = if toks.len() > 3 { x.g.cs.world.border_of(dim).remaining(now) + x.int("time")? as i64 } else { 0 };
            set_size(x, dim, cur + dist, ticks)
        }
        "set" => {
            let dist = x.double("distance")?;
            let ticks = if toks.len() > 3 { x.int("time")? as i64 } else { 0 };
            set_size(x, dim, dist, ticks)
        }
        "center" => {
            let [cx, cz] = x.vec2("pos")?;
            let (cx, cz) = (cx as f64, cz as f64);
            let b = x.g.cs.world.border_of_mut(dim);
            if b.center[0] == cx && b.center[1] == cz {
                return Err(CmdError::key("commands.worldborder.center.failed"));
            }
            if cx.abs() > BORDER_LIMIT || cz.abs() > BORDER_LIMIT {
                return Err(CmdError::tr("commands.worldborder.set.failed.far", vec![lit(java_double(BORDER_LIMIT))]));
            }
            b.center = [cx, cz];
            broadcast_border_dim(x.g, dim, out::frame(border_center_packet(cx, cz)));
            x.success(Text::tr("commands.worldborder.center.success", vec![lit(format!("{cx:.2}")), lit(format!("{cz:.2}"))]), true);
            Ok(0)
        }
        "damage" => {
            if toks[2] == "amount" {
                let v = x.float("damagePerBlock")?;
                let b = x.g.cs.world.border_of_mut(dim);
                if b.damage_per_block == v {
                    return Err(CmdError::key("commands.worldborder.damage.amount.failed"));
                }
                b.damage_per_block = v;
                x.success(Text::tr("commands.worldborder.damage.amount.success", vec![lit(format!("{v:.2}"))]), true);
                Ok(v as i32)
            } else {
                let v = x.float("distance")?;
                let b = x.g.cs.world.border_of_mut(dim);
                if b.safe_zone == v {
                    return Err(CmdError::key("commands.worldborder.damage.buffer.failed"));
                }
                b.safe_zone = v;
                x.success(Text::tr("commands.worldborder.damage.buffer.success", vec![lit(format!("{v:.2}"))]), true);
                Ok(v as i32)
            }
        }
        _ => {
            // warning
            if toks[2] == "distance" {
                let d = x.int("distance")?;
                let b = x.g.cs.world.border_of_mut(dim);
                if b.warning_blocks == d {
                    return Err(CmdError::key("commands.worldborder.warning.distance.failed"));
                }
                b.warning_blocks = d;
                broadcast_border_dim(x.g, dim, out::frame(int_packet(C_SET_BORDER_WARNING_DISTANCE, d)));
                x.success(Text::tr("commands.worldborder.warning.distance.success", vec![lit(d)]), true);
                Ok(d)
            } else {
                let t = x.int("time")?;
                let b = x.g.cs.world.border_of_mut(dim);
                if b.warning_time == t {
                    return Err(CmdError::key("commands.worldborder.warning.time.failed"));
                }
                b.warning_time = t;
                broadcast_border_dim(x.g, dim, out::frame(int_packet(C_SET_BORDER_WARNING_DELAY, t)));
                x.success(Text::tr("commands.worldborder.warning.time.success", vec![lit(fmt_secs(t as i64))]), true);
                Ok(t)
            }
        }
    }
}

/// `WorldBorderCommand.setSize`.
fn set_size(x: &mut Ctx, dim: DimensionId, distance: f64, ticks: i64) -> CmdResult<i32> {
    let now = x.g.tick;
    let current = x.g.cs.world.border_of(dim).size_at(now);
    if current == distance {
        return Err(CmdError::key("commands.worldborder.set.failed.nochange"));
    }
    if distance < 1.0 {
        return Err(CmdError::key("commands.worldborder.set.failed.small"));
    }
    if distance > MAX_WORLD_BORDER as f64 {
        return Err(CmdError::tr("commands.worldborder.set.failed.big", vec![lit(java_float(MAX_WORLD_BORDER))]));
    }
    let formatted = format!("{distance:.1}");
    if ticks > 0 {
        x.g.cs.world.border_of_mut(dim).lerp = Some((current, distance, now, ticks));
        broadcast_border_dim(x.g, dim, out::frame(lerp_packet(current, distance, ticks)));
        let key = if distance > current { "commands.worldborder.set.grow" } else { "commands.worldborder.set.shrink" };
        x.success(Text::tr(key, vec![lit(formatted), lit(fmt_secs(ticks))]), true);
    } else {
        let b = x.g.cs.world.border_of_mut(dim);
        b.size = distance;
        b.lerp = None;
        broadcast_border_dim(x.g, dim, out::frame(size_packet(distance)));
        x.success(Text::tr("commands.worldborder.set.immediate", vec![lit(formatted)]), true);
    }
    Ok((distance - current) as i32)
}

fn border_center_packet(x: f64, z: f64) -> BytesMut {
    rine_protocol::frame::packet(C_SET_BORDER_CENTER, |b| {
        use rine_protocol::Writer;
        b.w_f64(x);
        b.w_f64(z);
    })
}

fn lerp_packet(from: f64, to: f64, ticks: i64) -> BytesMut {
    rine_protocol::frame::packet(C_SET_BORDER_LERP_SIZE, |b| {
        use rine_protocol::Writer;
        b.w_f64(from);
        b.w_f64(to);
        b.w_varlong(ticks);
    })
}

fn size_packet(size: f64) -> BytesMut {
    rine_protocol::frame::packet(C_SET_BORDER_SIZE, |b| {
        use rine_protocol::Writer;
        b.w_f64(size);
    })
}

fn int_packet(id: i32, v: i32) -> BytesMut {
    rine_protocol::frame::packet(id, |b| {
        use rine_protocol::Writer;
        b.w_varint(v);
    })
}

// ---- /forceload -----------------------------------------------------------

fn forceload_cmd(x: &mut Ctx) -> CmdResult<i32> {
    let toks = path_tokens(x);
    match toks[1] {
        "remove" if toks.get(2) == Some(&"all") => remove_all(x),
        "add" | "remove" => {
            let from = x.column_pos("from")?;
            let to = if x.has("to") { x.column_pos("to")? } else { from };
            change_forceload(x, from, to, toks[1] == "add")
        }
        "query" => {
            if toks.len() == 2 {
                list_forceload(x)
            } else {
                query_forceload(x)
            }
        }
        _ => remove_all(x),
    }
}

fn change_forceload(x: &mut Ctx, from: [i32; 2], to: [i32; 2], add: bool) -> CmdResult<i32> {
    let (min_x, min_z) = (from[0].min(to[0]), from[1].min(to[1]));
    let (max_x, max_z) = (from[0].max(to[0]), from[1].max(to[1]));
    if !(min_x >= -30_000_000 && min_z >= -30_000_000 && max_x < 30_000_000 && max_z < 30_000_000) {
        return Err(CmdError::key("argument.pos.outofworld"));
    }
    let (cx0, cz0) = (min_x >> 4, min_z >> 4);
    let (cx1, cz1) = (max_x >> 4, max_z >> 4);
    let count = (cx1 - cx0 + 1) as i64 * (cz1 - cz0 + 1) as i64;
    if count > FORCELOAD_MAX_CHUNKS {
        return Err(CmdError::tr("commands.forceload.toobig", vec![lit(FORCELOAD_MAX_CHUNKS), lit(count)]));
    }
    let dim = x.src.dim_id();
    let dim_key = dim.key();
    let g = &mut *x.g;
    let mut changed = Vec::new();
    for cx in cx0..=cx1 {
        for cz in cz0..=cz1 {
            let cp = ChunkPos::new(cx, cz);
            let did = if add {
                g.cs.world.forced.entry(dim).or_default().insert(cp.pack())
            } else {
                g.cs.world.forced.get_mut(&dim).is_some_and(|s| s.remove(&cp.pack()))
            };
            if did {
                let w = g.dim_world_mut(dim);
                w.set_forced_ticket(cp, add);
                if add {
                    w.request(cp);
                }
                changed.push(cp);
            }
        }
    }
    let (min_c, max_c) = (chunk_str(cx0, cz0), chunk_str(cx1, cz1));
    if changed.is_empty() {
        let key = if add { "commands.forceload.added.failure" } else { "commands.forceload.removed.failure" };
        return Err(CmdError::key(key));
    }
    let n = changed.len();
    let text = if n == 1 {
        let c = changed[0];
        let key = if add { "commands.forceload.added.single" } else { "commands.forceload.removed.single" };
        Text::tr(key, vec![lit(chunk_str(c.x, c.z)), lit(dim_key)])
    } else {
        let key = if add { "commands.forceload.added.multiple" } else { "commands.forceload.removed.multiple" };
        Text::tr(key, vec![lit(n), lit(dim_key), lit(min_c), lit(max_c)])
    };
    x.success(text, true);
    Ok(n as i32)
}

fn remove_all(x: &mut Ctx) -> CmdResult<i32> {
    let dim = x.src.dim_id();
    let old: Vec<i64> = x
        .g
        .cs
        .world
        .forced
        .get_mut(&dim)
        .map(|s| std::mem::take(s).into_iter().collect())
        .unwrap_or_default();
    let w = x.g.dim_world_mut(dim);
    for p in old {
        w.set_forced_ticket(ChunkPos::new(p as u32 as i32, (p >> 32) as i32), false);
    }
    x.success(Text::tr("commands.forceload.removed.all", vec![lit(dim.key())]), true);
    Ok(0)
}

fn list_forceload(x: &mut Ctx) -> CmdResult<i32> {
    let dim = x.src.dim_id();
    let dim_key = dim.key();
    let packed: Vec<i64> = x.g.cs.world.forced.get(&dim).map(|s| s.iter().copied().collect()).unwrap_or_default();
    let n = packed.len();
    if n == 0 {
        x.failure(Text::tr("commands.forceload.added.none", vec![lit(dim_key)]));
        return Ok(0);
    }
    let list = packed
        .iter()
        .map(|&p| {
            let x = p as u32 as i32;
            let z = (p >> 32) as i32;
            chunk_str(x, z)
        })
        .collect::<Vec<_>>()
        .join(", ");
    if n == 1 {
        x.success(Text::tr("commands.forceload.list.single", vec![lit(dim_key), lit(list)]), false);
    } else {
        x.success(Text::tr("commands.forceload.list.multiple", vec![lit(n), lit(dim_key), lit(list)]), false);
    }
    Ok(n as i32)
}

fn query_forceload(x: &mut Ctx) -> CmdResult<i32> {
    let dim = x.src.dim_id();
    let dim_key = dim.key();
    let [bx, bz] = x.column_pos("pos")?;
    let cp = ChunkPos::of_block(bx, bz);
    let s = chunk_str(cp.x, cp.z);
    if is_forced_in(x.g, dim, cp) {
        x.success(Text::tr("commands.forceload.query.success", vec![lit(s), lit(dim_key)]), false);
        Ok(1)
    } else {
        Err(CmdError::tr("commands.forceload.query.failure", vec![lit(s), lit(dim_key)]))
    }
}

// ---- /setworldspawn, /spawnpoint -------------------------------------------

fn setworldspawn_cmd(x: &mut Ctx) -> CmdResult<i32> {
    let (pos, rot) = if x.has("pos") {
        let p = x.spawnable_pos("pos")?;
        let r = if x.has("rotation") { x.rotation("rotation")? } else { [0.0, 0.0] };
        (p, r)
    } else {
        let s = x.src.pos;
        ([s[0].floor() as i32, s[1].floor() as i32, s[2].floor() as i32], [0.0, 0.0])
    };
    // rotation vector: x = pitch, y = yaw
    let (pitch, yaw) = (rot[0], rot[1]);
    let dim = x.src.dim_id();
    let dim_key = dim.key();
    let g = &mut *x.g;
    g.spawn = [pos[0] as f64 + 0.5, pos[1] as f64, pos[2] as f64 + 0.5];
    g.cs.world.spawn_rot = [yaw, pitch];
    g.cs.world.spawn_dim = dim;
    let pkt = default_spawn_packet(g);
    g.broadcast.push(out::frame(pkt));
    x.success(
        Text::tr(
            "commands.setworldspawn.success",
            vec![lit(pos[0]), lit(pos[1]), lit(pos[2]), lit(java_float(yaw)), lit(java_float(pitch)), lit(dim_key)],
        ),
        true,
    );
    Ok(1)
}

fn spawnpoint_cmd(x: &mut Ctx) -> CmdResult<i32> {
    let targets = if x.has("targets") { x.players("targets")? } else { vec![x.source_player()?] };
    let pos = if x.has("pos") { x.spawnable_pos("pos")? } else {
        let s = x.src.pos;
        [s[0].floor() as i32, s[1].floor() as i32, s[2].floor() as i32]
    };
    let rot = if x.has("rotation") { x.rotation("rotation")? } else { [0.0, 0.0] };
    let yaw = wrap_degrees(rot[1]);
    let pitch = rot[0].clamp(-90.0, 90.0);
    let dim = x.src.dim_id();
    let respawn = Respawn { dim, pos, yaw, pitch, forced: true };
    let mut count = 0;
    let mut last = 0;
    for &slot in &targets {
        let Some(p) = x.g.players.get_mut(slot).and_then(|p| p.as_mut()) else { continue };
        p.respawn = Some(respawn);
        count += 1;
        last = slot;
    }
    let (yaw_s, pitch_s) = (java_float(yaw), java_float(pitch));
    let dim_key = dim.key();
    let text = if count == 1 {
        let name = x.player_name(last);
        Text::tr(
            "commands.spawnpoint.success.single",
            vec![lit(pos[0]), lit(pos[1]), lit(pos[2]), lit(yaw_s), lit(pitch_s), lit(dim_key), name],
        )
    } else {
        Text::tr(
            "commands.spawnpoint.success.multiple",
            vec![lit(pos[0]), lit(pos[1]), lit(pos[2]), lit(yaw_s), lit(pitch_s), lit(dim_key), lit(count)],
        )
    };
    x.success(text, true);
    Ok(count)
}

// ---- /tick ----------------------------------------------------------------

fn tick_cmd(x: &mut Ctx) -> CmdResult<i32> {
    let toks = path_tokens(x);
    match toks[1] {
        "query" => tick_query(x),
        "rate" => {
            let rate = x.float("rate")?;
            if !(MIN_TICK_RATE..=MAX_TICK_RATE).contains(&rate) || !rate.is_finite() {
                if rate < MIN_TICK_RATE {
                    return Err(CmdError::tr("argument.float.low", vec![lit(java_float(MIN_TICK_RATE)), lit(java_float(rate))]));
                }
                return Err(CmdError::tr("argument.float.big", vec![lit(java_float(MAX_TICK_RATE)), lit(java_float(rate))]));
            }
            x.g.cs.world.tick.rate = rate;
            let f = ticking_state_frame(x.g);
            x.g.broadcast.push(f);
            x.success(Text::tr("commands.tick.rate.success", vec![lit(format!("{rate:.1}"))]), true);
            Ok(rate as i32)
        }
        "freeze" | "unfreeze" => {
            let freeze = toks[1] == "freeze";
            if freeze {
                if x.g.cs.world.tick.sprint_left > 0 {
                    finish_tick_sprint(x.g);
                }
                if x.g.cs.world.tick.step_left > 0 {
                    x.g.cs.world.tick.step_left = 0;
                    let sf = ticking_step_frame(x.g);
                    x.g.broadcast.push(sf);
                }
            }
            x.g.cs.world.tick.frozen = freeze;
            let f = ticking_state_frame(x.g);
            x.g.broadcast.push(f);
            let key = if freeze { "commands.tick.status.frozen" } else { "commands.tick.status.running" };
            x.success(Text::tr(key, vec![]), true);
            Ok(freeze as i32)
        }
        "step" => tick_step(x, &toks),
        _ => tick_sprint(x, &toks),
    }
}

fn tick_query(x: &mut Ctx) -> CmdResult<i32> {
    let mspt = x.g.mspt;
    let rate = x.g.cs.world.tick.rate;
    let rate_s = format!("{rate:.1}");
    let busy_s = format!("{mspt:.1}");
    let per_tick_ms = 1000.0 / rate as f64;
    if x.g.cs.world.tick.sprint_left > 0 {
        x.success(Text::tr("commands.tick.status.sprinting", vec![]), false);
        x.success(Text::tr("commands.tick.query.rate.sprinting", vec![lit(&rate_s), lit(&busy_s)]), false);
    } else {
        let key = if x.g.cs.world.tick.frozen {
            "commands.tick.status.frozen"
        } else if per_tick_ms < mspt {
            "commands.tick.status.lagging"
        } else {
            "commands.tick.status.running"
        };
        x.success(Text::tr(key, vec![]), false);
        x.success(
            Text::tr("commands.tick.query.rate.running", vec![lit(&rate_s), lit(&busy_s), lit(format!("{per_tick_ms:.1}"))]),
            false,
        );
    }
    let mut s: Vec<f64> = x.g.cs.world.tick.samples.iter().copied().collect();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = s.len();
    if n > 0 {
        let p = |f: f64| format!("{:.1}", s[((n as f64 * f) as usize).min(n - 1)]);
        let (p50, p95, p99) = (p(0.5), p(0.95), p(0.99));
        x.success(Text::tr("commands.tick.query.percentiles", vec![lit(p50), lit(p95), lit(p99), lit(n)]), false);
    }
    Ok(rate as i32)
}

fn tick_step(x: &mut Ctx, toks: &[&str]) -> CmdResult<i32> {
    if toks.get(2) == Some(&"stop") {
        if x.g.cs.world.tick.step_left <= 0 {
            return Err(CmdError::key("commands.tick.step.stop.fail"));
        }
        x.g.cs.world.tick.step_left = 0;
        let f = ticking_step_frame(x.g);
        x.g.broadcast.push(f);
        x.success(Text::tr("commands.tick.step.stop.success", vec![]), true);
        return Ok(1);
    }
    let advance = if toks.get(2) == Some(&"time") { x.int("time")? } else { 1 };
    if !x.g.cs.world.tick.frozen {
        return Err(CmdError::key("commands.tick.step.fail"));
    }
    x.g.cs.world.tick.step_left = advance;
    let f = ticking_step_frame(x.g);
    x.g.broadcast.push(f);
    x.success(Text::tr("commands.tick.step.success", vec![lit(advance)]), true);
    Ok(1)
}

fn tick_sprint(x: &mut Ctx, toks: &[&str]) -> CmdResult<i32> {
    if toks.get(2) == Some(&"stop") {
        if x.g.cs.world.tick.sprint_left <= 0 {
            return Err(CmdError::key("commands.tick.sprint.stop.fail"));
        }
        finish_tick_sprint(x.g);
        x.success(Text::tr("commands.tick.sprint.stop.success", vec![]), true);
        return Ok(1);
    }
    let time = x.int("time")? as i64;
    let t = &mut x.g.cs.world.tick;
    let interrupted = t.sprint_left > 0;
    t.sprint_time_ns = 0;
    t.scheduled_sprint_ticks = time;
    t.sprint_left = time;
    if !interrupted {
        t.previous_is_frozen = t.frozen;
    }
    t.frozen = false;
    let f = ticking_state_frame(x.g);
    x.g.broadcast.push(f);
    if interrupted {
        x.success(Text::tr("commands.tick.sprint.stop.success", vec![]), true);
    }
    x.success(Text::tr("commands.tick.status.sprinting", vec![]), true);
    Ok(1)
}

// ---- /difficulty ----------------------------------------------------------

const DIFFICULTY_KEYS: [&str; 4] = ["options.difficulty.peaceful", "options.difficulty.easy", "options.difficulty.normal", "options.difficulty.hard"];

fn difficulty_cmd(x: &mut Ctx) -> CmdResult<i32> {
    let toks = path_tokens(x);
    let cur = difficulty(x.g);
    let Some(name) = toks.get(1).copied() else {
        x.success(Text::tr("commands.difficulty.query", vec![Text::key(DIFFICULTY_KEYS[cur as usize])]), false);
        return Ok(cur as i32);
    };
    let new = match name {
        "peaceful" => 0u8,
        "easy" => 1,
        "normal" => 2,
        _ => 3,
    };
    if x.g.cs.world.hardcore || cur == new {
        let shown = if x.g.cs.world.hardcore { 3 } else { new as usize };
        return Err(CmdError::tr("commands.difficulty.failure", vec![Text::key(DIFFICULTY_KEYS[shown])]));
    }
    set_difficulty(x.g, new, true);
    x.success(Text::tr("commands.difficulty.success", vec![Text::key(DIFFICULTY_KEYS[new as usize])]), true);
    Ok(0)
}

// ---- locator bar (`GameRules.LOCATOR_BAR` / `ServerWaypointManager`) ------

/// Encodes `ClientboundTrackedWaypointPacket` (`C_WAYPOINT`, id 141):
/// `op = 0` (`TRACK`, `VEC3I`) or `op = 1` (`UNTRACK`, `EMPTY`).
pub fn encode_waypoint_frame(op: i32, uuid: Uuid, style: &str, color: Option<i32>, pos: [i32; 3]) -> Bytes {
    out::frame_packet(rine_protocol::ids::play::C_WAYPOINT, |b| {
        use rine_protocol::Writer;
        b.w_varint(op);
        b.w_bool(true); // Either::Left(UUID)
        b.w_uuid(uuid);
        b.w_str(style);
        match color {
            Some(c) => {
                b.w_bool(true);
                b.w_u8(((c >> 16) & 0xFF) as u8);
                b.w_u8(((c >> 8) & 0xFF) as u8);
                b.w_u8((c & 0xFF) as u8);
            }
            None => b.w_bool(false),
        }
        if op == 1 {
            b.w_varint(0); // TrackedWaypoint.Type.EMPTY
        } else {
            b.w_varint(1); // TrackedWaypoint.Type.VEC3I
            b.w_varint(pos[0]);
            b.w_varint(pos[1]);
            b.w_varint(pos[2]);
        }
    })
}

/// Vanilla `ServerWaypointManager.breakAllConnections` when `locator_bar` turns `false`.
pub fn disable_locator_bar(g: &mut Game) {
    g.cs.world.locator_bar_enabled = false;
    let uuids: Vec<Uuid> = g.players.iter().flatten().map(|p| p.uuid).collect();
    if uuids.len() < 2 {
        return;
    }
    let untrack_frames: Vec<(Uuid, Bytes)> = uuids
        .iter()
        .map(|&u| (u, encode_waypoint_frame(1, u, "minecraft:default", None, [0, 0, 0])))
        .collect();
    for p in g.players.iter_mut().flatten() {
        for (u, f) in &untrack_frames {
            if *u != p.uuid {
                p.out.push(f.clone());
            }
        }
    }
}

/// Vanilla `ServerWaypointManager` periodic sync: transmits player waypoints in the
/// same dimension when `GameRules.LOCATOR_BAR` is `true`, sender is active, and
/// Euclidean distance is within `min(transmit_range, receive_range)` (spectators see all).
pub fn tick_locator_bar_second(g: &mut Game) {
    if !g.rules.bool_at(rules::IDX_LOCATOR_BAR) {
        if g.cs.world.locator_bar_enabled {
            disable_locator_bar(g);
        }
        return;
    }
    g.cs.world.locator_bar_enabled = true;
    if g.players.iter().flatten().count() < 2 {
        return;
    }
    let mut txs: [Vec<(Uuid, [f64; 3], f64, Bytes)>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for p in g.players.iter().flatten() {
        if p.dead || p.gamemode == 3 || p.sneaking {
            continue;
        }
        let range = g.cs.effect.attr_value(p.eid, super::effect::ATTR_WAYPOINT_TRANSMIT_RANGE).max(0.0);
        if range <= 0.0 {
            continue;
        }
        let (style, color) = g.cs.waypoint.get(&p.uuid).map_or(("minecraft:default", None), |ic| (ic.style.as_str(), ic.color));
        let bpos = [p.pos[0].floor() as i32, p.pos[1].floor() as i32, p.pos[2].floor() as i32];
        let frame = encode_waypoint_frame(0, p.uuid, style, color, bpos);
        txs[p.dim.index()].push((p.uuid, p.pos, range, frame));
    }
    if txs.iter().all(Vec::is_empty) {
        return;
    }
    let effect = &g.cs.effect;
    for p in g.players.iter_mut().flatten() {
        let di = p.dim.index();
        if txs[di].is_empty() {
            continue;
        }
        let rx_spectator = p.gamemode == 3;
        let rx_range = effect.attr_value(p.eid, super::effect::ATTR_WAYPOINT_RECEIVE_RANGE).max(0.0);
        if !rx_spectator && rx_range <= 0.0 {
            continue;
        }
        for (tx_uuid, tx_pos, tx_range, frame) in &txs[di] {
            if *tx_uuid == p.uuid {
                continue;
            }
            let r = tx_range.min(rx_range);
            let d2 = (tx_pos[0] - p.pos[0]).powi(2) + (tx_pos[1] - p.pos[1]).powi(2) + (tx_pos[2] - p.pos[2]).powi(2);
            if rx_spectator || (r > 0.0 && d2 < r * r) {
                p.out.push(frame.clone());
            }
        }
    }
}
