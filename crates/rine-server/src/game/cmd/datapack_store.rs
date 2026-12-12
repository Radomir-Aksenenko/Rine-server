//! Off-tick datapack loader and in-memory store for Vanilla 26.3:
//! - 8 `RELOADABLE_REGISTRIES` (`loot_table`, `predicate`, `context_float_provider`,
//!   `context_int_provider`, `item_modifier`, `slot_source`, `advancement`, `recipe`)
//! - 51 `WORLD_REGISTRIES` + `dimension` (`DIMENSION_REGISTRIES`) + `C_REGISTRY_DATA`
//!   NBT payload encoding for all 32 `SYNCHRONIZED_REGISTRIES`
//! - Dynamic tag loading for all 34 tag registries (`data/<ns>/tags/<reg>/*.json`)
//!   with `replace`, `required: false`, recursive `#tag` resolution, and Play-phase
//!   `C_UPDATE_TAGS` encoding.
//!
//! All filesystem & ZIP reading runs off-tick in [`spawn_load`] so the 50 ms game
//! tick never executes synchronous disk I/O (`PHILOSOPHY.md` §4).

use super::packs::{self, FilterPattern, Pack};
use crate::components::loot_cond::{json_to_tag, CompiledCondition};
use crate::components::loot_eval::{CompiledFunction, CompiledTable};
use ahash::{AHashMap, AHashSet};
use bytes::BytesMut;
use crossbeam_channel::Receiver;
use rine_command::args::DynamicRegistries;
use rine_protocol::buf::Writer;
use rine_protocol::nbt::Tag;
use std::collections::BTreeMap;
use std::sync::Arc;

/// All 51 Vanilla 26.3 `WORLD_REGISTRIES` + `dimension` (`DIMENSION_REGISTRIES`) folder prefixes.
pub const WORLD_REGISTRY_PATHS: &[&str] = &[
    "worldgen/biome",
    "chat_type",
    "trim_pattern",
    "trim_material",
    "wolf_variant",
    "wolf_sound_variant",
    "pig_variant",
    "pig_sound_variant",
    "frog_variant",
    "cat_variant",
    "cat_sound_variant",
    "cow_sound_variant",
    "cow_variant",
    "chicken_sound_variant",
    "chicken_variant",
    "zombie_nautilus_variant",
    "painting_variant",
    "sulfur_cube_archetype",
    "dimension_type",
    "damage_type",
    "banner_pattern",
    "enchantment",
    "jukebox_song",
    "instrument",
    "test_environment",
    "test_instance",
    "dialog",
    "world_clock",
    "timeline",
    "decorated_pot_pattern",
    "block_transformer",
    "worldgen/block_state_provider",
    // Non-synced worldgen & server dynamic registries
    "worldgen/configured_carver",
    "worldgen/configured_feature",
    "worldgen/placed_feature",
    "worldgen/structure",
    "worldgen/structure_set",
    "worldgen/processor_list",
    "worldgen/template_pool",
    "worldgen/noise_settings",
    "worldgen/noise",
    "worldgen/density_function",
    "worldgen/world_preset",
    "worldgen/flat_level_generator_preset",
    "worldgen/multi_noise_biome_source_parameter_list",
    "worldgen/material_rule",
    "worldgen/material_condition",
    "enchantment_provider",
    "trial_spawner",
    "villager_trade",
    "trade_set",
    "dimension",
];

/// Complete snapshot produced off-tick from the world's enabled datapacks.
pub struct DatapackSnapshot {
    pub available_packs: Vec<Pack>,
    pub selected_packs: Vec<Pack>,
    pub function_sources: BTreeMap<String, String>,
    pub function_tag_files: Vec<(String, serde_json::Value)>,
    pub store: DatapackStore,
}

/// In-memory store for all reloadable & dynamic datapack resources.
#[derive(Default)]
pub struct DatapackStore {
    /// Cached pack discovery results (avoids `std::fs::read_dir` on tick).
    pub available_packs: Vec<Pack>,
    pub selected_packs: Vec<Pack>,
    pub packs_cached: bool,
    /// Pending async background reload receiver (`poll_reload` drains non-blockingly).
    pub pending_reload: Option<Receiver<DatapackSnapshot>>,

    // --- 8 RELOADABLE_REGISTRIES ---
    pub loot_tables: AHashMap<String, CompiledTable>,
    pub predicates: AHashMap<String, CompiledCondition>,
    pub float_providers: AHashMap<String, Tag>,
    pub int_providers: AHashMap<String, Tag>,
    pub item_modifiers: AHashMap<String, CompiledFunction>,
    pub slot_sources: AHashMap<String, Tag>,
    pub advancements: AHashMap<String, serde_json::Value>,
    pub recipes: AHashMap<String, serde_json::Value>,

    // --- Dynamic WORLD_REGISTRIES + DIMENSION_REGISTRIES ---
    /// `canonical_registry_id ("minecraft:damage_type")` -> `entry_id` -> NBT payload.
    pub dynamic_registries: AHashMap<String, AHashMap<String, Tag>>,

    // --- Dynamic Tags (all 34 tag registries) ---
    /// `canonical_registry_id ("minecraft:block")` -> `tag_id ("ns:name")` -> resolved element ids.
    pub dynamic_tags: AHashMap<String, AHashMap<String, Vec<String>>>,

    /// Per-player granted criteria for custom datapack advancements (`player_uuid -> adv_id -> criteria`).
    pub custom_adv_progress: AHashMap<uuid::Uuid, AHashMap<String, AHashSet<String>>>,

    /// Per-player custom advancement IDs currently synced to that client.
    pub sent_custom_advs: parking_lot::Mutex<AHashMap<uuid::Uuid, AHashSet<String>>>,

    /// Compiled `EnchantmentEffectComponents` registry when any datapack defines/overrides `enchantment/*.json`.
    pub enchant_effects: Option<Arc<crate::components::enchant_effects::DynamicEnchantRegistry>>,
}

impl DatapackStore {
    /// Spawns a background thread to scan & parse all enabled datapacks off-tick.
    pub fn request_async_reload(&mut self, world_dir: String, data_packs: Option<Tag>) {
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.pending_reload = Some(rx);
        std::thread::Builder::new()
            .name("rine-datapack-loader".into())
            .spawn(move || {
                let snap = load_snapshot(&world_dir, data_packs.as_ref());
                let _ = tx.send(snap);
            })
            .ok();
    }

    /// Non-blocking poll for a completed off-tick reload snapshot.
    pub fn take_ready_reload(&mut self) -> Option<DatapackSnapshot> {
        let rx = self.pending_reload.as_ref()?;
        match rx.try_recv() {
            Ok(snap) => {
                self.pending_reload = None;
                Some(snap)
            }
            Err(crossbeam_channel::TryRecvError::Empty) => None,
            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                self.pending_reload = None;
                None
            }
        }
    }

    /// Installs the store fields from a completed snapshot (keeps `pending_reload` cleared
    /// and preserves custom datapack advancement progress across reloads).
    pub fn install(&mut self, mut snap_store: DatapackStore, available: Vec<Pack>, selected: Vec<Pack>) {
        snap_store.available_packs = available;
        snap_store.selected_packs = selected;
        snap_store.packs_cached = true;
        snap_store.pending_reload = None;
        snap_store.custom_adv_progress = std::mem::take(&mut self.custom_adv_progress);
        *self = snap_store;
    }

    /// Returns the active `DynamicEnchantRegistry` (vanilla 26.3 baseline + datapack overrides).
    #[inline]
    pub fn enchant_effects(&self) -> &crate::components::enchant_effects::DynamicEnchantRegistry {
        match self.enchant_effects.as_deref() {
            Some(r) => r,
            None => crate::components::enchant_effects::vanilla_effects_registry(),
        }
    }

    /// Returns resolved members of a dynamically loaded datapack tag (`data/<ns>/tags/<reg>/<id>.json`),
    /// if present in this store.
    pub fn tag_members(&self, registry: &str, tag: &str) -> Option<&[String]> {
        let norm_reg = norm_id(registry);
        let norm_tag = norm_id(tag);
        self.dynamic_tags
            .get(norm_reg.as_ref())?
            .get(norm_tag.as_ref())
            .map(Vec::as_slice)
    }

    /// Returns `true` if `id` (with or without `minecraft:` prefix) is a loaded datapack advancement.
    pub fn has_custom_advancement(&self, id: &str) -> bool {
        let norm = norm_id(id);
        self.advancements.contains_key(norm.as_ref())
    }

    /// Evaluates whether `player` has completed custom datapack advancement `id`.
    /// Returns `None` if `id` is not present in `self.advancements`.
    pub fn is_custom_adv_done(&self, player: uuid::Uuid, id: &str) -> Option<bool> {
        let norm = norm_id(id);
        let def = self.advancements.get(norm.as_ref())?;
        let obtained = self
            .custom_adv_progress
            .get(&player)
            .and_then(|m| m.get(norm.as_ref()));
        let Some(crits) = def.get("criteria").and_then(serde_json::Value::as_object) else {
            return Some(false);
        };
        if crits.is_empty() {
            return Some(false);
        }
        if let Some(reqs) = def.get("requirements").and_then(serde_json::Value::as_array) {
            let done = !reqs.is_empty()
                && reqs.iter().all(|grp| {
                    grp.as_array().is_some_and(|arr| {
                        arr.iter()
                            .filter_map(serde_json::Value::as_str)
                            .any(|c| obtained.is_some_and(|set| set.contains(c)))
                    })
                });
            Some(done)
        } else {
            let done = crits.keys().all(|c| obtained.is_some_and(|set| set.contains(c)));
            Some(done)
        }
    }

    /// Evaluates whether `player` has obtained `criterion` on custom datapack advancement `id`.
    /// Returns `None` if `id` or `criterion` does not exist in `self.advancements`.
    pub fn has_custom_criterion(&self, player: uuid::Uuid, id: &str, criterion: &str) -> Option<bool> {
        let norm = norm_id(id);
        let def = self.advancements.get(norm.as_ref())?;
        let crits = def.get("criteria").and_then(serde_json::Value::as_object)?;
        if !crits.contains_key(criterion) {
            return None;
        }
        let has = self
            .custom_adv_progress
            .get(&player)
            .and_then(|m| m.get(norm.as_ref()))
            .is_some_and(|set| set.contains(criterion));
        Some(has)
    }

    /// Grants `criterion` on custom datapack advancement `id` for `player`.
    pub fn grant_custom_criterion(&mut self, player: uuid::Uuid, id: &str, criterion: &str) -> bool {
        let norm = norm_id(id).into_owned();
        let valid = self
            .advancements
            .get(&norm)
            .and_then(|d| d.get("criteria"))
            .and_then(serde_json::Value::as_object)
            .is_some_and(|c| c.contains_key(criterion));
        if !valid {
            return false;
        }
        self.custom_adv_progress
            .entry(player)
            .or_default()
            .entry(norm)
            .or_default()
            .insert(criterion.to_string())
    }

    /// Checks whether `entry` belongs to `#tag` in `registry`, consulting dynamic
    /// datapack tags first and falling back to static `rine_data` tags.
    pub fn tag_contains(&self, registry: &str, tag: &str, entry: &str) -> bool {
        let norm_reg = norm_id(registry);
        let norm_tag = norm_id(tag);
        let norm_entry = norm_id(entry);
        if let Some(reg_tags) = self.dynamic_tags.get(norm_reg.as_ref()) {
            if let Some(members) = reg_tags.get(norm_tag.as_ref()) {
                return members.iter().any(|m| m == norm_entry.as_ref());
            }
        }
        let short_tag = norm_tag.strip_prefix("minecraft:").unwrap_or(norm_tag.as_ref());
        let short_entry = norm_entry.strip_prefix("minecraft:").unwrap_or(norm_entry.as_ref());
        rine_data::get().registries.tag_contains(norm_reg.as_ref(), short_tag, short_entry)
    }

    /// Looks up a compiled loot table by id (datapack overrides built-in).
    pub fn loot_table(&self, id: &str) -> Option<&CompiledTable> {
        let norm = norm_id(id);
        self.loot_tables.get(norm.as_ref())
    }

    /// Looks up a compiled item modifier by id.
    pub fn item_modifier(&self, id: &str) -> Option<&CompiledFunction> {
        let norm = norm_id(id);
        self.item_modifiers.get(norm.as_ref())
    }

    /// Looks up a named `slot_source` SNBT/JSON tag by id.
    pub fn slot_source(&self, id: &str) -> Option<&Tag> {
        let norm = norm_id(id);
        self.slot_sources.get(norm.as_ref())
    }

    /// Looks up a named `context_float_provider` or `context_int_provider` tag by id.
    pub fn provider(&self, id: &str, int: bool) -> Option<&Tag> {
        let norm = norm_id(id);
        if int {
            self.int_providers.get(norm.as_ref())
        } else {
            self.float_providers.get(norm.as_ref())
        }
    }

    /// Looks up a custom dialog NBT definition loaded from `data/<ns>/dialog/*.json`.
    pub fn dialog(&self, id: &str) -> Option<&Tag> {
        let norm = norm_id(id);
        self.dynamic_registries.get("minecraft:dialog")?.get(norm.as_ref())
    }

    /// Builds a `rine_command::args::DynamicRegistries` overlay for command parsing.
    pub fn build_parse_overlay(&self) -> Arc<DynamicRegistries> {
        let mut ov = DynamicRegistries::default();
        let mut add_keys = |reg: &str, keys: &mut dyn Iterator<Item = &String>| {
            let set = ov.entries.entry(reg.to_string()).or_default();
            for k in keys {
                set.insert(k.clone());
            }
        };
        add_keys("minecraft:loot_table", &mut self.loot_tables.keys());
        add_keys("minecraft:predicate", &mut self.predicates.keys());
        add_keys("minecraft:context_float_provider", &mut self.float_providers.keys());
        add_keys("minecraft:context_int_provider", &mut self.int_providers.keys());
        add_keys("minecraft:item_modifier", &mut self.item_modifiers.keys());
        add_keys("minecraft:slot_source", &mut self.slot_sources.keys());
        add_keys("minecraft:advancement", &mut self.advancements.keys());
        add_keys("minecraft:recipe", &mut self.recipes.keys());
        for (reg, entries) in &self.dynamic_registries {
            add_keys(reg, &mut entries.keys());
        }
        for (reg, tags) in &self.dynamic_tags {
            let set = ov.tags.entry(reg.clone()).or_default();
            for tag_id in tags.keys() {
                set.insert(tag_id.clone());
                if let Some(short) = tag_id.strip_prefix("minecraft:") {
                    set.insert(short.to_string());
                }
            }
        }
        Arc::new(ov)
    }

    /// Checks if a dynamic registry contains `id` (with or without `minecraft:` prefix).
    pub fn has_dynamic_entry(&self, registry: &str, id: &str) -> bool {
        let Some(map) = self.dynamic_registries.get(registry) else {
            return false;
        };
        let norm = norm_id(id);
        map.contains_key(norm.as_ref()) || map.contains_key(id)
    }

    /// Encodes `C_REGISTRY_DATA` packets for all 32 `SYNCHRONIZED_REGISTRIES` combining
    /// static vanilla entries (`has_data = false`) with datapack overrides/additions (`has_data = true` + NBT).
    pub fn encode_registry_data_packets(&self) -> Vec<BytesMut> {
        let regs = &rine_data::get().registries;
        let mut packets = Vec::with_capacity(rine_data::registry::SYNCED.len());
        for &reg_name in rine_data::registry::SYNCED {
            let static_entries = regs.synced(reg_name).entries.as_slice();
            let dyn_map = self.dynamic_registries.get(reg_name);
            let mut merged: Vec<(&str, Option<&Tag>)> = Vec::with_capacity(static_entries.len() + dyn_map.map_or(0, |m| m.len()));
            for entry in static_entries {
                let payload = dyn_map.and_then(|m| m.get(entry.as_str()));
                merged.push((entry.as_str(), payload));
            }
            if let Some(m) = dyn_map {
                let mut extras: Vec<(&str, &Tag)> = m
                    .iter()
                    .filter(|(k, _)| !static_entries.iter().any(|e| e == *k))
                    .map(|(k, v)| (k.as_str(), v))
                    .collect();
                extras.sort_unstable_by_key(|(k, _)| *k);
                for (k, v) in extras {
                    merged.push((k, Some(v)));
                }
            }
            let pkt = rine_protocol::frame::packet(rine_protocol::ids::config::C_REGISTRY_DATA, |b| {
                b.w_str(reg_name);
                b.w_varint(merged.len() as i32);
                for (id, payload) in &merged {
                    b.w_str(id);
                    if let Some(tag) = payload {
                        b.w_bool(true);
                        tag.write_network(b);
                    } else {
                        b.w_bool(false);
                    }
                }
            });
            packets.push(pkt);
        }
        packets
    }

    /// Encodes the Vanilla Play-phase `C_UPDATE_TAGS` packet (`ClientboundUpdateTagsPacket`)
    /// merging static `rine_data` tags with all dynamically loaded datapack tags.
    pub fn encode_play_update_tags(&self) -> BytesMut {
        let regs = &rine_data::get().registries;
        // Collect all tag registries (static + dynamic) that have numeric protocol IDs.
        let mut reg_names: Vec<&str> = regs.tags.keys().map(String::as_str).collect();
        for k in self.dynamic_tags.keys() {
            if !reg_names.contains(&k.as_str()) {
                reg_names.push(k.as_str());
            }
        }
        reg_names.sort_unstable();

        let mut payload = BytesMut::new();
        let mut encoded_regs: Vec<(&str, Vec<(&str, Vec<i32>)>)> = Vec::with_capacity(reg_names.len());
        for reg_name in reg_names {
            let Some(reg) = regs.find(reg_name) else { continue };
            let mut by_tag: BTreeMap<&str, Vec<i32>> = BTreeMap::new();
            if let Some(static_tags) = regs.tags.get(reg_name) {
                for (tag_id, members) in static_tags {
                    let ids: Vec<i32> = members
                        .iter()
                        .filter_map(|m| reg.id(m).map(|id| id as i32))
                        .collect();
                    by_tag.insert(tag_id.as_str(), ids);
                }
            }
            if let Some(dyn_tags) = self.dynamic_tags.get(reg_name) {
                for (tag_id, members) in dyn_tags {
                    let ids: Vec<i32> = members
                        .iter()
                        .filter_map(|m| reg.id(m).map(|id| id as i32))
                        .collect();
                    by_tag.insert(tag_id.as_str(), ids);
                }
            }
            if !by_tag.is_empty() {
                encoded_regs.push((reg_name, by_tag.into_iter().collect()));
            }
        }

        payload.w_varint(encoded_regs.len() as i32);
        for (reg_name, tags) in &encoded_regs {
            payload.w_str(reg_name);
            payload.w_varint(tags.len() as i32);
            for (tag_id, ids) in tags {
                payload.w_str(tag_id);
                payload.w_varint(ids.len() as i32);
                for &id in ids {
                    payload.w_varint(id);
                }
            }
        }
        crate::out::update_tags(&payload)
    }

    /// Clears tracked client advancement state for `player_uuid` on join.
    pub fn clear_sent_custom_advs(&self, player_uuid: uuid::Uuid) {
        self.sent_custom_advs.lock().remove(&player_uuid);
    }

    fn is_single_custom_adv_visible(&self, player_uuid: uuid::Uuid, id: &str) -> bool {
        let Some(def) = self.advancements.get(id) else {
            return false;
        };
        let Some(disp) = def.get("display").and_then(serde_json::Value::as_object) else {
            return false;
        };
        let hidden = disp
            .get("hidden")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        if !hidden {
            return true;
        }
        let has_progress = self
            .custom_adv_progress
            .get(&player_uuid)
            .and_then(|m| m.get(id))
            .is_some_and(|s| !s.is_empty());
        has_progress || self.is_custom_adv_done(player_uuid, id) == Some(true)
    }

    /// Returns `true` if custom advancement `id` and all of its custom ancestors
    /// have display info and are visible (`!hidden || is_done || has_progress`).
    pub fn is_custom_adv_visible(&self, player_uuid: uuid::Uuid, id: &str) -> bool {
        let norm = norm_id(id);
        let mut cur: Option<String> = Some(norm.into_owned());
        for _ in 0..32 {
            let Some(cid) = cur else { break };
            if !self.is_single_custom_adv_visible(player_uuid, &cid) {
                return false;
            }
            cur = self
                .advancements
                .get(&cid)
                .and_then(|v| v.get("parent"))
                .and_then(serde_json::Value::as_str)
                .map(|p| norm_id(p).into_owned())
                .filter(|p| self.advancements.contains_key(p));
        }
        true
    }

    /// Encodes a full reset Play-phase `C_UPDATE_ADVANCEMENTS` packet (`ClientboundUpdateAdvancementsPacket`)
    /// combining vanilla advancements + player progress with custom datapack advancements for `/reload` & join.
    pub fn encode_play_update_advancements(
        &self,
        pa: &crate::advancements::PlayerAdvancements,
        player_uuid: uuid::Uuid,
    ) -> BytesMut {
        let reg = crate::advancements::registry();
        let vanilla_visible: Vec<u16> = reg
            .defs
            .iter()
            .filter(|def| {
                !self.advancements.contains_key(&def.id)
                    && (def.display.as_ref().is_some_and(|d| !d.hidden || pa.is_done(def.idx))
                        || pa.has_progress(def.idx))
            })
            .map(|def| def.idx)
            .collect();
        let mut custom_ids: Vec<String> = self
            .advancements
            .keys()
            .filter(|id| self.is_custom_adv_visible(player_uuid, id))
            .cloned()
            .collect();
        sort_advancements_parents_first(&self.advancements, &mut custom_ids);
        let sent_set: AHashSet<String> = custom_ids.iter().cloned().collect();
        self.sent_custom_advs.lock().insert(player_uuid, sent_set);

        let vanilla_prog: Vec<u16> = vanilla_visible
            .iter()
            .copied()
            .filter(|&idx| pa.has_progress(idx))
            .collect();
        let player_custom = self.custom_adv_progress.get(&player_uuid);
        let custom_prog: Vec<&String> = custom_ids
            .iter()
            .filter(|id| player_custom.and_then(|m| m.get(*id)).is_some_and(|s| !s.is_empty()))
            .collect();

        rine_protocol::frame::packet(rine_protocol::ids::play::C_UPDATE_ADVANCEMENTS, |b| {
            b.w_bool(true); // reset = true on reload
            b.w_varint((vanilla_visible.len() + custom_ids.len()) as i32);
            for &idx in &vanilla_visible {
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
                        crate::components::write_item_stack_template(
                            b,
                            d.icon.item,
                            d.icon.count,
                            d.icon.damage,
                            d.icon.patch.as_deref(),
                        );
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
            for id in &custom_ids {
                write_custom_advancement(b, id, &self.advancements[id]);
            }
            // removed (empty when reset = true)
            b.w_varint(0);
            // progress map
            b.w_varint((vanilla_prog.len() + custom_prog.len()) as i32);
            for &idx in &vanilla_prog {
                let def = &reg.defs[idx as usize];
                b.w_str(&def.id);
                b.w_varint(def.criteria_names.len() as i32);
                for (ci, cname) in def.criteria_names.iter().enumerate() {
                    b.w_str(cname);
                    if pa.has_criterion(idx, ci as u16) {
                        b.w_bool(true);
                        b.w_i64(1);
                    } else {
                        b.w_bool(false);
                    }
                }
            }
            for &id in &custom_prog {
                let obtained = player_custom.and_then(|m| m.get(id));
                write_custom_advancement_progress(b, id, &self.advancements[id], obtained);
            }
            b.w_bool(false); // show_advancements = false on reload
        })
    }

    /// Encodes a delta `C_UPDATE_ADVANCEMENTS` packet (`reset = false`) for custom datapack
    /// advancements so client advancement trees and toasts update incrementally without re-adding
    /// already-synced nodes.
    pub fn encode_custom_advancement_delta(
        &self,
        player_uuid: uuid::Uuid,
        changed_ids: &[String],
        show_advancements: bool,
    ) -> BytesMut {
        let player_custom = self.custom_adv_progress.get(&player_uuid);
        let mut sent_map = self.sent_custom_advs.lock();
        let sent = sent_map.entry(player_uuid).or_default();

        let mut removed: Vec<String> = sent
            .iter()
            .filter(|id| !self.is_custom_adv_visible(player_uuid, id))
            .cloned()
            .collect();
        removed.sort_unstable();
        for id in &removed {
            sent.remove(id);
        }

        let mut added: Vec<String> = self
            .advancements
            .keys()
            .filter(|id| !sent.contains(*id) && self.is_custom_adv_visible(player_uuid, id))
            .cloned()
            .collect();
        sort_advancements_parents_first(&self.advancements, &mut added);
        for id in &added {
            sent.insert(id.clone());
        }

        let mut progress_ids: Vec<String> = Vec::new();
        let mut seen_prog: AHashSet<String> = AHashSet::new();
        for id in changed_ids.iter().chain(added.iter()) {
            let norm = norm_id(id).into_owned();
            if sent.contains(&norm) && seen_prog.insert(norm.clone()) {
                progress_ids.push(norm);
            }
        }
        drop(sent_map);

        rine_protocol::frame::packet(rine_protocol::ids::play::C_UPDATE_ADVANCEMENTS, |b| {
            b.w_bool(false); // reset = false
            b.w_varint(added.len() as i32);
            for id in &added {
                write_custom_advancement(b, id, &self.advancements[id]);
            }
            b.w_varint(removed.len() as i32);
            for rid in &removed {
                b.w_str(rid);
            }
            b.w_varint(progress_ids.len() as i32);
            for id in &progress_ids {
                let obtained = player_custom.and_then(|m| m.get(id));
                write_custom_advancement_progress(b, id, &self.advancements[id], obtained);
            }
            b.w_bool(show_advancements);
        })
    }
}

fn sort_advancements_parents_first(
    advs: &AHashMap<String, serde_json::Value>,
    ids: &mut Vec<String>,
) {
    ids.sort_unstable();
    ids.dedup();
    let in_set: AHashSet<String> = ids.iter().cloned().collect();
    let mut visited: AHashSet<String> = AHashSet::with_capacity(ids.len());
    let mut ordered: Vec<String> = Vec::with_capacity(ids.len());

    fn visit(
        id: &str,
        advs: &AHashMap<String, serde_json::Value>,
        in_set: &AHashSet<String>,
        visited: &mut AHashSet<String>,
        ordered: &mut Vec<String>,
        depth: u8,
    ) {
        if !visited.insert(id.to_string()) {
            return;
        }
        if depth < 32 {
            if let Some(parent) = advs
                .get(id)
                .and_then(|v| v.get("parent"))
                .and_then(serde_json::Value::as_str)
            {
                let pnorm = norm_id(parent);
                if in_set.contains(pnorm.as_ref()) {
                    visit(pnorm.as_ref(), advs, in_set, visited, ordered, depth + 1);
                }
            }
        }
        ordered.push(id.to_string());
    }

    for id in ids.iter() {
        visit(id, advs, &in_set, &mut visited, &mut ordered, 0);
    }
    *ids = ordered;
}

fn write_custom_advancement(b: &mut bytes::BytesMut, id: &str, v: &serde_json::Value) {
    b.w_str(id);
    match v.get("parent").and_then(serde_json::Value::as_str) {
        Some(p) => {
            b.w_bool(true);
            b.w_str(norm_id(p).as_ref());
        }
        None => b.w_bool(false),
    }
    if let Some(d) = v.get("display").and_then(serde_json::Value::as_object) {
        b.w_bool(true);
        let title = d.get("title").map(json_to_tag).unwrap_or_else(|| Tag::String(id.to_string()));
        let desc = d.get("description").map(json_to_tag).unwrap_or_else(|| Tag::String(String::new()));
        title.write_network(b);
        desc.write_network(b);
        let icon = d
            .get("icon")
            .map(json_to_tag)
            .and_then(|t| crate::stack::Stack::from_nbt(&t))
            .unwrap_or_else(|| {
                let stone = rine_data::get().items.by_name("stone").map_or(1, |i| i.id);
                crate::stack::Stack::new(stone, 1)
            });
        crate::components::write_item_stack_template(b, icon.item, icon.count, icon.damage, icon.patch.as_deref());
        let frame = match d.get("frame").and_then(serde_json::Value::as_str) {
            Some("challenge") => 1,
            Some("goal") => 2,
            _ => 0,
        };
        b.w_varint(frame);
        let bg = d.get("background").and_then(serde_json::Value::as_str);
        let show_toast = d.get("show_toast").and_then(serde_json::Value::as_bool).unwrap_or(true);
        let hidden = d.get("hidden").and_then(serde_json::Value::as_bool).unwrap_or(false);
        let mut flags = 0i32;
        if bg.is_some() {
            flags |= 1;
        }
        if show_toast {
            flags |= 2;
        }
        if hidden {
            flags |= 4;
        }
        b.w_i32(flags);
        if let Some(bg) = bg {
            b.w_str(norm_id(bg).as_ref());
        }
    } else {
        b.w_bool(false);
    }
    let mut crit_names: Vec<&str> = v
        .get("criteria")
        .and_then(serde_json::Value::as_object)
        .map(|m| m.keys().map(String::as_str).collect())
        .unwrap_or_default();
    crit_names.sort_unstable();
    if let Some(reqs) = v.get("requirements").and_then(serde_json::Value::as_array) {
        b.w_varint(reqs.len() as i32);
        for grp in reqs {
            let arr = grp.as_array().map(Vec::as_slice).unwrap_or(&[]);
            b.w_varint(arr.len() as i32);
            for item in arr {
                b.w_str(item.as_str().unwrap_or(""));
            }
        }
    } else {
        b.w_varint(crit_names.len() as i32);
        for cname in &crit_names {
            b.w_varint(1);
            b.w_str(cname);
        }
    }
    let telemetry = v
        .get("sends_telemetry_event")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    b.w_bool(telemetry);
    b.w_f32(0.0);
    b.w_f32(0.0);
}

fn write_custom_advancement_progress(
    b: &mut bytes::BytesMut,
    id: &str,
    v: &serde_json::Value,
    obtained: Option<&AHashSet<String>>,
) {
    let mut crit_names: Vec<&str> = v
        .get("criteria")
        .and_then(serde_json::Value::as_object)
        .map(|m| m.keys().map(String::as_str).collect())
        .unwrap_or_default();
    crit_names.sort_unstable();
    b.w_str(id);
    b.w_varint(crit_names.len() as i32);
    for cname in crit_names {
        b.w_str(cname);
        if obtained.is_some_and(|s| s.contains(cname)) {
            b.w_bool(true);
            b.w_i64(1);
        } else {
            b.w_bool(false);
        }
    }
}

fn norm_id(id: &str) -> std::borrow::Cow<'_, str> {
    if id.contains(':') {
        std::borrow::Cow::Borrowed(id)
    } else {
        std::borrow::Cow::Owned(format!("minecraft:{id}"))
    }
}

/// Maps a `data/<ns>/tags/<subpath>/<name>.json` tag path to `(canonical_registry_id, tag_id)`.
fn split_tag_path(ns: &str, after_tags: &str) -> Option<(String, String)> {
    let clean = after_tags.strip_suffix(".json")?;
    // Multi-segment registry tag folders (`worldgen/biome/...`, `villager_trade/...`, etc.)
    const MULTI: &[&str] = &[
        "worldgen/biome/",
        "worldgen/flat_level_generator_preset/",
        "worldgen/structure/",
        "worldgen/world_preset/",
        "villager_trade/",
    ];
    for &prefix in MULTI {
        if let Some(rest) = clean.strip_prefix(prefix) {
            let reg = prefix.trim_end_matches('/');
            return Some((format!("minecraft:{reg}"), format!("{ns}:{rest}")));
        }
    }
    let (reg, rest) = clean.split_once('/')?;
    // Map legacy/singular folder names to canonical registry names.
    let canonical = match reg {
        "blocks" | "block" => "minecraft:block",
        "items" | "item" => "minecraft:item",
        "entity_types" | "entity_type" => "minecraft:entity_type",
        "fluids" | "fluid" => "minecraft:fluid",
        "game_events" | "game_event" => "minecraft:game_event",
        "functions" | "function" => "minecraft:function",
        other => return Some((format!("minecraft:{other}"), format!("{ns}:{rest}"))),
    };
    Some((canonical.to_string(), format!("{ns}:{rest}")))
}

/// Synchronously loads a complete [`DatapackSnapshot`] from disk (called on a background
/// thread by [`DatapackStore::request_async_reload`] or directly in tests).
pub fn load_snapshot(world_dir: &str, data_packs: Option<&Tag>) -> DatapackSnapshot {
    let available_packs = packs::available(world_dir);
    let selected_packs = packs::selected(world_dir, data_packs);
    let root = packs::datapacks_dir(world_dir);
    let pack_paths: Vec<std::path::PathBuf> = selected_packs
        .iter()
        .filter(|p| !p.built_in)
        .filter_map(|p| p.id.strip_prefix("file/").map(|n| root.join(n)))
        .collect();

    // Pre-read per-pack ResourceFilterSection (`filter.block`).
    let pack_filters: Vec<Vec<FilterPattern>> = pack_paths
        .iter()
        .map(|p| packs::read_pack_meta(p).map(|m| m.filters).unwrap_or_default())
        .collect();

    let mut function_sources: BTreeMap<String, String> = BTreeMap::new();
    let mut function_tag_files: Vec<(String, serde_json::Value)> = Vec::new();
    let mut raw_reg_tags: AHashMap<String, BTreeMap<String, (bool, Vec<(String, bool)>)>> = AHashMap::new();
    let mut store = DatapackStore::default();

    // Load packs in priority order; higher-priority filters block resources from earlier packs.
    for (idx, pack_path) in pack_paths.iter().enumerate() {
        let higher_filters = &pack_filters[idx + 1..];
        packs::for_each_data_text(pack_path, |rel, text| {
            let Some((ns, rest)) = rel.split_once('/') else { return };
            // Skip resources blocked by a higher-priority pack's `filter.block`.
            if higher_filters.iter().any(|fl| fl.iter().any(|f| f.matches(ns, rest))) {
                return;
            }
            if let Some(p) = rest.strip_prefix("function/").and_then(|s| s.strip_suffix(".mcfunction")) {
                function_sources.insert(format!("{ns}:{p}"), text);
            } else if let Some(p) = rest.strip_prefix("tags/function/").and_then(|s| s.strip_suffix(".json")) {
                if let Ok(j) = serde_json::from_str(&text) {
                    function_tag_files.push((format!("{ns}:{p}"), j));
                }
            } else if let Some(after_tags) = rest.strip_prefix("tags/") {
                if let Some((reg_id, tag_id)) = split_tag_path(ns, after_tags) {
                    if let Ok(j) = serde_json::from_str::<serde_json::Value>(&text) {
                        let (replaced, entries) = raw_reg_tags.entry(reg_id).or_default().entry(tag_id).or_default();
                        if j.get("replace").and_then(|v| v.as_bool()).unwrap_or(false) {
                            *replaced = true;
                            entries.clear();
                        }
                        if let Some(arr) = j.get("values").and_then(|v| v.as_array()) {
                            for v in arr {
                                match v {
                                    serde_json::Value::String(s) => entries.push((s.clone(), true)),
                                    serde_json::Value::Object(o) => {
                                        if let Some(s) = o.get("id").and_then(|x| x.as_str()) {
                                            let req = o.get("required").and_then(|r| r.as_bool()).unwrap_or(true);
                                            entries.push((s.to_string(), req));
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            } else if let Some(p) = rest.strip_prefix("predicate/").and_then(|s| s.strip_suffix(".json")) {
                if let Ok(j) = serde_json::from_str::<serde_json::Value>(&text) {
                    store.predicates.insert(format!("{ns}:{p}"), CompiledCondition::parse(&j));
                }
            } else if let Some(p) = rest.strip_prefix("loot_table/").and_then(|s| s.strip_suffix(".json")) {
                if let Ok(j) = serde_json::from_str::<serde_json::Value>(&text) {
                    store.loot_tables.insert(format!("{ns}:{p}"), CompiledTable::parse(&j));
                }
            } else if let Some(p) = rest.strip_prefix("item_modifier/").and_then(|s| s.strip_suffix(".json")) {
                if let Ok(j) = serde_json::from_str::<serde_json::Value>(&text) {
                    let func = if let Some(arr) = j.as_array() {
                        CompiledFunction {
                            conds: Vec::new(),
                            op: crate::components::loot_eval::CompiledOp::Sequence(arr.iter().map(CompiledFunction::parse).collect()),
                        }
                    } else {
                        CompiledFunction::parse(&j)
                    };
                    store.item_modifiers.insert(format!("{ns}:{p}"), func);
                }
            } else if let Some(p) = rest.strip_prefix("context_float_provider/").and_then(|s| s.strip_suffix(".json")) {
                if let Ok(j) = serde_json::from_str::<serde_json::Value>(&text) {
                    store.float_providers.insert(format!("{ns}:{p}"), json_to_tag(&j));
                }
            } else if let Some(p) = rest.strip_prefix("context_int_provider/").and_then(|s| s.strip_suffix(".json")) {
                if let Ok(j) = serde_json::from_str::<serde_json::Value>(&text) {
                    store.int_providers.insert(format!("{ns}:{p}"), json_to_tag(&j));
                }
            } else if let Some(p) = rest.strip_prefix("slot_source/").and_then(|s| s.strip_suffix(".json")) {
                if let Ok(j) = serde_json::from_str::<serde_json::Value>(&text) {
                    store.slot_sources.insert(format!("{ns}:{p}"), json_to_tag(&j));
                }
            } else if let Some(p) = rest.strip_prefix("advancement/").and_then(|s| s.strip_suffix(".json")) {
                if let Ok(j) = serde_json::from_str::<serde_json::Value>(&text) {
                    store.advancements.insert(format!("{ns}:{p}"), j);
                }
            } else if let Some(p) = rest.strip_prefix("recipe/").and_then(|s| s.strip_suffix(".json")) {
                if let Ok(j) = serde_json::from_str::<serde_json::Value>(&text) {
                    store.recipes.insert(format!("{ns}:{p}"), j);
                }
            } else {
                // Check all 51 WORLD_REGISTRIES + DIMENSION_REGISTRIES (`dimension`)
                for &reg_path in WORLD_REGISTRY_PATHS {
                    let Some(after) = rest.strip_prefix(reg_path) else { continue };
                    let Some(p) = after.strip_prefix('/').and_then(|s| s.strip_suffix(".json")) else { continue };
                    if let Ok(j) = serde_json::from_str::<serde_json::Value>(&text) {
                        let entry_id = format!("{ns}:{p}");
                        if reg_path == "enchantment" {
                            let reg = Arc::make_mut(store.enchant_effects.get_or_insert_with(|| {
                                Arc::new(crate::components::enchant_effects::DynamicEnchantRegistry::vanilla())
                            }));
                            reg.insert_json(&entry_id, &j);
                        }
                        store
                            .dynamic_registries
                            .entry(format!("minecraft:{reg_path}"))
                            .or_default()
                            .insert(entry_id, json_to_tag(&j));
                    }
                    break;
                }
            }
        });
    }

    // Resolve all non-function dynamic tags (overlaying static rine_data tags when referenced).
    let static_regs = &rine_data::get().registries;
    for (reg_id, raw_map) in &raw_reg_tags {
        let mut resolved_reg: AHashMap<String, Vec<String>> = AHashMap::new();
        for tag_id in raw_map.keys() {
            let mut members = Vec::new();
            let mut seen_tags: AHashSet<String> = AHashSet::new();
            let mut seen_entries: AHashSet<String> = AHashSet::new();
            resolve_generic_tag(reg_id, raw_map, static_regs, tag_id, &mut members, &mut seen_tags, &mut seen_entries);
            resolved_reg.insert(tag_id.clone(), members);
        }
        store.dynamic_tags.insert(reg_id.clone(), resolved_reg);
    }

    DatapackSnapshot {
        available_packs,
        selected_packs,
        function_sources,
        function_tag_files,
        store,
    }
}

fn resolve_generic_tag(
    reg_id: &str,
    raw_map: &BTreeMap<String, (bool, Vec<(String, bool)>)>,
    static_regs: &rine_data::registry::Registries,
    tag_id: &str,
    out: &mut Vec<String>,
    seen_tags: &mut AHashSet<String>,
    seen_entries: &mut AHashSet<String>,
) {
    if !seen_tags.insert(tag_id.to_string()) {
        return;
    }
    let short = tag_id.strip_prefix("minecraft:").unwrap_or(tag_id);
    if let Some((replaced, entries)) = raw_map.get(tag_id) {
        if !*replaced {
            if let Some(static_members) = static_regs.tags.get(reg_id).and_then(|m| m.get(tag_id).or_else(|| m.get(short))) {
                for m in static_members {
                    let norm = norm_id(m).into_owned();
                    if seen_entries.insert(norm.clone()) {
                        out.push(norm);
                    }
                }
            }
        }
        for (raw_entry, _req) in entries {
            if let Some(sub) = raw_entry.strip_prefix('#') {
                let sub_norm = norm_id(sub).into_owned();
                resolve_generic_tag(reg_id, raw_map, static_regs, &sub_norm, out, seen_tags, seen_entries);
            } else {
                let norm = norm_id(raw_entry).into_owned();
                if seen_entries.insert(norm.clone()) {
                    out.push(norm);
                }
            }
        }
        return;
    }
    // Fall back to static `rine_data` tag when a datapack tag references `#minecraft:...`.
    if let Some(static_members) = static_regs.tags.get(reg_id).and_then(|m| m.get(tag_id).or_else(|| m.get(short))) {
        for m in static_members {
            let norm = norm_id(m).into_owned();
            if seen_entries.insert(norm.clone()) {
                out.push(norm);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_reloadable_dynamic_registries_tags_and_encodes_packets() {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-dp-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pdir = dir.join("datapacks/testpack");
        let write = |rel: &str, content: &str| {
            let full = pdir.join(rel);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, content).unwrap();
        };
        write("pack.mcmeta", r#"{"pack":{"description":"Test","min_format":121,"max_format":121}}"#);
        write("data/demo/loot_table/chests/custom.json", r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:diamond"}]}]}"#);
        write("data/demo/predicate/raining.json", r#"{"condition":"minecraft:weather_check","raining":true}"#);
        write("data/demo/item_modifier/triple.json", r#"{"function":"minecraft:set_count","count":3}"#);
        write("data/demo/context_float_provider/bonus.json", r#"{"type":"minecraft:constant","value":2.5}"#);
        write("data/demo/context_int_provider/five.json", r#"5"#);
        write("data/demo/slot_source/hands.json", r#"{"type":"minecraft:slot_range","slots":"weapon.*"}"#);
        write("data/demo/advancement/root.json", r#"{"criteria":{"tick":{"trigger":"minecraft:tick"}}}"#);
        write("data/demo/recipe/custom.json", r#"{"type":"minecraft:crafting_shapeless","ingredients":["minecraft:dirt"],"result":{"id":"minecraft:diamond"}}"#);
        write("data/demo/damage_type/zap.json", r#"{"message_id":"zap","exhaustion":0.1,"scaling":"never"}"#);
        write("data/demo/dialog/hi.json", r#"{"type":"minecraft:notice","title":"Hello"}"#);
        write("data/demo/tags/block/my_blocks.json", r##"{"values":["minecraft:stone","#minecraft:logs"]}"##);

        let snap = load_snapshot(dir.to_str().unwrap(), None);
        let st = &snap.store;
        assert!(st.loot_table("demo:chests/custom").is_some());
        assert!(st.predicates.contains_key("demo:raining"));
        assert!(st.item_modifier("demo:triple").is_some());
        assert!(st.provider("demo:bonus", false).is_some());
        assert!(st.provider("demo:five", true).is_some());
        assert!(st.slot_source("demo:hands").is_some());
        assert!(st.advancements.contains_key("demo:root"));
        assert!(st.recipes.contains_key("demo:custom"));
        assert!(st.dialog("demo:hi").is_some());
        assert!(st.dynamic_registries.get("minecraft:damage_type").unwrap().contains_key("demo:zap"));
        assert!(st.tag_contains("minecraft:block", "demo:my_blocks", "minecraft:stone"));
        assert!(st.tag_contains("minecraft:block", "demo:my_blocks", "minecraft:oak_log"));

        // Verify C_REGISTRY_DATA encodes all 32 synced registries with custom entries
        let reg_pkts = st.encode_registry_data_packets();
        assert_eq!(reg_pkts.len(), rine_data::registry::SYNCED.len());

        // Verify Play-phase C_UPDATE_TAGS and C_UPDATE_ADVANCEMENTS encode cleanly
        let tags_pkt = st.encode_play_update_tags();
        assert!(!tags_pkt.is_empty());
        let pa = crate::advancements::PlayerAdvancements::new();
        let adv_pkt = st.encode_play_update_advancements(&pa, uuid::Uuid::nil());
        assert!(!adv_pkt.is_empty());
        assert!(st.tag_members("minecraft:block", "demo:my_blocks").is_some());

        // Verify parse overlay sees dynamic entries and tags
        let ov = st.build_parse_overlay();
        assert_eq!(ov.has_entry("minecraft:damage_type", "demo:zap"), Some(true));
        assert_eq!(ov.has_tag("minecraft:block", "demo:my_blocks"), Some(true));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
