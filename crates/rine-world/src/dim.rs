//! Vanilla 26.3 dimension metadata and identifiers (`minecraft:overworld`,
//! `minecraft:the_nether`, `minecraft:the_end`).
//! Values match `vanilla-data/generated/data/minecraft/dimension_type/*.json`.

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum DimensionId {
    #[default]
    Overworld = 0,
    Nether = 1,
    End = 2,
}

impl DimensionId {
    pub const COUNT: usize = 3;
    pub const ALL: [DimensionId; 3] = [Self::Overworld, Self::Nether, Self::End];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn from_index(i: usize) -> Option<Self> {
        match i {
            0 => Some(Self::Overworld),
            1 => Some(Self::Nether),
            2 => Some(Self::End),
            _ => None,
        }
    }

    /// Resource location key (`minecraft:overworld`, `minecraft:the_nether`, `minecraft:the_end`).
    #[inline]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Overworld => "minecraft:overworld",
            Self::Nether => "minecraft:the_nether",
            Self::End => "minecraft:the_end",
        }
    }

    /// Short path segment without namespace.
    #[inline]
    pub const fn short_name(self) -> &'static str {
        match self {
            Self::Overworld => "overworld",
            Self::Nether => "the_nether",
            Self::End => "the_end",
        }
    }

    /// Parses either `"minecraft:the_nether"` or `"the_nether"` (and overworld / the_end).
    pub fn from_key(s: &str) -> Option<Self> {
        let bare = s.strip_prefix("minecraft:").unwrap_or(s);
        match bare {
            "overworld" => Some(Self::Overworld),
            "the_nether" => Some(Self::Nether),
            "the_end" => Some(Self::End),
            _ => None,
        }
    }

    /// Dimension type registry key (matches `minecraft:dimension_type`).
    #[inline]
    pub const fn dim_type_key(self) -> &'static str {
        self.key()
    }

    /// Default world clock key (`minecraft:world_clock`), if any.
    #[inline]
    pub const fn default_clock_key(self) -> Option<&'static str> {
        match self {
            Self::Overworld => Some("minecraft:overworld"),
            Self::Nether => None,
            Self::End => Some("minecraft:the_end"),
        }
    }

    #[inline]
    pub const fn min_y(self) -> i32 {
        match self {
            Self::Overworld => -64,
            Self::Nether | Self::End => 0,
        }
    }

    #[inline]
    pub const fn height(self) -> i32 {
        match self {
            Self::Overworld => 384,
            Self::Nether | Self::End => 256,
        }
    }

    #[inline]
    pub const fn max_y(self) -> i32 {
        self.min_y() + self.height() - 1
    }

    #[inline]
    pub const fn logical_height(self) -> i32 {
        match self {
            Self::Overworld => 384,
            Self::Nether => 128,
            Self::End => 256,
        }
    }

    #[inline]
    pub const fn sections(self) -> usize {
        (self.height() / 16) as usize
    }

    #[inline]
    pub const fn min_section_y(self) -> i32 {
        self.min_y() >> 4
    }

    #[inline]
    pub const fn sea_level(self) -> i32 {
        match self {
            Self::Overworld => 63,
            Self::Nether => 32,
            Self::End => 0,
        }
    }

    #[inline]
    pub const fn has_skylight(self) -> bool {
        matches!(self, Self::Overworld | Self::End)
    }

    #[inline]
    pub const fn has_ceiling(self) -> bool {
        matches!(self, Self::Nether)
    }

    #[inline]
    pub const fn has_fixed_time(self) -> bool {
        matches!(self, Self::Nether | Self::End)
    }

    #[inline]
    pub const fn coordinate_scale(self) -> f64 {
        match self {
            Self::Nether => 8.0,
            Self::Overworld | Self::End => 1.0,
        }
    }

    /// `DimensionType.getTeleportationScale(from, to)`.
    #[inline]
    pub fn teleportation_scale(self, to: Self) -> f64 {
        self.coordinate_scale() / to.coordinate_scale()
    }

    /// Vanilla `minecraft:gameplay/water_evaporates` attribute.
    #[inline]
    pub const fn water_evaporates(self) -> bool {
        matches!(self, Self::Nether)
    }

    /// Vanilla `minecraft:gameplay/fast_lava` attribute.
    #[inline]
    pub const fn fast_lava(self) -> bool {
        matches!(self, Self::Nether)
    }

    /// Vanilla `minecraft:gameplay/bed_rule`: can sleep & set spawn without exploding.
    #[inline]
    pub const fn bed_works(self) -> bool {
        matches!(self, Self::Overworld)
    }

    /// Vanilla `minecraft:gameplay/respawn_anchor_works`.
    #[inline]
    pub const fn respawn_anchor_works(self) -> bool {
        matches!(self, Self::Nether)
    }

    /// Vanilla `has_ender_dragon_fight`.
    #[inline]
    pub const fn has_ender_dragon_fight(self) -> bool {
        matches!(self, Self::End)
    }

    /// Vanilla `minecraft:gameplay/nether_portal_spawns_piglin`.
    #[inline]
    pub const fn nether_portal_spawns_piglin(self) -> bool {
        matches!(self, Self::Overworld)
    }

    /// Vanilla `infiniburn` block tag short name.
    #[inline]
    pub const fn infiniburn_tag(self) -> &'static str {
        match self {
            Self::Overworld => "infiniburn_overworld",
            Self::Nether => "infiniburn_nether",
            Self::End => "infiniburn_end",
        }
    }

    /// Vanilla 26.3 storage directory under `world_dir`.
    #[inline]
    pub const fn storage_subpath(self) -> &'static str {
        match self {
            Self::Overworld => "dimensions/minecraft/overworld",
            Self::Nether => "dimensions/minecraft/the_nether",
            Self::End => "dimensions/minecraft/the_end",
        }
    }

    /// Legacy pre-26.3 dimension directory under `world_dir`.
    #[inline]
    pub const fn legacy_dir(self) -> Option<&'static str> {
        match self {
            Self::Overworld => None,
            Self::Nether => Some("DIM-1"),
            Self::End => Some("DIM1"),
        }
    }
}

/// Vanilla 26.3 `DimensionType` definition (`data/<ns>/dimension_type/<name>.json`).
#[derive(Debug, Clone, PartialEq)]
pub struct DimensionTypeDef {
    pub key: String,
    pub has_skylight: bool,
    pub has_ceiling: bool,
    pub coordinate_scale: f64,
    pub min_y: i32,
    pub height: i32,
    pub logical_height: i32,
    pub ambient_light: f32,
    pub infiniburn: String,
    pub default_clock: Option<String>,
    pub water_evaporates: bool,
    pub bed_works: bool,
    pub respawn_anchor_works: bool,
}

impl DimensionTypeDef {
    pub fn builtin(dim: DimensionId) -> Self {
        Self {
            key: dim.dim_type_key().into(),
            has_skylight: dim.has_skylight(),
            has_ceiling: dim.has_ceiling(),
            coordinate_scale: dim.coordinate_scale(),
            min_y: dim.min_y(),
            height: dim.height(),
            logical_height: dim.logical_height(),
            ambient_light: match dim {
                DimensionId::Overworld => 0.0,
                DimensionId::Nether => 0.1,
                DimensionId::End => 0.25,
            },
            infiniburn: format!("#minecraft:{}", dim.infiniburn_tag()),
            default_clock: dim.default_clock_key().map(ToOwned::to_owned),
            water_evaporates: dim.water_evaporates(),
            bed_works: dim.bed_works(),
            respawn_anchor_works: dim.respawn_anchor_works(),
        }
    }

    /// Parses a Vanilla 26.3 `dimension_type` JSON file.
    pub fn from_json(key: String, json: &str) -> Option<Self> {
        let mut def = Self::builtin(DimensionId::Overworld);
        def.key = key;
        if let Some(v) = json_bool(json, "has_skylight") { def.has_skylight = v; }
        if let Some(v) = json_bool(json, "has_ceiling") { def.has_ceiling = v; }
        if let Some(v) = json_f64(json, "coordinate_scale") { def.coordinate_scale = v.clamp(1e-5, 30_000_000.0); }
        if let Some(v) = json_i32(json, "min_y") { def.min_y = v; }
        if let Some(v) = json_i32(json, "height") { def.height = v.clamp(16, 4064); }
        if let Some(v) = json_i32(json, "logical_height") { def.logical_height = v.clamp(0, def.height); }
        if let Some(v) = json_f64(json, "ambient_light") { def.ambient_light = v as f32; }
        if let Some(v) = json_str(json, "infiniburn") { def.infiniburn = v; }
        if let Some(v) = json_str(json, "default_clock") { def.default_clock = Some(v); }
        if let Some(v) = json_bool(json, "ultrawarm") { def.water_evaporates = v; }
        if let Some(v) = json_bool(json, "bed_works") { def.bed_works = v; }
        if let Some(v) = json_bool(json, "respawn_anchor_works") { def.respawn_anchor_works = v; }
        Some(def)
    }
}

/// Vanilla 26.3 `LevelStem` (`data/<ns>/dimension/<name>.json`).
#[derive(Debug, Clone, PartialEq)]
pub struct LevelStem {
    /// Dimension key `<namespace>:<path>`, e.g. `"my_pack:sky_realm"`.
    pub key: String,
    /// Referenced `dimension_type` key, e.g. `"my_pack:sky_type"` or `"minecraft:overworld"`.
    pub dimension_type: String,
    /// Chunk generator type (`"minecraft:noise"`, `"minecraft:flat"`, `"minecraft:debug"`).
    pub generator_type: String,
    /// Noise settings id or preset (`"minecraft:overworld"`, `"minecraft:nether"`, `"minecraft:end"`, `"minecraft:floating_islands"`, ...).
    pub generator_settings: String,
    /// Optional fixed biome id for `minecraft:fixed` biome source.
    pub fixed_biome: Option<String>,
}

impl LevelStem {
    pub fn from_json(key: String, json: &str) -> Option<Self> {
        let dimension_type = json_str(json, "type")?;
        let generator_type = json_section_str(json, "generator", "type").unwrap_or_else(|| "minecraft:noise".into());
        let generator_settings = json_section_str(json, "generator", "settings").unwrap_or_else(|| "minecraft:overworld".into());
        let fixed_biome = json_str(json, "biome");
        Some(Self { key, dimension_type, generator_type, generator_settings, fixed_biome })
    }

    /// Vanilla 26.3 storage directory under `<world_dir>`: `dimensions/<ns>/<path>`.
    pub fn storage_subpath(&self) -> String {
        let (ns, path) = self.key.split_once(':').unwrap_or(("minecraft", &self.key));
        format!("dimensions/{ns}/{path}")
    }
}

/// Dynamic Vanilla 26.3 `WorldDimensions` registry: built-ins (`overworld`, `the_nether`,
/// `the_end`) plus any datapack-defined `dimension_type` and `dimension` (`LevelStem`) entries.
#[derive(Debug, Clone)]
pub struct WorldDimensions {
    pub types: std::collections::BTreeMap<String, DimensionTypeDef>,
    pub stems: std::collections::BTreeMap<String, LevelStem>,
}

impl Default for WorldDimensions {
    fn default() -> Self {
        let mut types = std::collections::BTreeMap::new();
        let mut stems = std::collections::BTreeMap::new();
        for dim in DimensionId::ALL {
            types.insert(dim.dim_type_key().into(), DimensionTypeDef::builtin(dim));
            stems.insert(
                dim.key().into(),
                LevelStem {
                    key: dim.key().into(),
                    dimension_type: dim.dim_type_key().into(),
                    generator_type: "minecraft:noise".into(),
                    generator_settings: match dim {
                        DimensionId::Overworld => "minecraft:overworld".into(),
                        DimensionId::Nether => "minecraft:nether".into(),
                        DimensionId::End => "minecraft:end".into(),
                    },
                    fixed_biome: None,
                },
            );
        }
        Self { types, stems }
    }
}

impl WorldDimensions {
    /// Loads built-in dimensions and scans `<world_dir>/datapacks/*/data/<ns>/{dimension_type,dimension}/*.json`.
    pub fn load_from_world(world_dir: &std::path::Path) -> Self {
        let mut reg = Self::default();
        let dp_root = world_dir.join("datapacks");
        let Ok(packs) = std::fs::read_dir(&dp_root) else { return reg };
        for pack in packs.flatten() {
            let data_dir = pack.path().join("data");
            let Ok(namespaces) = std::fs::read_dir(&data_dir) else { continue };
            for ns_ent in namespaces.flatten() {
                let Some(ns) = ns_ent.file_name().to_str().map(ToOwned::to_owned) else { continue };
                reg.load_json_folder(&ns_ent.path().join("dimension_type"), &ns, true);
                reg.load_json_folder(&ns_ent.path().join("dimension"), &ns, false);
            }
        }
        reg
    }

    fn load_json_folder(&mut self, dir: &std::path::Path, ns: &str, is_type: bool) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for ent in entries.flatten() {
            let path = ent.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(stem_name) = path.file_stem().and_then(|s| s.to_str()) else { continue };
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let key = format!("{ns}:{stem_name}");
            if is_type {
                if let Some(def) = DimensionTypeDef::from_json(key.clone(), &text) {
                    self.types.insert(key, def);
                }
            } else if let Some(stem) = LevelStem::from_json(key.clone(), &text) {
                self.stems.insert(key, stem);
            }
        }
    }

    pub fn register_type(&mut self, def: DimensionTypeDef) {
        self.types.insert(def.key.clone(), def);
    }

    pub fn register_stem(&mut self, stem: LevelStem) {
        self.stems.insert(stem.key.clone(), stem);
    }

    /// Resolves any dimension key (built-in or custom datapack `<ns>:<name>`).
    pub fn get(&self, key: &str) -> Option<(&LevelStem, &DimensionTypeDef)> {
        let norm = if key.contains(':') { key.to_string() } else { format!("minecraft:{key}") };
        let stem = self.stems.get(&norm)?;
        let ty = self.types.get(&stem.dimension_type).or_else(|| self.types.get("minecraft:overworld"))?;
        Some((stem, ty))
    }

    /// Returns all custom (non-built-in) datapack dimension keys.
    pub fn custom_keys(&self) -> Vec<&str> {
        self.stems
            .keys()
            .filter(|k| DimensionId::from_key(k).is_none())
            .map(String::as_str)
            .collect()
    }
}

fn json_find_key<'a>(src: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let pos = src.find(&needle)?;
    let rest = &src[pos + needle.len()..];
    let colon = rest.find(':')?;
    Some(rest[colon + 1..].trim_start())
}

fn json_str(src: &str, key: &str) -> Option<String> {
    let rest = json_find_key(src, key)?;
    let inner = rest.strip_prefix('"')?;
    let end = inner.find('"')?;
    Some(inner[..end].to_string())
}

fn json_section_str(src: &str, section: &str, key: &str) -> Option<String> {
    let rest = json_find_key(src, section)?;
    json_str(rest, key)
}

fn json_bool(src: &str, key: &str) -> Option<bool> {
    let rest = json_find_key(src, key)?;
    if rest.starts_with("true") { Some(true) } else if rest.starts_with("false") { Some(false) } else { None }
}

fn json_i32(src: &str, key: &str) -> Option<i32> {
    let rest = json_find_key(src, key)?;
    let end = rest.find(|c: char| !c.is_ascii_digit() && c != '-').unwrap_or(rest.len());
    rest[..end].parse().ok()
}

fn json_f64(src: &str, key: &str) -> Option<f64> {
    let rest = json_find_key(src, key)?;
    let end = rest.find(|c: char| !c.is_ascii_digit() && !matches!(c, '-' | '.' | 'e' | 'E' | '+')).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_custom_datapack_dimension_and_dimension_type() {
        let dir = std::env::temp_dir().join(format!("rine-custom-dim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dt_dir = dir.join("datapacks/sky_pack/data/sky/dimension_type");
        let dm_dir = dir.join("datapacks/sky_pack/data/sky/dimension");
        std::fs::create_dir_all(&dt_dir).unwrap();
        std::fs::create_dir_all(&dm_dir).unwrap();
        std::fs::write(
            dt_dir.join("aether.json"),
            r#"{"has_skylight":true,"has_ceiling":false,"coordinate_scale":2.0,"min_y":0,"height":256,"logical_height":256,"bed_works":true}"#,
        )
        .unwrap();
        std::fs::write(
            dm_dir.join("aether.json"),
            r#"{"type":"sky:aether","generator":{"type":"minecraft:noise","settings":"minecraft:floating_islands","biome":"minecraft:plains"}}"#,
        )
        .unwrap();

        let dims = WorldDimensions::load_from_world(&dir);
        assert_eq!(dims.custom_keys(), vec!["sky:aether"]);
        let (stem, ty) = dims.get("sky:aether").expect("custom dimension loaded");
        assert_eq!(stem.storage_subpath(), "dimensions/sky/aether");
        assert_eq!(stem.generator_settings, "minecraft:floating_islands");
        assert_eq!(ty.coordinate_scale, 2.0);
        assert_eq!(ty.min_y, 0);
        assert_eq!(ty.height, 256);
        assert_eq!(DimensionTypeDef::builtin(DimensionId::Overworld).ambient_light, 0.0);
        assert_eq!(DimensionTypeDef::builtin(DimensionId::Nether).ambient_light, 0.1);
        assert_eq!(DimensionTypeDef::builtin(DimensionId::End).ambient_light, 0.25);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
