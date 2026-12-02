//! Bubble columns (`BubbleColumnBlock`) and water-source bubble column
//! scheduling (`LiquidBlock`).
//!
//! Vanilla 26.3 rules:
//! - `LiquidBlock` (`minecraft:water[level=0]`) schedules a 20-tick block tick
//!   on `onPlace`, `neighborChanged`, and `updateShape(DOWN)` whenever the
//!   block below is in `#minecraft:enables_bubble_column_push_up` (`soul_sand`)
//!   or `#minecraft:enables_bubble_column_drag_down` (`magma_block`).
//! - When due, `LiquidBlock.tick` calls `BubbleColumnBlock.updateColumn`.
//! - `BubbleColumnBlock.updateShape` schedules a 5-tick check (`CHECK_PERIOD`)
//!   when `!canSurvive`, `direction == DOWN`, or `direction == UP` with a
//!   non-bubble water source above.
//! - `BubbleColumnBlock.updateColumn` propagates the column state upward via
//!   `Block.UPDATE_CLIENTS` through contiguous water sources / bubble columns,
//!   stopping when `setBlock` returns false (already matching or unloaded).

use super::props::{setb, Pr};
use super::{block_id, block_of, block_tag, default_state, Beh};
use crate::game::redstone::data::{DOWN, UP};
use crate::game::redstone::engine::{self, fl, prio, Lvl, UPDATE_LIMIT};
use crate::game::redstone::Rs;
use rine_protocol::BlockPos;
use std::sync::OnceLock;

/// `LiquidBlock.BUBBLE_COLUMN_CHECK_DELAY`.
pub const BUBBLE_COLUMN_CHECK_DELAY: u64 = 20;
const LIQUID_CHECK_DELAY: u64 = BUBBLE_COLUMN_CHECK_DELAY;
/// `BubbleColumnBlock.CHECK_PERIOD`.
const BUBBLE_CHECK_PERIOD: u64 = 5;

struct T {
    water_block: u16,
    water_source: u16,
    bubble_block: u16,
    bubble_push_up: u16,
    bubble_drag_down: u16,
    enables_push_up: Vec<bool>,
    enables_drag_down: Vec<bool>,
}

fn t() -> &'static T {
    static T_: OnceLock<T> = OnceLock::new();
    T_.get_or_init(|| {
        let bubble_def = default_state("bubble_column");
        T {
            water_block: block_id("water"),
            water_source: default_state("water"),
            bubble_block: block_id("bubble_column"),
            bubble_push_up: setb(bubble_def, Pr::Drag, false),
            bubble_drag_down: setb(bubble_def, Pr::Drag, true),
            enables_push_up: block_tag("enables_bubble_column_push_up"),
            enables_drag_down: block_tag("enables_bubble_column_drag_down"),
        }
    })
}

/// Water block id for scheduling `LiquidBlock.tick` (`BUBBLE_COLUMN_CHECK_DELAY`).
#[inline]
pub fn water_block_id() -> u16 {
    t().water_block
}

/// Source water state id (`minecraft:water[level=0]`).
#[inline]
pub fn water_source_state() -> u16 {
    t().water_source
}

/// True when `st` is in `#minecraft:enables_bubble_column_push_up` or `#minecraft:enables_bubble_column_drag_down`.
#[inline]
pub fn enables_bubble_column(st: u16) -> bool {
    enables_column(t(), st)
}

pub fn classify(n: &str) -> Option<Beh> {
    match n {
        "water" => Some(Beh::Water),
        "bubble_column" => Some(Beh::BubbleColumn),
        _ => None,
    }
}

#[inline]
fn is_bubble(t: &T, st: u16) -> bool {
    st == t.bubble_push_up || st == t.bubble_drag_down
}

/// `BubbleColumnBlock.canOccupy`: bubble column or full source water (`water[level=0]`).
#[inline]
fn can_occupy(t: &T, st: u16) -> bool {
    st == t.water_source || is_bubble(t, st)
}

#[inline]
fn enables_column(t: &T, st: u16) -> bool {
    let b = block_of(st) as usize;
    t.enables_push_up.get(b).copied().unwrap_or(false)
        || t.enables_drag_down.get(b).copied().unwrap_or(false)
}

/// `BubbleColumnBlock.getColumnState`.
#[inline]
fn column_state(t: &T, below: u16, occupy: u16) -> u16 {
    if is_bubble(t, below) {
        below
    } else {
        let b = block_of(below) as usize;
        if t.enables_push_up.get(b).copied().unwrap_or(false) {
            t.bubble_push_up
        } else if t.enables_drag_down.get(b).copied().unwrap_or(false) {
            t.bubble_drag_down
        } else if is_bubble(t, occupy) {
            t.water_source
        } else {
            occupy
        }
    }
}

/// `BubbleColumnBlock.canSurvive`.
#[inline]
fn can_survive<L: Lvl>(t: &T, l: &L, pos: BlockPos) -> bool {
    let below = l.get(pos.offset(0, -1, 0));
    is_bubble(t, below) || enables_column(t, below)
}

/// `BubbleColumnBlock.updateColumn`.
fn update_column<L: Lvl>(rs: &mut Rs, l: &mut L, occupy_at: BlockPos, occupy_state: u16, below_state: u16) {
    let t = t();
    if !can_occupy(t, occupy_state) {
        return;
    }
    let col = column_state(t, below_state, occupy_state);
    engine::set_block(rs, l, occupy_at, col, fl::CLIENTS, UPDATE_LIMIT);
    let mut pos = occupy_at.offset(0, 1, 0);
    while can_occupy(t, l.get(pos)) {
        if !engine::set_block(rs, l, pos, col, fl::CLIENTS, UPDATE_LIMIT) {
            return;
        }
        pos = pos.offset(0, 1, 0);
    }
}

/// `LiquidBlock.tryScheduleBubbleBlockColumn`.
#[inline]
fn try_schedule_liquid<L: Lvl>(t: &T, rs: &mut Rs, l: &L, pos: BlockPos, below: u16) {
    if enables_column(t, below) {
        rs.schedule_at(pos, t.water_block, l.time() + LIQUID_CHECK_DELAY, prio::NORMAL);
    }
}

/// `LiquidBlock.onPlace` bubble column check.
pub fn water_on_place<L: Lvl>(rs: &mut Rs, l: &L, st: u16, pos: BlockPos) {
    let t = t();
    if st == t.water_source {
        try_schedule_liquid(t, rs, l, pos, l.get(pos.offset(0, -1, 0)));
    }
}

/// `LiquidBlock.neighborChanged` bubble column check.
pub fn water_neighbor_changed<L: Lvl>(rs: &mut Rs, l: &L, st: u16, pos: BlockPos) {
    let t = t();
    if st == t.water_source {
        try_schedule_liquid(t, rs, l, pos, l.get(pos.offset(0, -1, 0)));
    }
}

/// `LiquidBlock.updateShape` bubble column check.
pub fn water_update_shape<L: Lvl>(rs: &mut Rs, l: &L, st: u16, pos: BlockPos, dir: u8, nst: u16) -> u16 {
    let t = t();
    if dir == DOWN && st == t.water_source {
        try_schedule_liquid(t, rs, l, pos, nst);
    }
    st
}

/// `LiquidBlock.tick`.
pub fn water_tick<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    let t = t();
    if st == t.water_source {
        let below = l.get(pos.offset(0, -1, 0));
        update_column(rs, l, pos, st, below);
    }
}

/// `BubbleColumnBlock.updateShape`.
pub fn bubble_update_shape<L: Lvl>(rs: &mut Rs, l: &L, st: u16, pos: BlockPos, dir: u8, nst: u16) -> u16 {
    let t = t();
    if !can_survive(t, l, pos) || dir == DOWN || (dir == UP && !is_bubble(t, nst) && can_occupy(t, nst)) {
        rs.schedule_at(pos, t.bubble_block, l.time() + BUBBLE_CHECK_PERIOD, prio::NORMAL);
    }
    st
}

/// `BubbleColumnBlock.tick`.
pub fn bubble_tick<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    let below = l.get(pos.offset(0, -1, 0));
    update_column(rs, l, pos, st, below);
}

#[cfg(test)]
mod tests {
    use super::super::testw::World;
    use super::*;
    use crate::game::redstone::engine::{fl, set_block, Lvl, Rs, UPDATE_LIMIT};

    fn st(s: &str) -> u16 {
        rine_data::get().blocks.parse_state(s).unwrap_or_else(|| panic!("state {s}"))
    }

    fn p(x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos::new(x, y, z)
    }

    #[test]
    fn soul_sand_creates_push_up_column_after_20_ticks() {
        let mut w = World::new();
        let mut rs = Rs::default();
        let water = st("minecraft:water[level=0]");
        let flowing = st("minecraft:water[level=1]");
        let push_up = st("minecraft:bubble_column[drag=false]");

        // 3 source water blocks, then flowing water above (must stop column).
        w.put(p(0, 64, 0), water);
        w.put(p(0, 65, 0), water);
        w.put(p(0, 66, 0), water);
        w.put(p(0, 67, 0), flowing);
        w.put(p(0, 68, 0), water);

        set_block(&mut rs, &mut w, p(0, 63, 0), st("minecraft:soul_sand"), fl::ALL, UPDATE_LIMIT);

        for _ in 0..19 {
            w.tick(&mut rs);
        }
        assert_eq!(w.get(p(0, 64, 0)), water, "must not convert before 20 ticks");

        w.tick(&mut rs);
        assert_eq!(w.get(p(0, 64, 0)), push_up);
        assert_eq!(w.get(p(0, 65, 0)), push_up);
        assert_eq!(w.get(p(0, 66, 0)), push_up);
        assert_eq!(w.get(p(0, 67, 0)), flowing, "column must stop at flowing water");
        assert_eq!(w.get(p(0, 68, 0)), water, "water above flowing water must not convert");
    }

    #[test]
    fn magma_block_creates_drag_down_column_and_stops_at_waterlogged_slab() {
        let mut w = World::new();
        let mut rs = Rs::default();
        let water = st("minecraft:water[level=0]");
        let slab = st("minecraft:oak_slab[type=bottom,waterlogged=true]");
        let drag_down = st("minecraft:bubble_column[drag=true]");

        w.put(p(0, 64, 0), water);
        w.put(p(0, 65, 0), slab);
        w.put(p(0, 66, 0), water);

        set_block(&mut rs, &mut w, p(0, 63, 0), st("minecraft:magma_block"), fl::ALL, UPDATE_LIMIT);
        for _ in 0..20 {
            w.tick(&mut rs);
        }
        assert_eq!(w.get(p(0, 64, 0)), drag_down);
        assert_eq!(w.get(p(0, 65, 0)), slab, "waterlogged slab is not a LiquidBlock");
        assert_eq!(w.get(p(0, 66, 0)), water);
    }

    #[test]
    fn removing_or_swapping_base_updates_column_after_5_ticks() {
        let mut w = World::new();
        let mut rs = Rs::default();
        let water = st("minecraft:water[level=0]");
        let push_up = st("minecraft:bubble_column[drag=false]");
        let drag_down = st("minecraft:bubble_column[drag=true]");

        w.put(p(0, 63, 0), st("minecraft:soul_sand"));
        w.put(p(0, 64, 0), push_up);
        w.put(p(0, 65, 0), push_up);
        w.put(p(0, 66, 0), push_up);

        // Swap soul_sand -> magma_block: flips entire column to drag=true after 5 ticks.
        set_block(&mut rs, &mut w, p(0, 63, 0), st("minecraft:magma_block"), fl::ALL, UPDATE_LIMIT);
        for _ in 0..4 {
            w.tick(&mut rs);
        }
        assert_eq!(w.get(p(0, 64, 0)), push_up);
        w.tick(&mut rs);
        assert_eq!(w.get(p(0, 64, 0)), drag_down);
        assert_eq!(w.get(p(0, 65, 0)), drag_down);
        assert_eq!(w.get(p(0, 66, 0)), drag_down);

        // Remove magma_block -> stone: reverts entire column to water[level=0] after 5 ticks.
        set_block(&mut rs, &mut w, p(0, 63, 0), st("minecraft:stone"), fl::ALL, UPDATE_LIMIT);
        for _ in 0..4 {
            w.tick(&mut rs);
        }
        assert_eq!(w.get(p(0, 64, 0)), drag_down);
        w.tick(&mut rs);
        assert_eq!(w.get(p(0, 64, 0)), water);
        assert_eq!(w.get(p(0, 65, 0)), water);
        assert_eq!(w.get(p(0, 66, 0)), water);
    }

    #[test]
    fn placing_water_above_extends_and_blocking_middle_reverts_upper_half() {
        let mut w = World::new();
        let mut rs = Rs::default();
        let water = st("minecraft:water[level=0]");
        let push_up = st("minecraft:bubble_column[drag=false]");

        w.put(p(0, 63, 0), st("minecraft:soul_sand"));
        w.put(p(0, 64, 0), push_up);
        w.put(p(0, 65, 0), push_up);

        // Place new water sources on top of the column: extends after 5 ticks.
        w.put(p(0, 67, 0), water);
        set_block(&mut rs, &mut w, p(0, 66, 0), water, fl::ALL, UPDATE_LIMIT);
        for _ in 0..4 {
            w.tick(&mut rs);
        }
        assert_eq!(w.get(p(0, 66, 0)), water);
        w.tick(&mut rs);
        assert_eq!(w.get(p(0, 66, 0)), push_up);
        assert_eq!(w.get(p(0, 67, 0)), push_up);

        // Place stone in the middle at y=65: upper half reverts after 5 ticks, lower stays.
        set_block(&mut rs, &mut w, p(0, 65, 0), st("minecraft:stone"), fl::ALL, UPDATE_LIMIT);
        for _ in 0..5 {
            w.tick(&mut rs);
        }
        assert_eq!(w.get(p(0, 64, 0)), push_up);
        assert_eq!(w.get(p(0, 66, 0)), water);
        assert_eq!(w.get(p(0, 67, 0)), water);
    }

    #[test]
    fn observer_detects_bubble_column_conversion() {
        let mut w = World::new();
        let mut rs = Rs::default();
        let water = st("minecraft:water[level=0]");
        // Observer at (1, 65, 0) facing west (toward (0, 65, 0)).
        w.put(p(1, 65, 0), st("minecraft:observer[facing=west,powered=false]"));
        w.put(p(0, 64, 0), water);
        w.put(p(0, 65, 0), water);

        set_block(&mut rs, &mut w, p(0, 63, 0), st("minecraft:soul_sand"), fl::ALL, UPDATE_LIMIT);
        for _ in 0..20 {
            w.tick(&mut rs);
        }
        assert_eq!(w.get(p(0, 65, 0)), st("minecraft:bubble_column[drag=false]"));
        // Observer schedules a 2-tick pulse when `updateShape` fires via `UPDATE_CLIENTS`.
        w.tick(&mut rs);
        w.tick(&mut rs);
        assert_eq!(w.get(p(1, 65, 0)), st("minecraft:observer[facing=west,powered=true]"));
    }
    #[test]
    fn load_scan_detects_and_schedules_saved_chunk_bubble_columns() {
        rine_data::init();
        let water = st("minecraft:water[level=0]");
        let flowing = st("minecraft:water[level=1]");
        let magma = st("minecraft:magma_block");
        let soul_sand = st("minecraft:soul_sand");
        let drag_down = st("minecraft:bubble_column[drag=true]");
        let push_up = st("minecraft:bubble_column[drag=false]");

        let mut chunk = rine_world::Chunk::new(rine_world::ChunkPos::new(1, -1));
        // Magma at section boundary y=15 with water sources at y=16..=17.
        chunk.set(3, 15, 4, magma);
        chunk.set(3, 16, 4, water);
        chunk.set(3, 17, 4, water);
        // Soul sand at y=40 with water sources at y=41..=42.
        chunk.set(7, 40, 8, soul_sand);
        chunk.set(7, 41, 8, water);
        chunk.set(7, 42, 8, water);
        // Magma with flowing water above must NOT be scheduled.
        chunk.set(9, 40, 9, magma);
        chunk.set(9, 41, 9, flowing);
        // Already converted bubble column must NOT be scheduled.
        chunk.set(10, 40, 10, soul_sand);
        chunk.set(10, 41, 10, push_up);

        let scan = crate::game::redstone::load_scan(&chunk);
        let magma_above = p(16 + 3, 16, -16 + 4);
        let soul_above = p(16 + 7, 41, -16 + 8);
        assert_eq!(scan.bubbles.len(), 2);
        assert!(scan.bubbles.contains(&magma_above));
        assert!(scan.bubbles.contains(&soul_above));

        // Feed scanned positions into the engine with vanilla 20-tick delay.
        let mut w = World::new();
        let mut rs = Rs::default();
        w.put(p(19, 15, -12), magma);
        w.put(p(19, 16, -12), water);
        w.put(p(19, 17, -12), water);
        w.put(p(23, 40, -8), soul_sand);
        w.put(p(23, 41, -8), water);
        w.put(p(23, 42, -8), water);

        let water_block = water_block_id();
        for bp in scan.bubbles {
            rs.schedule_at(bp, water_block, w.time() + BUBBLE_COLUMN_CHECK_DELAY, prio::NORMAL);
        }
        for _ in 0..19 {
            w.tick(&mut rs);
        }
        assert_eq!(w.get(magma_above), water);
        assert_eq!(w.get(soul_above), water);
        w.tick(&mut rs);
        assert_eq!(w.get(p(19, 16, -12)), drag_down);
        assert_eq!(w.get(p(19, 17, -12)), drag_down);
        assert_eq!(w.get(p(23, 41, -8)), push_up);
        assert_eq!(w.get(p(23, 42, -8)), push_up);
    }
}
