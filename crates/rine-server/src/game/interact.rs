//! Digging, placing, item use, inventory clicks, damage and respawn.

use super::entity;
use super::player::{Dig, Player};
use crate::stack::Stack;
use super::Game;
use crate::out;
use rine_protocol::{BlockPos, ProtoError, Reader};

pub fn player_action(g: &mut Game, slot: usize, action: i32, pos: BlockPos, dir: u8, seq: i32) {
    let tick = g.tick;
    let Some(p) = g.player(slot) else { return };
    match action {
        0 => {
            // START_DESTROY_BLOCK
            if !within_reach(p.eye(), pos, 6.0) {
                p.ack(seq);
                return;
            }
            if p.gamemode == 1 {
                break_block(g, slot, pos, false);
            } else if p.gamemode == 0 {
                let tool = p.inv.hotbar(p.held).item;
                let st = g.world.get_block(pos.x, pos.y, pos.z);
                let progress = super::loot::destroy_progress(st, tool);
                if progress >= 1.0 {
                    break_block(g, slot, pos, true);
                } else {
                    // a new dig replaces an older one: clear the old stage
                    stop_dig(g, slot, -1);
                    // vanilla: destroyBlockProgress(state) right away
                    let stage = ((progress * 10.0) as i32).clamp(0, 9);
                    let eid = g.player(slot).map(|p| p.eid).unwrap_or(0);
                    if let Some(p) = g.player(slot) {
                        p.digging = Some(Dig { pos, start: tick, dir, stage });
                    }
                    send_stage(g, eid, pos, stage);
                }
            }
            if let Some(p) = g.player(slot) {
                p.ack(seq);
            }
        }
        1 => {
            // CHANGE_DESTROY_DIRECTION: the crosshair moved to another face of
            // the block being mined. The dig continues (vanilla only updates
            // destroyDirection here).
            if let Some(d) = p.digging.as_mut() {
                if d.pos == pos {
                    d.dir = dir;
                }
            }
            p.ack(seq);
        }
        2 => {
            // ABORT_DESTROY_BLOCK
            stop_dig(g, slot, -1);
            if let Some(p) = g.player(slot) {
                p.ack(seq);
            }
        }
        3 => {
            // STOP_DESTROY_BLOCK: client finished digging. Accept if the dig
            // started on this block (client-side break time prediction).
            // vanilla only acts on the block being mined (destroyPos)
            let dig = if matches!(p.digging, Some(d) if d.pos == pos) { p.digging.take() } else { None };
            let ok = dig.is_some() && p.gamemode == 0;
            if let Some(d) = dig {
                // vanilla: destroyBlockProgress(-1) before destroyAndAck
                let eid = p.eid;
                if d.stage >= 0 {
                    send_stage(g, eid, d.pos, -1);
                }
            }
            if ok {
                break_block(g, slot, pos, true);
            } else {
                // resync the block
                let st = g.world.get_block(pos.x, pos.y, pos.z);
                let p = g.player(slot).unwrap();
                p.send(out::block_update(pos, st));
            }
            if let Some(p) = g.player(slot) {
                p.ack(seq);
            }
        }
        4 | 5 => {
            // drop all / drop one from hand
            let held = 36 + p.held as usize;
            let s = p.inv.slots[held].clone();
            if s.is_empty() {
                return;
            }
            let n = if action == 4 { s.count } else { 1 };
            p.inv.slots[held].count -= n;
            if p.inv.slots[held].count <= 0 {
                p.inv.slots[held] = Stack::EMPTY;
            }
            let sid = p.inv.state_id;
            let item = p.inv.slots[held].clone();
            p.send(out::container_slot(0, sid, held as i16, &item));
            entity::drop_from_player(g, slot, s.with_count(n), true);
            super::track::equipment_changed(g, slot);
        }
        6 => super::survival::release_use_item(g, slot),
        7 => {
            // swap with offhand
            let held = 36 + p.held as usize;
            p.inv.slots.swap(held, 45);
            let inv = p.inventory_packet();
            p.send(inv);
            super::track::equipment_changed(g, slot);
        }
        _ => {}
    }
}

/// Breaking stage for everyone within 32 blocks except the miner (vanilla
/// `ServerLevel.destroyBlockProgress` skips the breaker's id). `-1` clears it.
fn send_stage(g: &mut Game, eid: i32, pos: BlockPos, stage: i32) {
    let progress = if stage < 0 { 255 } else { stage as u8 };
    let f = out::frame(out::block_destruction(eid, pos, progress));
    let miner = g.by_eid.get(&eid).copied();
    super::track::send_near(g, [pos.x as f64, pos.y as f64, pos.z as f64], 32.0, miner, &f);
}

/// Cancel the player's dig (abort, or a dig replaced by another one). The
/// stage is cleared for viewers when `stage` is `-1`.
fn stop_dig(g: &mut Game, slot: usize, stage: i32) {
    let Some(p) = g.player(slot) else { return };
    let Some(d) = p.digging.take() else { return };
    let eid = p.eid;
    if d.stage >= 0 || stage < 0 {
        send_stage(g, eid, d.pos, stage);
    }
}

/// Per-tick breaking feedback while a survival dig is in progress, as vanilla
/// `ServerPlayerGameMode.tick`: the breaking stage goes to the other players
/// nearby, and every tick a level event with no source goes to everyone within
/// 64 blocks, the miner included. 2020 (every 4th tick) is the mining hit sound
/// the client plays itself; 2021 only shows particles. The miner's client draws
/// its own cracks and predicts the first hit and the final break.
pub fn dig_tick(g: &mut Game) {
    let tick = g.tick;
    for slot in 0..g.players.len() {
        let Some(p) = g.players[slot].as_ref() else { continue };
        let Some(mut d) = p.digging else { continue };
        let eid = p.eid;
        let tool = p.inv.hotbar(p.held).item;
        let st = g.world.get_block(d.pos.x, d.pos.y, d.pos.z);
        if rine_data::get().blocks.is_air(st) {
            // the block went away (explosion, water, another player): end the dig
            if let Some(p) = g.player(slot) {
                p.digging = None;
            }
            send_stage(g, eid, d.pos, -1);
            continue;
        }
        let spent = tick.saturating_sub(d.start);
        let per_tick = super::loot::destroy_progress(st, tool);
        // vanilla: state = (int)(destroyProgress * 10), no clamp below 10
        let stage = (((per_tick as f64) * (spent as f64 + 1.0) * 10.0) as i32).clamp(0, 10);
        if stage != d.stage {
            d.stage = stage;
            send_stage(g, eid, d.pos, stage);
        }
        let event = if spent % 4 == 0 { 2020 } else { 2021 };
        let f = out::frame(out::level_event(event, d.pos, d.dir as i32));
        let at = [d.pos.x as f64, d.pos.y as f64, d.pos.z as f64];
        super::track::send_near(g, at, 64.0, None, &f);
        if let Some(p) = g.player(slot) {
            p.digging = Some(d);
        }
    }
}

fn within_reach(eye: [f64; 3], pos: BlockPos, r: f64) -> bool {
    let dx = pos.x as f64 + 0.5 - eye[0];
    let dy = pos.y as f64 + 0.5 - eye[1];
    let dz = pos.z as f64 + 0.5 - eye[2];
    dx * dx + dy * dy + dz * dz <= (r + 1.0) * (r + 1.0)
}

pub fn break_block(g: &mut Game, slot: usize, pos: BlockPos, drops: bool) {
    let st = g.world.get_block(pos.x, pos.y, pos.z);
    let b = &rine_data::get().blocks;
    if b.is_air(st) || b.state(st).hardness < 0.0 {
        return; // air or unbreakable (bedrock)
    }
    let eid = g.player(slot).map(|p| p.eid).unwrap_or(0);
    let name = g.player(slot).map(|p| p.name.clone()).unwrap_or_default();
    let ev = rine_plugin::Event::BlockBreak { name, x: pos.x, y: pos.y, z: pos.z, block: super::plugins::block_name(st) };
    if super::plugins::check(g, rine_plugin::SyncKind::BlockBreak, ev) {
        if let Some(p) = g.player(slot) {
            p.send(out::block_update(pos, st));
        }
        return;
    }
    // Shulker boxes keep their contents on the dropped item (`ShulkerBoxBlock.playerWillDestroy`).
    let is_shulker = b.block_of(st).name.ends_with("shulker_box");
    let shulker_drop = if is_shulker {
        let item = b.state(st).item;
        let mut s = Stack::new(item, 1);
        g.add_block_data_to_item(pos, st, &mut s);
        let has_data = s.has_components();
        // Drop in survival always (when block_drops is true); drop in creative only if non-empty/named.
        if (drops && g.rules.bool("block_drops")) || (!drops && has_data) {
            Some(s)
        } else {
            None
        }
    } else {
        None
    };

    // two-block structures (doors, tall plants, beds) break together
    let other = super::interact::other_half(st, pos);
    g.world.set_block(pos, 0);
    super::survival::exhaust(g, slot, super::survival::EXHAUSTION_MINE);
    super::containers::block_removed(g, pos, st);
    if let Some(o) = other {
        if b.block_of(g.world.get_block(o.x, o.y, o.z)).id == b.block_of(st).id {
            g.world.set_block(o, 0);
        }
    }
    // break particles + sound for everyone nearby (level event 2001)
    let f = out::frame(out::level_event(2001, pos, st as i32));
    let cp = rine_world::ChunkPos::new(pos.x >> 4, pos.z >> 4);
    // vanilla: levelEvent(player, 2001, ...) skips the breaker, whose client
    // already played the particles and sound when it predicted the break
    let skip = if eid != 0 { Some(slot) } else { None };
    g.send_chunk_viewers_except(cp, &f, skip);
    if let Some(s) = shulker_drop {
        entity::spawn_item(g, [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5], [0.0, 0.2, 0.0], s, 10);
    } else if drops && g.rules.bool("block_drops") {
        let tool = g.player(slot).map(|p| p.inv.hotbar(p.held)).unwrap_or(Stack::EMPTY);
        let item_drops = super::loot::block_drops(st, tool.item);
        let seed = (pos.x as u64) ^ ((pos.z as u64) << 20) ^ ((pos.y as u64) << 40) ^ g.tick;
        let had_drops = !item_drops.is_empty();
        for d in item_drops {
            let off = entity::rand_f64(seed);
            entity::spawn_item(
                g,
                [pos.x as f64 + 0.25 + off * 0.5, pos.y as f64 + 0.25, pos.z as f64 + 0.25 + (1.0 - off) * 0.5],
                [(off - 0.5) * 0.2, 0.2, (0.5 - off) * 0.2],
                d,
                10,
            );
        }
        let xp = crate::combat_data::block_xp_drop(st, seed);
        if xp > 0 && (had_drops || b.block_of(st).name == "minecraft:spawner") {
            g.entities.spawn_xp_orbs(&mut g.next_eid, [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5], xp, seed);
        }
    }
    // wear is applied after the drops, which use the tool as it was
    let name = b.block_of(st).name.clone();
    super::durability::on_mine(g, slot, &name, b.state(st).hardness);
}

pub fn other_half(st: u16, pos: BlockPos) -> Option<BlockPos> {
    let b = &rine_data::get().blocks;
    match b.get_prop(st, "half") {
        Some("lower") => Some(pos.offset(0, 1, 0)),
        Some("upper") => Some(pos.offset(0, -1, 0)),
        _ => None,
    }
}

pub fn use_item_on(g: &mut Game, slot: usize, hand: i32, pos: BlockPos, face: u8, cursor: (f32, f32, f32), seq: i32) {
    let Some(p) = g.player(slot) else { return };
    if p.gamemode == 3 || !within_reach(p.eye(), pos, 6.0) {
        p.ack(seq);
        return;
    }
    let inv_slot = if hand == 1 { 45 } else { 36 + p.held as usize };
    let stack = p.inv.slots[inv_slot].clone();
    let (yaw, pitch, sneaking, gm) = (p.yaw, p.pitch, p.sneaking, p.gamemode);
    let clicked = g.world.get_block(pos.x, pos.y, pos.z);
    let b = &rine_data::get().blocks;

    // interacting with blocks (doors, trapdoors, fence gates, TNT + flint)
    if !sneaking || stack.is_empty() {
        if super::cmd::cmdblock::on_use(g, slot, pos) {
            if let Some(p) = g.player(slot) {
                p.ack(seq);
            }
            return;
        }
        if super::containers::open_block(g, slot, pos, clicked) {
            if let Some(p) = g.player(slot) {
                p.ack(seq);
            }
            return;
        }
        if super::place::interact_block(g, slot, pos, clicked, stack.clone(), inv_slot) {
            if let Some(p) = g.player(slot) {
                p.ack(seq);
            }
            return;
        }
    }

    // block families: `useItemOn` / `useWithoutItem`, then `ItemStack.useOn`
    let can_eat = g.player(slot).map(|p| super::survival::can_eat(p)).unwrap_or(false);
    // a sign's block entity, read for the family (`SignBlockEntity` at the click)
    let sign = match g.player(slot).map(|p| (p.uuid, p.gamemode)) {
        Some((uuid, gm)) if super::blocks::beh(clicked) == super::blocks::Beh::Sign => {
            super::blocks::signs::snapshot(g, pos, uuid, gm == 0 || gm == 1)
        }
        _ => Default::default(),
    };
    let uctx = super::blocks::UseCtx {
        item: stack.item,
        count: stack.count,
        damage: stack.damage,
        main_hand: hand != 1,
        creative: gm == 1,
        sneaking,
        face,
        cursor,
        yaw,
        pos: g.player(slot).map(|p| p.pos).unwrap_or_default(),
        can_eat,
        other: g.player(slot).map(|p| p.inv.slots[if hand == 1 { 36 + p.held as usize } else { 45 }].item).unwrap_or(0),
        sign,
    };
    {
        use super::blocks::Res;
        use super::redstone::UseStep;
        let mut res = Res::Pass;
        if !sneaking || stack.is_empty() {
            res = super::redstone::blocks_use(g, slot, pos, &uctx, UseStep::Block);
        }
        // `ItemStack.useOn` passes in adventure (`!mayBuild`; no `can_place_on` yet)
        if res == Res::Pass && !stack.is_empty() && gm != 2 {
            res = super::redstone::blocks_use(g, slot, pos, &uctx, UseStep::Item);
        }
        match res {
            Res::Pass | Res::TryEmptyHand => {}
            Res::Fail => {
                resync(g, slot, pos, seq);
                return;
            }
            Res::Bed(b) => {
                super::sleep::bed_use(g, slot, b);
                if let Some(p) = g.player(slot) {
                    p.ack(seq);
                }
                return;
            }
            Res::Done(o) => {
                apply_use(g, slot, inv_slot, o);
                if let Some(p) = g.player(slot) {
                    p.ack(seq);
                }
                return;
            }
        }
    }

    if !stack.is_empty() && (g.spawn_egg_use_on(slot, inv_slot, pos, face, &stack) || g.use_special_item_on(slot, inv_slot, pos, face, cursor, &stack, sneaking)) {
        if let Some(p) = g.player(slot) {
            p.ack(seq);
        }
        return;
    }

    let place_state = super::items::places(stack.item);
    if stack.is_empty() || place_state == 0 {
        if let Some(p) = g.player(slot) {
            p.ack(seq);
        }
        return;
    }
    // clicking the open side of a single slab with the same slab makes a double slab
    let slab_merge = b.block_of(clicked).id == b.block_of(place_state).id
        && matches!((b.get_prop(clicked, "type"), face), (Some("bottom"), 1) | (Some("top"), 0));
    let target = if slab_merge || (b.has(clicked, rine_data::blocks::flag::REPLACEABLE) && !b.is_air(clicked)) { pos } else { pos.relative(face) };
    let existing = g.world.get_block(target.x, target.y, target.z);
    if !slab_merge && !(b.is_air(existing) || b.has(existing, rine_data::blocks::flag::REPLACEABLE)) || !(rine_world::MIN_Y..=rine_world::MAX_Y).contains(&target.y) {
        resync(g, slot, target, seq);
        return;
    }
    // don't place blocks inside players
    let ctx = super::blocks::PlaceCtx { face, cursor, yaw, pitch, sneaking, clicked: pos };
    let st = super::place::placement_state(g, place_state, target, face, cursor, yaw, pitch)
        .map(|st| super::redstone::placement_state(g, target, st))
        .map(|st| super::blockinv::chest_placement(g, st, target, face, sneaking))
        .and_then(|st| super::redstone::blocks_placement(g, target, st, &ctx));
    let Some(st) = st else {
        resync(g, slot, target, seq);
        return;
    };
    if !b.has(st, rine_data::blocks::flag::NO_COLLISION) && g.players.iter().flatten().any(|o| intersects_player(o.pos, target)) {
        resync(g, slot, target, seq);
        return;
    }
    let pname = g.player(slot).map(|p| p.name.clone()).unwrap_or_default();
    let ev = rine_plugin::Event::BlockPlace { name: pname, x: target.x, y: target.y, z: target.z, block: super::plugins::block_name(st) };
    if super::plugins::check(g, rine_plugin::SyncKind::BlockPlace, ev) {
        resync(g, slot, target, seq);
        return;
    }
    g.world.set_block(target, st);
    super::place::after_place(g, target, st);
    let skip_sign_editor = g.apply_item_to_placed_block(slot, target, st, &stack);
    if !skip_sign_editor {
        super::blocks::signs::on_placed(g, slot, target);
    }
    super::redstone::placed(g, target);
    g.check_placed_block_advancements(slot, st);
    g.try_spawn_golem_at(target, st);
    let p = g.player(slot).unwrap();
    if gm != 1 {
        p.inv.slots[inv_slot].count -= 1;
        if p.inv.slots[inv_slot].count <= 0 {
            p.inv.slots[inv_slot] = Stack::EMPTY;
        }
        let sid = p.inv.state_id;
        let it = p.inv.slots[inv_slot].clone();
        p.send(out::container_slot(0, sid, inv_slot as i16, &it));
        super::track::equipment_changed(g, slot);
    }
    if let Some(p) = g.player(slot) {
        p.ack(seq);
    }
}

/// Effects of a block use on the player (`blocks::UseOut`).
fn apply_use(g: &mut Game, slot: usize, inv_slot: usize, o: super::blocks::UseOut) {
    use super::blocks::ItemOp;
    let mut drop: Vec<Stack> = Vec::new();
    match o.item {
        ItemOp::Keep => {}
        ItemOp::Damage(n) => super::durability::wear(g, slot, inv_slot, n),
        ItemOp::Shrink(n) => {
            if let Some(p) = g.player(slot) {
                if p.gamemode != 1 {
                    let s = &mut p.inv.slots[inv_slot];
                    s.count -= n;
                    if s.count <= 0 {
                        *s = Stack::EMPTY;
                    }
                }
            }
        }
        ItemOp::Fill(item) => {
            if let Some(p) = g.player(slot) {
                let result = Stack::new(item, 1);
                if p.gamemode == 1 {
                    if !p.inv.slots.iter().any(|s| s.item == item && !s.is_empty()) {
                        let left = p.inv.add(result.clone());
                        if left > 0 {
                            drop.push(result.with_count(left));
                        }
                    }
                } else {
                    let s = &mut p.inv.slots[inv_slot];
                    s.count -= 1;
                    if s.count <= 0 {
                        *s = result;
                    } else {
                        let left = p.inv.add(result.clone());
                        if left > 0 {
                            drop.push(result.with_count(left));
                        }
                    }
                }
            }
        }
        ItemOp::Set(item, count) => {
            if let Some(p) = g.player(slot) {
                p.inv.slots[inv_slot] = Stack::new(item, count);
            }
        }
    }
    if let Some((item, count)) = o.give {
        if let Some(p) = g.player(slot) {
            let st = Stack::new(item, count);
            let left = p.inv.add(st.clone());
            if left > 0 {
                drop.push(st.with_count(left));
            }
        }
    }
    if let Some((n, m)) = o.food {
        super::survival::eat_block(g, slot, n, m);
    }
    if let Some(op) = o.sign {
        super::blocks::signs::apply(g, slot, op);
    }
    if o.item != ItemOp::Keep || o.give.is_some() {
        if let Some(p) = g.player(slot) {
            let inv = p.inventory_packet();
            p.send(inv);
        }
        super::track::equipment_changed(g, slot);
    }
    for s in drop {
        super::entity::drop_from_player(g, slot, s, false);
    }
}

fn intersects_player(pp: [f64; 3], b: BlockPos) -> bool {
    let (x0, x1) = (pp[0] - 0.3, pp[0] + 0.3);
    let (y0, y1) = (pp[1], pp[1] + 1.8);
    let (z0, z1) = (pp[2] - 0.3, pp[2] + 0.3);
    x1 > b.x as f64 && x0 < b.x as f64 + 1.0 && y1 > b.y as f64 && y0 < b.y as f64 + 1.0 && z1 > b.z as f64 && z0 < b.z as f64 + 1.0
}

fn resync(g: &mut Game, slot: usize, pos: BlockPos, seq: i32) {
    let st = g.world.get_block(pos.x, pos.y, pos.z);
    let Some(p) = g.player(slot) else { return };
    p.send(out::block_update(pos, st));
    let inv = p.inventory_packet();
    p.send(inv);
    p.ack(seq);
}

pub fn use_item(g: &mut Game, slot: usize, _hand: i32, seq: i32, _yaw: f32, _pitch: f32) {
    // eating is client-driven; food is applied on RELEASE/finish in a later
    // milestone. Acknowledge so the client doesn't roll back.
    if let Some(p) = g.player(slot) {
        p.ack(seq);
    }
}

/// Window clicks. Window 0 (player inventory): the client already applied
/// the click locally and tells us the resulting slots; we accept item ids
/// and counts it reports (components are not modelled yet).
pub fn container_click(g: &mut Game, slot: usize, r: &mut Reader) -> Result<(), ProtoError> {
    let window = r.varint()?;
    let _state = r.varint()?;
    let _slot = r.i16()?;
    let _button = r.i8()?;
    let _mode = r.varint()?;
    let n = r.varint()?;
    if !(0..=128).contains(&n) {
        return Err(ProtoError::Invalid("too many slots"));
    }
    let mut changed = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let s = r.i16()?;
        let st = read_hashed(r)?;
        changed.push((s, st));
    }
    let carried = read_hashed(r)?;
    let Some(p) = g.player(slot) else { return Ok(()) };
    if window == 0 {
        for (s, st) in changed {
            if (0..46).contains(&s) {
                p.inv.slots[s as usize] = st;
            }
        }
        p.inv.cursor = carried;
        super::track::equipment_changed(g, slot);
    }
    Ok(())
}

fn read_hashed(r: &mut Reader) -> Result<Stack, ProtoError> {
    if !r.bool()? {
        return Ok(Stack::EMPTY);
    }
    let item = r.varint()? as u32;
    let count = r.varint()?;
    let added = r.varint()?;
    for _ in 0..added.clamp(0, 256) {
        r.varint()?;
        r.i32()?;
    }
    let removed = r.varint()?;
    for _ in 0..removed.clamp(0, 256) {
        r.varint()?;
    }
    Ok(Stack::new(item, count.clamp(0, 99)))
}

pub fn container_close(g: &mut Game, slot: usize) {
    // return crafting grid + cursor items to the inventory
    let Some(p) = g.player(slot) else { return };
    let mut back = Vec::new();
    for i in 1..5 {
        if !p.inv.slots[i].is_empty() {
            back.push(std::mem::replace(&mut p.inv.slots[i], Stack::EMPTY));
        }
    }
    p.inv.slots[0] = Stack::EMPTY;
    if !p.inv.cursor.is_empty() {
        back.push(std::mem::replace(&mut p.inv.cursor, Stack::EMPTY));
    }
    let mut drop = Vec::new();
    for s in back {
        let left = p.inv.add(s.clone());
        if left > 0 {
            drop.push(s.with_count(left));
        }
    }
    let inv = p.inventory_packet();
    p.send(inv);
    for s in drop {
        entity::drop_from_player(g, slot, s, false);
    }
}

/// `LivingEntity.DAMAGE_COOLDOWN_DURATION`.
const INVULN_TICKS: i32 = 20;
const KNOCKBACK_SOUND: &str = "minecraft:entity.player.attack.knockback";
const CRIT_SOUND: &str = "minecraft:entity.player.attack.crit";
const STRONG_SOUND: &str = "minecraft:entity.player.attack.strong";
const WEAK_SOUND: &str = "minecraft:entity.player.attack.weak";
const NODAMAGE_SOUND: &str = "minecraft:entity.player.attack.nodamage";
const SWEEP_SOUND: &str = "minecraft:entity.player.attack.sweep";
const SHIELD_BLOCK_SOUND: &str = "minecraft:item.shield.block";

/// `Player.getCurrentItemAttackStrengthDelay`: `20.0 / attack_speed`.
#[inline]
fn attack_delay_ticks(fx: &super::cmd::commands::effect::State, eid: i32) -> f32 {
    let spd = fx.attr_value(eid, super::cmd::commands::effect::ATTR_ATTACK_SPEED) as f32;
    if spd <= 0.001 {
        20.0
    } else {
        20.0 / spd
    }
}

/// Broadcasts `C_DAMAGE_EVENT` for any entity to its trackers (and attacker if out of tracker range).
pub fn broadcast_entity_damage(g: &mut Game, eid: i32, cause: &str, attacker: Option<i32>) {
    let ty = damage_type_id(cause);
    let (cause_id, direct_id) = attacker.map_or((0, 0), |e| (e + 1, e + 1));
    let hurt_f = out::frame(rine_protocol::frame::packet(rine_protocol::ids::play::C_DAMAGE_EVENT, |b| {
        use rine_protocol::Writer;
        b.w_varint(eid);
        b.w_varint(ty);
        b.w_varint(cause_id);
        b.w_varint(direct_id);
        b.w_bool(false);
    }));
    g.entities.extra.push((eid, hurt_f.clone()));
    if let Some(ae) = attacker {
        if let Some(&si) = g.by_eid.get(&ae) {
            if let Some(a) = g.players[si].as_mut() {
                if !a.tracked.contains(&eid) {
                    a.out.push(hurt_f);
                }
            }
        }
    }
    if !g.ent_meta.get(&eid).is_some_and(|m| m.silent) {
        let snd = g.entities.get(eid).and_then(|e| {
            let entity::Kind::Mob(m) = &e.kind else { return None };
            let ms = entity::ai::mobs::mob_sounds(e.ty);
            let name = if m.dead { ms.death } else { ms.hurt }?;
            let mut seed = g.tick ^ (eid as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let pitch = entity::ai::mobs::voice_pitch(m.is_baby, &mut seed);
            Some((name, ms.category, e.pos, ms.volume, pitch))
        });
        if let Some((name, cat, pos, vol, pitch)) = snd {
            super::track::sound_near(g, name, cat, pos, vol, pitch, None);
        }
    }
}

/// `Monster.doHurtTarget` -> `ServerPlayer.hurtServer`, scaled by vanilla difficulty.
pub fn damage_from_mob(g: &mut Game, slot: usize, base_dmg: f32, mob_eid: i32, mob_pos: [f64; 3]) -> bool {
    let diff = super::cmd::commands::world::difficulty(g);
    let dmg = match diff {
        0 => 0.0,
        1 => (base_dmg * 0.5 + 1.0).min(base_dmg),
        3 => base_dmg * 1.5,
        _ => base_dmg,
    };
    if dmg <= 0.0 {
        return false;
    }
    let ok = hurt(g, slot, dmg, "mob_attack", Some((mob_eid, mob_pos)));
    if ok {
        if let Some(p) = g.players.get_mut(slot).and_then(|o| o.as_mut()) {
            let peid = p.eid;
            let m = p.vel;
            p.send(out::entity_motion(peid, m[0], m[1], m[2]));
        }
    }
    ok
}

/// Applies projectile damage to a player with attacker knockback and velocity sync.
pub fn damage_from_projectile(g: &mut Game, slot: usize, dmg: f32, shooter_eid: i32, arrow_pos: [f64; 3]) -> bool {
    let ok = hurt(g, slot, dmg, "arrow", Some((shooter_eid, arrow_pos)));
    if ok {
        if let Some(p) = g.players.get_mut(slot).and_then(|o| o.as_mut()) {
            let peid = p.eid;
            let m = p.vel;
            p.send(out::entity_motion(peid, m[0], m[1], m[2]));
        }
    }
    ok
}

/// `Player.attack` for player or mob targets (serverbound `attack`).
pub fn attack(g: &mut Game, slot: usize, target: i32) {
    let Some(a) = g.player(slot) else { return };
    if a.dead || a.gamemode == 3 {
        return;
    }
    let (aeid, apos, ayaw, eye) = (a.eid, a.pos, a.yaw, a.eye());
    let (sprinting, on_ground, fall, ticks) = (a.sprinting, a.on_ground, a.fall_distance, a.attack_ticks);
    let vel_sq = a.vel[0] * a.vel[0] + a.vel[2] * a.vel[2];
    let held = a.inv.hotbar(a.held).item;
    let held_info = crate::combat_data::item(held);
    let sword = held_info.is_sword();
    let base_dmg = g.cs.effect.attr_value(aeid, super::cmd::commands::effect::ATTR_ATTACK_DAMAGE) as f32;
    let delay = attack_delay_ticks(&g.cs.effect, aeid);
    let move_spd = g.cs.effect.attr_value(aeid, super::cmd::commands::effect::ATTR_MOVEMENT_SPEED);
    let sweep_speed_sq = (move_spd * 2.5) * (move_spd * 2.5);

    let mut sweep_target: Option<(i32, ([f64; 3], [f64; 3]), f32, f32)> = None;

    // 1. Player target branch
    if let Some(&ts) = g.by_eid.get(&target) {
        if ts == slot || !g.rules.bool("pvp") {
            return;
        }
        let Some(t) = g.players[ts].as_ref() else { return };
        let tpos = t.pos;
        let d2: f64 = (0..3).map(|i| (tpos[i] - apos[i]).powi(2)).sum();
        if d2 > 36.0 || t.gamemode == 3 {
            return;
        }
        let teid = t.eid;
        let scale = ((ticks as f32 + 0.5) / delay).clamp(0.0, 1.0);
        let full = scale > 0.9;
        let sprint_hit = sprinting && full;
        let crit = full && !sprinting && fall > 0.0 && !on_ground && super::survival::crit_terrain_ok(g, apos, eye);
        let scaled_base = base_dmg * (0.2 + scale * scale * 0.8);
        let mut dmg = scaled_base;
        if crit {
            dmg *= 1.5;
        }
        let sweep = full && !crit && !sprint_hit && on_ground && sword && vel_sq < sweep_speed_sq;

        if let Some(a) = g.player(slot) {
            a.attack_ticks = 0;
        }
        if sprint_hit {
            attack_sound(g, KNOCKBACK_SOUND, apos);
        }
        if !hurt(g, ts, dmg, "player", Some((aeid, apos))) {
            attack_sound(g, NODAMAGE_SOUND, apos);
            return;
        }
        if sprint_hit {
            let yaw = ayaw.to_radians() as f64;
            let kb_res = g.cs.effect.attr_value(teid, super::cmd::commands::effect::ATTR_KNOCKBACK_RES);
            let power = 0.5 * (1.0 - kb_res).max(0.0);
            if power > 0.0 {
                if let Some(v) = g.players[ts].as_mut() {
                    knock(v, power, yaw.sin(), -yaw.cos());
                }
            }
            if let Some(a) = g.player(slot) {
                a.sprinting = false;
            }
            super::track::flags_changed(g, slot);
        }
        if let Some(v) = g.players[ts].as_mut() {
            let m = v.vel;
            v.send(out::entity_motion(teid, m[0], m[1], m[2]));
        }
        if sweep {
            let tbox = ([tpos[0] - 0.3, tpos[1], tpos[2] - 0.3], [tpos[0] + 0.3, tpos[1] + 1.8, tpos[2] + 0.3]);
            sweep_target = Some((teid, tbox, scaled_base, scale));
        }
        if crit {
            attack_sound(g, CRIT_SOUND, apos);
            let f = out::frame(out::animate(teid, 1));
            super::track::send_to_trackers(g, aeid, &f);
            if let Some(a) = g.player(slot) {
                a.out.push(f);
            }
        } else if !sweep {
            attack_sound(g, if full { STRONG_SOUND } else { WEAK_SOUND }, apos);
        }
        super::durability::on_attack(g, slot);
        super::survival::exhaust(g, slot, super::survival::EXHAUSTION_ATTACK);
    } else {
        // 2. Non-player mob target branch
        let Some(idx) = g.entities.slot_of(target) else { return };
        let (mid, mpos, m_exact, m_size, mty, on_g) = {
            let e = &g.entities.list[idx];
            if e.removed || !matches!(e.kind, entity::Kind::Mob(_)) {
                return;
            }
            (e.eid, e.mid(), e.pos, e.size(), e.ty, e.on_ground)
        };
        let d2: f64 = (0..3).map(|i| (mpos[i] - apos[i]).powi(2)).sum();
        if d2 > 36.0 {
            return;
        }
        let scale = ((ticks as f32 + 0.5) / delay).clamp(0.0, 1.0);
        let full = scale > 0.9;
        let sprint_hit = sprinting && full;
        let crit = full && !sprinting && fall > 0.0 && !on_ground && super::survival::crit_terrain_ok(g, apos, eye);
        let scaled_base = base_dmg * (0.2 + scale * scale * 0.8);
        let mut dmg = scaled_base;
        if crit {
            dmg *= 1.5;
        }
        let sweep = full && !crit && !sprint_hit && on_ground && sword && vel_sq < sweep_speed_sq;

        if let Some(a) = g.player(slot) {
            a.attack_ticks = 0;
        }
        if sprint_hit {
            attack_sound(g, KNOCKBACK_SOUND, apos);
        }

        let tick_now = g.tick;
        let invuln = g.ent_meta.get(&mid).is_some_and(|m| m.invulnerable);
        let (res, m_pos_exact, mut rng_seed) = {
            let e = &mut g.entities.list[idx];
            let p = e.pos;
            let mut v = e.vel;
            let entity::Kind::Mob(mob) = &mut e.kind else { return };
            let res = entity::ai::hurt_mob(mob, p, &mut v, on_g, invuln, dmg, "player_attack", Some(slot), Some(apos), tick_now);
            if res.applied && sprint_hit {
                let yaw = ayaw.to_radians() as f64;
                entity::ai::knock_mob_dir(mob, &mut v, on_g, 0.5, yaw.sin(), -yaw.cos());
            }
            e.vel = v;
            (res, p, mob.rng)
        };

        if !res.applied {
            attack_sound(g, NODAMAGE_SOUND, apos);
            return;
        }
        if sprint_hit {
            if let Some(a) = g.player(slot) {
                a.sprinting = false;
            }
            super::track::flags_changed(g, slot);
        }
        if res.took_full {
            broadcast_entity_damage(g, mid, "player", Some(aeid));
            g.entities.extra.push((mid, out::frame(out::entity_motion(mid, res.knock_vel[0], res.knock_vel[1], res.knock_vel[2]))));
        }
        if res.died {
            g.entities.extra.push((mid, out::frame(out::entity_event(mid, 3))));
            if g.rules.bool("mob_drops") {
                for st in entity::ai::mob_drops(mty, &mut rng_seed) {
                    entity::spawn_item(
                        g,
                        [m_pos_exact[0], m_pos_exact[1] + 0.5, m_pos_exact[2]],
                        [(entity::rand_f64(rng_seed) - 0.5) * 0.2, 0.2, (entity::rand_f64(rng_seed ^ 1) - 0.5) * 0.2],
                        st,
                        10,
                    );
                }
                let xp = crate::combat_data::mob_xp_drop(mty, rng_seed);
                if xp > 0 {
                    g.entities.spawn_xp_orbs(&mut g.next_eid, m_pos_exact, xp, rng_seed);
                }
            }
            g.check_kill_advancements(slot, mty);
        }
        if sweep {
            let hw = m_size.0 * 0.5;
            let tbox = ([m_exact[0] - hw, m_exact[1], m_exact[2] - hw], [m_exact[0] + hw, m_exact[1] + m_size.1, m_exact[2] + hw]);
            sweep_target = Some((mid, tbox, scaled_base, scale));
        }
        if crit {
            attack_sound(g, CRIT_SOUND, apos);
            let f = out::frame(out::animate(mid, 1));
            super::track::send_to_trackers(g, aeid, &f);
            if let Some(a) = g.player(slot) {
                a.out.push(f);
            }
        } else if !sweep {
            attack_sound(g, if full { STRONG_SOUND } else { WEAK_SOUND }, apos);
        }
        super::durability::on_attack(g, slot);
        super::survival::exhaust(g, slot, super::survival::EXHAUSTION_ATTACK);
    }

    // `Player.doSweepAttack`: AoE damage + SWEEP_ATTACK particle
    if let Some((target_eid, target_box, scaled_base, scale)) = sweep_target {
        attack_sound(g, SWEEP_SOUND, apos);
        let sweep_ratio = g.cs.effect.attr_value(aeid, super::cmd::commands::effect::ATTR_SWEEPING_DAMAGE_RATIO) as f32;
        let sweep_dmg = (1.0 + sweep_ratio * scaled_base) * scale;
        let bmin = [target_box.0[0] - 1.0, target_box.0[1] - 0.25, target_box.0[2] - 1.0];
        let bmax = [target_box.1[0] + 1.0, target_box.1[1] + 0.25, target_box.1[2] + 1.0];
        let yaw_rad = ayaw.to_radians() as f64;
        let (kx, kz) = (yaw_rad.sin(), -yaw_rad.cos());

        if g.rules.bool("pvp") {
            let mut hit_players: Vec<usize> = Vec::new();
            for (ps, op) in g.players.iter().enumerate() {
                let Some(p) = op.as_ref() else { continue };
                if ps == slot || p.eid == target_eid || p.dead || p.gamemode == 1 || p.gamemode == 3 {
                    continue;
                }
                let d2 = (p.pos[0] - apos[0]).powi(2) + (p.pos[1] - apos[1]).powi(2) + (p.pos[2] - apos[2]).powi(2);
                if d2 < 9.0
                    && p.pos[0] + 0.3 >= bmin[0]
                    && p.pos[0] - 0.3 <= bmax[0]
                    && p.pos[1] + 1.8 >= bmin[1]
                    && p.pos[1] <= bmax[1]
                    && p.pos[2] + 0.3 >= bmin[2]
                    && p.pos[2] - 0.3 <= bmax[2]
                {
                    hit_players.push(ps);
                }
            }
            for ps in hit_players {
                if hurt(g, ps, sweep_dmg, "player", Some((aeid, apos))) {
                    if let Some(v) = g.players[ps].as_mut() {
                        knock(v, 0.4, kx, kz);
                        let (veid, m) = (v.eid, v.vel);
                        v.send(out::entity_motion(veid, m[0], m[1], m[2]));
                    }
                }
            }
        }

        let tick_now = g.tick;
        let mob_drops_on = g.rules.bool("mob_drops");
        let mut hit_mobs: Vec<usize> = Vec::new();
        for (idx, e) in g.entities.list.iter().enumerate() {
            if e.removed || e.eid == target_eid || !matches!(e.kind, entity::Kind::Mob(_)) {
                continue;
            }
            let d2 = (e.pos[0] - apos[0]).powi(2) + (e.pos[1] - apos[1]).powi(2) + (e.pos[2] - apos[2]).powi(2);
            if d2 >= 9.0 {
                continue;
            }
            let (w, h) = e.size();
            let hw = w * 0.5;
            if e.pos[0] + hw >= bmin[0]
                && e.pos[0] - hw <= bmax[0]
                && e.pos[1] + h >= bmin[1]
                && e.pos[1] <= bmax[1]
                && e.pos[2] + hw >= bmin[2]
                && e.pos[2] - hw <= bmax[2]
            {
                hit_mobs.push(idx);
            }
        }
        for idx in hit_mobs {
            let (mid, mty, on_g) = {
                let e = &g.entities.list[idx];
                if e.removed {
                    continue;
                }
                (e.eid, e.ty, e.on_ground)
            };
            let invuln = g.ent_meta.get(&mid).is_some_and(|m| m.invulnerable);
            let (res, m_pos_exact, mut rng_seed) = {
                let e = &mut g.entities.list[idx];
                let p = e.pos;
                let mut v = e.vel;
                let entity::Kind::Mob(mob) = &mut e.kind else { continue };
                let res = entity::ai::hurt_mob(mob, p, &mut v, on_g, invuln, sweep_dmg, "player_attack", Some(slot), Some(apos), tick_now);
                if res.applied {
                    entity::ai::knock_mob_dir(mob, &mut v, on_g, 0.4, kx, kz);
                }
                e.vel = v;
                (res, p, mob.rng)
            };
            if !res.applied {
                continue;
            }
            if res.took_full {
                broadcast_entity_damage(g, mid, "player", Some(aeid));
                let v = g.entities.list[idx].vel;
                g.entities.extra.push((mid, out::frame(out::entity_motion(mid, v[0], v[1], v[2]))));
            }
            if res.died {
                g.entities.extra.push((mid, out::frame(out::entity_event(mid, 3))));
                if mob_drops_on {
                    for st in entity::ai::mob_drops(mty, &mut rng_seed) {
                        entity::spawn_item(
                            g,
                            [m_pos_exact[0], m_pos_exact[1] + 0.5, m_pos_exact[2]],
                            [(entity::rand_f64(rng_seed) - 0.5) * 0.2, 0.2, (entity::rand_f64(rng_seed ^ 1) - 0.5) * 0.2],
                            st,
                            10,
                        );
                    }
                    let xp = crate::combat_data::mob_xp_drop(mty, rng_seed);
                    if xp > 0 {
                        g.entities.spawn_xp_orbs(&mut g.next_eid, m_pos_exact, xp, rng_seed);
                    }
                }
                g.check_kill_advancements(slot, mty);
            }
        }

        static SWEEP_PARTICLE: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
        if let Some(pid) = *SWEEP_PARTICLE.get_or_init(|| rine_data::get().registries.id("minecraft:particle_type", "minecraft:sweep_attack")) {
            let dx = -yaw_rad.sin();
            let dz = yaw_rad.cos();
            let f = out::frame(out::level_particles(
                pid,
                false,
                [apos[0] + dx, apos[1] + 0.9, apos[2] + dz],
                [dx as f32, 0.0, dz as f32],
                0.0,
                0,
            ));
            super::track::send_near(g, apos, 32.0, None, &f);
        }
    }
}

/// `Level.playSound(null, ...)` at the attacker: heard by the attacker too (distance 0).
fn attack_sound(g: &mut Game, name: &str, at: [f64; 3]) {
    super::track::sound_near(g, name, super::survival::SOUND_NEUTRAL, at, 1.0, 1.0, None);
}

/// `LivingEntity.knockback`: halves the horizontal velocity and pushes it by
/// `power` along the direction (xd, zd); a grounded entity's rise is capped at 0.4.
pub fn knock(p: &mut Player, power: f64, xd: f64, zd: f64) {
    let len = (xd * xd + zd * zd).sqrt();
    let (ux, uz) = if len < 1e-5 { (1.0, 0.0) } else { (xd / len, zd / len) };
    let on_ground = p.on_ground;
    let v = &mut p.vel;
    v[0] = v[0] / 2.0 - ux * power;
    if on_ground {
        v[1] = (v[1] / 2.0 + power).min(0.4);
    }
    v[2] = v[2] / 2.0 - uz * power;
}

/// Index of a damage type in the synced `damage_type` registry (the order
/// sent during configuration). Short causes map to vanilla type names.
fn damage_type_id(cause: &str) -> i32 {
    let name = match cause {
        "player" => "player_attack",
        "void" => "out_of_world",
        c => c,
    };
    let reg = rine_data::get().registries.synced("minecraft:damage_type");
    reg.id(&format!("minecraft:{name}")).or_else(|| reg.id("minecraft:generic")).unwrap_or(0) as i32
}

fn attacker_display_name(
    players: &[Option<Player>],
    by_eid: &ahash::AHashMap<i32, usize>,
    entities: &entity::Entities,
    att_eid: i32,
) -> Option<String> {
    if let Some(&si) = by_eid.get(&att_eid) {
        return players.get(si).and_then(|o| o.as_ref()).map(|p| p.name.clone());
    }
    entities.slot_of(att_eid).and_then(|idx| {
        let e = entities.list.get(idx)?;
        let n = e.info().name.strip_prefix("minecraft:").unwrap_or(&e.info().name);
        Some(n.replace('_', " "))
    })
}

/// `LivingEntity.hurtServer` for a player: gamerule gates, fire immunity,
/// shield blocking, invulnerability window, armor & resistance reduction,
/// absorption hearts, knockback resistance, totem protection, and death.
pub fn damage(g: &mut Game, slot: usize, amount: f32, cause: &str) -> bool {
    hurt(g, slot, amount, cause, None)
}

fn hurt(g: &mut Game, slot: usize, amount: f32, cause: &str, attacker: Option<(i32, [f64; 3])>) -> bool {
    let Some(p) = g.players.get(slot).and_then(|o| o.as_ref()) else { return false };
    if p.dead || p.health <= 0.0 || p.gamemode == 1 || p.gamemode == 3 {
        return false;
    }
    let (eid, ppos, pyaw) = (p.eid, p.pos, p.yaw);

    // Gamerule damage gates (`ServerPlayer.hurtServer` / `LivingEntity.isInvulnerableTo`)
    if crate::combat_data::is_fire(cause) {
        if !g.rules.bool("fire_damage") || g.cs.effect.summary(eid).fire_resistance() {
            return false;
        }
    } else if crate::combat_data::is_fall(cause) && !g.rules.bool("fall_damage") {
        return false;
    } else if cause == "drown" && !g.rules.bool("drowning_damage") {
        return false;
    }

    let amount = amount.max(0.0);
    if amount <= 0.0 {
        return false;
    }

    // Shield blocking before invulnerability/armor (`LivingEntity.applyItemBlocking`)
    if !crate::combat_data::bypasses_shield(cause) {
        if let (Some(shield_slot), Some((att_eid, from))) = (super::survival::is_blocking(slot, eid, g.tick), attacker) {
            let yaw_rad = pyaw.to_radians() as f64;
            let (vx, vz) = (-yaw_rad.sin(), yaw_rad.cos());
            let (dx, dz) = (from[0] - ppos[0], from[2] - ppos[2]);
            let len = (dx * dx + dz * dz).sqrt();
            if len <= 1e-6 || (vx * dx + vz * dz) / len >= 0.0 {
                super::track::sound_near(g, SHIELD_BLOCK_SOUND, super::survival::SOUND_NEUTRAL, ppos, 1.0, 0.9, None);
                if amount >= 3.0 {
                    let wear = (1.0 + amount).floor() as i32;
                    super::durability::wear(g, slot, shield_slot, wear);
                }
                if !crate::combat_data::is_projectile(cause) {
                    if let Some(&att_slot) = g.by_eid.get(&att_eid) {
                        let disables = g.players[att_slot]
                            .as_ref()
                            .is_some_and(|ap| crate::combat_data::item(ap.inv.hotbar(ap.held).item).disables_shield());
                        if disables {
                            if super::survival::disable_shield_state(slot, eid, g.tick, 100) {
                                super::survival::release_use_item(g, slot);
                            }
                            if let Some(dp) = g.player(slot) {
                                dp.send(out::cooldown("minecraft:shield", 100));
                            }
                            super::track::sound_near(g, super::survival::SHIELD_DISABLE_SOUND, 7, ppos, 0.8, 0.9, None);
                        }
                        if let Some(ap) = g.players[att_slot].as_mut() {
                            knock(ap, 0.5, ppos[0] - from[0], ppos[2] - from[2]);
                            let (ae, m) = (ap.eid, ap.vel);
                            ap.send(out::entity_motion(ae, m[0], m[1], m[2]));
                        }
                    } else if let Some(midx) = g.entities.slot_of(att_eid) {
                        let e = &mut g.entities.list[midx];
                        if !e.removed {
                            let on_g = e.on_ground;
                            let mut v = e.vel;
                            if let entity::Kind::Mob(mob) = &mut e.kind {
                                entity::ai::knock_mob_dir(mob, &mut v, on_g, 0.5, ppos[0] - from[0], ppos[2] - from[2]);
                                e.vel = v;
                                g.entities.extra.push((att_eid, out::frame(out::entity_motion(att_eid, v[0], v[1], v[2]))));
                            }
                        }
                    }
                }
                return false;
            }
        }
    }

    let Some(p) = g.player(slot) else { return false };
    let mut dmg = amount;
    // inside the window only a bigger hit lands, and only its excess; void/generic_kill bypass it
    let bypass_invuln = crate::combat_data::bypasses_invulnerability(cause);
    if p.hurt_cooldown > INVULN_TICKS / 2 && !bypass_invuln {
        if amount <= p.last_hurt {
            return false;
        }
        dmg = amount - p.last_hurt;
        p.last_hurt = amount;
    } else {
        p.last_hurt = amount;
        p.hurt_cooldown = INVULN_TICKS;
    }
    if dmg <= 0.0 {
        return false;
    }

    // LivingEntity.hurtServer: a sleeper wakes up when hurt
    if p.sleep.is_some() {
        super::sleep::stop_sleep(g, slot, true, true);
    }

    // Armor wear & armor reduction (`LivingEntity.getDamageAfterArmorAbsorb`)
    if !crate::combat_data::bypasses_armor(cause) {
        super::durability::hurt_armor(g, slot, dmg);
        let armor = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_ARMOR) as f32;
        let tough = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_ARMOR_TOUGHNESS) as f32;
        dmg = crate::combat_data::damage_after_armor(dmg, armor, tough);
    }

    // Resistance effect reduction (`LivingEntity.getDamageAfterMagicAbsorb`)
    if !crate::combat_data::bypasses_effects(cause) && !crate::combat_data::bypasses_resistance(cause) {
        let res_amp = g.cs.effect.summary(eid).resistance_amp();
        dmg = crate::combat_data::damage_after_resistance(dmg, res_amp);
    }

    // Absorption hearts absorb damage before health (`LivingEntity.actuallyHurt`)
    let mut abs_changed = false;
    if let Some(p) = g.player(slot) {
        if p.absorption > 0.0 && dmg > 0.0 {
            let absorbed = dmg.min(p.absorption);
            p.absorption = (p.absorption - absorbed).max(0.0);
            dmg -= absorbed;
            abs_changed = true;
        }
    }
    if abs_changed {
        super::track::flags_changed(g, slot);
    }

    let kb_res = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_KNOCKBACK_RES);
    let Some(p) = g.player(slot) else { return true };
    let new_health = (p.health - dmg).max(0.0);
    if let Some((_, from)) = attacker {
        let power = 0.4 * (1.0 - kb_res).max(0.0);
        if power > 0.0 {
            let (xd, zd) = (from[0] - p.pos[0], from[2] - p.pos[2]);
            knock(p, power, xd, zd);
        }
    }
    p.health = new_health;

    // Totem of Undying (`LivingEntity.checkTotemDeathProtection`)
    if new_health <= 0.0 && !bypass_invuln {
        let totem_slot = g.players.get(slot).and_then(|o| o.as_ref()).and_then(|p| {
            let main_slot = 36 + p.held as usize;
            if crate::combat_data::item(p.inv.slots[main_slot].item).is_totem() {
                Some(main_slot)
            } else if crate::combat_data::item(p.inv.slots[45].item).is_totem() {
                Some(45)
            } else {
                None
            }
        });
        if let Some(tslot) = totem_slot {
            if let Some(p) = g.player(slot) {
                let sl = &mut p.inv.slots[tslot];
                sl.count -= 1;
                if sl.count <= 0 {
                    *sl = Stack::EMPTY;
                }
                let sid = p.inv.state_id;
                let it = p.inv.slots[tslot].clone();
                p.send(out::container_slot(0, sid, tslot as i16, &it));
                p.health = 1.0;
                p.fire_ticks = 0;
                let (h, f, s) = (p.health, p.food, p.saturation);
                p.send(out::set_health(h, f, s));
                let ev = out::frame(out::entity_event(eid, 35));
                p.out.push(ev.clone());
                super::track::send_to_trackers(g, eid, &ev);
            }
            super::track::equipment_changed(g, slot);
            super::cmd::commands::effect::remove_all(g, eid);
            super::cmd::commands::effect::add_effect(
                g,
                eid,
                super::cmd::commands::effect::Effect::new("minecraft:regeneration", 900, 1, false, true, true),
            );
            super::cmd::commands::effect::add_effect(
                g,
                eid,
                super::cmd::commands::effect::Effect::new("minecraft:absorption", 100, 1, false, true, true),
            );
            super::cmd::commands::effect::add_effect(
                g,
                eid,
                super::cmd::commands::effect::Effect::new("minecraft:fire_resistance", 800, 0, false, true, true),
            );
            super::track::flags_changed(g, slot);
            g.check_totem_advancements(slot);
            return true;
        }
    }

    super::survival::exhaust(g, slot, super::survival::EXHAUSTION_DAMAGE);
    let Some(p) = g.player(slot) else { return true };
    let (h, f, s, eid) = (p.health, p.food, p.saturation, p.eid);
    p.send(out::set_health(h, f, s));
    let ty = damage_type_id(cause);
    let (cause_id, direct_id) = attacker.map_or((0, 0), |(e, _)| (e + 1, e + 1));
    let hurt_f = out::frame(rine_protocol::frame::packet(rine_protocol::ids::play::C_DAMAGE_EVENT, |b| {
        use rine_protocol::Writer;
        b.w_varint(eid);
        b.w_varint(ty);
        b.w_varint(cause_id);
        b.w_varint(direct_id);
        b.w_bool(false);
    }));
    p.out.push(hurt_f.clone());
    super::track::send_to_trackers(g, eid, &hurt_f);
    if let Some((ae, _)) = attacker {
        if let Some(&si) = g.by_eid.get(&ae) {
            if let Some(a) = g.players[si].as_mut() {
                if !a.tracked.contains(&eid) {
                    a.out.push(hurt_f.clone());
                }
            }
        }
    }
    if h <= 0.0 {
        let Some((name, pos)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.name.clone(), p.pos)) else {
            return true;
        };
        let att_name = attacker.and_then(|(ae, _)| attacker_display_name(&g.players, &g.by_eid, &g.entities, ae));
        let death_msg = crate::combat_data::death_message(&name, cause, att_name.as_deref());

        if let Some(p) = g.player(slot) {
            p.dead = true;
            p.fire_ticks = 0;
            p.absorption = 0.0;
            p.send(out::combat_kill(eid, &death_msg));
        }
        super::cmd::commands::effect::remove_all(g, eid);
        let f = out::frame(out::entity_event(eid, 3));
        super::track::send_to_trackers(g, eid, &f);

        if g.rules.bool("show_death_messages") {
            g.broadcast_msg(&death_msg);
        }
        if g.rules.bool("ender_pearls_vanish_on_death") {
            g.entities.discard_ender_pearls_of(eid);
        }

        if !g.rules.bool("keep_inventory") {
            let (xp_pkt, drop_xp) = super::cmd::commands::experience::reset_on_death(eid);
            let items: Vec<Stack> = if let Some(p) = g.player(slot) {
                p.send(xp_pkt);
                let it: Vec<Stack> = p.inv.slots.iter().filter(|s| !s.is_empty()).cloned().collect();
                p.inv = Default::default();
                let inv = p.inventory_packet();
                p.send(inv);
                it
            } else {
                Vec::new()
            };
            super::track::equipment_changed(g, slot);
            for (i, s) in items.into_iter().enumerate() {
                let a = i as f64 * 0.7;
                entity::spawn_item(g, [pos[0], pos[1] + 1.0, pos[2]], [a.sin() * 0.2, 0.3, a.cos() * 0.2], s, 40);
            }
            if drop_xp > 0 {
                g.entities.spawn_xp_orbs(&mut g.next_eid, pos, drop_xp, g.tick ^ (eid as u64));
            }
        }

        if g.rules.bool("immediate_respawn") {
            respawn(g, slot);
        }
    }
    true
}

pub fn respawn(g: &mut Game, slot: usize) {
    // a bed or `/spawnpoint` point of the player, else the world spawn
    let (spawn, spawn_yaw, spawn_pitch) = if g.player(slot).is_some_and(|p| p.dead) { super::sleep::spawn_for(g, slot) } else { (g.spawn, 0.0, 0.0) };
    let dim = g.dim_type_id;
    let seed = g.shared.config.seed;
    let Some(eid) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.eid) else { return };
    let max_hp = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_MAX_HEALTH) as f32;
    let Some(p) = g.player(slot) else { return };
    if !p.dead {
        return;
    }
    p.dead = false;
    p.health = max_hp;
    p.absorption = 0.0;
    p.fire_ticks = 0;
    p.food = 20;
    p.saturation = 5.0;
    let gm = p.gamemode;
    p.send(rine_protocol::frame::packet(rine_protocol::ids::play::C_RESPAWN, |b| {
        use rine_protocol::Writer;
        b.w_varint(dim as i32);
        b.w_str("minecraft:overworld");
        b.w_i64(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15u64 as i64));
        b.w_varint(gm as i32);
        b.w_varint(0);
        b.w_bool(false);
        b.w_bool(false);
        b.w_bool(false);
        b.w_varint(0);
        b.w_varint(63);
        b.w_i8(0);
    }));
    // client forgets everything on respawn: resend chunks and entities
    let old: Vec<_> = p.loaded.drain().collect();
    p.tracked.clear();
    p.unacked = 0;
    p.max_unacked = 1;
    p.teleport(spawn[0], spawn[1], spawn[2], spawn_yaw, spawn_pitch);
    p.send(out::game_event(13, 0.0));
    let c = p.chunk();
    p.center = c;
    p.send(out::chunk_center(c.x, c.z));
    p.send(out::set_health(max_hp, 20, 5.0));
    let ab = p.abilities_packet();
    p.send(ab);
    let inv = p.inventory_packet();
    p.send(inv);
    for q in old {
        if let Some(s) = g.world.chunks.get_mut(&q) {
            s.viewers.retain(|v| *v != slot);
        }
    }
    super::track::equipment_changed(g, slot);
    super::track::flags_changed(g, slot);
}

#[cfg(test)]
mod combat_tests {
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
        let config = Config { world_dir: dir.to_string_lossy().into_owned(), plugins_dir: dir.join("plugins").to_string_lossy().into_owned(), ..Config::default() };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = Arc::new(Shared { config, online: AtomicUsize::new(0), new_players: new_tx, wake: wake_tx, config_frames: Vec::new() });
        let mut g = Game::new(shared.clone(), new_rx, wake_rx, Arc::new(AtomicBool::new(true)));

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
        let (lvl, _prog, total) = super::super::cmd::commands::experience::snapshot(eid0);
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
        let sc = rine_world::ChunkPos::of_block(base.x, base.z);
        g.world.request(sc);
        while !g.world.chunks.contains_key(&sc) {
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
        let sp = base.offset(0, 0, 2);
        g.world.set_block(sp, b.default_state("snow_block"));
        g.world.set_block(sp.offset(0, 1, 0), b.default_state("snow_block"));
        g.world.set_block(sp.offset(0, 2, 0), b.default_state("carved_pumpkin"));
        g.try_spawn_golem_at(sp.offset(0, 2, 0), b.default_state("carved_pumpkin"));
        let snow_ty = rine_data::get().entities.id("snow_golem").unwrap() as u16;
        assert!(b.is_air(g.world.get_block(sp.x, sp.y, sp.z)));
        assert!(g.entities.list.iter().any(|e| e.ty == snow_ty));

        let cp = base.offset(0, 0, -2);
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
        let (mut g, s0, _s1, _rxs, _txs, dir) = make_game("fw_xbow_wc");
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

        let _ = std::fs::remove_dir_all(&dir);
    }
}
