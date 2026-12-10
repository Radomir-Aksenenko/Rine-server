//! Vanilla 26.3 Sculk & Vibrations: `GameEvent`, `GameEventDispatcher`,
//! `EuclideanGameEventListenerRegistry`, `VibrationSystem`, `VibrationSelector`,
//! `VibrationInfo`, `SculkSensorBlock`, `CalibratedSculkSensorBlock`,
//! `SculkSensorBlockEntity`, `CalibratedSculkSensorBlockEntity`,
//! `SculkShriekerBlock`, `SculkShriekerBlockEntity`, and `WardenSpawnTracker`.
//!
//! All block-state tags, game-event frequencies, notification radii, resonance
//! pitch bends, and registry IDs are compiled once into flat O(1) lookup tables.
//! Listeners are indexed by chunk section per dimension so worlds without sculk
//! listeners incur a single O(1) emptiness check per event/tick.

use crate::game::cmd::commands::effect::{self, Effect};
use crate::game::cmd::commands::world as cmd_world;
use crate::game::redstone::data as rs_data;
use crate::game::Game;
use crate::out;
use ahash::AHashMap;
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use rine_world::{ChunkPos, DimensionId};
use std::sync::OnceLock;
use uuid::Uuid;

/// `LevelEvent.PARTICLES_SCULK_SHRIEK`.
pub const LEVEL_EVENT_SCULK_SHRIEK: i32 = 3007;
/// `SculkSensorBlock.ACTIVE_TICKS`.
pub const SENSOR_ACTIVE_TICKS: u32 = 30;
/// `CalibratedSculkSensorBlock.getActiveTicks`.
pub const CALIBRATED_ACTIVE_TICKS: u32 = 10;
/// `SculkSensorBlock.COOLDOWN_TICKS`.
pub const SENSOR_COOLDOWN_TICKS: u32 = 10;
/// `SculkShriekerBlockEntity.SHRIEKING_TICKS`.
pub const SHRIEKER_SHRIEKING_TICKS: u32 = 90;

const SENSOR_RADIUS: i32 = 8;
const CALIBRATED_RADIUS: i32 = 16;
const SHRIEKER_RADIUS: i32 = 8;

const WARDEN_DARKNESS_RADIUS: f64 = 40.0;
const WARDEN_DARKNESS_DURATION: i32 = 260;
const WARDEN_DARKNESS_REFRESH_LIMIT: i32 = 200;
const WARDEN_WARNING_SOUND_RADIUS: i32 = 10;
const WARDEN_SPAWN_ATTEMPTS: usize = 20;
const WARDEN_SPAWN_RANGE_XZ: i32 = 5;
const WARDEN_SPAWN_RANGE_Y: i32 = 6;
const WARDEN_CHECK_HALF_EXTENT: f64 = 24.0;
const WARDEN_PLAYER_SEARCH_RADIUS: f64 = 16.0;
const WARDEN_MAX_WARNING_LEVEL: i32 = 4;
const WARDEN_DECREASE_INTERVAL: i32 = 12000;
const WARDEN_INCREASE_COOLDOWN: i32 = 200;

const SOUND_CAT_BLOCKS: i32 = 4;
const SOUND_CAT_HOSTILE: i32 = 5;

const BF_OCCLUDES: u8 = 1 << 0;
const BF_DAMPENS: u8 = 1 << 1;
const BF_RESONATOR: u8 = 1 << 2;
const BF_SENSOR: u8 = 1 << 3;
const BF_CALIBRATED: u8 = 1 << 4;
const BF_SHRIEKER: u8 = 1 << 5;

const EV_TAG_VIBRATIONS: u8 = 1 << 0;
const EV_TAG_IGNORE_SNEAKING: u8 = 1 << 1;
const EV_TAG_SHRIEKER_CAN_LISTEN: u8 = 1 << 2;

/// Vanilla 26.3 `GameEvent` registry entries (`net.minecraft.world.level.gameevent.GameEvent`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[repr(u8)]
pub enum GameEvent {
    BlockActivate = 0,
    BlockAttach = 1,
    BlockChange = 2,
    BlockClose = 3,
    BlockDeactivate = 4,
    BlockDestroy = 5,
    BlockDetach = 6,
    BlockOpen = 7,
    BlockPlace = 8,
    Bounce = 9,
    ContainerClose = 10,
    ContainerOpen = 11,
    Drink = 12,
    Eat = 13,
    ElytraGlide = 14,
    EntityDamage = 15,
    EntityDie = 16,
    EntityDismount = 17,
    EntityInteract = 18,
    EntityMount = 19,
    EntityPlace = 20,
    EntityAction = 21,
    Equip = 22,
    Explode = 23,
    Flap = 24,
    FluidPickup = 25,
    FluidPlace = 26,
    HitGround = 27,
    InstrumentPlay = 28,
    ItemInteractFinish = 29,
    ItemInteractStart = 30,
    JukeboxPlay = 31,
    JukeboxStopPlay = 32,
    LightningStrike = 33,
    NoteBlockPlay = 34,
    PrimeFuse = 35,
    ProjectileLand = 36,
    ProjectileShoot = 37,
    SculkSensorTendrilsClicking = 38,
    Shear = 39,
    Shriek = 40,
    Splash = 41,
    Step = 42,
    Swim = 43,
    Teleport = 44,
    Unequip = 45,
    Resonate1 = 46,
    Resonate2 = 47,
    Resonate3 = 48,
    Resonate4 = 49,
    Resonate5 = 50,
    Resonate6 = 51,
    Resonate7 = 52,
    Resonate8 = 53,
    Resonate9 = 54,
    Resonate10 = 55,
    Resonate11 = 56,
    Resonate12 = 57,
    Resonate13 = 58,
    Resonate14 = 59,
    Resonate15 = 60,
}

const GAME_EVENT_COUNT: usize = 61;

impl GameEvent {
    /// Registry name with `minecraft:` prefix (`BuiltInRegistries.GAME_EVENT`).
    pub const fn id_str(self) -> &'static str {
        match self {
            Self::BlockActivate => "minecraft:block_activate",
            Self::BlockAttach => "minecraft:block_attach",
            Self::BlockChange => "minecraft:block_change",
            Self::BlockClose => "minecraft:block_close",
            Self::BlockDeactivate => "minecraft:block_deactivate",
            Self::BlockDestroy => "minecraft:block_destroy",
            Self::BlockDetach => "minecraft:block_detach",
            Self::BlockOpen => "minecraft:block_open",
            Self::BlockPlace => "minecraft:block_place",
            Self::Bounce => "minecraft:bounce",
            Self::ContainerClose => "minecraft:container_close",
            Self::ContainerOpen => "minecraft:container_open",
            Self::Drink => "minecraft:drink",
            Self::Eat => "minecraft:eat",
            Self::ElytraGlide => "minecraft:elytra_glide",
            Self::EntityDamage => "minecraft:entity_damage",
            Self::EntityDie => "minecraft:entity_die",
            Self::EntityDismount => "minecraft:entity_dismount",
            Self::EntityInteract => "minecraft:entity_interact",
            Self::EntityMount => "minecraft:entity_mount",
            Self::EntityPlace => "minecraft:entity_place",
            Self::EntityAction => "minecraft:entity_action",
            Self::Equip => "minecraft:equip",
            Self::Explode => "minecraft:explode",
            Self::Flap => "minecraft:flap",
            Self::FluidPickup => "minecraft:fluid_pickup",
            Self::FluidPlace => "minecraft:fluid_place",
            Self::HitGround => "minecraft:hit_ground",
            Self::InstrumentPlay => "minecraft:instrument_play",
            Self::ItemInteractFinish => "minecraft:item_interact_finish",
            Self::ItemInteractStart => "minecraft:item_interact_start",
            Self::JukeboxPlay => "minecraft:jukebox_play",
            Self::JukeboxStopPlay => "minecraft:jukebox_stop_play",
            Self::LightningStrike => "minecraft:lightning_strike",
            Self::NoteBlockPlay => "minecraft:note_block_play",
            Self::PrimeFuse => "minecraft:prime_fuse",
            Self::ProjectileLand => "minecraft:projectile_land",
            Self::ProjectileShoot => "minecraft:projectile_shoot",
            Self::SculkSensorTendrilsClicking => "minecraft:sculk_sensor_tendrils_clicking",
            Self::Shear => "minecraft:shear",
            Self::Shriek => "minecraft:shriek",
            Self::Splash => "minecraft:splash",
            Self::Step => "minecraft:step",
            Self::Swim => "minecraft:swim",
            Self::Teleport => "minecraft:teleport",
            Self::Unequip => "minecraft:unequip",
            Self::Resonate1 => "minecraft:resonate_1",
            Self::Resonate2 => "minecraft:resonate_2",
            Self::Resonate3 => "minecraft:resonate_3",
            Self::Resonate4 => "minecraft:resonate_4",
            Self::Resonate5 => "minecraft:resonate_5",
            Self::Resonate6 => "minecraft:resonate_6",
            Self::Resonate7 => "minecraft:resonate_7",
            Self::Resonate8 => "minecraft:resonate_8",
            Self::Resonate9 => "minecraft:resonate_9",
            Self::Resonate10 => "minecraft:resonate_10",
            Self::Resonate11 => "minecraft:resonate_11",
            Self::Resonate12 => "minecraft:resonate_12",
            Self::Resonate13 => "minecraft:resonate_13",
            Self::Resonate14 => "minecraft:resonate_14",
            Self::Resonate15 => "minecraft:resonate_15",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        Some(match short {
            "block_activate" => Self::BlockActivate,
            "block_attach" => Self::BlockAttach,
            "block_change" => Self::BlockChange,
            "block_close" => Self::BlockClose,
            "block_deactivate" => Self::BlockDeactivate,
            "block_destroy" => Self::BlockDestroy,
            "block_detach" => Self::BlockDetach,
            "block_open" => Self::BlockOpen,
            "block_place" => Self::BlockPlace,
            "bounce" => Self::Bounce,
            "container_close" => Self::ContainerClose,
            "container_open" => Self::ContainerOpen,
            "drink" => Self::Drink,
            "eat" => Self::Eat,
            "elytra_glide" => Self::ElytraGlide,
            "entity_damage" => Self::EntityDamage,
            "entity_die" => Self::EntityDie,
            "entity_dismount" => Self::EntityDismount,
            "entity_interact" => Self::EntityInteract,
            "entity_mount" => Self::EntityMount,
            "entity_place" => Self::EntityPlace,
            "entity_action" => Self::EntityAction,
            "equip" => Self::Equip,
            "explode" => Self::Explode,
            "flap" => Self::Flap,
            "fluid_pickup" => Self::FluidPickup,
            "fluid_place" => Self::FluidPlace,
            "hit_ground" => Self::HitGround,
            "instrument_play" => Self::InstrumentPlay,
            "item_interact_finish" => Self::ItemInteractFinish,
            "item_interact_start" => Self::ItemInteractStart,
            "jukebox_play" => Self::JukeboxPlay,
            "jukebox_stop_play" => Self::JukeboxStopPlay,
            "lightning_strike" => Self::LightningStrike,
            "note_block_play" => Self::NoteBlockPlay,
            "prime_fuse" => Self::PrimeFuse,
            "projectile_land" => Self::ProjectileLand,
            "projectile_shoot" => Self::ProjectileShoot,
            "sculk_sensor_tendrils_clicking" => Self::SculkSensorTendrilsClicking,
            "shear" => Self::Shear,
            "shriek" => Self::Shriek,
            "splash" => Self::Splash,
            "step" => Self::Step,
            "swim" => Self::Swim,
            "teleport" => Self::Teleport,
            "unequip" => Self::Unequip,
            "resonate_1" => Self::Resonate1,
            "resonate_2" => Self::Resonate2,
            "resonate_3" => Self::Resonate3,
            "resonate_4" => Self::Resonate4,
            "resonate_5" => Self::Resonate5,
            "resonate_6" => Self::Resonate6,
            "resonate_7" => Self::Resonate7,
            "resonate_8" => Self::Resonate8,
            "resonate_9" => Self::Resonate9,
            "resonate_10" => Self::Resonate10,
            "resonate_11" => Self::Resonate11,
            "resonate_12" => Self::Resonate12,
            "resonate_13" => Self::Resonate13,
            "resonate_14" => Self::Resonate14,
            "resonate_15" => Self::Resonate15,
            _ => return None,
        })
    }

    /// `GameEvent.notificationRadius()`.
    #[inline]
    pub const fn notification_radius(self) -> i32 {
        match self {
            Self::JukeboxPlay | Self::JukeboxStopPlay => 10,
            Self::Shriek => 32,
            _ => 16,
        }
    }

    /// `VibrationSystem.getGameEventFrequency`.
    #[inline]
    pub const fn frequency(self) -> u8 {
        match self {
            Self::Step | Self::Swim | Self::Flap | Self::Resonate1 => 1,
            Self::ProjectileLand | Self::HitGround | Self::Splash | Self::Bounce | Self::Resonate2 => 2,
            Self::ItemInteractFinish | Self::ProjectileShoot | Self::InstrumentPlay | Self::Resonate3 => 3,
            Self::EntityAction | Self::ElytraGlide | Self::Unequip | Self::Resonate4 => 4,
            Self::EntityDismount | Self::Equip | Self::Resonate5 => 5,
            Self::EntityInteract | Self::Shear | Self::EntityMount | Self::Resonate6 => 6,
            Self::EntityDamage | Self::Resonate7 => 7,
            Self::Drink | Self::Eat | Self::Resonate8 => 8,
            Self::ContainerClose | Self::BlockClose | Self::BlockDeactivate | Self::BlockDetach | Self::Resonate9 => 9,
            Self::ContainerOpen
            | Self::BlockOpen
            | Self::BlockActivate
            | Self::BlockAttach
            | Self::PrimeFuse
            | Self::NoteBlockPlay
            | Self::Resonate10 => 10,
            Self::BlockChange | Self::Resonate11 => 11,
            Self::BlockDestroy | Self::FluidPickup | Self::Resonate12 => 12,
            Self::BlockPlace | Self::FluidPlace | Self::Resonate13 => 13,
            Self::EntityPlace | Self::LightningStrike | Self::Teleport | Self::Resonate14 => 14,
            Self::EntityDie | Self::Explode | Self::Resonate15 => 15,
            Self::ItemInteractStart
            | Self::JukeboxPlay
            | Self::JukeboxStopPlay
            | Self::SculkSensorTendrilsClicking
            | Self::Shriek => 0,
        }
    }

    /// `VibrationSystem.getResonanceEventByFrequency` (`1..=15`).
    #[inline]
    pub const fn resonance_for_frequency(freq: u8) -> Option<Self> {
        Some(match freq {
            1 => Self::Resonate1,
            2 => Self::Resonate2,
            3 => Self::Resonate3,
            4 => Self::Resonate4,
            5 => Self::Resonate5,
            6 => Self::Resonate6,
            7 => Self::Resonate7,
            8 => Self::Resonate8,
            9 => Self::Resonate9,
            10 => Self::Resonate10,
            11 => Self::Resonate11,
            12 => Self::Resonate12,
            13 => Self::Resonate13,
            14 => Self::Resonate14,
            15 => Self::Resonate15,
            _ => return None,
        })
    }
}

/// `VibrationSystem.getRedstoneStrengthForDistance`.
#[inline]
pub fn redstone_strength_for_distance(distance: f32, listener_radius: i32) -> u8 {
    let power_scale = 15.0 / (listener_radius.max(1) as f64);
    let raw = 15 - (power_scale * distance as f64).floor() as i32;
    raw.clamp(1, 15) as u8
}

/// `SculkSensorBlock.RESONANCE_PITCH_BEND`.
#[inline]
pub fn resonance_pitch(frequency: u8) -> f32 {
    const TONE_MAP: [i32; 16] = [0, 0, 2, 4, 6, 7, 9, 10, 12, 14, 15, 18, 19, 21, 22, 24];
    let note = TONE_MAP[(frequency as usize).min(15)];
    2.0_f32.powf((note as f32 - 12.0) / 12.0)
}

/// `GameEvent.Context`: lightweight source snapshot without heap allocations.
#[derive(Clone, Copy, Debug, Default)]
pub struct EventContext {
    pub source_eid: Option<i32>,
    pub source_uuid: Option<Uuid>,
    pub projectile_owner_uuid: Option<Uuid>,
    pub source_player_slot: Option<usize>,
    pub is_spectator: bool,
    pub stepping_carefully: bool,
    pub dampens_vibrations: bool,
    pub affected_state: Option<u16>,
}

impl EventContext {
    #[inline]
    pub fn from_player(g: &Game, slot: usize, affected_state: Option<u16>) -> Self {
        let Some(p) = g.players.get(slot).and_then(|o| o.as_ref()) else {
            return Self { affected_state, ..Default::default() };
        };
        Self {
            source_eid: Some(p.eid),
            source_uuid: Some(p.uuid),
            projectile_owner_uuid: None,
            source_player_slot: Some(slot),
            is_spectator: p.gamemode == 3,
            stepping_carefully: p.sneaking,
            dampens_vibrations: false,
            affected_state,
        }
    }

    #[inline]
    pub fn from_block(state: u16) -> Self {
        Self { affected_state: Some(state), ..Default::default() }
    }
}

struct SculkLut {
    block_flags: Vec<u8>,
    event_tags: [u8; GAME_EVENT_COUNT],
    vibration_particle_id: u32,
    block_position_source_id: u32,
    warden_entity_type: Option<u16>,
}

static LUT: OnceLock<SculkLut> = OnceLock::new();

fn lut() -> &'static SculkLut {
    LUT.get_or_init(|| {
        let d = rine_data::get();
        let blocks = &d.blocks;
        let regs = &d.registries;

        let mut block_flags = vec![0u8; blocks.states.len()];
        for (i, st) in blocks.states.iter().enumerate() {
            let bname = &blocks.blocks[st.block as usize].name;
            let short = bname.strip_prefix("minecraft:").unwrap_or(bname);
            let mut f = 0u8;
            if regs.tag_contains("minecraft:block", "minecraft:occludes_vibration_signals", bname) {
                f |= BF_OCCLUDES;
            }
            if regs.tag_contains("minecraft:block", "minecraft:dampens_vibrations", bname) {
                f |= BF_DAMPENS;
            }
            if regs.tag_contains("minecraft:block", "minecraft:vibration_resonators", bname) {
                f |= BF_RESONATOR;
            }
            match short {
                "sculk_sensor" => f |= BF_SENSOR,
                "calibrated_sculk_sensor" => f |= BF_CALIBRATED,
                "sculk_shrieker" => f |= BF_SHRIEKER,
                _ => {}
            }
            block_flags[i] = f;
        }

        let mut event_tags = [0u8; GAME_EVENT_COUNT];
        for idx in 0..GAME_EVENT_COUNT {
            // Safe: every discriminant 0..GAME_EVENT_COUNT is valid.
            let ev: GameEvent = unsafe { std::mem::transmute(idx as u8) };
            let name = ev.id_str();
            let mut m = 0u8;
            if regs.tag_contains("minecraft:game_event", "minecraft:vibrations", name) {
                m |= EV_TAG_VIBRATIONS;
            }
            if regs.tag_contains("minecraft:game_event", "minecraft:ignore_vibrations_sneaking", name) {
                m |= EV_TAG_IGNORE_SNEAKING;
            }
            if regs.tag_contains("minecraft:game_event", "minecraft:shrieker_can_listen", name) {
                m |= EV_TAG_SHRIEKER_CAN_LISTEN;
            }
            event_tags[idx] = m;
        }

        let vibration_particle_id = regs.id("minecraft:particle_type", "minecraft:vibration").unwrap_or(0);
        let block_position_source_id = regs.id("minecraft:position_source_type", "minecraft:block").unwrap_or(0);
        let warden_entity_type = d.entities.by_name("warden").map(|info| info.id as u16);

        SculkLut {
            block_flags,
            event_tags,
            vibration_particle_id,
            block_position_source_id,
            warden_entity_type,
        }
    })
}

#[inline]
fn block_flags(st: u16) -> u8 {
    lut().block_flags.get(st as usize).copied().unwrap_or(0)
}

#[inline]
pub fn is_listener_state(st: u16) -> bool {
    (block_flags(st) & (BF_SENSOR | BF_CALIBRATED | BF_SHRIEKER)) != 0
}

#[inline]
fn is_occluding_state(st: u16) -> bool {
    (block_flags(st) & BF_OCCLUDES) != 0
}

#[inline]
fn is_dampening_state(st: u16) -> bool {
    (block_flags(st) & BF_DAMPENS) != 0
}

#[inline]
fn is_resonator_state(st: u16) -> bool {
    (block_flags(st) & BF_RESONATOR) != 0
}

#[inline]
fn event_has_tag(ev: GameEvent, bit: u8) -> bool {
    (lut().event_tags[ev as usize] & bit) != 0
}

/// `VibrationInfo` (`net.minecraft.world.level.gameevent.vibrations.VibrationInfo`).
#[derive(Clone, Debug, PartialEq)]
pub struct VibrationInfo {
    pub event: GameEvent,
    pub distance: f32,
    pub pos: [f64; 3],
    pub source_uuid: Option<Uuid>,
    pub projectile_owner_uuid: Option<Uuid>,
}

impl VibrationInfo {
    fn to_nbt(&self) -> Tag {
        let uuid_tag = |u: Uuid| -> Tag {
            let b = u.as_bytes();
            Tag::IntArray(vec![
                i32::from_be_bytes([b[0], b[1], b[2], b[3]]),
                i32::from_be_bytes([b[4], b[5], b[6], b[7]]),
                i32::from_be_bytes([b[8], b[9], b[10], b[11]]),
                i32::from_be_bytes([b[12], b[13], b[14], b[15]]),
            ])
        };
        let mut m = vec![
            ("game_event".to_string(), Tag::String(self.event.id_str().to_string())),
            ("distance".to_string(), Tag::Float(self.distance)),
            (
                "pos".to_string(),
                Tag::List(vec![Tag::Double(self.pos[0]), Tag::Double(self.pos[1]), Tag::Double(self.pos[2])]),
            ),
        ];
        if let Some(u) = self.source_uuid {
            m.push(("source".to_string(), uuid_tag(u)));
        }
        if let Some(u) = self.projectile_owner_uuid {
            m.push(("projectile_owner".to_string(), uuid_tag(u)));
        }
        Tag::Compound(m)
    }

    fn from_nbt(tag: &Tag) -> Option<Self> {
        let ev_name = tag.get_str("game_event")?;
        let event = GameEvent::from_name(ev_name)?;
        let distance = match tag.get("distance") {
            Some(Tag::Float(f)) => *f,
            Some(Tag::Double(d)) => *d as f32,
            _ => 0.0,
        }
        .max(0.0);
        let pos = match tag.get("pos") {
            Some(Tag::List(v)) if v.len() >= 3 => {
                let d = |t: &Tag| match *t {
                    Tag::Double(x) => x,
                    Tag::Float(x) => x as f64,
                    _ => 0.0,
                };
                [d(&v[0]), d(&v[1]), d(&v[2])]
            }
            _ => return None,
        };
        let source_uuid = tag.get_uuid("source");
        let projectile_owner_uuid = tag.get_uuid("projectile_owner");
        Some(Self { event, distance, pos, source_uuid, projectile_owner_uuid })
    }
}

/// `VibrationSelector` (`net.minecraft.world.level.gameevent.vibrations.VibrationSelector`).
#[derive(Clone, Debug, Default)]
pub struct VibrationSelector {
    candidate: Option<(VibrationInfo, i64)>,
}

impl VibrationSelector {
    /// `VibrationSelector.addCandidate`.
    pub fn add_candidate(&mut self, new_vib: VibrationInfo, tick_time: i64) {
        if self.should_replace(&new_vib, tick_time) {
            self.candidate = Some((new_vib, tick_time));
        }
    }

    fn should_replace(&self, new_vib: &VibrationInfo, tick_time: i64) -> bool {
        let Some((prev_vib, prev_tick)) = &self.candidate else {
            return true;
        };
        if tick_time != *prev_tick {
            return false;
        }
        if new_vib.distance < prev_vib.distance {
            return true;
        }
        if new_vib.distance > prev_vib.distance {
            return false;
        }
        new_vib.event.frequency() > prev_vib.event.frequency()
    }

    /// `VibrationSelector.chosenCandidate`.
    #[inline]
    pub fn chosen_candidate(&self, time: i64) -> Option<&VibrationInfo> {
        let (info, tick) = self.candidate.as_ref()?;
        if *tick < time { Some(info) } else { None }
    }

    #[inline]
    pub fn start_over(&mut self) {
        self.candidate = None;
    }

    fn to_nbt(&self) -> Tag {
        let mut m = Vec::with_capacity(2);
        if let Some((info, tick)) = &self.candidate {
            m.push(("event".to_string(), info.to_nbt()));
            m.push(("tick".to_string(), Tag::Long(*tick)));
        } else {
            m.push(("tick".to_string(), Tag::Long(-1)));
        }
        Tag::Compound(m)
    }

    fn from_nbt(tag: &Tag) -> Self {
        let tick = match tag.get("tick") {
            Some(Tag::Long(v)) => *v,
            Some(Tag::Int(v)) => *v as i64,
            _ => -1,
        };
        let candidate = tag.get("event").and_then(VibrationInfo::from_nbt).map(|info| (info, tick));
        Self { candidate }
    }
}

/// `VibrationSystem.Data`.
#[derive(Clone, Debug, Default)]
pub struct VibrationData {
    pub current_vibration: Option<VibrationInfo>,
    pub travel_time_in_ticks: i32,
    pub selector: VibrationSelector,
    pub reload_particle: bool,
}

impl VibrationData {
    fn to_nbt(&self) -> Tag {
        let mut m = Vec::with_capacity(3);
        if let Some(cur) = &self.current_vibration {
            m.push(("event".to_string(), cur.to_nbt()));
        }
        m.push(("selector".to_string(), self.selector.to_nbt()));
        m.push(("event_delay".to_string(), Tag::Int(self.travel_time_in_ticks.max(0))));
        Tag::Compound(m)
    }

    fn from_nbt(tag: &Tag) -> Self {
        let current_vibration = tag.get("event").and_then(VibrationInfo::from_nbt);
        let selector = tag.get("selector").map(VibrationSelector::from_nbt).unwrap_or_default();
        let travel_time_in_ticks = tag.get_int("event_delay").unwrap_or(0).max(0);
        Self {
            current_vibration,
            travel_time_in_ticks,
            selector,
            reload_particle: true,
        }
    }
}

/// Per-player `WardenSpawnTracker` (`net.minecraft.world.entity.monster.warden.WardenSpawnTracker`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WardenSpawnTracker {
    pub ticks_since_last_warning: i32,
    pub warning_level: i32,
    pub cooldown_ticks: i32,
}

impl WardenSpawnTracker {
    /// `WardenSpawnTracker.tick()`.
    #[inline]
    pub fn tick(&mut self) {
        if self.ticks_since_last_warning >= WARDEN_DECREASE_INTERVAL {
            self.warning_level = (self.warning_level - 1).clamp(0, WARDEN_MAX_WARNING_LEVEL);
            self.ticks_since_last_warning = 0;
        } else {
            self.ticks_since_last_warning += 1;
        }
        if self.cooldown_ticks > 0 {
            self.cooldown_ticks -= 1;
        }
    }

    #[inline]
    pub fn reset(&mut self) {
        self.ticks_since_last_warning = 0;
        self.warning_level = 0;
        self.cooldown_ticks = 0;
    }

    #[inline]
    pub fn on_cooldown(&self) -> bool {
        self.cooldown_ticks > 0
    }

    /// `WardenSpawnTracker.increaseWarningLevel()`.
    #[inline]
    pub fn increase_warning_level(&mut self) {
        if !self.on_cooldown() {
            self.ticks_since_last_warning = 0;
            self.cooldown_ticks = WARDEN_INCREASE_COOLDOWN;
            self.warning_level = (self.warning_level + 1).clamp(0, WARDEN_MAX_WARNING_LEVEL);
        }
    }

    pub fn to_nbt(&self) -> Tag {
        Tag::Compound(vec![
            ("ticks_since_last_warning".to_string(), Tag::Int(self.ticks_since_last_warning.max(0))),
            ("warning_level".to_string(), Tag::Int(self.warning_level.clamp(0, WARDEN_MAX_WARNING_LEVEL))),
            ("cooldown_ticks".to_string(), Tag::Int(self.cooldown_ticks.max(0))),
        ])
    }

    pub fn from_nbt(tag: &Tag) -> Self {
        Self {
            ticks_since_last_warning: tag.get_int("ticks_since_last_warning").unwrap_or(0).max(0),
            warning_level: tag.get_int("warning_level").unwrap_or(0).clamp(0, WARDEN_MAX_WARNING_LEVEL),
            cooldown_ticks: tag.get_int("cooldown_ticks").unwrap_or(0).max(0),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ListenerKind {
    Sensor,
    CalibratedSensor,
    Shrieker,
}

impl ListenerKind {
    #[inline]
    fn from_state(st: u16) -> Option<Self> {
        let f = block_flags(st);
        if (f & BF_SENSOR) != 0 {
            Some(Self::Sensor)
        } else if (f & BF_CALIBRATED) != 0 {
            Some(Self::CalibratedSensor)
        } else if (f & BF_SHRIEKER) != 0 {
            Some(Self::Shrieker)
        } else {
            None
        }
    }

    #[inline]
    fn radius(self) -> i32 {
        match self {
            Self::Sensor => SENSOR_RADIUS,
            Self::CalibratedSensor => CALIBRATED_RADIUS,
            Self::Shrieker => SHRIEKER_RADIUS,
        }
    }

    #[inline]
    fn listenable_tag(self) -> u8 {
        match self {
            Self::Sensor | Self::CalibratedSensor => EV_TAG_VIBRATIONS,
            Self::Shrieker => EV_TAG_SHRIEKER_CAN_LISTEN,
        }
    }
}

struct ListenerEntry {
    kind: ListenerKind,
    data: VibrationData,
    last_vibration_frequency: u8,
    warning_level: i32,
}

impl ListenerEntry {
    fn new(kind: ListenerKind) -> Self {
        Self {
            kind,
            data: VibrationData::default(),
            last_vibration_frequency: 0,
            warning_level: 0,
        }
    }

    fn load_nbt(&mut self, tag: &Tag) {
        if let Some(listener) = tag.get("listener") {
            self.data = VibrationData::from_nbt(listener);
        }
        match self.kind {
            ListenerKind::Sensor | ListenerKind::CalibratedSensor => {
                self.last_vibration_frequency = tag.get_int("last_vibration_frequency").unwrap_or(0).clamp(0, 15) as u8;
            }
            ListenerKind::Shrieker => {
                self.warning_level = tag.get_int("warning_level").unwrap_or(0).clamp(0, WARDEN_MAX_WARNING_LEVEL);
            }
        }
    }

    fn save_nbt(&self, nbt: &mut Tag) {
        let Tag::Compound(map) = nbt else { return };
        let set_entry = |map: &mut Vec<(String, Tag)>, key: &str, val: Tag| {
            if let Some((_, slot)) = map.iter_mut().find(|(k, _)| k == key) {
                *slot = val;
            } else {
                map.push((key.to_string(), val));
            }
        };
        set_entry(map, "listener", self.data.to_nbt());
        match self.kind {
            ListenerKind::Sensor | ListenerKind::CalibratedSensor => {
                set_entry(map, "last_vibration_frequency", Tag::Int(self.last_vibration_frequency as i32));
            }
            ListenerKind::Shrieker => {
                set_entry(map, "warning_level", Tag::Int(self.warning_level));
            }
        }
    }
}

#[derive(Default)]
struct DimSculk {
    entries: AHashMap<BlockPos, ListenerEntry>,
    /// Section `(cx, sy, cz)` -> listener positions in that section.
    sections: AHashMap<(i32, i32, i32), Vec<BlockPos>>,
    /// Chunk `ChunkPos` -> listener positions in that chunk (for fast stepOn check).
    by_chunk: AHashMap<ChunkPos, Vec<BlockPos>>,
}

impl DimSculk {
    fn insert(&mut self, pos: BlockPos, entry: ListenerEntry) {
        let is_new = !self.entries.contains_key(&pos);
        self.entries.insert(pos, entry);
        if is_new {
            let sec = (pos.x >> 4, pos.y >> 4, pos.z >> 4);
            self.sections.entry(sec).or_default().push(pos);
            let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
            self.by_chunk.entry(cp).or_default().push(pos);
        }
    }

    fn remove(&mut self, pos: BlockPos) -> Option<ListenerEntry> {
        let removed = self.entries.remove(&pos)?;
        let sec = (pos.x >> 4, pos.y >> 4, pos.z >> 4);
        if let Some(v) = self.sections.get_mut(&sec) {
            v.retain(|&p| p != pos);
            if v.is_empty() {
                self.sections.remove(&sec);
            }
        }
        let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        if let Some(v) = self.by_chunk.get_mut(&cp) {
            v.retain(|&p| p != pos);
            if v.is_empty() {
                self.by_chunk.remove(&cp);
            }
        }
        Some(removed)
    }
}

/// Fixed ring-buffer capacity for recent world vibrations consumed by Warden/Allay AI.
pub const VIBRATION_RING_CAP: usize = 64;

/// Lightweight copyable vibration record emitted by `emit_game_event` (zero heap allocation).
#[derive(Clone, Copy, Debug)]
pub struct RecentVibration {
    pub tick: u64,
    pub dim: DimensionId,
    pub event: GameEvent,
    pub pos: [f64; 3],
    pub source_uuid: Option<Uuid>,
    pub source_player_slot: Option<usize>,
    pub projectile_owner_uuid: Option<Uuid>,
    pub stepping_carefully: bool,
    pub dampens_vibrations: bool,
}

/// Callback hook invoked synchronously on `emit_game_event` for AI listeners (Warden/Allay).
pub type VibrationHook = fn(&mut Game, &RecentVibration);

/// Per-`Game` Sculk & Vibration state (stored inside `blocks::State`, zero global statics).
pub struct SculkState {
    dims: [DimSculk; 3],
    pending_shrieker_responds: Vec<(DimensionId, BlockPos, i32)>,
    scratch_pos: Vec<BlockPos>,
    scratch_deliver: Vec<(BlockPos, ListenerKind, VibrationInfo, f32)>,
    scratch_particles: Vec<(BlockPos, [f64; 3], i32)>,
    vib_ring: [Option<RecentVibration>; VIBRATION_RING_CAP],
    vib_ring_head: usize,
    vib_ring_len: usize,
    vib_hooks: Vec<VibrationHook>,
}

impl Default for SculkState {
    fn default() -> Self {
        Self {
            dims: Default::default(),
            pending_shrieker_responds: Vec::new(),
            scratch_pos: Vec::new(),
            scratch_deliver: Vec::new(),
            scratch_particles: Vec::new(),
            vib_ring: [None; VIBRATION_RING_CAP],
            vib_ring_head: 0,
            vib_ring_len: 0,
            vib_hooks: Vec::new(),
        }
    }
}

#[inline]
fn dim_idx(dim: DimensionId) -> usize {
    match dim { DimensionId::Overworld => 0, DimensionId::Nether => 1, DimensionId::End => 2 }
}

impl SculkState {
    #[inline]
    pub fn is_empty(&self, dim: DimensionId) -> bool { self.dims[dim_idx(dim)].entries.is_empty() }

    /// `SculkSensorBlockEntity.getLastVibrationFrequency`.
    #[inline]
    pub fn last_vibration_frequency(&self, dim: DimensionId, pos: BlockPos) -> u8 {
        self.dims[dim_idx(dim)].entries.get(&pos).map_or(0, |e| e.last_vibration_frequency)
    }

    /// Queue a `SculkShriekerBlockEntity.tryRespond` from redstone `tick_block` or `after_removal`.
    #[inline]
    pub fn queue_shrieker_respond(&mut self, dim: DimensionId, pos: BlockPos) {
        let wl = self.dims[dim_idx(dim)].entries.get(&pos).map_or(0, |e| e.warning_level);
        if wl > 0 { self.pending_shrieker_responds.push((dim, pos, wl)); }
    }

    #[inline]
    pub fn record_vibration(&mut self, vib: RecentVibration) {
        self.vib_ring[self.vib_ring_head] = Some(vib);
        self.vib_ring_head = (self.vib_ring_head + 1) % VIBRATION_RING_CAP;
        if self.vib_ring_len < VIBRATION_RING_CAP { self.vib_ring_len += 1; }
    }

    pub fn register_vibration_hook(&mut self, hook: VibrationHook) {
        if !self.vib_hooks.iter().any(|&h| (h as usize) == (hook as usize)) {
            self.vib_hooks.push(hook);
        }
    }

    /// Iterates recorded vibrations in `dim` at or after `min_tick` in chronological order (zero alloc).
    pub fn for_each_vibration_since(&self, dim: DimensionId, min_tick: u64, mut f: impl FnMut(&RecentVibration)) {
        let start = (self.vib_ring_head + VIBRATION_RING_CAP - self.vib_ring_len) % VIBRATION_RING_CAP;
        for i in 0..self.vib_ring_len {
            if let Some(v) = &self.vib_ring[(start + i) % VIBRATION_RING_CAP] {
                if v.dim == dim && v.tick >= min_tick { f(v); }
            }
        }
    }
}

/// Scan a freshly loaded chunk's block entities for sculk sensors and shriekers.
pub fn on_chunk_loaded(g: &mut Game, dim: DimensionId, cp: ChunkPos) {
    let mut found: Vec<(BlockPos, ListenerKind, Option<Tag>)> = Vec::new();
    if let Some(slot) = g.dim_world(dim).chunks.get(&cp) {
        for be in &slot.chunk.block_entities {
            let pos = BlockPos::new(cp.x * 16 + be.x as i32, be.y as i32, cp.z * 16 + be.z as i32);
            let st = slot.chunk.get(be.x as i32, be.y as i32, be.z as i32);
            if let Some(kind) = ListenerKind::from_state(st) {
                found.push((pos, kind, be.nbt.clone()));
            }
        }
    }
    let d = &mut g.blocks.sculk.dims[dim_idx(dim)];
    for (pos, kind, nbt) in found {
        let mut entry = ListenerEntry::new(kind);
        if let Some(tag) = &nbt {
            entry.load_nbt(tag);
        }
        d.insert(pos, entry);
    }
}

/// Sync newly placed/removed sculk listener blocks from `World`.
pub fn sync_changes(g: &mut Game, dim: DimensionId) {
    let changes = g.dim_world_mut(dim).take_sculk_changed();
    if changes.is_empty() {
        return;
    }
    for (pos, old_st, new_st) in changes {
        let old_kind = ListenerKind::from_state(old_st);
        let new_kind = ListenerKind::from_state(new_st);
        if old_kind == new_kind {
            continue;
        }
        if let Some(ok) = old_kind {
            let removed = g.blocks.sculk.dims[dim_idx(dim)].remove(pos);
            // `SculkShriekerBlockEntity.preRemoveSideEffects`: respond if removed while shrieking.
            if ok == ListenerKind::Shrieker && rs_data::on(old_st, rs_data::P::Shrieking) {
                if let Some(entry) = removed {
                    if entry.warning_level > 0 {
                        g.blocks.sculk.pending_shrieker_responds.push((dim, pos, entry.warning_level));
                    }
                }
            }
        }
        if let Some(nk) = new_kind {
            let mut entry = ListenerEntry::new(nk);
            let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
            if let Some(slot) = g.dim_world(dim).chunks.get(&cp) {
                if let Some(be) = crate::game::blockent::find(&slot.chunk, pos) {
                    if let Some(tag) = &be.nbt {
                        entry.load_nbt(tag);
                    }
                }
            }
            g.blocks.sculk.dims[dim_idx(dim)].insert(pos, entry);
        }
    }
}

fn persist_entry(g: &mut Game, dim: DimensionId, pos: BlockPos) {
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let idx = dim_idx(dim);
    let Some(entry) = g.blocks.sculk.dims[idx].entries.get(&pos) else { return };
    // Clone minimal NBT update so we can borrow world mutably without conflict.
    let mut tmp = Tag::Compound(Vec::new());
    entry.save_nbt(&mut tmp);
    if let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&cp) {
        if let Some(be) = crate::game::blockent::find_mut(&mut slot.chunk, pos) {
            let dst_tag = be.nbt.get_or_insert_with(|| Tag::Compound(Vec::new()));
            if let (Tag::Compound(dst), Tag::Compound(src)) = (dst_tag, tmp) {
                for (k, v) in src {
                    if let Some((_, s)) = dst.iter_mut().find(|(dk, _)| *dk == k) {
                        *s = v;
                    } else {
                        dst.push((k, v));
                    }
                }
                slot.chunk.dirty = true;
            }
        }
    }
}

/// Vanilla `BlockGetter.traverseBlocks` + `VibrationSystem.Listener.isOccluded`.
/// Returns `true` only if ALL 6 cardinal-nudged rays from block center of `origin`
/// to block center of `dest` hit an `OCCLUDES_VIBRATION_SIGNALS` block (wool).
pub fn is_occluded_with<F>(origin: [f64; 3], dest: [f64; 3], mut is_occluding: F) -> bool
where
    F: FnMut(BlockPos) -> bool,
{
    let from = [origin[0].floor() + 0.5, origin[1].floor() + 0.5, origin[2].floor() + 0.5];
    let to = [dest[0].floor() + 0.5, dest[1].floor() + 0.5, dest[2].floor() + 0.5];
    const NUDGE: f64 = 1.0e-5_f32 as f64;
    const DIRS: [[f64; 3]; 6] = [
        [0.0, -NUDGE, 0.0],
        [0.0, NUDGE, 0.0],
        [0.0, 0.0, -NUDGE],
        [0.0, 0.0, NUDGE],
        [-NUDGE, 0.0, 0.0],
        [NUDGE, 0.0, 0.0],
    ];
    for d in DIRS {
        let nudged = [from[0] + d[0], from[1] + d[1], from[2] + d[2]];
        if !ray_hits_occluder(nudged, to, &mut is_occluding) {
            return false;
        }
    }
    true
}

/// Exact vanilla `BlockGetter.traverseBlocks` DDA traversal.
fn ray_hits_occluder<F>(from: [f64; 3], to: [f64; 3], is_occluding: &mut F) -> bool
where
    F: FnMut(BlockPos) -> bool,
{
    if from == to {
        return false;
    }
    let lerp = |d: f64, a: f64, b: f64| a + d * (b - a);
    let to_x = lerp(-1.0e-7, to[0], from[0]);
    let to_y = lerp(-1.0e-7, to[1], from[1]);
    let to_z = lerp(-1.0e-7, to[2], from[2]);
    let from_x = lerp(-1.0e-7, from[0], to[0]);
    let from_y = lerp(-1.0e-7, from[1], to[1]);
    let from_z = lerp(-1.0e-7, from[2], to[2]);

    let mut cx = from_x.floor() as i32;
    let mut cy = from_y.floor() as i32;
    let mut cz = from_z.floor() as i32;
    if is_occluding(BlockPos::new(cx, cy, cz)) {
        return true;
    }

    let dx = to_x - from_x;
    let dy = to_y - from_y;
    let dz = to_z - from_z;
    let sign = |v: f64| -> i32 {
        if v == 0.0 { 0 } else if v > 0.0 { 1 } else { -1 }
    };
    let sx = sign(dx);
    let sy = sign(dy);
    let sz = sign(dz);
    let t_dx = if sx == 0 { f64::MAX } else { sx as f64 / dx };
    let t_dy = if sy == 0 { f64::MAX } else { sy as f64 / dy };
    let t_dz = if sz == 0 { f64::MAX } else { sz as f64 / dz };
    let frac = |v: f64| v - v.floor();
    let mut tx = t_dx * if sx > 0 { 1.0 - frac(from_x) } else { frac(from_x) };
    let mut ty = t_dy * if sy > 0 { 1.0 - frac(from_y) } else { frac(from_y) };
    let mut tz = t_dz * if sz > 0 { 1.0 - frac(from_z) } else { frac(from_z) };

    while tx <= 1.0 || ty <= 1.0 || tz <= 1.0 {
        if tx < ty {
            if tx < tz {
                cx += sx;
                tx += t_dx;
            } else {
                cz += sz;
                tz += t_dz;
            }
        } else if ty < tz {
            cy += sy;
            ty += t_dy;
        } else {
            cz += sz;
            tz += t_dz;
        }
        if is_occluding(BlockPos::new(cx, cy, cz)) {
            return true;
        }
    }
    false
}

#[inline]
fn block_pos_containing(p: [f64; 3]) -> BlockPos {
    BlockPos::new(p[0].floor() as i32, p[1].floor() as i32, p[2].floor() as i32)
}

#[inline]
fn dist_sqr_block(a: BlockPos, b: BlockPos) -> i64 {
    let dx = (a.x - b.x) as i64;
    let dy = (a.y - b.y) as i64;
    let dz = (a.z - b.z) as i64;
    dx * dx + dy * dy + dz * dz
}

#[inline]
fn dist_vec3(a: [f64; 3], b: [f64; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt() as f32
}

/// Vanilla `ServerLevel.gameEvent` -> `GameEventDispatcher.post`.
/// Records vibrations for AI hooks (Warden/Allay) and delivers to sculk listeners.
pub fn emit_game_event(g: &mut Game, dim: DimensionId, event: GameEvent, pos: [f64; 3], ctx: EventContext) {
    // Live Allay & Parrot listeners for JukeboxPlay / JukeboxStopPlay / NoteBlockPlay.
    if matches!(event, GameEvent::JukeboxPlay | GameEvent::JukeboxStopPlay | GameEvent::NoteBlockPlay) {
        let bp = [pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32];
        let ents = &rine_data::get().entities.list;
        for e in &mut g.entities.list {
            if e.removed || e.dim != dim {
                continue;
            }
            let crate::game::entity::Kind::Mob(m) = &mut e.kind else { continue };
            if m.dead {
                continue;
            }
            let name = ents.get(e.ty as usize).map_or("", |t| t.name.as_str());
            let dx = e.pos[0] - pos[0];
            let dy = e.pos[1] - pos[1];
            let dz = e.pos[2] - pos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            match (name, event) {
                ("allay", GameEvent::JukeboxPlay) if d2 <= 64.0 * 64.0 => m.behavior.allay_set_jukebox(bp, true),
                ("allay", GameEvent::JukeboxStopPlay) if d2 <= 64.0 * 64.0 => m.behavior.allay_set_jukebox(bp, false),
                ("allay", GameEvent::NoteBlockPlay) if d2 <= 16.0 * 16.0 => m.behavior.allay_set_noteblock(bp),
                ("parrot", GameEvent::JukeboxPlay) if d2 <= 3.5 * 3.5 => m.behavior.parrot_set_jukebox(bp, true),
                ("parrot", GameEvent::JukeboxStopPlay) if d2 <= 16.0 * 16.0 => m.behavior.parrot_set_jukebox(bp, false),
                _ => {}
            }
        }
    }
    if event_has_tag(event, EV_TAG_VIBRATIONS) && !ctx.is_spectator && !ctx.affected_state.is_some_and(is_dampening_state) {
        let rv = RecentVibration {
            tick: g.tick, dim, event, pos,
            source_uuid: ctx.source_uuid,
            source_player_slot: ctx.source_player_slot,
            projectile_owner_uuid: ctx.projectile_owner_uuid,
            stepping_carefully: ctx.stepping_carefully,
            dampens_vibrations: ctx.dampens_vibrations,
        };
        g.blocks.sculk.record_vibration(rv);
        let n_hooks = g.blocks.sculk.vib_hooks.len();
        for i in 0..n_hooks {
            let hook = g.blocks.sculk.vib_hooks[i];
            hook(g, &rv);
        }
    }
    sync_changes(g, dim);
    if g.entities.world_events.has_vibration_listeners() {
        if let Some(bev) = to_brain_event(event) {
            let bctx = crate::game::entity::ai::behaviors::brain::GameEventContext {
                source_eid: ctx.source_player_slot.and_then(|s| g.players.get(s).and_then(|o| o.as_ref()).map(|p| p.eid)),
                source_uuid: ctx.source_uuid,
                projectile_owner_eid: None,
                projectile_owner_uuid: ctx.projectile_owner_uuid,
                dampened: ctx.stepping_carefully || ctx.dampens_vibrations,
            };
            let w = match dim { DimensionId::Overworld => &g.world, DimensionId::Nether => &g.extra_worlds[0], DimensionId::End => &g.extra_worlds[1] };
            g.entities.world_events.emit_game_event(g.tick as i64, dim, pos, bev, bctx, |x, y, z| w.get_block(x, y, z));
        }
    }
    if g.blocks.sculk.is_empty(dim) {
        return;
    }
    let radius = event.notification_radius();
    let center = block_pos_containing(pos);
    let min_sx = (center.x - radius) >> 4;
    let max_sx = (center.x + radius) >> 4;
    let min_sy = (center.y - radius) >> 4;
    let max_sy = (center.y + radius) >> 4;
    let min_sz = (center.z - radius) >> 4;
    let max_sz = (center.z + radius) >> 4;

    // Collect candidate listener positions from sections in range using reusable scratch buffer.
    let mut candidates = std::mem::take(&mut g.blocks.sculk.scratch_pos);
    candidates.clear();
    {
        let dim_sculk = &g.blocks.sculk.dims[dim_idx(dim)];
        for sx in min_sx..=max_sx {
            for sz in min_sz..=max_sz {
                for sy in min_sy..=max_sy {
                    if let Some(list) = dim_sculk.sections.get(&(sx, sy, sz)) {
                        for &lpos in list {
                            if let Some(entry) = dim_sculk.entries.get(&lpos) {
                                let lr = entry.kind.radius() as i64;
                                if dist_sqr_block(lpos, center) <= lr * lr {
                                    candidates.push(lpos);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let game_time = g.tick as i64;
    let mut triggered_avoid = false;
    for &lpos in &candidates {
        let Some(kind) = g.blocks.sculk.dims[dim_idx(dim)].entries.get(&lpos).map(|e| e.kind) else { continue };
        if g.blocks.sculk.dims[dim_idx(dim)].entries.get(&lpos).is_some_and(|e| e.data.current_vibration.is_some()) { continue; }
        // `VibrationSystem.User.isValidVibration`
        if !event_has_tag(event, kind.listenable_tag()) || ctx.is_spectator { continue; }
        if ctx.stepping_carefully && event_has_tag(event, EV_TAG_IGNORE_SNEAKING) {
            if !triggered_avoid && matches!(kind, ListenerKind::Sensor | ListenerKind::CalibratedSensor) {
                triggered_avoid = true;
                if let Some(pslot) = resolve_player_slot(g, dim, ctx.source_uuid, ctx.projectile_owner_uuid, ctx.source_player_slot) {
                    let done = g.players.get_mut(pslot).and_then(|o| o.as_mut()).map(|p| p.advancements.on_avoid_vibration());
                    if let Some(done) = done {
                        if !done.is_empty() { g.finish_advancements(pslot, done, true); }
                    }
                }
            }
            continue;
        }
        if ctx.dampens_vibrations || ctx.affected_state.is_some_and(is_dampening_state) { continue; }

        let lstate = g.dim_world(dim).get_block(lpos.x, lpos.y, lpos.z);
        // Listener-specific `canReceiveVibration`
        let can_receive = match kind {
            ListenerKind::Sensor => {
                (!center.eq(&lpos) || !matches!(event, GameEvent::BlockDestroy | GameEvent::BlockPlace))
                    && event.frequency() != 0
                    && rs_data::get(lstate, rs_data::P::SculkSensorPhase) == rs_data::SCULK_PHASE_INACTIVE
            }
            ListenerKind::CalibratedSensor => {
                let freq = event.frequency();
                let facing = rs_data::get(lstate, rs_data::P::Facing);
                let back_sig = crate::game::redstone::calibrated_back_signal_dim(g, dim, lpos, facing);
                (back_sig == 0 || freq == back_sig)
                    && (!center.eq(&lpos) || !matches!(event, GameEvent::BlockDestroy | GameEvent::BlockPlace))
                    && freq != 0
                    && rs_data::get(lstate, rs_data::P::SculkSensorPhase) == rs_data::SCULK_PHASE_INACTIVE
            }
            ListenerKind::Shrieker => {
                !rs_data::on(lstate, rs_data::P::Shrieking) && resolve_player_slot(g, dim, ctx.source_uuid, ctx.projectile_owner_uuid, ctx.source_player_slot).is_some()
            }
        };
        if !can_receive {
            continue;
        }

        let dest = [lpos.x as f64 + 0.5, lpos.y as f64 + 0.5, lpos.z as f64 + 0.5];
        let occluded = is_occluded_with(pos, dest, |p| {
            let st = g.dim_world(dim).get_block(p.x, p.y, p.z);
            is_occluding_state(st)
        });
        if occluded {
            continue;
        }

        let dist = dist_vec3(pos, dest);
        let vib = VibrationInfo {
            event,
            distance: dist,
            pos,
            source_uuid: ctx.source_uuid,
            projectile_owner_uuid: ctx.projectile_owner_uuid,
        };
        if let Some(entry) = g.blocks.sculk.dims[dim_idx(dim)].entries.get_mut(&lpos) {
            entry.data.selector.add_candidate(vib, game_time);
        }
    }

    candidates.clear();
    g.blocks.sculk.scratch_pos = candidates;
}

/// Convenience helper for block-centered game events (`ServerLevel.gameEvent(event, BlockPos, Context)`).
#[inline]
pub fn emit_block_event(g: &mut Game, dim: DimensionId, event: GameEvent, pos: BlockPos, ctx: EventContext) {
    emit_game_event(g, dim, event, [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5], ctx);
}

fn resolve_player_slot(
    g: &Game,
    dim: DimensionId,
    source_uuid: Option<Uuid>,
    proj_owner_uuid: Option<Uuid>,
    hint_slot: Option<usize>,
) -> Option<usize> {
    if let Some(slot) = hint_slot {
        if let Some(p) = g.players.get(slot).and_then(|o| o.as_ref()) {
            if p.dim == dim && p.gamemode != 3 && p.health > 0.0 {
                return Some(slot);
            }
        }
    }
    let target_uuid = proj_owner_uuid.or(source_uuid)?;
    g.players.iter().enumerate().find_map(|(i, o)| {
        let p = o.as_ref()?;
        (p.uuid == target_uuid && p.dim == dim && p.gamemode != 3 && p.health > 0.0).then_some(i)
    })
}

/// Main per-tick update for Sculk & Vibrations:
/// 1. Syncs placed/removed sculk listeners across all dimensions.
/// 2. Ticks `WardenSpawnTracker` for all alive players.
/// 3. Processes `SculkSensorBlock.stepOn` and `SculkShriekerBlock.stepOn` for players standing on them.
/// 4. Runs `VibrationSystem.Ticker.tick` for all loaded listeners.
/// 5. Flushes `SculkShriekerBlockEntity.tryRespond` from finished 90-tick shrieks or broken shrieking blocks.
pub fn tick(g: &mut Game) {
    // 1. Tick per-player `WardenSpawnTracker` (`ServerPlayer.tick`).
    for p in g.players.iter_mut().flatten() {
        if p.health > 0.0 {
            p.warden_spawn_tracker.tick();
        }
    }

    for dim in DimensionId::ALL {
        sync_changes(g, dim);
        if g.blocks.sculk.is_empty(dim) {
            continue;
        }
        // 2. Player `stepOn` for SculkSensorBlock & SculkShriekerBlock.
        tick_step_on(g, dim);
        // 3. `VibrationSystem.Ticker.tick` for all loaded listeners in `dim`.
        tick_listeners(g, dim);
    }

    // 4. Flush pending `SculkShriekerBlockEntity.tryRespond`.
    if !g.blocks.sculk.pending_shrieker_responds.is_empty() {
        let pending = std::mem::take(&mut g.blocks.sculk.pending_shrieker_responds);
        for (dim, pos, wl) in pending {
            try_respond_shrieker(g, dim, pos, wl);
        }
    }
}

/// `SculkSensorBlock.stepOn` & `SculkShriekerBlock.stepOn` for players standing on top.
fn tick_step_on(g: &mut Game, dim: DimensionId) {
    let mut stepped_sensors: Vec<(BlockPos, usize, [f64; 3])> = Vec::new();
    let mut stepped_shriekers: Vec<(BlockPos, usize)> = Vec::new();
    let idx = dim_idx(dim);
    for (slot, p_opt) in g.players.iter().enumerate() {
        let Some(p) = p_opt else { continue };
        if p.dim != dim || !p.on_ground || p.gamemode == 3 || p.health <= 0.0 || p.sneaking {
            continue;
        }
        // Block the player is standing on: feet - 0.2 (half-height sculk sensor/shrieker is 0.5 tall).
        let bx = p.pos[0].floor() as i32;
        let by = (p.pos[1] - 0.2).floor() as i32;
        let bz = p.pos[2].floor() as i32;
        let bpos = BlockPos::new(bx, by, bz);
        let cp = ChunkPos::new(bx >> 4, bz >> 4);
        if !g.blocks.sculk.dims[idx].by_chunk.contains_key(&cp) {
            continue;
        }
        let Some(entry) = g.blocks.sculk.dims[idx].entries.get(&bpos) else { continue };
        match entry.kind {
            ListenerKind::Sensor | ListenerKind::CalibratedSensor => {
                if entry.data.current_vibration.is_none() {
                    stepped_sensors.push((bpos, slot, p.pos));
                }
            }
            ListenerKind::Shrieker => {
                stepped_shriekers.push((bpos, slot));
            }
        }
    }

    let game_time = g.tick as i64;
    for (bpos, slot, ppos) in stepped_sensors {
        let st = g.dim_world(dim).get_block(bpos.x, bpos.y, bpos.z);
        if rs_data::get(st, rs_data::P::SculkSensorPhase) != rs_data::SCULK_PHASE_INACTIVE {
            continue;
        }
        if matches!(ListenerKind::from_state(st), Some(ListenerKind::CalibratedSensor)) {
            let facing = rs_data::get(st, rs_data::P::Facing);
            let back = crate::game::redstone::calibrated_back_signal_dim(g, dim, bpos, facing);
            if back != 0 && GameEvent::Step.frequency() != back {
                continue;
            }
        }
        let ctx = EventContext::from_player(g, slot, Some(st));
        let dest = [bpos.x as f64 + 0.5, bpos.y as f64 + 0.5, bpos.z as f64 + 0.5];
        let vib = VibrationInfo {
            event: GameEvent::Step,
            distance: dist_vec3(ppos, dest),
            pos: ppos,
            source_uuid: ctx.source_uuid,
            projectile_owner_uuid: None,
        };
        if let Some(entry) = g.blocks.sculk.dims[idx].entries.get_mut(&bpos) {
            entry.data.selector.add_candidate(vib, game_time);
        }
    }

    for (bpos, slot) in stepped_shriekers {
        try_shriek(g, dim, bpos, slot);
    }
}

fn are_adjacent_chunks_loaded(g: &Game, dim: DimensionId, pos: BlockPos) -> bool {
    let cx = pos.x >> 4;
    let cz = pos.z >> 4;
    let w = g.dim_world(dim);
    for dx in -1..=1 {
        for dz in -1..=1 {
            if !w.chunks.contains_key(&ChunkPos::new(cx + dx, cz + dz)) {
                return false;
            }
        }
    }
    true
}

fn tick_listeners(g: &mut Game, dim: DimensionId) {
    let idx = dim_idx(dim);
    let game_time = g.tick as i64;
    let mut deliver = std::mem::take(&mut g.blocks.sculk.scratch_deliver);
    let mut particles = std::mem::take(&mut g.blocks.sculk.scratch_particles);
    deliver.clear();
    particles.clear();

    for (&pos, entry) in &mut g.blocks.sculk.dims[idx].entries {
        if entry.data.current_vibration.is_none() {
            if let Some(chosen) = entry.data.selector.chosen_candidate(game_time).cloned() {
                let travel = chosen.distance.floor() as i32;
                let origin = chosen.pos;
                entry.data.current_vibration = Some(chosen);
                entry.data.travel_time_in_ticks = travel;
                entry.data.reload_particle = false;
                entry.data.selector.start_over();
                particles.push((pos, origin, travel));
            }
        }
        if entry.data.current_vibration.is_some() {
            if entry.data.reload_particle {
                if let Some(cur) = &entry.data.current_vibration {
                    let initial = cur.distance.floor().max(1.0);
                    let alpha = 1.0 - (entry.data.travel_time_in_ticks as f64 / initial as f64);
                    let dest = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
                    let ppos = [
                        cur.pos[0] + alpha * (dest[0] - cur.pos[0]),
                        cur.pos[1] + alpha * (dest[1] - cur.pos[1]),
                        cur.pos[2] + alpha * (dest[2] - cur.pos[2]),
                    ];
                    particles.push((pos, ppos, entry.data.travel_time_in_ticks));
                }
                entry.data.reload_particle = false;
            }
            entry.data.travel_time_in_ticks = (entry.data.travel_time_in_ticks - 1).max(0);
            if entry.data.travel_time_in_ticks <= 0 {
                if let Some(cur) = entry.data.current_vibration.clone() {
                    let origin_block = block_pos_containing(cur.pos);
                    let recv_dist = (dist_sqr_block(origin_block, pos) as f64).sqrt() as f32;
                    deliver.push((pos, entry.kind, cur, recv_dist));
                }
            }
        }
    }

    // Encode each vibration particle packet ONCE and broadcast to chunk viewers.
    let l = lut();
    for &(dest_pos, origin, travel) in &particles {
        let frame = out::frame(out::level_particles_vibration(
            l.vibration_particle_id,
            l.block_position_source_id,
            dest_pos,
            travel,
            origin,
        ));
        let cp = ChunkPos::new(origin[0].floor() as i32 >> 4, origin[2].floor() as i32 >> 4);
        g.send_chunk_viewers_dim(dim, cp, &frame);
    }

    // Deliver arrived vibrations (`VibrationSystem.Ticker.receiveVibration`).
    for (pos, kind, vib, recv_dist) in deliver.drain(..) {
        if !are_adjacent_chunks_loaded(g, dim, pos) {
            continue;
        }
        if let Some(entry) = g.blocks.sculk.dims[idx].entries.get_mut(&pos) {
            entry.data.current_vibration = None;
        }
        match kind {
            ListenerKind::Sensor | ListenerKind::CalibratedSensor => {
                on_sensor_receive(g, dim, pos, kind, &vib, recv_dist);
            }
            ListenerKind::Shrieker => {
                if let Some(pslot) = resolve_player_slot(g, dim, vib.source_uuid, vib.projectile_owner_uuid, None) {
                    try_shriek(g, dim, pos, pslot);
                }
            }
        }
        persist_entry(g, dim, pos);
    }

    particles.clear();
    g.blocks.sculk.scratch_deliver = deliver;
    g.blocks.sculk.scratch_particles = particles;
}

/// `SculkSensorBlockEntity.VibrationUser.onReceiveVibration` + `SculkSensorBlock.activate`.
fn on_sensor_receive(g: &mut Game, dim: DimensionId, pos: BlockPos, kind: ListenerKind, vib: &VibrationInfo, recv_dist: f32) {
    let freq = vib.event.frequency();
    if freq == 0 {
        return;
    }
    let power = redstone_strength_for_distance(recv_dist, kind.radius());
    if let Some(entry) = g.blocks.sculk.dims[dim_idx(dim)].entries.get_mut(&pos) {
        entry.last_vibration_frequency = freq;
    }
    if !crate::game::redstone::sculk_sensor_activate_dim(g, dim, pos, power) {
        return;
    }

    // `SculkSensorBlock.tryResonateVibration`
    const OFFSETS: [(i32, i32, i32); 6] = [(0, -1, 0), (0, 1, 0), (0, 0, -1), (0, 0, 1), (-1, 0, 0), (1, 0, 0)];
    if let Some(res_event) = GameEvent::resonance_for_frequency(freq) {
        let pitch = resonance_pitch(freq);
        for (dx, dy, dz) in OFFSETS {
            let rpos = pos.offset(dx, dy, dz);
            let rst = g.dim_world(dim).get_block(rpos.x, rpos.y, rpos.z);
            if is_resonator_state(rst) {
                let rctx = EventContext {
                    source_uuid: vib.source_uuid,
                    projectile_owner_uuid: vib.projectile_owner_uuid,
                    affected_state: Some(rst),
                    ..Default::default()
                };
                emit_block_event(g, dim, res_event, rpos, rctx);
                crate::game::track::sound_near_dim(
                    g,
                    dim,
                    "minecraft:block.amethyst_block.resonate",
                    SOUND_CAT_BLOCKS,
                    [rpos.x as f64 + 0.5, rpos.y as f64 + 0.5, rpos.z as f64 + 0.5],
                    1.0,
                    pitch,
                    None,
                );
            }
        }
    }

    // `level.gameEvent(sourceEntity, GameEvent.SCULK_SENSOR_TENDRILS_CLICKING, pos)`
    let click_ctx = EventContext {
        source_uuid: vib.source_uuid,
        projectile_owner_uuid: vib.projectile_owner_uuid,
        ..Default::default()
    };
    emit_block_event(g, dim, GameEvent::SculkSensorTendrilsClicking, pos, click_ctx);
}

/// `SculkShriekerBlockEntity.canRespond`.
fn shrieker_can_respond(g: &Game, dim: DimensionId, st: u16) -> bool {
    let _ = dim;
    rs_data::on(st, rs_data::P::CanSummon)
        && cmd_world::difficulty(g) != 0
        && g.rules.bool("spawn_wardens")
}

/// `SculkShriekerBlockEntity.tryShriek`.
pub fn try_shriek(g: &mut Game, dim: DimensionId, pos: BlockPos, player_slot: usize) {
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    if ListenerKind::from_state(st) != Some(ListenerKind::Shrieker) {
        return;
    }
    if rs_data::on(st, rs_data::P::Shrieking) {
        return;
    }
    if let Some(entry) = g.blocks.sculk.dims[dim_idx(dim)].entries.get_mut(&pos) {
        entry.warning_level = 0;
    }
    let can_resp = shrieker_can_respond(g, dim, st);
    if can_resp {
        let Some(wl) = try_warn_warden(g, dim, pos, player_slot) else {
            return;
        };
        if let Some(entry) = g.blocks.sculk.dims[dim_idx(dim)].entries.get_mut(&pos) {
            entry.warning_level = wl;
        }
    }

    // `SculkShriekerBlockEntity.shriek`
    crate::game::redstone::sculk_shrieker_start_dim(g, dim, pos);
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let frame = out::frame(out::level_event(LEVEL_EVENT_SCULK_SHRIEK, pos, 0));
    g.send_chunk_viewers_dim(dim, cp, &frame);
    let ctx = EventContext::from_player(g, player_slot, None);
    emit_block_event(g, dim, GameEvent::Shriek, pos, ctx);
    persist_entry(g, dim, pos);
}

/// `WardenSpawnTracker.tryWarn`.
fn try_warn_warden(g: &mut Game, dim: DimensionId, pos: BlockPos, trigger_slot: usize) -> Option<i32> {
    let center = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
    // `hasNearbyWarden`: 48x48x48 AABB centered on shrieker.
    if let Some(warden_ty) = lut().warden_entity_type {
        let has_warden = g.entities.list.iter().any(|e| {
            !e.removed
                && e.dim == dim
                && e.ty == warden_ty
                && (e.pos[0] - center[0]).abs() <= WARDEN_CHECK_HALF_EXTENT
                && (e.pos[1] - center[1]).abs() <= WARDEN_CHECK_HALF_EXTENT
                && (e.pos[2] - center[2]).abs() <= WARDEN_CHECK_HALF_EXTENT
        });
        if has_warden {
            return None;
        }
    }

    // Nearby alive non-spectator players within 16 blocks + trigger player.
    let mut nearby: Vec<usize> = Vec::new();
    let r2 = WARDEN_PLAYER_SEARCH_RADIUS * WARDEN_PLAYER_SEARCH_RADIUS;
    for (slot, p_opt) in g.players.iter().enumerate() {
        let Some(p) = p_opt else { continue };
        if p.dim != dim || p.gamemode == 3 || p.health <= 0.0 {
            continue;
        }
        let dx = p.pos[0] - center[0];
        let dy = p.pos[1] - center[1];
        let dz = p.pos[2] - center[2];
        if dx * dx + dy * dy + dz * dz < r2 || slot == trigger_slot {
            nearby.push(slot);
        }
    }
    if nearby.is_empty() {
        return None;
    }
    if nearby.iter().any(|&s| g.players[s].as_ref().is_some_and(|p| p.warden_spawn_tracker.on_cooldown())) {
        return None;
    }
    let best_slot = nearby
        .iter()
        .copied()
        .max_by_key(|&s| g.players[s].as_ref().map_or(0, |p| p.warden_spawn_tracker.warning_level))?;
    let tracker = {
        let p = g.players[best_slot].as_mut()?;
        p.warden_spawn_tracker.increase_warning_level();
        p.warden_spawn_tracker
    };
    for &s in &nearby {
        if let Some(p) = g.players[s].as_mut() {
            p.warden_spawn_tracker = tracker;
        }
    }
    Some(tracker.warning_level)
}

/// `SculkShriekerBlockEntity.tryRespond`.
fn try_respond_shrieker(g: &mut Game, dim: DimensionId, pos: BlockPos, warning_level: i32) {
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let can_resp = if ListenerKind::from_state(st) == Some(ListenerKind::Shrieker) {
        shrieker_can_respond(g, dim, st)
    } else {
        // Removed while shrieking: `preRemoveSideEffects` already checked `SHRIEKING`; check difficulty & gamerule.
        cmd_world::difficulty(g) != 0 && g.rules.bool("spawn_wardens")
    };
    if !can_resp || warning_level <= 0 {
        return;
    }
    let summoned = warning_level >= WARDEN_MAX_WARNING_LEVEL && try_summon_warden(g, dim, pos);
    if !summoned {
        play_warden_reply_sound(g, dim, pos, warning_level);
    }
    apply_darkness_around(g, dim, [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5]);
}

fn play_warden_reply_sound(g: &mut Game, dim: DimensionId, pos: BlockPos, warning_level: i32) {
    let sound = match warning_level {
        1 => "minecraft:entity.warden.nearby_close",
        2 => "minecraft:entity.warden.nearby_closer",
        3 => "minecraft:entity.warden.nearby_closest",
        4 => "minecraft:entity.warden.listening_angry",
        _ => return,
    };
    let mut rng = super::Rng::new(g.blocks.seed ^ g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let ox = rng.range(-WARDEN_WARNING_SOUND_RADIUS, WARDEN_WARNING_SOUND_RADIUS);
    let oy = rng.range(-WARDEN_WARNING_SOUND_RADIUS, WARDEN_WARNING_SOUND_RADIUS);
    let oz = rng.range(-WARDEN_WARNING_SOUND_RADIUS, WARDEN_WARNING_SOUND_RADIUS);
    let at = [(pos.x + ox) as f64, (pos.y + oy) as f64, (pos.z + oz) as f64];
    crate::game::track::sound_near_dim(g, dim, sound, SOUND_CAT_HOSTILE, at, 5.0, 1.0, None);
}

/// `SculkShriekerBlockEntity.trySummonWarden` (`SpawnUtil.trySpawnMob` 20 attempts in +-5 XZ, +-6 Y).
fn try_summon_warden(g: &mut Game, dim: DimensionId, pos: BlockPos) -> bool {
    let Some(warden_ty) = lut().warden_entity_type else { return false };
    let blocks = &rine_data::get().blocks;
    let mut rng = super::Rng::new(g.blocks.seed ^ g.tick.wrapping_mul(0xBF58_476D_1CE4_E5B9));
    for _ in 0..WARDEN_SPAWN_ATTEMPTS {
        let x = pos.x + rng.range(-WARDEN_SPAWN_RANGE_XZ, WARDEN_SPAWN_RANGE_XZ);
        let z = pos.z + rng.range(-WARDEN_SPAWN_RANGE_XZ, WARDEN_SPAWN_RANGE_XZ);
        // Scan top-down within +-6 Y for a solid top with 3 blocks of clearance (Warden height 2.9).
        let mut spawn_y = None;
        for dy in (-WARDEN_SPAWN_RANGE_Y..=WARDEN_SPAWN_RANGE_Y).rev() {
            let y = pos.y + dy;
            if y <= dim.min_y() || y + 3 >= dim.max_y() {
                continue;
            }
            let below = g.dim_world(dim).get_block(x, y - 1, z);
            let s0 = g.dim_world(dim).get_block(x, y, z);
            let s1 = g.dim_world(dim).get_block(x, y + 1, z);
            let s2 = g.dim_world(dim).get_block(x, y + 2, z);
            let solid_below = blocks.has(below, rine_data::blocks::flag::SOLID) || blocks.has(below, rine_data::blocks::flag::FULL_CUBE);
            let clear = blocks.has(s0, rine_data::blocks::flag::NO_COLLISION)
                && blocks.has(s1, rine_data::blocks::flag::NO_COLLISION)
                && blocks.has(s2, rine_data::blocks::flag::NO_COLLISION);
            if solid_below && clear {
                spawn_y = Some(y);
                break;
            }
        }
        let Some(y) = spawn_y else { continue };
        let eid = g.alloc_eid();
        let mut kind = crate::game::entity_data::other_kind(warden_ty);
        if let crate::game::entity::Kind::Mob(m) = &mut kind {
            m.behavior.warden_start_emerging();
        }
        let wpos = [x as f64 + 0.5, y as f64, z as f64 + 0.5];
        let mut ent = crate::game::entity::Ent::new(eid, Uuid::new_v4(), warden_ty, kind, wpos, [0.0; 3]);
        ent.dim = dim;
        g.entities.spawn(ent);
        g.entities.world_events.register_vibration_listener(eid, dim, wpos, crate::game::entity::ai::behaviors::brain::VibrationListenerKind::Warden);
        crate::game::track::sound_near_dim(g, dim, "minecraft:entity.warden.emerge", SOUND_CAT_HOSTILE, wpos, 5.0, 1.0, None);
        g.ent_meta.insert(eid, Default::default());
        return true;
    }
    false
}

fn to_brain_event(ev: GameEvent) -> Option<crate::game::entity::ai::behaviors::brain::GameEvent> {
    use crate::game::entity::ai::behaviors::brain::GameEvent as B;
    use GameEvent as S;
    Some(match ev {
        S::Step => B::Step, S::Swim => B::Swim, S::Flap => B::Flap, S::ProjectileLand => B::ProjectileLand, S::HitGround => B::HitGround, S::Splash => B::Splash, S::Bounce => B::Bounce,
        S::ItemInteractFinish => B::ItemInteractFinish, S::ProjectileShoot => B::ProjectileShoot, S::InstrumentPlay => B::InstrumentPlay, S::EntityAction => B::EntityAction, S::ElytraGlide => B::ElytraGlide, S::Unequip => B::Unequip, S::EntityDismount => B::EntityDismount,
        S::Equip => B::Equip, S::EntityInteract => B::EntityInteract, S::Shear => B::Shear, S::EntityMount => B::EntityMount, S::EntityDamage => B::EntityDamage, S::Drink => B::Drink, S::Eat => B::Eat,
        S::ContainerClose => B::ContainerClose, S::BlockClose => B::BlockClose, S::BlockDeactivate => B::BlockDeactivate, S::BlockDetach => B::BlockDetach, S::ContainerOpen => B::ContainerOpen, S::BlockOpen => B::BlockOpen, S::BlockActivate => B::BlockActivate,
        S::BlockAttach => B::BlockAttach, S::PrimeFuse => B::PrimeFuse, S::NoteBlockPlay => B::NoteBlockPlay, S::BlockChange => B::BlockChange, S::BlockDestroy => B::BlockDestroy, S::FluidPickup => B::FluidPickup, S::BlockPlace => B::BlockPlace,
        S::FluidPlace => B::FluidPlace, S::EntityPlace => B::EntityPlace, S::LightningStrike => B::LightningStrike, S::Teleport => B::Teleport, S::EntityDie => B::EntityDie, S::Explode => B::Explode, S::SculkSensorTendrilsClicking => B::SculkSensorTendrilsClicking,
        S::Shriek => B::Shriek, S::Resonate1 => B::Resonate1, S::Resonate2 => B::Resonate2, S::Resonate3 => B::Resonate3, S::Resonate4 => B::Resonate4, S::Resonate5 => B::Resonate5, S::Resonate6 => B::Resonate6, S::Resonate7 => B::Resonate7,
        S::Resonate8 => B::Resonate8, S::Resonate9 => B::Resonate9, S::Resonate10 => B::Resonate10, S::Resonate11 => B::Resonate11, S::Resonate12 => B::Resonate12, S::Resonate13 => B::Resonate13, S::Resonate14 => B::Resonate14, S::Resonate15 => B::Resonate15,
        S::ItemInteractStart | S::JukeboxPlay | S::JukeboxStopPlay => return None,
    })
}

/// `Warden.applyDarknessAround` (`MobEffectUtil.addEffectToPlayersAround`).
fn apply_darkness_around(g: &mut Game, dim: DimensionId, center: [f64; 3]) {
    let r2 = WARDEN_DARKNESS_RADIUS * WARDEN_DARKNESS_RADIUS;
    let mut targets: Vec<i32> = Vec::new();
    for p in g.players.iter().flatten() {
        // `input.gameMode.isSurvival()` -> survival (0) or adventure (2).
        if p.dim != dim || !matches!(p.gamemode, 0 | 2) || p.health <= 0.0 {
            continue;
        }
        let dx = p.pos[0] - center[0];
        let dy = p.pos[1] - center[1];
        let dz = p.pos[2] - center[2];
        if dx * dx + dy * dy + dz * dz >= r2 {
            continue;
        }
        let existing = g
            .cs
            .effect
            .active_effects(p.eid)
            .iter()
            .find(|e| e.id == "minecraft:darkness");
        let should_apply = match existing {
            None => true,
            Some(e) => e.amp < 0 || (e.dur >= 0 && e.dur < WARDEN_DARKNESS_REFRESH_LIMIT),
        };
        if should_apply {
            targets.push(p.eid);
        }
    }
    for eid in targets {
        effect::add_effect(
            g,
            eid,
            Effect::new(
                "minecraft:darkness".to_string(),
                0,
                WARDEN_DARKNESS_DURATION,
                false,
                false,
                true,
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequency_and_redstone_distance_match_vanilla() {
        assert_eq!(GameEvent::Step.frequency(), 1);
        assert_eq!(GameEvent::HitGround.frequency(), 2);
        assert_eq!(GameEvent::ProjectileShoot.frequency(), 3);
        assert_eq!(GameEvent::EntityDamage.frequency(), 7);
        assert_eq!(GameEvent::Eat.frequency(), 8);
        assert_eq!(GameEvent::BlockOpen.frequency(), 10);
        assert_eq!(GameEvent::BlockDestroy.frequency(), 12);
        assert_eq!(GameEvent::BlockPlace.frequency(), 13);
        assert_eq!(GameEvent::Explode.frequency(), 15);
        assert_eq!(GameEvent::SculkSensorTendrilsClicking.frequency(), 0);
        assert_eq!(GameEvent::Shriek.frequency(), 0);
        assert_eq!(GameEvent::Shriek.notification_radius(), 32);
        assert_eq!(GameEvent::JukeboxPlay.notification_radius(), 10);
        assert_eq!(GameEvent::BlockPlace.notification_radius(), 16);

        // `VibrationSystem.getRedstoneStrengthForDistance`
        assert_eq!(redstone_strength_for_distance(0.0, 8), 15);
        assert_eq!(redstone_strength_for_distance(4.0, 8), 8);
        assert_eq!(redstone_strength_for_distance(8.0, 8), 1);
        assert_eq!(redstone_strength_for_distance(16.0, 16), 1);
        assert_eq!(redstone_strength_for_distance(8.0, 16), 8);
    }

    #[test]
    fn selector_prefers_closer_then_higher_frequency_same_tick() {
        let mut sel = VibrationSelector::default();
        let mk = |event, distance, x| VibrationInfo { event, distance, pos: [x, 0.0, 0.0], source_uuid: None, projectile_owner_uuid: None };
        sel.add_candidate(mk(GameEvent::Explode, 5.0, 5.0), 10);
        sel.add_candidate(mk(GameEvent::Step, 2.0, 2.0), 10);
        assert_eq!(sel.chosen_candidate(10), None);
        assert_eq!(sel.chosen_candidate(11).map(|v| v.event), Some(GameEvent::Step));
        sel.add_candidate(mk(GameEvent::BlockPlace, 2.0, 2.0), 10);
        assert_eq!(sel.chosen_candidate(11).map(|v| v.event), Some(GameEvent::BlockPlace));
        sel.add_candidate(mk(GameEvent::Explode, 0.5, 0.5), 11);
        assert_eq!(sel.chosen_candidate(12).map(|v| v.event), Some(GameEvent::BlockPlace));
    }

    #[test]
    fn wool_occlusion_raycast_matches_vanilla_six_nudge_rule() {
        let (origin, dest, diag) = ([0.5, 10.5, 0.5], [4.5, 10.5, 0.5], [2.5, 10.5, 2.5]);
        assert!(is_occluded_with(origin, dest, |p| p == BlockPos::new(2, 10, 0)));
        assert!(!is_occluded_with(origin, dest, |p| p == BlockPos::new(2, 11, 0)));
        assert!(!is_occluded_with(origin, diag, |p| p == BlockPos::new(1, 10, 0)));
        assert!(is_occluded_with(origin, diag, |p| p == BlockPos::new(1, 10, 0) || p == BlockPos::new(0, 10, 1) || p == BlockPos::new(1, 10, 1)));
    }

    #[test]
    fn warden_spawn_tracker_ticks_and_decays_vanilla() {
        let mut t = WardenSpawnTracker::default();
        t.increase_warning_level();
        assert_eq!((t.warning_level, t.cooldown_ticks), (1, 200));
        t.increase_warning_level();
        assert_eq!(t.warning_level, 1);
        for _ in 0..200 { t.tick(); }
        assert!(!t.on_cooldown());
        t.increase_warning_level();
        assert_eq!(t.warning_level, 2);
        for _ in 0..12001 { t.tick(); }
        assert_eq!(t.warning_level, 1);
    }

    fn st(s: &str) -> u16 { rine_data::get().blocks.parse_state(s).unwrap_or_else(|| panic!("state {s}")) }

    #[test]
    fn sculk_sensor_vibrations_redstone_comparator_and_cooldown() {
        let mut g = crate::game::redstone::game_tests::setup("sculk-sensor");
        let o = BlockPos::new(g.spawn[0] as i32, 200, g.spawn[2] as i32);
        let (sensor_pos, cmp_pos, wire_pos) = (o, o.offset(0, 0, -1), o.offset(0, 0, -2));
        for dz in -2..=0 { g.world.set_block(o.offset(0, -1, dz), st("stone")); }
        g.world.set_block(sensor_pos, st("sculk_sensor"));
        g.world.set_block(cmp_pos, st("comparator[facing=south]"));
        g.world.set_block(wire_pos, st("redstone_wire"));
        g.do_tick();
        emit_block_event(&mut g, DimensionId::Overworld, GameEvent::BlockPlace, sensor_pos.offset(4, 0, 0), EventContext::default());
        g.do_tick();
        assert_eq!(rs_data::get(g.world.get_block(sensor_pos.x, sensor_pos.y, sensor_pos.z), rs_data::P::SculkSensorPhase), rs_data::SCULK_PHASE_INACTIVE);
        for _ in 0..3 { g.do_tick(); }
        let s_st = g.world.get_block(sensor_pos.x, sensor_pos.y, sensor_pos.z);
        assert_eq!((rs_data::get(s_st, rs_data::P::SculkSensorPhase), rs_data::get(s_st, rs_data::P::Power)), (rs_data::SCULK_PHASE_ACTIVE, 8));
        assert_eq!(g.blocks.sculk.last_vibration_frequency(DimensionId::Overworld, sensor_pos), 13);
        for _ in 0..3 { g.do_tick(); }
        assert_eq!(rs_data::get(g.world.get_block(wire_pos.x, wire_pos.y, wire_pos.z), rs_data::P::Power), 13);
        for _ in 0..27 { g.do_tick(); }
        let s_cd = g.world.get_block(sensor_pos.x, sensor_pos.y, sensor_pos.z);
        assert_eq!((rs_data::get(s_cd, rs_data::P::SculkSensorPhase), rs_data::get(s_cd, rs_data::P::Power)), (rs_data::SCULK_PHASE_COOLDOWN, 0));
        for _ in 0..10 { g.do_tick(); }
        assert_eq!(rs_data::get(g.world.get_block(sensor_pos.x, sensor_pos.y, sensor_pos.z), rs_data::P::SculkSensorPhase), rs_data::SCULK_PHASE_INACTIVE);
    }

    #[test]
    fn sculk_sensor_wool_occlusion_and_calibrated_filter_and_amethyst_resonance() {
        let mut g = crate::game::redstone::game_tests::setup("sculk-cal-res");
        let o = BlockPos::new(g.spawn[0] as i32, 200, g.spawn[2] as i32);
        g.world.set_block(o, st("sculk_sensor"));
        g.world.set_block(o.offset(2, 0, 0), st("white_wool"));
        g.do_tick();
        emit_block_event(&mut g, DimensionId::Overworld, GameEvent::BlockPlace, o.offset(4, 0, 0), EventContext::default());
        for _ in 0..8 { g.do_tick(); }
        assert_eq!(rs_data::get(g.world.get_block(o.x, o.y, o.z), rs_data::P::SculkSensorPhase), rs_data::SCULK_PHASE_INACTIVE);

        let cal_pos = o.offset(0, 0, 12);
        g.world.set_block(cal_pos, st("calibrated_sculk_sensor[facing=north]"));
        g.world.set_block(cal_pos.offset(0, 0, 1), st("redstone_block"));
        g.do_tick();
        emit_block_event(&mut g, DimensionId::Overworld, GameEvent::BlockPlace, cal_pos.offset(3, 0, 0), EventContext::default());
        for _ in 0..6 { g.do_tick(); }
        assert_eq!(rs_data::get(g.world.get_block(cal_pos.x, cal_pos.y, cal_pos.z), rs_data::P::SculkSensorPhase), rs_data::SCULK_PHASE_INACTIVE);
        emit_block_event(&mut g, DimensionId::Overworld, GameEvent::Explode, cal_pos.offset(3, 0, 0), EventContext::default());
        for _ in 0..4 { g.do_tick(); }
        assert_eq!(rs_data::get(g.world.get_block(cal_pos.x, cal_pos.y, cal_pos.z), rs_data::P::SculkSensorPhase), rs_data::SCULK_PHASE_ACTIVE);
        for _ in 0..10 { g.do_tick(); }
        assert_eq!(rs_data::get(g.world.get_block(cal_pos.x, cal_pos.y, cal_pos.z), rs_data::P::SculkSensorPhase), rs_data::SCULK_PHASE_COOLDOWN);

        let (s1, ame, s2) = (o.offset(0, 10, 0), o.offset(1, 10, 0), o.offset(6, 10, 0));
        g.world.set_block(s1, st("sculk_sensor"));
        g.world.set_block(ame, st("amethyst_block"));
        g.world.set_block(s2, st("sculk_sensor"));
        g.do_tick();
        emit_block_event(&mut g, DimensionId::Overworld, GameEvent::BlockPlace, s1.offset(-5, 0, 0), EventContext::default());
        for _ in 0..12 { g.do_tick(); }
        assert_eq!(rs_data::get(g.world.get_block(s2.x, s2.y, s2.z), rs_data::P::SculkSensorPhase), rs_data::SCULK_PHASE_ACTIVE);
        assert_eq!(g.blocks.sculk.last_vibration_frequency(DimensionId::Overworld, s2), 13);
    }

    #[test]
    fn sculk_shrieker_shrieks_warns_darkness_and_summons_warden() {
        let mut g = crate::game::redstone::game_tests::setup("sculk-shrieker");
        let o = BlockPos::new(g.spawn[0] as i32, 200, g.spawn[2] as i32);
        for dx in -6..=6 { for dz in -6..=6 { g.world.set_block(o.offset(dx, -1, dz), st("stone")); } }
        g.world.set_block(o, st("sculk_shrieker[can_summon=true]"));
        g.do_tick();
        let slot = crate::game::redstone::game_tests::add_test_player(&mut g, "Tester", [o.x as f64 + 2.5, o.y as f64, o.z as f64 + 0.5]);
        let player_eid = { let p = g.player(slot).unwrap(); p.warden_spawn_tracker.warning_level = 3; p.eid };
        try_shriek(&mut g, DimensionId::Overworld, o, slot);
        assert!(rs_data::on(g.world.get_block(o.x, o.y, o.z), rs_data::P::Shrieking));
        assert_eq!(g.player(slot).unwrap().warden_spawn_tracker.warning_level, 4);
        assert_eq!(g.player(slot).unwrap().warden_spawn_tracker.cooldown_ticks, 200);
        for _ in 0..90 { g.do_tick(); }
        assert!(!rs_data::on(g.world.get_block(o.x, o.y, o.z), rs_data::P::Shrieking));
        let warden_ty = lut().warden_entity_type.expect("warden entity type");
        assert!(g.entities.list.iter().any(|e| !e.removed && e.ty == warden_ty));
        assert!(g.cs.effect.active_effects(player_eid).iter().any(|e| e.id == "minecraft:darkness"));
    }

    #[test]
    fn vibration_ring_hook_and_avoid_vibration_advancement() {
        static HOOK_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        fn count_hook(_g: &mut Game, _v: &RecentVibration) { HOOK_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
        let mut g = crate::game::redstone::game_tests::setup("sculk-hook-avoid");
        let o = BlockPos::new(g.spawn[0] as i32, 200, g.spawn[2] as i32);
        let before = HOOK_COUNT.load(std::sync::atomic::Ordering::Relaxed);
        g.blocks.sculk.register_vibration_hook(count_hook);
        // Hook + ring fire even when no sculk sensors exist in dimension (for Warden/Allay AI).
        emit_game_event(&mut g, DimensionId::Overworld, GameEvent::Step, [o.x as f64, o.y as f64, o.z as f64], EventContext::default());
        assert_eq!(HOOK_COUNT.load(std::sync::atomic::Ordering::Relaxed), before + 1);
        let mut seen = 0usize;
        g.blocks.sculk.for_each_vibration_since(DimensionId::Overworld, 0, |v| { if v.event == GameEvent::Step { seen += 1; } });
        assert_eq!(seen, 1);

        // Sneaking player near a sculk sensor triggers `minecraft:adventure/avoid_vibration` without activating sensor.
        g.world.set_block(o, st("sculk_sensor"));
        g.do_tick();
        let slot = crate::game::redstone::game_tests::add_test_player(&mut g, "Sneaker", [o.x as f64 + 2.5, o.y as f64, o.z as f64 + 0.5]);
        { let p = g.player(slot).unwrap(); p.sneaking = true; }
        let ctx = EventContext::from_player(&g, slot, None);
        emit_game_event(&mut g, DimensionId::Overworld, GameEvent::Step, [o.x as f64 + 2.5, o.y as f64, o.z as f64 + 0.5], ctx);
        for _ in 0..4 { g.do_tick(); }
        assert_eq!(rs_data::get(g.world.get_block(o.x, o.y, o.z), rs_data::P::SculkSensorPhase), rs_data::SCULK_PHASE_INACTIVE);
        let adv_idx = crate::advancements::registry().by_id("minecraft:adventure/avoid_vibration").unwrap();
        assert!(g.player(slot).unwrap().advancements.is_done(adv_idx));
    }
}
