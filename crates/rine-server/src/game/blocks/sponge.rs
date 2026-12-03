//! `SpongeBlock` (absorbs water on place and on every neighbour change) and
//! `WetSpongeBlock`.
//!
//! `removeWaterBreadthFirstSearch` is `BlockPos.breadthFirstTraversal(start,
//! 6, 65, ...)`: water is taken through water, up to 6 steps from the sponge,
//! and the search stops at 65 accepted nodes (the sponge counts). The water is
//! removed while the search visits it, so each removal runs its neighbour
//! updates before the next node is read, as in vanilla.
//!
//! `WetSpongeBlock.onPlace` dries the sponge where `WATER_EVAPORATES` is
//! set (the ultrawarm dimensions, e.g. the Nether).

use super::props::{getb, setb, has as has_prop, Pr};
use super::{block_id, block_of, default_state, is_air, Beh};
use crate::game::redstone::data::{step, ALL};
use crate::game::redstone::engine::{self, fl, Lvl, CAT_BLOCKS, UPDATE_LIMIT};
use crate::game::redstone::Rs;
use rine_data::blocks::flag;
use rine_protocol::BlockPos;
use std::sync::OnceLock;

/// `SpongeBlock.MAX_DEPTH` and `MAX_COUNT`.
const MAX_DEPTH: u32 = 6;
const MAX_COUNT: usize = 65;
/// `LevelEvent.PARTICLES_WATER_EVAPORATING`.
const EV_WATER_EVAPORATING: i32 = 2009;

const ACT_NONE: u8 = 0;
const ACT_BUBBLE: u8 = 1;
const ACT_WATER_SRC: u8 = 2;
const ACT_WATER_FLOW: u8 = 3;
const ACT_WATERLOGGED: u8 = 4;
const ACT_KELP: u8 = 5;

struct T {
    dry: u16,
    wet: u16,
    water: u16,
    bubble: u16,
    air: u16,
    /// Kelp and seagrass: dropped and removed (not `BucketPickup`).
    kelp: [u16; 4],
    /// Per-state sponge absorption action (`ACT_*`).
    action_state: Vec<u8>,
    /// Per-state un-waterlogged target state for `ACT_WATERLOGGED`.
    unwaterlogged_state: Vec<u16>,
}

fn t() -> &'static T {
    static T_: OnceLock<T> = OnceLock::new();
    T_.get_or_init(|| {
        let blocks = &rine_data::get().blocks;
        let dry = default_state("sponge");
        let wet = default_state("wet_sponge");
        let water = block_id("water");
        let bubble = block_id("bubble_column");
        let air = default_state("air");
        let kelp = [block_id("kelp"), block_id("kelp_plant"), block_id("seagrass"), block_id("tall_seagrass")];
        let mut action_state = vec![ACT_NONE; blocks.states.len()];
        let mut unwaterlogged_state = vec![0u16; blocks.states.len()];
        for st_idx in 0..blocks.states.len() {
            let st = st_idx as u16;
            if !blocks.has(st, flag::WATER) {
                continue;
            }
            let blk = block_of(st);
            if blk == bubble {
                action_state[st_idx] = ACT_BUBBLE;
            } else if blk == water {
                action_state[st_idx] = if blocks.has(st, flag::FLUID_SOURCE) { ACT_WATER_SRC } else { ACT_WATER_FLOW };
            } else if has_prop(st, Pr::Waterlogged) && getb(st, Pr::Waterlogged) {
                action_state[st_idx] = ACT_WATERLOGGED;
                unwaterlogged_state[st_idx] = setb(st, Pr::Waterlogged, false);
            } else if kelp.contains(&blk) {
                action_state[st_idx] = ACT_KELP;
            }
        }
        T { dry, wet, water, bubble, air, kelp, action_state, unwaterlogged_state }
    })
}

pub fn classify(n: &str) -> Option<Beh> {
    Some(match n {
        "sponge" => Beh::Sponge,
        "wet_sponge" => Beh::WetSponge,
        _ => return None,
    })
}

#[inline]
fn has(st: u16, f: u16) -> bool {
    rine_data::get().blocks.has(st, f)
}

/// One node of `removeWaterBreadthFirstSearch` (not the start). Returns
/// whether the node is accepted, i.e. its water was taken.
fn take_water<L: Lvl>(rs: &mut Rs, l: &mut L, p: BlockPos) -> bool {
    let st = l.get(p);
    let t = t();
    match t.action_state[st as usize] {
        ACT_BUBBLE => {
            engine::set_block(rs, l, p, t.air, fl::ALL | fl::IMMEDIATE, UPDATE_LIMIT);
            true
        }
        ACT_WATER_SRC => {
            engine::set_block(rs, l, p, t.air, fl::ALL | fl::IMMEDIATE, UPDATE_LIMIT);
            true
        }
        ACT_WATER_FLOW => {
            engine::set_block(rs, l, p, t.air, fl::ALL, UPDATE_LIMIT);
            true
        }
        ACT_WATERLOGGED => {
            engine::set_block(rs, l, p, t.unwaterlogged_state[st as usize], fl::ALL, UPDATE_LIMIT);
            true
        }
        ACT_KELP => {
            engine::drop_resources(l, st, p);
            engine::set_block(rs, l, p, t.air, fl::ALL, UPDATE_LIMIT);
            true
        }
        _ => false,
    }
}

/// `removeWaterBreadthFirstSearch`: true when more than the sponge was visited.
fn remove_water<L: Lvl>(rs: &mut Rs, l: &mut L, start: BlockPos) -> bool {
    // no wet neighbour: the search stops at the sponge (count 1)
    let wet_next = ALL.iter().any(|&d| {
        let (dx, dy, dz) = step(d);
        has(l.get(start.offset(dx, dy, dz)), flag::WATER)
    });
    if !wet_next {
        return false;
    }
    // Local stack buffers: the changes below run neighbour updates, which can reach
    // this sponge again (a nested search), so nothing is shared across calls.
    // All nodes stay within Manhattan distance <= 6, i.e. [-6..=6]^3 (2197 cells).
    let mut seen = [0u64; 35];
    let mark = |seen: &mut [u64; 35], dx: i8, dy: i8, dz: i8| -> bool {
        let idx = (dx as i32 + 6) as usize * 169 + (dy as i32 + 6) as usize * 13 + (dz as i32 + 6) as usize;
        let word = &mut seen[idx >> 6];
        let bit = 1u64 << (idx & 63);
        let was = (*word & bit) != 0;
        *word |= bit;
        !was
    };
    let mut queue = [(0i8, 0i8, 0i8, 0u8); 386];
    let mut head = 0usize;
    let mut tail = 1usize;
    mark(&mut seen, 0, 0, 0);
    let mut count = 0usize;
    while head < tail {
        let (dx, dy, dz, depth) = queue[head];
        head += 1;
        let p = start.offset(dx as i32, dy as i32, dz as i32);
        let accepted = (dx == 0 && dy == 0 && dz == 0) || take_water(rs, l, p);
        if !accepted {
            continue;
        }
        count += 1;
        if count >= MAX_COUNT {
            break;
        }
        if (depth as u32) < MAX_DEPTH {
            let nd = depth + 1;
            for &d in &ALL {
                let (sx, sy, sz) = step(d);
                let (nx, ny, nz) = (dx + sx as i8, dy + sy as i8, dz + sz as i8);
                if mark(&mut seen, nx, ny, nz) {
                    queue[tail] = (nx, ny, nz, nd);
                    tail += 1;
                }
            }
        }
    }
    count > 1
}

/// `SpongeBlock.tryAbsorbWater`.
pub fn try_absorb<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos) {
    if remove_water(rs, l, pos) {
        engine::set_block(rs, l, pos, t().wet, fl::CLIENTS, UPDATE_LIMIT);
        l.sound("block.sponge.absorb", pos, 1.0, 1.0, CAT_BLOCKS, false);
    }
}

/// `WetSpongeBlock.onPlace`: dries immediately in ultrawarm dimensions (`WATER_EVAPORATES`).
pub fn wet_on_place<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos) {
    if l.dim().water_evaporates() {
        engine::set_block(rs, l, pos, t().dry, fl::ALL, UPDATE_LIMIT);
        l.level_event(EV_WATER_EVAPORATING, pos, 0);
        let pitch = (1.0 + l.rand() * 0.2) * 0.7;
        l.sound("block.wet_sponge.dries", pos, 1.0, pitch, CAT_BLOCKS, false);
    }
}

/// `SpongeBlock.onPlace` (only when the old block was not a sponge) and `WetSpongeBlock.onPlace`.
pub fn on_place<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, old: u16) {
    if super::beh(st) == Beh::WetSponge {
        wet_on_place(rs, l, pos);
    } else if block_of(old) != block_of(st) {
        try_absorb(rs, l, pos);
    }
}

/// `SpongeBlock.neighborChanged`.
pub fn neighbor_changed<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos) {
    try_absorb(rs, l, pos);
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

    fn wet(w: &TW, pos: BlockPos) -> bool {
        block_of(w.get(pos)) == block_of(t().wet)
    }

    #[test]
    fn distance_limit_is_six_steps_through_water() {
        // sponge above a water row: the row cell k is k + 1 steps away
        let mut rs = Rs::default();
        let mut w = TW::new();
        for x in 0..=10 {
            w.put(p(x, 0, 0), s("water"));
        }
        w.put(p(0, 1, 0), s("sponge"));
        try_absorb(&mut rs, &mut w, p(0, 1, 0));
        for x in 0..=5 {
            assert!(is_air(w.get(p(x, 0, 0))), "x={x} should be taken");
        }
        assert_eq!(w.get(p(6, 0, 0)), s("water"), "7 steps away is out of reach");
        assert!(wet(&w, p(0, 1, 0)));
        assert_eq!(w.sounds.iter().filter(|x| x.0 == "block.sponge.absorb").count(), 1);
    }

    #[test]
    fn small_pool_is_fully_absorbed_when_placed() {
        // placing the sponge into a 5x5 pool (on_place through set_block)
        let mut rs = Rs::default();
        let mut w = TW::new();
        for x in -2..=2 {
            for z in -2..=2 {
                w.put(p(x, 0, z), s("water"));
            }
        }
        engine::set_block(&mut rs, &mut w, p(0, 1, 0), s("sponge"), fl::ALL, UPDATE_LIMIT);
        for x in -2..=2 {
            for z in -2..=2 {
                assert!(is_air(w.get(p(x, 0, z))), "({x},{z})");
            }
        }
        assert!(wet(&w, p(0, 1, 0)));
    }

    #[test]
    fn dry_neighbours_do_nothing() {
        let mut rs = Rs::default();
        let mut w = TW::new();
        w.put(p(0, 1, 0), s("sponge"));
        try_absorb(&mut rs, &mut w, p(0, 1, 0));
        assert_eq!(block_of(w.get(p(0, 1, 0))), block_id("sponge"));
        assert!(w.sounds.is_empty());
    }

    #[test]
    fn count_limit_stops_the_search() {
        // a 7x7x7 water cube around the sponge. One pass takes 64 water nodes
        // (65 counting the sponge). The first removal updates its neighbours
        // immediately, the sponge is still dry and starts a nested pass, so the
        // total is more than one pass (measured 99 with this engine).
        let mut rs = Rs::default();
        let mut w = TW::new();
        let mut before = 0usize;
        for x in -3..=3 {
            for y in -3..=3 {
                for z in -3..=3 {
                    if (x, y, z) != (0, 0, 0) {
                        w.put(p(x, y, z), s("water"));
                        before += 1;
                    }
                }
            }
        }
        w.put(p(0, 0, 0), s("sponge"));
        try_absorb(&mut rs, &mut w, p(0, 0, 0));
        let taken = before - w.cells.values().filter(|&&st| block_of(st) == t().water).count();
        assert!(taken > MAX_COUNT - 1, "one pass is not enough: taken {taken}");
        assert!(taken <= 2 * (MAX_COUNT - 1), "taken {taken}");
        assert!(wet(&w, p(0, 0, 0)));
    }

    #[test]
    fn wet_sponge_does_not_dry_in_the_overworld() {
        let mut rs = Rs::default();
        let mut w = TW::new();
        w.put(p(0, 0, 0), s("water"));
        engine::set_block(&mut rs, &mut w, p(0, 1, 0), s("wet_sponge"), fl::ALL, UPDATE_LIMIT);
        assert!(wet(&w, p(0, 1, 0)));
        assert!(w.sounds.is_empty());
    }

    #[test]
    fn sponge_action_lut_matches_rules() {
        rine_data::init();
        let t = t();
        let blocks = &rine_data::get().blocks;
        for st_idx in 0..blocks.states.len() {
            let st = st_idx as u16;
            let expected = if !has(st, flag::WATER) {
                ACT_NONE
            } else {
                let blk = block_of(st);
                if blk == t.bubble {
                    ACT_BUBBLE
                } else if blk == t.water {
                    if has(st, flag::FLUID_SOURCE) { ACT_WATER_SRC } else { ACT_WATER_FLOW }
                } else if has_prop(st, Pr::Waterlogged) && getb(st, Pr::Waterlogged) {
                    assert_eq!(t.unwaterlogged_state[st_idx], setb(st, Pr::Waterlogged, false), "unwaterlogged state {st}");
                    ACT_WATERLOGGED
                } else if t.kelp.contains(&blk) {
                    ACT_KELP
                } else {
                    ACT_NONE
                }
            };
            assert_eq!(t.action_state[st_idx], expected, "sponge action mismatch for state {st}");
        }
    }
}
