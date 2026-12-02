use crate::components;
use crate::game::blocks::{cauldron, dig, fire, random, snow};
use crate::game::cmd::commands::effect::{
    add_effect, Effect, ATTR_MINING_EFFICIENCY, ATTR_SUBMERGED_MINING_SPEED,
};
use crate::game::cmd::rules::{GameRules, Value as RuleVal};
use crate::game::cmd::{self, source::Source};
use crate::game::containers;
use crate::game::entity::{self, Kind};
use crate::game::interact;
use crate::game::items;
use crate::game::loot::{self, DigContext};
use crate::game::place;
use crate::game::redstone;
use crate::game::redstone::game_tests::setup;
use crate::game::world::ChunkSlot;
use crate::game::Game;
use crate::net::{offline_uuid, ClientInfo, NewPlayer, Out};
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use rine_protocol::{BlockPos, Reader, Writer};
use rine_world::chunk::BlockEntity;
use rine_world::{Chunk, ChunkPos, DimensionId};
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::Arc;

const ATTR_BLOCK_BREAK_SPEED: usize = 30;

fn st(s: &str) -> u16 {
    rine_data::get().blocks.parse_state(s).unwrap_or_else(|| panic!("bad state: {s}"))
}

fn item_id(name: &str) -> u32 {
    items::id(name).unwrap_or_else(|| panic!("bad item: {name}"))
}

fn run_console(g: &mut Game, line: &str) {
    let src = Source::console(g);
    cmd::perform(g, src, line);
}

fn ensure_chunk(g: &mut Game, dim: DimensionId, cp: ChunkPos) {
    let w = g.dim_world_mut(dim);
    w.chunks.entry(cp).or_insert_with(|| ChunkSlot {
        chunk: Box::new(Chunk::new_for(cp, dim)),
        frame: None,
        forget_frame: None,
        viewers: Vec::new(),
        idle_since: 0,
        uid: 99_000 + ((cp.x as u64 & 0xff) << 8) + (cp.z as u64 & 0xff),
    });
}

fn set_be(g: &mut Game, dim: DimensionId, pos: BlockPos, be_name: &str, nbt: Option<Tag>) {
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    ensure_chunk(g, dim, cp);
    let ty = rine_data::get()
        .registries
        .id("minecraft:block_entity_type", be_name)
        .unwrap_or_else(|| panic!("bad block_entity_type: {be_name}"));
    let ch = &mut g.dim_world_mut(dim).chunks.get_mut(&cp).unwrap().chunk;
    let (lx, ly, lz) = ((pos.x & 15) as u8, pos.y as i16, (pos.z & 15) as u8);
    ch.block_entities.retain(|b| !(b.x == lx && b.y == ly && b.z == lz));
    ch.block_entities.push(BlockEntity { x: lx, y: ly, z: lz, type_id: ty, nbt });
}

fn spawn_player(
    g: &mut Game,
    name: &str,
    dim: DimensionId,
    pos: [f64; 3],
    loaded: bool,
) -> (usize, tokio::sync::mpsc::UnboundedReceiver<Out>, crossbeam_channel::Sender<bytes::BytesMut>) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let (in_tx, in_rx) = crossbeam_channel::unbounded();
    let _ = g.shared.new_players.send(NewPlayer {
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
    g.do_tick();
    let slot = g.players.iter().flatten().find(|p| p.name == name).expect("player joined").slot;
    if let Some(p) = g.player(slot) {
        p.dim = dim;
        p.pos = pos;
        p.gamemode = 0;
        p.on_ground = true;
        p.spawn_invulnerable_time = 0;
        if loaded {
            p.client_loaded = true;
            p.client_loaded_timeout = 0;
        }
    }
    (slot, rx, in_tx)
}

fn do_click(g: &mut Game, slot: usize, window: i32, sslot: i16, button: i8, mode: i32) {
    let state_id = g.player(slot).map_or(0, |p| p.inv.state_id);
    let mut buf = bytes::BytesMut::new();
    buf.w_varint(window);
    buf.w_varint(state_id);
    buf.w_i16(sslot);
    buf.w_i8(button);
    buf.w_varint(mode);
    buf.w_varint(0); // changed slots count
    buf.w_bool(false); // carried item absent
    let mut r = Reader::new(&buf);
    containers::click(g, slot, &mut r).expect("container click packet valid");
}

fn enchanted_stack(name: &str, ench: &str, lvl: i32) -> Stack {
    let mut s = Stack::new(item_id(name), 1);
    s.set_component_nbt(
        components::ids().enchantments,
        Tag::Compound(vec![(ench.to_string(), Tag::Int(lvl))]),
    );
    s
}

fn drain_frames(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Out>) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let th = crate::out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed);
    let mut dec = rine_protocol::FrameDecoder::default();
    dec.set_compression(th);
    while let Ok(msg) = rx.try_recv() {
        let Out::Batch(frames) = msg else { continue };
        for bytes in frames {
            dec.feed(&bytes);
        }
    }
    while let Ok(Some(pkt)) = dec.next() {
        out.push(pkt.to_vec());
    }
    out
}

#[test]
fn batch1_multidim_random_ticks_grow_nether_wart_and_chorus_flower() {
    let mut g = setup("b1-random-multidim");
    let cp = ChunkPos::new(2, 2);
    ensure_chunk(&mut g, DimensionId::Nether, cp);
    ensure_chunk(&mut g, DimensionId::End, cp);

    let np = BlockPos::new(36, 40, 36);
    let ep = BlockPos::new(36, 60, 36);
    g.dim_world_mut(DimensionId::Nether).set_block(np.offset(0, -1, 0), st("soul_sand"));
    g.dim_world_mut(DimensionId::Nether).set_block(np, st("nether_wart[age=0]"));
    g.dim_world_mut(DimensionId::End).set_block(ep.offset(0, -1, 0), st("end_stone"));
    g.dim_world_mut(DimensionId::End).set_block(ep, st("chorus_flower[age=0]"));

    let (_ns, _nrx, _ntx) = spawn_player(&mut g, "NetherWart", DimensionId::Nether, [36.5, 41.0, 38.5], true);
    let (_es, _erx, _etx) = spawn_player(&mut g, "EndChorus", DimensionId::End, [36.5, 61.0, 38.5], true);

    if let Some(idx) = GameRules::index("random_tick_speed") {
        g.rules.set(idx, RuleVal::Int(1000));
    }
    let mut wart_grew = false;
    let mut chorus_grew = false;
    let b = &rine_data::get().blocks;
    for _ in 0..300 {
        g.tick += 1;
        random::tick(&mut g);
        let ns = g.dim_world(DimensionId::Nether).get_block(np.x, np.y, np.z);
        if b.get_prop(ns, "age").unwrap_or("0") != "0" {
            wart_grew = true;
        }
        let es = g.dim_world(DimensionId::End).get_block(ep.x, ep.y, ep.z);
        if b.block_of(es).name != "minecraft:chorus_flower" || b.get_prop(es, "age").unwrap_or("0") != "0" {
            chorus_grew = true;
        }
        if wart_grew && chorus_grew {
            break;
        }
    }
    assert!(wart_grew, "nether_wart in Nether must receive random ticks and grow");
    assert!(chorus_grew, "chorus_flower in End must receive random ticks and grow");
}

#[test]
fn batch1_multidim_containers_isolated_across_overworld_and_nether() {
    let mut g = setup("b1-containers-multidim");
    let cp = ChunkPos::new(3, 3);
    ensure_chunk(&mut g, DimensionId::Overworld, cp);
    ensure_chunk(&mut g, DimensionId::Nether, cp);

    let pos = BlockPos::new(52, 70, 52);
    let chest = st("chest");
    g.world.set_block(pos, chest);
    g.dim_world_mut(DimensionId::Nether).set_block(pos, chest);

    let dia = item_id("diamond");
    let gold = item_id("gold_ingot");
    let mut ov = vec![Stack::EMPTY; 27];
    ov[0] = Stack::new(dia, 5);
    let mut nv = vec![Stack::EMPTY; 27];
    nv[0] = Stack::new(gold, 9);
    containers::set_block_items_in(&mut g, DimensionId::Overworld, pos, ov);
    containers::set_block_items_in(&mut g, DimensionId::Nether, pos, nv);

    assert_eq!(containers::block_items_in(DimensionId::Overworld, pos).unwrap()[0].item, dia);
    assert_eq!(containers::block_items_in(DimensionId::Nether, pos).unwrap()[0].item, gold);

    // Hopper in Nether pulls from the Nether chest into a chest below it.
    let hop = pos.offset(0, -1, 0);
    let dst = pos.offset(0, -2, 0);
    g.dim_world_mut(DimensionId::Nether).set_block(hop, st("hopper[facing=down,enabled=true]"));
    g.dim_world_mut(DimensionId::Nether).set_block(dst, chest);
    for _ in 0..16 {
        g.do_tick();
    }
    let dst_gold: i32 = containers::block_items_in(DimensionId::Nether, dst)
        .map(|v| v.iter().filter(|s| s.item == gold).map(|s| s.count).sum())
        .unwrap_or(0);
    assert!(dst_gold >= 1, "Nether hopper must move gold into Nether chest");

    // Breaking the Nether chest drops remaining gold in Nether and leaves Overworld chest untouched.
    let before = g.entities.list.len();
    g.dim_world_mut(DimensionId::Nether).set_block(pos, 0);
    containers::block_removed_in(&mut g, DimensionId::Nether, pos, chest);
    assert!(
        g.entities.list[before..].iter().any(|e| {
            e.dim == DimensionId::Nether && matches!(&e.kind, Kind::Item { stack, .. } if stack.item == gold)
        }),
        "breaking Nether chest must drop items in Nether"
    );
    assert_eq!(
        containers::block_items_in(DimensionId::Overworld, pos).unwrap()[0].count,
        5,
        "Overworld chest at identical XYZ must remain intact"
    );
}

#[test]
fn batch1_nether_mob_spawner_ticks_and_spawns_blaze() {
    let mut g = setup("b1-spawner-nether");
    let cp = ChunkPos::new(4, 4);
    ensure_chunk(&mut g, DimensionId::Nether, cp);

    let pos = BlockPos::new(68, 50, 68);
    g.dim_world_mut(DimensionId::Nether).set_block(pos, st("spawner"));
    let nbt = Tag::Compound(vec![
        ("id".to_string(), Tag::String("minecraft:mob_spawner".to_string())),
        ("x".to_string(), Tag::Int(pos.x)),
        ("y".to_string(), Tag::Int(pos.y)),
        ("z".to_string(), Tag::Int(pos.z)),
        ("Delay".to_string(), Tag::Short(1)),
        ("SpawnCount".to_string(), Tag::Short(1)),
        ("SpawnRange".to_string(), Tag::Short(2)),
        ("RequiredPlayerRange".to_string(), Tag::Short(16)),
        (
            "SpawnData".to_string(),
            Tag::Compound(vec![(
                "entity".to_string(),
                Tag::Compound(vec![("id".to_string(), Tag::String("minecraft:blaze".to_string()))]),
            )]),
        ),
    ]);
    set_be(&mut g, DimensionId::Nether, pos, "minecraft:mob_spawner", Some(nbt));

    let (_ps, _rx, _tx) = spawn_player(&mut g, "Fortress", DimensionId::Nether, [68.5, 50.0, 71.5], true);
    let blaze_ty = rine_data::get().entities.id("blaze").unwrap() as u16;
    for _ in 0..5 {
        g.do_tick();
    }
    let spawned_in_nether = g.entities.list.iter().any(|e| !e.removed && e.dim == DimensionId::Nether && e.ty == blaze_ty);
    assert!(spawned_in_nether, "mob spawner in Nether must spawn blaze in DimensionId::Nether");
}

#[test]
fn batch1_nether_pressure_plate_activates_for_nether_player() {
    let mut g = setup("b1-plate-nether");
    let cp = ChunkPos::new(5, 5);
    ensure_chunk(&mut g, DimensionId::Nether, cp);

    let pos = BlockPos::new(84, 50, 84);
    g.dim_world_mut(DimensionId::Nether).set_block(pos.offset(0, -1, 0), st("netherrack"));
    g.dim_world_mut(DimensionId::Nether).set_block(pos, st("stone_pressure_plate[powered=false]"));
    redstone::placed_dim(&mut g, DimensionId::Nether, pos);

    let (slot, _rx, _tx) = spawn_player(&mut g, "NetherStepper", DimensionId::Nether, [84.5, 50.0, 84.5], true);
    for _ in 0..3 {
        g.do_tick();
    }
    let b = &rine_data::get().blocks;
    assert_eq!(b.get_prop(g.dim_world(DimensionId::Nether).get_block(pos.x, pos.y, pos.z), "powered"), Some("true"));

    g.player(slot).unwrap().pos = [84.5, 50.0, 90.5];
    for _ in 0..25 {
        g.do_tick();
    }
    assert_eq!(b.get_prop(g.dim_world(DimensionId::Nether).get_block(pos.x, pos.y, pos.z), "powered"), Some("false"));
}

#[test]
fn batch1_nether_falling_block_infiniburn_and_portal_light() {
    let mut g = setup("b1-falling-fire-portal");
    let cp = ChunkPos::new(6, 6);
    ensure_chunk(&mut g, DimensionId::Overworld, cp);
    ensure_chunk(&mut g, DimensionId::Nether, cp);
    ensure_chunk(&mut g, DimensionId::End, cp);

    // 1. Falling block in Nether spawns entity in DimensionId::Nether.
    let fp = BlockPos::new(100, 60, 100);
    g.dim_world_mut(DimensionId::Nether).set_block(fp, st("sand"));
    redstone::placed_dim(&mut g, DimensionId::Nether, fp);
    for _ in 0..5 {
        g.do_tick();
    }
    assert!(
        g.entities.list.iter().any(|e| e.dim == DimensionId::Nether && matches!(e.kind, Kind::Falling { .. })),
        "falling sand in Nether must spawn Falling block entity in DimensionId::Nether"
    );

    // 2. Dimension-specific infiniburn tags.
    let bedrock = st("bedrock");
    let netherrack = st("netherrack");
    assert!(fire::is_infiniburn_in(DimensionId::Overworld, netherrack));
    assert!(!fire::is_infiniburn_in(DimensionId::Overworld, bedrock));
    assert!(fire::is_infiniburn_in(DimensionId::End, bedrock));
    assert!(fire::is_infiniburn_in(DimensionId::Nether, netherrack));

    // 3. Nether portal ignition via fire::on_place inside obsidian frame.
    let base = BlockPos::new(102, 70, 102);
    let obs = st("obsidian");
    for x in 0..=3 {
        g.world.set_block(base.offset(x, 0, 0), obs);
        g.world.set_block(base.offset(x, 4, 0), obs);
    }
    for y in 1..=3 {
        g.world.set_block(base.offset(0, y, 0), obs);
        g.world.set_block(base.offset(3, y, 0), obs);
    }
    let inside = base.offset(1, 1, 0);
    g.world.set_block(inside, st("fire"));
    g.do_tick();
    let b = &rine_data::get().blocks;
    assert_eq!(b.block_of(g.world.get_block(inside.x, inside.y, inside.z)).name, "minecraft:nether_portal");
}

#[test]
fn batch1_containers_binding_curse_components_max_stack_slot_lock_equippable_craft_still_valid_9x() {
    let mut g = setup("b1-containers-rules");
    let o = BlockPos::new(g.spawn[0] as i32 + 12, 120, g.spawn[2] as i32);
    let (slot, mut rx, _tx) = spawn_player(&mut g, "InvTester", DimensionId::Overworld, [o.x as f64 + 0.5, o.y as f64, o.z as f64 + 2.0], true);
    let cids = components::ids();

    // 1. Curse of Binding blocks removing armor in Survival (slot 5), allowed in Creative.
    let bound_helm = enchanted_stack("diamond_helmet", "minecraft:binding_curse", 1);
    g.player(slot).unwrap().inv.slots[5] = bound_helm.clone();
    do_click(&mut g, slot, 0, 5, 0, 0);
    assert_eq!(g.player(slot).unwrap().inv.slots[5].item, bound_helm.item, "binding_curse must block survival pickup");
    assert!(g.player(slot).unwrap().inv.cursor.is_empty());
    g.player(slot).unwrap().gamemode = 1;
    do_click(&mut g, slot, 0, 5, 0, 0);
    assert!(g.player(slot).unwrap().inv.slots[5].is_empty(), "creative mode may remove binding_curse armor");
    g.player(slot).unwrap().inv.cursor = Stack::EMPTY;
    g.player(slot).unwrap().gamemode = 0;

    // 2. Crafting result with `components` (suspicious_stew with dandelion -> saturation effect).
    {
        let p = g.player(slot).unwrap();
        p.inv.slots[1] = Stack::new(item_id("red_mushroom"), 1);
        p.inv.slots[2] = Stack::new(item_id("brown_mushroom"), 1);
        p.inv.slots[3] = Stack::new(item_id("bowl"), 1);
        p.inv.slots[4] = Stack::new(item_id("dandelion"), 1);
    }
    // Right-click (button=1) on crafting result slot 0 takes result and consumes 1 craft.
    do_click(&mut g, slot, 0, 0, 1, 0);
    let stew = g.player(slot).unwrap().inv.cursor.clone();
    assert_eq!(stew.item, item_id("suspicious_stew"), "suspicious_stew recipe with components must craft");
    assert!(stew.has_component(cids.suspicious_stew_effects), "crafted suspicious_stew must preserve result.components");
    assert!(g.player(slot).unwrap().inv.slots[1].is_empty(), "right-click craft must consume ingredients");
    g.player(slot).unwrap().inv.cursor = Stack::EMPTY;

    // 3. `effective_max_stack()` respected in clicks (99-stack & 1-stack).
    let mut big_a = Stack::new(item_id("cobblestone"), 64);
    big_a.set_component_nbt(cids.max_stack_size, Tag::Int(99));
    let mut big_b = Stack::new(item_id("cobblestone"), 20);
    big_b.set_component_nbt(cids.max_stack_size, Tag::Int(99));
    {
        let p = g.player(slot).unwrap();
        p.inv.slots[9] = big_a;
        p.inv.cursor = big_b;
    }
    do_click(&mut g, slot, 0, 9, 0, 0);
    assert_eq!(g.player(slot).unwrap().inv.slots[9].count, 84, "max_stack_size=99 must merge up to 99");
    assert!(g.player(slot).unwrap().inv.cursor.is_empty());

    let mut one_a = Stack::new(item_id("stone"), 1);
    one_a.set_component_nbt(cids.max_stack_size, Tag::Int(1));
    let one_b = one_a.clone();
    {
        let p = g.player(slot).unwrap();
        p.inv.slots[10] = one_a;
        p.inv.cursor = one_b;
    }
    do_click(&mut g, slot, 0, 10, 0, 0);
    assert_eq!(g.player(slot).unwrap().inv.slots[10].count, 1, "max_stack_size=1 must not merge to 2");
    g.player(slot).unwrap().inv.cursor = Stack::EMPTY;

    // 4. `minecraft:creative_slot_lock` prevents survival pickup.
    let mut locked = Stack::new(item_id("stick"), 1);
    locked.set_component_nbt(cids.creative_slot_lock, Tag::Compound(Vec::new()));
    g.player(slot).unwrap().inv.slots[11] = locked.clone();
    do_click(&mut g, slot, 0, 11, 0, 0);
    assert_eq!(g.player(slot).unwrap().inv.slots[11].item, locked.item, "creative_slot_lock must block survival pickup");

    // 5. `minecraft:equippable` allows head item into slot 5, rejects plain stone.
    let mut eq_head = Stack::new(item_id("stick"), 1);
    eq_head.set_component_nbt(
        cids.equippable,
        Tag::Compound(vec![("slot".to_string(), Tag::String("head".to_string()))]),
    );
    g.player(slot).unwrap().inv.cursor = Stack::new(item_id("stone"), 1);
    do_click(&mut g, slot, 0, 5, 0, 0);
    assert!(g.player(slot).unwrap().inv.slots[5].is_empty(), "plain stone cannot go into helmet slot");
    g.player(slot).unwrap().inv.cursor = eq_head;
    do_click(&mut g, slot, 0, 5, 0, 0);
    assert_eq!(g.player(slot).unwrap().inv.slots[5].item, item_id("stick"), "equippable(head) must fit helmet slot");
    g.player(slot).unwrap().inv.cursor = Stack::EMPTY;

    // 6. `stillValid`: walking > 8 blocks closes open chest menu.
    g.world.set_block(o, st("chest"));
    assert!(containers::open_block(&mut g, slot, o, st("chest")));
    assert_eq!(containers::viewers_at_pos(o), 1);
    g.player(slot).unwrap().pos = [o.x as f64 + 12.0, o.y as f64, o.z as f64];
    containers::tick(&mut g, true);
    assert_eq!(containers::viewers_at_pos(o), 0, "stillValid must close chest when player moves > 8 blocks");

    // 7. `generic_9x1`, `9x2`, `9x4`, `9x5` virtual layouts.
    g.do_tick();
    let _ = drain_frames(&mut rx);
    for rows in [1u8, 2, 4, 5] {
        let items = vec![Stack::EMPTY; (rows as usize) * 9];
        assert!(containers::open_virtual_store(&mut g, slot, rows, rine_protocol::text::Text::plain("Test"), items));
        containers::close(&mut g, slot, 0);
    }
    g.do_tick();
    let frames = drain_frames(&mut rx);
    let open_screens = frames.iter().filter(|f| Reader::new(f).varint().ok() == Some(rine_protocol::ids::play::C_OPEN_SCREEN)).count();
    assert!(open_screens >= 4, "generic_9x1/9x2/9x4/9x5 virtual menus must open cleanly");
}

#[test]
fn batch1_interact_death_dim_vanishing_creative_void_spawn_invuln_teams_crit_reach_border_stat() {
    let mut g = setup("b1-interact-parity");
    let cp = ChunkPos::new(7, 7);
    ensure_chunk(&mut g, DimensionId::Nether, cp);

    // 1. Freshly joined player (`client_loaded == false`): normal damage blocked, `out_of_world` bypasses.
    let (s_new, _rx_new, _tx_new) = spawn_player(&mut g, "FreshJoin", DimensionId::Overworld, [0.5, 100.0, 0.5], false);
    assert!(!interact::damage(&mut g, s_new, 4.0, "mob_attack"), "unloaded client must be immune to normal damage");
    assert!(interact::damage(&mut g, s_new, 4.0, "out_of_world"), "out_of_world must bypass client_loaded protection");
    g.player(s_new).unwrap().client_loaded = true;
    g.player(s_new).unwrap().hurt_cooldown = 0;
    assert!(interact::damage(&mut g, s_new, 4.0, "mob_attack"), "loaded client must take normal damage");

    // 2. Creative player: normal damage blocked, `out_of_world` & `generic_kill` hurt.
    g.player(s_new).unwrap().gamemode = 1;
    g.player(s_new).unwrap().hurt_cooldown = 0;
    assert!(!interact::damage(&mut g, s_new, 5.0, "mob_attack"), "creative must ignore normal damage");
    assert!(interact::damage(&mut g, s_new, 5.0, "out_of_world"), "out_of_world must hurt creative");
    g.player(s_new).unwrap().hurt_cooldown = 0;
    assert!(interact::damage(&mut g, s_new, 5.0, "generic_kill"), "generic_kill must hurt creative");

    // 3. Death in Nether drops normal items & XP in Nether, destroys `vanishing_curse`, records `last_death_location`.
    let npos = [115.5, 50.0, 115.5];
    let (s_n, mut rx_n, _tx_n) = spawn_player(&mut g, "NetherVictim", DimensionId::Nether, npos, true);
    let em = item_id("emerald");
    let vanish_sword = enchanted_stack("diamond_sword", "minecraft:vanishing_curse", 1);
    {
        let p = g.player(s_n).unwrap();
        p.inv.slots[36] = Stack::new(em, 3);
        p.inv.slots[37] = vanish_sword.clone();
    }
    crate::game::cmd::commands::experience::give_levels(&mut g, s_n, 5);
    let before = g.entities.list.len();
    assert!(interact::damage(&mut g, s_n, 50.0, "out_of_world"));
    assert!(g.player(s_n).unwrap().dead);
    assert_eq!(g.player(s_n).unwrap().last_death_location, Some((DimensionId::Nether, BlockPos::new(115, 50, 115))));
    let dropped_em = g.entities.list[before..].iter().any(|e| {
        e.dim == DimensionId::Nether && matches!(&e.kind, Kind::Item { stack, .. } if stack.item == em)
    });
    let dropped_vanish = g.entities.list[before..].iter().any(|e| {
        matches!(&e.kind, Kind::Item { stack, .. } if stack.item == vanish_sword.item)
    });
    let dropped_xp = g.entities.list[before..].iter().any(|e| e.dim == DimensionId::Nether && matches!(e.kind, Kind::XpOrb { .. }));
    assert!(dropped_em, "death in Nether must drop items in DimensionId::Nether");
    assert!(!dropped_vanish, "vanishing_curse item must be destroyed on death");
    assert!(dropped_xp, "death in Nether must drop XP orbs in DimensionId::Nether");

    // 4. Respawn sets `spawn_invulnerable_time = 60` blocking normal damage.
    interact::respawn(&mut g, s_n);
    {
        let p = g.player(s_n).unwrap();
        assert_eq!(p.spawn_invulnerable_time, 60);
        p.client_loaded = true;
        p.client_loaded_timeout = 0;
    }
    assert!(!interact::damage(&mut g, s_n, 4.0, "mob_attack"), "spawn_invulnerable_time must block damage");
    if let Some(p) = g.player(s_n) {
        p.spawn_invulnerable_time = 0;
        p.hurt_cooldown = 0;
    }
    assert!(interact::damage(&mut g, s_n, 4.0, "mob_attack"));

    // 5. `Team.friendlyFire` blocks PvP + sweep & `Team.deathMessageVisibility` filters death messages.
    let (s_a, mut rx_a, _tx_a) = spawn_player(&mut g, "AllyA", DimensionId::Overworld, [5.0, 100.0, 5.0], true);
    let (s_b, mut rx_b, _tx_b) = spawn_player(&mut g, "AllyB", DimensionId::Overworld, [6.0, 100.0, 5.0], true);
    let (s_c, mut rx_c, _tx_c) = spawn_player(&mut g, "OutsiderC", DimensionId::Overworld, [7.0, 100.0, 5.0], true);
    let (s_other_dim, _rx_od, _tx_od) = spawn_player(&mut g, "NetherBystander", DimensionId::Nether, [6.0, 100.0, 5.0], true);
    let eid_b = g.player(s_b).unwrap().eid;
    let eid_c = g.player(s_c).unwrap().eid;
    run_console(&mut g, "team add red");
    run_console(&mut g, "team join red AllyA");
    run_console(&mut g, "team join red AllyB");
    run_console(&mut g, "team modify red friendlyFire false");
    run_console(&mut g, "team modify red deathMessageVisibility hideForOtherTeams");

    g.player(s_a).unwrap().inv.slots[36] = Stack::new(item_id("diamond_sword"), 1);
    g.player(s_a).unwrap().attack_ticks = 40;
    interact::attack(&mut g, s_a, eid_b);
    assert_eq!(g.player(s_b).unwrap().health, 20.0, "friendlyFire=false must block teammate PvP");
    // Sweep attack against OutsiderC must NOT hit AllyB (friendlyFire=false) or NetherBystander (different dim).
    g.player(s_a).unwrap().attack_ticks = 40;
    interact::attack(&mut g, s_a, eid_c);
    assert!(g.player(s_c).unwrap().health < 20.0, "attacking enemy OutsiderC must deal damage");
    assert_eq!(g.player(s_b).unwrap().health, 20.0, "sweep must respect friendlyFire=false");
    assert_eq!(g.player(s_other_dim).unwrap().health, 20.0, "sweep must not hit players in another dimension");

    g.do_tick();
    let _ = drain_frames(&mut rx_a);
    let _ = drain_frames(&mut rx_b);
    let _ = drain_frames(&mut rx_c);
    assert!(interact::damage(&mut g, s_b, 50.0, "out_of_world"));
    g.do_tick();
    let a_chat = drain_frames(&mut rx_a).iter().any(|f| Reader::new(f).varint().ok() == Some(rine_protocol::ids::play::C_SYSTEM_CHAT));
    let c_chat = drain_frames(&mut rx_c).iter().any(|f| Reader::new(f).varint().ok() == Some(rine_protocol::ids::play::C_SYSTEM_CHAT));
    assert!(a_chat, "hideForOtherTeams must still send death message to own team");
    assert!(!c_chat, "hideForOtherTeams must hide death message from outsiders");

    // 6. `C_DAMAGE_EVENT` distinct `cause_id` / `direct_id` for projectile, plus `source_pos` via `damage_at`.
    g.do_tick();
    let _ = drain_frames(&mut rx_n);
    g.player(s_n).unwrap().hurt_cooldown = 0;
    g.player(s_n).unwrap().health = 20.0;
    assert!(interact::damage_from_projectile_ex(&mut g, s_n, 3.0, "arrow", 777, 888, [1.0, 2.0, 3.0]));
    g.do_tick();
    let frames_n = drain_frames(&mut rx_n);
    let dmg_pkt = frames_n.iter().find(|f| Reader::new(f).varint().ok() == Some(rine_protocol::ids::play::C_DAMAGE_EVENT)).expect("C_DAMAGE_EVENT");
    let mut pr = Reader::new(dmg_pkt);
    let _pid = pr.varint().unwrap();
    let _eid = pr.varint().unwrap();
    let _ty = pr.varint().unwrap();
    assert_eq!(pr.varint().unwrap(), 778, "source_cause_id must encode shooter eid + 1");
    assert_eq!(pr.varint().unwrap(), 889, "source_direct_id must encode projectile eid + 1");
    assert!(!pr.bool().unwrap(), "entity-sourced damage omits raw sourcePosition");

    g.player(s_n).unwrap().hurt_cooldown = 0;
    assert!(interact::damage_at(&mut g, s_n, 2.0, "sweet_berry_bush", [4.5, 65.0, -2.5]));
    g.do_tick();
    let frames_n2 = drain_frames(&mut rx_n);
    let dmg_pkt2 = frames_n2.iter().find(|f| Reader::new(f).varint().ok() == Some(rine_protocol::ids::play::C_DAMAGE_EVENT)).expect("C_DAMAGE_EVENT positional");
    let mut pr2 = Reader::new(dmg_pkt2);
    let _pid2 = pr2.varint().unwrap();
    let _eid2 = pr2.varint().unwrap();
    let _ty2 = pr2.varint().unwrap();
    assert_eq!(pr2.varint().unwrap(), 0);
    assert_eq!(pr2.varint().unwrap(), 0);
    assert!(pr2.bool().unwrap(), "damage_at must include sourcePosition");
    assert_eq!(pr2.f64().unwrap(), 4.5);
    assert_eq!(pr2.f64().unwrap(), 65.0);
    assert_eq!(pr2.f64().unwrap(), -2.5);

    // 7. `crit` blocked by blindness.
    let eid_a = g.player(s_a).unwrap().eid;
    g.player(s_c).unwrap().health = 20.0;
    g.player(s_c).unwrap().hurt_cooldown = 0;
    {
        let pa = g.player(s_a).unwrap();
        pa.on_ground = false;
        pa.fall_distance = 1.0;
        pa.attack_ticks = 40;
    }
    add_effect(&mut g, eid_a, Effect::new("minecraft:blindness", 100, 0, false, true, true));
    interact::attack(&mut g, s_a, eid_c);
    let hp_blind = g.player(s_c).unwrap().health;
    assert!((20.0 - hp_blind) < 10.0, "blindness must prevent critical hit multiplier");

    // 8. `BLOCK_INTERACTION_RANGE`, `ENTITY_INTERACTION_RANGE`, `WorldBorder`, `StatKey::used`, `intersects_player` scale.
    let bp = BlockPos::new(g.spawn[0] as i32 + 2, 120, g.spawn[2] as i32 + 2);
    g.world.set_block(bp.offset(0, -1, 0), st("stone"));
    g.world.set_block(bp, 0);
    g.player(s_a).unwrap().pos = [bp.x as f64 + 8.0, bp.y as f64, bp.z as f64 + 0.5];
    assert!(!dig::within_block_reach(&g, g.players[s_a].as_ref().unwrap(), bp), "8 blocks must exceed default 4.5+1 reach");
    g.cs.effect.set_transient_mod(eid_a, dig::ATTR_BLOCK_INTERACTION_RANGE, "test:reach", Some(5.0), 0);
    assert!(dig::within_block_reach(&g, g.players[s_a].as_ref().unwrap(), bp), "BLOCK_INTERACTION_RANGE attr must extend reach");
    g.cs.effect.set_transient_mod(eid_a, dig::ATTR_ENTITY_INTERACTION_RANGE, "test:ereach", Some(5.0), 0);
    assert!(
        (dig::entity_interaction_range(&g, g.players[s_a].as_ref().unwrap()) - 8.0).abs() < 1e-6,
        "ENTITY_INTERACTION_RANGE attr (3.0 + 5.0 = 8.0) must apply"
    );

    // `intersects_player` respects `scale`.
    g.player(s_a).unwrap().pos = [bp.x as f64 + 0.5, bp.y as f64, bp.z as f64 + 0.5];
    assert!(!dig::intersects_player(g.players[s_a].as_ref().unwrap(), dig::player_scale(&g, eid_a), bp.offset(0, 2, 0)));
    g.cs.effect.set_transient_mod(eid_a, dig::ATTR_SCALE, "test:tall", Some(1.0), 0);
    assert!(
        dig::intersects_player(g.players[s_a].as_ref().unwrap(), dig::player_scale(&g, eid_a), bp.offset(0, 2, 0)),
        "2x scale player must intersect block at y+2"
    );

    // WorldBorder blocks placement outside border; inside border increments `StatKey::used`.
    g.player(s_a).unwrap().pos = [bp.x as f64 + 2.5, bp.y as f64, bp.z as f64 + 0.5];
    g.player(s_a).unwrap().inv.slots[36] = Stack::new(item_id("cobblestone"), 4);
    g.player(s_a).unwrap().held = 0;
    let far_pos = BlockPos::new(50_000_000, 120, 0);
    assert!(!dig::within_world_border(&g, far_pos));
    let used_key = crate::stats::StatKey::used(item_id("cobblestone"));
    let used_before = g.player(s_a).unwrap().stats.get(used_key);
    interact::use_item_on(&mut g, s_a, 0, bp.offset(0, -1, 0), 1, (0.5, 1.0, 0.5), 1);
    assert_eq!(g.player(s_a).unwrap().stats.get(used_key), used_before + 1, "placing block must award StatKey::used");
}

#[test]
fn batch2_destroy_progress_formula_and_server_stop_destroy_validation() {
    let mut g = setup("b2-mining-speed");
    let bp = BlockPos::new(g.spawn[0] as i32 + 16, 120, g.spawn[2] as i32);
    let stone = st("stone");
    let obsidian = st("obsidian");
    let dia_pick = item_id("diamond_pickaxe");

    // 1. Exact `Player.getDestroySpeed` formula components.
    let base = loot::destroy_progress_with(stone, &DigContext::basic(dia_pick));
    let eff5 = loot::destroy_progress_with(stone, &DigContext { mining_efficiency: 26.0, ..DigContext::basic(dia_pick) });
    assert!(eff5 > base * 4.0, "Efficiency V (+26) must boost diamond pickaxe speed dramatically");

    let haste2 = loot::destroy_progress_with(stone, &DigContext { dig_speed_amp: Some(1), ..DigContext::basic(dia_pick) });
    assert!((haste2 - base * 1.4).abs() < 1e-4, "Haste II must multiply speed by 1.4");

    let fatigue3 = loot::destroy_progress_with(stone, &DigContext { mining_fatigue_amp: Some(2), ..DigContext::basic(dia_pick) });
    assert!((fatigue3 - base * 0.027).abs() < 1e-5, "Mining Fatigue III must multiply speed by 0.3^3 = 0.027");

    let sub_no_aqua = loot::destroy_progress_with(stone, &DigContext { eye_in_water: true, submerged_mining_speed: 0.2, ..DigContext::basic(dia_pick) });
    let sub_aqua = loot::destroy_progress_with(stone, &DigContext { eye_in_water: true, submerged_mining_speed: 1.0, ..DigContext::basic(dia_pick) });
    assert!((sub_no_aqua - base * 0.2).abs() < 1e-4, "underwater without Aqua Affinity must multiply by 0.2");
    assert!((sub_aqua - base).abs() < 1e-4, "Aqua Affinity (submerged_mining_speed=1.0) must negate water penalty");

    let airborne = loot::destroy_progress_with(stone, &DigContext { on_ground: false, ..DigContext::basic(dia_pick) });
    assert!((airborne - base * 0.2).abs() < 1e-4, "!on_ground must divide destroy speed by 5");

    let attr_fast = loot::destroy_progress_with(stone, &DigContext { block_break_speed: 2.0, ..DigContext::basic(dia_pick) });
    assert!((attr_fast - base * 2.0).abs() < 1e-4, "BLOCK_BREAK_SPEED must scale destroy progress");

    // Verify player_dig_context reads attributes & effects from Game.
    let (slot, _rx, _tx) = spawn_player(&mut g, "Miner", DimensionId::Overworld, [bp.x as f64 + 1.5, bp.y as f64, bp.z as f64 + 0.5], true);
    let eid = g.player(slot).unwrap().eid;
    g.cs.effect.set_transient_mod(eid, ATTR_MINING_EFFICIENCY, "test:eff", Some(26.0), 0);
    g.cs.effect.set_transient_mod(eid, ATTR_BLOCK_BREAK_SPEED, "test:bbs", Some(1.0), 0);
    g.cs.effect.set_transient_mod(eid, ATTR_SUBMERGED_MINING_SPEED, "test:aqua", Some(0.8), 0);
    add_effect(&mut g, eid, Effect::new("minecraft:conduit_power", 200, 0, false, true, true));
    let ctx = dig::player_dig_context(&g, g.players[slot].as_ref().unwrap());
    assert!((ctx.mining_efficiency - 26.0).abs() < 1e-4);
    assert!((ctx.block_break_speed - 2.0).abs() < 1e-4);
    assert!((ctx.submerged_mining_speed - 1.0).abs() < 1e-4);
    assert_eq!(ctx.dig_speed_amp, Some(0));

    // 2. Server-side `STOP_DESTROY_BLOCK` rejects premature insta-mine on obsidian.
    let (slot2, _rx2, _tx2) = spawn_player(&mut g, "AntiCheat", DimensionId::Overworld, [bp.x as f64 + 1.5, bp.y as f64, bp.z as f64 + 0.5], true);
    g.world.set_block(bp, obsidian);
    interact::player_action(&mut g, slot2, 0, bp, 1, 1); // START
    g.do_tick();
    interact::player_action(&mut g, slot2, 3, bp, 1, 2); // STOP after 1 tick (progress << 0.7)
    assert_eq!(g.world.get_block(bp.x, bp.y, bp.z), obsidian, "premature STOP_DESTROY_BLOCK must NOT break obsidian");

    // Valid dig: dirt with bare hand breaks in 15 ticks (progress >= 0.7 around tick 11 -> delayed destroy completes).
    let dirt = st("dirt");
    g.world.set_block(bp, dirt);
    interact::player_action(&mut g, slot2, 0, bp, 1, 3);
    for _ in 0..12 {
        g.do_tick();
    }
    interact::player_action(&mut g, slot2, 3, bp, 1, 4); // progress >= 0.7 -> queued for delayed destroy
    for _ in 0..5 {
        g.do_tick();
    }
    assert_eq!(g.world.get_block(bp.x, bp.y, bp.z), 0, "valid dig >= 0.7 must complete and break dirt");
}

#[test]
fn batch2_stackable_multiface_and_speleothem_placement() {
    let mut g = setup("b2-place-stackable");
    let o = BlockPos::new(g.spawn[0] as i32 + 20, 120, g.spawn[2] as i32);
    let b = &rine_data::get().blocks;
    g.world.set_block(o.offset(0, -1, 0), st("grass_block"));

    // 1. Snow layers 1 -> 2 -> 8.
    let snow_def = b.default_state("minecraft:snow");
    let snow1 = st("snow[layers=1]");
    g.world.set_block(o, snow1);
    assert!(place::can_replace_block(snow1, snow_def, 1, (0.5, 0.125, 0.5), false, true));
    let snow2 = place::placement_state(&g, snow_def, o, 1, (0.5, 0.125, 0.5), 0.0, 0.0).unwrap();
    assert_eq!(b.get_prop(snow2, "layers"), Some("2"));
    g.world.set_block(o, st("snow[layers=7]"));
    let snow8 = place::placement_state(&g, snow_def, o, 1, (0.5, 0.875, 0.5), 0.0, 0.0).unwrap();
    assert_eq!(b.get_prop(snow8, "layers"), Some("8"));
    assert!(!place::can_replace_block(snow8, snow_def, 1, (0.5, 1.0, 0.5), false, true));

    // 2. Candles 1 -> 4.
    let candle_def = b.default_state("minecraft:candle");
    g.world.set_block(o, st("candle[candles=1]"));
    assert!(place::can_replace_block(st("candle[candles=1]"), candle_def, 1, (0.5, 0.5, 0.5), false, true));
    let c2 = place::placement_state(&g, candle_def, o, 1, (0.5, 0.5, 0.5), 0.0, 0.0).unwrap();
    assert_eq!(b.get_prop(c2, "candles"), Some("2"));
    assert!(!place::can_replace_block(st("candle[candles=4]"), candle_def, 1, (0.5, 0.5, 0.5), false, true));

    // 3. Sea pickles 1 -> 4.
    let sp_def = b.default_state("minecraft:sea_pickle");
    g.world.set_block(o, st("sea_pickle[pickles=2,waterlogged=true]"));
    let sp3 = place::placement_state(&g, sp_def, o, 1, (0.5, 0.5, 0.5), 0.0, 0.0).unwrap();
    assert_eq!(b.get_prop(sp3, "pickles"), Some("3"));

    // 4. Flower beds (`pink_petals`, `wildflowers`, `leaf_litter`) 1 -> 4 + facing.
    for (name, prop) in [("minecraft:pink_petals", "flower_amount"), ("minecraft:wildflowers", "flower_amount"), ("minecraft:leaf_litter", "segment_amount")] {
        let def = b.default_state(name);
        g.world.set_block(o, 0);
        let p1 = place::placement_state(&g, def, o, 1, (0.5, 1.0, 0.5), 90.0, 0.0).unwrap();
        assert_eq!(b.get_prop(p1, prop), Some("1"));
        assert_eq!(b.get_prop(p1, "facing"), Some("east"));
        g.world.set_block(o, p1);
        assert!(place::can_replace_block(p1, def, 1, (0.5, 0.1, 0.5), false, true));
        let p2 = place::placement_state(&g, def, o, 1, (0.5, 0.1, 0.5), 90.0, 0.0).unwrap();
        assert_eq!(b.get_prop(p2, prop), Some("2"));
    }

    // 5. Turtle eggs 1 -> 4.
    let egg_def = b.default_state("minecraft:turtle_egg");
    g.world.set_block(o, st("turtle_egg[eggs=3,hatch=0]"));
    assert!(place::can_replace_block(st("turtle_egg[eggs=3,hatch=0]"), egg_def, 1, (0.5, 0.5, 0.5), false, true));
    let egg4 = place::placement_state(&g, egg_def, o, 1, (0.5, 0.5, 0.5), 0.0, 0.0).unwrap();
    assert_eq!(b.get_prop(egg4, "eggs"), Some("4"));

    // 6. Multiface (`glow_lichen`, `sculk_vein`, `resin_clump`) adds faces onto existing block.
    g.world.set_block(o.offset(0, -1, 0), st("stone"));
    g.world.set_block(o.offset(0, 0, -1), st("stone"));
    for mf_name in ["minecraft:glow_lichen", "minecraft:sculk_vein", "minecraft:resin_clump"] {
        let mf_def = b.default_state(mf_name);
        let initial = b.with_prop(mf_def, "down", "true").unwrap();
        g.world.set_block(o, initial);
        assert!(place::can_replace_block(initial, mf_def, 3, (0.5, 0.5, 0.5), false, true));
        let merged = place::placement_state(&g, mf_def, o, 3, (0.5, 0.5, 0.5), 180.0, 0.0).unwrap();
        assert_eq!(b.get_prop(merged, "down"), Some("true"));
        assert_eq!(b.get_prop(merged, "north"), Some("true"), "{mf_name} must add north face onto existing multiface block");
    }

    // 7. Pointed dripstone & sulfur_spike vertical_direction + thickness.
    let dp = o.offset(4, 2, 0);
    for dx in -1..=2 {
        ensure_chunk(&mut g, DimensionId::Overworld, ChunkPos::new((o.x >> 4) + dx, o.z >> 4));
    }
    g.world.set_block(dp.offset(0, 1, 0), st("stone"));
    g.world.set_block(dp, 0);
    g.world.set_block(dp.offset(0, -1, 0), 0);
    let pd_def = b.default_state("minecraft:pointed_dripstone");
    let ctx_down = crate::game::blocks::PlaceCtx {
        face: 0,
        cursor: (0.5, 0.0, 0.5),
        yaw: 0.0,
        pitch: -45.0,
        sneaking: false,
        clicked: dp.offset(0, 1, 0),
    };
    let stalactite = redstone::blocks_placement_dim(&g, DimensionId::Overworld, dp, pd_def, &ctx_down).unwrap();
    assert_eq!(b.get_prop(stalactite, "vertical_direction"), Some("down"));
    assert_eq!(b.get_prop(stalactite, "thickness"), Some("tip"));
    g.world.set_block(dp, stalactite);
    let lower = redstone::blocks_placement_dim(&g, DimensionId::Overworld, dp.offset(0, -1, 0), pd_def, &ctx_down).unwrap();
    assert_eq!(b.get_prop(lower, "vertical_direction"), Some("down"));
    g.world.set_block(dp.offset(0, -1, 0), lower);
    g.do_tick();
    assert_eq!(b.get_prop(g.world.get_block(dp.x, dp.y, dp.z), "thickness"), Some("frustum"));

    let ss_def = b.default_state("minecraft:sulfur_spike");
    let sp_pos = o.offset(6, 1, 0);
    g.world.set_block(sp_pos.offset(0, -1, 0), st("stone"));
    let ctx_up = crate::game::blocks::PlaceCtx {
        face: 1,
        cursor: (0.5, 1.0, 0.5),
        yaw: 0.0,
        pitch: 45.0,
        sneaking: false,
        clicked: sp_pos.offset(0, -1, 0),
    };
    let sp_up = redstone::blocks_placement_dim(&g, DimensionId::Overworld, sp_pos, ss_def, &ctx_up).unwrap();
    assert_eq!(b.get_prop(sp_up, "vertical_direction"), Some("up"));
    assert_eq!(b.get_prop(sp_up, "thickness"), Some("tip"));
}

#[test]
fn batch2_infested_ice_dragon_egg_and_respawn_anchor_offhand() {
    let mut g = setup("b2-block-mechanics");
    let o = BlockPos::new(g.spawn[0] as i32 + 28, 120, g.spawn[2] as i32);
    let (slot, _rx, _tx) = spawn_player(&mut g, "Breaker", DimensionId::Overworld, [o.x as f64 + 1.5, o.y as f64, o.z as f64 + 0.5], true);
    let b = &rine_data::get().blocks;

    // 1. `InfestedBlock.spawnAfterBreak`: spawns silverfish without Silk Touch, none with Silk Touch.
    let sf_ty = rine_data::get().entities.id("silverfish").unwrap() as u16;
    g.world.set_block(o, st("infested_stone"));
    g.player(slot).unwrap().inv.slots[36] = Stack::new(item_id("diamond_pickaxe"), 1);
    let sf_before = g.entities.list.iter().filter(|e| !e.removed && e.ty == sf_ty).count();
    interact::break_block(&mut g, slot, o, true);
    let sf_after = g.entities.list.iter().filter(|e| !e.removed && e.ty == sf_ty).count();
    assert_eq!(sf_after, sf_before + 1, "infested_stone without Silk Touch must spawn silverfish");

    g.world.set_block(o, st("infested_stone"));
    g.player(slot).unwrap().inv.slots[36] = enchanted_stack("diamond_pickaxe", "minecraft:silk_touch", 1);
    interact::break_block(&mut g, slot, o, true);
    let sf_silk = g.entities.list.iter().filter(|e| !e.removed && e.ty == sf_ty).count();
    assert_eq!(sf_silk, sf_after, "infested_stone with Silk Touch must NOT spawn silverfish");

    // 2. `IceBlock.playerDestroy`: turns to water over solid without Silk Touch; stays air with Silk Touch or over air.
    let water = b.default_state("minecraft:water");
    g.world.set_block(o.offset(0, -1, 0), st("stone"));
    g.world.set_block(o, st("ice"));
    g.player(slot).unwrap().inv.slots[36] = Stack::new(item_id("diamond_pickaxe"), 1);
    interact::break_block(&mut g, slot, o, true);
    assert_eq!(g.world.get_block(o.x, o.y, o.z), water, "ice broken over stone without Silk Touch must turn into water");

    g.world.set_block(o, st("ice"));
    g.player(slot).unwrap().inv.slots[36] = enchanted_stack("diamond_pickaxe", "minecraft:silk_touch", 1);
    interact::break_block(&mut g, slot, o, true);
    assert_eq!(g.world.get_block(o.x, o.y, o.z), 0, "ice broken with Silk Touch must stay air");

    g.world.set_block(o.offset(0, -1, 0), 0);
    g.world.set_block(o, st("ice"));
    g.player(slot).unwrap().inv.slots[36] = Stack::new(item_id("diamond_pickaxe"), 1);
    interact::break_block(&mut g, slot, o, true);
    assert_eq!(g.world.get_block(o.x, o.y, o.z), 0, "ice broken over air must stay air");
    assert!(snow::ice_melts_above(st("stone")));
    assert!(!snow::ice_melts_above(0));

    // 3. `DragonEggBlock.attack`: LMB in Survival teleports egg onto a valid floor cell.
    for dx in -4..=4 {
        for dz in -4..=4 {
            g.world.set_block(o.offset(dx, -1, dz), st("stone"));
            g.world.set_block(o.offset(dx, 0, dz), 0);
        }
    }
    g.world.set_block(o, st("dragon_egg"));
    g.player(slot).unwrap().gamemode = 0;
    interact::player_action(&mut g, slot, 0, o, 1, 1);
    assert_eq!(g.world.get_block(o.x, o.y, o.z), 0, "Survival LMB on dragon_egg must teleport it away");
    let mut found_teleported = false;
    for dx in -15..=15 {
        for dy in -7..=7 {
            for dz in -15..=15 {
                let p = o.offset(dx, dy, dz);
                if b.block_of(g.world.get_block(p.x, p.y, p.z)).name == "minecraft:dragon_egg" {
                    found_teleported = true;
                }
            }
        }
    }
    assert!(found_teleported, "dragon_egg must reappear at teleport destination");

    // 4. `RespawnAnchorBlock`: mainhand non-glowstone while offhand holds glowstone returns PASS
    // (does not explode in Overworld), allowing offhand glowstone to charge `1 -> 2` (`RespawnAnchorBlock.java:70-74`).
    let anchor = st("respawn_anchor[charges=1]");
    g.world.set_block(o, anchor);
    g.player(slot).unwrap().inv.slots[36] = Stack::new(item_id("stone"), 1); // mainhand: non-glowstone
    g.player(slot).unwrap().inv.slots[45] = Stack::new(item_id("glowstone"), 4); // offhand: glowstone
    interact::use_item_on(&mut g, slot, 0, o, 1, (0.5, 1.0, 0.5), 1);
    assert_eq!(b.get_prop(g.world.get_block(o.x, o.y, o.z), "charges"), Some("1"), "mainhand non-glowstone with offhand glowstone must PASS without exploding");
    interact::use_item_on(&mut g, slot, 1, o, 1, (0.5, 1.0, 0.5), 2);
    assert_eq!(b.get_prop(g.world.get_block(o.x, o.y, o.z), "charges"), Some("2"), "offhand glowstone must charge respawn_anchor");
}

#[test]
fn batch2_cauldron_baby_hatching_noteblock_target_and_wooden_button_arrow() {
    let mut g = setup("b2-cauldron-hatch-redstone");
    let o = BlockPos::new(g.spawn[0] as i32 + 36, 120, g.spawn[2] as i32);
    for cx in ((o.x - 16) >> 4)..=((o.x + 32) >> 4) {
        ensure_chunk(&mut g, DimensionId::Overworld, ChunkPos::new(cx, o.z >> 4));
    }
    let b = &rine_data::get().blocks;
    let cids = components::ids();
    let (slot, _rx, _tx) = spawn_player(&mut g, "Alchemist", DimensionId::Overworld, [o.x as f64 + 1.5, o.y as f64, o.z as f64 + 0.5], true);

    // 1. Cauldron water bottle fill, glass bottle drain, dyed armor clean, banner pop, shulker wash.
    g.world.set_block(o, st("cauldron"));
    let mut water_bottle = Stack::new(item_id("potion"), 1);
    water_bottle.set_component_nbt(cids.potion_contents, Tag::Compound(vec![("potion".to_string(), Tag::String("minecraft:water".to_string()))]));
    g.player(slot).unwrap().inv.slots[36] = water_bottle;
    let hand_st = g.player(slot).unwrap().inv.slots[36].clone();
    let cst = g.world.get_block(o.x, o.y, o.z);
    assert!(cauldron::interact_cauldron(&mut g, slot, 36, o, cst, &hand_st));
    assert_eq!(b.get_prop(g.world.get_block(o.x, o.y, o.z), "level"), Some("1"));
    assert_eq!(g.player(slot).unwrap().inv.slots[36].item, item_id("glass_bottle"));

    // Glass bottle drains water cauldron back to empty cauldron & fills water potion.
    let hand_st = g.player(slot).unwrap().inv.slots[36].clone();
    let cst = g.world.get_block(o.x, o.y, o.z);
    assert!(cauldron::interact_cauldron(&mut g, slot, 36, o, cst, &hand_st));
    assert_eq!(b.block_of(g.world.get_block(o.x, o.y, o.z)).name, "minecraft:cauldron");
    assert_eq!(g.player(slot).unwrap().inv.slots[36].item, item_id("potion"));

    // Dyed leather chestplate cleaning.
    g.world.set_block(o, st("water_cauldron[level=3]"));
    let mut tunic = Stack::new(item_id("leather_chestplate"), 1);
    tunic.set_component_nbt(cids.dyed_color, Tag::Int(0xFF0000));
    g.player(slot).unwrap().inv.slots[36] = tunic;
    let hand_st = g.player(slot).unwrap().inv.slots[36].clone();
    let cst = g.world.get_block(o.x, o.y, o.z);
    assert!(cauldron::interact_cauldron(&mut g, slot, 36, o, cst, &hand_st));
    assert!(!g.player(slot).unwrap().inv.slots[36].has_component(cids.dyed_color), "cauldron must clear dyed_color");
    assert_eq!(b.get_prop(g.world.get_block(o.x, o.y, o.z), "level"), Some("2"));

    // Banner layer pop.
    let mut banner = Stack::new(item_id("white_banner"), 1);
    banner.set_component_nbt(
        cids.banner_patterns,
        Tag::List(vec![
            Tag::Compound(vec![("pattern".to_string(), Tag::String("minecraft:stripe_top".to_string())), ("color".to_string(), Tag::String("red".to_string()))]),
            Tag::Compound(vec![("pattern".to_string(), Tag::String("minecraft:border".to_string())), ("color".to_string(), Tag::String("blue".to_string()))]),
        ]),
    );
    g.player(slot).unwrap().inv.slots[36] = banner;
    let hand_st = g.player(slot).unwrap().inv.slots[36].clone();
    let cst = g.world.get_block(o.x, o.y, o.z);
    assert!(cauldron::interact_cauldron(&mut g, slot, 36, o, cst, &hand_st));
    let banner_tag = g.player(slot).unwrap().inv.slots[36].component_nbt_cow(cids.banner_patterns);
    if let Some(Tag::List(list)) = banner_tag.as_deref() {
        assert_eq!(list.len(), 1, "cauldron must pop exactly 1 banner pattern layer");
    } else {
        panic!("expected 1 remaining banner pattern");
    }
    assert_eq!(b.get_prop(g.world.get_block(o.x, o.y, o.z), "level"), Some("1"));

    // Dyed shulker box -> undyed shulker_box preserving contents.
    let mut shulker = Stack::new(item_id("red_shulker_box"), 1);
    shulker.set_component_nbt(cids.container, Stack::container_tag(&[Stack::new(item_id("diamond"), 2)]));
    g.player(slot).unwrap().inv.slots[36] = shulker;
    let hand_st = g.player(slot).unwrap().inv.slots[36].clone();
    let cst = g.world.get_block(o.x, o.y, o.z);
    assert!(cauldron::interact_cauldron(&mut g, slot, 36, o, cst, &hand_st));
    assert_eq!(g.player(slot).unwrap().inv.slots[36].item, item_id("shulker_box"));
    assert_eq!(g.player(slot).unwrap().inv.slots[36].container_items(27).unwrap()[0].item, item_id("diamond"));
    assert_eq!(b.block_of(g.world.get_block(o.x, o.y, o.z)).name, "minecraft:cauldron");

    // 2. Baby hatching: turtle_egg, sniffer_egg, dried_ghast.
    let turtle_ty = rine_data::get().entities.id("turtle").unwrap() as u16;
    let sniffer_ty = rine_data::get().entities.id("sniffer").unwrap() as u16;
    let ghast_ty = rine_data::get().entities.id("happy_ghast").unwrap() as u16;

    // Sniffer egg final hatch tick.
    let sn_pos = o.offset(2, 0, 0);
    g.world.set_block(sn_pos, st("sniffer_egg[hatch=2]"));
    redstone::test_misc_tick(&mut g, DimensionId::Overworld, sn_pos, st("sniffer_egg[hatch=2]"));
    assert!(
        g.entities.list.iter().any(|e| !e.removed && e.ty == sniffer_ty && matches!(&e.kind, Kind::Mob(m) if m.is_baby && m.baby_age == -24_000)),
        "sniffer_egg hatch=2 must spawn baby sniffer"
    );

    // Dried ghast final hydration tick.
    let gh_pos = o.offset(4, 0, 0);
    g.world.set_block(gh_pos, st("dried_ghast[hydration=3,waterlogged=true]"));
    redstone::test_misc_tick(&mut g, DimensionId::Overworld, gh_pos, st("dried_ghast[hydration=3,waterlogged=true]"));
    assert!(
        g.entities.list.iter().any(|e| !e.removed && e.ty == ghast_ty && matches!(&e.kind, Kind::Mob(m) if m.is_baby && m.baby_age == -24_000)),
        "dried_ghast hydration=3 must spawn baby happy_ghast"
    );

    // Turtle egg final hatch (night time guarantees `should_update_hatch_level` succeeds deterministically within a few rolls).
    let tu_pos = o.offset(6, 0, 0);
    g.world.set_block(tu_pos.offset(0, -1, 0), st("sand"));
    g.world.set_block(tu_pos, st("turtle_egg[eggs=2,hatch=2]"));
    g.day_time = 21_700;
    for _ in 0..20 {
        let cur = g.world.get_block(tu_pos.x, tu_pos.y, tu_pos.z);
        if b.is_air(cur) {
            break;
        }
        redstone::test_misc_random_tick(&mut g, DimensionId::Overworld, tu_pos, cur);
    }
    let baby_turtles = g.entities.list.iter().filter(|e| !e.removed && e.ty == turtle_ty && matches!(&e.kind, Kind::Mob(m) if m.is_baby)).count();
    assert_eq!(baby_turtles, 2, "turtle_egg[eggs=2,hatch=2] must hatch 2 baby turtles");

    // 3. NoteBlock custom skull `note_block_sound` copied from placed `player_head` item + mob head imitate sounds.
    let nb = o.offset(8, 0, 0);
    g.world.set_block(nb, st("note_block"));
    let mut head_stack = Stack::new(item_id("player_head"), 1);
    head_stack.set_component_nbt(cids.note_block_sound, Tag::String("minecraft:entity.creeper.primed".to_string()));
    if let Some(p) = g.player(slot) {
        p.pos = [nb.x as f64 + 2.0, nb.y as f64, nb.z as f64 + 0.5];
        p.sneaking = true;
        p.held = 0;
        p.inv.slots[36] = head_stack;
    }
    interact::use_item_on(&mut g, slot, 0, nb, 1, (0.5, 1.0, 0.5), 10);
    if let Some(p) = g.player(slot) {
        p.sneaking = false;
    }
    assert_eq!(b.block_of(g.world.get_block(nb.x, nb.y + 1, nb.z)).name, "minecraft:player_head");
    let found_sound = redstone::test_note_block_sound(&mut g, DimensionId::Overworld, nb);
    assert_eq!(
        found_sound.as_deref(),
        Some("minecraft:entity.creeper.primed"),
        "placing player_head with minecraft:note_block_sound must persist to SkullBlockEntity for NoteBlock"
    );
    assert_eq!(redstone::engine::note_sound_for_instrument("zombie"), ("block.note_block.imitate.zombie", false));
    assert_eq!(redstone::engine::note_sound_for_instrument("skeleton"), ("block.note_block.imitate.skeleton", false));
    assert_eq!(redstone::engine::note_sound_for_instrument("creeper"), ("block.note_block.imitate.creeper", false));
    assert_eq!(redstone::engine::note_sound_for_instrument("dragon"), ("block.note_block.imitate.ender_dragon", false));
    assert_eq!(redstone::engine::note_sound_for_instrument("wither_skeleton"), ("block.note_block.imitate.wither_skeleton", false));
    assert_eq!(redstone::engine::note_sound_for_instrument("piglin"), ("block.note_block.imitate.piglin", false));
    assert_eq!(redstone::engine::note_sound_for_instrument("harp"), ("block.note_block.harp", true));

    // 4. TargetBlock `target_hit_dim`: bullseye -> power 15, resets after 20t (arrow).
    let tp = o.offset(10, 0, 0);
    g.world.set_block(tp, st("target[power=0]"));
    let pwr = redstone::target_hit_dim(
        &mut g,
        DimensionId::Overworld,
        tp,
        2,
        [tp.x as f64 + 0.5, tp.y as f64 + 0.5, tp.z as f64],
        true,
    );
    assert_eq!(pwr, 15, "center hit on target must yield power 15");
    assert_eq!(b.get_prop(g.world.get_block(tp.x, tp.y, tp.z), "power"), Some("15"));
    for _ in 0..22 {
        g.do_tick();
    }
    assert_eq!(b.get_prop(g.world.get_block(tp.x, tp.y, tp.z), "power"), Some("0"), "target must reset to power 0 after 20t");

    // 5. Wooden button held down by stuck arrow until removed.
    let bp = o.offset(12, 0, 0);
    g.world.set_block(bp.offset(0, -1, 0), st("stone"));
    g.world.set_block(bp, st("oak_button[face=floor,facing=north,powered=false]"));
    let arrow_eid = entity::spawn_arrow(
        &mut g,
        0,
        [bp.x as f64 + 0.5, bp.y as f64 + 0.1, bp.z as f64 + 0.5],
        [0.0; 3],
        2.0,
        1,
        false,
    );
    for _ in 0..5 {
        g.do_tick();
    }
    assert_eq!(b.get_prop(g.world.get_block(bp.x, bp.y, bp.z), "powered"), Some("true"), "arrow inside wooden button must press it");
    if let Some(e) = g.entities.list.iter_mut().find(|e| e.eid == arrow_eid) {
        e.removed = true;
    }
    for _ in 0..35 {
        g.do_tick();
    }
    assert_eq!(b.get_prop(g.world.get_block(bp.x, bp.y, bp.z), "powered"), Some("false"), "wooden button must release once arrow is gone");
}
