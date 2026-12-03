//! Survival digging state machine (`ServerPlayerGameMode`), delayed block destroy,
//! Vanilla `Player.getDestroySpeed` context, and reach/border/collision predicates.

use crate::game::player::{Dig, Player};
use crate::game::Game;
use crate::out;
use crate::stack::Stack;
use rine_protocol::BlockPos;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// Attribute indices matching `effect.rs::SPECS`.
pub(crate) const ATTR_SCALE: usize = 7;
pub(crate) const ATTR_ENTITY_INTERACTION_RANGE: usize = 12;
pub(crate) const ATTR_BLOCK_INTERACTION_RANGE: usize = 29;
const ATTR_BLOCK_BREAK_SPEED: usize = 30;
const ATTR_SUBMERGED_MINING_SPEED: usize = 31;
const ATTR_MINING_EFFICIENCY: usize = 33;

/// Vanilla `ServerPlayer` creative reach bonus (`+0.5` block, `+2.0` entity).
const CREATIVE_BLOCK_RANGE_MOD: &str = "minecraft:creative_mode_block_range";
const CREATIVE_ENTITY_RANGE_MOD: &str = "minecraft:creative_mode_entity_range";

#[derive(Clone, Copy)]
struct DelayedDig {
    dim: rine_world::DimensionId,
    pos: BlockPos,
    start: u64,
    stage: i32,
}

static HAS_DELAYED_DIGS: AtomicBool = AtomicBool::new(false);
static DELAYED_DIGS: OnceLock<Mutex<ahash::AHashMap<i32, DelayedDig>>> = OnceLock::new();

fn delayed_digs() -> &'static Mutex<ahash::AHashMap<i32, DelayedDig>> {
    DELAYED_DIGS.get_or_init(|| Mutex::new(ahash::AHashMap::new()))
}

pub(crate) fn clear_delayed_dig(eid: i32) {
    if !HAS_DELAYED_DIGS.load(Ordering::Relaxed) {
        return;
    }
    if let Ok(mut map) = delayed_digs().lock() {
        map.remove(&eid);
        if map.is_empty() {
            HAS_DELAYED_DIGS.store(false, Ordering::Relaxed);
        }
    }
}

fn set_delayed_dig(eid: i32, dd: DelayedDig) {
    if let Ok(mut map) = delayed_digs().lock() {
        map.entry(eid).or_insert(dd);
        HAS_DELAYED_DIGS.store(true, Ordering::Relaxed);
    }
}

#[inline]
pub(crate) fn player_scale(g: &Game, eid: i32) -> f64 {
    g.cs.effect.attr_value(eid, ATTR_SCALE)
}

#[inline]
pub(crate) fn player_eye(g: &Game, p: &Player) -> [f64; 3] {
    let sc = player_scale(g, p.eid);
    [p.pos[0], p.pos[1] + crate::game::player::pose_eye_height(p.pose) * sc, p.pos[2]]
}

#[inline]
pub(crate) fn block_interaction_range(g: &Game, p: &Player) -> f64 {
    let mut r = g.cs.effect.attr_value(p.eid, ATTR_BLOCK_INTERACTION_RANGE);
    if p.gamemode == 1 && !g.cs.effect.has_attr_mod(p.eid, ATTR_BLOCK_INTERACTION_RANGE, CREATIVE_BLOCK_RANGE_MOD) {
        r = (r + 0.5).min(64.0);
    }
    r
}

#[inline]
pub(crate) fn entity_interaction_range(g: &Game, p: &Player) -> f64 {
    let mut r = g.cs.effect.attr_value(p.eid, ATTR_ENTITY_INTERACTION_RANGE);
    if p.gamemode == 1 && !g.cs.effect.has_attr_mod(p.eid, ATTR_ENTITY_INTERACTION_RANGE, CREATIVE_ENTITY_RANGE_MOD) {
        r = (r + 2.0).min(64.0);
    }
    r
}

#[inline]
pub(crate) fn aabb_dist_sq(pt: [f64; 3], bmin: [f64; 3], bmax: [f64; 3]) -> f64 {
    let mut d2 = 0.0;
    for i in 0..3 {
        let v = pt[i].clamp(bmin[i], bmax[i]);
        let d = pt[i] - v;
        d2 += d * d;
    }
    d2
}

/// Vanilla `Player.isWithinBlockInteractionRange(pos, 1.0)`.
#[inline]
pub(crate) fn within_block_reach(g: &Game, p: &Player, pos: BlockPos) -> bool {
    let max_range = block_interaction_range(g, p) + 1.0;
    let bmin = [pos.x as f64, pos.y as f64, pos.z as f64];
    let bmax = [bmin[0] + 1.0, bmin[1] + 1.0, bmin[2] + 1.0];
    aabb_dist_sq(player_eye(g, p), bmin, bmax) < max_range * max_range
}

/// Vanilla `WorldBorder.isWithinBounds(BlockPos)` in Overworld.
#[inline]
pub(crate) fn within_world_border(g: &Game, pos: BlockPos) -> bool {
    within_world_border_in(g, rine_world::DimensionId::Overworld, pos)
}

/// Vanilla `WorldBorder.isWithinBounds(BlockPos)` for `dim`.
#[inline]
pub(crate) fn within_world_border_in(g: &Game, dim: rine_world::DimensionId, pos: BlockPos) -> bool {
    let (min_x, max_x, min_z, max_z) = g.cs.world.border_of(dim).bounds_at(g.tick);
    let x = pos.x as f64;
    let z = pos.z as f64;
    x >= min_x && x < max_x && z >= min_z && z < max_z
}

#[inline]
pub(crate) fn intersects_player(p: &Player, scale: f64, b: BlockPos) -> bool {
    let hw = 0.3 * scale;
    let h = crate::game::player::pose_height(p.pose) * scale;
    let (x0, x1) = (p.pos[0] - hw, p.pos[0] + hw);
    let (y0, y1) = (p.pos[1], p.pos[1] + h);
    let (z0, z1) = (p.pos[2] - hw, p.pos[2] + hw);
    x1 > b.x as f64 && x0 < b.x as f64 + 1.0 && y1 > b.y as f64 && y0 < b.y as f64 + 1.0 && z1 > b.z as f64 && z0 < b.z as f64 + 1.0
}

#[inline]
pub(crate) fn has_blindness(g: &Game, eid: i32) -> bool {
    g.cs.effect
        .active_effects(eid)
        .iter()
        .any(|e| e.id == "minecraft:blindness" || e.id == "blindness")
}

#[inline]
pub(crate) fn is_passenger(g: &Game, eid: i32) -> bool {
    g.entities.passengers.values().any(|ps| ps.contains(&eid))
}

#[inline]
pub(crate) fn has_enchant(st: &Stack, short: &str, full: &str) -> bool {
    if st.is_empty() {
        return false;
    }
    if crate::combat_data::stack_enchants(st).get(short) > 0 {
        return true;
    }
    let Some(tag) = st.component_nbt(crate::components::ids().enchantments) else {
        return false;
    };
    tag.get(short).and_then(rine_protocol::nbt::Tag::as_int).unwrap_or(0) > 0
        || tag.get(full).and_then(rine_protocol::nbt::Tag::as_int).unwrap_or(0) > 0
}

/// Checks `Entity.isEyeInFluid(FluidTags.WATER)` for mining speed calculation.
#[inline]
fn is_eye_in_water(g: &Game, dim: rine_world::DimensionId, eye: [f64; 3]) -> bool {
    let bx = eye[0].floor() as i32;
    let by = eye[1].floor() as i32;
    let bz = eye[2].floor() as i32;
    let st = g.dim_world(dim).get_block(bx, by, bz);
    let b = &rine_data::get().blocks;
    if b.is_air(st) {
        return false;
    }
    let name = b.block_of(st).name.as_str();
    let is_water = matches!(
        name,
        "minecraft:water"
            | "minecraft:bubble_column"
            | "minecraft:kelp"
            | "minecraft:kelp_plant"
            | "minecraft:seagrass"
            | "minecraft:tall_seagrass"
    ) || b.get_prop(st, "waterlogged") == Some("true");
    if !is_water {
        return false;
    }
    if name == "minecraft:water" {
        let lvl: i32 = b.get_prop(st, "level").and_then(|s| s.parse().ok()).unwrap_or(0);
        let h = if lvl >= 8 { 8.0 / 9.0 } else { (8 - lvl.clamp(0, 7)) as f64 / 9.0 };
        eye[1] < by as f64 + h
    } else {
        true
    }
}

/// Builds Vanilla `Player.getDestroySpeed` context for `p`.
pub fn player_dig_context(g: &Game, p: &Player) -> crate::game::loot::DigContext {
    use crate::game::cmd::commands::effect::EffectKind;
    let eid = p.eid;
    let mut dig_speed_amp: Option<i32> = None;
    let mut mining_fatigue_amp: Option<i32> = None;
    for e in g.cs.effect.active_effects(eid) {
        match e.kind {
            EffectKind::Haste | EffectKind::ConduitPower => {
                dig_speed_amp = Some(dig_speed_amp.map_or(e.amp, |cur| cur.max(e.amp)));
            }
            EffectKind::MiningFatigue => {
                mining_fatigue_amp = Some(mining_fatigue_amp.map_or(e.amp, |cur| cur.max(e.amp)));
            }
            _ => {}
        }
    }
    let eye = player_eye(g, p);
    crate::game::loot::DigContext {
        tool_item: p.inv.hotbar(p.held).item,
        mining_efficiency: g.cs.effect.attr_value(eid, ATTR_MINING_EFFICIENCY) as f32,
        block_break_speed: g.cs.effect.attr_value(eid, ATTR_BLOCK_BREAK_SPEED) as f32,
        dig_speed_amp,
        mining_fatigue_amp,
        eye_in_water: is_eye_in_water(g, p.dim, eye),
        submerged_mining_speed: g.cs.effect.attr_value(eid, ATTR_SUBMERGED_MINING_SPEED) as f32,
        on_ground: p.on_ground,
    }
}

#[inline]
pub fn player_destroy_progress(g: &Game, p: &Player, state: u16) -> f32 {
    let ctx = player_dig_context(g, p);
    let tool = p.inv.hotbar(p.held);
    crate::game::loot::destroy_progress_with_tool(state, &ctx, &tool)
}

/// Breaking stage for everyone within 32 blocks in `dim` except the miner (`-1` clears it).
fn send_stage(g: &mut Game, dim: rine_world::DimensionId, eid: i32, pos: BlockPos, stage: i32) {
    let progress = if stage < 0 { 255 } else { stage as u8 };
    let f = out::frame(out::block_destruction(eid, pos, progress));
    let miner = g.by_eid.get(&eid).copied();
    crate::game::track::send_near_dim(g, dim, [pos.x as f64, pos.y as f64, pos.z as f64], 32.0, miner, &f);
}

/// Cancel the player's dig (abort, or a dig replaced by another one).
pub(crate) fn stop_dig(g: &mut Game, slot: usize, stage: i32) {
    let Some(p) = g.player(slot) else { return };
    let Some(d) = p.digging.take() else { return };
    let (dim, eid) = (p.dim, p.eid);
    if d.stage >= 0 || stage < 0 {
        send_stage(g, dim, eid, d.pos, stage);
    }
}

/// `START_DESTROY_BLOCK` survival handler (calls `blockState.attack`, instant-mine or starts dig).
pub(crate) fn start_survival_dig(g: &mut Game, slot: usize, dim: rine_world::DimensionId, pos: BlockPos, dir: u8, tick: u64) {
    let st_before = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    if !rine_data::get().blocks.is_air(st_before) {
        if crate::game::redstone::data::kind(st_before) == crate::game::redstone::data::K::Note {
            g.award_custom_stat(slot, crate::stats::custom::PLAY_NOTEBLOCK, 1);
        }
        crate::game::redstone::attack_block_dim(g, dim, pos, st_before);
    }
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    if rine_data::get().blocks.is_air(st) {
        return;
    }
    let (eid, progress) = match g.players.get(slot).and_then(|o| o.as_ref()) {
        Some(p) => (p.eid, player_destroy_progress(g, p, st)),
        None => return,
    };
    clear_delayed_dig(eid);
    if progress >= 1.0 {
        crate::game::interact::break_block(g, slot, pos, true);
    } else {
        stop_dig(g, slot, -1);
        let stage = ((progress * 10.0) as i32).clamp(0, 9);
        if let Some(p) = g.player(slot) {
            p.digging = Some(Dig { pos, start: tick, dir, stage });
        }
        send_stage(g, dim, eid, pos, stage);
    }
}

/// `STOP_DESTROY_BLOCK` server-side progress validation (`>= 0.7` breaks, else delayed destroy + resync).
pub(crate) fn stop_destroy_block(
    g: &mut Game,
    slot: usize,
    gm: u8,
    dim: rine_world::DimensionId,
    pos: BlockPos,
    in_border: bool,
    tick: u64,
) {
    let (dig, eid, per_tick) = match g.players.get(slot).and_then(|o| o.as_ref()) {
        Some(p) => {
            let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
            let pt = player_destroy_progress(g, p, st);
            let d = if matches!(p.digging, Some(d) if d.pos == pos) { p.digging } else { None };
            (d, p.eid, pt)
        }
        None => return,
    };
    if dig.is_some() {
        if let Some(p) = g.player(slot) {
            p.digging = None;
        }
    }
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let is_air = rine_data::get().blocks.is_air(st);
    let can_break = gm == 0 || (gm == 2 && crate::game::interact::can_adventure_break(g, slot, dim, pos));
    if let Some(d) = dig.filter(|_| can_break && in_border && !is_air) {
        let spent = tick.saturating_sub(d.start);
        let progress = per_tick * (spent as f32 + 1.0);
        if progress >= 0.7 {
            clear_delayed_dig(eid);
            if d.stage >= 0 {
                send_stage(g, dim, eid, d.pos, -1);
            }
            crate::game::interact::break_block(g, slot, pos, true);
        } else {
            set_delayed_dig(eid, DelayedDig { dim, pos, start: d.start, stage: d.stage });
            if let Some(p) = g.player(slot) {
                p.send(out::block_update(pos, st));
            }
        }
    } else {
        if let Some(d) = dig {
            if d.stage >= 0 {
                send_stage(g, dim, eid, d.pos, -1);
            }
        }
        if let Some(p) = g.player(slot) {
            p.send(out::block_update(pos, st));
        }
    }
}

/// Per-tick breaking feedback & delayed destroy progression (`ServerPlayerGameMode.tick`).
pub fn dig_tick(g: &mut Game) {
    let tick = g.tick;
    if HAS_DELAYED_DIGS.load(Ordering::Relaxed) {
        let mut to_break: Vec<(usize, BlockPos)> = Vec::new();
        let mut to_stage: Vec<(rine_world::DimensionId, i32, BlockPos, i32)> = Vec::new();
        let mut to_remove: Vec<i32> = Vec::new();
        if let Ok(mut map) = delayed_digs().lock() {
            for (&eid, dd) in map.iter_mut() {
                let Some(&slot) = g.by_eid.get(&eid) else {
                    to_remove.push(eid);
                    continue;
                };
                let Some(p) = g.players.get(slot).and_then(|o| o.as_ref()) else {
                    to_remove.push(eid);
                    continue;
                };
                let can_break = p.gamemode == 0 || (p.gamemode == 2 && crate::game::interact::can_adventure_break(g, slot, dd.dim, dd.pos));
                if p.dim != dd.dim || !can_break || p.dead {
                    to_stage.push((dd.dim, eid, dd.pos, -1));
                    to_remove.push(eid);
                    continue;
                }
                let st = g.dim_world(dd.dim).get_block(dd.pos.x, dd.pos.y, dd.pos.z);
                if rine_data::get().blocks.is_air(st) {
                    to_stage.push((dd.dim, eid, dd.pos, -1));
                    to_remove.push(eid);
                    continue;
                }
                let spent = tick.saturating_sub(dd.start);
                let progress = player_destroy_progress(g, p, st) * (spent as f32 + 1.0);
                let stage = ((progress * 10.0) as i32).clamp(0, 10);
                if stage != dd.stage {
                    dd.stage = stage;
                    to_stage.push((dd.dim, eid, dd.pos, stage));
                }
                if progress >= 1.0 {
                    to_stage.push((dd.dim, eid, dd.pos, -1));
                    to_break.push((slot, dd.pos));
                    to_remove.push(eid);
                }
            }
            for eid in to_remove {
                map.remove(&eid);
            }
            if map.is_empty() {
                HAS_DELAYED_DIGS.store(false, Ordering::Relaxed);
            }
        }
        for (dim, eid, pos, stage) in to_stage {
            send_stage(g, dim, eid, pos, stage);
        }
        for (slot, pos) in to_break {
            crate::game::interact::break_block(g, slot, pos, true);
        }
    }

    // Collect active digging level events once and deliver batched per-dimension slabs to viewers within 64 blocks.
    thread_local! {
        static DIG_EVENTS: std::cell::RefCell<(Vec<(rine_world::DimensionId, [f64; 3], usize, usize)>, bytes::BytesMut, bytes::BytesMut)> =
            std::cell::RefCell::new((Vec::new(), bytes::BytesMut::with_capacity(4096), bytes::BytesMut::with_capacity(4096)));
    }
    DIG_EVENTS.with(|cell| {
        let mut guard = cell.borrow_mut();
        let (events, slab, vbuf) = &mut *guard;
        events.clear();
        slab.clear();
        for slot in 0..g.players.len() {
            let Some(p) = g.players[slot].as_ref() else { continue };
            let Some(mut d) = p.digging else { continue };
            let (dim, eid) = (p.dim, p.eid);
            let st = g.dim_world(dim).get_block(d.pos.x, d.pos.y, d.pos.z);
            if rine_data::get().blocks.is_air(st) {
                if let Some(p) = g.player(slot) {
                    p.digging = None;
                }
                send_stage(g, dim, eid, d.pos, -1);
                continue;
            }
            let spent = tick.saturating_sub(d.start);
            let per_tick = player_destroy_progress(g, p, st);
            let stage = (((per_tick as f64) * (spent as f64 + 1.0) * 10.0) as i32).clamp(0, 10);
            if stage != d.stage {
                d.stage = stage;
                send_stage(g, dim, eid, d.pos, stage);
            }
            let event = if spent % 4 == 0 { 2020 } else { 2021 };
            let start = slab.len();
            crate::game::entity::push_framed(slab, &out::level_event(event, d.pos, d.dir as i32));
            let end = slab.len();
            events.push((dim, [d.pos.x as f64, d.pos.y as f64, d.pos.z as f64], start, end));
            if let Some(p) = g.player(slot) {
                p.digging = Some(d);
            }
        }
        if events.is_empty() {
            return;
        }
        let frozen = slab.split().freeze();
        if events.len() == 1 {
            let (dim, at, _, _) = events[0];
            crate::game::track::send_near_dim(g, dim, at, 64.0, None, &frozen);
            return;
        }
        // Fast path: per viewer, pack all matching events (within 64 blocks) into one Bytes buffer (or share `frozen` when all match).
        let mut all_same_dim = true;
        let first_dim = events[0].0;
        let (mut min_x, mut max_x, mut min_y, mut max_y, mut min_z, mut max_z) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        for &(dim, at, _, _) in events.iter() {
            if dim != first_dim { all_same_dim = false; }
            min_x = min_x.min(at[0]); max_x = max_x.max(at[0]);
            min_y = min_y.min(at[1]); max_y = max_y.max(at[1]);
            min_z = min_z.min(at[2]); max_z = max_z.max(at[2]);
        }
        for p in g.players.iter_mut().flatten() {
            if all_same_dim {
                if p.dim != first_dim { continue; }
                let dx_max = (p.pos[0] - min_x).abs().max((p.pos[0] - max_x).abs());
                let dy_max = (p.pos[1] - min_y).abs().max((p.pos[1] - max_y).abs());
                let dz_max = (p.pos[2] - min_z).abs().max((p.pos[2] - max_z).abs());
                if dx_max * dx_max + dy_max * dy_max + dz_max * dz_max < 4096.0 {
                    p.out.push(frozen.clone());
                    continue;
                }
                let dx_min = (min_x - p.pos[0]).max(0.0).max(p.pos[0] - max_x);
                let dy_min = (min_y - p.pos[1]).max(0.0).max(p.pos[1] - max_y);
                let dz_min = (min_z - p.pos[2]).max(0.0).max(p.pos[2] - max_z);
                if dx_min * dx_min + dy_min * dy_min + dz_min * dz_min >= 4096.0 {
                    continue;
                }
            }
            vbuf.clear();
            for &(dim, at, s, e) in events.iter() {
                if dim != p.dim { continue; }
                let dx = p.pos[0] - at[0];
                let dy = p.pos[1] - at[1];
                let dz = p.pos[2] - at[2];
                if dx * dx + dy * dy + dz * dz < 4096.0 {
                    vbuf.extend_from_slice(&frozen[s..e]);
                }
            }
            if !vbuf.is_empty() {
                p.out.push(vbuf.split().freeze());
            }
        }
    });
}

pub fn player_action(g: &mut Game, slot: usize, action: i32, pos: BlockPos, dir: u8, seq: i32) {
    let tick = g.tick;
    let Some((gm, dim, in_reach, in_border)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
        (p.gamemode, p.dim, within_block_reach(g, p, pos), within_world_border_in(g, p.dim, pos))
    }) else {
        return;
    };
    match action {
        0 => {
            // START_DESTROY_BLOCK
            if !in_reach || !in_border {
                if let Some(p) = g.player(slot) {
                    p.ack(seq);
                }
                return;
            }
            if gm == 1 {
                let held_stack = g.player(slot).map(|p| p.inv.hotbar(p.held)).unwrap_or(Stack::EMPTY);
                let inv_slot = g.player(slot).map_or(36, |p| 36 + p.held as usize);
                if crate::item_use::is_debug_stick(held_stack.item) {
                    crate::game::interact::use_debug_stick(g, slot, dim, pos, inv_slot, false);
                } else if !crate::item_use::can_destroy_blocks_in_creative(&held_stack) {
                    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
                    if let Some(p) = g.player(slot) {
                        p.send(out::block_update(pos, st));
                    }
                } else {
                    crate::game::interact::break_block(g, slot, pos, false);
                }
            } else if gm == 0 || (gm == 2 && crate::game::interact::can_adventure_break(g, slot, dim, pos)) {
                start_survival_dig(g, slot, dim, pos, dir, tick);
            }
            if let Some(p) = g.player(slot) {
                p.ack(seq);
            }
        }
        1 => {
            // CHANGE_DESTROY_DIRECTION
            if let Some(p) = g.player(slot) {
                if let Some(d) = p.digging.as_mut() {
                    if d.pos == pos {
                        d.dir = dir;
                    }
                }
                p.ack(seq);
            }
        }
        2 => {
            // ABORT_DESTROY_BLOCK
            if let Some(eid) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.eid) {
                clear_delayed_dig(eid);
            }
            stop_dig(g, slot, -1);
            if let Some(p) = g.player(slot) {
                p.ack(seq);
            }
        }
        3 => {
            // STOP_DESTROY_BLOCK
            stop_destroy_block(g, slot, gm, dim, pos, in_border, tick);
            if let Some(p) = g.player(slot) {
                p.ack(seq);
            }
        }
        4 | 5 => {
            // drop all / drop one from hand
            let Some(p) = g.player(slot) else { return };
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
            crate::game::entity::drop_from_player(g, slot, s.with_count(n), true);
            crate::game::track::equipment_changed(g, slot);
        }
        6 => crate::game::survival::release_use_item(g, slot),
        7 => {
            // swap with offhand
            let Some(p) = g.player(slot) else { return };
            let held = 36 + p.held as usize;
            p.inv.slots.swap(held, 45);
            let inv = p.inventory_packet();
            p.send(inv);
            crate::game::track::equipment_changed(g, slot);
        }
        _ => {}
    }
}

pub fn other_half(st: u16, pos: BlockPos) -> Option<BlockPos> {
    let b = &rine_data::get().blocks;
    match b.get_prop(st, "half") {
        Some("lower") => return Some(pos.offset(0, 1, 0)),
        Some("upper") => return Some(pos.offset(0, -1, 0)),
        _ => {}
    }
    if let Some(part) = b.get_prop(st, "part") {
        let (dx, dz) = match b.get_prop(st, "facing") {
            Some("north") => (0, -1),
            Some("south") => (0, 1),
            Some("west") => (-1, 0),
            Some("east") => (1, 0),
            _ => return None,
        };
        return match part {
            "foot" => Some(pos.offset(dx, 0, dz)),
            "head" => Some(pos.offset(-dx, 0, -dz)),
            _ => None,
        };
    }
    None
}
