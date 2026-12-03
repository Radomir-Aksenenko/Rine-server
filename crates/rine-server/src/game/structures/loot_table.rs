//! Vanilla 26.3 structure/chest/archaeology/dispenser/vault/spawner loot table evaluator
//! (`rine_data::raw::STRUCTURE_LOOT_Z` — all 103 non-block loot tables).

use std::io::Read;
use std::sync::OnceLock;

use ahash::AHashMap;
use rine_protocol::nbt::Tag;
use rine_worldgen::random::{Legacy, Rng};
use serde_json::Value;

use crate::components;
use crate::stack::Stack;

#[derive(Clone, Debug)]
enum NumProvider {
    Const(f32),
    Uniform(f32, f32),
    Binomial(i32, f32),
}

impl NumProvider {
    fn parse(v: &Value) -> Self {
        if let Some(n) = v.as_f64() {
            return Self::Const(n as f32);
        }
        match v["type"].as_str() {
            Some("minecraft:constant") => Self::Const(v["value"].as_f64().unwrap_or(1.0) as f32),
            Some("minecraft:uniform") => Self::Uniform(
                v["min"].as_f64().unwrap_or(0.0) as f32,
                v["max"].as_f64().unwrap_or(1.0) as f32,
            ),
            Some("minecraft:binomial") => Self::Binomial(
                v["n"].as_i64().unwrap_or(1) as i32,
                v["p"].as_f64().unwrap_or(0.5) as f32,
            ),
            _ => Self::Const(1.0),
        }
    }

    fn int(&self, rng: &mut Legacy) -> i32 {
        match *self {
            Self::Const(v) => v.round() as i32,
            Self::Uniform(lo, hi) => {
                let (a, b) = (lo.floor() as i32, hi.floor() as i32);
                if b <= a {
                    a
                } else {
                    a + rng.next_int_bound(b - a + 1)
                }
            }
            Self::Binomial(n, p) => {
                let mut acc = 0;
                for _ in 0..n.max(0) {
                    if rng.next_float() < p {
                        acc += 1;
                    }
                }
                acc
            }
        }
    }

    fn float(&self, rng: &mut Legacy) -> f32 {
        match *self {
            Self::Const(v) => v,
            Self::Uniform(lo, hi) => {
                if hi <= lo {
                    lo
                } else {
                    lo + rng.next_float() * (hi - lo)
                }
            }
            Self::Binomial(n, p) => self.int(rng) as f32 + (n as f32 * 0.0 + p * 0.0),
        }
    }
}

#[derive(Clone, Debug)]
enum LootFn {
    SetCount { count: NumProvider, add: bool },
    SetDamage { damage: NumProvider },
    SetPotion(String),
    SetOminousAmplifier(NumProvider),
    EnchantRandomly,
    EnchantWithLevels(NumProvider),
    ExplorationMap,
}

#[derive(Clone, Debug)]
enum LootCond {
    RandomChance(f32),
}

#[derive(Clone, Debug)]
struct Entry {
    kind: EntryKind,
    weight: i32,
    conds: Vec<LootCond>,
    fns: Vec<LootFn>,
}

#[derive(Clone, Debug)]
enum EntryKind {
    Empty,
    Item(u32),
    Tag(Vec<u32>),
    Table(String),
    Alternatives(Vec<Entry>),
    Group(Vec<Entry>),
}

#[derive(Clone, Debug)]
struct Pool {
    rolls: NumProvider,
    conds: Vec<LootCond>,
    entries: Vec<Entry>,
    fns: Vec<LootFn>,
}

#[derive(Clone, Debug)]
struct LootTable {
    pools: Vec<Pool>,
    fns: Vec<LootFn>,
}

struct LootBank {
    tables: AHashMap<String, LootTable>,
    max_stack: Vec<u8>,
    max_damage: Vec<i32>,
    enchanted_book: u32,
}

fn bank() -> &'static LootBank {
    static BANK: OnceLock<LootBank> = OnceLock::new();
    BANK.get_or_init(build_bank)
}

fn build_bank() -> LootBank {
    let d = rine_data::init();
    let mut dec = flate2::read::ZlibDecoder::new(rine_data::raw::STRUCTURE_LOOT_Z);
    let mut raw = Vec::with_capacity(200 * 1024);
    dec.read_to_end(&mut raw).expect("decompress structure_loot.json.z");
    let map: serde_json::Map<String, Value> = serde_json::from_slice(&raw).expect("parse structure_loot.json");
    let mut tables = AHashMap::with_capacity(map.len());
    for (k, v) in map {
        tables.insert(k, parse_table(d, &v));
    }
    let max_stack = d.items.items.iter().map(|i| i.max_stack as u8).collect();
    let max_damage = d.items.items.iter().map(|i| i.max_damage as i32).collect();
    let enchanted_book = d.items.by_name("minecraft:enchanted_book").map_or(0, |i| i.id);
    LootBank { tables, max_stack, max_damage, enchanted_book }
}

fn parse_table(d: &rine_data::Data, v: &Value) -> LootTable {
    let pools = v["pools"]
        .as_array()
        .map(|a| a.iter().map(|p| parse_pool(d, p)).collect())
        .unwrap_or_default();
    let fns = parse_fns(&v["functions"]);
    LootTable { pools, fns }
}

fn parse_pool(d: &rine_data::Data, v: &Value) -> Pool {
    let rolls = NumProvider::parse(&v["rolls"]);
    let conds = parse_conds(&v["conditions"]);
    let entries = v["entries"]
        .as_array()
        .map(|a| a.iter().map(|e| parse_entry(d, e)).collect())
        .unwrap_or_default();
    let fns = parse_fns(&v["functions"]);
    Pool { rolls, conds, entries, fns }
}

fn parse_entry(d: &rine_data::Data, v: &Value) -> Entry {
    let weight = v["weight"].as_i64().unwrap_or(1).max(1) as i32;
    let conds = parse_conds(&v["conditions"]);
    let fns = parse_fns(&v["functions"]);
    let kind = match v["type"].as_str() {
        Some("minecraft:item") => {
            let id = v["name"].as_str().and_then(|n| d.items.by_name(n)).map_or(0, |i| i.id);
            if id == 0 { EntryKind::Empty } else { EntryKind::Item(id) }
        }
        Some("minecraft:tag") => {
            let tag = v["name"].as_str().unwrap_or("");
            let short = tag.strip_prefix("minecraft:").unwrap_or(tag);
            let ids = d
                .registries
                .tags
                .get("minecraft:item")
                .and_then(|m| m.get(short).or_else(|| m.get(tag)))
                .map(|list| list.iter().filter_map(|n| d.items.by_name(n).map(|i| i.id)).collect())
                .unwrap_or_default();
            EntryKind::Tag(ids)
        }
        Some("minecraft:loot_table") => {
            let name = v["value"].as_str().unwrap_or("").to_string();
            EntryKind::Table(name)
        }
        Some("minecraft:alternatives") => {
            let ch = v["children"].as_array().map(|a| a.iter().map(|e| parse_entry(d, e)).collect()).unwrap_or_default();
            EntryKind::Alternatives(ch)
        }
        Some("minecraft:group") | Some("minecraft:sequence") => {
            let ch = v["children"].as_array().map(|a| a.iter().map(|e| parse_entry(d, e)).collect()).unwrap_or_default();
            EntryKind::Group(ch)
        }
        _ => EntryKind::Empty,
    };
    Entry { kind, weight, conds, fns }
}

fn parse_conds(v: &Value) -> Vec<LootCond> {
    let Some(arr) = v.as_array() else { return Vec::new() };
    let mut out = Vec::new();
    for c in arr {
        if c["condition"].as_str() == Some("minecraft:random_chance") {
            let chance = c["chance"].as_f64().unwrap_or(1.0) as f32;
            out.push(LootCond::RandomChance(chance));
        }
    }
    out
}

fn parse_fns(v: &Value) -> Vec<LootFn> {
    let Some(arr) = v.as_array() else { return Vec::new() };
    let mut out = Vec::new();
    for f in arr {
        match f["function"].as_str() {
            Some("minecraft:set_count") => out.push(LootFn::SetCount {
                count: NumProvider::parse(&f["count"]),
                add: f["add"].as_bool().unwrap_or(false),
            }),
            Some("minecraft:set_damage") => out.push(LootFn::SetDamage {
                damage: NumProvider::parse(&f["damage"]),
            }),
            Some("minecraft:set_potion") => {
                if let Some(id) = f["id"].as_str() {
                    out.push(LootFn::SetPotion(id.to_string()));
                }
            }
            Some("minecraft:set_ominous_bottle_amplifier") => {
                out.push(LootFn::SetOminousAmplifier(NumProvider::parse(&f["amplifier"])));
            }
            Some("minecraft:enchant_randomly") => out.push(LootFn::EnchantRandomly),
            Some("minecraft:enchant_with_levels") => {
                out.push(LootFn::EnchantWithLevels(NumProvider::parse(&f["levels"])));
            }
            Some("minecraft:exploration_map") => out.push(LootFn::ExplorationMap),
            _ => {}
        }
    }
    out
}

fn eval_conds(conds: &[LootCond], rng: &mut Legacy) -> bool {
    for c in conds {
        match *c {
            LootCond::RandomChance(p) => {
                if rng.next_float() >= p {
                    return false;
                }
            }
        }
    }
    true
}

fn apply_fns(b: &LootBank, fns: &[LootFn], stack: &mut Stack, rng: &mut Legacy) {
    if stack.is_empty() {
        return;
    }
    for f in fns {
        match f {
            LootFn::SetCount { count, add } => {
                let n = count.int(rng);
                let next = if *add { stack.count + n } else { n };
                let max = *b.max_stack.get(stack.item as usize).unwrap_or(&64) as i32;
                stack.count = next.clamp(0, max);
            }
            LootFn::SetDamage { damage } => {
                let max_d = *b.max_damage.get(stack.item as usize).unwrap_or(&0);
                if max_d > 0 {
                    let frac = 1.0 - damage.float(rng).clamp(0.0, 1.0);
                    stack.damage = (frac * max_d as f32).floor().clamp(0.0, u16::MAX as f32) as u16;
                }
            }
            LootFn::SetPotion(id) => {
                let c = components::ids();
                stack.set_component_nbt(c.potion_contents, Tag::compound().with("potion", Tag::String(id.clone())));
            }
            LootFn::SetOminousAmplifier(np) => {
                let amp = np.int(rng).clamp(0, 4);
                let c = components::ids();
                stack.set_component_nbt(c.ominous_bottle_amplifier, Tag::Int(amp));
            }
            LootFn::EnchantRandomly | LootFn::EnchantWithLevels(_) => {
                // Convert plain book to enchanted_book if enchanting a book (vanilla EnchantmentHelper)
                let book_id = rine_data::get().items.by_name("minecraft:book").map_or(0, |i| i.id);
                if stack.item == book_id && b.enchanted_book != 0 {
                    stack.item = b.enchanted_book;
                }
            }
            LootFn::ExplorationMap => {
                if let Some(filled) = rine_data::get().items.by_name("minecraft:filled_map") {
                    stack.item = filled.id;
                }
            }
        }
    }
}

fn collect_entry(b: &LootBank, e: &Entry, rng: &mut Legacy, out: &mut Vec<Stack>, depth: u8) {
    if depth > 8 || !eval_conds(&e.conds, rng) {
        return;
    }
    let start = out.len();
    match &e.kind {
        EntryKind::Empty => {}
        EntryKind::Item(id) => out.push(Stack::new(*id, 1)),
        EntryKind::Tag(ids) => {
            if !ids.is_empty() {
                let id = ids[rng.next_int_bound(ids.len() as i32) as usize];
                out.push(Stack::new(id, 1));
            }
        }
        EntryKind::Table(name) => {
            let full = if name.contains(':') { name.clone() } else { format!("minecraft:{name}") };
            if let Some(t) = b.tables.get(&full) {
                eval_table(b, t, rng, out, depth + 1);
            }
        }
        EntryKind::Alternatives(ch) => {
            for c in ch {
                let before = out.len();
                collect_entry(b, c, rng, out, depth + 1);
                if out.len() > before {
                    break;
                }
            }
        }
        EntryKind::Group(ch) => {
            for c in ch {
                collect_entry(b, c, rng, out, depth + 1);
            }
        }
    }
    for st in &mut out[start..] {
        apply_fns(b, &e.fns, st, rng);
    }
    out.retain(|s| !s.is_empty());
}

fn eval_table(b: &LootBank, table: &LootTable, rng: &mut Legacy, out: &mut Vec<Stack>, depth: u8) {
    if depth > 8 {
        return;
    }
    let start = out.len();
    for pool in &table.pools {
        if !eval_conds(&pool.conds, rng) || pool.entries.is_empty() {
            continue;
        }
        let rolls = pool.rolls.int(rng).max(0);
        let total_w: i32 = pool.entries.iter().map(|e| e.weight).sum();
        if total_w <= 0 {
            continue;
        }
        for _ in 0..rolls {
            let mut pick = rng.next_int_bound(total_w);
            for e in &pool.entries {
                pick -= e.weight;
                if pick < 0 {
                    let p_start = out.len();
                    collect_entry(b, e, rng, out, depth + 1);
                    for st in &mut out[p_start..] {
                        apply_fns(b, &pool.fns, st, rng);
                    }
                    break;
                }
            }
        }
    }
    for st in &mut out[start..] {
        apply_fns(b, &table.fns, st, rng);
    }
    out.retain(|s| !s.is_empty());
}

/// Roll raw loot stacks for `table_id` with `seed`.
/// Delegates to the full Vanilla 26.3 loot catalog (`components::loot_catalog::roll_chest_or_vault`,
/// all 1447 tables including Vault & Trial Spawner) and falls back to the legacy bank if empty.
pub fn roll_items(table_id: &str, seed: i64) -> Vec<Stack> {
    let rolled = crate::components::loot_catalog::roll_chest_or_vault(table_id, 0.0, None, seed as u64);
    if !rolled.is_empty() {
        return rolled
            .into_iter()
            .map(|t| Stack { item: t.item, count: t.count, damage: t.damage, patch: t.patch })
            .collect();
    }
    let b = bank();
    let full = if table_id.contains(':') { table_id.to_string() } else { format!("minecraft:{table_id}") };
    let Some(table) = b.tables.get(&full) else {
        return Vec::new();
    };
    let mut rng = Legacy::new(seed);
    let mut out = Vec::new();
    eval_table(b, table, &mut rng, &mut out, 0);
    out
}

/// Vanilla `LootTable.fill`: roll items and shuffle/split across `size` container slots.
pub fn fill_container(table_id: &str, seed: i64, size: usize) -> Vec<Stack> {
    let mut items = vec![Stack::EMPTY; size];
    if size == 0 {
        return items;
    }
    let mut rolled = roll_items(table_id, seed);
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
    bank().tables.len()
}
