use super::*;
use crate::game::entity::ai::path_type::tests::TestGrid;
use crate::game::entity::ai::sense::PlayerSnap;

#[derive(Default)]
struct TestMobs {
    probes: Vec<MobProbe>,
}

impl MobQuery for TestMobs {
    fn nearest_matching(
        &self,
        _dim: rine_world::DimensionId,
        pos: [f64; 3],
        max_dist: f64,
        req_mask: u64,
        forbid_mask: u64,
        exclude_eid: i32,
        same_ty: Option<u16>,
    ) -> Option<(MobProbe, f64)> {
        let max_sq = max_dist * max_dist;
        let mut best: Option<(MobProbe, f64)> = None;
        for &p in &self.probes {
            if p.eid == exclude_eid || (p.role_mask & req_mask) == 0 || (p.role_mask & forbid_mask) != 0 {
                continue;
            }
            if let Some(ty) = same_ty {
                if p.ty != ty {
                    continue;
                }
            }
            let dx = p.pos[0] - pos[0];
            let dy = p.pos[1] - pos[1];
            let dz = p.pos[2] - pos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 <= max_sq && best.is_none_or(|(_, bd)| d2 < bd) {
                best = Some((p, d2));
            }
        }
        best
    }

    fn nearest_matching_all(
        &self,
        _dim: rine_world::DimensionId,
        pos: [f64; 3],
        max_dist: f64,
        req_mask: u64,
        forbid_mask: u64,
        exclude_eid: i32,
        same_ty: Option<u16>,
    ) -> Option<(MobProbe, f64)> {
        let max_sq = max_dist * max_dist;
        let mut best: Option<(MobProbe, f64)> = None;
        for &p in &self.probes {
            if p.eid == exclude_eid || (p.role_mask & req_mask) != req_mask || (p.role_mask & forbid_mask) != 0 {
                continue;
            }
            if let Some(ty) = same_ty {
                if p.ty != ty {
                    continue;
                }
            }
            let dx = p.pos[0] - pos[0];
            let dy = p.pos[1] - pos[1];
            let dz = p.pos[2] - pos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 <= max_sq && best.is_none_or(|(_, bd)| d2 < bd) {
                best = Some((p, d2));
            }
        }
        best
    }

    fn by_eid(&self, eid: i32) -> Option<MobProbe> {
        self.probes.iter().copied().find(|p| p.eid == eid)
    }
}

fn make_player(pos: [f64; 3], sprinting: bool, swimming: bool) -> PlayerSnap {
    PlayerSnap {
        slot: 0,
        eid: 100,
        uuid: Uuid::from_u128(1),
        pos,
        eye_y: pos[1] + 1.62,
        look_dir: [0.0, 0.0, 1.0],
        width: 0.6,
        gamemode: 0,
        dead: false,
        held_main: 0,
        held_off: 0,
        dim: rine_world::DimensionId::Overworld,
        wearing_gold: false,
        wearing_pumpkin: false,
        invisible: false,
        armor_cover: 0.0,
        head_stack: crate::stack::Stack::EMPTY,
        sprinting,
        sneaking: false,
        swimming,
        sleeping: false,
        last_hurt_by_eid: None,
        last_hurt_by_ts: 0,
        last_hurt_by_no_retaliate: false,
        last_hurt_target_eid: None,
        last_hurt_target_ts: 0,
    }
}

fn run_tick(
    beh: &mut MobBehavior,
    name: &'static str,
    grid: &mut TestGrid,
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    on_ground: &mut bool,
    in_water: bool,
    health: &mut f32,
    max_health: f32,
    air: &mut i16,
    variant: i32,
    players: &PlayerIndex,
    mobs: &TestMobs,
    tick: u64,
) -> BehaviorTickOut {
    let mut rot = [0.0f32; 2];
    let mut head = 0.0f32;
    let mut body = 0.0f32;
    let mut in_love = 0i32;
    let mut target = None;
    let mut rng = 42u64 + tick;
    let mut nav = PathNavigation::default();
    let mut move_ctrl = MoveControl::default();
    let mut look_ctrl = LookControl::default();
    let mut ctx = BehaviorTickCtx {
        lookup: grid,
        eid: 1,
        dim: rine_world::DimensionId::Overworld,
        ty: 0,
        mob_name: name,
        pos,
        vel,
        rot: &mut rot,
        y_head_rot: &mut head,
        y_body_rot: &mut body,
        on_ground,
        in_water,
        in_lava: false,
        is_baby: false,
        no_ai: false,
        health,
        max_health,
        air_supply: air,
        variant,
        sheared: false,
        tamed: false,
        sitting: false,
        in_love: &mut in_love,
        age_locked: false,
        fire_ticks: 0,
        hurt_time: 0,
        last_hurt_by: None,
        target: &mut target,
        rng: &mut rng,
        nav: &mut nav,
        move_ctrl: &mut move_ctrl,
        look_ctrl: &mut look_ctrl,
        players,
        mobs,
        tick,
        day_time: 6000,
        difficulty: 2,
        mob_griefing: true,
        in_nether: false,
        is_thundering: false,
        height: 0.9,
        width: 0.6,
        persistence_required: false,
        in_rain_or_snow: false,
        has_rider: false,
        player_standing_on_top: false,
    };
    beh.tick(&mut ctx)
}

#[test]
fn bat_rests_on_ceiling_and_wakes_on_player() {
    rine_data::init();
    let mut grid = TestGrid::new();
    grid.set(0, 66, 0, "stone"); // solid ceiling above y=65
    let mut rng = 1u64;
    let mut bat = MobBehavior::for_name("bat", &mut rng);
    assert!(bat.is_bat_resting());

    let empty_players = PlayerIndex::from_snaps(vec![]);
    let mobs = TestMobs::default();
    let mut pos = [0.5, 65.0, 0.5];
    let mut vel = [0.1, 0.1, 0.0];
    let mut og = false;
    let mut hp = 6.0;
    let mut air = 300;
    let out = run_tick(&mut bat, "bat", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 6.0, &mut air, 0, &empty_players, &mobs, 1);
    assert!(bat.is_bat_resting());
    assert_eq!(vel, [0.0; 3]);
    assert!(out.skip_physics);

    // Player walks within 4 blocks -> bat wakes and emits SOUND_BAT_LIFTOFF (1025)
    let near = PlayerIndex::from_snaps(vec![make_player([2.0, 64.0, 0.5], false, false)]);
    let out2 = run_tick(&mut bat, "bat", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 6.0, &mut air, 0, &near, &mobs, 2);
    assert!(!bat.is_bat_resting());
    assert_eq!(out2.level_event.map(|(e, _, _)| e), Some(1025));
}

#[test]
fn armadillo_rolls_on_sprint_and_reduces_damage() {
    rine_data::init();
    let mut grid = TestGrid::new();
    let mut rng = 7u64;
    let mut arm = MobBehavior::for_name("armadillo", &mut rng);
    assert_eq!(arm.armadillo_state(), Some(passive::ARMADILLO_IDLE));

    let sprinter = PlayerIndex::from_snaps(vec![make_player([3.0, 64.0, 0.5], true, false)]);
    let mobs = TestMobs::default();
    let mut pos = [0.5, 64.0, 0.5];
    let mut vel = [0.0; 3];
    let mut og = true;
    let mut hp = 12.0;
    let mut air = 300;
    let out = run_tick(&mut arm, "armadillo", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 12.0, &mut air, 0, &sprinter, &mobs, 1);
    assert_eq!(arm.armadillo_state(), Some(passive::ARMADILLO_ROLLING));
    assert_eq!(out.sound.map(|s| s.0), Some("minecraft:entity.armadillo.roll"));

    // After > 10 ticks transitions to SCARED (2)
    for t in 2..=13 {
        run_tick(&mut arm, "armadillo", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 12.0, &mut air, 0, &sprinter, &mobs, t);
    }
    assert_eq!(arm.armadillo_state(), Some(passive::ARMADILLO_SCARED));

    // Damage reduction while scared: (dmg - 1) * 0.5
    let hurt = arm.on_hurt(HurtBehaviorCtx {
        damage: 5.0,
        health: 12.0,
        max_health: 12.0,
        in_water: false,
        in_liquid: false,
        has_living_attacker: true,
        is_environmental_panic: false,
        attacker_uuid: None,
        cause: "mob_attack",
        rng: &mut rng,
    });
    assert_eq!(hurt.damage_sub, 1.0);
    assert_eq!(hurt.damage_mult, 0.5);
}

#[test]
fn axolotl_air_supply_6000_and_play_dead() {
    rine_data::init();
    let mut grid = TestGrid::new();
    let mut rng = 11u64;
    let mut ax = MobBehavior::for_name("axolotl", &mut rng);
    let players = PlayerIndex::from_snaps(vec![]);
    let mobs = TestMobs::default();
    let mut pos = [0.5, 64.0, 0.5];
    let mut vel = [0.0; 3];
    let mut og = true;
    let mut hp = 14.0;
    let mut air = 300;
    run_tick(&mut ax, "axolotl", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 14.0, &mut air, 0, &players, &mobs, 1);
    assert_eq!(air, aquatic::AXOLOTL_MAX_AIR - 1);

    // Trigger play dead on hurt in water (try up to 20 seeds to hit the 1/3 chance)
    let mut triggered = false;
    for s in 1..40u64 {
        let mut r = s;
        let res = ax.on_hurt(HurtBehaviorCtx {
            damage: 4.0,
            health: 10.0,
            max_health: 14.0,
            in_water: true,
            in_liquid: true,
            has_living_attacker: true,
            is_environmental_panic: false,
            attacker_uuid: None,
            cause: "mob_attack",
            rng: &mut r,
        });
        if res.grant_self_effect.is_some() {
            triggered = true;
            break;
        }
    }
    assert!(triggered && ax.is_playing_dead());
}

#[test]
fn dolphin_grants_grace_and_moistness_dries_out() {
    rine_data::init();
    let mut grid = TestGrid::new();
    let mut rng = 5u64;
    let mut dol = MobBehavior::for_name("dolphin", &mut rng);
    let swimmer = PlayerIndex::from_snaps(vec![make_player([2.0, 64.0, 0.5], false, true)]);
    let mobs = TestMobs::default();
    let mut pos = [0.5, 64.0, 0.5];
    let mut vel = [0.0; 3];
    let mut og = false;
    let mut hp = 10.0;
    let mut air = 300;
    let out = run_tick(&mut dol, "dolphin", &mut grid, &mut pos, &mut vel, &mut og, true, &mut hp, 10.0, &mut air, 0, &swimmer, &mobs, 1);
    assert_eq!(out.grant_player_effect, Some((0, 30, 100, 0)));
    assert_eq!(air, aquatic::DOLPHIN_MAX_AIR);
}

#[test]
fn pufferfish_inflates_and_stings_with_poison() {
    rine_data::init();
    let mut grid = TestGrid::new();
    let mut rng = 9u64;
    let mut pf = MobBehavior::for_name("pufferfish", &mut rng);
    let near = PlayerIndex::from_snaps(vec![make_player([1.0, 64.0, 0.5], false, false)]);
    let mobs = TestMobs::default();
    let mut pos = [0.5, 64.0, 0.5];
    let mut vel = [0.0; 3];
    let mut og = false;
    let mut hp = 3.0;
    let mut air = 300;
    let out = run_tick(&mut pf, "pufferfish", &mut grid, &mut pos, &mut vel, &mut og, true, &mut hp, 3.0, &mut air, 0, &near, &mobs, 20);
    assert_eq!(pf.pufferfish_state(), Some(1));
    assert_eq!(out.attack_player, Some((0, 2.0)));
    assert_eq!(out.grant_player_effect, Some((0, 19, 60, 0))); // Poison 60t for mid state
}

#[test]
fn sniffer_digs_seeds_and_turtle_lays_eggs() {
    rine_data::init();
    let mut grid = TestGrid::new();
    grid.floor(-10, -10, 10, 10, 63, "grass_block");
    let mut rng = 13u64;
    let mut sn = MobBehavior::for_name("sniffer", &mut rng);
    let players = PlayerIndex::from_snaps(vec![]);
    let mobs = TestMobs::default();
    let mut pos = [0.5, 64.0, 0.5];
    let mut vel = [0.0; 3];
    let mut og = true;
    let mut hp = 14.0;
    let mut air = 300;
    let mut saw_scent = false;
    let mut saw_sniff = false;
    for t in 1..=500 {
        run_tick(&mut sn, "sniffer", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 14.0, &mut air, 0, &players, &mobs, t);
        if sn.sniffer_state() == Some(passive::SNIFFER_SCENTING) { saw_scent = true; }
        if sn.sniffer_state() == Some(passive::SNIFFER_SNIFFING) { saw_sniff = true; }
    }
    assert!(saw_scent && saw_sniff);

    // Turtle lays 1-4 turtle_egg on sand after 200 digging ticks
    let mut sgrid = TestGrid::new();
    sgrid.floor(-5, -5, 5, 5, 63, "sand");
    let mut turt = MobBehavior::for_name("turtle", &mut rng);
    turt.set_turtle_home_pos([0, 64, 0]);
    turt.set_turtle_has_egg(true);
    let mut laid = false;
    for t in 1..=210 {
        let o = run_tick(&mut turt, "turtle", &mut sgrid, &mut pos, &mut vel, &mut og, false, &mut hp, 30.0, &mut air, 0, &players, &mobs, t);
        if o.set_block.is_some() {
            laid = true;
            break;
        }
    }
    assert!(laid && !turt.turtle_has_egg());
}

#[test]
fn chicken_variants_mooshroom_stew_tadpole_and_salmon_scale() {
    rine_data::init();
    assert_eq!(passive::ChickenBehavior::egg_item_for_variant(0), "egg");
    assert_eq!(passive::ChickenBehavior::egg_item_for_variant(1), "brown_egg");
    assert_eq!(passive::ChickenBehavior::egg_item_for_variant(2), "blue_egg");

    let mut rng = 3u64;
    let mut mc = MobBehavior::for_name("mooshroom", &mut rng);
    assert!(mc.feed_mooshroom_flower("dandelion"));
    assert_eq!(mc.take_mooshroom_stew_effect(), Some((23, 7))); // Saturation 7t
    assert_eq!(mc.take_mooshroom_stew_effect(), None);

    let mut tad = MobBehavior::for_name("tadpole", &mut rng);
    assert!(tad.feed_tadpole());
    assert_eq!(tad.tadpole_age(), Some(2400)); // 10% of 24000
    assert_eq!(aquatic::TadpoleBehavior::frog_variant_for_biome("desert"), 1);
    assert_eq!(aquatic::TadpoleBehavior::frog_variant_for_biome("snowy_plains"), 2);
    assert_eq!(aquatic::TadpoleBehavior::frog_variant_for_biome("plains"), 0);

    assert_eq!(aquatic::SchoolingFishBehavior::salmon_scale(0), 0.5);
    assert_eq!(aquatic::SchoolingFishBehavior::salmon_scale(1), 1.0);
    assert_eq!(aquatic::SchoolingFishBehavior::salmon_scale(2), 1.5);

    let mut allay = MobBehavior::for_name("allay", &mut rng);
    allay.allay_set_jukebox([0, 64, 0], true);
    assert!(allay.allay_is_dancing());
    assert!(allay.allay_try_duplicate());
    assert!(!allay.allay_try_duplicate()); // on 6000t cooldown
}

#[test]
fn bee_pollinates_flower_and_grows_crops() {
    rine_data::init();
    let mut grid = TestGrid::new();
    grid.set(0, 64, 0, "poppy");
    let mut rng = 19u64;
    let mut bee = MobBehavior::for_name("bee", &mut rng);
    let players = PlayerIndex::from_snaps(vec![]);
    let mobs = TestMobs::default();
    let mut pos = [0.5, 64.6, 0.5];
    let mut vel = [0.0; 3];
    let mut og = false;
    let mut hp = 10.0;
    let mut air = 300;
    for t in 1..=500 {
        run_tick(&mut bee, "bee", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 10.0, &mut air, 0, &players, &mobs, t);
    }
    assert!(bee.bee_has_nectar());
}

#[test]
fn camel_dash_sit_and_camel_husk_passive() {
    rine_data::init();
    let mut rng = 21u64;
    let mut camel = MobBehavior::for_name("camel", &mut rng);
    assert!(!camel.camel_is_sitting());
    let h0 = camel.meta_hash();
    assert_eq!(camel.camel_sit_down(10), Some("minecraft:entity.camel.sit"));
    assert!(camel.camel_is_sitting());
    assert_ne!(camel.meta_hash(), h0);
    let (mb, wrote) = camel.write_metadata(out::Meta::new(1), false);
    assert!(wrote && !mb.finish().is_empty());
    let mut vel = [0.0; 3];
    // Cannot dash while sitting
    assert!(camel.camel_trigger_dash(1.0, 0.0, 0.09, true, &mut vel).is_none());
    assert_eq!(camel.camel_stand_up(60), Some("minecraft:entity.camel.stand"));
    assert_eq!(camel.camel_trigger_dash(1.0, 0.0, 0.09, true, &mut vel), Some("minecraft:entity.camel.dash"));
    assert!(vel[2] > 1.5 && vel[1] > 0.3);
    // On 55-tick cooldown immediately after dash
    assert!(camel.camel_trigger_dash(1.0, 0.0, 0.09, true, &mut vel).is_none());

    let mut ch = MobBehavior::for_name("camel_husk", &mut rng);
    assert_eq!(ch.camel_sit_down(5), Some("minecraft:entity.camel_husk.sit"));
    // Verify camel_husk profile is PassiveAnimal (not Zombie)
    if let Some(ty) = rine_data::get().entities.by_name("camel_husk").map(|e| e.id as u16) {
        let p = crate::game::entity::ai::mobs::profile(ty);
        assert_eq!(p.archetype, crate::game::entity::ai::mobs::MobArchetype::PassiveAnimal);
        assert_eq!(p.attack_damage, 0.0);
    }
}

#[test]
fn equine_attributes_breeding_and_llama_strength() {
    rine_data::init();
    let mut rng = 33u64;
    let horse = MobBehavior::for_name("horse", &mut rng);
    let (hp, spd, jmp) = horse.equine_attributes().unwrap();
    assert!((15.0..=30.0).contains(&hp));
    assert!((0.1125..=0.3375).contains(&spd));
    assert!((0.4..=1.0).contains(&jmp));
    // Breeding horse + donkey -> mule
    assert_eq!(
        mounts::EquineBehavior::breed_offspring_name(mounts::EquineKind::Horse, mounts::EquineKind::Donkey),
        Some("mule")
    );
    assert_eq!(
        mounts::EquineBehavior::breed_offspring_name(mounts::EquineKind::Mule, mounts::EquineKind::Mule),
        None
    );
    let avg = mounts::create_offspring_attribute(20.0, 26.0, 15.0, 30.0, &mut rng);
    assert!((15.0..=30.0).contains(&avg));

    let mut donkey = MobBehavior::for_name("donkey", &mut rng);
    donkey.equine_set_chest(true);
    assert_eq!(donkey.llama_inventory_slots(), 15);

    let mut llama = MobBehavior::for_name("llama", &mut rng);
    let s = llama.llama_strength().unwrap();
    assert!((1..=5).contains(&s));
    llama.equine_set_chest(true);
    assert_eq!(llama.llama_inventory_slots(), usize::from(s) * 3);
}

#[test]
fn panda_genetics_wolf_armor_strider_lava_and_golems() {
    rine_data::init();
    let mut rng = 47u64;
    // Heterozygous brown panda expresses Normal; homozygous brown expresses Brown
    assert_eq!(
        tameable::panda_variant_from_genes(tameable::PANDA_GENE_BROWN, tameable::PANDA_GENE_NORMAL),
        tameable::PANDA_GENE_NORMAL
    );
    assert_eq!(
        tameable::panda_variant_from_genes(tameable::PANDA_GENE_BROWN, tameable::PANDA_GENE_BROWN),
        tameable::PANDA_GENE_BROWN
    );
    // Verify Vanilla Panda.Gene.getRandom distribution (Weak 5/16, Brown 2/16, Normal 5/16, 4x 1/16)
    let mut counts = [0u32; 7];
    let mut prng = 1234567u64;
    for _ in 0..16000 {
        counts[tameable::random_panda_gene(&mut prng) as usize] += 1;
    }
    assert!(counts[tameable::PANDA_GENE_WEAK as usize] > 4200 && counts[tameable::PANDA_GENE_WEAK as usize] < 5800);
    assert!(counts[tameable::PANDA_GENE_BROWN as usize] > 1500 && counts[tameable::PANDA_GENE_BROWN as usize] < 2500);
    assert!(counts[tameable::PANDA_GENE_NORMAL as usize] > 4200 && counts[tameable::PANDA_GENE_NORMAL as usize] < 5800);
    // Verify every Piglin barter roll resolves to a valid Vanilla 26.3 item ID
    let items = &rine_data::get().items;
    for _ in 0..2000 {
        let (iname, cnt) = nether_end::roll_piglin_barter(&mut prng);
        assert!(cnt >= 1 && items.by_name(iname).is_some(), "invalid barter item: {iname}");
    }

    // Wolf armor absorbs damage, repairs by +8 with scute, shears cleanly
    let mut wolf = MobBehavior::for_name("wolf", &mut rng);
    wolf.wolf_equip_armor(64);
    let hurt = wolf.on_hurt(HurtBehaviorCtx {
        damage: 10.0,
        health: 20.0,
        max_health: 20.0,
        in_water: false,
        in_liquid: false,
        has_living_attacker: true,
        is_environmental_panic: false,
        attacker_uuid: None,
        cause: "mob_attack",
        rng: &mut rng,
    });
    assert_eq!(hurt.damage_mult, 0.0);
    assert_eq!(wolf.wolf_armor_durability(), 54);
    assert!(wolf.wolf_repair_armor_scute());
    assert_eq!(wolf.wolf_armor_durability(), 62);
    assert_eq!(wolf.wolf_shear_armor(), Some(62));
    assert_eq!(wolf.wolf_armor_durability(), 0);

    // Strider walks on lava without being cold
    let mut lgrid = TestGrid::new();
    lgrid.set(0, 63, 0, "lava");
    let mut strider = MobBehavior::for_name("strider", &mut rng);
    let players = PlayerIndex::from_snaps(vec![]);
    let mobs = TestMobs::default();
    let mut pos = [0.5, 64.0, 0.5];
    let mut vel = [0.0, -0.2, 0.0];
    let mut og = false;
    let mut hp = 20.0;
    let mut air = 300;
    run_tick(&mut strider, "strider", &mut lgrid, &mut pos, &mut vel, &mut og, false, &mut hp, 20.0, &mut air, 0, &players, &mobs, 1);
    assert_eq!(strider.strider_is_cold(), Some(false));
    assert!(og && vel[1] >= 0.0);

    // IronGolem crack stage sound & PlayerCreated; SnowGolem melts in hot biome
    let mut golem = MobBehavior::for_name("iron_golem", &mut rng);
    golem.iron_golem_set_player_created(true);
    assert!(golem.iron_golem_is_player_created());
    let gh = golem.on_hurt(HurtBehaviorCtx {
        damage: 30.0,
        health: 100.0,
        max_health: 100.0,
        in_water: false,
        in_liquid: false,
        has_living_attacker: true,
        is_environmental_panic: false,
        attacker_uuid: None,
        cause: "mob_attack",
        rng: &mut rng,
    });
    assert_eq!(gh.sound, Some("minecraft:entity.iron_golem.damage"));

    let mut sg = MobBehavior::for_name("snow_golem", &mut rng);
    sg.snow_golem_set_hot_biome(true);
    assert!(tameable::is_snow_golem_melt_biome("minecraft:desert"));
    let sgo = run_tick(&mut sg, "snow_golem", &mut lgrid, &mut pos, &mut vel, &mut og, false, &mut hp, 4.0, &mut air, 0, &players, &mobs, 1);
    assert_eq!(sgo.hurt_self, Some((1.0, "on_fire")));

    // Wandering trader drinks invisibility at night, milk at dawn; Cat morning gift; Parrot imitate
    let mut wt = MobBehavior::for_name("wandering_trader", &mut rng);
    let mut rot = [0.0f32; 2];
    let mut head = 0.0f32;
    let mut body = 0.0f32;
    let mut in_love = 0i32;
    let mut target = None;
    let mut nav = PathNavigation::default();
    let mut move_ctrl = MoveControl::default();
    let mut look_ctrl = LookControl::default();
    let mut wctx = BehaviorTickCtx {
        lookup: &mut lgrid, eid: 1, dim: rine_world::DimensionId::Overworld, ty: 0, mob_name: "wandering_trader",
        pos: &mut pos, vel: &mut vel, rot: &mut rot, y_head_rot: &mut head, y_body_rot: &mut body,
        on_ground: &mut og, in_water: false, in_lava: false, is_baby: false, no_ai: false,
        health: &mut hp, max_health: 20.0, air_supply: &mut air, variant: 0, sheared: false,
        tamed: false, sitting: false, in_love: &mut in_love, age_locked: false, fire_ticks: 0,
        hurt_time: 0, last_hurt_by: None, target: &mut target, rng: &mut rng, nav: &mut nav,
        move_ctrl: &mut move_ctrl, look_ctrl: &mut look_ctrl, players: &players, mobs: &mobs,
        tick: 1, day_time: 13000, difficulty: 2, mob_griefing: true, in_nether: false, is_thundering: false, height: 1.95, width: 0.6,
        persistence_required: false, in_rain_or_snow: false, has_rider: false, player_standing_on_top: false,
    };
    let night_out = wt.tick(&mut wctx);
    assert_eq!(night_out.grant_self_effect, Some((14, 12000, 0)));
    wctx.day_time = 1000;
    let day_out = wt.tick(&mut wctx);
    assert_eq!(day_out.sound.map(|s| s.0), Some("minecraft:entity.wandering_trader.reappeared"));

    assert_eq!(tameable::parrot_imitate_sound("creeper"), Some("minecraft:entity.parrot.imitate.creeper"));
    assert!(!tameable::CatBehavior::roll_morning_gift(&mut rng).is_empty());

    // Polar bear cub protection
    let mut pb = MobBehavior::for_name("polar_bear", &mut rng);
    let cub_mobs = TestMobs {
        probes: vec![MobProbe {
            eid: 2,
            ty: 0,
            pos: [1.5, 64.0, 0.5],
            eye_y: 64.5,
            role_mask: crate::game::entity::ai::mobs::ROLE_POLAR_BEAR | crate::game::entity::ai::mobs::ROLE_BABY,
        }],
    };
    let near_p = PlayerIndex::from_snaps(vec![make_player([3.0, 64.0, 0.5], false, false)]);
    let mut pb_ctx = BehaviorTickCtx {
        lookup: &mut lgrid, eid: 1, dim: rine_world::DimensionId::Overworld, ty: 0, mob_name: "polar_bear",
        pos: &mut pos, vel: &mut vel, rot: &mut rot, y_head_rot: &mut head, y_body_rot: &mut body,
        on_ground: &mut og, in_water: false, in_lava: false, is_baby: false, no_ai: false,
        health: &mut hp, max_health: 30.0, air_supply: &mut air, variant: 0, sheared: false,
        tamed: false, sitting: false, in_love: &mut in_love, age_locked: false, fire_ticks: 0,
        hurt_time: 0, last_hurt_by: None, target: &mut target, rng: &mut rng, nav: &mut nav,
        move_ctrl: &mut move_ctrl, look_ctrl: &mut look_ctrl, players: &near_p, mobs: &cub_mobs,
        tick: 8, day_time: 6000, difficulty: 2, mob_griefing: true, in_nether: false, is_thundering: false, height: 1.4, width: 1.4,
        persistence_required: false, in_rain_or_snow: false, has_rider: false, player_standing_on_top: false,
    };
    let pbo = pb.tick(&mut pb_ctx);
    assert!(pb.polar_bear_is_standing());
    assert_eq!(pbo.sound.map(|s| s.0), Some("minecraft:entity.polar_bear.warning"));
}

#[test]
fn wave3_hostile_illager_skeleton_phantom_ravager_vex() {
    rine_data::init();
    let mut rng = 77u64;
    // Skeleton powder snow -> stray conversion (140t freeze + 300t convert)
    let mut grid = TestGrid::new();
    grid.set(0, 64, 0, "powder_snow");
    let mut skel = MobBehavior::for_name("skeleton", &mut rng);
    let players = PlayerIndex::from_snaps(vec![]);
    let mobs = TestMobs::default();
    let mut pos = [0.5, 64.0, 0.5];
    let mut vel = [0.0; 3];
    let mut og = true;
    let mut hp = 20.0;
    let mut air = 300;
    let mut converted = false;
    for t in 1..=450 {
        let o = run_tick(&mut skel, "skeleton", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 20.0, &mut air, 0, &players, &mobs, t);
        if o.convert_to.is_some_and(|(to, _)| to == "stray") {
            converted = true;
            break;
        }
    }
    assert!(converted);

    // Parched/Bogged intervals & arrow effects
    assert_eq!(hostile::SkeletonBehavior::attack_interval(hostile::SkeletonKind::Parched, 3), 50);
    assert_eq!(hostile::SkeletonBehavior::attack_interval(hostile::SkeletonKind::Bogged, 2), 70);
    assert_eq!(hostile::SkeletonBehavior::arrow_effect(hostile::SkeletonKind::Parched), Some((18, 600, 0)));
    assert_eq!(hostile::SkeletonBehavior::arrow_effect(hostile::SkeletonKind::Stray), Some((2, 600, 0)));
    assert!(hostile::SkeletonBehavior::immune_to_effect(hostile::SkeletonKind::Parched, 18));

    // Evoker fang pattern: close (5+8=13) vs far (16)
    let mut buf = [([0.0; 2], 0.0f32, 0i32); 16];
    assert_eq!(hostile::SpellcasterBehavior::evoker_fang_pattern([0.0, 64.0, 0.0], [2.0, 64.0, 0.0], &mut buf), 13);
    assert_eq!(hostile::SpellcasterBehavior::evoker_fang_pattern([0.0, 64.0, 0.0], [10.0, 64.0, 0.0], &mut buf), 16);

    // Phantom size scaling + swoop damage; Ravager stun -> roar; Vex limited life
    let mut ph = MobBehavior::for_name("phantom", &mut rng);
    ph.phantom_set_size(4);
    assert_eq!(ph.phantom_attack_damage(), Some(10.0));

    let mut rav = MobBehavior::for_name("ravager", &mut rng);
    let mut stunned = false;
    for s in 1..20u64 {
        let mut r = s;
        if rav.ravager_on_blocked_by_shield(&mut r).0 {
            stunned = true;
            break;
        }
    }
    assert!(stunned && rav.ravager_is_stunned());

    let mut vex = MobBehavior::for_name("vex", &mut rng);
    vex.vex_set_limited_life(1);
    let vo = run_tick(&mut vex, "vex", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 14.0, &mut air, 0, &players, &mobs, 1);
    assert_eq!(vo.hurt_self, Some((1.0, "starve")));

    // Cave spider poison, Slime stats, Creeper skull drop
    assert_eq!(hostile::cave_spider_poison_ticks(3), 300);
    assert_eq!(hostile::slime_stats_for_size(4), (16.0, 0.6, 4.0));
    assert_eq!(hostile::charged_creeper_skull_drop("creeper"), Some("creeper_head"));
}

#[test]
fn wave4_nether_end_guardians_parity() {
    rine_data::init();
    let mut rng = 91u64;
    let mut grid = TestGrid::new();
    grid.floor(-5, -5, 5, 5, 63, "stone");
    let players = PlayerIndex::from_snaps(vec![]);
    let mobs = TestMobs::default();
    let mut pos = [0.5, 64.0, 0.5];
    let mut vel = [0.0; 3];
    let mut og = true;
    let mut hp = 16.0;
    let mut air = 300;

    // Piglin gold admiration -> barter drop after 120 ticks, and immune_to_zombification blocks overworld conversion
    let mut piglin = MobBehavior::for_name("piglin", &mut rng);
    piglin.set_immune_to_zombification(true);
    assert!(piglin.is_immune_to_zombification());
    assert!(piglin.piglin_start_admiring_gold());
    let mut bartered = false;
    for t in 1..=125 {
        let o = run_tick(&mut piglin, "piglin", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 16.0, &mut air, 0, &players, &mobs, t);
        if o.barter_complete {
            bartered = true;
            break;
        }
    }
    assert!(bartered);

    // Hoglin zombifies after >300 ticks in overworld unless immune
    let mut hog = MobBehavior::for_name("hoglin", &mut rng);
    let mut zombified = false;
    for t in 1..=310 {
        let o = run_tick(&mut hog, "hoglin", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 40.0, &mut air, 0, &players, &mobs, t);
        if o.convert_to.is_some_and(|(to, _)| to == "zoglin") {
            zombified = true;
            break;
        }
    }
    assert!(zombified);

    // MagmaCube armor/damage scaling, WitherSkeleton skull chance, Guardian thorns rule, Endermite 2400t lifetime
    assert_eq!(nether_end::magma_cube_stats_for_size(2), (4.0, 6.0, 4.0, 0.62));
    assert!((nether_end::wither_skeleton_skull_chance(3) - 0.055).abs() < 1e-5);
    assert!(nether_end::GuardianBehavior::should_trigger_thorns(false, false));
    assert!(!nether_end::GuardianBehavior::should_trigger_thorns(false, true)); // projectiles don't trigger thorns!

    let mut mite = MobBehavior::for_name("endermite", &mut rng);
    mite.endermite_set_lifetime(nether_end::ENDERMITE_MAX_LIFE - 1);
    let mo = run_tick(&mut mite, "endermite", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 8.0, &mut air, 0, &players, &mobs, 1);
    assert!(mo.discard);

    // Enderman random teleport finds valid dry landing spot
    let mut tp_grid = TestGrid::new();
    tp_grid.floor(-32, -32, 32, 32, 63, "stone");
    let tp = nether_end::EndermanBehavior::try_random_teleport(&mut tp_grid, [0.5, 64.0, 0.5], &mut rng);
    assert!(tp.is_some());
}
