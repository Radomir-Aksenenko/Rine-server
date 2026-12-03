//! Vanilla 26.3 `ServerRecipeBook`, `RecipeBookSettings`, `ServerPlaceRecipe`,
//! and data-driven `BrewingRecipeCatalog` (`minecraft:brewing` — all 279 vanilla mixes).
//!
//! Reference:
//! - `net.minecraft.stats.ServerRecipeBook`
//! - `net.minecraft.stats.RecipeBookSettings`
//! - `net.minecraft.recipebook.ServerPlaceRecipe`
//! - `net.minecraft.world.item.alchemy.PotionBrewing` / `BrewingRecipe`
//! - `net.minecraft.network.protocol.game.ClientboundRecipeBook{Add,Remove,Settings}Packet`

use super::loot_cond::{ensure_ns, json_to_tag, resolve_item_ids, short_id};
use super::{ComponentPatch, ItemTemplate};
use ahash::AHashMap;
use bytes::BytesMut;
use rine_protocol::ids::play::{C_PLACE_GHOST_RECIPE, C_RECIPE_BOOK_ADD, C_RECIPE_BOOK_REMOVE, C_RECIPE_BOOK_SETTINGS};
use rine_protocol::nbt::Tag;
use rine_protocol::Writer;
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

// ------------------------------------------------------------------ RecipeBookSettings

/// Vanilla `RecipeBookType` ordinal order (`CRAFTING=0`, `FURNACE=1`, `BLAST_FURNACE=2`, `SMOKER=3`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum BookCategory {
    Crafting = 0,
    Furnace = 1,
    BlastFurnace = 2,
    Smoker = 3,
}

impl BookCategory {
    #[inline]
    pub fn from_wire(v: i32) -> Option<Self> {
        match v {
            0 => Some(Self::Crafting),
            1 => Some(Self::Furnace),
            2 => Some(Self::BlastFurnace),
            3 => Some(Self::Smoker),
            _ => None,
        }
    }
}

/// Vanilla `RecipeBookSettings` (4 categories x `(open, filtering)`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecipeBookSettings {
    states: [(bool, bool); 4],
}

impl RecipeBookSettings {
    #[inline]
    pub fn is_open(&self, cat: BookCategory) -> bool {
        self.states[cat as usize].0
    }

    #[inline]
    pub fn is_filtering(&self, cat: BookCategory) -> bool {
        self.states[cat as usize].1
    }

    #[inline]
    pub fn set(&mut self, cat: BookCategory, open: bool, filtering: bool) {
        self.states[cat as usize] = (open, filtering);
    }

    /// Encodes `ClientboundRecipeBookSettingsPacket` (`C_RECIPE_BOOK_SETTINGS`).
    pub fn encode_packet(&self) -> BytesMut {
        rine_protocol::frame::packet(C_RECIPE_BOOK_SETTINGS, |b| {
            for &(open, filtering) in &self.states {
                b.w_bool(open);
                b.w_bool(filtering);
            }
        })
    }

    /// Writes the 8 Vanilla `playerdata` `recipeBook` boolean flags into `tag`.
    pub fn write_to_nbt(&self, tag: &mut Tag) {
        const KEYS: [(&str, &str); 4] = [
            ("isGuiOpen", "isFilteringCraftable"),
            ("isFurnaceGuiOpen", "isFurnaceFilteringCraftable"),
            ("isBlastingFurnaceGuiOpen", "isBlastingFurnaceFilteringCraftable"),
            ("isSmokerGuiOpen", "isSmokerFilteringCraftable"),
        ];
        for (i, &(ko, kf)) in KEYS.iter().enumerate() {
            tag.put(ko, Tag::bool(self.states[i].0));
            tag.put(kf, Tag::bool(self.states[i].1));
        }
    }

    /// Reads the 8 Vanilla `playerdata` `recipeBook` boolean flags from `tag`.
    pub fn from_nbt(tag: &Tag) -> Self {
        const KEYS: [(&str, &str); 4] = [
            ("isGuiOpen", "isFilteringCraftable"),
            ("isFurnaceGuiOpen", "isFurnaceFilteringCraftable"),
            ("isBlastingFurnaceGuiOpen", "isBlastingFurnaceFilteringCraftable"),
            ("isSmokerGuiOpen", "isSmokerFilteringCraftable"),
        ];
        let mut s = Self::default();
        for (i, &(ko, kf)) in KEYS.iter().enumerate() {
            s.states[i] = (tag.get_bool_or(ko, false), tag.get_bool_or(kf, false));
        }
        s
    }
}

// ------------------------------------------------------------------ RecipeDisplayCatalog

/// Kind of recipe display for `ClientboundRecipeBookAddPacket` & `ServerPlaceRecipe`.
#[derive(Clone, Debug)]
pub enum RecipeDisplayKind {
    Shaped {
        width: usize,
        height: usize,
        /// Row-major `width * height` slots (empty Vec = blank slot).
        ingredients: Vec<Vec<u32>>,
    },
    Shapeless {
        ingredients: Vec<Vec<u32>>,
    },
    Furnace {
        ingredient: Vec<u32>,
        duration: i32,
        experience: f32,
        station_item: u32,
    },
}

/// Precompiled recipe entry indexed by compact `display_id: u32`.
#[derive(Clone, Debug)]
pub struct RecipeEntry {
    display_id: u32,
    key: String,
    group_id: Option<i32>,
    category_id: i32,
    result_item: u32,
    result_count: i32,
    result_damage: u16,
    result_patch: Option<Arc<ComponentPatch>>,
    kind: RecipeDisplayKind,
}

impl RecipeEntry {
    #[inline]
    pub fn display_id(&self) -> u32 {
        self.display_id
    }

    #[inline]
    pub fn key(&self) -> &str {
        &self.key
    }

    #[inline]
    pub fn result_item(&self) -> u32 {
        self.result_item
    }

    #[inline]
    pub fn kind(&self) -> &RecipeDisplayKind {
        &self.kind
    }

    /// Encodes `RecipeDisplay.STREAM_CODEC` (Vanilla 26.3), shared by `C_RECIPE_BOOK_ADD` and `C_PLACE_GHOST_RECIPE`.
    pub fn encode_recipe_display(&self, b: &mut BytesMut, crafting_table_id: u32) {
        let reg_rd = rine_data::get().registries.reg("minecraft:recipe_display");
        let reg_sd = rine_data::get().registries.reg("minecraft:slot_display");
        let sd_empty = reg_sd.id("minecraft:empty").unwrap_or(0) as i32;
        let sd_any_fuel = reg_sd.id("minecraft:any_fuel").unwrap_or(1) as i32;
        let sd_item = reg_sd.id("minecraft:item").unwrap_or(4) as i32;
        let sd_item_stack = reg_sd.id("minecraft:item_stack").unwrap_or(5) as i32;
        let sd_composite = reg_sd.id("minecraft:composite").unwrap_or(10) as i32;

        let write_result_stack = |b: &mut BytesMut| {
            // `SlotDisplay.ItemStackSlotDisplay` -> `ItemStackTemplate.STREAM_CODEC`:
            // item VarInt, count VarInt, actual DataComponentPatch.
            b.w_varint(sd_item_stack);
            super::write_item_stack_template(
                b,
                self.result_item,
                self.result_count,
                self.result_damage,
                self.result_patch.as_deref(),
            );
        };
        let write_slot_items = |b: &mut BytesMut, items: &[u32]| {
            match items.len() {
                0 => b.w_varint(sd_empty),
                1 => {
                    b.w_varint(sd_item);
                    b.w_varint(items[0] as i32);
                }
                _ => {
                    b.w_varint(sd_composite);
                    b.w_varint(items.len() as i32);
                    for &id in items {
                        b.w_varint(sd_item);
                        b.w_varint(id as i32);
                    }
                }
            }
        };

        match &self.kind {
            RecipeDisplayKind::Shaped { width, height, ingredients } => {
                b.w_varint(reg_rd.id("minecraft:crafting_shaped").unwrap_or(1) as i32);
                b.w_varint(*width as i32);
                b.w_varint(*height as i32);
                b.w_varint(ingredients.len() as i32);
                for slot in ingredients {
                    write_slot_items(b, slot);
                }
                write_result_stack(b);
                b.w_varint(sd_item);
                b.w_varint(crafting_table_id as i32);
            }
            RecipeDisplayKind::Shapeless { ingredients } => {
                b.w_varint(reg_rd.id("minecraft:crafting_shapeless").unwrap_or(0) as i32);
                b.w_varint(ingredients.len() as i32);
                for slot in ingredients {
                    write_slot_items(b, slot);
                }
                write_result_stack(b);
                b.w_varint(sd_item);
                b.w_varint(crafting_table_id as i32);
            }
            RecipeDisplayKind::Furnace { ingredient, duration, experience, station_item } => {
                b.w_varint(reg_rd.id("minecraft:furnace").unwrap_or(2) as i32);
                write_slot_items(b, ingredient);
                b.w_varint(sd_any_fuel);
                write_result_stack(b);
                b.w_varint(sd_item);
                b.w_varint(*station_item as i32);
                b.w_varint(*duration);
                b.w_f32(*experience);
            }
        }
    }

    /// Encodes `ClientboundPlaceGhostRecipePacket` (`C_PLACE_GHOST_RECIPE`) for `container_id`.
    pub fn encode_ghost_recipe_packet(&self, container_id: i32, crafting_table_id: u32) -> BytesMut {
        rine_protocol::frame::packet(C_PLACE_GHOST_RECIPE, |b| {
            b.w_varint(container_id);
            self.encode_recipe_display(b, crafting_table_id);
        })
    }

    /// Encodes `RecipeDisplayEntry.STREAM_CODEC` (Vanilla 26.3).
    pub fn encode_display_entry(&self, b: &mut BytesMut, crafting_table_id: u32) {
        // 1. RecipeDisplayId
        b.w_varint(self.display_id as i32);
        // 2. RecipeDisplay (type id + body)
        self.encode_recipe_display(b, crafting_table_id);
        // 3. OptionalInt group (ByteBufCodecs.OPTIONAL_VAR_INT: 0 = empty, id + 1 = present)
        match self.group_id {
            Some(g) => b.w_varint(g + 1),
            None => b.w_varint(0),
        }
        // 4. RecipeBookCategory registry id
        b.w_varint(self.category_id);
        // 5. Optional<List<Ingredient>> craftingRequirements (`HolderSet<Item>` per non-empty ingredient)
        let reqs: Vec<&[u32]> = match &self.kind {
            RecipeDisplayKind::Shaped { ingredients, .. } => {
                ingredients.iter().filter(|v| !v.is_empty()).map(Vec::as_slice).collect()
            }
            RecipeDisplayKind::Shapeless { ingredients } => {
                ingredients.iter().filter(|v| !v.is_empty()).map(Vec::as_slice).collect()
            }
            RecipeDisplayKind::Furnace { ingredient, .. } => {
                if ingredient.is_empty() { Vec::new() } else { vec![ingredient.as_slice()] }
            }
        };
        if reqs.is_empty() {
            b.w_bool(false);
        } else {
            b.w_bool(true);
            b.w_varint(reqs.len() as i32);
            for ids in reqs {
                // Direct HolderSet<Item>: count + 1, then each item id VarInt.
                b.w_varint(ids.len() as i32 + 1);
                for &id in ids {
                    b.w_varint(id as i32);
                }
            }
        }
    }
}

/// Global precompiled catalog of all Vanilla 26.3 recipe book entries + item-pickup unlock index.
pub struct RecipeCatalog {
    entries: Vec<RecipeEntry>,
    by_key: AHashMap<String, u32>,
    unlock_by_item: Vec<Vec<u32>>,
    crafting_table_id: u32,
}

static RECIPE_CATALOG: OnceLock<RecipeCatalog> = OnceLock::new();

pub fn catalog() -> &'static RecipeCatalog {
    RECIPE_CATALOG.get_or_init(RecipeCatalog::load_builtin)
}

impl RecipeCatalog {
    fn load_builtin() -> Self {
        let d = rine_data::get();
        let regs = &d.registries;
        let reg_cat = regs.reg("minecraft:recipe_book_category");
        let crafting_table_id = d.items.by_name("minecraft:crafting_table").map_or(0, |i| i.id);
        let furnace_id = d.items.by_name("minecraft:furnace").map_or(0, |i| i.id);
        let blast_id = d.items.by_name("minecraft:blast_furnace").map_or(0, |i| i.id);
        let smoker_id = d.items.by_name("minecraft:smoker").map_or(0, |i| i.id);

        let raw: serde_json::Map<String, Value> =
            serde_json::from_str(rine_data::raw::RECIPES).unwrap_or_default();
        let mut keys: Vec<&String> = raw.keys().collect();
        keys.sort();

        let mut entries = Vec::with_capacity(keys.len());
        let mut by_key = AHashMap::with_capacity(keys.len() * 2);
        let mut groups: AHashMap<String, i32> = AHashMap::new();
        let mut unlock_by_item: Vec<Vec<u32>> = vec![Vec::new(); d.items.items.len()];

        for key in keys {
            let v = &raw[key];
            let Some(ty) = v.get("type").and_then(Value::as_str) else { continue };
            let result_obj = v.get("result");
            let result_name = result_obj.and_then(|r| r.get("id").or_else(|| Some(r)).and_then(Value::as_str));
            let explicit_result_item = result_name.and_then(|n| d.items.by_name(n)).map(|i| i.id);
            let mut result_count = result_obj
                .and_then(|r| r.get("count"))
                .and_then(Value::as_i64)
                .unwrap_or(1)
                .max(1) as i32;
            let (result_damage, result_patch) = result_obj
                .and_then(|r| r.get("components"))
                .map(|c| {
                    let (dmg, patch) = super::patch_from_nbt(&json_to_tag(c));
                    (dmg, patch.map(Arc::new))
                })
                .unwrap_or((0, None));

            let cat_str = v.get("category").and_then(Value::as_str).unwrap_or("misc");
            let (kind, cat_key, result_item): (RecipeDisplayKind, String, u32) = match short_id(ty) {
                "crafting_shaped" => {
                    let Some(result_item) = explicit_result_item else { continue };
                    let Some(pattern) = v.get("pattern").and_then(Value::as_array) else { continue };
                    let Some(key_map) = v.get("key").and_then(Value::as_object) else { continue };
                    let height = pattern.len();
                    let width = pattern.iter().filter_map(Value::as_str).map(|s| s.chars().count()).max().unwrap_or(0);
                    if width == 0 || height == 0 || width > 3 || height > 3 {
                        continue;
                    }
                    let mut ingredients = Vec::with_capacity(width * height);
                    for row in pattern {
                        let s = row.as_str().unwrap_or("");
                        let chars: Vec<char> = s.chars().collect();
                        for c_idx in 0..width {
                            let ch = chars.get(c_idx).copied().unwrap_or(' ');
                            if ch == ' ' {
                                ingredients.push(Vec::new());
                            } else {
                                let k = ch.to_string();
                                let ids = key_map.get(&k).map(resolve_item_ids).unwrap_or_default();
                                ingredients.push(ids);
                            }
                        }
                    }
                    (
                        RecipeDisplayKind::Shaped { width, height, ingredients },
                        format!("minecraft:crafting_{cat_str}"),
                        result_item,
                    )
                }
                "crafting_shapeless" => {
                    let Some(result_item) = explicit_result_item else { continue };
                    let Some(ings) = v.get("ingredients").and_then(Value::as_array) else { continue };
                    let ingredients: Vec<Vec<u32>> = ings.iter().map(resolve_item_ids).collect();
                    if ingredients.is_empty() {
                        continue;
                    }
                    (
                        RecipeDisplayKind::Shapeless { ingredients },
                        format!("minecraft:crafting_{cat_str}"),
                        result_item,
                    )
                }
                "crafting_transmute" => {
                    let Some(input_v) = v.get("input") else { continue };
                    let Some(mat_v) = v.get("material") else { continue };
                    let input_ids = resolve_item_ids(input_v);
                    let mat_ids = resolve_item_ids(mat_v);
                    if input_ids.is_empty() || mat_ids.is_empty() {
                        continue;
                    }
                    let Some(result_item) = explicit_result_item.or_else(|| input_ids.first().copied()) else {
                        continue;
                    };
                    let min_mat = match v.get("material_count") {
                        Some(Value::Number(n)) => n.as_i64().unwrap_or(1).clamp(1, 8) as usize,
                        Some(Value::Object(o)) => o.get("min").and_then(Value::as_i64).unwrap_or(1).clamp(1, 8) as usize,
                        _ => 1,
                    };
                    if v.get("add_material_count_to_result").and_then(Value::as_bool).unwrap_or(false) {
                        result_count = result_count.saturating_add(min_mat as i32);
                    }
                    let mut ingredients = Vec::with_capacity(1 + min_mat);
                    ingredients.push(input_ids);
                    for _ in 0..min_mat {
                        ingredients.push(mat_ids.clone());
                    }
                    (
                        RecipeDisplayKind::Shapeless { ingredients },
                        format!("minecraft:crafting_{cat_str}"),
                        result_item,
                    )
                }
                "smelting" | "blasting" | "smoking" => {
                    let Some(result_item) = explicit_result_item else { continue };
                    let Some(ing_v) = v.get("ingredient") else { continue };
                    let ingredient = resolve_item_ids(ing_v);
                    if ingredient.is_empty() {
                        continue;
                    }
                    let duration = v.get("cookingtime").and_then(Value::as_i64).unwrap_or(200) as i32;
                    let experience = v.get("experience").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                    let (station_item, cat_prefix) = match short_id(ty) {
                        "blasting" => (blast_id, "blast_furnace"),
                        "smoking" => (smoker_id, "smoker"),
                        _ => (furnace_id, "furnace"),
                    };
                    (
                        RecipeDisplayKind::Furnace { ingredient, duration, experience, station_item },
                        format!("minecraft:{cat_prefix}_{cat_str}"),
                        result_item,
                    )
                }
                _ => continue,
            };

            let display_id = entries.len() as u32;
            let group_id = v.get("group").and_then(Value::as_str).filter(|g| !g.is_empty()).map(|g| {
                let next = groups.len() as i32;
                *groups.entry(g.to_string()).or_insert(next)
            });
            let category_id = reg_cat
                .id(&cat_key)
                .or_else(|| reg_cat.id("minecraft:crafting_misc"))
                .unwrap_or(3) as i32;

            // Index ingredient items for O(1) auto-unlock on item pickup (`RecipeUnlockedTrigger`).
            let mut seen_ing = Vec::new();
            match &kind {
                RecipeDisplayKind::Shaped { ingredients, .. } | RecipeDisplayKind::Shapeless { ingredients } => {
                    for slot in ingredients {
                        for &id in slot {
                            seen_ing.push(id);
                        }
                    }
                }
                RecipeDisplayKind::Furnace { ingredient, .. } => {
                    seen_ing.extend_from_slice(ingredient);
                }
            }
            seen_ing.sort_unstable();
            seen_ing.dedup();
            for iid in seen_ing {
                if let Some(bucket) = unlock_by_item.get_mut(iid as usize) {
                    bucket.push(display_id);
                }
            }

            let full_key = ensure_ns(key);
            by_key.insert(full_key.clone(), display_id);
            if let Some(short) = full_key.strip_prefix("minecraft:") {
                by_key.insert(short.to_string(), display_id);
            }
            entries.push(RecipeEntry {
                display_id,
                key: full_key,
                group_id,
                category_id,
                result_item,
                result_count,
                result_damage,
                result_patch,
                kind,
            });
        }

        Self { entries, by_key, unlock_by_item, crafting_table_id }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn get(&self, display_id: u32) -> Option<&RecipeEntry> {
        self.entries.get(display_id as usize)
    }

    #[inline]
    pub fn id_of(&self, recipe_key: &str) -> Option<u32> {
        self.by_key.get(recipe_key).or_else(|| self.by_key.get(&ensure_ns(recipe_key))).copied()
    }

    #[inline]
    pub fn recipes_using_item(&self, item_id: u32) -> &[u32] {
        self.unlock_by_item.get(item_id as usize).map_or(&[], Vec::as_slice)
    }

    #[inline]
    pub fn crafting_table_id(&self) -> u32 {
        self.crafting_table_id
    }

    /// Encodes `ClientboundPlaceGhostRecipePacket` (`C_PLACE_GHOST_RECIPE`) for `display_id`.
    #[inline]
    pub fn encode_ghost_recipe(&self, container_id: i32, display_id: u32) -> Option<BytesMut> {
        self.get(display_id).map(|e| e.encode_ghost_recipe_packet(container_id, self.crafting_table_id))
    }
}

// ------------------------------------------------------------------ ServerRecipeBook

/// Per-player `ServerRecipeBook` (Vanilla 26.3): tracks known recipes, unseen highlights,
/// filter settings, packet encoding, item-pickup auto-unlock, and `playerdata` NBT persistence.
#[derive(Clone, Debug, Default)]
pub struct ServerRecipeBook {
    known: BTreeSet<u32>,
    highlight: BTreeSet<u32>,
    settings: RecipeBookSettings,
}

impl ServerRecipeBook {
    #[inline]
    pub fn settings(&self) -> RecipeBookSettings {
        self.settings
    }

    #[inline]
    pub fn set_settings(&mut self, cat: BookCategory, open: bool, filtering: bool) {
        self.settings.set(cat, open, filtering);
    }

    #[inline]
    pub fn set_settings_wire(&mut self, cat_id: i32, open: bool, filtering: bool) {
        if let Some(cat) = BookCategory::from_wire(cat_id) {
            self.settings.set(cat, open, filtering);
        }
    }

    #[inline]
    pub fn contains(&self, display_id: u32) -> bool {
        self.known.contains(&display_id)
    }

    #[inline]
    pub fn is_highlighted(&self, display_id: u32) -> bool {
        self.highlight.contains(&display_id)
    }

    #[inline]
    pub fn known_count(&self) -> usize {
        self.known.len()
    }

    /// Handles `ServerboundRecipeBookSeenRecipePacket` (`S_RECIPE_BOOK_SEEN_RECIPE`).
    #[inline]
    pub fn mark_seen(&mut self, display_id: u32) -> bool {
        self.highlight.remove(&display_id)
    }

    /// Unlocks recipe keys (`KnowledgeBookItem`, `/recipe give`, advancements).
    /// Returns newly unlocked `display_id`s and builds a `C_RECIPE_BOOK_ADD` packet if non-empty.
    pub fn award_recipe_keys(&mut self, keys: &[&str], show_toast: bool) -> (Vec<u32>, Option<BytesMut>) {
        let cat = catalog();
        let mut added = Vec::new();
        for &k in keys {
            if let Some(id) = cat.id_of(k) {
                if self.known.insert(id) {
                    if show_toast {
                        self.highlight.insert(id);
                    }
                    added.push(id);
                }
            }
        }
        let pkt = if added.is_empty() {
            None
        } else {
            Some(self.encode_add_packet(&added, show_toast, false))
        };
        (added, pkt)
    }

    /// Unlocks all recipes that use `item_id` as an ingredient (item pickup / inventory change).
    pub fn unlock_for_item(&mut self, item_id: u32) -> (Vec<u32>, Option<BytesMut>) {
        let ids = catalog().recipes_using_item(item_id);
        let mut added = Vec::new();
        for &id in ids {
            if self.known.insert(id) {
                self.highlight.insert(id);
                added.push(id);
            }
        }
        let pkt = if added.is_empty() {
            None
        } else {
            Some(self.encode_add_packet(&added, true, false))
        };
        (added, pkt)
    }

    /// Removes recipe keys (`/recipe take`), returning removed ids and `C_RECIPE_BOOK_REMOVE` packet.
    pub fn remove_recipe_keys(&mut self, keys: &[&str]) -> (Vec<u32>, Option<BytesMut>) {
        let cat = catalog();
        let mut removed = Vec::new();
        for &k in keys {
            if let Some(id) = cat.id_of(k) {
                if self.known.remove(&id) {
                    self.highlight.remove(&id);
                    removed.push(id);
                }
            }
        }
        let pkt = if removed.is_empty() {
            None
        } else {
            Some(encode_remove_packet(&removed))
        };
        (removed, pkt)
    }

    /// Vanilla `ServerRecipeBook.sendInitialRecipeBook`: returns `(C_RECIPE_BOOK_SETTINGS, C_RECIPE_BOOK_ADD(replace=true))`.
    pub fn initial_sync_packets(&self) -> (BytesMut, BytesMut) {
        let all: Vec<u32> = self.known.iter().copied().collect();
        (self.settings.encode_packet(), self.encode_add_packet(&all, false, true))
    }

    /// Encodes `ClientboundRecipeBookAddPacket` (`C_RECIPE_BOOK_ADD`).
    pub fn encode_add_packet(&self, ids: &[u32], notification: bool, replace: bool) -> BytesMut {
        let cat = catalog();
        let ct = cat.crafting_table_id();
        rine_protocol::frame::packet(C_RECIPE_BOOK_ADD, |b| {
            let valid: Vec<&RecipeEntry> = ids.iter().filter_map(|&id| cat.get(id)).collect();
            b.w_varint(valid.len() as i32);
            for entry in valid {
                entry.encode_display_entry(b, ct);
                let mut flags = 0u8;
                if notification {
                    flags |= 1; // FLAG_NOTIFICATION
                }
                if self.highlight.contains(&entry.display_id) {
                    flags |= 2; // FLAG_HIGHLIGHT
                }
                b.w_u8(flags);
            }
            b.w_bool(replace);
        })
    }

    /// Serializes to Vanilla `playerdata/<uuid>.dat` `recipeBook` compound tag.
    pub fn to_nbt(&self) -> Tag {
        let cat = catalog();
        let mut tag = Tag::compound();
        self.settings.write_to_nbt(&mut tag);
        let recipes: Vec<Tag> = self
            .known
            .iter()
            .filter_map(|&id| cat.get(id))
            .map(|e| Tag::String(e.key.clone()))
            .collect();
        let displayed: Vec<Tag> = self
            .highlight
            .iter()
            .filter_map(|&id| cat.get(id))
            .map(|e| Tag::String(e.key.clone()))
            .collect();
        tag.put("recipes", Tag::List(recipes));
        tag.put("toBeDisplayed", Tag::List(displayed));
        tag
    }

    /// Loads from Vanilla `playerdata/<uuid>.dat` `recipeBook` compound tag.
    pub fn from_nbt(tag: &Tag) -> Self {
        let cat = catalog();
        let mut book = Self {
            known: BTreeSet::new(),
            highlight: BTreeSet::new(),
            settings: RecipeBookSettings::from_nbt(tag),
        };
        if let Some(Tag::List(list)) = tag.get("recipes") {
            for t in list {
                if let Some(s) = t.as_str() {
                    if let Some(id) = cat.id_of(s) {
                        book.known.insert(id);
                    }
                }
            }
        }
        if let Some(Tag::List(list)) = tag.get("toBeDisplayed") {
            for t in list {
                if let Some(s) = t.as_str() {
                    if let Some(id) = cat.id_of(s) {
                        book.known.insert(id);
                        book.highlight.insert(id);
                    }
                }
            }
        }
        book
    }
}

/// Encodes `ClientboundRecipeBookRemovePacket` (`C_RECIPE_BOOK_REMOVE`).
pub fn encode_remove_packet(ids: &[u32]) -> BytesMut {
    rine_protocol::frame::packet(C_RECIPE_BOOK_REMOVE, |b| {
        b.w_varint(ids.len() as i32);
        for &id in ids {
            b.w_varint(id as i32);
        }
    })
}

// ------------------------------------------------------------------ ServerPlaceRecipe

#[inline]
fn empty_tpl() -> ItemTemplate {
    ItemTemplate { item: 0, count: 0, damage: 0, patch: None }
}

#[inline]
fn is_empty_tpl(t: &ItemTemplate) -> bool {
    t.item == 0 || t.count <= 0
}

#[inline]
fn plain_tpl(item: u32, count: i32) -> ItemTemplate {
    ItemTemplate { item, count, damage: 0, patch: None }
}

/// Vanilla `ServerPlaceRecipe`: transfers ingredients from `player_inv` (`slots[9..45]`)
/// into `grid` (size `grid_w * grid_h` for crafting or `1` for furnace) for `display_id`.
/// Returns `true` if at least 1 craft's worth of ingredients was placed.
pub fn place_recipe_into_grid(
    display_id: u32,
    grid_w: usize,
    grid_h: usize,
    use_max_items: bool,
    player_inv: &mut [ItemTemplate],
    grid: &mut [ItemTemplate],
) -> bool {
    let Some(entry) = catalog().get(display_id) else {
        return false;
    };

    let mut plan: Vec<(usize, &[u32])> = Vec::new();
    match &entry.kind {
        RecipeDisplayKind::Shaped { width, height, ingredients } => {
            if *width > grid_w || *height > grid_h || grid.len() < grid_w * grid_h {
                return false;
            }
            for r in 0..*height {
                for c in 0..*width {
                    let allowed = &ingredients[r * *width + c];
                    if !allowed.is_empty() {
                        plan.push((r * grid_w + c, allowed.as_slice()));
                    }
                }
            }
        }
        RecipeDisplayKind::Shapeless { ingredients } => {
            let non_empty: Vec<&[u32]> = ingredients.iter().filter(|v| !v.is_empty()).map(Vec::as_slice).collect();
            if non_empty.len() > grid.len() {
                return false;
            }
            for (idx, allowed) in non_empty.into_iter().enumerate() {
                plan.push((idx, allowed));
            }
        }
        RecipeDisplayKind::Furnace { ingredient, .. } => {
            if grid.is_empty() || ingredient.is_empty() {
                return false;
            }
            plan.push((0, ingredient.as_slice()));
        }
    }
    if plan.is_empty() {
        return false;
    }

    for gslot in grid.iter_mut() {
        if is_empty_tpl(gslot) {
            continue;
        }
        let taken = std::mem::replace(gslot, empty_tpl());
        let rem = add_to_slice(player_inv, taken);
        if !is_empty_tpl(&rem) {
            *gslot = rem;
            return false;
        }
    }

    let max_crafts = if use_max_items {
        compute_max_crafts(&plan, player_inv)
    } else if compute_max_crafts(&plan, player_inv) >= 1 {
        1
    } else {
        0
    };
    if max_crafts == 0 {
        return false;
    }

    for &(gidx, allowed) in &plan {
        let mut need = max_crafts;
        let mut chosen_item: Option<u32> = None;
        for inv_slot in player_inv.iter_mut() {
            if need <= 0 {
                break;
            }
            if is_empty_tpl(inv_slot) || inv_slot.patch.is_some() || inv_slot.damage != 0 {
                continue;
            }
            let matches = match chosen_item {
                Some(ci) => inv_slot.item == ci,
                None => allowed.contains(&inv_slot.item),
            };
            if !matches {
                continue;
            }
            let take = need.min(inv_slot.count);
            chosen_item = Some(inv_slot.item);
            if is_empty_tpl(&grid[gidx]) {
                grid[gidx] = plain_tpl(inv_slot.item, take);
            } else {
                grid[gidx].count += take;
            }
            inv_slot.count -= take;
            if inv_slot.count <= 0 {
                *inv_slot = empty_tpl();
            }
            need -= take;
        }
    }
    true
}

fn compute_max_crafts(plan: &[(usize, &[u32])], player_inv: &[ItemTemplate]) -> i32 {
    let mut avail: AHashMap<u32, i32> = AHashMap::new();
    for s in player_inv {
        if !is_empty_tpl(s) && s.patch.is_none() && s.damage == 0 {
            *avail.entry(s.item).or_insert(0) += s.count;
        }
    }
    let mut crafts = 0i32;
    let mut limit = 64i32;
    loop {
        if crafts >= limit {
            break;
        }
        let mut ok = true;
        for &(_, allowed) in plan {
            if let Some(&id) = allowed.iter().find(|&&id| avail.get(&id).copied().unwrap_or(0) > 0) {
                if let Some(c) = avail.get_mut(&id) {
                    *c -= 1;
                }
                let ms = rine_data::get().items.get(id).map_or(64, |i| i.max_stack);
                limit = limit.min(ms);
            } else {
                ok = false;
                break;
            }
        }
        if !ok {
            break;
        }
        crafts += 1;
    }
    crafts
}

fn add_to_slice(inv: &mut [ItemTemplate], mut s: ItemTemplate) -> ItemTemplate {
    let max_s = rine_data::get().items.get(s.item).map_or(64, |i| i.max_stack);
    for slot in inv.iter_mut() {
        if !is_empty_tpl(slot)
            && slot.item == s.item
            && slot.damage == s.damage
            && slot.patch == s.patch
            && slot.count < max_s
        {
            let add = s.count.min(max_s - slot.count);
            slot.count += add;
            s.count -= add;
            if s.count <= 0 {
                return empty_tpl();
            }
        }
    }
    for slot in inv.iter_mut() {
        if is_empty_tpl(slot) {
            *slot = s;
            return empty_tpl();
        }
    }
    s
}

// ------------------------------------------------------------------ Data-driven BrewingRecipeCatalog (279 vanilla mixes)

/// Single data-driven Vanilla 26.3 `minecraft:brewing` recipe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrewingRecipe {
    input_item: u32,
    input_potion: Option<String>,
    reagent_item: u32,
    output_item: u32,
    output_potion: Option<String>,
}

/// Precompiled lookup catalog of all `type: "minecraft:brewing"` recipes from `rine_data::raw::RECIPES`
/// (279 vanilla combinations) plus optional datapack overlays.
pub struct BrewingRecipeCatalog {
    /// Key: `(input_item, input_potion_or_empty, reagent_item)` -> `(output_item, output_potion)`.
    by_exact: AHashMap<(u32, String, u32), (u32, Option<String>)>,
    /// Container conversion recipes matching any potion (`input_potion == None`), e.g. gunpowder / dragon's breath.
    by_container: AHashMap<(u32, u32), u32>,
    reagents: Vec<u32>,
    inputs: Vec<u32>,
    total: usize,
}

static BREWING_CATALOG: OnceLock<BrewingRecipeCatalog> = OnceLock::new();

pub fn brewing_catalog() -> &'static BrewingRecipeCatalog {
    BREWING_CATALOG.get_or_init(BrewingRecipeCatalog::load_builtin)
}

impl BrewingRecipeCatalog {
    fn load_builtin() -> Self {
        let raw: serde_json::Map<String, Value> =
            serde_json::from_str(rine_data::raw::RECIPES).unwrap_or_default();
        Self::from_recipes_map(&raw)
    }

    pub fn from_recipes_map(raw: &serde_json::Map<String, Value>) -> Self {
        let d = rine_data::get();
        let mut by_exact = AHashMap::new();
        let mut by_container = AHashMap::new();
        let mut reagents = Vec::new();
        let mut inputs = Vec::new();
        let mut total = 0usize;

        for (_, v) in raw {
            if v.get("type").and_then(Value::as_str) != Some("minecraft:brewing") {
                continue;
            }
            let Some(inp_obj) = v.get("input") else { continue };
            let Some(reag_obj) = v.get("reagent") else { continue };
            let Some(out_obj) = v.get("output") else { continue };

            let inp_ids = inp_obj
                .get("item")
                .map(resolve_item_ids)
                .unwrap_or_default();
            let reag_ids = reag_obj
                .get("item")
                .map(resolve_item_ids)
                .unwrap_or_default();
            let Some(out_item) = out_obj
                .get("id")
                .and_then(Value::as_str)
                .and_then(|n| d.items.by_name(n))
                .map(|i| i.id)
            else {
                continue;
            };
            let out_pot = out_obj
                .get("components")
                .and_then(|c| c.get("minecraft:potion_contents"))
                .and_then(|pc| pc.get("potion"))
                .and_then(Value::as_str)
                .map(ensure_ns);

            let inp_potions: Vec<String> = match inp_obj
                .get("potion_contents")
                .and_then(|pc| pc.get("potions"))
            {
                Some(Value::String(s)) => vec![ensure_ns(s)],
                Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(ensure_ns).collect(),
                _ => Vec::new(),
            };

            total += 1;
            for &ii in &inp_ids {
                inputs.push(ii);
                for &ri in &reag_ids {
                    reagents.push(ri);
                    if inp_potions.is_empty() && out_pot.is_none() {
                        by_container.insert((ii, ri), out_item);
                    } else if inp_potions.is_empty() {
                        by_exact.insert((ii, String::new(), ri), (out_item, out_pot.clone()));
                    } else {
                        for p in &inp_potions {
                            by_exact.insert((ii, p.clone(), ri), (out_item, out_pot.clone()));
                        }
                    }
                }
            }
        }
        reagents.sort_unstable();
        reagents.dedup();
        inputs.sort_unstable();
        inputs.dedup();
        Self { by_exact, by_container, reagents, inputs, total }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.total
    }

    #[inline]
    pub fn is_reagent(&self, item_id: u32) -> bool {
        self.reagents.binary_search(&item_id).is_ok()
    }

    #[inline]
    pub fn is_input(&self, item_id: u32) -> bool {
        self.inputs.binary_search(&item_id).is_ok()
    }

    #[inline]
    pub fn reagents(&self) -> &[u32] {
        &self.reagents
    }

    #[inline]
    pub fn inputs(&self) -> &[u32] {
        &self.inputs
    }

    /// Evaluates brewing `(input_item, input_potion)` with `reagent_item`.
    /// Returns `Some((output_item, output_potion))` preserving input potion on container conversions
    /// (e.g. `potion + gunpowder -> splash_potion` keeps `luck`, `water`, `awkward`, `thick`, `mundane`, etc.).
    pub fn brew_result(
        &self,
        input_item: u32,
        input_potion: Option<&str>,
        reagent_item: u32,
    ) -> Option<(u32, Option<String>)> {
        let full_pot = input_potion.map(ensure_ns).unwrap_or_default();
        if let Some((oi, op)) = self.by_exact.get(&(input_item, full_pot.clone(), reagent_item)) {
            return Some((*oi, op.clone()));
        }
        if let Some(&oi) = self.by_container.get(&(input_item, reagent_item)) {
            return Some((oi, if full_pot.is_empty() { None } else { Some(full_pot) }));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rine_protocol::Reader;

    #[test]
    fn recipe_book_sync_settings_nbt_and_auto_unlock_work() {
        rine_data::init();
        let cat = catalog();
        assert!(cat.len() > 1000, "recipe catalog should index >1000 crafting/cooking recipes");

        let mut book = ServerRecipeBook::default();
        book.set_settings(BookCategory::Crafting, true, true);
        book.set_settings(BookCategory::Furnace, false, true);

        // Auto-unlock on oak_log pickup -> unlocks oak_planks
        let oak_log = rine_data::get().items.by_name("minecraft:oak_log").unwrap().id;
        let (unlocked, add_pkt) = book.unlock_for_item(oak_log);
        assert!(!unlocked.is_empty(), "picking up oak_log must unlock recipes");
        assert!(add_pkt.is_some());
        let planks_id = cat.id_of("minecraft:oak_planks").expect("oak_planks recipe");
        assert!(book.contains(planks_id));
        assert!(book.is_highlighted(planks_id));

        // Seen recipe clears highlight
        assert!(book.mark_seen(planks_id));
        assert!(!book.is_highlighted(planks_id));

        // NBT round-trip for playerdata/<uuid>.dat
        let nbt = book.to_nbt();
        let restored = ServerRecipeBook::from_nbt(&nbt);
        assert!(restored.settings().is_open(BookCategory::Crafting));
        assert!(restored.settings().is_filtering(BookCategory::Crafting));
        assert!(restored.settings().is_filtering(BookCategory::Furnace));
        assert!(restored.contains(planks_id));
        assert!(!restored.is_highlighted(planks_id));

        // Initial sync packets decode valid packet IDs
        let (set_pkt, add_all) = restored.initial_sync_packets();
        let mut r1 = Reader::new(&set_pkt);
        assert_eq!(r1.varint().unwrap(), C_RECIPE_BOOK_SETTINGS);
        let mut r2 = Reader::new(&add_all);
        assert_eq!(r2.varint().unwrap(), C_RECIPE_BOOK_ADD);

        // Remove recipe packet
        let (removed, rem_pkt) = book.remove_recipe_keys(&["minecraft:oak_planks"]);
        assert_eq!(removed, vec![planks_id]);
        let rem_bytes = rem_pkt.unwrap();
        let mut r3 = Reader::new(&rem_bytes);
        assert_eq!(r3.varint().unwrap(), C_RECIPE_BOOK_REMOVE);
    }

    #[test]
    fn server_place_recipe_transfers_1_or_max_stacks() {
        rine_data::init();
        let cat = catalog();
        let ct_id = cat.id_of("minecraft:crafting_table").expect("crafting_table recipe");
        let planks = rine_data::get().items.by_name("minecraft:oak_planks").unwrap().id;

        // Place 1 craft
        let mut inv = vec![empty_tpl(); 36];
        inv[0] = plain_tpl(planks, 20);
        let mut grid = vec![empty_tpl(); 4];
        assert!(place_recipe_into_grid(ct_id, 2, 2, false, &mut inv, &mut grid));
        assert!(grid.iter().all(|s| s.item == planks && s.count == 1));
        assert_eq!(inv[0].count, 16);

        // Place max stacks (20 / 4 = 5 per slot)
        let mut inv2 = vec![empty_tpl(); 36];
        inv2[0] = plain_tpl(planks, 20);
        let mut grid2 = vec![empty_tpl(); 4];
        assert!(place_recipe_into_grid(ct_id, 2, 2, true, &mut inv2, &mut grid2));
        assert!(grid2.iter().all(|s| s.item == planks && s.count == 5));
        assert!(is_empty_tpl(&inv2[0]));
    }

    #[test]
    fn brewing_catalog_loads_all_279_vanilla_recipes() {
        rine_data::init();
        let bc = brewing_catalog();
        assert_eq!(bc.len(), 279, "all 279 Vanilla 26.3 minecraft:brewing recipes must load");

        let pot = rine_data::get().items.by_name("minecraft:potion").unwrap().id;
        let splash = rine_data::get().items.by_name("minecraft:splash_potion").unwrap().id;
        let linger = rine_data::get().items.by_name("minecraft:lingering_potion").unwrap().id;
        let wart = rine_data::get().items.by_name("minecraft:nether_wart").unwrap().id;
        let blaze = rine_data::get().items.by_name("minecraft:blaze_powder").unwrap().id;
        let gunpowder = rine_data::get().items.by_name("minecraft:gunpowder").unwrap().id;
        let breath = rine_data::get().items.by_name("minecraft:dragon_breath").unwrap().id;

        // water + nether_wart -> awkward
        let r1 = bc.brew_result(pot, Some("minecraft:water"), wart);
        assert_eq!(r1, Some((pot, Some("minecraft:awkward".to_string()))));
        // awkward + blaze_powder -> strength
        let r2 = bc.brew_result(pot, Some("minecraft:awkward"), blaze);
        assert_eq!(r2, Some((pot, Some("minecraft:strength".to_string()))));
        // strength potion + gunpowder -> splash strength potion (while uncraftable luck has no vanilla recipe)
        let r3 = bc.brew_result(pot, Some("minecraft:strength"), gunpowder);
        assert_eq!(r3, Some((splash, Some("minecraft:strength".to_string()))));
        assert_eq!(bc.brew_result(pot, Some("minecraft:luck"), gunpowder), None);
        // splash awkward + dragon_breath -> lingering awkward
        let r4 = bc.brew_result(splash, Some("minecraft:awkward"), breath);
        assert_eq!(r4, Some((linger, Some("minecraft:awkward".to_string()))));
    }

    #[test]
    fn recipe_catalog_indexes_transmute_and_encodes_result_components_and_ghost_packet() {
        rine_data::init();
        let cat = catalog();
        // crafting_transmute recipes must be indexed
        let bundle_id = cat.id_of("minecraft:black_bundle").expect("black_bundle transmute indexed");
        assert!(cat.id_of("minecraft:map_cloning").is_some(), "map_cloning transmute indexed");

        // Ghost recipe packet uses C_PLACE_GHOST_RECIPE and container id
        let ghost = cat.encode_ghost_recipe(2, bundle_id).expect("ghost packet");
        let mut r = Reader::new(&ghost);
        assert_eq!(r.varint().unwrap(), C_PLACE_GHOST_RECIPE);
        assert_eq!(r.varint().unwrap(), 2);

        // Suspicious stew recipe result encodes non-empty DataComponentPatch (not 0, 0)
        let stew_id = cat
            .id_of("minecraft:suspicious_stew_from_dandelion")
            .expect("suspicious_stew_from_dandelion");
        let entry = cat.get(stew_id).unwrap();
        assert!(entry.result_patch.is_some(), "stew recipe must keep result.components patch");
        let mut buf = BytesMut::new();
        entry.encode_display_entry(&mut buf, cat.crafting_table_id());
        assert!(!buf.is_empty());
    }
}
