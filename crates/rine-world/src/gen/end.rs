//! Vanilla Minecraft 26.3 The End terrain, biomes, obsidian spikes, podium,
//! chorus plants, and outer end gateways.
//!
//! Follows `vanilla-data/generated/data/minecraft/worldgen/noise_settings/end.json`,
//! `EndIslandFunction.java`, `TheEndBiomeSource.java`, `EndSpikeFeature.java`,
//! `EndPodiumFeature.java`, and `EndPlatformFeature.java`.

use crate::chunk::{BlockEntity, Chunk, ChunkPos};
use crate::dim::DimensionId;
use rine_protocol::nbt::Tag;
use rine_worldgen::feature::rng::WorldgenRng;
use rine_worldgen::noise::{BlendedNoise, SimplexNoise};
use rine_worldgen::random::{AnyRng, Legacy, Rng};

const NOISE_HEIGHT: i32 = 128;
const CELL_XZ: i32 = 8;
const CELL_Y: i32 = 4;
const CELLS_XZ: usize = 2;
const CELLS_Y: usize = (NOISE_HEIGHT / CELL_Y) as usize; // 32

/// Vanilla 26.3 `EndSpikeFeature.EndSpike` geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EndSpikeSpec {
    pub center_x: i32,
    pub center_z: i32,
    pub radius: i32,
    pub height: i32,
    pub guarded: bool,
}

/// Computes the exact 10 vanilla obsidian spikes for `seed` (`EndSpikeFeature.SpikeCacheLoader`).
pub fn end_spikes_for_seed(seed: i64) -> [EndSpikeSpec; 10] {
    let mut seed_rng = Legacy::new(seed);
    let key = seed_rng.next_long() & 65535;
    let mut rng = Legacy::new(key);
    let mut sizes = [0i32, 1, 2, 3, 4, 5, 6, 7, 8, 9];
    // Vanilla `Util.shuffle`: Fisher-Yates from end to 1 (`nextInt(i)`).
    for i in (1..10).rev() {
        let j = rng.next_int_bound((i + 1) as i32) as usize;
        sizes.swap(i, j);
    }
    let mut out = [EndSpikeSpec { center_x: 0, center_z: 0, radius: 2, height: 76, guarded: false }; 10];
    for i in 0..10 {
        let angle = 2.0 * (-std::f64::consts::PI + (std::f64::consts::PI / 10.0) * (i as f64));
        let cx = (42.0 * angle.cos()).floor() as i32;
        let cz = (42.0 * angle.sin()).floor() as i32;
        let size = sizes[i];
        out[i] = EndSpikeSpec {
            center_x: cx,
            center_z: cz,
            radius: 2 + size / 3,
            height: 76 + size * 3,
            guarded: size == 1 || size == 2,
        };
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum EndBiome {
    TheEnd = 0,
    EndHighlands = 1,
    EndMidlands = 2,
    SmallEndIslands = 3,
    EndBarrens = 4,
}

impl EndBiome {
    const NAMES: [&'static str; 5] = [
        "minecraft:the_end",
        "minecraft:end_highlands",
        "minecraft:end_midlands",
        "minecraft:small_end_islands",
        "minecraft:end_barrens",
    ];
}

struct EndIds {
    air: u16,
    end_stone: u16,
    obsidian: u16,
    bedrock: u16,
    fire: u16,
    end_gateway: u16,
    end_gateway_be_type: u32,
    /// Precomputed 64-entry chorus_plant connection LUT: `(down | up<<1 | north<<2 | east<<3 | south<<4 | west<<5)`.
    chorus_plant_states: [u16; 64],
    chorus_plant_block: u16,
    chorus_flower_block: u16,
    chorus_flower_age5: u16,
    iron_bars_states: [u16; 16],
}

pub struct EndGenerator {
    seed: i64,
    island_noise: SimplexNoise,
    blended: BlendedNoise,
    spikes: [EndSpikeSpec; 10],
    biome_ids: [u8; 5],
    ids: EndIds,
}

impl EndGenerator {
    pub const BIOME_NAMES: [&'static str; 5] = EndBiome::NAMES;

    #[inline]
    pub fn seed(&self) -> i64 {
        self.seed
    }

    #[inline]
    pub fn biome_name_at(&self, bx: i32, bz: i32) -> &'static str {
        EndBiome::NAMES[self.biome_for_chunk(bx >> 4, bz >> 4) as usize]
    }

    #[inline]
    pub fn biome_id_at(&self, bx: i32, bz: i32) -> u8 {
        self.biome_ids[self.biome_for_chunk(bx >> 4, bz >> 4) as usize]
    }

    /// Exact End terrain surface height at `(bx, bz)` for End City placement (`EndCityStructure.getYPositionForFeature`).
    pub fn surface_height(&self, bx: i32, bz: i32) -> i32 {
        let islands = self.islands_density(bx, bz);
        for cy in (0..CELLS_Y as i32).rev() {
            let y_top = (cy + 1) * CELL_Y;
            let y_bot = cy * CELL_Y;
            let d_top = Self::squeeze(self.cell_density(islands, bx, y_top, bz));
            let d_bot = Self::squeeze(self.cell_density(islands, bx, y_bot, bz));
            if d_top > 0.0 || d_bot > 0.0 {
                for dy in (0..CELL_Y).rev() {
                    let t = (dy as f32) / (CELL_Y as f32);
                    if d_bot + (d_top - d_bot) * t > 0.0 {
                        return y_bot + dy + 1;
                    }
                }
            }
        }
        0
    }

    pub fn new(seed: i64) -> Self {
        let data = rine_data::init();
        let b = &data.blocks;
        let reg = data.registries.synced("minecraft:worldgen/biome");
        let dft = |n: &str| b.default_state(n);

        let mut biome_ids = [0u8; 5];
        for (i, name) in EndBiome::NAMES.iter().enumerate() {
            biome_ids[i] = reg.id(name).unwrap_or(0) as u8;
        }

        // Precompute the 16 horizontal connection bitmasks for iron_bars (N=1, S=2, W=4, E=8).
        let mut iron_bars_states = [dft("iron_bars"); 16];
        for mask in 0..16usize {
            let n = (mask & 1) != 0;
            let s = (mask & 2) != 0;
            let w = (mask & 4) != 0;
            let e = (mask & 8) != 0;
            let spec = format!("minecraft:iron_bars[east={e},north={n},south={s},waterlogged=false,west={w}]");
            if let Some(st) = b.parse_state(&spec) {
                iron_bars_states[mask] = st;
            }
        }

        // Precompute the 64 6-direction connection states of `chorus_plant`.
        let mut chorus_plant_states = [dft("chorus_plant"); 64];
        for mask in 0..64usize {
            let b = |bit: usize| (mask & (1 << bit)) != 0;
            let spec = format!(
                "minecraft:chorus_plant[down={},east={},north={},south={},up={},west={}]",
                b(0), b(3), b(2), b(4), b(1), b(5)
            );
            if let Some(st) = data.blocks.parse_state(&spec) {
                chorus_plant_states[mask] = st;
            }
        }
        let chorus_flower_age5 = b
            .parse_state("minecraft:chorus_flower[age=5]")
            .unwrap_or_else(|| dft("chorus_flower"));
        let chorus_plant_block = b.block("minecraft:chorus_plant").map_or(0, |info| info.id as u16);
        let chorus_flower_block = b.block("minecraft:chorus_flower").map_or(0, |info| info.id as u16);
        let end_gateway_be_type = data
            .registries
            .id("minecraft:block_entity_type", "minecraft:end_gateway")
            .unwrap_or(0);

        let ids = EndIds {
            air: dft("air"),
            end_stone: dft("end_stone"),
            obsidian: dft("obsidian"),
            bedrock: dft("bedrock"),
            fire: dft("fire"),
            end_gateway: dft("end_gateway"),
            end_gateway_be_type,
            chorus_plant_states,
            chorus_plant_block,
            chorus_flower_block,
            chorus_flower_age5,
            iron_bars_states,
        };

        // Vanilla `RandomState.createEndIslandRandom`: `new LegacyRandomSource(seed)` -> `consumeCount(17292)` -> `new SimplexNoise(rng, true)`.
        let mut island_rng = Legacy::new(seed);
        island_rng.consume_count(17292);
        let island_noise = SimplexNoise::new_discard_offset(&mut island_rng);

        // Vanilla `end/base_3d_noise.json`: `old_blended_noise` with `legacy_random_source = true`.
        let mut blended_rng = AnyRng::new_legacy(seed);
        let blended = BlendedNoise::new(&mut blended_rng, 0.25, 0.25, 80.0, 160.0, 4.0);
        let spikes = end_spikes_for_seed(seed);

        Self { seed, island_noise, blended, spikes, biome_ids, ids }
    }

    pub fn spikes(&self) -> &[EndSpikeSpec; 10] {
        &self.spikes
    }

    /// Exact port of `EndIslandFunction.getHeightValue(SimplexNoise, int sectionX, int sectionZ)`.
    fn outer_island_height(&self, section_x: i32, section_z: i32) -> f32 {
        let chunk_x = section_x / 2;
        let chunk_z = section_z / 2;
        let sub_x = section_x % 2;
        let sub_z = section_z % 2;
        let mut doffs = -100.0f32;
        for xo in -12..=12i32 {
            for zo in -12..=12i32 {
                let tcx = (chunk_x + xo) as i64;
                let tcz = (chunk_z + zo) as i64;
                if tcx * tcx + tcz * tcz > 4096 && self.island_noise.get_value_2d(tcx as f64, tcz as f64) < -0.9 {
                    let island_size = ((tcx.abs() as f32) * 3439.0 + (tcz.abs() as f32) * 147.0) % 13.0 + 9.0;
                    let xd = (sub_x - xo * 2) as f32;
                    let zd = (sub_z - zo * 2) as f32;
                    let new_doffs = (100.0 - (xd * xd + zd * zd).sqrt() * island_size).clamp(-100.0, 80.0);
                    if new_doffs > doffs {
                        doffs = new_doffs;
                    }
                }
            }
        }
        doffs
    }

    /// Exact port of `density_function/end/islands.json`.
    #[inline]
    fn islands_density(&self, bx: i32, bz: i32) -> f32 {
        let dist = ((bx as f32) * (bx as f32) + (bz as f32) * (bz as f32)).sqrt();
        let central = ((100.0 - dist).clamp(-100.0, 80.0) - 8.0) * 0.007_812_5;
        let outer = (self.outer_island_height(bx / 8, bz / 8) - 8.0) / 128.0;
        central.max(outer)
    }

    /// Exact port of `TheEndBiomeSource.getNoiseBiome`.
    fn biome_for_chunk(&self, cx: i32, cz: i32) -> EndBiome {
        let cxl = cx as i64;
        let czl = cz as i64;
        if cxl * cxl + czl * czl <= 4096 {
            return EndBiome::TheEnd;
        }
        let weird_x = (cx * 2 + 1) * 8;
        let weird_z = (cz * 2 + 1) * 8;
        let h = self.islands_density(weird_x, weird_z);
        if h > 0.25 {
            EndBiome::EndHighlands
        } else if h >= -0.0625 {
            EndBiome::EndMidlands
        } else if h < -0.21875 {
            EndBiome::SmallEndIslands
        } else {
            EndBiome::EndBarrens
        }
    }

    #[inline]
    fn cell_density(&self, islands: f32, bx: i32, by: i32, bz: i32) -> f32 {
        let sloped = islands + self.blended.compute(bx, by, bz);
        // Upper slide: gradient y 56..312 from 1.0 to 0.0 -> lerp(alpha, -23.4375, sloped)
        let alpha_top = (((312 - by) as f32) / 256.0).clamp(0.0, 1.0);
        let upper = -23.4375 + alpha_top * (sloped - (-23.4375));
        // Lower slide: gradient y 4..32 from 0.0 to 1.0 -> lerp(alpha, -0.234375, upper)
        let alpha_bot = (((by - 4) as f32) / 28.0).clamp(0.0, 1.0);
        (-0.234375 + alpha_bot * (upper - (-0.234375))) * 0.64
    }

    #[inline]
    fn squeeze(v: f32) -> f32 {
        let c = v.clamp(-1.0, 1.0);
        c * 0.5 - c * c * c / 24.0
    }

    pub fn generate(&self, pos: ChunkPos) -> Chunk {
        self.generate_with_beardifier::<rine_worldgen::overworld::NoAdjuster>(pos, None)
    }

    /// Generates an End chunk with optional Vanilla 26.3 `Beardifier` terrain adaptation
    /// (`end.json`: `add(squeeze(interpolated(...)), beardifier)`), including vegetal decoration.
    pub fn generate_with_beardifier<A: rine_worldgen::overworld::DensityAdjuster>(
        &self,
        pos: ChunkPos,
        beardifier: Option<&A>,
    ) -> Chunk {
        let mut chunk = self.generate_terrain_and_pre_structures(pos, beardifier);
        self.finish_vegetal_decoration(&mut chunk);
        chunk
    }

    /// Generates End terrain + pre-structure features (spikes, small islands, return gateways),
    /// stopping before step 9 `VEGETAL_DECORATION` (`chorus_plant`) so `SURFACE_STRUCTURES`
    /// (`end_city`) run first as in Vanilla 26.3.
    pub fn generate_terrain_and_pre_structures<A: rine_worldgen::overworld::DensityAdjuster>(
        &self,
        pos: ChunkPos,
        beardifier: Option<&A>,
    ) -> Chunk {
        let mut chunk = Chunk::new_for(pos, DimensionId::End);
        let wx0 = pos.x * 16;
        let wz0 = pos.z * 16;
        let beard_box = beardifier.and_then(|b| b.affected_box());

        // 1. Biomes (`TheEndBiomeSource` is uniform per chunk!).
        let biome = self.biome_for_chunk(pos.x, pos.z);
        chunk.fill_biome(self.biome_ids[biome as usize]);

        // 2. Sample 3 x 33 x 3 density corners (cell_xz=8, cell_y=4, height=128).
        let mut islands_grid = [0.0f32; 9];
        for cz in 0..=CELLS_XZ {
            let bz = wz0 + (cz as i32) * CELL_XZ;
            for cx in 0..=CELLS_XZ {
                let bx = wx0 + (cx as i32) * CELL_XZ;
                islands_grid[cz * 3 + cx] = self.islands_density(bx, bz);
            }
        }

        // Fast skip for pure-void chunks between main island and outer islands (unless beardifier affects this chunk).
        let any_possible_land = islands_grid.iter().any(|&v| v > -0.82) || beard_box.is_some();
        if any_possible_land {
            let mut grid = [0.0f32; 9 * (CELLS_Y + 1)];
            let gidx = |cx: usize, cz: usize, cy: usize| (cz * 3 + cx) * (CELLS_Y + 1) + cy;
            for cz in 0..=CELLS_XZ {
                let bz = wz0 + (cz as i32) * CELL_XZ;
                for cx in 0..=CELLS_XZ {
                    let bx = wx0 + (cx as i32) * CELL_XZ;
                    let isl = islands_grid[cz * 3 + cx];
                    for cy in 0..=CELLS_Y {
                        let by = (cy as i32) * CELL_Y;
                        grid[gidx(cx, cz, cy)] = self.cell_density(isl, bx, by, bz);
                    }
                }
            }

            let es = self.ids.end_stone;
            for lz in 0..16usize {
                let cz = lz >> 3;
                let fz = (lz & 7) as f32 * 0.125;
                for lx in 0..16usize {
                    let cx = lx >> 3;
                    let fx = (lx & 7) as f32 * 0.125;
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
                        let step = (d1 - d0) * 0.25;
                        let mut val = d0;
                        for dy in 0..4usize {
                            let yi = (cy * 4 + dy) as i32;
                            let mut sq = Self::squeeze(val);
                            if let (Some(b), Some((bx0, by0, bz0, bx1, by1, bz1))) = (beardifier, beard_box) {
                                let wx = wx0 + lx as i32;
                                let wz = wz0 + lz as i32;
                                if wx >= bx0 && wx <= bx1 && wz >= bz0 && wz <= bz1 && yi >= by0 && yi <= by1 {
                                    sq += b.sample(wx, yi, wz);
                                }
                            }
                            if sq > 0.0 {
                                chunk.set_raw(lx as i32, yi, lz as i32, es);
                            }
                            val += step;
                        }
                    }
                }
            }
        }

        // 3. Place intersecting obsidian spikes (`EndSpikeFeature`, clipped to this chunk so parallel gen is 100% deterministic).
        self.place_spikes_in_chunk(&mut chunk, wx0, wz0);

        // 4. Small floating End islands (`EndIslandFeature` / `end_island_decorated`, step 4 RAW_GENERATION in `small_end_islands`).
        self.place_small_end_islands(&mut chunk, pos);

        // 5. Outer End return gateways (`EndGatewayFeature` / `end_gateway_return`, step 4 SURFACE_STRUCTURES in `end_highlands`).
        self.place_end_gateways(&mut chunk, pos);

        chunk.finish_bulk();
        chunk
    }

    /// Runs step 9 `VEGETAL_DECORATION` (`ChorusPlantFeature`) after `SURFACE_STRUCTURES`.
    pub fn finish_vegetal_decoration(&self, chunk: &mut Chunk) {
        let pos = chunk.pos;
        if self.biome_for_chunk(pos.x, pos.z) == EndBiome::EndHighlands && chunk.sections.iter().any(|s| s.non_air > 0) {
            self.place_chorus_plants(chunk, pos);
            chunk.finish_bulk();
        }
    }

    fn place_spikes_in_chunk(&self, chunk: &mut Chunk, wx0: i32, wz0: i32) {
        let ids = &self.ids;
        for spike in &self.spikes {
            let r = spike.radius;
            let bound = r.max(2);
            if spike.center_x + bound < wx0 || spike.center_x - bound > wx0 + 15 {
                continue;
            }
            if spike.center_z + bound < wz0 || spike.center_z - bound > wz0 + 15 {
                continue;
            }
            let r2_plus_1 = r * r + 1;
            let x_lo = (spike.center_x - r).max(wx0);
            let x_hi = (spike.center_x + r).min(wx0 + 15);
            let z_lo = (spike.center_z - r).max(wz0);
            let z_hi = (spike.center_z + r).min(wz0 + 15);
            for wz in z_lo..=z_hi {
                let dz = wz - spike.center_z;
                for wx in x_lo..=x_hi {
                    let dx = wx - spike.center_x;
                    let inside = dx * dx + dz * dz <= r2_plus_1;
                    let lx = wx - wx0;
                    let lz = wz - wz0;
                    for y in 0..=(spike.height + 10).min(255) {
                        if inside && y < spike.height {
                            chunk.set_raw(lx, y, lz, ids.obsidian);
                        } else if y > 65 {
                            chunk.set_raw(lx, y, lz, ids.air);
                        }
                    }
                }
            }
            if spike.guarded {
                for dx in -2..=2i32 {
                    let wx = spike.center_x + dx;
                    if wx < wx0 || wx > wx0 + 15 {
                        continue;
                    }
                    for dz in -2..=2i32 {
                        let wz = spike.center_z + dz;
                        if wz < wz0 || wz > wz0 + 15 {
                            continue;
                        }
                        for dy in 0..=3i32 {
                            let is_x = dx.abs() == 2;
                            let is_z = dz.abs() == 2;
                            let top = dy == 3;
                            if is_x || is_z || top {
                                let x_edge = dx == -2 || dx == 2 || top;
                                let z_edge = dz == -2 || dz == 2 || top;
                                let mut mask = 0usize;
                                if x_edge && dz != -2 { mask |= 1; } // north
                                if x_edge && dz != 2 { mask |= 2; }  // south
                                if z_edge && dx != -2 { mask |= 4; } // west
                                if z_edge && dx != 2 { mask |= 8; }  // east
                                chunk.set_raw(wx - wx0, spike.height + dy, wz - wz0, ids.iron_bars_states[mask]);
                            }
                        }
                    }
                }
            }
            // Top bedrock base + fire (EndCrystal entity is spawned by EnderDragonFight).
            if (wx0..wx0 + 16).contains(&spike.center_x) && (wz0..wz0 + 16).contains(&spike.center_z) {
                let lx = spike.center_x - wx0;
                let lz = spike.center_z - wz0;
                chunk.set_raw(lx, spike.height, lz, ids.bedrock);
                chunk.set_raw(lx, spike.height + 1, lz, ids.fire);
            }
        }
    }

    /// Vanilla `EndIslandFeature` + `EndPlacements.END_ISLAND_DECORATED` (`small_end_islands`, step 0):
    /// `RarityFilter(14)`, `countExtra(1, 0.25, 1)`, `InSquare`, `HeightRange(55..=70)`.
    fn place_small_end_islands(&self, chunk: &mut Chunk, pos: ChunkPos) {
        let wx0 = pos.x * 16;
        let wz0 = pos.z * 16;
        let es = self.ids.end_stone;
        let mut rng = WorldgenRng::new(0);
        for dcz in -1..=1i32 {
            for dcx in -1..=1i32 {
                let scx = pos.x + dcx;
                let scz = pos.z + dcz;
                if self.biome_for_chunk(scx, scz) != EndBiome::SmallEndIslands {
                    continue;
                }
                let swx = scx * 16;
                let swz = scz * 16;
                let deco = rng.set_decoration_seed(self.seed, swx, swz);
                // `small_end_islands.json`: step 0 (`raw_generation`), index 0 (`end_island_decorated`).
                rng.set_feature_seed(deco, 0, 0);
                // RarityFilter(14)
                if rng.next_float() >= 1.0f32 / 14.0f32 {
                    continue;
                }
                // PlacementUtils.countExtra(1, 0.25F, 1) -> WeightedListInt([(1, 3), (2, 1)])
                let count = if rng.next_int_bound(4) < 3 { 1 } else { 2 };
                for _ in 0..count {
                    let ox = swx + rng.next_int_bound(16);
                    let oz = swz + rng.next_int_bound(16);
                    let oy = 55 + rng.next_int_bound(16); // Uniform(55, 70)
                    let mut size = rng.next_int_bound(3) as f32 + 4.0f32;
                    let mut y = oy;
                    while size > 0.5f32 {
                        let r_min = (-size).floor() as i32;
                        let r_max = size.ceil() as i32;
                        let r2 = (size + 1.0f32) * (size + 1.0f32);
                        for dx in r_min..=r_max {
                            let wx = ox + dx;
                            if wx < wx0 || wx >= wx0 + 16 {
                                continue;
                            }
                            for dz in r_min..=r_max {
                                let wz = oz + dz;
                                if wz < wz0 || wz >= wz0 + 16 {
                                    continue;
                                }
                                if ((dx * dx + dz * dz) as f32) <= r2 && (0..256).contains(&y) {
                                    chunk.set_raw(wx - wx0, y, wz - wz0, es);
                                }
                            }
                        }
                        size -= rng.next_int_bound(2) as f32 + 0.5f32;
                        y -= 1;
                    }
                }
            }
        }
    }

    /// Vanilla `EndGatewayFeature` + `EndPlacements.END_GATEWAY_RETURN` (`end_highlands`, step 4):
    /// `RarityFilter(700)`, `InSquare`, `Heightmap(MOTION_BLOCKING)`, `Offset(0, Uniform(3, 9), 0)`.
    fn place_end_gateways(&self, chunk: &mut Chunk, pos: ChunkPos) {
        let wx0 = pos.x * 16;
        let wz0 = pos.z * 16;
        let ids = &self.ids;
        let mut rng = WorldgenRng::new(0);
        for dcz in -1..=1i32 {
            for dcx in -1..=1i32 {
                let scx = pos.x + dcx;
                let scz = pos.z + dcz;
                if self.biome_for_chunk(scx, scz) != EndBiome::EndHighlands {
                    continue;
                }
                let swx = scx * 16;
                let swz = scz * 16;
                let deco = rng.set_decoration_seed(self.seed, swx, swz);
                // `end_highlands.json`: step 4 (`surface_structures`), index 0 (`end_gateway_return`).
                rng.set_feature_seed(deco, 0, 4);
                // RarityFilter(700)
                if rng.next_float() >= 1.0f32 / 700.0f32 {
                    continue;
                }
                let ox = swx + rng.next_int_bound(16);
                let oz = swz + rng.next_int_bound(16);
                // Quick bounding rejection before surface height query.
                if ox + 1 < wx0 || ox - 1 >= wx0 + 16 || oz + 1 < wz0 || oz - 1 >= wz0 + 16 {
                    continue;
                }
                let surface = if scx == pos.x && scz == pos.z {
                    self.chunk_motion_blocking(chunk, ox - wx0, oz - wz0)
                } else {
                    self.surface_height(ox, oz)
                };
                if surface <= 0 {
                    continue;
                }
                let oy = surface + rng.next_int_between(3, 9);
                for dz in -1..=1i32 {
                    let wz = oz + dz;
                    if wz < wz0 || wz >= wz0 + 16 {
                        continue;
                    }
                    for dy in -2..=2i32 {
                        let y = oy + dy;
                        if !(0..256).contains(&y) {
                            continue;
                        }
                        for dx in -1..=1i32 {
                            let wx = ox + dx;
                            if wx < wx0 || wx >= wx0 + 16 {
                                continue;
                            }
                            let same_x = dx == 0;
                            let same_y = dy == 0;
                            let same_z = dz == 0;
                            let is_end = dy.abs() == 2;
                            let lx = wx - wx0;
                            let lz = wz - wz0;
                            if same_x && same_y && same_z {
                                chunk.set_raw(lx, y, lz, ids.end_gateway);
                                // EndFeatures.END_GATEWAY_RETURN: knownExit(ServerLevel.END_SPAWN_POINT (100, 50, 0), true)
                                let mut nbt = Tag::compound();
                                nbt.put("id", Tag::String("minecraft:end_gateway".into()));
                                nbt.put("x", Tag::Int(wx));
                                nbt.put("y", Tag::Int(y));
                                nbt.put("z", Tag::Int(wz));
                                nbt.put("Age", Tag::Long(0));
                                nbt.put("ExactTeleport", Tag::Byte(1));
                                nbt.put("exit_portal", Tag::IntArray(vec![100, 50, 0]));
                                chunk.block_entities.push(BlockEntity {
                                    x: lx as u8,
                                    y: y as i16,
                                    z: lz as u8,
                                    type_id: ids.end_gateway_be_type,
                                    nbt: Some(nbt),
                                });
                            } else if same_y {
                                chunk.set_raw(lx, y, lz, ids.air);
                            } else if (is_end && same_x && same_z) || ((same_x || same_z) && !is_end) {
                                chunk.set_raw(lx, y, lz, ids.bedrock);
                            } else {
                                chunk.set_raw(lx, y, lz, ids.air);
                            }
                        }
                    }
                }
            }
        }
    }

    #[inline]
    fn chunk_motion_blocking(&self, chunk: &Chunk, lx: i32, lz: i32) -> i32 {
        for y in (0..NOISE_HEIGHT).rev() {
            if chunk.get(lx, y, lz) != self.ids.air {
                return y + 1;
            }
        }
        0
    }

    /// Vanilla `ChorusPlantFeature` (`ChorusFlowerBlock.generatePlant`) + `EndPlacements.CHORUS_PLANT`
    /// (`end_highlands`, step 9 `vegetal_decoration`): `Count(Uniform(0, 4))`, `InSquare`, `Heightmap(MOTION_BLOCKING)`.
    fn place_chorus_plants(&self, chunk: &mut Chunk, pos: ChunkPos) {
        let wx0 = pos.x * 16;
        let wz0 = pos.z * 16;
        let mut rng = WorldgenRng::new(0);
        let deco = rng.set_decoration_seed(self.seed, wx0, wz0);
        // `end_highlands.json`: step 9 (`vegetal_decoration`), index 0 (`chorus_plant`).
        rng.set_feature_seed(deco, 0, 9);
        let count = rng.next_int_between(0, 4);
        for _ in 0..count {
            let lx = rng.next_int_bound(16);
            let lz = rng.next_int_bound(16);
            let y = self.chunk_motion_blocking(chunk, lx, lz);
            if y <= 0 || y >= 255 {
                continue;
            }
            if chunk.get(lx, y, lz) != self.ids.air || chunk.get(lx, y - 1, lz) != self.ids.end_stone {
                continue;
            }
            let st = self.chorus_connections(chunk, lx, y, lz);
            chunk.set_raw(lx, y, lz, st);
            self.grow_chorus_recursive(chunk, (lx, y, lz), &mut rng, (lx, y, lz), 8, 0);
        }
    }

    fn grow_chorus_recursive(
        &self,
        chunk: &mut Chunk,
        cur: (i32, i32, i32),
        rng: &mut WorldgenRng,
        start: (i32, i32, i32),
        max_spread: i32,
        depth: i32,
    ) {
        const HORIZ: [(i32, i32); 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)];
        let mut height = rng.next_int_bound(4) + 1;
        if depth == 0 {
            height += 1;
        }
        for i in 0..height {
            let ty = cur.1 + i + 1;
            if ty >= 255 || !self.chorus_neighbors_empty(chunk, cur.0, ty, cur.2, None) {
                return;
            }
            let st_t = self.chorus_connections(chunk, cur.0, ty, cur.2);
            chunk.set_raw(cur.0, ty, cur.2, st_t);
            let st_b = self.chorus_connections(chunk, cur.0, ty - 1, cur.2);
            chunk.set_raw(cur.0, ty - 1, cur.2, st_b);
        }

        let mut placed_stem = false;
        if depth < 4 {
            let mut stems = rng.next_int_bound(4);
            if depth == 0 {
                stems += 1;
            }
            for _ in 0..stems {
                let dir_idx = rng.next_int_bound(4) as usize;
                let (dx, dz) = HORIZ[dir_idx];
                let opp = (dir_idx + 2) & 3;
                let (tx, ty, tz) = (cur.0 + dx, cur.1 + height, cur.2 + dz);
                if (0..16).contains(&tx)
                    && (0..16).contains(&tz)
                    && (0..255).contains(&ty)
                    && (tx - start.0).abs() < max_spread
                    && (tz - start.2).abs() < max_spread
                    && chunk.get(tx, ty, tz) == self.ids.air
                    && chunk.get(tx, ty - 1, tz) == self.ids.air
                    && self.chorus_neighbors_empty(chunk, tx, ty, tz, Some(opp))
                {
                    placed_stem = true;
                    let st_t = self.chorus_connections(chunk, tx, ty, tz);
                    chunk.set_raw(tx, ty, tz, st_t);
                    let st_back = self.chorus_connections(chunk, cur.0, ty, cur.2);
                    chunk.set_raw(cur.0, ty, cur.2, st_back);
                    self.grow_chorus_recursive(chunk, (tx, ty, tz), rng, start, max_spread, depth + 1);
                }
            }
        }
        if !placed_stem && cur.1 + height < 256 {
            chunk.set_raw(cur.0, cur.1 + height, cur.2, self.ids.chorus_flower_age5);
        }
    }

    #[inline]
    fn chorus_neighbors_empty(&self, chunk: &Chunk, lx: i32, y: i32, lz: i32, ignore: Option<usize>) -> bool {
        const HORIZ: [(i32, i32); 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)];
        for (i, &(dx, dz)) in HORIZ.iter().enumerate() {
            if ignore == Some(i) {
                continue;
            }
            let nx = lx + dx;
            let nz = lz + dz;
            if (0..16).contains(&nx) && (0..16).contains(&nz) && chunk.get(nx, y, nz) != self.ids.air {
                return false;
            }
        }
        true
    }

    #[inline]
    fn chorus_connects(&self, chunk: &Chunk, lx: i32, y: i32, lz: i32, allow_ground: bool) -> bool {
        if !(0..16).contains(&lx) || !(0..16).contains(&lz) || !(0..256).contains(&y) {
            return false;
        }
        let st = chunk.get(lx, y, lz);
        if st == self.ids.air {
            return false;
        }
        if allow_ground && st == self.ids.end_stone {
            return true;
        }
        let blk = rine_data::init().blocks.state(st).block;
        blk == self.ids.chorus_plant_block || blk == self.ids.chorus_flower_block
    }

    #[inline]
    fn chorus_connections(&self, chunk: &Chunk, lx: i32, y: i32, lz: i32) -> u16 {
        let mut mask = 0usize;
        if self.chorus_connects(chunk, lx, y - 1, lz, true) { mask |= 1; }
        if self.chorus_connects(chunk, lx, y + 1, lz, false) { mask |= 2; }
        if self.chorus_connects(chunk, lx, y, lz - 1, false) { mask |= 4; }
        if self.chorus_connects(chunk, lx + 1, y, lz, false) { mask |= 8; }
        if self.chorus_connects(chunk, lx, y, lz + 1, false) { mask |= 16; }
        if self.chorus_connects(chunk, lx - 1, y, lz, false) { mask |= 32; }
        self.ids.chorus_plant_states[mask]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn end_decoration_chorus_gateway_and_small_islands() {
        let gen = EndGenerator::new(42);
        let blocks = &rine_data::init().blocks;
        let mut saw_chorus_connected = false;
        let mut saw_chorus_flower_age5 = false;
        let mut saw_small_island = false;
        let mut saw_gateway = false;

        // Outer islands start past radius 64 chunks (1024 blocks).
        for cx in 70..120 {
            for cz in 0..40 {
                let biome = gen.biome_for_chunk(cx, cz);
                if biome == EndBiome::EndHighlands {
                    if !saw_chorus_connected || !saw_chorus_flower_age5 {
                        let c = gen.generate(ChunkPos::new(cx, cz));
                        for lx in 0..16 {
                            for lz in 0..16 {
                                for y in 40..110 {
                                    let st = c.get(lx, y, lz);
                                    if st == gen.ids.chorus_flower_age5 {
                                        saw_chorus_flower_age5 = true;
                                    }
                                    if blocks.state(st).block == gen.ids.chorus_plant_block {
                                        // Any chorus_plant placed on end_stone or below another must have down=true or horizontal connection.
                                        let down = blocks.get_prop(st, "down") == Some("true");
                                        let east = blocks.get_prop(st, "east") == Some("true");
                                        let west = blocks.get_prop(st, "west") == Some("true");
                                        let north = blocks.get_prop(st, "north") == Some("true");
                                        let south = blocks.get_prop(st, "south") == Some("true");
                                        if down || east || west || north || south {
                                            saw_chorus_connected = true;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    // Also check deterministic EndGatewayFeature placement across highlands chunks.
                    if !saw_gateway {
                        let mut rng = WorldgenRng::new(0);
                        let deco = rng.set_decoration_seed(42, cx * 16, cz * 16);
                        rng.set_feature_seed(deco, 0, 4);
                        if rng.next_float() < 1.0f32 / 700.0f32 {
                            let c = gen.generate(ChunkPos::new(cx, cz));
                            for be in &c.block_entities {
                                if c.get(be.x as i32, be.y as i32, be.z as i32) == gen.ids.end_gateway {
                                    assert_eq!(c.get(be.x as i32, be.y as i32 + 2, be.z as i32), gen.ids.bedrock);
                                    assert_eq!(c.get(be.x as i32, be.y as i32 - 2, be.z as i32), gen.ids.bedrock);
                                    let nbt = be.nbt.as_ref().expect("gateway BE NBT");
                                    assert_eq!(nbt.get("ExactTeleport"), Some(&Tag::Byte(1)));
                                    assert_eq!(nbt.get("exit_portal"), Some(&Tag::IntArray(vec![100, 50, 0])));
                                    saw_gateway = true;
                                }
                            }
                        }
                    }
                } else if biome == EndBiome::SmallEndIslands && !saw_small_island {
                    let mut rng = WorldgenRng::new(0);
                    let deco = rng.set_decoration_seed(42, cx * 16, cz * 16);
                    rng.set_feature_seed(deco, 0, 0);
                    if rng.next_float() < 1.0f32 / 14.0f32 {
                        let c = gen.generate(ChunkPos::new(cx, cz));
                        let end_stone_count = (0..16)
                            .flat_map(|lx| (0..16).flat_map(move |lz| (40..75).map(move |y| (lx, y, lz))))
                            .filter(|&(lx, y, lz)| c.get(lx, y, lz) == gen.ids.end_stone)
                            .count();
                        if end_stone_count > 10 {
                            saw_small_island = true;
                        }
                    }
                }
            }
        }

        // If the 50x40 scan didn't hit a 1/700 gateway chunk, scan wider for one highlands gateway.
        if !saw_gateway {
            'outer: for cx in 70..400 {
                for cz in 0..80 {
                    if gen.biome_for_chunk(cx, cz) != EndBiome::EndHighlands {
                        continue;
                    }
                    let mut rng = WorldgenRng::new(0);
                    let deco = rng.set_decoration_seed(42, cx * 16, cz * 16);
                    rng.set_feature_seed(deco, 0, 4);
                    if rng.next_float() < 1.0f32 / 700.0f32 {
                        let c = gen.generate(ChunkPos::new(cx, cz));
                        for be in &c.block_entities {
                            if c.get(be.x as i32, be.y as i32, be.z as i32) == gen.ids.end_gateway {
                                assert_eq!(c.get(be.x as i32, be.y as i32 + 2, be.z as i32), gen.ids.bedrock);
                                assert_eq!(c.get(be.x as i32, be.y as i32 - 2, be.z as i32), gen.ids.bedrock);
                                let nbt = be.nbt.as_ref().expect("gateway BE NBT");
                                assert_eq!(nbt.get("ExactTeleport"), Some(&Tag::Byte(1)));
                                assert_eq!(nbt.get("exit_portal"), Some(&Tag::IntArray(vec![100, 50, 0])));
                                saw_gateway = true;
                                break 'outer;
                            }
                        }
                    }
                }
            }
        }

        assert!(saw_chorus_connected, "expected connected chorus_plant in end_highlands");
        assert!(saw_chorus_flower_age5, "expected age=5 chorus_flower in end_highlands");
        assert!(saw_small_island, "expected EndIslandFeature floating islands in small_end_islands");
        assert!(saw_gateway, "expected natural EndGatewayFeature return gateway in end_highlands");
    }
}
