//! Vanilla 26.3 advancement criterion predicate primitives (`MinMaxBounds`,
//! `DistancePredicate`, `ItemPredicate`, `LocationPredicate`, `EntityPredicate`,
//! `DamagePredicate`, `MobEffectsPredicate`, `SlotsPredicate`).
//!
//! Precompiled from JSON once at startup so hot-path checks run with zero JSON
//! parsing and zero allocations.

use crate::components;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use serde_json::Value;

/// All 58 Vanilla 26.3 `CriteriaTriggers` identifiers (`CriteriaTriggers.java`).
pub const ALL_CRITERIA_TRIGGERS: [&str; 58] = [
    "minecraft:impossible",
    "minecraft:player_killed_entity",
    "minecraft:entity_killed_player",
    "minecraft:enter_block",
    "minecraft:inventory_changed",
    "minecraft:recipe_unlocked",
    "minecraft:player_hurt_entity",
    "minecraft:entity_hurt_player",
    "minecraft:enchanted_item",
    "minecraft:filled_bucket",
    "minecraft:brewed_potion",
    "minecraft:construct_beacon",
    "minecraft:used_ender_eye",
    "minecraft:summoned_entity",
    "minecraft:bred_animals",
    "minecraft:location",
    "minecraft:slept_in_bed",
    "minecraft:cured_zombie_villager",
    "minecraft:villager_trade",
    "minecraft:item_durability_changed",
    "minecraft:levitation",
    "minecraft:changed_dimension",
    "minecraft:tick",
    "minecraft:tame_animal",
    "minecraft:placed_block",
    "minecraft:consume_item",
    "minecraft:effects_changed",
    "minecraft:used_totem",
    "minecraft:nether_travel",
    "minecraft:fishing_rod_hooked",
    "minecraft:channeled_lightning",
    "minecraft:shot_crossbow",
    "minecraft:spear_mobs",
    "minecraft:killed_by_arrow",
    "minecraft:hero_of_the_village",
    "minecraft:voluntary_exile",
    "minecraft:slide_down_block",
    "minecraft:bee_nest_destroyed",
    "minecraft:target_hit",
    "minecraft:item_used_on_block",
    "minecraft:default_block_use",
    "minecraft:any_block_use",
    "minecraft:player_generates_container_loot",
    "minecraft:thrown_item_picked_up_by_entity",
    "minecraft:thrown_item_picked_up_by_player",
    "minecraft:player_interacted_with_entity",
    "minecraft:player_sheared_equipment",
    "minecraft:started_riding",
    "minecraft:lightning_strike",
    "minecraft:using_item",
    "minecraft:fall_from_height",
    "minecraft:ride_entity_in_lava",
    "minecraft:kill_mob_near_sculk_catalyst",
    "minecraft:allay_drop_item_on_block",
    "minecraft:avoid_vibration",
    "minecraft:recipe_crafted",
    "minecraft:crafter_recipe_crafted",
    "minecraft:fall_after_explosion",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MinMaxI32 {
    pub min: Option<i32>,
    pub max: Option<i32>,
}

impl MinMaxI32 {
    pub fn parse(v: &Value) -> Self {
        match v {
            Value::Number(n) => {
                let x = n.as_i64().map(|k| k as i32);
                Self { min: x, max: x }
            }
            Value::Object(m) => Self {
                min: m.get("min").and_then(Value::as_i64).map(|k| k as i32),
                max: m.get("max").and_then(Value::as_i64).map(|k| k as i32),
            },
            _ => Self::default(),
        }
    }

    #[inline]
    pub fn is_any(self) -> bool {
        self.min.is_none() && self.max.is_none()
    }

    #[inline]
    pub fn matches(self, v: i32) -> bool {
        self.min.is_none_or(|lo| v >= lo) && self.max.is_none_or(|hi| v <= hi)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MinMaxF64 {
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl MinMaxF64 {
    pub fn parse(v: &Value) -> Self {
        match v {
            Value::Number(n) => {
                let x = n.as_f64();
                Self { min: x, max: x }
            }
            Value::Object(m) => Self {
                min: m.get("min").and_then(Value::as_f64),
                max: m.get("max").and_then(Value::as_f64),
            },
            _ => Self::default(),
        }
    }

    #[inline]
    pub fn is_any(self) -> bool {
        self.min.is_none() && self.max.is_none()
    }

    #[inline]
    pub fn matches(self, v: f64) -> bool {
        self.min.is_none_or(|lo| v >= lo) && self.max.is_none_or(|hi| v <= hi)
    }

    #[inline]
    pub fn matches_sq(self, sq: f64) -> bool {
        self.min.is_none_or(|lo| lo <= 0.0 || sq >= lo * lo)
            && self.max.is_none_or(|hi| hi >= 0.0 && sq <= hi * hi)
    }
}

/// Vanilla `DistancePredicate`.
#[derive(Clone, Copy, Debug, Default)]
pub struct DistancePred {
    pub x: MinMaxF64,
    pub y: MinMaxF64,
    pub z: MinMaxF64,
    pub horizontal: MinMaxF64,
    pub absolute: MinMaxF64,
}

impl DistancePred {
    pub fn parse(v: &Value) -> Option<Self> {
        let m = v.as_object()?;
        let p = Self {
            x: m.get("x").map(MinMaxF64::parse).unwrap_or_default(),
            y: m.get("y").map(MinMaxF64::parse).unwrap_or_default(),
            z: m.get("z").map(MinMaxF64::parse).unwrap_or_default(),
            horizontal: m.get("horizontal").map(MinMaxF64::parse).unwrap_or_default(),
            absolute: m.get("absolute").map(MinMaxF64::parse).unwrap_or_default(),
        };
        if p.x.is_any() && p.y.is_any() && p.z.is_any() && p.horizontal.is_any() && p.absolute.is_any() {
            None
        } else {
            Some(p)
        }
    }

    #[inline]
    pub fn matches(self, from: [f64; 3], to: [f64; 3]) -> bool {
        let dx = (from[0] - to[0]).abs();
        let dy = (from[1] - to[1]).abs();
        let dz = (from[2] - to[2]).abs();
        if !self.x.matches(dx) || !self.y.matches(dy) || !self.z.matches(dz) {
            return false;
        }
        let hsq = dx * dx + dz * dz;
        if !self.horizontal.matches_sq(hsq) {
            return false;
        }
        self.absolute.matches_sq(hsq + dy * dy)
    }
}

/// `InventoryChangeTrigger.TriggerInstance.Slots`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SlotsPred {
    pub occupied: MinMaxI32,
    pub full: MinMaxI32,
    pub empty: MinMaxI32,
}

impl SlotsPred {
    pub fn parse(v: &Value) -> Option<Self> {
        let m = v.as_object()?;
        let p = Self {
            occupied: m.get("occupied").map(MinMaxI32::parse).unwrap_or_default(),
            full: m.get("full").map(MinMaxI32::parse).unwrap_or_default(),
            empty: m.get("empty").map(MinMaxI32::parse).unwrap_or_default(),
        };
        if p.occupied.is_any() && p.full.is_any() && p.empty.is_any() {
            None
        } else {
            Some(p)
        }
    }

    #[inline]
    pub fn matches(self, slots: &[Stack]) -> bool {
        // Player main inventory + hotbar (slots 9..45 = 36 slots) + armor/offhand.
        let mut occupied = 0i32;
        let mut full = 0i32;
        let mut empty = 0i32;
        let items = &rine_data::get().items;
        for s in slots.iter().skip(9).take(36) {
            if s.is_empty() {
                empty += 1;
            } else {
                occupied += 1;
                let max_stack = items.get(s.item).map_or(64, |i| i.max_stack as i32);
                if s.count >= max_stack {
                    full += 1;
                }
            }
        }
        self.occupied.matches(occupied) && self.full.matches(full) && self.empty.matches(empty)
    }
}

/// Sub-predicate for `ItemPredicate.components` / `predicates`.
#[derive(Clone, Debug)]
pub enum ItemSubPred {
    /// Exact or subset component value match (`components: { "minecraft:potion_contents": ... }`).
    ComponentExact { cid: u32, expected: Value },
    /// Enchantment presence/level check (`minecraft:enchantments` or `minecraft:stored_enchantments`).
    Enchantment { stored: bool, id: Option<String>, levels: MinMaxI32 },
    /// Potion id check (`minecraft:potion_contents`).
    Potion { id: String },
    /// Damage / durability check (`minecraft:damage`).
    Damage { damage: MinMaxI32, durability: MinMaxI32 },
    /// Custom data subset match (`minecraft:custom_data`).
    CustomData(Value),
    /// Presence of a component key.
    HasComponent(u32),
}

/// Leaf helper computing effective max damage without depending on `crate::game`.
#[inline]
pub fn stack_max_damage(stack: &Stack) -> i32 {
    if stack.is_empty() {
        return 0;
    }
    let cid = components::ids().max_damage;
    if stack.is_component_removed(cid) {
        return 0;
    }
    if let Some(Tag::Int(n)) = stack.component_nbt(cid) {
        return (*n).max(0);
    }
    rine_data::get().items.get(stack.item).map_or(0, |i| i.max_damage)
}

impl ItemSubPred {
    pub fn matches(&self, stack: &Stack) -> bool {
        let cids = components::ids();
        match self {
            ItemSubPred::ComponentExact { cid, expected } => {
                let Some(tag) = stack.component_nbt(*cid) else {
                    return false;
                };
                tag_matches_json(tag, expected)
            }
            ItemSubPred::HasComponent(cid) => stack.component_nbt(*cid).is_some(),
            ItemSubPred::Potion { id } => {
                let Some(tag) = stack.component_nbt(cids.potion_contents) else {
                    return false;
                };
                let got = match tag {
                    Tag::String(s) => Some(s.as_str()),
                    Tag::Compound(_) => tag.get_str("potion"),
                    _ => None,
                };
                got.is_some_and(|g| norm_eq(g, id))
            }
            ItemSubPred::Damage { damage, durability } => {
                let dmg = stack.damage as i32;
                if !damage.matches(dmg) {
                    return false;
                }
                if !durability.is_any() {
                    let max_d = stack_max_damage(stack);
                    if !durability.matches(max_d - dmg) {
                        return false;
                    }
                }
                true
            }
            ItemSubPred::CustomData(expected) => {
                let Some(tag) = stack.component_nbt(cids.custom_data) else {
                    return false;
                };
                tag_matches_json(tag, expected)
            }
            ItemSubPred::Enchantment { stored, id, levels } => {
                let cid = if *stored { cids.stored_enchantments } else { cids.enchantments };
                let Some(Tag::Compound(entries)) = stack.component_nbt(cid) else {
                    return false;
                };
                let lvl_entries: &[(String, Tag)] = match entries.iter().find(|(k, _)| k == "levels") {
                    Some((_, Tag::Compound(inner))) => inner.as_slice(),
                    _ => entries.as_slice(),
                };
                for (ek, ev) in lvl_entries {
                    let lvl = match ev {
                        Tag::Int(n) => *n,
                        Tag::Short(n) => i32::from(*n),
                        Tag::Byte(n) => i32::from(*n),
                        _ => continue,
                    };
                    let id_ok = id.as_deref().is_none_or(|want| norm_eq(ek, want));
                    if id_ok && levels.matches(lvl) {
                        return true;
                    }
                }
                false
            }
        }
    }
}

/// Parses `components` and `predicates` sub-predicates from an `ItemPredicate` JSON object.
pub fn parse_item_sub_preds(obj: &Value) -> Vec<ItemSubPred> {
    let mut out = Vec::new();
    let comp_reg = rine_data::get().registries.reg("minecraft:data_component_type");
    if let Some(comps) = obj.get("components").and_then(Value::as_object) {
        for (k, v) in comps {
            let kn = norm_ns(k);
            if kn == "minecraft:potion_contents" {
                if let Some(pid) = v.as_str().or_else(|| v.get("potion").and_then(Value::as_str)) {
                    out.push(ItemSubPred::Potion { id: norm_ns(pid) });
                    continue;
                }
            }
            if let Some(cid) = comp_reg.id_with_default_ns(&kn) {
                out.push(ItemSubPred::ComponentExact { cid, expected: v.clone() });
            }
        }
    }
    if let Some(preds) = obj.get("predicates").and_then(Value::as_object) {
        for (k, v) in preds {
            let kn = norm_ns(k);
            match kn.as_str() {
                "minecraft:enchantments" | "minecraft:stored_enchantments" => {
                    let stored = kn == "minecraft:stored_enchantments";
                    if let Some(arr) = v.as_array() {
                        for e in arr {
                            let id = e.get("enchantments").and_then(Value::as_str).map(norm_ns);
                            let levels = e.get("levels").map(MinMaxI32::parse).unwrap_or_default();
                            out.push(ItemSubPred::Enchantment { stored, id, levels });
                        }
                    }
                }
                "minecraft:potion_contents" => {
                    if let Some(pid) = v.as_str().or_else(|| v.get("potion").and_then(Value::as_str)) {
                        out.push(ItemSubPred::Potion { id: norm_ns(pid) });
                    }
                }
                "minecraft:damage" => {
                    let damage = v.get("damage").map(MinMaxI32::parse).unwrap_or_default();
                    let durability = v.get("durability").map(MinMaxI32::parse).unwrap_or_default();
                    out.push(ItemSubPred::Damage { damage, durability });
                }
                "minecraft:custom_data" => out.push(ItemSubPred::CustomData(v.clone())),
                _ => {
                    if let Some(cid) = comp_reg.id_with_default_ns(&kn) {
                        out.push(ItemSubPred::HasComponent(cid));
                    }
                }
            }
        }
    }
    out
}

/// Subset/equality comparison between an NBT `Tag` and a JSON `Value`.
pub fn tag_matches_json(tag: &Tag, expected: &Value) -> bool {
    match expected {
        Value::Null => true,
        Value::Bool(b) => match tag {
            Tag::Byte(v) => (*v != 0) == *b,
            Tag::Int(v) => (*v != 0) == *b,
            _ => false,
        },
        Value::Number(n) => match tag {
            Tag::Byte(v) => n.as_i64() == Some(i64::from(*v)),
            Tag::Short(v) => n.as_i64() == Some(i64::from(*v)),
            Tag::Int(v) => n.as_i64() == Some(i64::from(*v)),
            Tag::Long(v) => n.as_i64() == Some(*v),
            Tag::Float(v) => n.as_f64().is_some_and(|f| (f64::from(*v) - f).abs() < 1e-4),
            Tag::Double(v) => n.as_f64().is_some_and(|f| (*v - f).abs() < 1e-4),
            _ => false,
        },
        Value::String(s) => match tag {
            Tag::String(ts) => norm_eq(ts, s),
            _ => false,
        },
        Value::Array(arr) => match tag {
            Tag::List(list) => arr.iter().all(|e| list.iter().any(|t| tag_matches_json(t, e))),
            _ => false,
        },
        Value::Object(map) => match tag {
            Tag::Compound(_) => map.iter().all(|(k, v)| tag.get(k).is_some_and(|t| tag_matches_json(t, v))),
            _ => false,
        },
    }
}

#[inline]
pub fn norm_ns(s: &str) -> String {
    if s.contains(':') {
        s.to_string()
    } else {
        format!("minecraft:{s}")
    }
}

#[inline]
pub fn norm_eq(a: &str, b: &str) -> bool {
    let sa = a.strip_prefix("minecraft:").unwrap_or(a);
    let sb = b.strip_prefix("minecraft:").unwrap_or(b);
    sa == sb
}

/// Effect requirement for `EffectsChangedTrigger` (id + optional amplifier & duration bounds).
#[derive(Clone, Copy, Debug)]
pub struct EffectReq {
    pub effect_id: u16,
    pub amplifier: MinMaxI32,
    pub duration: MinMaxI32,
}

/// Runtime player snapshot for `location`, `tick`, `enter_block`, and entity predicates.
pub struct PlayerLocationCtx<'a> {
    pub dim: u8,
    pub pos: [f64; 3],
    pub biome_id: u16,
    pub feet_state: u16,
    pub stepping_on_state: u16,
    pub fluid_state: u16,
    pub smokey: bool,
    pub vehicle_ty: Option<u16>,
    pub structures: &'a [&'a str],
    /// `[head, chest, legs, feet, mainhand, offhand]`.
    pub equipment: [Option<&'a Stack>; 6],
    /// Active `(effect_registry_id, amplifier, duration_ticks)`.
    pub effects: &'a [(u16, i32, i32)],
}

impl Default for PlayerLocationCtx<'_> {
    fn default() -> Self {
        Self {
            dim: 0,
            pos: [0.0; 3],
            biome_id: 0,
            feet_state: 0,
            stepping_on_state: 0,
            fluid_state: 0,
            smokey: false,
            vehicle_ty: None,
            structures: &[],
            equipment: [None; 6],
            effects: &[],
        }
    }
}

/// Runtime context for `player_killed_entity`, `entity_killed_player`, `kill_mob_near_sculk_catalyst`.
#[derive(Clone, Copy, Debug, Default)]
pub struct KillCtx {
    pub entity_ty: u16,
    pub direct_entity_ty: Option<u16>,
    pub is_projectile: bool,
    pub is_fire: bool,
    pub is_explosion: bool,
    pub attacker_pos: [f64; 3],
    pub target_pos: [f64; 3],
}

/// Parses a `LocationPredicate` position (`x`, `y`, `z` bounds).
#[derive(Clone, Copy, Debug, Default)]
pub struct PosPred {
    pub x: MinMaxF64,
    pub y: MinMaxF64,
    pub z: MinMaxF64,
}

impl PosPred {
    pub fn parse(v: &Value) -> Option<Self> {
        let m = v.as_object()?;
        let p = Self {
            x: m.get("x").map(MinMaxF64::parse).unwrap_or_default(),
            y: m.get("y").map(MinMaxF64::parse).unwrap_or_default(),
            z: m.get("z").map(MinMaxF64::parse).unwrap_or_default(),
        };
        if p.x.is_any() && p.y.is_any() && p.z.is_any() {
            None
        } else {
            Some(p)
        }
    }

    #[inline]
    pub fn matches(self, pos: [f64; 3]) -> bool {
        self.x.matches(pos[0]) && self.y.matches(pos[1]) && self.z.matches(pos[2])
    }
}

/// Checks if a block state's properties satisfy every `(key, expected_val)` pair.
#[inline]
pub fn state_props_match(state: u16, props: &[(String, String)]) -> bool {
    if props.is_empty() {
        return true;
    }
    let blocks = &rine_data::get().blocks;
    props.iter().all(|(k, v)| blocks.get_prop(state, k) == Some(v.as_str()))
}

/// Extracts `state` property pairs from a JSON object (`{ "honey_level": "5" }` or `{ "min": ..., "max": ... }`).
pub fn parse_state_props(v: &Value) -> Vec<(String, String)> {
    let Some(m) = v.as_object() else {
        return Vec::new();
    };
    m.iter()
        .filter_map(|(k, val)| match val {
            Value::String(s) => Some((k.clone(), s.clone())),
            Value::Bool(b) => Some((k.clone(), b.to_string())),
            Value::Number(n) => Some((k.clone(), n.to_string())),
            _ => None,
        })
        .collect()
}

/// Extracts `structures` strings (supporting string or array of strings).
pub fn parse_structures(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    match v {
        Value::String(s) => out.push(norm_ns(s)),
        Value::Array(arr) => {
            for e in arr {
                if let Some(s) = e.as_str() {
                    out.push(norm_ns(s));
                }
            }
        }
        _ => {}
    }
    out
}

/// Matches `required_structures` against active `structures` at the player's position.
#[inline]
pub fn structures_match(required: &[String], active: &[&str]) -> bool {
    if required.is_empty() {
        return true;
    }
    required.iter().any(|req| active.iter().any(|act| norm_eq(req, act)))
}
