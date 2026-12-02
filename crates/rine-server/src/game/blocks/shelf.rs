//! Vanilla 26.3 `ShelfBlock`, `ShelfBlockEntity`, and `SideChainPartBlock`.
//!
//! Pure leaf module: O(1) lookup tables for wooden shelf states, 1x3 front-face
//! UV hit-slot geometry (`SelectableSlotContainer`), `SideChainPart` transitions
//! for chains up to 3 powered shelves, 3-slot NBT storage, and comparator bitmask.

use crate::game::blockent;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use std::sync::OnceLock;

/// Number of item slots on a shelf (`ShelfBlockEntity.MAX_ITEMS`).
pub const SLOTS: usize = 3;
/// Maximum connected powered shelves (`ShelfBlock.getMaxChainLength`).
pub const MAX_CHAIN_LEN: usize = 3;

pub const SOUND_ACTIVATE: &str = "minecraft:block.shelf.activate";
pub const SOUND_DEACTIVATE: &str = "minecraft:block.shelf.deactivate";
pub const SOUND_PLACE_ITEM: &str = "minecraft:block.shelf.place_item";
pub const SOUND_TAKE_ITEM: &str = "minecraft:block.shelf.take_item";
pub const SOUND_SINGLE_SWAP: &str = "minecraft:block.shelf.single_swap";
pub const SOUND_MULTI_SWAP: &str = "minecraft:block.shelf.multi_swap";

const DIR_NORTH: u8 = 2;
const DIR_SOUTH: u8 = 3;
const DIR_WEST: u8 = 4;
const DIR_EAST: u8 = 5;

/// Vanilla `SideChainPart` enum values.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum SideChainPart {
    Unconnected = 0,
    Right = 1,
    Center = 2,
    Left = 3,
}

impl SideChainPart {
    #[inline]
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Right,
            2 => Self::Center,
            3 => Self::Left,
            _ => Self::Unconnected,
        }
    }

    #[inline]
    pub fn from_name(s: &str) -> Self {
        match s {
            "right" => Self::Right,
            "center" => Self::Center,
            "left" => Self::Left,
            _ => Self::Unconnected,
        }
    }

    #[inline]
    pub fn is_connected(self) -> bool {
        self != Self::Unconnected
    }

    #[inline]
    pub fn is_connection_towards(self, end_part: Self) -> bool {
        self == Self::Center || self == end_part
    }

    #[inline]
    pub fn is_chain_end(self) -> bool {
        self != Self::Center
    }

    #[inline]
    pub fn when_connected_to_right(self) -> Self {
        match self {
            Self::Unconnected | Self::Left => Self::Left,
            Self::Right | Self::Center => Self::Center,
        }
    }

    #[inline]
    pub fn when_connected_to_left(self) -> Self {
        match self {
            Self::Unconnected | Self::Right => Self::Right,
            Self::Center | Self::Left => Self::Center,
        }
    }

    #[inline]
    pub fn when_disconnected_from_right(self) -> Self {
        match self {
            Self::Unconnected | Self::Left => Self::Unconnected,
            Self::Right | Self::Center => Self::Right,
        }
    }

    #[inline]
    pub fn when_disconnected_from_left(self) -> Self {
        match self {
            Self::Unconnected | Self::Right => Self::Unconnected,
            Self::Center | Self::Left => Self::Left,
        }
    }
}

/// Packed metadata for shelf block states (`u8::MAX` = not a shelf).
/// Bits 0..2: facing (0=N, 1=S, 2=W, 3=E); bit 2: powered; bits 3..5: SideChainPart.
const NOT_SHELF: u8 = u8::MAX;

struct Lut {
    by_state: Vec<u8>,
    /// Per state -> state with each SideChainPart (0..4).
    with_part: Vec<[u16; 4]>,
}

static LUT: OnceLock<Lut> = OnceLock::new();

fn lut() -> &'static Lut {
    LUT.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let n = b.states.len();
        let mut by_state = vec![NOT_SHELF; n];
        let mut with_part = vec![[0u16; 4]; n];
        const PARTS: [&str; 4] = ["unconnected", "right", "center", "left"];

        for bi in &b.blocks {
            let short = bi.name.strip_prefix("minecraft:").unwrap_or(&bi.name);
            if !short.ends_with("_shelf") {
                continue;
            }
            for s in bi.min_state..bi.min_state + bi.state_count {
                let st = s as u16;
                let f = match b.get_prop(st, "facing") {
                    Some("north") => 0u8,
                    Some("south") => 1,
                    Some("west") => 2,
                    Some("east") => 3,
                    _ => continue,
                };
                let pow = u8::from(b.get_prop(st, "powered") == Some("true"));
                let part = SideChainPart::from_name(b.get_prop(st, "side_chain").unwrap_or("unconnected")) as u8;
                by_state[s as usize] = f | (pow << 2) | (part << 3);
                for (pi, pname) in PARTS.iter().enumerate() {
                    with_part[s as usize][pi] = b.with_prop(st, "side_chain", pname).unwrap_or(st);
                }
            }
        }
        Lut { by_state, with_part }
    })
}

#[inline]
pub fn is_shelf(state: u16) -> bool {
    lut().by_state.get(state as usize).copied().unwrap_or(NOT_SHELF) != NOT_SHELF
}

#[inline]
pub fn facing_of(state: u16) -> Option<u8> {
    let p = lut().by_state.get(state as usize).copied().unwrap_or(NOT_SHELF);
    if p == NOT_SHELF {
        return None;
    }
    Some(match p & 3 {
        0 => DIR_NORTH,
        1 => DIR_SOUTH,
        2 => DIR_WEST,
        _ => DIR_EAST,
    })
}

#[inline]
pub fn is_powered(state: u16) -> bool {
    let p = lut().by_state.get(state as usize).copied().unwrap_or(NOT_SHELF);
    p != NOT_SHELF && ((p >> 2) & 1) != 0
}

#[inline]
pub fn is_connectable(state: u16) -> bool {
    is_powered(state)
}

#[inline]
pub fn side_chain_part(state: u16) -> SideChainPart {
    let p = lut().by_state.get(state as usize).copied().unwrap_or(NOT_SHELF);
    if p == NOT_SHELF {
        return SideChainPart::Unconnected;
    }
    SideChainPart::from_u8((p >> 3) & 3)
}

#[inline]
pub fn with_side_chain_part(state: u16, part: SideChainPart) -> u16 {
    let entry = lut().with_part.get(state as usize).copied().unwrap_or([state; 4]);
    let out = entry[part as usize];
    if out == 0 { state } else { out }
}

/// Clockwise direction around Y (`Direction.getClockWise`): "left" from viewer facing the shelf.
#[inline]
pub fn left_dir(facing: u8) -> u8 {
    match facing {
        DIR_NORTH => DIR_EAST,
        DIR_EAST => DIR_SOUTH,
        DIR_SOUTH => DIR_WEST,
        _ => DIR_NORTH,
    }
}

/// Counter-clockwise direction around Y (`Direction.getCounterClockWise`): "right" from viewer.
#[inline]
pub fn right_dir(facing: u8) -> u8 {
    match facing {
        DIR_NORTH => DIR_WEST,
        DIR_WEST => DIR_SOUTH,
        DIR_SOUTH => DIR_EAST,
        _ => DIR_NORTH,
    }
}

#[inline]
fn step_pos(pos: BlockPos, dir: u8, steps: i32) -> BlockPos {
    match dir {
        DIR_NORTH => pos.offset(0, 0, -steps),
        DIR_SOUTH => pos.offset(0, 0, steps),
        DIR_WEST => pos.offset(-steps, 0, 0),
        DIR_EAST => pos.offset(steps, 0, 0),
        _ => pos,
    }
}

/// `SideChainPartBlock.getAllBlocksConnectedTo`: returns 1..=3 shelf positions in left-to-right order.
pub fn connected_blocks<F: Fn(BlockPos) -> u16>(get: F, pos: BlockPos) -> Vec<BlockPos> {
    let st = get(pos);
    if !is_connectable(st) {
        return Vec::new();
    }
    let Some(facing) = facing_of(st) else { return Vec::new() };
    let ldir = left_dir(facing);
    let rdir = right_dir(facing);

    let mut left_list = Vec::with_capacity(MAX_CHAIN_LEN);
    for steps in 1..MAX_CHAIN_LEN as i32 {
        let np = step_pos(pos, ldir, steps);
        let ns = get(np);
        if !is_connectable(ns) || facing_of(ns) != Some(facing) {
            break;
        }
        let part = side_chain_part(ns);
        if part.is_connection_towards(SideChainPart::Left) {
            left_list.push(np);
        }
        if part.is_chain_end() {
            break;
        }
    }
    left_list.reverse();
    left_list.push(pos);

    for steps in 1..MAX_CHAIN_LEN as i32 {
        let np = step_pos(pos, rdir, steps);
        let ns = get(np);
        if !is_connectable(ns) || facing_of(ns) != Some(facing) {
            break;
        }
        let part = side_chain_part(ns);
        if part.is_connection_towards(SideChainPart::Right) {
            left_list.push(np);
        }
        if part.is_chain_end() {
            break;
        }
    }
    left_list
}

/// Computes `SideChainPartBlock.updateSelfAndNeighborsOnPoweringUp` updates `(pos, new_state)`.
pub fn plan_power_up<F: Fn(BlockPos) -> u16>(get: &F, pos: BlockPos, state: u16, old_state: u16) -> Vec<(BlockPos, u16)> {
    let mut updates = Vec::new();
    if !is_connectable(state) {
        return updates;
    }
    let is_getting_connected = side_chain_part(state).is_connected();
    let was_connected = is_connectable(old_state) && side_chain_part(old_state).is_connected();
    if is_getting_connected || was_connected {
        return updates;
    }
    let Some(facing) = facing_of(state) else { return updates };
    let lp = step_pos(pos, left_dir(facing), 1);
    let rp = step_pos(pos, right_dir(facing), 1);
    let ls = get(lp);
    let rs = get(rp);
    let left_conn = is_connectable(ls) && facing_of(ls) == Some(facing);
    let right_conn = is_connectable(rs) && facing_of(rs) == Some(facing);

    let left_len = if left_conn { connected_blocks(get, lp).len() } else { 0 };
    let right_len = if right_conn { connected_blocks(get, rp).len() } else { 0 };

    let mut self_part = SideChainPart::Unconnected;
    let mut chain_len = 1usize;
    if left_len > 0 && chain_len + left_len <= MAX_CHAIN_LEN {
        self_part = self_part.when_connected_to_left();
        let next_left = side_chain_part(ls).when_connected_to_right();
        if next_left != side_chain_part(ls) {
            updates.push((lp, with_side_chain_part(ls, next_left)));
        }
        chain_len += left_len;
    }
    if right_len > 0 && chain_len + right_len <= MAX_CHAIN_LEN {
        self_part = self_part.when_connected_to_right();
        let next_right = side_chain_part(rs).when_connected_to_left();
        if next_right != side_chain_part(rs) {
            updates.push((rp, with_side_chain_part(rs, next_right)));
        }
    }
    if self_part != side_chain_part(state) {
        updates.push((pos, with_side_chain_part(state, self_part)));
    }
    updates
}

/// Computes `SideChainPartBlock.updateNeighborsAfterPoweringDown` updates `(pos, new_state)`.
pub fn plan_power_down<F: Fn(BlockPos) -> u16>(get: &F, pos: BlockPos, state: u16) -> Vec<(BlockPos, u16)> {
    let mut updates = Vec::new();
    let Some(facing) = facing_of(state) else { return updates };
    let lp = step_pos(pos, left_dir(facing), 1);
    let ls = get(lp);
    if is_connectable(ls) && facing_of(ls) == Some(facing) {
        let next = side_chain_part(ls).when_disconnected_from_right();
        if next != side_chain_part(ls) {
            updates.push((lp, with_side_chain_part(ls, next)));
        }
    }
    let rp = step_pos(pos, right_dir(facing), 1);
    let rs = get(rp);
    if is_connectable(rs) && facing_of(rs) == Some(facing) {
        let next = side_chain_part(rs).when_disconnected_from_left();
        if next != side_chain_part(rs) {
            updates.push((rp, with_side_chain_part(rs, next)));
        }
    }
    updates
}

/// Exact port of `SelectableSlotContainer.getHitSlot` for a 1-row, 3-column shelf.
#[inline]
pub fn hit_slot(state: u16, face: u8, cursor: (f32, f32, f32)) -> Option<usize> {
    let facing = facing_of(state)?;
    if facing != face {
        return None;
    }
    let rel_x = match facing {
        DIR_NORTH => 1.0 - cursor.0,
        DIR_SOUTH => cursor.0,
        DIR_WEST => cursor.2,
        DIR_EAST => 1.0 - cursor.2,
        _ => return None,
    };
    let targeted_pixel = rel_x * 16.0_f32;
    let section_size = 16.0_f32 / (SLOTS as f32);
    let col = (targeted_pixel / section_size).floor() as i32;
    Some(col.clamp(0, (SLOTS as i32) - 1) as usize)
}

/// 3-slot shelf block entity data (`ShelfBlockEntity`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shelf {
    pub items: [Stack; SLOTS],
    pub align_items_to_bottom: bool,
}

impl Shelf {
    pub fn from_nbt(nbt: Option<&Tag>) -> Self {
        let mut s = Self::default();
        let Some(tag) = nbt else { return s };
        if let Some(items_tag) = tag.get("Items") {
            let loaded = blockent::items_from_tag(items_tag, SLOTS);
            for (i, item) in loaded.into_iter().take(SLOTS).enumerate() {
                s.items[i] = item;
            }
        }
        s.align_items_to_bottom = matches!(tag.get("align_items_to_bottom"), Some(Tag::Byte(b)) if *b != 0);
        s
    }

    pub fn to_nbt(&self) -> Tag {
        let mut tag = Tag::compound();
        blockent::put(&mut tag, "Items", blockent::items_tag(&self.items));
        blockent::put(&mut tag, "align_items_to_bottom", Tag::Byte(i8::from(self.align_items_to_bottom)));
        tag
    }

    /// `ShelfBlockEntity.swapItemNoUpdate(slot, held)`: swaps `items[slot]` with `held`, returns previous item.
    #[inline]
    pub fn swap_item(&mut self, slot: usize, held: Stack) -> Stack {
        if slot >= SLOTS {
            return held;
        }
        std::mem::replace(&mut self.items[slot], held)
    }

    /// `ShelfBlock.getAnalogOutputSignal`: bitmask `bit0 | (bit1 << 1) | (bit2 << 2)` (`0..=7`).
    #[inline]
    pub fn analog_signal(&self) -> u8 {
        let b0 = u8::from(!self.items[0].is_empty());
        let b1 = u8::from(!self.items[1].is_empty());
        let b2 = u8::from(!self.items[2].is_empty());
        b0 | (b1 << 1) | (b2 << 2)
    }
}

/// Computes the exact hotbar slot index (`0..=8`) swapped with `(part_index, slot)` in a chain of `chain_len` shelves.
/// Matches `ShelfBlock.swapHotbar`: `9 - (connectedBlocks.size() - shelfPartIndex) * 3 + slot`.
#[inline]
pub fn hotbar_slot_for(chain_len: usize, part_index: usize, slot: usize) -> Option<usize> {
    let idx = 9isize - ((chain_len as isize - part_index as isize) * SLOTS as isize) + slot as isize;
    (0..9).contains(&idx).then_some(idx as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelf_nbt_and_comparator_bitmask() {
        rine_data::init();
        let diamond = rine_data::get().items.by_name("diamond").unwrap().id;
        let stick = rine_data::get().items.by_name("stick").unwrap().id;

        let mut sh = Shelf::default();
        assert_eq!(sh.analog_signal(), 0);
        sh.swap_item(0, Stack::new(diamond, 5));
        assert_eq!(sh.analog_signal(), 1);
        sh.swap_item(2, Stack::new(stick, 12));
        assert_eq!(sh.analog_signal(), 0b101);
        sh.align_items_to_bottom = true;

        let nbt = sh.to_nbt();
        let restored = Shelf::from_nbt(Some(&nbt));
        assert_eq!(restored, sh);
        assert_eq!(restored.analog_signal(), 5);
    }

    #[test]
    fn shelf_hit_slot_and_hotbar_mapping() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let st = b.with_prop(b.default_state("oak_shelf"), "facing", "south").unwrap();
        assert_eq!(hit_slot(st, DIR_SOUTH, (0.1, 0.5, 1.0)), Some(0));
        assert_eq!(hit_slot(st, DIR_SOUTH, (0.5, 0.5, 1.0)), Some(1));
        assert_eq!(hit_slot(st, DIR_SOUTH, (0.9, 0.5, 1.0)), Some(2));
        assert_eq!(hit_slot(st, DIR_NORTH, (0.5, 0.5, 0.0)), None);

        // 1 shelf -> hotbar 6, 7, 8
        assert_eq!(hotbar_slot_for(1, 0, 0), Some(6));
        assert_eq!(hotbar_slot_for(1, 0, 2), Some(8));
        // 3 shelves -> hotbar 0..8
        assert_eq!(hotbar_slot_for(3, 0, 0), Some(0));
        assert_eq!(hotbar_slot_for(3, 1, 1), Some(4));
        assert_eq!(hotbar_slot_for(3, 2, 2), Some(8));
    }

    #[test]
    fn side_chain_three_shelves_connect_and_disconnect() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let base = b.with_prop(b.default_state("oak_shelf"), "facing", "north").unwrap();
        let pow = b.with_prop(base, "powered", "true").unwrap();

        let mut map = ahash::AHashMap::new();
        let p0 = BlockPos::new(0, 64, 0);
        let p1 = BlockPos::new(1, 64, 0); // left of north is east (+X)
        let p2 = BlockPos::new(2, 64, 0);
        let p3 = BlockPos::new(3, 64, 0);

        map.insert(p0, pow);
        for (p, s) in plan_power_up(&|q| map.get(&q).copied().unwrap_or(0), p0, pow, base) {
            map.insert(p, s);
        }
        assert_eq!(side_chain_part(map[&p0]), SideChainPart::Unconnected);

        // Power p1 (left of p0) -> p1 connects right to p0, p0 connects left to p1
        map.insert(p1, pow);
        for (p, s) in plan_power_up(&|q| map.get(&q).copied().unwrap_or(0), p1, pow, base) {
            map.insert(p, s);
        }
        assert_eq!(side_chain_part(map[&p1]), SideChainPart::Left);
        assert_eq!(side_chain_part(map[&p0]), SideChainPart::Right);
        assert_eq!(connected_blocks(|q| map.get(&q).copied().unwrap_or(0), p0), vec![p1, p0]);

        // Power p2 -> 3-shelf chain: p2(left) - p1(center) - p0(right)
        map.insert(p2, pow);
        for (p, s) in plan_power_up(&|q| map.get(&q).copied().unwrap_or(0), p2, pow, base) {
            map.insert(p, s);
        }
        assert_eq!(side_chain_part(map[&p2]), SideChainPart::Left);
        assert_eq!(side_chain_part(map[&p1]), SideChainPart::Center);
        assert_eq!(side_chain_part(map[&p0]), SideChainPart::Right);
        assert_eq!(connected_blocks(|q| map.get(&q).copied().unwrap_or(0), p1), vec![p2, p1, p0]);

        // 4th shelf p3 cannot join chain > 3 -> stays unconnected
        map.insert(p3, pow);
        for (p, s) in plan_power_up(&|q| map.get(&q).copied().unwrap_or(0), p3, pow, base) {
            map.insert(p, s);
        }
        assert_eq!(side_chain_part(map[&p3]), SideChainPart::Unconnected);

        // Power down middle p1 -> p2 and p0 disconnect
        map.insert(p1, base);
        for (p, s) in plan_power_down(&|q| map.get(&q).copied().unwrap_or(0), p1, pow) {
            map.insert(p, s);
        }
        assert_eq!(side_chain_part(map[&p2]), SideChainPart::Unconnected);
        assert_eq!(side_chain_part(map[&p0]), SideChainPart::Unconnected);
    }
}
