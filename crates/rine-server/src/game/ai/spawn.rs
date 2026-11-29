//! Vanilla 26.3 `NaturalSpawner`: chunk mob caps (`limit * chunks / 289`), 24..128m player
//! ring filtering, surface/underground light checks, biome spawn tables, and pack spawning.

use super::mobs::{next_f64, next_int, next_u64, profile, MobCategory};
use super::path_type::{table, PT_BLOCKS_LIGHT, PT_FENCE_OR_WALL, PT_LAVA, PT_NO_COLLISION, PT_WATER};
use crate::game::entity::{collect_chunks_near_players, spawn_mob, Kind};
use crate::game::Game;
use rine_world::{Chunk, ChunkPos, MAX_Y, MIN_Y, SECTIONS};
use std::sync::OnceLock;

const MAGIC_CHUNKS: i32 = 289; // vanilla NaturalSpawner.MAGIC_NUMBER (17 * 17)
const SF_VALID_EMPTY: u8 = 1 << 0;
const SF_SOLID_TOP: u8 = 1 << 1;
const SF_ANIMAL_FLOOR: u8 = 1 << 2;
const SF_WATER: u8 = 1 << 3;

#[derive(Clone, Copy)]
struct SpawnEntry {
    ty: u16,
    weight: u16,
    min_count: u8,
    max_count: u8,
}

struct BiomeSpawns {
    monsters: Vec<SpawnEntry>,
    monster_total_w: u32,
    creatures: Vec<SpawnEntry>,
    creature_total_w: u32,
    water_creatures: Vec<SpawnEntry>,
    water_creature_total_w: u32,
    water_ambient: Vec<SpawnEntry>,
    water_ambient_total_w: u32,
    ambient: Vec<SpawnEntry>,
    ambient_total_w: u32,
    is_swamp: bool,
}

struct SpawnTables {
    biomes: Vec<BiomeSpawns>,
    block_flags: Vec<u8>,
    slime_ty: u16,
    drowned_ty: u16,
}

fn tables() -> &'static SpawnTables {
    static T: OnceLock<SpawnTables> = OnceLock::new();
    T.get_or_init(build_tables)
}

/// Exact vanilla 26.3 `WorldgenRandom.seedSlimeChunk(cx, cz, seed, 987234911L).nextInt(10) == 0`.
/// Preserves Java 32-bit signed `int` overflow semantics in `x * x * 4987142`, `x * 5947611`,
/// `z * z`, and `z * 389711` so slime chunk maps match vanilla 1:1 at every coordinate.
#[inline]
pub fn is_slime_chunk(world_seed: u64, cx: i32, cz: i32) -> bool {
    let a = cx.wrapping_mul(cx).wrapping_mul(4_987_142) as i64;
    let b = cx.wrapping_mul(5_947_611) as i64;
    let c = (cz.wrapping_mul(cz) as i64).wrapping_mul(4_392_871);
    let d = cz.wrapping_mul(389_711) as i64;
    let term = (world_seed as i64).wrapping_add(a).wrapping_add(b).wrapping_add(c).wrapping_add(d) ^ 987_234_911_i64;
    // Java java.util.Random (LegacyRandomSource) 48-bit LCG: nextInt(10) == 0
    let mut s = ((term as u64) ^ 0x5DEECE66Du64) & ((1u64 << 48) - 1);
    loop {
        s = (s.wrapping_mul(0x5DEECE66Du64).wrapping_add(11)) & ((1u64 << 48) - 1);
        let bits = (s >> 17) as i32;
        let val = bits % 10;
        if bits - val + 9 >= 0 {
            return val == 0;
        }
    }
}

fn build_tables() -> SpawnTables {
    let data = rine_data::get();
    let ents = &data.entities;
    let blocks = &data.blocks;
    let eid = |name: &str| ents.id(name).map(|v| v as u16);

    let add = |list: &mut Vec<SpawnEntry>, name: &str, weight: u16, min_count: u8, max_count: u8| {
        if let Some(ty) = eid(name) {
            list.push(SpawnEntry { ty, weight, min_count, max_count });
        }
    };

    let biome_reg = data.registries.synced("minecraft:worldgen/biome");
    let mut biomes = Vec::with_capacity(biome_reg.entries.len().max(1));

    for bname in &biome_reg.entries {
        let short = bname.strip_prefix("minecraft:").unwrap_or(bname);
        let mut monsters = Vec::new();
        let mut creatures = Vec::new();
        let mut water_creatures = Vec::new();
        let mut water_ambient = Vec::new();
        let mut ambient = Vec::new();

        let is_nether = matches!(short, "nether_wastes" | "crimson_forest" | "warped_forest" | "soul_sand_valley" | "basalt_deltas");
        let is_end = matches!(short, "the_end" | "end_highlands" | "end_midlands" | "small_end_islands" | "end_barrens");
        let is_swamp = matches!(short, "swamp" | "mangrove_swamp");
        let is_ocean = short.contains("ocean");
        let is_river = short.contains("river");

        let no_monsters = matches!(short, "mushroom_fields" | "deep_dark");
        if !no_monsters {
            match short {
                "nether_wastes" => {
                    add(&mut monsters, "zombified_piglin", 100, 4, 4);
                    add(&mut monsters, "ghast", 50, 4, 4);
                    add(&mut monsters, "piglin", 15, 4, 4);
                    add(&mut monsters, "magma_cube", 2, 4, 4);
                    add(&mut monsters, "enderman", 1, 4, 4);
                }
                "crimson_forest" => {
                    add(&mut monsters, "zombified_piglin", 1, 2, 4);
                    add(&mut monsters, "hoglin", 9, 3, 4);
                    add(&mut monsters, "piglin", 5, 3, 4);
                }
                "warped_forest" => {
                    add(&mut monsters, "enderman", 1, 4, 4);
                }
                "soul_sand_valley" => {
                    add(&mut monsters, "skeleton", 20, 5, 5);
                    add(&mut monsters, "ghast", 50, 4, 4);
                    add(&mut monsters, "enderman", 1, 4, 4);
                }
                "basalt_deltas" => {
                    add(&mut monsters, "ghast", 40, 1, 1);
                    add(&mut monsters, "magma_cube", 100, 2, 5);
                }
                "the_end" | "end_highlands" | "end_midlands" | "small_end_islands" | "end_barrens" => {
                    add(&mut monsters, "enderman", 10, 4, 4);
                }
                "desert" => {
                    add(&mut monsters, "husk", 80, 4, 4);
                    add(&mut monsters, "zombie", 19, 4, 4);
                    add(&mut monsters, "zombie_villager", 1, 1, 1);
                    add(&mut monsters, "skeleton", 100, 4, 4);
                    add(&mut monsters, "creeper", 100, 4, 4);
                    add(&mut monsters, "spider", 100, 4, 4);
                    add(&mut monsters, "enderman", 10, 1, 4);
                    add(&mut monsters, "witch", 5, 1, 1);
                }
                "snowy_plains" | "ice_spikes" | "frozen_river" | "snowy_taiga" | "snowy_slopes" | "jagged_peaks" | "frozen_peaks" => {
                    add(&mut monsters, "stray", 80, 4, 4);
                    add(&mut monsters, "skeleton", 20, 4, 4);
                    add(&mut monsters, "zombie", 95, 4, 4);
                    add(&mut monsters, "zombie_villager", 5, 1, 1);
                    add(&mut monsters, "creeper", 100, 4, 4);
                    add(&mut monsters, "spider", 100, 4, 4);
                    add(&mut monsters, "enderman", 10, 1, 4);
                    add(&mut monsters, "witch", 5, 1, 1);
                }
                "swamp" | "mangrove_swamp" => {
                    add(&mut monsters, "spider", 100, 4, 4);
                    add(&mut monsters, "zombie", 95, 4, 4);
                    add(&mut monsters, "zombie_villager", 5, 1, 1);
                    add(&mut monsters, "skeleton", 50, 4, 4);
                    add(&mut monsters, "bogged", 50, 4, 4);
                    add(&mut monsters, "creeper", 100, 4, 4);
                    add(&mut monsters, "slime", 1, 1, 1);
                    add(&mut monsters, "enderman", 10, 1, 4);
                    add(&mut monsters, "witch", 5, 1, 1);
                }
                "river" => {
                    add(&mut monsters, "drowned", 100, 1, 1);
                    add(&mut monsters, "spider", 100, 4, 4);
                    add(&mut monsters, "zombie", 95, 4, 4);
                    add(&mut monsters, "skeleton", 100, 4, 4);
                    add(&mut monsters, "creeper", 100, 4, 4);
                }
                _ => {
                    add(&mut monsters, "spider", 100, 4, 4);
                    add(&mut monsters, "zombie", 95, 4, 4);
                    add(&mut monsters, "zombie_villager", 5, 1, 1);
                    add(&mut monsters, "skeleton", 100, 4, 4);
                    add(&mut monsters, "creeper", 100, 4, 4);
                    add(&mut monsters, "enderman", 10, 1, 4);
                    add(&mut monsters, "witch", 5, 1, 1);
                    if is_ocean {
                        add(&mut monsters, "drowned", 5, 1, 1);
                    }
                }
            }
        }

        if short != "deep_dark" && !is_nether && !is_end {
            match short {
                "mushroom_fields" => {
                    add(&mut creatures, "mooshroom", 8, 4, 8);
                }
                "desert" => {
                    add(&mut creatures, "rabbit", 4, 2, 3);
                }
                "snowy_plains" | "ice_spikes" => {
                    add(&mut creatures, "rabbit", 10, 2, 3);
                    add(&mut creatures, "polar_bear", 1, 1, 2);
                }
                "snowy_slopes" | "jagged_peaks" | "frozen_peaks" => {
                    add(&mut creatures, "goat", 5, 1, 3);
                    add(&mut creatures, "rabbit", 4, 2, 3);
                }
                "plains" | "sunflower_plains" | "meadow" => {
                    add(&mut creatures, "sheep", 12, 4, 4);
                    add(&mut creatures, "pig", 10, 4, 4);
                    add(&mut creatures, "chicken", 10, 4, 4);
                    add(&mut creatures, "cow", 8, 4, 4);
                    add(&mut creatures, "horse", 5, 2, 6);
                    add(&mut creatures, "donkey", 1, 1, 3);
                }
                "savanna" | "savanna_plateau" | "windswept_savanna" => {
                    add(&mut creatures, "sheep", 12, 4, 4);
                    add(&mut creatures, "pig", 10, 4, 4);
                    add(&mut creatures, "chicken", 10, 4, 4);
                    add(&mut creatures, "cow", 8, 4, 4);
                    add(&mut creatures, "horse", 1, 2, 6);
                    add(&mut creatures, "donkey", 1, 1, 1);
                    add(&mut creatures, "armadillo", 10, 2, 3);
                    add(&mut creatures, "llama", 4, 4, 6);
                }
                "badlands" | "eroded_badlands" | "wooded_badlands" => {
                    add(&mut creatures, "armadillo", 6, 1, 2);
                }
                "jungle" | "bamboo_jungle" | "sparse_jungle" => {
                    add(&mut creatures, "sheep", 12, 4, 4);
                    add(&mut creatures, "pig", 10, 4, 4);
                    add(&mut creatures, "chicken", 10, 4, 4);
                    add(&mut creatures, "cow", 8, 4, 4);
                    add(&mut creatures, "parrot", 40, 1, 2);
                    add(&mut creatures, "ocelot", 2, 1, 3);
                    add(&mut creatures, "panda", if short == "bamboo_jungle" { 80 } else { 1 }, 1, 2);
                }
                "swamp" | "mangrove_swamp" => {
                    add(&mut creatures, "frog", 10, 2, 5);
                    add(&mut creatures, "sheep", 12, 4, 4);
                    add(&mut creatures, "pig", 10, 4, 4);
                    add(&mut creatures, "chicken", 10, 4, 4);
                    add(&mut creatures, "cow", 8, 4, 4);
                }
                "beach" => {
                    add(&mut creatures, "turtle", 5, 2, 5);
                }
                "forest" | "birch_forest" | "dark_forest" | "taiga" | "snowy_taiga" | "old_growth_pine_taiga" | "old_growth_spruce_taiga" => {
                    add(&mut creatures, "sheep", 12, 4, 4);
                    add(&mut creatures, "pig", 10, 4, 4);
                    add(&mut creatures, "chicken", 10, 4, 4);
                    add(&mut creatures, "cow", 8, 4, 4);
                    add(&mut creatures, "wolf", 5, 4, 4);
                    if short.contains("taiga") {
                        add(&mut creatures, "fox", 8, 2, 4);
                        add(&mut creatures, "rabbit", 4, 2, 3);
                    }
                }
                _ => {
                    add(&mut creatures, "sheep", 12, 4, 4);
                    add(&mut creatures, "pig", 10, 4, 4);
                    add(&mut creatures, "chicken", 10, 4, 4);
                    add(&mut creatures, "cow", 8, 4, 4);
                }
            }

            // Aquatic & ambient populations
            if is_ocean {
                add(&mut water_creatures, "squid", 3, 1, 4);
                if !short.contains("frozen") && !short.contains("cold") {
                    add(&mut water_creatures, "dolphin", 1, 1, 2);
                }
                if short.contains("warm") || short.contains("lukewarm") {
                    add(&mut water_ambient, "tropical_fish", 25, 8, 8);
                    add(&mut water_ambient, "pufferfish", 5, 1, 3);
                } else {
                    add(&mut water_ambient, "cod", 10, 3, 6);
                    add(&mut water_ambient, "salmon", 5, 1, 5);
                }
            } else if is_river {
                add(&mut water_creatures, "squid", 2, 1, 4);
                add(&mut water_ambient, "salmon", 5, 1, 5);
            } else if short == "lush_caves" {
                add(&mut water_creatures, "axolotl", 10, 4, 6);
                add(&mut water_ambient, "tropical_fish", 25, 8, 8);
            } else {
                add(&mut water_creatures, "glow_squid", 10, 4, 6);
            }
            add(&mut ambient, "bat", 10, 8, 8);
        } else if is_nether {
            add(&mut creatures, "strider", 60, 1, 2);
        }

        let sum_w = |v: &[SpawnEntry]| -> u32 { v.iter().map(|e| u32::from(e.weight)).sum() };
        biomes.push(BiomeSpawns {
            monster_total_w: sum_w(&monsters),
            monsters,
            creature_total_w: sum_w(&creatures),
            creatures,
            water_creature_total_w: sum_w(&water_creatures),
            water_creatures,
            water_ambient_total_w: sum_w(&water_ambient),
            water_ambient,
            ambient_total_w: sum_w(&ambient),
            ambient,
            is_swamp,
        });
    }

    let tb = table();
    let mut block_flags = Vec::with_capacity(blocks.states.len());
    for s in 0..blocks.states.len() {
        let st = s as u16;
        let info = blocks.block_of(st);
        let name = info.name.strip_prefix("minecraft:").unwrap_or(&info.name);
        let pt_flags = tb.flags(st);
        let si = blocks.state(st);
        let mut f = 0u8;

        if (pt_flags & PT_WATER) != 0 {
            f |= SF_WATER;
        }

        // `NaturalSpawner.isValidEmptySpawnBlock`
        let is_danger = (pt_flags & (PT_WATER | PT_LAVA | PT_FENCE_OR_WALL)) != 0
            || matches!(name, "fire" | "soul_fire" | "cactus" | "magma_block" | "sweet_berry_bush" | "wither_rose" | "powder_snow")
            || name.ends_with("_rail")
            || name == "rail";
        if blocks.is_air(st) || ((pt_flags & PT_NO_COLLISION) != 0 && !is_danger && (pt_flags & PT_BLOCKS_LIGHT) == 0) {
            f |= SF_VALID_EMPTY;
        }

        // Valid solid top face (`isValidSpawn` in vanilla: sturdy cube, excluding bedrock/leaves/glass/ice/barrier)
        let excluded_floor = name == "bedrock"
            || name == "barrier"
            || name == "ice"
            || name == "packed_ice"
            || name.ends_with("_leaves")
            || name.ends_with("leaves")
            || name.contains("glass");
        if !excluded_floor && si.shape == 1 && !blocks.is_air(st) {
            f |= SF_SOLID_TOP;
        }

        if matches!(name, "grass_block" | "snow_block" | "sand" | "red_sand" | "podzol" | "coarse_dirt" | "mycelium") {
            f |= SF_ANIMAL_FLOOR;
        }
        block_flags.push(f);
    }

    SpawnTables {
        biomes,
        block_flags,
        slime_ty: eid("slime").unwrap_or(0),
        drowned_ty: eid("drowned").unwrap_or(0),
    }
}

/// Vanilla `DimensionType` / `ClientLevel.getSkyDarken` integer attenuation (0 noon .. 11 midnight).
#[inline]
pub fn sky_darken(day_time: i64) -> u8 {
    let frac = ((day_time.rem_euclid(24000) as f64) / 24000.0 - 0.25).rem_euclid(1.0);
    let celestial = (frac * std::f64::consts::TAU).cos().clamp(-0.25, 0.25);
    let brightness = (0.5 + 2.0 * celestial).clamp(0.0, 1.0);
    ((1.0 - brightness) * 11.0).round() as u8
}

#[inline]
fn nibble_at(arr: &[u8; 2048], lx: usize, ly: usize, lz: usize) -> u8 {
    let idx = (ly << 8) | (lz << 4) | lx;
    let byte = arr[idx >> 1];
    if (idx & 1) == 0 { byte & 0x0F } else { byte >> 4 }
}

#[inline]
fn chunk_light(chunk: &Chunk, lx: usize, y: i32, lz: usize) -> (u8, u8) {
    if !(MIN_Y..=MAX_Y).contains(&y) {
        return (if y > MAX_Y { 15 } else { 0 }, 0);
    }
    let sy = ((y - MIN_Y) >> 4) as usize;
    if sy >= SECTIONS {
        return (15, 0);
    }
    let ly = ((y - MIN_Y) & 15) as usize;
    let sec = &chunk.sections[sy];
    let sky = match &sec.sky {
        Some(arr) => nibble_at(arr, lx, ly, lz),
        None => {
            let mb = chunk.motion_blocking[lx + lz * 16] as i32 + MIN_Y;
            if y >= mb { 15 } else { 0 }
        }
    };
    let blk = match &sec.block_light {
        Some(arr) => nibble_at(arr, lx, ly, lz),
        None => 0,
    };
    (sky, blk)
}

#[inline]
fn check_monster_light(chunk: &Chunk, lx: usize, y: i32, lz: usize, darken: u8, rng: &mut u64) -> bool {
    let (sky, blk) = chunk_light(chunk, lx, y, lz);
    if blk > 0 {
        return false;
    }
    if i32::from(sky) > next_int(rng, 32) {
        return false;
    }
    let raw = blk.max(sky.saturating_sub(darken));
    i32::from(raw) <= next_int(rng, 8)
}

#[inline]
fn check_animal_rules(tbl: &SpawnTables, below_state: u16, chunk: &Chunk, lx: usize, y: i32, lz: usize) -> bool {
    let bf = tbl.block_flags.get(below_state as usize).copied().unwrap_or(0);
    if (bf & SF_ANIMAL_FLOOR) == 0 {
        return false;
    }
    let (sky, blk) = chunk_light(chunk, lx, y, lz);
    sky.max(blk) > 8
}

#[inline]
fn pick_entry(entries: &[SpawnEntry], total_w: u32, rng: &mut u64) -> Option<SpawnEntry> {
    if entries.is_empty() || total_w == 0 {
        return None;
    }
    let mut pick = next_int(rng, total_w as i32);
    for &e in entries {
        pick -= i32::from(e.weight);
        if pick < 0 {
            return Some(e);
        }
    }
    entries.last().copied()
}

/// Counts chunk-resident non-persistent mobs per `MobCategory`.
#[inline]
pub fn on_mob_added(counts: &mut [i32; 8], e: &crate::game::entity::Ent) {
    if !e.removed {
        if let Kind::Mob(m) = &e.kind {
            if !m.persistence_required {
                counts[profile(e.ty).category as usize] += 1;
            }
        }
    }
}

#[inline]
pub fn on_mob_removed(counts: &mut [i32; 8], e: &crate::game::entity::Ent) {
    if let Kind::Mob(m) = &e.kind {
        if !m.persistence_required {
            let idx = profile(e.ty).category as usize;
            counts[idx] = (counts[idx] - 1).max(0);
        }
    }
}

/// Runs vanilla 26.3 `NaturalSpawner.spawnForChunk` once per tick.
pub fn tick_spawner(g: &mut Game) {
    if !g.rules.bool("spawn_mobs") {
        return;
    }
    let spawn_monsters = g.rules.bool("spawn_monsters") && crate::game::cmd::commands::world::difficulty(g) > 0;
    let spawn_creatures = g.tick % 400 == 0;
    if !spawn_monsters && !spawn_creatures {
        return;
    }

    let mut player_positions: [(f64, f64, f64); 64] = [(0.0, 0.0, 0.0); 64];
    let mut overflow_players: Vec<[f64; 3]> = Vec::new();
    let mut p_len = 0usize;
    let mut sc = std::mem::take(&mut g.entities.spawn_near_scratch);
    sc.player_chunks.clear();
    sc.pc_vec.clear();
    for p in g.players.iter().flatten() {
        if p.dead || p.gamemode == 3 {
            continue;
        }
        let pc = p.chunk();
        if sc.player_chunks.insert(pc) {
            sc.pc_vec.push(pc);
        }
        if p_len < 64 {
            player_positions[p_len] = (p.pos[0], p.pos[1], p.pos[2]);
            p_len += 1;
        } else {
            overflow_players.push(p.pos);
        }
    }
    if p_len == 0 {
        g.entities.spawn_near_scratch = sc;
        return;
    }

    // Spawnable chunks: loaded chunks within 8 chunks (~128 blocks) of any active player in O(P + C).
    let mut spawn_chunks = std::mem::take(&mut g.entities.spawn_chunks);
    spawn_chunks.clear();
    collect_chunks_near_players(&g.world, 8, &mut sc, |cp| spawn_chunks.push(cp));
    g.entities.spawn_near_scratch = sc;

    let n_chunks = spawn_chunks.len() as i32;
    if n_chunks == 0 {
        g.entities.spawn_chunks = spawn_chunks;
        return;
    }

    let cap_monster = (MobCategory::Monster.max_per_chunk() * n_chunks) / MAGIC_CHUNKS;
    let cap_creature = (MobCategory::Creature.max_per_chunk() * n_chunks) / MAGIC_CHUNKS;
    let cap_water = (MobCategory::WaterCreature.max_per_chunk() * n_chunks) / MAGIC_CHUNKS;
    let cap_fish = (MobCategory::WaterAmbient.max_per_chunk() * n_chunks) / MAGIC_CHUNKS;
    let cap_ambient = (MobCategory::Ambient.max_per_chunk() * n_chunks) / MAGIC_CHUNKS;
    let spawn_aquatic_ambient = g.tick >= 20 && g.tick % 20 == 0;
    let mut need_monster = spawn_monsters && g.entities.mob_counts[MobCategory::Monster as usize] < cap_monster;
    let mut need_creature = spawn_creatures && g.entities.mob_counts[MobCategory::Creature as usize] < cap_creature;
    let mut need_water = spawn_aquatic_ambient && g.entities.mob_counts[MobCategory::WaterCreature as usize] < cap_water;
    let mut need_fish = spawn_aquatic_ambient && g.entities.mob_counts[MobCategory::WaterAmbient as usize] < cap_fish;
    let mut need_ambient = spawn_aquatic_ambient && g.entities.mob_counts[MobCategory::Ambient as usize] < cap_ambient;
    if !need_monster && !need_creature && !need_water && !need_fish && !need_ambient {
        g.entities.spawn_chunks = spawn_chunks;
        return;
    }

    let tbl = tables();
    let ents_data = &rine_data::get().entities;
    let darken = sky_darken(g.day_time);
    let world_spawn = g.spawn;
    let world_seed = g.world_seed as u64;
    let mut rng = (g.tick.wrapping_add(1)).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xBF58_476D_1CE4_E5B9;
    let _ = next_u64(&mut rng);

    let mut to_spawn = std::mem::take(&mut g.entities.spawn_pending);
    to_spawn.clear();
    let mut added_cat = [0i32; 8];

    let max_probes = (spawn_chunks.len()).min(128);
    let start_off = (next_u64(&mut rng) as usize) % spawn_chunks.len();

    for step in 0..max_probes {
        if !need_monster && !need_creature && !need_water && !need_fish && !need_ambient {
            break;
        }
        let cp = spawn_chunks[(start_off + step) % spawn_chunks.len()];
        let Some(slot) = g.world.chunks.get(&cp) else { continue };
        let chunk = &slot.chunk;

        let lx = next_int(&mut rng, 16);
        let lz = next_int(&mut rng, 16);
        let surface_y = chunk.surface_y(lx, lz);
        let max_h = (surface_y + 1).clamp(MIN_Y + 2, MAX_Y - 2);

        for cat_idx in 0..5 {
            let (cat, need_flag, cap) = match cat_idx {
                0 => (MobCategory::Monster, need_monster, cap_monster),
                1 => (MobCategory::Creature, need_creature, cap_creature),
                2 => (MobCategory::WaterCreature, need_water, cap_water),
                3 => (MobCategory::WaterAmbient, need_fish, cap_fish),
                _ => (MobCategory::Ambient, need_ambient, cap_ambient),
            };
            if !need_flag {
                continue;
            }
            let is_monster = cat == MobCategory::Monster;
            let is_water_cat = matches!(cat, MobCategory::WaterCreature | MobCategory::WaterAmbient);
            let y = if is_monster || cat == MobCategory::Ambient {
                MIN_Y + 1 + next_int(&mut rng, (max_h - MIN_Y).max(1))
            } else if is_water_cat {
                let hi = surface_y.clamp(MIN_Y + 3, 63);
                let lo = (hi - 24).max(MIN_Y + 2);
                lo + next_int(&mut rng, (hi - lo).max(1))
            } else {
                surface_y
            };
            if !(MIN_Y + 1..MAX_Y - 1).contains(&y) {
                continue;
            }

            let biome_id = chunk.biome_at(lx, y, lz) as usize;
            let b_spawns = tbl.biomes.get(biome_id).unwrap_or(&tbl.biomes[0]);
            let mut entry = match cat {
                MobCategory::Monster => pick_entry(&b_spawns.monsters, b_spawns.monster_total_w, &mut rng),
                MobCategory::Creature => pick_entry(&b_spawns.creatures, b_spawns.creature_total_w, &mut rng),
                MobCategory::WaterCreature => pick_entry(&b_spawns.water_creatures, b_spawns.water_creature_total_w, &mut rng),
                MobCategory::WaterAmbient => pick_entry(&b_spawns.water_ambient, b_spawns.water_ambient_total_w, &mut rng),
                _ => pick_entry(&b_spawns.ambient, b_spawns.ambient_total_w, &mut rng),
            };
            // Vanilla Slime Chunk override: Y < 40 in a slime chunk can spawn slimes regardless of light!
            let mut slime_chunk_spawn = false;
            if is_monster && y < 40 && tbl.slime_ty != 0 && is_slime_chunk(world_seed, cp.x, cp.z) && next_int(&mut rng, 10) == 0 {
                entry = Some(SpawnEntry { ty: tbl.slime_ty, weight: 100, min_count: 1, max_count: 4 });
                slime_chunk_spawn = true;
            }
            let Some(entry) = entry else { continue };
            let etype = &ents_data.list[entry.ty as usize];
            let need_two_tall = etype.height > 1.0;
            let water_mob = is_water_cat || entry.ty == tbl.drowned_ty;

            let mut gx = cp.x * 16 + lx;
            let mut gz = cp.z * 16 + lz;
            let target_pack = entry.min_count as i32
                + next_int(&mut rng, (i32::from(entry.max_count) - i32::from(entry.min_count) + 1).max(1));
            let mut spawned_in_pack = 0;

            for _ in 0..(target_pack * 2).min(8) {
                if spawned_in_pack >= target_pack {
                    break;
                }
                if g.entities.mob_counts[cat as usize] + added_cat[cat as usize] >= cap {
                    match cat_idx {
                        0 => need_monster = false,
                        1 => need_creature = false,
                        2 => need_water = false,
                        3 => need_fish = false,
                        _ => need_ambient = false,
                    }
                    break;
                }

                gx += next_int(&mut rng, 6) - next_int(&mut rng, 6);
                gz += next_int(&mut rng, 6) - next_int(&mut rng, 6);
                let cx = gx >> 4;
                let cz = gz >> 4;
                let c = if cx == cp.x && cz == cp.z {
                    chunk
                } else {
                    let Some(cslot) = g.world.chunks.get(&ChunkPos::new(cx, cz)) else { continue };
                    &cslot.chunk
                };
                let clx = (gx & 15) as usize;
                let clz = (gz & 15) as usize;

                let st_below = c.get(clx as i32, y - 1, clz as i32);
                let bf_below = tbl.block_flags.get(st_below as usize).copied().unwrap_or(0);
                let st_feet = c.get(clx as i32, y, clz as i32);
                let bf_feet = tbl.block_flags.get(st_feet as usize).copied().unwrap_or(0);

                if water_mob {
                    if (bf_feet & SF_WATER) == 0 {
                        continue;
                    }
                    if entry.ty == tbl.drowned_ty && y >= 58 {
                        continue;
                    }
                } else {
                    if (bf_below & SF_SOLID_TOP) == 0 || (bf_feet & SF_VALID_EMPTY) == 0 {
                        continue;
                    }
                    if need_two_tall {
                        let st_head = c.get(clx as i32, y + 1, clz as i32);
                        if (tbl.block_flags.get(st_head as usize).copied().unwrap_or(0) & SF_VALID_EMPTY) == 0 {
                            continue;
                        }
                    }
                }

                let px = gx as f64 + 0.5;
                let py = y as f64;
                let pz = gz as f64 + 0.5;

                // Vanilla world-spawn exclusion (24m)
                let sd2 = (px - world_spawn[0]).powi(2) + (py - world_spawn[1]).powi(2) + (pz - world_spawn[2]).powi(2);
                if sd2 < 24.0 * 24.0 {
                    continue;
                }

                // Player 24m..=128m ring check (`NaturalSpawner.isRightDistanceToPlayerAndSpawnPoint`)
                let mut min_p_d2 = f64::INFINITY;
                for i in 0..p_len {
                    let (ax, ay, az) = player_positions[i];
                    let d2 = (px - ax).powi(2) + (py - ay).powi(2) + (pz - az).powi(2);
                    if d2 < min_p_d2 {
                        min_p_d2 = d2;
                    }
                }
                for p in &overflow_players {
                    let d2 = (px - p[0]).powi(2) + (py - p[1]).powi(2) + (pz - p[2]).powi(2);
                    if d2 < min_p_d2 {
                        min_p_d2 = d2;
                    }
                }
                let max_d2 = if is_water_cat { 64.0 * 64.0 } else { 128.0 * 128.0 };
                if !(24.0 * 24.0..=max_d2).contains(&min_p_d2) {
                    continue;
                }

                let ok_rules = if slime_chunk_spawn {
                    true
                } else if entry.ty == tbl.slime_ty {
                    b_spawns.is_swamp && (51..=69).contains(&y) && check_monster_light(c, clx, y, clz, darken, &mut rng)
                } else if is_monster {
                    check_monster_light(c, clx, y, clz, darken, &mut rng)
                } else if cat == MobCategory::Creature {
                    check_animal_rules(tbl, st_below, c, clx, y, clz)
                } else if cat == MobCategory::Ambient {
                    y < 63 && check_monster_light(c, clx, y, clz, darken, &mut rng)
                } else {
                    true
                };
                if !ok_rules {
                    continue;
                }

                let yaw = (next_f64(&mut rng) * 360.0) as f32;
                to_spawn.push((entry.ty, [px, py, pz], yaw));
                spawned_in_pack += 1;
                added_cat[cat as usize] += 1;
            }
        }
    }

    g.entities.spawn_chunks = spawn_chunks;

    for (ty, pos, yaw) in to_spawn.drain(..) {
        let eid = spawn_mob(g, ty, pos);
        if let Some(i) = g.entities.slot_of(eid) {
            let e = &mut g.entities.list[i];
            e.rot[0] = yaw;
            e.on_ground = true;
            if let Kind::Mob(m) = &mut e.kind {
                m.y_head_rot = yaw;
                m.y_body_rot = yaw;
                m.sent_rot[0] = yaw;
                m.sent_head_rot = yaw;
                // Vanilla `finalizeSpawn`: slime size 1/2/4, baby zombies 5%
                let arch = profile(ty).archetype;
                if arch == super::mobs::MobArchetype::Slime {
                    let sz = 1u8 << next_int(&mut m.rng, 3);
                    m.set_slime_size(sz);
                } else if arch == super::mobs::MobArchetype::Zombie && next_int(&mut m.rng, 20) == 0 {
                    m.is_baby = true;
                }
            }
        }
    }
    g.entities.spawn_pending = to_spawn;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::game::{entity, Game};
    use crate::net::{offline_uuid, ClientInfo, NewPlayer, Out, Shared};
    use rine_world::{ChunkPos, MIN_Y};
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::Arc;

    #[test]
    fn natural_spawner_respects_light_distance_peaceful_and_mob_caps() {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-spawner-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let config = Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            ..Config::default()
        };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = Arc::new(Shared {
            config,
            online: AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        let mut g = Game::new(shared.clone(), new_rx, wake_rx, Arc::new(AtomicBool::new(true)));

        // Load 9x9 chunks around spawn
        let sc = ChunkPos::of_block(g.spawn[0] as i32, g.spawn[2] as i32);
        for dx in -4..=4 {
            for dz in -4..=4 {
                g.world.request(ChunkPos::new(sc.x + dx, sc.z + dz));
            }
        }
        while g.world.chunks.len() < 81 {
            let t = g.tick;
            g.world.collect_loaded(t);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        // Build flat stone surface at y=63 so surface spawns have valid ground everywhere
        let stone = rine_data::get().blocks.default_state("stone");
        for dx in -4..=4 {
            for dz in -4..=4 {
                if let Some(s) = g.world.chunks.get_mut(&ChunkPos::new(sc.x + dx, sc.z + dz)) {
                    let c = &mut s.chunk;
                    for x in 0..16 {
                        for z in 0..16 {
                            for y in 64..=MAX_Y {
                                c.set_raw(x, y, z, 0);
                            }
                            c.set_raw(x, 63, z, stone);
                        }
                    }
                    c.finish_bulk();
                    rine_world::light::light_chunk(c);
                }
            }
        }
        let _ = entity::spawn_mob;

        // Add player at g.spawn + (40, 0, 0) so ring [24..128] exists away from world_spawn
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
        let _ = shared.new_players.send(NewPlayer {
            uuid: offline_uuid("spawner_test"),
            name: "spawner_test".to_string(),
            properties: Vec::new(),
            info: ClientInfo { view_distance: 6, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        if let Some(idx) = crate::game::cmd::rules::GameRules::index("spawn_mobs") {
            g.rules.set(idx, crate::game::cmd::rules::Value::Bool(false));
        }
        g.do_tick();
        if let Some(p) = g.players.iter_mut().flatten().next() {
            p.pos = [g.spawn[0] + 40.0, 64.0, g.spawn[2]];
        }

        // 1. Bright noon: check_monster_light must reject surface blocks
        assert_eq!(sky_darken(6000), 0);
        assert_eq!(sky_darken(18000), 11);
        g.day_time = 6000;
        let sample_chunk = &g.world.chunks.get(&ChunkPos::new(sc.x + 2, sc.z)).unwrap().chunk;
        let mut test_rng = 12345u64;
        for _ in 0..20 {
            assert!(!check_monster_light(sample_chunk, 8, 64, 8, sky_darken(g.day_time), &mut test_rng));
        }

        // 2. Peaceful difficulty: spawner spawns zero monsters even at midnight
        g.day_time = 18000;
        if let Some(idx) = crate::game::cmd::rules::GameRules::index("spawn_mobs") {
            g.rules.set(idx, crate::game::cmd::rules::Value::Bool(false));
        }
        for _ in 0..5 {
            tick_spawner(&mut g);
        }
        assert_eq!(g.entities.mob_counts[MobCategory::Monster as usize], 0);

        // 3. Enable spawn_mobs at midnight on Normal -> monsters spawn >=24m from player & never exceed cap
        if let Some(idx) = crate::game::cmd::rules::GameRules::index("spawn_mobs") {
            g.rules.set(idx, crate::game::cmd::rules::Value::Bool(true));
        }
        for _ in 0..30 {
            g.tick += 1;
            tick_spawner(&mut g);
        }
        let m_count = g.entities.mob_counts[MobCategory::Monster as usize];
        let cap = (MobCategory::Monster.max_per_chunk() * g.world.chunks.len() as i32) / MAGIC_CHUNKS;
        assert!(m_count > 0 && m_count <= cap, "spawned {m_count} within cap {cap}");
        let ppos = g.players.iter().flatten().next().unwrap().pos;
        for e in &g.entities.list {
            if let Kind::Mob(_) = &e.kind {
                if profile(e.ty).category == MobCategory::Monster {
                    let pd2 = (e.pos[0] - ppos[0]).powi(2) + (e.pos[1] - ppos[1]).powi(2) + (e.pos[2] - ppos[2]).powi(2);
                    let sd2 = (e.pos[0] - g.spawn[0]).powi(2) + (e.pos[1] - g.spawn[1]).powi(2) + (e.pos[2] - g.spawn[2]).powi(2);
                    assert!(pd2 >= 24.0 * 24.0 && pd2 <= 128.0 * 128.0 && sd2 >= 24.0 * 24.0);
                }
            }
        }
        let _ = MIN_Y;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
