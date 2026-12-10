//! /data (`DataCommands`, `EntityDataAccessor`, `BlockDataAccessor`,
//! `StorageDataAccessor`) and `nbt` text components (`NbtContents`).
//!
//! Executors are attached to every executable `data` path of the tree and
//! tell the branch apart by the literal / argument names of the parsed stage
//! (shared tree nodes make `x.path()` ambiguous).

use crate::game::cmd::source::Source;
use crate::game::cmd::{feedback, lit, select, Commands, Ctx};
use crate::stack::Stack;
use crate::game::Game;
use rine_command::args::misc::IdOrInline;
use rine_command::args::nbt_path::{self, NbtPath};
use rine_command::args::{coords, selector, snbt, Arg};
use rine_command::{CmdError, CmdResult, Context, Reader};
use rine_protocol::buf::{BlockPos, Writer};
use rine_protocol::nbt::Tag;
use rine_protocol::text::{hover_text, Text};
use rine_world::{ChunkPos, DimensionId};

/// `NbtPath.MAX_DEPTH`.
const MAX_DEPTH: usize = 512;

/// `DataAccessor`: an entity, a block entity or a command storage.
#[derive(Clone, Debug)]
pub enum DataTarget {
    Entity(i32),
    Block(DimensionId, [i32; 3]),
    Storage(String),
}

pub fn register(c: &mut Commands) {
    let paths: Vec<&'static str> = c.tree.nodes.iter().filter(|n| n.executable && n.path.split(' ').next() == Some("data")).map(|n| n.path).collect();
    for p in paths {
        c.exec(p, run);
    }
}

fn has_block_entity_in(g: &Game, dim: DimensionId, pos: [i32; 3]) -> bool {
    let Some(slot) = g.dim_world(dim).chunks.get(&ChunkPos::new(pos[0] >> 4, pos[2] >> 4)) else { return false };
    let (lx, lz) = ((pos[0] & 15) as u8, (pos[2] & 15) as u8);
    slot.chunk.block_entities.iter().any(|b| b.x == lx && b.z == lz && b.y as i32 == pos[1])
}

/// `DataProvider.access(context)` for `kind` = "entity" | "block" |
/// "storage" and the argument `arg` (entity selector, block pos or id).
pub fn target(x: &mut Ctx, kind: &str, arg: &str) -> CmdResult<DataTarget> {
    match kind {
        "entity" => Ok(DataTarget::Entity(x.entity(arg)?)),
        "block" => {
            let dim = x.src.dim_id();
            let p = x.block_pos(arg)?;
            if !has_block_entity_in(x.g, dim, p) {
                return Err(CmdError::key("commands.data.block.invalid"));
            }
            Ok(DataTarget::Block(dim, p))
        }
        _ => Ok(DataTarget::Storage(x.id(arg)?.to_string())),
    }
}

/// Borrows `DataAccessor.getData()` without cloning storage compounds.
pub fn with_data<R>(g: &Game, t: &DataTarget, f: impl FnOnce(&Tag) -> R) -> R {
    static EMPTY: Tag = Tag::Compound(Vec::new());
    match t {
        DataTarget::Entity(e) => f(&entity_nbt(g, *e)),
        DataTarget::Block(dim, p) => {
            let tag = block_entity_nbt_in(g, *dim, *p).unwrap_or_else(Tag::compound);
            f(&tag)
        }
        DataTarget::Storage(id) => f(g.cs.storage.get(id).unwrap_or(&EMPTY)),
    }
}

/// `DataAccessor.getData()`.
pub fn get_data(g: &Game, t: &DataTarget) -> CmdResult<Tag> {
    Ok(match t {
        DataTarget::Entity(e) => entity_nbt(g, *e),
        DataTarget::Block(dim, p) => block_entity_nbt_in(g, *dim, *p).unwrap_or_else(Tag::compound),
        DataTarget::Storage(id) => g.cs.storage.get(id).cloned().unwrap_or_else(Tag::compound),
    })
}

/// `DataAccessor.setData(tag)`.
pub fn set_data(g: &mut Game, t: &DataTarget, tag: Tag) -> CmdResult<()> {
    match t {
        DataTarget::Entity(e) => set_entity(g, *e, tag),
        DataTarget::Block(dim, p) => {
            set_block_in(g, *dim, *p, tag);
            Ok(())
        }
        DataTarget::Storage(id) => {
            g.cs.storage.insert(id.clone(), tag);
            Ok(())
        }
    }
}

/// `BlockEntity.saveWithFullMetadata` of the block entity at `pos` in the Overworld.
pub fn block_entity_nbt(g: &Game, pos: [i32; 3]) -> Option<Tag> {
    block_entity_nbt_in(g, DimensionId::Overworld, pos)
}

/// `BlockEntity.saveWithFullMetadata` of the block entity at `pos` in `dim`
/// (`None` when there is no block entity).
pub fn block_entity_nbt_in(g: &Game, dim: DimensionId, pos: [i32; 3]) -> Option<Tag> {
    let slot = g.dim_world(dim).chunks.get(&ChunkPos::new(pos[0] >> 4, pos[2] >> 4))?;
    let be = slot.chunk.block_entities.iter().find(|b| b.x as i32 == pos[0] & 15 && b.z as i32 == pos[2] & 15 && b.y as i32 == pos[1])?;
    let mut t = be.nbt.clone().unwrap_or_else(Tag::compound);
    let ty = crate::game::blockent::type_name_str(be.type_id);
    if let Tag::Compound(v) = &mut t {
        // `saveWithFullMetadata`: the block entity's components (empty when none)
        let comps = v.iter().find(|(k, _)| k == "components").map(|(_, c)| c.clone()).unwrap_or_else(Tag::compound);
        v.retain(|(k, _)| !matches!(k.as_str(), "x" | "y" | "z" | "id" | "components"));
        v.insert(0, ("components".into(), comps));
        let bp = rine_protocol::buf::BlockPos::new(pos[0], pos[1], pos[2]);
        if let Some(items) = crate::game::containers::block_items_in(dim, bp) {
            v.retain(|(k, _)| k != "Items");
            v.push(("Items".into(), items_tag(&items)));
        }
        if let Some(last) = crate::game::containers::bookshelf_last_slot_in(dim, bp) {
            v.retain(|(k, _)| k != "last_interacted_slot");
            v.push(("last_interacted_slot".into(), Tag::Int(last)));
        }
        if let Some((disabled, trig, ticks)) = crate::game::containers::crafter_data_in(dim, bp) {
            v.retain(|(k, _)| !matches!(k.as_str(), "disabled_slots" | "triggered" | "crafting_ticks_remaining"));
            v.push(("crafting_ticks_remaining".into(), Tag::Int(ticks)));
            v.push(("disabled_slots".into(), Tag::IntArray(disabled)));
            v.push(("triggered".into(), Tag::Int(trig)));
        }
        if let Some((book_tag, page)) = crate::game::containers::lectern_data_in(dim, bp) {
            v.retain(|(k, _)| k != "Book" && k != "Page");
            if let Some(bt) = book_tag {
                v.push(("Book".into(), bt));
                v.push(("Page".into(), Tag::Int(page)));
            }
        }
        if let Some((levels, primary, secondary)) = crate::game::containers::beacon_data_in(dim, bp) {
            v.retain(|(k, _)| !matches!(k.as_str(), "Levels" | "primary_effect" | "secondary_effect"));
            v.push(("Levels".into(), Tag::Int(levels)));
            if let Some(p) = primary {
                v.push(("primary_effect".into(), Tag::String(p.to_string())));
            }
            if let Some(s) = secondary {
                v.push(("secondary_effect".into(), Tag::String(s.to_string())));
            }
        }
        // fields a fresh block entity of this type saves
        let short = ty.strip_prefix("minecraft:").unwrap_or(&ty);
        let defaults: &[(&str, fn() -> Tag)] = match short {
            "chest" | "trapped_chest" | "barrel" | "dispenser" | "dropper" => &[("Items", || Tag::List(Vec::new()))],
            "crafter" => &[
                ("crafting_ticks_remaining", || Tag::Int(0)),
                ("Items", || Tag::List(Vec::new())),
                ("disabled_slots", || Tag::IntArray(Vec::new())),
                ("triggered", || Tag::Int(0)),
            ],
            "hopper" => &[("TransferCooldown", || Tag::Int(-1)), ("Items", || Tag::List(Vec::new()))],
            "furnace" | "smoker" | "blast_furnace" => &[
                ("lit_total_time", || Tag::Int(0)),
                ("cooking_time_spent", || Tag::Int(0)),
                ("speed_multiplier", || Tag::Float(1.0)),
                ("cooking_total_time", || Tag::Int(0)),
                ("Items", || Tag::List(Vec::new())),
                ("lit_time_remaining", || Tag::Int(0)),
                ("RecipesUsed", Tag::compound),
            ],
            "sign" | "hanging_sign" => &[
                ("front_text", crate::game::blocks::signs::fresh_side_tag),
                ("back_text", crate::game::blocks::signs::fresh_side_tag),
                ("is_waxed", || Tag::Byte(0)),
            ],
            "chiseled_bookshelf" => &[
                ("Items", || Tag::List(Vec::new())),
                ("last_interacted_slot", || Tag::Int(-1)),
            ],
            "brewing_stand" => &[
                ("Fuel", || Tag::Int(0)),
                ("speed_multiplier", || Tag::Float(1.0)),
                ("Items", || Tag::List(Vec::new())),
                ("BrewTime", || Tag::Int(0)),
                ("total_brew_time", || Tag::Int(0)),
                ("total_fuel", || Tag::Int(0)),
            ],
            "beacon" => &[("Levels", || Tag::Int(0))],
            _ => &[],
        };
        for (k, f) in defaults {
            if !v.iter().any(|(n, _)| n == k) {
                v.push((k.to_string(), f()));
            }
        }
        // `saveMetadata` puts the id and position after the data
        v.push(("id".into(), Tag::String(ty.to_string())));
        v.push(("x".into(), Tag::Int(pos[0])));
        v.push(("y".into(), Tag::Int(pos[1])));
        v.push(("z".into(), Tag::Int(pos[2])));
    }
    Some(t)
}

use crate::game::blockent::{items_from_tag, items_tag};

/// `EntityDataAccessor.getData` = `NbtPredicate.getEntityTagToCompare`:
/// `saveWithoutId`, plus `SelectedItem` for players.
pub fn entity_nbt(g: &Game, eid: i32) -> Tag {
    let mut out: Vec<(String, Tag)> = Vec::new();
    let meta = g.ent_meta.get(&eid);
    if let Some(p) = g.by_eid.get(&eid).and_then(|&s| g.players.get(s)).and_then(|p| p.as_ref()) {
        let gm = p.gamemode;
        let live = crate::game::entity_data::BaseLive {
            pos: p.pos,
            vel: p.vel,
            rot: [p.yaw, p.pitch],
            fall_distance: p.fall_distance,
            on_ground: p.on_ground,
            uuid: p.uuid,
            no_gravity: false,
        };
        crate::game::entity_data::save_base(&mut out, &live, meta);
        put(&mut out, "Health", Tag::Float(p.health));
        put(&mut out, "foodLevel", Tag::Int(p.food));
        put(&mut out, "XpLevel", Tag::Int(super::super::experience::level_of(g, eid)));
        put(&mut out, "playerGameType", Tag::Int(i32::from(gm)));
        put(&mut out, "SelectedItemSlot", Tag::Int(i32::from(p.held)));
        put(&mut out, "Inventory", inventory_tag(&p.inv.slots));
        let selected = p.inv.hotbar(p.held);
        if !selected.is_empty() {
            put(&mut out, "SelectedItem", stack_tag(selected));
        }
        put(
            &mut out,
            "abilities",
            Tag::Compound(vec![
                ("flying".into(), byte(p.flying || gm == 3)),
                ("invulnerable".into(), byte(gm == 1 || gm == 3)),
                ("mayfly".into(), byte(gm == 1 || gm == 3)),
                ("instabuild".into(), byte(gm == 1)),
                ("mayBuild".into(), byte(gm != 2)),
                ("flySpeed".into(), Tag::Float(0.05)),
                ("walkSpeed".into(), Tag::Float(0.1)),
            ]),
        );
        put(&mut out, "Dimension", Tag::String(p.dim.key().into()));
    } else if let Some(e) = g.entities.get(eid) {
        return crate::game::entity_data::save(e, meta);
    }
    if let Some(Tag::Compound(extra)) = meta.and_then(|m| m.extra.as_ref()) {
        for (k, v) in extra {
            if !out.iter().any(|(n, _)| n == k) {
                out.push((k.clone(), v.clone()));
            }
        }
    }
    Tag::Compound(out)
}

/// `NbtUtils.compareNbt`.
pub fn compare_nbt(expected: &Tag, actual: &Tag, partial_lists: bool) -> bool {
    if expected.id() != actual.id() {
        return false;
    }
    match (expected, actual) {
        (Tag::Compound(e), Tag::Compound(a)) => {
            if a.len() < e.len() {
                return false;
            }
            e.iter().all(|(k, v)| match actual.get(k) {
                Some(av) => compare_nbt(v, av, partial_lists),
                None => false,
            })
        }
        (Tag::List(e), Tag::List(a)) if partial_lists => {
            if e.is_empty() {
                return a.is_empty();
            }
            if a.len() < e.len() {
                return false;
            }
            e.iter().all(|t| a.iter().any(|v| compare_nbt(t, v, partial_lists)))
        }
        _ => expected == actual,
    }
}

/// `NbtContents.resolve`: the `nbt` text component. `fields` are the raw
/// component fields (`nbt`, `interpret`, `plain`, `separator` and one of
/// `block` / `entity` / `storage`).
pub fn resolve_nbt_component(g: &Game, src: &Source, fields: &[(String, Tag)], entity: Option<i32>, depth: u32) -> CmdResult<Text> {
    let get = |k: &str| fields.iter().find(|(n, _)| n == k).map(|(_, v)| v);
    let Some(Tag::String(path_src)) = get("nbt") else { return Ok(Text::empty()) };
    let Ok(path) = nbt_path::parse(&mut Reader::new(path_src)) else { return Ok(Text::empty()) };
    let interpret = matches!(get("interpret"), Some(Tag::Byte(v)) if *v != 0) || matches!(get("interpret"), Some(Tag::Int(v)) if *v != 0);
    let plain = matches!(get("plain"), Some(Tag::Byte(v)) if *v != 0) || matches!(get("plain"), Some(Tag::Int(v)) if *v != 0);

    // DataSource.getData
    let sources: Vec<Tag> = if let Some(Tag::String(b)) = get("block") {
        let Ok(c) = coords::parse_block_pos(&mut Reader::new(b)) else { return Ok(Text::empty()) };
        let dim = src.dim_id();
        let pos = c.block_pos(&select::pose(g, src));
        if g.dim_world(dim).is_loaded(pos[0], pos[2]) {
            block_entity_nbt_in(g, dim, pos).into_iter().collect()
        } else {
            Vec::new()
        }
    } else if let Some(Tag::String(e)) = get("entity") {
        let Ok(sel) = selector::parse_selector(&mut Reader::new(e), true) else { return Ok(Text::empty()) };
        select::find_entities(g, src, &sel).unwrap_or_default().into_iter().map(|e| entity_nbt(g, e)).collect()
    } else if let Some(Tag::String(s)) = get("storage") {
        let id = if s.contains(':') { s.clone() } else { format!("minecraft:{s}") };
        vec![g.cs.storage.get(&id).cloned().unwrap_or_else(Tag::compound)]
    } else {
        return Ok(Text::empty());
    };

    let elements: Vec<Tag> = sources.iter().flat_map(|t| path.get(t).unwrap_or_default()).collect();
    let sep = match get("separator") {
        Some(s) => select::resolve_text(g, src, &select::text_from_tag(s), entity, depth)?,
        None => Text::plain(", "),
    };
    // `NbtContents.resolve`: elements.reduce((l, r) -> l.append(sep).append(r)),
    // so the first element is the root and inherits nothing from a wrapper.
    let mut out: Option<Text> = None;
    for el in elements.iter() {
        let part = if interpret {
            select::resolve_text(g, src, &select::text_from_tag(el), entity, depth)?
        } else if plain {
            Text::plain(to_pretty_text(el).plain_string())
        } else {
            to_pretty_text(el)
        };
        match &mut out {
            None => out = Some(part),
            Some(root) => {
                root.extra.push(sep.clone());
                root.extra.push(part);
            }
        }
    }
    Ok(out.unwrap_or_else(Text::empty))
}

/// `NbtPathArgument.NbtPath.countMatching`.
pub fn path_count(path: &NbtPath, root: &Tag) -> i32 {
    path.count_matching(root)
}

/// `NbtPathArgument.NbtPath.set` directly into `t` without cloning `DataTarget::Storage`.
pub fn path_set_target(g: &mut Game, t: &DataTarget, path: &NbtPath, value: &Tag) -> bool {
    if let DataTarget::Storage(id) = t {
        let all_keys = path.nodes.iter().all(|n| matches!(n, nbt_path::Node::Key(_)));
        if all_keys {
            if let Some(root) = g.cs.storage.get_mut(id) {
                return path.set(root, value).is_ok_and(|n| n > 0);
            }
            let mut root = Tag::compound();
            if path.set(&mut root, value).is_ok_and(|n| n > 0) {
                g.cs.storage.insert(id.clone(), root);
                return true;
            }
            return false;
        }
    }
    let Ok(mut root) = get_data(g, t) else { return false };
    if path.set(&mut root, value).is_ok_and(|n| n > 0) {
        let _ = set_data(g, t, root);
        true
    } else {
        false
    }
}

/// `Tag.toString()` (compact SNBT).
pub fn to_snbt(t: &Tag) -> String {
    snbt::to_snbt(t)
}

// ---------------------------------------------------------------------------
// Executors
// ---------------------------------------------------------------------------

/// Names of the nodes of the current stage on the stack (literals and arguments).
fn stage_names(x: &Ctx) -> ([&'static str; 16], usize) {
    let tree = &x.g.cmds.tree;
    let mut out = [""; 16];
    let n = x.c.nodes.len().min(16);
    for (slot, (id, _, _)) in out[..n].iter_mut().zip(x.c.nodes.iter()) {
        *slot = tree.node(*id).name;
    }
    (out, n)
}

fn run(x: &mut Ctx) -> CmdResult<i32> {
    let (buf, n) = stage_names(x);
    let s = &buf[..n];
    match s[1] {
        "get" => get(x, s),
        "merge" => merge(x, s),
        "remove" => remove(x, s),
        _ => modify(x, s),
    }
}

fn tag_len(tag: &Tag) -> Option<i32> {
    Some(match tag {
        Tag::Byte(_) | Tag::Short(_) | Tag::Int(_) | Tag::Long(_) | Tag::Float(_) | Tag::Double(_) => return None,
        Tag::List(l) => l.len() as i32,
        Tag::ByteArray(a) => a.len() as i32,
        Tag::IntArray(a) => a.len() as i32,
        Tag::LongArray(a) => a.len() as i32,
        Tag::Compound(c) => c.len() as i32,
        Tag::String(v) => v.encode_utf16().count() as i32,
    })
}

/// `data get <kind> target [path [scale]]`.
fn get(x: &mut Ctx, s: &[&str]) -> CmdResult<i32> {
    let t = target(x, s[2], "target")?;
    if s.len() == 4 {
        let silent = x.src.silent;
        let msg = with_data(x.g, &t, |tag| (!silent).then(|| query_msg(x.g, &t, tag)));
        if let Some(msg) = msg {
            x.success(msg, false);
        }
        return Ok(1);
    }
    let scale = if s.len() != 5 { Some(x.double("scale")?) } else { None };
    let silent = x.src.silent;
    let path = path_ref(x.c, "path")?;
    enum GetOut {
        Msg(i32, Option<Text>),
        InvalidPath,
    }
    let res = with_data(x.g, &t, |root| -> CmdResult<GetOut> {
        let hit = path.get_single(root)?;
        let single = match hit.as_tag() {
            Some(tag) => tag,
            None => return Err(CmdError::key("commands.data.get.multiple")),
        };
        if let Some(sc) = scale {
            let Some(v) = numeric(single) else {
                return Ok(GetOut::InvalidPath);
            };
            let result = (v * sc).floor() as i32;
            let msg = (!silent).then(|| get_msg(x.g, &t, path, sc, result));
            Ok(GetOut::Msg(result, msg))
        } else {
            let n = tag_len(single).unwrap_or_else(|| numeric(single).map_or(0, |v| v.floor() as i32));
            let msg = (!silent).then(|| query_msg(x.g, &t, single));
            Ok(GetOut::Msg(n, msg))
        }
    })?;
    match res {
        GetOut::InvalidPath => Err(CmdError::tr("commands.data.get.invalid", vec![lit(&path.original)])),
        GetOut::Msg(val, msg) => {
            if let Some(msg) = msg {
                x.success(msg, false);
            }
            Ok(val)
        }
    }
}

/// `data merge <kind> target nbt`.
fn merge(x: &mut Ctx, s: &[&str]) -> CmdResult<i32> {
    let t = target(x, s[2], "target")?;
    let nbt = nbt_ref(x.c, "nbt")?;
    if too_deep(nbt, 0) {
        return Err(CmdError::key("arguments.nbtpath.too_deep"));
    }
    let changed = match &t {
        DataTarget::Storage(id) => {
            if let Some(root) = x.g.cs.storage.get_mut(id) {
                merge_compound_changed(root, nbt)
            } else {
                let mut fresh = Tag::compound();
                let ch = merge_compound_changed(&mut fresh, nbt);
                if ch {
                    x.g.cs.storage.insert(id.clone(), fresh);
                }
                ch
            }
        }
        _ => {
            let mut root = get_data(x.g, &t)?;
            let ch = merge_compound_changed(&mut root, nbt);
            if ch {
                set_data(x.g, &t, root)?;
            }
            ch
        }
    };
    if !changed {
        return Err(CmdError::key("commands.data.merge.failed"));
    }
    if !x.src.silent {
        let msg = modified_msg(x.g, &t);
        x.success(msg, true);
    }
    Ok(1)
}

/// `data remove <kind> target path`.
fn remove(x: &mut Ctx, s: &[&str]) -> CmdResult<i32> {
    let t = target(x, s[2], "target")?;
    let path = path_ref(x.c, "path")?;
    let count = match &t {
        DataTarget::Storage(id) => match x.g.cs.storage.get_mut(id) {
            Some(root) => path.remove(root),
            None => 0,
        },
        _ => {
            let mut root = get_data(x.g, &t)?;
            let count = path.remove(&mut root);
            if count > 0 {
                set_data(x.g, &t, root)?;
            }
            count
        }
    };
    if count == 0 {
        return Err(CmdError::key("commands.data.merge.failed"));
    }
    if !x.src.silent {
        let msg = modified_msg(x.g, &t);
        x.success(msg, true);
    }
    Ok(count)
}

#[derive(Clone, Copy)]
enum Op {
    Insert(i32),
    Prepend,
    Append,
    Set,
    Merge,
}

enum ModifySource<'a> {
    Slice(&'a [Tag]),
    One([Tag; 1]),
    Owned(Vec<Tag>),
}

impl ModifySource<'_> {
    #[inline]
    fn as_slice(&self) -> &[Tag] {
        match self {
            ModifySource::Slice(s) => s,
            ModifySource::One(a) => a,
            ModifySource::Owned(v) => v,
        }
    }
}

/// `data modify <kind> target targetPath <op> <source>`.
fn modify(x: &mut Ctx, s: &[&str]) -> CmdResult<i32> {
    let kind = s[2];
    // stage: 0 data, 1 modify, 2 kind, 3 target, 4 targetPath, 5 op
    let (op, mut i) = match s[5] {
        "prepend" => (Op::Prepend, 6),
        "append" => (Op::Append, 6),
        "set" => (Op::Set, 6),
        "merge" => (Op::Merge, 6),
        _ => (Op::Insert(x.int("index")?), 7),
    };
    // Sources are resolved before the target, as in `manipulateData`.
    let source: ModifySource<'_> = match s[i] {
        "value" => ModifySource::Slice(std::slice::from_ref(nbt_ref(x.c, "value")?)),
        "from" => {
            let src = target(x, s[i + 1], "source")?;
            if s.len() > i + 3 {
                let sp = path_ref(x.c, "sourcePath")?;
                ModifySource::Owned(with_data(x.g, &src, |root| sp.get(root))?)
            } else {
                ModifySource::One([get_data(x.g, &src)?])
            }
        }
        "string" => {
            let src = target(x, s[i + 1], "source")?;
            let start = if s.len() > i + 4 { Some(x.int("start")?) } else { None };
            let end = if s.len() > i + 5 { Some(x.int("end")?) } else { None };
            let slice_text = |tag: &Tag| -> CmdResult<Tag> {
                let text = as_text(tag)?;
                let v = match (start, end) {
                    (None, _) => text,
                    (Some(a), None) => substring(&text, a, None)?,
                    (Some(a), Some(b)) => substring(&text, a, Some(b))?,
                };
                Ok(Tag::String(v))
            };
            if s.len() > i + 3 {
                let sp = path_ref(x.c, "sourcePath")?;
                with_data(x.g, &src, |root| -> CmdResult<ModifySource<'_>> {
                    let items = sp.get(root)?;
                    let mut out = Vec::with_capacity(items.len());
                    for item in &items {
                        out.push(slice_text(item)?);
                    }
                    Ok(ModifySource::Owned(out))
                })?
            } else {
                ModifySource::One([with_data(x.g, &src, slice_text)?])
            }
        }
        _ => {
            // compute <context> [target] <float|integer> provider
            let ctx = s[i + 1];
            match ctx {
                "entity" => {
                    x.entity("computeTarget")?;
                }
                "block" => {
                    x.block_pos("computePos")?;
                }
                _ => {}
            }
            i = s.len() - 2;
            let value = match x.arg("provider")? {
                Arg::IdOrInline(IdOrInline::Inline(t)) => constant(t),
                _ => None,
            };
            let Some(v) = value else {
                return Err(unimplemented(x));
            };
            if s[i] == "float" {
                ModifySource::One([Tag::Float(v as f32)])
            } else {
                ModifySource::One([Tag::Int(v as i32)])
            }
        }
    };

    let t = target(x, kind, "target")?;
    let path = path_ref(x.c, "targetPath")?;
    let src_slice = source.as_slice();
    let n = if let DataTarget::Storage(id) = &t {
        let all_keys = path.nodes.iter().all(|n| matches!(n, nbt_path::Node::Key(_)));
        let non_empty_insert = !matches!(op, Op::Insert(_) | Op::Prepend | Op::Append) || !src_slice.is_empty();
        let can_in_place = all_keys && non_empty_insert && match op {
            Op::Merge => false, // validated inside apply below cleanly for empty compounds
            _ => true,
        };
        if can_in_place {
            if let Some(root) = x.g.cs.storage.get_mut(id) {
                apply(op, path, root, src_slice)?
            } else {
                let mut root = Tag::compound();
                let n = apply(op, path, &mut root, src_slice)?;
                if n > 0 {
                    x.g.cs.storage.insert(id.clone(), root);
                }
                n
            }
        } else {
            let mut root = get_data(x.g, &t)?;
            let n = apply(op, path, &mut root, src_slice)?;
            if n > 0 {
                set_data(x.g, &t, root)?;
            }
            n
        }
    } else {
        let mut root = get_data(x.g, &t)?;
        let n = apply(op, path, &mut root, src_slice)?;
        if n > 0 {
            set_data(x.g, &t, root)?;
        }
        n
    };
    if n == 0 {
        return Err(CmdError::key("commands.data.merge.failed"));
    }
    if !x.src.silent {
        let msg = modified_msg(x.g, &t);
        x.success(msg, true);
    }
    Ok(n)
}

/// The manipulation of one `modify` stage (`DataCommands.decorateModification`).
fn apply(op: Op, path: &NbtPath, root: &mut Tag, source: &[Tag]) -> CmdResult<i32> {
    match op {
        Op::Insert(i) => path.insert(i, root, source),
        Op::Prepend => path.insert(0, root, source),
        Op::Append => path.insert(-1, root, source),
        Op::Set => match source.last() {
            Some(last) => path.set(root, last),
            None => Ok(0),
        },
        Op::Merge => {
            let mut combined = Tag::compound();
            for t in source {
                if too_deep(t, 0) {
                    return Err(CmdError::key("arguments.nbtpath.too_deep"));
                }
                if !matches!(t, Tag::Compound(_)) {
                    return Err(expected_object(t));
                }
                let _ = merge_compound_changed(&mut combined, t);
            }
            let mut err = None;
            let n = path.modify_each_with(root, true, &Tag::compound(), &mut |target| {
                if !matches!(target, Tag::Compound(_)) {
                    err = Some(expected_object(target));
                    return 0;
                }
                i32::from(merge_compound_changed(target, &combined))
            })?;
            match err {
                Some(e) => Err(e),
                None => Ok(n),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Helpers for the executors
// ---------------------------------------------------------------------------

#[inline]
fn path_ref<'a>(c: &'a Context, name: &str) -> CmdResult<&'a NbtPath> {
    match c.arg(name).map(|a| &a.value) {
        Some(Arg::NbtPath(p)) => Ok(p),
        _ => Err(CmdError::key("arguments.nbtpath.nothing_found")),
    }
}

#[inline]
fn nbt_ref<'a>(c: &'a Context, name: &str) -> CmdResult<&'a Tag> {
    match c.arg(name).map(|a| &a.value) {
        Some(Arg::Nbt(t)) => Ok(t),
        _ => Err(CmdError::key("command.unknown.argument")),
    }
}

fn numeric(t: &Tag) -> Option<f64> {
    match t {
        Tag::Byte(v) => Some(f64::from(*v)),
        Tag::Short(v) => Some(f64::from(*v)),
        Tag::Int(v) => Some(f64::from(*v)),
        Tag::Long(v) => Some(*v as f64),
        Tag::Float(v) => Some(f64::from(*v)),
        Tag::Double(v) => Some(*v),
        _ => None,
    }
}

/// `StringTag` value or the SNBT of a primitive tag (`getAsText`).
fn as_text(t: &Tag) -> CmdResult<String> {
    match t {
        Tag::String(s) => Ok(s.clone()),
        Tag::Byte(_) | Tag::Short(_) | Tag::Int(_) | Tag::Long(_) | Tag::Float(_) | Tag::Double(_) => Ok(snbt::to_snbt(t)),
        _ => Err(expected_value(t)),
    }
}

/// `DataCommands.substring`: negative indices count from the end, in UTF-16 units.
fn substring(input: &str, start: i32, end: Option<i32>) -> CmdResult<String> {
    let units: Vec<u16> = input.encode_utf16().collect();
    let len = units.len() as i32;
    let a = if start >= 0 { start } else { len + start };
    let b = match end {
        Some(e) if e >= 0 => e,
        Some(e) => len + e,
        None => len,
    };
    if a >= 0 && b <= len && a <= b {
        Ok(String::from_utf16_lossy(&units[a as usize..b as usize]))
    } else {
        Err(CmdError::tr("commands.data.modify.invalid_substring", vec![lit(a), lit(b)]))
    }
}

/// Constant value of an inline context provider (loot providers that need a
/// loot table or randomness are not evaluated).
fn constant(t: &Tag) -> Option<f64> {
    if let Some(v) = numeric(t) {
        return Some(v);
    }
    match (t.get("type"), t.get("value")) {
        (Some(Tag::String(ty)), Some(v)) if ty == "minecraft:constant" => numeric(v),
        _ => None,
    }
}

fn unimplemented(x: &Ctx) -> CmdError {
    CmdError::new(Text::key("command.failed").on_hover(hover_text(&Text::plain(format!("Rine: /{} is not implemented yet", x.path())))))
}

fn expected_object(t: &Tag) -> CmdError {
    CmdError::tr("commands.data.modify.expected_object", vec![lit(snbt::to_snbt(t))])
}

fn expected_value(t: &Tag) -> CmdError {
    CmdError::tr("commands.data.modify.expected_value", vec![lit(snbt::to_snbt(t))])
}

/// `NbtPath.isTooDeep`.
fn too_deep(t: &Tag, depth: usize) -> bool {
    if depth >= MAX_DEPTH {
        return true;
    }
    match t {
        Tag::Compound(c) => c.iter().any(|(_, v)| too_deep(v, depth + 1)),
        Tag::List(l) => l.iter().any(|v| too_deep(v, depth + 1)),
        _ => false,
    }
}

/// `CompoundTag.merge`: nested compounds merge, other values replace.
/// Returns true iff `dst` actually changed.
fn merge_compound_changed(dst: &mut Tag, src: &Tag) -> bool {
    let (Tag::Compound(d), Tag::Compound(s)) = (dst, src) else { return false };
    let mut changed = false;
    for (k, v) in s {
        match d.iter_mut().find(|(n, _)| n == k) {
            Some((_, dv)) => {
                if matches!(dv, Tag::Compound(_)) && matches!(v, Tag::Compound(_)) {
                    if merge_compound_changed(dv, v) {
                        changed = true;
                    }
                } else if dv != v {
                    *dv = v.clone();
                    changed = true;
                }
            }
            None => {
                d.push((k.clone(), v.clone()));
                changed = true;
            }
        }
    }
    changed
}

fn modified_msg(g: &Game, t: &DataTarget) -> Text {
    match t {
        DataTarget::Entity(e) => Text::tr("commands.data.entity.modified", vec![feedback::display_name(g, *e)]),
        DataTarget::Block(_, p) => Text::tr("commands.data.block.modified", vec![lit(p[0]), lit(p[1]), lit(p[2])]),
        DataTarget::Storage(id) => Text::tr("commands.data.storage.modified", vec![lit(id)]),
    }
}

fn query_msg(g: &Game, t: &DataTarget, tag: &Tag) -> Text {
    let pretty = to_pretty_text(tag);
    match t {
        DataTarget::Entity(e) => Text::tr("commands.data.entity.query", vec![feedback::display_name(g, *e), pretty]),
        DataTarget::Block(_, p) => Text::tr("commands.data.block.query", vec![lit(p[0]), lit(p[1]), lit(p[2]), pretty]),
        DataTarget::Storage(id) => Text::tr("commands.data.storage.query", vec![lit(id), pretty]),
    }
}

fn get_msg(g: &Game, t: &DataTarget, path: &NbtPath, scale: f64, value: i32) -> Text {
    let sc = format!("{scale:.2}");
    match t {
        DataTarget::Entity(e) => Text::tr("commands.data.entity.get", vec![lit(&path.original), feedback::display_name(g, *e), lit(sc), lit(value)]),
        DataTarget::Block(_, p) => Text::tr("commands.data.block.get", vec![lit(&path.original), lit(p[0]), lit(p[1]), lit(p[2]), lit(sc), lit(value)]),
        DataTarget::Storage(id) => Text::tr("commands.data.storage.get", vec![lit(&path.original), lit(id), lit(sc), lit(value)]),
    }
}

/// `NbtUtils.toPrettyComponent` (rich styling).
fn to_pretty_text(t: &Tag) -> Text {
    snbt::to_pretty_text(t)
}

fn put(out: &mut Vec<(String, Tag)>, k: &str, v: Tag) {
    out.push((k.to_string(), v));
}

fn byte(v: bool) -> Tag {
    Tag::Byte(i8::from(v))
}

/// `ItemStack.save`: `{id, count, components}`.
fn stack_tag(s: Stack) -> Tag {
    s.to_nbt()
}

/// `Inventory.save`: main slots by vanilla index, armor at 100-103, offhand at 150.
fn inventory_tag(slots: &[Stack; 46]) -> Tag {
    let mut list = Vec::new();
    let mut push = |vanilla: i32, s: Stack| {
        if !s.is_empty() {
            let mut c = match stack_tag(s) {
                Tag::Compound(c) => c,
                _ => Vec::new(),
            };
            c.insert(0, ("Slot".into(), Tag::Byte(vanilla as i8)));
            list.push(Tag::Compound(c));
        }
    };
    for v in 0..36 {
        let i = if v < 9 { 36 + v } else { v };
        push(v as i32, slots[i].clone());
    }
    for i in [8usize, 7, 6, 5] {
        push(100 + (8 - i) as i32, slots[i].clone());
    }
    push(150, slots[45].clone());
    Tag::List(list)
}

/// `EntityDataAccessor.setData`: players are refused; other entities run
/// `Entity.load` on the merged tag and keep their UUID.
fn set_entity(g: &mut Game, eid: i32, tag: Tag) -> CmdResult<()> {
    if g.by_eid.contains_key(&eid) {
        return Err(CmdError::key("commands.data.entity.invalid"));
    }
    let Some(i) = g.entities.slot_of(eid) else { return Ok(()) };
    let meta = g.ent_meta.entry(eid).or_default();
    let ent = &mut g.entities.list[i];
    let old_meta = ent.spawn_meta.clone();
    crate::game::entity_data::load(ent, meta, &tag);
    // like a teleport: viewers get the loaded position and rotation now
    ent.sent_pos = ent.pos;
    let sync = crate::out::frame(crate::out::position_sync(eid, ent.pos[0], ent.pos[1], ent.pos[2], ent.rot[0], ent.rot[1], ent.on_ground));
    // type synched data that load can change (item stack, TNT fuse); a falling
    // block's state lives only in the spawn packet, as in vanilla
    let typed = match &ent.kind {
        crate::game::entity::Kind::Item { stack, .. } => Some(crate::out::frame(crate::out::Meta::new(eid).item(8, stack).finish())),
        crate::game::entity::Kind::Tnt { fuse } => Some(crate::out::frame(crate::out::Meta::new(eid).varint(8, *fuse).finish())),
        crate::game::entity::Kind::Utility(crate::game::entity::ai::misc_ent::UtilityKind::ItemFrame(f)) => Some(f.sync_meta_frame(eid)),
        _ => None,
    };
    let frame_update = if let crate::game::entity::Kind::Utility(crate::game::entity::ai::misc_ent::UtilityKind::ItemFrame(f)) = &ent.kind {
        let bp = f.block_pos();
        Some((ent.dim, rine_protocol::BlockPos::new(bp[0], bp[1], bp[2])))
    } else {
        None
    };
    crate::game::track::send_to_trackers(g, eid, &sync);
    if let Some(t) = typed {
        crate::game::track::send_to_trackers(g, eid, &t);
    }
    if let Some((dim, bp)) = frame_update {
        let bounds = g.entities.get(eid).and_then(|e| if e.removed { None } else { match &e.kind { crate::game::entity::Kind::Utility(crate::game::entity::ai::misc_ent::UtilityKind::ItemFrame(f)) => Some((e.dim, f.bounding_box())), _ => None } });
        match bounds {
            Some((d, (min, max))) => g.entities.item_frames.register(eid, d, min, max),
            None => g.entities.item_frames.unregister(eid),
        }
        crate::game::redstone::container_changed(g.dim_world_mut(dim), bp);
    }
    let Some(i) = g.entities.slot_of(eid) else { return Ok(()) };
    let ent = &g.entities.list[i];
    if ent.spawn_meta != old_meta {
        // reset what changed back to defaults first, then the new values
        let reset = crate::out::frame(
            crate::out::Meta::new(eid).byte(0, 0).varint(1, 300).opt_text(2, None).boolean(3, false).boolean(4, false).boolean(5, false).varint(7, 0).finish(),
        );
        g.entities.extra.push((eid, reset));
        if let Some(f) = g.entities.list[i].spawn_meta.clone() {
            g.entities.extra.push((eid, f));
        }
    }
    Ok(())
}

/// Stores a block entity's NBT (without x/y/z/id) in `dim` and sends it to viewers
/// (`ClientboundBlockEntityDataPacket`). Keeps `components` when the new tag
/// does not carry them (`get` does not show them).
fn set_block_in(g: &mut Game, dim: DimensionId, pos: [i32; 3], tag: Tag) {
    let Tag::Compound(mut fields) = tag else { return };
    fields.retain(|(k, _)| !matches!(k.as_str(), "x" | "y" | "z" | "id"));
    let bp = rine_protocol::buf::BlockPos::new(pos[0], pos[1], pos[2]);
    let st_blk = g.dim_world(dim).get_block(pos[0], pos[1], pos[2]);
    if crate::game::blocks::bookshelf::is_bookshelf_state(st_blk) {
        let items = fields
            .iter()
            .find(|(k, _)| k == "Items")
            .map(|(_, v)| items_from_tag(v, crate::game::blocks::bookshelf::SLOTS))
            .unwrap_or_else(|| vec![Default::default(); crate::game::blocks::bookshelf::SLOTS]);
        crate::game::containers::set_block_items_in(g, dim, bp, items);
        let last = fields
            .iter()
            .find(|(k, _)| k == "last_interacted_slot")
            .and_then(|(_, v)| match v {
                Tag::Byte(n) => Some(i32::from(*n)),
                Tag::Short(n) => Some(i32::from(*n)),
                Tag::Int(n) => Some(*n),
                Tag::Long(n) => Some(*n as i32),
                _ => None,
            })
            .unwrap_or(crate::game::blocks::bookshelf::DEFAULT_LAST_SLOT);
        crate::game::containers::set_bookshelf_last_slot_in(g, dim, bp, last);
        fields.retain(|(k, _)| !matches!(k.as_str(), "Items" | "last_interacted_slot"));
    } else if crate::game::blocks::crafter::is_crafter_state(st_blk) {
        let tag = Tag::Compound(fields.clone());
        crate::game::containers::set_crafter_data_in(g, dim, bp, &tag);
        fields.retain(|(k, _)| !matches!(k.as_str(), "Items" | "disabled_slots" | "triggered" | "crafting_ticks_remaining"));
    } else if crate::game::blocks::lectern::is_lectern_state(st_blk) {
        let tag = Tag::Compound(fields.clone());
        crate::game::containers::set_lectern_data_in(g, dim, bp, &tag);
        fields.retain(|(k, _)| k != "Book" && k != "Page");
    } else if let Some(old) = crate::game::containers::block_items_in(dim, bp) {
        let items = fields.iter().find(|(k, _)| k == "Items").map(|(_, v)| items_from_tag(v, old.len())).unwrap_or_else(|| vec![Default::default(); old.len()]);
        crate::game::containers::set_block_items_in(g, dim, bp, items);
        fields.retain(|(k, _)| k != "Items");
    }
    let cp = ChunkPos::new(pos[0] >> 4, pos[2] >> 4);
    let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&cp) else { return };
    let (lx, lz) = ((pos[0] & 15) as u8, (pos[2] & 15) as u8);
    let Some(be) = slot.chunk.block_entities.iter_mut().find(|b| b.x == lx && b.z == lz && b.y as i32 == pos[1]) else { return };
    if !fields.iter().any(|(k, _)| k == "components") {
        if let Some(Tag::Compound(old)) = &be.nbt {
            if let Some(kv) = old.iter().find(|(k, _)| k == "components") {
                fields.push(kv.clone());
            }
        }
    }
    let nbt = Tag::Compound(fields);
    be.nbt = Some(nbt.clone());
    let type_id = be.type_id;
    slot.chunk.dirty = true;

    let frame = crate::out::frame_packet(rine_protocol::ids::play::C_BLOCK_ENTITY_DATA, |b| {
        b.w_i64(BlockPos { x: pos[0], y: pos[1], z: pos[2] }.pack());
        b.w_varint(type_id as i32);
        nbt.write_network(b);
    });
    g.send_chunk_viewers_dim(dim, cp, &frame);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::cmd::exec;
    use crate::game::cmd::source::Source;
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
        let shared = std::sync::Arc::new(crate::net::Shared {
            config: cfg,
            online: std::sync::atomic::AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        (Game::new(shared, new_rx, wake_rx, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true))), dir)
    }

    #[test]
    fn data_storage_fast_paths_parity() {
        rine_data::init();
        let (mut g, dir) = test_game("data_fast");
        let base_src = Source::game_loop(&g);
        let run_cmd = |g: &mut Game, line: &str| -> CmdResult<i32> {
            let out = Arc::new(Mutex::new(Ok(0)));
            let out2 = out.clone();
            let s = base_src.with_callback(Some(Arc::new(move |_, ok, v| {
                if let Ok(mut guard) = out2.lock() {
                    *guard = if ok { Ok(v) } else { Err(CmdError::key("fail")) };
                }
            })));
            let ch = g.cmds.parse(line, 4)?;
            let inp: Arc<str> = Arc::from(line);
            exec::in_context(g, |g| exec::queue_command(g, inp, ch, s, None));
            let res = out.lock().unwrap().clone();
            res
        };
        assert_eq!(run_cmd(&mut g, "data merge storage test:s {a:1,b:{x:2},list:[10,20]}").unwrap(), 1);
        assert!(run_cmd(&mut g, "data merge storage test:s {a:1}").is_err());
        assert_eq!(run_cmd(&mut g, "data get storage test:s a").unwrap(), 1);
        assert_eq!(run_cmd(&mut g, "data get storage test:s b.x 2").unwrap(), 4);
        assert_eq!(run_cmd(&mut g, "data modify storage test:s a set value 5").unwrap(), 1);
        assert!(run_cmd(&mut g, "data modify storage test:s a set value 5").is_err());
        assert_eq!(run_cmd(&mut g, "data modify storage test:s list append value 30").unwrap(), 1);
        assert_eq!(run_cmd(&mut g, "data modify storage test:s list[-1] set value 99").unwrap(), 1);
        assert_eq!(run_cmd(&mut g, "data get storage test:s list[-1]").unwrap(), 99);
        assert_eq!(run_cmd(&mut g, "execute if data storage test:s b.x").unwrap(), 1);
        assert!(run_cmd(&mut g, "execute if data storage test:s missing").is_err());
        assert_eq!(run_cmd(&mut g, "execute store result storage test:s stored int 3 run data get storage test:s b.x").unwrap(), 2);
        assert_eq!(run_cmd(&mut g, "data get storage test:s stored").unwrap(), 6);
        assert_eq!(run_cmd(&mut g, "data remove storage test:s b.x").unwrap(), 1);
        assert!(run_cmd(&mut g, "data remove storage test:s b.x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn bench_datapack_data_storage_50k() {
        rine_data::init();
        let (mut g, dir) = test_game("data_bench");
        let entries: Vec<(String, Tag)> = (0..500).map(|i| (format!("k{i:03}"), Tag::Int(i))).collect();
        let mut root = Tag::Compound(entries);
        merge_compound_changed(
            &mut root,
            &Tag::Compound(vec![("vars".into(), Tag::Compound(vec![("x".into(), Tag::Int(1)), ("y".into(), Tag::Int(0))]))]),
        );
        g.cs.storage.insert("bench:store".into(), root);
        let src = Source::game_loop(&g);
        let c1 = "data get storage bench:store vars.x";
        let c2 = "data modify storage bench:store vars.y set from storage bench:store vars.x";
        let c3 = "execute store result storage bench:store vars.y int 1 run data get storage bench:store vars.x";
        let t0 = std::time::Instant::now();
        for i in 0..50_000 {
            let line = match i % 3 {
                0 => c1,
                1 => c2,
                _ => c3,
            };
            let ch = g.cmds.parse(line, 4).unwrap();
            let inp: Arc<str> = Arc::from(line);
            exec::in_context(&mut g, |g| exec::queue_command(g, inp, ch, src.clone(), None));
        }
        let elapsed = t0.elapsed();
        eprintln!("datapack data storage 50k cmds: {:?}", elapsed);
        assert_eq!(g.cs.storage.get("bench:store").and_then(|t| t.get("vars")).and_then(|t| t.get("y")), Some(&Tag::Int(1)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

