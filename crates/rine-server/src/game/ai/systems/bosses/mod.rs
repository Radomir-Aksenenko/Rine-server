//! Vanilla 26.3 Bosses (`EnderDragon`, `WitherBoss`), 26.3 Entities (`CopperGolem`,
//! `HappyGhast`, `Nautilus`, `ZombieNautilus`, `SulfurCube`, `Creaking`), and Priority
//! Complex Mobs (`Warden`, `Breeze`, `Shulker`, `Villager`/`ZombieVillager`).

pub mod dragon;
pub mod modern_mobs;

#[allow(unused_imports)]
pub use dragon::{
    wither_destroy_block_positions, wither_hover_y_offset, wither_is_immune_to_projectile, DragonPartBox,
    DragonPartKind, DragonPhase, DragonTickOut, EnderDragonState,
};
#[allow(unused_imports)]
pub use modern_mobs::{
    hero_of_the_village_gift, should_convert_killed_villager, villager_can_summon_golem, villager_food_points,
    wandering_trader_wants_invisible, BreezePose, BreezeState, CopperGolemAnimState, CopperGolemState,
    CopperWeatherState, CreakingState, HappyGhastState, NautilusState, ShulkerState, SulfurArchetype,
    SulfurCubeState, WardenAngerLevel, WardenPose, WardenState, WardenTickOut, ZombieNautilusVariant,
    ZombieVillagerCureState,
};

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::brain::{GameEvent, VibrationInfo};
    use crate::stack::Stack;
    use rine_protocol::BlockPos;
    use uuid::Uuid;

    #[test]
    fn ender_dragon_11_phases_8_parts_head_4x_and_200_tick_death() {
        rine_data::init();
        let mut ed = EnderDragonState::new([0.0, 64.0, 0.0]);
        assert_eq!(ed.phase(), DragonPhase::HoldingPattern);

        // 8 body parts & head 4x damage vs body
        let parts = EnderDragonState::compute_parts([0.0, 70.0, 0.0], 0.0);
        assert_eq!(parts.len(), 8);
        assert_eq!(parts[0].kind, DragonPartKind::Head);
        let head_dmg = ed.compute_part_damage(DragonPartKind::Head, 20.0, false, 200.0);
        let body_dmg = ed.compute_part_damage(DragonPartKind::Body, 20.0, false, 200.0);
        assert_eq!(head_dmg, 20.0);
        assert_eq!(body_dmg, 6.0);

        // Sitting phase blocks arrows & takes off after >25% max_health damage
        ed.set_phase(DragonPhase::SittingFlaming);
        assert_eq!(ed.compute_part_damage(DragonPartKind::Head, 10.0, true, 200.0), 0.0);
        let mut out = DragonTickOut::default();
        let mut rng = 1u64;
        for _ in 0..10 {
            ed.tick(1, [0.0, 65.0, 0.0], 0.0, 0, Some([5.0, 64.0, 5.0]), false, |_, _, _| 0, &mut rng, &mut out);
        }
        assert!(out.spawn_breath_cloud.is_some(), "SittingFlaming must spawn dragon breath cloud");

        ed.compute_part_damage(DragonPartKind::Head, 60.0, false, 200.0);
        assert_eq!(ed.phase(), DragonPhase::Takeoff);

        // 200-tick death sequence
        ed.start_dying();
        let mut completed = false;
        for t in 1..=200 {
            out = DragonTickOut::default();
            ed.tick(1, [0.0, 65.0, 0.0], 0.0, 0, None, false, |_, _, _| 0, &mut rng, &mut out);
            if t < 200 {
                assert!(!out.death_complete);
            } else {
                completed = out.death_complete;
            }
        }
        assert!(completed);

        // Wither powered projectile immunity
        assert!(wither_is_immune_to_projectile(150.0, 300.0, true));
        assert!(!wither_is_immune_to_projectile(151.0, 300.0, true));
        let mut break_pts = Vec::new();
        wither_destroy_block_positions([10.5, 64.0, 10.5], &mut break_pts);
        assert_eq!(break_pts.len(), 36); // 3x4x3 box
    }

    #[test]
    fn modern_26_3_mobs_copper_golem_happy_ghast_nautilus_sulfur_cube_creaking() {
        rine_data::init();
        let d = rine_data::get();
        let mut rng = 99u64;

        // CopperGolem: weathering (oxidized sets next_weather_tick=0, in_air statue chance),
        // waxing, scraping, lightning steps back ONE stage (deduped by UUID, ignores wax), chest sorting
        let mut cg = CopperGolemState::default();
        assert!(!cg.tick_weathering(100, true, &mut rng));
        cg.weather_state = CopperWeatherState::Weathered;
        cg.next_weather_tick = 200;
        assert!(!cg.tick_weathering(200, true, &mut rng));
        assert_eq!(cg.weather_state, CopperWeatherState::Oxidized);
        assert_eq!(cg.next_weather_tick, 0, "becoming Oxidized must set next_weather_tick = 0");
        assert!(!cg.tick_weathering(201, false, &mut rng), "non-air block must not turn into statue");
        assert!(cg.apply_wax());
        assert!(!cg.tick_weathering(1_000_000, true, &mut rng), "waxed golem must not oxidize");
        let bolt = Uuid::from_u128(42);
        assert!(cg.on_lightning(bolt));
        assert_eq!(cg.weather_state, CopperWeatherState::Weathered, "lightning steps back by ONE stage even if waxed");
        assert_eq!(cg.next_weather_tick, -1);
        assert!(!cg.on_lightning(bolt), "same lightning bolt UUID must be deduplicated");
        assert!(cg.scrape_with_axe());
        assert_eq!(cg.weather_state, CopperWeatherState::Exposed);
        let iron = Stack::new(d.items.by_name("iron_ingot").unwrap().id, 10);
        let mut copper_chest = vec![iron.clone()];
        let mut regular_chest = vec![Stack::EMPTY; 3];
        assert!(cg.sort_item_between_chests(&mut copper_chest, &mut regular_chest));
        assert!(cg.sort_item_between_chests(&mut copper_chest, &mut regular_chest));
        assert_eq!(regular_chest[0].count, 10);

        // HappyGhast: stays still when player on top, fast regen in rain
        let mut hg = HappyGhastState::default();
        let mut hp = 10.0;
        for _ in 0..20 {
            hg.tick(80.0, true, true, &mut hp, 20.0);
        }
        assert!(hg.stays_still);
        assert_eq!(hp, 11.0);

        // Nautilus & ZombieNautilus: DASH_MINIMUM_DURATION_TICKS = 5 (clears when dash_cooldown < 35)
        let mut naut = NautilusState { is_zombie: true, ..Default::default() };
        assert!(naut.trigger_dash());
        assert!(!naut.trigger_dash(), "dash cooldown 40t");
        for _ in 0..5 {
            naut.tick(true, true);
        }
        assert!(naut.dashing && naut.dash_cooldown == 35);
        naut.tick(true, true);
        assert!(!naut.dashing && naut.dash_cooldown == 34);
        assert!(naut.burns_in_sun(false, false));
        assert!(!naut.burns_in_sun(true, false));

        // SulfurCube: swallows TNT WITHOUT priming fuse; primes on fire/redstone; synched data indices 19/20
        let mut sc = SulfurCubeState::default();
        let tnt = Stack::new(d.items.by_name("tnt").unwrap().id, 1);
        assert!(sc.swallow_item(&tnt));
        assert_eq!(sc.archetype, SulfurArchetype::Explosive);
        assert_eq!(sc.fuse, -1, "swallowing TNT must NOT prime fuse immediately");
        assert!(sc.prime_when_on_powered_position(true));
        assert_eq!(sc.fuse, 40);
        assert!(!sc.metadata_frame(7).is_empty());
        let sheared = sc.shear().expect("sheared tnt");
        assert_eq!(sheared.item, tnt.item);

        // BreezePose exact Vanilla Pose.java ordinals
        assert_eq!(BreezePose::Standing as i32, 0);
        assert_eq!(BreezePose::LongJumping as i32, 6);
        assert_eq!(BreezePose::Sliding as i32, 15);
        assert_eq!(BreezePose::Shooting as i32, 16);
        assert_eq!(BreezePose::Inhaling as i32, 17);

        // Creaking: invulnerable when heart-bound, tears down on heart break
        let mut cr = CreakingState { home_pos: Some(BlockPos::new(0, 64, 0)), ..Default::default() };
        let (took_dmg, heart) = cr.on_hurt(false);
        assert!(!took_dmg);
        assert_eq!(heart, Some(BlockPos::new(0, 64, 0)));
        cr.begin_tear_down();
        let mut died = false;
        for _ in 0..45 {
            if cr.tick(false, 18_000) {
                died = true;
            }
        }
        assert!(died);
    }

    #[test]
    fn warden_breeze_shulker_and_villager_zombie_curing() {
        rine_data::init();
        let mut rng = 77u64;

        // Warden: vibration anger -> Angry (>=80), SonicBoom 34t charge, Darkness aura, Digging after 60s calm
        let mut w = WardenState::default();
        let p = Uuid::from_u128(5);
        let vib = VibrationInfo {
            event: GameEvent::Step,
            distance: 4.0,
            pos: [4.0, 64.0, 0.0],
            source_eid: Some(1),
            source_uuid: Some(p),
            projectile_owner_eid: None,
            projectile_owner_uuid: None,
        };
        w.on_vibration(&vib);
        w.on_vibration(&vib);
        w.on_vibration(&vib);
        assert_eq!(w.anger_level(), WardenAngerLevel::Angry);
        assert!(w.start_sonic_boom(p));
        let mut fired = false;
        for _ in 0..34 {
            let mut out = WardenTickOut::default();
            w.tick(10, &mut out);
            if out.fire_sonic_boom_target == Some(p) {
                fired = true;
            }
        }
        assert!(fired, "SonicBoom must fire after 34-tick charge");

        // Breeze: deflects projectile velocity & immune to fall/wind
        assert_eq!(BreezeState::deflect_projectile_velocity([2.0, 0.0, -4.0]), [-1.0, 0.0, 2.0]);
        assert!(BreezeState::is_immune_to_damage_cause("fall"));
        assert!(BreezeState::is_immune_to_damage_cause("wind_charge"));

        // Shulker: closed blocks arrows, teleport finds valid support
        let sh = ShulkerState::default();
        assert!(sh.blocks_arrow());
        let tp = ShulkerState::find_teleport_pos(
            BlockPos::new(0, 64, 0),
            |bp| bp.y == 63,
            |bp| bp.y >= 64,
            &mut rng,
        );
        assert!(tp.is_some());

        // ZombieVillager curing + Villager golem spawn + WanderingTrader night invisibility
        assert!(!should_convert_killed_villager(1, &mut rng));
        assert!(should_convert_killed_villager(3, &mut rng));
        let mut zv = ZombieVillagerCureState::default();
        zv.start_converting(Some(p), &mut rng);
        assert!(zv.converting && (3600..=6000).contains(&zv.conversion_time));
        let mut cured = false;
        for _ in 0..6000 {
            if zv.tick(14, &mut rng) {
                cured = true;
                break;
            }
        }
        assert!(cured);
        assert!(villager_can_summon_golem(25_000, Some(10_000), false, 5, false));
        assert!(!villager_can_summon_golem(25_000, Some(10_000), false, 4, false));
        assert!(villager_can_summon_golem(25_000, Some(10_000), false, 3, true));
        assert!(wandering_trader_wants_invisible(13_000));
        assert!(!wandering_trader_wants_invisible(6_000));
    }
}
