use super::*;
use crate::config::Config;
use crate::game::{entity, Game};
use crate::net::{offline_uuid, ClientInfo, NewPlayer, Out, Shared};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as AO};
use std::sync::Arc;
use std::time::Instant;

fn env_usize(key: &str, default: usize) -> usize {
    std::env::var(key).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let i = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[i]
}

#[test]
fn hurt_mob_respects_invulnerability_and_dies_after_20_ticks() {
    rine_data::init();
    let zombie = rine_data::get().entities.id("zombie").unwrap() as u16;
    let mut m = MobState::new(zombie);
    m.reseed(100);
    let mut vel = [0.0; 3];
    let r1 = hurt_mob(&mut m, [0.5, 64.0, 0.5], &mut vel, true, false, 6.0, "player_attack", Some(0), Some([2.5, 64.0, 0.5]), 1);
    assert!(r1.applied && r1.took_full && !r1.died);
    assert!(m.health < 20.0);
    // Smaller hit inside 10-tick cooldown is rejected
    let r2 = hurt_mob(&mut m, [0.5, 64.0, 0.5], &mut vel, true, false, 4.0, "player_attack", Some(0), Some([2.5, 64.0, 0.5]), 2);
    assert!(!r2.applied);
    // Lethal hit triggers death
    let r3 = hurt_mob(&mut m, [0.5, 64.0, 0.5], &mut vel, true, false, 100.0, "out_of_world", None, None, 25);
    assert!(r3.applied && r3.died && m.dead);
}

#[test]
fn mob_equipment_armor_weapons_sun_helmet_nbt_and_finalize_spawn() {
    rine_data::init();
    let ents = &rine_data::get().entities;
    let items = &rine_data::get().items;
    let zombie_ty = ents.id("zombie").unwrap() as u16;
    let skel_ty = ents.id("skeleton").unwrap() as u16;
    let pillager_ty = ents.id("pillager").unwrap() as u16;
    let vind_ty = ents.id("vindicator").unwrap() as u16;
    let ws_ty = ents.id("wither_skeleton").unwrap() as u16;
    let piglin_ty = ents.id("piglin").unwrap() as u16;

    // 1. DifficultyInstance curve matches vanilla 26.3
    let d_peace = finalize::DifficultyInstance::new(0, 100_000, 0);
    assert_eq!(d_peace.special_multiplier(), 0.0);
    let d_hard = finalize::DifficultyInstance::new(3, 1_600_000, 3_600_000);
    assert!(d_hard.special_multiplier() > 0.99);

    // 2. Finalize spawn equips Skeleton with bow, Pillager with crossbow, Vindicator with iron axe,
    //    WitherSkeleton with stone sword, and rolls Zombie armor/weapons (including Copper armor / Iron Spear!)
    let mut saw_armor = false;
    let mut saw_weapon = false;
    let mut saw_enchant = false;
    let mut saw_baby_zombie = false;
    for seed in 1..400u64 {
        let mut z = MobState::new(zombie_ty);
        z.reseed(seed as i32);
        let _ = finalize::finalize_mob_spawn(&mut z, 0, d_hard, true, 0);
        if z.is_baby {
            saw_baby_zombie = true;
        }
        if let Some(eq) = z.equip.as_deref() {
            if (equip::SLOT_FEET..=equip::SLOT_HEAD).any(|s| !eq.slots[s].is_empty()) {
                saw_armor = true;
            }
            if !eq.slots[equip::SLOT_MAINHAND].is_empty() {
                saw_weapon = true;
            }
            if eq.slots.iter().any(|s| s.patch.is_some()) {
                saw_enchant = true;
            }
        }
    }
    assert!(saw_armor, "zombies on Hard regional difficulty must spawn with armor");
    assert!(saw_weapon, "zombies on Hard must spawn with iron sword/spear/shovel");
    assert!(saw_enchant, "mob spawn equipment must roll enchantments on Hard");
    assert!(saw_baby_zombie, "zombies must roll 5% baby chance");

    let mut sk = MobState::new(skel_ty);
    sk.reseed(7);
    let _ = finalize::finalize_mob_spawn(&mut sk, 0, d_hard, true, 0);
    assert!(equip::holds_bow(sk.equip.as_deref()), "skeleton must spawn holding a bow");

    let mut pl = MobState::new(pillager_ty);
    pl.reseed(8);
    let _ = finalize::finalize_mob_spawn(&mut pl, 0, d_hard, true, 0);
    assert!(equip::holds_crossbow(pl.equip.as_deref()), "pillager must spawn holding a crossbow");

    let mut vd = MobState::new(vind_ty);
    vd.reseed(9);
    let _ = finalize::finalize_mob_spawn(&mut vd, 0, d_hard, true, 0);
    assert_eq!(vd.equip.as_deref().unwrap().mainhand().item, items.by_name("iron_axe").unwrap().id);

    let mut ws = MobState::new(ws_ty);
    ws.reseed(10);
    let _ = finalize::finalize_mob_spawn(&mut ws, 0, d_hard, true, 0);
    assert_eq!(ws.equip.as_deref().unwrap().mainhand().item, items.by_name("stone_sword").unwrap().id);

    let mut pg = MobState::new(piglin_ty);
    pg.reseed(11);
    let _ = finalize::finalize_mob_spawn(&mut pg, 0, d_hard, true, 0);
    assert!(pg.is_baby || !pg.equip.as_deref().unwrap().mainhand().is_empty());

    // 3. Armor reduces incoming damage & Protection EPF stacks; mainhand sword adds damage bonus
    let mut armored = MobState::new(zombie_ty);
    let mut eq = Box::new(equip::MobEquip::default());
    let mut chest = Stack::new(items.by_name("diamond_chestplate").unwrap().id, 1);
    equip::add_enchantment(&mut chest, "minecraft:protection", 4);
    eq.set_slot(equip::SLOT_CHEST, chest);
    eq.set_slot(equip::SLOT_HEAD, Stack::new(items.by_name("copper_helmet").unwrap().id, 1));
    eq.set_slot(equip::SLOT_MAINHAND, Stack::new(items.by_name("iron_sword").unwrap().id, 1));
    eq.can_pick_up_loot = true;
    armored.equip = Some(eq);

    let (w_dmg, _, _) = equip::mainhand_attack_bonus(armored.equip.as_deref());
    assert!((w_dmg - 5.0).abs() < 1e-4, "iron sword adds +5.0 melee damage, got {w_dmg}");

    let mut unarmored = MobState::new(zombie_ty);
    let mut v1 = [0.0; 3];
    let mut v2 = [0.0; 3];
    hurt_mob(&mut armored, [0.0; 3], &mut v1, true, false, 10.0, "player_attack", None, None, 1);
    hurt_mob(&mut unarmored, [0.0; 3], &mut v2, true, false, 10.0, "player_attack", None, None, 1);
    assert!(armored.health > unarmored.health + 3.0, "diamond chestplate + copper helmet + prot IV must significantly mitigate damage");

    // 4. Helmet protects undead from sun and eventually breaks with EntityEvent 49
    let mut eq_sun = equip::MobEquip::default();
    let helm_id = items.by_name("leather_helmet").unwrap().id;
    let max_d = items.get(helm_id).unwrap().max_damage as u16;
    eq_sun.set_slot(equip::SLOT_HEAD, Stack::damaged(helm_id, 1, max_d - 1));
    assert!(equip::has_sun_helmet(Some(&eq_sun)));
    let mut broke = false;
    let mut rng = 42u64;
    for _ in 0..20 {
        if equip::wear_sun_helmet(&mut eq_sun, &mut rng) == Some(49) {
            broke = true;
            break;
        }
    }
    assert!(broke && !equip::has_sun_helmet(Some(&eq_sun)), "sun helmet must break with event 49");

    // 5. Spawn packet includes C_SET_EQUIPMENT & NBT round-trips equipment + drop_chances + CanPickUpLoot
    let mut e = entity::Ent::new(50, uuid::Uuid::new_v4(), zombie_ty, entity::Kind::Mob(Box::new(armored)), [1.0, 64.0, 1.0], [0.0; 3]);
    let packed = entity::spawn_frame_packed(&e);
    assert!(packed.len() > 40, "spawn_frame_packed must include equipment packet");
    let saved = crate::game::entity_data::save(&e, None);
    assert_eq!(saved.get("CanPickUpLoot"), Some(&rine_protocol::nbt::Tag::Byte(1)));
    assert!(saved.get("equipment").is_some());
    let mut e2 = entity::Ent::new(51, uuid::Uuid::new_v4(), zombie_ty, crate::game::entity_data::other_kind(zombie_ty), [0.0; 3], [0.0; 3]);
    let mut meta2 = crate::game::cmd::EntMeta::default();
    crate::game::entity_data::load(&mut e2, &mut meta2, &saved);
    let entity::Kind::Mob(m2) = &e2.kind else { panic!("expected mob") };
    let eq2 = m2.equip.as_deref().expect("reloaded mob must keep equipment");
    assert!(eq2.can_pick_up_loot);
    assert_eq!(eq2.mainhand().item, items.by_name("iron_sword").unwrap().id);
    assert_eq!(eq2.head().item, items.by_name("copper_helmet").unwrap().id);
    let _ = &mut e;
}

#[test]
fn mob_variants_interactions_breeding_and_special_behaviors() {
    rine_data::init();
    let ents = &rine_data::get().entities;
    let items = &rine_data::get().items;
    let player_uuid = uuid::Uuid::new_v4();

    // 1. Sheep wool color shearing drops matching wool & preserves color in metadata index 18
    let sheep_ty = ents.id("sheep").unwrap() as u16;
    let mut sheep = MobState::new(sheep_ty);
    sheep.variant = 6; // pink
    let shears = Stack::new(items.by_name("shears").unwrap().id, 1);
    let res = interact_mob::interact_mob(&mut sheep, "sheep", player_uuid, &shears);
    assert!(res.handled && sheep.sheared && res.wear_tool);
    assert_eq!(res.drop_items.len(), 1);
    assert_eq!(res.drop_items[0].item, items.by_name("pink_wool").unwrap().id);
    let smeta = sheep.spawn_metadata_raw(10).unwrap();
    assert!(smeta.windows(3).any(|w| w == [18, 0, 0x16]), "sheep meta index 18 must encode pink|sheared (0x16)");

    // 2. Wolf taming, sitting, collar dyeing; Parrot cookie kill; Iron Golem repair; Bucketable fish
    let wolf_ty = ents.id("wolf").unwrap() as u16;
    let mut wolf = MobState::new(wolf_ty);
    let bone = Stack::new(items.by_name("bone").unwrap().id, 1);
    for _ in 0..30 {
        if wolf.tamed {
            break;
        }
        let _ = interact_mob::interact_mob(&mut wolf, "wolf", player_uuid, &bone);
    }
    assert!(wolf.tamed && wolf.max_health == 40.0 && wolf.persistence_required);
    let blue_dye = Stack::new(items.by_name("blue_dye").unwrap().id, 1);
    let dres = interact_mob::interact_mob(&mut wolf, "wolf", player_uuid, &blue_dye);
    assert!(dres.handled && wolf.collar_color == 11);

    let ig_ty = ents.id("iron_golem").unwrap() as u16;
    let mut ig = MobState::new(ig_ty);
    ig.health = 50.0;
    let rres = interact_mob::interact_mob(&mut ig, "iron_golem", player_uuid, &Stack::new(items.by_name("iron_ingot").unwrap().id, 1));
    assert!(rres.handled && (ig.health - 75.0).abs() < 1e-4);

    let cod_ty = ents.id("cod").unwrap() as u16;
    let mut cod = MobState::new(cod_ty);
    let bres = interact_mob::interact_mob(&mut cod, "cod", player_uuid, &Stack::new(items.by_name("water_bucket").unwrap().id, 1));
    assert!(bres.handled && bres.remove_mob && bres.give_item.as_ref().unwrap().item == items.by_name("cod_bucket").unwrap().id);

    // 3. Breeding two cows spawns baby calf + 6000t cooldown
    let cow_ty = ents.id("cow").unwrap() as u16;
    let mut entities = entity::Entities::default();
    let mut ent_meta = ahash::AHashMap::new();
    let mut c1 = entity::Ent::new(1, uuid::Uuid::new_v4(), cow_ty, entity::Kind::Mob(Box::new(MobState::new(cow_ty))), [0.5, 64.0, 0.5], [0.0; 3]);
    let mut c2 = entity::Ent::new(2, uuid::Uuid::new_v4(), cow_ty, entity::Kind::Mob(Box::new(MobState::new(cow_ty))), [1.5, 64.0, 0.5], [0.0; 3]);
    let wheat = Stack::new(items.by_name("wheat").unwrap().id, 1);
    if let entity::Kind::Mob(m) = &mut c1.kind {
        assert!(interact_mob::interact_mob(m, "cow", player_uuid, &wheat).handled);
    }
    if let entity::Kind::Mob(m) = &mut c2.kind {
        assert!(interact_mob::interact_mob(m, "cow", player_uuid, &wheat).handled);
    }
    entities.spawn(c1);
    entities.spawn(c2);
    let mut next_eid = 10;
    interact_mob::tick_mob_breeding(&mut entities, &mut next_eid, &mut ent_meta);
    let baby_cows = entities
        .list
        .iter()
        .filter(|e| e.ty == cow_ty && matches!(&e.kind, entity::Kind::Mob(m) if m.is_baby && m.baby_age == -24_000))
        .count();
    assert_eq!(baby_cows, 1, "two in-love cows must breed 1 baby calf");

    // 4. Witch 85% magic resistance, Closed Shulker +20 armor, Armadillo roll-up damage reduction
    let witch_ty = ents.id("witch").unwrap() as u16;
    let mut witch = MobState::new(witch_ty);
    let mut v = [0.0; 3];
    hurt_mob(&mut witch, [0.0; 3], &mut v, true, false, 10.0, "magic", None, None, 1);
    assert!((witch.max_health - witch.health - 1.5).abs() < 0.05, "witch must reduce magic damage by 85%");

    let shulker_ty = ents.id("shulker").unwrap() as u16;
    let mut sh_closed = MobState::new(shulker_ty);
    sh_closed.shulker_peek = 0;
    let mut sh_open = MobState::new(shulker_ty);
    sh_open.shulker_peek = 30;
    hurt_mob(&mut sh_closed, [0.0; 3], &mut v, true, false, 10.0, "player_attack", None, None, 1);
    hurt_mob(&mut sh_open, [0.0; 3], &mut v, true, false, 10.0, "player_attack", None, None, 1);
    assert!(sh_closed.health > sh_open.health + 4.0, "closed shulker must have +20 bonus armor");

    let arm_ty = ents.id("armadillo").unwrap() as u16;
    let mut arm = MobState::new(arm_ty);
    hurt_mob(&mut arm, [0.0; 3], &mut v, true, false, 4.0, "player_attack", None, Some([1.0, 0.0, 0.0]), 1);
    assert_eq!(arm.armadillo_state, 1, "armadillo must enter rolling state on hit (Vanilla Armadillo.rollUp)");
}

#[test]
fn spider_does_not_sink_into_floor_near_wall_and_frog_and_squid_match_vanilla() {
    rine_data::init();
    let ents = &rine_data::get().entities;
    let blocks = &rine_data::get().blocks;
    let stone = blocks.default_state("stone");
    let water = blocks.parse_state("water[level=0]").unwrap();

    let mut world = crate::game::world::World::new(0, &std::env::temp_dir().to_string_lossy(), false);
    let mut c = rine_world::Chunk::new(rine_world::ChunkPos::new(0, 0));
    for x in 0..16 {
        for z in 0..16 {
            c.set_raw(x, 63, z, stone);
            if x == 5 {
                for y in 64..=67 {
                    c.set_raw(x, y, z, stone);
                }
            }
            if x >= 10 && z >= 6 && z <= 12 {
                for y in 60..=66 {
                    c.set_raw(x, y, z, water);
                }
                c.set_raw(x, 59, z, stone);
            }
        }
    }
    c.finish_bulk();
    rine_world::light::light_chunk(&mut c);
    world.chunks.insert(rine_world::ChunkPos::new(0, 0), crate::game::world::ChunkSlot {
        chunk: Box::new(c),
        frame: None,
        forget_frame: None,
        viewers: Vec::new(),
        idle_since: 0,
        uid: 1,
    });

    let mut cache = ChunkBlockCache::new(&world);
    let players = PlayerIndex::from_players(&[]);
    let grid = MobSpatialGrid::default();

    let spider_ty = ents.id("spider").unwrap() as u16;
    let mut spider = MobState::new(spider_ty);
    spider.reseed(11);
    let mut spos = [4.6, 64.0, 8.5];
    let mut svel = [0.2, -0.08, 0.0];
    let mut srot = [0.0f32; 2];
    let mut sground = true;
    let mut srem = false;
    let sinfo = &ents.list[spider_ty as usize];
    for t in 0..40u64 {
        let _ = tick_mob(
            &mut cache, 0, 11, &mut spos, &mut svel, &mut srot, &mut sground, false, false, false, &mut srem,
            &mut spider, &players, &grid, t, 6000, 2, MobRules::default(),
            sinfo.width as f64, sinfo.height as f64, sinfo.eye_height,
        );
        assert!(spos[1] >= 63.99, "spider sank into floor at tick {t}: pos={spos:?} vel={svel:?}");
        assert!(svel[0].abs() < 1.0 && svel[2].abs() < 1.0, "spider moved wildly: vel={svel:?}");
    }

    let frog_ty = ents.id("frog").unwrap() as u16;
    let fp = profile(frog_ty);
    assert!((fp.land_speed_mult - 0.1).abs() < 1e-6);
    let mut frog = MobState::new(frog_ty);
    frog.move_ctrl.set_wanted_pos(2.5, 64.0, 2.5, 1.0);
    let mut fpos = [8.5, 64.0, 2.5];
    let mut fvel = [0.0; 3];
    let mut frot = [0.0f32; 2];
    let mut fground = true;
    let mut frem = false;
    let finfo = &ents.list[frog_ty as usize];
    let _ = tick_mob(
        &mut cache, 1, 12, &mut fpos, &mut fvel, &mut frot, &mut fground, false, false, false, &mut frem,
        &mut frog, &players, &grid, 1, 6000, 2, MobRules::default(),
        finfo.width as f64, finfo.height as f64, finfo.eye_height,
    );
    assert!(frog.speed <= 0.11, "frog land speed must be ~0.1, got {}", frog.speed);

    let zombie_ty = ents.id("zombie").unwrap() as u16;
    let mut bz = MobState::new(zombie_ty);
    bz.is_baby = true;
    bz.sent_is_baby = true;
    let mut zpos = [2.5, 64.0, 2.5];
    let mut zvel = [0.0; 3];
    let mut zrot = [0.0f32; 2];
    let mut zground = true;
    let mut zrem = false;
    let zinfo = &ents.list[zombie_ty as usize];
    for t in 0..10u64 {
        let _ = tick_mob(
            &mut cache, 2, 13, &mut zpos, &mut zvel, &mut zrot, &mut zground, false, false, false, &mut zrem,
            &mut bz, &players, &grid, t, 18000, 2, MobRules::default(),
            zinfo.width as f64 * 0.5, zinfo.height as f64 * 0.5, zinfo.eye_height * 0.5,
        );
    }
    assert!(bz.is_baby, "baby zombie must never grow up");
    assert!((profile(ents.id("chicken").unwrap() as u16).baby_speed_mult - 1.0).abs() < 1e-6);

    let gs_ty = ents.id("glow_squid").unwrap() as u16;
    let mut gs = MobState::new(gs_ty);
    gs.reseed(14);
    let mut gpos = [12.5, 63.0, 9.5];
    let mut gvel = [0.0; 3];
    let mut grot = [0.0f32; 2];
    let mut gground = false;
    let mut grem = false;
    let hr = hurt_mob(&mut gs, gpos, &mut gvel, false, false, 2.0, "player_attack", Some(0), Some([11.0, 63.0, 9.5]), 1);
    assert!(hr.applied && hr.squirt_ink && gs.dark_ticks == 100);
    let mut saw_anim_synch = false;
    let ginfo = &ents.list[gs_ty as usize];
    for t in 2..80u64 {
        let o = tick_mob(
            &mut cache, 3, 14, &mut gpos, &mut gvel, &mut grot, &mut gground, false, false, false, &mut grem,
            &mut gs, &players, &grid, t, 6000, 2, MobRules::default(),
            ginfo.width as f64, ginfo.height as f64, ginfo.eye_height,
        );
        if o.entity_event == Some(19) {
            saw_anim_synch = true;
        }
    }
    assert!(saw_anim_synch, "squid must emit vanilla SQUID_ANIM_SYNCH (19) during tentacle cycle");
    assert!(gs.dark_ticks < 100, "glow_squid dark_ticks must count down each tick");
}

#[test]
fn spawn_attack_noai_and_creeper_swell_work_end_to_end() {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-ai-int-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let config = Config { world_dir: dir.to_string_lossy().into_owned(), plugins_dir: dir.join("plugins").to_string_lossy().into_owned(), ..Config::default() };
    let (new_tx, new_rx) = crossbeam_channel::unbounded();
    let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
    let shared = Arc::new(Shared { config, online: AtomicUsize::new(0), new_players: new_tx, wake: wake_tx, config_frames: Vec::new() });
    let mut g = Game::new(shared.clone(), new_rx, wake_rx, Arc::new(AtomicBool::new(true)));
    g.day_time = 15000;

    let sc = rine_world::ChunkPos::of_block(g.spawn[0] as i32, g.spawn[2] as i32);
    for dx in -2..=2 {
        for dz in -2..=2 {
            g.world.request(rine_world::ChunkPos::new(sc.x + dx, sc.z + dz));
        }
    }
    while g.world.chunks.len() < 25 {
        let t = g.tick;
        g.world.collect_loaded(t);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }

    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
    let (_in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
    let _ = shared.new_players.send(NewPlayer {
        uuid: offline_uuid("ai_tester"),
        name: "ai_tester".to_string(),
        properties: Vec::new(),
        info: ClientInfo { view_distance: 6, ..Default::default() },
        addr: "127.0.0.1:1".parse().unwrap(),
        inbound: in_rx,
        outbound: tx,
        alive: Arc::new(AtomicBool::new(true)),
        backlog: Arc::new(AtomicUsize::new(0)),
        saved: None,
    });
    g.do_tick();
    let (slot, ppos) = {
        let p = g.players.iter().flatten().next().unwrap();
        (p.slot, p.pos)
    };
    let px = ppos[0].floor() as i32;
    let py = ppos[1].floor() as i32;
    let pz = ppos[2].floor() as i32;
    for dx in -6..=6 {
        for dz in -6..=6 {
            g.world.set_block(rine_protocol::BlockPos::new(px + dx, py - 1, pz + dz), rine_data::get().blocks.default_state("stone"));
            for dy in 0..4 {
                g.world.set_block(rine_protocol::BlockPos::new(px + dx, py + dy, pz + dz), 0);
            }
        }
    }

    let pig_ty = rine_data::get().entities.id("pig").unwrap() as u16;
    let pig_eid = entity::spawn_mob(&mut g, pig_ty, [px as f64 + 2.5, py as f64, pz as f64 + 0.5]);
    g.player(slot).unwrap().attack_ticks = 20;
    crate::game::interact::attack(&mut g, slot, pig_eid);
    let pig_ent = g.entities.get(pig_eid).unwrap();
    let entity::Kind::Mob(pig_m) = &pig_ent.kind else { panic!("expected Mob") };
    assert!(pig_m.health < 10.0, "pig should take damage from player attack");
    assert!(pig_ent.vel[0] > 0.0, "pig should receive knockback away from attacker");

    for _ in 0..3 {
        for _ in 0..25 {
            g.do_tick();
        }
        if g.entities.get(pig_eid).is_none() {
            break;
        }
        g.player(slot).unwrap().attack_ticks = 20;
        crate::game::interact::attack(&mut g, slot, pig_eid);
    }

    let zombie_ty = rine_data::get().entities.id("zombie").unwrap() as u16;
    let z_eid = entity::spawn_mob(&mut g, zombie_ty, [px as f64 - 2.5, py as f64, pz as f64 + 0.5]);
    if let Some(i) = g.entities.slot_of(z_eid) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[i].kind {
            m.no_ai = true;
        }
    }
    let z_start = g.entities.get(z_eid).unwrap().pos;
    for _ in 0..10 {
        g.do_tick();
    }
    let z_end = g.entities.get(z_eid).unwrap().pos;
    assert!((z_end[0] - z_start[0]).abs() < 1e-6 && (z_end[2] - z_start[2]).abs() < 1e-6, "NoAI mob must stay still");

    let creeper_ty = rine_data::get().entities.id("creeper").unwrap() as u16;
    let c_eid = entity::spawn_mob(&mut g, creeper_ty, [ppos[0] + 1.5, py as f64, ppos[2]]);
    let mut exploded = false;
    for _ in 0..80 {
        g.do_tick();
        if g.entities.get(c_eid).is_none() {
            exploded = true;
            break;
        }
    }
    assert!(exploded, "creeper next to survival player should swell and explode");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn skeleton_fires_arrow_and_cow_tempts_to_wheat() {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-ai-range-tempt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let config = Config {
        world_dir: dir.to_string_lossy().into_owned(),
        plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
        ..Config::default()
    };
    let (new_tx, new_rx) = crossbeam_channel::unbounded();
    let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
    let shared = Arc::new(Shared { config, online: AtomicUsize::new(0), new_players: new_tx, wake: wake_tx, config_frames: Vec::new() });
    let mut g = Game::new(shared.clone(), new_rx, wake_rx, Arc::new(AtomicBool::new(true)));
    g.day_time = 15000;
    if let Some(idx) = crate::game::cmd::rules::GameRules::index("spawn_mobs") {
        g.rules.set(idx, crate::game::cmd::rules::Value::Bool(false));
    }

    let sc = rine_world::ChunkPos::of_block(g.spawn[0] as i32, g.spawn[2] as i32);
    for dx in -2..=2 {
        for dz in -2..=2 {
            g.world.request(rine_world::ChunkPos::new(sc.x + dx, sc.z + dz));
        }
    }
    while g.world.chunks.len() < 25 {
        let t = g.tick;
        g.world.collect_loaded(t);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }

    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
    let (_in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
    let _ = shared.new_players.send(NewPlayer {
        uuid: offline_uuid("ranged_tester"),
        name: "ranged_tester".to_string(),
        properties: Vec::new(),
        info: ClientInfo { view_distance: 6, ..Default::default() },
        addr: "127.0.0.1:1".parse().unwrap(),
        inbound: in_rx,
        outbound: tx,
        alive: Arc::new(AtomicBool::new(true)),
        backlog: Arc::new(AtomicUsize::new(0)),
        saved: None,
    });
    g.do_tick();

    let (slot, ppos) = {
        let p = g.players.iter().flatten().next().unwrap();
        (p.slot, p.pos)
    };
    let px = ppos[0].floor() as i32;
    let py = ppos[1].floor() as i32;
    let pz = ppos[2].floor() as i32;
    let stone = rine_data::get().blocks.default_state("stone");
    for dx in -10..=10 {
        for dz in -10..=10 {
            g.world.set_block(rine_protocol::BlockPos::new(px + dx, py - 1, pz + dz), stone);
            for dy in 0..4 {
                g.world.set_block(rine_protocol::BlockPos::new(px + dx, py + dy, pz + dz), 0);
            }
        }
    }

    let wheat = rine_data::get().items.by_name("wheat").unwrap().id;
    if let Some(p) = g.player(slot) {
        p.held = 0;
        p.inv.slots[36] = Stack::new(wheat, 1);
    }

    let skel_ty = rine_data::get().entities.id("skeleton").unwrap() as u16;
    let sk_eid = entity::spawn_mob(&mut g, skel_ty, [ppos[0] + 6.0, py as f64, ppos[2]]);
    if let Some(si) = g.entities.slot_of(sk_eid) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            let diff = finalize::DifficultyInstance::new(2, 15000, 0);
            let _ = finalize::finalize_mob_spawn(m, 0, diff, false, 0);
        }
    }
    let cow_ty = rine_data::get().entities.id("cow").unwrap() as u16;
    let cow_eid = entity::spawn_mob(&mut g, cow_ty, [ppos[0] - 5.0, py as f64, ppos[2]]);

    let mut saw_arrow = false;
    let mut cow_moved_toward_player = false;
    for _ in 0..80 {
        if let Some(p) = g.player(slot) {
            p.health = 20.0;
            p.dead = false;
        }
        g.do_tick();
        if g.entities.list.iter().any(|e| matches!(e.kind, entity::Kind::Arrow { .. })) {
            saw_arrow = true;
        }
        if let Some(cow) = g.entities.get(cow_eid) {
            if cow.pos[0] > ppos[0] - 4.7 {
                cow_moved_toward_player = true;
            }
        }
    }
    assert!(saw_arrow, "skeleton with bow should fire an arrow projectile");
    assert!(cow_moved_toward_player, "cow should move toward player holding wheat");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore]
fn bench_entities_ai() {
    rine_data::init();
    let mob_count = env_usize("RINE_BENCH_MOBS", 1000);
    let viewers = env_usize("RINE_BENCH_VIEWERS", 10);
    let ticks = env_usize("RINE_BENCH_TICKS", 200);
    let dir = std::env::temp_dir().join(format!("rine-bench-ai-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);

    let config = Config { world_dir: dir.to_string_lossy().into_owned(), plugins_dir: dir.join("plugins").to_string_lossy().into_owned(), ..Config::default() };
    let (new_tx, new_rx) = crossbeam_channel::unbounded();
    let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
    let shared = Arc::new(Shared { config, online: AtomicUsize::new(0), new_players: new_tx, wake: wake_tx, config_frames: Vec::new() });
    let running = Arc::new(AtomicBool::new(true));
    let mut g = Game::new(shared.clone(), new_rx, wake_rx, running);
    g.day_time = 15000;
    if let Some(idx) = crate::game::cmd::rules::GameRules::index("spawn_mobs") {
        g.rules.set(idx, crate::game::cmd::rules::Value::Bool(false));
    }

    let sc = rine_world::ChunkPos::of_block(g.spawn[0] as i32, g.spawn[2] as i32);
    let r = 8;
    for dx in -r..=r {
        for dz in -r..=r {
            g.world.request(rine_world::ChunkPos::new(sc.x + dx, sc.z + dz));
        }
    }
    while g.world.chunks.len() < ((2 * r + 1) * (2 * r + 1)) as usize {
        let t = g.tick;
        g.world.collect_loaded(t);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }

    let mut keep_rx = Vec::new();
    for i in 0..viewers {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
        keep_rx.push(_in_tx);
        let bl = Arc::new(AtomicUsize::new(0));
        let bl2 = bl.clone();
        std::thread::spawn(move || {
            while let Some(o) = rx.blocking_recv() {
                if let Out::Batch(v) = o {
                    let n: usize = v.iter().map(|b| b.len()).sum();
                    bl2.fetch_sub(n, AO::Relaxed);
                }
            }
        });
        let _ = shared.new_players.send(NewPlayer {
            uuid: offline_uuid(&format!("aibench{i}")),
            name: format!("aibench{i}"),
            properties: Vec::new(),
            info: ClientInfo { view_distance: 10, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: bl,
            saved: None,
        });
    }
    g.do_tick();
    for (i, p) in g.players.iter_mut().flatten().enumerate() {
        let angle = (i as f64) * std::f64::consts::TAU / (viewers.max(1) as f64);
        let vx = g.spawn[0] + angle.cos() * 24.0;
        let vz = g.spawn[2] + angle.sin() * 24.0;
        let cp = rine_world::ChunkPos::of_block(vx.floor() as i32, vz.floor() as i32);
        let vy = g
            .world
            .chunks
            .get(&cp)
            .map(|s| s.chunk.world_surface[(vx.floor() as usize & 15) + (vz.floor() as usize & 15) * 16] as f64 + MIN_Y as f64)
            .unwrap_or(g.spawn[1]);
        p.pos = [vx, vy, vz];
    }

    let types = &rine_data::get().entities;
    let mob_tys = [
        types.id("zombie").unwrap() as u16,
        types.id("skeleton").unwrap() as u16,
        types.id("creeper").unwrap() as u16,
        types.id("spider").unwrap() as u16,
        types.id("pig").unwrap() as u16,
        types.id("cow").unwrap() as u16,
    ];
    for i in 0..mob_count {
        let ty = mob_tys[i % mob_tys.len()];
        let angle = (i as f64) * 0.37;
        let dist = 4.0 + (i as f64 / mob_count.max(1) as f64) * 60.0;
        let x = g.spawn[0] + angle.cos() * dist;
        let z = g.spawn[2] + angle.sin() * dist;
        let cp = rine_world::ChunkPos::of_block(x.floor() as i32, z.floor() as i32);
        let y = g
            .world
            .chunks
            .get(&cp)
            .map(|s| s.chunk.world_surface[(x.floor() as usize & 15) + (z.floor() as usize & 15) * 16] as f64 + MIN_Y as f64)
            .unwrap_or(g.spawn[1]);
        entity::spawn_mob(&mut g, ty, [x, y, z]);
    }

    let mut samples = Vec::with_capacity(ticks);
    let wall0 = Instant::now();
    for _ in 0..ticks {
        for p in g.players.iter_mut().flatten() {
            p.unacked = 0;
            p.health = 20.0;
            p.dead = false;
        }
        let t0 = Instant::now();
        g.do_tick();
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let wall = wall0.elapsed().as_secs_f64();
    let (mut alive, mut chasing, mut pathing) = (0usize, 0usize, 0usize);
    for e in &g.entities.list {
        if !e.removed {
            if let entity::Kind::Mob(m) = &e.kind {
                alive += 1;
                if m.target.is_some() {
                    chasing += 1;
                }
                if m.nav.path.is_some() {
                    pathing += 1;
                }
            }
        }
    }
    samples.sort_by(|a, b| a.total_cmp(b));
    let over50 = samples.iter().filter(|&&x| x > 50.0).count();
    println!(
        "RESULT mobs={mob_count} viewers={viewers} ticks={ticks} wall={wall:.2}s tick_ms p50={:.2} p90={:.2} p99={:.2} max={:.2} over50ms={over50} alive={alive} chasing={chasing} pathing={pathing}",
        percentile(&samples, 0.5),
        percentile(&samples, 0.9),
        percentile(&samples, 0.99),
        samples.last().copied().unwrap_or(0.0),
    );
    let _ = std::fs::remove_dir_all(&dir);
}

pub(crate) fn make_flat_game(tag: &str) -> (Game, usize, std::path::PathBuf, crossbeam_channel::Sender<bytes::BytesMut>) {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-ent-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let config = Config {
        world_dir: dir.to_string_lossy().into_owned(),
        plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
        ..Config::default()
    };
    let (new_tx, new_rx) = crossbeam_channel::unbounded();
    let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
    let shared = Arc::new(Shared { config, online: AtomicUsize::new(0), new_players: new_tx, wake: wake_tx, config_frames: Vec::new() });
    let running = Arc::new(AtomicBool::new(true));
    let mut g = Game::new(shared.clone(), new_rx, wake_rx, running);
    g.day_time = 15000;
    if let Some(idx) = crate::game::cmd::rules::GameRules::index("spawn_mobs") {
        g.rules.set(idx, crate::game::cmd::rules::Value::Bool(false));
    }
    let stone = rine_data::get().blocks.default_state("stone");
    for cx in -2..=2 {
        for cz in -2..=2 {
            let cp = rine_world::ChunkPos::new(cx, cz);
            let mut c = rine_world::Chunk::new(cp);
            for x in 0..16 {
                for z in 0..16 {
                    c.set_raw(x, 63, z, stone);
                }
            }
            c.finish_bulk();
            g.world.chunks.insert(cp, crate::game::world::ChunkSlot {
                chunk: Box::new(c),
                frame: None,
                forget_frame: None,
                viewers: Vec::new(),
                idle_since: 0,
                uid: 1,
            });
        }
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
    let (in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
    let bl = Arc::new(AtomicUsize::new(0));
    let bl2 = bl.clone();
    std::thread::spawn(move || {
        while let Some(o) = rx.blocking_recv() {
            if let Out::Batch(v) = o {
                let n: usize = v.iter().map(|b| b.len()).sum();
                bl2.fetch_sub(n, AO::Relaxed);
            }
        }
    });
    let _ = shared.new_players.send(NewPlayer {
        uuid: offline_uuid(&format!("tester_{tag}")),
        name: format!("tester_{tag}"),
        properties: Vec::new(),
        info: ClientInfo { view_distance: 8, ..Default::default() },
        addr: "127.0.0.1:1".parse().unwrap(),
        inbound: in_rx,
        outbound: tx,
        alive: Arc::new(AtomicBool::new(true)),
        backlog: bl,
        saved: None,
    });
    g.do_tick();
    let slot = g.players.iter().flatten().next().unwrap().slot;
    if let Some(p) = g.player(slot) {
        p.pos = [0.5, 64.0, 0.5];
        p.gamemode = 1;
    }
    (g, slot, dir, in_tx)
}

#[test]
fn all_161_vanilla_entities_classify_and_tick_cleanly() {
    let (mut g, _slot, dir, _keep) = make_flat_game("all161");
    let types = &rine_data::get().entities;
    assert!(types.list.len() >= 150, "expected full vanilla 26.3 entity registry, got {}", types.list.len());

    let mut simulated = 0usize;
    for t in &types.list {
        let name = t.name.as_str();
        if matches!(name, "player" | "item" | "tnt" | "falling_block") {
            continue;
        }
        let ty = t.id as u16;
        let k = crate::game::entity_data::other_kind(ty);
        assert!(
            !matches!(k, entity::Kind::Other { .. }),
            "entity `{name}` (id={ty}) fell back to inert Kind::Other!"
        );
        let x = ((simulated % 16) as f64) * 1.5 - 12.0;
        let z = ((simulated / 16) as f64) * 1.5 - 12.0;
        entity::spawn_mob(&mut g, ty, [x, 64.0, z]);
        simulated += 1;
    }
    assert!(simulated >= 150);

    for _ in 0..30 {
        g.do_tick();
    }
    for e in &g.entities.list {
        assert!(e.pos.iter().all(|v| v.is_finite()), "NaN/Inf pos in entity {:?}", e.info().name);
        assert!(e.vel.iter().all(|v| v.is_finite()), "NaN/Inf vel in entity {:?}", e.info().name);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn vanilla_farm_behaviors_work_end_to_end() {
    let (mut g, _slot, dir, _keep) = make_flat_game("farms");
    let ents = &rine_data::get().entities;
    let ty = |n: &str| ents.id(n).unwrap() as u16;

    let golem_eid = entity::spawn_mob(&mut g, ty("iron_golem"), [8.5, 64.0, 8.5]);
    let zomb_eid = entity::spawn_mob(&mut g, ty("zombie"), [9.8, 64.0, 8.5]);

    let em_eid = entity::spawn_mob(&mut g, ty("enderman"), [-8.5, 64.0, 8.5]);
    let mite_eid = entity::spawn_mob(&mut g, ty("endermite"), [-6.5, 64.0, 8.5]);

    let cr_eid = entity::spawn_mob(&mut g, ty("creeper"), [8.5, 64.0, -8.5]);
    let _cat_eid = entity::spawn_mob(&mut g, ty("cat"), [7.0, 64.0, -8.5]);

    let lc_eid = entity::spawn_mob(&mut g, ty("creeper"), [-12.5, 64.0, -12.5]);
    let lp_eid = entity::spawn_mob(&mut g, ty("pig"), [-12.0, 64.0, -12.5]);
    let lv_eid = entity::spawn_mob(&mut g, ty("villager"), [-13.0, 64.0, -12.5]);
    let _bolt = entity::spawn_mob(&mut g, ty("lightning_bolt"), [-12.5, 64.0, -12.5]);

    let hmc_eid = entity::spawn_mob(&mut g, ty("hopper_minecart"), [0.5, 64.0, 12.5]);
    let stone = rine_data::get().blocks.default_state("stone");
    crate::game::redstone::set_block(&mut g, rine_protocol::BlockPos::new(0, 65, 12), stone);
    let coal = rine_data::get().items.by_name("coal").unwrap().id;
    entity::spawn_item(&mut g, [0.5, 65.2, 12.5], [0.0; 3], crate::stack::Stack::new(coal, 1), 10);

    let boat_eid = entity::spawn_mob(&mut g, ty("oak_boat"), [14.5, 64.0, 0.5]);
    let cow_eid = entity::spawn_mob(&mut g, ty("cow"), [14.5, 64.0, 0.5]);
    assert!(super::effects::mount_entity(&mut g.entities, |_| false, cow_eid, boat_eid));

    let slime_eid = entity::spawn_mob(&mut g, ty("slime"), [-14.5, 64.0, 0.5]);
    if let Some(si) = g.entities.slot_of(slime_eid) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.set_slime_size(4);
            m.health = 1.0;
        }
    }
    let mut s_rng = 42u64;
    super::effects::handle_mob_death(&mut g, slime_eid, ty("slime"), [-14.5, 64.0, 0.5], &mut s_rng, false, false, 4);

    let mut zomb_damaged = false;
    let mut enderman_targeted_mite = false;
    for _ in 0..45 {
        g.do_tick();
        if let Some(z) = g.entities.get(zomb_eid) {
            if let entity::Kind::Mob(m) = &z.kind {
                if m.health < m.max_health {
                    zomb_damaged = true;
                }
            }
        } else {
            zomb_damaged = true;
        }
        if let Some(em) = g.entities.get(em_eid) {
            if let entity::Kind::Mob(m) = &em.kind {
                if m.target == Some(super::goals::MobTarget::Mob(mite_eid)) {
                    enderman_targeted_mite = true;
                }
            }
        }
    }
    let _ = (golem_eid, hmc_eid);

    assert!(zomb_damaged, "Iron Golem should damage/kill adjacent Zombie");
    assert!(enderman_targeted_mite, "Enderman should target nearby Endermite");
    let cr_x = g.entities.get(cr_eid).map_or(0.0, |e| e.pos[0]);
    assert!(cr_x > 9.0, "Creeper should flee away from Cat (x={cr_x})");

    let lc_powered = g.entities.get(lc_eid).is_some_and(|e| matches!(&e.kind, entity::Kind::Mob(m) if m.powered));
    assert!(lc_powered, "Lightning bolt must charge Creeper");
    assert!(g.entities.get(lp_eid).is_none(), "Lightning bolt must replace Pig");
    assert!(g.entities.get(lv_eid).is_none(), "Lightning bolt must replace Villager");
    assert!(g.entities.list.iter().any(|e| !e.removed && e.ty == ty("zombified_piglin")), "Pig struck by lightning must become Zombified Piglin");
    assert!(g.entities.list.iter().any(|e| !e.removed && e.ty == ty("witch")), "Villager struck by lightning must become Witch");
    assert!(!g.entities.list.iter().any(|e| !e.removed && matches!(&e.kind, entity::Kind::Item { stack, .. } if stack.item == coal)), "Hopper minecart must suck coal through full stone block");
    let small_slimes = g.entities.list.iter().filter(|e| !e.removed && e.ty == ty("slime") && matches!(&e.kind, entity::Kind::Mob(m) if m.slime_size == 2)).count();
    assert!((2..=4).contains(&small_slimes), "Size-4 slime must split into 2..=4 size-2 slimes, got {small_slimes}");
    assert!(super::effects::dismount_entity(&mut g.entities, cow_eid), "Mounted cow should dismount cleanly");

    let mut sc_count = 0usize;
    for cx in -10..10 {
        for cz in -10..10 {
            if super::spawn::is_slime_chunk(123456789, cx, cz) {
                sc_count += 1;
            }
        }
    }
    assert!((20..=70).contains(&sc_count), "Slime chunk density should be ~10% (40/400), got {sc_count}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore]
fn bench_farms_and_vehicles() {
    let (mut g, _slot, dir, _keep) = make_flat_game("benchfv");
    let ents = &rine_data::get().entities;
    let mix = [
        "zombie", "skeleton", "creeper", "spider", "enderman", "iron_golem",
        "villager", "sheep", "chicken", "phantom", "blaze", "ghast",
        "cod", "slime", "shulker", "warden", "wither",
    ];
    let mob_n = env_usize("RINE_BENCH_MOBS", 1000);
    let cart_n = env_usize("RINE_BENCH_CARTS", 1000);
    let ticks = env_usize("RINE_BENCH_TICKS", 200);
    for i in 0..mob_n {
        let ty = ents.id(mix[i % mix.len()]).unwrap() as u16;
        let a = (i as f64) * 0.41;
        let r = 3.0 + (i as f64 / mob_n.max(1) as f64) * 24.0;
        entity::spawn_mob(&mut g, ty, [a.cos() * r, 64.0, a.sin() * r]);
    }
    let mc_ty = ents.id("minecart").unwrap() as u16;
    for i in 0..cart_n {
        let gx = ((i / 4) % 25) as f64 - 12.0;
        let gz = ((i / 100) as f64) * 2.0 - 10.0;
        let eid = entity::spawn_mob(&mut g, mc_ty, [gx + (i % 4) as f64 * 0.08, 64.0, gz]);
        if let Some(si) = g.entities.slot_of(eid) {
            g.entities.list[si].vel = [0.25, 0.0, 0.0];
        }
    }
    let mut samples = Vec::with_capacity(ticks);
    let wall0 = Instant::now();
    for _ in 0..ticks {
        let t0 = Instant::now();
        g.do_tick();
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let wall = wall0.elapsed().as_secs_f64();
    samples.sort_by(|a, b| a.total_cmp(b));
    let over50 = samples.iter().filter(|&&x| x > 50.0).count();
    println!(
        "RESULT_FV mobs={mob_n} carts={cart_n} ticks={ticks} wall={wall:.2}s tick_ms p50={:.2} p90={:.2} p99={:.2} max={:.2} over50ms={over50}",
        percentile(&samples, 0.5),
        percentile(&samples, 0.9),
        percentile(&samples, 0.99),
        samples.last().copied().unwrap_or(0.0),
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mob_equipment_armor_weapons_sun_helmet_pickup_and_nbt() {
    rine_data::init();
    let d = rine_data::get();
    let item_id = |n: &str| d.items.by_name(n).unwrap().id;
    let zombie_ty = d.entities.id("zombie").unwrap() as u16;

    // 1. Armor + Protection reduction + weapon attack bonus + 26.3 spears
    let mut eq = super::equip::MobEquip::default();
    eq.set_slot(super::equip::SLOT_HEAD, crate::stack::Stack::new(item_id("iron_helmet"), 1));
    eq.set_slot(super::equip::SLOT_CHEST, crate::stack::Stack::new(item_id("iron_chestplate"), 1));
    eq.set_slot(super::equip::SLOT_LEGS, crate::stack::Stack::new(item_id("iron_leggings"), 1));
    eq.set_slot(super::equip::SLOT_FEET, crate::stack::Stack::new(item_id("iron_boots"), 1));
    super::equip::add_enchantment(&mut eq.slots[super::equip::SLOT_CHEST], "minecraft:protection", 4);
    let mut sword = crate::stack::Stack::new(item_id("iron_sword"), 1);
    super::equip::add_enchantment(&mut sword, "minecraft:sharpness", 2);
    eq.set_slot(super::equip::SLOT_MAINHAND, sword);

    let (armor, tough, _kb, epf) = super::equip::armor_stats(0.0, 0.0, Some(&eq), "player_attack");
    assert!((armor - 15.0).abs() < 0.01, "full iron armor must be 15.0, got {armor}");
    let reduced = super::equip::apply_armor_and_protection(10.0, armor, tough, epf, false);
    assert!((reduced - 5.04).abs() < 0.02, "iron (15 armor) + Prot IV (EPF 4) must reduce 10.0 dmg to exact vanilla 5.04, got {reduced}");

    let (atk_bonus, _kb_bonus, _fire_sec) = super::equip::mainhand_attack_bonus(Some(&eq));
    assert!(atk_bonus > 5.0, "iron sword + Sharpness II bonus should be > 5.0, got {atk_bonus}");

    // 26.3 copper armor + copper/iron spears recognized by combat_data (golden_spear has 0.0 bonus in vanilla 26.3)
    assert!(crate::combat_data::item(item_id("copper_chestplate")).armor() > 0.0);
    assert!((crate::combat_data::item(item_id("copper_spear")).attack_damage_mod() - 1.0).abs() < 0.01);
    assert!((crate::combat_data::item(item_id("iron_spear")).attack_damage_mod() - 2.0).abs() < 0.01);
    assert!((crate::combat_data::item(item_id("golden_spear")).attack_damage_mod() - 0.0).abs() < 0.01);

    // Network C_SET_EQUIPMENT packet non-empty
    let pkt = super::equip::spawn_equipment_packet_raw(42, &eq);
    assert!(pkt.is_some() && !pkt.unwrap().is_empty());

    // 2. Helmet sunlight protection & wear-to-break (entity event 49)
    let mut rng = 777u64;
    assert!(super::equip::has_sun_helmet(Some(&eq)));
    let mut broke = false;
    for _ in 0..400 {
        if super::equip::wear_sun_helmet(&mut eq, &mut rng).is_some() {
            broke = true;
            break;
        }
    }
    assert!(broke, "sunlight helmet must eventually break");
    assert!(!super::equip::has_sun_helmet(Some(&eq)));

    // 3. CanPickUpLoot ground pickup & armor upgrade
    let (mut g, _slot, dir, _keep) = make_flat_game("equip_pickup");
    let zeid = entity::spawn_mob(&mut g, zombie_ty, [0.5, 64.0, 0.5]);
    if let Some(si) = g.entities.slot_of(zeid) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            let mut zeq = Box::new(super::equip::MobEquip::default());
            zeq.can_pick_up_loot = true;
            zeq.set_slot(super::equip::SLOT_HEAD, crate::stack::Stack::new(item_id("leather_helmet"), 1));
            m.equip = Some(zeq);
        }
    }
    entity::spawn_item(&mut g, [0.5, 64.0, 0.5], [0.0; 3], crate::stack::Stack::new(item_id("iron_sword"), 1), 0);
    entity::spawn_item(&mut g, [0.5, 64.0, 0.5], [0.0; 3], crate::stack::Stack::new(item_id("iron_helmet"), 1), 0);
    super::equip::tick_mob_item_pickup(&mut g.entities, &mut g.next_eid, true);
    super::equip::tick_mob_item_pickup(&mut g.entities, &mut g.next_eid, true);
    let (mh, hd, persistent) = match &g.entities.get(zeid).unwrap().kind {
        entity::Kind::Mob(m) => {
            let eq = m.equip.as_ref().unwrap();
            (eq.slots[super::equip::SLOT_MAINHAND].item, eq.slots[super::equip::SLOT_HEAD].item, m.persistence_required)
        }
        _ => unreachable!(),
    };
    assert_eq!(mh, item_id("iron_sword"), "zombie must pick up iron sword");
    assert_eq!(hd, item_id("iron_helmet"), "zombie must upgrade leather helmet to iron helmet");
    assert!(persistent, "picking up loot must mark mob persistence_required");

    // 4. NBT save/load round-trip preserves equipment, drop_chances, and CanPickUpLoot
    let zent = g.entities.get(zeid).unwrap();
    let meta = g.ent_meta.get(&zeid).cloned().unwrap_or_default();
    let nbt = crate::game::entity_data::save(zent, Some(&meta));
    let mut loaded = entity::Ent::new(999, uuid::Uuid::new_v4(), zombie_ty, crate::game::entity_data::other_kind(zombie_ty), [0.0; 3], [0.0; 3]);
    let mut lmeta = crate::game::cmd::EntMeta::default();
    crate::game::entity_data::load(&mut loaded, &mut lmeta, &nbt);
    if let entity::Kind::Mob(lm) = loaded.kind {
        let leq = lm.equip.expect("loaded zombie must have equipment");
        assert!(leq.can_pick_up_loot);
        assert_eq!(leq.slots[super::equip::SLOT_MAINHAND].item, item_id("iron_sword"));
        assert_eq!(leq.slots[super::equip::SLOT_HEAD].item, item_id("iron_helmet"));
    } else {
        panic!("expected Mob");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn finalize_spawn_armor_weapons_variants_and_riders() {
    rine_data::init();
    let d = rine_data::get();
    let ty = |n: &str| d.entities.id(n).unwrap() as u16;
    let item_id = |n: &str| d.items.by_name(n).unwrap().id;
    let diff = super::finalize::DifficultyInstance::new(3, 72_000, 3_600_000); // Hard, full moon, max inhabited

    // Zombies: armor (including 26.3 copper), weapons (sword/spear/shovel), baby, chicken jockey
    let mut z_armored = 0usize;
    let mut z_copper = 0usize;
    let mut z_weapons = 0usize;
    let mut z_babies = 0usize;
    for i in 0..400i32 {
        let mut m = MobState::new(ty("zombie"));
        m.reseed(i + 1);
        let _ = super::finalize::finalize_mob_spawn(&mut m, 0, diff, true, 0);
        if m.is_baby { z_babies += 1; }
        if let Some(eq) = m.equip.as_deref() {
            if !eq.slots[super::equip::SLOT_MAINHAND].is_empty() { z_weapons += 1; }
            for s in 2..=5 {
                let it = eq.slots[s].item;
                if it != 0 {
                    z_armored += 1;
                    if let Some(info) = d.items.get(it) {
                        if info.name.contains("copper_") { z_copper += 1; }
                    }
                    break;
                }
            }
        }
    }
    assert!((30..=95).contains(&z_armored), "Hard zombies must roll ~15% armor (expected ~60/400, got {z_armored}/400)");
    assert!(z_copper > 5, "26.3 zombies must roll copper armor tier (got {z_copper}/400)");
    assert!(z_weapons > 5, "Hard zombies must roll weapons (got {z_weapons}/400)");
    assert!(z_babies > 5, "zombies must roll ~5% baby chance (got {z_babies}/400)");

    // Skeleton: always holds bow
    let mut skel = MobState::new(ty("skeleton"));
    skel.reseed(123);
    let _ = super::finalize::finalize_mob_spawn(&mut skel, 0, diff, true, 0);
    assert_eq!(skel.equip.as_deref().unwrap().slots[super::equip::SLOT_MAINHAND].item, item_id("bow"));

    // Slime: sizes in {1, 2, 4} and HP = size^2
    let mut seen_sizes = [false; 5];
    for i in 0..80i32 {
        let mut sm = MobState::new(ty("slime"));
        sm.reseed(i + 10);
        let _ = super::finalize::finalize_mob_spawn(&mut sm, 0, diff, true, 0);
        assert!(matches!(sm.slime_size, 1 | 2 | 4), "invalid slime size {}", sm.slime_size);
        assert!((sm.max_health - (sm.slime_size as f32 * sm.slime_size as f32)).abs() < 0.01);
        seen_sizes[sm.slime_size as usize] = true;
    }
    assert!(seen_sizes[1] && seen_sizes[2] && seen_sizes[4], "slimes must span sizes 1, 2, 4");

    // Sheep climate colors & biome variants (warm vs cold vs temperate)
    let biome_reg = d.registries.find("minecraft:worldgen/biome").unwrap();
    let plains = biome_reg.id("minecraft:plains").unwrap_or(0) as u8;
    let desert = biome_reg.id("minecraft:desert").unwrap_or(0) as u8;
    let snowy = biome_reg.id("minecraft:snowy_plains").unwrap_or(0) as u8;
    let mut warm_brown = 0usize;
    let mut cold_black = 0usize;
    for i in 0..200i32 {
        let mut s_warm = MobState::new(ty("sheep"));
        s_warm.reseed(i + 1);
        let _ = super::finalize::finalize_mob_spawn(&mut s_warm, desert, diff, true, 0);
        if s_warm.variant == 12 { warm_brown += 1; }
        let mut s_cold = MobState::new(ty("sheep"));
        s_cold.reseed(i + 1);
        let _ = super::finalize::finalize_mob_spawn(&mut s_cold, snowy, diff, true, 0);
        if s_cold.variant == 15 { cold_black += 1; }
    }
    assert!(warm_brown > 100, "warm-biome sheep must predominantly be brown, got {warm_brown}/200");
    assert!(cold_black > 100, "cold-biome sheep must predominantly be black, got {cold_black}/200");

    // Cow temperate vs warm vs cold variant
    let mut c_temp = MobState::new(ty("cow"));
    let mut c_warm = MobState::new(ty("cow"));
    let mut c_cold = MobState::new(ty("cow"));
    let _ = super::finalize::finalize_mob_spawn(&mut c_temp, plains, diff, true, 0);
    let _ = super::finalize::finalize_mob_spawn(&mut c_warm, desert, diff, true, 0);
    let _ = super::finalize::finalize_mob_spawn(&mut c_cold, snowy, diff, true, 0);
    assert_ne!(c_warm.variant, c_cold.variant, "warm and cold cows must get distinct biome variants");
    let _ = c_temp.variant;
}

#[test]
fn mob_interactions_breeding_and_nametag_preservation() {
    let (mut g, slot, dir, _keep) = make_flat_game("interact_breed");
    let d = rine_data::get();
    let ty = |n: &str| d.entities.id(n).unwrap() as u16;
    let item_id = |n: &str| d.items.by_name(n).unwrap().id;
    let puuid = g.player(slot).unwrap().uuid;

    // 1. Sheep dyeing + shearing preserves wool color and drops matching wool
    let mut sheep = MobState::new(ty("sheep"));
    sheep.variant = 0; // white
    let dye_res = super::interact_mob::interact_mob(&mut sheep, "sheep", puuid, &crate::stack::Stack::new(item_id("red_dye"), 1));
    assert!(dye_res.handled && dye_res.consume_one && sheep.variant == 14);
    let shear_res = super::interact_mob::interact_mob(&mut sheep, "sheep", puuid, &crate::stack::Stack::new(item_id("shears"), 1));
    assert!(shear_res.handled && shear_res.wear_tool && sheep.sheared);
    assert_eq!(sheep.variant, 14, "shearing must preserve sheep dye color");
    assert_eq!(shear_res.drop_items[0].item, item_id("red_wool"));

    // 2. Cow milking (adult only) + Cod water bucket pickup + Parrot cookie kill
    let mut cow = MobState::new(ty("cow"));
    let milk = super::interact_mob::interact_mob(&mut cow, "cow", puuid, &crate::stack::Stack::new(item_id("bucket"), 1));
    assert!(milk.handled && milk.give_item.as_ref().unwrap().item == item_id("milk_bucket"));
    cow.is_baby = true;
    assert!(!super::interact_mob::interact_mob(&mut cow, "cow", puuid, &crate::stack::Stack::new(item_id("bucket"), 1)).handled);

    let mut cod = MobState::new(ty("cod"));
    let bkt = super::interact_mob::interact_mob(&mut cod, "cod", puuid, &crate::stack::Stack::new(item_id("water_bucket"), 1));
    assert!(bkt.handled && bkt.remove_mob && bkt.give_item.as_ref().unwrap().item == item_id("cod_bucket"));

    let mut parrot = MobState::new(ty("parrot"));
    let cook = super::interact_mob::interact_mob(&mut parrot, "parrot", puuid, &crate::stack::Stack::new(item_id("cookie"), 1));
    assert!(cook.handled && parrot.dead);

    // 3. Breeding two adult cows spawns a baby cow + XP orbs + 6000t cooldown
    let c1 = entity::spawn_mob(&mut g, ty("cow"), [1.0, 64.0, 1.0]);
    let c2 = entity::spawn_mob(&mut g, ty("cow"), [1.8, 64.0, 1.0]);
    for eid in [c1, c2] {
        let si = g.entities.slot_of(eid).unwrap();
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            let r = super::interact_mob::interact_mob(m, "cow", puuid, &crate::stack::Stack::new(item_id("wheat"), 1));
            assert!(r.handled && m.in_love == 600);
        }
    }
    super::interact_mob::tick_mob_breeding(&mut g.entities, &mut g.next_eid, &mut g.ent_meta);
    let baby_cows = g.entities.list.iter().filter(|e| !e.removed && e.ty == ty("cow") && matches!(&e.kind, entity::Kind::Mob(m) if m.is_baby)).count();
    assert_eq!(baby_cows, 1, "two in-love cows must breed 1 baby cow");

    // 4. NameTag preserves position, equipment, and sheep wool color
    let seid = entity::spawn_mob(&mut g, ty("sheep"), [2.0, 64.0, 0.5]);
    if let Some(si) = g.entities.slot_of(seid) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.variant = 11; // blue
        }
    }
    let mut nt = crate::stack::Stack::new(item_id("name_tag"), 1);
    nt.set_component_nbt(
        crate::components::ids().custom_name,
        rine_protocol::nbt::Tag::String("jeb_".into()),
    );
    if let Some(p) = g.player(slot) {
        p.pos = [0.5, 64.0, 0.5];
        p.inv.slots[36] = nt;
        p.held = 0;
    }
    g.interact_entity(slot, seid, 0, [0.0; 3]);
    let ent = g.entities.get(seid).unwrap();
    assert!((ent.pos[0] - 2.0).abs() < 0.01 && (ent.pos[1] - 64.0).abs() < 0.01, "NameTag must preserve mob position");
    if let entity::Kind::Mob(m) = &ent.kind {
        assert_eq!(m.variant, 11, "NameTag must preserve sheep color");
        assert!(m.persistence_required, "NameTag must set persistence_required");
    }
    assert!(g.ent_meta.get(&seid).and_then(|m| m.custom_name.as_ref()).is_some(), "NameTag must set custom_name");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mob_special_behaviors_conversions_and_resistances() {
    rine_data::init();
    let d = rine_data::get();
    let ty = |n: &str| d.entities.id(n).unwrap() as u16;

    // 1. Closed Shulker +20 armor vs open Shulker
    let mut shulker = MobState::new(ty("shulker"));
    shulker.shulker_peek = 0;
    let mut vel = [0.0; 3];
    let r_closed = hurt_mob(&mut shulker, [0.0; 3], &mut vel, true, false, 10.0, "player_attack", Some(0), None, 1);
    let dmg_closed = 30.0 - shulker.health;
    shulker.health = 30.0;
    shulker.hurt_time = 0;
    shulker.hurt_cooldown = 0;
    shulker.shulker_peek = 100;
    let _ = hurt_mob(&mut shulker, [0.0; 3], &mut vel, true, false, 10.0, "player_attack", Some(0), None, 25);
    let dmg_open = 30.0 - shulker.health;
    assert!(
        r_closed.applied && (dmg_closed - 4.0).abs() < 0.01 && (dmg_open - 10.0).abs() < 0.01,
        "closed shulker (+20 armor) must take 4.0 vs open 10.0: closed={dmg_closed} open={dmg_open}"
    );

    // 2. Witch 85% magic damage resistance
    let mut witch = MobState::new(ty("witch"));
    let _ = hurt_mob(&mut witch, [0.0; 3], &mut vel, true, false, 10.0, "magic", None, None, 1);
    let wdmg = witch.max_health - witch.health;
    assert!((wdmg - 1.5).abs() < 0.05, "witch must take 15% magic dmg (1.5), got {wdmg}");

    // 3. Armadillo scared roll-up halves damage
    let mut arma = MobState::new(ty("armadillo"));
    let _ = hurt_mob(&mut arma, [0.0; 3], &mut vel, true, false, 4.0, "player_attack", Some(0), Some([1.0, 0.0, 0.0]), 1);
    assert!(arma.armadillo_state > 0, "armadillo must roll up when hurt");
    let hp_before = arma.health;
    arma.hurt_time = 0;
    arma.hurt_cooldown = 0;
    let _ = hurt_mob(&mut arma, [0.0; 3], &mut vel, true, false, 4.0, "player_attack", Some(0), Some([1.0, 0.0, 0.0]), 30);
    let rolled_dmg = hp_before - arma.health;
    assert!(rolled_dmg <= 1.6, "rolled armadillo must take reduced damage, got {rolled_dmg}");

    // 4. Enderman pumpkin mask immunity (`is_being_stared_at`)
    let mut p_bare = super::sense::PlayerSnap {
        slot: 0, eid: 1, uuid: uuid::Uuid::nil(), pos: [0.0, 64.0, 0.0], eye_y: 65.62,
        look_dir: [0.0, 0.0, 1.0], width: 0.6, gamemode: 0, dead: false,
        wearing_gold: false, wearing_pumpkin: false, invisible: false, armor_cover: 0.0,
        head_stack: crate::stack::Stack::EMPTY, sprinting: false, sneaking: false, swimming: false, sleeping: false,
        held_main: 0, held_off: 0, dim: rine_world::DimensionId::Overworld,
        last_hurt_by_eid: None, last_hurt_by_ts: 0, last_hurt_by_no_retaliate: false,
        last_hurt_target_eid: None, last_hurt_target_ts: 0,
    };
    let em_pos = [0.0, 64.0, 10.0];
    let em_eye_y = 64.0 + 2.55;
    let dz = 10.0_f64;
    let dy = em_eye_y - p_bare.eye_y;
    let len = (dz * dz + dy * dy).sqrt();
    p_bare.look_dir = [0.0, (dy / len) as f32, (dz / len) as f32];
    assert!(super::sense::is_being_stared_at(em_pos, em_eye_y, &p_bare), "bare player staring directly at Enderman must trigger stare");
    p_bare.wearing_pumpkin = true;
    assert!(!super::sense::is_being_stared_at(em_pos, em_eye_y, &p_bare), "carved pumpkin must prevent Enderman stare aggro");

    // 5. Piglin zombification in Overworld (300 ticks) vs safe in Nether
    let (g, _slot, dir, _keep) = make_flat_game("piglin_zombify");
    let mut cache = super::path_type::ChunkBlockCache::new(&g.world);
    let empty_players = super::goals::PlayerIndex::from_players(&[]);
    let empty_grid = super::spatial::MobSpatialGrid::default();

    let mut piglin = MobState::new(ty("piglin"));
    let mut pos = [8.5, 64.0, 8.5];
    let mut pvel = [0.0; 3];
    let mut rot = [0.0; 2];
    let mut on_g = true;
    let mut rem = false;
    let rules_nether = MobRules { fall_damage: true, fire_damage: true, drowning_damage: true, freeze_damage: true, mob_griefing: true, in_nether: true, dim: rine_world::DimensionId::Nether, ..MobRules::default() };
    let rules_ow = MobRules { in_nether: false, ..rules_nether };
    for t in 1..=310 {
        let o = tick_mob(&mut cache, 0, 10, &mut pos, &mut pvel, &mut rot, &mut on_g, false, false, false, &mut rem, &mut piglin, &empty_players, &empty_grid, t, 6000, 2, rules_nether, 0.6, 1.95, 1.79);
        assert!(o.convert_to.is_none(), "Piglin must NOT zombify in Nether");
    }
    let mut converted = None;
    for t in 311..=650 {
        let o = tick_mob(&mut cache, 0, 10, &mut pos, &mut pvel, &mut rot, &mut on_g, false, false, false, &mut rem, &mut piglin, &empty_players, &empty_grid, t, 6000, 2, rules_ow, 0.6, 1.95, 1.79);
        if o.convert_to.is_some() {
            converted = o.convert_to;
            break;
        }
    }
    assert_eq!(converted.map(|(n, _)| n), Some("zombified_piglin"), "Piglin in Overworld must zombify after 300 ticks");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn splash_lingering_potions_area_cloud_water_and_oozing() {
    let (mut g, pslot, dir, _keep) = make_flat_game("potions_aec");
    let ents = &rine_data::get().entities;
    let ty = |name: &str| ents.id(name).unwrap() as u16;
    let peid = g.player(pslot).unwrap().eid;

    // 1. Water splash potion douses fire block, extinguishes burning player, and hurts Enderman
    let fire_st = rine_data::get().blocks.default_state("fire");
    let fire_pos = rine_protocol::BlockPos::new(4, 64, 0);
    crate::game::redstone::set_block(&mut g, fire_pos, fire_st);
    if let Some(p) = g.player(pslot) {
        p.pos = [3.5, 64.0, 0.5];
        p.fire_ticks = 100;
    }
    let em_eid = entity::spawn_mob(&mut g, ty("enderman"), [5.5, 64.0, 0.5]);
    let em_hp0 = match &g.entities.get(em_eid).unwrap().kind {
        entity::Kind::Mob(m) => m.health,
        _ => panic!("expected mob"),
    };
    let water_ref = crate::potion::PotionRef::from_potion(crate::potion::POTION_WATER, 1.0);
    let splash_ty = ty("splash_potion");
    let w_eid = g.alloc_eid();
    let mut w_ent = entity::Ent::new(
        w_eid,
        uuid::Uuid::new_v4(),
        splash_ty,
        entity::Kind::Throwable { kind: crate::game::projectile::ThrowableKind::SplashPotion(water_ref), owner_eid: peid },
        [4.5, 64.6, 0.5],
        [0.0, -0.8, 0.0],
    );
    w_ent.age = 5;
    g.entities.spawn(w_ent);
    g.do_tick();
    assert_eq!(g.world.get_block(fire_pos.x, fire_pos.y, fire_pos.z), 0, "water splash must douse fire block");
    assert_eq!(g.player(pslot).unwrap().fire_ticks, 0, "water splash must extinguish burning player");
    let em_hp1 = match &g.entities.get(em_eid).unwrap().kind {
        entity::Kind::Mob(m) => m.health,
        _ => panic!("expected mob"),
    };
    assert_eq!(em_hp1, em_hp0 - 1.0, "water splash must deal 1.0 damage to water-sensitive Enderman");

    // 2. Splash potion of Harming heals undead Zombie and hurts living Pig
    let zomb_eid = entity::spawn_mob(&mut g, ty("zombie"), [12.0, 64.0, 0.0]);
    if let Some(si) = g.entities.slot_of(zomb_eid) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.health = 10.0;
        }
    }
    let pig_eid = entity::spawn_mob(&mut g, ty("pig"), [12.0, 64.0, 0.5]);
    let pig_hp0 = match &g.entities.get(pig_eid).unwrap().kind {
        entity::Kind::Mob(m) => m.health,
        _ => panic!("expected mob"),
    };
    let harm_ref = crate::potion::PotionRef::from_potion(crate::potion::POTION_HARMING, 1.0);
    let h_eid = g.alloc_eid();
    let mut h_ent = entity::Ent::new(
        h_eid,
        uuid::Uuid::new_v4(),
        splash_ty,
        entity::Kind::Throwable { kind: crate::game::projectile::ThrowableKind::SplashPotion(harm_ref), owner_eid: peid },
        [12.0, 64.6, 0.25],
        [0.0, -0.8, 0.0],
    );
    h_ent.age = 5;
    g.entities.spawn(h_ent);
    g.do_tick();
    let zomb_hp1 = match &g.entities.get(zomb_eid).unwrap().kind {
        entity::Kind::Mob(m) => m.health,
        _ => panic!("expected mob"),
    };
    let pig_hp1 = match &g.entities.get(pig_eid).unwrap().kind {
        entity::Kind::Mob(m) => m.health,
        _ => panic!("expected mob"),
    };
    assert!(zomb_hp1 > 10.0, "Harming splash must heal damaged undead Zombie (got {zomb_hp1})");
    assert!(pig_hp1 < pig_hp0, "Harming splash must hurt living Pig (got {pig_hp1} < {pig_hp0})");

    // 3. Multi-effect Splash Potion of Turtle Master grants both Slowness IV and Resistance III to player
    if let Some(p) = g.player(pslot) {
        p.pos = [20.0, 64.0, 0.0];
    }
    let tm_id = crate::potion::potion_id_from_str("turtle_master").unwrap();
    let tm_ref = crate::potion::PotionRef::from_potion(tm_id, 1.0);
    let tm_eid = g.alloc_eid();
    let mut tm_ent = entity::Ent::new(
        tm_eid,
        uuid::Uuid::new_v4(),
        splash_ty,
        entity::Kind::Throwable { kind: crate::game::projectile::ThrowableKind::SplashPotion(tm_ref), owner_eid: 0 },
        [20.0, 64.6, 0.0],
        [0.0, -0.8, 0.0],
    );
    tm_ent.age = 5;
    g.entities.spawn(tm_ent);
    g.do_tick();
    let p_effs = g.cs.effect.active_effects(peid);
    assert!(p_effs.iter().any(|e| e.id == "minecraft:slowness" && e.amp == 3), "Turtle Master must grant Slowness IV");
    assert!(p_effs.iter().any(|e| e.id == "minecraft:resistance" && e.amp == 2), "Turtle Master must grant Resistance III");

    // 4. Lingering Potion of Poison spawns AreaEffectCloud that shrinks on use, poisons player & living pig, ignores undead zombie
    if let Some(p) = g.player(pslot) {
        p.pos = [-10.0, 64.0, 0.0];
    }
    let lpig = entity::spawn_mob(&mut g, ty("pig"), [-10.5, 64.0, 0.0]);
    let lzomb = entity::spawn_mob(&mut g, ty("zombie"), [-9.5, 64.0, 0.0]);
    let poison_ref = crate::potion::PotionRef::from_potion(crate::potion::POTION_POISON, 0.25);
    let lp_eid = g.alloc_eid();
    let mut lp_ent = entity::Ent::new(
        lp_eid,
        uuid::Uuid::new_v4(),
        ty("lingering_potion"),
        entity::Kind::Throwable { kind: crate::game::projectile::ThrowableKind::LingeringPotion(poison_ref), owner_eid: 0 },
        [-10.0, 64.6, 0.0],
        [0.0, -0.8, 0.0],
    );
    lp_ent.age = 5;
    g.entities.spawn(lp_ent);
    // Run 12 ticks: hits ground on tick 1, waits 10 ticks, pulses at age=10!
    for _ in 0..12 {
        g.do_tick();
    }
    let p_poisoned = g.cs.effect.active_effects(peid).iter().any(|e| e.id == "minecraft:poison");
    assert!(p_poisoned, "AreaEffectCloud of Poison must poison nearby player");
    let lpig_poisoned = match &g.entities.get(lpig).unwrap().kind {
        entity::Kind::Mob(m) => m.has_effect(crate::potion::EFF_POISON),
        _ => false,
    };
    assert!(lpig_poisoned, "AreaEffectCloud of Poison must poison living pig");
    let lzomb_poisoned = match &g.entities.get(lzomb).unwrap().kind {
        entity::Kind::Mob(m) => m.has_effect(crate::potion::EFF_POISON),
        _ => false,
    };
    assert!(!lzomb_poisoned, "Undead Zombie must remain immune to Poison cloud");
    let cloud_rad = g.entities.list.iter().find_map(|e| match &e.kind {
        entity::Kind::AreaEffectCloud(c) if !e.removed => Some(c.radius),
        _ => None,
    }).expect("AreaEffectCloud should still be active");
    assert!(cloud_rad < 2.2, "Cloud radius must shrink by -0.5 per affected victim (player+pig => <2.2), got {cloud_rad}");

    // 5. Oozing effect on mob death spawns 2 size-2 slimes
    let ooz_pig = entity::spawn_mob(&mut g, ty("pig"), [30.0, 64.0, 0.0]);
    if let Some(si) = g.entities.slot_of(ooz_pig) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.add_effect(crate::potion::EFF_OOZING, 200, 0);
        }
    }
    let mut orng = 99u64;
    super::effects::handle_mob_death(&mut g, ooz_pig, ty("pig"), [30.0, 64.0, 0.0], &mut orng, false, false, 0);
    let spawned_slimes = g.entities.list.iter().filter(|e| {
        !e.removed && e.ty == ty("slime") && (e.pos[0] - 30.0).abs() < 1.0 && matches!(&e.kind, entity::Kind::Mob(m) if m.slime_size == 2)
    }).count();
    assert_eq!(spawned_slimes, 2, "Oozing mob death must spawn 2 size-2 slimes");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn item_frame_placement_interaction_attack_comparator_and_detach() {
    let (mut g, pslot, dir, _keep) = make_flat_game("item_frame_parity");
    let b = &rine_data::get().blocks;
    let items = &rine_data::get().items;
    let stone = b.default_state("stone");
    let cmp_west = b.with_prop(b.default_state("comparator"), "facing", "east").unwrap();
    let frame_item = items.by_name("item_frame").unwrap().id;
    let glow_item = items.by_name("glow_item_frame").unwrap().id;
    let diamond_id = items.by_name("diamond").unwrap().id;

    // Wall stone at (4, 64, 0), comparator at (2, 64, 0) facing east (+X) reading (3, 64, 0) -> (4, 64, 0) -> (5, 64, 0)
    // Wait: comparator facing=east checks input at east=(3,64,0) (stone), then conductor -> checks (4,64,0)!
    // So wall stone is at (3, 64, 0), comparator at (2, 64, 0) facing east, item frame attached on east face of (3,64,0) at (4,64,0) facing EAST (5)!
    let wall_pos = rine_protocol::BlockPos::new(3, 64, 0);
    let cmp_pos = rine_protocol::BlockPos::new(2, 64, 0);
    crate::game::redstone::set_block(&mut g, wall_pos, stone);
    crate::game::redstone::set_block(&mut g, cmp_pos, cmp_west);
    crate::game::redstone::placed(&mut g, cmp_pos);
    g.do_tick();

    // Give player item frames and diamonds
    if let Some(p) = g.player(pslot) {
        p.pos = [4.5, 64.0, 1.5];
        p.gamemode = 0; // survival
        p.held = 0;
        p.inv.slots[36] = crate::stack::Stack::new(frame_item, 4);
        p.inv.slots[37] = crate::stack::Stack::new(diamond_id, 2);
        p.inv.slots[38] = crate::stack::Stack::new(glow_item, 2);
    }

    // 1. Clicking an air block does NOT place or consume item_frame (survives == false)
    let air_pos = rine_protocol::BlockPos::new(10, 64, 0);
    assert!(g.use_special_item_on(pslot, 36, air_pos, 5, (0.5, 0.5, 0.5), &crate::stack::Stack::new(frame_item, 4), false));
    assert_eq!(g.player(pslot).unwrap().inv.slots[36].count, 4, "failed placement must not consume item_frame");
    assert!(g.entities.item_frames.is_empty());

    // 2. Clicking east face (5) of wall_pos places ItemFrame at (4, 64, 0) facing EAST (5)
    assert!(g.use_special_item_on(pslot, 36, wall_pos, 5, (1.0, 0.5, 0.5), &crate::stack::Stack::new(frame_item, 4), false));
    assert_eq!(g.player(pslot).unwrap().inv.slots[36].count, 3, "successful placement consumes 1 item_frame");
    let frame_eid = g.entities.list.iter().find_map(|e| {
        (!e.removed && matches!(&e.kind, entity::Kind::Utility(super::misc_ent::UtilityKind::ItemFrame(_)))).then_some(e.eid)
    }).expect("item frame spawned");
    let fpos = g.entities.get(frame_eid).unwrap().pos;
    assert_eq!(fpos, [4.03125, 64.5, 0.5]);

    // Attempting to place another frame on the exact same face/block must fail (canCoexist)
    assert!(g.use_special_item_on(pslot, 38, wall_pos, 5, (1.0, 0.5, 0.5), &crate::stack::Stack::new(glow_item, 2), false));
    assert_eq!(g.player(pslot).unwrap().inv.slots[38].count, 2, "coexisting same-facing frame must be rejected");

    // 3. Interact with diamond -> places 1 diamond in frame, comparator power becomes 1!
    if let Some(p) = g.player(pslot) {
        p.held = 1;
    }
    g.interact_entity(pslot, frame_eid, 0, [0.0; 3]);
    assert_eq!(g.player(pslot).unwrap().inv.slots[37].count, 1, "inserting item into frame consumes 1");
    for _ in 0..4 {
        g.do_tick();
    }
    let cmp_st = g.world.get_block(cmp_pos.x, cmp_pos.y, cmp_pos.z);
    assert_eq!(rine_data::get().blocks.get_prop(cmp_st, "powered"), Some("true"), "comparator must turn on for framed item");
    assert_eq!(g.world.redstone.comparators.get(&cmp_pos).copied(), Some(1));

    // Rotate 3 more times -> rotation=3 -> comparator output=4!
    for _ in 0..3 {
        g.interact_entity(pslot, frame_eid, 0, [0.0; 3]);
    }
    for _ in 0..4 {
        g.do_tick();
    }
    assert_eq!(g.world.redstone.comparators.get(&cmp_pos).copied(), Some(4));

    // 4. Middle-click pick entity picks the framed diamond!
    // Since diamond is already in hotbar slot 1 (37), vanilla selects slot 1;
    // when removed from inventory, creative pick places a copy into slot 3 (39).
    if let Some(p) = g.player(pslot) {
        p.gamemode = 1;
        p.held = 3;
    }
    crate::game::actions::pick_entity(&mut g, pslot, frame_eid, false);
    assert_eq!(g.player(pslot).unwrap().held, 1, "pick_entity selects existing hotbar diamond");
    if let Some(p) = g.player(pslot) {
        p.inv.slots[37] = crate::stack::Stack::EMPTY;
        p.held = 3;
    }
    crate::game::actions::pick_entity(&mut g, pslot, frame_eid, false);
    assert_eq!(g.player(pslot).unwrap().inv.slots[39].item, diamond_id, "pick_entity on populated frame must pick framed item");

    // 5. Punching (attack) removes diamond first, keeps frame alive, comparator drops to 0!
    if let Some(p) = g.player(pslot) {
        p.gamemode = 0;
    }
    crate::game::interact::attack(&mut g, pslot, frame_eid);
    assert!(g.entities.get(frame_eid).is_some_and(|e| !e.removed), "first punch removes item, not frame");
    assert!(g.entities.list.iter().any(|e| !e.removed && matches!(&e.kind, entity::Kind::Item { stack, .. } if stack.item == diamond_id)), "framed diamond must drop");
    for _ in 0..4 {
        g.do_tick();
    }
    assert_eq!(g.world.redstone.comparators.get(&cmp_pos).copied(), Some(0));

    // 6. Move player out of pickup range, break support stone block -> after 100 ticks frame detaches and drops item_frame!
    if let Some(p) = g.player(pslot) {
        p.pos = [12.5, 64.0, 1.5];
    }
    crate::game::redstone::set_block(&mut g, wall_pos, 0);
    for _ in 0..101 {
        g.do_tick();
    }
    assert!(g.entities.get(frame_eid).is_none(), "unsupported frame must detach after 100 ticks");
    assert!(g.entities.list.iter().any(|e| !e.removed && matches!(&e.kind, entity::Kind::Item { stack, .. } if stack.item == frame_item)), "detached frame must drop item_frame");

    // 7. Explosion breaks non-fixed glow_item_frame, leaves Fixed=1b frame intact
    crate::game::redstone::set_block(&mut g, wall_pos, stone);
    if let Some(p) = g.player(pslot) {
        p.pos = [4.5, 64.0, 1.5];
        p.held = 2;
    }
    assert!(g.use_special_item_on(pslot, 38, wall_pos, 5, (1.0, 0.5, 0.5), &crate::stack::Stack::new(glow_item, 2), false));
    let mut fixed_stack = crate::stack::Stack::new(glow_item, 1);
    fixed_stack.set_component_nbt(
        crate::components::ids().entity_data,
        rine_protocol::nbt::Tag::compound()
            .with("id", rine_protocol::nbt::Tag::String("minecraft:glow_item_frame".into()))
            .with("Fixed", rine_protocol::nbt::Tag::bool(true)),
    );
    assert!(g.use_special_item_on(pslot, 38, wall_pos, 4, (0.0, 0.5, 0.5), &fixed_stack, false));
    let glow_eid = g.entities.list.iter().find_map(|e| {
        (!e.removed && matches!(&e.kind, entity::Kind::Utility(super::misc_ent::UtilityKind::ItemFrame(f)) if !f.is_fixed())).then_some(e.eid)
    }).expect("glow item frame spawned");
    let fixed_eid = g.entities.list.iter().find_map(|e| {
        (!e.removed && matches!(&e.kind, entity::Kind::Utility(super::misc_ent::UtilityKind::ItemFrame(f)) if f.is_fixed())).then_some(e.eid)
    }).expect("fixed glow item frame spawned");
    crate::game::explosion::explode_batch(&mut g, vec![[3.5, 64.5, 0.5]], 2.0);
    assert!(g.entities.list.iter().all(|e| e.eid != glow_eid || e.removed), "explosion must destroy non-fixed glow_item_frame");
    assert!(g.entities.get(fixed_eid).is_some_and(|e| !e.removed), "explosion must NOT destroy Fixed=1b glow_item_frame");
    assert!(g.entities.list.iter().any(|e| !e.removed && matches!(&e.kind, entity::Kind::Item { stack, .. } if stack.item == glow_item)), "explosion must drop glow_item_frame");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn animal_breed_follow_parent_follow_owner_retaliation_and_offspring_parity() {
    rine_data::init();
    let ents = &rine_data::get().entities;
    let items = &rine_data::get().items;
    let ty = |name: &str| ents.id(name).unwrap() as u16;
    let item_id = |name: &str| items.by_name(name).unwrap().id;

    // 1. Complete vanilla TemptGoal food masks
    assert_ne!(super::sense::tempt_food_mask(item_id("cod")) & super::mobs::FOOD_FISH, 0);
    assert_ne!(super::sense::tempt_food_mask(item_id("seagrass")) & super::mobs::FOOD_SEAGRASS, 0);
    assert_ne!(super::sense::tempt_food_mask(item_id("bamboo")) & super::mobs::FOOD_BAMBOO, 0);
    assert_ne!(super::sense::tempt_food_mask(item_id("dandelion")) & super::mobs::FOOD_FLOWER, 0);
    assert_ne!(super::sense::tempt_food_mask(item_id("warped_fungus_on_a_stick")) & super::mobs::FOOD_STRIDER, 0);
    assert_ne!(super::sense::tempt_food_mask(item_id("carrot_on_a_stick")) & super::mobs::FOOD_CARROT_STICK, 0);
    assert_ne!(super::sense::tempt_food_mask(item_id("hay_block")) & super::mobs::FOOD_LLAMA, 0);
    assert_ne!(super::sense::tempt_food_mask(item_id("golden_carrot")) & super::mobs::FOOD_HORSE, 0);
    assert_ne!(super::sense::tempt_food_mask(item_id("cactus")) & super::mobs::FOOD_CAMEL, 0);
    assert_ne!(super::sense::tempt_food_mask(item_id("spider_eye")) & super::mobs::FOOD_ARMADILLO, 0);

    // 2. DyeColor.getMixedColor sheep & wolf/cat collar mixing
    let mut seed = 12345u64;
    assert_eq!(super::interact_mob::mix_dye_color(14, 0, &mut seed), 6, "red + white -> pink");
    assert_eq!(super::interact_mob::mix_dye_color(14, 4, &mut seed), 1, "red + yellow -> orange");
    assert_eq!(super::interact_mob::mix_dye_color(11, 0, &mut seed), 3, "blue + white -> light_blue");
    assert_eq!(super::interact_mob::mix_dye_color(14, 11, &mut seed), 10, "red + blue -> purple");
    assert_eq!(super::interact_mob::mix_dye_color(11, 13, &mut seed), 9, "blue + green -> cyan");

    // 3. BreedGoal brings two distant in-love cows together (>3 blocks apart initially) to breed
    let (mut g, pslot, dir, _keep) = make_flat_game("animal_ai_breed_owner");
    let puuid = g.player(pslot).unwrap().uuid;
    let peid = g.player(pslot).unwrap().eid;
    if let Some(p) = g.player(pslot) {
        p.pos = [8.5, 64.0, 8.5];
    }
    let cow1 = entity::spawn_mob(&mut g, ty("cow"), [4.5, 64.0, 8.5]);
    let cow2 = entity::spawn_mob(&mut g, ty("cow"), [10.5, 64.0, 8.5]);
    for eid in [cow1, cow2] {
        let si = g.entities.slot_of(eid).unwrap();
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            assert!(super::interact_mob::interact_mob(m, "cow", puuid, &crate::stack::Stack::new(item_id("wheat"), 1)).handled);
        }
    }
    for _ in 0..80 {
        g.do_tick();
    }
    let baby_cows = g
        .entities
        .list
        .iter()
        .filter(|e| !e.removed && e.ty == ty("cow") && matches!(&e.kind, entity::Kind::Mob(m) if m.is_baby))
        .count();
    assert_eq!(baby_cows, 1, "two distant in-love cows must walk together via BreedGoal and breed");

    // 4. FollowParentGoal: baby cow >4 blocks from adult moves toward adult
    let baby_cow = entity::spawn_mob(&mut g, ty("cow"), [2.5, 64.0, 2.5]);
    let adult_cow = entity::spawn_mob(&mut g, ty("cow"), [8.5, 64.0, 2.5]);
    if let Some(si) = g.entities.slot_of(baby_cow) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.is_baby = true;
            m.baby_age = -24_000;
        }
    }
    let start_d2 = {
        let b = g.entities.get(baby_cow).unwrap().pos;
        let a = g.entities.get(adult_cow).unwrap().pos;
        (b[0] - a[0]).powi(2) + (b[2] - a[2]).powi(2)
    };
    for _ in 0..40 {
        g.do_tick();
    }
    let end_d2 = {
        let b = g.entities.get(baby_cow).unwrap().pos;
        let a = g.entities.get(adult_cow).unwrap().pos;
        (b[0] - a[0]).powi(2) + (b[2] - a[2]).powi(2)
    };
    assert!(end_d2 < start_d2 - 2.0, "baby cow must follow adult parent (d2 {start_d2} -> {end_d2})");

    // 5. Sheep mixed wool breeding + death wool color + sheared zero-wool drop
    let s_red = entity::spawn_mob(&mut g, ty("sheep"), [1.5, 64.0, 1.5]);
    let s_white = entity::spawn_mob(&mut g, ty("sheep"), [2.5, 64.0, 1.5]);
    if let Some(si) = g.entities.slot_of(s_red) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.variant = 14; // red
            m.in_love = 600;
        }
    }
    if let Some(si) = g.entities.slot_of(s_white) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.variant = 0; // white
            m.in_love = 600;
        }
    }
    super::interact_mob::tick_mob_breeding(&mut g.entities, &mut g.next_eid, &mut g.ent_meta);
    let pink_baby = g.entities.list.iter().any(|e| {
        !e.removed && e.ty == ty("sheep") && matches!(&e.kind, entity::Kind::Mob(m) if m.is_baby && m.variant == 6)
    });
    assert!(pink_baby, "red + white sheep breeding must produce pink (6) baby sheep");

    // Kill red sheep -> drops red_wool, not white_wool
    let red_pos = g.entities.get(s_red).unwrap().pos;
    super::effects::handle_mob_death(&mut g, s_red, ty("sheep"), red_pos, &mut seed, false, true, 0);
    assert!(
        g.entities.list.iter().any(|e| !e.removed && matches!(&e.kind, entity::Kind::Item { stack, .. } if stack.item == item_id("red_wool"))),
        "red sheep death must drop red_wool"
    );
    // Shear white sheep then kill -> drops 0 white_wool
    if let Some(si) = g.entities.slot_of(s_white) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.sheared = true;
        }
    }
    let white_pos = g.entities.get(s_white).unwrap().pos;
    let white_wool_before = g.entities.list.iter().filter(|e| !e.removed && matches!(&e.kind, entity::Kind::Item { stack, .. } if stack.item == item_id("white_wool"))).count();
    super::effects::handle_mob_death(&mut g, s_white, ty("sheep"), white_pos, &mut seed, false, true, 0);
    let white_wool_after = g.entities.list.iter().filter(|e| !e.removed && matches!(&e.kind, entity::Kind::Item { stack, .. } if stack.item == item_id("white_wool"))).count();
    assert_eq!(white_wool_before, white_wool_after, "sheared sheep death must drop 0 wool");

    // 6. Wolf tamed breeding inheritance, NonTameRandomTargetGoal gating, FollowOwner teleport, OwnerHurtBy/Target, stand on hurt
    let w1 = entity::spawn_mob(&mut g, ty("wolf"), [12.5, 64.0, 12.5]);
    let w2 = entity::spawn_mob(&mut g, ty("wolf"), [13.5, 64.0, 12.5]);
    for (eid, col) in [(w1, 14u8), (w2, 11u8)] {
        if let Some(si) = g.entities.slot_of(eid) {
            if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
                m.tamed = true;
                m.sitting = false;
                m.owner_uuid = Some(puuid);
                m.collar_color = col;
                m.max_health = 40.0;
                m.health = 40.0;
                m.in_love = 600;
            }
        }
    }
    super::interact_mob::tick_mob_breeding(&mut g.entities, &mut g.next_eid, &mut g.ent_meta);
    let tamed_pup = g.entities.list.iter().find_map(|e| {
        if !e.removed && e.ty == ty("wolf") {
            if let entity::Kind::Mob(m) = &e.kind {
                if m.is_baby {
                    return Some((m.tamed, m.owner_uuid, m.collar_color, m.max_health));
                }
            }
        }
        None
    });
    assert_eq!(tamed_pup, Some((true, Some(puuid), 10, 40.0)), "tamed wolves must breed tamed purple-collar pup");

    // Tamed wolf must NOT target nearby sheep, whereas wild wolf DOES target sheep
    let prey_sheep = entity::spawn_mob(&mut g, ty("sheep"), [12.5, 64.0, 14.5]);
    let wild_wolf = entity::spawn_mob(&mut g, ty("wolf"), [12.5, 64.0, 15.5]);
    for _ in 0..20 {
        g.do_tick();
    }
    if let Some(entity::Kind::Mob(m)) = g.entities.get(w1).map(|e| &e.kind) {
        assert_ne!(m.target, Some(super::sense::MobTarget::Mob(prey_sheep)), "tamed wolf must NOT hunt sheep");
    }
    if let Some(e) = g.entities.get_mut(wild_wolf) {
        e.removed = true;
    }

    // FollowOwner teleport when owner moves > 12 blocks away
    if let Some(p) = g.player(pslot) {
        p.pos = [32.5, 64.0, 32.5];
    }
    for _ in 0..30 {
        g.do_tick();
    }
    let w1_pos = g.entities.get(w1).unwrap().pos;
    let d2_owner = (w1_pos[0] - 32.5).powi(2) + (w1_pos[2] - 32.5).powi(2);
    assert!(d2_owner <= 25.0, "tamed non-sitting wolf >12 blocks from owner must teleport near owner, d2={d2_owner}");

    // OwnerHurtTargetGoal: owner hits zombie -> tamed wolf targets that zombie
    let zom = entity::spawn_mob(&mut g, ty("zombie"), [34.5, 64.0, 32.5]);
    if let Some(p) = g.player(pslot) {
        p.inv.slots[36] = crate::stack::Stack::new(item_id("wooden_sword"), 1);
        p.held = 0;
        p.attack_ticks = 20;
    }
    crate::game::interact::attack(&mut g, pslot, zom);
    for _ in 0..6 {
        g.do_tick();
    }
    if let Some(entity::Kind::Mob(m)) = g.entities.get(w1).map(|e| &e.kind) {
        assert_eq!(m.target, Some(super::sense::MobTarget::Mob(zom)), "tamed wolf must attack owner's target");
    }

    // OwnerHurtByTargetGoal: mob hurts owner -> tamed wolf w2 targets attacker
    let skel = entity::spawn_mob(&mut g, ty("skeleton"), [31.5, 64.0, 31.5]);
    if let Some(entity::Kind::Mob(m)) = g.entities.get(w2).map(|e| &e.kind) {
        let _ = m;
    }
    if let Some(si) = g.entities.slot_of(w2) {
        let e = &mut g.entities.list[si];
        e.pos = [30.5, 64.0, 32.5];
        if let entity::Kind::Mob(m) = &mut e.kind {
            m.target = None;
        }
    }
    if let Some(p) = g.player(pslot) {
        p.gamemode = 0;
        p.hurt_cooldown = 0;
    }
    assert!(crate::game::interact::damage_from_mob(&mut g, pslot, 2.0, skel, [31.5, 64.0, 31.5]));
    for _ in 0..6 {
        g.do_tick();
    }
    if let Some(entity::Kind::Mob(m)) = g.entities.get(w2).map(|e| &e.kind) {
        assert_eq!(m.target, Some(super::sense::MobTarget::Mob(skel)), "tamed wolf must defend hurt owner");
    }

    // Sitting wolf stands up when hurt (Wolf.hurtServer)
    if let Some(si) = g.entities.slot_of(w1) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.sitting = true;
            m.hurt_time = 0;
            m.hurt_cooldown = 0;
            let mut v = [0.0; 3];
            let _ = hurt_mob(m, [32.5, 64.0, 32.5], &mut v, true, false, 1.0, "player_attack", Some(pslot), Some([31.5, 64.0, 32.5]), 999);
            assert!(!m.sitting, "sitting wolf must stand up when hurt");
        }
    }
    // 7. EatBlockGoal: baby sheep grows +1200 ticks (`ageUp(60)`) even when mob_griefing=false
    let mob_grief_idx = crate::game::cmd::rules::GameRules::index("mob_griefing").unwrap();
    g.rules.set(mob_grief_idx, crate::game::cmd::rules::Value::Bool(false));
    let grass_st = rine_data::get().blocks.default_state("grass_block");
    for &hid in &[zom, skel] {
        if let Some(e) = g.entities.get_mut(hid) {
            e.removed = true;
        }
    }
    let baby_sheep = entity::spawn_mob(&mut g, ty("sheep"), [32.5, 64.0, 26.5]);
    for dx in -3..=3 {
        for dz in -3..=3 {
            crate::game::redstone::set_block(&mut g, rine_protocol::BlockPos::new(32 + dx, 63, 26 + dz), grass_st);
        }
    }
    if let Some(si) = g.entities.slot_of(baby_sheep) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.is_baby = true;
            m.baby_age = -24_000;
            m.sheared = true;
        }
    }
    let mut aged_via_eat = false;
    for _ in 0..1000 {
        g.do_tick();
        if let Some(entity::Kind::Mob(m)) = g.entities.get(baby_sheep).map(|e| &e.kind) {
            if !m.sheared && m.baby_age > -23_000 {
                aged_via_eat = true;
                break;
            }
        }
    }
    assert!(aged_via_eat, "baby sheep must regrow wool and gain +1200 age ticks on EatBlockGoal even with mob_griefing=false");

    let _ = peid;
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn thunder_lightning_rod_copper_deoxidize_fire_and_skeleton_trap() {
    let (mut g, pslot, dir, _keep) = make_flat_game("lightning");
    let ents = &rine_data::get().entities;
    let blocks = &rine_data::get().blocks;
    let ty = |n: &str| ents.id(n).unwrap() as u16;
    let bp = |x, y, z| rine_protocol::BlockPos::new(x, y, z);

    // 1. Lightning rod lookup (`findLightningRod`: sky-exposed within 128 blocks, `WORLD_SURFACE - 1`)
    let rod_pos = bp(4, 64, 4);
    let ox_rod = blocks.with_prop(blocks.default_state("oxidized_lightning_rod"), "facing", "up").unwrap();
    crate::game::redstone::set_block(&mut g, rod_pos, ox_rod);
    let lamp_pos = bp(4, 63, 4);
    crate::game::redstone::set_block(&mut g, lamp_pos, blocks.default_state("redstone_lamp"));
    assert_eq!(g.world.find_lightning_rod(bp(20, 64, 20)), Some(bp(4, 65, 4)));
    assert_eq!(g.world.find_lightning_rod(bp(150, 64, 4)), None, "rod beyond 128 blocks must not attract");

    // Covered rod is not at `WORLD_SURFACE - 1` so `findLightningRod` ignores it.
    let stone = blocks.default_state("stone");
    crate::game::redstone::set_block(&mut g, bp(4, 66, 4), stone);
    assert_eq!(g.world.find_lightning_rod(bp(4, 64, 4)), None, "covered rod must not attract");
    crate::game::redstone::set_block(&mut g, bp(4, 66, 4), 0);
    assert_eq!(g.world.find_lightning_rod(bp(4, 64, 4)), Some(bp(4, 65, 4)));

    // 2. Lightning strike on oxidized lightning rod: powers rod for 8 ticks, lights lamp below, deoxidizes rod.
    crate::game::cmd::commands::world::spawn_lightning_bolt(&mut g, rine_world::DimensionId::Overworld, [4.5, 65.0, 4.5], false);
    g.do_tick();
    let rod_after = g.world.get_block(4, 64, 4);
    assert_eq!(blocks.block_of(rod_after).name, "minecraft:lightning_rod", "oxidized rod must deoxidize to lightning_rod");
    assert_eq!(blocks.get_prop(rod_after, "powered"), Some("true"), "struck rod must be powered");
    assert_eq!(blocks.get_prop(g.world.get_block(4, 63, 4), "lit"), Some("true"), "lamp below rod must turn on via direct signal");
    for _ in 0..8 {
        g.do_tick();
    }
    assert_eq!(blocks.get_prop(g.world.get_block(4, 64, 4), "powered"), Some("false"), "rod must unpower after 8 ticks");
    for _ in 0..4 {
        g.do_tick();
    }
    assert_eq!(blocks.get_prop(g.world.get_block(4, 63, 4), "lit"), Some("false"), "lamp must turn off 4 ticks after rod unpowers");

    // 3. Fire spawning: Normal spawns fire at strike pos; Peaceful does not spawn initial fire.
    let grass_st = blocks.default_state("grass_block");
    crate::game::redstone::set_block(&mut g, bp(-6, 63, -6), grass_st);
    crate::game::redstone::set_block(&mut g, bp(-6, 64, -6), 0);
    g.cs.world.difficulty = Some(2); // Normal
    crate::game::cmd::commands::world::spawn_lightning_bolt(&mut g, rine_world::DimensionId::Overworld, [-5.5, 64.0, -5.5], false);
    g.do_tick();
    assert_eq!(blocks.block_of(g.world.get_block(-6, 64, -6)).name, "minecraft:fire", "lightning must spawn fire on Normal");

    crate::game::redstone::set_block(&mut g, bp(-10, 63, -10), grass_st);
    crate::game::redstone::set_block(&mut g, bp(-10, 64, -10), 0);
    g.cs.world.difficulty = Some(0); // Peaceful
    crate::game::cmd::commands::world::spawn_lightning_bolt(&mut g, rine_world::DimensionId::Overworld, [-9.5, 64.0, -9.5], false);
    g.do_tick();
    assert_ne!(blocks.block_of(g.world.get_block(-10, 64, -10)).name, "minecraft:fire", "initial strike must not spawn fire on Peaceful");
    g.cs.world.difficulty = Some(2);

    // 4. Entity `thunderHit`: Mooshroom variant toggles once, Turtle dies, Copper Golem deoxidizes once.
    let moosh_eid = entity::spawn_mob(&mut g, ty("mooshroom"), [12.5, 64.0, 12.5]);
    let turtle_eid = entity::spawn_mob(&mut g, ty("turtle"), [13.0, 64.0, 12.5]);
    let cg_eid = entity::spawn_mob(&mut g, ty("copper_golem"), [12.0, 64.0, 12.5]);
    if let Some(si) = g.entities.slot_of(cg_eid) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.variant = 2; // Weathered
        }
    }
    crate::game::cmd::commands::world::spawn_lightning_bolt(&mut g, rine_world::DimensionId::Overworld, [12.5, 64.0, 12.5], false);
    for _ in 0..4 {
        g.do_tick();
    }
    let moosh_var = g.entities.get(moosh_eid).and_then(|e| match &e.kind { entity::Kind::Mob(m) => Some(m.variant), _ => None });
    assert_eq!(moosh_var, Some(1), "red mooshroom must convert to brown once per bolt");
    assert!(
        g.entities.get(turtle_eid).is_none_or(|e| e.removed || matches!(&e.kind, entity::Kind::Mob(m) if m.dead && m.health <= 0.0)),
        "turtle struck by lightning must die"
    );
    let cg_var = g.entities.get(cg_eid).and_then(|e| match &e.kind { entity::Kind::Mob(m) => Some(m.variant), _ => None });
    assert_eq!(cg_var, Some(1), "copper golem must step down 1 weather state once per bolt");

    // 5. `SkeletonTrapGoal`: trapped skeleton horse within 10 blocks triggers visual bolt + 4 jockeys.
    if let Some(p) = g.player(pslot) {
        p.gamemode = 0;
        p.dead = false;
        p.pos = [-16.0, 64.0, 16.0];
    }
    let trap_horse = entity::spawn_mob(&mut g, ty("skeleton_horse"), [-14.0, 64.0, 16.0]);
    if let Some(si) = g.entities.slot_of(trap_horse) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.skeleton_trap = true;
        }
    }
    g.do_tick();
    let horse_state = g.entities.get(trap_horse).and_then(|e| match &e.kind {
        entity::Kind::Mob(m) => Some((m.skeleton_trap, m.tamed)),
        _ => None,
    });
    assert_eq!(horse_state, Some((false, true)), "trap horse must untrap and become tamed");
    let sk_horses = g.entities.list.iter().filter(|e| !e.removed && e.ty == ty("skeleton_horse")).count();
    let skels = g.entities.list.iter().filter(|e| !e.removed && e.ty == ty("skeleton")).count();
    let visual_bolts = g.entities.list.iter().filter(|e| !e.removed && matches!(e.kind, entity::Kind::Utility(crate::game::entity::ai::misc_ent::UtilityKind::LightningBolt { visual_only: true, .. }))).count();
    assert_eq!(sk_horses, 4, "skeleton trap must leave 4 skeleton horses");
    assert_eq!(skels, 4, "skeleton trap must spawn 4 skeleton riders");
    assert_eq!(visual_bolts, 1, "skeleton trap must strike a visual-only lightning bolt");

    // 6. `is_raining_at` checks sky visibility + rain level (`rain_level > 0.2`) + biome precipitation.
    assert!(!g.world.is_raining_at(bp(4, 65, 4), g.cs.world.weather.is_raining()));
    g.cs.world.weather.rain_level = 1.0;
    g.cs.world.weather.thunder_level = 1.0;
    // Chunk (0, 0) defaults to biome 0 (badlands, no precipitation) -> false
    assert!(!g.world.is_raining_at(bp(4, 65, 4), g.cs.world.weather.is_raining()), "badlands has no precipitation");
    let plains = rine_data::get().registries.synced("minecraft:worldgen/biome").id("minecraft:plains").unwrap() as u8;
    g.world.chunks.get_mut(&rine_world::ChunkPos::new(0, 0)).unwrap().chunk.fill_biome(plains);
    assert!(g.world.is_raining_at(bp(4, 65, 4), g.cs.world.weather.is_raining()), "plains sky-exposed pos must rain");
    assert!(!g.world.is_raining_at(bp(4, 63, 4), g.cs.world.weather.is_raining()), "below motion-blocking must not rain");

    let _ = std::fs::remove_dir_all(&dir);
}
