//! Vanilla Minecraft 26.3 Nether terrain, biomes, surface rules, and decoration.
//!
//! Follows `vanilla-data/generated/data/minecraft/worldgen/noise_settings/nether.json`,
//! `material_rule/nether.json`, `MultiNoiseBiomeSourceParameterList.Preset.NETHER`,
//! and `RandomState.java` (`legacy_random_source = true`).

use crate::chunk::{Chunk, ChunkPos};
use crate::dim::DimensionId;
use rine_worldgen::noise::{BlendedNoise, NoiseStack, NormalNoise, Normalization, PerlinNoise};
use rine_worldgen::random::{AnyRng, Legacy, Positional, Rng};

const NOISE_HEIGHT: i32 = 128;
const SEA_LEVEL: i32 = 32;
const CELL_XZ: i32 = 4;
const CELL_Y: i32 = 8;
const CELLS_XZ: usize = 4;
const CELLS_Y: usize = (NOISE_HEIGHT / CELL_Y) as usize; // 16

pub use super::nether_decor::NetherBiome;
use super::nether_decor::NetherIds;

struct LegacyNormalNoise {
    first: [PerlinNoise; 2],
    second: [PerlinNoise; 2],
    /// Frequency for octave index 0 (`-7`) and index 1 (`-6`).
    freqs: [f64; 2],
    amps: [f32; 2],
    scale: f32,
}

impl LegacyNormalNoise {
    /// Exact port of `NormalNoise.createForLegacyNetherBiome` + `LegacyFbmInitializer`
    /// for `nether/temperature.json` and `nether/vegetation.json` (`base_octave = -7, octave_count = 2`).
    fn new(seed: i64) -> Self {
        let mut rng = Legacy::new(seed);
        let first = Self::build_fbm(&mut rng);
        let second = Self::build_fbm(&mut rng);
        // base_octave = -7 -> factor starts at 2^-7 = 1/128, then 1/64.
        // valueFactor for 2 octaves: 2^1 / (2^2 - 1) = 2/3, then 1/3.
        // NormalNoise normalization for 2 equal octaves: 0.1666666... / (0.1 * (1 + 1/2)) = 1.11111...
        // Combined with base_amplitude = 0.9494731054427981:
        Self {
            first,
            second,
            freqs: [1.0 / 128.0, 1.0 / 64.0],
            amps: [2.0 / 3.0, 1.0 / 3.0],
            scale: (0.166_666_666_666_666_66 / (0.1 * (1.0 + 1.0 / 2.0))) as f32,
        }
    }

    fn build_fbm(rng: &mut Legacy) -> [PerlinNoise; 2] {
        // LegacyFbmInitializer: zeroOctaveIndex = 7, octaves = 2.
        // Creates zeroOctave, then skips i=6,5,4,3,2 (5 skips of 262), then creates i=1, then i=0.
        let _zero = PerlinNoise::new(rng);
        for _ in (2..7).rev() {
            rng.consume_count(262);
        }
        let oct1 = PerlinNoise::new(rng);
        let oct0 = PerlinNoise::new(rng);
        [oct0, oct1]
    }

    #[inline]
    fn sample_2d(&self, x: f64, z: f64) -> f32 {
        const SHIFT: f64 = 1.018_126_888_217_522_7;
        let sx = x * SHIFT;
        let sz = z * SHIFT;
        let mut sum = 0.0f32;
        for i in 0..2 {
            let f = self.freqs[i];
            let a = self.amps[i];
            sum += self.first[i].get_value_2d(x * f, z * f) * a;
            sum += self.second[i].get_value_2d(sx * f, sz * f) * a;
        }
        sum * self.scale
    }
}

pub struct NetherGenerator {
    seed: i64,
    blended: BlendedNoise,
    temp_noise: LegacyNormalNoise,
    veg_noise: LegacyNormalNoise,
    surface_noise: NoiseStack,
    nether_state_selector: NoiseStack,
    netherrack_noise: NoiseStack,
    nether_wart_noise: NoiseStack,
    soul_sand_layer: NoiseStack,
    gravel_layer: NoiseStack,
    patch_noise: NoiseStack,
    bedrock_floor_rng: Positional,
    bedrock_roof_rng: Positional,
    biome_ids: [u8; 5],
    ids: NetherIds,
}

impl NetherGenerator {
    pub const BIOME_NAMES: [&'static str; 5] = NetherBiome::NAMES;

    #[inline]
    pub fn seed(&self) -> i64 {
        self.seed
    }

    #[inline]
    pub fn biome_name_at(&self, bx: i32, bz: i32) -> &'static str {
        NetherBiome::NAMES[self.biome_at_quart(bx >> 2, bz >> 2) as usize]
    }

    #[inline]
    pub fn biome_id_at(&self, bx: i32, bz: i32) -> u8 {
        self.biome_ids[self.biome_at_quart(bx >> 2, bz >> 2) as usize]
    }

    /// Base terrain height estimate for Nether structure generation (`NoiseBasedChunkGenerator.getBaseHeight`).
    pub fn surface_height(&self, bx: i32, bz: i32) -> i32 {
        for y in (SEA_LEVEL..120).rev() {
            if Self::squeeze(self.cell_density(bx, y, bz)) > 0.0 {
                return y + 1;
            }
        }
        SEA_LEVEL
    }

    pub fn new(seed: i64) -> Self {
        let data = rine_data::init();
        let b = &data.blocks;
        let reg = data.registries.synced("minecraft:worldgen/biome");
        let dft = |n: &str| b.default_state(n);

        let mut biome_ids = [0u8; 5];
        for (i, name) in NetherBiome::NAMES.iter().enumerate() {
            biome_ids[i] = reg.id(name).unwrap_or(0) as u8;
        }

        let weeping_base = dft("weeping_vines");
        let twisting_base = dft("twisting_vines");
        let weeping_vines_aged: [u16; 9] = std::array::from_fn(|i| {
            let age = (17 + i).to_string();
            b.with_prop(weeping_base, "age", &age).unwrap_or(weeping_base)
        });
        let twisting_vines_aged: [u16; 9] = std::array::from_fn(|i| {
            let age = (17 + i).to_string();
            b.with_prop(twisting_base, "age", &age).unwrap_or(twisting_base)
        });

        let ids = NetherIds {
            air: dft("air"),
            bedrock: dft("bedrock"),
            netherrack: dft("netherrack"),
            lava: dft("lava"),
            soul_sand: dft("soul_sand"),
            soul_soil: dft("soul_soil"),
            gravel: dft("gravel"),
            basalt: dft("basalt"),
            blackstone: dft("blackstone"),
            crimson_nylium: dft("crimson_nylium"),
            warped_nylium: dft("warped_nylium"),
            nether_wart_block: dft("nether_wart_block"),
            warped_wart_block: dft("warped_wart_block"),
            glowstone: dft("glowstone"),
            magma_block: dft("magma_block"),
            nether_quartz_ore: dft("nether_quartz_ore"),
            nether_gold_ore: dft("nether_gold_ore"),
            ancient_debris: dft("ancient_debris"),
            crimson_stem: dft("crimson_stem"),
            warped_stem: dft("warped_stem"),
            shroomlight: dft("shroomlight"),
            crimson_roots: dft("crimson_roots"),
            warped_roots: dft("warped_roots"),
            crimson_fungus: dft("crimson_fungus"),
            warped_fungus: dft("warped_fungus"),
            nether_sprouts: dft("nether_sprouts"),
            brown_mushroom: dft("brown_mushroom"),
            red_mushroom: dft("red_mushroom"),
            fire: dft("fire"),
            soul_fire: dft("soul_fire"),
            weeping_vines_plant: dft("weeping_vines_plant"),
            weeping_vines_aged,
            twisting_vines_plant: dft("twisting_vines_plant"),
            twisting_vines_aged,
        };

        // Vanilla `RandomState.java`: `legacy_random_source = true` for Nether.
        let mut blended_rng = AnyRng::new_legacy(seed);
        let blended = BlendedNoise::new(&mut blended_rng, 0.25, 0.375, 80.0, 60.0, 8.0);
        let temp_noise = LegacyNormalNoise::new(seed);
        let veg_noise = LegacyNormalNoise::new(seed.wrapping_add(1));

        let pos_rng = AnyRng::new_legacy(seed).fork_positional();
        let make_noise = |name: &str, base_amp: f64, base_oct: i32, count: usize, mods: &[f64]| {
            let nn = NormalNoise::new(base_amp, base_oct, count, Normalization::Enabled, mods);
            let mut r = pos_rng.from_hash_of(name);
            nn.create(&mut r)
        };

        let surface_noise = make_noise("minecraft:surface", 0.938_173_258_775_100_8, -6, 3, &[]);
        let nether_state_selector = make_noise("minecraft:nether_state_selector", 0.955_388_882_960_065, -4, 1, &[]);
        let netherrack_noise = make_noise("minecraft:netherrack", 1.465_949_176_137_022_2, -3, 4, &[1.0, 0.0, 0.0, 0.35]);
        let nether_wart_noise = make_noise("minecraft:nether_wart", 1.382_710_211_574_834_4, -3, 4, &[1.0, 0.0, 0.0, 0.9]);
        let soul_sand_layer = make_noise(
            "minecraft:soul_sand_layer",
            1.056_960_674_715_145_7,
            -8,
            9,
            &[1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.013_333_333_333_333_334],
        );
        let gravel_layer = make_noise(
            "minecraft:gravel_layer",
            1.056_960_674_715_145_7,
            -8,
            9,
            &[1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.013_333_333_333_333_334],
        );
        let patch_noise = make_noise(
            "minecraft:patch",
            1.637_127_519_350_388,
            -5,
            6,
            &[1.0, 0.0, 0.0, 0.0, 0.0, 0.013_333_333_333_333_334],
        );
        let bedrock_floor_rng = pos_rng.from_hash_of("minecraft:bedrock_floor").fork_positional();
        let bedrock_roof_rng = pos_rng.from_hash_of("minecraft:bedrock_roof").fork_positional();

        Self {
            seed,
            blended,
            temp_noise,
            veg_noise,
            surface_noise,
            nether_state_selector,
            netherrack_noise,
            nether_wart_noise,
            soul_sand_layer,
            gravel_layer,
            patch_noise,
            bedrock_floor_rng,
            bedrock_roof_rng,
            biome_ids,
            ids,
        }
    }

    #[inline]
    fn biome_at_quart(&self, qx: i32, qz: i32) -> NetherBiome {
        // `nether.json`: temperature/vegetation noise sampled at xz_scale = 0.25 at block coords -> equals quart coords!
        let bx = (qx * 4) as f64 * 0.25;
        let bz = (qz * 4) as f64 * 0.25;
        let t = self.temp_noise.sample_2d(bx, bz);
        let v = self.veg_noise.sample_2d(bx, bz);
        NetherBiome::from_climate(t, v)
    }

    #[inline]
    fn cell_density(&self, bx: i32, by: i32, bz: i32) -> f32 {
        let base = self.blended.compute(bx, by, bz);
        // Upper slide: gradient y 104..128 from 1.0 to 0.0 -> lerp(alpha, 0.9375, base)
        let alpha_top = (((128 - by) as f32) / 24.0).clamp(0.0, 1.0);
        let upper = 0.9375 + alpha_top * (base - 0.9375);
        // Lower slide: gradient y -8..24 from 0.0 to 1.0 -> lerp(alpha, 2.5, upper)
        let alpha_bot = (((by + 8) as f32) / 32.0).clamp(0.0, 1.0);
        (2.5 + alpha_bot * (upper - 2.5)) * 0.64
    }

    #[inline]
    fn squeeze(v: f32) -> f32 {
        let c = v.clamp(-1.0, 1.0);
        c * 0.5 - c * c * c / 24.0
    }

    pub fn generate(&self, pos: ChunkPos) -> Chunk {
        self.generate_with_beardifier::<rine_worldgen::overworld::NoAdjuster>(pos, None)
    }

    /// Generates a Nether chunk with optional Vanilla 26.3 `Beardifier` terrain adaptation
    /// (`nether.json`: `add(squeeze(interpolated(...)), beardifier)`).
    pub fn generate_with_beardifier<A: rine_worldgen::overworld::DensityAdjuster>(
        &self,
        pos: ChunkPos,
        beardifier: Option<&A>,
    ) -> Chunk {
        let mut chunk = Chunk::new_for(pos, DimensionId::Nether);
        let wx0 = pos.x * 16;
        let wz0 = pos.z * 16;
        let beard_box = beardifier.and_then(|b| b.affected_box());

        // 1. Biomes (4x4 horizontal quarts, constant in Y for Nether).
        let mut quart_biomes = [NetherBiome::NetherWastes; 16];
        for qz in 0..4usize {
            for qx in 0..4usize {
                let b = self.biome_at_quart(pos.x * 4 + qx as i32, pos.z * 4 + qz as i32);
                quart_biomes[qz * 4 + qx] = b;
            }
        }
        for s in &mut chunk.sections {
            for qy in 0..4usize {
                for qz in 0..4usize {
                    for qx in 0..4usize {
                        let b = quart_biomes[qz * 4 + qx];
                        s.biomes[(qy << 4) | (qz << 2) | qx] = self.biome_ids[b as usize];
                    }
                }
            }
        }

        // 2. Sample 5 x 17 x 5 density cell corners (cell_xz=4, cell_y=8, height=128).
        let mut grid = [0.0f32; 5 * 5 * (CELLS_Y + 1)];
        let gidx = |cx: usize, cz: usize, cy: usize| (cz * 5 + cx) * (CELLS_Y + 1) + cy;
        for cz in 0..=CELLS_XZ {
            let bz = wz0 + (cz as i32) * CELL_XZ;
            for cx in 0..=CELLS_XZ {
                let bx = wx0 + (cx as i32) * CELL_XZ;
                for cy in 0..=CELLS_Y {
                    let by = (cy as i32) * CELL_Y;
                    grid[gidx(cx, cz, cy)] = self.cell_density(bx, by, bz);
                }
            }
        }

        // 3. Fill base terrain (Y = 0..128) in column-major order + apply `material_rule/nether.json`.
        let ids = &self.ids;
        let mut col = [ids.air; NOISE_HEIGHT as usize];
        for lz in 0..16usize {
            let cz = lz >> 2;
            let fz = (lz & 3) as f32 * 0.25;
            let wz = wz0 + lz as i32;
            for lx in 0..16usize {
                let cx = lx >> 2;
                let fx = (lx & 3) as f32 * 0.25;
                let wx = wx0 + lx as i32;
                let biome = quart_biomes[(lz >> 2) * 4 + (lx >> 2)];

                // Trilinear interpolation for this column across all 16 vertical cells.
                for cy in 0..CELLS_Y {
                    let d000 = grid[gidx(cx, cz, cy)];
                    let d100 = grid[gidx(cx + 1, cz, cy)];
                    let d010 = grid[gidx(cx, cz + 1, cy)];
                    let d110 = grid[gidx(cx + 1, cz + 1, cy)];
                    let d001 = grid[gidx(cx, cz, cy + 1)];
                    let d101 = grid[gidx(cx + 1, cz, cy + 1)];
                    let d011 = grid[gidx(cx, cz + 1, cy + 1)];
                    let d111 = grid[gidx(cx + 1, cz + 1, cy + 1)];

                    let d00 = d000 + fx * (d100 - d000);
                    let d10 = d010 + fx * (d110 - d010);
                    let d01 = d001 + fx * (d101 - d001);
                    let d11 = d011 + fx * (d111 - d011);

                    let d0 = d00 + fz * (d10 - d00);
                    let d1 = d01 + fz * (d11 - d01);
                    let step = (d1 - d0) * 0.125;
                    let mut val = d0;
                    for dy in 0..8usize {
                        let y = cy * 8 + dy;
                        let yi = y as i32;
                        let mut sq = Self::squeeze(val);
                        if let (Some(b), Some((bx0, by0, bz0, bx1, by1, bz1))) = (beardifier, beard_box) {
                            if wx >= bx0 && wx <= bx1 && wz >= bz0 && wz <= bz1 && yi >= by0 && yi <= by1 {
                                sq += b.sample(wx, yi, wz);
                            }
                        }
                        col[y] = if sq > 0.0 {
                            ids.netherrack
                        } else if yi < SEA_LEVEL {
                            ids.lava
                        } else {
                            ids.air
                        };
                        val += step;
                    }
                }

                self.apply_surface_column(&mut col, wx, wz, biome);

                for y in 0..NOISE_HEIGHT as usize {
                    let st = col[y];
                    if st != ids.air {
                        chunk.set_raw(lx as i32, y as i32, lz as i32, st);
                    }
                }
            }
        }

        // 4. Apply vanilla `Carvers.NETHER_CAVE` carving mask (air >= SEA_LEVEL, lava < SEA_LEVEL, never bedrock).
        rine_worldgen::carver::with_nether_carving_mask(self.seed, pos.x, pos.z, |mask| {
            mask.visit(|lx, lz, bottom_y, top_y| {
                for y in (bottom_y..=top_y).rev() {
                    let cur = chunk.get(lx, y, lz);
                    if cur != ids.bedrock {
                        let repl = if y < SEA_LEVEL { ids.lava } else { ids.air };
                        chunk.set_raw(lx, y, lz, repl);
                    }
                }
            });
        });

        // 5. Deterministic Nether decoration (glowstone, fungi, basalt, ores, fire, magma).
        self.decorate_chunk(&mut chunk, pos, &quart_biomes);
        chunk.finish_bulk();
        chunk
    }

    fn apply_surface_column(&self, col: &mut [u16; NOISE_HEIGHT as usize], wx: i32, wz: i32, biome: NetherBiome) {
        let ids = &self.ids;
        let fx = wx as f64;
        let fz = wz as f64;
        let surface_depth_f = self.surface_noise.get_value_2d(fx, fz) as f64 * 2.75 + 3.0;
        let surface_depth = (surface_depth_f as i32).max(0);
        let hole = surface_depth <= 0;

        let patch = self.patch_noise.get_value_2d(fx, fz) as f64;
        let ss_layer = self.soul_sand_layer.get_value_2d(fx, fz) as f64;
        let gv_layer = self.gravel_layer.get_value_2d(fx, fz) as f64;
        let nr_noise = self.netherrack_noise.get_value_2d(fx, fz) as f64;
        let nw_noise = self.nether_wart_noise.get_value_2d(fx, fz) as f64;

        let mut stone_above = 0i32;
        for y in (0..NOISE_HEIGHT as usize).rev() {
            let yi = y as i32;
            let st = col[y];
            if st == ids.air || st == ids.lava {
                stone_above = 0;
                continue;
            }
            stone_above += 1;

            // Compute depth to ceiling below (for under_ceiling).
            let mut stone_below = 1i32;
            let mut yy = y;
            while yy > 0 && stone_below <= surface_depth + 2 {
                let prev = col[yy - 1];
                if prev == ids.air || prev == ids.lava {
                    break;
                }
                stone_below += 1;
                yy -= 1;
            }

            // Bedrock floor (y 0..4) and roof (y 123..127), matching `bedrock_floor.json` & `bedrock_roof.json`.
            if yi == 0 {
                col[y] = ids.bedrock;
                continue;
            } else if yi < 5 {
                let mut r = self.bedrock_floor_rng.at(wx, yi, wz);
                if (r.next_float() as f64) < (5 - yi) as f64 / 5.0 {
                    col[y] = ids.bedrock;
                    continue;
                }
            }
            if yi == 127 {
                col[y] = ids.bedrock;
                continue;
            } else if yi >= 123 {
                let mut r = self.bedrock_roof_rng.at(wx, yi, wz);
                if (r.next_float() as f64) < (yi - 122) as f64 / 5.0 {
                    col[y] = ids.bedrock;
                    continue;
                }
                col[y] = ids.netherrack;
                continue;
            }

            let on_floor = stone_above == 1;
            let under_floor = stone_above <= 1 + surface_depth;
            let under_ceiling = stone_below <= 1 + surface_depth;

            match biome {
                NetherBiome::BasaltDeltas => {
                    if under_ceiling {
                        col[y] = ids.basalt;
                        continue;
                    }
                    if under_floor {
                        if patch >= -0.012 && yi + stone_above >= 30 && yi + stone_above < 35 {
                            col[y] = ids.gravel;
                        } else if self.nether_state_selector.get_value(fx, yi as f64, fz) >= 0.0 {
                            col[y] = ids.basalt;
                        } else {
                            col[y] = ids.blackstone;
                        }
                        continue;
                    }
                }
                NetherBiome::SoulSandValley => {
                    if under_ceiling {
                        if self.nether_state_selector.get_value(fx, yi as f64, fz) >= 0.0 {
                            col[y] = ids.soul_sand;
                        } else {
                            col[y] = ids.soul_soil;
                        }
                        continue;
                    }
                    if under_floor {
                        if patch >= -0.012 && yi + stone_above >= 30 && yi + stone_above < 35 {
                            col[y] = ids.gravel;
                        } else if self.nether_state_selector.get_value(fx, yi as f64, fz) >= 0.0 {
                            col[y] = ids.soul_sand;
                        } else {
                            col[y] = ids.soul_soil;
                        }
                        continue;
                    }
                }
                NetherBiome::WarpedForest => {
                    if on_floor {
                        if yi < 32 && hole {
                            col[y] = ids.lava;
                            continue;
                        }
                        if yi >= 31 && nr_noise < 0.54 {
                            col[y] = if nw_noise >= 1.17 { ids.warped_wart_block } else { ids.warped_nylium };
                            continue;
                        }
                    }
                }
                NetherBiome::CrimsonForest => {
                    if on_floor {
                        if yi < 32 && hole {
                            col[y] = ids.lava;
                            continue;
                        }
                        if yi >= 31 && nr_noise < 0.54 {
                            col[y] = if nw_noise >= 1.17 { ids.nether_wart_block } else { ids.crimson_nylium };
                            continue;
                        }
                    }
                }
                NetherBiome::NetherWastes => {
                    if on_floor && yi < 32 && hole {
                        col[y] = ids.lava;
                        continue;
                    }
                    if under_floor && ss_layer >= -0.012 {
                        if !hole && yi + stone_above >= 30 && yi + stone_above < 35 {
                            col[y] = ids.soul_sand;
                        }
                        continue;
                    }
                    if on_floor && yi >= 31 && yi + stone_above < 35 && gv_layer >= -0.012 && (yi >= 32 || !hole) {
                        col[y] = ids.gravel;
                        continue;
                    }
                }
            }
        }
    }

    fn decorate_chunk(&self, chunk: &mut Chunk, pos: ChunkPos, quart_biomes: &[NetherBiome; 16]) {
        super::nether_decor::decorate_chunk(chunk, pos, self.seed, &self.ids, quart_biomes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nether_generator_applies_nether_cave_carver() {
        let gen = NetherGenerator::new(12345);
        let mut saw_carved_air = false;
        let mut saw_carved_lava = false;
        for cx in 0..6 {
            for cz in 0..6 {
                let chunk = gen.generate(ChunkPos::new(cx, cz));
                // Bedrock at y=0 and y=127 must never be carved.
                for lx in 0..16 {
                    for lz in 0..16 {
                        assert_eq!(chunk.get(lx, 0, lz), gen.ids.bedrock);
                        assert_eq!(chunk.get(lx, 127, lz), gen.ids.bedrock);
                    }
                }
                rine_worldgen::carver::with_nether_carving_mask(12345, cx, cz, |mask| {
                    mask.visit(|lx, lz, bottom_y, top_y| {
                        for y in bottom_y..=top_y {
                            let st = chunk.get(lx, y, lz);
                            if y >= SEA_LEVEL && st == gen.ids.air {
                                saw_carved_air = true;
                            }
                            if y < SEA_LEVEL && st == gen.ids.lava {
                                saw_carved_lava = true;
                            }
                        }
                    });
                });
            }
        }
        assert!(saw_carved_air, "expected carved air tunnels above lava sea level");
        assert!(saw_carved_lava, "expected carved lava tunnels below lava sea level");
    }

    #[test]
    fn nether_generator_places_vanilla_features_across_all_5_biomes() {
        let gen = NetherGenerator::new(2024);
        let ids = &gen.ids;
        let mut seen_biomes = [false; 5];
        let mut counts = [0usize; 5]; // chunks sampled per biome (cap 6 each)

        let mut saw_glowstone = false;
        let mut saw_quartz = false;
        let mut saw_gold = false;
        let mut saw_blackstone = false;
        let mut saw_gravel = false;
        let mut saw_magma = false;
        let mut saw_debris = false;
        let mut saw_crimson_stem = false;
        let mut saw_warped_stem = false;
        let mut saw_weeping_vine = false;
        let mut saw_twisting_vine = false;
        let mut saw_basalt = false;
        let mut saw_soul_sand = false;

        for cz in -32..=32i32 {
            for cx in -32..=32i32 {
                if counts.iter().all(|&c| c >= 6) {
                    break;
                }
                let b = gen.biome_at_quart(cx * 4 + 2, cz * 4 + 2);
                let bi = b as usize;
                if counts[bi] >= 6 {
                    continue;
                }
                seen_biomes[bi] = true;
                counts[bi] += 1;

                let c = gen.generate(ChunkPos::new(cx, cz));
                for y in 1..126i32 {
                    for z in 0..16i32 {
                        for x in 0..16i32 {
                            let st = c.get(x, y, z);
                            if st == ids.glowstone { saw_glowstone = true; }
                            else if st == ids.nether_quartz_ore { saw_quartz = true; }
                            else if st == ids.nether_gold_ore { saw_gold = true; }
                            else if st == ids.blackstone { saw_blackstone = true; }
                            else if st == ids.gravel { saw_gravel = true; }
                            else if st == ids.magma_block { saw_magma = true; }
                            else if st == ids.crimson_stem { saw_crimson_stem = true; }
                            else if st == ids.warped_stem { saw_warped_stem = true; }
                            else if st == ids.weeping_vines_plant || ids.weeping_vines_aged.contains(&st) {
                                saw_weeping_vine = true;
                            } else if st == ids.twisting_vines_plant || ids.twisting_vines_aged.contains(&st) {
                                saw_twisting_vine = true;
                            } else if st == ids.basalt { saw_basalt = true; }
                            else if st == ids.soul_sand { saw_soul_sand = true; }
                            else if st == ids.ancient_debris {
                                saw_debris = true;
                                // Ancient debris has discard_chance_on_air_exposure = 1.0 -> NEVER adjacent to air!
                                if (1..15).contains(&x) && (1..15).contains(&z) {
                                    assert_ne!(c.get(x - 1, y, z), ids.air, "ancient_debris exposed to air");
                                    assert_ne!(c.get(x + 1, y, z), ids.air, "ancient_debris exposed to air");
                                    assert_ne!(c.get(x, y - 1, z), ids.air, "ancient_debris exposed to air");
                                    assert_ne!(c.get(x, y + 1, z), ids.air, "ancient_debris exposed to air");
                                    assert_ne!(c.get(x, y, z - 1), ids.air, "ancient_debris exposed to air");
                                    assert_ne!(c.get(x, y, z + 1), ids.air, "ancient_debris exposed to air");
                                }
                            }
                        }
                    }
                }
            }
        }

        assert!(seen_biomes.iter().all(|&v| v), "expected all 5 Nether biomes, got {seen_biomes:?}");
        assert!(saw_glowstone, "expected glowstone clusters");
        assert!(saw_quartz, "expected nether quartz ore");
        assert!(saw_gold, "expected nether gold ore");
        assert!(saw_blackstone, "expected blackstone veins/blobs");
        assert!(saw_gravel, "expected gravel veins");
        assert!(saw_magma, "expected magma ore/delta rim");
        assert!(saw_debris, "expected ancient_debris (non-air-exposed)");
        assert!(saw_crimson_stem, "expected crimson huge fungus");
        assert!(saw_warped_stem, "expected warped huge fungus");
        assert!(saw_weeping_vine, "expected weeping vines in crimson forest");
        assert!(saw_twisting_vine, "expected twisting vines in warped forest");
        assert!(saw_basalt, "expected basalt pillars/columns/blobs");
        assert!(saw_soul_sand, "expected soul sand veins");
    }
}
