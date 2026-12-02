//! Vanilla 26.3 `CrafterBlock` and `CrafterBlockEntity` (`net.minecraft.world.level.block.CrafterBlock`,
//! `net.minecraft.world.level.block.entity.CrafterBlockEntity`).
//!
//! Deep leaf module: owns precomputed O(1) per-state LUTs (`front_dir`, `triggered`,
//! `with_crafting`), the 9-slot `Crafter` block entity with 9-bit `disabled_mask`,
//! NBT persistence (`Items`, `disabled_slots`, `triggered`, `crafting_ticks_remaining`),
//! round-robin hopper insertion (`canPlaceItem` / `smallerStackExist`), and comparator signal.

use crate::game::blockent;
use crate::game::player::max_stack;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use std::sync::OnceLock;

/// Number of crafting slots (`CrafterBlockEntity.CONTAINER_SIZE`).
pub const SLOTS: usize = 9;
/// `CrafterBlock.MAX_CRAFTING_TICKS`.
pub const MAX_CRAFTING_TICKS: i32 = 6;
/// `CrafterBlockEntity.DATA_TRIGGERED`.
pub const DATA_TRIGGERED: i32 = 9;
/// `CrafterBlockEntity.NUM_DATA`.
pub const NUM_DATA: usize = 10;
/// `LevelEvent.SOUND_CRAFTER_CRAFT`.
pub const SOUND_CRAFT: i32 = 1049;
/// `LevelEvent.SOUND_CRAFTER_FAIL`.
pub const SOUND_FAIL: i32 = 1050;
/// `LevelEvent.PARTICLES_SHOOT_WHITE_SMOKE`.
pub const PARTICLES_WHITE_SMOKE: i32 = 2010;

// Protocol direction ids (`Direction.get3DDataValue()`).
const DIR_DOWN: u8 = 0;
const DIR_UP: u8 = 1;
const DIR_NORTH: u8 = 2;
const DIR_SOUTH: u8 = 3;
const DIR_WEST: u8 = 4;
const DIR_EAST: u8 = 5;

const NOT_CRAFTER: u8 = 255;

struct Lut {
    /// Per block state: `NOT_CRAFTER` (255), or `(front_dir & 7) | ((triggered as u8) << 3) | ((crafting as u8) << 4)`.
    meta: Vec<u8>,
    /// Per block state: state id with `crafting=false` (or self if unchanged/not crafter).
    uncrafting: Vec<u16>,
    /// Per block state: state id with `crafting=true` (or self if unchanged/not crafter).
    crafting: Vec<u16>,
}

static LUT: OnceLock<Lut> = OnceLock::new();

fn orientation_front(orient: &str) -> Option<u8> {
    if orient.starts_with("down_") {
        Some(DIR_DOWN)
    } else if orient.starts_with("up_") {
        Some(DIR_UP)
    } else if orient.starts_with("north_") {
        Some(DIR_NORTH)
    } else if orient.starts_with("south_") {
        Some(DIR_SOUTH)
    } else if orient.starts_with("west_") {
        Some(DIR_WEST)
    } else if orient.starts_with("east_") {
        Some(DIR_EAST)
    } else {
        None
    }
}

fn lut() -> &'static Lut {
    LUT.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let n = b.states.len();
        let mut meta = vec![NOT_CRAFTER; n];
        let mut uncrafting: Vec<u16> = (0..n).map(|i| i as u16).collect();
        let mut crafting: Vec<u16> = uncrafting.clone();

        if let Some(bi) = b.block("minecraft:crafter") {
            let base = bi.min_state as usize;
            let count = bi.state_count as usize;
            for s in base..base + count {
                let st = s as u16;
                let Some(orient) = b.get_prop(st, "orientation") else { continue };
                let Some(front) = orientation_front(orient) else { continue };
                let trig = b.get_prop(st, "triggered") == Some("true");
                let craft = b.get_prop(st, "crafting") == Some("true");
                meta[s] = front | (u8::from(trig) << 3) | (u8::from(craft) << 4);
                uncrafting[s] = b.with_prop(st, "crafting", "false").unwrap_or(st);
                crafting[s] = b.with_prop(st, "crafting", "true").unwrap_or(st);
            }
        }

        Lut { meta, uncrafting, crafting }
    })
}

/// True if `state` is any variant of `minecraft:crafter`.
#[inline]
pub fn is_crafter_state(state: u16) -> bool {
    lut().meta.get(state as usize).copied().unwrap_or(NOT_CRAFTER) != NOT_CRAFTER
}

/// Protocol front direction (`0..=5`) of `CrafterBlock` (`ORIENTATION.front()`).
#[inline]
pub fn front_dir(state: u16) -> Option<u8> {
    let m = lut().meta.get(state as usize).copied().unwrap_or(NOT_CRAFTER);
    (m != NOT_CRAFTER).then_some(m & 7)
}

/// True if `state` is a crafter with `triggered=true`.
#[inline]
pub fn triggered_of(state: u16) -> bool {
    let m = lut().meta.get(state as usize).copied().unwrap_or(NOT_CRAFTER);
    m != NOT_CRAFTER && ((m >> 3) & 1) != 0
}

/// Returns `state` with `crafting` set to `val`.
#[inline]
pub fn with_crafting(state: u16, val: bool) -> u16 {
    let l = lut();
    let table = if val { &l.crafting } else { &l.uncrafting };
    table.get(state as usize).copied().unwrap_or(state)
}

/// Live state of a `CrafterBlockEntity`.
#[derive(Clone, Debug)]
pub struct Crafter {
    items: [Stack; SLOTS],
    disabled_mask: u16,
    triggered: bool,
    crafting_ticks_remaining: i32,
}

impl Default for Crafter {
    fn default() -> Self {
        Self::new(false)
    }
}

impl Crafter {
    #[inline]
    pub fn new(triggered: bool) -> Self {
        Self {
            items: std::array::from_fn(|_| Stack::EMPTY),
            disabled_mask: 0,
            triggered,
            crafting_ticks_remaining: 0,
        }
    }

    /// `CrafterBlockEntity.loadAdditional` + `CrafterBlock.newBlockEntity` fallback.
    pub fn from_nbt(nbt: Option<&Tag>, block_triggered: bool) -> Self {
        let mut c = Self::new(block_triggered);
        let Some(t) = nbt else { return c };
        c.crafting_ticks_remaining = blockent::int_of(t, "crafting_ticks_remaining").unwrap_or(0);
        if let Some(items_tag) = t.get("Items") {
            let loaded = blockent::items_from_tag(items_tag, SLOTS);
            for (dst, src) in c.items.iter_mut().zip(loaded.into_iter()) {
                *dst = src;
            }
        }
        if let Some(Tag::IntArray(arr)) = t.get("disabled_slots") {
            for &ix in arr {
                if (0..SLOTS as i32).contains(&ix) && c.items[ix as usize].is_empty() {
                    c.disabled_mask |= 1u16 << ix;
                }
            }
        }
        if let Some(trig) = blockent::int_of(t, "triggered") {
            c.triggered = trig != 0;
        }
        c
    }

    /// `CrafterBlockEntity.saveAdditional`.
    pub fn write_nbt(&self, out: &mut Tag) {
        blockent::put(out, "crafting_ticks_remaining", Tag::Int(self.crafting_ticks_remaining));
        blockent::put(out, "Items", blockent::items_tag(&self.items));
        let mut disabled = Vec::new();
        for i in 0..SLOTS {
            if self.is_slot_disabled(i) {
                disabled.push(i as i32);
            }
        }
        blockent::put(out, "disabled_slots", Tag::IntArray(disabled));
        blockent::put(out, "triggered", Tag::Int(i32::from(self.triggered)));
    }

    /// True when no items are stored, no slots are disabled, not triggered, and not crafting.
    #[inline]
    pub fn is_default(&self) -> bool {
        self.disabled_mask == 0
            && !self.triggered
            && self.crafting_ticks_remaining == 0
            && self.items.iter().all(Stack::is_empty)
    }

    #[inline]
    pub fn items(&self) -> &[Stack; SLOTS] {
        &self.items
    }

    #[inline]
    pub fn disabled_mask(&self) -> u16 {
        self.disabled_mask
    }

    #[inline]
    pub fn is_slot_disabled(&self, slot: usize) -> bool {
        slot < SLOTS && ((self.disabled_mask >> slot) & 1) != 0
    }

    #[inline]
    pub fn is_triggered(&self) -> bool {
        self.triggered
    }

    /// Sets `triggered` (`CrafterBlockEntity.setTriggered`), returning `true` if changed.
    #[inline]
    pub fn set_triggered(&mut self, value: bool) -> bool {
        if self.triggered == value {
            return false;
        }
        self.triggered = value;
        true
    }

    /// `CrafterBlockEntity.setSlotState`: toggles slot only when empty (`slotCanBeDisabled`).
    /// Returns `true` if the request was valid and changed the mask.
    pub fn set_slot_state(&mut self, slot: usize, enabled: bool) -> bool {
        if slot >= SLOTS || !self.items[slot].is_empty() {
            return false;
        }
        let bit = 1u16 << slot;
        let next = if enabled { self.disabled_mask & !bit } else { self.disabled_mask | bit };
        if next == self.disabled_mask {
            return false;
        }
        self.disabled_mask = next;
        true
    }

    /// `CrafterBlockEntity.setItem`: clears disabled flag when a slot is written and stores `stack`.
    pub fn set_slot(&mut self, slot: usize, stack: Stack) {
        if slot >= SLOTS {
            return;
        }
        self.disabled_mask &= !(1u16 << slot);
        self.items[slot] = stack;
    }

    /// Replaces all 9 slots (from menu clicks, `/item`, `/data merge`, or Ctrl+Pick).
    /// Non-empty slots automatically re-enable (`CrafterBlockEntity.setItem`).
    pub fn replace_items(&mut self, next: &[Stack]) {
        for i in 0..SLOTS {
            let s = next.get(i).cloned().unwrap_or(Stack::EMPTY);
            if !s.is_empty() {
                self.disabled_mask &= !(1u16 << i);
            }
            self.items[i] = s;
        }
    }

    /// `CrafterBlockEntity.canPlaceItem` + `smallerStackExist` (round-robin hopper insertion).
    pub fn can_place_item(&self, slot: usize) -> bool {
        can_place_in_slots(&self.items, self.disabled_mask, slot)
    }

    /// Starts the 6-tick `crafting=true` animation (`CrafterBlock.dispenseFrom`).
    #[inline]
    pub fn start_crafting(&mut self) {
        self.crafting_ticks_remaining = MAX_CRAFTING_TICKS;
    }

    #[inline]
    pub fn is_crafting_active(&self) -> bool {
        self.crafting_ticks_remaining > 0
    }

    /// `CrafterBlockEntity.craftingTicksRemaining` setter (used by NBT / `/data merge`).
    #[inline]
    pub fn set_crafting_ticks(&mut self, ticks: i32) {
        self.crafting_ticks_remaining = ticks.max(0);
    }

    #[inline]
    pub fn crafting_ticks(&self) -> i32 {
        self.crafting_ticks_remaining
    }

    /// `CrafterBlockEntity.serverTick`: decrements `crafting_ticks_remaining`.
    /// Returns `true` on the tick it reaches 0 (caller clears `CrafterBlock.CRAFTING`).
    #[inline]
    pub fn tick_crafting(&mut self) -> bool {
        let next = self.crafting_ticks_remaining - 1;
        if next >= 0 {
            self.crafting_ticks_remaining = next;
            return next == 0;
        }
        false
    }

    /// Consumes 1 from every non-empty slot after `CrafterBlock.dispenseFrom` succeeds.
    pub fn consume_craft_inputs(&mut self) {
        for s in &mut self.items {
            if !s.is_empty() {
                s.count -= 1;
                if s.count <= 0 {
                    *s = Stack::EMPTY;
                }
            }
        }
    }

    /// `CrafterBlockEntity.getRedstoneSignal`: count of occupied or disabled slots (`0..=9`).
    #[inline]
    pub fn analog_signal(&self) -> u8 {
        let mut count = 0u8;
        for i in 0..SLOTS {
            if !self.items[i].is_empty() || self.is_slot_disabled(i) {
                count += 1;
            }
        }
        count
    }

    /// 10 `ContainerData` values for `CrafterMenu`: `[slot0..8_disabled, triggered]`.
    #[inline]
    pub fn data_values(&self) -> [i32; NUM_DATA] {
        let mut out = [0i32; NUM_DATA];
        for (i, v) in out[..SLOTS].iter_mut().enumerate() {
            *v = i32::from(self.is_slot_disabled(i));
        }
        out[DATA_TRIGGERED as usize] = i32::from(self.triggered);
        out
    }
}

/// Pure `CrafterBlockEntity.canPlaceItem` + `smallerStackExist` over a 9-slot slice and bitmask.
/// Used both by `Crafter::can_place_item` and by zero-lookup hopper insertion in `blockinv`.
#[inline]
pub fn can_place_in_slots(items: &[Stack], disabled_mask: u16, slot: usize) -> bool {
    if slot >= SLOTS || ((disabled_mask >> slot) & 1) != 0 {
        return false;
    }
    let cur = &items[slot];
    if cur.is_empty() {
        return true;
    }
    let cur_count = cur.count;
    if cur_count >= max_stack(cur.item) {
        return false;
    }
    for (i, other) in items.iter().enumerate().take(SLOTS).skip(slot + 1) {
        if ((disabled_mask >> i) & 1) == 0 && (other.is_empty() || (other.count < cur_count && other.same_kind(cur))) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str) -> u32 {
        rine_data::init();
        rine_data::get().items.by_name(name).unwrap().id
    }

    #[test]
    fn crafter_state_lut_covers_all_orientations() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let base = b.default_state("minecraft:crafter");
        assert!(is_crafter_state(base));
        assert_eq!(front_dir(base), Some(DIR_NORTH));
        assert!(!triggered_of(base));

        for (orient, expected_dir) in [
            ("down_east", DIR_DOWN),
            ("down_north", DIR_DOWN),
            ("up_south", DIR_UP),
            ("north_up", DIR_NORTH),
            ("south_up", DIR_SOUTH),
            ("west_up", DIR_WEST),
            ("east_up", DIR_EAST),
        ] {
            let st = b.with_prop(base, "orientation", orient).unwrap();
            assert_eq!(front_dir(st), Some(expected_dir), "orientation {orient}");
            let trig = b.with_prop(st, "triggered", "true").unwrap();
            assert!(triggered_of(trig));
            let craft = with_crafting(trig, true);
            assert_eq!(b.get_prop(craft, "crafting"), Some("true"));
            assert_eq!(with_crafting(craft, false), trig);
        }
        assert!(!is_crafter_state(b.default_state("minecraft:stone")));
    }

    #[test]
    fn slot_state_and_analog_signal_parity() {
        let mut c = Crafter::new(false);
        assert_eq!(c.analog_signal(), 0);
        // Empty slot can be disabled and contributes +1 to comparator signal.
        assert!(c.set_slot_state(0, false));
        assert!(c.set_slot_state(4, false));
        assert_eq!(c.analog_signal(), 2);
        assert!(!c.set_slot_state(4, false)); // already disabled

        // Occupied slot cannot be disabled.
        c.set_slot(1, Stack::new(item("oak_planks"), 32));
        assert!(!c.set_slot_state(1, false));
        assert_eq!(c.analog_signal(), 3);

        // Re-enabling works when empty.
        assert!(c.set_slot_state(0, true));
        assert_eq!(c.analog_signal(), 2);
    }

    #[test]
    fn round_robin_can_place_item_and_smaller_stack_exist() {
        let cobble = item("cobblestone");
        let mut c = Crafter::new(false);
        // Disable corners (0, 2, 6, 8)
        for s in [0, 2, 6, 8] {
            assert!(c.set_slot_state(s, false));
        }
        // Disabled slots reject placement; first enabled empty slot is 1.
        assert!(!c.can_place_item(0));
        assert!(c.can_place_item(1));
        c.set_slot(1, Stack::new(cobble, 1));
        // Slot 1 has 1, later slot 3 is empty -> slot 1 must reject so hopper fills 3.
        assert!(!c.can_place_item(1));
        assert!(c.can_place_item(3));

        // Fill remaining enabled slots (3, 4, 5, 7) with 1 each.
        for s in [3, 4, 5, 7] {
            c.set_slot(s, Stack::new(cobble, 1));
        }
        // Now all enabled slots have count 1 -> slot 1 is eligible again!
        assert!(c.can_place_item(1));
        c.set_slot(1, Stack::new(cobble, 2));
        // Slot 1 has 2 while slot 3 has 1 -> slot 1 rejects until 3, 4, 5, 7 catch up.
        assert!(!c.can_place_item(1));
        assert!(c.can_place_item(3));
    }

    #[test]
    fn nbt_roundtrip_and_crafting_ticks() {
        let mut c = Crafter::new(true);
        c.set_slot(2, Stack::new(item("iron_ingot"), 4));
        assert!(c.set_slot_state(0, false));
        assert!(c.set_slot_state(8, false));
        c.start_crafting();
        assert_eq!(c.crafting_ticks(), 6);
        for step in 1..=5 {
            assert!(!c.tick_crafting(), "tick {step} must not finish yet");
        }
        assert!(c.tick_crafting(), "tick 6 must clear CRAFTING");
        assert!(!c.tick_crafting());

        let mut tag = Tag::compound();
        c.write_nbt(&mut tag);
        let loaded = Crafter::from_nbt(Some(&tag), false);
        assert!(loaded.is_triggered());
        assert!(loaded.is_slot_disabled(0));
        assert!(loaded.is_slot_disabled(8));
        assert!(!loaded.is_slot_disabled(2));
        assert_eq!(loaded.items()[2].count, 4);
    }
}
