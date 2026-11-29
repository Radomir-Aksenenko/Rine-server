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
use std::sync::OnceLock;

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
pub fn items_tag(items: &[Stack]) -> Tag {
    let mut v = Vec::new();
    for (i, st) in items.iter().enumerate() {
        if st.is_empty() {
            continue;
        }
        let mut tag = st.to_nbt();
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

/// Slot count for vanilla block entities that store `Items` / `minecraft:container`.
pub fn container_slot_count(short_block: &str, short_be: &str) -> Option<usize> {
    if short_block.ends_with("shulker_box") || short_block.ends_with("copper_chest") {
        return Some(27);
    }
    match short_be {
        "chest" | "trapped_chest" | "barrel" | "shulker_box" => Some(27),
        "dispenser" | "dropper" | "crafter" => Some(9),
        "hopper" | "brewing_stand" => Some(5),
        "furnace" | "smoker" | "blast_furnace" => Some(3),
        _ => None,
    }
}

fn be_only_op_can_set_nbt(short_be: &str) -> bool {
    matches!(
        short_be,
        "command_block" | "structure_block" | "jigsaw" | "mob_spawner" | "trial_spawner" | "test_block" | "test_instance_block"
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
            stack.set_component_nbt(c.container, Stack::container_tag(&items));
        }
        if let Some(name) = custom.get("CustomName").cloned() {
            stack.set_component_nbt(c.custom_name, name);
        }
        if let Some(lock) = custom.get("lock").cloned() {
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
        }
    }

    if let Some(container_tag) = stack.component_nbt(c.container) {
        if let Some(sz) = container_slot_count(short_block, short_be) {
            let items = Stack::from_container_tag(container_tag, sz);
            put(&mut be_nbt, "Items", items_tag(&items));
            out_data.live_items = Some(items);
            be_changed = true;
        }
    }
    if let Some(name) = stack.component_nbt(c.custom_name) {
        put(&mut be_nbt, "CustomName", name.clone());
        be_changed = true;
    }
    if let Some(lock) = stack.component_nbt(c.lock) {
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

    if let Some(patch) = stack.patch.as_deref() {
        let reg = rine_data::get().registries.reg("minecraft:data_component_type");
        let mut extra = Vec::new();
        for (ty, val) in &patch.added {
            if *ty == c.block_entity_data
                || *ty == c.block_state
                || *ty == c.container
                || *ty == c.custom_name
                || *ty == c.lock
                || *ty == c.sign_text_front
                || *ty == c.sign_text_back
                || *ty == c.waxed
            {
                continue;
            }
            if let (Some(name), components::ComponentVal::Nbt(tag)) = (reg.name(*ty), val) {
                extra.push((name.to_string(), tag.clone()));
            }
        }
        if !extra.is_empty() {
            put(&mut be_nbt, "components", Tag::Compound(extra));
            be_changed = true;
        }
    }

    if be_changed {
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
        out_data.be_packet = Some(out::block_entity_data(pos, type_id, &be_nbt));
    }
    out_data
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
        assert!(picked.component_nbt(c.container).is_some());
        assert_eq!(picked.component_nbt(c.custom_name), Some(&Tag::String("Stash".into())));

        // Place a second barrel using that picked stack
        let pos2 = BlockPos::new(5, 64, 3);
        let applied = apply_item_to_placed_block(Some(&mut ch), pos2, barrel_state, &picked, false);
        assert!(applied.be_packet.is_some());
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
}
