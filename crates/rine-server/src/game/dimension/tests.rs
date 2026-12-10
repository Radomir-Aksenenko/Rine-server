//! Comprehensive unit and integration tests for multi-dimension support:
//! Overworld, Nether, and End packets, portals, dragon fight, commands,
//! dimension-specific rules (fast lava, water evaporation, beds, respawn anchors),
//! and playerdata persistence.

use super::*;
use crate::config::Config;
use crate::game::cmd::{self, source::Source};
use crate::game::{fluids, interact, neighbors, sleep, Game};
use crate::net::{offline_uuid, ClientInfo, NewPlayer, Out, Shared};
use crate::stack::Stack;
use rine_protocol::{BlockPos, Reader};
use rine_world::{ChunkPos, DimensionId};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

fn run_cmd(g: &mut Game, src: Source, line: &str) -> bool {
    let ok = Arc::new(AtomicBool::new(false));
    let ok2 = ok.clone();
    let src = src.with_callback(Some(Arc::new(move |_, s, _| {
        if s {
            ok2.store(true, Ordering::Relaxed);
        }
    })));
    cmd::perform(g, src, line);
    ok.load(Ordering::Relaxed)
}

fn test_game(tag: &str) -> (Game, usize, tokio::sync::mpsc::UnboundedReceiver<Out>, std::path::PathBuf) {
    test_game_opts(tag, false, false)
}

fn test_game_opts(
    tag: &str,
    vanilla_vegetation: bool,
    generate_structures: bool,
) -> (Game, usize, tokio::sync::mpsc::UnboundedReceiver<Out>, std::path::PathBuf) {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-dim-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let config = Config {
        world_dir: dir.to_string_lossy().into_owned(),
        plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
        seed: 12345,
        view_distance: 2,
        vanilla_vegetation,
        generate_structures,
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
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
    let (_in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
    let _ = shared.new_players.send(NewPlayer {
        uuid: offline_uuid(&format!("dimtester-{tag}")),
        name: "dimtester".to_string(),
        properties: Vec::new(),
        info: ClientInfo { view_distance: 2, ..Default::default() },
        addr: "127.0.0.1:1".parse().unwrap(),
        inbound: in_rx,
        outbound: tx,
        alive: Arc::new(AtomicBool::new(true)),
        backlog: Arc::new(AtomicUsize::new(0)),
        saved: None,
    });
    g.do_tick();
    let slot = g.players.iter().flatten().next().expect("player joined").slot;
    (g, slot, rx, dir)
}

#[test]
fn login_and_respawn_packets_encode_all_three_dimensions() {
    rine_data::init();
    let meta = DimMeta::new(42);
    let mut body = BytesMut::new();
    write_login_body(&mut body, &meta, 7, DimensionId::Nether, 20, 10, 10, 0, 0, false);

    let mut r = Reader::new(&body);
    assert_eq!(r.i32().unwrap(), 7); // eid
    assert!(!r.bool().unwrap()); // hardcore
    let n_dims = r.varint().unwrap();
    assert_eq!(n_dims, 3);
    let mut dims = Vec::new();
    for _ in 0..n_dims {
        dims.push(r.string(256).unwrap().to_string());
    }
    assert_eq!(dims, vec!["minecraft:overworld", "minecraft:the_nether", "minecraft:the_end"]);
    assert_eq!(r.varint().unwrap(), 20); // max_players
    assert_eq!(r.varint().unwrap(), 10); // view_distance
    assert_eq!(r.varint().unwrap(), 10); // sim_distance
    assert!(!r.bool().unwrap()); // reduced_debug_info
    assert!(r.bool().unwrap()); // enable_respawn_screen
    assert!(!r.bool().unwrap()); // do_limited_crafting
    // CommonPlayerSpawnInfo
    assert_eq!(r.varint().unwrap(), meta.dim_type_id(DimensionId::Nether) as i32);
    assert_eq!(r.string(256).unwrap(), "minecraft:the_nether");
    assert_eq!(r.i64().unwrap(), meta.hashed_seed);
    assert_eq!(r.varint().unwrap(), 0); // gamemode
    assert_eq!(r.varint().unwrap(), 0); // previousGameType: None
    assert!(!r.bool().unwrap()); // isDebug
    assert!(!r.bool().unwrap()); // isFlat
    assert!(!r.bool().unwrap()); // lastDeathLocation: None
    assert_eq!(r.varint().unwrap(), 0); // portalCooldown
    assert_eq!(r.varint().unwrap(), DimensionId::Nether.sea_level());
    assert!(!r.bool().unwrap()); // onlineMode
    assert!(!r.bool().unwrap()); // enforcesSecureChat
    assert_eq!(r.remaining(), 0);

    // Verify C_RESPAWN packet encodes target dimension and data_to_keep.
    let pkt = respawn_packet(&meta, DimensionId::End, 1, 10, KEEP_ALL_DATA);
    let mut rr = Reader::new(&pkt);
    assert_eq!(rr.varint().unwrap(), rine_protocol::ids::play::C_RESPAWN);
    assert_eq!(rr.varint().unwrap(), meta.dim_type_id(DimensionId::End) as i32);
    assert_eq!(rr.string(256).unwrap(), "minecraft:the_end");
    assert_eq!(rr.i64().unwrap(), meta.hashed_seed);
    assert_eq!(rr.varint().unwrap(), 1); // gamemode
    assert_eq!(rr.varint().unwrap(), 0); // previousGameType: None
    assert!(!rr.bool().unwrap()); // isDebug
    assert!(!rr.bool().unwrap()); // isFlat
    assert!(!rr.bool().unwrap()); // lastDeathLocation: None
    assert_eq!(rr.varint().unwrap(), 10); // portalCooldown
    assert_eq!(rr.varint().unwrap(), DimensionId::End.sea_level());
    assert_eq!(rr.i8().unwrap(), KEEP_ALL_DATA as i8);
    assert_eq!(rr.remaining(), 0);
}

#[test]
fn nether_portal_shape_lights_and_breaks_cleanly() {
    let (mut g, _slot, _rx, dir) = test_game("portal_shape");
    let b = &rine_data::get().blocks;
    let obs = b.default_state("minecraft:obsidian");
    let tick = g.tick;
    g.dim_world_mut(DimensionId::Overworld).ensure_chunk(ChunkPos::new(0, 0), tick);

    // Clear 6x6x3 area at (2, 70, 2) and build a 4x5 obsidian portal frame along X (inner 2x3).
    {
        let w = g.dim_world_mut(DimensionId::Overworld);
        for x in 1..=6 {
            for y in 69..=76 {
                for z in 1..=3 {
                    w.set_block(BlockPos::new(x, y, z), 0);
                }
            }
        }
        // Bottom and top rows (x = 2..=5, y = 70 and y = 74)
        for x in 2..=5 {
            w.set_block(BlockPos::new(x, 70, 2), obs);
            w.set_block(BlockPos::new(x, 74, 2), obs);
        }
        // Left and right pillars (x = 2 and x = 5, y = 71..=73)
        for y in 71..=73 {
            w.set_block(BlockPos::new(2, y, 2), obs);
            w.set_block(BlockPos::new(5, y, 2), obs);
        }
    }

    assert!(portal::try_light_nether_portal(g.dim_world_mut(DimensionId::Overworld), BlockPos::new(3, 71, 2)));
    for x in 3..=4 {
        for y in 71..=73 {
            let st = g.dim_world(DimensionId::Overworld).get_block(x, y, 2);
            assert!(portal::is_nether_portal(st), "expected nether_portal at ({x}, {y}, 2)");
        }
    }

    // Breaking one obsidian frame block and settling neighbors breaks every portal block.
    g.dim_world_mut(DimensionId::Overworld).set_block(BlockPos::new(2, 72, 2), 0);
    neighbors::settle_dim(&mut g, DimensionId::Overworld);
    for x in 3..=4 {
        for y in 71..=73 {
            let st = g.dim_world(DimensionId::Overworld).get_block(x, y, 2);
            assert!(!portal::is_nether_portal(st), "portal block at ({x}, {y}, 2) must break");
        }
    }

    // Nether portals must NOT light in The End (vanilla BaseFireBlock.inPortalDimension).
    g.dim_world_mut(DimensionId::End).ensure_chunk(ChunkPos::new(0, 0), tick);
    {
        let w = g.dim_world_mut(DimensionId::End);
        for x in 1..=6 {
            for y in 69..=76 {
                for z in 1..=3 {
                    w.set_block(BlockPos::new(x, y, z), 0);
                }
            }
        }
        for x in 2..=5 {
            w.set_block(BlockPos::new(x, 70, 2), obs);
            w.set_block(BlockPos::new(x, 74, 2), obs);
        }
        for y in 71..=73 {
            w.set_block(BlockPos::new(2, y, 2), obs);
            w.set_block(BlockPos::new(5, y, 2), obs);
        }
    }
    assert!(!portal::try_light_nether_portal(g.dim_world_mut(DimensionId::End), BlockPos::new(3, 71, 2)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn end_portal_ring_activation_platform_and_dragon_fight() {
    let (mut g, slot, _rx, dir) = test_game("end_dragon");
    let b = &rine_data::get().blocks;
    let tick = g.tick;
    g.dim_world_mut(DimensionId::Overworld).ensure_chunk(ChunkPos::new(0, 0), tick);

    // Build 12 inward-facing end_portal_frame blocks around center (5, 70, 5), 11 with eyes, 1 empty.
    let cx = 5;
    let cy = 70;
    let cz = 5;
    {
        let w = g.dim_world_mut(DimensionId::Overworld);
        for dx in -2..=2 {
            for dz in -2..=2 {
                w.set_block(BlockPos::new(cx + dx, cy, cz + dz), 0);
            }
        }
        let put = |w: &mut crate::game::world::World, x: i32, z: i32, facing: &str, eye: bool| {
            let s = format!("minecraft:end_portal_frame[eye={eye},facing={facing}]");
            w.set_block(BlockPos::new(x, cy, z), b.parse_state(&s).unwrap());
        };
        for d in -1..=1 {
            put(w, cx + d, cz - 2, "south", true);
            put(w, cx + d, cz + 2, "north", true);
            put(w, cx - 2, cz + d, "east", true);
            put(w, cx + 2, cz + d, "west", !(d == 1));
        }
        // Place the 12th eye.
        put(w, cx + 2, cz + 1, "west", true);
    }
    assert!(portal::try_activate_end_portal(&mut g, DimensionId::Overworld, BlockPos::new(cx + 2, cy, cz + 1)));
    for dx in -1..=1 {
        for dz in -1..=1 {
            let st = g.dim_world(DimensionId::Overworld).get_block(cx + dx, cy, cz + dz);
            assert!(portal::is_end_portal(st), "expected end_portal at ({}, {cy}, {})", cx + dx, cz + dz);
        }
    }

    // Build End spawn platform at (100, 48, 0) and verify 5x5 obsidian floor + 3-tall air headroom.
    portal::create_end_platform(g.dim_world_mut(DimensionId::End), portal::END_PLATFORM_ORIGIN, tick);
    let obs = b.default_state("minecraft:obsidian");
    for dx in -2..=2 {
        for dz in -2..=2 {
            assert_eq!(g.dim_world(DimensionId::End).get_block(100 + dx, 48, dz), obs);
            for dy in 0..3 {
                assert!(b.is_air(g.dim_world(DimensionId::End).get_block(100 + dx, 49 + dy, dz)));
            }
        }
    }

    // Transition player to The End -> triggers DragonFight init (podium + 10 spike crystals + dragon).
    change_dimension(&mut g, slot, DimensionId::End, [0.5, 80.0, 0.5], 0.0, 0.0, KEEP_ALL_DATA, false, false);
    assert_eq!(g.players[slot].as_ref().unwrap().dim, DimensionId::End);
    let dragon_ty = rine_data::get().entities.id("ender_dragon").unwrap() as u16;
    let crystal_ty = rine_data::get().entities.id("end_crystal").unwrap() as u16;
    let dragon_eid = g.entities.list.iter().find(|e| !e.removed && e.dim == DimensionId::End && e.ty == dragon_ty).map(|e| e.eid);
    assert!(dragon_eid.is_some(), "ender_dragon must spawn when entering The End");
    let crystal_count = g.entities.list.iter().filter(|e| !e.removed && e.dim == DimensionId::End && e.ty == crystal_ty).count();
    assert_eq!(crystal_count, 10, "all 10 obsidian spike crystals must spawn");

    // Kill the dragon and tick -> exit portal activates, dragon_egg placed, End Gateway spawned.
    let deid = dragon_eid.unwrap();
    if let Some(idx) = g.entities.slot_of(deid) {
        g.entities.list[idx].removed = true;
    }
    dragon::tick(&mut g);
    let egg = b.default_state("minecraft:dragon_egg");
    let mut found_portal = false;
    let mut found_egg = false;
    for y in 40..120 {
        let st = g.dim_world(DimensionId::End).get_block(0, y, 0);
        if st == egg {
            found_egg = true;
        }
        if portal::is_end_portal(g.dim_world(DimensionId::End).get_block(1, y, 0)) {
            found_portal = true;
        }
    }
    assert!(found_portal, "exit portal must activate after dragon defeat");
    assert!(found_egg, "dragon_egg must be placed on first dragon defeat");
    assert_eq!(g.dragon_fight.gateways_remaining(), 19, "one End Gateway must spawn after dragon defeat");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cross_dimension_commands_and_world_limited_selectors() {
    let (mut g, slot, _rx, dir) = test_game("commands");
    let eid = g.players[slot].as_ref().unwrap().eid;
    let tick = g.tick;
    g.dim_world_mut(DimensionId::Overworld).ensure_chunk(ChunkPos::new(0, 0), tick);
    g.dim_world_mut(DimensionId::Nether).ensure_chunk(ChunkPos::new(0, 0), tick);

    // /execute in minecraft:the_nether run setblock 2 64 2 minecraft:gold_block
    let src = Source::console(&g);
    assert!(run_cmd(&mut g, src, "execute in minecraft:the_nether run setblock 2 64 2 minecraft:gold_block"), "setblock in nether failed");
    let b = &rine_data::get().blocks;
    assert_eq!(b.block_of(g.dim_world(DimensionId::Nether).get_block(2, 64, 2)).name, "minecraft:gold_block");
    assert_ne!(b.block_of(g.dim_world(DimensionId::Overworld).get_block(2, 64, 2)).name, "minecraft:gold_block");

    // /execute in minecraft:the_nether run tp dimtester 2 66 2
    let src = Source::console(&g);
    assert!(run_cmd(&mut g, src, "execute in minecraft:the_nether run tp dimtester 2 66 2"), "cross-dim tp failed");
    assert_eq!(g.players[slot].as_ref().unwrap().dim, DimensionId::Nether);
    let nbt = crate::game::cmd::commands::data::entity_nbt(&g, eid);
    assert_eq!(nbt.get_str("Dimension"), Some("minecraft:the_nether"));

    // World-limited selector in Overworld must NOT find a player in Nether.
    let src_ow = Source::console(&g).with_dim(DimensionId::Overworld.key()).with_pos([2.0, 66.0, 2.0]);
    assert!(!run_cmd(&mut g, src_ow, "execute if entity @a[distance=..10]"), "overworld distance selector must not match nether player");

    // Same selector in Nether MUST find the player.
    let src_n = Source::console(&g).with_dim(DimensionId::Nether.key()).with_pos([2.0, 66.0, 2.0]);
    assert!(run_cmd(&mut g, src_n, "execute if entity @a[distance=..10]"), "nether distance selector must match nether player");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nether_rules_fast_lava_water_evaporation_sponge_bed_and_respawn_anchor() {
    let (mut g, slot, _rx, dir) = test_game("nether_rules");
    let b = &rine_data::get().blocks;
    let items = &rine_data::get().items;
    let tick = g.tick;
    g.dim_world_mut(DimensionId::Nether).ensure_chunk(ChunkPos::new(0, 0), tick);

    // 1. Fast lava constants in Nether vs Overworld.
    assert_eq!(fluids::Kind::Lava.tick_delay_in(false), 30);
    assert_eq!(fluids::Kind::Lava.tick_delay_in(true), 10);

    // Move player to Nether at (4, 65, 4) with a clear platform.
    {
        let w = g.dim_world_mut(DimensionId::Nether);
        let stone = b.default_state("minecraft:netherrack");
        for x in 1..=8 {
            for z in 1..=8 {
                w.set_block(BlockPos::new(x, 64, z), stone);
                for y in 65..=68 {
                    w.set_block(BlockPos::new(x, y, z), 0);
                }
            }
        }
    }
    change_dimension(&mut g, slot, DimensionId::Nether, [4.5, 65.0, 4.5], 0.0, 60.0, KEEP_ALL_DATA, false, false);

    // 2. Water bucket in Nether evaporates (leaves air, empties bucket in survival).
    let wb_id = items.by_name("water_bucket").unwrap().id;
    let bucket_id = items.by_name("bucket").unwrap().id;
    {
        let p = g.players[slot].as_mut().unwrap();
        p.gamemode = 0;
        p.held = 0;
        p.inv.slots[36] = Stack::new(wb_id, 1);
        p.yaw = 0.0;
        p.pitch = 75.0; // looking down at netherrack floor
    }
    assert!(fluids::use_bucket(&mut g, slot, 0));
    assert_eq!(g.players[slot].as_ref().unwrap().inv.slots[36].item, bucket_id, "water bucket must empty on Nether evaporation");
    assert!(b.is_air(g.dim_world(DimensionId::Nether).get_block(4, 65, 4)), "water must not be placed in Nether");

    // 3. Wet sponge placed in Nether dries instantly to sponge.
    let ws_id = items.by_name("wet_sponge").unwrap().id;
    {
        let p = g.players[slot].as_mut().unwrap();
        p.inv.slots[36] = Stack::new(ws_id, 1);
    }
    interact::use_item_on(&mut g, slot, 0, BlockPos::new(6, 64, 4), 1, (0.5, 1.0, 0.5), 1);
    assert_eq!(b.block_of(g.dim_world(DimensionId::Nether).get_block(6, 65, 4)).name, "minecraft:sponge");

    // 4. Respawn Anchor in Nether sets respawn point, death respawn consumes 1 charge, End exit keeps charge.
    let anchor_pos = BlockPos::new(3, 65, 4);
    let charged = b.parse_state("minecraft:respawn_anchor[charges=2]").unwrap();
    g.dim_world_mut(DimensionId::Nether).set_block(anchor_pos, charged);
    {
        let p = g.players[slot].as_mut().unwrap();
        p.inv.slots[36] = Stack::EMPTY;
    }
    interact::use_item_on(&mut g, slot, 0, anchor_pos, 1, (0.5, 1.0, 0.5), 2);
    let resp = g.players[slot].as_ref().unwrap().respawn.expect("respawn anchor must set spawn in Nether");
    assert_eq!(resp.dim, DimensionId::Nether);
    assert_eq!(resp.pos, [anchor_pos.x, anchor_pos.y, anchor_pos.z]);
    // End exit must NOT consume charge.
    let (end_dim, _, _, _) = sleep::spawn_for_end_exit(&mut g, slot);
    assert_eq!(end_dim, DimensionId::Nether);
    assert_eq!(crate::game::blocks::props::geti(g.dim_world(DimensionId::Nether).get_block(anchor_pos.x, anchor_pos.y, anchor_pos.z), crate::game::blocks::props::Pr::Charges), 2);
    // Death respawn MUST consume 1 charge (2 -> 1).
    let (death_dim, _, _, _) = sleep::spawn_for(&mut g, slot);
    assert_eq!(death_dim, DimensionId::Nether);
    assert_eq!(crate::game::blocks::props::geti(g.dim_world(DimensionId::Nether).get_block(anchor_pos.x, anchor_pos.y, anchor_pos.z), crate::game::blocks::props::Pr::Charges), 1);

    // 5. Bed in Nether removes bed and explodes (damaging nearby blocks).
    let bed_head = BlockPos::new(7, 65, 6);
    let bed_foot = BlockPos::new(7, 65, 7);
    g.dim_world_mut(DimensionId::Nether).set_block(bed_head, b.parse_state("minecraft:red_bed[facing=north,occupied=false,part=head]").unwrap());
    g.dim_world_mut(DimensionId::Nether).set_block(bed_foot, b.parse_state("minecraft:red_bed[facing=north,occupied=false,part=foot]").unwrap());
    sleep::bed_use(&mut g, slot, crate::game::blocks::bed::BedUse::Sleep { head: bed_head, facing: crate::game::redstone::data::NORTH });
    assert!(b.is_air(g.dim_world(DimensionId::Nether).get_block(bed_head.x, bed_head.y, bed_head.z)), "bed must be removed on Nether explosion");

    // 6. Playerdata NBT persistence round-trip preserves Dimension, seenCredits, and respawn.dimension.
    let uuid = g.players[slot].as_ref().unwrap().uuid;
    let mut p_save = g.players[slot].as_ref().unwrap().clone_test_nbt(&dir);
    assert_eq!(p_save.dimension, "minecraft:the_nether");
    assert_eq!(p_save.respawn.as_ref().unwrap().dimension, "minecraft:the_nether");
    p_save.seen_credits = true;
    let raw = crate::playerdata::to_nbt(uuid, &p_save);
    let back = crate::playerdata::from_nbt(&raw);
    assert_eq!(back.dimension, "minecraft:the_nether");
    assert!(back.seen_credits);
    assert_eq!(back.respawn.as_ref().unwrap().dimension, "minecraft:the_nether");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nether_portal_forcer_scales_1_to_8_and_links_portals() {
    let (mut g, slot, _rx, dir) = test_game("portal_forcer");
    let b = &rine_data::get().blocks;
    let obs = b.default_state("minecraft:obsidian");
    let tick = g.tick;

    // Place a player in Overworld at (805.5, 71.0, -155.5) inside a lit Nether portal in Creative (0-tick delay).
    let ow_cp = ChunkPos::of_block(805, -156);
    g.dim_world_mut(DimensionId::Overworld).ensure_chunk(ow_cp, tick);
    {
        let w = g.dim_world_mut(DimensionId::Overworld);
        for x in 804..=807 {
            for y in 70..=74 {
                w.set_block(BlockPos::new(x, y, -156), 0);
            }
        }
        for x in 804..=807 {
            w.set_block(BlockPos::new(x, 70, -156), obs);
            w.set_block(BlockPos::new(x, 74, -156), obs);
        }
        for y in 71..=73 {
            w.set_block(BlockPos::new(804, y, -156), obs);
            w.set_block(BlockPos::new(807, y, -156), obs);
        }
        assert!(portal::try_light_nether_portal(w, BlockPos::new(805, 71, -156)));
    }
    {
        let p = g.players[slot].as_mut().unwrap();
        p.gamemode = 1; // creative: 0-tick portal transition time
        p.pos = [805.5, 71.0, -155.5]; // block (805, 71, -156)
        p.portal_cooldown = 0;
    }
    portal::tick(&mut g);
    let p = g.players[slot].as_ref().unwrap();
    assert_eq!(p.dim, DimensionId::Nether, "player must transition to Nether via portal");
    // Expected scaled coordinates: (805.5 / 8 ≈ 100.7, -155.5 / 8 ≈ -19.4) within PortalForcer create radius (16).
    assert!((p.pos[0] - 100.7).abs() <= 20.0, "scaled Nether X {} too far from 100.7", p.pos[0]);
    assert!((p.pos[2] - (-19.4)).abs() <= 20.0, "scaled Nether Z {} too far from -19.4", p.pos[2]);
    // Verify a lit Nether portal exists at the arrival spot in Nether.
    let bx = p.pos[0].floor() as i32;
    let by = p.pos[1].floor() as i32;
    let bz = p.pos[2].floor() as i32;
    let mut found_portal = false;
    for dx in -2..=2 {
        for dy in -1..=2 {
            for dz in -2..=2 {
                if portal::is_nether_portal(g.dim_world(DimensionId::Nether).get_block(bx + dx, by + dy, bz + dz)) {
                    found_portal = true;
                }
            }
        }
    }
    assert!(found_portal, "PortalForcer must create a lit portal in the Nether");

    // Step back through the Nether portal -> links back to existing Overworld portal around (805, 71, -156).
    {
        let p = g.players[slot].as_mut().unwrap();
        p.portal_cooldown = 0;
        p.in_portal_this_tick = false;
        p.portal_entry = None;
    }
    portal::tick(&mut g);
    let p = g.players[slot].as_ref().unwrap();
    assert_eq!(p.dim, DimensionId::Overworld, "player must return to Overworld via Nether portal");
    assert!((p.pos[0] - 805.5).abs() <= 4.0, "return portal X {} should link to existing Overworld portal", p.pos[0]);
    assert!((p.pos[2] - (-155.5)).abs() <= 4.0, "return portal Z {} should link to existing Overworld portal", p.pos[2]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dragon_respawn_stage_sequence_regenerates_pillars_and_spawns_dragon() {
    use crate::game::entity::{ai::misc_ent::UtilityKind, Ent, Kind};
    use rine_world::gen::end::end_spikes_for_seed;

    let (mut g, slot, _rx, dir) = test_game("dragon_respawn_stages");
    let b = &rine_data::get().blocks;
    let obs = b.default_state("minecraft:obsidian");
    let bedrock = b.default_state("minecraft:bedrock");
    let fire = b.default_state("minecraft:fire");

    // Enter The End -> initializes podium, 10 spike crystals, and dragon.
    change_dimension(&mut g, slot, DimensionId::End, [0.5, 80.0, 0.5], 0.0, 0.0, KEEP_ALL_DATA, false, false);
    let dragon_ty = rine_data::get().entities.id("ender_dragon").unwrap() as u16;
    let crystal_ty = rine_data::get().entities.id("end_crystal").unwrap() as u16;
    let deid = g
        .entities
        .list
        .iter()
        .find(|e| !e.removed && e.dim == DimensionId::End && e.ty == dragon_ty)
        .map(|e| e.eid)
        .expect("initial dragon must exist");

    // Kill the dragon.
    if let Some(idx) = g.entities.slot_of(deid) {
        g.entities.list[idx].removed = true;
    }
    dragon::tick(&mut g);
    assert!(g.dragon_fight.dragon_killed);
    let py = g.dragon_fight.podium_y.expect("podium_y must be recorded");

    // Damage spike 0 and remove its existing crystal to verify SummoningPillars regenerates both.
    let spikes = end_spikes_for_seed(g.world_seed);
    let sp0 = spikes[0];
    let tick = g.tick;
    g.dim_world_mut(DimensionId::End).ensure_chunk(ChunkPos::of_block(sp0.center_x, sp0.center_z), tick);
    g.dim_world_mut(DimensionId::End).set_block(BlockPos::new(sp0.center_x, sp0.height - 1, sp0.center_z), 0);
    for e in &mut g.entities.list {
        if !e.removed
            && e.dim == DimensionId::End
            && e.ty == crystal_ty
            && (e.pos[0] - (sp0.center_x as f64 + 0.5)).abs() < 2.0
            && (e.pos[2] - (sp0.center_z as f64 + 0.5)).abs() < 2.0
        {
            e.removed = true;
        }
    }

    // Place 4 EndCrystals on the 4 cardinal sides of the Exit Portal rim (distance 3 from (0, py+1, 0)).
    let rim_positions = [
        [0.5, (py + 1) as f64, -2.5],
        [0.5, (py + 1) as f64, 3.5],
        [-2.5, (py + 1) as f64, 0.5],
        [3.5, (py + 1) as f64, 0.5],
    ];
    let mut respawn_eids = Vec::with_capacity(4);
    for pos in rim_positions {
        let eid = g.alloc_eid();
        let mut ent = Ent::new(
            eid,
            uuid::Uuid::new_v4(),
            crystal_ty,
            Kind::Utility(UtilityKind::EndCrystal { show_bottom: false, beam_target: None }),
            pos,
            [0.0; 3],
        );
        ent.dim = DimensionId::End;
        g.entities.spawn(ent);
        respawn_eids.push(eid);
    }

    assert!(dragon::try_respawn_dragon(&mut g), "4 cardinal crystals must start DragonRespawnStage");
    assert_eq!(g.dragon_fight.respawn_stage, Some(dragon::DragonRespawnStage::Start));
    assert!(g.dragon_fight.dragon_killed, "dragon must NOT spawn immediately on Start");
    assert!(!portal::is_end_portal(g.dim_world(DimensionId::End).get_block(1, py, 0)), "exit portal must deactivate");

    // Tick 1: Start -> PreparingToSummonPillars, crystals beam to (0, 128, 0).
    dragon::tick(&mut g);
    assert_eq!(g.dragon_fight.respawn_stage, Some(dragon::DragonRespawnStage::PreparingToSummonPillars));
    for &eid in &respawn_eids {
        let idx = g.entities.slot_of(eid).unwrap();
        let Kind::Utility(UtilityKind::EndCrystal { beam_target, .. }) = g.entities.list[idx].kind else { panic!("expected EndCrystal") };
        assert_eq!(beam_target, Some(BlockPos::new(0, 128, 0)));
    }

    // Tick 101 times (time 0..=100): transitions to SummoningPillars.
    for _ in 0..101 {
        dragon::tick(&mut g);
    }
    assert_eq!(g.dragon_fight.respawn_stage, Some(dragon::DragonRespawnStage::SummoningPillars));

    // Tick 1 (time = 0): beams aim at spike 0 top.
    dragon::tick(&mut g);
    for &eid in &respawn_eids {
        let idx = g.entities.slot_of(eid).unwrap();
        let Kind::Utility(UtilityKind::EndCrystal { beam_target, .. }) = g.entities.list[idx].kind else { panic!("expected EndCrystal") };
        assert_eq!(beam_target, Some(BlockPos::new(sp0.center_x, sp0.height + 1, sp0.center_z)));
    }

    // Tick 39 more (time = 39): spike 0 regenerated + invulnerable crystal beaming to (0, 128, 0).
    for _ in 0..39 {
        dragon::tick(&mut g);
    }
    assert_eq!(g.dim_world(DimensionId::End).get_block(sp0.center_x, sp0.height - 1, sp0.center_z), obs);
    assert_eq!(g.dim_world(DimensionId::End).get_block(sp0.center_x, sp0.height, sp0.center_z), bedrock);
    assert_eq!(g.dim_world(DimensionId::End).get_block(sp0.center_x, sp0.height + 1, sp0.center_z), fire);
    let sp0_crystal = g
        .entities
        .list
        .iter()
        .find(|e| {
            !e.removed
                && e.dim == DimensionId::End
                && e.ty == crystal_ty
                && (e.pos[0] - (sp0.center_x as f64 + 0.5)).abs() < 1.0
                && (e.pos[2] - (sp0.center_z as f64 + 0.5)).abs() < 1.0
        })
        .expect("spike 0 crystal must be regenerated");
    assert!(g.ent_meta.get(&sp0_crystal.eid).is_some_and(|m| m.invulnerable), "regenerated spike crystal must be invulnerable during respawn");
    let sp0_ceid = sp0_crystal.eid;
    if let Kind::Utility(UtilityKind::EndCrystal { beam_target, .. }) = sp0_crystal.kind {
        assert_eq!(beam_target, Some(BlockPos::new(0, 128, 0)));
    }

    // Finish remaining 9 spikes (360 ticks) + transition tick (time = 400 -> SummoningDragon).
    for _ in 0..361 {
        dragon::tick(&mut g);
    }
    assert_eq!(g.dragon_fight.respawn_stage, Some(dragon::DragonRespawnStage::SummoningDragon));

    // Tick 101 times (time 0..=100): dragon spawns, respawn crystals explode & removed, spike crystals reset.
    for _ in 0..101 {
        dragon::tick(&mut g);
    }
    assert_eq!(g.dragon_fight.respawn_stage, None);
    assert!(!g.dragon_fight.dragon_killed);
    assert!(g.dragon_fight.dragon_eid.is_some(), "new EnderDragon must spawn at end of SummoningDragon");
    for &eid in &respawn_eids {
        assert!(g.entities.slot_of(eid).is_none_or(|i| g.entities.list[i].removed), "respawn crystal must be removed");
    }
    assert!(!g.ent_meta.get(&sp0_ceid).is_some_and(|m| m.invulnerable), "spike crystal invulnerability must be cleared on completion");
    if let Some(idx) = g.entities.slot_of(sp0_ceid) {
        if let Kind::Utility(UtilityKind::EndCrystal { beam_target, .. }) = g.entities.list[idx].kind {
            assert_eq!(beam_target, None, "spike crystal beam_target must be cleared on completion");
        }
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dragon_respawn_abort_crystal_combat_and_nbt_parity() {
    use crate::game::entity::{ai::misc_ent::{self, UtilityKind}, Ent, Kind};

    let (mut g, slot, _rx, dir) = test_game("dragon_respawn_abort");
    change_dimension(&mut g, slot, DimensionId::End, [0.5, 80.0, 0.5], 0.0, 0.0, KEEP_ALL_DATA, false, false);
    let dragon_ty = rine_data::get().entities.id("ender_dragon").unwrap() as u16;
    let crystal_ty = rine_data::get().entities.id("end_crystal").unwrap() as u16;
    let deid = g
        .entities
        .list
        .iter()
        .find(|e| !e.removed && e.dim == DimensionId::End && e.ty == dragon_ty)
        .map(|e| e.eid)
        .unwrap();

    // Test crystal destruction deals 10.0 damage to healing dragon (`EnderDragon.onCrystalDestroyed`).
    let near_ceid = g.alloc_eid();
    let mut near_c = Ent::new(
        near_ceid,
        uuid::Uuid::new_v4(),
        crystal_ty,
        Kind::Utility(UtilityKind::EndCrystal { show_bottom: false, beam_target: Some(BlockPos::new(1, 2, 3)) }),
        [2.5, 128.0, 0.5],
        [0.0; 3],
    );
    near_c.dim = DimensionId::End;
    g.entities.spawn(near_c);

    // Verify EndCrystal NBT round-trip (`ShowBottom` + `beam_target`) and spawn meta encoding.
    let saved = crate::game::cmd::commands::data::entity_nbt(&g, near_ceid);
    assert_eq!(saved.get("ShowBottom").and_then(rine_protocol::nbt::Tag::as_int), Some(0));
    assert_eq!(saved.get("beam_target"), Some(&rine_protocol::nbt::Tag::IntArray(vec![1, 2, 3])));
    let spawn_meta = misc_ent::encode_end_crystal_spawn_meta(near_ceid, false, Some(BlockPos::new(1, 2, 3)));
    assert!(spawn_meta.is_some(), "non-default EndCrystal must emit spawn metadata");
    assert!(misc_ent::encode_end_crystal_spawn_meta(near_ceid, true, None).is_none(), "default EndCrystal omits spawn metadata");

    // Tick on a multiple of 10 so dragon locks onto `near_ceid` as its nearest crystal.
    g.tick = 100;
    dragon::tick(&mut g);
    let hp_before = match &g.entities.list[g.entities.slot_of(deid).unwrap()].kind {
        Kind::Mob(m) => m.health,
        _ => panic!("expected Mob"),
    };
    dragon::on_crystal_destroyed(&mut g, near_ceid, [2.5, 128.0, 0.5]);
    let hp_after = match &g.entities.list[g.entities.slot_of(deid).unwrap()].kind {
        Kind::Mob(m) => m.health,
        _ => panic!("expected Mob"),
    };
    assert!((hp_before - hp_after - 10.0).abs() < 1e-4, "destroying healing crystal must deal 10.0 damage to dragon");

    // Kill dragon, start respawn, then destroy one respawn crystal -> must abort and re-activate Exit Portal.
    let didx = g.entities.slot_of(deid).unwrap();
    g.entities.list[didx].removed = true;
    dragon::tick(&mut g);
    let py = g.dragon_fight.podium_y.unwrap();
    let mut respawn_eids = Vec::new();
    for pos in [[0.5, (py + 1) as f64, -2.5], [0.5, (py + 1) as f64, 3.5], [-2.5, (py + 1) as f64, 0.5], [3.5, (py + 1) as f64, 0.5]] {
        let eid = g.alloc_eid();
        let mut ent = Ent::new(
            eid,
            uuid::Uuid::new_v4(),
            crystal_ty,
            Kind::Utility(UtilityKind::EndCrystal { show_bottom: false, beam_target: None }),
            pos,
            [0.0; 3],
        );
        ent.dim = DimensionId::End;
        g.entities.spawn(ent);
        respawn_eids.push(eid);
    }
    assert!(dragon::try_respawn_dragon(&mut g));
    dragon::tick(&mut g);
    assert_eq!(g.dragon_fight.respawn_stage, Some(dragon::DragonRespawnStage::PreparingToSummonPillars));

    // Destroy one respawn crystal -> respawn aborts and exit portal re-activates.
    dragon::on_crystal_destroyed(&mut g, respawn_eids[0], [0.5, (py + 1) as f64, -2.5]);
    assert_eq!(g.dragon_fight.respawn_stage, None, "destroying a respawn crystal must abort respawn");
    assert!(portal::is_end_portal(g.dim_world(DimensionId::End).get_block(1, py, 0)), "exit portal must re-activate on abort");

    let _ = std::fs::remove_dir_all(&dir);
}

trait PlayerTestSave {
    fn clone_test_nbt(&self, dir: &std::path::Path) -> crate::playerdata::PlayerData;
}

impl PlayerTestSave for crate::game::player::Player {
    fn clone_test_nbt(&self, dir: &std::path::Path) -> crate::playerdata::PlayerData {
        let dir_s = dir.to_string_lossy().into_owned();
        crate::game::playerdata::save_player(&dir_s, self, 0.0, (0, 0.0, 0), &[], true);
        crate::playerdata::read(&dir_s, self.uuid).expect("saved playerdata readable")
    }
}

fn decode_single_frame(f: &[u8]) -> Vec<(i32, Vec<u8>)> {
    let mut out = Vec::new();
    let mut dec = rine_protocol::frame::FrameDecoder::default();
    dec.set_compression(crate::out::THRESHOLD.load(Ordering::Relaxed));
    dec.feed(f);
    while let Ok(Some(payload)) = dec.next() {
        let mut pr = Reader::new(&payload);
        let Ok(id) = pr.varint() else { continue };
        out.push((id, payload[payload.len() - pr.remaining()..].to_vec()));
    }
    out
}

fn drain_raw_packets(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Out>) -> Vec<(i32, Vec<u8>)> {
    let mut out = Vec::new();
    while let Ok(msg) = rx.try_recv() {
        let frames = match msg {
            Out::Batch(v) => v,
            Out::Close => continue,
        };
        for f in frames {
            out.extend(decode_single_frame(&f));
        }
    }
    out
}

#[test]
fn dim_meta_hashed_seed_matches_vanilla_sha256() {
    rine_data::init();
    // Vanilla `BiomeManager.obfuscateSeed(1592598566)` = `Hashing.sha256().hashLong(seed).asLong()`.
    assert_eq!(DimMeta::new(1592598566).hashed_seed, -4372399098431425435);
    assert_eq!(DimMeta::new(0).hashed_seed, rine_worldgen::overworld::biome::obfuscate_seed(0));
}

#[test]
fn login_and_respawn_encode_hardcore_rules_prev_gamemode_and_last_death() {
    rine_data::init();
    let meta = DimMeta::new(99);
    let flags = LoginFlags {
        is_hardcore: true,
        reduced_debug_info: true,
        show_death_screen: false,
        do_limited_crafting: true,
        enforces_secure_chat: false,
        spawn: SpawnInfoFlags {
            previous_gamemode: Some(1),
            is_debug: false,
            is_flat: false,
            last_death_location: Some((DimensionId::Nether, BlockPos::new(12, 64, -7))),
        },
    };
    let mut body = BytesMut::new();
    write_login_body_with(&mut body, &meta, 9, DimensionId::Overworld, 20, 8, 8, 0, 5, true, flags);
    let mut r = Reader::new(&body);
    assert_eq!(r.i32().unwrap(), 9);
    assert!(r.bool().unwrap()); // isHardcore
    let n = r.varint().unwrap();
    for _ in 0..n {
        let _ = r.string(256).unwrap();
    }
    assert_eq!(r.varint().unwrap(), 20);
    assert_eq!(r.varint().unwrap(), 8);
    assert_eq!(r.varint().unwrap(), 8);
    assert!(r.bool().unwrap()); // reducedDebugInfo
    assert!(!r.bool().unwrap()); // showDeathScreen (!immediate_respawn)
    assert!(r.bool().unwrap()); // doLimitedCrafting
    assert_eq!(r.varint().unwrap(), meta.dim_type_id(DimensionId::Overworld) as i32);
    assert_eq!(r.string(256).unwrap(), "minecraft:overworld");
    assert_eq!(r.i64().unwrap(), meta.hashed_seed);
    assert_eq!(r.varint().unwrap(), 0); // gamemode
    assert_eq!(r.varint().unwrap(), 2); // previousGameType: Some(1) -> 1 + 1
    assert!(!r.bool().unwrap()); // isDebug
    assert!(!r.bool().unwrap()); // isFlat
    assert!(r.bool().unwrap()); // lastDeathLocation: Some
    assert_eq!(r.string(256).unwrap(), "minecraft:the_nether");
    assert_eq!(r.block_pos().unwrap(), BlockPos::new(12, 64, -7));
    assert_eq!(r.varint().unwrap(), 5);
    assert_eq!(r.varint().unwrap(), DimensionId::Overworld.sea_level());
    assert!(r.bool().unwrap()); // onlineMode
    assert!(!r.bool().unwrap()); // enforcesSecureChat
    assert_eq!(r.remaining(), 0);

    let rp = respawn_packet_with(&meta, DimensionId::End, 3, 0, KEEP_ALL_DATA, flags.spawn);
    let mut rr = Reader::new(&rp);
    assert_eq!(rr.varint().unwrap(), rine_protocol::ids::play::C_RESPAWN);
    let _ = rr.varint().unwrap();
    assert_eq!(rr.string(256).unwrap(), "minecraft:the_end");
    assert_eq!(rr.i64().unwrap(), meta.hashed_seed);
    assert_eq!(rr.varint().unwrap(), 3);
    assert_eq!(rr.varint().unwrap(), 2); // previousGameType: Some(1)
    assert!(!rr.bool().unwrap());
    assert!(!rr.bool().unwrap());
    assert!(rr.bool().unwrap());
    assert_eq!(rr.string(256).unwrap(), "minecraft:the_nether");
    assert_eq!(rr.block_pos().unwrap(), BlockPos::new(12, 64, -7));
    assert_eq!(rr.varint().unwrap(), 0);
    assert_eq!(rr.varint().unwrap(), DimensionId::End.sea_level());
    assert_eq!(rr.i8().unwrap(), KEEP_ALL_DATA as i8);
    assert_eq!(rr.remaining(), 0);
}

#[test]
fn nether_and_end_idle_chunks_unload_and_per_dim_forceload() {
    let (mut g, _slot, _rx, dir) = test_game("unload_forceload");
    let t0 = g.tick;
    for cx in 0..10 {
        for cz in 0..5 {
            g.dim_world_mut(DimensionId::Nether).ensure_chunk(ChunkPos::new(cx, cz), t0);
            g.dim_world_mut(DimensionId::End).ensure_chunk(ChunkPos::new(cx, cz), t0);
        }
    }
    assert_eq!(g.dim_world(DimensionId::Nether).chunks.len(), 50);
    assert_eq!(g.dim_world(DimensionId::End).chunks.len(), 50);

    // Forceload chunk (0, 0) in Nether only; Overworld must not show it.
    let src = Source::console(&g);
    assert!(run_cmd(&mut g, src, "execute in minecraft:the_nether run forceload add 0 0"));
    assert!(crate::game::cmd::commands::world::is_forced_in(&g, DimensionId::Nether, ChunkPos::new(0, 0)));
    assert!(!crate::game::cmd::commands::world::is_forced_in(&g, DimensionId::Overworld, ChunkPos::new(0, 0)));
    let src_n = Source::console(&g).with_dim(DimensionId::Nether.key());
    assert!(run_cmd(&mut g, src_n, "forceload query 0 0"));
    let src_ow = Source::console(&g).with_dim(DimensionId::Overworld.key());
    assert!(!run_cmd(&mut g, src_ow, "forceload query 0 0"));

    // Advance past 600-tick idle threshold and unload extra worlds.
    // Vanilla `FORCED` ticket is level 31 (EntityTicking), propagating 32 (BlockTicking) at ring 1
    // and 33 (Full) at ring 2, keeping (0..=2, 0..=2) = 9 chunks loaded in the [0..10)x[0..5) grid.
    g.tick = t0 + 700;
    unload_extra_worlds(&mut g);
    assert_eq!(g.dim_world(DimensionId::Nether).chunks.len(), 9, "forced chunk + 2-ring Vanilla ticket halo should remain");
    assert_eq!(g.dim_world_mut(DimensionId::Nether).full_chunk_status(ChunkPos::new(0, 0)), rine_world::FullChunkStatus::EntityTicking);
    assert_eq!(g.dim_world_mut(DimensionId::Nether).full_chunk_status(ChunkPos::new(1, 0)), rine_world::FullChunkStatus::BlockTicking);
    assert_eq!(g.dim_world_mut(DimensionId::Nether).full_chunk_status(ChunkPos::new(2, 0)), rine_world::FullChunkStatus::Full);
    assert!(!g.dim_world(DimensionId::Nether).chunks.contains_key(&ChunkPos::new(3, 0)));
    assert_eq!(g.dim_world(DimensionId::End).chunks.len(), 0, "all idle End chunks must unload");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn weather_ids_dimension_filter_and_vanilla_ranges() {
    use crate::game::cmd::commands::world as wcmd;
    let (mut g, slot, mut rx, dir) = test_game("weather_parity");
    let _ = drain_raw_packets(&mut rx);

    // 1. Default weather timers start at 0 (like Vanilla WeatherData) and sample within ServerLevel ranges.
    let mut def = wcmd::Weather::default();
    assert_eq!((def.rain, def.thunder), (0, 0));
    for _ in 0..32 {
        let rd = def.sample_range(wcmd::RAIN_DELAY);
        assert!((12_000..=180_000).contains(&rd));
        let ru = def.sample_range(wcmd::RAIN_DURATION);
        assert!((12_000..=24_000).contains(&ru));
        let td = def.sample_range(wcmd::THUNDER_DELAY);
        assert!((12_000..=180_000).contains(&td));
        let tu = def.sample_range(wcmd::THUNDER_DURATION);
        assert!((3_600..=15_600).contains(&tu));
    }

    // 2. sync_weather_to sends START_RAINING (1) when raining, STOP_RAINING (2) when clear.
    g.cs.world.weather.raining = true;
    g.cs.world.weather.rain_level = 1.0;
    wcmd::sync_weather_to(&mut g, slot);
    g.players[slot].as_mut().unwrap().flush();
    let pkts = drain_raw_packets(&mut rx);
    assert!(
        pkts.iter().any(|(id, body)| *id == rine_protocol::ids::play::C_GAME_EVENT && body.first() == Some(&1)),
        "sync_weather_to(raining=true) must send START_RAINING (1)"
    );

    g.cs.world.weather.raining = false;
    g.cs.world.weather.rain_level = 0.0;
    wcmd::sync_weather_to(&mut g, slot);
    g.players[slot].as_mut().unwrap().flush();
    let pkts = drain_raw_packets(&mut rx);
    assert!(
        pkts.iter().any(|(id, body)| *id == rine_protocol::ids::play::C_GAME_EVENT && body.first() == Some(&2)),
        "sync_weather_to(raining=false) must send STOP_RAINING (2)"
    );

    // 3. Moving to Nether sends STOP_RAINING (2), and /weather rain + tick sends NO weather packets to Nether player.
    change_dimension(&mut g, slot, DimensionId::Nether, [0.5, 65.0, 0.5], 0.0, 0.0, KEEP_ALL_DATA, false, false);
    g.players[slot].as_mut().unwrap().flush();
    let dim_pkts = drain_raw_packets(&mut rx);
    assert!(
        dim_pkts.iter().any(|(id, body)| *id == rine_protocol::ids::play::C_GAME_EVENT && body.first() == Some(&2)),
        "entering Nether must send STOP_RAINING (2)"
    );

    let src = Source::console(&g);
    assert!(run_cmd(&mut g, src, "weather rain 200"));
    g.do_tick();
    let nether_pkts = drain_raw_packets(&mut rx);
    let weather_events: Vec<u8> = nether_pkts
        .iter()
        .filter(|(id, _)| *id == rine_protocol::ids::play::C_GAME_EVENT)
        .filter_map(|(_, b)| b.first().copied())
        .filter(|ev| matches!(ev, 1 | 2 | 7 | 8))
        .collect();
    assert!(weather_events.is_empty(), "Nether player must not receive weather C_GAME_EVENTs: {weather_events:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn time_of_clock_supports_the_end_and_rejects_invalid_timelines() {
    let (mut g, _slot, _rx, dir) = test_game("time_clocks");
    let ow_before = g.day_time;
    let src = Source::console(&g);
    assert!(run_cmd(&mut g, src, "time of minecraft:the_end query time"));
    let src = Source::console(&g);
    assert!(run_cmd(&mut g, src, "time of minecraft:the_end set 500"));
    let src = Source::console(&g);
    assert!(run_cmd(&mut g, src, "time of minecraft:the_end add 250"));
    assert_eq!(g.day_time, ow_before, "Overworld clock must be unaffected by minecraft:the_end");
    assert_eq!(crate::game::cmd::commands::world::dim_clock_state(&g, DimensionId::End).0, 750);

    // Wrong timeline for End clock must fail.
    let src = Source::console(&g);
    assert!(!run_cmd(&mut g, src, "time of minecraft:the_end query minecraft:day"));
    // Nether has no default clock.
    let src_n = Source::console(&g).with_dim(DimensionId::Nether.key());
    assert!(!run_cmd(&mut g, src_n, "time query time"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn config_difficulty_locked_hardcore_and_peaceful_mob_despawn() {
    use crate::game::cmd::commands::world as wcmd;
    let (mut g, slot, _rx, dir) = test_game("diff_hardcore");
    // Config::default().difficulty is "easy" -> new world starts on Easy (1).
    assert_eq!(wcmd::difficulty(&g), 1);

    // Locked difficulty blocks non-ignore_lock changes and sets locked bit in C_CHANGE_DIFFICULTY.
    wcmd::set_difficulty_locked(&mut g, true);
    assert!(!wcmd::set_difficulty(&mut g, 3, false));
    let df = wcmd::difficulty_frame(&g);
    let pkts = decode_single_frame(&df);
    assert_eq!(pkts.len(), 1);
    assert_eq!(pkts[0].0, rine_protocol::ids::play::C_CHANGE_DIFFICULTY);
    let mut pr = Reader::new(&pkts[0].1);
    assert_eq!(pr.varint().unwrap(), 1);
    assert!(pr.bool().unwrap(), "locked bit must be true");

    // Peaceful immediately despawns hostile mobs while keeping passive mobs.
    wcmd::set_difficulty_locked(&mut g, false);
    wcmd::set_difficulty(&mut g, 2, true);
    let zombie_ty = rine_data::get().entities.id("zombie").unwrap() as u16;
    let pig_ty = rine_data::get().entities.id("pig").unwrap() as u16;
    let zeid = crate::game::entity::spawn_mob(&mut g, zombie_ty, [0.5, 70.0, 0.5]);
    let peid = crate::game::entity::spawn_mob(&mut g, pig_ty, [2.5, 70.0, 0.5]);
    let src = Source::console(&g);
    assert!(run_cmd(&mut g, src, "difficulty peaceful"));
    assert!(g.entities.list[g.entities.slot_of(zeid).unwrap()].removed, "zombie must despawn on peaceful");
    assert!(!g.entities.list[g.entities.slot_of(peid).unwrap()].removed, "pig must survive peaceful");

    // Hardcore forces Hard (3), rejects /difficulty changes, and turns dead player into Spectator on respawn.
    g.cs.world.hardcore = true;
    assert_eq!(wcmd::difficulty(&g), 3);
    let src = Source::console(&g);
    assert!(!run_cmd(&mut g, src, "difficulty easy"));
    g.players[slot].as_mut().unwrap().dead = true;
    g.players[slot].as_mut().unwrap().gamemode = 0;
    let respawn_req = rine_protocol::frame::packet(rine_protocol::ids::play::S_CLIENT_COMMAND, |b| {
        b.w_varint(0);
    });
    // Send S_CLIENT_COMMAND(PERFORM_RESPAWN) through inbound pipeline via a fresh channel test helper.
    let (in_tx, in_rx) = crossbeam_channel::unbounded();
    g.players[slot].as_mut().unwrap().inbound = in_rx;
    let _ = in_tx.send(respawn_req);
    crate::game::handle::process_inbound(&mut g, slot);
    let p = g.players[slot].as_ref().unwrap();
    assert!(!p.dead);
    assert_eq!(p.gamemode, 3, "Hardcore death respawn must switch player to Spectator");
    assert!(p.flying, "Spectator must be flying");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn end_gateway_linear_step_and_end_credits_return_flow() {
    let (mut g, slot, mut rx, dir) = test_game("gateway_credits");
    // 1. End Gateway from main island projects linearly to ~1024 blocks (not quadratic >2000) and places return gateway.
    let dst = portal::resolve_gateway_destination(&mut g, DimensionId::End, BlockPos::new(96, 75, 0));
    let dist = dst[0].hypot(dst[2]);
    assert!((760.0..=1320.0).contains(&dist), "End gateway exit distance {dist} must be near 1024, not quadratic");
    // Return gateway structure must exist within 16 blocks of landing.
    let (bx, by, bz) = (dst[0].floor() as i32, dst[1].floor() as i32, dst[2].floor() as i32);
    let mut found_gw = false;
    for dx in -10..=10 {
        for dy in -15..=15 {
            for dz in -10..=10 {
                if portal::is_end_gateway(g.dim_world(DimensionId::End).get_block(bx + dx, by + dy, bz + dz)) {
                    found_gw = true;
                }
            }
        }
    }
    assert!(found_gw, "return End Gateway structure must be placed near outer island exit");

    // 2. First time entering End exit portal sends WIN_GAME (4, 0.0) and awaits PERFORM_RESPAWN.
    let b = &rine_data::get().blocks;
    let tick = g.tick;
    g.dim_world_mut(DimensionId::End).ensure_chunk(ChunkPos::new(0, 0), tick);
    change_dimension(&mut g, slot, DimensionId::End, [10.5, 64.0, 10.5], 0.0, 0.0, KEEP_ALL_DATA, false, false);
    g.dim_world_mut(DimensionId::End).set_block(BlockPos::new(10, 64, 10), b.default_state("minecraft:end_portal"));
    g.players[slot].as_mut().unwrap().portal_cooldown = 0;
    g.players[slot].as_mut().unwrap().seen_credits = false;
    g.players[slot].as_mut().unwrap().flush();
    let _ = drain_raw_packets(&mut rx);

    portal::tick(&mut g);
    g.players[slot].as_mut().unwrap().flush();
    let pkts = drain_raw_packets(&mut rx);
    assert!(
        pkts.iter().any(|(id, body)| *id == rine_protocol::ids::play::C_GAME_EVENT && body.first() == Some(&4)),
        "first End exit must send C_GAME_EVENT WIN_GAME (4)"
    );
    let p = g.players[slot].as_ref().unwrap();
    assert!(p.won_game && p.seen_credits);
    assert_eq!(p.dim, DimensionId::End, "player stays in End until PERFORM_RESPAWN after credits");

    // Client sends PERFORM_RESPAWN -> returns to Overworld with won_game = false.
    let (in_tx, in_rx) = crossbeam_channel::unbounded();
    g.players[slot].as_mut().unwrap().inbound = in_rx;
    let _ = in_tx.send(rine_protocol::frame::packet(rine_protocol::ids::play::S_CLIENT_COMMAND, |bw| bw.w_varint(0)));
    crate::game::handle::process_inbound(&mut g, slot);
    let p = g.players[slot].as_ref().unwrap();
    assert!(!p.won_game);
    assert_eq!(p.dim, DimensionId::Overworld);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn locate_structure_in_nether_and_end_and_ensure_chunk_light_incomplete() {
    let (mut g, _slot, _rx, dir) = test_game_opts("locate_light", true, true);
    assert!(
        g.dim_world(DimensionId::Nether).locate_structure_2d([0.0, 64.0, 0.0], "minecraft:fortress").is_some(),
        "Nether locate_structure_2d must find minecraft:fortress"
    );
    assert!(
        g.dim_world(DimensionId::End).locate_structure_2d([0.0, 64.0, 0.0], "minecraft:end_city").is_some(),
        "End locate_structure_2d must find minecraft:end_city"
    );

    // World::ensure_chunk on a fresh chunk must NOT mark light_complete=true before 3x3 cross-chunk lighting.
    let cp = ChunkPos::new(12, 12);
    let tick = g.tick;
    g.dim_world_mut(DimensionId::Nether).ensure_chunk(cp, tick);
    let slot = g.dim_world(DimensionId::Nether).chunks.get(&cp).expect("chunk ensured");
    assert!(!slot.chunk.light_complete, "ensure_chunk must leave light_complete=false until 3x3 halo lighting completes");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn no_unsolicited_tab_list_and_tick_step_sprint_rate_parity() {
    use crate::game::cmd::commands::world as wcmd;
    let (mut g, slot, mut rx, dir) = test_game("tick_tablist");
    let _ = drain_raw_packets(&mut rx);

    // 1. Periodic second() at tick % 100 must NOT emit non-vanilla C_TAB_LIST.
    g.tick = 100;
    g.second();
    g.flush_players(true);
    let pkts = drain_raw_packets(&mut rx);
    assert!(
        !pkts.iter().any(|(id, _)| *id == rine_protocol::ids::play::C_TAB_LIST),
        "server must not broadcast non-vanilla C_TAB_LIST periodically"
    );

    // 2. /tick freeze -> /tick step 10 broadcasts C_TICKING_STEP(10); step stop broadcasts C_TICKING_STEP(0).
    let src = Source::console(&g);
    assert!(run_cmd(&mut g, src, "tick freeze"));
    g.flush_players(true);
    let _ = drain_raw_packets(&mut rx);
    let src = Source::console(&g);
    assert!(run_cmd(&mut g, src, "tick step 10"));
    g.flush_players(true);
    let pkts = drain_raw_packets(&mut rx);
    let step_vals: Vec<i32> = pkts
        .iter()
        .filter(|(id, _)| *id == rine_protocol::ids::play::C_TICKING_STEP)
        .filter_map(|(_, b)| Reader::new(b).varint().ok())
        .collect();
    assert_eq!(step_vals, vec![10]);

    let src = Source::console(&g);
    assert!(run_cmd(&mut g, src, "tick step stop"));
    g.flush_players(true);
    let pkts = drain_raw_packets(&mut rx);
    let stop_vals: Vec<i32> = pkts
        .iter()
        .filter(|(id, _)| *id == rine_protocol::ids::play::C_TICKING_STEP)
        .filter_map(|(_, b)| Reader::new(b).varint().ok())
        .collect();
    assert_eq!(stop_vals, vec![0]);

    // 3. /tick sprint 5 while frozen: tick_interval == ZERO, unfreezes during sprint, emits report & restores frozen!
    assert!(g.cs.world.tick.frozen);
    let src = Source::console(&g);
    assert!(run_cmd(&mut g, src, "tick sprint 5"));
    assert_eq!(wcmd::tick_interval(&g), std::time::Duration::ZERO);
    assert!(!g.cs.world.tick.frozen);
    for _ in 0..5 {
        g.do_tick();
    }
    assert!(g.cs.world.tick.frozen, "previousIsFrozen must be restored after sprint finishes");
    assert!(g.cs.world.tick.last_sprint_report.is_some(), "sprint report must be generated");

    // 4. /tick rate 40 updates target_tick_rate cleanly above 20.
    let src = Source::console(&g);
    assert!(run_cmd(&mut g, src, "tick rate 40"));
    assert!((wcmd::target_tick_rate(&g) - 40.0).abs() < 1e-4);

    let _ = slot;
    let _ = std::fs::remove_dir_all(&dir);
}

fn send_c2s(tx: &crossbeam_channel::Sender<bytes::BytesMut>, id: i32, f: impl FnOnce(&mut bytes::BytesMut)) {
    let mut buf = bytes::BytesMut::new();
    buf.w_varint(id);
    f(&mut buf);
    let _ = tx.send(buf);
}

fn add_player(
    g: &mut Game,
    name: &str,
    dim: DimensionId,
    pos: [f64; 3],
) -> (usize, tokio::sync::mpsc::UnboundedReceiver<Out>, crossbeam_channel::Sender<bytes::BytesMut>) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
    let (in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
    let uuid = offline_uuid(name);
    let _ = g.shared.new_players.send(NewPlayer {
        uuid,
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
    g.do_tick();
    let slot = g.players.iter().flatten().find(|p| p.uuid == uuid).expect("added player").slot;
    if let Some(p) = g.player(slot) {
        p.dim = dim;
        p.pos = pos;
        p.sent_pos = pos;
    }
    (slot, rx, in_tx)
}

#[test]
fn marker_entities_never_sent_to_clients() {
    let (mut g, _, _, dir) = test_game("marker_untracked");
    let (slot, mut rx, _in_tx) = add_player(&mut g, "MarkerViewer", DimensionId::Overworld, [8.5, 64.0, 8.5]);
    let cp = ChunkPos::new(0, 0);
    g.world.ensure_chunk(cp, 0);
    g.player(slot).unwrap().loaded.insert(cp);
    g.flush_players(true);
    let _ = drain_raw_packets(&mut rx);

    let marker_ty = rine_data::get()
        .registries
        .id("minecraft:entity_type", "minecraft:marker")
        .expect("marker entity_type") as u16;
    let pig_ty = rine_data::get()
        .registries
        .id("minecraft:entity_type", "minecraft:pig")
        .expect("pig entity_type") as u16;
    let marker_eid = g.alloc_eid();
    let pig_eid = g.alloc_eid();
    let mut m_ent = crate::game::entity::Ent::new(marker_eid, uuid::Uuid::new_v4(), marker_ty, crate::game::entity::Kind::Other { living: false }, [8.5, 64.0, 8.5], [0.0; 3]);
    m_ent.dim = DimensionId::Overworld;
    g.entities.spawn(m_ent);
    let mut p_ent = crate::game::entity::Ent::new(pig_eid, uuid::Uuid::new_v4(), pig_ty, crate::game::entity::Kind::Other { living: true }, [8.5, 64.0, 8.5], [0.0; 3]);
    p_ent.dim = DimensionId::Overworld;
    g.entities.spawn(p_ent);

    crate::game::track::spawn_fresh(&mut g);
    g.tick = 10;
    crate::game::track::tick(&mut g);
    g.flush_players(true);

    let p = g.players[slot].as_ref().unwrap();
    assert!(!p.tracked.contains(&marker_eid), "marker entity must never be tracked");
    assert!(p.tracked.contains(&pig_eid), "normal entity must be tracked");
    let pkts = drain_raw_packets(&mut rx);
    let added_eids: Vec<i32> = pkts
        .iter()
        .filter(|(id, _)| *id == rine_protocol::ids::play::C_ADD_ENTITY)
        .filter_map(|(_, b)| Reader::new(b).varint().ok())
        .collect();
    assert!(!added_eids.contains(&marker_eid), "C_ADD_ENTITY must never be sent for marker");
    assert!(added_eids.contains(&pig_eid));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn multidim_data_place_playsound_and_defaultgamemode_force() {
    let (mut g, _, _, dir) = test_game("multidim_cmds");
    let (s_ow, mut rx_ow, _tx_ow) = add_player(&mut g, "OwPlayer", DimensionId::Overworld, [8.5, 64.0, 8.5]);
    let (s_ne, mut rx_ne, _tx_ne) = add_player(&mut g, "NePlayer", DimensionId::Nether, [8.5, 64.0, 8.5]);
    let cp = ChunkPos::new(0, 0);
    g.world.ensure_chunk(cp, 0);
    g.extra_worlds[0].ensure_chunk(cp, 0);
    g.world.add_viewer(cp, s_ow);
    g.extra_worlds[0].add_viewer(cp, s_ne);
    g.flush_players(true);
    let _ = drain_raw_packets(&mut rx_ow);
    let _ = drain_raw_packets(&mut rx_ne);

    // 1. /data block in Nether reads/writes Nether block entity, NOT Overworld.
    let chest_st = rine_data::get().blocks.default_state("minecraft:chest");
    let chest_be_ty = crate::game::blockent::type_of_block(rine_data::get().blocks.block_of(chest_st).id).unwrap();
    g.extra_worlds[0].set_block(BlockPos::new(4, 64, 4), chest_st);
    {
        let bes = &mut g.extra_worlds[0].chunks.get_mut(&cp).unwrap().chunk.block_entities;
        bes.retain(|b| !(b.x == 4 && b.y == 64 && b.z == 4));
        bes.push(rine_world::chunk::BlockEntity {
            x: 4,
            y: 64,
            z: 4,
            type_id: chest_be_ty,
            nbt: Some(rine_protocol::nbt::Tag::compound().with("CustomName", rine_protocol::nbt::Tag::String("NetherChest".into()))),
        });
    }
    assert!(crate::game::cmd::commands::data::block_entity_nbt(&g, [4, 64, 4]).is_none());
    let ne_nbt = crate::game::cmd::commands::data::block_entity_nbt_in(&g, DimensionId::Nether, [4, 64, 4]).expect("nether chest nbt");
    assert_eq!(ne_nbt.get_str("CustomName"), Some("NetherChest"));
    let src = Source::console(&g);
    assert!(run_cmd(&mut g, src, "execute in minecraft:the_nether run data merge block 4 64 4 {Lock:\"key1\"}"));
    let ne_nbt2 = crate::game::cmd::commands::data::block_entity_nbt_in(&g, DimensionId::Nether, [4, 64, 4]).unwrap();
    assert_eq!(ne_nbt2.get_str("Lock"), Some("key1"));
    g.flush_players(true);
    let ow_pkts = drain_raw_packets(&mut rx_ow);
    let ne_pkts = drain_raw_packets(&mut rx_ne);
    assert!(!ow_pkts.iter().any(|(id, _)| *id == rine_protocol::ids::play::C_BLOCK_ENTITY_DATA));
    assert!(ne_pkts.iter().any(|(id, _)| *id == rine_protocol::ids::play::C_BLOCK_ENTITY_DATA));

    // 2. /playsound filters listeners by source dimension.
    let src = Source::console(&g);
    assert!(run_cmd(&mut g, src, "execute in minecraft:the_nether run playsound minecraft:entity.experience_orb.pickup master @a 8 64 8"));
    g.flush_players(true);
    let ow_pkts = drain_raw_packets(&mut rx_ow);
    let ne_pkts = drain_raw_packets(&mut rx_ne);
    assert!(!ow_pkts.iter().any(|(id, _)| *id == rine_protocol::ids::play::C_SOUND), "overworld player must not hear nether playsound");
    assert!(ne_pkts.iter().any(|(id, _)| *id == rine_protocol::ids::play::C_SOUND), "nether player must hear nether playsound");

    // 3. /place feature in Nether places in Nether, NOT Overworld.
    for cx in -1..=1 {
        for cz in -1..=1 {
            g.extra_worlds[0].ensure_chunk(ChunkPos::new(cx, cz), 0);
        }
    }
    let air = rine_data::get().blocks.default_state("minecraft:air");
    let ow_before = g.world.get_block(0, 70, 0);
    g.extra_worlds[0].set_block(BlockPos::new(0, 70, 0), air);
    let src = Source::console(&g);
    assert!(run_cmd(&mut g, src, "execute in minecraft:the_nether run place feature minecraft:end_platform 0 70 0"));
    assert_eq!(g.world.get_block(0, 70, 0), ow_before, "Overworld must be untouched by Nether /place");
    let obsidian = rine_data::get().blocks.default_state("minecraft:obsidian");
    assert_eq!(g.extra_worlds[0].get_block(0, 69, 0), obsidian, "Nether must receive placed feature blocks");

    // 4. /defaultgamemode enforces mode on online players when config.force_gamemode == true.
    let mut cfg = crate::config::Config::default();
    cfg.force_gamemode = true;
    cfg.vanilla_vegetation = false;
    cfg.generate_structures = false;
    cfg.view_distance = 2;
    let dir2 = std::env::temp_dir().join(format!("rine-forcegm-{}", uuid::Uuid::new_v4()));
    cfg.world_dir = dir2.to_string_lossy().into_owned();
    cfg.plugins_dir = dir2.join("plugins").to_string_lossy().into_owned();
    let (new_tx, new_rx) = crossbeam_channel::unbounded();
    let (wake_tx, wake_rx) = crossbeam_channel::bounded(1);
    let shared = Arc::new(Shared {
        config: cfg,
        online: AtomicUsize::new(0),
        new_players: new_tx,
        wake: wake_tx,
        config_frames: Vec::new(),
    });
    let mut g2 = Game::new(shared, new_rx, wake_rx, Arc::new(AtomicBool::new(true)));
    let (s2, _rx2, _tx2) = add_player(&mut g2, "ForcedUser", DimensionId::Overworld, [0.5, 64.0, 0.5]);
    assert_eq!(g2.players[s2].as_ref().unwrap().gamemode, 0);
    let src2 = Source::console(&g2);
    assert!(run_cmd(&mut g2, src2, "defaultgamemode creative"));
    assert_eq!(g2.players[s2].as_ref().unwrap().gamemode, 1);
    assert_eq!(g2.players[s2].as_ref().unwrap().previous_gamemode, Some(0));

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);
}

#[test]
fn handle_spectator_abilities_sprint_tp_loaded_diff_rules_tagquery_and_chat() {
    use rine_protocol::ids::play::*;
    use rine_protocol::text::Text;
    let (mut g, _, _, dir) = test_game("handle_batch2");
    let (s_a, mut rx_a, tx_a) = add_player(&mut g, "Alice", DimensionId::Overworld, [0.5, 64.0, 0.5]);
    let (s_b, mut rx_b, tx_b) = add_player(&mut g, "Bob", DimensionId::Nether, [12.5, 70.0, -8.5]);
    g.ops.push("Alice".into());
    g.player(s_a).unwrap().op = true;
    g.flush_players(true);
    let _ = drain_raw_packets(&mut rx_a);
    let _ = drain_raw_packets(&mut rx_b);

    // 1. S_PLAYER_ABILITIES(0) in Spectator keeps flying == true and resends abilities.
    {
        let p = g.player(s_a).unwrap();
        p.gamemode = 3;
        p.sync_abilities_to_gamemode();
    }
    send_c2s(&tx_a, S_PLAYER_ABILITIES, |b| b.w_u8(0));
    crate::game::handle::process_inbound(&mut g, s_a);
    g.flush_players(true);
    assert!(g.players[s_a].as_ref().unwrap().flying, "Spectator must stay flying");
    let pkts = drain_raw_packets(&mut rx_a);
    assert!(pkts.iter().any(|(id, body)| *id == C_PLAYER_ABILITIES && (body[0] & 0x02) != 0));

    // 2. S_TELEPORT_TO_ENTITY cross-dimension teleport in Spectator.
    let bob_uuid = g.players[s_b].as_ref().unwrap().uuid;
    send_c2s(&tx_a, S_TELEPORT_TO_ENTITY, |b| b.w_uuid(bob_uuid));
    crate::game::handle::process_inbound(&mut g, s_a);
    assert_eq!(g.players[s_a].as_ref().unwrap().dim, DimensionId::Nether);
    assert!((g.players[s_a].as_ref().unwrap().pos[0] - 12.5).abs() < 1e-6);

    // 3. S_PLAYER_COMMAND sprint validation (food <= 6 rejected, blindness rejected, valid toggles attr mod).
    {
        let p = g.player(s_a).unwrap();
        p.gamemode = 0;
        p.sync_abilities_to_gamemode();
        p.food = 6;
    }
    let a_eid = g.players[s_a].as_ref().unwrap().eid;
    send_c2s(&tx_a, S_PLAYER_COMMAND, |b| {
        b.w_varint(a_eid);
        b.w_varint(1); // START_SPRINTING
        b.w_varint(0);
    });
    crate::game::handle::process_inbound(&mut g, s_a);
    assert!(!g.players[s_a].as_ref().unwrap().sprinting, "food <= 6 must reject sprinting");

    g.player(s_a).unwrap().food = 20;
    crate::game::cmd::commands::effect::add_effect(
        &mut g,
        a_eid,
        crate::game::cmd::commands::effect::Effect::new("minecraft:blindness", 200, 0, false, true, true),
    );
    send_c2s(&tx_a, S_PLAYER_COMMAND, |b| {
        b.w_varint(a_eid);
        b.w_varint(1);
        b.w_varint(0);
    });
    crate::game::handle::process_inbound(&mut g, s_a);
    assert!(!g.players[s_a].as_ref().unwrap().sprinting, "blindness must reject sprinting");

    crate::game::cmd::commands::effect::remove_all(&mut g, a_eid);
    let base_speed = g.cs.effect.attr_value(a_eid, crate::game::cmd::commands::effect::ATTR_MOVEMENT_SPEED);
    send_c2s(&tx_a, S_PLAYER_COMMAND, |b| {
        b.w_varint(a_eid);
        b.w_varint(1);
        b.w_varint(0);
    });
    crate::game::handle::process_inbound(&mut g, s_a);
    assert!(g.players[s_a].as_ref().unwrap().sprinting);
    let sprint_speed = g.cs.effect.attr_value(a_eid, crate::game::cmd::commands::effect::ATTR_MOVEMENT_SPEED);
    assert!((sprint_speed - base_speed * 1.3).abs() < 1e-6, "sprinting must apply +30% speed modifier");

    send_c2s(&tx_a, S_PLAYER_COMMAND, |b| {
        b.w_varint(a_eid);
        b.w_varint(2); // STOP_SPRINTING
        b.w_varint(0);
    });
    crate::game::handle::process_inbound(&mut g, s_a);
    assert!(!g.players[s_a].as_ref().unwrap().sprinting);
    let after_speed = g.cs.effect.attr_value(a_eid, crate::game::cmd::commands::effect::ATTR_MOVEMENT_SPEED);
    assert!((after_speed - base_speed).abs() < 1e-6);

    // 4. S_PLAYER_LOADED, S_CLIENT_TICK_END, S_PONG.
    assert!(!g.players[s_a].as_ref().unwrap().client_loaded);
    send_c2s(&tx_a, S_PLAYER_LOADED, |_| {});
    g.player(s_a).unwrap().vel = [1.0, 0.0, 0.0];
    send_c2s(&tx_a, S_CLIENT_TICK_END, |_| {});
    send_c2s(&tx_a, S_PONG, |b| b.w_i32(77));
    crate::game::handle::process_inbound(&mut g, s_a);
    assert!(g.players[s_a].as_ref().unwrap().client_loaded);
    assert_eq!(g.players[s_a].as_ref().unwrap().vel, [0.0; 3]);
    assert!(g.players[s_a].as_ref().unwrap().kick.is_none());

    // 5. S_CHANGE_DIFFICULTY (`Difficulty.STREAM_CODEC` = VarInt) & S_LOCK_DIFFICULTY.
    send_c2s(&tx_a, S_CHANGE_DIFFICULTY, |b| b.w_varint(3)); // Hard
    send_c2s(&tx_a, S_LOCK_DIFFICULTY, |b| b.w_bool(true));
    send_c2s(&tx_a, S_CHANGE_DIFFICULTY, |b| b.w_varint(1)); // blocked by lock
    crate::game::handle::process_inbound(&mut g, s_a);
    assert_eq!(crate::game::cmd::commands::world::difficulty(&g), 3);
    assert!(g.cs.world.difficulty_locked);

    // 6. S_SET_GAME_RULE & S_CLIENT_COMMAND(REQUEST_GAMERULE_VALUES).
    g.flush_players(true);
    let _ = drain_raw_packets(&mut rx_a);
    send_c2s(&tx_a, S_SET_GAME_RULE, |b| {
        b.w_varint(2);
        b.w_str("minecraft:keep_inventory");
        b.w_str("true");
        b.w_str("minecraft:max_minecart_speed");
        b.w_str("25");
    });
    send_c2s(&tx_a, S_CLIENT_COMMAND, |b| b.w_varint(2));
    crate::game::handle::process_inbound(&mut g, s_a);
    g.flush_players(true);
    assert!(g.rules.bool("keep_inventory"));
    assert_eq!(g.rules.int("max_minecart_speed"), 25);
    let pkts = drain_raw_packets(&mut rx_a);
    assert!(pkts.iter().any(|(id, _)| *id == C_GAME_RULE_VALUES));

    // 7. S_BLOCK_ENTITY_TAG_QUERY & S_ENTITY_TAG_QUERY -> C_TAG_QUERY (non-player strips "id").
    let pig_ty = rine_data::get().entities.id("pig").expect("pig") as u16;
    let a_dim = g.players[s_a].as_ref().unwrap().dim;
    let pig_eid = crate::game::entity::spawn_mob_in(&mut g, a_dim, pig_ty, [10.0, 64.0, 10.0]);
    send_c2s(&tx_a, S_BLOCK_ENTITY_TAG_QUERY, |b| {
        b.w_varint(501);
        b.w_i64(BlockPos::new(0, 64, 0).pack());
    });
    send_c2s(&tx_a, S_ENTITY_TAG_QUERY, |b| {
        b.w_varint(502);
        b.w_varint(pig_eid);
    });
    crate::game::handle::process_inbound(&mut g, s_a);
    g.flush_players(true);
    let pkts = drain_raw_packets(&mut rx_a);
    let mut tag_txs = Vec::new();
    let mut mob_nbt = None;
    for (id, body) in &pkts {
        if *id == C_TAG_QUERY {
            let mut r = Reader::new(body);
            let tx = r.varint().unwrap();
            tag_txs.push(tx);
            if tx == 502 {
                mob_nbt = rine_protocol::nbt::read::read_network(&mut r).unwrap();
            }
        }
    }
    assert_eq!(tag_txs, vec![501, 502]);
    let mob_tag = mob_nbt.expect("mob C_TAG_QUERY must contain NBT");
    assert!(mob_tag.get("id").is_none(), "S_ENTITY_TAG_QUERY must strip 'id' (Vanilla saveWithoutId)");
    assert!(mob_tag.get("Pos").is_some(), "S_ENTITY_TAG_QUERY must keep entity fields like Pos");

    // 8. ClientInfo.chat_mode (FULL / SYSTEM / HIDDEN) and chat_colors.
    g.player(s_a).unwrap().info.chat_mode = 0;
    g.player(s_a).unwrap().info.chat_colors = false;
    g.player(s_b).unwrap().info.chat_mode = 1; // SYSTEM only
    g.flush_players(true);
    let _ = drain_raw_packets(&mut rx_a);
    let _ = drain_raw_packets(&mut rx_b);

    send_c2s(&tx_a, S_CHAT, |b| b.w_str("hello world"));
    crate::game::handle::process_inbound(&mut g, s_a);
    g.flush_players(true);
    let a_chat = drain_raw_packets(&mut rx_a);
    let b_chat = drain_raw_packets(&mut rx_b);
    assert!(a_chat.iter().any(|(id, _)| *id == C_SYSTEM_CHAT), "FULL chat_mode receives player chat");
    assert!(!b_chat.iter().any(|(id, _)| *id == C_SYSTEM_CHAT), "SYSTEM chat_mode must not receive player chat");

    g.broadcast_msg(&Text::plain("server notice").color("red"));
    g.flush_players(true);
    let a_sys = drain_raw_packets(&mut rx_a);
    let b_sys = drain_raw_packets(&mut rx_b);
    assert!(b_sys.iter().any(|(id, _)| *id == C_SYSTEM_CHAT), "SYSTEM chat_mode receives system messages");
    // Verify chat_colors = false stripped color on Alice's packet.
    let (_, a_body) = a_sys.iter().find(|(id, _)| *id == C_SYSTEM_CHAT).unwrap();
    let mut r = Reader::new(a_body);
    let a_tag = rine_protocol::nbt::read::read_network(&mut r).unwrap().unwrap();
    assert_eq!(a_tag, rine_protocol::nbt::Tag::String("server notice".into()));

    g.player(s_b).unwrap().info.chat_mode = 2; // HIDDEN
    g.broadcast_msg(&Text::plain("hidden check"));
    g.flush_players(true);
    let b_hid = drain_raw_packets(&mut rx_b);
    assert!(!b_hid.iter().any(|(id, _)| *id == C_SYSTEM_CHAT), "HIDDEN chat_mode must suppress system messages");
    let _ = tx_b;
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gamerules_spectators_generate_chunks_and_locator_bar() {
    let (mut g, _, _, dir) = test_game("rules_spec_locator");
    let (s_a, mut rx_a, _tx_a) = add_player(&mut g, "SpecA", DimensionId::Overworld, [8.5, 64.0, 8.5]);
    let (s_b, mut rx_b, _tx_b) = add_player(&mut g, "PlayB", DimensionId::Overworld, [8.5, 64.0, 8.5]);
    g.rules.set(crate::game::cmd::rules::IDX_SPECTATORS_GENERATE_CHUNKS, crate::game::cmd::rules::Value::Bool(false));
    {
        let p = g.player(s_a).unwrap();
        p.gamemode = 3;
        p.sync_abilities_to_gamemode();
        p.pos = [5000.5, 64.0, 5000.5];
        p.view = 2;
        p.stream_dirty = true;
    }
    let far_cp = ChunkPos::new(5000 >> 4, 5000 >> 4);
    assert!(!g.world.chunks.contains_key(&far_cp));
    g.stream(s_a);
    assert!(
        !g.world.chunks.contains_key(&far_cp) && !g.world.is_pending(&far_cp),
        "spectator must not trigger chunk generation when spectators_generate_chunks=false"
    );

    // 2. locator_bar gamerule: sends C_WAYPOINT TRACK when true, UNTRACK on toggle to false, 0 while false.
    g.player(s_a).unwrap().gamemode = 0;
    g.player(s_a).unwrap().sync_abilities_to_gamemode();
    g.flush_players(true);
    let _ = drain_raw_packets(&mut rx_a);
    let _ = drain_raw_packets(&mut rx_b);

    g.tick = 20;
    g.second();
    g.flush_players(true);
    let pkts_on = drain_raw_packets(&mut rx_a);
    assert!(
        pkts_on.iter().any(|(id, b)| *id == rine_protocol::ids::play::C_WAYPOINT && Reader::new(b).varint().ok() == Some(0)),
        "locator_bar=true must send C_WAYPOINT TRACK"
    );

    g.rules.set(crate::game::cmd::rules::IDX_LOCATOR_BAR, crate::game::cmd::rules::Value::Bool(false));
    g.second();
    g.flush_players(true);
    let pkts_off = drain_raw_packets(&mut rx_a);
    assert!(
        pkts_off.iter().any(|(id, b)| *id == rine_protocol::ids::play::C_WAYPOINT && Reader::new(b).varint().ok() == Some(1)),
        "toggling locator_bar false must send C_WAYPOINT UNTRACK"
    );

    g.second();
    g.flush_players(true);
    let pkts_after = drain_raw_packets(&mut rx_a);
    assert!(
        !pkts_after.iter().any(|(id, _)| *id == rine_protocol::ids::play::C_WAYPOINT),
        "locator_bar=false must send zero C_WAYPOINT packets"
    );
    let _ = s_b;
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn player_loaded_blocks_damage_until_packet_or_60_ticks() {
    use rine_protocol::ids::play::S_PLAYER_LOADED;
    let (mut g, _, _, dir) = test_game("player_loaded_dmg");
    let (s_a, _rx_a, tx_a) = add_player(&mut g, "FreshA", DimensionId::Overworld, [0.5, 64.0, 0.5]);
    let (s_b, _rx_b, _tx_b) = add_player(&mut g, "FreshB", DimensionId::Overworld, [5.5, 64.0, 5.5]);
    assert!(!g.players[s_a].as_ref().unwrap().client_loaded);
    assert!(g.players[s_a].as_ref().unwrap().client_loaded_timeout > 0);

    // Before S_PLAYER_LOADED, normal damage is blocked (`ServerPlayer.java:1812`).
    let dealt_before = crate::game::interact::damage(&mut g, s_a, 4.0, "generic");
    assert!(!dealt_before, "newly joined player must be invulnerable before S_PLAYER_LOADED");
    assert_eq!(g.players[s_a].as_ref().unwrap().health, 20.0);

    // Sending S_PLAYER_LOADED immediately clears protection.
    send_c2s(&tx_a, S_PLAYER_LOADED, |_| {});
    crate::game::handle::process_inbound(&mut g, s_a);
    assert!(g.players[s_a].as_ref().unwrap().client_loaded);
    let dealt_after = crate::game::interact::damage(&mut g, s_a, 4.0, "generic");
    assert!(dealt_after, "player must take damage after S_PLAYER_LOADED");
    assert_eq!(g.players[s_a].as_ref().unwrap().health, 16.0);

    // Player B never sends S_PLAYER_LOADED: still protected until timeout reaches 0, vulnerable on final tick.
    let rem_b = g.players[s_b].as_ref().unwrap().client_loaded_timeout;
    assert!(rem_b > 1);
    for _ in 0..(rem_b - 1) {
        g.do_tick();
    }
    assert!(!g.players[s_b].as_ref().unwrap().client_loaded);
    assert!(!crate::game::interact::damage(&mut g, s_b, 4.0, "generic"));
    g.do_tick();
    assert!(g.players[s_b].as_ref().unwrap().client_loaded);
    assert!(crate::game::interact::damage(&mut g, s_b, 4.0, "generic"));
    assert_eq!(g.players[s_b].as_ref().unwrap().health, 16.0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn world_saved_data_forceload_dragon_hardcore_spawn_dim_and_extras_persist() {
    let dir = std::env::temp_dir().join(format!(
        "rine-saved-data-wire-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let dir_s = dir.to_string_lossy().into_owned();

    // 1. Fresh game with cfg.hardcore = true starts in Hardcore + Hard (3).
    {
        rine_data::init();
        let mut cfg = crate::config::Config::default();
        cfg.world_dir = dir_s.clone();
        cfg.seed = 4242;
        cfg.hardcore = true;
        cfg.difficulty = "easy".into();
        cfg.vanilla_vegetation = false;
        cfg.generate_structures = false;
        cfg.view_distance = 2;
        let (tx, rx) = crossbeam_channel::unbounded();
        let (wtx, wrx) = crossbeam_channel::bounded(1);
        let shared = Arc::new(Shared {
            config: cfg,
            online: AtomicUsize::new(0),
            new_players: tx,
            wake: wtx,
            config_frames: Vec::new(),
        });
        let mut g = Game::new(shared, rx, wrx, Arc::new(AtomicBool::new(true)));
        assert!(g.cs.world.hardcore, "Game::new must inherit cfg.hardcore on new world");
        assert_eq!(crate::game::cmd::commands::world::difficulty(&g), 3);

        // Set per-dim /forceload in Overworld + Nether.
        let src_ow = crate::game::cmd::source::Source::console(&g);
        crate::game::cmd::perform(&mut g, src_ow, "forceload add 16 32");
        let mut src_ne = crate::game::cmd::source::Source::console(&g);
        src_ne.dim = "minecraft:the_nether".into();
        crate::game::cmd::perform(&mut g, src_ne, "forceload add -16 48");

        // Set world spawn in Nether (`spawn_dimension` persistence).
        let mut src_sp = crate::game::cmd::source::Source::console(&g);
        src_sp.dim = "minecraft:the_nether".into();
        crate::game::cmd::perform(&mut g, src_sp, "setworldspawn 12 70 -8 45 10");
        assert_eq!(g.cs.world.spawn_dim, DimensionId::Nether);

        // Mark Ender Dragon killed + podium Y + custom remaining gateways.
        g.dragon_fight.dragon_killed = true;
        g.dragon_fight.previously_killed = true;
        g.dragon_fight.podium_y = Some(63);
        g.dragon_fight.needs_state_scanning = false;

        // Custom PrimaryLevelExtras flag.
        g.cs.world.primary_extras.was_modded = true;

        crate::game::playerdata::save_level_data(&g, true);
    }

    // 2. Reload into a brand-new Game (even with cfg.hardcore = false): persisted state wins!
    {
        let mut cfg = crate::config::Config::default();
        cfg.world_dir = dir_s.clone();
        cfg.seed = 4242;
        cfg.hardcore = false;
        cfg.vanilla_vegetation = false;
        cfg.generate_structures = false;
        cfg.view_distance = 2;
        let (tx, rx) = crossbeam_channel::unbounded();
        let (wtx, wrx) = crossbeam_channel::bounded(1);
        let shared = Arc::new(Shared {
            config: cfg,
            online: AtomicUsize::new(0),
            new_players: tx,
            wake: wtx,
            config_frames: Vec::new(),
        });
        let mut g2 = Game::new(shared, rx, wrx, Arc::new(AtomicBool::new(true)));
        assert!(g2.cs.world.hardcore, "persisted hardcore must reload");
        assert_eq!(g2.cs.world.spawn_dim, DimensionId::Nether, "persisted spawn_dimension must reload");
        assert!(crate::game::cmd::commands::world::is_forced_in(&g2, DimensionId::Overworld, ChunkPos::new(1, 2)));
        assert!(crate::game::cmd::commands::world::is_forced_in(&g2, DimensionId::Nether, ChunkPos::new(-1, 3)));
        assert!(!crate::game::cmd::commands::world::is_forced_in(&g2, DimensionId::End, ChunkPos::new(1, 2)));
        assert!(g2.dragon_fight.dragon_killed);
        assert!(g2.dragon_fight.previously_killed);
        assert_eq!(g2.dragon_fight.podium_y, Some(63));
        assert!(g2.cs.world.primary_extras.server_brands.iter().any(|b| b == "rine"));
        assert!(g2.cs.world.primary_extras.was_modded);
        assert!(g2.cs.world.primary_extras.initialized);

        // Entering End with dragon_killed=true must NOT respawn a dragon.
        crate::game::dimension::dragon::on_player_enter_end(&mut g2);
        assert!(g2.dragon_fight.dragon_eid.is_none());

        // Removing all forced chunks in Nether persists empty ticket list.
        let mut src_ne = crate::game::cmd::source::Source::console(&g2);
        src_ne.dim = "minecraft:the_nether".into();
        crate::game::cmd::perform(&mut g2, src_ne, "forceload remove all");
        crate::game::playerdata::save_level_data(&g2, true);
    }

    // 3. Reload again: Nether forced chunks stay cleared while Overworld stays forced.
    {
        let mut cfg = crate::config::Config::default();
        cfg.world_dir = dir_s.clone();
        cfg.seed = 4242;
        cfg.vanilla_vegetation = false;
        cfg.generate_structures = false;
        cfg.view_distance = 2;
        let (tx, rx) = crossbeam_channel::unbounded();
        let (wtx, wrx) = crossbeam_channel::bounded(1);
        let shared = Arc::new(Shared {
            config: cfg,
            online: AtomicUsize::new(0),
            new_players: tx,
            wake: wtx,
            config_frames: Vec::new(),
        });
        let g3 = Game::new(shared, rx, wrx, Arc::new(AtomicBool::new(true)));
        assert!(crate::game::cmd::commands::world::is_forced_in(&g3, DimensionId::Overworld, ChunkPos::new(1, 2)));
        assert!(!crate::game::cmd::commands::world::is_forced_in(&g3, DimensionId::Nether, ChunkPos::new(-1, 3)));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn chunk_inhabited_time_last_update_and_local_difficulty() {
    let (mut g, _, _, dir) = test_game("chunk_inhabited");
    let cp_near = ChunkPos::new(0, 0);
    let cp_far = ChunkPos::new(20, 20);
    g.world.ensure_chunk(cp_near, 0);
    g.world.ensure_chunk(cp_far, 0);
    let (s_a, _rx_a, _tx_a) = add_player(&mut g, "InhabP", DimensionId::Overworld, [8.5, 64.0, 8.5]);
    g.player(s_a).unwrap().client_loaded = true;
    let init_inh = g.world.chunks.get(&cp_near).unwrap().chunk.inhabited_time;
    let init_far = g.world.chunks.get(&cp_far).unwrap().chunk.inhabited_time;
    assert_eq!(init_far, 0);

    // Run 10 ticks: near chunk increments inhabited_time and updates last_update; far chunk does not.
    for _ in 0..10 {
        g.do_tick();
    }
    let near_c = &g.world.chunks.get(&cp_near).unwrap().chunk;
    let far_c = &g.world.chunks.get(&cp_far).unwrap().chunk;
    assert_eq!(near_c.inhabited_time, init_inh + 10);
    assert_eq!(near_c.last_update, g.tick as i64);
    assert_eq!(far_c.inhabited_time, 0);

    // Regional difficulty reflects chunk.inhabited_time (`ServerLevel.getCurrentDifficultyAt`).
    g.cs.world.difficulty = Some(3); // Hard
    g.day_time = 2_000_000;
    let d_zero = crate::game::cmd::commands::world::local_difficulty_at(&g, DimensionId::Overworld, BlockPos::new(20 * 16, 64, 20 * 16));
    g.world.chunks.get_mut(&cp_near).unwrap().chunk.inhabited_time = 3_600_000;
    let d_high = crate::game::cmd::commands::world::local_difficulty_at(&g, DimensionId::Overworld, BlockPos::new(8, 64, 8));
    assert!(d_high.effective > d_zero.effective + 2.5, "local_difficulty_at must use chunk.inhabited_time");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wall_clock_play_keepalive_timer_sends_and_handles_responses() {
    use rine_protocol::ids::play::{C_KEEP_ALIVE, S_KEEP_ALIVE};
    let (mut g, _, _, dir) = test_game("wall_clock_ka");
    let (s_a, mut rx_a, tx_a) = add_player(&mut g, "KaPlayer", DimensionId::Overworld, [8.5, 64.0, 8.5]);
    g.flush_players(true);
    let _ = drain_raw_packets(&mut rx_a);

    // Running 400 fast ticks inside <1s (e.g. /tick sprint) must NOT trigger premature keepalive or kick.
    for _ in 0..5 {
        g.tick += 100;
        g.tick_started = std::time::Instant::now();
        crate::game::cmd::commands::world::tick_keep_alives(&mut g);
    }
    g.flush_players(true);
    let fast_pkts = drain_raw_packets(&mut rx_a);
    assert!(!fast_pkts.iter().any(|(id, _)| *id == C_KEEP_ALIVE), "keepalive must use wall-clock Instant, not tick count");
    assert!(g.players[s_a].is_some());

    // Advance wall-clock `tick_started` by 16s: KeepAliveTimer sends C_KEEP_ALIVE(1).
    let t1 = std::time::Instant::now() + std::time::Duration::from_secs(16);
    g.tick_started = t1;
    crate::game::cmd::commands::world::tick_keep_alives(&mut g);
    g.flush_players(true);
    let sent_pkts = drain_raw_packets(&mut rx_a);
    let ka_id = sent_pkts
        .iter()
        .find(|(id, _)| *id == C_KEEP_ALIVE)
        .map(|(_, b)| Reader::new(b).i64().unwrap())
        .expect("expected C_KEEP_ALIVE after 15s wall clock");
    assert!(g.players[s_a].as_ref().unwrap().keep_alive.is_pending());

    // Matching S_KEEP_ALIVE clears pending state and keeps player connected.
    send_c2s(&tx_a, S_KEEP_ALIVE, |b| b.w_i64(ka_id));
    crate::game::handle::process_inbound(&mut g, s_a);
    assert!(!g.players[s_a].as_ref().unwrap().keep_alive.is_pending());
    assert!(g.players[s_a].is_some());

    // Next keepalive sent after another 16s, unanswered for another 16s -> timeout disconnect.
    g.tick_started = t1 + std::time::Duration::from_secs(16);
    crate::game::cmd::commands::world::tick_keep_alives(&mut g);
    assert!(g.players[s_a].as_ref().unwrap().keep_alive.is_pending());
    g.tick_started = t1 + std::time::Duration::from_secs(33);
    crate::game::cmd::commands::world::tick_keep_alives(&mut g);
    assert!(g.players[s_a].is_none(), "unanswered keepalive must disconnect with disconnect.timeout");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn level_type_flat_and_debug_wire_generators_and_login_flags() {
    use rine_protocol::ids::play::C_LOGIN;
    for (level_type, gen_settings, expect_flat, expect_debug) in [
        (
            "minecraft:flat",
            r#"{"layers":[{"block":"minecraft:bedrock","height":1},{"block":"minecraft:stone","height":3}],"biome":"minecraft:plains"}"#,
            true,
            false,
        ),
        ("minecraft:debug_all_block_states", "{}", false, true),
    ] {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!(
            "rine-preset-{}-{}",
            if expect_flat { "flat" } else { "debug" },
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = crate::config::Config::default();
        cfg.world_dir = dir.to_string_lossy().into_owned();
        cfg.level_type = level_type.to_string();
        cfg.generator_settings = gen_settings.to_string();
        let (tx, rx) = crossbeam_channel::unbounded();
        let (wtx, wrx) = crossbeam_channel::bounded(1);
        let shared = Arc::new(Shared {
            config: cfg,
            online: AtomicUsize::new(0),
            new_players: tx,
            wake: wtx,
            config_frames: Vec::new(),
        });
        let mut g = Game::new(shared, rx, wrx, Arc::new(AtomicBool::new(true)));
        assert_eq!(g.world.generator.is_flat(), expect_flat);
        assert_eq!(g.world.generator.is_debug(), expect_debug);

        g.world.ensure_chunk(ChunkPos::new(0, 0), 0);
        if expect_flat {
            let bedrock = rine_data::get().blocks.default_state("bedrock");
            let stone = rine_data::get().blocks.default_state("stone");
            assert_eq!(g.world.get_block(0, -64, 0), bedrock);
            assert_eq!(g.world.get_block(0, -61, 0), stone);
            assert_eq!(g.world.get_block(0, -60, 0), 0);
        } else {
            let barrier = rine_data::get().blocks.default_state("barrier");
            assert_eq!(g.world.get_block(0, 60, 0), barrier);
        }

        // Verify C_LOGIN carries `is_debug` and `is_flat` in CommonPlayerSpawnInfo.
        let (in_tx, in_rx) = crossbeam_channel::unbounded();
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel();
        let np = crate::net::NewPlayer {
            name: "PresetJoiner".into(),
            uuid: uuid::Uuid::new_v4(),
            properties: Vec::new(),
            info: crate::net::ClientInfo::default(),
            addr: "127.0.0.1:40001".parse().unwrap(),
            inbound: in_rx,
            outbound: out_tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        };
        g.join(np);
        g.flush_players(true);
        let pkts = drain_raw_packets(&mut out_rx);
        let (_, body) = pkts.iter().find(|(id, _)| *id == C_LOGIN).expect("C_LOGIN sent");
        let mut r = Reader::new(body);
        let _eid = r.i32().unwrap();
        let _hardcore = r.bool().unwrap();
        let dim_count = r.varint().unwrap();
        for _ in 0..dim_count {
            let _ = r.string(256).unwrap();
        }
        let _max_p = r.varint().unwrap();
        let _vd = r.varint().unwrap();
        let _sd = r.varint().unwrap();
        let _rdi = r.bool().unwrap();
        let _sds = r.bool().unwrap();
        let _dlc = r.bool().unwrap();
        // CommonPlayerSpawnInfo: dim_type, dim_name, hashed_seed, gm, prev_gm, is_debug, is_flat
        let _dt = r.varint().unwrap();
        let _dn = r.string(256).unwrap();
        let _hs = r.i64().unwrap();
        let _gm = r.varint().unwrap();
        let _pgm = r.varint().unwrap();
        let is_debug = r.bool().unwrap();
        let is_flat = r.bool().unwrap();
        assert_eq!(is_debug, expect_debug, "C_LOGIN isDebug mismatch for {level_type}");
        assert_eq!(is_flat, expect_flat, "C_LOGIN isFlat mismatch for {level_type}");
        let _ = in_tx;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
