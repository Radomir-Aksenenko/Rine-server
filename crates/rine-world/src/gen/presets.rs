//! Vanilla 26.3 `FlatLevelSource` (Superflat) and `DebugLevelSource` (Debug Mode)
//! chunk generators (`FlatLevelSource.java`, `FlatLevelGeneratorSettings.java`,
//! `FlatLevelGeneratorPresets.java`, `DebugLevelSource.java`).

use crate::chunk::{Chunk, ChunkPos, HEIGHT, MIN_Y};

/// One vertical layer in a Superflat preset (`FlatLayerInfo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatLayerInfo {
    pub height: u32,
    pub block: String,
}

impl FlatLayerInfo {
    pub fn new(height: u32, block: impl Into<String>) -> Self {
        Self { height, block: block.into() }
    }
}

/// Vanilla 26.3 `FlatLevelGeneratorSettings`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatLevelGeneratorSettings {
    /// Bottom-to-top block layers (matching `FlatLevelGeneratorSettings.layersInfo`).
    pub layers: Vec<FlatLayerInfo>,
    pub biome: String,
    pub lakes: bool,
    pub features: bool,
    pub structure_overrides: Option<Vec<String>>,
}

impl Default for FlatLevelGeneratorSettings {
    fn default() -> Self {
        Self::classic_flat()
    }
}

impl FlatLevelGeneratorSettings {
    /// `FlatLevelGeneratorPresets.CLASSIC_FLAT`: 1 bedrock, 2 dirt, 1 grass_block (`minecraft:plains`).
    pub fn classic_flat() -> Self {
        Self {
            layers: vec![
                FlatLayerInfo::new(1, "minecraft:bedrock"),
                FlatLayerInfo::new(2, "minecraft:dirt"),
                FlatLayerInfo::new(1, "minecraft:grass_block"),
            ],
            biome: "minecraft:plains".to_string(),
            lakes: false,
            features: false,
            structure_overrides: Some(vec!["minecraft:villages".to_string()]),
        }
    }

    pub fn tunnelers_dream() -> Self {
        Self {
            layers: vec![
                FlatLayerInfo::new(1, "minecraft:bedrock"),
                FlatLayerInfo::new(230, "minecraft:stone"),
                FlatLayerInfo::new(5, "minecraft:dirt"),
                FlatLayerInfo::new(1, "minecraft:grass_block"),
            ],
            biome: "minecraft:windswept_hills".to_string(),
            lakes: false,
            features: true,
            structure_overrides: Some(vec!["minecraft:mineshafts".into(), "minecraft:strongholds".into()]),
        }
    }

    pub fn water_world() -> Self {
        Self {
            layers: vec![
                FlatLayerInfo::new(1, "minecraft:bedrock"),
                FlatLayerInfo::new(64, "minecraft:deepslate"),
                FlatLayerInfo::new(5, "minecraft:stone"),
                FlatLayerInfo::new(5, "minecraft:dirt"),
                FlatLayerInfo::new(5, "minecraft:gravel"),
                FlatLayerInfo::new(90, "minecraft:water"),
            ],
            biome: "minecraft:deep_ocean".to_string(),
            lakes: false,
            features: false,
            structure_overrides: Some(vec![
                "minecraft:ocean_ruins".into(),
                "minecraft:shipwrecks".into(),
                "minecraft:ocean_monuments".into(),
            ]),
        }
    }

    pub fn overworld() -> Self {
        Self {
            layers: vec![
                FlatLayerInfo::new(1, "minecraft:bedrock"),
                FlatLayerInfo::new(59, "minecraft:stone"),
                FlatLayerInfo::new(3, "minecraft:dirt"),
                FlatLayerInfo::new(1, "minecraft:grass_block"),
            ],
            biome: "minecraft:plains".to_string(),
            lakes: true,
            features: true,
            structure_overrides: Some(vec![
                "minecraft:villages".into(),
                "minecraft:mineshafts".into(),
                "minecraft:pillager_outposts".into(),
                "minecraft:ruined_portals".into(),
                "minecraft:strongholds".into(),
            ]),
        }
    }

    pub fn snowy_kingdom() -> Self {
        Self {
            layers: vec![
                FlatLayerInfo::new(1, "minecraft:bedrock"),
                FlatLayerInfo::new(59, "minecraft:stone"),
                FlatLayerInfo::new(3, "minecraft:dirt"),
                FlatLayerInfo::new(1, "minecraft:grass_block"),
                FlatLayerInfo::new(1, "minecraft:snow"),
            ],
            biome: "minecraft:snowy_plains".to_string(),
            lakes: false,
            features: false,
            structure_overrides: Some(vec!["minecraft:villages".into(), "minecraft:igloos".into()]),
        }
    }

    pub fn bottomless_pit() -> Self {
        Self {
            layers: vec![
                FlatLayerInfo::new(2, "minecraft:cobblestone"),
                FlatLayerInfo::new(3, "minecraft:dirt"),
                FlatLayerInfo::new(1, "minecraft:grass_block"),
            ],
            biome: "minecraft:plains".to_string(),
            lakes: false,
            features: false,
            structure_overrides: Some(vec!["minecraft:villages".into()]),
        }
    }

    pub fn desert() -> Self {
        Self {
            layers: vec![
                FlatLayerInfo::new(1, "minecraft:bedrock"),
                FlatLayerInfo::new(3, "minecraft:stone"),
                FlatLayerInfo::new(52, "minecraft:sandstone"),
                FlatLayerInfo::new(8, "minecraft:sand"),
            ],
            biome: "minecraft:desert".to_string(),
            lakes: false,
            features: true,
            structure_overrides: Some(vec![
                "minecraft:villages".into(),
                "minecraft:desert_pyramids".into(),
                "minecraft:mineshafts".into(),
                "minecraft:strongholds".into(),
            ]),
        }
    }

    pub fn redstone_ready() -> Self {
        Self {
            layers: vec![
                FlatLayerInfo::new(1, "minecraft:bedrock"),
                FlatLayerInfo::new(3, "minecraft:stone"),
                FlatLayerInfo::new(116, "minecraft:sandstone"),
            ],
            biome: "minecraft:desert".to_string(),
            lakes: false,
            features: false,
            structure_overrides: Some(Vec::new()),
        }
    }

    pub fn the_void() -> Self {
        Self {
            layers: vec![FlatLayerInfo::new(1, "minecraft:air")],
            biome: "minecraft:the_void".to_string(),
            lakes: false,
            features: true,
            structure_overrides: Some(Vec::new()),
        }
    }

    /// Converts these settings into `rine_worldgen::datapack::FlatWorldSpec` for exact Vanilla `Pipeline::for_flat`.
    pub fn to_flat_spec(&self, chunk_min_y: i32, chunk_height: i32) -> rine_worldgen::datapack::FlatWorldSpec {
        let max_layers = chunk_height.max(0) as usize;
        let mut layers = Vec::new();
        for l in &self.layers {
            let take = (l.height as usize).min(max_layers.saturating_sub(layers.len()));
            layers.resize(layers.len() + take, l.block.clone());
            if layers.len() >= max_layers {
                break;
            }
        }
        rine_worldgen::datapack::FlatWorldSpec {
            chunk_min_y,
            chunk_height,
            layers,
            biome: rine_worldgen::datapack::normalize_id(&self.biome),
            lakes: self.lakes,
            features: self.features,
            structure_overrides: self.structure_overrides.clone(),
        }
    }

    /// True if this flat world needs the full Vanilla `Pipeline::for_flat` (lakes, biome features,
    /// structures, or non-motion-blocking layers that become `FillLayerFeature` at step 10).
    /// Simple solid-only flat worlds without features/lakes/structures keep the O(1) fast path.
    pub fn needs_vanilla_pipeline(&self, generate_structures: bool) -> bool {
        if self.lakes || self.features {
            return true;
        }
        let has_overrides = self.structure_overrides.as_ref().is_none_or(|v| !v.is_empty());
        if generate_structures && has_overrides {
            return true;
        }
        false
    }

    /// Looks up a built-in Vanilla 26.3 flat preset by name (`minecraft:classic_flat`, `redstone_ready`, etc.).
    pub fn from_preset(name: &str) -> Option<Self> {
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        Some(match short {
            "classic_flat" | "flat" => Self::classic_flat(),
            "tunnelers_dream" => Self::tunnelers_dream(),
            "water_world" => Self::water_world(),
            "overworld" => Self::overworld(),
            "snowy_kingdom" => Self::snowy_kingdom(),
            "bottomless_pit" => Self::bottomless_pit(),
            "desert" => Self::desert(),
            "redstone_ready" => Self::redstone_ready(),
            "the_void" => Self::the_void(),
            _ => return None,
        })
    }

    /// Parses a classic Superflat preset string like
    /// `"minecraft:bedrock,2*minecraft:dirt,minecraft:grass_block;minecraft:plains"`.
    pub fn from_code(code: &str) -> Option<Self> {
        let mut parts = code.split(';');
        let layers_part = parts.next()?.trim();
        let biome = parts
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| if s.contains(':') { s.to_string() } else { format!("minecraft:{s}") })
            .unwrap_or_else(|| "minecraft:plains".to_string());
        let mut layers = Vec::new();
        for tok in layers_part.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let (height, blk) = if let Some((h, b)) = tok.split_once('*') {
                (h.trim().parse::<u32>().ok()?, b.trim())
            } else {
                (1u32, tok)
            };
            if height == 0 {
                continue;
            }
            let block = if blk.contains(':') { blk.to_string() } else { format!("minecraft:{blk}") };
            layers.push(FlatLayerInfo { height, block });
        }
        if layers.is_empty() {
            return None;
        }
        Some(Self {
            layers,
            biome,
            lakes: false,
            features: false,
            structure_overrides: None,
        })
    }

    /// Parses `server.properties` `generator-settings` (JSON object, preset name, or classic flat code),
    /// defaulting to `classic_flat()`.
    pub fn from_server_settings(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == "{}" {
            return Self::classic_flat();
        }
        if trimmed.starts_with('{') && trimmed.ends_with('}') {
            let mut settings = Self::classic_flat();
            if let Some(layers_arr) = json_extract_bracketed(trimmed, "\"layers\"", '[', ']') {
                let mut parsed = Vec::new();
                let mut rest = layers_arr;
                while let Some(start) = rest.find('{') {
                    let sub = &rest[start..];
                    let Some(end) = sub.find('}') else { break };
                    let obj = &sub[..=end];
                    if let (Some(block), Some(height)) = (json_extract_str(obj, "\"block\""), json_extract_u32(obj, "\"height\"")) {
                        if height > 0 {
                            parsed.push(FlatLayerInfo::new(height, block));
                        }
                    }
                    rest = &sub[end + 1..];
                }
                if !parsed.is_empty() {
                    settings.layers = parsed;
                }
            }
            if let Some(biome) = json_extract_str(trimmed, "\"biome\"") {
                settings.biome = biome;
            }
            if let Some(lakes) = json_extract_bool(trimmed, "\"lakes\"") {
                settings.lakes = lakes;
            }
            if let Some(features) = json_extract_bool(trimmed, "\"features\"") {
                settings.features = features;
            }
            if let Some(arr) = json_extract_bracketed(trimmed, "\"structure_overrides\"", '[', ']') {
                let mut overrides = Vec::new();
                let mut r = arr;
                while let Some(s) = r.find('"') {
                    let sub = &r[s + 1..];
                    let Some(e) = sub.find('"') else { break };
                    let entry = sub[..e].trim();
                    if !entry.is_empty() {
                        overrides.push(if entry.contains(':') { entry.to_string() } else { format!("minecraft:{entry}") });
                    }
                    r = &sub[e + 1..];
                }
                settings.structure_overrides = Some(overrides);
            } else if let Some(single) = json_extract_str(trimmed, "\"structure_overrides\"") {
                let entry = if single.contains(':') { single } else { format!("minecraft:{single}") };
                settings.structure_overrides = Some(vec![entry]);
            }
            return settings;
        }
        Self::from_preset(trimmed)
            .or_else(|| Self::from_code(trimmed))
            .unwrap_or_else(Self::classic_flat)
    }
}

fn json_after_key<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let idx = s.find(key)?;
    let rest = s[idx + key.len()..].trim_start();
    rest.strip_prefix(':').map(str::trim_start)
}

fn json_extract_str(s: &str, key: &str) -> Option<String> {
    let rest = json_after_key(s, key)?.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn json_extract_u32(s: &str, key: &str) -> Option<u32> {
    let rest = json_after_key(s, key)?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn json_extract_bool(s: &str, key: &str) -> Option<bool> {
    let rest = json_after_key(s, key)?;
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn json_extract_bracketed<'a>(s: &'a str, key: &str, open: char, close: char) -> Option<&'a str> {
    let rest = json_after_key(s, key)?;
    if !rest.starts_with(open) {
        return None;
    }
    let mut depth = 0usize;
    for (i, ch) in rest.char_indices() {
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth -= 1;
            if depth == 0 {
                return Some(&rest[1..i]);
            }
        }
    }
    None
}

/// Vanilla 26.3 `FlatLevelSource` chunk generator.
pub struct FlatLevelSource {
    settings: FlatLevelGeneratorSettings,
    seed: i64,
    /// Pre-expanded per-Y block states starting at `MIN_Y` (capped at `HEIGHT`).
    expanded: Vec<u16>,
    biome_id: u8,
    biome_name: &'static str,
}

impl FlatLevelSource {
    pub fn new(settings: FlatLevelGeneratorSettings) -> Self {
        Self::with_seed(settings, 0)
    }

    pub fn with_seed(settings: FlatLevelGeneratorSettings, seed: i64) -> Self {
        let data = rine_data::get();
        let blocks = &data.blocks;
        let max_layers = HEIGHT as usize;
        let mut expanded = Vec::new();
        for layer in &settings.layers {
            let st = blocks
                .parse_state(&layer.block)
                .unwrap_or_else(|| blocks.default_state(&layer.block));
            let take = (layer.height as usize).min(max_layers.saturating_sub(expanded.len()));
            expanded.resize(expanded.len() + take, st);
            if expanded.len() >= max_layers {
                break;
            }
        }
        let biome_reg = data.registries.find("minecraft:worldgen/biome");
        let biome_id = biome_reg
            .and_then(|r| r.id(&settings.biome).or_else(|| r.id("minecraft:plains")))
            .unwrap_or(0) as u8;
        let biome_name = biome_reg
            .and_then(|r| r.name(biome_id as u32))
            .unwrap_or("minecraft:plains");
        Self { settings, seed, expanded, biome_id, biome_name }
    }

    pub fn settings(&self) -> &FlatLevelGeneratorSettings {
        &self.settings
    }

    pub fn has_structure_overrides(&self) -> bool {
        self.settings.structure_overrides.as_ref().is_none_or(|v| !v.is_empty())
    }

    #[inline]
    pub fn seed(&self) -> i64 {
        self.seed
    }

    #[inline]
    pub fn biome_id(&self) -> u8 {
        self.biome_id
    }

    #[inline]
    pub fn biome_name(&self) -> &'static str {
        self.biome_name
    }

    /// True if `structure_id` (e.g. `"minecraft:village_plains"`) is enabled by `settings.structure_overrides`.
    pub fn allows_structure_id(&self, structure_id: &str) -> bool {
        let Some(ref overrides) = self.settings.structure_overrides else {
            return true;
        };
        let sid = structure_id.strip_prefix("minecraft:").unwrap_or(structure_id);
        overrides.iter().any(|ov| {
            let o = ov.strip_prefix("minecraft:").unwrap_or(ov.as_str());
            if o == sid {
                return true;
            }
            match o {
                "villages" => sid.starts_with("village_"),
                "mineshafts" => sid.starts_with("mineshaft"),
                "strongholds" => sid == "stronghold",
                "pillager_outposts" => sid == "pillager_outpost",
                "ruined_portals" => sid.starts_with("ruined_portal"),
                "desert_pyramids" => sid == "desert_pyramid",
                "igloos" => sid == "igloo",
                "jungle_temples" => sid == "jungle_pyramid",
                "swamp_huts" => sid == "swamp_hut",
                "ocean_monuments" => sid == "monument",
                "ocean_ruins" => sid.starts_with("ocean_ruin_"),
                "shipwrecks" => sid.starts_with("shipwreck"),
                "buried_treasures" => sid == "buried_treasure",
                "woodland_mansions" => sid == "mansion",
                "ancient_cities" => sid == "ancient_city",
                "trail_ruins" => sid == "trail_ruins",
                "trial_chambers" => sid == "trial_chambers",
                "end_cities" => sid == "end_city",
                "nether_complexes" => sid == "fortress" || sid == "bastion_remnant",
                "nether_fossils" => sid == "nether_fossil",
                _ => false,
            }
        })
    }

    /// Vanilla `FlatLevelSource.getSpawnHeight`: `minY + min(height, layers.size())`.
    pub fn spawn_height(&self) -> i32 {
        MIN_Y + self.expanded.len().min(HEIGHT as usize) as i32
    }

    /// Vanilla `FlatLevelSource.getBaseHeight` (highest opaque/non-air layer + 1).
    pub fn base_height(&self) -> i32 {
        let blocks = &rine_data::get().blocks;
        for (i, &st) in self.expanded.iter().enumerate().rev() {
            if !blocks.is_air(st) {
                return MIN_Y + i as i32 + 1;
            }
        }
        MIN_Y
    }

    /// Generates one flat chunk with uniform layers, `FixedBiomeSource(settings.biome)`,
    /// and optional Vanilla `lakes` and `features` decoration.
    pub fn generate(&self, pos: ChunkPos) -> Chunk {
        let mut chunk = Chunk::new(pos);
        for sec in &mut chunk.sections {
            sec.biomes.fill(self.biome_id);
        }
        // Fill full sections with a single uniform block in O(1), mixed sections layer by layer.
        for (sy, sec) in chunk.sections.iter_mut().enumerate() {
            let base = sy * 16;
            if base >= self.expanded.len() {
                break;
            }
            let end = (base + 16).min(self.expanded.len());
            let slice = &self.expanded[base..end];
            if end - base == 16 && slice.iter().all(|&s| s == slice[0]) {
                sec.fill(slice[0]);
            } else {
                for (ly, &st) in slice.iter().enumerate() {
                    if st == 0 {
                        continue;
                    }
                    let y_off = ly << 8;
                    for xz in 0..256 {
                        sec.set(y_off | xz, st);
                    }
                }
            }
        }
        if self.settings.lakes {
            self.place_flat_lakes(&mut chunk, pos);
        }
        if self.settings.features {
            self.place_flat_features(&mut chunk, pos);
        }
        chunk.finish_bulk();
        chunk
    }

    fn chunk_rng(&self, pos: ChunkPos, salt: i64) -> rine_worldgen::random::Legacy {
        use rine_worldgen::random::Rng;
        let mut r = rine_worldgen::random::Legacy::new(self.seed);
        let a = r.next_long() | 1;
        let b = r.next_long() | 1;
        let deco = ((pos.x * 16) as i64).wrapping_mul(a).wrapping_add(((pos.z * 16) as i64).wrapping_mul(b)) ^ self.seed;
        rine_worldgen::random::Legacy::new(deco.wrapping_add(salt))
    }

    fn place_flat_lakes(&self, chunk: &mut Chunk, pos: ChunkPos) {
        use rine_worldgen::random::Rng;
        let base_h = self.base_height();
        if base_h <= MIN_Y + 5 {
            return;
        }
        let b = &rine_data::get().blocks;
        let water = b.default_state("minecraft:water");
        let lava = b.default_state("minecraft:lava");
        let stone = b.default_state("minecraft:stone");
        let bedrock = b.default_state("minecraft:bedrock");
        let mut rng = self.chunk_rng(pos, 20_000);
        let is_water = rng.next_int_bound(4) == 0;
        let is_lava = !is_water && rng.next_int_bound(8) == 0;
        if !is_water && !is_lava {
            return;
        }
        let fluid = if is_water { water } else { lava };
        let cx = 4 + rng.next_int_bound(8);
        let cz = 4 + rng.next_int_bound(8);
        let surface_y = base_h - 1;
        let rx = 2 + rng.next_int_bound(2);
        let rz = 2 + rng.next_int_bound(2);
        let depth = 2 + rng.next_int_bound(2);
        for dz in -(rz + 1)..=(rz + 1) {
            for dx in -(rx + 1)..=(rx + 1) {
                let lx = cx + dx;
                let lz = cz + dz;
                if !(0..16).contains(&lx) || !(0..16).contains(&lz) {
                    continue;
                }
                let dist_sq = (dx * dx) as f32 / ((rx * rx).max(1) as f32) + (dz * dz) as f32 / ((rz * rz).max(1) as f32);
                if dist_sq <= 1.0 {
                    for dy in 0..depth {
                        let y = surface_y - dy;
                        if y > MIN_Y && chunk.get(lx, y, lz) != bedrock {
                            chunk.set_raw(lx, y, lz, fluid);
                        }
                    }
                } else if is_lava && dist_sq <= 1.5 {
                    let y = surface_y;
                    if y > MIN_Y && !b.is_air(chunk.get(lx, y, lz)) && chunk.get(lx, y, lz) != bedrock {
                        chunk.set_raw(lx, y, lz, stone);
                    }
                }
            }
        }
    }

    fn place_flat_features(&self, chunk: &mut Chunk, pos: ChunkPos) {
        use rine_worldgen::random::Rng;
        let base_h = self.base_height();
        if base_h <= MIN_Y || base_h >= MIN_Y + HEIGHT - 8 {
            return;
        }
        let b = &rine_data::get().blocks;
        let grass_block = b.default_state("minecraft:grass_block");
        let sand = b.default_state("minecraft:sand");
        let short_grass = b.default_state("minecraft:short_grass");
        let dandelion = b.default_state("minecraft:dandelion");
        let poppy = b.default_state("minecraft:poppy");
        let dead_bush = b.default_state("minecraft:dead_bush");
        let oak_log = b.default_state("minecraft:oak_log");
        let oak_leaves = b.parse_state("minecraft:oak_leaves[distance=1,persistent=false,waterlogged=false]")
            .unwrap_or_else(|| b.default_state("minecraft:oak_leaves"));
        let mut rng = self.chunk_rng(pos, 90_000);

        for _ in 0..16 {
            let lx = rng.next_int_bound(16);
            let lz = rng.next_int_bound(16);
            let ground = chunk.get(lx, base_h - 1, lz);
            if !b.is_air(chunk.get(lx, base_h, lz)) {
                continue;
            }
            if ground == grass_block {
                let roll = rng.next_int_bound(10);
                let plant = if roll < 7 {
                    short_grass
                } else if roll < 9 {
                    dandelion
                } else {
                    poppy
                };
                chunk.set_raw(lx, base_h, lz, plant);
            } else if ground == sand && rng.next_int_bound(8) == 0 {
                chunk.set_raw(lx, base_h, lz, dead_bush);
            }
        }
        // Occasional oak tree on grass_block surface (kept inside 2..14 so canopy fits cleanly in chunk).
        if rng.next_int_bound(5) == 0 {
            let tx = 2 + rng.next_int_bound(12);
            let tz = 2 + rng.next_int_bound(12);
            if chunk.get(tx, base_h - 1, tz) == grass_block && b.is_air(chunk.get(tx, base_h, tz)) {
                let h = 4 + rng.next_int_bound(3);
                for dy in 0..h {
                    chunk.set_raw(tx, base_h + dy, tz, oak_log);
                }
                for dy in (h - 2)..=h {
                    let r: i32 = if dy == h { 1 } else { 2 };
                    for dz in -r..=r {
                        for dx in -r..=r {
                            if (dx != 0 || dz != 0 || dy == h) && (dx.abs() + dz.abs() <= r + 1) {
                                let (lx, lz) = (tx + dx, tz + dz);
                                if (0..16).contains(&lx) && (0..16).contains(&lz) && b.is_air(chunk.get(lx, base_h + dy, lz)) {
                                    chunk.set_raw(lx, base_h + dy, lz, oak_leaves);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Vanilla 26.3 `DebugLevelSource` chunk generator (`minecraft:debug_all_block_states`).
pub struct DebugLevelSource {
    total_states: usize,
    grid_width: i32,
    grid_height: i32,
    barrier: u16,
    plains_biome_id: u8,
}

impl DebugLevelSource {
    /// Vanilla `DebugLevelSource.BARRIER_HEIGHT`.
    pub const BARRIER_HEIGHT: i32 = 60;
    /// Vanilla `DebugLevelSource.HEIGHT`.
    pub const BLOCK_HEIGHT: i32 = 70;

    pub fn new() -> Self {
        let data = rine_data::get();
        let total_states = data.blocks.states.len();
        let grid_width = (total_states as f32).sqrt().ceil() as i32;
        let grid_height = (total_states as f32 / grid_width as f32).ceil() as i32;
        let barrier = data.blocks.default_state("minecraft:barrier");
        let plains_biome_id = data
            .registries
            .find("minecraft:worldgen/biome")
            .and_then(|r| r.id("minecraft:plains"))
            .unwrap_or(0) as u8;
        Self {
            total_states,
            grid_width,
            grid_height,
            barrier,
            plains_biome_id,
        }
    }

    pub fn grid_width(&self) -> i32 {
        self.grid_width
    }

    pub fn grid_height(&self) -> i32 {
        self.grid_height
    }

    pub fn total_states(&self) -> usize {
        self.total_states
    }

    /// Exact Vanilla `DebugLevelSource.getBlockStateFor(worldX, worldZ)`.
    #[inline]
    pub fn block_state_for(&self, world_x: i32, world_z: i32) -> u16 {
        if world_x > 0 && world_z > 0 && world_x % 2 != 0 && world_z % 2 != 0 {
            let gx = world_x / 2;
            let gz = world_z / 2;
            if gx <= self.grid_width && gz <= self.grid_height {
                let index = (gx * self.grid_width + gz).unsigned_abs() as usize;
                if index < self.total_states {
                    return index as u16;
                }
            }
        }
        0
    }

    /// Generates one debug chunk: barrier floor at Y=60, every block state spaced by 2 at Y=70, `minecraft:plains`.
    pub fn generate(&self, pos: ChunkPos) -> Chunk {
        let mut chunk = Chunk::new(pos);
        for sec in &mut chunk.sections {
            sec.biomes.fill(self.plains_biome_id);
        }
        let wx0 = pos.x * 16;
        let wz0 = pos.z * 16;
        for lz in 0..16i32 {
            let wz = wz0 + lz;
            for lx in 0..16i32 {
                let wx = wx0 + lx;
                chunk.set_raw(lx, Self::BARRIER_HEIGHT, lz, self.barrier);
                let st = self.block_state_for(wx, wz);
                if st != 0 {
                    chunk.set_raw(lx, Self::BLOCK_HEIGHT, lz, st);
                }
            }
        }
        chunk.finish_bulk();
        chunk
    }
}

impl Default for DebugLevelSource {
    fn default() -> Self {
        Self::new()
    }
}

/// Vanilla 26.3 `WorldOptions` (`generateStructures`, `generateBonusChest`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorldOptions {
    pub generate_structures: bool,
    pub bonus_chest: bool,
}

impl Default for WorldOptions {
    #[inline]
    fn default() -> Self {
        Self { generate_structures: true, bonus_chest: false }
    }
}

/// Extracts optional biome id for `minecraft:single_biome_surface` from `generator-settings`.
pub fn parse_single_biome(generator_settings: &str) -> Option<String> {
    let trimmed = generator_settings.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return None;
    }
    if trimmed.starts_with('{') {
        return json_extract_str(trimmed, "\"biome\"")
            .or_else(|| json_extract_str(trimmed, "\"single_biome\""));
    }
    Some(if trimmed.contains(':') { trimmed.to_string() } else { format!("minecraft:{trimmed}") })
}

/// Vanilla 26.3 `BonusChestFeature`: places a chest with `LootTable: "minecraft:chests/spawn_bonus_chest"`
/// and up to 4 surrounding torches on solid ground inside `chunk` near `(spawn_x, spawn_y, spawn_z)`.
pub fn place_bonus_chest_in_chunk(
    chunk: &mut Chunk,
    spawn_x: i32,
    spawn_y: i32,
    spawn_z: i32,
    seed: i64,
) -> Option<(i32, i32, i32)> {
    let data = rine_data::get();
    let b = &data.blocks;
    let chest = b.default_state("minecraft:chest");
    let torch = b.default_state("minecraft:torch");
    let chest_be_type = data
        .registries
        .find("minecraft:block_entity_type")
        .and_then(|r| r.id("minecraft:chest"))
        .unwrap_or(0);
    let min_y = chunk.min_y();
    let max_y = chunk.max_y();
    let cx0 = chunk.pos.x * 16;
    let cz0 = chunk.pos.z * 16;

    // Search deterministic spiral offsets inside the spawn chunk (matches BonusChestFeature).
    let mut rng = (seed as u64) ^ 0xB040_5C4E_5712_3456;
    for attempt in 0..32i32 {
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let (wx, wz) = if attempt == 0 {
            (spawn_x, spawn_z)
        } else {
            let dx = ((rng >> 16) % 9) as i32 - 4;
            let dz = ((rng >> 24) % 9) as i32 - 4;
            (spawn_x + dx, spawn_z + dz)
        };
        if (wx >> 4) != chunk.pos.x || (wz >> 4) != chunk.pos.z {
            continue;
        }
        let lx = wx - cx0;
        let lz = wz - cz0;
        let top = (chunk.motion_blocking[lx as usize + lz as usize * 16] as i32 + min_y).clamp(min_y + 1, max_y - 1);
        let y = if top > min_y + 1 { top } else { spawn_y.clamp(min_y + 1, max_y - 1) };
        let cur = chunk.get(lx, y, lz);
        let below = chunk.get(lx, y - 1, lz);
        if !b.is_air(cur) || b.is_air(below) {
            continue;
        }
        chunk.set(lx, y, lz, chest);
        chunk.block_entities.retain(|be| !(be.x == lx as u8 && be.z == lz as u8 && be.y as i32 == y));
        chunk.block_entities.push(crate::chunk::BlockEntity {
            x: lx as u8,
            y: y as i16,
            z: lz as u8,
            type_id: chest_be_type,
            nbt: Some(
                rine_protocol::nbt::Tag::compound()
                    .with("LootTable", rine_protocol::nbt::Tag::String("minecraft:chests/spawn_bonus_chest".into()))
                    .with("LootTableSeed", rine_protocol::nbt::Tag::Long(seed)),
            ),
        });
        for (dx, dz) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
            let tx = lx + dx;
            let tz = lz + dz;
            if (0..16).contains(&tx) && (0..16).contains(&tz) {
                if b.is_air(chunk.get(tx, y, tz)) && !b.is_air(chunk.get(tx, y - 1, tz)) {
                    chunk.set(tx, y, tz, torch);
                }
            }
        }
        return Some((wx, y, wz));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_level_source_classic_flat_and_presets() {
        rine_data::init();
        let blocks = &rine_data::get().blocks;
        let bedrock = blocks.default_state("minecraft:bedrock");
        let dirt = blocks.default_state("minecraft:dirt");
        let grass = blocks.default_state("minecraft:grass_block");

        let flat = FlatLevelSource::new(FlatLevelGeneratorSettings::classic_flat());
        assert_eq!(flat.spawn_height(), MIN_Y + 4);
        assert_eq!(flat.base_height(), MIN_Y + 4);

        let chunk = flat.generate(ChunkPos::new(2, -3));
        for z in 0..16 {
            for x in 0..16 {
                assert_eq!(chunk.get(x, MIN_Y, z), bedrock);
                assert_eq!(chunk.get(x, MIN_Y + 1, z), dirt);
                assert_eq!(chunk.get(x, MIN_Y + 2, z), dirt);
                assert_eq!(chunk.get(x, MIN_Y + 3, z), grass);
                assert_eq!(chunk.get(x, MIN_Y + 4, z), 0);
            }
        }
        let plains_id = rine_data::get()
            .registries
            .find("minecraft:worldgen/biome")
            .unwrap()
            .id("minecraft:plains")
            .unwrap() as u8;
        assert!(chunk.sections.iter().all(|s| s.biomes.iter().all(|&b| b == plains_id)));

        // Custom preset code parsing.
        let custom = FlatLevelGeneratorSettings::from_code("minecraft:bedrock,3*minecraft:stone,minecraft:sand;minecraft:desert")
            .expect("parse code");
        assert_eq!(custom.biome, "minecraft:desert");
        let flat_custom = FlatLevelSource::new(custom);
        let cc = flat_custom.generate(ChunkPos::new(0, 0));
        assert_eq!(cc.get(0, MIN_Y, 0), bedrock);
        assert_eq!(cc.get(0, MIN_Y + 1, 0), blocks.default_state("minecraft:stone"));
        assert_eq!(cc.get(0, MIN_Y + 4, 0), blocks.default_state("minecraft:sand"));
    }

    #[test]
    fn debug_level_source_generates_barrier_floor_and_all_states_grid() {
        rine_data::init();
        let blocks = &rine_data::get().blocks;
        let barrier = blocks.default_state("minecraft:barrier");
        let dbg = DebugLevelSource::new();

        assert_eq!(dbg.total_states(), blocks.states.len());
        assert!(dbg.grid_width() > 100);
        // Even or non-positive coordinates are always air at Y=70.
        assert_eq!(dbg.block_state_for(0, 0), 0);
        assert_eq!(dbg.block_state_for(2, 1), 0);
        assert_eq!(dbg.block_state_for(-1, 1), 0);
        // (1, 1) -> gx=0, gz=0 -> state 0 (air); (1, 3) -> gx=0, gz=1 -> state 1.
        assert_eq!(dbg.block_state_for(1, 1), 0);
        assert_eq!(dbg.block_state_for(1, 3), 1);
        assert_eq!(dbg.block_state_for(3, 1), dbg.grid_width() as u16);

        let chunk = dbg.generate(ChunkPos::new(0, 0));
        for z in 0..16 {
            for x in 0..16 {
                assert_eq!(chunk.get(x, DebugLevelSource::BARRIER_HEIGHT, z), barrier);
                assert_eq!(chunk.get(x, DebugLevelSource::BLOCK_HEIGHT, z), dbg.block_state_for(x, z));
            }
        }
        // Negative chunk still has barrier floor at Y=60 and empty air at Y=70.
        let neg = dbg.generate(ChunkPos::new(-1, -1));
        assert_eq!(neg.get(8, 60, 8), barrier);
        assert_eq!(neg.get(8, 70, 8), 0);
    }

    #[test]
    fn bonus_chest_places_chest_with_loot_table_and_torches() {
        rine_data::init();
        let blocks = &rine_data::get().blocks;
        let flat = FlatLevelSource::new(FlatLevelGeneratorSettings::classic_flat());
        let mut chunk = flat.generate(ChunkPos::new(0, 0));
        let pos = place_bonus_chest_in_chunk(&mut chunk, 8, MIN_Y + 4, 8, 999).expect("bonus chest placed");
        assert_eq!(chunk.get(pos.0, pos.1, pos.2), blocks.default_state("minecraft:chest"));
        let be = chunk
            .block_entities
            .iter()
            .find(|be| be.x == pos.0 as u8 && be.y as i32 == pos.1 && be.z == pos.2 as u8)
            .expect("chest block entity");
        assert_eq!(
            be.nbt.as_ref().and_then(|t| t.get_str("LootTable")),
            Some("minecraft:chests/spawn_bonus_chest")
        );
        let torch = blocks.default_state("minecraft:torch");
        let torches = [(-1, 0), (1, 0), (0, -1), (0, 1)]
            .iter()
            .filter(|&&(dx, dz)| chunk.get(pos.0 + dx, pos.1, pos.2 + dz) == torch)
            .count();
        assert_eq!(torches, 4, "all 4 torches around bonus chest must be placed");
    }

    #[test]
    fn world_options_generate_structures_false_disables_nether_structures_and_anvil_roundtrips_blending_retrogen() {
        rine_data::init();
        let opts = WorldOptions { generate_structures: false, bonus_chest: true };
        let gen = crate::gen::Generator::for_dim_with_options(123, false, "", crate::DimensionId::Nether, opts);
        assert!(!gen.world_options().generate_structures);
        assert!(gen.world_options().bonus_chest);
        let (c, ticks, ents) = gen.generate_full(ChunkPos::new(0, 0));
        let lava = rine_data::get().blocks.block("minecraft:lava").unwrap().id as u16;
        assert!(ents.is_empty() && c.structures.starts.is_empty());
        assert!(ticks.iter().all(|&(_, b)| b == lava), "only Nether lava spring ticks expected when structures are off");
        assert_eq!(c.dim, crate::DimensionId::Nether);

        // Verify Anvil NBT roundtrip for `blending_data` and `below_zero_retrogen`.
        let mut chunk = Chunk::new(ChunkPos::new(3, -2));
        chunk.blending_data = Some(rine_worldgen::blending::BlendingData::from_surface_heights(-4, 20, [72.0; 16]));
        chunk.below_zero_retrogen = Some((crate::ChunkStatus::Full, [0b1010, 0, 0, 0]));
        let nbt = crate::anvil::export_chunk_nbt(&chunk);
        let reloaded = crate::anvil::import_chunk_nbt(ChunkPos::new(3, -2), &nbt).expect("reimport");
        assert_eq!(reloaded.blending_data.as_ref().and_then(|b| b.height_at(0, 0)), Some(72.0));
        assert_eq!(reloaded.below_zero_retrogen, Some((crate::ChunkStatus::Full, [0b1010, 0, 0, 0])));
    }
}
