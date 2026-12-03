//! Vanilla 26.3 special crafting recipes and component-preserving transmute recipes:
//! `DyeRecipe`, `RepairItemRecipe`, `ImbueRecipe`, `FireworkRocketRecipe`,
//! `FireworkStarRecipe`, `FireworkStarFadeRecipe`, `DecoratedPotRecipe`,
//! `BookCloningRecipe`, `BannerDuplicateRecipe`, `MapExtendingRecipe`,
//! `ShieldDecorationRecipe`, and `TransmuteRecipe`.
//!
//! All recipe tables and dye/banner/curse LUTs are built once at startup from
//! `rine_data::raw::RECIPES` and `rine_data::get().registries` so matching
//! performs zero heap allocations on non-matching grids.

use super::{ids as component_ids, ComponentPatch, ItemTemplate, DEFAULT_NBT_BUDGET, DYE_COLORS};
use rine_protocol::nbt::Tag;
use serde_json::Value;
use std::sync::{Arc, OnceLock};

/// Result of matching a special or transmute crafting recipe.
#[derive(Clone, Debug)]
pub struct CraftMatch {
    pub result: ItemTemplate,
    /// Grid index of a `BookCloningRecipe` or `BannerDuplicateRecipe` source item
    /// that stays behind as a count-1 remainder (`getRemainingItems`).
    pub book_clone_source: Option<usize>,
}

/// Map metadata needed by `MapExtendingRecipe.matches` (`scale < 4`, `!locked`).
#[derive(Clone, Copy, Debug)]
pub struct MapExtendInfo {
    pub scale: u8,
    pub locked: bool,
}

const EMPTY_TEMPLATE: ItemTemplate = ItemTemplate { item: 0, count: 0, damage: 0, patch: None };

#[inline]
fn is_empty(t: &ItemTemplate) -> bool {
    t.item == 0 || t.count <= 0
}

#[inline]
fn tpl_new(item: u32, count: i32) -> ItemTemplate {
    if item == 0 || count <= 0 {
        EMPTY_TEMPLATE
    } else {
        ItemTemplate { item, count, damage: 0, patch: None }
    }
}

#[inline]
fn tpl_damaged(item: u32, count: i32, damage: u16) -> ItemTemplate {
    if item == 0 || count <= 0 {
        EMPTY_TEMPLATE
    } else {
        ItemTemplate { item, count, damage, patch: None }
    }
}

#[inline]
fn tpl_same_kind(a: &ItemTemplate, b: &ItemTemplate) -> bool {
    a.item == b.item && a.damage == b.damage && ComponentPatch::opt_eq(&a.patch, &b.patch)
}

#[inline]
fn tpl_nbt(t: &ItemTemplate, ty: u32) -> Option<&Tag> {
    t.patch.as_deref()?.get_nbt(ty)
}

#[inline]
fn tpl_is_removed(t: &ItemTemplate, ty: u32) -> bool {
    t.patch.as_deref().is_some_and(|p| p.is_removed(ty))
}

fn tpl_set_nbt(t: &mut ItemTemplate, ty: u32, tag: Tag) {
    if is_empty(t) {
        return;
    }
    let c = component_ids();
    if ty == c.damage {
        t.damage = tag.as_int().unwrap_or(0).clamp(0, i32::from(u16::MAX)) as u16;
        if let Some(arc) = &mut t.patch {
            Arc::make_mut(arc).clear(ty);
            if arc.is_empty() {
                t.patch = None;
            }
        }
        return;
    }
    let p = t.patch.get_or_insert_with(|| Arc::new(ComponentPatch::default()));
    Arc::make_mut(p).set_nbt(ty, tag);
}

/// Vanilla `DyeColor.textureDiffuseColor` (RGB) indexed by `DyeColor.id` (`0..16`).
const DYE_DIFFUSE: [u32; 16] = [
    16383998, // white
    16351261, // orange
    13061821, // magenta
    3847130,  // light_blue
    16701501, // yellow
    8439583,  // lime
    15961002, // pink
    4673362,  // gray
    10329495, // light_gray
    1481884,  // cyan
    8991416,  // purple
    3949738,  // blue
    8606770,  // brown
    6192150,  // green
    11546150, // red
    1908001,  // black
];

/// Vanilla `DyeColor.fireworkColor` indexed by `DyeColor.id` (`0..16`).
const DYE_FIREWORK: [i32; 16] = [
    15790320, // white
    15435844, // orange
    12801229, // magenta
    6719955,  // light_blue
    14602026, // yellow
    4312372,  // lime
    14188952, // pink
    4408131,  // gray
    11250603, // light_gray
    2651799,  // cyan
    8073150,  // purple
    2437522,  // blue
    5320730,  // brown
    3887386,  // green
    11743532, // red
    1973019,  // black
];

const DYE_ITEM_NAMES: [&str; 16] = [
    "minecraft:white_dye",
    "minecraft:orange_dye",
    "minecraft:magenta_dye",
    "minecraft:light_blue_dye",
    "minecraft:yellow_dye",
    "minecraft:lime_dye",
    "minecraft:pink_dye",
    "minecraft:gray_dye",
    "minecraft:light_gray_dye",
    "minecraft:cyan_dye",
    "minecraft:purple_dye",
    "minecraft:blue_dye",
    "minecraft:brown_dye",
    "minecraft:green_dye",
    "minecraft:red_dye",
    "minecraft:black_dye",
];

const BANNER_ITEM_NAMES: [&str; 16] = [
    "minecraft:white_banner",
    "minecraft:orange_banner",
    "minecraft:magenta_banner",
    "minecraft:light_blue_banner",
    "minecraft:yellow_banner",
    "minecraft:lime_banner",
    "minecraft:pink_banner",
    "minecraft:gray_banner",
    "minecraft:light_gray_banner",
    "minecraft:cyan_banner",
    "minecraft:purple_banner",
    "minecraft:blue_banner",
    "minecraft:brown_banner",
    "minecraft:green_banner",
    "minecraft:red_banner",
    "minecraft:black_banner",
];

const NO_DYE: u8 = 255;

/// Compact sorted item-id set for O(1) single-item / O(log N) tag membership checks.
#[derive(Clone, Debug)]
struct ItemSet(Vec<u32>);

impl ItemSet {
    #[inline]
    fn contains(&self, item: u32) -> bool {
        match self.0.as_slice() {
            [] => false,
            [x] => *x == item,
            slice => slice.binary_search(&item).is_ok(),
        }
    }
}

struct DyeRec {
    target: ItemSet,
    dye: ItemSet,
    result_item: u32,
    result_count: i32,
}

struct ImbueRec {
    source: ItemSet,
    material: ItemSet,
    result_item: u32,
    result_count: i32,
}

struct FireworkRocketRec {
    shell: ItemSet,
    fuel: ItemSet,
    star: ItemSet,
    result_item: u32,
    result_count: i32,
}

struct FireworkStarRec {
    shapes: Vec<(&'static str, ItemSet)>,
    trail: ItemSet,
    twinkle: ItemSet,
    fuel: ItemSet,
    dye: ItemSet,
    result_item: u32,
    result_count: i32,
}

struct FireworkStarFadeRec {
    target: ItemSet,
    dye: ItemSet,
    result_item: u32,
    result_count: i32,
}

struct DecoratedPotRec {
    back: ItemSet,
    left: ItemSet,
    right: ItemSet,
    front: ItemSet,
    result_item: u32,
    result_count: i32,
}

struct BookCloningRec {
    source: ItemSet,
    material: ItemSet,
    min_gen: i32,
    max_gen: i32,
    result_item: u32,
    result_count: i32,
}

struct TransmuteRec {
    input: ItemSet,
    material: ItemSet,
    min_mat: usize,
    max_mat: usize,
    result_item: Option<u32>,
    result_count: i32,
    add_material_count: bool,
}

struct BannerDuplicateRec {
    banner: ItemSet,
    result_item: u32,
    result_count: i32,
}

struct MapExtendingRec {
    map: ItemSet,
    material: ItemSet,
    result_item: Option<u32>,
    result_count: i32,
}

struct ShieldDecorationRec {
    banner: ItemSet,
    target: ItemSet,
    result_item: u32,
    result_count: i32,
}

struct SpecialRecipes {
    /// `item_id -> DyeColor id (0..16)` or `NO_DYE`.
    dye_by_item: Vec<u8>,
    /// `item_id -> DyeColor id (0..16)` for `BannerItem`s, or `NO_DYE`.
    banner_by_item: Vec<u8>,
    /// Curse enchantment ids from `#minecraft:enchantment/minecraft:curse`.
    curse_enchants: Vec<String>,
    dye: Vec<DyeRec>,
    has_repair: bool,
    imbue: Vec<ImbueRec>,
    firework_rocket: Vec<FireworkRocketRec>,
    firework_star: Vec<FireworkStarRec>,
    firework_star_fade: Vec<FireworkStarFadeRec>,
    decorated_pot: Vec<DecoratedPotRec>,
    book_cloning: Vec<BookCloningRec>,
    banner_duplicate: Vec<BannerDuplicateRec>,
    map_extending: Vec<MapExtendingRec>,
    shield_decoration: Vec<ShieldDecorationRec>,
    transmute: Vec<TransmuteRec>,
}

static SPECIAL: OnceLock<SpecialRecipes> = OnceLock::new();

fn item_id(name: &str) -> Option<u32> {
    rine_data::get().registries.id("minecraft:item", name)
}

fn collect_items(v: &Value, out: &mut Vec<u32>) -> Option<()> {
    match v {
        Value::String(s) => match s.strip_prefix('#') {
            Some(tag) => {
                let names = rine_data::get().registries.tags.get("minecraft:item")?.get(tag)?;
                out.extend(names.iter().filter_map(|n| item_id(n)));
            }
            None => out.push(item_id(s)?),
        },
        Value::Array(a) => {
            for x in a {
                collect_items(x, out)?;
            }
        }
        Value::Object(o) => {
            if let Some(it) = o.get("item") {
                collect_items(it, out)?;
            } else if let Some(tag) = o.get("tag").and_then(Value::as_str) {
                let names = rine_data::get().registries.tags.get("minecraft:item")?.get(tag)?;
                out.extend(names.iter().filter_map(|n| item_id(n)));
            } else {
                return None;
            }
        }
        _ => return None,
    }
    Some(())
}

fn resolve_set(v: &Value) -> Option<ItemSet> {
    let mut out = Vec::new();
    collect_items(v, &mut out)?;
    out.sort_unstable();
    out.dedup();
    if out.is_empty() { None } else { Some(ItemSet(out)) }
}

fn parse_template(v: &Value) -> Option<(u32, i32)> {
    let item = item_id(v.get("id")?.as_str()?)?;
    let count = v.get("count").and_then(Value::as_i64).unwrap_or(1).clamp(1, 99) as i32;
    Some((item, count))
}

fn parse_bounds(v: Option<&Value>, def_min: i32, def_max: i32) -> (i32, i32) {
    match v {
        Some(Value::Number(n)) => {
            let x = n.as_i64().unwrap_or(def_min as i64) as i32;
            (x, x)
        }
        Some(Value::Object(o)) => {
            let lo = o.get("min").and_then(Value::as_i64).map_or(def_min, |x| x as i32);
            let hi = o.get("max").and_then(Value::as_i64).map_or(def_max, |x| x as i32);
            (lo, hi)
        }
        _ => (def_min, def_max),
    }
}

fn shape_name(s: &str) -> Option<&'static str> {
    match s {
        "small_ball" => Some("small_ball"),
        "large_ball" => Some("large_ball"),
        "star" => Some("star"),
        "creeper" => Some("creeper"),
        "burst" => Some("burst"),
        _ => None,
    }
}

fn recipes() -> &'static SpecialRecipes {
    SPECIAL.get_or_init(|| {
        let data = rine_data::get();
        let mut dye_by_item = vec![NO_DYE; data.items.items.len().max(1)];
        for (idx, name) in DYE_ITEM_NAMES.iter().enumerate() {
            if let Some(id) = item_id(name) {
                if (id as usize) < dye_by_item.len() {
                    dye_by_item[id as usize] = idx as u8;
                }
            }
        }
        let mut banner_by_item = vec![NO_DYE; data.items.items.len().max(1)];
        for (idx, name) in BANNER_ITEM_NAMES.iter().enumerate() {
            if let Some(id) = item_id(name) {
                if (id as usize) < banner_by_item.len() {
                    banner_by_item[id as usize] = idx as u8;
                }
            }
        }
        let curse_enchants = data
            .registries
            .tags
            .get("minecraft:enchantment")
            .and_then(|m| m.get("minecraft:curse"))
            .cloned()
            .unwrap_or_else(|| vec!["minecraft:binding_curse".into(), "minecraft:vanishing_curse".into()]);

        let mut table = SpecialRecipes {
            dye_by_item,
            banner_by_item,
            curse_enchants,
            dye: Vec::new(),
            has_repair: false,
            imbue: Vec::new(),
            firework_rocket: Vec::new(),
            firework_star: Vec::new(),
            firework_star_fade: Vec::new(),
            decorated_pot: Vec::new(),
            book_cloning: Vec::new(),
            banner_duplicate: Vec::new(),
            map_extending: Vec::new(),
            shield_decoration: Vec::new(),
            transmute: Vec::new(),
        };

        let Ok(root) = serde_json::from_str::<Value>(rine_data::raw::RECIPES) else {
            return table;
        };
        let Some(map) = root.as_object() else {
            return table;
        };
        for (_, r) in map {
            let Some(ty) = r.get("type").and_then(Value::as_str) else { continue };
            match ty {
                "minecraft:crafting_dye" => {
                    if let (Some(target), Some(dye), Some((result_item, result_count))) = (
                        r.get("target").and_then(resolve_set),
                        r.get("dye").and_then(resolve_set),
                        r.get("result").and_then(parse_template),
                    ) {
                        table.dye.push(DyeRec { target, dye, result_item, result_count });
                    }
                }
                "minecraft:crafting_special_repairitem" => {
                    table.has_repair = true;
                }
                "minecraft:crafting_imbue" => {
                    if let (Some(source), Some(material), Some((result_item, result_count))) = (
                        r.get("source").and_then(resolve_set),
                        r.get("material").and_then(resolve_set),
                        r.get("result").and_then(parse_template),
                    ) {
                        table.imbue.push(ImbueRec { source, material, result_item, result_count });
                    }
                }
                "minecraft:crafting_special_firework_rocket" => {
                    if let (Some(shell), Some(fuel), Some(star), Some((result_item, result_count))) = (
                        r.get("shell").and_then(resolve_set),
                        r.get("fuel").and_then(resolve_set),
                        r.get("star").and_then(resolve_set),
                        r.get("result").and_then(parse_template),
                    ) {
                        table.firework_rocket.push(FireworkRocketRec { shell, fuel, star, result_item, result_count });
                    }
                }
                "minecraft:crafting_special_firework_star" => {
                    if let (
                        Some(shapes_obj),
                        Some(trail),
                        Some(twinkle),
                        Some(fuel),
                        Some(dye),
                        Some((result_item, result_count)),
                    ) = (
                        r.get("shapes").and_then(Value::as_object),
                        r.get("trail").and_then(resolve_set),
                        r.get("twinkle").and_then(resolve_set),
                        r.get("fuel").and_then(resolve_set),
                        r.get("dye").and_then(resolve_set),
                        r.get("result").and_then(parse_template),
                    ) {
                        let mut shapes = Vec::with_capacity(shapes_obj.len());
                        for (k, v) in shapes_obj {
                            if let (Some(name), Some(set)) = (shape_name(k), resolve_set(v)) {
                                shapes.push((name, set));
                            }
                        }
                        table.firework_star.push(FireworkStarRec {
                            shapes,
                            trail,
                            twinkle,
                            fuel,
                            dye,
                            result_item,
                            result_count,
                        });
                    }
                }
                "minecraft:crafting_special_firework_star_fade" => {
                    if let (Some(target), Some(dye), Some((result_item, result_count))) = (
                        r.get("target").and_then(resolve_set),
                        r.get("dye").and_then(resolve_set),
                        r.get("result").and_then(parse_template),
                    ) {
                        table.firework_star_fade.push(FireworkStarFadeRec { target, dye, result_item, result_count });
                    }
                }
                "minecraft:crafting_decorated_pot" => {
                    if let (Some(back), Some(left), Some(right), Some(front), Some((result_item, result_count))) = (
                        r.get("back").and_then(resolve_set),
                        r.get("left").and_then(resolve_set),
                        r.get("right").and_then(resolve_set),
                        r.get("front").and_then(resolve_set),
                        r.get("result").and_then(parse_template),
                    ) {
                        table.decorated_pot.push(DecoratedPotRec {
                            back,
                            left,
                            right,
                            front,
                            result_item,
                            result_count,
                        });
                    }
                }
                "minecraft:crafting_special_bookcloning" => {
                    if let (Some(source), Some(material), Some((result_item, result_count))) = (
                        r.get("source").and_then(resolve_set),
                        r.get("material").and_then(resolve_set),
                        r.get("result").and_then(parse_template),
                    ) {
                        let (min_gen, max_gen) = parse_bounds(r.get("allowed_generations"), 0, 1);
                        table.book_cloning.push(BookCloningRec {
                            source,
                            material,
                            min_gen,
                            max_gen,
                            result_item,
                            result_count,
                        });
                    }
                }
                "minecraft:crafting_special_bannerduplicate" => {
                    if let (Some(banner), Some((result_item, result_count))) = (
                        r.get("banner").and_then(resolve_set),
                        r.get("result").and_then(parse_template),
                    ) {
                        table.banner_duplicate.push(BannerDuplicateRec { banner, result_item, result_count });
                    }
                }
                "minecraft:crafting_special_mapextending" => {
                    if let (Some(map), Some(material), Some(res_val)) = (
                        r.get("map").and_then(resolve_set),
                        r.get("material").and_then(resolve_set),
                        r.get("result"),
                    ) {
                        let (result_item, result_count) = match res_val {
                            Value::String(s) => (item_id(s), 1),
                            Value::Object(o) => {
                                let it = match o.get("id").and_then(Value::as_str) {
                                    Some(s) => match item_id(s) {
                                        Some(id) => Some(id),
                                        None => continue,
                                    },
                                    None => None,
                                };
                                let cnt = o.get("count").and_then(Value::as_i64).unwrap_or(1).clamp(1, 99) as i32;
                                (it, cnt)
                            }
                            _ => continue,
                        };
                        table.map_extending.push(MapExtendingRec {
                            map,
                            material,
                            result_item,
                            result_count,
                        });
                    }
                }
                "minecraft:crafting_special_shielddecoration" => {
                    if let (Some(banner), Some(target), Some((result_item, result_count))) = (
                        r.get("banner").and_then(resolve_set),
                        r.get("target").and_then(resolve_set),
                        r.get("result").and_then(parse_template),
                    ) {
                        table.shield_decoration.push(ShieldDecorationRec {
                            banner,
                            target,
                            result_item,
                            result_count,
                        });
                    }
                }
                "minecraft:crafting_transmute" => {
                    if let (Some(input), Some(material), Some(res_val)) = (
                        r.get("input").and_then(resolve_set),
                        r.get("material").and_then(resolve_set),
                        r.get("result"),
                    ) {
                        let (result_item, result_count) = match res_val {
                            Value::String(s) => (item_id(s), 1),
                            Value::Object(o) => {
                                let it = match o.get("id").and_then(Value::as_str) {
                                    Some(s) => match item_id(s) {
                                        Some(id) => Some(id),
                                        None => continue,
                                    },
                                    None => None,
                                };
                                let cnt = o.get("count").and_then(Value::as_i64).unwrap_or(1).clamp(1, 99) as i32;
                                (it, cnt)
                            }
                            _ => continue,
                        };
                        let (lo, hi) = parse_bounds(r.get("material_count"), 1, 1);
                        let add_material_count = r.get("add_material_count_to_result").and_then(Value::as_bool).unwrap_or(false);
                        table.transmute.push(TransmuteRec {
                            input,
                            material,
                            min_mat: lo.max(1) as usize,
                            max_mat: hi.clamp(1, 8) as usize,
                            result_item,
                            result_count,
                            add_material_count,
                        });
                    }
                }
                _ => {}
            }
        }
        table
    })
}

/// Vanilla `TransmuteRecipe.createWithOriginalComponents`.
#[inline]
fn with_original_components(item: u32, count: i32, original: &ItemTemplate) -> ItemTemplate {
    if item == 0 || count <= 0 {
        return EMPTY_TEMPLATE;
    }
    ItemTemplate {
        item,
        count,
        damage: original.damage,
        patch: original.patch.clone(),
    }
}

#[inline]
fn dye_color_of(t: &SpecialRecipes, item: u32) -> Option<u8> {
    let c = t.dye_by_item.get(item as usize).copied().unwrap_or(NO_DYE);
    (c < 16).then_some(c)
}

#[inline]
fn banner_color_of(t: &SpecialRecipes, item: u32) -> Option<u8> {
    let c = t.banner_by_item.get(item as usize).copied().unwrap_or(NO_DYE);
    (c < 16).then_some(c)
}

#[inline]
fn banner_pattern_count(s: &ItemTemplate) -> usize {
    let c = component_ids();
    if tpl_is_removed(s, c.banner_patterns) {
        return 0;
    }
    match tpl_nbt(s, c.banner_patterns) {
        Some(Tag::List(l)) => l.len(),
        _ => 0,
    }
}

fn tpl_clear_component(t: &mut ItemTemplate, ty: u32) {
    if let Some(arc) = &mut t.patch {
        Arc::make_mut(arc).clear(ty);
        if arc.is_empty() {
            t.patch = None;
        }
    }
}

/// Vanilla `DyedItemColor.applyDyes`.
fn apply_dyes(current_rgb: Option<i32>, dyes: &[u8]) -> i32 {
    let (mut r_tot, mut g_tot, mut b_tot, mut i_tot, mut n) = (0i32, 0i32, 0i32, 0i32, 0i32);
    if let Some(rgb) = current_rgb {
        let r = (rgb >> 16) & 0xFF;
        let g = (rgb >> 8) & 0xFF;
        let b = rgb & 0xFF;
        i_tot += r.max(g).max(b);
        r_tot += r;
        g_tot += g;
        b_tot += b;
        n += 1;
    }
    for &d in dyes {
        let rgb = DYE_DIFFUSE[d as usize] as i32;
        let r = (rgb >> 16) & 0xFF;
        let g = (rgb >> 8) & 0xFF;
        let b = rgb & 0xFF;
        i_tot += r.max(g).max(b);
        r_tot += r;
        g_tot += g;
        b_tot += b;
        n += 1;
    }
    if n == 0 {
        return 0;
    }
    let mut r = r_tot / n;
    let mut g = g_tot / n;
    let mut b = b_tot / n;
    let avg_i = i_tot as f32 / n as f32;
    let res_i = r.max(g).max(b) as f32;
    if res_i > 0.0 {
        r = (r as f32 * avg_i / res_i) as i32;
        g = (g as f32 * avg_i / res_i) as i32;
        b = (b as f32 * avg_i / res_i) as i32;
    }
    ((r & 0xFF) << 16) | ((g & 0xFF) << 8) | (b & 0xFF)
}

fn match_dye(t: &SpecialRecipes, grid: &[ItemTemplate], non_empty: usize) -> Option<ItemTemplate> {
    if non_empty < 2 {
        return None;
    }
    for rec in &t.dye {
        let mut target_idx: Option<usize> = None;
        let mut dyes = [0u8; 9];
        let mut dye_len = 0usize;
        let mut ok = true;
        for (i, s) in grid.iter().enumerate() {
            if is_empty(s) {
                continue;
            }
            if rec.target.contains(s.item) {
                if target_idx.is_some() {
                    ok = false;
                    break;
                }
                target_idx = Some(i);
            } else if rec.dye.contains(s.item) {
                let Some(color) = dye_color_of(t, s.item) else {
                    ok = false;
                    break;
                };
                if dye_len < dyes.len() {
                    dyes[dye_len] = color;
                    dye_len += 1;
                }
            } else {
                ok = false;
                break;
            }
        }
        if ok && dye_len > 0 {
            if let Some(ti) = target_idx {
                let target = &grid[ti];
                let c = component_ids();
                let current = tpl_nbt(target, c.dyed_color).map(|tag| match tag {
                    Tag::Compound(_) => tag.get_int_or("rgb", 0),
                    _ => tag.as_int().unwrap_or(0),
                });
                let new_rgb = apply_dyes(current, &dyes[..dye_len]);
                let mut out = with_original_components(rec.result_item, rec.result_count, target);
                tpl_set_nbt(&mut out, c.dyed_color, Tag::Int(new_rgb));
                return Some(out);
            }
        }
    }
    None
}

#[inline]
fn effective_max_damage(s: &ItemTemplate) -> Option<i32> {
    let c = component_ids();
    if tpl_is_removed(s, c.max_damage) || tpl_is_removed(s, c.damage) {
        return None;
    }
    let max_d = match tpl_nbt(s, c.max_damage) {
        Some(Tag::Int(n)) => *n,
        _ => rine_data::get().items.get(s.item).map_or(0, |i| i.max_damage),
    };
    (max_d > 0).then_some(max_d)
}

fn extract_curses(t: &SpecialRecipes, s: &ItemTemplate, out: &mut Vec<(String, i32)>) {
    let c = component_ids();
    let Some(tag) = tpl_nbt(s, c.enchantments) else { return };
    let map = match tag.get("levels") {
        Some(Tag::Compound(m)) => m,
        _ => match tag {
            Tag::Compound(m) => m,
            _ => return,
        },
    };
    for (k, v) in map {
        let lvl = v.as_int().unwrap_or(0);
        if lvl <= 0 {
            continue;
        }
        let is_curse = t.curse_enchants.iter().any(|cn| cn == k || cn.strip_prefix("minecraft:") == Some(k.as_str()));
        if !is_curse {
            continue;
        }
        let full = if k.contains(':') { k.clone() } else { format!("minecraft:{k}") };
        if let Some((_, existing)) = out.iter_mut().find(|(name, _)| name == &full) {
            *existing = (*existing).max(lvl);
        } else {
            out.push((full, lvl));
        }
    }
}

/// Vanilla `RepairItemRecipe`: combine 2 count-1 damageable items of same type
/// with +5% durability bonus, preserving only curse enchantments.
fn match_repair(t: &SpecialRecipes, grid: &[ItemTemplate], non_empty: usize) -> Option<ItemTemplate> {
    if !t.has_repair || non_empty != 2 {
        return None;
    }
    let mut first: Option<&ItemTemplate> = None;
    let mut second: Option<&ItemTemplate> = None;
    for s in grid {
        if is_empty(s) {
            continue;
        }
        if first.is_none() {
            first = Some(s);
        } else {
            second = Some(s);
            break;
        }
    }
    let (a, b) = (first?, second?);
    if a.item != b.item || a.count != 1 || b.count != 1 {
        return None;
    }
    let (max_a, max_b) = (effective_max_damage(a)?, effective_max_damage(b)?);
    let durability = max_a.max(max_b);
    let rem_a = max_a - i32::from(a.damage);
    let rem_b = max_b - i32::from(b.damage);
    let remaining = rem_a + rem_b + durability * 5 / 100;
    let new_damage = (durability - remaining).max(0).min(i32::from(u16::MAX)) as u16;

    let mut out = tpl_damaged(a.item, 1, new_damage);
    let c = component_ids();
    let default_max = rine_data::get().items.get(a.item).map_or(0, |i| i.max_damage);
    if durability != default_max {
        tpl_set_nbt(&mut out, c.max_damage, Tag::Int(durability));
    }
    let mut curses = Vec::new();
    extract_curses(t, a, &mut curses);
    extract_curses(t, b, &mut curses);
    if !curses.is_empty() {
        let mut levels = Tag::compound();
        for (name, lvl) in curses {
            levels.put(&name, Tag::Int(lvl));
        }
        tpl_set_nbt(&mut out, c.enchantments, levels);
    }
    Some(out)
}

/// Vanilla `ImbueRecipe` (tipped arrows: 8 arrows around 1 lingering potion).
fn match_imbue(t: &SpecialRecipes, width: usize, grid: &[ItemTemplate], non_empty: usize) -> Option<ItemTemplate> {
    if width != 3 || grid.len() < 9 || non_empty != 9 {
        return None;
    }
    for rec in &t.imbue {
        if !rec.source.contains(grid[4].item) {
            continue;
        }
        let mut ok = true;
        for (i, s) in grid.iter().take(9).enumerate() {
            if i == 4 {
                continue;
            }
            if !rec.material.contains(s.item) {
                ok = false;
                break;
            }
        }
        if ok {
            let mut out = tpl_new(rec.result_item, rec.result_count);
            let c = component_ids();
            if let Some(pc) = tpl_nbt(&grid[4], c.potion_contents) {
                tpl_set_nbt(&mut out, c.potion_contents, pc.clone());
            }
            return Some(out);
        }
    }
    None
}

/// Vanilla `FireworkRocketRecipe`: 1 paper + 1..=3 gunpowder + 0+ firework stars.
fn match_firework_rocket(t: &SpecialRecipes, grid: &[ItemTemplate], non_empty: usize) -> Option<ItemTemplate> {
    if non_empty < 2 {
        return None;
    }
    for rec in &t.firework_rocket {
        let mut has_shell = false;
        let mut fuel_count = 0i32;
        let mut ok = true;
        for s in grid {
            if is_empty(s) {
                continue;
            }
            if rec.shell.contains(s.item) {
                if has_shell {
                    ok = false;
                    break;
                }
                has_shell = true;
            } else if rec.fuel.contains(s.item) {
                fuel_count += 1;
                if fuel_count > 3 {
                    ok = false;
                    break;
                }
            } else if !rec.star.contains(s.item) {
                ok = false;
                break;
            }
        }
        if ok && has_shell && fuel_count >= 1 {
            let c = component_ids();
            let mut explosions = Vec::new();
            for s in grid {
                if !is_empty(s) && rec.star.contains(s.item) {
                    if let Some(exp) = tpl_nbt(s, c.firework_explosion) {
                        explosions.push(exp.clone());
                    }
                }
            }
            let mut out = tpl_new(rec.result_item, rec.result_count);
            tpl_set_nbt(
                &mut out,
                c.fireworks,
                Tag::compound()
                    .with("flight_duration", Tag::Byte(fuel_count as i8))
                    .with("explosions", Tag::List(explosions)),
            );
            return Some(out);
        }
    }
    None
}

/// Vanilla `FireworkStarRecipe`: 1 gunpowder + >=1 dye + optional shape/trail/twinkle.
fn match_firework_star(t: &SpecialRecipes, grid: &[ItemTemplate], non_empty: usize) -> Option<ItemTemplate> {
    if non_empty < 2 {
        return None;
    }
    for rec in &t.firework_star {
        let (mut has_fuel, mut has_dye, mut has_shape, mut has_trail, mut has_twinkle) = (false, false, false, false, false);
        let mut shape = "small_ball";
        let mut colors = [0i32; 9];
        let mut color_len = 0usize;
        let mut ok = true;
        for s in grid {
            if is_empty(s) {
                continue;
            }
            if rec.twinkle.contains(s.item) {
                if has_twinkle {
                    ok = false;
                    break;
                }
                has_twinkle = true;
            } else if rec.trail.contains(s.item) {
                if has_trail {
                    ok = false;
                    break;
                }
                has_trail = true;
            } else if rec.fuel.contains(s.item) {
                if has_fuel {
                    ok = false;
                    break;
                }
                has_fuel = true;
            } else if rec.dye.contains(s.item) {
                let Some(d) = dye_color_of(t, s.item) else {
                    ok = false;
                    break;
                };
                has_dye = true;
                if color_len < colors.len() {
                    colors[color_len] = DYE_FIREWORK[d as usize];
                    color_len += 1;
                }
            } else if let Some((sh, _)) = rec.shapes.iter().find(|(_, set)| set.contains(s.item)) {
                if has_shape {
                    ok = false;
                    break;
                }
                has_shape = true;
                shape = sh;
            } else {
                ok = false;
                break;
            }
        }
        if ok && has_fuel && has_dye {
            let c = component_ids();
            let mut out = tpl_new(rec.result_item, rec.result_count);
            tpl_set_nbt(
                &mut out,
                c.firework_explosion,
                Tag::compound()
                    .with("shape", Tag::String(shape.to_string()))
                    .with("colors", Tag::IntArray(colors[..color_len].to_vec()))
                    .with("fade_colors", Tag::IntArray(Vec::new()))
                    .with("has_trail", Tag::Byte(i8::from(has_trail)))
                    .with("has_twinkle", Tag::Byte(i8::from(has_twinkle))),
            );
            return Some(out);
        }
    }
    None
}

/// Vanilla `FireworkStarFadeRecipe`: 1 firework star + >=1 dye.
fn match_firework_star_fade(t: &SpecialRecipes, grid: &[ItemTemplate], non_empty: usize) -> Option<ItemTemplate> {
    if non_empty < 2 {
        return None;
    }
    for rec in &t.firework_star_fade {
        let mut target_idx: Option<usize> = None;
        let mut fade = [0i32; 9];
        let mut fade_len = 0usize;
        let mut ok = true;
        for (i, s) in grid.iter().enumerate() {
            if is_empty(s) {
                continue;
            }
            if rec.dye.contains(s.item) {
                let Some(d) = dye_color_of(t, s.item) else {
                    ok = false;
                    break;
                };
                if fade_len < fade.len() {
                    fade[fade_len] = DYE_FIREWORK[d as usize];
                    fade_len += 1;
                }
            } else if rec.target.contains(s.item) {
                if target_idx.is_some() {
                    ok = false;
                    break;
                }
                target_idx = Some(i);
            } else {
                ok = false;
                break;
            }
        }
        if ok && fade_len > 0 {
            if let Some(ti) = target_idx {
                let target = &grid[ti];
                let c = component_ids();
                let mut exp = match tpl_nbt(target, c.firework_explosion) {
                    Some(Tag::Compound(_)) => tpl_nbt(target, c.firework_explosion).cloned().unwrap_or_else(Tag::compound),
                    _ => Tag::compound()
                        .with("shape", Tag::String("small_ball".to_string()))
                        .with("colors", Tag::IntArray(Vec::new()))
                        .with("has_trail", Tag::Byte(0))
                        .with("has_twinkle", Tag::Byte(0)),
                };
                exp.put("fade_colors", Tag::IntArray(fade[..fade_len].to_vec()));
                let mut out = with_original_components(rec.result_item, rec.result_count, target);
                tpl_set_nbt(&mut out, c.firework_explosion, exp);
                return Some(out);
            }
        }
    }
    None
}

/// Vanilla `DecoratedPotRecipe`: 4 bricks/sherds at `(1,0), (0,1), (2,1), (1,2)`.
fn match_decorated_pot(t: &SpecialRecipes, width: usize, grid: &[ItemTemplate], non_empty: usize) -> Option<ItemTemplate> {
    if width != 3 || grid.len() < 9 || non_empty != 4 {
        return None;
    }
    let (back, left, right, front) = (&grid[1], &grid[3], &grid[5], &grid[7]);
    if is_empty(back) || is_empty(left) || is_empty(right) || is_empty(front) {
        return None;
    }
    for rec in &t.decorated_pot {
        if rec.back.contains(back.item)
            && rec.left.contains(left.item)
            && rec.right.contains(right.item)
            && rec.front.contains(front.item)
        {
            let mut budget = DEFAULT_NBT_BUDGET;
            let mut list = Vec::with_capacity(4);
            for s in [back, left, right, front] {
                let tpl = ItemTemplate {
                    item: s.item,
                    count: 1,
                    damage: s.damage,
                    patch: s.patch.clone(),
                };
                list.push(ComponentPatch::item_to_nbt(&tpl, &mut budget).unwrap_or_else(|| Tag::String("minecraft:brick".into())));
            }
            let c = component_ids();
            let mut out = tpl_new(rec.result_item, rec.result_count);
            tpl_set_nbt(&mut out, c.pot_decorations, Tag::List(list));
            return Some(out);
        }
    }
    None
}

/// Vanilla `BookCloningRecipe`: 1 written book (gen 0..=1) + >=1 writable book;
/// leaves the original written book in its slot.
fn match_book_cloning(t: &SpecialRecipes, grid: &[ItemTemplate], non_empty: usize) -> Option<CraftMatch> {
    if non_empty < 2 {
        return None;
    }
    let c = component_ids();
    for rec in &t.book_cloning {
        let mut source_idx: Option<usize> = None;
        let mut mat_count = 0i32;
        let mut ok = true;
        for (i, s) in grid.iter().enumerate() {
            if is_empty(s) {
                continue;
            }
            if rec.source.contains(s.item) {
                let Some(wb) = tpl_nbt(s, c.written_book_content) else {
                    ok = false;
                    break;
                };
                let gen = wb.get_int_or("generation", 0);
                if gen < rec.min_gen || gen > rec.max_gen || source_idx.is_some() {
                    ok = false;
                    break;
                }
                source_idx = Some(i);
            } else if rec.material.contains(s.item) {
                mat_count += 1;
            } else {
                ok = false;
                break;
            }
        }
        if ok && mat_count > 0 {
            if let Some(si) = source_idx {
                let source = &grid[si];
                let Some(wb) = tpl_nbt(source, c.written_book_content) else { continue };
                let mut copied = wb.clone();
                let next_gen = wb.get_int_or("generation", 0) + 1;
                copied.put("generation", Tag::Int(next_gen));
                let mut out = with_original_components(rec.result_item, rec.result_count + mat_count - 1, source);
                tpl_set_nbt(&mut out, c.written_book_content, copied);
                return Some(CraftMatch { result: out, book_clone_source: Some(si) });
            }
        }
    }
    None
}

/// Vanilla `TransmuteRecipe`: preserves all components from `input`, supports
/// `material_count` bounds & `add_material_count_to_result`, and rejects no-op
/// single-item transmutes (`isSameItemSameComponents`).
fn match_transmute(t: &SpecialRecipes, grid: &[ItemTemplate], non_empty: usize) -> Option<ItemTemplate> {
    if non_empty < 2 {
        return None;
    }
    for rec in &t.transmute {
        if non_empty < rec.min_mat + 1 || non_empty > rec.max_mat + 1 {
            continue;
        }
        let mut input_idx: Option<usize> = None;
        let mut mat_count = 0usize;
        let mut ok = true;
        for (i, s) in grid.iter().enumerate() {
            if is_empty(s) {
                continue;
            }
            if rec.input.contains(s.item) {
                if input_idx.is_some() {
                    ok = false;
                    break;
                }
                input_idx = Some(i);
            } else if rec.material.contains(s.item) {
                mat_count += 1;
                if mat_count > rec.max_mat {
                    ok = false;
                    break;
                }
            } else {
                ok = false;
                break;
            }
        }
        if !ok || mat_count < rec.min_mat || mat_count > rec.max_mat {
            continue;
        }
        let Some(ii) = input_idx else { continue };
        let input = &grid[ii];
        let out_item = rec.result_item.unwrap_or(input.item);
        let out_count = if rec.add_material_count {
            rec.result_count + mat_count as i32
        } else {
            rec.result_count
        };
        let out = with_original_components(out_item, out_count, input);
        if is_empty(&out) {
            continue;
        }
        if out_count == 1 && tpl_same_kind(input, &out) {
            continue;
        }
        return Some(out);
    }
    None
}

/// Vanilla `BannerDuplicateRecipe`: copy a patterned banner (1..=6 layers) onto a blank banner
/// of the same color; leaves the original patterned banner as a count-1 remainder.
fn match_banner_duplicate(t: &SpecialRecipes, grid: &[ItemTemplate], non_empty: usize) -> Option<CraftMatch> {
    if non_empty != 2 {
        return None;
    }
    for rec in &t.banner_duplicate {
        let mut color: Option<u8> = None;
        let mut source_idx: Option<usize> = None;
        let mut has_target = false;
        let mut ok = true;
        for (i, s) in grid.iter().enumerate() {
            if is_empty(s) {
                continue;
            }
            if !rec.banner.contains(s.item) {
                ok = false;
                break;
            }
            let Some(col) = banner_color_of(t, s.item) else {
                ok = false;
                break;
            };
            match color {
                None => color = Some(col),
                Some(prev) if prev != col => {
                    ok = false;
                    break;
                }
                _ => {}
            }
            let pat_count = banner_pattern_count(s);
            if pat_count > 6 {
                ok = false;
                break;
            }
            if pat_count > 0 {
                if source_idx.is_some() {
                    ok = false;
                    break;
                }
                source_idx = Some(i);
            } else {
                if has_target {
                    ok = false;
                    break;
                }
                has_target = true;
            }
        }
        if ok && has_target {
            if let Some(si) = source_idx {
                let out = with_original_components(rec.result_item, rec.result_count, &grid[si]);
                return Some(CraftMatch { result: out, book_clone_source: Some(si) });
            }
        }
    }
    None
}

fn is_exploration_map(map: &ItemTemplate) -> bool {
    let c = component_ids();
    if tpl_is_removed(map, c.map_decorations) {
        return false;
    }
    let Some(Tag::Compound(decs)) = tpl_nbt(map, c.map_decorations) else {
        return false;
    };
    for (_, entry) in decs {
        if let Some(ty) = entry.get_str("type") {
            let short = ty.strip_prefix("minecraft:").unwrap_or(ty);
            let non_exploration = matches!(
                short,
                "player"
                    | "frame"
                    | "red_marker"
                    | "blue_marker"
                    | "player_off_map"
                    | "player_off_limits"
            ) || short.starts_with("banner_");
            if !non_exploration {
                return true;
            }
        }
    }
    false
}

/// Vanilla `MapExtendingRecipe`: 8 paper surrounding a `filled_map` (with `map_id`) in a 3x3 grid;
/// validates non-exploration map (and `!locked && scale < 4` when `map_info` is supplied),
/// and sets `minecraft:map_post_processing = SCALE (1)`.
fn match_map_extending(
    t: &SpecialRecipes,
    width: usize,
    grid: &[ItemTemplate],
    non_empty: usize,
    map_info: Option<&dyn Fn(i32) -> Option<MapExtendInfo>>,
) -> Option<ItemTemplate> {
    if width != 3 || grid.len() < 9 || non_empty != 9 {
        return None;
    }
    let center = &grid[4];
    let c = component_ids();
    if is_empty(center) || tpl_is_removed(center, c.map_id) {
        return None;
    }
    let map_id = match tpl_nbt(center, c.map_id) {
        Some(Tag::Int(id)) => *id,
        _ => return None,
    };
    if is_exploration_map(center) {
        return None;
    }
    if let Some(lookup) = map_info {
        let info = lookup(map_id)?;
        if info.locked || info.scale >= 4 {
            return None;
        }
    }
    for rec in &t.map_extending {
        if !rec.map.contains(center.item) {
            continue;
        }
        let mut ok = true;
        for (i, s) in grid.iter().take(9).enumerate() {
            if i == 4 {
                continue;
            }
            if !rec.material.contains(s.item) {
                ok = false;
                break;
            }
        }
        if ok {
            let out_item = rec.result_item.unwrap_or(center.item);
            let mut out = with_original_components(out_item, rec.result_count, center);
            tpl_set_nbt(&mut out, c.map_post_processing, Tag::Int(1));
            return Some(out);
        }
    }
    None
}

/// Vanilla `ShieldDecorationRecipe`: apply a banner's base color and `banner_patterns`
/// to an undecorated shield (rejects shields that already have non-empty `banner_patterns`).
fn match_shield_decoration(t: &SpecialRecipes, grid: &[ItemTemplate], non_empty: usize) -> Option<ItemTemplate> {
    if non_empty != 2 {
        return None;
    }
    let c = component_ids();
    for rec in &t.shield_decoration {
        let mut banner_slot: Option<(usize, u8)> = None;
        let mut target_idx: Option<usize> = None;
        let mut ok = true;
        for (i, s) in grid.iter().enumerate() {
            if is_empty(s) {
                continue;
            }
            if rec.banner.contains(s.item) {
                let Some(col) = banner_color_of(t, s.item) else {
                    ok = false;
                    break;
                };
                if banner_slot.is_some() {
                    ok = false;
                    break;
                }
                banner_slot = Some((i, col));
            } else if rec.target.contains(s.item) {
                if target_idx.is_some() || banner_pattern_count(s) > 0 {
                    ok = false;
                    break;
                }
                target_idx = Some(i);
            } else {
                ok = false;
                break;
            }
        }
        if ok {
            if let (Some((bi, col)), Some(ti)) = (banner_slot, target_idx) {
                let banner = &grid[bi];
                let target = &grid[ti];
                let mut out = with_original_components(rec.result_item, rec.result_count, target);
                if !tpl_is_removed(banner, c.banner_patterns) {
                    if let Some(pat) = tpl_nbt(banner, c.banner_patterns) {
                        tpl_set_nbt(&mut out, c.banner_patterns, pat.clone());
                    } else {
                        tpl_clear_component(&mut out, c.banner_patterns);
                    }
                } else {
                    tpl_clear_component(&mut out, c.banner_patterns);
                }
                tpl_set_nbt(&mut out, c.base_color, Tag::String(DYE_COLORS[col as usize].to_string()));
                return Some(out);
            }
        }
    }
    None
}

/// Matches any vanilla 26.3 special or transmute crafting recipe on a `width x width` grid.
/// Exact Vanilla 26.3 `Item.getCraftingRemainder()` (`Items.java`):
/// `water_bucket`/`lava_bucket`/`milk_bucket` -> `bucket`;
/// `dragon_breath`/`honey_bottle` -> `glass_bottle`.
#[inline]
pub fn crafting_remainder(item: u32) -> Option<u32> {
    static REM: OnceLock<Vec<u32>> = OnceLock::new();
    let table = REM.get_or_init(|| {
        let items = &rine_data::get().items.items;
        let bucket = item_id("minecraft:bucket").unwrap_or(0);
        let bottle = item_id("minecraft:glass_bottle").unwrap_or(0);
        items
            .iter()
            .map(|it| match it.name.as_str() {
                "minecraft:water_bucket" | "minecraft:lava_bucket" | "minecraft:milk_bucket" => bucket,
                "minecraft:dragon_breath" | "minecraft:honey_bottle" => bottle,
                _ => 0,
            })
            .collect()
    });
    table.get(item as usize).copied().filter(|&id| id != 0)
}

pub fn match_special(width: usize, grid: &[ItemTemplate]) -> Option<CraftMatch> {
    match_special_inner(width, grid, None)
}

pub fn match_special_with_map(
    width: usize,
    grid: &[ItemTemplate],
    map_info: impl Fn(i32) -> Option<MapExtendInfo>,
) -> Option<CraftMatch> {
    match_special_inner(width, grid, Some(&map_info))
}

fn match_special_inner(
    width: usize,
    grid: &[ItemTemplate],
    map_info: Option<&dyn Fn(i32) -> Option<MapExtendInfo>>,
) -> Option<CraftMatch> {
    let non_empty = grid.iter().filter(|s| !is_empty(s)).count();
    if non_empty < 2 {
        return None;
    }
    let t = recipes();
    if let Some(res) = match_transmute(t, grid, non_empty) {
        return Some(CraftMatch { result: res, book_clone_source: None });
    }
    if let Some(res) = match_dye(t, grid, non_empty) {
        return Some(CraftMatch { result: res, book_clone_source: None });
    }
    if let Some(res) = match_imbue(t, width, grid, non_empty) {
        return Some(CraftMatch { result: res, book_clone_source: None });
    }
    if let Some(res) = match_firework_rocket(t, grid, non_empty) {
        return Some(CraftMatch { result: res, book_clone_source: None });
    }
    if let Some(res) = match_firework_star(t, grid, non_empty) {
        return Some(CraftMatch { result: res, book_clone_source: None });
    }
    if let Some(res) = match_firework_star_fade(t, grid, non_empty) {
        return Some(CraftMatch { result: res, book_clone_source: None });
    }
    if let Some(res) = match_decorated_pot(t, width, grid, non_empty) {
        return Some(CraftMatch { result: res, book_clone_source: None });
    }
    if let Some(m) = match_book_cloning(t, grid, non_empty) {
        return Some(m);
    }
    if let Some(m) = match_banner_duplicate(t, grid, non_empty) {
        return Some(m);
    }
    if let Some(res) = match_map_extending(t, width, grid, non_empty, map_info) {
        return Some(CraftMatch { result: res, book_clone_source: None });
    }
    if let Some(res) = match_shield_decoration(t, grid, non_empty) {
        return Some(CraftMatch { result: res, book_clone_source: None });
    }
    if let Some(res) = match_repair(t, grid, non_empty) {
        return Some(CraftMatch { result: res, book_clone_source: None });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::ContainerContents;

    fn st(name: &str, count: i32) -> ItemTemplate {
        tpl_new(item_id(name).expect(name), count)
    }

    #[test]
    fn dye_leather_armor_matches_vanilla_rgb_and_preserves_components() {
        rine_data::init();
        let c = component_ids();
        let mut tunic = st("minecraft:leather_chestplate", 1);
        tunic.damage = 12;
        tpl_set_nbt(&mut tunic, c.custom_name, Tag::String("My Coat".into()));

        // Dye once with red_dye (11546150 = 0xB02E26) -> exact RGB 11546150
        let grid = [tunic.clone(), st("minecraft:red_dye", 1), EMPTY_TEMPLATE, EMPTY_TEMPLATE];
        let m = match_special(2, &grid).expect("dye recipe should match");
        assert_eq!(m.result.item, tunic.item);
        assert_eq!(m.result.damage, 12);
        assert_eq!(tpl_nbt(&m.result, c.custom_name), Some(&Tag::String("My Coat".into())));
        assert_eq!(tpl_nbt(&m.result, c.dyed_color), Some(&Tag::Int(11546150)));

        // Dye again with blue_dye (3949738 = 0x3C44AA) -> DyedItemColor.applyDyes mix
        let grid2 = [m.result.clone(), st("minecraft:blue_dye", 1), EMPTY_TEMPLATE, EMPTY_TEMPLATE];
        let m2 = match_special(2, &grid2).expect("re-dye should match");
        let expected = apply_dyes(Some(11546150), &[11]);
        assert_eq!(tpl_nbt(&m2.result, c.dyed_color), Some(&Tag::Int(expected)));
        assert_ne!(expected, 11546150);
    }

    #[test]
    fn repair_item_adds_5_percent_and_keeps_only_curses() {
        rine_data::init();
        let c = component_ids();
        let mut a = st("minecraft:iron_sword", 1); // max_damage = 250
        a.damage = 200; // remaining 50
        tpl_set_nbt(
            &mut a,
            c.enchantments,
            Tag::compound()
                .with("minecraft:sharpness", Tag::Int(3))
                .with("minecraft:vanishing_curse", Tag::Int(1)),
        );
        let mut b = st("minecraft:iron_sword", 1);
        b.damage = 150; // remaining 100
        tpl_set_nbt(
            &mut b,
            c.enchantments,
            Tag::compound().with("minecraft:unbreaking", Tag::Int(2)),
        );

        let grid = [a, b, EMPTY_TEMPLATE, EMPTY_TEMPLATE];
        let m = match_special(2, &grid).expect("repair should match");
        // remaining = 50 + 100 + (250 * 5 / 100) = 162 -> damage = 250 - 162 = 88
        assert_eq!(m.result.damage, 88);
        let ench = tpl_nbt(&m.result, c.enchantments).expect("curse kept");
        assert_eq!(ench.get_int_or("minecraft:vanishing_curse", 0), 1);
        assert_eq!(ench.get("minecraft:sharpness"), None);
        assert_eq!(ench.get("minecraft:unbreaking"), None);
    }

    #[test]
    fn imbue_tipped_arrows_copies_potion_contents() {
        rine_data::init();
        let c = component_ids();
        let mut pot = st("minecraft:lingering_potion", 1);
        tpl_set_nbt(&mut pot, c.potion_contents, Tag::compound().with("potion", Tag::String("minecraft:swiftness".into())));
        let arrow = st("minecraft:arrow", 1);
        let grid = [
            arrow.clone(), arrow.clone(), arrow.clone(),
            arrow.clone(), pot, arrow.clone(),
            arrow.clone(), arrow.clone(), arrow,
        ];
        let m = match_special(3, &grid).expect("imbue should match");
        assert_eq!(m.result.item, item_id("minecraft:tipped_arrow").unwrap());
        assert_eq!(m.result.count, 8);
        assert_eq!(
            tpl_nbt(&m.result, c.potion_contents).and_then(|t| t.get_str("potion")),
            Some("minecraft:swiftness")
        );
    }

    #[test]
    fn firework_star_fade_and_rocket_chain() {
        rine_data::init();
        let c = component_ids();
        // 1. Craft firework star: gunpowder + red_dye + gold_nugget (star) + diamond (trail)
        let star_grid = [
            st("minecraft:gunpowder", 1),
            st("minecraft:red_dye", 1),
            st("minecraft:gold_nugget", 1),
            st("minecraft:diamond", 1),
        ];
        let star = match_special(2, &star_grid).expect("firework star").result;
        let exp = tpl_nbt(&star, c.firework_explosion).expect("explosion");
        assert_eq!(exp.get_str("shape"), Some("star"));
        assert_eq!(exp.get("has_trail"), Some(&Tag::Byte(1)));
        assert_eq!(exp.get("has_twinkle"), Some(&Tag::Byte(0)));

        // 2. Add fade color: star + blue_dye
        let fade_grid = [star, st("minecraft:blue_dye", 1), EMPTY_TEMPLATE, EMPTY_TEMPLATE];
        let faded = match_special(2, &fade_grid).expect("firework fade").result;
        let fexp = tpl_nbt(&faded, c.firework_explosion).expect("faded explosion");
        assert_eq!(fexp.get_str("shape"), Some("star"));
        assert_eq!(fexp.get("fade_colors"), Some(&Tag::IntArray(vec![DYE_FIREWORK[11]])));

        // 3. Craft firework rocket: paper + 2 gunpowder + faded star -> 3 rockets, flight_duration = 2
        let rocket_grid = [
            st("minecraft:paper", 1),
            st("minecraft:gunpowder", 1),
            st("minecraft:gunpowder", 1),
            faded,
        ];
        let rocket = match_special(2, &rocket_grid).expect("firework rocket").result;
        assert_eq!(rocket.count, 3);
        let fw = tpl_nbt(&rocket, c.fireworks).expect("fireworks component");
        assert_eq!(fw.get_int_or("flight_duration", 0), 2);
        let Some(Tag::List(exps)) = fw.get("explosions") else { panic!("expected explosions list") };
        assert_eq!(exps.len(), 1);
    }

    #[test]
    fn transmute_preserves_shulker_contents_and_rejects_same_color() {
        rine_data::init();
        let c = component_ids();
        let mut shulker = st("minecraft:shulker_box", 1);
        let mut patch = ComponentPatch::default();
        patch.set_container(c.container, Arc::new(ContainerContents::from_slots(vec![Some(st("minecraft:diamond", 5))])));
        shulker.patch = Some(Arc::new(patch));

        let grid = [shulker.clone(), st("minecraft:red_dye", 1), EMPTY_TEMPLATE, EMPTY_TEMPLATE];
        let red = match_special(2, &grid).expect("shulker dye").result;
        assert_eq!(red.item, item_id("minecraft:red_shulker_box").unwrap());
        let cc = red.patch.as_deref().and_then(|p| p.get_container(c.container)).expect("container preserved");
        let inner = cc.slots()[0].as_ref().expect("diamond slot");
        assert_eq!(inner.item, item_id("minecraft:diamond").unwrap());
        assert_eq!(inner.count, 5);

        // Dyeing red_shulker_box with red_dye must be rejected (no-op transmute)
        let same_grid = [red, st("minecraft:red_dye", 1), EMPTY_TEMPLATE, EMPTY_TEMPLATE];
        assert!(match_special(2, &same_grid).is_none());
    }

    #[test]
    fn book_cloning_increments_generation_and_keeps_source_remainder() {
        rine_data::init();
        let c = component_ids();
        let mut book = st("minecraft:written_book", 1);
        tpl_set_nbt(
            &mut book,
            c.written_book_content,
            Tag::compound()
                .with("title", Tag::String("Lore".into()))
                .with("author", Tag::String("Steve".into()))
                .with("generation", Tag::Int(0))
                .with("pages", Tag::List(vec![]))
                .with("resolved", Tag::Byte(1)),
        );
        let grid = [
            book.clone(),
            st("minecraft:writable_book", 1),
            st("minecraft:writable_book", 1),
            EMPTY_TEMPLATE,
        ];
        let m = match_special(2, &grid).expect("book cloning");
        assert_eq!(m.result.count, 2);
        assert_eq!(m.book_clone_source, Some(0));
        assert_eq!(tpl_nbt(&m.result, c.written_book_content).map(|t| t.get_int_or("generation", -1)), Some(1));

        // Generation 2 ("copy of a copy") cannot be cloned further
        let mut gen2 = book;
        tpl_set_nbt(&mut gen2, c.written_book_content, Tag::compound().with("generation", Tag::Int(2)));
        let blocked = [gen2, st("minecraft:writable_book", 1), EMPTY_TEMPLATE, EMPTY_TEMPLATE];
        assert!(match_special(2, &blocked).is_none());
    }

    #[test]
    fn decorated_pot_stores_sherd_decorations() {
        rine_data::init();
        let c = component_ids();
        let brick = st("minecraft:brick", 1);
        let mut sherd = st("minecraft:angler_pottery_sherd", 1);
        tpl_set_nbt(&mut sherd, c.provides_pottery_pattern, Tag::String("minecraft:skull".into()));
        let grid = [
            EMPTY_TEMPLATE, sherd, EMPTY_TEMPLATE,
            brick.clone(), EMPTY_TEMPLATE, brick.clone(),
            EMPTY_TEMPLATE, brick, EMPTY_TEMPLATE,
        ];
        let m = match_special(3, &grid).expect("decorated pot");
        assert_eq!(m.result.item, item_id("minecraft:decorated_pot").unwrap());
        let Some(Tag::List(decs)) = tpl_nbt(&m.result, c.pot_decorations) else {
            panic!("expected pot_decorations list");
        };
        assert_eq!(decs.len(), 4);
        assert_eq!(
            decs[0]
                .get("components")
                .and_then(|t| t.get_str("minecraft:provides_pottery_pattern")),
            Some("minecraft:skull")
        );
    }

    #[test]
    fn banner_duplicate_copies_patterns_and_keeps_source_remainder() {
        rine_data::init();
        let c = component_ids();
        let patterns = Tag::List(vec![Tag::compound()
            .with("pattern", Tag::String("minecraft:stripe_bottom".into()))
            .with("color", Tag::String("white".into()))]);
        let mut patterned = st("minecraft:red_banner", 1);
        tpl_set_nbt(&mut patterned, c.banner_patterns, patterns.clone());
        let blank_red = st("minecraft:red_banner", 1);
        let blank_blue = st("minecraft:blue_banner", 1);

        let grid = [patterned.clone(), blank_red.clone(), EMPTY_TEMPLATE, EMPTY_TEMPLATE];
        let m = match_special(2, &grid).expect("banner duplicate should match");
        assert_eq!(m.result.item, patterned.item);
        assert_eq!(m.result.count, 1);
        assert_eq!(m.book_clone_source, Some(0));
        assert_eq!(tpl_nbt(&m.result, c.banner_patterns), Some(&patterns));

        // Different color rejected
        let diff_color = [patterned.clone(), blank_blue, EMPTY_TEMPLATE, EMPTY_TEMPLATE];
        assert!(match_special(2, &diff_color).is_none());

        // Two blank banners rejected
        let two_blank = [blank_red.clone(), blank_red.clone(), EMPTY_TEMPLATE, EMPTY_TEMPLATE];
        assert!(match_special(2, &two_blank).is_none());

        // Two patterned banners rejected
        let two_pat = [patterned.clone(), patterned, EMPTY_TEMPLATE, EMPTY_TEMPLATE];
        assert!(match_special(2, &two_pat).is_none());

        // > 6 patterns rejected
        let mut seven_pat = st("minecraft:red_banner", 1);
        let seven = Tag::List(vec![
            Tag::compound()
                .with("pattern", Tag::String("minecraft:base".into()))
                .with("color", Tag::String("white".into()));
            7
        ]);
        tpl_set_nbt(&mut seven_pat, c.banner_patterns, seven);
        let too_many = [seven_pat, blank_red, EMPTY_TEMPLATE, EMPTY_TEMPLATE];
        assert!(match_special(2, &too_many).is_none());
    }

    #[test]
    fn map_extending_sets_scale_post_processing() {
        rine_data::init();
        let c = component_ids();
        let mut filled = st("minecraft:filled_map", 1);
        tpl_set_nbt(&mut filled, c.map_id, Tag::Int(42));
        let paper = st("minecraft:paper", 1);
        let grid = [
            paper.clone(), paper.clone(), paper.clone(),
            paper.clone(), filled, paper.clone(),
            paper.clone(), paper.clone(), paper.clone(),
        ];
        let m = match_special(3, &grid).expect("map extending should match");
        assert_eq!(m.result.item, item_id("minecraft:filled_map").unwrap());
        assert_eq!(m.result.count, 1);
        assert_eq!(tpl_nbt(&m.result, c.map_id), Some(&Tag::Int(42)));
        assert_eq!(tpl_nbt(&m.result, c.map_post_processing), Some(&Tag::Int(1)));

        // Without map_id must not match
        let no_id = st("minecraft:filled_map", 1);
        let grid_no_id = [
            paper.clone(), paper.clone(), paper.clone(),
            paper.clone(), no_id, paper.clone(),
            paper.clone(), paper.clone(), paper,
        ];
        assert!(match_special(3, &grid_no_id).is_none());
    }

    #[test]
    fn shield_decoration_applies_base_color_and_patterns() {
        rine_data::init();
        let c = component_ids();
        let patterns = Tag::List(vec![Tag::compound()
            .with("pattern", Tag::String("minecraft:creeper".into()))
            .with("color", Tag::String("yellow".into()))]);
        let mut banner = st("minecraft:blue_banner", 1);
        tpl_set_nbt(&mut banner, c.banner_patterns, patterns.clone());
        let mut shield = st("minecraft:shield", 1);
        shield.damage = 17;
        tpl_set_nbt(&mut shield, c.custom_name, Tag::String("Aegis".into()));

        let grid = [shield, banner.clone(), EMPTY_TEMPLATE, EMPTY_TEMPLATE];
        let m = match_special(2, &grid).expect("shield decoration should match");
        assert_eq!(m.result.item, item_id("minecraft:shield").unwrap());
        assert_eq!(m.result.damage, 17);
        assert_eq!(tpl_nbt(&m.result, c.custom_name), Some(&Tag::String("Aegis".into())));
        assert_eq!(tpl_nbt(&m.result, c.base_color), Some(&Tag::String("blue".into())));
        assert_eq!(tpl_nbt(&m.result, c.banner_patterns), Some(&patterns));

        // Already patterned shield must be rejected
        let already = [m.result, banner, EMPTY_TEMPLATE, EMPTY_TEMPLATE];
        assert!(match_special(2, &already).is_none());
    }

    #[test]
    fn map_cloning_transmute_preserves_map_id_and_scales_count() {
        rine_data::init();
        let c = component_ids();
        let mut filled = st("minecraft:filled_map", 1);
        tpl_set_nbt(&mut filled, c.map_id, Tag::Int(7));
        let empty_map = st("minecraft:map", 1);

        // 2x2 grid: 1 filled_map + 1 map -> 2 filled_maps with map_id=7
        let grid2 = [filled.clone(), empty_map.clone(), EMPTY_TEMPLATE, EMPTY_TEMPLATE];
        let m2 = match_special(2, &grid2).expect("map cloning 2x2");
        assert_eq!(m2.result.item, filled.item);
        assert_eq!(m2.result.count, 2);
        assert_eq!(tpl_nbt(&m2.result, c.map_id), Some(&Tag::Int(7)));

        // 2x2 grid: 1 filled_map + 3 maps -> 4 filled_maps with map_id=7
        let grid4 = [filled, empty_map.clone(), empty_map.clone(), empty_map];
        let m4 = match_special(2, &grid4).expect("map cloning 4x");
        assert_eq!(m4.result.count, 4);
        assert_eq!(tpl_nbt(&m4.result, c.map_id), Some(&Tag::Int(7)));
    }

    #[test]
    fn crafting_remainder_matches_vanilla_items_and_banner_duplicate() {
        rine_data::init();
        let bucket = item_id("minecraft:bucket").unwrap();
        let bottle = item_id("minecraft:glass_bottle").unwrap();
        assert_eq!(crafting_remainder(item_id("minecraft:milk_bucket").unwrap()), Some(bucket));
        assert_eq!(crafting_remainder(item_id("minecraft:water_bucket").unwrap()), Some(bucket));
        assert_eq!(crafting_remainder(item_id("minecraft:lava_bucket").unwrap()), Some(bucket));
        assert_eq!(crafting_remainder(item_id("minecraft:honey_bottle").unwrap()), Some(bottle));
        assert_eq!(crafting_remainder(item_id("minecraft:dragon_breath").unwrap()), Some(bottle));
        assert_eq!(crafting_remainder(item_id("minecraft:diamond").unwrap()), None);
        assert_eq!(crafting_remainder(item_id("minecraft:axolotl_bucket").unwrap()), None);
    }

    #[test]
    fn map_extending_rejects_locked_max_scale_and_exploration_maps() {
        rine_data::init();
        let c = component_ids();
        let paper = st("minecraft:paper", 1);
        let mut map = st("minecraft:filled_map", 1);
        tpl_set_nbt(&mut map, c.map_id, Tag::Int(5));

        let make_grid = |center: ItemTemplate| {
            [
                paper.clone(), paper.clone(), paper.clone(),
                paper.clone(), center,        paper.clone(),
                paper.clone(), paper.clone(), paper.clone(),
            ]
        };

        // Normal unlocked scale-1 map extends
        let ok = match_special_with_map(3, &make_grid(map.clone()), |id| {
            (id == 5).then_some(MapExtendInfo { scale: 1, locked: false })
        });
        assert!(ok.is_some());
        assert_eq!(tpl_nbt(&ok.unwrap().result, c.map_post_processing), Some(&Tag::Int(1)));

        // Scale 4 rejected
        assert!(match_special_with_map(3, &make_grid(map.clone()), |_| Some(MapExtendInfo { scale: 4, locked: false })).is_none());
        // Locked rejected
        assert!(match_special_with_map(3, &make_grid(map.clone()), |_| Some(MapExtendInfo { scale: 0, locked: true })).is_none());
        // Missing map data rejected
        assert!(match_special_with_map(3, &make_grid(map.clone()), |_| None).is_none());

        // Exploration map rejected even without map_info
        let mut exp_map = map.clone();
        tpl_set_nbt(
            &mut exp_map,
            c.map_decorations,
            Tag::compound().with("+", Tag::compound().with("type", Tag::String("minecraft:mansion".into()))),
        );
        assert!(match_special(3, &make_grid(exp_map)).is_none());
    }
}
