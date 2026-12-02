//! Tripwire and tripwire hook mechanics (`TripWireBlock`, `TripWireHookBlock`).

use super::data::*;
use rine_protocol::BlockPos;

const WIRE_DIST_MAX: i32 = 42;
const RECHECK_PERIOD: u32 = 10;

/// Zero-cost world access for tripwire & hook updates, breaking any dependency on `engine`.
pub trait Host {
    fn get(&self, pos: BlockPos) -> u16;
    fn set_block(&mut self, pos: BlockPos, st: u16);
    fn schedule_tick(&mut self, pos: BlockPos, blk: u16, delay: u32);
    fn has_scheduled_tick(&self, pos: BlockPos, blk: u16) -> bool;
    fn update_neighbors(&mut self, pos: BlockPos, blk: u16);
    fn has_trigger_entity(&self, min: [f64; 3], max: [f64; 3]) -> bool;
    fn sound(&mut self, name: &str, pos: BlockPos, vol: f32, pitch: f32);
    fn rand(&mut self) -> f32;
}

/// Read-only block lookup for placement queries.
pub trait BlockView {
    fn get(&self, pos: BlockPos) -> u16;
}

#[inline]
const fn side_prop(d: u8) -> P {
    match d {
        NORTH => P::North,
        EAST => P::East,
        SOUTH => P::South,
        _ => P::West,
    }
}

#[inline]
const fn rel(p: BlockPos, d: u8) -> BlockPos {
    match d {
        DOWN => BlockPos::new(p.x, p.y - 1, p.z),
        UP => BlockPos::new(p.x, p.y + 1, p.z),
        NORTH => BlockPos::new(p.x, p.y, p.z - 1),
        SOUTH => BlockPos::new(p.x, p.y, p.z + 1),
        WEST => BlockPos::new(p.x - 1, p.y, p.z),
        _ => BlockPos::new(p.x + 1, p.y, p.z),
    }
}

#[inline]
const fn rel_n(p: BlockPos, d: u8, n: i32) -> BlockPos {
    match d {
        DOWN => BlockPos::new(p.x, p.y - n, p.z),
        UP => BlockPos::new(p.x, p.y + n, p.z),
        NORTH => BlockPos::new(p.x, p.y, p.z - n),
        SOUTH => BlockPos::new(p.x, p.y, p.z + n),
        WEST => BlockPos::new(p.x - n, p.y, p.z),
        _ => BlockPos::new(p.x + n, p.y, p.z),
    }
}

#[inline]
pub fn wire_bounds(pos: BlockPos, st: u16) -> ([f64; 3], [f64; 3]) {
    let x = pos.x as f64;
    let y = pos.y as f64;
    let z = pos.z as f64;
    if on(st, P::Attached) {
        ([x, y + 1.0 / 16.0, z], [x + 1.0, y + 2.5 / 16.0, z + 1.0])
    } else {
        ([x, y, z], [x + 1.0, y + 0.5, z + 1.0])
    }
}

#[inline]
fn should_connect_to(nst: u16, dir: u8) -> bool {
    let ids = &t().ids;
    let b = block(nst);
    if b == ids.tripwire_hook {
        get(nst, P::Facing) == opposite(dir)
    } else {
        b == ids.tripwire
    }
}

/// `TripWireBlock.getStateForPlacement`.
pub fn wire_placement<V: BlockView>(v: &V, pos: BlockPos) -> u16 {
    let mut s = t().ids.tripwire_default;
    for d in HORIZONTAL {
        s = setb(s, side_prop(d), should_connect_to(v.get(rel(pos, d)), d));
    }
    s
}

/// `TripWireBlock.updateShape`.
#[inline]
pub fn wire_update_shape(st: u16, dir: u8, nst: u16) -> u16 {
    if axis(dir) != 0 {
        setb(st, side_prop(dir), should_connect_to(nst, dir))
    } else {
        st
    }
}

/// `TripWireBlock.updateSource`.
pub fn wire_update_source<H: Host>(h: &mut H, pos: BlockPos, st: u16) {
    let ids = &t().ids;
    for dir in [SOUTH, WEST] {
        for i in 1..WIRE_DIST_MAX {
            let test_pos = rel_n(pos, dir, i);
            let b = h.get(test_pos);
            if block(b) == ids.tripwire_hook {
                if get(b, P::Facing) == opposite(dir) {
                    calculate_state(h, test_pos, b, false, true, i, Some(st));
                }
                break;
            }
            if block(b) != ids.tripwire {
                break;
            }
        }
    }
}

/// `TripWireBlock.affectNeighborsAfterRemoval`.
#[inline]
pub fn wire_after_removal<H: Host>(h: &mut H, st: u16, pos: BlockPos, piston: bool) {
    if !piston {
        wire_update_source(h, pos, setb(st, P::Powered, true));
    }
}

/// `TripWireBlock.entityInside`.
#[inline]
pub fn wire_entity_inside<H: Host>(h: &mut H, pos: BlockPos, st: u16) {
    if !on(st, P::Powered) && !h.has_scheduled_tick(pos, block(st)) {
        check_pressed(h, pos, st);
    }
}

/// `TripWireBlock.tick`.
#[inline]
pub fn wire_tick<H: Host>(h: &mut H, pos: BlockPos, st: u16) {
    if on(st, P::Powered) {
        check_pressed(h, pos, st);
    }
}

fn check_pressed<H: Host>(h: &mut H, pos: BlockPos, mut st: u16) {
    let was_pressed = on(st, P::Powered);
    let (min, max) = wire_bounds(pos, st);
    let should_be_pressed = h.has_trigger_entity(min, max);
    if should_be_pressed != was_pressed {
        st = setb(st, P::Powered, should_be_pressed);
        h.set_block(pos, st);
        wire_update_source(h, pos, st);
    }
    if should_be_pressed {
        h.schedule_tick(pos, block(st), RECHECK_PERIOD);
    } else if was_pressed {
        h.schedule_tick(pos, block(st), 1);
    }
}

/// `TripWireHookBlock.canSurvive`.
#[inline]
pub fn hook_can_survive<V: BlockView>(v: &V, st: u16, pos: BlockPos) -> bool {
    let dir = get(st, P::Facing);
    axis(dir) != 0 && sturdy(v.get(rel(pos, opposite(dir))), dir)
}

/// `TripWireHookBlock.getStateForPlacement` (`Direction.orderedByNearest` horizontal slice).
pub fn hook_placement<V: BlockView>(v: &V, st: u16, pos: BlockPos, yaw: f32) -> Option<u16> {
    let yaw_rad = -yaw * (std::f32::consts::PI / 180.0);
    let (yaw_sin, yaw_cos) = yaw_rad.sin_cos();
    let ax = if yaw_sin > 0.0 { EAST } else { WEST };
    let az = if yaw_cos > 0.0 { SOUTH } else { NORTH };
    let dirs = if yaw_sin.abs() > yaw_cos.abs() {
        [ax, az, opposite(az), opposite(ax)]
    } else {
        [az, ax, opposite(ax), opposite(az)]
    };
    let base = setb(setb(st, P::Powered, false), P::Attached, false);
    for d in dirs {
        let cand = set(base, P::Facing, opposite(d));
        if hook_can_survive(v, cand, pos) {
            return Some(cand);
        }
    }
    None
}

/// `TripWireHookBlock.updateShape`.
#[inline]
pub fn hook_update_shape<V: BlockView>(v: &V, st: u16, pos: BlockPos, dir: u8) -> u16 {
    if opposite(dir) == get(st, P::Facing) && !hook_can_survive(v, st, pos) {
        t().ids.air_state
    } else {
        st
    }
}

/// `TripWireHookBlock.setPlacedBy`.
#[inline]
pub fn hook_placed_by<H: Host>(h: &mut H, pos: BlockPos, st: u16) {
    calculate_state(h, pos, st, false, false, -1, None);
}

/// `TripWireHookBlock.tick`.
#[inline]
pub fn hook_tick<H: Host>(h: &mut H, pos: BlockPos, st: u16) {
    calculate_state(h, pos, st, false, true, -1, None);
}

/// `TripWireHookBlock.affectNeighborsAfterRemoval`.
#[inline]
pub fn hook_after_removal<H: Host>(h: &mut H, st: u16, pos: BlockPos, piston: bool) {
    if !piston {
        on_removed(h, st, pos);
    }
}

fn on_removed<H: Host>(h: &mut H, st: u16, pos: BlockPos) {
    let attached = on(st, P::Attached);
    let powered = on(st, P::Powered);
    if attached || powered {
        calculate_state(h, pos, st, true, false, -1, None);
    }
    if powered {
        notify_neighbors(h, block(st), pos, get(st, P::Facing));
    }
}

fn notify_neighbors<H: Host>(h: &mut H, blk: u16, pos: BlockPos, dir: u8) {
    let front = opposite(dir);
    h.update_neighbors(pos, blk);
    h.update_neighbors(rel(pos, front), blk);
}

fn emit_state<H: Host>(h: &mut H, pos: BlockPos, attached: bool, powered: bool, was_attached: bool, was_powered: bool) {
    if powered && !was_powered {
        h.sound("block.tripwire.click_on", pos, 0.4, 0.6);
    } else if !powered && was_powered {
        h.sound("block.tripwire.click_off", pos, 0.4, 0.5);
    } else if attached && !was_attached {
        h.sound("block.tripwire.attach", pos, 0.4, 0.7);
    } else if !attached && was_attached {
        let pitch = 1.2 / (h.rand() * 0.2 + 0.9);
        h.sound("block.tripwire.detach", pos, 0.4, pitch);
    }
}

/// `TripWireHookBlock.calculateState`.
#[allow(clippy::too_many_arguments)]
pub fn calculate_state<H: Host>(
    h: &mut H,
    pos: BlockPos,
    st: u16,
    is_being_destroyed: bool,
    can_update: bool,
    wire_source: i32,
    wire_source_state: Option<u16>,
) {
    let direction = get(st, P::Facing);
    if axis(direction) == 0 {
        return;
    }
    let was_attached = on(st, P::Attached);
    let was_powered = on(st, P::Powered);
    let ids = &t().ids;
    let blk = ids.tripwire_hook;
    let mut attached = !is_being_destroyed;
    let mut powered = false;
    let mut receiver_pos = 0i32;
    let mut wire_states = [0u16; WIRE_DIST_MAX as usize];

    for i in 1..WIRE_DIST_MAX {
        let test_pos = rel_n(pos, direction, i);
        let mut wire_state = h.get(test_pos);
        if block(wire_state) == ids.tripwire_hook {
            if get(wire_state, P::Facing) == opposite(direction) {
                receiver_pos = i;
            }
            break;
        }
        if block(wire_state) != ids.tripwire && i != wire_source {
            wire_states[i as usize] = 0;
            attached = false;
        } else {
            if i == wire_source {
                if let Some(ws) = wire_source_state {
                    wire_state = ws;
                }
            }
            let wire_armed = !on(wire_state, P::Disarmed);
            let wire_powered = on(wire_state, P::Powered);
            powered |= wire_armed && wire_powered;
            wire_states[i as usize] = wire_state;
            if i == wire_source {
                h.schedule_tick(pos, blk, RECHECK_PERIOD);
                attached &= wire_armed;
            }
        }
    }

    attached &= receiver_pos > 1;
    powered &= attached;
    let new_state = setb(setb(ids.tripwire_hook_default, P::Attached, attached), P::Powered, powered);

    if receiver_pos > 0 {
        let test_pos = rel_n(pos, direction, receiver_pos);
        let opp = opposite(direction);
        h.set_block(test_pos, set(new_state, P::Facing, opp));
        notify_neighbors(h, blk, test_pos, opp);
        if block(h.get(pos)) != ids.tripwire_hook {
            on_removed(h, new_state, pos);
            return;
        }
        emit_state(h, test_pos, attached, powered, was_attached, was_powered);
    }

    emit_state(h, pos, attached, powered, was_attached, was_powered);
    if !is_being_destroyed {
        h.set_block(pos, set(new_state, P::Facing, direction));
        if can_update {
            notify_neighbors(h, blk, pos, direction);
        }
    }

    if was_attached != attached {
        for i in 1..receiver_pos {
            let test_pos = rel_n(pos, direction, i);
            let wire_data = wire_states[i as usize];
            if wire_data != 0 {
                let cur_blk = block(h.get(test_pos));
                if cur_blk == ids.tripwire || cur_blk == ids.tripwire_hook {
                    h.set_block(test_pos, setb(wire_data, P::Attached, attached));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::redstone::engine::{self, Lvl, Rs};
    use ahash::AHashMap;

    #[derive(Default)]
    struct MockLvl {
        cells: AHashMap<BlockPos, u16>,
        entities: Vec<([f64; 3], [f64; 3])>,
        sounds: Vec<(String, BlockPos)>,
        time: u64,
        rng: u64,
    }

    impl MockLvl {
        fn new() -> Self {
            rine_data::init();
            Self { rng: 12345, ..Default::default() }
        }
    }

    impl BlockView for MockLvl {
        fn get(&self, p: BlockPos) -> u16 {
            self.cells.get(&p).copied().unwrap_or(0)
        }
    }

    impl Lvl for MockLvl {
        fn get(&self, p: BlockPos) -> u16 {
            self.cells.get(&p).copied().unwrap_or(0)
        }
        fn loaded(&self, _p: BlockPos) -> bool {
            true
        }
        fn raw_set(&mut self, p: BlockPos, st: u16) -> u16 {
            self.cells.insert(p, st).unwrap_or(0)
        }
        fn time(&self) -> u64 {
            self.time
        }
        fn day_time(&self) -> i64 {
            6000
        }
        fn sky_light(&self, _p: BlockPos) -> u8 {
            15
        }
        fn level_event(&mut self, _ev: i32, _p: BlockPos, _data: i32) {}
        fn sound(&mut self, name: &str, p: BlockPos, _vol: f32, _pitch: f32, _cat: i32, _skip_actor: bool) {
            self.sounds.push((name.to_string(), p));
        }
        fn block_event_packet(&mut self, _p: BlockPos, _b: u16, _a: u8, _bb: u8) {}
        fn drop_block(&mut self, _p: BlockPos, _st: u16) {}
        fn prime_tnt(&mut self, _p: BlockPos) {}
        fn count_entities(&self, min: [f64; 3], max: [f64; 3], _living_only: bool) -> usize {
            self.entities
                .iter()
                .filter(|(a, b)| a[0] < max[0] && b[0] > min[0] && a[1] < max[1] && b[1] > min[1] && a[2] < max[2] && b[2] > min[2])
                .count()
        }
        fn container_signal(&self, _p: BlockPos, _st: u16) -> Option<u8> {
            None
        }
        fn chest_viewers(&self, _p: BlockPos) -> u8 {
            0
        }
        fn rand(&mut self) -> f32 {
            self.rng = self.rng.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((self.rng >> 40) as f32) / (1u64 << 24) as f32
        }
    }

    fn st(s: &str) -> u16 {
        rine_data::init();
        rine_data::get().blocks.parse_state(s).unwrap_or_else(|| panic!("state {s}"))
    }

    fn at(x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos::new(x, y, z)
    }

    fn place_hook(rs: &mut Rs, l: &mut MockLvl, p: BlockPos, yaw: f32) -> Option<u16> {
        let s = hook_placement(l, st("tripwire_hook"), p, yaw)?;
        let old = l.raw_set(p, s);
        engine::external_set(rs, l, p, old, s);
        engine::placed_by(rs, l, p);
        Some(BlockView::get(l, p))
    }

    fn place_wire(rs: &mut Rs, l: &mut MockLvl, p: BlockPos) -> u16 {
        let s = engine::placement_state(rs, l, p, st("tripwire"));
        let old = l.raw_set(p, s);
        engine::external_set(rs, l, p, old, s);
        engine::placed_by(rs, l, p);
        BlockView::get(l, p)
    }

    fn tick_n(rs: &mut Rs, l: &mut MockLvl, n: u32) {
        for _ in 0..n {
            l.time += 1;
            engine::run_block_ticks(rs, l);
        }
    }

    #[test]
    fn hook_placement_uses_nearest_horizontal_and_requires_sturdy_support() {
        let l = MockLvl::new();
        assert_eq!(hook_placement(&l, st("tripwire_hook"), at(0, 1, 0), 0.0), None);

        let mut l = MockLvl::new();
        l.cells.insert(at(0, 1, 1), st("stone"));
        // yaw=0 looks south (+z), opposite of south is north (-z)
        let s = hook_placement(&l, st("tripwire_hook"), at(0, 1, 0), 0.0).expect("survives on south stone");
        assert_eq!(get(s, P::Facing), NORTH);

        // With both south and west sturdy blocks, yaw=60 looks more west than south -> attaches to west (facing east)
        l.cells.insert(at(-1, 1, 0), st("stone"));
        let s2 = hook_placement(&l, st("tripwire_hook"), at(0, 1, 0), 60.0).expect("attaches to west");
        assert_eq!(get(s2, P::Facing), EAST);
    }

    #[test]
    fn tripwire_line_attaches_powers_rechecks_and_max_distance() {
        let mut rs = Rs::default();
        let mut l = MockLvl::new();
        l.cells.insert(at(0, 1, 0), st("stone"));
        l.cells.insert(at(5, 1, 0), st("stone"));
        l.cells.insert(at(0, 0, 0), st("stone"));

        let h1 = place_hook(&mut rs, &mut l, at(1, 1, 0), 90.0).expect("west stone -> facing east");
        assert_eq!(get(h1, P::Facing), EAST);
        assert!(!on(h1, P::Attached));

        for x in 2..=3 {
            place_wire(&mut rs, &mut l, at(x, 1, 0));
        }
        let h2 = place_hook(&mut rs, &mut l, at(4, 1, 0), 270.0).expect("east stone -> facing west");
        assert_eq!(get(h2, P::Facing), WEST);

        // Hooks and wires must attach, and adjacent wire connections must update
        assert!(on(BlockView::get(&l, at(1, 1, 0)), P::Attached));
        assert!(on(BlockView::get(&l, at(4, 1, 0)), P::Attached));
        assert!(on(BlockView::get(&l, at(2, 1, 0)), P::Attached));
        assert!(on(BlockView::get(&l, at(2, 1, 0)), P::West));
        assert!(on(BlockView::get(&l, at(2, 1, 0)), P::East));
        assert!(on(BlockView::get(&l, at(3, 1, 0)), P::Attached));

        // Entity intersects attached tripwire shape [1/16, 2.5/16]
        l.entities.push(([2.2, 1.08, 0.2], [2.8, 1.9, 0.8]));
        engine::entity_inside(&mut rs, &mut l, at(2, 1, 0));

        assert!(on(BlockView::get(&l, at(2, 1, 0)), P::Powered));
        assert!(on(BlockView::get(&l, at(1, 1, 0)), P::Powered));
        assert!(on(BlockView::get(&l, at(4, 1, 0)), P::Powered));
        // Direct signal into supporting stone block at (0, 1, 0) and weak signal to stone below (0, 0, 0)
        assert_eq!(engine::direct_signal(&rs, &l, at(1, 1, 0), EAST), 15);
        assert!(engine::has_neighbor_signal(&rs, &l, at(0, 1, 0)));
        assert!(engine::has_neighbor_signal(&rs, &l, at(0, 0, 0)));

        // Still inside after 10 ticks -> stays powered
        tick_n(&mut rs, &mut l, 10);
        assert!(on(BlockView::get(&l, at(2, 1, 0)), P::Powered));
        assert!(on(BlockView::get(&l, at(1, 1, 0)), P::Powered));

        // Entity leaves -> stays powered until 10-tick recheck completes
        l.entities.clear();
        tick_n(&mut rs, &mut l, 9);
        assert!(on(BlockView::get(&l, at(2, 1, 0)), P::Powered));
        tick_n(&mut rs, &mut l, 1);
        assert!(!on(BlockView::get(&l, at(2, 1, 0)), P::Powered));
        assert!(!on(BlockView::get(&l, at(1, 1, 0)), P::Powered));
        assert!(!on(BlockView::get(&l, at(4, 1, 0)), P::Powered));
        assert!(on(BlockView::get(&l, at(1, 1, 0)), P::Attached));
        assert!(on(BlockView::get(&l, at(4, 1, 0)), P::Attached));
    }

    #[test]
    fn breaking_wire_without_shears_pulses_10_ticks_then_detaches() {
        let mut rs = Rs::default();
        let mut l = MockLvl::new();
        l.cells.insert(at(0, 1, 0), st("stone"));
        l.cells.insert(at(4, 1, 0), st("stone"));
        place_hook(&mut rs, &mut l, at(1, 1, 0), 90.0).unwrap();
        place_wire(&mut rs, &mut l, at(2, 1, 0));
        place_hook(&mut rs, &mut l, at(3, 1, 0), 270.0).unwrap();
        assert!(on(BlockView::get(&l, at(1, 1, 0)), P::Attached));

        // Break middle tripwire without disarming -> hooks pulse powered=true for 10 ticks
        engine::remove_block(&mut rs, &mut l, at(2, 1, 0), false);
        assert!(on(BlockView::get(&l, at(1, 1, 0)), P::Powered));
        assert!(on(BlockView::get(&l, at(3, 1, 0)), P::Powered));
        tick_n(&mut rs, &mut l, 9);
        assert!(on(BlockView::get(&l, at(1, 1, 0)), P::Powered));
        tick_n(&mut rs, &mut l, 1);
        assert!(!on(BlockView::get(&l, at(1, 1, 0)), P::Powered));
        assert!(!on(BlockView::get(&l, at(1, 1, 0)), P::Attached));
        assert!(!on(BlockView::get(&l, at(3, 1, 0)), P::Powered));
        assert!(!on(BlockView::get(&l, at(3, 1, 0)), P::Attached));
    }

    #[test]
    fn max_tripwire_length_40_attaches_and_41_does_not() {
        let mut rs = Rs::default();
        let mut l = MockLvl::new();
        l.cells.insert(at(0, 1, 0), st("stone"));
        l.cells.insert(at(43, 1, 0), st("stone"));
        place_hook(&mut rs, &mut l, at(1, 1, 0), 90.0).unwrap();
        for x in 2..=41 {
            place_wire(&mut rs, &mut l, at(x, 1, 0));
        }
        place_hook(&mut rs, &mut l, at(42, 1, 0), 270.0).unwrap();
        assert!(on(BlockView::get(&l, at(1, 1, 0)), P::Attached), "40 wire blocks (receiverPos=41) must attach");
        assert!(on(BlockView::get(&l, at(42, 1, 0)), P::Attached));

        let mut rs2 = Rs::default();
        let mut l2 = MockLvl::new();
        l2.cells.insert(at(0, 1, 0), st("stone"));
        l2.cells.insert(at(44, 1, 0), st("stone"));
        place_hook(&mut rs2, &mut l2, at(1, 1, 0), 90.0).unwrap();
        for x in 2..=42 {
            place_wire(&mut rs2, &mut l2, at(x, 1, 0));
        }
        place_hook(&mut rs2, &mut l2, at(43, 1, 0), 270.0).unwrap();
        assert!(!on(BlockView::get(&l2, at(1, 1, 0)), P::Attached), "41 wire blocks (receiverPos=42) must not attach");
    }
}
