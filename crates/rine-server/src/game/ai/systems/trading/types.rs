//! Core vanilla 26.3 merchant & villager trading data structures.
//!
//! Mirrors `ItemCost`, `MerchantOffer`, `MerchantOffers`, `VillagerData`,
//! `GossipType`, and `GossipContainer` with zero-allocation hot-path helpers.

use crate::components::{self, ComponentPatch};
use crate::stack::Stack;
use ahash::AHashMap;
use rine_protocol::nbt::Tag;
use std::sync::Arc;
use uuid::Uuid;

pub const MIN_VILLAGER_LEVEL: i32 = 1;
pub const MAX_VILLAGER_LEVEL: i32 = 5;
pub const NEXT_LEVEL_XP_THRESHOLDS: [i32; 5] = [0, 10, 70, 150, 250];

pub const VTYPE_DESERT: u8 = 0;
pub const VTYPE_JUNGLE: u8 = 1;
pub const VTYPE_PLAINS: u8 = 2;
pub const VTYPE_SAVANNA: u8 = 3;
pub const VTYPE_SNOW: u8 = 4;
pub const VTYPE_SWAMP: u8 = 5;
pub const VTYPE_TAIGA: u8 = 6;

pub const PROF_NONE: u8 = 0;
pub const PROF_ARMORER: u8 = 1;
pub const PROF_BUTCHER: u8 = 2;
pub const PROF_CARTOGRAPHER: u8 = 3;
pub const PROF_CLERIC: u8 = 4;
pub const PROF_FARMER: u8 = 5;
pub const PROF_FISHERMAN: u8 = 6;
pub const PROF_FLETCHER: u8 = 7;
pub const PROF_LEATHERWORKER: u8 = 8;
pub const PROF_LIBRARIAN: u8 = 9;
pub const PROF_MASON: u8 = 10;
pub const PROF_NITWIT: u8 = 11;
pub const PROF_SHEPHERD: u8 = 12;
pub const PROF_TOOLSMITH: u8 = 13;
pub const PROF_WEAPONSMITH: u8 = 14;

#[inline]
pub fn item_max_stack(item: u32) -> i32 {
    rine_data::get().items.get(item).map_or(64, |i| i.max_stack.clamp(1, 99))
}

/// Vanilla `VillagerData(type, profession, level)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VillagerData {
    pub vtype: u8,
    pub prof: u8,
    pub level: i32,
}

impl Default for VillagerData {
    #[inline]
    fn default() -> Self {
        Self { vtype: VTYPE_PLAINS, prof: PROF_NONE, level: 1 }
    }
}

impl VillagerData {
    #[inline]
    pub const fn can_level_up(level: i32) -> bool {
        level >= MIN_VILLAGER_LEVEL && level < MAX_VILLAGER_LEVEL
    }

    #[inline]
    pub fn max_xp_per_level(level: i32) -> i32 {
        if Self::can_level_up(level) {
            NEXT_LEVEL_XP_THRESHOLDS[level as usize]
        } else {
            0
        }
    }
}

/// Vanilla `ItemCost(item, count, components)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemCost {
    pub item: u32,
    pub count: i32,
    pub patch: Option<Arc<ComponentPatch>>,
}

impl ItemCost {
    #[inline]
    pub fn new(item: u32, count: i32) -> Self {
        Self { item, count: count.max(1), patch: None }
    }

    #[inline]
    pub fn with_patch(item: u32, count: i32, patch: ComponentPatch) -> Self {
        let patch = (!patch.is_empty()).then(|| Arc::new(patch));
        Self { item, count: count.max(1), patch }
    }

    /// Vanilla `ItemCost.test(ItemStack)`: matches item id and expected component predicate.
    #[inline]
    pub fn test(&self, stack: &Stack) -> bool {
        if stack.is_empty() || stack.item != self.item {
            return false;
        }
        match self.patch.as_deref() {
            None => true,
            Some(p) => {
                if p.matches_patch(stack.patch.as_deref()) {
                    return true;
                }
                // Fallback for short-string vs compound `potion_contents` representation
                let pc_id = components::ids().potion_contents;
                if let Some(expected_pc) = p.get_nbt(pc_id) {
                    if let Some(actual_pc) = stack.component_nbt(pc_id) {
                        let exp = crate::potion::PotionContentsData::from_nbt(expected_pc);
                        let act = crate::potion::PotionContentsData::from_nbt(actual_pc);
                        return exp == act;
                    }
                }
                false
            }
        }
    }

    pub fn to_nbt(&self) -> Tag {
        let reg = rine_data::get().registries.reg("minecraft:item");
        let mut c = Tag::compound()
            .with("id", Tag::String(reg.name(self.item).unwrap_or("minecraft:air").to_string()))
            .with("count", Tag::Int(self.count));
        if let Some(patch) = self.patch.as_deref() {
            if let Some(comps) = components::patch_to_nbt(0, Some(patch)) {
                c.put("components", comps);
            }
        }
        c
    }

    pub fn from_nbt(t: &Tag) -> Option<Self> {
        let reg = rine_data::get().registries.reg("minecraft:item");
        let item = reg.id_with_default_ns(t.get_str("id")?)?;
        let count = t.get_int_or("count", 1).max(1);
        let (_, patch) = t.get("components").map(components::patch_from_nbt).unwrap_or((0, None));
        Some(Self { item, count, patch: patch.filter(|p| !p.is_empty()).map(Arc::new) })
    }
}

/// Vanilla `MerchantOffer`.
#[derive(Clone, Debug)]
pub struct MerchantOffer {
    pub cost_a: ItemCost,
    pub cost_b: Option<ItemCost>,
    pub result: Stack,
    pub uses: i32,
    pub max_uses: i32,
    pub reward_exp: bool,
    pub special_price_diff: i32,
    pub demand: i32,
    pub price_multiplier: f32,
    pub xp: i32,
}

impl MerchantOffer {
    pub fn new(cost_a: ItemCost, cost_b: Option<ItemCost>, result: Stack, max_uses: i32, xp: i32, price_multiplier: f32) -> Self {
        Self {
            cost_a,
            cost_b,
            result,
            uses: 0,
            max_uses: max_uses.max(1),
            reward_exp: true,
            special_price_diff: 0,
            demand: 0,
            price_multiplier,
            xp: xp.max(0),
        }
    }

    /// Vanilla `MerchantOffer.getModifiedCostCount` (+ 26.3 `minecraft:additional_trade_cost`).
    #[inline]
    pub fn modified_cost_a_count(&self) -> i32 {
        let extra = self
            .result
            .component_nbt(components::ids().additional_trade_cost)
            .and_then(|t| match t {
                Tag::Int(n) => Some(*n),
                _ => None,
            })
            .unwrap_or(0);
        let base_price = self.cost_a.count + extra;
        let demand_diff = ((base_price as f32) * (self.demand as f32) * self.price_multiplier).floor() as i32;
        let demand_diff = demand_diff.max(0);
        (base_price + demand_diff + self.special_price_diff).clamp(1, item_max_stack(self.cost_a.item))
    }

    #[inline]
    pub fn is_out_of_stock(&self) -> bool {
        self.uses >= self.max_uses
    }

    #[inline]
    pub fn needs_restock(&self) -> bool {
        self.uses > 0
    }

    /// Vanilla `MerchantOffer.updateDemand`: `demand + uses - (maxUses - uses)`.
    #[inline]
    pub fn update_demand(&mut self) {
        self.demand = self.demand + self.uses - (self.max_uses - self.uses);
    }

    /// Vanilla `MerchantOffer.satisfiedBy`.
    #[inline]
    pub fn satisfied_by(&self, buy_a: &Stack, buy_b: &Stack) -> bool {
        if !self.cost_a.test(buy_a) || buy_a.count < self.modified_cost_a_count() {
            return false;
        }
        match &self.cost_b {
            None => buy_b.is_empty(),
            Some(cb) => cb.test(buy_b) && buy_b.count >= cb.count,
        }
    }

    /// Vanilla `MerchantOffer.take`.
    pub fn take(&self, buy_a: &mut Stack, buy_b: &mut Stack) -> bool {
        if !self.satisfied_by(buy_a, buy_b) {
            return false;
        }
        let need_a = self.modified_cost_a_count();
        buy_a.count -= need_a;
        if buy_a.count <= 0 {
            *buy_a = Stack::EMPTY;
        }
        if let Some(cb) = &self.cost_b {
            buy_b.count -= cb.count;
            if buy_b.count <= 0 {
                *buy_b = Stack::EMPTY;
            }
        }
        true
    }

    pub fn to_nbt(&self) -> Tag {
        let mut c = Tag::compound();
        c.put("buy", self.cost_a.to_nbt());
        if let Some(cb) = &self.cost_b {
            c.put("buyB", cb.to_nbt());
        }
        c.put("sell", self.result.to_nbt());
        c.put("uses", Tag::Int(self.uses));
        c.put("maxUses", Tag::Int(self.max_uses));
        c.put("rewardExp", Tag::bool(self.reward_exp));
        c.put("specialPrice", Tag::Int(self.special_price_diff));
        c.put("demand", Tag::Int(self.demand));
        c.put("priceMultiplier", Tag::Float(self.price_multiplier));
        c.put("xp", Tag::Int(self.xp));
        c
    }

    pub fn from_nbt(t: &Tag) -> Option<Self> {
        let cost_a = ItemCost::from_nbt(t.get("buy")?)?;
        let cost_b = t.get("buyB").and_then(ItemCost::from_nbt);
        let result = Stack::from_nbt(t.get("sell")?)?;
        Some(Self {
            cost_a,
            cost_b,
            result,
            uses: t.get_int_or("uses", 0),
            max_uses: t.get_int_or("maxUses", 4).max(1),
            reward_exp: t.get_bool_or("rewardExp", true),
            special_price_diff: t.get_int_or("specialPrice", 0),
            demand: t.get_int_or("demand", 0),
            price_multiplier: t.get("priceMultiplier").and_then(Tag::as_float).unwrap_or(0.0),
            xp: t.get_int_or("xp", 1),
        })
    }
}

/// Vanilla `MerchantOffers.getRecipeFor(buyA, buyB, selectionHint)`.
pub fn get_recipe_for(offers: &[MerchantOffer], buy_a: &Stack, buy_b: &Stack, selection_hint: i32) -> Option<usize> {
    if selection_hint > 0 && (selection_hint as usize) < offers.len() {
        let idx = selection_hint as usize;
        return offers[idx].satisfied_by(buy_a, buy_b).then_some(idx);
    }
    offers.iter().position(|o| o.satisfied_by(buy_a, buy_b))
}

/// Returns `(offer_idx, reversed_slots)` matching `MerchantContainer.updateSellItem` slot ordering.
pub fn get_recipe_or_swapped(offers: &[MerchantOffer], slot0: &Stack, slot1: &Stack, selection_hint: i32) -> Option<(usize, bool)> {
    let (buy_a, buy_b, rev0) = if slot0.is_empty() { (slot1, &Stack::EMPTY, true) } else { (slot0, slot1, false) };
    if buy_a.is_empty() || offers.is_empty() {
        return None;
    }
    if let Some(i) = get_recipe_for(offers, buy_a, buy_b, selection_hint).filter(|&i| !offers[i].is_out_of_stock()) {
        return Some((i, rev0));
    }
    if let Some(i) = get_recipe_for(offers, buy_b, buy_a, selection_hint).filter(|&i| !offers[i].is_out_of_stock()) {
        return Some((i, !rev0));
    }
    None
}

/// Vanilla `MerchantContainer.updateSellItem()`.
/// Returns `(active_offer_idx, sell_stack, future_xp)`.
pub fn compute_sell_item(offers: &[MerchantOffer], slot0: &Stack, slot1: &Stack, selection_hint: i32) -> (Option<usize>, Stack, i32) {
    let (buy_a, buy_b) = if slot0.is_empty() { (slot1, &Stack::EMPTY) } else { (slot0, slot1) };
    if buy_a.is_empty() || offers.is_empty() {
        return (None, Stack::EMPTY, 0);
    }
    let mut idx_opt = get_recipe_for(offers, buy_a, buy_b, selection_hint);
    if idx_opt.is_none_or(|i| offers[i].is_out_of_stock()) {
        let swapped = get_recipe_for(offers, buy_b, buy_a, selection_hint);
        if swapped.is_some() {
            idx_opt = swapped;
        }
    }
    if let Some(idx) = idx_opt {
        let offer = &offers[idx];
        if !offer.is_out_of_stock() {
            return (Some(idx), offer.result.clone(), offer.xp);
        }
        return (Some(idx), Stack::EMPTY, 0);
    }
    (None, Stack::EMPTY, 0)
}

/// Vanilla `GossipType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum GossipType {
    MajorNegative = 0,
    MinorNegative = 1,
    MinorPositive = 2,
    MajorPositive = 3,
    Trading = 4,
}

impl GossipType {
    pub const ALL: [GossipType; 5] = [
        GossipType::MajorNegative,
        GossipType::MinorNegative,
        GossipType::MinorPositive,
        GossipType::MajorPositive,
        GossipType::Trading,
    ];

    #[inline]
    pub const fn id(self) -> &'static str {
        match self {
            Self::MajorNegative => "major_negative",
            Self::MinorNegative => "minor_negative",
            Self::MinorPositive => "minor_positive",
            Self::MajorPositive => "major_positive",
            Self::Trading => "trading",
        }
    }

    #[inline]
    pub fn from_id(s: &str) -> Option<Self> {
        match s {
            "major_negative" => Some(Self::MajorNegative),
            "minor_negative" => Some(Self::MinorNegative),
            "minor_positive" => Some(Self::MinorPositive),
            "major_positive" => Some(Self::MajorPositive),
            "trading" => Some(Self::Trading),
            _ => None,
        }
    }

    #[inline]
    pub const fn weight(self) -> i32 {
        match self {
            Self::MajorNegative => -5,
            Self::MinorNegative => -1,
            Self::MinorPositive => 1,
            Self::MajorPositive => 5,
            Self::Trading => 1,
        }
    }

    #[inline]
    pub const fn max(self) -> i32 {
        match self {
            Self::MajorNegative => 100,
            Self::MinorNegative => 200,
            Self::MinorPositive => 25,
            Self::MajorPositive => 20,
            Self::Trading => 25,
        }
    }

    #[inline]
    pub const fn decay_per_day(self) -> i32 {
        match self {
            Self::MajorNegative => 10,
            Self::MinorNegative => 20,
            Self::MinorPositive => 1,
            Self::MajorPositive => 0,
            Self::Trading => 2,
        }
    }

    /// Exact Vanilla `GossipType.decayPerTransfer` (`GossipType.java:7-11`).
    #[inline]
    pub const fn decay_per_transfer(self) -> i32 {
        match self {
            Self::MajorNegative => 10,
            Self::MinorNegative => 20,
            Self::MinorPositive => 5,
            Self::MajorPositive => 20,
            Self::Trading => 20,
        }
    }
}

/// Vanilla `GossipContainer`: per-player reputation values stored compactly as `[i32; 5]`.
#[derive(Clone, Debug, Default)]
pub struct GossipContainer {
    entries: AHashMap<Uuid, [i32; 5]>,
}

impl GossipContainer {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn add(&mut self, target: Uuid, kind: GossipType, amount: i32) {
        let arr = self.entries.entry(target).or_insert([0; 5]);
        let idx = kind as usize;
        let old = arr[idx];
        let sum = old + amount;
        let clamped = if sum > kind.max() { kind.max().max(old) } else { sum };
        arr[idx] = if clamped < 2 { 0 } else { clamped };
        if *arr == [0; 5] {
            self.entries.remove(&target);
        }
    }

    #[inline]
    pub fn reputation(&self, target: Uuid) -> i32 {
        let Some(arr) = self.entries.get(&target) else { return 0 };
        let mut total = 0i32;
        for kind in GossipType::ALL {
            total += arr[kind as usize] * kind.weight();
        }
        total
    }

    pub fn decay(&mut self) {
        self.entries.retain(|_, arr| {
            let mut any = false;
            for kind in GossipType::ALL {
                let idx = kind as usize;
                if arr[idx] > 0 {
                    let nv = arr[idx] - kind.decay_per_day();
                    arr[idx] = if nv < 2 { 0 } else { nv };
                }
                if arr[idx] > 0 {
                    any = true;
                }
            }
            any
        });
    }

    /// Exact Vanilla `GossipContainer.transferFrom(source, random, maxCount)` (`GossipContainer.java:82-121`).
    /// Selects up to `max_count` entries weighted by `|value * weight|`, decays by `decay_per_transfer`,
    /// and merges values `>= 2` using `max`. Returns count of distinct selected entries.
    pub fn transfer_from(&mut self, source: &GossipContainer, rng: &mut u64, max_count: usize) -> usize {
        if source.entries.is_empty() || max_count == 0 {
            return 0;
        }
        let mut flat: Vec<(Uuid, GossipType, i32, i32)> = Vec::new();
        let mut total_w = 0i32;
        for (&target, arr) in &source.entries {
            for kind in GossipType::ALL {
                let v = arr[kind as usize];
                let w = (v * kind.weight()).abs();
                if v > 0 && w > 0 {
                    total_w = total_w.saturating_add(w);
                    flat.push((target, kind, v, total_w - 1));
                }
            }
        }
        if flat.is_empty() || total_w <= 0 {
            return 0;
        }
        let mut selected: Vec<usize> = Vec::with_capacity(max_count);
        for _ in 0..max_count {
            let choice = crate::game::entity::ai::mobs::next_int(rng, total_w);
            let idx = flat.partition_point(|&(_, _, _, end)| end < choice).min(flat.len() - 1);
            if !selected.contains(&idx) {
                selected.push(idx);
            }
        }
        for idx in &selected {
            let (target, kind, val, _) = flat[*idx];
            let decayed = val - kind.decay_per_transfer();
            if decayed >= 2 {
                let arr = self.entries.entry(target).or_insert([0; 5]);
                let k = kind as usize;
                arr[k] = arr[k].max(decayed).min(kind.max());
            }
        }
        selected.len()
    }

    pub fn to_nbt(&self) -> Tag {
        let mut list = Vec::new();
        for (uuid, arr) in &self.entries {
            let bytes = uuid.as_u128();
            let u_arr = Tag::IntArray(vec![
                (bytes >> 96) as i32,
                (bytes >> 64) as i32,
                (bytes >> 32) as i32,
                bytes as i32,
            ]);
            for kind in GossipType::ALL {
                let v = arr[kind as usize];
                if v > 0 && kind.weight() != 0 {
                    list.push(
                        Tag::compound()
                            .with("Target", u_arr.clone())
                            .with("Type", Tag::String(kind.id().to_string()))
                            .with("Value", Tag::Int(v)),
                    );
                }
            }
        }
        Tag::List(list)
    }

    pub fn from_nbt(tag: &Tag) -> Self {
        let mut out = Self::default();
        let Tag::List(entries) = tag else { return out };
        for e in entries {
            let Some(target) = e.get_uuid("Target") else { continue };
            let Some(kind) = e.get_str("Type").and_then(GossipType::from_id) else { continue };
            let val = e.get_int_or("Value", 0);
            if val > 0 {
                out.entries.entry(target).or_insert([0; 5])[kind as usize] = val;
            }
        }
        out
    }
}

/// Per-mob trading & profession state attached to `Villager` and `WanderingTrader`.
#[derive(Clone, Debug)]
pub struct MerchantState {
    pub is_wandering_trader: bool,
    pub data: VillagerData,
    pub data_finalized: bool,
    pub villager_xp: i32,
    pub food_level: i8,
    pub offers: Option<Vec<MerchantOffer>>,
    pub gossips: GossipContainer,
    pub last_gossip_decay: i64,
    pub last_restock_time: i64,
    pub restocks_today: i32,
    pub last_restock_day: i64,
    pub despawn_delay: i32,
    pub unhappy_counter: i32,
    pub trading_player: Option<usize>,
    pub last_traded_player: Option<Uuid>,
    pub job_site: Option<([i32; 3], rine_world::DimensionId)>,
}

impl MerchantState {
    pub fn new_villager(vtype: u8) -> Self {
        Self {
            is_wandering_trader: false,
            data: VillagerData { vtype, prof: PROF_NONE, level: 1 },
            data_finalized: false,
            villager_xp: 0,
            food_level: 0,
            offers: None,
            gossips: GossipContainer::default(),
            last_gossip_decay: 0,
            last_restock_time: 0,
            restocks_today: 0,
            last_restock_day: 0,
            despawn_delay: 0,
            unhappy_counter: 0,
            trading_player: None,
            last_traded_player: None,
            job_site: None,
        }
    }

    pub fn new_wandering_trader() -> Self {
        Self {
            is_wandering_trader: true,
            data: VillagerData { vtype: VTYPE_PLAINS, prof: PROF_NONE, level: 1 },
            data_finalized: true,
            villager_xp: 0,
            food_level: 0,
            offers: None,
            gossips: GossipContainer::default(),
            last_gossip_decay: 0,
            last_restock_time: 0,
            restocks_today: 0,
            last_restock_day: 0,
            despawn_delay: 0,
            unhappy_counter: 0,
            trading_player: None,
            last_traded_player: None,
            job_site: None,
        }
    }
}
