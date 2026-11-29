//! Vanilla 26.3 advancements (`Advancement`, `AdvancementTree`, `TreeNodePosition`,
//! `AdvancementVisibilityEvaluator`, `PlayerAdvancements`,
//! `ClientboundUpdateAdvancementsPacket`, `ClientboundSelectAdvancementsTabPacket`).
//!
//! Pure leaf subsystem below `game`: compiles all 126 vanilla advancements once
//! at startup into dense indexed tables with precomputed layout `(x, y)` and
//! trigger-bucketed criteria so gameplay hooks run in O(matching criteria) with
//! zero JSON parsing or allocations in the hot path.

use crate::components;
use crate::stack::Stack;
use ahash::AHashMap;
use bytes::BytesMut;
use rine_protocol::frame::packet;
use rine_protocol::ids::play::{C_SELECT_ADVANCEMENTS_TAB, C_UPDATE_ADVANCEMENTS};
use rine_protocol::nbt::Tag;
use rine_protocol::text::{hover_text, Text};
use rine_protocol::Writer;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const DATA_VERSION: i32 = 5023;

/// Frame type (`AdvancementType`): `0 = task`, `1 = challenge`, `2 = goal`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Frame {
    Task = 0,
    Challenge = 1,
    Goal = 2,
}

impl Frame {
    fn from_str(s: &str) -> Self {
        match s {
            "challenge" => Frame::Challenge,
            "goal" => Frame::Goal,
            _ => Frame::Task,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Frame::Task => "task",
            Frame::Challenge => "challenge",
            Frame::Goal => "goal",
        }
    }

    pub fn chat_color(self) -> &'static str {
        match self {
            Frame::Challenge => "dark_purple",
            Frame::Task | Frame::Goal => "green",
        }
    }
}

pub struct Display {
    pub icon: Stack,
    pub title_nbt: Tag,
    pub desc_nbt: Tag,
    pub title_text: Text,
    pub desc_text: Text,
    pub background: Option<String>,
    pub frame: Frame,
    pub show_toast: bool,
    pub announce_to_chat: bool,
    pub hidden: bool,
}

pub struct AdvDef {
    pub idx: u16,
    pub id: String,
    pub parent: Option<u16>,
    pub parent_id: Option<String>,
    pub root: u16,
    pub children: Vec<u16>,
    pub display: Option<Display>,
    pub criteria_names: Vec<String>,
    pub requirements: Vec<Vec<u16>>,
    pub reward_xp: i32,
    pub sends_telemetry: bool,
    pub x: f32,
    pub y: f32,
}

impl AdvDef {
    /// `Advancement.name(holder)`: `[Title]` colored with hover tooltip, or raw id.
    pub fn decorated_name(&self) -> Text {
        let Some(d) = &self.display else {
            return Text::plain(&self.id);
        };
        let color = d.frame.chat_color();
        let tooltip = d.title_text.clone().color(color).push(Text::plain("\n")).push(d.desc_text.clone());
        let inner = d.title_text.clone().on_hover(hover_text(&tooltip));
        Text::tr("chat.square_brackets", vec![inner]).color(color)
    }

    /// `AdvancementType.createAnnouncement(holder, player)`.
    pub fn announcement(&self, player_name: Text) -> Text {
        let key = match &self.display {
            Some(d) => format!("chat.type.advancement.{}", d.frame.key()),
            None => "chat.type.advancement.task".to_string(),
        };
        Text::tr(key, vec![player_name, self.decorated_name()])
    }
}

#[derive(Clone, Debug)]
struct ItemCond {
    /// Specific matching item ids (expanded from single id, array or `#tag`).
    items: Vec<u32>,
    min_count: i32,
}

impl ItemCond {
    fn matches_item(&self, item: u32) -> bool {
        self.items.is_empty() || self.items.contains(&item)
    }
}

#[derive(Clone, Debug)]
struct StringMatcher {
    /// Canonical `"minecraft:..."` names (expanded from single id, array or `#tag`).
    values: Vec<String>,
}

impl StringMatcher {
    fn matches(&self, name: &str) -> bool {
        self.values.is_empty() || self.values.iter().any(|v| v == name)
    }
}

#[derive(Clone, Debug)]
struct InvEntry {
    adv: u16,
    crit: u16,
    conds: Vec<ItemCond>,
}

#[derive(Clone, Debug)]
struct KillEntry {
    adv: u16,
    crit: u16,
    entity: Option<StringMatcher>,
}

#[derive(Clone, Debug)]
struct BlockEntry {
    adv: u16,
    crit: u16,
    block: Option<StringMatcher>,
}

#[derive(Clone, Debug)]
struct ItemEntry {
    adv: u16,
    crit: u16,
    item: Option<ItemCond>,
}

#[derive(Clone, Debug)]
struct UseOnBlockEntry {
    adv: u16,
    crit: u16,
    block: Option<StringMatcher>,
    item: Option<ItemCond>,
}

#[derive(Clone, Debug)]
struct LocationEntry {
    adv: u16,
    crit: u16,
    biome: Option<StringMatcher>,
    dimension: Option<String>,
}

#[derive(Clone, Debug)]
struct SimpleEntry {
    adv: u16,
    crit: u16,
}

#[derive(Clone, Debug)]
struct EffectsEntry {
    adv: u16,
    crit: u16,
    required: Vec<String>,
}

/// Precompiled vanilla advancement registry and trigger indices.
pub struct Registry {
    pub defs: Vec<AdvDef>,
    by_id: AHashMap<String, u16>,
    pub roots: Vec<u16>,
    inv_triggers: Vec<InvEntry>,
    kill_triggers: Vec<KillEntry>,
    placed_triggers: Vec<BlockEntry>,
    enter_block_triggers: Vec<BlockEntry>,
    consume_triggers: Vec<ItemEntry>,
    bucket_triggers: Vec<ItemEntry>,
    use_on_block_triggers: Vec<UseOnBlockEntry>,
    location_triggers: Vec<LocationEntry>,
    slept_triggers: Vec<SimpleEntry>,
    totem_triggers: Vec<SimpleEntry>,
    tick_triggers: Vec<SimpleEntry>,
    effects_triggers: Vec<EffectsEntry>,
}

impl Registry {
    pub fn by_id(&self, id: &str) -> Option<u16> {
        if let Some(&i) = self.by_id.get(id) {
            return Some(i);
        }
        if !id.contains(':') {
            let full = format!("minecraft:{id}");
            return self.by_id.get(&full).copied();
        }
        None
    }

    pub fn get(&self, idx: u16) -> Option<&AdvDef> {
        self.defs.get(idx as usize)
    }

    /// Collects advancement indices matching `AdvancementCommands.Mode`.
    pub fn collect_mode(&self, target: u16, include_parents: bool, include_children: bool) -> Vec<u16> {
        let mut out = Vec::new();
        if include_parents {
            let mut cur = self.defs[target as usize].parent;
            while let Some(p) = cur {
                out.push(p);
                cur = self.defs[p as usize].parent;
            }
        }
        out.push(target);
        if include_children {
            self.collect_descendants(target, &mut out);
        }
        out
    }

    fn collect_descendants(&self, node: u16, out: &mut Vec<u16>) {
        for &c in &self.defs[node as usize].children {
            out.push(c);
            self.collect_descendants(c, out);
        }
    }
}

pub fn registry() -> &'static Registry {
    static REG: OnceLock<Registry> = OnceLock::new();
    REG.get_or_init(load_registry)
}

// ---------------------------------------------------------------- JSON loading

fn json_to_tag(v: &Value) -> Tag {
    match v {
        Value::Null => Tag::compound(),
        Value::Bool(b) => Tag::Byte(i8::from(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if let Ok(i32v) = i32::try_from(i) {
                    Tag::Int(i32v)
                } else {
                    Tag::Long(i)
                }
            } else {
                Tag::Double(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => Tag::String(s.clone()),
        Value::Array(arr) => Tag::List(arr.iter().map(json_to_tag).collect()),
        Value::Object(map) => Tag::Compound(map.iter().map(|(k, v)| (k.clone(), json_to_tag(v))).collect()),
    }
}

fn json_to_text(v: &Value) -> Text {
    match v {
        Value::String(s) => Text::plain(s.clone()),
        Value::Object(map) => {
            let mut t = if let Some(tr) = map.get("translate").and_then(Value::as_str) {
                let with = map
                    .get("with")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().map(json_to_text).collect())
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
                    t = t.push(json_to_text(e));
                }
            }
            t
        }
        _ => Text::empty(),
    }
}

fn parse_icon(v: &Value) -> Stack {
    let tag = json_to_tag(v);
    Stack::from_nbt(&tag).unwrap_or_else(|| {
        let stone = rine_data::get().items.by_name("stone").map_or(1, |i| i.id);
        Stack::new(stone, 1)
    })
}

fn norm_ns(s: &str) -> String {
    if s.contains(':') { s.to_string() } else { format!("minecraft:{s}") }
}

fn expand_item_ids(v: &Value) -> Vec<u32> {
    let data = rine_data::get();
    let reg = data.registries.reg("minecraft:item");
    let mut out = Vec::new();
    let mut add_one = |s: &str| {
        if let Some(tag) = s.strip_prefix('#') {
            if let Some(reg_tags) = data.registries.tags.get("minecraft:item") {
                let key = norm_ns(tag);
                if let Some(entries) = reg_tags.get(&key).or_else(|| reg_tags.get(tag)) {
                    for e in entries {
                        if let Some(id) = reg.id_with_default_ns(e) {
                            out.push(id);
                        }
                    }
                }
            }
        } else if let Some(id) = reg.id_with_default_ns(s) {
            out.push(id);
        }
    };
    match v {
        Value::String(s) => add_one(s),
        Value::Array(arr) => {
            for e in arr {
                if let Some(s) = e.as_str() {
                    add_one(s);
                }
            }
        }
        _ => {}
    }
    out.sort_unstable();
    out.dedup();
    out
}

fn expand_names(v: &Value, registry_name: &str) -> Vec<String> {
    let data = rine_data::get();
    let mut out = Vec::new();
    let mut add_one = |s: &str| {
        if let Some(tag) = s.strip_prefix('#') {
            if let Some(reg_tags) = data.registries.tags.get(registry_name) {
                let key = norm_ns(tag);
                if let Some(entries) = reg_tags.get(&key).or_else(|| reg_tags.get(tag)) {
                    for e in entries {
                        out.push(norm_ns(e));
                    }
                }
            }
        } else {
            out.push(norm_ns(s));
        }
    };
    match v {
        Value::String(s) => add_one(s),
        Value::Array(arr) => {
            for e in arr {
                if let Some(s) = e.as_str() {
                    add_one(s);
                }
            }
        }
        _ => {}
    }
    out.sort();
    out.dedup();
    out
}

fn parse_item_cond(obj: &Value) -> ItemCond {
    let items = obj.get("items").map(expand_item_ids).unwrap_or_default();
    let min_count = match obj.get("count") {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(1) as i32,
        Some(Value::Object(m)) => m.get("min").and_then(Value::as_i64).unwrap_or(1) as i32,
        _ => 1,
    };
    ItemCond { items, min_count }
}

fn extract_entity_matcher(v: &Value) -> Option<StringMatcher> {
    // 26.3 format: either `{ type: "entity_properties", predicate: { "minecraft:entity_type": ... } }`
    // or array of loot conditions containing an `entity_properties` entry, or direct `{ type: ... }`.
    match v {
        Value::Array(arr) => arr.iter().find_map(extract_entity_matcher),
        Value::Object(map) => {
            if let Some(pred) = map.get("predicate") {
                if let Some(et) = pred.get("minecraft:entity_type").or_else(|| pred.get("type")) {
                    let vals = expand_names(et, "minecraft:entity_type");
                    if !vals.is_empty() {
                        return Some(StringMatcher { values: vals });
                    }
                }
            }
            if let Some(et) = map.get("minecraft:entity_type").or_else(|| map.get("type")) {
                if et.as_str() != Some("minecraft:entity_properties") {
                    let vals = expand_names(et, "minecraft:entity_type");
                    if !vals.is_empty() {
                        return Some(StringMatcher { values: vals });
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn has_unsupported_keys(v: &Value, banned: &[&str]) -> bool {
    match v {
        Value::Array(arr) => arr.iter().any(|e| has_unsupported_keys(e, banned)),
        Value::Object(map) => {
            for (k, val) in map {
                if banned.contains(&k.as_str()) {
                    return true;
                }
                if has_unsupported_keys(val, banned) {
                    return true;
                }
            }
            false
        }
        _ => false,
    }
}

fn extract_location_block(v: &Value) -> Option<StringMatcher> {
    match v {
        Value::Array(arr) => arr.iter().find_map(extract_location_block),
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("minecraft:any_of") {
                return None;
            }
            if let Some(terms) = map.get("terms").and_then(Value::as_array) {
                return terms.iter().find_map(extract_location_block);
            }
            if let Some(b) = map.get("blocks") {
                let vals = expand_names(b, "minecraft:block");
                if !vals.is_empty() {
                    return Some(StringMatcher { values: vals });
                }
            }
            if let Some(blk) = map.get("block") {
                if let Some(s) = blk.as_str() {
                    return Some(StringMatcher { values: vec![norm_ns(s)] });
                }
                if let Some(b) = blk.get("blocks") {
                    let vals = expand_names(b, "minecraft:block");
                    if !vals.is_empty() {
                        return Some(StringMatcher { values: vals });
                    }
                }
            }
            if let Some(pred) = map.get("predicate") {
                return extract_location_block(pred);
            }
            None
        }
        _ => None,
    }
}

fn extract_location_item(v: &Value) -> Option<ItemCond> {
    match v {
        Value::Array(arr) => arr.iter().find_map(extract_location_item),
        Value::Object(map) => {
            if let Some(terms) = map.get("terms").and_then(Value::as_array) {
                return terms.iter().find_map(extract_location_item);
            }
            let kind = map.get("type").or_else(|| map.get("condition")).and_then(Value::as_str);
            if kind == Some("minecraft:match_tool") {
                let pred = map.get("predicate")?;
                if has_unsupported_keys(pred, &["predicates", "components"]) {
                    return None;
                }
                let ic = parse_item_cond(pred);
                return (!ic.items.is_empty()).then_some(ic);
            }
            None
        }
        _ => None,
    }
}

fn extract_biome_dim(v: &Value) -> (Option<StringMatcher>, Option<String>) {
    match v {
        Value::Array(arr) => {
            for e in arr {
                let r = extract_biome_dim(e);
                if r.0.is_some() || r.1.is_some() {
                    return r;
                }
            }
            (None, None)
        }
        Value::Object(map) => {
            if let Some(pred) = map.get("predicate") {
                if has_unsupported_keys(
                    pred,
                    &["structures", "minecraft:equipment", "minecraft:stepping_on", "vehicle", "position"],
                ) {
                    return (None, None);
                }
                if let Some(loc) = pred.get("minecraft:location").or_else(|| pred.get("location")) {
                    return extract_biome_dim(loc);
                }
                return extract_biome_dim(pred);
            }
            if has_unsupported_keys(v, &["structures", "position", "smokey", "block", "fluid"]) {
                return (None, None);
            }
            let biome = map
                .get("biomes")
                .map(|b| StringMatcher { values: expand_names(b, "minecraft:worldgen/biome") })
                .filter(|m| !m.values.is_empty());
            let dim = map.get("dimension").and_then(Value::as_str).map(norm_ns);
            (biome, dim)
        }
        _ => (None, None),
    }
}

fn load_registry() -> Registry {
    let raw: Value = serde_json::from_str(rine_data::raw::ADVANCEMENTS).unwrap_or(Value::Null);
    let Some(map) = raw.as_object() else {
        return Registry {
            defs: Vec::new(),
            by_id: AHashMap::new(),
            roots: Vec::new(),
            inv_triggers: Vec::new(),
            kill_triggers: Vec::new(),
            placed_triggers: Vec::new(),
            enter_block_triggers: Vec::new(),
            consume_triggers: Vec::new(),
            bucket_triggers: Vec::new(),
            use_on_block_triggers: Vec::new(),
            location_triggers: Vec::new(),
            slept_triggers: Vec::new(),
            totem_triggers: Vec::new(),
            tick_triggers: Vec::new(),
            effects_triggers: Vec::new(),
        };
    };

    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort();
    let mut by_id = AHashMap::with_capacity(keys.len());
    for (i, k) in keys.iter().enumerate() {
        by_id.insert((*k).clone(), i as u16);
    }

    let mut defs = Vec::with_capacity(keys.len());
    let mut inv_triggers = Vec::new();
    let mut kill_triggers = Vec::new();
    let mut placed_triggers = Vec::new();
    let mut enter_block_triggers = Vec::new();
    let mut consume_triggers = Vec::new();
    let mut bucket_triggers = Vec::new();
    let mut use_on_block_triggers = Vec::new();
    let mut location_triggers = Vec::new();
    let mut slept_triggers = Vec::new();
    let mut totem_triggers = Vec::new();
    let mut tick_triggers = Vec::new();
    let mut effects_triggers = Vec::new();

    for (i, id) in keys.iter().enumerate() {
        let idx = i as u16;
        let v = &map[*id];
        let parent_id = v.get("parent").and_then(Value::as_str).map(norm_ns);
        let parent = parent_id.as_deref().and_then(|p| by_id.get(p).copied());

        let display = v.get("display").and_then(|d| {
            let icon = parse_icon(d.get("icon")?);
            let title_v = d.get("title")?;
            let desc_v = d.get("description")?;
            let background = d.get("background").and_then(Value::as_str).map(norm_ns);
            let frame = d.get("frame").and_then(Value::as_str).map(Frame::from_str).unwrap_or(Frame::Task);
            let show_toast = d.get("show_toast").and_then(Value::as_bool).unwrap_or(true);
            let announce_to_chat = d.get("announce_to_chat").and_then(Value::as_bool).unwrap_or(true);
            let hidden = d.get("hidden").and_then(Value::as_bool).unwrap_or(false);
            Some(Display {
                icon,
                title_nbt: json_to_tag(title_v),
                desc_nbt: json_to_tag(desc_v),
                title_text: json_to_text(title_v),
                desc_text: json_to_text(desc_v),
                background,
                frame,
                show_toast,
                announce_to_chat,
                hidden,
            })
        });

        let reward_xp = v.get("rewards").and_then(|r| r.get("experience")).and_then(Value::as_i64).unwrap_or(0) as i32;
        let sends_telemetry = v.get("sends_telemetry_event").and_then(Value::as_bool).unwrap_or(false);

        let mut criteria_names = Vec::new();
        let mut crit_index: AHashMap<String, u16> = AHashMap::new();
        if let Some(crits) = v.get("criteria").and_then(Value::as_object) {
            let mut ckeys: Vec<&String> = crits.keys().collect();
            ckeys.sort();
            for ck in ckeys {
                let cidx = criteria_names.len() as u16;
                criteria_names.push(ck.clone());
                crit_index.insert(ck.clone(), cidx);

                let cv = &crits[ck];
                let trig = cv.get("trigger").and_then(Value::as_str).unwrap_or("");
                let cond = cv.get("conditions");
                match trig {
                    "minecraft:inventory_changed" => {
                        let skip = cond.is_some_and(|c| has_unsupported_keys(c, &["slots", "components", "predicates"]));
                        if !skip {
                            let conds: Vec<ItemCond> = cond
                                .and_then(|c| c.get("items"))
                                .and_then(Value::as_array)
                                .map(|arr| arr.iter().map(parse_item_cond).collect())
                                .unwrap_or_default();
                            if !conds.is_empty() && conds.iter().all(|ic| !ic.items.is_empty()) {
                                inv_triggers.push(InvEntry { adv: idx, crit: cidx, conds });
                            }
                        }
                    }
                    "minecraft:player_killed_entity" => {
                        let skip = cond.is_some_and(|c| {
                            has_unsupported_keys(c, &["killing_blow", "minecraft:distance", "minecraft:location"])
                        });
                        if !skip {
                            let entity = cond.and_then(|c| c.get("entity")).and_then(extract_entity_matcher);
                            if entity.is_some() {
                                kill_triggers.push(KillEntry { adv: idx, crit: cidx, entity });
                            }
                        }
                    }
                    "minecraft:placed_block" => {
                        let loc = cond.and_then(|c| c.get("location"));
                        let skip = loc.is_some_and(|l| has_unsupported_keys(l, &["state", "offsetX", "offsetY", "offsetZ"]));
                        if !skip {
                            let block = loc.and_then(extract_location_block);
                            if block.is_some() {
                                placed_triggers.push(BlockEntry { adv: idx, crit: cidx, block });
                            }
                        }
                    }
                    "minecraft:enter_block" => {
                        let skip = cond.is_some_and(|c| has_unsupported_keys(c, &["state"]));
                        if !skip {
                            let block = cond
                                .and_then(|c| c.get("blocks").or_else(|| c.get("block")))
                                .map(|b| StringMatcher { values: expand_names(b, "minecraft:block") })
                                .filter(|m| !m.values.is_empty());
                            if block.is_some() {
                                enter_block_triggers.push(BlockEntry { adv: idx, crit: cidx, block });
                            }
                        }
                    }
                    "minecraft:consume_item" => {
                        let skip = cond.is_some_and(|c| has_unsupported_keys(c, &["components", "predicates"]));
                        if !skip {
                            let item = cond.and_then(|c| c.get("item")).map(parse_item_cond);
                            let valid = match &item {
                                None => cond.is_none_or(|c| c.as_object().is_some_and(|m| m.is_empty())),
                                Some(ic) => !ic.items.is_empty(),
                            };
                            if valid {
                                consume_triggers.push(ItemEntry { adv: idx, crit: cidx, item });
                            }
                        }
                    }
                    "minecraft:filled_bucket" => {
                        let skip = cond.is_some_and(|c| has_unsupported_keys(c, &["components", "predicates"]));
                        if !skip {
                            let item = cond.and_then(|c| c.get("item")).map(parse_item_cond).filter(|ic| !ic.items.is_empty());
                            if item.is_some() {
                                bucket_triggers.push(ItemEntry { adv: idx, crit: cidx, item });
                            }
                        }
                    }
                    "minecraft:item_used_on_block" => {
                        let loc = cond.and_then(|c| c.get("location"));
                        let skip = loc.is_some_and(|l| has_unsupported_keys(l, &["state", "smokey", "biomes", "predicates"]));
                        if !skip {
                            let block = loc.and_then(extract_location_block);
                            let item = loc.and_then(extract_location_item);
                            if block.is_some() && item.is_some() {
                                use_on_block_triggers.push(UseOnBlockEntry { adv: idx, crit: cidx, block, item });
                            }
                        }
                    }
                    "minecraft:location" => {
                        let (biome, dimension) = cond.and_then(|c| c.get("player")).map(extract_biome_dim).unwrap_or((None, None));
                        if biome.is_some() || dimension.is_some() {
                            location_triggers.push(LocationEntry { adv: idx, crit: cidx, biome, dimension });
                        }
                    }
                    "minecraft:slept_in_bed" => slept_triggers.push(SimpleEntry { adv: idx, crit: cidx }),
                    "minecraft:used_totem" => totem_triggers.push(SimpleEntry { adv: idx, crit: cidx }),
                    "minecraft:tick" => {
                        if cond.is_none_or(|c| c.as_object().is_some_and(|m| m.is_empty())) {
                            tick_triggers.push(SimpleEntry { adv: idx, crit: cidx });
                        }
                    }
                    "minecraft:effects_changed" => {
                        let skip = cond.is_some_and(|c| c.get("source").is_some());
                        if !skip {
                            let req: Vec<String> = cond
                                .and_then(|c| c.get("effects"))
                                .and_then(Value::as_object)
                                .map(|m| m.keys().map(|k| norm_ns(k)).collect())
                                .unwrap_or_default();
                            if !req.is_empty() {
                                effects_triggers.push(EffectsEntry { adv: idx, crit: cidx, required: req });
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        let requirements: Vec<Vec<u16>> = if let Some(reqs) = v.get("requirements").and_then(Value::as_array) {
            reqs.iter()
                .map(|grp| {
                    grp.as_array()
                        .map(|a| a.iter().filter_map(|s| s.as_str().and_then(|k| crit_index.get(k).copied())).collect())
                        .unwrap_or_default()
                })
                .filter(|g: &Vec<u16>| !g.is_empty())
                .collect()
        } else {
            (0..criteria_names.len() as u16).map(|c| vec![c]).collect()
        };

        defs.push(AdvDef {
            idx,
            id: (*id).clone(),
            parent,
            parent_id,
            root: idx,
            children: Vec::new(),
            display,
            criteria_names,
            requirements,
            reward_xp,
            sends_telemetry,
            x: 0.0,
            y: 0.0,
        });
    }

    // Link children & compute roots.
    let n = defs.len();
    for i in 0..n {
        if let Some(p) = defs[i].parent {
            defs[p as usize].children.push(i as u16);
        }
    }
    let mut roots = Vec::new();
    for i in 0..n {
        let mut r = i as u16;
        let mut hops = 0;
        while let Some(p) = defs[r as usize].parent {
            r = p;
            hops += 1;
            if hops > n {
                break;
            }
        }
        defs[i].root = r;
        if defs[i].parent.is_none() {
            roots.push(i as u16);
        }
    }

    // Run exact vanilla `TreeNodePosition::run` for every visible root!
    for &root in &roots {
        if defs[root as usize].display.is_some() {
            layout_tree(&mut defs, root);
        }
    }

    Registry {
        defs,
        by_id,
        roots,
        inv_triggers,
        kill_triggers,
        placed_triggers,
        enter_block_triggers,
        consume_triggers,
        bucket_triggers,
        use_on_block_triggers,
        location_triggers,
        slept_triggers,
        totem_triggers,
        tick_triggers,
        effects_triggers,
    }
}

// -------------------------------------------------- vanilla TreeNodePosition

struct LayoutNode {
    adv: u16,
    parent: Option<usize>,
    prev_sib: Option<usize>,
    child_index: i32,
    children: Vec<usize>,
    ancestor: usize,
    thread: Option<usize>,
    x: i32,
    y: f32,
    mod_: f32,
    change: f32,
    shift: f32,
}

fn layout_tree(defs: &mut [AdvDef], root_adv: u16) {
    let mut nodes: Vec<LayoutNode> = Vec::new();
    fn build(defs: &[AdvDef], nodes: &mut Vec<LayoutNode>, adv: u16, parent: Option<usize>, prev_sib: Option<usize>, child_index: i32, depth: i32) -> usize {
        let me = nodes.len();
        nodes.push(LayoutNode {
            adv,
            parent,
            prev_sib,
            child_index,
            children: Vec::new(),
            ancestor: me,
            thread: None,
            x: depth,
            y: -1.0,
            mod_: 0.0,
            change: 0.0,
            shift: 0.0,
        });
        let mut prev: Option<usize> = None;
        let children = defs[adv as usize].children.clone();
        for ch in children {
            add_child(defs, nodes, me, ch, &mut prev, depth);
        }
        me
    }
    fn add_child(defs: &[AdvDef], nodes: &mut Vec<LayoutNode>, me: usize, ch: u16, prev: &mut Option<usize>, depth: i32) {
        if defs[ch as usize].display.is_some() {
            let idx = (nodes[me].children.len() + 1) as i32;
            let cid = build(defs, nodes, ch, Some(me), *prev, idx, depth + 1);
            nodes[me].children.push(cid);
            *prev = Some(cid);
        } else {
            let gch = defs[ch as usize].children.clone();
            for gc in gch {
                add_child(defs, nodes, me, gc, prev, depth);
            }
        }
    }

    fn prev_or_thread(nodes: &[LayoutNode], i: usize) -> Option<usize> {
        nodes[i].thread.or_else(|| nodes[i].children.first().copied())
    }
    fn next_or_thread(nodes: &[LayoutNode], i: usize) -> Option<usize> {
        nodes[i].thread.or_else(|| nodes[i].children.last().copied())
    }
    fn move_subtree(nodes: &mut [LayoutNode], left: usize, right: usize, shift: f32) {
        let subtrees = (nodes[right].child_index - nodes[left].child_index) as f32;
        if subtrees != 0.0 {
            nodes[right].change -= shift / subtrees;
            nodes[left].change += shift / subtrees;
        }
        nodes[right].shift += shift;
        nodes[right].y += shift;
        nodes[right].mod_ += shift;
    }
    fn get_ancestor(nodes: &[LayoutNode], vil: usize, me: usize, def_anc: usize) -> usize {
        let anc = nodes[vil].ancestor;
        if let Some(p) = nodes[me].parent {
            if nodes[p].children.contains(&anc) {
                return anc;
            }
        }
        def_anc
    }
    fn apportion(nodes: &mut [LayoutNode], me: usize, mut def_anc: usize) -> usize {
        let Some(mut vil) = nodes[me].prev_sib else { return def_anc };
        let Some(parent) = nodes[me].parent else { return def_anc };
        let mut vir = me;
        let mut vor = me;
        let mut vol = nodes[parent].children[0];
        let mut sir = nodes[me].mod_;
        let mut sor = nodes[me].mod_;
        let mut sil = nodes[vil].mod_;
        let mut sol = nodes[vol].mod_;
        while let (Some(n_vil), Some(p_vir)) = (next_or_thread(nodes, vil), prev_or_thread(nodes, vir)) {
            vil = n_vil;
            vir = p_vir;
            vol = prev_or_thread(nodes, vol).unwrap_or(vol);
            vor = next_or_thread(nodes, vor).unwrap_or(vor);
            nodes[vor].ancestor = me;
            let shift = nodes[vil].y + sil - (nodes[vir].y + sir) + 1.0;
            if shift > 0.0 {
                let anc = get_ancestor(nodes, vil, me, def_anc);
                move_subtree(nodes, anc, me, shift);
                sir += shift;
                sor += shift;
            }
            sil += nodes[vil].mod_;
            sir += nodes[vir].mod_;
            sol += nodes[vol].mod_;
            sor += nodes[vor].mod_;
        }
        if let (Some(n_vil), None) = (next_or_thread(nodes, vil), next_or_thread(nodes, vor)) {
            nodes[vor].thread = Some(n_vil);
            nodes[vor].mod_ += sil - sor;
        } else {
            if let (Some(p_vir), None) = (prev_or_thread(nodes, vir), prev_or_thread(nodes, vol)) {
                nodes[vol].thread = Some(p_vir);
                nodes[vol].mod_ += sir - sol;
            }
            def_anc = me;
        }
        def_anc
    }
    fn first_walk(nodes: &mut [LayoutNode], me: usize) {
        if nodes[me].children.is_empty() {
            nodes[me].y = match nodes[me].prev_sib {
                Some(ps) => nodes[ps].y + 1.0,
                None => 0.0,
            };
            return;
        }
        let children = nodes[me].children.clone();
        let mut def_anc = children[0];
        for &c in &children {
            first_walk(nodes, c);
            def_anc = apportion(nodes, c, def_anc);
        }
        let mut shift = 0.0f32;
        let mut change = 0.0f32;
        for &c in children.iter().rev() {
            nodes[c].y += shift;
            nodes[c].mod_ += shift;
            change += nodes[c].change;
            shift += nodes[c].shift + change;
        }
        let mid = (nodes[children[0]].y + nodes[*children.last().unwrap()].y) / 2.0;
        if let Some(ps) = nodes[me].prev_sib {
            nodes[me].y = nodes[ps].y + 1.0;
            nodes[me].mod_ = nodes[me].y - mid;
        } else {
            nodes[me].y = mid;
        }
    }
    fn second_walk(nodes: &mut [LayoutNode], me: usize, mod_sum: f32, depth: i32, mut min_y: f32) -> f32 {
        nodes[me].y += mod_sum;
        nodes[me].x = depth;
        if nodes[me].y < min_y {
            min_y = nodes[me].y;
        }
        let m = mod_sum + nodes[me].mod_;
        let children = nodes[me].children.clone();
        for c in children {
            min_y = second_walk(nodes, c, m, depth + 1, min_y);
        }
        min_y
    }
    fn third_walk(nodes: &mut [LayoutNode], me: usize, offset: f32) {
        nodes[me].y += offset;
        let children = nodes[me].children.clone();
        for c in children {
            third_walk(nodes, c, offset);
        }
    }

    let root = build(defs, &mut nodes, root_adv, None, None, 1, 0);
    first_walk(&mut nodes, root);
    let root_y = nodes[root].y;
    let min_y = second_walk(&mut nodes, root, 0.0, 0, root_y);
    if min_y < 0.0 {
        third_walk(&mut nodes, root, -min_y);
    }
    for n in &nodes {
        defs[n.adv as usize].x = n.x as f32;
        defs[n.adv as usize].y = n.y;
    }
}

// -------------------------------------------------- per-player state

#[derive(Clone, Debug)]
pub struct Completed {
    pub adv_idx: u16,
    pub announce: bool,
    pub xp_reward: i32,
}

#[derive(Clone, Debug, Default)]
struct AdvProgress {
    /// Epoch millis when each criterion index was obtained (`None` = not obtained).
    obtained: Vec<Option<i64>>,
    done: bool,
}

impl AdvProgress {
    fn for_def(def: &AdvDef) -> Self {
        Self { obtained: vec![None; def.criteria_names.len()], done: false }
    }

    fn has_any(&self) -> bool {
        self.obtained.iter().any(Option::is_some)
    }

    fn recompute_done(&mut self, def: &AdvDef) -> bool {
        if def.requirements.is_empty() {
            self.done = false;
            return false;
        }
        let ok = def.requirements.iter().all(|grp| {
            grp.iter().any(|&c| self.obtained.get(c as usize).copied().flatten().is_some())
        });
        self.done = ok;
        ok
    }
}

fn now_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Per-player advancement state (`PlayerAdvancements`).
#[derive(Clone, Debug)]
pub struct PlayerAdvancements {
    progress: Vec<AdvProgress>,
    visible: Vec<bool>,
    dirty_roots: Vec<u16>,
    dirty_progress: Vec<u16>,
    first_packet: bool,
    selected_tab: Option<u16>,
    pub dirty_disk: bool,
}

impl Default for PlayerAdvancements {
    fn default() -> Self {
        Self::new()
    }
}

impl PlayerAdvancements {
    pub fn new() -> Self {
        let reg = registry();
        let progress = reg.defs.iter().map(AdvProgress::for_def).collect();
        let visible = vec![false; reg.defs.len()];
        Self {
            progress,
            visible,
            dirty_roots: reg.roots.clone(),
            dirty_progress: Vec::new(),
            first_packet: true,
            selected_tab: None,
            dirty_disk: false,
        }
    }

    pub fn is_done(&self, idx: u16) -> bool {
        self.progress.get(idx as usize).is_some_and(|p| p.done)
    }

    pub fn has_criterion(&self, adv: u16, crit: u16) -> bool {
        self.progress
            .get(adv as usize)
            .and_then(|p| p.obtained.get(crit as usize))
            .copied()
            .flatten()
            .is_some()
    }

    pub fn has_progress(&self, adv: u16) -> bool {
        self.progress.get(adv as usize).is_some_and(AdvProgress::has_any)
    }

    /// Grants one criterion. Returns `(changed, Option<Completed>)`.
    pub fn award(&mut self, adv_idx: u16, crit_idx: u16) -> (bool, Option<Completed>) {
        let reg = registry();
        let Some(def) = reg.get(adv_idx) else { return (false, None) };
        let Some(prog) = self.progress.get_mut(adv_idx as usize) else { return (false, None) };
        let Some(slot) = prog.obtained.get_mut(crit_idx as usize) else { return (false, None) };
        if slot.is_some() {
            return (false, None);
        }
        let was_done = prog.done;
        *slot = Some(now_millis());
        let now_done = prog.recompute_done(def);
        if !self.dirty_progress.contains(&adv_idx) {
            self.dirty_progress.push(adv_idx);
        }
        self.dirty_disk = true;
        if !was_done && now_done {
            if !self.dirty_roots.contains(&def.root) {
                self.dirty_roots.push(def.root);
            }
            let announce = def.display.as_ref().is_some_and(|d| d.announce_to_chat);
            return (true, Some(Completed { adv_idx, announce, xp_reward: def.reward_xp }));
        }
        (true, None)
    }

    /// Grants all remaining criteria on `adv_idx`. Returns `(changed, Option<Completed>)`.
    pub fn grant_all(&mut self, adv_idx: u16) -> (bool, Option<Completed>) {
        let reg = registry();
        let Some(def) = reg.get(adv_idx) else { return (false, None) };
        if self.is_done(adv_idx) {
            return (false, None);
        }
        let mut any = false;
        let mut completed = None;
        for c in 0..def.criteria_names.len() as u16 {
            let (ch, comp) = self.award(adv_idx, c);
            any |= ch;
            if comp.is_some() {
                completed = comp;
            }
        }
        (any, completed)
    }

    /// Revokes one criterion.
    pub fn revoke(&mut self, adv_idx: u16, crit_idx: u16) -> bool {
        let reg = registry();
        let Some(def) = reg.get(adv_idx) else { return false };
        let Some(prog) = self.progress.get_mut(adv_idx as usize) else { return false };
        let Some(slot) = prog.obtained.get_mut(crit_idx as usize) else { return false };
        if slot.is_none() {
            return false;
        }
        let was_done = prog.done;
        *slot = None;
        let now_done = prog.recompute_done(def);
        if !self.dirty_progress.contains(&adv_idx) {
            self.dirty_progress.push(adv_idx);
        }
        self.dirty_disk = true;
        if was_done && !now_done && !self.dirty_roots.contains(&def.root) {
            self.dirty_roots.push(def.root);
        }
        true
    }

    /// Revokes all completed criteria on `adv_idx`.
    pub fn revoke_all(&mut self, adv_idx: u16) -> bool {
        let reg = registry();
        let Some(def) = reg.get(adv_idx) else { return false };
        if !self.has_progress(adv_idx) {
            return false;
        }
        let mut any = false;
        for c in 0..def.criteria_names.len() as u16 {
            any |= self.revoke(adv_idx, c);
        }
        any
    }

    /// `PlayerAdvancements.setSelectedTab`: returns `ClientboundSelectAdvancementsTabPacket` when changed.
    pub fn set_selected_tab(&mut self, tab_id: Option<&str>) -> Option<BytesMut> {
        let reg = registry();
        let next = tab_id
            .and_then(|id| reg.by_id(id))
            .filter(|&idx| {
                let d = &reg.defs[idx as usize];
                d.parent.is_none() && d.display.is_some()
            });
        if next == self.selected_tab {
            return None;
        }
        self.selected_tab = next;
        let id_str = next.map(|idx| reg.defs[idx as usize].id.as_str());
        Some(packet(C_SELECT_ADVANCEMENTS_TAB, |b| match id_str {
            Some(s) => {
                b.w_bool(true);
                b.w_str(s);
            }
            None => b.w_bool(false),
        }))
    }

    /// `PlayerAdvancements.flushDirty`: computes visibility diff and encodes
    /// `ClientboundUpdateAdvancementsPacket` (26.3).
    pub fn flush_packet(&mut self, show_advancements: bool) -> Option<BytesMut> {
        if !self.first_packet && self.dirty_roots.is_empty() && self.dirty_progress.is_empty() {
            return None;
        }
        let reg = registry();
        let mut added: Vec<u16> = Vec::new();
        let mut removed: Vec<u16> = Vec::new();
        let roots = std::mem::take(&mut self.dirty_roots);
        for root in roots {
            evaluate_visibility(reg, root, &self.progress, &mut self.visible, &mut added, &mut removed, &mut self.dirty_progress);
        }
        added.sort_unstable();
        added.dedup();
        removed.sort_unstable();
        removed.dedup();

        let mut progress_out: Vec<u16> = Vec::new();
        for adv in self.dirty_progress.drain(..) {
            if self.visible.get(adv as usize).copied().unwrap_or(false) {
                progress_out.push(adv);
            }
        }
        progress_out.sort_unstable();
        progress_out.dedup();

        let is_first = self.first_packet;
        self.first_packet = false;
        if !is_first && added.is_empty() && removed.is_empty() && progress_out.is_empty() {
            return None;
        }

        Some(encode_update_packet(reg, is_first, &added, &removed, &progress_out, &self.progress, show_advancements))
    }

    // --------------------------------------------------------- gameplay triggers

    pub fn on_inventory_changed(&mut self, slots: &[Stack]) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.inv_triggers {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            let ok = e.conds.iter().all(|cond| {
                let mut total = 0i32;
                for s in slots {
                    if !s.is_empty() && cond.matches_item(s.item) {
                        total += s.count;
                        if total >= cond.min_count {
                            return true;
                        }
                    }
                }
                false
            });
            if ok {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_kill_entity(&mut self, entity_name: &str) -> Vec<Completed> {
        let reg = registry();
        let full = norm_ns(entity_name);
        let mut done = Vec::new();
        for e in &reg.kill_triggers {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            if e.entity.as_ref().is_none_or(|m| m.matches(&full)) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_placed_block(&mut self, block_name: &str) -> Vec<Completed> {
        let reg = registry();
        let full = norm_ns(block_name);
        let mut done = Vec::new();
        for e in &reg.placed_triggers {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            if e.block.as_ref().is_none_or(|m| m.matches(&full)) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_consume_item(&mut self, item: u32) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.consume_triggers {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            if e.item.as_ref().is_none_or(|c| c.matches_item(item)) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_filled_bucket(&mut self, item: u32) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.bucket_triggers {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            if e.item.as_ref().is_none_or(|c| c.matches_item(item)) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_item_used_on_block(&mut self, block_name: &str, item: u32) -> Vec<Completed> {
        let reg = registry();
        let full = norm_ns(block_name);
        let mut done = Vec::new();
        for e in &reg.use_on_block_triggers {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            let block_ok = e.block.as_ref().is_none_or(|m| m.matches(&full));
            let item_ok = e.item.as_ref().is_none_or(|c| c.matches_item(item));
            if block_ok && item_ok {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_slept_in_bed(&mut self) -> Vec<Completed> {
        self.trigger_simple(&registry().slept_triggers)
    }

    pub fn on_used_totem(&mut self) -> Vec<Completed> {
        self.trigger_simple(&registry().totem_triggers)
    }

    pub fn on_enter_block(&mut self, block_name: &str) -> Vec<Completed> {
        let reg = registry();
        let full = norm_ns(block_name);
        let mut done = Vec::new();
        for e in &reg.enter_block_triggers {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            if e.block.as_ref().is_none_or(|m| m.matches(&full)) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_location(&mut self, biome: &str, dimension: &str) -> Vec<Completed> {
        let reg = registry();
        let bfull = norm_ns(biome);
        let dfull = norm_ns(dimension);
        let mut done = Vec::new();
        for e in &reg.location_triggers {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            let b_ok = e.biome.as_ref().is_none_or(|m| m.matches(&bfull));
            let d_ok = e.dimension.as_deref().is_none_or(|d| d == dfull);
            if b_ok && d_ok {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_effects_changed(&mut self, active: &[&str]) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.effects_triggers {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            let ok = !e.required.is_empty() && e.required.iter().all(|r| active.iter().any(|a| norm_ns(a) == *r));
            if ok {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_tick(&mut self) -> Vec<Completed> {
        self.trigger_simple(&registry().tick_triggers)
    }

    fn trigger_simple(&mut self, list: &[SimpleEntry]) -> Vec<Completed> {
        let mut done = Vec::new();
        for e in list {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            if let (_, Some(c)) = self.award(e.adv, e.crit) {
                done.push(c);
            }
        }
        done
    }

    // --------------------------------------------------------- persistence

    /// Loads `<world_dir>/advancements/<uuid>.json` (vanilla format).
    pub fn load_from_disk(world_dir: &str, uuid: Uuid) -> Self {
        let mut state = Self::new();
        let path = file_path(world_dir, uuid);
        let Ok(text) = fs::read_to_string(&path) else {
            return state;
        };
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text) else {
            return state;
        };
        let reg = registry();
        for (k, v) in map {
            if k == "DataVersion" {
                continue;
            }
            let Some(idx) = reg.by_id(&k) else { continue };
            let def = &reg.defs[idx as usize];
            let Some(crits) = v.get("criteria").and_then(Value::as_object) else { continue };
            let prog = &mut state.progress[idx as usize];
            for (ck, cv) in crits {
                if let Some(cidx) = def.criteria_names.iter().position(|n| n == ck) {
                    let ts = cv.as_str().and_then(parse_vanilla_time).unwrap_or_else(now_millis);
                    prog.obtained[cidx] = Some(ts);
                }
            }
            prog.recompute_done(def);
            if prog.has_any() {
                state.dirty_progress.push(idx);
                if !state.dirty_roots.contains(&def.root) {
                    state.dirty_roots.push(def.root);
                }
            }
        }
        state.dirty_disk = false;
        state
    }

    /// Serializes current progress to vanilla JSON string for off-tick disk write.
    pub fn to_json_string(&self) -> String {
        let reg = registry();
        let mut root = serde_json::Map::new();
        for (i, prog) in self.progress.iter().enumerate() {
            if !prog.has_any() {
                continue;
            }
            let def = &reg.defs[i];
            let mut crits = serde_json::Map::new();
            for (ci, ts) in prog.obtained.iter().enumerate() {
                if let Some(ms) = ts {
                    crits.insert(def.criteria_names[ci].clone(), Value::String(format_vanilla_time(*ms)));
                }
            }
            let mut entry = serde_json::Map::new();
            entry.insert("criteria".to_string(), Value::Object(crits));
            entry.insert("done".to_string(), Value::Bool(prog.done));
            root.insert(def.id.clone(), Value::Object(entry));
        }
        root.insert("DataVersion".to_string(), Value::Number(DATA_VERSION.into()));
        serde_json::to_string(&Value::Object(root)).unwrap_or_else(|_| "{}".to_string())
    }
    /// Pops preloaded advancements on join (zero disk I/O on the tick thread).
    pub fn take_preloaded(uuid: Uuid) -> Self {
        let mut pa = cache().remove(&uuid).unwrap_or_else(Self::new);
        pa.first_packet = true;
        pa.visible.fill(false);
        pa.dirty_roots = registry().roots.clone();
        pa
    }

    /// Caches current progress in memory (so quick reconnects see latest state) and
    /// returns the JSON string for background or synchronous disk save.
    pub fn snapshot_for_save(&mut self, uuid: Uuid, keep_in_cache: bool) -> Option<String> {
        if !self.dirty_disk {
            return None;
        }
        self.dirty_disk = false;
        let json = self.to_json_string();
        if keep_in_cache {
            cache().insert(uuid, self.clone());
        }
        Some(json)
    }
}

pub fn save_json_to_disk(world_dir: &str, uuid: Uuid, json: &str) {
    let path = file_path(world_dir, uuid);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, json.as_bytes()).is_ok() {
        let _ = fs::rename(&tmp, &path);
    }
}

fn cache() -> parking_lot::MutexGuard<'static, AHashMap<Uuid, PlayerAdvancements>> {
    static CACHE: OnceLock<parking_lot::Mutex<AHashMap<Uuid, PlayerAdvancements>>> = OnceLock::new();
    CACHE.get_or_init(|| parking_lot::Mutex::new(AHashMap::new())).lock()
}

/// Off-tick preload called during login before handing the player to the game loop.
pub fn preload(world_dir: &str, uuid: Uuid) {
    if cache().contains_key(&uuid) {
        return;
    }
    let loaded = PlayerAdvancements::load_from_disk(world_dir, uuid);
    cache().insert(uuid, loaded);
}

/// Saves dirty advancements either synchronously (shutdown) or on a background thread.
pub fn save_for(world_dir: &str, uuid: Uuid, pa: &mut PlayerAdvancements, sync: bool, keep_in_cache: bool) {
    let Some(json) = pa.snapshot_for_save(uuid, keep_in_cache) else { return };
    if sync {
        save_json_to_disk(world_dir, uuid, &json);
    } else {
        let dir = world_dir.to_string();
        std::thread::spawn(move || save_json_to_disk(&dir, uuid, &json));
    }
}

fn file_path(world_dir: &str, uuid: Uuid) -> PathBuf {
    Path::new(world_dir).join("advancements").join(format!("{uuid}.json"))
}

// -------------------------------------------------- visibility & packet codec

#[derive(Clone, Copy, PartialEq, Eq)]
enum VisRule {
    Show,
    Hide,
    NoChange,
}

/// Exact port of `AdvancementVisibilityEvaluator.evaluateVisibility`.
fn evaluate_visibility(
    reg: &Registry,
    root: u16,
    progress: &[AdvProgress],
    visible: &mut [bool],
    added: &mut Vec<u16>,
    removed: &mut Vec<u16>,
    dirty_progress: &mut Vec<u16>,
) {
    fn walk(
        reg: &Registry,
        node: u16,
        stack: &mut Vec<VisRule>,
        progress: &[AdvProgress],
        visible: &mut [bool],
        added: &mut Vec<u16>,
        removed: &mut Vec<u16>,
        dirty_progress: &mut Vec<u16>,
    ) -> bool {
        let def = &reg.defs[node as usize];
        let self_done = progress[node as usize].done;
        let rule = match &def.display {
            None => VisRule::Hide,
            Some(_) if self_done => VisRule::Show,
            Some(d) if d.hidden => VisRule::Hide,
            Some(_) => VisRule::NoChange,
        };
        let mut self_or_desc_done = self_done;
        stack.push(rule);
        for &ch in &def.children {
            self_or_desc_done |= walk(reg, ch, stack, progress, visible, added, removed, dirty_progress);
        }
        let unfinished_vis = {
            let mut res = false;
            for i in 0..=2 {
                if let Some(&r) = stack.get(stack.len().saturating_sub(1 + i)) {
                    if r == VisRule::Show {
                        res = true;
                        break;
                    }
                    if r == VisRule::Hide {
                        res = false;
                        break;
                    }
                }
            }
            res
        };
        stack.pop();
        let should_show = self_or_desc_done || unfinished_vis;
        if should_show {
            if !visible[node as usize] {
                visible[node as usize] = true;
                added.push(node);
                if progress[node as usize].has_any() && !dirty_progress.contains(&node) {
                    dirty_progress.push(node);
                }
            }
        } else if visible[node as usize] {
            visible[node as usize] = false;
            removed.push(node);
        }
        self_or_desc_done
    }

    let mut stack = vec![VisRule::NoChange, VisRule::NoChange, VisRule::NoChange];
    walk(reg, root, &mut stack, progress, visible, added, removed, dirty_progress);
}

fn encode_update_packet(
    reg: &Registry,
    should_reset: bool,
    added: &[u16],
    removed: &[u16],
    progress_ids: &[u16],
    progress: &[AdvProgress],
    show_advancements: bool,
) -> BytesMut {
    packet(C_UPDATE_ADVANCEMENTS, |b| {
        b.w_bool(should_reset);
        b.w_varint(added.len() as i32);
        for &idx in added {
            let def = &reg.defs[idx as usize];
            b.w_str(&def.id);
            match &def.parent_id {
                Some(p) => {
                    b.w_bool(true);
                    b.w_str(p);
                }
                None => b.w_bool(false),
            }
            match &def.display {
                Some(d) => {
                    b.w_bool(true);
                    d.title_nbt.write_network(b);
                    d.desc_nbt.write_network(b);
                    components::write_item_stack_template(b, d.icon.item, d.icon.count, d.icon.damage, d.icon.patch.as_deref());
                    b.w_varint(d.frame as i32);
                    let mut flags = 0i32;
                    if d.background.is_some() {
                        flags |= 1;
                    }
                    if d.show_toast {
                        flags |= 2;
                    }
                    if d.hidden {
                        flags |= 4;
                    }
                    b.w_i32(flags);
                    if let Some(bg) = &d.background {
                        b.w_str(bg);
                    }
                }
                None => b.w_bool(false),
            }
            b.w_varint(def.requirements.len() as i32);
            for grp in &def.requirements {
                b.w_varint(grp.len() as i32);
                for &ci in grp {
                    b.w_str(&def.criteria_names[ci as usize]);
                }
            }
            b.w_bool(def.sends_telemetry);
            b.w_f32(def.x);
            b.w_f32(def.y);
        }
        b.w_varint(removed.len() as i32);
        for &idx in removed {
            b.w_str(&reg.defs[idx as usize].id);
        }
        b.w_varint(progress_ids.len() as i32);
        for &idx in progress_ids {
            let def = &reg.defs[idx as usize];
            let prog = &progress[idx as usize];
            b.w_str(&def.id);
            b.w_varint(prog.obtained.len() as i32);
            for (ci, ts) in prog.obtained.iter().enumerate() {
                b.w_str(&def.criteria_names[ci]);
                match ts {
                    Some(ms) => {
                        b.w_bool(true);
                        b.w_i64(*ms);
                    }
                    None => b.w_bool(false),
                }
            }
        }
        b.w_bool(show_advancements);
    })
}

// --------------------------------------------------------- UTC timestamp fmt

fn format_vanilla_time(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (h, m, s) = (sod / 3600, (sod % 3600) / 60, sod % 60);
    // Civil date from Unix epoch days (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = if mo <= 2 { y + 1 } else { y };
    format!("{yr:04}-{mo:02}-{d:02} {h:02}:{m:02}:{s:02} +0000")
}

fn parse_vanilla_time(s: &str) -> Option<i64> {
    // "YYYY-MM-DD HH:MM:SS +0000"
    let b = s.as_bytes();
    if b.len() < 19 {
        return None;
    }
    let yr: i64 = s.get(0..4)?.parse().ok()?;
    let mo: i64 = s.get(5..7)?.parse().ok()?;
    let d: i64 = s.get(8..10)?.parse().ok()?;
    let h: i64 = s.get(11..13)?.parse().ok()?;
    let m: i64 = s.get(14..16)?.parse().ok()?;
    let sec: i64 = s.get(17..19)?.parse().ok()?;
    let y = if mo <= 2 { yr - 1 } else { yr };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if mo > 2 { mo - 3 } else { mo + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + h * 3600 + m * 60 + sec) * 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_all_126_vanilla_advancements_with_layout() {
        rine_data::init();
        let reg = registry();
        assert_eq!(reg.defs.len(), 126);
        assert_eq!(reg.roots.len(), 5);
        let root = reg.get(reg.by_id("minecraft:story/root").unwrap()).unwrap();
        assert_eq!(root.x, 0.0);
        let stone = reg.get(reg.by_id("minecraft:story/mine_stone").unwrap()).unwrap();
        assert_eq!(stone.x, 1.0);
    }

    #[test]
    fn inventory_trigger_grants_story_root_and_builds_packet() {
        rine_data::init();
        let mut pa = PlayerAdvancements::new();
        let _ = pa.flush_packet(false);
        let table = rine_data::get().items.by_name("crafting_table").unwrap().id;
        let done = pa.on_inventory_changed(&[Stack::new(table, 1)]);
        let root = registry().by_id("minecraft:story/root").unwrap();
        assert!(done.iter().any(|c| c.adv_idx == root));
        assert!(pa.is_done(root));
        let pkt = pa.flush_packet(true).expect("update packet");
        assert!(!pkt.is_empty());
    }

    #[test]
    fn json_persistence_round_trip() {
        rine_data::init();
        let mut pa = PlayerAdvancements::new();
        let idx = registry().by_id("minecraft:story/mine_diamond").unwrap();
        let (changed, _) = pa.grant_all(idx);
        assert!(changed);
        let json = pa.to_json_string();
        assert!(json.contains("minecraft:story/mine_diamond"));
        let ts = 1_764_400_000_000i64;
        assert_eq!(parse_vanilla_time(&format_vanilla_time(ts)), Some(ts));
    }

    #[test]
    fn no_spurious_advancements_for_enter_block_place_or_kill() {
        rine_data::init();
        let mut pa = PlayerAdvancements::new();
        let _ = pa.flush_packet(false);

        // Entering grass or water in Overworld must NOT grant `end/enter_end_gateway`
        let gw = registry().by_id("minecraft:end/enter_end_gateway").unwrap();
        assert!(pa.on_enter_block("minecraft:short_grass").is_empty());
        assert!(pa.on_enter_block("minecraft:water").is_empty());
        assert!(!pa.is_done(gw));
        assert!(!pa.on_enter_block("minecraft:end_gateway").is_empty());
        assert!(pa.is_done(gw));

        // Placing dirt must NOT grant `husbandry/plant_seed`; planting wheat MUST
        let seed_adv = registry().by_id("minecraft:husbandry/plant_seed").unwrap();
        assert!(pa.on_placed_block("minecraft:dirt").is_empty());
        assert!(!pa.is_done(seed_adv));
        assert!(!pa.on_placed_block("minecraft:wheat").is_empty());
        assert!(pa.is_done(seed_adv));

        // Killing a skeleton normally must grant `kill_a_mob`, NOT `sniper_duel`
        let sniper = registry().by_id("minecraft:adventure/sniper_duel").unwrap();
        let kill_mob = registry().by_id("minecraft:adventure/kill_a_mob").unwrap();
        let _ = pa.on_kill_entity("minecraft:skeleton");
        assert!(pa.is_done(kill_mob));
        assert!(!pa.is_done(sniper));

        // Location trigger recognizes `minecraft:location` biomes in 26.3 format
        let adv_time = registry().by_id("minecraft:adventure/adventuring_time").unwrap();
        let _ = pa.on_location("minecraft:plains", "minecraft:overworld");
        let plains_idx = registry()
            .get(adv_time)
            .unwrap()
            .criteria_names
            .iter()
            .position(|c| c == "minecraft:plains")
            .unwrap() as u16;
        assert!(pa.has_criterion(adv_time, plains_idx));
    }
}
