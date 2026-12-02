//! Vanilla 26.3 Loom mechanics (`LoomBlock`, `LoomMenu`).
//!
//! Block states, `#minecraft:banners`, `#minecraft:loom_dyes`, `#minecraft:loom_patterns`,
//! default `DataComponents.DYE` / `DataComponents.PROVIDES_BANNER_PATTERNS`, and
//! `#minecraft:no_item_required` banner patterns are precomputed once at startup
//! into a flat `OnceLock` LUT for O(1), zero-allocation checks.

use crate::components::{self, DYE_COLORS};
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use std::sync::OnceLock;

/// Max banner pattern layers craftable in a Loom (`LoomMenu.slotsChanged`: `>= 6`).
pub const MAX_LOOM_PATTERNS: usize = 6;

/// Default `DataComponents.PROVIDES_BANNER_PATTERNS` tags from `Items.java` (26.3).
const DEFAULT_PATTERN_ITEMS: &[(&str, &str)] = &[
    ("minecraft:flower_banner_pattern", "minecraft:pattern_item/flower"),
    ("minecraft:creeper_banner_pattern", "minecraft:pattern_item/creeper"),
    ("minecraft:skull_banner_pattern", "minecraft:pattern_item/skull"),
    ("minecraft:mojang_banner_pattern", "minecraft:pattern_item/mojang"),
    ("minecraft:globe_banner_pattern", "minecraft:pattern_item/globe"),
    ("minecraft:piglin_banner_pattern", "minecraft:pattern_item/piglin"),
    ("minecraft:flow_banner_pattern", "minecraft:pattern_item/flow"),
    ("minecraft:guster_banner_pattern", "minecraft:pattern_item/guster"),
    ("minecraft:field_masoned_banner_pattern", "minecraft:pattern_item/field_masoned"),
    ("minecraft:bordure_indented_banner_pattern", "minecraft:pattern_item/bordure_indented"),
];

struct LoomLut {
    loom_flag: Vec<bool>,
    banner_item: Vec<bool>,
    loom_dye_tag: Vec<bool>,
    loom_pattern_tag: Vec<bool>,
    /// Default `DyeColor` index (0..16) for vanilla `DyeItem`s.
    default_dye: Vec<Option<u8>>,
    /// Default banner pattern registry IDs for vanilla pattern items.
    default_patterns: Vec<Vec<u32>>,
    /// `#minecraft:no_item_required` banner pattern registry IDs in tag order.
    no_item_required: Vec<u32>,
    pattern_names: Vec<&'static str>,
}

static LUT: OnceLock<LoomLut> = OnceLock::new();

fn resolve_pattern_tag(tag_name: &str) -> Vec<u32> {
    let data = rine_data::get();
    let Some(reg) = data.registries.find("minecraft:banner_pattern") else {
        return Vec::new();
    };
    let clean = tag_name.strip_prefix('#').unwrap_or(tag_name);
    let canon = if clean.contains(':') {
        clean.to_string()
    } else {
        format!("minecraft:{clean}")
    };
    let Some(entries) = data
        .registries
        .tags
        .get("minecraft:banner_pattern")
        .and_then(|m| m.get(&canon))
    else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        if let Some(id) = reg.id_with_default_ns(e) {
            out.push(id);
        }
    }
    out
}

fn lut() -> &'static LoomLut {
    LUT.get_or_init(|| {
        let data = rine_data::get();
        let n_states = data.blocks.states.len();
        let mut loom_flag = vec![false; n_states];
        for s in 0..n_states {
            if data.blocks.block_of(s as u16).name == "minecraft:loom" {
                loom_flag[s] = true;
            }
        }

        let n_items = data.items.items.len();
        let mut banner_item = vec![false; n_items];
        let mut loom_dye_tag = vec![false; n_items];
        let mut loom_pattern_tag = vec![false; n_items];
        let mut default_dye = vec![None; n_items];
        let mut default_patterns = vec![Vec::new(); n_items];

        for item in &data.items.items {
            let id = item.id as usize;
            if id >= n_items {
                continue;
            }
            if let Some(short) = item.name.strip_prefix("minecraft:") {
                if short.ends_with("_banner") {
                    banner_item[id] = true;
                }
                if let Some(color) = short.strip_suffix("_dye") {
                    if let Some(ci) = DYE_COLORS.iter().position(|&c| c == color) {
                        default_dye[id] = Some(ci as u8);
                    }
                }
            }
        }

        if let Some(item_tags) = data.registries.tags.get("minecraft:item") {
            if let Some(list) = item_tags.get("minecraft:loom_dyes") {
                for name in list {
                    if let Some(id) = data.registries.id("minecraft:item", name) {
                        if let Some(slot) = loom_dye_tag.get_mut(id as usize) {
                            *slot = true;
                        }
                    }
                }
            }
            if let Some(list) = item_tags.get("minecraft:loom_patterns") {
                for name in list {
                    if let Some(id) = data.registries.id("minecraft:item", name) {
                        if let Some(slot) = loom_pattern_tag.get_mut(id as usize) {
                            *slot = true;
                        }
                    }
                }
            }
        }

        for &(item_name, tag_name) in DEFAULT_PATTERN_ITEMS {
            if let Some(id) = data.registries.id("minecraft:item", item_name) {
                if let Some(slot) = default_patterns.get_mut(id as usize) {
                    *slot = resolve_pattern_tag(tag_name);
                }
            }
        }

        let no_item_required = resolve_pattern_tag("minecraft:no_item_required");
        let pattern_names = data
            .registries
            .find("minecraft:banner_pattern")
            .map(|r| r.entries.iter().map(|s| s.as_str()).collect())
            .unwrap_or_default();

        LoomLut {
            loom_flag,
            banner_item,
            loom_dye_tag,
            loom_pattern_tag,
            default_dye,
            default_patterns,
            no_item_required,
            pattern_names,
        }
    })
}

/// True when `state` is `minecraft:loom` (`LoomMenu.stillValid`).
#[inline]
pub fn is_loom_state(state: u16) -> bool {
    lut().loom_flag.get(state as usize).copied().unwrap_or(false)
}

/// True when `item` is a `BannerItem` (`LoomMenu` banner slot `mayPlace`).
#[inline]
pub fn is_banner_item(item: u32) -> bool {
    lut().banner_item.get(item as usize).copied().unwrap_or(false)
}

/// Resolves effective `DataComponents.DYE` color name on `stack`.
#[inline]
pub fn dye_color_of(stack: &Stack) -> Option<&'static str> {
    if stack.is_empty() {
        return None;
    }
    let c = components::ids();
    if stack.is_component_removed(c.dye) {
        return None;
    }
    if let Some(Tag::String(s)) = stack.component_nbt(c.dye) {
        return DYE_COLORS.iter().copied().find(|&col| col == s.as_str());
    }
    lut()
        .default_dye
        .get(stack.item as usize)
        .copied()
        .flatten()
        .and_then(|ci| DYE_COLORS.get(ci as usize).copied())
}

/// Vanilla `LoomMenu.isDyeItem`: `is(LOOM_DYES) && has(DYE)`.
#[inline]
pub fn is_dye_item(stack: &Stack) -> bool {
    if stack.is_empty() {
        return false;
    }
    lut().loom_dye_tag.get(stack.item as usize).copied().unwrap_or(false) && dye_color_of(stack).is_some()
}

/// True when `stack` has `DataComponents.PROVIDES_BANNER_PATTERNS` (explicit or default).
#[inline]
fn has_provides_banner_patterns(stack: &Stack) -> bool {
    let c = components::ids();
    if stack.is_component_removed(c.provides_banner_patterns) {
        return false;
    }
    if stack.component_nbt(c.provides_banner_patterns).is_some() {
        return true;
    }
    lut()
        .default_patterns
        .get(stack.item as usize)
        .is_some_and(|v| !v.is_empty())
}

/// Vanilla `LoomMenu.isPatternItem`: `is(LOOM_PATTERNS) && has(PROVIDES_BANNER_PATTERNS)`.
#[inline]
pub fn is_pattern_item(stack: &Stack) -> bool {
    if stack.is_empty() {
        return false;
    }
    lut().loom_pattern_tag.get(stack.item as usize).copied().unwrap_or(false)
        && has_provides_banner_patterns(stack)
}

/// Vanilla `LoomMenu` input slot `mayPlace(ItemStack)` for slots 0..3.
#[inline]
pub fn may_place_slot(slot: usize, stack: &Stack) -> bool {
    match slot {
        0 => !stack.is_empty() && is_banner_item(stack.item),
        1 => is_dye_item(stack),
        2 => is_pattern_item(stack),
        _ => false,
    }
}

/// Resolves `LoomMenu.getSelectablePatterns(patternStack)` into registry IDs.
pub fn selectable_patterns_for(pattern_stack: &Stack) -> Vec<u32> {
    let l = lut();
    if pattern_stack.is_empty() {
        return l.no_item_required.clone();
    }
    let c = components::ids();
    if pattern_stack.is_component_removed(c.provides_banner_patterns) {
        return Vec::new();
    }
    if let Some(tag) = pattern_stack.component_nbt(c.provides_banner_patterns) {
        let Some(reg) = rine_data::get().registries.find("minecraft:banner_pattern") else {
            return Vec::new();
        };
        return match tag {
            Tag::String(s) => {
                if s.starts_with('#') {
                    resolve_pattern_tag(s)
                } else {
                    reg.id_with_default_ns(s).into_iter().collect()
                }
            }
            Tag::List(entries) => entries
                .iter()
                .filter_map(|e| e.as_str().and_then(|s| reg.id_with_default_ns(s)))
                .collect(),
            _ => Vec::new(),
        };
    }
    l.default_patterns
        .get(pattern_stack.item as usize)
        .cloned()
        .unwrap_or_default()
}

/// Number of layers in `DataComponents.BANNER_PATTERNS` on `banner`.
#[inline]
fn banner_layer_count(banner: &Stack) -> usize {
    match banner.component_nbt(components::ids().banner_patterns) {
        Some(Tag::List(layers)) => layers.len(),
        _ => 0,
    }
}

/// Builds the result banner with one appended layer (`LoomMenu.setupResultSlot`).
pub fn build_result(banner: &Stack, dye: &Stack, pattern_id: u32) -> Stack {
    if banner.is_empty() || dye.is_empty() {
        return Stack::EMPTY;
    }
    let Some(color) = dye_color_of(dye) else {
        return Stack::EMPTY;
    };
    let Some(&pat_name) = lut().pattern_names.get(pattern_id as usize) else {
        return Stack::EMPTY;
    };
    let c = components::ids();
    let mut result = banner.clone().with_count(1);
    let mut layers = match result.component_nbt(c.banner_patterns) {
        Some(Tag::List(existing)) => existing.clone(),
        _ => Vec::new(),
    };
    layers.push(
        Tag::compound()
            .with("pattern", Tag::String(pat_name.to_string()))
            .with("color", Tag::String(color.to_string())),
    );
    result.set_component_nbt(c.banner_patterns, Tag::List(layers));
    result
}

/// Per-player open `LoomMenu` state (`selectedBannerPatternIndex` + `selectablePatterns`).
#[derive(Clone, Debug)]
pub struct LoomState {
    pub selected: i32,
    pub selectable: Vec<u32>,
}

impl Default for LoomState {
    fn default() -> Self {
        Self { selected: -1, selectable: Vec::new() }
    }
}

impl LoomState {
    /// Vanilla `LoomMenu.slotsChanged`: updates `selectable`, `selected`, and returns new result stack.
    pub fn slots_changed(&mut self, banner: &Stack, dye: &Stack, pattern: &Stack) -> Stack {
        if banner.is_empty() || dye.is_empty() {
            self.selectable.clear();
            self.selected = -1;
            return Stack::EMPTY;
        }
        let prev_selected = self.selected;
        let valid_prev = prev_selected >= 0 && (prev_selected as usize) < self.selectable.len();
        let prev_val = valid_prev.then(|| self.selectable[prev_selected as usize]);
        self.selectable = selectable_patterns_for(pattern);

        let pattern_to_display = if self.selectable.len() == 1 {
            self.selected = 0;
            Some(self.selectable[0])
        } else if let Some(pv) = prev_val {
            if let Some(new_idx) = self.selectable.iter().position(|&id| id == pv) {
                self.selected = new_idx as i32;
                Some(pv)
            } else {
                self.selected = -1;
                None
            }
        } else {
            self.selected = -1;
            None
        };

        let Some(pat_id) = pattern_to_display else {
            return Stack::EMPTY;
        };
        if banner_layer_count(banner) >= MAX_LOOM_PATTERNS {
            self.selected = -1;
            return Stack::EMPTY;
        }
        build_result(banner, dye, pat_id)
    }

    /// Vanilla `LoomMenu.clickMenuButton`: selects a pattern button and returns updated result stack.
    pub fn click_button(&mut self, button_id: i32, banner: &Stack, dye: &Stack) -> Option<Stack> {
        if button_id < 0 || (button_id as usize) >= self.selectable.len() {
            return None;
        }
        self.selected = button_id;
        let pat_id = self.selectable[button_id as usize];
        Some(build_result(banner, dye, pat_id))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use bytes::BytesMut;
    use rine_protocol::Reader;

    fn item_id(name: &str) -> u32 {
        rine_data::get().items.by_name(name).unwrap_or_else(|| panic!("missing item {name}")).id
    }

    #[test]
    fn loom_slot_validation_and_pattern_selection() {
        rine_data::init();
        let banner = Stack::new(item_id("minecraft:white_banner"), 1);
        let dye = Stack::new(item_id("minecraft:red_dye"), 4);
        let flower = Stack::new(item_id("minecraft:flower_banner_pattern"), 1);
        let stone = Stack::new(item_id("minecraft:stone"), 1);

        assert!(may_place_slot(0, &banner));
        assert!(!may_place_slot(0, &dye));
        assert!(may_place_slot(1, &dye));
        assert!(!may_place_slot(1, &stone));
        assert!(may_place_slot(2, &flower));
        assert!(!may_place_slot(2, &stone));

        // No pattern item: exposes #minecraft:no_item_required patterns, starts unselected (-1).
        let mut st = LoomState::default();
        let res = st.slots_changed(&banner, &dye, &Stack::EMPTY);
        assert!(res.is_empty());
        assert_eq!(st.selected, -1);
        assert!(st.selectable.len() > 10);

        // Clicking button 0 selects the first pattern and appends a layer.
        let crafted = st.click_button(0, &banner, &dye).expect("valid button 0");
        assert_eq!(st.selected, 0);
        assert_eq!(crafted.count, 1);
        assert_eq!(banner_layer_count(&crafted), 1);

        // Single-pattern item auto-selects index 0 (`LoomMenu.slotsChanged`).
        let auto = st.slots_changed(&banner, &dye, &flower);
        assert_eq!(st.selected, 0);
        assert_eq!(st.selectable.len(), 1);
        assert_eq!(banner_layer_count(&auto), 1);

        // Banner with 6 existing layers cannot receive a 7th layer in the Loom.
        let mut six = banner.clone();
        for _ in 0..MAX_LOOM_PATTERNS {
            six = build_result(&six, &dye, st.selectable[0]);
        }
        assert_eq!(banner_layer_count(&six), 6);
        let blocked = st.slots_changed(&six, &dye, &flower);
        assert!(blocked.is_empty());
        assert_eq!(st.selected, -1);

        // Wire codec round-trip for `minecraft:banner_patterns` (DELIMITED_STREAM_CODEC).
        use rine_protocol::Writer;
        let mut raw = BytesMut::new();
        components::write_patch(&mut raw, 0, crafted.patch.as_deref());
        // `write_patch` writes: added=1, removed=0, comp_id, value_bytes...
        // Convert to length-delimited format expected by `read_delimited_patch`.
        let mut r0 = Reader::new(&raw);
        let added = r0.varint().unwrap();
        let removed = r0.varint().unwrap();
        let comp_id = r0.varint().unwrap();
        let val_bytes = &raw[raw.len() - r0.remaining()..];
        let mut delim = BytesMut::new();
        delim.w_varint(added);
        delim.w_varint(removed);
        delim.w_varint(comp_id);
        delim.w_varint(val_bytes.len() as i32);
        delim.w_slice(val_bytes);
        let mut r = Reader::new(&delim);
        let decoded = components::read_delimited_patch(&mut r).expect("decode banner_patterns");
        let decoded_patch = decoded.1.expect("non-empty patch");
        assert_eq!(
            decoded_patch.get_nbt(components::ids().banner_patterns),
            crafted.component_nbt(components::ids().banner_patterns)
        );
    }
}
