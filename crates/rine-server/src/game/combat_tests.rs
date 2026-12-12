use super::*;
use crate::config::Config;
use crate::game::cmd::commands::effect::{add_effect, remove_all, Effect};
use crate::net::{offline_uuid, ClientInfo, NewPlayer, Out, Shared};
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::Arc;

fn make_game(
    tag: &str,
) -> (
    Game,
    usize,
    usize,
    Vec<tokio::sync::mpsc::UnboundedReceiver<Out>>,
    Vec<crossbeam_channel::Sender<bytes::BytesMut>>,
    std::path::PathBuf,
) {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-combat-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let config = Config {
        world_dir: dir.to_string_lossy().into_owned(),
        plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
        vanilla_vegetation: false,
        generate_structures: false,
        view_distance: 2,
        ..Config::default()
    };
    let (new_tx, new_rx) = crossbeam_channel::unbounded();
    let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
    let shared = Arc::new(Shared { config, online: AtomicUsize::new(0), new_players: new_tx, wake: wake_tx, config_frames: Vec::new() });
    let mut g = Game::new(shared.clone(), new_rx, wake_rx, Arc::new(AtomicBool::new(true)));
    let sc = rine_world::ChunkPos::of_block(g.spawn[0] as i32, g.spawn[2] as i32);
    g.world.request(sc);
    while !g.world.chunks.contains_key(&sc) {
        let t = g.tick;
        g.world.collect_loaded(t);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }

    let mut out_rxs = Vec::new();
    let mut in_txs = Vec::new();
    for name in ["alice", "bob"] {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
        let (in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
        out_rxs.push(rx);
        in_txs.push(in_tx);
        let _ = shared.new_players.send(NewPlayer {
            uuid: offline_uuid(name),
            name: name.to_string(),
            properties: Vec::new(),
            info: ClientInfo { view_distance: 2, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
    }
    g.do_tick();
    for p in g.players.iter_mut().flatten() {
        p.client_loaded = true;
        p.client_loaded_timeout = 0;
    }
    let mut slots = g.players.iter().flatten().map(|p| p.slot);
    let s0 = slots.next().unwrap();
    let s1 = slots.next().unwrap();
    (g, s0, s1, out_rxs, in_txs, dir)
}

#[test]
fn armor_resistance_absorption_fire_res_shield_and_totem() {
    let (mut g, s0, s1, _rxs, _txs, dir) = make_game("all");
    let items = &rine_data::get().items;
    let eid0 = g.players[s0].as_ref().unwrap().eid;
    let eid1 = g.players[s1].as_ref().unwrap().eid;

    // 1. Equip full diamond armor (20 armor, 8 toughness) on alice
    {
        let p = g.player(s0).unwrap();
        p.inv.slots[5] = Stack::new(items.by_name("diamond_helmet").unwrap().id, 1);
        p.inv.slots[6] = Stack::new(items.by_name("diamond_chestplate").unwrap().id, 1);
        p.inv.slots[7] = Stack::new(items.by_name("diamond_leggings").unwrap().id, 1);
        p.inv.slots[8] = Stack::new(items.by_name("diamond_boots").unwrap().id, 1);
    }
    super::super::track::equipment_changed(&mut g, s0);
    assert!(damage(&mut g, s0, 10.0, "mob_attack"));
    let hp = g.players[s0].as_ref().unwrap().health;
    // 10 damage through full diamond armor = 3.0 damage -> 17.0 HP
    assert!((hp - 17.0).abs() < 1e-4, "expected 17.0 HP after diamond armor, got {hp}");

    // 2. Add Resistance II (amp 1 = -40%) + clear cooldown
    g.player(s0).unwrap().hurt_cooldown = 0;
    add_effect(&mut g, eid0, Effect::new("minecraft:resistance", 200, 1, false, true, true));
    assert!(damage(&mut g, s0, 10.0, "mob_attack"));
    let hp2 = g.players[s0].as_ref().unwrap().health;
    // 3.0 * 0.6 = 1.8 damage -> 15.2 HP
    assert!((hp2 - 15.2).abs() < 1e-4, "expected 15.2 HP after diamond + Res II, got {hp2}");

    // 3. Absorption I grants 4 golden hearts and absorbs magic damage before HP
    remove_all(&mut g, eid0);
    g.player(s0).unwrap().hurt_cooldown = 0;
    g.player(s0).unwrap().health = 15.0;
    add_effect(&mut g, eid0, Effect::new("minecraft:absorption", 200, 0, false, true, true));
    assert!((g.players[s0].as_ref().unwrap().absorption - 4.0).abs() < 1e-4);
    assert!(damage(&mut g, s0, 5.0, "magic"));
    assert!((g.players[s0].as_ref().unwrap().absorption - 0.0).abs() < 1e-4);
    assert!((g.players[s0].as_ref().unwrap().health - 14.0).abs() < 1e-4);

    // 4. Fire Resistance blocks lava & on_fire
    add_effect(&mut g, eid0, Effect::new("minecraft:fire_resistance", 200, 0, false, true, true));
    g.player(s0).unwrap().hurt_cooldown = 0;
    assert!(!damage(&mut g, s0, 4.0, "lava"));
    assert!(!damage(&mut g, s0, 1.0, "on_fire"));

    // 5. Shield blocks frontal attack after 5-tick delay; axe disables shield
    let shield_id = items.by_name("shield").unwrap().id;
    let axe_id = items.by_name("diamond_axe").unwrap().id;
    {
        let p0 = g.player(s0).unwrap();
        p0.inv.slots[45] = Stack::new(shield_id, 1);
        p0.pos = [0.0, 64.0, 0.0];
        p0.yaw = 0.0; // looking +Z
        p0.hurt_cooldown = 0;
        p0.health = 14.0;
    }
    {
        let p1 = g.player(s1).unwrap();
        p1.inv.slots[36] = Stack::new(axe_id, 1);
        p1.held = 0;
        p1.pos = [0.0, 64.0, 2.0]; // in front of alice (+Z)
    }
    super::super::survival::use_item(&mut g, s0, 1, 1);
    g.tick += 6; // past 5-tick shield raise delay
    assert!(!hurt(&mut g, s0, 9.0, "player", Some((eid1, [0.0, 64.0, 2.0]))));
    assert!((g.players[s0].as_ref().unwrap().health - 14.0).abs() < 1e-4);
    // Shield took floor(1 + 9) = 10 durability wear AND was disabled by diamond axe!
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[45].damage, 10);
    assert!(super::super::survival::is_blocking(s0, eid0, g.tick).is_none());

    // 6. Totem of Undying saves from lethal hit
    let totem_id = items.by_name("totem_of_undying").unwrap().id;
    {
        let p0 = g.player(s0).unwrap();
        p0.inv.slots[45] = Stack::new(totem_id, 1);
        p0.hurt_cooldown = 0;
        p0.health = 2.0;
    }
    assert!(damage(&mut g, s0, 50.0, "magic"));
    let p0 = g.players[s0].as_ref().unwrap();
    assert!(!p0.dead);
    assert!((p0.health - 1.0).abs() < 1e-4);
    assert!(p0.inv.slots[45].is_empty());
    assert!((p0.absorption - 8.0).abs() < 1e-4); // Absorption II from totem
    assert!(g.cs.effect.summary(eid0).fire_resistance());

    // 7. Regeneration heals & Poison stops at 1.0 HP
    remove_all(&mut g, eid0);
    g.player(s0).unwrap().health = 5.0;
    g.player(s0).unwrap().absorption = 0.0;
    g.player(s0).unwrap().hurt_cooldown = 0;
    add_effect(&mut g, eid0, Effect::new("minecraft:regeneration", 50, 0, false, true, true));
    super::super::cmd::commands::effect::tick(&mut g);
    assert!((g.players[s0].as_ref().unwrap().health - 6.0).abs() < 1e-4);

    remove_all(&mut g, eid0);
    g.player(s0).unwrap().health = 1.0;
    g.player(s0).unwrap().hurt_cooldown = 0;
    add_effect(&mut g, eid0, Effect::new("minecraft:poison", 25, 0, false, true, true));
    super::super::cmd::commands::effect::tick(&mut g);
    assert!(!g.players[s0].as_ref().unwrap().dead);
    assert!((g.players[s0].as_ref().unwrap().health - 1.0).abs() < 1e-4);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn xp_orbs_spawn_and_pickup_awards_levels() {
    let (mut g, s0, _s1, _rxs, _txs, dir) = make_game("xp");
    let (eid0, pos0) = {
        let p = g.players[s0].as_ref().unwrap();
        (p.eid, p.pos)
    };
    let sc = rine_world::ChunkPos::of_block(pos0[0] as i32, pos0[2] as i32);
    g.world.request(sc);
    while !g.world.chunks.contains_key(&sc) {
        let t = g.tick;
        g.world.collect_loaded(t);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }

    // Spawn 17 XP right on alice (exact tier: 1 orb of value 17 -> level 2 + 1 pt)
    g.entities.spawn_xp_orbs(&mut g.next_eid, pos0, 17, 42);
    assert!(g.entities.list.iter().any(|e| matches!(e.kind, entity::Kind::XpOrb { value: 17, .. })));
    for e in &mut g.entities.list {
        if matches!(e.kind, entity::Kind::XpOrb { .. }) {
            e.pos = pos0;
            e.vel = [0.0; 3];
        }
    }
    g.do_tick();
    let (lvl, _prog, total) = super::super::cmd::commands::experience::snapshot(&g, eid0);
    assert_eq!(total, 17, "expected 17 XP picked up, got {total}");
    assert_eq!(lvl, 2, "17 XP should reach level 2 (7 + 9 = 16)");
    assert_eq!(g.players[s0].as_ref().unwrap().xp_pickup_cooldown, 2);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bow_hits_mob_arrow_pickup_and_ender_pearl_teleport() {
    let (mut g, s0, s1, _rxs, _txs, dir) = make_game("proj");
    let data = rine_data::get();
    let bow_id = data.items.by_name("bow").unwrap().id;
    let arrow_id = data.items.by_name("arrow").unwrap().id;
    let pearl_id = data.items.by_name("ender_pearl").unwrap().id;
    let cow_ty = data.entities.id("cow").unwrap() as u16;

    let pos0 = g.players[s0].as_ref().unwrap().pos;
    g.players[s1].as_mut().unwrap().pos = [pos0[0] + 20.0, pos0[1], pos0[2]];
    let sc = rine_world::ChunkPos::of_block(pos0[0] as i32, pos0[2] as i32);
    let wc = rine_world::ChunkPos::of_block(pos0[0] as i32, pos0[2].floor() as i32 + 8);
    g.world.request(sc);
    g.world.request(wc);
    while !g.world.chunks.contains_key(&sc) || !g.world.chunks.contains_key(&wc) {
        let t = g.tick;
        g.world.collect_loaded(t);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    // Clear space & place flat floor in front of player (facing +Z, yaw=0, pitch=0)
    let stone = data.blocks.default_state("stone");
    let bx = pos0[0].floor() as i32;
    let by = pos0[1].floor() as i32;
    let bz = pos0[2].floor() as i32;
    for z in (bz - 1)..(bz + 12) {
        for x in (bx - 1)..=(bx + 1) {
            g.world.set_block(BlockPos::new(x, by - 1, z), stone);
            for y in by..(by + 4) {
                g.world.set_block(BlockPos::new(x, y, z), 0);
            }
        }
    }
    // Place solid wall at bz + 8 for ender pearl impact
    for x in (bx - 1)..=(bx + 1) {
        for y in by..(by + 4) {
            g.world.set_block(BlockPos::new(x, y, bz + 8), stone);
        }
    }

    // 1. Bow full charge (20 ticks) hits cow in front of alice
    {
        let p = g.players[s0].as_mut().unwrap();
        p.yaw = 0.0;
        p.pitch = 0.0;
        p.held = 0;
        p.inv.slots[36] = Stack::new(bow_id, 1);
        p.inv.slots[37] = Stack::new(arrow_id, 5);
    }
    super::super::survival::use_item(&mut g, s0, 0, 1);
    for _ in 0..20 {
        g.do_tick();
    }
    let cow_eid = entity::spawn_mob(&mut g, cow_ty, [pos0[0], pos0[1], pos0[2] + 4.0]);
    super::super::survival::release_use_item(&mut g, s0);
    // Arrow consumed + bow damaged by 1
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[37].count, 4);
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[36].damage, 1);
    assert!(g.entities.list.iter().any(|e| matches!(e.kind, entity::Kind::Arrow { crit: true, pickup: 1, .. })));

    // Step a few ticks until arrow hits cow
    for _ in 0..6 {
        g.do_tick();
    }
    let cow_hp = g.entities.get(cow_eid).and_then(|e| match &e.kind {
        entity::Kind::Mob(m) => Some(m.health),
        _ => None,
    });
    assert!(cow_hp.is_some_and(|hp| hp < 10.0), "expected cow hurt by arrow, got {cow_hp:?}");

    // 2. Stuck in-ground arrow (embedded in the floor block at player's feet) is picked up
    let stuck_eid = entity::spawn_arrow(&mut g, 0, [pos0[0], by as f64 - 0.05, pos0[2]], [0.0; 3], 2.0, 1, false);
    if let Some(i) = g.entities.slot_of(stuck_eid) {
        if let entity::Kind::Arrow { in_ground, .. } = &mut g.entities.list[i].kind {
            *in_ground = true;
        }
    }
    g.do_tick();
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[37].count, 5, "arrow should be picked up");
    assert!(g.entities.get(stuck_eid).is_none(), "picked-up arrow should be removed");

    // 3. Ender pearl throw teleports owner, deals 5.0 fall damage, enforces 20-tick cooldown
    {
        let p = g.players[s0].as_mut().unwrap();
        p.health = 20.0;
        p.hurt_cooldown = 0;
        p.yaw = 0.0;
        p.pitch = 0.0;
        p.held = 2;
        p.inv.slots[38] = Stack::new(pearl_id, 2);
    }
    let start_z = g.players[s0].as_ref().unwrap().pos[2];
    super::super::survival::use_item(&mut g, s0, 0, 2);
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[38].count, 1);
    // Immediate second throw blocked by 20-tick cooldown
    super::super::survival::use_item(&mut g, s0, 0, 3);
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[38].count, 1, "pearl cooldown must block immediate re-throw");
    for _ in 0..12 {
        g.do_tick();
    }
    let end_p = g.players[s0].as_ref().unwrap();
    assert!(end_p.pos[2] > start_z + 3.0, "expected pearl teleport toward wall, z={}", end_p.pos[2]);
    assert!((end_p.health - 15.0).abs() < 1e-4, "expected 5.0 ender_pearl damage, hp={}", end_p.health);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn world_border_deals_damage_outside_safe_zone() {
    let (mut g, s0, _s1, _rxs, _txs, dir) = make_game("border");
    g.cs.world.border.center = [0.0, 0.0];
    g.cs.world.border.size = 20.0; // bounds [-10, +10]
    g.cs.world.border.safe_zone = 5.0; // damage starts past +/- 15
    g.cs.world.border.damage_per_block = 0.5;

    // Inside safe zone (x = 12 -> 2 blocks outside border, still within 5-block safe zone): no damage
    {
        let p = g.players[s0].as_mut().unwrap();
        p.pos = [12.0, 70.0, 0.0];
        p.health = 20.0;
        p.hurt_cooldown = 0;
    }
    g.do_tick();
    assert!((g.players[s0].as_ref().unwrap().health - 20.0).abs() < 1e-4);

    // Outside safe zone (x = 21 -> dist = -11 + 5 = -6 -> floor(6 * 0.5) = 3 damage)
    {
        let p = g.players[s0].as_mut().unwrap();
        p.pos = [21.0, 70.0, 0.0];
        p.hurt_cooldown = 0;
    }
    g.do_tick();
    assert!(
        (g.players[s0].as_ref().unwrap().health - 17.0).abs() < 1e-4,
        "expected 3.0 border damage, hp={}",
        g.players[s0].as_ref().unwrap().health
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pumpkin_carving_equip_and_golems() {
    let (mut g, s0, _s1, _rxs, _txs, dir) = make_game("pumpkins");
    let b = &rine_data::get().blocks;
    let items = &rine_data::get().items;
    let shears = items.by_name("shears").unwrap().id;
    let carved_item = items.by_name("carved_pumpkin").unwrap().id;
    let elytra_item = items.by_name("elytra").unwrap().id;
    let seeds_id = crate::item_use::pumpkin_seeds_id();

    let pos0 = g.players[s0].as_ref().unwrap().pos;
    let base = BlockPos::new(pos0[0].floor() as i32 + 2, pos0[1].floor() as i32, pos0[2].floor() as i32);
    let sp = base.offset(0, 0, 2);
    let cp = base.offset(0, 0, -2);
    let needed = [
        rine_world::ChunkPos::of_block(base.x, base.z),
        rine_world::ChunkPos::of_block(sp.x, sp.z),
        rine_world::ChunkPos::of_block(cp.x, cp.z),
    ];
    for c in needed {
        g.world.request(c);
    }
    while needed.iter().any(|c| !g.world.chunks.contains_key(c)) {
        let t = g.tick;
        g.world.collect_loaded(t);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    // 1. Carve pumpkin with shears on south face (face=3 -> facing=south)
    g.world.set_block(base, b.default_state("pumpkin"));
    {
        let p = g.players[s0].as_mut().unwrap();
        p.held = 0;
        p.inv.slots[36] = Stack::new(shears, 1);
    }
    use_item_on(&mut g, s0, 0, base, 3, (0.5, 0.5, 1.0), 1);
    let st = g.world.get_block(base.x, base.y, base.z);
    assert_eq!(b.block_of(st).name, "minecraft:carved_pumpkin");
    assert_eq!(b.get_prop(st, "facing"), Some("south"));
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[36].damage, 1);
    assert!(
        g.entities.list.iter().any(|e| matches!(&e.kind, entity::Kind::Item { stack, .. } if stack.item == seeds_id && stack.count == 4)),
        "expected 4 dropped pumpkin seeds"
    );

    // 2. Right-click equip carved_pumpkin onto head (slot 5) and elytra onto chest (slot 6)
    {
        let p = g.players[s0].as_mut().unwrap();
        p.inv.slots[36] = Stack::new(carved_item, 1);
        p.inv.slots[37] = Stack::new(elytra_item, 1);
    }
    super::super::survival::use_item(&mut g, s0, 0, 2);
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[5].item, carved_item);
    assert!(g.players[s0].as_ref().unwrap().inv.slots[36].is_empty());
    g.players[s0].as_mut().unwrap().held = 1;
    super::super::survival::use_item(&mut g, s0, 0, 3);
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[6].item, elytra_item);

    // 3. Placing carved_pumpkin atop 2 snow_blocks spawns snow_golem; atop copper_block spawns copper_golem + copper_chest
    g.world.set_block(sp, b.default_state("snow_block"));
    g.world.set_block(sp.offset(0, 1, 0), b.default_state("snow_block"));
    g.world.set_block(sp.offset(0, 2, 0), b.default_state("carved_pumpkin"));
    g.try_spawn_golem_at(sp.offset(0, 2, 0), b.default_state("carved_pumpkin"));
    let snow_ty = rine_data::get().entities.id("snow_golem").unwrap() as u16;
    assert!(b.is_air(g.world.get_block(sp.x, sp.y, sp.z)));
    assert!(g.entities.list.iter().any(|e| e.ty == snow_ty));

    g.world.set_block(cp, b.default_state("copper_block"));
    let head = b.default_state("carved_pumpkin");
    g.world.set_block(cp.offset(0, 1, 0), head);
    g.try_spawn_golem_at(cp.offset(0, 1, 0), head);
    let cg_ty = rine_data::get().entities.id("copper_golem").unwrap() as u16;
    assert_eq!(b.block_of(g.world.get_block(cp.x, cp.y, cp.z)).name, "minecraft:copper_chest");
    assert!(g.entities.list.iter().any(|e| e.ty == cg_ty));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fireworks_crossbow_and_wind_charge_mechanics() {
    let (mut g, s0, _s1, _rxs, txs, dir) = make_game("fw_xbow_wc");
    let b = &rine_data::get().blocks;
    let items = &rine_data::get().items;
    let fw_id = items.by_name("firework_rocket").unwrap().id;
    let xbow_id = items.by_name("crossbow").unwrap().id;
    let arrow_id = items.by_name("arrow").unwrap().id;
    let wc_id = items.by_name("wind_charge").unwrap().id;
    let elytra_id = items.by_name("elytra").unwrap().id;

    let pos0 = g.players[s0].as_ref().unwrap().pos;
    let ground = BlockPos::new(pos0[0].floor() as i32 + 1, pos0[1].floor() as i32 - 1, pos0[2].floor() as i32);
    g.world.set_block(ground, b.default_state("stone"));
    g.world.set_block(ground.offset(0, 1, 0), 0);

    // 1. Ground firework launch via use_item_on
    {
        let p = g.players[s0].as_mut().unwrap();
        p.held = 0;
        p.inv.slots[36] = Stack::new(fw_id, 3);
    }
    use_item_on(&mut g, s0, 0, ground, 1, (0.5, 1.0, 0.5), 1);
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[36].count, 2);
    let fw_ty = rine_data::get().entities.id("firework_rocket").unwrap() as u16;
    assert!(g.entities.list.iter().any(|e| e.ty == fw_ty && e.spawn_meta.is_some()));

    // 2. Elytra boost firework in air while fall_flying
    {
        let p = g.players[s0].as_mut().unwrap();
        p.inv.slots[6] = Stack::new(elytra_id, 1);
        p.fall_flying = true;
        p.on_ground = false;
        p.yaw = 0.0;
        p.pitch = 0.0;
        p.vel = [0.0, 0.0, 0.0];
    }
    super::super::survival::use_item(&mut g, s0, 0, 2);
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[36].count, 1);
    g.do_tick();
    assert!(g.players[s0].as_ref().unwrap().vel[2] > 0.5, "elytra firework must boost forward velocity");

    // 3. Crossbow charge (25 ticks) -> stores charged_projectiles -> second right-click fires arrow
    {
        let p = g.players[s0].as_mut().unwrap();
        p.fall_flying = false;
        p.held = 1;
        p.inv.slots[37] = Stack::new(xbow_id, 1);
        p.inv.slots[38] = Stack::new(arrow_id, 4);
    }
    super::super::survival::use_item(&mut g, s0, 0, 3);
    for _ in 0..26 { g.do_tick(); }
    assert!(!crate::item_use::crossbow_charged(&g.players[s0].as_ref().unwrap().inv.slots[37]).is_empty());
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[38].count, 3);
    super::super::survival::use_item(&mut g, s0, 0, 4);
    assert!(crate::item_use::crossbow_charged(&g.players[s0].as_ref().unwrap().inv.slots[37]).is_empty());
    assert!(g.entities.list.iter().any(|e| matches!(e.kind, entity::Kind::Arrow { .. })));

    // 4. Wind charge throw + 10-tick cooldown
    {
        let p = g.players[s0].as_mut().unwrap();
        p.held = 2;
        p.inv.slots[38] = Stack::new(wc_id, 2);
    }
    super::super::survival::use_item(&mut g, s0, 0, 5);
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[38].count, 1);
    super::super::survival::use_item(&mut g, s0, 0, 6);
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[38].count, 1, "wind charge 10-tick cooldown must hold");
    assert!(g.entities.list.iter().any(|e| matches!(e.kind, entity::Kind::HurtingProj { .. })));

    // 5. Bundle continuous drop (`BundleItem.use` / `onUseTick`) + `S_BUNDLE_ITEM_SELECTED`
    let bundle_id = rine_data::get().items.by_name("bundle").unwrap().id;
    let diamond_id = rine_data::get().items.by_name("diamond").unwrap().id;
    let emerald_id = rine_data::get().items.by_name("emerald").unwrap().id;
    let mut bundle_stack = Stack::new(bundle_id, 1);
    assert_eq!(crate::item_use::bundle::try_insert(&mut bundle_stack, &mut Stack::new(diamond_id, 2)), 2);
    assert_eq!(crate::item_use::bundle::try_insert(&mut bundle_stack, &mut Stack::new(emerald_id, 3)), 3);
    {
        let p = g.players[s0].as_mut().unwrap();
        p.held = 3;
        p.inv.slots[39] = bundle_stack;
    }
    let pkt_body = |id: i32, f: &dyn Fn(&mut bytes::BytesMut)| {
        use rine_protocol::Writer;
        let mut b = bytes::BytesMut::new();
        b.w_varint(id);
        f(&mut b);
        b
    };
    let item_count_before = g.entities.list.iter().filter(|e| matches!(e.kind, entity::Kind::Item { .. })).count();
    let _ = txs[0].send(pkt_body(rine_protocol::ids::play::S_BUNDLE_ITEM_SELECTED, &|b| {
        use rine_protocol::Writer;
        b.w_varint(39);
        b.w_varint(1);
    }));
    let _ = txs[0].send(pkt_body(rine_protocol::ids::play::S_USE_ITEM, &|b| {
        use rine_protocol::Writer;
        b.w_varint(0);
        b.w_varint(7);
        b.w_f32(0.0);
        b.w_f32(0.0);
    }));
    g.do_tick();
    let items_after_t0: Vec<_> = g.entities.list.iter().filter_map(|e| match &e.kind {
        entity::Kind::Item { stack, .. } => Some((stack.item, stack.count)),
        _ => None,
    }).collect();
    assert_eq!(items_after_t0.len(), item_count_before + 1);
    assert_eq!(items_after_t0.last().copied(), Some((diamond_id, 2)));
    for _ in 1..=11 {
        g.do_tick();
    }
    assert_eq!(
        g.entities.list.iter().filter(|e| matches!(e.kind, entity::Kind::Item { .. })).count(),
        item_count_before + 1,
        "ticks 1..=11 must not drop from bundle"
    );
    g.do_tick();
    assert_eq!(
        g.entities.list.iter().filter(|e| matches!(e.kind, entity::Kind::Item { .. })).count(),
        item_count_before + 2,
        "tick 12 must drop second stack from bundle"
    );
    assert!(g.players[s0].as_ref().unwrap().inv.slots[39].patch.is_none());
    super::super::survival::release_use_item(&mut g, s0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn combat_enchantments_protection_feather_falling_breach_and_thorns() {
    let (mut g, s0, s1, _rxs, _txs, dir) = make_game("ench_defense");
    let items = &rine_data::get().items;
    let eid0 = g.players[s0].as_ref().unwrap().eid;
    let eid1 = g.players[s1].as_ref().unwrap().eid;

    // 1. Full diamond armor with Protection IV each (total EPF = 16 -> 1 - 16/25 = 0.36)
    let mut helm = Stack::new(items.by_name("diamond_helmet").unwrap().id, 1);
    let mut chest = Stack::new(items.by_name("diamond_chestplate").unwrap().id, 1);
    let mut legs = Stack::new(items.by_name("diamond_leggings").unwrap().id, 1);
    let mut boots = Stack::new(items.by_name("diamond_boots").unwrap().id, 1);
    entity::ai::equip::add_enchantment(&mut helm, "minecraft:protection", 4);
    entity::ai::equip::add_enchantment(&mut chest, "minecraft:protection", 4);
    entity::ai::equip::add_enchantment(&mut legs, "minecraft:protection", 4);
    entity::ai::equip::add_enchantment(&mut boots, "minecraft:protection", 4);
    entity::ai::equip::add_enchantment(&mut boots, "minecraft:feather_falling", 4);
    {
        let p = g.player(s0).unwrap();
        p.inv.slots[5] = helm;
        p.inv.slots[6] = chest;
        p.inv.slots[7] = legs;
        p.inv.slots[8] = boots;
    }
    super::super::track::equipment_changed(&mut g, s0);
    assert!(damage(&mut g, s0, 10.0, "mob_attack"));
    let hp = g.players[s0].as_ref().unwrap().health;
    // Armor reduces 10.0 -> 3.0; Protection 16 EPF reduces 3.0 -> 3.0 * 0.36 = 1.08 -> 18.92 HP
    assert!((hp - 18.92).abs() < 1e-3, "expected 18.92 HP after diamond + Prot IV, got {hp}");

    // 2. Feather Falling IV + Protection IV caps EPF at 20 (16 + 12 = 28 -> 20 -> 80% fall reduction)
    g.player(s0).unwrap().hurt_cooldown = 0;
    g.player(s0).unwrap().health = 20.0;
    assert!(damage(&mut g, s0, 10.0, "fall"));
    let hp_fall = g.players[s0].as_ref().unwrap().health;
    assert!((hp_fall - 18.0).abs() < 1e-4, "expected 18.0 HP (2.0 dmg) after capped 20 EPF on fall, got {hp_fall}");

    // 3. Breach IV on attacker's mace pierces 60% of armorFraction (0.70 -> 0.10 -> 9.0 pre-EPF, 9.0 * 0.36 = 3.24 dmg)
    let mut mace = Stack::new(items.by_name("mace").unwrap().id, 1);
    entity::ai::equip::add_enchantment(&mut mace, "minecraft:breach", 4);
    {
        let p1 = g.player(s1).unwrap();
        p1.inv.slots[36] = mace;
        p1.held = 0;
        p1.pos = [0.0, 64.0, 2.0];
        p1.attack_ticks = 100;
    }
    super::super::track::equipment_changed(&mut g, s1);
    {
        let p0 = g.player(s0).unwrap();
        p0.pos = [0.0, 64.0, 0.0];
        p0.hurt_cooldown = 0;
        p0.health = 20.0;
    }
    attack(&mut g, s1, eid0);
    let hp_breach = g.players[s0].as_ref().unwrap().health;
    // Mace base dmg = 1.0 + 5.0 = 6.0 -> armorFraction(6, 20, 8)=18.5/25=0.74 -> 0.74 - 0.60 = 0.14 -> 6*(1-0.14)=5.16 -> *0.36 = 1.8576
    assert!((hp_breach - (20.0 - 1.8576)).abs() < 1e-2, "expected Breach IV damage through diamond+ProtIV, got hp={hp_breach}");

    // 4. Thorns on victim chestplate reflects 1..5 damage to attacker & wears chestplate by 2 durability
    let mut thorns_chest = Stack::new(items.by_name("diamond_chestplate").unwrap().id, 1);
    entity::ai::equip::add_enchantment(&mut thorns_chest, "minecraft:thorns", 7); // 0.15 * 7 = 1.05 -> 100% proc
    {
        let p0 = g.player(s0).unwrap();
        p0.inv.slots[5] = Stack::EMPTY;
        p0.inv.slots[6] = thorns_chest;
        p0.inv.slots[7] = Stack::EMPTY;
        p0.inv.slots[8] = Stack::EMPTY;
        p0.hurt_cooldown = 0;
        p0.health = 20.0;
    }
    super::super::track::equipment_changed(&mut g, s0);
    {
        let p1 = g.player(s1).unwrap();
        p1.inv.slots[36] = Stack::new(items.by_name("wooden_sword").unwrap().id, 1);
        p1.held = 0;
        p1.hurt_cooldown = 0;
        p1.health = 20.0;
        p1.attack_ticks = 100;
    }
    super::super::track::equipment_changed(&mut g, s1);
    attack(&mut g, s1, eid0);
    let p1_hp = g.players[s1].as_ref().unwrap().health;
    assert!(p1_hp < 20.0 && p1_hp >= 15.0, "expected Thorns damage 1..5 on attacker, got hp={p1_hp}");
    // Chestplate took armor wear (1 from 4 dmg) + 2 from Thorns = 3 durability wear
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[6].damage, 3);

    // Unused variable check
    let _ = eid1;
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn combat_enchantments_melee_fire_knockback_bane_sweeping_and_looting() {
    let (mut g, s0, s1, _rxs, _txs, dir) = make_game("ench_offense");
    let data = rine_data::get();
    let items = &data.items;
    let eid0 = g.players[s0].as_ref().unwrap().eid;
    let pos0 = g.players[s0].as_ref().unwrap().pos;
    g.players[s1].as_mut().unwrap().pos = [pos0[0] + 50.0, pos0[1], pos0[2]];

    let zombie_ty = data.entities.id("zombie").unwrap() as u16;
    let spider_ty = data.entities.id("spider").unwrap() as u16;

    // 1. Smite V diamond sword deals 7.0 + 12.5 = 19.5 to zombie (base 1 + 6 sword = 7)
    let mut smite_sword = Stack::new(items.by_name("diamond_sword").unwrap().id, 1);
    entity::ai::equip::add_enchantment(&mut smite_sword, "minecraft:smite", 5);
    entity::ai::equip::add_enchantment(&mut smite_sword, "minecraft:fire_aspect", 2);
    entity::ai::equip::add_enchantment(&mut smite_sword, "minecraft:knockback", 2);
    entity::ai::equip::add_enchantment(&mut smite_sword, "minecraft:sweeping_edge", 3);
    {
        let p0 = g.player(s0).unwrap();
        p0.inv.slots[36] = smite_sword;
        p0.held = 0;
        p0.attack_ticks = 100;
        p0.on_ground = true;
        p0.sprinting = false;
        p0.vel = [0.0; 3];
    }
    super::super::track::equipment_changed(&mut g, s0);
    // Sweeping Edge III -> sweeping_damage_ratio = 3 / (3 + 1) = 0.75
    let sweep_ratio = g.cs.effect.attr_value(eid0, super::super::cmd::commands::effect::ATTR_SWEEPING_DAMAGE_RATIO);
    assert!((sweep_ratio - 0.75).abs() < 1e-6, "expected sweeping_damage_ratio 0.75, got {sweep_ratio}");

    let z_eid = entity::spawn_mob(&mut g, zombie_ty, [pos0[0], pos0[1], pos0[2] + 2.0]);
    if let Some(zi) = g.entities.slot_of(z_eid) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[zi].kind {
            m.health = 50.0;
            m.max_health = 50.0;
        }
    }
    // Place an adjacent spider within sweep box to test Sweeping Edge + Fire Aspect on sweep
    let sp_eid = entity::spawn_mob(&mut g, spider_ty, [pos0[0] + 0.6, pos0[1], pos0[2] + 2.0]);
    attack(&mut g, s0, z_eid);
    {
        let ze = g.entities.get(z_eid).unwrap();
        let entity::Kind::Mob(zm) = &ze.kind else { panic!("expected zombie") };
        // Zombie has 2 natural armor -> armor_fraction(19.5, 2, 0)=0.08 -> 19.5*0.92? Wait:
        // Let's check: realArmor = clamp(2 - 19.5/2, 0.4, 20) = 0.4 -> 0.4/25 = 0.016 -> 19.5 * (1 - 0.016) = 19.188 -> hp = 50 - 19.188 = 30.812
        assert!(zm.health < 35.0, "expected Smite V high damage on zombie, hp={}", zm.health);
        assert_eq!(zm.fire_ticks, 160, "expected Fire Aspect II 160 fire ticks");
        // Knockback II extra knockback (> 0.5)
        assert!(ze.vel[2] > 0.6 || ze.vel[2].abs() > 0.6, "expected strong Knockback II velocity, vel={:?}", ze.vel);

        let se = g.entities.get(sp_eid).unwrap();
        let entity::Kind::Mob(sm) = &se.kind else { panic!("expected spider") };
        // Sweep damage = 1.0 + 0.75 * 7.0 = 6.25 (Smite does not apply to spider) -> 16.0 - 6.25 = 9.75
        assert!((sm.health - 9.75).abs() < 1e-2, "expected Sweeping Edge III 6.25 dmg on spider, hp={}", sm.health);
        assert_eq!(sm.fire_ticks, 160, "sweep attack must also trigger Fire Aspect");
    }

    // 2. Bane of Arthropods III vs spider deals +7.5 bonus and inflicts Slowness IV
    let mut bane_sword = Stack::new(items.by_name("wooden_sword").unwrap().id, 1); // +3 dmg -> base 4.0
    entity::ai::equip::add_enchantment(&mut bane_sword, "minecraft:bane_of_arthropods", 3);
    {
        let p0 = g.player(s0).unwrap();
        p0.inv.slots[36] = bane_sword;
        p0.attack_ticks = 100;
    }
    super::super::track::equipment_changed(&mut g, s0);
    let sp2_eid = entity::spawn_mob(&mut g, spider_ty, [pos0[0], pos0[1], pos0[2] + 2.0]);
    if let Some(si) = g.entities.slot_of(sp2_eid) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.health = 20.0;
            m.hurt_cooldown = 0;
        }
    }
    attack(&mut g, s0, sp2_eid);
    {
        let se2 = g.entities.get(sp2_eid).unwrap();
        let entity::Kind::Mob(sm2) = &se2.kind else { panic!("expected spider") };
        // 4.0 base + 7.5 Bane III = 11.5 -> 20.0 - 11.5 = 8.5 HP
        assert!((sm2.health - 8.5).abs() < 1e-3, "expected 8.5 HP after Bane III, got {}", sm2.health);
        assert!((30..=60).contains(&sm2.slowness_ticks), "expected 30..=60 Slowness ticks, got {}", sm2.slowness_ticks);
        let has_slow = g.cs.effect.active_effects(sp2_eid).iter().any(|e| e.id == "minecraft:slowness" && e.amp == 3);
        assert!(has_slow, "expected Slowness IV effect recorded for spider");
    }

    // 3. Fire Protection IV reduces Fire Aspect burn duration via BURNING_TIME (-60%)
    let mut fp_chest = Stack::new(items.by_name("diamond_chestplate").unwrap().id, 1);
    entity::ai::equip::add_enchantment(&mut fp_chest, "minecraft:fire_protection", 4);
    {
        let p1 = g.player(s1).unwrap();
        p1.inv.slots[6] = fp_chest;
        p1.fire_ticks = 0;
    }
    super::super::track::equipment_changed(&mut g, s1);
    ignite_player_from_attack(&mut g, s1, 2);
    assert_eq!(g.players[s1].as_ref().unwrap().fire_ticks, 64, "160 * (1 - 0.6) = 64 ticks");

    // 4. Looting III increases mob drops & equipment drop chance
    let mut looting_sword = Stack::new(items.by_name("diamond_sword").unwrap().id, 1);
    entity::ai::equip::add_enchantment(&mut looting_sword, "minecraft:looting", 10);
    {
        let p0 = g.player(s0).unwrap();
        p0.inv.slots[36] = looting_sword;
        p0.attack_ticks = 100;
    }
    super::super::track::equipment_changed(&mut g, s0);
    let cow_ty = data.entities.id("cow").unwrap() as u16;
    let cow_eid = entity::spawn_mob(&mut g, cow_ty, [pos0[0], pos0[1], pos0[2] + 2.0]);
    if let Some(ci) = g.entities.slot_of(cow_eid) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[ci].kind {
            m.health = 1.0;
        }
    }
    let items_before = g.entities.list.iter().filter(|e| matches!(e.kind, entity::Kind::Item { .. })).count();
    attack(&mut g, s0, cow_eid);
    let beef_id = items.by_name("beef").unwrap().id;
    let total_beef: i32 = g.entities.list.iter().skip(items_before).filter_map(|e| match &e.kind {
        entity::Kind::Item { stack, .. } if stack.item == beef_id => Some(stack.count),
        _ => None,
    }).sum();
    // Base beef is 1..=3; with Looting X we should exceed normal max 3 (or check deterministic drop function)
    let mut s_a = 12345u64;
    let mut s_b = 12345u64;
    let base_drops = entity::ai::mob_drops_ctx_with_looting(cow_ty, &mut s_a, false, true, 1, 0);
    let loot_drops = entity::ai::mob_drops_ctx_with_looting(cow_ty, &mut s_b, false, true, 1, 5);
    let sum_counts = |v: &[Stack]| -> i32 { v.iter().map(|s| s.count).sum() };
    assert!(sum_counts(&loot_drops) > sum_counts(&base_drops), "Looting 5 must increase drop counts");
    assert!(total_beef >= 1, "killed cow must drop beef, got {total_beef}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fishing_rod_cast_hook_retrieve_catch_and_auto_stop() {
    let (mut g, s0, _s1, _rxs, _txs, dir) = make_game("fishing");
    let data = rine_data::get();
    let rod_id = data.items.by_name("fishing_rod").unwrap().id;
    let stone_id = data.items.by_name("stone").unwrap().id;
    let water = data.blocks.default_state("water");

    let mut rod = Stack::new(rod_id, 1);
    entity::ai::equip::add_enchantment(&mut rod, "minecraft:lure", 3);
    entity::ai::equip::add_enchantment(&mut rod, "minecraft:luck_of_the_sea", 2);

    let p0_pos = {
        let p0 = g.player(s0).unwrap();
        p0.gamemode = 0;
        p0.held = 0;
        p0.inv.slots[36] = rod;
        p0.inv.slots[37] = Stack::new(stone_id, 1);
        p0.yaw = 0.0;
        p0.pitch = 20.0;
        p0.pos
    };
    let c0 = rine_world::ChunkPos::of_block(p0_pos[0].floor() as i32, p0_pos[2].floor() as i32);
    for dx in -1..=1 {
        for dz in -1..=1 {
            g.world.request(rine_world::ChunkPos::new(c0.x + dx, c0.z + dz));
        }
    }
    while !(-1..=1).all(|dx| (-1..=1).all(|dz| g.world.chunks.contains_key(&rine_world::ChunkPos::new(c0.x + dx, c0.z + dz)))) {
        let t = g.tick;
        g.world.collect_loaded(t);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }

    // 1. Cast sets p.fishing_bobber with vanilla luck/lure_speed & spawn_data == owner_eid
    crate::game::survival::use_item(&mut g, s0, 0, 1);
    let bob1 = g.players[s0].as_ref().unwrap().fishing_bobber.expect("cast must spawn bobber");
    let owner_eid = g.players[s0].as_ref().unwrap().eid;
    {
        let ent = g.entities.get(bob1).unwrap();
        assert_eq!(ent.spawn_data, owner_eid);
        match ent.kind {
            entity::Kind::SpecialProj {
                kind: crate::game::projectile::SpecialProjKind::FishingBobber(b),
                ..
            } => {
                assert_eq!(b.luck, 2);
                assert_eq!(b.lure_speed, 300);
            }
            _ => panic!("expected FishingBobber"),
        }
    }

    // 2. Switching away from fishing rod triggers shouldStopFishing on next tick
    g.player(s0).unwrap().held = 1;
    g.do_tick();
    assert!(g.players[s0].as_ref().unwrap().fishing_bobber.is_none());
    assert!(g.entities.get(bob1).is_none());

    // 3. Build a 7x7x4 water pool ahead of player and cast into it until fish bites, then retrieve
    let cx = p0_pos[0].floor() as i32;
    let cy = p0_pos[1].floor() as i32;
    let cz = p0_pos[2].floor() as i32 + 4;
    for dx in -3..=3 {
        for dz in -3..=3 {
            for dy in -2..=0 {
                g.world.set_block(rine_protocol::BlockPos::new(cx + dx, cy + dy, cz + dz), water);
            }
            for dy in 1..=4 {
                g.world.set_block(rine_protocol::BlockPos::new(cx + dx, cy + dy, cz + dz), 0);
            }
        }
    }
    g.player(s0).unwrap().held = 0;
    crate::game::survival::use_item(&mut g, s0, 0, 2);
    let bob2 = g.players[s0].as_ref().unwrap().fishing_bobber.expect("recast must spawn bobber");
    if let Some(si) = g.entities.slot_of(bob2) {
        g.entities.list[si].pos = [cx as f64 + 0.5, cy as f64 + 0.85, cz as f64 + 0.5];
        g.entities.list[si].vel = [0.0, -0.02, 0.0];
    }

    let mut caught_bite = false;
    for _ in 0..800 {
        g.do_tick();
        if let Some(ent) = g.entities.get(bob2) {
            if let entity::Kind::SpecialProj {
                kind: crate::game::projectile::SpecialProjKind::FishingBobber(b),
                ..
            } = ent.kind
            {
                if b.nibble > 0 {
                    caught_bite = true;
                    break;
                }
            }
        }
    }
    assert!(caught_bite, "bobber in water pool must enter biting/nibble state");

    let items_before = g.entities.list.iter().filter(|e| matches!(e.kind, entity::Kind::Item { .. })).count();
    let xp_before = g.entities.list.iter().filter(|e| matches!(e.kind, entity::Kind::XpOrb { .. })).count();
    crate::game::survival::use_item(&mut g, s0, 0, 3);
    assert!(g.players[s0].as_ref().unwrap().fishing_bobber.is_none());
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[36].damage, 1, "catching fish wears 1 durability");
    let items_after = g.entities.list.iter().filter(|e| matches!(e.kind, entity::Kind::Item { .. })).count();
    let xp_after = g.entities.list.iter().filter(|e| matches!(e.kind, entity::Kind::XpOrb { .. })).count();
    assert!(items_after > items_before, "retrieving during nibble must spawn caught item");
    assert!(xp_after > xp_before, "retrieving during nibble must spawn fishing XP");

    // 4. Hooking an ItemEntity pulls it toward owner and wears 3 durability
    let target_item_pos = [p0_pos[0], p0_pos[1] + 1.0, p0_pos[2] + 5.0];
    entity::spawn_item(&mut g, target_item_pos, [0.0; 3], Stack::new(stone_id, 1), 10);
    let item_eid = g.entities.list.last().unwrap().eid;
    crate::game::survival::use_item(&mut g, s0, 0, 4);
    let bob3 = g.players[s0].as_ref().unwrap().fishing_bobber.unwrap();
    if let Some(si) = g.entities.slot_of(bob3) {
        if let entity::Kind::SpecialProj {
            kind: crate::game::projectile::SpecialProjKind::FishingBobber(ref mut b),
            ..
        } = g.entities.list[si].kind
        {
            b.state = crate::game::projectile::FishHookState::HookedInEntity;
            b.hooked_eid = item_eid;
            g.entities.list[si].pos = target_item_pos;
        }
    }
    crate::game::survival::use_item(&mut g, s0, 0, 5);
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[36].damage, 4, "reeling hooked item wears +3 durability");
    let pulled_vz = g.entities.get(item_eid).unwrap().vel[2];
    assert!(pulled_vz < 0.0, "hooked item must be pulled toward owner (neg z), got {pulled_vz}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn guardian_and_elder_guardian_beam_thorns_targeting_and_mining_fatigue() {
    let (mut g, pslot, s_other, _out_rxs, _in_txs, dir) = make_game("guardian_parity");
    let ents = &rine_data::get().entities;
    let ty = |name: &str| ents.id(name).unwrap() as u16;
    let item_id = |name: &str| rine_data::get().items.by_name(name).unwrap().id;
    let water_st = rine_data::get().blocks.default_state("water");
    let stone_st = rine_data::get().blocks.default_state("stone");

    if let Some(idx) = crate::game::cmd::rules::GameRules::index("spawn_mobs") {
        g.rules.set(idx, crate::game::cmd::rules::Value::Bool(false));
    }
    for cx in -1..=1 {
        for cz in -1..=1 {
            let cp = rine_world::ChunkPos::new(cx, cz);
            let mut c = rine_world::Chunk::new(cp);
            for x in 0..16 {
                for z in 0..16 {
                    c.set_raw(x, 63, z, stone_st);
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
    for x in -4..=12 {
        for z in -4..=12 {
            for y in 64..=66 {
                crate::game::redstone::set_block(&mut g, rine_protocol::BlockPos::new(x, y, z), water_st);
            }
        }
    }
    if let Some(p) = g.player(s_other) {
        p.gamemode = 3; // spectator so only pslot is a valid target
    }
    let peid = g.player(pslot).unwrap().eid;
    if let Some(p) = g.player(pslot) {
        p.pos = [0.5, 64.0, 0.5];
        p.gamemode = 0;
        p.health = 20.0;
        p.hurt_cooldown = 0;
    }

    // 1. GuardianAttackSelector: ignores Cod and ignores player at d <= 3.0, targets Axolotl > 3.0
    let g_eid = entity::spawn_mob(&mut g, ty("guardian"), [0.5, 64.0, 2.5]);
    let cod_eid = entity::spawn_mob(&mut g, ty("cod"), [0.5, 64.0, 7.5]);
    for _ in 0..30 {
        g.do_tick();
    }
    if let Some(entity::Kind::Mob(m)) = g.entities.get(g_eid).map(|e| &e.kind) {
        assert_eq!(m.target, None, "guardian must not target cod or player within 3 blocks");
        assert_eq!(m.guardian_attack_target, 0);
    }
    if let Some(si) = g.entities.slot_of(cod_eid) {
        g.entities.list[si].removed = true;
    }

    let ax_eid = entity::spawn_mob(&mut g, ty("axolotl"), [0.5, 64.0, 8.5]);
    if let Some(p) = g.player(pslot) {
        p.gamemode = 1;
    }
    let mut targeted_axolotl = false;
    for _ in 0..40 {
        g.do_tick();
        if let Some(entity::Kind::Mob(m)) = g.entities.get(g_eid).map(|e| &e.kind) {
            if m.target == Some(entity::ai::sense::MobTarget::Mob(ax_eid)) {
                targeted_axolotl = true;
                break;
            }
        }
    }
    assert!(targeted_axolotl, "guardian must target axolotl > 3 blocks away");
    if let Some(si) = g.entities.slot_of(ax_eid) {
        g.entities.list[si].removed = true;
    }

    // 2. Guardian beam warmup (10t -> DATA_ID_ATTACK_TARGET), LOS break cancellation, and 80t laser damage
    g.cs.world.difficulty = Some(2);
    if let Some(si) = g.entities.slot_of(g_eid) {
        g.entities.list[si].pos = [0.5, 64.0, 8.5];
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.target = None;
            m.guardian_attack_target = 0;
        }
    }
    if let Some(p) = g.player(pslot) {
        p.gamemode = 0;
        p.health = 20.0;
        p.hurt_cooldown = 0;
        p.pos = [0.5, 64.0, 0.5];
    }

    let mut beam_started = false;
    for _ in 0..60 {
        g.do_tick();
        if let Some(entity::Kind::Mob(m)) = g.entities.get(g_eid).map(|e| &e.kind) {
            if m.guardian_attack_target == peid {
                beam_started = true;
                break;
            }
        }
    }
    assert!(beam_started, "guardian must set DATA_ID_ATTACK_TARGET to player eid after 10t warmup");

    for y in 64..=66 {
        crate::game::redstone::set_block(&mut g, rine_protocol::BlockPos::new(0, y, 4), stone_st);
    }
    g.do_tick();
    if let Some(entity::Kind::Mob(m)) = g.entities.get(g_eid).map(|e| &e.kind) {
        assert_eq!(m.guardian_attack_target, 0, "guardian must clear DATA_ID_ATTACK_TARGET when LOS breaks");
        assert_eq!(m.target, None, "guardian must clear target when LOS breaks");
    }
    for y in 64..=66 {
        crate::game::redstone::set_block(&mut g, rine_protocol::BlockPos::new(0, y, 4), water_st);
    }

    // Normal difficulty: 1.0 indirect_magic (bypasses armor) + (6.0 - 1.0 = 5.0) mob_attack (reduced by diamond chestplate)
    if let Some(si) = g.entities.slot_of(g_eid) {
        g.entities.list[si].pos = [0.5, 64.0, 8.5];
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.target = Some(entity::ai::sense::MobTarget::Player(pslot));
            m.guardian_attack_target = 0;
        }
    }
    if let Some(p) = g.player(pslot) {
        p.health = 20.0;
        p.hurt_cooldown = 0;
        p.inv.slots[6] = Stack::new(item_id("diamond_chestplate"), 1);
    }
    crate::game::track::equipment_changed(&mut g, pslot);
    let mut hit_landed = false;
    for _ in 0..100 {
        g.do_tick();
        if g.player(pslot).unwrap().health < 20.0 {
            hit_landed = true;
            break;
        }
    }
    assert!(hit_landed, "guardian beam must damage target after 10+80 ticks");
    let hp_after_armored_beam = g.player(pslot).unwrap().health;
    assert!(hp_after_armored_beam < 18.0 && hp_after_armored_beam > 14.0, "expected magic+armored physical beam damage, got hp={hp_after_armored_beam}");

    // 3. Guardian spikes thorns: reflects 2.0 when stationary, 0 when moving
    if let Some(p) = g.player(pslot) {
        p.inv.slots[6] = Stack::EMPTY;
        p.health = 20.0;
        p.hurt_cooldown = 0;
        p.pos = [0.5, 64.0, 6.5];
        p.inv.slots[36] = Stack::new(item_id("wooden_sword"), 1);
        p.held = 0;
        p.attack_ticks = 20;
    }
    crate::game::track::equipment_changed(&mut g, pslot);
    if let Some(si) = g.entities.slot_of(g_eid) {
        g.entities.list[si].pos = [0.5, 64.0, 8.5];
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.guardian_moving = false;
            m.hurt_cooldown = 0;
        }
    }
    crate::game::interact::attack(&mut g, pslot, g_eid);
    assert!((g.player(pslot).unwrap().health - 18.0).abs() < 1e-4, "stationary guardian thorns must deal 2.0 damage on Normal");

    if let Some(p) = g.player(pslot) {
        p.health = 20.0;
        p.hurt_cooldown = 0;
        p.attack_ticks = 20;
    }
    if let Some(si) = g.entities.slot_of(g_eid) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.guardian_moving = true;
            m.hurt_cooldown = 0;
        }
    }
    crate::game::interact::attack(&mut g, pslot, g_eid);
    assert!((g.player(pslot).unwrap().health - 20.0).abs() < 1e-4, "moving guardian must NOT reflect thorns damage");
    if let Some(si) = g.entities.slot_of(g_eid) {
        g.entities.list[si].removed = true;
    }

    // 4. ElderGuardian: persistence_required, 60t beam even at <= 3 blocks, and Mining Fatigue III aura every 1200 ticks
    let eg_eid = entity::spawn_mob(&mut g, ty("elder_guardian"), [0.5, 64.0, 2.5]);
    if let Some(entity::Kind::Mob(m)) = g.entities.get(eg_eid).map(|e| &e.kind) {
        assert!(m.persistence_required, "elder_guardian must set persistence_required");
    }
    if let Some(p) = g.player(pslot) {
        p.pos = [0.5, 64.0, 0.5];
        p.health = 20.0;
        p.hurt_cooldown = 0;
    }
    if let Some(si) = g.entities.slot_of(eg_eid) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            m.target = Some(entity::ai::sense::MobTarget::Player(pslot));
        }
    }
    let mut eg_hit = false;
    for _ in 0..85 {
        g.do_tick();
        if g.player(pslot).unwrap().health < 20.0 {
            eg_hit = true;
            break;
        }
    }
    assert!(eg_hit, "elder_guardian must fire 60t laser even within 3 blocks");
    assert!((g.player(pslot).unwrap().health - 12.0).abs() < 1e-4, "elder_guardian unarmored beam on Normal must deal 8.0 total damage");

    let cur = g.tick as i64;
    let rem = (cur + eg_eid as i64).rem_euclid(1200);
    let target_tick = if rem == 0 { cur } else { cur + (1200 - rem) };
    g.tick = (target_tick - 1) as u64;
    g.cs.effect.effects.remove(&peid);
    g.do_tick();
    let mf = g
        .cs
        .effect
        .active_effects(peid)
        .iter()
        .find(|e| e.id == "minecraft:mining_fatigue")
        .expect("elder_guardian must inflict mining_fatigue within 50 blocks every 1200 ticks");
    assert_eq!(mf.amp, 2, "elder_guardian mining fatigue must be level III (amp 2)");
    assert!(mf.dur >= 5999, "elder_guardian mining fatigue duration must be 6000 ticks");

    if let Some(list) = g.cs.effect.effects.get_mut(&peid) {
        if let Some(e) = list.iter_mut().find(|e| e.id == "minecraft:mining_fatigue") {
            e.dur = 1500;
        }
    }
    g.tick = (target_tick + 1200 - 1) as u64;
    g.do_tick();
    let dur_not_refreshed = g.cs.effect.active_effects(peid).iter().find(|e| e.id == "minecraft:mining_fatigue").unwrap().dur;
    assert!(dur_not_refreshed < 1600, "must not refresh mining fatigue when > 1199 ticks remain");

    if let Some(list) = g.cs.effect.effects.get_mut(&peid) {
        if let Some(e) = list.iter_mut().find(|e| e.id == "minecraft:mining_fatigue") {
            e.dur = 1100;
        }
    }
    g.tick = (target_tick + 2400 - 1) as u64;
    g.do_tick();
    let dur_refreshed = g.cs.effect.active_effects(peid).iter().find(|e| e.id == "minecraft:mining_fatigue").unwrap().dur;
    assert!(dur_refreshed >= 5999, "must refresh mining fatigue when <= 1199 ticks remain");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn villager_trading_workstation_menu_and_nbt_roundtrip() {
    use rine_protocol::ids::play::{C_MERCHANT_OFFERS, C_OPEN_SCREEN};
    use rine_protocol::{BlockPos, Reader, Writer};

    let (mut g, pslot, _s1, _rxs, _txs, dir) = make_game("villager_trade");
    let stone = rine_data::get().blocks.default_state("stone");
    for cx in -1..=1 {
        for cz in -1..=1 {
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
    let ty = |name: &str| rine_data::get().entities.id(name).unwrap() as u16;
    let composter = rine_data::get().blocks.default_state("composter");
    assert_ne!(composter, 0);

    // 1. Unemployed villager without workstation rejects interact with unhappy_counter=40
    g.day_time = 3000;
    let veid = entity::spawn_mob(&mut g, ty("villager"), [8.5, 64.0, 8.5]);
    if let Some(p) = g.player(pslot) {
        p.pos = [9.5, 64.0, 8.5];
        p.out.clear();
    }
    g.interact_entity(pslot, veid, 0, [0.0; 3]);
    if let Some(entity::Kind::Mob(m)) = g.entities.get(veid).map(|e| &e.kind) {
        let ms = m.merchant.as_deref().unwrap();
        assert_eq!(ms.data.prof, crate::trading::PROF_NONE);
        assert_eq!(ms.unhappy_counter, 40);
        assert!(ms.trading_player.is_none());
    } else {
        panic!("expected MobState on villager");
    }

    // 2. Place composter within 4 blocks and advance staggered work tick -> acquires Farmer + novice offers
    let job_bp = BlockPos::new(10, 64, 8);
    super::super::redstone::set_block(&mut g, job_bp, composter);
    for _ in 0..42 {
        g.do_tick();
    }
    let prof_after = g.entities.get(veid).and_then(|e| match &e.kind {
        entity::Kind::Mob(m) => m.merchant.as_deref().map(|ms| ms.data.prof),
        _ => None,
    });
    assert_eq!(prof_after, Some(crate::trading::PROF_FARMER));

    // 3. Remove workstation while xp == 0 -> resets profession to NONE; place back -> re-acquires Farmer
    super::super::redstone::set_block(&mut g, job_bp, 0);
    for _ in 0..42 {
        g.do_tick();
    }
    assert_eq!(
        g.entities.get(veid).and_then(|e| match &e.kind {
            entity::Kind::Mob(m) => m.merchant.as_deref().map(|ms| ms.data.prof),
            _ => None,
        }),
        Some(crate::trading::PROF_NONE)
    );
    super::super::redstone::set_block(&mut g, job_bp, composter);
    for _ in 0..42 {
        g.do_tick();
    }
    assert_eq!(
        g.entities.get(veid).and_then(|e| match &e.kind {
            entity::Kind::Mob(m) => m.merchant.as_deref().map(|ms| ms.data.prof),
            _ => None,
        }),
        Some(crate::trading::PROF_FARMER)
    );

    // 4. Right-click villager -> opens MerchantMenu, sends C_OPEN_SCREEN + C_MERCHANT_OFFERS
    if let Some(p) = g.player(pslot) {
        p.out.clear();
    }
    g.interact_entity(pslot, veid, 0, [0.0; 3]);
    let pkts = g.player(pslot).map(|p| std::mem::take(&mut p.out)).unwrap_or_default();
    let mut saw_open = false;
    let mut saw_offers = false;
    let mut win_id = 0i32;
    let thresh = crate::out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed);
    let mut dec = rine_protocol::frame::FrameDecoder::default();
    dec.set_compression(thresh);
    for frame in &pkts {
        dec.feed(frame);
        while let Ok(Some(payload)) = dec.next() {
            let mut r = Reader::new(&payload);
            let id = r.varint().unwrap();
            if id == C_OPEN_SCREEN {
                win_id = r.varint().unwrap();
                let menu_ty = r.varint().unwrap();
                let merch_id = rine_data::get().registries.id("minecraft:menu", "minecraft:merchant").unwrap() as i32;
                assert_eq!(menu_ty, merch_id);
                saw_open = true;
            } else if id == C_MERCHANT_OFFERS {
                saw_offers = true;
            }
        }
    }
    assert!(saw_open && saw_offers, "expected C_OPEN_SCREEN + C_MERCHANT_OFFERS");

    // 5. Give player offer 0's payment + select_trade(0) + execute trades until level-up
    let first_offer = g
        .entities
        .get(veid)
        .and_then(|e| match &e.kind {
            entity::Kind::Mob(m) => m.merchant.as_deref().and_then(|ms| ms.offers.as_ref().and_then(|o| o.first().cloned())),
            _ => None,
        })
        .unwrap();
    let cost_item = first_offer.cost_a.item;
    let max_uses = first_offer.max_uses;
    if let Some(p) = g.player(pslot) {
        p.inv.slots[9] = Stack::new(cost_item, 64);
        p.inv.slots[11] = Stack::new(cost_item, 64);
        p.inv.slots[12] = Stack::new(cost_item, 64);
        if let Some(cb) = &first_offer.cost_b {
            p.inv.slots[10] = Stack::new(cb.item, 64);
        }
    }
    super::super::containers::select_trade(&mut g, pslot, 0);

    let click_pkt = |window: i32, sslot: i16, button: i8, mode: i32| -> bytes::BytesMut {
        let mut b = bytes::BytesMut::new();
        b.w_varint(window);
        b.w_varint(999);
        b.w_i16(sslot);
        b.w_i8(button);
        b.w_varint(mode);
        b.w_varint(0);
        b.w_bool(false);
        b
    };
    let b1 = click_pkt(win_id, 2, 0, 0);
    let mut r1 = Reader::new(&b1);
    super::super::containers::click(&mut g, pslot, &mut r1).unwrap();
    assert_eq!(g.player(pslot).unwrap().inv.cursor.item, first_offer.result.item);

    for _ in 0..3 {
        let b2 = click_pkt(win_id, 2, 0, 1);
        let mut r2 = Reader::new(&b2);
        super::super::containers::click(&mut g, pslot, &mut r2).unwrap();
        super::super::containers::select_trade(&mut g, pslot, 0);
    }

    let (uses_after, level_after, has_regen) = match g.entities.get(veid).map(|e| &e.kind) {
        Some(entity::Kind::Mob(m)) => {
            let ms = m.merchant.as_deref().unwrap();
            let regen = m.active_effects.as_deref().is_some_and(|fx| fx.amp_of(crate::potion::EFF_REGENERATION).is_some());
            (ms.offers.as_ref().unwrap()[0].uses, ms.data.level, regen)
        }
        _ => panic!("expected villager"),
    };
    assert!(uses_after >= 2, "shift-click must execute multiple trades, got {uses_after}");
    assert!(level_after >= 2, "trades must level villager up to >=2, got {level_after}");
    assert!(has_regen, "leveling up must grant villager Regeneration");

    super::super::containers::close(&mut g, pslot, win_id);
    assert!(g.entities.get(veid).and_then(|e| match &e.kind {
        entity::Kind::Mob(m) => m.merchant.as_deref().and_then(|ms| ms.trading_player),
        _ => None,
    }).is_none());

    // 6. Hurt reputation & Hero of the Village discount check
    let puuid = g.player(pslot).unwrap().uuid;
    if let Some(si) = g.entities.slot_of(veid) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            if let Some(ms) = m.merchant.as_deref_mut() {
                crate::trading::on_villager_attacked(ms, puuid, false);
                crate::trading::update_special_prices(ms, puuid, Some(0));
                let diff_with_hero = ms.offers.as_ref().unwrap()[0].special_price_diff;
                crate::trading::update_special_prices(ms, puuid, None);
                let diff_no_hero = ms.offers.as_ref().unwrap()[0].special_price_diff;
                assert!(diff_no_hero > 0 && diff_with_hero < diff_no_hero);
            }
        }
    }

    // 7. Restock test at workstation during daytime work hours
    if let Some(si) = g.entities.slot_of(veid) {
        if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
            if let Some(ms) = m.merchant.as_deref_mut() {
                ms.offers.as_mut().unwrap()[0].uses = max_uses;
                ms.restocks_today = 0;
                ms.last_restock_time = 0;
            }
        }
    }
    g.day_time = 24_000 + 4000;
    for _ in 0..42 {
        g.do_tick();
    }
    let uses_restocked = g.entities.get(veid).and_then(|e| match &e.kind {
        entity::Kind::Mob(m) => m.merchant.as_deref().and_then(|ms| ms.offers.as_ref().map(|o| o[0].uses)),
        _ => None,
    });
    assert_eq!(uses_restocked, Some(0), "villager must restock during daytime work hours");

    // 8. Save & Load NBT round-trip preserves VillagerData, Xp, Gossips, Offers
    let saved_nbt = super::super::entity_data::save(g.entities.get(veid).unwrap(), g.ent_meta.get(&veid));
    let vty = ty("villager");
    let mut loaded_ent = entity::Ent::new(9999, uuid::Uuid::new_v4(), vty, super::super::entity_data::other_kind(vty), [0.0; 3], [0.0; 3]);
    let mut loaded_meta = super::super::cmd::EntMeta::default();
    super::super::entity_data::load(&mut loaded_ent, &mut loaded_meta, &saved_nbt);
    match (&g.entities.get(veid).unwrap().kind, &loaded_ent.kind) {
        (entity::Kind::Mob(orig), entity::Kind::Mob(reloaded)) => {
            let om = orig.merchant.as_deref().unwrap();
            let rm = reloaded.merchant.as_deref().unwrap();
            assert_eq!(rm.data, om.data);
            assert_eq!(rm.villager_xp, om.villager_xp);
            assert_eq!(rm.offers.as_ref().unwrap().len(), om.offers.as_ref().unwrap().len());
            assert_eq!(rm.gossips.reputation(puuid), om.gossips.reputation(puuid));
        }
        _ => panic!("expected Mob on loaded villager"),
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn vanilla_gamerules_tnt_explosion_fluid_portal_cmdblock_spawner_freeze() {
    use crate::game::{blockent, cmd, dimension, explosion, interact, place, redstone, structures};
    use crate::game::cmd::rules::{self, Value};
    use rine_protocol::nbt::Tag;
    use rine_protocol::BlockPos;
    use rine_world::{ChunkPos, DimensionId};

    let (mut g, alice, _bob, mut rxs, _in_txs, dir) = make_game("gamerules_enforced");
    let b = &rine_data::get().blocks;
    let stone = b.default_state("minecraft:stone");
    let tnt = b.default_state("minecraft:tnt");
    let redstone_block = b.default_state("minecraft:redstone_block");

    // Ensure chunk (0, 0) is loaded and entity-ticking in Overworld and Nether.
    let cp = ChunkPos::new(0, 0);
    g.world.chunks.insert(cp, crate::game::world::ChunkSlot {
        chunk: Box::new(rine_world::Chunk::new(cp)),
        frame: None, forget_frame: None, viewers: Vec::new(), idle_since: 0, uid: 1,
    });
    g.world.set_forced_ticket(cp, true);
    g.world.flush_tickets();
    g.dim_world_mut(DimensionId::Nether).chunks.insert(cp, crate::game::world::ChunkSlot {
        chunk: Box::new(rine_world::Chunk::new_for(cp, DimensionId::Nether)),
        frame: None, forget_frame: None, viewers: Vec::new(), idle_since: 0, uid: 2,
    });

    // 1. freeze_damage (`Player.isInvulnerableTo`)
    g.rules.set(rules::IDX_FREEZE_DAMAGE, Value::Bool(false));
    let hp_before = g.player(alice).unwrap().health;
    interact::damage(&mut g, alice, 2.0, "freeze");
    assert_eq!(g.player(alice).unwrap().health, hp_before, "freeze_damage=false must block freeze damage");
    g.rules.set(rules::IDX_FREEZE_DAMAGE, Value::Bool(true));
    g.tick += 25;
    interact::damage(&mut g, alice, 2.0, "freeze");
    assert!(g.player(alice).unwrap().health < hp_before, "freeze_damage=true must allow freeze damage");

    // 2. tnt_explodes (`TntBlock.useItemOn`, `TntBlock.neighborChanged`, `PrimedTnt.explode`, `TntBlock.wasExploded`)
    g.rules.set(rules::IDX_TNT_EXPLODES, Value::Bool(false));
    let tnt_pos = BlockPos::new(4, 64, 4);
    g.world.set_block(tnt_pos, tnt);
    // Flint & steel must NOT remove TNT, must return false (PASS), and must send action bar.
    let flint_id = rine_data::get().items.by_name("minecraft:flint_and_steel").unwrap().id;
    while rxs[0].try_recv().is_ok() {}
    let handled = place::interact_block(&mut g, alice, tnt_pos, tnt, crate::stack::Stack::new(flint_id, 1), 36);
    assert!(!handled, "tnt_explodes=false must return PASS on flint_and_steel");
    assert_eq!(g.world.get_block(tnt_pos.x, tnt_pos.y, tnt_pos.z), tnt, "TNT block must stay intact");
    g.player(alice).unwrap().flush();
    assert!(rxs[0].try_recv().is_ok(), "player must receive block.minecraft.tnt.disabled actionbar");
    // Redstone signal must NOT prime or remove TNT when tnt_explodes=false.
    redstone::set_block(&mut g, tnt_pos.offset(1, 0, 0), redstone_block);
    assert_eq!(g.world.get_block(tnt_pos.x, tnt_pos.y, tnt_pos.z), tnt, "redstone must not prime TNT when tnt_explodes=false");
    // PrimedTnt entity reaching fuse=0 must discard without destroying blocks.
    let wall_pos = BlockPos::new(8, 64, 8);
    g.world.set_block(wall_pos, stone);
    entity::spawn_tnt(&mut g, [8.5, 64.0, 9.5], 1);
    g.tick += 1;
    entity::tick(&mut g);
    assert_eq!(g.world.get_block(wall_pos.x, wall_pos.y, wall_pos.z), stone, "PrimedTnt must not explode when tnt_explodes=false");
    // Explosion hitting TNT block must NOT chain-prime PrimedTnt when tnt_explodes=false.
    g.world.set_block(BlockPos::new(10, 64, 10), tnt);
    explosion::explode_batch_kind(&mut g, DimensionId::Overworld, vec![[10.5, 64.5, 11.2]], 3.0, false, explosion::ExplosionKind::Block);
    let primed_count = g.entities.list.iter().filter(|e| !e.removed && matches!(e.kind, entity::Kind::Tnt { .. })).count();
    assert_eq!(primed_count, 0, "explosion must not chain-prime TNT when tnt_explodes=false");
    g.rules.set(rules::IDX_TNT_EXPLODES, Value::Bool(true));

    // 3. block_drops=false suppresses ALL explosion drops; mob_griefing=false stops Mob blast block damage;
    //    tnt_explosion_drop_decay reduces drops compared to decay=false.
    let dirt = b.default_state("minecraft:dirt");
    g.entities.list.clear();
    for x in 2..=6 {
        for z in 2..=6 {
            g.world.set_block(BlockPos::new(x, 70, z), dirt);
        }
    }
    g.rules.set(rules::IDX_MOB_GRIEFING, Value::Bool(false));
    explosion::explode_batch_kind(&mut g, DimensionId::Overworld, vec![[4.5, 70.5, 4.5]], 3.0, false, explosion::ExplosionKind::Mob);
    assert_eq!(g.world.get_block(4, 70, 4), dirt, "mob_griefing=false must prevent Mob explosion block destruction");
    g.rules.set(rules::IDX_MOB_GRIEFING, Value::Bool(true));

    g.rules.set(rules::IDX_BLOCK_DROPS, Value::Bool(false));
    explosion::explode_batch_kind(&mut g, DimensionId::Overworld, vec![[4.5, 70.5, 4.5]], 3.0, false, explosion::ExplosionKind::Tnt);
    assert_eq!(g.world.get_block(4, 70, 4), 0, "TNT explosion destroys blocks when block_drops=false");
    let item_drops = g.entities.list.iter().filter(|e| !e.removed && matches!(e.kind, entity::Kind::Item { .. })).count();
    assert_eq!(item_drops, 0, "block_drops=false must suppress all regular explosion drops");
    g.rules.set(rules::IDX_BLOCK_DROPS, Value::Bool(true));

    // Drop decay comparison: power=8.0 -> survival probability 1/8; decay=true must drop strictly fewer items than decay=false.
    let count_items = |g: &Game| -> i32 {
        g.entities.list.iter().filter_map(|e| match &e.kind {
            entity::Kind::Item { stack, .. } if !e.removed => Some(stack.count),
            _ => None,
        }).sum()
    };
    g.entities.list.clear();
    for x in 1..=9 {
        for z in 1..=9 {
            g.world.set_block(BlockPos::new(x, 74, z), dirt);
        }
    }
    g.rules.set(rules::IDX_TNT_EXPLOSION_DROP_DECAY, Value::Bool(false));
    explosion::explode_batch_kind(&mut g, DimensionId::Overworld, vec![[5.5, 74.5, 5.5]], 8.0, false, explosion::ExplosionKind::Tnt);
    let drops_no_decay = count_items(&g);
    g.entities.list.clear();
    for x in 1..=9 {
        for z in 1..=9 {
            g.world.set_block(BlockPos::new(x, 74, z), dirt);
        }
    }
    g.rules.set(rules::IDX_TNT_EXPLOSION_DROP_DECAY, Value::Bool(true));
    explosion::explode_batch_kind(&mut g, DimensionId::Overworld, vec![[5.5, 74.5, 5.5]], 8.0, false, explosion::ExplosionKind::Tnt);
    let drops_with_decay = count_items(&g);
    assert!(drops_no_decay > 0 && drops_with_decay < drops_no_decay,
        "tnt_explosion_drop_decay=true ({drops_with_decay}) must drop fewer items than false ({drops_no_decay})");

    // 4. allow_entering_nether_using_portals (`ServerLevel.isAllowedToEnterPortal`)
    let portal_st = b.default_state("minecraft:nether_portal");
    let ppos = BlockPos::new(2, 65, 2);
    g.world.set_block(ppos, portal_st);
    g.rules.set(rules::IDX_ALLOW_ENTERING_NETHER_USING_PORTALS, Value::Bool(false));
    g.rules.set(rules::IDX_PLAYERS_NETHER_PORTAL_DEFAULT_DELAY, Value::Int(0));
    if let Some(p) = g.player(alice) {
        p.dim = DimensionId::Overworld;
        p.pos = [2.5, 65.0, 2.5];
        p.portal_cooldown = 0;
        p.portal_ticks = 0;
    }
    dimension::portal::tick(&mut g);
    assert_eq!(g.player(alice).unwrap().dim, DimensionId::Overworld,
        "allow_entering_nether_using_portals=false must block Overworld->Nether portal");
    // Returning Nether -> Overworld must still be allowed!
    g.dim_world_mut(DimensionId::Nether).set_block(ppos, portal_st);
    if let Some(p) = g.player(alice) {
        p.dim = DimensionId::Nether;
        p.pos = [2.5, 65.0, 2.5];
        p.portal_cooldown = 0;
        p.portal_ticks = 0;
    }
    dimension::portal::tick(&mut g);
    assert_eq!(g.player(alice).unwrap().dim, DimensionId::Overworld,
        "allow_entering_nether_using_portals=false must still allow returning Nether->Overworld");

    // 5. command_blocks_work (`BaseCommandBlock.performCommand`)
    let cb_st = b.default_state("minecraft:command_block");
    let cb_pos = BlockPos::new(12, 64, 12);
    g.world.set_block(cb_pos, cb_st);
    let mut cb_data = cmd::cmdblock::Data::default();
    cb_data.command = "say hello".to_string();
    cmd::cmdblock::write(&mut g, [12, 64, 12], &cb_data);
    g.rules.set(rules::IDX_COMMAND_BLOCKS_WORK, Value::Bool(false));
    redstone::set_block(&mut g, cb_pos.offset(1, 0, 0), redstone_block);
    g.tick += 2;
    cmd::cmdblock::tick(&mut g);
    let after_disabled = cmd::cmdblock::read(&g, [12, 64, 12]).unwrap();
    assert_eq!(after_disabled.success_count, 0, "command_blocks_work=false must prevent execution");

    // 6. spawner_blocks_work (`BaseSpawner.serverTick`)
    let spawner_pos = BlockPos::new(6, 65, 6);
    g.world.set_block(spawner_pos, b.default_state("minecraft:spawner"));
    let be_tid = rine_data::get().registries.find("minecraft:block_entity_type").unwrap().id("minecraft:mob_spawner").unwrap();
    let mut sp_nbt = Tag::compound();
    blockent::put(&mut sp_nbt, "Delay", Tag::Short(10));
    blockent::put(&mut sp_nbt, "RequiredPlayerRange", Tag::Short(16));
    if let Some(slot) = g.world.chunks.get_mut(&cp) {
        if let Some(be) = blockent::find_mut(&mut slot.chunk, spawner_pos) {
            be.type_id = be_tid;
            be.nbt = Some(sp_nbt);
        } else {
            slot.chunk.block_entities.push(rine_world::chunk::BlockEntity {
                x: (spawner_pos.x & 15) as u8,
                y: spawner_pos.y as i16,
                z: (spawner_pos.z & 15) as u8,
                type_id: be_tid,
                nbt: Some(sp_nbt),
            });
        }
    }
    if let Some(p) = g.player(alice) {
        p.dim = DimensionId::Overworld;
        p.pos = [6.5, 65.0, 7.5];
    }
    g.rules.set(rules::IDX_SPAWNER_BLOCKS_WORK, Value::Bool(false));
    structures::spawner::tick_spawners(&mut g);
    let delay_disabled = g.world.chunks.get(&cp)
        .and_then(|s| blockent::find(&s.chunk, spawner_pos))
        .and_then(|be| be.nbt.as_ref())
        .and_then(|t| blockent::int_of(t, "Delay"));
    assert_eq!(delay_disabled, Some(10), "spawner_blocks_work=false must freeze mob spawner delay");
    g.rules.set(rules::IDX_SPAWNER_BLOCKS_WORK, Value::Bool(true));
    structures::spawner::tick_spawners(&mut g);
    let delay_enabled = g.world.chunks.get(&cp)
        .and_then(|s| blockent::find(&s.chunk, spawner_pos))
        .and_then(|be| be.nbt.as_ref())
        .and_then(|t| blockent::int_of(t, "Delay"));
    assert_eq!(delay_enabled, Some(9), "spawner_blocks_work=true must decrement mob spawner delay");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn item_behavior_components_consumable_totem_shield_equippable() {
    use crate::components::ids as cids;
    use rine_protocol::nbt::Tag;

    let (mut g, s0, s1, _rxs, _txs, dir) = make_game("item_beh");
    let data = rine_data::get();
    let stick_id = data.items.by_name("stick").unwrap().id;
    let totem_id = data.items.by_name("totem_of_undying").unwrap().id;
    let shield_id = data.items.by_name("shield").unwrap().id;
    let apple_id = data.items.by_name("apple").unwrap().id;
    let gold_nugget_id = data.items.by_name("gold_nugget").unwrap().id;
    let c = cids();

    // 1. Custom `consumable` (0-tick instant consume) + `food` + `use_remainder` + `use_cooldown` on a stick
    let mut instant_snack = Stack::new(stick_id, 2);
    instant_snack.set_component_nbt(
        c.consumable,
        Tag::compound()
            .with("consume_seconds", Tag::Float(0.0))
            .with(
                "on_consume_effects",
                Tag::List(vec![Tag::compound()
                    .with("type", Tag::String("minecraft:apply_effects".into()))
                    .with(
                        "effects",
                        Tag::List(vec![Tag::compound()
                            .with("id", Tag::String("minecraft:speed".into()))
                            .with("duration", Tag::Int(200))
                            .with("amplifier", Tag::Int(1))]),
                    )]),
            ),
    );
    instant_snack.set_component_nbt(
        c.food,
        Tag::compound()
            .with("nutrition", Tag::Int(6))
            .with("saturation", Tag::Float(4.0))
            .with("can_always_eat", Tag::bool(true)),
    );
    instant_snack.set_component_nbt(
        c.use_remainder,
        Tag::compound()
            .with("id", Tag::String("minecraft:gold_nugget".into()))
            .with("count", Tag::Int(1)),
    );
    instant_snack.set_component_nbt(
        c.use_cooldown,
        Tag::compound()
            .with("seconds", Tag::Float(2.0))
            .with("cooldown_group", Tag::String("custom:snack".into())),
    );
    {
        let p = g.players[s0].as_mut().unwrap();
        p.gamemode = 0;
        p.food = 10;
        p.saturation = 0.0;
        p.held = 0;
        p.inv.slots[36] = instant_snack;
    }
    super::super::survival::use_item(&mut g, s0, 0, 1);
    {
        let p = g.players[s0].as_ref().unwrap();
        assert_eq!(p.inv.slots[36].count, 1, "0-tick consumable must consume immediately");
        assert_eq!(p.food, 16, "custom food nutrition must apply");
        assert!(p.inv.slots.iter().any(|st| st.item == gold_nugget_id && st.count == 1), "use_remainder must grant gold_nugget");
        assert!(p.custom_cooldowns.contains_key("custom:snack"), "use_cooldown must set cooldown_group");
    }
    // Immediate second use blocked by cooldown_group
    super::super::survival::use_item(&mut g, s0, 0, 2);
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[36].count, 1, "cooldown_group must block immediate re-use");

    // 2. `!consumable` on an apple prevents eating
    let mut inedible_apple = Stack::new(apple_id, 1);
    inedible_apple.remove_component(c.consumable);
    {
        let p = g.players[s0].as_mut().unwrap();
        p.food = 10;
        p.held = 1;
        p.inv.slots[37] = inedible_apple;
    }
    super::super::survival::use_item(&mut g, s0, 0, 3);
    for _ in 0..35 {
        g.do_tick();
    }
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[37].count, 1, "!consumable apple must not be eaten");

    // 3. Custom `equippable` on a stick equips to head slot
    let mut hat_stick = Stack::new(stick_id, 1);
    hat_stick.set_component_nbt(
        c.equippable,
        Tag::compound()
            .with("slot", Tag::String("head".into()))
            .with("swappable", Tag::bool(true)),
    );
    {
        let p = g.players[s0].as_mut().unwrap();
        p.held = 2;
        p.inv.slots[5] = Stack::EMPTY;
        p.inv.slots[38] = hat_stick;
    }
    super::super::survival::use_item(&mut g, s0, 0, 4);
    assert_eq!(g.players[s0].as_ref().unwrap().inv.slots[5].item, stick_id, "custom equippable stick must swap to head slot");
    assert!(g.players[s0].as_ref().unwrap().inv.slots[38].is_empty());

    // 4. Custom `death_protection` on a stick saves from lethal damage; `!death_protection` on totem does NOT
    let mut custom_totem = Stack::new(stick_id, 1);
    custom_totem.set_component_nbt(
        c.death_protection,
        Tag::compound().with(
            "death_effects",
            Tag::List(vec![Tag::compound()
                .with("type", Tag::String("minecraft:apply_effects".into()))
                .with(
                    "effects",
                    Tag::List(vec![Tag::compound()
                        .with("id", Tag::String("minecraft:resistance".into()))
                        .with("duration", Tag::Int(120))
                        .with("amplifier", Tag::Int(0))]),
                )]),
        ),
    );
    {
        let p = g.players[s0].as_mut().unwrap();
        p.health = 2.0;
        p.hurt_cooldown = 0;
        p.dead = false;
        p.held = 3;
        p.inv.slots[39] = custom_totem;
        p.inv.slots[45] = Stack::EMPTY;
    }
    let eid0 = g.players[s0].as_ref().unwrap().eid;
    super::super::interact::damage(&mut g, s0, 10.0, "generic");
    {
        let p = g.players[s0].as_ref().unwrap();
        assert!(!p.dead, "custom death_protection stick must save player");
        assert!((p.health - 1.0).abs() < 1e-4);
        assert!(p.inv.slots[39].is_empty(), "custom death_protection item must be consumed");
    }
    assert!(g.cs.effect.active_effects(eid0).iter().any(|e| e.id == "minecraft:resistance"), "custom death_effects must apply");

    let mut broken_totem = Stack::new(totem_id, 1);
    broken_totem.remove_component(c.death_protection);
    {
        let p = g.players[s0].as_mut().unwrap();
        p.health = 2.0;
        p.hurt_cooldown = 0;
        p.dead = false;
        p.held = 3;
        p.inv.slots[39] = broken_totem;
    }
    super::super::interact::damage(&mut g, s0, 10.0, "generic");
    assert!(g.players[s0].as_ref().unwrap().dead, "!death_protection totem must not save player");

    // 5. Custom `blocks_attacks` (0-tick delay, 50% partial reduction) + custom `weapon.disable_blocking_for_seconds`
    let mut half_shield = Stack::new(stick_id, 1);
    half_shield.set_component_nbt(
        c.blocks_attacks,
        Tag::compound()
            .with("block_delay_seconds", Tag::Float(0.0))
            .with("disable_cooldown_scale", Tag::Float(0.5))
            .with(
                "damage_reductions",
                Tag::List(vec![Tag::compound()
                    .with("horizontal_blocking_angle", Tag::Float(90.0))
                    .with("base", Tag::Float(0.0))
                    .with("factor", Tag::Float(0.5))]),
            ),
    );
    let mut disabler_stick = Stack::new(stick_id, 1);
    disabler_stick.set_component_nbt(
        c.weapon,
        Tag::compound().with("disable_blocking_for_seconds", Tag::Float(4.0)),
    );
    {
        let p0 = g.players[s0].as_mut().unwrap();
        p0.dead = false;
        p0.health = 20.0;
        p0.hurt_cooldown = 0;
        p0.pos = [0.0, 65.0, 0.0];
        p0.yaw = 0.0; // facing +Z
        p0.held = 4;
        p0.inv.slots[40] = half_shield;
        p0.inv.slots[5] = Stack::EMPTY;
        let p1 = g.players[s1].as_mut().unwrap();
        p1.pos = [0.0, 65.0, 2.0]; // in front of p0
        p1.held = 0;
        p1.inv.slots[36] = disabler_stick;
    }
    let att_eid = g.players[s1].as_ref().unwrap().eid;
    g.cs.world.difficulty = Some(2);
    super::super::survival::use_item(&mut g, s0, 0, 5);
    // 0-tick delay: immediately blocking on same tick; 50% of 10.0 = 5.0 blocked, 5.0 dealt
    super::super::interact::damage_from_mob(&mut g, s0, 10.0, att_eid, [0.0, 65.0, 2.0]);
    {
        let p0 = g.players[s0].as_ref().unwrap();
        assert!((p0.health - 15.0).abs() < 1e-4, "partial blocks_attacks (factor 0.5) must leave 5.0 damage, hp={}", p0.health);
        // Weapon disable 4.0s * scale 0.5 = 2.0s = 40 ticks cooldown on stick
        let ready = p0.cooldowns.get(&stick_id).copied().unwrap_or(0);
        assert_eq!(ready, g.tick + 40, "disable_blocking_for_seconds * disable_cooldown_scale must apply 40t cooldown");
    }

    // 6. `!blocks_attacks` on a shield does not block
    let mut inert_shield = Stack::new(shield_id, 1);
    inert_shield.remove_component(c.blocks_attacks);
    {
        let p0 = g.players[s0].as_mut().unwrap();
        p0.health = 20.0;
        p0.hurt_cooldown = 0;
        p0.held = 5;
        p0.inv.slots[41] = inert_shield;
    }
    super::super::survival::use_item(&mut g, s0, 0, 6);
    for _ in 0..6 {
        g.do_tick();
    }
    super::super::interact::damage_from_mob(&mut g, s0, 6.0, att_eid, [0.0, 65.0, 2.0]);
    assert!((g.players[s0].as_ref().unwrap().health - 14.0).abs() < 1e-4, "!blocks_attacks shield must not block damage");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nether_shulker_box_break_preserves_contents_and_spawn_egg_uses_dim() {
    use rine_world::{Chunk, ChunkPos, DimensionId};

    let (mut g, s0, _s1, _rxs, _txs, dir) = make_game("nether_shulker_egg");
    let (b, items) = (&rine_data::get().blocks, &rine_data::get().items);
    let cp = ChunkPos::new(0, 0);
    g.dim_world_mut(DimensionId::Nether).chunks.insert(cp, crate::game::world::ChunkSlot {
        chunk: Box::new(Chunk::new_for(cp, DimensionId::Nether)),
        frame: None, forget_frame: None, viewers: Vec::new(), idle_since: 0, uid: 100,
    });
    let spos = BlockPos::new(4, 64, 4);
    let shulker_st = b.default_state("minecraft:shulker_box");
    let shulker_item = b.state(shulker_st).item;
    let diamond_id = items.by_name("diamond").unwrap().id;
    g.dim_world_mut(DimensionId::Nether).set_block(spos, shulker_st);
    super::super::containers::set_block_items_in(&mut g, DimensionId::Nether, spos, vec![Stack::new(diamond_id, 3)]);
    { let p = g.player(s0).unwrap(); p.dim = DimensionId::Nether; p.gamemode = 0; p.pos = [4.5, 64.0, 5.5]; }

    let ent_before = g.entities.list.len();
    super::break_block(&mut g, s0, spos, true);
    assert!(b.is_air(g.dim_world(DimensionId::Nether).get_block(spos.x, spos.y, spos.z)));
    let dropped = g.entities.list[ent_before..].iter().find_map(|e| match &e.kind {
        entity::Kind::Item { stack, .. } if e.dim == DimensionId::Nether && stack.item == shulker_item => Some(stack),
        _ => None,
    }).expect("shulker box item entity must drop in Nether");
    assert!(dropped.has_components(), "dropped shulker box must preserve contents");
    let contents = dropped.container_items(27).expect("dropped shulker must have container items");
    assert_eq!((contents[0].item, contents[0].count), (diamond_id, 3));

    let pig_ty = rine_data::get().entities.id("pig").unwrap() as u16;
    let pig_egg = Stack::new(items.by_name("pig_spawn_egg").unwrap().id, 1);
    let mob_eid = g.spawn_from_egg_in(DimensionId::Nether, pig_ty, [4.5, 64.0, 4.5], &pig_egg, false, false)
        .expect("spawn_from_egg_in must spawn mob in Nether");
    assert_eq!(g.entities.get(mob_eid).unwrap().dim, DimensionId::Nether);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn end_chorus_fruit_teleports_against_end_world_and_virtual_gui_lifecycle() {
    use rine_protocol::ids::play::{C_CONTAINER_CLOSE, C_CONTAINER_SET_CONTENT, C_CONTAINER_SET_SLOT, C_OPEN_SCREEN};
    use rine_protocol::Reader;
    use rine_world::{Chunk, ChunkPos, DimensionId};

    let (mut g, s0, _s1, _rxs, _txs, dir) = make_game("end_chorus_virtual");
    let (b, items) = (&rine_data::get().blocks, &rine_data::get().items);
    let end_stone = b.default_state("minecraft:end_stone");
    for cx in 12..=13 {
        for cz in 12..=13 {
            let cp = ChunkPos::new(cx, cz);
            let mut ch = Chunk::new_for(cp, DimensionId::End);
            for lx in 0..16 { for lz in 0..16 { ch.set_raw(lx, 0, lz, end_stone); } }
            g.dim_world_mut(DimensionId::End).chunks.insert(cp, crate::game::world::ChunkSlot {
                chunk: Box::new(ch), frame: None, forget_frame: None, viewers: Vec::new(), idle_since: 0,
                uid: 200 + (cx as u64) * 2 + (cz as u64),
            });
        }
    }
    let chorus_id = items.by_name("chorus_fruit").unwrap().id;
    { let p = g.player(s0).unwrap(); p.dim = DimensionId::End; p.pos = [208.5, 1.0, 208.5]; p.on_ground = true; p.held = 0; p.inv.slots[36] = Stack::new(chorus_id, 1); }
    super::super::item_behavior::finish_consume_stack(
        &mut g, s0, 36, chorus_id,
        Some(crate::components::item_behavior::FoodSpec { nutrition: 4, saturation: 2.4, can_always_eat: true }),
    );
    {
        let p = g.player(s0).unwrap();
        assert_eq!(p.dim, DimensionId::End);
        assert!(p.inv.slots[36].is_empty());
        assert!((p.pos[0] - 208.5).abs() > 1e-4 || (p.pos[2] - 208.5).abs() > 1e-4, "chorus_fruit must teleport in End");
        assert!((p.pos[1] - 1.0).abs() < 1e-4, "player must land on End platform at y=1");
        p.out.clear();
    }

    let diamond_id = items.by_name("diamond").unwrap().id;
    assert!(super::super::containers::open_virtual_store(&mut g, s0, 3, rine_protocol::text::Text::plain("VStore"), vec![Stack::EMPTY; 27]));
    assert!(super::super::containers::set_virtual_slot(&mut g, s0, 4, Stack::new(diamond_id, 5)));
    super::super::containers::close_virtual_store(&mut g, s0);
    assert!(!super::super::containers::set_virtual_slot(&mut g, s0, 4, Stack::new(diamond_id, 1)), "closed virtual store must reject updates");

    let pkts = g.player(s0).map(|p| std::mem::take(&mut p.out)).unwrap_or_default();
    let mut dec = rine_protocol::frame::FrameDecoder::default();
    dec.set_compression(crate::out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed));
    let (mut open_win, mut content_ok, mut slot4_ok, mut closed_win) = (None, false, false, None);
    let menu_9x3 = rine_data::get().registries.id("minecraft:menu", "minecraft:generic_9x3").unwrap() as i32;
    for frame in &pkts {
        dec.feed(frame);
        while let Ok(Some(payload)) = dec.next() {
            let mut r = Reader::new(&payload);
            match r.varint().unwrap() {
                id if id == C_OPEN_SCREEN => {
                    let w = r.varint().unwrap();
                    assert_eq!(r.varint().unwrap(), menu_9x3);
                    open_win = Some(w);
                }
                id if id == C_CONTAINER_SET_CONTENT => {
                    let (w, _sid, len) = (r.varint().unwrap(), r.varint().unwrap(), r.varint().unwrap());
                    if open_win == Some(w) && len == 63 { content_ok = true; }
                }
                id if id == C_CONTAINER_SET_SLOT => {
                    let (w, _sid, slot, cnt) = (r.varint().unwrap(), r.varint().unwrap(), r.i16().unwrap(), r.varint().unwrap());
                    let it = if cnt > 0 { r.varint().unwrap() } else { 0 };
                    if open_win == Some(w) && slot == 4 && cnt == 5 && it == diamond_id as i32 { slot4_ok = true; }
                }
                id if id == C_CONTAINER_CLOSE => closed_win = Some(r.varint().unwrap()),
                _ => {}
            }
        }
    }
    assert!(open_win.is_some() && content_ok && slot4_ok && closed_win == open_win, "virtual GUI lifecycle packets failed");
    let _ = std::fs::remove_dir_all(&dir);
}
