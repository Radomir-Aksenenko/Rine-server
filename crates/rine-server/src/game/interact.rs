//! Digging, placing, item use, damage and respawn.

use super::blocks::dig::{
    aabb_dist_sq, entity_interaction_range, has_blindness, intersects_player,
    is_passenger, player_eye, player_scale, within_block_reach, within_world_border_in,
};
pub use super::blocks::dig::{dig_tick, other_half, player_action};
use super::entity;
use super::player::Player;
use super::Game;
use crate::out;
use crate::stack::Stack;
use rine_protocol::BlockPos;

#[path = "interact_util.rs"]
mod interact_util;
use interact_util::{
    attack_delay_ticks, encode_damage_event, has_silk_touch, has_vanishing_curse, player_hurt_sound, squid_ink_fx, DamageCtx,
};

/// Vanilla `Player.blockActionRestricted`: checks `minecraft:can_break` in Adventure mode.
pub fn can_adventure_break(g: &Game, slot: usize, dim: rine_world::DimensionId, pos: BlockPos) -> bool {
    super::survival::combat_fx::can_adventure_break(g, slot, dim, pos)
}

pub fn break_block(g: &mut Game, slot: usize, pos: BlockPos, drops: bool) {
    let dim = g.player(slot).map_or(rine_world::DimensionId::Overworld, |p| p.dim);
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    if !within_world_border_in(g, dim, pos) {
        if let Some(p) = g.player(slot) { p.send(out::block_update(pos, st)); }
        return;
    }
    let b = &rine_data::get().blocks;
    if b.is_air(st) || b.state(st).hardness < 0.0 { return; }
    let eid = g.player(slot).map(|p| p.eid).unwrap_or(0);
    let name = g.player(slot).map(|p| p.name.clone()).unwrap_or_default();
    let ev = rine_plugin::Event::BlockBreak { name, x: pos.x, y: pos.y, z: pos.z, block: super::plugins::block_name(st) };
    if super::plugins::check(g, rine_plugin::SyncKind::BlockBreak, ev) {
        if let Some(p) = g.player(slot) { p.send(out::block_update(pos, st)); }
        return;
    }
    // Shulker boxes keep their contents on the dropped item (`ShulkerBoxBlock.playerWillDestroy`).
    let is_shulker = b.block_of(st).name.ends_with("shulker_box");
    let shulker_drop = if is_shulker {
        let item = b.state(st).item;
        let mut s = Stack::new(item, 1);
        if dim == rine_world::DimensionId::Overworld {
            g.add_block_data_to_item(pos, st, &mut s);
        }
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
    let other_removed = other.and_then(|o| {
        let ost = g.dim_world(dim).get_block(o.x, o.y, o.z);
        (b.block_of(ost).id == b.block_of(st).id).then_some((o, ost))
    });
    let tool_for_break = g.player(slot).map(|p| p.inv.hotbar(p.held)).unwrap_or(Stack::EMPTY);
    let main_hand = tool_for_break.item;
    let mined_block_id = b.block_of(st).id;
    let cp = rine_world::ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let mut pre_item_drops: Option<(Vec<Stack>, BlockPos, bool)> = if shulker_drop.is_none() && drops && g.rules.bool("block_drops") {
        let silk_touch = has_silk_touch(&tool_for_break);
        let mut item_drops = super::loot::block_drops_with_stack(st, &tool_for_break);
        let ch_ref = g.dim_world(dim).chunks.get(&cp).map(|cs| cs.chunk.as_ref());
        super::blockent::apply_be_break_drops(ch_ref, pos, st, &tool_for_break, silk_touch, &mut item_drops);
        let mut drop_pos = pos;
        if item_drops.is_empty() {
            if let Some((o, ost)) = other_removed {
                item_drops = super::loot::block_drops_with_stack(ost, &tool_for_break);
                drop_pos = o;
            }
        }
        Some((item_drops, drop_pos, silk_touch))
    } else {
        None
    };
    super::redstone::disarm_tripwire_if_shears(g, dim, pos, st, main_hand);
    g.dim_world_mut(dim).set_block(pos, crate::item_drops::replacement_after_break(st));
    let ctx = super::blocks::sculk::EventContext::from_player(g, slot, Some(st));
    super::blocks::sculk::emit_block_event(g, dim, super::blocks::sculk::GameEvent::BlockDestroy, pos, ctx);
    super::survival::exhaust(g, slot, super::survival::EXHAUSTION_MINE);
    if drops && slot < g.players.len() {
        g.award_stat(slot, crate::stats::StatKey::mined(mined_block_id), 1);
    }
    super::containers::block_removed_in(g, dim, pos, st);
    if let Some((o, ost)) = other_removed {
        g.dim_world_mut(dim).set_block(o, crate::item_drops::replacement_after_break(ost));
    }
    // break particles + sound for everyone nearby (level event 2001)
    let f = out::frame(out::level_event(2001, pos, st as i32));
    // vanilla: levelEvent(player, 2001, ...) skips the breaker, whose client
    // already played the particles and sound when it predicted the break
    let skip = if eid != 0 { Some(slot) } else { None };
    g.send_chunk_viewers_except_dim(dim, cp, &f, skip);
    // `IceBlock.playerDestroy` -> `afterDestroy`: runs for Survival/Adventure breaks even when `block_drops == false`.
    if drops && b.block_of(st).name == "minecraft:ice" && !dim.water_evaporates() {
        if !has_silk_touch(&tool_for_break) {
            let below_st = g.dim_world(dim).get_block(pos.x, pos.y - 1, pos.z);
            if super::blocks::snow::ice_melts_above(below_st) {
                let water = b.default_state("minecraft:water");
                g.dim_world_mut(dim).set_block(pos, water);
                super::redstone::placed_dim(g, dim, pos);
            }
        }
    }
    if let Some(s) = shulker_drop {
        let vel = crate::item_drops::default_item_vel();
        entity::spawn_item_in(g, dim, [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5], vel, s, 10);
    } else if let Some((item_drops, drop_pos, silk_touch)) = pre_item_drops.take() {
        let blk_name = b.block_of(st).name.as_str();
        // `BeehiveBlock.playerDestroy`: release & anger bees when broken without Silk Touch.
        if blk_name == "minecraft:beehive" || blk_name == "minecraft:bee_nest" {
            let released = super::redstone::be_runtime::on_beehive_broken(g, dim, pos, silk_touch, Some(slot));
            if let Some(p) = g.player(slot) {
                let advs = p.advancements.on_bee_nest_destroyed(st, &tool_for_break, released as i32);
                g.flush_adv(slot, advs);
            }
        }
        // `InfestedBlock.spawnAfterBreak`: spawn a silverfish when broken without Silk Touch.
        if blk_name.starts_with("minecraft:infested_") && !silk_touch {
            if let Some(sf_ty) = rine_data::get().entities.id("silverfish").map(|v| v as u16) {
                entity::spawn_mob_in(g, dim, sf_ty, [pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5]);
            }
        }
        let seed = (pos.x as u64) ^ ((pos.z as u64) << 20) ^ ((pos.y as u64) << 40) ^ g.tick;
        let had_drops = !item_drops.is_empty();
        for d in item_drops {
            let (at, vel) = crate::item_drops::pop_resource_pos_vel(drop_pos);
            entity::spawn_item_in(g, dim, at, vel, d, 10);
        }
        let xp = crate::combat_data::block_xp_drop(st, seed);
        if xp > 0 && (had_drops || b.block_of(st).name == "minecraft:spawner") {
            g.entities.spawn_xp_orbs_in(&mut g.next_eid, dim, [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5], xp, seed);
        }
    }
    // wear is applied after the drops, which use the tool as it was
    let name = b.block_of(st).name.clone();
    super::durability::on_mine(g, slot, &name, b.state(st).hardness);
}

/// Vanilla `DebugStickItem.handleInteraction`: creative + OP (`op_level >= 2`) block-state inspector/editor.
pub fn use_debug_stick(
    g: &mut Game,
    slot: usize,
    dim: rine_world::DimensionId,
    pos: BlockPos,
    inv_slot: usize,
    cycle: bool,
) -> bool {
    super::survival::combat_fx::use_debug_stick(g, slot, dim, pos, inv_slot, cycle)
}

pub fn use_item_on(g: &mut Game, slot: usize, hand: i32, pos: BlockPos, face: u8, cursor: (f32, f32, f32), seq: i32) {
    let Some((gm, in_reach, in_border, inv_slot, stack, other_empty, dim, yaw, pitch, sneaking)) =
        g.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
            let inv_slot = if hand == 1 { 45 } else { 36 + p.held as usize };
            let stack = p.inv.slots[inv_slot].clone();
            let other_empty = p.inv.slots[if hand == 1 { 36 + p.held as usize } else { 45 }].is_empty();
            (
                p.gamemode,
                within_block_reach(g, p, pos),
                within_world_border_in(g, p.dim, pos),
                inv_slot,
                stack,
                other_empty,
                p.dim,
                p.yaw,
                p.pitch,
                p.sneaking,
            )
        })
    else {
        return;
    };
    if gm == 3 || !in_reach || !in_border { if let Some(p) = g.player(slot) { p.ack(seq); } return; }
    if let Some(pl) = g.plugins.as_ref() {
        let pn = g.players.get(slot).and_then(|o| o.as_ref()).map_or("", |p| p.name.as_str());
        let it = if stack.is_empty() { "minecraft:air" } else { rine_data::get().items.get(stack.item).map_or("minecraft:air", |i| i.name.as_str()) };
        if super::plugins::emit_player_interact(Some(pl), pn, "RIGHT_CLICK_BLOCK", pos.x, pos.y, pos.z, it, if hand == 1 { "OFF_HAND" } else { "HAND" }) { if let Some(p) = g.player(slot) { p.ack(seq); } return; }
    }
    let clicked = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let b = &rine_data::get().blocks;

    // Vanilla `DebugStickItem.useOn`: cycles selected property value without opening block GUIs.
    if !stack.is_empty() && crate::item_use::is_debug_stick(stack.item) {
        use_debug_stick(g, slot, dim, pos, inv_slot, true);
        if let Some(p) = g.player(slot) {
            p.ack(seq);
        }
        return;
    }

    // interacting with blocks (doors, trapdoors, fence gates, TNT + flint)
    if !sneaking || (stack.is_empty() && other_empty) {
        if super::containers::interact_bookshelf(g, slot, inv_slot, hand != 1, pos, clicked, face, cursor, &stack) {
            if let Some(p) = g.player(slot) {
                p.ack(seq);
            }
            return;
        }
        if super::containers::interact_lectern(g, slot, inv_slot, hand != 1, pos, clicked, &stack) {
            if let Some(p) = g.player(slot) {
                p.ack(seq);
            }
            return;
        }
        if super::containers::interact_jukebox(g, slot, inv_slot, hand != 1, pos, clicked, &stack) {
            if let Some(p) = g.player(slot) {
                p.ack(seq);
            }
            return;
        }
        if super::containers::interact_campfire(g, slot, inv_slot, hand != 1, pos, clicked, &stack) {
            if let Some(p) = g.player(slot) {
                p.ack(seq);
            }
            return;
        }
        if super::blocks::beh(clicked) == super::blocks::Beh::Cauldron
            && super::blocks::cauldron::interact_cauldron(g, slot, inv_slot, pos, clicked, &stack)
        {
            if let Some(p) = g.player(slot) {
                p.ack(seq);
            }
            return;
        }
    }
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
        if super::structures::use_block(g, slot, inv_slot, pos, clicked, &stack) {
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
        compost_override: crate::item_use::compost_override_for_stack(&stack),
        transformer_override: crate::item_use::block_transformer_override_for_stack(&stack),
    };
    {
        use super::blocks::Res;
        use super::redstone::UseStep;
        let mut res = Res::Pass;
        let mut used_default = false;
        if !sneaking || stack.is_empty() {
            res = super::redstone::blocks_use(g, slot, pos, &uctx, UseStep::Block);
            if matches!(res, Res::Done(_)) {
                used_default = true;
            }
        }
        // `ItemStack.useOn`: in adventure (`gm == 2`), requires matching `minecraft:can_place_on`
        let can_use_item = gm != 2 || super::survival::combat_fx::can_adventure_place_on(&stack, clicked);
        if res == Res::Pass && !stack.is_empty() && can_use_item {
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
                let (after_st, smokey, biome_id) = {
                    let w = g.dim_world(dim);
                    let st = w.get_block(pos.x, pos.y, pos.z);
                    let mut sm = false;
                    let blocks = &rine_data::get().blocks;
                    for dy in 1..=5 {
                        let bs = w.get_block(pos.x, pos.y - dy, pos.z);
                        if !blocks.is_air(bs) {
                            let bn = blocks.block_of(bs).name.as_str();
                            if (bn == "minecraft:campfire" || bn == "minecraft:soul_campfire")
                                && blocks.get_prop(bs, "lit") == Some("true")
                            {
                                sm = true;
                            }
                            break;
                        }
                    }
                    let bid = w.biome_at(pos.x, pos.y, pos.z) as u16;
                    (st, sm, bid)
                };
                if !stack.is_empty() {
                    g.check_item_used_on_block_ctx_advancements(slot, after_st, &stack, smokey, biome_id);
                }
                g.check_block_use_advancements(slot, after_st, &stack, used_default, smokey, biome_id);
                if let Some(p) = g.player(slot) {
                    p.ack(seq);
                }
                return;
            }
        }
    }

    // `MapItem.useOn`: right-clicking a banner with a filled map toggles a banner marker.
    if !stack.is_empty() && stack.item == super::blocks::cartography::filled_map_item_id() {
        if let Some(banner_color) = super::blocks::cartography::banner_color_of_state(clicked) {
            if let Some(map_id) = super::blocks::cartography::map_id_of(&stack) {
                let tick = g.tick;
                if let Some(data) = g.maps.get_mut(map_id) {
                    data.toggle_banner(pos, banner_color, None, tick);
                }
            }
            if let Some(p) = g.player(slot) {
                p.ack(seq);
            }
            return;
        }
    }

    // `FireworkRocketItem.useOn`: pass while fall-flying (client follows with `S_USE_ITEM` boost);
    // otherwise launch vertical rocket at `clickLocation + face * 0.15`.
    if !stack.is_empty() && crate::item_use::kind(stack.item) == crate::item_use::ItemUseKind::FireworkRocket {
        let Some((peid, fall_flying)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.eid, p.fall_flying)) else { return };
        if !fall_flying {
            let (dx, dy, dz) = match face { 0 => (0.0, -1.0, 0.0), 1 => (0.0, 1.0, 0.0), 2 => (0.0, 0.0, -1.0), 3 => (0.0, 0.0, 1.0), 4 => (-1.0, 0.0, 0.0), _ => (1.0, 0.0, 0.0) };
            let lp = [pos.x as f64 + cursor.0 as f64 + dx * 0.15, pos.y as f64 + cursor.1 as f64 + dy * 0.15, pos.z as f64 + cursor.2 as f64 + dz * 0.15];
            let seed = g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (peid as u64);
            let vel = crate::item_use::firework_launch_velocity(seed);
            super::entity_data::spawn_firework_rocket_in(&mut g.entities, &mut g.next_eid, dim, peid, lp, vel, &stack, None, false, seed);
            super::track::sound_near_dim(g, dim, "minecraft:entity.firework_rocket.launch", 9, lp, 3.0, 1.0, None);
            if let Some(p) = g.player(slot) {
                p.stats.increment(crate::stats::StatKey::used(stack.item), 1);
                if gm != 1 { p.inv.slots[inv_slot].count -= 1; if p.inv.slots[inv_slot].count == 0 { p.inv.slots[inv_slot] = Stack::EMPTY; } let inv = p.inventory_packet(); p.send(inv); }
                p.ack(seq);
            }
            if gm != 1 { super::track::equipment_changed(g, slot); }
            return;
        }
        if let Some(p) = g.player(slot) { p.ack(seq); }
        return;
    }

    if !stack.is_empty() && crate::item_use::kind(stack.item) == crate::item_use::ItemUseKind::Brush {
        super::survival::start_brush(g, slot, hand == 1, inv_slot, stack.item);
        if let Some(p) = g.player(slot) {
            p.ack(seq);
        }
        return;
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
    // Vanilla `ItemStack.useOn`: Adventure (`gamemode == 2`) forbids block placement unless `can_place_on` matches clicked block.
    if gm == 2 && !super::survival::combat_fx::can_adventure_place_on(&stack, clicked) {
        resync(g, slot, pos.relative(face), seq);
        return;
    }
    // `BlockState.canBeReplaced(BlockPlaceContext)`: slabs, snow layers, candles,
    // sea pickles, petals/wildflowers/leaf_litter, turtle eggs, multiface, and replaceable blocks.
    let target = if super::place::can_replace_block(clicked, place_state, face, cursor, sneaking, true) {
        pos
    } else {
        pos.relative(face)
    };
    let existing = g.dim_world(dim).get_block(target.x, target.y, target.z);
    let can_replace_target =
        b.is_air(existing) || super::place::can_replace_block(existing, place_state, face, cursor, sneaking, target == pos);
    if !within_world_border_in(g, dim, target) || !can_replace_target || !(dim.min_y()..=dim.max_y()).contains(&target.y) {
        resync(g, slot, target, seq);
        return;
    }
    // don't place blocks inside players in the same dimension
    let ctx = super::blocks::PlaceCtx { face, cursor, yaw, pitch, sneaking, clicked: pos };
    let st = super::place::placement_state_dim(g, dim, place_state, target, face, cursor, yaw, pitch)
        .map(|st| super::redstone::placement_state_dim(g, dim, target, st))
        .map(|st| super::blockinv::chest_placement_in(g, dim, st, target, face, sneaking))
        .and_then(|st| super::redstone::blocks_placement_dim(g, dim, target, st, &ctx));
    let Some(mut st) = st else {
        resync(g, slot, target, seq);
        return;
    };
    if !b.has(st, rine_data::blocks::flag::NO_COLLISION)
        && g.players
            .iter()
            .flatten()
            .any(|o| o.dim == dim && o.gamemode != 3 && intersects_player(o, player_scale(g, o.eid), target))
    {
        resync(g, slot, target, seq);
        return;
    }
    let pname = g.player(slot).map(|p| p.name.clone()).unwrap_or_default();
    let ev = rine_plugin::Event::BlockPlace { name: pname, x: target.x, y: target.y, z: target.z, block: super::plugins::block_name(st) };
    if super::plugins::check(g, rine_plugin::SyncKind::BlockPlace, ev) {
        resync(g, slot, target, seq);
        return;
    }
    // Vanilla `WetSpongeBlock.onPlace`: dries instantly in ultra-warm dimensions (`water_evaporates`).
    if dim.water_evaporates() && b.block_of(st).name == "minecraft:wet_sponge" {
        st = b.default_state("minecraft:sponge");
        let ev_f = out::frame(out::level_event(2009, target, 0));
        g.send_chunk_viewers_dim(dim, rine_world::ChunkPos::new(target.x >> 4, target.z >> 4), &ev_f);
    }
    g.dim_world_mut(dim).set_block(target, st);
    super::place::after_place_dim(g, dim, target, st);
    if matches!(dim, rine_world::DimensionId::Overworld | rine_world::DimensionId::Nether)
        && matches!(b.block_of(st).name.as_str(), "minecraft:fire" | "minecraft:soul_fire")
    {
        super::dimension::portal::try_light_nether_portal(g.dim_world_mut(dim), target);
    }
    let skip_sign_editor = if dim == rine_world::DimensionId::Overworld {
        g.apply_item_to_placed_block(slot, target, st, &stack)
    } else {
        true
    };
    if !skip_sign_editor {
        super::blocks::signs::on_placed(g, slot, target);
    }
    super::redstone::placed_dim(g, dim, target);
    let place_ctx = super::blocks::sculk::EventContext::from_player(g, slot, Some(st));
    super::blocks::sculk::emit_block_event(g, dim, super::blocks::sculk::GameEvent::BlockPlace, target, place_ctx);
    g.check_placed_block_advancements(slot, st);
    g.award_stat(slot, crate::stats::StatKey::used(stack.item), 1);
    g.try_spawn_golem_at_dim(dim, target, st);
    if gm != 1 {
        if let Some(p) = g.player(slot) {
            p.inv.slots[inv_slot].count -= 1;
            if p.inv.slots[inv_slot].count <= 0 {
                p.inv.slots[inv_slot] = Stack::EMPTY;
            }
            let sid = p.inv.state_id;
            let it = p.inv.slots[inv_slot].clone();
            p.send(out::container_slot(0, sid, inv_slot as i16, &it));
            super::track::equipment_changed(g, slot);
        }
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

fn resync(g: &mut Game, slot: usize, pos: BlockPos, seq: i32) {
    let dim = g.player(slot).map_or(rine_world::DimensionId::Overworld, |p| p.dim);
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let Some(p) = g.player(slot) else { return };
    p.send(out::block_update(pos, st));
    let inv = p.inventory_packet();
    p.send(inv);
    p.ack(seq);
}

fn check_hurt_entity_adv(g: &mut Game, slot: usize, target_ty: u16, direct_ty: u16, dealt: f32, mace: bool) {
    let Some(c) = g.player(slot).filter(|p| p.gamemode != 3).map(|p| p.advancements.on_player_hurt_entity_ctx(Some(target_ty), direct_ty, false, dealt, mace)) else { return };
    if !c.is_empty() { g.finish_advancements(slot, c, true); } else if let Some(p) = g.player(slot) { if let Some(pkt) = p.advancements.flush_packet(true) { p.send(pkt); } }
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

/// Broadcasts `C_DAMAGE_EVENT` for any entity to its trackers (and attacker if out of tracker range).
pub fn broadcast_entity_damage(g: &mut Game, eid: i32, cause: &str, attacker: Option<i32>) {
    broadcast_entity_damage_ex(g, eid, cause, attacker, attacker, None);
}

/// Extended `C_DAMAGE_EVENT` broadcast with distinct cause/direct entity ids and optional source position.
pub fn broadcast_entity_damage_ex(
    g: &mut Game,
    eid: i32,
    cause: &str,
    cause_eid: Option<i32>,
    direct_eid: Option<i32>,
    source_pos: Option<[f64; 3]>,
) {
    let ty = super::survival::combat_fx::damage_type_id(cause);
    let hurt_f = encode_damage_event(eid, ty, cause_eid, direct_eid, source_pos);
    let hurt_yaw = match (
        source_pos.or_else(|| cause_eid.and_then(|ae| g.by_eid.get(&ae).and_then(|&s| g.players[s].as_ref().map(|p| p.pos)).or_else(|| g.entities.get(ae).map(|e| e.pos)))),
        g.by_eid.get(&eid).and_then(|&s| g.players[s].as_ref().map(|p| (p.pos, p.yaw))).or_else(|| g.entities.get(eid).map(|e| (e.pos, e.rot[0]))),
    ) { (Some(sp), Some((tp, tyaw))) => ((sp[2] - tp[2]).atan2(sp[0] - tp[0]).to_degrees() as f32) - tyaw - 90.0, _ => 0.0 };
    let anim_f = out::frame(out::hurt_animation(eid, hurt_yaw));
    g.entities.extra.push((eid, hurt_f.clone()));
    g.entities.extra.push((eid, anim_f.clone()));
    if let Some(&psi) = g.by_eid.get(&eid) { if let Some(p) = g.players[psi].as_mut() { p.out.push(anim_f); } }
    if let Some(ae) = cause_eid {
        if let Some(&si) = g.by_eid.get(&ae) { if let Some(a) = g.players[si].as_mut() { if !a.tracked.contains(&eid) { a.out.push(hurt_f); } } }
    }
    if !g.ent_meta.get(&eid).is_some_and(|m| m.silent) {
        let snd = g.entities.get(eid).and_then(|e| {
            let entity::Kind::Mob(m) = &e.kind else { return None };
            let ms = entity::ai::mobs::mob_sounds(e.ty);
            let name = if m.dead { ms.death } else { ms.hurt }?;
            let mut seed = g.tick ^ (eid as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let pitch = entity::ai::mobs::voice_pitch(m.is_baby, &mut seed);
            Some((e.dim, name, ms.category, e.pos, ms.volume, pitch))
        });
        if let Some((dim, name, cat, pos, vol, pitch)) = snd {
            super::track::sound_near_dim(g, dim, name, cat, pos, vol, pitch, None);
        }
    }
}

/// `Player.hurtServer` difficulty scaling (`DamageScaling.WHEN_CAUSED_BY_LIVING_NON_PLAYER`).
#[inline]
fn scale_mob_damage(g: &Game, base_dmg: f32) -> f32 {
    match super::cmd::commands::world::difficulty(g) {
        0 => 0.0,
        1 => (base_dmg * 0.5 + 1.0).min(base_dmg),
        3 => base_dmg * 1.5,
        _ => base_dmg,
    }
}

fn hurt_with_ctx_motion(g: &mut Game, slot: usize, dmg: f32, cause: &str, ctx: DamageCtx) -> bool {
    if dmg <= 0.0 {
        return false;
    }
    let ok = hurt_ctx(g, slot, dmg, cause, ctx);
    if ok {
        if let Some(p) = g.players.get_mut(slot).and_then(|o| o.as_mut()) {
            let peid = p.eid;
            let m = p.vel;
            p.send(out::entity_motion(peid, m[0], m[1], m[2]));
        }
    }
    ok
}

fn hurt_with_motion(g: &mut Game, slot: usize, dmg: f32, cause: &str, source_eid: i32, source_pos: [f64; 3]) -> bool {
    let ctx = if source_eid > 0 {
        DamageCtx::direct_entity(source_eid, source_pos)
    } else {
        DamageCtx { cause_eid: None, direct_eid: None, source_pos: Some(source_pos), knock_from: Some(source_pos) }
    };
    hurt_with_ctx_motion(g, slot, dmg, cause, ctx)
}

/// `Monster.doHurtTarget` -> `ServerPlayer.hurtServer`, scaled by vanilla difficulty.
pub fn damage_from_mob(g: &mut Game, slot: usize, base_dmg: f32, mob_eid: i32, mob_pos: [f64; 3]) -> bool {
    hurt_with_motion(g, slot, scale_mob_damage(g, base_dmg), "mob_attack", mob_eid, mob_pos)
}

/// `DamageSources.indirectMagic` from a living non-player attacker (e.g. `Guardian` laser).
pub fn damage_from_indirect_magic(g: &mut Game, slot: usize, base_dmg: f32, mob_eid: i32, mob_pos: [f64; 3]) -> bool {
    hurt_with_motion(g, slot, scale_mob_damage(g, base_dmg), "indirect_magic", mob_eid, mob_pos)
}

/// Vanilla `SonicBoom.tick` (delegated to `survival::combat_fx`).
pub fn damage_from_sonic_boom(g: &mut Game, slot: usize, base_dmg: f32, warden_eid: i32, warden_pos: [f64; 3]) -> bool {
    super::survival::combat_fx::damage_from_sonic_boom(g, slot, base_dmg, warden_eid, warden_pos)
}

/// Applies projectile damage to a player with attacker knockback and velocity sync.
pub fn damage_from_projectile(g: &mut Game, slot: usize, dmg: f32, shooter_eid: i32, arrow_pos: [f64; 3]) -> bool {
    hurt_with_motion(g, slot, dmg, "arrow", shooter_eid, arrow_pos)
}

/// Applies projectile damage with distinct shooter (`cause_eid`), projectile (`direct_eid`), and damage type.
pub fn damage_from_projectile_ex(
    g: &mut Game,
    slot: usize,
    dmg: f32,
    cause: &str,
    shooter_eid: i32,
    direct_eid: i32,
    arrow_pos: [f64; 3],
) -> bool {
    let ctx = DamageCtx {
        cause_eid: (shooter_eid > 0).then_some(shooter_eid),
        direct_eid: (direct_eid > 0).then_some(direct_eid),
        source_pos: None,
        knock_from: Some(arrow_pos),
    };
    hurt_with_ctx_motion(g, slot, dmg, cause, ctx)
}

/// Applies damage originating at an explicit world position (`ClientboundDamageEventPacket.sourcePosition`).
pub fn damage_at(g: &mut Game, slot: usize, amount: f32, cause: &str, source_pos: [f64; 3]) -> bool {
    hurt_ctx(
        g,
        slot,
        amount,
        cause,
        DamageCtx { cause_eid: None, direct_eid: None, source_pos: Some(source_pos), knock_from: Some(source_pos) },
    )
}

/// Applies damage with explicit `cause_eid`, `direct_eid`, and optional `source_pos`.
pub fn damage_with_source(
    g: &mut Game,
    slot: usize,
    amount: f32,
    cause: &str,
    cause_eid: Option<i32>,
    direct_eid: Option<i32>,
    source_pos: Option<[f64; 3]>,
) -> bool {
    hurt_ctx(g, slot, amount, cause, DamageCtx { cause_eid, direct_eid, source_pos, knock_from: source_pos })
}

/// Applies Thorns reflection damage to a player (`DamageTypes.THORNS`, difficulty-scaled when caused by a mob).
pub fn damage_from_thorns(g: &mut Game, slot: usize, dmg: f32, source_eid: i32, source_pos: [f64; 3]) -> bool {
    let scaled = if g.by_eid.contains_key(&source_eid) { dmg } else { scale_mob_damage(g, dmg) };
    hurt_with_motion(g, slot, scaled, "thorns", source_eid, source_pos)
}

/// Ignites a player from a Fire Aspect attack (`Ignite` + `LivingEntity.igniteForTicks` scaled by `BURNING_TIME`).
pub fn ignite_player_from_attack(g: &mut Game, slot: usize, fire_aspect_lvl: u8) {
    if fire_aspect_lvl == 0 {
        return;
    }
    let Some(eid) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.eid) else { return };
    let burn_mult = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_BURNING_TIME);
    let ticks = (80.0 * fire_aspect_lvl as f64 * burn_mult).ceil().clamp(0.0, i16::MAX as f64) as i16;
    if ticks <= 0 {
        return;
    }
    let mut flag_changed = false;
    if let Some(p) = g.player(slot) {
        let was_on_fire = p.fire_ticks > 0;
        p.fire_ticks = p.fire_ticks.max(ticks);
        flag_changed = !was_on_fire && p.fire_ticks > 0;
    }
    if flag_changed {
        super::track::flags_changed(g, slot);
    }
}

/// Vanilla `Entity.thunderHit`: ignites player for 8s (160 ticks) if not burning, else +1 tick.
pub fn ignite_player_lightning(g: &mut Game, slot: usize) {
    let changed = g.player(slot).is_some_and(|p| {
        let was = p.fire_ticks > 0;
        if p.fire_ticks <= 0 {
            p.fire_ticks = 160;
        } else {
            p.fire_ticks = p.fire_ticks.saturating_add(1);
        }
        !was && p.fire_ticks > 0
    });
    if changed {
        super::track::flags_changed(g, slot);
    }
}

/// Vanilla `Enchantments.THORNS` (`POST_ATTACK` victim->attacker) for a player victim.
pub fn trigger_player_thorns(g: &mut Game, victim_slot: usize, attacker_eid: i32) {
    super::survival::combat_fx::trigger_player_thorns(g, victim_slot, attacker_eid);
}

/// Applies Bane of Arthropods Slowness IV (`30..=30+10*lvl` ticks) to an arthropod mob.
fn apply_bane_slowness_mob(g: &mut Game, mob_eid: i32, mob_idx: usize, bane_lvl: u8) {
    super::survival::combat_fx::apply_bane_slowness_mob(g, mob_eid, mob_idx, bane_lvl);
}

/// `Player.attack` for player or mob targets (serverbound `attack`).
pub fn attack(g: &mut Game, slot: usize, target: i32) {
    // Vanilla `ServerPlayer.attack`: in Spectator, attacking an entity sets the player's camera to it.
    if g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|a| !a.dead && a.gamemode == 3) {
        super::survival::set_spectator_camera(g, slot, Some(target));
        return;
    }
    let Some((aeid, auuid, aname, adim, apos, ayaw, eye, sprinting, on_ground, fall_flying, fall, ticks, vel_sq, weapon_stack, ent_reach_max)) =
        g.players.get(slot).and_then(|o| o.as_ref()).and_then(|a| {
            if a.dead || a.gamemode == 3 {
                return None;
            }
            Some((
                a.eid,
                a.uuid,
                a.name.clone(),
                a.dim,
                a.pos,
                a.yaw,
                player_eye(g, a),
                a.sprinting,
                a.on_ground,
                a.fall_flying,
                a.fall_distance,
                a.attack_ticks,
                a.vel[0] * a.vel[0] + a.vel[2] * a.vel[2],
                a.inv.hotbar(a.held),
                entity_interaction_range(g, a) + 3.0,
            ))
        })
    else {
        return;
    };
    let held = weapon_stack.item;
    let weapon_ench = crate::combat_data::stack_enchants(&weapon_stack);
    let held_info = crate::combat_data::item(held);
    // Vanilla 26.3 `PiercingWeapon.attack` (Spear jab + Lunge): multi-target pierce with `DamageTypes.SPEAR`.
    if super::survival::combat_fx::is_piercing_weapon(&weapon_stack) {
        super::survival::combat_fx::piercing_spear_attack(g, slot, &weapon_stack);
        return;
    }
    let sword = held_info.is_sword();
    let mace_smash = held_info.is_mace() && crate::combat_data::mace_can_smash(fall, fall_flying);
    let mace_bonus = if mace_smash {
        crate::combat_data::mace_smash_bonus(fall, weapon_ench.density())
    } else {
        0.0
    };
    let base_dmg = g.cs.effect.attr_value(aeid, super::cmd::commands::effect::ATTR_ATTACK_DAMAGE) as f32;
    let attr_kb = g.cs.effect.attr_value(aeid, super::cmd::commands::effect::ATTR_ATTACK_KNOCKBACK) as f32;
    let delay = attack_delay_ticks(&g.cs.effect, aeid);
    // Vanilla `Player.attack`: `minecraft:minimum_attack_charge` cancels attacks below threshold.
    let pre_scale = ((ticks as f32 + 0.5) / delay).clamp(0.0, 1.0);
    if let Some(min_charge) = weapon_stack
        .component_nbt(crate::components::ids().minimum_attack_charge)
        .and_then(|t| match t {
            rine_protocol::nbt::Tag::Float(v) => Some(*v),
            rine_protocol::nbt::Tag::Double(v) => Some(*v as f32),
            _ => None,
        })
    {
        if pre_scale < min_charge {
            return;
        }
    }
    let custom_damage_type: Option<String> = weapon_stack
        .component_nbt(crate::components::ids().damage_type)
        .and_then(|t| match t {
            rine_protocol::nbt::Tag::String(s) => Some(s.strip_prefix("minecraft:").unwrap_or(s).to_string()),
            _ => None,
        });
    let move_spd = g.cs.effect.attr_value(aeid, super::cmd::commands::effect::ATTR_MOVEMENT_SPEED);
    let sweep_speed_sq = (move_spd * 2.5) * (move_spd * 2.5);
    let crit_allowed = !has_blindness(g, aeid) && !is_passenger(g, aeid);
    static PLAYER_ENT_TY: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    let player_ent_ty = *PLAYER_ENT_TY.get_or_init(|| {
        rine_data::get().entities.id("player").map_or(u16::MAX, |v| v as u16)
    });

    let mut sweep_target: Option<(i32, ([f64; 3], [f64; 3]), f32, f32)> = None;

    // 1. Player target branch
    if let Some(&ts) = g.by_eid.get(&target) {
        if ts == slot || !g.rules.bool("pvp") {
            return;
        }
        let Some((tpos, tdim, teid, tpose, tgm, ton_ground)) =
            g.players[ts].as_ref().map(|t| (t.pos, t.dim, t.eid, t.pose, t.gamemode, t.on_ground))
        else {
            return;
        };
        if tdim != adim || tgm == 3 {
            return;
        }
        let tbp = BlockPos::new(tpos[0].floor() as i32, tpos[1].floor() as i32, tpos[2].floor() as i32);
        if !within_world_border_in(g, adim, tbp) {
            return;
        }
        let tscale = player_scale(g, teid);
        let thw = 0.3 * tscale;
        let th = super::player::pose_height(tpose) * tscale;
        let tmin = [tpos[0] - thw, tpos[1], tpos[2] - thw];
        let tmax = [tpos[0] + thw, tpos[1] + th, tpos[2] + thw];
        if aabb_dist_sq(eye, tmin, tmax) > ent_reach_max * ent_reach_max {
            return;
        }
        let scale = ((ticks as f32 + 0.5) / delay).clamp(0.0, 1.0);
        let full = scale > 0.9;
        let sprint_hit = sprinting && full;
        let crit = full
            && !sprinting
            && fall > 0.0
            && !on_ground
            && crit_allowed
            && super::survival::crit_terrain_ok_in(g, adim, apos, eye);
        let magic_boost = scale * crate::combat_data::melee_enchant_bonus(weapon_ench, 0);
        let scaled_base = base_dmg * (0.2 + scale * scale * 0.8);
        // Vanilla `Player.attack`: `getAttackDamageBonus` (mace smash) is added BEFORE the 1.5x crit multiplier.
        let mut dmg = scaled_base + mace_bonus;
        if crit {
            dmg *= 1.5;
        }
        dmg += magic_boost;
        if scaled_base <= 0.0 && mace_bonus <= 0.0 && magic_boost <= 0.0 {
            return;
        }
        let sweep = full && !crit && !sprint_hit && on_ground && sword && vel_sq < sweep_speed_sq;

        let tick_now = g.tick as i32;
        if let Some(a) = g.player(slot) {
            a.attack_ticks = 0;
            a.last_hurt_target_eid = Some(teid);
            a.last_hurt_target_ts = tick_now;
        }
        if sprint_hit {
            attack_sound_dim(g, adim, KNOCKBACK_SOUND, apos);
        }
        let attack_cause = custom_damage_type
            .as_deref()
            .unwrap_or(if mace_smash { "mace_smash" } else { "player" });
        if !hurt_ctx(g, ts, dmg, attack_cause, DamageCtx::direct_entity(aeid, apos)) {
            attack_sound_dim(g, adim, NODAMAGE_SOUND, apos);
            return;
        }
        if mace_smash {
            super::survival::combat_fx::apply_mace_smash(
                g,
                slot,
                aeid,
                &aname,
                adim,
                apos,
                fall,
                teid,
                tpos,
                ton_ground,
                weapon_ench.wind_burst(),
            );
        }
        check_hurt_entity_adv(g, slot, player_ent_ty, player_ent_ty, dmg, mace_smash);
        let extra_kb = ((attr_kb + weapon_ench.knockback() as f32) * 0.5) + if sprint_hit { 0.5 } else { 0.0 };
        if extra_kb > 0.0 {
            let yaw = ayaw.to_radians() as f64;
            let kb_res = g.cs.effect.attr_value(teid, super::cmd::commands::effect::ATTR_KNOCKBACK_RES);
            let power = (extra_kb as f64) * (1.0 - kb_res).max(0.0);
            if power > 0.0 {
                if let Some(v) = g.players[ts].as_mut() {
                    knock(v, power, yaw.sin(), -yaw.cos());
                }
            }
            if let Some(a) = g.player(slot) {
                a.vel[0] *= 0.6;
                a.vel[2] *= 0.6;
                a.sprinting = false;
            }
            if sprinting {
                super::track::flags_changed(g, slot);
            }
        }
        if let Some(v) = g.players[ts].as_mut() {
            let m = v.vel;
            v.send(out::entity_motion(teid, m[0], m[1], m[2]));
        }
        if sweep {
            sweep_target = Some((teid, (tmin, tmax), scaled_base, scale));
        }
        if crit {
            attack_sound_dim(g, adim, CRIT_SOUND, apos);
            let f = out::frame(out::animate(teid, 1));
            super::track::send_to_trackers(g, aeid, &f);
            if let Some(a) = g.player(slot) {
                a.out.push(f);
            }
        } else if !sweep {
            attack_sound_dim(g, adim, if full { STRONG_SOUND } else { WEAK_SOUND }, apos);
        }
        if magic_boost > 0.0 {
            let mf = out::frame(out::animate(teid, 2));
            super::track::send_to_trackers(g, aeid, &mf);
            if let Some(a) = g.player(slot) {
                a.out.push(mf);
            }
        }
        if weapon_ench.fire_aspect() > 0 {
            ignite_player_from_attack(g, ts, weapon_ench.fire_aspect());
        }
        trigger_player_thorns(g, ts, aeid);
        super::durability::on_attack(g, slot);
        super::survival::exhaust(g, slot, super::survival::EXHAUSTION_ATTACK);
    } else {
        // 2. Non-player entity target branch
        let Some(idx) = g.entities.slot_of(target) else { return };
        if matches!(g.entities.list[idx].kind, entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::ItemFrame(_))) {
            let (eid, dim, bmin, bmax, bp) = {
                let e = &g.entities.list[idx];
                if e.removed {
                    return;
                }
                let entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::ItemFrame(f)) = &e.kind else { return };
                let (bmin, bmax) = f.bounding_box();
                (e.eid, e.dim, bmin, bmax, f.block_pos())
            };
            let creative = g.player(slot).is_some_and(|p| p.gamemode == 1);
            if dim != adim || aabb_dist_sq(eye, bmin, bmax) > ent_reach_max * ent_reach_max {
                return;
            }
            let border = g.cs.world.border_of(dim).bounds_at(g.tick);
            if (bp[0] as f64) < border.0 || (bp[0] as f64 + 1.0) > border.1 || (bp[2] as f64) < border.2 || (bp[2] as f64 + 1.0) > border.3 {
                return;
            }
            if g.ent_meta.get(&eid).is_some_and(|m| m.invulnerable) && !creative {
                return;
            }
            let entity_drops = g.rules.bool("entity_drops");
            let custom_name = g.ent_meta.get(&eid).and_then(|m| m.custom_name.as_ref()).map(|t| t.to_nbt());
            let roll = entity::rand_f64(g.tick ^ (eid as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)) as f32;
            let mut meta_update = None;
            let outcome = {
                let e = &mut g.entities.list[idx];
                let entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::ItemFrame(f)) = &mut e.kind else { return };
                let out = f.hurt(false, creative, entity_drops, roll, custom_name.as_ref());
                if matches!(out, entity::ai::misc_ent::FrameHurtOut::RemovedItem { .. }) {
                    meta_update = Some(f.item_meta_frame(eid));
                } else if matches!(out, entity::ai::misc_ent::FrameHurtOut::BrokeFrame { .. }) {
                    e.removed = true;
                }
                out
            };
            match outcome {
                entity::ai::misc_ent::FrameHurtOut::Blocked => return,
                entity::ai::misc_ent::FrameHurtOut::RemovedItem { drop, drop_pos, sound } => {
                    if let Some(pkt) = meta_update {
                        g.entities.extra.push((eid, pkt));
                    }
                    super::track::sound_near_dim(g, dim, sound, 6, drop_pos, 1.0, 1.0, None);
                    if let Some(st) = drop {
                        entity::spawn_item_in(g, dim, drop_pos, [0.0, 0.2, 0.0], st, 10);
                    }
                    super::redstone::container_changed(g.dim_world_mut(dim), rine_protocol::BlockPos::new(bp[0], bp[1], bp[2]));
                }
                entity::ai::misc_ent::FrameHurtOut::BrokeFrame { frame_drop, item_drop, drop_pos, sound } => {
                    g.entities.item_frames.unregister(eid);
                    super::track::sound_near_dim(g, dim, sound, 6, drop_pos, 1.0, 1.0, None);
                    if let Some(st) = frame_drop {
                        entity::spawn_item_in(g, dim, drop_pos, [0.0, 0.2, 0.0], st, 10);
                    }
                    if let Some(st) = item_drop {
                        entity::spawn_item_in(g, dim, drop_pos, [0.0, 0.2, 0.0], st, 10);
                    }
                    super::redstone::container_changed(g.dim_world_mut(dim), rine_protocol::BlockPos::new(bp[0], bp[1], bp[2]));
                }
            }
            return;
        }
        if matches!(g.entities.list[idx].kind, entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::Painting(_))) {
            super::actions::attack_painting(g, slot, idx, eye);
            return;
        }
        if matches!(g.entities.list[idx].kind, entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::ArmorStand(_))) {
            super::actions::attack_armor_stand(g, slot, idx, eye);
            return;
        }
        if matches!(
            g.entities.list[idx].kind,
            entity::Kind::Utility(
                entity::ai::misc_ent::UtilityKind::Cushion(_) | entity::ai::misc_ent::UtilityKind::Interaction(_)
            )
        ) {
            let (puuid, creative) = g.players.get(slot).and_then(|o| o.as_ref()).map_or((uuid::Uuid::nil(), false), |p| (p.uuid, p.gamemode == 1));
            let tick = g.tick as i64;
            let (edim, epos, res) = {
                let ent = &mut g.entities.list[idx];
                let d = entity::ai::misc_ent::attack_utility_entity(ent, puuid, tick, creative);
                (ent.dim, ent.pos, d)
            };
            if let Some((drop_opt, snd)) = res {
                if let Some(st) = drop_opt { entity::spawn_item_in(g, edim, epos, [0.0, 0.2, 0.0], st, 10); }
                if let Some(s) = snd { super::track::sound_near_dim(g, edim, s, 7, epos, 1.0, 1.0, None); }
            }
            return;
        }
        // `EndCrystal.hurtServer`: non-invulnerable crystals explode with power 6.0 (BLOCK) and notify DragonFight.
        if matches!(g.entities.list[idx].kind, entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::EndCrystal { .. })) {
            let (eid, dim, cpos) = {
                let e = &g.entities.list[idx];
                if e.removed {
                    return;
                }
                (e.eid, e.dim, e.pos)
            };
            let Some((pdim, creative)) = g.player(slot).map(|p| (p.dim, p.gamemode == 1)) else { return };
            if dim != pdim {
                return;
            }
            let bmin = [cpos[0] - 1.0, cpos[1], cpos[2] - 1.0];
            let bmax = [cpos[0] + 1.0, cpos[1] + 2.0, cpos[2] + 1.0];
            if aabb_dist_sq(eye, bmin, bmax) > ent_reach_max * ent_reach_max {
                return;
            }
            if g.ent_meta.get(&eid).is_some_and(|m| m.invulnerable) && !creative {
                return;
            }
            g.entities.list[idx].removed = true;
            super::explosion::explode_batch_kind(g, dim, vec![cpos], 6.0, false, super::explosion::ExplosionKind::Block);
            if dim == rine_world::DimensionId::End {
                super::dimension::dragon::on_crystal_destroyed(g, eid, cpos);
            }
            return;
        }
        let (mid, mdim, m_exact, m_size, mty, on_g) = {
            let e = &g.entities.list[idx];
            if e.removed || e.dim != adim || !matches!(e.kind, entity::Kind::Mob(_)) {
                return;
            }
            (e.eid, e.dim, e.pos, e.size(), e.ty, e.on_ground)
        };
        let mbp = BlockPos::new(m_exact[0].floor() as i32, m_exact[1].floor() as i32, m_exact[2].floor() as i32);
        if !within_world_border_in(g, adim, mbp) {
            return;
        }
        let mhw = m_size.0 * 0.5;
        let mmin = [m_exact[0] - mhw, m_exact[1], m_exact[2] - mhw];
        let mmax = [m_exact[0] + mhw, m_exact[1] + m_size.1, m_exact[2] + mhw];
        if aabb_dist_sq(eye, mmin, mmax) > ent_reach_max * ent_reach_max {
            return;
        }
        let scale = ((ticks as f32 + 0.5) / delay).clamp(0.0, 1.0);
        let full = scale > 0.9;
        let sprint_hit = sprinting && full;
        let crit = full
            && !sprinting
            && fall > 0.0
            && !on_ground
            && crit_allowed
            && super::survival::crit_terrain_ok_in(g, adim, apos, eye);
        let vuln = crate::combat_data::entity_vuln(mty);
        let magic_boost = scale * crate::combat_data::melee_enchant_bonus(weapon_ench, vuln);
        let scaled_base = base_dmg * (0.2 + scale * scale * 0.8);
        // Vanilla `Player.attack`: `getAttackDamageBonus` (mace smash) is added BEFORE the 1.5x crit multiplier.
        let mut dmg = scaled_base + mace_bonus;
        if crit {
            dmg *= 1.5;
        }
        dmg += magic_boost;
        if scaled_base <= 0.0 && mace_bonus <= 0.0 && magic_boost <= 0.0 {
            return;
        }
        let sweep = full && !crit && !sprint_hit && on_ground && sword && vel_sq < sweep_speed_sq;
        let attack_cause: &'static str = match custom_damage_type.as_deref().map(|s| s.strip_prefix("minecraft:").unwrap_or(s)) {
            Some("spear") => "spear", Some("mace_smash") => "mace_smash", Some("player_attack") => "player_attack",
            Some("magic") => "magic", Some("indirect_magic") => "indirect_magic", Some("wither") => "wither",
            Some("sonic_boom") => "sonic_boom", Some("thorns") => "thorns", Some("trident") => "trident",
            Some("generic") => "generic", Some("generic_kill") => "generic_kill", Some("out_of_world") => "out_of_world",
            _ => if mace_smash { "mace_smash" } else { "player_attack" },
        };

        if let Some(a) = g.player(slot) {
            a.attack_ticks = 0;
        }
        if sprint_hit {
            attack_sound_dim(g, adim, KNOCKBACK_SOUND, apos);
        }

        let tick_now = g.tick;
        let invuln = g.ent_meta.get(&mid).is_some_and(|m| m.invulnerable);
        let extra_kb = ((attr_kb + weapon_ench.knockback() as f32) * 0.5) + if sprint_hit { 0.5 } else { 0.0 };
        let (res, m_pos_exact, mut rng_seed, on_fire, slime_sz) = {
            let e = &mut g.entities.list[idx];
            let p = e.pos;
            let mut v = e.vel;
            let entity::Kind::Mob(mob) = &mut e.kind else { return };
            let (on_fire, slime_sz) = (mob.fire_ticks > 0, mob.slime_size);
            let res = entity::ai::hurt_mob_with_breach(
                mob,
                p,
                &mut v,
                on_g,
                invuln,
                dmg,
                attack_cause,
                Some(slot),
                Some(apos),
                tick_now,
                weapon_ench.breach(),
            );
            if res.applied {
                if extra_kb > 0.0 {
                    let yaw = ayaw.to_radians() as f64;
                    entity::ai::knock_mob_dir(mob, &mut v, on_g, extra_kb as f64, yaw.sin(), -yaw.cos());
                }
                if weapon_ench.fire_aspect() > 0 {
                    let mult = entity::ai::equip::burning_time_mult(mob.equip.as_deref());
                    let ft = (80.0 * weapon_ench.fire_aspect() as f32 * mult).ceil().clamp(0.0, i16::MAX as f32) as i16;
                    mob.fire_ticks = mob.fire_ticks.max(ft);
                }
            }
            e.vel = v;
            (res, p, mob.rng, on_fire, slime_sz)
        };

        if !res.applied {
            attack_sound_dim(g, adim, NODAMAGE_SOUND, apos);
            return;
        }
        if let Some(a) = g.player(slot) {
            a.last_hurt_target_eid = Some(mid);
            a.last_hurt_target_ts = tick_now as i32;
        }
        if extra_kb > 0.0 {
            if let Some(a) = g.player(slot) {
                a.vel[0] *= 0.6;
                a.vel[2] *= 0.6;
                a.sprinting = false;
            }
            if sprinting {
                super::track::flags_changed(g, slot);
            }
        }
        if res.took_full {
            broadcast_entity_damage(g, mid, attack_cause, Some(aeid));
            g.entities.extra.push((mid, out::frame(out::entity_motion(mid, res.knock_vel[0], res.knock_vel[1], res.knock_vel[2]))));
        }
        if mace_smash {
            super::survival::combat_fx::apply_mace_smash(
                g,
                slot,
                aeid,
                &aname,
                adim,
                apos,
                fall,
                mid,
                m_pos_exact,
                on_g,
                weapon_ench.wind_burst(),
            );
        }
        check_hurt_entity_adv(g, slot, mty, player_ent_ty, dmg, mace_smash);
        if res.squirt_ink {
            let (snd, pkt) = squid_ink_fx(mty, m_pos_exact);
            super::track::sound_near_dim(g, mdim, snd, 6, m_pos_exact, 0.4, 1.0, None);
            if let Some(pkt) = pkt {
                super::track::send_near_dim(g, mdim, m_pos_exact, 32.0, None, &pkt);
            }
        }
        if res.infested_silverfish > 0 {
            entity::ai::systems::potion_fx::spawn_infested_silverfish(g, mdim, m_pos_exact, res.infested_silverfish, &mut rng_seed);
        }
        if weapon_ench.bane_of_arthropods() > 0 && (vuln & crate::combat_data::VULN_ARTHROPOD) != 0 {
            apply_bane_slowness_mob(g, mid, idx, weapon_ench.bane_of_arthropods());
        }
        entity::ai::effects::trigger_guardian_thorns(g, mid, aeid);
        let is_villager = rine_data::get().entities.get(mty as u32).is_some_and(|e| e.name == "villager");
        if res.died {
            if is_villager {
                let target_dim = g.entities.slot_of(mid).map_or(rine_world::DimensionId::Overworld, |si| g.entities.list[si].dim);
                for oe in &mut g.entities.list {
                    if oe.eid != mid && !oe.removed && oe.dim == target_dim {
                        if let entity::Kind::Mob(om) = &mut oe.kind {
                            if let Some(m) = om.merchant.as_deref_mut().filter(|m| !m.is_wandering_trader) {
                                let dx = oe.pos[0] - m_pos_exact[0];
                                let dy = oe.pos[1] - m_pos_exact[1];
                                let dz = oe.pos[2] - m_pos_exact[2];
                                if dx * dx + dy * dy + dz * dz <= 256.0 {
                                    crate::trading::on_villager_attacked(m, auuid, true);
                                }
                            }
                        }
                    }
                }
            }
            entity::ai::effects::handle_mob_death_with_looting(
                g,
                mid,
                mty,
                m_pos_exact,
                &mut rng_seed,
                on_fire,
                true,
                slime_sz,
                weapon_ench.looting() as i32,
            );
            record_player_mob_kill(g, slot, mid, mty);
            let kctx = crate::advancements::KillCtx {
                entity_ty: mty,
                direct_entity_ty: rine_data::get().entities.id("player").map(|v| v as u16),
                is_projectile: false,
                is_fire: false,
                is_explosion: false,
                attacker_pos: apos,
                target_pos: m_pos_exact,
            };
            g.check_kill_ctx_advancements(slot, mty, &kctx);
        } else {
            if is_villager {
                let mut trading_active = false;
                if let Some(si) = g.entities.slot_of(mid) {
                    if let entity::Kind::Mob(mob) = &mut g.entities.list[si].kind {
                        if let Some(m) = mob.merchant.as_deref_mut() {
                            crate::trading::on_villager_attacked(m, auuid, false);
                            trading_active = m.trading_player.is_some();
                        }
                    }
                }
                super::track::send_to_trackers(g, mid, &out::frame(out::entity_event(mid, 13)));
                if trading_active {
                    super::containers::refresh_merchant_offers(g, mid);
                }
            }
            entity::ai::effects::trigger_mob_thorns(g, mid, aeid);
        }
        if sweep {
            let hw = m_size.0 * 0.5;
            let tbox = ([m_exact[0] - hw, m_exact[1], m_exact[2] - hw], [m_exact[0] + hw, m_exact[1] + m_size.1, m_exact[2] + hw]);
            sweep_target = Some((mid, tbox, scaled_base, scale));
        }
        if crit {
            attack_sound_dim(g, adim, CRIT_SOUND, apos);
            let f = out::frame(out::animate(mid, 1));
            super::track::send_to_trackers(g, aeid, &f);
            if let Some(a) = g.player(slot) {
                a.out.push(f);
            }
        } else if !sweep {
            attack_sound_dim(g, adim, if full { STRONG_SOUND } else { WEAK_SOUND }, apos);
        }
        if magic_boost > 0.0 {
            let mf = out::frame(out::animate(mid, 2));
            super::track::send_to_trackers(g, aeid, &mf);
            if let Some(a) = g.player(slot) {
                a.out.push(mf);
            }
        }
        super::durability::on_attack(g, slot);
        super::survival::exhaust(g, slot, super::survival::EXHAUSTION_ATTACK);
    }

    // `Player.doSweepAttack`: AoE damage + SWEEP_ATTACK particle
    if let Some((target_eid, target_box, scaled_base, scale)) = sweep_target {
        attack_sound_dim(g, adim, SWEEP_SOUND, apos);
        let sweep_ratio = g.cs.effect.attr_value(aeid, super::cmd::commands::effect::ATTR_SWEEPING_DAMAGE_RATIO) as f32;
        let sweep_base = 1.0 + sweep_ratio * scaled_base;
        let bmin = [target_box.0[0] - 1.0, target_box.0[1] - 0.25, target_box.0[2] - 1.0];
        let bmax = [target_box.1[0] + 1.0, target_box.1[1] + 0.25, target_box.1[2] + 1.0];
        let yaw_rad = ayaw.to_radians() as f64;
        let (kx, kz) = (yaw_rad.sin(), -yaw_rad.cos());
        let attacker_tid = g.cs.scoreboard.team_id_of_holder(&aname);

        if g.rules.bool("pvp") {
            let sweep_player_dmg = (sweep_base + crate::combat_data::melee_enchant_bonus(weapon_ench, 0)) * scale;
            let mut hit_players: Vec<usize> = Vec::new();
            for (ps, op) in g.players.iter().enumerate() {
                let Some(p) = op.as_ref() else { continue };
                if ps == slot || p.eid == target_eid || p.dim != adim || p.dead || p.gamemode == 1 || p.gamemode == 3 {
                    continue;
                }
                // `Player.doSweepAttack`: `!this.isAlliedTo(nearby)` + `canHarmPlayer`
                if attacker_tid.is_some() && attacker_tid == g.cs.scoreboard.team_id_of_holder(&p.name) {
                    continue;
                }
                if !g.cs.scoreboard.can_harm_player(&aname, &p.name) {
                    continue;
                }
                let d2 = (p.pos[0] - apos[0]).powi(2) + (p.pos[1] - apos[1]).powi(2) + (p.pos[2] - apos[2]).powi(2);
                let pscale = player_scale(g, p.eid);
                let phw = 0.3 * pscale;
                let ph = super::player::pose_height(p.pose) * pscale;
                if d2 < 9.0
                    && p.pos[0] + phw >= bmin[0]
                    && p.pos[0] - phw <= bmax[0]
                    && p.pos[1] + ph >= bmin[1]
                    && p.pos[1] <= bmax[1]
                    && p.pos[2] + phw >= bmin[2]
                    && p.pos[2] - phw <= bmax[2]
                {
                    hit_players.push(ps);
                }
            }
            for ps in hit_players {
                if hurt_ctx(g, ps, sweep_player_dmg, "player", DamageCtx::direct_entity(aeid, apos)) {
                    let kbr = g
                        .players[ps]
                        .as_ref()
                        .map_or(0.0, |v| g.cs.effect.attr_value(v.eid, super::cmd::commands::effect::ATTR_KNOCKBACK_RES));
                    let kb_scale = (1.0 - kbr).max(0.0);
                    if let Some(v) = g.players[ps].as_mut() {
                        if kb_scale > 0.0 {
                            knock(v, 0.4 * kb_scale, kx, kz);
                        }
                        let (veid, m) = (v.eid, v.vel);
                        v.send(out::entity_motion(veid, m[0], m[1], m[2]));
                    }
                    if weapon_ench.fire_aspect() > 0 {
                        ignite_player_from_attack(g, ps, weapon_ench.fire_aspect());
                    }
                    trigger_player_thorns(g, ps, aeid);
                }
            }
        }

        let tick_now = g.tick;
        let mut hit_mobs: Vec<usize> = Vec::new();
        let mut hit_stands: Vec<usize> = Vec::new();
        for (idx, e) in g.entities.list.iter().enumerate() {
            if e.removed || e.eid == target_eid || e.dim != adim {
                continue;
            }
            let is_mob = matches!(e.kind, entity::Kind::Mob(_));
            let is_stand = matches!(e.kind, entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::ArmorStand(ref s)) if !s.is_marker());
            if !is_mob && !is_stand {
                continue;
            }
            if attacker_tid.is_some() && attacker_tid == g.cs.scoreboard.team_id_of_holder(&e.uuid.to_string()) {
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
                if is_stand {
                    hit_stands.push(idx);
                } else {
                    hit_mobs.push(idx);
                }
            }
        }
        for sidx in hit_stands {
            if let Some(e) = g.entities.list.get(sidx) {
                if !e.removed {
                    super::actions::attack_armor_stand(g, slot, sidx, eye);
                }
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
            let vuln = crate::combat_data::entity_vuln(mty);
            let sweep_mob_dmg = (sweep_base + crate::combat_data::melee_enchant_bonus(weapon_ench, vuln)) * scale;
            let invuln = g.ent_meta.get(&mid).is_some_and(|m| m.invulnerable);
            let (res, m_pos_exact, mut rng_seed, on_fire, slime_sz) = {
                let e = &mut g.entities.list[idx];
                let p = e.pos;
                let mut v = e.vel;
                let entity::Kind::Mob(mob) = &mut e.kind else { continue };
                let (on_fire, slime_sz) = (mob.fire_ticks > 0, mob.slime_size);
                let res = entity::ai::hurt_mob_with_breach(
                    mob,
                    p,
                    &mut v,
                    on_g,
                    invuln,
                    sweep_mob_dmg,
                    "player_attack",
                    Some(slot),
                    Some(apos),
                    tick_now,
                    weapon_ench.breach(),
                );
                if res.applied {
                    entity::ai::knock_mob_dir(mob, &mut v, on_g, 0.4, kx, kz);
                    if weapon_ench.fire_aspect() > 0 {
                        let mult = entity::ai::equip::burning_time_mult(mob.equip.as_deref());
                        let ft = (80.0 * weapon_ench.fire_aspect() as f32 * mult).ceil().clamp(0.0, i16::MAX as f32) as i16;
                        mob.fire_ticks = mob.fire_ticks.max(ft);
                    }
                }
                e.vel = v;
                (res, p, mob.rng, on_fire, slime_sz)
            };
            if !res.applied {
                continue;
            }
            if res.took_full {
                broadcast_entity_damage(g, mid, "player", Some(aeid));
                let v = g.entities.list[idx].vel;
                g.entities.extra.push((mid, out::frame(out::entity_motion(mid, v[0], v[1], v[2]))));
            }
            if res.squirt_ink {
                let (snd, pkt) = squid_ink_fx(mty, m_pos_exact);
                super::track::sound_near(g, snd, 6, m_pos_exact, 0.4, 1.0, None);
                if let Some(pkt) = pkt {
                    super::track::send_near(g, m_pos_exact, 32.0, None, &pkt);
                }
            }
            if res.infested_silverfish > 0 {
                entity::ai::systems::potion_fx::spawn_infested_silverfish(g, adim, m_pos_exact, res.infested_silverfish, &mut rng_seed);
            }
            if weapon_ench.bane_of_arthropods() > 0 && (vuln & crate::combat_data::VULN_ARTHROPOD) != 0 {
                apply_bane_slowness_mob(g, mid, idx, weapon_ench.bane_of_arthropods());
            }
            entity::ai::effects::trigger_guardian_thorns(g, mid, aeid);
            if res.died {
                entity::ai::effects::handle_mob_death_with_looting(
                    g,
                    mid,
                    mty,
                    m_pos_exact,
                    &mut rng_seed,
                    on_fire,
                    true,
                    slime_sz,
                    weapon_ench.looting() as i32,
                );
                record_player_mob_kill(g, slot, mid, mty);
                let kctx = crate::advancements::KillCtx {
                    entity_ty: mty,
                    direct_entity_ty: rine_data::get().entities.id("player").map(|v| v as u16),
                    is_projectile: false,
                    is_fire: false,
                    is_explosion: false,
                    attacker_pos: apos,
                    target_pos: m_pos_exact,
                };
                g.check_kill_ctx_advancements(slot, mty, &kctx);
            } else {
                entity::ai::effects::trigger_mob_thorns(g, mid, aeid);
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
            super::track::send_near_dim(g, adim, apos, 32.0, None, &f);
        }
    }
}

/// `Level.playSound(null, ...)` at the attacker: heard by the attacker too (distance 0).
fn attack_sound_dim(g: &mut Game, dim: rine_world::DimensionId, name: &str, at: [f64; 3]) {
    super::track::sound_near_dim(g, dim, name, super::survival::SOUND_NEUTRAL, at, 1.0, 1.0, None);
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

/// `LivingEntity.hurtServer` for a player: gamerule gates, fire immunity,
/// shield blocking, invulnerability window, armor & resistance reduction,
/// absorption hearts, knockback resistance, totem protection, and death.
pub fn damage(g: &mut Game, slot: usize, amount: f32, cause: &str) -> bool {
    hurt_ctx(g, slot, amount, cause, DamageCtx::default())
}

fn hurt(g: &mut Game, slot: usize, amount: f32, cause: &str, attacker: Option<(i32, [f64; 3])>) -> bool {
    let ctx = attacker.map_or_else(DamageCtx::default, |(e, pos)| DamageCtx::direct_entity(e, pos));
    hurt_ctx(g, slot, amount, cause, ctx)
}

fn hurt_ctx(g: &mut Game, slot: usize, amount: f32, cause: &str, ctx: DamageCtx) -> bool {
    let bypass_invuln = crate::combat_data::bypasses_invulnerability(cause);
    let Some((eid, pdim, ppos, pyaw, vname, dead, health, gm, spawn_invuln, client_loading)) =
        g.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
            (
                p.eid,
                p.dim,
                p.pos,
                p.yaw,
                p.name.clone(),
                p.dead,
                p.health,
                p.gamemode,
                p.spawn_invulnerable_time,
                !p.client_loaded && p.client_loaded_timeout > 0,
            )
        })
    else {
        return false;
    };
    if dead || health <= 0.0 {
        return false;
    }
    if !bypass_invuln && (gm == 1 || gm == 3 || spawn_invuln > 0 || client_loading) {
        return false;
    }
    // `ServerPlayer.hurtServer`: `Team.friendlyFire` check for player-caused damage.
    if let Some(ceid) = ctx.cause_eid {
        if ceid != eid {
            if let Some(&asi) = g.by_eid.get(&ceid) {
                if let Some(ap) = g.players.get(asi).and_then(|o| o.as_ref()) {
                    if !g.cs.scoreboard.can_harm_player(&ap.name, &vname) {
                        return false;
                    }
                }
            }
        }
    }

    // Gamerule damage gates (`Player.isInvulnerableTo`)
    if crate::combat_data::is_fire(cause) {
        if !g.rules.bool_at(super::cmd::rules::IDX_FIRE_DAMAGE) || g.cs.effect.summary(eid).fire_resistance() {
            return false;
        }
    } else if crate::combat_data::is_fall(cause) && !g.rules.bool_at(super::cmd::rules::IDX_FALL_DAMAGE) {
        return false;
    } else if cause == "drown" && !g.rules.bool_at(super::cmd::rules::IDX_DROWNING_DAMAGE) {
        return false;
    } else if cause == "freeze" && !g.rules.bool_at(super::cmd::rules::IDX_FREEZE_DAMAGE) {
        return false;
    }

    let mut amount = amount.max(0.0);
    if amount <= 0.0 {
        return false;
    }
    if g.plugins.is_some() {
        let att_name = ctx
            .cause_eid
            .and_then(|ae| g.by_eid.get(&ae).and_then(|&s| g.players.get(s).and_then(|o| o.as_ref()).map(|p| p.name.as_str())));
        if super::plugins::emit_entity_damage(g.plugins.as_ref(), eid, "minecraft:player", cause, amount, att_name) {
            return false;
        }
    }

    let attacker = ctx.cause_eid.and_then(|e| ctx.knock_from.map(|pos| (e, pos)));

    // Shield / `BlocksAttacks` blocking before invulnerability/armor (`LivingEntity.applyItemBlocking`).
    // Vanilla `LivingEntity.java:1623`: `Piercing` arrows bypass shield blocking.
    let bypass_shield = ctx.direct_eid.is_some_and(|de| super::projectile::arrow_pierce_level(de) > 0);
    if !bypass_shield {
        let (rem_amount, fully_blocked) =
            super::item_behavior::try_block_attack(g, slot, eid, ppos, pyaw, amount, cause, attacker);
        if fully_blocked {
            return false;
        }
        amount = rem_amount;
    }

    let Some(p) = g.player(slot) else { return false };
    let mut dmg = amount;
    let mut took_full = true;
    // inside the window only a bigger hit lands, and only its excess; void/generic_kill bypass it
    if p.hurt_cooldown > INVULN_TICKS / 2 && !bypass_invuln {
        if amount <= p.last_hurt {
            return false;
        }
        dmg = amount - p.last_hurt;
        p.last_hurt = amount;
        took_full = false;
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

    // Armor wear & armor reduction (`LivingEntity.getDamageAfterArmorAbsorb` + Breach)
    if !crate::combat_data::bypasses_armor(cause) {
        let breach_lvl = if matches!(cause, "player" | "player_attack" | "mace_smash" | "mob_attack") {
            if let Some(att_eid) = ctx.cause_eid {
                if let Some(&si) = g.by_eid.get(&att_eid) {
                    g.players.get(si).and_then(|o| o.as_ref()).map_or(0, |ap| {
                        crate::combat_data::stack_enchants(&ap.inv.hotbar(ap.held)).breach()
                    })
                } else if let Some(e) = g.entities.get(att_eid) {
                    if let entity::Kind::Mob(m) = &e.kind {
                        entity::ai::equip::mainhand_enchants(m.equip.as_deref()).breach()
                    } else {
                        0
                    }
                } else {
                    0
                }
            } else {
                0
            }
        } else {
            0
        };
        super::durability::hurt_armor(g, slot, dmg);
        let armor = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_ARMOR) as f32;
        let tough = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_ARMOR_TOUGHNESS) as f32;
        dmg = crate::combat_data::damage_after_armor_with_breach(dmg, armor, tough, breach_lvl);
    }

    // Resistance & Protection enchantments (`LivingEntity.getDamageAfterMagicAbsorb`)
    let pre_magic_dmg = dmg;
    let res_amp = g.cs.effect.summary(eid).resistance_amp();
    let epf = g.players.get(slot).and_then(|o| o.as_ref()).map_or(0, |p| {
        crate::combat_data::armor_protection_epf(
            [&p.inv.slots[5], &p.inv.slots[6], &p.inv.slots[7], &p.inv.slots[8]],
            cause,
        )
    });
    dmg = crate::combat_data::damage_after_magic_absorb(dmg, cause, res_amp, epf);
    let resisted_amt = (pre_magic_dmg - dmg).max(0.0);
    if resisted_amt > 0.0 && res_amp.is_some() {
        let r10 = (resisted_amt * 10.0).round() as i32;
        g.award_custom_stat(slot, crate::stats::custom::DAMAGE_RESISTED, r10);
        if let Some(ae) = ctx.cause_eid {
            if let Some(&att_slot) = g.by_eid.get(&ae) {
                g.award_custom_stat(att_slot, crate::stats::custom::DAMAGE_DEALT_RESISTED, r10);
            }
        }
    }

    // Absorption hearts absorb damage before health (`LivingEntity.actuallyHurt`)
    let mut abs_changed = false;
    let mut absorbed_amt = 0.0f32;
    if let Some(p) = g.player(slot) {
        if p.absorption > 0.0 && dmg > 0.0 {
            let absorbed = dmg.min(p.absorption);
            p.absorption = (p.absorption - absorbed).max(0.0);
            dmg -= absorbed;
            absorbed_amt = absorbed;
            abs_changed = true;
        }
    }
    if absorbed_amt > 0.0 {
        let a10 = (absorbed_amt * 10.0).round() as i32;
        g.award_custom_stat(slot, crate::stats::custom::DAMAGE_ABSORBED, a10);
        if let Some(ae) = ctx.cause_eid {
            if let Some(&att_slot) = g.by_eid.get(&ae) {
                g.award_custom_stat(att_slot, crate::stats::custom::DAMAGE_DEALT_ABSORBED, a10);
            }
        }
    }
    if dmg > 0.0 {
        g.award_custom_stat(slot, crate::stats::custom::DAMAGE_TAKEN, (dmg * 10.0).round() as i32);
        if let Some(ae) = ctx.cause_eid {
            if let Some(&att_slot) = g.by_eid.get(&ae) {
                g.award_custom_stat(att_slot, crate::stats::custom::DAMAGE_DEALT, (dmg * 10.0).round() as i32);
            }
        }
    }
    if abs_changed {
        super::track::flags_changed(g, slot);
    }

    let kb_res = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_KNOCKBACK_RES);
    let tick_now = g.tick as i32;
    let Some(p) = g.player(slot) else { return true };
    let new_health = (p.health - dmg).max(0.0);
    if let Some(from) = ctx.knock_from {
        let power = 0.4 * (1.0 - kb_res).max(0.0);
        if power > 0.0 {
            let (xd, zd) = (from[0] - p.pos[0], from[2] - p.pos[2]);
            knock(p, power, xd, zd);
        }
    }
    p.health = new_health;
    if let Some(aeid) = ctx.cause_eid {
        p.last_hurt_by_eid = Some(aeid);
        p.last_hurt_by_ts = tick_now;
        p.last_hurt_by_no_retaliate = matches!(cause, "sulfur_cube_hot");
    }

    let att_name_for_ct = ctx
        .cause_eid
        .and_then(|ae| super::survival::combat_fx::attacker_display_name(&g.players, &g.by_eid, &g.entities, ae));
    let pfall = g.players.get(slot).and_then(|o| o.as_ref()).map_or(0.0, |p| p.fall_distance);
    super::survival::combat_fx::record_player_damage(
        g,
        slot,
        eid,
        pdim,
        ppos,
        pfall,
        new_health > 0.0,
        dmg,
        cause,
        ctx.cause_eid,
        att_name_for_ct,
    );

    // DeathProtection / Totem of Undying (`LivingEntity.checkTotemDeathProtection`)
    if new_health <= 0.0 && !bypass_invuln && super::item_behavior::try_death_protection(g, slot, eid) {
        return true;
    }

    super::survival::exhaust(g, slot, super::survival::EXHAUSTION_DAMAGE);
    let Some(p) = g.player(slot) else { return true };
    let (h, f, s, eid, pyaw) = (p.health, p.food, p.saturation, p.eid, p.yaw);
    p.send(out::set_health(h, f, s));
    let hurt_f = encode_damage_event(eid, super::survival::combat_fx::damage_type_id(cause), ctx.cause_eid, ctx.direct_eid, ctx.source_pos);
    let sp = ctx.source_pos.or_else(|| ctx.cause_eid.and_then(|ae| g.by_eid.get(&ae).and_then(|&si| g.players[si].as_ref().map(|ap| ap.pos)).or_else(|| g.entities.get(ae).map(|e| e.pos))));
    let anim_f = out::frame(out::hurt_animation(eid, sp.map_or(0.0, |sp| ((sp[2] - ppos[2]).atan2(sp[0] - ppos[0]).to_degrees() as f32) - pyaw - 90.0)));
    if let Some(p) = g.player(slot) { p.out.push(hurt_f.clone()); p.out.push(anim_f.clone()); }
    super::track::send_to_trackers(g, eid, &hurt_f); super::track::send_to_trackers(g, eid, &anim_f);
    if let Some(ae) = ctx.cause_eid {
        if let Some(&si) = g.by_eid.get(&ae) {
            if let Some(a) = g.players[si].as_mut() {
                if !a.tracked.contains(&eid) {
                    a.out.push(hurt_f.clone());
                }
            }
        }
    }
    if took_full && h > 0.0 {
        let dmg_ctx = super::blocks::sculk::EventContext::from_player(g, slot, None);
        super::blocks::sculk::emit_game_event(g, pdim, super::blocks::sculk::GameEvent::EntityDamage, ppos, dmg_ctx);
        let pheight = g.players.get(slot).and_then(|o| o.as_ref()).map_or(1.8, |p| p.height());
        super::survival::combat_fx::try_trigger_player_infested(g, eid, pdim, ppos, pheight, ctx.cause_eid);
        super::track::sound_near_dim(
            g,
            pdim,
            player_hurt_sound(cause),
            super::survival::SOUND_PLAYERS,
            ppos,
            1.0,
            1.0,
            Some(slot),
        );
    }
    if ctx.cause_eid.is_some() {
        g.check_entity_hurt_player_advancements(slot, false, crate::combat_data::is_projectile(cause));
    }
    if h <= 0.0 {
        if took_full {
            super::track::sound_near_dim(
                g,
                pdim,
                "minecraft:entity.player.death",
                super::survival::SOUND_PLAYERS,
                ppos,
                1.0,
                1.0,
                Some(slot),
            );
        }
        if let Some(ae) = ctx.cause_eid {
            let att_ty = if g.by_eid.contains_key(&ae) {
                rine_data::get().entities.id("player").map(|v| v as u16)
            } else {
                g.entities.get(ae).map(|e| e.ty)
            };
            if let Some(ty) = att_ty {
                g.check_entity_killed_player_advancements(slot, ty);
            }
        }
        let Some((name, dim, pos, eye)) =
            g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.name.clone(), p.dim, p.pos, player_eye(g, p)))
        else {
            return true;
        };
        let att_name = ctx
            .cause_eid
            .and_then(|ae| super::survival::combat_fx::attacker_display_name(&g.players, &g.by_eid, &g.entities, ae));
        let death_msg = super::survival::combat_fx::combat_death_message_and_reset(
            g,
            slot,
            eid,
            &name,
            cause,
            att_name.as_deref(),
        );
        let death_bp = BlockPos::new(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);

        if let Some(p) = g.player(slot) {
            p.dead = true;
            p.fire_ticks = 0;
            p.ticks_frozen = 0;
            p.absorption = 0.0;
            p.last_death_location = Some((dim, death_bp));
            p.send(out::combat_kill(eid, &death_msg));
        }
        if g.plugins.is_some() {
            let plain = super::cmd::render_plain(&death_msg);
            super::plugins::emit_player_death(g.plugins.as_ref(), &name, &plain, att_name.as_deref());
        }
        // Vanilla `ServerPlayer.die`: deathCount, ENTITY_KILLED_BY, awardKillScore, DEATHS, reset timers.
        super::cmd::commands::scoreboard::on_player_death(g, &name, eid);
        if let Some(ae) = ctx.cause_eid {
            if let Some(&att_slot) = g.by_eid.get(&ae) {
                if let Some((att_name, att_eid)) = g.players.get(att_slot).and_then(|o| o.as_ref()).map(|ap| (ap.name.clone(), ap.eid)) {
                    if let Some(player_ty) = rine_data::get().entities.id("player") {
                        g.award_stat(slot, crate::stats::StatKey::killed_by(player_ty), 1);
                        if att_eid != eid {
                            g.award_stat(att_slot, crate::stats::StatKey::killed(player_ty), 1);
                        }
                    }
                    if att_eid != eid {
                        g.award_custom_stat(att_slot, crate::stats::custom::PLAYER_KILLS, 1);
                        super::cmd::commands::scoreboard::on_player_kill(g, &att_name, att_eid, &name, Some(eid), true);
                    }
                }
            } else if let Some(mty) = g.entities.get(ae).map(|e| e.ty as u32) {
                g.award_stat(slot, crate::stats::StatKey::killed_by(mty), 1);
            }
        }
        g.award_custom_stat(slot, crate::stats::custom::DEATHS, 1);
        g.reset_stat(slot, crate::stats::StatKey::custom(crate::stats::custom::TIME_SINCE_DEATH));
        g.reset_stat(slot, crate::stats::StatKey::custom(crate::stats::custom::TIME_SINCE_REST));
        // Trigger `Oozing`, `Weaving`, `Wind Charged` BEFORE clearing effects (`LivingEntity.die`).
        let has_oozing = super::survival::combat_fx::entity_has_effect(g, eid, "minecraft:oozing");
        let has_weaving = super::survival::combat_fx::entity_has_effect(g, eid, "minecraft:weaving");
        let has_wind_charged = super::survival::combat_fx::entity_has_effect(g, eid, "minecraft:wind_charged");
        let pheight = g.players.get(slot).and_then(|o| o.as_ref()).map_or(1.8, |p| p.height());
        // Close any open container window (`ServerPlayer.die` -> `doCloseContainer`) so
        // crafting grid / cursor items return to inventory before dropping or keeping.
        super::containers::player_left(g, slot);
        super::cmd::commands::effect::remove_all(g, eid);
        super::survival::combat_fx::apply_player_death_effects(g, eid, dim, pos, pheight, has_oozing, has_weaving, has_wind_charged);
        let f = out::frame(out::entity_event(eid, 3));
        super::track::send_to_trackers(g, eid, &f);

        if g.rules.bool("show_death_messages") { super::survival::combat_fx::broadcast_death_msg(g, &name, &death_msg); }
        if g.rules.bool("ender_pearls_vanish_on_death") { g.entities.discard_ender_pearls_of(eid); }
        if !g.rules.bool("keep_inventory") {
            let (xp_pkt, drop_xp) = super::cmd::commands::experience::reset_on_death(g, eid);
            let items: Vec<Stack> = if let Some(p) = g.player(slot) {
                p.send(xp_pkt);
                // `Player.destroyVanishingCursedItems`: vanishing-cursed items are destroyed rather than dropped.
                let mut it: Vec<Stack> = p.inv.slots.iter().filter(|s| !s.is_empty() && !has_vanishing_curse(s)).cloned().collect();
                if !p.inv.cursor.is_empty() && !has_vanishing_curse(&p.inv.cursor) { it.push(p.inv.cursor.clone()); }
                p.inv = Default::default();
                let inv = p.inventory_packet();
                p.send(inv);
                it
            } else { Vec::new() };
            super::track::equipment_changed(g, slot);
            for s in items {
                let (at, vel) = crate::item_drops::player_drop_pos_vel(eye, 0.0, 0.0, true);
                entity::spawn_item_in(g, dim, at, vel, s, 40);
            }
            if drop_xp > 0 {
                let killer_slot = ctx.cause_eid.and_then(|ae| g.by_eid.get(&ae).copied());
                let player_ty = rine_data::get().entities.id("player").map(|v| v as u16);
                if !super::redstone::on_entity_die_near_catalyst(g, dim, pos, drop_xp, killer_slot, player_ty) {
                    g.entities.spawn_xp_orbs_in(&mut g.next_eid, dim, pos, drop_xp, g.tick ^ (eid as u64));
                }
            }
        }
        let die_ctx = super::blocks::sculk::EventContext::from_player(g, slot, None);
        super::blocks::sculk::emit_game_event(g, dim, super::blocks::sculk::GameEvent::EntityDie, pos, die_ctx);

        if g.rules.bool("immediate_respawn") {
            respawn(g, slot);
        }
    }
    true
}

/// `ServerPlayer.awardKillScore` + `Player.killedEntity` for a mob killed by a player.
pub(crate) fn record_player_mob_kill(g: &mut Game, killer_slot: usize, mob_eid: i32, mob_ty: u16) {
    super::survival::combat_fx::record_player_mob_kill(g, killer_slot, mob_eid, mob_ty);
}

pub fn respawn(g: &mut Game, slot: usize) {
    super::survival::combat_fx::respawn_player(g, slot);
}

#[cfg(test)]
#[path = "combat_tests.rs"]
mod combat_tests;
