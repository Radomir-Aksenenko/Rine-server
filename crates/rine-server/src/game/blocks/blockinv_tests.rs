use super::*;
use crate::game::containers;
use crate::game::redstone::game_tests::setup;

fn st(s: &str) -> u16 {
    rine_data::get().blocks.parse_state(s).unwrap_or_else(|| panic!("state {s}"))
}
fn put(g: &mut Game, p: BlockPos, s: &str) {
    g.world.set_block(p, st(s));
}
fn ticks(g: &mut Game, n: u32) {
    for _ in 0..n {
        g.do_tick();
    }
}
fn item(n: &str) -> u32 {
    crate::game::items::id(n).unwrap()
}
fn count(g: &Game, p: BlockPos) -> i32 {
    let _ = g;
    containers::block_items(p).map(|v| v.iter().map(|s| s.count).sum()).unwrap_or(0)
}
/// Each test uses its own spot: the typed container state is one table
/// for the process, shared by tests running in parallel.
fn base(g: &mut Game, k: i32) -> BlockPos {
    let o = BlockPos::new(g.spawn[0] as i32 - 4 + 4 * k, 200, g.spawn[2] as i32 - 4);
    for x in -3..=6 {
        for z in -3..=6 {
            put(g, o.offset(x, -1, z), "stone");
        }
    }
    ticks(g, 1);
    o
}

#[test]
fn hopper_moves_one_item_every_8_ticks() {
    let mut g = setup("hopper");
    let o = base(&mut g, 0);
    let (top, hop, bottom) = (o.offset(0, 2, 0), o.offset(0, 1, 0), o);
    put(&mut g, bottom, "chest");
    put(&mut g, hop, "hopper[facing=down]");
    put(&mut g, top, "chest");
    ticks(&mut g, 1);
    let mut v = vec![Stack::EMPTY; 27];
    v[0] = Stack::new(item("cobblestone"), 10);
    containers::set_block_items(&mut g, top, v);
    // first pull right away, then the hopper pushes and pulls every 8 ticks
    ticks(&mut g, 1);
    assert_eq!(count(&g, top), 9);
    assert_eq!(count(&g, hop), 1);
    ticks(&mut g, 7);
    assert_eq!(count(&g, bottom), 0, "cooldown 8");
    ticks(&mut g, 1);
    assert_eq!(count(&g, bottom), 1);
    assert_eq!(count(&g, top), 8);
    ticks(&mut g, 8 * 20);
    assert_eq!(count(&g, bottom), 10);
    assert_eq!(count(&g, top) + count(&g, hop), 0);
}

#[test]
fn powered_hopper_stops() {
    let mut g = setup("hopper-off");
    let o = base(&mut g, 1);
    let (top, hop) = (o.offset(0, 1, 0), o);
    put(&mut g, hop, "hopper[facing=down]");
    put(&mut g, top, "chest");
    put(&mut g, o.offset(1, 0, 0), "redstone_block");
    ticks(&mut g, 2);
    let mut v = vec![Stack::EMPTY; 27];
    v[3] = Stack::new(item("dirt"), 5);
    containers::set_block_items(&mut g, top, v);
    ticks(&mut g, 20);
    assert_eq!(count(&g, top), 5, "a powered hopper is disabled");
}

#[test]
fn dropper_feeds_the_chest_in_front_on_a_rising_edge() {
    let mut g = setup("dropper");
    let o = base(&mut g, 2);
    let (dr, chest) = (o, o.offset(1, 0, 0));
    put(&mut g, chest, "chest");
    put(&mut g, dr, "dropper[facing=east]");
    ticks(&mut g, 1);
    let mut v = vec![Stack::EMPTY; 9];
    v[4] = Stack::new(item("diamond"), 3);
    containers::set_block_items(&mut g, dr, v);
    put(&mut g, o.offset(-1, 0, 0), "redstone_block");
    ticks(&mut g, 6);
    assert_eq!(count(&g, chest), 1);
    assert_eq!(count(&g, dr), 2);
    ticks(&mut g, 10);
    assert_eq!(count(&g, chest), 1, "one item per edge");
}

#[test]
fn container_items_reach_the_block_entity_nbt_and_back() {
    let mut g = setup("persist");
    let o = base(&mut g, 3);
    put(&mut g, o, "barrel");
    ticks(&mut g, 1);
    let mut v = vec![Stack::EMPTY; 27];
    v[2] = Stack::new(item("iron_ingot"), 7);
    v[26] = Stack::damaged(item("iron_pickaxe"), 1, 9);
    containers::set_block_items(&mut g, o, v.clone());
    ticks(&mut g, 1);
    flush_all(&mut g.world);
    let cp = ChunkPos::new(o.x >> 4, o.z >> 4);
    let nbt = blockent::find(&g.world.chunks[&cp].chunk, o).and_then(|b| b.nbt.clone()).expect("block entity");
    assert_eq!(blockent::items_from_tag(nbt.get("Items").unwrap(), 27), v);
    // forget the typed copy, then load it again from the chunk
    lock_state().chests.remove(&(DimensionId::Overworld, o));
    chunk_loaded(&mut g, cp);
    assert_eq!(containers::block_items(o).unwrap(), v);
}

#[test]
fn chests_join_into_a_double_chest() {
    let mut g = setup("double");
    let o = base(&mut g, 4);
    put(&mut g, o, "chest[facing=north]");
    ticks(&mut g, 1);
    // a second north-facing chest to the east joins as the RIGHT half
    let s = chest_placement(&g, st("chest[facing=north]"), o.offset(1, 0, 0), 1, false);
    assert_eq!(blocks().get_prop(s, "type"), Some("right"));
    g.world.set_block(o.offset(1, 0, 0), s);
    ticks(&mut g, 1);
    let first = g.world.get_block(o.x, o.y, o.z);
    assert_eq!(blocks().get_prop(first, "type"), Some("left"));
    assert_eq!(chest_partner_live(&g, DimensionId::Overworld, o, first).map(|x| x.0), Some(o.offset(1, 0, 0)));
    // removing one half turns the other single again
    put(&mut g, o.offset(1, 0, 0), "air");
    ticks(&mut g, 1);
    assert_eq!(blocks().get_prop(g.world.get_block(o.x, o.y, o.z), "type"), Some("single"));
}

#[test]
fn breaking_full_chest_splits_stacks_with_zero_pickup_delay() {
    let mut g = setup("chest-scatter");
    let o = base(&mut g, 6);
    let chest_st = st("chest");
    g.world.set_block(o, chest_st);
    ticks(&mut g, 1);
    let cobble = item("cobblestone");
    let dirt = item("dirt");
    let mut inv = vec![Stack::EMPTY; 27];
    inv[0] = Stack::new(cobble, 64);
    inv[1] = Stack::new(dirt, 64);
    containers::set_block_items(&mut g, o, inv);

    let before = g.entities.list.len();
    containers::block_removed(&mut g, o, chest_st);
    let spawned: Vec<_> = g.entities.list[before..].iter().collect();
    assert!(spawned.len() >= 6, "two 64-stacks must split into >=6 chunks, got {}", spawned.len());
    let mut got_cobble = 0;
    let mut got_dirt = 0;
    for e in &spawned {
        match &e.kind {
            Kind::Item { stack, pickup_delay, health } => {
                assert_eq!(*pickup_delay, 0, "Containers.dropItemStack leaves pickupDelay=0");
                assert_eq!(*health, 5);
                assert!(stack.count >= 1 && stack.count <= 30);
                assert!(e.pos[0] >= o.x as f64 + 0.125 && e.pos[0] <= o.x as f64 + 0.875);
                assert!(e.pos[1] >= o.y as f64 && e.pos[1] <= o.y as f64 + 0.75);
                assert!(e.pos[2] >= o.z as f64 + 0.125 && e.pos[2] <= o.z as f64 + 0.875);
                if stack.item == cobble { got_cobble += stack.count; }
                if stack.item == dirt { got_dirt += stack.count; }
            }
            other => panic!("expected item entity, got {other:?}"),
        }
    }
    assert_eq!(got_cobble, 64);
    assert_eq!(got_dirt, 64);
}

#[test]
fn tnt_explosion_drops_chest_contents_and_preserves_shulker_data() {
    let mut g = setup("tnt-containers");
    let o = base(&mut g, 7);
    let chest_pos = o.offset(1, 0, 0);
    let shulker_pos = o.offset(-1, 0, 0);
    put(&mut g, chest_pos, "chest");
    put(&mut g, shulker_pos, "red_shulker_box");
    ticks(&mut g, 1);

    let gold = item("gold_ingot");
    let emerald = item("emerald");
    let mut cv = vec![Stack::EMPTY; 27];
    cv[0] = Stack::new(gold, 40);
    containers::set_block_items(&mut g, chest_pos, cv);
    let mut sv = vec![Stack::EMPTY; 27];
    sv[0] = Stack::new(emerald, 12);
    containers::set_block_items(&mut g, shulker_pos, sv);
    ticks(&mut g, 1);

    g.pending_blasts.push_back([o.x as f64 + 0.5, o.y as f64 + 0.5, o.z as f64 + 0.5]);
    crate::game::explosion::process_pending(&mut g);

    let total_gold: i32 = g.entities.list.iter().filter_map(|e| match &e.kind {
        Kind::Item { stack, .. } if !e.removed && stack.item == gold => Some(stack.count),
        _ => None,
    }).sum();
    assert_eq!(total_gold, 40, "TNT must scatter chest contents");

    let shulker_item = item("red_shulker_box");
    let shulker_ent = g.entities.list.iter().find(|e| matches!(&e.kind, Kind::Item { stack, .. } if !e.removed && stack.item == shulker_item));
    let Some(se) = shulker_ent else { panic!("TNT must drop shulker box item with contents") };
    let Kind::Item { stack, .. } = &se.kind else { unreachable!() };
    let inner = stack.container_items(27).expect("shulker drop must retain minecraft:container");
    assert_eq!(inner[0].item, emerald);
    assert_eq!(inner[0].count, 12);
}

#[test]
fn waterlogging_slab_merge_and_two_block_breaking_parity() {
    let mut g = setup("wl-slabs-beds");
    let o = base(&mut g, 8);
    let b = blocks();
    let water = b.default_state("minecraft:water");

    // 1. Placing a slab inside water source sets waterlogged=true
    let wp = o.offset(0, 1, 0);
    g.world.set_block(wp, water);
    let slab_def = b.default_state("oak_slab");
    let placed = crate::game::place::placement_state(&g, slab_def, wp, 1, (0.5, 0.2, 0.5), 0.0, 0.0).unwrap();
    assert_eq!(b.get_prop(placed, "type"), Some("bottom"));
    assert_eq!(b.get_prop(placed, "waterlogged"), Some("true"));

    // 2. Merging into a double slab clears waterlogged=false
    g.world.set_block(wp, placed);
    let merged = crate::game::place::placement_state(&g, slab_def, wp, 2, (0.5, 0.8, 0.5), 0.0, 0.0).unwrap();
    assert_eq!(b.get_prop(merged, "type"), Some("double"));
    assert_eq!(b.get_prop(merged, "waterlogged"), Some("false"));

    // 3. Breaking a waterlogged slab leaves water source behind
    g.world.set_block(wp, placed);
    crate::game::interact::break_block(&mut g, usize::MAX, wp, true);
    assert_eq!(g.world.get_block(wp.x, wp.y, wp.z), water);

    // 4. Breaking upper half of oak_door breaks both halves and drops 1 door in survival
    let door_lo = o.offset(2, 1, 0);
    let door_hi = o.offset(2, 2, 0);
    put(&mut g, door_lo, "oak_door[half=lower,facing=north]");
    put(&mut g, door_hi, "oak_door[half=upper,facing=north]");
    let door_item = item("oak_door");
    let before_doors: i32 = g.entities.list.iter().filter_map(|e| match &e.kind {
        Kind::Item { stack, .. } if !e.removed && stack.item == door_item => Some(stack.count),
        _ => None,
    }).sum();
    crate::game::interact::break_block(&mut g, usize::MAX, door_hi, true);
    assert_eq!(g.world.get_block(door_lo.x, door_lo.y, door_lo.z), 0);
    assert_eq!(g.world.get_block(door_hi.x, door_hi.y, door_hi.z), 0);
    let after_doors: i32 = g.entities.list.iter().filter_map(|e| match &e.kind {
        Kind::Item { stack, .. } if !e.removed && stack.item == door_item => Some(stack.count),
        _ => None,
    }).sum();
    assert_eq!(after_doors - before_doors, 1, "mining upper half of door in survival must drop 1 door");

    // 5. Breaking foot of bed breaks both halves and drops 1 bed in survival (and 0 in creative)
    let bed_foot = o.offset(4, 1, 0);
    let bed_head = o.offset(4, 1, -1);
    put(&mut g, bed_foot, "red_bed[part=foot,facing=north]");
    put(&mut g, bed_head, "red_bed[part=head,facing=north]");
    let bed_item = item("red_bed");
    let before_beds: i32 = g.entities.list.iter().filter_map(|e| match &e.kind {
        Kind::Item { stack, .. } if !e.removed && stack.item == bed_item => Some(stack.count),
        _ => None,
    }).sum();
    crate::game::interact::break_block(&mut g, usize::MAX, bed_foot, true);
    assert_eq!(g.world.get_block(bed_foot.x, bed_foot.y, bed_foot.z), 0);
    assert_eq!(g.world.get_block(bed_head.x, bed_head.y, bed_head.z), 0);
    let after_beds: i32 = g.entities.list.iter().filter_map(|e| match &e.kind {
        Kind::Item { stack, .. } if !e.removed && stack.item == bed_item => Some(stack.count),
        _ => None,
    }).sum();
    assert_eq!(after_beds - before_beds, 1, "mining foot of bed in survival must drop 1 bed");

    put(&mut g, bed_foot, "red_bed[part=foot,facing=north]");
    put(&mut g, bed_head, "red_bed[part=head,facing=north]");
    crate::game::interact::break_block(&mut g, usize::MAX, bed_foot, false);
    assert_eq!(g.world.get_block(bed_foot.x, bed_foot.y, bed_foot.z), 0);
    assert_eq!(g.world.get_block(bed_head.x, bed_head.y, bed_head.z), 0);
    let after_creative_beds: i32 = g.entities.list.iter().filter_map(|e| match &e.kind {
        Kind::Item { stack, .. } if !e.removed && stack.item == bed_item => Some(stack.count),
        _ => None,
    }).sum();
    assert_eq!(after_creative_beds, after_beds, "creative break of bed must drop nothing");
}

fn spawn_test_player(g: &mut Game, name: &str, pos: [f64; 3]) -> (usize, tokio::sync::mpsc::UnboundedReceiver<crate::net::Out>, crossbeam_channel::Sender<bytes::BytesMut>) {
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::Arc;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let (in_tx, in_rx) = crossbeam_channel::unbounded();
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
    g.do_tick();
    let slot = g.players.iter().flatten().find(|p| p.name == name).expect("player joined").slot;
    if let Some(p) = g.player(slot) {
        p.pos = pos;
    }
    (slot, rx, in_tx)
}

#[test]
fn double_chest_viewer_closes_when_other_half_breaks() {
    let mut g = setup("double-viewer-close");
    let o = base(&mut g, 0).offset(0, 6, 0);
    let right = o.offset(1, 0, 0);
    put(&mut g, o, "chest[facing=north,type=left]");
    put(&mut g, right, "chest[facing=north,type=right]");
    ticks(&mut g, 1);
    let (slot, _rx, _tx) = spawn_test_player(&mut g, "Viewer", [o.x as f64 + 0.5, o.y as f64, o.z as f64 + 2.0]);
    let st_o = g.world.get_block(o.x, o.y, o.z);
    assert!(containers::open_block(&mut g, slot, o, st_o));
    assert_eq!(containers::viewers_at_pos(o), 1);
    assert_eq!(containers::viewers_at_pos(right), 1);
    // Break the OTHER half (`right`): viewer opened via `o` must still be closed
    let rst = g.world.get_block(right.x, right.y, right.z);
    g.world.set_block(right, 0);
    containers::block_removed(&mut g, right, rst);
    assert_eq!(containers::viewers_at_pos(o), 0, "breaking partner half must close double chest viewer");
    assert_eq!(containers::viewers_at_pos(right), 0);
}

#[test]
fn netherite_survives_lava_and_burning_shulker_spills_netherite() {
    let mut g = setup("lava-items");
    let o = base(&mut g, 9);
    let (_slot, _rx, _tx) = spawn_test_player(&mut g, "LavaTester", [o.x as f64 + 0.5, o.y as f64 + 3.0, o.z as f64 + 0.5]);
    let lava_pos = o.offset(0, 0, 0);
    put(&mut g, lava_pos, "lava");
    ticks(&mut g, 1);

    let diamond = item("diamond");
    let netherite = item("netherite_ingot");
    let shulker_id = item("shulker_box");
    let cids = crate::components::ids();

    let p = [lava_pos.x as f64 + 0.5, lava_pos.y as f64 + 0.3, lava_pos.z as f64 + 0.5];
    entity::spawn_item(&mut g, p, [0.0; 3], Stack::new(diamond, 1), 40);
    entity::spawn_item(&mut g, p, [0.0; 3], Stack::new(netherite, 1), 40);
    let mut shulker = Stack::new(shulker_id, 1);
    shulker.set_component_nbt(cids.container, Stack::container_tag(&[Stack::new(netherite, 2)]));
    entity::spawn_item(&mut g, p, [0.0; 3], shulker, 40);

    ticks(&mut g, 10);

    let has_diamond = g.entities.list.iter().any(|e| !e.removed && matches!(&e.kind, Kind::Item { stack, .. } if stack.item == diamond));
    let has_shulker = g.entities.list.iter().any(|e| !e.removed && matches!(&e.kind, Kind::Item { stack, .. } if stack.item == shulker_id));
    let netherite_total: i32 = g.entities.list.iter().filter_map(|e| match &e.kind {
        Kind::Item { stack, .. } if !e.removed && stack.item == netherite => Some(stack.count),
        _ => None,
    }).sum();
    assert!(!has_diamond, "diamond must burn in lava");
    assert!(!has_shulker, "shulker box must burn in lava");
    assert_eq!(netherite_total, 3, "netherite (1 direct + 2 spilled from shulker) must survive lava");
}

#[test]
fn chiseled_bookshelf_end_to_end() {
    let mut g = setup("chiseled-bookshelf");
    let o = base(&mut g, 2).offset(0, 14, 0);
    let b = &rine_data::get().blocks;

    // 1. Placement faces opposite the player (player facing north yaw=180 -> shelf faces south).
    let def = b.default_state("minecraft:chiseled_bookshelf");
    let placed = crate::game::place::placement_state(&g, def, o, 1, (0.5, 1.0, 0.5), 180.0, 0.0).unwrap();
    assert_eq!(b.get_prop(placed, "facing"), Some("south"));
    g.world.set_block(o, placed);

    // Place a comparator behind the bookshelf (north side, facing south -> reads back = `o`) + redstone wire in front.
    let comp = o.offset(0, 0, -1);
    put(&mut g, comp.offset(0, -1, 0), "stone");
    put(&mut g, comp, "comparator[facing=south,mode=compare]");
    let wire = o.offset(0, 0, -2);
    put(&mut g, wire.offset(0, -1, 0), "stone");
    put(&mut g, wire, "redstone_wire");
    ticks(&mut g, 4);
    assert_eq!(containers::analog_signal(o, g.world.get_block(o.x, o.y, o.z)), Some(0));
    assert_eq!(b.get_prop(g.world.get_block(wire.x, wire.y, wire.z), "power"), Some("0"));

    // 2. Player right-click insert & pickup on south front face (face=3).
    let (slot, _rx, _tx) = spawn_test_player(&mut g, "Librarian", [o.x as f64 + 0.5, o.y as f64, o.z as f64 + 2.0]);
    let book_id = item("book");
    let ench_id = item("enchanted_book");
    let stone_id = item("stone");
    let mut custom_ench = Stack::new(ench_id, 1);
    custom_ench.set_component_nbt(
        crate::components::ids().custom_name,
        Tag::String("\"Tome of Parity\"".to_string()),
    );

    {
        let p = g.player(slot).unwrap();
        p.gamemode = 0; // survival
        p.held = 0;
        p.inv.slots[36] = Stack::new(book_id, 3);
        p.inv.slots[37] = custom_ench.clone();
        p.inv.slots[38] = Stack::new(stone_id, 4);
    }

    // Click non-front face (top, face=1) with book -> ignored (no slot occupied).
    crate::game::interact::use_item_on(&mut g, slot, 0, o, 1, (0.5, 1.0, 0.5), 1);
    assert_eq!(bookshelf::slot_occupied(g.world.get_block(o.x, o.y, o.z), 0), false);
    assert_eq!(g.player(slot).unwrap().inv.slots[36].count, 3);

    // Click front face slot 0 (south: u=cx=0.1 -> col 0, v=cy=0.75 -> row 0) with 3 books.
    crate::game::interact::use_item_on(&mut g, slot, 0, o, 3, (0.1, 0.75, 1.0), 2);
    assert!(bookshelf::slot_occupied(g.world.get_block(o.x, o.y, o.z), 0));
    assert_eq!(g.player(slot).unwrap().inv.slots[36].count, 2);
    assert_eq!(containers::analog_signal(o, g.world.get_block(o.x, o.y, o.z)), Some(1));

    // Click slot 5 (south: u=0.9 -> col 2, v=0.25 -> row 1) with custom enchanted book.
    g.player(slot).unwrap().held = 1;
    crate::game::interact::use_item_on(&mut g, slot, 0, o, 3, (0.9, 0.25, 1.0), 3);
    ticks(&mut g, 4);
    assert!(bookshelf::slot_occupied(g.world.get_block(o.x, o.y, o.z), 5));
    assert!(g.player(slot).unwrap().inv.slots[37].is_empty());
    assert_eq!(containers::analog_signal(o, g.world.get_block(o.x, o.y, o.z)), Some(6));
    assert_eq!(b.get_prop(g.world.get_block(wire.x, wire.y, wire.z), "power"), Some("6"));

    // Click occupied slot 5 while holding stone (non-book) -> TRY_WITH_EMPTY_HAND removes book & preserves components!
    g.player(slot).unwrap().held = 2;
    crate::game::interact::use_item_on(&mut g, slot, 0, o, 3, (0.9, 0.25, 1.0), 4);
    assert!(!bookshelf::slot_occupied(g.world.get_block(o.x, o.y, o.z), 5));
    assert_eq!(containers::analog_signal(o, g.world.get_block(o.x, o.y, o.z)), Some(6));
    assert_eq!(g.player(slot).unwrap().inv.slots[37], custom_ench, "retrieved book must keep NBT components");

    // Click empty slot 2 while holding stone -> CONSUME (stone is NOT placed against the front face!).
    crate::game::interact::use_item_on(&mut g, slot, 0, o, 3, (0.9, 0.75, 1.0), 5);
    assert_eq!(g.world.get_block(o.x, o.y, o.z + 1), 0, "empty slot click must CONSUME without placing stone");
    assert_eq!(g.player(slot).unwrap().inv.slots[38].count, 4);

    // 3. Creative mode insert does NOT consume held book.
    {
        let p = g.player(slot).unwrap();
        p.gamemode = 1;
        p.held = 0;
    }
    crate::game::interact::use_item_on(&mut g, slot, 0, o, 3, (0.5, 0.75, 1.0), 6); // slot 1
    assert!(bookshelf::slot_occupied(g.world.get_block(o.x, o.y, o.z), 1));
    assert_eq!(g.player(slot).unwrap().inv.slots[36].count, 2, "creative insert must keep hand stack");
    assert_eq!(containers::analog_signal(o, g.world.get_block(o.x, o.y, o.z)), Some(2));

    // 4. Chunk snapshot / unload / reload roundtrip preserves items and last_interacted_slot.
    let cp = ChunkPos::new(o.x >> 4, o.z >> 4);
    let snap = snapshot_and_forget_chunk(cp);
    assert!(containers::block_items(o).is_none());
    if let Some(cs) = g.world.chunks.get_mut(&cp) {
        apply_chunk_snapshot(&mut cs.chunk, &snap);
    }
    chunk_loaded(&mut g, cp);
    assert_eq!(containers::bookshelf_last_slot(o), Some(1));
    let loaded_items = containers::block_items(o).expect("bookshelf reloaded");
    assert_eq!(loaded_items[0].item, book_id);
    assert_eq!(loaded_items[1].item, book_id);
    assert!(loaded_items[2].is_empty());

    // 5. Hopper pushes #bookshelf_books (max 1 per slot, rejects stone) and pulls books out.
    let hop_in = o.offset(0, 1, 0);
    put(&mut g, hop_in, "hopper[facing=down,enabled=true]");
    let mut h_items = vec![Stack::EMPTY; 5];
    h_items[0] = Stack::new(stone_id, 5); // must be rejected
    h_items[1] = Stack::new(book_id, 2);  // must insert 1 into slot 2, then 1 into slot 3
    containers::set_block_items(&mut g, hop_in, h_items);
    ticks(&mut g, 20);
    assert!(bookshelf::slot_occupied(g.world.get_block(o.x, o.y, o.z), 2));
    assert!(bookshelf::slot_occupied(g.world.get_block(o.x, o.y, o.z), 3));
    assert!(!bookshelf::slot_occupied(g.world.get_block(o.x, o.y, o.z), 4));
    assert_eq!(containers::analog_signal(o, g.world.get_block(o.x, o.y, o.z)), Some(4));
    let hop_in_after = containers::block_items(hop_in).unwrap();
    assert_eq!(hop_in_after[0].count, 5, "hopper must not push stone into chiseled bookshelf");
    assert!(hop_in_after[1].is_empty(), "both books should have moved into separate slots (max stack 1)");

    // Hopper below pulls from slot 0 first and updates slot_0_occupied + comparator (= 1).
    g.world.set_block(hop_in, 0);
    containers::block_removed(&mut g, hop_in, st("hopper[facing=down,enabled=true]"));
    let hop_out = o.offset(0, -1, 0);
    put(&mut g, hop_out, "hopper[facing=down,enabled=true]");
    ticks(&mut g, 3);
    assert!(!bookshelf::slot_occupied(g.world.get_block(o.x, o.y, o.z), 0));
    assert_eq!(containers::analog_signal(o, g.world.get_block(o.x, o.y, o.z)), Some(1));
    assert_eq!(containers::block_items(hop_out).unwrap()[0].item, book_id);

    // 6. Breaking bookshelf drops all remaining stored books (slots 1, 2, 3 = 3 books).
    let before_books: i32 = g.entities.list.iter().filter_map(|e| match &e.kind {
        Kind::Item { stack, .. } if !e.removed && stack.item == book_id => Some(stack.count),
        _ => None,
    }).sum();
    let old_st = g.world.get_block(o.x, o.y, o.z);
    g.world.set_block(o, 0);
    containers::block_removed(&mut g, o, old_st);
    let after_books: i32 = g.entities.list.iter().filter_map(|e| match &e.kind {
        Kind::Item { stack, .. } if !e.removed && stack.item == book_id => Some(stack.count),
        _ => None,
    }).sum();
    assert_eq!(after_books - before_books, 3, "breaking chiseled bookshelf must drop all stored books");
    assert!(containers::block_items(o).is_none());
}


#[test]
#[ignore]
fn bench_hoppers_1000() {
    let mut g = setup("hopper-bench");
    let o = base(&mut g, 5);
    for i in 0..1000i32 {
        let x = o.x + (i % 32);
        let z = o.z + (i / 32);
        let y = 180;
        g.world.set_block(BlockPos::new(x, y, z), st("chest"));
        g.world.set_block(BlockPos::new(x, y + 1, z), st("hopper[facing=down]"));
        g.world.set_block(BlockPos::new(x, y + 2, z), st("chest"));
    }
    ticks(&mut g, 2);
    for i in 0..1000i32 {
        let x = o.x + (i % 32);
        let z = o.z + (i / 32);
        let top = BlockPos::new(x, 182, z);
        let mut v = vec![Stack::EMPTY; 27];
        v[0] = Stack::new(item("cobblestone"), 64);
        containers::set_block_items(&mut g, top, v);
    }
    let start = std::time::Instant::now();
    ticks(&mut g, 200);
    let el = start.elapsed();
    println!("1000 hoppers x 200 ticks: {:?} ({:.3} ms/tick)", el, el.as_secs_f64() * 1000.0 / 200.0);
}
