//! /advancement (`AdvancementCommands`) and /recipe (`RecipeCommand`).

use super::lit;
use super::tracker::Tracker;
use crate::advancements;
use crate::game::cmd::{Commands, Ctx};
use crate::game::Game;
use crate::net::packets::{
    recipe_book_add_entries, recipe_book_settings_packet, ItemHolderSet, RecipeBookAddEntry,
    RecipeBookSettings, RecipeBookType, RecipeDisplay, RecipeDisplayEntry, SlotDisplay,
};
use crate::out;
use crate::stack::Stack;
use ahash::{AHashMap, AHashSet};
use rine_command::{CmdError, CmdResult};
use rine_protocol::text::Text;
use serde_json::Value;
use std::sync::OnceLock;
use uuid::Uuid;

pub fn register(c: &mut Commands) {
    for action in ["grant", "revoke"] {
        for mode in ["only", "from", "until", "through"] {
            c.exec(&format!("advancement {action} targets {mode} advancement"), advancement);
        }
        c.exec(&format!("advancement {action} targets only advancement criterion"), advancement);
        c.exec(&format!("advancement {action} targets everything"), everything);
    }
    c.exec("recipe give targets recipe", recipe_give);
    c.exec("recipe give targets *", recipe_give_all);
    c.exec("recipe take targets recipe", recipe_take);
    c.exec("recipe take targets *", recipe_take_all);
}

/// `AdvancementCommands.Action` for the grant or revoke literal.
fn action(x: &Ctx) -> &'static str {
    x.lit(1)
}

fn lookup_adv(id: &str) -> CmdResult<u16> {
    advancements::registry()
        .by_id(id)
        .ok_or_else(|| CmdError::tr("advancement.advancementNotFound", vec![Text::plain(id.to_string())]))
}

fn msg_keys(grant: bool, single: bool) -> (&'static str, &'static str, &'static str, &'static str) {
    match (grant, single) {
        (true, true) => (
            "commands.advancement.grant.one.to.one.success",
            "commands.advancement.grant.one.to.many.success",
            "commands.advancement.grant.one.to.one.failure",
            "commands.advancement.grant.one.to.many.failure",
        ),
        (false, true) => (
            "commands.advancement.revoke.one.to.one.success",
            "commands.advancement.revoke.one.to.many.success",
            "commands.advancement.revoke.one.to.one.failure",
            "commands.advancement.revoke.one.to.many.failure",
        ),
        (true, false) => (
            "commands.advancement.grant.many.to.one.success",
            "commands.advancement.grant.many.to.many.success",
            "commands.advancement.grant.many.to.one.failure",
            "commands.advancement.grant.many.to.many.failure",
        ),
        (false, false) => (
            "commands.advancement.revoke.many.to.one.success",
            "commands.advancement.revoke.many.to.many.success",
            "commands.advancement.revoke.many.to.one.failure",
            "commands.advancement.revoke.many.to.many.failure",
        ),
    }
}

/// Players first (`EntityArgument.getPlayers`), then the advancement lookup.
fn advancement(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    let id = x.id("advancement")?.to_string();
    let target = lookup_adv(&id)?;
    let grant = action(x) == "grant";
    let reg = advancements::registry();

    if x.has("criterion") {
        let crit_name = x.str("criterion")?.to_string();
        let def = reg.get(target).ok_or_else(|| CmdError::tr("advancement.advancementNotFound", vec![Text::plain(id)]))?;
        let Some(cidx) = def.criteria_names.iter().position(|n| n == &crit_name) else {
            return Err(CmdError::tr("commands.advancement.criterionNotFound", vec![def.decorated_name(), Text::plain(crit_name)]));
        };
        let mut t = Tracker::new();
        for &slot in &slots {
            let mut changed = 0;
            let mut completed = Vec::new();
            if let Some(p) = x.g.player(slot) {
                if grant {
                    let (ch, comp) = p.advancements.award(target, cidx as u16);
                    if ch {
                        changed = 1;
                    }
                    if let Some(c) = comp {
                        completed.push(c);
                    }
                } else if p.advancements.revoke(target, cidx as u16) {
                    changed = 1;
                }
            }
            x.g.finish_advancements(slot, completed, true);
            t.track(slot, changed);
        }
        let cname = Text::plain(crit_name);
        let aname = def.decorated_name();
        let (ok1, okn, err1, errn) = if grant {
            (
                "commands.advancement.grant.criterion.to.one.success",
                "commands.advancement.grant.criterion.to.many.success",
                "commands.advancement.grant.criterion.to.one.failure",
                "commands.advancement.grant.criterion.to.many.failure",
            )
        } else {
            (
                "commands.advancement.revoke.criterion.to.one.success",
                "commands.advancement.revoke.criterion.to.many.success",
                "commands.advancement.revoke.criterion.to.one.failure",
                "commands.advancement.revoke.criterion.to.many.failure",
            )
        };
        if t.total == 0 {
            return Err(t.fail(x, err1, errn, &[cname, aname]));
        }
        return t.send(x, None, ok1, okn, &[cname, aname]);
    }

    let (parents, children) = match x.lit(3) {
        "from" => (false, true),
        "until" => (true, false),
        "through" => (true, true),
        _ => (false, false),
    };
    let advs = reg.collect_mode(target, parents, children);
    let mut t = Tracker::new();
    for &slot in &slots {
        let mut count = 0i32;
        let mut completed = Vec::new();
        for &idx in &advs {
            if let Some(p) = x.g.player(slot) {
                if grant {
                    let (ch, comp) = p.advancements.grant_all(idx);
                    if ch {
                        count += 1;
                    }
                    if let Some(c) = comp {
                        completed.push(c);
                    }
                } else if p.advancements.revoke_all(idx) {
                    count += 1;
                }
            }
        }
        x.g.finish_advancements(slot, completed, true);
        t.track(slot, count);
    }
    let (ok1, okn, err1, errn) = msg_keys(grant, advs.len() == 1);
    let arg = if advs.len() == 1 {
        reg.get(advs[0]).map(advancements::AdvDef::decorated_name).unwrap_or_else(|| Text::plain(""))
    } else {
        lit(advs.len() as i32)
    };
    if t.total == 0 {
        return Err(t.fail(x, err1, errn, &[arg]));
    }
    t.send(x, None, ok1, okn, &[arg])
}

/// `perform(..., everything)`: operates on every advancement in the registry.
fn everything(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    let grant = action(x) == "grant";
    let show_toasts = !grant;
    let total = advancements::registry().defs.len() as u16;
    let mut t = Tracker::new();
    for &slot in &slots {
        let mut count = 0i32;
        let mut completed = Vec::new();
        if !show_toasts {
            if let Some(p) = x.g.player(slot) {
                if let Some(pkt) = p.advancements.flush_packet(true) {
                    p.send(pkt);
                }
            }
        }
        for idx in 0..total {
            if let Some(p) = x.g.player(slot) {
                if grant {
                    let (ch, comp) = p.advancements.grant_all(idx);
                    if ch {
                        count += 1;
                    }
                    if let Some(c) = comp {
                        completed.push(c);
                    }
                } else if p.advancements.revoke_all(idx) {
                    count += 1;
                }
            }
        }
        x.g.finish_advancements(slot, completed, show_toasts);
        t.track(slot, count);
    }
    let (ok1, okn, err1, errn) = msg_keys(grant, false);
    let n = lit(total as i32);
    if t.total == 0 {
        return Err(t.fail(x, err1, errn, &[n]));
    }
    t.send(x, None, ok1, okn, &[n])
}

// ---------------------------------------------------------------------------
// ServerRecipeBook & /recipe (`RecipeCommand`, `ServerRecipeBook`)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct VanillaRecipeInfo {
    id: String,
    display: RecipeDisplayEntry,
}

struct VanillaRecipeCatalog {
    entries: Vec<VanillaRecipeInfo>,
    by_id: AHashMap<String, usize>,
    by_display_id: AHashMap<i32, String>,
}

static RECIPE_CATALOG: OnceLock<VanillaRecipeCatalog> = OnceLock::new();

fn is_special_recipe_type(ty: &str) -> bool {
    let short = ty.strip_prefix("minecraft:").unwrap_or(ty);
    short.starts_with("crafting_special_")
}

fn slot_display_from_ingredient(v: &Value) -> SlotDisplay {
    match v {
        Value::String(s) => {
            if let Some(tag) = s.strip_prefix('#') {
                let norm = if tag.contains(':') { tag.to_string() } else { format!("minecraft:{tag}") };
                SlotDisplay::Tag(ItemHolderSet::Tag(norm))
            } else {
                let norm = if s.contains(':') { s.to_string() } else { format!("minecraft:{s}") };
                rine_data::get()
                    .registries
                    .id("minecraft:item", &norm)
                    .map(|id| SlotDisplay::Item(id as i32))
                    .unwrap_or(SlotDisplay::Empty)
            }
        }
        Value::Array(arr) => {
            let items: Vec<SlotDisplay> = arr.iter().map(slot_display_from_ingredient).collect();
            if items.is_empty() {
                SlotDisplay::Empty
            } else if items.len() == 1 {
                items.into_iter().next().unwrap_or(SlotDisplay::Empty)
            } else {
                SlotDisplay::Composite(items)
            }
        }
        Value::Object(map) => {
            if let Some(s) = map.get("item").and_then(Value::as_str) {
                return slot_display_from_ingredient(&Value::String(s.to_string()));
            }
            if let Some(s) = map.get("tag").and_then(Value::as_str) {
                return slot_display_from_ingredient(&Value::String(format!("#{s}")));
            }
            SlotDisplay::Empty
        }
        _ => SlotDisplay::Empty,
    }
}

fn result_slot_display(v: &Value) -> SlotDisplay {
    let Some(res) = v.get("result") else {
        return SlotDisplay::Empty;
    };
    let (id_str, count) = match res {
        Value::String(s) => (s.as_str(), 1),
        Value::Object(o) => {
            let id = o.get("id").and_then(Value::as_str).unwrap_or("minecraft:air");
            let cnt = o.get("count").and_then(Value::as_i64).unwrap_or(1).clamp(1, 99) as i32;
            (id, cnt)
        }
        _ => return SlotDisplay::Empty,
    };
    let norm = if id_str.contains(':') { id_str.to_string() } else { format!("minecraft:{id_str}") };
    match rine_data::get().registries.id("minecraft:item", &norm) {
        Some(item) if count > 1 => SlotDisplay::ItemStack(Stack::new(item, count)),
        Some(item) => SlotDisplay::Item(item as i32),
        None => SlotDisplay::Empty,
    }
}

fn item_slot_by_name(name: &str) -> SlotDisplay {
    rine_data::get()
        .registries
        .id("minecraft:item", name)
        .map(|id| SlotDisplay::Item(id as i32))
        .unwrap_or(SlotDisplay::Empty)
}

fn category_id_for_recipe(ty: &str, v: &Value) -> i32 {
    let short_ty = ty.strip_prefix("minecraft:").unwrap_or(ty);
    let cat = v.get("category").and_then(Value::as_str).unwrap_or("misc");
    let key = match short_ty {
        "smelting" => match cat {
            "food" => "minecraft:furnace_food",
            "blocks" => "minecraft:furnace_blocks",
            _ => "minecraft:furnace_misc",
        },
        "blasting" => match cat {
            "blocks" => "minecraft:blast_furnace_blocks",
            _ => "minecraft:blast_furnace_misc",
        },
        "smoking" => "minecraft:smoker_food",
        "campfire_cooking" => "minecraft:campfire",
        "stonecutting" => "minecraft:stonecutter",
        "smithing_transform" | "smithing_trim" => "minecraft:smithing",
        _ => match cat {
            "building" => "minecraft:crafting_building_blocks",
            "redstone" => "minecraft:crafting_redstone",
            "equipment" => "minecraft:crafting_equipment",
            _ => "minecraft:crafting_misc",
        },
    };
    rine_data::get()
        .registries
        .id("minecraft:recipe_book_category", key)
        .unwrap_or(0) as i32
}

fn build_recipe_display_entry(display_id: i32, v: &Value) -> Option<RecipeDisplayEntry> {
    let ty = v.get("type").and_then(Value::as_str)?;
    if is_special_recipe_type(ty) {
        return None;
    }
    let short = ty.strip_prefix("minecraft:").unwrap_or(ty);
    let result = result_slot_display(v);
    let display = match short {
        "crafting_shaped" => {
            let pattern = v.get("pattern").and_then(Value::as_array);
            let key_map = v.get("key").and_then(Value::as_object);
            let height = pattern.map_or(1, |p| p.len().max(1)) as i32;
            let width = pattern
                .and_then(|p| p.iter().filter_map(Value::as_str).map(str::len).max())
                .unwrap_or(1)
                .max(1) as i32;
            let mut ingredients = Vec::with_capacity((width * height) as usize);
            if let Some(rows) = pattern {
                for row in rows {
                    let s = row.as_str().unwrap_or("");
                    for col in 0..width as usize {
                        let ch = s.as_bytes().get(col).copied().unwrap_or(b' ') as char;
                        if ch == ' ' {
                            ingredients.push(SlotDisplay::Empty);
                        } else {
                            let k = ch.to_string();
                            let sd = key_map
                                .and_then(|km| km.get(&k))
                                .map(slot_display_from_ingredient)
                                .unwrap_or(SlotDisplay::Empty);
                            ingredients.push(sd);
                        }
                    }
                }
            }
            RecipeDisplay::CraftingShaped {
                width,
                height,
                ingredients,
                result,
                crafting_station: item_slot_by_name("minecraft:crafting_table"),
            }
        }
        "smelting" | "blasting" | "smoking" | "campfire_cooking" => {
            let station = match short {
                "blasting" => "minecraft:blast_furnace",
                "smoking" => "minecraft:smoker",
                "campfire_cooking" => "minecraft:campfire",
                _ => "minecraft:furnace",
            };
            let ing = v.get("ingredient").map(slot_display_from_ingredient).unwrap_or(SlotDisplay::Empty);
            let duration = v.get("cookingtime").and_then(Value::as_i64).unwrap_or(200) as i32;
            let experience = v.get("experience").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            RecipeDisplay::Furnace {
                ingredient: ing,
                fuel: SlotDisplay::AnyFuel,
                result,
                crafting_station: item_slot_by_name(station),
                duration,
                experience,
            }
        }
        "stonecutting" => RecipeDisplay::Stonecutter {
            input: v.get("ingredient").map(slot_display_from_ingredient).unwrap_or(SlotDisplay::Empty),
            result,
            crafting_station: item_slot_by_name("minecraft:stonecutter"),
        },
        "smithing_transform" | "smithing_trim" => RecipeDisplay::Smithing {
            template: v.get("template").map(slot_display_from_ingredient).unwrap_or(SlotDisplay::Empty),
            base: v.get("base").map(slot_display_from_ingredient).unwrap_or(SlotDisplay::Empty),
            addition: v.get("addition").map(slot_display_from_ingredient).unwrap_or(SlotDisplay::Empty),
            result,
            crafting_station: item_slot_by_name("minecraft:smithing_table"),
        },
        _ => {
            let ingredients = v
                .get("ingredients")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().map(slot_display_from_ingredient).collect())
                .unwrap_or_default();
            RecipeDisplay::CraftingShapeless {
                ingredients,
                result,
                crafting_station: item_slot_by_name("minecraft:crafting_table"),
            }
        }
    };
    Some(RecipeDisplayEntry {
        id: display_id,
        display,
        group: None,
        category_id: category_id_for_recipe(ty, v),
        crafting_requirements: None,
    })
}

fn recipe_catalog() -> &'static VanillaRecipeCatalog {
    RECIPE_CATALOG.get_or_init(|| {
        let mut entries = Vec::new();
        let mut by_id = AHashMap::new();
        let mut by_display_id = AHashMap::new();
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(rine_data::raw::RECIPES) {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_unstable();
            for key in keys {
                let Some(val) = map.get(key) else { continue };
                let display_id = entries.len() as i32;
                let norm = if key.contains(':') { key.clone() } else { format!("minecraft:{key}") };
                if let Some(entry) = build_recipe_display_entry(display_id, val) {
                    by_id.insert(norm.clone(), entries.len());
                    by_display_id.insert(display_id, norm.clone());
                    entries.push(VanillaRecipeInfo { id: norm, display: entry });
                }
            }
        }
        VanillaRecipeCatalog { entries, by_id, by_display_id }
    })
}

#[derive(Default, Clone)]
pub struct PlayerRecipeBook {
    pub known: AHashSet<String>,
    pub highlight: AHashSet<String>,
    pub settings: RecipeBookSettings,
}

/// Server-side `ServerRecipeBook` storage across all players.
#[derive(Default)]
pub struct RecipeState {
    books: AHashMap<Uuid, PlayerRecipeBook>,
}

impl RecipeState {
    pub fn book(&self, uuid: Uuid) -> Option<&PlayerRecipeBook> {
        self.books.get(&uuid)
    }

    pub fn book_mut(&mut self, uuid: Uuid) -> &mut PlayerRecipeBook {
        self.books.entry(uuid).or_default()
    }

    pub fn on_settings(&mut self, uuid: Uuid, book_type: RecipeBookType, open: bool, filtering: bool) {
        self.book_mut(uuid).settings.set(book_type, open, filtering);
    }

    pub fn on_seen(&mut self, uuid: Uuid, display_id: i32) {
        if let Some(id) = recipe_catalog().by_display_id.get(&display_id) {
            self.book_mut(uuid).highlight.remove(id);
        }
    }
}

/// All learnable recipe IDs (vanilla + reloaded datapacks), used by tab-complete and `/recipe ... *`.
pub fn all_learnable_recipes(g: &Game) -> Vec<String> {
    let cat = recipe_catalog();
    let mut ids: Vec<String> = cat.entries.iter().map(|e| e.id.clone()).collect();
    for (id, val) in &g.cs.datapack.recipes {
        if !cat.by_id.contains_key(id) {
            if let Some(ty) = val.get("type").and_then(Value::as_str) {
                if !is_special_recipe_type(ty) {
                    ids.push(id.clone());
                }
            }
        }
    }
    ids
}

fn lookup_recipe_display(g: &Game, id: &str) -> Option<RecipeDisplayEntry> {
    let cat = recipe_catalog();
    if let Some(&idx) = cat.by_id.get(id) {
        return Some(cat.entries[idx].display.clone());
    }
    if let Some(val) = g.cs.datapack.recipes.get(id) {
        // Assign deterministic display id above vanilla range.
        let mut idx = cat.entries.len() as i32;
        for key in g.cs.datapack.recipes.keys() {
            if key == id {
                return build_recipe_display_entry(idx, val);
            }
            idx += 1;
        }
    }
    None
}

/// Sends initial `ClientboundRecipeBookSettingsPacket` + `ClientboundRecipeBookAddPacket(replace=true)` on join.
pub fn send_initial_recipe_book(g: &mut Game, slot: usize) {
    let Some(uuid) = g.players.get(slot).and_then(|p| p.as_ref()).map(|p| p.uuid) else { return };
    let (settings, entries) = {
        let book = g.cs.recipes.book_mut(uuid);
        let settings = book.settings;
        let known: Vec<(String, bool)> = book
            .known
            .iter()
            .map(|id| (id.clone(), book.highlight.contains(id)))
            .collect();
        let entries: Vec<RecipeBookAddEntry> = known
            .into_iter()
            .filter_map(|(id, hl)| {
                lookup_recipe_display(g, &id).map(|contents| RecipeBookAddEntry {
                    contents,
                    notification: false,
                    highlight: hl,
                })
            })
            .collect();
        (settings, entries)
    };
    if let Some(p) = g.player(slot) {
        p.send(recipe_book_settings_packet(&settings));
        p.send(recipe_book_add_entries(&entries, true));
    }
}

fn award_recipes_to_player(g: &mut Game, slot: usize, recipes: &[(String, RecipeDisplayEntry)]) -> i32 {
    let Some(uuid) = g.players.get(slot).and_then(|p| p.as_ref()).map(|p| p.uuid) else { return 0 };
    let rcat = crate::components::recipe_book::catalog();
    let mut vanilla_keys: Vec<&str> = Vec::new();
    let mut extra: Vec<(&str, &RecipeDisplayEntry)> = Vec::new();
    for (id, display) in recipes {
        if rcat.id_of(id).is_some() {
            vanilla_keys.push(id.as_str());
        } else {
            extra.push((id.as_str(), display));
        }
    }

    let mut count = 0i32;
    let mut newly_unlocked: Vec<String> = Vec::new();
    if !vanilla_keys.is_empty() {
        if let Some(p) = g.player(slot) {
            let (added, pkt) = p.recipe_book.award_recipe_keys(&vanilla_keys, true);
            count += added.len() as i32;
            for rid in added {
                if let Some(entry) = rcat.get(rid) {
                    newly_unlocked.push(entry.key().to_string());
                }
            }
            if let Some(frame) = pkt {
                p.send(frame);
            }
        }
    }

    let mut to_add = Vec::new();
    if !extra.is_empty() {
        let book = g.cs.recipes.book_mut(uuid);
        for (id, display) in extra {
            if book.known.insert(id.to_string()) {
                book.highlight.insert(id.to_string());
                newly_unlocked.push(id.to_string());
                let mut shifted = display.clone();
                shifted.id += 100_000;
                to_add.push(RecipeBookAddEntry {
                    contents: shifted,
                    notification: true,
                    highlight: true,
                });
            }
        }
    }
    if !to_add.is_empty() {
        count += to_add.len() as i32;
        if let Some(p) = g.player(slot) {
            p.send(recipe_book_add_entries(&to_add, false));
        }
    }
    for key in &newly_unlocked {
        g.check_recipe_unlocked_advancements(slot, key);
    }
    count
}

fn remove_recipes_from_player(g: &mut Game, slot: usize, recipes: &[(String, RecipeDisplayEntry)]) -> i32 {
    let Some(uuid) = g.players.get(slot).and_then(|p| p.as_ref()).map(|p| p.uuid) else { return 0 };
    let rcat = crate::components::recipe_book::catalog();
    let mut vanilla_keys: Vec<&str> = Vec::new();
    let mut extra: Vec<(&str, &RecipeDisplayEntry)> = Vec::new();
    for (id, display) in recipes {
        if rcat.id_of(id).is_some() {
            vanilla_keys.push(id.as_str());
        } else {
            extra.push((id.as_str(), display));
        }
    }

    let mut count = 0i32;
    if !vanilla_keys.is_empty() {
        if let Some(p) = g.player(slot) {
            let (removed, pkt) = p.recipe_book.remove_recipe_keys(&vanilla_keys);
            count += removed.len() as i32;
            if let Some(frame) = pkt {
                p.send(frame);
            }
        }
    }

    let mut to_remove = Vec::new();
    if !extra.is_empty() {
        let book = g.cs.recipes.book_mut(uuid);
        for (id, display) in extra {
            if book.known.remove(id) {
                book.highlight.remove(id);
                to_remove.push(display.id + 100_000);
            }
        }
    }
    if !to_remove.is_empty() {
        count += to_remove.len() as i32;
        if let Some(p) = g.player(slot) {
            p.send(out::recipe_book_remove(&to_remove));
        }
    }
    count
}

fn collect_all_learnable_displays(g: &Game) -> Vec<(String, RecipeDisplayEntry)> {
    let cat = recipe_catalog();
    let mut out: Vec<(String, RecipeDisplayEntry)> = cat
        .entries
        .iter()
        .map(|e| (e.id.clone(), e.display.clone()))
        .collect();
    let mut next_id = out.len() as i32;
    for (id, val) in &g.cs.datapack.recipes {
        if !cat.by_id.contains_key(id) {
            if let Some(entry) = build_recipe_display_entry(next_id, val) {
                out.push((id.clone(), entry));
            }
            next_id += 1;
        }
    }
    out
}

fn recipe_give(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    let id = x.id("recipe")?.to_string();
    let Some(display) = lookup_recipe_display(x.g, &id) else {
        return Err(CmdError::tr("recipe.notFound", vec![Text::plain(id)]));
    };
    let list = [(id, display)];
    let mut t = Tracker::new();
    for slot in slots {
        let added = award_recipes_to_player(x.g, slot, &list);
        t.track(slot, added);
    }
    let total = t.total;
    t.send(
        x,
        Some("commands.recipe.give.failed"),
        "commands.recipe.give.success.single",
        "commands.recipe.give.success.multiple",
        &[lit(total)],
    )
}

fn recipe_take(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    let id = x.id("recipe")?.to_string();
    let Some(display) = lookup_recipe_display(x.g, &id) else {
        return Err(CmdError::tr("recipe.notFound", vec![Text::plain(id)]));
    };
    let list = [(id, display)];
    let mut t = Tracker::new();
    for slot in slots {
        let removed = remove_recipes_from_player(x.g, slot, &list);
        t.track(slot, removed);
    }
    let total = t.total;
    t.send(
        x,
        Some("commands.recipe.take.failed"),
        "commands.recipe.take.success.single",
        "commands.recipe.take.success.multiple",
        &[lit(total)],
    )
}

fn recipe_give_all(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    let list = collect_all_learnable_displays(x.g);
    let mut t = Tracker::new();
    for slot in slots {
        let added = award_recipes_to_player(x.g, slot, &list);
        t.track(slot, added);
    }
    let total = t.total;
    t.send(
        x,
        Some("commands.recipe.give.failed"),
        "commands.recipe.give.success.single",
        "commands.recipe.give.success.multiple",
        &[lit(total)],
    )
}

fn recipe_take_all(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    let list = collect_all_learnable_displays(x.g);
    let mut t = Tracker::new();
    for slot in slots {
        let removed = remove_recipes_from_player(x.g, slot, &list);
        t.track(slot, removed);
    }
    let total = t.total;
    t.send(
        x,
        Some("commands.recipe.take.failed"),
        "commands.recipe.take.success.single",
        "commands.recipe.take.success.multiple",
        &[lit(total)],
    )
}
