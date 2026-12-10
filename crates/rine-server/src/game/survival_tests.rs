use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn init() {
        rine_data::init();
    }

    fn item(name: &str) -> u32 {
        rine_data::get().items.by_name(name).unwrap_or_else(|| panic!("no item {name}")).id
    }

    fn base(food: i32, sat: f32) -> Stats {
        Stats { health: 20.0, food, saturation: sat, exhaustion: 0.0, timer: 0 }
    }

    #[test]
    fn food_values_parse() {
        init();
        let b = food_of(item("minecraft:bread")).expect("bread is food");
        assert_eq!(b.nutrition, 5);
        assert!((b.saturation - 6.0).abs() < 1e-4);
        assert!(!b.always);
        let c = food_of(item("minecraft:cooked_beef")).expect("cooked beef is food");
        assert_eq!(c.nutrition, 8);
        assert!((c.saturation - 12.8).abs() < 1e-4);
        let a = food_of(item("minecraft:apple")).expect("apple is food");
        assert_eq!(a.nutrition, 4);
        assert!((a.saturation - 2.4).abs() < 1e-4);
        let g = food_of(item("minecraft:golden_apple")).expect("golden apple is food");
        assert!(g.always);
        assert!(food_of(item("minecraft:stone")).is_none());
        assert_eq!(eat_ticks(item("minecraft:bread")), 32);
        assert_eq!(eat_ticks(item("minecraft:dried_kelp")), 16);
    }

    #[test]
    fn exhaustion_spends_saturation_then_food() {
        let mut s = base(20, 5.0);
        add_exhaustion(&mut s, 4.5);
        food_tick(&mut s);
        assert!((s.exhaustion - 0.5).abs() < 1e-5);
        assert!((s.saturation - 4.0).abs() < 1e-5);
        assert_eq!(s.food, 20);

        let mut s = base(10, 0.0);
        add_exhaustion(&mut s, 4.5);
        food_tick(&mut s);
        assert_eq!(s.food, 9);
        assert!((s.exhaustion - 0.5).abs() < 1e-5);
    }

    #[test]
    fn exhaustion_is_capped() {
        let mut s = base(20, 5.0);
        add_exhaustion(&mut s, 100.0);
        assert_eq!(s.exhaustion, EXHAUSTION_CAP);
    }

    #[test]
    fn saturated_regen_every_ten_ticks() {
        let mut s = Stats { health: 10.0, food: 20, saturation: 5.0, exhaustion: 0.0, timer: 0 };
        for _ in 0..9 {
            food_tick(&mut s);
        }
        assert_eq!(s.health, 10.0);
        food_tick(&mut s);
        assert!((s.health - (10.0 + 5.0 / 6.0)).abs() < 1e-4);
        assert!((s.exhaustion - 5.0).abs() < 1e-4);
        assert_eq!(s.timer, 0);
    }

    #[test]
    fn unsaturated_regen_every_eighty_ticks_at_food_18() {
        let mut s = Stats { health: 10.0, food: 18, saturation: 0.0, exhaustion: 0.0, timer: 0 };
        for _ in 0..79 {
            food_tick(&mut s);
        }
        assert_eq!(s.health, 10.0);
        food_tick(&mut s);
        assert_eq!(s.health, 11.0);
        assert!((s.exhaustion - EXHAUSTION_HEAL).abs() < 1e-5);
    }

    #[test]
    fn no_regen_below_food_18() {
        let mut s = Stats { health: 10.0, food: 17, saturation: 0.0, exhaustion: 0.0, timer: 0 };
        for _ in 0..200 {
            food_tick(&mut s);
        }
        assert_eq!(s.health, 10.0);
    }

    #[test]
    fn starvation_stops_at_one_hp_on_normal() {
        let mut s = Stats { health: 3.0, food: 0, saturation: 0.0, exhaustion: 0.0, timer: 0 };
        let mut hits = 0;
        for _ in 0..240 {
            if food_tick(&mut s).starve {
                hits += 1;
                s.health -= 1.0;
            }
        }
        assert_eq!(hits, 2);
        assert_eq!(s.health, 1.0);
    }

    #[test]
    fn starvation_timer_is_eighty_ticks() {
        let mut s = Stats { health: 10.0, food: 0, saturation: 0.0, exhaustion: 0.0, timer: 0 };
        for _ in 0..79 {
            assert!(!food_tick(&mut s).starve);
        }
        assert!(food_tick(&mut s).starve);
    }

    #[test]
    fn eating_clamps_food_and_saturation() {
        let mut s = Stats { health: 20.0, food: 15, saturation: 2.0, exhaustion: 0.0, timer: 0 };
        apply_food(&mut s, 5, 6.0);
        assert_eq!(s.food, 20);
        assert!((s.saturation - 8.0).abs() < 1e-5);

        let mut s = Stats { health: 20.0, food: 19, saturation: 10.0, exhaustion: 0.0, timer: 0 };
        apply_food(&mut s, 8, 12.8);
        assert_eq!(s.food, 20);
        assert!((s.saturation - 20.0).abs() < 1e-5);
    }

    #[test]
    fn movement_and_jump_exhaustion_amounts() {
        assert!((move_exhaustion(true, false, false, 1.0, 1.0) - 0.1).abs() < 1e-6);
        assert_eq!(move_exhaustion(false, false, false, 1.0, 1.0), 0.0);
        assert!((move_exhaustion(false, false, true, 2.0, 2.0) - 0.02).abs() < 1e-6);
        assert!((move_exhaustion(false, true, true, 1.0, 3.0) - 0.03).abs() < 1e-6);
        assert!((jump_exhaustion(false) - 0.05).abs() < 1e-6);
        assert!((jump_exhaustion(true) - 0.2).abs() < 1e-6);
    }

    #[test]
    fn drowning_cycle() {
        let mut air = MAX_AIR;
        let mut hits = 0;
        for _ in 0..(MAX_AIR + 20 * 3) {
            if air_tick(&mut air, true) {
                hits += 1;
            }
        }
        assert_eq!(hits, 3);
        assert_eq!(air, 0);
    }

    #[test]
    fn air_recovers_out_of_water() {
        let mut air = 0;
        for _ in 0..100 {
            assert!(!air_tick(&mut air, false));
        }
        assert_eq!(air, MAX_AIR);
    }

    #[test]
    fn exposure_damage_every_ten_ticks() {
        let mut cd = 0;
        let mut times = Vec::new();
        for t in 0..25 {
            if env_tick(&mut cd, true) {
                times.push(t);
            }
        }
        assert_eq!(times, vec![0, 10, 20]);
        assert!(!env_tick(&mut cd, false));
        assert!(env_tick(&mut cd, true));
    }

    #[test]
    fn survival_lut_parity() {
        rine_data::init();
        let d = rine_data::get();
        let lut = survival_lut();
        let ladder = d.blocks.default_state("minecraft:ladder");
        assert_ne!(lut.flags[ladder as usize] & F_CLIMBABLE, 0);
        let honey = d.blocks.default_state("minecraft:honey_block");
        assert_ne!(lut.flags[honey as usize] & F_HONEY, 0);
        assert_eq!(lut.land[honey as usize], LandKind::Honey);
        assert_eq!(lut.land[d.blocks.default_state("minecraft:hay_block") as usize], LandKind::Hay);
        assert_eq!(lut.land[d.blocks.default_state("minecraft:slime_block") as usize], LandKind::Slime);
        assert_eq!(lut.land[d.blocks.default_state("minecraft:powder_snow") as usize], LandKind::PowderSnow);
        assert_eq!(lut.land[d.blocks.default_state("minecraft:red_bed") as usize], LandKind::HalfFall);
        let kelp = d.items.by_name("dried_kelp").unwrap().id;
        assert_eq!(eat_ticks(kelp), 16);
        let apple = d.items.by_name("apple").unwrap().id;
        assert_eq!(eat_ticks(apple), 32);
        assert_eq!(food_of(apple).map(|f| f.nutrition), Some(4));
    }

    #[ignore]
    #[test]
    fn bench_survival_probe_1000() {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-surv-bench-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let cfg = crate::config::Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            vanilla_vegetation: false,
            generate_structures: false,
            view_distance: 2,
            ..crate::config::Config::default()
        };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = std::sync::Arc::new(crate::net::Shared {
            config: cfg,
            online: std::sync::atomic::AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        let mut g = Game::new(shared, new_rx, wake_rx, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
        let cp = rine_world::ChunkPos::new(0, 0);
        g.world.request(cp);
        while !g.world.chunks.contains_key(&cp) {
            let t = g.tick;
            g.world.collect_loaded(t);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let pos = [8.5, 65.0, 8.5];
        let eye = [8.5, 66.62, 8.5];
        let t0 = std::time::Instant::now();
        let mut hits = 0usize;
        for _ in 0..200 {
            for _ in 0..1000 {
                let pr = Probe::at(&g, rine_world::DimensionId::Overworld, pos, eye);
                if pr.feet_in_water || pr.feet_climbable {
                    hits += 1;
                }
            }
        }
        let dt = t0.elapsed();
        println!("survival Probe::at x1000 x200 ticks: {dt:?} (hits={hits})");
    }
}

#[cfg(test)]
mod fall_tests {
    use super::*;

    #[test]
    fn fall_damage_starts_past_three_blocks() {
        assert!(fall_damage(2.0, 1.0) <= 0);
        assert_eq!(fall_damage(3.0, 1.0), 0);
        assert_eq!(fall_damage(4.0, 1.0), 1);
        assert_eq!(fall_damage(5.5, 1.0), 2);
        assert_eq!(fall_damage(10.0, 0.2), 1);
        assert_eq!(fall_damage(20.0, 0.0), 0);
    }

    #[test]
    fn climbable_blocks_and_sound_names_resolve() {
        rine_data::init();
        assert!(climbable("minecraft:ladder"));
        assert!(!climbable("minecraft:stone"));
        let reg = &rine_data::get().registries;
        for name in [EAT_SOUND, BURP_SOUND, SMALL_FALL, BIG_FALL, HONEY_SLIDE] {
            assert!(reg.id("minecraft:sound_event", name).is_some(), "missing sound {name}");
        }
    }
}

#[cfg(test)]
mod pose_and_hazard_tests {
    use super::*;
    use crate::game::player::{
        POSE_CROUCHING, POSE_FALL_FLYING, POSE_SLEEPING, POSE_SPIN_ATTACK, POSE_STANDING, POSE_SWIMMING, pose_eye_height,
        pose_height,
    };

    fn test_game_with_player(pos: [f64; 3]) -> (Game, usize) {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-pose-hz-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let cfg = crate::config::Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            vanilla_vegetation: false,
            generate_structures: false,
            view_distance: 2,
            ..crate::config::Config::default()
        };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = std::sync::Arc::new(crate::net::Shared {
            config: cfg,
            online: std::sync::atomic::AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        let mut g = Game::new(shared, new_rx, wake_rx, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
        let cp = rine_world::ChunkPos::new((pos[0].floor() as i32) >> 4, (pos[2].floor() as i32) >> 4);
        let mut chunk = rine_world::Chunk::new(cp);
        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        for lx in 0..16 {
            for lz in 0..16 {
                chunk.set(lx, 63, lz, stone);
            }
        }
        g.world.chunks.insert(
            cp,
            crate::game::world::ChunkSlot {
                chunk: Box::new(chunk),
                frame: None,
                forget_frame: None,
                viewers: Vec::new(),
                idle_since: 0,
                uid: 1,
            },
        );
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let (out_tx, _out_rx) = tokio::sync::mpsc::unbounded_channel();
        let np = crate::net::NewPlayer {
            name: "Tester".into(),
            uuid: uuid::Uuid::new_v4(),
            properties: Vec::new(),
            info: crate::net::ClientInfo::default(),
            inbound: in_rx,
            outbound: out_tx,
            alive: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            backlog: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            addr: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
            saved: None,
        };
        let eid = g.alloc_eid();
        let mut p = crate::game::player::Player::new(np, 0, eid, pos, 0, 8);
        p.on_ground = true;
        p.client_loaded = true;
        p.client_loaded_timeout = 0;
        g.by_eid.insert(eid, 0);
        g.players.push(Some(p));
        (g, 0)
    }

    #[test]
    fn pose_dimensions_and_ceiling_fit_match_vanilla() {
        rine_data::init();
        assert_eq!((pose_height(POSE_STANDING), pose_eye_height(POSE_STANDING)), (1.8, 1.62));
        assert_eq!((pose_height(POSE_CROUCHING), pose_eye_height(POSE_CROUCHING)), (1.5, 1.27));
        assert_eq!((pose_height(POSE_SWIMMING), pose_eye_height(POSE_SWIMMING)), (0.6, 0.4));
        assert_eq!((pose_height(POSE_FALL_FLYING), pose_eye_height(POSE_FALL_FLYING)), (0.6, 0.4));
        assert_eq!((pose_height(POSE_SPIN_ATTACK), pose_eye_height(POSE_SPIN_ATTACK)), (0.6, 0.4));
        assert_eq!((pose_height(POSE_SLEEPING), pose_eye_height(POSE_SLEEPING)), (0.2, 0.2));

        let (mut g, _slot) = test_game_with_player([8.5, 64.0, 8.5]);
        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        assert_eq!(compute_player_pose(&g.world, [8.5, 64.0, 8.5], POSE_STANDING, POSE_STANDING, false), POSE_STANDING);
        g.world.set_block(rine_protocol::BlockPos::new(8, 66, 8), stone);
        assert_eq!(compute_player_pose(&g.world, [8.5, 64.3, 8.5], POSE_STANDING, POSE_STANDING, false), POSE_CROUCHING);
        g.world.set_block(rine_protocol::BlockPos::new(8, 65, 8), stone);
        assert_eq!(compute_player_pose(&g.world, [8.5, 64.0, 8.5], POSE_STANDING, POSE_STANDING, false), POSE_SWIMMING);
        assert_eq!(compute_player_pose(&g.world, [8.5, 64.0, 8.5], POSE_STANDING, POSE_STANDING, true), POSE_STANDING);
    }

    #[test]
    fn swimming_pose_and_eye_height_in_water() {
        let (mut g, slot) = test_game_with_player([8.5, 64.0, 8.5]);
        let water = rine_data::get().blocks.default_state("minecraft:water");
        g.world.set_block(rine_protocol::BlockPos::new(8, 64, 8), water);
        g.world.set_block(rine_protocol::BlockPos::new(8, 65, 8), water);
        g.player(slot).unwrap().sprinting = true;
        tick(&mut g);
        let p = g.player(slot).unwrap();
        assert!(p.swimming, "sprinting underwater must set swimming flag");
        assert_eq!(p.pose, POSE_SWIMMING);
        assert!((p.eye()[1] - 64.4).abs() < 1e-6);
        p.sprinting = false;
        tick(&mut g);
        let p = g.player(slot).unwrap();
        assert!(!p.swimming);
        assert_eq!(p.pose, POSE_STANDING);
        assert!((p.eye()[1] - 65.62).abs() < 1e-6);
    }

    #[test]
    fn powder_snow_freezing_frost_slow_leather_immunity_and_fire_melt() {
        let mut frozen = 0;
        for _ in 0..150 {
            freeze_tick(&mut frozen, true, true, false);
        }
        assert_eq!(frozen, TICKS_REQUIRED_TO_FREEZE);
        freeze_tick(&mut frozen, false, true, false);
        assert_eq!(frozen, 138);
        freeze_tick(&mut frozen, true, true, true);
        assert_eq!(frozen, 0);

        let (mut g, slot) = test_game_with_player([8.5, 64.0, 8.5]);
        let snow = rine_data::get().blocks.default_state("minecraft:powder_snow");
        g.world.set_block(rine_protocol::BlockPos::new(8, 64, 8), snow);
        let eid = g.player(slot).unwrap().eid;
        let base_speed = g.cs.effect.attr_value(eid, crate::game::cmd::commands::effect::ATTR_MOVEMENT_SPEED);
        g.tick = 1;
        for _ in 0..140 {
            tick(&mut g);
            g.tick += 1;
        }
        assert_eq!(g.player(slot).unwrap().ticks_frozen, 140);
        let frosted_speed = g.cs.effect.attr_value(eid, crate::game::cmd::commands::effect::ATTR_MOVEMENT_SPEED);
        assert!((frosted_speed - (base_speed - 0.05)).abs() < 1e-6, "expected -0.05 frost slow, got {frosted_speed}");
        let hp_before = g.player(slot).unwrap().health;
        g.tick = 160;
        tick(&mut g);
        assert_eq!(g.player(slot).unwrap().health, hp_before - 1.0);

        let boots = rine_data::get().items.by_name("leather_boots").unwrap().id;
        g.player(slot).unwrap().inv.slots[8] = Stack::new(boots, 1);
        g.tick = 161;
        tick(&mut g);
        assert_eq!(g.player(slot).unwrap().ticks_frozen, 138);

        g.player(slot).unwrap().inv.slots[8] = Stack::EMPTY;
        g.player(slot).unwrap().fire_ticks = 60;
        g.tick = 162;
        tick(&mut g);
        assert_eq!(g.player(slot).unwrap().fire_ticks, 0);
        assert_eq!(g.world.get_block(8, 64, 8), 0, "burning player must melt powder snow");
    }

    #[test]
    fn suffocation_wither_rose_respiration_and_stalagmite() {
        let (mut g, slot) = test_game_with_player([8.5, 64.0, 8.5]);
        let d = rine_data::get();
        let lut = survival_lut();
        let stone = d.blocks.default_state("minecraft:stone");
        let glass = d.blocks.default_state("minecraft:glass");
        let leaves = d.blocks.default_state("minecraft:oak_leaves");
        let soul_sand = d.blocks.default_state("minecraft:soul_sand");
        let wither_rose = d.blocks.default_state("minecraft:wither_rose");
        let bubble = d.blocks.default_state("minecraft:bubble_column");

        assert_ne!(lut.flags[stone as usize] & F_SUFFOCATING, 0);
        assert_ne!(lut.flags[soul_sand as usize] & F_SUFFOCATING, 0);
        assert_eq!(lut.flags[glass as usize] & F_SUFFOCATING, 0);
        assert_eq!(lut.flags[leaves as usize] & F_SUFFOCATING, 0);
        assert_ne!(lut.flags[wither_rose as usize] & F_WITHER_ROSE, 0);
        assert_ne!(lut.flags[bubble as usize] & F_BUBBLE_COLUMN, 0);

        g.world.set_block(rine_protocol::BlockPos::new(8, 65, 8), glass);
        assert!(!is_in_wall(&g.world, [8.5, 65.62, 8.5]));
        let hp0 = g.player(slot).unwrap().health;
        tick(&mut g);
        assert_eq!(g.player(slot).unwrap().health, hp0);

        g.world.set_block(rine_protocol::BlockPos::new(8, 65, 8), stone);
        assert!(is_in_wall(&g.world, [8.5, 65.62, 8.5]));
        tick(&mut g);
        assert_eq!(g.player(slot).unwrap().pose, POSE_SWIMMING);
        assert_eq!(g.player(slot).unwrap().health, hp0);

        g.world.set_block(rine_protocol::BlockPos::new(8, 64, 8), stone);
        assert!(is_in_wall(&g.world, [8.5, 64.4, 8.5]));
        tick(&mut g);
        assert_eq!(g.player(slot).unwrap().health, hp0 - 1.0);

        g.world.set_block(rine_protocol::BlockPos::new(8, 65, 8), 0);
        g.world.set_block(rine_protocol::BlockPos::new(8, 64, 8), wither_rose);
        tick(&mut g);
        let eid = g.player(slot).unwrap().eid;
        assert!(
            g.cs.effect.active_effects(eid).iter().any(|e| e.id == "minecraft:wither" && e.dur == 40),
            "standing in wither_rose must apply Wither for 40 ticks"
        );

        let mut air = 100;
        assert!(!air_tick_with(&mut air, true, 3.0, 0.5));
        assert_eq!(air, 100, "rand 0.5 >= 1/(3+1) must preserve air");
        assert!(!air_tick_with(&mut air, true, 3.0, 0.1));
        assert_eq!(air, 99, "rand 0.1 < 1/(3+1) must consume air");

        let drip = d.blocks.default_state("minecraft:pointed_dripstone");
        let stalagmite = d.blocks.with_prop(d.blocks.with_prop(drip, "vertical_direction", "up").unwrap(), "thickness", "tip").unwrap();
        assert_eq!(lut.land[stalagmite as usize], LandKind::Stalagmite);
        g.world.set_block(rine_protocol::BlockPos::new(8, 64, 8), 0);
        g.world.set_block(rine_protocol::BlockPos::new(8, 63, 8), stalagmite);
        g.player(slot).unwrap().hurt_cooldown = 0;
        g.player(slot).unwrap().health = 20.0;
        g.player(slot).unwrap().fall_distance = 4.0;
        check_fall(&mut g, slot, 0.0, true);
        assert_eq!(g.player(slot).unwrap().health, 13.0, "4-block fall onto stalagmite must deal 7 damage");
    }

    #[test]
    fn player_and_mob_block_physics_end_to_end() {
        let (mut g, slot) = test_game_with_player([8.5, 64.0, 8.5]);
        let d = rine_data::get();
        let lut = survival_lut();
        let farmland = d.blocks.default_state("minecraft:farmland");
        let dirt = d.blocks.default_state("minecraft:dirt");
        let slime = d.blocks.default_state("minecraft:slime_block");
        let hay = d.blocks.default_state("minecraft:hay_block");
        let straw_bed = d.blocks.default_state("minecraft:straw_bed");
        assert_eq!(lut.land[farmland as usize], LandKind::Farmland);
        assert_eq!(lut.land[straw_bed as usize], LandKind::Normal);

        // 1. Player landing on farmland with fall >= 1.5 guarantees trample (rand_f32 < fall - 0.5)
        let fp = rine_protocol::BlockPos::new(8, 63, 8);
        g.world.set_block(fp, farmland);
        g.player(slot).unwrap().pos = [8.5, 64.0, 8.5];
        g.player(slot).unwrap().on_ground = false;
        g.player(slot).unwrap().fall_distance = 2.0;
        check_fall(&mut g, slot, 0.0, true);
        assert_eq!(g.world.get_block(8, 63, 8), dirt, "player fall onto farmland must trample it to dirt");

        // 2. Mob falling onto slime_block bounces with 0 fall damage
        let z_ty = d.entities.id("zombie").unwrap() as u16;
        g.world.set_block(rine_protocol::BlockPos::new(2, 63, 2), slime);
        let z_slime = crate::game::entity::spawn_mob(&mut g, z_ty, [2.5, 68.0, 2.5]);
        if let Some(si) = g.entities.slot_of(z_slime) {
            g.entities.list[si].vel = [0.0, -0.5, 0.0];
            if let crate::game::entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
                m.no_ai = true;
            }
        }
        // 3. Mob falling onto hay_block takes 0.2x fall damage
        g.world.set_block(rine_protocol::BlockPos::new(5, 63, 2), hay);
        let z_hay = crate::game::entity::spawn_mob(&mut g, z_ty, [5.5, 74.0, 2.5]);
        if let Some(si) = g.entities.slot_of(z_hay) {
            if let crate::game::entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
                m.no_ai = true;
            }
        }
        // 4. Mob falling onto farmland tramples it to dirt
        g.world.set_block(rine_protocol::BlockPos::new(11, 63, 2), farmland);
        let z_farm = crate::game::entity::spawn_mob(&mut g, z_ty, [11.5, 67.0, 2.5]);
        if let Some(si) = g.entities.slot_of(z_farm) {
            if let crate::game::entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
                m.no_ai = true;
            }
        }

        let mut slime_bounced = false;
        for _ in 0..35 {
            g.tick += 1;
            crate::game::entity::tick(&mut g);
            if let Some(e) = g.entities.get(z_slime) {
                if e.vel[1] > 0.25 {
                    slime_bounced = true;
                }
            }
        }
        assert!(slime_bounced, "mob landing on slime_block must bounce upward");
        let slime_hp = match &g.entities.get(z_slime).unwrap().kind {
            crate::game::entity::Kind::Mob(m) => m.health,
            _ => 0.0,
        };
        assert_eq!(slime_hp, 20.0, "mob landing on slime_block must take 0 fall damage");
        let hay_hp = match &g.entities.get(z_hay).unwrap().kind {
            crate::game::entity::Kind::Mob(m) => m.health,
            _ => 0.0,
        };
        assert!(hay_hp > 15.0 && hay_hp < 20.0, "10-block fall onto hay_block must take 0.2x damage (~2), got hp={hay_hp}");
        assert_eq!(g.world.get_block(11, 63, 2), dirt, "mob falling onto farmland must trample it to dirt");
    }
}

mod combat_batch1_tests {
    use super::super::*;
    use crate::game::player::POSE_STANDING;
    use rine_protocol::BlockPos;
    use rine_world::{Chunk, ChunkPos, DimensionId};

    fn make_game(pos: [f64; 3], dim: DimensionId) -> (Game, usize) {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!(
            "rine-combat-b1-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let _ = std::fs::create_dir_all(&dir);
        let cfg = crate::config::Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            vanilla_vegetation: false,
            generate_structures: false,
            view_distance: 2,
            ..crate::config::Config::default()
        };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = std::sync::Arc::new(crate::net::Shared {
            config: cfg,
            online: std::sync::atomic::AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        let mut g = Game::new(shared, new_rx, wake_rx, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
        let cp = ChunkPos::new((pos[0].floor() as i32) >> 4, (pos[2].floor() as i32) >> 4);
        let mut chunk = Chunk::new_for(cp, dim);
        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        for lx in 0..16 {
            for lz in 0..16 {
                chunk.set(lx, 63, lz, stone);
            }
        }
        g.dim_world_mut(dim).chunks.insert(
            cp,
            crate::game::world::ChunkSlot {
                chunk: Box::new(chunk),
                frame: None,
                forget_frame: None,
                viewers: Vec::new(),
                idle_since: 0,
                uid: 1,
            },
        );
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let (out_tx, _out_rx) = tokio::sync::mpsc::unbounded_channel();
        let np = crate::net::NewPlayer {
            name: "CombatTester".into(),
            uuid: uuid::Uuid::new_v4(),
            properties: Vec::new(),
            info: crate::net::ClientInfo::default(),
            inbound: in_rx,
            outbound: out_tx,
            alive: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            backlog: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            addr: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
            saved: None,
        };
        let eid = g.alloc_eid();
        let mut p = crate::game::player::Player::new(np, 0, eid, pos, 0, 8);
        p.dim = dim;
        p.on_ground = true;
        p.client_loaded = true;
        p.client_loaded_timeout = 0;
        g.by_eid.insert(eid, 0);
        g.players.push(Some(p));
        (g, 0)
    }

    #[test]
    fn void_y_per_dimension_and_end_void_triggers_at_minus_65() {
        assert_eq!(void_y(DimensionId::Overworld), -128.0);
        assert_eq!(void_y(DimensionId::Nether), -64.0);
        assert_eq!(void_y(DimensionId::End), -64.0);

        let (mut g, slot) = make_game([8.5, -65.0, 8.5], DimensionId::End);
        let hp0 = g.player(slot).unwrap().health;
        tick(&mut g);
        assert_eq!(
            g.player(slot).unwrap().health,
            hp0 - ENV_DAMAGE,
            "End void must start at y < -64"
        );

        // At y = -65 in Overworld, no void damage yet (threshold is -128).
        let (mut g_ow, slot_ow) = make_game([8.5, -65.0, 8.5], DimensionId::Overworld);
        tick(&mut g_ow);
        assert_eq!(g_ow.player(slot_ow).unwrap().health, 20.0);
    }

    #[test]
    fn crit_terrain_ok_in_checks_actual_dimension() {
        let (mut g, _slot) = make_game([8.5, 64.0, 8.5], DimensionId::Nether);
        let water = rine_data::get().blocks.default_state("minecraft:water");
        g.dim_world_mut(DimensionId::Nether)
            .set_block(BlockPos::new(8, 64, 8), water);
        assert!(
            !crit_terrain_ok_in(&g, DimensionId::Nether, [8.5, 64.0, 8.5], [8.5, 65.62, 8.5]),
            "water in Nether must prevent critical hits in Nether"
        );
        assert!(
            crit_terrain_ok_in(&g, DimensionId::Overworld, [8.5, 64.0, 8.5], [8.5, 65.62, 8.5]),
            "Overworld air at same XYZ remains crit-eligible"
        );
    }

    #[test]
    fn fall_distance_resets_in_cobweb_berry_bush_powder_snow_and_cave_vines() {
        let (mut g, slot) = make_game([8.5, 64.0, 8.5], DimensionId::Overworld);
        let d = rine_data::get();
        assert!(climbable("minecraft:cave_vines"));
        assert!(climbable("minecraft:cave_vines_plant"));

        for block_name in [
            "minecraft:cobweb",
            "minecraft:sweet_berry_bush",
            "minecraft:powder_snow",
            "minecraft:cave_vines",
            "minecraft:cave_vines_plant",
        ] {
            let st = d.blocks.default_state(block_name);
            g.world.set_block(BlockPos::new(8, 64, 8), st);
            g.player(slot).unwrap().fall_distance = 12.0;
            tick(&mut g);
            assert_eq!(
                g.player(slot).unwrap().fall_distance,
                0.0,
                "fall_distance must reset inside {block_name}"
            );
        }
    }

    #[test]
    fn elytra_wear_respects_unbreaking() {
        let (mut g, slot) = make_game([8.5, 100.0, 8.5], DimensionId::Overworld);
        let elytra_id = rine_data::get().items.by_name("elytra").unwrap().id;
        let c = crate::components::ids();
        let mut patch = crate::components::ComponentPatch::default();
        patch.set_nbt(
            c.enchantments,
            rine_protocol::nbt::Tag::compound().with("minecraft:unbreaking", rine_protocol::nbt::Tag::Int(3)),
        );
        let elytra = Stack::with_patch(elytra_id, 1, 0, Some(patch));
        let p = g.player(slot).unwrap();
        p.inv.slots[crate::item_use::SLOT_CHEST] = elytra;
        p.on_ground = false;
        p.fall_flying = true;
        // Glide for 2000 ticks -> 100 wear attempts; Unbreaking III averages ~25 damage instead of 100.
        for t in 1..=2000u64 {
            g.tick = t;
            tick(&mut g);
        }
        let dmg = g.player(slot).unwrap().inv.slots[crate::item_use::SLOT_CHEST].damage;
        assert!(dmg < 55, "Unbreaking III elytra must take ~25% wear over 100 checks, got {dmg}");
        assert!(dmg > 5, "Unbreaking III elytra must still wear occasionally, got {dmg}");
    }

    #[test]
    fn riptide_rain_check_respects_roof_and_dimension() {
        let (mut g, _slot) = make_game([8.5, 64.0, 8.5], DimensionId::Overworld);
        g.cs.world.weather.raining = true;
        let cp = ChunkPos::new(0, 0);
        // Default biome 0 (badlands) has no precipitation -> never raining
        assert!(
            !is_in_rain(&g, DimensionId::Overworld, [8.5, 64.0, 8.5], POSE_STANDING),
            "dry biome (badlands) must not count as raining"
        );
        // Switch chunk biome to plains -> open sky rains!
        let plains = rine_data::get()
            .registries
            .id("minecraft:worldgen/biome", "minecraft:plains")
            .unwrap() as u8;
        if let Some(cs) = g.world.chunks.get_mut(&cp) {
            cs.chunk.fill_biome(plains);
            cs.chunk.recalc_heightmaps();
        }
        assert!(is_in_rain(&g, DimensionId::Overworld, [8.5, 64.0, 8.5], POSE_STANDING));
        // Roof overhead blocks rain
        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        g.world.set_block(BlockPos::new(8, 70, 8), stone);
        assert!(
            !is_in_rain(&g, DimensionId::Overworld, [8.5, 64.0, 8.5], POSE_STANDING),
            "roof overhead must block Riptide rain check"
        );
        // Nether has no skylight -> never raining
        assert!(
            !is_in_rain(&g, DimensionId::Nether, [8.5, 64.0, 8.5], POSE_STANDING),
            "Nether must never count as raining"
        );
    }

    #[test]
    fn turtle_helmet_grants_water_breathing_out_of_water_and_decays_underwater() {
        let (mut g, slot) = make_game([8.5, 64.0, 8.5], DimensionId::Overworld);
        let th_id = rine_data::get().items.by_name("turtle_helmet").unwrap().id;
        g.player(slot).unwrap().inv.slots[crate::item_use::SLOT_HEAD] = Stack::new(th_id, 1);
        let eid = g.player(slot).unwrap().eid;

        tick(&mut g);
        let wb = g
            .cs
            .effect
            .active_effects(eid)
            .iter()
            .find(|e| e.id == "minecraft:water_breathing")
            .cloned();
        assert!(wb.is_some(), "turtle_helmet on land must apply water_breathing");
        assert_eq!(wb.unwrap().dur, 200);

        // Submerge eyes in water: turtle_helmet stops refreshing so duration decays via effect::tick.
        let water = rine_data::get().blocks.default_state("minecraft:water");
        g.world.set_block(BlockPos::new(8, 65, 8), water);
        crate::game::cmd::commands::effect::tick(&mut g);
        tick(&mut g);
        let wb_under = g
            .cs
            .effect
            .active_effects(eid)
            .iter()
            .find(|e| e.id == "minecraft:water_breathing")
            .cloned()
            .unwrap();
        assert_eq!(wb_under.dur, 199, "underwater eyes must stop refreshing turtle_helmet water_breathing");
    }

    #[test]
    fn difficulty_hunger_starvation_and_peaceful_regen() {
        // Peaceful: exhaustion does NOT drop food; health/food/saturation regenerate.
        let mut sp = Stats { health: 10.0, food: 10, saturation: 0.0, exhaustion: 5.0, timer: 0 };
        food_tick_difficulty(&mut sp, 20.0, true, 0);
        assert_eq!(sp.food, 10, "Peaceful must not drop food on exhaustion");
        peaceful_regen_tick(&mut sp, 20.0, true, 0, 20);
        assert_eq!(sp.health, 11.0, "Peaceful must regen +1 HP every 20 ticks");
        assert_eq!(sp.food, 11, "Peaceful must regen +1 food every 10 ticks");
        assert_eq!(sp.saturation, 1.0, "Peaceful must regen +1 saturation every 20 ticks");

        // Easy: starvation stops at 10.0 HP
        let mut se = Stats { health: 12.0, food: 0, saturation: 0.0, exhaustion: 0.0, timer: 0 };
        let mut easy_hits = 0;
        for _ in 0..320 {
            if food_tick_difficulty(&mut se, 20.0, true, 1).starve {
                easy_hits += 1;
                se.health -= 1.0;
            }
        }
        assert_eq!(easy_hits, 2);
        assert_eq!(se.health, 10.0, "Easy starvation must stop at 10 HP");

        // Hard: starvation kills down to 0 HP
        let mut sh = Stats { health: 2.0, food: 0, saturation: 0.0, exhaustion: 0.0, timer: 0 };
        let mut hard_hits = 0;
        for _ in 0..160 {
            if food_tick_difficulty(&mut sh, 20.0, true, 3).starve {
                hard_hits += 1;
                sh.health -= 1.0;
            }
        }
        assert_eq!(hard_hits, 2);
        assert_eq!(sh.health, 0.0, "Hard starvation must kill player at 0 HP");
    }

    #[test]
    fn player_cramming_triggers_at_max_entity_cramming() {
        let (mut g, slot) = make_game([8.5, 64.0, 8.5], DimensionId::Overworld);
        let z_ty = rine_data::get().entities.id("zombie").unwrap() as u16;
        for _ in 0..25 {
            crate::game::entity::spawn_mob(&mut g, z_ty, [8.5, 64.0, 8.5]);
        }
        let hp0 = g.player(slot).unwrap().health;
        // Run enough ticks that random.nextInt(4) == 0 triggers at least once
        for t in 1..=30u64 {
            g.tick = t;
            g.player(slot).unwrap().hurt_cooldown = 0;
            tick(&mut g);
            if g.player(slot).unwrap().health < hp0 {
                break;
            }
        }
        assert_eq!(
            g.player(slot).unwrap().health,
            hp0 - 6.0,
            "25 overlapping mobs must deal 6.0 cramming damage"
        );
    }

    #[test]
    fn piercing_arrow_bypasses_shield_end_to_end() {
        let (mut g, slot) = make_game([8.5, 64.0, 8.5], DimensionId::Overworld);
        let shield_id = rine_data::get().items.by_name("shield").unwrap().id;
        let p = g.player(slot).unwrap();
        p.yaw = 0.0; // facing +Z
        p.inv.slots[36] = Stack::new(shield_id, 1);
        p.held = 0;
        let eid = p.eid;
        g.tick = 10;
        use_item(&mut g, slot, 0, 0);
        g.tick = 20;
        assert!(is_blocking(slot, eid, g.tick).is_some(), "player must be actively blocking");

        // 1. Normal arrow from +Z is blocked by raised shield.
        let normal_eid = crate::game::entity::spawn_arrow(&mut g, 999, [8.5, 65.0, 9.6], [0.0, 0.0, -2.0], 4.0, 0, false);
        crate::game::entity::tick(&mut g);
        assert_eq!(g.player(slot).unwrap().health, 20.0, "normal arrow must be blocked by shield");
        assert!(g.entities.get(normal_eid).is_none());

        // 2. Piercing I arrow from the exact same trajectory bypasses shield end-to-end.
        g.tick = 25;
        let pierce_eid = crate::game::entity::spawn_arrow(&mut g, 999, [8.5, 65.0, 9.6], [0.0, 0.0, -2.0], 4.0, 0, false);
        crate::game::projectile::register_arrow_meta(
            pierce_eid,
            crate::game::projectile::ArrowMeta { piercing: 1, ..Default::default() },
        );
        crate::game::entity::tick(&mut g);
        assert!(
            g.player(slot).unwrap().health < 20.0,
            "Piercing arrow must bypass shield end-to-end via damage_player_from_proj_ex"
        );
    }

    #[test]
    fn thrown_trident_uses_trident_damage_cause_end_to_end() {
        use rine_protocol::Reader;
        let (mut g, slot) = make_game([8.5, 64.0, 8.5], DimensionId::Overworld);
        let victim_eid = g.player(slot).unwrap().eid;
        g.player(slot).unwrap().out.clear();

        let teid = crate::game::entity_data::spawn_directed_arrow(
            &mut g.entities,
            &mut g.next_eid,
            999,
            [8.5, 65.0, 9.6],
            [0.0, 0.0, -1.0],
            2.5,
            8.0,
            1,
            false,
            crate::game::projectile::ArrowKind::Trident,
        );
        crate::game::entity::tick(&mut g);
        assert!(g.player(slot).unwrap().health < 20.0, "thrown trident must damage player");

        let reg = rine_data::get().registries.synced("minecraft:damage_type");
        let trident_ty = reg.id("minecraft:trident").unwrap() as i32;
        let arrow_ty = reg.id("minecraft:arrow").unwrap() as i32;
        assert_ne!(trident_ty, arrow_ty);

        let mut dec = rine_protocol::frame::FrameDecoder::default();
        dec.set_compression(crate::out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed));
        for frame in &g.player(slot).unwrap().out {
            dec.feed(frame);
        }
        let mut found_trident_event = false;
        while let Ok(Some(pkt)) = dec.next() {
            let mut r = Reader::new(&pkt);
            let Ok(pkt_id) = r.varint() else { continue };
            if pkt_id == rine_protocol::ids::play::C_DAMAGE_EVENT {
                let eid = r.varint().unwrap();
                let ty = r.varint().unwrap();
                let _cause_id = r.varint().unwrap();
                let direct_id = r.varint().unwrap();
                if eid == victim_eid {
                    assert_eq!(ty, trident_ty, "C_DAMAGE_EVENT must use trident damage type, not arrow");
                    assert_eq!(direct_id, teid + 1, "C_DAMAGE_EVENT direct_id must match thrown trident eid");
                    found_trident_event = true;
                }
            }
        }
        assert!(found_trident_event, "expected C_DAMAGE_EVENT packet for thrown trident hit");
    }

    #[test]
    fn falling_block_lands_in_nether_dimension_not_overworld() {
        let (mut g, _slot) = make_game([8.5, 64.0, 8.5], DimensionId::Nether);
        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        let sand = rine_data::get().blocks.default_state("minecraft:sand");
        let torch = rine_data::get().blocks.default_state("minecraft:torch");
        let air = rine_data::get().blocks.default_state("minecraft:air");

        // Ensure Overworld (0,0) exists and is all air at (8, 64, 8), while Nether has stone floor at y=63.
        let cp = ChunkPos::new(0, 0);
        g.world.chunks.insert(
            cp,
            crate::game::world::ChunkSlot {
                chunk: Box::new(Chunk::new_for(cp, DimensionId::Overworld)),
                frame: None,
                forget_frame: None,
                viewers: Vec::new(),
                idle_since: 0,
                uid: 2,
            },
        );
        g.world.set_block(BlockPos::new(8, 64, 8), air);
        {
            let nw = g.dim_world_mut(DimensionId::Nether);
            nw.set_block(BlockPos::new(8, 63, 8), stone);
            nw.set_block(BlockPos::new(8, 64, 8), air);
            nw.set_block(BlockPos::new(10, 63, 10), stone);
            nw.set_block(BlockPos::new(10, 64, 10), torch);
        }

        // 1. Falling sand lands onto solid floor in Nether -> places sand in Nether, Overworld stays air.
        crate::game::entity::spawn_falling_in(&mut g, DimensionId::Nether, [8.5, 64.4, 8.5], sand);
        // 2. Falling sand lands onto torch in Nether -> spawns item drop in Nether (not Overworld).
        crate::game::entity::spawn_falling_in(&mut g, DimensionId::Nether, [10.5, 64.4, 10.5], sand);

        for t in 1..=20u64 {
            g.tick = t;
            crate::game::entity::tick(&mut g);
        }

        assert_eq!(g.dim_world(DimensionId::Nether).get_block(8, 64, 8), sand, "falling sand must land in Nether");
        assert_eq!(g.world.get_block(8, 64, 8), air, "falling sand in Nether must not modify Overworld");
        let sand_item = rine_data::get().blocks.state(sand).item;
        let nether_item_drop = g.entities.list.iter().any(|e| {
            e.dim == DimensionId::Nether
                && matches!(&e.kind, crate::game::entity::Kind::Item { stack, .. } if stack.item == sand_item)
        });
        assert!(nether_item_drop, "blocked falling sand in Nether must drop item in Nether");
    }

    #[test]
    fn firework_rocket_elytra_boost_in_nether_and_use_on_launch() {
        let (mut g, slot) = make_game([8.5, 80.0, 8.5], DimensionId::Nether);
        let fw_id = rine_data::get().items.by_name("firework_rocket").unwrap().id;
        let elytra_id = rine_data::get().items.by_name("elytra").unwrap().id;
        {
            let p = g.player(slot).unwrap();
            p.inv.slots[crate::item_use::SLOT_CHEST] = Stack::new(elytra_id, 1);
            p.inv.slots[36] = Stack::new(fw_id, 4);
            p.held = 0;
            p.fall_flying = true;
            p.yaw = 0.0;
            p.pitch = 0.0;
            p.vel = [0.0, 0.0, 0.1];
        }
        let peid = g.player(slot).unwrap().eid;

        // 1. FireworkRocketItem.use while fall-flying in Nether -> spawns attached rocket in Nether,
        // consumes 1 rocket, awards StatKey::used, and boosts player velocity on entity::tick.
        use_item(&mut g, slot, 0, 1);
        assert_eq!(g.player(slot).unwrap().inv.slots[36].count, 3, "Survival must consume 1 firework");
        assert_eq!(g.player(slot).unwrap().stats.get(crate::stats::StatKey::used(fw_id)), 1);
        let rocket = g.entities.list.iter().find(|e| {
            e.dim == DimensionId::Nether
                && matches!(
                    e.kind,
                    crate::game::entity::Kind::SpecialProj {
                        kind: crate::game::projectile::SpecialProjKind::FireworkRocket { attached_eid: Some(a), .. },
                        ..
                    } if a == peid
                )
        });
        assert!(rocket.is_some(), "attached FireworkRocketEntity must spawn in player's dimension (Nether)");

        // Tick entity simulation: rocket boosts fall-flying player velocity along look vector (+Z for yaw=0).
        g.tick = 1;
        crate::game::entity::tick(&mut g);
        assert!(g.player(slot).unwrap().vel[2] > 0.5, "attached firework must accelerate fall-flying player");

        // 2. FireworkRocketItem.useOn while NOT fall-flying -> launches unattached vertical rocket in Nether.
        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        g.dim_world_mut(DimensionId::Nether).set_block(BlockPos::new(8, 79, 8), stone);
        g.player(slot).unwrap().fall_flying = false;
        let before_count = g.entities.list.len();
        crate::game::interact::use_item_on(&mut g, slot, 0, BlockPos::new(8, 79, 8), 1, (0.5, 1.0, 0.5), 2);
        assert_eq!(g.player(slot).unwrap().inv.slots[36].count, 2, "useOn launch must consume 1 firework");
        assert!(g.entities.list.len() > before_count, "useOn on ground must spawn vertical FireworkRocketEntity");
    }

    #[test]
    fn undead_sunburn_and_player_fire_extinguished_in_daytime_rain() {
        let mut g = crate::game::redstone::game_tests::setup("rain-extinguish");
        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        let cp = rine_world::ChunkPos::new(0, 0);
        g.world.ensure_chunk(cp, 0);
        let plains = rine_data::get().registries.synced("minecraft:worldgen/biome").id("minecraft:plains").unwrap() as u8;
        if let Some(cs) = g.world.chunks.get_mut(&cp) { cs.chunk.fill_biome(plains); }
        for x in 0..16 {
            for z in 0..16 {
                g.world.set_block(BlockPos::new(x, 63, z), stone);
                for y in 64..90 { g.world.set_block(BlockPos::new(x, y, z), 0); }
            }
        }
        g.day_time = 6000;
        g.cs.world.difficulty = Some(2);
        let pslot = crate::game::redstone::game_tests::add_test_player(&mut g, "RainTest", [8.5, 64.0, 8.5]);
        let zty = rine_data::get().entities.id("zombie").unwrap() as u16;
        let zeid = crate::game::entity::spawn_mob(&mut g, zty, [6.5, 64.0, 6.5]);

        // 1. Clear daytime sky: zombie catches fire.
        g.cs.world.weather.raining = false;
        g.cs.world.weather.rain_level = 0.0;
        let mut burned = false;
        for _ in 0..200 {
            g.do_tick();
            if let Some(e) = g.entities.get(zeid) {
                if let crate::game::entity::Kind::Mob(m) = &e.kind {
                    if m.fire_ticks > 0 { burned = true; break; }
                }
            }
        }
        assert!(burned, "zombie must catch fire in clear daytime Overworld sun");

        // 2. Rain starts: both burning zombie and burning player extinguish and zombie does not reignite.
        g.cs.world.weather.raining = true;
        g.cs.world.weather.rain_level = 1.0;
        g.player(pslot).unwrap().fire_ticks = 120;
        for _ in 0..40 {
            g.do_tick();
            assert_eq!(g.player(pslot).unwrap().fire_ticks, 0, "rain must extinguish burning player");
            if let Some(e) = g.entities.get(zeid) {
                if let crate::game::entity::Kind::Mob(m) = &e.kind {
                    assert_eq!(m.fire_ticks, 0, "daytime rain must extinguish and prevent undead sunburn");
                }
            }
        }
    }
}
