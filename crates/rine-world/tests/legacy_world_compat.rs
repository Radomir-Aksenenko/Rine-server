//! Phase 4 integration tests: compatibility with vanilla 1.12.2, 1.16.5, 1.18.2, 1.20.4, and 1.21.4
//! worlds, chunks, entities, block entities, items, enchantments, and directory layouts.

use flate2::write::GzEncoder;
use flate2::Compression;
use rine_protocol::nbt::Tag;
use rine_world::anvil::{import_chunk_nbt, AnvilStore, DATA_VERSION_26_3};
use rine_world::chunk::ChunkPos;
use rine_world::dim::DimensionId;
use rine_world::legacy_datafix::{fix_entity_id_ver, flatten_1_12_block_state, pack_padded};
use rine_world::saved::datafix::{DataFixers, FileFixerUpper, WorldUpgrader};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

fn temp_world_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rine-p4-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_gz_nbt(path: &Path, root: &Tag) {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).unwrap();
    }
    let mut raw = Vec::new();
    root.write_named(&mut raw, "");
    let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(&raw).unwrap();
    fs::write(path, enc.finish().unwrap()).unwrap();
}

fn set_nibble(buf: &mut [i8], idx: usize, val: u8) {
    let byte = &mut buf[idx >> 1];
    let cur = *byte as u8;
    let next = if (idx & 1) == 0 {
        (cur & 0xF0) | (val & 0x0F)
    } else {
        (cur & 0x0F) | ((val & 0x0F) << 4)
    };
    *byte = next as i8;
}

fn state_with_props(blocks: &rine_data::blocks::Blocks, name: &str, props: &[(&str, &str)]) -> Option<u16> {
    let mut state = blocks.default_state(name);
    for &(k, v) in props {
        state = blocks.with_prop(state, k, v)?;
    }
    Some(state)
}

#[test]
fn all_4096_legacy_1_12_block_states_resolve_to_valid_26_3_blocks() {
    rine_data::init();
    let blocks = &rine_data::get().blocks;
    for id in 0u16..256 {
        for meta in 0u8..16 {
            let (name, props) = flatten_1_12_block_state(id, meta);
            let default_state = blocks.default_state(name);
            assert!(
                name == "minecraft:air" || default_state != 0,
                "1.12 block ({id}:{meta}) -> unknown 26.3 block {name}"
            );
            if !props.is_empty() {
                let state = state_with_props(blocks, name, props);
                assert!(
                    state.is_some(),
                    "1.12 block ({id}:{meta}) -> {name} with invalid props {props:?}"
                );
            }
        }
    }
    // Spot-check key metadata-driven 1.12 blocks & properties
    let (n, p) = flatten_1_12_block_state(53, 5); // oak_stairs facing=west, half=top
    assert_eq!(n, "minecraft:oak_stairs");
    assert!(p.contains(&("facing", "west")) && p.contains(&("half", "top")));

    let (n, p) = flatten_1_12_block_state(118, 2); // cauldron level=2 -> water_cauldron
    assert_eq!(n, "minecraft:water_cauldron");
    assert!(p.contains(&("level", "2")));

    let (n, p) = flatten_1_12_block_state(17, 4); // oak_log axis=x
    assert_eq!(n, "minecraft:oak_log");
    assert!(p.contains(&("axis", "x")));

    let (n, p) = flatten_1_12_block_state(18, 4); // oak_leaves decayable=false -> persistent=true
    assert_eq!(n, "minecraft:oak_leaves");
    assert!(p.contains(&("persistent", "true")));

    let (n, p) = flatten_1_12_block_state(255, 2); // structure_block mode=corner
    assert_eq!(n, "minecraft:structure_block");
    assert!(p.contains(&("mode", "corner")));

    let (n, p) = flatten_1_12_block_state(144, 2); // skull facing=north -> skeleton_wall_skull
    assert_eq!(n, "minecraft:skeleton_wall_skull");
    assert!(p.contains(&("facing", "north")));
}

#[test]
fn entity_rename_table_covers_vanilla_1_12_to_26_3_renames() {
    let cases = [
        ("PigZombie", "minecraft:zombified_piglin"),
        ("minecraft:zombie_pigman", "minecraft:zombified_piglin"),
        ("VillagerGolem", "minecraft:iron_golem"),
        ("minecraft:villager_golem", "minecraft:iron_golem"),
        ("SnowMan", "minecraft:snow_golem"),
        ("EnderCrystal", "minecraft:end_crystal"),
        ("EyeOfEnderSignal", "minecraft:eye_of_ender"),
        ("FireworksRocketEntity", "minecraft:firework_rocket"),
        ("MinecartCommandBlock", "minecraft:command_block_minecart"),
        ("LavaSlime", "minecraft:magma_cube"),
        ("MushroomCow", "minecraft:mooshroom"),
        ("Ozelot", "minecraft:ocelot"),
        ("PrimedTnt", "minecraft:tnt"),
        ("TippedArrow", "minecraft:arrow"),
        ("ThrownExpBottle", "minecraft:experience_bottle"),
        ("XPOrb", "minecraft:experience_orb"),
        ("minecraft:evocation_illager", "minecraft:evoker"),
        ("minecraft:evocation_fangs", "minecraft:evoker_fangs"),
        ("minecraft:vindication_illager", "minecraft:vindicator"),
        ("minecraft:illusion_illager", "minecraft:illusioner"),
        ("minecraft:salmon_mob", "minecraft:salmon"),
        ("minecraft:cod_mob", "minecraft:cod"),
        ("minecraft:puffer_fish", "minecraft:pufferfish"),
        ("minecraft:illager_beast", "minecraft:ravager"),
        ("minecraft:bred_sheep", "minecraft:sheep"),
    ];
    for (old, expected) in cases {
        assert_eq!(fix_entity_id_ver(old), expected, "entity rename failed for {old}");
    }
}

#[test]
fn upgrades_1_12_2_chunk_blocks_properties_biomes_chest_enchantments_and_entities() {
    rine_data::init();
    // Section Y=4 (world Y=64..79): place several 1.12.2 blocks with metadata
    let mut blocks = vec![0i8; 4096];
    let mut data = vec![0i8; 2048];
    // (0,64,0) -> granite (1:1)
    blocks[0] = 1;
    set_nibble(&mut data, 0, 1);
    // (1,64,0) -> oak_stairs facing=west, half=top (53:5)
    blocks[1] = 53;
    set_nibble(&mut data, 1, 5);
    // (2,64,0) -> red_wool (35:14)
    blocks[2] = 35;
    set_nibble(&mut data, 2, 14);
    // (3,64,0) -> water_cauldron[level=3] (118:3)
    blocks[3] = 118;
    set_nibble(&mut data, 3, 3);
    // (4,64,0) -> white_glazed_terracotta[facing=north] (235:2)
    blocks[4] = 235u8 as i8;
    set_nibble(&mut data, 4, 2);

    let chunk_1_12 = Tag::compound()
        .with("DataVersion", Tag::Int(1343)) // 1.12.2
        .with(
            "Level",
            Tag::compound()
                .with("xPos", Tag::Int(0))
                .with("zPos", Tag::Int(0))
                .with("Biomes", Tag::ByteArray(vec![4i8; 256])) // 4 = minecraft:forest
                .with(
                    "Sections",
                    Tag::List(vec![Tag::compound()
                        .with("Y", Tag::Byte(4))
                        .with("Blocks", Tag::ByteArray(blocks))
                        .with("Data", Tag::ByteArray(data))]),
                )
                .with(
                    "TileEntities",
                    Tag::List(vec![Tag::compound()
                        .with("id", Tag::String("Chest".into()))
                        .with("x", Tag::Int(5))
                        .with("y", Tag::Int(64))
                        .with("z", Tag::Int(0))
                        .with(
                            "Items",
                            Tag::List(vec![
                                Tag::compound()
                                    .with("Slot", Tag::Byte(0))
                                    .with("id", Tag::String("minecraft:wool".into()))
                                    .with("Count", Tag::Byte(12))
                                    .with("Damage", Tag::Short(14)),
                                Tag::compound()
                                    .with("Slot", Tag::Byte(1))
                                    .with("id", Tag::String("minecraft:diamond_sword".into()))
                                    .with("Count", Tag::Byte(1))
                                    .with("Damage", Tag::Short(10))
                                    .with(
                                        "tag",
                                        Tag::compound().with(
                                            "ench",
                                            Tag::List(vec![
                                                Tag::compound().with("id", Tag::Short(16)).with("lvl", Tag::Short(5)),
                                                Tag::compound().with("id", Tag::Short(22)).with("lvl", Tag::Short(3)),
                                                Tag::compound().with("id", Tag::Short(70)).with("lvl", Tag::Short(1)),
                                            ]),
                                        ),
                                    ),
                            ]),
                        )]),
                ),
        );

    let chunk = import_chunk_nbt(ChunkPos::new(0, 0), &chunk_1_12).expect("import 1.12.2 chunk");
    let reg = &rine_data::get().blocks;
    assert_eq!(chunk.get(0, 64, 0), reg.default_state("minecraft:granite"));
    let expected_stairs = state_with_props(reg, "minecraft:oak_stairs", &[("facing", "west"), ("half", "top")]).unwrap();
    assert_eq!(chunk.get(1, 64, 0), expected_stairs);
    assert_eq!(chunk.get(2, 64, 0), reg.default_state("minecraft:red_wool"));
    let expected_cauldron = state_with_props(reg, "minecraft:water_cauldron", &[("level", "3")]).unwrap();
    assert_eq!(chunk.get(3, 64, 0), expected_cauldron);
    let expected_glaze = state_with_props(reg, "minecraft:white_glazed_terracotta", &[("facing", "north")]).unwrap();
    assert_eq!(chunk.get(4, 64, 0), expected_glaze);

    // Verify chest block entity & upgraded enchantments in raw NBT upgrade
    let mut raw = chunk_1_12.clone();
    assert!(DataFixers::upgrade_chunk_nbt(&mut raw, false));
    assert_eq!(DataFixers::data_version(&raw), DATA_VERSION_26_3);
    let bes = raw.get_list("block_entities");
    assert_eq!(bes.len(), 1);
    assert_eq!(bes[0].get_str("id"), Some("minecraft:chest"));
    let items = bes[0].get_list("Items");
    assert_eq!(items[0].get_str("id"), Some("minecraft:red_wool"));
    assert_eq!(items[0].get_int_or("count", 0), 12);
    let sword = &items[1];
    assert_eq!(sword.get_str("id"), Some("minecraft:diamond_sword"));
    let enchs = sword
        .get_compound("components")
        .and_then(|c| c.get_compound("minecraft:enchantments"))
        .expect("sword enchantments component");
    assert_eq!(enchs.get_int_or("minecraft:sharpness", 0), 5);
    assert_eq!(enchs.get_int_or("minecraft:sweeping_edge", 0), 3);
    assert_eq!(enchs.get_int_or("minecraft:mending", 0), 1);

    // Entity chunk upgrade (1.12 PascalCase + BoatSplitFix + ThrownPotionSplitFix + Passengers)
    let mut ent_chunk = Tag::compound()
        .with("DataVersion", Tag::Int(1343))
        .with(
            "Entities",
            Tag::List(vec![
                Tag::compound()
                    .with("id", Tag::String("Boat".into()))
                    .with("Type", Tag::String("spruce".into()))
                    .with(
                        "Passengers",
                        Tag::List(vec![Tag::compound().with("id", Tag::String("PigZombie".into()))]),
                    ),
                Tag::compound()
                    .with("id", Tag::String("ThrownPotion".into()))
                    .with("Item", Tag::compound().with("id", Tag::String("minecraft:lingering_potion".into())).with("Count", Tag::Byte(1))),
            ]),
        );
    assert!(DataFixers::upgrade_entity_chunk_nbt(&mut ent_chunk));
    let ents = ent_chunk.get_list("Entities");
    assert_eq!(ents[0].get_str("id"), Some("minecraft:spruce_boat"));
    assert!(ents[0].get("Type").is_none());
    assert_eq!(ents[0].get_list("Passengers")[0].get_str("id"), Some("minecraft:zombified_piglin"));
    assert_eq!(ents[1].get_str("id"), Some("minecraft:lingering_potion"));
}

#[test]
fn upgrades_1_16_5_and_1_18_2_and_1_20_4_and_1_21_4_chunks_and_world_layout() {
    rine_data::init();
    let reg = &rine_data::get().blocks;

    // 1. 1.16.5 (DataVersion = 2586): Level wrapper, padded BlockStates, IntArray(1024) Biomes, grass_path -> dirt_path
    let mut indices = [0u16; 4096];
    indices[0] = 1; // grass_path at (0,64,0)
    let chunk_1_16 = Tag::compound()
        .with("DataVersion", Tag::Int(2586))
        .with(
            "Level",
            Tag::compound()
                .with("xPos", Tag::Int(0))
                .with("zPos", Tag::Int(0))
                .with("Status", Tag::String("full".into()))
                .with("Biomes", Tag::IntArray(vec![171; 1024])) // crimson_forest
                .with(
                    "Sections",
                    Tag::List(vec![Tag::compound()
                        .with("Y", Tag::Byte(4))
                        .with(
                            "Palette",
                            Tag::List(vec![
                                Tag::compound().with("Name", Tag::String("minecraft:air".into())),
                                Tag::compound().with("Name", Tag::String("minecraft:grass_path".into())),
                            ]),
                        )
                        .with("BlockStates", Tag::LongArray(pack_padded(&indices, 4)))]),
                ),
        );
    let c16 = import_chunk_nbt(ChunkPos::new(0, 0), &chunk_1_16).expect("import 1.16.5");
    assert_eq!(c16.get(0, 64, 0), reg.default_state("minecraft:dirt_path"));

    // 2. 1.18.2 (DataVersion = 2975): root sections, yPos=-4, grass -> short_grass, enchanted book StoredEnchantments
    let mut chunk_1_18 = Tag::compound()
        .with("DataVersion", Tag::Int(2975))
        .with("xPos", Tag::Int(0))
        .with("zPos", Tag::Int(0))
        .with("yPos", Tag::Int(-4))
        .with("Status", Tag::String("minecraft:full".into()))
        .with(
            "sections",
            Tag::List(vec![Tag::compound()
                .with("Y", Tag::Byte(4))
                .with(
                    "block_states",
                    Tag::compound().with(
                        "palette",
                        Tag::List(vec![Tag::compound().with("Name", Tag::String("minecraft:grass".into()))]),
                    ),
                )]),
        )
        .with(
            "block_entities",
            Tag::List(vec![Tag::compound()
                .with("id", Tag::String("minecraft:chest".into()))
                .with("x", Tag::Int(0))
                .with("y", Tag::Int(64))
                .with("z", Tag::Int(0))
                .with(
                    "Items",
                    Tag::List(vec![Tag::compound()
                        .with("Slot", Tag::Byte(0))
                        .with("id", Tag::String("minecraft:enchanted_book".into()))
                        .with("Count", Tag::Byte(1))
                        .with(
                            "tag",
                            Tag::compound().with(
                                "StoredEnchantments",
                                Tag::List(vec![Tag::compound()
                                    .with("id", Tag::String("minecraft:sweeping".into()))
                                    .with("lvl", Tag::Short(2))]),
                            ),
                        )]),
                )]),
        );
    let c18 = import_chunk_nbt(ChunkPos::new(0, 0), &chunk_1_18).expect("import 1.18.2");
    assert_eq!(c18.get(0, 64, 0), reg.default_state("minecraft:short_grass"));
    assert!(DataFixers::upgrade_chunk_nbt(&mut chunk_1_18, false));
    let book_enchs = chunk_1_18.get_list("block_entities")[0].get_list("Items")[0]
        .get_compound("components")
        .and_then(|c| c.get_compound("minecraft:stored_enchantments"))
        .expect("stored_enchantments");
    assert_eq!(book_enchs.get_int_or("minecraft:sweeping_edge", 0), 2);

    // 3. 1.20.4 (DataVersion = 3700): nested shulker box BlockEntityTag.Items + scute -> turtle_scute
    let mut chunk_1_20_4 = Tag::compound()
        .with("DataVersion", Tag::Int(3700))
        .with("xPos", Tag::Int(0))
        .with("zPos", Tag::Int(0))
        .with("yPos", Tag::Int(-4))
        .with("Status", Tag::String("minecraft:full".into()))
        .with(
            "block_entities",
            Tag::List(vec![Tag::compound()
                .with("id", Tag::String("minecraft:barrel".into()))
                .with("x", Tag::Int(1))
                .with("y", Tag::Int(64))
                .with("z", Tag::Int(1))
                .with(
                    "Items",
                    Tag::List(vec![Tag::compound()
                        .with("Slot", Tag::Byte(0))
                        .with("id", Tag::String("minecraft:shulker_box".into()))
                        .with("Count", Tag::Byte(1))
                        .with(
                            "tag",
                            Tag::compound().with(
                                "BlockEntityTag",
                                Tag::compound().with(
                                    "Items",
                                    Tag::List(vec![Tag::compound()
                                        .with("Slot", Tag::Byte(0))
                                        .with("id", Tag::String("minecraft:scute".into()))
                                        .with("Count", Tag::Byte(4))]),
                                ),
                            ),
                        )]),
                )]),
        );
    assert!(DataFixers::upgrade_chunk_nbt(&mut chunk_1_20_4, false));
    let nested = &chunk_1_20_4.get_list("block_entities")[0].get_list("Items")[0]
        .get_compound("components")
        .and_then(|c| c.get_compound("minecraft:block_entity_data"))
        .expect("block_entity_data")
        .get_list("Items")[0];
    assert_eq!(nested.get_str("id"), Some("minecraft:turtle_scute"));
    assert_eq!(nested.get_int_or("count", 0), 4);

    // 4. 1.21.4 (DataVersion = 4189): full directory migration via FileFixerUpper::migrate_world_dir_if_needed
    //    + chain -> iron_chain + ocean_explorer_map -> ocean_monument_map + idempotency check
    let dir = temp_world_dir("1214");
    write_gz_nbt(
        &dir.join("level.dat"),
        &Tag::compound().with(
            "Data",
            Tag::compound()
                .with("DataVersion", Tag::Int(4189))
                .with("LevelName", Tag::String("World1214".into()))
                .with("RandomSeed", Tag::Long(424242)),
        ),
    );
    fs::create_dir_all(dir.join("region")).unwrap();
    fs::create_dir_all(dir.join("DIM-1/region")).unwrap();
    fs::create_dir_all(dir.join("playerdata")).unwrap();
    fs::write(dir.join("data/scoreboard.dat"), b"dummy").unwrap_or_else(|_| {
        fs::create_dir_all(dir.join("data")).unwrap();
        fs::write(dir.join("data/scoreboard.dat"), b"dummy").unwrap();
    });

    let chunk_1_21_4 = Tag::compound()
        .with("DataVersion", Tag::Int(4189))
        .with("xPos", Tag::Int(0))
        .with("zPos", Tag::Int(0))
        .with("yPos", Tag::Int(-4))
        .with("Status", Tag::String("minecraft:full".into()))
        .with(
            "sections",
            Tag::List(vec![Tag::compound()
                .with("Y", Tag::Byte(4))
                .with(
                    "block_states",
                    Tag::compound().with(
                        "palette",
                        Tag::List(vec![Tag::compound().with("Name", Tag::String("minecraft:chain".into()))]),
                    ),
                )]),
        )
        .with(
            "block_entities",
            Tag::List(vec![Tag::compound()
                .with("id", Tag::String("minecraft:chest".into()))
                .with("x", Tag::Int(0))
                .with("y", Tag::Int(64))
                .with("z", Tag::Int(0))
                .with(
                    "Items",
                    Tag::List(vec![Tag::compound()
                        .with("Slot", Tag::Byte(0))
                        .with("id", Tag::String("minecraft:ocean_explorer_map".into()))
                        .with("count", Tag::Int(1))]),
                )]),
        );
    let store = AnvilStore::open_region_dir(dir.join("region"));
    store.save_raw_nbt(ChunkPos::new(0, 0), &chunk_1_21_4).unwrap();
    store.flush();
    drop(store);

    let rep = FileFixerUpper::migrate_world_dir_if_needed(&dir)
        .expect("migrate_world_dir_if_needed")
        .expect("1.21.4 requires migration");
    assert_eq!(rep.source_version, 4189);
    assert!(dir.join("dimensions/minecraft/overworld/region/r.0.0.mca").is_file());
    assert!(dir.join("dimensions/minecraft/the_nether/region").is_dir());
    assert!(dir.join("players/data").is_dir());
    assert!(dir.join("data/minecraft/scoreboard.dat").is_file());

    // Idempotent: second call returns Ok(None)
    assert!(FileFixerUpper::migrate_world_dir_if_needed(&dir).unwrap().is_none());

    // Full WorldUpgrader upgrades the chunk to 26.3
    let up = WorldUpgrader::upgrade_world(&dir, false).expect("WorldUpgrader");
    assert_eq!(up.chunks_upgraded, 1);
    let upgraded_store = AnvilStore::open_dim(&dir.to_string_lossy(), DimensionId::Overworld);
    let loaded = upgraded_store.load_chunk(ChunkPos::new(0, 0)).expect("load 1.21.4 upgraded chunk");
    assert_eq!(loaded.get(0, 64, 0), reg.default_state("minecraft:iron_chain"));
    let raw_loaded = upgraded_store.load_raw_nbt(ChunkPos::new(0, 0)).unwrap();
    assert_eq!(
        raw_loaded.get_list("block_entities")[0].get_list("Items")[0].get_str("id"),
        Some("minecraft:ocean_monument_map")
    );

    let _ = fs::remove_dir_all(&dir);
}
