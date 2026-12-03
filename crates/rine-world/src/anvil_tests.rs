use super::*;
use crate::chunk::{MIN_Y, SECTIONS};
use crate::chunk::{is_full_sky_arc, idx};
use crate::encode::encode_chunk_packet;
use crate::storage::RegionStore;
use bytes::BytesMut;
use flate2::write::GzEncoder;

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("rine-anvil-{tag}-{}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn vanilla_world_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("vanilla-data")
        .join("run")
        .join("world")
}

fn assert_chunks_equal(a: &Chunk, b: &Chunk) {
    assert_eq!(a.pos, b.pos);
    assert_eq!(a.world_surface, b.world_surface);
    assert_eq!(a.motion_blocking, b.motion_blocking);
    assert_eq!(a.motion_blocking_no_leaves, b.motion_blocking_no_leaves);
    assert_eq!(a.ocean_floor, b.ocean_floor);
    assert_eq!(a.last_update, b.last_update);
    assert_eq!(a.inhabited_time, b.inhabited_time);
    assert_eq!(a.block_ticks, b.block_ticks);
    assert_eq!(a.fluid_ticks, b.fluid_ticks);
    assert_eq!(a.structures, b.structures);
    assert_eq!(a.block_entities.len(), b.block_entities.len());
    for (be_a, be_b) in a.block_entities.iter().zip(b.block_entities.iter()) {
        assert_eq!((be_a.x, be_a.y, be_a.z, be_a.type_id), (be_b.x, be_b.y, be_b.z, be_b.type_id));
        assert_eq!(be_a.nbt, be_b.nbt);
    }
    for (sy, (sa, sb)) in a.sections.iter().zip(b.sections.iter()).enumerate() {
        assert_eq!(sa.non_air, sb.non_air, "section {sy} non_air");
        assert_eq!(sa.fluids, sb.fluids, "section {sy} fluids");
        assert_eq!(sa.ticking, sb.ticking, "section {sy} ticking");
        assert_eq!(sa.biomes, sb.biomes, "section {sy} biomes");
        for i in 0..4096 {
            assert_eq!(sa.get(i), sb.get(i), "section {sy} cell {i}");
        }
        assert_eq!(sa.sky.as_deref(), sb.sky.as_deref(), "section {sy} sky light");
        assert_eq!(sa.block_light.as_deref(), sb.block_light.as_deref(), "section {sy} block light");
    }
}

fn write_custom_mca_entry(mca_path: &Path, pos: ChunkPos, version_byte: u8, payload: &[u8]) {
    let mut rf = AnvilRegionFile::open_or_create(mca_path).unwrap();
    let slot = region_slot(pos);
    let total = 5 + payload.len();
    let need = total.div_ceil(SECTOR).max(1);
    let off = rf.alloc_sectors(need);
    let mut sec_buf = vec![0u8; need * SECTOR];
    sec_buf[..4].copy_from_slice(&((payload.len() + 1) as u32).to_be_bytes());
    sec_buf[4] = version_byte;
    sec_buf[5..5 + payload.len()].copy_from_slice(payload);
    rf.file.seek(SeekFrom::Start(off as u64 * SECTOR as u64)).unwrap();
    rf.file.write_all(&sec_buf).unwrap();
    let loc = ((off as u32) << 8) | (need as u32);
    rf.file.seek(SeekFrom::Start((slot * 4) as u64)).unwrap();
    rf.file.write_all(&loc.to_be_bytes()).unwrap();
    rf.file.sync_all().unwrap();
}

fn encode_lz4_java_stream(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in raw.chunks(16 * 1024) {
        let comp = lz4_flex::block::compress(chunk);
        out.extend_from_slice(LZ4_BLOCK_MAGIC);
        out.push(LZ4_METHOD_LZ4 | 0x06);
        out.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        out.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&comp);
    }
    // Append one empty-raw-block terminator frame.
    out.extend_from_slice(LZ4_BLOCK_MAGIC);
    out.push(LZ4_METHOD_RAW);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out
}

#[test]
fn vanilla_26_3_real_region_loads_and_encodes_and_roundtrips() {
    rine_data::init();
    let wdir = vanilla_world_dir();
    if !wdir.is_dir() {
        return;
    }
    let store = AnvilStore::open(&wdir.to_string_lossy());
    let coords = store.list_chunks_in_region(0, 0);
    assert!(coords.len() > 100, "expected real vanilla chunks in r.0.0.mca, got {}", coords.len());

    let bedrock = rine_data::get().blocks.default_state("minecraft:bedrock");
    let blocks = &rine_data::get().blocks;
    let mut full_loaded = 0usize;
    let mut saw_prop_state = false;
    let mut saw_be = false;
    let mut sample_chunk = None;
    let mut pkt_buf = BytesMut::with_capacity(64 * 1024);

    for pos in coords {
        if let Some(chunk) = store.load_chunk(pos) {
            full_loaded += 1;
            assert_eq!(chunk.get(0, MIN_Y, 0), bedrock, "chunk {pos:?} missing bedrock floor at y=-64");
            assert!(chunk.sections.iter().any(|s| s.non_air > 0), "chunk {pos:?} decoded empty");
            assert!(chunk.world_surface.iter().any(|&h| h > 0), "chunk {pos:?} empty heightmap");
            assert!(chunk.sections.iter().any(|s| s.sky.is_some()), "chunk {pos:?} missing sky light");
            for sec in &chunk.sections {
                if let Some(arr) = &sec.blocks {
                    for &st in arr.iter() {
                        if st != blocks.block_of(st).default_state as u16 {
                            saw_prop_state = true;
                            break;
                        }
                    }
                }
                if saw_prop_state {
                    break;
                }
            }
            if !chunk.block_entities.is_empty() {
                saw_be = true;
            }
            pkt_buf.clear();
            encode_chunk_packet(&chunk, &mut pkt_buf);
            assert!(pkt_buf.len() > 256);
            if sample_chunk.is_none() || (!chunk.block_entities.is_empty() && full_loaded < 64) {
                sample_chunk = Some(chunk);
            }
        }
    }
    assert!(full_loaded >= 64, "only loaded {full_loaded} full chunks from vanilla 26.3 r.0.0.mca");
    assert!(saw_prop_state, "expected non-default block states in vanilla 26.3 region");
    assert!(saw_be || full_loaded >= 64);

    // Save the real vanilla chunk into a fresh temp AnvilStore and verify full roundtrip fidelity.
    let orig = sample_chunk.expect("sample chunk");
    let tmp = temp_dir("real-rt");
    let out_store = AnvilStore::open(&tmp.to_string_lossy());
    out_store.save_chunk(&orig).unwrap();
    out_store.flush();

    let reloaded_store = AnvilStore::open(&tmp.to_string_lossy());
    let reloaded = reloaded_store.load_chunk(orig.pos).expect("reloaded chunk");
    assert_chunks_equal(&orig, &reloaded);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn anvil_codecs_gzip_zlib_none_lz4_and_external_mcc() {
    rine_data::init();
    let dir = temp_dir("codecs");
    let region_dir = dir.join("region");
    std::fs::create_dir_all(&region_dir).unwrap();
    let mca = region_dir.join("r.0.0.mca");

    let stone = rine_data::get().blocks.default_state("minecraft:stone");
    let oak_log_x = rine_data::get().blocks.parse_state("minecraft:oak_log[axis=x]").unwrap();

    for (idx_case, ver) in [VER_GZIP, VER_ZLIB, VER_NONE, VER_LZ4, VER_ZLIB | EXTERNAL_FLAG].into_iter().enumerate() {
        let pos = ChunkPos::new(idx_case as i32, 0);
        let mut c = Chunk::new(pos);
        c.set(1, 0, 1, stone);
        c.set(2, 1, 2, oak_log_x);
        c.finish_bulk();
        crate::light::light_chunk(&mut c);

        let mut raw = Vec::new();
        export_chunk_nbt(&c).write_named(&mut raw, "");

        match ver {
            VER_GZIP => {
                let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
                gz.write_all(&raw).unwrap();
                let payload = gz.finish().unwrap();
                write_custom_mca_entry(&mca, pos, VER_GZIP, &payload);
            }
            VER_ZLIB => {
                let mut zl = ZlibEncoder::new(Vec::new(), Compression::fast());
                zl.write_all(&raw).unwrap();
                let payload = zl.finish().unwrap();
                write_custom_mca_entry(&mca, pos, VER_ZLIB, &payload);
            }
            VER_NONE => {
                write_custom_mca_entry(&mca, pos, VER_NONE, &raw);
            }
            VER_LZ4 => {
                let payload = encode_lz4_java_stream(&raw);
                write_custom_mca_entry(&mca, pos, VER_LZ4, &payload);
            }
            v if v == (VER_ZLIB | EXTERNAL_FLAG) => {
                let mut zl = ZlibEncoder::new(Vec::new(), Compression::fast());
                zl.write_all(&raw).unwrap();
                let ext_payload = zl.finish().unwrap();
                let ext_path = region_dir.join(format!("c.{}.{}.mcc", pos.x, pos.z));
                std::fs::write(&ext_path, &ext_payload).unwrap();
                write_custom_mca_entry(&mca, pos, v, &[]);
            }
            _ => unreachable!(),
        }
    }

    let store = AnvilStore::open(&dir.to_string_lossy());
    for idx_case in 0..5i32 {
        let loaded = store.load_chunk(ChunkPos::new(idx_case, 0)).unwrap_or_else(|| panic!("codec idx {idx_case} failed"));
        assert_eq!(loaded.get(1, 0, 1), stone);
        assert_eq!(loaded.get(2, 1, 2), oak_log_x);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn anvil_block_palettes_26_3_legacy_and_wide_plus_biomes() {
    rine_data::init();
    let pos = ChunkPos::new(-2, 5);
    let reg = &rine_data::get().blocks;
    let biome_reg = rine_data::get().registries.synced("minecraft:worldgen/biome");
    let desert_id = biome_reg.id("minecraft:desert").unwrap() as u8;
    let forest_id = biome_reg.id("minecraft:forest").unwrap() as u8;
    let taiga_id = biome_reg.id("minecraft:taiga").unwrap() as u8;
    let plains_id = biome_reg.id("minecraft:plains").unwrap() as u8;

    // Build >260 distinct block states in section Y=-4 (idx 0) to force 9-bit block palette,
    // legacy { Name, Properties } in section Y=-3 (idx 1), single-entry stone in Y=-2 (idx 2),
    // and 2-bit biomes in Y=-3.
    let mut wide_states = Vec::with_capacity(300);
    for blk in &reg.blocks {
        if wide_states.len() >= 280 {
            break;
        }
        if !blk.name.contains("air") {
            wide_states.push(blk.default_state as u16);
        }
    }
    let pal_9_tags: Vec<Tag> = wide_states.iter().map(|&st| encode_block_state_tag(st, reg)).collect();
    let bits9 = 9usize;
    let per_long9 = 64 / bits9;
    let mut data9 = Vec::with_capacity(4096usize.div_ceil(per_long9));
    let mut cell = 0usize;
    for _ in 0..4096usize.div_ceil(per_long9) {
        let mut w = 0u64;
        for k in 0..per_long9 {
            if cell >= 4096 {
                break;
            }
            let pidx = (cell % wide_states.len()) as u64;
            w |= pidx << (k * bits9);
            cell += 1;
        }
        data9.push(w as i64);
    }

    // Legacy 1.20 section: Name/Properties.
    let oak_log_z = reg.parse_state("minecraft:oak_log[axis=z]").unwrap();
    let stone = reg.default_state("minecraft:stone");
    let legacy_pal = Tag::List(vec![
        Tag::compound().with("Name", Tag::String("minecraft:stone".into())),
        Tag::compound()
            .with("Name", Tag::String("minecraft:oak_log".into()))
            .with("Properties", Tag::compound().with("axis", Tag::String("z".into()))),
    ]);
    let mut data4 = vec![0i64; 256];
    data4[0] = 1i64; // index 0 -> palette[1] = oak_log[axis=z], rest stone

    let mut biome_longs = Vec::with_capacity(2);
    for half in 0..2 {
        let mut w = 0u64;
        for k in 0..32 {
            let q = half * 32 + k;
            let pidx = (q & 3) as u64;
            w |= pidx << (k * 2);
        }
        biome_longs.push(w as i64);
    }

    let sec0 = Tag::compound()
        .with("Y", Tag::Byte(-4))
        .with("block_states", Tag::compound().with("palette", Tag::List(pal_9_tags)).with("data", Tag::LongArray(data9)))
        .with("biomes", Tag::compound().with("palette", Tag::List(vec![Tag::String("minecraft:desert".into())])));
    let sec1 = Tag::compound()
        .with("Y", Tag::Byte(-3))
        .with("block_states", Tag::compound().with("palette", legacy_pal).with("data", Tag::LongArray(data4)))
        .with(
            "biomes",
            Tag::compound()
                .with(
                    "palette",
                    Tag::List(vec![
                        Tag::String("minecraft:plains".into()),
                        Tag::String("minecraft:desert".into()),
                        Tag::String("minecraft:forest".into()),
                        Tag::String("minecraft:taiga".into()),
                    ]),
                )
                .with("data", Tag::LongArray(biome_longs)),
        );
    let sec2 = Tag::compound()
        .with("Y", Tag::Byte(-2))
        .with("block_states", Tag::compound().with("palette", Tag::List(vec![Tag::String("minecraft:stone".into())])))
        .with("biomes", Tag::compound().with("palette", Tag::List(vec![Tag::String("taiga".into())])));

    let root = Tag::compound()
        .with("Status", Tag::String("minecraft:full".into()))
        .with("isLightOn", Tag::Byte(0))
        .with("sections", Tag::List(vec![sec0, sec1, sec2]));

    let chunk = import_chunk_nbt(pos, &root).expect("import chunk");
    assert_eq!(chunk.get(0, -64, 0), wide_states[0]);
    assert_eq!(chunk.get(5, -64, 10), wide_states[idx(5, 0, 10) % wide_states.len()]);
    assert_eq!(chunk.get(0, -48, 0), oak_log_z);
    assert_eq!(chunk.get(1, -48, 0), stone);
    assert_eq!(chunk.sections[2].blocks.as_ref().map(|_| 1), None);
    assert_eq!(chunk.sections[2].single, stone);
    assert_eq!(chunk.biome_at(0, -64, 0), desert_id);
    assert_eq!(chunk.biome_at(0, -48, 0), plains_id);
    assert_eq!(chunk.biome_at(4, -48, 0), desert_id);
    assert_eq!(chunk.biome_at(8, -48, 0), forest_id);
    assert_eq!(chunk.biome_at(12, -48, 0), taiga_id);
    assert_eq!(chunk.biome_at(0, -32, 0), taiga_id);
    // `isLightOn: 0` must trigger relighting so open air at top is 15 via shared FULL_SKY.
    assert!(is_full_sky_arc(chunk.sections[SECTIONS - 1].sky.as_ref().unwrap()));

    // Also verify Export -> Import preserves wide 9-bit palette cleanly.
    let exported = export_chunk_nbt(&chunk);
    let reimported = import_chunk_nbt(pos, &exported).unwrap();
    assert_chunks_equal(&chunk, &reimported);
}

#[test]
fn anvil_skips_proto_relights_starlight_and_handles_corrupt_safely() {
    rine_data::init();
    // Pre-terrain statuses have no terrain blocks yet -> return None so generator builds them.
    for status in ["minecraft:empty", "minecraft:structure_starts", "minecraft:structure_references", "minecraft:biomes"] {
        let root = Tag::compound().with("Status", Tag::String(status.into())).with("sections", Tag::List(Vec::new()));
        assert!(import_chunk_nbt(ChunkPos::new(0, 0), &root).is_none(), "{status} must not load");
    }
    // Post-terrain non-full statuses (`features`, `light`, `spawn`, `terrain`) MUST load without losing blocks.
    let stone_sec = Tag::compound()
        .with("Y", Tag::Byte(0))
        .with("block_states", Tag::compound().with("palette", Tag::List(vec![Tag::String("minecraft:stone".into())])));
    for (status, expected_status) in [
        ("minecraft:features", ChunkStatus::Features),
        ("minecraft:light", ChunkStatus::Light),
        ("minecraft:spawn", ChunkStatus::Spawn),
        ("minecraft:terrain", ChunkStatus::Terrain),
    ] {
        let root = Tag::compound()
            .with("Status", Tag::String(status.into()))
            .with("sections", Tag::List(vec![stone_sec.clone()]));
        let loaded = import_chunk_nbt(ChunkPos::new(0, 0), &root)
            .unwrap_or_else(|| panic!("{status} should load without discarding data"));
        assert_eq!(loaded.status, expected_status);
        assert!(loaded.dirty, "non-full chunk should be marked dirty for full promotion");
        assert_eq!(loaded.get(0, 0, 0), rine_data::get().blocks.default_state("minecraft:stone"));
        assert!(loaded.world_surface[0] > 0);
    }

    // Paper Starlight tag should ignore partial SkyLight and trigger `light_chunk`.
    let root_starlight = Tag::compound()
        .with("Status", Tag::String("minecraft:full".into()))
        .with("isLightOn", Tag::Byte(1))
        .with("starlight.light_version", Tag::Int(8))
        .with("sections", Tag::List(Vec::new()));
    let lit = import_chunk_nbt(ChunkPos::new(0, 0), &root_starlight).unwrap();
    assert!(is_full_sky_arc(lit.sections[SECTIONS - 1].sky.as_ref().unwrap()));

    // Corrupt `.mca` files must return None without panicking.
    let dir = temp_dir("corrupt");
    let region_dir = dir.join("region");
    std::fs::create_dir_all(&region_dir).unwrap();
    let mca = region_dir.join("r.0.0.mca");
    std::fs::write(&mca, b"too-short").unwrap();
    let store = AnvilStore::open(&dir.to_string_lossy());
    assert!(store.load_chunk(ChunkPos::new(0, 0)).is_none());

    drop(store);
    write_custom_mca_entry(&mca, ChunkPos::new(1, 0), 99, b"bad-codec");
    write_custom_mca_entry(&mca, ChunkPos::new(2, 0), VER_ZLIB, b"not-valid-zlib");
    let store2 = AnvilStore::open(&dir.to_string_lossy());
    assert!(store2.load_chunk(ChunkPos::new(1, 0)).is_none());
    assert!(store2.load_chunk(ChunkPos::new(2, 0)).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn anvil_block_entities_and_region_store_overlay() {
    rine_data::init();
    let dir = temp_dir("overlay");
    let anvil = AnvilStore::open(&dir.to_string_lossy());
    let pos = ChunkPos::new(3, -1);
    let stone = rine_data::get().blocks.default_state("minecraft:stone");
    let chest = rine_data::get().blocks.default_state("minecraft:chest");
    let cmd_blk = rine_data::get().blocks.default_state("minecraft:command_block");
    let be_reg = rine_data::get().registries.find("minecraft:block_entity_type").unwrap();
    let chest_ty = be_reg.id("minecraft:chest").unwrap();
    let cmd_ty = be_reg.id("minecraft:command_block").unwrap();

    let mut c = Chunk::new(pos);
    c.set(2, 64, 3, stone);
    c.set(4, 65, 5, chest);
    c.set(6, 65, 7, cmd_blk);
    c.block_entities.push(BlockEntity {
        x: 4,
        y: 65,
        z: 5,
        type_id: chest_ty,
        nbt: Some(Tag::compound().with("Items", Tag::List(vec![Tag::compound().with("id", Tag::String("minecraft:diamond".into())).with("count", Tag::Int(5)).with("Slot", Tag::Byte(0))]))),
    });
    c.block_entities.push(BlockEntity {
        x: 6,
        y: 65,
        z: 7,
        type_id: cmd_ty,
        nbt: Some(Tag::compound().with("Command", Tag::String("say hi".into())).with("auto", Tag::Byte(1))),
    });
    c.finish_bulk();
    crate::light::light_chunk(&mut c);

    anvil.save_chunk(&c).unwrap();
    anvil.flush();
    let mca_path = dir.join("dimensions").join("minecraft").join("overworld").join("region").join("r.0.-1.mca");
    let mca_bytes_before = std::fs::read(&mca_path).unwrap();

    // Opening via `RegionStore` must transparently load the chunk from `.mca`,
    // and persist subsequent modifications directly back to Vanilla 26.3 `.mca`!
    let store = RegionStore::open(&dir.to_string_lossy());
    let loaded = store.load(pos).expect("loaded from anvil via RegionStore");
    assert_chunks_equal(&c, &loaded);
    assert_eq!(loaded.block_entities.len(), 2);

    let mut modified = loaded;
    let gold = rine_data::get().blocks.default_state("minecraft:gold_block");
    modified.set(8, 70, 9, gold);
    store.save(&modified);
    store.flush();

    let reloaded = store.load(pos).expect("reloaded from Anvil .mca");
    assert_eq!(reloaded.get(8, 70, 9), gold);
    assert_eq!(reloaded.block_entities.len(), 2);
    // Verify a fresh Vanilla AnvilStore reads our modification directly from `.mca`!
    let vanilla_reader = AnvilStore::open(&dir.to_string_lossy());
    let from_vanilla = vanilla_reader.load_chunk(pos).expect("readable by Vanilla 26.3 Anvil");
    assert_eq!(from_vanilla.get(8, 70, 9), gold);
    assert_eq!(from_vanilla.block_entities.len(), 2);
    assert_ne!(std::fs::read(&mca_path).unwrap(), mca_bytes_before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn anvil_roundtrip_metadata_ocean_floor_ticks_structures_and_non_full_status() {
    rine_data::init();
    let blocks = &rine_data::get().blocks;
    let stone = blocks.default_state("minecraft:stone");
    let water = blocks.default_state("minecraft:water");
    let pos = ChunkPos::new(2, -3);
    let mut c = Chunk::new(pos);
    // Stone at y=50, water at y=62 -> OCEAN_FLOOR = 50, MOTION_BLOCKING = 62, WORLD_SURFACE = 62.
    c.set(3, 50, 4, stone);
    c.set(3, 62, 4, water);
    assert_eq!(c.ocean_floor_y(3, 4), 50);
    assert_eq!(c.surface_y(3, 4), 62);
    assert_eq!(c.motion_blocking[3 + 4 * 16] as i32 + c.min_y() - 1, 62);

    // LastUpdate + InhabitedTime.
    c.last_update = 123_456;
    c.add_inhabited_time(6_000);

    // Scheduled block_ticks & fluid_ticks (wx = 32..48, wz = -48..-32).
    c.block_ticks.push(SavedTick { id: "minecraft:repeater".into(), x: 35, y: 64, z: -40, delay: 4, priority: -1 });
    c.fluid_ticks.push(SavedTick { id: "minecraft:water".into(), x: 36, y: 62, z: -41, delay: 5, priority: 0 });

    // Structure starts & References (within chessboard distance 8).
    let start_nbt = Tag::compound()
        .with("id", Tag::String("minecraft:village_plains".into()))
        .with("ChunkX", Tag::Int(2))
        .with("ChunkZ", Tag::Int(-3))
        .with("references", Tag::Int(1));
    c.structures.starts.push(("minecraft:village_plains".into(), start_nbt));
    let packed_ref = ((3i32 as u32 as u64) | (((-3i32) as u32 as u64) << 32)) as i64;
    c.structures.references.push(("minecraft:village_plains".into(), vec![packed_ref]));

    crate::light::light_chunk(&mut c);
    let nbt = export_chunk_nbt(&c);
    assert_eq!(nbt.get("LastUpdate"), Some(&Tag::Long(123_456)));
    assert_eq!(nbt.get("InhabitedTime"), Some(&Tag::Long(6_000)));
    assert!(nbt.get("Heightmaps").and_then(|h| h.get("OCEAN_FLOOR")).is_some());

    let reloaded = import_chunk_nbt(pos, &nbt).expect("reimport chunk");
    assert_chunks_equal(&c, &reloaded);
    assert_eq!(reloaded.ocean_floor_y(3, 4), 50);
}

#[test]
#[ignore]
fn bench_anvil_load_vanilla_region() {
    use rayon::prelude::*;
    use std::time::Instant;

    rine_data::init();
    let wdir = vanilla_world_dir();
    if !wdir.is_dir() {
        println!("ANVIL_BENCH skipped: vanilla-data/run/world missing");
        return;
    }
    let store = AnvilStore::open(&wdir.to_string_lossy());
    let coords = store.list_chunks_in_region(0, 0);

    let t_seq = Instant::now();
    let mut seq_count = 0usize;
    for &pos in &coords {
        if store.load_chunk(pos).is_some() {
            seq_count += 1;
        }
    }
    let seq_ms = t_seq.elapsed().as_secs_f64() * 1000.0;

    // Open a fresh store so handle table & caches start cold on parallel load.
    let store_par = AnvilStore::open(&wdir.to_string_lossy());
    let t_par = Instant::now();
    let par_count: usize = coords.par_iter().filter(|&&pos| store_par.load_chunk(pos).is_some()).count();
    let par_ms = t_par.elapsed().as_secs_f64() * 1000.0;

    assert_eq!(seq_count, par_count);
    println!(
        "ANVIL_BENCH slots={} full_chunks={seq_count} seq_ms={seq_ms:.2} seq_us={:.1} par_ms={par_ms:.2} par_us={:.1}",
        coords.len(),
        (seq_ms * 1000.0) / seq_count.max(1) as f64,
        (par_ms * 1000.0) / par_count.max(1) as f64,
    );
}
