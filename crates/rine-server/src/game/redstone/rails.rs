//! Rails: shape connection (`RailState`), survival checks, T-junction redstone switching
//! (`RailBlock`), powered/activator rail signal propagation (`PoweredRailBlock`), and
//! detector rail minecart sensing & comparator output (`DetectorRailBlock`).

use super::data::*;
use super::core::*;
use rine_protocol::BlockPos;

const NS: u8 = 0;
const EW: u8 = 1;
const AE: u8 = 2;
const AW: u8 = 3;
const AN: u8 = 4;
const AS: u8 = 5;
const SE: u8 = 6;
const SW: u8 = 7;
const NW: u8 = 8;
const NE: u8 = 9;

#[inline]
fn is_slope(shape: u8) -> bool {
    (AE..=AS).contains(&shape)
}

#[inline]
fn is_rail_state(st: u16) -> bool {
    matches!(kind(st), K::Rail | K::PoweredRail | K::ActivatorRail | K::DetectorRail)
}

#[inline]
fn straight(st: u16) -> bool {
    matches!(kind(st), K::PoweredRail | K::ActivatorRail | K::DetectorRail)
}

#[inline]
fn should_be_removed<L: Lvl>(l: &L, pos: BlockPos, shape: u8) -> bool {
    if !sturdy_rigid(l.get(rel(pos, DOWN)), UP) {
        return true;
    }
    let side = match shape {
        AE => EAST,
        AW => WEST,
        AN => NORTH,
        AS => SOUTH,
        _ => return false,
    };
    !sturdy_rigid(l.get(rel(pos, side)), UP)
}

/// Zero-allocation stack port of vanilla `net.minecraft.world.level.block.RailState`.
#[derive(Clone, Copy)]
struct RailConn {
    pos: BlockPos,
    state: u16,
    is_straight: bool,
    conns: [BlockPos; 3],
    len: u8,
}

impl RailConn {
    #[inline]
    fn new(pos: BlockPos, state: u16) -> Self {
        let mut rc = Self {
            pos,
            state,
            is_straight: straight(state),
            conns: [BlockPos::new(0, 0, 0); 3],
            len: 0,
        };
        rc.update_connections(get(state, P::Shape));
        rc
    }

    #[inline]
    fn update_connections(&mut self, shape: u8) {
        let p = self.pos;
        let (a, b) = match shape {
            NS => (rel(p, NORTH), rel(p, SOUTH)),
            EW => (rel(p, WEST), rel(p, EAST)),
            AE => (rel(p, WEST), rel(rel(p, EAST), UP)),
            AW => (rel(rel(p, WEST), UP), rel(p, EAST)),
            AN => (rel(rel(p, NORTH), UP), rel(p, SOUTH)),
            AS => (rel(p, NORTH), rel(rel(p, SOUTH), UP)),
            SE => (rel(p, EAST), rel(p, SOUTH)),
            SW => (rel(p, WEST), rel(p, SOUTH)),
            NW => (rel(p, WEST), rel(p, NORTH)),
            NE => (rel(p, EAST), rel(p, NORTH)),
            _ => {
                self.len = 0;
                return;
            }
        };
        self.conns[0] = a;
        self.conns[1] = b;
        self.len = 2;
    }

    #[inline]
    fn get_rail<L: Lvl>(l: &L, pos: BlockPos) -> Option<Self> {
        let st = l.get(pos);
        if is_rail_state(st) {
            return Some(Self::new(pos, st));
        }
        let up = rel(pos, UP);
        let st = l.get(up);
        if is_rail_state(st) {
            return Some(Self::new(up, st));
        }
        let dn = rel(pos, DOWN);
        let st = l.get(dn);
        if is_rail_state(st) {
            return Some(Self::new(dn, st));
        }
        None
    }

    #[inline]
    fn has_rail<L: Lvl>(l: &L, pos: BlockPos) -> bool {
        is_rail_state(l.get(pos)) || is_rail_state(l.get(rel(pos, UP))) || is_rail_state(l.get(rel(pos, DOWN)))
    }

    #[inline]
    fn has_connection(&self, rail_pos: BlockPos) -> bool {
        for i in 0..self.len as usize {
            let p = self.conns[i];
            if p.x == rail_pos.x && p.z == rail_pos.z {
                return true;
            }
        }
        false
    }

    #[inline]
    fn connects_to(&self, other: &Self) -> bool {
        self.has_connection(other.pos)
    }

    fn remove_soft_connections<L: Lvl>(&mut self, l: &L) {
        let mut i = 0usize;
        while i < self.len as usize {
            if let Some(rail) = Self::get_rail(l, self.conns[i]) {
                if rail.connects_to(self) {
                    self.conns[i] = rail.pos;
                    i += 1;
                    continue;
                }
            }
            let last = (self.len - 1) as usize;
            for j in i..last {
                self.conns[j] = self.conns[j + 1];
            }
            self.len -= 1;
        }
    }

    #[inline]
    fn count_potential_connections<L: Lvl>(l: &L, pos: BlockPos) -> u8 {
        let mut count = 0u8;
        for d in HORIZONTAL {
            if Self::has_rail(l, rel(pos, d)) {
                count += 1;
            }
        }
        count
    }

    #[inline]
    fn can_connect_to(&self, other: &Self) -> bool {
        self.connects_to(other) || self.len != 2
    }

    #[inline]
    fn has_neighbor_rail<L: Lvl>(&self, l: &L, rail_pos: BlockPos) -> bool {
        let Some(mut neighbor) = Self::get_rail(l, rail_pos) else {
            return false;
        };
        neighbor.remove_soft_connections(l);
        neighbor.can_connect_to(self)
    }

    /// Vanilla `RailState.connectTo`.
    fn connect_to<L: Lvl, E: EngineOps>(&mut self, rs: &mut Rs, l: &mut L, rail: &Self) {
        if (self.len as usize) < self.conns.len() {
            self.conns[self.len as usize] = rail.pos;
            self.len += 1;
        }
        let north = rel(self.pos, NORTH);
        let south = rel(self.pos, SOUTH);
        let west = rel(self.pos, WEST);
        let east = rel(self.pos, EAST);
        let n = self.has_connection(north);
        let s = self.has_connection(south);
        let w = self.has_connection(west);
        let e = self.has_connection(east);
        let mut shape: Option<u8> = None;
        if n || s {
            shape = Some(NS);
        }
        if w || e {
            shape = Some(EW);
        }
        if !self.is_straight {
            if s && e && !n && !w {
                shape = Some(SE);
            }
            if s && w && !n && !e {
                shape = Some(SW);
            }
            if n && w && !s && !e {
                shape = Some(NW);
            }
            if n && e && !s && !w {
                shape = Some(NE);
            }
        }
        if shape == Some(NS) {
            if is_rail_state(l.get(rel(north, UP))) {
                shape = Some(AN);
            }
            if is_rail_state(l.get(rel(south, UP))) {
                shape = Some(AS);
            }
        }
        if shape == Some(EW) {
            if is_rail_state(l.get(rel(east, UP))) {
                shape = Some(AE);
            }
            if is_rail_state(l.get(rel(west, UP))) {
                shape = Some(AW);
            }
        }
        let shape = shape.unwrap_or(NS);
        self.state = set(self.state, P::Shape, shape);
        E::set_block(rs, l, self.pos, self.state, fl::ALL, UPDATE_LIMIT);
    }

    /// Vanilla `RailState.place`.
    fn place<L: Lvl, E: EngineOps>(&mut self, rs: &mut Rs, l: &mut L, has_signal: bool, first: bool, default_shape: u8) -> u16 {
        let north = rel(self.pos, NORTH);
        let south = rel(self.pos, SOUTH);
        let west = rel(self.pos, WEST);
        let east = rel(self.pos, EAST);
        let n = self.has_neighbor_rail(l, north);
        let s = self.has_neighbor_rail(l, south);
        let w = self.has_neighbor_rail(l, west);
        let e = self.has_neighbor_rail(l, east);
        let mut shape: Option<u8> = None;
        let north_or_south = n || s;
        let west_or_east = w || e;
        if north_or_south && !west_or_east {
            shape = Some(NS);
        }
        if west_or_east && !north_or_south {
            shape = Some(EW);
        }
        let south_and_east = s && e;
        let south_and_west = s && w;
        let north_and_east = n && e;
        let north_and_west = n && w;
        if !self.is_straight {
            if south_and_east && !n && !w {
                shape = Some(SE);
            }
            if south_and_west && !n && !e {
                shape = Some(SW);
            }
            if north_and_west && !s && !e {
                shape = Some(NW);
            }
            if north_and_east && !s && !w {
                shape = Some(NE);
            }
        }
        if shape.is_none() {
            if north_or_south && west_or_east {
                shape = Some(default_shape);
            } else if north_or_south {
                shape = Some(NS);
            } else if west_or_east {
                shape = Some(EW);
            }
            if !self.is_straight {
                if has_signal {
                    if south_and_east {
                        shape = Some(SE);
                    }
                    if south_and_west {
                        shape = Some(SW);
                    }
                    if north_and_east {
                        shape = Some(NE);
                    }
                    if north_and_west {
                        shape = Some(NW);
                    }
                } else {
                    if north_and_west {
                        shape = Some(NW);
                    }
                    if north_and_east {
                        shape = Some(NE);
                    }
                    if south_and_west {
                        shape = Some(SW);
                    }
                    if south_and_east {
                        shape = Some(SE);
                    }
                }
            }
        }
        if shape == Some(NS) {
            if is_rail_state(l.get(rel(north, UP))) {
                shape = Some(AN);
            }
            if is_rail_state(l.get(rel(south, UP))) {
                shape = Some(AS);
            }
        }
        if shape == Some(EW) {
            if is_rail_state(l.get(rel(east, UP))) {
                shape = Some(AE);
            }
            if is_rail_state(l.get(rel(west, UP))) {
                shape = Some(AW);
            }
        }
        let shape = shape.unwrap_or(default_shape);
        self.update_connections(shape);
        self.state = set(self.state, P::Shape, shape);
        if first || l.get(self.pos) != self.state {
            E::set_block(rs, l, self.pos, self.state, fl::ALL, UPDATE_LIMIT);
            for i in 0..self.len as usize {
                if let Some(mut neighbor) = Self::get_rail(l, self.conns[i]) {
                    neighbor.remove_soft_connections(l);
                    if neighbor.can_connect_to(self) {
                        neighbor.connect_to::<L, E>(rs, l, self);
                    }
                }
            }
        }
        self.state
    }
}

/// Vanilla `BaseRailBlock.updateDir`.
fn update_dir<L: Lvl, E: EngineOps>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16, first: bool) -> u16 {
    let current = get(st, P::Shape);
    let sig = has_neighbor_signal(rs, l, pos);
    RailConn::new(pos, st).place::<L, E>(rs, l, sig, first, current)
}

/// Vanilla `BaseRailBlock.neighborChanged` + subclass `updateState`.
pub fn neighbor_changed<L: Lvl, E: EngineOps>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, from: u16, piston: bool) {
    if block(l.get(pos)) != block(st) {
        return;
    }
    if should_be_removed(l, pos, get(st, P::Shape)) {
        drop_resources(l, st, pos);
        E::remove_block(rs, l, pos, piston);
    } else {
        match kind(st) {
            K::Rail => {
                // Vanilla `RailBlock.updateState`: switch T-junction on signal-source neighbor updates.
                if is_block_signal_source(rs, from) && RailConn::count_potential_connections(l, pos) == 3 {
                    update_dir::<L, E>(rs, l, pos, st, false);
                }
            }
            K::PoweredRail | K::ActivatorRail => update_powered_state::<L, E>(rs, l, st, pos),
            _ => {}
        }
    }
}

/// Vanilla `BaseRailBlock.onPlace` + `DetectorRailBlock.onPlace`.
pub fn on_place<L: Lvl, E: EngineOps>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, piston: bool) {
    let updated = update_dir::<L, E>(rs, l, pos, st, true);
    if straight(updated) {
        E::neighbor_changed_full(rs, l, updated, pos, block(updated), piston);
    }
    if kind(updated) == K::DetectorRail {
        detector_check_pressed::<L, E>(rs, l, pos, updated);
    }
}

/// Vanilla `BaseRailBlock.affectNeighborsAfterRemoval`.
pub fn after_removal<L: Lvl, E: EngineOps>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, piston: bool) {
    if piston {
        return;
    }
    if is_slope(get(st, P::Shape)) {
        E::update_neighbors_at(rs, l, rel(pos, UP), block(st));
    }
    if straight(st) {
        E::update_neighbors_at(rs, l, pos, block(st));
        E::update_neighbors_at(rs, l, rel(pos, DOWN), block(st));
    }
}

pub use super::core::detector_search_bb;

/// Vanilla `DetectorRailBlock.entityInside`.
#[inline]
pub fn detector_entity_inside<L: Lvl, E: EngineOps>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    if !on(st, P::Powered) {
        detector_check_pressed::<L, E>(rs, l, pos, st);
    }
}

/// Vanilla `DetectorRailBlock.tick`.
#[inline]
pub fn detector_tick<L: Lvl, E: EngineOps>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    if on(st, P::Powered) {
        detector_check_pressed::<L, E>(rs, l, pos, st);
    }
}

/// Vanilla `DetectorRailBlock.checkPressed`.
fn detector_check_pressed<L: Lvl, E: EngineOps>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    if !sturdy_rigid(l.get(rel(pos, DOWN)), UP) || block(l.get(pos)) != block(st) {
        return;
    }
    let was_pressed = on(st, P::Powered);
    let (min, max) = detector_search_bb(pos);
    let should_be_pressed = l.has_minecart(min, max);
    if should_be_pressed != was_pressed {
        let ns = setb(st, P::Powered, should_be_pressed);
        E::set_block(rs, l, pos, ns, fl::ALL, UPDATE_LIMIT);
        update_power_to_connected::<L, E>(rs, l, pos, ns);
        E::update_neighbors_at(rs, l, pos, block(st));
        E::update_neighbors_at(rs, l, rel(pos, DOWN), block(st));
    }
    if should_be_pressed {
        schedule(rs, l, pos, block(st), 20, prio::NORMAL);
    }
    E::update_comparators(rs, l, pos, block(st));
}

/// Vanilla `DetectorRailBlock.updatePowerToConnected`.
fn update_power_to_connected<L: Lvl, E: EngineOps>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    let rail = RailConn::new(pos, st);
    for i in 0..rail.len as usize {
        let cpos = rail.conns[i];
        let cst = l.get(cpos);
        E::neighbor_changed_full(rs, l, cst, cpos, block(cst), false);
    }
}

/// `PoweredRailBlock.updateState`.
fn update_powered_state<L: Lvl, E: EngineOps>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    let is = on(st, P::Powered);
    let should = has_neighbor_signal(rs, l, pos) || find_signal(rs, l, pos, st, true, 0) || find_signal(rs, l, pos, st, false, 0);
    if should != is {
        E::set_block(rs, l, pos, setb(st, P::Powered, should), fl::ALL, UPDATE_LIMIT);
        E::update_neighbors_at(rs, l, rel(pos, DOWN), block(st));
        if is_slope(get(st, P::Shape)) {
            E::update_neighbors_at(rs, l, rel(pos, UP), block(st));
        }
    }
}

fn find_signal<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos, st: u16, forward: bool, depth: u32) -> bool {
    if depth >= 8 {
        return false;
    }
    let (mut x, mut y, mut z) = (pos.x, pos.y, pos.z);
    let mut below = true;
    let mut shape = get(st, P::Shape);
    match shape {
        NS => {
            if forward {
                z += 1
            } else {
                z -= 1
            }
        }
        EW => {
            if forward {
                x -= 1
            } else {
                x += 1
            }
        }
        AE => {
            if forward {
                x -= 1;
            } else {
                x += 1;
                y += 1;
                below = false;
            }
            shape = EW;
        }
        AW => {
            if forward {
                x -= 1;
                y += 1;
                below = false;
            } else {
                x += 1;
            }
            shape = EW;
        }
        AN => {
            if forward {
                z += 1;
            } else {
                z -= 1;
                y += 1;
                below = false;
            }
            shape = NS;
        }
        AS => {
            if forward {
                z += 1;
                y += 1;
                below = false;
            } else {
                z -= 1;
            }
            shape = NS;
        }
        _ => {}
    }
    let p = BlockPos::new(x, y, z);
    same_rail_with_power(rs, l, p, st, forward, depth, shape) || below && same_rail_with_power(rs, l, p.offset(0, -1, 0), st, forward, depth, shape)
}

fn same_rail_with_power<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos, me: u16, forward: bool, depth: u32, dir: u8) -> bool {
    let st = l.get(pos);
    if block(st) != block(me) {
        return false;
    }
    let my = get(st, P::Shape);
    (dir != EW || !matches!(my, NS | AN | AS))
        && (dir != NS || !matches!(my, EW | AE | AW))
        && on(st, P::Powered)
        && (has_neighbor_signal(rs, l, pos) || find_signal(rs, l, pos, st, forward, depth + 1))
}
