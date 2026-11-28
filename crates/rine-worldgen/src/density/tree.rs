//! Compiled density tree. Every node has two evaluators that mirror the vanilla 26.3 sampler
//! classes: `value` (`DensitySampler.sampleValue`, one block) and `volume` (`sampleVolume`, a whole
//! `DensityVolume` into a flat buffer). The two paths are NOT interchangeable in vanilla: they
//! differ in signed zero (`MulSampler`/`DivSampler` short-circuit in `sampleValue`), in the
//! Perlin/Smeared gradient summation order, in `Interpolated` corner evaluation, and in
//! `ShiftB`/`NoiseFunction` amplitude placement. Each node keeps the branch of its Java class.

use crate::density::spline::{self, Sp};
use crate::volume::Vol;
use crate::mth::{clamp_f32, java_max, java_min, java_signum, lerp, lerp3};
use crate::noise::NoiseStack;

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
    Sign,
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
}

impl Ctx {
    pub fn uncached() -> Self {
        Self { cells: None, pool: Vec::new() }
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
        }
    }

    /// Clear cached keys/volumes while keeping backing buffer capacities and the scratch pool warm.
    pub fn reset(&mut self) {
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
            Node::Spline { .. } | Node::FindTopSurface { .. } => UNBOUNDED,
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
            Node::Const(_) | Node::Opaque(_) | Node::ShiftB { .. } => true,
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
            Node::Const(_) | Node::Opaque(_) | Node::Gradient { .. } => 1,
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
            | Node::Cache { .. } => true,
            Node::Passthrough(a)
            | Node::AddC(a, _)
            | Node::SubC(_, a)
            | Node::MulC(a, _)
            | Node::DivC(_, a)
            | Node::MinC(a, _)
            | Node::MaxC(a, _)
            | Node::Unary(_, a)
            | Node::Clamp(a, _, _) => Self::compute_supports_masked(nodes, *a, memo),
            Node::Add(a, b) | Node::Sub(a, b) | Node::Mul(a, b) => {
                Self::compute_supports_masked(nodes, *a, memo)
                    && Self::compute_supports_masked(nodes, *b, memo)
            }
            Node::IntervalSelect { input, children, .. } => {
                children.len() <= 64
                    && Self::compute_supports_masked(nodes, *input, memo)
                    && children.iter().all(|&c| Self::compute_supports_masked(nodes, c, memo))
            }
            Node::Div(_, _)
            | Node::Min(_, _, _)
            | Node::Max(_, _, _)
            | Node::Lerp(_, _, _)
            | Node::RangeChoice { .. }
            | Node::Spline { .. }
            | Node::ShiftedXz { .. }
            | Node::ShiftedXyz { .. }
            | Node::ShiftB { .. }
            | Node::Interpolated(_)
            | Node::FindTopSurface { .. } => false,
        };
        memo[id as usize] = Some(v);
        v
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
                self.volume(*a, ctx, vol, out);
                let sy = vol.sy as usize;
                let cols = (vol.sx * vol.sz) as usize;
                if *right_min != f32::NEG_INFINITY {
                    let mut b_lo = vol.sy;
                    let mut b_hi = -1i32;
                    for col in 0..cols {
                        let base = col * sy;
                        for iy in 0..sy {
                            if !(out[base + iy] <= *right_min) {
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
                for col in 0..cols {
                    let base = col * sy;
                    for iy in 0..sy {
                        let a = out[base + iy];
                        let y_i = iy as i32;
                        if a != 1.0 {
                            f_lo = f_lo.min(y_i);
                            f_hi = f_hi.max(y_i);
                        }
                        if a != 0.0 {
                            s_lo = s_lo.min(y_i);
                            s_hi = s_hi.max(y_i);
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
                        let ((f_sub, fb), (s_sub, sb)) = if (f_hi - f_lo) >= (s_hi - s_lo) {
                            let f = self.eval_y_band(*first, ctx, vol, f_lo, f_hi);
                            let s = self.eval_y_band(*second, ctx, vol, s_lo, s_hi);
                            (f, s)
                        } else {
                            let s = self.eval_y_band(*second, ctx, vol, s_lo, s_hi);
                            let f = self.eval_y_band(*first, ctx, vol, f_lo, f_hi);
                            (f, s)
                        };
                        let f_sy = f_sub.sy as usize;
                        let f_off = f_lo as usize;
                        let s_sy = s_sub.sy as usize;
                        let s_off = s_lo as usize;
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
                let inp = self.tmp(*input, ctx, vol);
                let sy = vol.sy as usize;
                let cols = (vol.sx * vol.sz) as usize;
                let mut in_lo = vol.sy;
                let mut in_hi = -1i32;
                let mut out_lo = vol.sy;
                let mut out_hi = -1i32;
                for col in 0..cols {
                    let base = col * sy;
                    for iy in 0..sy {
                        let v = inp[base + iy];
                        let y_i = iy as i32;
                        if v >= *min && v < *max {
                            in_lo = in_lo.min(y_i);
                            in_hi = in_hi.max(y_i);
                        } else {
                            out_lo = out_lo.min(y_i);
                            out_hi = out_hi.max(y_i);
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
                let total = vol.size();
                if children.len() <= 64 {
                    let mut inp = ctx.take_buf(total);
                    self.volume(*input, ctx, vol, &mut inp);
                    let count = children.len();
                    let sy = vol.sy as usize;
                    let cols = (vol.sx * vol.sz) as usize;
                    let mut lo = [vol.sy; 64];
                    let mut hi = [-1i32; 64];
                    let mut mask = 0u64;
                    let mut sel_stack = [255u8; 2048];
                    let mut sel_heap = Vec::new();
                    let sel: &mut [u8] = if total <= 2048 {
                        &mut sel_stack[..total]
                    } else {
                        sel_heap.resize(total, 255);
                        &mut sel_heap
                    };
                    for col in 0..cols {
                        let base = col * sy;
                        for iy in 0..sy {
                            let ci = select_index(thresholds, count, inp[base + iy]);
                            sel[base + iy] = ci as u8;
                            mask |= 1u64 << ci;
                            let y_i = iy as i32;
                            lo[ci] = lo[ci].min(y_i);
                            hi[ci] = hi[ci].max(y_i);
                        }
                    }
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
                        if self.supports_masked[ch as usize] {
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
    fn volume_masked(&self, id: u32, ctx: &mut Ctx, vol: &Vol, mask: &[u8], want: u8, out: &mut [f32]) {
        debug_assert_eq!(out.len(), vol.size());
        debug_assert_eq!(mask.len(), vol.size());
        if !self.supports_masked[id as usize] {
            let sy = vol.sy as usize;
            let cols = (vol.sx * vol.sz) as usize;
            let mut y_lo = vol.sy;
            let mut y_hi = -1i32;
            for col in 0..cols {
                let base = col * sy;
                for iy in 0..sy {
                    if mask[base + iy] == want {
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
                    if mask[base + iy] == want {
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
                    if m == want {
                        *o = *c;
                    }
                }
            }
            Node::Passthrough(a) => self.volume_masked(*a, ctx, vol, mask, want, out),
            Node::NoiseSample { noise, xz, y: ys } => {
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m == want {
                        *o = 0.0;
                    }
                }
                self.noises[*noise].add_to_volume_masked(out, vol, *xz, *ys, 1.0, mask, want);
            }
            Node::AddC(a, c) => {
                self.volume_masked(*a, ctx, vol, mask, want, out);
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m == want {
                        *o = *o + c;
                    }
                }
            }
            Node::SubC(c, r) => {
                self.volume_masked(*r, ctx, vol, mask, want, out);
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m == want {
                        *o = c - *o;
                    }
                }
            }
            Node::MulC(a, c) => {
                self.volume_masked(*a, ctx, vol, mask, want, out);
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m == want {
                        *o = *o * c;
                    }
                }
            }
            Node::DivC(c, r) => {
                self.volume_masked(*r, ctx, vol, mask, want, out);
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m == want {
                        *o = c / *o;
                    }
                }
            }
            Node::MinC(a, c) => {
                self.volume_masked(*a, ctx, vol, mask, want, out);
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m == want && *c < *o {
                        *o = *c;
                    }
                }
            }
            Node::MaxC(a, c) => {
                self.volume_masked(*a, ctx, vol, mask, want, out);
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m == want && *c > *o {
                        *o = *c;
                    }
                }
            }
            Node::Unary(op, a) => {
                self.volume_masked(*a, ctx, vol, mask, want, out);
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m == want {
                        *o = op.apply(*o);
                    }
                }
            }
            Node::Clamp(a, min, max) => {
                self.volume_masked(*a, ctx, vol, mask, want, out);
                for (o, &m) in out.iter_mut().zip(mask) {
                    if m == want {
                        *o = clamp_f32(*o, *min, *max);
                    }
                }
            }
            Node::Add(a, b) => {
                if let Some(c) = self.const_val(*b) {
                    self.volume_masked(*a, ctx, vol, mask, want, out);
                    for (o, &m) in out.iter_mut().zip(mask) {
                        if m == want {
                            *o = *o + c;
                        }
                    }
                } else if let Some(c) = self.const_val(*a) {
                    self.volume_masked(*b, ctx, vol, mask, want, out);
                    for (o, &m) in out.iter_mut().zip(mask) {
                        if m == want {
                            *o = c + *o;
                        }
                    }
                } else {
                    self.volume_masked(*a, ctx, vol, mask, want, out);
                    let mut r = ctx.take_buf(vol.size());
                    self.volume_masked(*b, ctx, vol, mask, want, &mut r);
                    for ((o, &rv), &m) in out.iter_mut().zip(&r).zip(mask) {
                        if m == want {
                            *o = *o + rv;
                        }
                    }
                    ctx.put_buf(r);
                }
            }
            Node::Sub(a, b) => {
                if let Some(c) = self.const_val(*b) {
                    self.volume_masked(*a, ctx, vol, mask, want, out);
                    for (o, &m) in out.iter_mut().zip(mask) {
                        if m == want {
                            *o = *o + (-c);
                        }
                    }
                } else if let Some(c) = self.const_val(*a) {
                    self.volume_masked(*b, ctx, vol, mask, want, out);
                    for (o, &m) in out.iter_mut().zip(mask) {
                        if m == want {
                            *o = c + (-*o);
                        }
                    }
                } else {
                    self.volume_masked(*a, ctx, vol, mask, want, out);
                    let mut r = ctx.take_buf(vol.size());
                    self.volume_masked(*b, ctx, vol, mask, want, &mut r);
                    for ((o, &rv), &m) in out.iter_mut().zip(&r).zip(mask) {
                        if m == want {
                            *o = *o + (-rv);
                        }
                    }
                    ctx.put_buf(r);
                }
            }
            Node::Mul(a, b) => {
                if let Some(c) = self.const_val(*b) {
                    self.volume_masked(*a, ctx, vol, mask, want, out);
                    for (o, &m) in out.iter_mut().zip(mask) {
                        if m == want {
                            *o = *o * c;
                        }
                    }
                } else if let Some(c) = self.const_val(*a) {
                    self.volume_masked(*b, ctx, vol, mask, want, out);
                    for (o, &m) in out.iter_mut().zip(mask) {
                        if m == want {
                            *o = c * *o;
                        }
                    }
                } else {
                    self.volume_masked(*a, ctx, vol, mask, want, out);
                    let mut r = ctx.take_buf(vol.size());
                    self.volume_masked(*b, ctx, vol, mask, want, &mut r);
                    for ((o, &rv), &m) in out.iter_mut().zip(&r).zip(mask) {
                        if m == want {
                            *o = *o * rv;
                        }
                    }
                    ctx.put_buf(r);
                }
            }
            Node::IntervalSelect { input, thresholds, children } => {
                let total = vol.size();
                let mut inp = ctx.take_buf(total);
                self.volume_masked(*input, ctx, vol, mask, want, &mut inp);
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
                    if mask[i] == want {
                        let ci = select_index(thresholds, count, inp[i]);
                        sel[i] = ci as u8;
                        child_mask |= 1u64 << ci;
                    }
                }
                ctx.put_buf(inp);
                for (ci, &ch) in children.iter().enumerate() {
                    if (child_mask & (1u64 << ci)) != 0 {
                        self.volume_masked(ch, ctx, vol, sel, ci as u8, out);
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
                        if mask[base + iy] == want {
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
                            if mask[idx] == want {
                                out[idx] = gradient_value(node, bx, vol.block_y(y), bz);
                            }
                        }
                    }
                }
            }
            Node::Cache { id: cache_id, input } => {
                if ctx.cells.is_none() {
                    self.volume_masked(*input, ctx, vol, mask, want, out);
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
                            if m == want {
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
                                if m == want {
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
                                        if m == want {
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
                    if m == want {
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
