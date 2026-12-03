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

pub const HZ_BUBBLE_UP: u32 = 1 << 0;
pub const HZ_BUBBLE_DOWN: u32 = 1 << 1;
pub const HZ_CACTUS: u32 = 1 << 2;
pub const HZ_BERRY_SLOW: u32 = 1 << 3;
pub const HZ_BERRY_DMG: u32 = 1 << 4;
pub const HZ_WITHER_ROSE: u32 = 1 << 5;
pub const HZ_MAGMA: u32 = 1 << 6;
pub const HZ_CAMPFIRE: u32 = 1 << 7;
pub const HZ_SOUL_CAMPFIRE: u32 = 1 << 8;
pub const HZ_FIRE: u32 = 1 << 9;
pub const HZ_SOUL_FIRE: u32 = 1 << 10;
pub const HZ_POWDER_SNOW: u32 = 1 << 11;
pub const HZ_SOUL_SAND: u32 = 1 << 12;
pub const HZ_HONEY: u32 = 1 << 13;
pub const HZ_ICE: u32 = 1 << 14;
pub const HZ_STURDY_FACE: u32 = 1 << 15;
pub const HZ_COBWEB: u32 = 1 << 16;
pub const HZ_SLIME: u32 = 1 << 17;
pub const HZ_SUPPRESSES_BOUNCE: u32 = 1 << 18;
pub const HZ_SHELF_MUSHROOM: u32 = 1 << 19;

/// Vanilla 26.3 `Block.fallOn` dispatch category (precomputed per block state ID).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum BlockFallKind {
    Normal = 0,
    Slime = 1,
    Hay = 2,
    Honey = 3,
    PowderSnow = 4,
    HalfFall = 5,
    Stalagmite = 6,
    Farmland = 7,
}

pub struct FluidPhysTable {
    fluid: Vec<u8>,
    hazard: Vec<u32>,
    fall_kind: Vec<BlockFallKind>,
    bounce_restitution: Vec<f32>,
    jump_factor: Vec<f32>,
}

impl FluidPhysTable {
    #[inline]
    pub fn fluid(&self, st: u16) -> u8 {
        self.fluid.get(st as usize).copied().unwrap_or(0)
    }

    #[inline]
    pub fn hazard(&self, st: u16) -> u32 {
        self.hazard.get(st as usize).copied().unwrap_or(0)
    }

    #[inline]
    pub fn fall_kind(&self, st: u16) -> BlockFallKind {
        self.fall_kind.get(st as usize).copied().unwrap_or(BlockFallKind::Normal)
    }

    #[inline]
    pub fn bounce_restitution(&self, st: u16) -> f32 {
        let blk = rine_data::get().blocks.state(st).block;
        self.bounce_restitution.get(blk as usize).copied().unwrap_or(0.0)
    }

    #[inline]
    pub fn jump_factor(&self, st: u16) -> f32 {
        let blk = rine_data::get().blocks.state(st).block;
        self.jump_factor.get(blk as usize).copied().unwrap_or(1.0)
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
    let n_blocks = b.blocks.len();
    let mut fluid = Vec::with_capacity(n);
    let mut hazard = Vec::with_capacity(n);
    let mut fall_kind = Vec::with_capacity(n);
    let mut bounce_restitution = vec![0.0_f32; n_blocks];
    let mut jump_factor = vec![1.0_f32; n_blocks];

    // Vanilla 26.3 `Blocks.java` block properties (`bounceRestitution`, `jumpFactor`).
    for info in &b.blocks {
        let name = info.name.strip_prefix("minecraft:").unwrap_or(&info.name);
        let id = info.id as usize;
        if name == "slime_block" {
            bounce_restitution[id] = 1.0;
        } else if (name.ends_with("_bed") && name != "straw_bed") || name == "shelf_mushroom" {
            bounce_restitution[id] = 0.75;
        }
        if name == "honey_block" {
            jump_factor[id] = 0.5;
        }
    }

    for s in 0..n {
        let st = s as u16;
        let si = b.state(st);
        let info = b.block_of(st);
        let name = info.name.strip_prefix("minecraft:").unwrap_or(&info.name);

        let mut fl = 0u8;
        let mut hz = 0u32;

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
            "honey_block" => hz |= HZ_HONEY | HZ_SUPPRESSES_BOUNCE,
            "ice" | "packed_ice" | "blue_ice" | "frosted_ice" => hz |= HZ_ICE,
            "cobweb" => hz |= HZ_COBWEB,
            "slime_block" => hz |= HZ_SLIME,
            "shelf_mushroom" => hz |= HZ_SHELF_MUSHROOM,
            _ => {}
        }

        let fk = match name {
            "slime_block" => BlockFallKind::Slime,
            "hay_block" => BlockFallKind::Hay,
            "honey_block" => BlockFallKind::Honey,
            "powder_snow" => BlockFallKind::PowderSnow,
            "farmland" => BlockFallKind::Farmland,
            "pointed_dripstone"
                if b.get_prop(st, "vertical_direction") == Some("up")
                    && b.get_prop(st, "thickness") == Some("tip") =>
            {
                BlockFallKind::Stalagmite
            }
            n if (n.ends_with("_bed") && n != "straw_bed") || n == "shelf_mushroom" => BlockFallKind::HalfFall,
            _ => BlockFallKind::Normal,
        };

        fluid.push(fl);
        hazard.push(hz);
        fall_kind.push(fk);
    }

    FluidPhysTable { fluid, hazard, fall_kind, bounce_restitution, jump_factor }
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

/// Vanilla `FluidState.getHeight` for water at `(x, y, z)` (`0.0` if not water).
#[inline]
pub fn water_height_at<L: BlockLookup>(lookup: &mut L, x: i32, y: i32, z: i32) -> f32 {
    let ft = fluid_table();
    let fl = ft.fluid(lookup.get_block(x, y, z));
    if (fl & FL_WATER) == 0 {
        return 0.0;
    }
    let above = ft.fluid(lookup.get_block(x, y + 1, z));
    if (above & FL_WATER) != 0 {
        1.0
    } else {
        own_height(fl)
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
    pub eye_in_bubble_column: bool,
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

#[inline]
fn is_bubble_above_open<L: BlockLookup>(lookup: &mut L, ft: &FluidPhysTable, x: i32, y: i32, z: i32) -> bool {
    let above_st = lookup.get_block(x, y + 1, z);
    let above_fl = ft.fluid(above_st);
    let above_pt = path_table().flags(above_st);
    (above_fl & (FL_WATER | FL_LAVA)) == 0 && (above_st == 0 || (above_pt & PT_NO_COLLISION) != 0)
}

/// Entity dispatch mode for `BubbleColumnBlock.entityInside` (`Entity`, `Projectile`, `AbstractBoat`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BubbleMode {
    Standard,
    Projectile,
    Boat,
}

/// Outcome of `apply_bubble_column_effects` for one entity tick.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct BubbleColumnResult {
    pub touched: bool,
    pub above_pos: Option<[i32; 3]>,
    pub above_drag_down: bool,
}

#[inline]
fn apply_bubble_cell<L: BlockLookup>(
    lookup: &mut L,
    ft: &FluidPhysTable,
    x: i32,
    y: i32,
    z: i32,
    mode: BubbleMode,
    vel: &mut [f64; 3],
    fall_distance: &mut Option<&mut f64>,
    res: &mut BubbleColumnResult,
) {
    let st = lookup.get_block(x, y, z);
    let hz = ft.hazard(st);
    if (hz & (HZ_BUBBLE_UP | HZ_BUBBLE_DOWN)) == 0 {
        return;
    }
    res.touched = true;
    let drag_down = (hz & HZ_BUBBLE_DOWN) != 0;
    let nothing_above = is_bubble_above_open(lookup, ft, x, y, z);
    match mode {
        BubbleMode::Standard => {
            if nothing_above {
                vel[1] = if drag_down { (vel[1] - 0.03).max(-0.9) } else { (vel[1] + 0.1).min(1.8) };
                res.above_pos = Some([x, y, z]);
                res.above_drag_down = drag_down;
            } else {
                vel[1] = if drag_down { (vel[1] - 0.03).max(-0.3) } else { (vel[1] + 0.06).min(0.7) };
                if let Some(fd) = fall_distance.as_deref_mut() {
                    *fd = 0.0;
                }
            }
        }
        BubbleMode::Projectile => {
            if nothing_above {
                vel[1] += if drag_down { -0.03 } else { 0.1 };
                res.above_pos = Some([x, y, z]);
                res.above_drag_down = drag_down;
            } else {
                vel[1] += if drag_down { -0.03 } else { 0.06 };
                if let Some(fd) = fall_distance.as_deref_mut() {
                    *fd = 0.0;
                }
            }
        }
        BubbleMode::Boat => {
            if nothing_above {
                res.above_pos = Some([x, y, z]);
                res.above_drag_down = drag_down;
            } else {
                vel[1] = if drag_down { (vel[1] - 0.03).max(-0.3) } else { (vel[1] + 0.06).min(0.7) };
                if let Some(fd) = fall_distance.as_deref_mut() {
                    *fd = 0.0;
                }
            }
        }
    }
}

/// Vanilla 26.3 `Entity.checkInsideBlocks` + `BubbleColumnBlock.entityInside` (zero-allocation).
///
/// Checks the entity AABB deflated by `1.0e-5` against full `1x1x1` block cubes (never gated by
/// fluid surface height `8/9`), sweeping intermediate cells when moving > 0.99999 blocks in one tick.
#[allow(clippy::too_many_arguments)]
pub fn apply_bubble_column_effects<L: BlockLookup>(
    lookup: &mut L,
    prev_pos: [f64; 3],
    pos: [f64; 3],
    width: f64,
    height: f64,
    mode: BubbleMode,
    vel: &mut [f64; 3],
    mut fall_distance: Option<&mut f64>,
) -> BubbleColumnResult {
    let mut res = BubbleColumnResult::default();
    let ft = fluid_table();
    let hw = width * 0.5;
    const EPS: f64 = 1.0e-5;

    let dx = pos[0] - prev_pos[0];
    let dy = pos[1] - prev_pos[1];
    let dz = pos[2] - prev_pos[2];
    let dist_sq = dx * dx + dy * dy + dz * dz;
    const FAR_SQ: f64 = 0.9999900000002526 * 0.9999900000002526;

    if dist_sq <= FAR_SQ {
        let min_x = pos[0] - hw + EPS;
        let max_x = pos[0] + hw - EPS;
        let min_y = pos[1] + EPS;
        let max_y = pos[1] + height - EPS;
        let min_z = pos[2] - hw + EPS;
        let max_z = pos[2] + hw - EPS;
        if min_x >= max_x || min_y >= max_y || min_z >= max_z {
            return res;
        }
        let x0 = min_x.floor() as i32;
        let x1 = max_x.ceil() as i32 - 1;
        let y0 = min_y.floor() as i32;
        let y1 = max_y.ceil() as i32 - 1;
        let z0 = min_z.floor() as i32;
        let z1 = max_z.ceil() as i32 - 1;
        for x in x0..=x1 {
            for y in y0..=y1 {
                for z in z0..=z1 {
                    apply_bubble_cell(lookup, ft, x, y, z, mode, vel, &mut fall_distance, &mut res);
                }
            }
        }
        return res;
    }

    // Fast-moving entity (> ~1 block/tick): sweep intermediate positions along prev_pos -> pos.
    let steps = (dist_sq.sqrt().ceil() as i32).clamp(2, 16);
    let inv = 1.0 / (steps as f64);
    let mut visited = [[i32::MIN; 3]; 32];
    let mut n_visited = 0usize;
    for s in 0..=steps {
        let t = (s as f64) * inv;
        let cx = prev_pos[0] + dx * t;
        let cy = prev_pos[1] + dy * t;
        let cz = prev_pos[2] + dz * t;
        let min_x = cx - hw + EPS;
        let max_x = cx + hw - EPS;
        let min_y = cy + EPS;
        let max_y = cy + height - EPS;
        let min_z = cz - hw + EPS;
        let max_z = cz + hw - EPS;
        if min_x >= max_x || min_y >= max_y || min_z >= max_z {
            continue;
        }
        let x0 = min_x.floor() as i32;
        let x1 = max_x.ceil() as i32 - 1;
        let y0 = min_y.floor() as i32;
        let y1 = max_y.ceil() as i32 - 1;
        let z0 = min_z.floor() as i32;
        let z1 = max_z.ceil() as i32 - 1;
        for x in x0..=x1 {
            for y in y0..=y1 {
                for z in z0..=z1 {
                    let cell = [x, y, z];
                    if visited[..n_visited].contains(&cell) {
                        continue;
                    }
                    if n_visited < visited.len() {
                        visited[n_visited] = cell;
                        n_visited += 1;
                    }
                    apply_bubble_cell(lookup, ft, x, y, z, mode, vel, &mut fall_distance, &mut res);
                }
            }
        }
    }
    res
}

/// Convenience wrapper for `entity.rs`: applies bubble column effects and records surface particle pos.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn step_bubble_column<L: BlockLookup>(
    lookup: &mut L,
    prev_pos: [f64; 3],
    pos: [f64; 3],
    w: f64,
    h: f64,
    mode: BubbleMode,
    vel: &mut [f64; 3],
    dim: rine_world::DimensionId,
    surface_fx: &mut Vec<(rine_world::DimensionId, [i32; 3])>,
) -> bool {
    let bres = apply_bubble_column_effects(lookup, prev_pos, pos, w, h, mode, vel, None);
    if let Some(bp) = bres.above_pos {
        surface_fx.push((dim, bp));
    }
    bres.touched
}

/// Vanilla `Entity.sendBubbleColumnParticles` (`Entity.java:3985-3998`): 2x SPLASH + 2x BUBBLE at surface.
#[inline]
pub fn for_each_bubble_surface_particle(
    seed: &mut u64,
    bp: [i32; 3],
    mut emit: impl FnMut(u32, [f64; 3], [f32; 3], f32),
) {
    static BUBBLE_PIDS: OnceLock<(Option<u32>, Option<u32>)> = OnceLock::new();
    let &(splash_pid, bubble_pid) = BUBBLE_PIDS.get_or_init(|| {
        let r = &rine_data::get().registries;
        (
            r.id("minecraft:particle_type", "minecraft:splash"),
            r.id("minecraft:particle_type", "minecraft:bubble"),
        )
    });
    let y = bp[1] as f64 + 1.0;
    for _ in 0..2 {
        if let Some(pid) = splash_pid {
            let rx = (super::mobs::next_u64(seed) >> 11) as f64 / (1u64 << 53) as f64;
            let rz = (super::mobs::next_u64(seed) >> 11) as f64 / (1u64 << 53) as f64;
            emit(pid, [bp[0] as f64 + rx, y, bp[2] as f64 + rz], [0.0, 0.0, 0.0], 1.0);
        }
        if let Some(pid) = bubble_pid {
            let rx = (super::mobs::next_u64(seed) >> 11) as f64 / (1u64 << 53) as f64;
            let rz = (super::mobs::next_u64(seed) >> 11) as f64 / (1u64 << 53) as f64;
            emit(pid, [bp[0] as f64 + rx, y, bp[2] as f64 + rz], [0.0, 0.01, 0.0], 0.2);
        }
    }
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
    let eye_y_block = eye_y.floor() as i32;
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
                // Check bubble columns on the full 1x1x1 block cube BEFORE the fluid_height (ftop) cutoff,
                // because top bubble_column has fluid_height = 8/9 while floating entities sit at y + 0.89..1.0.
                if is_water {
                    let hz = ft.hazard(st);
                    if (hz & (HZ_BUBBLE_UP | HZ_BUBBLE_DOWN)) != 0 {
                        if x == eye_x && y == eye_y_block && z == eye_z {
                            out.eye_in_bubble_column = true;
                        }
                        if (hz & HZ_BUBBLE_UP) != 0 {
                            out.bubble_up = true;
                        }
                        if (hz & HZ_BUBBLE_DOWN) != 0 {
                            out.bubble_down = true;
                        }
                        if is_bubble_above_open(lookup, ft, x, y, z) {
                            out.bubble_above_open = true;
                        }
                    }
                }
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
    pub powder_snow_pos: Option<[i32; 3]>,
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
            powder_snow_pos: None,
            in_cactus: false,
        }
    }
}

/// Vanilla 26.3 `Entity.getBlockJumpFactor`: checks block at feet first, then block below (`y - 0.500001`).
#[inline]
pub fn block_jump_factor<L: BlockLookup>(lookup: &mut L, pos: [f64; 3]) -> f32 {
    let ft = fluid_table();
    let bx = pos[0].floor() as i32;
    let bz = pos[2].floor() as i32;
    let here = ft.jump_factor(lookup.get_block(bx, pos[1].floor() as i32, bz));
    if (here - 1.0).abs() > f32::EPSILON {
        here
    } else {
        ft.jump_factor(lookup.get_block(bx, (pos[1] - 0.500001).floor() as i32, bz))
    }
}

/// Vanilla 26.3 `Entity.restituteMovementAfterCollisions` + `Entity.getBlockBounciness` (`Entity.java:1315-1368`).
/// Returns `Some((new_vy, play_shelf_mushroom_sound))` when a downward collision bounces on a bouncy block.
#[inline]
pub fn restitute_vertical_bounce(
    effect_state: u16,
    pre_vel_y: f64,
    moved_y: f64,
    gravity: f64,
    air_drag: f64,
    is_living: bool,
    suppressing_bounce: bool,
) -> Option<(f64, bool)> {
    if pre_vel_y >= 0.0 || (moved_y - pre_vel_y).abs() <= 1e-12 {
        return None;
    }
    let ft = fluid_table();
    let hz = ft.hazard(effect_state);
    if -pre_vel_y <= gravity || suppressing_bounce || (hz & HZ_SUPPRESSES_BOUNCE) != 0 {
        return None;
    }
    let mut restitution = ft.bounce_restitution(effect_state) as f64;
    if restitution <= 0.0 {
        return None;
    }
    if !is_living {
        restitution *= 0.8;
    }
    let portion = moved_y / pre_vel_y;
    let gravity_comp = portion * gravity;
    let effective_drag = 1.0 + portion * (air_drag - 1.0);
    let new_vy = (gravity_comp - pre_vel_y) * effective_drag * restitution;
    Some((new_vy, (hz & HZ_SHELF_MUSHROOM) != 0))
}

/// Applies vanilla 26.3 `Entity.restituteMovementAfterCollisions` for non-living entities (Item, TNT).
#[inline]
pub fn apply_non_living_bounce<L: BlockLookup>(
    lookup: &mut L,
    pos: [f64; 3],
    vel: &mut [f64; 3],
    pre_vy: f64,
    moved_y: f64,
    on_ground: bool,
) -> bool {
    if !on_ground || pre_vy >= 0.0 {
        return false;
    }
    let effect_st = lookup.get_block(pos[0].floor() as i32, (pos[1] - 0.2).floor() as i32, pos[2].floor() as i32);
    if let Some((bvy, _)) = restitute_vertical_bounce(effect_st, pre_vy, moved_y, 0.04, 0.98_f32 as f64, false, false) {
        vel[1] = bvy;
        return true;
    }
    false
}

/// Vanilla 26.3 `SlimeBlock.stepOn` (`SlimeBlock.java:22-30`).
#[inline]
pub fn apply_slime_step_on(effect_state: u16, vel: &mut [f64; 3], stepping_carefully: bool) {
    if (fluid_table().hazard(effect_state) & HZ_SLIME) != 0 && !stepping_carefully {
        let abs_dy = vel[1].abs();
        if abs_dy < 0.1 {
            let scale = 0.4 + abs_dy * 0.2;
            vel[0] *= scale;
            vel[2] *= scale;
        }
    }
}

/// Vanilla 26.3 `HoneyBlock.entityInside` / `isSlidingDown` / `doSlideMovement` (`HoneyBlock.java:67-119`).
/// Returns `true` if the entity slid against a honey block this tick (caller resets `fall_distance`).
pub fn try_honey_slide<L: BlockLookup>(
    lookup: &mut L,
    pos: [f64; 3],
    vel: &mut [f64; 3],
    width: f64,
    height: f64,
    on_ground: bool,
) -> bool {
    if on_ground {
        return false;
    }
    let air_drag = 0.98_f32 as f64;
    let old_dy = vel[1] / air_drag + 0.08;
    if old_dy >= -0.08 {
        return false;
    }
    let ft = fluid_table();
    let hw = width * 0.5;
    let overlap = 0.4375 + hw;
    let x0 = (pos[0] - hw + 0.001).floor() as i32;
    let y0 = (pos[1] + 0.001).floor() as i32;
    let z0 = (pos[2] - hw + 0.001).floor() as i32;
    let x1 = (pos[0] + hw - 0.001).floor() as i32;
    let y1 = (pos[1] + height - 0.001).floor() as i32;
    let z1 = (pos[2] + hw - 0.001).floor() as i32;

    for x in x0..=x1 {
        for y in y0..=y1 {
            for z in z0..=z1 {
                if (ft.hazard(lookup.get_block(x, y, z)) & HZ_HONEY) == 0 {
                    continue;
                }
                if pos[1] > (y as f64) + 0.9375 - 1.0e-7 {
                    continue;
                }
                let dx = ((x as f64) + 0.5 - pos[0]).abs();
                let dz = ((z as f64) + 0.5 - pos[2]).abs();
                if dx + 1.0e-7 > overlap || dz + 1.0e-7 > overlap {
                    let new_dy = (-0.05 - 0.08) * air_drag;
                    if old_dy < -0.13 {
                        let horiz_red = -0.05 / old_dy;
                        vel[0] *= horiz_red;
                        vel[2] *= horiz_red;
                    }
                    vel[1] = new_dy;
                    return true;
                }
            }
        }
    }
    false
}

/// Vanilla 26.3 `FarmlandBlock.fallOn` trample check (`FarmlandBlock.java:108-112`).
#[inline]
pub fn should_trample_farmland(
    fall_distance: f64,
    width: f64,
    height: f64,
    rand_f32: f32,
    can_trample_rule: bool,
) -> bool {
    can_trample_rule
        && (rand_f32 as f64) < fall_distance - 0.5
        && (width as f32) * (width as f32) * (height as f32) > 0.512_f32
}

/// Evaluates vanilla block-inside and step-on hazards (`Cactus`, `Magma`, `Campfire`, `Fire`,
/// `SweetBerryBush`, `WitherRose`, `PowderSnow`, `SoulSand`, `HoneyBlock`, `WebBlock`) with zero allocations.
#[allow(clippy::too_many_arguments)]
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
    cobweb_immune: bool,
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
                if (hz & HZ_COBWEB) != 0 && !cobweb_immune {
                    out.stuck_mul = Some([0.25, 0.05_f32 as f64, 0.25]);
                }
                if (hz & HZ_POWDER_SNOW) != 0 {
                    out.in_powder_snow = true;
                    if out.powder_snow_pos.is_none() {
                        out.powder_snow_pos = Some([x, y, z]);
                    }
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

/// Vanilla `Entity.isInWall`: true when eye-level `width * 0.8` box intersects a suffocating block.
#[inline]
pub fn mob_is_suffocating<L: BlockLookup>(cache: &mut L, pos: [f64; 3], width: f64, eye_height: f32) -> bool {
    let eye_y = (pos[1] + eye_height as f64).floor() as i32;
    let hw = width * 0.4;
    let (sx0, sx1) = ((pos[0] - hw).floor() as i32, (pos[0] + hw).floor() as i32);
    let (sz0, sz1) = ((pos[2] - hw).floor() as i32, (pos[2] + hw).floor() as i32);
    for x in sx0..=sx1 {
        for z in sz0..=sz1 {
            if crate::game::survival::is_suffocating(cache.get_block(x, eye_y, z)) {
                return true;
            }
        }
    }
    false
}

/// Vanilla `LivingEntity.aiStep` powder-snow freeze tick for mobs. Returns freeze damage if due.
#[inline]
pub fn mob_tick_freezing<L: BlockLookup>(
    cache: &mut L,
    pos: [f64; 3],
    feet_st: u16,
    eye_height: f32,
    mob_name: &str,
    equip: Option<&super::systems::equip::MobEquip>,
    ticks_frozen: &mut i32,
    on_fire: bool,
    tick: u64,
    freeze_damage_rule: bool,
) -> f32 {
    static POWDER_SNOW_BLK: OnceLock<u32> = OnceLock::new();
    let ps_blk = *POWDER_SNOW_BLK.get_or_init(|| {
        rine_data::get().blocks.block("minecraft:powder_snow").map_or(u32::MAX, |b| b.id)
    });
    let blocks = &rine_data::get().blocks;
    let bx = pos[0].floor() as i32;
    let bz = pos[2].floor() as i32;
    let in_powder = blocks.block_of(feet_st).id == ps_blk
        || blocks.block_of(cache.get_block(bx, (pos[1] + eye_height as f64).floor() as i32, bz)).id == ps_blk;
    let immune_type = matches!(mob_name, "stray" | "polar_bear" | "snow_golem" | "wither");
    let leather_worn = equip.is_some_and(|eq| {
        eq.slots[2..6].iter().any(|s| {
            !s.is_empty()
                && rine_data::get().items.get(s.item).is_some_and(|i| i.name.starts_with("minecraft:leather_"))
        })
    });
    crate::game::survival::freeze_tick(ticks_frozen, in_powder, !immune_type && !leather_worn, on_fire);
    if *ticks_frozen >= 140 && (tick % 40) == 0 && freeze_damage_rule {
        if matches!(mob_name, "blaze" | "magma_cube" | "strider") { 5.0 } else { 1.0 }
    } else {
        0.0
    }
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
        assert!(s_in.eye_in_water && s_in.eye_in_bubble_column, "eye in bubble column must refill air");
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
        let h_magma = sample_block_hazards(&mut g, [0.5, 64.0, 0.5], [0.5, 64.0, 0.5], 0.6, 1.8, true, false, false, false, false);
        assert_eq!(h_magma.cause, "hot_floor");
        assert_eq!(h_magma.damage, 1.0);
        let h_immune = sample_block_hazards(&mut g, [0.5, 64.0, 0.5], [0.5, 64.0, 0.5], 0.6, 1.8, true, true, false, false, false);
        assert_eq!(h_immune.damage, 0.0);

        g.set(2, 64, 0, "sweet_berry_bush[age=2]");
        let h_berry = sample_block_hazards(&mut g, [2.5, 64.0, 0.5], [2.4, 64.0, 0.5], 0.6, 1.8, true, false, false, false, false);
        assert_eq!(h_berry.cause, "sweet_berry_bush");
        assert_eq!(h_berry.stuck_mul, Some([0.8, 0.75, 0.8]));

        g.set(4, 63, 0, "soul_sand");
        let h_soul = sample_block_hazards(&mut g, [4.5, 64.0, 0.5], [4.5, 64.0, 0.5], 0.6, 1.8, true, false, false, false, false);
        assert!((h_soul.ground_speed_factor - 0.4).abs() < 1e-6);
    }

    #[test]
    fn vanilla_26_3_block_physics_bounce_slime_honey_cobweb_farmland() {
        rine_data::init();
        let ft = fluid_table();
        let b = &rine_data::get().blocks;
        let slime = b.default_state("slime_block");
        let red_bed = b.default_state("red_bed");
        let straw_bed = b.default_state("straw_bed");
        let honey = b.default_state("honey_block");
        let hay = b.default_state("hay_block");
        let farmland = b.default_state("farmland");

        // BlockFallKind + bounceRestitution parity (`Blocks.java`, `Block.java`)
        assert_eq!(ft.fall_kind(slime), BlockFallKind::Slime);
        assert_eq!(ft.fall_kind(red_bed), BlockFallKind::HalfFall);
        assert_eq!(ft.fall_kind(straw_bed), BlockFallKind::Normal);
        assert_eq!(ft.fall_kind(honey), BlockFallKind::Honey);
        assert_eq!(ft.fall_kind(hay), BlockFallKind::Hay);
        assert_eq!(ft.fall_kind(farmland), BlockFallKind::Farmland);
        assert_eq!(ft.bounce_restitution(slime), 1.0);
        assert_eq!(ft.bounce_restitution(red_bed), 0.75);
        assert_eq!(ft.bounce_restitution(straw_bed), 0.0);

        // `Entity.restituteMovementAfterCollisions`: slime bounces living 1.0x, non-living 0.8x
        let (liv_vy, shelf) = restitute_vertical_bounce(slime, -0.8, -0.2, 0.08, 0.98_f32 as f64, true, false).unwrap();
        assert!(!shelf);
        assert!(liv_vy > 0.75 && liv_vy < 0.85, "expected ~0.815 bounce, got {liv_vy}");
        let (item_vy, _) = restitute_vertical_bounce(slime, -0.8, -0.2, 0.04, 0.98_f32 as f64, false, false).unwrap();
        assert!((item_vy - (0.25 * 0.04 + 0.8) * (1.0 + 0.25 * (0.98_f32 as f64 - 1.0)) * 0.8).abs() < 1e-9);
        assert!(restitute_vertical_bounce(slime, -0.05, 0.0, 0.08, 0.98_f32 as f64, true, false).is_none());
        assert!(restitute_vertical_bounce(slime, -0.8, -0.2, 0.08, 0.98_f32 as f64, true, true).is_none());
        assert!(restitute_vertical_bounce(honey, -0.8, -0.2, 0.08, 0.98_f32 as f64, true, false).is_none());

        // `SlimeBlock.stepOn`: slows horizontal speed when |vy| < 0.1
        let mut v = [0.2, 0.0, -0.2];
        apply_slime_step_on(slime, &mut v, false);
        assert!((v[0] - 0.08).abs() < 1e-9 && (v[2] + 0.08).abs() < 1e-9);

        // `Entity.getBlockJumpFactor`: honey halves jump factor to 0.5
        let mut g = TestGrid::new();
        g.set(0, 63, 0, "honey_block");
        assert_eq!(block_jump_factor(&mut g, [0.5, 64.0, 0.5]), 0.5);

        // `HoneyBlock.entityInside`: sliding along side throttles downward speed to getNewDeltaY(-0.05)
        g.set(1, 64, 0, "honey_block");
        let mut sv = [0.1, -0.3, 0.0];
        // Entity center at x = 0.75, width = 0.6 -> AABB [0.45..1.05] overlaps honey cell x=1, dx = |1.5 - 0.75| = 0.75 > 0.4375 + 0.3 = 0.7375
        assert!(try_honey_slide(&mut g, [0.75, 64.2, 0.5], &mut sv, 0.6, 1.8, false));
        assert!((sv[1] - (-0.13 * (0.98_f32 as f64))).abs() < 1e-9);

        // `WebBlock.entityInside`: cobweb slows non-spiders across full AABB, spiders immune
        g.set(3, 65, 0, "cobweb");
        let h_web = sample_block_hazards(&mut g, [3.5, 64.0, 0.5], [3.5, 64.0, 0.5], 0.6, 1.8, true, false, false, false, false);
        assert_eq!(h_web.stuck_mul, Some([0.25, 0.05_f32 as f64, 0.25]));
        let h_spider = sample_block_hazards(&mut g, [3.5, 64.0, 0.5], [3.5, 64.0, 0.5], 1.4, 0.9, true, false, false, false, true);
        assert_eq!(h_spider.stuck_mul, None);

        // `FarmlandBlock.fallOn`: volume > 0.512, fall > 0.5 + rand, mob_griefing respected
        assert!(should_trample_farmland(2.0, 0.6, 1.8, 0.5, true));
        assert!(!should_trample_farmland(2.0, 0.4, 0.7, 0.0, true)); // chicken volume 0.112 <= 0.512
        assert!(!should_trample_farmland(2.0, 0.6, 1.8, 0.5, false)); // mobGriefing=false
        assert!(!should_trample_farmland(0.4, 0.6, 1.8, 0.0, true)); // fall <= 0.5
    }

    fn bubble_column_test_game(tag: &str) -> crate::game::Game {
        use crate::game::{player::Player, world::ChunkSlot, Game};
        rine_data::init();
        let d = rine_data::get();
        let dir = std::env::temp_dir().join(format!("rine-bubble-{tag}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let cfg = crate::config::Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            ..crate::config::Config::default()
        };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = std::sync::Arc::new(crate::net::Shared {
            config: cfg,
            online: std::sync::atomic::AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        let mut g = Game::new(shared, new_rx, wake_rx, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
        let cp = rine_world::ChunkPos::new(0, 0);
        let mut chunk = rine_world::Chunk::new(cp);
        let stone = d.blocks.default_state("minecraft:stone");
        let soul_sand = d.blocks.default_state("minecraft:soul_sand");
        let magma = d.blocks.default_state("minecraft:magma_block");
        let bubble = d.blocks.default_state("minecraft:bubble_column");
        let up = d.blocks.with_prop(bubble, "drag", "false").unwrap();
        let down = d.blocks.with_prop(bubble, "drag", "true").unwrap();
        for lx in 0..16 {
            for lz in 0..16 {
                chunk.set_raw(lx, 63, lz, stone);
            }
        }
        chunk.set_raw(2, 63, 2, soul_sand);
        chunk.set_raw(6, 63, 2, magma);
        for y in 64..=67 {
            chunk.set_raw(2, y, 2, up);
            chunk.set_raw(6, y, 2, down);
        }
        chunk.finish_bulk();
        g.world.chunks.insert(cp, ChunkSlot { chunk: Box::new(chunk), frame: None, forget_frame: None, viewers: Vec::new(), idle_since: 0, uid: 1 });
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let (out_tx, _out_rx) = tokio::sync::mpsc::unbounded_channel();
        let np = crate::net::NewPlayer {
            name: "BubbleTester".into(),
            uuid: uuid::Uuid::new_v4(),
            properties: Vec::new(),
            info: crate::net::ClientInfo::default(),
            inbound: in_rx,
            outbound: out_tx,
            alive: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            backlog: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            addr: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
            saved: None,
        };
        let peid = g.alloc_eid();
        let mut p = Player::new(np, 0, peid, [12.5, 64.0, 12.5], 0, 8);
        p.on_ground = true;
        g.by_eid.insert(peid, 0);
        g.players.push(Some(p));
        g
    }

    #[test]
    fn bubble_columns_affect_floating_items_and_xp_orbs() {
        use crate::game::entity::{tick, Ent, Kind};
        use crate::stack::Stack;
        let mut g = bubble_column_test_game("items_xp");
        let stone_item = crate::game::items::id("minecraft:stone").unwrap();
        let item_ty = rine_data::get().entities.id("item").unwrap() as u16;
        let xp_ty = rine_data::get().entities.id("experience_orb").unwrap() as u16;

        let item_up_eid = g.alloc_eid();
        g.entities.spawn(Ent::new(item_up_eid, uuid::Uuid::new_v4(), item_ty, Kind::Item { stack: Stack::new(stone_item, 1), pickup_delay: 40, health: 5 }, [2.5, 67.92, 2.5], [0.0; 3]));
        let item_down_eid = g.alloc_eid();
        g.entities.spawn(Ent::new(item_down_eid, uuid::Uuid::new_v4(), item_ty, Kind::Item { stack: Stack::new(stone_item, 1), pickup_delay: 40, health: 5 }, [6.5, 67.92, 2.5], [0.0; 3]));
        let xp_up_eid = g.alloc_eid();
        g.entities.spawn(Ent::new(xp_up_eid, uuid::Uuid::new_v4(), xp_ty, Kind::XpOrb { value: 5, count: 1 }, [2.5, 65.0, 2.5], [0.0; 3]));
        let xp_down_eid = g.alloc_eid();
        g.entities.spawn(Ent::new(xp_down_eid, uuid::Uuid::new_v4(), xp_ty, Kind::XpOrb { value: 5, count: 1 }, [6.5, 66.0, 2.5], [0.0; 3]));

        for _ in 0..8 {
            g.tick += 1;
            tick(&mut g);
        }

        let item_up = g.entities.get(item_up_eid).unwrap();
        let item_down = g.entities.get(item_down_eid).unwrap();
        let xp_up = g.entities.get(xp_up_eid).unwrap();
        let xp_down = g.entities.get(xp_down_eid).unwrap();

        assert!(item_up.pos[1] > 68.0, "floating item on drag=false surface must launch up, got y={}", item_up.pos[1]);
        assert!(item_down.pos[1] < 67.5 && item_down.vel[1] < -0.05, "floating item on drag=true surface must be dragged down, got y={} vy={}", item_down.pos[1], item_down.vel[1]);
        assert!(xp_up.vel[1] > 0.1 && xp_up.pos[1] > 65.4, "XP orb in drag=false column must rise past 0.06 (vanilla 0.1176), got y={} vy={}", xp_up.pos[1], xp_up.vel[1]);
        assert!(xp_down.pos[1] < 65.8 && xp_down.vel[1] < -0.05, "XP orb in drag=true column must sink, got y={} vy={}", xp_down.pos[1], xp_down.vel[1]);
    }

    #[test]
    fn bubble_columns_affect_squid_flying_and_land_mobs() {
        use crate::game::entity::{spawn_mob_in, tick};
        let mut g = bubble_column_test_game("mobs");
        let ents = &rine_data::get().entities;
        let names = ["squid", "bee", "allay", "zombie"];
        let mut up_eids = Vec::new();
        let mut down_eids = Vec::new();
        for name in names {
            let ty = ents.id(name).unwrap() as u16;
            up_eids.push((name, spawn_mob_in(&mut g, rine_world::DimensionId::Overworld, ty, [2.5, 65.0, 2.5])));
            down_eids.push((name, spawn_mob_in(&mut g, rine_world::DimensionId::Overworld, ty, [6.5, 66.0, 2.5])));
        }
        for _ in 0..10 {
            g.tick += 1;
            tick(&mut g);
        }
        for (name, eid) in up_eids {
            let e = g.entities.get(eid).unwrap();
            assert!(e.pos[1] > 65.3, "{name} in drag=false column must rise, got y={} vy={}", e.pos[1], e.vel[1]);
        }
        for (name, eid) in down_eids {
            let e = g.entities.get(eid).unwrap();
            assert!(e.pos[1] < 65.9, "{name} in drag=true column must sink, got y={} vy={}", e.pos[1], e.vel[1]);
        }
    }

    #[test]
    fn bubble_columns_affect_falling_minecart_armor_stand_tnt() {
        use crate::game::entity::{tick, Ent, Kind};
        let mut g = bubble_column_test_game("non_mob");
        let d = rine_data::get();
        let sand = d.blocks.default_state("minecraft:sand");

        let fall_eid = g.alloc_eid();
        g.entities.spawn(Ent::new(fall_eid, uuid::Uuid::new_v4(), d.entities.id("falling_block").unwrap() as u16, Kind::Falling { state: sand }, [2.5, 65.0, 2.5], [0.0; 3]));
        let cart_eid = g.alloc_eid();
        g.entities.spawn(Ent::new(cart_eid, uuid::Uuid::new_v4(), d.entities.id("minecart").unwrap() as u16, Kind::Minecart(super::super::vehicle::MinecartState::new(super::super::vehicle::MinecartKind::Rideable)), [2.5, 65.0, 2.5], [0.0; 3]));
        let stand_eid = g.alloc_eid();
        g.entities.spawn(Ent::new(stand_eid, uuid::Uuid::new_v4(), d.entities.id("armor_stand").unwrap() as u16, Kind::Utility(super::super::misc_ent::UtilityKind::ArmorStand(Box::default())), [2.5, 65.0, 2.5], [0.0; 3]));
        let tnt_eid = g.alloc_eid();
        g.entities.spawn(Ent::new(tnt_eid, uuid::Uuid::new_v4(), d.entities.id("tnt").unwrap() as u16, Kind::Tnt { fuse: 80 }, [2.5, 65.0, 2.5], [0.0; 3]));

        for _ in 0..8 {
            g.tick += 1;
            tick(&mut g);
        }

        for (label, eid) in [("falling_block", fall_eid), ("minecart", cart_eid), ("armor_stand", stand_eid), ("tnt", tnt_eid)] {
            let e = g.entities.get(eid).unwrap();
            assert!(e.pos[1] > 65.1 && e.vel[1] > 0.0, "{label} in drag=false column must rise, got y={} vy={}", e.pos[1], e.vel[1]);
        }
    }

    #[test]
    fn bubble_columns_affect_projectiles_with_vanilla_modes() {
        use crate::game::entity::{tick, Ent, Kind};
        use crate::game::projectile::{ArrowKind, FishingBobberState, SpecialProjKind, ThrowableKind};
        let mut g = bubble_column_test_game("projectiles");
        let ents = &rine_data::get().entities;

        let arrow_fly = g.alloc_eid();
        g.entities.spawn(Ent::new(arrow_fly, uuid::Uuid::new_v4(), ents.id("arrow").unwrap() as u16, Kind::Arrow { kind: ArrowKind::Normal, owner_eid: -1, damage: 2.0, in_ground: false, in_ground_time: 0, pickup: 0, crit: false }, [2.5, 65.0, 2.5], [0.0; 3]));
        // Tip stuck in soul_sand at (2, 63, 2) while AABB [63.95..64.45] overlaps bubble_column at (2, 64, 2)
        let arrow_stuck = g.alloc_eid();
        g.entities.spawn(Ent::new(arrow_stuck, uuid::Uuid::new_v4(), ents.id("arrow").unwrap() as u16, Kind::Arrow { kind: ArrowKind::Normal, owner_eid: -1, damage: 2.0, in_ground: true, in_ground_time: 0, pickup: 0, crit: false }, [2.5, 63.95, 2.5], [0.0; 3]));
        let pearl_eid = g.alloc_eid();
        g.entities.spawn(Ent::new(pearl_eid, uuid::Uuid::new_v4(), ents.id("ender_pearl").unwrap() as u16, Kind::Throwable { kind: ThrowableKind::EnderPearl, owner_eid: -1 }, [2.5, 65.0, 2.5], [0.0, 0.9, 0.0]));
        let snowball_eid = g.alloc_eid();
        g.entities.spawn(Ent::new(snowball_eid, uuid::Uuid::new_v4(), ents.id("snowball").unwrap() as u16, Kind::Throwable { kind: ThrowableKind::Snowball, owner_eid: -1 }, [2.5, 65.0, 2.5], [0.0, 0.9, 0.0]));
        let peid = g.players[0].as_ref().unwrap().eid;
        if let Some(p) = g.players[0].as_mut() {
            let rod = crate::game::items::id("minecraft:fishing_rod").unwrap();
            p.inv.slots[36] = crate::stack::Stack::new(rod, 1);
            p.held = 0;
        }
        let bobber_eid = g.alloc_eid();
        g.entities.spawn(Ent::new(bobber_eid, uuid::Uuid::new_v4(), ents.id("fishing_bobber").unwrap() as u16, Kind::SpecialProj { kind: SpecialProjKind::FishingBobber(FishingBobberState::new(0, 0, 1)), owner_eid: peid }, [2.5, 65.0, 2.5], [0.0; 3]));

        g.tick += 1;
        tick(&mut g);

        let af = g.entities.get(arrow_fly).unwrap();
        let ag = g.entities.get(arrow_stuck).unwrap();
        let pe = g.entities.get(pearl_eid).unwrap();
        let sb = g.entities.get(snowball_eid).unwrap();
        let bb = g.entities.get(bobber_eid).unwrap();

        assert!(af.vel[1] > 0.0, "in-flight arrow must be pushed up by bubble column, got vy={}", af.vel[1]);
        assert_eq!(ag.vel[1], 0.0, "in-ground arrow must not be affected by bubble column");
        assert!(pe.vel[1] <= 0.700001, "ender pearl must use capped Standard bubble mode (<=0.7), got vy={}", pe.vel[1]);
        assert!(sb.vel[1] > 0.75, "snowball must use uncapped Projectile bubble mode (>0.75), got vy={}", sb.vel[1]);
        assert!(bb.vel[1] > 0.05, "fishing bobber in drag=false column must be pushed up, got vy={}", bb.vel[1]);
    }
}
