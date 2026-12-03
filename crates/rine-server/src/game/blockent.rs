//! Block entities shared by every system: which blocks have one (vanilla
//! `BlockEntityTypes`), creating the entry when such a block is placed, and
//! the `ContainerHelper` item list format.
//!
//! The chunk's `block_entities` entry is the stored form. Systems that tick
//! often (containers) keep a typed copy while the chunk is loaded and write
//! it back before the chunk is saved.

use crate::components;
use crate::out;
use crate::stack::Stack;
use bytes::BytesMut;
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use rine_world::chunk::BlockEntity;
use rine_world::Chunk;
use std::sync::{Arc, OnceLock};

/// `BlockEntityTypes` registration for a block, by block name without the
/// namespace. Moving pistons are left to the redstone engine.
pub fn type_name_for(block: &str) -> Option<&'static str> {
    let b = block.strip_prefix("minecraft:").unwrap_or(block);
    Some(match b {
        "chest" => "chest",
        "trapped_chest" => "trapped_chest",
        "ender_chest" => "ender_chest",
        "spawner" => "mob_spawner",
        "campfire" | "soul_campfire" => "campfire",
        "bee_nest" | "beehive" => "beehive",
        "command_block" | "chain_command_block" | "repeating_command_block" => "command_block",
        "suspicious_sand" | "suspicious_gravel" => "brushable_block",
        "furnace" | "smoker" | "blast_furnace" | "hopper" | "dispenser" | "dropper" | "brewing_stand" | "barrel" | "jukebox"
        | "beacon" | "enchanting_table" | "end_portal" | "end_gateway" | "daylight_detector" | "comparator" | "structure_block"
        | "jigsaw" | "conduit" | "lectern" | "bell" | "sculk_sensor" | "calibrated_sculk_sensor" | "sculk_catalyst"
        | "sculk_shrieker" | "chiseled_bookshelf" | "decorated_pot" | "crafter" | "trial_spawner" | "vault" | "test_block"
        | "test_instance_block" | "creaking_heart" | "potent_sulfur" => return static_name(b),
        _ if b.ends_with("copper_chest") => "chest",
        _ if b.ends_with("_hanging_sign") => "hanging_sign",
        _ if b.ends_with("_sign") => "sign",
        _ if b.ends_with("_banner") => "banner",
        _ if b.ends_with("_bed") => "bed",
        _ if b.ends_with("shulker_box") => "shulker_box",
        _ if b.ends_with("_shelf") => "shelf",
        _ if b.ends_with("copper_golem_statue") => "copper_golem_statue",
        _ if (b.ends_with("_skull") || b.ends_with("_head")) && b != "piston_head" => "skull",
        _ => return None,
    })
}

fn static_name(b: &str) -> Option<&'static str> {
    const NAMES: &[&str] = &[
        "furnace", "smoker", "blast_furnace", "hopper", "dispenser", "dropper", "brewing_stand", "barrel", "jukebox", "beacon",
        "enchanting_table", "end_portal", "end_gateway", "daylight_detector", "comparator", "structure_block", "jigsaw", "conduit",
        "lectern", "bell", "sculk_sensor", "calibrated_sculk_sensor", "sculk_catalyst", "sculk_shrieker", "chiseled_bookshelf",
        "decorated_pot", "crafter", "trial_spawner", "vault", "test_block", "test_instance_block", "creaking_heart", "potent_sulfur",
    ];
    NAMES.iter().copied().find(|n| *n == b)
}

/// `minecraft:block_entity_type` id of the block entity a block id carries.
pub fn type_of_block(block_id: u32) -> Option<u32> {
    static TABLE: OnceLock<Vec<Option<u32>>> = OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let d = rine_data::get();
        let reg = d.registries.find("minecraft:block_entity_type");
        let n = d.blocks.blocks.len();
        let mut v = vec![None; n];
        for (i, b) in d.blocks.blocks.iter().enumerate() {
            if let (Some(name), Some(reg)) = (type_name_for(&b.name), reg) {
                v[i] = reg.id(&format!("minecraft:{name}"));
            }
        }
        v
    });
    t.get(block_id as usize).copied().flatten()
}

/// Cached registry name of a block entity type id ("minecraft:chest").
pub fn type_name_str(type_id: u32) -> &'static str {
    static NAMES: OnceLock<Vec<&'static str>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        rine_data::get()
            .registries
            .find("minecraft:block_entity_type")
            .map(|r| r.entries.iter().map(|s| s.as_str()).collect())
            .unwrap_or_default()
    });
    names.get(type_id as usize).copied().unwrap_or("")
}

/// Registry name of a block entity type id ("minecraft:chest").
pub fn type_name(type_id: u32) -> String {
    type_name_str(type_id).to_string()
}

pub fn find(c: &Chunk, pos: BlockPos) -> Option<&BlockEntity> {
    let (lx, lz) = ((pos.x & 15) as u8, (pos.z & 15) as u8);
    c.block_entities.iter().find(|b| b.x == lx && b.z == lz && b.y as i32 == pos.y)
}

pub fn find_mut(c: &mut Chunk, pos: BlockPos) -> Option<&mut BlockEntity> {
    let (lx, lz) = ((pos.x & 15) as u8, (pos.z & 15) as u8);
    c.block_entities.iter_mut().find(|b| b.x == lx && b.z == lz && b.y as i32 == pos.y)
}

/// World position of a chunk's block entity.
pub fn pos_of(c: &Chunk, be: &BlockEntity) -> BlockPos {
    BlockPos::new(c.pos.x * 16 + be.x as i32, be.y as i32, c.pos.z * 16 + be.z as i32)
}

/// `ContainerHelper.saveAllItems`: non-empty stacks with their `Slot` and components.
/// Uses a shared NBT node budget across all slots so extreme recursive DAGs cannot OOM saves.
pub fn items_tag(items: &[Stack]) -> Tag {
    let mut budget = components::DEFAULT_NBT_BUDGET;
    let mut v = Vec::new();
    for (i, st) in items.iter().enumerate() {
        if st.is_empty() {
            continue;
        }
        if budget < 4 {
            break;
        }
        budget -= 4;
        let mut tag = st.to_nbt_budgeted(&mut budget);
        put(&mut tag, "Slot", Tag::Byte(i as i8));
        v.push(tag);
    }
    Tag::List(v)
}

/// `ContainerHelper.loadAllItems` into an inventory of `size` slots.
pub fn items_from_tag(t: &Tag, size: usize) -> Vec<Stack> {
    let mut out = vec![Stack::EMPTY; size];
    let Tag::List(l) = t else { return out };
    for e in l {
        let Some(Tag::Byte(b)) = e.get("Slot") else { continue };
        let slot = (*b as u8) as usize;
        if slot >= size {
            continue;
        }
        if let Some(st) = Stack::from_nbt(e) {
            out[slot] = st;
        }
    }
    out
}

/// Reads an int-like field.
pub fn int_of(t: &Tag, k: &str) -> Option<i32> {
    match t.get(k)? {
        Tag::Byte(v) => Some(i32::from(*v)),
        Tag::Short(v) => Some(i32::from(*v)),
        Tag::Int(v) => Some(*v),
        Tag::Long(v) => Some(*v as i32),
        _ => None,
    }
}

/// Puts `(k, v)` into a compound, replacing an existing key.
pub fn put(t: &mut Tag, k: &str, v: Tag) {
    if let Tag::Compound(f) = t {
        match f.iter_mut().find(|(n, _)| n == k) {
            Some(e) => e.1 = v,
            None => f.push((k.to_string(), v)),
        }
    }
}

/// Removes key `k` from a compound tag if present.
pub fn remove_key(t: &mut Tag, k: &str) {
    if let Tag::Compound(f) = t {
        f.retain(|(n, _)| n != k);
    }
}

/// `BaseContainerBlockEntity.isLocked`: true for a non-empty `LockCode` compound (`!= LockCode.NO_LOCK`).
#[inline]
pub fn is_locked_tag(tag: &Tag) -> bool {
    matches!(tag, Tag::Compound(fields) if !fields.is_empty())
}

/// Slot count for vanilla block entities that store `Items` / `minecraft:container`.
pub fn container_slot_count(short_block: &str, short_be: &str) -> Option<usize> {
    if short_block.ends_with("shulker_box") || short_block.ends_with("copper_chest") {
        return Some(27);
    }
    match short_be {
        "chest" | "trapped_chest" | "barrel" | "shulker_box" => Some(27),
        "dispenser" | "dropper" | "crafter" => Some(9),
        "hopper" | "brewing_stand" => Some(5),
        "chiseled_bookshelf" => Some(6),
        "furnace" | "smoker" | "blast_furnace" | "shelf" => Some(3),
        "campfire" => Some(4),
        _ => None,
    }
}

fn be_only_op_can_set_nbt(short_be: &str) -> bool {
    matches!(
        short_be,
        "command_block" | "structure_block" | "jigsaw" | "mob_spawner" | "trial_spawner" | "test_block" | "test_instance_block"
    )
}

/// Vanilla 26.3 block entities that override `BlockEntity.getUpdatePacket()` to send
/// `ClientboundBlockEntityDataPacket`. Storage containers (`chest`, `barrel`, `shulker_box`,
/// `hopper`, `furnace`, etc.) return `null` and never send their `Items` over the network.
pub fn sends_update_packet(short_be: &str) -> bool {
    matches!(
        short_be,
        "banner"
            | "beacon"
            | "brushable_block"
            | "campfire"
            | "conduit"
            | "copper_golem_statue"
            | "creaking_heart"
            | "decorated_pot"
            | "jigsaw"
            | "shelf"
            | "sign"
            | "hanging_sign"
            | "skull"
            | "mob_spawner"
            | "structure_block"
            | "test_block"
            | "test_instance_block"
            | "end_gateway"
            | "trial_spawner"
            | "vault"
    )
}

/// Vanilla `ServerGamePacketListenerImpl.addBlockDataToItem` +
/// `BlockEntity.collectComponents` + `BlockItem.setBlockEntityData`.
pub fn add_block_data_to_item(
    ch: Option<&Chunk>,
    pos: BlockPos,
    state: u16,
    live_items: Option<Vec<Stack>>,
    furnace_timers: Option<(i32, i32, i32, i32)>,
    stack: &mut Stack,
) {
    let blocks = &rine_data::get().blocks;
    let binfo = blocks.block_of(state);
    let short_block = binfo.name.strip_prefix("minecraft:").unwrap_or(&binfo.name);
    let c = components::ids();

    if matches!(short_block, "beehive" | "bee_nest") {
        if let Some(lvl) = blocks.get_prop(state, "honey_level") {
            if lvl != "0" {
                stack.set_component_nbt(c.block_state, Tag::compound().with("honey_level", Tag::String(lvl.to_string())));
            }
        }
    }

    let Some(type_id) = type_of_block(binfo.id) else { return };
    let type_name = type_name_str(type_id);
    let short_be = type_name.strip_prefix("minecraft:").unwrap_or(type_name);
    let mut custom = ch.and_then(|c| find(c, pos)).and_then(|be| be.nbt.clone()).unwrap_or_else(Tag::compound);

    if let Some(sz) = container_slot_count(short_block, short_be) {
        let items: Vec<Stack> = if let Some(v) = live_items {
            v
        } else if let Some(tag) = custom.get("Items") {
            items_from_tag(tag, sz)
        } else {
            Vec::new()
        };
        if items.iter().any(|s| !s.is_empty()) {
            let cc = Stack::build_container(&items);
            // O(1) protocol safety guard: never attach a container component whose flattened
            // wire encoding exceeds Minecraft's 8 MiB packet limit (would disconnect the client).
            if cc.depth() <= components::MAX_DEPTH && cc.wire_size() <= components::MAX_ITEM_WIRE_BYTES {
                stack.set_container(Arc::new(cc));
            }
        }
        if let Some(name) = custom.get("CustomName").cloned() {
            stack.set_component_nbt(c.custom_name, name);
        }
        if let Some(lock) = custom.get("lock").filter(|t| is_locked_tag(t)).cloned() {
            stack.set_component_nbt(c.lock, lock);
        }
        if let Some((bl, bt, ck, ct)) = furnace_timers {
            if bl > 0 || bt > 0 || ck > 0 || ct > 0 {
                put(&mut custom, "lit_time_remaining", Tag::Int(bl));
                put(&mut custom, "lit_total_time", Tag::Int(bt));
                put(&mut custom, "cooking_time_spent", Tag::Int(ck));
                put(&mut custom, "cooking_total_time", Tag::Int(ct));
            }
        }
        if let Tag::Compound(f) = &mut custom {
            f.retain(|(k, _)| !matches!(k.as_str(), "Items" | "CustomName" | "lock"));
        }
    }

    if matches!(short_be, "sign" | "hanging_sign") {
        if let Some(front) = custom.get("front_text").cloned() {
            stack.set_component_nbt(c.sign_text_front, front);
        }
        if let Some(back) = custom.get("back_text").cloned() {
            stack.set_component_nbt(c.sign_text_back, back);
        }
        if matches!(custom.get("is_waxed"), Some(Tag::Byte(b)) if *b != 0) {
            stack.set_component_nbt(c.waxed, Tag::compound());
        }
        if let Tag::Compound(f) = &mut custom {
            f.retain(|(k, _)| !matches!(k.as_str(), "front_text" | "back_text" | "is_waxed"));
        }
    }

    if short_be == "skull" {
        if let Some(prof) = custom.get("profile").cloned() {
            stack.set_component_nbt(c.profile, prof);
        }
        if let Some(snd) = custom.get("note_block_sound").cloned() {
            stack.set_component_nbt(c.note_block_sound, snd);
        }
        if let Some(name) = custom.get("custom_name").cloned() {
            stack.set_component_nbt(c.custom_name, name);
        }
        if let Tag::Compound(f) = &mut custom {
            f.retain(|(k, _)| !matches!(k.as_str(), "profile" | "note_block_sound" | "custom_name"));
        }
    }

    if short_be == "banner" {
        if let Some(patterns) = custom.get("patterns").cloned() {
            let non_empty = matches!(&patterns, Tag::List(l) if !l.is_empty());
            if non_empty {
                stack.set_component_nbt(c.banner_patterns, patterns);
            }
        }
        if let Some(name) = custom.get("CustomName").cloned() {
            stack.set_component_nbt(c.custom_name, name);
        }
        if let Tag::Compound(f) = &mut custom {
            f.retain(|(k, _)| !matches!(k.as_str(), "patterns" | "CustomName"));
        }
    }

    if short_be == "decorated_pot" {
        if let Some(sherds) = custom.get("sherds").cloned() {
            let non_empty = matches!(&sherds, Tag::List(l) if !l.is_empty());
            if non_empty {
                stack.set_component_nbt(c.pot_decorations, sherds);
            }
        }
        if let Some(item_tag) = custom.get("item") {
            if let Some(st) = Stack::from_nbt(item_tag) {
                if !st.is_empty() {
                    let cc = Stack::build_container(&[st]);
                    if cc.depth() <= components::MAX_DEPTH && cc.wire_size() <= components::MAX_ITEM_WIRE_BYTES {
                        stack.set_container(Arc::new(cc));
                    }
                }
            }
        }
        if let Tag::Compound(f) = &mut custom {
            f.retain(|(k, _)| !matches!(k.as_str(), "sherds" | "item"));
        }
    }

    if short_be == "copper_golem_statue" {
        if let Some(pose) = blocks.get_prop(state, "copper_golem_pose") {
            stack.set_component_nbt(c.block_state, Tag::compound().with("copper_golem_pose", Tag::String(pose.to_string())));
        }
        if let Some(name) = custom.get("CustomName").cloned() {
            stack.set_component_nbt(c.custom_name, name);
        }
        if let Tag::Compound(f) = &mut custom {
            f.retain(|(k, _)| k != "CustomName");
        }
    }

    if short_be == "beehive" {
        if let Some(bees) = custom.get("bees").cloned() {
            if matches!(&bees, Tag::List(l) if !l.is_empty()) {
                stack.set_component_nbt(c.bees, bees);
            }
        }
        if let Some(hl) = blocks.get_prop(state, "honey_level") {
            if hl != "0" {
                stack.set_component_nbt(c.block_state, Tag::compound().with("honey_level", Tag::String(hl.to_string())));
            }
        }
        if let Tag::Compound(f) = &mut custom {
            f.retain(|(k, _)| !matches!(k.as_str(), "bees" | "flower_pos"));
        }
    }

    if let Some(Tag::Compound(comps)) = custom.get("components").cloned() {
        let reg = rine_data::get().registries.reg("minecraft:data_component_type");
        for (k, v) in comps {
            if let Some(ty) = reg.id_with_default_ns(&k) {
                stack.set_component_nbt(ty, v);
            }
        }
    }

    if let Tag::Compound(f) = &mut custom {
        f.retain(|(k, _)| !matches!(k.as_str(), "x" | "y" | "z" | "id" | "components"));
        if !f.is_empty() {
            let mut tagged = Tag::Compound(f.clone());
            put(&mut tagged, "id", Tag::String(type_name.to_string()));
            stack.set_component_nbt(c.block_entity_data, tagged);
        }
    }
}

/// Result of applying item components to a freshly placed block / block entity.
pub struct AppliedBlockData {
    pub new_state: u16,
    pub skip_sign_editor: bool,
    pub live_items: Option<Vec<Stack>>,
    pub furnace_timers: Option<(i32, i32, i32, i32)>,
    pub be_packet: Option<BytesMut>,
}

/// Vanilla `BlockItem.place` post-placement component application on the target chunk.
pub fn apply_item_to_placed_block(ch: Option<&mut Chunk>, pos: BlockPos, mut state: u16, stack: &Stack, is_op: bool) -> AppliedBlockData {
    let mut out_data = AppliedBlockData {
        new_state: state,
        skip_sign_editor: false,
        live_items: None,
        furnace_timers: None,
        be_packet: None,
    };
    if stack.patch.is_none() {
        return out_data;
    }
    let c = components::ids();

    if let Some(Tag::Compound(props)) = stack.component_nbt(c.block_state) {
        let b = &rine_data::get().blocks;
        let mut modified = state;
        for (k, v) in props {
            if let Tag::String(val) = v {
                if let Some(next) = b.with_prop(modified, k, val) {
                    modified = next;
                }
            }
        }
        state = modified;
        out_data.new_state = state;
    }

    let binfo = rine_data::get().blocks.block_of(state);
    let short_block = binfo.name.strip_prefix("minecraft:").unwrap_or(&binfo.name);
    let Some(type_id) = type_of_block(binfo.id) else {
        return out_data;
    };
    let type_name = type_name_str(type_id);
    let short_be = type_name.strip_prefix("minecraft:").unwrap_or(type_name);
    let Some(ch) = ch else { return out_data };

    let mut be_nbt = find(ch, pos).and_then(|be| be.nbt.clone()).unwrap_or_else(Tag::compound);
    let mut be_changed = false;

    if let Some(Tag::Compound(fields)) = stack.component_nbt(c.block_entity_data) {
        let matches_type = fields
            .iter()
            .find(|(k, _)| k == "id")
            .and_then(|(_, v)| match v {
                Tag::String(s) => Some(s.strip_prefix("minecraft:").unwrap_or(s.as_str())),
                _ => None,
            })
            .is_some_and(|id| id == short_be);
        if matches_type && (!be_only_op_can_set_nbt(short_be) || is_op) {
            for (k, v) in fields {
                if matches!(k.as_str(), "id" | "x" | "y" | "z") {
                    continue;
                }
                put(&mut be_nbt, k, v.clone());
                be_changed = true;
            }
            if let Some(items_tag) = be_nbt.get("Items") {
                if let Some(sz) = container_slot_count(short_block, short_be) {
                    out_data.live_items = Some(items_from_tag(items_tag, sz));
                }
            }
            if matches!(short_be, "furnace" | "smoker" | "blast_furnace") {
                let bl = int_of(&be_nbt, "lit_time_remaining").unwrap_or(0);
                let bt = int_of(&be_nbt, "lit_total_time").unwrap_or(0);
                let ck = int_of(&be_nbt, "cooking_time_spent").unwrap_or(0);
                let ct = int_of(&be_nbt, "cooking_total_time").unwrap_or(0);
                if bl > 0 || bt > 0 || ck > 0 || ct > 0 {
                    out_data.furnace_timers = Some((bl, bt, ck, ct));
                }
            }
            // `JukeboxBlock.setPlacedBy`: set `HAS_RECORD=true` when `block_entity_data` has `RecordItem`.
            if short_be == "jukebox" && be_nbt.get("RecordItem").is_some() {
                if let Some(next) = rine_data::get().blocks.with_prop(state, "has_record", "true") {
                    state = next;
                    out_data.new_state = state;
                }
            }
        }
    }

    // Vanilla `RandomizableContainerBlockEntity.applyImplicitComponents`: copy `minecraft:container_loot`.
    if let Some(loot_tag) = stack.component_nbt(c.container_loot) {
        if let Some(lt) = loot_tag.get_str("loot_table") {
            put(&mut be_nbt, "LootTable", Tag::String(lt.to_string()));
            if let Some(seed) = loot_tag.get("seed").and_then(|t| match t {
                Tag::Long(v) => Some(*v),
                Tag::Int(v) => Some(i64::from(*v)),
                _ => None,
            }) {
                if seed != 0 {
                    put(&mut be_nbt, "LootTableSeed", Tag::Long(seed));
                }
            }
            be_changed = true;
        }
    }

    if let Some(sz) = container_slot_count(short_block, short_be) {
        if let Some(items) = stack.container_items(sz) {
            if short_be == "shelf" {
                put(&mut be_nbt, "Items", items_tag(&items));
            } else {
                // Live items are transferred directly into `containers::State` via `out_data.live_items`
                // (O(slots) Arc clones, zero NBT serialization on placement); disk saves materialize `Items`.
                if let Tag::Compound(fields) = &mut be_nbt {
                    fields.retain(|(k, _)| k != "Items");
                }
                out_data.live_items = Some(items);
            }
            be_changed = true;
        }
    }
    if short_be != "skull" {
        if let Some(name) = stack.component_nbt(c.custom_name) {
            put(&mut be_nbt, "CustomName", name.clone());
            be_changed = true;
        }
    }
    if let Some(lock) = stack.component_nbt(c.lock).filter(|t| is_locked_tag(t)) {
        put(&mut be_nbt, "lock", lock.clone());
        be_changed = true;
    }
    if matches!(short_be, "sign" | "hanging_sign") {
        if let Some(front) = stack.component_nbt(c.sign_text_front) {
            put(&mut be_nbt, "front_text", front.clone());
            be_changed = true;
            out_data.skip_sign_editor = true;
        }
        if let Some(back) = stack.component_nbt(c.sign_text_back) {
            put(&mut be_nbt, "back_text", back.clone());
            be_changed = true;
            out_data.skip_sign_editor = true;
        }
        if stack.component_nbt(c.waxed).is_some() {
            put(&mut be_nbt, "is_waxed", Tag::Byte(1));
            be_changed = true;
            out_data.skip_sign_editor = true;
        }
    }
    if short_be == "skull" {
        if let Some(prof) = stack.component_nbt_cow(c.profile) {
            put(&mut be_nbt, "profile", prof.into_owned());
            be_changed = true;
        }
        if let Some(snd) = stack.component_nbt_cow(c.note_block_sound) {
            put(&mut be_nbt, "note_block_sound", snd.into_owned());
            be_changed = true;
        }
        if let Some(name) = stack.component_nbt_cow(c.custom_name) {
            put(&mut be_nbt, "custom_name", name.into_owned());
            be_changed = true;
        }
    }
    if short_be == "banner" {
        if let Some(patterns) = stack.component_nbt_cow(c.banner_patterns) {
            put(&mut be_nbt, "patterns", patterns.into_owned());
            be_changed = true;
        }
    }
    if short_be == "decorated_pot" {
        if let Some(sherds) = stack.component_nbt_cow(c.pot_decorations) {
            put(&mut be_nbt, "sherds", sherds.into_owned());
            be_changed = true;
        }
        if let Some(items) = stack.container_items(1) {
            if let Some(st) = items.into_iter().next().filter(|s| !s.is_empty()) {
                put(&mut be_nbt, "item", st.to_nbt());
                be_changed = true;
            }
        }
    }

    if short_be == "beehive" {
        if let Some(bees) = stack.component_nbt_cow(c.bees) {
            put(&mut be_nbt, "bees", bees.into_owned());
            be_changed = true;
        }
    }

    if let Some(patch) = stack.patch.as_deref() {
        let extra = patch.extra_block_entity_nbt(&[
            c.block_entity_data,
            c.block_state,
            c.container,
            c.custom_name,
            c.lock,
            c.sign_text_front,
            c.sign_text_back,
            c.waxed,
            c.note_block_sound,
            c.profile,
            c.banner_patterns,
            c.pot_decorations,
            c.bees,
        ]);
        if !extra.is_empty() {
            put(&mut be_nbt, "components", Tag::Compound(extra));
            be_changed = true;
        }
    }

    if be_changed {
        if sends_update_packet(short_be) {
            out_data.be_packet = Some(out::block_entity_data(pos, type_id, &be_nbt));
        }
        let stored_nbt = match &be_nbt {
            Tag::Compound(f) if f.is_empty() => None,
            _ => Some(be_nbt),
        };
        if let Some(be) = find_mut(ch, pos) {
            be.nbt = stored_nbt;
        } else {
            ch.block_entities.push(BlockEntity {
                x: (pos.x & 15) as u8,
                y: pos.y as i16,
                z: (pos.z & 15) as u8,
                type_id,
                nbt: stored_nbt,
            });
        }
        ch.dirty = true;
    }
    out_data
}

/// Inserts or replaces a block entity entry on `ch` at `pos` and marks `ch.dirty = true`.
pub fn upsert_be(ch: &mut Chunk, pos: BlockPos, type_id: u32, nbt: Option<Tag>) {
    if let Some(be) = find_mut(ch, pos) {
        be.type_id = type_id;
        be.nbt = nbt;
    } else {
        ch.block_entities.push(BlockEntity {
            x: (pos.x & 15) as u8,
            y: pos.y as i16,
            z: (pos.z & 15) as u8,
            type_id,
            nbt,
        });
    }
    ch.dirty = true;
}

/// Dense lookup table for `#minecraft:breaks_decorated_pots` item tag.
fn breaks_decorated_pots(item_id: u32) -> bool {
    static LUT: OnceLock<Vec<bool>> = OnceLock::new();
    let table = LUT.get_or_init(|| {
        let d = rine_data::get();
        let mut v = vec![false; d.items.items.len()];
        if let Some(names) = d.registries.tag("minecraft:item", "minecraft:breaks_decorated_pots") {
            for name in names {
                if let Some(it) = d.items.by_name(name) {
                    if let Some(slot) = v.get_mut(it.id as usize) {
                        *slot = true;
                    }
                }
            }
        }
        v
    });
    table.get(item_id as usize).copied().unwrap_or(false)
}

/// Applies vanilla `BlockEntity` drop preservation (`BannerBlockEntity`, `SkullBlockEntity`,
/// `CopperGolemStatueBlockEntity`, `DecoratedPotBlockEntity`, `ShelfBlockEntity`) to `base_drops`
/// BEFORE the block entity is removed from `ch`.
pub fn apply_be_break_drops(
    ch: Option<&Chunk>,
    pos: BlockPos,
    state: u16,
    tool: &Stack,
    silk_touch: bool,
    base_drops: &mut Vec<Stack>,
) {
    let b = &rine_data::get().blocks;
    let binfo = b.block_of(state);
    let Some(type_id) = type_of_block(binfo.id) else { return };
    let short_be = type_name_str(type_id);
    let short_be = short_be.strip_prefix("minecraft:").unwrap_or(short_be);
    let be_nbt = ch.and_then(|c| find(c, pos)).and_then(|be| be.nbt.as_ref());
    let c = components::ids();

    match short_be {
        "banner" => {
            if let Some(nbt) = be_nbt {
                for drop in base_drops.iter_mut() {
                    if let Some(patterns) = nbt.get("patterns") {
                        if matches!(patterns, Tag::List(l) if !l.is_empty()) {
                            drop.set_component_nbt(c.banner_patterns, patterns.clone());
                        }
                    }
                    if let Some(name) = nbt.get("CustomName") {
                        drop.set_component_nbt(c.custom_name, name.clone());
                    }
                }
            }
        }
        "skull" => {
            if let Some(nbt) = be_nbt {
                for drop in base_drops.iter_mut() {
                    if let Some(prof) = nbt.get("profile") {
                        drop.set_component_nbt(c.profile, prof.clone());
                    }
                    if let Some(snd) = nbt.get("note_block_sound") {
                        drop.set_component_nbt(c.note_block_sound, snd.clone());
                    }
                    if let Some(name) = nbt.get("custom_name") {
                        drop.set_component_nbt(c.custom_name, name.clone());
                    }
                }
            }
        }
        "copper_golem_statue" => {
            if let Some(nbt) = be_nbt {
                if let Some(name) = nbt.get("CustomName") {
                    for drop in base_drops.iter_mut() {
                        drop.set_component_nbt(c.custom_name, name.clone());
                    }
                }
            }
        }
        "shelf" => {
            if let Some(items_tag) = be_nbt.and_then(|n| n.get("Items")) {
                for st in items_from_tag(items_tag, 3) {
                    if !st.is_empty() {
                        base_drops.push(st);
                    }
                }
            }
        }
        "beehive" => {
            if silk_touch {
                if let Some(bees) = be_nbt.and_then(|n| n.get("bees")) {
                    if matches!(bees, Tag::List(l) if !l.is_empty()) {
                        for drop in base_drops.iter_mut() {
                            drop.set_component_nbt(c.bees, bees.clone());
                        }
                    }
                }
                if let Some(hl) = rine_data::get().blocks.get_prop(state, "honey_level") {
                    if hl != "0" {
                        for drop in base_drops.iter_mut() {
                            drop.set_component_nbt(
                                c.block_state,
                                Tag::compound().with("honey_level", Tag::String(hl.to_string())),
                            );
                        }
                    }
                }
            }
        }
        "decorated_pot" => {
            let stored = be_nbt.and_then(|n| n.get("item")).and_then(Stack::from_nbt).filter(|s| !s.is_empty());
            let sherds = be_nbt.and_then(|n| n.get("sherds")).cloned();
            let shatter = !tool.is_empty() && breaks_decorated_pots(tool.item) && !silk_touch;
            if shatter {
                let items = &rine_data::get().items;
                let brick_id = items.by_name("minecraft:brick").map_or(0, |i| i.id);
                base_drops.clear();
                let mut dropped_sherds = 0usize;
                if let Some(Tag::List(list)) = &sherds {
                    for tag in list.iter().take(4) {
                        let id = match tag {
                            Tag::String(s) => items.by_name(s).map_or(brick_id, |i| i.id),
                            _ => brick_id,
                        };
                        if id != 0 {
                            base_drops.push(Stack::new(id, 1));
                        }
                        dropped_sherds += 1;
                    }
                }
                while dropped_sherds < 4 {
                    if brick_id != 0 {
                        base_drops.push(Stack::new(brick_id, 1));
                    }
                    dropped_sherds += 1;
                }
            } else if let Some(sherds_tag) = sherds {
                if matches!(&sherds_tag, Tag::List(l) if !l.is_empty()) {
                    for drop in base_drops.iter_mut() {
                        drop.set_component_nbt(c.pot_decorations, sherds_tag.clone());
                    }
                }
            }
            if let Some(st) = stored {
                base_drops.push(st);
            }
        }
        _ => {}
    }
}

/// Updates a mob spawner's `SpawnData` from a spawn egg and returns the `C_BLOCK_ENTITY_DATA` packet.
pub fn set_spawner_entity(ch: &mut Chunk, pos: BlockPos, clicked_state: u16, ent_id: String, stack: &Stack, is_op: bool) -> Option<BytesMut> {
    let b = &rine_data::get().blocks;
    let type_id = type_of_block(b.block_of(clicked_state).id)?;
    let c = components::ids();
    let mut ent_tag = if is_op {
        stack.component_nbt(c.entity_data).cloned().unwrap_or_else(Tag::compound)
    } else {
        Tag::compound()
    };
    put(&mut ent_tag, "id", Tag::String(ent_id));
    let spawn_data = Tag::compound().with("entity", ent_tag);
    let mut be_nbt = find(ch, pos).and_then(|be| be.nbt.clone()).unwrap_or_else(Tag::compound);
    put(&mut be_nbt, "SpawnData", spawn_data);
    if let Some(be) = find_mut(ch, pos) {
        be.nbt = Some(be_nbt.clone());
    } else {
        ch.block_entities.push(BlockEntity {
            x: (pos.x & 15) as u8,
            y: pos.y as i16,
            z: (pos.z & 15) as u8,
            type_id,
            nbt: Some(be_nbt.clone()),
        });
    }
    ch.dirty = true;
    Some(out::block_entity_data(pos, type_id, &be_nbt))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_entity_types() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let ty = |n: &str| type_of_block(b.block(n).unwrap().id).map(type_name);
        assert_eq!(ty("chest").as_deref(), Some("minecraft:chest"));
        assert_eq!(ty("hopper").as_deref(), Some("minecraft:hopper"));
        assert_eq!(ty("red_shulker_box").as_deref(), Some("minecraft:shulker_box"));
        assert_eq!(ty("oak_wall_hanging_sign").as_deref(), Some("minecraft:hanging_sign"));
        assert_eq!(ty("oak_sign").as_deref(), Some("minecraft:sign"));
        assert_eq!(ty("repeating_command_block").as_deref(), Some("minecraft:command_block"));
        assert_eq!(ty("stone"), None);
        assert_eq!(ty("piston_head"), None);
    }

    #[test]
    fn barrel_pick_and_place_preserves_items_and_custom_name() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let items = &rine_data::get().items;
        let barrel_state = b.block("barrel").unwrap().default_state as u16;
        let barrel_item = items.by_name("barrel").unwrap().id;
        let diamond = items.by_name("diamond").unwrap().id;
        let c = components::ids();

        let mut ch = Chunk::new(rine_world::ChunkPos::new(0, 0));
        let pos1 = BlockPos::new(2, 64, 3);
        let mut gem = Stack::new(diamond, 12);
        gem.set_component_nbt(c.custom_name, Tag::String("Loot".into()));
        let mut live = vec![Stack::EMPTY; 27];
        live[4] = gem.clone();
        let type_id = type_of_block(b.block("barrel").unwrap().id).unwrap();
        ch.block_entities.push(BlockEntity {
            x: 2,
            y: 64,
            z: 3,
            type_id,
            nbt: Some(Tag::compound().with("CustomName", Tag::String("Stash".into()))),
        });

        // Ctrl+middle-click copies live container + custom name onto item
        let mut picked = Stack::new(barrel_item, 1);
        add_block_data_to_item(Some(&ch), pos1, barrel_state, Some(live), None, &mut picked);
        assert!(picked.has_component(c.container));
        assert_eq!(picked.component_nbt(c.custom_name), Some(&Tag::String("Stash".into())));

        // Place a second barrel using that picked stack
        let pos2 = BlockPos::new(5, 64, 3);
        let applied = apply_item_to_placed_block(Some(&mut ch), pos2, barrel_state, &picked, false);
        // Vanilla BarrelBlockEntity.getUpdatePacket() returns null (never leaks chest items over network).
        assert!(applied.be_packet.is_none());
        let restored = applied.live_items.expect("restored items");
        assert_eq!(restored[4], gem);
        let be2 = find(&ch, pos2).and_then(|be| be.nbt.as_ref()).expect("be2 nbt");
        assert_eq!(be2.get("CustomName"), Some(&Tag::String("Stash".into())));
    }

    #[test]
    fn spawner_egg_sets_spawn_data() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let spawner_state = b.block("spawner").unwrap().default_state as u16;
        let egg = rine_data::get().items.by_name("zombie_spawn_egg").unwrap().id;
        let mut ch = Chunk::new(rine_world::ChunkPos::new(0, 0));
        let pos = BlockPos::new(1, 64, 1);
        let pkt = set_spawner_entity(&mut ch, pos, spawner_state, "minecraft:zombie".into(), &Stack::new(egg, 1), false);
        assert!(pkt.is_some());
        let be = find(&ch, pos).and_then(|be| be.nbt.as_ref()).unwrap();
        let ent = be.get("SpawnData").and_then(|t| t.get("entity")).unwrap();
        assert_eq!(ent.get_str("id"), Some("minecraft:zombie"));
    }

    #[test]
    fn items_round_trip() {
        rine_data::init();
        let reg = rine_data::get().registries.reg("minecraft:item");
        let mut v = vec![Stack::EMPTY; 27];
        v[0] = Stack::new(reg.id("minecraft:diamond").unwrap(), 3);
        v[7] = Stack::damaged(reg.id("minecraft:iron_pickaxe").unwrap(), 1, 5);
        assert_eq!(items_from_tag(&items_tag(&v), 27), v);
    }

    #[test]
    fn pick_and_place_handles_6_level_recursion_and_guards_oversized_bomb() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let items = &rine_data::get().items;
        let chest_state = b.block("chest").unwrap().default_state as u16;
        let chest_item = items.by_name("chest").unwrap().id;
        let c = components::ids();
        let mut ch = Chunk::new(rine_world::ChunkPos::new(0, 0));

        // 6 levels x 5 copies = 15,625 logical chests (~110 KiB wire, valid in vanilla).
        let mut cur = Stack::new(chest_item, 1);
        for level in 0..6 {
            let mut live = vec![Stack::EMPTY; 27];
            for slot in live.iter_mut().take(5) {
                *slot = cur.clone();
            }
            let pos = BlockPos::new(level, 64, 0);
            let mut picked = Stack::new(chest_item, 1);
            add_block_data_to_item(Some(&ch), pos, chest_state, Some(live), None, &mut picked);
            assert!(picked.has_component(c.container), "level {level} must retain container");
            let applied = apply_item_to_placed_block(Some(&mut ch), BlockPos::new(level, 65, 0), chest_state, &picked, false);
            assert!(applied.be_packet.is_none(), "chest must not emit C_BLOCK_ENTITY_DATA");
            let restored = applied.live_items.expect("restored items");
            assert_eq!(restored[0], cur);
            cur = picked;
        }

        // Now build a 27^4 chest (~3.4 MiB) and put 27 copies in a chest (~91 MiB > 8 MiB protocol limit).
        let mut big = Stack::new(chest_item, 1);
        for _ in 0..4 {
            let cc = Stack::build_container(&vec![big.clone(); 27]);
            let mut next = Stack::new(chest_item, 1);
            next.set_container(Arc::new(cc));
            big = next;
        }
        let mut bomb_picked = Stack::new(chest_item, 1);
        add_block_data_to_item(Some(&ch), BlockPos::new(10, 64, 0), chest_state, Some(vec![big; 27]), None, &mut bomb_picked);
        assert!(
            !bomb_picked.has_component(c.container),
            "pick_block must omit >7 MiB container component that would disconnect client"
        );
    }

    #[test]
    fn banner_patterns_and_custom_name_preserve_on_place_and_break() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let items = &rine_data::get().items;
        let c = components::ids();
        let banner_state = b.default_state("minecraft:white_banner");
        let banner_item = items.by_name("white_banner").unwrap().id;
        let pos = BlockPos::new(3, 64, 4);
        let mut ch = Chunk::new(rine_world::ChunkPos::new(0, 0));

        let patterns = Tag::List(vec![
            Tag::compound()
                .with("pattern", Tag::String("minecraft:stripe_top".into()))
                .with("color", Tag::String("red".into())),
        ]);
        let mut placed = Stack::new(banner_item, 1);
        placed.set_component_nbt(c.banner_patterns, patterns.clone());
        placed.set_component_nbt(c.custom_name, Tag::String("War Banner".into()));

        let applied = apply_item_to_placed_block(Some(&mut ch), pos, banner_state, &placed, false);
        assert!(applied.be_packet.is_some(), "banner placement must send C_BLOCK_ENTITY_DATA");
        let be = find(&ch, pos).and_then(|be| be.nbt.as_ref()).expect("banner be");
        assert_eq!(be.get("patterns"), Some(&patterns));
        assert_eq!(be.get("CustomName"), Some(&Tag::String("War Banner".into())));

        let mut drops = vec![Stack::new(banner_item, 1)];
        apply_be_break_drops(Some(&ch), pos, banner_state, &Stack::EMPTY, false, &mut drops);
        assert_eq!(drops[0].component_nbt(c.banner_patterns), Some(&patterns));
        assert_eq!(drops[0].component_nbt(c.custom_name), Some(&Tag::String("War Banner".into())));
    }

    #[test]
    fn skull_profile_note_block_sound_and_name_preserve_on_place_and_break() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let items = &rine_data::get().items;
        let c = components::ids();
        let head_state = b.default_state("minecraft:player_head");
        let head_item = items.by_name("player_head").unwrap().id;
        let pos = BlockPos::new(4, 64, 5);
        let mut ch = Chunk::new(rine_world::ChunkPos::new(0, 0));

        let profile = Tag::compound().with("name", Tag::String("Notch".into()));
        let sound = Tag::String("minecraft:entity.creeper.primed".into());
        let mut placed = Stack::new(head_item, 1);
        placed.set_component_nbt(c.profile, profile.clone());
        placed.set_component_nbt(c.note_block_sound, sound.clone());
        placed.set_component_nbt(c.custom_name, Tag::String("Notch's Head".into()));

        let applied = apply_item_to_placed_block(Some(&mut ch), pos, head_state, &placed, false);
        assert!(applied.be_packet.is_some(), "skull placement must send C_BLOCK_ENTITY_DATA");
        let be = find(&ch, pos).and_then(|be| be.nbt.as_ref()).expect("skull be");
        assert_eq!(be.get("profile"), Some(&profile));
        assert_eq!(be.get("note_block_sound"), Some(&sound));
        assert_eq!(be.get("custom_name"), Some(&Tag::String("Notch's Head".into())));

        let mut drops = vec![Stack::new(head_item, 1)];
        apply_be_break_drops(Some(&ch), pos, head_state, &Stack::EMPTY, false, &mut drops);
        assert_eq!(drops[0].component_nbt(c.profile), Some(&profile));
        assert_eq!(drops[0].component_nbt(c.note_block_sound), Some(&sound));
        assert_eq!(drops[0].component_nbt(c.custom_name), Some(&Tag::String("Notch's Head".into())));
    }

    #[test]
    fn decorated_pot_and_statue_and_shelf_preserve_and_drop() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let items = &rine_data::get().items;
        let c = components::ids();
        let mut ch = Chunk::new(rine_world::ChunkPos::new(0, 0));

        // Decorated pot: sherds + stored item
        let pot_st = b.default_state("minecraft:decorated_pot");
        let pot_item = items.by_name("decorated_pot").unwrap().id;
        let emerald = items.by_name("emerald").unwrap().id;
        let pickaxe = items.by_name("iron_pickaxe").unwrap().id;
        let sherds = Tag::List(vec![Tag::String("minecraft:arms_up_pottery_sherd".into())]);
        let mut pot_stack = Stack::new(pot_item, 1);
        pot_stack.set_component_nbt(c.pot_decorations, sherds.clone());
        pot_stack.set_container(Arc::new(Stack::build_container(&[Stack::new(emerald, 7)])));

        let ppos = BlockPos::new(1, 64, 1);
        let applied = apply_item_to_placed_block(Some(&mut ch), ppos, pot_st, &pot_stack, false);
        assert!(applied.be_packet.is_some());

        // Break by hand -> preserves pot_decorations + drops stored item
        let mut hand_drops = vec![Stack::new(pot_item, 1)];
        apply_be_break_drops(Some(&ch), ppos, pot_st, &Stack::EMPTY, false, &mut hand_drops);
        assert_eq!(hand_drops.len(), 2);
        assert_eq!(hand_drops[0].component_nbt(c.pot_decorations), Some(&sherds));
        assert_eq!(hand_drops[1].item, emerald);
        assert_eq!(hand_drops[1].count, 7);

        // Break with iron pickaxe without Silk Touch -> shatters into 1 sherd + 3 bricks + stored emerald
        let mut tool_drops = vec![Stack::new(pot_item, 1)];
        apply_be_break_drops(Some(&ch), ppos, pot_st, &Stack::new(pickaxe, 1), false, &mut tool_drops);
        assert_eq!(tool_drops.len(), 5);
        assert_eq!(tool_drops[4].item, emerald);

        // Copper golem statue pick-block preserves copper_golem_pose in block_state
        let statue_st = b.with_prop(b.default_state("minecraft:copper_golem_statue"), "copper_golem_pose", "star").unwrap();
        let statue_item = items.by_name("copper_golem_statue").unwrap().id;
        let mut picked = Stack::new(statue_item, 1);
        add_block_data_to_item(Some(&ch), BlockPos::new(2, 64, 2), statue_st, None, None, &mut picked);
        assert_eq!(
            picked.component_nbt(c.block_state).and_then(|t| t.get_str("copper_golem_pose")),
            Some("star")
        );
    }
}
