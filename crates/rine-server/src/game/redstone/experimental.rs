//! Vanilla 26.3 `ExperimentalRedstoneWireEvaluator` and `Orientation`
//! (`net.minecraft.world.level.redstone.ExperimentalRedstoneWireEvaluator`, `Orientation`).
//!
//! Activated when the `redstone_experiments` feature flag is enabled on the level
//! (off by default in Vanilla 26.3). Pure leaf module: only depends on `super::data`
//! and never introduces cycles with `redstone::engine`.

use super::data::{opposite, step, ALL, DOWN, EAST, NORTH, SOUTH, UP, WEST};
use ahash::AHashMap;
use rine_protocol::BlockPos;
use std::collections::VecDeque;
use std::sync::OnceLock;

/// `Orientation.SideBias` (`LEFT = 0`, `RIGHT = 1`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[repr(u8)]
pub enum SideBias {
    Left = 0,
    Right = 1,
}

impl SideBias {
    #[inline]
    pub const fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// Direction axis matching `Direction.Axis` (`Y = 0`, `Z = 1`, `X = 2`, same as `data::axis`).
#[inline]
const fn axis_of(d: u8) -> u8 {
    match d {
        DOWN | UP => 0,
        NORTH | SOUTH => 1,
        _ => 2,
    }
}

/// `Direction.AxisDirection.ordinal()` in Vanilla: `POSITIVE = 0` (`UP`, `SOUTH`, `EAST`), `NEGATIVE = 1` (`DOWN`, `NORTH`, `WEST`).
#[inline]
const fn axis_dir_ord(d: u8) -> usize {
    match d {
        UP | SOUTH | EAST => 0,
        _ => 1,
    }
}

#[inline]
const fn unit_vec(d: u8) -> (i32, i32, i32) {
    match d {
        DOWN => (0, -1, 0),
        UP => (0, 1, 0),
        NORTH => (0, 0, -1),
        SOUTH => (0, 0, 1),
        WEST => (-1, 0, 0),
        _ => (1, 0, 0),
    }
}

#[inline]
const fn nearest_dir(x: i32, y: i32, z: i32) -> u8 {
    if y > 0 {
        UP
    } else if y < 0 {
        DOWN
    } else if z < 0 {
        NORTH
    } else if z > 0 {
        SOUTH
    } else if x < 0 {
        WEST
    } else {
        EAST
    }
}

/// Exact Vanilla `Orientation.generateIndex(up, front, sideBias)` (`0..48`).
#[inline]
pub const fn generate_index(up: u8, front: u8, side_bias: SideBias) -> u8 {
    let up_ax = axis_of(up);
    let front_ax = axis_of(front);
    let front_axis_key: usize = if up_ax == 0 {
        if front_ax == 2 { 1 } else { 0 }
    } else if front_ax == 0 {
        1
    } else {
        0
    };
    let front_key = (front_axis_key << 1) | axis_dir_ord(front);
    ((((up as usize) << 2) + front_key) << 1) as u8 + (side_bias as u8)
}

/// Compact handle to one of the 48 precomputed Vanilla `Orientation` values.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Orientation(u8);

struct OrientationEntry {
    up: u8,
    front: u8,
    side: u8,
    side_bias: SideBias,
    neighbors: [u8; 6],
    horizontal: [u8; 4],
    vertical: [u8; 2],
    with_front: [u8; 6],
    with_up: [u8; 6],
    with_side_bias: [u8; 2],
}

fn table() -> &'static [OrientationEntry; 48] {
    static T: OnceLock<[OrientationEntry; 48]> = OnceLock::new();
    T.get_or_init(|| {
        let mut entries: Vec<Option<OrientationEntry>> = (0..48).map(|_| None).collect();
        for up in ALL {
            for front in ALL {
                if axis_of(up) == axis_of(front) {
                    continue;
                }
                for bias in [SideBias::Left, SideBias::Right] {
                    let idx = generate_index(up, front, bias) as usize;
                    let (fx, fy, fz) = unit_vec(front);
                    let (ux, uy, uz) = unit_vec(up);
                    // front.cross(up)
                    let cx = fy * uz - fz * uy;
                    let cy = fz * ux - fx * uz;
                    let cz = fx * uy - fy * ux;
                    let right = nearest_dir(cx, cy, cz);
                    let side = match bias {
                        SideBias::Right => right,
                        SideBias::Left => opposite(right),
                    };
                    let neighbors = [opposite(front), front, side, opposite(side), opposite(up), up];
                    let mut horizontal = [0u8; 4];
                    let mut vertical = [0u8; 2];
                    let (mut hi, mut vi) = (0usize, 0usize);
                    for d in neighbors {
                        if axis_of(d) == axis_of(up) {
                            vertical[vi] = d;
                            vi += 1;
                        } else {
                            horizontal[hi] = d;
                            hi += 1;
                        }
                    }
                    let mut with_front = [0u8; 6];
                    for facing in ALL {
                        let new_up = if facing == up {
                            opposite(front)
                        } else if facing == opposite(up) {
                            front
                        } else {
                            up
                        };
                        with_front[facing as usize] = generate_index(new_up, facing, bias);
                    }
                    let mut with_up = [0u8; 6];
                    for facing in ALL {
                        let new_front = if facing == front {
                            opposite(up)
                        } else if facing == opposite(front) {
                            up
                        } else {
                            front
                        };
                        with_up[facing as usize] = generate_index(facing, new_front, bias);
                    }
                    let with_side_bias = [
                        generate_index(up, front, SideBias::Left),
                        generate_index(up, front, SideBias::Right),
                    ];
                    entries[idx] = Some(OrientationEntry {
                        up,
                        front,
                        side,
                        side_bias: bias,
                        neighbors,
                        horizontal,
                        vertical,
                        with_front,
                        with_up,
                        with_side_bias,
                    });
                }
            }
        }
        let mut out: Vec<OrientationEntry> = Vec::with_capacity(48);
        for slot in entries {
            if let Some(e) = slot {
                out.push(e);
            }
        }
        out.try_into().ok().unwrap_or_else(|| unreachable!("all 48 orientations exist"))
    })
}

impl Orientation {
    #[inline]
    pub fn of(up: u8, front: u8, side_bias: SideBias) -> Self {
        debug_assert_ne!(axis_of(up), axis_of(front));
        Self(generate_index(up, front, side_bias))
    }

    #[inline]
    pub fn from_index(index: u8) -> Self {
        Self(index % 48)
    }

    #[inline]
    pub fn index(self) -> u8 {
        self.0
    }

    #[inline]
    pub fn up(self) -> u8 {
        table()[self.0 as usize].up
    }

    #[inline]
    pub fn front(self) -> u8 {
        table()[self.0 as usize].front
    }

    #[inline]
    pub fn side(self) -> u8 {
        table()[self.0 as usize].side
    }

    #[inline]
    pub fn side_bias(self) -> SideBias {
        table()[self.0 as usize].side_bias
    }

    #[inline]
    pub fn directions(self) -> [u8; 6] {
        table()[self.0 as usize].neighbors
    }

    #[inline]
    pub fn horizontal_directions(self) -> [u8; 4] {
        table()[self.0 as usize].horizontal
    }

    #[inline]
    pub fn vertical_directions(self) -> [u8; 2] {
        table()[self.0 as usize].vertical
    }

    #[inline]
    pub fn with_front(self, front: u8) -> Self {
        Self(table()[self.0 as usize].with_front[front as usize])
    }

    #[inline]
    pub fn with_up(self, up: u8) -> Self {
        Self(table()[self.0 as usize].with_up[up as usize])
    }

    #[inline]
    pub fn with_front_preserve_up(self, front: u8) -> Self {
        if axis_of(front) == axis_of(self.up()) {
            self
        } else {
            self.with_front(front)
        }
    }

    #[inline]
    pub fn with_side_bias(self, bias: SideBias) -> Self {
        Self(table()[self.0 as usize].with_side_bias[bias as usize])
    }

    #[inline]
    pub fn with_mirror(self) -> Self {
        self.with_side_bias(self.side_bias().opposite())
    }

    #[inline]
    pub fn with_front_adjust_side_bias(self, front: u8) -> Self {
        let wf = self.with_front(front);
        if self.front() == wf.side() { wf.with_mirror() } else { wf }
    }
}

/// `ExperimentalRedstoneUtils.initialOrientation`.
#[inline]
pub fn initial_orientation(front: Option<u8>, up: Option<u8>, rand_idx: u8) -> Orientation {
    let mut o = Orientation::from_index(rand_idx);
    if let Some(f) = front {
        o = o.with_front(f);
    }
    if let Some(u) = up {
        o = o.with_up(u);
    }
    o
}

#[inline]
fn pack(o: Orientation, power: u8) -> u16 {
    (u16::from(o.index()) << 4) | u16::from(power & 15)
}

#[inline]
fn unpack_orientation(packed: u16) -> Orientation {
    Orientation::from_index((packed >> 4) as u8)
}

#[inline]
fn unpack_power(packed: u16) -> u8 {
    (packed & 15) as u8
}

/// Host interface implemented by `redstone::engine` (and in-memory test worlds).
pub trait WireEvalHost {
    fn get_block(&self, pos: BlockPos) -> u16;
    fn is_wire(&self, state: u16) -> bool;
    fn wire_power(&self, state: u16) -> u8;
    fn is_wire_connected(&self, state: u16, dir: u8) -> bool;
    fn is_conductor(&self, state: u16, pos: BlockPos) -> bool;
    /// Non-wire block signal into `pos` (`RedstoneWireEvaluator.getBlockSignal`).
    fn block_signal(&mut self, pos: BlockPos) -> u8;
    fn set_wire_power(&mut self, pos: BlockPos, state: u16, power: u8, skip_wire_shape: bool);
    fn notify_neighbor(&mut self, pos: BlockPos, orientation: Orientation);
    fn rand_orientation_index(&mut self) -> u8;
}

/// Reusable scratch buffers for `ExperimentalRedstoneWireEvaluator` (zero per-update heap churn).
#[derive(Default)]
pub struct ExperimentalWireEvaluator {
    wires_to_turn_off: VecDeque<BlockPos>,
    wires_to_turn_on: VecDeque<BlockPos>,
    in_turn_off: ahash::AHashSet<BlockPos>,
    in_turn_on: ahash::AHashSet<BlockPos>,
    /// Insertion-ordered wire updates matching FastUtil `Object2IntLinkedOpenHashMap`.
    updated_order: Vec<BlockPos>,
    updated_map: AHashMap<BlockPos, u16>,
}

impl ExperimentalWireEvaluator {
    fn clear(&mut self) {
        self.wires_to_turn_off.clear();
        self.wires_to_turn_on.clear();
        self.in_turn_off.clear();
        self.in_turn_on.clear();
        self.updated_order.clear();
        self.updated_map.clear();
    }

    /// Vanilla `ExperimentalRedstoneWireEvaluator.updatePowerStrength`.
    pub fn update_power_strength<H: WireEvalHost>(
        &mut self,
        host: &mut H,
        initial_pos: BlockPos,
        incoming_orientation: Option<Orientation>,
        shape_update_initial: bool,
    ) {
        self.clear();
        let initial_orientation = incoming_orientation
            .unwrap_or_else(|| Orientation::from_index(host.rand_orientation_index()))
            .with_up(UP)
            .with_side_bias(SideBias::Left);

        self.calculate_current_changes(host, initial_pos, initial_orientation);

        let mut kept_order: Vec<BlockPos> = Vec::with_capacity(self.updated_order.len());
        for (idx, &pos) in self.updated_order.iter().enumerate() {
            let Some(&packed) = self.updated_map.get(&pos) else { continue };
            let new_level = unpack_power(packed);
            let st = host.get_block(pos);
            if host.is_wire(st) && host.wire_power(st) != new_level {
                let skip_shape = !shape_update_initial || idx != 0;
                host.set_wire_power(pos, st, new_level, skip_shape);
                kept_order.push(pos);
            } else {
                self.updated_map.remove(&pos);
            }
        }
        self.updated_order = kept_order;

        self.cause_neighbor_updates(host);
    }

    fn cause_neighbor_updates<H: WireEvalHost>(&self, host: &mut H) {
        for &wire_pos in &self.updated_order {
            let Some(&packed) = self.updated_map.get(&wire_pos) else { continue };
            let orientation = unpack_orientation(packed);
            let state = host.get_block(wire_pos);
            for dir in orientation.directions() {
                if host.is_wire_connected(state, dir) {
                    let (dx, dy, dz) = step(dir);
                    let npos = wire_pos.offset(dx, dy, dz);
                    let nstate = host.get_block(npos);
                    let n_orient = orientation.with_front_preserve_up(dir);
                    host.notify_neighbor(npos, n_orient);
                    if host.is_conductor(nstate, npos) {
                        let back = opposite(dir);
                        for d2 in n_orient.directions() {
                            if d2 != back {
                                let (sx, sy, sz) = step(d2);
                                host.notify_neighbor(npos.offset(sx, sy, sz), n_orient.with_front_preserve_up(d2));
                            }
                        }
                    }
                }
            }
        }
    }

    fn calculate_current_changes<H: WireEvalHost>(
        &mut self,
        host: &mut H,
        initial_pos: BlockPos,
        initial_orientation: Orientation,
    ) {
        let initial_state = host.get_block(initial_pos);
        if host.is_wire(initial_state) {
            self.set_power(initial_pos, host.wire_power(initial_state), initial_orientation);
            self.push_turn_off(initial_pos);
        } else {
            self.propagate_change_to_neighbors(host, initial_pos, 0, initial_orientation, true);
        }

        while let Some(pos) = self.pop_turn_off() {
            let Some(&packed) = self.updated_map.get(&pos) else { continue };
            let orientation = unpack_orientation(packed);
            let old_power = unpack_power(packed);
            let block_power = host.block_signal(pos);
            let wire_power = self.incoming_wire_signal(host, pos);
            let new_power = block_power.max(wire_power);
            let power_to_set = if new_power < old_power {
                if block_power > 0 {
                    self.push_turn_on(pos);
                }
                0
            } else {
                new_power
            };
            if power_to_set != old_power {
                self.set_power(pos, power_to_set, orientation);
            }
            self.propagate_change_to_neighbors(host, pos, power_to_set, orientation, old_power > new_power);
        }

        while let Some(pos) = self.pop_turn_on() {
            let Some(&packed) = self.updated_map.get(&pos) else { continue };
            let old_power = unpack_power(packed);
            let block_power = host.block_signal(pos);
            let wire_power = self.incoming_wire_signal(host, pos);
            let new_power = block_power.max(wire_power);
            let orientation = unpack_orientation(packed);
            if new_power > old_power {
                self.set_power(pos, new_power, orientation);
            }
            self.propagate_change_to_neighbors(host, pos, new_power, orientation, false);
        }
    }

    fn push_turn_off(&mut self, pos: BlockPos) {
        if self.in_turn_off.insert(pos) {
            self.wires_to_turn_off.push_back(pos);
        }
    }

    fn pop_turn_off(&mut self) -> Option<BlockPos> {
        let p = self.wires_to_turn_off.pop_front()?;
        self.in_turn_off.remove(&p);
        Some(p)
    }

    fn push_turn_on(&mut self, pos: BlockPos) {
        if self.in_turn_on.insert(pos) {
            self.wires_to_turn_on.push_back(pos);
        }
    }

    fn pop_turn_on(&mut self) -> Option<BlockPos> {
        let p = self.wires_to_turn_on.pop_front()?;
        self.in_turn_on.remove(&p);
        Some(p)
    }

    fn set_power(&mut self, pos: BlockPos, new_power: u8, orientation: Orientation) {
        if let Some(slot) = self.updated_map.get_mut(&pos) {
            let prev_orient = unpack_orientation(*slot);
            *slot = pack(prev_orient, new_power);
        } else {
            self.updated_order.push(pos);
            self.updated_map.insert(pos, pack(orientation, new_power));
        }
    }

    fn wire_signal<H: WireEvalHost>(&self, host: &H, pos: BlockPos, state: u16) -> u8 {
        if let Some(&packed) = self.updated_map.get(&pos) {
            unpack_power(packed)
        } else if host.is_wire(state) {
            host.wire_power(state)
        } else {
            0
        }
    }

    /// `RedstoneWireEvaluator.getIncomingWireSignal`.
    fn incoming_wire_signal<H: WireEvalHost>(&self, host: &H, pos: BlockPos) -> u8 {
        let mut best = 0u8;
        let above_pos = pos.offset(0, 1, 0);
        let above_conductor = host.is_conductor(host.get_block(above_pos), above_pos);
        for d in [NORTH, SOUTH, WEST, EAST] {
            let (dx, _, dz) = step(d);
            let npos = pos.offset(dx, 0, dz);
            let nst = host.get_block(npos);
            best = best.max(self.wire_signal(host, npos, nst));
            let n_above = npos.offset(0, 1, 0);
            if host.is_conductor(nst, npos) && !above_conductor {
                best = best.max(self.wire_signal(host, n_above, host.get_block(n_above)));
            } else if !host.is_conductor(nst, npos) {
                let n_below = npos.offset(0, -1, 0);
                best = best.max(self.wire_signal(host, n_below, host.get_block(n_below)));
            }
        }
        best.saturating_sub(1)
    }

    fn propagate_change_to_neighbors<H: WireEvalHost>(
        &mut self,
        host: &H,
        pos: BlockPos,
        new_power: u8,
        orientation: Orientation,
        allow_turning_off: bool,
    ) {
        for dir_h in orientation.horizontal_directions() {
            let (dx, dy, dz) = step(dir_h);
            let offset_pos = pos.offset(dx, dy, dz);
            self.enqueue_neighbor_wire(host, offset_pos, new_power, orientation.with_front(dir_h), allow_turning_off);
        }

        for dir_v in orientation.vertical_directions() {
            let (vx, vy, vz) = step(dir_v);
            let offset_pos = pos.offset(vx, vy, vz);
            let solid_block = host.is_conductor(host.get_block(offset_pos), offset_pos);
            for dir_h in orientation.horizontal_directions() {
                let (hx, hy, hz) = step(dir_h);
                let neighbor = pos.offset(hx, hy, hz);
                if dir_v == UP && !solid_block {
                    let nw = offset_pos.offset(hx, hy, hz);
                    self.enqueue_neighbor_wire(host, nw, new_power, orientation.with_front(dir_h), allow_turning_off);
                } else if dir_v == DOWN && !host.is_conductor(host.get_block(neighbor), neighbor) {
                    let nw = offset_pos.offset(hx, hy, hz);
                    self.enqueue_neighbor_wire(host, nw, new_power, orientation.with_front(dir_h), allow_turning_off);
                }
            }
        }
    }

    fn enqueue_neighbor_wire<H: WireEvalHost>(
        &mut self,
        host: &H,
        pos: BlockPos,
        new_from_power: u8,
        orientation: Orientation,
        allow_turning_off: bool,
    ) {
        let st = host.get_block(pos);
        if host.is_wire(st) {
            let to_power = self.wire_signal(host, pos, st);
            if new_from_power > 0 && to_power < new_from_power - 1 && !self.in_turn_on.contains(&pos) {
                self.push_turn_on(pos);
                self.set_power(pos, to_power, orientation);
            }
            if allow_turning_off && to_power > new_from_power && !self.in_turn_off.contains(&pos) {
                self.push_turn_off(pos);
                self.set_power(pos, to_power, orientation);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_48_orientations_are_unique_and_consistent() {
        let mut seen = [false; 48];
        for up in ALL {
            for front in ALL {
                if axis_of(up) == axis_of(front) {
                    continue;
                }
                for bias in [SideBias::Left, SideBias::Right] {
                    let o = Orientation::of(up, front, bias);
                    let idx = o.index() as usize;
                    assert!(!seen[idx], "duplicate index {idx}");
                    seen[idx] = true;
                    assert_eq!(o.up(), up);
                    assert_eq!(o.front(), front);
                    assert_eq!(o.side_bias(), bias);
                    assert_eq!(o.directions()[0], opposite(front));
                    assert_eq!(o.directions()[1], front);
                    assert_eq!(o.directions()[4], opposite(up));
                    assert_eq!(o.directions()[5], up);
                    assert_eq!(o.with_mirror().side(), opposite(o.side()));
                    assert_eq!(o.with_front_preserve_up(up), o);
                }
            }
        }
        assert!(seen.iter().all(|&v| v));
    }

    struct WireWorld {
        /// 0 = air, 1..=16 = wire with power (v - 1), 100 = conductor, 200 = power source (15)
        cells: AHashMap<BlockPos, u16>,
        notified: Vec<(BlockPos, Orientation)>,
        shape_flags: Vec<(BlockPos, bool)>,
    }

    impl WireWorld {
        fn new() -> Self {
            Self { cells: AHashMap::new(), notified: Vec::new(), shape_flags: Vec::new() }
        }
        fn put_wire(&mut self, p: BlockPos, power: u8) {
            self.cells.insert(p, 1 + u16::from(power));
        }
        fn put_source(&mut self, p: BlockPos) {
            self.cells.insert(p, 200);
        }
        fn power_of(&self, p: BlockPos) -> u8 {
            self.cells.get(&p).copied().unwrap_or(0).saturating_sub(1) as u8
        }
    }

    impl WireEvalHost for WireWorld {
        fn get_block(&self, pos: BlockPos) -> u16 {
            self.cells.get(&pos).copied().unwrap_or(0)
        }
        fn is_wire(&self, state: u16) -> bool {
            (1..=16).contains(&state)
        }
        fn wire_power(&self, state: u16) -> u8 {
            (state - 1) as u8
        }
        fn is_wire_connected(&self, _state: u16, _dir: u8) -> bool {
            true
        }
        fn is_conductor(&self, state: u16, _pos: BlockPos) -> bool {
            state == 100
        }
        fn block_signal(&mut self, pos: BlockPos) -> u8 {
            for d in ALL {
                let (dx, dy, dz) = step(d);
                if self.get_block(pos.offset(dx, dy, dz)) == 200 {
                    return 15;
                }
            }
            0
        }
        fn set_wire_power(&mut self, pos: BlockPos, _state: u16, power: u8, skip_wire_shape: bool) {
            self.cells.insert(pos, 1 + u16::from(power));
            self.shape_flags.push((pos, skip_wire_shape));
        }
        fn notify_neighbor(&mut self, pos: BlockPos, orientation: Orientation) {
            self.notified.push((pos, orientation));
        }
        fn rand_orientation_index(&mut self) -> u8 {
            Orientation::of(UP, NORTH, SideBias::Left).index()
        }
    }

    #[test]
    fn experimental_evaluator_propagates_and_relights_from_second_source() {
        let mut w = WireWorld::new();
        let mut eval = ExperimentalWireEvaluator::default();
        // Source A at (-1,0,0), line of 5 wires x=0..=4, Source B at (5,0,0)
        w.put_source(BlockPos::new(-1, 0, 0));
        for x in 0..=4 {
            w.put_wire(BlockPos::new(x, 0, 0), 0);
        }
        eval.update_power_strength(&mut w, BlockPos::new(0, 0, 0), Some(Orientation::of(UP, EAST, SideBias::Left)), true);
        assert_eq!(w.power_of(BlockPos::new(0, 0, 0)), 15);
        assert_eq!(w.power_of(BlockPos::new(4, 0, 0)), 11);
        // Initial wire emits shape updates when shape_update_initial=true; downstream wires skip them
        assert_eq!(w.shape_flags[0], (BlockPos::new(0, 0, 0), false));
        assert!(w.shape_flags[1..].iter().all(|&(_, skip)| skip));
        // Neighbor notifications carry front-preserved orientation toward the notified neighbor
        assert!(w.notified.iter().any(|&(p, o)| p == BlockPos::new(1, 0, 0) && o.front() == EAST));

        // Add source B at x=5 and remove source A at x=-1: wire must turn off from A then relight from B
        w.shape_flags.clear();
        w.put_source(BlockPos::new(5, 0, 0));
        w.cells.remove(&BlockPos::new(-1, 0, 0));
        eval.update_power_strength(&mut w, BlockPos::new(0, 0, 0), Some(Orientation::of(UP, EAST, SideBias::Left)), false);
        assert_eq!(w.power_of(BlockPos::new(4, 0, 0)), 15);
        assert_eq!(w.power_of(BlockPos::new(0, 0, 0)), 11);
        assert!(w.shape_flags.iter().all(|&(_, skip)| skip));
        assert!(!w.notified.is_empty());
    }
}
