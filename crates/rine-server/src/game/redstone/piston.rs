//! Pistons: `PistonBaseBlock`, `PistonStructureResolver`, `PistonHeadBlock`
//! and the `PistonMovingBlockEntity` ticker. Entities are not pushed.

use super::data::*;
use super::core::*;
use rine_protocol::BlockPos;

const MAX_PUSH: usize = 12;

pub use super::core::{moving_from_nbt, moving_to_nbt, write_moving_be, Scratch};

fn is_base(st: u16) -> bool {
    matches!(kind(st), K::Piston { .. })
}

fn sticky_block(st: u16) -> bool {
    let ids = &t().ids;
    let b = block(st);
    b == ids.slime || b == ids.honey
}

fn can_stick(a: u16, b: u16) -> bool {
    let ids = &t().ids;
    let (ba, bb) = (block(a), block(b));
    !(ba == ids.honey && bb == ids.slime) && !(ba == ids.slime && bb == ids.honey) && (sticky_block(a) || sticky_block(b))
}

fn push_reaction(st: u16) -> Push {
    t().push[block(st) as usize]
}

/// `PistonBaseBlock.isPushable` (dimension-aware Y bounds).
pub fn is_pushable(st: u16, pos: BlockPos, dir: u8, allow_destroy: bool, conn: u8, min_y: i32, max_y: i32) -> bool {
    if pos.y < min_y || pos.y > max_y {
        return false;
    }
    if is_air(st) {
        return true;
    }
    if dir == DOWN && pos.y == min_y || dir == UP && pos.y == max_y {
        return false;
    }
    if !is_base(st) {
        if t().sflags[st as usize] & sf::UNBREAKABLE != 0 {
            return false;
        }
        match push_reaction(st) {
            Push::Block => return false,
            Push::Destroy => return allow_destroy,
            Push::PushOnly => return dir == conn,
            _ => {}
        }
    } else if on(st, P::Extended) {
        return false;
    }
    !t().has_be[block(st) as usize]
}

/// The piston's own `getNeighborSignal` (quasi-connectivity included).
fn piston_signal<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos, push: u8) -> bool {
    for d in ALL {
        if d != push && has_signal(rs, l, rel(pos, d), d) {
            return true;
        }
    }
    if has_signal(rs, l, pos, DOWN) {
        return true;
    }
    let above = rel(pos, UP);
    ALL.iter().any(|&d| d != DOWN && has_signal(rs, l, rel(above, d), d))
}

/// `PistonBaseBlock.checkIfExtend`.
pub fn check_if_extend<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    let dir = get(st, P::Facing);
    let extend = piston_signal(rs, l, pos, dir);
    let extended = on(st, P::Extended);
    if extend && !extended {
        let mut sc = std::mem::take(&mut rs.scratch);
        let ok = resolve(&mut sc, l, pos, dir, true);
        rs.scratch = sc;
        if ok {
            queue_block_event(rs, pos, block(st), 0, dir);
        }
    } else if !extend && extended {
        let pushed = rel_n(pos, dir, 2);
        let ps = l.get(pushed);
        let mut ev = 1;
        if kind(ps) == K::MovingPiston && get(ps, P::Facing) == dir {
            if let Some(m) = rs.moving.get(&pushed) {
                if m.extending && (m.progress_o < 0.5 || l.time() == m.last_ticked || rs.handling_tick) {
                    ev = 2;
                }
            }
        }
        queue_block_event(rs, pos, block(st), ev, dir);
    }
}

/// `PistonBaseBlock.triggerEvent`.
pub fn trigger_event<L: Lvl, E: EngineOps>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, a: u8, b: u8) -> bool {
    let K::Piston { sticky } = kind(st) else { return false };
    let dir = get(st, P::Facing);
    let extended = setb(st, P::Extended, true);
    let extend = piston_signal(rs, l, pos, dir);
    if extend && (a == 1 || a == 2) {
        E::set_block(rs, l, pos, extended, fl::CLIENTS, UPDATE_LIMIT);
        return false;
    }
    if !extend && a == 0 {
        return false;
    }
    if a == 0 {
        if !move_blocks::<L, E>(rs, l, pos, dir, true) {
            return false;
        }
        E::set_block(rs, l, pos, extended, fl::ALL | fl::MOVE_BY_PISTON, UPDATE_LIMIT);
        let pitch = l.rand() * 0.25 + 0.6;
        l.sound("block.piston.extend", pos, 0.5, pitch, CAT_BLOCKS, false);
        l.game_event(crate::game::blocks::sculk::GameEvent::BlockActivate, pos, extended);
    } else {
        let front = rel(pos, dir);
        if rs.moving.contains_key(&front) {
            final_tick::<L, E>(rs, l, front);
        }
        let ids = &t().ids;
        let moving = set(set(ids.moving_default, P::Facing, dir), P::Type, sticky as u8);
        E::set_block(rs, l, pos, moving, fl::NONE | fl::KNOWN_SHAPE, UPDATE_LIMIT);
        let base_state = set(rine_data::get().blocks.blocks[block(st) as usize].default_state as u16, P::Facing, b & 7);
        add_moving(rs, l, pos, base_state, dir, false, true);
        E::update_neighbors_at(rs, l, pos, ids.moving_piston);
        E::neighbour_shapes(rs, l, moving, pos, fl::CLIENTS, UPDATE_LIMIT);
        if sticky {
            let two = rel_n(pos, dir, 2);
            let ms = l.get(two);
            let mut piece = false;
            if kind(ms) == K::MovingPiston {
                if let Some(m) = rs.moving.get(&two).copied() {
                    if m.dir == dir && m.extending {
                        final_tick::<L, E>(rs, l, two);
                        piece = true;
                    }
                }
            }
            if !piece {
                let (min_y, max_y) = (l.dim().min_y(), l.dim().max_y());
                if a != 1 || is_air(ms) || !is_pushable(ms, two, opposite(dir), false, dir, min_y, max_y) || push_reaction(ms) != Push::Normal && !is_base(ms) {
                    E::remove_block(rs, l, front, false);
                } else {
                    move_blocks::<L, E>(rs, l, pos, dir, false);
                }
            }
        } else {
            E::remove_block(rs, l, front, false);
        }
        let pitch = l.rand() * 0.15 + 0.6;
        l.sound("block.piston.contract", pos, 0.5, pitch, CAT_BLOCKS, false);
        l.game_event(crate::game::blocks::sculk::GameEvent::BlockDeactivate, pos, st);
    }
    true
}

fn add_moving<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, state: u16, dir: u8, extending: bool, source: bool) {
    rs.next_uid += 1;
    let uid = rs.next_uid;
    let m = Moving { state, dir, extending, source, progress: 0.0, progress_o: 0.0, last_ticked: 0, uid };
    rs.moving.insert(pos, m);
    rs.movers.push((pos, uid));
    l.save_moving_piston(pos, Some(m));
}

// ------------------------------------------------------------------ resolver

struct Res<'a, L: Lvl> {
    l: &'a L,
    piston: BlockPos,
    push_dir: u8,
    sc: &'a mut Scratch,
}

/// `PistonStructureResolver.resolve`; fills `sc.to_push` / `sc.to_destroy`.
fn resolve<L: Lvl>(sc: &mut Scratch, l: &L, piston: BlockPos, dir: u8, extending: bool) -> bool {
    let (push_dir, start) = if extending { (dir, rel(piston, dir)) } else { (opposite(dir), rel_n(piston, dir, 2)) };
    sc.to_push.clear();
    sc.to_destroy.clear();
    let (min_y, max_y) = (l.dim().min_y(), l.dim().max_y());
    let mut r = Res { l, piston, push_dir, sc };
    let ns = l.get(start);
    if !is_pushable(ns, start, push_dir, false, dir, min_y, max_y) {
        if extending && push_reaction(ns) == Push::Destroy {
            r.sc.to_destroy.push(start);
            return true;
        }
        return false;
    }
    if !r.add_line(start, push_dir) {
        return false;
    }
    let mut i = 0;
    while i < r.sc.to_push.len() {
        let p = r.sc.to_push[i];
        if sticky_block(l.get(p)) && !r.add_branching(p) {
            return false;
        }
        i += 1;
    }
    true
}

impl<L: Lvl> Res<'_, L> {
    fn add_line(&mut self, start: BlockPos, dir: u8) -> bool {
        let pd = self.push_dir;
        let (min_y, max_y) = (self.l.dim().min_y(), self.l.dim().max_y());
        let mut ns = self.l.get(start);
        if is_air(ns) || !is_pushable(ns, start, pd, false, dir, min_y, max_y) || start == self.piston || self.sc.to_push.contains(&start) {
            return true;
        }
        let mut count = 1usize;
        if count + self.sc.to_push.len() > MAX_PUSH {
            return false;
        }
        while sticky_block(ns) {
            let p = rel_n(start, opposite(pd), count as i32);
            let prev = ns;
            ns = self.l.get(p);
            if is_air(ns) || !can_stick(prev, ns) || !is_pushable(ns, p, pd, false, opposite(pd), min_y, max_y) || p == self.piston {
                break;
            }
            count += 1;
            if count + self.sc.to_push.len() > MAX_PUSH {
                return false;
            }
        }
        let mut added = 0usize;
        for i in (0..count).rev() {
            self.sc.to_push.push(rel_n(start, opposite(pd), i as i32));
            added += 1;
        }
        let mut i = 1;
        loop {
            let p = rel_n(start, pd, i);
            if let Some(cp) = self.sc.to_push.iter().position(|q| *q == p) {
                self.reorder(added, cp);
                for j in 0..=cp + added {
                    let bp = self.sc.to_push[j];
                    if sticky_block(self.l.get(bp)) && !self.add_branching(bp) {
                        return false;
                    }
                }
                return true;
            }
            let ns = self.l.get(p);
            if is_air(ns) {
                return true;
            }
            if !is_pushable(ns, p, pd, true, pd, min_y, max_y) || p == self.piston {
                return false;
            }
            if push_reaction(ns) == Push::Destroy {
                self.sc.to_destroy.push(p);
                return true;
            }
            if self.sc.to_push.len() >= MAX_PUSH {
                return false;
            }
            self.sc.to_push.push(p);
            added += 1;
            i += 1;
        }
    }

    fn reorder(&mut self, added: usize, cp: usize) {
        self.sc.to_push[cp..].rotate_right(added);
    }

    fn add_branching(&mut self, from: BlockPos) -> bool {
        let fs = self.l.get(from);
        for d in ALL {
            if axis(d) != axis(self.push_dir) {
                let np = rel(from, d);
                let ns = self.l.get(np);
                if can_stick(ns, fs) && !self.add_line(np, d) {
                    return false;
                }
            }
        }
        true
    }
}

// ------------------------------------------------------------------ moving

enum DestroyList {
    Stack([BlockPos; 16], usize),
    Heap(Vec<BlockPos>),
}

impl DestroyList {
    fn from_slice(s: &[BlockPos]) -> Self {
        if s.len() <= 16 {
            let mut a = [BlockPos::new(0, 0, 0); 16];
            a[..s.len()].copy_from_slice(s);
            Self::Stack(a, s.len())
        } else {
            Self::Heap(s.to_vec())
        }
    }

    #[inline]
    fn as_slice(&self) -> &[BlockPos] {
        match self {
            Self::Stack(a, n) => &a[..*n],
            Self::Heap(v) => v,
        }
    }
}

enum UpdateList {
    Stack([u16; 32], usize),
    Heap(Vec<u16>),
}

impl UpdateList {
    fn with_capacity(cap: usize) -> Self {
        if cap <= 32 {
            Self::Stack([0; 32], 0)
        } else {
            Self::Heap(Vec::with_capacity(cap))
        }
    }

    #[inline]
    fn push(&mut self, v: u16) {
        match self {
            Self::Stack(a, n) if *n < a.len() => {
                a[*n] = v;
                *n += 1;
            }
            Self::Stack(a, n) => {
                let mut vec = Vec::with_capacity(*n + 1);
                vec.extend_from_slice(&a[..*n]);
                vec.push(v);
                *self = Self::Heap(vec);
            }
            Self::Heap(vec) => vec.push(v),
        }
    }

    #[inline]
    fn as_slice(&self) -> &[u16] {
        match self {
            Self::Stack(a, n) => &a[..*n],
            Self::Heap(v) => v,
        }
    }
}

#[inline]
fn retain_del(arr: &mut [(BlockPos, u16); MAX_PUSH], len: &mut usize, q: BlockPos) {
    let mut w = 0usize;
    for r in 0..*len {
        if arr[r].0 != q {
            arr[w] = arr[r];
            w += 1;
        }
    }
    *len = w;
}

/// `PistonBaseBlock.moveBlocks`.
fn move_blocks<L: Lvl, E: EngineOps>(rs: &mut Rs, l: &mut L, piston: BlockPos, dir: u8, extending: bool) -> bool {
    let ids = &t().ids;
    let arm = rel(piston, dir);
    if !extending && block(l.get(arm)) == ids.piston_head {
        E::set_block(rs, l, arm, ids.air_state, fl::NONE | fl::KNOWN_SHAPE, UPDATE_LIMIT);
    }
    let mut sc = std::mem::take(&mut rs.scratch);
    let ok = resolve(&mut sc, l, piston, dir, extending);
    if !ok {
        rs.scratch = sc;
        return false;
    }
    let push_len = sc.to_push.len();
    debug_assert!(push_len <= MAX_PUSH);
    let mut to_push = [BlockPos::new(0, 0, 0); MAX_PUSH];
    to_push[..push_len].copy_from_slice(&sc.to_push[..push_len]);
    let to_destroy = DestroyList::from_slice(&sc.to_destroy);
    rs.scratch = sc;

    // `deleteAfterMove`: a HashMap, kept here as insertion-ordered pairs
    let mut delete_after = [(BlockPos::new(0, 0, 0), 0u16); MAX_PUSH];
    let mut del_len = push_len;
    for i in 0..push_len {
        let p = to_push[i];
        delete_after[i] = (p, l.get(p));
    }
    let table = java_table_size(push_len);
    let destroy_slice = to_destroy.as_slice();
    let mut to_update = UpdateList::with_capacity(push_len + destroy_slice.len());
    let push_dir = if extending { dir } else { opposite(dir) };
    for &p in destroy_slice.iter().rev() {
        let st = l.get(p);
        drop_resources(l, st, p);
        E::set_block(rs, l, p, ids.air_state, fl::CLIENTS | fl::KNOWN_SHAPE, UPDATE_LIMIT);
        to_update.push(st);
    }
    for &old in to_push[..push_len].iter().rev() {
        let pos = rel(old, push_dir);
        retain_del(&mut delete_after, &mut del_len, pos);
        let actual = set(ids.moving_default, P::Facing, dir);
        E::set_block(rs, l, pos, actual, fl::NONE | fl::MOVE_BY_PISTON, UPDATE_LIMIT);
        let bs = l.get(old);
        if let Some(e) = delete_after[..del_len].iter_mut().find(|(q, _)| *q == old) {
            e.1 = bs;
        }
        add_moving(rs, l, pos, bs, dir, extending, false);
        E::set_block(rs, l, old, ids.air_state, fl::CLIENTS | fl::KNOWN_SHAPE | fl::MOVE_BY_PISTON | fl::SKIP_ON_PLACE, UPDATE_LIMIT);
        to_update.push(bs);
    }
    if extending {
        let sticky = matches!(kind(l.get(piston)), K::Piston { sticky: true });
        let head = set(set(ids.head_default, P::Facing, dir), P::Type, sticky as u8);
        let ms = set(set(ids.moving_default, P::Facing, dir), P::Type, sticky as u8);
        retain_del(&mut delete_after, &mut del_len, arm);
        E::set_block(rs, l, arm, ms, fl::NONE | fl::MOVE_BY_PISTON, UPDATE_LIMIT);
        add_moving(rs, l, arm, head, dir, true, true);
    }
    let mut keys = [BlockPos::new(0, 0, 0); MAX_PUSH];
    for i in 0..del_len {
        keys[i] = delete_after[i].0;
    }
    java_hash_order(&mut keys[..del_len], table);
    let air = ids.air_state;
    for &p in &keys[..del_len] {
        E::set_block(rs, l, p, air, fl::MOVE_BY_PISTON | fl::CLIENTS | fl::KNOWN_SHAPE, UPDATE_LIMIT);
    }
    for &p in &keys[..del_len] {
        let old = delete_after[..del_len].iter().find(|(q, _)| *q == p).map(|e| e.1).unwrap_or(air);
        E::indirect_shapes(rs, l, old, p, fl::CLIENTS, UPDATE_LIMIT);
        E::neighbour_shapes(rs, l, air, p, fl::CLIENTS, UPDATE_LIMIT);
        E::indirect_shapes(rs, l, air, p, fl::CLIENTS, UPDATE_LIMIT);
    }
    let upd = to_update.as_slice();
    let mut idx = 0;
    for &p in destroy_slice.iter().rev() {
        let st = upd[idx];
        idx += 1;
        E::after_removal(rs, l, st, p, false);
        E::indirect_shapes(rs, l, st, p, fl::CLIENTS, UPDATE_LIMIT);
        E::update_neighbors_at(rs, l, p, block(st));
    }
    for &p in to_push[..push_len].iter().rev() {
        let st = upd[idx];
        idx += 1;
        E::update_neighbors_at(rs, l, p, block(st));
    }
    if extending {
        E::update_neighbors_at(rs, l, arm, ids.piston_head);
    }
    true
}

/// `PistonMovingBlockEntity.finalTick`.
pub fn final_tick<L: Lvl, E: EngineOps>(rs: &mut Rs, l: &mut L, pos: BlockPos) {
    let Some(m) = rs.moving.get(&pos).copied() else { return };
    if m.progress_o >= 1.0 {
        return;
    }
    if m.progress < 1.0 {
        l.piston_push_entities(pos, m.state, m.dir, m.extending, m.progress, 1.0);
    }
    rs.moving.remove(&pos);
    l.save_moving_piston(pos, None);
    if kind(l.get(pos)) == K::MovingPiston {
        let ns = if m.source { t().ids.air_state } else { E::update_from_neighbour_shapes(rs, l, m.state, pos) };
        E::set_block(rs, l, pos, ns, fl::ALL, UPDATE_LIMIT);
        E::neighbor_changed_at(rs, l, pos, block(ns));
    }
}

/// `PistonMovingBlockEntity.tick` for every moving block, in ticker order.
pub fn tick_movers<L: Lvl, E: EngineOps>(rs: &mut Rs, l: &mut L) {
    if rs.movers.is_empty() {
        return;
    }
    let mut list = std::mem::take(&mut rs.movers);
    let mut keep = std::mem::take(&mut rs.movers_keep);
    keep.clear();
    let now = l.time();
    for &(pos, uid) in &list {
        let Some(mut m) = rs.moving.get(&pos).copied() else { continue };
        if m.uid != uid {
            continue;
        }
        if !l.be_ticking(pos) {
            keep.push((pos, uid));
            continue;
        }
        m.last_ticked = now;
        m.progress_o = m.progress;
        if m.progress_o >= 1.0 {
            rs.moving.remove(&pos);
            l.save_moving_piston(pos, None);
            if kind(l.get(pos)) == K::MovingPiston {
                let ns = E::update_from_neighbour_shapes(rs, l, m.state, pos);
                if is_air(ns) {
                    E::set_block(rs, l, pos, m.state, fl::INVISIBLE | fl::MOVE_BY_PISTON | fl::KNOWN_SHAPE, UPDATE_LIMIT);
                    let cur = l.get(pos);
                    E::update_or_destroy(rs, l, cur, ns, pos, fl::ALL, UPDATE_LIMIT);
                } else {
                    let ns = if has(ns, P::Waterlogged) { setb(ns, P::Waterlogged, false) } else { ns };
                    E::set_block(rs, l, pos, ns, fl::ALL | fl::MOVE_BY_PISTON, UPDATE_LIMIT);
                    E::neighbor_changed_at(rs, l, pos, block(ns));
                }
            }
        } else {
            let new_progress = (m.progress + 0.5).min(1.0);
            l.piston_push_entities(pos, m.state, m.dir, m.extending, m.progress, new_progress);
            m.progress = new_progress;
            rs.moving.insert(pos, m);
            l.save_moving_piston(pos, Some(m));
            keep.push((pos, uid));
        }
    }
    list.clear();
    let fresh = std::mem::replace(&mut rs.movers, keep);
    rs.movers.extend(fresh);
    rs.movers_keep = list;
}

/// `PistonHeadBlock.isFittingBase`.
pub fn fitting_base(head: u16, base: u16) -> bool {
    let ids = &t().ids;
    let want = if get(head, P::Type) == 0 { ids.piston } else { ids.sticky_piston };
    block(base) == want && on(base, P::Extended) && get(base, P::Facing) == get(head, P::Facing)
}

/// `PistonHeadBlock.canSurvive`.
pub fn head_can_survive<L: Lvl>(l: &L, st: u16, pos: BlockPos) -> bool {
    let base = l.get(rel(pos, opposite(get(st, P::Facing))));
    fitting_base(st, base) || kind(base) == K::MovingPiston && get(base, P::Facing) == get(st, P::Facing)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_pushable_respects_dimension_y_bounds() {
        rine_data::init();
        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        // Nether/End (0..=255): y=0 cannot push down, y=255 cannot push up, y=-1 is out of bounds
        assert!(!is_pushable(stone, BlockPos::new(0, 0, 0), DOWN, false, DOWN, 0, 255));
        assert!(is_pushable(stone, BlockPos::new(0, 0, 0), UP, false, UP, 0, 255));
        assert!(!is_pushable(stone, BlockPos::new(0, 255, 0), UP, false, UP, 0, 255));
        assert!(!is_pushable(stone, BlockPos::new(0, -1, 0), NORTH, false, NORTH, 0, 255));
        // Overworld (-64..=319): y=0 can push down and y=255 can push up
        assert!(is_pushable(stone, BlockPos::new(0, 0, 0), DOWN, false, DOWN, -64, 319));
        assert!(is_pushable(stone, BlockPos::new(0, 255, 0), UP, false, UP, -64, 319));
    }

    #[test]
    fn moving_piston_nbt_roundtrip() {
        rine_data::init();
        let st = rine_data::get().blocks.parse_state("minecraft:oak_stairs[facing=east,half=top]").unwrap();
        let m = Moving { state: st, dir: EAST, extending: true, source: false, progress: 0.5, progress_o: 0.5, last_ticked: 10, uid: 7 };
        let tag = moving_to_nbt(m);
        let decoded = moving_from_nbt(&tag, 99).unwrap();
        assert_eq!(decoded.state, st);
        assert_eq!(decoded.dir, EAST);
        assert!(decoded.extending);
        assert!(!decoded.source);
        assert_eq!(decoded.progress, 0.5);
        assert_eq!(decoded.progress_o, 0.5);
        assert_eq!(decoded.uid, 99);
    }
}
