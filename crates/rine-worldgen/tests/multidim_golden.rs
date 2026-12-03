use std::path::Path;
use std::sync::Arc;

use rine_worldgen::datapack::{
    parse_generator_spec, FlatWorldSpec, GeneratorSpec, WorldgenOverlay,
};
use rine_worldgen::pipeline::Pipeline;
use rine_worldgen::{Overworld, WorldPreset};

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn u16(&mut self) -> u16 {
        let v = u16::from_be_bytes([self.0[0], self.0[1]]);
        self.0 = &self.0[2..];
        v
    }
    fn i32(&mut self) -> i32 {
        let v = i32::from_be_bytes([self.0[0], self.0[1], self.0[2], self.0[3]]);
        self.0 = &self.0[4..];
        v
    }
    fn i64(&mut self) -> i64 {
        let v = i64::from_be_bytes(self.0[..8].try_into().unwrap());
        self.0 = &self.0[8..];
        v
    }
    fn string(&mut self) -> String {
        let n = self.u16() as usize;
        let s = std::str::from_utf8(&self.0[..n]).unwrap().to_owned();
        self.0 = &self.0[n..];
        s
    }
    fn strings(&mut self) -> Vec<String> {
        let n = self.i32() as usize;
        (0..n).map(|_| self.string()).collect()
    }
}

fn build_case_world(name: &str, seed: i64) -> Overworld {
    match name {
        "nether" => Overworld::nether(seed),
        "end" => Overworld::the_end(seed),
        "amplified" => Overworld::with_preset(seed, WorldPreset::Amplified, None),
        "large_biomes" => Overworld::with_preset(seed, WorldPreset::LargeBiomes, None),
        "caves" => Overworld::with_preset(seed, WorldPreset::Caves, None),
        "floating_islands" => Overworld::with_preset(seed, WorldPreset::FloatingIslands, None),
        "single_biome_desert" => Overworld::with_preset(seed, WorldPreset::SingleBiomeSurface, Some("minecraft:desert")),
        "checkerboard_custom" => {
            let dim_json = serde_json::json!({
                "type": "minecraft:overworld",
                "generator": {
                    "type": "minecraft:noise",
                    "settings": "minecraft:overworld",
                    "biome_source": {
                        "type": "minecraft:checkerboard",
                        "biomes": ["minecraft:plains", "minecraft:desert", "minecraft:badlands"],
                        "scale": 2
                    }
                }
            });
            let GeneratorSpec::Noise(spec) = parse_generator_spec(&dim_json, -64, 384, None).unwrap() else {
                panic!("expected noise spec");
            };
            Overworld::from_spec(seed, &spec, None).expect("checkerboard world")
        }
        other => panic!("unknown golden case {other}"),
    }
}

#[test]
fn multidim_and_presets_byte_for_byte_match_vanilla_26_3() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/multidim_golden.bin");
    let data = std::fs::read(&path).expect("tests/multidim_golden.bin present");
    let mut cur = Cursor(&data);
    let seed = cur.i64();
    let case_count = cur.i32() as usize;

    let mut total_blocks = 0usize;
    let mut total_biomes = 0usize;
    let mut all_failures = Vec::new();

    for _ in 0..case_count {
        let name = cur.string();
        let min_y = cur.i32();
        let height = cur.i32();
        let chunk_count = cur.i32() as usize;
        let world = build_case_world(&name, seed);
        assert_eq!(world.min_y(), min_y, "{name}: min_y");
        assert_eq!(world.height(), height, "{name}: height");

        for _ in 0..chunk_count {
            let cx = cur.i32();
            let cz = cur.i32();
            let exp_bpal = cur.strings();
            let exp_mpal = cur.strings();
            let n_blocks = cur.i32() as usize;
            let exp_blocks: Vec<u16> = (0..n_blocks).map(|_| cur.u16()).collect();
            let n_biomes = cur.i32() as usize;
            let exp_biomes: Vec<u16> = (0..n_biomes).map(|_| cur.u16()).collect();

            let (got, _mask) = world.generate_carved(cx, cz);
            assert_eq!(got.blocks.len(), exp_blocks.len(), "{name} ({cx},{cz}) block count");
            assert_eq!(got.biomes.len(), exp_biomes.len(), "{name} ({cx},{cz}) biome count");

            let mut biome_diffs = 0usize;
            let mut first_biome_diff = String::new();
            for i in 0..n_biomes {
                let eb = &exp_mpal[exp_biomes[i] as usize];
                let gb = &got.biome_palette[got.biomes[i] as usize];
                if eb != gb {
                    if biome_diffs == 0 {
                        let qy = (i / 16) as i32 + (min_y >> 2);
                        let qz = ((i % 16) / 4) as i32;
                        let qx = (i % 4) as i32;
                        first_biome_diff = format!("first @ q=({qx},{qy},{qz}): exp={eb}, got={gb}");
                    }
                    biome_diffs += 1;
                }
            }

            let mut block_diffs = 0usize;
            let mut first_block_diff = String::new();
            for i in 0..n_blocks {
                let eb = &exp_bpal[exp_blocks[i] as usize];
                let gb = &got.palette[got.blocks[i] as usize];
                if eb != gb {
                    if block_diffs == 0 {
                        let y = (i / 256) as i32 + min_y;
                        let z = ((i % 256) / 16) as i32;
                        let x = (i % 16) as i32;
                        first_block_diff = format!("first @ ({},{},{}): exp={eb}, got={gb}", cx * 16 + x, y, cz * 16 + z);
                    }
                    block_diffs += 1;
                }
            }

            total_blocks += n_blocks;
            total_biomes += n_biomes;
            if biome_diffs > 0 || block_diffs > 0 {
                all_failures.push(format!(
                    "{name} ({cx},{cz}): biome_diffs={biome_diffs} ({first_biome_diff}), block_diffs={block_diffs} ({first_block_diff})"
                ));
            }
        }
    }
    assert!(cur.0.is_empty(), "trailing {} bytes in golden", cur.0.len());
    assert!(
        all_failures.is_empty(),
        "Vanilla 26.3 parity failures ({} total blocks, {} total biomes checked):\n{}",
        total_blocks,
        total_biomes,
        all_failures.join("\n")
    );
}

#[test]
fn nether_and_end_full_pipelines_have_zero_skipped_features() {
    let nether_pipe = Pipeline::vanilla(Arc::new(Overworld::nether(1592598566))).expect("nether pipeline");
    assert!(
        nether_pipe.skipped().is_empty(),
        "nether skipped features: {:?}",
        nether_pipe.skipped()
    );
    let nc = nether_pipe.full_chunk(0, 0);
    assert_eq!(nc.blocks.min_y, 0);
    assert_eq!(nc.blocks.height, 256);

    let end_pipe = Pipeline::vanilla(Arc::new(Overworld::the_end(1592598566))).expect("end pipeline");
    assert!(
        end_pipe.skipped().is_empty(),
        "end skipped features: {:?}",
        end_pipe.skipped()
    );
    // Main island + obsidian platform at (100, 49, 0) -> chunk (6, 0)
    let ec_plat = end_pipe.full_chunk(6, 0);
    let pal = &ec_plat.blocks.palette;
    let obsidian_at_platform = (98..=102).all(|wx| {
        (-2..=2).all(|wz| {
            let lx = (wx & 15) as usize;
            let lz = (wz & 15) as usize;
            if (wx >> 4) == 6 && (wz >> 4) == 0 {
                let st = ec_plat.blocks.blocks[(48 * 16 + lz) * 16 + lx];
                pal[st as usize] == "minecraft:obsidian"
            } else {
                true
            }
        })
    });
    assert!(obsidian_at_platform, "end_platform must place 5x5 obsidian at y=48 around (100,49,0)");
}

#[test]
fn flat_pipeline_matches_vanilla_the_void_and_snowy_kingdom() {
    // 1. the_void with features=true places void_start_platform (stone + cobblestone at 8, 3, 8 -> (8, 3, 8) in chunk (0, 0)).
    let void_spec = FlatWorldSpec {
        chunk_min_y: -64,
        chunk_height: 384,
        layers: vec!["minecraft:air".into()],
        biome: "minecraft:the_void".into(),
        lakes: false,
        features: true,
        structure_overrides: Some(Vec::new()),
    };
    let void_pipe = Pipeline::for_flat(42, void_spec, false, None).expect("void flat pipeline");
    let vc = void_pipe.full_chunk(0, 0);
    let pal = &vc.blocks.palette;
    // Vanilla VoidStartPlatformFeature places at y = origin.y + 3 = min_y + 3 (rel_y = 3): cobblestone at (8, -61, 8), stone around it.
    let rel_y = 3usize;
    let center = pal[vc.blocks.blocks[(rel_y * 16 + 8) * 16 + 8] as usize].as_str();
    let beside = pal[vc.blocks.blocks[(rel_y * 16 + 8) * 16 + 9] as usize].as_str();
    assert_eq!(center, "minecraft:cobblestone", "void_start_platform center");
    assert_eq!(beside, "minecraft:stone", "void_start_platform surround");

    // 2. snowy_kingdom places non-motion-blocking snow layer via FillLayerFeature at step 10.
    let mut layers = vec!["minecraft:bedrock".into()];
    layers.extend(std::iter::repeat_n("minecraft:stone".into(), 59));
    layers.extend(std::iter::repeat_n("minecraft:dirt".into(), 3));
    layers.push("minecraft:grass_block".into());
    layers.push("minecraft:snow".into());
    let snowy_spec = FlatWorldSpec {
        chunk_min_y: -64,
        chunk_height: 384,
        layers,
        biome: "minecraft:snowy_plains".into(),
        lakes: false,
        features: false,
        structure_overrides: Some(Vec::new()),
    };
    let snowy_pipe = Pipeline::for_flat(42, snowy_spec, false, None).expect("snowy flat pipeline");
    let sc = snowy_pipe.full_chunk(0, 0);
    let spal = &sc.blocks.palette;
    // Layer 64 (y = -64 + 64 = 0) should be snow[layers=1] placed by FillLayerFeature!
    let top_st = spal[sc.blocks.blocks[(64 * 16 + 4) * 16 + 4] as usize].as_str();
    assert!(top_st.starts_with("minecraft:snow"), "expected snow layer from FillLayerFeature, got {top_st}");
}

#[test]
fn datapack_overlay_custom_dimension_and_overrides_work() {
    let mut overlay = WorldgenOverlay::new();
    // Vanilla 26.3 custom density function: solid flat terrain below y=16.
    overlay.insert_data_json(
        "custom",
        "worldgen/density_function/flat_16.json",
        r#"{"type":"minecraft:gradient","axis":"y","from_coordinate":0,"to_coordinate":32,"from_value":1.0,"to_value":-1.0}"#,
    );
    overlay.insert_data_json(
        "custom",
        "worldgen/noise_settings/custom_sky.json",
        r#"{
            "default_block": "minecraft:quartz_block",
            "default_fluid": "minecraft:air",
            "disable_mob_generation": false,
            "legacy_random_source": false,
            "material_rule": {"type": "minecraft:block", "result_state": "minecraft:quartz_block"},
            "noise": {"height": 128, "min_y": 0},
            "noise_router": {
                "chunk_surface_level": 16.0,
                "continents": 0.0,
                "depth": 0.0,
                "erosion": 0.0,
                "final_density": "custom:flat_16",
                "ridges": 0.0,
                "temperature": 0.0,
                "vegetation": 0.0
            },
            "sea_level": 0,
            "spawn_target": []
        }"#,
    );
    overlay.insert_data_json(
        "custom",
        "dimension/sky.json",
        r#"{
            "type": "minecraft:the_end",
            "generator": {
                "type": "minecraft:noise",
                "settings": "custom:custom_sky",
                "biome_source": {
                    "type": "minecraft:fixed",
                    "biome": "minecraft:plains"
                }
            }
        }"#,
    );

    let dim_json = overlay.dimension.get("custom:sky").unwrap().clone();
    let spec = parse_generator_spec(&dim_json, 0, 256, Some(&overlay)).expect("parse custom dimension");
    let GeneratorSpec::Noise(ns) = spec else { panic!("expected noise spec") };
    let world = Overworld::from_spec(42, &ns, Some(Arc::new(overlay))).expect("custom overworld");
    let (chunk, _mask) = world.generate_carved(0, 0);
    // y=0..15 should be quartz_block, y=24 should be air!
    let at_4 = chunk.palette[chunk.blocks[(4 * 16 + 4) * 16 + 4] as usize].as_str();
    let at_24 = chunk.palette[chunk.blocks[(24 * 16 + 4) * 16 + 4] as usize].as_str();
    assert_eq!(at_4, "minecraft:quartz_block");
    assert_eq!(at_24, "minecraft:air");
    assert_eq!(chunk.biome_palette[chunk.biomes[0] as usize], "minecraft:plains");
}

#[test]
#[ignore]
fn bench_multidim_throughput() {
    use std::time::Instant;
    let seed = 1592598566i64;

    let bench_pipe = |label: &str, pipe: &Pipeline, coords: &[(i32, i32)]| {
        // Warmup 1 chunk
        let _ = pipe.full_chunk(coords[0].0, coords[0].1);
        let t0 = Instant::now();
        for &(cx, cz) in &coords[1..] {
            let _ = pipe.full_chunk(cx, cz);
        }
        let n = (coords.len() - 1).max(1);
        let ms = t0.elapsed().as_secs_f64() * 1000.0 / n as f64;
        println!("BENCH {label:<24}: {ms:.2} ms/chunk (n={n})");
    };

    let grid_32: Vec<(i32, i32)> = (0..33).map(|i| (i % 8, i / 8)).collect();
    let end_outer: Vec<(i32, i32)> = (0..33).map(|i| (70 + (i % 8), i / 8)).collect();
    let end_void: Vec<(i32, i32)> = (0..33).map(|i| (15 + (i % 8), i / 8)).collect();

    let ow_pipe = Pipeline::vanilla(Arc::new(Overworld::new(seed))).unwrap();
    bench_pipe("overworld (full)", &ow_pipe, &grid_32);

    let nether_pipe = Pipeline::vanilla(Arc::new(Overworld::nether(seed))).unwrap();
    bench_pipe("nether (full)", &nether_pipe, &grid_32);

    let end_pipe = Pipeline::vanilla(Arc::new(Overworld::the_end(seed))).unwrap();
    bench_pipe("end main island (full)", &end_pipe, &grid_32);
    bench_pipe("end void ring (full)", &end_pipe, &end_void);
    bench_pipe("end outer islands (full)", &end_pipe, &end_outer);

    let amp_pipe = Pipeline::vanilla(Arc::new(Overworld::with_preset(seed, WorldPreset::Amplified, None))).unwrap();
    bench_pipe("amplified (full)", &amp_pipe, &grid_32);

    let caves_pipe = Pipeline::vanilla(Arc::new(Overworld::with_preset(seed, WorldPreset::Caves, None))).unwrap();
    bench_pipe("caves (full)", &caves_pipe, &grid_32);

    let fi_pipe = Pipeline::vanilla(Arc::new(Overworld::with_preset(seed, WorldPreset::FloatingIslands, None))).unwrap();
    bench_pipe("floating_islands (full)", &fi_pipe, &grid_32);

    let flat_spec = FlatWorldSpec {
        chunk_min_y: -64,
        chunk_height: 384,
        layers: vec!["minecraft:bedrock".into(), "minecraft:dirt".into(), "minecraft:dirt".into(), "minecraft:grass_block".into()],
        biome: "minecraft:plains".into(),
        lakes: false,
        features: false,
        structure_overrides: Some(vec!["minecraft:villages".into()]),
    };
    let flat_pipe = Pipeline::for_flat(seed, flat_spec, true, None).unwrap();
    bench_pipe("flat classic+villages", &flat_pipe, &grid_32);
}
