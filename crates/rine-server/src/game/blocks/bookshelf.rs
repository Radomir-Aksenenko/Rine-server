//! Vanilla 26.3 `ChiseledBookShelfBlock`, `ChiseledBookShelfBlockEntity`,
//! and `SelectableSlotContainer` (2 rows x 3 columns = 6 slots).
//!
//! Pure leaf module: owns precomputed O(1) lookup tables (`bookshelf_books`
//! item tag, per-state facing/mask decoding, and `[u16; 256]` state re-encoding),
//! exact front-face UV hit-slot geometry, and the 6-slot block entity state.

use crate::game::blockent;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use std::sync::OnceLock;

/// Number of book slots (`ChiseledBookShelfBlock.MAX_BOOKS_IN_STORAGE`).
pub const SLOTS: usize = 6;
const ROWS: usize = 2;
const COLS: usize = 3;

/// Default `last_interacted_slot` (`ChiseledBookShelfBlockEntity.DEFAULT_LAST_INTERACTED_SLOT`).
pub const DEFAULT_LAST_SLOT: i32 = -1;

/// Vanilla sound events (`ChiseledBookShelfBlock.addBook` / `removeBook`).
pub const SOUND_INSERT: &str = "minecraft:block.chiseled_bookshelf.insert";
pub const SOUND_INSERT_ENCHANTED: &str = "minecraft:block.chiseled_bookshelf.insert_enchanted";
pub const SOUND_PICKUP: &str = "minecraft:block.chiseled_bookshelf.pickup";
pub const SOUND_PICKUP_ENCHANTED: &str = "minecraft:block.chiseled_bookshelf.pickup_enchanted";

const SLOT_PROPS: [&str; SLOTS] = [
    "slot_0_occupied",
    "slot_1_occupied",
    "slot_2_occupied",
    "slot_3_occupied",
    "slot_4_occupied",
    "slot_5_occupied",
];

// Protocol direction ids (matching `net.minecraft.core.Direction.get3DDataValue()`).
const DIR_NORTH: u8 = 2;
const DIR_SOUTH: u8 = 3;
const DIR_WEST: u8 = 4;
const DIR_EAST: u8 = 5;

/// Packed state metadata for `minecraft:chiseled_bookshelf` states.
/// `u16::MAX` means "not a chiseled bookshelf".
/// Otherwise: bits 0..6 = `slot_0..5_occupied` mask, bits 6..8 = facing index (0=N, 1=S, 2=W, 3=E).
const NOT_BOOKSHELF: u16 = u16::MAX;

struct Lut {
    /// Indexed by block state id -> packed `(facing_idx << 6) | mask`, or `NOT_BOOKSHELF`.
    by_state: Vec<u16>,
    /// Indexed by `(facing_idx << 6) | mask` -> exact vanilla block state id.
    encode: [u16; 256],
    /// Dense item lookup built from `#minecraft:bookshelf_books`.
    bookshelf_book: Vec<bool>,
    enchanted_book_id: u32,
}

static LUT: OnceLock<Lut> = OnceLock::new();

fn lut() -> &'static Lut {
    LUT.get_or_init(|| {
        let d = rine_data::get();
        let b = &d.blocks;
        let mut by_state = vec![NOT_BOOKSHELF; b.states.len()];
        let mut encode = [0u16; 256];

        if let Some(bi) = b.block("minecraft:chiseled_bookshelf") {
            let base = bi.min_state as usize;
            let count = bi.state_count as usize;
            for s in base..base + count {
                let st = s as u16;
                let facing_idx: u8 = match b.get_prop(st, "facing") {
                    Some("north") => 0,
                    Some("south") => 1,
                    Some("west") => 2,
                    Some("east") => 3,
                    _ => continue,
                };
                let mut mask: u8 = 0;
                for (i, prop) in SLOT_PROPS.iter().enumerate() {
                    if b.get_prop(st, prop) == Some("true") {
                        mask |= 1u8 << i;
                    }
                }
                let packed = (facing_idx << 6) | mask;
                by_state[s] = packed as u16;
                encode[packed as usize] = st;
            }
        }

        let mut bookshelf_book = vec![false; d.items.items.len()];
        if let Some(names) = d.registries.tags.get("minecraft:item").and_then(|t| t.get("minecraft:bookshelf_books")) {
            for name in names {
                if let Some(it) = d.items.by_name(name) {
                    if let Some(slot) = bookshelf_book.get_mut(it.id as usize) {
                        *slot = true;
                    }
                }
            }
        } else {
            // Fallback matching `VanillaItemTagsProvider` (26.3) if tag table is absent.
            for name in [
                "minecraft:book",
                "minecraft:written_book",
                "minecraft:enchanted_book",
                "minecraft:writable_book",
                "minecraft:knowledge_book",
            ] {
                if let Some(it) = d.items.by_name(name) {
                    if let Some(slot) = bookshelf_book.get_mut(it.id as usize) {
                        *slot = true;
                    }
                }
            }
        }
        let enchanted_book_id = d.items.by_name("minecraft:enchanted_book").map_or(u32::MAX, |i| i.id);

        Lut {
            by_state,
            encode,
            bookshelf_book,
            enchanted_book_id,
        }
    })
}

#[inline]
fn packed_of(state: u16) -> Option<u8> {
    let v = lut().by_state.get(state as usize).copied().unwrap_or(NOT_BOOKSHELF);
    (v != NOT_BOOKSHELF).then_some(v as u8)
}

/// True if `state` is any variant of `minecraft:chiseled_bookshelf`.
#[inline]
pub fn is_bookshelf_state(state: u16) -> bool {
    packed_of(state).is_some()
}

/// True if `item_id` belongs to `#minecraft:bookshelf_books`.
#[inline]
pub fn is_bookshelf_book(item_id: u32) -> bool {
    lut().bookshelf_book.get(item_id as usize).copied().unwrap_or(false)
}

/// True if `item_id` is `minecraft:enchanted_book`.
#[inline]
pub fn is_enchanted_book(item_id: u32) -> bool {
    item_id == lut().enchanted_book_id
}

/// Protocol facing direction (`2=north, 3=south, 4=west, 5=east`) of a chiseled bookshelf state.
#[inline]
pub fn facing_of(state: u16) -> Option<u8> {
    let packed = packed_of(state)?;
    Some(match packed >> 6 {
        0 => DIR_NORTH,
        1 => DIR_SOUTH,
        2 => DIR_WEST,
        _ => DIR_EAST,
    })
}

/// True when `slot_N_occupied` is true on blockstate `state`.
#[inline]
pub fn slot_occupied(state: u16, slot: usize) -> bool {
    if slot >= SLOTS {
        return false;
    }
    packed_of(state).is_some_and(|p| ((p >> slot) & 1) != 0)
}

/// Returns the chiseled bookshelf state with the same `facing` as `state` and
/// `slot_0..5_occupied` set from the low 6 bits of `mask`.
#[inline]
pub fn state_with_mask(state: u16, mask: u8) -> u16 {
    let Some(packed) = packed_of(state) else { return state };
    let idx = ((packed & 0xC0) | (mask & 0x3F)) as usize;
    let out = lut().encode[idx];
    if out == 0 { state } else { out }
}

/// Exact port of `SelectableSlotContainer.getSection(float, int)`.
#[inline]
fn get_section(relative_coord: f32, max_sections: usize) -> usize {
    let targeted_pixel = relative_coord * 16.0_f32;
    let section_size = 16.0_f32 / (max_sections as f32);
    let idx = (targeted_pixel / section_size).floor() as i32;
    idx.clamp(0, max_sections as i32 - 1) as usize
}

/// Exact port of `SelectableSlotContainer.getHitSlot` +
/// `getRelativeHitCoordinatesForBlockFace` for a 2x3 chiseled bookshelf.
///
/// `face` is the clicked protocol direction (`0=down, 1=up, 2=north, 3=south, 4=west, 5=east`).
/// `cursor` is the block-relative hit offset `(cx, cy, cz)` from `ServerboundUseItemOnPacket`.
#[inline]
pub fn hit_slot(state: u16, face: u8, cursor: (f32, f32, f32)) -> Option<usize> {
    let facing = facing_of(state)?;
    if facing != face {
        return None;
    }
    let (cx, cy, cz) = cursor;
    // `getRelativeHitCoordinatesForBlockFace` uses double subtraction for 1.0 - rel, then casts to float.
    let (u, v) = match face {
        DIR_NORTH => ((1.0_f64 - cx as f64) as f32, cy),
        DIR_SOUTH => (cx, cy),
        DIR_WEST => (cz, cy),
        DIR_EAST => ((1.0_f64 - cz as f64) as f32, cy),
        _ => return None,
    };
    let row = get_section(1.0_f32 - v, ROWS);
    let col = get_section(u, COLS);
    Some(col + row * COLS)
}

/// Sound for inserting `item_id` (`ChiseledBookShelfBlock.addBook`).
#[inline]
pub fn insert_sound(item_id: u32) -> &'static str {
    if is_enchanted_book(item_id) { SOUND_INSERT_ENCHANTED } else { SOUND_INSERT }
}

/// Sound for picking up `item_id` (`ChiseledBookShelfBlock.removeBook`).
#[inline]
pub fn pickup_sound(item_id: u32) -> &'static str {
    if is_enchanted_book(item_id) { SOUND_PICKUP_ENCHANTED } else { SOUND_PICKUP }
}

/// Live state of a `ChiseledBookShelfBlockEntity`.
#[derive(Clone, Debug)]
pub struct Bookshelf {
    pub items: [Stack; SLOTS],
    pub last_interacted_slot: i32,
}

impl Default for Bookshelf {
    fn default() -> Self {
        Self::new()
    }
}

impl Bookshelf {
    #[inline]
    pub fn new() -> Self {
        Self {
            items: std::array::from_fn(|_| Stack::EMPTY),
            last_interacted_slot: DEFAULT_LAST_SLOT,
        }
    }

    /// `ChiseledBookShelfBlockEntity.loadAdditional`.
    pub fn from_nbt(nbt: Option<&Tag>) -> Self {
        let mut bs = Self::new();
        let Some(t) = nbt else { return bs };
        if let Some(items_tag) = t.get("Items") {
            let loaded = blockent::items_from_tag(items_tag, SLOTS);
            for (dst, src) in bs.items.iter_mut().zip(loaded.into_iter()) {
                *dst = src;
            }
        }
        bs.last_interacted_slot = blockent::int_of(t, "last_interacted_slot").unwrap_or(DEFAULT_LAST_SLOT);
        bs
    }

    /// `ChiseledBookShelfBlockEntity.saveAdditional`.
    pub fn write_nbt(&self, out: &mut Tag) {
        blockent::put(out, "Items", blockent::items_tag(&self.items));
        blockent::put(out, "last_interacted_slot", Tag::Int(self.last_interacted_slot));
    }

    /// True when no books are stored and `last_interacted_slot` is still `-1`.
    #[inline]
    pub fn is_default(&self) -> bool {
        self.last_interacted_slot == DEFAULT_LAST_SLOT && self.items.iter().all(Stack::is_empty)
    }

    /// 6-bit mask of occupied slots (`slot_0..5_occupied`).
    #[inline]
    pub fn occupied_mask(&self) -> u8 {
        let mut mask = 0u8;
        for (i, s) in self.items.iter().enumerate() {
            if !s.is_empty() {
                mask |= 1u8 << i;
            }
        }
        mask
    }

    /// Returns `current_state` updated so `slot_0..5_occupied` match `self.items`.
    #[inline]
    pub fn sync_state(&self, current_state: u16) -> u16 {
        state_with_mask(current_state, self.occupied_mask())
    }

    /// `ChiseledBookShelfBlock.getAnalogOutputSignal`: `lastInteractedSlot + 1`.
    #[inline]
    pub fn analog_signal(&self) -> u8 {
        (self.last_interacted_slot + 1).clamp(0, 15) as u8
    }

    /// `ChiseledBookShelfBlock.addBook` -> `ChiseledBookShelfBlockEntity.setItem`.
    /// Stores a single copy of `book` (preserving components) into `slot`,
    /// updates `last_interacted_slot`, and returns the vanilla insert sound name.
    pub fn insert(&mut self, slot: usize, book: &Stack) -> Option<&'static str> {
        if slot >= SLOTS || book.is_empty() || !is_bookshelf_book(book.item) || !self.items[slot].is_empty() {
            return None;
        }
        let sound = insert_sound(book.item);
        self.items[slot] = book.with_count(1);
        self.last_interacted_slot = slot as i32;
        Some(sound)
    }

    /// `ChiseledBookShelfBlock.removeBook` -> `ChiseledBookShelfBlockEntity.removeItem`.
    /// Removes the book at `slot`, updates `last_interacted_slot` if non-empty,
    /// and returns `(retrieved_book, sound_name)`.
    pub fn remove(&mut self, slot: usize) -> (Stack, &'static str) {
        if slot >= SLOTS {
            return (Stack::EMPTY, SOUND_PICKUP);
        }
        let retrieved = std::mem::replace(&mut self.items[slot], Stack::EMPTY);
        if !retrieved.is_empty() {
            self.last_interacted_slot = slot as i32;
        }
        let sound = pickup_sound(retrieved.item);
        (retrieved, sound)
    }

    /// `ChiseledBookShelfBlockEntity.setItem` for hoppers / droppers:
    /// accepts `#bookshelf_books` (clamped to count 1) or empty stack (removes),
    /// updating `last_interacted_slot` on actual change.
    pub fn set_slot(&mut self, slot: usize, stack: Stack) {
        if slot >= SLOTS {
            return;
        }
        if !stack.is_empty() && is_bookshelf_book(stack.item) {
            self.items[slot] = stack.with_count(1);
            self.last_interacted_slot = slot as i32;
        } else if stack.is_empty() && !self.items[slot].is_empty() {
            self.items[slot] = Stack::EMPTY;
            self.last_interacted_slot = slot as i32;
        }
    }

    /// Replaces all 6 slots (from `/item`, `/data merge`, or Ctrl+Pick placement).
    pub fn replace_all(&mut self, items: &[Stack]) {
        for i in 0..SLOTS {
            self.items[i] = items.get(i).cloned().unwrap_or(Stack::EMPTY);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shelf(facing: &str) -> u16 {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let base = b.default_state("minecraft:chiseled_bookshelf");
        b.with_prop(base, "facing", facing).unwrap()
    }

    fn item(name: &str) -> u32 {
        rine_data::init();
        rine_data::get().items.by_name(name).unwrap().id
    }

    #[test]
    fn bookshelf_books_tag_matches_vanilla_26_3() {
        rine_data::init();
        for ok in ["book", "written_book", "enchanted_book", "writable_book", "knowledge_book"] {
            assert!(is_bookshelf_book(item(ok)), "{ok} must be accepted");
        }
        for bad in ["stone", "paper", "stick", "diamond", "oak_planks", "bookshelf"] {
            assert!(!is_bookshelf_book(item(bad)), "{bad} must be rejected");
        }
        assert!(is_enchanted_book(item("enchanted_book")));
        assert!(!is_enchanted_book(item("book")));
    }

    #[test]
    fn state_mask_roundtrip_all_256_states() {
        rine_data::init();
        for facing in ["north", "south", "west", "east"] {
            let base = shelf(facing);
            assert!(is_bookshelf_state(base));
            for mask in 0u8..64 {
                let st = state_with_mask(base, mask);
                assert_eq!(facing_of(st), facing_of(base));
                for slot in 0..SLOTS {
                    assert_eq!(slot_occupied(st, slot), ((mask >> slot) & 1) != 0);
                }
            }
        }
        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        assert!(!is_bookshelf_state(stone));
        assert_eq!(facing_of(stone), None);
    }

    #[test]
    fn hit_slot_rejects_non_front_faces() {
        let north = shelf("north");
        for face in [0u8, 1, DIR_SOUTH, DIR_WEST, DIR_EAST] {
            assert_eq!(hit_slot(north, face, (0.5, 0.5, 0.5)), None);
        }
        assert!(hit_slot(north, DIR_NORTH, (0.5, 0.75, 0.0)).is_some());
    }

    #[test]
    fn hit_slot_maps_2x3_grid_for_all_four_facings() {
        // North front face: u = 1.0 - cx, v = cy.
        // Top row (v=0.75 -> row 0): left is cx=0.9 (u=0.1 -> col 0 -> slot 0),
        // middle cx=0.5 (slot 1), right cx=0.1 (u=0.9 -> col 2 -> slot 2).
        let n = shelf("north");
        assert_eq!(hit_slot(n, DIR_NORTH, (0.9, 0.75, 0.0)), Some(0));
        assert_eq!(hit_slot(n, DIR_NORTH, (0.5, 0.75, 0.0)), Some(1));
        assert_eq!(hit_slot(n, DIR_NORTH, (0.1, 0.75, 0.0)), Some(2));
        assert_eq!(hit_slot(n, DIR_NORTH, (0.9, 0.25, 0.0)), Some(3));
        assert_eq!(hit_slot(n, DIR_NORTH, (0.5, 0.25, 0.0)), Some(4));
        assert_eq!(hit_slot(n, DIR_NORTH, (0.1, 0.25, 0.0)), Some(5));

        // South front face: u = cx, v = cy.
        let s = shelf("south");
        assert_eq!(hit_slot(s, DIR_SOUTH, (0.1, 0.75, 1.0)), Some(0));
        assert_eq!(hit_slot(s, DIR_SOUTH, (0.5, 0.75, 1.0)), Some(1));
        assert_eq!(hit_slot(s, DIR_SOUTH, (0.9, 0.75, 1.0)), Some(2));
        assert_eq!(hit_slot(s, DIR_SOUTH, (0.1, 0.25, 1.0)), Some(3));
        assert_eq!(hit_slot(s, DIR_SOUTH, (0.5, 0.25, 1.0)), Some(4));
        assert_eq!(hit_slot(s, DIR_SOUTH, (0.9, 0.25, 1.0)), Some(5));

        // West front face: u = cz, v = cy.
        let w = shelf("west");
        assert_eq!(hit_slot(w, DIR_WEST, (0.0, 0.75, 0.1)), Some(0));
        assert_eq!(hit_slot(w, DIR_WEST, (0.0, 0.75, 0.5)), Some(1));
        assert_eq!(hit_slot(w, DIR_WEST, (0.0, 0.75, 0.9)), Some(2));
        assert_eq!(hit_slot(w, DIR_WEST, (0.0, 0.25, 0.1)), Some(3));
        assert_eq!(hit_slot(w, DIR_WEST, (0.0, 0.25, 0.5)), Some(4));
        assert_eq!(hit_slot(w, DIR_WEST, (0.0, 0.25, 0.9)), Some(5));

        // East front face: u = 1.0 - cz, v = cy.
        let e = shelf("east");
        assert_eq!(hit_slot(e, DIR_EAST, (1.0, 0.75, 0.9)), Some(0));
        assert_eq!(hit_slot(e, DIR_EAST, (1.0, 0.75, 0.5)), Some(1));
        assert_eq!(hit_slot(e, DIR_EAST, (1.0, 0.75, 0.1)), Some(2));
        assert_eq!(hit_slot(e, DIR_EAST, (1.0, 0.25, 0.9)), Some(3));
        assert_eq!(hit_slot(e, DIR_EAST, (1.0, 0.25, 0.5)), Some(4));
        assert_eq!(hit_slot(e, DIR_EAST, (1.0, 0.25, 0.1)), Some(5));

        // Exact midpoint y = 0.5 falls into row 1 (`1.0 - 0.5 = 0.5 -> floor(8 / 8) = 1`).
        assert_eq!(hit_slot(s, DIR_SOUTH, (0.1, 0.5, 1.0)), Some(3));
    }

    #[test]
    fn bookshelf_insert_remove_sounds_comparator_and_nbt() {
        let mut bs = Bookshelf::new();
        assert_eq!(bs.analog_signal(), 0);
        assert!(bs.is_default());

        let book = Stack::new(item("book"), 5);
        let ench = Stack::new(item("enchanted_book"), 1);
        let stone = Stack::new(item("stone"), 1);

        // Non-book rejected.
        assert_eq!(bs.insert(0, &stone), None);
        assert_eq!(bs.analog_signal(), 0);

        // Insert normal book into slot 2 -> count clamped to 1, comparator = 3.
        assert_eq!(bs.insert(2, &book), Some(SOUND_INSERT));
        assert_eq!(bs.items[2].count, 1);
        assert_eq!(bs.analog_signal(), 3);
        assert_eq!(bs.occupied_mask(), 1 << 2);

        // Occupied slot rejects second insert.
        assert_eq!(bs.insert(2, &ench), None);

        // Insert enchanted book into slot 5 -> enchanted sound, comparator = 6.
        assert_eq!(bs.insert(5, &ench), Some(SOUND_INSERT_ENCHANTED));
        assert_eq!(bs.analog_signal(), 6);
        assert_eq!(bs.occupied_mask(), (1 << 2) | (1 << 5));

        // NBT roundtrip preserves Items and last_interacted_slot.
        let mut tag = Tag::compound();
        bs.write_nbt(&mut tag);
        let loaded = Bookshelf::from_nbt(Some(&tag));
        assert_eq!(loaded.last_interacted_slot, 5);
        assert_eq!(loaded.occupied_mask(), (1 << 2) | (1 << 5));
        assert_eq!(loaded.items[2].item, item("book"));
        assert_eq!(loaded.items[5].item, item("enchanted_book"));

        // Remove enchanted book from slot 5 -> enchanted pickup sound, comparator stays 6.
        let (got, snd) = bs.remove(5);
        assert_eq!(got.item, item("enchanted_book"));
        assert_eq!(snd, SOUND_PICKUP_ENCHANTED);
        assert_eq!(bs.analog_signal(), 6);

        // Remove normal book from slot 2 -> normal pickup sound, comparator becomes 3 even though shelf is empty!
        let (got2, snd2) = bs.remove(2);
        assert_eq!(got2.item, item("book"));
        assert_eq!(snd2, SOUND_PICKUP);
        assert_eq!(bs.occupied_mask(), 0);
        assert_eq!(bs.analog_signal(), 3);
    }
}
