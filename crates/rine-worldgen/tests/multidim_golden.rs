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

#[test]
fn nether_3x3_pipeline_parity_and_structures() {
    let seed = 1592598566i64;
    let pipe_a = Pipeline::vanilla(Arc::new(Overworld::nether(seed))).expect("nether pipeline a");
    assert!(
        pipe_a.skipped().is_empty(),
        "nether pipeline should have 0 skipped features, got: {:?}",
        pipe_a.skipped()
    );

    let mut seen_blocks = std::collections::HashSet::new();
    let mut chunks_a = Vec::new();
    for cz in -1..=1 {
        for cx in -1..=1 {
            let full = pipe_a.full_chunk(cx, cz);
            assert_eq!(full.blocks.min_y, 0);
            assert_eq!(full.blocks.height, 256);
            for &id in &full.blocks.blocks {
                let name = full.blocks.palette[id as usize].split('[').next().unwrap_or("");
                seen_blocks.insert(name.to_owned());
            }
            chunks_a.push((cx, cz, full));
        }
    }
    assert!(seen_blocks.contains("minecraft:netherrack"), "nether should have netherrack");
    assert!(seen_blocks.contains("minecraft:lava"), "nether should have lava");
    assert!(
        seen_blocks.contains("minecraft:nether_quartz_ore")
            || seen_blocks.contains("minecraft:nether_gold_ore")
            || seen_blocks.contains("minecraft:glowstone")
            || seen_blocks.contains("minecraft:basalt")
            || seen_blocks.contains("minecraft:soul_sand")
            || seen_blocks.contains("minecraft:crimson_nylium")
            || seen_blocks.contains("minecraft:warped_nylium"),
        "nether 3x3 decoration should place vanilla features/ores, saw: {:?}",
        seen_blocks
    );

    // Determinism: fresh pipeline with same request order produces byte-for-byte identical chunks.
    let pipe_b = Pipeline::vanilla(Arc::new(Overworld::nether(seed))).expect("nether pipeline b");
    for (cx, cz, fa) in &chunks_a {
        let fb = pipe_b.full_chunk(*cx, *cz);
        assert_eq!(fa.blocks.palette, fb.blocks.palette, "nether ({cx},{cz}) palette determinism");
        assert_eq!(fa.blocks.blocks, fb.blocks.blocks, "nether ({cx},{cz}) blocks determinism");
        assert_eq!(fa.block_entities.len(), fb.block_entities.len(), "nether ({cx},{cz}) block_entities determinism");
        assert_eq!(fa.entities.len(), fb.entities.len(), "nether ({cx},{cz}) entities determinism");
    }

    // Structures: locate_structure finds fortress and bastion_remnant, and generating places structure blocks.
    let (fort_id, (fx, _fy, fz)) = pipe_a
        .locate_structure(&["minecraft:fortress".to_string()], (0, 64, 0), 100)
        .expect("locate minecraft:fortress in nether");
    assert_eq!(fort_id, "minecraft:fortress");
    let fcx = fx >> 4;
    let fcz = fz >> 4;
    let mut found_fortress_block = false;
    'fort: for dz in -1..=1 {
        for dx in -1..=1 {
            let fc = pipe_a.full_chunk(fcx + dx, fcz + dz);
            if fc.blocks.palette.iter().any(|s| s.starts_with("minecraft:nether_bricks")) {
                found_fortress_block = true;
                break 'fort;
            }
        }
    }
    assert!(found_fortress_block, "located fortress near ({fx},{fz}) should place nether_bricks");

    let (bast_id, (bx, _by, bz)) = pipe_a
        .locate_structure(&["minecraft:bastion_remnant".to_string()], (0, 64, 0), 100)
        .expect("locate minecraft:bastion_remnant in nether");
    assert_eq!(bast_id, "minecraft:bastion_remnant");
    let bcx = bx >> 4;
    let bcz = bz >> 4;
    let mut found_bastion_block = false;
    'bast: for dz in -1..=1 {
        for dx in -1..=1 {
            let bc = pipe_a.full_chunk(bcx + dx, bcz + dz);
            if bc.blocks.palette.iter().any(|s| {
                s.starts_with("minecraft:polished_blackstone_bricks")
                    || s.starts_with("minecraft:blackstone")
                    || s.starts_with("minecraft:gilded_blackstone")
            }) {
                found_bastion_block = true;
                break 'bast;
            }
        }
    }
    assert!(found_bastion_block, "located bastion_remnant near ({bx},{bz}) should place blackstone blocks");
}

#[test]
fn end_3x3_pipeline_parity_and_structures() {
    let seed = 1592598566i64;
    let pipe_a = Pipeline::vanilla(Arc::new(Overworld::the_end(seed))).expect("end pipeline a");
    assert!(
        pipe_a.skipped().is_empty(),
        "end pipeline should have 0 skipped features, got: {:?}",
        pipe_a.skipped()
    );

    // Main island: check obsidian pillars (end_spike) and end_stone.
    let mut main_blocks = std::collections::HashSet::new();
    let mut main_chunks = Vec::new();
    for cz in -3..=3 {
        for cx in -3..=3 {
            let full = pipe_a.full_chunk(cx, cz);
            assert_eq!(full.blocks.min_y, 0);
            assert_eq!(full.blocks.height, 256);
            for &id in &full.blocks.blocks {
                let name = full.blocks.palette[id as usize].split('[').next().unwrap_or("");
                main_blocks.insert(name.to_owned());
            }
            if (-1..=1).contains(&cx) && (-1..=1).contains(&cz) {
                main_chunks.push((cx, cz, full));
            }
        }
    }
    assert!(main_blocks.contains("minecraft:end_stone"), "end main island should have end_stone");
    assert!(main_blocks.contains("minecraft:obsidian"), "end main island should have obsidian pillars (end_spike)");

    // Void ring chunk should be empty air.
    let void_chunk = pipe_a.full_chunk(15, 0);
    assert!(
        void_chunk.blocks.blocks.iter().all(|&id| void_chunk.blocks.palette[id as usize] == "minecraft:air"),
        "end void ring (15,0) should be air"
    );

    // Determinism on fresh pipeline.
    let pipe_b = Pipeline::vanilla(Arc::new(Overworld::the_end(seed))).expect("end pipeline b");
    for (cx, cz, fa) in &main_chunks {
        let fb = pipe_b.full_chunk(*cx, *cz);
        assert_eq!(fa.blocks.palette, fb.blocks.palette, "end ({cx},{cz}) palette determinism");
        assert_eq!(fa.blocks.blocks, fb.blocks.blocks, "end ({cx},{cz}) blocks determinism");
    }

    // Outer islands: locate end_city and verify purpur/end_stone_bricks placement.
    let (city_id, (ex, _ey, ez)) = pipe_a
        .locate_structure(&["minecraft:end_city".to_string()], (1200, 64, 0), 100)
        .expect("locate minecraft:end_city in the end");
    assert_eq!(city_id, "minecraft:end_city");
    let ecx = ex >> 4;
    let ecz = ez >> 4;
    let mut found_city_block = false;
    'city: for dz in -1..=1 {
        for dx in -1..=1 {
            let ec = pipe_a.full_chunk(ecx + dx, ecz + dz);
            if ec.blocks.palette.iter().any(|s| {
                s.starts_with("minecraft:purpur_block")
                    || s.starts_with("minecraft:end_stone_bricks")
                    || s.starts_with("minecraft:purpur_pillar")
            }) {
                found_city_block = true;
                break 'city;
            }
        }
    }
    assert!(found_city_block, "located end_city near ({ex},{ez}) should place purpur/end_stone_bricks");
}

#[derive(serde::Deserialize)]
struct MultiDimStructureGolden {
    nether: DimStructureGolden,
    end: DimStructureGolden,
}

#[derive(serde::Deserialize)]
struct DimStructureGolden {
    placements: std::collections::BTreeMap<String, Vec<[i32; 2]>>,
    #[serde(default)]
    nether_complexes_starts: Vec<StartRecord>,
    #[serde(default)]
    end_cities_starts: Vec<StartRecord>,
}

#[derive(serde::Deserialize)]
struct StartRecord {
    cx: i32,
    cz: i32,
    structure: Option<String>,
    pieces: Vec<[i32; 6]>,
}

#[test]
fn nether_and_end_structures_match_vanilla_26_3_golden() {
    use rine_worldgen::structure::engine::StructureEngine;
    use rine_worldgen::structure::placement::{all_structure_sets, PlacementKind};

    let golden_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/noise-golden/multidim_structure_golden.json");
    let raw = std::fs::read_to_string(&golden_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", golden_path.display()));
    let golden: std::collections::BTreeMap<String, MultiDimStructureGolden> =
        serde_json::from_str(&raw).expect("valid multidim_structure_golden.json");

    let sets = all_structure_sets();
    let mut mismatches: Vec<String> = Vec::new();
    let mut checked_starts = 0usize;
    let mut checked_pieces = 0usize;

    for (seed_str, dim_data) in &golden {
        let seed: i64 = seed_str.parse().expect("seed i64");

        // --- Nether ---
        let nether_ow = Overworld::nether(seed);
        let nether_engine = StructureEngine::for_overworld(&nether_ow);
        let nether_pl = nether_engine.placement();
        let mut active_nether: Vec<String> = nether_pl
            .active_sets()
            .iter()
            .map(|&idx| sets[idx].id.clone())
            .collect();
        active_nether.sort();
        let expected_nether: Vec<String> = dim_data.nether.placements.keys().cloned().collect();
        if active_nether != expected_nether {
            mismatches.push(format!(
                "nether seed={seed}: active sets actual={active_nether:?} expected={expected_nether:?}"
            ));
        }

        for (set_id, expected_positions) in &dim_data.nether.placements {
            let set_idx = sets.iter().position(|s| &s.id == set_id).expect("set in bundle");
            if let PlacementKind::RandomSpread { .. } = sets[set_idx].placement.kind {
                let mut actual = Vec::new();
                for cx in -64..=64 {
                    for cz in -64..=64 {
                        if nether_pl.is_structure_chunk(set_idx, cx, cz) {
                            actual.push([cx, cz]);
                        }
                    }
                }
                if &actual != expected_positions {
                    mismatches.push(format!(
                        "nether seed={seed} placement {set_id}: actual_len={} expected_len={}",
                        actual.len(),
                        expected_positions.len()
                    ));
                }
            }
        }

        let complexes_idx = sets
            .iter()
            .position(|s| s.id == "minecraft:nether_complexes")
            .expect("nether_complexes set");
        for rec in &dim_data.nether.nether_complexes_starts {
            checked_starts += 1;
            let got = nether_engine.start_at(&nether_ow, complexes_idx, rec.cx, rec.cz);
            let got_id = got.as_ref().map(|s| s.structure_id.clone());
            if got_id != rec.structure {
                mismatches.push(format!(
                    "nether seed={seed} ({},{}): structure actual={got_id:?} expected={:?}",
                    rec.cx, rec.cz, rec.structure
                ));
                continue;
            }
            if let Some(start) = got {
                let got_boxes: Vec<[i32; 6]> = start
                    .pieces
                    .iter()
                    .map(|p| {
                        let bb = p.bounding_box();
                        [bb.min_x, bb.min_y, bb.min_z, bb.max_x, bb.max_y, bb.max_z]
                    })
                    .collect();
                checked_pieces += rec.pieces.len();
                if got_boxes != rec.pieces {
                    let first_diff = (0..got_boxes.len().max(rec.pieces.len()))
                        .find(|&i| got_boxes.get(i) != rec.pieces.get(i))
                        .map(|i| format!("first diff @ piece {i}: actual={:?} expected={:?}", got_boxes.get(i), rec.pieces.get(i)))
                        .unwrap_or_default();
                    mismatches.push(format!(
                        "nether seed={seed} ({},{}) {}: pieces actual_len={} expected_len={} ({first_diff})",
                        rec.cx,
                        rec.cz,
                        start.structure_id,
                        got_boxes.len(),
                        rec.pieces.len()
                    ));
                }
            }
        }

        // --- The End ---
        let end_ow = Overworld::the_end(seed);
        let end_engine = StructureEngine::for_overworld(&end_ow);
        let end_pl = end_engine.placement();
        let mut active_end: Vec<String> = end_pl
            .active_sets()
            .iter()
            .map(|&idx| sets[idx].id.clone())
            .collect();
        active_end.sort();
        let expected_end: Vec<String> = dim_data.end.placements.keys().cloned().collect();
        if active_end != expected_end {
            mismatches.push(format!(
                "end seed={seed}: active sets actual={active_end:?} expected={expected_end:?}"
            ));
        }

        for (set_id, expected_positions) in &dim_data.end.placements {
            let set_idx = sets.iter().position(|s| &s.id == set_id).expect("set in bundle");
            if let PlacementKind::RandomSpread { .. } = sets[set_idx].placement.kind {
                let mut actual = Vec::new();
                for cx in 64..=128 {
                    for cz in -64..=64 {
                        if end_pl.is_structure_chunk(set_idx, cx, cz) {
                            actual.push([cx, cz]);
                        }
                    }
                }
                if &actual != expected_positions {
                    mismatches.push(format!(
                        "end seed={seed} placement {set_id}: actual_len={} expected_len={}",
                        actual.len(),
                        expected_positions.len()
                    ));
                }
            }
        }

        let end_city_idx = sets
            .iter()
            .position(|s| s.id == "minecraft:end_cities")
            .expect("end_cities set");
        for rec in &dim_data.end.end_cities_starts {
            checked_starts += 1;
            let got = end_engine.start_at(&end_ow, end_city_idx, rec.cx, rec.cz);
            let got_id = got.as_ref().map(|s| s.structure_id.clone());
            if got_id != rec.structure {
                mismatches.push(format!(
                    "end seed={seed} ({},{}): structure actual={got_id:?} expected={:?}",
                    rec.cx, rec.cz, rec.structure
                ));
                continue;
            }
            if let Some(start) = got {
                let got_boxes: Vec<[i32; 6]> = start
                    .pieces
                    .iter()
                    .map(|p| {
                        let bb = p.bounding_box();
                        [bb.min_x, bb.min_y, bb.min_z, bb.max_x, bb.max_y, bb.max_z]
                    })
                    .collect();
                checked_pieces += rec.pieces.len();
                if got_boxes != rec.pieces {
                    let first_diff = (0..got_boxes.len().max(rec.pieces.len()))
                        .find(|&i| got_boxes.get(i) != rec.pieces.get(i))
                        .map(|i| format!("first diff @ piece {i}: actual={:?} expected={:?}", got_boxes.get(i), rec.pieces.get(i)))
                        .unwrap_or_default();
                    mismatches.push(format!(
                        "end seed={seed} ({},{}) {}: pieces actual_len={} expected_len={} ({first_diff})",
                        rec.cx,
                        rec.cz,
                        start.structure_id,
                        got_boxes.len(),
                        rec.pieces.len()
                    ));
                }
            }
        }
    }

    eprintln!(
        "multidim_structure_golden: checked {checked_starts} starts ({checked_pieces} pieces), mismatches={}",
        mismatches.len()
    );
    assert!(
        mismatches.is_empty(),
        "Vanilla 26.3 Nether/End structure parity mismatches:\n{}",
        mismatches.join("\n")
    );
}

struct LeCursor<'a>(&'a [u8]);

impl<'a> LeCursor<'a> {
    fn u16(&mut self) -> u16 {
        let v = u16::from_le_bytes([self.0[0], self.0[1]]);
        self.0 = &self.0[2..];
        v
    }
    fn u32(&mut self) -> u32 {
        let v = u32::from_le_bytes([self.0[0], self.0[1], self.0[2], self.0[3]]);
        self.0 = &self.0[4..];
        v
    }
    fn i32(&mut self) -> i32 {
        self.u32() as i32
    }
    fn i64(&mut self) -> i64 {
        let v = i64::from_le_bytes(self.0[..8].try_into().unwrap());
        self.0 = &self.0[8..];
        v
    }
    fn string(&mut self) -> String {
        let n = self.u16() as usize;
        let s = std::str::from_utf8(&self.0[..n]).unwrap().to_owned();
        self.0 = &self.0[n..];
        s
    }
}

/// Resolve a block state string to its canonical vanilla 26.3 state ID via `rine_data`.
/// Vanilla 26.3 MCA omits default properties (e.g. `minecraft:lava` == `minecraft:lava[level=0]`),
/// so comparing via `rine_data` state IDs compares exact block + every property value.
fn canonical_state_id(blocks: &rine_data::blocks::Blocks, s: &str) -> u16 {
    if let Some((name, rest)) = s.split_once('[') {
        let mut id = blocks.default_state(name);
        let inner = rest.trim_end_matches(']');
        for kv in inner.split(',').filter(|p| !p.is_empty()) {
            if let Some((k, v)) = kv.split_once('=') {
                if let Some(next) = blocks.with_prop(id, k, v) {
                    id = next;
                }
            }
        }
        id
    } else {
        blocks.default_state(s)
    }
}

#[test]
fn nether_and_end_full_decoration_and_structures_match_vanilla_26_3() {
    let blocks_data = &rine_data::init().blocks;
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/multidim_full_golden.bin");
    let data = std::fs::read(&path).expect("tests/multidim_full_golden.bin present");
    let mut cur = LeCursor(&data);
    let magic = cur.u32();
    assert_eq!(magic, 0x4D44_4647, "bad magic in multidim_full_golden.bin");
    let seed = cur.i64();
    let dim_count = cur.u32() as usize;

    let mut total_blocks = 0usize;
    let mut failures = Vec::new();

    for _ in 0..dim_count {
        let dim_name = cur.string();
        let min_y = cur.i32();
        let height = cur.i32();
        let chunk_count = cur.u32() as usize;

        let ow = match dim_name.as_str() {
            "nether" => Overworld::nether(seed),
            "end" => Overworld::the_end(seed),
            other => panic!("unknown dim {other}"),
        };
        let pipe = Pipeline::vanilla(Arc::new(ow)).expect("vanilla pipeline");

        for _ in 0..chunk_count {
            let cx = cur.i32();
            let cz = cur.i32();
            let pal_len = cur.u32() as usize;
            let exp_pal_str: Vec<String> = (0..pal_len).map(|_| cur.string()).collect();
            let exp_pal_id: Vec<u16> = exp_pal_str.iter().map(|s| canonical_state_id(blocks_data, s)).collect();
            let n_blocks = (height as usize) * 256;
            let exp_blocks: Vec<u16> = (0..n_blocks).map(|_| cur.u16()).collect();

            let got = pipe.full_chunk(cx, cz);
            assert_eq!(got.blocks.min_y, min_y);
            assert_eq!(got.blocks.height, height);
            let got_pal_id: Vec<u16> = got.blocks.palette.iter().map(|s| canonical_state_id(blocks_data, s)).collect();

            let mut state_diffs = 0usize;
            let mut block_diffs = 0usize;
            let mut sample_diffs = Vec::new();
            let mut pair_counts: std::collections::HashMap<(String, String), usize> = std::collections::HashMap::new();

            for i in 0..n_blocks {
                let ei = exp_blocks[i] as usize;
                let gi = got.blocks.blocks[i] as usize;
                if exp_pal_id[ei] != got_pal_id[gi] {
                    state_diffs += 1;
                    let es = &exp_pal_str[ei];
                    let gs = &got.blocks.palette[gi];
                    let eb = es.split('[').next().unwrap_or(es);
                    let gb = gs.split('[').next().unwrap_or(gs);
                    if eb != gb {
                        block_diffs += 1;
                        *pair_counts.entry((eb.to_owned(), gb.to_owned())).or_insert(0) += 1;
                    }
                    if sample_diffs.len() < 8 {
                        let y = (i / 256) as i32 + min_y;
                        let z = ((i % 256) / 16) as i32;
                        let x = (i % 16) as i32;
                        sample_diffs.push(format!("({},{},{}): exp={es} got={gs}", cx * 16 + x, y, cz * 16 + z));
                    }
                }
            }
            total_blocks += n_blocks;
            let mut top_pairs: Vec<_> = pair_counts.into_iter().collect();
            top_pairs.sort_by(|a, b| b.1.cmp(&a.1));
            top_pairs.truncate(10);
            eprintln!(
                "full_golden {dim_name} ({cx},{cz}): state_diffs={state_diffs} block_diffs={block_diffs} top={top_pairs:?}"
            );
            if state_diffs > 0 {
                failures.push(format!(
                    "{dim_name} ({cx},{cz}): state_diffs={state_diffs} block_diffs={block_diffs} top={top_pairs:?} samples=[{}]",
                    sample_diffs.join("; ")
                ));
            }
        }
    }
    assert!(cur.0.is_empty(), "trailing {} bytes in multidim_full_golden.bin", cur.0.len());
    assert!(
        failures.is_empty(),
        "Vanilla 26.3 Nether/End full decoration+structure mismatches ({total_blocks} blocks checked):\n{}",
        failures.join("\n")
    );
}
