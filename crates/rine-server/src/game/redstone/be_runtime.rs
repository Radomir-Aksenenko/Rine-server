//! Block entity runtime interactions and tickers dispatched from `redstone`:
//! `ShelfBlockEntity`, `DecoratedPotBlockEntity`, `CopperGolemStatueBlockEntity`,
//! `ConduitBlockEntity`, and `PotentSulfurBlockEntity`.

use super::{container_changed, data::block, engine, entity_box, intersects, player_box};
use crate::components::item_behavior::ComponentOverride;
use crate::game::blockinv::ChunkAccess;
use crate::game::{blockent, entity, track, Game};
use crate::out;
use crate::stack::Stack;
use rine_protocol::BlockPos;
use rine_world::{ChunkPos, DimensionId};

#[inline]
fn uuid_to_nbt(u: uuid::Uuid) -> rine_protocol::nbt::Tag {
    let v = u.as_u128();
    rine_protocol::nbt::Tag::IntArray(vec![(v >> 96) as i32, (v >> 64) as i32, (v >> 32) as i32, v as i32])
}

#[inline]
fn nbt_to_uuid(t: &rine_protocol::nbt::Tag) -> Option<uuid::Uuid> {
    let rine_protocol::nbt::Tag::IntArray(a) = t else { return None };
    if a.len() != 4 {
        return None;
    }
    let v = ((a[0] as u32 as u128) << 96) | ((a[1] as u32 as u128) << 64) | ((a[2] as u32 as u128) << 32) | (a[3] as u32 as u128);
    Some(uuid::Uuid::from_u128(v))
}

#[inline]
fn be_ticking(w: &crate::game::world::World, pos: BlockPos) -> bool {
    !w.is_dimension_idle_frozen() && w.is_chunk_block_ticking_cached(ChunkPos::new(pos.x >> 4, pos.z >> 4))
}

#[inline]
fn sky_open_at(w: &crate::game::world::World, dim: DimensionId, pos: BlockPos) -> bool {
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let Some(sc) = w.chunks.get(&cp) else { return false };
    let mb = sc.chunk.motion_blocking[(pos.x & 15) as usize + (pos.z & 15) as usize * 16] as i32 + dim.min_y();
    mb <= pos.y
}

/// Vanilla 26.3 `ShelfBlock.useItemOn` (single-slot swap when unpowered, 3..9 hotbar swap when powered).
pub(super) fn interact_shelf(
    g: &mut Game,
    slot: usize,
    dim: DimensionId,
    pos: BlockPos,
    st: u16,
    ctx: &crate::game::blocks::UseCtx,
) -> crate::game::blocks::Res {
    use crate::game::blocks::{sculk, shelf, Res};
    if !ctx.main_hand {
        return Res::Pass;
    }
    let Some(hit_slot) = shelf::hit_slot(st, ctx.face, ctx.cursor) else {
        return Res::Pass;
    };
    let Some((held_idx, creative)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (36 + p.held as usize, p.gamemode == 1)) else {
        return Res::Pass;
    };
    let Some(type_id) = blockent::type_of_block(block(st) as u32) else { return Res::Pass };
    let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];

    if !shelf::is_powered(st) {
        let held = g.players[slot].as_ref().map(|p| p.inv.slots[held_idx].clone()).unwrap_or(Stack::EMPTY);
        let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        let mut sh = g
            .dim_world(dim)
            .chunks
            .get(&cp)
            .and_then(|sc| blockent::find(&sc.chunk, pos))
            .map(|be| shelf::Shelf::from_nbt(be.nbt.as_ref()))
            .unwrap_or_default();
        let removed = sh.swap_item(hit_slot, held.clone());
        let item_removed = !removed.is_empty();
        if !item_removed && held.is_empty() {
            return Res::Pass;
        }
        let new_inv = if creative && !item_removed { held.clone() } else { removed };
        let nbt = sh.to_nbt();
        if let Some(ch) = g.dim_world_mut(dim).chunk_mut(cp) {
            blockent::upsert_be(ch, pos, type_id, Some(nbt.clone()));
        }
        let pkt = out::frame(out::block_entity_data(pos, type_id, &nbt));
        g.send_chunk_viewers_dim(dim, cp, &pkt);
        container_changed(g.dim_world_mut(dim), pos);

        let snd = if item_removed {
            if held.is_empty() { shelf::SOUND_TAKE_ITEM } else { shelf::SOUND_SINGLE_SWAP }
        } else {
            shelf::SOUND_PLACE_ITEM
        };
        track::sound_near_dim(g, dim, snd, engine::CAT_BLOCKS, at, 1.0, 1.0, None);
        if !matches!(new_inv.use_effects(), ComponentOverride::Custom(u) if !u.interact_vibrations) {
            let ev_ctx = sculk::EventContext::from_player(g, slot, Some(st));
            sculk::emit_block_event(g, dim, sculk::GameEvent::ItemInteractFinish, pos, ev_ctx);
        }
        if let Some(p) = g.player(slot) {
            p.inv.slots[held_idx] = new_inv;
            let sid = p.inv.state_id;
            let it = p.inv.slots[held_idx].clone();
            p.send(out::container_slot(0, sid, held_idx as i16, &it));
        }
        track::equipment_changed(g, slot);
        return Res::swing();
    }

    // Powered shelf: swap connected 1..=3 shelves with hotbar slots.
    let connected = shelf::connected_blocks(|q| g.dim_world(dim).get_block(q.x, q.y, q.z), pos);
    if connected.is_empty() {
        return Res::Pass;
    }
    let chain_len = connected.len();
    let mut any_swapped = false;
    for (part_idx, &spos) in connected.iter().enumerate() {
        let sst = g.dim_world(dim).get_block(spos.x, spos.y, spos.z);
        let Some(stype_id) = blockent::type_of_block(block(sst) as u32) else { continue };
        let cp = ChunkPos::new(spos.x >> 4, spos.z >> 4);
        let mut sh = g
            .dim_world(dim)
            .chunks
            .get(&cp)
            .and_then(|sc| blockent::find(&sc.chunk, spos))
            .map(|be| shelf::Shelf::from_nbt(be.nbt.as_ref()))
            .unwrap_or_default();
        for s in 0..shelf::SLOTS {
            let Some(hb) = shelf::hotbar_slot_for(chain_len, part_idx, s) else { continue };
            let inv_i = 36 + hb;
            let placed = g
                .players
                .get_mut(slot)
                .and_then(|o| o.as_mut())
                .map(|p| std::mem::replace(&mut p.inv.slots[inv_i], Stack::EMPTY))
                .unwrap_or(Stack::EMPTY);
            let removed = sh.swap_item(s, placed.clone());
            if !placed.is_empty() || !removed.is_empty() {
                if let Some(p) = g.player(slot) {
                    p.inv.slots[inv_i] = removed;
                }
                any_swapped = true;
            }
        }
        let nbt = sh.to_nbt();
        if let Some(ch) = g.dim_world_mut(dim).chunk_mut(cp) {
            blockent::upsert_be(ch, spos, stype_id, Some(nbt.clone()));
        }
        let pkt = out::frame(out::block_entity_data(spos, stype_id, &nbt));
        g.send_chunk_viewers_dim(dim, cp, &pkt);
        container_changed(g.dim_world_mut(dim), spos);
        let ev_ctx = sculk::EventContext::from_player(g, slot, Some(sst));
        sculk::emit_block_event(g, dim, sculk::GameEvent::EntityInteract, spos, ev_ctx);
    }
    if any_swapped {
        track::sound_near_dim(g, dim, shelf::SOUND_MULTI_SWAP, engine::CAT_BLOCKS, at, 1.0, 1.0, None);
        if let Some(p) = g.player(slot) {
            let inv = p.inventory_packet();
            p.send(inv);
        }
        track::equipment_changed(g, slot);
    }
    Res::swing()
}

/// Vanilla `DecoratedPotBlock.useItemOn` & `useWithoutItem`.
pub(super) fn interact_decorated_pot(
    g: &mut Game,
    slot: usize,
    dim: DimensionId,
    pos: BlockPos,
    st: u16,
    ctx: &crate::game::blocks::UseCtx,
) -> crate::game::blocks::Res {
    use crate::game::blocks::{decorated_pot, sculk, Res};
    let inv_slot = match g.players.get(slot).and_then(|o| o.as_ref()) {
        Some(p) => if ctx.main_hand { 36 + p.held as usize } else { 45 },
        None => return Res::Pass,
    };
    let held = g.players[slot].as_ref().map(|p| p.inv.slots[inv_slot].clone()).unwrap_or(Stack::EMPTY);
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let Some(type_id) = blockent::type_of_block(block(st) as u32) else { return Res::Pass };
    let mut pot = g
        .dim_world(dim)
        .chunks
        .get(&cp)
        .and_then(|sc| blockent::find(&sc.chunk, pos))
        .map(|be| decorated_pot::DecoratedPot::from_nbt(be.nbt.as_ref()))
        .unwrap_or_default();
    let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];

    if let Some(pitch) = pot.try_insert_one(&held) {
        if let Some(ch) = g.dim_world_mut(dim).chunk_mut(cp) {
            blockent::upsert_be(ch, pos, type_id, pot.to_nbt());
        }
        let be_ev = out::frame(out::block_event(pos, decorated_pot::EVENT_POT_WOBBLES, decorated_pot::WOBBLE_POSITIVE, block(st)));
        track::send_near_dim(g, dim, at, 64.0, None, &be_ev);
        track::sound_near_dim(g, dim, decorated_pot::SOUND_INSERT, engine::CAT_BLOCKS, at, 1.0, pitch, None);
        if let Some(pid) = rine_data::get().registries.reg("minecraft:particle_type").id("minecraft:dust_plume") {
            let pf = out::frame(out::level_particles(pid, false, [pos.x as f64 + 0.5, pos.y as f64 + 1.2, pos.z as f64 + 0.5], [0.0; 3], 0.0, 7));
            track::send_near_dim(g, dim, at, 32.0, None, &pf);
        }
        container_changed(g.dim_world_mut(dim), pos);
        let ev_ctx = sculk::EventContext::from_player(g, slot, Some(st));
        sculk::emit_block_event(g, dim, sculk::GameEvent::BlockChange, pos, ev_ctx);
        g.award_stat(slot, crate::stats::StatKey::used(held.item), 1);
        if !ctx.creative {
            if let Some(p) = g.player(slot) {
                let s = &mut p.inv.slots[inv_slot];
                s.count -= 1;
                if s.count <= 0 {
                    *s = Stack::EMPTY;
                }
                let sid = p.inv.state_id;
                let it = p.inv.slots[inv_slot].clone();
                p.send(out::container_slot(0, sid, inv_slot as i16, &it));
            }
            track::equipment_changed(g, slot);
        }
        return Res::swing();
    }

    if !ctx.main_hand {
        return Res::Pass;
    }
    let be_ev = out::frame(out::block_event(pos, decorated_pot::EVENT_POT_WOBBLES, decorated_pot::WOBBLE_NEGATIVE, block(st)));
    track::send_near_dim(g, dim, at, 64.0, None, &be_ev);
    track::sound_near_dim(g, dim, decorated_pot::SOUND_INSERT_FAIL, engine::CAT_BLOCKS, at, 1.0, 1.0, None);
    let ev_ctx = sculk::EventContext::from_player(g, slot, Some(st));
    sculk::emit_block_event(g, dim, sculk::GameEvent::BlockChange, pos, ev_ctx);
    Res::swing()
}

/// Vanilla `DecoratedPotBlock.onProjectileHit`: shatters the pot into 4 sherds/bricks + stored item.
pub fn decorated_pot_projectile_hit_dim(g: &mut Game, dim: DimensionId, pos: BlockPos) -> bool {
    use crate::game::blocks::decorated_pot;
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    if !decorated_pot::is_decorated_pot(st) {
        return false;
    }
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let pot = g
        .dim_world(dim)
        .chunks
        .get(&cp)
        .and_then(|sc| blockent::find(&sc.chunk, pos))
        .map(|be| decorated_pot::DecoratedPot::from_nbt(be.nbt.as_ref()))
        .unwrap_or_default();
    let cracked = decorated_pot::with_cracked(st);
    let repl = crate::item_drops::replacement_after_break(st);
    g.dim_world_mut(dim).set_block(pos, repl);
    let ev_f = out::frame(out::level_event(2001, pos, cracked as i32));
    g.send_chunk_viewers_dim(dim, cp, &ev_f);
    let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
    track::sound_near_dim(g, dim, decorated_pot::SOUND_SHATTER, engine::CAT_BLOCKS, at, 1.0, 1.0, None);
    for drop in pot.shatter_drops() {
        let (p, vel) = crate::item_drops::pop_resource_pos_vel(pos);
        entity::spawn_item_in(g, dim, p, vel, drop, 10);
    }
    true
}

/// Vanilla 26.3 `CopperGolemStatueBlock.useItemOn` & `WeatheringCopperGolemStatueBlock.useItemOn`.
pub(super) fn interact_copper_statue(
    g: &mut Game,
    slot: usize,
    dim: DimensionId,
    pos: BlockPos,
    st: u16,
    ctx: &crate::game::blocks::UseCtx,
) -> crate::game::blocks::Res {
    use crate::game::blocks::{copper, sculk, Res};
    let inv_slot = match g.players.get(slot).and_then(|o| o.as_ref()) {
        Some(p) => if ctx.main_hand { 36 + p.held as usize } else { 45 },
        None => return Res::Pass,
    };
    if copper::is_axe_item(ctx.item) {
        if copper::is_unaffected_unwaxed_statue(st) {
            if let Some(golem_ty) = rine_data::get().entities.id("minecraft:copper_golem").map(|v| v as u16) {
                let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
                let custom_name = g
                    .dim_world(dim)
                    .chunks
                    .get(&cp)
                    .and_then(|sc| blockent::find(&sc.chunk, pos))
                    .and_then(|be| be.nbt.as_ref())
                    .and_then(|n| n.get_str("CustomName"))
                    .map(str::to_owned);
                let spawn_pos = [pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5];
                let eid = entity::spawn_mob_in(g, dim, golem_ty, spawn_pos);
                let yaw = copper::statue_facing_yaw(st);
                if let Some(idx) = g.entities.slot_of(eid) {
                    g.entities.list[idx].rot[0] = yaw;
                }
                if let Some(cname) = custom_name {
                    let meta = g.ent_meta.entry(eid).or_default();
                    meta.custom_name = Some(rine_protocol::text::Text::plain(cname));
                }
                track::sound_near_dim(g, dim, copper::SOUND_GOLEM_SPAWN, engine::CAT_BLOCKS, spawn_pos, 1.0, 1.0, None);
                let repl = if copper::statue_waterlogged(st) {
                    rine_data::get().blocks.default_state("minecraft:water")
                } else {
                    0
                };
                g.dim_world_mut(dim).set_block(pos, repl);
                crate::game::durability::wear(g, slot, inv_slot, 1);
                return Res::swing();
            }
        }
        return Res::Pass;
    }
    if !copper::is_waxed_statue(st) && copper::is_honeycomb_item(ctx.item) {
        return Res::Pass;
    }
    let Some(next_st) = copper::statue_next_pose(st) else { return Res::Pass };
    g.dim_world_mut(dim).set_block(pos, next_st);
    super::container_changed(g.dim_world_mut(dim), pos);
    let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
    track::sound_near_dim(g, dim, copper::SOUND_BECOME_STATUE, engine::CAT_BLOCKS, at, 1.0, 1.0, None);
    let ev_ctx = sculk::EventContext::from_player(g, slot, Some(next_st));
    sculk::emit_block_event(g, dim, sculk::GameEvent::BlockChange, pos, ev_ctx);
    Res::swing()
}

/// Vanilla `ConduitBlockEntity.serverTick`: checks frame every 40t, applies Conduit Power, attacks hostiles.
pub(super) fn tick_conduits(g: &mut Game) {
    use crate::game::blocks::conduit;
    if g.blocks.conduits.is_empty() {
        return;
    }
    let gt = g.tick;
    let keys = g.blocks.conduits.keys();
    let mut to_remove = Vec::new();
    for (dim, pos) in keys {
        if !be_ticking(g.dim_world(dim), pos) {
            continue;
        }
        let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
        if !conduit::is_conduit(st) {
            to_remove.push((dim, pos));
            continue;
        }
        let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
        if gt % 40 == 0 {
            let (active, frame_count) = conduit::evaluate_frame(|q| g.dim_world(dim).get_block(q.x, q.y, q.z), pos);
            let prev_active = g.blocks.conduits.get(dim, pos).is_some_and(|c| c.active);
            if active != prev_active {
                let snd = if active { conduit::SOUND_ACTIVATE } else { conduit::SOUND_DEACTIVATE };
                track::sound_near_dim(g, dim, snd, engine::CAT_BLOCKS, at, 1.0, 1.0, None);
            }
            if let Some(cs) = g.blocks.conduits.get_mut(dim, pos) {
                cs.active = active;
                cs.hunting = frame_count >= conduit::MIN_KILL_SIZE;
                cs.frame_blocks = frame_count.min(255) as u8;
            }
            if active {
                let range = conduit::effect_range(frame_count) as f64;
                let range_sq = range * range;
                let raining = dim.has_skylight() && g.cs.world.weather.raining;
                let w = g.dim_world(dim);
                let player_eids: Vec<i32> = g
                    .players
                    .iter()
                    .flatten()
                    .filter(|p| {
                        if p.dim != dim || p.gamemode == 3 {
                            return false;
                        }
                        let dx = p.pos[0].floor() - pos.x as f64;
                        let dy = p.pos[1].floor() - pos.y as f64;
                        let dz = p.pos[2].floor() - pos.z as f64;
                        if dx * dx + dy * dy + dz * dz >= range_sq {
                            return false;
                        }
                        let ppos = BlockPos::new(p.pos[0].floor() as i32, p.pos[1].floor() as i32, p.pos[2].floor() as i32);
                        conduit::is_water_state(w.get_block(ppos.x, ppos.y, ppos.z)) || (raining && sky_open_at(w, dim, ppos))
                    })
                    .map(|p| p.eid)
                    .collect();
                for eid in player_eids {
                    crate::game::cmd::commands::effect::add_effect(
                        g,
                        eid,
                        crate::game::cmd::commands::effect::Effect::new(
                            "minecraft:conduit_power",
                            conduit::EFFECT_DURATION_TICKS,
                            0,
                            true,
                            true,
                            true,
                        ),
                    );
                }
                let prev_target = g.blocks.conduits.get(dim, pos).and_then(|c| c.target_eid);
                let mut new_target: Option<i32> = None;
                if frame_count >= conduit::MIN_KILL_SIZE {
                    let mut chosen: Option<(i32, [f64; 3])> = None;
                    if let Some(teid) = prev_target {
                        if let Some(e) = g.entities.get(teid).filter(|e| !e.removed && e.dim == dim) {
                            let dx = e.pos[0].floor() - pos.x as f64;
                            let dy = e.pos[1].floor() - pos.y as f64;
                            let dz = e.pos[2].floor() - pos.z as f64;
                            if dx * dx + dy * dy + dz * dz < conduit::KILL_RANGE * conduit::KILL_RANGE {
                                chosen = Some((teid, e.pos));
                            }
                        }
                    }
                    if chosen.is_none() {
                        let w = g.dim_world(dim);
                        for e in &g.entities.list {
                            if e.removed || e.dim != dim { continue; }
                            let entity::Kind::Mob(m) = &e.kind else { continue };
                            if m.dead || entity::ai::mobs::profile(e.ty).category.is_friendly() { continue; }
                            let (dx, dy, dz) = (e.pos[0] - at[0], e.pos[1] - at[1], e.pos[2] - at[2]);
                            if dx.abs() <= conduit::KILL_RANGE && dy.abs() <= conduit::KILL_RANGE && dz.abs() <= conduit::KILL_RANGE {
                                let epos = BlockPos::new(e.pos[0].floor() as i32, e.pos[1].floor() as i32, e.pos[2].floor() as i32);
                                if conduit::is_water_state(w.get_block(epos.x, epos.y, epos.z)) || (raining && sky_open_at(w, dim, epos)) {
                                    chosen = Some((e.eid, e.pos));
                                    break;
                                }
                            }
                        }
                    }
                    new_target = chosen.map(|(eid, _)| eid);
                    if let Some((teid, tpos)) = chosen {
                        entity::ai::systems::effects::hurt_mob_by_eid(g, teid, conduit::ATTACK_DAMAGE, "magic", None, Some(at));
                        track::sound_near_dim(g, dim, conduit::SOUND_ATTACK_TARGET, engine::CAT_BLOCKS, tpos, 1.0, 1.0, None);
                    }
                }
                if let Some(cs) = g.blocks.conduits.get_mut(dim, pos) {
                    cs.target_eid = new_target;
                }
                if new_target != prev_target {
                    let target_uuid = new_target.and_then(|eid| g.entities.get(eid).map(|e| e.uuid));
                    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
                    if let Some(tid) = blockent::type_of_block(block(st) as u32) {
                        let mut tag = g.dim_world(dim).chunks.get(&cp).and_then(|s| blockent::find(&s.chunk, pos)).and_then(|be| be.nbt.clone()).unwrap_or_else(rine_protocol::nbt::Tag::compound);
                        match target_uuid {
                            Some(u) => blockent::put(&mut tag, "Target", uuid_to_nbt(u)),
                            None => blockent::remove_key(&mut tag, "Target"),
                        }
                        if let Some(sc) = g.dim_world_mut(dim).chunks.get_mut(&cp) {
                            blockent::upsert_be(&mut sc.chunk, pos, tid, Some(tag.clone()));
                        }
                        let pkt = out::frame(out::block_entity_data(pos, tid, &tag));
                        g.send_chunk_viewers_dim(dim, cp, &pkt);
                    }
                }
            } else {
                let prev_target = g.blocks.conduits.get_mut(dim, pos).and_then(|cs| cs.target_eid.take());
                if prev_target.is_some() {
                    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
                    if let Some(tid) = blockent::type_of_block(block(st) as u32) {
                        let mut tag = g.dim_world(dim).chunks.get(&cp).and_then(|s| blockent::find(&s.chunk, pos)).and_then(|be| be.nbt.clone()).unwrap_or_else(rine_protocol::nbt::Tag::compound);
                        blockent::remove_key(&mut tag, "Target");
                        if let Some(sc) = g.dim_world_mut(dim).chunks.get_mut(&cp) {
                            blockent::upsert_be(&mut sc.chunk, pos, tid, Some(tag.clone()));
                        }
                        let pkt = out::frame(out::block_entity_data(pos, tid, &tag));
                        g.send_chunk_viewers_dim(dim, cp, &pkt);
                    }
                }
            }
        }
        let is_active = g.blocks.conduits.get(dim, pos).is_some_and(|c| c.active);
        if is_active {
            if gt % 80 == 0 {
                track::sound_near_dim(g, dim, conduit::SOUND_AMBIENT, engine::CAT_BLOCKS, at, 1.0, 1.0, None);
            }
            let play_short = g.blocks.conduits.get_mut(dim, pos).is_some_and(|cs| {
                if gt > cs.next_ambient_sound {
                    let r = ((gt.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (pos.x as u64) ^ ((pos.z as u64) << 16)) >> 32) % 40;
                    cs.next_ambient_sound = gt + 60 + r;
                    true
                } else {
                    false
                }
            });
            if play_short {
                track::sound_near_dim(g, dim, conduit::SOUND_AMBIENT_SHORT, engine::CAT_BLOCKS, at, 1.0, 1.0, None);
            }
        }
    }
    for (dim, pos) in to_remove {
        g.blocks.conduits.remove(dim, pos);
    }
}

/// Vanilla 26.3 `PotentSulfurBlockEntity` server tickers (nausea, countdown, entity launch).
pub(super) fn tick_potent_sulfurs(g: &mut Game) {
    use crate::game::blocks::{sculk, sulfur};
    if g.blocks.sulfurs.is_empty() {
        return;
    }
    let gt = g.tick;
    let keys = g.blocks.sulfurs.keys();
    let mut to_remove = Vec::new();
    for (dim, pos) in keys {
        if !be_ticking(g.dim_world(dim), pos) {
            continue;
        }
        let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
        let Some(kind) = sulfur::sulfur_state_of(st) else {
            to_remove.push((dim, pos));
            continue;
        };
        if kind == sulfur::SulfurState::Dry {
            continue;
        }
        let Some((source, water_blocks)) = sulfur::find_noxious_gas_source(|q| g.dim_world(dim).get_block(q.x, q.y, q.z), pos) else {
            continue;
        };

        // 1. `SERVER_NAUSEA_EFFECT_TICKER` for Wet and Dormant every 10 ticks (all LivingEntity).
        if matches!(kind, sulfur::SulfurState::Wet | sulfur::SulfurState::Dormant) && gt % 10 == 0 {
            let min = [source.x as f64 - 2.5, source.y as f64, source.z as f64 - 2.5];
            let max = [source.x as f64 + 3.5, source.y as f64 + 1.0, source.z as f64 + 3.5];
            let w = g.dim_world(dim);
            let mut targets: Vec<i32> = g.players.iter().flatten()
                .filter(|p| p.dim == dim && p.gamemode != 3 && p.health > 0.0 && intersects(player_box(p), min, max)
                    && sulfur::can_be_reached_by_noxious_gas(|q| w.get_block(q.x, q.y, q.z), source, [p.pos[0], p.pos[1] + crate::game::player::pose_eye_height(p.pose), p.pos[2]]))
                .map(|p| p.eid)
                .collect();
            for e in &g.entities.list {
                if e.removed || e.dim != dim { continue; }
                let entity::Kind::Mob(m) = &e.kind else { continue };
                if m.dead || !intersects(entity_box(e), min, max) { continue; }
                let eye = [e.pos[0], e.pos[1] + e.size().1 * 0.85, e.pos[2]];
                if sulfur::can_be_reached_by_noxious_gas(|q| w.get_block(q.x, q.y, q.z), source, eye) {
                    targets.push(e.eid);
                }
            }
            for eid in targets {
                crate::game::cmd::commands::effect::add_effect(
                    g, eid, crate::game::cmd::commands::effect::Effect::new("minecraft:nausea", sulfur::NAUSEA_DURATION_TICKS, 0, true, true, true),
                );
            }
        }

        // 2. `LAUNCH_ENTITY_TICKER` for Erupting and Continuous every tick.
        if matches!(kind, sulfur::SulfurState::Erupting | sulfur::SulfurState::Continuous) {
            let force_h = sulfur::unobstructed_height(|q| g.dim_world(dim).get_block(q.x, q.y, q.z), pos.offset(0, 1, 0), water_blocks);
            if force_h > 0 {
                let min = [pos.x as f64, (pos.y + 1) as f64, pos.z as f64];
                let max = [pos.x as f64 + 1.0, (pos.y + 1 + force_h) as f64, pos.z as f64 + 1.0];
                let cap_vy = sulfur::GEYSER_BASE_LAUNCH_SPEED + (water_blocks as f64) * 0.1;
                for p in g.players.iter_mut().flatten() {
                    if p.dim != dim || p.gamemode == 3 || p.flying || g.entities.passengers.values().any(|v| v.contains(&p.eid)) {
                        continue;
                    }
                    if intersects(player_box(p), min, max) {
                        p.fall_distance = 0.0;
                        if p.vel[1] < cap_vy {
                            p.vel[1] += sulfur::GEYSER_LAUNCH_FORCE;
                            p.send(out::entity_motion(p.eid, p.vel[0], p.vel[1], p.vel[2]));
                        }
                    }
                }
                for e in &mut g.entities.list {
                    if e.removed || e.dim != dim || e.vehicle_eid != 0 || sulfur::is_entity_immune(e.ty) {
                        continue;
                    }
                    if intersects(entity_box(e), min, max) {
                        e.fall_dist = 0.0;
                        if e.vel[1] < cap_vy {
                            e.vel[1] += sulfur::GEYSER_LAUNCH_FORCE;
                        }
                    }
                }
            }
        }

        // 3. `SERVER_WAITING_COUNTDOWN_TICKER` for Dormant and Erupting every 20 ticks.
        if matches!(kind, sulfur::SulfurState::Dormant | sulfur::SulfurState::Erupting) && gt % 20 == 0 {
            use rine_worldgen::random::Rng as _;
            let mut prng = rine_worldgen::random::Xoroshiro::new(g.world_seed ^ -904_011_478i64).fork_positional().at(pos.x, pos.y, pos.z);
            let r1 = if kind == sulfur::SulfurState::Dormant { prng.next_int_bound(16) as u32 } else { 0 };
            let r2 = if kind == sulfur::SulfurState::Erupting { let _ = prng.next_int(); prng.next_int_bound(2) as u32 } else { 0 };
            let (prev_cd, new_cd, next_kind) = match g.blocks.sulfurs.get_mut(dim, pos) {
                Some(e) => {
                    let prev = e.waiting_countdown;
                    let nk = sulfur::step_countdown(e, kind, water_blocks, r1, r2);
                    (prev, e.waiting_countdown, nk)
                }
                None => (-1, -1, None),
            };
            if new_cd != prev_cd {
                let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
                if let (Some(tid), Some(sc)) = (blockent::type_of_block(block(st) as u32), g.dim_world_mut(dim).chunks.get_mut(&cp)) {
                    let mut tag = blockent::find(&sc.chunk, pos).and_then(|be| be.nbt.clone()).unwrap_or_else(rine_protocol::nbt::Tag::compound);
                    blockent::put(&mut tag, "countdown", rine_protocol::nbt::Tag::Int(new_cd));
                    blockent::upsert_be(&mut sc.chunk, pos, tid, Some(tag));
                }
            }
            if let Some(nk) = next_kind {
                let next_st = sulfur::state_for(nk);
                g.dim_world_mut(dim).set_block(pos, next_st);
                if nk == sulfur::SulfurState::Dormant {
                    sculk::emit_block_event(g, dim, sculk::GameEvent::BlockDeactivate, pos, sculk::EventContext::from_block(st));
                }
            }
        }
    }
    for (dim, pos) in to_remove {
        g.blocks.sulfurs.remove(dim, pos);
    }
}

fn is_raider_entity(ty: u16) -> bool {
    static LUT: std::sync::OnceLock<Vec<bool>> = std::sync::OnceLock::new();
    let table = LUT.get_or_init(|| {
        let d = rine_data::get();
        let mut v = vec![false; d.entities.list.len()];
        if let Some(names) = d.registries.tag("minecraft:entity_type", "minecraft:raiders") {
            for n in names {
                if let Some(id) = d.entities.id(n) {
                    if let Some(slot) = v.get_mut(id as usize) {
                        *slot = true;
                    }
                }
            }
        }
        v
    });
    table.get(ty as usize).copied().unwrap_or(false)
}

/// Vanilla `BellBlockEntity.serverTick`: checks for raiders within 32 blocks at tick 5,
/// plays `block.bell.resonate`, and after 40 resonation ticks applies Glowing (60t) to raiders within 48 blocks.
pub(super) fn tick_bells(g: &mut Game) {
    if g.blocks.bells.is_empty() {
        return;
    }
    let keys = g.blocks.bells.keys();
    let mut to_remove = Vec::new();
    for (dim, pos) in keys {
        if !be_ticking(g.dim_world(dim), pos) {
            continue;
        }
        if super::data::kind(g.dim_world(dim).get_block(pos.x, pos.y, pos.z)) != super::data::K::Bell {
            to_remove.push((dim, pos));
            continue;
        }
        let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
        let mut check_raiders = false;
        let mut finish_glow = false;
        let mut done = false;
        if let Some(b) = g.blocks.bells.get_mut(dim, pos) {
            if b.shaking {
                b.ticks += 1;
            }
            if b.ticks >= 50 {
                b.shaking = false;
                b.ticks = 0;
            }
            if b.ticks >= 5 && b.resonation_ticks == 0 && !b.resonating {
                check_raiders = true;
            }
            if b.resonating {
                if b.resonation_ticks < 40 {
                    b.resonation_ticks += 1;
                } else {
                    finish_glow = true;
                    b.resonating = false;
                }
            }
            if !b.shaking && !b.resonating && !check_raiders {
                done = true;
            }
        }
        if check_raiders {
            let has_raider_32 = g.entities.list.iter().any(|e| {
                if e.removed || e.dim != dim || !is_raider_entity(e.ty) {
                    return false;
                }
                let entity::Kind::Mob(m) = &e.kind else { return false };
                if m.dead {
                    return false;
                }
                let dx = e.pos[0] - at[0];
                let dy = e.pos[1] - at[1];
                let dz = e.pos[2] - at[2];
                dx * dx + dy * dy + dz * dz < 32.0 * 32.0
            });
            if has_raider_32 {
                if let Some(b) = g.blocks.bells.get_mut(dim, pos) {
                    b.resonating = true;
                }
                track::sound_near_dim(g, dim, "minecraft:block.bell.resonate", engine::CAT_BLOCKS, at, 1.0, 1.0, None);
            }
        }
        if finish_glow {
            let raiders: Vec<i32> = g
                .entities
                .list
                .iter()
                .filter(|e| {
                    if e.removed || e.dim != dim || !is_raider_entity(e.ty) {
                        return false;
                    }
                    let entity::Kind::Mob(m) = &e.kind else { return false };
                    if m.dead {
                        return false;
                    }
                    let dx = e.pos[0] - at[0];
                    let dy = e.pos[1] - at[1];
                    let dz = e.pos[2] - at[2];
                    dx * dx + dy * dy + dz * dz < 48.0 * 48.0
                })
                .map(|e| e.eid)
                .collect();
            for eid in raiders {
                crate::game::cmd::commands::effect::add_effect(
                    g,
                    eid,
                    crate::game::cmd::commands::effect::Effect::new("minecraft:glowing", 60, 0, false, true, true),
                );
            }
            if g.blocks.bells.get_mut(dim, pos).is_some_and(|b| !b.shaking) {
                done = true;
            }
        }
        if done {
            to_remove.push((dim, pos));
        }
    }
    for (dim, pos) in to_remove {
        g.blocks.bells.remove(dim, pos);
    }
}

/// Vanilla `ScaffoldingBlockItem.updatePlacementContext`: clicking an existing
/// scaffolding while holding scaffolding extends upward or horizontally (up to 7).
pub(super) fn interact_scaffolding(
    g: &mut Game,
    slot: usize,
    dim: rine_world::DimensionId,
    pos: BlockPos,
    ctx: &crate::game::blocks::UseCtx,
) -> crate::game::blocks::Res {
    use crate::game::blocks::{scaffolding, sculk, ItemOp, Res, UseOut};
    let Some(target) = scaffolding::find_extension_pos(
        |q| g.dim_world(dim).get_block(q.x, q.y, q.z),
        pos,
        ctx.face,
        ctx.yaw,
        ctx.sneaking,
        dim.min_y(),
        dim.max_y(),
    ) else {
        return Res::Fail;
    };
    let placed = {
        let view = super::View { g, dim };
        scaffolding::state_for_placement(&view, target)
    };
    g.dim_world_mut(dim).set_block(target, placed);
    super::placed_dim(g, dim, target);
    let at = [target.x as f64 + 0.5, target.y as f64 + 0.5, target.z as f64 + 0.5];
    track::sound_near_dim(g, dim, "minecraft:block.scaffolding.place", engine::CAT_BLOCKS, at, 1.0, 0.8, None);
    let ev_ctx = sculk::EventContext::from_player(g, slot, Some(placed));
    sculk::emit_block_event(g, dim, sculk::GameEvent::BlockPlace, target, ev_ctx);
    Res::Done(UseOut { item: ItemOp::Shrink(1), ..UseOut::default() })
}

/// Vanilla `LayeredCauldronBlock.entityInside` & `LavaCauldronBlock.entityInside` across all dimensions.
pub(super) fn tick_cauldron_entities(g: &mut Game) {
    use crate::game::blocks::cauldron::{self, InsideEffect};
    use crate::game::blocks::sculk;

    enum PlayerAct {
        Extinguish { slot: usize, dim: rine_world::DimensionId, pos: BlockPos, next: u16, at: [f64; 3] },
        Lava { slot: usize },
    }
    enum MobAct {
        Extinguish { dim: rine_world::DimensionId, pos: BlockPos, next: u16, at: [f64; 3], grief: bool },
        Lava { eid: i32 },
    }

    let mut p_acts: Vec<PlayerAct> = Vec::new();
    let mut m_acts: Vec<MobAct> = Vec::new();
    let mob_griefing = g.rules.bool_at(crate::game::cmd::rules::IDX_MOB_GRIEFING);

    for slot in 0..g.players.len() {
        let Some((dim, pos, gm, fire_ticks)) = g
            .players
            .get(slot)
            .and_then(|po| po.as_ref())
            .filter(|p| !p.dead && p.gamemode != 3)
            .map(|p| (p.dim, p.pos, p.gamemode, p.fire_ticks))
        else {
            continue;
        };
        let bx = pos[0].floor() as i32;
        let by = pos[1].floor() as i32;
        let bz = pos[2].floor() as i32;
        let bpos = BlockPos::new(bx, by, bz);
        let st = g.dim_world(dim).get_block(bx, by, bz);
        let emin = [pos[0] - 0.3, pos[1], pos[2] - 0.3];
        let emax = [pos[0] + 0.3, pos[1] + 1.8, pos[2] + 0.3];
        match cauldron::inside_effect(st, bpos, emin, emax) {
            Some(InsideEffect::Extinguish { next_state }) if fire_ticks > 0 => {
                if let Some(p) = g.player(slot) {
                    p.fire_ticks = 0;
                }
                p_acts.push(PlayerAct::Extinguish { slot, dim, pos: bpos, next: next_state, at: pos });
            }
            Some(InsideEffect::Lava) => {
                if let Some(p) = g.player(slot) {
                    p.ticks_frozen = 0;
                    if gm != 1 {
                        p.fire_ticks = p.fire_ticks.max(300);
                    }
                }
                if gm != 1 {
                    p_acts.push(PlayerAct::Lava { slot });
                }
            }
            _ => {}
        }
    }

    let ent_data = &rine_data::get().entities;
    for idx in 0..g.entities.list.len() {
        let (dim, pos, ty, eid, fire_ticks) = {
            let e = &g.entities.list[idx];
            if e.removed {
                continue;
            }
            let entity::Kind::Mob(m) = &e.kind else { continue };
            if m.dead {
                continue;
            }
            (e.dim, e.pos, e.ty, e.eid, m.fire_ticks)
        };
        let bx = pos[0].floor() as i32;
        let by = pos[1].floor() as i32;
        let bz = pos[2].floor() as i32;
        let bpos = BlockPos::new(bx, by, bz);
        let st = g.dim_world(dim).get_block(bx, by, bz);
        let (w, h) = ent_data.get(ty as u32).map_or((0.6f64, 1.8f64), |t| (t.width as f64, t.height as f64));
        let hw = w * 0.5;
        let emin = [pos[0] - hw, pos[1], pos[2] - hw];
        let emax = [pos[0] + hw, pos[1] + h, pos[2] + hw];
        match cauldron::inside_effect(st, bpos, emin, emax) {
            Some(InsideEffect::Extinguish { next_state }) if fire_ticks > 0 => {
                if let entity::Kind::Mob(m) = &mut g.entities.list[idx].kind {
                    m.fire_ticks = 0;
                }
                m_acts.push(MobAct::Extinguish { dim, pos: bpos, next: next_state, at: pos, grief: mob_griefing });
            }
            Some(InsideEffect::Lava) => {
                if let entity::Kind::Mob(m) = &mut g.entities.list[idx].kind {
                    m.fire_ticks = m.fire_ticks.max(300);
                }
                m_acts.push(MobAct::Lava { eid });
            }
            _ => {}
        }
    }

    for act in p_acts {
        match act {
            PlayerAct::Extinguish { slot, dim, pos, next, at } => {
                track::flags_changed(g, slot);
                track::sound_near_dim(g, dim, "minecraft:entity.generic.extinguish_fire", 7, at, 0.7, 1.6, None);
                g.dim_world_mut(dim).set_block(pos, next);
                super::container_changed(g.dim_world_mut(dim), pos);
                sculk::emit_block_event(g, dim, sculk::GameEvent::BlockChange, pos, sculk::EventContext::from_block(next));
            }
            PlayerAct::Lava { slot } => {
                track::flags_changed(g, slot);
                crate::game::interact::damage(g, slot, 4.0, "lava");
            }
        }
    }

    for act in m_acts {
        match act {
            MobAct::Extinguish { dim, pos, next, at, grief } => {
                track::sound_near_dim(g, dim, "minecraft:entity.generic.extinguish_fire", 6, at, 0.7, 1.6, None);
                if grief {
                    g.dim_world_mut(dim).set_block(pos, next);
                    super::container_changed(g.dim_world_mut(dim), pos);
                    sculk::emit_block_event(g, dim, sculk::GameEvent::BlockChange, pos, sculk::EventContext::from_block(next));
                }
            }
            MobAct::Lava { eid } => {
                entity::ai::systems::effects::hurt_mob_by_eid(g, eid, 4.0, "lava", None, None);
            }
        }
    }
}

/// Vanilla `CompassItem.useOn` on a `minecraft:lodestone` block: binds compass to `(dim, pos)`.
pub(super) fn interact_lodestone_compass(
    g: &mut Game,
    slot: usize,
    dim: rine_world::DimensionId,
    pos: BlockPos,
    ctx: &crate::game::blocks::UseCtx,
) -> crate::game::blocks::Res {
    use crate::game::blocks::Res;
    let inv_slot = match g.player(slot) {
        Some(p) => if ctx.main_hand { 36 + p.held as usize } else { 45 },
        None => return Res::Pass,
    };
    let dim_name = match dim {
        rine_world::DimensionId::Overworld => "minecraft:overworld",
        rine_world::DimensionId::Nether => "minecraft:the_nether",
        rine_world::DimensionId::End => "minecraft:the_end",
    };
    let mut drop_stack = None;
    let mut bound = false;
    if let Some(p) = g.player(slot) {
        if let Some(extra) = crate::item_use::bind_lodestone_compass(&mut p.inv.slots[inv_slot], dim_name, pos, ctx.creative) {
            let left = p.inv.add(extra.clone());
            if left > 0 {
                drop_stack = Some(extra.with_count(left));
            }
            bound = true;
        } else {
            bound = crate::item_use::is_compass(ctx.item);
        }
        if bound {
            let inv = p.inventory_packet();
            p.send(inv);
        }
    }
    if !bound {
        return Res::Pass;
    }
    track::equipment_changed(g, slot);
    if let Some(drop) = drop_stack {
        entity::drop_from_player(g, slot, drop, false);
    }
    let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
    track::sound_near_dim(g, dim, "minecraft:item.lodestone_compass.lock", 7, at, 1.0, 1.0, None);
    Res::swing()
}

/// Vanilla `CreakingHeartBlockEntity.serverTick`: manages state transitions, spawns/despawns
/// bound `creaking` at night near players, and updates distance-scaled comparator output.
pub(super) fn tick_creaking_hearts(g: &mut Game) {
    use crate::game::blocks::creaking_heart::{self, HeartState};
    use crate::game::blocks::{sculk, Rng};
    if g.blocks.creaking_hearts.is_empty() {
        return;
    }
    let keys = g.blocks.creaking_hearts.keys();
    let day_time = g.day_time;
    let thundering = g.cs.world.weather.thundering;
    let peaceful = crate::game::cmd::commands::world::difficulty(g) == 0;
    let mut to_remove = Vec::new();

    for (dim, pos) in keys {
        if !be_ticking(g.dim_world(dim), pos) {
            continue;
        }
        let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
        if !creaking_heart::is_creaking_heart(st) {
            to_remove.push((dim, pos));
            continue;
        }
        // Check if bound creaking is still alive (or lazily bind saved UUID from BE NBT)
        let mut creaking_pos: Option<[f64; 3]> = None;
        let mut bound_eid = g.blocks.creaking_hearts.get(dim, pos).and_then(|h| h.creaking_eid);
        let prev_bound_eid = bound_eid;
        if bound_eid.is_none() {
            let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
            if let Some(cuuid) = g.dim_world(dim).chunks.get(&cp).and_then(|s| blockent::find(&s.chunk, pos)).and_then(|be| be.nbt.as_ref()).and_then(|t| t.get("creaking")).and_then(nbt_to_uuid) {
                if let Some(eid) = g.entities.list.iter().find(|e| !e.removed && e.dim == dim && e.uuid == cuuid).map(|e| e.eid) {
                    bound_eid = Some(eid);
                    if let Some(hr) = g.blocks.creaking_hearts.get_mut(dim, pos) { hr.creaking_eid = Some(eid); }
                }
            }
        }
        if let Some(ceid) = bound_eid {
            if let Some(e) = g.entities.get(ceid).filter(|e| !e.removed && e.dim == dim) {
                if matches!(&e.kind, entity::Kind::Mob(m) if !m.dead) {
                    creaking_pos = Some(e.pos);
                } else if let Some(hr) = g.blocks.creaking_hearts.get_mut(dim, pos) {
                    hr.creaking_eid = None;
                }
            } else if let Some(hr) = g.blocks.creaking_hearts.get_mut(dim, pos) {
                hr.creaking_eid = None;
            }
        }

        // Update comparator output signal when changed
        let new_sig = creaking_heart::compute_analog_signal(pos, creaking_pos);
        let prev_sig = g.blocks.creaking_hearts.get(dim, pos).map_or(0, |h| h.output_signal);
        if new_sig != prev_sig {
            if let Some(hr) = g.blocks.creaking_hearts.get_mut(dim, pos) {
                hr.output_signal = new_sig;
            }
            super::container_changed(g.dim_world_mut(dim), pos);
        }

        // Hurt feedback emitter countdown
        let play_hurt = if let Some(hr) = g.blocks.creaking_hearts.get_mut(dim, pos) {
            if hr.emitter > 0 {
                let play = hr.emitter % 10 == 0;
                let vol = hr.emitter as f32 / 200.0 + 0.5;
                hr.emitter -= 1;
                play.then_some(vol)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(vol) = play_hurt {
            let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
            track::sound_near_dim(g, dim, creaking_heart::SOUND_HEART_HURT, engine::CAT_BLOCKS, at, vol, 1.0, None);
        }

        // State & spawn ticker (every 20..24 ticks)
        let should_tick = g.blocks.creaking_hearts.get_mut(dim, pos).is_some_and(|hr| {
            hr.ticker -= 1;
            if hr.ticker < 0 {
                let mut rng = Rng::derive(g.blocks.seed ^ g.tick, pos.x as i64, ((pos.y as i64) << 32) ^ pos.z as i64);
                hr.ticker = 20 + rng.next_int(5);
                true
            } else {
                false
            }
        });
        let mut cur_st = st;
        if should_tick {
            let active_time = creaking_heart::is_creaking_active(dim, day_time, thundering);
            let updated = creaking_heart::update_state_on_tick(|q| g.dim_world(dim).get_block(q.x, q.y, q.z), st, pos, active_time, creaking_pos.is_some());
            cur_st = updated;
            if updated != st {
                g.dim_world_mut(dim).set_block(pos, updated);
            }
            if creaking_heart::heart_state(updated) != Some(HeartState::Uprooted) {
                if creaking_pos.is_none() {
                    if creaking_heart::heart_state(updated) == Some(HeartState::Awake) && !peaceful {
                        let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
                        let range_sq = creaking_heart::PLAYER_DETECTION_RANGE * creaking_heart::PLAYER_DETECTION_RANGE;
                        let player_near = g.players.iter().flatten().any(|p| {
                            p.dim == dim && !p.dead && p.gamemode != 3 && {
                                let (dx, dy, dz) = (p.pos[0] - at[0], p.pos[1] - at[1], p.pos[2] - at[2]);
                                dx * dx + dy * dy + dz * dz < range_sq
                            }
                        });
                        if player_near {
                            if let Some(ty) = rine_data::get().entities.id("minecraft:creaking").map(|v| v as u16) {
                                let mut rng = Rng::derive(g.blocks.seed ^ g.tick.wrapping_mul(31), pos.x as i64, pos.z as i64);
                                if let Some(sp) = find_creaking_spawn(g.dim_world(dim), dim, pos, &mut rng) {
                                    let ceid = entity::spawn_mob_in(g, dim, ty, sp);
                                    if let Some(hr) = g.blocks.creaking_hearts.get_mut(dim, pos) { hr.creaking_eid = Some(ceid); }
                                    track::sound_near_dim(g, dim, creaking_heart::SOUND_CREAKING_SPAWN, 5, sp, 1.0, 1.0, None);
                                    track::sound_near_dim(g, dim, creaking_heart::SOUND_HEART_SPAWN, engine::CAT_BLOCKS, at, 1.0, 1.0, None);
                                    sculk::emit_block_event(g, dim, sculk::GameEvent::EntityPlace, pos, sculk::EventContext::default());
                                }
                            }
                        }
                    }
                } else if let (Some(ceid), Some(cp)) = (bound_eid, creaking_pos) {
                    let (dx, dy, dz) = (cp[0] - (pos.x as f64 + 0.5), cp[1] - (pos.y as f64), cp[2] - (pos.z as f64 + 0.5));
                    let too_far = dx * dx + dy * dy + dz * dz > creaking_heart::DISTANCE_CREAKING_TOO_FAR * creaking_heart::DISTANCE_CREAKING_TOO_FAR;
                    if !active_time || too_far {
                        if let Some(idx) = g.entities.slot_of(ceid) { g.entities.list[idx].removed = true; }
                        if let Some(hr) = g.blocks.creaking_hearts.get_mut(dim, pos) { hr.creaking_eid = None; }
                    }
                }
            }
        }

        // Persist `creaking` UUID and broadcast C_BLOCK_ENTITY_DATA on bind/unbind.
        let cur_bound_eid = g.blocks.creaking_hearts.get(dim, pos).and_then(|h| h.creaking_eid);
        if cur_bound_eid != prev_bound_eid {
            let cuuid = cur_bound_eid.and_then(|eid| g.entities.get(eid).map(|e| e.uuid));
            let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
            if let Some(tid) = blockent::type_of_block(block(cur_st) as u32) {
                let mut tag = g.dim_world(dim).chunks.get(&cp).and_then(|s| blockent::find(&s.chunk, pos)).and_then(|be| be.nbt.clone()).unwrap_or_else(rine_protocol::nbt::Tag::compound);
                match cuuid {
                    Some(u) => blockent::put(&mut tag, "creaking", uuid_to_nbt(u)),
                    None => blockent::remove_key(&mut tag, "creaking"),
                }
                if let Some(sc) = g.dim_world_mut(dim).chunks.get_mut(&cp) { blockent::upsert_be(&mut sc.chunk, pos, tid, Some(tag.clone())); }
                let pkt = out::frame(out::block_entity_data(pos, tid, &tag));
                g.send_chunk_viewers_dim(dim, cp, &pkt);
            }
        }
    }

    for (dim, pos) in to_remove {
        g.blocks.creaking_hearts.remove(dim, pos);
    }
}

fn find_creaking_spawn(
    w: &crate::game::world::World,
    dim: rine_world::DimensionId,
    origin: BlockPos,
    rng: &mut crate::game::blocks::Rng,
) -> Option<[f64; 3]> {
    let blocks = &rine_data::get().blocks;
    for _ in 0..5 {
        let x = origin.x + rng.next_int(33) - 16;
        let z = origin.z + rng.next_int(33) - 16;
        if !w.is_loaded(x, z) {
            continue;
        }
        let y_hi = (origin.y + 8).min(dim.max_y() - 3);
        let y_lo = (origin.y - 8).max(dim.min_y() + 1);
        for y in (y_lo..=y_hi).rev() {
            let below = w.get_block(x, y - 1, z);
            if !super::data::sturdy(below, super::data::UP) {
                continue;
            }
            if blocks.block_of(below).name.ends_with("_leaves") {
                continue;
            }
            let s0 = w.get_block(x, y, z);
            let s1 = w.get_block(x, y + 1, z);
            let s2 = w.get_block(x, y + 2, z);
            if blocks.has(s0, rine_data::blocks::flag::NO_COLLISION)
                && blocks.has(s1, rine_data::blocks::flag::NO_COLLISION)
                && blocks.has(s2, rine_data::blocks::flag::NO_COLLISION)
            {
                return Some([x as f64 + 0.5, y as f64, z as f64 + 0.5]);
            }
        }
    }
    None
}

/// Vanilla `CreakingHeartBlockEntity.creakingHurt`: triggers emitter feedback and spreads
/// 2..=3 `resin_clump` blocks onto nearby `#pale_oak_logs`.
pub fn on_creaking_hurt(g: &mut Game, dim: rine_world::DimensionId, heart_pos: BlockPos) {
    use crate::game::blocks::creaking_heart::{self, HeartState};
    use crate::game::blocks::{sculk, Rng};
    let Some(hr) = g.blocks.creaking_hearts.get(dim, heart_pos) else { return };
    if hr.creaking_eid.is_none() || hr.emitter > 0 {
        return;
    }
    let st = g.dim_world(dim).get_block(heart_pos.x, heart_pos.y, heart_pos.z);
    if creaking_heart::heart_state(st) == Some(HeartState::Awake) {
        let mut rng = Rng::derive(g.blocks.seed ^ g.tick, heart_pos.x as i64, heart_pos.z as i64);
        let clumps = 2 + rng.next_int(2);
        for _ in 0..clumps {
            let mut placed: Option<(BlockPos, u16)> = None;
            let res = creaking_heart::spread_resin(
                |q| g.dim_world(dim).get_block(q.x, q.y, q.z),
                |np, nst| { placed = Some((np, nst)); },
                heart_pos,
                &mut rng,
            );
            if let (Some(bp), Some((_, nst))) = (res, placed) {
                g.dim_world_mut(dim).set_block(bp, nst);
                let at = [bp.x as f64 + 0.5, bp.y as f64 + 0.5, bp.z as f64 + 0.5];
                track::sound_near_dim(g, dim, creaking_heart::SOUND_RESIN_PLACE, engine::CAT_BLOCKS, at, 1.0, 1.0, None);
                sculk::emit_block_event(g, dim, sculk::GameEvent::BlockPlace, bp, sculk::EventContext::from_block(st));
            }
        }
    }
    if let Some(hr) = g.blocks.creaking_hearts.get_mut(dim, heart_pos) {
        hr.emitter = 100;
    }
}

/// Vanilla `BeehiveBlockEntity.addOccupant`: stores a bee inside the hive if space permits.
pub fn beehive_add_occupant(
    g: &mut Game,
    dim: rine_world::DimensionId,
    pos: BlockPos,
    occupant: crate::game::blocks::beehive::BeeOccupant,
) -> bool {
    use crate::game::blocks::{beehive, sculk};
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    if !beehive::is_beehive(st) {
        return false;
    }
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let b_id = rine_data::get().blocks.state(st).block as u32;
    let Some(type_id) = blockent::type_of_block(b_id) else { return false };
    let mut data = g
        .dim_world(dim)
        .chunks
        .get(&cp)
        .and_then(|sc| blockent::find(&sc.chunk, pos))
        .map(|be| beehive::BeehiveData::from_nbt(be.nbt.as_ref()))
        .unwrap_or_default();
    if data.is_full() {
        return false;
    }
    data.bees.push(occupant);
    let mut nbt = rine_protocol::nbt::Tag::compound();
    data.write_nbt(&mut nbt);
    if let Some(sc) = g.dim_world_mut(dim).chunks.get_mut(&cp) {
        blockent::upsert_be(&mut sc.chunk, pos, type_id, Some(nbt));
    }
    g.blocks.beehives.track(dim, pos);
    let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
    track::sound_near_dim(g, dim, beehive::SOUND_ENTER, engine::CAT_BLOCKS, at, 1.0, 1.0, None);
    sculk::emit_block_event(g, dim, sculk::GameEvent::BlockChange, pos, sculk::EventContext::from_block(st));
    true
}

fn apply_bee_occupant_nbt(
    e: &mut entity::Ent,
    meta: &mut crate::game::cmd::EntMeta,
    dim: DimensionId,
    spawn_pos: [f64; 3],
    occ: &crate::game::blocks::beehive::BeeOccupant,
    delivered_nectar: bool,
) {
    if matches!(&occ.entity_data, rine_protocol::nbt::Tag::Compound(f) if !f.is_empty()) {
        crate::game::entity_data::load(e, meta, &occ.entity_data);
        e.pos = spawn_pos;
        e.sent_pos = spawn_pos;
        e.vel = [0.0; 3];
        e.dim = dim;
        e.removed = false;
        if let entity::Kind::Mob(m) = &mut e.kind {
            if m.baby_age < 0 {
                m.baby_age = (m.baby_age + occ.ticks_in_hive).min(0);
                m.is_baby = m.baby_age < 0;
                m.sent_is_baby = m.is_baby;
            }
        }
        if delivered_nectar {
            if let Some(extra) = meta.extra.as_mut() {
                blockent::put(extra, "HasNectar", rine_protocol::nbt::Tag::Byte(0));
            }
        }
        e.spawn_meta = crate::game::entity_data::meta_frame(e, meta);
    }
}

/// Vanilla `BeehiveBlockEntity.serverTick`: ticks occupant timers, releases ready bees
/// (or emergency release if fire is nearby), and increments `honey_level` on nectar delivery.
pub(super) fn tick_beehives(g: &mut Game) {
    use crate::game::blocks::{beehive, sculk, Rng};
    if g.blocks.beehives.is_empty() { return; }
    let keys = g.blocks.beehives.keys();
    let day_time = g.day_time;
    let raining = g.cs.world.weather.raining;
    let bee_ty = rine_data::get().entities.id("minecraft:bee").map(|v| v as u16);
    let mut to_remove = Vec::new();
    for (dim, pos) in keys {
        if !be_ticking(g.dim_world(dim), pos) { continue; }
        let mut st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
        if !beehive::is_beehive(st) { to_remove.push((dim, pos)); continue; }
        let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        let Some(mut data) = g.dim_world(dim).chunks.get(&cp).and_then(|sc| blockent::find(&sc.chunk, pos)).map(|be| beehive::BeehiveData::from_nbt(be.nbt.as_ref())) else { continue };
        if data.bees.is_empty() { continue; }
        let emergency = beehive::is_fire_nearby(|q| g.dim_world(dim).get_block(q.x, q.y, q.z), pos);
        let stay_in = beehive::bees_stay_in_hive(dim, day_time, raining);
        let mut rng = Rng::derive(g.blocks.seed ^ g.tick, pos.x as i64, ((pos.y as i64) << 32) ^ pos.z as i64);
        let mut released_any = false;
        let mut i = 0usize;
        while i < data.bees.len() {
            data.bees[i].ticks_in_hive += 1;
            let ready = emergency || data.bees[i].ticks_in_hive > data.bees[i].min_ticks_in_hive;
            if ready && (emergency || !stay_in) {
                let (spawn_pos, blocked) = beehive::release_pos(|q| g.dim_world(dim).get_block(q.x, q.y, q.z), pos, st);
                if !blocked || emergency {
                    let occ = data.bees.remove(i);
                    let had_nectar = occ.has_nectar();
                    if let Some(ty) = bee_ty {
                        let beid = entity::spawn_mob_in(g, dim, ty, spawn_pos);
                        if let Some(idx) = g.entities.slot_of(beid) {
                            let meta = g.ent_meta.entry(beid).or_default();
                            apply_bee_occupant_nbt(&mut g.entities.list[idx], meta, dim, spawn_pos, &occ, had_nectar && !emergency);
                        }
                    }
                    if had_nectar && !emergency {
                        let cur_lvl = beehive::honey_level(st);
                        if cur_lvl < beehive::MAX_HONEY_LEVEL {
                            let inc = if rng.next_int(100) == 0 { 2 } else { 1 };
                            st = beehive::with_honey_level(st, (cur_lvl + inc).min(beehive::MAX_HONEY_LEVEL));
                            g.dim_world_mut(dim).set_block(pos, st);
                            super::container_changed(g.dim_world_mut(dim), pos);
                        }
                    }
                    let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
                    track::sound_near_dim(g, dim, beehive::SOUND_EXIT, engine::CAT_BLOCKS, at, 1.0, 1.0, None);
                    sculk::emit_block_event(g, dim, sculk::GameEvent::BlockChange, pos, sculk::EventContext::from_block(st));
                    released_any = true;
                    continue;
                }
            }
            i += 1;
        }
        let b_id = rine_data::get().blocks.state(st).block as u32;
        if let (Some(type_id), Some(sc)) = (blockent::type_of_block(b_id), g.dim_world_mut(dim).chunks.get_mut(&cp)) {
            let mut nbt = rine_protocol::nbt::Tag::compound();
            data.write_nbt(&mut nbt);
            blockent::upsert_be(&mut sc.chunk, pos, type_id, Some(nbt));
        }
        if !released_any && !data.bees.is_empty() && rng.next_float() < 0.005 {
            track::sound_near_dim(g, dim, beehive::SOUND_WORK, engine::CAT_BLOCKS, [pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5], 1.0, 1.0, None);
        }
    }
    for (dim, pos) in to_remove { g.blocks.beehives.remove(dim, pos); }
}

/// Releases all bees from a beehive in emergency mode (preserving occupant NBT) and angers them when not sedated.
pub fn beehive_emergency_release(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos, st: u16, provoker_slot: Option<usize>, sedated: bool) -> usize {
    use crate::game::blocks::beehive;
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let Some(mut data) = g.dim_world(dim).chunks.get(&cp).and_then(|sc| blockent::find(&sc.chunk, pos)).map(|be| beehive::BeehiveData::from_nbt(be.nbt.as_ref())) else { return 0 };
    if data.bees.is_empty() { return 0; }
    let occupants = std::mem::take(&mut data.bees);
    let count = occupants.len();
    let b_id = rine_data::get().blocks.state(st).block as u32;
    if let (Some(type_id), Some(sc)) = (blockent::type_of_block(b_id), g.dim_world_mut(dim).chunks.get_mut(&cp)) {
        let mut nbt = rine_protocol::nbt::Tag::compound();
        data.write_nbt(&mut nbt);
        blockent::upsert_be(&mut sc.chunk, pos, type_id, Some(nbt));
    }
    let bee_ty = rine_data::get().entities.id("minecraft:bee").map(|v| v as u16);
    let (spawn_pos, _) = beehive::release_pos(|q| g.dim_world(dim).get_block(q.x, q.y, q.z), pos, st);
    for occ in &occupants {
        if let Some(ty) = bee_ty {
            let beid = entity::spawn_mob_in(g, dim, ty, spawn_pos);
            if let Some(idx) = g.entities.slot_of(beid) {
                let meta = g.ent_meta.entry(beid).or_default();
                apply_bee_occupant_nbt(&mut g.entities.list[idx], meta, dim, spawn_pos, occ, false);
                if !sedated {
                    if let (Some(pslot), entity::Kind::Mob(m)) = (provoker_slot, &mut g.entities.list[idx].kind) {
                        m.target = Some(entity::ai::sense::MobTarget::Player(pslot));
                    }
                }
            }
        }
    }
    if count > 0 {
        track::sound_near_dim(g, dim, beehive::SOUND_EXIT, engine::CAT_BLOCKS, [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5], 1.0, 1.0, None);
    }
    count
}

/// Vanilla `BeehiveBlock.playerDestroy`: when broken without Silk Touch, releases stored bees
/// and angers released + nearby bees at the breaker unless sedated or Creative/Spectator.
pub fn on_beehive_broken(g: &mut Game, dim: DimensionId, pos: BlockPos, silk_touch: bool, breaker_slot: Option<usize>) -> usize {
    use crate::game::blocks::beehive;
    g.blocks.beehives.remove(dim, pos);
    if silk_touch { return 0; }
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let sedated = beehive::is_sedated(|q| g.dim_world(dim).get_block(q.x, q.y, q.z), pos);
    let provoker = breaker_slot.filter(|&s| g.player(s).is_some_and(|p| p.gamemode != 1 && p.gamemode != 3));
    let released = beehive_emergency_release(g, dim, pos, st, provoker, sedated);
    if !sedated {
        if let (Some(pslot), Some(bee_ty)) = (provoker, rine_data::get().entities.id("minecraft:bee").map(|v| v as u16)) {
            let (cx, cy, cz) = (pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5);
            for e in &mut g.entities.list {
                if !e.removed && e.dim == dim && e.ty == bee_ty && (e.pos[0] - cx).abs() <= 8.0 && (e.pos[1] - cy).abs() <= 6.0 && (e.pos[2] - cz).abs() <= 8.0 {
                    if let entity::Kind::Mob(m) = &mut e.kind {
                        if !m.dead { m.target = Some(entity::ai::sense::MobTarget::Player(pslot)); }
                    }
                }
            }
        }
    }
    released
}

/// Vanilla `BeehiveBlock.useItemOn`: shears (3 honeycombs) or glass bottle (honey bottle) at `honey_level == 5`,
/// respecting campfire sedation (`isSmokeyPos`) and angering bees when harvested without smoke.
pub(super) fn interact_beehive(
    g: &mut Game,
    slot: usize,
    dim: rine_world::DimensionId,
    pos: BlockPos,
    st: u16,
    ctx: &crate::game::blocks::UseCtx,
) -> crate::game::blocks::Res {
    use crate::game::blocks::{beehive, sculk, ItemOp, Res, UseOut};
    if beehive::honey_level(st) < beehive::MAX_HONEY_LEVEL {
        return Res::Pass;
    }
    let is_shears = beehive::is_shears(ctx.item);
    let is_bottle = beehive::is_glass_bottle(ctx.item);
    if !is_shears && !is_bottle {
        return Res::Pass;
    }
    let sedated = beehive::is_sedated(|q| g.dim_world(dim).get_block(q.x, q.y, q.z), pos);
    let pslot = g.player(slot).filter(|p| p.gamemode != 1 && p.gamemode != 3).map(|_| slot);
    let reset = beehive::with_honey_level(st, 0);
    g.dim_world_mut(dim).set_block(pos, reset);
    super::container_changed(g.dim_world_mut(dim), pos);
    if !sedated {
        beehive_emergency_release(g, dim, pos, reset, pslot, false);
    }
    let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
    if is_shears {
        track::sound_near_dim(g, dim, beehive::SOUND_SHEAR, engine::CAT_BLOCKS, at, 1.0, 1.0, None);
        let hc = beehive::honeycomb_item();
        if hc != 0 {
            let (dp, vel) = crate::item_drops::pop_resource_pos_vel(pos);
            entity::spawn_item_in(g, dim, dp, vel, Stack::new(hc, 3), 10);
        }
        let ev_ctx = sculk::EventContext::from_player(g, slot, Some(reset));
        sculk::emit_block_event(g, dim, sculk::GameEvent::Shear, pos, ev_ctx);
        Res::Done(UseOut { item: ItemOp::Damage(1), ..UseOut::default() })
    } else {
        track::sound_near_dim(g, dim, beehive::SOUND_BOTTLE_FILL, engine::CAT_BLOCKS, at, 1.0, 1.0, None);
        let ev_ctx = sculk::EventContext::from_player(g, slot, Some(reset));
        sculk::emit_block_event(g, dim, sculk::GameEvent::FluidPickup, pos, ev_ctx);
        Res::Done(UseOut { item: ItemOp::Fill(beehive::honey_bottle_item()), ..UseOut::default() })
    }
}

#[inline]
fn is_piston_ignored(e: &entity::Ent) -> bool {
    use entity::ai::misc_ent::UtilityKind;
    static IMMUNE_MOBS: std::sync::OnceLock<(u16, u16)> = std::sync::OnceLock::new();
    match &e.kind {
        entity::Kind::AreaEffectCloud(_) => true,
        entity::Kind::Utility(u) => matches!(
            u,
            UtilityKind::Display(_) | UtilityKind::Interaction(_) | UtilityKind::DisplayOrMarker
                | UtilityKind::LightningBolt { .. } | UtilityKind::OminousItemSpawner { .. }
        ) || matches!(u, UtilityKind::ArmorStand(s) if s.is_marker()),
        entity::Kind::Mob(_) => {
            let &(shulker, dragon) = IMMUNE_MOBS.get_or_init(|| {
                let ents = &rine_data::get().entities;
                (ents.id("minecraft:shulker").map_or(u16::MAX, |v| v as u16), ents.id("minecraft:ender_dragon").map_or(u16::MAX, |v| v as u16))
            });
            e.ty == shulker || e.ty == dragon
        }
        _ => false,
    }
}

fn clamp_piston_move(
    w: &crate::game::world::World,
    dim: DimensionId,
    exclude: BlockPos,
    emin: [f64; 3],
    emax: [f64; 3],
    movement: u8,
    mut d: f64,
) -> f64 {
    use super::data::{DOWN, EAST, SOUTH, UP, WEST};
    if d <= 0.0 { return 0.0; }
    let (ax, pos_dir) = match movement { EAST => (0, true), WEST => (0, false), UP => (1, true), DOWN => (1, false), SOUTH => (2, true), _ => (2, false) };
    let (mut qmin, mut qmax) = (emin, emax);
    if pos_dir { qmax[ax] += d; } else { qmin[ax] -= d; }
    let x0 = qmin[0].floor() as i32;
    let x1 = qmax[0].floor() as i32;
    let y0 = ((qmin[1] - 0.5).floor() as i32).max(dim.min_y());
    let y1 = (qmax[1].floor() as i32).min(dim.max_y());
    let z0 = qmin[2].floor() as i32;
    let z1 = qmax[2].floor() as i32;
    let blocks = &rine_data::get().blocks;
    let (p1, p2) = match ax { 0 => (1, 2), 1 => (0, 2), _ => (0, 1) };
    for bx in x0..=x1 {
        for bz in z0..=z1 {
            for by in y0..=y1 {
                if bx == exclude.x && by == exclude.y && bz == exclude.z { continue; }
                let st = w.get_block(bx, by, bz);
                if blocks.has(st, rine_data::blocks::flag::NO_COLLISION) { continue; }
                for b in &blocks.shapes[blocks.states[st as usize].shape as usize] {
                    let bmin = [bx as f64 + b[0] as f64, by as f64 + b[1] as f64, bz as f64 + b[2] as f64];
                    let bmax = [bx as f64 + b[3] as f64, by as f64 + b[4] as f64, bz as f64 + b[5] as f64];
                    if bmin[p1] < emax[p1] - 1e-7 && bmax[p1] > emin[p1] + 1e-7 && bmin[p2] < emax[p2] - 1e-7 && bmax[p2] > emin[p2] + 1e-7 {
                        let gap = if pos_dir && bmin[ax] >= emax[ax] - 1e-7 {
                            (bmin[ax] - emax[ax]).max(0.0)
                        } else if !pos_dir && bmax[ax] <= emin[ax] + 1e-7 {
                            (emin[ax] - bmax[ax]).max(0.0)
                        } else {
                            continue;
                        };
                        if gap < d { d = gap; if d <= 0.0 { return 0.0; } }
                    }
                }
            }
        }
    }
    d.max(0.0)
}

/// Vanilla `PistonMovingBlockEntity.moveCollidedEntities` + `moveStuckEntities`:
/// uses actual block collision shape + player pose/scale, respects `PushReaction::Ignore`,
/// and clamps movement against solid world walls.
#[allow(clippy::too_many_arguments)]
pub(super) fn piston_push_entities(
    g: &mut Game,
    dim: rine_world::DimensionId,
    pos: BlockPos,
    moved_state: u16,
    dir: u8,
    extending: bool,
    old_progress: f32,
    new_progress: f32,
) {
    use super::data::{opposite, step, DOWN, EAST, NORTH, SOUTH, UP, WEST};
    let delta_progress = (new_progress - old_progress) as f64;
    if delta_progress <= 0.0 { return; }
    let blocks = &rine_data::get().blocks;
    if blocks.has(moved_state, rine_data::blocks::flag::NO_COLLISION) { return; }
    let shape = &blocks.shapes[blocks.states[moved_state as usize].shape as usize];
    if shape.is_empty() { return; }
    let bname = blocks.block_of(moved_state).name.as_str();
    let cause_bounce = bname == "minecraft:slime_block";
    let is_honey = bname == "minecraft:honey_block";
    let movement = if extending { dir } else { opposite(dir) };
    let (dx, dy, dz) = step(dir);
    let (mx, my, mz) = step(movement);
    let ext_prog = if extending { old_progress - 1.0 } else { 1.0 - old_progress } as f64;
    let off = [pos.x as f64 + ext_prog * dx as f64, pos.y as f64 + ext_prog * dy as f64, pos.z as f64 + ext_prog * dz as f64];

    // Overall shape bounds for honey sticky top and quick broadphase.
    let (mut smin, mut smax) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for b in shape {
        for a in 0..3 { smin[a] = smin[a].min(off[a] + b[a] as f64); smax[a] = smax[a].max(off[a] + b[a + 3] as f64); }
    }
    let sticky_min = [smin[0], smax[1] - 0.05, smin[2]];
    let sticky_max = [smax[0], smax[1] + 0.500001, smax[2]];

    let aabb_intersects = |a0: [f64; 3], a1: [f64; 3], b0: [f64; 3], b1: [f64; 3]| -> bool {
        a0[0] < b1[0] && a1[0] > b0[0] && a0[1] < b1[1] && a1[1] > b0[1] && a0[2] < b1[2] && a1[2] > b0[2]
    };
    let shape_pen = |emin: [f64; 3], emax: [f64; 3]| -> Option<f64> {
        let mut hit = false;
        let mut best = 0.0f64;
        for b in shape {
            let cmin = [off[0] + b[0] as f64, off[1] + b[1] as f64, off[2] + b[2] as f64];
            let cmax = [off[0] + b[3] as f64, off[1] + b[4] as f64, off[2] + b[5] as f64];
            let (mut umin, mut umax) = (cmin, cmax);
            match movement {
                EAST => umax[0] += delta_progress,
                WEST => umin[0] -= delta_progress,
                UP => umax[1] += delta_progress,
                DOWN => umin[1] -= delta_progress,
                SOUTH => umax[2] += delta_progress,
                NORTH => umin[2] -= delta_progress,
                _ => {}
            }
            if aabb_intersects(umin, umax, emin, emax) {
                hit = true;
                let pen = match movement {
                    EAST => umax[0] - emin[0],
                    WEST => emax[0] - umin[0],
                    UP => umax[1] - emin[1],
                    DOWN => emax[1] - umin[1],
                    SOUTH => umax[2] - emin[2],
                    NORTH => emax[2] - umin[2],
                    _ => 0.0,
                };
                if pen > best { best = pen; }
            }
        }
        hit.then_some(best)
    };

    // Players (actual pose height & scale + solid-wall clamping)
    for i in 0..g.players.len() {
        let Some((emin, emax, on_ground, ppos)) = g.players[i].as_ref().and_then(|p| {
            if p.dim != dim || p.dead || p.gamemode == 3 { return None; }
            let sc = p.scale.clamp(0.0625, 16.0);
            let hw = 0.3 * sc;
            let h = crate::game::player::pose_height(p.pose) * sc;
            Some(([p.pos[0] - hw, p.pos[1], p.pos[2] - hw], [p.pos[0] + hw, p.pos[1] + h, p.pos[2] + hw], p.on_ground, p.pos))
        }) else { continue };
        if let Some(pen) = shape_pen(emin, emax) {
            let d = if pen > 0.0 { clamp_piston_move(g.dim_world(dim), dim, pos, emin, emax, movement, pen.min(delta_progress) + 0.01) } else { 0.0 };
            if let Some(p) = g.players[i].as_mut() {
                if cause_bounce {
                    match movement { EAST | WEST => p.vel[0] = mx as f64, UP | DOWN => p.vel[1] = my as f64, SOUTH | NORTH => p.vel[2] = mz as f64, _ => {} }
                    p.send(crate::out::entity_motion(p.eid, p.vel[0], p.vel[1], p.vel[2]));
                }
                if d > 0.0 { p.pos[0] += d * mx as f64; p.pos[1] += d * my as f64; p.pos[2] += d * mz as f64; }
            }
        } else if is_honey && my == 0 && on_ground && aabb_intersects(sticky_min, sticky_max, emin, emax)
            && ppos[0] >= sticky_min[0] && ppos[0] <= sticky_max[0] && ppos[2] >= sticky_min[2] && ppos[2] <= sticky_max[2]
        {
            let d = clamp_piston_move(g.dim_world(dim), dim, pos, emin, emax, movement, delta_progress);
            if d > 0.0 {
                if let Some(p) = g.players[i].as_mut() { p.pos[0] += d * mx as f64; p.pos[2] += d * mz as f64; }
            }
        }
    }

    // Mobs, items, minecarts, etc. (respect PushReaction::Ignore + solid-wall clamping)
    for i in 0..g.entities.list.len() {
        let (emin, emax, on_ground, epos) = {
            let e = &g.entities.list[i];
            if e.removed || e.dim != dim || is_piston_ignored(e) { continue; }
            let (w, h) = e.size();
            let hw = w * 0.5;
            ([e.pos[0] - hw, e.pos[1], e.pos[2] - hw], [e.pos[0] + hw, e.pos[1] + h, e.pos[2] + hw], e.on_ground, e.pos)
        };
        if let Some(pen) = shape_pen(emin, emax) {
            let d = if pen > 0.0 { clamp_piston_move(g.dim_world(dim), dim, pos, emin, emax, movement, pen.min(delta_progress) + 0.01) } else { 0.0 };
            let e = &mut g.entities.list[i];
            if cause_bounce {
                match movement { EAST | WEST => e.vel[0] = mx as f64, UP | DOWN => e.vel[1] = my as f64, SOUTH | NORTH => e.vel[2] = mz as f64, _ => {} }
            }
            if d > 0.0 { e.pos[0] += d * mx as f64; e.pos[1] += d * my as f64; e.pos[2] += d * mz as f64; }
        } else if is_honey && my == 0 && on_ground && aabb_intersects(sticky_min, sticky_max, emin, emax)
            && epos[0] >= sticky_min[0] && epos[0] <= sticky_max[0] && epos[2] >= sticky_min[2] && epos[2] <= sticky_max[2]
        {
            let d = clamp_piston_move(g.dim_world(dim), dim, pos, emin, emax, movement, delta_progress);
            if d > 0.0 { let e = &mut g.entities.list[i]; e.pos[0] += d * mx as f64; e.pos[2] += d * mz as f64; }
        }
    }
}

struct LiveSpreaderLevel<'a> {
    g: &'a mut Game,
    dim: DimensionId,
}

impl crate::game::blocks::sculk_catalyst::SpreaderLevel for LiveSpreaderLevel<'_> {
    fn get_block(&self, pos: BlockPos) -> u16 {
        self.g.dim_world(self.dim).get_block(pos.x, pos.y, pos.z)
    }
    fn is_loaded(&self, pos: BlockPos) -> bool {
        self.g.dim_world(self.dim).is_loaded(pos.x, pos.z)
    }
    fn set_block(&mut self, pos: BlockPos, state: u16) {
        self.g.dim_world_mut(self.dim).set_block(pos, state);
    }
    fn play_sound(&mut self, pos: BlockPos, sound: &'static str) {
        let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
        track::sound_near_dim(self.g, self.dim, sound, engine::CAT_BLOCKS, at, 1.0, 1.0, None);
    }
    fn level_event(&mut self, event: i32, pos: BlockPos, data: i32) {
        let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        let pkt = out::frame(out::level_event(event, pos, data));
        self.g.send_chunk_viewers_dim(self.dim, cp, &pkt);
    }
}

/// Vanilla `SculkCatalystBlockEntity.serverTick`: advances all active `SculkSpreader` cursors
/// and persists updated cursor lists into chunk block entities. Zero cost when idle.
pub(super) fn tick_sculk_catalysts(g: &mut Game) {
    use crate::game::blocks::sculk_catalyst;
    if g.blocks.sculk_catalysts.is_empty() { return; }
    let active = g.blocks.sculk_catalysts.active_positions();
    if active.is_empty() { return; }
    let mut rng = crate::game::blocks::Rng::new(g.blocks.seed ^ g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    for (dim, pos) in active {
        let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        if !be_ticking(g.dim_world(dim), pos) { continue; }
        let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
        if !sculk_catalyst::is_sculk_catalyst(st) { g.blocks.sculk_catalysts.unregister(dim, pos); continue; }
        let Some(mut spreader) = g.blocks.sculk_catalysts.get(dim, pos).cloned() else { continue };
        { let mut lvl = LiveSpreaderLevel { g, dim }; spreader.update_cursors(&mut lvl, pos, &mut rng, true); }
        let mut nbt = g.dim_world(dim).chunks.get(&cp).and_then(|s| blockent::find(&s.chunk, pos)).and_then(|be| be.nbt.clone()).unwrap_or_else(rine_protocol::nbt::Tag::compound);
        spreader.save_nbt(&mut nbt);
        if let Some(tid) = blockent::type_of_block(block(st) as u32) {
            if let Some(ch) = g.dim_world_mut(dim).chunk_mut(cp) { blockent::upsert_be(ch, pos, tid, Some(nbt)); }
        }
        if let Some(slot) = g.blocks.sculk_catalysts.get_mut(dim, pos) { *slot = spreader; }
    }
}

/// Vanilla `SculkCatalystBlockEntity.CatalystListener.handleGameEvent(ENTITY_DIE)`:
/// consumes XP from a dying entity within 8 blocks of the nearest catalyst, adds `SculkSpreader`
/// cursors, blooms the catalyst (8-tick pulse + `sculk_soul` particles + bloom sound), and
/// awards `minecraft:kill_mob_near_sculk_catalyst` to `killer_slot`. Returns `true` if consumed.
pub fn on_entity_die_near_catalyst(
    g: &mut Game,
    dim: DimensionId,
    death_pos: [f64; 3],
    xp: i32,
    killer_slot: Option<usize>,
    victim_ty: Option<u16>,
) -> bool {
    use crate::game::blocks::sculk_catalyst;
    if g.blocks.sculk_catalysts.is_empty() {
        return false;
    }
    let Some(cat_pos) = g.blocks.sculk_catalysts.find_nearest(dim, death_pos) else {
        return false;
    };
    let st = g.dim_world(dim).get_block(cat_pos.x, cat_pos.y, cat_pos.z);
    if !sculk_catalyst::is_sculk_catalyst(st) {
        g.blocks.sculk_catalysts.unregister(dim, cat_pos);
        return false;
    }
    if xp > 0 {
        g.blocks.sculk_catalysts.add_charge(dim, cat_pos, death_pos, xp);
        if let (Some(slot), Some(ty)) = (killer_slot, victim_ty) {
            let ctx = crate::advancements::predicates::KillCtx { entity_ty: ty, ..Default::default() };
            let done = g.players.get_mut(slot).and_then(|o| o.as_mut()).map(|p| {
                p.advancements.on_kill_mob_near_sculk_catalyst(&ctx)
            });
            if let Some(done) = done {
                if !done.is_empty() {
                    g.finish_advancements(slot, done, true);
                }
            }
        }
    }
    // Bloom: set `bloom=true`, schedule 8-tick reset, particles, sound.
    super::with_engine_dim(g, dim, None, |rs, l| {
        let cur = engine::Lvl::get(l, cat_pos);
        if sculk_catalyst::is_sculk_catalyst(cur) {
            let next = sculk_catalyst::with_bloom(cur, true);
            engine::set_block(rs, l, cat_pos, next, engine::fl::ALL, engine::UPDATE_LIMIT);
            engine::schedule(rs, l, cat_pos, block(next), sculk_catalyst::PULSE_TICKS, engine::prio::NORMAL);
        }
    });
    let cp = ChunkPos::new(cat_pos.x >> 4, cat_pos.z >> 4);
    if let Some(pid) = rine_data::get().registries.find("minecraft:particle_type").and_then(|r| r.id("minecraft:sculk_soul")) {
        let pkt = out::frame(out::level_particles(
            pid,
            false,
            [cat_pos.x as f64 + 0.5, cat_pos.y as f64 + 1.15, cat_pos.z as f64 + 0.5],
            [0.2, 0.0, 0.2],
            0.0,
            2,
        ));
        g.send_chunk_viewers_dim(dim, cp, &pkt);
    }
    let mut rng = crate::game::blocks::Rng::new(g.blocks.seed ^ g.tick);
    let pitch = 0.6 + (rng.next_int(1000) as f32 / 1000.0) * 0.4;
    let at = [cat_pos.x as f64 + 0.5, cat_pos.y as f64 + 0.5, cat_pos.z as f64 + 0.5];
    track::sound_near_dim(g, dim, sculk_catalyst::SOUND_CATALYST_BLOOM, engine::CAT_BLOCKS, at, 2.0, pitch, None);
    true
}

// ------------------------------------------------------------------ TestBlock & TestInstanceBlock (26.3)

fn read_test_block(g: &Game, dim: DimensionId, pos: BlockPos) -> Option<(u16, crate::game::blocks::test_block::TestBlockData)> {
    use crate::game::blocks::test_block;
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let fallback = test_block::mode_of_state(st)?;
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let nbt = g.dim_world(dim).chunks.get(&cp).and_then(|s| blockent::find(&s.chunk, pos)).and_then(|be| be.nbt.as_ref());
    Some((st, test_block::TestBlockData::from_nbt(nbt, fallback)))
}

fn write_test_block(g: &mut Game, dim: DimensionId, pos: BlockPos, data: &crate::game::blocks::test_block::TestBlockData) {
    let st = data.mode().state_id();
    if g.dim_world(dim).get_block(pos.x, pos.y, pos.z) != st { g.dim_world_mut(dim).set_block(pos, st); }
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let nbt = data.to_nbt();
    if let Some(tid) = blockent::type_of_block(block(st) as u32) {
        if let Some(ch) = g.dim_world_mut(dim).chunk_mut(cp) { blockent::upsert_be(ch, pos, tid, Some(nbt.clone())); }
        let pkt = out::frame(out::block_entity_data(pos, tid, &nbt));
        g.send_chunk_viewers_dim(dim, cp, &pkt);
    }
}

/// `TestBlock.ownSignal`: 15 when `mode == start` and `powered == true`.
pub(super) fn test_block_signal(g: &Game, dim: DimensionId, pos: BlockPos) -> u8 {
    read_test_block(g, dim, pos).map_or(0, |(_, d)| d.own_signal())
}

/// `TestBlock.neighborChanged`: non-START modes trigger on rising redstone edge.
pub(super) fn test_block_neighbor_changed(g: &mut Game, dim: DimensionId, pos: BlockPos, has_signal: bool) {
    use crate::game::blocks::test_block::TestBlockMode;
    let Some((_, mut data)) = read_test_block(g, dim, pos) else { return };
    if data.mode() == TestBlockMode::Start { return; }
    if has_signal && !data.is_powered() {
        data.set_powered(true);
        let mode_str = data.mode().as_str();
        if let Some(msg) = data.trigger().1 { tracing::info!("Test {} (at {}, {}, {}): {}", mode_str, pos.x, pos.y, pos.z, msg); }
        write_test_block(g, dim, pos, &data);
    } else if !has_signal && data.is_powered() {
        data.set_powered(false);
        write_test_block(g, dim, pos, &data);
    }
}

/// `TestBlock.tick` (`TestBlockEntity.reset`). Returns `true` if neighbors must update.
pub(super) fn test_block_tick(g: &mut Game, dim: DimensionId, pos: BlockPos) -> bool {
    let Some((_, mut data)) = read_test_block(g, dim, pos) else { return false };
    let notify = data.reset();
    write_test_block(g, dim, pos, &data);
    notify
}

/// `TestBlockEntity.trigger()` invoked by GameTest or `/test`.
pub fn trigger_test_block(g: &mut Game, dim: DimensionId, pos: BlockPos) -> bool {
    let Some((st, mut data)) = read_test_block(g, dim, pos) else { return false };
    let mode_str = data.mode().as_str();
    let (pulse, log_msg) = data.trigger();
    if let Some(msg) = log_msg { tracing::info!("Test {} (at {}, {}, {}): {}", mode_str, pos.x, pos.y, pos.z, msg); }
    write_test_block(g, dim, pos, &data);
    if pulse {
        super::with_engine_dim(g, dim, None, |rs, l| {
            engine::update_neighbors_at(rs, l, pos, block(st));
            engine::schedule(rs, l, pos, block(st), 1, engine::prio::NORMAL);
        });
    }
    true
}

/// `TestBlockEntity.reset()` invoked by GameTest or `/test`.
pub fn reset_test_block(g: &mut Game, dim: DimensionId, pos: BlockPos) -> bool {
    let Some((st, mut data)) = read_test_block(g, dim, pos) else { return false };
    let notify = data.reset();
    write_test_block(g, dim, pos, &data);
    if notify { super::with_engine_dim(g, dim, None, |rs, l| engine::update_neighbors_at(rs, l, pos, block(st))); }
    true
}

/// Vanilla `ServerGamePacketListenerImpl.handleSetTestBlock` (`S_SET_TEST_BLOCK = 61`).
pub fn handle_set_test_block(g: &mut Game, slot: usize, payload: &[u8]) {
    use crate::game::blocks::test_block::SetTestBlockPacket;
    let Some((dim, is_op)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.dim, p.gamemode == 1 && g.op_level_of(&p.name) >= 2)) else { return };
    if !is_op { return; }
    let Some(pkt) = SetTestBlockPacket::decode(payload) else { return };
    if !g.dim_world(dim).is_loaded(pkt.pos.x, pkt.pos.z) { return; }
    let Some((_, mut data)) = read_test_block(g, dim, pkt.pos) else { return };
    data.set_mode(pkt.mode);
    data.set_message(pkt.message);
    write_test_block(g, dim, pkt.pos, &data);
}

/// Runs a `TestInstanceBlockEntity` at `(dim, pos)`: triggers all `START` test blocks inside
/// its structure bounding box and evaluates any `ACCEPT`/`FAIL` test blocks after processing.
pub fn run_test_instance_block(g: &mut Game, dim: DimensionId, pos: BlockPos) -> rine_protocol::text::Text {
    use crate::game::blocks::test_block::{self, TestBlockMode, TestInstanceData, TestInstanceStatus};
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    if !test_block::is_test_instance_block(st) {
        return rine_protocol::text::Text::tr("test_instance_block.error.no_test", vec![
            rine_protocol::text::Text::plain(pos.x.to_string()),
            rine_protocol::text::Text::plain(pos.y.to_string()),
            rine_protocol::text::Text::plain(pos.z.to_string()),
        ]);
    }
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let mut data = g
        .dim_world(dim)
        .chunks
        .get(&cp)
        .and_then(|s| blockent::find(&s.chunk, pos))
        .map(|be| TestInstanceData::from_nbt(be.nbt.as_ref()))
        .unwrap_or_default();
    let Some(ref test_name) = data.test else {
        return rine_protocol::text::Text::tr("test_instance_block.error.no_test", vec![
            rine_protocol::text::Text::plain(pos.x.to_string()),
            rine_protocol::text::Text::plain(pos.y.to_string()),
            rine_protocol::text::Text::plain(pos.z.to_string()),
        ]);
    };
    let test_label = test_name.clone();
    data.status = TestInstanceStatus::Running;
    data.error_message = None;
    data.errors.clear();
    let (lo, hi) = data.structure_bounds(pos, 0);
    // Scan structure bounds (clamped to max 48^3 = vanilla structure limit) for TestBlock instances.
    let mut starts: Vec<BlockPos> = Vec::new();
    let mut all_tbs: Vec<BlockPos> = Vec::new();
    let sx = (hi.x - lo.x + 1).clamp(0, 48);
    let sy = (hi.y - lo.y + 1).clamp(0, 48);
    let sz = (hi.z - lo.z + 1).clamp(0, 48);
    for dx in 0..sx {
        for dy in 0..sy {
            for dz in 0..sz {
                let bp = BlockPos::new(lo.x + dx, lo.y + dy, lo.z + dz);
                if let Some((_, tb)) = read_test_block(g, dim, bp) {
                    all_tbs.push(bp);
                    if tb.mode() == TestBlockMode::Start {
                        starts.push(bp);
                    }
                }
            }
        }
    }
    for bp in &all_tbs {
        reset_test_block(g, dim, *bp);
    }
    for bp in &starts {
        trigger_test_block(g, dim, *bp);
    }
    super::process(g);
    let mut failed_msg: Option<String> = None;
    let mut accepted = starts.is_empty();
    for bp in &all_tbs {
        if let Some((_, tb)) = read_test_block(g, dim, *bp) {
            if tb.mode() == TestBlockMode::Fail && tb.has_triggered() {
                failed_msg = Some(if tb.message().is_empty() { "Test failed".to_string() } else { tb.message().to_string() });
            } else if tb.mode() == TestBlockMode::Accept && tb.has_triggered() {
                accepted = true;
            }
        }
    }
    let multi_tick = !starts.is_empty() && failed_msg.is_none() && !accepted;
    if multi_tick {
        // Keep running and register a multi-tick GameTest run so redstone circuits can finish across ticks.
        data.status = TestInstanceStatus::Running;
        let bpos = [pos.x, pos.y, pos.z];
        let max_ticks = g.cs.gametest.instances.get(&test_label).map_or(100, |d| d.max_ticks.max(1));
        let required = g.cs.gametest.instances.get(&test_label).map_or(true, |d| d.required);
        g.cs.gametest.instance_blocks.insert((dim, bpos), crate::game::cmd::commands::misc::gametest::TestInstanceBlockRecord {
            dim, pos: bpos, test: Some(test_label.clone()), size: [data.size.0, data.size.1, data.size.2],
            rotation: data.rotation as u8, ignore_entities: data.ignore_entities,
            status: crate::net::packets::TestInstanceStatus::Running, error_message: None,
        });
        g.cs.gametest.active_runs.retain(|r| !(r.dim == dim && r.block_pos == bpos));
        g.cs.gametest.active_runs.push(crate::game::cmd::commands::misc::gametest::ActiveTestRun {
            test_id: test_label.clone(), dim, block_pos: bpos, elapsed_ticks: 0, max_ticks, required,
        });
    } else {
        data.status = TestInstanceStatus::Finished;
        if let Some(err) = failed_msg { data.error_message = Some(err); }
    }
    let nbt = data.to_nbt();
    if let Some(tid) = blockent::type_of_block(block(st) as u32) {
        if let Some(ch) = g.dim_world_mut(dim).chunk_mut(cp) { blockent::upsert_be(ch, pos, tid, Some(nbt.clone())); }
        let pkt = out::frame(out::block_entity_data(pos, tid, &nbt));
        g.send_chunk_viewers_dim(dim, cp, &pkt);
    }
    rine_protocol::text::Text::tr("test_instance_block.starting", vec![rine_protocol::text::Text::plain(test_label)])
}

/// Vanilla `ServerGamePacketListenerImpl.handleTestInstanceBlockAction` (`S_TEST_INSTANCE_BLOCK_ACTION = 65`).
pub fn handle_test_instance_block_action(g: &mut Game, slot: usize, payload: &[u8]) {
    use crate::game::blocks::test_block::{self, TestInstanceAction, TestInstanceBlockActionPacket, TestInstanceStatus};
    let Some((dim, is_op)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.dim, p.gamemode == 1 && g.op_level_of(&p.name) >= 2)) else { return };
    if !is_op { return; }
    let Some(pkt) = TestInstanceBlockActionPacket::decode(payload) else { return };
    if !g.dim_world(dim).is_loaded(pkt.pos.x, pkt.pos.z) { return; }
    let st = g.dim_world(dim).get_block(pkt.pos.x, pkt.pos.y, pkt.pos.z);
    if !test_block::is_test_instance_block(st) { return; }
    let cp = ChunkPos::new(pkt.pos.x >> 4, pkt.pos.z >> 4);
    let mut data = pkt.data;
    if matches!(pkt.action, TestInstanceAction::Set | TestInstanceAction::Reset | TestInstanceAction::Save | TestInstanceAction::Export | TestInstanceAction::Run) {
        if pkt.action == TestInstanceAction::Reset {
            data.status = TestInstanceStatus::Cleared;
            data.error_message = None;
            data.errors.clear();
            let (lo, hi) = data.structure_bounds(pkt.pos, 0);
            for dx in 0..(hi.x - lo.x + 1).clamp(0, 48) {
                for dy in 0..(hi.y - lo.y + 1).clamp(0, 48) {
                    for dz in 0..(hi.z - lo.z + 1).clamp(0, 48) {
                        reset_test_block(g, dim, BlockPos::new(lo.x + dx, lo.y + dy, lo.z + dz));
                    }
                }
            }
        }
        let nbt = data.to_nbt();
        if let Some(tid) = blockent::type_of_block(block(st) as u32) {
            if let Some(ch) = g.dim_world_mut(dim).chunk_mut(cp) { blockent::upsert_be(ch, pkt.pos, tid, Some(nbt.clone())); }
            let b_pkt = out::frame(out::block_entity_data(pkt.pos, tid, &nbt));
            g.send_chunk_viewers_dim(dim, cp, &b_pkt);
        }
    }
    match pkt.action {
        TestInstanceAction::Init | TestInstanceAction::Query => {
            let status_txt = match &data.test {
                Some(t) => rine_protocol::text::Text::plain(t.clone()),
                None => rine_protocol::text::Text::tr("test_instance_block.invalid_test", vec![]),
            };
            let size = (data.size != (0, 0, 0)).then_some(data.size);
            if let Some(p) = g.player(slot) { p.send(test_block::encode_status_packet(&status_txt, size)); }
        }
        TestInstanceAction::Save | TestInstanceAction::Export => {
            let Some(struct_id) = data.test.as_deref() else { return };
            let (lo, hi) = data.structure_bounds(pkt.pos, 0);
            let sz = ((hi.x - lo.x + 1).clamp(1, 48), (hi.y - lo.y + 1).clamp(1, 48), (hi.z - lo.z + 1).clamp(1, 48));
            let sv_blk = rine_data::get().blocks.block("minecraft:structure_void").map_or(u16::MAX, |bi| bi.id as u16);
            let tpl = {
                let acc = crate::game::structures::LiveWorldAccess::new_in(g, dim);
                rine_worldgen::structure::template::fill_template_from_world(&acc, (lo.x, lo.y, lo.z), sz, &[sv_blk], Vec::new())
            };
            let path = crate::game::structures::template_disk_path(g.world_dir(), struct_id);
            let key = if tpl.save_file(&path).is_ok() { "structure_block.save_success" } else { "structure_block.save_failure" };
            let msg = rine_protocol::text::Text::tr(key, vec![rine_protocol::text::Text::plain(struct_id)]);
            if let Some(p) = g.player(slot) { p.send(out::system_chat(&msg, false)); }
        }
        TestInstanceAction::Run => {
            let msg = run_test_instance_block(g, dim, pkt.pos);
            if let Some(p) = g.player(slot) { p.send(out::system_chat(&msg, false)); }
        }
        TestInstanceAction::Reset => {
            let test_name = data.test.as_deref().map(|s| rine_protocol::text::Text::plain(s.to_string())).unwrap_or_else(|| rine_protocol::text::Text::tr("test_instance_block.invalid_test", vec![]));
            let msg = rine_protocol::text::Text::tr("test_instance_block.reset_success", vec![test_name]);
            if let Some(p) = g.player(slot) { p.send(out::system_chat(&msg, false)); }
        }
        _ => {}
    }
}
