//! Vanilla 26.3 vehicles: all 22 Boats/Rafts + all 7 Minecarts + O(N) spatial stacked-minecart physics.
//!
//! References:
//! - `net.minecraft.world.entity.vehicle.minecart.AbstractMinecart.push` / `pushOtherMinecart`
//! - `net.minecraft.world.entity.vehicle.minecart.OldMinecartBehavior.moveAlongTrack`
//! - `net.minecraft.world.entity.vehicle.minecart.MinecartHopper` / `MinecartTNT` / `MinecartFurnace`
//! - `net.minecraft.world.entity.vehicle.boat.AbstractBoat.floatBoat` / `getGroundFriction`

use super::block_friction;
use super::fluid::sample_entity_fluids;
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoatState {
    pub has_chest: bool,
    pub damage: f32,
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
        }
    }
}

/// Identifies boat/raft or minecart kind from vanilla entity type name.
pub fn classify_vehicle(name: &str) -> Option<VehicleClass> {
    if name.ends_with("_chest_boat") || name == "bamboo_chest_raft" {
        return Some(VehicleClass::Boat(BoatState { has_chest: true, damage: 0.0 }));
    }
    if name.ends_with("_boat") || name == "bamboo_raft" {
        return Some(VehicleClass::Boat(BoatState { has_chest: false, damage: 0.0 }));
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
    pub hopper_suck: bool,
    pub eject_passengers: bool,
}

/// Advances one tick of a vanilla `AbstractMinecart` (`OldMinecartBehavior` + TNT/Furnace/Hopper).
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

    // TNT minecart fuse countdown
    if mc.kind == MinecartKind::Tnt && mc.fuse >= 0 {
        mc.fuse -= 1;
        if mc.fuse == 0 {
            out.explode = Some(*pos);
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

    let prev_x = pos[0];
    let prev_z = pos[2];

    if rc.kind != 0 {
        mc.on_rails = true;
        let power_track = rc.kind == RAIL_POWERED && rc.powered;
        let halt_track = rc.kind == RAIL_POWERED && !rc.powered;

        // Activator rail actions
        if rc.kind == RAIL_ACTIVATOR {
            match mc.kind {
                MinecartKind::Tnt if rc.powered && mc.fuse < 0 => mc.fuse = 80,
                MinecartKind::Hopper => mc.enabled = !rc.powered,
                MinecartKind::Rideable if rc.powered && has_passenger => out.eject_passengers = true,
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
        let max_spd = if fluid.in_water() { 0.2 } else { 0.4 };
        let mut step_v = [
            (scale * vel[0]).clamp(-max_spd, max_spd),
            0.0,
            (scale * vel[2]).clamp(-max_spd, max_spd),
        ];
        let _ = crate::game::entity::move_box_cached(cache, pos, &mut step_v, rot[0], 0.98, 0.7, on_ground, 0.0);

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
        let _ = crate::game::entity::move_box_cached(cache, pos, vel, rot[0], 0.98, 0.7, on_ground, 0.0);
        if !*on_ground {
            vel[0] *= 0.95;
            vel[1] *= 0.95;
            vel[2] *= 0.95;
        }
    }

    // Furnace minecart coal push
    if mc.kind == MinecartKind::Furnace && mc.fuel > 0 {
        mc.fuel -= 1;
        let p = (mc.x_push * mc.x_push + mc.z_push * mc.z_push).sqrt();
        if p > 1e-4 {
            vel[0] += mc.x_push / p * 0.06;
            vel[2] += mc.z_push / p * 0.06;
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

/// Vanilla `AbstractBoat.tick` + `floatBoat` + `getGroundFriction` (preserving ice-boat super-speed!).
pub fn step_boat(
    cache: &mut ChunkBlockCache<'_>,
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    rot: &mut [f32; 2],
    on_ground: &mut bool,
    no_gravity: bool,
) {
    let fluid = sample_entity_fluids(cache, *pos, 1.375, 0.5625, 0.5625, true);
    let grav = if no_gravity { 0.0 } else { 0.04 };

    if fluid.in_water() {
        let target_y = pos[1] + fluid.water_height;
        let buoyancy = ((target_y - pos[1]) / 0.5625).clamp(0.0, 1.5);
        vel[1] += (buoyancy * 0.06153846 - grav).clamp(-0.04, 0.12);
        fluid.apply_currents(vel, false);
        fluid.apply_bubble_column(vel, None);
        vel[0] *= 0.9;
        vel[1] *= 0.85;
        vel[2] *= 0.9;
    } else if *on_ground {
        let below = cache.get_block(pos[0].floor() as i32, (pos[1] - 0.1).floor() as i32, pos[2].floor() as i32);
        let fr = block_friction(rine_data::get().blocks.state(below).block) as f64;
        // On blue ice (0.989) / packed ice (0.98), boats glide at full vanilla super-speed!
        vel[0] *= fr;
        vel[1] = (vel[1] - grav) * 0.98;
        vel[2] *= fr;
    } else {
        vel[0] *= 0.9;
        vel[1] -= grav;
        vel[2] *= 0.9;
    }

    let _ = crate::game::entity::move_box_cached(cache, pos, vel, rot[0], 1.375, 0.5625, on_ground, 0.0);
    for v in vel.iter_mut() {
        if v.abs() < 1e-4 {
            *v = 0.0;
        }
    }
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
        for _ in 0..40 {
            step_boat(&mut cache_ice, &mut pos_ice, &mut vel_ice, &mut rot, &mut og, false);
        }

        let w_stone = make_flat_world("stone");
        let mut cache_stone = ChunkBlockCache::new(&w_stone);
        let mut pos_stone = [1.0, 64.0, 0.5];
        let mut vel_stone = [0.6, 0.0, 0.0];
        let mut og2 = true;
        for _ in 0..40 {
            step_boat(&mut cache_stone, &mut pos_stone, &mut vel_stone, &mut rot, &mut og2, false);
        }
        assert!(pos_ice[0] > pos_stone[0] * 5.0, "blue ice boat {pos_ice:?} must far outglide stone {pos_stone:?}");
    }
}
