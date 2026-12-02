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
            features: false,
            structure_overrides: Some(Vec::new()),
        }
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
}

/// Vanilla 26.3 `FlatLevelSource` chunk generator.
pub struct FlatLevelSource {
    settings: FlatLevelGeneratorSettings,
    /// Pre-expanded per-Y block states starting at `MIN_Y` (capped at `HEIGHT`).
    expanded: Vec<u16>,
    biome_id: u8,
}

impl FlatLevelSource {
    pub fn new(settings: FlatLevelGeneratorSettings) -> Self {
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
        let biome_id = data
            .registries
            .find("minecraft:worldgen/biome")
            .and_then(|r| r.id(&settings.biome).or_else(|| r.id("minecraft:plains")))
            .unwrap_or(0) as u8;
        Self { settings, expanded, biome_id }
    }

    pub fn settings(&self) -> &FlatLevelGeneratorSettings {
        &self.settings
    }

    #[inline]
    pub fn biome_id(&self) -> u8 {
        self.biome_id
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

    /// Generates one flat chunk with uniform layers and `FixedBiomeSource(settings.biome)`.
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
        chunk.finish_bulk();
        chunk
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
}
