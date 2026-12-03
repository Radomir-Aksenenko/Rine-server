//! Vanilla 26.3 Timelines, Environment Attributes, Moon Phases, and `ServerClockManager`
//! (`net.minecraft.world.timeline.*`, `net.minecraft.world.attribute.*`,
//! `net.minecraft.world.clock.*`, `net.minecraft.world.level.MoonPhase`).
//!
//! Evaluates time-varying environment attributes (`moon_phase`, `surface_slime_spawn_chance`,
//! `sky_light_level`, `monsters_burn`, `bees_stay_in_hive`, `creaking_active`,
//! `can_pillager_patrol_spawn`, `villager_activity`, `water_evaporates`, `bed_rule`, etc.)
//! and the 26.3 `minecraft:environment_attribute_check` loot/predicate condition.

use crate::dim::DimensionId;
use ahash::AHashMap;
use std::collections::BTreeMap;

/// Vanilla 26.3 `MoonPhase` (`net.minecraft.world.level.MoonPhase`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum MoonPhase {
    FullMoon = 0,
    WaningGibbous = 1,
    ThirdQuarter = 2,
    WaningCrescent = 3,
    NewMoon = 4,
    WaxingCrescent = 5,
    FirstQuarter = 6,
    WaxingGibbous = 7,
}

impl MoonPhase {
    pub const COUNT: i32 = 8;
    pub const ALL: [MoonPhase; 8] = [
        Self::FullMoon,
        Self::WaningGibbous,
        Self::ThirdQuarter,
        Self::WaningCrescent,
        Self::NewMoon,
        Self::WaxingCrescent,
        Self::FirstQuarter,
        Self::WaxingGibbous,
    ];
    /// Vanilla `DimensionType.MOON_BRIGHTNESS_PER_PHASE`.
    pub const BRIGHTNESS: [f32; 8] = [1.0, 0.75, 0.5, 0.25, 0.0, 0.25, 0.5, 0.75];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn start_tick(self) -> i32 {
        (self as i32) * 24_000
    }

    #[inline]
    pub const fn brightness(self) -> f32 {
        Self::BRIGHTNESS[self as usize]
    }

    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FullMoon => "full_moon",
            Self::WaningGibbous => "waning_gibbous",
            Self::ThirdQuarter => "third_quarter",
            Self::WaningCrescent => "waning_crescent",
            Self::NewMoon => "new_moon",
            Self::WaxingCrescent => "waxing_crescent",
            Self::FirstQuarter => "first_quarter",
            Self::WaxingGibbous => "waxing_gibbous",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        Some(match s {
            "full_moon" => Self::FullMoon,
            "waning_gibbous" => Self::WaningGibbous,
            "third_quarter" => Self::ThirdQuarter,
            "waning_crescent" => Self::WaningCrescent,
            "new_moon" => Self::NewMoon,
            "waxing_crescent" => Self::WaxingCrescent,
            "first_quarter" => Self::FirstQuarter,
            "waxing_gibbous" => Self::WaxingGibbous,
            _ => return None,
        })
    }

    /// Computes Vanilla `MoonPhase` from Overworld clock `total_ticks` (`(day_time / 24000) % 8`).
    #[inline]
    pub fn from_day_time(day_time: i64) -> Self {
        let day = day_time.div_euclid(24_000).rem_euclid(8) as usize;
        Self::ALL[day]
    }
}

/// Vanilla `MoonPhase::from_day_time(day_time).brightness()` (`0.0` at NewMoon .. `1.0` at FullMoon).
#[inline]
pub fn moon_brightness(day_time: i64) -> f32 {
    MoonPhase::from_day_time(day_time).brightness()
}

/// Vanilla 26.3 `EnvironmentAttributes.SURFACE_SLIME_SPAWN_CHANCE` = `moon_brightness * 0.5`.
#[inline]
pub fn surface_slime_spawn_chance(day_time: i64) -> f32 {
    moon_brightness(day_time) * 0.5
}

/// True on a full moon (`MoonPhase::FullMoon`, used for black cat spawning in swamp huts).
#[inline]
pub fn is_full_moon(day_time: i64) -> bool {
    MoonPhase::from_day_time(day_time) == MoonPhase::FullMoon
}

/// Vanilla `Villager` / `BabyVillager` schedule activity values from `Timelines.VILLAGER_SCHEDULE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleActivity {
    Idle,
    Work,
    Meet,
    Rest,
    Play,
}

impl ScheduleActivity {
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "minecraft:idle",
            Self::Work => "minecraft:work",
            Self::Meet => "minecraft:meet",
            Self::Rest => "minecraft:rest",
            Self::Play => "minecraft:play",
        }
    }
}

/// Vanilla 26.3 `EnvironmentAttribute` identifiers (`net.minecraft.world.attribute.EnvironmentAttributes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EnvironmentAttribute {
    WaterEvaporates,
    FastLava,
    BedWorks,
    RespawnAnchorWorks,
    NetherPortalSpawnsPiglin,
    CanStartRaid,
    MonstersBurn,
    BeesStayInHive,
    CreakingActive,
    EyeblossomOpen,
    FireflyBushSounds,
    SkyLightLevel,
    SkyLightFactor,
    StarBrightness,
    SunAngle,
    MoonAngle,
    StarAngle,
    MoonPhase,
    SurfaceSlimeSpawnChance,
    TurtleEggHatchChance,
    CatWakingUpGiftChance,
    CanPillagerPatrolSpawn,
    VillagerActivity,
    BabyVillagerActivity,
    PiglinsZombify,
    SnowGolemMelts,
    IncreasedFireBurnout,
    NaturalMobSpawns,
}

impl EnvironmentAttribute {
    pub fn from_id(id: &str) -> Option<Self> {
        let short = id.strip_prefix("minecraft:").unwrap_or(id);
        Some(match short {
            "gameplay/water_evaporates" => Self::WaterEvaporates,
            "gameplay/fast_lava" => Self::FastLava,
            "gameplay/bed_rule" => Self::BedWorks,
            "gameplay/respawn_anchor_works" => Self::RespawnAnchorWorks,
            "gameplay/nether_portal_spawns_piglin" | "gameplay/nether_portal_spawns_piglins" => Self::NetherPortalSpawnsPiglin,
            "gameplay/can_start_raid" => Self::CanStartRaid,
            "gameplay/monsters_burn" => Self::MonstersBurn,
            "gameplay/bees_stay_in_hive" => Self::BeesStayInHive,
            "gameplay/creaking_active" => Self::CreakingActive,
            "gameplay/eyeblossom_open" => Self::EyeblossomOpen,
            "audio/firefly_bush_sounds" => Self::FireflyBushSounds,
            "gameplay/sky_light_level" => Self::SkyLightLevel,
            "visual/sky_light_factor" => Self::SkyLightFactor,
            "visual/star_brightness" => Self::StarBrightness,
            "visual/sun_angle" => Self::SunAngle,
            "visual/moon_angle" => Self::MoonAngle,
            "visual/star_angle" => Self::StarAngle,
            "visual/moon_phase" => Self::MoonPhase,
            "gameplay/surface_slime_spawn_chance" => Self::SurfaceSlimeSpawnChance,
            "gameplay/turtle_egg_hatch_chance" => Self::TurtleEggHatchChance,
            "gameplay/cat_waking_up_gift_chance" => Self::CatWakingUpGiftChance,
            "gameplay/can_pillager_patrol_spawn" => Self::CanPillagerPatrolSpawn,
            "gameplay/villager_activity" => Self::VillagerActivity,
            "gameplay/baby_villager_activity" => Self::BabyVillagerActivity,
            "gameplay/piglins_zombify" => Self::PiglinsZombify,
            "gameplay/snow_golem_melts" => Self::SnowGolemMelts,
            "gameplay/increased_fire_burnout" => Self::IncreasedFireBurnout,
            "gameplay/natural_mob_spawns" => Self::NaturalMobSpawns,
            _ => return None,
        })
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::WaterEvaporates => "minecraft:gameplay/water_evaporates",
            Self::FastLava => "minecraft:gameplay/fast_lava",
            Self::BedWorks => "minecraft:gameplay/bed_rule",
            Self::RespawnAnchorWorks => "minecraft:gameplay/respawn_anchor_works",
            Self::NetherPortalSpawnsPiglin => "minecraft:gameplay/nether_portal_spawns_piglin",
            Self::CanStartRaid => "minecraft:gameplay/can_start_raid",
            Self::MonstersBurn => "minecraft:gameplay/monsters_burn",
            Self::BeesStayInHive => "minecraft:gameplay/bees_stay_in_hive",
            Self::CreakingActive => "minecraft:gameplay/creaking_active",
            Self::EyeblossomOpen => "minecraft:gameplay/eyeblossom_open",
            Self::FireflyBushSounds => "minecraft:audio/firefly_bush_sounds",
            Self::SkyLightLevel => "minecraft:gameplay/sky_light_level",
            Self::SkyLightFactor => "minecraft:visual/sky_light_factor",
            Self::StarBrightness => "minecraft:visual/star_brightness",
            Self::SunAngle => "minecraft:visual/sun_angle",
            Self::MoonAngle => "minecraft:visual/moon_angle",
            Self::StarAngle => "minecraft:visual/star_angle",
            Self::MoonPhase => "minecraft:visual/moon_phase",
            Self::SurfaceSlimeSpawnChance => "minecraft:gameplay/surface_slime_spawn_chance",
            Self::TurtleEggHatchChance => "minecraft:gameplay/turtle_egg_hatch_chance",
            Self::CatWakingUpGiftChance => "minecraft:gameplay/cat_waking_up_gift_chance",
            Self::CanPillagerPatrolSpawn => "minecraft:gameplay/can_pillager_patrol_spawn",
            Self::VillagerActivity => "minecraft:gameplay/villager_activity",
            Self::BabyVillagerActivity => "minecraft:gameplay/baby_villager_activity",
            Self::PiglinsZombify => "minecraft:gameplay/piglins_zombify",
            Self::SnowGolemMelts => "minecraft:gameplay/snow_golem_melts",
            Self::IncreasedFireBurnout => "minecraft:gameplay/increased_fire_burnout",
            Self::NaturalMobSpawns => "minecraft:gameplay/natural_mob_spawns",
        }
    }
}

/// Typed runtime value returned by [`EnvironmentAttributeSystem::sample`].
#[derive(Debug, Clone, PartialEq)]
pub enum AttributeValue {
    Bool(bool),
    Float(f32),
    MoonPhase(MoonPhase),
    Activity(ScheduleActivity),
    TriState(Option<bool>),
}

/// Linearly interpolates a periodic float keyframe track (`KeyframeTrack.java`).
fn sample_float_track(ticks: i64, period: i64, keyframes: &[(i64, f32)], constant: bool) -> f32 {
    if keyframes.is_empty() {
        return 0.0;
    }
    if keyframes.len() == 1 {
        return keyframes[0].1;
    }
    let t = if period > 0 { ticks.rem_euclid(period) } else { ticks };
    // Find last keyframe <= t (wrapping to last keyframe if t < keyframes[0].0).
    let mut prev_idx = keyframes.len() - 1;
    for (i, &(kt, _)) in keyframes.iter().enumerate() {
        if kt <= t {
            prev_idx = i;
        } else {
            break;
        }
    }
    let next_idx = (prev_idx + 1) % keyframes.len();
    let (t0, v0) = keyframes[prev_idx];
    if constant {
        return v0;
    }
    let (t1, v1) = keyframes[next_idx];
    let span = if next_idx > prev_idx { t1 - t0 } else if period > 0 { period - t0 + t1 } else { 0 };
    if span <= 0 {
        return v0;
    }
    let dt = if t >= t0 { t - t0 } else { period - t0 + t };
    let alpha = (dt as f32 / span as f32).clamp(0.0, 1.0);
    v0 + (v1 - v0) * alpha
}

/// Evaluates a step-function boolean track across a 24000-tick Overworld day.
#[inline]
fn in_day_window(day_tick: i64, start: i64, end: i64) -> bool {
    if start <= end {
        day_tick >= start && day_tick < end
    } else {
        day_tick >= start || day_tick < end
    }
}

/// Vanilla 26.3 `ClockTimeMarker` (`net.minecraft.world.clock.ClockTimeMarker`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockTimeMarker {
    pub id: String,
    pub clock: String,
    pub ticks: i32,
    pub period_ticks: Option<i32>,
    pub show_in_commands: bool,
}

impl ClockTimeMarker {
    /// Vanilla `ClockTimeMarker.occursAt(totalTicks)`.
    #[inline]
    pub fn occurs_at(&self, total_ticks: i64) -> bool {
        match self.period_ticks {
            Some(p) if p > 0 => total_ticks.rem_euclid(i64::from(p)) == i64::from(self.ticks),
            _ => total_ticks == i64::from(self.ticks),
        }
    }

    /// Vanilla `ClockTimeMarker.resolveTimeToMoveTo(totalTicks)`: advances forward to the next occurrence.
    #[inline]
    pub fn resolve_time_to_move_to(&self, total_ticks: i64) -> i64 {
        match self.period_ticks {
            Some(p) if p > 0 => {
                let p64 = i64::from(p);
                let cur_mod = total_ticks.rem_euclid(p64);
                let delta = (i64::from(self.ticks) - cur_mod).rem_euclid(p64);
                let step = if delta == 0 { p64 } else { delta };
                total_ticks + step
            }
            _ => i64::from(self.ticks),
        }
    }
}

/// Vanilla 26.3 `ServerClockManager.ServerClockInstance`.
#[derive(Debug, Clone, PartialEq)]
pub struct ClockInstance {
    pub total_ticks: i64,
    pub partial_tick: f32,
    pub rate: f32,
    pub paused: bool,
}

impl Default for ClockInstance {
    fn default() -> Self {
        Self { total_ticks: 0, partial_tick: 0.0, rate: 1.0, paused: false }
    }
}

impl ClockInstance {
    #[inline]
    pub fn tick(&mut self) {
        if !self.paused {
            self.partial_tick += self.rate;
            let full = self.partial_tick.floor() as i64;
            self.partial_tick -= full as f32;
            self.total_ticks = self.total_ticks.saturating_add(full);
        }
    }
}

/// Vanilla 26.3 `ServerClockManager` (`net.minecraft.world.clock.ServerClockManager`):
/// tracks `minecraft:overworld`, `minecraft:the_end`, and any custom datapack `world_clock`s
/// together with timeline-registered `ClockTimeMarker`s (`day`, `noon`, `night`, `midnight`, etc.).
#[derive(Debug, Clone)]
pub struct ServerClockManager {
    clocks: BTreeMap<String, ClockInstance>,
    markers: AHashMap<String, ClockTimeMarker>,
}

impl Default for ServerClockManager {
    fn default() -> Self {
        Self::vanilla()
    }
}

impl ServerClockManager {
    /// Initializes built-in Vanilla 26.3 clocks (`minecraft:overworld`, `minecraft:the_end`)
    /// and all time markers from `Timelines.OVERWORLD_DAY`.
    pub fn vanilla() -> Self {
        let mut clocks = BTreeMap::new();
        clocks.insert("minecraft:overworld".to_string(), ClockInstance::default());
        clocks.insert("minecraft:the_end".to_string(), ClockInstance::default());
        let mut mgr = Self { clocks, markers: AHashMap::new() };
        for (id, ticks, show) in [
            ("minecraft:day", 1000, true),
            ("minecraft:noon", 6000, true),
            ("minecraft:night", 13000, true),
            ("minecraft:midnight", 18000, true),
            ("minecraft:wake_up_from_sleep", 0, false),
            ("minecraft:roll_village_siege", 18000, false),
        ] {
            mgr.register_marker(ClockTimeMarker {
                id: id.to_string(),
                clock: "minecraft:overworld".to_string(),
                ticks,
                period_ticks: Some(24_000),
                show_in_commands: show,
            });
        }
        mgr
    }

    pub fn register_clock(&mut self, id: impl Into<String>) {
        self.clocks.entry(id.into()).or_default();
    }

    pub fn register_marker(&mut self, marker: ClockTimeMarker) {
        self.clocks.entry(marker.clock.clone()).or_default();
        self.markers.insert(marker.id.clone(), marker);
    }

    #[inline]
    pub fn get(&self, clock_id: &str) -> Option<&ClockInstance> {
        self.clocks.get(clock_id)
    }

    #[inline]
    pub fn total_ticks(&self, clock_id: &str) -> i64 {
        self.clocks.get(clock_id).map_or(0, |c| c.total_ticks)
    }

    pub fn set_total_ticks(&mut self, clock_id: &str, total_ticks: i64) -> bool {
        let Some(c) = self.clocks.get_mut(clock_id) else { return false };
        c.total_ticks = total_ticks.max(0);
        c.partial_tick = 0.0;
        true
    }

    pub fn add_ticks(&mut self, clock_id: &str, delta: i64) -> bool {
        let Some(c) = self.clocks.get_mut(clock_id) else { return false };
        c.total_ticks = (c.total_ticks + delta).max(0);
        true
    }

    pub fn set_paused(&mut self, clock_id: &str, paused: bool) -> bool {
        let Some(c) = self.clocks.get_mut(clock_id) else { return false };
        c.paused = paused;
        true
    }

    pub fn set_rate(&mut self, clock_id: &str, rate: f32) -> bool {
        let Some(c) = self.clocks.get_mut(clock_id) else { return false };
        c.rate = rate.max(0.0);
        true
    }

    /// Vanilla `ServerClockManager.moveToTimeMarker`. Returns `Some(new_ticks)` if moved.
    pub fn move_to_marker(&mut self, clock_id: &str, marker_id: &str) -> Option<i64> {
        let norm = if marker_id.contains(':') { marker_id.to_string() } else { format!("minecraft:{marker_id}") };
        let marker = self.markers.get(&norm)?;
        if marker.clock != clock_id {
            return None;
        }
        let target = marker.resolve_time_to_move_to(self.clocks.get(clock_id)?.total_ticks);
        let c = self.clocks.get_mut(clock_id)?;
        c.total_ticks = target;
        c.partial_tick = 0.0;
        Some(target)
    }

    /// Advances all unpaused clocks by one tick (`ServerClockManager.tick`) when `advance_time` is true.
    pub fn tick(&mut self, advance_time: bool) {
        if !advance_time {
            return;
        }
        for inst in self.clocks.values_mut() {
            inst.tick();
        }
    }

    pub fn clocks(&self) -> &BTreeMap<String, ClockInstance> {
        &self.clocks
    }
}

/// Vanilla 26.3 `EasingType.symmetricCubicBezier(x1, y1)` (`EasingType.java:55-100`).
#[inline]
fn symmetric_cubic_bezier(x1: f32, y1: f32, x: f32) -> f32 {
    let x2 = 1.0 - x1;
    let y2 = 1.0 - y1;
    let xa = 3.0 * x1 - 3.0 * x2 + 1.0;
    let xb = -6.0 * x1 + 3.0 * x2;
    let xc = 3.0 * x1;
    let ya = 3.0 * y1 - 3.0 * y2 + 1.0;
    let yb = -6.0 * y1 + 3.0 * y2;
    let yc = 3.0 * y1;
    let mut t = x;
    for _ in 0..4 {
        let err = ((xa * t + xb) * t + xc) * t - x;
        if err.abs() < 1.0e-5 {
            break;
        }
        let grad = (3.0 * xa * t + 2.0 * xb) * t + xc;
        if grad < 1.0e-5 {
            break;
        }
        t -= (err / grad).clamp(-0.25, 0.25);
    }
    ((ya * t + yb) * t + yc) * t
}

/// Vanilla 26.3 `EnvironmentAttributeSystem`: evaluates `Timelines` (`day`, `moon`,
/// `villager_schedule`, `early_game`), dimension defaults, and weather modifiers.
pub struct EnvironmentAttributeSystem;

impl EnvironmentAttributeSystem {
    /// Samples `attr` directly from `(dim, ow_ticks, rain_level, thunder_raw)` with zero allocations.
    /// `thunder_raw` is raw thunder level; Vanilla `Level.getThunderLevel` multiplies by `rain_level`.
    #[inline]
    pub fn sample_at(
        dim: DimensionId,
        ow_ticks: i64,
        rain_level: f32,
        thunder_raw: f32,
        attr: EnvironmentAttribute,
    ) -> AttributeValue {
        let day_tick = ow_ticks.rem_euclid(24_000);
        let rain = if dim == DimensionId::Overworld { rain_level.clamp(0.0, 1.0) } else { 0.0 };
        let thunder = if dim == DimensionId::Overworld { thunder_raw.clamp(0.0, 1.0) * rain } else { 0.0 };

        match attr {
            EnvironmentAttribute::WaterEvaporates => AttributeValue::Bool(dim.water_evaporates()),
            EnvironmentAttribute::FastLava => AttributeValue::Bool(dim.fast_lava()),
            EnvironmentAttribute::BedWorks => AttributeValue::Bool(dim.bed_works()),
            EnvironmentAttribute::RespawnAnchorWorks => AttributeValue::Bool(dim.respawn_anchor_works()),
            EnvironmentAttribute::NetherPortalSpawnsPiglin => AttributeValue::Bool(dim.nether_portal_spawns_piglin()),
            EnvironmentAttribute::CanStartRaid => AttributeValue::Bool(dim != DimensionId::Nether),
            EnvironmentAttribute::PiglinsZombify => AttributeValue::Bool(dim != DimensionId::Nether),
            EnvironmentAttribute::SnowGolemMelts => AttributeValue::Bool(dim == DimensionId::Nether),
            EnvironmentAttribute::IncreasedFireBurnout => AttributeValue::Bool(false),
            EnvironmentAttribute::NaturalMobSpawns => AttributeValue::Bool(true),
            EnvironmentAttribute::MoonPhase => AttributeValue::MoonPhase(MoonPhase::from_day_time(ow_ticks)),
            EnvironmentAttribute::SurfaceSlimeSpawnChance => {
                if dim == DimensionId::Overworld {
                    AttributeValue::Float(surface_slime_spawn_chance(ow_ticks))
                } else {
                    AttributeValue::Float(0.0)
                }
            }
            EnvironmentAttribute::FireflyBushSounds => {
                AttributeValue::Bool(dim == DimensionId::Overworld && in_day_window(day_tick, 12600, 23401))
            }
            EnvironmentAttribute::CreakingActive => {
                AttributeValue::Bool(dim == DimensionId::Overworld && in_day_window(day_tick, 12600, 23401))
            }
            EnvironmentAttribute::EyeblossomOpen => {
                if dim != DimensionId::Overworld {
                    AttributeValue::TriState(None)
                } else {
                    AttributeValue::TriState(Some(in_day_window(day_tick, 12600, 23401)))
                }
            }
            EnvironmentAttribute::BeesStayInHive => {
                // Vanilla `Timelines.OVERWORLD_DAY` + `WeatherAttributes`: false in Nether/End; Overworld night `12542..23460` or rain/thunder (`stateChangeLerp >= 0.5`).
                let night = in_day_window(day_tick, 12542, 23460);
                let eff_rain = (rain - thunder).max(0.0);
                AttributeValue::Bool(dim == DimensionId::Overworld && (night || eff_rain >= 0.5 || thunder >= 0.5))
            }
            EnvironmentAttribute::MonstersBurn => {
                // Vanilla `WeatherAttributes` does NOT modify `MONSTERS_BURN`; it is purely the day timeline.
                let day = !in_day_window(day_tick, 12542, 23460);
                AttributeValue::Bool(dim == DimensionId::Overworld && day)
            }
            EnvironmentAttribute::TurtleEggHatchChance => {
                if dim != DimensionId::Overworld {
                    AttributeValue::Float(0.002)
                } else {
                    let v = if in_day_window(day_tick, 21062, 21905) { 1.0 } else { 0.002 };
                    AttributeValue::Float(v)
                }
            }
            EnvironmentAttribute::CatWakingUpGiftChance => {
                if dim != DimensionId::Overworld {
                    AttributeValue::Float(0.0)
                } else {
                    let v = if in_day_window(day_tick, 23667, 362) { 0.7 } else { 0.0 };
                    AttributeValue::Float(v)
                }
            }
            EnvironmentAttribute::CanPillagerPatrolSpawn => {
                // `Timelines.EARLY_GAME`: false until `total_ticks >= 120000` (5 in-game days).
                AttributeValue::Bool(dim == DimensionId::Overworld && ow_ticks >= 120_000)
            }
            EnvironmentAttribute::SkyLightLevel => {
                // Vanilla `DimensionTypes.java`: Nether = 4.0F, End inherits default 15.0F.
                if dim == DimensionId::Nether {
                    return AttributeValue::Float(4.0);
                }
                if dim == DimensionId::End {
                    return AttributeValue::Float(15.0);
                }
                const TRACK: &[(i64, f32)] = &[
                    (133, 1.0),
                    (11867, 1.0),
                    (13670, 4.0 / 15.0),
                    (22330, 4.0 / 15.0),
                ];
                let mult = sample_float_track(day_tick, 24_000, TRACK, false);
                let base = 15.0 * mult;
                // Vanilla `WeatherAttributes.java`: continuous alpha-blend toward 4.0F.
                let eff_rain = (rain - thunder).max(0.0);
                let after_rain = base + (4.0 - base) * (0.3125 * eff_rain);
                let final_val = after_rain + (4.0 - after_rain) * (0.52734375 * thunder);
                AttributeValue::Float(final_val)
            }
            EnvironmentAttribute::SkyLightFactor => {
                // Vanilla `DimensionTypes.java:125`: End = 0.0F, Nether = 0.0F.
                if dim != DimensionId::Overworld {
                    return AttributeValue::Float(0.0);
                }
                const TRACK: &[(i64, f32)] = &[(730, 1.0), (11270, 1.0), (13140, 0.24), (22860, 0.24)];
                let base = sample_float_track(day_tick, 24_000, TRACK, false);
                // Vanilla `WeatherAttributes.java`: continuous alpha-blend toward 0.24F.
                let eff_rain = (rain - thunder).max(0.0);
                let after_rain = base + (0.24 - base) * (0.3125 * eff_rain);
                let final_val = after_rain + (0.24 - after_rain) * (0.52734375 * thunder);
                AttributeValue::Float(final_val)
            }
            EnvironmentAttribute::StarBrightness => {
                if dim != DimensionId::Overworld {
                    return AttributeValue::Float(0.0);
                }
                const TRACK: &[(i64, f32)] = &[
                    (92, 0.037),
                    (627, 0.0),
                    (11373, 0.0),
                    (11732, 0.016),
                    (11959, 0.044),
                    (12399, 0.143),
                    (12729, 0.258),
                    (13228, 0.5),
                    (22772, 0.5),
                    (23032, 0.364),
                    (23356, 0.225),
                    (23758, 0.101),
                ];
                let eff_rain = (rain - thunder).max(0.0);
                let base = sample_float_track(day_tick, 24_000, TRACK, false);
                AttributeValue::Float(base * (1.0 - eff_rain) * (1.0 - thunder))
            }
            EnvironmentAttribute::SunAngle | EnvironmentAttribute::StarAngle => {
                if dim != DimensionId::Overworld {
                    return AttributeValue::Float(0.0);
                }
                let frac = ((day_tick - 6000).rem_euclid(24_000)) as f32 / 24_000.0;
                let eased = symmetric_cubic_bezier(0.362, 0.241, frac);
                AttributeValue::Float(eased * 360.0)
            }
            EnvironmentAttribute::MoonAngle => {
                if dim != DimensionId::Overworld {
                    return AttributeValue::Float(180.0);
                }
                let frac = ((day_tick - 6000).rem_euclid(24_000)) as f32 / 24_000.0;
                let eased = symmetric_cubic_bezier(0.362, 0.241, frac);
                AttributeValue::Float((eased * 360.0 + 180.0) % 360.0)
            }
            EnvironmentAttribute::VillagerActivity => {
                let act = if day_tick < 10 || day_tick >= 12000 {
                    ScheduleActivity::Rest
                } else if day_tick < 2000 {
                    ScheduleActivity::Idle
                } else if day_tick < 9000 {
                    ScheduleActivity::Work
                } else if day_tick < 11000 {
                    ScheduleActivity::Meet
                } else {
                    ScheduleActivity::Idle
                };
                AttributeValue::Activity(act)
            }
            EnvironmentAttribute::BabyVillagerActivity => {
                let act = if day_tick < 10 || day_tick >= 12000 {
                    ScheduleActivity::Rest
                } else if day_tick < 3000 {
                    ScheduleActivity::Idle
                } else if day_tick < 6000 {
                    ScheduleActivity::Play
                } else if day_tick < 10000 {
                    ScheduleActivity::Idle
                } else {
                    ScheduleActivity::Play
                };
                AttributeValue::Activity(act)
            }
        }
    }

    /// Vanilla 26.3 `Level.updateSkyBrightness`: `skyDarken = (int)(15.0F - SKY_LIGHT_LEVEL)`.
    #[inline]
    pub fn sky_darken(dim: DimensionId, ow_ticks: i64, rain_level: f32, thunder_raw: f32) -> u8 {
        match Self::sample_at(dim, ow_ticks, rain_level, thunder_raw, EnvironmentAttribute::SkyLightLevel) {
            AttributeValue::Float(v) => (15.0 - v.clamp(0.0, 15.0)) as u8,
            _ => 0,
        }
    }

    /// Vanilla 26.3 `SUN_ANGLE` in radians (`DaylightDetectorBlock.updateSignalStrength`).
    #[inline]
    pub fn sun_angle_rad(dim: DimensionId, ow_ticks: i64) -> f32 {
        match Self::sample_at(dim, ow_ticks, 0.0, 0.0, EnvironmentAttribute::SunAngle) {
            AttributeValue::Float(deg) => deg.to_radians(),
            _ => 0.0,
        }
    }

    /// Convenience bool sampler for boolean environment attributes.
    #[inline]
    pub fn sample_bool(dim: DimensionId, ow_ticks: i64, rain_level: f32, thunder_raw: f32, attr: EnvironmentAttribute) -> bool {
        matches!(Self::sample_at(dim, ow_ticks, rain_level, thunder_raw, attr), AttributeValue::Bool(true))
    }

    /// Convenience float sampler for float environment attributes.
    #[inline]
    pub fn sample_float(dim: DimensionId, ow_ticks: i64, rain_level: f32, thunder_raw: f32, attr: EnvironmentAttribute) -> f32 {
        match Self::sample_at(dim, ow_ticks, rain_level, thunder_raw, attr) {
            AttributeValue::Float(v) => v,
            _ => 0.0,
        }
    }

    /// Samples `attr` for `(dim, clocks, rain_level, thunder_level)` matching Vanilla 26.3
    /// `Timelines.bootstrap` + `DimensionType` + `WeatherAttributes`.
    pub fn sample(
        dim: DimensionId,
        clocks: &ServerClockManager,
        rain_level: f32,
        thunder_level: f32,
        attr: EnvironmentAttribute,
    ) -> AttributeValue {
        Self::sample_at(dim, clocks.total_ticks("minecraft:overworld"), rain_level, thunder_level, attr)
    }

    /// Evaluates Vanilla 26.3 loot/predicate condition `minecraft:environment_attribute_check`:
    /// compares the sampled `attribute` value against `expected` (`bool`, `f32`, or string enum name).
    pub fn check_condition(
        dim: DimensionId,
        clocks: &ServerClockManager,
        rain_level: f32,
        thunder_level: f32,
        attr_id: &str,
        expected: &AttributeValue,
    ) -> bool {
        let Some(attr) = EnvironmentAttribute::from_id(attr_id) else {
            return false;
        };
        let actual = Self::sample(dim, clocks, rain_level, thunder_level, attr);
        match (&actual, expected) {
            (AttributeValue::Float(a), AttributeValue::Float(b)) => (a - b).abs() < 1e-4,
            _ => actual == *expected,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moon_phase_timelines_clock_manager_and_attribute_check() {
        let mut clocks = ServerClockManager::vanilla();
        // Full moon at tick 0 -> brightness 1.0, surface slime chance 0.5.
        assert_eq!(MoonPhase::from_day_time(0), MoonPhase::FullMoon);
        assert_eq!(moon_brightness(0), 1.0);
        assert_eq!(surface_slime_spawn_chance(0), 0.5);
        assert!(is_full_moon(0));

        // New moon at day 4 (`4 * 24000 + 18000`) -> brightness 0.0, slime chance 0.0!
        let new_moon_tick = 4 * 24_000 + 18_000;
        clocks.set_total_ticks("minecraft:overworld", new_moon_tick);
        assert_eq!(MoonPhase::from_day_time(new_moon_tick), MoonPhase::NewMoon);
        assert_eq!(surface_slime_spawn_chance(new_moon_tick), 0.0);
        assert!(EnvironmentAttributeSystem::check_condition(
            DimensionId::Overworld,
            &clocks,
            0.0,
            0.0,
            "minecraft:visual/moon_phase",
            &AttributeValue::MoonPhase(MoonPhase::NewMoon),
        ));
        assert!(EnvironmentAttributeSystem::check_condition(
            DimensionId::Overworld,
            &clocks,
            0.0,
            0.0,
            "minecraft:gameplay/creaking_active",
            &AttributeValue::Bool(true),
        ));
        assert!(EnvironmentAttributeSystem::check_condition(
            DimensionId::Overworld,
            &clocks,
            0.0,
            0.0,
            "minecraft:gameplay/can_pillager_patrol_spawn",
            &AttributeValue::Bool(false),
        ));

        // Advance past day 5 (120000t) & move to `noon` marker (6000) -> patrol spawning enabled, monsters burn.
        clocks.set_total_ticks("minecraft:overworld", 120_000);
        let moved = clocks.move_to_marker("minecraft:overworld", "noon").expect("noon marker");
        assert_eq!(moved, 126_000);
        assert_eq!(
            EnvironmentAttributeSystem::sample(
                DimensionId::Overworld,
                &clocks,
                0.0,
                0.0,
                EnvironmentAttribute::CanPillagerPatrolSpawn
            ),
            AttributeValue::Bool(true)
        );
        assert_eq!(
            EnvironmentAttributeSystem::sample(
                DimensionId::Overworld,
                &clocks,
                0.0,
                0.0,
                EnvironmentAttribute::MonstersBurn
            ),
            AttributeValue::Bool(true)
        );
        assert_eq!(
            EnvironmentAttributeSystem::sample(
                DimensionId::Overworld,
                &clocks,
                0.0,
                0.0,
                EnvironmentAttribute::VillagerActivity
            ),
            AttributeValue::Activity(ScheduleActivity::Work)
        );
        assert_eq!(
            EnvironmentAttributeSystem::sample(
                DimensionId::Nether,
                &clocks,
                0.0,
                0.0,
                EnvironmentAttribute::WaterEvaporates
            ),
            AttributeValue::Bool(true)
        );

        // Vanilla 26.3 attribute ID, dimension defaults, and continuous weather alpha-blending:
        assert_eq!(EnvironmentAttribute::NetherPortalSpawnsPiglin.id(), "minecraft:gameplay/nether_portal_spawns_piglin");
        assert_eq!(
            EnvironmentAttributeSystem::sample(DimensionId::Nether, &clocks, 0.0, 0.0, EnvironmentAttribute::SkyLightLevel),
            AttributeValue::Float(4.0)
        );
        assert_eq!(
            EnvironmentAttributeSystem::sample(DimensionId::End, &clocks, 0.0, 0.0, EnvironmentAttribute::SkyLightLevel),
            AttributeValue::Float(15.0)
        );
        assert_eq!(
            EnvironmentAttributeSystem::sample(DimensionId::End, &clocks, 0.0, 0.0, EnvironmentAttribute::SkyLightFactor),
            AttributeValue::Float(0.0)
        );
        // Full rain at noon: SkyLightLevel = 11.5625, MonstersBurn stays true (day timeline only).
        assert_eq!(
            EnvironmentAttributeSystem::sample(DimensionId::Overworld, &clocks, 1.0, 0.0, EnvironmentAttribute::SkyLightLevel),
            AttributeValue::Float(11.5625)
        );
        assert_eq!(
            EnvironmentAttributeSystem::sample(DimensionId::Overworld, &clocks, 1.0, 1.0, EnvironmentAttribute::SkyLightLevel),
            AttributeValue::Float(9.19921875)
        );
        assert_eq!(
            EnvironmentAttributeSystem::sample(DimensionId::Overworld, &clocks, 1.0, 0.0, EnvironmentAttribute::MonstersBurn),
            AttributeValue::Bool(true)
        );
        if let AttributeValue::Float(f) = EnvironmentAttributeSystem::sample(DimensionId::Overworld, &clocks, 1.0, 0.0, EnvironmentAttribute::SkyLightFactor) {
            let expected = 1.0 + (0.24 - 1.0) * 0.3125;
            assert!((f - expected).abs() < 1e-6, "got {f}, expected {expected}");
        } else {
            panic!("expected Float");
        }
    }
}
