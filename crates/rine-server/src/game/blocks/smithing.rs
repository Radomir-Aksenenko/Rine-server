//! Vanilla 26.3 Smithing Table mechanics (`SmithingTableBlock`, `SmithingMenu`,
//! `SmithingTransformRecipe`, `SmithingTrimRecipe`, `ArmorTrim`).
//!
//! All `smithing_transform` and `smithing_trim` recipes, property-set membership
//! tables (`SMITHING_BASE`, `SMITHING_TEMPLATE`, `SMITHING_ADDITION`), and
//! default `DataComponents.PROVIDES_TRIM_MATERIAL` mappings are precomputed once
//! at startup into flat `OnceLock` tables for O(1), zero-allocation lookups.

use crate::components;
use crate::stack::Stack;
use ahash::AHashMap;
use rine_protocol::nbt::Tag;
use serde_json::Value;
use std::sync::OnceLock;

/// `LevelEvent.SOUND_SMITHING_TABLE_USED`.
pub const SOUND_SMITHING_TABLE_USED: i32 = 1044;

/// Default `Item.Properties.trimMaterial(...)` mappings from `Items.java` (26.3).
const DEFAULT_TRIM_MATERIALS: &[(&str, &str)] = &[
    ("minecraft:amethyst_shard", "minecraft:amethyst"),
    ("minecraft:copper_ingot", "minecraft:copper"),
    ("minecraft:diamond", "minecraft:diamond"),
    ("minecraft:emerald", "minecraft:emerald"),
    ("minecraft:gold_ingot", "minecraft:gold"),
    ("minecraft:iron_ingot", "minecraft:iron"),
    ("minecraft:lapis_lazuli", "minecraft:lapis"),
    ("minecraft:netherite_ingot", "minecraft:netherite"),
    ("minecraft:quartz", "minecraft:quartz"),
    ("minecraft:redstone", "minecraft:redstone"),
    ("minecraft:resin_brick", "minecraft:resin"),
];

struct TransformRecipe {
    template: Option<Vec<u32>>,
    base: Vec<u32>,
    addition: Option<Vec<u32>>,
    result_item: u32,
    result_count: i32,
    result_components: Option<Tag>,
}

struct TrimRecipe {
    template: Vec<u32>,
    base: Vec<u32>,
    addition: Vec<u32>,
    pattern: String,
}

struct SmithingLut {
    smithing_table_flag: Vec<bool>,
    template_allowed: Vec<bool>,
    base_allowed: Vec<bool>,
    addition_allowed: Vec<bool>,
    base_ids: Vec<u32>,
    template_ids: Vec<u32>,
    addition_ids: Vec<u32>,
    item_trim_material: Vec<Option<&'static str>>,
    transforms: Vec<TransformRecipe>,
    by_base_transform: AHashMap<u32, Vec<usize>>,
    trims: Vec<TrimRecipe>,
    by_template_trim: AHashMap<u32, Vec<usize>>,
}

static LUT: OnceLock<SmithingLut> = OnceLock::new();

fn resolve_items(v: &Value, out: &mut Vec<u32>) {
    let reg = &rine_data::get().registries;
    match v {
        Value::String(s) => {
            if let Some(tag) = s.strip_prefix('#') {
                if let Some(list) = reg.tags.get("minecraft:item").and_then(|m| m.get(tag)) {
                    for name in list {
                        if let Some(id) = reg.id("minecraft:item", name) {
                            out.push(id);
                        }
                    }
                }
            } else if let Some(id) = reg.id("minecraft:item", s) {
                out.push(id);
            }
        }
        Value::Array(arr) => {
            for elem in arr {
                resolve_items(elem, out);
            }
        }
        Value::Object(map) => {
            if let Some(item) = map.get("item").and_then(Value::as_str) {
                if let Some(id) = reg.id("minecraft:item", item) {
                    out.push(id);
                }
            } else if let Some(tag) = map.get("tag").and_then(Value::as_str) {
                if let Some(list) = reg.tags.get("minecraft:item").and_then(|m| m.get(tag)) {
                    for name in list {
                        if let Some(id) = reg.id("minecraft:item", name) {
                            out.push(id);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

fn parse_ingredient(v: &Value) -> Vec<u32> {
    let mut ids = Vec::new();
    resolve_items(v, &mut ids);
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn lut() -> &'static SmithingLut {
    LUT.get_or_init(|| {
        let data = rine_data::get();
        let n_items = data.items.items.len();
        let n_states = data.blocks.states.len();

        let mut smithing_table_flag = vec![false; n_states];
        for s in 0..n_states {
            if data.blocks.block_of(s as u16).name == "minecraft:smithing_table" {
                smithing_table_flag[s] = true;
            }
        }

        let mut item_trim_material = vec![None; n_items];
        for &(item_name, mat_name) in DEFAULT_TRIM_MATERIALS {
            if let Some(info) = data.items.by_name(item_name) {
                if let Some(slot) = item_trim_material.get_mut(info.id as usize) {
                    *slot = Some(mat_name);
                }
            }
        }

        let root: Value = serde_json::from_str(rine_data::raw::RECIPES).expect("recipes.json");
        let mut transforms = Vec::new();
        let mut trims = Vec::new();
        let mut base_ids = Vec::new();
        let mut template_ids = Vec::new();
        let mut addition_ids = Vec::new();

        if let Some(map) = root.as_object() {
            for r in map.values() {
                let ty = r.get("type").and_then(Value::as_str).unwrap_or("");
                match ty {
                    "minecraft:smithing_transform" => {
                        let Some(base_val) = r.get("base") else { continue };
                        let base = parse_ingredient(base_val);
                        if base.is_empty() {
                            continue;
                        }
                        let template = r.get("template").map(parse_ingredient);
                        let addition = r.get("addition").map(parse_ingredient);
                        let Some(res_val) = r.get("result") else { continue };
                        let Some(res_id_str) = res_val.get("id").and_then(Value::as_str) else { continue };
                        let Some(result_item) = data.registries.id("minecraft:item", res_id_str) else { continue };
                        let result_count = res_val.get("count").and_then(Value::as_i64).unwrap_or(1).max(1) as i32;
                        let result_components = res_val.get("components").map(components::loot_cond::json_to_tag);

                        base_ids.extend_from_slice(&base);
                        if let Some(ref t) = template {
                            template_ids.extend_from_slice(t);
                        }
                        if let Some(ref a) = addition {
                            addition_ids.extend_from_slice(a);
                        }
                        transforms.push(TransformRecipe {
                            template,
                            base,
                            addition,
                            result_item,
                            result_count,
                            result_components,
                        });
                    }
                    "minecraft:smithing_trim" => {
                        let (Some(tv), Some(bv), Some(av), Some(pat)) = (
                            r.get("template"),
                            r.get("base"),
                            r.get("addition"),
                            r.get("pattern").and_then(Value::as_str),
                        ) else {
                            continue;
                        };
                        let template = parse_ingredient(tv);
                        let base = parse_ingredient(bv);
                        let addition = parse_ingredient(av);
                        if template.is_empty() || base.is_empty() || addition.is_empty() {
                            continue;
                        }
                        let pattern = if pat.contains(':') {
                            pat.to_string()
                        } else {
                            format!("minecraft:{pat}")
                        };
                        template_ids.extend_from_slice(&template);
                        base_ids.extend_from_slice(&base);
                        addition_ids.extend_from_slice(&addition);
                        trims.push(TrimRecipe {
                            template,
                            base,
                            addition,
                            pattern,
                        });
                    }
                    _ => {}
                }
            }
        }

        base_ids.sort_unstable();
        base_ids.dedup();
        template_ids.sort_unstable();
        template_ids.dedup();
        addition_ids.sort_unstable();
        addition_ids.dedup();

        let mut base_allowed = vec![false; n_items];
        for &id in &base_ids {
            if let Some(slot) = base_allowed.get_mut(id as usize) {
                *slot = true;
            }
        }
        let mut template_allowed = vec![false; n_items];
        for &id in &template_ids {
            if let Some(slot) = template_allowed.get_mut(id as usize) {
                *slot = true;
            }
        }
        let mut addition_allowed = vec![false; n_items];
        for &id in &addition_ids {
            if let Some(slot) = addition_allowed.get_mut(id as usize) {
                *slot = true;
            }
        }

        let mut by_base_transform: AHashMap<u32, Vec<usize>> = AHashMap::new();
        for (idx, rec) in transforms.iter().enumerate() {
            for &id in &rec.base {
                by_base_transform.entry(id).or_default().push(idx);
            }
        }
        let mut by_template_trim: AHashMap<u32, Vec<usize>> = AHashMap::new();
        for (idx, rec) in trims.iter().enumerate() {
            for &id in &rec.template {
                by_template_trim.entry(id).or_default().push(idx);
            }
        }

        SmithingLut {
            smithing_table_flag,
            template_allowed,
            base_allowed,
            addition_allowed,
            base_ids,
            template_ids,
            addition_ids,
            item_trim_material,
            transforms,
            by_base_transform,
            trims,
            by_template_trim,
        }
    })
}

/// True when `state` is `minecraft:smithing_table` (`SmithingMenu.isValidBlock`).
#[inline]
pub fn is_smithing_table_state(state: u16) -> bool {
    lut().smithing_table_flag.get(state as usize).copied().unwrap_or(false)
}

/// Vanilla `SmithingMenu` slot `mayPlace` backed by `RecipePropertySet.SMITHING_*`.
#[inline]
pub fn may_place_slot(slot: usize, item: u32) -> bool {
    let l = lut();
    match slot {
        0 => l.template_allowed.get(item as usize).copied().unwrap_or(false),
        1 => l.base_allowed.get(item as usize).copied().unwrap_or(false),
        2 => l.addition_allowed.get(item as usize).copied().unwrap_or(false),
        _ => false,
    }
}

/// `(smithing_base, smithing_template, smithing_addition)` item id slices for `C_UPDATE_RECIPES`.
#[inline]
pub fn property_set_ids() -> (&'static [u32], &'static [u32], &'static [u32]) {
    let l = lut();
    (&l.base_ids, &l.template_ids, &l.addition_ids)
}

#[inline]
fn matches_opt_ingredient(ing: Option<&[u32]>, stack: &Stack) -> bool {
    match ing {
        None => stack.is_empty(),
        Some(ids) => !stack.is_empty() && ids.binary_search(&stack.item).is_ok(),
    }
}

/// Resolves `DataComponents.PROVIDES_TRIM_MATERIAL` on `addition`.
fn trim_material_of(addition: &Stack) -> Option<String> {
    if addition.is_empty() {
        return None;
    }
    let c = components::ids();
    if addition.is_component_removed(c.provides_trim_material) {
        return None;
    }
    if let Some(Tag::String(s)) = addition.component_nbt(c.provides_trim_material) {
        return Some(if s.contains(':') { s.clone() } else { format!("minecraft:{s}") });
    }
    lut()
        .item_trim_material
        .get(addition.item as usize)
        .copied()
        .flatten()
        .map(str::to_string)
}

#[inline]
fn canonical_ns(s: &str) -> std::borrow::Cow<'_, str> {
    if s.contains(':') {
        std::borrow::Cow::Borrowed(s)
    } else {
        std::borrow::Cow::Owned(format!("minecraft:{s}"))
    }
}

/// Vanilla `SmithingTrimRecipe.applyTrim(baseItem, materialItem, pattern)`.
fn apply_trim(base: &Stack, addition: &Stack, pattern: &str) -> Stack {
    let Some(material) = trim_material_of(addition) else {
        return Stack::EMPTY;
    };
    let c = components::ids();
    if let Some(existing) = base.component_nbt(c.trim) {
        let same_mat = existing
            .get_str("material")
            .is_some_and(|m| canonical_ns(m) == material.as_str());
        let same_pat = existing
            .get_str("pattern")
            .is_some_and(|p| canonical_ns(p) == pattern);
        if same_mat && same_pat {
            return Stack::EMPTY;
        }
    }
    let mut trimmed = base.with_count(1);
    trimmed.set_component_nbt(
        c.trim,
        Tag::compound()
            .with("material", Tag::String(material))
            .with("pattern", Tag::String(pattern.to_string())),
    );
    trimmed
}

/// Applies `ItemStackTemplate.components` patch onto `out` on top of base's original components.
fn apply_result_components(out: &mut Stack, comp_tag: &Tag) {
    let Tag::Compound(fields) = comp_tag else { return };
    let reg = rine_data::get().registries.reg("minecraft:data_component_type");
    for (k, v) in fields {
        if let Some(rest) = k.strip_prefix('!') {
            if let Some(ty) = reg.id_with_default_ns(rest) {
                out.remove_component(ty);
            }
        } else if let Some(ty) = reg.id_with_default_ns(k) {
            out.set_component_nbt(ty, v.clone());
        }
    }
}

/// Vanilla `SmithingMenu.createResult()` (matches `SmithingTransformRecipe` and `SmithingTrimRecipe`).
pub fn compute_result(template: &Stack, base: &Stack, addition: &Stack) -> Stack {
    if base.is_empty() {
        return Stack::EMPTY;
    }
    let l = lut();

    // 1. SmithingTransformRecipe (e.g. diamond -> netherite upgrade, preserves original components).
    if let Some(indices) = l.by_base_transform.get(&base.item) {
        for &idx in indices {
            let rec = &l.transforms[idx];
            if matches_opt_ingredient(rec.template.as_deref(), template)
                && matches_opt_ingredient(rec.addition.as_deref(), addition)
            {
                let mut out = base.with_count(rec.result_count);
                out.item = rec.result_item;
                if let Some(ref comps) = rec.result_components {
                    apply_result_components(&mut out, comps);
                }
                return out;
            }
        }
    }

    // 2. SmithingTrimRecipe (armor trim application).
    if !template.is_empty() && !addition.is_empty() {
        if let Some(indices) = l.by_template_trim.get(&template.item) {
            for &idx in indices {
                let rec = &l.trims[idx];
                if rec.base.binary_search(&base.item).is_ok()
                    && rec.addition.binary_search(&addition.item).is_ok()
                {
                    return apply_trim(base, addition, &rec.pattern);
                }
            }
        }
    }

    Stack::EMPTY
}

/// Vanilla `SmithingMenu.slotsChanged` `hasRecipeError` data slot (`0` or `1`).
#[inline]
pub fn has_recipe_error(template: &Stack, base: &Stack, addition: &Stack, result: &Stack) -> bool {
    !template.is_empty() && !base.is_empty() && !addition.is_empty() && result.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(name: &str) -> u32 {
        rine_data::get().items.by_name(name).unwrap().id
    }

    #[test]
    fn netherite_upgrade_preserves_damage_and_enchantments() {
        rine_data::init();
        let c = components::ids();
        let template = Stack::new(id("minecraft:netherite_upgrade_smithing_template"), 1);
        let mut base = Stack::damaged(id("minecraft:diamond_chestplate"), 1, 42);
        base.set_component_nbt(c.enchantments, Tag::compound().with("minecraft:protection", Tag::Int(4)));
        let addition = Stack::new(id("minecraft:netherite_ingot"), 1);

        assert!(may_place_slot(0, template.item));
        assert!(may_place_slot(1, base.item));
        assert!(may_place_slot(2, addition.item));

        let res = compute_result(&template, &base, &addition);
        assert_eq!(res.item, id("minecraft:netherite_chestplate"));
        assert_eq!(res.count, 1);
        assert_eq!(res.damage, 42);
        let enchs = res.component_nbt(c.enchantments).unwrap();
        assert_eq!(enchs.get_int_or("minecraft:protection", 0), 4);
        assert!(!has_recipe_error(&template, &base, &addition, &res));
    }

    #[test]
    fn armor_trim_applies_and_rejects_identical_reapplication() {
        rine_data::init();
        let c = components::ids();
        let template = Stack::new(id("minecraft:ward_armor_trim_smithing_template"), 1);
        let base = Stack::new(id("minecraft:diamond_helmet"), 1);
        let addition = Stack::new(id("minecraft:amethyst_shard"), 1);

        let res = compute_result(&template, &base, &addition);
        assert_eq!(res.item, base.item);
        let trim = res.component_nbt(c.trim).expect("trim component set");
        assert_eq!(trim.get_str("material"), Some("minecraft:amethyst"));
        assert_eq!(trim.get_str("pattern"), Some("minecraft:ward"));

        // Reapplying exact same trim must yield EMPTY and trigger hasRecipeError.
        let dup = compute_result(&template, &res, &addition);
        assert!(dup.is_empty());
        assert!(has_recipe_error(&template, &res, &addition, &dup));

        // Applying a different material succeeds and replaces the trim.
        let gold = Stack::new(id("minecraft:gold_ingot"), 1);
        let replaced = compute_result(&template, &res, &gold);
        let trim2 = replaced.component_nbt(c.trim).unwrap();
        assert_eq!(trim2.get_str("material"), Some("minecraft:gold"));
        assert_eq!(trim2.get_str("pattern"), Some("minecraft:ward"));
    }

    #[test]
    fn property_sets_are_populated() {
        rine_data::init();
        let (base, template, addition) = property_set_ids();
        assert!(base.binary_search(&id("minecraft:diamond_sword")).is_ok());
        assert!(template.binary_search(&id("minecraft:netherite_upgrade_smithing_template")).is_ok());
        assert!(addition.binary_search(&id("minecraft:netherite_ingot")).is_ok());
        assert!(addition.binary_search(&id("minecraft:amethyst_shard")).is_ok());
    }

    #[test]
    fn smithing_transform_applies_result_components_over_base() {
        rine_data::init();
        let c = components::ids();
        let mut out = Stack::new(id("minecraft:netherite_sword"), 1);
        out.set_component_nbt(c.custom_name, Tag::String("Old".into()));
        out.set_component_nbt(c.unbreakable, Tag::compound());
        let comps = components::loot_cond::json_to_tag(&serde_json::json!({
            "minecraft:custom_name": "Upgraded",
            "!minecraft:unbreakable": {}
        }));
        apply_result_components(&mut out, &comps);
        assert_eq!(out.component_nbt(c.custom_name), Some(&Tag::String("Upgraded".into())));
        assert!(out.is_component_removed(c.unbreakable));
    }
}
