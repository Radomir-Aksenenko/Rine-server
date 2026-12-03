use super::*;

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("rine-level-{tag}-{}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_gz_nbt(path: &Path, tag: &Tag) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut raw = Vec::new();
    tag.write_named(&mut raw, "");
    let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(&raw).unwrap();
    fs::write(path, enc.finish().unwrap()).unwrap();
}

#[test]
fn loads_real_vanilla_26_3_world_metadata() {
    let wdir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("vanilla-data")
        .join("run")
        .join("world");
    if !wdir.is_dir() {
        return;
    }
    let meta = LevelMeta::load(&wdir.to_string_lossy()).expect("expected vanilla 26.3 level metadata");
    assert!(meta.seed.is_some(), "expected seed from world_gen_settings.dat");
    assert!(meta.spawn.is_some(), "expected spawn from level.dat");
    assert!(meta.day_time.is_some(), "expected day_time from world_clocks.dat");
    assert!(meta.game_time.is_some(), "expected Time from level.dat");
    assert!(meta.weather.is_some(), "expected weather from data/minecraft/weather.dat");
    assert!(meta.border.is_some(), "expected border from dimensions/minecraft/overworld/data/minecraft/world_border.dat");
    assert!(meta.difficulty.is_some(), "expected difficulty_settings from level.dat");
    assert!(meta.game_rules.is_some(), "expected game_rules from data/minecraft/game_rules.dat");
}

#[test]
fn loads_classic_pre_26_3_level_dat_and_handles_missing_safely() {
    let missing = temp_dir("missing");
    assert!(LevelMeta::load(&missing.to_string_lossy()).is_none());

    let dir = temp_dir("classic");
    let level_tag = Tag::compound().with(
        "Data",
        Tag::compound()
            .with("SpawnX", Tag::Int(123))
            .with("SpawnY", Tag::Int(71))
            .with("SpawnZ", Tag::Int(-45))
            .with("SpawnAngle", Tag::Float(90.0))
            .with("Time", Tag::Long(5000))
            .with("DayTime", Tag::Long(12345))
            .with("GameType", Tag::Int(1))
            .with("LevelName", Tag::String("ClassicTest".into()))
            .with("WorldGenSettings", Tag::compound().with("seed", Tag::Long(-987654321))),
    );
    write_gz_nbt(&dir.join("level.dat"), &level_tag);

    let meta = LevelMeta::load(&dir.to_string_lossy()).expect("classic level.dat should load");
    assert_eq!(meta.seed, Some(-987654321));
    assert_eq!(meta.spawn, Some((123, 71, -45)));
    assert_eq!(meta.spawn_yaw, 90.0);
    assert_eq!(meta.day_time, Some(12345));
    assert_eq!(meta.game_time, Some(5000));
    assert_eq!(meta.gamemode, Some(1));
    assert_eq!(meta.level_name.as_deref(), Some("ClassicTest"));

    // Corrupt level.dat must return None cleanly.
    let corrupt = temp_dir("corrupt");
    fs::write(corrupt.join("level.dat"), b"not-valid-nbt").unwrap();
    assert!(LevelMeta::load(&corrupt.to_string_lossy()).is_none());

    let _ = fs::remove_dir_all(&missing);
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&corrupt);
}

#[test]
fn vanilla_26_3_level_and_saved_data_roundtrip_and_old_rotation() {
    let dir = temp_dir("roundtrip");
    let wdir = dir.to_string_lossy().to_string();

    let saved = LevelMeta {
        seed: Some(42424242),
        spawn: Some((12, 80, -34)),
        spawn_dimension: Some("minecraft:overworld".into()),
        spawn_yaw: 45.0,
        spawn_pitch: -10.0,
        day_time: Some(6000),
        game_time: Some(98765),
        gamemode: Some(2),
        level_name: Some("RineWorld".into()),
        allow_commands: Some(true),
        difficulty: Some(DifficultyMeta { difficulty: 3, hardcore: false, locked: true }),
        weather: Some(WeatherMeta {
            clear_weather_time: 0,
            rain_time: 1200,
            thunder_time: 600,
            raining: true,
            thundering: true,
        }),
        clock: Some(ClockMeta {
            total_ticks: 6000,
            partial_tick: 0.25,
            rate: 1.5,
            paused: true,
        }),
        border: Some(BorderMeta {
            center_x: 10.5,
            center_z: -20.5,
            damage_per_block: 0.5,
            safe_zone: 3.0,
            warning_blocks: 8,
            warning_time: 20,
            size: 500.0,
            lerp_time: 120,
            lerp_target: 250.0,
        }),
        boss_events: Some(Tag::compound().with(
            "minecraft:test_bar",
            Tag::compound()
                .with("Name", Tag::String("Boss".into()))
                .with("Value", Tag::Int(50))
                .with("Max", Tag::Int(100)),
        )),
        game_rules: Some(
            Tag::compound()
                .with("minecraft:keep_inventory", Tag::Byte(1))
                .with("minecraft:random_tick_speed", Tag::Int(7)),
        ),
        command_storage: vec![
            ("minecraft:test".into(), Tag::compound().with("k", Tag::Int(99))),
            ("custom:state".into(), Tag::compound().with("flag", Tag::Byte(1))),
        ],
        version_history: vec![5020],
    };

    saved.save_sync(&wdir).expect("first save");
    assert!(dir.join("level.dat").is_file());
    assert!(!dir.join("level.dat_old").exists());
    assert!(dir.join("data/minecraft/world_gen_settings.dat").is_file());
    assert!(dir.join("data/minecraft/world_clocks.dat").is_file());
    assert!(dir.join("data/minecraft/weather.dat").is_file());
    assert!(dir.join("data/minecraft/game_rules.dat").is_file());
    assert!(dir.join("data/minecraft/custom_boss_events.dat").is_file());
    assert!(dir.join("data/minecraft/command_storage.dat").is_file());
    assert!(dir.join("data/custom/command_storage.dat").is_file());
    assert!(dir.join("dimensions/minecraft/overworld/data/minecraft/world_border.dat").is_file());

    // Second save rotates level.dat -> level.dat_old.
    let mut updated = saved.clone();
    updated.game_time = Some(99999);
    updated.save_sync(&wdir).expect("second save");
    assert!(dir.join("level.dat_old").is_file());

    let loaded = LevelMeta::load(&wdir).expect("reload");
    assert_eq!(loaded.seed, Some(42424242));
    assert_eq!(loaded.spawn, Some((12, 80, -34)));
    assert_eq!(loaded.spawn_yaw, 45.0);
    assert_eq!(loaded.spawn_pitch, -10.0);
    assert_eq!(loaded.game_time, Some(99999));
    assert_eq!(loaded.day_time, Some(6000));
    assert_eq!(loaded.gamemode, Some(2));
    assert_eq!(loaded.level_name.as_deref(), Some("RineWorld"));
    assert_eq!(loaded.difficulty, saved.difficulty);
    assert_eq!(loaded.weather, saved.weather);
    assert_eq!(loaded.clock, saved.clock);
    assert_eq!(loaded.border, saved.border);
    assert_eq!(loaded.game_rules, saved.game_rules);
    assert_eq!(loaded.boss_events, saved.boss_events);
    assert_eq!(loaded.version_history, vec![5020, DATA_VERSION]);
    assert_eq!(loaded.command_storage.len(), 2);

    // Corrupt level.dat falls back to level.dat_old (Time = 98765).
    fs::write(dir.join("level.dat"), b"corrupt").unwrap();
    let fallback = LevelMeta::load(&wdir).expect("fallback to level.dat_old");
    assert_eq!(fallback.game_time, Some(98765));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn session_lock_writes_snowman_and_blocks_second_holder() {
    let dir = temp_dir("lock");
    let lock = SessionLock::acquire(&dir).expect("first lock");
    assert!(SessionLock::acquire(&dir).is_err(), "second lock must fail while held");
    drop(lock);
    let bytes = fs::read(dir.join("session.lock")).unwrap();
    assert_eq!(bytes, "\u{2603}".as_bytes());
    let _lock2 = SessionLock::acquire(&dir).expect("lock after drop");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn extended_saved_data_roundtrip_and_vanilla_world_load() {
    let dir = temp_dir("extended-saved-data");
    let wdir = dir.to_string_lossy().to_string();

    // 1. PrimaryLevelData with non-overworld spawn_dimension + hardcore/locked + PrimaryLevelExtras.
    let level = LevelMeta {
        seed: Some(777),
        spawn: Some((100, 50, 0)),
        spawn_dimension: Some("minecraft:the_end".into()),
        spawn_yaw: 180.0,
        spawn_pitch: 5.0,
        allow_commands: Some(false),
        difficulty: Some(DifficultyMeta { difficulty: 3, hardcore: true, locked: true }),
        ..LevelMeta::default()
    };
    level.save_sync(&wdir).expect("save level");

    // Verify world_gen_settings.dat automatically emitted all 3 vanilla dimensions.
    let auto_wgs = LevelMeta::load_world_gen_settings(&wdir).expect("auto wgs");
    assert_eq!(auto_wgs.seed, 777);
    assert!(auto_wgs.generate_structures);
    assert!(!auto_wgs.bonus_chest);
    assert!(auto_wgs.dimensions.contains_key("minecraft:overworld"));
    assert!(auto_wgs.dimensions.contains_key("minecraft:the_nether"));
    assert!(auto_wgs.dimensions.contains_key("minecraft:the_end"));

    // Verify non-overworld spawn_dimension survives LevelMeta::load.
    let reloaded_level = LevelMeta::load(&wdir).expect("reload level");
    assert_eq!(reloaded_level.spawn, Some((100, 50, 0)));
    assert_eq!(reloaded_level.spawn_dimension.as_deref(), Some("minecraft:the_end"));
    assert_eq!(reloaded_level.allow_commands, Some(false));
    assert_eq!(reloaded_level.difficulty, Some(DifficultyMeta { difficulty: 3, hardcore: true, locked: true }));

    // 2. Full WorldSavedData round-trip.
    let mut borders = BTreeMap::new();
    borders.insert(DimensionId::Overworld, BorderMeta { size: 1000.0, ..BorderMeta::default() });
    borders.insert(DimensionId::Nether, BorderMeta { center_x: 12.0, center_z: -8.0, size: 250.0, lerp_target: 250.0, ..BorderMeta::default() });
    borders.insert(DimensionId::End, BorderMeta { size: 500.0, lerp_target: 500.0, ..BorderMeta::default() });

    let mut chunk_tickets = BTreeMap::new();
    chunk_tickets.insert(
        DimensionId::Nether,
        vec![ChunkTicketMeta {
            ticket_type: "minecraft:forced".into(),
            chunk_x: 3,
            chunk_z: -4,
            level: 31,
            ticks_left: 0,
        }],
    );
    chunk_tickets.insert(
        DimensionId::Overworld,
        vec![ChunkTicketMeta {
            ticket_type: "minecraft:portal".into(),
            chunk_x: 0,
            chunk_z: 0,
            level: 30,
            ticks_left: 300,
        }],
    );

    let mut seqs = BTreeMap::new();
    seqs.insert("minecraft:blocks/fire".into(), [123456789, -987654321]);

    let mut wgs = WorldGenSettingsMeta::default_normal(888888);
    wgs.bonus_chest = true;
    wgs.generate_structures = false;

    let saved = WorldSavedData {
        primary_extras: Some(PrimaryLevelExtras {
            server_brands: vec!["vanilla".into(), "rine".into()],
            was_modded: true,
            initialized: true,
            data_packs: Some(
                Tag::compound()
                    .with("Enabled", Tag::List(vec![Tag::String("vanilla".into()), Tag::String("file/custom".into())]))
                    .with("Disabled", Tag::List(Vec::new())),
            ),
            enabled_features: vec!["minecraft:vanilla".into()],
            removed_features: Vec::new(),
        }),
        world_gen_settings: Some(wgs.clone()),
        borders: borders.clone(),
        dragon_fight: Some(EnderDragonFightMeta {
            needs_state_scanning: false,
            dragon_killed: true,
            previously_killed: true,
            respawn_stage: Some("summoning_pillars".into()),
            respawn_time: 40,
            dragon_uuid: Some([1, 2, 3, 4]),
            exit_portal_location: Some((0, 62, 0)),
            gateways: vec![0, 5, 19],
            respawn_crystals: vec![[9, 8, 7, 6]],
        }),
        chunk_tickets: chunk_tickets.clone(),
        random_sequences: Some(RandomSequencesMeta {
            salt: 42,
            include_world_seed: false,
            include_sequence_id: true,
            sequences: seqs,
        }),
        scheduled_events: Some(vec![ScheduledEventMeta {
            trigger_time: 12000,
            id: "test:timer".into(),
            callback: Tag::compound()
                .with("Type", Tag::String("function".into()))
                .with("Name", Tag::String("test:tick".into())),
        }]),
        stopwatches: Some(BTreeMap::from([("minecraft:race".into(), 12_345i64)])),
        last_map_id: Some(7),
        wandering_trader: Some(WanderingTraderMeta {
            spawn_delay: 12345,
            spawn_chance: 50,
            wandering_trader_id: Some([10, 20, 30, 40]),
        }),
        raids: BTreeMap::from([(
            DimensionId::Overworld,
            crate::saved::RaidsMeta {
                raids: vec![crate::saved::RaidMeta::new(2, (64, 70, -32), 2)],
                next_id: 2,
                tick: 400,
            },
        )]),
    };
    saved.save_sync(&wdir).expect("save extended data");

    let loaded = WorldSavedData::load(&wdir);
    assert_eq!(loaded.primary_extras, saved.primary_extras);
    assert_eq!(loaded.world_gen_settings, saved.world_gen_settings);
    assert_eq!(loaded.borders, saved.borders);
    assert_eq!(loaded.dragon_fight, saved.dragon_fight);
    assert_eq!(loaded.chunk_tickets, saved.chunk_tickets);
    assert_eq!(loaded.random_sequences, saved.random_sequences);
    assert_eq!(loaded.scheduled_events, saved.scheduled_events);
    assert_eq!(loaded.last_map_id, Some(7));
    assert_eq!(loaded.wandering_trader, saved.wandering_trader);
    assert_eq!(loaded.raids, saved.raids);

    // Verify LevelMeta::save_sync preserves PrimaryLevelExtras (WasModded, DataPacks).
    level.save_sync(&wdir).expect("re-save level.dat");
    let extras_after = LevelMeta::load_primary_extras(&wdir).expect("extras preserved");
    assert_eq!(extras_after.was_modded, true);
    assert_eq!(extras_after.data_packs, saved.primary_extras.as_ref().unwrap().data_packs);

    // 3. MapItemSavedData round-trip (data/minecraft/maps/<id>.dat).
    let mut colors = vec![0u8; 16384];
    colors[0] = 42;
    colors[16383] = 200;
    let map = MapSavedData {
        dimension: "minecraft:the_nether".into(),
        x_center: 128,
        z_center: -256,
        scale: 2,
        colors,
        tracking_position: true,
        unlimited_tracking: true,
        locked: true,
        banners: vec![MapBannerMeta {
            pos: (10, 64, -20),
            color: "red".into(),
            name: Some(Tag::String("Home".into())),
        }],
        frames: vec![MapFrameMeta {
            pos: (11, 65, -20),
            rotation: 90,
            entity_id: 55,
        }],
    };
    LevelMeta::save_map(&wdir, 7, &map).expect("save map 7");
    assert!(dir.join("data/minecraft/maps/7.dat").is_file());
    assert_eq!(LevelMeta::load_map(&wdir, 7), Some(map));

    // 4. Verify loading against real Vanilla 26.3 run/world if present.
    let vanilla_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("vanilla-data")
        .join("run")
        .join("world");
    if vanilla_dir.is_dir() {
        let vw = WorldSavedData::load(&vanilla_dir.to_string_lossy());
        assert!(vw.world_gen_settings.is_some());
        assert_eq!(vw.borders.len(), 3);
        assert!(vw.dragon_fight.is_some());
        assert!(vw.random_sequences.is_some());
        assert!(vw.scheduled_events.is_some());
        assert!(vw.wandering_trader.is_some());
    }

    let _ = fs::remove_dir_all(&dir);
}
