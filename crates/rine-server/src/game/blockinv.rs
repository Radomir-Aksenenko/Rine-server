//! Container blocks around the windows in `containers`: which window a
//! block opens (vanilla menus and titles, double chests, ender chests,
//! blocked chests and shulker boxes), lid animation and sounds, the block
//! entity NBT the containers are stored in, hoppers (`HopperBlockEntity`)
//! and droppers / dispensers (`DispenserBlock.dispenseFrom`).
//!
//! Typed contents live in `containers::State` while the chunk is loaded;
//! changed ones are written to the chunk's block entity NBT at the end of
//! every tick, so saves and `/data` always see the current items.

use super::blockent;
use super::containers::{self, lock_state, Fk, Furnace, Lay, Src, State};
use super::entity::{self, Kind};
use super::player::max_stack;
use crate::stack::Stack;
use super::Game;
use crate::out;
use rine_data::blocks::flag;
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use rine_protocol::BlockPos;
use rine_world::ChunkPos;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

/// `HopperBlockEntity` timing state.
#[derive(Clone, Copy, Debug, Default)]
pub struct Hopper {
    pub cooldown: i32,
    /// Game time of the last `pushItemsTick`.
    pub ticked: u64,
}

pub(super) enum Opened {
    /// The click is used, nothing opens (blocked chest / shulker box).
    Blocked,
    Menu(Menu),
}

pub(super) struct Menu {
    pub lay: Lay,
    pub title: Text,
    pub menu: &'static str,
    pub src: Src,
}

fn blocks() -> &'static rine_data::blocks::Blocks {
    &rine_data::get().blocks
}

fn short(state: u16) -> &'static str {
    let n = blocks().block_of(state).name.as_str();
    n.strip_prefix("minecraft:").unwrap_or(n)
}

pub fn is_chest(name: &str) -> bool {
    name == "chest" || name == "trapped_chest" || name.ends_with("copper_chest")
}

/// Slot count of a block stored in `State::chests`, and whether it is a
/// shulker box.
pub fn store_size(name: &str) -> Option<(usize, bool)> {
    Some(match name {
        n if is_chest(n) => (27, false),
        "barrel" => (27, false),
        "dispenser" | "dropper" => (9, false),
        "hopper" => (5, false),
        n if n.ends_with("shulker_box") => (27, true),
        _ => return None,
    })
}

fn furnace_kind(name: &str) -> Option<Fk> {
    Some(match name {
        "furnace" => Fk::Furnace,
        "smoker" => Fk::Smoker,
        "blast_furnace" => Fk::Blast,
        _ => return None,
    })
}

fn dir_of(name: &str) -> [i32; 3] {
    match name {
        "down" => [0, -1, 0],
        "up" => [0, 1, 0],
        "north" => [0, 0, -1],
        "south" => [0, 0, 1],
        "west" => [-1, 0, 0],
        _ => [1, 0, 0],
    }
}

fn rel(p: BlockPos, d: [i32; 3]) -> BlockPos {
    p.offset(d[0], d[1], d[2])
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CKind {
    None,
    Store { n: u8, shulker: bool, hopper: bool, chest: bool },
    Furnace(Fk),
}

#[derive(Clone, Copy)]
struct InvState {
    kind: CKind,
    /// 0 = not chest, 1 = single, 2 = left, 3 = right.
    chest_type: u8,
    facing: [i32; 3],
    chest_conn: [i32; 3],
    hopper_enabled: bool,
    does_not_block_hoppers: bool,
}

struct BlockInvLut {
    states: Vec<InvState>,
    shulker_item: Vec<bool>,
    bucket_id: u32,
    water_bucket_id: u32,
}

static LUT: OnceLock<BlockInvLut> = OnceLock::new();

fn lut() -> &'static BlockInvLut {
    LUT.get_or_init(|| {
        let d = rine_data::get();
        let b = &d.blocks;
        let mut no_block_hopper = vec![false; b.blocks.len()];
        if let Some(names) = d.registries.tags.get("minecraft:block").and_then(|t| t.get("minecraft:does_not_block_hoppers")) {
            for n in names {
                if let Some(bi) = b.block(n) {
                    no_block_hopper[bi.id as usize] = true;
                }
            }
        }
        let mut states = Vec::with_capacity(b.states.len());
        for s in 0..b.states.len() {
            let st = s as u16;
            let bi = b.block_of(st);
            let name = bi.name.strip_prefix("minecraft:").unwrap_or(bi.name.as_str());
            let chest = is_chest(name);
            let kind = if let Some((n, shulker)) = store_size(name) {
                CKind::Store { n: n as u8, shulker, hopper: name == "hopper", chest }
            } else if let Some(fk) = furnace_kind(name) {
                CKind::Furnace(fk)
            } else {
                CKind::None
            };
            let facing = dir_of(b.get_prop(st, "facing").unwrap_or("north"));
            let (chest_type, chest_conn) = if chest {
                match b.get_prop(st, "type") {
                    Some("left") => (2, [-facing[2], 0, facing[0]]),
                    Some("right") => (3, [facing[2], 0, -facing[0]]),
                    Some("single") => (1, [0; 3]),
                    _ => (0, [0; 3]),
                }
            } else {
                (0, [0; 3])
            };
            let hopper_enabled = matches!(kind, CKind::Store { hopper: true, .. }) && b.get_prop(st, "enabled") == Some("true");
            states.push(InvState {
                kind,
                chest_type,
                facing,
                chest_conn,
                hopper_enabled,
                does_not_block_hoppers: no_block_hopper[bi.id as usize],
            });
        }
        let shulker_item = d.items.items.iter().map(|i| i.name.ends_with("shulker_box")).collect();
        let bucket_id = super::items::id("bucket").unwrap_or(u32::MAX);
        let water_bucket_id = super::items::id("water_bucket").unwrap_or(u32::MAX);
        BlockInvLut { states, shulker_item, bucket_id, water_bucket_id }
    })
}

#[inline]
fn inv_state(st: u16) -> InvState {
    lut().states.get(st as usize).copied().unwrap_or(InvState {
        kind: CKind::None,
        chest_type: 0,
        facing: [0, 0, -1],
        chest_conn: [0; 3],
        hopper_enabled: false,
        does_not_block_hoppers: false,
    })
}

/// `ChestBlock.getConnectedDirection` as a step.
fn connected_dir(state: u16) -> Option<[i32; 3]> {
    let info = inv_state(state);
    (info.chest_type >= 2).then_some(info.chest_conn)
}

/// The other half of a double chest when it is really there.
pub fn chest_partner(pos: BlockPos, state: u16) -> Option<BlockPos> {
    let d = connected_dir(state)?;
    Some(rel(pos, d))
}

fn chest_partner_live(g: &Game, pos: BlockPos, state: u16) -> Option<(BlockPos, u16)> {
    let info = inv_state(state);
    if info.chest_type < 2 {
        return None;
    }
    let p = rel(pos, info.chest_conn);
    let ps = g.world.get_block(p.x, p.y, p.z);
    let b = blocks();
    if b.state(ps).block != b.state(state).block {
        return None;
    }
    let pinfo = inv_state(ps);
    let ok = (info.chest_type == 2 && pinfo.chest_type == 3) || (info.chest_type == 3 && pinfo.chest_type == 2);
    (ok && rel(p, pinfo.chest_conn) == pos).then_some((p, ps))
}

/// `ChestBlock.isChestBlockedAt` (cats are not modelled).
fn chest_blocked(g: &Game, pos: BlockPos) -> bool {
    let above = g.world.get_block(pos.x, pos.y + 1, pos.z);
    super::redstone::data::conductor(above)
}

/// `CustomName` of the block entity at `pos`.
fn custom_name(g: &Game, pos: BlockPos) -> Option<Text> {
    let slot = g.world.chunks.get(&ChunkPos::new(pos.x >> 4, pos.z >> 4))?;
    let t = blockent::find(&slot.chunk, pos)?.nbt.as_ref()?.get("CustomName")?;
    Some(super::cmd::select::text_from_tag(t))
}

fn title(g: &Game, pos: BlockPos, key: &'static str) -> Text {
    custom_name(g, pos).unwrap_or_else(|| Text::key(key))
}

/// The window a right click on `state` opens.
pub(super) fn menu_for(g: &Game, slot: usize, pos: BlockPos, state: u16) -> Option<Opened> {
    let name = short(state);
    let store = |n: u8| Lay::Store { n, shulker: false };
    let m = |lay, title, menu, src| Some(Opened::Menu(Menu { lay, title, menu, src }));
    match name {
        "crafting_table" => m(Lay::Table, Text::key("container.crafting"), "minecraft:crafting", Src::None),
        "stonecutter" => m(Lay::Stonecutter(-1), Text::key("container.stonecutter"), "minecraft:stonecutter", Src::None),
        "furnace" => m(Lay::Furnace(Fk::Furnace), title(g, pos, "container.furnace"), "minecraft:furnace", Src::One(pos)),
        "smoker" => m(Lay::Furnace(Fk::Smoker), title(g, pos, "container.smoker"), "minecraft:smoker", Src::One(pos)),
        "blast_furnace" => m(Lay::Furnace(Fk::Blast), title(g, pos, "container.blast_furnace"), "minecraft:blast_furnace", Src::One(pos)),
        "barrel" => m(store(27), title(g, pos, "container.barrel"), "minecraft:generic_9x3", Src::One(pos)),
        "dispenser" => m(store(9), title(g, pos, "container.dispenser"), "minecraft:generic_3x3", Src::One(pos)),
        "dropper" => m(store(9), title(g, pos, "container.dropper"), "minecraft:generic_3x3", Src::One(pos)),
        "hopper" => m(store(5), title(g, pos, "container.hopper"), "minecraft:hopper", Src::One(pos)),
        "ender_chest" => {
            if chest_blocked(g, pos) {
                return Some(Opened::Blocked);
            }
            let uuid = g.players.get(slot)?.as_ref()?.uuid;
            m(store(27), Text::key("container.enderchest"), "minecraft:generic_9x3", Src::Ender(uuid))
        }
        n if n.ends_with("shulker_box") => {
            // `ShulkerBoxBlock.canOpen` for a closed box: the block it opens
            // towards must leave room for the lid
            let f = dir_of(blocks().get_prop(state, "facing").unwrap_or("up"));
            let front = rel(pos, f);
            let fs = g.world.get_block(front.x, front.y, front.z);
            if blocks().state(fs).flags & flag::SOLID != 0 {
                return Some(Opened::Blocked);
            }
            m(Lay::Store { n: 27, shulker: true }, title(g, pos, "container.shulkerBox"), "minecraft:shulker_box", Src::One(pos))
        }
        n if is_chest(n) => {
            if chest_blocked(g, pos) {
                return Some(Opened::Blocked);
            }
            match chest_partner_live(g, pos, state) {
                None => m(store(27), title(g, pos, "container.chest"), "minecraft:generic_9x3", Src::One(pos)),
                Some((p, _)) => {
                    if chest_blocked(g, p) {
                        return Some(Opened::Blocked);
                    }
                    // the RIGHT half is `FIRST` (top rows)
                    let right = blocks().get_prop(state, "type") == Some("right");
                    let (first, second) = if right { (pos, p) } else { (p, pos) };
                    let t = custom_name(g, first)
                        .or_else(|| custom_name(g, second))
                        .unwrap_or_else(|| Text::key("container.chestDouble"));
                    m(store(54), t, "minecraft:generic_9x6", Src::Two(first, second))
                }
            }
        }
        _ => None,
    }
}

/// Blocks whose opener counters an opened window changes.
pub(super) fn lid_blocks(pos: BlockPos, src: Src) -> Vec<BlockPos> {
    match src {
        Src::Two(a, b) => vec![a, b],
        _ => vec![pos],
    }
}

static RNG: AtomicU64 = AtomicU64::new(0x2545_F491_4F6C_DD1D);

/// Uniform in [0, 1).
fn rand() -> f64 {
    let mut z = RNG.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed).wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64
}

fn rand_int(n: u32) -> u32 {
    ((rand() * n as f64) as u32).min(n.saturating_sub(1))
}

fn sound_at(g: &mut Game, name: &str, at: [f64; 3], vol: f32, pitch: f32) {
    super::track::sound_near(g, &format!("minecraft:{name}"), 4, at, vol, pitch, None);
}

fn block_event(g: &mut Game, p: BlockPos, block: u16, a: u8, b: u8) {
    use rine_protocol::Writer;
    let f = out::frame(rine_protocol::frame::packet(rine_protocol::ids::play::C_BLOCK_EVENT, |w| {
        w.w_pos(p);
        w.w_u8(a);
        w.w_u8(b);
        w.w_varint(block as i32);
    }));
    g.send_chunk_viewers(ChunkPos::new(p.x >> 4, p.z >> 4), &f);
}

/// `ContainerOpenersCounter` callbacks for one block: open / close sound on
/// the first opener and the last closer, the lid block event on every
/// change, the barrel `open` property.
pub fn lid(g: &mut Game, p: BlockPos, before: usize, after: usize) {
    if before == after {
        return;
    }
    let state = g.world.get_block(p.x, p.y, p.z);
    let name = short(state);
    let b = blocks();
    let center = [p.x as f64 + 0.5, p.y as f64 + 0.5, p.z as f64 + 0.5];
    let opening = before == 0 && after > 0;
    let closing = before > 0 && after == 0;
    let pitch = || (rand() * 0.1 + 0.9) as f32;
    if is_chest(name) {
        // `ChestBlockEntity.playSound`: the LEFT half is silent, the RIGHT half
        // plays between both halves
        if (opening || closing) && b.get_prop(state, "type") != Some("left") {
            let mut at = center;
            if b.get_prop(state, "type") == Some("right") {
                if let Some(d) = connected_dir(state) {
                    at[0] += d[0] as f64 * 0.5;
                    at[2] += d[2] as f64 * 0.5;
                }
            }
            let s = if opening { "block.chest.open" } else { "block.chest.close" };
            sound_at(g, s, at, 0.5, pitch());
        }
        block_event(g, p, b.block_of(state).id as u16, 1, after.min(255) as u8);
    } else if name == "ender_chest" {
        if opening || closing {
            let s = if opening { "block.ender_chest.open" } else { "block.ender_chest.close" };
            sound_at(g, s, center, 0.5, pitch());
        }
        block_event(g, p, b.block_of(state).id as u16, 1, after.min(255) as u8);
    } else if name.ends_with("shulker_box") {
        if opening || closing {
            let s = if opening { "block.shulker_box.open" } else { "block.shulker_box.close" };
            sound_at(g, s, center, 0.5, pitch());
        }
        block_event(g, p, b.block_of(state).id as u16, 1, after.min(255) as u8);
    } else if name == "barrel" && (opening || closing) {
        let f = dir_of(b.get_prop(state, "facing").unwrap_or("north"));
        let at = [center[0] + f[0] as f64 * 0.5, center[1] + f[1] as f64 * 0.5, center[2] + f[2] as f64 * 0.5];
        let s = if opening { "block.barrel.open" } else { "block.barrel.close" };
        sound_at(g, s, at, 0.5, pitch());
        if let Some(ns) = b.with_prop(state, "open", if opening { "true" } else { "false" }) {
            g.world.set_block(p, ns);
        }
    }
}

// ------------------------------------------------------------------ NBT

/// Loads the containers of a freshly loaded chunk into the typed state.
pub fn chunk_loaded(g: &mut Game, cp: ChunkPos) {
    let Some(slot) = g.world.chunks.get(&cp) else { return };
    let ch = &slot.chunk;
    if ch.block_entities.is_empty() {
        return;
    }
    let mut st = lock_state();
    for be in &ch.block_entities {
        let pos = blockent::pos_of(ch, be);
        let state = ch.get(be.x as i32, be.y as i32, be.z as i32);
        let name = short(state);
        let nbt = be.nbt.as_ref();
        if let Some((n, _)) = store_size(name) {
            let items = nbt.and_then(|t| t.get("Items")).map(|t| blockent::items_from_tag(t, n)).unwrap_or_else(|| vec![Stack::EMPTY; n]);
            st.chests.insert(pos, items);
            if name == "hopper" {
                let cd = nbt.and_then(|t| blockent::int_of(t, "TransferCooldown")).unwrap_or(-1);
                add_hopper(&mut st, pos, Hopper { cooldown: cd, ticked: 0 });
            }
        } else if let Some(fk) = furnace_kind(name) {
            let mut f = Furnace::new(fk);
            if let Some(t) = nbt {
                if let Some(items) = t.get("Items") {
                    let v = blockent::items_from_tag(items, 3);
                    f.items.clone_from_slice(&v);
                }
                f.burn_left = blockent::int_of(t, "lit_time_remaining").unwrap_or(0);
                f.burn_total = blockent::int_of(t, "lit_total_time").unwrap_or(0);
                f.cook = blockent::int_of(t, "cooking_time_spent").unwrap_or(0);
                f.cook_total = blockent::int_of(t, "cooking_total_time").unwrap_or(0);
            }
            if f.burn_left > 0 || f.items.iter().any(|s| !s.is_empty()) {
                st.furnaces.insert(pos, f);
            }
        }
    }
}

pub(super) fn add_hopper(st: &mut State, pos: BlockPos, h: Hopper) {
    if st.hoppers.insert(pos, h).is_none() {
        st.hopper_order.push(pos);
    }
}

/// Narrow chunk lookup interface so `blockinv` flushes dirty containers without
/// depending on `World`.
pub trait ChunkAccess {
    fn chunk_mut(&mut self, cp: ChunkPos) -> Option<&mut rine_world::chunk::Chunk>;
}

/// Writes changed containers into their chunks' block entity NBT.
pub(super) fn flush<W: ChunkAccess>(st: &mut State, world: &mut W) {
    if st.dirty.is_empty() {
        return;
    }
    let dirty: Vec<BlockPos> = st.dirty.drain().collect();
    for pos in dirty {
        let Some(ch) = world.chunk_mut(ChunkPos::new(pos.x >> 4, pos.z >> 4)) else { continue };
        let state = ch.get(pos.x & 15, pos.y, pos.z & 15);
        let ty = blockent::type_of_block(blocks().block_of(state).id);
        let Some(ty) = ty else { continue };
        if blockent::find(ch, pos).is_none() {
            ch.block_entities.push(rine_world::chunk::BlockEntity { x: (pos.x & 15) as u8, y: pos.y as i16, z: (pos.z & 15) as u8, type_id: ty, nbt: None });
        }
        let be = blockent::find_mut(ch, pos).unwrap();
        let mut t = be.nbt.take().unwrap_or_else(Tag::compound);
        if let Some(items) = st.chests.get(&pos) {
            blockent::put(&mut t, "Items", blockent::items_tag(items));
            if let Some(h) = st.hoppers.get(&pos) {
                blockent::put(&mut t, "TransferCooldown", Tag::Int(h.cooldown));
            }
        } else if let Some(f) = st.furnaces.get(&pos) {
            blockent::put(&mut t, "Items", blockent::items_tag(&f.items));
            blockent::put(&mut t, "lit_time_remaining", Tag::Int(f.burn_left));
            blockent::put(&mut t, "lit_total_time", Tag::Int(f.burn_total));
            blockent::put(&mut t, "cooking_time_spent", Tag::Int(f.cook));
            blockent::put(&mut t, "cooking_total_time", Tag::Int(f.cook_total));
        } else if store_size(short(state)).is_some() || furnace_kind(short(state)).is_some() {
            blockent::put(&mut t, "Items", Tag::List(Vec::new()));
        }
        be.nbt = Some(t);
        ch.dirty = true;
    }
}

/// Before a chunk is saved and dropped: write its containers, then forget them.
pub fn chunk_unloading<W: ChunkAccess>(world: &mut W, cp: ChunkPos) {
    let mut st = lock_state();
    flush(&mut st, world);
    let inside = |p: &BlockPos| (p.x >> 4) == cp.x && (p.z >> 4) == cp.z;
    st.chests.retain(|p, _| !inside(p));
    st.furnaces.retain(|p, _| !inside(p));
    st.hoppers.retain(|p, _| !inside(p));
    st.hopper_order.retain(|p| !inside(p));
}

/// Before every chunk is saved.
pub fn flush_all<W: ChunkAccess>(world: &mut W) {
    let mut st = lock_state();
    flush(&mut st, world);
}

// ------------------------------------------------------------------ hoppers

/// A container a hopper or dropper can move items into or out of
/// (`HopperBlockEntity.getContainerAt`).
#[derive(Clone, Copy)]
enum Ct {
    /// Plain slots (`n` total); `shulker` refuses shulker boxes; `hopper`
    /// when it is a hopper (its cooldown reacts to inserts).
    Store { src: Src, n: usize, shulker: bool, hopper: Option<BlockPos> },
    /// A furnace (a WorldlyContainer).
    Furnace(BlockPos),
}

fn container_at(g: &Game, st: &mut State, pos: BlockPos) -> Option<Ct> {
    if !g.world.is_loaded(pos.x, pos.z) {
        return None;
    }
    let state = g.world.get_block(pos.x, pos.y, pos.z);
    let info = inv_state(state);
    match info.kind {
        CKind::Store { n, shulker, hopper, chest } => {
            let n = n as usize;
            if chest {
                if let Some((p, _)) = chest_partner_live(g, pos, state) {
                    let (a, b) = if info.chest_type == 3 { (pos, p) } else { (p, pos) };
                    st.chests.entry(a).or_insert_with(|| vec![Stack::EMPTY; 27]);
                    st.chests.entry(b).or_insert_with(|| vec![Stack::EMPTY; 27]);
                    return Some(Ct::Store { src: Src::Two(a, b), n: 54, shulker: false, hopper: None });
                }
            }
            st.chests.entry(pos).or_insert_with(|| vec![Stack::EMPTY; n]);
            let hopper = hopper.then_some(pos);
            if let Some(h) = hopper {
                if !st.hoppers.contains_key(&h) {
                    add_hopper(st, h, Hopper { cooldown: -1, ticked: 0 });
                }
            }
            Some(Ct::Store { src: Src::One(pos), n, shulker, hopper })
        }
        CKind::Furnace(fk) => {
            st.furnaces.entry(pos).or_insert_with(|| Furnace::new(fk));
            Some(Ct::Furnace(pos))
        }
        CKind::None => None,
    }
}

/// Copies container slots into `buf` (up to 54 slots) with zero heap allocation.
fn ct_read<'a>(st: &State, c: Ct, buf: &'a mut [Stack; 54]) -> &'a [Stack] {
    match c {
        Ct::Store { src: Src::One(p), n, .. } => {
            let n = n.min(54);
            buf[..n].fill(Stack::EMPTY);
            if let Some(v) = st.chests.get(&p) {
                let copy = v.len().min(n);
                buf[..copy].clone_from_slice(&v[..copy]);
            }
            &buf[..n]
        }
        Ct::Store { src: Src::Two(a, b), n, .. } => {
            let n = n.min(54);
            let h = n / 2;
            buf[..n].fill(Stack::EMPTY);
            if let Some(v) = st.chests.get(&a) {
                let copy = v.len().min(h);
                buf[..copy].clone_from_slice(&v[..copy]);
            }
            if let Some(v) = st.chests.get(&b) {
                let copy = v.len().min(n - h);
                buf[h..h + copy].clone_from_slice(&v[..copy]);
            }
            &buf[..n]
        }
        Ct::Store { src: Src::Ender(u), n, .. } => {
            let n = n.min(54);
            buf[..n].fill(Stack::EMPTY);
            if let Some(v) = st.ender.get(&u) {
                let copy = v.len().min(n);
                buf[..copy].clone_from_slice(&v[..copy]);
            }
            &buf[..n]
        }
        Ct::Store { src: Src::None, .. } => &buf[..0],
        Ct::Furnace(p) => {
            buf[..3].fill(Stack::EMPTY);
            if let Some(f) = st.furnaces.get(&p) {
                buf[..3].clone_from_slice(&f.items);
            }
            &buf[..3]
        }
    }
}

fn ct_blocks(c: Ct) -> ([BlockPos; 2], usize) {
    match c {
        Ct::Store { src: Src::One(p), .. } | Ct::Furnace(p) => ([p, p], 1),
        Ct::Store { src: Src::Two(a, b), .. } => ([a, b], 2),
        Ct::Store { .. } => ([BlockPos::default(); 2], 0),
    }
}

fn dir_index(d: [i32; 3]) -> u8 {
    match d {
        [0, -1, 0] => 0,
        [0, 1, 0] => 1,
        _ => 2,
    }
}

enum SlotsIter {
    Fixed(&'static [usize], usize),
    Range(std::ops::Range<usize>),
}

impl Iterator for SlotsIter {
    type Item = usize;
    #[inline]
    fn next(&mut self) -> Option<usize> {
        match self {
            SlotsIter::Fixed(s, i) => {
                let v = *s.get(*i)?;
                *i += 1;
                Some(v)
            }
            SlotsIter::Range(r) => r.next(),
        }
    }
}

/// `getSlots(container, face)`: WorldlyContainer faces for furnaces.
fn slots_for(c: Ct, len: usize, face: Option<u8>) -> SlotsIter {
    match (c, face) {
        (Ct::Furnace(_), Some(0)) => SlotsIter::Fixed(&[2, 1], 0),
        (Ct::Furnace(_), Some(1)) => SlotsIter::Fixed(&[0], 0),
        (Ct::Furnace(_), Some(_)) => SlotsIter::Fixed(&[1], 0),
        _ => SlotsIter::Range(0..len),
    }
}

#[inline]
fn is_shulker_item(item: u32) -> bool {
    lut().shulker_item.get(item as usize).copied().unwrap_or(false)
}

/// `canPlaceItem` + `canPlaceItemThroughFace`.
fn can_place(c: Ct, items: &[Stack], slot: usize, item: u32, face: Option<u8>) -> bool {
    match c {
        Ct::Store { shulker, .. } => !(shulker && face.is_some() && is_shulker_item(item)),
        Ct::Furnace(_) => {
            if slot == 2 {
                false
            } else if slot != 1 {
                true
            } else {
                let l = lut();
                containers::is_fuel(item) || (item == l.bucket_id && items[1].item != l.bucket_id)
            }
        }
    }
}

/// `canTakeItemThroughFace` (the hopper always pulls from below the source: DOWN).
fn can_take(c: Ct, slot: usize, item: u32) -> bool {
    match c {
        Ct::Furnace(_) => {
            let l = lut();
            slot != 1 || item == l.water_bucket_id || item == l.bucket_id
        }
        _ => true,
    }
}

fn same(a: &Stack, b: &Stack) -> bool {
    a.same_kind(b)
}

fn mutate_slice(c: Ct, slot: usize, new_stack: Stack, st: &mut State) {
    match c {
        Ct::Store { src: Src::One(p), .. } => {
            if let Some(v) = st.chests.get_mut(&p) {
                if let Some(s) = v.get_mut(slot) {
                    *s = new_stack;
                }
            }
            st.dirty.insert(p);
        }
        Ct::Store { src: Src::Two(a, b), n, .. } => {
            let h = n / 2;
            let (target, local) = if slot < h { (a, slot) } else { (b, slot - h) };
            if let Some(v) = st.chests.get_mut(&target) {
                if let Some(s) = v.get_mut(local) {
                    *s = new_stack;
                }
            }
            st.dirty.insert(target);
        }
        Ct::Store { src: Src::Ender(u), .. } => {
            if let Some(v) = st.ender.get_mut(&u) {
                if let Some(s) = v.get_mut(slot) {
                    *s = new_stack;
                }
            }
        }
        Ct::Store { src: Src::None, .. } => {}
        Ct::Furnace(p) => {
            if let Some(f) = st.furnaces.get_mut(&p) {
                if slot < 3 {
                    f.items[slot] = new_stack;
                }
            }
            st.dirty.insert(p);
        }
    }
}

/// `HopperBlockEntity.tryMoveInItem` over `addItem`'s slot order. Returns
/// what is left of `stack`; `from` is the hopper the item comes from.
fn add_item(st: &mut State, now: u64, from: Option<BlockPos>, c: Ct, mut stack: Stack, face: Option<u8>) -> Stack {
    let mut buf = [Stack::EMPTY; 54];
    let len = {
        let items = ct_read(st, c, &mut buf);
        items.len()
    };
    let mut was_empty = buf[..len].iter().all(|s| s.is_empty());
    for slot in slots_for(c, len, face) {
        if stack.is_empty() {
            break;
        }
        if !can_place(c, &buf[..len], slot, stack.item, face) {
            continue;
        }
        let mut success = false;
        if buf[slot].is_empty() {
            buf[slot] = stack;
            stack = Stack::EMPTY;
            success = true;
        } else if buf[slot].count <= max_stack(buf[slot].item) && same(&buf[slot], &stack) {
            let space = max_stack(stack.item) - buf[slot].count;
            let n = stack.count.min(space).max(0);
            stack.count -= n;
            buf[slot].count += n;
            if stack.count <= 0 {
                stack = Stack::EMPTY;
            }
            success = n > 0;
        }
        if success {
            mutate_slice(c, slot, buf[slot].clone(), st);
            if let Ct::Store { hopper: Some(h), .. } = c {
                if was_empty {
                    let ticked = st.hoppers.get(&h).map(|x| x.ticked).unwrap_or(0);
                    let skip = from.and_then(|f| st.hoppers.get(&f)).is_some_and(|fh| ticked >= fh.ticked) as i32;
                    if let Some(x) = st.hoppers.get_mut(&h) {
                        x.cooldown = 8 - skip;
                    }
                }
            }
            was_empty = false;
        }
    }
    let _ = now;
    stack
}

fn is_full(st: &State, c: Ct, face: Option<u8>) -> bool {
    let mut buf = [Stack::EMPTY; 54];
    let items = ct_read(st, c, &mut buf);
    slots_for(c, items.len(), face).all(|i| items[i].count >= max_stack(items[i].item) && !items[i].is_empty())
}

/// Per-tick hopper work (`HopperBlockEntity.pushItemsTick` for each hopper,
/// in the order they were loaded / placed).
pub(super) fn tick_hoppers(g: &mut Game, st: &mut State, changed: &mut Vec<BlockPos>) {
    if st.hoppers.is_empty() {
        return;
    }
    let now = g.tick;
    let n_hoppers = st.hopper_order.len();
    let mut items_index: Option<Vec<((i32, i32), usize)>> = None;
    let mut cand: Vec<usize> = Vec::with_capacity(16);
    for idx in 0..n_hoppers {
        let pos = st.hopper_order[idx];
        if !g.world.is_loaded(pos.x, pos.z) {
            continue;
        }
        let state = g.world.get_block(pos.x, pos.y, pos.z);
        let info = inv_state(state);
        if !matches!(info.kind, CKind::Store { hopper: true, .. }) {
            continue;
        }
        let Some(h) = st.hoppers.get_mut(&pos) else { continue };
        h.cooldown -= 1;
        h.ticked = now;
        if h.cooldown > 0 {
            continue;
        }
        h.cooldown = 0;
        // tryMoveItems
        if !info.hopper_enabled {
            continue;
        }
        let (has_any, full) = {
            let mine = st.chests.entry(pos).or_insert_with(|| vec![Stack::EMPTY; 5]);
            (
                mine.iter().any(|s| !s.is_empty()),
                mine.iter().all(|s| !s.is_empty() && s.count == max_stack(s.item)),
            )
        };
        let me = Ct::Store { src: Src::One(pos), n: 5, shulker: false, hopper: Some(pos) };
        let mut moved = false;
        if has_any {
            moved = eject(g, st, now, pos, info.facing, me, changed);
        }
        let full = if moved {
            st.chests.get(&pos).is_some_and(|mine| mine.iter().all(|s| !s.is_empty() && s.count == max_stack(s.item)))
        } else {
            full
        };
        if !full {
            moved |= suck(g, st, now, pos, me, &mut items_index, &mut cand, changed);
        }
        if moved {
            if let Some(h) = st.hoppers.get_mut(&pos) {
                h.cooldown = 8;
            }
            st.dirty.insert(pos);
            changed.push(pos);
        }
    }
}

/// `ejectItems`: one item into the container the hopper faces.
fn eject(g: &Game, st: &mut State, now: u64, pos: BlockPos, f: [i32; 3], _me: Ct, changed: &mut Vec<BlockPos>) -> bool {
    let Some(target) = container_at(g, st, rel(pos, f)) else { return false };
    let face = Some(dir_index([-f[0], -f[1], -f[2]]));
    if is_full(st, target, face) {
        return false;
    }
    let mut mine = [Stack::EMPTY; 5];
    if let Some(v) = st.chests.get(&pos) {
        for (dst, src) in mine.iter_mut().zip(v.iter()) {
            *dst = src.clone();
        }
    }
    for (slot, s) in mine.iter().enumerate() {
        if s.is_empty() {
            continue;
        }
        let left = add_item(st, now, Some(pos), target, s.with_count(1), face);
        if left.is_empty() {
            if let Some(v) = st.chests.get_mut(&pos) {
                if let Some(cur) = v.get_mut(slot) {
                    cur.count -= 1;
                    if cur.count <= 0 {
                        *cur = Stack::EMPTY;
                    }
                }
            }
            let (bs, bn) = ct_blocks(target);
            changed.extend_from_slice(&bs[..bn]);
            return true;
        }
    }
    false
}

/// `suckInItems`: from the container above, else item entities.
fn suck(
    g: &mut Game,
    st: &mut State,
    now: u64,
    pos: BlockPos,
    me: Ct,
    index: &mut Option<Vec<((i32, i32), usize)>>,
    cand: &mut Vec<usize>,
    changed: &mut Vec<BlockPos>,
) -> bool {
    let above = pos.offset(0, 1, 0);
    if let Some(src) = container_at(g, st, above) {
        let mut buf = [Stack::EMPTY; 54];
        let len = ct_read(st, src, &mut buf).len();
        for slot in slots_for(src, len, Some(0)) {
            let s = buf[slot].clone();
            if s.is_empty() || !can_take(src, slot, s.item) {
                continue;
            }
            let left = add_item(st, now, None, me, s.with_count(1), None);
            if left.is_empty() {
                let mut next = s;
                next.count -= 1;
                if next.count <= 0 {
                    next = Stack::EMPTY;
                }
                mutate_slice(src, slot, next, st);
                let (bs, bn) = ct_blocks(src);
                changed.extend_from_slice(&bs[..bn]);
                return true;
            }
        }
        return false;
    }
    let ast = g.world.get_block(above.x, above.y, above.z);
    let binfo = blocks().state(ast);
    if binfo.flags & flag::FULL_CUBE != 0 && !inv_state(ast).does_not_block_hoppers {
        return false;
    }
    let idx = index.get_or_insert_with(|| {
        let mut v: Vec<((i32, i32), usize)> = Vec::new();
        for (i, e) in g.entities.list.iter().enumerate() {
            if !e.removed && matches!(e.kind, Kind::Item { .. }) {
                v.push(((e.pos[0].floor() as i32, e.pos[2].floor() as i32), i));
            }
        }
        v.sort_unstable();
        v
    });
    if idx.is_empty() {
        return false;
    }
    // suck box: x/z of the block, y from 11/16 to 2 blocks above the hopper;
    // item boxes are 0.25 wide and 0.25 tall
    let (minx, maxx) = (pos.x as f64, pos.x as f64 + 1.0);
    let (miny, maxy) = (pos.y as f64 + 11.0 / 16.0, pos.y as f64 + 2.0);
    let (minz, maxz) = (pos.z as f64, pos.z as f64 + 1.0);
    cand.clear();
    for dx in -1..=1 {
        for dz in -1..=1 {
            let key = (pos.x + dx, pos.z + dz);
            let start = idx.partition_point(|&(k, _)| k < key);
            for &(k, i) in &idx[start..] {
                if k != key {
                    break;
                }
                cand.push(i);
            }
        }
    }
    cand.sort_unstable();
    for &i in cand.iter() {
        let e = &g.entities.list[i];
        if e.removed {
            continue;
        }
        let Kind::Item { ref stack, .. } = e.kind else { continue };
        let (x, y, z) = (e.pos[0], e.pos[1], e.pos[2]);
        let inside = x - 0.125 < maxx && x + 0.125 > minx && y < maxy && y + 0.25 > miny && z - 0.125 < maxz && z + 0.125 > minz;
        if !inside {
            continue;
        }
        let orig_count = stack.count;
        let left = add_item(st, now, None, me, stack.clone(), None);
        let eid = e.eid;
        let ent = &mut g.entities.list[i];
        if left.is_empty() {
            ent.removed = true;
            return true;
        }
        if left.count != orig_count {
            let pd = match ent.kind { Kind::Item { pickup_delay, .. } => pickup_delay, _ => 0 };
            g.entities.extra.push((eid, out::frame(out::Meta::new(eid).item(8, &left).finish())));
            ent.kind = Kind::Item { stack: left, pickup_delay: pd };
        }
    }
    false
}

// ------------------------------------------------------------------ dispensers

/// `DispenserBlock.dispenseFrom` / `DropperBlock.dispenseFrom`.
pub fn dispense(g: &mut Game, pos: BlockPos, state: u16) {
    let name = short(state);
    let mut st = lock_state();
    st.chests.entry(pos).or_insert_with(|| vec![Stack::EMPTY; 9]);
    let items = st.chests.get(&pos).cloned().unwrap_or_default();
    // getRandomSlot: reservoir sampling over the non-empty slots
    let mut pick: i32 = -1;
    let mut seen = 1u32;
    for (i, s) in items.iter().enumerate() {
        if !s.is_empty() {
            if rand_int(seen) == 0 {
                pick = i as i32;
            }
            seen += 1;
        }
    }
    if pick < 0 {
        drop(st);
        let f = out::frame(out::level_event(1001, pos, 0));
        g.send_chunk_viewers(ChunkPos::new(pos.x >> 4, pos.z >> 4), &f);
        return;
    }
    let slot = pick as usize;
    let stack = items[slot].clone();
    let facing = blocks().get_prop(state, "facing").unwrap_or("north");
    let f = dir_of(facing);
    let mut changed: Vec<BlockPos> = vec![pos];
    let remaining = if name == "dropper" {
        match container_at(g, &mut st, rel(pos, f)) {
            Some(into) => {
                let face = Some(dir_index([-f[0], -f[1], -f[2]]));
                let left = add_item(&mut st, g.tick, None, into, stack.with_count(1), face);
                if left.is_empty() {
                    let (bs, bn) = ct_blocks(into);
                    changed.extend_from_slice(&bs[..bn]);
                    let mut r = stack;
                    r.count -= 1;
                    r
                } else {
                    stack
                }
            }
            None => {
                drop_one(g, pos, f, stack.clone());
                let mut r = stack;
                r.count -= 1;
                r
            }
        }
    } else if let Some(ty) = super::entity_data::spawn_egg_entity_type(&stack) {
        // `SpawnEggItemBehavior`: spawn mob in front of the dispenser
        let at_blk = rel(pos, f);
        let at = [at_blk.x as f64 + 0.5, at_blk.y as f64, at_blk.z as f64 + 0.5];
        drop(st);
        let spawned = g.spawn_from_egg(ty, at, &stack, false, false).is_some();
        let ev = out::frame(out::level_event(if spawned { 1000 } else { 1001 }, pos, 0));
        g.send_chunk_viewers(ChunkPos::new(pos.x >> 4, pos.z >> 4), &ev);
        st = lock_state();
        let mut r = stack;
        if spawned { r.count -= 1; }
        r
    } else if matches!(
        crate::item_use::kind(stack.item),
        crate::item_use::ItemUseKind::FireworkRocket
            | crate::item_use::ItemUseKind::WindCharge
            | crate::item_use::ItemUseKind::ExperienceBottle
            | crate::item_use::ItemUseKind::SplashPotion
            | crate::item_use::ItemUseKind::LingeringPotion
    ) || crate::combat_data::item(stack.item).is_snowball()
        || crate::combat_data::item(stack.item).is_egg()
    {
        let at = [pos.x as f64 + 0.5 + 0.7 * f[0] as f64, pos.y as f64 + 0.5 + 0.7 * f[1] as f64, pos.z as f64 + 0.5 + 0.7 * f[2] as f64];
        let seed = g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (pos.x as u64);
        let (yaw, pitch) = match f {
            [0, 1, 0] => (0.0f32, -90.0f32),
            [0, -1, 0] => (0.0, 90.0),
            [0, 0, -1] => (180.0, 0.0),
            [0, 0, 1] => (0.0, 0.0),
            [-1, 0, 0] => (90.0, 0.0),
            _ => (-90.0, 0.0),
        };
        let uk = crate::item_use::kind(stack.item);
        drop(st);
        let ev_id = match uk {
            crate::item_use::ItemUseKind::FireworkRocket => {
                let vel = [f[0] as f64 * 0.5, f[1] as f64 * 0.5, f[2] as f64 * 0.5];
                super::entity_data::spawn_firework_rocket(&mut g.entities, &mut g.next_eid, 0, at, vel, &stack, None, true, seed);
                1004
            }
            crate::item_use::ItemUseKind::WindCharge => {
                let vel = [f[0] as f64 * 1.5, f[1] as f64 * 1.5, f[2] as f64 * 1.5];
                super::entity_data::spawn_hurting_proj(&mut g.entities, &mut g.next_eid, super::projectile::HurtingProjKind::WindCharge, 0, at, vel);
                1051
            }
            _ => {
                let (tk, spd, meta_item) = match uk {
                    crate::item_use::ItemUseKind::ExperienceBottle => (super::entity::ThrowableKind::ExperienceBottle, 1.375f32, false),
                    crate::item_use::ItemUseKind::SplashPotion => (super::entity::ThrowableKind::SplashPotion { effect: crate::item_use::potion_effect_code(&stack) }, 1.375, true),
                    crate::item_use::ItemUseKind::LingeringPotion => (super::entity::ThrowableKind::LingeringPotion { effect: crate::item_use::potion_effect_code(&stack) }, 1.375, true),
                    _ if crate::combat_data::item(stack.item).is_snowball() => (super::entity::ThrowableKind::Snowball, 1.1, false),
                    _ => (super::entity::ThrowableKind::Egg, 1.1, false),
                };
                let ms = meta_item.then(|| stack.with_count(1));
                super::entity_data::spawn_throwable_with(&mut g.entities, &mut g.next_eid, tk, 0, at, yaw, pitch, 0.0, spd, [0.0; 3], true, ms.as_ref(), seed);
                1002
            }
        };
        let ev = out::frame(out::level_event(ev_id, pos, 0));
        g.send_chunk_viewers(ChunkPos::new(pos.x >> 4, pos.z >> 4), &ev);
        st = lock_state();
        let mut r = stack;
        r.count -= 1;
        r
    } else {
        // dispenser: items without a special behaviour are dropped
        drop_one(g, pos, f, stack.clone());
        let mut r = stack;
        r.count -= 1;
        r
    };
    let mut v = st.chests.get(&pos).cloned().unwrap_or_default();
    if slot < v.len() {
        v[slot] = if remaining.count > 0 { remaining } else { Stack::EMPTY };
    }
    st.chests.insert(pos, v);
    st.dirty.insert(pos);
    for p in &changed {
        containers::refresh_viewers(g, &mut st, *p);
    }
    drop(st);
    for p in changed {
        super::redstone::container_changed(&mut g.world, p);
    }
}

/// `DefaultDispenseItemBehavior`: one item flies out of the front, with the
/// dispense sound (1000) and smoke (2000).
fn drop_one(g: &mut Game, pos: BlockPos, f: [i32; 3], stack: Stack) {
    let mut at = [pos.x as f64 + 0.5 + 0.7 * f[0] as f64, pos.y as f64 + 0.5 + 0.7 * f[1] as f64, pos.z as f64 + 0.5 + 0.7 * f[2] as f64];
    at[1] -= if f[1] != 0 { 0.125 } else { 0.15625 };
    let pow = rand() * 0.1 + 0.2;
    let spread = 0.0172275 * 6.0;
    let tri = |m: f64| m + spread * (rand() - rand());
    let vel = [tri(f[0] as f64 * pow), tri(0.2), tri(f[2] as f64 * pow)];
    entity::spawn_item(g, at, vel, stack.with_count(1), 0);
    let c = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let snd = out::frame(out::level_event(1000, pos, 0));
    g.send_chunk_viewers(c, &snd);
    let d3 = match f {
        [0, -1, 0] => 0,
        [0, 1, 0] => 1,
        [0, 0, -1] => 2,
        [0, 0, 1] => 3,
        [-1, 0, 0] => 4,
        _ => 5,
    };
    let smoke = out::frame(out::level_event(2000, pos, d3));
    g.send_chunk_viewers(c, &smoke);
}

// ------------------------------------------------------------------ chests

/// `ChestBlock.getStateForPlacement`: joins a single chest of the same kind
/// beside the new one (sneaking on a side face picks that chest).
pub fn chest_placement(g: &Game, state: u16, pos: BlockPos, clicked_face: u8, sneaking: bool) -> u16 {
    let b = blocks();
    let name = short(state);
    if !is_chest(name) {
        return state;
    }
    let block = b.block_of(state).id;
    let facing = dir_of(b.get_prop(state, "facing").unwrap_or("north"));
    let cand = |d: [i32; 3]| -> Option<[i32; 3]> {
        let p = rel(pos, d);
        let s = g.world.get_block(p.x, p.y, p.z);
        (b.block_of(s).id == block && b.get_prop(s, "type") == Some("single")).then(|| dir_of(b.get_prop(s, "facing").unwrap_or("north")))
    };
    let face_dir = [[0, -1, 0], [0, 1, 0], [0, 0, -1], [0, 0, 1], [-1, 0, 0], [1, 0, 0]][clicked_face.min(5) as usize];
    let mut ty = "single";
    let mut fac = facing;
    if clicked_face >= 2 && sneaking {
        // the chest that was clicked is at -face_dir
        let toward = [-face_dir[0], -face_dir[1], -face_dir[2]];
        if let Some(nf) = cand(toward) {
            let horizontal_axis_differs = (nf[0] != 0) != (face_dir[0] != 0);
            if horizontal_axis_differs {
                fac = nf;
                let ccw = [fac[2], 0, -fac[0]];
                ty = if ccw == toward { "right" } else { "left" };
            }
        }
    }
    if ty == "single" && !sneaking {
        let cw = [-fac[2], 0, fac[0]];
        let ccw = [fac[2], 0, -fac[0]];
        if cand(cw) == Some(fac) {
            ty = "left";
        } else if cand(ccw) == Some(fac) {
            ty = "right";
        }
    }
    let fname = match fac {
        [0, 0, -1] => "north",
        [0, 0, 1] => "south",
        [-1, 0, 0] => "west",
        _ => "east",
    };
    let s = b.with_prop(state, "facing", fname).unwrap_or(state);
    b.with_prop(s, "type", ty).unwrap_or(s)
}

/// `ChestBlock.updateShape` for every horizontal neighbour at once: a single
/// chest joins a half that points at it, a half whose partner is gone turns
/// single. Returns the new state when it changes.
pub fn chest_update(g: &Game, pos: BlockPos, state: u16) -> Option<u16> {
    let b = blocks();
    if !is_chest(short(state)) {
        return None;
    }
    let block = b.block_of(state).id;
    let ty = b.get_prop(state, "type")?;
    if ty == "single" {
        for d in [[0, 0, -1], [0, 0, 1], [-1, 0, 0], [1, 0, 0]] {
            let p = rel(pos, d);
            let s = g.world.get_block(p.x, p.y, p.z);
            if b.block_of(s).id != block {
                continue;
            }
            let nt = b.get_prop(s, "type")?;
            if nt != "single" && b.get_prop(s, "facing") == b.get_prop(state, "facing") && connected_dir(s) == Some([-d[0], 0, -d[2]]) {
                return b.with_prop(state, "type", if nt == "left" { "right" } else { "left" });
            }
        }
        None
    } else {
        let d = connected_dir(state)?;
        let p = rel(pos, d);
        let s = g.world.get_block(p.x, p.y, p.z);
        (b.block_of(s).id != block).then(|| b.with_prop(state, "type", "single")).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::containers;
    use crate::game::redstone::game_tests::setup;

    fn st(s: &str) -> u16 {
        rine_data::get().blocks.parse_state(s).unwrap_or_else(|| panic!("state {s}"))
    }
    fn put(g: &mut Game, p: BlockPos, s: &str) {
        g.world.set_block(p, st(s));
    }
    fn ticks(g: &mut Game, n: u32) {
        for _ in 0..n {
            g.do_tick();
        }
    }
    fn item(n: &str) -> u32 {
        crate::game::items::id(n).unwrap()
    }
    fn count(g: &Game, p: BlockPos) -> i32 {
        let _ = g;
        containers::block_items(p).map(|v| v.iter().map(|s| s.count).sum()).unwrap_or(0)
    }
    /// Each test uses its own spot: the typed container state is one table
    /// for the process, shared by tests running in parallel.
    fn base(g: &mut Game, k: i32) -> BlockPos {
        let o = BlockPos::new(g.spawn[0] as i32 - 4 + 4 * k, 200, g.spawn[2] as i32 - 4);
        for x in -3..=6 {
            for z in -3..=6 {
                put(g, o.offset(x, -1, z), "stone");
            }
        }
        ticks(g, 1);
        o
    }

    #[test]
    fn hopper_moves_one_item_every_8_ticks() {
        let mut g = setup("hopper");
        let o = base(&mut g, 0);
        let (top, hop, bottom) = (o.offset(0, 2, 0), o.offset(0, 1, 0), o);
        put(&mut g, bottom, "chest");
        put(&mut g, hop, "hopper[facing=down]");
        put(&mut g, top, "chest");
        ticks(&mut g, 1);
        let mut v = vec![Stack::EMPTY; 27];
        v[0] = Stack::new(item("cobblestone"), 10);
        containers::set_block_items(&mut g, top, v);
        // first pull right away, then the hopper pushes and pulls every 8 ticks
        ticks(&mut g, 1);
        assert_eq!(count(&g, top), 9);
        assert_eq!(count(&g, hop), 1);
        ticks(&mut g, 7);
        assert_eq!(count(&g, bottom), 0, "cooldown 8");
        ticks(&mut g, 1);
        assert_eq!(count(&g, bottom), 1);
        assert_eq!(count(&g, top), 8);
        ticks(&mut g, 8 * 20);
        assert_eq!(count(&g, bottom), 10);
        assert_eq!(count(&g, top) + count(&g, hop), 0);
    }

    #[test]
    fn powered_hopper_stops() {
        let mut g = setup("hopper-off");
        let o = base(&mut g, 1);
        let (top, hop) = (o.offset(0, 1, 0), o);
        put(&mut g, hop, "hopper[facing=down]");
        put(&mut g, top, "chest");
        put(&mut g, o.offset(1, 0, 0), "redstone_block");
        ticks(&mut g, 2);
        let mut v = vec![Stack::EMPTY; 27];
        v[3] = Stack::new(item("dirt"), 5);
        containers::set_block_items(&mut g, top, v);
        ticks(&mut g, 20);
        assert_eq!(count(&g, top), 5, "a powered hopper is disabled");
    }

    #[test]
    fn dropper_feeds_the_chest_in_front_on_a_rising_edge() {
        let mut g = setup("dropper");
        let o = base(&mut g, 2);
        let (dr, chest) = (o, o.offset(1, 0, 0));
        put(&mut g, chest, "chest");
        put(&mut g, dr, "dropper[facing=east]");
        ticks(&mut g, 1);
        let mut v = vec![Stack::EMPTY; 9];
        v[4] = Stack::new(item("diamond"), 3);
        containers::set_block_items(&mut g, dr, v);
        put(&mut g, o.offset(-1, 0, 0), "redstone_block");
        ticks(&mut g, 6);
        assert_eq!(count(&g, chest), 1);
        assert_eq!(count(&g, dr), 2);
        ticks(&mut g, 10);
        assert_eq!(count(&g, chest), 1, "one item per edge");
    }

    #[test]
    fn container_items_reach_the_block_entity_nbt_and_back() {
        let mut g = setup("persist");
        let o = base(&mut g, 3);
        put(&mut g, o, "barrel");
        ticks(&mut g, 1);
        let mut v = vec![Stack::EMPTY; 27];
        v[2] = Stack::new(item("iron_ingot"), 7);
        v[26] = Stack::damaged(item("iron_pickaxe"), 1, 9);
        containers::set_block_items(&mut g, o, v.clone());
        ticks(&mut g, 1);
        let cp = ChunkPos::new(o.x >> 4, o.z >> 4);
        let nbt = blockent::find(&g.world.chunks[&cp].chunk, o).and_then(|b| b.nbt.clone()).expect("block entity");
        assert_eq!(blockent::items_from_tag(nbt.get("Items").unwrap(), 27), v);
        // forget the typed copy, then load it again from the chunk
        lock_state().chests.remove(&o);
        chunk_loaded(&mut g, cp);
        assert_eq!(containers::block_items(o).unwrap(), v);
    }

    #[test]
    fn chests_join_into_a_double_chest() {
        let mut g = setup("double");
        let o = base(&mut g, 4);
        put(&mut g, o, "chest[facing=north]");
        ticks(&mut g, 1);
        // a second north-facing chest to the east joins as the RIGHT half
        let s = chest_placement(&g, st("chest[facing=north]"), o.offset(1, 0, 0), 1, false);
        assert_eq!(blocks().get_prop(s, "type"), Some("right"));
        g.world.set_block(o.offset(1, 0, 0), s);
        ticks(&mut g, 1);
        let first = g.world.get_block(o.x, o.y, o.z);
        assert_eq!(blocks().get_prop(first, "type"), Some("left"));
        assert_eq!(chest_partner_live(&g, o, first).map(|x| x.0), Some(o.offset(1, 0, 0)));
        // removing one half turns the other single again
        put(&mut g, o.offset(1, 0, 0), "air");
        ticks(&mut g, 1);
        assert_eq!(blocks().get_prop(g.world.get_block(o.x, o.y, o.z), "type"), Some("single"));
    }

    #[test]
    #[ignore]
    fn bench_hoppers_1000() {
        let mut g = setup("hopper-bench");
        let o = base(&mut g, 5);
        for i in 0..1000i32 {
            let x = o.x + (i % 32);
            let z = o.z + (i / 32);
            let y = 180;
            g.world.set_block(BlockPos::new(x, y, z), st("chest"));
            g.world.set_block(BlockPos::new(x, y + 1, z), st("hopper[facing=down]"));
            g.world.set_block(BlockPos::new(x, y + 2, z), st("chest"));
        }
        ticks(&mut g, 2);
        for i in 0..1000i32 {
            let x = o.x + (i % 32);
            let z = o.z + (i / 32);
            let top = BlockPos::new(x, 182, z);
            let mut v = vec![Stack::EMPTY; 27];
            v[0] = Stack::new(item("cobblestone"), 64);
            containers::set_block_items(&mut g, top, v);
        }
        let start = std::time::Instant::now();
        ticks(&mut g, 200);
        let el = start.elapsed();
        println!("1000 hoppers x 200 ticks: {:?} ({:.3} ms/tick)", el, el.as_secs_f64() * 1000.0 / 200.0);
    }
}
