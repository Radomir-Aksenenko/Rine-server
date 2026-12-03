//! Vanilla 26.3 `NaturalSpawner` + `NoiseBasedChunkGenerator.spawnOriginalMobs`.
//!
//! Precomputes exact vanilla 26.3 biome spawn tables (`biome_spawns.json`), block tag masks,
//! biome tag masks, and `SpawnPlacements` rules once at startup into flat O(1) lookup tables.
//! Executes zero-allocation per-tick natural spawning across all 7 `MobCategory` pools with
//! real AABB collision checks (`level.noCollision`), exact `LocalMobCapCalculator` per-player
//! caps, and deterministic chunk-generation creature spawning.

use super::mobs::{next_f32, next_f64, next_int, next_u64, profile, MobCategory};
use super::path_type::{table, PT_BLOCKS_LIGHT, PT_FENCE_OR_WALL, PT_LAVA, PT_WATER};
use crate::game::entity::{collect_chunks_near_players, spawn_mob_in, Ent, Entities, Kind};
use crate::game::Game;
use ahash::AHashMap;
use rine_world::{Chunk, ChunkPos};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;
use uuid::Uuid;

const MAGIC_CHUNKS: i32 = 289; // vanilla NaturalSpawner.MAGIC_NUMBER (17 * 17)
const SEA_LEVEL: i32 = 63;

// Precomputed block state spawn flags (u32 bitmask indexed by state_id).
const SF_VALID_EMPTY: u32 = 1 << 0;
const SF_SOLID_TOP: u32 = 1 << 1;
const SF_WATER: u32 = 1 << 2;
const SF_WATER_BLOCK: u32 = 1 << 3;
const SF_LAVA: u32 = 1 << 4;
const SF_REDSTONE_CONDUCTOR: u32 = 1 << 5;
const SF_ANIMALS_ON: u32 = 1 << 6;
const SF_ARMADILLO_ON: u32 = 1 << 7;
const SF_AXOLOTLS_ON: u32 = 1 << 8;
const SF_BATS_ON: u32 = 1 << 9;
const SF_CAMELS_ON: u32 = 1 << 10;
const SF_FOXES_ON: u32 = 1 << 11;
const SF_FROGS_ON: u32 = 1 << 12;
const SF_GOATS_ON: u32 = 1 << 13;
const SF_MOOSHROOMS_ON: u32 = 1 << 14;
const SF_PARROTS_ON: u32 = 1 << 15;
const SF_RABBITS_ON: u32 = 1 << 16;
const SF_WOLVES_ON: u32 = 1 << 17;
const SF_POLAR_ALT_ON: u32 = 1 << 18;
const SF_SAND: u32 = 1 << 19;
const SF_POWDER_SNOW: u32 = 1 << 20;
const SF_NETHER_WART: u32 = 1 << 21;
const SF_NETHER_BRICKS: u32 = 1 << 22;

#[allow(unused_imports)]
pub use super::systems::world_events::spawners::{
    collect_chunk_structure_boxes, moon_brightness, MobSpawnCost, PotentialCalculator, StructureBox,
    StructureOverrideKind, MOON_BRIGHTNESS_PER_PHASE,
};

// Precomputed biome tag flags.
const BF_SURFACE_SLIME: u8 = 1 << 0;
const BF_TROPICAL_ANY_HEIGHT: u8 = 1 << 1;
const BF_MORE_DROWNED: u8 = 1 << 2;
const BF_REDUCED_WATER_AMBIENT: u8 = 1 << 3;
const BF_POLAR_BEAR_ALT: u8 = 1 << 4;

const SPAWN_CATS: [MobCategory; 7] = [
    MobCategory::Monster,
    MobCategory::Creature,
    MobCategory::Ambient,
    MobCategory::Axolotls,
    MobCategory::UndergroundWaterCreature,
    MobCategory::WaterCreature,
    MobCategory::WaterAmbient,
];

#[derive(Clone, Copy)]
struct SpawnEntry {
    ty: u16,
    weight: u16,
    min_count: u8,
    max_count: u8,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlacementKind {
    OnGround,
    InWater,
    InLava,
    NoRestrictions,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HeightmapKind {
    MotionBlockingNoLeaves,
    MotionBlocking,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RuleKind {
    Monster,
    SurfaceMonster,
    Stray,
    AnyLightMonster,
    NetherMobNoWart,
    Ghast,
    Slime,
    Drowned,
    Animal,
    Armadillo,
    Camel,
    Mooshroom,
    Ocelot,
    Fox,
    Frog,
    Goat,
    Parrot,
    PolarBear,
    Rabbit,
    Turtle,
    Wolf,
    Bat,
    SurfaceWater,
    TropicalFish,
    GlowSquid,
    Axolotl,
    Nautilus,
    Strider,
    Mob,
}

#[derive(Clone, Copy)]
struct EntitySpawnInfo {
    placement: PlacementKind,
    heightmap: HeightmapKind,
    rule: RuleKind,
    max_cluster: i32,
    width: f32,
    height: f32,
    can_summon: bool,
}

struct BiomeSpawns {
    cats: [Vec<SpawnEntry>; 7],
    totals: [u32; 7],
    creature_prob: f32,
    flags: u8,
    costs: AHashMap<u16, MobSpawnCost>,
}

struct StructureOverrideTables {
    fortress_monsters: Vec<SpawnEntry>,
    fortress_total: u32,
    monument_monsters: Vec<SpawnEntry>,
    monument_total: u32,
    outpost_monsters: Vec<SpawnEntry>,
    outpost_total: u32,
    swamp_hut_monsters: Vec<SpawnEntry>,
    swamp_hut_monsters_total: u32,
    swamp_hut_creatures: Vec<SpawnEntry>,
    swamp_hut_creatures_total: u32,
}

struct SpawnTables {
    biomes: Vec<BiomeSpawns>,
    block_flags: Vec<u32>,
    entities: Vec<EntitySpawnInfo>,
    structures: StructureOverrideTables,
}

#[derive(Deserialize)]
struct RawEntry {
    #[serde(rename = "type")]
    ty: String,
    weight: u16,
    min: u8,
    max: u8,
}

#[derive(Deserialize)]
struct RawBiomeSpawns {
    creature_prob: f32,
    #[serde(default)]
    spawns: HashMap<String, Vec<RawEntry>>,
}

fn tables() -> &'static SpawnTables {
    static T: OnceLock<SpawnTables> = OnceLock::new();
    T.get_or_init(build_tables)
}

/// Java `LegacyRandomSource` (48-bit LCG) matching `WorldgenRandom` for exact deterministic
/// slime chunk checks and chunk-generation creature spawning (`setDecorationSeed`).
struct JavaRandom(u64);

impl JavaRandom {
    const MUL: u64 = 0x5DEE_CE66_Du64;
    const MASK: u64 = (1u64 << 48) - 1;

    #[inline]
    fn new(seed: i64) -> Self {
        Self(((seed as u64) ^ Self::MUL) & Self::MASK)
    }

    #[inline]
    fn next_bits(&mut self, bits: u32) -> i32 {
        self.0 = (self.0.wrapping_mul(Self::MUL).wrapping_add(11)) & Self::MASK;
        (self.0 >> (48 - bits)) as i32
    }

    #[inline]
    fn next_long(&mut self) -> i64 {
        ((self.next_bits(32) as i64) << 32).wrapping_add(self.next_bits(32) as i64)
    }

    #[inline]
    fn next_int(&mut self, bound: i32) -> i32 {
        if bound <= 1 {
            return 0;
        }
        if (bound & (bound - 1)) == 0 {
            return (((bound as i64) * (self.next_bits(31) as i64)) >> 31) as i32;
        }
        loop {
            let bits = self.next_bits(31);
            let val = bits % bound;
            if bits - val + (bound - 1) >= 0 {
                return val;
            }
        }
    }

    #[inline]
    fn next_float(&mut self) -> f32 {
        (self.next_bits(24) as f32) * (1.0 / ((1u32 << 24) as f32))
    }

    /// Exact vanilla `WorldgenRandom.setDecorationSeed(levelSeed, minBlockX, minBlockZ)`.
    #[inline]
    fn from_decoration_seed(level_seed: i64, min_x: i32, min_z: i32) -> Self {
        let mut r = Self::new(level_seed);
        let a = r.next_long() | 1;
        let b = r.next_long() | 1;
        let seed = (min_x as i64).wrapping_mul(a).wrapping_add((min_z as i64).wrapping_mul(b)) ^ level_seed;
        Self::new(seed)
    }
}

/// Exact vanilla 26.3 `WorldgenRandom.seedSlimeChunk(cx, cz, seed, 987234911L).nextInt(10) == 0`.
#[inline]
pub fn is_slime_chunk(world_seed: u64, cx: i32, cz: i32) -> bool {
    let a = cx.wrapping_mul(cx).wrapping_mul(4_987_142) as i64;
    let b = cx.wrapping_mul(5_947_611) as i64;
    let c = (cz.wrapping_mul(cz) as i64).wrapping_mul(4_392_871);
    let d = cz.wrapping_mul(389_711) as i64;
    let term = (world_seed as i64).wrapping_add(a).wrapping_add(b).wrapping_add(c).wrapping_add(d) ^ 987_234_911_i64;
    JavaRandom::new(term).next_int(10) == 0
}

fn cat_index_by_name(name: &str) -> Option<usize> {
    match name {
        "monster" => Some(0),
        "creature" => Some(1),
        "ambient" => Some(2),
        "axolotls" => Some(3),
        "underground_water_creature" => Some(4),
        "water_creature" => Some(5),
        "water_ambient" => Some(6),
        _ => None,
    }
}

fn entity_spawn_info(e: &rine_data::entities::EntityType) -> EntitySpawnInfo {
    let name = e.name.as_str();
    let (placement, heightmap, rule) = match name {
        "axolotl" => (PlacementKind::InWater, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Axolotl),
        "cod" | "salmon" | "pufferfish" | "squid" | "dolphin" => {
            (PlacementKind::InWater, HeightmapKind::MotionBlockingNoLeaves, RuleKind::SurfaceWater)
        }
        "tropical_fish" => (PlacementKind::InWater, HeightmapKind::MotionBlockingNoLeaves, RuleKind::TropicalFish),
        "glow_squid" => (PlacementKind::InWater, HeightmapKind::MotionBlockingNoLeaves, RuleKind::GlowSquid),
        "drowned" => (PlacementKind::InWater, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Drowned),
        "nautilus" | "zombie_nautilus" => (PlacementKind::InWater, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Nautilus),
        "guardian" | "elder_guardian" => (PlacementKind::InWater, HeightmapKind::MotionBlockingNoLeaves, RuleKind::AnyLightMonster),
        "strider" => (PlacementKind::InLava, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Strider),
        "armadillo" => (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Armadillo),
        "bat" => (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Bat),
        "camel" => (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Camel),
        "mooshroom" => (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Mooshroom),
        "ocelot" => (PlacementKind::OnGround, HeightmapKind::MotionBlocking, RuleKind::Ocelot),
        "parrot" => (PlacementKind::OnGround, HeightmapKind::MotionBlocking, RuleKind::Parrot),
        "fox" => (PlacementKind::NoRestrictions, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Fox),
        "frog" => (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Frog),
        "goat" => (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Goat),
        "polar_bear" => (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::PolarBear),
        "rabbit" => (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Rabbit),
        "turtle" => (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Turtle),
        "wolf" => (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Wolf),
        "panda" => (PlacementKind::NoRestrictions, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Animal),
        "chicken" | "cow" | "pig" | "sheep" | "horse" | "donkey" | "mule" | "llama" | "cat" | "happy_ghast" => {
            (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Animal)
        }
        "trader_llama" => (PlacementKind::NoRestrictions, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Animal),
        "husk" | "parched" | "camel_husk" => {
            (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::SurfaceMonster)
        }
        "stray" => (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Stray),
        "slime" => (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Slime),
        "blaze" | "breeze" | "zoglin" | "magma_cube" | "sulfur_cube" => {
            (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::AnyLightMonster)
        }
        "hoglin" | "piglin" | "zombified_piglin" => {
            (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::NetherMobNoWart)
        }
        "ghast" => (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Ghast),
        "zombie" | "zombie_villager" | "skeleton" | "bogged" | "wither_skeleton" | "creeper" | "spider" | "cave_spider"
        | "enderman" | "witch" | "silverfish" | "endermite" | "pillager" | "ravager" | "zombie_horse" | "creaking" => {
            (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Monster)
        }
        "evoker" | "illusioner" | "vindicator" | "vex" | "warden" => {
            (PlacementKind::NoRestrictions, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Monster)
        }
        "phantom" | "shulker" => (PlacementKind::NoRestrictions, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Mob),
        _ => (PlacementKind::OnGround, HeightmapKind::MotionBlockingNoLeaves, RuleKind::Mob),
    };
    let max_cluster = match name {
        "ghast" => 1,
        "wolf" | "cod" | "salmon" | "tropical_fish" | "pufferfish" => 8,
        _ => 4,
    };
    EntitySpawnInfo {
        placement,
        heightmap,
        rule,
        max_cluster,
        width: e.width,
        height: e.height,
        can_summon: e.summon,
    }
}

fn build_tables() -> SpawnTables {
    let data = rine_data::get();
    let ents = &data.entities;
    let blocks = &data.blocks;
    let regs = &data.registries;

    let raw_map: HashMap<String, RawBiomeSpawns> =
        serde_json::from_str(rine_data::raw::BIOME_SPAWNS).expect("biome_spawns.json");
    let biome_reg = regs.synced("minecraft:worldgen/biome");
    let mut biomes = Vec::with_capacity(biome_reg.entries.len().max(1));

    for bname in &biome_reg.entries {
        let short = bname.strip_prefix("minecraft:").unwrap_or(bname);
        let mut cats: [Vec<SpawnEntry>; 7] = std::array::from_fn(|_| Vec::new());
        let mut creature_prob = 0.1_f32;
        if let Some(raw) = raw_map.get(short) {
            creature_prob = raw.creature_prob;
            for (cat_name, list) in &raw.spawns {
                let Some(ci) = cat_index_by_name(cat_name) else { continue };
                for re in list {
                    if let Some(id) = ents.id(&re.ty) {
                        cats[ci].push(SpawnEntry {
                            ty: id as u16,
                            weight: re.weight,
                            min_count: re.min,
                            max_count: re.max,
                        });
                    }
                }
            }
        }
        let totals = std::array::from_fn(|i| cats[i].iter().map(|e| u32::from(e.weight)).sum());
        let mut flags = 0u8;
        if regs.tag_contains("minecraft:worldgen/biome", "allows_surface_slime_spawns", bname) {
            flags |= BF_SURFACE_SLIME;
        }
        if regs.tag_contains("minecraft:worldgen/biome", "allows_tropical_fish_spawns_at_any_height", bname) {
            flags |= BF_TROPICAL_ANY_HEIGHT;
        }
        if regs.tag_contains("minecraft:worldgen/biome", "more_frequent_drowned_spawns", bname) {
            flags |= BF_MORE_DROWNED;
        }
        if regs.tag_contains("minecraft:worldgen/biome", "reduce_water_ambient_spawns", bname) {
            flags |= BF_REDUCED_WATER_AMBIENT;
        }
        if regs.tag_contains("minecraft:worldgen/biome", "polar_bears_spawn_on_alternate_blocks", bname) {
            flags |= BF_POLAR_BEAR_ALT;
        }
        let mut costs: AHashMap<u16, MobSpawnCost> = AHashMap::new();
        match short {
            "soul_sand_valley" => {
                for ename in ["skeleton", "ghast", "enderman", "strider"] {
                    if let Some(eid) = ents.id(ename) {
                        costs.insert(eid as u16, MobSpawnCost { charge: 0.7, energy_budget: 0.15 });
                    }
                }
            }
            "warped_forest" => {
                if let Some(eid) = ents.id("enderman") {
                    costs.insert(eid as u16, MobSpawnCost { charge: 1.0, energy_budget: 0.12 });
                }
            }
            _ => {}
        }
        biomes.push(BiomeSpawns { cats, totals, creature_prob, flags, costs });
    }

    let tb = table();
    let mut block_flags = Vec::with_capacity(blocks.states.len());
    for s in 0..blocks.states.len() {
        let st = s as u16;
        let info = blocks.block_of(st);
        let full = info.name.as_str();
        let name = full.strip_prefix("minecraft:").unwrap_or(full);
        let pt_flags = tb.flags(st);
        let si = blocks.state(st);
        let mut f = 0u32;

        if (pt_flags & PT_WATER) != 0 {
            f |= SF_WATER;
        }
        if name == "water" {
            f |= SF_WATER_BLOCK;
        }
        if name == "powder_snow" {
            f |= SF_POWDER_SNOW;
        }
        if name == "nether_wart_block" {
            f |= SF_NETHER_WART;
        }
        if name == "nether_bricks" {
            f |= SF_NETHER_BRICKS;
        }
        if (pt_flags & PT_LAVA) != 0 {
            f |= SF_LAVA;
        }

        // Exact vanilla `NaturalSpawner.isValidEmptySpawnBlock`
        let prevent_inside = regs.tag_contains("minecraft:block", "prevent_mob_spawning_inside", full);
        let is_signal = matches!(
            name,
            "redstone_block"
                | "redstone_torch"
                | "redstone_wall_torch"
                | "lever"
                | "tripwire_hook"
                | "daylight_detector"
                | "target"
                | "sculk_sensor"
                | "calibrated_sculk_sensor"
                | "lectern"
                | "observer"
                | "trapped_chest"
                | "lightning_rod"
                | "jukebox"
        ) || name.ends_with("_button")
            || name.ends_with("_pressure_plate");
        let is_danger = (pt_flags & (PT_WATER | PT_LAVA | PT_FENCE_OR_WALL)) != 0
            || matches!(name, "fire" | "soul_fire" | "cactus" | "magma_block" | "sweet_berry_bush" | "wither_rose" | "powder_snow");
        if blocks.is_air(st) || (si.shape != 1 && !is_signal && !prevent_inside && !is_danger && (pt_flags & PT_BLOCKS_LIGHT) == 0) {
            f |= SF_VALID_EMPTY;
        }

        // Exact vanilla `isRedstoneConductor`: full sturdy opaque cube (not glass/leaves/ice/slime/honey/tnt/etc.)
        let non_conductor = name.contains("glass")
            || name.ends_with("_leaves")
            || name.ends_with("leaves")
            || matches!(
                name,
                "ice" | "frosted_ice" | "tnt" | "glowstone" | "sea_lantern" | "redstone_lamp" | "beacon" | "slime_block"
                    | "honey_block" | "spawner" | "trial_spawner" | "vault" | "barrier" | "mangrove_roots"
            );
        if si.shape == 1 && !blocks.is_air(st) && !non_conductor {
            f |= SF_REDSTONE_CONDUCTOR;
        }

        // Valid solid top face (`BlockBehaviour.isValidSpawn`: sturdy full top face, not bedrock/barrier/ice/leaves/glass)
        let excluded_floor = matches!(name, "bedrock" | "barrier" | "ice" | "packed_ice" | "frosted_ice" | "magma_block")
            || name.ends_with("_leaves")
            || name.ends_with("leaves")
            || name.contains("glass");
        if !excluded_floor && si.shape == 1 && !blocks.is_air(st) {
            f |= SF_SOLID_TOP;
        }

        // Exact vanilla 26.3 block spawn tags
        for (tag, bit) in [
            ("animals_spawnable_on", SF_ANIMALS_ON),
            ("armadillo_spawnable_on", SF_ARMADILLO_ON),
            ("axolotls_spawnable_on", SF_AXOLOTLS_ON),
            ("bats_spawnable_on", SF_BATS_ON),
            ("camels_spawnable_on", SF_CAMELS_ON),
            ("foxes_spawnable_on", SF_FOXES_ON),
            ("frogs_spawnable_on", SF_FROGS_ON),
            ("goats_spawnable_on", SF_GOATS_ON),
            ("mooshrooms_spawnable_on", SF_MOOSHROOMS_ON),
            ("parrots_spawnable_on", SF_PARROTS_ON),
            ("rabbits_spawnable_on", SF_RABBITS_ON),
            ("wolves_spawnable_on", SF_WOLVES_ON),
            ("polar_bears_spawnable_on_alternate", SF_POLAR_ALT_ON),
            ("sand", SF_SAND),
        ] {
            if regs.tag_contains("minecraft:block", tag, full) {
                f |= bit;
            }
        }
        block_flags.push(f);
    }

    let make_entries = |spec: &[(&str, u16, u8, u8)]| -> (Vec<SpawnEntry>, u32) {
        let mut out = Vec::with_capacity(spec.len());
        let mut total = 0u32;
        for &(ename, w, min, max) in spec {
            if let Some(id) = ents.id(ename) {
                out.push(SpawnEntry { ty: id as u16, weight: w, min_count: min, max_count: max });
                total += u32::from(w);
            }
        }
        (out, total)
    };
    let (fortress_monsters, fortress_total) = make_entries(&[
        ("blaze", 10, 2, 3),
        ("zombified_piglin", 5, 4, 4),
        ("wither_skeleton", 8, 5, 5),
        ("skeleton", 2, 5, 5),
        ("magma_cube", 3, 4, 4),
    ]);
    let (monument_monsters, monument_total) = make_entries(&[("guardian", 1, 2, 4)]);
    let (outpost_monsters, outpost_total) = make_entries(&[("pillager", 1, 1, 1)]);
    let (swamp_hut_monsters, swamp_hut_monsters_total) = make_entries(&[("witch", 1, 1, 1)]);
    let (swamp_hut_creatures, swamp_hut_creatures_total) = make_entries(&[("cat", 1, 1, 1)]);
    let structures = StructureOverrideTables {
        fortress_monsters,
        fortress_total,
        monument_monsters,
        monument_total,
        outpost_monsters,
        outpost_total,
        swamp_hut_monsters,
        swamp_hut_monsters_total,
        swamp_hut_creatures,
        swamp_hut_creatures_total,
    };

    let entities = ents.list.iter().map(entity_spawn_info).collect();
    SpawnTables { biomes, block_flags, entities, structures }
}

/// Resolves Vanilla 26.3 `NaturalSpawner.mobsAt` structure spawn overrides at `(bx, by, bz)`.
/// Returns `Some((slice, total_weight))` when a structure override applies (an empty slice means
/// spawning is explicitly suppressed, e.g. Ancient City, Trial Chambers, or Monument water mobs).
fn resolve_structure_override<'a>(
    tbl: &'a SpawnTables,
    boxes: &[StructureBox],
    cat: MobCategory,
    bx: i32,
    by: i32,
    bz: i32,
    below_is_nether_bricks: bool,
) -> Option<(&'a [SpawnEntry], u32)> {
    for b in boxes {
        if !b.contains(bx, by, bz) {
            continue;
        }
        match b.kind {
            StructureOverrideKind::Fortress => {
                if cat == MobCategory::Monster && (b.is_piece || below_is_nether_bricks) {
                    return Some((&tbl.structures.fortress_monsters, tbl.structures.fortress_total));
                }
            }
            StructureOverrideKind::OceanMonument if !b.is_piece => match cat {
                MobCategory::Monster => return Some((&tbl.structures.monument_monsters, tbl.structures.monument_total)),
                MobCategory::UndergroundWaterCreature | MobCategory::Axolotls => return Some((&[], 0)),
                _ => {}
            },
            StructureOverrideKind::PillagerOutpost if !b.is_piece => {
                if cat == MobCategory::Monster {
                    return Some((&tbl.structures.outpost_monsters, tbl.structures.outpost_total));
                }
            }
            StructureOverrideKind::SwampHut if b.is_piece => match cat {
                MobCategory::Monster => {
                    return Some((&tbl.structures.swamp_hut_monsters, tbl.structures.swamp_hut_monsters_total));
                }
                MobCategory::Creature => {
                    return Some((&tbl.structures.swamp_hut_creatures, tbl.structures.swamp_hut_creatures_total));
                }
                _ => {}
            },
            StructureOverrideKind::AncientCity if !b.is_piece => return Some((&[], 0)),
            StructureOverrideKind::TrialChambers if b.is_piece => return Some((&[], 0)),
            _ => {}
        }
    }
    None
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
    let min_y = chunk.min_y();
    let max_y = chunk.max_y();
    if !(min_y..=max_y).contains(&y) {
        return (if y > max_y { 15 } else { 0 }, 0);
    }
    let sy = ((y - min_y) >> 4) as usize;
    if sy >= chunk.sections.len() {
        return (15, 0);
    }
    let ly = ((y - min_y) & 15) as usize;
    let sec = &chunk.sections[sy];
    let sky = match &sec.sky {
        Some(arr) => nibble_at(arr, lx, ly, lz),
        None => {
            let mb = chunk.motion_blocking[lx + lz * 16] as i32 + min_y;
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
fn can_see_sky_chunk(chunk: &Chunk, lx: usize, y: i32, lz: usize) -> bool {
    let mb = chunk.motion_blocking[lx + lz * 16];
    mb == 0 || y >= mb as i32 + chunk.min_y()
}

#[inline]
fn check_monster_light_dim(chunk: &Chunk, lx: usize, y: i32, lz: usize, darken: u8, blk_limit: u8, has_sky: bool, rng: &mut u64) -> bool {
    let (sky, blk) = chunk_light(chunk, lx, y, lz);
    if blk > blk_limit {
        return false;
    }
    if !has_sky {
        return true;
    }
    if i32::from(sky) > next_int(rng, 32) {
        return false;
    }
    let raw = blk.max(sky.saturating_sub(darken));
    i32::from(raw) <= next_int(rng, 8)
}

#[inline]
fn check_monster_light(chunk: &Chunk, lx: usize, y: i32, lz: usize, darken: u8, rng: &mut u64) -> bool {
    check_monster_light_dim(chunk, lx, y, lz, darken, 0, true, rng)
}

#[inline]
fn is_bright_enough_for_animal(chunk: &Chunk, lx: usize, y: i32, lz: usize) -> bool {
    let (sky, blk) = chunk_light(chunk, lx, y, lz);
    sky.max(blk) > 8
}

#[inline]
fn pick_entry(entries: &[SpawnEntry], total_w: u32, pick: i32) -> Option<SpawnEntry> {
    if entries.is_empty() || total_w == 0 {
        return None;
    }
    let mut rem = pick;
    for &e in entries {
        rem -= i32::from(e.weight);
        if rem < 0 {
            return Some(e);
        }
    }
    entries.last().copied()
}

/// Checks `SpawnPlacements.isSpawnPositionOk` against `chunk` at `(lx, y, lz)`.
#[inline]
fn is_placement_ok(tbl: &SpawnTables, placement: PlacementKind, chunk: &Chunk, lx: usize, y: i32, lz: usize) -> bool {
    if !(chunk.min_y() + 1..chunk.max_y() - 1).contains(&y) {
        return false;
    }
    let bf = |st: u16| tbl.block_flags.get(st as usize).copied().unwrap_or(0);
    let feet = chunk.get(lx as i32, y, lz as i32);
    let above = chunk.get(lx as i32, y + 1, lz as i32);
    match placement {
        PlacementKind::NoRestrictions => true,
        PlacementKind::InWater => (bf(feet) & SF_WATER) != 0 && (bf(above) & SF_REDSTONE_CONDUCTOR) == 0,
        PlacementKind::InLava => (bf(feet) & SF_LAVA) != 0,
        PlacementKind::OnGround => {
            let below = chunk.get(lx as i32, y - 1, lz as i32);
            (bf(below) & SF_SOLID_TOP) != 0 && (bf(feet) & SF_VALID_EMPTY) != 0 && (bf(above) & SF_VALID_EMPTY) != 0
        }
    }
}

/// Exact vanilla `SpawnPlacements.checkSpawnRules` for all Overworld/Nether/End mobs.
#[allow(clippy::too_many_arguments)]
fn check_spawn_rules(
    tbl: &SpawnTables,
    rule: RuleKind,
    chunk: &Chunk,
    cx: i32,
    cz: i32,
    lx: usize,
    y: i32,
    lz: usize,
    biome_flags: u8,
    darken: u8,
    blk_limit: u8,
    has_sky: bool,
    moon_br: f32,
    world_seed: u64,
    rng: &mut u64,
) -> bool {
    let bf = |st: u16| tbl.block_flags.get(st as usize).copied().unwrap_or(0);
    let below = chunk.get(lx as i32, y - 1, lz as i32);
    let feet = chunk.get(lx as i32, y, lz as i32);
    let above = chunk.get(lx as i32, y + 1, lz as i32);
    let bf_below = bf(below);
    match rule {
        RuleKind::Monster => check_monster_light_dim(chunk, lx, y, lz, darken, blk_limit, has_sky, rng),
        RuleKind::SurfaceMonster => can_see_sky_chunk(chunk, lx, y, lz) && check_monster_light_dim(chunk, lx, y, lz, darken, blk_limit, has_sky, rng),
        RuleKind::Stray => {
            // Exact `Stray.checkStraySpawnRules`: skip powder snow above, then check sky + monster light.
            let max_y = chunk.max_y();
            let mut cy = y;
            while cy < max_y && (bf(chunk.get(lx as i32, cy, lz as i32)) & SF_POWDER_SNOW) != 0 {
                cy += 1;
            }
            can_see_sky_chunk(chunk, lx, cy, lz) && check_monster_light_dim(chunk, lx, y, lz, darken, blk_limit, has_sky, rng)
        }
        RuleKind::AnyLightMonster | RuleKind::Mob => true,
        RuleKind::NetherMobNoWart => (bf_below & SF_NETHER_WART) == 0,
        RuleKind::Ghast => next_int(rng, 20) == 0,
        RuleKind::Slime => {
            if (biome_flags & BF_SURFACE_SLIME) != 0 && y > 50 && y < 70 {
                // Exact Vanilla 26.3 `Slime.checkSlimeSpawnRules`: moon_brightness (0.0 new moon .. 1.0 full moon).
                let (sky, blk) = chunk_light(chunk, lx, y, lz);
                let raw = blk.max(sky.saturating_sub(darken));
                if next_f32(rng) < 0.5 && next_f32(rng) < moon_br && i32::from(raw) <= next_int(rng, 8) {
                    return true;
                }
            }
            y < 40 && is_slime_chunk(world_seed, cx, cz) && next_int(rng, 10) == 0
        }
        RuleKind::Drowned => {
            if (bf_below & SF_WATER) == 0 || (bf(feet) & SF_WATER) == 0 {
                return false;
            }
            if !check_monster_light(chunk, lx, y, lz, darken, rng) {
                return false;
            }
            if (biome_flags & BF_MORE_DROWNED) != 0 {
                next_int(rng, 15) == 0
            } else {
                y < SEA_LEVEL - 5 && next_int(rng, 40) == 0
            }
        }
        RuleKind::Animal => (bf_below & SF_ANIMALS_ON) != 0 && is_bright_enough_for_animal(chunk, lx, y, lz),
        RuleKind::Armadillo => (bf_below & SF_ARMADILLO_ON) != 0 && is_bright_enough_for_animal(chunk, lx, y, lz),
        RuleKind::Camel => (bf_below & SF_CAMELS_ON) != 0 && is_bright_enough_for_animal(chunk, lx, y, lz),
        RuleKind::Mooshroom => (bf_below & SF_MOOSHROOMS_ON) != 0 && is_bright_enough_for_animal(chunk, lx, y, lz),
        RuleKind::Ocelot => next_int(rng, 3) != 0,
        RuleKind::Fox => (bf_below & SF_FOXES_ON) != 0 && is_bright_enough_for_animal(chunk, lx, y, lz),
        RuleKind::Frog => (bf_below & SF_FROGS_ON) != 0 && is_bright_enough_for_animal(chunk, lx, y, lz),
        RuleKind::Goat => (bf_below & SF_GOATS_ON) != 0 && is_bright_enough_for_animal(chunk, lx, y, lz),
        RuleKind::Parrot => (bf_below & SF_PARROTS_ON) != 0 && is_bright_enough_for_animal(chunk, lx, y, lz),
        RuleKind::PolarBear => {
            if !is_bright_enough_for_animal(chunk, lx, y, lz) {
                return false;
            }
            if (biome_flags & BF_POLAR_BEAR_ALT) != 0 {
                (bf_below & SF_POLAR_ALT_ON) != 0
            } else {
                (bf_below & SF_ANIMALS_ON) != 0
            }
        }
        RuleKind::Rabbit => (bf_below & SF_RABBITS_ON) != 0 && is_bright_enough_for_animal(chunk, lx, y, lz),
        RuleKind::Turtle => y < SEA_LEVEL + 4 && (bf_below & SF_SAND) != 0 && is_bright_enough_for_animal(chunk, lx, y, lz),
        RuleKind::Wolf => (bf_below & SF_WOLVES_ON) != 0 && is_bright_enough_for_animal(chunk, lx, y, lz),
        RuleKind::Bat => {
            let ws_y = chunk.world_surface[lx + lz * 16] as i32 + chunk.min_y();
            let (sky, blk) = chunk_light(chunk, lx, y, lz);
            let raw = blk.max(sky.saturating_sub(darken));
            y < ws_y && next_int(rng, 2) == 0 && i32::from(raw) <= next_int(rng, 4) && (bf_below & SF_BATS_ON) != 0
        }
        RuleKind::SurfaceWater => {
            (SEA_LEVEL - 13..=SEA_LEVEL).contains(&y) && (bf_below & SF_WATER) != 0 && (bf(above) & SF_WATER_BLOCK) != 0
        }
        RuleKind::TropicalFish => {
            (bf_below & SF_WATER) != 0
                && (bf(above) & SF_WATER_BLOCK) != 0
                && ((biome_flags & BF_TROPICAL_ANY_HEIGHT) != 0 || (SEA_LEVEL - 13..=SEA_LEVEL).contains(&y))
        }
        RuleKind::GlowSquid => {
            // Exact `GlowSquid.checkGlowSquidSpawnRules`: y <= seaLevel - 33 (30), rawBrightness(0) == 0, water block.
            let (sky, blk) = chunk_light(chunk, lx, y, lz);
            y <= SEA_LEVEL - 33 && sky == 0 && blk == 0 && (bf(feet) & SF_WATER_BLOCK) != 0
        }
        RuleKind::Axolotl => (bf_below & SF_AXOLOTLS_ON) != 0,
        RuleKind::Nautilus => {
            (SEA_LEVEL - 25..=SEA_LEVEL - 5).contains(&y) && (bf_below & SF_WATER) != 0 && (bf(above) & SF_WATER_BLOCK) != 0
        }
        RuleKind::Strider => (bf(feet) & SF_LAVA) != 0 && (bf(above) & SF_VALID_EMPTY) != 0,
    }
}

/// Zero-allocation exact vanilla `level.noCollision(type.getSpawnAABB(x, y, z))`.
/// Prevents wide/tall mobs (spiders `1.4`, drowned `1.95`, fish) from spawning inside solid or waterlogged blocks.
fn no_block_collision<F>(mut get_block: F, min_y: i32, max_y: i32, x: f64, y: f64, z: f64, width: f32, height: f32) -> bool
where
    F: FnMut(i32, i32, i32) -> Option<u16>,
{
    let hw = width as f64 * 0.5;
    let a0 = x - hw;
    let a1 = y;
    let a2 = z - hw;
    let a3 = x + hw;
    let a4 = y + height as f64;
    let a5 = z + hw;
    let x0 = (a0 - 1e-7).floor() as i32;
    let x1 = (a3 + 1e-7).floor() as i32;
    // One extra layer below: fences and walls are 1.5 blocks tall (`BlockCollisions`).
    let y0 = (a1 - 1.0).floor() as i32;
    let y1 = (a4 + 1e-7).floor() as i32;
    let z0 = (a2 - 1e-7).floor() as i32;
    let z1 = (a5 + 1e-7).floor() as i32;
    let blocks = &rine_data::get().blocks;
    for by in y0..=y1 {
        if !(min_y..=max_y).contains(&by) {
            continue;
        }
        for bz in z0..=z1 {
            for bx in x0..=x1 {
                let Some(st) = get_block(bx, by, bz) else {
                    return false;
                };
                if st == 0 {
                    continue;
                }
                let shape = &blocks.shapes[blocks.state(st).shape as usize];
                for bb in shape {
                    let b0 = bx as f64 + bb[0] as f64;
                    let b1 = by as f64 + bb[1] as f64;
                    let b2 = bz as f64 + bb[2] as f64;
                    let b3 = bx as f64 + bb[3] as f64;
                    let b4 = by as f64 + bb[4] as f64;
                    let b5 = bz as f64 + bb[5] as f64;
                    if a0 < b3 - 1e-7 && a3 > b0 + 1e-7 && a1 < b4 - 1e-7 && a4 > b1 + 1e-7 && a2 < b5 - 1e-7 && a5 > b2 + 1e-7 {
                        return false;
                    }
                }
            }
        }
    }
    true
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

/// Exact vanilla 26.3 `NoiseBasedChunkGenerator.spawnOriginalMobs` ->
/// `NaturalSpawner.spawnMobsForChunkGeneration`. Runs once per freshly generated chunk.
pub fn spawn_chunk_gen_mobs(
    chunk: &Chunk,
    dim: rine_world::DimensionId,
    world_seed: i64,
    ents: &mut Entities,
    next_eid: &mut i32,
    ent_meta: &mut AHashMap<i32, crate::game::cmd::EntMeta>,
) {
    let tbl = tables();
    let cp = chunk.pos;
    let xo = cp.x * 16;
    let zo = cp.z * 16;
    let min_y = chunk.min_y();
    let max_y = chunk.max_y();
    let biome_id = chunk.biome_at(0, max_y, 0) as usize;
    let b_spawns = tbl.biomes.get(biome_id).unwrap_or(&tbl.biomes[0]);
    let creatures = &b_spawns.cats[1];
    let total_w = b_spawns.totals[1];
    if creatures.is_empty() || total_w == 0 || b_spawns.creature_prob <= 0.0 {
        return;
    }

    let mut jrng = JavaRandom::from_decoration_seed(world_seed, xo, zo);
    let mut rule_rng = (world_seed as u64)
        ^ ((cp.x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
        ^ ((cp.z as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9))
        | 1;

    while jrng.next_float() < b_spawns.creature_prob {
        let pick = jrng.next_int(total_w as i32);
        let Some(entry) = pick_entry(creatures, total_w, pick) else { break };
        let einfo = tbl.entities[entry.ty as usize];
        if !einfo.can_summon {
            continue;
        }
        let count = entry.min_count as i32 + jrng.next_int((i32::from(entry.max_count) - i32::from(entry.min_count) + 1).max(1));
        let mut lx = jrng.next_int(16);
        let mut lz = jrng.next_int(16);
        let start_lx = lx;
        let start_lz = lz;
        let mut group_size = 0i32;

        for _ in 0..count {
            let mut success = false;
            for _attempt in 0..4 {
                if success {
                    break;
                }
                let col = (lx as usize & 15) + (lz as usize & 15) * 16;
                let hm = match einfo.heightmap {
                    HeightmapKind::MotionBlocking => chunk.motion_blocking[col],
                    HeightmapKind::MotionBlockingNoLeaves => chunk.motion_blocking_no_leaves[col],
                };
                let y = hm as i32 + min_y;
                if is_placement_ok(tbl, einfo.placement, chunk, lx as usize, y, lz as usize) {
                    let w = einfo.width as f64;
                    let gx = xo + lx;
                    let gz = zo + lz;
                    let fx = (gx as f64).clamp(xo as f64 + w, xo as f64 + 16.0 - w);
                    let fz = (gz as f64).clamp(zo as f64 + w, zo as f64 + 16.0 - w);
                    let flx = ((fx.floor() as i32) - xo).clamp(0, 15) as usize;
                    let flz = ((fz.floor() as i32) - zo).clamp(0, 15) as usize;
                    let no_col = no_block_collision(
                        |bx, by, bz| {
                            if (bx >> 4) == cp.x && (bz >> 4) == cp.z {
                                Some(chunk.get(bx & 15, by, bz & 15))
                            } else {
                                Some(0)
                            }
                        },
                        min_y,
                        max_y,
                        fx,
                        y as f64,
                        fz,
                        einfo.width,
                        einfo.height,
                    );
                    if no_col
                        && check_spawn_rules(
                            tbl,
                            einfo.rule,
                            chunk,
                            cp.x,
                            cp.z,
                            flx,
                            y,
                            flz,
                            b_spawns.flags,
                            0,
                            if dim == rine_world::DimensionId::Nether { 7 } else { 0 },
                            dim == rine_world::DimensionId::Overworld,
                            1.0,
                            world_seed as u64,
                            &mut rule_rng,
                        )
                    {
                        let yaw = jrng.next_float() * 360.0;
                        let eid = *next_eid;
                        *next_eid += 1;
                        let pos = [fx, y as f64, fz];
                        let kind = crate::game::entity_data::other_kind(entry.ty);
                        let mut e = Ent::new(eid, Uuid::new_v4(), entry.ty, kind, pos, [0.0; 3]);
                        e.dim = dim;
                        e.rot[0] = yaw;
                        e.on_ground = true;
                        e.sent_pos = pos;
                        if let Kind::Mob(m) = &mut e.kind {
                            m.y_head_rot = yaw;
                            m.y_body_rot = yaw;
                            m.sent_rot[0] = yaw;
                            m.sent_head_rot = yaw;
                            let diff = super::finalize::DifficultyInstance::new(2, 0, 0);
                            let _ = super::finalize::finalize_mob_spawn(m, biome_id as u8, diff, true, group_size);
                        }
                        ents.spawn(e);
                        ent_meta.entry(eid).or_default();
                        group_size += 1;
                        success = true;
                    }
                }

                lx += jrng.next_int(5) - jrng.next_int(5);
                lz += jrng.next_int(5) - jrng.next_int(5);
                while !(0..16).contains(&lx) || !(0..16).contains(&lz) {
                    lx = start_lx + jrng.next_int(5) - jrng.next_int(5);
                    lz = start_lz + jrng.next_int(5) - jrng.next_int(5);
                }
            }
        }
    }
}

/// Runs exact vanilla 26.3 `NaturalSpawner.spawnForChunk` once per tick across all 7 categories
/// and all active dimensions (`Overworld`, `Nether`, `End`).
pub fn tick_spawner(g: &mut Game) {
    if !g.rules.bool("spawn_mobs") {
        return;
    }
    let diff_level = crate::game::cmd::commands::world::difficulty(g);
    let spawn_monsters = g.rules.bool("spawn_monsters") && diff_level > 0;
    let spawn_persistent = g.tick % 400 == 0;
    let tbl = tables();
    let world_spawn = g.spawn;
    let world_seed = g.world_seed as u64;

    for dim in [rine_world::DimensionId::Overworld, rine_world::DimensionId::Nether, rine_world::DimensionId::End] {
        let mut player_positions: [(f64, f64, f64); 64] = [(0.0, 0.0, 0.0); 64];
        let mut player_chunks: [ChunkPos; 64] = [ChunkPos::new(0, 0); 64];
        let mut overflow_players: Vec<[f64; 3]> = Vec::new();
        let mut p_len = 0usize;
        let mut sc = std::mem::take(&mut g.entities.spawn_near_scratch);
        sc.player_chunks.clear();
        sc.pc_vec.clear();
        for p in g.players.iter().flatten() {
            if p.dead || p.gamemode == 3 || p.dim != dim {
                continue;
            }
            let pc = p.chunk();
            if sc.player_chunks.insert(pc) {
                sc.pc_vec.push(pc);
            }
            if p_len < 64 {
                player_positions[p_len] = (p.pos[0], p.pos[1], p.pos[2]);
                player_chunks[p_len] = pc;
                p_len += 1;
            } else {
                overflow_players.push(p.pos);
            }
        }
        if p_len == 0 {
            g.entities.spawn_near_scratch = sc;
            continue;
        }

        // Spawnable chunks: loaded chunks within 8 chunks (~128 blocks) of any active player in O(P + C).
        let mut spawn_chunks = std::mem::take(&mut g.entities.spawn_chunks);
        spawn_chunks.clear();
        collect_chunks_near_players(g.dim_world(dim), 8, &mut sc, |cp| spawn_chunks.push(cp));
        g.entities.spawn_near_scratch = sc;

        let n_chunks = spawn_chunks.len() as i32;
        if n_chunks == 0 {
            g.entities.spawn_chunks = spawn_chunks;
            continue;
        }

        let mut dim_counts = [0i32; 7];
        if dim == rine_world::DimensionId::Overworld {
            for ci in 0..7 {
                dim_counts[ci] = g.entities.mob_counts[SPAWN_CATS[ci] as usize];
            }
        } else {
            for e in &g.entities.list {
                if e.removed || e.dim != dim {
                    continue;
                }
                if let Kind::Mob(m) = &e.kind {
                    if !m.persistence_required {
                        let ci = profile(e.ty).category as usize;
                        if ci < 7 {
                            dim_counts[ci] += 1;
                        }
                    }
                }
            }
        }

        let mut caps = [0i32; 7];
        let mut need = [false; 7];
        let mut any_needed = false;
        for (ci, cat) in SPAWN_CATS.iter().enumerate() {
            let allowed = match *cat {
                MobCategory::Monster => spawn_monsters,
                MobCategory::Creature => spawn_persistent,
                _ => true,
            };
            if !allowed {
                continue;
            }
            let cap = (cat.max_per_chunk() * n_chunks) / MAGIC_CHUNKS;
            caps[ci] = cap;
            if dim_counts[ci] < cap {
                need[ci] = true;
                any_needed = true;
            }
        }
        if !any_needed {
            g.entities.spawn_chunks = spawn_chunks;
            continue;
        }

        let use_local_caps = p_len > 1 && overflow_players.is_empty();
        let mut local_counts = [[0i32; 7]; 64];
        if use_local_caps {
            for e in &g.entities.list {
                if e.removed || e.dim != dim {
                    continue;
                }
                let Kind::Mob(m) = &e.kind else { continue };
                if m.persistence_required {
                    continue;
                }
                let ci = profile(e.ty).category as usize;
                if ci >= 7 || !need[ci] {
                    continue;
                }
                let ec = e.chunk();
                for pi in 0..p_len {
                    if (ec.x - player_chunks[pi].x).abs() <= 8 && (ec.z - player_chunks[pi].z).abs() <= 8 {
                        local_counts[pi][ci] += 1;
                    }
                }
            }
        }

        let has_sky = dim == rine_world::DimensionId::Overworld;
        let blk_limit = if dim == rine_world::DimensionId::Nether { 7 } else { 0 };
        let darken = if has_sky { sky_darken(g.day_time) } else { 15 };
        let moon_br = moon_brightness(g.day_time);
        let mut rng = (g.tick.wrapping_add(1).wrapping_add(dim as u64)).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xBF58_476D_1CE4_E5B9;
        let _ = next_u64(&mut rng);

        // Build PotentialCalculator charges (`soul_sand_valley`, `warped_forest`) once per dimension tick.
        let mut potential = PotentialCalculator::default();
        if dim == rine_world::DimensionId::Nether {
            let world_ref = g.dim_world(dim);
            for e in &g.entities.list {
                if e.removed || e.dim != dim {
                    continue;
                }
                let Kind::Mob(m) = &e.kind else { continue };
                if m.persistence_required {
                    continue;
                }
                let bx = e.pos[0].floor() as i32;
                let by = e.pos[1].floor() as i32;
                let bz = e.pos[2].floor() as i32;
                if let Some(cslot) = world_ref.chunks.get(&ChunkPos::of_block(bx, bz)) {
                    let bid = cslot.chunk.biome_at(bx & 15, by, bz & 15) as usize;
                    if let Some(cost) = tbl.biomes.get(bid).and_then(|b| b.costs.get(&e.ty)) {
                        potential.add_charge([bx, by, bz], cost.charge);
                    }
                }
            }
        }

        // Collect structure spawn-override bounding boxes across loaded chunks once per dimension tick.
        let mut struct_boxes: Vec<StructureBox> = Vec::new();
        {
            let world_ref = g.dim_world(dim);
            for &cp in &spawn_chunks {
                if let Some(slot) = world_ref.chunks.get(&cp) {
                    if !slot.chunk.structures.starts.is_empty() {
                        collect_chunk_structure_boxes(&slot.chunk, &mut struct_boxes);
                    }
                }
            }
        }

        let mut to_spawn = std::mem::take(&mut g.entities.spawn_pending);
        to_spawn.clear();
        let mut added_cat = [0i32; 7];

        let len = spawn_chunks.len();
        for i in (1..len).rev() {
            let j = (next_u64(&mut rng) as usize) % (i + 1);
            spawn_chunks.swap(i, j);
        }

        // Build reusable 128-block supercell player grid when >16 active players:
        // since MobCategory::despawn_distance() <= 128, exact min_p_d2 within 576..=max_d2 only depends on the 3x3 cells.
        thread_local! {
            static SPAWN_PGRID: std::cell::RefCell<AHashMap<(i32, i32), Vec<[f64; 3]>>> = std::cell::RefCell::new(AHashMap::new());
        }
        let total_players = p_len + overflow_players.len();
        let use_pgrid = total_players > 16;
        if use_pgrid {
            SPAWN_PGRID.with(|cell| {
                let mut gmap = cell.borrow_mut();
                for v in gmap.values_mut() {
                    v.clear();
                }
                for &(ax, ay, az) in &player_positions[..p_len] {
                    gmap.entry(((ax.floor() as i32) >> 7, (az.floor() as i32) >> 7)).or_default().push([ax, ay, az]);
                }
                for &p in &overflow_players {
                    gmap.entry(((p[0].floor() as i32) >> 7, (p[2].floor() as i32) >> 7)).or_default().push(p);
                }
                gmap.retain(|_, v| !v.is_empty());
            });
        }

        let world = g.dim_world(dim);
        for &cp in &spawn_chunks {
            if !need.iter().any(|&b| b) {
                break;
            }
            let Some(slot) = world.chunks.get(&cp) else { continue };
            let chunk = &slot.chunk;

            for (ci, &cat) in SPAWN_CATS.iter().enumerate() {
                if !need[ci] {
                    continue;
                }
                if dim_counts[ci] + added_cat[ci] >= caps[ci] {
                    need[ci] = false;
                    continue;
                }
                if use_local_caps {
                    let limit = cat.max_per_chunk();
                    let mut local_ok = false;
                    for pi in 0..p_len {
                        if (cp.x - player_chunks[pi].x).abs() <= 8
                            && (cp.z - player_chunks[pi].z).abs() <= 8
                            && local_counts[pi][ci] < limit
                        {
                            local_ok = true;
                            break;
                        }
                    }
                    if !local_ok {
                        continue;
                    }
                }

                let min_y = chunk.min_y();
                let max_y = chunk.max_y();
                let lx = next_int(&mut rng, 16);
                let lz = next_int(&mut rng, 16);
                // Vanilla `NaturalSpawner.getRandomPosWithin`: `getHeight(WORLD_SURFACE) + 1`.
                let top_empty_y = (chunk.world_surface[lx as usize + (lz as usize) * 16] as i32 + min_y + 1).clamp(min_y + 1, max_y);
                let y = min_y + next_int(&mut rng, (top_empty_y - min_y + 1).max(1));
                if !(min_y + 1..max_y - 1).contains(&y) {
                    continue;
                }

                let start_st = chunk.get(lx, y, lz);
                if (tbl.block_flags.get(start_st as usize).copied().unwrap_or(0) & SF_REDSTONE_CONDUCTOR) != 0 {
                    continue;
                }

                let max_d = cat.despawn_distance() as f64;
                let max_d2 = max_d * max_d;
                let mut cluster_size = 0i32;

                'groups: for _group in 0..3 {
                    let mut gx = cp.x * 16 + lx;
                    let mut gz = cp.z * 16 + lz;
                    let mut current: Option<SpawnEntry> = None;
                    let mut max_in_group = 1 + next_int(&mut rng, 4);
                    let mut group_size = 0i32;

                    let mut ll = 0;
                    while ll < max_in_group {
                        ll += 1;
                        if dim_counts[ci] + added_cat[ci] >= caps[ci] {
                            need[ci] = false;
                            break 'groups;
                        }

                        gx += next_int(&mut rng, 6) - next_int(&mut rng, 6);
                        gz += next_int(&mut rng, 6) - next_int(&mut rng, 6);
                        let px = gx as f64 + 0.5;
                        let py = y as f64;
                        let pz = gz as f64 + 0.5;

                        let mut min_p_d2 = f64::INFINITY;
                        if use_pgrid {
                            let sx = gx >> 7;
                            let sz = gz >> 7;
                            SPAWN_PGRID.with(|cell| {
                                let gmap = cell.borrow();
                                'pgrid: for ox in (sx - 1)..=(sx + 1) {
                                    for oz in (sz - 1)..=(sz + 1) {
                                        let Some(bucket) = gmap.get(&(ox, oz)) else { continue };
                                        for &[ax, ay, az] in bucket {
                                            let d2 = (px - ax).powi(2) + (py - ay).powi(2) + (pz - az).powi(2);
                                            if d2 < min_p_d2 {
                                                min_p_d2 = d2;
                                                if d2 < 576.0 {
                                                    break 'pgrid;
                                                }
                                            }
                                        }
                                    }
                                }
                            });
                        } else {
                            for i in 0..p_len {
                                let (ax, ay, az) = player_positions[i];
                                let d2 = (px - ax).powi(2) + (py - ay).powi(2) + (pz - az).powi(2);
                                if d2 < min_p_d2 {
                                    min_p_d2 = d2;
                                    if d2 < 576.0 {
                                        break;
                                    }
                                }
                            }
                        }
                        if !(576.0..=max_d2).contains(&min_p_d2) {
                            continue;
                        }
                        if has_sky {
                            let sd2 = (px - world_spawn[0]).powi(2) + (py - world_spawn[1]).powi(2) + (pz - world_spawn[2]).powi(2);
                            if sd2 < 576.0 {
                                continue;
                            }
                        }

                        let tcx = gx >> 4;
                        let tcz = gz >> 4;
                        let c = if tcx == cp.x && tcz == cp.z {
                            chunk
                        } else {
                            let Some(cslot) = world.chunks.get(&ChunkPos::new(tcx, tcz)) else { continue };
                            &cslot.chunk
                        };
                        let clx = (gx & 15) as usize;
                        let clz = (gz & 15) as usize;
                        let biome_id = c.biome_at(clx as i32, y, clz as i32) as usize;
                        let b_spawns = tbl.biomes.get(biome_id).unwrap_or(&tbl.biomes[0]);
                        let below_is_nether_bricks = y > min_y
                            && (tbl.block_flags.get(c.get(clx as i32, y - 1, clz as i32) as usize).copied().unwrap_or(0)
                                & SF_NETHER_BRICKS)
                                != 0;
                        let (spawn_list, spawn_total): (&[SpawnEntry], u32) = if !struct_boxes.is_empty() {
                            resolve_structure_override(tbl, &struct_boxes, cat, gx, y, gz, below_is_nether_bricks)
                                .unwrap_or((&b_spawns.cats[ci][..], b_spawns.totals[ci]))
                        } else {
                            (&b_spawns.cats[ci][..], b_spawns.totals[ci])
                        };

                        let entry = match current {
                            Some(e) => {
                                if !spawn_list.iter().any(|x| x.ty == e.ty) {
                                    continue;
                                }
                                e
                            }
                            None => {
                                if cat == MobCategory::WaterAmbient
                                    && (b_spawns.flags & BF_REDUCED_WATER_AMBIENT) != 0
                                    && next_f32(&mut rng) < 0.98
                                {
                                    break;
                                }
                                if spawn_list.is_empty() || spawn_total == 0 {
                                    break;
                                }
                                let pick = next_int(&mut rng, spawn_total as i32);
                                let Some(e) = pick_entry(spawn_list, spawn_total, pick) else { break };
                                current = Some(e);
                                max_in_group =
                                    e.min_count as i32 + next_int(&mut rng, (i32::from(e.max_count) - i32::from(e.min_count) + 1).max(1));
                                e
                            }
                        };

                        let einfo = tbl.entities[entry.ty as usize];
                        if !einfo.can_summon {
                            continue;
                        }
                        if let Some(cost) = b_spawns.costs.get(&entry.ty) {
                            if potential.get_potential_energy_change([gx, y, gz], cost.charge) > cost.energy_budget {
                                continue;
                            }
                        }
                        if !is_placement_ok(tbl, einfo.placement, c, clx, y, clz) {
                            continue;
                        }
                        if !check_spawn_rules(tbl, einfo.rule, c, tcx, tcz, clx, y, clz, b_spawns.flags, darken, blk_limit, has_sky, moon_br, world_seed, &mut rng) {
                            continue;
                        }
                        let no_col = no_block_collision(
                            |bx, by, bz| {
                                let bcx = bx >> 4;
                                let bcz = bz >> 4;
                                if bcx == tcx && bcz == tcz {
                                    Some(c.get(bx & 15, by, bz & 15))
                                } else {
                                    world.chunks.get(&ChunkPos::new(bcx, bcz)).map(|s| s.chunk.get(bx & 15, by, bz & 15))
                                }
                            },
                            min_y,
                            max_y,
                            px,
                            py,
                            pz,
                            einfo.width,
                            einfo.height,
                        );
                        if !no_col {
                            continue;
                        }

                        let yaw = (next_f64(&mut rng) * 360.0) as f32;
                        to_spawn.push((entry.ty, [px, py, pz], yaw));
                        if let Some(cost) = b_spawns.costs.get(&entry.ty) {
                            potential.add_charge([gx, y, gz], cost.charge);
                        }
                        cluster_size += 1;
                        group_size += 1;
                        added_cat[ci] += 1;
                        if use_local_caps {
                            for pi in 0..p_len {
                                if (tcx - player_chunks[pi].x).abs() <= 8 && (tcz - player_chunks[pi].z).abs() <= 8 {
                                    local_counts[pi][ci] += 1;
                                }
                            }
                        }
                        if cluster_size >= einfo.max_cluster {
                            break 'groups;
                        }
                        if group_size >= max_in_group {
                            break;
                        }
                    }
                }
            }
        }

        g.entities.spawn_chunks = spawn_chunks;

        for (spawn_idx, (ty, pos, yaw)) in to_spawn.drain(..).enumerate() {
            let bx = pos[0].floor() as i32;
            let by = pos[1].floor() as i32;
            let bz = pos[2].floor() as i32;
            let (biome_id, chunk_inhabited) = g
                .dim_world(dim)
                .chunks
                .get(&ChunkPos::of_block(bx, bz))
                .map_or((0u8, 0i64), |s| (s.chunk.biome_at(bx & 15, by, bz & 15), s.chunk.inhabited_time));
            let chunk_diff = super::finalize::DifficultyInstance::new(diff_level, g.day_time, chunk_inhabited);
            let eid = spawn_mob_in(g, dim, ty, pos);
            let mut extra_mount = None;
            if let Some(i) = g.entities.slot_of(eid) {
                let e = &mut g.entities.list[i];
                e.rot[0] = yaw;
                e.on_ground = true;
                if let Kind::Mob(m) = &mut e.kind {
                    m.y_head_rot = yaw;
                    m.y_body_rot = yaw;
                    m.sent_rot[0] = yaw;
                    m.sent_head_rot = yaw;
                    extra_mount = super::finalize::finalize_mob_spawn(m, biome_id, chunk_diff, true, spawn_idx as i32);
                }
            }
            if let Some(mount) = extra_mount {
                let minfo = tbl.entities[mount.ty as usize];
                let mount_fits = {
                    let w = g.dim_world(dim);
                    no_block_collision(
                        |mx, my, mz| w.chunks.get(&ChunkPos::new(mx >> 4, mz >> 4)).map(|s| s.chunk.get(mx & 15, my, mz & 15)),
                        dim.min_y(),
                        dim.max_y(),
                        pos[0],
                        pos[1],
                        pos[2],
                        minfo.width,
                        minfo.height,
                    )
                };
                if !mount_fits {
                    continue;
                }
                let comp_eid = spawn_mob_in(g, dim, mount.ty, pos);
                if let Some(ci) = g.entities.slot_of(comp_eid) {
                    let ce = &mut g.entities.list[ci];
                    ce.rot[0] = yaw;
                    ce.on_ground = true;
                    if let Kind::Mob(cm) = &mut ce.kind {
                        cm.y_head_rot = yaw;
                        cm.y_body_rot = yaw;
                        cm.sent_rot[0] = yaw;
                        cm.sent_head_rot = yaw;
                        let _ = super::finalize::finalize_mob_spawn(cm, biome_id, chunk_diff, false, 0);
                        if mount.force_baby {
                            cm.is_baby = true;
                            cm.baby_age = -24_000;
                            cm.sent_is_baby = true;
                        }
                        if mount.mainhand_override != 0 {
                            let eq = cm.equip.get_or_insert_with(|| Box::new(super::equip::MobEquip::default()));
                            eq.set_slot(super::equip::SLOT_MAINHAND, crate::stack::Stack::new(mount.mainhand_override, 1));
                            eq.dirty_mask = 0;
                        }
                    }
                }
                let (rider, vehicle) = if mount.companion_is_vehicle {
                    (eid, comp_eid)
                } else {
                    (comp_eid, eid)
                };
                super::effects::mount_entity(&mut g.entities, |_| false, rider, vehicle);
            }
        }
        g.entities.spawn_pending = to_spawn;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::game::{entity, Game};
    use crate::net::{offline_uuid, ClientInfo, NewPlayer, Out, Shared};
    use rine_world::ChunkPos;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::Arc;

    #[test]
    fn glow_squid_never_spawns_in_surface_river_only_deep_dark_water() {
        rine_data::init();
        let tbl = tables();
        let gs_ty = rine_data::get().entities.id("glow_squid").unwrap() as usize;
        let sq_ty = rine_data::get().entities.id("squid").unwrap() as usize;
        let water = rine_data::get().blocks.parse_state("water[level=0]").unwrap();
        let stone = rine_data::get().blocks.default_state("stone");

        let mut c = Chunk::new(ChunkPos::new(0, 0));
        // Surface river at y=58..=62 open to sky + deep sealed dark cave pool at y=18..=22
        for x in 0..16 {
            for z in 0..16 {
                c.set_raw(x, 17, z, stone);
                for y in 18..=22 {
                    c.set_raw(x, y, z, water);
                }
                c.set_raw(x, 23, z, stone);
                c.set_raw(x, 57, z, stone);
                for y in 58..=62 {
                    c.set_raw(x, y, z, water);
                }
            }
        }
        c.finish_bulk();
        rine_world::light::light_chunk(&mut c);

        let mut rng = 777u64;
        // GlowSquid REJECTED in surface river (y=60, sunlit)
        assert!(!check_spawn_rules(tbl, tbl.entities[gs_ty].rule, &c, 0, 0, 8, 60, 8, 0, 0, 0, true, 1.0, 0, &mut rng));
        // GlowSquid ALLOWED in deep dark cave water (y=20, rawBrightness == 0)
        assert!(check_spawn_rules(tbl, tbl.entities[gs_ty].rule, &c, 0, 0, 8, 20, 8, 0, 0, 0, true, 1.0, 0, &mut rng));
        // Regular Squid ALLOWED in surface river (y=60) and REJECTED at y=20
        assert!(check_spawn_rules(tbl, tbl.entities[sq_ty].rule, &c, 0, 0, 8, 60, 8, 0, 0, 0, true, 1.0, 0, &mut rng));
        assert!(!check_spawn_rules(tbl, tbl.entities[sq_ty].rule, &c, 0, 0, 8, 20, 8, 0, 0, 0, true, 1.0, 0, &mut rng));
    }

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
        // Build flat grass surface at y=63 so both surface animals and night monsters have valid ground
        let grass = rine_data::get().blocks.default_state("grass_block");
        let plains_id = rine_data::get().registries.synced("minecraft:worldgen/biome").id("minecraft:plains").unwrap() as u8;
        let mut gen_list = Vec::new();
        for dx in -4..=4 {
            for dz in -4..=4 {
                let cp = ChunkPos::new(sc.x + dx, sc.z + dz);
                gen_list.push(cp);
                if let Some(s) = g.world.chunks.get_mut(&cp) {
                    let c = &mut s.chunk;
                    c.fill_biome(plains_id);
                    for x in 0..16 {
                        for z in 0..16 {
                            for y in 64..=c.max_y() {
                                c.set_raw(x, y, z, 0);
                            }
                            c.set_raw(x, 63, z, grass);
                        }
                    }
                    c.finish_bulk();
                    rine_world::light::light_chunk(c);
                }
            }
        }
        let _ = entity::spawn_mob;

        // Chunk-gen passive creature spawning must populate surface herds across 81 plains chunks!
        for &cp in &gen_list {
            if let Some(s) = g.world.chunks.get(&cp) {
                spawn_chunk_gen_mobs(&s.chunk, rine_world::DimensionId::Overworld, g.world_seed, &mut g.entities, &mut g.next_eid, &mut g.ent_meta);
            }
        }
        assert!(
            g.entities.mob_counts[MobCategory::Creature as usize] > 0,
            "chunk-gen spawner must spawn passive surface animals across plains chunks"
        );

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

        // 2. Disabled spawn_mobs: spawner spawns zero monsters even at midnight
        g.day_time = 18000;
        for _ in 0..5 {
            tick_spawner(&mut g);
        }
        assert_eq!(g.entities.mob_counts[MobCategory::Monster as usize], 0);

        // 3. Enable spawn_mobs at midnight on Normal -> monsters spawn >=24m from player & never exceed cap
        if let Some(idx) = crate::game::cmd::rules::GameRules::index("spawn_mobs") {
            g.rules.set(idx, crate::game::cmd::rules::Value::Bool(true));
        }
        for _ in 0..60 {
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
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nether_end_and_glow_squid_spawn_rules() {
        rine_data::init();
        let d = rine_data::get();
        let tbl = tables();
        let mut ch = Chunk::new(ChunkPos::new(0, 0));
        let netherrack = d.blocks.default_state("netherrack");
        let wart = d.blocks.default_state("nether_wart_block");

        // Piglin/Hoglin/ZombifiedPiglin must reject nether_wart_block (SF_NETHER_WART)
        ch.set_raw(8, 64, 8, netherrack);
        ch.set_raw(9, 64, 8, wart);
        ch.finish_bulk();
        let piglin_ty = d.entities.id("piglin").unwrap() as usize;
        let mut rng = 42u64;
        assert!(check_spawn_rules(tbl, tbl.entities[piglin_ty].rule, &ch, 0, 0, 8, 65, 8, 0, 0, 7, false, 1.0, 0, &mut rng));
        assert!(
            !check_spawn_rules(tbl, tbl.entities[piglin_ty].rule, &ch, 0, 0, 9, 65, 8, 0, 0, 7, false, 1.0, 0, &mut rng),
            "Piglin must reject nether_wart_block"
        );

        // Verify biome_spawns has Nether & End entries
        let biome_reg = d.registries.find("minecraft:worldgen/biome").unwrap();
        let nw = biome_reg.id("minecraft:nether_wastes").unwrap() as usize;
        let end_b = biome_reg.id("minecraft:the_end").unwrap() as usize;
        assert!(!tbl.biomes[nw].cats[MobCategory::Monster as usize].is_empty(), "nether_wastes must have monster spawns");
        assert!(!tbl.biomes[end_b].cats[MobCategory::Monster as usize].is_empty(), "the_end must have enderman spawns");
    }

    #[test]
    fn swamp_slime_moon_phase_potential_calculator_and_structure_overrides() {
        rine_data::init();
        let d = rine_data::get();
        let tbl = tables();

        // 1. Moon brightness phase table: phase 0 (day 0) = 1.0 (full), phase 4 (day 4) = 0.0 (new moon)
        assert!((moon_brightness(18_000) - 1.0).abs() < 1e-6);
        assert!((moon_brightness(4 * 24_000 + 18_000) - 0.0).abs() < 1e-6);

        let mut swamp_chunk = Chunk::new(ChunkPos::new(10, 10));
        let grass = d.blocks.default_state("grass_block");
        for x in 0..16 {
            for z in 0..16 {
                swamp_chunk.set_raw(x, 60, z, grass);
            }
        }
        swamp_chunk.finish_bulk();
        rine_world::light::light_chunk(&mut swamp_chunk);

        let slime_ty = d.entities.id("slime").unwrap() as usize;
        let mut rng_new = 999u64;
        let mut spawns_new_moon = 0;
        let mut rng_full = 999u64;
        let mut spawns_full_moon = 0;
        for _ in 0..200 {
            if check_spawn_rules(tbl, tbl.entities[slime_ty].rule, &swamp_chunk, 10, 10, 8, 61, 8, BF_SURFACE_SLIME, 11, 0, true, 0.0, 12345, &mut rng_new) {
                spawns_new_moon += 1;
            }
            if check_spawn_rules(tbl, tbl.entities[slime_ty].rule, &swamp_chunk, 10, 10, 8, 61, 8, BF_SURFACE_SLIME, 11, 0, true, 1.0, 12345, &mut rng_full) {
                spawns_full_moon += 1;
            }
        }
        assert_eq!(spawns_new_moon, 0, "swamp slimes must NEVER spawn during new moon (brightness 0.0)");
        assert!(spawns_full_moon > 20, "swamp slimes must spawn during full moon (brightness 1.0), got {spawns_full_moon}");

        // 2. PotentialCalculator in soul_sand_valley (charge 0.7, energy_budget 0.15)
        let biome_reg = d.registries.find("minecraft:worldgen/biome").unwrap();
        let ssv = biome_reg.id("minecraft:soul_sand_valley").unwrap() as usize;
        let skel_ty = d.entities.id("skeleton").unwrap() as u16;
        let cost = tbl.biomes[ssv].costs.get(&skel_ty).expect("soul_sand_valley skeleton MobSpawnCost");
        assert!((cost.charge - 0.7).abs() < 1e-6 && (cost.energy_budget - 0.15).abs() < 1e-6);
        let mut pot = PotentialCalculator::default();
        assert!(pot.get_potential_energy_change([0, 64, 0], cost.charge) <= cost.energy_budget);
        pot.add_charge([0, 64, 0], cost.charge);
        // 2 blocks away: (0.7 / 2.0) * 0.7 = 0.245 > 0.15 -> blocked!
        assert!(pot.get_potential_energy_change([2, 64, 0], cost.charge) > cost.energy_budget);
        // 10 blocks away: (0.7 / 10.0) * 0.7 = 0.049 <= 0.15 -> allowed!
        assert!(pot.get_potential_energy_change([10, 64, 0], cost.charge) <= cost.energy_budget);

        // 3. StructureSpawnOverride (Fortress, Monument, AncientCity)
        let boxes = vec![
            StructureBox { kind: StructureOverrideKind::Fortress, bb: [0, 40, 0, 32, 80, 32], is_piece: true },
            StructureBox { kind: StructureOverrideKind::OceanMonument, bb: [100, 30, 100, 158, 62, 158], is_piece: false },
            StructureBox { kind: StructureOverrideKind::AncientCity, bb: [-50, -55, -50, -10, -20, -10], is_piece: false },
        ];
        let blaze_ty = d.entities.id("blaze").unwrap() as u16;
        let ws_ty = d.entities.id("wither_skeleton").unwrap() as u16;
        let guard_ty = d.entities.id("guardian").unwrap() as u16;
        let (f_list, f_tot) = resolve_structure_override(tbl, &boxes, MobCategory::Monster, 10, 50, 10, false).expect("fortress override");
        assert!(f_tot > 0 && f_list.iter().any(|e| e.ty == blaze_ty) && f_list.iter().any(|e| e.ty == ws_ty));
        let (m_list, m_tot) = resolve_structure_override(tbl, &boxes, MobCategory::Monster, 120, 45, 120, false).expect("monument override");
        assert!(m_tot > 0 && m_list.iter().any(|e| e.ty == guard_ty));
        let (ac_list, ac_tot) = resolve_structure_override(tbl, &boxes, MobCategory::Monster, -30, -40, -30, false).expect("ancient city override");
        assert!(ac_list.is_empty() && ac_tot == 0, "Ancient City must suppress all natural spawns");
    }

    #[test]
    fn underwater_spawning_rejects_stone_bricks_waterlogged_solids_and_unloaded_borders() {
        rine_data::init();
        let d = rine_data::get();
        let tbl = tables();
        let water = d.blocks.parse_state("water[level=0]").unwrap();
        let bricks = d.blocks.default_state("stone_bricks");
        let wet_stairs = d.blocks.parse_state("stone_brick_stairs[waterlogged=true]").unwrap();
        let wet_slab = d.blocks.parse_state("stone_brick_slab[type=bottom,waterlogged=true]").unwrap();
        let wet_wall = d.blocks.parse_state("stone_brick_wall[waterlogged=true]").unwrap();
        let wet_chest = d.blocks.parse_state("chest[waterlogged=true]").unwrap();

        let mut c = Chunk::new(ChunkPos::new(0, 0));
        for x in 0..16 {
            for z in 0..16 {
                for y in 45..=62 {
                    c.set_raw(x, y, z, water);
                }
            }
        }
        // Ocean ruin obstacles in water
        c.set_raw(4, 55, 4, bricks);
        c.set_raw(6, 55, 4, wet_stairs);
        c.set_raw(8, 55, 4, wet_slab);
        c.set_raw(10, 54, 4, wet_wall); // 1.5-tall wall extends into y=55
        c.set_raw(12, 55, 4, wet_chest);
        c.set_raw(4, 56, 8, bricks); // solid ceiling at y=56 blocks 1.95-tall drowned at y=55
        c.finish_bulk();

        let cod = tbl.entities[d.entities.id("cod").unwrap() as usize];
        let drowned = tbl.entities[d.entities.id("drowned").unwrap() as usize];
        let squid = tbl.entities[d.entities.id("squid").unwrap() as usize];
        let get_in_chunk = |bx: i32, by: i32, bz: i32| {
            if (bx >> 4) == 0 && (bz >> 4) == 0 {
                Some(c.get(bx & 15, by, bz & 15))
            } else {
                None
            }
        };

        // Open water at (2, 55, 2) must allow cod, squid, drowned
        for einfo in [cod, squid, drowned] {
            assert!(is_placement_ok(tbl, einfo.placement, &c, 2, 55, 2));
            assert!(no_block_collision(get_in_chunk, c.min_y(), c.max_y(), 2.5, 55.0, 2.5, einfo.width, einfo.height));
        }

        // Solid stone_bricks, waterlogged stairs/slab/chest, and 1.5-tall wall below must reject all aquatic mobs
        for (bx, bz) in [(4, 4), (6, 4), (8, 4), (10, 4), (12, 4)] {
            for einfo in [cod, squid, drowned] {
                assert!(
                    !no_block_collision(get_in_chunk, c.min_y(), c.max_y(), bx as f64 + 0.5, 55.0, bz as f64 + 0.5, einfo.width, einfo.height),
                    "aquatic mob must not spawn colliding with block at ({bx}, 55, {bz})"
                );
            }
        }
        // Drowned (1.95 tall) must not spawn under stone_bricks ceiling at y=56
        assert!(!no_block_collision(get_in_chunk, c.min_y(), c.max_y(), 4.5, 55.0, 8.5, drowned.width, drowned.height));
        // Unloaded chunk boundary must reject wide spawn AABB crossing into unloaded chunk (-1, 0)
        assert!(!no_block_collision(get_in_chunk, c.min_y(), c.max_y(), 0.2, 55.0, 2.5, squid.width, squid.height));

        // Swimming collision: cod, squid, and drowned pushing into stone_bricks & waterlogged stairs never clip inside
        let dir = std::env::temp_dir().join(format!("rine-swim-col-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let mut world = crate::game::world::World::new(1, &dir.to_string_lossy(), false);
        let mut sc = Chunk::new(ChunkPos::new(0, 0));
        for x in 0..16 {
            for z in 0..16 {
                for y in 50..=62 {
                    sc.set_raw(x, y, z, water);
                }
            }
        }
        for y in 52..=58 {
            for z in 4..=10 {
                sc.set_raw(8, y, z, if y % 2 == 0 { bricks } else { wet_stairs });
            }
        }
        sc.finish_bulk();
        world.chunks.insert(ChunkPos::new(0, 0), crate::game::world::ChunkSlot {
            chunk: Box::new(sc),
            frame: None,
            forget_frame: None,
            viewers: Vec::new(),
            idle_since: 0,
            uid: 1,
        });
        let mut cache = super::super::path_type::ChunkBlockCache::new(&world);
        for (name, w, h) in [("cod", cod.width as f64, cod.height as f64), ("squid", squid.width as f64, squid.height as f64), ("drowned", drowned.width as f64, drowned.height as f64)] {
            let mut pos = [7.2, 55.0, 7.5];
            let mut vel = [0.25, 0.0, 0.0];
            let mut on_ground = false;
            for _ in 0..10 {
                vel[0] = 0.25;
                let _ = crate::game::entity::move_box_cached(&mut cache, &mut pos, &mut vel, 0.0, w, h, &mut on_ground, 0.6);
                assert!(
                    pos[0] + w * 0.5 <= 8.0 + 1e-6,
                    "{name} clipped into underwater wall at x=8: pos_x={} half_w={}",
                    pos[0],
                    w * 0.5
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
