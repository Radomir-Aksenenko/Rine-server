//! Overworld biomes: the parameter list (from the datagen report), per-biome temperature, the
//! `BiomeManager` zoom (fiddled) lookup, and `Biome.getTemperature` with its noises.

use crate::noise::SimplexNoise;
use crate::overworld::climate::{quantize, ParameterList, Space, Target};
use crate::overworld::sha256;
use crate::random::{Legacy, Rng};

const BUNDLE: &str = include_str!("../../assets/worldgen/overworld_biomes.txt");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemperatureModifier {
    None,
    Frozen,
}

pub struct Biomes {
    pub names: Vec<String>,
    pub base_temperature: Vec<f32>,
    pub(crate) precipitation: Vec<bool>,
    pub modifier: Vec<TemperatureModifier>,
    /// Max `(y - snow_level)` where `temperature >= 0.15` for all `(x, z)`, or `i32::MIN` if cold/frozen.
    freeze_dy_threshold: Vec<i32>,
    pub list: ParameterList,
    /// Quantized parameter points in list order, with biome index (for tests).
    pub points: Vec<(Space, u16)>,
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

fn parse_f32(s: &str) -> f32 {
    s.parse::<f32>().expect("bundled float")
}

impl Biomes {
    pub fn overworld(seed: i64) -> Self {
        let mut names = Vec::new();
        let mut base_temperature = Vec::new();
        let mut precipitation = Vec::new();
        let mut modifier = Vec::new();
        let mut points: Vec<(Space, u16)> = Vec::new();
        for line in BUNDLE.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            match f.first() {
                Some(&"B") => {
                    names.push(f[1].to_string());
                    base_temperature.push(parse_f32(f[2]));
                    precipitation.push(!matches!(f[1],
                        "minecraft:desert" | "minecraft:badlands" | "minecraft:eroded_badlands"
                        | "minecraft:wooded_badlands" | "minecraft:savanna" | "minecraft:savanna_plateau"
                        | "minecraft:windswept_savanna"));
                    modifier.push(match f[3] {
                        "none" => TemperatureModifier::None,
                        "frozen" => TemperatureModifier::Frozen,
                        other => panic!("unknown temperature modifier {other}"),
                    });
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
        let list = ParameterList::new(&points);
        let points_copy = points.clone();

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
            freeze_dy_threshold,
            list,
            points: points_copy,
            zoom_seed,
            temp_noise: Simplex2(temp_noise),
            frozen,
            info_noise: Simplex2(info_noise),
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
