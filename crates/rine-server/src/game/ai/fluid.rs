//! Precomputed zero-allocation vanilla 26.3 fluid flow, bubble column, and block-hazard physics.
//!
//! References:
//! - `net.minecraft.world.entity.EntityFluidInteraction`
//! - `net.minecraft.world.level.material.FlowingFluid.getFlow`
//! - `net.minecraft.world.level.block.BubbleColumnBlock.entityInside`
//! - `net.minecraft.world.entity.Entity.handleOnInsideBubbleColumn` / `handleOnAboveBubbleColumn`
//! - `CactusBlock`, `MagmaBlock`, `CampfireBlock`, `SweetBerryBushBlock`, `WitherRoseBlock`,
//!   `PowderSnowBlock`, `SoulSandBlock`, `HoneyBlock`.

use super::path_type::{table as path_table, BlockLookup, PT_NO_COLLISION};
use rine_data::blocks::flag;
use std::sync::OnceLock;

const FL_AMOUNT_MASK: u8 = 0x0F; // 0 = empty, 1..=8 (source = 8, falling = 8)
const FL_WATER: u8 = 1 << 4;
const FL_LAVA: u8 = 1 << 5;
const FL_FALLING: u8 = 1 << 6;
const FL_BLOCKS_FLOW: u8 = 1 << 7;

pub const HZ_BUBBLE_UP: u16 = 1 << 0;
pub const HZ_BUBBLE_DOWN: u16 = 1 << 1;
pub const HZ_CACTUS: u16 = 1 << 2;
pub const HZ_BERRY_SLOW: u16 = 1 << 3;
pub const HZ_BERRY_DMG: u16 = 1 << 4;
pub const HZ_WITHER_ROSE: u16 = 1 << 5;
pub const HZ_MAGMA: u16 = 1 << 6;
pub const HZ_CAMPFIRE: u16 = 1 << 7;
pub const HZ_SOUL_CAMPFIRE: u16 = 1 << 8;
pub const HZ_FIRE: u16 = 1 << 9;
pub const HZ_SOUL_FIRE: u16 = 1 << 10;
pub const HZ_POWDER_SNOW: u16 = 1 << 11;
pub const HZ_SOUL_SAND: u16 = 1 << 12;
pub const HZ_HONEY: u16 = 1 << 13;
pub const HZ_ICE: u16 = 1 << 14;
pub const HZ_STURDY_FACE: u16 = 1 << 15;

pub struct FluidPhysTable {
    fluid: Vec<u8>,
    hazard: Vec<u16>,
}

impl FluidPhysTable {
    #[inline]
    pub fn fluid(&self, st: u16) -> u8 {
        self.fluid.get(st as usize).copied().unwrap_or(0)
    }

    #[inline]
    pub fn hazard(&self, st: u16) -> u16 {
        self.hazard.get(st as usize).copied().unwrap_or(0)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn is_water(&self, st: u16) -> bool {
        (self.fluid(st) & FL_WATER) != 0
    }

    #[allow(dead_code)]
    #[inline]
    pub fn is_lava(&self, st: u16) -> bool {
        (self.fluid(st) & FL_LAVA) != 0
    }
}

pub fn fluid_table() -> &'static FluidPhysTable {
    static T: OnceLock<FluidPhysTable> = OnceLock::new();
    T.get_or_init(build_fluid_table)
}

fn build_fluid_table() -> FluidPhysTable {
    let b = &rine_data::get().blocks;
    let n = b.states.len();
    let mut fluid = Vec::with_capacity(n);
    let mut hazard = Vec::with_capacity(n);

    for s in 0..n {
        let st = s as u16;
        let si = b.state(st);
        let info = b.block_of(st);
        let name = info.name.strip_prefix("minecraft:").unwrap_or(&info.name);

        let mut fl = 0u8;
        let mut hz = 0u16;

        let is_solid_full = si.shape == 1 && !b.is_air(st);
        if is_solid_full {
            fl |= FL_BLOCKS_FLOW;
            hz |= HZ_STURDY_FACE;
        } else if b.has(st, flag::SOLID) && !b.has(st, flag::NO_COLLISION) {
            fl |= FL_BLOCKS_FLOW;
        }

        if name == "water" {
            let lvl = b.get_prop(st, "level").and_then(|v| v.parse::<u8>().ok()).unwrap_or(0);
            let (amt, falling) = if lvl == 0 {
                (8u8, false)
            } else if lvl < 8 {
                (8 - lvl, false)
            } else {
                (8u8, true)
            };
            fl = (fl & FL_BLOCKS_FLOW) | FL_WATER | amt | if falling { FL_FALLING } else { 0 };
        } else if name == "lava" {
            let lvl = b.get_prop(st, "level").and_then(|v| v.parse::<u8>().ok()).unwrap_or(0);
            let (amt, falling) = if lvl == 0 {
                (8u8, false)
            } else if lvl < 8 {
                (8 - lvl, false)
            } else {
                (8u8, true)
            };
            fl = (fl & FL_BLOCKS_FLOW) | FL_LAVA | amt | if falling { FL_FALLING } else { 0 };
        } else if name == "bubble_column" {
            fl = (fl & FL_BLOCKS_FLOW) | FL_WATER | 8;
            if b.get_prop(st, "drag") == Some("false") {
                hz |= HZ_BUBBLE_UP;
            } else {
                hz |= HZ_BUBBLE_DOWN;
            }
        } else if matches!(name, "kelp" | "kelp_plant" | "seagrass" | "tall_seagrass")
            || b.get_prop(st, "waterlogged") == Some("true")
        {
            fl = (fl & FL_BLOCKS_FLOW) | FL_WATER | 8;
        }

        match name {
            "cactus" => hz |= HZ_CACTUS,
            "sweet_berry_bush" => {
                hz |= HZ_BERRY_SLOW;
                if b.get_prop(st, "age") != Some("0") {
                    hz |= HZ_BERRY_DMG;
                }
            }
            "wither_rose" => hz |= HZ_WITHER_ROSE,
            "magma_block" => hz |= HZ_MAGMA,
            "campfire" => {
                if b.get_prop(st, "lit") == Some("true") {
                    hz |= HZ_CAMPFIRE;
                }
            }
            "soul_campfire" => {
                if b.get_prop(st, "lit") == Some("true") {
                    hz |= HZ_SOUL_CAMPFIRE;
                }
            }
            "fire" => hz |= HZ_FIRE,
            "soul_fire" => hz |= HZ_SOUL_FIRE,
            "powder_snow" => hz |= HZ_POWDER_SNOW,
            "soul_sand" => hz |= HZ_SOUL_SAND,
            "honey_block" => hz |= HZ_HONEY,
            "ice" | "packed_ice" | "blue_ice" | "frosted_ice" => hz |= HZ_ICE,
            _ => {}
        }

        fluid.push(fl);
        hazard.push(hz);
    }

    FluidPhysTable { fluid, hazard }
}

#[inline]
fn own_height(fl: u8) -> f32 {
    (fl & FL_AMOUNT_MASK) as f32 / 9.0
}

#[inline]
fn same_fluid(fl: u8, tag: u8) -> bool {
    (fl & tag) != 0
}

#[inline]
fn fluid_height<L: BlockLookup>(lookup: &mut L, ft: &FluidPhysTable, x: i32, y: i32, z: i32, fl: u8, tag: u8) -> f64 {
    let above = ft.fluid(lookup.get_block(x, y + 1, z));
    if same_fluid(above, tag) {
        1.0
    } else {
        own_height(fl) as f64
    }
}

/// Vanilla `FlowingFluid.getFlow` — exact horizontal gradient + falling wall drag, zero alloc.
fn get_flow<L: BlockLookup>(lookup: &mut L, ft: &FluidPhysTable, x: i32, y: i32, z: i32, fl: u8, tag: u8) -> [f64; 3] {
    let my_h = own_height(fl);
    let mut flow_x = 0.0_f64;
    let mut flow_z = 0.0_f64;

    const DIRS: [(i32, i32); 4] = [(0, -1), (0, 1), (-1, 0), (1, 0)];
    for (dx, dz) in DIRS {
        let nx = x + dx;
        let nz = z + dz;
        let nst = lookup.get_block(nx, y, nz);
        let nfl = ft.fluid(nst);
        let n_empty = (nfl & (FL_WATER | FL_LAVA)) == 0;
        if n_empty || same_fluid(nfl, tag) {
            let mut nh = if n_empty { 0.0 } else { own_height(nfl) };
            let mut dist = 0.0_f32;
            if nh == 0.0 {
                if (nfl & FL_BLOCKS_FLOW) == 0 {
                    let bfl = ft.fluid(lookup.get_block(nx, y - 1, nz));
                    if same_fluid(bfl, tag) {
                        nh = own_height(bfl);
                        if nh > 0.0 {
                            dist = my_h - (nh - 0.8888889_f32);
                        }
                    }
                }
            } else if nh > 0.0 {
                dist = my_h - nh;
            }
            if dist != 0.0 {
                flow_x += (dx as f64) * (dist as f64);
                flow_z += (dz as f64) * (dist as f64);
            }
        }
    }

    let mut fy = 0.0_f64;
    if (fl & FL_FALLING) != 0 {
        for (dx, dz) in DIRS {
            let nx = x + dx;
            let nz = z + dz;
            let is_solid = |st: u16| -> bool {
                let sfl = ft.fluid(st);
                let shz = ft.hazard(st);
                !same_fluid(sfl, tag) && (shz & HZ_ICE) == 0 && (shz & HZ_STURDY_FACE) != 0
            };
            if is_solid(lookup.get_block(nx, y, nz)) || is_solid(lookup.get_block(nx, y + 1, nz)) {
                let len = (flow_x * flow_x + flow_z * flow_z).sqrt();
                if len >= 1.0e-4 {
                    flow_x /= len;
                    flow_z /= len;
                } else {
                    flow_x = 0.0;
                    flow_z = 0.0;
                }
                fy = -6.0;
                break;
            }
        }
    }

    let len = (flow_x * flow_x + fy * fy + flow_z * flow_z).sqrt();
    if len < 1.0e-4 {
        [0.0, 0.0, 0.0]
    } else {
        [flow_x / len, fy / len, flow_z / len]
    }
}

#[derive(Copy, Clone, Debug, Default)]
pub struct FluidSample {
    pub water_height: f64,
    pub lava_height: f64,
    pub eye_in_water: bool,
    pub eye_in_lava: bool,
    pub water_push: [f64; 3],
    pub lava_push: [f64; 3],
    pub bubble_up: bool,
    pub bubble_down: bool,
    pub bubble_above_open: bool,
}

impl FluidSample {
    #[inline]
    pub fn in_water(&self) -> bool {
        self.water_height > 0.0
    }

    #[inline]
    pub fn in_lava(&self) -> bool {
        self.lava_height > 0.0
    }

    /// Applies vanilla `EntityFluidInteraction.CurrentAccumulator.applyTo` to `vel` (non-player).
    #[inline]
    pub fn apply_currents(&self, vel: &mut [f64; 3], fast_lava: bool) {
        apply_one_current(self.water_push, vel, 0.014);
        let lava_scale = if fast_lava { 0.007 } else { 0.0023333333333333335 };
        apply_one_current(self.lava_push, vel, lava_scale);
    }

    /// Applies vanilla `BubbleColumnBlock.entityInside` forces (`handleOnInsideBubbleColumn` / `handleOnAboveBubbleColumn`).
    #[inline]
    pub fn apply_bubble_column(&self, vel: &mut [f64; 3], fall_distance: Option<&mut f64>) {
        if !self.bubble_up && !self.bubble_down {
            return;
        }
        let drag_down = self.bubble_down;
        if self.bubble_above_open {
            if drag_down {
                vel[1] = (vel[1] - 0.03).max(-0.9);
            } else {
                vel[1] = (vel[1] + 0.1).min(1.8);
            }
        } else {
            if drag_down {
                vel[1] = (vel[1] - 0.03).max(-0.3);
            } else {
                vel[1] = (vel[1] + 0.06).min(0.7);
            }
            if let Some(fd) = fall_distance {
                *fd = 0.0;
            }
        }
    }
}

#[inline]
fn apply_one_current(acc: [f64; 3], vel: &mut [f64; 3], scale: f64) {
    let l2 = acc[0] * acc[0] + acc[1] * acc[1] + acc[2] * acc[2];
    if l2 < 1.0e-5 {
        return;
    }
    let inv = scale / l2.sqrt();
    let mut ix = acc[0] * inv;
    let mut iy = acc[1] * inv;
    let mut iz = acc[2] * inv;
    if vel[0].abs() < 0.003 && vel[2].abs() < 0.003 {
        let ilen = (ix * ix + iy * iy + iz * iz).sqrt();
        if ilen > 1.0e-9 && ilen < 0.0045000000000000005 {
            let s = 0.0045000000000000005 / ilen;
            ix *= s;
            iy *= s;
            iz *= s;
        }
    }
    vel[0] += ix;
    vel[1] += iy;
    vel[2] += iz;
}

/// Evaluates vanilla `EntityFluidInteraction.update` + bubble columns in a single allocation-free AABB pass.
pub fn sample_entity_fluids<L: BlockLookup>(
    lookup: &mut L,
    pos: [f64; 3],
    width: f64,
    height: f64,
    eye_height: f64,
    pushed_by_fluid: bool,
) -> FluidSample {
    let mut out = FluidSample::default();
    let ft = fluid_table();
    let hw = width * 0.5;
    let min_x = pos[0] - hw + 0.001;
    let max_x = pos[0] + hw - 0.001;
    let min_y = pos[1] + 0.001;
    let max_y = pos[1] + height - 0.001;
    let min_z = pos[2] - hw + 0.001;
    let max_z = pos[2] + hw - 0.001;

    let x0 = min_x.floor() as i32;
    let y0 = min_y.floor() as i32;
    let z0 = min_z.floor() as i32;
    let x1 = max_x.ceil() as i32 - 1;
    let y1 = max_y.ceil() as i32 - 1;
    let z1 = max_z.ceil() as i32 - 1;

    let eye_x = pos[0].floor() as i32;
    let eye_y = pos[1] + eye_height;
    let eye_z = pos[2].floor() as i32;

    let mut water_cur_h = 0.0_f64;
    let mut lava_cur_h = 0.0_f64;

    for x in x0..=x1 {
        for y in y0..=y1 {
            for z in z0..=z1 {
                let st = lookup.get_block(x, y, z);
                let fl = ft.fluid(st);
                if (fl & (FL_WATER | FL_LAVA)) == 0 {
                    continue;
                }
                let is_water = (fl & FL_WATER) != 0;
                let tag = if is_water { FL_WATER } else { FL_LAVA };
                let ftop = y as f64 + fluid_height(lookup, ft, x, y, z, fl, tag);
                if ftop < min_y {
                    continue;
                }
                let h = ftop - pos[1];
                if is_water {
                    if h > out.water_height {
                        out.water_height = h;
                    }
                    if x == eye_x && z == eye_z && eye_y >= y as f64 && eye_y <= y as f64 + own_height(fl) as f64 {
                        out.eye_in_water = true;
                    }
                    if pushed_by_fluid {
                        let mut flow = get_flow(lookup, ft, x, y, z, fl, FL_WATER);
                        if out.water_height > water_cur_h {
                            water_cur_h = out.water_height;
                        }
                        if water_cur_h < 0.4 {
                            flow[0] *= water_cur_h;
                            flow[1] *= water_cur_h;
                            flow[2] *= water_cur_h;
                        }
                        out.water_push[0] += flow[0];
                        out.water_push[1] += flow[1];
                        out.water_push[2] += flow[2];
                    }
                    let hz = ft.hazard(st);
                    if (hz & (HZ_BUBBLE_UP | HZ_BUBBLE_DOWN)) != 0 {
                        if (hz & HZ_BUBBLE_UP) != 0 {
                            out.bubble_up = true;
                        }
                        if (hz & HZ_BUBBLE_DOWN) != 0 {
                            out.bubble_down = true;
                        }
                        let above_st = lookup.get_block(x, y + 1, z);
                        let above_fl = ft.fluid(above_st);
                        let above_pt = path_table().flags(above_st);
                        if (above_fl & (FL_WATER | FL_LAVA)) == 0 && (above_st == 0 || (above_pt & PT_NO_COLLISION) != 0) {
                            out.bubble_above_open = true;
                        }
                    }
                } else {
                    if h > out.lava_height {
                        out.lava_height = h;
                    }
                    if x == eye_x && z == eye_z && eye_y >= y as f64 && eye_y <= y as f64 + own_height(fl) as f64 {
                        out.eye_in_lava = true;
                    }
                    if pushed_by_fluid {
                        let mut flow = get_flow(lookup, ft, x, y, z, fl, FL_LAVA);
                        if out.lava_height > lava_cur_h {
                            lava_cur_h = out.lava_height;
                        }
                        if lava_cur_h < 0.4 {
                            flow[0] *= lava_cur_h;
                            flow[1] *= lava_cur_h;
                            flow[2] *= lava_cur_h;
                        }
                        out.lava_push[0] += flow[0];
                        out.lava_push[1] += flow[1];
                        out.lava_push[2] += flow[2];
                    }
                }
            }
        }
    }

    out
}

#[derive(Copy, Clone, Debug)]
pub struct HazardSample {
    pub damage: f32,
    pub cause: &'static str,
    pub set_fire_ticks: i16,
    pub stuck_mul: Option<[f64; 3]>,
    pub ground_speed_factor: f64,
    pub in_powder_snow: bool,
    pub in_cactus: bool,
}

impl Default for HazardSample {
    fn default() -> Self {
        Self {
            damage: 0.0,
            cause: "",
            set_fire_ticks: 0,
            stuck_mul: None,
            ground_speed_factor: 1.0,
            in_powder_snow: false,
            in_cactus: false,
        }
    }
}

/// Evaluates vanilla block-inside and step-on hazards (`Cactus`, `Magma`, `Campfire`, `Fire`,
/// `SweetBerryBush`, `WitherRose`, `PowderSnow`, `SoulSand`, `HoneyBlock`) with zero allocations.
pub fn sample_block_hazards<L: BlockLookup>(
    lookup: &mut L,
    pos: [f64; 3],
    prev_pos: [f64; 3],
    width: f64,
    height: f64,
    on_ground: bool,
    fire_immune: bool,
    berry_immune: bool,
    wither_immune: bool,
) -> HazardSample {
    let mut out = HazardSample::default();
    let ft = fluid_table();

    // Ground speed factor (`Block.getSpeedFactor`: soul_sand = 0.4, honey_block = 0.4)
    let bx = pos[0].floor() as i32;
    let bz = pos[2].floor() as i32;
    let under_y = (pos[1] - 0.500001).floor() as i32;
    let under_hz = ft.hazard(lookup.get_block(bx, under_y, bz));
    if (under_hz & (HZ_SOUL_SAND | HZ_HONEY)) != 0 {
        out.ground_speed_factor = 0.4;
    }

    // Step-on MagmaBlock (`MagmaBlock.stepOn`: 1.0 hot_floor damage when on_ground and !fire_immune)
    if on_ground && !fire_immune {
        let step_y = (pos[1] - 0.2).floor() as i32;
        if (ft.hazard(lookup.get_block(bx, step_y, bz)) & HZ_MAGMA) != 0 {
            out.damage = 1.0;
            out.cause = "hot_floor";
        }
    }

    // Inside-block checks over deflated entity AABB
    let hw = width * 0.5;
    let x0 = (pos[0] - hw + 0.001).floor() as i32;
    let y0 = (pos[1] + 0.001).floor() as i32;
    let z0 = (pos[2] - hw + 0.001).floor() as i32;
    let x1 = (pos[0] + hw - 0.001).floor() as i32;
    let y1 = (pos[1] + height - 0.001).floor() as i32;
    let z1 = (pos[2] + hw - 0.001).floor() as i32;

    let moved_horiz = (pos[0] - prev_pos[0]).abs() >= 0.003 || (pos[2] - prev_pos[2]).abs() >= 0.003;

    for x in x0..=x1 {
        for y in y0..=y1 {
            for z in z0..=z1 {
                let hz = ft.hazard(lookup.get_block(x, y, z));
                if hz == 0 {
                    continue;
                }
                if (hz & HZ_CACTUS) != 0 {
                    out.in_cactus = true;
                    if out.damage < 1.0 {
                        out.damage = 1.0;
                        out.cause = "cactus";
                    }
                }
                if (hz & HZ_BERRY_SLOW) != 0 && !berry_immune {
                    out.stuck_mul = Some([0.8, 0.75, 0.8]);
                    if (hz & HZ_BERRY_DMG) != 0 && moved_horiz && out.damage < 1.0 {
                        out.damage = 1.0;
                        out.cause = "sweet_berry_bush";
                    }
                }
                if (hz & HZ_WITHER_ROSE) != 0 && !wither_immune && out.damage < 1.0 {
                    out.damage = 1.0;
                    out.cause = "wither";
                }
                if (hz & HZ_POWDER_SNOW) != 0 {
                    out.in_powder_snow = true;
                    out.stuck_mul = Some([0.9, 1.5, 0.9]);
                }
                if !fire_immune {
                    if (hz & HZ_SOUL_FIRE) != 0 {
                        out.set_fire_ticks = out.set_fire_ticks.max(160);
                        if out.damage < 2.0 {
                            out.damage = 2.0;
                            out.cause = "in_fire";
                        }
                    } else if (hz & HZ_FIRE) != 0 {
                        out.set_fire_ticks = out.set_fire_ticks.max(160);
                        if out.damage < 1.0 {
                            out.damage = 1.0;
                            out.cause = "in_fire";
                        }
                    } else if (hz & HZ_SOUL_CAMPFIRE) != 0 && out.damage < 2.0 {
                        out.damage = 2.0;
                        out.cause = "campfire";
                    } else if (hz & HZ_CAMPFIRE) != 0 && out.damage < 1.0 {
                        out.damage = 1.0;
                        out.cause = "campfire";
                    }
                }
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::path_type::tests::TestGrid;

    #[test]
    fn flowing_water_pushes_entities_along_gradient() {
        rine_data::init();
        let mut g = TestGrid::new();
        g.floor(-2, -2, 8, 2, 63, "stone");
        g.set(0, 64, 0, "water[level=0]");
        g.set(1, 64, 0, "water[level=1]");
        g.set(2, 64, 0, "water[level=2]");
        g.set(3, 64, 0, "water[level=3]");

        let s = sample_entity_fluids(&mut g, [1.5, 64.0, 0.5], 0.6, 1.8, 1.62, true);
        assert!(s.in_water(), "mob should detect water");
        let mut vel = [0.0; 3];
        s.apply_currents(&mut vel, false);
        assert!(vel[0] > 0.01, "water stream must push +X, got {:?}", vel);
        assert!(vel[2].abs() < 1e-6, "stream along X should not push Z");
    }

    #[test]
    fn bubble_columns_lift_and_drag_with_vanilla_caps() {
        rine_data::init();
        let mut g = TestGrid::new();
        g.set(0, 63, 0, "soul_sand");
        g.set(0, 64, 0, "bubble_column[drag=false]");
        g.set(0, 65, 0, "bubble_column[drag=false]");

        // Inside column (block above is bubble_column, not open air)
        let s_in = sample_entity_fluids(&mut g, [0.5, 64.1, 0.5], 0.6, 0.8, 0.5, true);
        assert!(s_in.bubble_up && !s_in.bubble_above_open);
        let mut v = [0.0; 3];
        let mut fd = 12.0;
        s_in.apply_bubble_column(&mut v, Some(&mut fd));
        assert!((v[1] - 0.06).abs() < 1e-6);
        assert_eq!(fd, 0.0, "inside bubble column resets fall distance");

        // Top of column (air above)
        let s_top = sample_entity_fluids(&mut g, [0.5, 65.1, 0.5], 0.6, 0.8, 0.5, true);
        assert!(s_top.bubble_up && s_top.bubble_above_open);
        let mut v2 = [0.0; 3];
        s_top.apply_bubble_column(&mut v2, None);
        assert!((v2[1] - 0.1).abs() < 1e-6);

        // Magma downward column
        g.set(2, 64, 0, "bubble_column[drag=true]");
        let s_down = sample_entity_fluids(&mut g, [2.5, 64.1, 0.5], 0.6, 0.8, 0.5, true);
        assert!(s_down.bubble_down && s_down.bubble_above_open);
        let mut v3 = [0.0; 3];
        s_down.apply_bubble_column(&mut v3, None);
        assert!((v3[1] + 0.03).abs() < 1e-6);
    }

    #[test]
    fn block_hazards_damage_and_slow_entities() {
        rine_data::init();
        let mut g = TestGrid::new();
        g.set(0, 63, 0, "magma_block");
        let h_magma = sample_block_hazards(&mut g, [0.5, 64.0, 0.5], [0.5, 64.0, 0.5], 0.6, 1.8, true, false, false, false);
        assert_eq!(h_magma.cause, "hot_floor");
        assert_eq!(h_magma.damage, 1.0);
        let h_immune = sample_block_hazards(&mut g, [0.5, 64.0, 0.5], [0.5, 64.0, 0.5], 0.6, 1.8, true, true, false, false);
        assert_eq!(h_immune.damage, 0.0);

        g.set(2, 64, 0, "sweet_berry_bush[age=2]");
        let h_berry = sample_block_hazards(&mut g, [2.5, 64.0, 0.5], [2.4, 64.0, 0.5], 0.6, 1.8, true, false, false, false);
        assert_eq!(h_berry.cause, "sweet_berry_bush");
        assert_eq!(h_berry.stuck_mul, Some([0.8, 0.75, 0.8]));

        g.set(4, 63, 0, "soul_sand");
        let h_soul = sample_block_hazards(&mut g, [4.5, 64.0, 0.5], [4.5, 64.0, 0.5], 0.6, 1.8, true, false, false, false);
        assert!((h_soul.ground_speed_factor - 0.4).abs() < 1e-6);
    }
}
