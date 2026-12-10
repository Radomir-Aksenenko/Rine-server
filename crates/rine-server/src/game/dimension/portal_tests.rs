//! Integration tests for Nether Portal POI lookup across unloaded chunks,
//! relative portal position & 90° axis-swap rotation, 300-tick `PORTAL` chunk tickets,
//! and `TheEndGatewayBlockEntity` (`exit_portal`, `ExactTeleport`, `Age`, purple beam).

use super::{gateway, portal};
use crate::config::Config;
use crate::game::Game;
use crate::net::{ClientInfo, NewPlayer, Out, Shared};
use rine_protocol::{BlockPos, Reader};
use rine_world::{ChunkPos, DimensionId, FullChunkStatus};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedReceiver;

fn test_game(tag: &str) -> (Game, usize, UnboundedReceiver<Out>, PathBuf) {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-portal-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let config = Config {
        world_dir: dir.to_string_lossy().into_owned(),
        plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
        seed: 42,
        view_distance: 2,
        vanilla_vegetation: false,
        generate_structures: false,
        ..Config::default()
    };
    let (new_tx, new_rx) = crossbeam_channel::unbounded();
    let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
    let shared = Arc::new(Shared {
        config,
        online: AtomicUsize::new(0),
        new_players: new_tx,
        wake: wake_tx,
        config_frames: Vec::new(),
    });
    let mut g = Game::new(shared.clone(), new_rx, wake_rx, Arc::new(AtomicBool::new(true)));
    let (out_tx, out_rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
    let (_in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
    let _ = shared.new_players.send(NewPlayer {
        uuid: uuid::Uuid::new_v4(),
        name: "PortalTester".to_string(),
        properties: Vec::new(),
        info: ClientInfo { view_distance: 2, ..Default::default() },
        addr: "127.0.0.1:40011".parse().unwrap(),
        inbound: in_rx,
        outbound: out_tx,
        alive: Arc::new(AtomicBool::new(true)),
        backlog: Arc::new(AtomicUsize::new(0)),
        saved: None,
    });
    g.do_tick();
    let slot = g.players.iter().flatten().next().expect("player joined").slot;
    (g, slot, out_rx, dir)
}

fn drain_raw_packets(rx: &mut UnboundedReceiver<Out>) -> Vec<(i32, Vec<u8>)> {
    let mut out = Vec::new();
    while let Ok(msg) = rx.try_recv() {
        let frames = match msg {
            Out::Batch(v) => v,
            Out::Close => continue,
        };
        for f in frames {
            let mut dec = rine_protocol::frame::FrameDecoder::default();
            dec.set_compression(crate::out::THRESHOLD.load(Ordering::Relaxed));
            dec.feed(&f);
            while let Ok(Some(payload)) = dec.next() {
                let mut pr = Reader::new(&payload);
                let Ok(id) = pr.varint() else { continue };
                out.push((id, payload[payload.len() - pr.remaining()..].to_vec()));
            }
        }
    }
    out
}

#[test]
fn nether_portal_poi_finds_unloaded_chunk_and_preserves_relative_pos_rotation_and_ticket() {
    use crate::game::entity::{Ent, Kind};

    let (mut g, slot, _rx, dir) = test_game("poi_rel_ticket");
    let b = &rine_data::get().blocks;
    let obs = b.default_state("minecraft:obsidian");

    // 1. Build an X-axis portal in Overworld at (1600, 70, 0) (chunk 100, 0).
    let ow_cp = ChunkPos::of_block(1600, 0);
    g.dim_world_mut(DimensionId::Overworld).ensure_chunk(ow_cp, 0);
    {
        let w = g.dim_world_mut(DimensionId::Overworld);
        for x in 1600..=1603 {
            for y in 70..=74 {
                w.set_block(BlockPos::new(x, y, 0), 0);
            }
        }
        for x in 1600..=1603 {
            w.set_block(BlockPos::new(x, 70, 0), obs);
            w.set_block(BlockPos::new(x, 74, 0), obs);
        }
        for y in 71..=73 {
            w.set_block(BlockPos::new(1600, y, 0), obs);
            w.set_block(BlockPos::new(1603, y, 0), obs);
        }
        assert!(portal::try_light_nether_portal(w, BlockPos::new(1601, 71, 0)));
        w.save_all_blocking();
        w.chunks.remove(&ow_cp);
        assert!(!w.chunks.contains_key(&ow_cp), "Overworld portal chunk must be unloaded");
    }

    // 2. Build a Z-axis portal in the Nether at (201, 70, 0) (offset by 10 blocks in Overworld -> 1608, 0).
    let ne_cp = ChunkPos::of_block(201, 0);
    g.dim_world_mut(DimensionId::Nether).ensure_chunk(ne_cp, 0);
    {
        let nw = g.dim_world_mut(DimensionId::Nether);
        for z in 0..=3 {
            for y in 70..=74 {
                nw.set_block(BlockPos::new(201, y, z), 0);
            }
        }
        for z in 0..=3 {
            nw.set_block(BlockPos::new(201, 70, z), obs);
            nw.set_block(BlockPos::new(201, 74, z), obs);
        }
        for y in 71..=73 {
            nw.set_block(BlockPos::new(201, y, 0), obs);
            nw.set_block(BlockPos::new(201, y, 3), obs);
        }
        assert!(portal::try_light_nether_portal(nw, BlockPos::new(201, 71, 1)));
    }

    // 3. Player exits Z-axis Nether portal -> finds UNLOADED X-axis Overworld portal via PoiManager,
    //    rotates yaw +90° and velocity [-vz, vy, vx], and places a 300t PORTAL ticket in Overworld.
    {
        let p = g.players[slot].as_mut().unwrap();
        p.dim = DimensionId::Nether;
        p.gamemode = 1;
        p.pos = [201.5, 71.0, 1.5];
        p.yaw = 0.0;
        p.vel = [0.0, 0.1, 0.5];
        p.portal_cooldown = 0;
    }
    portal::tick(&mut g);
    let p = g.players[slot].as_ref().unwrap();
    assert_eq!(p.dim, DimensionId::Overworld);
    assert!((p.pos[0] - 1601.5).abs() <= 2.0 && (p.pos[2] - 0.5).abs() <= 2.0, "must exit at unloaded POI portal, got {:?}", p.pos);
    assert!((p.yaw - 90.0).abs() < 1e-3, "X<->Z axis swap must rotate yaw by +90°, got {}", p.yaw);
    assert!((p.vel[0] - (-0.5)).abs() < 1e-6 && (p.vel[2] - 0.0).abs() < 1e-6, "X<->Z velocity rotation mismatch: {:?}", p.vel);

    // 4. Non-player item entity transiting Nether portal adds 300-tick PORTAL ticket preventing chunk unload.
    let item_ty = rine_data::get().entities.id("item").unwrap() as u16;
    let eid = g.alloc_eid();
    let mut item = Ent::new(
        eid,
        uuid::Uuid::new_v4(),
        item_ty,
        Kind::Item { stack: crate::stack::Stack::new(1, 1), pickup_delay: 0, health: 5 },
        [201.5, 71.5, 1.5],
        [0.0, 0.0, 0.4],
    );
    item.dim = DimensionId::Nether;
    g.entities.spawn(item);
    portal::tick(&mut g);
    assert_eq!(g.dim_world_mut(DimensionId::Overworld).full_chunk_status(ow_cp), FullChunkStatus::EntityTicking);
    let unloaded = g.dim_world_mut(DimensionId::Overworld).unload_idle(5000, |_| false);
    assert!(!unloaded.contains(&ow_cp), "PORTAL ticket must prevent chunk unload");
    assert_eq!(portal::rotate_velocity_90([0.0, 0.25, 1.0]), [-1.0, 0.25, 0.0]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn end_gateway_block_entity_exact_teleport_persistence_and_beam_event() {
    let (mut g, slot, mut rx, dir) = test_game("end_gateway_be");
    let gw_state = rine_data::get().blocks.default_state("minecraft:end_gateway");
    let gw_pos = BlockPos::new(10, 75, 10);
    let custom_exit = BlockPos::new(123, 82, -45);

    g.dim_world_mut(DimensionId::End).ensure_chunk(ChunkPos::of_block(gw_pos.x, gw_pos.z), 0);
    g.dim_world_mut(DimensionId::End).set_block(gw_pos, gw_state);
    gateway::write_be(
        g.dim_world_mut(DimensionId::End),
        gw_pos,
        gateway::EndGatewayData { age: 50, exit_portal: Some(custom_exit), exact_teleport: true },
    );

    // Save to Anvil .mca, reload chunk, verify `exit_portal`, `ExactTeleport`, `Age` survived.
    {
        let ew = g.dim_world_mut(DimensionId::End);
        ew.save_all_blocking();
        let cp = ChunkPos::of_block(gw_pos.x, gw_pos.z);
        ew.chunks.remove(&cp);
        ew.ensure_chunk(cp, 1);
        let reloaded = gateway::read_be(ew, gw_pos).expect("end_gateway BE persisted in Anvil");
        assert_eq!(reloaded.exit_portal, Some(custom_exit));
        assert!(reloaded.exact_teleport);
        assert_eq!(reloaded.age, 50);
    }

    {
        let p = g.players[slot].as_mut().unwrap();
        p.dim = DimensionId::End;
        p.pos = [10.5, 75.0, 10.5];
        p.portal_cooldown = 0;
    }
    let gw_cp = ChunkPos::of_block(gw_pos.x, gw_pos.z);
    g.dim_world_mut(DimensionId::End).add_viewer(gw_cp, slot);
    let _ = drain_raw_packets(&mut rx);

    portal::tick(&mut g);
    g.flush_players(true);
    let p = g.players[slot].as_ref().unwrap();
    assert_eq!(p.pos, [123.5, 82.0, -44.5], "ExactTeleport must land on exact exit_portal");
    assert!(g.dim_world(DimensionId::End).is_end_gateway_cooling_down(gw_pos), "gateway must enter 40t cooldown");

    let pkts = drain_raw_packets(&mut rx);
    assert!(
        pkts.iter().any(|(id, _)| *id == rine_protocol::ids::play::C_BLOCK_EVENT),
        "gateway teleport must broadcast C_BLOCK_EVENT purple beam (action=1)"
    );

    // Vanilla `EndGatewayBlock.java:93`: entering a gateway while cooling down must NOT teleport.
    {
        let p = g.players[slot].as_mut().unwrap();
        p.pos = [10.5, 75.0, 10.5];
        p.portal_cooldown = 0;
    }
    portal::tick(&mut g);
    assert_eq!(g.players[slot].as_ref().unwrap().pos, [10.5, 75.0, 10.5], "cooling-down gateway must not teleport");

    // Vanilla `TheEndGatewayBlockEntity.java:73-79`: `cooldown == 1` at `age == 2399` decrements
    // to 0 WITHOUT firing the 2400-tick beam on the same tick; `cooldown == 0` at `age == 2399` DOES fire.
    let ew = g.dim_world_mut(DimensionId::End);
    gateway::write_be(ew, gw_pos, gateway::EndGatewayData { age: 2399, exit_portal: Some(custom_exit), exact_teleport: true });
    ew.set_end_gateway_cooldown(gw_pos, 1);
    let mut beams = 0usize;
    gateway::tick_world(ew, |_, _| beams += 1);
    assert_eq!(beams, 0, "cooldown==1 on age 2399->2400 must not trigger periodic beam");
    assert!(!ew.is_end_gateway_cooling_down(gw_pos));

    gateway::write_be(ew, gw_pos, gateway::EndGatewayData { age: 2399, exit_portal: Some(custom_exit), exact_teleport: true });
    gateway::tick_world(ew, |_, _| beams += 1);
    assert_eq!(beams, 1, "ready gateway on age 2399->2400 must trigger periodic beam");
    assert!(ew.is_end_gateway_cooling_down(gw_pos));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn block_and_fluid_ticks_round_trip_across_save_and_reload() {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-ticks-rt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dir_s = dir.to_string_lossy().into_owned();
    let cp = ChunkPos::new(2, 3);
    let rep_pos = BlockPos::new(cp.x * 16 + 4, 80, cp.z * 16 + 5);
    let water_pos = BlockPos::new(cp.x * 16 + 6, 80, cp.z * 16 + 7);
    let rep_blk = rine_data::get().blocks.block("minecraft:repeater").expect("repeater").id as u16;
    {
        let mut w = crate::game::world::World::new(1, &dir_s, false);
        w.rs_time = 100;
        w.ensure_chunk(cp, 0);
        w.redstone.schedule_at(rep_pos, rep_blk, 108, crate::game::redstone::engine::prio::HIGH);
        w.fluids.schedule_at(water_pos, crate::game::fluids::Kind::Water, 105);
        w.save_all_blocking();
    }
    let mut w2 = crate::game::world::World::new(1, &dir_s, false);
    w2.rs_time = 200;
    w2.ensure_chunk(cp, 0);
    let bt = w2.redstone.snapshot_chunk_ticks(cp.x, cp.z, 200);
    let ft = w2.fluids.snapshot_chunk_ticks(cp.x, cp.z, 200);
    assert!(bt.iter().any(|t| t.x == rep_pos.x && t.y == rep_pos.y && t.z == rep_pos.z && t.delay == 8 && t.priority == -1), "{bt:?}");
    assert!(ft.iter().any(|t| t.x == water_pos.x && t.y == water_pos.y && t.z == water_pos.z && t.delay == 5), "{ft:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn incremental_light_updates_immediately_in_same_tick_on_torch_place_and_break() {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-inc-light-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut w = crate::game::world::World::new_overworld(1, &dir.to_string_lossy(), false, "minecraft:flat", "");
    let cp = ChunkPos::new(0, 0);
    w.ensure_chunk(cp, 0);
    // Mark chunk light_complete (as after initial 3x3 light pass) and add a viewer.
    w.chunks.get_mut(&cp).unwrap().chunk.light_complete = true;
    w.relight.clear();
    w.add_viewer(cp, 0);

    let torch = rine_data::get().blocks.default_state("torch");
    let air = rine_data::get().blocks.default_state("air");
    let pos = BlockPos::new(8, -50, 8);
    assert_eq!(w.block_light_at(pos.x, pos.y, pos.z), 0);

    // Place torch -> light must be visible IMMEDIATELY in the same tick without running background workers!
    w.set_block(pos, torch);
    assert_eq!(w.block_light_at(pos.x, pos.y, pos.z), 14, "torch must emit block light 14 synchronously");
    assert_eq!(w.block_light_at(pos.x + 2, pos.y, pos.z), 12, "block light must propagate synchronously");
    let frames = w.pump_light();
    assert!(!frames.is_empty(), "incremental light must emit C_LIGHT_UPDATE to viewers");

    // Break torch -> light must drop back to 0 IMMEDIATELY in the same tick!
    w.set_block(pos, air);
    assert_eq!(w.block_light_at(pos.x, pos.y, pos.z), 0, "broken torch must clear block light synchronously");
    assert_eq!(w.block_light_at(pos.x + 2, pos.y, pos.z), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn proto_chunk_upgrades_to_full_on_load() {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-proto-up-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dir_s = dir.to_string_lossy().into_owned();
    let cp = ChunkPos::new(1, 1);
    let stone = rine_data::get().blocks.default_state("stone");
    {
        let mut c = rine_world::Chunk::new(cp);
        c.status = rine_world::ChunkStatus::Features;
        c.set(3, 64, 3, stone);
        let store = rine_world::storage::RegionStore::open_dim(&dir_s, DimensionId::Overworld);
        store.save(&c);
        store.flush();
    }
    let mut w = crate::game::world::World::new(1, &dir_s, false);
    w.ensure_chunk(cp, 0);
    let loaded = &w.chunks[&cp].chunk;
    assert_eq!(loaded.status, rine_world::ChunkStatus::Full, "loaded proto-chunk must upgrade to Full");
    assert_eq!(loaded.get(3, 64, 3), stone, "existing proto-chunk blocks must be preserved");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn light_worker_encodes_chunk_frame_off_tick() {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-light-frame-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut w = crate::game::world::World::new(1, &dir.to_string_lossy(), false);
    for dz in -1..=1 {
        for dx in -1..=1 {
            w.ensure_chunk(ChunkPos::new(dx, dz), 0);
        }
    }
    let center = ChunkPos::new(0, 0);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let _ = w.pump_light();
        if w.chunks[&center].chunk.light_complete && !w.has_pending_light() {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "light worker timed out");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let slot = &w.chunks[&center];
    let (cached_ver, _) = slot.frame.as_ref().expect("LIGHT_POOL must pre-encode chunk frame off-tick");
    assert_eq!(*cached_ver, slot.chunk.version);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stale_request_cancelled_and_anchor_tickets_use_anchor_radius() {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-stale-cancel-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut w = crate::game::world::World::new(1, &dir.to_string_lossy(), false);
    w.update_player_anchors(&[(ChunkPos::new(0, 0), 4)]);
    assert!(w.is_chunk_entity_ticking(ChunkPos::new(2, 0)), "within radius 4 sim ring");
    assert!(!w.is_chunk_entity_ticking(ChunkPos::new(6, 0)), "outside radius 4 (must not hardcode 10)");
    let far = ChunkPos::new(80, 80);
    w.request_for_stream(far);
    assert!(w.is_pending(&far));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while w.is_pending(&far) {
        w.collect_loaded(0);
        assert!(std::time::Instant::now() < deadline, "stale request was not cancelled");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(!w.chunks.contains_key(&far), "cancelled chunk must not be generated or loaded");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wave1_falling_anvil_mob_suffocation_freezing_passengers_and_nametag() {
    rine_data::init();
    let d = rine_data::get();

    // 1. Default explosion_tick_budget is false (strict vanilla same-tick blasts)
    assert!(!crate::config::Config::default().explosion_tick_budget);

    // 2. Mob suffocation (`in_wall`) & freezing (`powder_snow`, stray immunity, blaze 5.0 dmg)
    let (mut g, _, _, dir) = test_game("wave1");
    g.world.ensure_chunk(ChunkPos::new(0, 0), 0);
    let stone = d.blocks.default_state("minecraft:stone");
    let powder = d.blocks.default_state("minecraft:powder_snow");
    g.world.set_block(BlockPos::new(4, 65, 4), stone);
    g.world.set_block(BlockPos::new(8, 64, 8), powder);
    {
        let mut cache = crate::game::entity::ai::path_type::ChunkBlockCache::new(&g.world);
        assert!(crate::game::entity::ai::fluid::mob_is_suffocating(&mut cache, [4.5, 64.0, 4.5], 0.6, 1.62));
        assert!(!crate::game::entity::ai::fluid::mob_is_suffocating(&mut cache, [8.5, 64.0, 8.5], 0.6, 1.62));

        let mut tf = 139;
        let dmg_z = crate::game::entity::ai::fluid::mob_tick_freezing(&mut cache, [8.5, 64.0, 8.5], powder, 1.62, "zombie", false, &mut tf, false, 40, true);
        assert_eq!(tf, 140);
        assert!((dmg_z - 1.0).abs() < 1e-6);

        let mut tf_stray = 0;
        let dmg_s = crate::game::entity::ai::fluid::mob_tick_freezing(&mut cache, [8.5, 64.0, 8.5], powder, 1.62, "stray", false, &mut tf_stray, false, 40, true);
        assert_eq!(tf_stray, 0);
        assert_eq!(dmg_s, 0.0);

        let mut tf_blaze = 139;
        let dmg_b = crate::game::entity::ai::fluid::mob_tick_freezing(&mut cache, [8.5, 64.0, 8.5], powder, 1.62, "blaze", false, &mut tf_blaze, false, 40, true);
        assert!((dmg_b - 5.0).abs() < 1e-6);
    }

    // 3. Recursive Passengers NBT round-trip + Vehicle & Passenger portal travel
    let boat_ty = d.entities.id("oak_boat").unwrap() as u16;
    let zom_ty = d.entities.id("zombie").unwrap() as u16;
    let boat_eid = g.alloc_eid();
    let zom_eid = g.alloc_eid();
    g.entities.spawn(crate::game::entity::Ent::new(boat_eid, uuid::Uuid::new_v4(), boat_ty, crate::game::entity_data::other_kind(boat_ty), [2.5, 64.0, 2.5], [0.0; 3]));
    let mut zom = crate::game::entity::Ent::new(zom_eid, uuid::Uuid::new_v4(), zom_ty, crate::game::entity_data::other_kind(zom_ty), [2.5, 64.0, 2.5], [0.0; 3]);
    zom.vehicle_eid = boat_eid;
    g.entities.spawn(zom);
    g.entities.passengers.entry(boat_eid).or_default().push(zom_eid);

    let snap = crate::game::entity_data::snapshot_chunk_entities_in(&g.entities, &g.ent_meta, DimensionId::Overworld, [ChunkPos::new(0, 0)]);
    let (_, tags) = snap.into_iter().next().unwrap();
    assert_eq!(tags.len(), 1, "passenger must be nested under vehicle, not duplicated at top level");
    assert_eq!(tags[0].get_list("Passengers").len(), 1, "vehicle NBT must embed Passengers list");

    // Reload into fresh Entities and verify passenger link restored
    let mut ents2 = crate::game::entity::Entities::default();
    let mut meta2 = ahash::AHashMap::new();
    let mut next_id = 100;
    crate::game::entity_data::spawn_loaded_entities_in(&mut ents2, &mut next_id, &mut meta2, DimensionId::Overworld, vec![(ChunkPos::new(0, 0), tags)]);
    assert_eq!(ents2.list.len(), 2, "boat + zombie passenger must both respawn");
    let loaded_boat = ents2.list.iter().find(|e| e.ty == boat_ty).unwrap().eid;
    let loaded_zom = ents2.list.iter().find(|e| e.ty == zom_ty).unwrap();
    assert_eq!(loaded_zom.vehicle_eid, loaded_boat);
    assert_eq!(ents2.passengers.get(&loaded_boat).map(|v| v.as_slice()), Some(&[loaded_zom.eid][..]));

    // Cross-dimension portal teleport moves boat + passenger together
    super::teleport_entity_dimension(&mut g, boat_eid, DimensionId::Nether, [10.5, 64.0, 10.5], [0.0; 3], [0.0; 2]);
    assert_eq!(g.entities.get(boat_eid).unwrap().dim, DimensionId::Nether);
    assert_eq!(g.entities.get(zom_eid).unwrap().dim, DimensionId::Nether);
    assert_eq!(g.entities.get(zom_eid).unwrap().portal_cooldown, 300);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn portal_teleports_vehicle_with_mob_and_player_passengers_unleashes_and_respects_delays() {
    use crate::game::entity::{ai::vehicle::{BoatState, MinecartKind, MinecartState}, ArrowKind, Ent, Kind};

    let (mut g, slot, _rx, dir) = test_game("portal_passengers_leash");
    let b = &rine_data::get().blocks;
    let obs = b.default_state("minecraft:obsidian");

    // Build an X-axis Overworld Nether portal at (80, 70, 0).
    let ow_cp = ChunkPos::of_block(80, 0);
    g.dim_world_mut(DimensionId::Overworld).ensure_chunk(ow_cp, 0);
    {
        let w = g.dim_world_mut(DimensionId::Overworld);
        for x in 80..=83 {
            for y in 70..=74 {
                w.set_block(BlockPos::new(x, y, 0), 0);
            }
        }
        for x in 80..=83 {
            w.set_block(BlockPos::new(x, 70, 0), obs);
            w.set_block(BlockPos::new(x, 74, 0), obs);
        }
        for y in 71..=73 {
            w.set_block(BlockPos::new(80, y, 0), obs);
            w.set_block(BlockPos::new(83, y, 0), obs);
        }
        assert!(portal::try_light_nether_portal(w, BlockPos::new(81, 71, 0)));
    }

    // 1. Minecart carrying a Zombie enters the portal -> both teleport to Nether, stay mounted,
    //    and Minecart gets Vanilla `VehicleEntity.getDimensionChangingDelay() == 10`.
    let cart_ty = rine_data::get().entities.id("minecart").unwrap() as u16;
    let zombie_ty = rine_data::get().entities.id("zombie").unwrap() as u16;
    let cart_eid = g.alloc_eid();
    let zombie_eid = g.alloc_eid();
    let mut cart = Ent::new(cart_eid, uuid::Uuid::new_v4(), cart_ty, Kind::Minecart(MinecartState::new(MinecartKind::Rideable)), [81.5, 71.1, 0.5], [0.0; 3]);
    cart.dim = DimensionId::Overworld;
    let mut zombie = Ent::new(zombie_eid, uuid::Uuid::new_v4(), zombie_ty, Kind::Other { living: true }, [81.5, 71.4, 0.5], [0.0; 3]);
    zombie.dim = DimensionId::Overworld;
    zombie.vehicle_eid = cart_eid;
    g.entities.spawn(cart);
    g.entities.spawn(zombie);
    g.entities.passengers.insert(cart_eid, vec![zombie_eid]);

    // 2. Leashed mob enters the portal -> leash NBT cleared & minecraft:lead dropped in Overworld.
    let sheep_ty = rine_data::get().entities.id("sheep").unwrap() as u16;
    let sheep_eid = g.alloc_eid();
    let mut sheep = Ent::new(sheep_eid, uuid::Uuid::new_v4(), sheep_ty, Kind::Other { living: true }, [82.2, 71.1, 0.5], [0.0; 3]);
    sheep.dim = DimensionId::Overworld;
    g.entities.spawn(sheep);
    let mut meta = crate::game::cmd::EntMeta::default();
    meta.extra = Some(rine_protocol::nbt::Tag::compound().with("leash", rine_protocol::nbt::Tag::IntArray(vec![80, 72, 2])));
    g.ent_meta.insert(sheep_eid, meta);

    portal::tick(&mut g);

    let cart_after = g.entities.get(cart_eid).expect("minecart still exists");
    let zombie_after = g.entities.get(zombie_eid).expect("zombie passenger still exists");
    assert_eq!(cart_after.dim, DimensionId::Nether, "minecart must teleport to Nether");
    assert_eq!(zombie_after.dim, DimensionId::Nether, "mob passenger must teleport with minecart");
    assert_eq!(g.entities.passengers.get(&cart_eid), Some(&vec![zombie_eid]), "passenger tree must stay mounted");
    assert_eq!(cart_after.portal_cooldown, 10, "VehicleEntity.getDimensionChangingDelay() == 10");

    let sheep_after = g.entities.get(sheep_eid).expect("leashed sheep still exists");
    assert_eq!(sheep_after.dim, DimensionId::Nether);
    assert_eq!(sheep_after.portal_cooldown, 300, "Entity.getDimensionChangingDelay() == 300");
    assert!(g.ent_meta.get(&sheep_eid).and_then(|m| m.extra.as_ref()).and_then(|t| t.get("leash")).is_none(), "cross-dim portal must clear leash NBT");
    let lead_id = rine_data::get().items.by_name("lead").unwrap().id;
    assert!(
        g.entities.list.iter().any(|e| !e.removed && e.dim == DimensionId::Overworld && matches!(&e.kind, Kind::Item { stack, .. } if stack.item == lead_id)),
        "unleashed mob crossing dimension must drop a lead in Overworld"
    );

    // 3. Boat carrying a live Player enters the portal -> player is NOT split off independently
    //    (`canUsePortal(false)`), both teleport to Nether together & remain mounted.
    let boat_ty = rine_data::get().entities.id("oak_boat").unwrap() as u16;
    let boat_eid = g.alloc_eid();
    let peid = g.players[slot].as_ref().unwrap().eid;
    {
        let p = g.players[slot].as_mut().unwrap();
        p.dim = DimensionId::Overworld;
        p.pos = [81.5, 71.5, 0.5];
        p.portal_cooldown = 0;
        p.seen_credits = false;
    }
    let mut boat = Ent::new(boat_eid, uuid::Uuid::new_v4(), boat_ty, Kind::Boat(BoatState::new(false)), [81.5, 71.1, 0.5], [0.0; 3]);
    boat.dim = DimensionId::Overworld;
    g.entities.spawn(boat);
    g.entities.passengers.insert(boat_eid, vec![peid]);

    portal::tick(&mut g);

    assert_eq!(g.entities.get(boat_eid).unwrap().dim, DimensionId::Nether, "boat must teleport to Nether");
    assert_eq!(g.players[slot].as_ref().unwrap().dim, DimensionId::Nether, "player passenger must teleport with boat");
    assert_eq!(g.entities.passengers.get(&boat_eid), Some(&vec![peid]), "player must remain mounted on boat");
    assert_eq!(g.players[slot].as_ref().unwrap().portal_cooldown, 10, "Player.getDimensionChangingDelay() == 10");

    // 4. Projectile delay == 2 (`Projectile.java:548`) & End->Overworld `can_teleport_tree` blocks uncredited player passenger.
    let arrow_ty = rine_data::get().entities.id("arrow").unwrap() as u16;
    let arrow = Ent::new(g.alloc_eid(), uuid::Uuid::new_v4(), arrow_ty, Kind::Arrow { kind: ArrowKind::Normal, owner_eid: 0, damage: 2.0, in_ground: false, in_ground_time: 0, pickup: 0, crit: false }, [0.0; 3], [0.0; 3]);
    assert_eq!(super::dimension_changing_delay(&g, &arrow), 2);
    assert!(!super::can_teleport_tree(&g, boat_eid, DimensionId::End, DimensionId::Overworld));
    g.players[slot].as_mut().unwrap().seen_credits = true;
    assert!(super::can_teleport_tree(&g, boat_eid, DimensionId::End, DimensionId::Overworld));

    // 5. Projectile NBT roundtrip (`Owner`, `LeftOwner`, `HasBeenShot`, `Item`).
    let sb_ty = rine_data::get().entities.id("snowball").unwrap() as u16;
    let owner_uuid = uuid::Uuid::from_u128(0x11223344_5566_7788_99aa_bbccddeeff00);
    let mut sb = Ent::new(g.alloc_eid(), uuid::Uuid::new_v4(), sb_ty, Kind::Throwable { kind: crate::game::projectile::ThrowableKind::Snowball, owner_eid: 0 }, [1.0, 65.0, 1.0], [0.5, 0.1, 0.0]);
    sb.age = 5;
    let mut sb_meta = crate::game::cmd::EntMeta::default();
    let in_tag = rine_protocol::nbt::Tag::compound()
        .with("Owner", rine_protocol::nbt::uuid_tag(owner_uuid))
        .with("LeftOwner", rine_protocol::nbt::Tag::bool(true))
        .with("HasBeenShot", rine_protocol::nbt::Tag::bool(true))
        .with("Item", crate::stack::Stack::new(rine_data::get().items.by_name("snowball").unwrap().id, 1).to_nbt());
    crate::game::entity_data::load(&mut sb, &mut sb_meta, &in_tag);
    let saved_sb = crate::game::entity_data::save(&sb, Some(&sb_meta));
    assert_eq!(saved_sb.get("Owner").and_then(rine_protocol::nbt::uuid_from_tag), Some(owner_uuid));
    assert_eq!(saved_sb.get_bool_or("LeftOwner", false), true);
    assert_eq!(saved_sb.get_bool_or("HasBeenShot", false), true);
    assert!(saved_sb.get("Item").is_some(), "ThrowableItemProjectile must preserve Item NBT");
    let _ = std::fs::remove_dir_all(&dir);
}
