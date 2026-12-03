//! Vanilla 26.3 vehicles: all 22 Boats/Rafts + all 7 Minecarts + O(N) spatial stacked-minecart physics.
//!
//! References:
//! - `net.minecraft.world.entity.vehicle.minecart.AbstractMinecart.push` / `pushOtherMinecart`
//! - `net.minecraft.world.entity.vehicle.minecart.OldMinecartBehavior.moveAlongTrack`
//! - `net.minecraft.world.entity.vehicle.minecart.MinecartHopper` / `MinecartTNT` / `MinecartFurnace`
//! - `net.minecraft.world.entity.vehicle.boat.AbstractBoat.floatBoat` / `getGroundFriction`

use super::block_friction;
use super::fluid::{apply_bubble_column_effects, sample_entity_fluids, BubbleMode};
use super::path_type::{BlockLookup, ChunkBlockCache};
use ahash::AHashMap;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MinecartKind {
    Rideable,
    Chest,
    Furnace,
    Hopper,
    Tnt,
    Spawner,
    CommandBlock,
}

/// Vanilla `AbstractBoat.Status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoatStatus {
    InWater,
    UnderWater,
    UnderFlowingWater,
    OnLand,
    InAir,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoatState {
    pub has_chest: bool,
    pub damage: f32,
    /// Vanilla `AbstractBoat.DATA_ID_BUBBLE_TIME` (0..=60).
    pub bubble_time: i32,
    /// Vanilla `AbstractBoat.isAboveBubbleColumn`.
    pub above_bubble_column: bool,
    /// Vanilla `AbstractBoat.bubbleColumnDirectionIsDown`.
    pub bubble_drag_down: bool,
    /// Vanilla `AbstractBoat.status`.
    pub status: BoatStatus,
    /// Vanilla `DATA_ID_PADDLE_LEFT` (index 11) & `DATA_ID_PADDLE_RIGHT` (index 12).
    pub paddle_left: bool,
    pub paddle_right: bool,
    /// Vanilla `AbstractBoat.outOfControlTicks`: ejects passengers after 60 ticks underwater.
    pub out_of_control_ticks: u16,
    /// Vanilla `VehicleEntity` hurt animation timer (index 8) & wobble direction (index 9).
    pub hurt_time: i32,
    pub hurt_dir: i32,
}

impl BoatState {
    pub const fn new(has_chest: bool) -> Self {
        Self {
            has_chest,
            damage: 0.0,
            bubble_time: 0,
            above_bubble_column: false,
            bubble_drag_down: false,
            status: BoatStatus::InAir,
            paddle_left: false,
            paddle_right: false,
            out_of_control_ticks: 0,
            hurt_time: 0,
            hurt_dir: 1,
        }
    }

    /// Updates boat paddle states from `ServerboundPaddleBoatPacket`, returning `true` if changed.
    #[inline]
    pub fn set_paddles(&mut self, left: bool, right: bool) -> bool {
        let changed = self.paddle_left != left || self.paddle_right != right;
        self.paddle_left = left;
        self.paddle_right = right;
        changed
    }

    /// Encodes `DATA_ID_PADDLE_LEFT` (11) and `DATA_ID_PADDLE_RIGHT` (12).
    pub fn paddle_meta_frame(&self, eid: i32) -> bytes::Bytes {
        crate::out::frame(
            crate::out::Meta::new(eid)
                .boolean(11, self.paddle_left)
                .boolean(12, self.paddle_right)
                .finish(),
        )
    }

    /// Vanilla `VehicleEntity.hurtServer`: accumulates damage and returns `(destroyed, meta_frame)`.
    pub fn apply_hurt(&mut self, eid: i32, amount: f32, creative: bool) -> (bool, bytes::Bytes) {
        self.hurt_dir = -self.hurt_dir;
        self.hurt_time = 10;
        self.damage += amount * 10.0;
        let destroyed = creative || self.damage > 40.0;
        let frame = crate::out::frame(
            crate::out::Meta::new(eid)
                .varint(8, self.hurt_time)
                .varint(9, self.hurt_dir)
                .float(10, self.damage)
                .finish(),
        );
        (destroyed, frame)
    }

    /// Vanilla `AbstractBoat.checkFallDamage`: boats always reset fall distance (no fall damage).
    #[inline]
    pub fn reset_fall_distance(&self, fall_distance: &mut f32) {
        *fall_distance = 0.0;
    }
}

/// Output of one boat tick (`AbstractBoat.tickBubbleColumn`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BoatTickOut {
    /// Updated `DATA_ID_BUBBLE_TIME` (synched data index 13) when changed.
    pub bubble_time_changed: Option<i32>,
    /// `EntityEvent.BOAT_SINK` (71) or `EntityEvent.BOAT_LAUNCH` (72).
    pub entity_event: Option<i8>,
    /// True when a `drag=true` bubble column or 60t underwater sinks the boat and ejects passengers.
    pub eject_passengers: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct MinecartState {
    pub kind: MinecartKind,
    pub on_rails: bool,
    pub flipped: bool,
    pub enabled: bool,
    pub fuse: i32,
    pub fuel: i32,
    pub x_push: f64,
    pub z_push: f64,
    #[allow(dead_code)]
    pub damage: f32,
    /// Vanilla `MinecartTNT.explosionPowerBase` (default 4.0) & `explosionSpeedFactor` (default 1.0).
    pub explosion_power_base: f32,
    pub explosion_speed_factor: f32,
    /// Tracked fall distance for `MinecartTNT.causeFallDamage` (`>= 3.0` detonates).
    pub fall_distance: f64,
    /// Vanilla `AbstractMinecart.DATA_ID_CUSTOM_DISPLAY_BLOCK` (index 11) & `DATA_ID_DISPLAY_OFFSET` (index 12).
    pub custom_display_block: Option<u16>,
    pub display_offset: i32,
    /// Feature-flag toggle for `NewMinecartBehavior` (`minecart_improvements`).
    pub new_behavior: bool,
    /// `max_minecart_speed` gamerule in blocks/second (default 8.0, used when `new_behavior` is enabled).
    pub max_speed_bps: f64,
    /// Tracks last broadcast `MinecartFurnace.DATA_ID_FUEL` (index 13).
    pub has_fuel_sent: bool,
    /// Countdown ticks until next `MinecartSpawner` spawn attempt.
    pub spawner_delay: i16,
}

impl MinecartState {
    pub fn new(kind: MinecartKind) -> Self {
        Self {
            kind,
            on_rails: false,
            flipped: false,
            enabled: true,
            fuse: -1,
            fuel: 0,
            x_push: 0.0,
            z_push: 0.0,
            damage: 0.0,
            explosion_power_base: 4.0,
            explosion_speed_factor: 1.0,
            fall_distance: 0.0,
            custom_display_block: None,
            display_offset: 6,
            new_behavior: false,
            max_speed_bps: 8.0,
            has_fuel_sent: false,
            spawner_delay: 20,
        }
    }

    /// Vanilla `MinecartFurnace.addFuel`: coal/charcoal adds 3600 ticks up to 32000 and sets push vector.
    pub fn add_coal_fuel(&mut self, cart_pos: [f64; 3], player_pos: [f64; 3], item_id: u32) -> bool {
        if self.kind != MinecartKind::Furnace || self.fuel + 3600 > 32_000 {
            return false;
        }
        static FUEL_IDS: OnceLock<(u32, u32)> = OnceLock::new();
        let (coal, charcoal) = *FUEL_IDS.get_or_init(|| {
            let items = &rine_data::get().items;
            (
                items.by_name("coal").map_or(0, |i| i.id),
                items.by_name("charcoal").map_or(0, |i| i.id),
            )
        });
        if item_id == 0 || (item_id != coal && item_id != charcoal) {
            return false;
        }
        self.fuel += 3600;
        self.x_push = cart_pos[0] - player_pos[0];
        self.z_push = cart_pos[2] - player_pos[2];
        true
    }

    /// Vanilla `MinecartTNT.explode` radius formula: `base + speed_factor * rng * 1.5 * min(sqrt(speed_sqr), 5.0)`.
    #[inline]
    pub fn tnt_explosion_radius(&self, speed_sqr: f64, rng_unit: f64) -> f32 {
        let speed = speed_sqr.max(0.0).sqrt().min(5.0);
        (self.explosion_power_base as f64 + self.explosion_speed_factor as f64 * rng_unit.clamp(0.0, 1.0) * 1.5 * speed) as f32
    }

    /// Encodes `AbstractMinecart` custom display block/offset (11, 12) and `MinecartFurnace.DATA_ID_FUEL` (13).
    pub fn display_meta_frame(&self, eid: i32) -> bytes::Bytes {
        let mut m = crate::out::Meta::new(eid);
        if let Some(st) = self.custom_display_block {
            m = m.typed_varint(11, 15, st as i32);
        }
        if self.display_offset != 6 {
            m = m.varint(12, self.display_offset);
        }
        if self.kind == MinecartKind::Furnace {
            m = m.boolean(13, self.fuel > 0);
        }
        crate::out::frame(m.finish())
    }

    /// Saves Vanilla 26.3 minecart NBT (`Fuel`, `PushX`, `PushZ`, `fuse`, `explosion_power`, `explosion_speed_factor`, `DisplayOffset`).
    pub fn save_nbt(&self, out: &mut Vec<(String, rine_protocol::nbt::Tag)>) {
        use rine_protocol::nbt::Tag;
        if self.display_offset != 6 {
            out.push(("DisplayOffset".into(), Tag::Int(self.display_offset)));
        }
        match self.kind {
            MinecartKind::Furnace => {
                out.push(("PushX".into(), Tag::Double(self.x_push)));
                out.push(("PushZ".into(), Tag::Double(self.z_push)));
                out.push(("Fuel".into(), Tag::Short(self.fuel.clamp(0, i16::MAX as i32) as i16)));
            }
            MinecartKind::Tnt => {
                out.push(("fuse".into(), Tag::Int(self.fuse)));
                out.push(("explosion_power".into(), Tag::Float(self.explosion_power_base)));
                out.push(("explosion_speed_factor".into(), Tag::Float(self.explosion_speed_factor)));
            }
            MinecartKind::Hopper => {
                out.push(("Enabled".into(), Tag::Byte(i8::from(self.enabled))));
            }
            _ => {}
        }
    }

    /// Loads Vanilla 26.3 minecart NBT fields.
    pub fn load_nbt(&mut self, root: &rine_protocol::nbt::Tag) {
        use rine_protocol::nbt::Tag;
        if let Some(off) = root.get("DisplayOffset").and_then(Tag::as_int) {
            self.display_offset = off;
        }
        match self.kind {
            MinecartKind::Furnace => {
                if let Some(px) = root.get("PushX").and_then(Tag::as_double) {
                    self.x_push = px;
                }
                if let Some(pz) = root.get("PushZ").and_then(Tag::as_double) {
                    self.z_push = pz;
                }
                if let Some(f) = root.get("Fuel").and_then(Tag::as_int) {
                    self.fuel = f.clamp(0, 32_000);
                }
            }
            MinecartKind::Tnt => {
                if let Some(f) = root.get("fuse").and_then(Tag::as_int) {
                    self.fuse = f;
                }
                if let Some(ep) = root.get("explosion_power").and_then(Tag::as_double) {
                    self.explosion_power_base = (ep as f32).clamp(0.0, 128.0);
                }
                if let Some(sf) = root.get("explosion_speed_factor").and_then(Tag::as_double) {
                    self.explosion_speed_factor = (sf as f32).clamp(0.0, 128.0);
                }
            }
            MinecartKind::Hopper => {
                if let Some(en) = root.get("Enabled").and_then(Tag::as_int) {
                    self.enabled = en != 0;
                }
            }
            _ => {}
        }
    }
}

/// Identifies boat/raft or minecart kind from vanilla entity type name.
pub fn classify_vehicle(name: &str) -> Option<VehicleClass> {
    if name.ends_with("_chest_boat") || name == "bamboo_chest_raft" {
        return Some(VehicleClass::Boat(BoatState::new(true)));
    }
    if name.ends_with("_boat") || name == "bamboo_raft" {
        return Some(VehicleClass::Boat(BoatState::new(false)));
    }
    match name {
        "minecart" => Some(VehicleClass::Minecart(MinecartState::new(MinecartKind::Rideable))),
        "chest_minecart" => Some(VehicleClass::Minecart(MinecartState::new(MinecartKind::Chest))),
        "furnace_minecart" => Some(VehicleClass::Minecart(MinecartState::new(MinecartKind::Furnace))),
        "hopper_minecart" => Some(VehicleClass::Minecart(MinecartState::new(MinecartKind::Hopper))),
        "tnt_minecart" => Some(VehicleClass::Minecart(MinecartState::new(MinecartKind::Tnt))),
        "spawner_minecart" => Some(VehicleClass::Minecart(MinecartState::new(MinecartKind::Spawner))),
        "command_block_minecart" => Some(VehicleClass::Minecart(MinecartState::new(MinecartKind::CommandBlock))),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug)]
pub enum VehicleClass {
    Boat(BoatState),
    Minecart(MinecartState),
}

// Rail shape encoding matching vanilla `RailShape`:
// 0=NS, 1=EW, 2=AscE, 3=AscW, 4=AscN, 5=AscS, 6=SE, 7=SW, 8=NW, 9=NE
const RAIL_NORMAL: u8 = 1;
const RAIL_POWERED: u8 = 2;
const RAIL_DETECTOR: u8 = 3;
const RAIL_ACTIVATOR: u8 = 4;

#[derive(Clone, Copy, Default)]
struct RailCell {
    kind: u8,
    shape: u8,
    powered: bool,
}

struct RailTable {
    entries: Vec<RailCell>,
}

fn rail_table() -> &'static RailTable {
    static T: OnceLock<RailTable> = OnceLock::new();
    T.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let mut entries = Vec::with_capacity(b.states.len());
        for s in 0..b.states.len() {
            let st = s as u16;
            let info = b.block_of(st);
            let name = info.name.strip_prefix("minecraft:").unwrap_or(&info.name);
            let kind = match name {
                "rail" => RAIL_NORMAL,
                "powered_rail" => RAIL_POWERED,
                "detector_rail" => RAIL_DETECTOR,
                "activator_rail" => RAIL_ACTIVATOR,
                _ => 0,
            };
            if kind == 0 {
                entries.push(RailCell::default());
                continue;
            }
            let shape = match b.get_prop(st, "shape").unwrap_or("north_south") {
                "north_south" => 0,
                "east_west" => 1,
                "ascending_east" => 2,
                "ascending_west" => 3,
                "ascending_north" => 4,
                "ascending_south" => 5,
                "south_east" => 6,
                "south_west" => 7,
                "north_west" => 8,
                "north_east" => 9,
                _ => 0,
            };
            let powered = b.get_prop(st, "powered") == Some("true");
            entries.push(RailCell { kind, shape, powered });
        }
        RailTable { entries }
    })
}

/// Vanilla `AbstractMinecart.EXITS` table for each `RailShape`.
#[inline]
const fn rail_exits(shape: u8) -> ([i32; 3], [i32; 3]) {
    match shape {
        0 => ([0, 0, -1], [0, 0, 1]),   // NORTH_SOUTH
        1 => ([-1, 0, 0], [1, 0, 0]),   // EAST_WEST
        2 => ([-1, -1, 0], [1, 0, 0]),  // ASCENDING_EAST
        3 => ([-1, 0, 0], [1, -1, 0]),  // ASCENDING_WEST
        4 => ([0, 0, -1], [0, -1, 1]),  // ASCENDING_NORTH
        5 => ([0, -1, -1], [0, 0, 1]),  // ASCENDING_SOUTH
        6 => ([0, 0, 1], [1, 0, 0]),    // SOUTH_EAST
        7 => ([0, 0, 1], [-1, 0, 0]),   // SOUTH_WEST
        8 => ([0, 0, -1], [-1, 0, 0]),  // NORTH_WEST
        9 => ([0, 0, -1], [1, 0, 0]),   // NORTH_EAST
        _ => ([0, 0, -1], [0, 0, 1]),
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct VehicleStepOut {
    pub explode: Option<[f64; 3]>,
    pub explode_radius: f32,
    pub hopper_suck: bool,
    pub eject_passengers: bool,
    pub bubble_surface_pos: Option<[i32; 3]>,
    /// Block coordinates of a `detector_rail` currently occupied by this minecart.
    pub detector_rail_pos: Option<[i32; 3]>,
    /// True when a `command_block_minecart` passes over a powered `activator_rail`.
    pub command_block_activated: bool,
    /// Updated `MinecartFurnace.DATA_ID_FUEL` (index 13) when changed.
    pub fuel_changed: Option<bool>,
    /// True when a `MinecartSpawner` delay reaches 0.
    pub spawner_spawn: bool,
}

/// Advances one tick of a vanilla `AbstractMinecart` (`OldMinecartBehavior` + TNT/Furnace/Hopper/Spawner).
#[allow(clippy::too_many_arguments)]
pub fn step_minecart(
    cache: &mut ChunkBlockCache<'_>,
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    rot: &mut [f32; 2],
    on_ground: &mut bool,
    no_gravity: bool,
    has_passenger: bool,
    mc: &mut MinecartState,
) -> VehicleStepOut {
    let mut out = VehicleStepOut::default();

    // Spawner minecart delay countdown
    if mc.kind == MinecartKind::Spawner {
        mc.spawner_delay -= 1;
        if mc.spawner_delay <= 0 {
            mc.spawner_delay = 200;
            out.spawner_spawn = true;
        }
    }

    // TNT minecart fuse countdown
    if mc.kind == MinecartKind::Tnt && mc.fuse >= 0 {
        mc.fuse -= 1;
        if mc.fuse == 0 {
            let spd_sq = vel[0] * vel[0] + vel[2] * vel[2];
            out.explode = Some(*pos);
            out.explode_radius = mc.tnt_explosion_radius(spd_sq, 0.5);
            return out;
        }
    }

    let fluid = sample_entity_fluids(cache, *pos, 0.98, 0.7, 0.35, false);
    if !no_gravity {
        vel[1] -= if fluid.in_water() { 0.005 } else { 0.04 };
    }

    let rt = rail_table();
    let bx = pos[0].floor() as i32;
    let mut by = pos[1].floor() as i32;
    let bz = pos[2].floor() as i32;
    let mut rc = rt.entries.get(cache.get_block(bx, by, bz) as usize).copied().unwrap_or_default();
    if rc.kind == 0 {
        let below = rt.entries.get(cache.get_block(bx, by - 1, bz) as usize).copied().unwrap_or_default();
        if below.kind != 0 {
            by -= 1;
            rc = below;
        }
    }

    let prev_pos = *pos;
    let prev_x = pos[0];
    let prev_z = pos[2];
    let pre_hspd_sq = vel[0] * vel[0] + vel[2] * vel[2];
    let h_collided;

    if rc.kind != 0 {
        mc.on_rails = true;
        if rc.kind == RAIL_DETECTOR {
            out.detector_rail_pos = Some([bx, by, bz]);
        }
        let power_track = rc.kind == RAIL_POWERED && rc.powered;
        let halt_track = rc.kind == RAIL_POWERED && !rc.powered;

        // Activator rail actions
        if rc.kind == RAIL_ACTIVATOR {
            match mc.kind {
                MinecartKind::Tnt if rc.powered && mc.fuse < 0 => mc.fuse = 80,
                MinecartKind::Hopper => mc.enabled = !rc.powered,
                MinecartKind::Rideable if rc.powered && has_passenger => out.eject_passengers = true,
                MinecartKind::CommandBlock if rc.powered => out.command_block_activated = true,
                _ => {}
            }
        }

        let mut slide = 0.0078125_f64;
        if fluid.in_water() {
            slide *= 0.2;
        }
        let mut y = by as f64;
        match rc.shape {
            2 => {
                vel[0] -= slide;
                y += 1.0;
            }
            3 => {
                vel[0] += slide;
                y += 1.0;
            }
            4 => {
                vel[2] += slide;
                y += 1.0;
            }
            5 => {
                vel[2] -= slide;
                y += 1.0;
            }
            _ => {}
        }

        let (e0, e1) = rail_exits(rc.shape);
        let mut xd = (e1[0] - e0[0]) as f64;
        let mut zd = (e1[2] - e0[2]) as f64;
        let len = (xd * xd + zd * zd).sqrt().max(1e-6);
        if vel[0] * xd + vel[2] * zd < 0.0 {
            xd = -xd;
            zd = -zd;
        }
        let pow = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt().min(2.0);
        vel[0] = pow * xd / len;
        vel[2] = pow * zd / len;

        if halt_track {
            let spd = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
            if spd < 0.03 {
                *vel = [0.0; 3];
            } else {
                vel[0] *= 0.5;
                vel[1] = 0.0;
                vel[2] *= 0.5;
            }
        }

        let x0 = bx as f64 + 0.5 + e0[0] as f64 * 0.5;
        let z0 = bz as f64 + 0.5 + e0[2] as f64 * 0.5;
        let x1 = bx as f64 + 0.5 + e1[0] as f64 * 0.5;
        let z1 = bz as f64 + 0.5 + e1[2] as f64 * 0.5;
        let ddx = x1 - x0;
        let ddz = z1 - z0;
        let prog = if ddx == 0.0 {
            pos[2] - bz as f64
        } else if ddz == 0.0 {
            pos[0] - bx as f64
        } else {
            ((pos[0] - x0) * ddx + (pos[2] - z0) * ddz) * 2.0
        };
        pos[0] = x0 + ddx * prog;
        pos[1] = y;
        pos[2] = z0 + ddz * prog;

        let scale = if has_passenger { 0.75 } else { 1.0 };
        let base_max = if mc.new_behavior { (mc.max_speed_bps / 20.0).clamp(0.05, 50.0) } else { 0.4 };
        let max_spd = if fluid.in_water() { base_max * 0.5 } else { base_max };
        let mut step_v = [
            (scale * vel[0]).clamp(-max_spd, max_spd),
            0.0,
            (scale * vel[2]).clamp(-max_spd, max_spd),
        ];
        let (_, hc) = crate::game::entity::move_box_cached(cache, pos, &mut step_v, rot[0], 0.98, 0.7, on_ground, 0.0);
        h_collided = hc;

        let cur_bx = pos[0].floor() as i32;
        let cur_bz = pos[2].floor() as i32;
        if e0[1] != 0 && cur_bx - bx == e0[0] && cur_bz - bz == e0[2] {
            pos[1] += e0[1] as f64;
        } else if e1[1] != 0 && cur_bx - bx == e1[0] && cur_bz - bz == e1[2] {
            pos[1] += e1[1] as f64;
        }

        // Natural slowdown (`AbstractMinecart.applyNaturalSlowdown`)
        let slow = if has_passenger { 0.997 } else { 0.96 };
        vel[0] *= slow;
        vel[1] *= 0.0;
        vel[2] *= slow;
        if fluid.in_water() {
            vel[0] *= 0.95;
            vel[2] *= 0.95;
        }

        if cur_bx != bx || cur_bz != bz {
            let hspd = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
            vel[0] = hspd * (cur_bx - bx) as f64;
            vel[2] = hspd * (cur_bz - bz) as f64;
        }

        if power_track {
            let spd = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
            if spd > 0.01 {
                vel[0] += vel[0] / spd * 0.06;
                vel[2] += vel[2] / spd * 0.06;
            } else if rc.shape == 1 {
                if cache.get_block(bx - 1, by, bz) != 0 {
                    vel[0] = 0.02;
                } else if cache.get_block(bx + 1, by, bz) != 0 {
                    vel[0] = -0.02;
                }
            } else if rc.shape == 0 {
                if cache.get_block(bx, by, bz - 1) != 0 {
                    vel[2] = 0.02;
                } else if cache.get_block(bx, by, bz + 1) != 0 {
                    vel[2] = -0.02;
                }
            }
        }
    } else {
        // Vanilla `AbstractMinecart.comeOffTrack`
        mc.on_rails = false;
        let max_spd = if fluid.in_water() { 0.2 } else { 0.4 };
        vel[0] = vel[0].clamp(-max_spd, max_spd);
        vel[2] = vel[2].clamp(-max_spd, max_spd);
        if *on_ground {
            vel[0] *= 0.5;
            vel[1] *= 0.5;
            vel[2] *= 0.5;
        }
        let (_, hc) = crate::game::entity::move_box_cached(cache, pos, vel, rot[0], 0.98, 0.7, on_ground, 0.0);
        h_collided = hc;
        if !*on_ground {
            vel[0] *= 0.95;
            vel[1] *= 0.95;
            vel[2] *= 0.95;
        }
    }

    // Vanilla `MinecartTNT`: fall distance >= 3.0 or horizontal collision at speed^2 >= 0.01 explodes immediately
    if !*on_ground && !mc.on_rails && vel[1] < 0.0 {
        mc.fall_distance += -vel[1];
    } else if *on_ground || mc.on_rails {
        if mc.kind == MinecartKind::Tnt && mc.fall_distance >= 3.0 && out.explode.is_none() {
            let p = mc.fall_distance / 10.0;
            out.explode = Some(*pos);
            out.explode_radius = mc.tnt_explosion_radius(p * p, 0.5);
        }
        mc.fall_distance = 0.0;
    }
    if mc.kind == MinecartKind::Tnt && h_collided && pre_hspd_sq >= 0.01 && out.explode.is_none() {
        out.explode = Some(*pos);
        out.explode_radius = mc.tnt_explosion_radius(pre_hspd_sq, 0.5);
    }

    // Vanilla `AbstractMinecart.tick` -> `applyEffectsFromBlocks` (`AbstractMinecart.java:456`).
    let bres = apply_bubble_column_effects(cache, prev_pos, *pos, 0.98, 0.7, BubbleMode::Standard, vel, None);
    out.bubble_surface_pos = bres.above_pos;

    // Furnace minecart coal push & `DATA_ID_FUEL` transition
    if mc.kind == MinecartKind::Furnace {
        if mc.fuel > 0 {
            mc.fuel -= 1;
            let p = (mc.x_push * mc.x_push + mc.z_push * mc.z_push).sqrt();
            if p > 1e-4 {
                vel[0] += mc.x_push / p * 0.06;
                vel[2] += mc.z_push / p * 0.06;
            }
        } else {
            mc.x_push = 0.0;
            mc.z_push = 0.0;
        }
        let has_fuel = mc.fuel > 0;
        if has_fuel != mc.has_fuel_sent {
            mc.has_fuel_sent = has_fuel;
            out.fuel_changed = Some(has_fuel);
        }
    }

    // Hopper minecart pulls items through full blocks (`MinecartHopper.tick`)
    if mc.kind == MinecartKind::Hopper && mc.enabled {
        out.hopper_suck = true;
    }

    // Vanilla yaw update (`OldMinecartBehavior.tick`)
    let x_diff = prev_x - pos[0];
    let z_diff = prev_z - pos[2];
    if x_diff * x_diff + z_diff * z_diff > 0.001 {
        let mut new_yaw = (z_diff.atan2(x_diff).to_degrees()) as f32;
        if mc.flipped {
            new_yaw += 180.0;
        }
        let mut diff = (new_yaw - rot[0]) % 360.0;
        if diff >= 180.0 {
            diff -= 360.0;
        }
        if diff < -180.0 {
            diff += 360.0;
        }
        if !(-170.0..170.0).contains(&diff) {
            new_yaw += 180.0;
            mc.flipped = !mc.flipped;
        }
        rot[0] = new_yaw;
    }
    rot[1] = 0.0;

    out
}

/// Vanilla `AbstractBoat.tick` + `floatBoat` + `tickBubbleColumn` + `getGroundFriction`.
pub fn step_boat(
    cache: &mut ChunkBlockCache<'_>,
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    rot: &mut [f32; 2],
    on_ground: &mut bool,
    no_gravity: bool,
    boat: &mut BoatState,
) -> BoatTickOut {
    let mut out = BoatTickOut::default();
    let prev_pos = *pos;
    let fluid = sample_entity_fluids(cache, *pos, 1.375, 0.5625, 0.5625, true);
    let grav = if no_gravity { 0.0 } else { 0.04 };

    if fluid.in_water() {
        if fluid.water_height >= 0.5625 {
            boat.status = BoatStatus::UnderWater;
            // Vanilla `AbstractBoat.floatBoat` (`Status.UNDER_WATER`): gentle sink without strong
            // surface buoyancy so downward magma bubble columns pull submerged boats under.
            vel[1] = (vel[1] - 0.007) * 0.75;
            fluid.apply_currents(vel, false);
            vel[0] *= 0.45;
            vel[2] *= 0.45;
        } else {
            boat.status = BoatStatus::InWater;
            let target_y = pos[1] + fluid.water_height;
            let buoyancy = ((target_y - pos[1]) / 0.5625).clamp(0.0, 1.5);
            vel[1] += (buoyancy * 0.06153846 - grav).clamp(-0.04, 0.12);
            fluid.apply_currents(vel, false);
            vel[0] *= 0.9;
            vel[1] *= 0.85;
            vel[2] *= 0.9;
        }
    } else if *on_ground {
        boat.status = BoatStatus::OnLand;
        let below = cache.get_block(pos[0].floor() as i32, (pos[1] - 0.1).floor() as i32, pos[2].floor() as i32);
        let fr = block_friction(rine_data::get().blocks.state(below).block) as f64;
        // On blue ice (0.989) / packed ice (0.98), boats glide at full vanilla super-speed!
        vel[0] *= fr;
        vel[1] = (vel[1] - grav) * 0.98;
        vel[2] *= fr;
    } else {
        boat.status = BoatStatus::InAir;
        vel[0] *= 0.9;
        vel[1] -= grav;
        vel[2] *= 0.9;
    }

    // Vanilla `AbstractBoat.tick`: 60 ticks underwater ejects passengers.
    if matches!(boat.status, BoatStatus::UnderWater | BoatStatus::UnderFlowingWater) {
        boat.out_of_control_ticks = boat.out_of_control_ticks.saturating_add(1);
        if boat.out_of_control_ticks >= 60 {
            out.eject_passengers = true;
        }
    } else {
        boat.out_of_control_ticks = 0;
    }
    if boat.hurt_time > 0 {
        boat.hurt_time -= 1;
    }
    if boat.damage > 0.0 {
        boat.damage = (boat.damage - 1.0).max(0.0);
    }

    let _ = crate::game::entity::move_box_cached(cache, pos, vel, rot[0], 1.375, 0.5625, on_ground, 0.0);
    for v in vel.iter_mut() {
        if v.abs() < 1e-4 {
            *v = 0.0;
        }
    }

    // Vanilla `AbstractBoat.tick` -> `applyEffectsFromBlocks` + `tickBubbleColumn` (`AbstractBoat.java:291-293`).
    let bres = apply_bubble_column_effects(cache, prev_pos, *pos, 1.375, 0.5625, BubbleMode::Boat, vel, None);
    let prev_bubble_time = boat.bubble_time;
    if bres.above_pos.is_some() {
        boat.above_bubble_column = true;
        boat.bubble_drag_down = bres.above_drag_down;
        if boat.bubble_time == 0 {
            boat.bubble_time = 60;
        }
    }
    if !boat.above_bubble_column {
        boat.bubble_time = 0;
    }
    if boat.bubble_time > 0 {
        boat.bubble_time -= 1;
        let diff = 60 - boat.bubble_time - 1;
        if diff > 0 && boat.bubble_time == 0 {
            boat.bubble_time = 0;
            if boat.bubble_drag_down {
                out.eject_passengers = true;
                out.entity_event = Some(71); // EntityEvent.BOAT_SINK
                vel[1] -= 0.7;
            } else {
                out.entity_event = Some(72); // EntityEvent.BOAT_LAUNCH
                vel[1] = 0.6;
            }
        }
        boat.above_bubble_column = false;
    }
    if boat.bubble_time != prev_bubble_time {
        out.bubble_time_changed = Some(boat.bubble_time);
    }
    out
}

/// Snapshot of a minecart for O(N) spatial stacked-minecart collision physics.
#[derive(Clone, Copy)]
pub struct CartSnap {
    pub ent_idx: usize,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub yaw: f32,
    pub is_furnace: bool,
}

/// Runs EXACT vanilla `AbstractMinecart.push` + `pushOtherMinecart` over an O(1) spatial hash
/// grid, preserving the legendary stacked-minecart infinite propulsion quirk in O(N) time!
pub fn run_minecart_collisions(carts: &mut [CartSnap], grid: &mut AHashMap<(i32, i32), Vec<usize>>) {
    if carts.len() < 2 {
        return;
    }
    for v in grid.values_mut() {
        v.clear();
    }
    for (i, c) in carts.iter().enumerate() {
        let cx = (c.pos[0].floor() as i32) >> 1;
        let cz = (c.pos[2].floor() as i32) >> 1;
        grid.entry((cx, cz)).or_default().push(i);
    }

    let n = carts.len();
    for i in 0..n {
        let cx = (carts[i].pos[0].floor() as i32) >> 1;
        let cz = (carts[i].pos[2].floor() as i32) >> 1;
        for dx in -1..=1 {
            for dz in -1..=1 {
                let Some(bucket) = grid.get(&(cx + dx, cz + dz)) else { continue };
                for &j in bucket {
                    if j == i {
                        continue;
                    }
                    let a = carts[i];
                    let b = carts[j];
                    // Vanilla `getBoundingBox().inflate(0.2, 0.0, 0.2)` intersection
                    if (a.pos[0] - b.pos[0]).abs() >= 1.38
                        || (a.pos[2] - b.pos[2]).abs() >= 1.38
                        || (a.pos[1] - b.pos[1]).abs() >= 0.7
                    {
                        continue;
                    }
                    let mut xa = b.pos[0] - a.pos[0];
                    let mut za = b.pos[2] - a.pos[2];
                    let mut dd = xa * xa + za * za;
                    if dd < 1.0e-4 {
                        continue;
                    }
                    dd = dd.sqrt();
                    xa /= dd;
                    za /= dd;
                    let pow = (1.0 / dd).min(1.0);
                    xa *= pow * 0.1 * 0.5;
                    za *= pow * 0.1 * 0.5;

                    // Vanilla `pushOtherMinecart`
                    let xo = b.pos[0] - a.pos[0];
                    let zo = b.pos[2] - a.pos[2];
                    let dlen = (xo * xo + zo * zo).sqrt().max(1e-6);
                    let dir_x = xo / dlen;
                    let dir_z = zo / dlen;
                    let rad = (a.yaw as f64).to_radians();
                    let dot = (dir_x * rad.cos() + dir_z * rad.sin()).abs();
                    if dot < 0.8 {
                        continue;
                    }
                    let av = carts[i].vel;
                    let bv = carts[j].vel;
                    if b.is_furnace && !a.is_furnace {
                        carts[i].vel[0] = av[0] * 0.2 + bv[0] - xa;
                        carts[i].vel[2] = av[2] * 0.2 + bv[2] - za;
                        carts[j].vel[0] = bv[0] * 0.95;
                        carts[j].vel[2] = bv[2] * 0.95;
                    } else if !b.is_furnace && a.is_furnace {
                        carts[j].vel[0] = bv[0] * 0.2 + av[0] + xa;
                        carts[j].vel[2] = bv[2] * 0.2 + av[2] + za;
                        carts[i].vel[0] = av[0] * 0.95;
                        carts[i].vel[2] = av[2] * 0.95;
                    } else {
                        let xdd = (bv[0] + av[0]) * 0.5;
                        let zdd = (bv[2] + av[2]) * 0.5;
                        carts[i].vel[0] = av[0] * 0.2 + xdd - xa;
                        carts[i].vel[2] = av[2] * 0.2 + zdd - za;
                        carts[j].vel[0] = bv[0] * 0.2 + xdd + xa;
                        carts[j].vel[2] = bv[2] * 0.2 + zdd + za;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::world::{ChunkSlot, World};
    use rine_world::{Chunk, ChunkPos};

    fn make_flat_world(floor_block: &str) -> World {
        let mut w = World::new(0, &std::env::temp_dir().to_string_lossy(), false);
        let st = rine_data::get().blocks.default_state(floor_block);
        for cx in -1..=4 {
            for cz in -1..=1 {
                let cp = ChunkPos::new(cx, cz);
                let mut c = Chunk::new(cp);
                for x in 0..16 {
                    for z in 0..16 {
                        c.set_raw(x, 63, z, st);
                    }
                }
                c.finish_bulk();
                w.chunks.insert(cp, ChunkSlot {
                    chunk: Box::new(c),
                    frame: None,
                    forget_frame: None,
                    viewers: Vec::new(),
                    idle_since: 0,
                    uid: 1,
                });
            }
        }
        w
    }

    #[test]
    fn stacked_minecarts_sustain_vanilla_infinite_propulsion() {
        rine_data::init();
        let w = make_flat_world("stone");
        let mut cache = ChunkBlockCache::new(&w);
        let mut carts: Vec<(MinecartState, [f64; 3], [f64; 3], [f32; 2], bool)> = (0..4)
            .map(|i| {
                (
                    MinecartState::new(MinecartKind::Rideable),
                    [2.0 + (i as f64) * 0.08, 64.0, 0.5],
                    [0.25, 0.0, 0.0],
                    [0.0, 0.0],
                    true,
                )
            })
            .collect();
        let mut grid = AHashMap::new();
        for _ in 0..80 {
            let mut snaps: Vec<CartSnap> = carts
                .iter()
                .enumerate()
                .map(|(i, (mc, p, v, r, _))| CartSnap {
                    ent_idx: i,
                    pos: *p,
                    vel: *v,
                    yaw: r[0],
                    is_furnace: mc.kind == MinecartKind::Furnace,
                })
                .collect();
            run_minecart_collisions(&mut snaps, &mut grid);
            for (i, s) in snaps.iter().enumerate() {
                carts[i].2 = s.vel;
            }
            for (mc, p, v, r, og) in &mut carts {
                step_minecart(&mut cache, p, v, r, og, false, false, mc);
            }
        }
        let max_x = carts.iter().map(|c| c.1[0]).fold(0.0_f64, f64::max);
        assert!(max_x > 6.0, "stacked minecarts must self-propel off rails like vanilla, reached x={max_x}");
    }

    #[test]
    fn boat_glides_on_blue_ice_much_faster_than_stone() {
        rine_data::init();
        let w_ice = make_flat_world("blue_ice");
        let mut cache_ice = ChunkBlockCache::new(&w_ice);
        let mut pos_ice = [1.0, 64.0, 0.5];
        let mut vel_ice = [0.6, 0.0, 0.0];
        let mut rot = [0.0; 2];
        let mut og = true;
        let mut boat_ice = BoatState::new(false);
        for _ in 0..40 {
            step_boat(&mut cache_ice, &mut pos_ice, &mut vel_ice, &mut rot, &mut og, false, &mut boat_ice);
        }

        let w_stone = make_flat_world("stone");
        let mut cache_stone = ChunkBlockCache::new(&w_stone);
        let mut pos_stone = [1.0, 64.0, 0.5];
        let mut vel_stone = [0.6, 0.0, 0.0];
        let mut og2 = true;
        let mut boat_stone = BoatState::new(false);
        for _ in 0..40 {
            step_boat(&mut cache_stone, &mut pos_stone, &mut vel_stone, &mut rot, &mut og2, false, &mut boat_stone);
        }
        assert!(pos_ice[0] > pos_stone[0] * 5.0, "blue ice boat {pos_ice:?} must far outglide stone {pos_stone:?}");
    }

    #[test]
    fn boat_surface_floating_and_submerged_bubble_columns() {
        rine_data::init();
        let d = rine_data::get();
        let bubble = d.blocks.default_state("minecraft:bubble_column");
        let drag_down = d.blocks.with_prop(bubble, "drag", "true").unwrap();
        let push_up = d.blocks.with_prop(bubble, "drag", "false").unwrap();

        let mut w = make_flat_world("stone");
        // Single-block surface bubble columns at y=64 (fluid_height = 8/9 = 0.8889)
        w.set_block(rine_protocol::BlockPos::new(2, 64, 2), drag_down);
        w.set_block(rine_protocol::BlockPos::new(6, 64, 2), push_up);
        // 4-block-tall submerged downward column at (10, 64..=67, 2)
        for y in 64..=67 {
            w.set_block(rine_protocol::BlockPos::new(10, y, 2), drag_down);
        }
        let mut cache = ChunkBlockCache::new(&w);

        // 1. Floating boat at y=64.92 (> 64.8889 fluid_height) over drag=true -> 60 ticks -> BOAT_SINK (71)
        let mut pos_d = [2.5, 64.92, 2.5];
        let mut vel_d = [0.0; 3];
        let mut rot = [0.0; 2];
        let mut og = false;
        let mut boat_d = BoatState::new(false);
        let mut sink_ev = None;
        let mut ejected = false;
        for _ in 0..65 {
            let out = step_boat(&mut cache, &mut pos_d, &mut vel_d, &mut rot, &mut og, false, &mut boat_d);
            if out.entity_event.is_some() {
                sink_ev = out.entity_event;
                ejected = out.eject_passengers;
                break;
            }
        }
        assert_eq!(sink_ev, Some(71), "floating boat at y=64.92 over drag=true must trigger BOAT_SINK (71)");
        assert!(ejected, "BOAT_SINK must eject passengers");
        assert!(vel_d[1] < -0.5, "BOAT_SINK must apply -0.7 downward impulse, got {}", vel_d[1]);

        // 2. Floating boat at y=64.92 over drag=false -> 60 ticks -> BOAT_LAUNCH (72)
        let mut pos_u = [6.5, 64.92, 2.5];
        let mut vel_u = [0.0; 3];
        let mut og_u = false;
        let mut boat_u = BoatState::new(false);
        let mut launch_ev = None;
        for _ in 0..65 {
            let out = step_boat(&mut cache, &mut pos_u, &mut vel_u, &mut rot, &mut og_u, false, &mut boat_u);
            if out.entity_event.is_some() {
                launch_ev = out.entity_event;
                break;
            }
        }
        assert_eq!(launch_ev, Some(72), "floating boat at y=64.92 over drag=false must trigger BOAT_LAUNCH (72)");
        assert!(vel_u[1] > 0.5, "BOAT_LAUNCH must set vel[1] = 0.6, got {}", vel_u[1]);

        // 3. Submerged boat inside 4-block drag=true column must sink (not float up)
        let mut pos_s = [10.5, 65.5, 2.5];
        let mut vel_s = [0.0; 3];
        let mut og_s = false;
        let mut boat_s = BoatState::new(false);
        for _ in 0..20 {
            step_boat(&mut cache, &mut pos_s, &mut vel_s, &mut rot, &mut og_s, false, &mut boat_s);
        }
        assert!(pos_s[1] < 64.8, "submerged boat in drag=true column must sink, stayed at y={}", pos_s[1]);
    }

    #[test]
    fn boat_bubble_column_shakes_then_sinks_and_launches() {
        rine_data::init();
        let d = rine_data::get();
        let bubble = d.blocks.default_state("minecraft:bubble_column");
        let drag_down = d.blocks.with_prop(bubble, "drag", "true").unwrap();
        let push_up = d.blocks.with_prop(bubble, "drag", "false").unwrap();

        let make_col_world = |col_state: u16| {
            let mut w = World::new(0, &std::env::temp_dir().to_string_lossy(), false);
            let cp = ChunkPos::new(0, 0);
            let mut c = Chunk::new(cp);
            for x in 0..16 {
                for z in 0..16 {
                    for y in 60..=63 {
                        c.set_raw(x, y, z, col_state);
                    }
                }
            }
            c.finish_bulk();
            w.chunks.insert(cp, ChunkSlot {
                chunk: Box::new(c),
                frame: None,
                forget_frame: None,
                viewers: Vec::new(),
                idle_since: 0,
                uid: 1,
            });
            w
        };

        // Drag-down (whirlpool) bubble column: 60 ticks shaking -> BOAT_SINK (71), eject, vel.y -= 0.7.
        let w_down = make_col_world(drag_down);
        let mut cache_down = ChunkBlockCache::new(&w_down);
        let mut pos = [8.5, 63.5, 8.5];
        let mut vel = [0.0; 3];
        let mut rot = [0.0; 2];
        let mut og = false;
        let mut boat = BoatState::new(false);
        let mut sink_out = BoatTickOut::default();
        for t in 0..60 {
            pos[1] = 63.5; // keep at surface above open bubble column
            sink_out = step_boat(&mut cache_down, &mut pos, &mut vel, &mut rot, &mut og, false, &mut boat);
            if t < 59 {
                assert_eq!(sink_out.entity_event, None);
                assert!(!sink_out.eject_passengers);
            }
        }
        assert_eq!(sink_out.entity_event, Some(71));
        assert!(sink_out.eject_passengers);
        assert!(vel[1] <= -0.5, "whirlpool sink must pull boat down strongly, got vy={}", vel[1]);

        // Push-up (soul sand) bubble column: 60 ticks shaking -> BOAT_LAUNCH (72), no eject, vel.y = 0.6.
        let w_up = make_col_world(push_up);
        let mut cache_up = ChunkBlockCache::new(&w_up);
        let mut pos2 = [8.5, 63.5, 8.5];
        let mut vel2 = [0.0; 3];
        let mut boat2 = BoatState::new(false);
        let mut launch_out = BoatTickOut::default();
        for t in 0..60 {
            pos2[1] = 63.5;
            launch_out = step_boat(&mut cache_up, &mut pos2, &mut vel2, &mut rot, &mut og, false, &mut boat2);
            if t < 59 {
                assert_eq!(launch_out.entity_event, None);
            }
        }
        assert_eq!(launch_out.entity_event, Some(72));
        assert!(!launch_out.eject_passengers);
        assert!((vel2[1] - 0.6).abs() < 1e-6, "soul sand launch must set vy=0.6, got {}", vel2[1]);
    }

    #[test]
    fn detector_rail_activator_tnt_fall_furnace_fuel_and_boat_paddles() {
        rine_data::init();
        let d = rine_data::get();
        let mut w = make_flat_world("stone");
        let det = d.blocks.default_state("minecraft:detector_rail");
        let act_on = d.blocks.with_prop(d.blocks.default_state("minecraft:activator_rail"), "powered", "true").unwrap();
        let stone = d.blocks.default_state("minecraft:stone");
        w.set_block(rine_protocol::BlockPos::new(2, 64, 2), det);
        w.set_block(rine_protocol::BlockPos::new(4, 64, 2), act_on);
        w.set_block(rine_protocol::BlockPos::new(10, 64, 2), stone);
        let mut cache = ChunkBlockCache::new(&w);

        // 1. Detector rail emits block pos
        let mut mc = MinecartState::new(MinecartKind::Rideable);
        let mut pos = [2.5, 64.0, 2.5];
        let mut vel = [0.0; 3];
        let mut rot = [0.0; 2];
        let mut og = true;
        let out = step_minecart(&mut cache, &mut pos, &mut vel, &mut rot, &mut og, false, false, &mut mc);
        assert_eq!(out.detector_rail_pos, Some([2, 64, 2]));

        // 2. CommandBlock minecart on powered activator rail
        let mut cmd_mc = MinecartState::new(MinecartKind::CommandBlock);
        let mut cpos = [4.5, 64.0, 2.5];
        let mut cvel = [0.0; 3];
        let cout = step_minecart(&mut cache, &mut cpos, &mut cvel, &mut rot, &mut og, false, false, &mut cmd_mc);
        assert!(cout.command_block_activated);

        // 3. TNT minecart explodes after falling >= 3.0 blocks
        let mut tnt_mc = MinecartState::new(MinecartKind::Tnt);
        let mut tpos = [6.5, 69.0, 2.5];
        let mut tvel = [0.0; 3];
        let mut tog = false;
        let mut exploded = false;
        for _ in 0..40 {
            let tout = step_minecart(&mut cache, &mut tpos, &mut tvel, &mut rot, &mut tog, false, false, &mut tnt_mc);
            if tout.explode.is_some() {
                assert!(tout.explode_radius >= 4.0);
                exploded = true;
                break;
            }
        }
        assert!(exploded, "TNT minecart falling >= 3 blocks must explode");

        // 4. Furnace minecart coal feeding + NBT roundtrip
        let coal = d.items.by_name("coal").unwrap().id;
        let mut fmc = MinecartState::new(MinecartKind::Furnace);
        assert!(fmc.add_coal_fuel([8.5, 64.0, 2.5], [7.5, 64.0, 2.5], coal));
        assert_eq!(fmc.fuel, 3600);
        assert!(fmc.x_push > 0.5);
        let mut nbt = Vec::new();
        fmc.save_nbt(&mut nbt);
        let mut fmc2 = MinecartState::new(MinecartKind::Furnace);
        fmc2.load_nbt(&rine_protocol::nbt::Tag::Compound(nbt));
        assert_eq!(fmc2.fuel, 3600);
        assert!((fmc2.x_push - fmc.x_push).abs() < 1e-9);

        // 5. Boat paddles, hurt destruction, fall distance reset
        let mut boat = BoatState::new(false);
        assert!(boat.set_paddles(true, false));
        assert!(!boat.set_paddles(true, false));
        assert!(!boat.paddle_meta_frame(1).is_empty());
        let mut fd = 12.5f32;
        boat.reset_fall_distance(&mut fd);
        assert_eq!(fd, 0.0);
        let (dead, _) = boat.apply_hurt(1, 5.0, false);
        assert!(dead);
    }
}
