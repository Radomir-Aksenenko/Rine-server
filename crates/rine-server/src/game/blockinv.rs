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
use super::blocks::bookshelf::{self, Bookshelf};
use super::blocks::brewing::{self, BrewingStand};
use super::blocks::beacon::Beacon;
use super::blocks::jukebox::{self, Jukebox};
use super::blocks::campfire::Campfire;
use super::blocks::crafter::{self, Crafter};
use super::blocks::lectern::Lectern;
use super::containers::{self, lock_state, DimPos, Fk, Furnace, Lay, Src, State};
use super::entity::{self, Kind};
use crate::stack::Stack;
use super::Game;
use crate::out;
use rine_data::blocks::flag;
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use rine_protocol::BlockPos;
use rine_world::{ChunkPos, DimensionId};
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
    Bookshelf,
    Crafter,
    BrewingStand,
    Jukebox,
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
    bone_meal_id: u32,
    composter_block: u16,
    composter_levels: [u16; 9],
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
            } else if name == "chiseled_bookshelf" {
                CKind::Bookshelf
            } else if name == "crafter" { CKind::Crafter
            } else if name == "brewing_stand" { CKind::BrewingStand
            } else if name == "jukebox" { CKind::Jukebox
            } else { CKind::None };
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
        let bone_meal_id = super::items::id("bone_meal").unwrap_or(0);
        let composter_block = b.block("minecraft:composter").map_or(u16::MAX, |bi| bi.id as u16);
        let comp_def = b.default_state("minecraft:composter");
        let mut composter_levels = [comp_def; 9];
        const LVLS: [&str; 9] = ["0", "1", "2", "3", "4", "5", "6", "7", "8"];
        for (i, s) in LVLS.iter().enumerate() {
            composter_levels[i] = b.with_prop(comp_def, "level", s).unwrap_or(comp_def);
        }
        BlockInvLut { states, shulker_item, bucket_id, water_bucket_id, bone_meal_id, composter_block, composter_levels }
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

fn chest_partner_live(g: &Game, dim: DimensionId, pos: BlockPos, state: u16) -> Option<(BlockPos, u16)> {
    let info = inv_state(state);
    if info.chest_type < 2 {
        return None;
    }
    let p = rel(pos, info.chest_conn);
    let ps = g.dim_world(dim).get_block(p.x, p.y, p.z);
    let b = blocks();
    if b.state(ps).block != b.state(state).block {
        return None;
    }
    let pinfo = inv_state(ps);
    let ok = (info.chest_type == 2 && pinfo.chest_type == 3) || (info.chest_type == 3 && pinfo.chest_type == 2);
    (ok && rel(p, pinfo.chest_conn) == pos).then_some((p, ps))
}

/// `ChestBlock.isCatSittingOnChest`: checks AABB `(x, y+1, z)..(x+1, y+2, z+1)` for a sitting cat.
fn is_cat_sitting_on_chest(g: &Game, dim: DimensionId, pos: BlockPos) -> bool {
    static CAT_TY: OnceLock<u16> = OnceLock::new();
    let cat_ty = *CAT_TY.get_or_init(|| {
        rine_data::get().entities.id("cat").map_or(u16::MAX, |v| v as u16)
    });
    if cat_ty == u16::MAX {
        return false;
    }
    let (minx, maxx) = (pos.x as f64, pos.x as f64 + 1.0);
    let (miny, maxy) = (pos.y as f64 + 1.0, pos.y as f64 + 2.0);
    let (minz, maxz) = (pos.z as f64, pos.z as f64 + 1.0);
    for e in &g.entities.list {
        if e.removed || e.dim != dim {
            continue;
        }
        let Kind::Mob(ref mob) = e.kind else { continue };
        if mob.ty != cat_ty || !mob.sitting || mob.dead {
            continue;
        }
        let (w, h) = e.size();
        let hw = w * 0.5;
        if e.pos[0] + hw > minx
            && e.pos[0] - hw < maxx
            && e.pos[1] + h > miny
            && e.pos[1] < maxy
            && e.pos[2] + hw > minz
            && e.pos[2] - hw < maxz
        {
            return true;
        }
    }
    false
}

/// `ChestBlock.isChestBlockedAt`: solid conductor block above OR a sitting cat on top.
pub fn chest_blocked(g: &Game, dim: DimensionId, pos: BlockPos) -> bool {
    let above = g.dim_world(dim).get_block(pos.x, pos.y + 1, pos.z);
    super::redstone::data::conductor(above) || is_cat_sitting_on_chest(g, dim, pos)
}

/// `CustomName` of the block entity at `(dim, pos)`.
fn custom_name(g: &Game, dim: DimensionId, pos: BlockPos) -> Option<Text> {
    let slot = g.dim_world(dim).chunks.get(&ChunkPos::new(pos.x >> 4, pos.z >> 4))?;
    let t = blockent::find(&slot.chunk, pos)?.nbt.as_ref()?.get("CustomName")?;
    Some(super::cmd::select::text_from_tag(t))
}

fn title(g: &Game, dim: DimensionId, pos: BlockPos, key: &'static str) -> Text {
    custom_name(g, dim, pos).unwrap_or_else(|| Text::key(key))
}

/// The window a right click on `state` opens in `dim`.
pub(super) fn menu_for(g: &Game, slot: usize, dim: DimensionId, pos: BlockPos, state: u16) -> Option<Opened> {
    let name = short(state);
    let store = |n: u8| Lay::Store { n, shulker: false };
    let m = |lay, title, menu, src| Some(Opened::Menu(Menu { lay, title, menu, src }));
    let dp = (dim, pos);
    match name {
        "crafting_table" => m(Lay::Table, Text::key("container.crafting"), "minecraft:crafting", Src::None),
        "crafter" => m(Lay::Crafter(0), title(g, dim, pos, "container.crafter"), "minecraft:crafter_3x3", Src::One(dp)),
        "stonecutter" => m(Lay::Stonecutter(-1), Text::key("container.stonecutter"), "minecraft:stonecutter", Src::None),
        "anvil" | "chipped_anvil" | "damaged_anvil" => m(Lay::Anvil, Text::key("container.repair"), "minecraft:anvil", Src::None),
        "enchanting_table" => m(Lay::Enchanting, title(g, dim, pos, "container.enchant"), "minecraft:enchantment", Src::None),
        "grindstone" => m(Lay::Grindstone, Text::key("container.grindstone_title"), "minecraft:grindstone", Src::None),
        "smithing_table" => m(Lay::Smithing, Text::key("container.upgrade"), "minecraft:smithing", Src::None),
        "loom" => m(Lay::Loom, Text::key("container.loom"), "minecraft:loom", Src::None),
        "cartography_table" => m(Lay::Cartography, Text::key("container.cartography_table"), "minecraft:cartography_table", Src::None),
        "furnace" => m(Lay::Furnace(Fk::Furnace), title(g, dim, pos, "container.furnace"), "minecraft:furnace", Src::One(dp)),
        "smoker" => m(Lay::Furnace(Fk::Smoker), title(g, dim, pos, "container.smoker"), "minecraft:smoker", Src::One(dp)),
        "blast_furnace" => m(Lay::Furnace(Fk::Blast), title(g, dim, pos, "container.blast_furnace"), "minecraft:blast_furnace", Src::One(dp)),
        "brewing_stand" => m(Lay::BrewingStand, title(g, dim, pos, "container.brewing"), "minecraft:brewing_stand", Src::One(dp)),
        "beacon" => m(Lay::Beacon, title(g, dim, pos, "container.beacon"), "minecraft:beacon", Src::One(dp)),
        "barrel" => m(store(27), title(g, dim, pos, "container.barrel"), "minecraft:generic_9x3", Src::One(dp)),
        "dispenser" => m(store(9), title(g, dim, pos, "container.dispenser"), "minecraft:generic_3x3", Src::One(dp)),
        "dropper" => m(store(9), title(g, dim, pos, "container.dropper"), "minecraft:generic_3x3", Src::One(dp)),
        "hopper" => m(store(5), title(g, dim, pos, "container.hopper"), "minecraft:hopper", Src::One(dp)),
        "ender_chest" => {
            if chest_blocked(g, dim, pos) { return Some(Opened::Blocked); }
            let uuid = g.players.get(slot)?.as_ref()?.uuid;
            m(store(27), Text::key("container.enderchest"), "minecraft:generic_9x3", Src::Ender(uuid))
        }
        n if n.ends_with("shulker_box") => {
            // `ShulkerBoxBlock.canOpen` for a closed box: the block it opens
            // towards must leave room for the lid
            let f = dir_of(blocks().get_prop(state, "facing").unwrap_or("up"));
            let front = rel(pos, f);
            let fs = g.dim_world(dim).get_block(front.x, front.y, front.z);
            if blocks().state(fs).flags & flag::SOLID != 0 {
                return Some(Opened::Blocked);
            }
            m(Lay::Store { n: 27, shulker: true }, title(g, dim, pos, "container.shulkerBox"), "minecraft:shulker_box", Src::One(dp))
        }
        n if is_chest(n) => {
            if chest_blocked(g, dim, pos) {
                return Some(Opened::Blocked);
            }
            match chest_partner_live(g, dim, pos, state) {
                None => m(store(27), title(g, dim, pos, "container.chest"), "minecraft:generic_9x3", Src::One(dp)),
                Some((p, _)) => {
                    if chest_blocked(g, dim, p) {
                        return Some(Opened::Blocked);
                    }
                    // the RIGHT half is `FIRST` (top rows)
                    let right = blocks().get_prop(state, "type") == Some("right");
                    let (first, second) = if right { (pos, p) } else { (p, pos) };
                    let t = custom_name(g, dim, first)
                        .or_else(|| custom_name(g, dim, second))
                        .unwrap_or_else(|| Text::key("container.chestDouble"));
                    m(store(54), t, "minecraft:generic_9x6", Src::Two((dim, first), (dim, second)))
                }
            }
        }
        _ => None,
    }
}

/// Blocks whose opener counters an opened window changes.
pub(super) fn lid_blocks(dp: DimPos, src: Src) -> Vec<DimPos> {
    match src {
        Src::Two(a, b) => vec![a, b],
        _ => vec![dp],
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

fn sound_at(g: &mut Game, dim: DimensionId, name: &str, at: [f64; 3], vol: f32, pitch: f32) {
    super::track::sound_near_dim(g, dim, &format!("minecraft:{name}"), 4, at, vol, pitch, None);
}

fn block_event(g: &mut Game, dim: DimensionId, p: BlockPos, block: u16, a: u8, b: u8) {
    use rine_protocol::Writer;
    let f = out::frame(rine_protocol::frame::packet(rine_protocol::ids::play::C_BLOCK_EVENT, |w| {
        w.w_pos(p);
        w.w_u8(a);
        w.w_u8(b);
        w.w_varint(block as i32);
    }));
    g.send_chunk_viewers_dim(dim, ChunkPos::new(p.x >> 4, p.z >> 4), &f);
}

/// `ContainerOpenersCounter` callbacks for one block: open / close sound on
/// the first opener and the last closer, the lid block event on every
/// change, the barrel `open` property.
pub fn lid_in(g: &mut Game, dim: DimensionId, p: BlockPos, before: usize, after: usize) {
    if before == after {
        return;
    }
    let state = g.dim_world(dim).get_block(p.x, p.y, p.z);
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
            sound_at(g, dim, s, at, 0.5, pitch());
        }
        block_event(g, dim, p, b.block_of(state).id as u16, 1, after.min(255) as u8);
    } else if name == "ender_chest" || name.ends_with("shulker_box") {
        if opening || closing {
            let s = match (name == "ender_chest", opening) {
                (true, true) => "block.ender_chest.open",
                (true, false) => "block.ender_chest.close",
                (false, true) => "block.shulker_box.open",
                (false, false) => "block.shulker_box.close",
            };
            sound_at(g, dim, s, center, 0.5, pitch());
        }
        block_event(g, dim, p, b.block_of(state).id as u16, 1, after.min(255) as u8);
    } else if name == "barrel" && (opening || closing) {
        let f = dir_of(b.get_prop(state, "facing").unwrap_or("north"));
        let at = [center[0] + f[0] as f64 * 0.5, center[1] + f[1] as f64 * 0.5, center[2] + f[2] as f64 * 0.5];
        let s = if opening { "block.barrel.open" } else { "block.barrel.close" };
        sound_at(g, dim, s, at, 0.5, pitch());
        if let Some(ns) = b.with_prop(state, "open", if opening { "true" } else { "false" }) {
            g.dim_world_mut(dim).set_block(p, ns);
        }
    }
}

// ------------------------------------------------------------------ NBT

/// Lightweight snapshot of one chunk's live container contents taken on the tick
/// thread (O(slots) `Arc` clones, zero NBT allocation) and materialized into
/// `Chunk::block_entities` on the background save worker.
#[derive(Clone, Default)]
pub struct ChunkContainerSnap {
    chests: Vec<(BlockPos, Vec<Stack>, Option<i32>)>,
    furnaces: Vec<(BlockPos, [Stack; 3], i32, i32, i32, i32)>,
    bookshelves: Vec<(BlockPos, [Stack; bookshelf::SLOTS], i32)>,
    crafters: Vec<(BlockPos, Crafter)>,
    lecterns: Vec<(BlockPos, Lectern)>,
    brewing_stands: Vec<(BlockPos, BrewingStand)>,
    beacons: Vec<(BlockPos, Beacon)>,
    jukeboxes: Vec<(BlockPos, Jukebox)>,
    campfires: Vec<(BlockPos, Campfire)>,
}

impl ChunkContainerSnap {
    pub fn is_empty(&self) -> bool {
        self.chests.is_empty() && self.furnaces.is_empty() && self.bookshelves.is_empty() && self.crafters.is_empty() && self.lecterns.is_empty() && self.brewing_stands.is_empty() && self.beacons.is_empty() && self.jukeboxes.is_empty() && self.campfires.is_empty()
    }
}

fn strip_nbt_keys(be: &mut rine_world::chunk::BlockEntity, keys: &[&str]) {
    if let Some(Tag::Compound(fields)) = &mut be.nbt {
        fields.retain(|(k, _)| !keys.contains(&k.as_str()));
        if fields.is_empty() {
            be.nbt = None;
        }
    }
}

fn load_one_be(
    st: &mut State,
    dim: DimensionId,
    pos: BlockPos,
    state: u16,
    be: &mut rine_world::chunk::BlockEntity,
) {
    let dp = (dim, pos);
    let name = short(state);
    if let Some((n, _)) = store_size(name) {
        let nbt = be.nbt.as_ref();
        let items = nbt.and_then(|t| t.get("Items")).map(|t| blockent::items_from_tag(t, n)).unwrap_or_else(|| vec![Stack::EMPTY; n]);
        st.chests.insert(dp, items);
        if name == "hopper" {
            let cd = nbt.and_then(|t| blockent::int_of(t, "TransferCooldown")).unwrap_or(-1);
            add_hopper(st, dp, Hopper { cooldown: cd, ticked: 0 });
        }
        strip_nbt_keys(be, &["Items"]);
    } else if let Some(fk) = furnace_kind(name) {
        let mut f = Furnace::new(fk);
        if let Some(t) = be.nbt.as_ref() {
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
            st.furnaces.insert(dp, f);
        }
        strip_nbt_keys(be, &["Items", "lit_time_remaining", "lit_total_time", "cooking_time_spent", "cooking_total_time"]);
    } else if name == "chiseled_bookshelf" {
        let bs = Bookshelf::from_nbt(be.nbt.as_ref());
        if !bs.is_default() {
            st.bookshelves.insert(dp, bs);
        }
        strip_nbt_keys(be, &["Items", "last_interacted_slot"]);
    } else if name == "crafter" {
        let cr = Crafter::from_nbt(be.nbt.as_ref(), crafter::triggered_of(state));
        if cr.is_crafting_active() && !st.active_crafters.contains(&dp) {
            st.active_crafters.push(dp);
        }
        if !cr.is_default() {
            st.crafters.insert(dp, cr);
        }
        strip_nbt_keys(be, &["Items", "disabled_slots", "triggered", "crafting_ticks_remaining"]);
    } else if name == "lectern" {
        let l = Lectern::from_nbt(be.nbt.as_ref()); if !l.is_default() { st.lecterns.insert(dp, l); }
        strip_nbt_keys(be, &["Book", "Page"]);
    } else if name == "brewing_stand" {
        let bs = BrewingStand::from_nbt(be.nbt.as_ref()); if !bs.is_default() { st.brewing_stands.insert(dp, bs); }
        strip_nbt_keys(be, &["Items", "BrewTime", "total_brew_time", "Fuel", "total_fuel", "speed_multiplier"]);
    } else if name == "beacon" { st.beacons.insert(dp, Beacon::from_nbt(be.nbt.as_ref()));
    } else if name == "jukebox" {
        let jb = Jukebox::from_nbt(be.nbt.as_ref()); if !jb.is_default() { st.jukeboxes.insert(dp, jb); }
        strip_nbt_keys(be, &["RecordItem", "ticks_since_song_started"]);
    } else if matches!(name, "campfire" | "soul_campfire") {
        let cf = Campfire::from_nbt(be.nbt.as_ref()); if !cf.is_default() { st.campfires.insert(dp, cf); }
        strip_nbt_keys(be, &["CookingTimes", "CookingTotalTimes"]);
    }
}

/// Loads the containers of a freshly loaded chunk into the typed state and strips
/// duplicate `Items` NBT from the in-memory chunk so `Chunk::clone` never deep-clones
/// container trees on the tick thread.
pub fn chunk_loaded(g: &mut Game, cp: ChunkPos) {
    chunk_loaded_in(g, DimensionId::Overworld, cp);
}

pub fn chunk_loaded_in(g: &mut Game, dim: DimensionId, cp: ChunkPos) {
    let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&cp) else { return };
    let ch = &mut slot.chunk;
    if ch.block_entities.is_empty() {
        return;
    }
    let ch_pos = ch.pos;
    let mut st = lock_state();
    for i in 0..ch.block_entities.len() {
        let (bx, by, bz) = {
            let be = &ch.block_entities[i];
            (be.x as i32, be.y as i32, be.z as i32)
        };
        let pos = BlockPos::new(ch_pos.x * 16 + bx, by, ch_pos.z * 16 + bz);
        let state = ch.get(bx, by, bz);
        let be = &mut ch.block_entities[i];
        load_one_be(&mut st, dim, pos, state, be);
    }
}

/// Syncs a newly placed/cloned block entity at `pos` into the live container state
/// and notifies adjacent comparators.
pub fn block_entity_placed_in(world: &mut super::world::World, dim: DimensionId, pos: BlockPos, state: u16) {
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let (lx, lz, y) = ((pos.x & 15) as u8, (pos.z & 15) as u8, pos.y as i16);
    {
        let Some(slot) = world.chunks.get_mut(&cp) else { return };
        let Some(be) = slot.chunk.block_entities.iter_mut().find(|b| b.x == lx && b.z == lz && b.y == y) else {
            return;
        };
        let mut st = lock_state();
        load_one_be(&mut st, dim, pos, state, be);
    }
    super::redstone::container_changed(world, pos);
}

pub(super) fn add_hopper(st: &mut State, dp: DimPos, h: Hopper) {
    if st.hoppers.insert(dp, h).is_none() {
        st.hopper_order.push(dp);
    }
}

/// Narrow chunk lookup interface so `blockinv` marks/flushes dirty containers without
/// depending on `World`.
pub trait ChunkAccess {
    fn chunk_mut(&mut self, cp: ChunkPos) -> Option<&mut rine_world::chunk::Chunk>;
}

/// Marks chunks of modified containers in `dim` dirty and ensures their block entity stubs exist,
/// without serializing `Items` NBT on the tick thread.
pub(super) fn mark_dirty_chunks_in<W: ChunkAccess>(st: &mut State, dim: DimensionId, world: &mut W) {
    if st.dirty.is_empty() {
        return;
    }
    let mut dirty = Vec::new();
    st.dirty.retain(|&(d, p)| {
        if d == dim {
            dirty.push(p);
            false
        } else {
            true
        }
    });
    for pos in dirty {
        let Some(ch) = world.chunk_mut(ChunkPos::new(pos.x >> 4, pos.z >> 4)) else { continue };
        if ensure_be_mut(ch, pos).is_some() {
            ch.dirty = true;
        }
    }
}

/// Marks chunks of all dirty containers in all dimensions inside `Game`.
pub(super) fn mark_dirty_game(st: &mut State, g: &mut Game) {
    if st.dirty.is_empty() {
        return;
    }
    let dirty: Vec<DimPos> = st.dirty.drain().collect();
    for (dim, pos) in dirty {
        let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&ChunkPos::new(pos.x >> 4, pos.z >> 4)) else { continue };
        if ensure_be_mut(&mut slot.chunk, pos).is_some() {
            slot.chunk.dirty = true;
        }
    }
}

/// Marks chunks of all dirty containers without serializing NBT (safe to call on the tick thread).
pub fn mark_dirty_all_in<W: ChunkAccess>(dim: DimensionId, world: &mut W) {
    let mut st = lock_state();
    mark_dirty_chunks_in(&mut st, dim, world);
}

fn collect_chunk_snap(st: &State, dim: DimensionId, cp: ChunkPos) -> ChunkContainerSnap {
    let inside = |dp: &DimPos| dp.0 == dim && (dp.1.x >> 4) == cp.x && (dp.1.z >> 4) == cp.z;
    let mut snap = ChunkContainerSnap::default();
    for (dp, items) in &st.chests { if inside(dp) { snap.chests.push((dp.1, items.clone(), st.hoppers.get(dp).map(|h| h.cooldown))); } }
    for (dp, f) in &st.furnaces { if inside(dp) { snap.furnaces.push((dp.1, f.items.clone(), f.burn_left, f.burn_total, f.cook, f.cook_total)); } }
    for (dp, bs) in &st.bookshelves { if inside(dp) { snap.bookshelves.push((dp.1, bs.items.clone(), bs.last_interacted_slot)); } }
    for (dp, cr) in &st.crafters { if inside(dp) { snap.crafters.push((dp.1, cr.clone())); } }
    for (dp, l) in &st.lecterns { if inside(dp) { snap.lecterns.push((dp.1, l.clone())); } }
    for (dp, bs) in &st.brewing_stands { if inside(dp) { snap.brewing_stands.push((dp.1, bs.clone())); } }
    for (dp, b) in &st.beacons { if inside(dp) { snap.beacons.push((dp.1, b.clone())); } }
    for (dp, jb) in &st.jukeboxes { if inside(dp) { snap.jukeboxes.push((dp.1, jb.clone())); } }
    for (dp, cf) in &st.campfires { if inside(dp) { snap.campfires.push((dp.1, cf.clone())); } }
    snap
}

/// Captures a cheap `Arc`-shared snapshot of all live containers in chunk `cp`.
pub fn snapshot_chunk_in(dim: DimensionId, cp: ChunkPos) -> ChunkContainerSnap { collect_chunk_snap(&lock_state(), dim, cp) }

/// Captures all live containers in chunk `cp` and forgets them as the chunk unloads (Overworld).
pub fn snapshot_and_forget_chunk(cp: ChunkPos) -> ChunkContainerSnap { snapshot_and_forget_chunk_in(DimensionId::Overworld, cp) }

pub fn snapshot_and_forget_chunk_in(dim: DimensionId, cp: ChunkPos) -> ChunkContainerSnap {
    let mut st = lock_state();
    let snap = collect_chunk_snap(&st, dim, cp);
    let inside = |dp: &DimPos| dp.0 == dim && (dp.1.x >> 4) == cp.x && (dp.1.z >> 4) == cp.z;
    st.chests.retain(|p, _| !inside(p)); st.furnaces.retain(|p, _| !inside(p));
    st.bookshelves.retain(|p, _| !inside(p)); st.crafters.retain(|p, _| !inside(p));
    st.lecterns.retain(|p, _| !inside(p)); st.brewing_stands.retain(|p, _| !inside(p));
    st.beacons.retain(|p, _| !inside(p)); st.jukeboxes.retain(|p, _| !inside(p)); st.campfires.retain(|p, _| !inside(p));
    st.active_crafters.retain(|p| !inside(p)); st.hoppers.retain(|p, _| !inside(p));
    st.hopper_order.retain(|p| !inside(p)); st.dirty.retain(|p| !inside(p));
    snap
}

fn ensure_be_mut(ch: &mut rine_world::chunk::Chunk, pos: BlockPos) -> Option<&mut rine_world::chunk::BlockEntity> {
    let state = ch.get(pos.x & 15, pos.y, pos.z & 15);
    let ty = blockent::type_of_block(blocks().block_of(state).id)?;
    if blockent::find(ch, pos).is_none() {
        ch.block_entities.push(rine_world::chunk::BlockEntity {
            x: (pos.x & 15) as u8,
            y: pos.y as i16,
            z: (pos.z & 15) as u8,
            type_id: ty,
            nbt: None,
        });
    }
    blockent::find_mut(ch, pos)
}

fn with_be_nbt(ch: &mut rine_world::chunk::Chunk, pos: BlockPos, f: impl FnOnce(&mut Tag)) {
    let Some(be) = ensure_be_mut(ch, pos) else { return };
    let mut t = be.nbt.take().unwrap_or_else(Tag::compound);
    f(&mut t);
    be.nbt = Some(t);
}

fn write_furnace_nbt(t: &mut Tag, items: &[Stack], burn_left: i32, burn_total: i32, cook: i32, cook_total: i32) {
    blockent::put(t, "Items", blockent::items_tag(items));
    blockent::put(t, "lit_time_remaining", Tag::Int(burn_left));
    blockent::put(t, "lit_total_time", Tag::Int(burn_total));
    blockent::put(t, "cooking_time_spent", Tag::Int(cook));
    blockent::put(t, "cooking_total_time", Tag::Int(cook_total));
}

/// Materializes a container snapshot into `ch.block_entities` (runs off-tick on the save worker).
pub fn apply_chunk_snapshot(ch: &mut rine_world::chunk::Chunk, snap: &ChunkContainerSnap) {
    if snap.is_empty() {
        return;
    }
    for (pos, items, hopper_cd) in &snap.chests {
        with_be_nbt(ch, *pos, |t| {
            blockent::put(t, "Items", blockent::items_tag(items));
            if let Some(cd) = hopper_cd {
                blockent::put(t, "TransferCooldown", Tag::Int(*cd));
            }
        });
    }
    for (pos, items, bl, bt, ck, ct) in &snap.furnaces {
        with_be_nbt(ch, *pos, |t| write_furnace_nbt(t, items, *bl, *bt, *ck, *ct));
    }
    for (pos, items, last_slot) in &snap.bookshelves {
        with_be_nbt(ch, *pos, |t| {
            blockent::put(t, "Items", blockent::items_tag(items));
            blockent::put(t, "last_interacted_slot", Tag::Int(*last_slot));
        });
    }
    for (pos, cr) in &snap.crafters { with_be_nbt(ch, *pos, |t| cr.write_nbt(t)); }
    for (pos, l) in &snap.lecterns { with_be_nbt(ch, *pos, |t| l.write_nbt(t)); }
    for (pos, bs) in &snap.brewing_stands { with_be_nbt(ch, *pos, |t| bs.write_nbt(t)); }
    for (pos, b) in &snap.beacons { with_be_nbt(ch, *pos, |t| b.write_nbt(t)); }
    for (pos, jb) in &snap.jukeboxes { with_be_nbt(ch, *pos, |t| jb.write_nbt(t)); }
    for (pos, cf) in &snap.campfires { with_be_nbt(ch, *pos, |t| cf.write_nbt(t)); }
}

/// Synchronously writes live containers into their chunks' block entity NBT (used by tests / explicit flush).
pub fn flush_all<W: ChunkAccess>(world: &mut W) {
    flush_all_in(DimensionId::Overworld, world);
}

pub fn flush_all_in<W: ChunkAccess>(dim: DimensionId, world: &mut W) {
    let mut st = lock_state();
    let mut positions: Vec<BlockPos> = Vec::new();
    st.dirty.retain(|&(d, p)| {
        if d == dim {
            positions.push(p);
            false
        } else {
            true
        }
    });
    for &(d, p) in st
        .chests
        .keys()
        .chain(st.furnaces.keys())
        .chain(st.bookshelves.keys())
        .chain(st.crafters.keys())
        .chain(st.lecterns.keys())
        .chain(st.brewing_stands.keys())
        .chain(st.beacons.keys())
        .chain(st.jukeboxes.keys())
        .chain(st.campfires.keys())
    {
        if d == dim {
            positions.push(p);
        }
    }
    positions.sort_unstable_by_key(|p| (p.x, p.y, p.z));
    positions.dedup();
    for pos in positions {
        let dp = (dim, pos);
        let Some(ch) = world.chunk_mut(ChunkPos::new(pos.x >> 4, pos.z >> 4)) else { continue };
        let state = ch.get(pos.x & 15, pos.y, pos.z & 15);
        let Some(be) = ensure_be_mut(ch, pos) else { continue };
        let mut t = be.nbt.take().unwrap_or_else(Tag::compound);
        if let Some(items) = st.chests.get(&dp) {
            blockent::put(&mut t, "Items", blockent::items_tag(items));
            if let Some(h) = st.hoppers.get(&dp) {
                blockent::put(&mut t, "TransferCooldown", Tag::Int(h.cooldown));
            }
        } else if let Some(f) = st.furnaces.get(&dp) {
            write_furnace_nbt(&mut t, &f.items, f.burn_left, f.burn_total, f.cook, f.cook_total);
        } else if let Some(bs) = st.bookshelves.get(&dp) {
            bs.write_nbt(&mut t);
        } else if let Some(cr) = st.crafters.get(&dp) { cr.write_nbt(&mut t);
        } else if let Some(l) = st.lecterns.get(&dp) { l.write_nbt(&mut t);
        } else if let Some(bs) = st.brewing_stands.get(&dp) { bs.write_nbt(&mut t);
        } else if let Some(b) = st.beacons.get(&dp) { b.write_nbt(&mut t);
        } else if let Some(jb) = st.jukeboxes.get(&dp) { jb.write_nbt(&mut t);
        } else if let Some(cf) = st.campfires.get(&dp) { cf.write_nbt(&mut t);
        } else if short(state) == "lectern" { Lectern::new().write_nbt(&mut t);
        } else if short(state) == "chiseled_bookshelf" {
            blockent::put(&mut t, "Items", Tag::List(Vec::new()));
            blockent::put(&mut t, "last_interacted_slot", Tag::Int(bookshelf::DEFAULT_LAST_SLOT));
        } else if short(state) == "crafter" { Crafter::new(crafter::triggered_of(state)).write_nbt(&mut t);
        } else if short(state) == "brewing_stand" { BrewingStand::new().write_nbt(&mut t);
        } else if short(state) == "jukebox" { Jukebox::new().write_nbt(&mut t);
        } else if matches!(short(state), "campfire" | "soul_campfire") { Campfire::new().write_nbt(&mut t);
        } else if store_size(short(state)).is_some() || furnace_kind(short(state)).is_some() { blockent::put(&mut t, "Items", Tag::List(Vec::new())); }
        be.nbt = Some(t);
        ch.dirty = true;
    }
}

// ------------------------------------------------------------------ hoppers

/// A container a hopper or dropper can move items into or out of
/// (`HopperBlockEntity.getContainerAt`).
#[derive(Clone, Copy)]
enum Ct {
    /// Plain slots (`n` total); `shulker` refuses shulker boxes; `hopper`
    /// when it is a hopper (its cooldown reacts to inserts).
    Store { src: Src, n: usize, shulker: bool, hopper: Option<DimPos> },
    /// A furnace (a WorldlyContainer).
    Furnace(DimPos),
    /// A `ChiseledBookShelfBlockEntity` (6 slots, max stack size 1, `#bookshelf_books`).
    Bookshelf(DimPos),
    /// A `CrafterBlockEntity` (9 slots, with disabled-slot bitmask).
    Crafter(DimPos, u16),
    /// A `BrewingStandBlockEntity` (5 slots, WorldlyContainer).
    BrewingStand(DimPos),
    /// A `JukeboxBlockEntity` (1 slot, max stack size 1, `jukebox_playable`).
    Jukebox(DimPos),
}

fn container_at(g: &Game, st: &mut State, dim: DimensionId, pos: BlockPos) -> Option<Ct> {
    let w = g.dim_world(dim);
    if !w.is_loaded(pos.x, pos.z) {
        return None;
    }
    let state = w.get_block(pos.x, pos.y, pos.z);
    let info = inv_state(state);
    let dp = (dim, pos);
    match info.kind {
        CKind::Store { n, shulker, hopper, chest } => {
            let n = n as usize;
            if chest {
                if chest_blocked(g, dim, pos) {
                    return None;
                }
                if let Some((p, _)) = chest_partner_live(g, dim, pos, state) {
                    if chest_blocked(g, dim, p) {
                        return None;
                    }
                    let (a, b) = if info.chest_type == 3 { ((dim, pos), (dim, p)) } else { ((dim, p), (dim, pos)) };
                    st.chests.entry(a).or_insert_with(|| vec![Stack::EMPTY; 27]);
                    st.chests.entry(b).or_insert_with(|| vec![Stack::EMPTY; 27]);
                    return Some(Ct::Store { src: Src::Two(a, b), n: 54, shulker: false, hopper: None });
                }
            }
            st.chests.entry(dp).or_insert_with(|| vec![Stack::EMPTY; n]);
            let hopper = hopper.then_some(dp);
            if let Some(h) = hopper {
                if !st.hoppers.contains_key(&h) {
                    add_hopper(st, h, Hopper { cooldown: -1, ticked: 0 });
                }
            }
            Some(Ct::Store { src: Src::One(dp), n, shulker, hopper })
        }
        CKind::Furnace(fk) => {
            st.furnaces.entry(dp).or_insert_with(|| Furnace::new(fk));
            Some(Ct::Furnace(dp))
        }
        CKind::Bookshelf => { st.bookshelves.entry(dp).or_default(); Some(Ct::Bookshelf(dp)) }
        CKind::Crafter => {
            let mask = st.crafters.entry(dp).or_insert_with(|| Crafter::new(crafter::triggered_of(state))).disabled_mask();
            Some(Ct::Crafter(dp, mask))
        }
        CKind::BrewingStand => { st.brewing_stands.entry(dp).or_default(); Some(Ct::BrewingStand(dp)) }
        CKind::Jukebox => { st.jukeboxes.entry(dp).or_default(); Some(Ct::Jukebox(dp)) }
        CKind::None => entity_container_at(g, st, dim, pos),
    }
}

/// Precomputed per-entity-type container capacity (`HopperBlockEntity.getEntityContainer`):
/// `chest_minecart` / `*_chest_boat` / `*_chest_raft` = 27, `hopper_minecart` = 5, all others = 0.
fn entity_container_caps() -> &'static [u8] {
    static CAPS: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    CAPS.get_or_init(|| {
        rine_data::get()
            .entities
            .list
            .iter()
            .map(|info| {
                let s = info.name.strip_prefix("minecraft:").unwrap_or(info.name.as_str());
                if s == "chest_minecart" || s.ends_with("_chest_boat") || s.ends_with("_chest_raft") {
                    27
                } else if s == "hopper_minecart" {
                    5
                } else {
                    0
                }
            })
            .collect()
    })
}

/// Vanilla `HopperBlockEntity.getEntityContainer`: finds a live container entity
/// (`chest_minecart`, `hopper_minecart`, `*_chest_boat`, `*_chest_raft`)
/// intersecting the block AABB at `(dim, pos)`.
fn entity_container_at(g: &Game, st: &mut State, dim: DimensionId, pos: BlockPos) -> Option<Ct> {
    let (minx, maxx) = (pos.x as f64, pos.x as f64 + 1.0);
    let (miny, maxy) = (pos.y as f64, pos.y as f64 + 1.0);
    let (minz, maxz) = (pos.z as f64, pos.z as f64 + 1.0);
    let caps = entity_container_caps();
    for e in &g.entities.list {
        if e.removed || e.dim != dim {
            continue;
        }
        let cap = caps.get(e.ty as usize).copied().unwrap_or(0) as usize;
        if cap == 0 {
            continue;
        }
        let (w, h) = e.size();
        let hw = w * 0.5;
        if e.pos[0] + hw > minx
            && e.pos[0] - hw < maxx
            && e.pos[1] + h > miny
            && e.pos[1] < maxy
            && e.pos[2] + hw > minz
            && e.pos[2] - hw < maxz
        {
            st.entity_stores.entry(e.eid).or_insert_with(|| read_minecart_items(g, e.eid, cap));
            return Some(Ct::Store {
                src: Src::Entity(e.eid),
                n: cap,
                shulker: false,
                hopper: None,
            });
        }
    }
    None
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
        Ct::Store { src: Src::Entity(eid), n, .. } => {
            let n = n.min(54);
            buf[..n].fill(Stack::EMPTY);
            if let Some(v) = st.entity_stores.get(&eid) {
                let copy = v.len().min(n);
                buf[..copy].clone_from_slice(&v[..copy]);
            }
            &buf[..n]
        }
        Ct::Store { src: Src::None | Src::Virtual(_), .. } => &buf[..0],
        Ct::Furnace(p) => { buf[..3].fill(Stack::EMPTY); if let Some(f) = st.furnaces.get(&p) { buf[..3].clone_from_slice(&f.items); } &buf[..3] }
        Ct::Bookshelf(p) => { buf[..bookshelf::SLOTS].fill(Stack::EMPTY); if let Some(bs) = st.bookshelves.get(&p) { buf[..bookshelf::SLOTS].clone_from_slice(&bs.items); } &buf[..bookshelf::SLOTS] }
        Ct::Crafter(p, _) => { buf[..crafter::SLOTS].fill(Stack::EMPTY); if let Some(cr) = st.crafters.get(&p) { buf[..crafter::SLOTS].clone_from_slice(cr.items()); } &buf[..crafter::SLOTS] }
        Ct::BrewingStand(p) => { buf[..brewing::SLOTS].fill(Stack::EMPTY); if let Some(bs) = st.brewing_stands.get(&p) { bs.copy_slots_into(&mut buf[..brewing::SLOTS]); } &buf[..brewing::SLOTS] }
        Ct::Jukebox(p) => { buf[0] = st.jukeboxes.get(&p).map_or(Stack::EMPTY, |jb| jb.item().clone()); &buf[..1] }
    }
}

fn ct_blocks(c: Ct) -> ([DimPos; 2], usize) {
    match c {
        Ct::Store { src: Src::One(p), .. } | Ct::Furnace(p) | Ct::Bookshelf(p) | Ct::Crafter(p, _) | Ct::BrewingStand(p) | Ct::Jukebox(p) => ([p, p], 1),
        Ct::Store { src: Src::Two(a, b), .. } => ([a, b], 2),
        Ct::Store { .. } => ([(DimensionId::Overworld, BlockPos::default()); 2], 0),
    }
}

/// Container's own `Container.getMaxStackSize()`.
#[inline]
fn ct_max_stack(c: Ct) -> i32 {
    match c {
        Ct::Bookshelf(_) | Ct::Jukebox(_) => 1,
        _ => 64,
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
        (Ct::BrewingStand(_), Some(0)) => SlotsIter::Fixed(brewing::SLOTS_FOR_DOWN, 0),
        (Ct::BrewingStand(_), Some(1)) => SlotsIter::Fixed(brewing::SLOTS_FOR_UP, 0),
        (Ct::BrewingStand(_), Some(_)) => SlotsIter::Fixed(brewing::SLOTS_FOR_SIDES, 0),
        _ => SlotsIter::Range(0..len),
    }
}

#[inline]
fn is_shulker_item(item: u32) -> bool {
    lut().shulker_item.get(item as usize).copied().unwrap_or(false)
}

/// `canPlaceItem` + `canPlaceItemThroughFace`.
fn can_place(c: Ct, items: &[Stack], slot: usize, stack: &Stack, face: Option<u8>) -> bool {
    let item = stack.item;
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
        Ct::Bookshelf(_) => bookshelf::is_bookshelf_book(item) && items.get(slot).is_some_and(Stack::is_empty),
        Ct::Crafter(_, mask) => crafter::can_place_in_slots(items, mask, slot),
        Ct::BrewingStand(_) => brewing::can_place_in_slots(items, slot, stack),
        Ct::Jukebox(_) => jukebox::has_jukebox_playable(stack) && items.first().is_some_and(Stack::is_empty),
    }
}

/// `canTakeItemThroughFace` (the hopper always pulls from below the source: DOWN).
fn can_take(c: Ct, slot: usize, item: u32) -> bool {
    match c {
        Ct::Furnace(_) => {
            let l = lut();
            slot != 1 || item == l.water_bucket_id || item == l.bucket_id
        }
        Ct::BrewingStand(_) => brewing::can_take_from_slot(slot, item),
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
        Ct::Store { src: Src::Entity(eid), .. } => {
            if let Some(v) = st.entity_stores.get_mut(&eid) {
                if let Some(s) = v.get_mut(slot) {
                    *s = new_stack;
                }
            }
        }
        Ct::Store { src: Src::None | Src::Virtual(_), .. } => {}
        Ct::Furnace(p) => { if let Some(f) = st.furnaces.get_mut(&p) { if slot < 3 { f.items[slot] = new_stack; } } st.dirty.insert(p); }
        Ct::Bookshelf(p) => { if let Some(bs) = st.bookshelves.get_mut(&p) { bs.set_slot(slot, new_stack); } st.dirty.insert(p); }
        Ct::Crafter(p, _) => { if let Some(cr) = st.crafters.get_mut(&p) { cr.set_slot(slot, new_stack); } st.dirty.insert(p); }
        Ct::BrewingStand(p) => { if let Some(bs) = st.brewing_stands.get_mut(&p) { bs.set_slot(slot, new_stack); } st.dirty.insert(p); }
        Ct::Jukebox(p) => { if let Some(jb) = st.jukeboxes.get_mut(&p) { jb.set_item_deferred(new_stack); } st.dirty.insert(p); }
    }
}

/// `HopperBlockEntity.tryMoveInItem` over `addItem`'s slot order. Returns
/// what is left of `stack`; `from` is the hopper the item comes from.
fn add_item(st: &mut State, now: u64, from: Option<DimPos>, c: Ct, mut stack: Stack, face: Option<u8>) -> Stack {
    let mut buf = [Stack::EMPTY; 54];
    let len = {
        let items = ct_read(st, c, &mut buf);
        items.len()
    };
    let cap = ct_max_stack(c);
    let mut was_empty = buf[..len].iter().all(|s| s.is_empty());
    for slot in slots_for(c, len, face) {
        if stack.is_empty() {
            break;
        }
        if !can_place(c, &buf[..len], slot, &stack, face) {
            continue;
        }
        let slot_cap = stack.effective_max_stack().min(cap);
        let mut success = false;
        if buf[slot].is_empty() {
            if stack.count > slot_cap {
                buf[slot] = stack.with_count(slot_cap);
                stack.count -= slot_cap;
            } else {
                buf[slot] = stack;
                stack = Stack::EMPTY;
            }
            success = true;
        } else if buf[slot].count < slot_cap && same(&buf[slot], &stack) {
            let space = slot_cap - buf[slot].count;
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
    let cap = ct_max_stack(c);
    slots_for(c, items.len(), face).all(|i| !items[i].is_empty() && items[i].count >= items[i].effective_max_stack().min(cap))
}

/// Per-tick hopper work (`HopperBlockEntity.pushItemsTick` for each hopper,
/// in the order they were loaded / placed).
pub(super) fn tick_hoppers(g: &mut Game, st: &mut State, changed: &mut Vec<DimPos>) {
    if st.hoppers.is_empty() {
        return;
    }
    let now = g.tick;
    let n_hoppers = st.hopper_order.len();
    let mut items_index: Option<Vec<((u8, i32, i32), usize)>> = None;
    let mut cand: Vec<usize> = Vec::with_capacity(16);
    for idx in 0..n_hoppers {
        let dp @ (dim, pos) = st.hopper_order[idx];
        let w = g.dim_world(dim);
        if w.is_dimension_idle_frozen() || !w.is_chunk_block_ticking_cached(ChunkPos::of_block(pos.x, pos.z)) {
            continue;
        }
        let state = w.get_block(pos.x, pos.y, pos.z);
        let info = inv_state(state);
        if !matches!(info.kind, CKind::Store { hopper: true, .. }) {
            continue;
        }
        let Some(h) = st.hoppers.get_mut(&dp) else { continue };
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
            let mine = st.chests.entry(dp).or_insert_with(|| vec![Stack::EMPTY; 5]);
            (
                mine.iter().any(|s| !s.is_empty()),
                mine.iter().all(|s| !s.is_empty() && s.count >= s.effective_max_stack()),
            )
        };
        let me = Ct::Store { src: Src::One(dp), n: 5, shulker: false, hopper: Some(dp) };
        let mut moved = false;
        if has_any {
            moved = eject(g, st, now, dp, info.facing, me, changed);
        }
        let full = if moved {
            st.chests.get(&dp).is_some_and(|mine| mine.iter().all(|s| !s.is_empty() && s.count >= s.effective_max_stack()))
        } else {
            full
        };
        if !full {
            moved |= suck(g, st, now, dp, me, &mut items_index, &mut cand, changed);
        }
        if moved {
            if let Some(h) = st.hoppers.get_mut(&dp) {
                h.cooldown = 8;
            }
            st.dirty.insert(dp);
            changed.push(dp);
        }
    }
}

#[inline]
fn dim_key(dim: DimensionId) -> u8 {
    match dim {
        DimensionId::Overworld => 0,
        DimensionId::Nether => 1,
        DimensionId::End => 2,
    }
}

/// `ejectItems`: one item into the container the hopper faces.
fn eject(g: &mut Game, st: &mut State, now: u64, dp: DimPos, f: [i32; 3], _me: Ct, changed: &mut Vec<DimPos>) -> bool {
    let (dim, pos) = dp;
    let dst_pos = rel(pos, f);
    // Special non-State containers: `DecoratedPot`, 26.3 `*_shelf`, and `Composter`.
    if g.dim_world(dim).is_loaded(dst_pos.x, dst_pos.z) {
        let dst_st = g.dim_world(dim).get_block(dst_pos.x, dst_pos.y, dst_pos.z);
        if is_special_container(dst_st) {
            return eject_into_decorated_pot(g, st, dp, dst_pos, dst_st, f, changed);
        }
    }
    let Some(target) = container_at(g, st, dim, dst_pos) else {
        return eject_into_minecart(g, st, dp, dst_pos);
    };
    let face = Some(dir_index([-f[0], -f[1], -f[2]]));
    if is_full(st, target, face) {
        return false;
    }
    let mut mine = [Stack::EMPTY; 5];
    if let Some(v) = st.chests.get(&dp) {
        for (dst, src) in mine.iter_mut().zip(v.iter()) {
            *dst = src.clone();
        }
    }
    for (slot, s) in mine.iter().enumerate() {
        if s.is_empty() {
            continue;
        }
        let left = add_item(st, now, Some(dp), target, s.with_count(1), face);
        if left.is_empty() {
            if let Some(v) = st.chests.get_mut(&dp) {
                if let Some(cur) = v.get_mut(slot) {
                    cur.count -= 1;
                    if cur.count <= 0 {
                        *cur = Stack::EMPTY;
                    }
                }
            }
            if let Ct::Store { src: Src::Entity(eid), .. } = target {
                if let Some(items) = st.entity_stores.get(&eid) {
                    write_minecart_items(g, eid, items);
                }
            }
            let (bs, bn) = ct_blocks(target);
            changed.extend_from_slice(&bs[..bn]);
            return true;
        }
    }
    false
}

/// Vanilla `HopperBlockEntity.getEntityContainer`: finds a `chest_minecart` (27 slots)
/// or `hopper_minecart` (5 slots) intersecting block `pos` in `dim`.
fn find_container_minecart(g: &Game, dim: DimensionId, pos: BlockPos) -> Option<(i32, usize)> {
    use super::entity::ai::vehicle::MinecartKind;
    let bmin = [pos.x as f64, pos.y as f64, pos.z as f64];
    let bmax = [bmin[0] + 1.0, bmin[1] + 1.0, bmin[2] + 1.0];
    for e in &g.entities.list {
        if e.removed || e.dim != dim {
            continue;
        }
        let entity::Kind::Minecart(mc) = e.kind else { continue };
        let slots = match mc.kind {
            MinecartKind::Chest => 27,
            MinecartKind::Hopper => 5,
            _ => continue,
        };
        let emin = [e.pos[0] - 0.49, e.pos[1], e.pos[2] - 0.49];
        let emax = [e.pos[0] + 0.49, e.pos[1] + 0.7, e.pos[2] + 0.49];
        if emin[0] < bmax[0] && emax[0] > bmin[0] && emin[1] < bmax[1] && emax[1] > bmin[1] && emin[2] < bmax[2] && emax[2] > bmin[2] {
            return Some((e.eid, slots));
        }
    }
    None
}

fn read_minecart_items(g: &Game, eid: i32, slots: usize) -> Vec<Stack> {
    g.ent_meta
        .get(&eid)
        .and_then(|m| m.extra.as_ref())
        .and_then(|t| t.get("Items"))
        .map(|t| blockent::items_from_tag(t, slots))
        .unwrap_or_else(|| vec![Stack::EMPTY; slots])
}

fn write_minecart_items(g: &mut Game, eid: i32, items: &[Stack]) {
    let meta = g.ent_meta.entry(eid).or_default();
    let extra = meta.extra.get_or_insert_with(rine_protocol::nbt::Tag::compound);
    blockent::put(extra, "Items", blockent::items_tag(items));
}

fn eject_into_minecart(g: &mut Game, st: &mut State, dp: DimPos, dst_pos: BlockPos) -> bool {
    let (dim, _) = dp;
    let Some((eid, slots)) = find_container_minecart(g, dim, dst_pos) else { return false };
    let mut cart = read_minecart_items(g, eid, slots);
    let mut mine = [Stack::EMPTY; 5];
    if let Some(v) = st.chests.get(&dp) {
        for (dst, src) in mine.iter_mut().zip(v.iter()) {
            *dst = src.clone();
        }
    }
    for (hslot, s) in mine.iter().enumerate() {
        if s.is_empty() {
            continue;
        }
        let max_s = s.effective_max_stack();
        let inserted = cart.iter_mut().any(|dst| {
            if dst.is_empty() {
                *dst = s.with_count(1);
                true
            } else if dst.count < max_s && same(dst, s) {
                dst.count += 1;
                true
            } else {
                false
            }
        });
        if inserted {
            if let Some(v) = st.chests.get_mut(&dp) {
                if let Some(cur) = v.get_mut(hslot) {
                    cur.count -= 1;
                    if cur.count <= 0 {
                        *cur = Stack::EMPTY;
                    }
                }
            }
            write_minecart_items(g, eid, &cart);
            return true;
        }
    }
    false
}

fn suck_from_minecart(g: &mut Game, st: &mut State, now: u64, dim: DimensionId, above: BlockPos, me: Ct) -> Option<bool> {
    let (eid, slots) = find_container_minecart(g, dim, above)?;
    let mut cart = read_minecart_items(g, eid, slots);
    for cslot in 0..cart.len() {
        if cart[cslot].is_empty() {
            continue;
        }
        let left = add_item(st, now, None, me, cart[cslot].with_count(1), None);
        if left.is_empty() {
            cart[cslot].count -= 1;
            if cart[cslot].count <= 0 {
                cart[cslot] = Stack::EMPTY;
            }
            write_minecart_items(g, eid, &cart);
            return Some(true);
        }
    }
    Some(false)
}

#[inline]
fn is_special_container(st: u16) -> bool {
    super::blocks::decorated_pot::is_decorated_pot(st)
        || super::blocks::shelf::is_shelf(st)
        || blocks().state(st).block == lut().composter_block
}

/// Inserts 1 item from `s` into `DecoratedPot`, `*_shelf`, or `Composter` (`Some(true/false)`), or `None` if not special.
#[allow(clippy::too_many_arguments)]
fn insert_into_special(
    g: &mut Game, dim: DimensionId, dst_pos: BlockPos, dst_st: u16, f: [i32; 3], s: &Stack, wobble: bool, changed: &mut Vec<DimPos>,
) -> Option<bool> {
    let cp = ChunkPos::new(dst_pos.x >> 4, dst_pos.z >> 4);
    if super::blocks::decorated_pot::is_decorated_pot(dst_st) {
        let type_id = blockent::type_of_block(blocks().block_of(dst_st).id)?;
        let mut pot = g.dim_world(dim).chunks.get(&cp).and_then(|sc| blockent::find(&sc.chunk, dst_pos))
            .map(|be| super::blocks::decorated_pot::DecoratedPot::from_nbt(be.nbt.as_ref())).unwrap_or_default();
        let Some(pitch) = pot.try_insert_one(s) else { return Some(false) };
        if let Some(ch) = g.dim_world_mut(dim).chunk_mut(cp) { blockent::upsert_be(ch, dst_pos, type_id, pot.to_nbt()); }
        if wobble {
            let ev = out::frame(out::block_event(dst_pos, super::blocks::decorated_pot::EVENT_POT_WOBBLES, super::blocks::decorated_pot::WOBBLE_POSITIVE, super::blocks::decorated_pot::block_id()));
            g.send_chunk_viewers_dim(dim, cp, &ev);
            super::track::sound_near_dim(g, dim, super::blocks::decorated_pot::SOUND_INSERT, 4, [dst_pos.x as f64 + 0.5, dst_pos.y as f64 + 0.5, dst_pos.z as f64 + 0.5], 1.0, pitch, None);
        }
        changed.push((dim, dst_pos));
        return Some(true);
    }
    if super::blocks::shelf::is_shelf(dst_st) {
        let type_id = blockent::type_of_block(blocks().block_of(dst_st).id)?;
        let mut sh = g.dim_world(dim).chunks.get(&cp).and_then(|sc| blockent::find(&sc.chunk, dst_pos))
            .map(|be| super::blocks::shelf::Shelf::from_nbt(be.nbt.as_ref())).unwrap_or_default();
        let max_s = s.effective_max_stack();
        let slot = (0..super::blocks::shelf::SLOTS).find(|&i| sh.items[i].is_empty() || (sh.items[i].same_kind(s) && sh.items[i].count < max_s));
        let Some(si) = slot else { return Some(false) };
        if sh.items[si].is_empty() { sh.items[si] = s.with_count(1); } else { sh.items[si].count += 1; }
        let nbt = sh.to_nbt();
        if let Some(ch) = g.dim_world_mut(dim).chunk_mut(cp) { blockent::upsert_be(ch, dst_pos, type_id, Some(nbt.clone())); }
        g.send_chunk_viewers_dim(dim, cp, &out::frame(out::block_entity_data(dst_pos, type_id, &nbt)));
        changed.push((dim, dst_pos));
        return Some(true);
    }
    let l = lut();
    if blocks().state(dst_st).block == l.composter_block {
        let lvl = super::blocks::props::geti(dst_st, super::blocks::props::Pr::Level);
        if f != [0, -1, 0] || lvl >= 7 { return Some(false); }
        let chance = match s.compostable_layers() {
            crate::components::item_behavior::ComponentOverride::Default => super::blocks::uses::compost_chance(s.item),
            crate::components::item_behavior::ComponentOverride::Removed => None,
            crate::components::item_behavior::ComponentOverride::Custom(v) => (v > 0).then_some(v.clamp(0, 100) as u8),
        };
        let Some(ch) = chance else { return Some(false) };
        let added = lvl == 0 || (rand_int(100) as u8) < ch;
        if added {
            let nl = (lvl + 1).min(7);
            g.dim_world_mut(dim).set_block(dst_pos, l.composter_levels[nl as usize]);
            let due = g.tick + 20;
            if nl == 7 { g.dim_world_mut(dim).redstone.schedule_at(dst_pos, l.composter_block, due, 0); }
        }
        g.send_chunk_viewers_dim(dim, cp, &out::frame(out::level_event(1500, dst_pos, i32::from(added))));
        changed.push((dim, dst_pos));
        return Some(true);
    }
    None
}

fn eject_into_decorated_pot(g: &mut Game, st: &mut State, dp: DimPos, dst_pos: BlockPos, dst_st: u16, f: [i32; 3], changed: &mut Vec<DimPos>) -> bool {
    let mut mine = [Stack::EMPTY; 5];
    if let Some(v) = st.chests.get(&dp) {
        for (dst, src) in mine.iter_mut().zip(v.iter()) { *dst = src.clone(); }
    }
    for (slot, s) in mine.iter().enumerate() {
        if s.is_empty() { continue; }
        if insert_into_special(g, dp.0, dst_pos, dst_st, f, s, false, changed) == Some(true) {
            if let Some(cur) = st.chests.get_mut(&dp).and_then(|v| v.get_mut(slot)) {
                cur.count -= 1;
                if cur.count <= 0 { *cur = Stack::EMPTY; }
            }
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
    dp: DimPos,
    me: Ct,
    index: &mut Option<Vec<((u8, i32, i32), usize)>>,
    cand: &mut Vec<usize>,
    changed: &mut Vec<DimPos>,
) -> bool {
    let (dim, pos) = dp;
    let above = pos.offset(0, 1, 0);
    if g.dim_world(dim).is_loaded(above.x, above.z) {
        let ast = g.dim_world(dim).get_block(above.x, above.y, above.z);
        let cp = ChunkPos::new(above.x >> 4, above.z >> 4);
        if super::blocks::decorated_pot::is_decorated_pot(ast) {
            let Some(type_id) = blockent::type_of_block(blocks().block_of(ast).id) else { return false };
            let mut pot = g.dim_world(dim).chunks.get(&cp).and_then(|sc| blockent::find(&sc.chunk, above))
                .map(|be| super::blocks::decorated_pot::DecoratedPot::from_nbt(be.nbt.as_ref())).unwrap_or_default();
            if !pot.item.is_empty() && add_item(st, now, None, me, pot.item.with_count(1), None).is_empty() {
                let _ = pot.take_one();
                if let Some(ch) = g.dim_world_mut(dim).chunk_mut(cp) { blockent::upsert_be(ch, above, type_id, pot.to_nbt()); }
                changed.push((dim, above));
                return true;
            }
            return false;
        }
        if super::blocks::shelf::is_shelf(ast) {
            let Some(type_id) = blockent::type_of_block(blocks().block_of(ast).id) else { return false };
            let mut sh = g.dim_world(dim).chunks.get(&cp).and_then(|sc| blockent::find(&sc.chunk, above))
                .map(|be| super::blocks::shelf::Shelf::from_nbt(be.nbt.as_ref())).unwrap_or_default();
            for s in &mut sh.items {
                if !s.is_empty() && add_item(st, now, None, me, s.with_count(1), None).is_empty() {
                    s.count -= 1;
                    if s.count <= 0 { *s = Stack::EMPTY; }
                    let nbt = sh.to_nbt();
                    if let Some(ch) = g.dim_world_mut(dim).chunk_mut(cp) { blockent::upsert_be(ch, above, type_id, Some(nbt.clone())); }
                    g.send_chunk_viewers_dim(dim, cp, &out::frame(out::block_entity_data(above, type_id, &nbt)));
                    changed.push((dim, above));
                    return true;
                }
            }
            return false;
        }
        let l = lut();
        if blocks().state(ast).block == l.composter_block {
            if super::blocks::props::geti(ast, super::blocks::props::Pr::Level) == 8 && l.bone_meal_id != 0 {
                if add_item(st, now, None, me, Stack::new(l.bone_meal_id, 1), None).is_empty() {
                    g.dim_world_mut(dim).set_block(above, l.composter_levels[0]);
                    changed.push((dim, above));
                    return true;
                }
            }
            return false;
        }
    }
    if let Some(src) = container_at(g, st, dim, above) {
        let mut buf = [Stack::EMPTY; 54];
        let len = ct_read(st, src, &mut buf).len();
        // `JukeboxBlockEntity.canTakeItem`: destination hopper must have at least one empty slot.
        if matches!(src, Ct::Jukebox(_)) && !ct_read(st, me, &mut [Stack::EMPTY; 54]).iter().any(Stack::is_empty) {
            return false;
        }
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
                if let Ct::Store { src: Src::Entity(eid), .. } = src {
                    if let Some(items) = st.entity_stores.get(&eid) {
                        write_minecart_items(g, eid, items);
                    }
                }
                let (bs, bn) = ct_blocks(src);
                changed.extend_from_slice(&bs[..bn]);
                return true;
            }
        }
        return false;
    }
    if let Some(pulled) = suck_from_minecart(g, st, now, dim, above, me) {
        return pulled;
    }
    let ast = g.dim_world(dim).get_block(above.x, above.y, above.z);
    let binfo = blocks().state(ast);
    if binfo.flags & flag::FULL_CUBE != 0 && !inv_state(ast).does_not_block_hoppers {
        return false;
    }
    let idx = index.get_or_insert_with(|| {
        let mut v: Vec<((u8, i32, i32), usize)> = Vec::new();
        for (i, e) in g.entities.list.iter().enumerate() {
            if !e.removed && matches!(e.kind, Kind::Item { .. }) {
                v.push(((dim_key(e.dim), e.pos[0].floor() as i32, e.pos[2].floor() as i32), i));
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
    let dk = dim_key(dim);
    let (minx, maxx) = (pos.x as f64, pos.x as f64 + 1.0);
    let (miny, maxy) = (pos.y as f64 + 11.0 / 16.0, pos.y as f64 + 2.0);
    let (minz, maxz) = (pos.z as f64, pos.z as f64 + 1.0);
    cand.clear();
    for dx in -1..=1 {
        for dz in -1..=1 {
            let key = (dk, pos.x + dx, pos.z + dz);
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
        if e.removed || e.dim != dim {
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
            let (pd, hp) = match ent.kind { Kind::Item { pickup_delay, health, .. } => (pickup_delay, health), _ => (0, 5) };
            g.entities.extra.push((eid, out::frame(out::Meta::new(eid).item(8, &left).finish())));
            ent.kind = Kind::Item { stack: left, pickup_delay: pd, health: hp };
            return true;
        }
    }
    false
}

// ------------------------------------------------------------------ dispensers

/// `DispenserBlock.dispenseFrom` / `DropperBlock.dispenseFrom` / `CrafterBlock.dispenseFrom`.
pub fn dispense_in(g: &mut Game, dim: DimensionId, pos: BlockPos, state: u16) {
    if let Some(dir_id) = crafter::front_dir(state) {
        containers::dispense_crafter_in(g, dim, pos, state, dir_id);
        return;
    }
    let dp = (dim, pos);
    let name = short(state);
    let mut st = lock_state();
    st.chests.entry(dp).or_insert_with(|| vec![Stack::EMPTY; 9]);
    let items = st.chests.get(&dp).cloned().unwrap_or_default();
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
        g.send_chunk_viewers_dim(dim, ChunkPos::new(pos.x >> 4, pos.z >> 4), &f);
        return;
    }
    let slot = pick as usize;
    let stack = items[slot].clone();
    let facing = blocks().get_prop(state, "facing").unwrap_or("north");
    let f = dir_of(facing);
    let mut changed: Vec<DimPos> = vec![dp];
    let mut extra_item: Option<Stack> = None;
    let remaining = if name == "dropper" {
        let dst_pos = rel(pos, f);
        let special = g.dim_world(dim).is_loaded(dst_pos.x, dst_pos.z).then(|| {
            let dst_st = g.dim_world(dim).get_block(dst_pos.x, dst_pos.y, dst_pos.z);
            insert_into_special(g, dim, dst_pos, dst_st, f, &stack, true, &mut changed)
        }).flatten();
        match special {
            Some(true) => { let mut r = stack; r.count -= 1; r }
            Some(false) => stack,
            None => match container_at(g, &mut st, dim, dst_pos) {
                Some(into) => {
                    let face = Some(dir_index([-f[0], -f[1], -f[2]]));
                    let left = add_item(&mut st, g.tick, None, into, stack.with_count(1), face);
                    if left.is_empty() {
                        if let Ct::Store { src: Src::Entity(eid), .. } = into {
                            if let Some(items) = st.entity_stores.get(&eid) { write_minecart_items(g, eid, items); }
                        }
                        let (bs, bn) = ct_blocks(into);
                        changed.extend_from_slice(&bs[..bn]);
                        let mut r = stack; r.count -= 1; r
                    } else { stack }
                }
                None => { drop_one(g, dim, pos, f, stack.clone()); let mut r = stack; r.count -= 1; r }
            },
        }
    } else {
        let dir_id = match f {
            [0, -1, 0] => super::redstone::data::DOWN,
            [0, 1, 0] => super::redstone::data::UP,
            [0, 0, -1] => super::redstone::data::NORTH,
            [0, 0, 1] => super::redstone::data::SOUTH,
            [-1, 0, 0] => super::redstone::data::WEST,
            _ => super::redstone::data::EAST,
        };
        let equip_blocked = matches!(
            crate::components::item_behavior::equippable_override(stack.patch.as_deref()),
            crate::components::item_behavior::ComponentOverride::Removed
        ) || matches!(
            crate::components::item_behavior::equippable_override(stack.patch.as_deref()),
            crate::components::item_behavior::ComponentOverride::Custom(ref eq) if !eq.dispensable
        );
        drop(st);
        let outcome = if equip_blocked {
            super::blocks::dispenser::DispenseOutcome::fallback(stack.clone())
        } else {
            let tnt_ok = g.rules.bool_at(super::cmd::rules::IDX_TNT_EXPLODES);
            super::blocks::dispenser::dispense_item(g, dim, pos, dir_id, stack.clone(), tnt_ok)
        };
        let rem = if outcome.handled {
            extra_item = outcome.extra;
            outcome.remaining
        } else if is_dispensable_equipment(&stack) {
            if !try_dispense_equipment(g, dim, pos, f, &stack) {
                drop_one(g, dim, pos, f, stack.clone());
            }
            let mut r = stack;
            r.count -= 1;
            r
        } else {
            drop_one(g, dim, pos, f, stack.clone());
            let mut r = stack;
            r.count -= 1;
            r
        };
        st = lock_state();
        rem
    };
    let mut v = st.chests.get(&dp).cloned().unwrap_or_default();
    if slot < v.len() {
        v[slot] = if remaining.count > 0 { remaining } else { Stack::EMPTY };
    }
    let mut overflow_extra: Option<Stack> = None;
    if let Some(mut extra) = extra_item {
        if !extra.is_empty() {
            let max = extra.effective_max_stack();
            for s in &mut v {
                if extra.is_empty() { break; }
                if !s.is_empty() && s.same_kind(&extra) && s.count < max {
                    let add = extra.count.min(max - s.count);
                    s.count += add; extra.count -= add;
                }
            }
            for s in &mut v {
                if extra.is_empty() { break; }
                if s.is_empty() { *s = std::mem::take(&mut extra); break; }
            }
            if !extra.is_empty() { overflow_extra = Some(extra); }
        }
    }
    st.chests.insert(dp, v);
    st.dirty.insert(dp);
    for &p in &changed { containers::sync_bookshelf_block(g, &st, p); containers::sync_jukebox_block(g, &mut st, p); containers::refresh_viewers(g, &mut st, p); }
    drop(st);
    if let Some(extra) = overflow_extra { drop_one(g, dim, pos, f, extra); }
    for (cdim, cpos) in changed { super::redstone::container_changed(g.dim_world_mut(cdim), cpos); }
}

/// Returns `true` if `stack` has a dispensable `Equippable` component (custom or default).
pub fn is_dispensable_equipment(stack: &Stack) -> bool {
    use crate::components::item_behavior::{equippable_override, ComponentOverride};
    if stack.is_empty() { return false; }
    match equippable_override(stack.patch.as_deref()) {
        ComponentOverride::Removed => false,
        ComponentOverride::Custom(eq) => eq.dispensable,
        ComponentOverride::Default => matches!(crate::item_use::kind(stack.item), crate::item_use::ItemUseKind::Equippable(_)),
    }
}

/// Vanilla `EquipmentDispenseItemBehavior.dispenseEquipment` (`minecraft:equippable.dispensable`).
pub fn try_dispense_equipment(g: &mut Game, dim: DimensionId, pos: BlockPos, f: [i32; 3], stack: &Stack) -> bool {
    use crate::components::item_behavior::{equippable_override, ComponentOverride};
    let (player_slot, mob_slot, sound, custom_spec) = match equippable_override(stack.patch.as_deref()) {
        ComponentOverride::Removed => return false,
        ComponentOverride::Custom(eq) => {
            if !eq.dispensable { return false; }
            let pslot = eq.allows_player.then_some(eq.player_slot).flatten();
            let mslot = match eq.slot.as_str() {
                "mainhand" => Some(0usize), "offhand" => Some(1), "feet" => Some(2),
                "legs" => Some(3), "chest" => Some(4), "head" => Some(5), _ => None,
            };
            (pslot, mslot, eq.sound.clone(), Some(eq))
        }
        ComponentOverride::Default => {
            let crate::item_use::ItemUseKind::Equippable(def) = crate::item_use::kind(stack.item) else { return false };
            let ps = def.slot as usize;
            let mslot = match ps { 5 => Some(5usize), 6 => Some(4), 7 => Some(3), 8 => Some(2), 45 => Some(1), _ => None };
            (Some(ps), mslot, def.sound.to_string(), None)
        }
    };
    let tbp = rel(pos, f);
    let (minx, maxx, miny, maxy, minz, maxz) = (tbp.x as f64, tbp.x as f64 + 1.0, tbp.y as f64, tbp.y as f64 + 1.0, tbp.z as f64, tbp.z as f64 + 1.0);
    if let Some(pslot) = player_slot {
        let hit_player = g.players.iter().enumerate().find_map(|(idx, po)| {
            let p = po.as_ref()?;
            (p.dim == dim && p.gamemode != 3 && p.health > 0.0 && p.inv.slots[pslot].is_empty()
                && p.pos[0] + 0.3 > minx && p.pos[0] - 0.3 < maxx && p.pos[1] + 1.8 > miny
                && p.pos[1] < maxy && p.pos[2] + 0.3 > minz && p.pos[2] - 0.3 < maxz)
                .then_some((idx, p.pos))
        });
        if let Some((pidx, ppos)) = hit_player {
            let eq_stack = stack.with_count(1);
            if let Some(p) = g.player(pidx) {
                let sid = p.inv.state_id;
                p.inv.slots[pslot] = eq_stack.clone();
                p.send(out::container_slot(0, sid, pslot as i16, &eq_stack));
            }
            super::track::equipment_changed(g, pidx);
            super::track::sound_near_dim(g, dim, &sound, super::survival::SOUND_PLAYERS, ppos, 1.0, 1.0, None);
            g.send_chunk_viewers_dim(dim, ChunkPos::new(pos.x >> 4, pos.z >> 4), &out::frame(out::level_event(1000, pos, 0)));
            return true;
        }
    }
    if let Some(mslot) = mob_slot {
        let hit_mob = g.entities.list.iter().enumerate().find_map(|(i, e)| {
            if e.removed || e.dim != dim { return None; }
            let Kind::Mob(ref mob) = e.kind else { return None };
            if mob.dead || mob.equip.as_ref().is_some_and(|me| !me.slots[mslot].is_empty()) { return None; }
            if let Some(ref eq) = custom_spec {
                let ent_name = rine_data::get().entities.list.get(mob.ty as usize).map_or("", |info| info.name.as_str());
                if !eq.allows_entity(ent_name) { return None; }
            }
            let (w, h) = e.size();
            let hw = w * 0.5;
            (e.pos[0] + hw > minx && e.pos[0] - hw < maxx && e.pos[1] + h > miny && e.pos[1] < maxy
                && e.pos[2] + hw > minz && e.pos[2] - hw < maxz).then_some((i, e.eid, e.pos))
        });
        if let Some((eidx, eid, epos)) = hit_mob {
            let eq_stack = stack.with_count(1);
            if let Kind::Mob(ref mut mob) = g.entities.list[eidx].kind {
                let equip = mob.equip.get_or_insert_with(|| Box::new(super::entity::ai::equip::MobEquip::default()));
                equip.slots[mslot] = eq_stack.clone();
                equip.drop_chances[mslot] = 2.0;
                mob.persistence_required = true;
            }
            let eq_pkt = rine_protocol::frame::packet(rine_protocol::ids::play::C_SET_EQUIPMENT, |b| {
                use rine_protocol::Writer;
                b.w_varint(eid);
                b.w_u8(mslot as u8);
                out::write_stack(b, &eq_stack);
            });
            g.entities.extra.push((eid, out::frame(eq_pkt)));
            super::track::sound_near_dim(g, dim, &sound, super::survival::SOUND_NEUTRAL, epos, 1.0, 1.0, None);
            g.send_chunk_viewers_dim(dim, ChunkPos::new(pos.x >> 4, pos.z >> 4), &out::frame(out::level_event(1000, pos, 0)));
            return true;
        }
    }
    false
}

/// `DefaultDispenseItemBehavior.spawnItem` position/velocity without sound/smoke.
pub(super) fn spawn_dispensed_item(g: &mut Game, dim: DimensionId, pos: BlockPos, f: [i32; 3], stack: Stack) {
    let mut at = [pos.x as f64 + 0.5 + 0.7 * f[0] as f64, pos.y as f64 + 0.5 + 0.7 * f[1] as f64, pos.z as f64 + 0.5 + 0.7 * f[2] as f64];
    at[1] -= if f[1] != 0 { 0.125 } else { 0.15625 };
    let pow = rand() * 0.1 + 0.2;
    let spread = 0.0172275 * 6.0;
    let tri = |m: f64| m + spread * (rand() - rand());
    let vel = [tri(f[0] as f64 * pow), tri(0.2), tri(f[2] as f64 * pow)];
    entity::spawn_item_in(g, dim, at, vel, stack, 0);
}

/// Attempts to insert `remaining` into a container at `(dim, pos + f)` (`CrafterBlock.dispenseItem`).
pub(super) fn insert_into_facing(g: &Game, st: &mut State, dim: DimensionId, pos: BlockPos, f: [i32; 3], mut remaining: Stack, changed: &mut Vec<DimPos>) -> Stack {
    let Some(into) = container_at(g, st, dim, rel(pos, f)) else { return remaining };
    let face = Some(dir_index([-f[0], -f[1], -f[2]]));
    let orig_count = remaining.count;
    let one_by_one = matches!(into, Ct::Crafter(..)) || remaining.count > ct_max_stack(into);
    while !remaining.is_empty() {
        let old = remaining.count;
        if one_by_one {
            if !add_item(st, g.tick, None, into, remaining.with_count(1), face).is_empty() { break; }
            remaining.count -= 1;
            if remaining.count <= 0 { remaining = Stack::EMPTY; }
        } else {
            remaining = add_item(st, g.tick, None, into, remaining, face);
            if remaining.count == old { break; }
        }
    }
    if remaining.count < orig_count {
        let (bs, bn) = ct_blocks(into);
        changed.extend_from_slice(&bs[..bn]);
    }
    remaining
}

/// `DefaultDispenseItemBehavior`: one item flies out of the front, with the
/// dispense sound (1000) and smoke (2000).
fn drop_one(g: &mut Game, dim: DimensionId, pos: BlockPos, f: [i32; 3], stack: Stack) {
    spawn_dispensed_item(g, dim, pos, f, stack.with_count(1));
    let c = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    g.send_chunk_viewers_dim(dim, c, &out::frame(out::level_event(1000, pos, 0)));
    let d3 = match f { [0, -1, 0] => 0, [0, 1, 0] => 1, [0, 0, -1] => 2, [0, 0, 1] => 3, [-1, 0, 0] => 4, _ => 5 };
    g.send_chunk_viewers_dim(dim, c, &out::frame(out::level_event(2000, pos, d3)));
}

// ------------------------------------------------------------------ chests

/// `ChestBlock.getStateForPlacement`: joins a single chest of the same kind
/// beside the new one (sneaking on a side face picks that chest).
pub fn chest_placement(g: &Game, state: u16, pos: BlockPos, clicked_face: u8, sneaking: bool) -> u16 {
    chest_placement_in(g, DimensionId::Overworld, state, pos, clicked_face, sneaking)
}

pub fn chest_placement_in(g: &Game, dim: DimensionId, state: u16, pos: BlockPos, clicked_face: u8, sneaking: bool) -> u16 {
    let b = blocks();
    if !is_chest(short(state)) { return state; }
    let block = b.block_of(state).id;
    let facing = dir_of(b.get_prop(state, "facing").unwrap_or("north"));
    let w = g.dim_world(dim);
    let cand = |d: [i32; 3]| -> Option<[i32; 3]> {
        let p = rel(pos, d);
        let s = w.get_block(p.x, p.y, p.z);
        (b.block_of(s).id == block && b.get_prop(s, "type") == Some("single")).then(|| dir_of(b.get_prop(s, "facing").unwrap_or("north")))
    };
    let face_dir = [[0, -1, 0], [0, 1, 0], [0, 0, -1], [0, 0, 1], [-1, 0, 0], [1, 0, 0]][clicked_face.min(5) as usize];
    let (mut ty, mut fac) = ("single", facing);
    if clicked_face >= 2 && sneaking {
        let toward = [-face_dir[0], -face_dir[1], -face_dir[2]];
        if let Some(nf) = cand(toward) {
            if (nf[0] != 0) != (face_dir[0] != 0) {
                fac = nf;
                ty = if [fac[2], 0, -fac[0]] == toward { "right" } else { "left" };
            }
        }
    }
    if ty == "single" && !sneaking {
        if cand([-fac[2], 0, fac[0]]) == Some(fac) { ty = "left"; } else if cand([fac[2], 0, -fac[0]]) == Some(fac) { ty = "right"; }
    }
    let fname = match fac { [0, 0, -1] => "north", [0, 0, 1] => "south", [-1, 0, 0] => "west", _ => "east" };
    let s = b.with_prop(state, "facing", fname).unwrap_or(state);
    b.with_prop(s, "type", ty).unwrap_or(s)
}

/// `ChestBlock.updateShape` for every horizontal neighbour at once.
pub fn chest_update_in(g: &Game, dim: DimensionId, pos: BlockPos, state: u16) -> Option<u16> {
    let b = blocks();
    if !is_chest(short(state)) { return None; }
    let block = b.block_of(state).id;
    let ty = b.get_prop(state, "type")?;
    let w = g.dim_world(dim);
    if ty == "single" {
        for d in [[0, 0, -1], [0, 0, 1], [-1, 0, 0], [1, 0, 0]] {
            let p = rel(pos, d);
            let s = w.get_block(p.x, p.y, p.z);
            if b.block_of(s).id != block { continue; }
            let nt = b.get_prop(s, "type")?;
            if nt != "single" && b.get_prop(s, "facing") == b.get_prop(state, "facing") && connected_dir(s) == Some([-d[0], 0, -d[2]]) {
                return b.with_prop(state, "type", if nt == "left" { "right" } else { "left" });
            }
        }
        None
    } else {
        let d = connected_dir(state)?;
        let p = rel(pos, d);
        let s = w.get_block(p.x, p.y, p.z);
        (b.block_of(s).id != block).then(|| b.with_prop(state, "type", "single")).flatten()
    }
}

#[cfg(test)]
#[path = "blocks/blockinv_tests.rs"]
mod tests;
