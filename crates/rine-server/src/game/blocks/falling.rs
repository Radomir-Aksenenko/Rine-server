//! Falling blocks: `FallingBlock` (sand, red sand, gravel, the three anvils,
//! the dragon egg, every concrete powder) and `BrushableBlock` (suspicious
//! sand and gravel). Also `ConcretePowderBlock` (turns to concrete next to
//! water) and `DragonEggBlock.teleport`.
//!
//! `onPlace` and `updateShape` schedule the tick (`getDelayAfterPlace`: 2,
//! 5 for the dragon egg). The tick starts the fall when the block below is
//! free (`FallingBlock.isFree`) and the block is above the world bottom:
//! `FallingBlockEntity.fall` leaves the fluid behind and spawns the entity.
//! The landing is in `game/entity.rs`, which calls `solidify_after_land`.
//!
//! Full Vanilla `FallingBlockEntity` landing (`causeFallDamage`, anvil wear,
//! `TileEntityData` restore, fast-motion concrete-powder water clip, and
//! `BrushableBlockEntity.checkReset`) is implemented here and invoked on land.

use super::props::{setb, has as has_prop, Pr};
use super::{block_id, block_of, block_tag, default_state, is_air, Beh, Rng};
use crate::game::redstone::data::{self, step, DOWN};
use crate::game::redstone::engine::{self, fl, prio, Lvl, UPDATE_LIMIT};
use crate::game::redstone::Rs;
use rine_data::blocks::flag;
use rine_protocol::BlockPos;
use std::sync::OnceLock;

const F_FREE: u8 = 1 << 0;
const F_ANVIL: u8 = 1 << 1;
const F_WATERLOGGED: u8 = 1 << 2;
const F_SPELEOTHEM_TIP: u8 = 1 << 3;

struct T {
    /// `FallingBlock.isFree` on fire (`#minecraft:fire`), by block id.
    fire: Vec<bool>,
    water: u16,
    lava: u16,
    bubble: u16,
    /// Concrete state of each concrete powder, by block id (`u16::MAX` otherwise).
    concrete: Vec<u16>,
    anvils: [u16; 3],
    /// Per-state flags: F_FREE | F_ANVIL | F_WATERLOGGED.
    flags_state: Vec<u8>,
}

fn t() -> &'static T {
    static T_: OnceLock<T> = OnceLock::new();
    T_.get_or_init(|| {
        let d = rine_data::get();
        let mut concrete = vec![u16::MAX; d.blocks.blocks.len()];
        for b in &d.blocks.blocks {
            let n = b.name.strip_prefix("minecraft:").unwrap_or(&b.name);
            if let Some(base) = n.strip_suffix("_concrete_powder") {
                concrete[b.id as usize] = default_state(&format!("{base}_concrete"));
            }
        }
        let fire = block_tag("fire");
        let water = block_id("water");
        let lava = block_id("lava");
        let bubble = block_id("bubble_column");
        let anvils = [block_id("anvil"), block_id("chipped_anvil"), block_id("damaged_anvil")];
        let mut flags_state = vec![0u8; d.blocks.states.len()];
        for (idx, flag_slot) in flags_state.iter_mut().enumerate() {
            let st = idx as u16;
            let blk = d.blocks.state(st).block;
            let mut f = 0u8;
            if d.blocks.is_air(st) || fire[blk as usize] || blk == water || blk == lava || blk == bubble || d.blocks.has(st, flag::REPLACEABLE) {
                f |= F_FREE;
            }
            if anvils.contains(&blk) {
                f |= F_ANVIL;
            }
            if super::props::getb(st, Pr::Waterlogged) {
                f |= F_WATERLOGGED;
            }
            if super::beh(st) == Beh::Speleothem
                && d.blocks.get_prop(st, "thickness").is_some_and(|v| v == "tip" || v == "tip_merge")
            {
                f |= F_SPELEOTHEM_TIP;
            }
            *flag_slot = f;
        }
        T { fire, water, lava, bubble, concrete, anvils, flags_state }
    })
}

pub fn classify(n: &str) -> Option<Beh> {
    Some(match n {
        "sand" | "red_sand" | "gravel" | "anvil" | "chipped_anvil" | "damaged_anvil" => Beh::Falling,
        "dragon_egg" => Beh::DragonEgg,
        "suspicious_sand" | "suspicious_gravel" => Beh::Brushable,
        _ if n.ends_with("_concrete_powder") => Beh::ConcretePowder,
        _ => return None,
    })
}

#[inline]
fn has(st: u16, f: u16) -> bool {
    rine_data::get().blocks.has(st, f)
}

/// `FallingBlock.isFree`: air, fire, a liquid block (`BlockStateBase.liquid`,
/// which is water, lava and bubble columns) or a replaceable block.
#[inline]
pub fn is_free(st: u16) -> bool {
    t().flags_state.get(st as usize).copied().unwrap_or(0) & F_FREE != 0
}

/// Delay of `getDelayAfterPlace`.
fn delay(st: u16) -> u32 {
    if beh_is_egg(st) {
        5
    } else {
        2
    }
}

fn beh_is_egg(st: u16) -> bool {
    super::beh(st) == Beh::DragonEgg
}

fn concrete_of(st: u16) -> u16 {
    t().concrete[block_of(st) as usize]
}

/// `ConcretePowderBlock.touchesLiquid`. Below counts only when the powder's
/// own position is water (vanilla reads the position before the loop); a side
/// or top neighbour counts when it is water and its face toward the powder is
/// not sturdy.
fn touches_liquid(get: impl Fn(BlockPos) -> u16, pos: BlockPos) -> bool {
    for &d in &data::ALL {
        if d == DOWN && !has(get(pos), flag::WATER) {
            continue;
        }
        let (dx, dy, dz) = step(d);
        let s = get(pos.offset(dx, dy, dz));
        if has(s, flag::WATER) && !data::sturdy(s, data::opposite(d)) {
            return true;
        }
    }
    false
}

/// `ConcretePowderBlock.getStateForPlacement`: the replaced block (still in
/// the level when this runs) and its water decide.
pub fn placement<L: Lvl>(l: &L, st: u16, pos: BlockPos) -> u16 {
    if has(l.get(pos), flag::WATER) || touches_liquid(|p| l.get(p), pos) {
        concrete_of(st)
    } else {
        st
    }
}

/// `ConcretePowderBlock.onLand`, after the powder was placed at `pos`: it
/// becomes concrete when the block it replaced was water or it touches water.
/// None for other blocks. `get` must read the level with the powder in place.
pub fn solidify_after_land(st: u16, replaced: u16, get: impl Fn(BlockPos) -> u16, pos: BlockPos) -> Option<u16> {
    if super::beh(st) != Beh::ConcretePowder {
        return None;
    }
    if has(replaced, flag::WATER) || touches_liquid(get, pos) {
        Some(concrete_of(st))
    } else {
        None
    }
}

/// `cancelDrop` of suspicious sand and gravel: the entity breaks on landing
/// (`BrushableBlock.onBrokenAfterFall`), nothing is placed.
pub fn breaks_on_landing(st: u16) -> bool {
    super::beh(st) == Beh::Brushable
}

/// `Fallable.onLand` sound of a placed block: anvils play `SOUND_ANVIL_LAND`.
#[inline]
pub fn land_event(st: u16) -> Option<i32> {
    if t().flags_state.get(st as usize).copied().unwrap_or(0) & F_ANVIL != 0 {
        Some(1031) // LevelEvent.SOUND_ANVIL_LAND
    } else {
        None
    }
}

/// `Fallable.onBrokenAfterFall` level event (`SOUND_ANVIL_BROKEN = 1029`,
/// `SOUND_POINTED_DRIPSTONE_LAND = 1045`).
#[inline]
pub fn broken_after_fall_event(st: u16) -> Option<i32> {
    if t().flags_state.get(st as usize).copied().unwrap_or(0) & F_ANVIL != 0 {
        Some(1029)
    } else if super::beh(st) == Beh::Speleothem {
        Some(1045)
    } else {
        None
    }
}

/// Vanilla `FallingBlockEntity.setHurtsEntities` specification for a falling block state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FallDamageSpec {
    pub per_distance: f32,
    pub max: i32,
    pub cause: &'static str,
    pub is_anvil: bool,
}

/// Returns the `FallDamageSpec` for anvils (`falling_anvil`, 2.0/blk, max 40) and
/// stalactite tips (`falling_stalactite`, `SpeleothemBlock.java:216-219`: min 6.0/blk, max 40,
/// only for `thickness` = `tip` or `tip_merge`).
#[inline]
pub fn fall_damage_spec(st: u16) -> Option<FallDamageSpec> {
    let f = t().flags_state.get(st as usize).copied().unwrap_or(0);
    if f & F_ANVIL != 0 {
        Some(FallDamageSpec { per_distance: 2.0, max: 40, cause: "falling_anvil", is_anvil: true })
    } else if f & F_SPELEOTHEM_TIP != 0 {
        Some(FallDamageSpec { per_distance: 6.0, max: 40, cause: "falling_stalactite", is_anvil: false })
    } else {
        None
    }
}

/// Exact Vanilla `FallingBlockEntity.causeFallDamage`:
/// `fallDistanceInt = ceil(fallDistance - 1.0)`, `damage = min(floor(fallDistanceInt * per_distance), max)`.
#[inline]
pub fn compute_fall_damage(spec: FallDamageSpec, fall_distance: f64) -> f32 {
    let dist_int = (fall_distance - 1.0).ceil() as i32;
    if dist_int < 0 {
        return 0.0;
    }
    let raw = (dist_int as f32 * spec.per_distance).floor() as i32;
    raw.min(spec.max).max(0) as f32
}

/// Exact Vanilla `AnvilBlock.damage(state)`:
/// `anvil` -> `chipped_anvil` -> `damaged_anvil` -> `None` (destroyed), preserving `facing`.
pub fn damage_anvil(st: u16) -> Option<u16> {
    let b = &rine_data::get().blocks;
    let blk = block_of(st);
    let anvils = t().anvils;
    let next_name = if blk == anvils[0] {
        "chipped_anvil"
    } else if blk == anvils[1] {
        "damaged_anvil"
    } else {
        return None;
    };
    let facing = b.get_prop(st, "facing").unwrap_or("north");
    let next = b.default_state(next_name);
    Some(b.with_prop(next, "facing", facing).unwrap_or(next))
}

/// Exact Vanilla anvil wear probability (`FallingBlockEntity.java:298`):
/// only when `damage > 0.0F` (`fallDistanceInt > 0`), `rand < 0.05 + fallDistanceInt * 0.05`.
#[inline]
pub fn anvil_should_wear(fall_distance: f64, rand_0_to_1: f32) -> bool {
    let dist_int = (fall_distance - 1.0).ceil() as i32;
    dist_int > 0 && rand_0_to_1 < 0.05 + dist_int as f32 * 0.05
}

/// Vanilla `FallingBlockEntity.tick` fast-motion concrete-powder water clip:
/// when a concrete powder moves fast (`vel_sq > 1.0`), sample along `prev -> next` for water
/// so it solidifies at the water cell instead of tunneling through thin water.
pub fn water_clip_step(st: u16, prev: [f64; 3], next: [f64; 3], mut get: impl FnMut(BlockPos) -> u16) -> Option<BlockPos> {
    if super::beh(st) != Beh::ConcretePowder {
        return None;
    }
    let dx = next[0] - prev[0];
    let dy = next[1] - prev[1];
    let dz = next[2] - prev[2];
    let d2 = dx * dx + dy * dy + dz * dz;
    if d2 <= 1.0 {
        return None;
    }
    let steps = (d2.sqrt().ceil() as i32).clamp(2, 16);
    for i in 1..=steps {
        let f = i as f64 / steps as f64;
        let bp = BlockPos::new(
            (prev[0] + dx * f).floor() as i32,
            (prev[1] + dy * f).floor() as i32,
            (prev[2] + dz * f).floor() as i32,
        );
        if has(get(bp), flag::WATER) {
            return Some(bp);
        }
    }
    None
}

/// Full Vanilla `FallingBlockEntity` landing sequence inside `Game`:
/// 1. Applies `causeFallDamage` for anvils and stalactites to intersecting alive players & mobs.
/// 2. Rolls `AnvilBlock.damage` wear (`anvil -> chipped -> damaged -> broken`).
/// 3. Places block (solidifying concrete powder, restoring `TileEntityData`), or breaks & drops
///    (stalactites always break & drop item on landing; brushable blocks break without drop).
pub fn land_falling_block_in_game(
    g: &mut crate::game::Game,
    dim: rine_world::DimensionId,
    bp: BlockPos,
    mut st: u16,
    fall_distance: f64,
    be_nbt: Option<rine_protocol::nbt::Tag>,
    seed: u64,
) {
    let mut cancel_drop = breaks_on_landing(st);
    let mut broken_anvil = false;
    let is_speleothem = super::beh(st) == Beh::Speleothem;

    // 1. Fall damage to intersecting entities (`FallingBlockEntity.causeFallDamage`)
    if let Some(spec) = fall_damage_spec(st) {
        let dmg = compute_fall_damage(spec, fall_distance);
        if dmg > 0.0 {
            let emin = [bp.x as f64, bp.y as f64, bp.z as f64];
            let emax = [bp.x as f64 + 1.0, bp.y as f64 + 1.0, bp.z as f64 + 1.0];
            let mut hit_players: Vec<usize> = Vec::new();
            for (slot, p_opt) in g.players.iter().enumerate() {
                let Some(p) = p_opt else { continue };
                if p.dim != dim || p.dead || p.gamemode == 1 || p.gamemode == 3 {
                    continue;
                }
                if p.pos[0] + 0.3 > emin[0]
                    && p.pos[0] - 0.3 < emax[0]
                    && p.pos[1] + p.height() > emin[1]
                    && p.pos[1] < emax[1]
                    && p.pos[2] + 0.3 > emin[2]
                    && p.pos[2] - 0.3 < emax[2]
                {
                    hit_players.push(slot);
                }
            }
            for slot in hit_players {
                let _ = crate::game::interact::damage(g, slot, dmg, spec.cause);
            }
            // Damage intersecting living mobs
            let mut hit_mobs: Vec<usize> = Vec::new();
            for (idx, e) in g.entities.list.iter().enumerate() {
                if e.removed || e.dim != dim {
                    continue;
                }
                if let crate::game::entity::Kind::Mob(m) = &e.kind {
                    if m.dead {
                        continue;
                    }
                    let info = e.info();
                    let hw = f64::from(info.width) * 0.5;
                    let h = f64::from(info.height);
                    if e.pos[0] + hw > emin[0]
                        && e.pos[0] - hw < emax[0]
                        && e.pos[1] + h > emin[1]
                        && e.pos[1] < emax[1]
                        && e.pos[2] + hw > emin[2]
                        && e.pos[2] - hw < emax[2]
                    {
                        hit_mobs.push(idx);
                    }
                }
            }
            let impact_pos = [bp.x as f64 + 0.5, bp.y as f64 + 0.5, bp.z as f64 + 0.5];
            for idx in hit_mobs {
                crate::game::entity::ai::systems::effects::hurt_mob_by_idx(
                    g, idx, dmg, spec.cause, 0, Some(impact_pos),
                );
            }
            // Anvil wear check
            if spec.is_anvil {
                let mut rng = Rng::new(seed ^ g.tick);
                let rf = rng.next_int(10000) as f32 / 10000.0;
                if anvil_should_wear(fall_distance, rf) {
                    match damage_anvil(st) {
                        Some(next_st) => st = next_st,
                        None => {
                            cancel_drop = true;
                            broken_anvil = true;
                        }
                    }
                }
            }
        }
    }

    let cp = rine_world::ChunkPos::new(bp.x >> 4, bp.z >> 4);
    if cancel_drop {
        let ev = if broken_anvil { 1029 } else { 2001 };
        let data = if broken_anvil { 0 } else { st as i32 };
        let pkt = crate::out::frame(crate::out::level_event(ev, bp, data));
        g.send_chunk_viewers_dim(dim, cp, &pkt);
        return;
    }

    // Falling stalactites / sulfur spikes always shatter on landing and drop their item
    if is_speleothem {
        let pkt = crate::out::frame(crate::out::level_event(1045, bp, 0));
        g.send_chunk_viewers_dim(dim, cp, &pkt);
        let item = rine_data::get().blocks.state(st).item;
        if item != 0 {
            crate::game::entity::spawn_item_in(
                g,
                dim,
                [bp.x as f64 + 0.5, bp.y as f64 + 0.5, bp.z as f64 + 0.5],
                [0.0, 0.1, 0.0],
                crate::stack::Stack::new(item, 1),
                10,
            );
        }
        return;
    }

    let cur = g.dim_world(dim).get_block(bp.x, bp.y, bp.z);
    let b = &rine_data::get().blocks;
    if b.is_air(cur) || b.has(cur, flag::REPLACEABLE) {
        g.dim_world_mut(dim).set_block(bp, st);
        if let Some(solid) = solidify_after_land(st, cur, |p| g.dim_world(dim).get_block(p.x, p.y, p.z), bp) {
            g.dim_world_mut(dim).set_block(bp, solid);
            st = solid;
        }
        // Restore `TileEntityData` onto landed block entity if present
        if let Some(nbt) = be_nbt {
            if let Some(tid) = crate::game::blockent::type_of_block(block_of(st) as u32) {
                if let Some(ch) = g.dim_world_mut(dim).chunks.get_mut(&cp).map(|s| &mut s.chunk) {
                    crate::game::blockent::upsert_be(ch, bp, tid, Some(nbt));
                }
            }
        }
        if let Some(ev) = land_event(st) {
            let pkt = crate::out::frame(crate::out::level_event(ev, bp, 0));
            g.send_chunk_viewers_dim(dim, cp, &pkt);
        }
    } else {
        if let Some(ev) = broken_after_fall_event(st) {
            let pkt = crate::out::frame(crate::out::level_event(ev, bp, 0));
            g.send_chunk_viewers_dim(dim, cp, &pkt);
        }
        let item = b.state(st).item;
        if item != 0 {
            crate::game::entity::spawn_item_in(
                g,
                dim,
                [bp.x as f64 + 0.5, bp.y as f64 + 0.5, bp.z as f64 + 0.5],
                [0.0, 0.1, 0.0],
                crate::stack::Stack::new(item, 1),
                10,
            );
        }
    }
}

/// `FallingBlockEntity.isStuckInWater`: concrete powder whose cell is water
/// stops there. `cell` is the state of the entity's block position.
pub fn stuck_in_water(st: u16, cell: u16) -> bool {
    super::beh(st) == Beh::ConcretePowder && has(cell, flag::WATER)
}

/// `FallingBlockEntity.fall`: the block becomes its fluid (water when
/// waterlogged), the entity takes over the block without waterlogging.
pub(crate) fn fall<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    engine::set_block(rs, l, pos, engine::fluid_legacy(st), fl::ALL, UPDATE_LIMIT);
    let body = if t().flags_state.get(st as usize).copied().unwrap_or(0) & F_WATERLOGGED != 0 {
        setb(st, Pr::Waterlogged, false)
    } else {
        st
    };
    let dim = l.dim();
    if let Some(g) = l.game() {
        crate::game::entity::spawn_falling_in(g, dim, [pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5], body);
    }
}

/// `FallingBlock.tick` and `BrushableBlock.tick` (with `BrushableBlockEntity.checkReset`).
pub fn tick<L: Lvl>(rs: &mut Rs, l: &mut L, mut st: u16, pos: BlockPos) {
    let mut reschedule_brush = false;
    let dim = l.dim();
    if super::beh(st) == Beh::Brushable {
        if let Some(g) = l.game() {
            let (next_st, resched) = crate::game::structures::brush::check_reset(g, dim, pos, st);
            st = next_st;
            reschedule_brush = resched;
        }
    }
    if is_free(l.get(pos.offset(0, -1, 0))) && pos.y >= dim.min_y() {
        fall(rs, l, st, pos);
    } else if reschedule_brush {
        engine::schedule(rs, l, pos, block_of(st), delay(st), prio::NORMAL);
    }
}

/// `onPlace`: `scheduleTick(pos, this, getDelayAfterPlace())`.
pub fn on_place<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    engine::schedule(rs, l, pos, block_of(st), delay(st), prio::NORMAL);
}

/// `updateShape`. A powder touching water turns to concrete (no tick);
/// otherwise the fall is scheduled again.
pub fn update_shape<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) -> u16 {
    if super::beh(st) == Beh::ConcretePowder && touches_liquid(|p| l.get(p), pos) {
        return concrete_of(st);
    }
    engine::schedule(rs, l, pos, block_of(st), delay(st), prio::NORMAL);
    st
}

/// `DragonEggBlock.teleport`: up to 1000 tries in the 16 x 8 x 16 box,
/// the first air cell with a solid block below within dimension Y bounds.
pub fn dragon_teleport<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, rng: &mut Rng) {
    let min_y = l.dim().min_y();
    let max_y = l.dim().max_y();
    let border = l.game().map(|g| g.cs.world.border.bounds_at(g.tick));
    for _ in 0..1000 {
        // argument order of the Java expressions: x1, x2, y1, y2, z1, z2
        let dx = rng.next_int(16) - rng.next_int(16);
        let dy = rng.next_int(8) - rng.next_int(8);
        let dz = rng.next_int(16) - rng.next_int(16);
        let test = pos.offset(dx, dy, dz);
        let in_border = border.is_none_or(|(min_x, max_x, min_z, max_z)| {
            let x = test.x as f64;
            let z = test.z as f64;
            x >= min_x && x < max_x && z >= min_z && z < max_z
        });
        // unloaded cells count as air in vanilla but cannot take the egg
        if in_border
            && l.loaded(test)
            && is_air(l.get(test))
            && !is_air(l.get(test.offset(0, -1, 0)))
            && (min_y..=max_y).contains(&test.y)
        {
            // BlockUtil.packDifferenceInPosition(pos, test, 16, 8, 16)
            let packed = (((dx + 16) & 0xFF) << 16) | (((dy + 8) & 0xFF) << 8) | ((dz + 16) & 0xFF);
            l.level_event(2015, pos, packed);
            engine::set_block(rs, l, test, st, fl::CLIENTS, UPDATE_LIMIT);
            engine::remove_block(rs, l, pos, false);
            l.game_event(super::sculk::GameEvent::Teleport, pos, st);
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testw::World as TW;
    use super::*;

    fn s(n: &str) -> u16 {
        default_state(n)
    }

    fn p(x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos::new(x, y, z)
    }

    /// Schedule the fall of the block at `pos` from `set_block` (onPlace) and run ticks.
    fn place(rs: &mut Rs, w: &mut TW, pos: BlockPos, name: &str) {
        engine::set_block(rs, w, pos, s(name), fl::ALL, UPDATE_LIMIT);
    }

    #[test]
    fn sand_placed_in_air_waits_two_ticks_then_falls() {
        let mut rs = Rs::default();
        let mut w = TW::new();
        w.put(p(0, 0, 0), s("stone"));
        place(&mut rs, &mut w, p(0, 5, 0), "sand");
        assert!(engine::has_scheduled(&rs, p(0, 5, 0), block_of(s("sand"))));
        w.tick(&mut rs); // time 1
        assert_eq!(block_of(w.get(p(0, 5, 0))), block_of(s("sand")));
        w.tick(&mut rs); // time 2: due
        assert!(is_air(w.get(p(0, 5, 0))));
    }

    #[test]
    fn sand_stays_on_a_torch_and_on_stone() {
        // torch is not free: a sand block on top of it does not fall
        let mut rs = Rs::default();
        let mut w = TW::new();
        w.put(p(0, 4, 0), s("torch"));
        place(&mut rs, &mut w, p(0, 5, 0), "sand");
        w.tick(&mut rs);
        w.tick(&mut rs);
        assert_eq!(block_of(w.get(p(0, 5, 0))), block_of(s("sand")));
    }

    #[test]
    fn sand_falls_through_water_and_replaces_nothing() {
        // water below is replaceable and liquid: the fall starts
        let mut rs = Rs::default();
        let mut w = TW::new();
        w.put(p(0, 4, 0), s("water"));
        w.put(p(0, 5, 0), s("sand"));
        engine::schedule(&mut rs, &w, p(0, 5, 0), block_of(s("sand")), 2, prio::NORMAL);
        w.tick(&mut rs);
        w.tick(&mut rs);
        assert!(is_air(w.get(p(0, 5, 0))));
    }

    #[test]
    fn breaking_the_block_below_starts_the_column_fall_two_ticks_per_block() {
        // sand column at y 3..=5 on stone at y 2; the stone breaks, the column
        // falls one block per 2 ticks (each block's updateShape reschedules)
        let mut rs = Rs::default();
        let mut w = TW::new();
        w.put(p(0, 2, 0), s("stone"));
        for y in 3..=5 {
            w.put(p(0, y, 0), s("sand"));
        }
        // the support is removed as a player break does: a world change with neighbour updates
        // the world already holds air when external_set runs (World::set_block queues it)
        w.put(p(0, 2, 0), s("air"));
        engine::external_set(&mut rs, &mut w, p(0, 2, 0), s("stone"), s("air"));
        // 2 ticks: the bottom sand's tick (scheduled by updateShape) falls
        assert!(engine::has_scheduled(&rs, p(0, 3, 0), block_of(s("sand"))));
        w.tick(&mut rs);
        w.tick(&mut rs);
        assert!(is_air(w.get(p(0, 3, 0))));
        assert_eq!(block_of(w.get(p(0, 4, 0))), block_of(s("sand")));
    }

    #[test]
    fn concrete_powder_turns_to_concrete_next_to_water() {
        let mut rs = Rs::default();
        // a side neighbour that is water and not sturdy: the powder solidifies on update
        let mut w = TW::new();
        w.put(p(1, 1, 0), s("water"));
        w.put(p(0, 1, 0), s("white_concrete_powder"));
        let st = w.get(p(0, 1, 0));
        let out = update_shape(&mut rs, &mut w, st, p(0, 1, 0));
        assert_eq!(out, s("white_concrete"));
        assert!(!engine::has_scheduled(&rs, p(0, 1, 0), block_of(st)));

        // dry surroundings: the powder keeps its state and schedules the fall
        let mut w = TW::new();
        w.put(p(0, 1, 0), s("white_concrete_powder"));
        let out = update_shape(&mut rs, &mut w, st, p(0, 1, 0));
        assert_eq!(out, st);
        assert!(engine::has_scheduled(&rs, p(0, 1, 0), block_of(st)));
    }

    #[test]
    fn powder_with_water_below_only_counts_when_it_sits_in_water() {
        // DOWN counts only when the powder's own cell is water
        let mut w = TW::new();
        w.put(p(0, 0, 0), s("water"));
        assert!(!touches_liquid(|q| w.get(q), p(0, 1, 0)));
        w.put(p(0, 1, 0), s("water"));
        assert!(touches_liquid(|q| w.get(q), p(0, 1, 0)));
    }

    #[test]
    fn concrete_powder_lands_as_concrete_in_water() {
        let mut w = TW::new();
        w.put(p(0, 0, 0), s("water"));
        // the powder is placed after landing into water: the replaced water decides
        assert_eq!(solidify_after_land(s("black_concrete_powder"), s("water"), |q| w.get(q), p(0, 0, 0)), Some(s("black_concrete")));
        assert_eq!(solidify_after_land(s("black_concrete_powder"), s("air"), |q| w.get(q), p(0, 1, 0)), None);
        assert_eq!(solidify_after_land(s("sand"), s("water"), |q| w.get(q), p(0, 0, 0)), None);
    }

    #[test]
    fn placement_turns_powder_to_concrete_on_water() {
        let mut w = TW::new();
        w.put(p(0, 0, 0), s("water"));
        assert_eq!(placement(&w, s("red_concrete_powder"), p(0, 0, 0)), s("red_concrete"));
        assert_eq!(placement(&w, s("red_concrete_powder"), p(0, 3, 0)), s("red_concrete_powder"));
    }

    #[test]
    fn dragon_egg_teleports_into_an_air_cell_on_a_floor() {
        let mut rs = Rs::default();
        let mut rng = Rng::new(9);
        let mut w = TW::new();
        let pos = p(0, 64, 0);
        w.put(pos, s("dragon_egg"));
        // a stone floor under the egg's box, air elsewhere
        for x in -16..=16 {
            for z in -16..=16 {
                w.put(p(x, 63, z), s("stone"));
            }
        }
        dragon_teleport(&mut rs, &mut w, s("dragon_egg"), pos, &mut rng);
        assert!(is_air(w.get(pos)));
        let eggs: Vec<&BlockPos> = w.cells.iter().filter(|(_, &st)| block_of(st) == block_of(s("dragon_egg"))).map(|(p, _)| p).collect();
        assert_eq!(eggs.len(), 1);
        let e = *eggs[0];
        assert!((e.x - pos.x).abs() < 16 && (e.z - pos.z).abs() < 16 && (e.y - pos.y).abs() < 8);
        assert_eq!(w.events.last().map(|e| e.0), Some(2015));
    }

    #[test]
    fn dragon_egg_stays_when_no_cell_fits() {
        // every cell in the box is solid: no air to go to, the egg does not move
        let mut rs = Rs::default();
        let mut rng = Rng::new(3);
        let mut w = TW::new();
        let pos = p(0, 64, 0);
        for x in -16..=16 {
            for y in -8..=8 {
                for z in -16..=16 {
                    w.put(p(x, 64 + y, z), s("stone"));
                }
            }
        }
        w.put(pos, s("dragon_egg"));
        dragon_teleport(&mut rs, &mut w, s("dragon_egg"), pos, &mut rng);
        assert_eq!(block_of(w.get(pos)), block_of(s("dragon_egg")));
    }

    #[test]
    fn falling_flags_state_matches_rules() {
        rine_data::init();
        let d = rine_data::get();
        let t = t();
        for st in 0..d.blocks.states.len() as u16 {
            let blk = block_of(st);
            let want_free = is_air(st) || t.fire[blk as usize] || blk == t.water || blk == t.lava || blk == t.bubble || has(st, flag::REPLACEABLE);
            assert_eq!(is_free(st), want_free, "is_free mismatch st={st}");
            let want_anvil = t.anvils.contains(&blk);
            assert_eq!(land_event(st).is_some(), want_anvil, "anvil mismatch st={st}");
            let want_body = if has_prop(st, Pr::Waterlogged) { setb(st, Pr::Waterlogged, false) } else { st };
            let got_body = if t.flags_state[st as usize] & F_WATERLOGGED != 0 { setb(st, Pr::Waterlogged, false) } else { st };
            assert_eq!(got_body, want_body, "waterlogged body mismatch st={st}");
        }
    }

    #[test]
    fn anvil_and_stalactite_damage_wear_and_water_clip() {
        rine_data::init();
        let anvil = s("anvil");
        let spec = fall_damage_spec(anvil).unwrap();
        assert!(spec.is_anvil);
        assert_eq!(spec.cause, "falling_anvil");
        assert_eq!(compute_fall_damage(spec, 1.0), 0.0);
        assert_eq!(compute_fall_damage(spec, 10.0), 18.0);
        assert_eq!(compute_fall_damage(spec, 50.0), 40.0);

        let chipped = damage_anvil(anvil).unwrap();
        assert_eq!(block_of(chipped), block_id("chipped_anvil"));
        let damaged = damage_anvil(chipped).unwrap();
        assert_eq!(block_of(damaged), block_id("damaged_anvil"));
        assert!(damage_anvil(damaged).is_none());
        assert!(!anvil_should_wear(1.0, 0.01)); // 1-block drop deals 0 damage and must not wear anvil
        assert!(anvil_should_wear(10.0, 0.49));
        assert!(!anvil_should_wear(10.0, 0.55));

        let b = &rine_data::get().blocks;
        let drip_tip = b.parse_state("minecraft:pointed_dripstone[thickness=tip,vertical_direction=down,waterlogged=false]").unwrap();
        let dspec = fall_damage_spec(drip_tip).unwrap();
        assert!(!dspec.is_anvil);
        assert_eq!(dspec.per_distance, 6.0);
        assert_eq!(compute_fall_damage(dspec, 3.0), 12.0);
        assert_eq!(dspec.cause, "falling_stalactite");
        assert_eq!(broken_after_fall_event(drip_tip), Some(1045));
        let drip_base = b.parse_state("minecraft:pointed_dripstone[thickness=base,vertical_direction=down,waterlogged=false]").unwrap();
        assert!(fall_damage_spec(drip_base).is_none());

        let mut w = TW::new();
        w.put(p(0, 62, 0), s("water"));
        let clipped = water_clip_step(s("red_concrete_powder"), [0.5, 65.0, 0.5], [0.5, 60.0, 0.5], |q| w.get(q));
        assert_eq!(clipped, Some(p(0, 62, 0)));
    }
}
