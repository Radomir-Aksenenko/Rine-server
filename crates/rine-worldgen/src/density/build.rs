//! Builds the compiled `Tree` from the bundled vanilla 26.3 JSON, mirroring
//! `DensityFunctionCompiler` + the per-class `compileSampler` specialisations that change which
//! arithmetic form a node uses (constant operands, `div` by constant as multiply by reciprocal).
//!
//! Reference strings (`"minecraft:overworld/continents"`) are inlined (`INLINE_REFERENCE`); each
//! referenced file is built once and shared. Noise names resolve to `noise/<name>.json`, which is
//! instantiated as `NormalNoise.create(RandomState.random.fromHashOf(id))`, as `Noises.instantiate`
//! does. The `SLICE_UNIFORM_AXES` rewrite is skipped: it only inserts slices that do not change
//! values (the sliced input does not depend on that axis).

use std::collections::HashMap;

use serde_json::Value;

use crate::datapack::{normalize_id, WorldgenOverlay};
use crate::density::assets::FILES;
use crate::density::spline::Sp;
use crate::density::tree::{Axis, DistanceMetric, InterpInfo, Node, RoundOp, Tiling, Tree, UnaryOp};
use crate::noise::{BlendedParts, Normalization, NormalNoise, NoiseStack, SimplexNoise};
use crate::random::{AnyRng, Legacy, Positional, Rng, Xoroshiro};

pub type BuildResult<T> = Result<T, String>;

const BLENDED_NOISE_SEED: &str = "minecraft:terrain";

/// Looks up a bundled file by its path relative to the worldgen data root.
pub fn bundled(rel: &str) -> BuildResult<&'static str> {
    FILES
        .iter()
        .find(|(name, _)| *name == rel)
        .map(|(_, text)| *text)
        .ok_or_else(|| format!("missing bundled file {rel}"))
}

fn strip_ns(name: &str) -> BuildResult<&str> {
    name.strip_prefix("minecraft:")
        .ok_or_else(|| format!("expected a minecraft: id, got {name}"))
}

fn parse_json(rel: &str) -> BuildResult<Value> {
    serde_json::from_str(bundled(rel)?).map_err(|e| format!("{rel}: {e}"))
}

fn f32_of(v: &Value) -> BuildResult<f32> {
    v.as_f64()
        .map(|d| d as f32)
        .ok_or_else(|| format!("expected a number, got {v}"))
}

fn f64_of(v: &Value) -> BuildResult<f64> {
    v.as_f64()
        .ok_or_else(|| format!("expected a number, got {v}"))
}

fn i32_of(v: &Value) -> BuildResult<i32> {
    v.as_i64()
        .map(|i| i as i32)
        .ok_or_else(|| format!("expected an integer, got {v}"))
}

fn field<'a>(v: &'a Value, key: &str) -> BuildResult<&'a Value> {
    v.get(key).ok_or_else(|| format!("missing field {key} in {v}"))
}

/// Compile-time state for one `RandomState` (seed-driven; supports Xoroshiro & Legacy RNG and datapack overlays).
pub struct Builder<'a> {
    seed: i64,
    legacy_random_source: bool,
    overlay: Option<&'a WorldgenOverlay>,
    nodes: Vec<Node>,
    noises: Vec<NoiseStack>,
    noise_index: HashMap<String, usize>,
    names: HashMap<String, u32>,
    noise_nodes: HashMap<(usize, u64, u64), u32>,
    cache_nodes: HashMap<u32, u32>,
    cache_count: usize,
    random: Positional,
}

impl Builder<'static> {
    pub fn new(seed: i64) -> Self {
        Self::new_with(seed, false, None)
    }
}

impl<'a> Builder<'a> {
    /// Creates a `Builder` matching `RandomState(noises, seed, useLegacyRandom, ...)` with an optional datapack overlay.
    pub fn new_with(seed: i64, legacy_random_source: bool, overlay: Option<&'a WorldgenOverlay>) -> Self {
        let random = if legacy_random_source {
            AnyRng::new_legacy(seed).fork_positional()
        } else {
            Xoroshiro::new(seed).fork_positional()
        };
        Self {
            seed,
            legacy_random_source,
            overlay,
            nodes: Vec::new(),
            noises: Vec::new(),
            noise_index: HashMap::new(),
            names: HashMap::new(),
            noise_nodes: HashMap::new(),
            cache_nodes: HashMap::new(),
            cache_count: 0,
            random,
        }
    }

    pub fn overlay(&self) -> Option<&'a WorldgenOverlay> {
        self.overlay
    }

    pub fn legacy_random_source(&self) -> bool {
        self.legacy_random_source
    }

    pub fn cache_count(&self) -> usize {
        self.cache_count
    }

    pub fn nodes(&self) -> &[crate::density::tree::Node] {
        &self.nodes
    }

    pub fn into_tree(self) -> Tree {
        Tree::new(self.nodes, self.noises, self.cache_count)
    }

    fn push(&mut self, node: Node) -> u32 {
        self.nodes.push(node);
        (self.nodes.len() - 1) as u32
    }

    fn const_of(&self, id: u32) -> Option<f32> {
        match self.nodes[id as usize] {
            Node::Const(c) => Some(c),
            _ => None,
        }
    }

    fn is_zero(&self, id: u32) -> bool {
        matches!(self.nodes[id as usize], Node::Const(c) if c.to_bits() == 0)
    }

    /// `RandomState.createNoiseSampler` / `Noises.instantiate`: builds a noise once by id.
    /// Supports `Noises.TEMPERATURE_NETHER` / `VEGETATION_NETHER` legacy FBM and datapack overrides.
    pub fn noise(&mut self, name: &str) -> BuildResult<usize> {
        let key = normalize_id(name);
        if let Some(&i) = self.noise_index.get(&key) {
            return Ok(i);
        }
        let v = if let Some(ov) = self.overlay.and_then(|o| o.noise.get(&key)) {
            ov.clone()
        } else {
            let short = strip_ns(&key)?;
            parse_json(&format!("noise/{short}.json"))?
        };
        let base_amplitude = f64_of(field(&v, "base_amplitude")?)?;
        let base_octave = i32_of(field(&v, "base_octave")?)?;
        // NormalNoise.Builder default octave_count is 1 when the JSON omits it.
        let octave_count = match v.get("octave_count") {
            Some(c) => i32_of(c)? as usize,
            None => 1,
        };
        let normalize = match v.get("normalize").and_then(Value::as_str) {
            None | Some("enabled") => Normalization::Enabled,
            Some("disabled") => Normalization::Disabled,
            Some("legacy") => Normalization::Legacy,
            Some(other) => return Err(format!("unknown noise normalization {other}")),
        };
        let modifiers: Vec<f64> = match v.get("amplitude_modifiers") {
            Some(arr) => arr
                .as_array()
                .ok_or("amplitude_modifiers must be an array")?
                .iter()
                .map(f64_of)
                .collect::<BuildResult<_>>()?,
            None => Vec::new(),
        };
        let normal = NormalNoise::new(
            base_amplitude,
            base_octave,
            octave_count,
            normalize,
            &modifiers,
        );
        // Vanilla `RandomState.createNoiseSampler`: legacy Nether biome temperature/vegetation noises.
        let stack = if key == "minecraft:nether/temperature" {
            let mut rng = AnyRng::new_legacy(self.seed);
            normal.create_for_legacy_nether_biome(&mut rng)
        } else if key == "minecraft:nether/vegetation" {
            let mut rng = AnyRng::new_legacy(self.seed.wrapping_add(1));
            normal.create_for_legacy_nether_biome(&mut rng)
        } else {
            let mut rng = self.random.from_hash_of(&key);
            normal.create(&mut rng)
        };
        self.noises.push(stack);
        let idx = self.noises.len() - 1;
        self.noise_index.insert(key, idx);
        Ok(idx)
    }

    /// Resolves `<ns>:<path>` to a built density function (overlay first, then bundled; shared across refs).
    pub fn reference(&mut self, name: &str) -> BuildResult<u32> {
        let key = normalize_id(name);
        if let Some(&id) = self.names.get(&key) {
            return Ok(id);
        }
        let v = if let Some(ov) = self.overlay.and_then(|o| o.density_function.get(&key)) {
            ov.clone()
        } else {
            let short = strip_ns(&key)?;
            parse_json(&format!("density_function/{short}.json"))?
        };
        let id = self.df(&v)?;
        self.names.insert(key, id);
        Ok(id)
    }

    /// Builds a density function JSON value (number, reference string, or typed object).
    pub fn df(&mut self, v: &Value) -> BuildResult<u32> {
        match v {
            Value::Number(_) => {
                let c = f32_of(v)?;
                Ok(self.push(Node::Const(c)))
            }
            Value::String(s) => self.reference(s),
            Value::Object(_) => self.typed(v),
            _ => Err(format!("unsupported density function {v}")),
        }
    }

    fn df_field(&mut self, v: &Value, key: &str) -> BuildResult<u32> {
        let inner = field(v, key)?;
        self.df(inner)
    }

    fn typed(&mut self, v: &Value) -> BuildResult<u32> {
        let ty = field(v, "type")?
            .as_str()
            .ok_or("type must be a string")?;
        let ty = strip_ns(ty)?;
        match ty {
            "constant" => {
                let val = v.get("value").or_else(|| v.get("argument")).ok_or_else(|| format!("missing constant value in {v}"))?;
                Ok(self.push(Node::Const(f32_of(val)?)))
            }
            "abs" => self.unary(v, UnaryOp::Abs),
            "square" => self.unary(v, UnaryOp::Square),
            "cube" => self.unary(v, UnaryOp::Cube),
            "sqrt" => self.unary(v, UnaryOp::Sqrt),
            "half_negative" => self.unary(v, UnaryOp::HalfNegative),
            "quarter_negative" => self.unary(v, UnaryOp::QuarterNegative),
            "reciprocal" => self.unary(v, UnaryOp::Reciprocal),
            "negate" => self.unary(v, UnaryOp::Negate),
            "squeeze" => self.unary(v, UnaryOp::Squeeze),
            "log" => self.unary(v, UnaryOp::Log),
            "sign" => self.unary(v, UnaryOp::Sign),
            "floor" => self.round(v, RoundOp::Floor),
            "round" => self.round(v, RoundOp::Round),
            "ceil" => self.round(v, RoundOp::Ceil),
            "truncate" => self.round(v, RoundOp::Truncate),
            "pow" => {
                let base = self.df_field(v, "base")?;
                let exp = self.df_field(v, "exponent")?;
                if let Some(bv) = self.const_of(base) {
                    Ok(self.push(Node::PowConstBase(bv as f64, exp)))
                } else if let Some(ev) = self.const_of(exp) {
                    let abs_e = ev.abs();
                    let special = if abs_e == 0.5 {
                        Some(self.push(Node::Unary(UnaryOp::Sqrt, base)))
                    } else if abs_e == 1.0 {
                        Some(base)
                    } else if abs_e == 2.0 {
                        Some(self.push(Node::Unary(UnaryOp::Square, base)))
                    } else if abs_e == 3.0 {
                        Some(self.push(Node::Unary(UnaryOp::Cube, base)))
                    } else {
                        None
                    };
                    match special {
                        Some(node) if ev >= 0.0 => Ok(node),
                        Some(node) => Ok(self.push(Node::Unary(UnaryOp::Reciprocal, node))),
                        None => Ok(self.push(Node::PowConstExp(base, ev as f64))),
                    }
                } else {
                    Ok(self.push(Node::Pow(base, exp)))
                }
            }
            "slice" => {
                let axis = match field(v, "axis")?.as_str().ok_or("axis must be a string")? {
                    "x" => Axis::X,
                    "y" => Axis::Y,
                    "z" => Axis::Z,
                    other => return Err(format!("unknown axis {other}")),
                };
                let coord = i32_of(field(v, "coordinate")?)?;
                let input = self.df_field(v, "input")?;
                // SliceFunction.compileSampler: fuse X+Z or Z+X slices into XzSampler.
                match (&self.nodes[input as usize], axis) {
                    (&Node::Slice { axis: Axis::Z, coord: z, input: inner }, Axis::X) => {
                        Ok(self.push(Node::SliceXz { x: coord, z, input: inner }))
                    }
                    (&Node::Slice { axis: Axis::X, coord: x, input: inner }, Axis::Z) => {
                        Ok(self.push(Node::SliceXz { x, z: coord, input: inner }))
                    }
                    _ => Ok(self.push(Node::Slice { axis, coord, input })),
                }
            }
            "end_outer_islands" => {
                // EndIslandFunction.compileSampler + RandomState.createEndIslandRandom:
                // LegacyRandomSource(seed), consumeCount(17292), SimplexNoise(random, true).
                let mut rng = Legacy::new(self.seed);
                rng.consume_count(17292);
                let noise = SimplexNoise::new_discard_offset(&mut rng);
                Ok(self.push(Node::EndOuterIslands(Box::new(noise))))
            }
            "distance_to_point" => {
                let pt = field(v, "point")?.as_array().ok_or("point must be an array")?;
                if pt.len() != 3 {
                    return Err(format!("point must have 3 elements, got {}", pt.len()));
                }
                let x = i32_of(&pt[0])?;
                let y = i32_of(&pt[1])?;
                let z = i32_of(&pt[2])?;
                let metric = match field(v, "metric")?.as_str().ok_or("metric must be a string")? {
                    "euclidean" => DistanceMetric::Euclidean,
                    "euclidean_squared" => DistanceMetric::EuclideanSquared,
                    "manhattan" => DistanceMetric::Manhattan,
                    "chebyshev" => DistanceMetric::Chebyshev,
                    other => return Err(format!("unknown distance metric {other}")),
                };
                Ok(self.push(Node::DistanceToPoint { x, y, z, metric }))
            }
            "add" => self.binary(v, "add"),
            "sub" => self.binary(v, "sub"),
            "mul" => self.binary(v, "mul"),
            "div" => self.binary(v, "div"),
            "min" => self.binary(v, "min"),
            "max" => self.binary(v, "max"),
            "lerp" => {
                let a = self.df_field(v, "alpha")?;
                let f = self.df_field(v, "first")?;
                let s = self.df_field(v, "second")?;
                Ok(self.push(Node::Lerp(a, f, s)))
            }
            "clamp" => {
                let input = self.df_field(v, "input")?;
                let min = f32_of(field(v, "min")?)?;
                let max = f32_of(field(v, "max")?)?;
                Ok(self.push(Node::Clamp(input, min, max)))
            }
            "range_choice" => {
                let input = self.df_field(v, "input")?;
                let min = f32_of(field(v, "min_inclusive")?)?;
                let max = f32_of(field(v, "max_exclusive")?)?;
                let inr = self.df_field(v, "when_in_range")?;
                let outr = self.df_field(v, "when_out_of_range")?;
                Ok(self.push(Node::RangeChoice {
                    input,
                    min,
                    max,
                    in_range: inr,
                    out_range: outr,
                }))
            }
            "interval_select" => {
                let input = self.df_field(v, "input")?;
                let thresholds = field(v, "thresholds")?
                    .as_array()
                    .ok_or("thresholds must be an array")?
                    .iter()
                    .map(f32_of)
                    .collect::<BuildResult<Vec<f32>>>()?;
                let children = field(v, "functions")?
                    .as_array()
                    .ok_or("functions must be an array")?
                    .iter()
                    .map(|f| self.df(f))
                    .collect::<BuildResult<Vec<u32>>>()?;
                Ok(self.push(Node::IntervalSelect {
                    input,
                    thresholds,
                    children,
                }))
            }
            "spline" => {
                let mut coords = Vec::new();
                let sp = self.spline(field(v, "spline")?, &mut coords)?;
                match sp {
                    Sp::Constant(c) => Ok(self.push(Node::Opaque(c))),
                    sp => Ok(self.push(Node::Spline { coords, sp })),
                }
            }
            "noise" => {
                let name = field(v, "noise")?.as_str().ok_or("noise must be a name")?;
                let xz = f64_of(field(v, "xz_scale")?)?;
                let ys = f64_of(field(v, "y_scale")?)?;
                let noise = self.noise(name)?;
                let shift_x = self.optional_df(v, "shift_x")?;
                let shift_y = self.optional_df(v, "shift_y")?;
                let shift_z = self.optional_df(v, "shift_z")?;
                let zx = self.is_zero(shift_x);
                let zy = self.is_zero(shift_y);
                let zz = self.is_zero(shift_z);
                if zx && zy && zz {
                    let key = (noise, xz.to_bits(), ys.to_bits());
                    if let Some(&existing) = self.noise_nodes.get(&key) {
                        return Ok(existing);
                    }
                    let id = self.push(Node::NoiseSample { noise, xz, y: ys });
                    self.noise_nodes.insert(key, id);
                    Ok(id)
                } else {
                    Ok(self.push(if zy {
                        Node::ShiftedXz {
                            shift_x,
                            shift_z,
                            noise,
                            xz,
                            y: ys,
                        }
                    } else {
                        Node::ShiftedXyz {
                            shift_x,
                            shift_y,
                            shift_z,
                            noise,
                            xz,
                            y: ys,
                        }
                    }))
                }
            }
            "shift_a" => {
                let name = field(v, "noise")?.as_str().ok_or("noise must be a name")?;
                let noise = self.noise(name)?;
                let sampler = self.push(Node::NoiseSample {
                    noise,
                    xz: 0.25,
                    y: 0.0,
                });
                Ok(self.push(Node::MulC(sampler, 4.0)))
            }
            "shift_b" => {
                let name = field(v, "noise")?.as_str().ok_or("noise must be a name")?;
                let noise = self.noise(name)?;
                Ok(self.push(Node::ShiftB { noise }))
            }
            "shift" => {
                let name = field(v, "noise")?.as_str().ok_or("noise must be a name")?;
                let noise = self.noise(name)?;
                let sampler = self.push(Node::NoiseSample {
                    noise,
                    xz: 0.25,
                    y: 0.25,
                });
                Ok(self.push(Node::MulC(sampler, 4.0)))
            }
            "gradient" => {
                let axis = match field(v, "axis")?.as_str().ok_or("axis must be a string")? {
                    "x" => Axis::X,
                    "y" => Axis::Y,
                    "z" => Axis::Z,
                    other => return Err(format!("unknown axis {other}")),
                };
                let tiling = match v.get("tiling").and_then(Value::as_str) {
                    None | Some("clamp_to_edge") => Tiling::ClampToEdge,
                    Some("repeat") => Tiling::Repeat,
                    Some("mirrored_repeat") => Tiling::MirroredRepeat,
                    Some(other) => return Err(format!("unknown tiling {other}")),
                };
                let from = i32_of(field(v, "from_coordinate")?)?;
                let to = i32_of(field(v, "to_coordinate")?)?;
                let from_value = f32_of(field(v, "from_value")?)?;
                let to_value = f32_of(field(v, "to_value")?)?;
                let range = to - from;
                let factor = (to_value - from_value) / (range as f32);
                Ok(self.push(Node::Gradient {
                    axis,
                    tiling,
                    from_coord: from,
                    min_coord: from.min(to),
                    max_coord: from.max(to),
                    coord_range: range,
                    from_value,
                    factor,
                }))
            }
            "find_top_surface" => {
                let density = self.df_field(v, "density")?;
                let upper = self.df_field(v, "upper_bound")?;
                let lower = i32_of(field(v, "lower_bound")?)?;
                let cell_height = i32_of(field(v, "cell_height")?)?;
                Ok(self.push(Node::FindTopSurface {
                    density,
                    upper,
                    lower,
                    cell_height,
                }))
            }
            "cache" => {
                let input = self.df_field(v, "input")?;
                if let Some(&existing) = self.cache_nodes.get(&input) {
                    return Ok(existing);
                }
                let id = self.cache_count;
                self.cache_count += 1;
                let node_id = self.push(Node::Cache { id, input });
                self.cache_nodes.insert(input, node_id);
                Ok(node_id)
            }
            "blend_density" => {
                let input = self.df_field(v, "input")?;
                Ok(self.push(Node::BlendDensity(input)))
            }
            "blend_alpha" => Ok(self.push(Node::BlendAlpha)),
            "blend_offset" => Ok(self.push(Node::BlendOffset)),
            "beardifier" => Ok(self.push(Node::Beardifier)),
            "interpolated" => {
                let input = self.df_field(v, "input")?;
                let cxz = i32_of(field(v, "cell_size_xz")?)?;
                let cy = i32_of(field(v, "cell_size_y")?)?;
                Ok(self.push(Node::Interpolated(InterpInfo {
                    input,
                    cell_xz: cxz,
                    cell_y: cy,
                    inv_xz: 1.0_f32 / (cxz as f32),
                    inv_y: 1.0_f32 / (cy as f32),
                })))
            }
            "old_blended_noise" => {
                let xz_scale = f64_of(field(v, "xz_scale")?)?;
                let y_scale = f64_of(field(v, "y_scale")?)?;
                let xz_factor = f64_of(field(v, "xz_factor")?)?;
                let y_factor = f64_of(field(v, "y_factor")?)?;
                let smear = f64_of(field(v, "smear_scale_multiplier")?)?;
                self.old_blended_noise(xz_scale, y_scale, xz_factor, y_factor, smear)
            }
            other => Err(format!("unsupported density function type {other}")),
        }
    }

    fn unary(&mut self, v: &Value, op: UnaryOp) -> BuildResult<u32> {
        let input = self.df_field(v, "input")?;
        Ok(self.push(Node::Unary(op, input)))
    }

    fn round(&mut self, v: &Value, op: RoundOp) -> BuildResult<u32> {
        let input = self.df_field(v, "input")?;
        match v.get("multiple") {
            None => Ok(self.push(Node::RoundInt(op, input))),
            Some(m) => {
                let mult = self.df(m)?;
                if self.const_of(mult) == Some(1.0) {
                    Ok(self.push(Node::RoundInt(op, input)))
                } else {
                    Ok(self.push(Node::Round(op, input, mult)))
                }
            }
        }
    }

    /// `BinaryFunction.compileSampler` specialisations: constant operands select the Const*
    /// samplers; `div` by a constant becomes multiply by `1/c`.
    fn binary(&mut self, v: &Value, ty: &str) -> BuildResult<u32> {
        let l = self.df_field(v, "left")?;
        let r = self.df_field(v, "right")?;
        let lc = self.const_of(l);
        let rc = self.const_of(r);
        Ok(match ty {
            "add" => match (lc, rc) {
                (Some(c), _) => self.push(Node::AddC(r, c)),
                (None, Some(c)) => self.push(Node::AddC(l, c)),
                _ => self.push(Node::Add(l, r)),
            },
            "sub" => match (lc, rc) {
                (Some(c), _) => self.push(Node::SubC(c, r)),
                (None, Some(c)) => self.push(Node::AddC(l, -c)),
                _ => self.push(Node::Sub(l, r)),
            },
            "mul" => match (lc, rc) {
                (Some(c), _) => self.push(Node::MulC(r, c)),
                (None, Some(c)) => self.push(Node::MulC(l, c)),
                _ => self.push(Node::Mul(l, r)),
            },
            "div" => match (lc, rc) {
                (Some(c), _) => self.push(Node::DivC(c, r)),
                (None, Some(c)) => self.push(Node::MulC(l, 1.0_f32 / c)),
                _ => self.push(Node::Div(l, r)),
            },
            "min" => match (lc, rc) {
                (Some(c), _) => self.push(Node::MinC(r, c)),
                (None, Some(c)) => self.push(Node::MinC(l, c)),
                _ => self.push(Node::Min(l, r, f32::NEG_INFINITY)),
            },
            "max" => match (lc, rc) {
                (Some(c), _) => self.push(Node::MaxC(r, c)),
                (None, Some(c)) => self.push(Node::MaxC(l, c)),
                _ => self.push(Node::Max(l, r, f32::INFINITY)),
            },
            _ => unreachable!(),
        })
    }

    fn optional_df(&mut self, v: &Value, key: &str) -> BuildResult<u32> {
        match v.get(key) {
            Some(inner) => self.df(inner),
            None => Ok(self.push(Node::Const(0.0))),
        }
    }

    /// `old_blended_noise` compiled as `Lerp(Clamp(main + 0.5, 0, 1), minLimit, maxLimit)`.
    /// Vanilla `RandomState.createRandom`: uses `new LegacyRandomSource(seed)` when `legacy_random_source = true`.
    fn old_blended_noise(
        &mut self,
        xz_scale: f64,
        y_scale: f64,
        xz_factor: f64,
        y_factor: f64,
        smear: f64,
    ) -> BuildResult<u32> {
        let mut rng = if self.legacy_random_source {
            AnyRng::new_legacy(self.seed)
        } else {
            self.random.from_hash_of(BLENDED_NOISE_SEED)
        };
        let BlendedParts {
            min_limit,
            max_limit,
            main,
            xz_multiplier,
            y_multiplier,
            main_xz_scale,
            main_y_scale,
        } = crate::noise::BlendedNoise::new(&mut rng, xz_scale, y_scale, xz_factor, y_factor, smear)
            .parts();
        let min_idx = self.push_stack(min_limit);
        let max_idx = self.push_stack(max_limit);
        let main_idx = self.push_stack(main);
        let min_node = self.push(Node::NoiseSample {
            noise: min_idx,
            xz: xz_multiplier,
            y: y_multiplier,
        });
        let max_node = self.push(Node::NoiseSample {
            noise: max_idx,
            xz: xz_multiplier,
            y: y_multiplier,
        });
        let main_node = self.push(Node::NoiseSample {
            noise: main_idx,
            xz: main_xz_scale,
            y: main_y_scale,
        });
        let shifted = self.push(Node::AddC(main_node, 0.5));
        let choice = self.push(Node::Clamp(shifted, 0.0, 1.0));
        Ok(self.push(Node::Lerp(choice, min_node, max_node)))
    }

    fn push_stack(&mut self, stack: NoiseStack) -> usize {
        self.noises.push(stack);
        self.noises.len() - 1
    }

    /// `SplineFunction` coordinates and `CubicSpline` points. Coordinates are deduplicated by node.
    fn spline(&mut self, v: &Value, coords: &mut Vec<u32>) -> BuildResult<Sp> {
        if let Some(c) = v.as_f64() {
            return Ok(Sp::Constant(c as f32));
        }
        let coordinate = self.df_field(v, "coordinate")?;
        let slot = match coords.iter().position(|&c| c == coordinate) {
            Some(i) => i,
            None => {
                coords.push(coordinate);
                coords.len() - 1
            }
        };
        let points = field(v, "points")?
            .as_array()
            .ok_or("points must be an array")?;
        let mut locations = Vec::with_capacity(points.len());
        let mut values = Vec::with_capacity(points.len());
        let mut derivatives = Vec::with_capacity(points.len());
        for p in points {
            locations.push(f32_of(field(p, "location")?)?);
            values.push(self.spline(field(p, "value")?, coords)?);
            derivatives.push(f32_of(field(p, "derivative")?)?);
        }
        Ok(Sp::Multi {
            coord: slot,
            locations,
            values,
            derivatives,
        })
    }

    /// The `noise_router` entries of `noise_settings/overworld.json`, resolved to node ids.
    pub fn router_entries(&mut self) -> BuildResult<HashMap<String, u32>> {
        self.router_entries_for("noise_settings/overworld.json")
    }

    /// The `noise_router` entries of any bundled `noise_settings/*.json` (`overworld`, `amplified`,
    /// `large_biomes`, `caves`, `floating_islands`), supporting both string refs and inline graphs.
    pub fn router_entries_for(&mut self, settings_rel: &str) -> BuildResult<HashMap<String, u32>> {
        let settings = parse_json(settings_rel)?;
        let router = field(&settings, "noise_router")?
            .as_object()
            .ok_or("noise_router must be an object")?;
        let mut out = HashMap::new();
        for (key, value) in router {
            out.insert(key.clone(), self.df(value)?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::density::tree::Ctx;
    use crate::volume::Vol;
    use serde_json::json;

    #[test]
    fn density_missing_five_types_compile_and_eval() {
        let mut b = Builder::new(12345);

        let end_isl = b.df(&json!({"type": "minecraft:end_outer_islands"})).unwrap();
        let dist_euc = b.df(&json!({
            "type": "minecraft:distance_to_point",
            "point": [10, 20, 30],
            "metric": "euclidean"
        })).unwrap();
        let dist_sq = b.df(&json!({
            "type": "minecraft:distance_to_point",
            "point": [10, 20, 30],
            "metric": "euclidean_squared"
        })).unwrap();
        let dist_man = b.df(&json!({
            "type": "minecraft:distance_to_point",
            "point": [10, 20, 30],
            "metric": "manhattan"
        })).unwrap();
        let dist_cheb = b.df(&json!({
            "type": "minecraft:distance_to_point",
            "point": [10, 20, 30],
            "metric": "chebyshev"
        })).unwrap();

        let grad_x = json!({
            "type": "minecraft:gradient",
            "axis": "x",
            "from_coordinate": 0,
            "to_coordinate": 10,
            "from_value": -2.5,
            "to_value": 7.5
        });
        let pow_sq = b.df(&json!({"type": "minecraft:pow", "base": grad_x, "exponent": 2.0})).unwrap();
        let pow_inv_sq = b.df(&json!({"type": "minecraft:pow", "base": 2.0, "exponent": 3.0})).unwrap();
        let pow_gen = b.df(&json!({"type": "minecraft:pow", "base": grad_x, "exponent": 1.5})).unwrap();
        let slice_x = b.df(&json!({"type": "minecraft:slice", "axis": "x", "coordinate": 4, "input": grad_x})).unwrap();
        let slice_xz = b.df(&json!({
            "type": "minecraft:slice", "axis": "x", "coordinate": 10,
            "input": {"type": "minecraft:slice", "axis": "z", "coordinate": 30, "input": {
                "type": "minecraft:distance_to_point", "point": [10, 20, 30], "metric": "manhattan"
            }}
        })).unwrap();
        let round_int = b.df(&json!({"type": "minecraft:round", "input": grad_x})).unwrap();
        let floor_mult = b.df(&json!({"type": "minecraft:floor", "input": grad_x, "multiple": 2.0})).unwrap();
        let ceil_int = b.df(&json!({"type": "minecraft:ceil", "input": grad_x})).unwrap();
        let trunc_int = b.df(&json!({"type": "minecraft:truncate", "input": grad_x})).unwrap();

        let tree = b.into_tree();
        let mut ctx = Ctx::uncached();

        // end_outer_islands: inside 64 chunks radius (4096) returns (-100 - 8) / 128 = -0.84375.
        assert_eq!(tree.value(end_isl, &mut ctx, 0, 64, 0), -0.84375);
        // Outside 64 chunks, stays within EndIslandFunction.range() = [-0.84375, 0.5625].
        let v_far = tree.value(end_isl, &mut ctx, 2000, 64, 2000);
        assert!((-0.84375..=0.5625).contains(&v_far));

        // distance_to_point from (10,20,30) to (13,24,30) -> dx=-3, dy=-4, dz=0.
        assert!((tree.value(dist_euc, &mut ctx, 13, 24, 30) - 5.0).abs() < 1e-6);
        assert_eq!(tree.value(dist_sq, &mut ctx, 13, 24, 30), 25.0);
        assert_eq!(tree.value(dist_man, &mut ctx, 13, 24, 30), 7.0);
        assert_eq!(tree.value(dist_cheb, &mut ctx, 13, 24, 30), 4.0);

        // pow: at x=6, grad_x = 3.5.
        assert_eq!(tree.value(pow_sq, &mut ctx, 6, 0, 0), 12.25);
        assert_eq!(tree.value(pow_inv_sq, &mut ctx, 0, 0, 0), 8.0);
        assert!((tree.value(pow_gen, &mut ctx, 4, 0, 0) - (1.5f64.powf(1.5) as f32)).abs() < 1e-6);

        // slice: x=4 -> grad_x(4) = 1.5 regardless of queried x.
        assert_eq!(tree.value(slice_x, &mut ctx, 99, 0, 0), 1.5);
        // fused X+Z slice at (10, y, 30) -> manhattan distance to (10, 20, 30) = |20 - y|.
        assert_eq!(tree.value(slice_xz, &mut ctx, -50, 25, 123), 5.0);

        // round: at x=2, grad_x = -0.5; Java Math.round(-0.5f) == 0.0!
        assert_eq!(tree.value(round_int, &mut ctx, 2, 0, 0), 0.0);
        // at x=1, grad_x = -1.5; floor(-1.5 / 2.0) * 2.0 = -2.0; ceil(-1.5) = -1.0; trunc(-1.5) = -1.0.
        assert_eq!(tree.value(floor_mult, &mut ctx, 1, 0, 0), -2.0);
        assert_eq!(tree.value(ceil_int, &mut ctx, 1, 0, 0), -1.0);
        assert_eq!(tree.value(trunc_int, &mut ctx, 1, 0, 0), -1.0);

        // Verify volume() matches value() for every node.
        let vol = Vol::new(3, 3, 3, 0, 19, 29);
        let mut buf = vec![0.0f32; vol.size()];
        for node_id in [end_isl, dist_euc, dist_man, pow_sq, pow_gen, slice_x, slice_xz, round_int, floor_mult] {
            tree.volume(node_id, &mut ctx, &vol, &mut buf);
            for z in 0..vol.sz {
                for x in 0..vol.sx {
                    for y in 0..vol.sy {
                        let expected = tree.value(node_id, &mut ctx, vol.block_x(x), vol.block_y(y), vol.block_z(z));
                        let actual = buf[vol.index(x, y, z)];
                        assert!(
                            (expected.is_nan() && actual.is_nan()) || expected.to_bits() == actual.to_bits(),
                            "volume mismatch for node {node_id} at ({x},{y},{z}): expected {expected}, got {actual}"
                        );
                    }
                }
            }
        }
    }
}
