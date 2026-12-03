//! Vanilla 26.3 Priority Entities & New 26.3 Mobs:
//! - 26.3 Mobs: `CopperGolem`, `HappyGhast`, `Nautilus` / `ZombieNautilus`, `SulfurCube`, `Creaking`
//! - Priority Complex Mobs: `Warden`, `Breeze`, `Shulker`, `Villager` / `ZombieVillager` lifecycle

use super::super::super::mobs::{next_f32, next_int};
use super::super::brain::{GameEvent, VibrationInfo};
use crate::out;
use crate::stack::Stack;
use ahash::AHashMap;
use bytes::Bytes;
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use uuid::Uuid;

// ===========================================================================
// 1. CopperGolem (Vanilla 26.3 `CopperGolem.java`, `CopperGolemAi.java`)
// ===========================================================================

/// Vanilla `WeatheringCopper.WeatherState` (`DATA_WEATHER_STATE`, index 16).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(i32)]
pub enum CopperWeatherState {
    #[default]
    Unaffected = 0,
    Exposed = 1,
    Weathered = 2,
    Oxidized = 3,
}

/// Vanilla `CopperGolemState` (`COPPER_GOLEM_STATE`, index 17).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(i32)]
pub enum CopperGolemAnimState {
    #[default]
    Idle = 0,
    GettingItem = 1,
    GettingNoItem = 2,
    DroppingItem = 3,
    DroppingNoItem = 4,
}

#[derive(Clone, Debug)]
pub struct CopperGolemState {
    pub weather_state: CopperWeatherState,
    pub anim_state: CopperGolemAnimState,
    /// Vanilla `next_weather_age`: `-2` = waxed (ignore), `-1` = unset, `0` = oxidized, else target game_time tick.
    pub next_weather_tick: i64,
    pub antenna_item: Stack,
    pub carried_item: Stack,
    pub transport_cooldown: i32,
    pub last_lightning_uuid: Option<Uuid>,
}

impl Default for CopperGolemState {
    fn default() -> Self {
        Self {
            weather_state: CopperWeatherState::Unaffected,
            anim_state: CopperGolemAnimState::Idle,
            next_weather_tick: -1,
            antenna_item: Stack::EMPTY,
            carried_item: Stack::EMPTY,
            transport_cooldown: 60,
            last_lightning_uuid: None,
        }
    }
}

impl CopperGolemState {
    pub const IGNORE_WEATHERING_TICK: i64 = -2;
    pub const UNSET_WEATHERING_TICK: i64 = -1;
    pub const WEATHERING_MIN_TICKS: i64 = 504_000;
    pub const WEATHERING_MAX_TICKS: i64 = 552_000;
    pub const TURN_TO_STATUE_CHANCE: f32 = 0.0058;

    /// Vanilla `CopperGolem.java:272-298`: advances weathering by 1 tick; sets `next_weather_tick = 0`
    /// upon entering `Oxidized` and checks `in_air && random.nextFloat() <= 0.0058` to turn into a statue.
    pub fn tick_weathering(&mut self, game_time: i64, in_air: bool, rng: &mut u64) -> bool {
        if self.next_weather_tick == Self::IGNORE_WEATHERING_TICK {
            return false;
        }
        if self.next_weather_tick == Self::UNSET_WEATHERING_TICK {
            let span = (Self::WEATHERING_MAX_TICKS - Self::WEATHERING_MIN_TICKS) as i32;
            self.next_weather_tick = game_time + Self::WEATHERING_MIN_TICKS + i64::from(next_int(rng, span.max(1)));
            return false;
        }
        if self.weather_state == CopperWeatherState::Oxidized {
            return in_air && next_f32(rng) <= Self::TURN_TO_STATUE_CHANCE;
        }
        if game_time >= self.next_weather_tick {
            self.weather_state = match self.weather_state {
                CopperWeatherState::Unaffected => CopperWeatherState::Exposed,
                CopperWeatherState::Exposed => CopperWeatherState::Weathered,
                CopperWeatherState::Weathered | CopperWeatherState::Oxidized => CopperWeatherState::Oxidized,
            };
            if self.weather_state == CopperWeatherState::Oxidized {
                self.next_weather_tick = 0;
            } else {
                let span = (Self::WEATHERING_MAX_TICKS - Self::WEATHERING_MIN_TICKS) as i32;
                self.next_weather_tick = game_time + Self::WEATHERING_MIN_TICKS + i64::from(next_int(rng, span.max(1)));
            }
        }
        false
    }

    /// Waxing with `honeycomb` stops weathering (`next_weather_tick = -2`).
    pub fn apply_wax(&mut self) -> bool {
        if self.next_weather_tick == Self::IGNORE_WEATHERING_TICK {
            return false;
        }
        self.next_weather_tick = Self::IGNORE_WEATHERING_TICK;
        true
    }

    /// Scraping with an axe removes wax first, or reduces oxidation stage by 1.
    pub fn scrape_with_axe(&mut self) -> bool {
        if self.next_weather_tick == Self::IGNORE_WEATHERING_TICK {
            self.next_weather_tick = Self::UNSET_WEATHERING_TICK;
            return true;
        }
        match self.weather_state {
            CopperWeatherState::Unaffected => false,
            CopperWeatherState::Exposed => {
                self.weather_state = CopperWeatherState::Unaffected;
                self.next_weather_tick = Self::UNSET_WEATHERING_TICK;
                true
            }
            CopperWeatherState::Weathered => {
                self.weather_state = CopperWeatherState::Exposed;
                self.next_weather_tick = Self::UNSET_WEATHERING_TICK;
                true
            }
            CopperWeatherState::Oxidized => {
                self.weather_state = CopperWeatherState::Weathered;
                self.next_weather_tick = Self::UNSET_WEATHERING_TICK;
                true
            }
        }
    }

    /// Vanilla `CopperGolem.thunderHit` (`CopperGolem.java:495-505`): deduplicates by lightning UUID,
    /// steps oxidation back by ONE stage (`weatherState.previous()`), and resets `nextWeatheringTick = -1`
    /// regardless of wax state.
    pub fn on_lightning(&mut self, lightning_uuid: Uuid) -> bool {
        if self.last_lightning_uuid == Some(lightning_uuid) {
            return false;
        }
        self.last_lightning_uuid = Some(lightning_uuid);
        self.weather_state = match self.weather_state {
            CopperWeatherState::Unaffected => CopperWeatherState::Unaffected,
            CopperWeatherState::Exposed => CopperWeatherState::Unaffected,
            CopperWeatherState::Weathered => CopperWeatherState::Exposed,
            CopperWeatherState::Oxidized => CopperWeatherState::Weathered,
        };
        self.next_weather_tick = Self::UNSET_WEATHERING_TICK;
        true
    }

    /// Shears the flower/poppy from `EQUIPMENT_SLOT_ANTENNA`.
    pub fn shear_antenna(&mut self) -> Option<Stack> {
        if self.antenna_item.is_empty() {
            None
        } else {
            Some(std::mem::replace(&mut self.antenna_item, Stack::EMPTY))
        }
    }

    /// Transfers one matching item stack from a copper chest into a regular chest (`TransportItemsBetweenContainers`).
    pub fn sort_item_between_chests(&mut self, copper_chest: &mut [Stack], target_chest: &mut [Stack]) -> bool {
        if self.carried_item.is_empty() {
            for slot in copper_chest.iter_mut() {
                if !slot.is_empty() {
                    let take = slot.count.min(16);
                    self.carried_item = slot.with_count(take);
                    if slot.count <= take {
                        *slot = Stack::EMPTY;
                    } else {
                        slot.count -= take;
                    }
                    self.anim_state = CopperGolemAnimState::GettingItem;
                    return true;
                }
            }
            self.anim_state = CopperGolemAnimState::GettingNoItem;
            return false;
        }
        // Only deposit into a target chest that is empty or already contains the same item type
        let chest_empty = target_chest.iter().all(Stack::is_empty);
        let has_match = target_chest.iter().any(|s| !s.is_empty() && s.item == self.carried_item.item);
        if !chest_empty && !has_match {
            self.anim_state = CopperGolemAnimState::DroppingNoItem;
            return false;
        }
        let max_st = crate::game::player::max_stack(self.carried_item.item);
        for slot in target_chest.iter_mut() {
            if !slot.is_empty() && slot.same_kind(&self.carried_item) && slot.count < max_st {
                let add = (max_st - slot.count).min(self.carried_item.count);
                slot.count += add;
                self.carried_item.count -= add;
                if self.carried_item.count <= 0 {
                    self.carried_item = Stack::EMPTY;
                    self.anim_state = CopperGolemAnimState::DroppingItem;
                    return true;
                }
            }
        }
        for slot in target_chest.iter_mut() {
            if slot.is_empty() {
                *slot = std::mem::replace(&mut self.carried_item, Stack::EMPTY);
                self.anim_state = CopperGolemAnimState::DroppingItem;
                return true;
            }
        }
        self.anim_state = CopperGolemAnimState::DroppingNoItem;
        false
    }

    pub fn metadata_frame(&self, eid: i32) -> Bytes {
        out::frame(
            out::Meta::new(eid)
                .typed_varint(16, 38, self.weather_state as i32)
                .typed_varint(17, 37, self.anim_state as i32)
                .finish(),
        )
    }
}

// ===========================================================================
// 2. HappyGhast (Vanilla 26.3 `HappyGhast.java`)
// ===========================================================================

#[derive(Clone, Debug, Default)]
pub struct HappyGhastState {
    pub stays_still: bool,
    pub regen_ticks: i32,
}

impl HappyGhastState {
    pub const MAX_PASSENGERS: usize = 4;
    pub const BABY_SCALE: f32 = 0.2375;

    /// Vanilla 26.3 `HappyGhast`: stops moving when a player stands on top (`STAYS_STILL`),
    /// regenerates +1 HP every 20 ticks in rain/snow/cloud altitude (`y >= 192`), else every 600 ticks.
    pub fn tick(&mut self, y: f64, in_rain_or_snow: bool, player_standing_on_top: bool, health: &mut f32, max_health: f32) {
        self.stays_still = player_standing_on_top;
        self.regen_ticks += 1;
        let interval = if in_rain_or_snow || y >= 192.0 { 20 } else { 600 };
        if self.regen_ticks >= interval {
            self.regen_ticks = 0;
            if *health < max_health {
                *health = (*health + 1.0).min(max_health);
            }
        }
    }
}

// ===========================================================================
// 3. Nautilus & ZombieNautilus (Vanilla 26.3 `AbstractNautilus.java`, `ZombieNautilus.java`)
// ===========================================================================

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum ZombieNautilusVariant {
    #[default]
    Temperate = 0,
    Warm = 1,
}

#[derive(Clone, Debug, Default)]
pub struct NautilusState {
    pub is_zombie: bool,
    pub zombie_variant: ZombieNautilusVariant,
    pub dash_cooldown: i32,
    pub dashing: bool,
    pub out_of_water_ticks: i32,
}

impl NautilusState {
    pub const DASH_COOLDOWN_TICKS: i32 = 40;

    /// Returns `true` if the rider should receive `breath_of_the_nautilus` this tick.
    /// Vanilla `AbstractNautilus.java:306`: clears `dashing` when `dashCooldown < 35` (`DASH_MINIMUM_DURATION_TICKS = 5`).
    pub fn tick(&mut self, in_water: bool, has_rider: bool) -> bool {
        if self.dash_cooldown > 0 {
            self.dash_cooldown -= 1;
            if self.dash_cooldown < 35 {
                self.dashing = false;
            }
        }
        if in_water {
            self.out_of_water_ticks = 0;
        } else {
            self.out_of_water_ticks += 1;
        }
        has_rider
    }

    pub fn trigger_dash(&mut self) -> bool {
        if self.dash_cooldown > 0 {
            return false;
        }
        self.dash_cooldown = Self::DASH_COOLDOWN_TICKS;
        self.dashing = true;
        true
    }

    /// Vanilla `ZombieNautilus`: burns in daylight unless wearing armor or ridden.
    #[inline]
    pub fn burns_in_sun(&self, has_armor: bool, has_rider: bool) -> bool {
        self.is_zombie && !has_armor && !has_rider
    }
}

// ===========================================================================
// 4. SulfurCube (Vanilla 26.3 `SulfurCube.java`, `SulfurCubeArchetype.java`)
// ===========================================================================

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SulfurArchetype {
    #[default]
    Default,
    Explosive,
    Bouncy,
    Floating,
    ContactHarm,
}

#[derive(Clone, Debug)]
pub struct SulfurCubeState {
    pub size: u8, // 1..=2 (`MIN_SIZE=1, MAX_SIZE=2`)
    pub body_item: Stack,
    pub archetype: SulfurArchetype,
    pub max_fuse: i32,
    pub fuse: i32,
    pub from_bucket: bool,
    pub pickup_timer: i32,
}

impl Default for SulfurCubeState {
    fn default() -> Self {
        Self {
            size: 2,
            body_item: Stack::EMPTY,
            archetype: SulfurArchetype::Default,
            max_fuse: -1,
            fuse: -1,
            from_bucket: false,
            pickup_timer: 0,
        }
    }
}

impl SulfurCubeState {
    pub const SPLIT_COUNT: u8 = 2;
    pub const PICKUP_TIMER_DURATION: i32 = 100;
    pub const DEFAULT_EXPLOSIVE_FUSE: i32 = 40;

    /// O(1) precomputed archetype LUT indexed by `item_id` (zero string comparisons on hot path).
    fn archetype_of_item(item_id: u32) -> SulfurArchetype {
        static LUT: std::sync::OnceLock<Vec<SulfurArchetype>> = std::sync::OnceLock::new();
        let tbl = LUT.get_or_init(|| {
            let items = &rine_data::get().items;
            items
                .items
                .iter()
                .map(|it| {
                    let short = it.name.strip_prefix("minecraft:").unwrap_or(&it.name);
                    if matches!(short, "tnt" | "gunpowder" | "fire_charge" | "tnt_minecart") {
                        SulfurArchetype::Explosive
                    } else if matches!(short, "slime_block" | "slime_ball" | "wind_charge") {
                        SulfurArchetype::Bouncy
                    } else if short.ends_with("_boat")
                        || short.ends_with("_raft")
                        || matches!(short, "sponge" | "wet_sponge" | "kelp" | "lily_pad")
                    {
                        SulfurArchetype::Floating
                    } else if matches!(short, "cactus" | "magma_block" | "pointed_dripstone" | "sweet_berries") {
                        SulfurArchetype::ContactHarm
                    } else {
                        SulfurArchetype::Default
                    }
                })
                .collect()
        });
        tbl.get(item_id as usize).copied().unwrap_or(SulfurArchetype::Default)
    }

    /// Vanilla `SulfurCube.java:245-252`: swallows a ground item and updates `SulfurCubeArchetype`
    /// WITHOUT immediately priming the fuse (priming occurs on fire/explosion damage or redstone power).
    pub fn swallow_item(&mut self, stack: &Stack) -> bool {
        if !self.body_item.is_empty() || stack.is_empty() || self.pickup_timer > 0 {
            return false;
        }
        let arch = Self::archetype_of_item(stack.item);
        self.body_item = stack.with_count(1);
        self.archetype = arch;
        self.max_fuse = if arch == SulfurArchetype::Explosive { Self::DEFAULT_EXPLOSIVE_FUSE } else { -1 };
        self.fuse = -1;
        true
    }

    /// Vanilla `SulfurCube.java:358-365`: primes fuse when hurt by fire/flame arrow/explosion.
    pub fn prime_on_ignition(&mut self) -> bool {
        if self.archetype == SulfurArchetype::Explosive && self.fuse < 0 && self.max_fuse > 0 {
            self.fuse = self.max_fuse;
            true
        } else {
            false
        }
    }

    /// Vanilla `SulfurCube.primeWhenOnPoweredPosition`: primes explosive fuse when on a redstone-powered block.
    pub fn prime_when_on_powered_position(&mut self, redstone_powered: bool) -> bool {
        if redstone_powered {
            self.prime_on_ignition()
        } else {
            false
        }
    }

    /// Shears the swallowed item out of the cube (`SulfurCube.shear`).
    pub fn shear(&mut self) -> Option<Stack> {
        if self.body_item.is_empty() {
            return None;
        }
        self.archetype = SulfurArchetype::Default;
        self.max_fuse = -1;
        self.fuse = -1;
        self.pickup_timer = Self::PICKUP_TIMER_DURATION;
        Some(std::mem::replace(&mut self.body_item, Stack::EMPTY))
    }

    /// Advances fuse & pickup timer; returns `true` if explosive cube detonates this tick.
    pub fn tick(&mut self) -> bool {
        if self.pickup_timer > 0 {
            self.pickup_timer -= 1;
        }
        if self.fuse >= 0 {
            self.fuse -= 1;
            if self.fuse == 0 {
                self.fuse = -1;
                return true;
            }
        }
        false
    }

    #[inline]
    pub fn floats_in_liquids(&self) -> bool {
        self.archetype == SulfurArchetype::Floating
    }

    /// Vanilla `SulfurCube` synched entity data: index `19` (`DATA_MAX_FUSE` INT), index `20` (`DATA_FROM_BUCKET` BOOLEAN).
    pub fn metadata_frame(&self, eid: i32) -> Bytes {
        out::frame(
            out::Meta::new(eid)
                .varint(19, self.max_fuse)
                .boolean(20, self.from_bucket)
                .finish(),
        )
    }
}

// ===========================================================================
// 5. Creaking (Vanilla 26.3 `Creaking.java`, `CreakingAi.java`)
// ===========================================================================

#[derive(Clone, Debug)]
pub struct CreakingState {
    pub home_pos: Option<BlockPos>,
    pub can_move: bool,
    pub is_active: bool,
    pub is_tearing_down: bool,
    pub invuln_anim_ticks: i32,
    pub tear_down_ticks: i32,
}

impl Default for CreakingState {
    fn default() -> Self {
        Self {
            home_pos: None,
            can_move: true,
            is_active: false,
            is_tearing_down: false,
            invuln_anim_ticks: 0,
            tear_down_ticks: 0,
        }
    }
}

impl CreakingState {
    pub const INVULNERABILITY_ANIMATION_DURATION: i32 = 8;
    pub const TWITCH_DEATH_DURATION: i32 = 45;

    #[inline]
    pub fn is_heart_bound(&self) -> bool {
        self.home_pos.is_some()
    }

    /// Vanilla `Creaking.hurtServer`: when bound to a `creaking_heart`, direct attacks deal 0 damage,
    /// trigger 8-tick invulnerability shiver, and emit a resin particle trail toward `home_pos`!
    pub fn on_hurt(&mut self, bypasses_invulnerability: bool) -> (bool, Option<BlockPos>) {
        if !self.is_heart_bound() || bypasses_invulnerability {
            return (true, None);
        }
        if self.invuln_anim_ticks <= 0 {
            self.invuln_anim_ticks = Self::INVULNERABILITY_ANIMATION_DURATION;
            return (false, self.home_pos);
        }
        (false, None)
    }

    /// Triggered when the bound `creaking_heart` block is destroyed.
    pub fn begin_tear_down(&mut self) {
        self.is_tearing_down = true;
        self.tear_down_ticks = Self::TWITCH_DEATH_DURATION;
    }

    /// Advances Creaking tick; returns `true` if the Creaking should be discarded (torn down or dawn).
    pub fn tick(&mut self, any_player_looking: bool, day_time: i64) -> bool {
        self.can_move = !any_player_looking && !self.is_tearing_down;
        if self.invuln_anim_ticks > 0 {
            self.invuln_anim_ticks -= 1;
        }
        if self.is_tearing_down {
            self.tear_down_ticks -= 1;
            return self.tear_down_ticks <= 0;
        }
        let tod = day_time.rem_euclid(24_000);
        if self.is_heart_bound() && tod < 12_542 {
            return true; // Despawns at dawn when heart-bound
        }
        false
    }

    pub fn metadata_frame(&self, eid: i32) -> Bytes {
        out::frame(
            out::Meta::new(eid)
                .boolean(16, self.can_move)
                .boolean(17, self.is_active)
                .boolean(18, self.is_tearing_down)
                .optional_block_pos(19, self.home_pos)
                .finish(),
        )
    }
}

// ===========================================================================
// 6. Warden (`Warden.java`, `AngerManagement.java`, `SonicBoom.java`)
// ===========================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WardenPose {
    Standing = 0,
    Roaring = 11,
    Sniffing = 12,
    Emerging = 13,
    Digging = 14,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WardenAngerLevel {
    Calm,
    Agitated,
    Angry,
}

#[derive(Default)]
pub struct WardenTickOut {
    pub apply_darkness_radius: Option<f64>,
    pub fire_sonic_boom_target: Option<Uuid>,
    pub despawn_dug_away: bool,
    pub meta_frame: Option<Bytes>,
}

#[derive(Clone, Debug)]
pub struct WardenState {
    suspects: AHashMap<Uuid, i32>,
    pose: WardenPose,
    pose_ticks: i32,
    anger_decay_ticks: i32,
    darkness_ticks: i32,
    calm_ticks: i32,
    sonic_boom_charge_ticks: i32,
    sonic_boom_cooldown: i32,
    sonic_boom_target: Option<Uuid>,
    last_sent_anger: i32,
    last_sent_pose: WardenPose,
}

impl Default for WardenState {
    fn default() -> Self {
        Self {
            suspects: AHashMap::new(),
            pose: WardenPose::Standing,
            pose_ticks: 0,
            anger_decay_ticks: 20,
            darkness_ticks: 120,
            calm_ticks: 0,
            sonic_boom_charge_ticks: 0,
            sonic_boom_cooldown: 0,
            sonic_boom_target: None,
            last_sent_anger: -1,
            last_sent_pose: WardenPose::Standing,
        }
    }
}

impl WardenState {
    pub const MAX_ANGER: i32 = 150;
    pub const DEFAULT_ANGER_ADD: i32 = 35;
    pub const PROJECTILE_ANGER_ADD: i32 = 10;
    pub const HURT_ANGER_ADD: i32 = 20;
    pub const SONIC_BOOM_CHARGE_TICKS: i32 = 34;
    pub const SONIC_BOOM_DAMAGE: f32 = 10.0;
    pub const DARKNESS_RADIUS: f64 = 20.0;
    pub const DARKNESS_DURATION: i32 = 260;
    pub const DARKNESS_INTERVAL: i32 = 120;
    pub const DIG_IDLE_THRESHOLD: i32 = 1200; // 60 seconds

    pub fn start_emerging(&mut self) {
        self.pose = WardenPose::Emerging;
        self.pose_ticks = 134;
    }

    #[inline]
    pub fn is_digging_or_emerging(&self) -> bool {
        matches!(self.pose, WardenPose::Digging | WardenPose::Emerging)
    }

    #[inline]
    pub const fn pose(&self) -> WardenPose {
        self.pose
    }

    pub fn increase_anger(&mut self, suspect: Uuid, amount: i32) -> i32 {
        self.calm_ticks = 0;
        let entry = self.suspects.entry(suspect).or_insert(0);
        *entry = (*entry + amount).clamp(0, Self::MAX_ANGER);
        *entry
    }

    pub fn on_vibration(&mut self, info: &VibrationInfo) {
        let is_proj = info.event == GameEvent::ProjectileLand;
        let target = if is_proj {
            info.projectile_owner_uuid.or(info.source_uuid)
        } else {
            info.source_uuid
        };
        if let Some(u) = target {
            let add = if is_proj && info.distance > 10.0 {
                Self::PROJECTILE_ANGER_ADD
            } else {
                Self::DEFAULT_ANGER_ADD
            };
            self.increase_anger(u, add);
        }
    }

    pub fn highest_anger(&self) -> (Option<Uuid>, i32) {
        let mut best: (Option<Uuid>, i32) = (None, 0);
        for (&u, &a) in &self.suspects {
            if a > best.1 {
                best = (Some(u), a);
            }
        }
        best
    }

    #[inline]
    pub fn anger_level(&self) -> WardenAngerLevel {
        let (_, a) = self.highest_anger();
        if a >= 80 {
            WardenAngerLevel::Angry
        } else if a >= 40 {
            WardenAngerLevel::Agitated
        } else {
            WardenAngerLevel::Calm
        }
    }

    pub fn start_sonic_boom(&mut self, target: Uuid) -> bool {
        if self.sonic_boom_cooldown > 0 || self.sonic_boom_charge_ticks > 0 {
            return false;
        }
        self.sonic_boom_target = Some(target);
        self.sonic_boom_charge_ticks = Self::SONIC_BOOM_CHARGE_TICKS;
        true
    }

    pub fn tick(&mut self, eid: i32, out: &mut WardenTickOut) {
        // Pose timer (Emerging / Digging / Sniffing)
        if self.pose_ticks > 0 {
            self.pose_ticks -= 1;
            if self.pose_ticks == 0 {
                if self.pose == WardenPose::Digging {
                    out.despawn_dug_away = true;
                    return;
                }
                self.pose = WardenPose::Standing;
            }
        }

        // Anger decay: -1 every 20 ticks (`ANGERMANAGEMENT_TICK_DELAY = 20`)
        self.anger_decay_ticks -= 1;
        if self.anger_decay_ticks <= 0 {
            self.anger_decay_ticks = 20;
            self.suspects.retain(|_, a| {
                *a -= 1;
                *a > 0
            });
        }

        // Darkness aura every 120 ticks (`DARKNESS_INTERVAL`)
        self.darkness_ticks -= 1;
        if self.darkness_ticks <= 0 {
            self.darkness_ticks = Self::DARKNESS_INTERVAL;
            out.apply_darkness_radius = Some(Self::DARKNESS_RADIUS);
        }

        // Sonic boom 34-tick charge
        if self.sonic_boom_cooldown > 0 {
            self.sonic_boom_cooldown -= 1;
        }
        if self.sonic_boom_charge_ticks > 0 {
            self.sonic_boom_charge_ticks -= 1;
            if self.sonic_boom_charge_ticks == 0 {
                out.fire_sonic_boom_target = self.sonic_boom_target.take();
                self.sonic_boom_cooldown = 40;
            }
        }

        // Calm timer -> Digging after 60 seconds (1200 ticks)
        let (_, max_anger) = self.highest_anger();
        if max_anger == 0 && self.pose == WardenPose::Standing {
            self.calm_ticks += 1;
            if self.calm_ticks >= Self::DIG_IDLE_THRESHOLD {
                self.pose = WardenPose::Digging;
                self.pose_ticks = 100;
            }
        } else {
            self.calm_ticks = 0;
        }

        if max_anger != self.last_sent_anger || self.pose != self.last_sent_pose {
            self.last_sent_anger = max_anger;
            self.last_sent_pose = self.pose;
            out.meta_frame = Some(out::frame(
                out::Meta::new(eid)
                    .pose(6, self.pose as i32)
                    .varint(16, max_anger)
                    .finish(),
            ));
        }
    }
}

// ===========================================================================
// 7. Breeze (`Breeze.java`, `BreezeAi.java`)
// ===========================================================================

/// Vanilla `Pose.java:18, 27-29` ordinals used by `Breeze`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BreezePose {
    #[default]
    Standing = 0,
    LongJumping = 6,
    Sliding = 15,
    Shooting = 16,
    Inhaling = 17,
}

#[derive(Clone, Debug, Default)]
pub struct BreezeState {
    pub pose: BreezePose,
    pub jump_cooldown: i32,
    pub shoot_cooldown: i32,
}

impl BreezeState {
    /// Vanilla `Breeze.PROJECTILE_DEFLECTION`: reflects incoming projectiles back (`REVERSE`).
    #[inline]
    pub fn deflect_projectile_velocity(vel: [f64; 3]) -> [f64; 3] {
        [-vel[0] * 0.5, -vel[1] * 0.5, -vel[2] * 0.5]
    }

    #[inline]
    pub fn is_immune_to_damage_cause(cause: &str) -> bool {
        matches!(cause, "fall" | "wind_charge")
    }
}

// ===========================================================================
// 8. Shulker (`Shulker.java`)
// ===========================================================================

#[derive(Clone, Debug)]
pub struct ShulkerState {
    /// `DATA_ATTACH_FACE_ID` (index 16): `Direction` 0=Down..5=East.
    pub attach_face: u8,
    /// `DATA_PEEK_ID` (index 17): `0` closed .. `100` open.
    pub peek: u8,
    /// `DATA_COLOR_ID` (index 18): `0..=15` DyeColor, `16` = undyed.
    pub color: u8,
}

impl Default for ShulkerState {
    fn default() -> Self {
        Self { attach_face: 0, peek: 0, color: 16 }
    }
}

impl ShulkerState {
    #[inline]
    pub const fn is_closed(&self) -> bool {
        self.peek == 0
    }

    /// Vanilla `Shulker.hurtServer`: closed shulker deflects arrows completely!
    #[inline]
    pub const fn blocks_arrow(&self) -> bool {
        self.is_closed()
    }

    /// Vanilla `Shulker.hitByShulkerBullet`: open shulker duplicates when < 5 other shulkers are within 8 blocks.
    #[inline]
    pub fn should_duplicate_on_bullet(&self, nearby_shulkers: usize, rng: &mut u64) -> bool {
        !self.is_closed() && nearby_shulkers < 5 && next_f32(rng) < (5 - nearby_shulkers) as f32 / 5.0
    }

    /// Vanilla `Shulker.teleportSomewhere`: tries up to 17 random offsets within `+-8` blocks for an
    /// empty block adjacent to a sturdy face.
    pub fn find_teleport_pos<F>(origin: BlockPos, mut is_solid: F, mut is_empty: impl FnMut(BlockPos) -> bool, rng: &mut u64) -> Option<(BlockPos, u8)>
    where
        F: FnMut(BlockPos) -> bool,
    {
        const DIRS: [(i32, i32, i32, u8); 6] = [
            (0, -1, 0, 0), // Down
            (0, 1, 0, 1),  // Up
            (0, 0, -1, 2), // North
            (0, 0, 1, 3),  // South
            (-1, 0, 0, 4), // West
            (1, 0, 0, 5),  // East
        ];
        for _ in 0..17 {
            let candidate = BlockPos::new(
                origin.x + 8 - next_int(rng, 17),
                origin.y + 8 - next_int(rng, 17),
                origin.z + 8 - next_int(rng, 17),
            );
            if !is_empty(candidate) {
                continue;
            }
            for (dx, dy, dz, face) in DIRS {
                let support = BlockPos::new(candidate.x + dx, candidate.y + dy, candidate.z + dz);
                if is_solid(support) {
                    return Some((candidate, face));
                }
            }
        }
        None
    }

    pub fn metadata_frame(&self, eid: i32) -> Bytes {
        out::frame(
            out::Meta::new(eid)
                .typed_varint(16, 12, i32::from(self.attach_face.min(5)))
                .byte(17, self.peek)
                .byte(18, self.color.min(16))
                .finish(),
        )
    }
}

// ===========================================================================
// 9. Villager & ZombieVillager Lifecycle (Curing, Breeding, Farming, Gossip, Gifts)
// ===========================================================================

/// Vanilla `Zombie.killedEntity`: villager conversion chance by difficulty (Easy=0%, Normal=50%, Hard=100%).
#[inline]
pub fn should_convert_killed_villager(difficulty: u8, rng: &mut u64) -> bool {
    match difficulty {
        0 | 1 => false,
        2 => next_int(rng, 2) == 0,
        _ => true,
    }
}

/// Vanilla 26.3 `ZombieVillager` curing state (`ConversionTime` 3600..=6000, beds/iron_bars speedup).
#[derive(Clone, Debug, Default)]
pub struct ZombieVillagerCureState {
    pub converting: bool,
    pub conversion_time: i32,
    pub conversion_starter: Option<Uuid>,
    pub villager_type: i32,
    pub profession: i32,
    pub level: i32,
    pub villager_xp: i32,
}

impl ZombieVillagerCureState {
    pub const MIN_CONVERSION_TICKS: i32 = 3600;
    pub const MAX_CONVERSION_TICKS: i32 = 6000;
    pub const MAX_SPECIAL_BLOCKS: i32 = 14;

    /// Triggered by right-clicking a `zombie_villager` with `golden_apple` while it has `Weakness`.
    pub fn start_converting(&mut self, starter: Option<Uuid>, rng: &mut u64) {
        self.converting = true;
        self.conversion_starter = starter;
        self.conversion_time = Self::MIN_CONVERSION_TICKS + next_int(rng, 2401);
    }

    /// Advances conversion by 1 tick (`ZombieVillager.getConversionProgress`);
    /// `special_blocks` is the count of beds + iron_bars in `+-4` block radius (capped at 14).
    /// Returns `true` when conversion finishes!
    pub fn tick(&mut self, special_blocks: i32, rng: &mut u64) -> bool {
        if !self.converting {
            return false;
        }
        let mut progress = 1;
        if next_f32(rng) < 0.01 {
            let capped = special_blocks.clamp(0, Self::MAX_SPECIAL_BLOCKS);
            for _ in 0..capped {
                if next_f32(rng) < 0.3 {
                    progress += 1;
                }
            }
        }
        self.conversion_time -= progress;
        if self.conversion_time <= 0 {
            self.converting = false;
            return true;
        }
        false
    }

    pub fn save_nbt(&self, root: &mut Tag) {
        root.put("ConversionTime", Tag::Int(if self.converting { self.conversion_time } else { -1 }));
        root.put("Xp", Tag::Int(self.villager_xp));
        if let Some(u) = self.conversion_starter {
            let b = u.as_bytes();
            root.put(
                "ConversionPlayer",
                Tag::IntArray(vec![
                    i32::from_be_bytes([b[0], b[1], b[2], b[3]]),
                    i32::from_be_bytes([b[4], b[5], b[6], b[7]]),
                    i32::from_be_bytes([b[8], b[9], b[10], b[11]]),
                    i32::from_be_bytes([b[12], b[13], b[14], b[15]]),
                ]),
            );
        }
    }
}

/// Vanilla `Villager.FOOD_POINTS`: bread=4, carrot=1, potato=1, beetroot=1 (12 points = willing to breed).
#[inline]
pub fn villager_food_points(item_name: &str) -> i32 {
    match item_name.strip_prefix("minecraft:").unwrap_or(item_name) {
        "bread" => 4,
        "carrot" | "potato" | "beetroot" => 1,
        _ => 0,
    }
}

/// Vanilla `GiveGiftToHero`: profession gift item name for players with `hero_of_the_village`.
pub fn hero_of_the_village_gift(profession: u8, rng: &mut u64) -> &'static str {
    match profession {
        1 => "chainmail_helmet",           // Armorer
        2 => "cooked_porkchop",            // Butcher
        3 => "map",                        // Cartographer
        4 => "redstone",                   // Cleric
        5 => "bread",                      // Farmer
        6 => "cod",                        // Fisherman
        7 => "arrow",                      // Fletcher
        8 => "leather",                    // Leatherworker
        9 => "book",                       // Librarian
        10 => "clay",                      // Mason
        12 => "white_wool",                // Shepherd
        13 => "stone_pickaxe",             // Toolsmith
        14 => "stone_axe",                 // Weaponsmith
        _ => if next_int(rng, 2) == 0 { "wheat_seeds" } else { "poppy" },
    }
}

/// Vanilla `Villager.spawnGolemIfNeeded`: checks recent sleep (within 24000 ticks) and
/// villager threshold (`3` when panicking, `5` when gossiping).
#[inline]
pub fn villager_can_summon_golem(
    game_time: i64,
    last_slept: Option<i64>,
    golem_detected_recently: bool,
    nearby_eligible_villagers: usize,
    panicking: bool,
) -> bool {
    if golem_detected_recently {
        return false;
    }
    let slept_recently = last_slept.is_some_and(|t| game_time - t < 24_000);
    if !slept_recently {
        return false;
    }
    let needed = if panicking { 3 } else { 5 };
    nearby_eligible_villagers >= needed
}

/// Vanilla `WanderingTrader`: drinks invisibility potion at dusk (`day_time >= 12500`) and milk at dawn.
#[inline]
pub fn wandering_trader_wants_invisible(day_time: i64) -> bool {
    let tod = day_time.rem_euclid(24_000);
    (12_500..23_500).contains(&tod)
}
