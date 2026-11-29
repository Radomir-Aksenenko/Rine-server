//! The item stack value shared by the game state and the packet writers.

use crate::components::{self, ComponentPatch};
use rine_protocol::nbt::Tag;
use std::sync::Arc;

/// Item stack with full vanilla 26.3 data component patches.
/// `minecraft:damage` stays inline for zero-allocation tool wear on plain stacks;
/// any additional added/removed components live in `patch`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stack {
    pub item: u32,
    pub count: i32,
    /// `minecraft:damage`: wear taken so far (0 = undamaged).
    pub damage: u16,
    /// Additional data component patch (everything except positive `minecraft:damage`).
    pub patch: Option<Arc<ComponentPatch>>,
}

impl Stack {
    pub const EMPTY: Stack = Stack { item: 0, count: 0, damage: 0, patch: None };

    pub fn new(item: u32, count: i32) -> Self {
        Self::damaged(item, count, 0)
    }

    pub fn damaged(item: u32, count: i32, damage: u16) -> Self {
        if item == 0 || count <= 0 {
            Self::EMPTY
        } else {
            Self { item, count, damage, patch: None }
        }
    }

    pub fn with_patch(item: u32, count: i32, damage: u16, patch: Option<ComponentPatch>) -> Self {
        if item == 0 || count <= 0 {
            Self::EMPTY
        } else {
            let patch = patch.filter(|p| !p.is_empty()).map(Arc::new);
            Self { item, count, damage, patch }
        }
    }

    /// Same item, wear and component patch, another count.
    pub fn with_count(&self, count: i32) -> Self {
        if self.item == 0 || count <= 0 {
            Self::EMPTY
        } else {
            Self { item: self.item, count, damage: self.damage, patch: self.patch.clone() }
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.item == 0 || self.count <= 0
    }

    /// Whether two stacks may merge (`ItemStack.isSameItemSameComponents`).
    #[inline]
    pub fn same_kind(&self, other: &Stack) -> bool {
        self.item == other.item && self.damage == other.damage && self.patch == other.patch
    }

    pub fn has_components(&self) -> bool {
        self.damage > 0 || self.patch.is_some()
    }

    pub fn component_nbt(&self, ty: u32) -> Option<&Tag> {
        self.patch.as_deref()?.get_nbt(ty)
    }

    pub fn set_component_nbt(&mut self, ty: u32, tag: Tag) {
        if self.is_empty() {
            return;
        }
        let c = components::ids();
        if ty == c.damage {
            self.damage = tag.as_int().unwrap_or(0).clamp(0, u16::MAX as i32) as u16;
            if let Some(arc) = &mut self.patch {
                Arc::make_mut(arc).clear(ty);
                if arc.is_empty() {
                    self.patch = None;
                }
            }
            return;
        }
        let p = self.patch.get_or_insert_with(|| Arc::new(ComponentPatch::default()));
        Arc::make_mut(p).set_nbt(ty, tag);
    }

    pub fn remove_component(&mut self, ty: u32) {
        if self.is_empty() {
            return;
        }
        let c = components::ids();
        if ty == c.damage {
            self.damage = 0;
        }
        let p = self.patch.get_or_insert_with(|| Arc::new(ComponentPatch::default()));
        Arc::make_mut(p).remove(ty);
    }

    pub fn clear_component(&mut self, ty: u32) {
        let c = components::ids();
        if ty == c.damage {
            self.damage = 0;
        }
        if let Some(arc) = &mut self.patch {
            Arc::make_mut(arc).clear(ty);
            if arc.is_empty() {
                self.patch = None;
            }
        }
    }

    /// `ItemStack.CODEC` encode: `{id, count, components?}`.
    pub fn to_nbt(&self) -> Tag {
        let reg = rine_data::get().registries.reg("minecraft:item");
        let mut c = Tag::compound()
            .with("id", Tag::String(reg.name(self.item).unwrap_or("minecraft:air").to_string()))
            .with("count", Tag::Int(self.count));
        if let Some(comps) = components::patch_to_nbt(self.damage, self.patch.as_deref()) {
            c.put("components", comps);
        }
        c
    }

    /// `ItemStack.CODEC` / `ItemStackTemplate.CODEC` decode.
    pub fn from_nbt(t: &Tag) -> Option<Stack> {
        let reg = rine_data::get().registries.reg("minecraft:item");
        if let Tag::String(s) = t {
            let item = reg.id_with_default_ns(s)?;
            return Some(Stack::new(item, 1));
        }
        let item = reg.id_with_default_ns(t.get_str("id")?)?;
        let count = t.get_int_or("count", 1);
        if !(1..=99).contains(&count) {
            return None;
        }
        let (damage, patch) = t.get("components").map(components::patch_from_nbt).unwrap_or((0, None));
        Some(Stack::with_patch(item, count, damage, patch))
    }

    /// Builds a `minecraft:container` (`ItemContainerContents`) NBT list from container slots.
    pub fn container_tag(items: &[Stack]) -> Tag {
        let mut entries = Vec::new();
        for (i, s) in items.iter().enumerate() {
            if s.is_empty() {
                continue;
            }
            entries.push(Tag::compound().with("slot", Tag::Int(i as i32)).with("item", s.to_nbt()));
        }
        Tag::List(entries)
    }

    /// Extracts container slots from a `minecraft:container` NBT list into a `size`-length Vec.
    pub fn from_container_tag(tag: &Tag, size: usize) -> Vec<Stack> {
        let mut out = vec![Stack::EMPTY; size];
        let Tag::List(entries) = tag else { return out };
        for e in entries {
            let Some(slot) = e.get("slot").and_then(|t| t.as_int()) else { continue };
            let Some(item_tag) = e.get("item") else { continue };
            if let (Ok(idx), Some(st)) = (usize::try_from(slot), Stack::from_nbt(item_tag)) {
                if idx < size && !st.is_empty() {
                    out[idx] = st;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_nbt_and_container_round_trip() {
        rine_data::init();
        let c = components::ids();
        let diamond = rine_data::get().items.by_name("diamond").unwrap().id;
        let barrel = rine_data::get().items.by_name("barrel").unwrap().id;

        let mut inner = Stack::new(diamond, 17);
        inner.set_component_nbt(c.custom_name, Tag::String("Gem".into()));
        let mut outer = Stack::new(barrel, 1);
        outer.set_component_nbt(c.container, Stack::container_tag(&[Stack::EMPTY, inner.clone()]));
        let nbt = outer.to_nbt();
        let back = Stack::from_nbt(&nbt).unwrap();
        assert_eq!(back, outer);
        let restored = Stack::from_container_tag(back.component_nbt(c.container).unwrap(), 27);
        assert_eq!(restored[1], inner);
    }
}
