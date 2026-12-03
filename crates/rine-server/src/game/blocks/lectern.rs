//! Vanilla 26.3 `LecternBlock`, `LecternBlockEntity`, `LecternMenu`,
//! `WritableBookItem`, `WrittenBookItem`, and `ServerboundEditBookPacket` helpers.
//!
//! Pure leaf module: owns precomputed O(1) lookup tables (`#minecraft:lectern_books`,
//! per-state facing/has_book/powered decoding, and `[u16; 16]` state re-encoding),
//! book component editing/signing, and the `Lectern` block entity state.

use crate::components;
use crate::game::blockent;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use std::sync::OnceLock;

/// `WritableBookContent.MAX_PAGES`.
pub const MAX_EDIT_PAGES: usize = 100;
/// `WritableBookContent.PAGE_EDIT_LENGTH`.
pub const MAX_PAGE_EDIT_LENGTH: usize = 1024;
/// `WrittenBookContent.TITLE_MAX_LENGTH`.
pub const MAX_TITLE_LENGTH: usize = 32;
/// `LecternBlock.PAGE_CHANGE_IMPULSE_TICKS`.
pub const PAGE_CHANGE_IMPULSE_TICKS: u32 = 2;
/// `LevelEvent.SOUND_PAGE_TURN`.
pub const LEVEL_EVENT_PAGE_TURN: i32 = 1043;
/// `SoundEvents.BOOK_PUT`.
pub const SOUND_BOOK_PUT: &str = "minecraft:item.book.put";

/// `LecternMenu` button IDs.
pub const BUTTON_PREV_PAGE: i32 = 1;
pub const BUTTON_NEXT_PAGE: i32 = 2;
pub const BUTTON_TAKE_BOOK: i32 = 3;
pub const BUTTON_PAGE_JUMP_START: i32 = 100;

/// Packed metadata for `minecraft:lectern` states (`0xFF` = not a lectern).
/// Bits 0..2 = facing (0=north, 1=south, 2=west, 3=east), bit 2 = `has_book`, bit 3 = `powered`.
const NOT_LECTERN: u8 = 0xFF;

struct Lut {
    by_state: Vec<u8>,
    encode: [u16; 16],
    lectern_book: Vec<bool>,
    writable_book_id: u32,
    written_book_id: u32,
}

static LUT: OnceLock<Lut> = OnceLock::new();

fn lut() -> &'static Lut {
    LUT.get_or_init(|| {
        let d = rine_data::get();
        let b = &d.blocks;
        let mut by_state = vec![NOT_LECTERN; b.states.len()];
        let mut encode = [0u16; 16];

        if let Some(bi) = b.block("minecraft:lectern") {
            let base = bi.min_state as usize;
            let count = bi.state_count as usize;
            for s in base..base + count {
                let st = s as u16;
                let facing: u8 = match b.get_prop(st, "facing") {
                    Some("north") => 0,
                    Some("south") => 1,
                    Some("west") => 2,
                    Some("east") => 3,
                    _ => continue,
                };
                let has_book = u8::from(b.get_prop(st, "has_book") == Some("true"));
                let powered = u8::from(b.get_prop(st, "powered") == Some("true"));
                let packed = facing | (has_book << 2) | (powered << 3);
                by_state[s] = packed;
                encode[packed as usize] = st;
            }
        }

        let mut lectern_book = vec![false; d.items.items.len()];
        if let Some(names) = d.registries.tags.get("minecraft:item").and_then(|t| t.get("minecraft:lectern_books")) {
            for name in names {
                if let Some(it) = d.items.by_name(name) {
                    if let Some(slot) = lectern_book.get_mut(it.id as usize) {
                        *slot = true;
                    }
                }
            }
        } else {
            for name in ["minecraft:written_book", "minecraft:writable_book"] {
                if let Some(it) = d.items.by_name(name) {
                    if let Some(slot) = lectern_book.get_mut(it.id as usize) {
                        *slot = true;
                    }
                }
            }
        }

        let writable_book_id = d.items.by_name("minecraft:writable_book").map_or(u32::MAX, |i| i.id);
        let written_book_id = d.items.by_name("minecraft:written_book").map_or(u32::MAX, |i| i.id);

        Lut {
            by_state,
            encode,
            lectern_book,
            writable_book_id,
            written_book_id,
        }
    })
}

#[inline]
fn packed_of(state: u16) -> Option<u8> {
    let v = lut().by_state.get(state as usize).copied().unwrap_or(NOT_LECTERN);
    (v != NOT_LECTERN).then_some(v)
}

/// True if `state` is any variant of `minecraft:lectern`.
#[inline]
pub fn is_lectern_state(state: u16) -> bool {
    packed_of(state).is_some()
}

/// True if `state` is a lectern with `has_book=true`.
#[inline]
pub fn has_book_state(state: u16) -> bool {
    packed_of(state).is_some_and(|p| (p & 0b0100) != 0)
}

/// True if `state` is a lectern with `powered=true`.
#[inline]
pub fn powered_state(state: u16) -> bool {
    packed_of(state).is_some_and(|p| (p & 0b1000) != 0)
}

/// Returns the lectern state with the same `facing` and updated `has_book` / `powered`.
#[inline]
pub fn with_book_and_powered(state: u16, has_book: bool, powered: bool) -> u16 {
    let Some(p) = packed_of(state) else { return state };
    let idx = ((p & 0b11) | (u8::from(has_book) << 2) | (u8::from(powered) << 3)) as usize;
    let out = lut().encode[idx];
    if out == 0 { state } else { out }
}

/// Horizontal facing unit step `(step_x, step_z)` (`LecternBlockEntity.preRemoveSideEffects`).
#[inline]
pub fn facing_step(state: u16) -> (f64, f64) {
    match packed_of(state).map(|p| p & 0b11) {
        Some(0) => (0.0, -1.0), // north
        Some(1) => (0.0, 1.0),  // south
        Some(2) => (-1.0, 0.0), // west
        Some(3) => (1.0, 0.0),  // east
        _ => (0.0, 0.0),
    }
}

/// True if `item_id` belongs to `#minecraft:lectern_books`.
#[inline]
pub fn is_lectern_book(item_id: u32) -> bool {
    lut().lectern_book.get(item_id as usize).copied().unwrap_or(false)
}

/// True if `item_id` is `minecraft:writable_book`.
#[inline]
pub fn is_writable_book(item_id: u32) -> bool {
    item_id == lut().writable_book_id
}

/// True if `item_id` is `minecraft:written_book`.
#[inline]
pub fn is_written_book(item_id: u32) -> bool {
    item_id == lut().written_book_id
}

/// Vanilla `ItemStack.has(DataComponents.WRITABLE_BOOK_CONTENT)` (accounting for item default).
#[inline]
pub fn has_writable_book_content(stack: &Stack) -> bool {
    if stack.is_empty() {
        return false;
    }
    let c = components::ids();
    stack.has_component(c.writable_book_content)
        || (is_writable_book(stack.item) && !stack.is_component_removed(c.writable_book_content))
}

/// Vanilla `ItemStack.has(DataComponents.WRITTEN_BOOK_CONTENT)` (accounting for item default).
#[inline]
pub fn has_written_book_content(stack: &Stack) -> bool {
    if stack.is_empty() {
        return false;
    }
    let c = components::ids();
    stack.has_component(c.written_book_content)
        || (is_written_book(stack.item) && !stack.is_component_removed(c.written_book_content))
}

/// Vanilla `LecternBlockEntity.getPageCount(ItemStack)`.
pub fn book_page_count(stack: &Stack) -> i32 {
    if stack.is_empty() {
        return 0;
    }
    let c = components::ids();
    if let Some(tag) = stack.component_nbt_cow(c.written_book_content) {
        if let Some(Tag::List(pages)) = tag.get("pages") {
            return pages.len() as i32;
        }
        return 0;
    }
    if let Some(tag) = stack.component_nbt_cow(c.writable_book_content) {
        if let Some(Tag::List(pages)) = tag.get("pages") {
            return pages.len() as i32;
        }
    }
    0
}

/// Vanilla `WrittenBookContent.resolveForItem` with optional page component resolver callback.
/// Marks `resolved = true` when unresolved and resolves JSON text components (`selector`/`score`/`nbt`).
pub fn resolve_written_book_with<F>(stack: &mut Stack, mut resolve_page: F) -> bool
where
    F: FnMut(&str) -> String,
{
    if stack.is_empty() {
        return false;
    }
    let c = components::ids();
    let Some(tag) = stack.component_nbt_cow(c.written_book_content) else {
        return false;
    };
    if tag.get("resolved").and_then(Tag::as_byte).unwrap_or(0) != 0 {
        return false;
    }
    let mut updated = tag.into_owned();
    if let Some(Tag::List(pages)) = updated.get("pages").cloned() {
        let resolved_pages: Vec<Tag> = pages
            .into_iter()
            .map(|p| match p {
                Tag::String(s) => Tag::String(resolve_page(&s)),
                Tag::Compound(_) => {
                    if let Some(raw) = p.get_str("raw") {
                        let mut c2 = p.clone();
                        blockent::put(&mut c2, "raw", Tag::String(resolve_page(raw)));
                        c2
                    } else {
                        p
                    }
                }
                other => other,
            })
            .collect();
        blockent::put(&mut updated, "pages", Tag::List(resolved_pages));
    }
    blockent::put(&mut updated, "resolved", Tag::Byte(1));
    stack.set_component_nbt(c.written_book_content, updated);
    true
}

/// Vanilla `WrittenBookContent.resolveForItem` (marks `resolved = true` when unresolved).
/// Returns `true` if the stack was modified.
pub fn resolve_written_book(stack: &mut Stack) -> bool {
    resolve_written_book_with(stack, |s| s.to_string())
}

/// Vanilla `ServerGamePacketListenerImpl.updateBookContents`: updates `writable_book_content` pages.
/// Enforces vanilla limits (`<= 100` pages, `<= 1024` chars per page).
pub fn update_writable_book(stack: &Stack, pages: &[String]) -> Option<Stack> {
    if !has_writable_book_content(stack) {
        return None;
    }
    let c = components::ids();
    let page_tags: Vec<Tag> = pages
        .iter()
        .take(MAX_EDIT_PAGES)
        .map(|p| Tag::String(p.chars().take(1024).collect()))
        .collect();
    let mut next = stack.clone();
    next.set_component_nbt(c.writable_book_content, Tag::compound().with("pages", Tag::List(page_tags)));
    Some(next)
}

/// Vanilla `ServerGamePacketListenerImpl.signBook`: transmutes `writable_book` into `written_book`.
/// Enforces vanilla title length (`<= 32` chars) and page limits (`<= 100` pages, `<= 1024` chars).
pub fn sign_writable_book(stack: &Stack, title: &str, author: &str, pages: &[String]) -> Option<Stack> {
    if !has_writable_book_content(stack) {
        return None;
    }
    let written_id = lut().written_book_id;
    if written_id == u32::MAX {
        return None;
    }
    let clean_title: String = title.chars().take(32).collect();
    let c = components::ids();
    let mut next = stack.clone();
    next.item = written_id;
    // Remove writable_book_content from patch (not valid on written_book).
    if let Some(patch) = next.patch.as_mut() {
        let pm = std::sync::Arc::make_mut(patch);
        pm.clear(c.writable_book_content);
        if pm.is_empty() {
            next.patch = None;
        }
    }
    let page_tags: Vec<Tag> = pages
        .iter()
        .take(MAX_EDIT_PAGES)
        .map(|p| Tag::String(p.chars().take(1024).collect()))
        .collect();
    let content = Tag::compound()
        .with("title", Tag::String(clean_title))
        .with("author", Tag::String(author.to_string()))
        .with("generation", Tag::Int(0))
        .with("pages", Tag::List(page_tags))
        .with("resolved", Tag::Byte(1));
    next.set_component_nbt(c.written_book_content, content);
    Some(next)
}

/// `WritableBookItem.use`, `WrittenBookItem.use`, and `ServerPlayer.openItemGui`.
pub fn use_book_item(g: &mut crate::game::Game, slot: usize, hand: i32) -> bool {
    let off_hand = hand == 1;
    let (inv_slot, stack) = match g.player(slot) {
        Some(p) if !p.dead && p.gamemode != 3 => {
            let s = if off_hand { 45 } else { 36 + p.held as usize };
            (s, p.inv.slots[s].clone())
        }
        _ => return false,
    };
    if !is_writable_book(stack.item) && !is_written_book(stack.item) {
        return false;
    }
    let mut book = stack;
    if has_written_book_content(&book) {
        if resolve_written_book(&mut book) {
            if let Some(p) = g.player(slot) {
                p.inv.slots[inv_slot] = book.clone();
                let sid = p.inv.state_id;
                p.send(crate::out::container_slot(0, sid, inv_slot as i16, &book));
            }
        }
        if let Some(p) = g.player(slot) {
            p.send(crate::out::open_book(if off_hand { 1 } else { 0 }));
        }
    }
    g.award_stat(slot, crate::stats::StatKey::used(book.item), 1);
    true
}

/// Vanilla `Mth.clamp(int value, int min, int max)` (`Math.min(Math.max(value, min), max)`).
#[inline]
fn mth_clamp(value: i32, min: i32, max: i32) -> i32 {
    value.max(min).min(max)
}

/// Live `LecternBlockEntity` state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lectern {
    book: Stack,
    page: i32,
    page_count: i32,
}

impl Lectern {
    pub fn new() -> Self {
        Self::default()
    }

    /// Snapshot `(book, page)` for `LecternMenu` open/sync.
    #[inline]
    pub fn menu_snapshot(&self) -> (Stack, i32) {
        (self.book.clone(), self.page)
    }

    /// Book stack to drop when breaking the lectern (`LecternBlockEntity.preRemoveSideEffects`).
    #[inline]
    pub fn drop_on_break(&self, old_state: u16) -> Option<Stack> {
        (has_book_state(old_state) && !self.book.is_empty()).then(|| self.book.clone())
    }

    /// Serialized `(Book, Page)` snapshot for `/data get block`.
    pub fn book_nbt(&self) -> (Option<Tag>, i32) {
        if self.book.is_empty() {
            return (None, 0);
        }
        let mut budget = components::DEFAULT_NBT_BUDGET;
        (Some(self.book.to_nbt_budgeted(&mut budget)), self.page)
    }

    #[inline]
    pub fn page(&self) -> i32 {
        self.page
    }

    #[inline]
    pub fn page_count(&self) -> i32 {
        self.page_count
    }

    /// Vanilla `LecternBlockEntity.hasBook()`.
    #[inline]
    pub fn has_book(&self) -> bool {
        has_writable_book_content(&self.book) || has_written_book_content(&self.book)
    }

    #[inline]
    pub fn is_default(&self) -> bool {
        self.book.is_empty() && self.page == 0
    }

    /// Vanilla `LecternBlockEntity.setBook(ItemStack, Player)`.
    pub fn set_book(&mut self, mut book: Stack) {
        resolve_written_book(&mut book);
        self.book = book;
        self.page = 0;
        self.page_count = book_page_count(&self.book);
    }

    /// Vanilla `LecternInventory.removeItemNoUpdate(0)` + `onBookItemRemove`.
    pub fn take_book(&mut self) -> Stack {
        let prev = std::mem::take(&mut self.book);
        self.page = 0;
        self.page_count = 0;
        prev
    }

    /// Vanilla `LecternBlockEntity.setPage(int)`. Returns `true` if the page actually changed.
    pub fn set_page(&mut self, page: i32) -> bool {
        let new_page = mth_clamp(page, 0, self.page_count - 1);
        if new_page != self.page {
            self.page = new_page;
            true
        } else {
            false
        }
    }

    /// Vanilla `LecternBlockEntity.getRedstoneSignal()`.
    #[inline]
    pub fn analog_signal(&self) -> u8 {
        let page_progress = if self.page_count > 1 {
            self.page as f32 / (self.page_count as f32 - 1.0)
        } else {
            1.0
        };
        (page_progress * 14.0).floor().clamp(0.0, 14.0) as u8 + u8::from(self.has_book())
    }

    /// Vanilla `LecternBlockEntity.loadAdditional`.
    pub fn from_nbt(nbt: Option<&Tag>) -> Self {
        let Some(t) = nbt else { return Self::default() };
        let mut book = t.get("Book").and_then(Stack::from_nbt).unwrap_or(Stack::EMPTY);
        resolve_written_book(&mut book);
        let page_count = book_page_count(&book);
        let raw_page = blockent::int_of(t, "Page").unwrap_or(0);
        let page = mth_clamp(raw_page, 0, page_count - 1);
        Self { book, page, page_count }
    }

    /// Vanilla `LecternBlockEntity.saveAdditional`.
    pub fn write_nbt(&self, out: &mut Tag) {
        if !self.book.is_empty() {
            let mut budget = components::DEFAULT_NBT_BUDGET;
            blockent::put(out, "Book", self.book.to_nbt_budgeted(&mut budget));
            blockent::put(out, "Page", Tag::Int(self.page));
        } else if let Tag::Compound(fields) = out {
            fields.retain(|(k, _)| k != "Book" && k != "Page");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book_with_pages(written: bool, pages: &[&str]) -> Stack {
        let items = &rine_data::get().items;
        let id = items.by_name(if written { "minecraft:written_book" } else { "minecraft:writable_book" }).unwrap().id;
        let mut st = Stack::new(id, 1);
        let c = components::ids();
        let list: Vec<Tag> = pages.iter().map(|s| Tag::String((*s).to_string())).collect();
        if written {
            st.set_component_nbt(
                c.written_book_content,
                Tag::compound()
                    .with("title", Tag::String("Test".into()))
                    .with("author", Tag::String("Steve".into()))
                    .with("generation", Tag::Int(0))
                    .with("pages", Tag::List(list))
                    .with("resolved", Tag::Byte(1)),
            );
        } else {
            st.set_component_nbt(c.writable_book_content, Tag::compound().with("pages", Tag::List(list)));
        }
        st
    }

    #[test]
    fn lectern_state_lut_roundtrip() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let bi = b.block("minecraft:lectern").unwrap();
        for s in bi.min_state..bi.min_state + bi.state_count {
            let st = s as u16;
            assert!(is_lectern_state(st));
            let hb = b.get_prop(st, "has_book") == Some("true");
            let pw = b.get_prop(st, "powered") == Some("true");
            assert_eq!(has_book_state(st), hb);
            assert_eq!(powered_state(st), pw);
            assert_eq!(with_book_and_powered(st, hb, pw), st);
            let toggled = with_book_and_powered(st, !hb, !pw);
            assert_eq!(b.get_prop(toggled, "facing"), b.get_prop(st, "facing"));
            assert_eq!(has_book_state(toggled), !hb);
            assert_eq!(powered_state(toggled), !pw);
        }
        assert!(!is_lectern_state(b.default_state("minecraft:stone")));
    }

    #[test]
    fn writable_and_sign_book_parity() {
        rine_data::init();
        let items = &rine_data::get().items;
        let writable = Stack::new(items.by_name("minecraft:writable_book").unwrap().id, 1);
        assert!(has_writable_book_content(&writable));
        assert!(!has_written_book_content(&writable));

        let edited = update_writable_book(&writable, &["Page 1".into(), "Page 2".into()]).unwrap();
        assert_eq!(book_page_count(&edited), 2);
        assert!(is_writable_book(edited.item));

        let signed = sign_writable_book(&edited, "My Book", "Alex", &["Page 1".into(), "Page 2".into()]).unwrap();
        assert!(is_written_book(signed.item));
        assert!(has_written_book_content(&signed));
        assert!(!has_writable_book_content(&signed));
        assert_eq!(book_page_count(&signed), 2);
        let wb = signed.component_nbt(components::ids().written_book_content).unwrap();
        assert_eq!(wb.get_str("title"), Some("My Book"));
        assert_eq!(wb.get_str("author"), Some("Alex"));
        assert_eq!(wb.get_int_or("generation", -1), 0);
        assert_eq!(wb.get("resolved").and_then(Tag::as_byte), Some(1));
    }

    #[test]
    fn lectern_analog_signal_and_nbt_roundtrip() {
        rine_data::init();
        let mut l = Lectern::new();
        assert!(!l.has_book());
        assert_eq!(l.analog_signal(), 14); // getRedstoneSignal without hasBook() guard on blockstate

        // 1-page book -> always signal 15
        l.set_book(book_with_pages(true, &["Only page"]));
        assert!(l.has_book());
        assert_eq!(l.analog_signal(), 15);
        assert!(!l.set_page(5));

        // 15-page book -> page p gives signal p + 1
        let pages: Vec<&str> = (0..15).map(|_| "x").collect();
        l.set_book(book_with_pages(false, &pages));
        for p in 0..15 {
            if p > 0 {
                assert!(l.set_page(p));
            }
            assert_eq!(l.analog_signal(), (p + 1) as u8);
        }

        // NBT save/load roundtrip preserves book & page
        let mut tag = Tag::compound();
        l.write_nbt(&mut tag);
        assert_eq!(tag.get_int_or("Page", -1), 14);
        assert!(tag.get("Book").is_some());
        let loaded = Lectern::from_nbt(Some(&tag));
        assert_eq!(loaded.page(), 14);
        assert_eq!(loaded.page_count(), 15);
        assert_eq!(loaded.analog_signal(), 15);
    }
}
