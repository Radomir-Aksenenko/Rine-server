//! /give, /clear, /enchant (`GiveCommand`, `ClearInventoryCommands`,
//! `EnchantCommand`).
//!
//! Supports full Vanilla 26.3 item components (`Stack.patch`), enchantment
//! compatibility/conflict/max-level checks for players and living entities,
//! and item predicate matching.

use crate::components;
use crate::game::cmd::{feedback, lit, select, Commands, Ctx};
use crate::game::entity;
use crate::game::player::{max_stack, Player};
use crate::stack::Stack;
use crate::game::track;
use crate::game::Game;
use rine_command::args::item::{ItemMatch, ItemPredicate, ItemTest};
use rine_command::args::Arg;
use rine_command::{CmdError, CmdResult};
use rine_protocol::nbt::Tag;
use rine_protocol::text::{hover_item, Text};
use std::f64::consts::TAU;

/// `SoundSource.PLAYERS`.
const SOUND_PLAYERS: i32 = 7;

pub fn register(c: &mut Commands) {
    c.exec("give targets item", give);
    c.exec("give targets item count", give);
    c.exec("clear", clear_self);
    c.exec("clear targets", clear_targets);
    c.exec("clear targets item", clear_item);
    c.exec("clear targets item maxCount", clear_item_max);
    c.exec("enchant targets enchantment", enchant);
    c.exec("enchant targets enchantment level", enchant);
}

/// `ItemStack.getDisplayName`: name in brackets with the item hover and components.
fn item_display_stack(s: &Stack) -> Text {
    let name = rine_data::get().items.get(s.item).map(|i| i.name.as_str()).unwrap_or("minecraft:air");
    let inner = Text::empty().push(Text::key(feedback::item_description_id(name)));
    let comps = components::patch_to_nbt(s.damage, s.patch.as_deref());
    Text::tr("chat.square_brackets", vec![inner]).color("white").on_hover(hover_item(name, 1, comps))
}

fn item_id(name: &str) -> CmdResult<u32> {
    crate::game::items::id(name).ok_or_else(|| CmdError::tr("argument.item.id.invalid", vec![lit(name)]))
}

/// Pseudo-random value in [0, 1) from the tick and a per-call salt.
fn rnd(g: &Game, salt: u64) -> f64 {
    entity::rand_f64(g.tick.wrapping_mul(0x9E37_79B9).wrapping_add(salt))
}

/// `Player.playSound(ITEM_PICKUP)` at the player's position.
fn pickup_sound(g: &mut Game, slot: usize, k: u64) {
    let Some((dim, pos)) = g.players.get(slot).and_then(|p| p.as_ref()).map(|p| (p.dim, p.pos)) else { return };
    let pitch = ((rnd(g, k) as f32 - rnd(g, k + 1) as f32) * 0.7 + 1.0) * 2.0;
    track::sound_near_dim(g, dim, "minecraft:entity.item.pickup", SOUND_PLAYERS, pos, 0.2, pitch, None);
}

/// `createItemStackToDrop(stack, false, false)` followed by
/// `setNoPickUpDelay()`: an item thrown from the player's hand, no delay.
/// The owner (`setTarget`) is not modelled.
fn drop_overflow(g: &mut Game, slot: usize, template: &Stack, count: i32) {
    let Some(p) = g.players.get(slot).and_then(|p| p.as_ref()) else { return };
    let dim = p.dim;
    let eye_y = p.eye()[1];
    let pos = [p.pos[0], eye_y - 0.3, p.pos[2]];
    let xr = (p.pitch as f64).to_radians();
    let yr = (p.yaw as f64).to_radians();
    let (sin_x, cos_x) = (xr.sin(), xr.cos());
    let (sin_y, cos_y) = (yr.sin(), yr.cos());
    let base = g.tick.wrapping_mul(0x2545_F491).wrapping_add(slot as u64 * 131);
    let dir = rnd(g, base) * TAU;
    let pow2 = 0.02 * rnd(g, base + 1);
    let vel = [
        -sin_y * cos_x * 0.3 + dir.cos() * pow2,
        -sin_x * 0.3 + 0.1 + (rnd(g, base + 2) - rnd(g, base + 3)) * 0.1,
        cos_y * cos_x * 0.3 + dir.sin() * pow2,
    ];
    entity::spawn_item_in(g, dim, pos, vel, template.with_count(count), 0);
}

/// `GiveCommand.giveItem`: stacks split by the max stack size, a full
/// insert plays the pickup sound, the rest drops at the player.
fn give_to(g: &mut Game, slot: usize, template: &Stack, count: i32) {
    let max = max_stack(template.item);
    let mut remaining = count;
    let mut touched = false;
    while remaining > 0 {
        let size = max.min(remaining);
        remaining -= size;
        let left = match g.player(slot) {
            Some(p) => p.inv.add(template.with_count(size)),
            None => return,
        };
        touched |= left < size;
        if left == 0 {
            pickup_sound(g, slot, 1);
        } else {
            drop_overflow(g, slot, template, left);
        }
    }
    if touched {
        sync_inventory(g, slot);
        g.check_inventory_advancements(slot);
    }
}

/// `containerMenu.broadcastChanges()`: full inventory content to the
/// player and the held item to the others.
fn sync_inventory(g: &mut Game, slot: usize) {
    if let Some(p) = g.player(slot) {
        let f = p.inventory_packet();
        p.send(f);
    }
    track::equipment_changed(g, slot);
}

fn give(x: &mut Ctx) -> CmdResult<i32> {
    let targets = x.players("targets")?;
    let (name, comps) = match x.arg("item")? {
        Arg::Item(i) => (i.item.clone(), i.components.clone()),
        _ => return Err(CmdError::key("argument.item.id.invalid")),
    };
    let count = x.int_or("count", 1);
    let item = item_id(&name)?;
    let (damage, patch) = components::patch_from_cmd_args(&comps)
        .map_err(|bad| CmdError::tr("arguments.item.component.unknown", vec![lit(bad)]))?;
    let template = Stack::with_patch(item, 1, damage, patch);
    let max = max_stack(item);
    let max_allowed = max * 100;
    if count > max_allowed {
        return Err(CmdError::tr("commands.give.failed.toomanyitems", vec![lit(max_allowed), item_display_stack(&template)]));
    }
    for &slot in &targets {
        give_to(x.g, slot, &template, count);
    }
    let n = targets.len() as i32;
    let display = item_display_stack(&template);
    let msg = if n == 1 {
        Text::tr("commands.give.success.single", vec![lit(count), display, x.player_name(targets[0])])
    } else {
        Text::tr("commands.give.success.multiple", vec![lit(count), display, lit(n)])
    };
    x.success(msg, true);
    Ok(n)
}

/// Item predicate with `None` for "any item" (plain `/clear`).
#[derive(Clone)]
enum Filter {
    Any,
    Pred(ItemPredicate),
}

#[inline]
fn strip_mc(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

fn norm_item(id: &str) -> String {
    if id.contains(':') {
        id.to_string()
    } else {
        format!("minecraft:{id}")
    }
}

#[inline]
fn id_eq_mc(a: &str, b: &str) -> bool {
    strip_mc(a) == strip_mc(b)
}

#[inline]
fn tag_as_i32(t: &Tag) -> Option<i32> {
    match t {
        Tag::Byte(v) => Some(i32::from(*v)),
        Tag::Short(v) => Some(i32::from(*v)),
        Tag::Int(v) => Some(*v),
        Tag::Long(v) => i32::try_from(*v).ok(),
        _ => None,
    }
}

/// Vanilla `MinMaxBounds.Ints.CODEC`: exact integer or `{min?: i32, max?: i32}`.
fn int_bounds_matches(bound: &Tag, value: i32) -> bool {
    if let Some(exact) = tag_as_i32(bound) {
        return value == exact;
    }
    let Tag::Compound(_) = bound else { return false };
    if let Some(min_tag) = bound.get("min") {
        let Some(min) = tag_as_i32(min_tag) else { return false };
        if value < min {
            return false;
        }
    }
    if let Some(max_tag) = bound.get("max") {
        let Some(max) = tag_as_i32(max_tag) else { return false };
        if value > max {
            return false;
        }
    }
    true
}

/// `DamagePredicate.matches`: checks `damage` and `durability` bounds.
fn damage_predicate_matches(pred: &Tag, s: &Stack) -> bool {
    let c = components::ids();
    let max_damage = s
        .component_nbt_cow(c.max_damage)
        .and_then(|t| tag_as_i32(t.as_ref()))
        .unwrap_or_else(|| rine_data::get().items.get(s.item).map_or(0, |i| i.max_damage as i32));
    let has_damage = s.damage > 0 || (max_damage > 0 && !s.patch.as_deref().is_some_and(|p| p.is_removed(c.damage)));
    if !has_damage {
        return false;
    }
    let dmg = i32::from(s.damage);
    let dur = max_damage - dmg;
    if let Some(d_bound) = pred.get("damage") {
        if !int_bounds_matches(d_bound, dmg) {
            return false;
        }
    }
    if let Some(dur_bound) = pred.get("durability") {
        if !int_bounds_matches(dur_bound, dur) {
            return false;
        }
    }
    true
}

/// `CustomDataPredicate.matches`: matches `minecraft:custom_data` via `NbtUtils.compareNbt`.
fn custom_data_predicate_matches(pred: &Tag, s: &Stack) -> bool {
    let c = components::ids();
    let Some(actual) = s.component_nbt_cow(c.custom_data) else {
        return false;
    };
    match pred {
        Tag::String(snbt) => {
            let mut r = rine_command::Reader::new(snbt);
            let Ok(parsed) = rine_command::args::snbt::parse_tag(&mut r) else {
                return false;
            };
            super::data::compare_nbt(&parsed, actual.as_ref(), true)
        }
        other => super::data::compare_nbt(other, actual.as_ref(), true),
    }
}

type DpStore = crate::game::cmd::datapack_store::DatapackStore;

#[inline]
fn tag_contains(dp: Option<&DpStore>, registry: &str, tag: &str, entry: &str) -> bool {
    match dp {
        Some(d) => d.tag_contains(registry, tag, entry),
        None => rine_data::get().registries.tag_contains(registry, tag, entry),
    }
}

/// `EnchantmentsPredicate.matches`: checks each `{enchantments?, levels?}` entry.
fn enchantments_predicate_matches(dp: Option<&DpStore>, pred: &Tag, s: &Stack, stored: bool) -> bool {
    let c = components::ids();
    let ty = if stored { c.stored_enchantments } else { c.enchantments };
    let Some(actual) = s.component_nbt_cow(ty) else {
        return false;
    };
    let Tag::Compound(map) = actual.as_ref() else {
        return false;
    };
    let Tag::List(entries) = pred else {
        return false;
    };
    for entry in entries {
        let levels_bound = entry.get("levels");
        let ench_filter = entry.get("enchantments");
        let matched = map.iter().any(|(k, v)| {
            let Some(lvl) = tag_as_i32(v) else { return false };
            if let Some(lb) = levels_bound {
                if !int_bounds_matches(lb, lvl) {
                    return false;
                }
            }
            match ench_filter {
                None => true,
                Some(Tag::String(id)) => {
                    if let Some(tag_name) = id.strip_prefix('#') {
                        tag_contains(dp, "minecraft:enchantment", tag_name, k)
                    } else {
                        id_eq_mc(id, k)
                    }
                }
                Some(Tag::List(list)) => list.iter().any(|x| matches!(x, Tag::String(id) if id_eq_mc(id, k))),
                _ => false,
            }
        });
        if !matched {
            return false;
        }
    }
    true
}

/// `PotionsPredicate.matches`: checks `potion_contents.potion` against id / list / tag.
fn potions_predicate_matches(dp: Option<&DpStore>, pred: &Tag, s: &Stack) -> bool {
    let c = components::ids();
    let Some(actual) = s.component_nbt_cow(c.potion_contents) else {
        return false;
    };
    let potion_id = match actual.as_ref() {
        Tag::String(p) => Some(p.as_str()),
        Tag::Compound(_) => actual.get("potion").and_then(|t| t.as_str()),
        _ => None,
    };
    let want = match pred {
        Tag::Compound(_) => pred.get("potions"),
        other => Some(other),
    };
    let Some(want) = want else {
        return true;
    };
    let Some(pid) = potion_id else {
        return false;
    };
    match want {
        Tag::String(id) => {
            if let Some(tag_name) = id.strip_prefix('#') {
                tag_contains(dp, "minecraft:potion", tag_name, pid)
            } else {
                id_eq_mc(id, pid)
            }
        }
        Tag::List(list) => list.iter().any(|x| matches!(x, Tag::String(id) if id_eq_mc(id, pid))),
        _ => false,
    }
}

/// Evaluates an `ItemTest` against `s`'s data components and pseudo-components (`ItemPredicateArgument`).
fn test_passes(dp: Option<&DpStore>, t: &ItemTest, s: &Stack) -> bool {
    match t {
        ItemTest::Component { id, value, negated } => {
            let hit = if id_eq_mc(id, "count") {
                match value {
                    None => true,
                    Some(want) => int_bounds_matches(want, i32::from(s.count)),
                }
            } else {
                let reg = rine_data::get().registries.reg("minecraft:data_component_type");
                let c = components::ids();
                if let Some(ty) = reg.id_with_default_ns(id) {
                    if ty == c.damage {
                        let cur = Tag::Int(i32::from(s.damage));
                        match value {
                            None => s.damage > 0 || !s.patch.as_deref().is_some_and(|p| p.is_removed(ty)),
                            Some(want) => &cur == want,
                        }
                    } else {
                        match value {
                            None => s.has_component(ty),
                            Some(want) => s.component_nbt_cow(ty).is_some_and(|cur| {
                                cur.as_ref() == want
                                    || ((ty == c.custom_name || ty == c.item_name)
                                        && crate::game::cmd::select::text_from_tag(cur.as_ref())
                                            == crate::game::cmd::select::text_from_tag(want))
                            }),
                        }
                    }
                } else {
                    false
                }
            };
            if *negated { !hit } else { hit }
        }
        ItemTest::Predicate { id, value, negated } => {
            let hit = match strip_mc(id) {
                "count" => int_bounds_matches(value, i32::from(s.count)),
                "damage" => damage_predicate_matches(value, s),
                "custom_data" => custom_data_predicate_matches(value, s),
                "enchantments" => enchantments_predicate_matches(dp, value, s, false),
                "stored_enchantments" => enchantments_predicate_matches(dp, value, s, true),
                "potion_contents" => potions_predicate_matches(dp, value, s),
                _ => {
                    // `ItemPredicateArgument.createComponentExistencePredicate`:
                    // any DataComponentType paired with empty unit `{}` checks presence.
                    let reg = rine_data::get().registries.reg("minecraft:data_component_type");
                    reg.id_with_default_ns(id).is_some_and(|ty| s.has_component(ty))
                }
            };
            if *negated { !hit } else { hit }
        }
        ItemTest::Any(v) => v.iter().any(|x| test_passes(dp, x, s)),
    }
}

fn matches_item_predicate_dp(dp: Option<&DpStore>, p: &ItemPredicate, s: &Stack) -> bool {
    let data = rine_data::get();
    let name = match data.items.get(s.item) {
        Some(i) => i.name.as_str(),
        None => return false,
    };
    let item_ok = match &p.item {
        ItemMatch::Any => true,
        ItemMatch::Item(id) => id_eq_mc(id, name),
        ItemMatch::Tag(t) => tag_contains(dp, "minecraft:item", t.trim_start_matches('#'), name),
    };
    item_ok && p.tests.iter().all(|t| test_passes(dp, t, s))
}

/// Evaluates a parsed `ItemPredicate` (`ItemPredicateArgument.Result`) against `s`.
pub fn matches_item_predicate(p: &ItemPredicate, s: &Stack) -> bool {
    matches_item_predicate_dp(None, p, s)
}

/// Evaluates a parsed `ItemPredicate` against `s`, consulting live datapack tags.
pub fn matches_item_predicate_in(g: &Game, p: &ItemPredicate, s: &Stack) -> bool {
    matches_item_predicate_dp(Some(&g.cs.datapack), p, s)
}

fn matches_item_filter_tag_dp(dp: Option<&DpStore>, tag: &Tag, s: &Stack) -> bool {
    let Tag::Compound(_) = tag else { return false };
    let data = rine_data::get();
    let Some(name) = data.items.get(s.item).map(|i| i.name.as_str()) else {
        return false;
    };
    if let Some(items) = tag.get("items") {
        let ok = match items {
            Tag::String(id) => {
                if let Some(t) = id.strip_prefix('#') {
                    tag_contains(dp, "minecraft:item", t, name)
                } else {
                    id_eq_mc(id, name)
                }
            }
            Tag::List(list) => list.iter().any(|x| matches!(x, Tag::String(id) if id_eq_mc(id, name))),
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    if let Some(count_bound) = tag.get("count") {
        if !int_bounds_matches(count_bound, i32::from(s.count)) {
            return false;
        }
    }
    if let Some(Tag::Compound(comps)) = tag.get("components") {
        for (k, v) in comps {
            let t = ItemTest::Component { id: k.clone(), value: Some(v.clone()), negated: false };
            if !test_passes(dp, &t, s) {
                return false;
            }
        }
    }
    if let Some(Tag::Compound(preds)) = tag.get("predicates") {
        for (k, v) in preds {
            let t = ItemTest::Predicate { id: k.clone(), value: v.clone(), negated: false };
            if !test_passes(dp, &t, s) {
                return false;
            }
        }
    }
    true
}

/// Evaluates a codec-form `ItemPredicate` SNBT compound (`items`, `count`, `components`, `predicates`)
/// used by `FilteredSlotSource`.
pub fn matches_item_filter_tag(tag: &Tag, s: &Stack) -> bool {
    matches_item_filter_tag_dp(None, tag, s)
}

/// Evaluates a codec-form `ItemPredicate` SNBT compound against `s`, consulting live datapack tags.
pub fn matches_item_filter_tag_in(g: &Game, tag: &Tag, s: &Stack) -> bool {
    matches_item_filter_tag_dp(Some(&g.cs.datapack), tag, s)
}

fn matches(dp: Option<&DpStore>, f: &Filter, s: &Stack) -> bool {
    match f {
        Filter::Any => true,
        Filter::Pred(p) => matches_item_predicate_dp(dp, p, s),
    }
}

/// `ContainerHelper.clearOrCountMatchingItems` for one stack. `max < 0`
/// is unlimited, `counting` only reports the matching count.
fn take(dp: Option<&DpStore>, stack: &mut Stack, f: &Filter, counting: bool, max: i32, so_far: i32) -> i32 {
    if stack.is_empty() || !matches(dp, f, stack) {
        return 0;
    }
    if counting {
        return stack.count;
    }
    let amount = if max < 0 { stack.count } else { (max - so_far).min(stack.count).max(0) };
    *stack = stack.with_count(stack.count - amount);
    amount
}

/// `Inventory.clearOrCountMatchingItems`: hotbar, main, armor (feet first),
/// offhand, then the craft grid and the cursor.
fn clear_player(p: &mut Player, dp: Option<&DpStore>, f: &Filter, counting: bool, max: i32) -> i32 {
    let mut count = 0;
    let order = (36..45).chain(9..36).chain([8, 7, 6, 5, 45]).chain(1..5);
    for i in order {
        let amount = take(dp, &mut p.inv.slots[i], f, counting, max, count);
        count += amount;
    }
    count += take(dp, &mut p.inv.cursor, f, counting, max, count);
    count
}

fn clear_self(x: &mut Ctx) -> CmdResult<i32> {
    let slot = x.source_player()?;
    clear_inventory(x, &[slot], Filter::Any, -1)
}

fn clear_targets(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    clear_inventory(x, &slots, Filter::Any, -1)
}

fn clear_item(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    let f = predicate_arg(x)?;
    clear_inventory(x, &slots, f, -1)
}

fn clear_item_max(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    let f = predicate_arg(x)?;
    let max = x.int("maxCount")?;
    clear_inventory(x, &slots, f, max)
}

fn predicate_arg(x: &Ctx) -> CmdResult<Filter> {
    match x.arg("item")? {
        Arg::ItemPredicate(p) => Ok(Filter::Pred((**p).clone())),
        _ => Err(CmdError::key("argument.item.id.invalid")),
    }
}

/// `ClearInventoryCommands.clearInventory`: `max == 0` only counts and
/// sends the test messages.
fn clear_inventory(x: &mut Ctx, slots: &[usize], f: Filter, max: i32) -> CmdResult<i32> {
    let counting = max == 0;
    let mut tracked: Vec<(usize, i32)> = Vec::with_capacity(slots.len());
    let mut total = 0;
    for &slot in slots {
        let value = match x.g.players.get_mut(slot).and_then(|o| o.as_mut()) {
            Some(p) => clear_player(p, Some(&x.g.cs.datapack), &f, counting, max),
            None => 0,
        };
        if !counting {
            sync_inventory(x.g, slot);
        }
        total += value;
        tracked.push((slot, value));
    }

    if total == 0 {
        // ElementType.ANY: the single element is named, else the count.
        if tracked.len() == 1 {
            return Err(CmdError::tr("clear.failed.single", vec![x.player_name(tracked[0].0)]));
        }
        return Err(CmdError::tr("clear.failed.multiple", vec![lit(tracked.len())]));
    }

    // ElementType.NON_ZERO
    let nonzero: Vec<usize> = tracked.iter().filter(|(_, v)| *v != 0).map(|(s, _)| *s).collect();
    let msg = match (counting, nonzero.len()) {
        (true, 1) => Text::tr("commands.clear.test.single", vec![lit(total), x.player_name(nonzero[0])]),
        (true, n) => Text::tr("commands.clear.test.multiple", vec![lit(total), lit(n)]),
        (false, 1) => Text::tr("commands.clear.success.single", vec![lit(total), x.player_name(nonzero[0])]),
        (false, n) => Text::tr("commands.clear.success.multiple", vec![lit(total), lit(n)]),
    };
    x.success(msg, true);
    Ok(total)
}

/// `(short_name, max_level, supported_items_tag, exclusive_set_tag)` from Vanilla 26.3 `enchantment/*.json`.
const ENCHANT_RULES: &[(&str, i32, &str, Option<&str>)] = &[
    ("aqua_affinity", 1, "enchantable/head_armor", None),
    ("bane_of_arthropods", 5, "enchantable/weapon", Some("exclusive_set/damage")),
    ("binding_curse", 1, "enchantable/equippable", None),
    ("blast_protection", 4, "enchantable/armor", Some("exclusive_set/armor")),
    ("breach", 4, "enchantable/mace", Some("exclusive_set/damage")),
    ("channeling", 1, "enchantable/trident", None),
    ("density", 5, "enchantable/mace", Some("exclusive_set/damage")),
    ("depth_strider", 3, "enchantable/foot_armor", Some("exclusive_set/boots")),
    ("efficiency", 5, "enchantable/mining", None),
    ("feather_falling", 4, "enchantable/foot_armor", None),
    ("fire_aspect", 2, "enchantable/fire_aspect", None),
    ("fire_protection", 4, "enchantable/armor", Some("exclusive_set/armor")),
    ("flame", 1, "enchantable/bow", None),
    ("fortune", 3, "enchantable/mining_loot", Some("exclusive_set/mining")),
    ("frost_walker", 2, "enchantable/foot_armor", Some("exclusive_set/boots")),
    ("impaling", 5, "enchantable/trident", Some("exclusive_set/damage")),
    ("infinity", 1, "enchantable/bow", Some("exclusive_set/bow")),
    ("knockback", 2, "enchantable/melee_weapon", None),
    ("looting", 3, "enchantable/melee_weapon", None),
    ("loyalty", 3, "enchantable/trident", None),
    ("luck_of_the_sea", 3, "enchantable/fishing", None),
    ("lunge", 3, "enchantable/lunge", None),
    ("lure", 3, "enchantable/fishing", None),
    ("mending", 1, "enchantable/durability", None),
    ("multishot", 1, "enchantable/crossbow", Some("exclusive_set/crossbow")),
    ("piercing", 4, "enchantable/crossbow", Some("exclusive_set/crossbow")),
    ("power", 5, "enchantable/bow", None),
    ("projectile_protection", 4, "enchantable/armor", Some("exclusive_set/armor")),
    ("protection", 4, "enchantable/armor", Some("exclusive_set/armor")),
    ("punch", 2, "enchantable/bow", None),
    ("quick_charge", 3, "enchantable/crossbow", None),
    ("respiration", 3, "enchantable/head_armor", None),
    ("riptide", 3, "enchantable/trident", Some("exclusive_set/riptide")),
    ("sharpness", 5, "enchantable/sharp_weapon", Some("exclusive_set/damage")),
    ("silk_touch", 1, "enchantable/mining_loot", Some("exclusive_set/mining")),
    ("smite", 5, "enchantable/weapon", Some("exclusive_set/damage")),
    ("soul_speed", 3, "enchantable/foot_armor", None),
    ("sweeping_edge", 3, "enchantable/sweeping", None),
    ("swift_sneak", 3, "enchantable/leg_armor", None),
    ("thorns", 3, "enchantable/armor", None),
    ("unbreaking", 3, "enchantable/durability", None),
    ("vanishing_curse", 1, "enchantable/vanishing", None),
    ("wind_burst", 3, "enchantable/mace", None),
];

fn enchant_rule(short: &str) -> Option<(i32, &'static str, Option<&'static str>)> {
    ENCHANT_RULES
        .iter()
        .find(|&&(name, _, _, _)| name == short)
        .map(|&(_, max_lvl, sup_tag, excl)| (max_lvl, sup_tag, excl))
}

fn holder_set_contains(dp: &DpStore, registry: &str, set: &Tag, candidate: &str) -> bool {
    match set {
        Tag::String(s) => {
            if let Some(tag_name) = s.strip_prefix('#') {
                dp.tag_contains(registry, tag_name, candidate)
            } else {
                id_eq_mc(s, candidate)
            }
        }
        Tag::List(entries) => entries.iter().any(|e| holder_set_contains(dp, registry, e, candidate)),
        _ => false,
    }
}

fn enchant_compatible_with_stack(
    dp: &DpStore,
    st: &Stack,
    ench_full: &str,
    sup_tag: &str,
    custom_supported: Option<&Tag>,
    excl_set: Option<&str>,
    custom_exclusive: Option<&Tag>,
) -> bool {
    let data = rine_data::get();
    let Some(item_info) = data.items.get(st.item) else { return false };
    let item_name = item_info.name.as_str();
    // `Enchantment.canEnchant(ItemStack)`: supported_items check (books cannot be enchanted via /enchant in vanilla)
    let supported = match custom_supported {
        Some(set) => holder_set_contains(dp, "minecraft:item", set, item_name),
        None => dp.tag_contains("minecraft:item", sup_tag, item_name),
    };
    if !supported {
        return false;
    }
    let ench_short = ench_full.strip_prefix("minecraft:").unwrap_or(ench_full);
    // `EnchantmentHelper.isEnchantmentCompatible`: check existing enchantments on the item
    let c = components::ids();
    if let Some(Tag::Compound(existing)) = st.component_nbt(c.enchantments) {
        for (other_key, _) in existing {
            let other_full = norm_item(other_key);
            if id_eq_mc(&other_full, ench_full) {
                // Vanilla `Enchantment.areCompatible`: same enchantment is incompatible with itself in /enchant!
                return false;
            }
            if let Some(ex_tag) = custom_exclusive {
                if holder_set_contains(dp, "minecraft:enchantment", ex_tag, &other_full) {
                    return false;
                }
            }
            if let Some(other_custom_ex) = dp
                .dynamic_registries
                .get("minecraft:enchantment")
                .and_then(|m| m.get(&other_full))
                .and_then(|n| n.get("exclusive_set"))
            {
                if holder_set_contains(dp, "minecraft:enchantment", other_custom_ex, ench_full) {
                    return false;
                }
            }
            let other_short = other_full.strip_prefix("minecraft:").unwrap_or(&other_full);
            // Exclusive sets (and riptide vs loyalty/channeling, infinity vs mending)
            let other_excl = enchant_rule(other_short).and_then(|(_, _, e)| e);
            if let (Some(a), Some(b)) = (excl_set, other_excl) {
                if a == b {
                    return false;
                }
            }
            if (ench_short == "riptide" && matches!(other_short, "loyalty" | "channeling"))
                || (other_short == "riptide" && matches!(ench_short, "loyalty" | "channeling"))
                || (ench_short == "infinity" && other_short == "mending")
                || (other_short == "infinity" && ench_short == "mending")
            {
                return false;
            }
        }
    }
    true
}

fn item_display_name(st: &Stack) -> Text {
    let name = rine_data::get()
        .items
        .get(st.item)
        .map(|i| i.name.strip_prefix("minecraft:").unwrap_or(&i.name))
        .unwrap_or("air");
    Text::key(format!("item.minecraft.{name}"))
}

/// `EnchantCommand.enchant`: applies an enchantment to each living target's main hand item,
/// validating max level, item compatibility, and conflicting enchantments.
fn enchant(x: &mut Ctx) -> CmdResult<i32> {
    let eids = x.entities("targets")?;
    let ench_raw = x.id("enchantment")?.to_string();
    let ench_full = norm_item(&ench_raw);
    let ench_reg = rine_data::get().registries.find("minecraft:enchantment");
    let custom_nbt = x
        .g
        .cs
        .datapack
        .dynamic_registries
        .get("minecraft:enchantment")
        .and_then(|m| m.get(&ench_full))
        .cloned();
    if ench_reg.and_then(|r| r.id(&ench_full)).is_none() && custom_nbt.is_none() {
        return Err(CmdError::tr("argument.resource.not_found", vec![lit(&ench_full), lit("minecraft:enchantment")]));
    }
    let short = ench_full.strip_prefix("minecraft:").unwrap_or(&ench_full);
    let (vanilla_max, sup_tag, excl_set) = enchant_rule(short).unwrap_or((1, "enchantable/durability", None));
    let max_level = custom_nbt
        .as_ref()
        .and_then(|t| t.get("max_level"))
        .and_then(tag_as_i32)
        .unwrap_or(vanilla_max);
    let custom_supported = custom_nbt.as_ref().and_then(|t| t.get("supported_items"));
    let custom_exclusive = custom_nbt.as_ref().and_then(|t| t.get("exclusive_set"));
    let level = x.int_or("level", 1);
    if level > max_level {
        return Err(CmdError::tr("commands.enchant.failed.level", vec![lit(level), lit(max_level)]));
    }
    let single = eids.len() == 1;
    let c = components::ids();
    let mut enchanted = 0i32;
    let mut last_eid = 0i32;
    for &eid in &eids {
        if let Some(&slot) = x.g.by_eid.get(&eid) {
            let held_idx = match x.g.players.get(slot).and_then(|p| p.as_ref()) {
                Some(p) => 36 + p.held as usize,
                None => continue,
            };
            let stack_clone = match x.g.players.get(slot).and_then(|p| p.as_ref()) {
                Some(p) => p.inv.slots[held_idx].clone(),
                None => continue,
            };
            if stack_clone.is_empty() {
                if single {
                    return Err(CmdError::tr("commands.enchant.failed.itemless", vec![lit(select::plain_name(x.g, eid))]));
                }
                continue;
            }
            if !enchant_compatible_with_stack(
                &x.g.cs.datapack,
                &stack_clone,
                &ench_full,
                sup_tag,
                custom_supported,
                excl_set,
                custom_exclusive,
            ) {
                if single {
                    return Err(CmdError::tr("commands.enchant.failed.incompatible", vec![item_display_name(&stack_clone)]));
                }
                continue;
            }
            if let Some(p) = x.g.player(slot) {
                let s = &mut p.inv.slots[held_idx];
                let mut enchs = match s.component_nbt(c.enchantments) {
                    Some(Tag::Compound(f)) => Tag::Compound(f.clone()),
                    _ => Tag::compound(),
                };
                enchs.put(&ench_full, Tag::Int(level));
                s.set_component_nbt(c.enchantments, enchs);
            }
            sync_inventory(x.g, slot);
            enchanted += 1;
            last_eid = eid;
        } else if let Some(midx) = x.g.entities.slot_of(eid) {
            let mob_item = match &x.g.entities.list[midx].kind {
                crate::game::entity::Kind::Mob(m) => Some(m.equip.as_deref().map_or(Stack::EMPTY, |eq| eq.slots[0].clone())),
                _ => None,
            };
            let Some(st) = mob_item else {
                if single {
                    return Err(CmdError::tr("commands.enchant.failed.entity", vec![lit(select::plain_name(x.g, eid))]));
                }
                continue;
            };
            if st.is_empty() {
                if single {
                    return Err(CmdError::tr("commands.enchant.failed.itemless", vec![lit(select::plain_name(x.g, eid))]));
                }
                continue;
            }
            if !enchant_compatible_with_stack(
                &x.g.cs.datapack,
                &st,
                &ench_full,
                sup_tag,
                custom_supported,
                excl_set,
                custom_exclusive,
            ) {
                if single {
                    return Err(CmdError::tr("commands.enchant.failed.incompatible", vec![item_display_name(&st)]));
                }
                continue;
            }
            if let crate::game::entity::Kind::Mob(m) = &mut x.g.entities.list[midx].kind {
                if let Some(eq) = m.equip.as_deref_mut() {
                    let s = &mut eq.slots[0];
                    let mut enchs = match s.component_nbt(c.enchantments) {
                        Some(Tag::Compound(f)) => Tag::Compound(f.clone()),
                        _ => Tag::compound(),
                    };
                    enchs.put(&ench_full, Tag::Int(level));
                    s.set_component_nbt(c.enchantments, enchs);
                    eq.dirty_mask |= 1;
                }
            }
            enchanted += 1;
            last_eid = eid;
        } else if single {
            return Err(CmdError::tr("commands.enchant.failed.entity", vec![lit(select::plain_name(x.g, eid))]));
        }
    }
    if enchanted == 0 {
        return Err(CmdError::key("commands.enchant.failed"));
    }
    let is_curse = x.g.cs.datapack.tag_contains("minecraft:enchantment", "curse", &ench_full);
    let mut base_name = custom_nbt
        .as_ref()
        .and_then(|t| t.get("description"))
        .map(select::text_from_tag)
        .unwrap_or_else(|| {
            let (ns, path) = ench_full.split_once(':').unwrap_or(("minecraft", ench_full.as_str()));
            Text::key(format!("enchantment.{ns}.{path}"))
        });
    if base_name.color.is_none() {
        base_name = base_name.color(if is_curse { "red" } else { "gray" });
    }
    let ench_name = if level != 1 || max_level != 1 {
        base_name
            .push(Text::plain(" "))
            .push(Text::key(format!("enchantment.level.{level}")))
    } else {
        base_name
    };
    let msg = if enchanted == 1 {
        Text::tr("commands.enchant.success.single", vec![ench_name, x.name_of(last_eid)])
    } else {
        Text::tr("commands.enchant.success.multiple", vec![ench_name, lit(enchanted)])
    };
    x.success(msg, true);
    Ok(enchanted)
}
