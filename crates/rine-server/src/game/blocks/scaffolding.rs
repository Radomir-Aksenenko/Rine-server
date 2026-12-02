//! Vanilla `ScaffoldingBlock` & `ScaffoldingBlockItem` (`Paper-26.3`).
//!
//! Distance 0..=7 stability calculation, `bottom` property, 1-tick scheduled
//! stability propagation, falling on overhanging placement (`distance == 7`),
//! destruction when losing support (`old_distance < 7 -> 7`), and waterlogged
//! fluid tick scheduling.

use super::props::{getb, geti, setb, seti, Pr};
use super::{block_id, block_of, default_state, item_id, Beh, PlaceCtx};
use crate::game::redstone::data::{self, step, HORIZONTAL, UP};
use crate::game::redstone::engine::{self, fl, prio, Lvl, UPDATE_LIMIT};
use crate::game::redstone::Rs;
use rine_data::blocks::flag;
use rine_protocol::BlockPos;
use std::sync::OnceLock;

pub const STABILITY_MAX_DISTANCE: i32 = 7;

struct T {
    scaffolding: u16,
    scaffolding_default: u16,
    scaffolding_item: u32,
}

fn t() -> &'static T {
    static T_: OnceLock<T> = OnceLock::new();
    T_.get_or_init(|| T {
        scaffolding: block_id("scaffolding"),
        scaffolding_default: default_state("scaffolding"),
        scaffolding_item: item_id("scaffolding"),
    })
}

pub fn classify(n: &str) -> Option<Beh> {
    (n == "scaffolding").then_some(Beh::Scaffolding)
}

#[inline]
pub fn is_scaffolding_item(item: u32) -> bool {
    item != 0 && item == t().scaffolding_item
}

#[inline]
pub fn is_scaffolding(st: u16) -> bool {
    block_of(st) == t().scaffolding
}

#[inline]
pub fn default_scaffolding() -> u16 {
    t().scaffolding_default
}

/// Vanilla `ScaffoldingBlock.getDistance`: 0 if sturdy face below, `below.distance`
/// if scaffolding below, else `min(7, neighbor.distance + 1)` across horizontal neighbors.
pub fn get_distance<L: Lvl>(l: &L, pos: BlockPos) -> i32 {
    let sc = t().scaffolding;
    let below_pos = pos.offset(0, -1, 0);
    let below = l.get(below_pos);
    let mut dist = STABILITY_MAX_DISTANCE;
    if block_of(below) == sc {
        dist = geti(below, Pr::Distance);
    } else if data::sturdy(below, UP) {
        return 0;
    }
    for d in HORIZONTAL {
        let (dx, dy, dz) = step(d);
        let ns = l.get(pos.offset(dx, dy, dz));
        if block_of(ns) == sc {
            dist = dist.min(geti(ns, Pr::Distance) + 1);
            if dist == 1 {
                break;
            }
        }
    }
    dist
}

/// Vanilla `ScaffoldingBlock.isBottom`: `distance > 0 && !below.is(SCAFFOLDING)`.
#[inline]
pub fn is_bottom<L: Lvl>(l: &L, pos: BlockPos, distance: i32) -> bool {
    distance > 0 && block_of(l.get(pos.offset(0, -1, 0))) != t().scaffolding
}

/// Compute state for placing scaffolding at `pos` with waterlogging detection.
pub fn state_for_placement<L: Lvl>(l: &L, pos: BlockPos) -> u16 {
    let dist = get_distance(l, pos);
    let existing = l.get(pos);
    let wl = rine_data::get().blocks.has(existing, flag::WATER)
        && rine_data::get().blocks.has(existing, flag::FLUID_SOURCE);
    let st = setb(t().scaffolding_default, Pr::Waterlogged, wl);
    let st = seti(st, Pr::Distance, dist);
    setb(st, Pr::Bottom, is_bottom(l, pos, dist))
}

/// Vanilla `ScaffoldingBlock.getStateForPlacement` + `ScaffoldingBlockItem.updatePlacementContext`
/// (non-scaffolding click): refuses placement when `distance == 7`.
pub fn placement<L: Lvl>(l: &L, _st: u16, pos: BlockPos, _ctx: &PlaceCtx) -> Option<u16> {
    let dist = get_distance(l, pos);
    if dist == STABILITY_MAX_DISTANCE {
        return None;
    }
    Some(state_for_placement(l, pos))
}

/// Vanilla `ScaffoldingBlock.onPlace`: schedule 1-tick stability check.
pub fn on_place<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos) {
    engine::schedule(rs, l, pos, t().scaffolding, 1, prio::NORMAL);
}

/// Vanilla `ScaffoldingBlock.updateShape`: schedule water fluid tick (if waterlogged) and 1-tick self check.
pub fn update_shape<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) -> u16 {
    if getb(st, Pr::Waterlogged) {
        l.schedule_water_tick(pos);
    }
    engine::schedule(rs, l, pos, t().scaffolding, 1, prio::NORMAL);
    st
}

/// Vanilla `ScaffoldingBlock.tick`: update `distance` and `bottom`, fall if already at 7,
/// or destroy with drops if distance rose to 7.
pub fn tick<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    let dist = get_distance(l, pos);
    let new_st = setb(seti(st, Pr::Distance, dist), Pr::Bottom, is_bottom(l, pos, dist));
    if dist == STABILITY_MAX_DISTANCE {
        if geti(st, Pr::Distance) == STABILITY_MAX_DISTANCE {
            super::falling::fall(rs, l, new_st, pos);
        } else {
            engine::destroy_block(rs, l, pos, true, UPDATE_LIMIT);
        }
    } else if st != new_st {
        engine::set_block(rs, l, pos, new_st, fl::ALL, UPDATE_LIMIT);
    }
}

/// Vanilla `ScaffoldingBlockItem.updatePlacementContext` walk when clicking an existing scaffolding.
/// Returns the target position to place the new scaffolding, or `None` if blocked or out of range.
pub fn find_extension_pos<F>(
    get: F,
    clicked: BlockPos,
    face: u8,
    yaw: f32,
    sneaking: bool,
    min_y: i32,
    max_y: i32,
) -> Option<BlockPos>
where
    F: Fn(BlockPos) -> u16,
{
    let sc = t().scaffolding;
    let b = &rine_data::get().blocks;
    let dir = if sneaking {
        face
    } else if face == UP {
        // Horizontal look direction matching `Direction.fromYRot(yaw)`: 0=S(3), 1=W(4), 2=N(2), 3=E(5)
        let h = ((yaw / 90.0).round() as i32 & 3) as usize;
        [3u8, 4, 2, 5][h]
    } else {
        UP
    };
    let (dx, dy, dz) = step(dir);
    let horizontal = dy == 0;
    let mut horiz_dist = 0;
    let mut cur = clicked.offset(dx, dy, dz);
    while horiz_dist < STABILITY_MAX_DISTANCE {
        if cur.y < min_y || cur.y > max_y {
            return None;
        }
        let st = get(cur);
        if block_of(st) != sc {
            if b.is_air(st) || b.has(st, flag::REPLACEABLE) {
                return Some(cur);
            }
            return None;
        }
        cur = cur.offset(dx, dy, dz);
        if horizontal {
            horiz_dist += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::testw::World as TW;
    use super::*;

    fn p(x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos::new(x, y, z)
    }

    #[test]
    fn scaffolding_distance_and_bridge_collapse_at_7() {
        rine_data::init();
        let mut w = TW::new();
        let mut rs = Rs::default();
        w.put(p(0, 63, 0), default_state("stone"));

        // Place pillar base at (0,64,0) -> distance 0, bottom false
        let s0 = state_for_placement(&w, p(0, 64, 0));
        assert_eq!(geti(s0, Pr::Distance), 0);
        assert!(!getb(s0, Pr::Bottom));
        engine::set_block(&mut rs, &mut w, p(0, 64, 0), s0, fl::ALL, UPDATE_LIMIT);

        // Extend horizontally 6 blocks (+x = 1..=6): distances 1..=6, all bottom=true, all survive
        for x in 1..=6 {
            let pos = p(x, 64, 0);
            let st = state_for_placement(&w, pos);
            assert_eq!(geti(st, Pr::Distance), x);
            assert!(getb(st, Pr::Bottom));
            engine::set_block(&mut rs, &mut w, pos, st, fl::ALL, UPDATE_LIMIT);
        }
        for _ in 0..10 {
            w.tick(&mut rs);
        }
        for x in 0..=6 {
            assert!(is_scaffolding(w.get(p(x, 64, 0))), "x={x} should remain stable");
            assert_eq!(geti(w.get(p(x, 64, 0)), Pr::Distance), x);
        }

        // 7th block via extension starts at distance 7 -> falls (removed to air in TW) on next tick
        let pos7 = p(7, 64, 0);
        let st7 = state_for_placement(&w, pos7);
        assert_eq!(geti(st7, Pr::Distance), 7);
        engine::set_block(&mut rs, &mut w, pos7, st7, fl::ALL, UPDATE_LIMIT);
        w.tick(&mut rs);
        assert_eq!(w.get(pos7), 0, "7th overhanging block must fall/clear after 1 tick");

        // Removing stone support under base cascades destruction across entire bridge
        engine::set_block(&mut rs, &mut w, p(0, 63, 0), 0, fl::ALL, UPDATE_LIMIT);
        for _ in 0..20 {
            w.tick(&mut rs);
        }
        for x in 0..=6 {
            assert_eq!(w.get(p(x, 64, 0)), 0, "x={x} must collapse when base support removed");
        }
    }

    #[test]
    fn scaffolding_extension_pos_walks_up_and_sideways() {
        rine_data::init();
        let mut w = TW::new();
        w.put(p(0, 64, 0), default_scaffolding());
        w.put(p(0, 65, 0), default_scaffolding());

        // Non-sneaking click on side face extends UP past stack to (0,66,0)
        let up = find_extension_pos(|q| w.get(q), p(0, 64, 0), 2, 0.0, false, -64, 319);
        assert_eq!(up, Some(p(0, 66, 0)));

        // Non-sneaking click on TOP face (UP=1) while looking south (yaw=0 -> +Z) extends sideways
        let side = find_extension_pos(|q| w.get(q), p(0, 64, 0), UP, 0.0, false, -64, 319);
        assert_eq!(side, Some(p(0, 64, 1)));

        // Sneaking click on east face (5) extends east (+X)
        let sneak = find_extension_pos(|q| w.get(q), p(0, 64, 0), 5, 0.0, true, -64, 319);
        assert_eq!(sneak, Some(p(1, 64, 0)));
    }
}
