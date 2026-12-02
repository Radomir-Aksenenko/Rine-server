//! Vanilla 26.3 Grindstone mechanics (`GrindstoneBlock`, `GrindstoneMenu`).
//!
//! Block state flags and `#minecraft:curse` enchantment bitmasks are precomputed
//! once at startup into a flat `OnceLock` LUT for O(1), zero-allocation checks.

use super::{anvil, enchanting};
use crate::components;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use std::sync::OnceLock;

/// `LevelEvent.SOUND_GRINDSTONE_USED`.
pub const SOUND_GRINDSTONE_USED: i32 = 1042;

struct GrindstoneLut {
    book_id: u32,
    enchanted_book_id: u32,
    grindstone_flag: Vec<bool>,
    curse_mask: u64,
    enchant_names: Vec<&'static str>,
}

static LUT: OnceLock<GrindstoneLut> = OnceLock::new();

fn lut() -> &'static GrindstoneLut {
    LUT.get_or_init(|| {
        let data = rine_data::get();
        let book_id = data.items.by_name("minecraft:book").map_or(u32::MAX, |i| i.id);
        let enchanted_book_id = data.items.by_name("minecraft:enchanted_book").map_or(u32::MAX, |i| i.id);

        let n_states = data.blocks.states.len();
        let mut grindstone_flag = vec![false; n_states];
        for s in 0..n_states {
            if data.blocks.block_of(s as u16).name == "minecraft:grindstone" {
                grindstone_flag[s] = true;
            }
        }

        let ench_reg = data.registries.find("minecraft:enchantment");
        let ench_len = ench_reg.map_or(0, |r| r.entries.len());
        let mut enchant_names = vec![""; ench_len];
        let mut curse_mask = 0u64;
        if let Some(reg) = ench_reg {
            for id in 0..ench_len {
                if let Some(name) = reg.name(id as u32) {
                    enchant_names[id] = name;
                }
            }
            if let Some(curses) = data
                .registries
                .tags
                .get("minecraft:enchantment")
                .and_then(|t| t.get("minecraft:curse"))
            {
                for name in curses {
                    if let Some(id) = reg.id_with_default_ns(name) {
                        if (id as usize) < 64 {
                            curse_mask |= 1u64 << id;
                        }
                    }
                }
            }
        }

        GrindstoneLut {
            book_id,
            enchanted_book_id,
            grindstone_flag,
            curse_mask,
            enchant_names,
        }
    })
}

/// True when `state` is `minecraft:grindstone` (`GrindstoneMenu.stillValid`).
#[inline]
pub fn is_grindstone_state(state: u16) -> bool {
    lut().grindstone_flag.get(state as usize).copied().unwrap_or(false)
}

#[inline]
fn is_curse(ench_id: u32) -> bool {
    (ench_id as usize) < 64 && (lut().curse_mask & (1u64 << ench_id)) != 0
}

#[inline]
fn effective_max_damage(stack: &Stack) -> i32 {
    let c = components::ids();
    if stack.is_component_removed(c.max_damage) {
        return 0;
    }
    if let Some(Tag::Int(n)) = stack.component_nbt(c.max_damage) {
        return (*n).max(0);
    }
    rine_data::get().items.get(stack.item).map_or(0, |i| i.max_damage as i32)
}

#[inline]
fn effective_max_stack_size(stack: &Stack) -> i32 {
    let c = components::ids();
    if let Some(Tag::Int(n)) = stack.component_nbt(c.max_stack_size) {
        return (*n).clamp(1, 99);
    }
    rine_data::get().items.get(stack.item).map_or(64, |i| i.max_stack as i32)
}

/// Vanilla `ItemStack.isDamageableItem()`: `has(MAX_DAMAGE) && !has(UNBREAKABLE) && has(DAMAGE)`.
#[inline]
fn is_damageable(stack: &Stack) -> bool {
    if stack.is_empty() {
        return false;
    }
    let c = components::ids();
    effective_max_damage(stack) > 0
        && !stack.has_component(c.unbreakable)
        && !stack.is_component_removed(c.damage)
}

#[inline]
fn has_non_empty_ench_tag(tag: Option<&Tag>) -> bool {
    match tag {
        Some(Tag::Compound(entries)) => entries.iter().any(|(_, v)| v.as_int().unwrap_or(0) > 0),
        _ => false,
    }
}

/// Vanilla `EnchantmentHelper.hasAnyEnchantments(ItemStack)`.
#[inline]
pub fn has_any_enchantments(stack: &Stack) -> bool {
    if stack.is_empty() {
        return false;
    }
    let c = components::ids();
    has_non_empty_ench_tag(stack.component_nbt(c.enchantments))
        || has_non_empty_ench_tag(stack.component_nbt(c.stored_enchantments))
}

/// Vanilla `GrindstoneMenu` input slot `mayPlace(ItemStack)`.
#[inline]
pub fn may_place_input(stack: &Stack) -> bool {
    !stack.is_empty() && (is_damageable(stack) || has_any_enchantments(stack))
}

/// Vanilla `EnchantmentHelper.getComponentType(ItemStack)`.
#[inline]
fn enchant_component_type(stack: &Stack) -> u32 {
    let c = components::ids();
    if stack.item == lut().enchanted_book_id {
        c.stored_enchantments
    } else {
        c.enchantments
    }
}

/// Reads `(enchant_reg_id, level)` pairs from `EnchantmentHelper.getEnchantmentsForCrafting`.
fn read_crafting_enchantments(stack: &Stack) -> Vec<(u32, i32)> {
    let comp = enchant_component_type(stack);
    let Some(Tag::Compound(entries)) = stack.component_nbt(comp) else {
        return Vec::new();
    };
    let Some(reg) = rine_data::get().registries.find("minecraft:enchantment") else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(entries.len());
    for (k, v) in entries {
        let lvl = v.as_int().unwrap_or(0);
        if lvl <= 0 {
            continue;
        }
        if let Some(id) = reg.id_with_default_ns(k) {
            out.push((id, lvl));
        }
    }
    out
}

fn write_crafting_enchantments(stack: &mut Stack, enchants: &[(u32, i32)]) {
    let comp = enchant_component_type(stack);
    if enchants.is_empty() {
        stack.clear_component(comp);
        return;
    }
    let names = &lut().enchant_names;
    let mut entries = Vec::with_capacity(enchants.len());
    for &(id, lvl) in enchants {
        if lvl > 0 {
            if let Some(&name) = names.get(id as usize) {
                if !name.is_empty() {
                    entries.push((name.to_string(), Tag::Int(lvl)));
                }
            }
        }
    }
    if entries.is_empty() {
        stack.clear_component(comp);
    } else {
        stack.set_component_nbt(comp, Tag::Compound(entries));
    }
}

/// Vanilla `GrindstoneMenu.removeNonCursesFrom(ItemStack)`.
fn remove_non_curses_from(mut item: Stack) -> Stack {
    let l = lut();
    let c = components::ids();
    let mut kept = read_crafting_enchantments(&item);
    kept.retain(|&(id, _)| is_curse(id));
    write_crafting_enchantments(&mut item, &kept);

    if item.item == l.enchanted_book_id && kept.is_empty() {
        // `item.transmuteCopy(Items.BOOK)` preserves remaining components while changing item id.
        item.item = l.book_id;
    }

    let mut repair_cost = 0i32;
    for _ in 0..kept.len() {
        repair_cost = anvil::calculate_increased_repair_cost(repair_cost);
    }
    if repair_cost > 0 {
        item.set_component_nbt(c.repair_cost, Tag::Int(repair_cost));
    } else {
        item.clear_component(c.repair_cost);
    }
    item
}

/// Vanilla `GrindstoneMenu.mergeEnchantsFrom(ItemStack target, ItemStack source)`.
fn merge_enchants_from(target: &mut Stack, source: &Stack) {
    let mut target_enchs = read_crafting_enchantments(target);
    let source_enchs = read_crafting_enchantments(source);
    if source_enchs.is_empty() {
        return;
    }
    for (eid, lvl) in source_enchs {
        if let Some(pos) = target_enchs.iter().position(|&(id, _)| id == eid) {
            if !is_curse(eid) {
                target_enchs[pos].1 = target_enchs[pos].1.max(lvl);
            }
        } else {
            target_enchs.push((eid, lvl));
        }
    }
    write_crafting_enchantments(target, &target_enchs);
}

/// Vanilla `GrindstoneMenu.mergeItems(ItemStack input, ItemStack additional)`.
fn merge_items(input: &Stack, additional: &Stack) -> Stack {
    if input.item != additional.item {
        return Stack::EMPTY;
    }
    let max1 = effective_max_damage(input);
    let max2 = effective_max_damage(additional);
    let durability = max1.max(max2);
    let rem1 = max1 - input.damage as i32;
    let rem2 = max2 - additional.damage as i32;
    let remaining = rem1 + rem2 + durability * 5 / 100;

    let mut count = 1i32;
    if !is_damageable(input) {
        if effective_max_stack_size(input) < 2 || input != additional {
            return Stack::EMPTY;
        }
        count = 2;
    }

    let mut new_item = input.with_count(count);
    if is_damageable(&new_item) {
        let c = components::ids();
        let default_max = rine_data::get().items.get(new_item.item).map_or(0, |i| i.max_damage as i32);
        if durability != default_max {
            new_item.set_component_nbt(c.max_damage, Tag::Int(durability));
        } else {
            new_item.clear_component(c.max_damage);
        }
        new_item.damage = (durability - remaining).max(0).min(u16::MAX as i32) as u16;
    }

    merge_enchants_from(&mut new_item, additional);
    remove_non_curses_from(new_item)
}

/// Vanilla `GrindstoneMenu.computeResult(ItemStack input, ItemStack additional)`.
pub fn compute_result(input: &Stack, additional: &Stack) -> Stack {
    let has_any = !input.is_empty() || !additional.is_empty();
    if !has_any {
        return Stack::EMPTY;
    }
    if input.count > 1 || additional.count > 1 {
        return Stack::EMPTY;
    }
    if !input.is_empty() && !additional.is_empty() {
        merge_items(input, additional)
    } else {
        let item = if !input.is_empty() { input } else { additional };
        if !has_any_enchantments(item) {
            Stack::EMPTY
        } else {
            remove_non_curses_from(item.clone())
        }
    }
}

/// Vanilla `GrindstoneMenu` result slot `getExperienceFromItem(ItemStack)`.
fn experience_from_item(item: &Stack) -> i32 {
    if item.is_empty() {
        return 0;
    }
    let mut amount = 0i32;
    for (eid, lvl) in read_crafting_enchantments(item) {
        if !is_curse(eid) {
            amount += enchanting::enchantment_min_cost(eid, lvl);
        }
    }
    amount
}

/// Vanilla `GrindstoneMenu` result slot `getExperienceAmount(Level)`.
pub fn compute_xp_drop(input: &Stack, additional: &Stack, rng_seed: u64) -> i32 {
    let amount = experience_from_item(input) + experience_from_item(additional);
    if amount <= 0 {
        return 0;
    }
    let half = (amount + 1) / 2;
    let mut rng = enchanting::LegacyRng::new(rng_seed as i64);
    half + rng.next_int(half)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(name: &str) -> u32 {
        rine_data::get().items.by_name(name).unwrap().id
    }

    #[test]
    fn disenchant_single_item_strips_non_curses_and_resets_repair_cost() {
        rine_data::init();
        let c = components::ids();
        let mut sword = Stack::damaged(id("minecraft:diamond_sword"), 1, 100);
        sword.set_component_nbt(
            c.enchantments,
            Tag::compound()
                .with("minecraft:sharpness", Tag::Int(5))
                .with("minecraft:unbreaking", Tag::Int(3)),
        );
        sword.set_component_nbt(c.repair_cost, Tag::Int(7));

        assert!(may_place_input(&sword));
        let res = compute_result(&sword, &Stack::EMPTY);
        assert_eq!(res.item, sword.item);
        assert_eq!(res.damage, 100);
        assert!(!has_any_enchantments(&res));
        assert!(res.component_nbt(c.repair_cost).is_none());

        // Sharpness V min_cost = 1 + 11*4 = 45; Unbreaking III min_cost = 5 + 8*2 = 21; total = 66, half = 33 -> [33, 65].
        let xp = compute_xp_drop(&sword, &Stack::EMPTY, 12345);
        assert!((33..=65).contains(&xp), "unexpected xp {xp}");
    }

    #[test]
    fn disenchant_enchanted_book_transmutes_to_plain_book_unless_cursed() {
        rine_data::init();
        let c = components::ids();
        let mut book = Stack::new(id("minecraft:enchanted_book"), 1);
        book.set_component_nbt(c.stored_enchantments, Tag::compound().with("minecraft:mending", Tag::Int(1)));
        let res = compute_result(&book, &Stack::EMPTY);
        assert_eq!(res.item, id("minecraft:book"));
        assert!(!has_any_enchantments(&res));

        let mut cursed_book = Stack::new(id("minecraft:enchanted_book"), 1);
        cursed_book.set_component_nbt(
            c.stored_enchantments,
            Tag::compound()
                .with("minecraft:mending", Tag::Int(1))
                .with("minecraft:vanishing_curse", Tag::Int(1)),
        );
        let res2 = compute_result(&cursed_book, &Stack::EMPTY);
        assert_eq!(res2.item, id("minecraft:enchanted_book"));
        let stored = res2.component_nbt(c.stored_enchantments).unwrap();
        assert_eq!(stored.get_int_or("minecraft:vanishing_curse", 0), 1);
        assert_eq!(stored.get_int_or("minecraft:mending", 0), 0);
        assert_eq!(res2.component_nbt(c.repair_cost).and_then(Tag::as_int), Some(1));
    }

    #[test]
    fn merge_two_damaged_items_adds_five_percent_bonus_and_keeps_curses() {
        rine_data::init();
        let c = components::ids();
        let max_d = rine_data::get().items.by_name("minecraft:iron_pickaxe").unwrap().max_damage as i32; // 250
        let mut a = Stack::damaged(id("minecraft:iron_pickaxe"), 1, 200); // rem 50
        a.set_component_nbt(c.enchantments, Tag::compound().with("minecraft:efficiency", Tag::Int(2)));
        let mut b = Stack::damaged(id("minecraft:iron_pickaxe"), 1, 150); // rem 100
        b.set_component_nbt(c.enchantments, Tag::compound().with("minecraft:vanishing_curse", Tag::Int(1)));

        let res = compute_result(&a, &b);
        // rem = 50 + 100 + 250*5/100 = 162 -> damage = 250 - 162 = 88
        assert_eq!(res.damage as i32, max_d - (50 + 100 + max_d * 5 / 100));
        let enchs = res.component_nbt(c.enchantments).unwrap();
        assert_eq!(enchs.get_int_or("minecraft:vanishing_curse", 0), 1);
        assert_eq!(enchs.get_int_or("minecraft:efficiency", 0), 0);
        assert_eq!(res.component_nbt(c.repair_cost).and_then(Tag::as_int), Some(1));
    }

    #[test]
    fn unenchanted_single_damaged_item_produces_no_result() {
        rine_data::init();
        let sword = Stack::damaged(id("minecraft:diamond_sword"), 1, 50);
        assert!(may_place_input(&sword));
        assert!(compute_result(&sword, &Stack::EMPTY).is_empty());
    }
}
