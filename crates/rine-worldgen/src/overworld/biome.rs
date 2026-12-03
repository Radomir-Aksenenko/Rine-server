//! Overworld biomes: the parameter list (from the datagen report), per-biome temperature, the
//! `BiomeManager` zoom (fiddled) lookup, and `Biome.getTemperature` with its noises.

use crate::datapack::{normalize_id, BiomeSourceSpec, WorldgenOverlay};
use crate::noise::SimplexNoise;
use crate::overworld::climate::{quantize, ParameterList, Space, Target};
use crate::overworld::sha256;
use crate::random::{Legacy, Rng};

const BUNDLE: &str = include_str!("../../assets/worldgen/overworld_biomes.txt");
const NETHER_BUNDLE: &str = include_str!("../../assets/worldgen/nether_biomes.txt");
const ALL_BIOMES_BUNDLE: &str = include_str!("../../assets/worldgen/all_biomes.txt");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemperatureModifier {
    None,
    Frozen,
}

/// Active Vanilla 26.3 `BiomeSource` strategy.
#[derive(Clone, Debug)]
pub enum BiomeSourceKind {
    MultiNoise,
    /// `TheEndBiomeSource`: central island <= 4096 chunks^2 -> biome 0 (`the_end`), else `erosion` thresholds.
    TheEnd,
    /// `FixedBiomeSource`: constant biome index everywhere.
    Fixed(u16),
    /// `CheckerboardColumnBiomeSource`: 2D checkerboard over `biomes`.
    Checkerboard(CheckerboardColumnBiomeSource),
}

pub struct Biomes {
    pub names: Vec<String>,
    pub base_temperature: Vec<f32>,
    pub(crate) precipitation: Vec<bool>,
    pub modifier: Vec<TemperatureModifier>,
    /// Per-biome configured carver names (without `minecraft:` prefix when vanilla).
    pub carver_lists: Vec<Vec<String>>,
    /// Max `(y - snow_level)` where `temperature >= 0.15` for all `(x, z)`, or `i32::MIN` if cold/frozen.
    freeze_dy_threshold: Vec<i32>,
    pub list: ParameterList,
    /// Quantized parameter points in list order, with biome index (for tests).
    pub points: Vec<(Space, u16)>,
    source_kind: BiomeSourceKind,
    /// `BiomeManager.obfuscateSeed(seed)` for the level seed.
    zoom_seed: i64,
    temp_noise: Simplex2,
    frozen: Vec<(Simplex2, f64, f32)>,
    info_noise: Simplex2,
}

/// A 2D `SimplexNoise` (discarded offset) wrapped with the `NoiseStack` layer rule when needed.
struct Simplex2(SimplexNoise);

impl Simplex2 {
    fn get(&self, x: f64, y: f64) -> f32 {
        self.0.get_value_2d(x, y)
    }
}

/// `Biome.BIOME_INFO_NOISE.get(x, z)` (`Noise.get(double, double)`, a float widened by the caller). A static in
/// vanilla (`new SimplexNoise(new WorldgenRandom(new LegacyRandomSource(2345L)), true)`), independent of the seed.
pub fn biome_info_noise(x: f64, z: f64) -> f32 {
    static NOISE: std::sync::OnceLock<SimplexNoise> = std::sync::OnceLock::new();
    NOISE.get_or_init(|| simplex_discard(2345).1).get_value_2d(x, z)
}

/// `Biome.FROZEN_TEMPERATURE_NOISE`, `Biome.TEMPERATURE_NOISE`, `Biome.BIOME_INFO_NOISE` use
/// `new WorldgenRandom(new LegacyRandomSource(seed))`; `WorldgenRandom` forwards to the legacy source.
fn simplex_discard(seed: i64) -> (Legacy, SimplexNoise) {
    let mut rng = Legacy::new(seed);
    let noise = SimplexNoise::new_discard_offset(&mut rng);
    (rng, noise)
}

#[inline]
fn end_biome_from_erosion(height_value: f64) -> u16 {
    if height_value > 0.25 {
        1 // minecraft:end_highlands
    } else if height_value >= -0.0625 {
        2 // minecraft:end_midlands
    } else if height_value < -0.21875 {
        3 // minecraft:small_end_islands
    } else {
        4 // minecraft:end_barrens
    }
}

fn parse_f32(s: &str) -> f32 {
    s.parse::<f32>().expect("bundled float")
}

struct BiomeMeta {
    temperature: f32,
    modifier: TemperatureModifier,
    precipitation: bool,
    carvers: Vec<String>,
}

fn all_vanilla_biomes_meta() -> &'static std::collections::HashMap<String, BiomeMeta> {
    static MAP: std::sync::OnceLock<std::collections::HashMap<String, BiomeMeta>> = std::sync::OnceLock::new();
    MAP.get_or_init(|| {
        let mut m = std::collections::HashMap::new();
        for line in ALL_BIOMES_BUNDLE.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
            let mut parts = line.split(' ');
            let Some(name) = parts.next() else { continue };
            let temp = parts.next().map(parse_f32).unwrap_or(0.5);
            let modifier = match parts.next().unwrap_or("none") {
                "frozen" => TemperatureModifier::Frozen,
                _ => TemperatureModifier::None,
            };
            let precipitation = parts.next().unwrap_or("true") == "true";
            let carvers_raw = parts.next().unwrap_or("");
            let carvers = carvers_raw
                .split(',')
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .collect();
            m.insert(name.to_string(), BiomeMeta { temperature: temp, modifier, precipitation, carvers });
        }
        m
    })
}

fn lookup_biome_meta(name: &str, overlay: Option<&WorldgenOverlay>) -> BiomeMeta {
    let key = normalize_id(name);
    if let Some(v) = overlay.and_then(|o| o.biome.get(&key)) {
        let temperature = v.get("temperature").and_then(serde_json::Value::as_f64).unwrap_or(0.5) as f32;
        let modifier = match v.get("temperature_modifier").and_then(serde_json::Value::as_str) {
            Some("frozen") => TemperatureModifier::Frozen,
            _ => TemperatureModifier::None,
        };
        let precipitation = v.get("has_precipitation").and_then(serde_json::Value::as_bool).unwrap_or(true);
        let carvers = match v.get("carvers") {
            Some(serde_json::Value::Array(arr)) => arr
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(|s| s.strip_prefix("minecraft:").unwrap_or(s).to_string())
                .collect(),
            Some(serde_json::Value::String(s)) => vec![s.strip_prefix("minecraft:").unwrap_or(s).to_string()],
            _ => Vec::new(),
        };
        return BiomeMeta { temperature, modifier, precipitation, carvers };
    }
    if let Some(m) = all_vanilla_biomes_meta().get(&key) {
        return BiomeMeta {
            temperature: m.temperature,
            modifier: m.modifier,
            precipitation: m.precipitation,
            carvers: m.carvers.clone(),
        };
    }
    BiomeMeta {
        temperature: 0.5,
        modifier: TemperatureModifier::None,
        precipitation: true,
        carvers: Vec::new(),
    }
}

impl Biomes {
    fn from_bundle(seed: i64, bundle_text: &str, overlay: Option<&WorldgenOverlay>) -> Self {
        let mut names = Vec::new();
        let mut points: Vec<(Space, u16)> = Vec::new();
        for line in bundle_text.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            match f.first() {
                Some(&"B") => {
                    names.push(f[1].to_string());
                }
                Some(&"P") => {
                    let idx: u16 = f[1].parse().expect("biome index");
                    let mut space: Space = [(0, 0); 7];
                    for d in 0..6 {
                        let lo = parse_f32(f[2 + d * 2]);
                        let hi = parse_f32(f[3 + d * 2]);
                        // Climate.Parameter.span(min, max): quantizeCoord(min), quantizeCoord(max).
                        space[d] = (quantize(lo), quantize(hi));
                    }
                    let offset = quantize(parse_f32(f[14]));
                    space[6] = (offset, offset);
                    points.push((space, idx));
                }
                _ => {}
            }
        }
        Self::assemble(seed, names, points, BiomeSourceKind::MultiNoise, overlay)
    }

    fn assemble(
        seed: i64,
        names: Vec<String>,
        points: Vec<(Space, u16)>,
        source_kind: BiomeSourceKind,
        overlay: Option<&WorldgenOverlay>,
    ) -> Self {
        let mut base_temperature = Vec::with_capacity(names.len());
        let mut precipitation = Vec::with_capacity(names.len());
        let mut modifier = Vec::with_capacity(names.len());
        let mut carver_lists = Vec::with_capacity(names.len());
        for name in &names {
            let m = lookup_biome_meta(name, overlay);
            base_temperature.push(m.temperature);
            precipitation.push(m.precipitation);
            modifier.push(m.modifier);
            carver_lists.push(m.carvers);
        }
        let dummy_points = if points.is_empty() {
            vec![([(0, 0); 7], 0u16)]
        } else {
            points.clone()
        };
        let list = ParameterList::new(&dummy_points);

        let zoom_seed = obfuscate_seed(seed);
        let (_, temp_noise) = simplex_discard(1234);
        let mut rng = Legacy::new(3456);
        let mut frozen = Vec::new();
        for (freq, amp) in [(1.0f64, 0.14285715f32), (0.5, 0.2857143), (0.25, 0.5714286)] {
            let noise = SimplexNoise::new_discard_offset(&mut rng);
            frozen.push((Simplex2(noise), freq, amp));
        }
        let (_, info_noise) = simplex_discard(2345);

        let freeze_dy_threshold: Vec<i32> = base_temperature
            .iter()
            .zip(modifier.iter())
            .map(|(&base, &m)| {
                if m == TemperatureModifier::Frozen || base < 0.15f32 {
                    i32::MIN
                } else {
                    let dy = ((base as f64 - 0.15) * 800.0 - 12.0).floor();
                    if dy <= 0.0 {
                        0
                    } else if dy >= 1_000_000.0 {
                        1_000_000
                    } else {
                        dy as i32
                    }
                }
            })
            .collect();

        Biomes {
            names,
            base_temperature,
            precipitation,
            modifier,
            carver_lists,
            freeze_dy_threshold,
            list,
            points,
            source_kind,
            zoom_seed,
            temp_noise: Simplex2(temp_noise),
            frozen,
            info_noise: Simplex2(info_noise),
        }
    }

    pub fn overworld(seed: i64) -> Self {
        Self::from_bundle(seed, BUNDLE, None)
    }

    pub fn nether(seed: i64) -> Self {
        Self::from_bundle(seed, NETHER_BUNDLE, None)
    }

    pub fn the_end(seed: i64) -> Self {
        Self::the_end_with_overlay(seed, None)
    }

    pub fn the_end_with_overlay(seed: i64, overlay: Option<&WorldgenOverlay>) -> Self {
        let names = vec![
            "minecraft:the_end".to_string(),
            "minecraft:end_highlands".to_string(),
            "minecraft:end_midlands".to_string(),
            "minecraft:small_end_islands".to_string(),
            "minecraft:end_barrens".to_string(),
        ];
        Self::assemble(seed, names, Vec::new(), BiomeSourceKind::TheEnd, overlay)
    }

    pub fn fixed(seed: i64, biome_name: &str, overlay: Option<&WorldgenOverlay>) -> Self {
        let key = normalize_id(biome_name);
        Self::assemble(seed, vec![key], Vec::new(), BiomeSourceKind::Fixed(0), overlay)
    }

    pub fn from_spec(seed: i64, spec: &BiomeSourceSpec, overlay: Option<&WorldgenOverlay>) -> Result<Self, String> {
        match spec {
            BiomeSourceSpec::Overworld => Ok(Self::from_bundle(seed, BUNDLE, overlay)),
            BiomeSourceSpec::Nether => Ok(Self::from_bundle(seed, NETHER_BUNDLE, overlay)),
            BiomeSourceSpec::TheEnd => Ok(Self::the_end_with_overlay(seed, overlay)),
            BiomeSourceSpec::Fixed(b) => Ok(Self::fixed(seed, b, overlay)),
            BiomeSourceSpec::Checkerboard { biomes, scale } => {
                let mut names = Vec::new();
                let mut indices = Vec::with_capacity(biomes.len());
                for b in biomes {
                    let key = normalize_id(b);
                    let idx = match names.iter().position(|n| n == &key) {
                        Some(i) => i as u16,
                        None => {
                            let i = names.len() as u16;
                            names.push(key);
                            i
                        }
                    };
                    indices.push(idx);
                }
                let cb = CheckerboardColumnBiomeSource::new(indices, *scale)?;
                Ok(Self::assemble(seed, names, Vec::new(), BiomeSourceKind::Checkerboard(cb), overlay))
            }
            BiomeSourceSpec::MultiNoise(entries) => {
                let mut names = Vec::new();
                let mut points = Vec::with_capacity(entries.len());
                for e in entries {
                    let key = normalize_id(&e.biome);
                    let idx = match names.iter().position(|n| n == &key) {
                        Some(i) => i as u16,
                        None => {
                            let i = names.len() as u16;
                            names.push(key);
                            i
                        }
                    };
                    points.push((e.space, idx));
                }
                Ok(Self::assemble(seed, names, points, BiomeSourceKind::MultiNoise, overlay))
            }
        }
    }

    /// `Climate.target(...)`: the quantized target of the six router samples.
    pub fn target(temperature: f32, humidity: f32, continentalness: f32, erosion: f32, depth: f32, weirdness: f32) -> Target {
        [
            quantize(temperature),
            quantize(humidity),
            quantize(continentalness),
            quantize(erosion),
            quantize(depth),
            quantize(weirdness),
            0,
        ]
    }

    /// `Climate.RTree` lookup of a quantized target: biome index.
    pub fn noise_biome(&self, target: &Target) -> u16 {
        self.list.find(target)
    }

    /// Samples a non-MultiNoise `BiomeSource` (`Fixed`, `Checkerboard`, `TheEnd`) for a single quart.
    /// Returns `None` for `MultiNoise` so the caller evaluates all 6 climate channels.
    #[inline]
    pub(crate) fn sample_non_multi_noise_point(
        &self,
        qx: i32,
        qy: i32,
        qz: i32,
        sample_erosion: impl FnOnce(i32, i32, i32) -> f32,
    ) -> Option<u16> {
        match &self.source_kind {
            BiomeSourceKind::Fixed(b) => Some(*b),
            BiomeSourceKind::Checkerboard(cb) => Some(cb.get_noise_biome(qx, qy, qz)),
            BiomeSourceKind::TheEnd => {
                let cx = qx >> 2;
                let cz = qz >> 2;
                if (cx as i64) * (cx as i64) + (cz as i64) * (cz as i64) <= 4096 {
                    Some(0)
                } else {
                    let h = sample_erosion((cx * 2 + 1) * 8, qy << 2, (cz * 2 + 1) * 8) as f64;
                    Some(end_biome_from_erosion(h))
                }
            }
            BiomeSourceKind::MultiNoise => None,
        }
    }

    #[inline]
    pub(crate) fn fixed_biome(&self) -> Option<u16> {
        match self.source_kind {
            BiomeSourceKind::Fixed(b) => Some(b),
            _ => None,
        }
    }

    /// Samples a non-MultiNoise `BiomeSource` for an entire `4 x qy_count x 4` chunk quart grid.
    /// Returns `None` for `MultiNoise`, `Some(Ok(uniform_biome))` when uniform, or `Some(Err(grid))` when varying.
    pub(crate) fn sample_non_multi_noise_chunk(
        &self,
        gx: i32,
        gz: i32,
        min_y: i32,
        qy_count: i32,
        erosion_y_free: bool,
        mut sample_erosion: impl FnMut(i32, i32, i32, &mut [f32]),
    ) -> Option<Result<u16, Vec<u16>>> {
        let qy_usize = qy_count as usize;
        let size = 16 * qy_usize;
        match &self.source_kind {
            BiomeSourceKind::Fixed(b) => Some(Ok(*b)),
            BiomeSourceKind::TheEnd => {
                let cxl = gx as i64;
                let czl = gz as i64;
                if cxl * cxl + czl * czl <= 4096 {
                    return Some(Ok(0));
                }
                let wx = (gx * 2 + 1) * 8;
                let wz = (gz * 2 + 1) * 8;
                if erosion_y_free {
                    let mut single = [0f32; 1];
                    sample_erosion(wx, min_y, wz, &mut single);
                    return Some(Ok(end_biome_from_erosion(single[0] as f64)));
                }
                let mut col = vec![0f32; qy_usize];
                sample_erosion(wx, min_y, wz, &mut col);
                let mut out = vec![0u16; size];
                for lz in 0..4 {
                    for lx in 0..4 {
                        let base = (lx + lz * 4) * qy_usize;
                        for ly in 0..qy_usize {
                            out[base + ly] = end_biome_from_erosion(col[ly] as f64);
                        }
                    }
                }
                Some(Err(out))
            }
            BiomeSourceKind::Checkerboard(cb) => {
                let mut out = vec![0u16; size];
                for lz in 0..4 {
                    let qz = gz * 4 + lz;
                    for lx in 0..4 {
                        let qx = gx * 4 + lx;
                        let b = cb.get_noise_biome(qx, 0, qz);
                        let base = (lx + lz * 4) as usize * qy_usize;
                        out[base..base + qy_usize].fill(b);
                    }
                }
                Some(Err(out))
            }
            BiomeSourceKind::MultiNoise => None,
        }
    }

    /// Samples a non-MultiNoise `BiomeSource` over a 2D `sx x sz` quart grid at `qy`.
    pub(crate) fn sample_non_multi_noise_2d_grid(
        &self,
        qx0: i32,
        qy: i32,
        qz0: i32,
        sx: i32,
        sz: i32,
        mut sample_erosion: impl FnMut(i32, i32, i32) -> f32,
    ) -> Option<Vec<u16>> {
        let n = (sx * sz) as usize;
        match &self.source_kind {
            BiomeSourceKind::Fixed(b) => Some(vec![*b; n]),
            BiomeSourceKind::Checkerboard(cb) => {
                let mut out = vec![0u16; n];
                for z in 0..sz {
                    for x in 0..sx {
                        out[(x + z * sx) as usize] = cb.get_noise_biome(qx0 + x, qy, qz0 + z);
                    }
                }
                Some(out)
            }
            BiomeSourceKind::TheEnd => {
                let mut out = vec![0u16; n];
                let by = qy << 2;
                for z in 0..sz {
                    let cz = (qz0 + z) >> 2;
                    for x in 0..sx {
                        let cx = (qx0 + x) >> 2;
                        let b = if (cx as i64) * (cx as i64) + (cz as i64) * (cz as i64) <= 4096 {
                            0
                        } else {
                            let h = sample_erosion((cx * 2 + 1) * 8, by, (cz * 2 + 1) * 8) as f64;
                            end_biome_from_erosion(h)
                        };
                        out[(x + z * sx) as usize] = b;
                    }
                }
                Some(out)
            }
            BiomeSourceKind::MultiNoise => None,
        }
    }

    fn frozen_noise(&self, x: f64, z: f64) -> f32 {
        let mut value = 0.0f32;
        for (noise, freq, amp) in &self.frozen {
            value += *amp * noise.get(x * freq, z * freq);
        }
        value
    }

    /// `Biome.TemperatureModifier.FROZEN.modifyTemperature`.
    fn modify(&self, modifier: TemperatureModifier, x: i32, z: i32, base: f32) -> f32 {
        match modifier {
            TemperatureModifier::None => base,
            TemperatureModifier::Frozen => {
                let large = (self.frozen_noise(x as f64 * 0.05, z as f64 * 0.05) * 7.0f32) as f64;
                let edge = self.info_noise.get(x as f64 * 0.2, z as f64 * 0.2) as f64;
                let ice_patches = large + edge;
                if ice_patches < 0.3 {
                    let small = self.info_noise.get(x as f64 * 0.09, z as f64 * 0.09) as f64;
                    if small < 0.8 {
                        return 0.2;
                    }
                }
                base
            }
        }
    }

    /// `Biome.getTemperature(pos, seaLevel)` for biome index `biome`.
    pub fn temperature(&self, biome: u16, x: i32, y: i32, z: i32, sea_level: i32) -> f32 {
        let i = biome as usize;
        let adjusted = self.modify(self.modifier[i], x, z, self.base_temperature[i]);
        let snow_level = sea_level + 17;
        if y > snow_level {
            let v = self
                .temp_noise
                .get((x as f32 / 8.0f32) as f64, (z as f32 / 8.0f32) as f64)
                * 8.0f32;
            adjusted - (v + y as f32 - snow_level as f32) * 0.05f32 / 40.0f32
        } else {
            adjusted
        }
    }

    /// True if `biome` can reach `temperature < 0.15` at or below `y` for any `(x, z)`.
    #[inline]
    pub fn can_freeze_below(&self, biome: u16, y: i32, sea_level: i32) -> bool {
        let th = self.freeze_dy_threshold[biome as usize];
        th == i32::MIN || y > sea_level + 17 + th
    }

    /// True if `biome` can reach `temperature < 0.15` anywhere up to `max_y`.
    #[inline]
    pub fn can_freeze_in_world(&self, biome: u16, max_y: i32, sea_level: i32) -> bool {
        let th = self.freeze_dy_threshold[biome as usize];
        th == i32::MIN || max_y > sea_level + 17 + th
    }

    /// `(temperature(y - 1), temperature(y))`, sharing the modifier and simplex sample.
    #[inline]
    pub fn temperature_pair(&self, biome: u16, x: i32, y: i32, z: i32, sea_level: i32) -> (f32, f32) {
        let i = biome as usize;
        let adjusted = self.modify(self.modifier[i], x, z, self.base_temperature[i]);
        let snow_level = sea_level + 17;
        if y <= snow_level {
            return (adjusted, adjusted);
        }
        let v = self
            .temp_noise
            .get((x as f32 / 8.0f32) as f64, (z as f32 / 8.0f32) as f64)
            * 8.0f32;
        let t_cur = adjusted - (v + y as f32 - snow_level as f32) * 0.05f32 / 40.0f32;
        let t_below = if y - 1 > snow_level {
            adjusted - (v + (y - 1) as f32 - snow_level as f32) * 0.05f32 / 40.0f32
        } else {
            adjusted
        };
        (t_below, t_cur)
    }

    /// `Biome.warmEnoughToRain`.
    pub fn warm_enough_to_rain(&self, biome: u16, x: i32, y: i32, z: i32, sea_level: i32) -> bool {
        self.temperature(biome, x, y, z, sea_level) >= 0.15f32
    }

    /// `Biome.shouldMeltFrozenOceanIcebergSlightly`.
    pub fn melts_iceberg(&self, biome: u16, x: i32, y: i32, z: i32, sea_level: i32) -> bool {
        self.temperature(biome, x, y, z, sea_level) > 0.1f32
    }

    /// `BiomeManager.getBiome(x, y, z)`: picks the nearest of the 8 surrounding quart corners after
    /// the zoom fiddle. `lookup(qx, qy, qz)` is the stored (region) biome of a quart cell.
    pub fn fiddled<F: Fn(i32, i32, i32) -> u16>(&self, x: i32, y: i32, z: i32, lookup: F) -> u16 {
        let (qx, qy, qz) = self.fiddled_quart(x, y, z);
        lookup(qx, qy, qz)
    }

    pub fn fiddled_quart(&self, x: i32, y: i32, z: i32) -> (i32, i32, i32) {
        let abs_x = x - 2;
        let abs_y = y - 2;
        let abs_z = z - 2;
        let parent_x = abs_x >> 2;
        let parent_y = abs_y >> 2;
        let parent_z = abs_z >> 2;
        let fract_x = (abs_x & 3) as f64 / 4.0;
        let fract_y = (abs_y & 3) as f64 / 4.0;
        let fract_z = (abs_z & 3) as f64 / 4.0;
        let mut min_i = 0usize;
        let mut min_distance = f64::INFINITY;
        for i in 0..8usize {
            let x_even = (i & 4) == 0;
            let y_even = (i & 2) == 0;
            let z_even = (i & 1) == 0;
            let corner_x = if x_even { parent_x } else { parent_x + 1 };
            let corner_y = if y_even { parent_y } else { parent_y + 1 };
            let corner_z = if z_even { parent_z } else { parent_z + 1 };
            let dx = if x_even { fract_x } else { fract_x - 1.0 };
            let dy = if y_even { fract_y } else { fract_y - 1.0 };
            let dz = if z_even { fract_z } else { fract_z - 1.0 };
            let next = self.fiddled_distance(corner_x, corner_y, corner_z, dx, dy, dz);
            if min_distance > next {
                min_i = i;
                min_distance = next;
            }
        }
        let bx = if (min_i & 4) == 0 { parent_x } else { parent_x + 1 };
        let by = if (min_i & 2) == 0 { parent_y } else { parent_y + 1 };
        let bz = if (min_i & 1) == 0 { parent_z } else { parent_z + 1 };
        (bx, by, bz)
    }

    fn fiddled_distance(&self, xr: i32, yr: i32, zr: i32, dx: f64, dy: f64, dz: f64) -> f64 {
        let seed = self.zoom_seed;
        let mut r = seed;
        r = lcg(r, xr as i64);
        r = lcg(r, yr as i64);
        r = lcg(r, zr as i64);
        r = lcg(r, xr as i64);
        r = lcg(r, yr as i64);
        r = lcg(r, zr as i64);
        let fiddle_x = fiddle(r);
        r = lcg(r, seed);
        let fiddle_y = fiddle(r);
        r = lcg(r, seed);
        let fiddle_z = fiddle(r);
        square(dz + fiddle_z) + square(dy + fiddle_y) + square(dx + fiddle_x)
    }
}

fn square(v: f64) -> f64 {
    v * v
}

/// `LinearCongruentialGenerator.next(rval, c)`.
fn lcg(rval: i64, c: i64) -> i64 {
    let r = rval.wrapping_mul(
        rval.wrapping_mul(6364136223846793005i64)
            .wrapping_add(1442695040888963407i64),
    );
    r.wrapping_add(c)
}

fn fiddle(rval: i64) -> f64 {
    ((((rval >> 24) & 1023) - 512) as f64) * (0.9 / 1024.0)
}

/// `BiomeManager.obfuscateSeed`: `Hashing.sha256().hashLong(seed).asLong()`. `hashLong` writes the
/// little-endian bytes; `asLong` reads the first eight digest bytes little-endian.
pub fn obfuscate_seed(seed: i64) -> i64 {
    let digest = sha256::digest(&seed.to_le_bytes());
    i64::from_le_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ])
}

/// `FixedBiomeSource` (`net.minecraft.world.level.biome.FixedBiomeSource`): returns a single
/// biome at every quart coordinate (used by `single_biome_surface` and `flat` presets).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedBiomeSource {
    biome: u16,
}

impl FixedBiomeSource {
    pub const fn new(biome: u16) -> Self {
        Self { biome }
    }

    #[inline]
    pub const fn biome(&self) -> u16 {
        self.biome
    }

    /// `FixedBiomeSource.getNoiseBiome(quartX, quartY, quartZ)`.
    #[inline]
    pub const fn get_noise_biome(&self, _quart_x: i32, _quart_y: i32, _quart_z: i32) -> u16 {
        self.biome
    }

    /// `FixedBiomeSource.collectPossibleBiomes`.
    #[inline]
    pub fn possible_biomes(&self) -> &[u16] {
        std::slice::from_ref(&self.biome)
    }

    /// `FixedBiomeSource.findBiomeHorizontal`.
    pub fn find_biome_horizontal<F, R>(
        &self,
        origin_x: i32,
        origin_y: i32,
        origin_z: i32,
        radius: i32,
        allowed: F,
        rng: &mut R,
        find_closest: bool,
    ) -> Option<((i32, i32, i32), u16)>
    where
        F: Fn(u16) -> bool,
        R: Rng,
    {
        if !allowed(self.biome) {
            return None;
        }
        if find_closest {
            Some(((origin_x, origin_y, origin_z), self.biome))
        } else {
            let span = radius * 2 + 1;
            let x = origin_x - radius + rng.next_int_bound(span);
            let z = origin_z - radius + rng.next_int_bound(span);
            Some(((x, origin_y, z), self.biome))
        }
    }

    /// `FixedBiomeSource.findClosestBiome3d`.
    pub fn find_closest_biome_3d<F>(
        &self,
        origin: (i32, i32, i32),
        min_y: i32,
        max_y: i32,
        allowed: F,
    ) -> Option<((i32, i32, i32), u16)>
    where
        F: Fn(u16) -> bool,
    {
        if allowed(self.biome) {
            Some(((origin.0, origin.1.clamp(min_y + 1, max_y + 1), origin.2), self.biome))
        } else {
            None
        }
    }
}

/// `CheckerboardColumnBiomeSource` (`net.minecraft.world.level.biome.CheckerboardColumnBiomeSource`):
/// tiles columns in a 2D checkerboard pattern indexed by `floorMod((quartX >> (scale + 2)) + (quartZ >> (scale + 2)), biomes.len())`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckerboardColumnBiomeSource {
    biomes: Vec<u16>,
    size: i32,
    bit_shift: u32,
}

impl CheckerboardColumnBiomeSource {
    /// Constructs a checkerboard biome source (`scale` in `0..=62`, matching vanilla `Codec.intRange(0, 62)`).
    pub fn new(biomes: Vec<u16>, scale: i32) -> Result<Self, String> {
        if biomes.is_empty() {
            return Err("checkerboard biome source requires at least one biome".into());
        }
        if !(0..=62).contains(&scale) {
            return Err(format!("checkerboard scale {scale} outside 0..=62"));
        }
        Ok(Self {
            biomes,
            size: scale,
            bit_shift: (scale + 2) as u32,
        })
    }

    #[inline]
    pub fn scale(&self) -> i32 {
        self.size
    }

    /// `CheckerboardColumnBiomeSource.collectPossibleBiomes`.
    #[inline]
    pub fn possible_biomes(&self) -> &[u16] {
        &self.biomes
    }

    /// `CheckerboardColumnBiomeSource.getNoiseBiome(quartX, quartY, quartZ)`.
    #[inline]
    pub fn get_noise_biome(&self, quart_x: i32, _quart_y: i32, quart_z: i32) -> u16 {
        // Java `int >> bitShift` masks the shift count by 31, matching `wrapping_shr`.
        let cell = quart_x.wrapping_shr(self.bit_shift).wrapping_add(quart_z.wrapping_shr(self.bit_shift));
        let idx = cell.rem_euclid(self.biomes.len() as i32) as usize;
        self.biomes[idx]
    }
}

/// Configured non-climate biome sources parsed from world preset / dimension JSON.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SimpleBiomeSource {
    Fixed(FixedBiomeSource),
    Checkerboard(CheckerboardColumnBiomeSource),
}

impl SimpleBiomeSource {
    /// Parses `"minecraft:fixed"` or `"minecraft:checkerboard"` JSON biome source definitions.
    pub fn parse(v: &serde_json::Value, mut resolve: impl FnMut(&str) -> Option<u16>) -> Result<Self, String> {
        let ty = v["type"].as_str().ok_or("biome source missing type")?;
        match ty {
            "minecraft:fixed" => {
                let name = v["biome"].as_str().ok_or("fixed biome source missing biome")?;
                let id = resolve(name).ok_or_else(|| format!("unknown biome {name}"))?;
                Ok(SimpleBiomeSource::Fixed(FixedBiomeSource::new(id)))
            }
            "minecraft:checkerboard" => {
                let scale = v.get("scale").and_then(|s| s.as_i64()).unwrap_or(2) as i32;
                let mut biomes = Vec::new();
                match &v["biomes"] {
                    serde_json::Value::String(s) => {
                        let id = resolve(s).ok_or_else(|| format!("unknown biome {s}"))?;
                        biomes.push(id);
                    }
                    serde_json::Value::Array(arr) => {
                        for item in arr {
                            let name = item.as_str().ok_or("checkerboard biome entry must be string")?;
                            let id = resolve(name).ok_or_else(|| format!("unknown biome {name}"))?;
                            biomes.push(id);
                        }
                    }
                    other => return Err(format!("invalid checkerboard biomes: {other}")),
                }
                Ok(SimpleBiomeSource::Checkerboard(CheckerboardColumnBiomeSource::new(biomes, scale)?))
            }
            other => Err(format!("unsupported simple biome source {other}")),
        }
    }

    #[inline]
    pub fn get_noise_biome(&self, quart_x: i32, quart_y: i32, quart_z: i32) -> u16 {
        match self {
            SimpleBiomeSource::Fixed(f) => f.get_noise_biome(quart_x, quart_y, quart_z),
            SimpleBiomeSource::Checkerboard(c) => c.get_noise_biome(quart_x, quart_y, quart_z),
        }
    }

    #[inline]
    pub fn possible_biomes(&self) -> &[u16] {
        match self {
            SimpleBiomeSource::Fixed(f) => f.possible_biomes(),
            SimpleBiomeSource::Checkerboard(c) => c.possible_biomes(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::obfuscate_seed;

    #[test]
    fn zoom_seed_matches_guava() {
        // Value computed with node:crypto (sha256 over the little-endian long, first 8 bytes LE).
        assert_eq!(obfuscate_seed(1592598566), -4372399098431425435);
    }

    #[test]
    fn fixed_and_checkerboard_biome_sources() {
        use super::{CheckerboardColumnBiomeSource, FixedBiomeSource, SimpleBiomeSource};
        use crate::random::Legacy;

        let fixed = FixedBiomeSource::new(7);
        assert_eq!(fixed.get_noise_biome(0, 0, 0), 7);
        assert_eq!(fixed.get_noise_biome(-100, 64, 250), 7);
        assert_eq!(fixed.possible_biomes(), &[7]);
        let mut rng = Legacy::new(1);
        assert_eq!(fixed.find_biome_horizontal(10, 64, 20, 32, |b| b == 7, &mut rng, true), Some(((10, 64, 20), 7)));
        assert_eq!(fixed.find_biome_horizontal(10, 64, 20, 32, |b| b == 8, &mut rng, true), None);
        assert_eq!(fixed.find_closest_biome_3d((5, -100, 5), -64, 319, |b| b == 7), Some(((5, -63, 5), 7)));

        // scale = 0 -> bit_shift = 2 (each cell is 4 quarts = 16 blocks = 1 chunk).
        let cb = CheckerboardColumnBiomeSource::new(vec![10, 20, 30], 0).unwrap();
        assert_eq!(cb.get_noise_biome(0, 0, 0), 10);
        assert_eq!(cb.get_noise_biome(4, 0, 0), 20);
        assert_eq!(cb.get_noise_biome(4, 0, 4), 30);
        // Negative floorMod: (-1 >> 2) + (0 >> 2) = -1 -> floorMod(-1, 3) = 2 -> 30.
        assert_eq!(cb.get_noise_biome(-1, 0, 0), 30);

        let parsed = SimpleBiomeSource::parse(
            &serde_json::json!({"type": "minecraft:checkerboard", "biomes": ["minecraft:plains", "minecraft:desert"], "scale": 1}),
            |n| match n {
                "minecraft:plains" => Some(1),
                "minecraft:desert" => Some(2),
                _ => None,
            },
        ).unwrap();
        assert_eq!(parsed.get_noise_biome(0, 0, 0), 1);
        assert_eq!(parsed.get_noise_biome(8, 0, 0), 2);
    }
}
