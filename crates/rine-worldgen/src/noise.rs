//! Port of `world.level.levelgen.synth`: gradient base, PerlinNoise, SmearedPerlinNoise,
//! SimplexNoise, NoiseStack, NormalNoise (parity builder + create), BlendedNoise.
//!
//! Vanilla code paths are ported (not Paper's moonrise/NoiseGradients variants); the golden
//! harness runs against the vanilla server jar.

use crate::mth::{self, clamp_f32, floor, lerp, lerp3, smoothstep};
use crate::random::{AnyRng, Positional, Rng};

const GRADIENT_F32: [(f32, f32, f32); 16] = [
    (1.0, 1.0, 0.0),
    (-1.0, 1.0, 0.0),
    (1.0, -1.0, 0.0),
    (-1.0, -1.0, 0.0),
    (1.0, 0.0, 1.0),
    (-1.0, 0.0, 1.0),
    (1.0, 0.0, -1.0),
    (-1.0, 0.0, -1.0),
    (0.0, 1.0, 1.0),
    (0.0, -1.0, 1.0),
    (0.0, 1.0, -1.0),
    (0.0, -1.0, -1.0),
    (1.0, 1.0, 0.0),
    (0.0, -1.0, 1.0),
    (-1.0, 1.0, 0.0),
    (0.0, -1.0, -1.0),
];

const GRAD_Y: [f32; 16] = [
    1.0, 1.0, -1.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0, -1.0, 1.0, -1.0, 1.0, -1.0, 1.0, -1.0,
];

const GRAD_XZ: [(f32, f32); 16] = [
    (1.0, 0.0),
    (-1.0, 0.0),
    (1.0, 0.0),
    (-1.0, 0.0),
    (1.0, 1.0),
    (-1.0, 1.0),
    (1.0, -1.0),
    (-1.0, -1.0),
    (0.0, 1.0),
    (0.0, 1.0),
    (0.0, -1.0),
    (0.0, -1.0),
    (1.0, 0.0),
    (0.0, 1.0),
    (-1.0, 0.0),
    (0.0, -1.0),
];

/// `Math.nextDown(1.6777216E7)`.
const HALF_ROUND_OFF: f64 = 16_777_215.999_999_998;
/// `GradientNoise.wrap` uses `3.3554432E7`.
const WRAP_PERIOD: f64 = 33_554_432.0;
/// `SmearedPerlinNoise` epsilon `1.0E-7F`, widened to double as in bytecode.
const FUDGE_EPSILON: f64 = 1.0E-7_f32 as f64;
/// `NormalNoise.INPUT_FACTOR`.
const NORMAL_INPUT_FACTOR: f64 = 1.018_126_888_217_522_7;
/// `BlendedNoise.LIMIT_FACTOR = 0.99998474F`, widened to double.
const BLENDED_LIMIT_FACTOR: f64 = 0.99998474_f32 as f64;
const BLENDED_MAIN_FACTOR: f64 = 12.75;
const BLENDED_BASE_SCALE: f64 = 684.412;

/// `GradientNoise.wrap(double)`.
#[inline]
pub fn wrap(x: f64) -> f64 {
    if x >= -HALF_ROUND_OFF && x < HALF_ROUND_OFF {
        x
    } else {
        x - (x / WRAP_PERIOD + 0.5).floor() * WRAP_PERIOD
    }
}

/// Permutation table and random offsets shared by the gradient-noise family
/// (`GradientNoise(RandomSource, double noiseOffsetScale)`).
#[derive(Clone, Debug)]
pub struct GradientBase {
    offset_x: f64,
    offset_y: f64,
    offset_z: f64,
    /// `perms[256] == perms[0]` so `i + 1` reads wrap without a second mask.
    perms: [u8; 257],
}

impl GradientBase {
    pub fn new<R: Rng>(rng: &mut R, noise_offset_scale: f64) -> Self {
        let offset_x = rng.next_double() * noise_offset_scale;
        let offset_y = rng.next_double() * noise_offset_scale;
        let offset_z = rng.next_double() * noise_offset_scale;
        let mut perms = [0u8; 257];
        for i in 0..256usize {
            perms[i] = i as u8;
        }
        for i in 0..256usize {
            let offset = rng.next_int_bound(256 - i as i32) as usize;
            perms.swap(i, offset + i);
        }
        perms[256] = perms[0];
        Self {
            offset_x,
            offset_y,
            offset_z,
            perms,
        }
    }

    #[inline]
    fn permute(&self, x: i32) -> i32 {
        self.perms[(x & 0xFF) as usize] as i32
    }

    #[allow(dead_code)]
    #[inline]
    fn grad(&self, x: i32) -> (f32, f32, f32) {
        GRADIENT_F32[(self.perms[(x & 0xFF) as usize] & 15) as usize]
    }
}

/// `PerlinNoise` (single octave, vanilla `sampleAndLerpVanilla` path).
#[derive(Clone, Debug)]
pub struct PerlinNoise {
    base: GradientBase,
}

impl PerlinNoise {
    /// `new PerlinNoise(RandomSource)`.
    pub fn new<R: Rng>(rng: &mut R) -> Self {
        Self {
            base: GradientBase::new(rng, 256.0),
        }
    }

    /// `PerlinNoise.get(x, y)`: `get(wrap(x), 0.0, wrap(y))`.
    pub fn get_value_2d(&self, x: f64, y: f64) -> f32 {
        self.get_value(wrap(x), 0.0, wrap(y))
    }

    /// `PerlinNoise.get(x, y, z)`.
    pub fn get_value(&self, x: f64, y: f64, z: f64) -> f32 {
        let x = wrap(x) + self.base.offset_x;
        let y = wrap(y) + self.base.offset_y;
        let z = wrap(z) + self.base.offset_z;
        let fx = floor(x);
        let fy = floor(y);
        let fz = floor(z);
        let rx = (x - fx as f64) as f32;
        let ry = (y - fy as f64) as f32;
        let rz = (z - fz as f64) as f32;
        sample_and_lerp(&self.base, fx, fy, fz, rx, ry, rz, ry)
    }
}

/// `PerlinNoise.sampleAndLerpVanilla`. `original_ry` only drives the Y smoothstep alpha.
#[allow(clippy::too_many_arguments)]
fn sample_and_lerp(
    base: &GradientBase,
    x: i32,
    y: i32,
    z: i32,
    rx: f32,
    ry: f32,
    rz: f32,
    original_ry: f32,
) -> f32 {
    let fx = (x & 0xFF) as usize;
    let fy = (y & 0xFF) as usize;
    let fz = (z & 0xFF) as usize;
    let x0 = base.perms[fx] as usize;
    let x1 = base.perms[fx + 1] as usize;
    let a0 = (x0 + fy) & 0xFF;
    let a1 = (x1 + fy) & 0xFF;
    let xy00 = base.perms[a0] as usize;
    let xy01 = base.perms[a0 + 1] as usize;
    let xy10 = base.perms[a1] as usize;
    let xy11 = base.perms[a1 + 1] as usize;
    let i00 = (xy00 + fz) & 0xFF;
    let i10 = (xy10 + fz) & 0xFF;
    let i01 = (xy01 + fz) & 0xFF;
    let i11 = (xy11 + fz) & 0xFF;

    let g000 = GRADIENT_F32[(base.perms[i00] & 15) as usize];
    let g100 = GRADIENT_F32[(base.perms[i10] & 15) as usize];
    let g010 = GRADIENT_F32[(base.perms[i01] & 15) as usize];
    let g110 = GRADIENT_F32[(base.perms[i11] & 15) as usize];
    let g001 = GRADIENT_F32[(base.perms[i00 + 1] & 15) as usize];
    let g101 = GRADIENT_F32[(base.perms[i10 + 1] & 15) as usize];
    let g011 = GRADIENT_F32[(base.perms[i01 + 1] & 15) as usize];
    let g111 = GRADIENT_F32[(base.perms[i11 + 1] & 15) as usize];

    let rx1 = rx - 1.0;
    let ry1 = ry - 1.0;
    let rz1 = rz - 1.0;
    let dot = |g: (f32, f32, f32), dx: f32, dy: f32, dz: f32| (g.0 * dx + g.1 * dy) + g.2 * dz;
    let d000 = dot(g000, rx, ry, rz);
    let d100 = dot(g100, rx1, ry, rz);
    let d010 = dot(g010, rx, ry1, rz);
    let d110 = dot(g110, rx1, ry1, rz);
    let d001 = dot(g001, rx, ry, rz1);
    let d101 = dot(g101, rx1, ry, rz1);
    let d011 = dot(g011, rx, ry1, rz1);
    let d111 = dot(g111, rx1, ry1, rz1);

    let xa = smoothstep(rx);
    let ya = smoothstep(original_ry);
    let za = smoothstep(rz);
    lerp3(xa, ya, za, d000, d100, d010, d110, d001, d101, d011, d111)
}

/// `SmearedPerlinNoise` (deprecated in Java, used by BlendedNoise).
#[derive(Clone, Debug)]
pub struct SmearedPerlinNoise {
    base: GradientBase,
    fudge_y_scale: f64,
}

impl SmearedPerlinNoise {
    pub fn new<R: Rng>(rng: &mut R, fudge_y_scale: f64) -> Self {
        Self {
            base: GradientBase::new(rng, 256.0),
            fudge_y_scale,
        }
    }

    fn compute_fudge_y(&self, original_y: f64, relative_y: f64) -> f64 {
        let fudge_limit = if original_y >= 0.0 && original_y < relative_y {
            original_y
        } else {
            relative_y
        };
        floor(fudge_limit / self.fudge_y_scale + FUDGE_EPSILON) as f64 * self.fudge_y_scale
    }

    pub fn get_value(&self, orig_x: f64, orig_y: f64, orig_z: f64) -> f32 {
        let x = wrap(orig_x) + self.base.offset_x;
        let y = wrap(orig_y) + self.base.offset_y;
        let z = wrap(orig_z) + self.base.offset_z;
        let fx = floor(x);
        let fy = floor(y);
        let fz = floor(z);
        let rx = (x - fx as f64) as f32;
        let rel_y = y - fy as f64;
        let rz = (z - fz as f64) as f32;
        let fudged_ry = (rel_y - self.compute_fudge_y(orig_y, rel_y)) as f32;
        sample_and_lerp(&self.base, fx, fy, fz, rx, fudged_ry, rz, rel_y as f32)
    }
}

/// `SimplexNoise`.
#[derive(Clone, Debug)]
pub struct SimplexNoise {
    base: GradientBase,
}

impl SimplexNoise {
    pub fn new<R: Rng>(rng: &mut R) -> Self {
        Self {
            base: GradientBase::new(rng, 256.0),
        }
    }

    /// `new SimplexNoise(random, true)`: the noise offset is discarded (scale 0.0).
    pub fn new_discard_offset<R: Rng>(rng: &mut R) -> Self {
        Self {
            base: GradientBase::new(rng, 0.0),
        }
    }

    fn corner_noise_3d(index: i32, x: f64, y: f64, z: f64, base: f64) -> f64 {
        let mut t0 = base - x * x - y * y - z * z;
        if t0 < 0.0 {
            0.0
        } else {
            t0 *= t0;
            let (gx, gy, gz) = GRADIENT_F32[index as usize];
            t0 * t0 * (gx as f64 * x + gy as f64 * y + gz as f64 * z)
        }
    }

    pub fn get_value_2d(&self, x_in: f64, y_in: f64) -> f32 {
        let sqrt3 = 3.0_f64.sqrt();
        let f2 = 0.5 * (sqrt3 - 1.0);
        let g2 = (3.0 - sqrt3) / 6.0;

        let xin = x_in + self.base.offset_x;
        let yin = y_in + self.base.offset_y;
        let s = (xin + yin) * f2;
        let i = floor(xin + s);
        let j = floor(yin + s);
        let t = (i.wrapping_add(j)) as f64 * g2;
        let x0_big = i as f64 - t;
        let y0_big = j as f64 - t;
        let x0 = xin - x0_big;
        let y0 = yin - y0_big;

        let (i1, j1) = if x0 > y0 { (1, 0) } else { (0, 1) };

        let x1 = x0 - i1 as f64 + g2;
        let y1 = y0 - j1 as f64 + g2;
        let x2 = x0 - 1.0 + 2.0 * g2;
        let y2 = y0 - 1.0 + 2.0 * g2;
        let ii = i & 0xFF;
        let jj = j & 0xFF;
        let p = |v: i32| self.base.permute(v);
        let gi0 = p(ii + p(jj)) % 12;
        let gi1 = p(ii + i1 + p(jj + j1)) % 12;
        let gi2 = p(ii + 1 + p(jj + 1)) % 12;
        let n0 = Self::corner_noise_3d(gi0, x0, y0, 0.0, 0.5);
        let n1 = Self::corner_noise_3d(gi1, x1, y1, 0.0, 0.5);
        let n2 = Self::corner_noise_3d(gi2, x2, y2, 0.0, 0.5);
        (70.0 * (n0 + n1 + n2)) as f32
    }

    pub fn get_value_3d(&self, x_in: f64, y_in: f64, z_in: f64) -> f32 {
        let f3 = 0.333_333_333_333_333_3;
        let g3 = 0.166_666_666_666_666_66;

        let xin = x_in + self.base.offset_x;
        let yin = y_in + self.base.offset_y;
        let zin = z_in + self.base.offset_z;
        let s = (xin + yin + zin) * f3;
        let i = floor(xin + s);
        let j = floor(yin + s);
        let k = floor(zin + s);
        let t = (i.wrapping_add(j).wrapping_add(k)) as f64 * g3;
        let x0 = xin - (i as f64 - t);
        let y0 = yin - (j as f64 - t);
        let z0 = zin - (k as f64 - t);

        let (i1, j1, k1, i2, j2, k2) = if x0 >= y0 {
            if y0 >= z0 {
                (1, 0, 0, 1, 1, 0)
            } else if x0 >= z0 {
                (1, 0, 0, 1, 0, 1)
            } else {
                (0, 0, 1, 1, 0, 1)
            }
        } else if y0 < z0 {
            (0, 0, 1, 0, 1, 1)
        } else if x0 < z0 {
            (0, 1, 0, 0, 1, 1)
        } else {
            (0, 1, 0, 1, 1, 0)
        };

        let x1 = x0 - i1 as f64 + g3;
        let y1 = y0 - j1 as f64 + g3;
        let z1 = z0 - k1 as f64 + g3;
        let x2 = x0 - i2 as f64 + f3;
        let y2 = y0 - j2 as f64 + f3;
        let z2 = z0 - k2 as f64 + f3;
        let x3 = x0 - 1.0 + 0.5;
        let y3 = y0 - 1.0 + 0.5;
        let z3 = z0 - 1.0 + 0.5;

        let ii = i & 0xFF;
        let jj = j & 0xFF;
        let kk = k & 0xFF;
        let p = |v: i32| self.base.permute(v);
        let gi0 = p(ii + p(jj + p(kk))) % 12;
        let gi1 = p(ii + i1 + p(jj + j1 + p(kk + k1))) % 12;
        let gi2 = p(ii + i2 + p(jj + j2 + p(kk + k2))) % 12;
        let gi3 = p(ii + 1 + p(jj + 1 + p(kk + 1))) % 12;
        let n0 = Self::corner_noise_3d(gi0, x0, y0, z0, 0.6);
        let n1 = Self::corner_noise_3d(gi1, x1, y1, z1, 0.6);
        let n2 = Self::corner_noise_3d(gi2, x2, y2, z2, 0.6);
        let n3 = Self::corner_noise_3d(gi3, x3, y3, z3, 0.6);
        (32.0 * (n0 + n1 + n2 + n3)) as f32
    }
}

/// One octave of a stack: either a plain PerlinNoise or a SmearedPerlinNoise.
#[derive(Clone, Debug)]
pub enum Octave {
    Perlin(PerlinNoise),
    Smeared(SmearedPerlinNoise),
}

impl Octave {
    fn get_value(&self, x: f64, y: f64, z: f64) -> f32 {
        match self {
            Octave::Perlin(p) => p.get_value(x, y, z),
            Octave::Smeared(s) => s.get_value(x, y, z),
        }
    }

    /// Inherited `get(x, y)` = `get(wrap(x), 0.0, wrap(y))` through the (possibly overridden) 3D get.
    fn get_value_2d(&self, x: f64, y: f64) -> f32 {
        self.get_value(wrap(x), 0.0, wrap(y))
    }
}

/// `NoiseStack`: layers summed in insertion order as `value += amplitude * noise(...)`.
#[derive(Clone, Debug)]
pub struct NoiseStack {
    layers: Vec<Layer>,
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub noise: Octave,
    pub frequency: f64,
    pub amplitude: f32,
}

impl NoiseStack {
    pub fn new(layers: Vec<Layer>) -> Self {
        Self { layers }
    }

    pub fn get_value(&self, x: f64, y: f64, z: f64) -> f32 {
        let mut value = 0.0_f32;
        for layer in &self.layers {
            let f = layer.frequency;
            value += layer.amplitude * layer.noise.get_value(x * f, y * f, z * f);
        }
        value
    }

    pub fn get_value_2d(&self, x: f64, y: f64) -> f32 {
        let mut value = 0.0_f32;
        for layer in &self.layers {
            let f = layer.frequency;
            value += layer.amplitude * layer.noise.get_value_2d(x * f, y * f);
        }
        value
    }

    /// Evaluates `get_value(nx, 0.0, nz)` for a slice of arbitrary `(nx, nz)` points with octaves on the outer loop.
    pub fn eval_points_y0(&self, xs: &[f64], zs: &[f64], out: &mut [f32]) {
        debug_assert_eq!(xs.len(), zs.len());
        debug_assert_eq!(xs.len(), out.len());
        out.fill(0.0);
        for layer in &self.layers {
            let f = layer.frequency;
            let amp = layer.amplitude;
            match &layer.noise {
                Octave::Perlin(p) => {
                    let base = &p.base;
                    let y = base.offset_y;
                    let floor_y = floor(y);
                    let fy = (floor_y & 0xFF) as usize;
                    let ry = (y - floor_y as f64) as f32;
                    let ry1 = ry - 1.0;
                    let ya = smoothstep(ry);
                    let mut gy0 = [0f32; 16];
                    let mut gy1 = [0f32; 16];
                    for h in 0..16 {
                        let gy = GRAD_Y[h];
                        gy0[h] = gy * ry;
                        gy1[h] = gy * ry1;
                    }
                    for (o, (&nx, &nz)) in out.iter_mut().zip(xs.iter().zip(zs.iter())) {
                        let x = wrap(nx * f) + base.offset_x;
                        let z = wrap(nz * f) + base.offset_z;
                        let floor_x = floor(x);
                        let floor_z = floor(z);
                        let rx = (x - floor_x as f64) as f32;
                        let rx1 = rx - 1.0;
                        let rz = (z - floor_z as f64) as f32;
                        let rz1 = rz - 1.0;
                        let fx = (floor_x & 0xFF) as usize;
                        let fz = (floor_z & 0xFF) as usize;
                        let x0 = base.perms[fx] as usize;
                        let x1 = base.perms[fx + 1] as usize;
                        let a0 = (x0 + fy) & 0xFF;
                        let a1 = (x1 + fy) & 0xFF;
                        let xy00 = base.perms[a0] as usize;
                        let xy01 = base.perms[a0 + 1] as usize;
                        let xy10 = base.perms[a1] as usize;
                        let xy11 = base.perms[a1 + 1] as usize;
                        let i00 = (xy00 + fz) & 0xFF;
                        let i10 = (xy10 + fz) & 0xFF;
                        let i01 = (xy01 + fz) & 0xFF;
                        let i11 = (xy11 + fz) & 0xFF;
                        let h0 = (base.perms[i00] & 15) as usize;
                        let h1 = (base.perms[i10] & 15) as usize;
                        let h2 = (base.perms[i01] & 15) as usize;
                        let h3 = (base.perms[i11] & 15) as usize;
                        let h4 = (base.perms[i00 + 1] & 15) as usize;
                        let h5 = (base.perms[i10 + 1] & 15) as usize;
                        let h6 = (base.perms[i01 + 1] & 15) as usize;
                        let h7 = (base.perms[i11 + 1] & 15) as usize;
                        let g0 = GRAD_XZ[h0];
                        let g1 = GRAD_XZ[h1];
                        let g2 = GRAD_XZ[h2];
                        let g3 = GRAD_XZ[h3];
                        let g4 = GRAD_XZ[h4];
                        let g5 = GRAD_XZ[h5];
                        let g6 = GRAD_XZ[h6];
                        let g7 = GRAD_XZ[h7];
                        let val = lerp3(
                            smoothstep(rx),
                            ya,
                            smoothstep(rz),
                            (g0.0 * rx + gy0[h0]) + g0.1 * rz,
                            (g1.0 * rx1 + gy0[h1]) + g1.1 * rz,
                            (g2.0 * rx + gy1[h2]) + g2.1 * rz,
                            (g3.0 * rx1 + gy1[h3]) + g3.1 * rz,
                            (g4.0 * rx + gy0[h4]) + g4.1 * rz1,
                            (g5.0 * rx1 + gy0[h5]) + g5.1 * rz1,
                            (g6.0 * rx + gy1[h6]) + g6.1 * rz1,
                            (g7.0 * rx1 + gy1[h7]) + g7.1 * rz1,
                        );
                        *o = *o + amp * val;
                    }
                }
                Octave::Smeared(_) => {
                    for (o, (&nx, &nz)) in out.iter_mut().zip(xs.iter().zip(zs.iter())) {
                        *o = *o + amp * layer.noise.get_value(nx * f, 0.0, nz * f);
                    }
                }
            }
        }
    }

    /// Sound upper bound on `|self.get_value(...)|` across all coordinates.
    pub fn max_abs_bound(&self) -> f32 {
        let mut sum = 0.0_f64;
        for layer in &self.layers {
            let factor = match &layer.noise {
                Octave::Perlin(_) => 1.0625_f64,
                Octave::Smeared(_) => 2.0625_f64,
            };
            sum += (layer.amplitude as f64).abs() * factor;
        }
        (sum * 1.0001 + 1e-4) as f32
    }

    #[inline]
    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }
}

/// Java `DoubleStream.sum()`: compensated (Kahan-style) summation, as in `Collectors.sumWithCompensation`.
fn java_double_sum(values: impl Iterator<Item = f64>) -> f64 {
    let mut sum = 0.0_f64;
    let mut compensation = 0.0_f64;
    let mut simple = 0.0_f64;
    for v in values {
        let tmp = v - compensation;
        let velvel = sum + tmp;
        compensation = (velvel - sum) - tmp;
        sum = velvel;
        simple += v;
    }
    let tmp = sum - compensation;
    if tmp.is_nan() && simple.is_infinite() {
        simple
    } else {
        tmp
    }
}

#[derive(Clone, Copy, Debug)]
struct OctaveInfo {
    octave_index: i32,
    frequency: f64,
    amplitude: f64,
}

fn amplitude_modifier(modifiers: &[f64], index: usize) -> f64 {
    if modifiers.is_empty() {
        1.0
    } else {
        modifiers[index]
    }
}

/// `NormalNoise.buildOctaves`.
fn build_octaves(
    base_octave: i32,
    base_amplitude: f64,
    octave_count: usize,
    normalize: bool,
    modifiers: &[f64],
) -> Vec<OctaveInfo> {
    let mut frequency = 2f64.powi(base_octave);
    let mut amplitude = base_amplitude;
    if normalize {
        amplitude *= 0.5f64.powi(-(octave_count as i32 - 1))
            / (0.5f64.powi(-(octave_count as i32)) - 1.0);
    }
    let mut octaves = Vec::with_capacity(octave_count);
    for i in 0..octave_count {
        let modifier = amplitude_modifier(modifiers, i);
        if modifier != 0.0 {
            octaves.push(OctaveInfo {
                octave_index: base_octave + i as i32,
                frequency,
                amplitude: amplitude * modifier,
            });
        }
        frequency *= 2.0;
        amplitude *= 0.5;
    }
    octaves
}

/// `NormalNoise.estimateDeviation` (plain loop, not compensated).
fn estimate_deviation(octaves: &[OctaveInfo]) -> f64 {
    let mut variance = 0.0;
    for o in octaves {
        let layer_deviation = 0.270_224_783_124_521_1 * o.amplitude.abs();
        variance += mth::square(layer_deviation);
    }
    variance.sqrt()
}

fn compute_normalization_factor(target_amplitude: f64, octaves: &[OctaveInfo]) -> f64 {
    let input_deviation = estimate_deviation(octaves);
    if input_deviation == 0.0 {
        return 0.0;
    }
    let input_sum_deviation = input_deviation * 2.0_f64.sqrt();
    let target_deviation = target_amplitude * 0.333_333_333_333_333_3;
    target_deviation / input_sum_deviation
}

fn parity_expected_deviation(octave_span: i32) -> f64 {
    0.1 * (1.0 + 1.0 / (octave_span + 1) as f64)
}

fn compute_parity_normalization_factor(
    base_amplitude: f64,
    octave_count: usize,
    modifiers: &[f64],
) -> f64 {
    let mut min_octave = i32::MAX;
    let mut max_octave = i32::MIN;
    for i in 0..octave_count {
        if amplitude_modifier(modifiers, i) != 0.0 {
            min_octave = min_octave.min(i as i32);
            max_octave = max_octave.max(i as i32);
        }
    }
    base_amplitude * 0.5 * 0.333_333_333_333_333_3
        / parity_expected_deviation(max_octave.wrapping_sub(min_octave))
}

fn compute_parity_base_amplitude(base_octave: i32, amplitudes: &[f64]) -> f64 {
    let octaves = build_octaves(base_octave, 1.0, amplitudes.len(), true, amplitudes);
    let target = java_double_sum(octaves.iter().map(|o| o.amplitude.abs()));
    let new_normalization = compute_normalization_factor(target, &octaves);
    if new_normalization == 0.0 {
        return 1.0;
    }
    let old_normalization = compute_parity_normalization_factor(1.0, amplitudes.len(), amplitudes);
    old_normalization / new_normalization
}

/// `NormalNoise.Normalization`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Normalization {
    Disabled,
    Enabled,
    /// Deprecated `setLegacyNormalization()`.
    Legacy,
}

/// `NormalNoise` (general constructor: `NormalNoise(Parameters)`).
#[derive(Clone, Debug)]
pub struct NormalNoise {
    base_amplitude: f64,
    base_octave: i32,
    octave_count: usize,
    amplitude_modifiers: Vec<f64>,
    octaves: Vec<OctaveInfo>,
    normalization_factor: f64,
    target_amplitude: f64,
}

impl NormalNoise {
    /// `new NormalNoise(parameters)`. `modifiers` is empty (all 1.0) or has one entry per octave.
    pub fn new(
        base_amplitude: f64,
        base_octave: i32,
        octave_count: usize,
        normalize: Normalization,
        modifiers: &[f64],
    ) -> Self {
        let octaves = build_octaves(
            base_octave,
            base_amplitude,
            octave_count,
            normalize != Normalization::Disabled,
            modifiers,
        );
        let mut target_amplitude = java_double_sum(octaves.iter().map(|o| o.amplitude.abs()));
        let mut normalization_factor = compute_normalization_factor(target_amplitude, &octaves);
        if normalize == Normalization::Legacy && normalization_factor != 0.0 {
            let parity =
                compute_parity_normalization_factor(base_amplitude, octave_count, modifiers);
            target_amplitude *= parity / normalization_factor;
            normalization_factor = parity;
        }
        Self {
            base_amplitude,
            base_octave,
            octave_count,
            amplitude_modifiers: modifiers.to_vec(),
            octaves,
            normalization_factor,
            target_amplitude,
        }
    }

    /// `NormalNoise.createParity(firstOctave, amplitudes)`: parity base amplitude, `ENABLED` normalization.
    pub fn create_parity(first_octave: i32, amplitudes: &[f64]) -> Self {
        assert!(!amplitudes.is_empty(), "Need at least 1 amplitude");
        let base_amplitude = compute_parity_base_amplitude(first_octave, amplitudes);
        Self::new(
            base_amplitude,
            first_octave,
            amplitudes.len(),
            Normalization::Enabled,
            amplitudes,
        )
    }

    /// `NormalNoise.create(RandomSource)`: two positional forks, one PerlinNoise per octave and per
    /// frequency-shifted copy, seeded from `fromHashOf("octave_<index>")`.
    pub fn create(&self, rng: &mut AnyRng) -> NoiseStack {
        let first: Positional = rng.fork_positional();
        let second: Positional = rng.fork_positional();
        let mut layers = Vec::with_capacity(self.octaves.len() * 2);
        for octave in &self.octaves {
            let name = format!("octave_{}", octave.octave_index);
            let first_noise = PerlinNoise::new(&mut first.from_hash_of(&name));
            let second_noise = PerlinNoise::new(&mut second.from_hash_of(&name));
            let value_factor = (self.normalization_factor * octave.amplitude) as f32;
            layers.push(Layer {
                noise: Octave::Perlin(first_noise),
                frequency: octave.frequency,
                amplitude: value_factor,
            });
            layers.push(Layer {
                noise: Octave::Perlin(second_noise),
                frequency: octave.frequency * NORMAL_INPUT_FACTOR,
                amplitude: value_factor,
            });
        }
        NoiseStack::new(layers)
    }

    /// `NormalNoise.createForLegacyNetherBiome` + `LegacyFbmInitializer.createForLegacyNetherBiome`.
    pub fn create_for_legacy_nether_biome(&self, rng: &mut AnyRng) -> NoiseStack {
        let amps: Vec<f64> = if self.amplitude_modifiers.is_empty() {
            vec![1.0; self.octave_count]
        } else {
            self.amplitude_modifiers.clone()
        };
        let build_fbm = |rng: &mut AnyRng| -> Vec<Layer> {
            let octaves = amps.len();
            let zero_octave_index = -self.base_octave;
            let mut levels: Vec<Option<PerlinNoise>> = vec![None; octaves];
            let zero_octave = PerlinNoise::new(rng);
            if zero_octave_index >= 0 && (zero_octave_index as usize) < octaves {
                let z = zero_octave_index as usize;
                if amps[z] != 0.0 {
                    levels[z] = Some(zero_octave);
                }
            }
            for i in (0..zero_octave_index).rev() {
                if (i as usize) < octaves {
                    if amps[i as usize] != 0.0 {
                        levels[i as usize] = Some(PerlinNoise::new(rng));
                    } else {
                        rng.consume_count(262);
                    }
                } else {
                    rng.consume_count(262);
                }
            }
            let mut factor = 2.0_f64.powi(-zero_octave_index);
            let mut value_factor =
                2.0_f64.powi(octaves as i32 - 1) / (2.0_f64.powi(octaves as i32) - 1.0);
            let mut out = Vec::with_capacity(octaves);
            for (i, level) in levels.into_iter().enumerate() {
                if let Some(noise) = level {
                    out.push(Layer {
                        noise: Octave::Perlin(noise),
                        frequency: factor,
                        amplitude: (value_factor * amps[i]) as f32,
                    });
                }
                factor *= 2.0;
                value_factor /= 2.0;
            }
            out
        };
        let first = build_fbm(rng);
        let second = build_fbm(rng);
        let outer_vf = (self.normalization_factor * self.base_amplitude) as f32;
        let mut layers = Vec::with_capacity(first.len() + second.len());
        for l in first {
            layers.push(Layer {
                noise: l.noise,
                frequency: l.frequency * 1.0,
                amplitude: l.amplitude * outer_vf,
            });
        }
        for l in second {
            layers.push(Layer {
                noise: l.noise,
                frequency: l.frequency * NORMAL_INPUT_FACTOR,
                amplitude: l.amplitude * outer_vf,
            });
        }
        NoiseStack::new(layers)
    }

    /// `NormalNoise.range()`: symmetric interval `[-h, h]` with `h = (float)(target * 1/3 * 6)`.
    pub fn range(&self) -> (f32, f32) {
        let half = (self.target_amplitude * 0.333_333_333_333_333_3 * 6.0) as f32;
        (-half, half)
    }

    /// First octave index (`base_octave`).
    pub fn base_octave(&self) -> i32 {
        self.base_octave
    }
}

/// `BlendedNoise` (overworld "old_blended_noise"), built the way `compileSampler(RandomSource)` builds it.
#[derive(Clone, Debug)]
pub struct BlendedNoise {
    min_limit: NoiseStack,
    max_limit: NoiseStack,
    main: NoiseStack,
    xz_multiplier: f64,
    y_multiplier: f64,
    main_xz_scale: f64,
    main_y_scale: f64,
}

/// `BlendedNoise.createFbm(random, firstOctave, smearScaleY, valueFactor)`.
fn create_fbm(rng: &mut AnyRng, first_octave: i32, smear_scale_y: f64, value_factor: f64) -> NoiseStack {
    assert!(first_octave <= 0, "firstOctave>0");
    let octaves = -first_octave + 1;
    let mut factor = 1.0_f64;
    let mut value_factor = value_factor;
    value_factor /= 2f64.powi(octaves) - 1.0;
    let mut layers = Vec::with_capacity(octaves as usize);
    for _ in (0..octaves).rev() {
        let noise = SmearedPerlinNoise::new(rng, smear_scale_y * factor);
        layers.push(Layer {
            noise: Octave::Smeared(noise),
            frequency: factor,
            amplitude: value_factor as f32,
        });
        factor /= 2.0;
        value_factor *= 2.0;
    }
    NoiseStack::new(layers)
}

impl BlendedNoise {
    /// Consumes `rng` exactly as `BlendedNoise.compileSampler(RandomSource)` does:
    /// min limit, max limit, then main.
    pub fn new(
        rng: &mut AnyRng,
        xz_scale: f64,
        y_scale: f64,
        xz_factor: f64,
        y_factor: f64,
        smear_scale_multiplier: f64,
    ) -> Self {
        let xz_multiplier = BLENDED_BASE_SCALE * xz_scale;
        let y_multiplier = BLENDED_BASE_SCALE * y_scale;
        let limit_smear_scale_y = y_multiplier * smear_scale_multiplier;
        let main_smear_scale_y = limit_smear_scale_y / y_factor;
        let min_limit = create_fbm(rng, -15, limit_smear_scale_y, BLENDED_LIMIT_FACTOR);
        let max_limit = create_fbm(rng, -15, limit_smear_scale_y, BLENDED_LIMIT_FACTOR);
        let main = create_fbm(rng, -7, main_smear_scale_y, BLENDED_MAIN_FACTOR);
        Self {
            min_limit,
            max_limit,
            main,
            xz_multiplier,
            y_multiplier,
            main_xz_scale: xz_multiplier / xz_factor,
            main_y_scale: y_multiplier / y_factor,
        }
    }

    /// `DensitySampler.sampleValue` of the compiled overworld blended noise at block coordinates.
    /// `NoiseFunction.Sampler` scales by `blockX * xzScale`, `blockY * yScale`, `blockZ * xzScale`.
    pub fn compute(&self, block_x: i32, block_y: i32, block_z: i32) -> f32 {
        let main_value = self.main.get_value(
            block_x as f64 * self.main_xz_scale,
            block_y as f64 * self.main_y_scale,
            block_z as f64 * self.main_xz_scale,
        );
        let alpha = clamp_f32(main_value + 0.5_f32, 0.0, 1.0);
        let first = || {
            self.min_limit.get_value(
                block_x as f64 * self.xz_multiplier,
                block_y as f64 * self.y_multiplier,
                block_z as f64 * self.xz_multiplier,
            )
        };
        let second = || {
            self.max_limit.get_value(
                block_x as f64 * self.xz_multiplier,
                block_y as f64 * self.y_multiplier,
                block_z as f64 * self.xz_multiplier,
            )
        };
        if alpha == 0.0 {
            first()
        } else if alpha == 1.0 {
            second()
        } else {
            lerp(alpha, first(), second())
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Volume path. `Noise.addToVolume` in vanilla 26.3 is NOT the point path: PerlinNoise and
// SmearedPerlinNoise use `addToVolumeVanilla`, which sums gradient terms in a different float
// order (`dotXz` plus `g.y * relY`). Keep these bodies literal.
// ---------------------------------------------------------------------------------------------

use crate::volume::Vol;

#[inline]
fn dot_xz_luts(rel_x: f32, rel_z: f32) -> ([f32; 16], [f32; 16], [f32; 16], [f32; 16]) {
    let rx1 = rel_x - 1.0;
    let rz1 = rel_z - 1.0;
    let mut dot_00 = [0.0f32; 16];
    let mut dot_10 = [0.0f32; 16];
    let mut dot_01 = [0.0f32; 16];
    let mut dot_11 = [0.0f32; 16];
    for k in 0..16 {
        let (gx, _, gz) = GRADIENT_F32[k];
        dot_00[k] = gx * rel_x + gz * rel_z;
        dot_10[k] = gx * rx1 + gz * rel_z;
        dot_01[k] = gx * rel_x + gz * rz1;
        dot_11[k] = gx * rx1 + gz * rz1;
    }
    (dot_00, dot_10, dot_01, dot_11)
}

/// Gradient terms for the 8 cell corners of one (floorX, floorY, floorZ) column without LUT.
#[inline]
fn corner_terms(
    base: &GradientBase,
    x0: i32,
    x1: i32,
    floor_y: i32,
    floor_z: i32,
    rel_x: f32,
    rel_z: f32,
) -> ([f32; 8], [f32; 8]) {
    let fy = (floor_y & 0xFF) as usize;
    let fz = (floor_z & 0xFF) as usize;
    let a0 = (x0 as usize + fy) & 0xFF;
    let a1 = (x1 as usize + fy) & 0xFF;
    let xy00 = base.perms[a0] as usize;
    let xy01 = base.perms[a0 + 1] as usize;
    let xy10 = base.perms[a1] as usize;
    let xy11 = base.perms[a1 + 1] as usize;
    let rx1 = rel_x - 1.0;
    let rz1 = rel_z - 1.0;
    let dot_xz = |g: (f32, f32, f32), x: f32, z: f32| g.0 * x + g.2 * z;
    let i00 = (xy00 + fz) & 0xFF;
    let i10 = (xy10 + fz) & 0xFF;
    let i01 = (xy01 + fz) & 0xFF;
    let i11 = (xy11 + fz) & 0xFF;
    let g000 = GRADIENT_F32[(base.perms[i00] & 15) as usize];
    let g100 = GRADIENT_F32[(base.perms[i10] & 15) as usize];
    let g010 = GRADIENT_F32[(base.perms[i01] & 15) as usize];
    let g110 = GRADIENT_F32[(base.perms[i11] & 15) as usize];
    let g001 = GRADIENT_F32[(base.perms[i00 + 1] & 15) as usize];
    let g101 = GRADIENT_F32[(base.perms[i10 + 1] & 15) as usize];
    let g011 = GRADIENT_F32[(base.perms[i01 + 1] & 15) as usize];
    let g111 = GRADIENT_F32[(base.perms[i11 + 1] & 15) as usize];
    let d = [
        dot_xz(g000, rel_x, rel_z),
        dot_xz(g100, rx1, rel_z),
        dot_xz(g010, rel_x, rel_z),
        dot_xz(g110, rx1, rel_z),
        dot_xz(g001, rel_x, rz1),
        dot_xz(g101, rx1, rz1),
        dot_xz(g011, rel_x, rz1),
        dot_xz(g111, rx1, rz1),
    ];
    let gy = [g000.1, g100.1, g010.1, g110.1, g001.1, g101.1, g011.1, g111.1];
    (d, gy)
}

/// Gradient terms using precomputed column 16-entry `dot_xz` LUTs.
#[inline]
#[allow(clippy::too_many_arguments)]
fn corner_terms_lut(
    base: &GradientBase,
    x0: usize,
    x1: usize,
    floor_y: i32,
    fz: usize,
    dot_00: &[f32; 16],
    dot_10: &[f32; 16],
    dot_01: &[f32; 16],
    dot_11: &[f32; 16],
) -> ([f32; 8], [f32; 8]) {
    let fy = (floor_y & 0xFF) as usize;
    let a0 = (x0 + fy) & 0xFF;
    let a1 = (x1 + fy) & 0xFF;
    let xy00 = base.perms[a0] as usize;
    let xy01 = base.perms[a0 + 1] as usize;
    let xy10 = base.perms[a1] as usize;
    let xy11 = base.perms[a1 + 1] as usize;
    let i00 = (xy00 + fz) & 0xFF;
    let i10 = (xy10 + fz) & 0xFF;
    let i01 = (xy01 + fz) & 0xFF;
    let i11 = (xy11 + fz) & 0xFF;
    let h000 = (base.perms[i00] & 15) as usize;
    let h100 = (base.perms[i10] & 15) as usize;
    let h010 = (base.perms[i01] & 15) as usize;
    let h110 = (base.perms[i11] & 15) as usize;
    let h001 = (base.perms[i00 + 1] & 15) as usize;
    let h101 = (base.perms[i10 + 1] & 15) as usize;
    let h011 = (base.perms[i01 + 1] & 15) as usize;
    let h111 = (base.perms[i11 + 1] & 15) as usize;
    (
        [
            dot_00[h000],
            dot_10[h100],
            dot_00[h010],
            dot_10[h110],
            dot_01[h001],
            dot_11[h101],
            dot_01[h011],
            dot_11[h111],
        ],
        [
            GRAD_Y[h000],
            GRAD_Y[h100],
            GRAD_Y[h010],
            GRAD_Y[h110],
            GRAD_Y[h001],
            GRAD_Y[h101],
            GRAD_Y[h011],
            GRAD_Y[h111],
        ],
    )
}

/// Advance `(d, gy)` by +1 in `floor_y` using column `dot_xz` LUTs.
#[inline]
#[allow(clippy::too_many_arguments)]
fn step_corner_terms_y_lut(
    base: &GradientBase,
    x0: usize,
    x1: usize,
    floor_y: i32,
    fz: usize,
    dot_00: &[f32; 16],
    dot_10: &[f32; 16],
    dot_01: &[f32; 16],
    dot_11: &[f32; 16],
    d: &mut [f32; 8],
    gy: &mut [f32; 8],
) {
    let fy1 = (floor_y.wrapping_add(1) & 0xFF) as usize;
    let xy01 = base.perms[(x0 + fy1) & 0xFF] as usize;
    let xy11 = base.perms[(x1 + fy1) & 0xFF] as usize;
    let i01 = (xy01 + fz) & 0xFF;
    let i11 = (xy11 + fz) & 0xFF;
    let h010 = (base.perms[i01] & 15) as usize;
    let h110 = (base.perms[i11] & 15) as usize;
    let h011 = (base.perms[i01 + 1] & 15) as usize;
    let h111 = (base.perms[i11 + 1] & 15) as usize;
    d[0] = d[2];
    d[1] = d[3];
    d[4] = d[6];
    d[5] = d[7];
    d[2] = dot_00[h010];
    d[3] = dot_10[h110];
    d[6] = dot_01[h011];
    d[7] = dot_11[h111];
    gy[0] = gy[2];
    gy[1] = gy[3];
    gy[4] = gy[6];
    gy[5] = gy[7];
    gy[2] = GRAD_Y[h010];
    gy[3] = GRAD_Y[h110];
    gy[6] = GRAD_Y[h011];
    gy[7] = GRAD_Y[h111];
}

#[cfg(target_arch = "x86_64")]
#[inline]
pub(crate) fn has_avx2() -> bool {
    static AVX2: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AVX2.get_or_init(|| std::arch::is_x86_feature_detected!("avx2"))
}

/// Exact IEEE-754 8-wide AVX2 (NO FMA, split Z-faces to avoid register spills) for a constant-`floor_y` run.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn add_y_run_avx2(
    dst: &mut [f32],
    y_alpha: &[f32],
    y_rel: &[f32],
    d: &[f32; 8],
    gy: &[f32; 8],
    ax: f32,
    az: f32,
    amp: f32,
) {
    use std::arch::x86_64::*;
    let len = dst.len();
    debug_assert_eq!(y_alpha.len(), len);
    debug_assert_eq!(y_rel.len(), len);

    let v_ax = _mm256_set1_ps(ax);
    let v_az = _mm256_set1_ps(az);
    let v_amp = _mm256_set1_ps(amp);
    let v_ones = _mm256_set1_ps(1.0);

    let mut i = 0usize;
    while i + 8 <= len {
        let rel = _mm256_loadu_ps(y_rel.as_ptr().add(i));
        let ay = _mm256_loadu_ps(y_alpha.as_ptr().add(i));
        let one = _mm256_sub_ps(rel, v_ones);

        let ly0 = {
            let c000 = _mm256_add_ps(_mm256_set1_ps(d[0]), _mm256_mul_ps(_mm256_set1_ps(gy[0]), rel));
            let c100 = _mm256_add_ps(_mm256_set1_ps(d[1]), _mm256_mul_ps(_mm256_set1_ps(gy[1]), rel));
            let lx00 = _mm256_add_ps(c000, _mm256_mul_ps(v_ax, _mm256_sub_ps(c100, c000)));
            let c010 = _mm256_add_ps(_mm256_set1_ps(d[2]), _mm256_mul_ps(_mm256_set1_ps(gy[2]), one));
            let c110 = _mm256_add_ps(_mm256_set1_ps(d[3]), _mm256_mul_ps(_mm256_set1_ps(gy[3]), one));
            let lx10 = _mm256_add_ps(c010, _mm256_mul_ps(v_ax, _mm256_sub_ps(c110, c010)));
            _mm256_add_ps(lx00, _mm256_mul_ps(ay, _mm256_sub_ps(lx10, lx00)))
        };

        let ly1 = {
            let c001 = _mm256_add_ps(_mm256_set1_ps(d[4]), _mm256_mul_ps(_mm256_set1_ps(gy[4]), rel));
            let c101 = _mm256_add_ps(_mm256_set1_ps(d[5]), _mm256_mul_ps(_mm256_set1_ps(gy[5]), rel));
            let lx01 = _mm256_add_ps(c001, _mm256_mul_ps(v_ax, _mm256_sub_ps(c101, c001)));
            let c011 = _mm256_add_ps(_mm256_set1_ps(d[6]), _mm256_mul_ps(_mm256_set1_ps(gy[6]), one));
            let c111 = _mm256_add_ps(_mm256_set1_ps(d[7]), _mm256_mul_ps(_mm256_set1_ps(gy[7]), one));
            let lx11 = _mm256_add_ps(c011, _mm256_mul_ps(v_ax, _mm256_sub_ps(c111, c011)));
            _mm256_add_ps(lx01, _mm256_mul_ps(ay, _mm256_sub_ps(lx11, lx01)))
        };

        let val = _mm256_add_ps(ly0, _mm256_mul_ps(v_az, _mm256_sub_ps(ly1, ly0)));
        let cur = _mm256_loadu_ps(dst.as_ptr().add(i));
        let next = _mm256_add_ps(cur, _mm256_mul_ps(v_amp, val));
        _mm256_storeu_ps(dst.as_mut_ptr().add(i), next);
        i += 8;
    }
    if i < len {
        add_y_run_sse2(&mut dst[i..], &y_alpha[i..], &y_rel[i..], d, gy, ax, az, amp);
    }
}

/// Exact IEEE-754 4-wide SSE2 evaluation (split Z-faces to avoid register spills).
#[cfg(target_arch = "x86_64")]
#[inline]
#[allow(clippy::too_many_arguments)]
fn add_y_run_sse2(
    dst: &mut [f32],
    y_alpha: &[f32],
    y_rel: &[f32],
    d: &[f32; 8],
    gy: &[f32; 8],
    ax: f32,
    az: f32,
    amp: f32,
) {
    use std::arch::x86_64::*;
    let len = dst.len();
    let mut i = 0usize;
    if len >= 4 {
        unsafe {
            let v_ax = _mm_set1_ps(ax);
            let v_az = _mm_set1_ps(az);
            let v_amp = _mm_set1_ps(amp);
            let v_ones = _mm_set1_ps(1.0);
            while i + 4 <= len {
                let rel = _mm_loadu_ps(y_rel.as_ptr().add(i));
                let ay = _mm_loadu_ps(y_alpha.as_ptr().add(i));
                let one = _mm_sub_ps(rel, v_ones);

                let ly0 = {
                    let c000 = _mm_add_ps(_mm_set1_ps(d[0]), _mm_mul_ps(_mm_set1_ps(gy[0]), rel));
                    let c100 = _mm_add_ps(_mm_set1_ps(d[1]), _mm_mul_ps(_mm_set1_ps(gy[1]), rel));
                    let lx00 = _mm_add_ps(c000, _mm_mul_ps(v_ax, _mm_sub_ps(c100, c000)));
                    let c010 = _mm_add_ps(_mm_set1_ps(d[2]), _mm_mul_ps(_mm_set1_ps(gy[2]), one));
                    let c110 = _mm_add_ps(_mm_set1_ps(d[3]), _mm_mul_ps(_mm_set1_ps(gy[3]), one));
                    let lx10 = _mm_add_ps(c010, _mm_mul_ps(v_ax, _mm_sub_ps(c110, c010)));
                    _mm_add_ps(lx00, _mm_mul_ps(ay, _mm_sub_ps(lx10, lx00)))
                };

                let ly1 = {
                    let c001 = _mm_add_ps(_mm_set1_ps(d[4]), _mm_mul_ps(_mm_set1_ps(gy[4]), rel));
                    let c101 = _mm_add_ps(_mm_set1_ps(d[5]), _mm_mul_ps(_mm_set1_ps(gy[5]), rel));
                    let lx01 = _mm_add_ps(c001, _mm_mul_ps(v_ax, _mm_sub_ps(c101, c001)));
                    let c011 = _mm_add_ps(_mm_set1_ps(d[6]), _mm_mul_ps(_mm_set1_ps(gy[6]), one));
                    let c111 = _mm_add_ps(_mm_set1_ps(d[7]), _mm_mul_ps(_mm_set1_ps(gy[7]), one));
                    let lx11 = _mm_add_ps(c011, _mm_mul_ps(v_ax, _mm_sub_ps(c111, c011)));
                    _mm_add_ps(lx01, _mm_mul_ps(ay, _mm_sub_ps(lx11, lx01)))
                };

                let val = _mm_add_ps(ly0, _mm_mul_ps(v_az, _mm_sub_ps(ly1, ly0)));
                let cur = _mm_loadu_ps(dst.as_ptr().add(i));
                let next = _mm_add_ps(cur, _mm_mul_ps(v_amp, val));
                _mm_storeu_ps(dst.as_mut_ptr().add(i), next);
                i += 4;
            }
        }
    }
    while i < len {
        let rel_y = y_rel[i];
        let one = rel_y - 1.0;
        let value = lerp3(
            ax,
            y_alpha[i],
            az,
            d[0] + gy[0] * rel_y,
            d[1] + gy[1] * rel_y,
            d[2] + gy[2] * one,
            d[3] + gy[3] * one,
            d[4] + gy[4] * rel_y,
            d[5] + gy[5] * rel_y,
            d[6] + gy[6] * one,
            d[7] + gy[7] * one,
        );
        dst[i] = dst[i] + amp * value;
        i += 1;
    }
}

/// Exact IEEE-754 8-wide AVX2 (NO FMA) batch evaluation of 8 scattered `run_len == 1` Y points.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn eval_points_8_avx2(
    pt_d: &[[f32; 8]; 8],
    pt_gy: &[[f32; 8]; 8],
    pt_ay: &[f32; 8],
    pt_rel: &[f32; 8],
    ax: f32,
    az: f32,
    amp: f32,
    out: &mut [f32; 8],
) {
    use std::arch::x86_64::*;
    let v_ax = _mm256_set1_ps(ax);
    let v_az = _mm256_set1_ps(az);
    let v_amp = _mm256_set1_ps(amp);
    let v_ones = _mm256_set1_ps(1.0);
    let rel = _mm256_loadu_ps(pt_rel.as_ptr());
    let ay = _mm256_loadu_ps(pt_ay.as_ptr());
    let one = _mm256_sub_ps(rel, v_ones);

    let ly0 = {
        let c000 = _mm256_add_ps(_mm256_loadu_ps(pt_d[0].as_ptr()), _mm256_mul_ps(_mm256_loadu_ps(pt_gy[0].as_ptr()), rel));
        let c100 = _mm256_add_ps(_mm256_loadu_ps(pt_d[1].as_ptr()), _mm256_mul_ps(_mm256_loadu_ps(pt_gy[1].as_ptr()), rel));
        let lx00 = _mm256_add_ps(c000, _mm256_mul_ps(v_ax, _mm256_sub_ps(c100, c000)));
        let c010 = _mm256_add_ps(_mm256_loadu_ps(pt_d[2].as_ptr()), _mm256_mul_ps(_mm256_loadu_ps(pt_gy[2].as_ptr()), one));
        let c110 = _mm256_add_ps(_mm256_loadu_ps(pt_d[3].as_ptr()), _mm256_mul_ps(_mm256_loadu_ps(pt_gy[3].as_ptr()), one));
        let lx10 = _mm256_add_ps(c010, _mm256_mul_ps(v_ax, _mm256_sub_ps(c110, c010)));
        _mm256_add_ps(lx00, _mm256_mul_ps(ay, _mm256_sub_ps(lx10, lx00)))
    };

    let ly1 = {
        let c001 = _mm256_add_ps(_mm256_loadu_ps(pt_d[4].as_ptr()), _mm256_mul_ps(_mm256_loadu_ps(pt_gy[4].as_ptr()), rel));
        let c101 = _mm256_add_ps(_mm256_loadu_ps(pt_d[5].as_ptr()), _mm256_mul_ps(_mm256_loadu_ps(pt_gy[5].as_ptr()), rel));
        let lx01 = _mm256_add_ps(c001, _mm256_mul_ps(v_ax, _mm256_sub_ps(c101, c001)));
        let c011 = _mm256_add_ps(_mm256_loadu_ps(pt_d[6].as_ptr()), _mm256_mul_ps(_mm256_loadu_ps(pt_gy[6].as_ptr()), one));
        let c111 = _mm256_add_ps(_mm256_loadu_ps(pt_d[7].as_ptr()), _mm256_mul_ps(_mm256_loadu_ps(pt_gy[7].as_ptr()), one));
        let lx11 = _mm256_add_ps(c011, _mm256_mul_ps(v_ax, _mm256_sub_ps(c111, c011)));
        _mm256_add_ps(lx01, _mm256_mul_ps(ay, _mm256_sub_ps(lx11, lx01)))
    };

    let val = _mm256_add_ps(ly0, _mm256_mul_ps(v_az, _mm256_sub_ps(ly1, ly0)));
    _mm256_storeu_ps(out.as_mut_ptr(), _mm256_mul_ps(v_amp, val));
}

/// Exact IEEE-754 4-wide SSE2 batch evaluation of 4 scattered `run_len == 1` Y points.
#[cfg(target_arch = "x86_64")]
#[inline]
#[allow(clippy::too_many_arguments)]
fn eval_points_4_sse2(
    pt_d: &[[f32; 8]; 8],
    pt_gy: &[[f32; 8]; 8],
    pt_ay: &[f32; 8],
    pt_rel: &[f32; 8],
    offset: usize,
    ax: f32,
    az: f32,
    amp: f32,
    out: &mut [f32; 4],
) {
    use std::arch::x86_64::*;
    unsafe {
        let v_ax = _mm_set1_ps(ax);
        let v_az = _mm_set1_ps(az);
        let v_amp = _mm_set1_ps(amp);
        let v_ones = _mm_set1_ps(1.0);
        let rel = _mm_loadu_ps(pt_rel.as_ptr().add(offset));
        let ay = _mm_loadu_ps(pt_ay.as_ptr().add(offset));
        let one = _mm_sub_ps(rel, v_ones);

        let ly0 = {
            let c000 = _mm_add_ps(_mm_loadu_ps(pt_d[0].as_ptr().add(offset)), _mm_mul_ps(_mm_loadu_ps(pt_gy[0].as_ptr().add(offset)), rel));
            let c100 = _mm_add_ps(_mm_loadu_ps(pt_d[1].as_ptr().add(offset)), _mm_mul_ps(_mm_loadu_ps(pt_gy[1].as_ptr().add(offset)), rel));
            let lx00 = _mm_add_ps(c000, _mm_mul_ps(v_ax, _mm_sub_ps(c100, c000)));
            let c010 = _mm_add_ps(_mm_loadu_ps(pt_d[2].as_ptr().add(offset)), _mm_mul_ps(_mm_loadu_ps(pt_gy[2].as_ptr().add(offset)), one));
            let c110 = _mm_add_ps(_mm_loadu_ps(pt_d[3].as_ptr().add(offset)), _mm_mul_ps(_mm_loadu_ps(pt_gy[3].as_ptr().add(offset)), one));
            let lx10 = _mm_add_ps(c010, _mm_mul_ps(v_ax, _mm_sub_ps(c110, c010)));
            _mm_add_ps(lx00, _mm_mul_ps(ay, _mm_sub_ps(lx10, lx00)))
        };

        let ly1 = {
            let c001 = _mm_add_ps(_mm_loadu_ps(pt_d[4].as_ptr().add(offset)), _mm_mul_ps(_mm_loadu_ps(pt_gy[4].as_ptr().add(offset)), rel));
            let c101 = _mm_add_ps(_mm_loadu_ps(pt_d[5].as_ptr().add(offset)), _mm_mul_ps(_mm_loadu_ps(pt_gy[5].as_ptr().add(offset)), rel));
            let lx01 = _mm_add_ps(c001, _mm_mul_ps(v_ax, _mm_sub_ps(c101, c001)));
            let c011 = _mm_add_ps(_mm_loadu_ps(pt_d[6].as_ptr().add(offset)), _mm_mul_ps(_mm_loadu_ps(pt_gy[6].as_ptr().add(offset)), one));
            let c111 = _mm_add_ps(_mm_loadu_ps(pt_d[7].as_ptr().add(offset)), _mm_mul_ps(_mm_loadu_ps(pt_gy[7].as_ptr().add(offset)), one));
            let lx11 = _mm_add_ps(c011, _mm_mul_ps(v_ax, _mm_sub_ps(c111, c011)));
            _mm_add_ps(lx01, _mm_mul_ps(ay, _mm_sub_ps(lx11, lx01)))
        };

        let val = _mm_add_ps(ly0, _mm_mul_ps(v_az, _mm_sub_ps(ly1, ly0)));
        _mm_storeu_ps(out.as_mut_ptr(), _mm_mul_ps(v_amp, val));
    }
}

#[derive(Default)]
struct PointBatch {
    n: usize,
    idx: [usize; 8],
    d: [[f32; 8]; 8],
    gy: [[f32; 8]; 8],
    ay: [f32; 8],
    rel: [f32; 8],
}

impl PointBatch {
    #[inline]
    fn push(
        &mut self,
        col: &mut [f32],
        col_idx: usize,
        d: &[f32; 8],
        gy: &[f32; 8],
        ay: f32,
        rel: f32,
        ax: f32,
        az: f32,
        amp: f32,
        avx2: bool,
    ) {
        let k = self.n;
        self.idx[k] = col_idx;
        for c in 0..8 {
            self.d[c][k] = d[c];
            self.gy[c][k] = gy[c];
        }
        self.ay[k] = ay;
        self.rel[k] = rel;
        self.n = k + 1;
        #[cfg(target_arch = "x86_64")]
        let cap = if avx2 { 8 } else { 4 };
        #[cfg(not(target_arch = "x86_64"))]
        let cap = 4;
        if self.n == cap {
            self.flush(col, ax, az, amp, avx2);
        }
    }

    #[inline]
    fn flush(&mut self, col: &mut [f32], ax: f32, az: f32, amp: f32, avx2: bool) {
        let n = self.n;
        if n == 0 {
            return;
        }
        self.n = 0;
        let mut i = 0usize;
        #[cfg(target_arch = "x86_64")]
        {
            if n == 8 && avx2 {
                let mut vals = [0.0f32; 8];
                unsafe {
                    eval_points_8_avx2(&self.d, &self.gy, &self.ay, &self.rel, ax, az, amp, &mut vals);
                }
                for m in 0..8 {
                    let ci = self.idx[m];
                    col[ci] = col[ci] + vals[m];
                }
                return;
            }
            if n - i >= 4 {
                let mut vals = [0.0f32; 4];
                eval_points_4_sse2(&self.d, &self.gy, &self.ay, &self.rel, i, ax, az, amp, &mut vals);
                for m in 0..4 {
                    let ci = self.idx[i + m];
                    col[ci] = col[ci] + vals[m];
                }
                i += 4;
            }
        }
        #[cfg(not(target_arch = "x86_64"))]
        let _ = avx2;
        while i < n {
            let rel_y = self.rel[i];
            let one = rel_y - 1.0;
            let value = lerp3(
                ax,
                self.ay[i],
                az,
                self.d[0][i] + self.gy[0][i] * rel_y,
                self.d[1][i] + self.gy[1][i] * rel_y,
                self.d[2][i] + self.gy[2][i] * one,
                self.d[3][i] + self.gy[3][i] * one,
                self.d[4][i] + self.gy[4][i] * rel_y,
                self.d[5][i] + self.gy[5][i] * rel_y,
                self.d[6][i] + self.gy[6][i] * one,
                self.d[7][i] + self.gy[7][i] * one,
            );
            let ci = self.idx[i];
            col[ci] = col[ci] + amp * value;
            i += 1;
        }
    }
}

#[derive(Clone, Copy)]
struct XPre {
    xy00: u8,
    xy01: u8,
    xy10: u8,
    xy11: u8,
    rel_x: f32,
    rx1: f32,
    alpha_x: f32,
}

#[allow(clippy::too_many_arguments)]
fn add_volume_body_y_const(
    base: &GradientBase,
    out: &mut [f32],
    vol: &Vol,
    xz_scale: f64,
    amplitude: f32,
    floor_y: i32,
    alpha_y: f32,
    rel_y: f32,
) {
    use std::mem::MaybeUninit;
    let sy = vol.sy as usize;
    let sx = vol.sx as usize;
    let one = rel_y - 1.0;
    let fy = (floor_y & 0xFF) as usize;
    let mut gy_rel0 = [0f32; 16];
    let mut gy_rel1 = [0f32; 16];
    for h in 0..16 {
        let gy = GRAD_Y[h];
        gy_rel0[h] = gy * rel_y;
        gy_rel1[h] = gy * one;
    }

    let mut x_stack = [const { MaybeUninit::<XPre>::uninit() }; 32];
    let mut x_heap = Vec::new();
    let x_pre: &[XPre] = if sx <= 32 {
        for (ix, slot) in x_stack[..sx].iter_mut().enumerate() {
            let x = wrap(vol.block_x(ix as i32) as f64 * xz_scale) + base.offset_x;
            let floor_x = floor(x);
            let rel_x = (x - floor_x as f64) as f32;
            let x0 = base.permute(floor_x) as usize;
            let x1 = base.permute(floor_x.wrapping_add(1)) as usize;
            let a0 = (x0 + fy) & 0xFF;
            let a1 = (x1 + fy) & 0xFF;
            slot.write(XPre {
                xy00: base.perms[a0],
                xy01: base.perms[a0 + 1],
                xy10: base.perms[a1],
                xy11: base.perms[a1 + 1],
                rel_x,
                rx1: rel_x - 1.0,
                alpha_x: smoothstep(rel_x),
            });
        }
        unsafe { std::slice::from_raw_parts(x_stack.as_ptr() as *const XPre, sx) }
    } else {
        x_heap.reserve_exact(sx);
        for ix in 0..sx {
            let x = wrap(vol.block_x(ix as i32) as f64 * xz_scale) + base.offset_x;
            let floor_x = floor(x);
            let rel_x = (x - floor_x as f64) as f32;
            let x0 = base.permute(floor_x) as usize;
            let x1 = base.permute(floor_x.wrapping_add(1)) as usize;
            let a0 = (x0 + fy) & 0xFF;
            let a1 = (x1 + fy) & 0xFF;
            x_heap.push(XPre {
                xy00: base.perms[a0],
                xy01: base.perms[a0 + 1],
                xy10: base.perms[a1],
                xy11: base.perms[a1 + 1],
                rel_x,
                rx1: rel_x - 1.0,
                alpha_x: smoothstep(rel_x),
            });
        }
        &x_heap
    };

    let mut index = 0usize;
    for iz in 0..vol.sz {
        let z = wrap(vol.block_z(iz) as f64 * xz_scale) + base.offset_z;
        let floor_z = floor(z);
        let fz = (floor_z & 0xFF) as usize;
        let rel_z = (z - floor_z as f64) as f32;
        let rz1 = rel_z - 1.0;
        let alpha_z = smoothstep(rel_z);

        let eval_x = |xp: XPre| -> f32 {
            let i00 = (xp.xy00 as usize + fz) & 0xFF;
            let i10 = (xp.xy10 as usize + fz) & 0xFF;
            let i01 = (xp.xy01 as usize + fz) & 0xFF;
            let i11 = (xp.xy11 as usize + fz) & 0xFF;
            let h0 = (base.perms[i00] & 15) as usize;
            let h1 = (base.perms[i10] & 15) as usize;
            let h2 = (base.perms[i01] & 15) as usize;
            let h3 = (base.perms[i11] & 15) as usize;
            let h4 = (base.perms[i00 + 1] & 15) as usize;
            let h5 = (base.perms[i10 + 1] & 15) as usize;
            let h6 = (base.perms[i01 + 1] & 15) as usize;
            let h7 = (base.perms[i11 + 1] & 15) as usize;
            let g0 = GRAD_XZ[h0];
            let g1 = GRAD_XZ[h1];
            let g2 = GRAD_XZ[h2];
            let g3 = GRAD_XZ[h3];
            let g4 = GRAD_XZ[h4];
            let g5 = GRAD_XZ[h5];
            let g6 = GRAD_XZ[h6];
            let g7 = GRAD_XZ[h7];
            lerp3(
                xp.alpha_x,
                alpha_y,
                alpha_z,
                (g0.0 * xp.rel_x + g0.1 * rel_z) + gy_rel0[h0],
                (g1.0 * xp.rx1 + g1.1 * rel_z) + gy_rel0[h1],
                (g2.0 * xp.rel_x + g2.1 * rel_z) + gy_rel1[h2],
                (g3.0 * xp.rx1 + g3.1 * rel_z) + gy_rel1[h3],
                (g4.0 * xp.rel_x + g4.1 * rz1) + gy_rel0[h4],
                (g5.0 * xp.rx1 + g5.1 * rz1) + gy_rel0[h5],
                (g6.0 * xp.rel_x + g6.1 * rz1) + gy_rel1[h6],
                (g7.0 * xp.rx1 + g7.1 * rz1) + gy_rel1[h7],
            )
        };

        if sy == 1 {
            for (o, &xp) in out[index..index + sx].iter_mut().zip(x_pre.iter()) {
                *o = *o + amplitude * eval_x(xp);
            }
            index += sx;
        } else {
            for &xp in x_pre.iter() {
                let delta = amplitude * eval_x(xp);
                for o in &mut out[index..index + sy] {
                    *o = *o + delta;
                }
                index += sy;
            }
        }
    }
}

/// Shared body of `addToVolumeVanilla` with SoA Y-terms, column `dot_xz` LUTs, and zero-spill AVX2/SSE2.
#[inline]
#[allow(clippy::too_many_arguments)]
fn add_volume_body(
    base: &GradientBase,
    out: &mut [f32],
    vol: &Vol,
    xz_scale: f64,
    amplitude: f32,
    y_floor: &[i32],
    y_alpha: &[f32],
    y_rel: &[f32],
) {
    let sy = vol.sy as usize;
    let sx = vol.sx as usize;
    let mut x_stack = [(0i32, 0i32, 0f32, 0f32); 32];
    let mut x_heap = Vec::new();
    let x_terms: &mut [(i32, i32, f32, f32)] = if sx <= 32 {
        &mut x_stack[..sx]
    } else {
        x_heap.resize(sx, (0, 0, 0.0, 0.0));
        &mut x_heap
    };
    for (ix, slot) in x_terms.iter_mut().enumerate() {
        let x = wrap(vol.block_x(ix as i32) as f64 * xz_scale) + base.offset_x;
        let floor_x = floor(x);
        let rel_x = (x - floor_x as f64) as f32;
        let x0 = base.permute(floor_x);
        let x1 = base.permute(floor_x.wrapping_add(1));
        *slot = (x0, x1, rel_x, smoothstep(rel_x));
    }

    let mut index = 0usize;
    #[cfg(target_arch = "x86_64")]
    let avx2 = has_avx2();
    #[cfg(not(target_arch = "x86_64"))]
    let avx2 = false;

    for iz in 0..vol.sz {
        let z = wrap(vol.block_z(iz) as f64 * xz_scale) + base.offset_z;
        let floor_z = floor(z);
        let fz = (floor_z & 0xFF) as usize;
        let rel_z = (z - floor_z as f64) as f32;
        let alpha_z = smoothstep(rel_z);
        for &(x0, x1, rel_x, alpha_x) in x_terms.iter() {
            let (dot_00, dot_10, dot_01, dot_11) = dot_xz_luts(rel_x, rel_z);
            let mut prev_floor_y: Option<i32> = None;
            let mut d = [0f32; 8];
            let mut gy = [0f32; 8];
            let col = &mut out[index..index + sy];
            let mut batch = PointBatch::default();
            let mut iy = 0usize;
            while iy < sy {
                let floor_y = y_floor[iy];
                match prev_floor_y {
                    Some(prev) if prev.wrapping_add(1) == floor_y => {
                        step_corner_terms_y_lut(
                            base,
                            x0 as usize,
                            x1 as usize,
                            floor_y,
                            fz,
                            &dot_00,
                            &dot_10,
                            &dot_01,
                            &dot_11,
                            &mut d,
                            &mut gy,
                        );
                    }
                    _ => {
                        let (nd, ng) = corner_terms_lut(
                            base,
                            x0 as usize,
                            x1 as usize,
                            floor_y,
                            fz,
                            &dot_00,
                            &dot_10,
                            &dot_01,
                            &dot_11,
                        );
                        d = nd;
                        gy = ng;
                    }
                }
                prev_floor_y = Some(floor_y);
                let run_start = iy;
                iy += 1;
                while iy < sy && y_floor[iy] == floor_y {
                    iy += 1;
                }
                let run_len = iy - run_start;
                if run_len == 1 {
                    batch.push(
                        col,
                        run_start,
                        &d,
                        &gy,
                        y_alpha[run_start],
                        y_rel[run_start],
                        alpha_x,
                        alpha_z,
                        amplitude,
                        avx2,
                    );
                    continue;
                }
                #[cfg(target_arch = "x86_64")]
                {
                    if run_len >= 8 && avx2 {
                        unsafe {
                            add_y_run_avx2(
                                &mut col[run_start..iy],
                                &y_alpha[run_start..iy],
                                &y_rel[run_start..iy],
                                &d,
                                &gy,
                                alpha_x,
                                alpha_z,
                                amplitude,
                            );
                        }
                        continue;
                    }
                    if run_len >= 4 {
                        add_y_run_sse2(
                            &mut col[run_start..iy],
                            &y_alpha[run_start..iy],
                            &y_rel[run_start..iy],
                            &d,
                            &gy,
                            alpha_x,
                            alpha_z,
                            amplitude,
                        );
                        continue;
                    }
                }
                for k in run_start..iy {
                    let rel_y = y_rel[k];
                    let one = rel_y - 1.0;
                    let value = lerp3(
                        alpha_x,
                        y_alpha[k],
                        alpha_z,
                        d[0] + gy[0] * rel_y,
                        d[1] + gy[1] * rel_y,
                        d[2] + gy[2] * one,
                        d[3] + gy[3] * one,
                        d[4] + gy[4] * rel_y,
                        d[5] + gy[5] * rel_y,
                        d[6] + gy[6] * one,
                        d[7] + gy[7] * one,
                    );
                    col[k] = col[k] + amplitude * value;
                }
            }
            batch.flush(col, alpha_x, alpha_z, amplitude, avx2);
            index += sy;
        }
    }
}

#[inline]
fn mask_matches<const BITMASK: bool>(m: u8, arg: u8) -> bool {
    if BITMASK {
        (m & arg) != 0
    } else {
        m == arg
    }
}

#[derive(Clone, Copy)]
struct ColSpan {
    lo: u16,
    hi: u16,
}

impl ColSpan {
    const EMPTY: Self = Self { lo: u16::MAX, hi: 0 };

    #[inline]
    fn is_empty(self) -> bool {
        self.lo == u16::MAX
    }
}

/// Masked `addToVolumeVanilla`: skips dead columns/Y spans and vectorizes active Y runs.
#[inline]
#[allow(clippy::too_many_arguments)]
fn add_volume_body_masked<const BITMASK: bool>(
    base: &GradientBase,
    out: &mut [f32],
    vol: &Vol,
    xz_scale: f64,
    amplitude: f32,
    y_const: bool,
    y_lo: usize,
    y_floor: &[i32],
    y_alpha: &[f32],
    y_rel: &[f32],
    mask: &[u8],
    arg: u8,
    col_spans: &[ColSpan],
) {
    let sy = vol.sy as usize;
    let sx = vol.sx as usize;
    let mut x_stack = [(0i32, 0i32, 0f32, 0f32); 32];
    let mut x_heap = Vec::new();
    let x_terms: &mut [(i32, i32, f32, f32)] = if sx <= 32 {
        &mut x_stack[..sx]
    } else {
        x_heap.resize(sx, (0, 0, 0.0, 0.0));
        &mut x_heap
    };
    for (ix, slot) in x_terms.iter_mut().enumerate() {
        let x = wrap(vol.block_x(ix as i32) as f64 * xz_scale) + base.offset_x;
        let floor_x = floor(x);
        let rel_x = (x - floor_x as f64) as f32;
        let x0 = base.permute(floor_x);
        let x1 = base.permute(floor_x.wrapping_add(1));
        *slot = (x0, x1, rel_x, smoothstep(rel_x));
    }

    let mut index = 0usize;
    let mut col_idx = 0usize;
    if y_const {
        let (floor_y, alpha_y, rel_y) = (y_floor[0], y_alpha[0], y_rel[0]);
        let one = rel_y - 1.0;
        for iz in 0..vol.sz {
            let z = wrap(vol.block_z(iz) as f64 * xz_scale) + base.offset_z;
            let floor_z = floor(z);
            let rel_z = (z - floor_z as f64) as f32;
            let alpha_z = smoothstep(rel_z);
            for &(x0, x1, rel_x, alpha_x) in x_terms.iter() {
                let span = col_spans[col_idx];
                col_idx += 1;
                if span.is_empty() {
                    index += sy;
                    continue;
                }
                let lo = span.lo as usize;
                let hi = span.hi as usize;
                let (d, gy) = corner_terms(base, x0, x1, floor_y, floor_z, rel_x, rel_z);
                let value = lerp3(
                    alpha_x,
                    alpha_y,
                    alpha_z,
                    d[0] + gy[0] * rel_y,
                    d[1] + gy[1] * rel_y,
                    d[2] + gy[2] * one,
                    d[3] + gy[3] * one,
                    d[4] + gy[4] * rel_y,
                    d[5] + gy[5] * rel_y,
                    d[6] + gy[6] * one,
                    d[7] + gy[7] * one,
                );
                let delta = amplitude * value;
                for (o, &m) in out[index + lo..=index + hi].iter_mut().zip(&mask[index + lo..=index + hi]) {
                    if mask_matches::<BITMASK>(m, arg) {
                        *o = *o + delta;
                    }
                }
                index += sy;
            }
        }
        return;
    }

    #[cfg(target_arch = "x86_64")]
    let avx2 = has_avx2();
    #[cfg(not(target_arch = "x86_64"))]
    let avx2 = false;

    for iz in 0..vol.sz {
        let z = wrap(vol.block_z(iz) as f64 * xz_scale) + base.offset_z;
        let floor_z = floor(z);
        let fz = (floor_z & 0xFF) as usize;
        let rel_z = (z - floor_z as f64) as f32;
        let alpha_z = smoothstep(rel_z);
        for &(x0, x1, rel_x, alpha_x) in x_terms.iter() {
            let span = col_spans[col_idx];
            col_idx += 1;
            if span.is_empty() {
                index += sy;
                continue;
            }
            let lo = span.lo as usize;
            let hi = span.hi as usize;
            let m_col = &mask[index..index + sy];
            let col = &mut out[index..index + sy];
            let (dot_00, dot_10, dot_01, dot_11) = dot_xz_luts(rel_x, rel_z);
            let mut prev_floor_y: Option<i32> = None;
            let mut d = [0f32; 8];
            let mut gy = [0f32; 8];
            let mut batch = PointBatch::default();
            let mut iy = lo;
            while iy <= hi {
                if !mask_matches::<BITMASK>(m_col[iy], arg) {
                    iy += 1;
                    continue;
                }
                let yt = iy - y_lo;
                let floor_y = y_floor[yt];
                match prev_floor_y {
                    Some(prev) if prev == floor_y => {}
                    Some(prev) if prev.wrapping_add(1) == floor_y => {
                        step_corner_terms_y_lut(
                            base,
                            x0 as usize,
                            x1 as usize,
                            floor_y,
                            fz,
                            &dot_00,
                            &dot_10,
                            &dot_01,
                            &dot_11,
                            &mut d,
                            &mut gy,
                        );
                    }
                    _ => {
                        let (nd, ng) = corner_terms_lut(
                            base,
                            x0 as usize,
                            x1 as usize,
                            floor_y,
                            fz,
                            &dot_00,
                            &dot_10,
                            &dot_01,
                            &dot_11,
                        );
                        d = nd;
                        gy = ng;
                    }
                }
                prev_floor_y = Some(floor_y);
                let run_start = iy;
                iy += 1;
                while iy <= hi && mask_matches::<BITMASK>(m_col[iy], arg) && y_floor[iy - y_lo] == floor_y {
                    iy += 1;
                }
                let run_len = iy - run_start;
                let yt_start = run_start - y_lo;
                let yt_end = iy - y_lo;
                if run_len == 1 {
                    batch.push(
                        col,
                        run_start,
                        &d,
                        &gy,
                        y_alpha[yt_start],
                        y_rel[yt_start],
                        alpha_x,
                        alpha_z,
                        amplitude,
                        avx2,
                    );
                    continue;
                }
                #[cfg(target_arch = "x86_64")]
                {
                    if run_len >= 8 && avx2 {
                        unsafe {
                            add_y_run_avx2(
                                &mut col[run_start..iy],
                                &y_alpha[yt_start..yt_end],
                                &y_rel[yt_start..yt_end],
                                &d,
                                &gy,
                                alpha_x,
                                alpha_z,
                                amplitude,
                            );
                        }
                        continue;
                    }
                    if run_len >= 4 {
                        add_y_run_sse2(
                            &mut col[run_start..iy],
                            &y_alpha[yt_start..yt_end],
                            &y_rel[yt_start..yt_end],
                            &d,
                            &gy,
                            alpha_x,
                            alpha_z,
                            amplitude,
                        );
                        continue;
                    }
                }
                for k in run_start..iy {
                    let yt_k = k - y_lo;
                    let rel_y = y_rel[yt_k];
                    let one = rel_y - 1.0;
                    let value = lerp3(
                        alpha_x,
                        y_alpha[yt_k],
                        alpha_z,
                        d[0] + gy[0] * rel_y,
                        d[1] + gy[1] * rel_y,
                        d[2] + gy[2] * one,
                        d[3] + gy[3] * one,
                        d[4] + gy[4] * rel_y,
                        d[5] + gy[5] * rel_y,
                        d[6] + gy[6] * one,
                        d[7] + gy[7] * one,
                    );
                    col[k] = col[k] + amplitude * value;
                }
            }
            batch.flush(col, alpha_x, alpha_z, amplitude, avx2);
            index += sy;
        }
    }
}

#[inline]
fn run_with_y_terms(
    base: &GradientBase,
    out: &mut [f32],
    vol: &Vol,
    xz_scale: f64,
    y_scale: f64,
    amplitude: f32,
    mut make_y: impl FnMut(i32) -> (i32, f32, f32),
) {
    use std::mem::MaybeUninit;
    let sy = vol.sy as usize;
    let y_const = vol.sy == 1 || y_scale == 0.0;
    if y_const {
        let (f, a, r) = make_y(0);
        add_volume_body_y_const(base, out, vol, xz_scale, amplitude, f, a, r);
    } else if sy <= 512 {
        let mut f_stack = [const { MaybeUninit::<i32>::uninit() }; 512];
        let mut a_stack = [const { MaybeUninit::<f32>::uninit() }; 512];
        let mut r_stack = [const { MaybeUninit::<f32>::uninit() }; 512];
        for iy in 0..sy {
            let (f, a, r) = make_y(iy as i32);
            f_stack[iy].write(f);
            a_stack[iy].write(a);
            r_stack[iy].write(r);
        }
        let (f_slice, a_slice, r_slice) = unsafe {
            (
                std::slice::from_raw_parts(f_stack.as_ptr() as *const i32, sy),
                std::slice::from_raw_parts(a_stack.as_ptr() as *const f32, sy),
                std::slice::from_raw_parts(r_stack.as_ptr() as *const f32, sy),
            )
        };
        add_volume_body(base, out, vol, xz_scale, amplitude, f_slice, a_slice, r_slice);
    } else {
        let mut f_vec = Vec::with_capacity(sy);
        let mut a_vec = Vec::with_capacity(sy);
        let mut r_vec = Vec::with_capacity(sy);
        for iy in 0..vol.sy {
            let (f, a, r) = make_y(iy);
            f_vec.push(f);
            a_vec.push(a);
            r_vec.push(r);
        }
        add_volume_body(base, out, vol, xz_scale, amplitude, &f_vec, &a_vec, &r_vec);
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn run_with_y_terms_masked<const BITMASK: bool>(
    base: &GradientBase,
    out: &mut [f32],
    vol: &Vol,
    xz_scale: f64,
    y_scale: f64,
    amplitude: f32,
    mask: &[u8],
    arg: u8,
    y_lo: usize,
    y_hi: usize,
    col_spans: &[ColSpan],
    mut make_y: impl FnMut(i32) -> (i32, f32, f32),
) {
    use std::mem::MaybeUninit;
    let sub_len = y_hi + 1 - y_lo;
    let y_const = vol.sy == 1 || y_scale == 0.0;
    if y_const {
        let (f, a, r) = make_y(0);
        add_volume_body_masked::<BITMASK>(
            base,
            out,
            vol,
            xz_scale,
            amplitude,
            true,
            0,
            &[f],
            &[a],
            &[r],
            mask,
            arg,
            col_spans,
        );
    } else if sub_len <= 512 {
        let mut f_stack = [const { MaybeUninit::<i32>::uninit() }; 512];
        let mut a_stack = [const { MaybeUninit::<f32>::uninit() }; 512];
        let mut r_stack = [const { MaybeUninit::<f32>::uninit() }; 512];
        for k in 0..sub_len {
            let (f, a, r) = make_y((y_lo + k) as i32);
            f_stack[k].write(f);
            a_stack[k].write(a);
            r_stack[k].write(r);
        }
        let (f_slice, a_slice, r_slice) = unsafe {
            (
                std::slice::from_raw_parts(f_stack.as_ptr() as *const i32, sub_len),
                std::slice::from_raw_parts(a_stack.as_ptr() as *const f32, sub_len),
                std::slice::from_raw_parts(r_stack.as_ptr() as *const f32, sub_len),
            )
        };
        add_volume_body_masked::<BITMASK>(
            base,
            out,
            vol,
            xz_scale,
            amplitude,
            false,
            y_lo,
            f_slice,
            a_slice,
            r_slice,
            mask,
            arg,
            col_spans,
        );
    } else {
        let mut f_vec = Vec::with_capacity(sub_len);
        let mut a_vec = Vec::with_capacity(sub_len);
        let mut r_vec = Vec::with_capacity(sub_len);
        for iy in y_lo..=y_hi {
            let (f, a, r) = make_y(iy as i32);
            f_vec.push(f);
            a_vec.push(a);
            r_vec.push(r);
        }
        add_volume_body_masked::<BITMASK>(
            base,
            out,
            vol,
            xz_scale,
            amplitude,
            false,
            y_lo,
            &f_vec,
            &a_vec,
            &r_vec,
            mask,
            arg,
            col_spans,
        );
    }
}

impl PerlinNoise {
    /// `PerlinNoise.addToVolume` (vanilla body). Adds `amplitude * noise` into `out`.
    pub fn add_to_volume(
        &self,
        out: &mut [f32],
        vol: &Vol,
        xz_scale: f64,
        y_scale: f64,
        amplitude: f32,
    ) {
        let base = &self.base;
        run_with_y_terms(base, out, vol, xz_scale, y_scale, amplitude, |iy| {
            let y = wrap(vol.block_y(iy) as f64 * y_scale) + base.offset_y;
            let floor_y = floor(y);
            let rel_y = (y - floor_y as f64) as f32;
            (floor_y, smoothstep(rel_y), rel_y)
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn add_to_volume_masked<const BITMASK: bool>(
        &self,
        out: &mut [f32],
        vol: &Vol,
        xz_scale: f64,
        y_scale: f64,
        amplitude: f32,
        mask: &[u8],
        arg: u8,
        y_lo: usize,
        y_hi: usize,
        col_spans: &[ColSpan],
    ) {
        let base = &self.base;
        run_with_y_terms_masked::<BITMASK>(
            base,
            out,
            vol,
            xz_scale,
            y_scale,
            amplitude,
            mask,
            arg,
            y_lo,
            y_hi,
            col_spans,
            |iy| {
                let y = wrap(vol.block_y(iy) as f64 * y_scale) + base.offset_y;
                let floor_y = floor(y);
                let rel_y = (y - floor_y as f64) as f32;
                (floor_y, smoothstep(rel_y), rel_y)
            },
        );
    }
}

impl SmearedPerlinNoise {
    /// `SmearedPerlinNoise.addToVolume` (vanilla body).
    pub fn add_to_volume(
        &self,
        out: &mut [f32],
        vol: &Vol,
        xz_scale: f64,
        y_scale: f64,
        amplitude: f32,
    ) {
        let base = &self.base;
        run_with_y_terms(base, out, vol, xz_scale, y_scale, amplitude, |iy| {
            let original_y = vol.block_y(iy) as f64 * y_scale;
            let y = wrap(original_y) + base.offset_y;
            let floor_y = floor(y);
            let rel_y = y - floor_y as f64;
            let alpha_y = smoothstep(rel_y as f32);
            let fudged = (rel_y - self.compute_fudge_y(original_y, rel_y)) as f32;
            (floor_y, alpha_y, fudged)
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn add_to_volume_masked<const BITMASK: bool>(
        &self,
        out: &mut [f32],
        vol: &Vol,
        xz_scale: f64,
        y_scale: f64,
        amplitude: f32,
        mask: &[u8],
        arg: u8,
        y_lo: usize,
        y_hi: usize,
        col_spans: &[ColSpan],
    ) {
        let base = &self.base;
        run_with_y_terms_masked::<BITMASK>(
            base,
            out,
            vol,
            xz_scale,
            y_scale,
            amplitude,
            mask,
            arg,
            y_lo,
            y_hi,
            col_spans,
            |iy| {
                let original_y = vol.block_y(iy) as f64 * y_scale;
                let y = wrap(original_y) + base.offset_y;
                let floor_y = floor(y);
                let rel_y = y - floor_y as f64;
                let alpha_y = smoothstep(rel_y as f32);
                let fudged = (rel_y - self.compute_fudge_y(original_y, rel_y)) as f32;
                (floor_y, alpha_y, fudged)
            },
        );
    }
}

impl Octave {
    pub fn add_to_volume(&self, out: &mut [f32], vol: &Vol, xz: f64, y: f64, amp: f32) {
        match self {
            Octave::Perlin(p) => p.add_to_volume(out, vol, xz, y, amp),
            Octave::Smeared(s) => s.add_to_volume(out, vol, xz, y, amp),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add_to_volume_masked<const BITMASK: bool>(
        &self,
        out: &mut [f32],
        vol: &Vol,
        xz: f64,
        y: f64,
        amp: f32,
        mask: &[u8],
        arg: u8,
        y_lo: usize,
        y_hi: usize,
        col_spans: &[ColSpan],
    ) {
        match self {
            Octave::Perlin(p) => p.add_to_volume_masked::<BITMASK>(out, vol, xz, y, amp, mask, arg, y_lo, y_hi, col_spans),
            Octave::Smeared(s) => s.add_to_volume_masked::<BITMASK>(out, vol, xz, y, amp, mask, arg, y_lo, y_hi, col_spans),
        }
    }
}

impl NoiseStack {
    /// `NoiseStack.addToVolume`: each layer adds with `xz * frequency`, `y * frequency`,
    /// `amplitude * layer.amplitude`.
    pub fn add_to_volume(&self, out: &mut [f32], vol: &Vol, xz: f64, y: f64, amplitude: f32) {
        for layer in &self.layers {
            let f = layer.frequency;
            layer
                .noise
                .add_to_volume(out, vol, xz * f, y * f, amplitude * layer.amplitude);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_to_volume_masked(
        &self,
        out: &mut [f32],
        vol: &Vol,
        xz: f64,
        y: f64,
        amplitude: f32,
        mask: &[u8],
        want: u8,
    ) {
        self.add_to_volume_masked_impl::<false>(out, vol, xz, y, amplitude, mask, want);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_to_volume_masked_bit(
        &self,
        out: &mut [f32],
        vol: &Vol,
        xz: f64,
        y: f64,
        amplitude: f32,
        mask: &[u8],
        bit: u8,
    ) {
        self.add_to_volume_masked_impl::<true>(out, vol, xz, y, amplitude, mask, bit);
    }

    #[allow(clippy::too_many_arguments)]
    fn add_to_volume_masked_impl<const BITMASK: bool>(
        &self,
        out: &mut [f32],
        vol: &Vol,
        xz: f64,
        y: f64,
        amplitude: f32,
        mask: &[u8],
        arg: u8,
    ) {
        let cols = (vol.sx * vol.sz) as usize;
        let sy = vol.sy as usize;
        if cols == 0 || sy == 0 {
            return;
        }
        let mut spans_stack = [ColSpan::EMPTY; 256];
        let mut spans_heap = Vec::new();
        let col_spans: &mut [ColSpan] = if cols <= 256 {
            &mut spans_stack[..cols]
        } else {
            spans_heap.resize(cols, ColSpan::EMPTY);
            &mut spans_heap
        };
        let mut y_lo = usize::MAX;
        let mut y_hi = 0usize;
        let mut any = false;
        for (col_idx, span_slot) in col_spans.iter_mut().enumerate() {
            let base = col_idx * sy;
            let m_col = &mask[base..base + sy];
            if let Some(lo) = m_col.iter().position(|&m| mask_matches::<BITMASK>(m, arg)) {
                let hi = m_col.iter().rposition(|&m| mask_matches::<BITMASK>(m, arg)).expect("exists");
                *span_slot = ColSpan { lo: lo as u16, hi: hi as u16 };
                y_lo = y_lo.min(lo);
                y_hi = y_hi.max(hi);
                any = true;
            }
        }
        if !any {
            return;
        }
        for layer in &self.layers {
            let f = layer.frequency;
            layer.noise.add_to_volume_masked::<BITMASK>(
                out,
                vol,
                xz * f,
                y * f,
                amplitude * layer.amplitude,
                mask,
                arg,
                y_lo,
                y_hi,
                col_spans,
            );
        }
    }
}

/// The three stacks and multipliers of `BlendedNoise.compileSampler` (overworld `old_blended_noise`).
pub struct BlendedParts {
    pub min_limit: NoiseStack,
    pub max_limit: NoiseStack,
    pub main: NoiseStack,
    pub xz_multiplier: f64,
    pub y_multiplier: f64,
    pub main_xz_scale: f64,
    pub main_y_scale: f64,
}

impl BlendedNoise {
    /// Clones out the parts needed to compile `BlendedNoise` as Lerp(Clamp(main + 0.5), min, max).
    pub fn parts(&self) -> BlendedParts {
        BlendedParts {
            min_limit: self.min_limit.clone(),
            max_limit: self.max_limit.clone(),
            main: self.main.clone(),
            xz_multiplier: self.xz_multiplier,
            y_multiplier: self.y_multiplier,
            main_xz_scale: self.main_xz_scale,
            main_y_scale: self.main_y_scale,
        }
    }
}
