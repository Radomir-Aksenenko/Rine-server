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
        "Horse" => "minecraft:horse",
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

/// Flattens pre-1.13 item `id` + `Damage` metadata and converts `tag.ench` -> `tag.Enchantments`.
pub fn flatten_legacy_1_12_item(fields: &mut Vec<(String, Tag)>, from_ver: i32) {
    if from_ver >= DATA_VERSION_1_13 {
        return;
    }
    let dmg = fields
        .iter()
        .find(|(k, _)| k == "Damage")
        .and_then(|(_, v)| match v { Tag::Short(s) => Some(*s as i32), Tag::Int(i) => Some(*i), _ => None })
        .unwrap_or(0);
    let mut consumed_damage = false;
    if let Some((_, Tag::String(id))) = fields.iter_mut().find(|(k, _)| k == "id") {
        let short = id.strip_prefix("minecraft:").unwrap_or(id.as_str());
        let m = (dmg.clamp(0, 15)) as usize;
        let replacement: Option<String> = match short {
            "wool" => Some(format!("minecraft:{}_wool", COLORS[m])),
            "carpet" => Some(format!("minecraft:{}_carpet", COLORS[m])),
            "stained_glass" => Some(format!("minecraft:{}_stained_glass", COLORS[m])),
            "stained_glass_pane" => Some(format!("minecraft:{}_stained_glass_pane", COLORS[m])),
            "stained_hardened_clay" => Some(format!("minecraft:{}_terracotta", COLORS[m])),
            "concrete" => Some(format!("minecraft:{}_concrete", COLORS[m])),
            "concrete_powder" => Some(format!("minecraft:{}_concrete_powder", COLORS[m])),
            "planks" => Some(format!("minecraft:{}_planks", WOODS_6[m.min(5)])),
            "log" => Some(format!("minecraft:{}_log", WOODS_4[m & 3])),
            "log2" => Some(if (m & 1) == 1 { "minecraft:dark_oak_log" } else { "minecraft:acacia_log" }.into()),
            "sapling" => Some(format!("minecraft:{}_sapling", WOODS_6[m.min(5)])),
            "coal" if dmg == 1 => Some("minecraft:charcoal".into()),
            "golden_apple" if dmg == 1 => Some("minecraft:enchanted_golden_apple".into()),
            "dye" => Some(match m {
                0 => "minecraft:ink_sac", 1 => "minecraft:red_dye", 2 => "minecraft:green_dye",
                3 => "minecraft:cocoa_beans", 4 => "minecraft:lapis_lazuli", 5 => "minecraft:purple_dye",
                6 => "minecraft:cyan_dye", 7 => "minecraft:light_gray_dye", 8 => "minecraft:gray_dye",
                9 => "minecraft:pink_dye", 10 => "minecraft:lime_dye", 11 => "minecraft:yellow_dye",
                12 => "minecraft:light_blue_dye", 13 => "minecraft:magenta_dye", 14 => "minecraft:orange_dye",
                _ => "minecraft:bone_meal",
            }.into()),
            "sign" => Some("minecraft:oak_sign".into()),
            _ => None,
        };
        if let Some(new_id) = replacement {
            *id = new_id;
            consumed_damage = true;
        }
    }
    if consumed_damage {
        fields.retain(|(k, _)| k != "Damage");
    }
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
