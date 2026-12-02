use super::*;
use crate::chunk::{Chunk, ChunkPos, MAX_Y, MIN_Y};

fn nibble(arr: &[u8; 2048], i: usize) -> u8 {
    let b = arr[i >> 1];
    if i & 1 == 0 {
        b & 15
    } else {
        b >> 4
    }
}

fn get_sky(c: &Chunk, x: usize, y: i32, z: usize) -> u8 {
    let sy = ((y - MIN_Y) >> 4) as usize;
    let ly = ((y - MIN_Y) & 15) as usize;
    c.sections[sy].sky.as_ref().map_or(0, |a| nibble(a, (ly << 8) | (z << 4) | x))
}

fn get_blk(c: &Chunk, x: usize, y: i32, z: usize) -> u8 {
    let sy = ((y - MIN_Y) >> 4) as usize;
    let ly = ((y - MIN_Y) & 15) as usize;
    c.sections[sy].block_light.as_ref().map_or(0, |a| nibble(a, (ly << 8) | (z << 4) | x))
}

#[test]
fn empty_chunk_is_full_sky() {
    rine_data::init();
    let mut chunk = Chunk::new(ChunkPos::new(0, 0));
    light_chunk(&mut chunk);
    assert!(!chunk.light_complete);
    for s in &chunk.sections {
        let sky = s.sky.as_ref().expect("sky present");
        assert!(sky.iter().all(|&b| b == 0xFF));
        assert!(s.block_light.is_none());
    }
}

#[test]
fn glowstone_block_light_spreads() {
    rine_data::init();
    let glow = rine_data::get().blocks.default_state("glowstone");
    let mut chunk = Chunk::new(ChunkPos::new(0, 0));
    chunk.set(8, 50, 8, glow);
    light_chunk(&mut chunk);
    assert_eq!(get_blk(&chunk, 8, 50, 8), 15);
    assert_eq!(get_blk(&chunk, 9, 50, 8), 14);
    assert_eq!(get_blk(&chunk, 10, 50, 8), 13);
}

fn ref_spread(light: &mut [u8], absorb: &[u8], occ: &[u8], queue: &mut Vec<u32>, top_row: usize) {
    let mut head = 0;
    while head < queue.len() {
        let g = queue[head] as usize;
        head += 1;
        let l = light[g];
        if l <= 1 {
            continue;
        }
        let x = g & 15;
        let z = (g >> 4) & 15;
        let y = g >> 8;
        let mut try_nb = |nb: usize, db: u8, ob: u8| {
            if (occ[g] & db) != 0 || (occ[nb] & ob) != 0 {
                return;
            }
            let cost = absorb[nb].max(1);
            if l > cost {
                let nl = l - cost;
                if nl > light[nb] {
                    light[nb] = nl;
                    queue.push(nb as u32);
                }
            }
        };
        if x > 0 { try_nb(g - 1, OCC_WEST, OCC_EAST); }
        if x < 15 { try_nb(g + 1, OCC_EAST, OCC_WEST); }
        if z > 0 { try_nb(g - 16, OCC_NORTH, OCC_SOUTH); }
        if z < 15 { try_nb(g + 16, OCC_SOUTH, OCC_NORTH); }
        if y > 0 { try_nb(g - 256, OCC_DOWN, OCC_UP); }
        if y < top_row { try_nb(g + 256, OCC_UP, OCC_DOWN); }
    }
    queue.clear();
}

/// Naive reference implementation matching vanilla `ChunkSkyLightSources` + `SkyLightEngine` + `BlockLightEngine`.
fn light_chunk_ref(chunk: &mut Chunk) {
    let lut = light_lut();
    let mut emit = vec![0u8; VOL];
    let mut absorb = vec![0u8; VOL];
    let mut occ = vec![0u8; VOL];
    for (sy, s) in chunk.sections.iter().enumerate() {
        let base = sy * SECTION_CELLS;
        for i in 0..SECTION_CELLS {
            let v = lut[s.get(i) as usize];
            absorb[base + i] = (v & 0x0F) as u8;
            emit[base + i] = ((v >> 4) & 0x0F) as u8;
            occ[base + i] = (v >> 8) as u8;
        }
    }
    let mut sky = vec![0u8; VOL];
    let top_row = SECTIONS * 16 - 1;
    let mut queue = Vec::new();
    for z in 0..16 {
        for x in 0..16 {
            let mut open = true;
            for row in (0..=top_row).rev() {
                let g = row * 256 + z * 16 + x;
                if open {
                    if absorb[g] != 0 || (occ[g] & OCC_UP) != 0 {
                        open = false;
                        if row == top_row && (occ[g] & OCC_UP) == 0 {
                            let cost = absorb[g].max(1);
                            if 15 > cost {
                                sky[g] = 15 - cost;
                                queue.push(g as u32);
                            }
                        }
                    } else {
                        sky[g] = 15;
                        if (occ[g] & OCC_DOWN) != 0 {
                            open = false;
                        }
                    }
                }
            }
        }
    }
    for g in 0..VOL {
        if sky[g] == 15 {
            queue.push(g as u32);
        }
    }
    ref_spread(&mut sky, &absorb, &occ, &mut queue, top_row);

    let mut block = vec![0u8; VOL];
    for g in 0..VOL {
        if emit[g] > 0 {
            block[g] = emit[g];
            queue.push(g as u32);
        }
    }
    ref_spread(&mut block, &absorb, &occ, &mut queue, top_row);
    for (sy, s) in chunk.sections.iter_mut().enumerate() {
        let base = sy * SECTION_CELLS;
        s.sky = pack_nibbles(&sky[base..base + SECTION_CELLS]);
        s.block_light = pack_nibbles(&block[base..base + SECTION_CELLS]);
    }
}

#[test]
fn optimized_light_matches_reference_across_generated_and_edge_chunks() {
    rine_data::init();
    let glow = rine_data::get().blocks.default_state("glowstone");
    let mut edge = Chunk::new(ChunkPos::new(0, 0));
    edge.set(8, MIN_Y + 4 * 16 + 15, 8, glow);
    let mut edge_ref = edge.clone();
    light_chunk(&mut edge);
    light_chunk_ref(&mut edge_ref);
    for sy in 0..SECTIONS {
        assert_eq!(edge.sections[sy].sky, edge_ref.sections[sy].sky, "edge sky {sy}");
        assert_eq!(edge.sections[sy].block_light, edge_ref.sections[sy].block_light, "edge block {sy}");
    }

    let g = crate::gen::Generator::with_options(2024, true);
    for &(cx, cz) in &[(0, 0), (1, 0), (0, 1), (-3, 5), (7, -4)] {
        let mut c = g.generate(ChunkPos::new(cx, cz));
        c.set(4, 70, 4, glow);
        let mut c_ref = c.clone();
        light_chunk(&mut c);
        light_chunk_ref(&mut c_ref);
        for sy in 0..SECTIONS {
            assert_eq!(c.sections[sy].sky, c_ref.sections[sy].sky, "gen ({cx},{cz}) sky {sy}");
            assert_eq!(c.sections[sy].block_light, c_ref.sections[sy].block_light, "gen ({cx},{cz}) block {sy}");
        }
    }
}

#[test]
fn sparse_emitters_and_sky_cutoff_match_reference_at_section_boundaries() {
    rine_data::init();
    let blocks = &rine_data::get().blocks;
    let stone = blocks.default_state("stone");
    let glass = blocks.default_state("glass");
    let glow = blocks.default_state("glowstone");
    let water = blocks.default_state("water");
    let leaves = blocks.default_state("oak_leaves");
    let slab_bottom = blocks.parse_state("minecraft:oak_slab[type=bottom]").unwrap();
    let slab_top = blocks.parse_state("minecraft:oak_slab[type=top]").unwrap();

    let assert_matches = |label: &str, mut c: Chunk| {
        let mut c_ref = c.clone();
        light_chunk(&mut c);
        light_chunk_ref(&mut c_ref);
        for sy in 0..SECTIONS {
            assert_eq!(c.sections[sy].sky, c_ref.sections[sy].sky, "{label} sky {sy}");
            assert_eq!(c.sections[sy].block_light, c_ref.sections[sy].block_light, "{label} block {sy}");
        }
    };

    // 1. Solid opaque roof at y=0 of section 4.
    let mut roof = Chunk::new(ChunkPos::new(2, 2));
    for x in 0..16 {
        for z in 0..16 {
            roof.set(x, MIN_Y + 4 * 16, z, stone);
        }
    }
    assert_matches("opaque_roof", roof);

    // 2. Full ocean / leaf canopy layer (must attenuate downward into air below, not stay 14 forever).
    let mut canopy = Chunk::new(ChunkPos::new(2, 3));
    for x in 0..16 {
        for z in 0..16 {
            canopy.set(x, 80, z, leaves);
        }
    }
    assert_matches("full_canopy", canopy.clone());
    light_chunk(&mut canopy);
    assert_eq!(get_sky(&canopy, 8, 81, 8), 15);
    assert_eq!(get_sky(&canopy, 8, 80, 8), 14);
    assert_eq!(get_sky(&canopy, 8, 79, 8), 13);
    assert_eq!(get_sky(&canopy, 8, 66, 8), 0);

    // 3. Water layer at MAX_Y (virtual sky at Y=320 must illuminate Y=319 to 14).
    let mut top_water = Chunk::new(ChunkPos::new(2, 4));
    for x in 0..16 {
        for z in 0..16 {
            top_water.set(x, MAX_Y, z, water);
        }
    }
    assert_matches("top_world_water", top_water.clone());
    light_chunk(&mut top_water);
    assert_eq!(get_sky(&top_water, 8, MAX_Y, 8), 14);
    assert_eq!(get_sky(&top_water, 8, MAX_Y - 1, 8), 13);

    // 4. Bottom slab roof at section boundary y=0 (slab itself gets sky 15, air below gets 0).
    let mut slab_roof = Chunk::new(ChunkPos::new(2, 5));
    for x in 0..16 {
        for z in 0..16 {
            slab_roof.set(x, MIN_Y + 6 * 16, z, slab_bottom);
        }
    }
    assert_matches("bottom_slab_roof", slab_roof.clone());
    light_chunk(&mut slab_roof);
    assert_eq!(get_sky(&slab_roof, 8, MIN_Y + 6 * 16, 8), 15);
    assert_eq!(get_sky(&slab_roof, 8, MIN_Y + 6 * 16 - 1, 8), 0);

    // 5. Top slab roof (slab itself gets sky 0 from above, blocks skylight).
    let mut top_slab_roof = Chunk::new(ChunkPos::new(2, 6));
    for x in 0..16 {
        for z in 0..16 {
            top_slab_roof.set(x, 70, z, slab_top);
        }
    }
    assert_matches("top_slab_roof", top_slab_roof.clone());
    light_chunk(&mut top_slab_roof);
    assert_eq!(get_sky(&top_slab_roof, 8, 71, 8), 15);
    assert_eq!(get_sky(&top_slab_roof, 8, 70, 8), 0);
    assert_eq!(get_sky(&top_slab_roof, 8, 69, 8), 0);

    // 6. All-transparent non-air glass section.
    let mut transparent = Chunk::new(ChunkPos::new(3, 3));
    transparent.set(4, MIN_Y + 5 * 16 + 7, 9, glass);
    assert_matches("all_transparent", transparent);

    // 7. Emitters at section boundaries + uniform glowstone section.
    let mut bounds = Chunk::new(ChunkPos::new(4, 4));
    for &(x, y, z) in &[(0, MIN_Y, 0), (15, MIN_Y + 14, 15), (8, MIN_Y + 15, 8), (8, MIN_Y + 16, 8), (1, MIN_Y + 30, 1), (2, MIN_Y + 31, 2)] {
        bounds.set(x, y, z, glow);
    }
    assert_matches("section_boundary_emitters", bounds);

    let mut uniform_glow = Chunk::new(ChunkPos::new(5, 5));
    uniform_glow.sections[6] = Section {
        non_air: 4096,
        fluids: 0,
        ticking: 0,
        single: glow,
        blocks: None,
        biomes: [0; 64],
        sky: None,
        block_light: None,
    };
    assert_matches("uniform_glow_section", uniform_glow);
}

#[test]
fn missing_neighbor_does_not_leak_sky_light_into_underground_cave() {
    rine_data::init();
    let stone = rine_data::get().blocks.default_state("stone");
    let mut center = Chunk::new(ChunkPos::new(0, 0));
    let mut east = Chunk::new(ChunkPos::new(1, 0));
    // Solid roof over both chunks at y=80 -> dark underground cave at y=40.
    for x in 0..16 {
        for z in 0..16 {
            center.set(x, 80, z, stone);
            east.set(x, 80, z, stone);
        }
    }
    // Only east neighbor is present; west/north/south/diagonals are None.
    let mut nbs: [Option<&Chunk>; 8] = [None; 8];
    nbs[4] = Some(&east);
    light_chunk_with_neighbors(&mut center, &nbs);
    assert!(!center.light_complete, "incomplete neighbor set must not mark light_complete");
    // Missing west neighbor must NOT inject fake sky=15 into the underground cave at x=0, y=40.
    assert_eq!(get_sky(&center, 0, 40, 8), 0);
    assert_eq!(get_sky(&center, 15, 40, 8), 0);
}

#[test]
fn cross_chunk_cave_skylight_and_block_light_match_vanilla() {
    rine_data::init();
    let blocks = &rine_data::get().blocks;
    let glow = blocks.default_state("glowstone");
    let stone = blocks.default_state("stone");

    let mut c00 = Chunk::new(ChunkPos::new(0, 0));
    let mut c10 = Chunk::new(ChunkPos::new(1, 0));
    let c01 = Chunk::new(ChunkPos::new(0, 1));
    let mut c11 = Chunk::new(ChunkPos::new(1, 1));

    // Cave roof at y=80 covering (0,0) completely, while (1,0) has an open skylight shaft at x=0..16.
    c00.set(15, 70, 15, glow);
    for x in 0..16 {
        for z in 0..16 {
            c00.set(x, 80, z, stone);
        }
    }

    // Neighbors of (1, 0): (0, 0) is offset (-1, 0) => index 3 in NB_OFFSETS.
    let mut nb_10: [Option<&Chunk>; 8] = [None; 8];
    nb_10[3] = Some(&c00);
    light_chunk_with_neighbors(&mut c10, &nb_10);
    assert_eq!(get_blk(&c10, 0, 70, 15), 14);
    assert_eq!(get_blk(&c10, 12, 70, 15), 2);
    assert_eq!(get_blk(&c10, 13, 70, 15), 1);

    // Diagonal corner (1, 1): (0, 0) is offset (-1, -1) => index 0 in NB_OFFSETS.
    let mut nb_11: [Option<&Chunk>; 8] = [None; 8];
    nb_11[0] = Some(&c00);
    nb_11[1] = Some(&c10);
    nb_11[3] = Some(&c01);
    light_chunk_with_neighbors(&mut c11, &nb_11);
    assert_eq!(get_blk(&c11, 0, 70, 0), 13);

    // Overhang cave in (0, 0): (1, 0) has open sky at (0, 79, 8) (index 4 -> +1,0),
    // so (0, 0) under the cave roof receives smooth sky gradient 14, 13, ..., 1 across the chunk border.
    let mut nb_00: [Option<&Chunk>; 8] = [None; 8];
    nb_00[4] = Some(&c10);
    light_chunk_with_neighbors(&mut c00, &nb_00);
    assert_eq!(get_sky(&c00, 15, 79, 8), 14);
    assert_eq!(get_sky(&c00, 14, 79, 8), 13);
    assert_eq!(get_sky(&c00, 2, 79, 8), 1);
    assert_eq!(get_sky(&c00, 1, 79, 8), 0);

    // Remove the glowstone -> relighting leaves zero ghost light.
    c00.set(15, 70, 15, 0);
    let mut nb_10_after: [Option<&Chunk>; 8] = [None; 8];
    nb_10_after[3] = Some(&c00);
    light_chunk_with_neighbors(&mut c10, &nb_10_after);
    assert_eq!(get_blk(&c10, 0, 70, 15), 0);
}

#[test]
fn cross_chunk_neighbors_none_matches_single_chunk() {
    rine_data::init();
    let g = crate::gen::Generator::with_options(4242, true);
    let mut c1 = g.generate(ChunkPos::new(0, 0));
    let mut c2 = c1.clone();
    light_chunk(&mut c1);
    light_chunk_with_neighbors(&mut c2, &[None; 8]);
    for sy in 0..SECTIONS {
        assert_eq!(c1.sections[sy].sky, c2.sections[sy].sky, "none sky {sy}");
        assert_eq!(c1.sections[sy].block_light, c2.sections[sy].block_light, "none block {sy}");
    }
}

#[test]
fn block_light_extreme_sections_below_and_above() {
    rine_data::init();
    let glow = rine_data::get().blocks.default_state("glowstone");
    let mut c = Chunk::new(ChunkPos::new(0, 0));
    c.set(8, MIN_Y, 8, glow);
    c.set(4, MAX_Y, 6, glow);
    light_chunk(&mut c);

    let below = c.block_light_below.as_ref().expect("sy=-1 block light must be populated");
    assert_eq!(nibble(below, (15 << 8) | (8 << 4) | 8), 14);
    assert_eq!(nibble(below, (15 << 8) | (8 << 4) | 9), 13);
    assert_eq!(nibble(below, (14 << 8) | (8 << 4) | 8), 13);
    assert_eq!(nibble(below, (2 << 8) | (8 << 4) | 8), 1);
    assert_eq!(nibble(below, (1 << 8) | (8 << 4) | 8), 0);

    let above = c.block_light_above.as_ref().expect("sy=n_sec block light must be populated");
    assert_eq!(nibble(above, (0 << 8) | (6 << 4) | 4), 14);
    assert_eq!(nibble(above, (0 << 8) | (6 << 4) | 5), 13);
    assert_eq!(nibble(above, (1 << 8) | (6 << 4) | 4), 13);
    assert_eq!(nibble(above, (13 << 8) | (6 << 4) | 4), 1);
    assert_eq!(nibble(above, (14 << 8) | (6 << 4) | 4), 0);

    // Cross-chunk halo: glowstone at (15, MIN_Y, 8) in chunk (0,0) illuminates sy=-1 in neighbor (1,0).
    let mut c0 = Chunk::new(ChunkPos::new(0, 0));
    c0.set(15, MIN_Y, 8, glow);
    let mut c1 = Chunk::new(ChunkPos::new(1, 0));
    let mut nbs: [Option<&Chunk>; 8] = [None; 8];
    nbs[3] = Some(&c0);
    light_chunk_with_neighbors(&mut c1, &nbs);
    let nb_below = c1.block_light_below.as_ref().expect("neighbor extreme below light");
    assert_eq!(nibble(nb_below, (15 << 8) | (8 << 4) | 0), 13);
    assert!(c1.block_light_above.is_none());
}

#[test]
fn chunk_sky_light_sources_incremental_update_matches_fill_from() {
    rine_data::init();
    let blocks = &rine_data::get().blocks;
    let stone = blocks.default_state("stone");
    let slab_bottom = blocks.parse_state("minecraft:oak_slab[type=bottom]").unwrap();
    let slab_top = blocks.parse_state("minecraft:oak_slab[type=top]").unwrap();
    let leaves = blocks.default_state("oak_leaves");

    let mut chunk = Chunk::new(ChunkPos::new(0, 0));
    for x in 0..16 {
        for z in 0..16 {
            chunk.set(x, 64, z, stone);
        }
    }
    let mut inc = ChunkSkyLightSources::new(chunk.min_y());
    inc.fill_from(&chunk);
    assert_eq!(inc.get_lowest_source_y(8, 8), 65);
    assert_eq!(inc.get_highest_lowest_source_y(), 65);

    let check_eq = |c: &Chunk, inc: &ChunkSkyLightSources, label: &str| {
        let mut full = ChunkSkyLightSources::new(c.min_y());
        full.fill_from(c);
        assert_eq!(inc.raw(), full.raw(), "ChunkSkyLightSources mismatch after {label}");
    };

    // Place block high above terrain.
    chunk.set(8, 200, 8, stone);
    assert!(inc.update(&chunk, 8, 200, 8));
    assert_eq!(inc.get_lowest_source_y(8, 8), 201);
    check_eq(&chunk, &inc, "place stone at y=200");

    // Place block below current lowest source -> no change.
    chunk.set(8, 120, 8, leaves);
    assert!(!inc.update(&chunk, 8, 120, 8));
    assert_eq!(inc.get_lowest_source_y(8, 8), 201);
    check_eq(&chunk, &inc, "place leaves below roof at y=120");

    // Remove high stone -> drops down to leaves at y=120 (lowest source = 121).
    chunk.set(8, 200, 8, 0);
    assert!(inc.update(&chunk, 8, 200, 8));
    assert_eq!(inc.get_lowest_source_y(8, 8), 121);
    check_eq(&chunk, &inc, "remove stone at y=200");

    // Bottom slab at y=220: lowest source is y=220 itself (OCC_DOWN blocks 220->219).
    chunk.set(8, 220, 8, slab_bottom);
    assert!(inc.update(&chunk, 8, 220, 8));
    assert_eq!(inc.get_lowest_source_y(8, 8), 220);
    check_eq(&chunk, &inc, "place bottom slab at y=220");

    // Top slab at y=240: lowest source is y=241 (OCC_UP blocks 241->240).
    chunk.set(8, 240, 8, slab_top);
    assert!(inc.update(&chunk, 8, 240, 8));
    assert_eq!(inc.get_lowest_source_y(8, 8), 241);
    check_eq(&chunk, &inc, "place top slab at y=240");

    // Verify chunk cache + light_chunk matches reference after incremental update.
    chunk.sky_light_sources = *inc.raw();
    chunk.sky_sources_version = chunk.version;
    let mut c_ref = chunk.clone();
    light_chunk(&mut chunk);
    light_chunk_ref(&mut c_ref);
    for sy in 0..SECTIONS {
        assert_eq!(chunk.sections[sy].sky, c_ref.sections[sy].sky, "sky mismatch at sy={sy}");
    }
}

#[test]
fn uses_shape_for_light_occlusion_audit_matches_vanilla_26_3() {
    rine_data::init();
    let blocks = &rine_data::get().blocks;

    // Dynamic state overrides: PistonBaseBlock (EXTENDED) and SlabBlock (TYPE != DOUBLE).
    let piston_retracted = blocks.parse_state("minecraft:piston[extended=false,facing=up]").unwrap();
    let piston_extended = blocks.parse_state("minecraft:piston[extended=true,facing=up]").unwrap();
    assert!(!uses_shape_for_light_occlusion(piston_retracted));
    assert!(uses_shape_for_light_occlusion(piston_extended));
    // Extended piston facing up is a 12/16-high box at bottom -> ONLY bottom face (OCC_DOWN) is full!
    assert_eq!((state_light_props(piston_extended) >> 8) as u8, OCC_DOWN);

    let slab_double = blocks.parse_state("minecraft:oak_slab[type=double]").unwrap();
    let slab_bottom = blocks.parse_state("minecraft:oak_slab[type=bottom]").unwrap();
    let slab_top = blocks.parse_state("minecraft:oak_slab[type=top]").unwrap();
    assert!(!uses_shape_for_light_occlusion(slab_double));
    assert!(uses_shape_for_light_occlusion(slab_bottom));
    assert!(uses_shape_for_light_occlusion(slab_top));
    assert_eq!((state_light_props(slab_bottom) >> 8) as u8, OCC_DOWN);
    assert_eq!((state_light_props(slab_top) >> 8) as u8, OCC_UP);

    // 15/16, 13/16, 12/16 blocks must ONLY occlude OCC_DOWN (never side faces!).
    for name in [
        "minecraft:farmland",
        "minecraft:dirt_path",
        "minecraft:enchanting_table",
        "minecraft:end_portal_frame",
        "minecraft:daylight_detector",
        "minecraft:lectern",
        "minecraft:sculk_sensor",
        "minecraft:calibrated_sculk_sensor",
        "minecraft:sculk_shrieker",
        "minecraft:stonecutter",
        "minecraft:snow",
    ] {
        let sid = blocks.default_state(name);
        assert!(uses_shape_for_light_occlusion(sid), "{name} must use shape for light occlusion");
        assert_eq!(
            (state_light_props(sid) >> 8) as u8,
            OCC_DOWN,
            "{name} must only occlude OCC_DOWN, not partial side faces"
        );
    }

    // Shelf (26.3 ShelfBlock): facing=north has full back plate on south (z=13..16).
    let shelf_n = blocks.parse_state("minecraft:oak_shelf[facing=north]").unwrap();
    assert!(uses_shape_for_light_occlusion(shelf_n));
    assert_eq!((state_light_props(shelf_n) >> 8) as u8, OCC_SOUTH);

    // Straight stairs (bottom, facing=north): bottom + north faces full; outer_left: only bottom.
    let stairs_straight = blocks.parse_state("minecraft:oak_stairs[facing=north,half=bottom,shape=straight]").unwrap();
    let stairs_outer = blocks.parse_state("minecraft:oak_stairs[facing=north,half=bottom,shape=outer_left]").unwrap();
    assert_eq!((state_light_props(stairs_straight) >> 8) as u8, OCC_DOWN | OCC_NORTH);
    assert_eq!((state_light_props(stairs_outer) >> 8) as u8, OCC_DOWN);

    // Piston head facing north has full plate on north face.
    let phead_n = blocks.parse_state("minecraft:piston_head[facing=north]").unwrap();
    assert!(uses_shape_for_light_occlusion(phead_n));
    assert_eq!((state_light_props(phead_n) >> 8) as u8, OCC_NORTH);

    // Non-overriding blocks (composter, glass, stone) must return false.
    for name in ["minecraft:composter", "minecraft:glass", "minecraft:stone"] {
        let sid = blocks.default_state(name);
        assert!(!uses_shape_for_light_occlusion(sid), "{name} must not override useShapeForLightOcclusion");
    }
}

#[test]
#[ignore]
fn bench_cross_chunk_light() {
    use std::time::Instant;

    rine_data::init();
    let g = crate::gen::Generator::with_options(2024, true);
    let glow = rine_data::get().blocks.default_state("glowstone");
    let mut center = g.generate(ChunkPos::new(0, 0));
    center.set(15, 70, 8, glow);
    let nbs: [Chunk; 8] = std::array::from_fn(|i| {
        let (dx, dz) = NB_OFFSETS[i];
        g.generate(ChunkPos::new(dx, dz))
    });
    let nb_refs: [Option<&Chunk>; 8] = std::array::from_fn(|i| Some(&nbs[i]));

    light_chunk_with_neighbors(&mut center, &nb_refs);
    let t0 = Instant::now();
    for _ in 0..32 {
        light_chunk_with_neighbors(&mut center, &nb_refs);
    }
    let us = t0.elapsed().as_secs_f64() * 1e6 / 32.0;
    println!("CROSS_LIGHT_BENCH n=32 {us:.1}us/chunk");
}
