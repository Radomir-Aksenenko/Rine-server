//! Redstone through the real game tick: block changes queued by
//! `World::set_block`, `process`, scheduled ticks, block events, block
//! entity tickers and entities on pressure plates.

use super::data::*;
use crate::config::Config;
use crate::game::{entity, Game};
use crate::net::Shared;
use rine_protocol::BlockPos;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::Arc;

fn st(s: &str) -> u16 {
    rine_data::get().blocks.parse_state(s).unwrap_or_else(|| panic!("state {s}"))
}

pub(crate) fn setup(tag: &str) -> Game {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-rs-{tag}-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let config = Config {
        world_dir: dir.to_string_lossy().into_owned(),
        plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
        enable_command_block: true,
        vanilla_vegetation: false,
        generate_structures: false,
        view_distance: 2,
        ..Config::default()
    };
    let (new_tx, new_rx) = crossbeam_channel::unbounded();
    let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
    let shared = Arc::new(Shared { config, online: AtomicUsize::new(0), new_players: new_tx, wake: wake_tx, config_frames: Vec::new() });
    let mut g = Game::new(shared, new_rx, wake_rx, Arc::new(AtomicBool::new(true)));
    let sc = rine_world::ChunkPos::of_block(g.spawn[0] as i32, g.spawn[2] as i32);
    let r = 2;
    for dx in -r..=r {
        for dz in -r..=r {
            g.world.request(rine_world::ChunkPos::new(sc.x + dx, sc.z + dz));
        }
    }
    while g.world.chunks.len() < ((2 * r + 1) * (2 * r + 1)) as usize {
        let tick = g.tick;
        g.world.collect_loaded(tick);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    g
}

pub(crate) fn add_test_player(g: &mut Game, name: &str, pos: [f64; 3]) -> usize {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<crate::net::Out>();
    let (in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
    let _ = g.shared.new_players.send(crate::net::NewPlayer {
        uuid: crate::net::offline_uuid(name),
        name: name.to_string(),
        properties: Vec::new(),
        info: crate::net::ClientInfo { view_distance: 2, ..Default::default() },
        addr: "127.0.0.1:1".parse().unwrap(),
        inbound: in_rx,
        outbound: tx,
        alive: Arc::new(AtomicBool::new(true)),
        backlog: Arc::new(AtomicUsize::new(0)),
        saved: None,
    });
    // Keep both channels alive across `g.do_tick()` so neither outbound nor inbound disconnects the player.
    std::mem::forget((rx, in_tx));
    g.do_tick();
    let slot = g.players.iter().enumerate().rev().find_map(|(i, o)| o.as_ref().filter(|p| p.name == name).map(|_| i)).unwrap();
    if let Some(p) = g.player(slot) {
        p.pos = pos;
        p.gamemode = 0;
        p.client_loaded = true;
        p.client_loaded_timeout = 0;
        p.spawn_invulnerable_time = 0;
    }
    slot
}

pub(crate) fn origin(g: &Game) -> BlockPos {
    BlockPos::new(g.spawn[0] as i32 - 8, 200, g.spawn[2] as i32 - 8)
}

fn put(g: &mut Game, p: BlockPos, s: &str) {
    g.world.set_block(p, st(s));
}

fn get_at(g: &Game, p: BlockPos) -> u16 {
    g.world.get_block(p.x, p.y, p.z)
}

fn ticks(g: &mut Game, n: u32) {
    for _ in 0..n {
        g.do_tick();
    }
}

#[test]
fn game_wire_lamp_piston_plate() {
    let mut g = setup("all");
    let o = origin(&g);
    for x in -2..=18 {
        for z in -2..=10 {
            put(&mut g, o.offset(x, -1, z), "stone");
        }
    }
    ticks(&mut g, 1);

    // wire line from a redstone block
    for x in 1..=16 {
        put(&mut g, o.offset(x, 0, 0), "redstone_wire");
    }
    ticks(&mut g, 1);
    put(&mut g, o, "redstone_block");
    ticks(&mut g, 1);
    for x in 1..=16 {
        assert_eq!(get(get_at(&g, o.offset(x, 0, 0)), P::Power) as i32, 16 - x, "wire x={x}");
    }
    // a straight line does not point sideways (wire getSignal checks the
    // connection side); the block under the wire sees it through UP
    assert!(!super::has_neighbor_signal(&g, o.offset(1, 0, 1)));
    assert!(super::has_neighbor_signal(&g, o.offset(1, -1, 0)));

    // lamp next to a redstone block, off again 4 ticks after it goes
    let lamp = o.offset(1, 0, 2);
    put(&mut g, lamp, "redstone_lamp");
    put(&mut g, o.offset(0, 0, 2), "redstone_block");
    ticks(&mut g, 1);
    assert!(on(get_at(&g, lamp), P::Lit));
    put(&mut g, o.offset(0, 0, 2), "air");
    ticks(&mut g, 2);
    assert!(on(get_at(&g, lamp), P::Lit));
    ticks(&mut g, 4);
    assert!(!on(get_at(&g, lamp), P::Lit));

    // piston pushes cobblestone
    let piston = o.offset(1, 0, 4);
    put(&mut g, piston, "piston[facing=east]");
    put(&mut g, o.offset(2, 0, 4), "cobblestone");
    ticks(&mut g, 1);
    put(&mut g, o.offset(0, 0, 4), "redstone_block");
    ticks(&mut g, 5);
    assert!(on(get_at(&g, piston), P::Extended));
    assert_eq!(block_name(get_at(&g, o.offset(2, 0, 4))), "piston_head");
    assert_eq!(block_name(get_at(&g, o.offset(3, 0, 4))), "cobblestone");
    put(&mut g, o.offset(0, 0, 4), "air");
    ticks(&mut g, 5);
    assert!(!on(get_at(&g, piston), P::Extended));
    assert!(is_air(get_at(&g, o.offset(2, 0, 4))), "plain piston leaves the block");

    // an item dropped on a wooden plate presses it; the wire next to it lights
    let plate = o.offset(1, 0, 6);
    put(&mut g, plate, "oak_pressure_plate");
    put(&mut g, o.offset(2, 0, 6), "redstone_wire");
    ticks(&mut g, 1);
    let stick = crate::stack::Stack { item: crate::game::items::id("stick").unwrap(), count: 1, ..crate::stack::Stack::EMPTY };
    entity::spawn_item(&mut g, [plate.x as f64 + 0.5, plate.y as f64 + 0.05, plate.z as f64 + 0.5], [0.0, 0.0, 0.0], stick, 0);
    ticks(&mut g, 10);
    assert!(on(get_at(&g, plate), P::Powered), "plate pressed by the item");
    assert_eq!(get(get_at(&g, o.offset(2, 0, 6)), P::Power), 15);

    // a torch turns off 2 ticks after its block becomes a redstone block
    let base = o.offset(1, 0, 8);
    put(&mut g, base, "stone");
    let torch = o.offset(2, 0, 8);
    put(&mut g, torch, "redstone_wall_torch[facing=east]");
    ticks(&mut g, 1);
    assert!(on(get_at(&g, torch), P::Lit));
    put(&mut g, base, "redstone_block");
    ticks(&mut g, 1);
    assert!(on(get_at(&g, torch), P::Lit));
    ticks(&mut g, 2);
    assert!(!on(get_at(&g, torch), P::Lit));
}

#[test]
fn game_command_block_impulse() {
    use crate::game::cmd::cmdblock;
    let mut g = setup("cb");
    let o = origin(&g);
    for x in -2..=4 {
        for z in -2..=4 {
            put(&mut g, o.offset(x, -1, z), "stone");
        }
    }
    let cb = o.offset(1, 0, 1);
    put(&mut g, cb, "command_block[facing=up]");
    ticks(&mut g, 1);
    let p3 = [cb.x, cb.y, cb.z];
    let mut d = cmdblock::read(&g, p3).unwrap_or_default();
    d.command = format!("setblock {} {} {} minecraft:gold_block", cb.x, cb.y + 2, cb.z);
    cmdblock::write(&mut g, p3, &d);
    ticks(&mut g, 2);
    assert!(is_air(get_at(&g, cb.offset(0, 2, 0))), "not run without power");

    // power edge -> one run, one tick later
    put(&mut g, o.offset(0, 0, 1), "redstone_block");
    ticks(&mut g, 3);
    assert_eq!(block_name(get_at(&g, cb.offset(0, 2, 0))), "gold_block");
    assert!(cmdblock::read(&g, p3).unwrap().powered);
    assert_eq!(cmdblock::read(&g, p3).unwrap().success_count, 1);

    // staying powered does not run again
    put(&mut g, cb.offset(0, 2, 0), "air");
    ticks(&mut g, 3);
    assert!(is_air(get_at(&g, cb.offset(0, 2, 0))), "impulse runs once per edge");

    // power off, then on again -> runs again
    put(&mut g, o.offset(0, 0, 1), "air");
    ticks(&mut g, 2);
    assert!(!cmdblock::read(&g, p3).unwrap().powered);
    put(&mut g, o.offset(0, 0, 1), "redstone_block");
    ticks(&mut g, 3);
    assert_eq!(block_name(get_at(&g, cb.offset(0, 2, 0))), "gold_block");
}

#[test]
fn game_crafter_end_to_end() {
    use crate::game::{blockinv, cmd::commands::data, containers, items, place};
    use crate::stack::Stack;
    use rine_protocol::nbt::Tag;
    use rine_world::ChunkPos;

    let mut g = setup("crafter");
    let o = origin(&g);
    for x in -2..=6 {
        for z in -2..=6 {
            put(&mut g, o.offset(x, -1, z), "stone");
        }
    }
    ticks(&mut g, 1);

    // 1. Placement orientation: looking down (pitch=60) -> up_*; looking up (pitch=-60) -> down_*; horizontal -> *_up.
    let b = &rine_data::get().blocks;
    let def = b.default_state("minecraft:crafter");
    let st_east = place::placement_state(&g, def, o, 1, (0.5, 1.0, 0.5), 90.0, 0.0).unwrap();
    assert_eq!(b.get_prop(st_east, "orientation"), Some("east_up"));
    let st_up = place::placement_state(&g, def, o, 1, (0.5, 1.0, 0.5), 180.0, 60.0).unwrap();
    assert_eq!(b.get_prop(st_up, "orientation"), Some("up_north"));
    let st_down = place::placement_state(&g, def, o, 1, (0.5, 1.0, 0.5), 180.0, -60.0).unwrap();
    assert_eq!(b.get_prop(st_down, "orientation"), Some("down_south"));

    // Place a crafter facing east into a chest at (3, 0, 1), comparator behind at (1, 0, 1) reading into wire at (0, 0, 1).
    let cr_pos = o.offset(2, 0, 1);
    let chest_pos = o.offset(3, 0, 1);
    let comp_pos = o.offset(1, 0, 1);
    let wire_pos = o.offset(0, 0, 1);
    put(&mut g, cr_pos, "crafter[orientation=east_up]");
    put(&mut g, chest_pos, "chest[facing=north,type=single]");
    put(&mut g, comp_pos, "comparator[facing=east,mode=compare]");
    put(&mut g, wire_pos, "redstone_wire");
    ticks(&mut g, 3);

    // 2. Join a player, right-click Crafter, verify C_OPEN_SCREEN (`minecraft:crafter_3x3`),
    //    and send S_CONTAINER_SLOT_STATE_CHANGED (slot=4, enabled=false) over the inbound channel.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let (in_tx, in_rx) = crossbeam_channel::unbounded();
    let _ = g.shared.new_players.send(crate::net::NewPlayer {
        uuid: crate::net::offline_uuid("CrafterPlayer"),
        name: "CrafterPlayer".to_string(),
        properties: Vec::new(),
        info: crate::net::ClientInfo { view_distance: 2, ..Default::default() },
        addr: "127.0.0.1:1".parse().unwrap(),
        inbound: in_rx,
        outbound: tx,
        alive: Arc::new(AtomicBool::new(true)),
        backlog: Arc::new(AtomicUsize::new(0)),
        saved: None,
    });
    ticks(&mut g, 2);
    let pslot = g.players.iter().flatten().find(|p| p.name == "CrafterPlayer").expect("player joined").slot;
    if let Some(p) = g.player(pslot) {
        p.pos = [cr_pos.x as f64 + 0.5, cr_pos.y as f64, cr_pos.z as f64 + 2.0];
    }
    while rx.try_recv().is_ok() {}

    let cr_st = get_at(&g, cr_pos);
    assert!(containers::open_block(&mut g, pslot, cr_pos, cr_st));
    ticks(&mut g, 1);
    let mut win_id = None;
    let crafter_menu_id = rine_data::get().registries.id("minecraft:menu", "minecraft:crafter_3x3").unwrap() as i32;
    let th = crate::out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed);
    let mut dec = rine_protocol::frame::FrameDecoder::default();
    dec.set_compression(th);
    while let Ok(crate::net::Out::Batch(frames)) = rx.try_recv() {
        for f in frames {
            dec.feed(&f);
            while let Ok(Some(payload)) = dec.next() {
                let mut r = rine_protocol::Reader::new(&payload);
                if let Ok(id) = r.varint() {
                    if id == rine_protocol::ids::play::C_OPEN_SCREEN {
                        let w = r.varint().unwrap();
                        let m = r.varint().unwrap();
                        assert_eq!(m, crafter_menu_id, "must open minecraft:crafter_3x3");
                        win_id = Some(w);
                    }
                }
            }
        }
    }
    let win_id = win_id.expect("C_OPEN_SCREEN received");

    // Send ServerboundContainerSlotStateChangedPacket(slotId=4, containerId=win_id, newState=false).
    {
        use rine_protocol::Writer;
        let mut pkt = bytes::BytesMut::new();
        pkt.w_varint(rine_protocol::ids::play::S_CONTAINER_SLOT_STATE_CHANGED);
        pkt.w_varint(4);
        pkt.w_varint(win_id);
        pkt.w_bool(false);
        let _ = in_tx.send(pkt);
    }
    ticks(&mut g, 3);
    assert_eq!(containers::analog_signal(cr_pos, get_at(&g, cr_pos)), Some(1), "1 disabled slot -> comparator 1");
    assert_eq!(get(get_at(&g, wire_pos), P::Power), 1);

    // Put a hopper above the crafter with 8 oak planks -> fills slots 0,1,2,3,5,6,7,8 skipping disabled slot 4.
    let hop_pos = cr_pos.offset(0, 1, 0);
    put(&mut g, hop_pos, "hopper[facing=down,enabled=true]");
    let planks = items::id("oak_planks").unwrap();
    containers::set_block_items(&mut g, hop_pos, vec![Stack::new(planks, 8), Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY]);
    ticks(&mut g, 70);

    let cr_items = containers::block_items(cr_pos).expect("crafter items");
    assert!(cr_items[4].is_empty(), "disabled slot 4 must stay empty");
    for s in [0, 1, 2, 3, 5, 6, 7, 8] {
        assert_eq!(cr_items[s].count, 1, "slot {s} must have 1 plank");
    }
    assert_eq!(containers::analog_signal(cr_pos, get_at(&g, cr_pos)), Some(9), "8 occupied + 1 disabled = 9");
    ticks(&mut g, 3);
    assert_eq!(get(get_at(&g, wire_pos), P::Power), 9);

    // 3. Trigger crafter on rising edge -> 4 ticks later crafts 1 chest into facing chest_pos and sets crafting=true for 6 ticks.
    let rs_pos = cr_pos.offset(0, 0, -1);
    put(&mut g, rs_pos, "redstone_block");
    ticks(&mut g, 1);
    assert!(on(get_at(&g, cr_pos), P::Triggered));
    assert!(!on(get_at(&g, cr_pos), P::Crafting), "must not craft before 4-tick delay");

    // On the 4th tick from rising edge, Crafter crafts!
    ticks(&mut g, 3);
    assert!(on(get_at(&g, cr_pos), P::Crafting), "crafting=true right after dispenseFrom");
    let chest_items = containers::block_items(chest_pos).expect("chest items");
    assert_eq!(chest_items[0].item, items::id("chest").unwrap());
    assert_eq!(chest_items[0].count, 1);
    let cr_after = containers::block_items(cr_pos).unwrap();
    assert!(cr_after.iter().all(Stack::is_empty), "ingredients consumed");

    // Vanilla `CrafterBlock.dispenseFrom` sets craftingTicksRemaining=6 in scheduled tick,
    // then `CrafterBlockEntity.serverTick` decrements it to 5 in the same tick's BE phase:
    // 4 ticks later still crafting=true (remaining=1); on the 5th tick it clears to false (0).
    ticks(&mut g, 4);
    assert!(on(get_at(&g, cr_pos), P::Crafting), "still crafting on tick 5 of 6");
    ticks(&mut g, 1);
    assert!(!on(get_at(&g, cr_pos), P::Crafting), "crafting clears on tick 6");

    // 4. Chunk unload/reload & /data get block preserve disabled_slots and triggered state.
    let cp = ChunkPos::new(cr_pos.x >> 4, cr_pos.z >> 4);
    let snap = blockinv::snapshot_and_forget_chunk(cp);
    if let Some(cs) = g.world.chunks.get_mut(&cp) {
        blockinv::apply_chunk_snapshot(&mut cs.chunk, &snap);
    }
    blockinv::chunk_loaded(&mut g, cp);
    let nbt = data::block_entity_nbt(&g, [cr_pos.x, cr_pos.y, cr_pos.z]).expect("crafter nbt");
    assert_eq!(nbt.get("disabled_slots"), Some(&Tag::IntArray(vec![4])));
    assert_eq!(nbt.get("triggered"), Some(&Tag::Int(1)));

    // 5. Crafting into open air (facing north away from chest) shoots item entity out.
    let air_cr = o.offset(4, 0, 4);
    put(&mut g, air_cr, "crafter[orientation=north_up]");
    let oak_log = items::id("oak_log").unwrap();
    containers::set_block_items(&mut g, air_cr, vec![Stack::new(oak_log, 1), Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY]);
    ticks(&mut g, 1);
    put(&mut g, air_cr.offset(1, 0, 0), "redstone_block");
    ticks(&mut g, 5);
    let dropped_planks: i32 = g.entities.list.iter().filter_map(|e| match &e.kind {
        entity::Kind::Item { stack, .. } if !e.removed && stack.item == planks => Some(stack.count),
        _ => None,
    }).sum();
    assert_eq!(dropped_planks, 4, "crafting 1 oak_log into air must shoot 4 oak_planks");
}

#[test]
fn game_tripwire_entity_trigger_and_shears_disarm() {
    use crate::game::{interact, items};
    use crate::stack::Stack;
    use uuid::Uuid;

    let mut g = setup("tripwire");
    let o = origin(&g);
    for x in 0..=8 {
        for z in 0..=2 {
            put(&mut g, o.offset(x, -1, z), "stone");
        }
    }
    put(&mut g, o.offset(0, 0, 1), "stone");
    put(&mut g, o.offset(5, 0, 1), "stone");
    ticks(&mut g, 1);

    // Place two facing tripwire hooks and tripwire between them via player-like placement + placed
    put(&mut g, o.offset(1, 0, 1), "tripwire_hook[facing=east]");
    super::placed(&mut g, o.offset(1, 0, 1));
    put(&mut g, o.offset(2, 0, 1), "tripwire");
    put(&mut g, o.offset(3, 0, 1), "tripwire");
    put(&mut g, o.offset(4, 0, 1), "tripwire_hook[facing=west]");
    super::placed(&mut g, o.offset(4, 0, 1));
    ticks(&mut g, 1);

    assert!(on(get_at(&g, o.offset(1, 0, 1)), P::Attached), "hook 1 attached");
    assert!(on(get_at(&g, o.offset(4, 0, 1)), P::Attached), "hook 2 attached");
    assert!(on(get_at(&g, o.offset(2, 0, 1)), P::Attached), "wire 1 attached");
    assert!(on(get_at(&g, o.offset(3, 0, 1)), P::Attached), "wire 2 attached");

    // 1. Ignoring entity (marker) must NOT trigger tripwire
    let marker_ty = rine_data::get().entities.id("minecraft:marker").unwrap() as u16;
    let eid_m = g.next_eid;
    g.next_eid += 1;
    let marker_ent = entity::Ent::new(
        eid_m,
        Uuid::new_v4(),
        marker_ty,
        entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::DisplayOrMarker),
        [o.x as f64 + 2.5, o.y as f64 + 0.08, o.z as f64 + 1.5],
        [0.0; 3],
    );
    g.entities.list.push(marker_ent);
    ticks(&mut g, 2);
    assert!(!on(get_at(&g, o.offset(1, 0, 1)), P::Powered), "marker entity must not trigger tripwire");

    // 2. Dropped item inside tripwire triggers it and powers both hooks
    let stick = Stack::new(items::id("stick").unwrap(), 1);
    entity::spawn_item(&mut g, [o.x as f64 + 2.5, o.y as f64 + 0.08, o.z as f64 + 1.5], [0.0; 3], stick, 0);
    ticks(&mut g, 1);
    assert!(on(get_at(&g, o.offset(2, 0, 1)), P::Powered), "wire powered by item");
    assert!(on(get_at(&g, o.offset(1, 0, 1)), P::Powered), "hook 1 powered");
    assert!(on(get_at(&g, o.offset(4, 0, 1)), P::Powered), "hook 2 powered");

    // Remove the item -> unpowers after 10-tick recheck
    for e in &mut g.entities.list {
        if matches!(e.kind, entity::Kind::Item { .. }) {
            e.removed = true;
        }
    }
    ticks(&mut g, 10);
    assert!(!on(get_at(&g, o.offset(1, 0, 1)), P::Powered), "hook 1 unpowered after entity leaves");
    assert!(on(get_at(&g, o.offset(1, 0, 1)), P::Attached), "hook 1 stays attached");

    // 3. Player breaking tripwire with shears disarms without triggering power pulse
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let (in_tx, in_rx) = crossbeam_channel::unbounded();
    std::mem::forget((rx, in_tx));
    let _ = g.shared.new_players.send(crate::net::NewPlayer {
        uuid: crate::net::offline_uuid("ShearTester"),
        name: "ShearTester".to_string(),
        properties: Vec::new(),
        info: crate::net::ClientInfo { view_distance: 2, ..Default::default() },
        addr: "127.0.0.1:1".parse().unwrap(),
        inbound: in_rx,
        outbound: tx,
        alive: Arc::new(AtomicBool::new(true)),
        backlog: Arc::new(AtomicUsize::new(0)),
        saved: None,
    });
    ticks(&mut g, 2);
    let slot = g.players.iter().flatten().find(|p| p.name == "ShearTester").expect("player joined").slot;
    if let Some(p) = g.player(slot) {
        p.pos = [o.x as f64 + 2.5, o.y as f64, o.z as f64 + 2.5];
        p.inv.slots[36] = Stack::new(items::id("shears").unwrap(), 1);
        p.held = 0;
    }

    interact::break_block(&mut g, slot, o.offset(2, 0, 1), true);
    ticks(&mut g, 1);
    assert!(!on(get_at(&g, o.offset(1, 0, 1)), P::Powered), "shearing tripwire must not power hook");
    assert!(!on(get_at(&g, o.offset(1, 0, 1)), P::Attached), "shearing tripwire detaches hooks");
    assert!(!on(get_at(&g, o.offset(4, 0, 1)), P::Powered), "shearing tripwire must not power receiver hook");
    assert!(!on(get_at(&g, o.offset(4, 0, 1)), P::Attached), "shearing tripwire detaches receiver hook");
}

#[test]
fn game_rail_state_curves_slopes_placement_and_tjunction_switching() {
    use crate::game::place;

    let mut g = setup("rail_state");
    let o = origin(&g);
    for x in 0..=8 {
        for z in 0..=5 {
            put(&mut g, o.offset(x, -1, z), "stone");
        }
    }
    put(&mut g, o.offset(3, 0, 1), "stone"); // step up for slope test
    ticks(&mut g, 1);

    // 1. BaseRailBlock.getStateForPlacement: facing east/west -> east_west, north/south -> north_south
    let rail_def = rine_data::get().blocks.default_state("rail");
    let st_ew = place::placement_state(&g, rail_def, o.offset(0, 0, 0), 1, (0.5, 1.0, 0.5), 90.0, 0.0).unwrap();
    let st_ns = place::placement_state(&g, rail_def, o.offset(0, 0, 0), 1, (0.5, 1.0, 0.5), 0.0, 0.0).unwrap();
    assert_eq!(get(st_ew, P::Shape), 1, "facing west/east places east_west");
    assert_eq!(get(st_ns, P::Shape), 0, "facing south/north places north_south");
    assert!(place::placement_state(&g, rail_def, o.offset(0, 2, 0), 1, (0.5, 1.0, 0.5), 0.0, 0.0).is_none(), "air below rejects rail");

    // 2. RailState curve & ascending slope auto-connection
    put(&mut g, o.offset(1, 0, 1), "rail[shape=north_south]");
    put(&mut g, o.offset(2, 0, 1), "rail[shape=north_south]");
    put(&mut g, o.offset(1, 0, 2), "rail[shape=north_south]");
    ticks(&mut g, 1);
    assert_eq!(get(get_at(&g, o.offset(1, 0, 1)), P::Shape), 6, "corner rail curves to south_east");
    assert_eq!(get(get_at(&g, o.offset(2, 0, 1)), P::Shape), 1, "east neighbor aligns to east_west");

    // Place rail one block higher to the east of (2,0,1) -> (2,0,1) ascends east
    put(&mut g, o.offset(3, 1, 1), "rail[shape=east_west]");
    ticks(&mut g, 1);
    assert_eq!(get(get_at(&g, o.offset(2, 0, 1)), P::Shape), 2, "lower rail becomes ascending_east");

    // 3. RailBlock T-junction redstone switching (north + south + east -> SE unpowered, NE powered)
    put(&mut g, o.offset(5, 0, 1), "rail[shape=north_south]");
    put(&mut g, o.offset(5, 0, 3), "rail[shape=north_south]");
    put(&mut g, o.offset(6, 0, 2), "rail[shape=east_west]");
    put(&mut g, o.offset(5, 0, 2), "rail[shape=north_south]");
    ticks(&mut g, 1);
    assert_eq!(get(get_at(&g, o.offset(5, 0, 2)), P::Shape), 6, "unpowered T-junction picks south_east");

    // Vanilla `RailBlock.updateState` only switches on updates from a signal source (`lever`, `redstone_torch`, etc.).
    put(&mut g, o.offset(4, 0, 2), "lever[face=floor,facing=north,powered=false]");
    ticks(&mut g, 1);
    put(&mut g, o.offset(4, 0, 2), "lever[face=floor,facing=north,powered=true]");
    ticks(&mut g, 1);
    assert_eq!(get(get_at(&g, o.offset(5, 0, 2)), P::Shape), 9, "powered T-junction switches to north_east");

    put(&mut g, o.offset(4, 0, 2), "lever[face=floor,facing=north,powered=false]");
    ticks(&mut g, 1);
    assert_eq!(get(get_at(&g, o.offset(5, 0, 2)), P::Shape), 6, "unpowering T-junction switches back to south_east");
}

#[test]
fn game_detector_rail_minecart_sensing_20tick_hold_and_comparator_output() {
    use crate::game::{cmd::EntMeta, items};
    use crate::stack::Stack;
    use rine_protocol::nbt::Tag;

    let mut g = setup("detector_rail");
    let o = origin(&g);
    for x in 0..=6 {
        for z in 0..=4 {
            put(&mut g, o.offset(x, -1, z), "stone");
        }
    }
    ticks(&mut g, 1);

    let det = o.offset(2, 0, 2);
    let pwr = o.offset(3, 0, 2);
    let cmp = o.offset(1, 0, 2);
    put(&mut g, det, "detector_rail[shape=east_west]");
    put(&mut g, pwr, "powered_rail[shape=east_west]");
    put(&mut g, cmp, "comparator[facing=east]");
    ticks(&mut g, 2);

    assert!(!on(get_at(&g, det), P::Powered), "empty detector rail starts unpowered");
    assert!(!on(get_at(&g, pwr), P::Powered), "connected powered rail starts unpowered");

    // 1. Non-minecart entity (dropped item) must NOT trigger detector rail
    let stick = Stack::new(items::id("stick").unwrap(), 1);
    entity::spawn_item(&mut g, [det.x as f64 + 0.5, det.y as f64 + 0.1, det.z as f64 + 0.5], [0.0; 3], stick, 0);
    ticks(&mut g, 2);
    assert!(!on(get_at(&g, det), P::Powered), "dropped item must not power detector rail");

    // 2. Chest minecart with 14 full stacks -> detector rail powers, powered rail powers, comparator reads 8
    let chest_ty = rine_data::get().entities.id("minecraft:chest_minecart").unwrap() as u16;
    let chest_eid = g.spawn_placed_entity_in(
        rine_world::DimensionId::Overworld,
        chest_ty,
        [det.x as f64 + 0.5, det.y as f64 + 0.0625, det.z as f64 + 0.5],
        0.0,
        0,
    );
    if let Some(i) = g.entities.slot_of(chest_eid) {
        g.entities.list[i].no_gravity = true;
    }
    let mut items_nbt = Vec::new();
    for slot in 0..14i8 {
        items_nbt.push(Tag::Compound(vec![
            ("Slot".into(), Tag::Byte(slot)),
            ("id".into(), Tag::String("minecraft:stick".into())),
            ("count".into(), Tag::Int(64)),
        ]));
    }
    let mut meta = EntMeta::default();
    meta.extra = Some(Tag::Compound(vec![("Items".into(), Tag::List(items_nbt))]));
    g.ent_meta.insert(chest_eid, meta);

    ticks(&mut g, 3);
    assert!(on(get_at(&g, det), P::Powered), "chest minecart powers detector rail");
    assert!(on(get_at(&g, pwr), P::Powered), "detector rail powers connected powered rail");
    assert_eq!(g.world.redstone.comparators.get(&cmp).copied().unwrap_or(0), 8, "comparator reads chest minecart fullness");

    // 3. Command block minecart takes analog priority over container minecart
    let cmd_ty = rine_data::get().entities.id("minecraft:command_block_minecart").unwrap() as u16;
    let cmd_eid = g.spawn_placed_entity_in(
        rine_world::DimensionId::Overworld,
        cmd_ty,
        [det.x as f64 + 0.5, det.y as f64 + 0.0625, det.z as f64 + 0.5],
        0.0,
        0,
    );
    if let Some(i) = g.entities.slot_of(cmd_eid) {
        g.entities.list[i].no_gravity = true;
    }
    let mut cmeta = EntMeta::default();
    cmeta.extra = Some(Tag::Compound(vec![("SuccessCount".into(), Tag::Int(11))]));
    g.ent_meta.insert(cmd_eid, cmeta);
    // Re-trigger comparator update via scheduled 20-tick detector recheck
    ticks(&mut g, 20);
    assert_eq!(g.world.redstone.comparators.get(&cmp).copied().unwrap_or(0), 11, "command block minecart SuccessCount takes priority");

    // 4. Remove both minecarts -> detector rail holds power until the 20-tick recheck fires, then unpowers
    for e in &mut g.entities.list {
        if matches!(e.kind, entity::Kind::Minecart(_)) {
            e.removed = true;
        }
    }
    // Scheduled recheck fired at tick +18 of the previous 20 ticks (rescheduled for +20), so 17 ticks remain.
    ticks(&mut g, 17);
    assert!(on(get_at(&g, det), P::Powered), "detector rail must hold power until exact 20-tick recheck");
    ticks(&mut g, 1);
    assert!(!on(get_at(&g, det), P::Powered), "detector rail unpowers on exact 20-tick recheck");
    assert!(!on(get_at(&g, pwr), P::Powered), "connected powered rail unpowers after detector releases");
    ticks(&mut g, 2);
    assert_eq!(g.world.redstone.comparators.get(&cmp).copied().unwrap_or(0), 0, "comparator drops to 0 when unpowered");
}

fn spawn_test_player(g: &mut Game, pos: [f64; 3]) -> usize {
    use crate::game::player::Player;
    use crate::net::{ClientInfo, NewPlayer};
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::Arc;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let (in_tx, in_rx) = crossbeam_channel::unbounded();
    std::mem::forget((rx, in_tx));
    let uuid = uuid::Uuid::from_u128(0x1234_5678_9ABC_DEF0 + g.players.len() as u128);
    let eid = g.next_eid;
    g.next_eid += 1;
    let slot = g.players.len();
    let np = NewPlayer {
        name: format!("Bot{slot}"),
        uuid,
        properties: Vec::new(),
        info: ClientInfo::default(),
        addr: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
        inbound: in_rx,
        outbound: tx,
        alive: Arc::new(AtomicBool::new(true)),
        backlog: Arc::new(AtomicUsize::new(0)),
        saved: None,
    };
    let p = Player::new(np, slot, eid, pos, 0, 8);
    g.by_eid.insert(eid, slot);
    g.players.push(Some(p));
    slot
}

#[test]
fn skull_redstone_power_and_copper_statue_pose_comparator_reanimate() {
    let mut g = setup("skull_statue");
    let o = origin(&g);
    let slot = spawn_test_player(&mut g, [o.x as f64 + 0.5, o.y as f64, o.z as f64 + 2.5]);

    // 1. Dragon head toggles `powered` on redstone signal
    let head_pos = o.offset(0, 0, 0);
    let src_pos = o.offset(1, 0, 0);
    put(&mut g, head_pos, "dragon_head");
    ticks(&mut g, 2);
    assert!(!on(get_at(&g, head_pos), P::Powered));
    put(&mut g, src_pos, "redstone_block");
    ticks(&mut g, 2);
    assert!(on(get_at(&g, head_pos), P::Powered), "dragon_head must become powered next to redstone_block");
    put(&mut g, src_pos, "air");
    ticks(&mut g, 2);
    assert!(!on(get_at(&g, head_pos), P::Powered), "dragon_head must unpower when redstone_block is removed");

    // 2. Copper golem statue pose cycling (standing -> sitting -> running -> star) + comparator 1..4
    let statue_pos = o.offset(4, 0, 0);
    let cmp_pos = o.offset(4, 0, 1);
    put(&mut g, o.offset(4, -1, 1), "stone");
    put(&mut g, statue_pos, "copper_golem_statue[facing=north,copper_golem_pose=standing]");
    put(&mut g, cmp_pos, "comparator[facing=north]");
    ticks(&mut g, 3);
    assert_eq!(g.world.redstone.comparators.get(&cmp_pos).copied().unwrap_or(0), 1);

    let empty_ctx = crate::game::blocks::UseCtx {
        item: 0,
        count: 0,
        damage: 0,
        main_hand: true,
        creative: false,
        sneaking: false,
        face: 1,
        cursor: (0.5, 0.5, 0.5),
        yaw: 0.0,
        pos: [o.x as f64 + 4.5, o.y as f64, o.z as f64 + 2.5],
        can_eat: false,
        other: 0,
        sign: Default::default(),
        compost_override: -1,
        transformer_override: -1,
    };
    for expected in [2u8, 3, 4, 1] {
        let res = super::blocks_use(&mut g, slot, statue_pos, &empty_ctx, super::UseStep::Block);
        assert!(matches!(res, crate::game::blocks::Res::Done(_)));
        ticks(&mut g, 3);
        assert_eq!(g.world.redstone.comparators.get(&cmp_pos).copied().unwrap_or(0), expected);
    }

    // 3. Axe on unaffected unwaxed statue reanimates a copper_golem and clears the block
    let axe_id = rine_data::get().items.by_name("iron_axe").unwrap().id;
    let mut axe_ctx = empty_ctx;
    axe_ctx.item = axe_id;
    axe_ctx.count = 1;
    let golems_before = g.entities.list.iter().filter(|e| !e.removed).count();
    let res = super::blocks_use(&mut g, slot, statue_pos, &axe_ctx, super::UseStep::Block);
    assert!(matches!(res, crate::game::blocks::Res::Done(_)));
    assert!(is_air(get_at(&g, statue_pos)), "statue block must be removed when reanimated");
    let golems_after = g.entities.list.iter().filter(|e| !e.removed).count();
    assert_eq!(golems_after, golems_before + 1, "copper_golem entity must spawn");
}

#[test]
fn shelf_single_swap_powered_chain_hotbar_swap_and_comparator() {
    let mut g = setup("shelf");
    let o = origin(&g);
    let slot = spawn_test_player(&mut g, [o.x as f64 + 1.5, o.y as f64, o.z as f64 + 3.0]);
    let items = &rine_data::get().items;
    let diamond = items.by_name("diamond").unwrap().id;
    let gold = items.by_name("gold_ingot").unwrap().id;
    let iron = items.by_name("iron_ingot").unwrap().id;

    let s0 = o.offset(0, 0, 0);
    let s1 = o.offset(1, 0, 0);
    let s2 = o.offset(2, 0, 0);
    let cmp = o.offset(0, 0, -1); // behind south-facing shelf
    put(&mut g, o.offset(0, -1, -1), "stone");
    put(&mut g, s0, "oak_shelf[facing=south,powered=false]");
    put(&mut g, cmp, "comparator[facing=south]");
    ticks(&mut g, 3);
    assert_eq!(g.world.redstone.comparators.get(&cmp).copied().unwrap_or(0), 0);

    // Put diamond in slot 0 of shelf s0
    g.player(slot).unwrap().inv.slots[36] = crate::stack::Stack::new(diamond, 5);
    let ctx = crate::game::blocks::UseCtx {
        item: diamond,
        count: 5,
        damage: 0,
        main_hand: true,
        creative: false,
        sneaking: false,
        face: SOUTH,
        cursor: (0.1, 0.5, 1.0),
        yaw: 180.0,
        pos: [o.x as f64 + 0.5, o.y as f64, o.z as f64 + 2.0],
        can_eat: false,
        other: 0,
        sign: Default::default(),
        compost_override: -1,
        transformer_override: -1,
    };
    let res = super::blocks_use(&mut g, slot, s0, &ctx, super::UseStep::Block);
    assert!(matches!(res, crate::game::blocks::Res::Done(_)));
    assert!(g.player(slot).unwrap().inv.slots[36].is_empty());
    ticks(&mut g, 3);
    assert_eq!(g.world.redstone.comparators.get(&cmp).copied().unwrap_or(0), 1, "bit 0 occupied => comparator 1");

    // Place 2 more shelves (s1, s2) and power all 3 -> side_chain links all 3
    put(&mut g, s1, "oak_shelf[facing=south,powered=false]");
    put(&mut g, s2, "oak_shelf[facing=south,powered=false]");
    put(&mut g, s0.offset(0, 1, 0), "redstone_block");
    put(&mut g, s1.offset(0, 1, 0), "redstone_block");
    put(&mut g, s2.offset(0, 1, 0), "redstone_block");
    ticks(&mut g, 3);
    let chain = crate::game::blocks::shelf::connected_blocks(|q| get_at(&g, q), s1);
    assert_eq!(chain.len(), 3, "3 adjacent powered shelves must form a chain");

    // Put gold in hotbar slot 6, iron in hotbar slot 0 -> powered multi-swap moves them into shelves
    g.player(slot).unwrap().inv.slots[36 + 0] = crate::stack::Stack::new(iron, 3);
    g.player(slot).unwrap().inv.slots[36 + 6] = crate::stack::Stack::new(gold, 4);
    let res = super::blocks_use(&mut g, slot, s1, &ctx, super::UseStep::Block);
    assert!(matches!(res, crate::game::blocks::Res::Done(_)));
    // The diamond that was in s0 slot 0 should now be in player's hotbar!
    let has_diamond = (0..9).any(|i| g.player(slot).unwrap().inv.slots[36 + i].item == diamond);
    assert!(has_diamond, "powered multi-swap must move shelf items into hotbar");
}

#[test]
fn decorated_pot_insert_comparator_and_projectile_shatter() {
    let mut g = setup("pot");
    let o = origin(&g);
    let slot = spawn_test_player(&mut g, [o.x as f64 + 0.5, o.y as f64, o.z as f64 + 2.0]);
    let emerald = rine_data::get().items.by_name("emerald").unwrap().id;

    let ppos = o.offset(0, 0, 0);
    let cmp = o.offset(0, 0, 1);
    put(&mut g, o.offset(0, -1, 1), "stone");
    put(&mut g, ppos, "decorated_pot");
    put(&mut g, cmp, "comparator[facing=north]");
    ticks(&mut g, 3);
    assert_eq!(g.world.redstone.comparators.get(&cmp).copied().unwrap_or(0), 0);

    g.player(slot).unwrap().inv.slots[36] = crate::stack::Stack::new(emerald, 4);
    let ctx = crate::game::blocks::UseCtx {
        item: emerald,
        count: 4,
        damage: 0,
        main_hand: true,
        creative: false,
        sneaking: false,
        face: 1,
        cursor: (0.5, 0.5, 0.5),
        yaw: 0.0,
        pos: [o.x as f64 + 0.5, o.y as f64, o.z as f64 + 2.0],
        can_eat: false,
        other: 0,
        sign: Default::default(),
        compost_override: -1,
        transformer_override: -1,
    };
    let res = super::blocks_use(&mut g, slot, ppos, &ctx, super::UseStep::Block);
    assert!(matches!(res, crate::game::blocks::Res::Done(_)));
    assert_eq!(g.player(slot).unwrap().inv.slots[36].count, 3);
    ticks(&mut g, 3);
    assert_eq!(g.world.redstone.comparators.get(&cmp).copied().unwrap_or(0), 1);

    // Projectile hit shatters pot and spawns brick + emerald drops
    let items_before = g.entities.list.iter().filter(|e| !e.removed).count();
    assert!(super::decorated_pot_projectile_hit_dim(&mut g, rine_world::DimensionId::Overworld, ppos));
    assert!(is_air(get_at(&g, ppos)));
    let items_after = g.entities.list.iter().filter(|e| !e.removed).count();
    assert_eq!(items_after, items_before + 5, "shattering must drop 4 bricks + 1 stored emerald");
}

#[test]
fn conduit_activation_effect_and_potent_sulfur_nausea_launch() {
    let mut g = setup("conduit_sulfur");
    let o = origin(&g);

    // 1. Build 16-block prismarine frame + 3x3x3 water around conduit
    let cpos = o.offset(0, 4, 0);
    for ox in -1..=1 {
        for oy in -1..=1 {
            for oz in -1..=1 {
                put(&mut g, cpos.offset(ox, oy, oz), "water");
            }
        }
    }
    for ox in -2i32..=2 {
        for oy in -2i32..=2 {
            if ox.abs() == 2 || oy.abs() == 2 {
                put(&mut g, cpos.offset(ox, oy, 0), "prismarine");
            }
        }
    }
    put(&mut g, cpos, "conduit[waterlogged=true]");
    let p_slot = spawn_test_player(&mut g, [cpos.x as f64 + 1.5, cpos.y as f64, cpos.z as f64 + 0.5]);
    let p_eid = g.player(p_slot).unwrap().eid;

    // Advance to next multiple of 40 ticks
    let rem = 40 - (g.tick % 40);
    ticks(&mut g, rem as u32 + 1);
    assert!(
        g.cs.effect.effects.get(&p_eid).is_some_and(|l| l.iter().any(|e| e.id == "minecraft:conduit_power")),
        "active conduit must grant Conduit Power to underwater player"
    );

    // 2. Potent sulfur wet -> applies Nausea every 10 ticks; erupting -> launches entity upward
    let spos = o.offset(10, 4, 0);
    put(&mut g, spos, "potent_sulfur[potent_sulfur_state=wet]");
    put(&mut g, spos.offset(0, 1, 0), "water");
    put(&mut g, spos.offset(0, 2, 0), "air");
    let s_slot = spawn_test_player(&mut g, [spos.x as f64 + 0.5, spos.y as f64 + 1.0, spos.z as f64 + 0.5]);
    let s_eid = g.player(s_slot).unwrap().eid;
    ticks(&mut g, 12);
    assert!(
        g.cs.effect.effects.get(&s_eid).is_some_and(|l| l.iter().any(|e| e.id == "minecraft:nausea")),
        "wet potent sulfur must apply nausea within 3 blocks"
    );

    // Switch to continuous eruption -> launches zombie entity upward
    put(&mut g, spos, "potent_sulfur[potent_sulfur_state=continuous]");
    let z_ty = rine_data::get().entities.id("minecraft:zombie").unwrap() as u16;
    let z_eid = entity::spawn_mob_in(&mut g, rine_world::DimensionId::Overworld, z_ty, [spos.x as f64 + 0.5, spos.y as f64 + 2.0, spos.z as f64 + 0.5]);
    if let Some(i) = g.entities.slot_of(z_eid) {
        g.entities.list[i].vel[1] = 0.0;
    }
    ticks(&mut g, 1);
    let vy = g.entities.get(z_eid).map(|e| e.vel[1]).unwrap_or(0.0);
    assert!(vy > 0.05, "erupting potent sulfur must launch entities upward (got vy={vy})");
}

#[test]
fn projectile_hits_target_dripleaf_and_bell_resonate_raiders() {
    let mut g = setup("proj_hits");
    let o = origin(&g);

    // 1. Target block hit at dead center with arrow -> power=15 for 20 ticks
    let tpos = o.offset(0, 0, 0);
    put(&mut g, tpos, "target");
    ticks(&mut g, 1);
    let hit_center = [tpos.x as f64 + 0.5, tpos.y as f64 + 0.5, tpos.z as f64];
    assert!(super::on_projectile_block_hit_dim(&mut g, rine_world::DimensionId::Overworld, tpos, NORTH, hit_center, true));
    assert_eq!(get(get_at(&g, tpos), P::Power), 15, "center arrow hit must produce power 15");
    ticks(&mut g, 19);
    assert_eq!(get(get_at(&g, tpos), P::Power), 15, "arrow hit holds power for 20 ticks");
    ticks(&mut g, 2);
    assert_eq!(get(get_at(&g, tpos), P::Power), 0, "target resets to 0 after 20 ticks");

    // 2. Big dripleaf hit by projectile -> tilt=full
    let dpos = o.offset(4, 1, 0);
    put(&mut g, o.offset(4, 0, 0), "dirt");
    put(&mut g, dpos, "big_dripleaf[facing=north,tilt=none]");
    ticks(&mut g, 1);
    assert!(super::on_projectile_block_hit_dim(
        &mut g,
        rine_world::DimensionId::Overworld,
        dpos,
        NORTH,
        [dpos.x as f64 + 0.5, dpos.y as f64 + 0.8, dpos.z as f64],
        true,
    ));
    assert_eq!(rine_data::get().blocks.get_prop(get_at(&g, dpos), "tilt"), Some("full"));

    // 3. Bell hit by projectile -> rings, resonates with nearby pillager, applies Glowing after 45 ticks
    let bpos = o.offset(8, 1, 0);
    put(&mut g, o.offset(8, 0, 0), "stone");
    put(&mut g, bpos, "bell[attachment=floor,facing=north]");
    let pillager_ty = rine_data::get().entities.id("minecraft:pillager").unwrap() as u16;
    let peid = entity::spawn_mob_in(
        &mut g,
        rine_world::DimensionId::Overworld,
        pillager_ty,
        [bpos.x as f64 + 5.0, bpos.y as f64, bpos.z as f64 + 0.5],
    );
    ticks(&mut g, 1);
    assert!(super::on_projectile_block_hit_dim(
        &mut g,
        rine_world::DimensionId::Overworld,
        bpos,
        NORTH,
        [bpos.x as f64 + 0.5, bpos.y as f64 + 0.5, bpos.z as f64],
        true,
    ));
    // 5 ticks to start resonating + 40 ticks resonation + 1 tick finish = 46 ticks
    ticks(&mut g, 47);
    assert!(
        g.cs.effect.effects.get(&peid).is_some_and(|l| l.iter().any(|e| e.id == "minecraft:glowing")),
        "bell resonance must apply Glowing to nearby raider"
    );
}

#[test]
fn cauldron_bottles_washing_and_entity_inside_extinguish_and_lava() {
    let mut g = setup("cauldron_full");
    let o = origin(&g);
    let cpos = o.offset(0, 1, 0);
    put(&mut g, o, "stone");
    put(&mut g, cpos, "cauldron");
    let slot = spawn_test_player(&mut g, [cpos.x as f64 + 0.5, cpos.y as f64 + 0.3, cpos.z as f64 + 0.5]);

    // 1. Water potion fills empty cauldron to level 1 -> glass bottle
    let potion_id = crate::game::blocks::item_id("potion");
    let bottle_id = crate::game::blocks::item_id("glass_bottle");
    let mut water_pot = crate::stack::Stack::new(potion_id, 1);
    water_pot.set_component_nbt(
        crate::components::ids().potion_contents,
        rine_protocol::nbt::Tag::compound().with("potion", rine_protocol::nbt::Tag::String("minecraft:water".into())),
    );
    g.player(slot).unwrap().inv.slots[36] = water_pot.clone();
    let cst = get_at(&g, cpos);
    assert!(crate::game::blocks::cauldron::interact_cauldron(&mut g, slot, 36, cpos, cst, &water_pot));
    assert_eq!(rine_data::get().blocks.block_of(get_at(&g, cpos)).name, "minecraft:water_cauldron");
    assert_eq!(rine_data::get().blocks.get_prop(get_at(&g, cpos), "level"), Some("1"));
    assert_eq!(g.player(slot).unwrap().inv.slots[36].item, bottle_id);

    // 2. Empty glass bottle takes water back -> empty cauldron + water potion
    let bottle = g.player(slot).unwrap().inv.slots[36].clone();
    let cst = get_at(&g, cpos);
    assert!(crate::game::blocks::cauldron::interact_cauldron(&mut g, slot, 36, cpos, cst, &bottle));
    assert_eq!(rine_data::get().blocks.block_of(get_at(&g, cpos)).name, "minecraft:cauldron");
    assert_eq!(g.player(slot).unwrap().inv.slots[36].item, potion_id);

    // 3. Burning player in level-2 water cauldron is extinguished and level drops to 1
    put(&mut g, cpos, "water_cauldron[level=2]");
    g.player(slot).unwrap().fire_ticks = 100;
    ticks(&mut g, 1);
    assert_eq!(g.player(slot).unwrap().fire_ticks, 0, "water cauldron must extinguish burning player");
    assert_eq!(rine_data::get().blocks.get_prop(get_at(&g, cpos), "level"), Some("1"));

    // 4. Burning player in level-2 powder_snow_cauldron melts it into level-1 water_cauldron
    put(&mut g, cpos, "powder_snow_cauldron[level=2]");
    g.player(slot).unwrap().fire_ticks = 100;
    ticks(&mut g, 1);
    assert_eq!(g.player(slot).unwrap().fire_ticks, 0);
    assert_eq!(rine_data::get().blocks.block_of(get_at(&g, cpos)).name, "minecraft:water_cauldron");
    assert_eq!(rine_data::get().blocks.get_prop(get_at(&g, cpos), "level"), Some("1"));

    // 5. Lava cauldron clears freeze, ignites player, and deals lava damage
    put(&mut g, cpos, "lava_cauldron");
    {
        let p = g.player(slot).unwrap();
        p.client_loaded = true;
        p.client_loaded_timeout = 0;
        p.spawn_invulnerable_time = 0;
        p.ticks_frozen = 60;
        p.fire_ticks = 0;
        p.health = 20.0;
    }
    ticks(&mut g, 1);
    let p = g.player(slot).unwrap();
    assert_eq!(p.ticks_frozen, 0, "lava cauldron must clear freeze");
    assert!(p.fire_ticks >= 299, "lava cauldron must ignite player");
    assert!(p.health < 20.0, "lava cauldron must hurt player");
}

#[test]
fn scaffolding_extension_and_snow_push_entities_up_and_neighbors_and_buckets() {
    let mut g = setup("batch2_mechanics");
    let o = origin(&g);

    // 1. Scaffolding extension via right-click + 7th overhanging block falls as FallingBlockEntity
    put(&mut g, o, "stone");
    let base = o.offset(0, 1, 0);
    let sc_item = crate::game::blocks::item_id("scaffolding");
    let slot = spawn_test_player(&mut g, [o.x as f64 + 0.5, o.y as f64 + 1.0, o.z as f64 + 4.0]);
    g.player(slot).unwrap().inv.slots[36] = crate::stack::Stack::new(sc_item, 16);
    put(&mut g, base, "scaffolding[bottom=false,distance=0,waterlogged=false]");
    for x in 1..=6 {
        put(&mut g, o.offset(x, 1, 0), &format!("scaffolding[bottom=true,distance={x},waterlogged=false]"));
    }
    ticks(&mut g, 2);
    // Click TOP of base facing east (yaw = -90) -> extends horizontally to x=7
    let uctx = crate::game::blocks::UseCtx {
        item: sc_item,
        count: 16,
        damage: 0,
        main_hand: true,
        creative: false,
        sneaking: false,
        face: UP,
        cursor: (0.5, 1.0, 0.5),
        yaw: -90.0,
        pos: [o.x as f64 + 0.5, o.y as f64 + 1.0, o.z as f64 + 4.0],
        can_eat: false,
        other: 0,
        sign: Default::default(),
        compost_override: -1,
        transformer_override: -1,
    };
    let res = super::blocks_use(&mut g, slot, base, &uctx, super::UseStep::Block);
    assert!(matches!(res, crate::game::blocks::Res::Done(_)));
    let pos7 = o.offset(7, 1, 0);
    assert!(crate::game::blocks::scaffolding::is_scaffolding(get_at(&g, pos7)));
    ticks(&mut g, 2);
    assert_eq!(get_at(&g, pos7), 0, "7th horizontal scaffolding must collapse after 1 tick");

    // 2. SnowLayerBlock.pushEntitiesUp lifts player standing inside growing snow layer
    let spos = o.offset(0, 1, 6);
    put(&mut g, o.offset(0, 0, 6), "stone");
    put(&mut g, spos, "snow[layers=2]");
    g.player(slot).unwrap().pos = [spos.x as f64 + 0.5, spos.y as f64 + 0.125, spos.z as f64 + 0.5];
    super::with_engine_dim(&mut g, rine_world::DimensionId::Overworld, None, |_rs, l| {
        crate::game::blocks::snow::push_entities_up(l, spos, 2, 3);
    });
    assert!((g.player(slot).unwrap().pos[1] - (spos.y as f64 + 0.25)).abs() < 1e-6);

    // 3. Neighbors BlockTags: removing water next to sugar_cane pops sugar_cane; placing stone next to cactus pops cactus
    let sc_base = o.offset(4, 0, 6);
    let sc_water = o.offset(5, 0, 6);
    let sc_pos = o.offset(4, 1, 6);
    put(&mut g, sc_base, "sand");
    put(&mut g, sc_water, "water[level=0]");
    put(&mut g, sc_pos, "sugar_cane");
    crate::game::neighbors::settle(&mut g);
    assert_eq!(rine_data::get().blocks.block_of(get_at(&g, sc_pos)).name, "minecraft:sugar_cane");
    put(&mut g, sc_water, "air");
    crate::game::neighbors::settle(&mut g);
    assert_eq!(get_at(&g, sc_pos), 0, "sugar_cane must break when adjacent water is removed");

    let cac_base = o.offset(8, 0, 6);
    let cac_pos = o.offset(8, 1, 6);
    put(&mut g, cac_base, "sand");
    put(&mut g, cac_pos, "cactus");
    crate::game::neighbors::settle(&mut g);
    assert_eq!(rine_data::get().blocks.block_of(get_at(&g, cac_pos)).name, "minecraft:cactus");
    put(&mut g, cac_pos.offset(1, 0, 0), "stone");
    crate::game::neighbors::settle(&mut g);
    assert_eq!(get_at(&g, cac_pos), 0, "cactus must break when solid block is placed next to it");

    // 4. Powder snow bucket scoop + place, and axolotl mob bucket spawn
    let ps_pos = o.offset(12, 1, 6);
    put(&mut g, o.offset(12, 0, 6), "stone");
    put(&mut g, ps_pos, "powder_snow");
    {
        let p = g.player(slot).unwrap();
        p.pos = [ps_pos.x as f64 + 0.5, ps_pos.y as f64 + 1.0, ps_pos.z as f64 + 0.5];
        p.yaw = 0.0;
        p.pitch = 90.0; // looking straight down at powder_snow
        p.held = 0;
        p.inv.slots[36] = crate::stack::Stack::new(crate::game::blocks::item_id("bucket"), 1);
    }
    assert!(crate::game::fluids::use_bucket(&mut g, slot, 0));
    assert_eq!(get_at(&g, ps_pos), 0, "empty bucket must scoop powder_snow");
    assert_eq!(g.player(slot).unwrap().inv.slots[36].item, crate::game::blocks::item_id("powder_snow_bucket"));
    // Place powder_snow back on stone below
    assert!(crate::game::fluids::use_bucket(&mut g, slot, 0));
    assert_eq!(rine_data::get().blocks.block_of(get_at(&g, ps_pos)).name, "minecraft:powder_snow");
    assert_eq!(g.player(slot).unwrap().inv.slots[36].item, crate::game::blocks::item_id("bucket"));

    // Axolotl bucket places water and spawns persistent axolotl entity
    let ax_pos = o.offset(14, 1, 6);
    put(&mut g, o.offset(14, 0, 6), "stone");
    put(&mut g, ax_pos, "air");
    {
        let p = g.player(slot).unwrap();
        p.pos = [ax_pos.x as f64 + 0.5, ax_pos.y as f64 + 1.0, ax_pos.z as f64 + 0.5];
        p.pitch = 90.0;
        p.inv.slots[36] = crate::stack::Stack::new(crate::game::blocks::item_id("axolotl_bucket"), 1);
    }
    let before_ents = g.entities.list.len();
    assert!(crate::game::fluids::use_bucket(&mut g, slot, 0));
    assert_eq!(rine_data::get().blocks.block_of(get_at(&g, ax_pos)).name, "minecraft:water");
    assert!(g.entities.list.len() > before_ents, "axolotl_bucket must spawn axolotl");
    let ax_ty = rine_data::get().entities.id("minecraft:axolotl").unwrap() as u16;
    assert!(g.entities.list[before_ents..].iter().any(|e| e.ty == ax_ty));
}

#[test]
fn creaking_heart_night_awake_spawn_comparator_and_resin_spread() {
    let mut g = setup("creaking_heart");
    let o = origin(&g);
    let hpos = o.offset(0, 2, 0);
    // Solid floor across the full 33x33 creaking spawn search box (`find_creaking_spawn`: -16..=16)
    // so creaking spawn finds valid ground deterministically.
    for dx in -16..=16 {
        for dz in -16..=16 {
            put(&mut g, o.offset(dx, -1, dz), "stone");
        }
    }
    // Pale oak log vertical pillar flanking the creaking heart
    put(&mut g, o.offset(0, 0, 0), "pale_oak_log[axis=y]");
    put(&mut g, o.offset(0, 1, 0), "pale_oak_log[axis=y]");
    put(&mut g, hpos, "creaking_heart[axis=y,creaking_heart_state=uprooted,natural=true]");
    put(&mut g, o.offset(0, 3, 0), "pale_oak_log[axis=y]");
    put(&mut g, o.offset(0, 4, 0), "pale_oak_log[axis=y]");
    // Comparator reading the creaking heart from the east
    let cmp_pos = hpos.offset(1, 0, 0);
    put(&mut g, hpos.offset(1, -1, 0), "stone");
    put(&mut g, cmp_pos, "comparator[facing=west,mode=compare,powered=false]");
    let _slot = spawn_test_player(&mut g, [hpos.x as f64 + 4.0, o.y as f64 + 1.0, hpos.z as f64 + 0.5]);

    // Daytime -> becomes dormant, no creaking spawned
    g.day_time = 6000;
    g.cs.world.weather.thundering = false;
    ticks(&mut g, 25);
    assert_eq!(
        rine_data::get().blocks.get_prop(get_at(&g, hpos), "creaking_heart_state"),
        Some("dormant"),
        "aligned heart during day must be dormant"
    );

    // Nighttime -> becomes awake, spawns a creaking, comparator emits > 0
    g.day_time = 15000;
    ticks(&mut g, 45);
    assert_eq!(
        rine_data::get().blocks.get_prop(get_at(&g, hpos), "creaking_heart_state"),
        Some("awake"),
        "aligned heart at night must become awake"
    );
    let hr = g.blocks.creaking_hearts.get(rine_world::DimensionId::Overworld, hpos);
    assert!(hr.and_then(|h| h.creaking_eid).is_some(), "awake heart with nearby player must spawn a creaking");
    let sig = hr.map_or(0, |h| h.output_signal);
    assert!(sig > 0, "comparator signal must be non-zero when creaking is active (got {sig})");

    // Hurting the creaking triggers resin_clump spreading onto adjacent pale_oak_log faces
    super::be_runtime::on_creaking_hurt(&mut g, rine_world::DimensionId::Overworld, hpos);
    let mut resin_found = 0usize;
    for dx in -3..=3 {
        for dy in -3..=3 {
            for dz in -3..=3 {
                let st = get_at(&g, hpos.offset(dx, dy, dz));
                if rine_data::get().blocks.block_of(st).name == "minecraft:resin_clump" {
                    resin_found += 1;
                }
            }
        }
    }
    assert!(resin_found >= 1, "on_creaking_hurt must spread resin_clump onto nearby pale_oak_logs");
}

#[test]
fn beehive_tick_nectar_honey_campfire_sedation_and_sapling_nest() {
    let mut g = setup("beehive_full");
    let o = origin(&g);
    let hpos = o.offset(0, 2, 0);
    put(&mut g, hpos, "beehive[facing=south,honey_level=0]");
    g.day_time = 6000;
    g.cs.world.weather.raining = false;

    // 1. Add a bee carrying nectar with short min_ticks_in_hive -> exits and increments honey_level
    let mut occ = crate::game::blocks::beehive::BeeOccupant::with_nectar(true, 0);
    occ.min_ticks_in_hive = 5;
    assert!(super::be_runtime::beehive_add_occupant(&mut g, rine_world::DimensionId::Overworld, hpos, occ));
    let before_ents = g.entities.list.len();
    ticks(&mut g, 8);
    assert!(g.entities.list.len() > before_ents, "bee must exit beehive after min_ticks_in_hive");
    assert!(
        crate::game::blocks::beehive::honey_level(get_at(&g, hpos)) >= 1,
        "bee with nectar exiting must increment honey_level"
    );

    // 2. Harvest honey_level=5 WITH lit campfire below -> sedated, bees stay inside, drops 3 honeycombs
    put(&mut g, hpos.offset(0, -1, 0), "campfire[lit=true,facing=north,signal_fire=false,waterlogged=false]");
    put(&mut g, hpos, "beehive[facing=south,honey_level=5]");
    let mut occ2 = crate::game::blocks::beehive::BeeOccupant::with_nectar(false, 0);
    occ2.min_ticks_in_hive = 9999;
    assert!(super::be_runtime::beehive_add_occupant(&mut g, rine_world::DimensionId::Overworld, hpos, occ2));

    let slot = spawn_test_player(&mut g, [hpos.x as f64 + 0.5, o.y as f64 + 1.0, hpos.z as f64 + 2.0]);
    let shears_id = crate::game::blocks::item_id("shears");
    let uctx = crate::game::blocks::UseCtx {
        item: shears_id,
        count: 1,
        damage: 0,
        main_hand: true,
        creative: false,
        sneaking: false,
        face: SOUTH,
        cursor: (0.5, 0.5, 1.0),
        yaw: 0.0,
        pos: [hpos.x as f64 + 0.5, o.y as f64 + 1.0, hpos.z as f64 + 2.0],
        can_eat: false,
        other: 0,
        sign: Default::default(),
        compost_override: -1,
        transformer_override: -1,
    };
    let bee_ty = rine_data::get().entities.id("minecraft:bee").unwrap() as u16;
    let bees_before = g.entities.list.iter().filter(|e| !e.removed && e.ty == bee_ty).count();
    let res = super::blocks_use(&mut g, slot, hpos, &uctx, super::UseStep::Block);
    assert!(matches!(res, crate::game::blocks::Res::Done(_)));
    assert_eq!(crate::game::blocks::beehive::honey_level(get_at(&g, hpos)), 0);
    let bees_after_sedated = g.entities.list.iter().filter(|e| !e.removed && e.ty == bee_ty).count();
    assert_eq!(bees_after_sedated, bees_before, "campfire sedation must keep bees inside hive");

    // 3. Harvest honey_level=5 WITHOUT campfire -> releases angry bee targeting player
    put(&mut g, hpos.offset(0, -1, 0), "air");
    put(&mut g, hpos, "beehive[facing=south,honey_level=5]");
    let res2 = super::blocks_use(&mut g, slot, hpos, &uctx, super::UseStep::Block);
    assert!(matches!(res2, crate::game::blocks::Res::Done(_)));
    let bees_after_unsedated = g.entities.list.iter().filter(|e| !e.removed && e.ty == bee_ty).count();
    assert_eq!(bees_after_unsedated, bees_before + 1, "unsedated harvest must release occupant bee");
    let angry = g.entities.list.iter().any(|e| {
        !e.removed
            && e.ty == bee_ty
            && matches!(&e.kind, entity::Kind::Mob(m) if matches!(m.target, Some(entity::ai::sense::MobTarget::Player(s)) if s == slot))
    });
    assert!(angry, "released bee from unsedated harvest must target the player");

    // 4. SaplingBlock: oak sapling next to flower generates bee_nest populated with 2..=3 bees in NBT
    let mut found_nest_with_bees = false;
    for attempt in 0..80 {
        let base = o.offset(16, 0, 16);
        for dx in -3..=3 {
            for dz in -3..=3 {
                put(&mut g, base.offset(dx, 0, dz), "grass_block");
                for dy in 1..=12 {
                    put(&mut g, base.offset(dx, dy, dz), "air");
                }
            }
        }
        put(&mut g, base.offset(1, 1, 0), "poppy");
        let spos = base.offset(0, 1, 0);
        put(&mut g, spos, "oak_sapling[stage=1]");
        let sst = get_at(&g, spos);
        let mut rng = crate::game::blocks::Rng::new(1000 + attempt as u64);
        super::with_engine_dim(&mut g, rine_world::DimensionId::Overworld, None, |rs, l| {
            crate::game::blocks::sapling::advance_tree(rs, l, sst, spos, &mut rng);
        });
        for dx in -2..=2 {
            for dy in 1..=6 {
                for dz in -2..=2 {
                    let p = base.offset(dx, dy, dz);
                    if rine_data::get().blocks.block_of(get_at(&g, p)).name == "minecraft:bee_nest" {
                        let cp = rine_world::ChunkPos::new(p.x >> 4, p.z >> 4);
                        if let Some(sc) = g.dim_world(rine_world::DimensionId::Overworld).chunks.get(&cp) {
                            if let Some(be) = crate::game::blockent::find(&sc.chunk, p) {
                                let d = crate::game::blocks::beehive::BeehiveData::from_nbt(be.nbt.as_ref());
                                if (2..=3).contains(&d.bees.len()) {
                                    found_nest_with_bees = true;
                                }
                            }
                        }
                    }
                }
            }
        }
        if found_nest_with_bees {
            break;
        }
    }
    assert!(found_nest_with_bees, "oak sapling next to flower must generate bee_nest populated with 2..=3 bees");
}

#[test]
fn piston_moves_entities_slime_bounce_and_honey_carry() {
    let mut g = setup("piston_entities");
    let o = origin(&g);

    // 1. Upward piston with slime_block bounces a zombie upward
    let p_pos = o.offset(0, 1, 0);
    let sl_pos = o.offset(0, 2, 0);
    put(&mut g, p_pos, "piston[facing=up,extended=false]");
    put(&mut g, sl_pos, "slime_block");
    let z_ty = rine_data::get().entities.id("minecraft:zombie").unwrap() as u16;
    let zeid = entity::spawn_mob_in(
        &mut g,
        rine_world::DimensionId::Overworld,
        z_ty,
        [sl_pos.x as f64 + 0.5, sl_pos.y as f64 + 1.0, sl_pos.z as f64 + 0.5],
    );
    if let Some(i) = g.entities.slot_of(zeid) {
        g.entities.list[i].vel = [0.0, 0.0, 0.0];
    }
    put(&mut g, p_pos.offset(1, 0, 0), "redstone_block");
    ticks(&mut g, 4);
    let z = g.entities.get(zeid).unwrap();
    assert!(z.pos[1] > sl_pos.y as f64 + 1.2, "slime piston must push zombie upward (got y={})", z.pos[1]);
    assert!(z.vel[1] > 0.2, "slime piston must impart upward bounce velocity (got vy={})", z.vel[1]);

    // 2. Horizontal piston with honey_block carries a grounded player standing on top
    let hp_pos = o.offset(6, 1, 0);
    let hb_pos = o.offset(7, 1, 0);
    put(&mut g, hp_pos, "piston[facing=east,extended=false]");
    put(&mut g, hb_pos, "honey_block");
    let slot = spawn_test_player(&mut g, [hb_pos.x as f64 + 0.5, hb_pos.y as f64 + 1.0, hb_pos.z as f64 + 0.5]);
    g.player(slot).unwrap().on_ground = true;
    let x_before = g.player(slot).unwrap().pos[0];
    put(&mut g, hp_pos.offset(0, 0, 1), "redstone_block");
    ticks(&mut g, 4);
    let x_after = g.player(slot).unwrap().pos[0];
    assert!(x_after > x_before + 0.5, "horizontal honey_block must carry player standing on top (before={x_before}, after={x_after})");
}

#[test]
fn hopper_ejects_into_and_sucks_from_chest_and_hopper_minecart() {
    let mut g = setup("hopper_minecarts");
    // Use an isolated dedicated chunk so global blockinv state never collides with parallel tests
    let cp = rine_world::ChunkPos::new(139, 139);
    let mut ch = rine_world::Chunk::new(cp);
    ch.finish_bulk();
    g.world.chunks.insert(
        cp,
        crate::game::world::ChunkSlot {
            chunk: Box::new(ch),
            frame: None,
            forget_frame: None,
            viewers: Vec::new(),
            idle_since: 0,
            uid: 1,
        },
    );
    let o = BlockPos::new(cp.x * 16 + 2, 215, cp.z * 16 + 2);

    // 1. Hopper pointing east ejects into chest_minecart resting on solid floor at hopper.offset(1, 0, 0)
    let hpos = o.offset(0, 2, 0);
    let cpos = o.offset(1, 2, 0);
    put(&mut g, cpos.offset(0, -1, 0), "stone");
    put(&mut g, hpos, "hopper[facing=east,enabled=true]");
    ticks(&mut g, 1);
    let stick_id = crate::game::blocks::item_id("stick");
    let mut h_items = vec![crate::stack::Stack::EMPTY; 5];
    h_items[0] = crate::stack::Stack::new(stick_id, 1);
    crate::game::containers::set_block_items(&mut g, hpos, h_items);

    let cm_ty = rine_data::get().entities.id("minecraft:chest_minecart").unwrap() as u16;
    let cm_eid = entity::spawn_mob_in(
        &mut g,
        rine_world::DimensionId::Overworld,
        cm_ty,
        [cpos.x as f64 + 0.5, cpos.y as f64 + 0.1, cpos.z as f64 + 0.5],
    );
    ticks(&mut g, 10);
    let decoded = crate::game::containers::entity_store_items(cm_eid, 27);
    assert!(
        decoded.iter().any(|st| !st.is_empty() && st.item == stick_id && st.count == 1),
        "hopper must eject stick into adjacent chest_minecart"
    );

    // 2. Hopper below a hopper_minecart sucks item down from the minecart
    let hpos2 = o.offset(5, 1, 0);
    let mpos2 = o.offset(5, 2, 0);
    put(&mut g, hpos2, "hopper[facing=down,enabled=true]");
    ticks(&mut g, 1);
    let coal_id = crate::game::blocks::item_id("coal");
    let hm_ty = rine_data::get().entities.id("minecraft:hopper_minecart").unwrap() as u16;
    let hm_eid = entity::spawn_mob_in(
        &mut g,
        rine_world::DimensionId::Overworld,
        hm_ty,
        [mpos2.x as f64 + 0.5, mpos2.y as f64 + 0.1, mpos2.z as f64 + 0.5],
    );
    let mut hm_items = vec![crate::stack::Stack::EMPTY; 5];
    hm_items[0] = crate::stack::Stack::new(coal_id, 1);
    crate::game::containers::set_entity_store_items(hm_eid, hm_items);
    ticks(&mut g, 10);
    let sucked = crate::game::containers::block_items(hpos2).unwrap_or_default();
    assert!(
        sucked.iter().any(|st| !st.is_empty() && st.item == coal_id && st.count == 1),
        "hopper must suck coal from hopper_minecart above"
    );
    let _ = crate::game::blockinv::snapshot_and_forget_chunk(cp);
}

#[test]
fn sculk_catalyst_blooms_consumes_xp_and_spreads_sculk() {
    let mut g = setup("sculk_cat");
    let o = origin(&g);
    let dim = rine_world::DimensionId::Overworld;
    // Stone platform beneath catalyst for sculk spread
    for dx in -4..=4 {
        for dz in -4..=4 {
            put(&mut g, o.offset(dx, 0, dz), "stone");
            put(&mut g, o.offset(dx, 1, dz), "air");
        }
    }
    let cat_pos = o.offset(0, 1, 0);
    put(&mut g, cat_pos, "sculk_catalyst[bloom=false]");
    ticks(&mut g, 1);

    let die_pos = [o.x as f64 + 1.5, o.y as f64 + 1.0, o.z as f64 + 0.5];
    let consumed = super::on_entity_die_near_catalyst(&mut g, dim, die_pos, 25, None, None);
    assert!(consumed, "sculk_catalyst within 8 blocks must consume entity death XP");
    assert!(
        crate::game::blocks::props::getb(get_at(&g, cat_pos), crate::game::blocks::props::Pr::Bloom),
        "catalyst must enter bloom=true state immediately"
    );

    // Tick 15 times: bloom clears after 8 ticks and cursors spread sculk/sculk_vein
    ticks(&mut g, 15);
    assert!(
        !crate::game::blocks::props::getb(get_at(&g, cat_pos), crate::game::blocks::props::Pr::Bloom),
        "catalyst bloom must clear after 8 ticks"
    );
    let mut sculk_placed = 0usize;
    for dx in -4..=4 {
        for dy in 0..=2 {
            for dz in -4..=4 {
                let name = rine_data::get().blocks.block_of(get_at(&g, o.offset(dx, dy, dz))).name.as_str();
                if name == "minecraft:sculk" || name == "minecraft:sculk_vein" {
                    sculk_placed += 1;
                }
            }
        }
    }
    assert!(sculk_placed > 0, "sculk_catalyst cursors must convert stone/place sculk_vein");
}

#[test]
fn test_block_and_test_instance_block_runtime() {
    let mut g = setup("test_blk");
    let o = origin(&g);
    let dim = rine_world::DimensionId::Overworld;
    let start_pos = o.offset(0, 1, 0);
    let lamp_pos = o.offset(1, 1, 0);
    put(&mut g, start_pos, "test_block[mode=start]");
    put(&mut g, lamp_pos, "redstone_lamp[lit=false]");
    ticks(&mut g, 1);

    // Triggering START mode emits 1-tick signal=15 and lights adjacent lamp
    assert!(super::trigger_test_block(&mut g, dim, start_pos));
    ticks(&mut g, 1);
    assert!(on(get_at(&g, lamp_pos), P::Lit), "START test_block must emit redstone signal 15 on trigger");

    // After pulse expires, lamp turns off (after 4-tick lamp delay)
    ticks(&mut g, 6);
    assert!(!on(get_at(&g, lamp_pos), P::Lit), "START test_block 1-tick pulse must expire");

    // TestInstanceBlock run resets/triggers START test_block inside its bounding box
    let inst_pos = o.offset(0, 0, -1);
    put(&mut g, inst_pos, "test_instance_block");
    let mut inst = crate::game::blocks::test_block::TestInstanceData::default();
    inst.size = (3, 3, 3);
    inst.test = Some("minecraft:always_pass".to_string());
    let cp = rine_world::ChunkPos::new(inst_pos.x >> 4, inst_pos.z >> 4);
    if let Some(tid) = crate::game::blockent::type_of_block(block(get_at(&g, inst_pos)) as u32) {
        if let Some(cs) = g.world.chunks.get_mut(&cp) {
            crate::game::blockent::upsert_be(&mut cs.chunk, inst_pos, tid, Some(inst.to_nbt()));
        }
    }
    let msg = super::run_test_instance_block(&mut g, dim, inst_pos);
    assert!(matches!(msg.content, rine_protocol::text::Content::Translate { .. }));
}

#[test]
fn experimental_redstone_evaluator_drives_wire_power() {
    let mut g = setup("exp_rs");
    g.world.redstone.experimental_redstone = true;
    let o = origin(&g);
    for x in 0..=8 {
        put(&mut g, o.offset(x, 0, 0), "stone");
        put(&mut g, o.offset(x, 1, 0), if x == 0 { "redstone_block" } else { "redstone_wire" });
    }
    ticks(&mut g, 2);
    for x in 1..=8 {
        let pwr = get(get_at(&g, o.offset(x, 1, 0)), P::Power) as i32;
        assert_eq!(pwr, 16 - x, "experimental evaluator wire power at x={x}");
    }
}

#[test]
fn game_events_trigger_sculk_sensor() {
    let mut g = setup("sculk_ev");
    let o = origin(&g);
    let dim = rine_world::DimensionId::Overworld;
    let sensor = o.offset(0, 1, 0);
    let lever = o.offset(2, 1, 0);
    put(&mut g, o.offset(0, 0, 0), "stone");
    put(&mut g, o.offset(2, 0, 0), "stone");
    put(&mut g, sensor, "sculk_sensor");
    put(&mut g, lever, "lever[face=floor,facing=north,powered=false]");
    ticks(&mut g, 2);

    // Pull lever via redstone engine -> emits BlockActivate GameEvent -> sensor activates
    assert!(super::use_block_dim(&mut g, dim, lever, NORTH));
    ticks(&mut g, 6);
    let phase = rine_data::get().blocks.get_prop(get_at(&g, sensor), "sculk_sensor_phase");
    assert_eq!(phase, Some("active"), "sculk_sensor must activate on lever BlockActivate game event");
}

#[test]
fn block_and_redstone_custom_stats_are_awarded() {
    let mut g = setup("blk_stats");
    let o = origin(&g);
    let dim = rine_world::DimensionId::Overworld;
    let slot = add_test_player(&mut g, "StatTester", [o.x as f64 + 0.5, o.y as f64 + 1.0, o.z as f64 + 2.5]);
    let peid = g.player(slot).unwrap().eid;

    // 1. NoteBlock tune (right click) & play (left click)
    let note_pos = o.offset(0, 1, 0);
    put(&mut g, note_pos, "note_block");
    ticks(&mut g, 1);
    let note_st = get_at(&g, note_pos);
    assert!(super::use_block(&mut g, slot, note_pos, note_st));
    crate::game::blocks::dig::player_action(&mut g, slot, 0, note_pos, NORTH, 1);
    assert_eq!(g.player(slot).unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::TUNE_NOTEBLOCK)), 1);
    assert_eq!(g.player(slot).unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::PLAY_NOTEBLOCK)), 1);

    // 2. Target hit stat
    super::award_target_hit_for_shooter(&mut g, peid);
    assert_eq!(g.player(slot).unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::TARGET_HIT)), 1);

    // 3. Bell ring + Flower pot + Cauldron fill/use via GameLvl actor (with stone floor below so
    //    support-checked blocks like `flower_pot` stay intact on neighbor updates)
    for dx in 0..=3 {
        put(&mut g, o.offset(dx, 0, 0), "stone");
    }
    let bell_pos = o.offset(1, 1, 0);
    put(&mut g, bell_pos, "bell[attachment=floor,facing=north]");
    let pot_pos = o.offset(2, 1, 0);
    put(&mut g, pot_pos, "flower_pot");
    let caul_pos = o.offset(3, 1, 0);
    put(&mut g, caul_pos, "cauldron");
    ticks(&mut g, 1);

    let wb = crate::game::blocks::item_id("water_bucket");
    let eb = crate::game::blocks::item_id("bucket");
    let poppy = crate::game::blocks::item_id("poppy");
    let mut rng = crate::game::blocks::Rng::new(7);
    super::with_engine_dim(&mut g, dim, Some(slot), |rs, l| {
        let mut ctx = crate::game::blocks::UseCtx {
            item: 0,
            count: 0,
            damage: 0,
            main_hand: true,
            creative: false,
            sneaking: false,
            face: NORTH,
            cursor: (0.5, 0.4, 0.5),
            yaw: 0.0,
            pos: [o.x as f64 + 0.5, o.y as f64 + 1.0, o.z as f64 + 2.5],
            can_eat: false,
            other: 0,
            sign: crate::game::blocks::signs::SignSnap::default(),
            compost_override: -1,
            transformer_override: -1,
        };
        let _ = crate::game::blocks::uses::use_without_item(rs, l, super::engine::Lvl::get(l, bell_pos), bell_pos, &ctx, &mut rng);
        ctx.item = poppy;
        ctx.count = 1;
        let _ = crate::game::blocks::uses::use_item_on(rs, l, super::engine::Lvl::get(l, pot_pos), pot_pos, &ctx, &mut rng);
        ctx.item = wb;
        let _ = crate::game::blocks::cauldron::use_item_on(rs, l, super::engine::Lvl::get(l, caul_pos), caul_pos, &ctx, &mut rng);
        ctx.item = eb;
        let _ = crate::game::blocks::cauldron::use_item_on(rs, l, super::engine::Lvl::get(l, caul_pos), caul_pos, &ctx, &mut rng);
    });
    assert_eq!(g.player(slot).unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::BELL_RING)), 1);
    assert_eq!(g.player(slot).unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::POT_FLOWER)), 1);
    assert_eq!(g.player(slot).unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::FILL_CAULDRON)), 1);
    assert_eq!(g.player(slot).unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::USE_CAULDRON)), 1);
}
