//! Vanilla 26.3 stonecutting recipe table and `ClientboundUpdateRecipesPacket`
//! (`C_UPDATE_RECIPES = 136`) encoder.
//!
//! Built once at startup from `rine_data::raw::RECIPES` with O(1) lookup by
//! input item id and a single pre-encoded `Bytes` frame shared across all joins.

use crate::out;
use crate::stack::Stack;
use ahash::AHashMap;
use bytes::Bytes;
use rine_protocol::ids::play::C_UPDATE_RECIPES;
use rine_protocol::Writer;
use serde_json::Value;
use std::sync::OnceLock;

struct StonecutEntry {
    ingredients: Vec<u32>,
    result: Stack,
}

struct StonecutterLut {
    entries: Vec<StonecutEntry>,
    by_input: AHashMap<u32, Vec<Stack>>,
    furnace_inputs: Vec<u32>,
    blast_inputs: Vec<u32>,
    smoker_inputs: Vec<u32>,
}

static LUT: OnceLock<StonecutterLut> = OnceLock::new();
static RECIPES_FRAME: OnceLock<Bytes> = OnceLock::new();

fn resolve_items(v: &Value, out_ids: &mut Vec<u32>) {
    let reg = &rine_data::get().registries;
    match v {
        Value::String(s) => {
            if let Some(tag) = s.strip_prefix('#') {
                if let Some(list) = reg.tags.get("minecraft:item").and_then(|m| m.get(tag)) {
                    for name in list {
                        if let Some(id) = reg.id("minecraft:item", name) {
                            out_ids.push(id);
                        }
                    }
                }
            } else if let Some(id) = reg.id("minecraft:item", s) {
                out_ids.push(id);
            }
        }
        Value::Array(arr) => {
            for elem in arr {
                resolve_items(elem, out_ids);
            }
        }
        Value::Object(map) => {
            if let Some(item) = map.get("item").and_then(Value::as_str) {
                if let Some(id) = reg.id("minecraft:item", item) {
                    out_ids.push(id);
                }
            } else if let Some(tag) = map.get("tag").and_then(Value::as_str) {
                if let Some(list) = reg.tags.get("minecraft:item").and_then(|m| m.get(tag)) {
                    for name in list {
                        if let Some(id) = reg.id("minecraft:item", name) {
                            out_ids.push(id);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

fn parse_result(v: &Value) -> Option<Stack> {
    let reg = &rine_data::get().registries;
    let id = v.get("id").and_then(Value::as_str)?;
    let item = reg.id("minecraft:item", id)?;
    let count = v.get("count").and_then(Value::as_i64).unwrap_or(1).max(1) as i32;
    Some(Stack::new(item, count))
}

fn lut() -> &'static StonecutterLut {
    LUT.get_or_init(|| {
        let root: Value = serde_json::from_str(rine_data::raw::RECIPES).expect("recipes.json");
        let mut raw_stonecut: Vec<(&str, Vec<u32>, Stack)> = Vec::new();
        let mut furnace_inputs: Vec<u32> = Vec::new();
        let mut blast_inputs: Vec<u32> = Vec::new();
        let mut smoker_inputs: Vec<u32> = Vec::new();

        if let Some(map) = root.as_object() {
            for (key, r) in map {
                let ty = r.get("type").and_then(Value::as_str).unwrap_or("");
                match ty {
                    "minecraft:stonecutting" => {
                        let mut ing = Vec::new();
                        if let Some(iv) = r.get("ingredient") {
                            resolve_items(iv, &mut ing);
                        }
                        ing.sort_unstable();
                        ing.dedup();
                        if !ing.is_empty() {
                            if let Some(res) = r.get("result").and_then(parse_result) {
                                raw_stonecut.push((key.as_str(), ing, res));
                            }
                        }
                    }
                    "minecraft:smelting" => {
                        if let Some(iv) = r.get("ingredient") {
                            resolve_items(iv, &mut furnace_inputs);
                        }
                    }
                    "minecraft:blasting" => {
                        if let Some(iv) = r.get("ingredient") {
                            resolve_items(iv, &mut blast_inputs);
                        }
                    }
                    "minecraft:smoking" => {
                        if let Some(iv) = r.get("ingredient") {
                            resolve_items(iv, &mut smoker_inputs);
                        }
                    }
                    _ => {}
                }
            }
        }
        // Deterministic ordering shared between server selection and client `C_UPDATE_RECIPES`
        raw_stonecut.sort_unstable_by(|a, b| a.0.cmp(b.0));
        furnace_inputs.sort_unstable();
        furnace_inputs.dedup();
        blast_inputs.sort_unstable();
        blast_inputs.dedup();
        smoker_inputs.sort_unstable();
        smoker_inputs.dedup();

        let mut entries = Vec::with_capacity(raw_stonecut.len());
        let mut by_input: AHashMap<u32, Vec<Stack>> = AHashMap::new();
        for (_, ing, res) in raw_stonecut {
            for &id in &ing {
                by_input.entry(id).or_default().push(res.clone());
            }
            entries.push(StonecutEntry { ingredients: ing, result: res });
        }

        StonecutterLut { entries, by_input, furnace_inputs, blast_inputs, smoker_inputs }
    })
}

/// Ordered stonecutter outputs for `input_item` (matches `SingleInputSet.selectByInput`).
#[inline]
pub fn recipes_for(input_item: u32) -> &'static [Stack] {
    lut().by_input.get(&input_item).map_or(&[], Vec::as_slice)
}

/// Output stack for `(input_item, selected_index)` if valid.
#[inline]
pub fn recipe_at(input_item: u32, idx: usize) -> Option<Stack> {
    recipes_for(input_item).get(idx).cloned()
}

/// True when `input_item` has at least one stonecutting recipe.
#[inline]
pub fn has_recipes(input_item: u32) -> bool {
    !recipes_for(input_item).is_empty()
}

/// Pre-encoded `ClientboundUpdateRecipesPacket` (26.3) frame containing furnace
/// property sets and all stonecutter recipes. Encoded once and cloned on join.
pub fn update_recipes_frame() -> Bytes {
    RECIPES_FRAME
        .get_or_init(|| {
            let t = lut();
            let item_stack_display = rine_data::get()
                .registries
                .id("minecraft:slot_display", "minecraft:item_stack")
                .unwrap_or(5) as i32;
            out::frame_packet(C_UPDATE_RECIPES, |b| {
                // 1. Map<ResourceKey<RecipePropertySet>, RecipePropertySet>
                let sets: [(&str, &[u32]); 3] = [
                    ("minecraft:furnace_input", &t.furnace_inputs),
                    ("minecraft:blast_furnace_input", &t.blast_inputs),
                    ("minecraft:smoker_input", &t.smoker_inputs),
                ];
                b.w_varint(sets.len() as i32);
                for (name, ids) in sets {
                    b.w_str(name);
                    b.w_varint(ids.len() as i32);
                    for &id in ids {
                        b.w_varint(id as i32);
                    }
                }
                // 2. SelectableRecipe.SingleInputSet<StonecutterRecipe>
                b.w_varint(t.entries.len() as i32);
                for entry in &t.entries {
                    // Ingredient.CONTENTS_STREAM_CODEC (HolderSet<Item>: count+1, then item ids)
                    b.w_varint(entry.ingredients.len() as i32 + 1);
                    for &id in &entry.ingredients {
                        b.w_varint(id as i32);
                    }
                    // SlotDisplay.ItemStackSlotDisplay (ItemStackTemplate: item, count, empty patch)
                    b.w_varint(item_stack_display);
                    b.w_varint(entry.result.item as i32);
                    b.w_varint(entry.result.count);
                    b.w_varint(0);
                    b.w_varint(0);
                }
            })
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stonecutter_recipes_load_and_encode() {
        let data = rine_data::init();
        let stone = data.items.by_name("stone").unwrap().id;
        let stone_slab = data.items.by_name("stone_slab").unwrap().id;
        let list = recipes_for(stone);
        assert!(!list.is_empty(), "stone should have stonecutter recipes");
        assert!(list.iter().any(|s| s.item == stone_slab && s.count == 2));
        assert!(!update_recipes_frame().is_empty());
    }
}
