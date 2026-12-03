use super::*;

#[test]
fn attr_idx_constants_match_specs() {
    assert_eq!(SPECS[ATTR_MAX_HEALTH].name, "max_health");
    assert_eq!(SPECS[ATTR_KNOCKBACK_RES].name, "knockback_resistance");
    assert_eq!(SPECS[ATTR_MOVEMENT_SPEED].name, "movement_speed");
    assert_eq!(SPECS[ATTR_ARMOR].name, "armor");
    assert_eq!(SPECS[ATTR_ARMOR_TOUGHNESS].name, "armor_toughness");
    assert_eq!(SPECS[ATTR_MAX_ABSORPTION].name, "max_absorption");
    assert_eq!(SPECS[ATTR_SAFE_FALL_DISTANCE].name, "safe_fall_distance");
    assert_eq!(SPECS[ATTR_FALL_DAMAGE_MULT].name, "fall_damage_multiplier");
    assert_eq!(SPECS[ATTR_OXYGEN_BONUS].name, "oxygen_bonus");
    assert_eq!(SPECS[ATTR_BURNING_TIME].name, "burning_time");
    assert_eq!(SPECS[ATTR_EXPLOSION_KNOCKBACK_RES].name, "explosion_knockback_resistance");
    assert_eq!(SPECS[ATTR_WATER_MOVEMENT_EFFICIENCY].name, "water_movement_efficiency");
    assert_eq!(SPECS[ATTR_MOVEMENT_EFFICIENCY].name, "movement_efficiency");
    assert_eq!(SPECS[ATTR_ATTACK_KNOCKBACK].name, "attack_knockback");
    assert_eq!(SPECS[ATTR_WAYPOINT_TRANSMIT_RANGE].name, "waypoint_transmit_range");
    assert_eq!(SPECS[ATTR_ATTACK_DAMAGE].name, "attack_damage");
    assert_eq!(SPECS[ATTR_ATTACK_SPEED].name, "attack_speed");
    assert_eq!(SPECS[ATTR_LUCK].name, "luck");
    assert_eq!(SPECS[ATTR_SUBMERGED_MINING_SPEED].name, "submerged_mining_speed");
    assert_eq!(SPECS[ATTR_SNEAKING_SPEED].name, "sneaking_speed");
    assert_eq!(SPECS[ATTR_MINING_EFFICIENCY].name, "mining_efficiency");
    assert_eq!(SPECS[ATTR_SWEEPING_DAMAGE_RATIO].name, "sweeping_damage_ratio");
    assert_eq!(SPECS[ATTR_WAYPOINT_RECEIVE_RANGE].name, "waypoint_receive_range");
    assert_eq!(SPECS[ATTR_FLYING_SPEED].name, "flying_speed");
    assert_eq!(SPECS[ATTR_FOLLOW_RANGE].name, "follow_range");
    assert_eq!(SPECS[ATTR_SPAWN_REINFORCEMENTS].name, "spawn_reinforcements");
    assert_eq!(SPECS[ATTR_TEMPT_RANGE].name, "tempt_range");
}

#[test]
fn effect_attr_calc_matches_vanilla() {
    let mut inst = AttrInst { base: SPECS[ATTR_ATTACK_DAMAGE].default, mods: Vec::new() };
    // Diamond sword (+6) + Strength II (+6)
    assert!(set_or_clear_mod(&mut inst, "minecraft:base_attack_damage", Some(6.0), 0));
    assert!(set_or_clear_mod(&mut inst, "minecraft:effect.strength", Some(6.0), 0));
    assert!((calc(ATTR_ATTACK_DAMAGE, &inst) - 13.0).abs() < 1e-6);

    // Speed II (+40% multiplied_total) on base 0.1
    let mut spd = AttrInst { base: SPECS[ATTR_MOVEMENT_SPEED].default, mods: Vec::new() };
    let (_, mid, per, op) = EffectKind::Speed.attr_mod().unwrap();
    set_or_clear_mod(&mut spd, mid, Some(per * 2.0), op);
    assert!((calc(ATTR_MOVEMENT_SPEED, &spd) - (0.1f32 as f64) * 1.4).abs() < 1e-6);
}

fn make_effect_game() -> (Game, usize, i32) {
    rine_data::init();
    let cfg = crate::config::Config::default();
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
    let (_in_tx, in_rx) = crossbeam_channel::unbounded();
    let (out_tx, _out_rx) = tokio::sync::mpsc::unbounded_channel();
    let np = crate::net::NewPlayer {
        name: "EffectTester".into(),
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
    let p = crate::game::player::Player::new(np, 0, eid, [0.5, 64.0, 0.5], 0, 8);
    g.by_eid.insert(eid, 0);
    g.players.push(Some(p));
    (g, 0, eid)
}

#[test]
fn hidden_effect_restores_weaker_longer_on_expiry() {
    let (mut g, _slot, eid) = make_effect_game();
    // Speed I for 1200 ticks (60s), then Speed II for 10 ticks (0.5s)
    assert!(add_effect(&mut g, eid, Effect::new("minecraft:speed", 1200, 0, false, true, true)));
    assert!(add_effect(&mut g, eid, Effect::new("minecraft:speed", 10, 1, false, true, true)));
    let active = &g.cs.effect.active_effects(eid)[0];
    assert_eq!(active.amp, 1);
    assert_eq!(active.dur, 10);
    assert!(active.hidden.is_some());

    // Tick 10 times: Speed II expires and downgrades to Speed I with 1190 ticks left!
    for _ in 0..10 {
        g.tick += 1;
        tick(&mut g);
    }
    let active = &g.cs.effect.active_effects(eid)[0];
    assert_eq!(active.amp, 0, "must restore weaker Speed I");
    assert_eq!(active.dur, 1190, "hidden effect must tick down in parallel");
    assert!((g.cs.effect.attr_value(eid, ATTR_MOVEMENT_SPEED) - (0.1f32 as f64) * 1.2).abs() < 1e-6);
}

#[test]
fn attribute_clamp_sprinting_omen_and_undead_mob_effects() {
    let (mut g, slot, eid) = make_effect_game();
    // Lower max_health to 10 -> clamps player health from 20 to 10 and sends C_SET_HEALTH
    attrs_mut(&mut g, eid)[ATTR_MAX_HEALTH].base = 10.0;
    on_attribute_updated(&mut g, eid, ATTR_MAX_HEALTH);
    assert_eq!(g.player(slot).unwrap().health, 10.0);

    // set_sprinting_mod toggles +30% movement_speed
    set_sprinting_mod(&mut g, slot, true);
    assert!((g.cs.effect.attr_value(eid, ATTR_MOVEMENT_SPEED) - (0.1f32 as f64) * 1.3).abs() < 1e-6);
    set_sprinting_mod(&mut g, slot, false);
    assert!((g.cs.effect.attr_value(eid, ATTR_MOVEMENT_SPEED) - (0.1f32 as f64)).abs() < 1e-6);

    // Omen effects define `withSoundOnAdded`
    assert_eq!(EffectKind::BadOmen.added_sound(), Some("minecraft:entity.player.apply_effect.bad_omen"));
    assert_eq!(EffectKind::RaidOmen.added_sound(), Some("minecraft:entity.player.apply_effect.raid_omen"));
    assert_eq!(EffectKind::TrialOmen.added_sound(), Some("minecraft:entity.player.apply_effect.trial_omen"));
    g.player(slot).unwrap().out.clear();
    assert!(add_effect(&mut g, eid, Effect::new("minecraft:bad_omen", 200, 0, false, true, true)));
    assert!(g.player(slot).unwrap().out.len() >= 2, "bad_omen should emit effect packet + sound");

    // Undead mob (`zombie`) is living and inverts InstantHealth (damages by 6) / InstantDamage (heals by 4)
    let zombie_ty = rine_data::get().entities.id("zombie").unwrap() as u16;
    let zeid = crate::game::entity::spawn_mob(&mut g, zombie_ty, [2.0, 64.0, 0.5]);
    assert!(living(&g, zeid));
    let hp0 = match &g.entities.get(zeid).unwrap().kind {
        crate::game::entity::Kind::Mob(m) => m.health,
        _ => unreachable!(),
    };
    assert!(add_effect(&mut g, zeid, Effect::new("minecraft:instant_health", 1, 0, false, true, true)));
    g.tick += 1;
    tick(&mut g);
    let hp1 = match &g.entities.get(zeid).unwrap().kind {
        crate::game::entity::Kind::Mob(m) => m.health,
        _ => unreachable!(),
    };
    assert!(hp1 < hp0, "instant_health must DAMAGE undead zombie (was {hp0}, now {hp1})");

    assert!(add_effect(&mut g, zeid, Effect::new("minecraft:instant_damage", 1, 0, false, true, true)));
    g.tick += 1;
    tick(&mut g);
    let hp2 = match &g.entities.get(zeid).unwrap().kind {
        crate::game::entity::Kind::Mob(m) => m.health,
        _ => unreachable!(),
    };
    assert!(hp2 > hp1, "instant_damage must HEAL undead zombie (was {hp1}, now {hp2})");
}
