//! Vanilla 26.3 `CampfireBlock`, `CampfireBlockEntity`, and `CampfireCookingRecipe`.
//!
//! All campfire block states, transitions (`lit`, `signal_fire`, `waterlogged`),
//! `ItemTags.DOUSES_CAMPFIRES`, and `minecraft:campfire_cooking` recipes are
//! precomputed once into flat O(1) lookup tables. `Campfire::cook_tick` and
//! `Campfire::cooldown_tick` perform zero heap allocations and zero string
//! comparisons on the tick hot path.

use crate::game::blockent;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use serde_json::Value;
use std::sync::OnceLock;

/// `CampfireBlockEntity.NUM_SLOTS`.
pub const SLOTS: usize = 4;
/// `CampfireBlockEntity.BURN_COOL_SPEED`.
pub const BURN_COOL_SPEED: i32 = 2;
/// `LevelEvent.SOUND_EXTINGUISH_FIRE`.
pub const LEVEL_EVENT_EXTINGUISH_FIRE: i32 = 1009;
/// Default vanilla campfire cooking time in ticks (`CampfireCookingRecipe`).
pub const DEFAULT_COOK_TIME: i32 = 600;

/// Precomputed `minecraft:campfire_cooking` recipe entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CampfireRecipe {
    pub result_item: u32,
    pub result_count: i32,
    pub cooking_time: i32,
}

struct CampfireLut {
    is_campfire: Vec<bool>,
    is_lit: Vec<bool>,
    is_waterlogged: Vec<bool>,
    is_signal_fire: Vec<bool>,
    with_lit_true: Vec<u16>,
    with_lit_false: Vec<u16>,
    with_signal_true: Vec<u16>,
    with_signal_false: Vec<u16>,
    with_waterlogged_douse: Vec<u16>,
    hay_block_id: u16,
    douses_campfire: Vec<bool>,
    recipes_by_input: Vec<Option<CampfireRecipe>>,
    be_type_id: u32,
}

static LUT: OnceLock<CampfireLut> = OnceLock::new();

fn resolve_recipe_items(v: &Value, out: &mut Vec<u32>) {
    let d = rine_data::get();
    match v {
        Value::String(s) => {
            if let Some(tag) = s.strip_prefix('#') {
                if let Some(list) = d.registries.tags.get("minecraft:item").and_then(|m| m.get(tag)) {
                    for name in list {
                        if let Some(it) = d.items.by_name(name) {
                            out.push(it.id);
                        }
                    }
                }
            } else if let Some(it) = d.items.by_name(s) {
                out.push(it.id);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                resolve_recipe_items(item, out);
            }
        }
        _ => {}
    }
}

fn lut() -> &'static CampfireLut {
    LUT.get_or_init(|| {
        let d = rine_data::get();
        let b = &d.blocks;
        let n_states = b.states.len();

        let mut is_campfire = vec![false; n_states];
        let mut is_lit = vec![false; n_states];
        let mut is_waterlogged = vec![false; n_states];
        let mut is_signal_fire = vec![false; n_states];
        let mut with_lit_true: Vec<u16> = (0..n_states as u16).collect();
        let mut with_lit_false: Vec<u16> = (0..n_states as u16).collect();
        let mut with_signal_true: Vec<u16> = (0..n_states as u16).collect();
        let mut with_signal_false: Vec<u16> = (0..n_states as u16).collect();
        let mut with_waterlogged_douse: Vec<u16> = (0..n_states as u16).collect();

        let campfire_blocks: Vec<&str> = d
            .registries
            .tags
            .get("minecraft:block")
            .and_then(|m| m.get("minecraft:campfires"))
            .map(|v| v.iter().map(String::as_str).collect())
            .unwrap_or_else(|| vec!["minecraft:campfire", "minecraft:soul_campfire"]);

        for name in campfire_blocks {
            if let Some(bi) = b.block(name) {
                for s in bi.min_state..(bi.min_state + bi.state_count) {
                    let st = s as u16;
                    let idx = s as usize;
                    is_campfire[idx] = true;
                    is_lit[idx] = b.get_prop(st, "lit") == Some("true");
                    is_waterlogged[idx] = b.get_prop(st, "waterlogged") == Some("true");
                    is_signal_fire[idx] = b.get_prop(st, "signal_fire") == Some("true");
                    with_lit_true[idx] = b.with_prop(st, "lit", "true").unwrap_or(st);
                    with_lit_false[idx] = b.with_prop(st, "lit", "false").unwrap_or(st);
                    with_signal_true[idx] = b.with_prop(st, "signal_fire", "true").unwrap_or(st);
                    with_signal_false[idx] = b.with_prop(st, "signal_fire", "false").unwrap_or(st);
                    let wl = b.with_prop(st, "waterlogged", "true").unwrap_or(st);
                    with_waterlogged_douse[idx] = b.with_prop(wl, "lit", "false").unwrap_or(wl);
                }
            }
        }

        let hay_block_id = b.block("minecraft:hay_block").map_or(u16::MAX, |bi| bi.id as u16);

        let n_items = d.items.items.len();
        let mut douses_campfire = vec![false; n_items];
        if let Some(list) = d.registries.tags.get("minecraft:item").and_then(|m| m.get("minecraft:douses_campfires")) {
            for name in list {
                if let Some(it) = d.items.by_name(name) {
                    if (it.id as usize) < n_items {
                        douses_campfire[it.id as usize] = true;
                    }
                }
            }
        }

        let mut recipes_by_input = vec![None; n_items];
        if let Ok(root) = serde_json::from_str::<Value>(rine_data::raw::RECIPES) {
            if let Some(map) = root.as_object() {
                let mut ing_buf = Vec::new();
                for r in map.values() {
                    if r.get("type").and_then(Value::as_str) != Some("minecraft:campfire_cooking") {
                        continue;
                    }
                    let Some(res_val) = r.get("result") else { continue };
                    let Some(res_id_str) = res_val.get("id").and_then(Value::as_str) else { continue };
                    let Some(res_item) = d.items.by_name(res_id_str) else { continue };
                    let result_count = res_val.get("count").and_then(Value::as_i64).unwrap_or(1) as i32;
                    let cooking_time = r
                        .get("cookingtime")
                        .and_then(Value::as_i64)
                        .unwrap_or(DEFAULT_COOK_TIME as i64) as i32;
                    let recipe = CampfireRecipe {
                        result_item: res_item.id,
                        result_count,
                        cooking_time,
                    };
                    ing_buf.clear();
                    if let Some(iv) = r.get("ingredient") {
                        resolve_recipe_items(iv, &mut ing_buf);
                    }
                    for &in_id in &ing_buf {
                        if (in_id as usize) < n_items {
                            recipes_by_input[in_id as usize] = Some(recipe);
                        }
                    }
                }
            }
        }

        let be_type_id = d
            .registries
            .id("minecraft:block_entity_type", "minecraft:campfire")
            .unwrap_or(0);

        CampfireLut {
            is_campfire,
            is_lit,
            is_waterlogged,
            is_signal_fire,
            with_lit_true,
            with_lit_false,
            with_signal_true,
            with_signal_false,
            with_waterlogged_douse,
            hay_block_id,
            douses_campfire,
            recipes_by_input,
            be_type_id,
        }
    })
}

/// True when `state` is in `#minecraft:campfires` (`campfire` or `soul_campfire`).
#[inline]
pub fn is_campfire_state(state: u16) -> bool {
    lut().is_campfire.get(state as usize).copied().unwrap_or(false)
}

/// True when `state` is a lit campfire (`CampfireBlock.isLitCampfire`).
#[inline]
pub fn is_lit_state(state: u16) -> bool {
    lut().is_lit.get(state as usize).copied().unwrap_or(false)
}

/// True when `state` is a waterlogged campfire.
#[inline]
pub fn is_waterlogged_state(state: u16) -> bool {
    lut().is_waterlogged.get(state as usize).copied().unwrap_or(false)
}

/// Vanilla `CampfireBlock.canLight`: campfire && !waterlogged && !lit.
#[inline]
pub fn can_light(state: u16) -> bool {
    let t = lut();
    let idx = state as usize;
    t.is_campfire.get(idx).copied().unwrap_or(false)
        && !t.is_waterlogged.get(idx).copied().unwrap_or(true)
        && !t.is_lit.get(idx).copied().unwrap_or(true)
}

/// Returns `state` with `lit` set to `lit`.
#[inline]
pub fn state_with_lit(state: u16, lit: bool) -> u16 {
    let t = lut();
    let table = if lit { &t.with_lit_true } else { &t.with_lit_false };
    table.get(state as usize).copied().unwrap_or(state)
}

/// Returns `state` with `signal_fire` set to `signal`.
#[inline]
pub fn state_with_signal_fire(state: u16, signal: bool) -> u16 {
    let t = lut();
    let table = if signal { &t.with_signal_true } else { &t.with_signal_false };
    table.get(state as usize).copied().unwrap_or(state)
}

/// Returns `state` with `waterlogged=true, lit=false` (`CampfireBlock.placeLiquid`).
#[inline]
pub fn state_with_waterlogged_douse(state: u16) -> u16 {
    lut().with_waterlogged_douse.get(state as usize).copied().unwrap_or(state)
}

/// Vanilla `CampfireBlock.isSmokeSource`: true when `state` is `minecraft:hay_block`.
#[inline]
pub fn is_smoke_source(state: u16) -> bool {
    let b = &rine_data::get().blocks;
    b.state(state).block == lut().hay_block_id
}

/// Vanilla `CampfireBlock.updateShape` for `Direction.DOWN`: returns `Some(next)`
/// if `signal_fire` differs from `isSmokeSource(below_state)`.
#[inline]
pub fn update_signal_fire(state: u16, below_state: u16) -> Option<u16> {
    let t = lut();
    let idx = state as usize;
    if !t.is_campfire.get(idx).copied().unwrap_or(false) {
        return None;
    }
    let want = is_smoke_source(below_state);
    if t.is_signal_fire.get(idx).copied().unwrap_or(false) == want {
        return None;
    }
    Some(state_with_signal_fire(state, want))
}

/// True when `item_id` is in `#minecraft:douses_campfires` (`ItemTags.DOUSES_CAMPFIRES`).
#[inline]
pub fn is_douse_item(item_id: u32) -> bool {
    lut().douses_campfire.get(item_id as usize).copied().unwrap_or(false)
}

/// Returns the `minecraft:campfire_cooking` recipe for `item_id`, if any.
#[inline]
pub fn recipe_for(item_id: u32) -> Option<CampfireRecipe> {
    lut().recipes_by_input.get(item_id as usize).copied().flatten()
}

/// True when `item_id` is in `RecipePropertySet.CAMPFIRE_INPUT`.
#[inline]
pub fn is_cookable(item_id: u32) -> bool {
    recipe_for(item_id).is_some()
}

/// Registry ID of `minecraft:campfire` in `minecraft:block_entity_type`.
#[inline]
pub fn be_type_id() -> u32 {
    lut().be_type_id
}

/// Result of one `Campfire::cook_tick`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CookTickOut {
    /// True if any slot had an item (matches `setChanged` in `CampfireBlockEntity.cookTick`).
    pub changed: bool,
    /// True if at least one item finished cooking and was pushed into `finished`.
    pub completed: bool,
}

/// Typed `CampfireBlockEntity` state (4 cooking slots + per-slot timers).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Campfire {
    items: [Stack; SLOTS],
    cooking_progress: [i32; SLOTS],
    cooking_time: [i32; SLOTS],
}

impl Default for Campfire {
    fn default() -> Self {
        Self::new()
    }
}

impl Campfire {
    pub fn new() -> Self {
        Self {
            items: std::array::from_fn(|_| Stack::EMPTY),
            cooking_progress: [0; SLOTS],
            cooking_time: [0; SLOTS],
        }
    }

    #[inline]
    pub fn is_default(&self) -> bool {
        self.items.iter().all(Stack::is_empty)
            && self.cooking_progress == [0; SLOTS]
            && self.cooking_time == [0; SLOTS]
    }

    #[inline]
    pub fn items(&self) -> &[Stack; SLOTS] {
        &self.items
    }

    #[inline]
    pub fn cooking_progress(&self) -> &[i32; SLOTS] {
        &self.cooking_progress
    }

    #[inline]
    pub fn cooking_time(&self) -> &[i32; SLOTS] {
        &self.cooking_time
    }

    /// Replaces the 4 slots from `minecraft:container` component items
    /// (`CampfireBlockEntity.applyImplicitComponents`).
    pub fn replace_items(&mut self, src: &[Stack]) {
        for i in 0..SLOTS {
            self.items[i] = src.get(i).cloned().unwrap_or(Stack::EMPTY);
            if !self.items[i].is_empty() && self.cooking_time[i] <= 0 {
                if let Some(r) = recipe_for(self.items[i].item) {
                    self.cooking_time[i] = r.cooking_time;
                }
            }
        }
    }

    /// Vanilla `CampfireBlockEntity.placeFood`: places 1 item into the first empty
    /// slot if a `minecraft:campfire_cooking` recipe exists.
    pub fn place_food(&mut self, place_item: &Stack) -> bool {
        if place_item.is_empty() {
            return false;
        }
        for slot in 0..SLOTS {
            if self.items[slot].is_empty() {
                let Some(recipe) = recipe_for(place_item.item) else {
                    return false;
                };
                self.cooking_time[slot] = recipe.cooking_time;
                self.cooking_progress[slot] = 0;
                self.items[slot] = place_item.with_count(1);
                return true;
            }
        }
        false
    }

    /// Vanilla `CampfireBlockEntity.cookTick` (server side, when `LIT == true`).
    /// Appends any finished cooked stacks to `finished` (caller-owned reusable buffer).
    pub fn cook_tick(&mut self, finished: &mut Vec<Stack>) -> CookTickOut {
        let mut out = CookTickOut::default();
        for slot in 0..SLOTS {
            if self.items[slot].is_empty() {
                continue;
            }
            out.changed = true;
            self.cooking_progress[slot] += 1;
            if self.cooking_progress[slot] >= self.cooking_time[slot] {
                let result = match recipe_for(self.items[slot].item) {
                    Some(r) => Stack::new(r.result_item, r.result_count),
                    None => self.items[slot].clone(),
                };
                finished.push(result);
                self.items[slot] = Stack::EMPTY;
                out.completed = true;
            }
        }
        out
    }

    /// Vanilla `CampfireBlockEntity.cooldownTick` (server side, when `LIT == false`).
    /// Decrements `cookingProgress` by `BURN_COOL_SPEED` (2), clamped to `0..=cookingTime`.
    pub fn cooldown_tick(&mut self) -> bool {
        let mut changed = false;
        for slot in 0..SLOTS {
            if self.cooking_progress[slot] > 0 {
                changed = true;
                let max_t = self.cooking_time[slot].max(0);
                self.cooking_progress[slot] = (self.cooking_progress[slot] - BURN_COOL_SPEED).clamp(0, max_t);
            }
        }
        changed
    }

    /// Consumes self and returns all 4 slots for `CampfireBlockEntity.preRemoveSideEffects`.
    pub fn into_drops(self) -> [Stack; SLOTS] {
        self.items
    }

    /// Vanilla `CampfireBlockEntity.loadAdditional`.
    pub fn from_nbt(nbt: Option<&Tag>) -> Self {
        let mut cf = Self::new();
        let Some(t) = nbt else { return cf };
        if let Some(items_tag) = t.get("Items") {
            let loaded = blockent::items_from_tag(items_tag, SLOTS);
            for (dst, src) in cf.items.iter_mut().zip(loaded) {
                *dst = src;
            }
        }
        if let Some(Tag::IntArray(arr)) = t.get("CookingTimes") {
            let n = arr.len().min(SLOTS);
            cf.cooking_progress[..n].copy_from_slice(&arr[..n]);
        }
        if let Some(Tag::IntArray(arr)) = t.get("CookingTotalTimes") {
            let n = arr.len().min(SLOTS);
            cf.cooking_time[..n].copy_from_slice(&arr[..n]);
        }
        cf
    }

    /// Vanilla `CampfireBlockEntity.saveAdditional`.
    pub fn write_nbt(&self, t: &mut Tag) {
        blockent::put(t, "Items", blockent::items_tag(&self.items));
        blockent::put(t, "CookingTimes", Tag::IntArray(self.cooking_progress.to_vec()));
        blockent::put(t, "CookingTotalTimes", Tag::IntArray(self.cooking_time.to_vec()));
    }

    /// Vanilla `CampfireBlockEntity.getUpdateTag`: only `Items` is sent to clients.
    pub fn update_tag(&self) -> Tag {
        let mut t = Tag::compound();
        blockent::put(&mut t, "Items", blockent::items_tag(&self.items));
        t
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn campfire_recipes_and_state_lut() {
        rine_data::init();
        let beef = crate::game::items::id("beef").expect("beef");
        let cooked_beef = crate::game::items::id("cooked_beef").expect("cooked_beef");
        let potato = crate::game::items::id("potato").expect("potato");
        let baked_potato = crate::game::items::id("baked_potato").expect("baked_potato");
        let stone = crate::game::items::id("stone").expect("stone");
        let shovel = crate::game::items::id("iron_shovel").expect("iron_shovel");

        let r_beef = recipe_for(beef).expect("beef campfire recipe");
        assert_eq!(r_beef.result_item, cooked_beef);
        assert_eq!(r_beef.result_count, 1);
        assert_eq!(r_beef.cooking_time, 600);

        let r_pot = recipe_for(potato).expect("potato campfire recipe");
        assert_eq!(r_pot.result_item, baked_potato);
        assert_eq!(r_pot.cooking_time, 600);

        assert!(!is_cookable(stone));
        assert!(is_douse_item(shovel));
        assert!(!is_douse_item(stone));

        let b = &rine_data::get().blocks;
        let cf = b.default_state("minecraft:campfire");
        let soul = b.default_state("minecraft:soul_campfire");
        let hay = b.default_state("minecraft:hay_block");
        let dirt = b.default_state("minecraft:dirt");

        assert!(is_campfire_state(cf));
        assert!(is_campfire_state(soul));
        assert!(is_lit_state(cf));
        assert!(!can_light(cf));
        assert!(can_light(state_with_lit(cf, false)));
        let wl = state_with_waterlogged_douse(cf);
        assert!(is_waterlogged_state(wl));
        assert!(!is_lit_state(wl));
        assert!(!can_light(wl));
        assert!(is_smoke_source(hay));
        assert!(!is_smoke_source(dirt));
        assert_eq!(
            b.get_prop(update_signal_fire(cf, hay).expect("hay enables signal_fire"), "signal_fire"),
            Some("true")
        );
        assert!(update_signal_fire(cf, dirt).is_none());
    }

    #[test]
    fn campfire_cook_cooldown_and_nbt_roundtrip() {
        rine_data::init();
        let beef = crate::game::items::id("beef").expect("beef");
        let cooked_beef = crate::game::items::id("cooked_beef").expect("cooked_beef");
        let raw = Stack::new(beef, 5);

        let mut cf = Campfire::new();
        assert!(cf.is_default());
        for i in 0..SLOTS {
            assert!(cf.place_food(&raw), "slot {i} should accept raw beef");
            assert_eq!(cf.items()[i].item, beef);
            assert_eq!(cf.items()[i].count, 1);
            assert_eq!(cf.cooking_time()[i], 600);
            assert_eq!(cf.cooking_progress()[i], 0);
        }
        assert!(!cf.place_food(&raw), "5th item must be rejected");

        // Advance 10 ticks while lit, then cool down 3 ticks while unlit (-2/tick => 4).
        let mut out_items = Vec::new();
        for _ in 0..10 {
            let res = cf.cook_tick(&mut out_items);
            assert!(res.changed);
            assert!(!res.completed);
        }
        assert_eq!(cf.cooking_progress(), &[10, 10, 10, 10]);
        for _ in 0..3 {
            assert!(cf.cooldown_tick());
        }
        assert_eq!(cf.cooking_progress(), &[4, 4, 4, 4]);

        // NBT save/load preserves Items, CookingTimes, CookingTotalTimes.
        let mut tag = Tag::compound();
        cf.write_nbt(&mut tag);
        let restored = Campfire::from_nbt(Some(&tag));
        assert_eq!(restored, cf);

        // getUpdateTag only contains Items (no CookingTimes).
        let upd = cf.update_tag();
        assert!(upd.get("Items").is_some());
        assert!(upd.get("CookingTimes").is_none());
        assert!(upd.get("CookingTotalTimes").is_none());

        // Cook remaining 596 ticks -> completes on tick 600.
        for _ in 0..595 {
            let res = cf.cook_tick(&mut out_items);
            assert!(res.changed);
            assert!(!res.completed);
        }
        assert!(out_items.is_empty());
        let final_res = cf.cook_tick(&mut out_items);
        assert!(final_res.changed);
        assert!(final_res.completed);
        assert_eq!(out_items.len(), 4);
        assert!(out_items.iter().all(|s| s.item == cooked_beef && s.count == 1));
        assert!(cf.items().iter().all(Stack::is_empty));
    }

    #[test]
    fn campfire_end_to_end() {
        use crate::game::{containers, entity::Kind, neighbors, place};
        use crate::game::redstone::game_tests::setup;
        use rine_protocol::BlockPos;
        use rine_world::ChunkPos;
        use std::sync::atomic::{AtomicBool, AtomicUsize};
        use std::sync::Arc;

        let mut g = setup("campfire-e2e");
        let o = BlockPos::new(g.spawn[0] as i32 + 12, 200, g.spawn[2] as i32 + 12);
        let below = o.offset(0, -1, 0);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let (in_tx, in_rx) = crossbeam_channel::unbounded();
        let _ = g.shared.new_players.send(crate::net::NewPlayer {
            uuid: crate::net::offline_uuid("camper"),
            name: "camper".to_string(),
            properties: Vec::new(),
            info: crate::net::ClientInfo { view_distance: 2, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();
        let slot = g.players.iter().flatten().find(|p| p.name == "camper").expect("player joined").slot;
        if let Some(p) = g.player(slot) {
            p.pos = [o.x as f64 + 0.5, o.y as f64, o.z as f64 + 2.5];
            p.gamemode = 0;
        }
        let _keep_tx = in_tx;

        let b = &rine_data::get().blocks;
        let cf_def = b.default_state("minecraft:campfire");
        let hay = b.default_state("minecraft:hay_block");
        let water = b.default_state("minecraft:water");

        // 1. Placement on hay_block sets signal_fire=true, lit=true, facing=horizontalDirection (south for yaw=0).
        g.world.set_block(below, hay);
        let placed = place::placement_state(&g, cf_def, o, 1, (0.5, 1.0, 0.5), 0.0, 0.0).expect("campfire placement");
        assert_eq!(b.get_prop(placed, "signal_fire"), Some("true"));
        assert_eq!(b.get_prop(placed, "lit"), Some("true"));
        assert_eq!(b.get_prop(placed, "waterlogged"), Some("false"));
        assert_eq!(b.get_prop(placed, "facing"), Some("south"));

        // 2. Placement in water sets waterlogged=true and lit=false.
        g.world.set_block(o, water);
        let placed_wl = place::placement_state(&g, cf_def, o, 1, (0.5, 1.0, 0.5), 0.0, 0.0).expect("wl campfire");
        assert_eq!(b.get_prop(placed_wl, "waterlogged"), Some("true"));
        assert_eq!(b.get_prop(placed_wl, "lit"), Some("false"));

        // 3. Neighbor update clears signal_fire when hay_block below is removed.
        g.world.set_block(o, placed);
        g.world.set_block(below, 0);
        neighbors::settle(&mut g);
        assert_eq!(b.get_prop(g.world.get_block(o.x, o.y, o.z), "signal_fire"), Some("false"));

        // 4. Right-clicking with raw beef places food, consumes 1, updates BE NBT, awards INTERACT_WITH_CAMPFIRE.
        let beef_id = crate::game::items::id("beef").expect("beef");
        let cooked_beef_id = crate::game::items::id("cooked_beef").expect("cooked_beef");
        let shovel_id = crate::game::items::id("iron_shovel").expect("iron_shovel");

        g.player(slot).unwrap().inv.slots[36] = Stack::new(beef_id, 2);
        let cur = g.world.get_block(o.x, o.y, o.z);
        assert!(containers::interact_campfire(&mut g, slot, 36, true, o, cur, &Stack::new(beef_id, 2)));
        assert_eq!(g.player(slot).unwrap().inv.slots[36].count, 1);
        assert_eq!(
            g.player(slot).unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::INTERACT_WITH_CAMPFIRE)),
            1
        );
        let cp = ChunkPos::new(o.x >> 4, o.z >> 4);
        let be_items = g.world.chunks.get(&cp)
            .and_then(|s| blockent::find(&s.chunk, o))
            .and_then(|be| be.nbt.as_ref())
            .and_then(|t| t.get("Items"));
        assert!(be_items.is_some(), "campfire chunk BE must store Items for clients");

        // 5. Cooking 600 ticks spawns cooked_beef item entity.
        for _ in 0..600 {
            containers::tick(&mut g, true);
        }
        let cooked_spawned = g.entities.list.iter().any(|e| {
            !e.removed && matches!(&e.kind, Kind::Item { stack, .. } if stack.item == cooked_beef_id)
        });
        assert!(cooked_spawned, "campfire must spawn cooked_beef after 600 ticks");

        // 6. Shovel douses lit campfire and takes 1 durability damage.
        let shovel = Stack::new(shovel_id, 1);
        g.player(slot).unwrap().inv.slots[36] = shovel.clone();
        let cur = g.world.get_block(o.x, o.y, o.z);
        assert!(is_lit_state(cur));
        assert!(containers::interact_campfire(&mut g, slot, 36, true, o, cur, &shovel));
        assert!(!is_lit_state(g.world.get_block(o.x, o.y, o.z)), "shovel must douse lit campfire");
        assert_eq!(g.player(slot).unwrap().inv.slots[36].damage, 1, "shovel must take 1 durability damage");

        // 7. Breaking a campfire with cooking items drops them.
        let potato_id = crate::game::items::id("potato").expect("potato");
        g.player(slot).unwrap().inv.slots[36] = Stack::new(potato_id, 1);
        let cur = g.world.get_block(o.x, o.y, o.z);
        assert!(containers::interact_campfire(&mut g, slot, 36, true, o, cur, &Stack::new(potato_id, 1)));
        containers::block_removed(&mut g, o, cur);
        let potato_dropped = g.entities.list.iter().any(|e| {
            !e.removed && matches!(&e.kind, Kind::Item { stack, .. } if stack.item == potato_id)
        });
        assert!(potato_dropped, "breaking campfire must drop cooking items");
    }
}
