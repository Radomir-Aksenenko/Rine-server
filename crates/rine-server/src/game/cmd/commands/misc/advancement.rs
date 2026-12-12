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
use rine_protocol::text::{hover_text, Text};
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

enum AdvTarget {
    Vanilla(u16),
    Custom(String),
}

fn norm_adv_id(id: &str) -> String {
    if id.contains(':') {
        id.to_string()
    } else {
        format!("minecraft:{id}")
    }
}

fn lookup_adv(g: &Game, id: &str) -> CmdResult<AdvTarget> {
    let norm = norm_adv_id(id);
    if g.cs.datapack.advancements.contains_key(&norm) {
        return Ok(AdvTarget::Custom(norm));
    }
    if let Some(idx) = advancements::registry().by_id(id) {
        return Ok(AdvTarget::Vanilla(idx));
    }
    Err(CmdError::tr("advancement.advancementNotFound", vec![Text::plain(id.to_string())]))
}

fn json_text_simple(v: &Value) -> Text {
    match v {
        Value::String(s) => Text::plain(s.clone()),
        Value::Object(map) => {
            let mut t = if let Some(tr) = map.get("translate").and_then(Value::as_str) {
                let with = map
                    .get("with")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().map(json_text_simple).collect())
                    .unwrap_or_default();
                Text::tr(tr.to_string(), with)
            } else if let Some(txt) = map.get("text").and_then(Value::as_str) {
                Text::plain(txt.to_string())
            } else {
                Text::empty()
            };
            if let Some(col) = map.get("color").and_then(Value::as_str) {
                t = t.color(col.to_string());
            }
            if let Some(extra) = map.get("extra").and_then(Value::as_array) {
                for e in extra {
                    t = t.push(json_text_simple(e));
                }
            }
            t
        }
        _ => Text::empty(),
    }
}

fn custom_decorated_name(id: &str, def: &Value) -> Text {
    let Some(d) = def.get("display").and_then(Value::as_object) else {
        return Text::plain(id);
    };
    let frame = d.get("frame").and_then(Value::as_str).unwrap_or("task");
    let color = if frame == "challenge" { "dark_purple" } else { "green" };
    let title = d.get("title").map(json_text_simple).unwrap_or_else(|| Text::plain(id));
    let desc = d.get("description").map(json_text_simple).unwrap_or_else(Text::empty);
    let tooltip = title.clone().color(color).push(Text::plain("\n")).push(desc);
    let inner = title.on_hover(hover_text(&tooltip));
    Text::tr("chat.square_brackets", vec![inner]).color(color)
}

fn collect_custom_mode(
    advs: &AHashMap<String, Value>,
    target: &str,
    include_parents: bool,
    include_children: bool,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = AHashSet::new();
    if include_parents {
        let mut cur = advs
            .get(target)
            .and_then(|v| v.get("parent"))
            .and_then(Value::as_str)
            .map(norm_adv_id);
        while let Some(p) = cur {
            if !advs.contains_key(&p) || !seen.insert(p.clone()) {
                break;
            }
            out.push(p.clone());
            cur = advs
                .get(&p)
                .and_then(|v| v.get("parent"))
                .and_then(Value::as_str)
                .map(norm_adv_id);
        }
    }
    if seen.insert(target.to_string()) {
        out.push(target.to_string());
    }
    if include_children {
        let mut queue = vec![target.to_string()];
        while let Some(parent_id) = queue.pop() {
            for (cid, cdef) in advs {
                let matches_parent = cdef
                    .get("parent")
                    .and_then(Value::as_str)
                    .is_some_and(|p| norm_adv_id(p) == parent_id);
                if matches_parent && seen.insert(cid.clone()) {
                    out.push(cid.clone());
                    queue.push(cid.clone());
                }
            }
        }
    }
    out
}

fn revoke_custom_criterion(
    prog: &mut AHashMap<Uuid, AHashMap<String, AHashSet<String>>>,
    uuid: Uuid,
    id: &str,
    crit: &str,
) -> bool {
    prog.get_mut(&uuid)
        .and_then(|m| m.get_mut(id))
        .is_some_and(|set| set.remove(crit))
}

fn grant_custom_all(g: &mut Game, uuid: Uuid, id: &str) -> bool {
    if g.cs.datapack.is_custom_adv_done(uuid, id) == Some(true) {
        return false;
    }
    let crits: Vec<String> = g
        .cs
        .datapack
        .advancements
        .get(id)
        .and_then(|d| d.get("criteria"))
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let mut changed = false;
    for c in crits {
        changed |= g.cs.datapack.grant_custom_criterion(uuid, id, &c);
    }
    changed
}

fn revoke_custom_all(g: &mut Game, uuid: Uuid, id: &str) -> bool {
    g.cs.datapack
        .custom_adv_progress
        .get_mut(&uuid)
        .and_then(|m| m.remove(id))
        .is_some_and(|set| !set.is_empty())
}

fn finish_custom_advancements(
    g: &mut Game,
    slot: usize,
    changed_ids: &[String],
    completed_ids: &[String],
    show_toasts: bool,
) {
    let show_msgs = g.rules.bool("show_advancement_messages");
    let mut rewards_list = Vec::new();
    let mut announcements = Vec::new();
    for cid in completed_ids {
        let Some(def) = g.cs.datapack.advancements.get(cid) else { continue };
        if let Some(rw) = def.get("rewards") {
            let parsed = crate::advancements::AdvancementRewards::parse_json(rw);
            if parsed.experience > 0
                || !parsed.loot.is_empty()
                || !parsed.recipes.is_empty()
                || parsed.function.is_some()
            {
                rewards_list.push(parsed);
            }
        }
        if show_toasts && show_msgs {
            if let Some(disp) = def.get("display").and_then(Value::as_object) {
                let announce = disp.get("announce_to_chat").and_then(Value::as_bool).unwrap_or(true);
                if announce {
                    let frame = disp.get("frame").and_then(Value::as_str).unwrap_or("task");
                    let key = format!(
                        "chat.type.advancement.{}",
                        match frame {
                            "challenge" => "challenge",
                            "goal" => "goal",
                            _ => "task",
                        }
                    );
                    let pname = crate::game::cmd::feedback::player_display_name(g, slot);
                    announcements.push(Text::tr(key, vec![pname, custom_decorated_name(cid, def)]));
                }
            }
        }
    }
    for rw in &rewards_list {
        g.grant_advancement_rewards(slot, rw);
    }
    let pkt = g
        .players
        .get(slot)
        .and_then(|p| p.as_ref())
        .map(|p| {
            g.cs.datapack.encode_custom_advancement_delta(
                p.uuid,
                changed_ids,
                show_toasts && !completed_ids.is_empty(),
            )
        });
    if let (Some(pkt), Some(p)) = (pkt, g.player(slot)) {
        p.send(pkt);
    }
    for msg in announcements {
        g.broadcast_msg(&msg);
    }
}

fn criterion_msg_keys(grant: bool) -> (&'static str, &'static str, &'static str, &'static str) {
    if grant {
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
    }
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
    let target = lookup_adv(x.g, &id)?;
    let grant = action(x) == "grant";
    let reg = advancements::registry();

    let custom_id = match target {
        AdvTarget::Vanilla(v) => return advancement_vanilla(x, &slots, v, &id, grant, reg),
        AdvTarget::Custom(cid) => cid,
    };

    if x.has("criterion") {
        let crit_name = x.str("criterion")?.to_string();
        let def = x
            .g
            .cs
            .datapack
            .advancements
            .get(&custom_id)
            .ok_or_else(|| CmdError::tr("advancement.advancementNotFound", vec![Text::plain(id)]))?;
        let has_crit = def
            .get("criteria")
            .and_then(Value::as_object)
            .is_some_and(|c| c.contains_key(&crit_name));
        let aname = custom_decorated_name(&custom_id, def);
        if !has_crit {
            return Err(CmdError::tr("commands.advancement.criterionNotFound", vec![aname, Text::plain(crit_name)]));
        }
        let mut t = Tracker::new();
        for &slot in &slots {
            let mut changed = false;
            let mut newly_done = Vec::new();
            if let Some(uuid) = super::uuid_of(x, slot) {
                let was_done = x.g.cs.datapack.is_custom_adv_done(uuid, &custom_id) == Some(true);
                changed = if grant {
                    x.g.cs.datapack.grant_custom_criterion(uuid, &custom_id, &crit_name)
                } else {
                    revoke_custom_criterion(&mut x.g.cs.datapack.custom_adv_progress, uuid, &custom_id, &crit_name)
                };
                if changed {
                    if !was_done && x.g.cs.datapack.is_custom_adv_done(uuid, &custom_id) == Some(true) {
                        newly_done.push(custom_id.clone());
                    }
                    finish_custom_advancements(x.g, slot, std::slice::from_ref(&custom_id), &newly_done, grant);
                }
            }
            t.track(slot, i32::from(changed));
        }
        let cname = Text::plain(crit_name);
        let (ok1, okn, err1, errn) = criterion_msg_keys(grant);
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
    let advs = collect_custom_mode(&x.g.cs.datapack.advancements, &custom_id, parents, children);
    let arg = if advs.len() == 1 {
        x.g.cs
            .datapack
            .advancements
            .get(&advs[0])
            .map(|d| custom_decorated_name(&advs[0], d))
            .unwrap_or_else(|| Text::plain(""))
    } else {
        lit(advs.len() as i32)
    };
    let mut t = Tracker::new();
    for &slot in &slots {
        let mut count = 0i32;
        let mut changed_ids = Vec::new();
        let mut newly_done = Vec::new();
        if let Some(uuid) = super::uuid_of(x, slot) {
            for adv_id in &advs {
                if grant {
                    let was_done = x.g.cs.datapack.is_custom_adv_done(uuid, adv_id) == Some(true);
                    if grant_custom_all(x.g, uuid, adv_id) {
                        count += 1;
                        changed_ids.push(adv_id.clone());
                        if !was_done && x.g.cs.datapack.is_custom_adv_done(uuid, adv_id) == Some(true) {
                            newly_done.push(adv_id.clone());
                        }
                    }
                } else if revoke_custom_all(x.g, uuid, adv_id) {
                    count += 1;
                    changed_ids.push(adv_id.clone());
                }
            }
            if count > 0 {
                finish_custom_advancements(x.g, slot, &changed_ids, &newly_done, grant);
            }
        }
        t.track(slot, count);
    }
    let (ok1, okn, err1, errn) = msg_keys(grant, advs.len() == 1);
    if t.total == 0 {
        return Err(t.fail(x, err1, errn, &[arg]));
    }
    t.send(x, None, ok1, okn, &[arg])
}

fn advancement_vanilla(
    x: &mut Ctx,
    slots: &[usize],
    target: u16,
    id: &str,
    grant: bool,
    reg: &'static advancements::Registry,
) -> CmdResult<i32> {
    if x.has("criterion") {
        let crit_name = x.str("criterion")?.to_string();
        let def = reg.get(target).ok_or_else(|| CmdError::tr("advancement.advancementNotFound", vec![Text::plain(id.to_string())]))?;
        let Some(cidx) = def.criteria_names.iter().position(|n| n == &crit_name) else {
            return Err(CmdError::tr("commands.advancement.criterionNotFound", vec![def.decorated_name(), Text::plain(crit_name)]));
        };
        let mut t = Tracker::new();
        for &slot in slots {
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
        let (ok1, okn, err1, errn) = criterion_msg_keys(grant);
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
    for &slot in slots {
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
    let reg = advancements::registry();
    let vanilla_total = reg.defs.len() as u16;
    let custom_ids: Vec<String> = x
        .g
        .cs
        .datapack
        .advancements
        .keys()
        .cloned()
        .collect();
    let vanilla_active_count = (0..vanilla_total)
        .filter(|&idx| !x.g.cs.datapack.advancements.contains_key(&reg.defs[idx as usize].id))
        .count();
    let total = vanilla_active_count + custom_ids.len();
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
        for idx in 0..vanilla_total {
            if x.g.cs.datapack.advancements.contains_key(&reg.defs[idx as usize].id) {
                continue;
            }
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
        if let Some(uuid) = super::uuid_of(x, slot) {
            let mut custom_changed = 0i32;
            let mut changed_ids = Vec::new();
            let mut newly_done = Vec::new();
            for cid in &custom_ids {
                if grant {
                    let was_done = x.g.cs.datapack.is_custom_adv_done(uuid, cid) == Some(true);
                    if grant_custom_all(x.g, uuid, cid) {
                        custom_changed += 1;
                        changed_ids.push(cid.clone());
                        if !was_done && x.g.cs.datapack.is_custom_adv_done(uuid, cid) == Some(true) {
                            newly_done.push(cid.clone());
                        }
                    }
                } else if revoke_custom_all(x.g, uuid, cid) {
                    custom_changed += 1;
                    changed_ids.push(cid.clone());
                }
            }
            if custom_changed > 0 {
                finish_custom_advancements(x.g, slot, &changed_ids, &newly_done, false);
                count += custom_changed;
            }
        }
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

    pub fn on_seen_with_custom(&mut self, dp_recipes: &AHashMap<String, Value>, uuid: Uuid, display_id: i32) {
        let cat = recipe_catalog();
        if let Some(id) = cat.by_display_id.get(&display_id) {
            self.book_mut(uuid).highlight.remove(id);
            return;
        }
        let custom_base = 100_000 + cat.entries.len() as i32;
        if display_id >= custom_base {
            let idx = (display_id - custom_base) as usize;
            let mut keys: Vec<&String> = dp_recipes.keys().filter(|id| !cat.by_id.contains_key(*id)).collect();
            keys.sort_unstable();
            if let Some(&id) = keys.get(idx) {
                self.book_mut(uuid).highlight.remove(id);
            }
        }
    }

    pub fn custom_join_packet(&self, dp_recipes: &AHashMap<String, Value>, uuid: Uuid) -> Option<bytes::BytesMut> {
        let book = self.book(uuid)?;
        if book.known.is_empty() || dp_recipes.is_empty() {
            return None;
        }
        let cat = recipe_catalog();
        let base = cat.entries.len() as i32;
        let mut custom: Vec<(&String, &Value)> = dp_recipes
            .iter()
            .filter(|(id, _)| !cat.by_id.contains_key(*id))
            .collect();
        custom.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
        let mut entries = Vec::new();
        for (offset, (id, val)) in custom.into_iter().enumerate() {
            if book.known.contains(id.as_str()) {
                if let Some(contents) = build_recipe_display_entry(100_000 + base + offset as i32, val) {
                    entries.push(RecipeBookAddEntry {
                        contents,
                        notification: false,
                        highlight: book.highlight.contains(id.as_str()),
                    });
                }
            }
        }
        (!entries.is_empty()).then(|| recipe_book_add_entries(&entries, false))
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

fn sorted_custom_recipes<'a>(g: &'a Game, cat: &VanillaRecipeCatalog) -> Vec<(&'a String, &'a Value)> {
    let mut custom: Vec<(&String, &Value)> = g
        .cs
        .datapack
        .recipes
        .iter()
        .filter(|(id, _)| !cat.by_id.contains_key(*id))
        .collect();
    custom.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
    custom
}

fn lookup_recipe_display(g: &Game, id: &str) -> Option<RecipeDisplayEntry> {
    let cat = recipe_catalog();
    if let Some(&idx) = cat.by_id.get(id) {
        return Some(cat.entries[idx].display.clone());
    }
    let base = cat.entries.len() as i32;
    for (offset, (key, val)) in sorted_custom_recipes(g, cat).into_iter().enumerate() {
        if key == id {
            return build_recipe_display_entry(100_000 + base + offset as i32, val);
        }
    }
    None
}

/// Sends initial `ClientboundRecipeBookSettingsPacket` + `ClientboundRecipeBookAddPacket(replace=false)` on join.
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
        p.send(recipe_book_add_entries(&entries, false));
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
                to_add.push(RecipeBookAddEntry {
                    contents: display.clone(),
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
                to_remove.push(display.id);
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
    let base = out.len() as i32;
    for (offset, (id, val)) in sorted_custom_recipes(g, cat).into_iter().enumerate() {
        if let Some(entry) = build_recipe_display_entry(100_000 + base + offset as i32, val) {
            out.push((id.clone(), entry));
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
