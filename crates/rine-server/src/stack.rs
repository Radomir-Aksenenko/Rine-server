//! The item stack value shared by the game state and the packet writers.

use crate::components::{self, ComponentPatch, ContainerContents, ItemTemplate};
use rine_protocol::nbt::Tag;
use std::borrow::Cow;
use std::sync::Arc;

/// Item stack with full vanilla 26.3 data component patches.
/// `minecraft:damage` stays inline for zero-allocation tool wear on plain stacks;
/// any additional added/removed components live in `patch`.
#[derive(Clone, Debug, Default, Eq)]
pub struct Stack {
    pub item: u32,
    pub count: i32,
    /// `minecraft:damage`: wear taken so far (0 = undamaged).
    pub damage: u16,
    /// Additional data component patch (everything except positive `minecraft:damage`).
    pub patch: Option<Arc<ComponentPatch>>,
}

impl PartialEq for Stack {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.item == other.item
            && self.count == other.count
            && self.damage == other.damage
            && ComponentPatch::opt_eq(&self.patch, &other.patch)
    }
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
        self.item == other.item && self.damage == other.damage && ComponentPatch::opt_eq(&self.patch, &other.patch)
    }

    /// O(1) estimated wire size of `ItemStack.OPTIONAL_STREAM_CODEC`.
    #[inline]
    pub fn estimated_wire_size(&self) -> u32 {
        if self.is_empty() {
            return 1;
        }
        6u32.saturating_add(ComponentPatch::opt_wire_size(self.damage, self.patch.as_deref()))
    }

    pub fn has_components(&self) -> bool {
        self.damage > 0 || self.patch.is_some()
    }

    pub fn has_component(&self, ty: u32) -> bool {
        self.patch.as_deref().is_some_and(|p| p.get(ty).is_some())
    }

    #[inline]
    pub fn is_component_removed(&self, ty: u32) -> bool {
        self.patch.as_deref().is_some_and(|p| p.is_removed(ty))
    }

    /// Effective `ItemStack.getMaxStackSize()` including `minecraft:max_stack_size`.
    #[inline]
    pub fn effective_max_stack(&self) -> i32 {
        let c = components::ids();
        if self.is_component_removed(c.max_stack_size) {
            return 1;
        }
        if let Some(Tag::Int(n)) = self.component_nbt(c.max_stack_size) {
            return (*n).clamp(1, 99);
        }
        rine_data::get().items.get(self.item).map_or(64, |i| i.max_stack.clamp(1, 99))
    }

    /// Effective `ItemStack.getMaxDamage()` including `minecraft:max_damage`.
    #[inline]
    pub fn effective_max_damage(&self) -> i32 {
        if self.is_empty() {
            return 0;
        }
        let c = components::ids();
        if self.is_component_removed(c.max_damage) {
            return 0;
        }
        if let Some(tag) = self.component_nbt(c.max_damage) {
            if let Some(n) = tag.as_int() {
                return n.max(0);
            }
        }
        rine_data::get().items.get(self.item).map_or(0, |i| i.max_damage.max(0))
    }

    /// Vanilla `ItemStack.isDamageableItem()`: has `max_damage > 0`, not `unbreakable`, and `damage` not removed.
    #[inline]
    pub fn is_damageable(&self) -> bool {
        let c = components::ids();
        self.effective_max_damage() > 0 && !self.has_component(c.unbreakable) && !self.is_component_removed(c.damage)
    }

    /// Vanilla `ItemStack.nextDamageWillBreak()`: `isDamageableItem() && damage >= maxDamage - 1`.
    #[inline]
    pub fn next_damage_will_break(&self) -> bool {
        let max_d = self.effective_max_damage();
        if max_d <= 0 {
            return false;
        }
        let c = components::ids();
        if self.has_component(c.unbreakable) || self.is_component_removed(c.damage) {
            return false;
        }
        i32::from(self.damage) >= max_d - 1
    }

    /// Vanilla `ItemStack.isStackable()`: stack size > 1 and not a damaged damageable item.
    #[inline]
    pub fn is_stackable(&self) -> bool {
        let max_stack = self.effective_max_stack();
        if max_stack <= 1 {
            return false;
        }
        if self.damage == 0 {
            return true;
        }
        !self.is_damageable()
    }

    /// Runtime `BundleContents.getSelectedItemIndex()` (`-1` when none selected).
    #[inline]
    pub fn bundle_selected(&self) -> i32 {
        let c = components::ids();
        self.patch.as_deref().and_then(|p| p.get_item_list(c.bundle_contents)).map_or(-1, |il| il.selected_item())
    }

    /// True if `minecraft:bees` has at least one occupant (`BundleContents.BEEHIVE_WEIGHT`).
    #[inline]
    pub fn has_non_empty_bees(&self) -> bool {
        let c = components::ids();
        let Some(patch) = self.patch.as_deref() else { return false };
        match patch.get(c.bees) {
            Some(components::ComponentVal::Nbt(Tag::List(list))) => !list.is_empty(),
            Some(components::ComponentVal::Wire(raw)) => raw.first().copied().unwrap_or(0) != 0,
            _ => false,
        }
    }

    pub fn component_nbt(&self, ty: u32) -> Option<&Tag> {
        self.patch.as_deref()?.get_nbt(ty)
    }

    pub fn component_nbt_cow(&self, ty: u32) -> Option<Cow<'_, Tag>> {
        self.patch.as_deref()?.get_nbt_cow(ty)
    }

    /// Attaches a DAG-shared `minecraft:container` component directly from live slots
    /// (O(slots) `Arc::clone`s, zero NBT serialization).
    pub fn set_container(&mut self, contents: Arc<ContainerContents>) {
        if self.is_empty() {
            return;
        }
        let c = components::ids();
        let p = self.patch.get_or_insert_with(|| Arc::new(ComponentPatch::default()));
        Arc::make_mut(p).set_container(c.container, contents);
    }

    /// Builds a DAG-shared `ContainerContents` from live slots (`ItemContainerContents.fromItems`).
    pub fn build_container(items: &[Stack]) -> ContainerContents {
        let mut slots = Vec::with_capacity(items.len().min(256));
        for s in items.iter().take(256) {
            if s.is_empty() {
                slots.push(None);
            } else {
                slots.push(Some(ItemTemplate {
                    item: s.item,
                    count: s.count,
                    damage: s.damage,
                    patch: s.patch.clone(),
                }));
            }
        }
        ContainerContents::from_slots(slots)
    }

    /// Extracts container slots from `minecraft:container` into a `size`-length Vec
    /// (O(slots) `Arc::clone`s, zero NBT parsing).
    pub fn container_items(&self, size: usize) -> Option<Vec<Stack>> {
        let c = components::ids();
        let patch = self.patch.as_deref()?;
        if let Some(cc) = patch.get_container(c.container) {
            let mut out = vec![Stack::EMPTY; size];
            for (i, opt) in cc.slots().iter().enumerate() {
                if i >= size {
                    break;
                }
                if let Some(tpl) = opt {
                    out[i] = Stack {
                        item: tpl.item,
                        count: tpl.count,
                        damage: tpl.damage,
                        patch: tpl.patch.clone(),
                    };
                }
            }
            return Some(out);
        }
        patch.get_nbt(c.container).map(|t| Self::from_container_tag(t, size))
    }

    /// Extracts exact `ItemContainerContents` slots (`size() == lastNonEmptySlot + 1`, or empty)
    /// for `ContentsSlotSource` (`minecraft:container`).
    pub fn container_slots_exact(&self) -> Option<Vec<Stack>> {
        let c = components::ids();
        let patch = self.patch.as_deref()?;
        if let Some(cc) = patch.get_container(c.container) {
            return Some(
                cc.slots()
                    .iter()
                    .map(|opt| match opt {
                        Some(tpl) => Stack {
                            item: tpl.item,
                            count: tpl.count,
                            damage: tpl.damage,
                            patch: tpl.patch.clone(),
                        },
                        None => Stack::EMPTY,
                    })
                    .collect(),
            );
        }
        if let Some(Tag::List(entries)) = patch.get_nbt(c.container) {
            let mut max_slot: Option<usize> = None;
            for entry in entries {
                if let Some(slot) = entry.get("slot").and_then(|t| t.as_long()) {
                    if (0..256).contains(&slot) {
                        let idx = slot as usize;
                        max_slot = Some(max_slot.map_or(idx, |m| m.max(idx)));
                    }
                }
            }
            let Some(last) = max_slot else {
                return Some(Vec::new());
            };
            return Some(Self::from_container_tag(&Tag::List(entries.clone()), last + 1));
        }
        None
    }

    /// Attaches a DAG-shared `minecraft:bundle_contents` / `minecraft:charged_projectiles`
    /// item list directly from live stacks (zero NBT serialization).
    pub fn set_item_list(&mut self, ty: u32, items: &[Stack]) {
        self.set_item_list_selected(ty, items, -1);
    }

    /// Attaches a DAG-shared `minecraft:bundle_contents` list with runtime `selected_item`,
    /// clearing the patch entry when empty and unselected (`PatchedDataComponentMap`).
    pub fn set_bundle_contents(&mut self, items: &[Stack], selected_item: i32) {
        let c = components::ids();
        if items.is_empty() && selected_item < 0 {
            self.clear_component(c.bundle_contents);
            return;
        }
        self.set_item_list_selected(c.bundle_contents, items, selected_item);
    }

    fn set_item_list_selected(&mut self, ty: u32, items: &[Stack], selected_item: i32) {
        if self.is_empty() {
            return;
        }
        let templates: Vec<ItemTemplate> = items
            .iter()
            .filter(|s| !s.is_empty())
            .take(256)
            .map(|s| ItemTemplate {
                item: s.item,
                count: s.count,
                damage: s.damage,
                patch: s.patch.clone(),
            })
            .collect();
        let p = self.patch.get_or_insert_with(|| Arc::new(ComponentPatch::default()));
        Arc::make_mut(p).set(ty, components::ComponentVal::ItemList(Arc::new(components::ItemListContents::from_items_selected(templates, selected_item))));
    }

    /// Extracts item stacks from `minecraft:bundle_contents` / `minecraft:charged_projectiles`
    /// without NBT round-tripping.
    pub fn item_list_stacks(&self, ty: u32) -> Option<Vec<Stack>> {
        let patch = self.patch.as_deref()?;
        if let Some(il) = patch.get_item_list(ty) {
            return Some(
                il.items()
                    .iter()
                    .map(|tpl| Stack {
                        item: tpl.item,
                        count: tpl.count,
                        damage: tpl.damage,
                        patch: tpl.patch.clone(),
                    })
                    .collect(),
            );
        }
        if let Some(Tag::List(entries)) = patch.get_nbt(ty) {
            return Some(entries.iter().filter_map(Stack::from_nbt).filter(|s| !s.is_empty()).collect());
        }
        None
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

    pub fn potion_contents(&self) -> (components::potion::PotionContentsData, f32) {
        let c = components::ids();
        components::potion::PotionContentsData::from_nbt_and_scale(
            self.item,
            self.component_nbt(c.potion_contents),
            self.component_nbt(c.potion_duration_scale),
        )
    }

    pub fn from_potion(
        item_name: &str,
        pr: components::potion::PotionRef,
        custom: Option<&components::potion::PotionContentsData>,
    ) -> Stack {
        let Some(it) = rine_data::get().items.by_name(item_name) else {
            return Stack::EMPTY;
        };
        let mut st = Stack::new(it.id, 1);
        let c = components::ids();
        let contents = pr.resolve(custom);
        if !contents.is_empty() {
            st.set_component_nbt(c.potion_contents, contents.to_nbt());
        }
        let scale = pr.duration_scale();
        if (scale - components::potion::default_duration_scale(it.id)).abs() > 1e-6 {
            st.set_component_nbt(c.potion_duration_scale, Tag::Float(scale));
        }
        st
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
        let mut budget = components::DEFAULT_NBT_BUDGET;
        self.to_nbt_budgeted(&mut budget)
    }

    /// Budgeted `ItemStack.CODEC` encode so extreme recursive DAGs cannot OOM saves.
    pub fn to_nbt_budgeted(&self, budget: &mut usize) -> Tag {
        let reg = rine_data::get().registries.reg("minecraft:item");
        let mut c = Tag::compound()
            .with("id", Tag::String(reg.name(self.item).unwrap_or("minecraft:air").to_string()))
            .with("count", Tag::Int(self.count));
        if let Some(comps) = components::patch_to_nbt_budgeted(self.damage, self.patch.as_deref(), budget) {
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

/// Typed component accessors backed by `components::specs` for combat, block,
/// and entity runtime hooks.
#[allow(dead_code)]
impl Stack {
    #[inline]
    pub fn tool_spec(&self) -> components::item_behavior::ComponentOverride<components::specs::ToolSpec> {
        components::specs::tool_override(self.patch.as_deref())
    }

    #[inline]
    pub fn attribute_modifiers(
        &self,
    ) -> components::item_behavior::ComponentOverride<Vec<components::specs::AttributeModifierSpec>> {
        components::specs::attribute_modifiers_override(self.patch.as_deref())
    }

    #[inline]
    pub fn attack_range(&self) -> components::item_behavior::ComponentOverride<components::specs::AttackRangeSpec> {
        components::specs::attack_range_override(self.patch.as_deref())
    }

    #[inline]
    pub fn kinetic_weapon(&self) -> components::item_behavior::ComponentOverride<components::specs::KineticWeaponSpec> {
        components::specs::kinetic_weapon_override(self.patch.as_deref())
    }

    #[inline]
    pub fn piercing_weapon(
        &self,
    ) -> components::item_behavior::ComponentOverride<components::specs::PiercingWeaponSpec> {
        components::specs::piercing_weapon_override(self.patch.as_deref())
    }

    #[inline]
    pub fn use_effects(&self) -> components::item_behavior::ComponentOverride<components::specs::UseEffectsSpec> {
        components::specs::use_effects_override(self.patch.as_deref())
    }

    #[inline]
    pub fn swing_animation(
        &self,
        attack: bool,
    ) -> components::item_behavior::ComponentOverride<components::specs::SwingAnimationSpec> {
        components::specs::swing_animation_override(self.patch.as_deref(), attack)
    }

    #[inline]
    pub fn lodestone_tracker(
        &self,
    ) -> components::item_behavior::ComponentOverride<components::specs::LodestoneTrackerSpec> {
        components::specs::lodestone_tracker_override(self.patch.as_deref())
    }

    #[inline]
    pub fn cooking_fuel(&self) -> components::item_behavior::ComponentOverride<(i32, f32)> {
        components::specs::cooking_fuel_override(self.patch.as_deref())
    }

    #[inline]
    pub fn compostable_layers(&self) -> components::item_behavior::ComponentOverride<i32> {
        components::specs::compostable_override(self.patch.as_deref())
    }

    #[inline]
    pub fn break_sound(&self) -> components::item_behavior::ComponentOverride<String> {
        components::specs::break_sound_override(self.patch.as_deref())
    }

    #[inline]
    pub fn damage_resistant_matches(&self, cause: &str) -> bool {
        components::specs::damage_resistant_matches(self.patch.as_deref(), cause)
    }

    #[inline]
    pub fn can_break_block(&self, block_name: &str, prop_of: impl Fn(&str) -> Option<&'static str>) -> bool {
        components::specs::adventure_predicate_matches(self.patch.as_deref(), true, block_name, prop_of)
    }

    #[inline]
    pub fn can_place_on_block(&self, block_name: &str, prop_of: impl Fn(&str) -> Option<&'static str>) -> bool {
        components::specs::adventure_predicate_matches(self.patch.as_deref(), false, block_name, prop_of)
    }

    /// Convenience wrapper over `can_break_block` taking a `u16` block state directly.
    #[inline]
    pub fn can_break_state(&self, state: u16) -> bool {
        let b = &rine_data::get().blocks;
        self.can_break_block(&b.block_of(state).name, |k| b.get_prop(state, k))
    }

    /// Convenience wrapper over `can_place_on_block` taking a `u16` block state directly.
    #[inline]
    pub fn can_place_on_state(&self, state: u16) -> bool {
        let b = &rine_data::get().blocks;
        self.can_place_on_block(&b.block_of(state).name, |k| b.get_prop(state, k))
    }

    #[inline]
    pub fn damage_type_id(&self) -> Option<&str> {
        self.component_nbt(components::ids().damage_type)?.as_str()
    }

    #[inline]
    pub fn block_transformer_id(&self) -> Option<&str> {
        self.component_nbt(components::ids().block_transformer)?.as_str()
    }

    #[inline]
    pub fn provides_pottery_pattern_id(&self) -> Option<&str> {
        self.component_nbt(components::ids().provides_pottery_pattern)?.as_str()
    }

    #[inline]
    pub fn villager_food_nutrition(&self) -> Option<i32> {
        let tag = self.component_nbt(components::ids().villager_food)?;
        tag.get("nutrition").and_then(Tag::as_int).or_else(|| tag.as_int())
    }

    #[inline]
    pub fn profile_name(&self) -> Option<&str> {
        let tag = self.component_nbt(components::ids().profile)?;
        match tag {
            Tag::String(s) => Some(s.as_str()),
            Tag::Compound(_) => tag.get_str("name"),
            _ => None,
        }
    }

    #[inline]
    pub fn equippable_spec(
        &self,
    ) -> components::item_behavior::ComponentOverride<components::item_behavior::EquippableSpec> {
        components::item_behavior::equippable_override(self.patch.as_deref())
    }

    /// True if wearing this armor piece takes durability damage on hurt (`Equippable.damageOnHurt`, default `true`).
    #[inline]
    pub fn equippable_damage_on_hurt(&self) -> bool {
        match self.equippable_spec() {
            components::item_behavior::ComponentOverride::Custom(eq) => eq.damage_on_hurt,
            components::item_behavior::ComponentOverride::Removed => false,
            components::item_behavior::ComponentOverride::Default => true,
        }
    }

    /// True if a dispenser may equip this item onto a mob/player (`Equippable.dispensable`, default `true`).
    #[inline]
    pub fn equippable_dispensable(&self) -> bool {
        match self.equippable_spec() {
            components::item_behavior::ComponentOverride::Custom(eq) => eq.dispensable,
            components::item_behavior::ComponentOverride::Removed => false,
            components::item_behavior::ComponentOverride::Default => true,
        }
    }

    #[inline]
    pub fn minimum_attack_charge(&self) -> components::item_behavior::ComponentOverride<f32> {
        components::specs::minimum_attack_charge_override(self.patch.as_deref())
    }

    #[inline]
    pub fn mob_visibility_override(
        &self,
        targeting_entity: &str,
    ) -> components::item_behavior::ComponentOverride<f32> {
        components::specs::mob_visibility_override(self.patch.as_deref(), targeting_entity)
    }

    /// Reads the item stored in `minecraft:sulfur_cube_content` (26.3 `SulfurCube`).
    pub fn sulfur_cube_content(&self) -> Option<Stack> {
        let tag = self.component_nbt(components::ids().sulfur_cube_content)?;
        Stack::from_nbt(tag).filter(|s| !s.is_empty())
    }

    /// Sets or clears `minecraft:sulfur_cube_content` (26.3 `SulfurCube`).
    pub fn set_sulfur_cube_content(&mut self, content: Option<&Stack>) {
        let cid = components::ids().sulfur_cube_content;
        match content.filter(|s| !s.is_empty()) {
            Some(st) => self.set_component_nbt(cid, st.to_nbt()),
            None => self.clear_component(cid),
        }
    }

    /// Populates `minecraft:custom_name`, `minecraft:bucket_entity_data`, and mob variant
    /// components onto this mob bucket stack (`Bucketable.saveDefaultDataToBucketTag`).
    pub fn populate_mob_bucket(&mut self, snap: &components::variants::BucketMobSnapshot<'_>) {
        if self.is_empty() {
            return;
        }
        let p = self.patch.get_or_insert_with(|| Arc::new(ComponentPatch::default()));
        components::variants::populate_mob_bucket_patch(snap, Arc::make_mut(p));
    }

    /// Applies mob variant, collar, color, and `bucket_entity_data` components from this
    /// stack onto `load_tag` (`Entity.applyImplicitComponents`).
    #[inline]
    pub fn apply_mob_components_to_nbt(&self, entity_name: &str, load_tag: &mut Tag) -> bool {
        components::variants::apply_mob_components_to_nbt(entity_name, self.patch.as_deref(), load_tag)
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
        let restored = back.container_items(27).unwrap();
        assert_eq!(restored[1], inner);
    }
}
