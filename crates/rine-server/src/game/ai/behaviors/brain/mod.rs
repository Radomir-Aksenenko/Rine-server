//! Vanilla 26.3 `Brain` / `MemoryModuleType` / `SensorType` / `Activity` framework
//! (`net.minecraft.world.entity.ai.Brain`).
//!
//! Designed for zero-allocation hot-path ticking:
//! - All 26 Vanilla 26.3 `Activity` values packed into a 32-bit `ActivitySet` bitmask
//! - Flat inline memory entries with per-entry TTL (`i64::MAX` = permanent)
//! - Periodic sensors with staggered initial cooldowns (`randomlyDelayStart`)
//! - Exact Vanilla 26.3 activity switching (`set_active_activity_from_first_valid`),
//!   memory requirements (`MemoryStatus`), stop-memory erasure, and 20-tick schedule updates
//! - Vanilla NBT roundtrip under `Brain.memories`

pub mod anger;
pub mod schedule;
pub mod vibration;

#[allow(unused_imports)]
pub use anger::{AngerState, AngerUpdateOut, NeutralKind, NO_ANGER_END_TIME};
#[allow(unused_imports)]
pub use schedule::{poi_type_of_state, BrainSchedule, Occupancy, PoiManager, PoiRecord, PoiType};
#[allow(unused_imports)]
pub use vibration::{
    block_occludes_vibration, is_occluded, redstone_strength_for_distance, DeliveredVibration, GameEvent,
    GameEventContext, VibrationData, VibrationDispatcher, VibrationInfo, VibrationListenerKind, VibrationSelector,
};

use super::super::mobs::next_int;
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use rine_world::DimensionId;
use uuid::Uuid;

/// Vanilla `Brain.SCHEDULE_UPDATE_DELAY` (20 ticks).
pub const SCHEDULE_UPDATE_DELAY: i64 = 20;

/// Exact Vanilla 26.3 `net.minecraft.world.entity.schedule.Activity` (26 activities).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Activity {
    Core = 0,
    Idle = 1,
    Work = 2,
    Play = 3,
    Rest = 4,
    Meet = 5,
    Panic = 6,
    Raid = 7,
    PreRaid = 8,
    Hide = 9,
    Fight = 10,
    Celebrate = 11,
    AdmireItem = 12,
    Avoid = 13,
    Ride = 14,
    PlayDead = 15,
    LongJump = 16,
    Ram = 17,
    Tongue = 18,
    Swim = 19,
    LaySpawn = 20,
    Sniff = 21,
    Investigate = 22,
    Roar = 23,
    Emerge = 24,
    Dig = 25,
}

impl Activity {
    #[inline]
    pub const fn bit(self) -> u32 {
        1u32 << (self as u8)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Idle => "idle",
            Self::Work => "work",
            Self::Play => "play",
            Self::Rest => "rest",
            Self::Meet => "meet",
            Self::Panic => "panic",
            Self::Raid => "raid",
            Self::PreRaid => "pre_raid",
            Self::Hide => "hide",
            Self::Fight => "fight",
            Self::Celebrate => "celebrate",
            Self::AdmireItem => "admire_item",
            Self::Avoid => "avoid",
            Self::Ride => "ride",
            Self::PlayDead => "play_dead",
            Self::LongJump => "long_jump",
            Self::Ram => "ram",
            Self::Tongue => "tongue",
            Self::Swim => "swim",
            Self::LaySpawn => "lay_spawn",
            Self::Sniff => "sniff",
            Self::Investigate => "investigate",
            Self::Roar => "roar",
            Self::Emerge => "emerge",
            Self::Dig => "dig",
        }
    }
}

/// Zero-allocation bitset of `Activity` values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActivitySet(u32);

impl ActivitySet {
    pub const EMPTY: Self = Self(0);

    #[inline]
    pub const fn single(a: Activity) -> Self {
        Self(a.bit())
    }

    #[inline]
    pub fn insert(&mut self, a: Activity) {
        self.0 |= a.bit();
    }

    #[inline]
    pub fn remove(&mut self, a: Activity) {
        self.0 &= !a.bit();
    }

    #[inline]
    pub const fn contains(self, a: Activity) -> bool {
        (self.0 & a.bit()) != 0
    }

    #[inline]
    pub fn clear(&mut self) {
        self.0 = 0;
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// Vanilla `MemoryStatus`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryStatus {
    ValuePresent,
    ValueAbsent,
    Registered,
}

/// Vanilla 26.3 `MemoryModuleType` catalog covering all Brain-based mobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MemoryModuleType {
    Home = 0,
    JobSite = 1,
    PotentialJobSite = 2,
    MeetingPoint = 3,
    WalkTarget = 4,
    LookTarget = 5,
    AttackTarget = 6,
    AttackCoolingDown = 7,
    InteractionTarget = 8,
    BreedTarget = 9,
    HurtBy = 10,
    HurtByEntity = 11,
    AvoidTarget = 12,
    NearestHostile = 13,
    NearestVisiblePlayer = 14,
    NearestVisibleAttackablePlayer = 15,
    NearestVisibleWantedItem = 16,
    LastSlept = 17,
    LastWoken = 18,
    LastWorkedAtPoi = 19,
    GolemDetectedRecently = 20,
    HeardBellTime = 21,
    CantReachWalkTargetSince = 22,
    AdmiringItem = 23,
    AdmiringDisabled = 24,
    HuntedRecently = 25,
    CelebrateLocation = 26,
    Dancing = 27,
    NearestRepellent = 28,
    Pacified = 29,
    RoarTarget = 30,
    DisturbanceLocation = 31,
    RecentProjectile = 32,
    IsSniffing = 33,
    IsEmerging = 34,
    RoarSoundDelay = 35,
    DigCooldown = 36,
    RoarSoundCooldown = 37,
    SniffCooldown = 38,
    TouchCooldown = 39,
    VibrationCooldown = 40,
    SonicBoomCooldown = 41,
    SonicBoomSoundCooldown = 42,
    SonicBoomSoundDelay = 43,
    LikedPlayer = 44,
    LikedNoteblockPosition = 45,
    LikedNoteblockCooldownTicks = 46,
    ItemPickupCooldownTicks = 47,
    PlayDeadTicks = 48,
    TemptingPlayer = 49,
    TemptationCooldownTicks = 50,
    IsTempted = 51,
    LongJumpCoolingDown = 52,
    LongJumpMidJump = 53,
    RamCooldownTicks = 54,
    RamTarget = 55,
    IsPregnant = 56,
    IsInWater = 57,
    SnifferDigging = 58,
    SnifferHappy = 59,
    SnifferExploredPositions = 60,
    DangerDetectedRecently = 61,
    BreezeJumpCooldown = 62,
    BreezeShoot = 63,
    BreezeShootCharging = 64,
    BreezeShootRecovering = 65,
    BreezeShootCooldown = 66,
    BreezeJumpInhaling = 67,
    BreezeJumpTarget = 68,
    BreezeLeavingWater = 69,
    TransportItemsCooldownTicks = 70,
    VisitedBlockPositions = 71,
    UnreachableTransportBlockPositions = 72,
    GazeCooldownTicks = 73,
    ChargeCooldownTicks = 74,
    AttackTargetCooldown = 75,
}

impl MemoryModuleType {
    pub const fn nbt_key(self) -> Option<&'static str> {
        match self {
            Self::Home => Some("minecraft:home"),
            Self::JobSite => Some("minecraft:job_site"),
            Self::PotentialJobSite => Some("minecraft:potential_job_site"),
            Self::MeetingPoint => Some("minecraft:meeting_point"),
            Self::LastSlept => Some("minecraft:last_slept"),
            Self::LastWoken => Some("minecraft:last_woken"),
            Self::LastWorkedAtPoi => Some("minecraft:last_worked_at_poi"),
            Self::GolemDetectedRecently => Some("minecraft:golem_detected_recently"),
            Self::AdmiringItem => Some("minecraft:admiring_item"),
            Self::AdmiringDisabled => Some("minecraft:admiring_disabled"),
            Self::HuntedRecently => Some("minecraft:hunted_recently"),
            Self::DigCooldown => Some("minecraft:dig_cooldown"),
            Self::LikedPlayer => Some("minecraft:liked_player"),
            Self::LikedNoteblockPosition => Some("minecraft:liked_noteblock"),
            Self::LikedNoteblockCooldownTicks => Some("minecraft:liked_noteblock_cooldown_ticks"),
            Self::ItemPickupCooldownTicks => Some("minecraft:item_pickup_cooldown_ticks"),
            Self::PlayDeadTicks => Some("minecraft:play_dead_ticks"),
            Self::TemptationCooldownTicks => Some("minecraft:temptation_cooldown_ticks"),
            Self::LongJumpCoolingDown => Some("minecraft:long_jump_cooling_down"),
            Self::RamCooldownTicks => Some("minecraft:ram_cooldown_ticks"),
            Self::IsPregnant => Some("minecraft:is_pregnant"),
            Self::DangerDetectedRecently => Some("minecraft:danger_detected_recently"),
            Self::TransportItemsCooldownTicks => Some("minecraft:transport_items_cooldown_ticks"),
            Self::GazeCooldownTicks => Some("minecraft:gaze_cooldown_ticks"),
            Self::ChargeCooldownTicks => Some("minecraft:charge_cooldown_ticks"),
            _ => None,
        }
    }

    pub fn from_nbt_key(key: &str) -> Option<Self> {
        let short = key.strip_prefix("minecraft:").unwrap_or(key);
        match short {
            "home" => Some(Self::Home),
            "job_site" => Some(Self::JobSite),
            "potential_job_site" => Some(Self::PotentialJobSite),
            "meeting_point" => Some(Self::MeetingPoint),
            "last_slept" => Some(Self::LastSlept),
            "last_woken" => Some(Self::LastWoken),
            "last_worked_at_poi" => Some(Self::LastWorkedAtPoi),
            "golem_detected_recently" => Some(Self::GolemDetectedRecently),
            "admiring_item" => Some(Self::AdmiringItem),
            "admiring_disabled" => Some(Self::AdmiringDisabled),
            "hunted_recently" => Some(Self::HuntedRecently),
            "dig_cooldown" => Some(Self::DigCooldown),
            "liked_player" => Some(Self::LikedPlayer),
            "liked_noteblock" => Some(Self::LikedNoteblockPosition),
            "liked_noteblock_cooldown_ticks" => Some(Self::LikedNoteblockCooldownTicks),
            "item_pickup_cooldown_ticks" => Some(Self::ItemPickupCooldownTicks),
            "play_dead_ticks" => Some(Self::PlayDeadTicks),
            "temptation_cooldown_ticks" => Some(Self::TemptationCooldownTicks),
            "long_jump_cooling_down" => Some(Self::LongJumpCoolingDown),
            "ram_cooldown_ticks" => Some(Self::RamCooldownTicks),
            "is_pregnant" => Some(Self::IsPregnant),
            "danger_detected_recently" => Some(Self::DangerDetectedRecently),
            "transport_items_cooldown_ticks" => Some(Self::TransportItemsCooldownTicks),
            "gaze_cooldown_ticks" => Some(Self::GazeCooldownTicks),
            "charge_cooldown_ticks" => Some(Self::ChargeCooldownTicks),
            _ => None,
        }
    }
}

/// Compact typed memory value stored inside a `BrainState` memory slot.
#[derive(Clone, Debug, PartialEq)]
pub enum MemoryValue {
    Unit,
    Bool(bool),
    Int(i32),
    Long(i64),
    Entity(i32),
    Uuid(Uuid),
    BlockPos(BlockPos),
    GlobalPos(DimensionId, BlockPos),
    WalkTarget { pos: [f64; 3], speed: f32, close_enough: i32 },
    PosList(Vec<BlockPos>),
}

/// Vanilla `ExpirableValue`: `ttl == i64::MAX` means permanent; `ttl > 0` ticks down to 0 and expires.
#[derive(Clone, Debug)]
struct MemorySlot {
    key: MemoryModuleType,
    value: Option<MemoryValue>,
    ttl: i64,
}

impl MemorySlot {
    #[inline]
    fn tick(&mut self) {
        if self.value.is_some() && self.ttl != i64::MAX {
            self.ttl -= 1;
            if self.ttl <= 0 {
                self.value = None;
                self.ttl = 0;
            }
        }
    }
}

/// Vanilla 26.3 `SensorType` catalog with exact scan rates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SensorType {
    NearestLivingEntities = 0,
    NearestPlayers = 1,
    NearestItems = 2,
    NearestBed = 3,
    HurtBy = 4,
    VillagerHostiles = 5,
    VillagerBabies = 6,
    GolemDetected = 7,
    PiglinSpecific = 8,
    PiglinBruteSpecific = 9,
    HoglinSpecific = 10,
    WardenEntity = 11,
    BreezeAttackEntity = 12,
    FrogAttackables = 13,
    AxolotlAttackables = 14,
    IsInWater = 15,
    Tempting = 16,
    ArmadilloScareDetected = 17,
    SnifferTemptations = 18,
    CopperGolemContainers = 19,
    HappyGhastTemptations = 20,
    NautilusTemptations = 21,
}

impl SensorType {
    /// Vanilla `Sensor.scanRate` in ticks.
    #[inline]
    pub const fn scan_rate(self) -> i32 {
        match self {
            Self::NearestBed => 40,
            Self::GolemDetected => 200,
            Self::Tempting | Self::SnifferTemptations | Self::HappyGhastTemptations | Self::NautilusTemptations => 10,
            _ => 20,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct SensorEntry {
    kind: SensorType,
    cooldown: i32,
}

/// Activity rule describing required memory statuses and memories erased on stop.
#[derive(Clone, Debug)]
pub struct ActivityRule {
    pub activity: Activity,
    pub requirements: Vec<(MemoryModuleType, MemoryStatus)>,
    pub erase_on_stop: Vec<MemoryModuleType>,
}

/// Snapshot passed to sensor callbacks during `BrainState::tick`.
pub struct SensorInput<'a> {
    pub game_time: i64,
    pub day_time: i64,
    pub dim: DimensionId,
    pub pos: [f64; 3],
    pub in_water: bool,
    pub hurt_by_eid: Option<i32>,
    pub nearest_player_eid: Option<i32>,
    pub nearest_hostile_eid: Option<i32>,
    pub nearest_item_pos: Option<[f64; 3]>,
    pub poi: Option<&'a PoiManager>,
}

/// Compact, zero-hot-path-allocation Vanilla 26.3 `Brain`.
#[derive(Clone, Debug)]
pub struct BrainState {
    memories: Vec<MemorySlot>,
    sensors: Vec<SensorEntry>,
    rules: Vec<ActivityRule>,
    core_activities: ActivitySet,
    active_activities: ActivitySet,
    default_activity: Activity,
    schedule: BrainSchedule,
    last_schedule_update: i64,
}

impl Default for BrainState {
    fn default() -> Self {
        Self::new()
    }
}

impl BrainState {
    pub fn new() -> Self {
        let mut active = ActivitySet::EMPTY;
        active.insert(Activity::Core);
        active.insert(Activity::Idle);
        Self {
            memories: Vec::new(),
            sensors: Vec::new(),
            rules: Vec::new(),
            core_activities: ActivitySet::single(Activity::Core),
            active_activities: active,
            default_activity: Activity::Idle,
            schedule: BrainSchedule::None,
            last_schedule_update: -9999,
        }
    }

    /// Registers a memory module type so `MemoryStatus::Registered` and `ValueAbsent` work.
    pub fn register_memory(&mut self, key: MemoryModuleType) {
        if !self.memories.iter().any(|m| m.key == key) {
            self.memories.push(MemorySlot { key, value: None, ttl: 0 });
        }
    }

    /// Registers a sensor with Vanilla `Sensor.randomlyDelayStart`.
    pub fn register_sensor(&mut self, kind: SensorType, rng: &mut u64) {
        if !self.sensors.iter().any(|s| s.kind == kind) {
            let delay = next_int(rng, kind.scan_rate().max(1));
            self.sensors.push(SensorEntry { kind, cooldown: delay });
        }
    }

    pub fn add_activity_rule(&mut self, rule: ActivityRule) {
        if let Some(existing) = self.rules.iter_mut().find(|r| r.activity == rule.activity) {
            *existing = rule;
        } else {
            self.rules.push(rule);
        }
    }

    #[inline]
    pub fn set_core_activities(&mut self, set: ActivitySet) {
        self.core_activities = set;
    }

    #[inline]
    pub fn set_default_activity(&mut self, act: Activity) {
        self.default_activity = act;
    }

    #[inline]
    pub const fn active_activities(&self) -> ActivitySet {
        self.active_activities
    }

    #[inline]
    pub const fn is_active(&self, act: Activity) -> bool {
        self.active_activities.contains(act)
    }

    /// Sets a permanent memory value (`Brain.setMemory`).
    pub fn set_memory(&mut self, key: MemoryModuleType, value: MemoryValue) {
        self.set_memory_with_expiry(key, value, i64::MAX);
    }

    /// Sets an expiring memory value (`Brain.setMemoryWithExpiry`).
    pub fn set_memory_with_expiry(&mut self, key: MemoryModuleType, value: MemoryValue, ttl: i64) {
        if ttl <= 0 {
            self.erase_memory(key);
            return;
        }
        if let Some(slot) = self.memories.iter_mut().find(|m| m.key == key) {
            slot.value = Some(value);
            slot.ttl = ttl;
        } else {
            self.memories.push(MemorySlot {
                key,
                value: Some(value),
                ttl,
            });
        }
    }

    /// Erases a memory value (`Brain.eraseMemory`).
    pub fn erase_memory(&mut self, key: MemoryModuleType) {
        if let Some(slot) = self.memories.iter_mut().find(|m| m.key == key) {
            slot.value = None;
            slot.ttl = 0;
        }
    }

    #[inline]
    pub fn get_memory(&self, key: MemoryModuleType) -> Option<&MemoryValue> {
        self.memories.iter().find(|m| m.key == key).and_then(|m| m.value.as_ref())
    }

    #[inline]
    pub fn has_memory(&self, key: MemoryModuleType) -> bool {
        self.get_memory(key).is_some()
    }

    #[inline]
    pub fn memory_ttl(&self, key: MemoryModuleType) -> i64 {
        self.memories
            .iter()
            .find(|m| m.key == key && m.value.is_some())
            .map_or(0, |m| m.ttl)
    }

    /// Exact Vanilla `Brain.checkMemory`.
    #[inline]
    pub fn check_memory(&self, key: MemoryModuleType, status: MemoryStatus) -> bool {
        let Some(slot) = self.memories.iter().find(|m| m.key == key) else {
            return false;
        };
        match status {
            MemoryStatus::Registered => true,
            MemoryStatus::ValuePresent => slot.value.is_some(),
            MemoryStatus::ValueAbsent => slot.value.is_none(),
        }
    }

    /// Vanilla `Brain.activityRequirementsAreMet`.
    pub fn activity_requirements_met(&self, act: Activity) -> bool {
        let Some(rule) = self.rules.iter().find(|r| r.activity == act) else {
            return true;
        };
        rule.requirements.iter().all(|&(k, st)| self.check_memory(k, st))
    }

    /// Vanilla `Brain.setActiveActivityIfPossible`.
    pub fn set_active_activity_if_possible(&mut self, act: Activity) -> bool {
        if self.activity_requirements_met(act) {
            self.set_active_activity(act);
            true
        } else {
            self.use_default_activity();
            false
        }
    }

    /// Vanilla `Brain.setActiveActivityToFirstValid`.
    pub fn set_active_activity_to_first_valid(&mut self, candidates: &[Activity]) {
        for &act in candidates {
            if self.activity_requirements_met(act) {
                self.set_active_activity(act);
                return;
            }
        }
        self.use_default_activity();
    }

    /// Vanilla `Brain.useDefaultActivity`.
    pub fn use_default_activity(&mut self) {
        self.set_active_activity(self.default_activity);
    }

    fn set_active_activity(&mut self, act: Activity) {
        if self.active_activities.contains(act) {
            return;
        }
        self.erase_memories_for_other_activities_than(act);
        self.active_activities.clear();
        self.active_activities = self.core_activities;
        self.active_activities.insert(act);
    }

    fn erase_memories_for_other_activities_than(&mut self, kept: Activity) {
        // Collect memory types to erase without heap allocation via fixed stack buffer.
        let mut to_erase = [MemoryModuleType::Home; 16];
        let mut n = 0usize;
        for rule in &self.rules {
            if rule.activity != kept && self.active_activities.contains(rule.activity) {
                for &mem in &rule.erase_on_stop {
                    if n < to_erase.len() {
                        to_erase[n] = mem;
                        n += 1;
                    }
                }
            }
        }
        for &mem in &to_erase[..n] {
            self.erase_memory(mem);
        }
    }

    /// Exact Vanilla `Brain.updateActivityFromSchedule` (throttled to every 20 ticks).
    pub fn update_activity_from_schedule(&mut self, game_time: i64, day_time: i64) {
        if game_time - self.last_schedule_update > SCHEDULE_UPDATE_DELAY {
            self.last_schedule_update = game_time;
            if let Some(scheduled) = self.schedule.activity_at(day_time) {
                if !self.active_activities.contains(scheduled) {
                    self.set_active_activity_if_possible(scheduled);
                }
            }
        }
    }

    /// Runs one full Brain tick:
    /// 1. `forgetOutdatedMemories` (decrement TTLs and expire)
    /// 2. `tickSensors` (fire due sensors and populate memories)
    /// 3. `updateActivityFromSchedule` (if scheduled)
    pub fn tick(&mut self, input: &SensorInput<'_>) {
        // 1. Decrement TTLs
        for slot in &mut self.memories {
            slot.tick();
        }

        // 2. Tick sensors
        let mut fired = [SensorType::NearestLivingEntities; 8];
        let mut n_fired = 0usize;
        for s in &mut self.sensors {
            s.cooldown -= 1;
            if s.cooldown <= 0 {
                s.cooldown = s.kind.scan_rate();
                if n_fired < fired.len() {
                    fired[n_fired] = s.kind;
                    n_fired += 1;
                }
            }
        }
        for &sensor in &fired[..n_fired] {
            self.run_sensor(sensor, input);
        }

        // 3. Schedule update
        if self.schedule != BrainSchedule::None {
            self.update_activity_from_schedule(input.game_time, input.day_time);
        }
    }

    fn run_sensor(&mut self, sensor: SensorType, input: &SensorInput<'_>) {
        match sensor {
            SensorType::HurtBy => {
                if let Some(eid) = input.hurt_by_eid {
                    self.set_memory(MemoryModuleType::HurtByEntity, MemoryValue::Entity(eid));
                } else {
                    self.erase_memory(MemoryModuleType::HurtByEntity);
                }
            }
            SensorType::NearestPlayers => {
                if let Some(eid) = input.nearest_player_eid {
                    self.set_memory(MemoryModuleType::NearestVisiblePlayer, MemoryValue::Entity(eid));
                } else {
                    self.erase_memory(MemoryModuleType::NearestVisiblePlayer);
                }
            }
            SensorType::VillagerHostiles => {
                if let Some(eid) = input.nearest_hostile_eid {
                    self.set_memory(MemoryModuleType::NearestHostile, MemoryValue::Entity(eid));
                } else {
                    self.erase_memory(MemoryModuleType::NearestHostile);
                }
            }
            SensorType::NearestBed => {
                if let Some(poi) = input.poi {
                    let origin = BlockPos::new(
                        input.pos[0].floor() as i32,
                        input.pos[1].floor() as i32,
                        input.pos[2].floor() as i32,
                    );
                    if let Some(bed) = poi.find_closest(input.dim, origin, 48, |k| k == PoiType::Home, Occupancy::HasSpace) {
                        self.set_memory(MemoryModuleType::Home, MemoryValue::GlobalPos(input.dim, bed.pos));
                    }
                }
            }
            SensorType::IsInWater => {
                if input.in_water {
                    self.set_memory(MemoryModuleType::IsInWater, MemoryValue::Unit);
                } else {
                    self.erase_memory(MemoryModuleType::IsInWater);
                }
            }
            SensorType::NearestItems => {
                if let Some(p) = input.nearest_item_pos {
                    self.set_memory(
                        MemoryModuleType::WalkTarget,
                        MemoryValue::WalkTarget {
                            pos: p,
                            speed: 0.6,
                            close_enough: 1,
                        },
                    );
                }
            }
            _ => {}
        }
    }

    /// Serializes persistent memories into Vanilla 26.3 `Brain: { memories: { ... } }` NBT compound.
    pub fn save_nbt(&self) -> Tag {
        let mut mems = Tag::compound();
        for slot in &self.memories {
            let Some(val) = &slot.value else { continue };
            let Some(key) = slot.key.nbt_key() else { continue };
            let Some(val_tag) = encode_memory_value(val) else { continue };
            let mut entry = Tag::compound();
            entry.put("value", val_tag);
            if slot.ttl != i64::MAX {
                entry.put("ttl", Tag::Long(slot.ttl));
            }
            mems.put(key, entry);
        }
        let mut brain = Tag::compound();
        brain.put("memories", mems);
        brain
    }

    /// Loads memories from Vanilla 26.3 `Brain: { memories: { ... } }` NBT compound.
    pub fn load_nbt(&mut self, brain_tag: &Tag) {
        let Some(Tag::Compound(entries)) = brain_tag.get("memories") else {
            return;
        };
        for (k, v) in entries {
            let Some(mem_ty) = MemoryModuleType::from_nbt_key(k) else { continue };
            let Some(raw_val) = v.get("value") else { continue };
            let ttl = v.get("ttl").and_then(Tag::as_long).unwrap_or(i64::MAX);
            if let Some(val) = decode_memory_value(mem_ty, raw_val) {
                self.set_memory_with_expiry(mem_ty, val, ttl);
            }
        }
    }
}

fn encode_memory_value(val: &MemoryValue) -> Option<Tag> {
    match val {
        MemoryValue::Unit => Some(Tag::compound()),
        MemoryValue::Bool(b) => Some(Tag::Byte(i8::from(*b))),
        MemoryValue::Int(i) => Some(Tag::Int(*i)),
        MemoryValue::Long(l) => Some(Tag::Long(*l)),
        MemoryValue::Uuid(u) => {
            let b = u.as_bytes();
            Some(Tag::IntArray(vec![
                i32::from_be_bytes([b[0], b[1], b[2], b[3]]),
                i32::from_be_bytes([b[4], b[5], b[6], b[7]]),
                i32::from_be_bytes([b[8], b[9], b[10], b[11]]),
                i32::from_be_bytes([b[12], b[13], b[14], b[15]]),
            ]))
        }
        MemoryValue::BlockPos(p) => Some(Tag::IntArray(vec![p.x, p.y, p.z])),
        MemoryValue::GlobalPos(dim, p) => {
            let mut c = Tag::compound();
            c.put("dimension", Tag::String(dim.key().to_string()));
            c.put("pos", Tag::IntArray(vec![p.x, p.y, p.z]));
            Some(c)
        }
        MemoryValue::Entity(_) | MemoryValue::WalkTarget { .. } | MemoryValue::PosList(_) => None,
    }
}

fn decode_memory_value(ty: MemoryModuleType, tag: &Tag) -> Option<MemoryValue> {
    match ty {
        MemoryModuleType::Home
        | MemoryModuleType::JobSite
        | MemoryModuleType::PotentialJobSite
        | MemoryModuleType::MeetingPoint
        | MemoryModuleType::LikedNoteblockPosition => {
            let dim_str = tag.get("dimension").and_then(Tag::as_str).unwrap_or("minecraft:overworld");
            let dim = DimensionId::from_key(dim_str).unwrap_or(DimensionId::Overworld);
            let Tag::IntArray(arr) = tag.get("pos")? else { return None };
            if arr.len() != 3 {
                return None;
            }
            Some(MemoryValue::GlobalPos(dim, BlockPos::new(arr[0], arr[1], arr[2])))
        }
        MemoryModuleType::LastSlept | MemoryModuleType::LastWoken | MemoryModuleType::LastWorkedAtPoi => {
            Some(MemoryValue::Long(tag.as_long()?))
        }
        MemoryModuleType::LikedPlayer => {
            let Tag::IntArray(arr) = tag else { return None };
            if arr.len() != 4 {
                return None;
            }
            let mut bytes = [0u8; 16];
            for (i, &v) in arr.iter().enumerate() {
                bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
            }
            Some(MemoryValue::Uuid(Uuid::from_bytes(bytes)))
        }
        MemoryModuleType::GolemDetectedRecently
        | MemoryModuleType::AdmiringItem
        | MemoryModuleType::AdmiringDisabled
        | MemoryModuleType::HuntedRecently
        | MemoryModuleType::DangerDetectedRecently => Some(MemoryValue::Bool(tag.as_byte().unwrap_or(0) != 0)),
        MemoryModuleType::DigCooldown | MemoryModuleType::IsPregnant => Some(MemoryValue::Unit),
        _ => tag.as_int().map(MemoryValue::Int),
    }
}

impl BrainState {
    /// Builds a Vanilla 26.3 adult or baby Villager `BrainState` with schedule and activity rules.
    pub fn villager(is_baby: bool, rng: &mut u64) -> Self {
        let mut b = Self::new();
        for mem in [
            MemoryModuleType::Home,
            MemoryModuleType::JobSite,
            MemoryModuleType::PotentialJobSite,
            MemoryModuleType::MeetingPoint,
            MemoryModuleType::WalkTarget,
            MemoryModuleType::LookTarget,
            MemoryModuleType::HurtByEntity,
            MemoryModuleType::NearestHostile,
            MemoryModuleType::NearestVisiblePlayer,
            MemoryModuleType::LastSlept,
            MemoryModuleType::LastWoken,
            MemoryModuleType::LastWorkedAtPoi,
            MemoryModuleType::GolemDetectedRecently,
            MemoryModuleType::HeardBellTime,
        ] {
            b.register_memory(mem);
        }
        b.register_sensor(SensorType::NearestPlayers, rng);
        b.register_sensor(SensorType::VillagerHostiles, rng);
        b.register_sensor(SensorType::HurtBy, rng);
        b.register_sensor(SensorType::NearestBed, rng);
        b.register_sensor(SensorType::GolemDetected, rng);
        b.add_activity_rule(ActivityRule {
            activity: Activity::Work,
            requirements: vec![(MemoryModuleType::JobSite, MemoryStatus::ValuePresent)],
            erase_on_stop: vec![MemoryModuleType::WalkTarget],
        });
        b.add_activity_rule(ActivityRule {
            activity: Activity::Rest,
            requirements: vec![(MemoryModuleType::Home, MemoryStatus::ValuePresent)],
            erase_on_stop: vec![MemoryModuleType::WalkTarget],
        });
        b.add_activity_rule(ActivityRule {
            activity: Activity::Meet,
            requirements: vec![(MemoryModuleType::MeetingPoint, MemoryStatus::ValuePresent)],
            erase_on_stop: vec![MemoryModuleType::WalkTarget],
        });
        b.add_activity_rule(ActivityRule {
            activity: Activity::Panic,
            requirements: vec![],
            erase_on_stop: vec![MemoryModuleType::WalkTarget],
        });
        b.schedule = if is_baby {
            BrainSchedule::VillagerBaby
        } else {
            BrainSchedule::VillagerAdult
        };
        b
    }
}

/// Convenience constructor for Vanilla 26.3 adult or baby Villager `BrainState`.
#[inline]
pub fn villager_brain(is_baby: bool, rng: &mut u64) -> BrainState {
    BrainState::villager(is_baby, rng)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brain_memory_expiry_activity_switch_and_nbt_roundtrip() {
        let mut rng = 42u64;
        let mut brain = villager_brain(false, &mut rng);
        let bed_pos = BlockPos::new(10, 64, 20);
        let job_pos = BlockPos::new(15, 64, 20);
        let bell_pos = BlockPos::new(12, 64, 25);
        brain.set_memory(MemoryModuleType::Home, MemoryValue::GlobalPos(DimensionId::Overworld, bed_pos));
        brain.set_memory(MemoryModuleType::JobSite, MemoryValue::GlobalPos(DimensionId::Overworld, job_pos));
        brain.set_memory(MemoryModuleType::MeetingPoint, MemoryValue::GlobalPos(DimensionId::Overworld, bell_pos));
        brain.set_memory_with_expiry(MemoryModuleType::GolemDetectedRecently, MemoryValue::Bool(true), 2);

        // Villager schedule transitions by day_time:
        // 2500 -> WORK, 9500 -> MEET, 13000 -> REST
        let input_work = SensorInput {
            game_time: 100,
            day_time: 2500,
            dim: DimensionId::Overworld,
            pos: [10.0, 64.0, 20.0],
            in_water: false,
            hurt_by_eid: None,
            nearest_player_eid: None,
            nearest_hostile_eid: None,
            nearest_item_pos: None,
            poi: None,
        };
        brain.tick(&input_work);
        assert!(brain.is_active(Activity::Core));
        assert!(brain.is_active(Activity::Work));
        assert!(brain.has_memory(MemoryModuleType::GolemDetectedRecently));

        let input_meet = SensorInput { game_time: 130, day_time: 9500, ..input_work };
        brain.tick(&input_meet);
        assert!(brain.is_active(Activity::Meet));
        // TTL=2 expired after 2 ticks
        assert!(!brain.has_memory(MemoryModuleType::GolemDetectedRecently));

        let input_rest = SensorInput { game_time: 160, day_time: 13_000, ..input_work };
        brain.tick(&input_rest);
        assert!(brain.is_active(Activity::Rest));

        // NBT roundtrip
        let nbt = brain.save_nbt();
        let mut loaded = villager_brain(false, &mut rng);
        loaded.load_nbt(&nbt);
        assert_eq!(
            loaded.get_memory(MemoryModuleType::Home),
            Some(&MemoryValue::GlobalPos(DimensionId::Overworld, bed_pos))
        );
        assert_eq!(
            loaded.get_memory(MemoryModuleType::MeetingPoint),
            Some(&MemoryValue::GlobalPos(DimensionId::Overworld, bell_pos))
        );
    }

    #[test]
    fn poi_manager_48_block_search_occupancy_and_village_sections() {
        rine_data::init();
        let mut poi = PoiManager::new();
        let bed = BlockPos::new(40, 64, 0);
        let bell = BlockPos::new(10, 64, 0);
        poi.add(DimensionId::Overworld, bed, PoiType::Home);
        poi.add(DimensionId::Overworld, bell, PoiType::Meeting);

        // Search 48 blocks away finds bed
        let found = poi.find_closest(
            DimensionId::Overworld,
            BlockPos::new(0, 64, 0),
            48,
            |k| k == PoiType::Home,
            Occupancy::HasSpace,
        );
        assert_eq!(found.map(|r| r.pos), Some(bed));
        assert!(!poi.is_village(DimensionId::Overworld, bed), "unclaimed bed is not a village yet");

        assert!(poi.take(DimensionId::Overworld, bed, |k| k == PoiType::Home));
        assert!(!poi.take(DimensionId::Overworld, bed, |k| k == PoiType::Home), "ticket already claimed");
        assert!(poi.is_village(DimensionId::Overworld, bed));
        assert!(poi.is_village(DimensionId::Overworld, BlockPos::new(50, 64, 0)));
        assert!(poi.release(DimensionId::Overworld, bed));
        assert!(!poi.is_village(DimensionId::Overworld, bed));
    }

    #[test]
    fn neutral_mob_anger_timer_universal_anger_forgive_and_nbt() {
        let mut rng = 123u64;
        let player_a = Uuid::from_u128(1);
        let player_b = Uuid::from_u128(2);
        let mut anger = AngerState::new(NeutralKind::Wolf);

        anger.start_persistent_anger_timer(1000, &mut rng);
        anger.set_angry_at(Some(player_a));
        assert!(anger.is_angry(1000));
        assert!(anger.is_angry_at(player_a, true, true, 1000, false));
        assert!(!anger.is_angry_at(player_b, true, true, 1000, false));

        // NBT roundtrip
        let mut tag = Tag::compound();
        anger.save_nbt(&mut tag);
        let mut restored = AngerState::new(NeutralKind::Wolf);
        restored.load_nbt(&tag, 1000);
        assert_eq!(restored.anger_end_time(), anger.anger_end_time());
        assert_eq!(restored.angry_at(), Some(player_a));

        // Legacy AngerTime support
        let mut legacy = Tag::compound();
        legacy.put("AngerTime", Tag::Int(500));
        let mut leg_state = AngerState::new(NeutralKind::ZombifiedPiglin);
        leg_state.load_nbt(&legacy, 2000);
        assert_eq!(leg_state.anger_end_time(), 2500);

        // forgive_dead_players
        assert!(!anger.on_player_died(player_a, false));
        assert!(anger.on_player_died(player_a, true));
        assert!(!anger.is_angry(1000));

        // universal_anger
        anger.forget_target_and_refresh_universal(1000, &mut rng);
        assert!(anger.is_angry_at(player_b, true, true, 1000, true));
        assert!(!anger.is_angry_at(player_b, true, true, 1000, false));
    }

    #[test]
    fn vibration_system_warden_steps_wool_occlusion_and_allay_noteblock() {
        rine_data::init();
        let wool = rine_data::get().blocks.default_state("white_wool");
        let mut disp = VibrationDispatcher::new();
        disp.upsert_entity(100, DimensionId::Overworld, [0.5, 64.0, 0.5], VibrationListenerKind::Warden);
        disp.upsert_entity(200, DimensionId::Overworld, [0.5, 64.0, 0.5], VibrationListenerKind::Allay);

        // 1. Footstep at distance 5 -> accepted by Warden (not Allay), arrives after 5 ticks
        let accepted = disp.emit_event(
            10,
            DimensionId::Overworld,
            [5.5, 64.0, 0.5],
            GameEvent::Step,
            GameEventContext { source_eid: Some(1), ..Default::default() },
            |_, _, _| 0,
        );
        assert_eq!(accepted, 1);

        let mut delivered = Vec::new();
        for t in 11..=16 {
            disp.tick_all(t, &mut delivered);
        }
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0].listener_eid, 100);
        assert_eq!(delivered[0].info.event, GameEvent::Step);

        // 2. Wool wall at x=3 occludes vibration at x=5 -> neither Warden nor Allay hears it
        let occluded = disp.emit_event(
            20,
            DimensionId::Overworld,
            [5.5, 64.0, 0.5],
            GameEvent::ProjectileLand,
            GameEventContext::default(),
            |x, _, _| if x == 3 { wool } else { 0 },
        );
        assert_eq!(occluded, 0);

        // 3. Note block play at distance 3 -> both Warden and Allay hear it!
        let nb = disp.emit_event(
            30,
            DimensionId::Overworld,
            [3.5, 64.0, 0.5],
            GameEvent::NoteBlockPlay,
            GameEventContext::default(),
            |_, _, _| 0,
        );
        assert_eq!(nb, 2);
        delivered.clear();
        for t in 31..=35 {
            disp.tick_all(t, &mut delivered);
        }
        assert!(delivered.iter().any(|d| d.listener_eid == 200 && d.info.event == GameEvent::NoteBlockPlay));
    }
}
