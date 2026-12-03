//! Compiled density tree. Every node has two evaluators that mirror the vanilla 26.3 sampler
//! classes: `value` (`DensitySampler.sampleValue`, one block) and `volume` (`sampleVolume`, a whole
//! `DensityVolume` into a flat buffer). The two paths are NOT interchangeable in vanilla: they
//! differ in signed zero (`MulSampler`/`DivSampler` short-circuit in `sampleValue`), in the
//! Perlin/Smeared gradient summation order, in `Interpolated` corner evaluation, and in
//! `ShiftB`/`NoiseFunction` amplitude placement. Each node keeps the branch of its Java class.

use crate::blending::Blender;
use crate::density::spline::{self, Sp};
use crate::volume::Vol;
use crate::mth::{clamp_f32, java_max, java_min, java_signum, lerp, lerp3};
use crate::noise::{NoiseStack, SimplexNoise};
use std::sync::Arc;

/// Dynamic terrain-adaptation sampler for the `minecraft:beardifier` density node.
pub trait BeardifierSampler: Send + Sync {
    fn sample(&self, x: i32, y: i32, z: i32) -> f32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Abs,
    Square,
    Cube,
    Sqrt,
    HalfNegative,
    QuarterNegative,
    Reciprocal,
    Negate,
    Squeeze,
    Log,
    Sign,
}

/// `DistanceMetric` (`levelgen/densityfunction/DistanceMetric.java`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DistanceMetric {
    Euclidean,
    EuclideanSquared,
    Manhattan,
    Chebyshev,
}

impl DistanceMetric {
    #[inline]
    pub fn compute(self, dx: f32, dy: f32, dz: f32) -> f32 {
        match self {
            DistanceMetric::Euclidean => (dx * dx + dy * dy + dz * dz).sqrt(),
            DistanceMetric::EuclideanSquared => dx * dx + dy * dy + dz * dz,
            DistanceMetric::Manhattan => dx.abs() + dy.abs() + dz.abs(),
            DistanceMetric::Chebyshev => dx.abs().max(dy.abs()).max(dz.abs()),
        }
    }
}

/// `RoundFunction.Type` (`levelgen/densityfunction/op/RoundFunction.java`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoundOp {
    Floor,
    Round,
    Ceil,
    Truncate,
}

impl RoundOp {
    #[inline]
    pub fn apply(self, v: f32) -> f32 {
        match self {
            RoundOp::Floor => v.floor(),
            // Java Math.round(float): floor(v + 0.5) clamped to i32, NaN -> 0.
            RoundOp::Round => {
                if v.is_nan() {
                    0.0
                } else if v >= i32::MAX as f32 {
                    i32::MAX as f32
                } else if v <= i32::MIN as f32 {
                    i32::MIN as f32
                } else {
                    (v as f64 + 0.5).floor() as i32 as f32
                }
            }
            RoundOp::Ceil => v.ceil(),
            RoundOp::Truncate => {
                if v > 0.0 {
                    v.floor()
                } else {
                    v.ceil()
                }
            }
        }
    }
}

/// `EndIslandFunction.getHeightValue` (`levelgen/densityfunction/generator/EndIslandFunction.java`).
#[inline]
fn end_island_height(noise: &SimplexNoise, section_x: i32, section_z: i32) -> f32 {
    let chunk_x = section_x / 2;
    let chunk_z = section_z / 2;
    let sub_x = section_x % 2;
    let sub_z = section_z % 2;
    let mut doffs = -100.0_f32;
    for xo in -12..=12 {
        for zo in -12..=12 {
            let total_x = (chunk_x + xo) as i64;
            let total_z = (chunk_z + zo) as i64;
            if total_x * total_x + total_z * total_z > 4096
                && noise.get_value_2d(total_x as f64, total_z as f64) < -0.9
            {
                let island_size =
                    ((total_x as f32).abs() * 3439.0 + (total_z as f32).abs() * 147.0) % 13.0 + 9.0;
                let xd = (sub_x - xo * 2) as f32;
                let zd = (sub_z - zo * 2) as f32;
                let new_doffs = clamp_f32(100.0 - (xd * xd + zd * zd).sqrt() * island_size, -100.0, 80.0);
                doffs = java_max(doffs, new_doffs);
            }
        }
    }
    doffs
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tiling {
    ClampToEdge,
    Repeat,
    MirroredRepeat,
}

#[derive(Clone, Debug)]
pub struct InterpInfo {
    pub input: u32,
    pub cell_xz: i32,
    pub cell_y: i32,
    /// `1.0F / cellSizeXz`.
    pub inv_xz: f32,
    /// `1.0F / cellSizeY`.
    pub inv_y: f32,
}

#[derive(Clone, Debug)]
pub enum Node {
    Const(f32),
    /// A constant that Java does not recognise as `ConstantFunction` (blend_alpha, blend_offset,
    /// beardifier fall back to a context-bound sampler). Keeps the generic (non-specialised) path.
    Opaque(f32),
    /// `BlendDensityFunction` without a blender: returns the input unchanged, but is not a constant.
    Passthrough(u32),
    /// `AddSampler`: `left + right`.
    Add(u32, u32),
    /// `ConstAddSampler`: `child + c`.
    AddC(u32, f32),
    /// `SubSampler`: `left - right`.
    Sub(u32, u32),
    /// `ConstSubSampler`: `c - child`.
    SubC(f32, u32),
    /// `MulSampler`: value path returns 0 when left == 0.
    Mul(u32, u32),
    /// `ConstMulSampler`: `child * c` (also used for `div` by a constant, with `1/c`).
    MulC(u32, f32),
    /// `DivSampler`: value path returns 0 when left == 0.
    Div(u32, u32),
    /// `ConstDivSampler`: `c / child`.
    DivC(f32, u32),
    /// `MinSampler(left, right, rightMin)`.
    Min(u32, u32, f32),
    /// `MaxSampler(left, right, rightMax)`.
    Max(u32, u32, f32),
    MinC(u32, f32),
    MaxC(u32, f32),
    Unary(UnaryOp, u32),
    Clamp(u32, f32, f32),
    Lerp(u32, u32, u32),
    RangeChoice {
        input: u32,
        min: f32,
        max: f32,
        in_range: u32,
        out_range: u32,
    },
    IntervalSelect {
        input: u32,
        thresholds: Vec<f32>,
        children: Vec<u32>,
    },
    Spline {
        coords: Vec<u32>,
        sp: Sp,
    },
    /// `NoiseFunction.Sampler` (no shifts).
    NoiseSample {
        noise: usize,
        xz: f64,
        y: f64,
    },
    /// `NoiseFunction.ShiftedXzSampler`.
    ShiftedXz {
        shift_x: u32,
        shift_z: u32,
        noise: usize,
        xz: f64,
        y: f64,
    },
    /// `NoiseFunction.ShiftedXyzSampler`.
    ShiftedXyz {
        shift_x: u32,
        shift_y: u32,
        shift_z: u32,
        noise: usize,
        xz: f64,
        y: f64,
    },
    /// `ShiftNoiseFunction.ShiftB` sampler (transposed 2D noise, times 4).
    ShiftB {
        noise: usize,
    },
    Gradient {
        axis: Axis,
        tiling: Tiling,
        from_coord: i32,
        min_coord: i32,
        max_coord: i32,
        coord_range: i32,
        from_value: f32,
        factor: f32,
    },
    Interpolated(InterpInfo),
    /// `FindTopSurfaceFunction` wrapped in `SliceFunction.YSampler(…, 0)`.
    FindTopSurface {
        density: u32,
        upper: u32,
        lower: i32,
        cell_height: i32,
    },
    Cache {
        id: usize,
        input: u32,
    },
    /// `EndIslandFunction` (`minecraft:end_outer_islands`).
    EndOuterIslands(Box<SimplexNoise>),
    /// `DistanceToPointFunction` (`minecraft:distance_to_point`).
    DistanceToPoint {
        x: i32,
        y: i32,
        z: i32,
        metric: DistanceMetric,
    },
    /// `PowFunction.Sampler` (`minecraft:pow`).
    Pow(u32, u32),
    /// `PowFunction.ConstBaseSampler`.
    PowConstBase(f64, u32),
    /// `PowFunction.ConstExponentSampler`.
    PowConstExp(u32, f64),
    /// `SliceFunction.{X,Y,Z}Sampler` (`minecraft:slice`).
    Slice {
        axis: Axis,
        coord: i32,
        input: u32,
    },
    /// `SliceFunction.XzSampler`: fused X+Z slice.
    SliceXz {
        x: i32,
        z: i32,
        input: u32,
    },
    /// `RoundFunction.IntegerMultipleSampler` (`floor`/`round`/`ceil`/`truncate` with multiple=1).
    RoundInt(RoundOp, u32),
    /// `RoundFunction.Sampler`.
    Round(RoundOp, u32, u32),
    /// `minecraft:blend_alpha` (`Blender.blendOffsetAndFactor(x, z).alpha()`, default `1.0`).
    BlendAlpha,
    /// `minecraft:blend_offset` (`Blender.blendOffsetAndFactor(x, z).blendingOffset()`, default `0.0`).
    BlendOffset,
    /// `minecraft:blend_density` (`Blender.blendDensity(x, y, z, input)`, passthrough when no blender).
    BlendDensity(u32),
    /// `minecraft:beardifier` (structure terrain adaptation, default `0.0`).
    Beardifier,
}

/// `SamplerContext` cache cell (`CacheCell`).
#[derive(Clone, Debug)]
struct CacheCell {
    volume: Option<Vol>,
    buffer: Vec<f32>,
    value_key: i64,
    value: f32,
}

/// `SamplerContext`. `cells == None` is `EMPTY_UNCACHED`: cache nodes pass through.
pub struct Ctx {
    cells: Option<Vec<CacheCell>>,
    pool: Vec<Vec<f32>>,
    blender: Option<Arc<Blender>>,
    beardifier: Option<Arc<dyn BeardifierSampler>>,
}

impl Ctx {
    pub fn uncached() -> Self {
        Self { cells: None, pool: Vec::new(), blender: None, beardifier: None }
    }

    pub fn cached(cache_count: usize) -> Self {
        Self {
            cells: Some(
                (0..cache_count)
                    .map(|_| CacheCell {
                        volume: None,
                        buffer: Vec::new(),
                        value_key: 0,
                        value: f32::NAN,
                    })
                    .collect(),
            ),
            pool: Vec::with_capacity(16),
            blender: None,
            beardifier: None,
        }
    }

    /// Attaches a chunk-boundary `Blender` and/or `BeardifierSampler` for this chunk evaluation,
    /// invalidating cached density cells so blended values are freshly computed.
    pub fn attach_samplers(
        &mut self,
        blender: Option<Arc<Blender>>,
        beardifier: Option<Arc<dyn BeardifierSampler>>,
    ) {
        self.reset();
        self.blender = blender;
        self.beardifier = beardifier;
    }

    #[inline]
    fn is_plain(&self) -> bool {
        self.blender.is_none() && self.beardifier.is_none()
    }

    #[inline]
    fn blend_alpha_at(&self, x: i32, z: i32) -> f32 {
        match &self.blender {
            Some(b) => b.blend_offset_and_factor(x, z).alpha as f32,
            None => 1.0,
        }
    }

    #[inline]
    fn blend_offset_at(&self, x: i32, z: i32) -> f32 {
        match &self.blender {
            Some(b) => b.blend_offset_and_factor(x, z).blending_offset as f32,
            None => 0.0,
        }
    }

    #[inline]
    fn blend_density_at(&self, x: i32, y: i32, z: i32, density: f32) -> f32 {
        match &self.blender {
            Some(b) => b.blend_density(x, y, z, density as f64) as f32,
            None => density,
        }
    }

    #[inline]
    fn beardifier_at(&self, x: i32, y: i32, z: i32) -> f32 {
        match &self.beardifier {
            Some(adj) => adj.sample(x, y, z),
            None => 0.0,
        }
    }

    fn fill_blend_alpha(&self, vol: &Vol, out: &mut [f32]) {
        match &self.blender {
            None => out.fill(1.0),
            Some(b) => {
                for z in 0..vol.sz {
                    let bz = vol.block_z(z);
                    for x in 0..vol.sx {
                        let bx = vol.block_x(x);
                        let a = b.blend_offset_and_factor(bx, bz).alpha as f32;
                        let base = vol.index(x, 0, z);
                        out[base..base + vol.sy as usize].fill(a);
                    }
                }
            }
        }
    }

    fn fill_blend_offset(&self, vol: &Vol, out: &mut [f32]) {
        match &self.blender {
            None => out.fill(0.0),
            Some(b) => {
                for z in 0..vol.sz {
                    let bz = vol.block_z(z);
                    for x in 0..vol.sx {
                        let bx = vol.block_x(x);
                        let off = b.blend_offset_and_factor(bx, bz).blending_offset as f32;
                        let base = vol.index(x, 0, z);
                        out[base..base + vol.sy as usize].fill(off);
                    }
                }
            }
        }
    }

    fn apply_blend_density(&self, vol: &Vol, out: &mut [f32]) {
        let Some(b) = &self.blender else { return };
        for z in 0..vol.sz {
            let bz = vol.block_z(z);
            for x in 0..vol.sx {
                let bx = vol.block_x(x);
                let base = vol.index(x, 0, z);
                for y in 0..vol.sy {
                    let idx = base + y as usize;
                    out[idx] = b.blend_density(bx, vol.block_y(y), bz, out[idx] as f64) as f32;
                }
            }
        }
    }

    fn fill_beardifier(&self, vol: &Vol, out: &mut [f32]) {
        match &self.beardifier {
            None => out.fill(0.0),
            Some(adj) => {
                for z in 0..vol.sz {
                    let bz = vol.block_z(z);
                    for x in 0..vol.sx {
                        let bx = vol.block_x(x);
                        let base = vol.index(x, 0, z);
                        for y in 0..vol.sy {
                            out[base + y as usize] = adj.sample(bx, vol.block_y(y), bz);
                        }
                    }
                }
            }
        }
    }

    fn fill_blend_alpha_masked<const BITMASK: bool>(&self, vol: &Vol, mask: &[u8], arg: u8, out: &mut [f32]) {
        #[inline]
        fn m_match<const BITMASK: bool>(m: u8, arg: u8) -> bool {
            if BITMASK { (m & arg) != 0 } else { m == arg }
        }
        match &self.blender {
            None => {
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m_match::<BITMASK>(m, arg) { *o = 1.0; }
                }
            }
            Some(b) => {
                for z in 0..vol.sz {
                    let bz = vol.block_z(z);
                    for x in 0..vol.sx {
                        let bx = vol.block_x(x);
                        let base = vol.index(x, 0, z);
                        let a = b.blend_offset_and_factor(bx, bz).alpha as f32;
                        for y in 0..vol.sy as usize {
                            if m_match::<BITMASK>(mask[base + y], arg) { out[base + y] = a; }
                        }
                    }
                }
            }
        }
    }

    fn fill_blend_offset_masked<const BITMASK: bool>(&self, vol: &Vol, mask: &[u8], arg: u8, out: &mut [f32]) {
        #[inline]
        fn m_match<const BITMASK: bool>(m: u8, arg: u8) -> bool {
            if BITMASK { (m & arg) != 0 } else { m == arg }
        }
        match &self.blender {
            None => {
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m_match::<BITMASK>(m, arg) { *o = 0.0; }
                }
            }
            Some(b) => {
                for z in 0..vol.sz {
                    let bz = vol.block_z(z);
                    for x in 0..vol.sx {
                        let bx = vol.block_x(x);
                        let base = vol.index(x, 0, z);
                        let off = b.blend_offset_and_factor(bx, bz).blending_offset as f32;
                        for y in 0..vol.sy as usize {
                            if m_match::<BITMASK>(mask[base + y], arg) { out[base + y] = off; }
                        }
                    }
                }
            }
        }
    }

    fn apply_blend_density_masked<const BITMASK: bool>(&self, vol: &Vol, mask: &[u8], arg: u8, out: &mut [f32]) {
        #[inline]
        fn m_match<const BITMASK: bool>(m: u8, arg: u8) -> bool {
            if BITMASK { (m & arg) != 0 } else { m == arg }
        }
        let Some(b) = &self.blender else { return };
        for z in 0..vol.sz {
            let bz = vol.block_z(z);
            for x in 0..vol.sx {
                let bx = vol.block_x(x);
                let base = vol.index(x, 0, z);
                for y in 0..vol.sy {
                    let idx = base + y as usize;
                    if m_match::<BITMASK>(mask[idx], arg) {
                        out[idx] = b.blend_density(bx, vol.block_y(y), bz, out[idx] as f64) as f32;
                    }
                }
            }
        }
    }

    fn fill_beardifier_masked<const BITMASK: bool>(&self, vol: &Vol, mask: &[u8], arg: u8, out: &mut [f32]) {
        #[inline]
        fn m_match<const BITMASK: bool>(m: u8, arg: u8) -> bool {
            if BITMASK { (m & arg) != 0 } else { m == arg }
        }
        match &self.beardifier {
            None => {
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m_match::<BITMASK>(m, arg) { *o = 0.0; }
                }
            }
            Some(adj) => {
                for z in 0..vol.sz {
                    let bz = vol.block_z(z);
                    for x in 0..vol.sx {
                        let bx = vol.block_x(x);
                        let base = vol.index(x, 0, z);
                        for y in 0..vol.sy {
                            let idx = base + y as usize;
                            if m_match::<BITMASK>(mask[idx], arg) {
                                out[idx] = adj.sample(bx, vol.block_y(y), bz);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Clear cached keys/volumes while keeping backing buffer capacities and the scratch pool warm.
    pub fn reset(&mut self) {
        self.blender = None;
        self.beardifier = None;
        if let Some(cells) = &mut self.cells {
            for cell in cells {
                cell.volume = None;
                cell.value_key = 0;
                cell.value = f32::NAN;
            }
        }
    }

    /// Rent a scratch buffer of exact length `len` from the pool.
    #[inline]
    pub fn take_buf(&mut self, len: usize) -> Vec<f32> {
        match self.pool.pop() {
            Some(mut b) => {
                b.resize(len, 0.0);
                b
            }
            None => vec![0f32; len],
        }
    }

    /// Return a scratch buffer to the pool for reuse.
    #[inline]
    pub fn put_buf(&mut self, b: Vec<f32>) {
        if self.pool.len() < 32 {
            self.pool.push(b);
        }
    }
}

/// `BlockPos.asLong`.
fn block_key(x: i32, y: i32, z: i32) -> i64 {
    ((x as i64 & 0x3FF_FFFF) << 38) | ((z as i64 & 0x3FF_FFFF) << 12) | (y as i64 & 0xFFF)
}

/// `Mth.clamp(int, int, int)`.
#[inline]
fn clamp_i(v: i32, min: i32, max: i32) -> i32 {
    v.max(min).min(max)
}

/// `IntervalSelectFunction.selectSamplerIndex`.
#[inline]
fn select_index(thresholds: &[f32], count: usize, input: f32) -> usize {
    for (i, t) in thresholds.iter().enumerate() {
        if input < *t {
            return i;
        }
    }
    count - 1
}

impl UnaryOp {
    #[inline]
    fn apply(self, v: f32) -> f32 {
        match self {
            UnaryOp::Abs => v.abs(),
            UnaryOp::Square => v * v,
            UnaryOp::Cube => v * v * v,
            UnaryOp::Sqrt => v.sqrt(),
            UnaryOp::HalfNegative => {
                if v > 0.0 {
                    v
                } else {
                    v * 0.5
                }
            }
            UnaryOp::QuarterNegative => {
                if v > 0.0 {
                    v
                } else {
                    v * 0.25
                }
            }
            UnaryOp::Reciprocal => 1.0 / v,
            UnaryOp::Negate => -v,
            UnaryOp::Squeeze => {
                let c = clamp_f32(v, -1.0, 1.0);
                c / 2.0 - (c * c * c) / 24.0
            }
            UnaryOp::Log => (v as f64).ln() as f32,
            UnaryOp::Sign => java_signum(v),
        }
    }
}

/// A compiled tree plus its noise instances.
pub struct Tree {
    pub nodes: Vec<Node>,
    pub noises: Vec<NoiseStack>,
    pub cache_count: usize,
    y_free: Vec<bool>,
    cache_y_free: Vec<bool>,
    bounds: Vec<(f32, f32)>,
    cost: Vec<u32>,
    supports_masked: Vec<bool>,
}

impl Tree {
    pub fn new(mut nodes: Vec<Node>, noises: Vec<NoiseStack>, cache_count: usize) -> Self {
        let mut bounds = vec![None; nodes.len()];
        for i in 0..nodes.len() {
            Self::compute_bounds(&nodes, &noises, i as u32, &mut bounds);
        }
        let bounds_vec: Vec<(f32, f32)> = bounds
            .iter()
            .map(|b| b.unwrap_or((f32::NEG_INFINITY, f32::INFINITY)))
            .collect();
        for node in &mut nodes {
            match node {
                Node::Min(_, b, right_min) => {
                    let (b_lo, _) = bounds_vec[*b as usize];
                    if b_lo.is_finite() {
                        *right_min = b_lo - (b_lo.abs() * 1e-4 + 1e-4);
                    }
                }
                Node::Max(_, b, right_max) => {
                    let (_, b_hi) = bounds_vec[*b as usize];
                    if b_hi.is_finite() {
                        *right_max = b_hi + (b_hi.abs() * 1e-4 + 1e-4);
                    }
                }
                _ => {}
            }
        }
        let mut y_free = vec![false; nodes.len()];
        let mut memo = vec![None; nodes.len()];
        for i in 0..nodes.len() {
            y_free[i] = Self::compute_y_free(&nodes, i as u32, &mut memo);
        }
        let mut cache_y_free = vec![false; cache_count];
        for (i, node) in nodes.iter().enumerate() {
            if let Node::Cache { id, .. } = node {
                if *id < cache_count {
                    cache_y_free[*id] = y_free[i];
                }
            }
        }
        let mut cost = vec![0u32; nodes.len()];
        let mut cost_memo = vec![None; nodes.len()];
        for i in 0..nodes.len() {
            cost[i] = Self::compute_cost(&nodes, &noises, &y_free, i as u32, &mut cost_memo);
        }
        let mut supports_masked = vec![false; nodes.len()];
        let mut masked_memo = vec![None; nodes.len()];
        for i in 0..nodes.len() {
            supports_masked[i] = Self::compute_supports_masked(&nodes, i as u32, &mut masked_memo);
        }
        Self {
            nodes,
            noises,
            cache_count,
            y_free,
            cache_y_free,
            bounds: bounds_vec,
            cost,
            supports_masked,
        }
    }

    fn compute_bounds(
        nodes: &[Node],
        noises: &[NoiseStack],
        id: u32,
        memo: &mut [Option<(f32, f32)>],
    ) -> (f32, f32) {
        if let Some(v) = memo[id as usize] {
            return v;
        }
        const UNBOUNDED: (f32, f32) = (f32::NEG_INFINITY, f32::INFINITY);
        let finite_pair = |lo: f32, hi: f32| {
            if lo.is_finite() && hi.is_finite() {
                (lo.min(hi), lo.max(hi))
            } else {
                UNBOUNDED
            }
        };
        let b = match &nodes[id as usize] {
            Node::Const(c) | Node::Opaque(c) => finite_pair(*c, *c),
            Node::BlendAlpha => (0.0, 1.0),
            Node::BlendOffset => (-1.0, 1.0),
            Node::BlendDensity(_) | Node::Beardifier => UNBOUNDED,
            Node::Passthrough(a) | Node::Cache { input: a, .. } => {
                Self::compute_bounds(nodes, noises, *a, memo)
            }
            Node::Interpolated(info) => {
                let (lo, hi) = Self::compute_bounds(nodes, noises, info.input, memo);
                if lo.is_finite() && hi.is_finite() {
                    let margin = lo.abs().max(hi.abs()) * 1e-5 + 1e-6;
                    (lo - margin, hi + margin)
                } else {
                    UNBOUNDED
                }
            }
            Node::AddC(a, c) => {
                let (lo, hi) = Self::compute_bounds(nodes, noises, *a, memo);
                finite_pair(lo + c, hi + c)
            }
            Node::SubC(c, r) => {
                let (r_lo, r_hi) = Self::compute_bounds(nodes, noises, *r, memo);
                finite_pair(c - r_hi, c - r_lo)
            }
            Node::MulC(a, c) => {
                let (lo, hi) = Self::compute_bounds(nodes, noises, *a, memo);
                finite_pair(lo * c, hi * c)
            }
            Node::DivC(c, r) => {
                let (r_lo, r_hi) = Self::compute_bounds(nodes, noises, *r, memo);
                if (r_lo > 0.0 || r_hi < 0.0) && c.is_finite() {
                    finite_pair(c / r_lo, c / r_hi)
                } else {
                    UNBOUNDED
                }
            }
            Node::Add(a, b) => {
                let (a_lo, a_hi) = Self::compute_bounds(nodes, noises, *a, memo);
                let (b_lo, b_hi) = Self::compute_bounds(nodes, noises, *b, memo);
                finite_pair(a_lo + b_lo, a_hi + b_hi)
            }
            Node::Sub(a, b) => {
                let (a_lo, a_hi) = Self::compute_bounds(nodes, noises, *a, memo);
                let (b_lo, b_hi) = Self::compute_bounds(nodes, noises, *b, memo);
                finite_pair(a_lo - b_hi, a_hi - b_lo)
            }
            Node::Mul(a, b) => {
                let (a_lo, a_hi) = Self::compute_bounds(nodes, noises, *a, memo);
                let (b_lo, b_hi) = Self::compute_bounds(nodes, noises, *b, memo);
                if a_lo.is_finite() && a_hi.is_finite() && b_lo.is_finite() && b_hi.is_finite() {
                    let p0 = a_lo * b_lo;
                    let p1 = a_lo * b_hi;
                    let p2 = a_hi * b_lo;
                    let p3 = a_hi * b_hi;
                    if p0.is_finite() && p1.is_finite() && p2.is_finite() && p3.is_finite() {
                        (p0.min(p1).min(p2).min(p3), p0.max(p1).max(p2).max(p3))
                    } else {
                        UNBOUNDED
                    }
                } else {
                    UNBOUNDED
                }
            }
            Node::Div(_, _) => UNBOUNDED,
            Node::MinC(a, c) => {
                let (lo, hi) = Self::compute_bounds(nodes, noises, *a, memo);
                if c.is_finite() {
                    (lo.min(*c), if hi.is_finite() { hi.min(*c) } else { *c })
                } else {
                    UNBOUNDED
                }
            }
            Node::MaxC(a, c) => {
                let (lo, hi) = Self::compute_bounds(nodes, noises, *a, memo);
                if c.is_finite() {
                    (if lo.is_finite() { lo.max(*c) } else { *c }, hi.max(*c))
                } else {
                    UNBOUNDED
                }
            }
            Node::Min(a, b, _) => {
                let (a_lo, a_hi) = Self::compute_bounds(nodes, noises, *a, memo);
                let (b_lo, b_hi) = Self::compute_bounds(nodes, noises, *b, memo);
                let hi = match (a_hi.is_finite(), b_hi.is_finite()) {
                    (true, true) => a_hi.min(b_hi),
                    (true, false) => a_hi,
                    (false, true) => b_hi,
                    (false, false) => f32::INFINITY,
                };
                (a_lo.min(b_lo), hi)
            }
            Node::Max(a, b, _) => {
                let (a_lo, a_hi) = Self::compute_bounds(nodes, noises, *a, memo);
                let (b_lo, b_hi) = Self::compute_bounds(nodes, noises, *b, memo);
                let lo = match (a_lo.is_finite(), b_lo.is_finite()) {
                    (true, true) => a_lo.max(b_lo),
                    (true, false) => a_lo,
                    (false, true) => b_lo,
                    (false, false) => f32::NEG_INFINITY,
                };
                (lo, a_hi.max(b_hi))
            }
            Node::Clamp(a, min, max) => {
                let (a_lo, a_hi) = Self::compute_bounds(nodes, noises, *a, memo);
                if min.is_finite() && max.is_finite() {
                    let lo = if a_lo.is_finite() { a_lo.max(*min).min(*max) } else { *min };
                    let hi = if a_hi.is_finite() { a_hi.min(*max).max(*min) } else { *max };
                    finite_pair(lo, hi)
                } else {
                    UNBOUNDED
                }
            }
            Node::Unary(op, a) => {
                let (a_lo, a_hi) = Self::compute_bounds(nodes, noises, *a, memo);
                match op {
                    UnaryOp::Abs => {
                        if a_lo >= 0.0 {
                            (a_lo, a_hi)
                        } else if a_hi <= 0.0 {
                            (-a_hi, -a_lo)
                        } else {
                            (0.0, (-a_lo).max(a_hi))
                        }
                    }
                    UnaryOp::Square => {
                        if a_lo.is_finite() && a_hi.is_finite() {
                            if a_lo >= 0.0 {
                                finite_pair(a_lo * a_lo, a_hi * a_hi)
                            } else if a_hi <= 0.0 {
                                finite_pair(a_hi * a_hi, a_lo * a_lo)
                            } else {
                                finite_pair(0.0, (a_lo * a_lo).max(a_hi * a_hi))
                            }
                        } else {
                            (0.0, f32::INFINITY)
                        }
                    }
                    UnaryOp::Cube => finite_pair(a_lo * a_lo * a_lo, a_hi * a_hi * a_hi),
                    UnaryOp::Sqrt => {
                        if a_lo >= 0.0 {
                            (a_lo.sqrt(), a_hi.sqrt())
                        } else {
                            UNBOUNDED
                        }
                    }
                    UnaryOp::HalfNegative | UnaryOp::QuarterNegative => {
                        if a_lo.is_finite() && a_hi.is_finite() {
                            finite_pair(op.apply(a_lo), op.apply(a_hi))
                        } else {
                            UNBOUNDED
                        }
                    }
                    UnaryOp::Squeeze => {
                        if a_lo.is_finite() && a_hi.is_finite() {
                            finite_pair(op.apply(a_lo), op.apply(a_hi))
                        } else {
                            (-0.5, 0.5)
                        }
                    }
                    UnaryOp::Sign => (-1.0, 1.0),
                    UnaryOp::Log => UNBOUNDED,
                    UnaryOp::Negate => (-a_hi, -a_lo),
                    UnaryOp::Reciprocal => UNBOUNDED,
                }
            }
            Node::Lerp(alpha, first, second) => {
                let (al_lo, al_hi) = Self::compute_bounds(nodes, noises, *alpha, memo);
                let (f_lo, f_hi) = Self::compute_bounds(nodes, noises, *first, memo);
                let (s_lo, s_hi) = Self::compute_bounds(nodes, noises, *second, memo);
                if al_lo >= 0.0 && al_hi <= 1.0 {
                    (f_lo.min(s_lo), f_hi.max(s_hi))
                } else {
                    UNBOUNDED
                }
            }
            Node::RangeChoice { in_range, out_range, .. } => {
                let (i_lo, i_hi) = Self::compute_bounds(nodes, noises, *in_range, memo);
                let (o_lo, o_hi) = Self::compute_bounds(nodes, noises, *out_range, memo);
                (i_lo.min(o_lo), i_hi.max(o_hi))
            }
            Node::IntervalSelect { children, .. } => {
                let mut lo = f32::INFINITY;
                let mut hi = f32::NEG_INFINITY;
                for &c in children {
                    let (c_lo, c_hi) = Self::compute_bounds(nodes, noises, c, memo);
                    lo = lo.min(c_lo);
                    hi = hi.max(c_hi);
                }
                if children.is_empty() {
                    UNBOUNDED
                } else {
                    (lo, hi)
                }
            }
            Node::NoiseSample { noise, .. }
            | Node::ShiftedXz { noise, .. }
            | Node::ShiftedXyz { noise, .. } => {
                let m = noises[*noise].max_abs_bound();
                (-m, m)
            }
            Node::ShiftB { noise } => {
                let m = noises[*noise].max_abs_bound() * 4.0;
                (-m, m)
            }
            Node::Gradient {
                tiling,
                from_coord,
                min_coord,
                max_coord,
                coord_range,
                from_value,
                factor,
                ..
            } => match tiling {
                Tiling::ClampToEdge => {
                    let v0 = from_value + (*min_coord - *from_coord) as f32 * factor;
                    let v1 = from_value + (*max_coord - *from_coord) as f32 * factor;
                    finite_pair(v0, v1)
                }
                Tiling::Repeat | Tiling::MirroredRepeat => {
                    let v0 = *from_value;
                    let v1 = from_value + (*coord_range as f32) * factor;
                    finite_pair(v0, v1)
                }
            },
            Node::EndOuterIslands(_) => (-0.84375, 0.5625),
            Node::Slice { input, .. } | Node::SliceXz { input, .. } => {
                Self::compute_bounds(nodes, noises, *input, memo)
            }
            Node::DistanceToPoint { .. }
            | Node::Pow(_, _)
            | Node::PowConstBase(_, _)
            | Node::PowConstExp(_, _)
            | Node::RoundInt(_, _)
            | Node::Round(_, _, _)
            | Node::Spline { .. }
            | Node::FindTopSurface { .. } => UNBOUNDED,
        };
        memo[id as usize] = Some(b);
        b
    }

    #[inline]
    fn const_val(&self, id: u32) -> Option<f32> {
        match self.nodes[id as usize] {
            Node::Const(c) | Node::Opaque(c) => Some(c),
            _ => None,
        }
    }

    fn compute_y_free(nodes: &[Node], id: u32, memo: &mut [Option<bool>]) -> bool {
        if let Some(v) = memo[id as usize] {
            return v;
        }
        let all = |ids: &[u32], memo: &mut [Option<bool>]| {
            ids.iter().all(|&c| Self::compute_y_free(nodes, c, memo))
        };
        let v = match &nodes[id as usize] {
            Node::Const(_) | Node::Opaque(_) | Node::ShiftB { .. } | Node::BlendAlpha | Node::BlendOffset => true,
            Node::BlendDensity(_) | Node::Beardifier => false,
            Node::Passthrough(a)
            | Node::AddC(a, _)
            | Node::SubC(_, a)
            | Node::MulC(a, _)
            | Node::DivC(_, a)
            | Node::MinC(a, _)
            | Node::MaxC(a, _)
            | Node::Unary(_, a)
            | Node::Clamp(a, _, _) => all(&[*a], memo),
            Node::Add(a, b)
            | Node::Sub(a, b)
            | Node::Mul(a, b)
            | Node::Div(a, b)
            | Node::Min(a, b, _)
            | Node::Max(a, b, _) => all(&[*a, *b], memo),
            Node::Lerp(a, b, c) => all(&[*a, *b, *c], memo),
            Node::RangeChoice { input, in_range, out_range, .. } => all(&[*input, *in_range, *out_range], memo),
            Node::IntervalSelect { input, children, .. } => all(&[*input], memo) && all(children, memo),
            Node::Spline { coords, .. } => all(coords, memo),
            Node::NoiseSample { y, .. } => *y == 0.0,
            Node::ShiftedXz { shift_x, shift_z, y, .. } => *y == 0.0 && all(&[*shift_x, *shift_z], memo),
            Node::ShiftedXyz { .. } | Node::Interpolated(_) | Node::FindTopSurface { .. } => false,
            Node::Gradient { axis, .. } => *axis != Axis::Y,
            Node::Cache { input, .. } => all(&[*input], memo),
            Node::EndOuterIslands(_) => true,
            Node::DistanceToPoint { .. } => false,
            Node::Pow(a, b) | Node::Round(_, a, b) => all(&[*a, *b], memo),
            Node::PowConstBase(_, a) | Node::PowConstExp(a, _) | Node::RoundInt(_, a) => {
                all(&[*a], memo)
            }
            Node::Slice { axis: Axis::Y, .. } => true,
            Node::Slice { input, .. } | Node::SliceXz { input, .. } => all(&[*input], memo),
        };
        memo[id as usize] = Some(v);
        v
    }

    fn compute_cost(
        nodes: &[Node],
        noises: &[NoiseStack],
        y_free: &[bool],
        id: u32,
        memo: &mut [Option<u32>],
    ) -> u32 {
        if let Some(v) = memo[id as usize] {
            return v;
        }
        let c = match &nodes[id as usize] {
            Node::Const(_) | Node::Opaque(_) | Node::Gradient { .. } | Node::BlendAlpha | Node::BlendOffset | Node::Beardifier => 1,
            Node::NoiseSample { noise, .. } | Node::ShiftB { noise } => {
                (noises[*noise].layer_count() as u32).max(1).saturating_mul(16)
            }
            Node::Cache { id: _, input } => {
                if y_free[id as usize] {
                    1
                } else {
                    Self::compute_cost(nodes, noises, y_free, *input, memo).min(8)
                }
            }
            Node::Passthrough(a)
            | Node::BlendDensity(a)
            | Node::AddC(a, _)
            | Node::SubC(_, a)
            | Node::MulC(a, _)
            | Node::DivC(_, a)
            | Node::MinC(a, _)
            | Node::MaxC(a, _)
            | Node::Unary(_, a)
            | Node::Clamp(a, _, _) => Self::compute_cost(nodes, noises, y_free, *a, memo).saturating_add(1),
            Node::Add(a, b)
            | Node::Sub(a, b)
            | Node::Mul(a, b)
            | Node::Div(a, b)
            | Node::Min(a, b, _)
            | Node::Max(a, b, _) => Self::compute_cost(nodes, noises, y_free, *a, memo)
                .saturating_add(Self::compute_cost(nodes, noises, y_free, *b, memo))
                .saturating_add(1),
            Node::Lerp(a, b, c) => Self::compute_cost(nodes, noises, y_free, *a, memo)
                .saturating_add(Self::compute_cost(nodes, noises, y_free, *b, memo))
                .saturating_add(Self::compute_cost(nodes, noises, y_free, *c, memo))
                .saturating_add(1),
            Node::RangeChoice { input, in_range, out_range, .. } => {
                Self::compute_cost(nodes, noises, y_free, *input, memo)
                    .saturating_add(Self::compute_cost(nodes, noises, y_free, *in_range, memo))
                    .saturating_add(Self::compute_cost(nodes, noises, y_free, *out_range, memo))
                    .saturating_add(1)
            }
            Node::IntervalSelect { input, children, .. } => {
                let mut total = Self::compute_cost(nodes, noises, y_free, *input, memo);
                for &ch in children {
                    total = total.saturating_add(Self::compute_cost(nodes, noises, y_free, ch, memo));
                }
                total.saturating_add(1)
            }
            Node::Spline { coords, .. } => {
                let mut total = 4u32;
                for &ch in coords {
                    total = total.saturating_add(Self::compute_cost(nodes, noises, y_free, ch, memo));
                }
                total
            }
            Node::ShiftedXz { noise, .. } | Node::ShiftedXyz { noise, .. } => {
                (noises[*noise].layer_count() as u32).max(1).saturating_mul(32)
            }
            Node::Interpolated(info) => {
                (Self::compute_cost(nodes, noises, y_free, info.input, memo) / 16).max(4)
            }
            Node::FindTopSurface { .. } => 64,
            Node::EndOuterIslands(_) => 64,
            Node::DistanceToPoint { .. } => 2,
            Node::Pow(a, b) | Node::Round(_, a, b) => Self::compute_cost(nodes, noises, y_free, *a, memo)
                .saturating_add(Self::compute_cost(nodes, noises, y_free, *b, memo))
                .saturating_add(4),
            Node::PowConstBase(_, a) | Node::PowConstExp(a, _) | Node::RoundInt(_, a) => {
                Self::compute_cost(nodes, noises, y_free, *a, memo).saturating_add(2)
            }
            Node::Slice { input, .. } | Node::SliceXz { input, .. } => {
                Self::compute_cost(nodes, noises, y_free, *input, memo).saturating_add(1)
            }
        };
        memo[id as usize] = Some(c);
        c
    }

    fn compute_supports_masked(nodes: &[Node], id: u32, memo: &mut [Option<bool>]) -> bool {
        if let Some(v) = memo[id as usize] {
            return v;
        }
        let v = match &nodes[id as usize] {
            Node::Const(_)
            | Node::Opaque(_)
            | Node::NoiseSample { .. }
            | Node::Gradient { .. }
            | Node::Cache { .. }
            | Node::BlendAlpha
            | Node::BlendOffset
            | Node::Beardifier => true,
            Node::Passthrough(a)
            | Node::BlendDensity(a)
            | Node::AddC(a, _)
            | Node::SubC(_, a)
            | Node::MulC(a, _)
            | Node::DivC(_, a)
            | Node::MinC(a, _)
            | Node::MaxC(a, _)
            | Node::Unary(_, a)
            | Node::Clamp(a, _, _) => Self::compute_supports_masked(nodes, *a, memo),
            Node::Add(a, b)
            | Node::Sub(a, b)
            | Node::Mul(a, b)
            | Node::Min(a, b, _)
            | Node::Max(a, b, _) => {
                Self::compute_supports_masked(nodes, *a, memo)
                    && Self::compute_supports_masked(nodes, *b, memo)
            }
            Node::RangeChoice { input, in_range, out_range, .. } => {
                Self::compute_supports_masked(nodes, *input, memo)
                    && Self::compute_supports_masked(nodes, *in_range, memo)
                    && Self::compute_supports_masked(nodes, *out_range, memo)
            }
            Node::IntervalSelect { input, children, .. } => {
                children.len() <= 64
                    && Self::compute_supports_masked(nodes, *input, memo)
                    && children.iter().all(|&c| Self::compute_supports_masked(nodes, c, memo))
            }
            Node::Div(_, _)
            | Node::Lerp(_, _, _)
            | Node::Spline { .. }
            | Node::ShiftedXz { .. }
            | Node::ShiftedXyz { .. }
            | Node::ShiftB { .. }
            | Node::Interpolated(_)
            | Node::FindTopSurface { .. }
            | Node::EndOuterIslands(_)
            | Node::DistanceToPoint { .. }
            | Node::Pow(_, _)
            | Node::PowConstBase(_, _)
            | Node::PowConstExp(_, _)
            | Node::Slice { .. }
            | Node::SliceXz { .. }
            | Node::RoundInt(_, _)
            | Node::Round(_, _, _) => false,
        };
        memo[id as usize] = Some(v);
        v
    }

    #[inline]
    pub(crate) fn peel_passthrough(&self, mut id: u32) -> u32 {
        while let Node::Passthrough(inner) | Node::BlendDensity(inner) = self.nodes[id as usize] {
            id = inner;
        }
        id
    }

    #[inline]
    pub(crate) fn peel_cache(&self, mut id: u32) -> u32 {
        loop {
            match self.nodes[id as usize] {
                Node::Passthrough(inner) | Node::BlendDensity(inner) | Node::Cache { input: inner, .. } => id = inner,
                _ => return id,
            }
        }
    }

    /// True when `prelim_id` is `Interpolated(16, 1, surf_id)` over `FindTopSurface`.
    pub(crate) fn is_chunk_surface_from_aquifer(&self, prelim_id: u32, surf_id: u32) -> bool {
        let p = self.peel_passthrough(prelim_id);
        let s = self.peel_passthrough(surf_id);
        let Node::Interpolated(info) = &self.nodes[p as usize] else {
            return false;
        };
        info.cell_xz == 16
            && info.cell_y == 1
            && self.peel_passthrough(info.input) == s
            && matches!(self.nodes[s as usize], Node::FindTopSurface { .. })
    }

    /// Evaluates the coarse input grid of a `Cache/Interpolated` toggle node over `vol` to find the
    /// active block Y range `[y0, y1)` where an ore vein can appear. Returns `None` if unsupported,
    /// `Some(None)` if empty everywhere, or `Some(Some((y0, y1)))` for the active Y span.
    pub(crate) fn eval_toggle_coarse_y_range(
        &self,
        toggle_id: u32,
        ctx: &mut Ctx,
        vol: &Vol,
        need_ge: bool,
        threshold: f32,
    ) -> Option<Option<(i32, i32)>> {
        let Node::Interpolated(info) = &self.nodes[self.peel_cache(toggle_id) as usize] else {
            return None;
        };
        let cxz = info.cell_xz;
        let cy = info.cell_y;
        let min_cell_x = vol.mx.div_euclid(cxz);
        let min_cell_y = vol.my.div_euclid(cy);
        let min_cell_z = vol.mz.div_euclid(cxz);
        let count_x = vol.max_block_x().div_euclid(cxz) - min_cell_x + 1;
        let count_y = vol.max_block_y().div_euclid(cy) - min_cell_y + 1;
        let count_z = vol.max_block_z().div_euclid(cxz) - min_cell_z + 1;
        let extra = |max: i32, cell: i32, count: i32| {
            if max.rem_euclid(cell) == 0 { count } else { count + 1 }
        };
        let cell_vol = Vol::with_step(
            extra(vol.max_block_x(), cxz, count_x),
            extra(vol.max_block_y(), cy, count_y),
            extra(vol.max_block_z(), cxz, count_z),
            min_cell_x * cxz,
            min_cell_y * cy,
            min_cell_z * cxz,
            cxz,
            cy,
            cxz,
        );
        let mut buf = ctx.take_buf(cell_vol.size());
        self.volume(info.input, ctx, &cell_vol, &mut buf);
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for &v in &buf {
            if !v.is_finite() {
                ctx.put_buf(buf);
                return Some(Some((vol.my, vol.my + vol.sy)));
            }
            lo = lo.min(v);
            hi = hi.max(v);
        }
        let eps = lo.abs().max(hi.abs()) * 1e-4 + 1e-4;
        if (need_ge && hi + eps < threshold) || (!need_ge && lo - eps > -threshold) {
            ctx.put_buf(buf);
            return Some(None);
        }
        let cols = (cell_vol.sx * cell_vol.sz) as usize;
        let sy = cell_vol.sy as usize;
        let mut min_iy = cell_vol.sy;
        let mut max_iy = -1i32;
        for col in 0..cols {
            let base = col * sy;
            for iy in 0..sy {
                let v = buf[base + iy];
                let active = if need_ge { v + eps >= threshold } else { v - eps <= -threshold };
                if active {
                    let yi = iy as i32;
                    min_iy = min_iy.min(yi);
                    max_iy = max_iy.max(yi);
                }
            }
        }
        ctx.put_buf(buf);
        if max_iy < 0 {
            return Some(None);
        }
        let active_y0 = cell_vol.block_y((min_iy - 1).max(0)).max(vol.my);
        let active_y1 = (cell_vol.block_y(max_iy) + cy).min(vol.my + vol.sy);
        if active_y0 >= active_y1 {
            Some(None)
        } else {
            Some(Some((active_y0, active_y1)))
        }
    }

    /// Whether node `id` gives the same value at every y of a column (no Y gradient, every noise sampled
    /// with a zero y scale, no interpolation or surface search). Conservative: `false` when unsure.
    #[inline]
    pub fn y_free(&self, id: u32) -> bool {
        self.y_free[id as usize]
    }

    /// `sampleValue` at one block position.
    pub fn value(&self, id: u32, ctx: &mut Ctx, x: i32, y: i32, z: i32) -> f32 {
        match &self.nodes[id as usize] {
            Node::Const(c) | Node::Opaque(c) => *c,
            Node::Passthrough(a) => self.value(*a, ctx, x, y, z),
            Node::BlendAlpha => ctx.blend_alpha_at(x, z),
            Node::BlendOffset => ctx.blend_offset_at(x, z),
            Node::BlendDensity(a) => {
                let v = self.value(*a, ctx, x, y, z);
                ctx.blend_density_at(x, y, z, v)
            }
            Node::Beardifier => ctx.beardifier_at(x, y, z),
            Node::Add(a, b) => {
                let l = self.value(*a, ctx, x, y, z);
                l + self.value(*b, ctx, x, y, z)
            }
            Node::AddC(a, c) => self.value(*a, ctx, x, y, z) + c,
            Node::Sub(a, b) => {
                let l = self.value(*a, ctx, x, y, z);
                l - self.value(*b, ctx, x, y, z)
            }
            Node::SubC(c, r) => c - self.value(*r, ctx, x, y, z),
            Node::Mul(a, b) => {
                let l = self.value(*a, ctx, x, y, z);
                if l == 0.0 {
                    0.0
                } else {
                    l * self.value(*b, ctx, x, y, z)
                }
            }
            Node::MulC(a, c) => self.value(*a, ctx, x, y, z) * c,
            Node::Div(a, b) => {
                let l = self.value(*a, ctx, x, y, z);
                if l == 0.0 {
                    0.0
                } else {
                    l / self.value(*b, ctx, x, y, z)
                }
            }
            Node::DivC(c, r) => c / self.value(*r, ctx, x, y, z),
            Node::Min(a, b, right_min) => {
                let l = self.value(*a, ctx, x, y, z);
                if l <= *right_min {
                    l
                } else {
                    java_min(l, self.value(*b, ctx, x, y, z))
                }
            }
            Node::Max(a, b, right_max) => {
                let l = self.value(*a, ctx, x, y, z);
                if l >= *right_max {
                    l
                } else {
                    java_max(l, self.value(*b, ctx, x, y, z))
                }
            }
            Node::MinC(a, c) => java_min(self.value(*a, ctx, x, y, z), *c),
            Node::MaxC(a, c) => java_max(self.value(*a, ctx, x, y, z), *c),
            Node::Unary(op, a) => op.apply(self.value(*a, ctx, x, y, z)),
            Node::Clamp(a, min, max) => clamp_f32(self.value(*a, ctx, x, y, z), *min, *max),
            Node::Lerp(alpha, first, second) => {
                let a = self.value(*alpha, ctx, x, y, z);
                if a == 0.0 {
                    self.value(*first, ctx, x, y, z)
                } else if a == 1.0 {
                    self.value(*second, ctx, x, y, z)
                } else {
                    let f = self.value(*first, ctx, x, y, z);
                    lerp(a, f, self.value(*second, ctx, x, y, z))
                }
            }
            Node::RangeChoice {
                input,
                min,
                max,
                in_range,
                out_range,
            } => {
                let v = self.value(*input, ctx, x, y, z);
                if v >= *min && v < *max {
                    self.value(*in_range, ctx, x, y, z)
                } else {
                    self.value(*out_range, ctx, x, y, z)
                }
            }
            Node::IntervalSelect {
                input,
                thresholds,
                children,
            } => {
                let v = self.value(*input, ctx, x, y, z);
                let idx = select_index(thresholds, children.len(), v);
                self.value(children[idx], ctx, x, y, z)
            }
            Node::Spline { coords, sp } => {
                if coords.len() <= 8 {
                    let mut vals = [0f32; 8];
                    for (i, &c) in coords.iter().enumerate() {
                        vals[i] = self.value(c, ctx, x, y, z);
                    }
                    spline::eval_coords(sp, &vals[..coords.len()])
                } else {
                    let vals: Vec<f32> = coords.iter().map(|&c| self.value(c, ctx, x, y, z)).collect();
                    spline::eval_coords(sp, &vals)
                }
            }
            Node::NoiseSample { noise, xz, y: ys } => {
                self.noises[*noise].get_value(x as f64 * xz, y as f64 * ys, z as f64 * xz)
            }
            Node::ShiftedXz {
                shift_x,
                shift_z,
                noise,
                xz,
                y: ys,
            } => {
                let sx = self.value(*shift_x, ctx, x, y, z) as f64;
                let sz = self.value(*shift_z, ctx, x, y, z) as f64;
                let nx = x as f64 * xz + sx;
                let ny = y as f64 * ys;
                let nz = z as f64 * xz + sz;
                self.noises[*noise].get_value(nx, ny, nz)
            }
            Node::ShiftedXyz {
                shift_x,
                shift_y,
                shift_z,
                noise,
                xz,
                y: ys,
            } => {
                let sx = self.value(*shift_x, ctx, x, y, z) as f64;
                let sy = self.value(*shift_y, ctx, x, y, z) as f64;
                let sz = self.value(*shift_z, ctx, x, y, z) as f64;
                let nx = x as f64 * xz + sx;
                let ny = y as f64 * ys + sy;
                let nz = z as f64 * xz + sz;
                self.noises[*noise].get_value(nx, ny, nz)
            }
            Node::ShiftB { noise } => {
                self.noises[*noise].get_value(z as f64 * 0.25, x as f64 * 0.25, 0.0) * 4.0
            }
            Node::Gradient { .. } => gradient_value(&self.nodes[id as usize], x, y, z),
            Node::Interpolated(info) => self.interp_value(info, ctx, x, y, z),
            Node::FindTopSurface {
                density,
                upper,
                lower,
                cell_height,
            } => {
                // YSampler.sampleValue: the upper bound is evaluated at y = 0.
                let ub = self.value(*upper, ctx, x, 0, z);
                self.find_surface(*density, ctx, x, z, ub, *lower, *cell_height)
            }
            Node::Cache { id: cache_id, input } => {
                self.cache_value(*cache_id, *input, ctx, x, y, z)
            }
            Node::EndOuterIslands(noise) => {
                (end_island_height(noise, x / 8, z / 8) - 8.0) / 128.0
            }
            Node::DistanceToPoint { x: px, y: py, z: pz, metric } => {
                metric.compute((px - x) as f32, (py - y) as f32, (pz - z) as f32)
            }
            Node::Pow(base, exp) => {
                let b = self.value(*base, ctx, x, y, z) as f64;
                let e = self.value(*exp, ctx, x, y, z) as f64;
                b.powf(e) as f32
            }
            Node::PowConstBase(base, exp) => {
                let e = self.value(*exp, ctx, x, y, z) as f64;
                base.powf(e) as f32
            }
            Node::PowConstExp(base, exp) => {
                let b = self.value(*base, ctx, x, y, z) as f64;
                b.powf(*exp) as f32
            }
            Node::Slice { axis, coord, input } => match axis {
                Axis::X => self.value(*input, ctx, *coord, y, z),
                Axis::Y => self.value(*input, ctx, x, *coord, z),
                Axis::Z => self.value(*input, ctx, x, y, *coord),
            },
            Node::SliceXz { x: sx, z: sz, input } => self.value(*input, ctx, *sx, y, *sz),
            Node::RoundInt(op, input) => op.apply(self.value(*input, ctx, x, y, z)),
            Node::Round(op, input, multiple) => {
                let v = self.value(*input, ctx, x, y, z);
                let m = self.value(*multiple, ctx, x, y, z);
                if m == 0.0 {
                    v
                } else {
                    op.apply(v / m) * m
                }
            }
        }
    }

    /// `FindTopSurfaceFunction.Sampler.findSurfaceFrom`. Probes use the point path of `density`.
    #[allow(clippy::too_many_arguments)]
    fn find_surface(
        &self,
        density: u32,
        ctx: &mut Ctx,
        x: i32,
        z: i32,
        upper: f32,
        lower: i32,
        cell_height: i32,
    ) -> f32 {
        let top_y = ((upper / cell_height as f32).floor() as i32).wrapping_mul(cell_height);
        if top_y <= lower {
            return lower as f32;
        }
        let mut probe = top_y;
        while probe >= lower {
            if self.value(density, ctx, x, probe, z) > 0.0 {
                return probe as f32;
            }
            probe -= cell_height;
        }
        lower as f32
    }

    /// `sampleVolume`: writes the value of every block of `vol` into `out` (layout of `Vol::index`).
    pub fn volume(&self, id: u32, ctx: &mut Ctx, vol: &Vol, out: &mut [f32]) {
        debug_assert_eq!(out.len(), vol.size());
        let node = &self.nodes[id as usize];
        if vol.sy > 1
            && self.y_free[id as usize]
            && !matches!(node, Node::Const(_) | Node::Opaque(_) | Node::Passthrough(_) | Node::Cache { .. })
        {
            let row = Vol::with_step(vol.sx, 1, vol.sz, vol.mx, 0, vol.mz, vol.stx, 1, vol.stz);
            let mut buf = ctx.take_buf(row.size());
            self.volume(id, ctx, &row, &mut buf);
            let sy = vol.sy as usize;
            for (col, &v) in buf.iter().enumerate() {
                let start = col * sy;
                out[start..start + sy].fill(v);
            }
            ctx.put_buf(buf);
            return;
        }
        match node {
            Node::Const(c) | Node::Opaque(c) => out.fill(*c),
            Node::Passthrough(a) => self.volume(*a, ctx, vol, out),
            Node::BlendAlpha => ctx.fill_blend_alpha(vol, out),
            Node::BlendOffset => ctx.fill_blend_offset(vol, out),
            Node::BlendDensity(a) => {
                self.volume(*a, ctx, vol, out);
                ctx.apply_blend_density(vol, out);
            }
            Node::Beardifier => ctx.fill_beardifier(vol, out),
            Node::Add(a, b) => {
                if let Some(c) = self.const_val(*b) {
                    self.volume(*a, ctx, vol, out);
                    for o in out.iter_mut() {
                        *o = *o + c;
                    }
                } else if let Some(c) = self.const_val(*a) {
                    self.volume(*b, ctx, vol, out);
                    for o in out.iter_mut() {
                        *o = c + *o;
                    }
                } else {
                    self.volume(*a, ctx, vol, out);
                    let r = self.tmp(*b, ctx, vol);
                    for (o, r) in out.iter_mut().zip(&r) {
                        *o = *o + r;
                    }
                    ctx.put_buf(r);
                }
            }
            Node::AddC(a, c) => {
                self.volume(*a, ctx, vol, out);
                for o in out.iter_mut() {
                    *o = *o + c;
                }
            }
            Node::Sub(a, b) => {
                if let Some(c) = self.const_val(*b) {
                    self.volume(*a, ctx, vol, out);
                    for o in out.iter_mut() {
                        *o = *o + (-c);
                    }
                } else if let Some(c) = self.const_val(*a) {
                    self.volume(*b, ctx, vol, out);
                    for o in out.iter_mut() {
                        *o = c + (-*o);
                    }
                } else {
                    self.volume(*a, ctx, vol, out);
                    let r = self.tmp(*b, ctx, vol);
                    for (o, r) in out.iter_mut().zip(&r) {
                        // SubSampler adds the negated right value (addTo(-r)).
                        *o = *o + (-r);
                    }
                    ctx.put_buf(r);
                }
            }
            Node::SubC(c, r) => {
                self.volume(*r, ctx, vol, out);
                for o in out.iter_mut() {
                    *o = c - *o;
                }
            }
            Node::Mul(a, b) => {
                if let Some(c) = self.const_val(*b) {
                    self.volume(*a, ctx, vol, out);
                    for o in out.iter_mut() {
                        *o = *o * c;
                    }
                } else if let Some(c) = self.const_val(*a) {
                    self.volume(*b, ctx, vol, out);
                    for o in out.iter_mut() {
                        *o = c * *o;
                    }
                } else {
                    self.volume(*a, ctx, vol, out);
                    let r = self.tmp(*b, ctx, vol);
                    for (o, r) in out.iter_mut().zip(&r) {
                        *o = *o * r;
                    }
                    ctx.put_buf(r);
                }
            }
            Node::MulC(a, c) => {
                self.volume(*a, ctx, vol, out);
                for o in out.iter_mut() {
                    *o = *o * c;
                }
            }
            Node::Div(a, b) => {
                if let Some(c) = self.const_val(*b) {
                    self.volume(*a, ctx, vol, out);
                    for o in out.iter_mut() {
                        *o = *o / c;
                    }
                } else if let Some(c) = self.const_val(*a) {
                    self.volume(*b, ctx, vol, out);
                    for o in out.iter_mut() {
                        *o = c / *o;
                    }
                } else {
                    self.volume(*a, ctx, vol, out);
                    let r = self.tmp(*b, ctx, vol);
                    for (o, r) in out.iter_mut().zip(&r) {
                        *o = *o / r;
                    }
                    ctx.put_buf(r);
                }
            }
            Node::DivC(c, r) => {
                self.volume(*r, ctx, vol, out);
                for o in out.iter_mut() {
                    *o = c / *o;
                }
            }
            Node::Min(a, b, right_min) => {
                if vol.stx == 1 && vol.sty == 1 && vol.stz == 1 {
                    let pb = self.peel_passthrough(*b);
                    if let Node::RangeChoice { input, min, max, in_range, out_range } = self.nodes[pb as usize] {
                        if let Some(c_in) = self.const_val(in_range) {
                            let (_, a_hi) = self.bounds[*a as usize];
                            if c_in.is_finite()
                                && a_hi.is_finite()
                                && (c_in - a_hi) >= a_hi.abs() * 1e-4 + 1e-4
                            {
                                if let Some((info, _)) = self.peel_interp_info(input) {
                                    if info.cell_xz * info.cell_y * info.cell_xz <= 128 {
                                        let mut leaves = Vec::new();
                                        let mut visited = 0usize;
                                        if ctx.is_plain()
                                            && self.try_collect_cell_expr(out_range, info.cell_xz, info.cell_y, &mut leaves, &mut visited)
                                            && !leaves.is_empty()
                                            && leaves.len() <= 8
                                        {
                                            self.volume(*a, ctx, vol, out);
                                            self.min_fused_coarse_range_choice(
                                                &info,
                                                min,
                                                max,
                                                out_range,
                                                &leaves,
                                                ctx,
                                                vol,
                                                out,
                                            );
                                            return;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                self.volume(*a, ctx, vol, out);
                let sy = vol.sy as usize;
                let cols = (vol.sx * vol.sz) as usize;
                if *right_min != f32::NEG_INFINITY {
                    let mut b_lo = vol.sy;
                    let mut b_hi = -1i32;
                    let mut need_cnt = 0usize;
                    for col in 0..cols {
                        let base = col * sy;
                        for iy in 0..sy {
                            if !(out[base + iy] <= *right_min) {
                                need_cnt += 1;
                                let y_i = iy as i32;
                                b_lo = b_lo.min(y_i);
                                b_hi = b_hi.max(y_i);
                            }
                        }
                    }
                    if b_hi < 0 {
                        return;
                    }
                    let band_cells = cols * (b_hi - b_lo + 1) as usize;
                    if self.supports_masked[*b as usize] && need_cnt * 5 < band_cells * 3 {
                        use std::mem::MaybeUninit;
                        let total = vol.size();
                        let mut need_stack = [const { MaybeUninit::<u8>::uninit() }; 2048];
                        let mut need_heap = Vec::new();
                        let need: &[u8] = if total <= 2048 {
                            for (dst, &v) in need_stack[..total].iter_mut().zip(out.iter()) {
                                dst.write(u8::from(!(v <= *right_min)));
                            }
                            unsafe { std::slice::from_raw_parts(need_stack.as_ptr() as *const u8, total) }
                        } else {
                            need_heap.reserve_exact(total);
                            for &v in out.iter() {
                                need_heap.push(u8::from(!(v <= *right_min)));
                            }
                            &need_heap
                        };
                        let mut r = ctx.take_buf(total);
                        self.volume_masked(*b, ctx, vol, need, 1, &mut r);
                        for col in 0..cols {
                            let base = col * sy;
                            for iy in b_lo as usize..=b_hi as usize {
                                if need[base + iy] == 1 && r[base + iy] < out[base + iy] {
                                    out[base + iy] = r[base + iy];
                                }
                            }
                        }
                        ctx.put_buf(r);
                        return;
                    }
                    if b_lo > 0 || b_hi < vol.sy - 1 {
                        let (sub, r) = self.eval_y_band(*b, ctx, vol, b_lo, b_hi);
                        let r_sy = sub.sy as usize;
                        let r_off = b_lo as usize;
                        let r_end = b_hi as usize;
                        for col in 0..cols {
                            let base = col * sy;
                            let r_base = col * r_sy;
                            for iy in r_off..=r_end {
                                let rv = r[r_base + iy - r_off];
                                if rv < out[base + iy] {
                                    out[base + iy] = rv;
                                }
                            }
                        }
                        ctx.put_buf(r);
                        return;
                    }
                }
                let r = self.tmp(*b, ctx, vol);
                for (o, &r) in out.iter_mut().zip(&r) {
                    if r < *o {
                        *o = r;
                    }
                }
                ctx.put_buf(r);
            }
            Node::Max(a, b, right_max) => {
                self.volume(*a, ctx, vol, out);
                let sy = vol.sy as usize;
                let cols = (vol.sx * vol.sz) as usize;
                if *right_max != f32::INFINITY {
                    let mut b_lo = vol.sy;
                    let mut b_hi = -1i32;
                    for col in 0..cols {
                        let base = col * sy;
                        for iy in 0..sy {
                            if !(out[base + iy] >= *right_max) {
                                let y_i = iy as i32;
                                b_lo = b_lo.min(y_i);
                                b_hi = b_hi.max(y_i);
                            }
                        }
                    }
                    if b_hi < 0 {
                        return;
                    }
                    if b_lo > 0 || b_hi < vol.sy - 1 {
                        let (sub, r) = self.eval_y_band(*b, ctx, vol, b_lo, b_hi);
                        let r_sy = sub.sy as usize;
                        let r_off = b_lo as usize;
                        let r_end = b_hi as usize;
                        for col in 0..cols {
                            let base = col * sy;
                            let r_base = col * r_sy;
                            for iy in r_off..=r_end {
                                let rv = r[r_base + iy - r_off];
                                if rv > out[base + iy] {
                                    out[base + iy] = rv;
                                }
                            }
                        }
                        ctx.put_buf(r);
                        return;
                    }
                }
                let r = self.tmp(*b, ctx, vol);
                for (o, &r) in out.iter_mut().zip(&r) {
                    if r > *o {
                        *o = r;
                    }
                }
                ctx.put_buf(r);
            }
            Node::MinC(a, c) => {
                self.volume(*a, ctx, vol, out);
                for o in out.iter_mut() {
                    if *c < *o {
                        *o = *c;
                    }
                }
            }
            Node::MaxC(a, c) => {
                self.volume(*a, ctx, vol, out);
                for o in out.iter_mut() {
                    if *c > *o {
                        *o = *c;
                    }
                }
            }
            Node::Unary(op, a) => {
                self.volume(*a, ctx, vol, out);
                for o in out.iter_mut() {
                    *o = op.apply(*o);
                }
            }
            Node::Clamp(a, min, max) => {
                if let Node::Max(ma, mb, _) = self.nodes[*a as usize] {
                    let ca = self.cost[ma as usize];
                    let cb = self.cost[mb as usize];
                    let cheap_info = if cb.saturating_mul(4) < ca {
                        Some((mb, ma, false))
                    } else if ca.saturating_mul(4) < cb {
                        Some((ma, mb, true))
                    } else {
                        None
                    };
                    if let Some((cheap, exp, cheap_is_a)) = cheap_info {
                        self.volume(cheap, ctx, vol, out);
                        let exp_hi = self.bounds[exp as usize].1;
                        let thresh = if exp_hi.is_finite() {
                            (*max).min(exp_hi + exp_hi.abs() * 1e-4 + 1e-4)
                        } else {
                            *max
                        };
                        let total = vol.size();
                        let mut need_stack = [0u8; 2048];
                        let mut need_heap = Vec::new();
                        let need: &mut [u8] = if total <= 2048 {
                            &mut need_stack[..total]
                        } else {
                            need_heap.resize(total, 0);
                            &mut need_heap
                        };
                        let sy = vol.sy as usize;
                        let cols = (vol.sx * vol.sz) as usize;
                        let mut needed = 0usize;
                        let mut y_lo = vol.sy;
                        let mut y_hi = -1i32;
                        for col in 0..cols {
                            let base = col * sy;
                            for iy in 0..sy {
                                let cv = out[base + iy];
                                let skip = if thresh == 0.0 { cv > 0.0 } else { cv >= thresh };
                                if !skip {
                                    need[base + iy] = 1;
                                    needed += 1;
                                    let yi = iy as i32;
                                    y_lo = y_lo.min(yi);
                                    y_hi = y_hi.max(yi);
                                }
                            }
                        }
                        if needed == 0 {
                            for o in out.iter_mut() {
                                *o = clamp_f32(*o, *min, *max);
                            }
                            return;
                        }
                        if self.supports_masked[exp as usize] && needed * 2 < total {
                            let mut eb = ctx.take_buf(total);
                            self.volume_masked(exp, ctx, vol, need, 1, &mut eb);
                            for i in 0..total {
                                let v = if need[i] != 0 {
                                    if cheap_is_a {
                                        let av = out[i];
                                        let bv = eb[i];
                                        if bv > av { bv } else { av }
                                    } else {
                                        let av = eb[i];
                                        let bv = out[i];
                                        if bv > av { bv } else { av }
                                    }
                                } else {
                                    out[i]
                                };
                                out[i] = clamp_f32(v, *min, *max);
                            }
                            ctx.put_buf(eb);
                            return;
                        }
                        let (e_sub, eb) = self.eval_y_band(exp, ctx, vol, y_lo, y_hi);
                        let e_sy = e_sub.sy as usize;
                        let e_off = y_lo as usize;
                        for col in 0..cols {
                            let base = col * sy;
                            let eb_col = col * e_sy;
                            for iy in 0..sy {
                                let v = if need[base + iy] != 0 {
                                    let ev = eb[eb_col + iy - e_off];
                                    if cheap_is_a {
                                        let av = out[base + iy];
                                        if ev > av { ev } else { av }
                                    } else {
                                        let bv = out[base + iy];
                                        if bv > ev { bv } else { ev }
                                    }
                                } else {
                                    out[base + iy]
                                };
                                out[base + iy] = clamp_f32(v, *min, *max);
                            }
                        }
                        ctx.put_buf(eb);
                        return;
                    }
                }
                self.volume(*a, ctx, vol, out);
                for o in out.iter_mut() {
                    *o = clamp_f32(*o, *min, *max);
                }
            }
            Node::Lerp(alpha, first, second) => {
                self.volume(*alpha, ctx, vol, out);
                let sy = vol.sy as usize;
                let cols = (vol.sx * vol.sz) as usize;
                let mut f_lo = vol.sy;
                let mut f_hi = -1i32;
                let mut s_lo = vol.sy;
                let mut s_hi = -1i32;
                let mut f_cnt = 0usize;
                let mut s_cnt = 0usize;
                for col in 0..cols {
                    let base = col * sy;
                    for iy in 0..sy {
                        let a = out[base + iy];
                        let y_i = iy as i32;
                        if a != 1.0 {
                            f_lo = f_lo.min(y_i);
                            f_hi = f_hi.max(y_i);
                            f_cnt += 1;
                        }
                        if a != 0.0 {
                            s_lo = s_lo.min(y_i);
                            s_hi = s_hi.max(y_i);
                            s_cnt += 1;
                        }
                    }
                }
                if s_hi < 0 {
                    self.volume(*first, ctx, vol, out);
                    return;
                }
                if f_hi < 0 {
                    self.volume(*second, ctx, vol, out);
                    return;
                }
                match (self.const_val(*first), self.const_val(*second)) {
                    (Some(fc), Some(sc)) => {
                        for o in out.iter_mut() {
                            let a = *o;
                            *o = if a == 0.0 {
                                fc
                            } else if a == 1.0 {
                                sc
                            } else {
                                lerp(a, fc, sc)
                            };
                        }
                    }
                    (Some(fc), None) => {
                        let (s_sub, sb) = self.eval_y_band(*second, ctx, vol, s_lo, s_hi);
                        let s_sy = s_sub.sy as usize;
                        let s_off = s_lo as usize;
                        for col in 0..cols {
                            let base = col * sy;
                            let sb_col = col * s_sy;
                            for iy in 0..sy {
                                let a = out[base + iy];
                                out[base + iy] = if a == 0.0 {
                                    fc
                                } else {
                                    let sv = sb[sb_col + iy - s_off];
                                    if a == 1.0 { sv } else { lerp(a, fc, sv) }
                                };
                            }
                        }
                        ctx.put_buf(sb);
                    }
                    (None, Some(sc)) => {
                        let (f_sub, fb) = self.eval_y_band(*first, ctx, vol, f_lo, f_hi);
                        let f_sy = f_sub.sy as usize;
                        let f_off = f_lo as usize;
                        for col in 0..cols {
                            let base = col * sy;
                            let fb_col = col * f_sy;
                            for iy in 0..sy {
                                let a = out[base + iy];
                                out[base + iy] = if a == 1.0 {
                                    sc
                                } else {
                                    let fv = fb[fb_col + iy - f_off];
                                    if a == 0.0 { fv } else { lerp(a, fv, sc) }
                                };
                            }
                        }
                        ctx.put_buf(fb);
                    }
                    (None, None) => {
                        let f_band = cols * (f_hi - f_lo + 1) as usize;
                        let s_band = cols * (s_hi - s_lo + 1) as usize;
                        let use_f_mask = self.supports_masked[*first as usize] && f_cnt * 4 < f_band * 3;
                        let use_s_mask = self.supports_masked[*second as usize] && s_cnt * 4 < s_band * 3;
                        let total = vol.size();
                        let mut mask_stack = [const { std::mem::MaybeUninit::<u8>::uninit() }; 2048];
                        let mut mask_heap = Vec::new();
                        let lmask: &[u8] = if use_f_mask || use_s_mask {
                            if total <= 2048 {
                                for (dst, &a) in mask_stack[..total].iter_mut().zip(out.iter()) {
                                    let mut m = 0u8;
                                    if a != 1.0 {
                                        m |= 1;
                                    }
                                    if a != 0.0 {
                                        m |= 2;
                                    }
                                    dst.write(m);
                                }
                                unsafe { std::slice::from_raw_parts(mask_stack.as_ptr() as *const u8, total) }
                            } else {
                                mask_heap.reserve_exact(total);
                                for &a in out.iter() {
                                    let mut m = 0u8;
                                    if a != 1.0 {
                                        m |= 1;
                                    }
                                    if a != 0.0 {
                                        m |= 2;
                                    }
                                    mask_heap.push(m);
                                }
                                &mask_heap
                            }
                        } else {
                            &[]
                        };
                        let mut eval_branch = |id: u32, use_mask: bool, bit: u8, lo: i32, hi: i32| {
                            if use_mask {
                                let mut buf = ctx.take_buf(total);
                                self.volume_masked_bit(id, ctx, vol, lmask, bit, &mut buf);
                                (*vol, buf, 0usize)
                            } else {
                                let (sub, buf) = self.eval_y_band(id, ctx, vol, lo, hi);
                                (sub, buf, lo as usize)
                            }
                        };
                        let ((f_sub, fb, f_off), (s_sub, sb, s_off)) = if (f_hi - f_lo) >= (s_hi - s_lo) {
                            let f = eval_branch(*first, use_f_mask, 1, f_lo, f_hi);
                            let s = eval_branch(*second, use_s_mask, 2, s_lo, s_hi);
                            (f, s)
                        } else {
                            let s = eval_branch(*second, use_s_mask, 2, s_lo, s_hi);
                            let f = eval_branch(*first, use_f_mask, 1, f_lo, f_hi);
                            (f, s)
                        };
                        let f_sy = f_sub.sy as usize;
                        let s_sy = s_sub.sy as usize;
                        for col in 0..cols {
                            let base = col * sy;
                            let fb_col = col * f_sy;
                            let sb_col = col * s_sy;
                            for iy in 0..sy {
                                let a = out[base + iy];
                                out[base + iy] = if a == 0.0 {
                                    fb[fb_col + iy - f_off]
                                } else if a == 1.0 {
                                    sb[sb_col + iy - s_off]
                                } else {
                                    lerp(a, fb[fb_col + iy - f_off], sb[sb_col + iy - s_off])
                                };
                            }
                        }
                        ctx.put_buf(fb);
                        ctx.put_buf(sb);
                    }
                }
            }
            Node::RangeChoice {
                input,
                min,
                max,
                in_range,
                out_range,
            } => {
                if vol.stx == 1 && vol.sty == 1 && vol.stz == 1 {
                    if let Some((info, _)) = self.peel_interp_info(*input) {
                        if info.cell_xz * info.cell_y * info.cell_xz <= 128 {
                            let pair = match (self.const_val(*in_range), self.const_val(*out_range)) {
                                (Some(c), None) => Some((c, *out_range, false)),
                                (None, Some(c)) => Some((c, *in_range, true)),
                                _ => None,
                            };
                            if let Some((c_const, expr_id, expr_when_in)) = pair {
                                let mut leaves = Vec::new();
                                let mut visited = 0usize;
                                if ctx.is_plain()
                                    && self.try_collect_cell_expr(expr_id, info.cell_xz, info.cell_y, &mut leaves, &mut visited)
                                    && !leaves.is_empty()
                                    && leaves.len() <= 8
                                {
                                    self.range_choice_coarse(
                                        &info,
                                        *min,
                                        *max,
                                        c_const,
                                        expr_id,
                                        expr_when_in,
                                        &leaves,
                                        ctx,
                                        vol,
                                        out,
                                    );
                                    return;
                                }
                            }
                        }
                    }
                }
                let inp = self.tmp(*input, ctx, vol);
                let sy = vol.sy as usize;
                let cols = (vol.sx * vol.sz) as usize;
                let mut in_lo = vol.sy;
                let mut in_hi = -1i32;
                let mut out_lo = vol.sy;
                let mut out_hi = -1i32;
                let mut in_cnt = 0usize;
                let mut out_cnt = 0usize;
                for col in 0..cols {
                    let base = col * sy;
                    for iy in 0..sy {
                        let v = inp[base + iy];
                        let y_i = iy as i32;
                        if v >= *min && v < *max {
                            in_lo = in_lo.min(y_i);
                            in_hi = in_hi.max(y_i);
                            in_cnt += 1;
                        } else {
                            out_lo = out_lo.min(y_i);
                            out_hi = out_hi.max(y_i);
                            out_cnt += 1;
                        }
                    }
                }
                if out_hi < 0 {
                    ctx.put_buf(inp);
                    self.volume(*in_range, ctx, vol, out);
                    return;
                }
                if in_hi < 0 {
                    ctx.put_buf(inp);
                    self.volume(*out_range, ctx, vol, out);
                    return;
                }
                match (self.const_val(*in_range), self.const_val(*out_range)) {
                    (Some(ic), Some(oc)) => {
                        for (o, &v) in out.iter_mut().zip(&inp) {
                            *o = if v >= *min && v < *max { ic } else { oc };
                        }
                    }
                    (Some(ic), None) => {
                        let band_cells = cols * (out_hi - out_lo + 1) as usize;
                        if self.supports_masked[*out_range as usize] && out_cnt * 5 < band_cells * 3 {
                            use std::mem::MaybeUninit;
                            let total = vol.size();
                            let mut sel_stack = [const { MaybeUninit::<u8>::uninit() }; 2048];
                            let mut sel_heap = Vec::new();
                            let sel: &[u8] = if total <= 2048 {
                                for ((dst, o), &v) in sel_stack[..total].iter_mut().zip(out.iter_mut()).zip(inp.iter()) {
                                    if v >= *min && v < *max {
                                        *o = ic;
                                        dst.write(0);
                                    } else {
                                        dst.write(1);
                                    }
                                }
                                unsafe { std::slice::from_raw_parts(sel_stack.as_ptr() as *const u8, total) }
                            } else {
                                sel_heap.reserve_exact(total);
                                for (o, &v) in out.iter_mut().zip(inp.iter()) {
                                    if v >= *min && v < *max {
                                        *o = ic;
                                        sel_heap.push(0);
                                    } else {
                                        sel_heap.push(1);
                                    }
                                }
                                &sel_heap
                            };
                            ctx.put_buf(inp);
                            self.volume_masked(*out_range, ctx, vol, sel, 1, out);
                            return;
                        }
                        let (o_sub, ob) = self.eval_y_band(*out_range, ctx, vol, out_lo, out_hi);
                        let o_sy = o_sub.sy as usize;
                        let o_off = out_lo as usize;
                        for col in 0..cols {
                            let base = col * sy;
                            let ob_col = col * o_sy;
                            for iy in 0..sy {
                                let v = inp[base + iy];
                                out[base + iy] = if v >= *min && v < *max {
                                    ic
                                } else {
                                    ob[ob_col + iy - o_off]
                                };
                            }
                        }
                        ctx.put_buf(ob);
                    }
                    (None, Some(oc)) => {
                        let band_cells = cols * (in_hi - in_lo + 1) as usize;
                        if self.supports_masked[*in_range as usize] && in_cnt * 5 < band_cells * 3 {
                            use std::mem::MaybeUninit;
                            let total = vol.size();
                            let mut sel_stack = [const { MaybeUninit::<u8>::uninit() }; 2048];
                            let mut sel_heap = Vec::new();
                            let sel: &[u8] = if total <= 2048 {
                                for ((dst, o), &v) in sel_stack[..total].iter_mut().zip(out.iter_mut()).zip(inp.iter()) {
                                    if v >= *min && v < *max {
                                        dst.write(1);
                                    } else {
                                        *o = oc;
                                        dst.write(0);
                                    }
                                }
                                unsafe { std::slice::from_raw_parts(sel_stack.as_ptr() as *const u8, total) }
                            } else {
                                sel_heap.reserve_exact(total);
                                for (o, &v) in out.iter_mut().zip(inp.iter()) {
                                    if v >= *min && v < *max {
                                        sel_heap.push(1);
                                    } else {
                                        *o = oc;
                                        sel_heap.push(0);
                                    }
                                }
                                &sel_heap
                            };
                            ctx.put_buf(inp);
                            self.volume_masked(*in_range, ctx, vol, sel, 1, out);
                            return;
                        }
                        let (i_sub, ib) = self.eval_y_band(*in_range, ctx, vol, in_lo, in_hi);
                        let i_sy = i_sub.sy as usize;
                        let i_off = in_lo as usize;
                        for col in 0..cols {
                            let base = col * sy;
                            let ib_col = col * i_sy;
                            for iy in 0..sy {
                                let v = inp[base + iy];
                                out[base + iy] = if v >= *min && v < *max {
                                    ib[ib_col + iy - i_off]
                                } else {
                                    oc
                                };
                            }
                        }
                        ctx.put_buf(ib);
                    }
                    (None, None) => {
                        let i_band = cols * (in_hi - in_lo + 1) as usize;
                        let o_band = cols * (out_hi - out_lo + 1) as usize;
                        let use_i_mask = self.supports_masked[*in_range as usize] && in_cnt * 5 < i_band * 3;
                        let use_o_mask = self.supports_masked[*out_range as usize] && out_cnt * 5 < o_band * 3;
                        if use_i_mask || use_o_mask {
                            use std::mem::MaybeUninit;
                            let total = vol.size();
                            let mut sel_stack = [const { MaybeUninit::<u8>::uninit() }; 2048];
                            let mut sel_heap = Vec::new();
                            let sel: &[u8] = if total <= 2048 {
                                for (dst, &v) in sel_stack[..total].iter_mut().zip(inp.iter()) {
                                    dst.write(if v >= *min && v < *max { 1 } else { 2 });
                                }
                                unsafe { std::slice::from_raw_parts(sel_stack.as_ptr() as *const u8, total) }
                            } else {
                                sel_heap.reserve_exact(total);
                                for &v in inp.iter() {
                                    sel_heap.push(if v >= *min && v < *max { 1 } else { 2 });
                                }
                                &sel_heap
                            };
                            ctx.put_buf(inp);
                            if use_i_mask {
                                self.volume_masked(*in_range, ctx, vol, sel, 1, out);
                            } else {
                                let (i_sub, ib) = self.eval_y_band(*in_range, ctx, vol, in_lo, in_hi);
                                let i_sy = i_sub.sy as usize;
                                let i_off = in_lo as usize;
                                for col in 0..cols {
                                    let base = col * sy;
                                    let ib_col = col * i_sy;
                                    for iy in in_lo as usize..=in_hi as usize {
                                        if sel[base + iy] == 1 {
                                            out[base + iy] = ib[ib_col + iy - i_off];
                                        }
                                    }
                                }
                                ctx.put_buf(ib);
                            }
                            if use_o_mask {
                                self.volume_masked(*out_range, ctx, vol, sel, 2, out);
                            } else {
                                let (o_sub, ob) = self.eval_y_band(*out_range, ctx, vol, out_lo, out_hi);
                                let o_sy = o_sub.sy as usize;
                                let o_off = out_lo as usize;
                                for col in 0..cols {
                                    let base = col * sy;
                                    let ob_col = col * o_sy;
                                    for iy in out_lo as usize..=out_hi as usize {
                                        if sel[base + iy] == 2 {
                                            out[base + iy] = ob[ob_col + iy - o_off];
                                        }
                                    }
                                }
                                ctx.put_buf(ob);
                            }
                            return;
                        }
                        let ((i_sub, ib), (o_sub, ob)) = if (in_hi - in_lo) >= (out_hi - out_lo) {
                            let i = self.eval_y_band(*in_range, ctx, vol, in_lo, in_hi);
                            let o = self.eval_y_band(*out_range, ctx, vol, out_lo, out_hi);
                            (i, o)
                        } else {
                            let o = self.eval_y_band(*out_range, ctx, vol, out_lo, out_hi);
                            let i = self.eval_y_band(*in_range, ctx, vol, in_lo, in_hi);
                            (i, o)
                        };
                        let i_sy = i_sub.sy as usize;
                        let i_off = in_lo as usize;
                        let o_sy = o_sub.sy as usize;
                        let o_off = out_lo as usize;
                        for col in 0..cols {
                            let base = col * sy;
                            let ib_col = col * i_sy;
                            let ob_col = col * o_sy;
                            for iy in 0..sy {
                                let v = inp[base + iy];
                                out[base + iy] = if v >= *min && v < *max {
                                    ib[ib_col + iy - i_off]
                                } else {
                                    ob[ob_col + iy - o_off]
                                };
                            }
                        }
                        ctx.put_buf(ib);
                        ctx.put_buf(ob);
                    }
                }
                ctx.put_buf(inp);
            }
            Node::IntervalSelect {
                input,
                thresholds,
                children,
            } => {
                use std::mem::MaybeUninit;
                let total = vol.size();
                if children.len() <= 64 {
                    let mut inp = ctx.take_buf(total);
                    self.volume(*input, ctx, vol, &mut inp);
                    let count = children.len();
                    let sy = vol.sy as usize;
                    let cols = (vol.sx * vol.sz) as usize;
                    let mut lo = [vol.sy; 64];
                    let mut hi = [-1i32; 64];
                    let mut cnt = [0usize; 64];
                    let mut mask = 0u64;
                    let mut sel_stack = [const { MaybeUninit::<u8>::uninit() }; 2048];
                    let mut sel_heap = Vec::new();
                    let sel: &[u8] = if total <= 2048 {
                        for col in 0..cols {
                            let base = col * sy;
                            for iy in 0..sy {
                                let ci = select_index(thresholds, count, inp[base + iy]);
                                sel_stack[base + iy].write(ci as u8);
                                mask |= 1u64 << ci;
                                cnt[ci] += 1;
                                let y_i = iy as i32;
                                lo[ci] = lo[ci].min(y_i);
                                hi[ci] = hi[ci].max(y_i);
                            }
                        }
                        unsafe { std::slice::from_raw_parts(sel_stack.as_ptr() as *const u8, total) }
                    } else {
                        sel_heap.resize(total, 255);
                        for col in 0..cols {
                            let base = col * sy;
                            for iy in 0..sy {
                                let ci = select_index(thresholds, count, inp[base + iy]);
                                sel_heap[base + iy] = ci as u8;
                                mask |= 1u64 << ci;
                                cnt[ci] += 1;
                                let y_i = iy as i32;
                                lo[ci] = lo[ci].min(y_i);
                                hi[ci] = hi[ci].max(y_i);
                            }
                        }
                        &sel_heap
                    };
                    ctx.put_buf(inp);
                    if mask.count_ones() == 1 {
                        let idx = mask.trailing_zeros() as usize;
                        self.volume(children[idx], ctx, vol, out);
                        return;
                    }
                    for ci in 0..count {
                        if (mask & (1u64 << ci)) == 0 {
                            continue;
                        }
                        let ch = children[ci];
                        let band_cells = cols * (hi[ci] - lo[ci] + 1) as usize;
                        if self.supports_masked[ch as usize] && cnt[ci] * 5 < band_cells * 3 {
                            self.volume_masked(ch, ctx, vol, sel, ci as u8, out);
                        } else {
                            let (sub, buf) = self.eval_y_band(ch, ctx, vol, lo[ci], hi[ci]);
                            let c_off = lo[ci] as usize;
                            let c_sy = sub.sy as usize;
                            let ci_u8 = ci as u8;
                            for col in 0..cols {
                                let base = col * sy;
                                let b_col = col * c_sy;
                                for iy in lo[ci] as usize..=hi[ci] as usize {
                                    if sel[base + iy] == ci_u8 {
                                        out[base + iy] = buf[b_col + iy - c_off];
                                    }
                                }
                            }
                            ctx.put_buf(buf);
                        }
                    }
                } else {
                    self.volume(*input, ctx, vol, out);
                    let bufs: Vec<Vec<f32>> = children.iter().map(|&c| self.tmp(c, ctx, vol)).collect();
                    for (i, o) in out.iter_mut().enumerate() {
                        let idx = select_index(thresholds, children.len(), *o);
                        *o = bufs[idx][i];
                    }
                    for b in bufs {
                        ctx.put_buf(b);
                    }
                }
            }
            Node::Spline { coords, sp } => {
                let bufs: Vec<Vec<f32>> = coords.iter().map(|&c| self.tmp(c, ctx, vol)).collect();
                for (i, o) in out.iter_mut().enumerate() {
                    *o = spline::eval_bufs(sp, &bufs, i);
                }
                for b in bufs {
                    ctx.put_buf(b);
                }
            }
            Node::NoiseSample { noise, xz, y: ys } => {
                out.fill(0.0);
                self.noises[*noise].add_to_volume(out, vol, *xz, *ys, 1.0);
            }
            Node::ShiftedXz {
                shift_x,
                shift_z,
                noise,
                xz,
                y: ys,
            } => {
                self.volume(*shift_x, ctx, vol, out);
                let sz_buf = self.tmp(*shift_z, ctx, vol);
                let n = &self.noises[*noise];
                if *ys == 0.0 && vol.sy == 1 {
                    use std::mem::MaybeUninit;
                    let total = vol.size();
                    let mut xs_stack = [const { MaybeUninit::<f64>::uninit() }; 64];
                    let mut zs_stack = [const { MaybeUninit::<f64>::uninit() }; 64];
                    let mut xs_heap = Vec::new();
                    let mut zs_heap = Vec::new();
                    let (xs, zs): (&[f64], &[f64]) = if total <= 64 {
                        let mut index = 0usize;
                        for z in 0..vol.sz {
                            let base_z = vol.block_z(z) as f64 * xz;
                            for x in 0..vol.sx {
                                let base_x = vol.block_x(x) as f64 * xz;
                                xs_stack[index].write(base_x + out[index] as f64);
                                zs_stack[index].write(base_z + sz_buf[index] as f64);
                                index += 1;
                            }
                        }
                        unsafe {
                            (
                                std::slice::from_raw_parts(xs_stack.as_ptr() as *const f64, total),
                                std::slice::from_raw_parts(zs_stack.as_ptr() as *const f64, total),
                            )
                        }
                    } else {
                        xs_heap.reserve_exact(total);
                        zs_heap.reserve_exact(total);
                        let mut index = 0usize;
                        for z in 0..vol.sz {
                            let base_z = vol.block_z(z) as f64 * xz;
                            for x in 0..vol.sx {
                                let base_x = vol.block_x(x) as f64 * xz;
                                xs_heap.push(base_x + out[index] as f64);
                                zs_heap.push(base_z + sz_buf[index] as f64);
                                index += 1;
                            }
                        }
                        (&xs_heap, &zs_heap)
                    };
                    n.eval_points_y0(xs, zs, out);
                    ctx.put_buf(sz_buf);
                    return;
                }
                let mut index = 0usize;
                for z in 0..vol.sz {
                    let base_z = vol.block_z(z) as f64 * xz;
                    for x in 0..vol.sx {
                        let base_x = vol.block_x(x) as f64 * xz;
                        for y in 0..vol.sy {
                            let nx = base_x + out[index] as f64;
                            let ny = vol.block_y(y) as f64 * ys;
                            let nz = base_z + sz_buf[index] as f64;
                            out[index] = n.get_value(nx, ny, nz);
                            index += 1;
                        }
                    }
                }
                ctx.put_buf(sz_buf);
            }
            Node::ShiftedXyz {
                shift_x,
                shift_y,
                shift_z,
                noise,
                xz,
                y: ys,
            } => {
                self.volume(*shift_x, ctx, vol, out);
                let sy_buf = self.tmp(*shift_y, ctx, vol);
                let sz_buf = self.tmp(*shift_z, ctx, vol);
                let n = &self.noises[*noise];
                let mut index = 0usize;
                for z in 0..vol.sz {
                    let base_z = vol.block_z(z) as f64 * xz;
                    for x in 0..vol.sx {
                        let base_x = vol.block_x(x) as f64 * xz;
                        for y in 0..vol.sy {
                            let nx = base_x + out[index] as f64;
                            let ny = vol.block_y(y) as f64 * ys + sy_buf[index] as f64;
                            let nz = base_z + sz_buf[index] as f64;
                            out[index] = n.get_value(nx, ny, nz);
                            index += 1;
                        }
                    }
                }
                ctx.put_buf(sy_buf);
                ctx.put_buf(sz_buf);
            }
            Node::ShiftB { noise } => {
                let tv = Vol::with_step(vol.sz, vol.sx, 1, vol.mz, vol.mx, 0, vol.stz, vol.stx, 1);
                let mut tb = ctx.take_buf(tv.size());
                tb.fill(0.0);
                self.noises[*noise].add_to_volume(&mut tb, &tv, 0.25, 0.25, 4.0);
                for z in 0..vol.sz {
                    for x in 0..vol.sx {
                        let v = tb[tv.index(z, x, 0)];
                        for y in 0..vol.sy {
                            out[vol.index(x, y, z)] = v;
                        }
                    }
                }
                ctx.put_buf(tb);
            }
            Node::Gradient { axis: Axis::Y, .. } => {
                let node = &self.nodes[id as usize];
                let sy = vol.sy as usize;
                let cols = (vol.sx * vol.sz) as usize;
                for y in 0..vol.sy {
                    out[y as usize] = gradient_value(node, 0, vol.block_y(y), 0);
                }
                for col in 1..cols {
                    let dst = col * sy;
                    out.copy_within(0..sy, dst);
                }
            }
            Node::Gradient { .. } => {
                let node = &self.nodes[id as usize];
                for x in 0..vol.sx {
                    for z in 0..vol.sz {
                        for y in 0..vol.sy {
                            out[vol.index(x, y, z)] =
                                gradient_value(node, vol.block_x(x), vol.block_y(y), vol.block_z(z));
                        }
                    }
                }
            }
            Node::Interpolated(info) => self.interp_volume(info, ctx, vol, out),
            Node::FindTopSurface {
                density,
                upper,
                lower,
                cell_height,
            } => {
                if vol.sy == 1 && vol.my == 0 {
                    self.find_top_surface_volume(*density, *upper, *lower, *cell_height, ctx, vol, out);
                } else {
                    // YSampler: evaluate on a single-row volume at y = 0, then broadcast down Y.
                    let row = Vol::with_step(vol.sx, 1, vol.sz, vol.mx, 0, vol.mz, vol.stx, vol.sty, vol.stz);
                    let mut buf = ctx.take_buf(row.size());
                    self.find_top_surface_volume(*density, *upper, *lower, *cell_height, ctx, &row, &mut buf);
                    for z in 0..vol.sz {
                        for x in 0..vol.sx {
                            let v = buf[row.index(x, 0, z)];
                            for y in 0..vol.sy {
                                out[vol.index(x, y, z)] = v;
                            }
                        }
                    }
                    ctx.put_buf(buf);
                }
            }
            Node::Cache { id: cache_id, input } => {
                self.cache_volume(*cache_id, *input, ctx, vol, out)
            }
            Node::EndOuterIslands(noise) => {
                for z in 0..vol.sz {
                    let bz = vol.block_z(z);
                    for x in 0..vol.sx {
                        let bx = vol.block_x(x);
                        let v = (end_island_height(noise, bx / 8, bz / 8) - 8.0) / 128.0;
                        let start = vol.index(x, 0, z);
                        out[start..start + vol.sy as usize].fill(v);
                    }
                }
            }
            Node::DistanceToPoint { x: px, y: py, z: pz, metric } => {
                let mut index = 0usize;
                for z in 0..vol.sz {
                    let dz = (pz - vol.block_z(z)) as f32;
                    for x in 0..vol.sx {
                        let dx = (px - vol.block_x(x)) as f32;
                        for y in 0..vol.sy {
                            let dy = (py - vol.block_y(y)) as f32;
                            out[index] = metric.compute(dx, dy, dz);
                            index += 1;
                        }
                    }
                }
            }
            Node::Pow(base, exp) => {
                self.volume(*base, ctx, vol, out);
                let mut eb = ctx.take_buf(vol.size());
                self.volume(*exp, ctx, vol, &mut eb);
                for (o, &e) in out.iter_mut().zip(eb.iter()) {
                    *o = (*o as f64).powf(e as f64) as f32;
                }
                ctx.put_buf(eb);
            }
            Node::PowConstBase(base, exp) => {
                self.volume(*exp, ctx, vol, out);
                for o in out.iter_mut() {
                    *o = base.powf(*o as f64) as f32;
                }
            }
            Node::PowConstExp(base, exp) => {
                self.volume(*base, ctx, vol, out);
                for o in out.iter_mut() {
                    *o = (*o as f64).powf(*exp) as f32;
                }
            }
            Node::Slice { axis, coord, input } => match axis {
                Axis::X => {
                    if vol.sx == 1 && vol.mx == *coord {
                        self.volume(*input, ctx, vol, out);
                    } else {
                        let iv = Vol::with_step(1, vol.sy, vol.sz, *coord, vol.my, vol.mz, vol.stx, vol.sty, vol.stz);
                        let mut ib = ctx.take_buf(iv.size());
                        self.volume(*input, ctx, &iv, &mut ib);
                        let sy = vol.sy as usize;
                        for z in 0..vol.sz {
                            let src = iv.index(0, 0, z);
                            for x in 0..vol.sx {
                                let dst = vol.index(x, 0, z);
                                out[dst..dst + sy].copy_from_slice(&ib[src..src + sy]);
                            }
                        }
                        ctx.put_buf(ib);
                    }
                }
                Axis::Y => {
                    if vol.sy == 1 && vol.my == *coord {
                        self.volume(*input, ctx, vol, out);
                    } else {
                        let iv = Vol::with_step(vol.sx, 1, vol.sz, vol.mx, *coord, vol.mz, vol.stx, vol.sty, vol.stz);
                        let mut ib = ctx.take_buf(iv.size());
                        self.volume(*input, ctx, &iv, &mut ib);
                        let sy = vol.sy as usize;
                        for z in 0..vol.sz {
                            for x in 0..vol.sx {
                                let v = ib[iv.index(x, 0, z)];
                                let dst = vol.index(x, 0, z);
                                out[dst..dst + sy].fill(v);
                            }
                        }
                        ctx.put_buf(ib);
                    }
                }
                Axis::Z => {
                    if vol.sz == 1 && vol.mz == *coord {
                        self.volume(*input, ctx, vol, out);
                    } else {
                        let iv = Vol::with_step(vol.sx, vol.sy, 1, vol.mx, vol.my, *coord, vol.stx, vol.sty, vol.stz);
                        let mut ib = ctx.take_buf(iv.size());
                        self.volume(*input, ctx, &iv, &mut ib);
                        let plane = (vol.sx * vol.sy) as usize;
                        for z in 0..vol.sz {
                            let dst = (z as usize) * plane;
                            out[dst..dst + plane].copy_from_slice(&ib[..plane]);
                        }
                        ctx.put_buf(ib);
                    }
                }
            },
            Node::SliceXz { x: sx, z: sz, input } => {
                if vol.sx == 1 && vol.sz == 1 && vol.mx == *sx && vol.mz == *sz {
                    self.volume(*input, ctx, vol, out);
                } else {
                    let iv = Vol::with_step(1, vol.sy, 1, *sx, vol.my, *sz, vol.stx, vol.sty, vol.stz);
                    let mut ib = ctx.take_buf(iv.size());
                    self.volume(*input, ctx, &iv, &mut ib);
                    let sy = vol.sy as usize;
                    let cols = (vol.sx * vol.sz) as usize;
                    for col in 0..cols {
                        let dst = col * sy;
                        out[dst..dst + sy].copy_from_slice(&ib[..sy]);
                    }
                    ctx.put_buf(ib);
                }
            }
            Node::RoundInt(op, input) => {
                self.volume(*input, ctx, vol, out);
                for o in out.iter_mut() {
                    *o = op.apply(*o);
                }
            }
            Node::Round(op, input, multiple) => {
                self.volume(*input, ctx, vol, out);
                let mut mb = ctx.take_buf(vol.size());
                self.volume(*multiple, ctx, vol, &mut mb);
                for (o, &m) in out.iter_mut().zip(mb.iter()) {
                    if m != 0.0 {
                        *o = op.apply(*o / m) * m;
                    }
                }
                ctx.put_buf(mb);
            }
        }
    }

    /// `FindTopSurfaceFunction.Sampler.sampleVolume` on a volume with `sizeY == 1`.
    #[allow(clippy::too_many_arguments)]
    fn find_top_surface_volume(
        &self,
        density: u32,
        upper: u32,
        lower: i32,
        cell_height: i32,
        ctx: &mut Ctx,
        vol: &Vol,
        out: &mut [f32],
    ) {
        self.volume(upper, ctx, vol, out);
        let mut index = 0usize;
        for z in 0..vol.sz {
            let bz = vol.block_z(z);
            for x in 0..vol.sx {
                let bx = vol.block_x(x);
                let ub = out[index];
                out[index] = self.find_surface(density, ctx, bx, bz, ub, lower, cell_height);
                index += 1;
            }
        }
    }

    /// Evaluates `id` only at elements where `mask[i] == want`, leaving other elements of `out` untouched.
    #[inline]
    fn volume_masked(&self, id: u32, ctx: &mut Ctx, vol: &Vol, mask: &[u8], want: u8, out: &mut [f32]) {
        self.volume_masked_impl::<false>(id, ctx, vol, mask, want, out);
    }

    #[inline]
    fn volume_masked_bit(&self, id: u32, ctx: &mut Ctx, vol: &Vol, mask: &[u8], bit: u8, out: &mut [f32]) {
        self.volume_masked_impl::<true>(id, ctx, vol, mask, bit, out);
    }

    #[allow(clippy::too_many_arguments)]
    fn volume_masked_impl<const BITMASK: bool>(
        &self,
        id: u32,
        ctx: &mut Ctx,
        vol: &Vol,
        mask: &[u8],
        arg: u8,
        out: &mut [f32],
    ) {
        debug_assert_eq!(out.len(), vol.size());
        debug_assert_eq!(mask.len(), vol.size());
        #[inline]
        fn m_match<const BITMASK: bool>(m: u8, arg: u8) -> bool {
            if BITMASK {
                (m & arg) != 0
            } else {
                m == arg
            }
        }
        if !self.supports_masked[id as usize] {
            let sy = vol.sy as usize;
            let cols = (vol.sx * vol.sz) as usize;
            let mut y_lo = vol.sy;
            let mut y_hi = -1i32;
            for col in 0..cols {
                let base = col * sy;
                for iy in 0..sy {
                    if m_match::<BITMASK>(mask[base + iy], arg) {
                        let yi = iy as i32;
                        y_lo = y_lo.min(yi);
                        y_hi = y_hi.max(yi);
                    }
                }
            }
            if y_hi < 0 {
                return;
            }
            let (sub, buf) = self.eval_y_band(id, ctx, vol, y_lo, y_hi);
            let c_off = y_lo as usize;
            let c_sy = sub.sy as usize;
            for col in 0..cols {
                let base = col * sy;
                let b_col = col * c_sy;
                for iy in y_lo as usize..=y_hi as usize {
                    if m_match::<BITMASK>(mask[base + iy], arg) {
                        out[base + iy] = buf[b_col + iy - c_off];
                    }
                }
            }
            ctx.put_buf(buf);
            return;
        }
        match &self.nodes[id as usize] {
            Node::Const(c) | Node::Opaque(c) => {
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m_match::<BITMASK>(m, arg) {
                        *o = *c;
                    }
                }
            }
            Node::Passthrough(a) => self.volume_masked_impl::<BITMASK>(*a, ctx, vol, mask, arg, out),
            Node::BlendAlpha => ctx.fill_blend_alpha_masked::<BITMASK>(vol, mask, arg, out),
            Node::BlendOffset => ctx.fill_blend_offset_masked::<BITMASK>(vol, mask, arg, out),
            Node::BlendDensity(a) => {
                self.volume_masked_impl::<BITMASK>(*a, ctx, vol, mask, arg, out);
                ctx.apply_blend_density_masked::<BITMASK>(vol, mask, arg, out);
            }
            Node::Beardifier => ctx.fill_beardifier_masked::<BITMASK>(vol, mask, arg, out),
            Node::NoiseSample { noise, xz, y: ys } => {
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m_match::<BITMASK>(m, arg) {
                        *o = 0.0;
                    }
                }
                if BITMASK {
                    self.noises[*noise].add_to_volume_masked_bit(out, vol, *xz, *ys, 1.0, mask, arg);
                } else {
                    self.noises[*noise].add_to_volume_masked(out, vol, *xz, *ys, 1.0, mask, arg);
                }
            }
            Node::AddC(a, c) => {
                self.volume_masked_impl::<BITMASK>(*a, ctx, vol, mask, arg, out);
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m_match::<BITMASK>(m, arg) {
                        *o = *o + c;
                    }
                }
            }
            Node::SubC(c, r) => {
                self.volume_masked_impl::<BITMASK>(*r, ctx, vol, mask, arg, out);
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m_match::<BITMASK>(m, arg) {
                        *o = c - *o;
                    }
                }
            }
            Node::MulC(a, c) => {
                self.volume_masked_impl::<BITMASK>(*a, ctx, vol, mask, arg, out);
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m_match::<BITMASK>(m, arg) {
                        *o = *o * c;
                    }
                }
            }
            Node::DivC(c, r) => {
                self.volume_masked_impl::<BITMASK>(*r, ctx, vol, mask, arg, out);
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m_match::<BITMASK>(m, arg) {
                        *o = c / *o;
                    }
                }
            }
            Node::MinC(a, c) => {
                self.volume_masked_impl::<BITMASK>(*a, ctx, vol, mask, arg, out);
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m_match::<BITMASK>(m, arg) && *c < *o {
                        *o = *c;
                    }
                }
            }
            Node::MaxC(a, c) => {
                self.volume_masked_impl::<BITMASK>(*a, ctx, vol, mask, arg, out);
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m_match::<BITMASK>(m, arg) && *c > *o {
                        *o = *c;
                    }
                }
            }
            Node::Unary(op, a) => {
                self.volume_masked_impl::<BITMASK>(*a, ctx, vol, mask, arg, out);
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m_match::<BITMASK>(m, arg) {
                        *o = op.apply(*o);
                    }
                }
            }
            Node::Clamp(a, min, max) => {
                self.volume_masked_impl::<BITMASK>(*a, ctx, vol, mask, arg, out);
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m_match::<BITMASK>(m, arg) {
                        *o = clamp_f32(*o, *min, *max);
                    }
                }
            }
            Node::Add(a, b) => {
                if let Some(c) = self.const_val(*b) {
                    self.volume_masked_impl::<BITMASK>(*a, ctx, vol, mask, arg, out);
                    for (o, &m) in out.iter_mut().zip(mask) {
                        if m_match::<BITMASK>(m, arg) {
                            *o = *o + c;
                        }
                    }
                } else if let Some(c) = self.const_val(*a) {
                    self.volume_masked_impl::<BITMASK>(*b, ctx, vol, mask, arg, out);
                    for (o, &m) in out.iter_mut().zip(mask) {
                        if m_match::<BITMASK>(m, arg) {
                            *o = c + *o;
                        }
                    }
                } else {
                    self.volume_masked_impl::<BITMASK>(*a, ctx, vol, mask, arg, out);
                    let mut r = ctx.take_buf(vol.size());
                    self.volume_masked_impl::<BITMASK>(*b, ctx, vol, mask, arg, &mut r);
                    for ((o, &rv), &m) in out.iter_mut().zip(&r).zip(mask) {
                        if m_match::<BITMASK>(m, arg) {
                            *o = *o + rv;
                        }
                    }
                    ctx.put_buf(r);
                }
            }
            Node::Sub(a, b) => {
                if let Some(c) = self.const_val(*b) {
                    self.volume_masked_impl::<BITMASK>(*a, ctx, vol, mask, arg, out);
                    for (o, &m) in out.iter_mut().zip(mask) {
                        if m_match::<BITMASK>(m, arg) {
                            *o = *o + (-c);
                        }
                    }
                } else if let Some(c) = self.const_val(*a) {
                    self.volume_masked_impl::<BITMASK>(*b, ctx, vol, mask, arg, out);
                    for (o, &m) in out.iter_mut().zip(mask) {
                        if m_match::<BITMASK>(m, arg) {
                            *o = c + (-*o);
                        }
                    }
                } else {
                    self.volume_masked_impl::<BITMASK>(*a, ctx, vol, mask, arg, out);
                    let mut r = ctx.take_buf(vol.size());
                    self.volume_masked_impl::<BITMASK>(*b, ctx, vol, mask, arg, &mut r);
                    for ((o, &rv), &m) in out.iter_mut().zip(&r).zip(mask) {
                        if m_match::<BITMASK>(m, arg) {
                            *o = *o + (-rv);
                        }
                    }
                    ctx.put_buf(r);
                }
            }
            Node::Mul(a, b) => {
                if let Some(c) = self.const_val(*b) {
                    self.volume_masked_impl::<BITMASK>(*a, ctx, vol, mask, arg, out);
                    for (o, &m) in out.iter_mut().zip(mask) {
                        if m_match::<BITMASK>(m, arg) {
                            *o = *o * c;
                        }
                    }
                } else if let Some(c) = self.const_val(*a) {
                    self.volume_masked_impl::<BITMASK>(*b, ctx, vol, mask, arg, out);
                    for (o, &m) in out.iter_mut().zip(mask) {
                        if m_match::<BITMASK>(m, arg) {
                            *o = c * *o;
                        }
                    }
                } else {
                    self.volume_masked_impl::<BITMASK>(*a, ctx, vol, mask, arg, out);
                    let mut r = ctx.take_buf(vol.size());
                    self.volume_masked_impl::<BITMASK>(*b, ctx, vol, mask, arg, &mut r);
                    for ((o, &rv), &m) in out.iter_mut().zip(&r).zip(mask) {
                        if m_match::<BITMASK>(m, arg) {
                            *o = *o * rv;
                        }
                    }
                    ctx.put_buf(r);
                }
            }
            Node::Min(a, b, right_min) => {
                self.volume_masked_impl::<BITMASK>(*a, ctx, vol, mask, arg, out);
                let total = vol.size();
                if *right_min != f32::NEG_INFINITY {
                    let mut sub_stack = [0u8; 2048];
                    let mut sub_heap = Vec::new();
                    let sub_mask: &mut [u8] = if total <= 2048 {
                        &mut sub_stack[..total]
                    } else {
                        sub_heap.resize(total, 0);
                        &mut sub_heap
                    };
                    let mut needed = 0usize;
                    for i in 0..total {
                        if m_match::<BITMASK>(mask[i], arg) && !(out[i] <= *right_min) {
                            sub_mask[i] = 1;
                            needed += 1;
                        }
                    }
                    if needed == 0 {
                        return;
                    }
                    let mut r = ctx.take_buf(total);
                    self.volume_masked_impl::<false>(*b, ctx, vol, sub_mask, 1, &mut r);
                    for i in 0..total {
                        if sub_mask[i] == 1 && r[i] < out[i] {
                            out[i] = r[i];
                        }
                    }
                    ctx.put_buf(r);
                } else {
                    let mut r = ctx.take_buf(total);
                    self.volume_masked_impl::<BITMASK>(*b, ctx, vol, mask, arg, &mut r);
                    for ((o, &rv), &m) in out.iter_mut().zip(&r).zip(mask) {
                        if m_match::<BITMASK>(m, arg) && rv < *o {
                            *o = rv;
                        }
                    }
                    ctx.put_buf(r);
                }
            }
            Node::Max(a, b, right_max) => {
                self.volume_masked_impl::<BITMASK>(*a, ctx, vol, mask, arg, out);
                let total = vol.size();
                if *right_max != f32::INFINITY {
                    let mut sub_stack = [0u8; 2048];
                    let mut sub_heap = Vec::new();
                    let sub_mask: &mut [u8] = if total <= 2048 {
                        &mut sub_stack[..total]
                    } else {
                        sub_heap.resize(total, 0);
                        &mut sub_heap
                    };
                    let mut needed = 0usize;
                    for i in 0..total {
                        if m_match::<BITMASK>(mask[i], arg) && !(out[i] >= *right_max) {
                            sub_mask[i] = 1;
                            needed += 1;
                        }
                    }
                    if needed == 0 {
                        return;
                    }
                    let mut r = ctx.take_buf(total);
                    self.volume_masked_impl::<false>(*b, ctx, vol, sub_mask, 1, &mut r);
                    for i in 0..total {
                        if sub_mask[i] == 1 && r[i] > out[i] {
                            out[i] = r[i];
                        }
                    }
                    ctx.put_buf(r);
                } else {
                    let mut r = ctx.take_buf(total);
                    self.volume_masked_impl::<BITMASK>(*b, ctx, vol, mask, arg, &mut r);
                    for ((o, &rv), &m) in out.iter_mut().zip(&r).zip(mask) {
                        if m_match::<BITMASK>(m, arg) && rv > *o {
                            *o = rv;
                        }
                    }
                    ctx.put_buf(r);
                }
            }
            Node::RangeChoice { input, min, max, in_range, out_range } => {
                let total = vol.size();
                let mut inp = ctx.take_buf(total);
                self.volume_masked_impl::<BITMASK>(*input, ctx, vol, mask, arg, &mut inp);
                let mut sel_stack = [0u8; 2048];
                let mut sel_heap = Vec::new();
                let sel: &mut [u8] = if total <= 2048 {
                    &mut sel_stack[..total]
                } else {
                    sel_heap.resize(total, 0);
                    &mut sel_heap
                };
                let mut in_cnt = 0usize;
                let mut out_cnt = 0usize;
                for i in 0..total {
                    if m_match::<BITMASK>(mask[i], arg) {
                        let v = inp[i];
                        if v >= *min && v < *max {
                            sel[i] = 1;
                            in_cnt += 1;
                        } else {
                            sel[i] = 2;
                            out_cnt += 1;
                        }
                    }
                }
                ctx.put_buf(inp);
                if in_cnt > 0 {
                    self.volume_masked_impl::<false>(*in_range, ctx, vol, sel, 1, out);
                }
                if out_cnt > 0 {
                    self.volume_masked_impl::<false>(*out_range, ctx, vol, sel, 2, out);
                }
            }
            Node::IntervalSelect { input, thresholds, children } => {
                let total = vol.size();
                let mut inp = ctx.take_buf(total);
                self.volume_masked_impl::<BITMASK>(*input, ctx, vol, mask, arg, &mut inp);
                let count = children.len();
                let mut child_mask = 0u64;
                let mut sel_stack = [255u8; 2048];
                let mut sel_heap = Vec::new();
                let sel: &mut [u8] = if total <= 2048 {
                    &mut sel_stack[..total]
                } else {
                    sel_heap.resize(total, 255);
                    &mut sel_heap
                };
                for i in 0..total {
                    if m_match::<BITMASK>(mask[i], arg) {
                        let ci = select_index(thresholds, count, inp[i]);
                        sel[i] = ci as u8;
                        child_mask |= 1u64 << ci;
                    }
                }
                ctx.put_buf(inp);
                for (ci, &ch) in children.iter().enumerate() {
                    if (child_mask & (1u64 << ci)) != 0 {
                        self.volume_masked_impl::<false>(ch, ctx, vol, sel, ci as u8, out);
                    }
                }
            }
            Node::Gradient { axis: Axis::Y, .. } => {
                let node = &self.nodes[id as usize];
                let sy = vol.sy as usize;
                let cols = (vol.sx * vol.sz) as usize;
                let mut y_vals = [0f32; 512];
                let mut y_heap = Vec::new();
                let yv: &mut [f32] = if sy <= 512 {
                    &mut y_vals[..sy]
                } else {
                    y_heap.resize(sy, 0.0);
                    &mut y_heap
                };
                let mut computed = [false; 512];
                for col in 0..cols {
                    let base = col * sy;
                    for iy in 0..sy {
                        if m_match::<BITMASK>(mask[base + iy], arg) {
                            let val = if sy <= 512 {
                                if !computed[iy] {
                                    yv[iy] = gradient_value(node, 0, vol.block_y(iy as i32), 0);
                                    computed[iy] = true;
                                }
                                yv[iy]
                            } else {
                                gradient_value(node, 0, vol.block_y(iy as i32), 0)
                            };
                            out[base + iy] = val;
                        }
                    }
                }
            }
            Node::Gradient { .. } => {
                let node = &self.nodes[id as usize];
                for z in 0..vol.sz {
                    let bz = vol.block_z(z);
                    for x in 0..vol.sx {
                        let bx = vol.block_x(x);
                        let base = vol.index(x, 0, z);
                        for y in 0..vol.sy {
                            let idx = base + y as usize;
                            if m_match::<BITMASK>(mask[idx], arg) {
                                out[idx] = gradient_value(node, bx, vol.block_y(y), bz);
                            }
                        }
                    }
                }
            }
            Node::Cache { id: cache_id, input } => {
                if ctx.cells.is_none() {
                    self.volume_masked_impl::<BITMASK>(*input, ctx, vol, mask, arg, out);
                    return;
                }
                if self.cache_y_free[*cache_id] {
                    let key_vol = Vol::with_step(vol.sx, 1, vol.sz, vol.mx, 0, vol.mz, vol.stx, 1, vol.stz);
                    let stale = {
                        let cell = &ctx.cells.as_ref().expect("caches enabled")[*cache_id];
                        cell.volume != Some(key_vol) || cell.buffer.is_empty()
                    };
                    if stale {
                        let mut buf = {
                            let cells = ctx.cells.as_mut().expect("caches enabled");
                            std::mem::take(&mut cells[*cache_id].buffer)
                        };
                        buf.resize(key_vol.size(), 0.0);
                        self.volume(*input, ctx, &key_vol, &mut buf);
                        let cells = ctx.cells.as_mut().expect("caches enabled");
                        cells[*cache_id].volume = Some(key_vol);
                        cells[*cache_id].buffer = buf;
                    }
                    let cell = &ctx.cells.as_ref().expect("caches enabled")[*cache_id];
                    let sy = vol.sy as usize;
                    for (col, &v) in cell.buffer.iter().enumerate() {
                        let start = col * sy;
                        for (o, &m) in out[start..start + sy].iter_mut().zip(&mask[start..start + sy]) {
                            if m_match::<BITMASK>(m, arg) {
                                *o = v;
                            }
                        }
                    }
                    return;
                }
                {
                    let cell = &ctx.cells.as_ref().expect("caches enabled")[*cache_id];
                    if !cell.buffer.is_empty() {
                        if cell.volume == Some(*vol) {
                            for ((o, &cv), &m) in out.iter_mut().zip(&cell.buffer).zip(mask) {
                                if m_match::<BITMASK>(m, arg) {
                                    *o = cv;
                                }
                            }
                            return;
                        }
                        if let Some(cv) = cell.volume {
                            if cv.mx == vol.mx
                                && cv.mz == vol.mz
                                && cv.sx == vol.sx
                                && cv.sz == vol.sz
                                && cv.stx == vol.stx
                                && cv.sty == vol.sty
                                && cv.stz == vol.stz
                                && vol.my >= cv.my
                                && vol.max_block_y() <= cv.max_block_y()
                                && (vol.my - cv.my) % cv.sty == 0
                            {
                                let y_off = ((vol.my - cv.my) / cv.sty) as usize;
                                let c_sy = cv.sy as usize;
                                let v_sy = vol.sy as usize;
                                let cols = (vol.sx * vol.sz) as usize;
                                for col in 0..cols {
                                    let src = col * c_sy + y_off;
                                    let dst = col * v_sy;
                                    for ((o, &cv), &m) in out[dst..dst + v_sy]
                                        .iter_mut()
                                        .zip(&cell.buffer[src..src + v_sy])
                                        .zip(&mask[dst..dst + v_sy])
                                    {
                                        if m_match::<BITMASK>(m, arg) {
                                            *o = cv;
                                        }
                                    }
                                }
                                return;
                            }
                        }
                    }
                }
                let mut buf = {
                    let cells = ctx.cells.as_mut().expect("caches enabled");
                    std::mem::take(&mut cells[*cache_id].buffer)
                };
                buf.resize(vol.size(), 0.0);
                self.volume(*input, ctx, vol, &mut buf);
                for ((o, &cv), &m) in out.iter_mut().zip(&buf).zip(mask) {
                    if m_match::<BITMASK>(m, arg) {
                        *o = cv;
                    }
                }
                let cells = ctx.cells.as_mut().expect("caches enabled");
                cells[*cache_id].volume = Some(*vol);
                cells[*cache_id].buffer = buf;
            }
            _ => unreachable!("guarded by supports_masked"),
        }
    }

    fn peel_interp_info(&self, id: u32) -> Option<(InterpInfo, Option<usize>)> {
        let mut cur = id;
        let mut cache = None;
        loop {
            match &self.nodes[cur as usize] {
                Node::Passthrough(inner) => cur = *inner,
                Node::Cache { id: cid, input } if cache.is_none() => {
                    cache = Some(*cid);
                    cur = *input;
                }
                Node::Interpolated(info) => return Some((info.clone(), cache)),
                _ => return None,
            }
        }
    }

    fn try_collect_cell_expr(
        &self,
        id: u32,
        cxz: i32,
        cy: i32,
        leaves: &mut Vec<u32>,
        visited: &mut usize,
    ) -> bool {
        *visited += 1;
        if *visited > 32 {
            return false;
        }
        match &self.nodes[id as usize] {
            Node::Const(_) | Node::Opaque(_) => true,
            Node::Passthrough(a)
            | Node::BlendDensity(a)
            | Node::AddC(a, _)
            | Node::SubC(_, a)
            | Node::MulC(a, _)
            | Node::MinC(a, _)
            | Node::MaxC(a, _)
            | Node::Unary(_, a)
            | Node::Clamp(a, _, _) => self.try_collect_cell_expr(*a, cxz, cy, leaves, visited),
            Node::Add(a, b) | Node::Sub(a, b) | Node::Mul(a, b) | Node::Min(a, b, _) | Node::Max(a, b, _) => {
                self.try_collect_cell_expr(*a, cxz, cy, leaves, visited)
                    && self.try_collect_cell_expr(*b, cxz, cy, leaves, visited)
            }
            Node::Interpolated(info) => {
                if info.cell_xz == cxz && info.cell_y == cy {
                    if !leaves.contains(&id) {
                        if leaves.len() >= 8 {
                            return false;
                        }
                        leaves.push(id);
                    }
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    fn eval_cell_expr_buf(
        &self,
        id: u32,
        leaves: &[u32],
        leaf_bufs: &[[f32; 128]],
        len: usize,
        dst: &mut [f32; 128],
    ) {
        match &self.nodes[id as usize] {
            Node::Const(c) | Node::Opaque(c) => dst[..len].fill(*c),
            Node::Passthrough(a) | Node::BlendDensity(a) => self.eval_cell_expr_buf(*a, leaves, leaf_bufs, len, dst),
            Node::Interpolated(_) => {
                let li = leaves.iter().position(|&x| x == id).expect("collected leaf");
                dst[..len].copy_from_slice(&leaf_bufs[li][..len]);
            }
            Node::AddC(a, c) => {
                self.eval_cell_expr_buf(*a, leaves, leaf_bufs, len, dst);
                for o in &mut dst[..len] {
                    *o = *o + c;
                }
            }
            Node::SubC(c, r) => {
                self.eval_cell_expr_buf(*r, leaves, leaf_bufs, len, dst);
                for o in &mut dst[..len] {
                    *o = c - *o;
                }
            }
            Node::MulC(a, c) => {
                self.eval_cell_expr_buf(*a, leaves, leaf_bufs, len, dst);
                for o in &mut dst[..len] {
                    *o = *o * c;
                }
            }
            Node::MinC(a, c) => {
                self.eval_cell_expr_buf(*a, leaves, leaf_bufs, len, dst);
                for o in &mut dst[..len] {
                    if *c < *o {
                        *o = *c;
                    }
                }
            }
            Node::MaxC(a, c) => {
                self.eval_cell_expr_buf(*a, leaves, leaf_bufs, len, dst);
                for o in &mut dst[..len] {
                    if *c > *o {
                        *o = *c;
                    }
                }
            }
            Node::Unary(op, a) => {
                self.eval_cell_expr_buf(*a, leaves, leaf_bufs, len, dst);
                for o in &mut dst[..len] {
                    *o = op.apply(*o);
                }
            }
            Node::Clamp(a, min, max) => {
                self.eval_cell_expr_buf(*a, leaves, leaf_bufs, len, dst);
                for o in &mut dst[..len] {
                    *o = clamp_f32(*o, *min, *max);
                }
            }
            Node::Add(a, b) => {
                if let Some(c) = self.const_val(*b) {
                    self.eval_cell_expr_buf(*a, leaves, leaf_bufs, len, dst);
                    for o in &mut dst[..len] {
                        *o = *o + c;
                    }
                } else if let Some(c) = self.const_val(*a) {
                    self.eval_cell_expr_buf(*b, leaves, leaf_bufs, len, dst);
                    for o in &mut dst[..len] {
                        *o = c + *o;
                    }
                } else {
                    self.eval_cell_expr_buf(*a, leaves, leaf_bufs, len, dst);
                    let mut rhs = [0.0f32; 128];
                    self.eval_cell_expr_buf(*b, leaves, leaf_bufs, len, &mut rhs);
                    for i in 0..len {
                        dst[i] = dst[i] + rhs[i];
                    }
                }
            }
            Node::Sub(a, b) => {
                if let Some(c) = self.const_val(*b) {
                    self.eval_cell_expr_buf(*a, leaves, leaf_bufs, len, dst);
                    for o in &mut dst[..len] {
                        *o = *o + (-c);
                    }
                } else if let Some(c) = self.const_val(*a) {
                    self.eval_cell_expr_buf(*b, leaves, leaf_bufs, len, dst);
                    for o in &mut dst[..len] {
                        *o = c + (-*o);
                    }
                } else {
                    self.eval_cell_expr_buf(*a, leaves, leaf_bufs, len, dst);
                    let mut rhs = [0.0f32; 128];
                    self.eval_cell_expr_buf(*b, leaves, leaf_bufs, len, &mut rhs);
                    for i in 0..len {
                        dst[i] = dst[i] + (-rhs[i]);
                    }
                }
            }
            Node::Mul(a, b) => {
                if let Some(c) = self.const_val(*b) {
                    self.eval_cell_expr_buf(*a, leaves, leaf_bufs, len, dst);
                    for o in &mut dst[..len] {
                        *o = *o * c;
                    }
                } else if let Some(c) = self.const_val(*a) {
                    self.eval_cell_expr_buf(*b, leaves, leaf_bufs, len, dst);
                    for o in &mut dst[..len] {
                        *o = c * *o;
                    }
                } else {
                    self.eval_cell_expr_buf(*a, leaves, leaf_bufs, len, dst);
                    let mut rhs = [0.0f32; 128];
                    self.eval_cell_expr_buf(*b, leaves, leaf_bufs, len, &mut rhs);
                    for i in 0..len {
                        dst[i] = dst[i] * rhs[i];
                    }
                }
            }
            Node::Min(a, b, _) => {
                self.eval_cell_expr_buf(*a, leaves, leaf_bufs, len, dst);
                let mut rhs = [0.0f32; 128];
                self.eval_cell_expr_buf(*b, leaves, leaf_bufs, len, &mut rhs);
                for i in 0..len {
                    if rhs[i] < dst[i] {
                        dst[i] = rhs[i];
                    }
                }
            }
            Node::Max(a, b, _) => {
                self.eval_cell_expr_buf(*a, leaves, leaf_bufs, len, dst);
                let mut rhs = [0.0f32; 128];
                self.eval_cell_expr_buf(*b, leaves, leaf_bufs, len, &mut rhs);
                for i in 0..len {
                    if rhs[i] > dst[i] {
                        dst[i] = rhs[i];
                    }
                }
            }
            _ => unreachable!("guarded by try_collect_cell_expr"),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn coarse_grid_spec(vol: &Vol, cxz: i32, cy: i32) -> (Vol, i32, i32, i32) {
        let min_cell_x = vol.mx.div_euclid(cxz);
        let min_cell_y = vol.my.div_euclid(cy);
        let min_cell_z = vol.mz.div_euclid(cxz);
        let count_x = vol.max_block_x().div_euclid(cxz) - min_cell_x + 1;
        let count_y = vol.max_block_y().div_euclid(cy) - min_cell_y + 1;
        let count_z = vol.max_block_z().div_euclid(cxz) - min_cell_z + 1;
        let extra = |max: i32, cell: i32, count: i32| {
            if max.rem_euclid(cell) == 0 { count } else { count + 1 }
        };
        let cell_vol = Vol::with_step(
            extra(vol.max_block_x(), cxz, count_x),
            extra(vol.max_block_y(), cy, count_y),
            extra(vol.max_block_z(), cxz, count_z),
            min_cell_x * cxz,
            min_cell_y * cy,
            min_cell_z * cxz,
            cxz,
            cy,
            cxz,
        );
        (cell_vol, count_x, count_y, count_z)
    }

    #[allow(clippy::too_many_arguments)]
    fn range_choice_coarse(
        &self,
        info: &InterpInfo,
        min: f32,
        max: f32,
        c_const: f32,
        expr_id: u32,
        expr_when_in: bool,
        leaves: &[u32],
        ctx: &mut Ctx,
        vol: &Vol,
        out: &mut [f32],
    ) {
        let (cell_vol, count_x, count_y, count_z) = Self::coarse_grid_spec(vol, info.cell_xz, info.cell_y);
        let mut inp_coarse = ctx.take_buf(cell_vol.size());
        self.volume(info.input, ctx, &cell_vol, &mut inp_coarse);

        let n_cells = (count_x * count_y * count_z) as usize;
        let mut cell_state_stack = [0u8; 1024];
        let mut cell_state_heap = Vec::new();
        let cell_state: &mut [u8] = if n_cells <= 1024 {
            &mut cell_state_stack[..n_cells]
        } else {
            cell_state_heap.resize(n_cells, 0);
            &mut cell_state_heap
        };

        let mut vmask_stack = [0u8; 2048];
        let mut vmask_heap = Vec::new();
        let v_size = cell_vol.size();
        let vmask: &mut [u8] = if v_size <= 2048 {
            &mut vmask_stack[..v_size]
        } else {
            vmask_heap.resize(v_size, 0);
            &mut vmask_heap
        };

        let mut active_verts = 0usize;
        let mut active_cells = 0usize;
        let mut cell_idx = 0usize;
        for cz in 0..count_z {
            let next_z = (cz + 1).min(cell_vol.sz - 1);
            for cx in 0..count_x {
                let next_x = (cx + 1).min(cell_vol.sx - 1);
                for cy_ in 0..count_y {
                    let next_y = (cy_ + 1).min(cell_vol.sy - 1);
                    let idxs = [
                        cell_vol.index(cx, cy_, cz),
                        cell_vol.index(next_x, cy_, cz),
                        cell_vol.index(cx, next_y, cz),
                        cell_vol.index(next_x, next_y, cz),
                        cell_vol.index(cx, cy_, next_z),
                        cell_vol.index(next_x, cy_, next_z),
                        cell_vol.index(cx, next_y, next_z),
                        cell_vol.index(next_x, next_y, next_z),
                    ];
                    let mut cmin = f32::INFINITY;
                    let mut cmax = f32::NEG_INFINITY;
                    let mut finite = true;
                    for &k in &idxs {
                        let v = inp_coarse[k];
                        if !v.is_finite() {
                            finite = false;
                            break;
                        }
                        cmin = cmin.min(v);
                        cmax = cmax.max(v);
                    }
                    let state = if finite {
                        let eps = cmin.abs().max(cmax.abs()) * 1e-4 + 1e-5;
                        if cmin - eps >= min && cmax + eps < max {
                            if expr_when_in { 2 } else { 0 }
                        } else if cmax + eps < min || cmin - eps >= max {
                            if expr_when_in { 0 } else { 2 }
                        } else {
                            1
                        }
                    } else {
                        1
                    };
                    cell_state[cell_idx] = state;
                    cell_idx += 1;
                    if state != 0 {
                        active_cells += 1;
                        for &k in &idxs {
                            if vmask[k] == 0 {
                                vmask[k] = 1;
                                active_verts += 1;
                            }
                        }
                    }
                }
            }
        }
        if active_cells == 0 {
            ctx.put_buf(inp_coarse);
            out.fill(c_const);
            return;
        }

        let mut leaf_infos = Vec::with_capacity(leaves.len());
        let mut leaf_coarse = Vec::with_capacity(leaves.len());
        let sparse = active_verts * 100 < v_size * 65;
        for &lid in leaves {
            let Node::Interpolated(linfo) = &self.nodes[lid as usize] else {
                unreachable!("collected leaf")
            };
            let mut buf = ctx.take_buf(v_size);
            if sparse && self.supports_masked[linfo.input as usize] {
                self.volume_masked(linfo.input, ctx, &cell_vol, vmask, 1, &mut buf);
            } else {
                self.volume(linfo.input, ctx, &cell_vol, &mut buf);
            }
            leaf_infos.push(linfo.clone());
            leaf_coarse.push(buf);
        }

        out.fill(c_const);
        let mut in_cell = [0.0f32; 128];
        let mut expr_cell = [0.0f32; 128];
        let mut leaf_cells = [[0.0f32; 128]; 8];

        let mut cell_idx = 0usize;
        for cz in 0..count_z {
            let next_z = (cz + 1).min(cell_vol.sz - 1);
            let cout_z = cell_vol.block_z(cz) - vol.mz;
            let bz0 = cout_z.max(0);
            let bz1 = (cout_z + info.cell_xz.min(vol.sz - cout_z) - 1).min(vol.sz - 1);
            let nz = bz1 - bz0 + 1;
            for cx in 0..count_x {
                let next_x = (cx + 1).min(cell_vol.sx - 1);
                let cout_x = cell_vol.block_x(cx) - vol.mx;
                let bx0 = cout_x.max(0);
                let bx1 = (cout_x + info.cell_xz.min(vol.sx - cout_x) - 1).min(vol.sx - 1);
                let nx = bx1 - bx0 + 1;
                for cy_ in 0..count_y {
                    let st = cell_state[cell_idx];
                    cell_idx += 1;
                    if st == 0 {
                        continue;
                    }
                    let next_y = (cy_ + 1).min(cell_vol.sy - 1);
                    let cout_y = cell_vol.block_y(cy_) - vol.my;
                    let by0 = cout_y.max(0);
                    let by1 = (cout_y + info.cell_y.min(vol.sy - cout_y) - 1).min(vol.sy - 1);
                    let ny = by1 - by0 + 1;
                    if nx <= 0 || ny <= 0 || nz <= 0 {
                        continue;
                    }
                    let sub_vol = Vol::new(nx, ny, nz, vol.mx + bx0, vol.my + by0, vol.mz + bz0);
                    let cell_len = (nx * ny * nz) as usize;
                    let corners_of = |buf: &[f32]| -> [f32; 8] {
                        [
                            buf[cell_vol.index(cx, cy_, cz)],
                            buf[cell_vol.index(next_x, cy_, cz)],
                            buf[cell_vol.index(cx, next_y, cz)],
                            buf[cell_vol.index(next_x, next_y, cz)],
                            buf[cell_vol.index(cx, cy_, next_z)],
                            buf[cell_vol.index(next_x, cy_, next_z)],
                            buf[cell_vol.index(cx, next_y, next_z)],
                            buf[cell_vol.index(next_x, next_y, next_z)],
                        ]
                    };
                    for li in 0..leaves.len() {
                        fill_cell(
                            &mut leaf_cells[li][..cell_len],
                            &sub_vol,
                            &cell_vol,
                            &leaf_infos[li],
                            (cx, cy_, cz),
                            corners_of(&leaf_coarse[li]),
                        );
                    }
                    self.eval_cell_expr_buf(expr_id, leaves, &leaf_cells, cell_len, &mut expr_cell);
                    if st == 1 {
                        fill_cell(
                            &mut in_cell[..cell_len],
                            &sub_vol,
                            &cell_vol,
                            info,
                            (cx, cy_, cz),
                            corners_of(&inp_coarse),
                        );
                    }
                    let nx_u = nx as usize;
                    let ny_u = ny as usize;
                    for z in 0..nz {
                        let vz = bz0 + z;
                        for x in 0..nx {
                            let vbase = vol.index(bx0 + x, by0, vz);
                            let sbase = ((z as usize) * nx_u + x as usize) * ny_u;
                            for y in 0..ny_u {
                                if st == 2 || ((in_cell[sbase + y] >= min && in_cell[sbase + y] < max) == expr_when_in) {
                                    out[vbase + y] = expr_cell[sbase + y];
                                }
                            }
                        }
                    }
                }
            }
        }

        ctx.put_buf(inp_coarse);
        for b in leaf_coarse {
            ctx.put_buf(b);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn min_fused_coarse_range_choice(
        &self,
        info: &InterpInfo,
        min: f32,
        max: f32,
        out_range: u32,
        leaves: &[u32],
        ctx: &mut Ctx,
        vol: &Vol,
        out: &mut [f32],
    ) {
        let (cell_vol, count_x, count_y, count_z) = Self::coarse_grid_spec(vol, info.cell_xz, info.cell_y);
        let mut inp_coarse = ctx.take_buf(cell_vol.size());
        self.volume(info.input, ctx, &cell_vol, &mut inp_coarse);

        let (o_lo, _) = self.bounds[out_range as usize];
        let o_thresh = if o_lo.is_finite() {
            o_lo - (o_lo.abs() * 1e-4 + 1e-4)
        } else {
            f32::NEG_INFINITY
        };

        let n_cells = (count_x * count_y * count_z) as usize;
        let mut cell_state_stack = [0u8; 1024];
        let mut cell_state_heap = Vec::new();
        let cell_state: &mut [u8] = if n_cells <= 1024 {
            &mut cell_state_stack[..n_cells]
        } else {
            cell_state_heap.resize(n_cells, 0);
            &mut cell_state_heap
        };

        let mut vmask_stack = [0u8; 2048];
        let mut vmask_heap = Vec::new();
        let v_size = cell_vol.size();
        let vmask: &mut [u8] = if v_size <= 2048 {
            &mut vmask_stack[..v_size]
        } else {
            vmask_heap.resize(v_size, 0);
            &mut vmask_heap
        };

        let mut active_verts = 0usize;
        let mut active_cells = 0usize;
        let mut cell_idx = 0usize;
        for cz in 0..count_z {
            let next_z = (cz + 1).min(cell_vol.sz - 1);
            let cout_z = cell_vol.block_z(cz) - vol.mz;
            let bz0 = cout_z.max(0);
            let bz1 = (cout_z + info.cell_xz.min(vol.sz - cout_z) - 1).min(vol.sz - 1);
            for cx in 0..count_x {
                let next_x = (cx + 1).min(cell_vol.sx - 1);
                let cout_x = cell_vol.block_x(cx) - vol.mx;
                let bx0 = cout_x.max(0);
                let bx1 = (cout_x + info.cell_xz.min(vol.sx - cout_x) - 1).min(vol.sx - 1);
                for cy_ in 0..count_y {
                    let next_y = (cy_ + 1).min(cell_vol.sy - 1);
                    let idxs = [
                        cell_vol.index(cx, cy_, cz),
                        cell_vol.index(next_x, cy_, cz),
                        cell_vol.index(cx, next_y, cz),
                        cell_vol.index(next_x, next_y, cz),
                        cell_vol.index(cx, cy_, next_z),
                        cell_vol.index(next_x, cy_, next_z),
                        cell_vol.index(cx, next_y, next_z),
                        cell_vol.index(next_x, next_y, next_z),
                    ];
                    let mut cmin = f32::INFINITY;
                    let mut cmax = f32::NEG_INFINITY;
                    let mut finite = true;
                    for &k in &idxs {
                        let v = inp_coarse[k];
                        if !v.is_finite() {
                            finite = false;
                            break;
                        }
                        cmin = cmin.min(v);
                        cmax = cmax.max(v);
                    }
                    let mut state = if finite {
                        let eps = cmin.abs().max(cmax.abs()) * 1e-4 + 1e-5;
                        if cmin - eps >= min && cmax + eps < max {
                            0
                        } else if cmax + eps < min || cmin - eps >= max {
                            2
                        } else {
                            1
                        }
                    } else {
                        1
                    };
                    if state != 0 && o_thresh != f32::NEG_INFINITY {
                        let cout_y = cell_vol.block_y(cy_) - vol.my;
                        let by0 = cout_y.max(0);
                        let by1 = (cout_y + info.cell_y.min(vol.sy - cout_y) - 1).min(vol.sy - 1);
                        let ny = (by1 - by0 + 1) as usize;
                        let mut any_above = false;
                        if ny > 0 {
                            'scan: for z in bz0..=bz1 {
                                for x in bx0..=bx1 {
                                    let vbase = vol.index(x, by0, z);
                                    for &ov in &out[vbase..vbase + ny] {
                                        if !(ov <= o_thresh) {
                                            any_above = true;
                                            break 'scan;
                                        }
                                    }
                                }
                            }
                        }
                        if !any_above {
                            state = 0;
                        }
                    }
                    cell_state[cell_idx] = state;
                    cell_idx += 1;
                    if state != 0 {
                        active_cells += 1;
                        for &k in &idxs {
                            if vmask[k] == 0 {
                                vmask[k] = 1;
                                active_verts += 1;
                            }
                        }
                    }
                }
            }
        }
        if active_cells == 0 {
            ctx.put_buf(inp_coarse);
            return;
        }

        let mut leaf_infos = Vec::with_capacity(leaves.len());
        let mut leaf_coarse = Vec::with_capacity(leaves.len());
        let sparse = active_verts * 100 < v_size * 65;
        for &lid in leaves {
            let Node::Interpolated(linfo) = &self.nodes[lid as usize] else {
                unreachable!("collected leaf")
            };
            let mut buf = ctx.take_buf(v_size);
            if sparse && self.supports_masked[linfo.input as usize] {
                self.volume_masked(linfo.input, ctx, &cell_vol, vmask, 1, &mut buf);
            } else {
                self.volume(linfo.input, ctx, &cell_vol, &mut buf);
            }
            leaf_infos.push(linfo.clone());
            leaf_coarse.push(buf);
        }

        let mut in_cell = [0.0f32; 128];
        let mut expr_cell = [0.0f32; 128];
        let mut leaf_cells = [[0.0f32; 128]; 8];

        let mut cell_idx = 0usize;
        for cz in 0..count_z {
            let next_z = (cz + 1).min(cell_vol.sz - 1);
            let cout_z = cell_vol.block_z(cz) - vol.mz;
            let bz0 = cout_z.max(0);
            let bz1 = (cout_z + info.cell_xz.min(vol.sz - cout_z) - 1).min(vol.sz - 1);
            let nz = bz1 - bz0 + 1;
            for cx in 0..count_x {
                let next_x = (cx + 1).min(cell_vol.sx - 1);
                let cout_x = cell_vol.block_x(cx) - vol.mx;
                let bx0 = cout_x.max(0);
                let bx1 = (cout_x + info.cell_xz.min(vol.sx - cout_x) - 1).min(vol.sx - 1);
                let nx = bx1 - bx0 + 1;
                for cy_ in 0..count_y {
                    let st = cell_state[cell_idx];
                    cell_idx += 1;
                    if st == 0 {
                        continue;
                    }
                    let next_y = (cy_ + 1).min(cell_vol.sy - 1);
                    let cout_y = cell_vol.block_y(cy_) - vol.my;
                    let by0 = cout_y.max(0);
                    let by1 = (cout_y + info.cell_y.min(vol.sy - cout_y) - 1).min(vol.sy - 1);
                    let ny = by1 - by0 + 1;
                    if nx <= 0 || ny <= 0 || nz <= 0 {
                        continue;
                    }
                    let sub_vol = Vol::new(nx, ny, nz, vol.mx + bx0, vol.my + by0, vol.mz + bz0);
                    let cell_len = (nx * ny * nz) as usize;
                    let corners_of = |buf: &[f32]| -> [f32; 8] {
                        [
                            buf[cell_vol.index(cx, cy_, cz)],
                            buf[cell_vol.index(next_x, cy_, cz)],
                            buf[cell_vol.index(cx, next_y, cz)],
                            buf[cell_vol.index(next_x, next_y, cz)],
                            buf[cell_vol.index(cx, cy_, next_z)],
                            buf[cell_vol.index(next_x, cy_, next_z)],
                            buf[cell_vol.index(cx, next_y, next_z)],
                            buf[cell_vol.index(next_x, next_y, next_z)],
                        ]
                    };
                    for li in 0..leaves.len() {
                        fill_cell(
                            &mut leaf_cells[li][..cell_len],
                            &sub_vol,
                            &cell_vol,
                            &leaf_infos[li],
                            (cx, cy_, cz),
                            corners_of(&leaf_coarse[li]),
                        );
                    }
                    self.eval_cell_expr_buf(out_range, leaves, &leaf_cells, cell_len, &mut expr_cell);
                    if st == 1 {
                        fill_cell(
                            &mut in_cell[..cell_len],
                            &sub_vol,
                            &cell_vol,
                            info,
                            (cx, cy_, cz),
                            corners_of(&inp_coarse),
                        );
                    }
                    let nx_u = nx as usize;
                    let ny_u = ny as usize;
                    for z in 0..nz {
                        let vz = bz0 + z;
                        for x in 0..nx {
                            let vbase = vol.index(bx0 + x, by0, vz);
                            let sbase = ((z as usize) * nx_u + x as usize) * ny_u;
                            for y in 0..ny_u {
                                if st == 1 {
                                    let iv = in_cell[sbase + y];
                                    if iv >= min && iv < max {
                                        continue;
                                    }
                                }
                                let nv = expr_cell[sbase + y];
                                if nv < out[vbase + y] {
                                    out[vbase + y] = nv;
                                }
                            }
                        }
                    }
                }
            }
        }

        ctx.put_buf(inp_coarse);
        for b in leaf_coarse {
            ctx.put_buf(b);
        }
    }

    #[inline]
    fn tmp(&self, id: u32, ctx: &mut Ctx, vol: &Vol) -> Vec<f32> {
        let mut b = ctx.take_buf(vol.size());
        self.volume(id, ctx, vol, &mut b);
        b
    }

    #[inline]
    fn eval_y_band(&self, id: u32, ctx: &mut Ctx, vol: &Vol, y_lo: i32, y_hi: i32) -> (Vol, Vec<f32>) {
        let sub = Vol::with_step(
            vol.sx,
            y_hi - y_lo + 1,
            vol.sz,
            vol.mx,
            vol.block_y(y_lo),
            vol.mz,
            vol.stx,
            vol.sty,
            vol.stz,
        );
        let mut buf = ctx.take_buf(sub.size());
        self.volume(id, ctx, &sub, &mut buf);
        (sub, buf)
    }

    /// `InterpolatedFunction.Sampler.sampleValue`.
    fn interp_value(&self, info: &InterpInfo, ctx: &mut Ctx, x: i32, y: i32, z: i32) -> f32 {
        let xi = x.rem_euclid(info.cell_xz);
        let yi = y.rem_euclid(info.cell_y);
        let zi = z.rem_euclid(info.cell_xz);
        if xi == 0 && yi == 0 && zi == 0 {
            return self.value(info.input, ctx, x, y, z);
        }
        let vol = Vol::with_step(2, 2, 2, x - xi, y - yi, z - zi, info.cell_xz, info.cell_y, info.cell_xz);
        let mut b = [0f32; 8];
        self.volume(info.input, ctx, &vol, &mut b);
        // Index of (xx, yy, zz) in a 2x2x2 volume: yy + (xx + zz * 2) * 2.
        let at = |xx: usize, yy: usize, zz: usize| b[yy + (xx + zz * 2) * 2];
        lerp3(
            xi as f32 / info.cell_xz as f32,
            yi as f32 / info.cell_y as f32,
            zi as f32 / info.cell_xz as f32,
            at(0, 0, 0),
            at(1, 0, 0),
            at(0, 1, 0),
            at(1, 1, 0),
            at(0, 0, 1),
            at(1, 0, 1),
            at(0, 1, 1),
            at(1, 1, 1),
        )
    }

    /// `InterpolatedFunction.Sampler.sampleVolume`.
    fn interp_volume(&self, info: &InterpInfo, ctx: &mut Ctx, vol: &Vol, out: &mut [f32]) {
        let cxz = info.cell_xz;
        let cy = info.cell_y;
        if (vol.stx == cxz || vol.sx == 1)
            && (vol.sty == cy || vol.sy == 1)
            && (vol.stz == cxz || vol.sz == 1)
            && vol.mx.rem_euclid(cxz) == 0
            && vol.my.rem_euclid(cy) == 0
            && vol.mz.rem_euclid(cxz) == 0
        {
            self.volume(info.input, ctx, vol, out);
        } else if vol.stx == 1 && vol.sty == 1 && vol.stz == 1 {
            self.interp_block_step(info, ctx, vol, out);
        } else {
            let block_vol = Vol::with_step(
                vol.sx * vol.stx,
                vol.sy * vol.sty,
                vol.sz * vol.stz,
                vol.mx,
                vol.my,
                vol.mz,
                1,
                1,
                1,
            );
            let mut block = ctx.take_buf(block_vol.size());
            self.interp_block_step(info, ctx, &block_vol, &mut block);
            for z in 0..vol.sz {
                for x in 0..vol.sx {
                    for y in 0..vol.sy {
                        out[vol.index(x, y, z)] =
                            block[block_vol.index(x * vol.stx, y * vol.sty, z * vol.stz)];
                    }
                }
            }
            ctx.put_buf(block);
        }
    }

    /// `InterpolatedFunction.Sampler.sampleWithBlockStep`.
    fn interp_block_step(&self, info: &InterpInfo, ctx: &mut Ctx, vol: &Vol, out: &mut [f32]) {
        let cxz = info.cell_xz;
        let cy = info.cell_y;
        let min_cell_x = vol.mx.div_euclid(cxz);
        let min_cell_y = vol.my.div_euclid(cy);
        let min_cell_z = vol.mz.div_euclid(cxz);
        let max_cell_x = vol.max_block_x().div_euclid(cxz);
        let max_cell_y = vol.max_block_y().div_euclid(cy);
        let max_cell_z = vol.max_block_z().div_euclid(cxz);
        let count_x = max_cell_x - min_cell_x + 1;
        let count_y = max_cell_y - min_cell_y + 1;
        let count_z = max_cell_z - min_cell_z + 1;
        let extra = |max: i32, cell: i32, count: i32| {
            if max.rem_euclid(cell) == 0 {
                count
            } else {
                count + 1
            }
        };
        let cell_vol = Vol::with_step(
            extra(vol.max_block_x(), cxz, count_x),
            extra(vol.max_block_y(), cy, count_y),
            extra(vol.max_block_z(), cxz, count_z),
            min_cell_x * cxz,
            min_cell_y * cy,
            min_cell_z * cxz,
            cxz,
            cy,
            cxz,
        );
        let mut cb = ctx.take_buf(cell_vol.size());
        self.volume(info.input, ctx, &cell_vol, &mut cb);
        for cz in 0..count_z {
            let next_z = (cz + 1).min(cell_vol.sz - 1);
            for cx in 0..count_x {
                let next_x = (cx + 1).min(cell_vol.sx - 1);
                let mut v000 = cb[cell_vol.index(cx, 0, cz)];
                let mut v100 = cb[cell_vol.index(next_x, 0, cz)];
                let mut v001 = cb[cell_vol.index(cx, 0, next_z)];
                let mut v101 = cb[cell_vol.index(next_x, 0, next_z)];
                for cy_ in 0..count_y {
                    let next_y = (cy_ + 1).min(cell_vol.sy - 1);
                    let v010 = cb[cell_vol.index(cx, next_y, cz)];
                    let v110 = cb[cell_vol.index(next_x, next_y, cz)];
                    let v011 = cb[cell_vol.index(cx, next_y, next_z)];
                    let v111 = cb[cell_vol.index(next_x, next_y, next_z)];
                    fill_cell(
                        out,
                        vol,
                        &cell_vol,
                        info,
                        (cx, cy_, cz),
                        [v000, v100, v010, v110, v001, v101, v011, v111],
                    );
                    v000 = v010;
                    v100 = v110;
                    v001 = v011;
                    v101 = v111;
                }
            }
        }
        ctx.put_buf(cb);
    }

    /// `SamplerContext.sampleValueCached` (identity when caches are disabled).
    fn cache_value(&self, id: usize, input: u32, ctx: &mut Ctx, x: i32, y: i32, z: i32) -> f32 {
        if ctx.cells.is_none() {
            return self.value(input, ctx, x, y, z);
        }
        let y_eff = if self.cache_y_free[id] { 0 } else { y };
        let key = block_key(x, y_eff, z);
        let hit = {
            let cell = &ctx.cells.as_ref().expect("caches enabled")[id];
            if cell.value_key == key && !cell.value.is_nan() {
                return cell.value;
            }
            match cell.volume {
                Some(vol) if !cell.buffer.is_empty() => {
                    vol.index_of_block(x, y_eff, z).map(|i| cell.buffer[i])
                }
                _ => None,
            }
        };
        if let Some(v) = hit {
            return v;
        }
        let v = self.value(input, ctx, x, y_eff, z);
        let cells = ctx.cells.as_mut().expect("caches enabled");
        cells[id].value_key = key;
        cells[id].value = v;
        v
    }

    /// `SamplerContext.sampleVolumeCached`.
    fn cache_volume(&self, id: usize, input: u32, ctx: &mut Ctx, vol: &Vol, out: &mut [f32]) {
        if ctx.cells.is_none() {
            self.volume(input, ctx, vol, out);
            return;
        }
        if self.cache_y_free[id] {
            let key_vol = Vol::with_step(vol.sx, 1, vol.sz, vol.mx, 0, vol.mz, vol.stx, 1, vol.stz);
            let stale = {
                let cell = &ctx.cells.as_ref().expect("caches enabled")[id];
                cell.volume != Some(key_vol) || cell.buffer.is_empty()
            };
            if stale {
                let mut buf = {
                    let cells = ctx.cells.as_mut().expect("caches enabled");
                    std::mem::take(&mut cells[id].buffer)
                };
                buf.resize(key_vol.size(), 0.0);
                self.volume(input, ctx, &key_vol, &mut buf);
                let cells = ctx.cells.as_mut().expect("caches enabled");
                cells[id].volume = Some(key_vol);
                cells[id].buffer = buf;
            }
            let cell = &ctx.cells.as_ref().expect("caches enabled")[id];
            if vol.sy == 1 {
                out.copy_from_slice(&cell.buffer);
            } else {
                let sy = vol.sy as usize;
                for (col, &v) in cell.buffer.iter().enumerate() {
                    let start = col * sy;
                    out[start..start + sy].fill(v);
                }
            }
            return;
        }
        {
            let cell = &ctx.cells.as_ref().expect("caches enabled")[id];
            if !cell.buffer.is_empty() {
                if cell.volume == Some(*vol) {
                    out.copy_from_slice(&cell.buffer);
                    return;
                }
                if let Some(cv) = cell.volume {
                    if cv.mx == vol.mx
                        && cv.mz == vol.mz
                        && cv.sx == vol.sx
                        && cv.sz == vol.sz
                        && cv.stx == vol.stx
                        && cv.sty == vol.sty
                        && cv.stz == vol.stz
                        && vol.my >= cv.my
                        && vol.max_block_y() <= cv.max_block_y()
                        && (vol.my - cv.my) % cv.sty == 0
                    {
                        let y_off = ((vol.my - cv.my) / cv.sty) as usize;
                        let c_sy = cv.sy as usize;
                        let v_sy = vol.sy as usize;
                        let cols = (vol.sx * vol.sz) as usize;
                        for col in 0..cols {
                            let src = col * c_sy + y_off;
                            let dst = col * v_sy;
                            out[dst..dst + v_sy].copy_from_slice(&cell.buffer[src..src + v_sy]);
                        }
                        return;
                    }
                }
            }
        }
        let mut buf = {
            let cells = ctx.cells.as_mut().expect("caches enabled");
            std::mem::take(&mut cells[id].buffer)
        };
        buf.resize(vol.size(), 0.0);
        self.volume(input, ctx, vol, &mut buf);
        let cells = ctx.cells.as_mut().expect("caches enabled");
        cells[id].volume = Some(*vol);
        out.copy_from_slice(&buf);
        cells[id].buffer = buf;
    }
}

/// `GradientFunction` sampler `compute`, evaluated at one block position.
fn gradient_value(node: &Node, x: i32, y: i32, z: i32) -> f32 {
    let Node::Gradient {
        axis,
        tiling,
        from_coord,
        min_coord,
        max_coord,
        coord_range,
        from_value,
        factor,
    } = node
    else {
        unreachable!("gradient_value on a non-gradient node")
    };
    let coord = match axis {
        Axis::X => x,
        Axis::Y => y,
        Axis::Z => z,
    };
    match tiling {
        Tiling::ClampToEdge => {
            let rel = clamp_i(coord, *min_coord, *max_coord) - from_coord;
            from_value + (rel as f32) * factor
        }
        Tiling::Repeat => {
            let rel = coord - from_coord;
            from_value + (rel.rem_euclid(*coord_range) as f32) * factor
        }
        Tiling::MirroredRepeat => {
            let rel = coord - from_coord;
            let tile = rel.div_euclid(*coord_range);
            let local = rel - tile * coord_range;
            if (tile & 1) == 0 {
                from_value + (local as f32) * factor
            } else {
                from_value + ((coord_range - local) as f32) * factor
            }
        }
    }
}

/// `InterpolatedFunction.fillCell`: trilinear fill of one cell into the output volume.
#[allow(clippy::too_many_arguments)]
fn fill_cell(
    out: &mut [f32],
    ovol: &Vol,
    cell_vol: &Vol,
    info: &InterpInfo,
    cell: (i32, i32, i32),
    v: [f32; 8],
) {
    let (cx, cy_, cz) = cell;
    let [v000, v100, v010, v110, v001, v101, v011, v111] = v;
    let cell_out_x = cell_vol.block_x(cx) - ovol.mx;
    let cell_out_y = cell_vol.block_y(cy_) - ovol.my;
    let cell_out_z = cell_vol.block_z(cz) - ovol.mz;
    let x0 = 0.max(-cell_out_x);
    let y0 = 0.max(-cell_out_y);
    let z0 = 0.max(-cell_out_z);
    let x1 = info.cell_xz.min(ovol.sx - cell_out_x) - 1;
    let y1 = info.cell_y.min(ovol.sy - cell_out_y) - 1;
    let z1 = info.cell_xz.min(ovol.sz - cell_out_z) - 1;
    if (v000 != 0.0 || v000.to_bits() == 0)
        && v000.is_finite()
        && [v100, v010, v110, v001, v101, v011, v111]
            .iter()
            .all(|&u| u.to_bits() == v000.to_bits())
    {
        let ny = (y1 - y0 + 1) as usize;
        if ny > 0 {
            for z in z0..=z1 {
                let output_z = cell_out_z + z;
                for x in x0..=x1 {
                    let output_x = cell_out_x + x;
                    let idx = ovol.index(output_x, cell_out_y + y0, output_z);
                    out[idx..idx + ny].fill(v000);
                }
            }
        }
        return;
    }
    if info.cell_xz == 4 && info.cell_y == 8 && x0 == 0 && x1 == 3 && y0 == 0 && y1 == 7 && z0 == 0 && z1 == 3 {
        #[cfg(target_arch = "x86_64")]
        if crate::noise::has_avx2() {
            unsafe {
                fill_cell_4x8_avx2(out, ovol, cell_out_x, cell_out_y, cell_out_z, v);
            }
            return;
        }
        for z in 0..4 {
            let output_z = cell_out_z + z;
            let alpha_z = z as f32 * 0.25;
            let v00_ = lerp(alpha_z, v000, v001);
            let v01_ = lerp(alpha_z, v010, v011);
            let v10_ = lerp(alpha_z, v100, v101);
            let v11_ = lerp(alpha_z, v110, v111);
            for x in 0..4 {
                let output_x = cell_out_x + x;
                let alpha_x = x as f32 * 0.25;
                let v_0_ = lerp(alpha_x, v00_, v10_);
                let v_1_ = lerp(alpha_x, v01_, v11_);
                let value_step = (v_1_ - v_0_) * 0.125;
                let mut value = v_0_ + value_step * 0.0;
                let idx = ovol.index(output_x, cell_out_y, output_z);
                for slot in &mut out[idx..idx + 8] {
                    *slot = value;
                    value += value_step;
                }
            }
        }
        return;
    }
    for z in z0..=z1 {
        let output_z = cell_out_z + z;
        let alpha_z = z as f32 * info.inv_xz;
        let v00_ = lerp(alpha_z, v000, v001);
        let v01_ = lerp(alpha_z, v010, v011);
        let v10_ = lerp(alpha_z, v100, v101);
        let v11_ = lerp(alpha_z, v110, v111);
        for x in x0..=x1 {
            let output_x = cell_out_x + x;
            let alpha_x = x as f32 * info.inv_xz;
            let v_0_ = lerp(alpha_x, v00_, v10_);
            let v_1_ = lerp(alpha_x, v01_, v11_);
            let value_step = (v_1_ - v_0_) * info.inv_y;
            let mut value = v_0_ + value_step * (y0 as f32);
            let mut idx = ovol.index(output_x, cell_out_y + y0, output_z);
            for _ in y0..=y1 {
                out[idx] = value;
                idx += 1;
                value += value_step;
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn fill_cell_4x8_avx2(
    out: &mut [f32],
    ovol: &Vol,
    cell_out_x: i32,
    cell_out_y: i32,
    cell_out_z: i32,
    v: [f32; 8],
) {
    use std::arch::x86_64::*;
    let [v000, v100, v010, v110, v001, v101, v011, v111] = v;
    let c000 = _mm256_set1_ps(v000);
    let d00 = _mm256_set1_ps(v001 - v000);
    let c010 = _mm256_set1_ps(v010);
    let d01 = _mm256_set1_ps(v011 - v010);
    let c100 = _mm256_set1_ps(v100);
    let d10 = _mm256_set1_ps(v101 - v100);
    let c110 = _mm256_set1_ps(v110);
    let d11 = _mm256_set1_ps(v111 - v110);
    let alpha_x = _mm256_set_ps(0.75, 0.5, 0.25, 0.0, 0.75, 0.5, 0.25, 0.0);
    let inv8 = _mm256_set1_ps(0.125);
    let zero = _mm256_setzero_ps();

    for half in 0..2 {
        let z_base = half * 2;
        let az_lo = (z_base as f32) * 0.25;
        let az_hi = ((z_base + 1) as f32) * 0.25;
        let alpha_z = _mm256_set_ps(az_hi, az_hi, az_hi, az_hi, az_lo, az_lo, az_lo, az_lo);

        let v00_ = _mm256_add_ps(c000, _mm256_mul_ps(alpha_z, d00));
        let v01_ = _mm256_add_ps(c010, _mm256_mul_ps(alpha_z, d01));
        let v10_ = _mm256_add_ps(c100, _mm256_mul_ps(alpha_z, d10));
        let v11_ = _mm256_add_ps(c110, _mm256_mul_ps(alpha_z, d11));

        let v_0_ = _mm256_add_ps(v00_, _mm256_mul_ps(alpha_x, _mm256_sub_ps(v10_, v00_)));
        let v_1_ = _mm256_add_ps(v01_, _mm256_mul_ps(alpha_x, _mm256_sub_ps(v11_, v01_)));
        let step = _mm256_mul_ps(_mm256_sub_ps(v_1_, v_0_), inv8);

        let r0 = _mm256_add_ps(v_0_, _mm256_mul_ps(step, zero));
        let r1 = _mm256_add_ps(r0, step);
        let r2 = _mm256_add_ps(r1, step);
        let r3 = _mm256_add_ps(r2, step);
        let r4 = _mm256_add_ps(r3, step);
        let r5 = _mm256_add_ps(r4, step);
        let r6 = _mm256_add_ps(r5, step);
        let r7 = _mm256_add_ps(r6, step);

        let t0 = _mm256_unpacklo_ps(r0, r1);
        let t1 = _mm256_unpackhi_ps(r0, r1);
        let t2 = _mm256_unpacklo_ps(r2, r3);
        let t3 = _mm256_unpackhi_ps(r2, r3);
        let t4 = _mm256_unpacklo_ps(r4, r5);
        let t5 = _mm256_unpackhi_ps(r4, r5);
        let t6 = _mm256_unpacklo_ps(r6, r7);
        let t7 = _mm256_unpackhi_ps(r6, r7);

        let u0 = _mm256_shuffle_ps(t0, t2, 0x44);
        let u1 = _mm256_shuffle_ps(t0, t2, 0xEE);
        let u2 = _mm256_shuffle_ps(t1, t3, 0x44);
        let u3 = _mm256_shuffle_ps(t1, t3, 0xEE);
        let u4 = _mm256_shuffle_ps(t4, t6, 0x44);
        let u5 = _mm256_shuffle_ps(t4, t6, 0xEE);
        let u6 = _mm256_shuffle_ps(t5, t7, 0x44);
        let u7 = _mm256_shuffle_ps(t5, t7, 0xEE);

        let cols = [
            _mm256_permute2f128_ps(u0, u4, 0x20),
            _mm256_permute2f128_ps(u1, u5, 0x20),
            _mm256_permute2f128_ps(u2, u6, 0x20),
            _mm256_permute2f128_ps(u3, u7, 0x20),
            _mm256_permute2f128_ps(u0, u4, 0x31),
            _mm256_permute2f128_ps(u1, u5, 0x31),
            _mm256_permute2f128_ps(u2, u6, 0x31),
            _mm256_permute2f128_ps(u3, u7, 0x31),
        ];
        for (i, &col_vec) in cols.iter().enumerate() {
            let dz = (i >> 2) as i32;
            let dx = (i & 3) as i32;
            let idx = ovol.index(cell_out_x + dx, cell_out_y, cell_out_z + z_base + dz);
            let dst = &mut out[idx..idx + 8];
            unsafe {
                _mm256_storeu_ps(dst.as_mut_ptr(), col_vec);
            }
        }
    }
}
