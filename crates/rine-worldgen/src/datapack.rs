//! Datapack worldgen overlay and dimension/generator specifications (`WorldgenOverlay`,
//! `BiomeSourceSpec`, `NoiseWorldSpec`, `FlatWorldSpec`, `GeneratorSpec`).
//!
//! Loads custom `data/<ns>/{dimension,dimension_type,worldgen/*,tags/block}` JSON files from
//! folder and `.zip` datapacks so custom dimensions, custom noise settings, custom density
//! functions, custom material rules, custom biomes, and custom features execute through the
//! exact same bit-exact Vanilla 26.3 engine as Overworld, Nether, and The End.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::Path;

use serde_json::Value;

/// Quantized multi-noise parameter point paired with a biome id (7 intervals matching `Climate.RTree`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MultiNoisePoint {
    pub biome: String,
    pub space: [(i64, i64); 7],
}

#[inline]
fn quantize_param(v: f32) -> i64 {
    (v * 10_000.0) as i64
}

/// Vanilla 26.3 `BiomeSource` specification.
#[derive(Clone, Debug, PartialEq)]
pub enum BiomeSourceSpec {
    /// `minecraft:multi_noise` with `"preset": "minecraft:overworld"`.
    Overworld,
    /// `minecraft:multi_noise` with `"preset": "minecraft:nether"`.
    Nether,
    /// `minecraft:multi_noise` with explicit `biomes` parameter list (or custom preset).
    MultiNoise(Vec<MultiNoisePoint>),
    /// `minecraft:the_end` (`TheEndBiomeSource`).
    TheEnd,
    /// `minecraft:fixed` (`FixedBiomeSource`).
    Fixed(String),
    /// `minecraft:checkerboard` (`CheckerboardColumnBiomeSource`).
    Checkerboard { biomes: Vec<String>, scale: i32 },
}

/// Vanilla 26.3 `NoiseBasedChunkGenerator` specification + dimension vertical bounds.
#[derive(Clone, Debug)]
pub struct NoiseWorldSpec {
    /// Chunk / DimensionType minimum Y (`-64` for Overworld, `0` for Nether/End, or custom).
    pub chunk_min_y: i32,
    /// Chunk / DimensionType height (`384` for Overworld, `256` for Nether/End, or custom).
    pub chunk_height: i32,
    /// Noise settings reference (`"minecraft:overworld"`, `"minecraft:nether"`, `"minecraft:end"`,
    /// `"custom:my_settings"`) or inline JSON object.
    pub settings: Value,
    /// Biome source specification.
    pub biome_source: BiomeSourceSpec,
}

/// Vanilla 26.3 `FlatLayerInfo` + `FlatLevelGeneratorSettings` specification for `Pipeline::for_flat`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlatWorldSpec {
    pub chunk_min_y: i32,
    pub chunk_height: i32,
    /// Expanded bottom-to-top block state strings (one per Y layer from `chunk_min_y`).
    pub layers: Vec<String>,
    pub biome: String,
    pub lakes: bool,
    pub features: bool,
    pub structure_overrides: Option<Vec<String>>,
}

/// Parsed Vanilla 26.3 `LevelStem.generator` specification.
#[derive(Clone, Debug)]
pub enum GeneratorSpec {
    Noise(NoiseWorldSpec),
    Flat(FlatWorldSpec),
    Debug { chunk_min_y: i32, chunk_height: i32 },
}

/// Optional datapack JSON overrides layered on top of bundled Vanilla 26.3 worldgen assets.
#[derive(Clone, Debug, Default)]
pub struct WorldgenOverlay {
    pub noise_settings: HashMap<String, Value>,
    pub density_function: HashMap<String, Value>,
    pub noise: HashMap<String, Value>,
    pub material_rule: HashMap<String, Value>,
    pub material_condition: HashMap<String, Value>,
    pub biome: HashMap<String, Value>,
    pub placed_feature: HashMap<String, Value>,
    pub feature: HashMap<String, Value>,
    pub block_state_provider: HashMap<String, Value>,
    pub multi_noise_parameter_list: HashMap<String, Value>,
    pub block_tags: HashMap<String, (bool, Vec<String>)>,
    pub dimension_type: HashMap<String, Value>,
    pub dimension: HashMap<String, Value>,
}

impl WorldgenOverlay {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.noise_settings.is_empty()
            && self.density_function.is_empty()
            && self.noise.is_empty()
            && self.material_rule.is_empty()
            && self.material_condition.is_empty()
            && self.biome.is_empty()
            && self.placed_feature.is_empty()
            && self.feature.is_empty()
            && self.block_state_provider.is_empty()
            && self.multi_noise_parameter_list.is_empty()
            && self.block_tags.is_empty()
            && self.dimension_type.is_empty()
            && self.dimension.is_empty()
    }

    /// Scans `<world_dir>/datapacks` (sorted alphabetically; folders and `.zip` archives).
    pub fn load_from_world(world_dir: &Path) -> Self {
        let mut out = Self::new();
        let dp_root = world_dir.join("datapacks");
        let Ok(entries) = std::fs::read_dir(&dp_root) else { return out };
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                out.load_pack_dir(&path);
            } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
                out.load_pack_zip(&path);
            }
        }
        out
    }

    pub fn load_pack_dir(&mut self, pack_root: &Path) {
        let data_dir = pack_root.join("data");
        let Ok(namespaces) = std::fs::read_dir(&data_dir) else { return };
        let mut ns_paths: Vec<_> = namespaces.flatten().map(|e| e.path()).collect();
        ns_paths.sort();
        for ns_path in ns_paths {
            if !ns_path.is_dir() {
                continue;
            }
            let Some(ns) = ns_path.file_name().and_then(|n| n.to_str()) else { continue };
            self.walk_ns_dir(ns, &ns_path, &ns_path);
        }
    }

    fn walk_ns_dir(&mut self, ns: &str, ns_root: &Path, dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            if p.is_dir() {
                self.walk_ns_dir(ns, ns_root, &p);
            } else if p.extension().and_then(|e| e.to_str()) == Some("json") {
                if let Ok(rel) = p.strip_prefix(ns_root) {
                    let rel_str = rel.to_string_lossy().replace('\\', "/");
                    if let Ok(text) = std::fs::read_to_string(&p) {
                        self.insert_data_json(ns, &rel_str, &text);
                    }
                }
            }
        }
    }

    pub fn load_pack_zip(&mut self, zip_path: &Path) {
        let Ok(bytes) = std::fs::read(zip_path) else { return };
        for (name, content) in read_zip_json_entries(&bytes) {
            let norm = name.replace('\\', "/");
            let Some(rest) = norm.strip_prefix("data/") else { continue };
            let Some((ns, rel)) = rest.split_once('/') else { continue };
            if rel.ends_with(".json") {
                if let Ok(text) = std::str::from_utf8(&content) {
                    self.insert_data_json(ns, rel, text);
                }
            }
        }
    }

    /// Inserts one `data/<ns>/<rel>` JSON entry (e.g. `worldgen/noise_settings/sky.json`).
    pub fn insert_data_json(&mut self, ns: &str, rel: &str, text: &str) {
        let Some(no_ext) = rel.strip_suffix(".json") else { return };
        let Ok(val) = serde_json::from_str::<Value>(text) else { return };
        let id = |sub: &str| format!("{ns}:{sub}");
        if let Some(sub) = no_ext.strip_prefix("worldgen/noise_settings/") {
            self.noise_settings.insert(id(sub), val);
        } else if let Some(sub) = no_ext.strip_prefix("worldgen/density_function/") {
            self.density_function.insert(id(sub), val);
        } else if let Some(sub) = no_ext.strip_prefix("worldgen/noise/") {
            self.noise.insert(id(sub), val);
        } else if let Some(sub) = no_ext.strip_prefix("worldgen/material_rule/") {
            self.material_rule.insert(id(sub), val);
        } else if let Some(sub) = no_ext.strip_prefix("worldgen/material_condition/") {
            self.material_condition.insert(id(sub), val);
        } else if let Some(sub) = no_ext.strip_prefix("worldgen/biome/") {
            self.biome.insert(id(sub), val);
        } else if let Some(sub) = no_ext.strip_prefix("worldgen/placed_feature/") {
            self.placed_feature.insert(id(sub), val);
        } else if let Some(sub) = no_ext
            .strip_prefix("worldgen/feature/")
            .or_else(|| no_ext.strip_prefix("worldgen/configured_feature/"))
        {
            self.feature.insert(id(sub), val);
        } else if let Some(sub) = no_ext.strip_prefix("worldgen/block_state_provider/") {
            self.block_state_provider.insert(id(sub), val);
        } else if let Some(sub) = no_ext.strip_prefix("worldgen/multi_noise_biome_source_parameter_list/") {
            self.multi_noise_parameter_list.insert(id(sub), val);
        } else if let Some(sub) = no_ext.strip_prefix("tags/block/") {
            let replace = val.get("replace").and_then(Value::as_bool).unwrap_or(false);
            let mut entries = Vec::new();
            if let Some(arr) = val.get("values").and_then(Value::as_array) {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        entries.push(s.to_string());
                    } else if let Some(s) = item.get("id").and_then(Value::as_str) {
                        entries.push(s.to_string());
                    }
                }
            }
            let key = id(sub);
            if replace {
                self.block_tags.insert(key, (true, entries));
            } else {
                let entry = self.block_tags.entry(key).or_insert_with(|| (false, Vec::new()));
                entry.1.extend(entries);
            }
        } else if let Some(sub) = no_ext.strip_prefix("dimension_type/") {
            self.dimension_type.insert(id(sub), val);
        } else if let Some(sub) = no_ext.strip_prefix("dimension/") {
            self.dimension.insert(id(sub), val);
        }
    }

    /// Resolves `(chunk_min_y, chunk_height)` for a `dimension_type` reference or inline object.
    pub fn dimension_bounds(&self, dim_type: &Value) -> (i32, i32) {
        let obj = match dim_type {
            Value::Object(_) => Some(dim_type),
            Value::String(k) => {
                let key = normalize_id(k);
                if let Some(v) = self.dimension_type.get(&key) {
                    Some(v)
                } else {
                    return match key.as_str() {
                        "minecraft:the_nether" | "minecraft:the_end" => (0, 256),
                        _ => (-64, 384),
                    };
                }
            }
            _ => None,
        };
        let Some(o) = obj else { return (-64, 384) };
        let min_y = o.get("min_y").and_then(Value::as_i64).unwrap_or(-64) as i32;
        let height = o.get("height").and_then(Value::as_i64).unwrap_or(384).clamp(16, 4064) as i32;
        (min_y, height)
    }

    /// Parses a full Vanilla 26.3 `dimension/*.json` (`LevelStem`) into a [`GeneratorSpec`].
    pub fn parse_level_stem(&self, stem: &Value) -> Result<GeneratorSpec, String> {
        let (chunk_min_y, chunk_height) = self.dimension_bounds(&stem["type"]);
        let gen = stem.get("generator").ok_or("dimension missing generator")?;
        parse_generator_spec(gen, chunk_min_y, chunk_height, Some(self))
    }

    /// Lists all custom dimension keys defined in this overlay.
    pub fn dimension_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.dimension.keys().cloned().collect();
        keys.sort();
        keys
    }
}

/// Normalizes `"overworld"` -> `"minecraft:overworld"`, keeping `"ns:path"` unchanged.
pub fn normalize_id(s: &str) -> String {
    if s.contains(':') {
        s.to_string()
    } else {
        format!("minecraft:{s}")
    }
}

/// Parses a Vanilla 26.3 `generator` JSON object into [`GeneratorSpec`].
pub fn parse_generator_spec(
    gen_or_stem: &Value,
    chunk_min_y: i32,
    chunk_height: i32,
    overlay: Option<&WorldgenOverlay>,
) -> Result<GeneratorSpec, String> {
    let gen = gen_or_stem.get("generator").unwrap_or(gen_or_stem);
    let ty = normalize_id(gen.get("type").and_then(Value::as_str).unwrap_or("minecraft:noise"));
    match ty.as_str() {
        "minecraft:debug" => Ok(GeneratorSpec::Debug { chunk_min_y, chunk_height }),
        "minecraft:flat" => {
            let s = gen.get("settings").ok_or("flat generator missing settings")?;
            let biome = normalize_id(s.get("biome").and_then(Value::as_str).unwrap_or("minecraft:plains"));
            let lakes = s.get("lakes").and_then(Value::as_bool).unwrap_or(false);
            let features = s.get("features").and_then(Value::as_bool).unwrap_or(false);
            let mut layers = Vec::new();
            if let Some(arr) = s.get("layers").and_then(Value::as_array) {
                for l in arr {
                    let h = l.get("height").and_then(Value::as_u64).unwrap_or(0) as usize;
                    let b = normalize_id(l.get("block").and_then(Value::as_str).unwrap_or("minecraft:air"));
                    let take = h.min((chunk_height as usize).saturating_sub(layers.len()));
                    layers.resize(layers.len() + take, b);
                }
            }
            let structure_overrides = s.get("structure_overrides").map(|v| match v {
                Value::String(one) => vec![normalize_id(one)],
                Value::Array(arr) => arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(normalize_id)
                    .collect(),
                _ => Vec::new(),
            });
            Ok(GeneratorSpec::Flat(FlatWorldSpec {
                chunk_min_y,
                chunk_height,
                layers,
                biome,
                lakes,
                features,
                structure_overrides,
            }))
        }
        "minecraft:noise" => {
            let settings = gen
                .get("settings")
                .cloned()
                .unwrap_or_else(|| Value::String("minecraft:overworld".into()));
            let bs_val = gen.get("biome_source").ok_or("noise generator missing biome_source")?;
            let biome_source = parse_biome_source(bs_val, overlay)?;
            Ok(GeneratorSpec::Noise(NoiseWorldSpec {
                chunk_min_y,
                chunk_height,
                settings,
                biome_source,
            }))
        }
        other => Err(format!("unsupported chunk generator type {other}")),
    }
}

/// Parses any Vanilla 26.3 `BiomeSource` JSON (`multi_noise`, `the_end`, `fixed`, `checkerboard`).
pub fn parse_biome_source(v: &Value, overlay: Option<&WorldgenOverlay>) -> Result<BiomeSourceSpec, String> {
    let ty = normalize_id(v.get("type").and_then(Value::as_str).ok_or("biome_source missing type")?);
    match ty.as_str() {
        "minecraft:the_end" => Ok(BiomeSourceSpec::TheEnd),
        "minecraft:fixed" => {
            let b = normalize_id(v.get("biome").and_then(Value::as_str).ok_or("fixed biome_source missing biome")?);
            Ok(BiomeSourceSpec::Fixed(b))
        }
        "minecraft:checkerboard" => {
            let scale = v.get("scale").and_then(Value::as_i64).unwrap_or(2).clamp(0, 62) as i32;
            let biomes = match &v["biomes"] {
                Value::String(s) => vec![normalize_id(s)],
                Value::Array(arr) => arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(normalize_id)
                    .collect(),
                other => return Err(format!("checkerboard biomes must be array or string, got {other}")),
            };
            if biomes.is_empty() {
                return Err("checkerboard biome_source has empty biomes list".into());
            }
            Ok(BiomeSourceSpec::Checkerboard { biomes, scale })
        }
        "minecraft:multi_noise" => {
            if let Some(preset) = v.get("preset").and_then(Value::as_str) {
                let p = normalize_id(preset);
                if let Some(ov) = overlay.and_then(|o| o.multi_noise_parameter_list.get(&p)) {
                    if let Some(inner) = ov.get("preset").and_then(Value::as_str) {
                        let inner = normalize_id(inner);
                        return match inner.as_str() {
                            "minecraft:overworld" => Ok(BiomeSourceSpec::Overworld),
                            "minecraft:nether" => Ok(BiomeSourceSpec::Nether),
                            _ => Err(format!("unknown multi_noise preset {inner}")),
                        };
                    }
                    if let Some(arr) = ov.get("biomes").and_then(Value::as_array) {
                        return parse_multi_noise_entries(arr);
                    }
                }
                return match p.as_str() {
                    "minecraft:overworld" => Ok(BiomeSourceSpec::Overworld),
                    "minecraft:nether" => Ok(BiomeSourceSpec::Nether),
                    _ => Err(format!("unknown multi_noise preset {p}")),
                };
            }
            let arr = v.get("biomes").and_then(Value::as_array).ok_or("multi_noise missing preset or biomes")?;
            parse_multi_noise_entries(arr)
        }
        other => Err(format!("unsupported biome_source type {other}")),
    }
}

fn parse_multi_noise_entries(arr: &[Value]) -> Result<BiomeSourceSpec, String> {
    let mut points = Vec::with_capacity(arr.len());
    for entry in arr {
        let biome = normalize_id(entry.get("biome").and_then(Value::as_str).ok_or("multi_noise entry missing biome")?);
        let p = entry.get("parameters").ok_or("multi_noise entry missing parameters")?;
        let span = |key: &str| -> Result<(i64, i64), String> {
            match p.get(key) {
                Some(Value::Number(n)) => {
                    let q = quantize_param(n.as_f64().ok_or(key)? as f32);
                    Ok((q, q))
                }
                Some(Value::Array(a)) if a.len() == 2 => {
                    let lo = quantize_param(a[0].as_f64().ok_or(key)? as f32);
                    let hi = quantize_param(a[1].as_f64().ok_or(key)? as f32);
                    Ok((lo, hi))
                }
                _ => Err(format!("invalid climate parameter {key}")),
            }
        };
        let off = quantize_param(p.get("offset").and_then(Value::as_f64).unwrap_or(0.0) as f32);
        let space = [
            span("temperature")?,
            span("humidity")?,
            span("continentalness")?,
            span("erosion")?,
            span("depth")?,
            span("weirdness")?,
            (off, off),
        ];
        points.push(MultiNoisePoint { biome, space });
    }
    if points.is_empty() {
        return Err("multi_noise biomes list is empty".into());
    }
    Ok(BiomeSourceSpec::MultiNoise(points))
}

/// Minimal zero-dependency ZIP central-directory reader for `.json` datapack files.
fn read_zip_json_entries(data: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let len = data.len();
    if len < 22 {
        return out;
    }
    let search_start = len.saturating_sub(65_557);
    let Some(eocd) = (search_start..=len - 22)
        .rev()
        .find(|&i| &data[i..i + 4] == b"PK\x05\x06")
    else {
        return out;
    };
    let cd_size = u32::from_le_bytes([data[eocd + 12], data[eocd + 13], data[eocd + 14], data[eocd + 15]]) as usize;
    let cd_off = u32::from_le_bytes([data[eocd + 16], data[eocd + 17], data[eocd + 18], data[eocd + 19]]) as usize;
    if cd_off.saturating_add(cd_size) > len {
        return out;
    }
    let mut pos = cd_off;
    let cd_end = cd_off + cd_size;
    while pos + 46 <= cd_end && &data[pos..pos + 4] == b"PK\x01\x02" {
        let method = u16::from_le_bytes([data[pos + 10], data[pos + 11]]);
        let comp_size = u32::from_le_bytes([data[pos + 20], data[pos + 21], data[pos + 22], data[pos + 23]]) as usize;
        let name_len = u16::from_le_bytes([data[pos + 28], data[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([data[pos + 30], data[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([data[pos + 32], data[pos + 33]]) as usize;
        let local_off = u32::from_le_bytes([data[pos + 42], data[pos + 43], data[pos + 44], data[pos + 45]]) as usize;
        let name_start = pos + 46;
        let name_end = name_start + name_len;
        if name_end > cd_end {
            break;
        }
        if let Ok(name) = std::str::from_utf8(&data[name_start..name_end]) {
            if name.ends_with(".json") && local_off + 30 <= len && &data[local_off..local_off + 4] == b"PK\x03\x04" {
                let l_name = u16::from_le_bytes([data[local_off + 26], data[local_off + 27]]) as usize;
                let l_extra = u16::from_le_bytes([data[local_off + 28], data[local_off + 29]]) as usize;
                let d_start = local_off + 30 + l_name + l_extra;
                let d_end = d_start.saturating_add(comp_size);
                if d_end <= len {
                    let raw = &data[d_start..d_end];
                    if method == 0 {
                        out.insert(name.to_string(), raw.to_vec());
                    } else if method == 8 {
                        let mut dec = flate2::read::DeflateDecoder::new(raw);
                        let mut buf = Vec::new();
                        if dec.read_to_end(&mut buf).is_ok() {
                            out.insert(name.to_string(), buf);
                        }
                    }
                }
            }
        }
        pos = name_end + extra_len + comment_len;
    }
    out
}
