//! Vanilla 26.3 Nether biome placed-feature decoration (`NetherPlacements`, `NetherFeatures`,
//! `OrePlacements`, `HugeFungusFeature`, `DeltaFeature`, `SteppedColumnClusterFeature`,
//! `SingleBlockPillarFeature`, `ReplaceBlobsFeature`, `SpringFeature`, `ScatteredOreFeature`).

use crate::chunk::{Chunk, ChunkPos};
use rine_worldgen::feature::rng::WorldgenRng;

/// The 5 vanilla Nether biomes in `MultiNoiseBiomeSourceParameterList.Preset.NETHER` order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum NetherBiome {
    NetherWastes = 0,
    SoulSandValley = 1,
    CrimsonForest = 2,
    WarpedForest = 3,
    BasaltDeltas = 4,
}

impl NetherBiome {
    pub(super) const NAMES: [&'static str; 5] = [
        "minecraft:nether_wastes",
        "minecraft:soul_sand_valley",
        "minecraft:crimson_forest",
        "minecraft:warped_forest",
        "minecraft:basalt_deltas",
    ];

    /// `(temperature, humidity, offset_sq)` from `MultiNoiseBiomeSourceParameterList.Preset.NETHER`.
    const POINTS: [(f32, f32, f32); 5] = [
        (0.0, 0.0, 0.0),
        (0.0, -0.5, 0.0),
        (0.4, 0.0, 0.0),
        (0.0, 0.5, 0.375 * 0.375),
        (-0.5, 0.0, 0.175 * 0.175),
    ];

    #[inline]
    pub(super) fn from_climate(temp: f32, hum: f32) -> Self {
        let mut best = 0usize;
        let mut best_d = f32::INFINITY;
        for (i, &(pt, ph, off2)) in Self::POINTS.iter().enumerate() {
            let dt = temp - pt;
            let dh = hum - ph;
            let d = dt * dt + dh * dh + off2;
            if d < best_d {
                best_d = d;
                best = i;
            }
        }
        match best {
            0 => Self::NetherWastes,
            1 => Self::SoulSandValley,
            2 => Self::CrimsonForest,
            3 => Self::WarpedForest,
            _ => Self::BasaltDeltas,
        }
    }
}

pub(super) struct NetherIds {
    pub(super) air: u16,
    pub(super) bedrock: u16,
    pub(super) netherrack: u16,
    pub(super) lava: u16,
    pub(super) soul_sand: u16,
    pub(super) soul_soil: u16,
    pub(super) gravel: u16,
    pub(super) basalt: u16,
    pub(super) blackstone: u16,
    pub(super) crimson_nylium: u16,
    pub(super) warped_nylium: u16,
    pub(super) nether_wart_block: u16,
    pub(super) warped_wart_block: u16,
    pub(super) glowstone: u16,
    pub(super) magma_block: u16,
    pub(super) nether_quartz_ore: u16,
    pub(super) nether_gold_ore: u16,
    pub(super) ancient_debris: u16,
    pub(super) crimson_stem: u16,
    pub(super) warped_stem: u16,
    pub(super) shroomlight: u16,
    pub(super) crimson_roots: u16,
    pub(super) warped_roots: u16,
    pub(super) crimson_fungus: u16,
    pub(super) warped_fungus: u16,
    pub(super) nether_sprouts: u16,
    pub(super) brown_mushroom: u16,
    pub(super) red_mushroom: u16,
    pub(super) fire: u16,
    pub(super) soul_fire: u16,
    pub(super) weeping_vines_plant: u16,
    pub(super) weeping_vines_aged: [u16; 9],
    pub(super) twisting_vines_plant: u16,
    pub(super) twisting_vines_aged: [u16; 9],
}

const NETHER_HEIGHT: i32 = 128;
const NETHER_SEA_LEVEL: i32 = 32;

#[inline]
fn in_bounds(x: i32, y: i32, z: i32) -> bool {
    (0..16).contains(&x) && (0..16).contains(&z) && (1..NETHER_HEIGHT - 1).contains(&y)
}

#[inline]
fn biome_at_local(biomes: &[NetherBiome; 16], lx: i32, lz: i32) -> NetherBiome {
    biomes[((lz as usize) >> 2) * 4 + ((lx as usize) >> 2)]
}

#[inline]
fn has_biome(biomes: &[NetherBiome; 16], target: NetherBiome) -> bool {
    biomes.contains(&target)
}

#[inline]
fn biased_to_bottom(rng: &mut WorldgenRng, min: i32, max: i32) -> i32 {
    let inner = rng.next_int_bound((max - min + 1).max(1)) + 1;
    min + rng.next_int_bound(inner)
}

#[inline]
fn triangle(rng: &mut WorldgenRng, radius: i32) -> i32 {
    rng.next_int_bound(radius + 1) - rng.next_int_bound(radius + 1)
}

#[inline]
fn trapezoid(rng: &mut WorldgenRng, min: i32, max: i32, plateau: i32) -> i32 {
    let range = max - min;
    if range <= 0 {
        return min;
    }
    if plateau >= range {
        return rng.next_int_between(min, max);
    }
    let half = (range - plateau) / 2;
    let other = range - half;
    min + rng.next_int_between(0, other) + rng.next_int_between(0, half)
}

#[inline]
fn count_on_every_layer_ys(chunk: &Chunk, ids: &NetherIds, lx: i32, lz: i32, out: &mut [i32; 32]) -> usize {
    let mut n = 0usize;
    let mut in_air = false;
    for y in (1..NETHER_HEIGHT - 1).rev() {
        let st = chunk.get(lx, y, lz);
        let empty = st == ids.air || st == ids.lava;
        if !empty && in_air {
            if n < out.len() {
                out[n] = y + 1;
                n += 1;
            }
        }
        in_air = empty;
    }
    n
}

/// Runs Vanilla 26.3 Nether biome placed features in exact step order (steps 2, 4, 7, 9).
pub(super) fn decorate_chunk(chunk: &mut Chunk, pos: ChunkPos, seed: i64, ids: &NetherIds, biomes: &[NetherBiome; 16]) {
    let mut rng = WorldgenRng::new(0);
    let deco = rng.set_decoration_seed(seed, pos.x * 16, pos.z * 16);

    let has_wastes = has_biome(biomes, NetherBiome::NetherWastes);
    let has_ssv = has_biome(biomes, NetherBiome::SoulSandValley);
    let has_crimson = has_biome(biomes, NetherBiome::CrimsonForest);
    let has_warped = has_biome(biomes, NetherBiome::WarpedForest);
    let has_deltas = has_biome(biomes, NetherBiome::BasaltDeltas);

    // Step 2 (`local_modifications`): `basalt_pillar` in `soul_sand_valley`.
    if has_ssv {
        rng.set_feature_seed(deco, 0, 2);
        place_basalt_pillars(chunk, ids, biomes, &mut rng);
    }

    // Step 4 (`surface_structures`): `delta`, `small_basalt_columns`, `large_basalt_columns` in `basalt_deltas`.
    if has_deltas {
        rng.set_feature_seed(deco, 0, 4);
        place_deltas(chunk, ids, biomes, &mut rng);

        rng.set_feature_seed(deco, 1, 4);
        place_basalt_columns(chunk, ids, biomes, &mut rng, 4, 1, 1, 1, 4);

        rng.set_feature_seed(deco, 2, 4);
        place_basalt_columns(chunk, ids, biomes, &mut rng, 2, 2, 3, 5, 10);
    }

    // Step 7 (`underground_decoration`): blobs, springs, fires, glowstone, mushrooms, ores, ancient debris.
    let mut step7_idx = 0i32;
    let mut next_s7 = |rng: &mut WorldgenRng| {
        rng.set_feature_seed(deco, step7_idx, 7);
        step7_idx += 1;
    };

    if has_deltas {
        next_s7(&mut rng);
        place_replace_blobs(chunk, ids, biomes, &mut rng, NetherBiome::BasaltDeltas, 75, ids.netherrack, ids.basalt, 3, 7);
        next_s7(&mut rng);
        place_replace_blobs(chunk, ids, biomes, &mut rng, NetherBiome::BasaltDeltas, 25, ids.netherrack, ids.blackstone, 3, 7);
        next_s7(&mut rng);
        place_springs(chunk, ids, biomes, &mut rng, Some(NetherBiome::BasaltDeltas), 16, 4, 123, true, 4, 1, true);
    }
    if has_wastes || has_ssv || has_crimson || has_warped {
        next_s7(&mut rng);
        place_springs(chunk, ids, biomes, &mut rng, None, 8, 4, 123, false, 4, 1, false);
    }

    // `patch_fire` (all 5 biomes) & `patch_soul_fire` (all except `crimson_forest`).
    next_s7(&mut rng);
    place_fire_patches(chunk, ids, biomes, &mut rng, ids.fire, ids.netherrack, true);
    if has_wastes || has_ssv || has_warped || has_deltas {
        next_s7(&mut rng);
        place_fire_patches(chunk, ids, biomes, &mut rng, ids.soul_fire, ids.soul_soil, false);
    }

    // `glowstone_extra` (`BiasedToBottom(0, 9)`, y=4..123) + `glowstone` (`Count(10)`, y=0..127).
    next_s7(&mut rng);
    let extra_cnt = biased_to_bottom(&mut rng, 0, 9);
    place_glowstone_clusters(chunk, ids, &mut rng, extra_cnt, 4, 123);
    next_s7(&mut rng);
    place_glowstone_clusters(chunk, ids, &mut rng, 10, 1, 126);

    // `brown_mushroom_nether` & `red_mushroom_nether` (`nether_wastes` & `basalt_deltas`).
    if has_wastes || has_deltas {
        next_s7(&mut rng);
        place_nether_mushrooms(chunk, ids, biomes, &mut rng, ids.brown_mushroom);
        next_s7(&mut rng);
        place_nether_mushrooms(chunk, ids, biomes, &mut rng, ids.red_mushroom);
    }

    // `patch_crimson_roots` (`soul_sand_valley`).
    if has_ssv {
        next_s7(&mut rng);
        place_ssv_crimson_roots(chunk, ids, biomes, &mut rng);
    }

    // `ore_magma` (4x, y=27..36, size=33).
    next_s7(&mut rng);
    place_ore_veins(chunk, ids, biomes, &mut rng, None, ids.magma_block, 4, 27, 36, 33);

    // `spring_closed` (16x non-deltas) / `spring_closed_double` (32x deltas), y=10..117.
    if has_wastes || has_ssv || has_crimson || has_warped {
        next_s7(&mut rng);
        place_springs(chunk, ids, biomes, &mut rng, None, 16, 10, 117, false, 5, 0, false);
    }
    if has_deltas {
        next_s7(&mut rng);
        place_springs(chunk, ids, biomes, &mut rng, Some(NetherBiome::BasaltDeltas), 32, 10, 117, false, 5, 0, false);
    }

    // `ore_soul_sand` (`soul_sand_valley`: 12x, y=0..31, size=12).
    if has_ssv {
        next_s7(&mut rng);
        place_ore_veins(chunk, ids, biomes, &mut rng, Some(NetherBiome::SoulSandValley), ids.soul_sand, 12, 1, 31, 12);
    }

    // `ore_gravel_nether` (2x, y=5..41, size=33) & `ore_blackstone` (2x, y=5..31, size=33) in non-deltas.
    if has_wastes || has_ssv || has_crimson || has_warped {
        next_s7(&mut rng);
        place_ore_veins(chunk, ids, biomes, &mut rng, None, ids.gravel, 2, 5, 41, 33);
        next_s7(&mut rng);
        place_ore_veins(chunk, ids, biomes, &mut rng, None, ids.blackstone, 2, 5, 31, 33);
    }

    // Gold & quartz ores (2x density in `basalt_deltas`).
    if has_deltas {
        next_s7(&mut rng);
        place_ore_veins(chunk, ids, biomes, &mut rng, Some(NetherBiome::BasaltDeltas), ids.nether_gold_ore, 20, 10, 117, 10);
        next_s7(&mut rng);
        place_ore_veins(chunk, ids, biomes, &mut rng, Some(NetherBiome::BasaltDeltas), ids.nether_quartz_ore, 32, 10, 117, 14);
    }
    if has_wastes || has_ssv || has_crimson || has_warped {
        next_s7(&mut rng);
        place_ore_veins(chunk, ids, biomes, &mut rng, None, ids.nether_gold_ore, 10, 10, 117, 10);
        next_s7(&mut rng);
        place_ore_veins(chunk, ids, biomes, &mut rng, None, ids.nether_quartz_ore, 16, 10, 117, 14);
    }

    // `ore_ancient_debris_large` (trapezoid 8..24, size=3, discard_on_air=1.0) + `ore_debris_small` (uniform 8..119, size=2, discard_on_air=1.0).
    next_s7(&mut rng);
    {
        let ox = rng.next_int_bound(16);
        let oz = rng.next_int_bound(16);
        let oy = trapezoid(&mut rng, 8, 24, 0);
        place_scattered_ancient_debris(chunk, ids, &mut rng, ox, oy, oz, 3);
    }
    next_s7(&mut rng);
    {
        let ox = rng.next_int_bound(16);
        let oz = rng.next_int_bound(16);
        let oy = rng.next_int_between(8, 119);
        place_scattered_ancient_debris(chunk, ids, &mut rng, ox, oy, oz, 2);
    }

    // Step 9 (`vegetal_decoration`): weeping vines, twisting vines, huge fungi, forest vegetation, sprouts.
    if has_crimson {
        rng.set_feature_seed(deco, 0, 9);
        place_weeping_vines(chunk, ids, biomes, &mut rng);

        rng.set_feature_seed(deco, 1, 9);
        place_huge_fungi(chunk, ids, biomes, &mut rng, NetherBiome::CrimsonForest, true);

        rng.set_feature_seed(deco, 2, 9);
        place_forest_vegetation(chunk, ids, biomes, &mut rng, NetherBiome::CrimsonForest, 6, true);
    }
    if has_warped {
        rng.set_feature_seed(deco, 3, 9);
        place_huge_fungi(chunk, ids, biomes, &mut rng, NetherBiome::WarpedForest, false);

        rng.set_feature_seed(deco, 4, 9);
        place_forest_vegetation(chunk, ids, biomes, &mut rng, NetherBiome::WarpedForest, 5, false);

        rng.set_feature_seed(deco, 5, 9);
        place_nether_sprouts(chunk, ids, biomes, &mut rng);

        rng.set_feature_seed(deco, 6, 9);
        place_twisting_vines(chunk, ids, biomes, &mut rng);
    }
}

/// Vanilla `SingleBlockPillarFeature` + `ProjectedRandomPatchySquare` (`minecraft:basalt_pillar`).
fn place_basalt_pillars(chunk: &mut Chunk, ids: &NetherIds, biomes: &[NetherBiome; 16], rng: &mut WorldgenRng) {
    for _ in 0..10 {
        let ox = rng.next_int_bound(16);
        let oz = rng.next_int_bound(16);
        let oy = rng.next_int_between(1, NETHER_HEIGHT - 2);
        if biome_at_local(biomes, ox, oz) != NetherBiome::SoulSandValley {
            continue;
        }
        if chunk.get(ox, oy, oz) != ids.air || chunk.get(ox, oy + 1, oz) == ids.air {
            continue;
        }
        // Main center column going down (chance = 1.0) until non-air.
        let mut y = oy;
        let mut base_y = oy;
        while y > 1 && chunk.get(ox, y, oz) == ids.air {
            chunk.set_raw(ox, y, oz, ids.basalt);
            base_y = y;
            y -= 1;
        }
        // Base cap: 50% adjacent basalt + projected patchy square radius 3.
        for &(dx, dz) in &[(1, 0), (-1, 0), (0, 1), (0, -1)] {
            if rng.next_int_bound(2) == 0 && in_bounds(ox + dx, base_y, oz + dz) && chunk.get(ox + dx, base_y, oz + dz) == ids.air {
                chunk.set_raw(ox + dx, base_y, oz + dz, ids.basalt);
            }
        }
        for dz in -3..=3i32 {
            for dx in -3..=3i32 {
                if dx.abs() == 3 && dz.abs() == 3 {
                    continue;
                }
                let nx = ox + dx;
                let nz = oz + dz;
                if !(0..16).contains(&nx) || !(0..16).contains(&nz) {
                    continue;
                }
                if rng.next_int_bound(10) < 7 {
                    let mut py = (base_y - 1).max(2);
                    for _ in 0..3 {
                        if chunk.get(nx, py, nz) == ids.air && chunk.get(nx, py - 1, nz) != ids.air {
                            chunk.set_raw(nx, py, nz, ids.basalt);
                            break;
                        }
                        py -= 1;
                        if py <= 1 {
                            break;
                        }
                    }
                }
            }
        }
        // 4 surrounding downward pillars with 0.9 continuation chance.
        for &(dx, dz) in &[(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let nx = ox + dx;
            let nz = oz + dz;
            if !(0..16).contains(&nx) || !(0..16).contains(&nz) {
                continue;
            }
            let mut cy = oy;
            while cy > 1 && chunk.get(nx, cy, nz) == ids.air && rng.next_float() < 0.9f32 {
                chunk.set_raw(nx, cy, nz, ids.basalt);
                cy -= 1;
            }
        }
    }
}

/// Vanilla `DeltaFeature` (`minecraft:delta` in `basalt_deltas`).
fn place_deltas(chunk: &mut Chunk, ids: &NetherIds, biomes: &[NetherBiome; 16], rng: &mut WorldgenRng) {
    let mut ys = [0i32; 32];
    for _ in 0..40 {
        let ox = rng.next_int_bound(16);
        let oz = rng.next_int_bound(16);
        if biome_at_local(biomes, ox, oz) != NetherBiome::BasaltDeltas {
            continue;
        }
        let n = count_on_every_layer_ys(chunk, ids, ox, oz, &mut ys);
        for &layer_y in &ys[..n] {
            let oy = layer_y - 1;
            if oy <= 1 || oy >= NETHER_HEIGHT - 2 {
                continue;
            }
            let spawn_rim = rng.next_double() < 0.9;
            let rim_x = if spawn_rim { rng.next_int_between(0, 2) } else { 0 };
            let rim_z = if spawn_rim { rng.next_int_between(0, 2) } else { 0 };
            let has_rim = spawn_rim && rim_x != 0 && rim_z != 0;
            let rad_x = rng.next_int_between(3, 7);
            let rad_z = rng.next_int_between(3, 7);
            let limit = rad_x.max(rad_z);
            for dz in -rad_z..=rad_z {
                for dx in -rad_x..=rad_x {
                    if dx.abs() + dz.abs() > limit {
                        continue;
                    }
                    let px = ox + dx;
                    let pz = oz + dz;
                    if delta_is_clear(chunk, ids, px, oy, pz) {
                        if has_rim {
                            chunk.set_raw(px, oy, pz, ids.magma_block);
                        }
                        let rx = px + rim_x;
                        let rz = pz + rim_z;
                        if delta_is_clear(chunk, ids, rx, oy, rz) {
                            chunk.set_raw(rx, oy, rz, ids.lava);
                        }
                    }
                }
            }
        }
    }
}

#[inline]
fn delta_is_clear(chunk: &Chunk, ids: &NetherIds, x: i32, y: i32, z: i32) -> bool {
    if !(1..15).contains(&x) || !(1..15).contains(&z) || !(2..NETHER_HEIGHT - 2).contains(&y) {
        return false;
    }
    let st = chunk.get(x, y, z);
    if st == ids.lava || st == ids.bedrock || st == ids.air {
        return false;
    }
    if chunk.get(x, y + 1, z) != ids.air {
        return false;
    }
    chunk.get(x, y - 1, z) != ids.air
        && chunk.get(x - 1, y, z) != ids.air
        && chunk.get(x + 1, y, z) != ids.air
        && chunk.get(x, y, z - 1) != ids.air
        && chunk.get(x, y, z + 1) != ids.air
}

/// Vanilla `SteppedColumnClusterFeature` (`small_basalt_columns`, `large_basalt_columns`).
#[allow(clippy::too_many_arguments)]
fn place_basalt_columns(
    chunk: &mut Chunk,
    ids: &NetherIds,
    biomes: &[NetherBiome; 16],
    rng: &mut WorldgenRng,
    count: usize,
    reach_min: i32,
    reach_max: i32,
    height_min: i32,
    height_max: i32,
) {
    let mut ys = [0i32; 32];
    for _ in 0..count {
        let ox = rng.next_int_bound(16);
        let oz = rng.next_int_bound(16);
        if biome_at_local(biomes, ox, oz) != NetherBiome::BasaltDeltas {
            continue;
        }
        let n = count_on_every_layer_ys(chunk, ids, ox, oz, &mut ys);
        for &oy in &ys[..n] {
            let reach = rng.next_int_between(reach_min, reach_max);
            let (max_step_up, max_step_down) = if rng.next_int_bound(10) < 9 { (5, 50) } else { (8, 15) };
            for dz in -reach..=reach {
                for dx in -reach..=reach {
                    let dist = dx.abs() + dz.abs();
                    let col_h = (rng.next_int_between(height_min, height_max) - dist).max(0);
                    if col_h <= 0 {
                        continue;
                    }
                    let px = ox + dx;
                    let pz = oz + dz;
                    if !(0..16).contains(&px) || !(0..16).contains(&pz) {
                        continue;
                    }
                    let Some(surface_y) = find_basalt_surface(chunk, ids, px, oy, pz, max_step_up, max_step_down) else {
                        continue;
                    };
                    for dy in 0..col_h {
                        let y = surface_y + dy;
                        if y >= NETHER_HEIGHT - 2 {
                            break;
                        }
                        let cur = chunk.get(px, y, pz);
                        if cur == ids.air || (cur == ids.lava && y <= NETHER_SEA_LEVEL) {
                            chunk.set_raw(px, y, pz, ids.basalt);
                        } else {
                            break;
                        }
                    }
                }
            }
        }
    }
}

#[inline]
fn find_basalt_surface(
    chunk: &Chunk,
    ids: &NetherIds,
    x: i32,
    start_y: i32,
    z: i32,
    max_up: i32,
    max_down: i32,
) -> Option<i32> {
    let replaceable = |st: u16, y: i32| st == ids.air || (st == ids.lava && y <= NETHER_SEA_LEVEL);
    let cannot_stand = |st: u16| st == ids.air || st == ids.lava || st == ids.magma_block || st == ids.bedrock || st == ids.soul_fire;
    let mut y = start_y.clamp(2, NETHER_HEIGHT - 3);
    if !replaceable(chunk.get(x, y, z), y) {
        let mut steps = 0;
        while steps < max_up && y < NETHER_HEIGHT - 3 && !replaceable(chunk.get(x, y, z), y) {
            y += 1;
            steps += 1;
        }
        if !replaceable(chunk.get(x, y, z), y) {
            return None;
        }
    } else {
        let mut steps = 0;
        while steps < max_down && y > 2 && replaceable(chunk.get(x, y - 1, z), y - 1) {
            y -= 1;
            steps += 1;
        }
    }
    let below = chunk.get(x, y - 1, z);
    if cannot_stand(below) {
        None
    } else {
        Some(y)
    }
}

/// Vanilla `ReplaceBlobsFeature` (`basalt_blobs`, `blackstone_blobs`).
#[allow(clippy::too_many_arguments)]
fn place_replace_blobs(
    chunk: &mut Chunk,
    _ids: &NetherIds,
    biomes: &[NetherBiome; 16],
    rng: &mut WorldgenRng,
    biome_filter: NetherBiome,
    count: usize,
    target: u16,
    replace: u16,
    rad_min: i32,
    rad_max: i32,
) {
    for _ in 0..count {
        let ox = rng.next_int_bound(16);
        let oz = rng.next_int_bound(16);
        let mut oy = rng.next_int_between(1, NETHER_HEIGHT - 2);
        if biome_at_local(biomes, ox, oz) != biome_filter {
            continue;
        }
        while oy > 1 && chunk.get(ox, oy, oz) != target {
            oy -= 1;
        }
        if oy <= 1 || chunk.get(ox, oy, oz) != target {
            continue;
        }
        let rx = rng.next_int_between(rad_min, rad_max);
        let ry = rng.next_int_between(rad_min, rad_max);
        let rz = rng.next_int_between(rad_min, rad_max);
        let max_r = rx.max(ry).max(rz);
        for dy in -ry..=ry {
            let y = oy + dy;
            if !(1..NETHER_HEIGHT - 1).contains(&y) {
                continue;
            }
            for dz in -rz..=rz {
                let z = oz + dz;
                if !(0..16).contains(&z) {
                    continue;
                }
                for dx in -rx..=rx {
                    if dx.abs() + dy.abs() + dz.abs() > max_r {
                        continue;
                    }
                    let x = ox + dx;
                    if (0..16).contains(&x) && chunk.get(x, y, z) == target {
                        chunk.set_raw(x, y, z, replace);
                    }
                }
            }
        }
    }
}

/// Vanilla `SpringFeature` (`spring_open`, `spring_closed`, `spring_closed_double`, `spring_delta`).
#[allow(clippy::too_many_arguments)]
fn place_springs(
    chunk: &mut Chunk,
    ids: &NetherIds,
    biomes: &[NetherBiome; 16],
    rng: &mut WorldgenRng,
    only_biome: Option<NetherBiome>,
    count: usize,
    min_y: i32,
    max_y: i32,
    requires_below: bool,
    want_rock: i32,
    want_hole: i32,
    delta_valid_set: bool,
) {
    let valid = |st: u16| -> bool {
        if delta_valid_set {
            st == ids.netherrack
                || st == ids.soul_sand
                || st == ids.gravel
                || st == ids.magma_block
                || st == ids.blackstone
        } else {
            st == ids.netherrack
        }
    };
    for _ in 0..count {
        let ox = rng.next_int_bound(16);
        let oz = rng.next_int_bound(16);
        let oy = rng.next_int_between(min_y, max_y);
        let b = biome_at_local(biomes, ox, oz);
        if let Some(req) = only_biome {
            if b != req {
                continue;
            }
        } else if b == NetherBiome::BasaltDeltas {
            continue;
        }
        if !(1..15).contains(&ox) || !(1..15).contains(&oz) || !(2..NETHER_HEIGHT - 2).contains(&oy) {
            continue;
        }
        if !valid(chunk.get(ox, oy + 1, oz)) {
            continue;
        }
        if requires_below && !valid(chunk.get(ox, oy - 1, oz)) {
            continue;
        }
        let cur = chunk.get(ox, oy, oz);
        if cur != ids.air && !valid(cur) {
            continue;
        }
        let nbs = [
            chunk.get(ox - 1, oy, oz),
            chunk.get(ox + 1, oy, oz),
            chunk.get(ox, oy, oz - 1),
            chunk.get(ox, oy, oz + 1),
            chunk.get(ox, oy - 1, oz),
        ];
        let mut rock = 0;
        let mut hole = 0;
        for st in nbs {
            if valid(st) {
                rock += 1;
            }
            if st == ids.air {
                hole += 1;
            }
        }
        if rock == want_rock && hole == want_hole {
            chunk.set_raw(ox, oy, oz, ids.lava);
            // Vanilla `SpringFeature.place`: schedule liquid tick so open Nether lava springs flow.
            chunk.fluid_ticks.push(crate::chunk::SavedTick {
                id: "minecraft:lava".to_string(),
                x: chunk.pos.x * 16 + ox,
                y: oy,
                z: chunk.pos.z * 16 + oz,
                delay: 0,
                priority: 0,
            });
        }
    }
}

/// Vanilla `RandomNeighborSpreadFeature` (`minecraft:glowstone_extra` / `minecraft:glowstone`).
fn place_glowstone_clusters(chunk: &mut Chunk, ids: &NetherIds, rng: &mut WorldgenRng, count: i32, min_y: i32, max_y: i32) {
    for _ in 0..count {
        let ox = rng.next_int_bound(16);
        let oz = rng.next_int_bound(16);
        let oy = rng.next_int_between(min_y, max_y);
        if !in_bounds(ox, oy, oz) || chunk.get(ox, oy, oz) != ids.air {
            continue;
        }
        let above = chunk.get(ox, oy + 1, oz);
        if above != ids.netherrack && above != ids.basalt && above != ids.blackstone {
            continue;
        }
        chunk.set_raw(ox, oy, oz, ids.glowstone);
        // Vanilla `GlowstoneFeature`: 1500 tries in `[-7..7, -11..0, -7..7]`, placing where exactly 1 neighbor is glowstone.
        for _ in 0..1500 {
            let nx = ox + triangle(rng, 7);
            let ny = oy - rng.next_int_bound(12);
            let nz = oz + triangle(rng, 7);
            if !in_bounds(nx, ny, nz) || chunk.get(nx, ny, nz) != ids.air {
                continue;
            }
            let mut adj = 0;
            for &(dx, dy, dz) in &[(1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)] {
                let (ax, ay, az) = (nx + dx, ny + dy, nz + dz);
                if (0..16).contains(&ax) && (0..16).contains(&az) && (0..NETHER_HEIGHT).contains(&ay) && chunk.get(ax, ay, az) == ids.glowstone {
                    adj += 1;
                    if adj > 1 {
                        break;
                    }
                }
            }
            if adj == 1 {
                chunk.set_raw(nx, ny, nz, ids.glowstone);
            }
        }
    }
}

fn place_fire_patches(
    chunk: &mut Chunk,
    ids: &NetherIds,
    biomes: &[NetherBiome; 16],
    rng: &mut WorldgenRng,
    fire_state: u16,
    on_block: u16,
    allow_crimson: bool,
) {
    let count = rng.next_int_between(0, 5);
    for _ in 0..count {
        let ox = rng.next_int_bound(16);
        let oz = rng.next_int_bound(16);
        let oy = rng.next_int_between(4, 123);
        if !allow_crimson && biome_at_local(biomes, ox, oz) == NetherBiome::CrimsonForest {
            continue;
        }
        for _ in 0..96 {
            let nx = ox + triangle(rng, 7);
            let ny = oy + triangle(rng, 3);
            let nz = oz + triangle(rng, 7);
            if in_bounds(nx, ny, nz) && chunk.get(nx, ny, nz) == ids.air && chunk.get(nx, ny - 1, nz) == on_block {
                chunk.set_raw(nx, ny, nz, fire_state);
            }
        }
    }
}

fn place_nether_mushrooms(chunk: &mut Chunk, ids: &NetherIds, biomes: &[NetherBiome; 16], rng: &mut WorldgenRng, mushroom: u16) {
    if rng.next_int_bound(2) != 0 {
        return;
    }
    let ox = rng.next_int_bound(16);
    let oz = rng.next_int_bound(16);
    let oy = rng.next_int_between(1, NETHER_HEIGHT - 2);
    let b = biome_at_local(biomes, ox, oz);
    if b != NetherBiome::NetherWastes && b != NetherBiome::BasaltDeltas {
        return;
    }
    for _ in 0..96 {
        let nx = ox + triangle(rng, 7);
        let ny = oy + triangle(rng, 3);
        let nz = oz + triangle(rng, 7);
        if in_bounds(nx, ny, nz) && chunk.get(nx, ny, nz) == ids.air {
            let below = chunk.get(nx, ny - 1, nz);
            if below == ids.netherrack || below == ids.basalt || below == ids.blackstone || below == ids.soul_soil {
                chunk.set_raw(nx, ny, nz, mushroom);
            }
        }
    }
}

fn place_ssv_crimson_roots(chunk: &mut Chunk, ids: &NetherIds, biomes: &[NetherBiome; 16], rng: &mut WorldgenRng) {
    let ox = rng.next_int_bound(16);
    let oz = rng.next_int_bound(16);
    let oy = rng.next_int_between(1, NETHER_HEIGHT - 2);
    if biome_at_local(biomes, ox, oz) != NetherBiome::SoulSandValley {
        return;
    }
    for _ in 0..96 {
        let nx = ox + triangle(rng, 7);
        let ny = oy + triangle(rng, 3);
        let nz = oz + triangle(rng, 7);
        if in_bounds(nx, ny, nz) && chunk.get(nx, ny, nz) == ids.air {
            let below = chunk.get(nx, ny - 1, nz);
            if below == ids.soul_soil || below == ids.soul_sand || below == ids.netherrack {
                chunk.set_raw(nx, ny, nz, ids.crimson_roots);
            }
        }
    }
}

/// Vanilla ellipsoid `OreFeature` replacing `netherrack`.
#[allow(clippy::too_many_arguments)]
fn place_ore_veins(
    chunk: &mut Chunk,
    ids: &NetherIds,
    biomes: &[NetherBiome; 16],
    rng: &mut WorldgenRng,
    only_biome: Option<NetherBiome>,
    ore: u16,
    count: usize,
    min_y: i32,
    max_y: i32,
    size: usize,
) {
    let nr = ids.netherrack;
    for _ in 0..count {
        let ox = rng.next_int_bound(16);
        let oz = rng.next_int_bound(16);
        let oy = rng.next_int_between(min_y, max_y);
        if let Some(req) = only_biome {
            if biome_at_local(biomes, ox, oz) != req {
                continue;
            }
        }
        let angle = rng.next_float() * std::f32::consts::PI;
        let radius = size as f32 / 8.0;
        let x0 = ox as f64 + (angle.sin() * radius) as f64;
        let x1 = ox as f64 - (angle.sin() * radius) as f64;
        let z0 = oz as f64 + (angle.cos() * radius) as f64;
        let z1 = oz as f64 - (angle.cos() * radius) as f64;
        let y0 = (oy + rng.next_int_bound(3) - 2) as f64;
        let y1 = (oy + rng.next_int_bound(3) - 2) as f64;
        for i in 0..size {
            let frac = i as f64 / size as f64;
            let cx = x0 + (x1 - x0) * frac;
            let cy = y0 + (y1 - y0) * frac;
            let cz = z0 + (z1 - z0) * frac;
            let scale = rng.next_double() * (size as f64) / 16.0;
            let r = (((std::f64::consts::PI * frac).sin() + 1.0) * scale + 1.0) * 0.5;
            let min_x = (cx - r).floor().max(0.0) as i32;
            let max_x = (cx + r).floor().min(15.0) as i32;
            let min_yy = (cy - r).floor().max(1.0) as i32;
            let max_yy = (cy + r).floor().min((NETHER_HEIGHT - 2) as f64) as i32;
            let min_z = (cz - r).floor().max(0.0) as i32;
            let max_z = (cz + r).floor().min(15.0) as i32;
            let inv_r = 1.0 / r.max(1e-6);
            for x in min_x..=max_x {
                let dx = (x as f64 + 0.5 - cx) * inv_r;
                if dx * dx >= 1.0 {
                    continue;
                }
                for y in min_yy..=max_yy {
                    let dy = (y as f64 + 0.5 - cy) * inv_r;
                    if dx * dx + dy * dy >= 1.0 {
                        continue;
                    }
                    for z in min_z..=max_z {
                        let dz = (z as f64 + 0.5 - cz) * inv_r;
                        if dx * dx + dy * dy + dz * dz < 1.0 && chunk.get(x, y, z) == nr {
                            chunk.set_raw(x, y, z, ore);
                        }
                    }
                }
            }
        }
    }
}

/// Vanilla `ScatteredOreFeature` (`ore_ancient_debris_large` / `ore_debris_small`, `discard_chance_on_air_exposure = 1.0`).
fn place_scattered_ancient_debris(
    chunk: &mut Chunk,
    ids: &NetherIds,
    rng: &mut WorldgenRng,
    ox: i32,
    oy: i32,
    oz: i32,
    size: i32,
) {
    let tries = rng.next_int_bound(size + 1);
    for i in 0..tries {
        let max_d = i.min(7) as f32;
        let dx = ((rng.next_float() - rng.next_float()) * max_d + 0.5).floor() as i32;
        let dy = ((rng.next_float() - rng.next_float()) * max_d + 0.5).floor() as i32;
        let dz = ((rng.next_float() - rng.next_float()) * max_d + 0.5).floor() as i32;
        let (x, y, z) = (ox + dx, oy + dy, oz + dz);
        if !(1..15).contains(&x) || !(1..15).contains(&z) || !(2..NETHER_HEIGHT - 2).contains(&y) {
            continue;
        }
        let st = chunk.get(x, y, z);
        // `#minecraft:base_stone_nether`
        if st != ids.netherrack && st != ids.basalt && st != ids.blackstone {
            continue;
        }
        // `discard_chance_on_air_exposure = 1.0`: never place adjacent to air!
        if chunk.get(x - 1, y, z) == ids.air
            || chunk.get(x + 1, y, z) == ids.air
            || chunk.get(x, y - 1, z) == ids.air
            || chunk.get(x, y + 1, z) == ids.air
            || chunk.get(x, y, z - 1) == ids.air
            || chunk.get(x, y, z + 1) == ids.air
        {
            continue;
        }
        chunk.set_raw(x, y, z, ids.ancient_debris);
    }
}

/// Vanilla `NetherFeatures.WEEPING_VINES` (`RandomNeighborSpreadFeature` wart clusters + hanging vines).
fn place_weeping_vines(chunk: &mut Chunk, ids: &NetherIds, biomes: &[NetherBiome; 16], rng: &mut WorldgenRng) {
    for _ in 0..10 {
        let ox = rng.next_int_bound(16);
        let oz = rng.next_int_bound(16);
        let oy = rng.next_int_between(1, NETHER_HEIGHT - 2);
        if biome_at_local(biomes, ox, oz) != NetherBiome::CrimsonForest {
            continue;
        }
        if chunk.get(ox, oy, oz) != ids.air {
            continue;
        }
        let above = chunk.get(ox, oy + 1, oz);
        if above != ids.netherrack && above != ids.nether_wart_block {
            continue;
        }
        chunk.set_raw(ox, oy, oz, ids.nether_wart_block);
        // 1. Hanging nether_wart_block cluster (200 tries, triangle(5), trapezoid(-4, 1, 3)).
        for _ in 0..200 {
            let nx = ox + triangle(rng, 5);
            let ny = oy + trapezoid(rng, -4, 1, 3);
            let nz = oz + triangle(rng, 5);
            if !in_bounds(nx, ny, nz) || chunk.get(nx, ny, nz) != ids.air {
                continue;
            }
            let mut adj = 0;
            for &(dx, dy, dz) in &[(1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)] {
                let (ax, ay, az) = (nx + dx, ny + dy, nz + dz);
                if (0..16).contains(&ax) && (0..16).contains(&az) && (0..NETHER_HEIGHT).contains(&ay) {
                    let s = chunk.get(ax, ay, az);
                    if s == ids.netherrack || s == ids.nether_wart_block {
                        adj += 1;
                    }
                }
            }
            if adj == 1 {
                chunk.set_raw(nx, ny, nz, ids.nether_wart_block);
            }
        }
        // 2. 100 weeping vine columns hanging from netherrack/nether_wart_block.
        for _ in 0..100 {
            let nx = ox + triangle(rng, 7);
            let ny = oy + trapezoid(rng, -4, 1, 3);
            let nz = oz + triangle(rng, 7);
            if !in_bounds(nx, ny, nz) || chunk.get(nx, ny, nz) != ids.air {
                continue;
            }
            let up = chunk.get(nx, ny + 1, nz);
            if up != ids.netherrack && up != ids.nether_wart_block {
                continue;
            }
            let main_len = sample_vine_length(rng, 2, 9);
            place_vine_column(chunk, ids, nx, ny, nz, -1, main_len, ids.weeping_vines_plant, &ids.weeping_vines_aged, rng);
        }
    }
}

/// Vanilla `NetherPlacements.TWISTING_VINES` (`spreadTwistingVines(8, 4)` in `warped_forest`).
fn place_twisting_vines(chunk: &mut Chunk, ids: &NetherIds, biomes: &[NetherBiome; 16], rng: &mut WorldgenRng) {
    let valid_floor = |st: u16| st == ids.netherrack || st == ids.warped_nylium || st == ids.warped_wart_block;
    for _ in 0..10 {
        let ox = rng.next_int_bound(16);
        let oz = rng.next_int_bound(16);
        let oy = rng.next_int_between(1, NETHER_HEIGHT - 2);
        if biome_at_local(biomes, ox, oz) != NetherBiome::WarpedForest {
            continue;
        }
        if chunk.get(ox, oy, oz) != ids.air || !valid_floor(chunk.get(ox, oy - 1, oz)) {
            continue;
        }
        for _ in 0..64 {
            let nx = ox + rng.next_int_between(-8, 8);
            let ny_start = oy + rng.next_int_between(-4, 4);
            let nz = oz + rng.next_int_between(-8, 8);
            if !(0..16).contains(&nx) || !(0..16).contains(&nz) {
                continue;
            }
            // Scan downward up to 32 blocks to find non-air floor.
            let mut y = (ny_start - 1).clamp(1, NETHER_HEIGHT - 3);
            for _ in 0..32 {
                if chunk.get(nx, y, nz) != ids.air {
                    break;
                }
                y -= 1;
                if y <= 1 {
                    break;
                }
            }
            let place_y = y + 1;
            if in_bounds(nx, place_y, nz) && chunk.get(nx, place_y, nz) == ids.air && valid_floor(chunk.get(nx, y, nz)) {
                let main_len = sample_vine_length(rng, 1, 8);
                place_vine_column(chunk, ids, nx, place_y, nz, 1, main_len, ids.twisting_vines_plant, &ids.twisting_vines_aged, rng);
            }
        }
    }
}

#[inline]
fn sample_vine_length(rng: &mut WorldgenRng, min_h: i32, max_h: i32) -> i32 {
    let w = rng.next_int_bound(15);
    if w < 10 {
        rng.next_int_between(min_h - 1, max_h - 1)
    } else if w < 12 {
        rng.next_int_between(min_h, max_h * 2 - 1)
    } else {
        min_h - 1
    }
}

#[allow(clippy::too_many_arguments)]
fn place_vine_column(
    chunk: &mut Chunk,
    ids: &NetherIds,
    x: i32,
    y0: i32,
    z: i32,
    dy: i32,
    main_len: i32,
    plant: u16,
    aged_tips: &[u16; 9],
    rng: &mut WorldgenRng,
) {
    let mut y = y0;
    let mut placed_any = false;
    for _ in 0..main_len {
        if !in_bounds(x, y, z) || chunk.get(x, y, z) != ids.air {
            break;
        }
        let next_y = y + dy;
        if !in_bounds(x, next_y, z) || chunk.get(x, next_y, z) != ids.air {
            // Stop with tip here.
            chunk.set_raw(x, y, z, aged_tips[rng.next_int_bound(9) as usize]);
            return;
        }
        chunk.set_raw(x, y, z, plant);
        placed_any = true;
        y = next_y;
    }
    if in_bounds(x, y, z) && chunk.get(x, y, z) == ids.air {
        chunk.set_raw(x, y, z, aged_tips[rng.next_int_bound(9) as usize]);
    } else if placed_any {
        let prev_y = y - dy;
        if in_bounds(x, prev_y, z) {
            chunk.set_raw(x, prev_y, z, aged_tips[rng.next_int_bound(9) as usize]);
        }
    }
}

/// Vanilla `HugeFungusFeature` (`crimson_fungi` / `warped_fungi`, `CountOnEveryLayer(8)`).
fn place_huge_fungi(
    chunk: &mut Chunk,
    ids: &NetherIds,
    biomes: &[NetherBiome; 16],
    rng: &mut WorldgenRng,
    target_biome: NetherBiome,
    crimson: bool,
) {
    let valid_base = if crimson { ids.crimson_nylium } else { ids.warped_nylium };
    let stem = if crimson { ids.crimson_stem } else { ids.warped_stem };
    let hat = if crimson { ids.nether_wart_block } else { ids.warped_wart_block };
    let mut ys = [0i32; 32];

    for _ in 0..8 {
        let ox = rng.next_int_bound(16);
        let oz = rng.next_int_bound(16);
        if biome_at_local(biomes, ox, oz) != target_biome {
            continue;
        }
        let n = count_on_every_layer_ys(chunk, ids, ox, oz, &mut ys);
        for &oy in &ys[..n] {
            if oy <= 1 || chunk.get(ox, oy - 1, oz) != valid_base {
                continue;
            }
            let mut total_height = rng.next_int_between(4, 13);
            if rng.next_int_bound(12) == 0 {
                total_height *= 2;
            }
            if oy + total_height + 1 >= NETHER_HEIGHT {
                continue;
            }
            let is_huge = rng.next_float() < 0.06f32;
            let stem_r: i32 = if is_huge { 1 } else { 0 };

            // Stem
            for dx in -stem_r..=stem_r {
                for dz in -stem_r..=stem_r {
                    let corner = is_huge && dx.abs() == stem_r && dz.abs() == stem_r;
                    for dy in 0..total_height {
                        let (x, y, z) = (ox + dx, oy + dy, oz + dz);
                        if !in_bounds(x, y, z) || chunk.get(x, y, z) != ids.air {
                            continue;
                        }
                        if !corner || rng.next_float() < 0.1f32 {
                            chunk.set_raw(x, y, z, stem);
                        }
                    }
                }
            }

            // Hat (`HugeFungusFeature.placeHat`)
            let hat_height = (rng.next_int_bound(1 + total_height / 3) + 5).min(total_height);
            let hat_start = total_height - hat_height;
            for dy in hat_start..=total_height {
                let mut radius = if dy < total_height - rng.next_int_bound(3) { 2 } else { 1 };
                if hat_height > 8 && dy < hat_start + 4 {
                    radius = 3;
                }
                if is_huge {
                    radius += 1;
                }
                for dx in -radius..=radius {
                    for dz in -radius..=radius {
                        let edge_x = dx == -radius || dx == radius;
                        let edge_z = dz == -radius || dz == radius;
                        let inside = !edge_x && !edge_z && dy != total_height;
                        let corner = edge_x && edge_z;
                        let is_bottom = dy < hat_start + 3;
                        let (x, y, z) = (ox + dx, oy + dy, oz + dz);
                        if !in_bounds(x, y, z) || chunk.get(x, y, z) != ids.air {
                            continue;
                        }
                        if is_bottom {
                            if !inside {
                                if rng.next_float() < 0.15f32 {
                                    chunk.set_raw(x, y, z, hat);
                                } else {
                                    chunk.set_raw(x, y, z, hat);
                                    if crimson && in_bounds(x, y - 1, z) && chunk.get(x, y - 1, z) == ids.air && rng.next_float() < 0.06f32 {
                                        place_vine_column(
                                            chunk,
                                            ids,
                                            x,
                                            y - 1,
                                            z,
                                            -1,
                                            rng.next_int_between(1, 5),
                                            ids.weeping_vines_plant,
                                            &ids.weeping_vines_aged,
                                            rng,
                                        );
                                    }
                                }
                            }
                        } else {
                            let (decor_p, hat_p, vine_p) = if inside {
                                (0.1f32, 0.2f32, if crimson { 0.1f32 } else { 0.0f32 })
                            } else if corner {
                                (0.01f32, 0.7f32, if crimson { 0.083f32 } else { 0.0f32 })
                            } else {
                                (0.0005f32, 0.98f32, if crimson { 0.07f32 } else { 0.0f32 })
                            };
                            if rng.next_float() < decor_p {
                                chunk.set_raw(x, y, z, ids.shroomlight);
                            } else if rng.next_float() < hat_p {
                                chunk.set_raw(x, y, z, hat);
                                if vine_p > 0.0 && rng.next_float() < vine_p && in_bounds(x, y - 1, z) && chunk.get(x, y - 1, z) == ids.air {
                                    place_vine_column(
                                        chunk,
                                        ids,
                                        x,
                                        y - 1,
                                        z,
                                        -1,
                                        rng.next_int_between(1, 5),
                                        ids.weeping_vines_plant,
                                        &ids.weeping_vines_aged,
                                        rng,
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn place_forest_vegetation(
    chunk: &mut Chunk,
    ids: &NetherIds,
    biomes: &[NetherBiome; 16],
    rng: &mut WorldgenRng,
    target_biome: NetherBiome,
    count: usize,
    crimson: bool,
) {
    let mut ys = [0i32; 32];
    for _ in 0..count {
        let ox = rng.next_int_bound(16);
        let oz = rng.next_int_bound(16);
        if biome_at_local(biomes, ox, oz) != target_biome {
            continue;
        }
        let n = count_on_every_layer_ys(chunk, ids, ox, oz, &mut ys);
        for &oy in &ys[..n] {
            if oy <= 1 {
                continue;
            }
            let below = chunk.get(ox, oy - 1, oz);
            if below != ids.crimson_nylium && below != ids.warped_nylium {
                continue;
            }
            for _ in 0..64 {
                let nx = ox + triangle(rng, 7);
                let ny = oy + triangle(rng, 3);
                let nz = oz + triangle(rng, 7);
                if !in_bounds(nx, ny, nz) || chunk.get(nx, ny, nz) != ids.air {
                    continue;
                }
                let fl = chunk.get(nx, ny - 1, nz);
                if fl != ids.crimson_nylium && fl != ids.warped_nylium && fl != ids.soul_soil {
                    continue;
                }
                let st = if crimson {
                    let w = rng.next_int_bound(99);
                    if w < 87 { ids.crimson_roots } else if w < 98 { ids.crimson_fungus } else { ids.warped_fungus }
                } else {
                    let w = rng.next_int_bound(100);
                    if w < 85 { ids.warped_roots } else if w < 86 { ids.crimson_roots } else if w < 99 { ids.warped_fungus } else { ids.crimson_fungus }
                };
                chunk.set_raw(nx, ny, nz, st);
            }
        }
    }
}

fn place_nether_sprouts(chunk: &mut Chunk, ids: &NetherIds, biomes: &[NetherBiome; 16], rng: &mut WorldgenRng) {
    let mut ys = [0i32; 32];
    for _ in 0..4 {
        let ox = rng.next_int_bound(16);
        let oz = rng.next_int_bound(16);
        if biome_at_local(biomes, ox, oz) != NetherBiome::WarpedForest {
            continue;
        }
        let n = count_on_every_layer_ys(chunk, ids, ox, oz, &mut ys);
        for &oy in &ys[..n] {
            if oy <= 1 {
                continue;
            }
            let below = chunk.get(ox, oy - 1, oz);
            if below != ids.crimson_nylium && below != ids.warped_nylium {
                continue;
            }
            for _ in 0..64 {
                let nx = ox + triangle(rng, 7);
                let ny = oy + triangle(rng, 3);
                let nz = oz + triangle(rng, 7);
                if in_bounds(nx, ny, nz) && chunk.get(nx, ny, nz) == ids.air {
                    let fl = chunk.get(nx, ny - 1, nz);
                    if fl == ids.warped_nylium || fl == ids.crimson_nylium || fl == ids.soul_soil {
                        chunk.set_raw(nx, ny, nz, ids.nether_sprouts);
                    }
                }
            }
        }
    }
}
