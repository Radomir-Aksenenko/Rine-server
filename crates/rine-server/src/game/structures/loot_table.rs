//! Unified Vanilla 26.3 container/chest/archaeology/vault/spawner loot evaluator.
//!
//! Delegates 100% of table rolling to `components::loot_catalog` (`ALL_LOOT_TABLES_Z`,
//! 1447 Vanilla 26.3 tables) and implements Vanilla `LootTable.fill` slot shuffling/splitting.

use rine_worldgen::random::{Legacy, Rng};

use crate::components::loot_catalog;
use crate::stack::Stack;

/// Roll raw loot stacks for `table_id` with `seed` (zero luck, no origin).
pub fn roll_items(table_id: &str, seed: i64) -> Vec<Stack> {
    roll_items_with_luck_origin(table_id, 0.0, None, seed)
}

/// Roll raw loot stacks for `table_id` with player `luck`, optional `origin` (for exploration maps), and `seed`.
pub fn roll_items_with_luck_origin(table_id: &str, luck: f32, origin: Option<[f64; 3]>, seed: i64) -> Vec<Stack> {
    loot_catalog::roll_chest_or_vault(table_id, luck, origin, seed as u64)
        .into_iter()
        .map(|t| Stack { item: t.item, count: t.count, damage: t.damage, patch: t.patch })
        .filter(|s| !s.is_empty())
        .collect()
}

/// Vanilla `LootTable.fill`: roll items and shuffle/split across `size` container slots.
pub fn fill_container(table_id: &str, seed: i64, size: usize) -> Vec<Stack> {
    fill_container_with_luck_origin(table_id, 0.0, None, seed, size)
}

/// Vanilla `LootTable.fill` with explicit player `luck` and container `origin`.
pub fn fill_container_with_luck_origin(
    table_id: &str,
    luck: f32,
    origin: Option<[f64; 3]>,
    seed: i64,
    size: usize,
) -> Vec<Stack> {
    let mut items = vec![Stack::EMPTY; size];
    if size == 0 {
        return items;
    }
    let mut rolled = roll_items_with_luck_origin(table_id, luck, origin, seed);
    if rolled.is_empty() {
        return items;
    }
    let mut rng = Legacy::new(seed.wrapping_add(0x9E37_79B9_7F4A_7C15u64 as i64));
    let mut slots: Vec<usize> = (0..size).collect();
    for i in (2..=slots.len()).rev() {
        let j = rng.next_int_bound(i as i32) as usize;
        slots.swap(i - 1, j);
    }
    // Split multi-item stacks if more empty slots than stacks (vanilla `shuffleAndSplitItems`)
    let mut split_candidates: Vec<Stack> = Vec::new();
    let mut i = 0;
    while i < rolled.len() {
        if rolled[i].count > 1 && rolled.len() + split_candidates.len() < slots.len() {
            split_candidates.push(rolled.remove(i));
        } else {
            i += 1;
        }
    }
    while slots.len() > rolled.len() + split_candidates.len() && !split_candidates.is_empty() {
        let idx = rng.next_int_bound(split_candidates.len() as i32) as usize;
        let mut s = split_candidates.remove(idx);
        let half = (1 + rng.next_int_bound((s.count / 2).max(1))).min(s.count - 1);
        let part = s.with_count(half);
        s.count -= half;
        if s.count > 1 && rng.next_int_bound(2) == 0 {
            split_candidates.push(s);
        } else {
            rolled.push(s);
        }
        if part.count > 1 && rng.next_int_bound(2) == 0 {
            split_candidates.push(part);
        } else {
            rolled.push(part);
        }
    }
    rolled.extend(split_candidates);
    for (s, slot) in rolled.into_iter().zip(slots.into_iter()) {
        items[slot] = s;
    }
    items
}

pub fn table_count() -> usize {
    loot_catalog::catalog().len()
}
