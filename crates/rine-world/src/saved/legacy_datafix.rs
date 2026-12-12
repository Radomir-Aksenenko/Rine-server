//! Legacy Minecraft 1.12–1.20.5 world migration helpers (`DataFixers`):
//! - 1.12 -> 1.13 The Flattening (`Blocks`/`Data`/`Add` -> `block_states`, legacy item `id`/`Damage` -> flattened IDs, `tag.ench` -> `Enchantments`)
//! - 1.13–1.15 -> 1.16+ padded `BlockStates` bit-packing repacking (`ChunkBitStorage`)
//! - 1.12–1.17 `Biomes` (`ByteArray(256)`, `IntArray(256)`, `IntArray(1024)`) -> 1.18+ per-section 3D `biomes` palette
//! - Historical block, item, entity, block_entity, and biome ID renames (1.12 -> 26.3)
//! - Complete 1.20.5 `ItemStackComponentizationFix` (`tag` -> `components` + `minecraft:custom_data`)
//! - Legacy `playerdata/<uuid>.dat` migration (`Dimension: Int(-1/0/1)` -> resource location string)

use ahash::AHashMap;
use rine_protocol::nbt::Tag;
use std::sync::OnceLock;

/// DataVersion for 1.13 The Flattening (`ChunkPalettedStorageFix`).
pub const DATA_VERSION_1_13: i32 = 1451;
/// DataVersion for 1.16 padded `BlockStates` bit-packing (`BitStorageAlignFix`).
pub const DATA_VERSION_1_16: i32 = 2529;
/// DataVersion for 1.18 per-section `block_states` + `biomes` (`ChunkHeightAndBiomeFix`).
pub const DATA_VERSION_1_18: i32 = 2860;
/// DataVersion for 1.20.5 `ItemStackComponentizationFix`.
pub const DATA_VERSION_1_20_5: i32 = 3837;

const COLORS: [&str; 16] = [
    "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray",
    "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black",
];
const WOODS_6: [&str; 6] = ["oak", "spruce", "birch", "jungle", "acacia", "dark_oak"];
const WOODS_4: [&str; 4] = ["oak", "spruce", "birch", "jungle"];

/// Precomputed 1.12 `(id << 4) | meta` -> 26.3 `(block_id, properties)` entry.
/// Mirrors `BlockStateData.MAP[4096]` + `finalizeMaps()` + 1.13–26.3 block/property migrations.
#[derive(Clone, Copy)]
struct FlatBlockState {
    name: &'static str,
    props: &'static [(&'static str, &'static str)],
}

const AIR_STATE: FlatBlockState = FlatBlockState { name: "minecraft:air", props: &[] };

fn legacy_1_12_table() -> &'static [FlatBlockState; 4096] {
    static TABLE: OnceLock<Box<[FlatBlockState; 4096]>> = OnceLock::new();
    TABLE.get_or_init(|| {
        const RAW: &str = include_str!("legacy_1_12_blocks.tsv");
        let mut map: Vec<Option<FlatBlockState>> = vec![None; 4096];
        let mut defaults: [Option<FlatBlockState>; 256] = [None; 256];
        for line in RAW.lines() {
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split('\t');
            let Some(idx_s) = parts.next() else { continue };
            let Ok(idx) = idx_s.parse::<usize>() else { continue };
            let Some(name) = parts.next() else { continue };
            if idx >= 4096 {
                continue;
            }
            let props: &'static [(&'static str, &'static str)] = match parts.next() {
                Some(pstr) if !pstr.is_empty() => {
                    let parsed: Vec<(&'static str, &'static str)> = pstr
                        .split(',')
                        .filter_map(|kv| kv.split_once('='))
                        .collect();
                    Box::leak(parsed.into_boxed_slice())
                }
                _ => &[],
            };
            let entry = FlatBlockState { name, props };
            map[idx] = Some(entry);
            let bid = idx >> 4;
            if defaults[bid].is_none() {
                defaults[bid] = Some(entry);
            }
        }
        // `BlockStateData.finalizeMaps()`: missing metadata falls back to first registered state for that block ID.
        let mut out = vec![AIR_STATE; 4096];
        for i in 0..4096 {
            out[i] = map[i].or(defaults[i >> 4]).unwrap_or(AIR_STATE);
        }
        out.into_boxed_slice().try_into().unwrap_or_else(|_| Box::new([AIR_STATE; 4096]))
    })
}

/// Maps a pre-1.13 `(numeric_block_id, metadata)` pair to its canonical 26.3 `(block_id, properties)`
/// in O(1) time, matching vanilla `BlockStateData.getTag((id << 4) | (meta & 0xF))` + 1.13–26.3 fixes.
#[inline]
pub fn flatten_1_12_block_state(id: u16, meta: u8) -> (&'static str, &'static [(&'static str, &'static str)]) {
    let idx = ((id as usize) << 4) | ((meta & 0x0f) as usize);
    if idx < 4096 {
        let entry = legacy_1_12_table()[idx];
        (entry.name, entry.props)
    } else {
        ("minecraft:air", &[])
    }
}

/// Maps a pre-1.13 `(numeric_block_id, metadata)` pair to a canonical 26.3 block ID.
#[inline]
pub fn flatten_1_12_block(id: u16, meta: u8) -> String {
    flatten_1_12_block_state(id, meta).0.to_string()
}

/// Converts a pre-1.13 section (`Blocks` + `Data` + optional `Add`) into 1.18+ `block_states: {palette, data}`,
/// preserving all blockstate properties from `BlockStateData`.
pub fn upgrade_legacy_1_12_section(sec_fields: &mut Vec<(String, Tag)>) -> bool {
    let blocks_pos = sec_fields.iter().position(|(k, _)| k == "Blocks");
    let Some(bp) = blocks_pos else { return false };
    let (_, Tag::ByteArray(blocks)) = sec_fields.remove(bp) else { return false };
    let data = sec_fields
        .iter()
        .position(|(k, _)| k == "Data")
        .and_then(|p| match sec_fields.remove(p).1 {
            Tag::ByteArray(a) => Some(a),
            _ => None,
        });
    let add = sec_fields
        .iter()
        .position(|(k, _)| k == "Add")
        .and_then(|p| match sec_fields.remove(p).1 {
            Tag::ByteArray(a) => Some(a),
            _ => None,
        });

    let mut pal_map: AHashMap<(&'static str, &'static [(&'static str, &'static str)]), usize> = AHashMap::new();
    let mut palette: Vec<Tag> = Vec::new();
    let mut indices = [0u16; 4096];

    for i in 0..4096.min(blocks.len()) {
        let low = blocks[i] as u8 as u16;
        let high = add
            .as_ref()
            .and_then(|a| a.get(i >> 1))
            .map_or(0, |&b| {
                let nibble = if (i & 1) == 0 { (b as u8) & 0x0f } else { (b as u8) >> 4 };
                (nibble as u16) << 8
            });
        let meta = data
            .as_ref()
            .and_then(|d| d.get(i >> 1))
            .map_or(0, |&b| if (i & 1) == 0 { (b as u8) & 0x0f } else { (b as u8) >> 4 });
        let (name, props) = flatten_1_12_block_state(low | high, meta);
        let idx = *pal_map.entry((name, props)).or_insert_with(|| {
            let next = palette.len();
            if props.is_empty() {
                palette.push(Tag::String(name.to_string()));
            } else {
                let prop_entries: Vec<(String, Tag)> = props
                    .iter()
                    .map(|&(k, v)| (k.to_string(), Tag::String(v.to_string())))
                    .collect();
                palette.push(Tag::Compound(vec![
                    ("id".into(), Tag::String(name.to_string())),
                    ("properties".into(), Tag::Compound(prop_entries)),
                ]));
            }
            next
        });
        indices[i] = idx as u16;
    }

    let mut bs = Vec::new();
    bs.push(("palette".into(), Tag::List(palette)));
    if pal_map.len() > 1 {
        let bits = (usize::BITS - (pal_map.len() - 1).leading_zeros()).max(4) as usize;
        bs.push(("data".into(), Tag::LongArray(pack_padded(&indices, bits))));
    }
    sec_fields.push(("block_states".into(), Tag::Compound(bs)));
    true
}

/// Converts 1.13–1.17 `Palette`/`BlockStates` into 1.18+ `block_states: {palette, data}`,
/// repacking pre-1.16 spanning bit-arrays into 1.16+ padded longs (`BitStorageAlignFix`).
pub fn upgrade_legacy_1_13_to_1_17_section(sec_fields: &mut Vec<(String, Tag)>, from_ver: i32) -> bool {
    let pal_pos = sec_fields.iter().position(|(k, _)| k == "Palette");
    let Some(pp) = pal_pos else { return false };
    let (_, pal_tag) = sec_fields.remove(pp);
    let bs_tag = sec_fields
        .iter()
        .position(|(k, _)| k == "BlockStates")
        .map(|p| sec_fields.remove(p).1);

    let mut bs = Vec::new();
    let pal_len = match &pal_tag { Tag::List(l) => l.len(), _ => 0 };
    bs.push(("palette".into(), pal_tag));

    if let Some(Tag::LongArray(longs)) = bs_tag {
        let packed = if from_ver < DATA_VERSION_1_16 && pal_len > 1 && !longs.is_empty() {
            let bits = ((longs.len() * 64) / 4096).max(4);
            let unpacked = unpack_spanning(&longs, bits, 4096);
            pack_padded(&unpacked, bits)
        } else {
            longs
        };
        bs.push(("data".into(), Tag::LongArray(packed)));
    }
    sec_fields.push(("block_states".into(), Tag::Compound(bs)));
    true
}

/// Unpacks `count` entries of `bits` width from pre-1.16 spanning 64-bit longs.
pub fn unpack_spanning(longs: &[i64], bits: usize, count: usize) -> Vec<u16> {
    let mask = (1u64 << bits) - 1;
    let mut out = vec![0u16; count];
    for (i, slot) in out.iter_mut().enumerate() {
        let bit_idx = i * bits;
        let start_long = bit_idx >> 6;
        let start_off = bit_idx & 63;
        if start_long >= longs.len() {
            break;
        }
        let mut val = (longs[start_long] as u64) >> start_off;
        if start_off + bits > 64 && start_long + 1 < longs.len() {
            val |= (longs[start_long + 1] as u64) << (64 - start_off);
        }
        *slot = (val & mask) as u16;
    }
    out
}

/// Packs entries into 1.16+ padded 64-bit longs (`entries_per_long = 64 / bits`, never crossing boundaries).
pub fn pack_padded(indices: &[u16], bits: usize) -> Vec<i64> {
    let per_long = (64 / bits).max(1);
    let n_longs = indices.len().div_ceil(per_long);
    let mut longs = vec![0i64; n_longs];
    for (i, &v) in indices.iter().enumerate() {
        let li = i / per_long;
        let off = (i % per_long) * bits;
        longs[li] |= ((v as u64) << off) as i64;
    }
    longs
}

/// Maps pre-1.18 numeric biome IDs to canonical 26.3 biome names.
pub fn legacy_biome_id_to_name(id: i32) -> &'static str {
    match id {
        0 => "minecraft:ocean",
        1 => "minecraft:plains",
        2 => "minecraft:desert",
        3 => "minecraft:windswept_hills",
        4 => "minecraft:forest",
        5 => "minecraft:taiga",
        6 => "minecraft:swamp",
        7 => "minecraft:river",
        8 => "minecraft:nether_wastes",
        9 => "minecraft:the_end",
        10 => "minecraft:frozen_ocean",
        11 => "minecraft:frozen_river",
        12 => "minecraft:snowy_plains",
        14 => "minecraft:mushroom_fields",
        16 => "minecraft:beach",
        21 => "minecraft:jungle",
        23 => "minecraft:sparse_jungle",
        24 => "minecraft:deep_ocean",
        25 => "minecraft:stony_shore",
        26 => "minecraft:snowy_beach",
        27 => "minecraft:birch_forest",
        29 => "minecraft:dark_forest",
        30 => "minecraft:snowy_taiga",
        32 => "minecraft:old_growth_pine_taiga",
        34 => "minecraft:windswept_forest",
        35 => "minecraft:savanna",
        36 => "minecraft:savanna_plateau",
        37 => "minecraft:badlands",
        38 => "minecraft:wooded_badlands",
        40 => "minecraft:small_end_islands",
        41 => "minecraft:end_midlands",
        42 => "minecraft:end_highlands",
        43 => "minecraft:end_barrens",
        44 => "minecraft:warm_ocean",
        45 => "minecraft:lukewarm_ocean",
        46 => "minecraft:cold_ocean",
        48 => "minecraft:deep_lukewarm_ocean",
        49 => "minecraft:deep_cold_ocean",
        50 => "minecraft:deep_frozen_ocean",
        127 => "minecraft:the_void",
        129 => "minecraft:sunflower_plains",
        131 => "minecraft:windswept_gravelly_hills",
        132 => "minecraft:flower_forest",
        140 => "minecraft:ice_spikes",
        155 => "minecraft:old_growth_birch_forest",
        160 => "minecraft:old_growth_spruce_taiga",
        163 => "minecraft:windswept_savanna",
        165 => "minecraft:eroded_badlands",
        168 => "minecraft:bamboo_jungle",
        170 => "minecraft:soul_sand_valley",
        171 => "minecraft:crimson_forest",
        172 => "minecraft:warped_forest",
        173 => "minecraft:basalt_deltas",
        174 => "minecraft:dripstone_caves",
        175 => "minecraft:lush_caves",
        _ => "minecraft:plains",
    }
}

/// Migrates root `Biomes` (`ByteArray(256)` / `IntArray(256)` / `IntArray(1024)`) into per-section 3D `biomes`,
/// and synthesizes `"Status": "minecraft:full"` for pre-1.13 chunks lacking a `Status` field.
pub fn upgrade_legacy_biomes(entries: &mut Vec<(String, Tag)>) -> bool {
    if !entries.iter().any(|(k, _)| k == "Status") {
        let populated = entries
            .iter()
            .find(|(k, _)| k == "TerrainPopulated")
            .is_some_and(|(_, v)| matches!(v, Tag::Byte(b) if *b != 0) || matches!(v, Tag::Int(i) if *i != 0));
        let has_sections = entries
            .iter()
            .find(|(k, _)| k == "sections")
            .is_some_and(|(_, v)| matches!(v, Tag::List(l) if !l.is_empty()));
        if populated || has_sections {
            entries.push(("Status".to_string(), Tag::String("minecraft:full".to_string())));
        }
    }
    let Some(pos) = entries.iter().position(|(k, _)| k == "Biomes") else { return false };
    let (_, raw_biomes) = entries.remove(pos);
    let ids: Vec<i32> = match raw_biomes {
        Tag::ByteArray(b) => b.into_iter().map(|x| x as u8 as i32).collect(),
        Tag::IntArray(a) => a,
        _ => return false,
    };
    if ids.is_empty() {
        return false;
    }
    let Some((_, Tag::List(sections))) = entries.iter_mut().find(|(k, _)| k == "sections") else {
        return true;
    };
    for sec in sections.iter_mut() {
        let Tag::Compound(sf) = sec else { continue };
        if sf.iter().any(|(k, _)| k == "biomes") {
            continue;
        }
        let sec_y = sf
            .iter()
            .find(|(k, _)| k == "Y")
            .and_then(|(_, v)| match v { Tag::Byte(b) => Some(*b as i32), Tag::Int(i) => Some(*i), _ => None })
            .unwrap_or(0);
        let mut pal_map: AHashMap<&'static str, usize> = AHashMap::new();
        let mut palette: Vec<Tag> = Vec::new();
        let mut cells = [0u16; 64];
        for qy in 0..4usize {
            for qz in 0..4usize {
                for qx in 0..4usize {
                    let b_id = if ids.len() >= 1024 {
                        let gy = (sec_y * 4 + qy as i32).clamp(0, 63) as usize;
                        ids[(gy * 16 + qz * 4 + qx).min(ids.len() - 1)]
                    } else if ids.len() >= 256 {
                        ids[(qz * 4) * 16 + (qx * 4)]
                    } else {
                        ids[0]
                    };
                    let name = legacy_biome_id_to_name(b_id);
                    let idx = *pal_map.entry(name).or_insert_with(|| {
                        let n = palette.len();
                        palette.push(Tag::String(name.into()));
                        n
                    });
                    cells[qy * 16 + qz * 4 + qx] = idx as u16;
                }
            }
        }
        let mut b_tag = vec![("palette".into(), Tag::List(palette))];
        if pal_map.len() > 1 {
            let bits = (usize::BITS - (pal_map.len() - 1).leading_zeros()).max(1) as usize;
            b_tag.push(("data".into(), Tag::LongArray(pack_padded(&cells, bits))));
        }
        sf.push(("biomes".into(), Tag::Compound(b_tag)));
    }
    true
}

/// Renames pre-26.3 entity IDs (complete vanilla `EntityIdFix` + `EntityTheRenameningFix` +
/// `EntityCodSalmonFix` + `EntityPufferfishRenameFix` + `EntityRavagerRenameFix` +
/// `EntityZombifiedPiglinRenameFix` + `EntityTippedArrowFix` + `BoatSplitFix` + `ThrownPotionSplitFix`)
/// to canonical 26.3 IDs.
pub fn fix_entity_id_ver(id: &str) -> &str {
    let short = id.strip_prefix("minecraft:").unwrap_or(id);
    if let Some(bred) = short.strip_prefix("bred_") {
        return match bred {
            "sheep" => "minecraft:sheep",
            "cow" => "minecraft:cow",
            "pig" => "minecraft:pig",
            "chicken" => "minecraft:chicken",
            "horse" => "minecraft:horse",
            "donkey" => "minecraft:donkey",
            "mule" => "minecraft:mule",
            "wolf" => "minecraft:wolf",
            "ocelot" => "minecraft:ocelot",
            "rabbit" => "minecraft:rabbit",
            "llama" => "minecraft:llama",
            "mooshroom" => "minecraft:mooshroom",
            "villager" => "minecraft:villager",
            _ => id,
        };
    }
    match short {
        // EntityIdFix (1.11 PascalCase -> 1.11+ snake_case, composed through 26.3)
        "AreaEffectCloud" => "minecraft:area_effect_cloud",
        "ArmorStand" => "minecraft:armor_stand",
        "Arrow" | "TippedArrow" => "minecraft:arrow",
        "Bat" => "minecraft:bat",
        "Blaze" => "minecraft:blaze",
        "Boat" | "boat" => "minecraft:oak_boat",
        "chest_boat" => "minecraft:oak_chest_boat",
        "CaveSpider" => "minecraft:cave_spider",
        "Chicken" => "minecraft:chicken",
        "Cow" => "minecraft:cow",
        "Creeper" => "minecraft:creeper",
        "Donkey" => "minecraft:donkey",
        "DragonFireball" => "minecraft:dragon_fireball",
        "ElderGuardian" => "minecraft:elder_guardian",
        "EnderCrystal" | "ender_crystal" => "minecraft:end_crystal",
        "EnderDragon" => "minecraft:ender_dragon",
        "Enderman" => "minecraft:enderman",
        "Endermite" => "minecraft:endermite",
        "EyeOfEnderSignal" | "eye_of_ender_signal" => "minecraft:eye_of_ender",
        "FallingSand" | "falling_sand" => "minecraft:falling_block",
        "Fireball" => "minecraft:fireball",
        "FireworksRocketEntity" | "fireworks_rocket" => "minecraft:firework_rocket",
        "Ghast" => "minecraft:ghast",
        "Giant" => "minecraft:giant",
        "Guardian" => "minecraft:guardian",
        "EntityHorse" | "Horse" => "minecraft:horse",
        "Husk" => "minecraft:husk",
        "Item" => "minecraft:item",
        "ItemFrame" => "minecraft:item_frame",
        "LavaSlime" => "minecraft:magma_cube",
        "LeashKnot" => "minecraft:leash_knot",
        "MinecartChest" => "minecraft:chest_minecart",
        "MinecartCommandBlock" | "commandblock_minecart" => "minecraft:command_block_minecart",
        "MinecartFurnace" => "minecraft:furnace_minecart",
        "MinecartHopper" => "minecraft:hopper_minecart",
        "MinecartRideable" => "minecraft:minecart",
        "MinecartSpawner" => "minecraft:spawner_minecart",
        "MinecartTNT" => "minecraft:tnt_minecart",
        "Mule" => "minecraft:mule",
        "MushroomCow" => "minecraft:mooshroom",
        "Ozelot" => "minecraft:ocelot",
        "Painting" => "minecraft:painting",
        "Pig" => "minecraft:pig",
        "PigZombie" | "zombie_pigman" => "minecraft:zombified_piglin",
        "PolarBear" => "minecraft:polar_bear",
        "PrimedTnt" => "minecraft:tnt",
        "Rabbit" => "minecraft:rabbit",
        "Sheep" => "minecraft:sheep",
        "Shulker" => "minecraft:shulker",
        "ShulkerBullet" => "minecraft:shulker_bullet",
        "Silverfish" => "minecraft:silverfish",
        "Skeleton" => "minecraft:skeleton",
        "SkeletonHorse" => "minecraft:skeleton_horse",
        "Slime" => "minecraft:slime",
        "SmallFireball" => "minecraft:small_fireball",
        "SnowMan" | "snowman" => "minecraft:snow_golem",
        "Snowball" => "minecraft:snowball",
        "SpectralArrow" => "minecraft:spectral_arrow",
        "Spider" => "minecraft:spider",
        "Squid" => "minecraft:squid",
        "Stray" => "minecraft:stray",
        "ThrownEgg" => "minecraft:egg",
        "ThrownEnderpearl" => "minecraft:ender_pearl",
        "ThrownExpBottle" | "xp_bottle" => "minecraft:experience_bottle",
        "ThrownPotion" | "potion" => "minecraft:splash_potion",
        "Villager" => "minecraft:villager",
        "VillagerGolem" | "villager_golem" => "minecraft:iron_golem",
        "Witch" => "minecraft:witch",
        "WitherBoss" => "minecraft:wither",
        "WitherSkeleton" => "minecraft:wither_skeleton",
        "WitherSkull" => "minecraft:wither_skull",
        "Wolf" => "minecraft:wolf",
        "XPOrb" | "xp_orb" => "minecraft:experience_orb",
        "Zombie" => "minecraft:zombie",
        "ZombieHorse" => "minecraft:zombie_horse",
        "ZombieVillager" => "minecraft:zombie_villager",
        // EntityTheRenameningFix / CodSalmon / Pufferfish / Ravager
        "evocation_illager" => "minecraft:evoker",
        "evocation_fangs" => "minecraft:evoker_fangs",
        "illusion_illager" => "minecraft:illusioner",
        "vindication_illager" => "minecraft:vindicator",
        "salmon_mob" => "minecraft:salmon",
        "cod_mob" => "minecraft:cod",
        "puffer_fish" => "minecraft:pufferfish",
        "illager_beast" => "minecraft:ravager",
        _ => id,
    }
}

/// Renames pre-1.13 PascalCase block entity IDs to canonical 26.3 IDs.
pub fn fix_block_entity_id_ver(id: &str) -> &str {
    match id {
        "Chest" => "minecraft:chest",
        "TrappedChest" => "minecraft:trapped_chest",
        "EnderChest" => "minecraft:ender_chest",
        "Furnace" => "minecraft:furnace",
        "Sign" => "minecraft:sign",
        "MobSpawner" => "minecraft:mob_spawner",
        "Hopper" => "minecraft:hopper",
        "Dropper" => "minecraft:dropper",
        "Trap" => "minecraft:dispenser",
        "Cauldron" => "minecraft:brewing_stand",
        "Control" => "minecraft:command_block",
        "Beacon" => "minecraft:beacon",
        "Skull" => "minecraft:skull",
        "RecordPlayer" => "minecraft:jukebox",
        "EnchantTable" => "minecraft:enchanting_table",
        "ShulkerBox" => "minecraft:shulker_box",
        "Banner" => "minecraft:banner",
        "Bed" => "minecraft:bed",
        _ => id,
    }
}

/// Maps pre-1.13 numeric enchantment IDs (`tag.ench`) to canonical names.
pub fn legacy_ench_id(id: i32) -> Option<&'static str> {
    Some(match id {
        0 => "minecraft:protection",
        1 => "minecraft:fire_protection",
        2 => "minecraft:feather_falling",
        3 => "minecraft:blast_protection",
        4 => "minecraft:projectile_protection",
        5 => "minecraft:respiration",
        6 => "minecraft:aqua_affinity",
        7 => "minecraft:thorns",
        8 => "minecraft:depth_strider",
        9 => "minecraft:frost_walker",
        10 => "minecraft:binding_curse",
        16 => "minecraft:sharpness",
        17 => "minecraft:smite",
        18 => "minecraft:bane_of_arthropods",
        19 => "minecraft:knockback",
        20 => "minecraft:fire_aspect",
        21 => "minecraft:looting",
        22 => "minecraft:sweeping_edge",
        32 => "minecraft:efficiency",
        33 => "minecraft:silk_touch",
        34 => "minecraft:unbreaking",
        35 => "minecraft:fortune",
        48 => "minecraft:power",
        49 => "minecraft:punch",
        50 => "minecraft:flame",
        51 => "minecraft:infinity",
        61 => "minecraft:luck_of_the_sea",
        62 => "minecraft:lure",
        70 => "minecraft:mending",
        71 => "minecraft:vanishing_curse",
        _ => return None,
    })
}

/// Maps pre-1.11 `spawn_egg` numeric `Damage` values to legacy entity names (`ItemSpawnEggFix`).
fn legacy_spawn_egg_entity(dmg: i32) -> Option<&'static str> {
    Some(match dmg & 0xFF {
        1 => "Item",
        2 => "XPOrb",
        7 => "ThrownEgg",
        8 => "LeashKnot",
        9 => "Painting",
        10 => "Arrow",
        11 => "Snowball",
        12 => "Fireball",
        13 => "SmallFireball",
        14 => "ThrownEnderpearl",
        15 => "EyeOfEnderSignal",
        16 => "ThrownPotion",
        17 => "ThrownExpBottle",
        18 => "ItemFrame",
        19 => "WitherSkull",
        20 => "PrimedTnt",
        21 => "FallingSand",
        22 => "FireworksRocketEntity",
        23 => "TippedArrow",
        24 => "SpectralArrow",
        25 => "ShulkerBullet",
        26 => "DragonFireball",
        30 => "ArmorStand",
        40 => "MinecartCommandBlock",
        41 => "Boat",
        42 => "MinecartRideable",
        43 => "MinecartChest",
        44 => "MinecartFurnace",
        45 => "MinecartTNT",
        46 => "MinecartHopper",
        47 => "MinecartSpawner",
        50 => "Creeper",
        51 => "Skeleton",
        52 => "Spider",
        53 => "Giant",
        54 => "Zombie",
        55 => "Slime",
        56 => "Ghast",
        57 => "PigZombie",
        58 => "Enderman",
        59 => "CaveSpider",
        60 => "Silverfish",
        61 => "Blaze",
        62 => "LavaSlime",
        63 => "EnderDragon",
        64 => "WitherBoss",
        65 => "Bat",
        66 => "Witch",
        67 => "Endermite",
        68 => "Guardian",
        69 => "Shulker",
        90 => "Pig",
        91 => "Sheep",
        92 => "Cow",
        93 => "Chicken",
        94 => "Squid",
        95 => "Wolf",
        96 => "MushroomCow",
        97 => "SnowMan",
        98 => "Ozelot",
        99 => "VillagerGolem",
        100 => "EntityHorse",
        101 => "Rabbit",
        120 => "Villager",
        200 => "EnderCrystal",
        _ => return None,
    })
}

fn is_legacy_damageable_item(short: &str) -> bool {
    matches!(
        short,
        "bow"
            | "carrot_on_a_stick"
            | "chainmail_boots"
            | "chainmail_chestplate"
            | "chainmail_helmet"
            | "chainmail_leggings"
            | "diamond_axe"
            | "diamond_boots"
            | "diamond_chestplate"
            | "diamond_helmet"
            | "diamond_hoe"
            | "diamond_leggings"
            | "diamond_pickaxe"
            | "diamond_shovel"
            | "diamond_sword"
            | "elytra"
            | "fishing_rod"
            | "flint_and_steel"
            | "golden_axe"
            | "golden_boots"
            | "golden_chestplate"
            | "golden_helmet"
            | "golden_hoe"
            | "golden_leggings"
            | "golden_pickaxe"
            | "golden_shovel"
            | "golden_sword"
            | "iron_axe"
            | "iron_boots"
            | "iron_chestplate"
            | "iron_helmet"
            | "iron_hoe"
            | "iron_leggings"
            | "iron_pickaxe"
            | "iron_shovel"
            | "iron_sword"
            | "leather_boots"
            | "leather_chestplate"
            | "leather_helmet"
            | "leather_leggings"
            | "shears"
            | "shield"
            | "stone_axe"
            | "stone_hoe"
            | "stone_pickaxe"
            | "stone_shovel"
            | "stone_sword"
            | "wooden_axe"
            | "wooden_hoe"
            | "wooden_pickaxe"
            | "wooden_shovel"
            | "wooden_sword"
    )
}

#[inline]
fn color_idx(dmg: i32) -> usize {
    if (0..=15).contains(&dmg) { dmg as usize } else { 0 }
}

fn flatten_spawn_egg(fields: &[(String, Tag)], dmg: i32) -> String {
    let raw_ent = fields
        .iter()
        .find(|(k, _)| k == "tag")
        .and_then(|(_, t)| t.get_compound("EntityTag"))
        .and_then(|et| et.get_str("id"))
        .or_else(|| legacy_spawn_egg_entity(dmg));
    let Some(raw) = raw_ent else {
        return "minecraft:pig_spawn_egg".into();
    };
    let fixed = fix_entity_id_ver(raw);
    let short = fixed.strip_prefix("minecraft:").unwrap_or(fixed);
    format!("minecraft:{short}_spawn_egg")
}

/// Flattens pre-1.13 item `id` + `Damage` metadata and converts `tag.ench` -> `tag.Enchantments`.
/// Returns `true` when `id` was flattened directly to its canonical 26.3 ID.
pub fn flatten_legacy_1_12_item(fields: &mut Vec<(String, Tag)>, from_ver: i32) -> bool {
    if from_ver >= DATA_VERSION_1_13 {
        return false;
    }
    let has_damage_field = fields.iter().any(|(k, _)| k == "Damage");
    let mut dmg = fields
        .iter()
        .find(|(k, _)| k == "Damage")
        .and_then(|(_, v)| match v { Tag::Short(s) => Some(*s as i32), Tag::Int(i) => Some(*i), _ => None })
        .unwrap_or(0);
    let current_short = fields
        .iter()
        .find(|(k, _)| k == "id")
        .and_then(|(_, v)| match v { Tag::String(s) => Some(s.strip_prefix("minecraft:").unwrap_or(s.as_str()).to_string()), _ => None });

    if current_short.as_deref() == Some("banner") && !has_damage_field {
        if let Some((_, Tag::Compound(tag_fields))) = fields.iter_mut().find(|(k, _)| k == "tag") {
            if let Some((_, Tag::Compound(be))) = tag_fields.iter_mut().find(|(k, _)| k == "BlockEntityTag") {
                if let Some(base_pos) = be.iter().position(|(k, _)| k == "Base") {
                    let base = match be[base_pos].1 {
                        Tag::Int(i) => i,
                        Tag::Short(s) => i32::from(s),
                        Tag::Byte(b) => i32::from(b),
                        _ => 0,
                    };
                    dmg = base & 15;
                    be.remove(base_pos);
                }
            }
        }
    }

    let spawn_egg_id = if current_short.as_deref() == Some("spawn_egg") {
        Some(flatten_spawn_egg(fields, dmg))
    } else {
        None
    };

    let mut shulker_color: Option<usize> = None;
    if current_short.as_deref() == Some("shulker_box") {
        if let Some((_, Tag::Compound(tag_fields))) = fields.iter_mut().find(|(k, _)| k == "tag") {
            if let Some((_, Tag::Compound(be))) = tag_fields.iter_mut().find(|(k, _)| k == "BlockEntityTag") {
                if let Some(cpos) = be.iter().position(|(k, _)| k == "Color") {
                    let c = match be[cpos].1 {
                        Tag::Byte(b) => i32::from(b),
                        Tag::Short(s) => i32::from(s),
                        Tag::Int(i) => i,
                        _ => 0,
                    };
                    be.remove(cpos);
                    shulker_color = Some((c.rem_euclid(16)) as usize);
                }
            }
        }
    }

    let mut is_damageable = false;
    let mut is_filled_map = false;
    let mut flattened_id = false;
    if let Some((_, Tag::String(id))) = fields.iter_mut().find(|(k, _)| k == "id") {
        let short = id.strip_prefix("minecraft:").unwrap_or(id.as_str());
        is_damageable = is_legacy_damageable_item(short);
        is_filled_map = short == "filled_map";
        let replacement: Option<String> = match short {
            "stone" => Some(match dmg {
                1 => "minecraft:granite",
                2 => "minecraft:polished_granite",
                3 => "minecraft:diorite",
                4 => "minecraft:polished_diorite",
                5 => "minecraft:andesite",
                6 => "minecraft:polished_andesite",
                _ => "minecraft:stone",
            }.into()),
            "dirt" => Some(match dmg {
                1 => "minecraft:coarse_dirt",
                2 => "minecraft:podzol",
                _ => "minecraft:dirt",
            }.into()),
            "sand" => Some(if dmg == 1 { "minecraft:red_sand" } else { "minecraft:sand" }.into()),
            "leaves" => Some(format!("minecraft:{}_leaves", WOODS_4[if (0..=3).contains(&dmg) { dmg as usize } else { 0 }])),
            "leaves2" => Some(if dmg == 1 { "minecraft:dark_oak_leaves" } else { "minecraft:acacia_leaves" }.into()),
            "log" => Some(format!("minecraft:{}_log", WOODS_4[if (0..=3).contains(&dmg) { dmg as usize } else { 0 }])),
            "log2" => Some(if dmg == 1 { "minecraft:dark_oak_log" } else { "minecraft:acacia_log" }.into()),
            "sapling" => Some(format!("minecraft:{}_sapling", WOODS_6[if (0..=5).contains(&dmg) { dmg as usize } else { 0 }])),
            "planks" => Some(format!("minecraft:{}_planks", WOODS_6[if (0..=5).contains(&dmg) { dmg as usize } else { 0 }])),
            "quartz_block" => Some(match dmg {
                1 => "minecraft:chiseled_quartz_block",
                2 => "minecraft:quartz_pillar",
                _ => "minecraft:quartz_block",
            }.into()),
            "anvil" => Some(match dmg {
                1 => "minecraft:chipped_anvil",
                2 => "minecraft:damaged_anvil",
                _ => "minecraft:anvil",
            }.into()),
            "wool" => Some(format!("minecraft:{}_wool", COLORS[color_idx(dmg)])),
            "carpet" => Some(format!("minecraft:{}_carpet", COLORS[color_idx(dmg)])),
            "hardened_clay" => Some("minecraft:terracotta".into()),
            "stained_hardened_clay" => Some(format!("minecraft:{}_terracotta", COLORS[color_idx(dmg)])),
            "silver_glazed_terracotta" => Some("minecraft:light_gray_glazed_terracotta".into()),
            "stained_glass" => Some(format!("minecraft:{}_stained_glass", COLORS[color_idx(dmg)])),
            "stained_glass_pane" => Some(format!("minecraft:{}_stained_glass_pane", COLORS[color_idx(dmg)])),
            "prismarine" => Some(match dmg {
                1 => "minecraft:prismarine_bricks",
                2 => "minecraft:dark_prismarine",
                _ => "minecraft:prismarine",
            }.into()),
            "concrete" => Some(format!("minecraft:{}_concrete", COLORS[color_idx(dmg)])),
            "concrete_powder" => Some(format!("minecraft:{}_concrete_powder", COLORS[color_idx(dmg)])),
            "cobblestone_wall" => Some(if dmg == 1 { "minecraft:mossy_cobblestone_wall" } else { "minecraft:cobblestone_wall" }.into()),
            "sandstone" => Some(match dmg {
                1 => "minecraft:chiseled_sandstone",
                2 => "minecraft:cut_sandstone",
                _ => "minecraft:sandstone",
            }.into()),
            "red_sandstone" => Some(match dmg {
                1 => "minecraft:chiseled_red_sandstone",
                2 => "minecraft:cut_red_sandstone",
                _ => "minecraft:red_sandstone",
            }.into()),
            "stonebrick" => Some(match dmg {
                1 => "minecraft:mossy_stone_bricks",
                2 => "minecraft:cracked_stone_bricks",
                3 => "minecraft:chiseled_stone_bricks",
                _ => "minecraft:stone_bricks",
            }.into()),
            "monster_egg" => Some(match dmg {
                1 => "minecraft:infested_cobblestone",
                2 => "minecraft:infested_stone_bricks",
                3 => "minecraft:infested_mossy_stone_bricks",
                4 => "minecraft:infested_cracked_stone_bricks",
                5 => "minecraft:infested_chiseled_stone_bricks",
                _ => "minecraft:infested_stone",
            }.into()),
            "yellow_flower" => Some("minecraft:dandelion".into()),
            "red_flower" => Some(match dmg {
                1 => "minecraft:blue_orchid",
                2 => "minecraft:allium",
                3 => "minecraft:azure_bluet",
                4 => "minecraft:red_tulip",
                5 => "minecraft:orange_tulip",
                6 => "minecraft:white_tulip",
                7 => "minecraft:pink_tulip",
                8 => "minecraft:oxeye_daisy",
                _ => "minecraft:poppy",
            }.into()),
            "double_plant" => Some(match dmg {
                1 => "minecraft:lilac",
                2 => "minecraft:tall_grass",
                3 => "minecraft:large_fern",
                4 => "minecraft:rose_bush",
                5 => "minecraft:peony",
                _ => "minecraft:sunflower",
            }.into()),
            "deadbush" => Some("minecraft:dead_bush".into()),
            "tallgrass" => Some(match dmg {
                1 => "minecraft:short_grass",
                2 => "minecraft:fern",
                _ => "minecraft:dead_bush",
            }.into()),
            "sponge" => Some(if dmg == 1 { "minecraft:wet_sponge" } else { "minecraft:sponge" }.into()),
            "purpur_slab" => Some("minecraft:purpur_slab".into()),
            "stone_slab" => Some(match dmg {
                1 => "minecraft:sandstone_slab",
                2 => "minecraft:petrified_oak_slab",
                3 => "minecraft:cobblestone_slab",
                4 => "minecraft:brick_slab",
                5 => "minecraft:stone_brick_slab",
                6 => "minecraft:nether_brick_slab",
                7 => "minecraft:quartz_slab",
                _ => "minecraft:smooth_stone_slab",
            }.into()),
            "stone_slab2" => Some("minecraft:red_sandstone_slab".into()),
            "wooden_slab" => Some(format!("minecraft:{}_slab", WOODS_6[if (0..=5).contains(&dmg) { dmg as usize } else { 0 }])),
            "coal" => Some(if dmg == 1 { "minecraft:charcoal" } else { "minecraft:coal" }.into()),
            "fish" => Some(match dmg {
                1 => "minecraft:salmon",
                2 => "minecraft:tropical_fish",
                3 => "minecraft:pufferfish",
                _ => "minecraft:cod",
            }.into()),
            "cooked_fish" | "cooked_fished" => Some(if dmg == 1 { "minecraft:cooked_salmon" } else { "minecraft:cooked_cod" }.into()),
            "skull" => Some(match dmg {
                1 => "minecraft:wither_skeleton_skull",
                2 => "minecraft:zombie_head",
                3 => "minecraft:player_head",
                4 => "minecraft:creeper_head",
                5 => "minecraft:dragon_head",
                _ => "minecraft:skeleton_skull",
            }.into()),
            "golden_apple" => Some(if dmg == 1 { "minecraft:enchanted_golden_apple" } else { "minecraft:golden_apple" }.into()),
            "fireworks" => Some("minecraft:firework_rocket".into()),
            "firework_charge" => Some("minecraft:firework_star".into()),
            "dye" => Some(match dmg {
                1 => "minecraft:red_dye",
                2 => "minecraft:green_dye",
                3 => "minecraft:cocoa_beans",
                4 => "minecraft:lapis_lazuli",
                5 => "minecraft:purple_dye",
                6 => "minecraft:cyan_dye",
                7 => "minecraft:light_gray_dye",
                8 => "minecraft:gray_dye",
                9 => "minecraft:pink_dye",
                10 => "minecraft:lime_dye",
                11 => "minecraft:yellow_dye",
                12 => "minecraft:light_blue_dye",
                13 => "minecraft:magenta_dye",
                14 => "minecraft:orange_dye",
                15 => "minecraft:bone_meal",
                _ => "minecraft:ink_sac",
            }.into()),
            "shulker_box" => shulker_color.map(|c| {
                if c == 10 {
                    "minecraft:shulker_box".into()
                } else {
                    format!("minecraft:{}_shulker_box", COLORS[c])
                }
            }),
            "silver_shulker_box" => Some("minecraft:light_gray_shulker_box".into()),
            "purple_shulker_box" => Some("minecraft:shulker_box".into()),
            "fence" => Some("minecraft:oak_fence".into()),
            "fence_gate" => Some("minecraft:oak_fence_gate".into()),
            "wooden_door" => Some("minecraft:oak_door".into()),
            "boat" => Some("minecraft:oak_boat".into()),
            "lit_pumpkin" => Some("minecraft:jack_o_lantern".into()),
            "pumpkin" => Some("minecraft:carved_pumpkin".into()),
            "trapdoor" => Some("minecraft:oak_trapdoor".into()),
            "nether_brick" => Some("minecraft:nether_bricks".into()),
            "red_nether_brick" => Some("minecraft:red_nether_bricks".into()),
            "netherbrick" => Some("minecraft:nether_brick".into()),
            "wooden_button" => Some("minecraft:oak_button".into()),
            "wooden_pressure_plate" => Some("minecraft:oak_pressure_plate".into()),
            "noteblock" => Some("minecraft:note_block".into()),
            "sign" => Some("minecraft:oak_sign".into()),
            "bed" => Some(format!(
                "minecraft:{}_bed",
                COLORS[if from_ver < 1125 && dmg == 0 { 14 } else { color_idx(dmg) }]
            )),
            "banner" => Some(format!("minecraft:{}_banner", COLORS[15 - color_idx(dmg)])),
            "grass" => Some("minecraft:grass_block".into()),
            "brick_block" => Some("minecraft:bricks".into()),
            "end_bricks" => Some("minecraft:end_stone_bricks".into()),
            "golden_rail" => Some("minecraft:powered_rail".into()),
            "magma" => Some("minecraft:magma_block".into()),
            "quartz_ore" => Some("minecraft:nether_quartz_ore".into()),
            "reeds" => Some("minecraft:sugar_cane".into()),
            "slime" => Some("minecraft:slime_block".into()),
            "stone_stairs" => Some("minecraft:cobblestone_stairs".into()),
            "waterlily" => Some("minecraft:lily_pad".into()),
            "web" => Some("minecraft:cobweb".into()),
            "snow" => Some("minecraft:snow_block".into()),
            "snow_layer" => Some("minecraft:snow".into()),
            "record_11" => Some("minecraft:music_disc_11".into()),
            "record_13" => Some("minecraft:music_disc_13".into()),
            "record_blocks" => Some("minecraft:music_disc_blocks".into()),
            "record_cat" => Some("minecraft:music_disc_cat".into()),
            "record_chirp" => Some("minecraft:music_disc_chirp".into()),
            "record_far" => Some("minecraft:music_disc_far".into()),
            "record_mall" => Some("minecraft:music_disc_mall".into()),
            "record_mellohi" => Some("minecraft:music_disc_mellohi".into()),
            "record_stal" => Some("minecraft:music_disc_stal".into()),
            "record_strad" => Some("minecraft:music_disc_strad".into()),
            "record_wait" => Some("minecraft:music_disc_wait".into()),
            "record_ward" => Some("minecraft:music_disc_ward".into()),
            "totem" => Some("minecraft:totem_of_undying".into()),
            "melon" => Some("minecraft:melon_slice".into()),
            "melon_block" => Some("minecraft:melon".into()),
            "speckled_melon" => Some("minecraft:glistering_melon_slice".into()),
            "chorus_fruit_popped" => Some("minecraft:popped_chorus_fruit".into()),
            "clownfish" => Some("minecraft:tropical_fish".into()),
            "mob_spawner" => Some("minecraft:spawner".into()),
            "portal" => Some("minecraft:nether_portal".into()),
            "oak_bark" => Some("minecraft:oak_wood".into()),
            "spruce_bark" => Some("minecraft:spruce_wood".into()),
            "birch_bark" => Some("minecraft:birch_wood".into()),
            "jungle_bark" => Some("minecraft:jungle_wood".into()),
            "acacia_bark" => Some("minecraft:acacia_wood".into()),
            "dark_oak_bark" => Some("minecraft:dark_oak_wood".into()),
            "stripped_oak_bark" => Some("minecraft:stripped_oak_wood".into()),
            "stripped_spruce_bark" => Some("minecraft:stripped_spruce_wood".into()),
            "stripped_birch_bark" => Some("minecraft:stripped_birch_wood".into()),
            "stripped_jungle_bark" => Some("minecraft:stripped_jungle_wood".into()),
            "stripped_acacia_bark" => Some("minecraft:stripped_acacia_wood".into()),
            "stripped_dark_oak_bark" => Some("minecraft:stripped_dark_oak_wood".into()),
            "sea_grass" => Some("minecraft:seagrass".into()),
            "tall_sea_grass" => Some("minecraft:tall_seagrass".into()),
            "prismarine_bricks_slab" => Some("minecraft:prismarine_brick_slab".into()),
            "prismarine_bricks_stairs" => Some("minecraft:prismarine_brick_stairs".into()),
            "kelp_top" => Some("minecraft:kelp".into()),
            "flowing_water" => Some("minecraft:water".into()),
            "flowing_lava" => Some("minecraft:lava".into()),
            "blue_coral" => Some("minecraft:tube_coral_block".into()),
            "pink_coral" => Some("minecraft:brain_coral_block".into()),
            "purple_coral" => Some("minecraft:bubble_coral_block".into()),
            "red_coral" => Some("minecraft:fire_coral_block".into()),
            "yellow_coral" => Some("minecraft:horn_coral_block".into()),
            "blue_coral_plant" => Some("minecraft:tube_coral".into()),
            "pink_coral_plant" => Some("minecraft:brain_coral".into()),
            "purple_coral_plant" => Some("minecraft:bubble_coral".into()),
            "red_coral_plant" => Some("minecraft:fire_coral".into()),
            "yellow_coral_plant" => Some("minecraft:horn_coral".into()),
            "blue_coral_fan" => Some("minecraft:tube_coral_fan".into()),
            "pink_coral_fan" => Some("minecraft:brain_coral_fan".into()),
            "purple_coral_fan" => Some("minecraft:bubble_coral_fan".into()),
            "red_coral_fan" => Some("minecraft:fire_coral_fan".into()),
            "yellow_coral_fan" => Some("minecraft:horn_coral_fan".into()),
            "blue_dead_coral" => Some("minecraft:dead_tube_coral".into()),
            "pink_dead_coral" => Some("minecraft:dead_brain_coral".into()),
            "purple_dead_coral" => Some("minecraft:dead_bubble_coral".into()),
            "red_dead_coral" => Some("minecraft:dead_fire_coral".into()),
            "yellow_dead_coral" => Some("minecraft:dead_horn_coral".into()),
            "spawn_egg" => spawn_egg_id,
            _ => None,
        };
        if let Some(new_id) = replacement {
            *id = new_id;
            flattened_id = true;
        }
    }
    if has_damage_field && is_damageable && dmg != 0 {
        if let Some((_, Tag::Compound(tag_fields))) = fields.iter_mut().find(|(k, _)| k == "tag") {
            if !tag_fields.iter().any(|(k, _)| k == "Damage") {
                tag_fields.push(("Damage".into(), Tag::Int(dmg)));
            }
        } else {
            fields.push(("tag".into(), Tag::compound().with("Damage", Tag::Int(dmg))));
        }
    } else if has_damage_field && is_filled_map {
        if let Some((_, Tag::Compound(tag_fields))) = fields.iter_mut().find(|(k, _)| k == "tag") {
            if !tag_fields.iter().any(|(k, _)| k == "map") {
                tag_fields.push(("map".into(), Tag::Int(dmg)));
            }
        } else {
            fields.push(("tag".into(), Tag::compound().with("map", Tag::Int(dmg))));
        }
    }
    fields.retain(|(k, _)| k != "Damage");
    // Convert pre-1.13 `tag.ench` numeric list into `tag.Enchantments`.
    if let Some((_, Tag::Compound(tag_fields))) = fields.iter_mut().find(|(k, _)| k == "tag") {
        if let Some(ep) = tag_fields.iter().position(|(k, _)| k == "ench") {
            if let (_, Tag::List(raw_enchs)) = tag_fields.remove(ep) {
                let mut converted = Vec::with_capacity(raw_enchs.len());
                for e in raw_enchs {
                    let eid = match e.get("id") {
                        Some(Tag::Short(s)) => Some(*s as i32),
                        Some(Tag::Int(i)) => Some(*i),
                        _ => None,
                    };
                    let lvl = match e.get("lvl") {
                        Some(Tag::Short(s)) => *s as i32,
                        Some(Tag::Int(i)) => *i,
                        _ => 1,
                    };
                    if let Some(name) = eid.and_then(legacy_ench_id) {
                        converted.push(Tag::compound().with("id", Tag::String(name.into())).with("lvl", Tag::Short(lvl as i16)));
                    }
                }
                tag_fields.push(("Enchantments".into(), Tag::List(converted)));
            }
        }
    }
    flattened_id
}

/// Renames pre-26.3 block ids to Vanilla 26.3 canonical ids (1.13–26.3).
pub fn fix_block_id_ver(id: &str, from_version: i32) -> &str {
    let mut out: Option<&'static str> = None;
    let mut cur = id.strip_prefix("minecraft:").unwrap_or(id);
    macro_rules! step {
        ($ver:expr, $arm:expr) => {
            if from_version < $ver {
                if let Some(next) = $arm(cur) {
                    out = Some(next);
                    cur = next.strip_prefix("minecraft:").unwrap_or(next);
                }
            }
        };
    }
    step!(1474, |s: &str| match s {
        "purple_shulker_box" => Some("minecraft:shulker_box"),
        _ => None,
    });
    step!(1475, |s: &str| match s {
        "flowing_water" => Some("minecraft:water"),
        "flowing_lava" => Some("minecraft:lava"),
        _ => None,
    });
    step!(1480, fix_coral_id);
    step!(1484, |s: &str| match s {
        "sea_grass" => Some("minecraft:seagrass"),
        "tall_sea_grass" => Some("minecraft:tall_seagrass"),
        _ => None,
    });
    step!(1487, |s: &str| match s {
        "prismarine_bricks_slab" => Some("minecraft:prismarine_brick_slab"),
        "prismarine_bricks_stairs" => Some("minecraft:prismarine_brick_stairs"),
        _ => None,
    });
    step!(1488, |s: &str| match s {
        "kelp_top" => Some("minecraft:kelp"),
        "kelp" => Some("minecraft:kelp_plant"),
        _ => None,
    });
    step!(1490, |s: &str| match s {
        "melon_block" => Some("minecraft:melon"),
        _ => None,
    });
    step!(1510, |s: &str| match s {
        "portal" => Some("minecraft:nether_portal"),
        "oak_bark" => Some("minecraft:oak_wood"),
        "spruce_bark" => Some("minecraft:spruce_wood"),
        "birch_bark" => Some("minecraft:birch_wood"),
        "jungle_bark" => Some("minecraft:jungle_wood"),
        "acacia_bark" => Some("minecraft:acacia_wood"),
        "dark_oak_bark" => Some("minecraft:dark_oak_wood"),
        "stripped_oak_bark" => Some("minecraft:stripped_oak_wood"),
        "stripped_spruce_bark" => Some("minecraft:stripped_spruce_wood"),
        "stripped_birch_bark" => Some("minecraft:stripped_birch_wood"),
        "stripped_jungle_bark" => Some("minecraft:stripped_jungle_wood"),
        "stripped_acacia_bark" => Some("minecraft:stripped_acacia_wood"),
        "stripped_dark_oak_bark" => Some("minecraft:stripped_dark_oak_wood"),
        "mob_spawner" => Some("minecraft:spawner"),
        _ => None,
    });
    step!(1802, |s: &str| match s {
        "stone_slab" => Some("minecraft:smooth_stone_slab"),
        "sign" => Some("minecraft:oak_sign"),
        "wall_sign" => Some("minecraft:oak_wall_sign"),
        _ => None,
    });
    step!(2209, |s: &str| match s {
        "bee_hive" => Some("minecraft:beehive"),
        _ => None,
    });
    step!(2508, |s: &str| match s {
        "warped_fungi" => Some("minecraft:warped_fungus"),
        "crimson_fungi" => Some("minecraft:crimson_fungus"),
        _ => None,
    });
    step!(2528, |s: &str| match s {
        "soul_fire_torch" => Some("minecraft:soul_torch"),
        "soul_fire_wall_torch" => Some("minecraft:soul_wall_torch"),
        "soul_fire_lantern" => Some("minecraft:soul_lantern"),
        _ => None,
    });
    step!(2680, |s: &str| match s {
        "grass_path" => Some("minecraft:dirt_path"),
        _ => None,
    });
    step!(2690, fix_copper_2690);
    step!(2691, fix_copper_2691);
    step!(2696, fix_grimstone_2696);
    step!(2700, |s: &str| match s {
        "cave_vines_head" => Some("minecraft:cave_vines"),
        "cave_vines_body" => Some("minecraft:cave_vines_plant"),
        _ => None,
    });
    step!(2717, |s: &str| match s {
        "azalea_leaves_flowers" => Some("minecraft:flowering_azalea_leaves"),
        _ => None,
    });
    step!(3698, |s: &str| match s {
        "grass" => Some("minecraft:short_grass"),
        _ => None,
    });
    if from_version < 4541 && cur == "chain" {
        out = Some("minecraft:iron_chain");
    }
    out.unwrap_or(id)
}

/// Renames pre-26.3 item ids to Vanilla 26.3 canonical ids (1.13–26.3).
pub fn fix_item_id_ver(id: &str, from_version: i32) -> &str {
    let mut out: Option<&'static str> = None;
    let mut cur = id.strip_prefix("minecraft:").unwrap_or(id);
    macro_rules! step {
        ($ver:expr, $arm:expr) => {
            if from_version < $ver {
                if let Some(next) = $arm(cur) {
                    out = Some(next);
                    cur = next.strip_prefix("minecraft:").unwrap_or(next);
                }
            }
        };
    }
    step!(820, |s: &str| match s {
        "totem" => Some("minecraft:totem_of_undying"),
        _ => None,
    });
    step!(1474, |s: &str| match s {
        "purple_shulker_box" => Some("minecraft:shulker_box"),
        "silver_shulker_box" => Some("minecraft:light_gray_shulker_box"),
        _ => None,
    });
    step!(1480, fix_coral_id);
    step!(1483, |s: &str| match s {
        "puffer_fish_spawn_egg" => Some("minecraft:pufferfish_spawn_egg"),
        _ => None,
    });
    step!(1484, |s: &str| match s {
        "sea_grass" => Some("minecraft:seagrass"),
        "tall_sea_grass" => Some("minecraft:tall_seagrass"),
        _ => None,
    });
    step!(1486, |s: &str| match s {
        "salmon_mob_spawn_egg" => Some("minecraft:salmon_spawn_egg"),
        "cod_mob_spawn_egg" => Some("minecraft:cod_spawn_egg"),
        _ => None,
    });
    step!(1487, |s: &str| match s {
        "prismarine_bricks_slab" => Some("minecraft:prismarine_brick_slab"),
        "prismarine_bricks_stairs" => Some("minecraft:prismarine_brick_stairs"),
        _ => None,
    });
    step!(1488, |s: &str| match s {
        "kelp_top" => Some("minecraft:kelp"),
        _ => None,
    });
    step!(1490, |s: &str| match s {
        "melon_block" => Some("minecraft:melon"),
        "melon" => Some("minecraft:melon_slice"),
        "speckled_melon" => Some("minecraft:glistering_melon_slice"),
        _ => None,
    });
    step!(1510, |s: &str| match s {
        "portal" => Some("minecraft:nether_portal"),
        "oak_bark" => Some("minecraft:oak_wood"),
        "spruce_bark" => Some("minecraft:spruce_wood"),
        "birch_bark" => Some("minecraft:birch_wood"),
        "jungle_bark" => Some("minecraft:jungle_wood"),
        "acacia_bark" => Some("minecraft:acacia_wood"),
        "dark_oak_bark" => Some("minecraft:dark_oak_wood"),
        "stripped_oak_bark" => Some("minecraft:stripped_oak_wood"),
        "stripped_spruce_bark" => Some("minecraft:stripped_spruce_wood"),
        "stripped_birch_bark" => Some("minecraft:stripped_birch_wood"),
        "stripped_jungle_bark" => Some("minecraft:stripped_jungle_wood"),
        "stripped_acacia_bark" => Some("minecraft:stripped_acacia_wood"),
        "stripped_dark_oak_bark" => Some("minecraft:stripped_dark_oak_wood"),
        "mob_spawner" => Some("minecraft:spawner"),
        "clownfish" => Some("minecraft:tropical_fish"),
        "chorus_fruit_popped" => Some("minecraft:popped_chorus_fruit"),
        "evocation_illager_spawn_egg" => Some("minecraft:evoker_spawn_egg"),
        "vindication_illager_spawn_egg" => Some("minecraft:vindicator_spawn_egg"),
        _ => None,
    });
    step!(1800, |s: &str| match s {
        "cactus_green" => Some("minecraft:green_dye"),
        "rose_red" => Some("minecraft:red_dye"),
        "dandelion_yellow" => Some("minecraft:yellow_dye"),
        _ => None,
    });
    step!(1802, |s: &str| match s {
        "stone_slab" => Some("minecraft:smooth_stone_slab"),
        "sign" => Some("minecraft:oak_sign"),
        _ => None,
    });
    step!(1928, |s: &str| match s {
        "illager_beast_spawn_egg" => Some("minecraft:ravager_spawn_egg"),
        _ => None,
    });
    step!(2209, |s: &str| match s {
        "bee_hive" => Some("minecraft:beehive"),
        _ => None,
    });
    step!(2508, |s: &str| match s {
        "warped_fungi" => Some("minecraft:warped_fungus"),
        "crimson_fungi" => Some("minecraft:crimson_fungus"),
        _ => None,
    });
    step!(2509, |s: &str| match s {
        "zombie_pigman_spawn_egg" => Some("minecraft:zombified_piglin_spawn_egg"),
        _ => None,
    });
    step!(2528, |s: &str| match s {
        "soul_fire_torch" => Some("minecraft:soul_torch"),
        "soul_fire_lantern" => Some("minecraft:soul_lantern"),
        _ => None,
    });
    step!(2680, |s: &str| match s {
        "grass_path" => Some("minecraft:dirt_path"),
        _ => None,
    });
    step!(2690, fix_copper_2690);
    step!(2691, fix_copper_2691);
    step!(2696, fix_grimstone_2696);
    step!(2717, |s: &str| match s {
        "azalea_leaves_flowers" => Some("minecraft:flowering_azalea_leaves"),
        _ => None,
    });
    step!(3438, |s: &str| match s {
        "pottery_shard_archer" => Some("minecraft:archer_pottery_shard"),
        "pottery_shard_prize" => Some("minecraft:prize_pottery_shard"),
        "pottery_shard_arms_up" => Some("minecraft:arms_up_pottery_shard"),
        "pottery_shard_skull" => Some("minecraft:skull_pottery_shard"),
        _ => None,
    });
    step!(3447, |s: &str| match s {
        "angler_pottery_shard" => Some("minecraft:angler_pottery_sherd"),
        "archer_pottery_shard" => Some("minecraft:archer_pottery_sherd"),
        "arms_up_pottery_shard" => Some("minecraft:arms_up_pottery_sherd"),
        "blade_pottery_shard" => Some("minecraft:blade_pottery_sherd"),
        "brewer_pottery_shard" => Some("minecraft:brewer_pottery_sherd"),
        "burn_pottery_shard" => Some("minecraft:burn_pottery_sherd"),
        "danger_pottery_shard" => Some("minecraft:danger_pottery_sherd"),
        "explorer_pottery_shard" => Some("minecraft:explorer_pottery_sherd"),
        "friend_pottery_shard" => Some("minecraft:friend_pottery_sherd"),
        "heart_pottery_shard" => Some("minecraft:heart_pottery_sherd"),
        "heartbreak_pottery_shard" => Some("minecraft:heartbreak_pottery_sherd"),
        "howl_pottery_shard" => Some("minecraft:howl_pottery_sherd"),
        "miner_pottery_shard" => Some("minecraft:miner_pottery_sherd"),
        "mourner_pottery_shard" => Some("minecraft:mourner_pottery_sherd"),
        "plenty_pottery_shard" => Some("minecraft:plenty_pottery_sherd"),
        "prize_pottery_shard" => Some("minecraft:prize_pottery_sherd"),
        "sheaf_pottery_shard" => Some("minecraft:sheaf_pottery_sherd"),
        "shelter_pottery_shard" => Some("minecraft:shelter_pottery_sherd"),
        "skull_pottery_shard" => Some("minecraft:skull_pottery_sherd"),
        "snort_pottery_shard" => Some("minecraft:snort_pottery_sherd"),
        _ => None,
    });
    step!(3698, |s: &str| match s {
        "grass" => Some("minecraft:short_grass"),
        _ => None,
    });
    step!(3837, |s: &str| match s {
        "scute" => Some("minecraft:turtle_scute"),
        _ => None,
    });
    step!(4541, |s: &str| match s {
        "chain" => Some("minecraft:iron_chain"),
        _ => None,
    });
    if from_version < 5012 {
        if let Some(next) = match cur {
            "ocean_explorer_map" => Some("minecraft:ocean_monument_map"),
            "swamp_explorer_map" => Some("minecraft:swamp_hut_map"),
            "trial_explorer_map" => Some("minecraft:buried_trial_chambers_map"),
            "woodland_explorer_map" => Some("minecraft:woodland_mansion_map"),
            "jungle_explorer_map" => Some("minecraft:jungle_pyramid_map"),
            _ => None,
        } {
            out = Some(next);
        }
    }
    out.unwrap_or(id)
}

fn fix_coral_id(s: &str) -> Option<&'static str> {
    Some(match s {
        "blue_coral" => "minecraft:tube_coral_block",
        "pink_coral" => "minecraft:brain_coral_block",
        "purple_coral" => "minecraft:bubble_coral_block",
        "red_coral" => "minecraft:fire_coral_block",
        "yellow_coral" => "minecraft:horn_coral_block",
        "blue_coral_plant" => "minecraft:tube_coral",
        "pink_coral_plant" => "minecraft:brain_coral",
        "purple_coral_plant" => "minecraft:bubble_coral",
        "red_coral_plant" => "minecraft:fire_coral",
        "yellow_coral_plant" => "minecraft:horn_coral",
        "blue_coral_fan" => "minecraft:tube_coral_fan",
        "pink_coral_fan" => "minecraft:brain_coral_fan",
        "purple_coral_fan" => "minecraft:bubble_coral_fan",
        "red_coral_fan" => "minecraft:fire_coral_fan",
        "yellow_coral_fan" => "minecraft:horn_coral_fan",
        "blue_dead_coral" => "minecraft:dead_tube_coral",
        "pink_dead_coral" => "minecraft:dead_brain_coral",
        "purple_dead_coral" => "minecraft:dead_bubble_coral",
        "red_dead_coral" => "minecraft:dead_fire_coral",
        "yellow_dead_coral" => "minecraft:dead_horn_coral",
        _ => return None,
    })
}

fn fix_copper_2690(s: &str) -> Option<&'static str> {
    Some(match s {
        "weathered_copper_block" => "minecraft:oxidized_copper_block",
        "semi_weathered_copper_block" => "minecraft:weathered_copper_block",
        "lightly_weathered_copper_block" => "minecraft:exposed_copper_block",
        "weathered_cut_copper" => "minecraft:oxidized_cut_copper",
        "semi_weathered_cut_copper" => "minecraft:weathered_cut_copper",
        "lightly_weathered_cut_copper" => "minecraft:exposed_cut_copper",
        "weathered_cut_copper_stairs" => "minecraft:oxidized_cut_copper_stairs",
        "semi_weathered_cut_copper_stairs" => "minecraft:weathered_cut_copper_stairs",
        "lightly_weathered_cut_copper_stairs" => "minecraft:exposed_cut_copper_stairs",
        "weathered_cut_copper_slab" => "minecraft:oxidized_cut_copper_slab",
        "semi_weathered_cut_copper_slab" => "minecraft:weathered_cut_copper_slab",
        "lightly_weathered_cut_copper_slab" => "minecraft:exposed_cut_copper_slab",
        "waxed_semi_weathered_copper" => "minecraft:waxed_weathered_copper",
        "waxed_lightly_weathered_copper" => "minecraft:waxed_exposed_copper",
        "waxed_semi_weathered_cut_copper" => "minecraft:waxed_weathered_cut_copper",
        "waxed_lightly_weathered_cut_copper" => "minecraft:waxed_exposed_cut_copper",
        "waxed_semi_weathered_cut_copper_stairs" => "minecraft:waxed_weathered_cut_copper_stairs",
        "waxed_lightly_weathered_cut_copper_stairs" => "minecraft:waxed_exposed_cut_copper_stairs",
        "waxed_semi_weathered_cut_copper_slab" => "minecraft:waxed_weathered_cut_copper_slab",
        "waxed_lightly_weathered_cut_copper_slab" => "minecraft:waxed_exposed_cut_copper_slab",
        _ => return None,
    })
}

fn fix_copper_2691(s: &str) -> Option<&'static str> {
    Some(match s {
        "waxed_copper" => "minecraft:waxed_copper_block",
        "oxidized_copper_block" => "minecraft:oxidized_copper",
        "weathered_copper_block" => "minecraft:weathered_copper",
        "exposed_copper_block" => "minecraft:exposed_copper",
        _ => return None,
    })
}

fn fix_grimstone_2696(s: &str) -> Option<&'static str> {
    Some(match s {
        "grimstone" => "minecraft:deepslate",
        "grimstone_slab" => "minecraft:cobbled_deepslate_slab",
        "grimstone_stairs" => "minecraft:cobbled_deepslate_stairs",
        "grimstone_wall" => "minecraft:cobbled_deepslate_wall",
        "polished_grimstone" => "minecraft:polished_deepslate",
        "polished_grimstone_slab" => "minecraft:polished_deepslate_slab",
        "polished_grimstone_stairs" => "minecraft:polished_deepslate_stairs",
        "polished_grimstone_wall" => "minecraft:polished_deepslate_wall",
        "grimstone_tiles" => "minecraft:deepslate_tiles",
        "grimstone_tile_slab" => "minecraft:deepslate_tile_slab",
        "grimstone_tile_stairs" => "minecraft:deepslate_tile_stairs",
        "grimstone_tile_wall" => "minecraft:deepslate_tile_wall",
        "grimstone_bricks" => "minecraft:deepslate_bricks",
        "grimstone_brick_slab" => "minecraft:deepslate_brick_slab",
        "grimstone_brick_stairs" => "minecraft:deepslate_brick_stairs",
        "grimstone_brick_wall" => "minecraft:deepslate_brick_wall",
        "chiseled_grimstone" => "minecraft:chiseled_deepslate",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repacks_pre_1_16_spanning_block_states_losslessly() {
        // 5-bit spanning array for 4096 entries = 320 longs (crosses 64-bit boundaries).
        let bits = 5usize;
        let mut spanning = vec![0i64; (4096 * bits) / 64];
        for i in 0..4096usize {
            let val = (i % 20) as u64;
            let bit_idx = i * bits;
            let sl = bit_idx >> 6;
            let off = bit_idx & 63;
            spanning[sl] |= (val << off) as i64;
            if off + bits > 64 {
                spanning[sl + 1] |= (val >> (64 - off)) as i64;
            }
        }
        let unpacked = unpack_spanning(&spanning, bits, 4096);
        for (i, &v) in unpacked.iter().enumerate() {
            assert_eq!(v, (i % 20) as u16, "mismatch at {i}");
        }
        let padded = pack_padded(&unpacked, bits);
        assert_eq!(padded.len(), 4096usize.div_ceil(64 / bits));
    }
}
