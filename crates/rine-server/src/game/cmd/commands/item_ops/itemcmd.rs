//! /item and /loot (`ItemCommands`, `item/*Accessor`, `LootCommand`,
//! `SlotRanges`, `SlotCollection`, `ItemProvider`, `LootItemFunctions`).
//!
//! Supports all entity & block-container slots, all 42 Vanilla 26.3
//! `LootItemFunction` modifiers (inline & datapack), all 20 `LootItemCondition`
//! predicates, datapack & inline `SlotSources`, and all Vanilla + datapack
//! loot tables (`mine`, `kill`, `fish`, `loot`, `give`, `spawn`, `replace`, `insert`).

use crate::components;
use crate::components::loot_eval::{CompiledFunction, CompiledOp, CompiledTable, LootEvalCtx};
use crate::game::cmd::{feedback, lit, select, Commands, Ctx, SimpleFn};
use crate::game::containers::craft_result;
use crate::game::entity::ai::misc_ent::UtilityKind;
use crate::game::entity::ai::systems::equip::MobEquip;
use crate::game::entity::{self, Kind};
use crate::game::items;
use crate::game::loot;
use crate::game::player::{max_stack, Player};
use crate::game::track;
use crate::game::Game;
use crate::out;
use crate::stack::Stack;
use ahash::AHashMap;
use rine_command::args::item::ItemPredicate;
use rine_command::args::misc::{self, IdOrInline};
use rine_command::args::Arg;
use rine_command::{CmdError, CmdResult};
use rine_protocol::nbt::Tag;
use rine_protocol::text::{hover_item, Text};
use rine_world::DimensionId;
use std::io::Read;
use std::sync::OnceLock;

const NOT_CONTAINER_TARGET: &str = "commands.item.target.not_a_container";
const NOT_CONTAINER_SOURCE: &str = "commands.item.source.not_a_container";

pub fn register(c: &mut Commands) {
    let tree = c.tree.clone();
    for n in tree.nodes.iter().filter(|n| n.executable) {
        let f: SimpleFn = match n.path.split(' ').next() {
            Some("item") => item_cmd as SimpleFn,
            Some("loot") => loot_cmd as SimpleFn,
            _ => continue,
        };
        c.exec(n.path, f);
    }
}

/// All built-in Vanilla 26.3 loot tables (blocks, chests, entities, fishing, gameplay, etc.)
/// decompressed once lazily from `rine_data::raw::ALL_LOOT_TABLES_Z`.
fn builtin_loot_tables() -> &'static AHashMap<String, CompiledTable> {
    static TABLES: OnceLock<AHashMap<String, CompiledTable>> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut dec = flate2::read::ZlibDecoder::new(rine_data::raw::ALL_LOOT_TABLES_Z);
        let mut raw = Vec::with_capacity(512 * 1024);
        if dec.read_to_end(&mut raw).is_err() {
            return AHashMap::new();
        }
        let Ok(map) = serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(&raw) else {
            return AHashMap::new();
        };
        let mut out = AHashMap::with_capacity(map.len());
        for (k, v) in map {
            let norm = if k.contains(':') { k } else { format!("minecraft:{k}") };
            out.insert(norm, CompiledTable::parse(&v));
        }
        out
    })
}

fn lookup_loot_table<'a>(g: &'a Game, id: &str) -> Option<&'a CompiledTable> {
    let norm = if id.contains(':') {
        std::borrow::Cow::Borrowed(id)
    } else {
        std::borrow::Cow::Owned(format!("minecraft:{id}"))
    };
    g.cs.datapack
        .loot_table(norm.as_ref())
        .or_else(|| builtin_loot_tables().get(norm.as_ref()))
}

// ---------------------------------------------------------------------------
// Response tracking (`CommandResponseTracker`, NON_ZERO element type only)
// ---------------------------------------------------------------------------

struct Tracker<E: Clone> {
    total: i32,
    nonzero: usize,
    /// The element, when exactly one non-zero element was tracked.
    only: Option<E>,
}

impl<E: Clone> Tracker<E> {
    fn new() -> Self {
        Self { total: 0, nonzero: 0, only: None }
    }
    fn track(&mut self, e: E, value: i32) {
        self.total += value;
        if value != 0 {
            self.nonzero += 1;
            self.only = if self.nonzero == 1 { Some(e) } else { None };
        }
    }
}

// ---------------------------------------------------------------------------
// Item providers (`ArrayItemProvider`, `Cycled`, `FallbackItemProvider`)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// `ItemProvider.of`: each item once.
    Of,
    /// `ItemProvider.cycle`: repeats forever.
    Cycle,
    /// `ItemProvider.of(...).orElseProvide(EMPTY)`: never runs out.
    OrEmpty,
}

struct Provider {
    items: Vec<Stack>,
    pos: usize,
    mode: Mode,
}

impl Provider {
    fn restart(&mut self) {
        self.pos = 0;
    }
    fn has_next(&self) -> bool {
        match self.mode {
            Mode::Of => self.pos < self.items.len(),
            Mode::Cycle => !self.items.is_empty(),
            Mode::OrEmpty => true,
        }
    }
    fn next(&mut self) -> Stack {
        match self.mode {
            Mode::Of | Mode::OrEmpty => {
                if self.pos < self.items.len() {
                    self.pos += 1;
                    self.items[self.pos - 1].clone()
                } else {
                    Stack::EMPTY
                }
            }
            Mode::Cycle => {
                let s = self.items[self.pos % self.items.len()].clone();
                self.pos += 1;
                s
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Slots
// ---------------------------------------------------------------------------

/// Equipment slots that validate what they accept (`createEquipmentSlotAccess`).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Equip {
    Chest,
    Legs,
    Feet,
}

#[derive(Clone, Copy, Debug)]
enum Slot {
    /// Index in `Player.inv.slots` (window-0 numbering).
    Inv { player: usize, idx: usize, equip: Option<Equip> },
    Cursor { player: usize },
    /// Body and saddle: no storage, only empty stacks can be set.
    Virtual,
    /// `ItemEntity.getSlot(0)`.
    Contents { eid: i32 },
    /// `LivingEntity.getSlot` for simulated mobs (`MobEquip::slots[0..6]`).
    MobEquip { eid: i32, idx: usize },
    /// `ItemFrame.getSlot(0)`.
    ItemFrame { eid: i32 },
    /// `ArmorStand` equipment slots (`98..=103`).
    ArmorStandEquip { eid: i32, idx: usize },
    /// `Player.getEnderChestInventory` (`200..=226`).
    EnderChest { uuid: uuid::Uuid, idx: usize },
    /// Entity mount/mob inventory backed by `containers::entity_store_items`.
    EntityStore { eid: i32, idx: usize, min_len: usize },
}

/// Armour item kind from `minecraft:equippable` component override or item name.
fn equip_of(s: &Stack) -> Option<Equip> {
    use crate::components::item_behavior::{equippable_override, ComponentOverride};
    match equippable_override(s.patch.as_deref()) {
        ComponentOverride::Removed => return None,
        ComponentOverride::Custom(spec) => {
            if !spec.allows_entity("minecraft:player") {
                return None;
            }
            return match spec.slot.as_str() {
                "chest" => Some(Equip::Chest),
                "legs" => Some(Equip::Legs),
                "feet" => Some(Equip::Feet),
                _ => None,
            };
        }
        ComponentOverride::Default => {}
    }
    let name = rine_data::get().items.get(s.item)?.name.as_str();
    let n = name.strip_prefix("minecraft:").unwrap_or(name);
    if n.ends_with("_chestplate") || n == "elytra" {
        Some(Equip::Chest)
    } else if n.ends_with("_leggings") {
        Some(Equip::Legs)
    } else if n.ends_with("_boots") {
        Some(Equip::Feet)
    } else {
        None
    }
}

fn player_ref(g: &Game, p: usize) -> Option<&Player> {
    g.players.get(p)?.as_ref()
}

/// `Entity.getSlot` for players, mobs, mounts, item entities, item frames, and armor stands.
fn entity_slot(g: &Game, eid: i32, id: i32) -> Option<Slot> {
    if let Some(&p) = g.by_eid.get(&eid) {
        let pl = player_ref(g, p)?;
        let held = pl.held as usize;
        let uuid = pl.uuid;
        let inv = |idx: usize, equip: Option<Equip>| Some(Slot::Inv { player: p, idx, equip });
        return match id {
            0..=8 => inv(36 + id as usize, None),
            9..=35 => inv(id as usize, None),
            98 => inv(36 + held, None),
            99 => inv(45, None),
            100 => inv(8, Some(Equip::Feet)),
            101 => inv(7, Some(Equip::Legs)),
            102 => inv(6, Some(Equip::Chest)),
            103 => inv(5, None),
            105 | 106 => Some(Slot::Virtual),
            200..=226 => Some(Slot::EnderChest { uuid, idx: (id - 200) as usize }),
            499 => Some(Slot::Cursor { player: p }),
            500..=503 => inv(1 + (id - 500) as usize, None),
            _ => None,
        };
    }
    let ent = g.entities.get(eid)?;
    match &ent.kind {
        Kind::Item { .. } if id == 0 => Some(Slot::Contents { eid }),
        Kind::Utility(UtilityKind::ItemFrame(_)) if id == 0 => Some(Slot::ItemFrame { eid }),
        Kind::Utility(UtilityKind::ArmorStand(_)) => match id {
            98 => Some(Slot::ArmorStandEquip { eid, idx: 0 }),
            99 => Some(Slot::ArmorStandEquip { eid, idx: 1 }),
            100 => Some(Slot::ArmorStandEquip { eid, idx: 2 }),
            101 => Some(Slot::ArmorStandEquip { eid, idx: 3 }),
            102 => Some(Slot::ArmorStandEquip { eid, idx: 4 }),
            103 => Some(Slot::ArmorStandEquip { eid, idx: 5 }),
            _ => None,
        },
        Kind::Mob(_) => {
            let ename = rine_data::get()
                .entities
                .list
                .get(ent.ty as usize)
                .map(|i| i.name.strip_prefix("minecraft:").unwrap_or(&i.name))
                .unwrap_or("");
            let is_mount = matches!(
                ename,
                "horse"
                    | "donkey"
                    | "mule"
                    | "skeleton_horse"
                    | "zombie_horse"
                    | "camel"
                    | "camel_husk"
                    | "llama"
                    | "trader_llama"
                    | "nautilus"
                    | "happy_ghast"
            );
            let has_saddle = is_mount || matches!(ename, "pig" | "strider");
            let has_body_armor = is_mount || ename == "wolf";
            let has_mob_inv = matches!(ename, "villager" | "wandering_trader" | "piglin" | "pillager" | "allay");
            match id {
                98 => Some(Slot::MobEquip { eid, idx: 0 }),
                99 => Some(Slot::MobEquip { eid, idx: 1 }),
                100 => Some(Slot::MobEquip { eid, idx: 2 }),
                101 => Some(Slot::MobEquip { eid, idx: 3 }),
                102 => Some(Slot::MobEquip { eid, idx: 4 }),
                103 => Some(Slot::MobEquip { eid, idx: 5 }),
                105 if has_body_armor => Some(Slot::EntityStore { eid, idx: 1, min_len: 2 }),
                106 if has_saddle => Some(Slot::EntityStore { eid, idx: 0, min_len: 2 }),
                105 | 106 => Some(Slot::Virtual),
                300..=307 if has_mob_inv => Some(Slot::EntityStore { eid, idx: (id - 300) as usize, min_len: 8 }),
                500..=514 if is_mount => Some(Slot::EntityStore { eid, idx: 2 + (id - 500) as usize, min_len: 17 }),
                _ => None,
            }
        }
        _ => None,
    }
}

fn entity_slots(g: &Game, eid: i32, ids: &[i32]) -> Vec<Slot> {
    ids.iter().filter_map(|&i| entity_slot(g, eid, i)).collect()
}

fn get_slot(g: &Game, s: Slot) -> Stack {
    match s {
        Slot::Inv { player, idx, .. } => player_ref(g, player).map(|p| p.inv.slots[idx].clone()).unwrap_or(Stack::EMPTY),
        Slot::Cursor { player } => player_ref(g, player).map(|p| p.inv.cursor.clone()).unwrap_or(Stack::EMPTY),
        Slot::Virtual => Stack::EMPTY,
        Slot::Contents { eid } => match g.entities.slot_of(eid).map(|i| &g.entities.list[i].kind) {
            Some(Kind::Item { stack, .. }) => stack.clone(),
            _ => Stack::EMPTY,
        },
        Slot::MobEquip { eid, idx } => match g.entities.slot_of(eid).map(|i| &g.entities.list[i].kind) {
            Some(Kind::Mob(m)) => m.equip.as_deref().map(|eq| eq.slots[idx].clone()).unwrap_or(Stack::EMPTY),
            _ => Stack::EMPTY,
        },
        Slot::ItemFrame { eid } => match g.entities.slot_of(eid).map(|i| &g.entities.list[i].kind) {
            Some(Kind::Utility(UtilityKind::ItemFrame(f))) => f.item().clone(),
            _ => Stack::EMPTY,
        },
        Slot::ArmorStandEquip { eid, idx } => match g.entities.slot_of(eid).map(|i| &g.entities.list[i].kind) {
            Some(Kind::Utility(UtilityKind::ArmorStand(stand))) => stand.slots[idx].clone(),
            _ => Stack::EMPTY,
        },
        Slot::EnderChest { uuid, idx } => {
            crate::game::containers::ender_items(uuid).get(idx).cloned().unwrap_or(Stack::EMPTY)
        }
        Slot::EntityStore { eid, idx, min_len } => {
            crate::game::containers::entity_store_items(eid, min_len).get(idx).cloned().unwrap_or(Stack::EMPTY)
        }
    }
}

/// `SlotAccess.set`: false when the slot rejects the stack.
fn set_slot(g: &mut Game, s: Slot, v: Stack) -> bool {
    match s {
        Slot::Inv { player, idx, equip } => {
            if let Some(e) = equip {
                if !v.is_empty() && equip_of(&v) != Some(e) {
                    return false;
                }
            }
            let Some(p) = g.player(player) else { return false };
            p.inv.slots[idx] = v;
            if (1..=4).contains(&idx) {
                let result = craft_result(2, &p.inv.slots[1..5]);
                p.inv.slots[0] = result;
            }
            true
        }
        Slot::Cursor { player } => {
            let Some(p) = g.player(player) else { return false };
            p.inv.cursor = v;
            true
        }
        Slot::Virtual => v.is_empty(),
        Slot::Contents { eid } => {
            let Some(i) = g.entities.slot_of(eid) else { return false };
            let e = &mut g.entities.list[i];
            let Kind::Item { stack, .. } = &mut e.kind else { return false };
            let empty = v.is_empty();
            *stack = v.clone();
            if empty {
                // ItemEntity with an empty stack is discarded on its next tick.
                e.removed = true;
            } else {
                // Same metadata entry the spawn path sends (index 8).
                let pkt = out::Meta::new(eid).item(8, &v).finish();
                g.broadcast.push(out::frame(pkt));
            }
            true
        }
        Slot::MobEquip { eid, idx } => {
            let Some(i) = g.entities.slot_of(eid) else { return false };
            let e = &mut g.entities.list[i];
            let Kind::Mob(m) = &mut e.kind else { return false };
            let eq = m.equip.get_or_insert_with(|| Box::new(MobEquip::default()));
            eq.slots[idx] = v;
            eq.dirty_mask |= 1 << idx;
            true
        }
        Slot::ItemFrame { eid } => {
            let Some(i) = g.entities.slot_of(eid) else { return false };
            let e = &mut g.entities.list[i];
            let Kind::Utility(UtilityKind::ItemFrame(f)) = &mut e.kind else { return false };
            f.set_item(v);
            let pkt = out::Meta::new(eid).item(9, f.item()).finish();
            g.broadcast.push(out::frame(pkt));
            true
        }
        Slot::ArmorStandEquip { eid, idx } => {
            let Some(i) = g.entities.slot_of(eid) else { return false };
            let e = &mut g.entities.list[i];
            let Kind::Utility(UtilityKind::ArmorStand(stand)) = &mut e.kind else { return false };
            stand.set_slot(idx, v);
            if let Some(pkt) = stand.take_dirty_equipment_frame(eid) {
                g.entities.extra.push((eid, pkt));
            }
            true
        }
        Slot::EnderChest { uuid, idx } => {
            let mut items = crate::game::containers::ender_items(uuid);
            if items.len() < 27 {
                items.resize(27, Stack::EMPTY);
            }
            if idx >= items.len() {
                return false;
            }
            items[idx] = v;
            crate::game::containers::set_ender(uuid, items);
            true
        }
        Slot::EntityStore { eid, idx, min_len } => {
            let mut items = crate::game::containers::entity_store_items(eid, min_len);
            if items.len() <= idx {
                items.resize(idx + 1, Stack::EMPTY);
            }
            items[idx] = v;
            crate::game::containers::set_entity_store_items(eid, items);
            true
        }
    }
}

/// Send the inventory to a player and refresh the held item for others.
fn sync_player(g: &mut Game, slot: usize) {
    if let Some(p) = g.player(slot) {
        let f = p.inventory_packet();
        p.send(f);
    }
    track::equipment_changed(g, slot);
}

fn sync_entity(g: &mut Game, eid: i32) {
    if let Some(&p) = g.by_eid.get(&eid) {
        sync_player(g, p);
    }
}

/// `SlotRanges` names as `(name, slot ids)`, parsed by the rine-command grammar.
struct SlotName {
    name: String,
    ids: Vec<i32>,
}

fn slot_arg(x: &Ctx, n: &str) -> CmdResult<SlotName> {
    let raw = match x.arg(n) {
        Arg::IdOrInline(IdOrInline::Id(s)) => s.clone(),
        Arg::IdOrInline(IdOrInline::Inline(t)) => {
            if let Some(s) = t.get("slots").and_then(|v| v.as_str()) {
                s.to_string()
            } else {
                return Err(CmdError::tr("slot.unknown", vec![lit("inline")]));
            }
        }
        _ => return Err(CmdError::tr("slot.unknown", vec![lit("")])),
    };
    let name = raw.strip_prefix("minecraft:").unwrap_or(&raw).to_string();
    if let Some(ids) = misc::slot_range_ids(&name) {
        return Ok(SlotName { name, ids: ids.to_vec() });
    }
    // Fall back to datapack-defined `slot_source` referencing a slot_range.
    if let Some(tag) = x.g.cs.datapack.slot_source(&raw) {
        if let Some(s) = tag.get("slots").and_then(|v| v.as_str()) {
            if let Some(ids) = misc::slot_range_ids(s) {
                return Ok(SlotName { name: s.to_string(), ids: ids.to_vec() });
            }
        }
    }
    Err(CmdError::tr("slot.unknown", vec![lit(&name)]))
}

fn no_such_slot_target(slot: &SlotName) -> CmdError {
    CmdError::tr("commands.item.target.no_such_slot", vec![lit(&slot.name)])
}

// ---------------------------------------------------------------------------
// Block containers (`BlockItemAccessor.getContainer`)
// ---------------------------------------------------------------------------

/// Slot count of block entities that implement `Container`; `None` otherwise.
fn container_size(block: &str) -> Option<usize> {
    let name = block.strip_prefix("minecraft:").unwrap_or(block);
    Some(match name {
        "chest" | "trapped_chest" | "barrel" => 27,
        "furnace" | "blast_furnace" | "smoker" => 3,
        "hopper" | "brewing_stand" => 5,
        "dispenser" | "dropper" | "crafter" => 9,
        "campfire" | "soul_campfire" => 4,
        "chiseled_bookshelf" => 6,
        "decorated_pot" | "jukebox" | "lectern" => 1,
        s if s.ends_with("shulker_box") => 27,
        _ => return None,
    })
}

fn container_size_at(g: &Game, dim: DimensionId, pos: [i32; 3], key: &'static str) -> CmdResult<usize> {
    let state = g.dim_world(dim).get_block(pos[0], pos[1], pos[2]);
    let name = rine_data::get().blocks.block_of(state).name.as_str();
    container_size(name).ok_or_else(|| CmdError::tr(key, vec![lit(pos[0]), lit(pos[1]), lit(pos[2])]))
}

/// Current slots of the container block at `(dim, pos)` (`size` of them).
fn block_slots(dim: DimensionId, pos: [i32; 3], size: usize) -> Vec<Stack> {
    let mut v = crate::game::containers::block_items_in(dim, rine_protocol::BlockPos::new(pos[0], pos[1], pos[2])).unwrap_or_default();
    v.resize(size, Stack::EMPTY);
    v
}

fn set_block_slots(g: &mut Game, dim: DimensionId, pos: [i32; 3], items: Vec<Stack>) {
    crate::game::containers::set_block_items_in(g, dim, rine_protocol::BlockPos::new(pos[0], pos[1], pos[2]), items);
}


// ---------------------------------------------------------------------------
// Item stacks and display
// ---------------------------------------------------------------------------

/// `ItemStack.getDisplayName`: name in square brackets with the item hover.
/// Rarity is not modelled, so every item uses the common colour.
fn item_display(s: &Stack) -> Text {
    let name = rine_data::get().items.get(s.item).map(|i| i.name.as_str()).unwrap_or("minecraft:air");
    // `ItemStack.getDisplayName`: the hover name inside an empty component
    let inner = Text::empty().push(Text::key(feedback::item_description_id(name)));
    let t = Text::tr("chat.square_brackets", vec![inner]);
    if s.is_empty() {
        t
    } else {
        let comps = crate::components::patch_to_nbt(s.damage, s.patch.as_deref());
        t.color("white").on_hover(hover_item(name, s.count, comps))
    }
}

fn stack_with_comps(name: &str, comps: &[(String, Option<Tag>)], count: i32) -> CmdResult<Stack> {
    let id = items::id(name).ok_or_else(|| CmdError::tr("argument.item.id.invalid", vec![lit(name)]))?;
    let max = max_stack(id);
    if count > max {
        let full = rine_data::get().items.get(id).map(|i| i.name.clone()).unwrap_or_default();
        return Err(CmdError::tr("arguments.item.overstacked", vec![lit(full), lit(max)]));
    }
    let (damage, patch) = crate::components::patch_from_cmd_args(comps)
        .map_err(|bad| CmdError::tr("arguments.item.component.unknown", vec![lit(bad)]))?;
    Ok(Stack::with_patch(id, count, damage, patch))
}

fn with_item(x: &Ctx) -> CmdResult<Stack> {
    let (name, comps) = match x.arg("item") {
        Arg::Item(i) => (i.item.clone(), i.components.clone()),
        _ => return Err(CmdError::key("argument.item.id.invalid")),
    };
    stack_with_comps(&name, &comps, x.int_or("count", 1))
}

// ---------------------------------------------------------------------------
// Item modifiers (all 42 Vanilla `LootItemFunction`s + 20 `LootItemCondition`s)
// ---------------------------------------------------------------------------

fn stack_enchant_level(s: &Stack, short_name: &str) -> i32 {
    let Some(Tag::Compound(entries)) = s.component_nbt(components::ids().enchantments) else {
        return 0;
    };
    for (k, v) in entries {
        if k.strip_prefix("minecraft:").unwrap_or(k) == short_name {
            return v.as_int().unwrap_or(0).max(0);
        }
    }
    0
}

fn rng_seed(g: &Game) -> u64 {
    g.cs.random.next_world_u32(g.world_seed, g.tick) as u64 ^ g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

fn rnd(rng: &mut u64) -> f64 {
    *rng = rng.wrapping_add(1);
    entity::rand_f64(*rng)
}

fn compile_modifier_tag(t: &Tag) -> CompiledFunction {
    let j = select::tag_to_json(t);
    if let Some(arr) = j.as_array() {
        CompiledFunction {
            conds: Vec::new(),
            op: CompiledOp::Sequence(arr.iter().map(CompiledFunction::parse).collect()),
        }
    } else {
        CompiledFunction::parse(&j)
    }
}

fn modifier_arg(x: &Ctx) -> CmdResult<CompiledFunction> {
    match x.arg("modifier") {
        Arg::IdOrInline(IdOrInline::Inline(t)) => Ok(compile_modifier_tag(t)),
        Arg::IdOrInline(IdOrInline::Id(id)) => x
            .g
            .cs
            .datapack
            .item_modifier(id)
            .cloned()
            .ok_or_else(|| CmdError::tr("argument.resource_or_id.no_such_element", vec![lit(id), lit("minecraft:item_modifier")])),
        _ => Err(CmdError::key("command.failed")),
    }
}

/// Owned backing storage for building a full `LootEvalCtx` from live `Game` state.
struct EvalBacking {
    tool: Option<components::ItemTemplate>,
    block_state: Option<u16>,
    block_entity_nbt: Option<Tag>,
    biome: Option<&'static str>,
    dim_key: &'static str,
    bp: [i32; 3],
    entity_name: Option<String>,
    entity_custom_name: Option<Tag>,
    entity_on_fire: bool,
    entity_is_baby: bool,
    player_profile: Option<(String, [i32; 4])>,
    score_pairs: Vec<(String, i32)>,
    luck: f32,
    killed_by_player: bool,
    attacker_looting: i32,
}

impl EvalBacking {
    fn from_game(g: &Game, dim: DimensionId, pos: [f64; 3], eid: Option<i32>, tool_override: Option<&Stack>) -> Self {
        let bp = [pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32];
        let w = g.dim_world(dim);
        let cp = rine_world::ChunkPos::of_block(bp[0], bp[2]);
        let block_state = w.chunks.get(&cp).map(|s| s.chunk.get(bp[0] & 15, bp[1], bp[2] & 15));
        let biome = w.chunks.get(&cp).and_then(|s| {
            let bid = s.chunk.biome_at(bp[0] & 15, bp[1], bp[2] & 15);
            rine_data::get().registries.synced("minecraft:worldgen/biome").name(u32::from(bid))
        });
        let block_entity_nbt = super::data::block_entity_nbt_in(g, dim, bp);
        let mut tool = tool_override.filter(|s| !s.is_empty()).map(loot::stack_to_template);
        let mut entity_name = None;
        let mut entity_custom_name = None;
        let mut entity_on_fire = false;
        let mut entity_is_baby = false;
        let mut player_profile = None;
        let mut score_pairs = Vec::new();
        let mut luck = 0.0f32;
        if let Some(id) = eid {
            let holder = select::scoreboard_name(g, id);
            for obj in g.cs.scoreboard.objective_names() {
                if let Some(v) = super::super::scoreboard::score(g, &holder, obj) {
                    score_pairs.push((obj.to_string(), v));
                }
            }
            if let Some(&slot) = g.by_eid.get(&id) {
                if let Some(p) = g.players.get(slot).and_then(|p| p.as_ref()) {
                    entity_name = Some("minecraft:player".to_string());
                    entity_on_fire = p.fire_ticks > 0;
                    if tool.is_none() {
                        let held = p.inv.hotbar(p.held);
                        if !held.is_empty() {
                            tool = Some(loot::stack_to_template(&held));
                        }
                    }
                    let b = p.uuid.as_u128();
                    player_profile = Some((p.name.clone(), [(b >> 96) as i32, (b >> 64) as i32, (b >> 32) as i32, b as i32]));
                }
            } else if let Some(e) = g.entities.get(id).filter(|e| !e.removed) {
                entity_name = rine_data::get().entities.list.get(e.ty as usize).map(|info| format!("minecraft:{}", info.name));
                if let Some(meta) = g.ent_meta.get(&id) {
                    entity_on_fire = meta.fire > 0;
                    entity_custom_name = meta.custom_name.as_ref().map(Text::to_nbt);
                }
                if let Kind::Mob(m) = &e.kind {
                    entity_is_baby = m.baby_age < 0;
                    if tool.is_none() {
                        if let Some(eq) = m.equip.as_deref() {
                            if !eq.slots[0].is_empty() {
                                tool = Some(loot::stack_to_template(&eq.slots[0]));
                            }
                        }
                    }
                }
            }
        }
        // Extract Luck of the Sea enchantment level for fishing luck.
        if let Some(t) = tool_override {
            let lots = stack_enchant_level(t, "luck_of_the_sea");
            if lots > 0 {
                luck += lots as f32;
            }
        }
        Self {
            tool,
            block_state,
            block_entity_nbt,
            biome,
            dim_key: dim.key(),
            bp,
            entity_name,
            entity_custom_name,
            entity_on_fire,
            entity_is_baby,
            player_profile,
            score_pairs,
            luck,
            killed_by_player: false,
            attacker_looting: 0,
        }
    }

    fn as_ctx<'a>(&'a self, g: &'a Game, score_refs: &'a [(&'a str, i32)]) -> LootEvalCtx<'a> {
        LootEvalCtx {
            tool: self.tool.as_ref(),
            block_state: self.block_state,
            block_entity_nbt: self.block_entity_nbt.as_ref(),
            luck: self.luck,
            killed_by_player: self.killed_by_player,
            attacker_looting: self.attacker_looting,
            time_of_day: g.day_time,
            is_raining: g.cs.world.weather.is_raining(),
            is_thundering: g.cs.world.weather.is_thundering(),
            biome: self.biome,
            dimension: Some(self.dim_key),
            pos: Some(self.bp),
            entity_scores: score_refs,
            entity_name: self.entity_name.as_deref(),
            entity_custom_name: self.entity_custom_name.as_ref(),
            entity_on_fire: self.entity_on_fire,
            entity_is_baby: self.entity_is_baby,
            player_profile: self.player_profile.as_ref().map(|(n, u)| (n.as_str(), *u)),
            ..Default::default()
        }
    }
}

/// `applyModifier`: run all 42 `LootItemFunction`s with live `LootEvalCtx`, then `limitSize(maxStackSize)`.
fn apply_modifier(g: &Game, dim: DimensionId, pos: [f64; 3], eid: Option<i32>, f: &CompiledFunction, mut s: Stack, rng: &mut u64) -> Stack {
    if s.is_empty() {
        return s;
    }
    let backing = EvalBacking::from_game(g, dim, pos, eid, None);
    let score_refs: Vec<(&str, i32)> = backing.score_pairs.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let ctx = backing.as_ctx(g, &score_refs);
    if !loot::apply_loot_function_to_stack(f, &mut s, &ctx, rng) {
        return Stack::EMPTY;
    }
    let max = max_stack(s.item);
    if s.count > max {
        s.with_count(max)
    } else {
        s
    }
}

// ---------------------------------------------------------------------------
// /item
// ---------------------------------------------------------------------------

enum Target {
    Entities(Vec<i32>),
    Block([i32; 3]),
}

fn resolve_target(x: &mut Ctx, kind: &str, name: &str) -> CmdResult<Target> {
    if kind == "entity" {
        Ok(Target::Entities(x.entities(name)?))
    } else {
        Ok(Target::Block(x.block_pos(name)?))
    }
}

fn item_cmd(x: &mut Ctx) -> CmdResult<i32> {
    let w: Vec<&'static str> = x.path().split(' ').collect();
    let kind = w[2];
    match w[1] {
        "modify" => item_modify(x, kind),
        verb => {
            let from = if w.get(5) == Some(&"from") { Some(w[6]) } else { None };
            item_set(x, verb, kind, from)
        }
    }
}

/// `ItemCommands.setItems`: replace, fill and override.
fn item_set(x: &mut Ctx, verb: &str, kind: &str, from: Option<&str>) -> CmdResult<i32> {
    let slot = slot_arg(x, "slots")?;
    let target = resolve_target(x, kind, "target")?;
    let (items, known) = match from {
        Some(sk) => (source_items(x, sk)?, None),
        None => {
            let s = with_item(x)?;
            (vec![s.clone()], Some(s))
        }
    };
    let mode = match verb {
        "fill" => Mode::Cycle,
        "override" => Mode::OrEmpty,
        _ => Mode::Of,
    };
    let mut prov = Provider { items, pos: 0, mode };
    let mut selected = 0usize;
    let mut tr: Tracker<i32> = Tracker::new();

    match target {
        Target::Entities(eids) => {
            for eid in eids {
                let slots = entity_slots(x.g, eid, &slot.ids);
                prov.restart();
                let mut count = 0;
                for s in slots {
                    if !prov.has_next() {
                        break;
                    }
                    selected += 1;
                    if set_slot(x.g, s, prov.next()) {
                        count += 1;
                    }
                }
                tr.track(eid, count);
                if count > 0 {
                    sync_entity(x.g, eid);
                }
            }
        }
        Target::Block(pos) => {
            // `BlockItemAccessor`: the slots of the block's container
            let dim = x.src.dim_id();
            let size = container_size_at(x.g, dim, pos, NOT_CONTAINER_TARGET)?;
            let mut items = block_slots(dim, pos, size);
            prov.restart();
            let mut count = 0;
            for &id in &slot.ids {
                if id < 0 || id as usize >= size {
                    continue;
                }
                if !prov.has_next() {
                    break;
                }
                selected += 1;
                items[id as usize] = prov.next();
                count += 1;
            }
            if selected == 0 {
                return Err(no_such_slot_target(&slot));
            }
            if count == 0 {
                return Err(match &known {
                    Some(s) => CmdError::tr("commands.item.target.failed.known_item", vec![item_display(s)]),
                    None => CmdError::key("commands.item.target.failed"),
                });
            }
            set_block_slots(x.g, dim, pos, items);
            let text = match &known {
                Some(s) => Text::tr("commands.item.block.replace.success.known_item", vec![lit(count), lit(pos[0]), lit(pos[1]), lit(pos[2]), item_display(s)]),
                None => Text::tr("commands.item.block.replace.success", vec![lit(count), lit(pos[0]), lit(pos[1]), lit(pos[2])]),
            };
            x.success(text, true);
            return Ok(count);
        }
    }

    if selected == 0 {
        return Err(no_such_slot_target(&slot));
    }
    let total = tr.total;
    let nonzero = tr.nonzero;
    if nonzero == 0 {
        return Err(match &known {
            Some(s) => CmdError::tr("commands.item.target.failed.known_item", vec![item_display(s)]),
            None => CmdError::key("commands.item.target.failed"),
        });
    }
    let name_of = |x: &Ctx| tr.only.map(|e| x.name_of(e));
    let text = match (&known, nonzero) {
        (Some(s), 1) => Text::tr(
            "commands.item.entity.replace.success.single.known_item",
            vec![lit(total), name_of(x).unwrap_or_else(|| Text::plain("")), item_display(s)],
        ),
        (Some(s), _) => Text::tr("commands.item.entity.replace.success.multiple.known_item", vec![lit(nonzero), item_display(s)]),
        (None, 1) => Text::tr("commands.item.entity.replace.success.single", vec![lit(total), name_of(x).unwrap_or_else(|| Text::plain(""))]),
        (None, _) => Text::tr("commands.item.entity.replace.success.multiple", vec![lit(nonzero)]),
    };
    x.success(text, true);
    Ok(total)
}

/// `ItemCommands.getItems`: copies of the `sourceSlots` source range/slot-source, with optional modifier.
fn source_items(x: &mut Ctx, kind: &str) -> CmdResult<Vec<Stack>> {
    let slot_name = match x.arg("sourceSlots") {
        Arg::IdOrInline(IdOrInline::Id(raw)) => Some(raw.strip_prefix("minecraft:").unwrap_or(raw).to_string()),
        _ => None,
    };
    let mut items = eval_slot_source_arg(x, kind, "sourceSlots")?;
    if x.has("modifier") {
        let m = modifier_arg(x)?;
        let mut rng = rng_seed(x.g);
        let dim = x.src.dim_id();
        let pos = x.src.pos;
        let eid = x.src.entity;
        items = items.into_iter().map(|s| apply_modifier(x.g, dim, pos, eid, &m, s, &mut rng)).collect();
    }
    if items.is_empty() {
        return Err(match slot_name {
            Some(n) => CmdError::tr("commands.item.source.no_such_slot", vec![lit(&n)]),
            None => CmdError::key("commands.item.source.no_such_slot.unnamed"),
        });
    }
    Ok(items)
}

/// `ItemCommands.modifyItems`.
fn item_modify(x: &mut Ctx, kind: &str) -> CmdResult<i32> {
    let slot = slot_arg(x, "slots")?;
    let target = resolve_target(x, kind, "target")?;
    let m = modifier_arg(x)?;
    let mut rng = rng_seed(x.g);
    let mut selected = 0usize;
    let mut tr: Tracker<i32> = Tracker::new();

    match target {
        Target::Entities(eids) => {
            let dim = x.src.dim_id();
            for eid in eids {
                let pos = select::entity_pos(x.g, eid).unwrap_or(x.src.pos);
                let mut updated = 0;
                for s in entity_slots(x.g, eid, &slot.ids) {
                    let cur = get_slot(x.g, s);
                    if cur.is_empty() {
                        continue;
                    }
                    selected += 1;
                    let new = apply_modifier(x.g, dim, pos, Some(eid), &m, cur, &mut rng);
                    if set_slot(x.g, s, new) {
                        updated += 1;
                    }
                }
                tr.track(eid, updated);
                if updated > 0 {
                    sync_entity(x.g, eid);
                }
            }
        }
        Target::Block(pos) => {
            let dim = x.src.dim_id();
            let size = container_size_at(x.g, dim, pos, NOT_CONTAINER_TARGET)?;
            let mut items = block_slots(dim, pos, size);
            let fpos = [pos[0] as f64 + 0.5, pos[1] as f64 + 0.5, pos[2] as f64 + 0.5];
            let mut updated = 0;
            for &id in &slot.ids {
                if id < 0 || id as usize >= size || items[id as usize].is_empty() {
                    continue;
                }
                selected += 1;
                let new = apply_modifier(x.g, dim, fpos, x.src.entity, &m, items[id as usize].clone(), &mut rng);
                if new != items[id as usize] {
                    updated += 1;
                }
                items[id as usize] = new;
            }
            if selected == 0 {
                return Err(no_such_slot_target(&slot));
            }
            if updated == 0 {
                return Err(CmdError::key("commands.item.target.failed"));
            }
            set_block_slots(x.g, dim, pos, items);
            x.success(Text::tr("commands.item.block.modify.success", vec![lit(updated), lit(pos[0]), lit(pos[1]), lit(pos[2])]), true);
            return Ok(updated);
        }
    }

    if selected == 0 {
        return Err(no_such_slot_target(&slot));
    }
    let total = tr.total;
    let nonzero = tr.nonzero;
    if nonzero == 0 {
        return Err(CmdError::key("commands.item.target.failed"));
    }
    let text = match (nonzero, tr.only) {
        (1, Some(e)) => Text::tr("commands.item.entity.modify.success.single", vec![lit(total), x.name_of(e)]),
        _ => Text::tr("commands.item.entity.modify.success.multiple", vec![lit(nonzero)]),
    };
    x.success(text, true);
    Ok(total)
}

// ---------------------------------------------------------------------------
// /loot
// ---------------------------------------------------------------------------

fn loot_cmd(x: &mut Ctx) -> CmdResult<i32> {
    let w: Vec<&'static str> = x.path().split(' ').collect();
    // Index of the source keyword (loot | kill | mine | fish).
    let at = if w[1] == "replace" {
        if x.has("count") {
            6
        } else {
            5
        }
    } else {
        3
    };
    let (drops, table) = loot_source(x, &w, at)?;
    let tr = loot_output(x, &w, &drops)?;
    let total = tr.total;
    let nonzero = tr.nonzero as i32;
    let text = match (tr.only, table) {
        (Some(d), Some(t)) => Text::tr("commands.drop.success.single_with_table", vec![lit(d.count), item_display(&d), lit(t)]),
        (Some(d), None) => Text::tr("commands.drop.success.single", vec![lit(d.count), item_display(&d)]),
        (None, Some(t)) => Text::tr("commands.drop.success.multiple_with_table", vec![lit(nonzero), lit(t)]),
        (None, None) => Text::tr("commands.drop.success.multiple", vec![lit(nonzero)]),
    };
    x.success(text, false);
    Ok(total)
}

/// Drops and the loot table id they come from (`None`: no table in messages).
fn loot_source(x: &mut Ctx, w: &[&str], at: usize) -> CmdResult<(Vec<Stack>, Option<String>)> {
    let dim = x.src.dim_id();
    match w[at] {
        "kill" => {
            let eid = x.entity("target")?;
            if x.g.by_eid.contains_key(&eid) {
                return Ok((Vec::new(), Some("minecraft:entities/player".to_string())));
            }
            let ty = feedback::entity_type_id(x.g, eid);
            let short = ty.strip_prefix("minecraft:").unwrap_or(ty);
            let table_id = format!("minecraft:entities/{short}");
            let Some(table) = lookup_loot_table(x.g, &table_id) else {
                return Err(CmdError::tr("commands.drop.no_loot_table.entity", vec![x.name_of(eid)]));
            };
            let pos = select::entity_pos(x.g, eid).unwrap_or(x.src.pos);
            let mut backing = EvalBacking::from_game(x.g, dim, pos, Some(eid), None);
            backing.killed_by_player = x.src.entity.is_some_and(|e| x.g.by_eid.contains_key(&e));
            if let Some(src_eid) = x.src.entity {
                if let Some(&pslot) = x.g.by_eid.get(&src_eid) {
                    if let Some(p) = player_ref(x.g, pslot) {
                        backing.attacker_looting = stack_enchant_level(&p.inv.hotbar(p.held), "looting");
                    }
                }
            }
            let score_refs: Vec<(&str, i32)> = backing.score_pairs.iter().map(|(k, v)| (k.as_str(), *v)).collect();
            let ctx = backing.as_ctx(x.g, &score_refs);
            let mut rng = rng_seed(x.g);
            let drops = loot::roll_compiled_table(table, &ctx, &mut rng, &|id| lookup_loot_table(x.g, id));
            Ok((drops, Some(table_id)))
        }
        "mine" => {
            let pos = x.block_pos("pos")?;
            let tool = tool_arg(x, w, at + 1)?;
            mine(x.g, dim, pos, &tool)
        }
        "fish" => {
            let pos = x.block_pos("pos")?;
            let tool = tool_arg(x, w, at + 2)?;
            let fpos = [pos[0] as f64 + 0.5, pos[1] as f64 + 0.5, pos[2] as f64 + 0.5];
            roll_table_arg(x, dim, fpos, Some(&tool))
        }
        _ => roll_table_arg(x, dim, x.src.pos, None),
    }
}

fn roll_table_arg(x: &Ctx, dim: DimensionId, pos: [f64; 3], tool: Option<&Stack>) -> CmdResult<(Vec<Stack>, Option<String>)> {
    let mut rng = rng_seed(x.g);
    let backing = EvalBacking::from_game(x.g, dim, pos, x.src.entity, tool);
    let score_refs: Vec<(&str, i32)> = backing.score_pairs.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let ctx = backing.as_ctx(x.g, &score_refs);
    match x.arg("loot_table") {
        Arg::IdOrInline(IdOrInline::Id(id)) => {
            let drops = match lookup_loot_table(x.g, id) {
                Some(table) => loot::roll_compiled_table(table, &ctx, &mut rng, &|sub| lookup_loot_table(x.g, sub)),
                None => Vec::new(),
            };
            Ok((drops, Some(id.clone())))
        }
        Arg::IdOrInline(IdOrInline::Inline(tag)) => {
            let json = select::tag_to_json(tag);
            let table = CompiledTable::parse(&json);
            let drops = loot::roll_compiled_table(&table, &ctx, &mut rng, &|sub| lookup_loot_table(x.g, sub));
            Ok((drops, None))
        }
        _ => Err(CmdError::key("command.failed")),
    }
}

/// The tool argument, or the hand named by a literal after `pos` (`pos_i`).
fn tool_arg(x: &mut Ctx, w: &[&str], pos_i: usize) -> CmdResult<Stack> {
    if x.has("tool") {
        let (name, comps) = match x.arg("tool") {
            Arg::Item(i) => (i.item.clone(), i.components.clone()),
            _ => return Err(CmdError::key("argument.item.id.invalid")),
        };
        return stack_with_comps(&name, &comps, 1);
    }
    match w.get(pos_i + 1).copied() {
        Some("mainhand") => hand(x, false),
        Some("offhand") => hand(x, true),
        _ => Ok(Stack::EMPTY),
    }
}

/// `getSourceHandItem`.
fn hand(x: &mut Ctx, offhand: bool) -> CmdResult<Stack> {
    let eid = x.source_entity()?;
    if let Some(&p) = x.g.by_eid.get(&eid) {
        if let Some(pl) = player_ref(x.g, p) {
            return Ok(if offhand { pl.inv.slots[45].clone() } else { pl.inv.hotbar(pl.held) });
        }
    }
    Err(CmdError::tr("commands.drop.no_held_items", vec![x.name_of(eid)]))
}

/// `LootCommand.dropBlockLoot`: runs the block's datapack override or built-in loot table with `tool`.
fn mine(g: &Game, dim: DimensionId, pos: [i32; 3], tool: &Stack) -> CmdResult<(Vec<Stack>, Option<String>)> {
    let state = g.dim_world(dim).get_block(pos[0], pos[1], pos[2]);
    let name = rine_data::get().blocks.block_of(state).name.clone();
    let short = name.strip_prefix("minecraft:").unwrap_or(&name).to_string();
    let table_id = format!("minecraft:blocks/{short}");
    if let Some(dp_table) = g.cs.datapack.loot_table(&table_id) {
        let fpos = [pos[0] as f64 + 0.5, pos[1] as f64 + 0.5, pos[2] as f64 + 0.5];
        let backing = EvalBacking::from_game(g, dim, fpos, None, Some(tool));
        let score_refs: Vec<(&str, i32)> = backing.score_pairs.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        let ctx = backing.as_ctx(g, &score_refs);
        let mut rng = rng_seed(g);
        let drops = loot::roll_compiled_table(dp_table, &ctx, &mut rng, &|id| lookup_loot_table(g, id));
        return Ok((drops, Some(table_id)));
    }
    if !builtin_loot_tables().contains_key(&table_id) {
        return Err(CmdError::tr("commands.drop.no_loot_table.block", vec![Text::key(format!("block.minecraft.{short}"))]));
    }
    let drops = loot::block_drops_with_stack(state, tool);
    Ok((drops, Some(table_id)))
}

/// `LootCommand` output consumers (replace, insert, give, spawn).
fn loot_output(x: &mut Ctx, w: &[&str], drops: &[Stack]) -> CmdResult<Tracker<Stack>> {
    let mut tr: Tracker<Stack> = Tracker::new();
    match (w[1], w[2]) {
        ("replace", "entity") => replace_entity(x, drops, &mut tr)?,
        ("replace", _) => replace_block(x, drops, &mut tr)?,
        ("insert", _) => insert_block(x, drops, &mut tr)?,
        ("give", _) => give_players(x, drops, &mut tr)?,
        _ => spawn_drops(x, drops, &mut tr),
    }
    Ok(tr)
}

fn slot_int(x: &Ctx, n: &str) -> i32 {
    match x.arg(n) {
        Arg::Slot(s) => *s,
        Arg::Int(i) => *i,
        _ => 0,
    }
}

/// `LootCommand.entityReplace` / `setSlots`.
fn replace_entity(x: &mut Ctx, drops: &[Stack], tr: &mut Tracker<Stack>) -> CmdResult<()> {
    let eids = x.entities("entities")?;
    let start = slot_int(x, "slot");
    let count = if x.has("count") { x.int("count") } else { drops.len() as i32 };
    for eid in eids {
        for i in 0..count {
            let item = drops.get(i as usize).cloned().unwrap_or(Stack::EMPTY);
            if let Some(s) = entity_slot(x.g, eid, start + i) {
                if set_slot(x.g, s, item.clone()) {
                    tr.track(item, 1);
                }
            }
        }
        sync_entity(x.g, eid);
    }
    Ok(())
}

/// `LootCommand.blockReplace`: writes `drops` directly into container slots starting at `slot`.
fn replace_block(x: &mut Ctx, drops: &[Stack], tr: &mut Tracker<Stack>) -> CmdResult<()> {
    let dim = x.src.dim_id();
    let pos = x.block_pos("targetPos")?;
    let start = slot_int(x, "slot");
    let count = if x.has("count") { x.int("count") } else { drops.len() as i32 };
    let size = container_size_at(x.g, dim, pos, NOT_CONTAINER_TARGET)?;
    if start < 0 || start as usize >= size {
        return Err(CmdError::tr("commands.item.target.no_such_slot", vec![lit(start)]));
    }
    let mut items = block_slots(dim, pos, size);
    for i in 0..count.max(0) {
        let idx = (start + i) as usize;
        if idx >= size {
            break;
        }
        let item = drops.get(i as usize).cloned().unwrap_or(Stack::EMPTY);
        items[idx] = item.clone();
        tr.track(item, 1);
    }
    set_block_slots(x.g, dim, pos, items);
    Ok(())
}

/// `LootCommand.blockDistribute`: merges drops into matching partial stacks, then empty slots.
fn insert_block(x: &mut Ctx, drops: &[Stack], tr: &mut Tracker<Stack>) -> CmdResult<()> {
    let dim = x.src.dim_id();
    let pos = x.block_pos("targetPos")?;
    let size = container_size_at(x.g, dim, pos, NOT_CONTAINER_TARGET)?;
    let mut items = block_slots(dim, pos, size);
    let mut changed = false;
    for orig in drops {
        if orig.is_empty() {
            continue;
        }
        let mut rem = orig.clone();
        let max = max_stack(rem.item);
        // Pass 1: merge into existing identical partial stacks.
        for slot in &mut items {
            if rem.is_empty() {
                break;
            }
            if !slot.is_empty() && slot.same_kind(&rem) && slot.count < max {
                let take = (max - slot.count).min(rem.count);
                slot.count += take;
                rem.count -= take;
                changed = true;
            }
        }
        // Pass 2: place remainder into empty slots.
        for slot in &mut items {
            if rem.is_empty() {
                break;
            }
            if slot.is_empty() {
                let take = max.min(rem.count);
                *slot = rem.with_count(take);
                rem.count -= take;
                changed = true;
            }
        }
        let placed = orig.count - rem.count;
        if placed > 0 {
            tr.track(orig.with_count(placed), 1);
        }
    }
    if changed {
        set_block_slots(x.g, dim, pos, items);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Execute `if|unless items` & `if|unless slots` (`ExecuteCommand.countItems` / `countSlots`, `SlotSources`)
// ---------------------------------------------------------------------------

const MAX_SLOT_SOURCE_DEPTH: usize = 64;

#[derive(Clone, Copy)]
enum SlotProviderRef {
    Entity(i32),
    Block { dim: DimensionId, pos: [i32; 3], size: usize },
}

fn collect_range_stacks(g: &Game, prov: SlotProviderRef, ids: &[i32], out: &mut Vec<Stack>) {
    match prov {
        SlotProviderRef::Entity(eid) => {
            for &id in ids {
                if let Some(s) = entity_slot(g, eid, id) {
                    out.push(get_slot(g, s));
                }
            }
        }
        SlotProviderRef::Block { dim, pos, size } => {
            let all = block_slots(dim, pos, size);
            for &id in ids {
                if id >= 0 && (id as usize) < size {
                    out.push(all[id as usize].clone());
                }
            }
        }
    }
}

/// Evaluates an inline `SlotSource` (`SlotSources`: `empty`, `slot_range`, `group`,
/// `limit_slots`, `filtered`, `contents`) into `out`.
fn eval_slot_source_tag(g: &Game, src_entity: Option<i32>, prov: SlotProviderRef, tag: &Tag, depth: usize, out: &mut Vec<Stack>) {
    if depth >= MAX_SLOT_SOURCE_DEPTH {
        return;
    }
    match tag {
        // `GroupSlotSource.INLINE_CODEC`: bare list of slot sources
        Tag::List(terms) => {
            for term in terms {
                eval_slot_source_tag(g, src_entity, prov, term, depth + 1, out);
            }
        }
        Tag::Compound(_) => {
            let Some(ty) = tag.get("type").and_then(|t| t.as_str()) else {
                return;
            };
            let ty = ty.strip_prefix("minecraft:").unwrap_or(ty);
            match ty {
                "empty" => {}
                "slot_range" => {
                    let Some(range_name) = tag.get("slots").and_then(|t| t.as_str()) else {
                        return;
                    };
                    let Some(ids) = misc::slot_range_ids(range_name) else {
                        return;
                    };
                    let target = match tag.get("source").and_then(|t| t.as_str()) {
                        None | Some("container") => Some(prov),
                        Some("this") => src_entity.map(SlotProviderRef::Entity),
                        _ => None,
                    };
                    if let Some(t) = target {
                        collect_range_stacks(g, t, ids, out);
                    }
                }
                "group" => {
                    if let Some(Tag::List(terms)) = tag.get("terms") {
                        for term in terms {
                            eval_slot_source_tag(g, src_entity, prov, term, depth + 1, out);
                        }
                    }
                }
                "limit_slots" => {
                    let Some(inner) = tag.get("slot_source") else { return };
                    let limit = tag.get("limit").and_then(|t| t.as_long()).unwrap_or(0).max(0) as usize;
                    let start = out.len();
                    eval_slot_source_tag(g, src_entity, prov, inner, depth + 1, out);
                    if out.len() - start > limit {
                        out.truncate(start + limit);
                    }
                }
                "filtered" => {
                    let Some(inner) = tag.get("slot_source") else { return };
                    let Some(filter) = tag.get("item_filter") else { return };
                    let start = out.len();
                    eval_slot_source_tag(g, src_entity, prov, inner, depth + 1, out);
                    let mut keep = start;
                    for i in start..out.len() {
                        if super::items::matches_item_filter_tag_in(g, filter, &out[i]) {
                            if keep != i {
                                out.swap(keep, i);
                            }
                            keep += 1;
                        }
                    }
                    out.truncate(keep);
                }
                "contents" => {
                    let Some(inner) = tag.get("slot_source") else { return };
                    let Some(comp) = tag.get("component").and_then(|t| t.as_str()) else { return };
                    let comp = comp.strip_prefix("minecraft:").unwrap_or(comp);
                    let c = components::ids();
                    let mut parents = Vec::new();
                    eval_slot_source_tag(g, src_entity, prov, inner, depth + 1, &mut parents);
                    for s in &parents {
                        match comp {
                            "container" => {
                                if let Some(items) = s.container_slots_exact() {
                                    out.extend(items);
                                }
                            }
                            "bundle_contents" => {
                                if let Some(items) = s.item_list_stacks(c.bundle_contents) {
                                    out.extend(items);
                                }
                            }
                            "charged_projectiles" => {
                                if let Some(items) = s.item_list_stacks(c.charged_projectiles) {
                                    out.extend(items);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
}

fn eval_slot_source(x: &mut Ctx, kind: &str) -> CmdResult<Vec<Stack>> {
    eval_slot_source_arg(x, kind, "slots")
}

fn eval_slot_source_arg(x: &mut Ctx, kind: &str, arg_name: &str) -> CmdResult<Vec<Stack>> {
    let slot_src = match x.arg(arg_name) {
        Arg::IdOrInline(v) => v.clone(),
        _ => return Ok(Vec::new()),
    };
    let src_entity = x.src.entity;
    let mut out = Vec::new();
    if kind == "entity" {
        let eids = x.entities("source")?;
        match &slot_src {
            IdOrInline::Id(raw) => {
                let name = raw.strip_prefix("minecraft:").unwrap_or(raw);
                if let Some(ids) = misc::slot_range_ids(name) {
                    for eid in eids {
                        collect_range_stacks(x.g, SlotProviderRef::Entity(eid), ids, &mut out);
                    }
                } else if let Some(tag) = x.g.cs.datapack.slot_source(raw).cloned() {
                    for eid in eids {
                        eval_slot_source_tag(x.g, src_entity, SlotProviderRef::Entity(eid), &tag, 0, &mut out);
                    }
                }
            }
            IdOrInline::Inline(tag) => {
                for eid in eids {
                    eval_slot_source_tag(x.g, src_entity, SlotProviderRef::Entity(eid), tag, 0, &mut out);
                }
            }
        }
    } else {
        let dim = x.src.dim_id();
        let pos = x.block_pos("source")?;
        let size = container_size_at(x.g, dim, pos, NOT_CONTAINER_SOURCE)?;
        let prov = SlotProviderRef::Block { dim, pos, size };
        match &slot_src {
            IdOrInline::Id(raw) => {
                let name = raw.strip_prefix("minecraft:").unwrap_or(raw);
                if let Some(ids) = misc::slot_range_ids(name) {
                    collect_range_stacks(x.g, prov, ids, &mut out);
                } else if let Some(tag) = x.g.cs.datapack.slot_source(raw).cloned() {
                    eval_slot_source_tag(x.g, src_entity, prov, &tag, 0, &mut out);
                }
            }
            IdOrInline::Inline(tag) => {
                eval_slot_source_tag(x.g, src_entity, prov, tag, 0, &mut out);
            }
        }
    }
    Ok(out)
}

/// `ExecuteCommand.countItems`: sums `ItemStack.getCount()` across matching slots.
pub fn count_items(x: &mut Ctx, kind: &str, pred: &ItemPredicate) -> CmdResult<i32> {
    let stacks = eval_slot_source(x, kind)?;
    let mut total: i32 = 0;
    for s in &stacks {
        if super::items::matches_item_predicate_in(x.g, pred, s) {
            total = total.saturating_add(i32::from(s.count));
        }
    }
    Ok(total)
}

/// `ExecuteCommand.countSlots`: returns `SlotCollection.size()`.
pub fn count_slots(x: &mut Ctx, kind: &str) -> CmdResult<i32> {
    let stacks = eval_slot_source(x, kind)?;
    Ok(stacks.len() as i32)
}

/// `LootCommand.playerGive`: `Inventory.add` counts a drop when any part fits.
fn give_players(x: &mut Ctx, drops: &[Stack], tr: &mut Tracker<Stack>) -> CmdResult<()> {
    let players = x.players("players")?;
    let mut changed: Vec<usize> = Vec::new();
    for d in drops {
        for &p in &players {
            let Some(pl) = x.g.player(p) else { continue };
            let left = pl.inv.add(d.clone());
            if left < d.count {
                tr.track(d.clone(), 1);
                if !changed.contains(&p) {
                    changed.push(p);
                }
            }
        }
    }
    for p in changed {
        sync_player(x.g, p);
    }
    Ok(())
}

/// `LootCommand.dropInWorld`: item entities with the default pickup delay.
fn spawn_drops(x: &mut Ctx, drops: &[Stack], tr: &mut Tracker<Stack>) {
    let dim = x.src.dim_id();
    let pos = x.vec3("targetPos");
    let mut rng = rng_seed(x.g);
    for d in drops {
        let vel = [rnd(&mut rng) * 0.2 - 0.1, 0.2, rnd(&mut rng) * 0.2 - 0.1];
        entity::spawn_item_in(x.g, dim, pos, vel, d.clone(), 10);
        tr.track(d.clone(), 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::cmd::exec;
    use crate::game::cmd::source::Source;
    use crate::game::cmd::Commands;
    use crate::game::entity::ai::misc_ent::{ItemFrameState, UtilityKind};
    use rine_protocol::BlockPos;
    use std::sync::{Arc, Mutex};

    fn test_game(tag: &str) -> (Game, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("rine_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = crate::config::Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            ..crate::config::Config::default()
        };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = Arc::new(crate::net::Shared {
            config: cfg,
            online: std::sync::atomic::AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        (Game::new(shared, new_rx, wake_rx, Arc::new(std::sync::atomic::AtomicBool::new(true))), dir)
    }

    fn run_cmd(g: &mut Game, line: &str) -> CmdResult<i32> {
        let out = Arc::new(Mutex::new(Ok(0)));
        let out2 = out.clone();
        let s = Source::game_loop(g).with_callback(Some(Arc::new(move |_, ok, v| {
            if let Ok(mut guard) = out2.lock() {
                *guard = if ok { Ok(v) } else { Err(CmdError::key("fail")) };
            }
        })));
        let ch = g.cmds.parse(line, 4)?;
        let inp: Arc<str> = Arc::from(line);
        exec::in_context(g, |g| exec::queue_command(g, inp, ch, s, None));
        out.lock().map(|g| g.clone()).unwrap_or_else(|_| Err(CmdError::key("lock")))
    }

    /// Grammar: single slots, wildcard slot ranges (`hotbar.*`, `container.*`),
    /// inline `SlotSource` SNBT, and inline item modifiers all parse at level 4.
    #[test]
    fn item_forms_parse() {
        rine_data::init();
        let mut c = Commands::new();
        let lines = [
            "item replace entity @s hotbar.0 with stone 5",
            "item replace entity @s hotbar.* with stone 5",
            "item replace block 0 64 0 contents with stone",
            "item replace block 0 64 0 container.* with stone",
            "item modify entity @s hotbar.0 {function:\"minecraft:set_count\",count:3}",
            "item modify entity @s hotbar.0 {function:\"set_count\",count:3}",
            "item replace entity @s hotbar.1 from entity @p hotbar.2 {function:\"minecraft:discard\"}",
            "loot give @s loot minecraft:blocks/stone",
            "execute if items entity @s hotbar.* diamond",
            "execute if items block 0 64 0 container.* diamond[count={min:1,max:5}]",
            "execute if slots block 0 64 0 {type:\"minecraft:limit_slots\",slot_source:{type:\"minecraft:slot_range\",slots:\"container.*\"},limit:5}",
        ];
        for l in lines {
            assert!(c.parse(l, 4).is_ok(), "does not parse: {l}");
        }
    }

    #[test]
    fn execute_if_items_and_slots_parity() {
        rine_data::init();
        let (mut g, dir) = test_game("exec_items_slots");
        let data = rine_data::get();
        let chest_st = data.blocks.default_state("minecraft:chest");
        let stone_st = data.blocks.default_state("minecraft:stone");
        let diamond = data.items.by_name("minecraft:diamond").expect("diamond").id;
        let sword = data.items.by_name("minecraft:diamond_sword").expect("diamond_sword").id;
        let bundle = data.items.by_name("minecraft:bundle").expect("bundle").id;
        let stone_item = data.items.by_name("minecraft:stone").expect("stone").id;

        // Ensure chunk (0, 0) is loaded and place a chest at (0, 64, 0) and stone at (1, 64, 0).
        g.world.ensure_chunk(rine_world::ChunkPos::new(0, 0), 0);
        let chest_pos = BlockPos::new(0, 64, 0);
        g.world.set_block(chest_pos, chest_st);
        g.world.set_block(BlockPos::new(1, 64, 0), stone_st);

        let mut damaged_sword = Stack::new(sword, 1);
        damaged_sword.damage = 15;
        let mut custom_stone = Stack::new(stone_item, 3);
        custom_stone.set_component_nbt(components::ids().custom_data, Tag::Compound(vec![("quest".into(), Tag::Byte(1))]));
        let mut filled_bundle = Stack::new(bundle, 1);
        filled_bundle.set_bundle_contents(&[Stack::new(diamond, 2), Stack::new(stone_item, 4)], -1);

        let mut chest_items = vec![Stack::EMPTY; 27];
        chest_items[0] = Stack::new(diamond, 5);
        chest_items[1] = Stack::new(diamond, 2);
        chest_items[2] = damaged_sword;
        chest_items[3] = custom_stone;
        chest_items[4] = filled_bundle;
        crate::game::containers::set_block_items(&mut g, chest_pos, chest_items);

        // 1. Block container: `execute if/unless slots` & `execute if/unless items`
        assert_eq!(run_cmd(&mut g, "execute if slots block 0 64 0 container.*").unwrap(), 27);
        assert_eq!(run_cmd(&mut g, "execute if slots block 0 64 0 container.0").unwrap(), 1);
        assert!(run_cmd(&mut g, "execute if slots block 1 64 0 container.*").is_err());
        assert!(run_cmd(&mut g, "execute unless slots block 1 64 0 container.*").is_err());

        assert_eq!(run_cmd(&mut g, "execute if items block 0 64 0 container.* diamond").unwrap(), 7);
        assert_eq!(run_cmd(&mut g, "execute if items block 0 64 0 container.0 diamond").unwrap(), 5);
        assert!(run_cmd(&mut g, "execute if items block 0 64 0 container.* emerald").is_err());
        assert_eq!(run_cmd(&mut g, "execute unless items block 0 64 0 container.* emerald").unwrap(), 1);
        assert!(run_cmd(&mut g, "execute unless items block 0 64 0 container.* diamond").is_err());

        // 2. ItemPredicate pseudo-component `count` and sub-predicates (`count~`, `damage~`, `custom_data~`)
        assert_eq!(run_cmd(&mut g, "execute if items block 0 64 0 container.* diamond[count=5]").unwrap(), 5);
        assert_eq!(run_cmd(&mut g, "execute if items block 0 64 0 container.* diamond[count={min:1,max:3}]").unwrap(), 2);
        assert_eq!(run_cmd(&mut g, "execute if items block 0 64 0 container.* diamond[count~{min:4}]").unwrap(), 5);
        assert_eq!(run_cmd(&mut g, "execute if items block 0 64 0 container.* diamond_sword[damage~{damage:{min:10,max:20}}]").unwrap(), 1);
        assert!(run_cmd(&mut g, "execute if items block 0 64 0 container.* diamond_sword[damage~{damage:{min:50}}]").is_err());
        assert_eq!(run_cmd(&mut g, "execute if items block 0 64 0 container.* stone[custom_data~{quest:1b}]").unwrap(), 3);
        assert!(run_cmd(&mut g, "execute if items block 0 64 0 container.* stone[custom_data~{quest:2b}]").is_err());

        // 3. Inline `SlotSource` types: `empty`, `limit_slots`, `filtered`, `group`, `contents`
        assert!(run_cmd(&mut g, "execute if slots block 0 64 0 {type:\"minecraft:empty\"}").is_err());
        assert_eq!(run_cmd(&mut g, "execute unless slots block 0 64 0 {type:\"minecraft:empty\"}").unwrap(), 1);
        assert_eq!(
            run_cmd(&mut g, "execute if slots block 0 64 0 {type:\"minecraft:limit_slots\",slot_source:{type:\"minecraft:slot_range\",slots:\"container.*\"},limit:5}").unwrap(),
            5
        );
        assert_eq!(
            run_cmd(&mut g, "execute if slots block 0 64 0 {type:\"minecraft:filtered\",slot_source:{type:\"minecraft:slot_range\",slots:\"container.*\"},item_filter:{items:\"minecraft:diamond\",count:{min:4}}}").unwrap(),
            1
        );
        assert_eq!(
            run_cmd(&mut g, "execute if slots block 0 64 0 [{type:\"minecraft:slot_range\",slots:\"container.0\"},{type:\"minecraft:slot_range\",slots:\"container.1\"}]").unwrap(),
            2
        );
        assert_eq!(
            run_cmd(&mut g, "execute if items block 0 64 0 {type:\"minecraft:contents\",slot_source:{type:\"minecraft:slot_range\",slots:\"container.4\"},component:\"minecraft:bundle_contents\"} diamond").unwrap(),
            2
        );

        // 4. Entity slots: ItemEntity, ItemFrame, Mob equipment, and empty selector error
        assert!(run_cmd(&mut g, "execute if items entity @e[type=cow] weapon.* diamond").is_err());

        entity::spawn_item(&mut g, [0.5, 65.0, 0.5], [0.0; 3], Stack::new(diamond, 4), 0);
        assert_eq!(run_cmd(&mut g, "execute if slots entity @e[type=item] contents").unwrap(), 1);
        assert_eq!(run_cmd(&mut g, "execute if items entity @e[type=item] contents diamond").unwrap(), 4);
        assert!(run_cmd(&mut g, "execute if slots entity @e[type=item] weapon.*").is_err());

        let frame_ty = data.entities.id("item_frame").expect("item_frame") as u16;
        let (frame_st, fpos, _) = ItemFrameState::place(false, [2, 65, 0], 3);
        let frame_eid = g.alloc_eid();
        g.entities.spawn(entity::Ent::new(frame_eid, uuid::Uuid::new_v4(), frame_ty, Kind::Utility(UtilityKind::ItemFrame(Box::new(frame_st))), fpos, [0.0; 3]));
        assert_eq!(run_cmd(&mut g, "execute if slots entity @e[type=item_frame] contents").unwrap(), 1);
        assert_eq!(run_cmd(&mut g, "item replace entity @e[type=item_frame] contents with diamond 8").unwrap(), 1);
        assert_eq!(run_cmd(&mut g, "execute if items entity @e[type=item_frame] contents diamond").unwrap(), 1);

        let zombie_ty = data.entities.id("zombie").expect("zombie") as u16;
        let z_eid = g.alloc_eid();
        let z_mob = Box::new(crate::game::entity::ai::MobState::new(zombie_ty));
        g.entities.spawn(entity::Ent::new(z_eid, uuid::Uuid::new_v4(), zombie_ty, Kind::Mob(z_mob), [3.5, 65.0, 0.5], [0.0; 3]));
        assert_eq!(run_cmd(&mut g, "execute if slots entity @e[type=zombie] weapon.*").unwrap(), 2);
        assert_eq!(run_cmd(&mut g, "execute if slots entity @e[type=zombie] armor.*").unwrap(), 5);
        assert_eq!(run_cmd(&mut g, "item replace entity @e[type=zombie] weapon.mainhand with diamond_sword").unwrap(), 1);
        assert_eq!(run_cmd(&mut g, "execute if items entity @e[type=zombie] weapon.mainhand diamond_sword").unwrap(), 1);

        // 5. Modifier form (`execute if/unless items ... run ...`)
        assert_eq!(run_cmd(&mut g, "execute if items block 0 64 0 container.0 diamond run return 42").unwrap(), 42);
        assert_eq!(run_cmd(&mut g, "execute unless items block 0 64 0 container.0 diamond run return 42").unwrap(), 0);
        assert_eq!(run_cmd(&mut g, "execute unless items block 0 64 0 container.0 emerald run return 42").unwrap(), 42);

        // 6. Full LootItemFunction (set_name, set_count, conditions) + /loot insert/replace block + /compute
        assert_eq!(
            run_cmd(&mut g, "item modify block 0 64 0 container.0 {function:\"minecraft:set_name\",name:\"Renamed\"}").unwrap(),
            1
        );
        let after_name = crate::game::containers::block_items(chest_pos).unwrap();
        assert!(after_name[0].component_nbt(components::ids().custom_name).is_some());

        assert!(run_cmd(&mut g, "loot insert 0 64 0 loot minecraft:chests/simple_dungeon").is_ok());
        assert!(run_cmd(&mut g, "loot replace block 0 64 0 container.10 1 loot {pools:[{rolls:1,entries:[{type:\"minecraft:item\",name:\"minecraft:emerald\"}]}]}").is_ok());
        let after_loot = crate::game::containers::block_items(chest_pos).unwrap();
        let emerald = data.items.by_name("minecraft:emerald").unwrap().id;
        assert_eq!(after_loot[10].item, emerald);

        let comp_u = run_cmd(&mut g, "compute default float {type:\"uniform\",min:1,max:5}").unwrap();
        assert!((1..=5).contains(&comp_u));
        assert_eq!(run_cmd(&mut g, "compute block 0 64 0 integer {type:\"constant\",value:7}").unwrap(), 7);
        assert_eq!(run_cmd(&mut g, "compute entity @e[type=zombie,limit=1] integer {type:\"sum\",summands:[2,3]}").unwrap(), 5);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
