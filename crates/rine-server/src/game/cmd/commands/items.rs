//! /give, /clear, /enchant (`GiveCommand`, `ClearInventoryCommands`,
//! `EnchantCommand`).
//!
//! Item stacks only carry id, count and wear (`crate::stack::Stack`). Data
//! components and enchantments are not stored, so `/enchant` cannot
//! succeed yet and item predicates cannot test components.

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
    let Some(pos) = g.players.get(slot).and_then(|p| p.as_ref()).map(|p| p.pos) else { return };
    let pitch = ((rnd(g, k) as f32 - rnd(g, k + 1) as f32) * 0.7 + 1.0) * 2.0;
    track::sound_near(g, "minecraft:entity.item.pickup", SOUND_PLAYERS, pos, 0.2, pitch, None);
}

/// `createItemStackToDrop(stack, false, false)` followed by
/// `setNoPickUpDelay()`: an item thrown from the player's hand, no delay.
/// The owner (`setTarget`) is not modelled.
fn drop_overflow(g: &mut Game, slot: usize, template: &Stack, count: i32) {
    let Some(p) = g.players.get(slot).and_then(|p| p.as_ref()) else { return };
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
    entity::spawn_item(g, pos, vel, template.with_count(count), 0);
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
    let (name, comps) = match x.arg("item") {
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

fn norm_item(id: &str) -> String {
    if id.contains(':') {
        id.to_string()
    } else {
        format!("minecraft:{id}")
    }
}

/// Evaluates an `ItemTest` against `s`'s data components.
fn test_passes(t: &ItemTest, s: &Stack) -> bool {
    match t {
        ItemTest::Component { id, value, negated } => {
            let reg = rine_data::get().registries.reg("minecraft:data_component_type");
            let c = components::ids();
            let hit = if let Some(ty) = reg.id_with_default_ns(id) {
                if ty == c.damage {
                    let cur = Tag::Int(i32::from(s.damage));
                    match value {
                        None => s.damage > 0 || !s.patch.as_deref().is_some_and(|p| p.is_removed(ty)),
                        Some(want) => &cur == want,
                    }
                } else {
                    match (s.component_nbt(ty), value) {
                        (Some(_), None) => true,
                        (Some(cur), Some(want)) => cur == want,
                        (None, _) => false,
                    }
                }
            } else {
                false
            };
            if *negated { !hit } else { hit }
        }
        ItemTest::Predicate { negated, .. } => *negated,
        ItemTest::Any(v) => v.iter().any(|x| test_passes(x, s)),
    }
}

fn matches(f: &Filter, s: &Stack) -> bool {
    let p = match f {
        Filter::Any => return true,
        Filter::Pred(p) => p,
    };
    let data = rine_data::get();
    let name = match data.items.get(s.item) {
        Some(i) => i.name.as_str(),
        None => return false,
    };
    let item_ok = match &p.item {
        ItemMatch::Any => true,
        ItemMatch::Item(id) => norm_item(id) == name,
        ItemMatch::Tag(t) => data.registries.tag_contains("minecraft:item", t.trim_start_matches('#'), name),
    };
    item_ok && p.tests.iter().all(|t| test_passes(t, s))
}

/// `ContainerHelper.clearOrCountMatchingItems` for one stack. `max < 0`
/// is unlimited, `counting` only reports the matching count.
fn take(stack: &mut Stack, f: &Filter, counting: bool, max: i32, so_far: i32) -> i32 {
    if stack.is_empty() || !matches(f, stack) {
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
fn clear_player(p: &mut Player, f: &Filter, counting: bool, max: i32) -> i32 {
    let mut count = 0;
    let order = (36..45).chain(9..36).chain([8, 7, 6, 5, 45]).chain(1..5);
    for i in order {
        let amount = take(&mut p.inv.slots[i], f, counting, max, count);
        count += amount;
    }
    count += take(&mut p.inv.cursor, f, counting, max, count);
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
    let max = x.int("maxCount");
    clear_inventory(x, &slots, f, max)
}

fn predicate_arg(x: &Ctx) -> CmdResult<Filter> {
    match x.arg("item") {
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
        let value = match x.g.player(slot) {
            Some(p) => clear_player(p, &f, counting, max),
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

/// `EnchantCommand.enchant`: applies an enchantment to each target's main hand item.
fn enchant(x: &mut Ctx) -> CmdResult<i32> {
    let eids = x.entities("targets")?;
    let ench_raw = x.id("enchantment").to_string();
    let ench_full = norm_item(&ench_raw);
    let ench_reg = rine_data::get().registries.find("minecraft:enchantment");
    if ench_reg.and_then(|r| r.id(&ench_full)).is_none() {
        return Err(CmdError::tr("argument.resource.not_found", vec![lit(&ench_full), lit("minecraft:enchantment")]));
    }
    let level = x.int_or("level", 1);
    if !(1..=255).contains(&level) {
        return Err(CmdError::tr("commands.enchant.failed.level", vec![lit(level), lit(255)]));
    }
    let single = eids.len() == 1;
    let c = components::ids();
    let mut enchanted = 0i32;
    let mut last_slot = 0usize;
    for &eid in &eids {
        match x.g.by_eid.get(&eid).copied() {
            Some(slot) => {
                let held_idx = match x.g.players.get(slot).and_then(|p| p.as_ref()) {
                    Some(p) => 36 + p.held as usize,
                    None => continue,
                };
                let is_empty = x.g.players.get(slot).and_then(|p| p.as_ref()).is_none_or(|p| p.inv.slots[held_idx].is_empty());
                if is_empty {
                    if single {
                        return Err(CmdError::tr("commands.enchant.failed.itemless", vec![lit(select::plain_name(x.g, eid))]));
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
                last_slot = slot;
            }
            None => {
                if single {
                    return Err(CmdError::tr("commands.enchant.failed.entity", vec![lit(select::plain_name(x.g, eid))]));
                }
            }
        }
    }
    if enchanted == 0 {
        return Err(CmdError::key("commands.enchant.failed"));
    }
    let short = ench_full.strip_prefix("minecraft:").unwrap_or(&ench_full);
    let ench_name = if level == 1 {
        Text::key(format!("enchantment.minecraft.{short}"))
    } else {
        Text::key(format!("enchantment.minecraft.{short}"))
            .push(Text::plain(" "))
            .push(Text::key(format!("enchantment.level.{level}")))
    };
    let msg = if enchanted == 1 {
        Text::tr("commands.enchant.success.single", vec![ench_name, x.player_name(last_slot)])
    } else {
        Text::tr("commands.enchant.success.multiple", vec![ench_name, lit(enchanted)])
    };
    x.success(msg, true);
    Ok(enchanted)
}
