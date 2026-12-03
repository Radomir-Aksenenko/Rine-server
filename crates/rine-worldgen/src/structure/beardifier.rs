//! Vanilla 26.3 `Beardifier`: blends terrain density around rigid structure pieces
//! and jigsaw junctions (`BEARD_THIN`, `BEARD_BOX`, `BURY`, `ENCAPSULATE`).
//!
//! Uses the exact 24x24x24 `BEARD_KERNEL` and `Mth.fastInvSqrt`, with an `affected_box`
//! pre-filter so chunks without nearby beardified structures pay zero density cost.

use std::sync::OnceLock;

use super::geom::BoundingBox;

pub const BEARD_KERNEL_RADIUS: i32 = 12;
const BEARD_KERNEL_SIZE: usize = 24;
const MAX_BURY_DISTANCE_SQ: f32 = 36.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TerrainAdjustment {
    #[default]
    None,
    Bury,
    BeardThin,
    BeardBox,
    Encapsulate,
}

impl TerrainAdjustment {
    pub fn from_name(s: &str) -> Self {
        match s {
            "bury" => Self::Bury,
            "beard_thin" => Self::BeardThin,
            "beard_box" => Self::BeardBox,
            "encapsulate" => Self::Encapsulate,
            _ => Self::None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rigid {
    pub bb: BoundingBox,
    pub adjustment: TerrainAdjustment,
    pub ground_level_delta: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JigsawJunction {
    pub source_x: i32,
    pub source_ground_y: i32,
    pub source_z: i32,
    pub delta_y: i32,
    pub dest_rigid: bool,
}

fn beard_kernel() -> &'static [f32; 13824] {
    static KERNEL: OnceLock<Box<[f32; 13824]>> = OnceLock::new();
    KERNEL.get_or_init(|| {
        let mut k = Box::new([0.0f32; 13824]);
        for zi in 0..BEARD_KERNEL_SIZE {
            let dz = zi as i32 - BEARD_KERNEL_RADIUS;
            for xi in 0..BEARD_KERNEL_SIZE {
                let dx = xi as i32 - BEARD_KERNEL_RADIUS;
                for yi in 0..BEARD_KERNEL_SIZE {
                    let dy = (yi as i32 - BEARD_KERNEL_RADIUS) as f64 + 0.5;
                    let dist_sq = (dx * dx) as f64 + dy * dy + (dz * dz) as f64;
                    k[zi * 576 + xi * 24 + yi] = (-dist_sq / 16.0).exp() as f32;
                }
            }
        }
        k
    })
}

/// Exact vanilla `Mth.fastInvSqrt(double)`.
#[inline]
fn fast_inv_sqrt(mut x: f64) -> f64 {
    let xhalf = 0.5 * x;
    let mut i = x.to_bits() as i64;
    i = 6910469410427058090i64.wrapping_sub(i >> 1);
    x = f64::from_bits(i as u64);
    x * (1.5 - xhalf * x * x)
}

#[inline]
fn bury_contribution(dx: f32, dy: f32, dz: f32) -> f32 {
    let d2 = dx * dx + dy * dy + dz * dz;
    if d2 >= MAX_BURY_DISTANCE_SQ {
        0.0
    } else {
        1.0 - d2.sqrt() / 6.0
    }
}

#[inline]
fn beard_contribution(kernel: &[f32; 13824], dx: i32, dy: i32, dz: i32, y_to_ground: i32) -> f32 {
    let xi = dx + BEARD_KERNEL_RADIUS;
    let yi = dy + BEARD_KERNEL_RADIUS;
    let zi = dz + BEARD_KERNEL_RADIUS;
    if (0..24).contains(&xi) && (0..24).contains(&yi) && (0..24).contains(&zi) {
        let dy_off = y_to_ground as f32 + 0.5;
        let dist_sq = (dx * dx) as f32 + dy_off * dy_off + (dz * dz) as f32;
        let value = -dy_off * (fast_inv_sqrt((dist_sq / 2.0) as f64) as f32) / 2.0;
        value * kernel[zi as usize * 576 + xi as usize * 24 + yi as usize]
    } else {
        0.0
    }
}

#[derive(Clone, Debug, Default)]
pub struct Beardifier {
    pub rigids: Vec<Rigid>,
    pub junctions: Vec<JigsawJunction>,
    pub affected_box: Option<BoundingBox>,
}

impl Beardifier {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn from_parts(rigids: Vec<Rigid>, junctions: Vec<JigsawJunction>) -> Self {
        let mut any: Option<BoundingBox> = None;
        for r in &rigids {
            match &mut any {
                Some(b) => b.encapsulate(r.bb),
                None => any = Some(r.bb),
            }
        }
        for j in &junctions {
            let jb = BoundingBox::from_pos((j.source_x, j.source_ground_y, j.source_z));
            match &mut any {
                Some(b) => b.encapsulate(jb),
                None => any = Some(jb),
            }
        }
        let affected_box = any.map(|b| b.inflated(24));
        Self { rigids, junctions, affected_box }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.affected_box.is_none()
    }

    #[inline]
    pub fn sample(&self, bx: i32, by: i32, bz: i32) -> f32 {
        let Some(ab) = self.affected_box else {
            return 0.0;
        };
        if !ab.is_inside((bx, by, bz)) {
            return 0.0;
        }
        self.sample_unchecked(bx, by, bz)
    }

    pub fn sample_unchecked(&self, bx: i32, by: i32, bz: i32) -> f32 {
        let kernel = beard_kernel();
        let mut noise = 0.0f32;
        for r in &self.rigids {
            let bb = r.bb;
            let dx = 0.max((bb.min_x - bx).max(bx - bb.max_x));
            let dz = 0.max((bb.min_z - bz).max(bz - bb.max_z));
            let ground_y = bb.min_y + r.ground_level_delta;
            let dy_ground = by - ground_y;
            match r.adjustment {
                TerrainAdjustment::None => {}
                TerrainAdjustment::Bury => {
                    noise += bury_contribution(dx as f32, dy_ground as f32 * 0.5, dz as f32);
                }
                TerrainAdjustment::BeardThin => {
                    noise += beard_contribution(kernel, dx, dy_ground, dz, dy_ground) * 0.8;
                }
                TerrainAdjustment::BeardBox => {
                    let dy = 0.max((ground_y - by).max(by - bb.max_y));
                    noise += beard_contribution(kernel, dx, dy, dz, dy_ground) * 0.8;
                }
                TerrainAdjustment::Encapsulate => {
                    let dy = 0.max((bb.min_y - by).max(by - bb.max_y));
                    noise += bury_contribution(dx as f32 * 0.5, dy as f32 * 0.5, dz as f32 * 0.5) * 0.8;
                }
            }
        }
        for j in &self.junctions {
            let dx = bx - j.source_x;
            let dy = by - j.source_ground_y;
            let dz = bz - j.source_z;
            noise += beard_contribution(kernel, dx, dy, dz, dy) * 0.4;
        }
        noise
    }
}

impl crate::overworld::DensityAdjuster for Beardifier {
    #[inline]
    fn affected_box(&self) -> Option<(i32, i32, i32, i32, i32, i32)> {
        self.affected_box.map(|b| (b.min_x, b.min_y, b.min_z, b.max_x, b.max_y, b.max_z))
    }

    #[inline]
    fn sample(&self, x: i32, y: i32, z: i32) -> f32 {
        Beardifier::sample(self, x, y, z)
    }
}

impl crate::density::tree::BeardifierSampler for Beardifier {
    #[inline]
    fn sample(&self, x: i32, y: i32, z: i32) -> f32 {
        Beardifier::sample(self, x, y, z)
    }
}
