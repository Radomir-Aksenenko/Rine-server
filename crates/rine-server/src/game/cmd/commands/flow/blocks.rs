//! /setblock, /fill, /clone, /fillbiome (`SetBlockCommand`, `FillCommand`,
//! `CloneCommands`, `FillBiomeCommand`).
//!
//! Block changes go through `World::set_block`, which batches client packets
//! per section. Neighbour updates run from the settle pass of the tick, so
//! `strict` only drops the positions this command queued for that pass.

use crate::game::cmd::commands::execute::{block_test_dim, block_test_in_world};
use crate::game::cmd::{lit, Commands, Ctx};
use crate::game::{containers, entity, loot, Game};
use crate::out;
use rine_command::args::block::BlockPredicate;
use rine_command::args::Arg;
use rine_command::{CmdError, CmdResult};
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use rine_protocol::BlockPos;
use rine_world::chunk::BlockEntity;
use rine_world::{ChunkPos, DimensionId};

const BIOME_REG: &str = "minecraft:worldgen/biome";

pub fn register(c: &mut Commands) {
    c.exec("setblock pos block", |x| setblock(x, false, false, false));
    c.exec("setblock pos block replace", |x| setblock(x, false, false, false));
    c.exec("setblock pos block destroy", |x| setblock(x, true, false, false));
    c.exec("setblock pos block keep", |x| setblock(x, false, true, false));
    c.exec("setblock pos block strict", |x| setblock(x, false, false, true));
    // every executable path under each command gets the same executor;
    // the executor reads the literals of `x.path()` to pick the mode
    for p in paths(c, "fill ") {
        c.exec(p, fill_cmd);
    }
    for p in paths(c, "clone ") {
        c.exec(p, clone_cmd);
    }
    for p in paths(c, "fillbiome ") {
        c.exec(p, fillbiome_cmd);
    }
}

fn paths(c: &Commands, prefix: &str) -> Vec<&'static str> {
    c.tree.nodes.iter().filter(|n| n.executable && n.path.starts_with(prefix)).map(|n| n.path).collect()
}

// ---- shared helpers ------------------------------------------------------

struct Lut {
    air: u16,
    water: u16,
    barrier: u16,
}

fn lut() -> &'static Lut {
    static LUT: std::sync::OnceLock<Lut> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let blocks = &rine_data::get().blocks;
        Lut {
            air: blocks.default_state("minecraft:air"),
            water: blocks.default_state("minecraft:water"),
            barrier: blocks.default_state("minecraft:barrier"),
        }
    })
}

#[inline]
fn bp(p: [i32; 3]) -> BlockPos {
    BlockPos::new(p[0], p[1], p[2])
}

#[inline]
fn in_world_y(dim: DimensionId, y: i32) -> bool {
    (dim.min_y()..=dim.max_y()).contains(&y)
}

#[inline]
fn is_air(state: u16) -> bool {
    rine_data::get().blocks.is_air(state)
}

#[inline]
fn air_state() -> u16 {
    lut().air
}

/// `BlockEntityType` id for a block state, by vanilla type name. Only
/// block entity types that exist in the registry are returned.
#[inline]
fn be_type_id(state: u16) -> Option<u32> {
    crate::game::blockent::type_of_block(rine_data::get().blocks.states[state as usize].block as u32)
}

/// Drop the keys `BlockEntity.loadCustomOnly` ignores (position and id).
fn clean_nbt(t: &Tag) -> Tag {
    match t {
        Tag::Compound(v) => Tag::Compound(v.iter().filter(|(k, _)| !matches!(k.as_str(), "x" | "y" | "z" | "id")).cloned().collect()),
        o => o.clone(),
    }
}

fn remove_be(g: &mut Game, dim: DimensionId, p: [i32; 3]) {
    let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&ChunkPos::new(p[0] >> 4, p[2] >> 4)) else { return };
    if slot.chunk.block_entities.is_empty() {
        return;
    }
    let (lx, lz, y) = ((p[0] & 15) as u8, (p[2] & 15) as u8, p[1] as i16);
    let before = slot.chunk.block_entities.len();
    slot.chunk.block_entities.retain(|b| !(b.x == lx && b.z == lz && b.y == y));
    if slot.chunk.block_entities.len() != before {
        slot.chunk.version += 1;
        slot.chunk.dirty = true;
    }
}

fn set_be(g: &mut Game, dim: DimensionId, p: [i32; 3], type_id: u32, nbt: Tag) {
    let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&ChunkPos::new(p[0] >> 4, p[2] >> 4)) else { return };
    let (lx, lz, y) = ((p[0] & 15) as u8, (p[2] & 15) as u8, p[1] as i16);
    slot.chunk.block_entities.retain(|b| !(b.x == lx && b.z == lz && b.y == y));
    slot.chunk.block_entities.push(BlockEntity { x: lx, y, z: lz, type_id, nbt: Some(nbt) });
    slot.chunk.version += 1;
    slot.chunk.dirty = true;
}

/// Block entity at `p`: its type and saved NBT (with live container items overlaid).
fn be_at(g: &Game, dim: DimensionId, p: [i32; 3]) -> Option<(u32, Tag)> {
    let slot = g.dim_world(dim).chunks.get(&ChunkPos::new(p[0] >> 4, p[2] >> 4))?;
    let (lx, lz, y) = ((p[0] & 15) as u8, (p[2] & 15) as u8, p[1] as i16);
    let be = slot.chunk.block_entities.iter().find(|b| b.x == lx && b.z == lz && b.y == y)?;
    let mut nbt = be.nbt.clone().unwrap_or_else(Tag::compound);
    let pos = bp(p);
    if let Some(items) = crate::game::containers::block_items_in(dim, pos) {
        crate::game::blockent::put(&mut nbt, "Items", crate::game::blockent::items_tag(&items));
    }
    Some((be.type_id, nbt))
}

/// Set a state like `level.setBlock(pos, state, flags)`: false when the
/// chunk is not loaded or the state did not change. A changed position
/// loses its old block entity.
fn set_state(g: &mut Game, dim: DimensionId, p: [i32; 3], state: u16) -> bool {
    if !in_world_y(dim, p[1]) || !g.dim_world(dim).is_loaded(p[0], p[2]) {
        return false;
    }
    let old = g.dim_world_mut(dim).set_block(bp(p), state);
    if old == state {
        return false;
    }
    containers::block_removed_in(g, dim, bp(p), old);
    remove_be(g, dim, p);
    true
}

/// `BlockInput.place`: the state, then the block entity NBT when the block
/// has one (empty compound when no explicit tag was given, matching `EntityBlock`).
fn place(g: &mut Game, dim: DimensionId, p: [i32; 3], state: u16, nbt: Option<&Tag>) -> bool {
    let changed = set_state(g, dim, p, state);
    if !changed {
        let Some(t) = nbt else { return false };
        let Some(ty) = be_type_id(state) else { return false };
        if !in_world_y(dim, p[1]) || !g.dim_world(dim).is_loaded(p[0], p[2]) {
            return false;
        }
        containers::block_removed_in(g, dim, bp(p), state);
        set_be(g, dim, p, ty, clean_nbt(t));
        crate::game::blockinv::block_entity_placed_in(g.dim_world_mut(dim), dim, bp(p), state);
        return true;
    }
    if let Some(ty) = be_type_id(state) {
        let tag = nbt.map(clean_nbt).unwrap_or_else(Tag::compound);
        set_be(g, dim, p, ty, tag);
        crate::game::blockinv::block_entity_placed_in(g.dim_world_mut(dim), dim, bp(p), state);
    }
    true
}

/// `Level.destroyBlock(pos, true)`: break particles, loot, container
/// contents, then air (or water for waterlogged blocks). False for air.
fn destroy_block(g: &mut Game, dim: DimensionId, p: [i32; 3]) -> bool {
    if !g.dim_world(dim).is_loaded(p[0], p[2]) {
        return false;
    }
    let st = g.dim_world(dim).get_block(p[0], p[1], p[2]);
    let blocks = &rine_data::get().blocks;
    if blocks.is_air(st) {
        return false;
    }
    let water = crate::game::blocks::props::getb(st, crate::game::blocks::props::Pr::Waterlogged);
    let l = lut();
    let new = if water { l.water } else { l.air };
    let f = out::frame_packet(rine_protocol::ids::play::C_LEVEL_EVENT, |b| {
        use rine_protocol::Writer;
        b.w_i32(2001);
        b.w_pos(bp(p));
        b.w_i32(st as i32);
        b.w_bool(false);
    });
    g.send_chunk_viewers_dim(dim, ChunkPos::new(p[0] >> 4, p[2] >> 4), &f);
    containers::block_removed_in(g, dim, bp(p), st);
    set_state(g, dim, p, new);
    let mut drops = Vec::new();
    loot::block_drops_into(st, 0, &mut drops);
    for (n, d) in drops.into_iter().enumerate() {
        let off = entity::rand_f64((p[0] as u64) ^ ((p[2] as u64) << 20) ^ ((p[1] as u64) << 40) ^ g.tick ^ n as u64);
        entity::spawn_item_in(
            g,
            dim,
            [p[0] as f64 + 0.25 + off * 0.5, p[1] as f64 + 0.25, p[2] as f64 + 0.25 + (1.0 - off) * 0.5],
            [(off - 0.5) * 0.2, 0.2, (0.5 - off) * 0.2],
            d,
            10,
        );
    }
    true
}

fn min_max(a: [i32; 3], b: [i32; 3]) -> ([i32; 3], [i32; 3]) {
    (
        [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])],
        [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])],
    )
}

/// Inclusive box volume (`BoundingBox` span product).
fn volume(lo: [i32; 3], hi: [i32; 3]) -> i64 {
    (hi[0] - lo[0] + 1) as i64 * (hi[1] - lo[1] + 1) as i64 * (hi[2] - lo[2] + 1) as i64
}

fn resolve_dimension(x: &Ctx, arg: &str) -> CmdResult<String> {
    let id = x.id(arg)?;
    let norm = if id.contains(':') { id.to_string() } else { format!("minecraft:{id}") };
    if DimensionId::from_key(&norm).is_some() || x.g.world_by_key(&norm).is_some() {
        Ok(norm)
    } else {
        Err(CmdError::tr("argument.dimension.invalid", vec![lit(id)]))
    }
}

fn set_state_world(w: &mut crate::game::world::World, p: [i32; 3], state: u16) -> bool {
    if !(w.min_y()..w.min_y() + w.height()).contains(&p[1]) || !w.is_loaded(p[0], p[2]) {
        return false;
    }
    let old = w.set_block(bp(p), state);
    if old == state {
        return false;
    }
    if let Some(slot) = w.chunks.get_mut(&ChunkPos::new(p[0] >> 4, p[2] >> 4)) {
        if !slot.chunk.block_entities.is_empty() {
            let (lx, lz, y) = ((p[0] & 15) as u8, (p[2] & 15) as u8, p[1] as i16);
            let before = slot.chunk.block_entities.len();
            slot.chunk.block_entities.retain(|b| !(b.x == lx && b.z == lz && b.y == y));
            if slot.chunk.block_entities.len() != before {
                slot.chunk.version += 1;
                slot.chunk.dirty = true;
            }
        }
    }
    true
}

fn set_be_world(w: &mut crate::game::world::World, p: [i32; 3], type_id: u32, nbt: Tag) {
    let Some(slot) = w.chunks.get_mut(&ChunkPos::new(p[0] >> 4, p[2] >> 4)) else { return };
    let (lx, lz, y) = ((p[0] & 15) as u8, (p[2] & 15) as u8, p[1] as i16);
    slot.chunk.block_entities.retain(|b| !(b.x == lx && b.z == lz && b.y == y));
    slot.chunk.block_entities.push(BlockEntity { x: lx, y, z: lz, type_id, nbt: Some(nbt) });
    slot.chunk.version += 1;
    slot.chunk.dirty = true;
}

fn place_world(w: &mut crate::game::world::World, p: [i32; 3], state: u16, nbt: Option<&Tag>) -> bool {
    let changed = set_state_world(w, p, state);
    if !changed {
        let Some(t) = nbt else { return false };
        let Some(ty) = be_type_id(state) else { return false };
        if !(w.min_y()..w.min_y() + w.height()).contains(&p[1]) || !w.is_loaded(p[0], p[2]) {
            return false;
        }
        set_be_world(w, p, ty, clean_nbt(t));
        return true;
    }
    if let Some(ty) = be_type_id(state) {
        let tag = nbt.map(clean_nbt).unwrap_or_else(Tag::compound);
        set_be_world(w, p, ty, tag);
    }
    true
}

fn destroy_block_world(w: &mut crate::game::world::World, p: [i32; 3]) -> Option<(bytes::Bytes, Vec<usize>)> {
    if !w.is_loaded(p[0], p[2]) {
        return None;
    }
    let st = w.get_block(p[0], p[1], p[2]);
    if rine_data::get().blocks.is_air(st) {
        return None;
    }
    let cp = ChunkPos::new(p[0] >> 4, p[2] >> 4);
    let viewers: Vec<usize> = w.chunks.get(&cp).map(|s| s.viewers.iter().copied().collect()).unwrap_or_default();
    let water = crate::game::blocks::props::getb(st, crate::game::blocks::props::Pr::Waterlogged);
    let l = lut();
    let new = if water { l.water } else { l.air };
    let f = out::frame_packet(rine_protocol::ids::play::C_LEVEL_EVENT, |b| {
        use rine_protocol::Writer;
        b.w_i32(2001);
        b.w_pos(bp(p));
        b.w_i32(st as i32);
        b.w_bool(false);
    });
    set_state_world(w, p, new);
    Some((f, viewers))
}

fn chunks_loaded_world(w: &crate::game::world::World, lo: [i32; 3], hi: [i32; 3]) -> bool {
    for cz in (lo[2] >> 4)..=(hi[2] >> 4) {
        for cx in (lo[0] >> 4)..=(hi[0] >> 4) {
            if !w.chunks.contains_key(&ChunkPos::new(cx, cz)) {
                return false;
            }
        }
    }
    true
}

// ---- /setblock -----------------------------------------------------------

/// `SetBlockCommand.setBlock`. `keep` tests the target is air, `destroy`
/// breaks the old block first, `strict` skips the neighbour pass.
fn setblock(x: &mut Ctx, destroy: bool, keep: bool, strict: bool) -> CmdResult<i32> {
    let dim_key = x.src.dim;
    let pos = x.block_pos("pos")?;
    let (state, nbt) = match x.arg("block")? {
        Arg::Block(b) => (b.state, b.nbt.clone()),
        _ => return Err(CmdError::key("commands.setblock.failed")),
    };
    let g = &mut *x.g;
    let placed = if let Some(dim) = DimensionId::from_key(dim_key) {
        if keep && !is_air(g.dim_world(dim).get_block(pos[0], pos[1], pos[2])) {
            return Err(CmdError::key("commands.setblock.failed"));
        }
        let mut place_needed = true;
        if destroy {
            destroy_block(g, dim, pos);
            place_needed = !is_air(state) || !is_air(g.dim_world(dim).get_block(pos[0], pos[1], pos[2]));
        }
        let mark = g.dim_world(dim).touched.len();
        let placed = !place_needed || place(g, dim, pos, state, nbt.as_ref());
        if strict {
            g.dim_world_mut(dim).touched.truncate(mark);
        }
        placed
    } else {
        let mut fx_out = None;
        let placed = if let Some(w) = g.world_by_key_mut(dim_key) {
            if keep && !is_air(w.get_block(pos[0], pos[1], pos[2])) {
                return Err(CmdError::key("commands.setblock.failed"));
            }
            let mut place_needed = true;
            if destroy {
                fx_out = destroy_block_world(w, pos);
                place_needed = !is_air(state) || !is_air(w.get_block(pos[0], pos[1], pos[2]));
            }
            let mark = w.touched.len();
            let placed = !place_needed || place_world(w, pos, state, nbt.as_ref());
            if strict {
                w.touched.truncate(mark);
            }
            placed
        } else {
            false
        };
        if let Some((f, viewers)) = fx_out {
            for v in viewers {
                if let Some(Some(pl)) = g.players.get_mut(v) {
                    pl.out.push(f.clone());
                }
            }
        }
        placed
    };
    if !placed {
        return Err(CmdError::key("commands.setblock.failed"));
    }
    x.success(Text::tr("commands.setblock.success", vec![lit(pos[0]), lit(pos[1]), lit(pos[2])]), true);
    Ok(1)
}

// ---- /fill ---------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum FillMode {
    Replace,
    Outline,
    Hollow,
    Destroy,
}

enum FillFilter {
    None,
    /// `keep`: only air positions.
    Air,
    Block(BlockPredicate),
}

/// Executor for every `fill` path; mode and strictness come from the path.
fn fill_cmd(x: &mut Ctx) -> CmdResult<i32> {
    let path = x.path();
    let mode = if path.contains(" outline") {
        FillMode::Outline
    } else if path.contains(" hollow") {
        FillMode::Hollow
    } else if path.contains(" destroy") {
        FillMode::Destroy
    } else {
        FillMode::Replace
    };
    let strict = path.ends_with(" strict");
    let filter = if path.contains(" keep") {
        FillFilter::Air
    } else if x.has("filter") {
        match x.arg("filter")? {
            Arg::BlockPredicate(p) => FillFilter::Block((**p).clone()),
            _ => FillFilter::None,
        }
    } else {
        FillFilter::None
    };
    let from = x.block_pos("from")?;
    let to = x.block_pos("to")?;
    let (state, nbt) = match x.arg("block")? {
        Arg::Block(b) => (b.state, b.nbt.clone()),
        _ => return Err(CmdError::key("commands.fill.failed")),
    };
    let (lo, hi) = min_max(from, to);
    let area = volume(lo, hi);
    let limit = x.g.rules.int("max_block_modifications");
    if area > limit as i64 {
        return Err(CmdError::tr("commands.fill.toobig", vec![lit(limit), lit(area)]));
    }
    let dim_key = x.src.dim;
    let count = if let Some(dim) = DimensionId::from_key(dim_key) {
        fill_blocks(&mut *x.g, dim, lo, hi, state, nbt.as_ref(), mode, &filter, strict)
    } else {
        let g = &mut *x.g;
        let mut fx = Vec::new();
        let cnt = if let Some(w) = g.custom_worlds.get_mut(dim_key) {
            fill_blocks_world(w, &g.cs.datapack, lo, hi, state, nbt.as_ref(), mode, &filter, strict, &mut fx)
        } else {
            0
        };
        for (f, viewers) in fx {
            for v in viewers {
                if let Some(Some(pl)) = g.players.get_mut(v) {
                    pl.out.push(f.clone());
                }
            }
        }
        cnt
    };
    if count == 0 {
        return Err(CmdError::key("commands.fill.failed"));
    }
    x.success(Text::tr("commands.fill.success", vec![lit(count)]), true);
    Ok(count)
}

#[allow(clippy::too_many_arguments)]
fn fill_blocks_world(
    w: &mut crate::game::world::World,
    dp: &crate::game::cmd::datapack_store::DatapackStore,
    lo: [i32; 3],
    hi: [i32; 3],
    state: u16,
    nbt: Option<&Tag>,
    mode: FillMode,
    filter: &FillFilter,
    strict: bool,
    fx: &mut Vec<(bytes::Bytes, Vec<usize>)>,
) -> i32 {
    let mark = w.touched.len();
    let air = air_state();
    let (min_y, max_y) = (w.min_y(), w.min_y() + w.height());
    let mut count = 0;
    for z in lo[2]..=hi[2] {
        for y in lo[1]..=hi[1] {
            if !(min_y..max_y).contains(&y) {
                continue;
            }
            let mut last_cx = i32::MIN;
            let mut chunk_loaded = false;
            for x in lo[0]..=hi[0] {
                let cx = x >> 4;
                if cx != last_cx {
                    last_cx = cx;
                    chunk_loaded = w.is_loaded(x, z);
                }
                if !chunk_loaded {
                    continue;
                }
                let p = [x, y, z];
                let pass = match filter {
                    FillFilter::None => true,
                    FillFilter::Air => is_air(w.get_block(x, y, z)),
                    FillFilter::Block(pred) => block_test_in_world(w, None, dp, pred, p),
                };
                if !pass {
                    continue;
                }
                let interior = x != lo[0] && x != hi[0] && y != lo[1] && y != hi[1] && z != lo[2] && z != hi[2];
                let affected = if mode == FillMode::Destroy {
                    if let Some(ev) = destroy_block_world(w, p) {
                        fx.push(ev);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };
                let target = match mode {
                    FillMode::Outline if interior => None,
                    FillMode::Hollow if interior => Some((air, None)),
                    _ => Some((state, nbt)),
                };
                match target {
                    None => {
                        if affected {
                            count += 1;
                        }
                    }
                    Some((st, t)) => {
                        if place_world(w, p, st, t) || affected {
                            count += 1;
                        }
                    }
                }
            }
        }
    }
    if strict {
        w.touched.truncate(mark);
    }
    count
}

/// `FillCommand.fillBlocks` loop: x fastest, then y, then z (`betweenClosed`).
#[allow(clippy::too_many_arguments)]
fn fill_blocks(g: &mut Game, dim: DimensionId, lo: [i32; 3], hi: [i32; 3], state: u16, nbt: Option<&Tag>, mode: FillMode, filter: &FillFilter, strict: bool) -> i32 {
    let mark = g.dim_world(dim).touched.len();
    let air = air_state();
    let mut count = 0;
    for z in lo[2]..=hi[2] {
        for y in lo[1]..=hi[1] {
            if !in_world_y(dim, y) {
                continue;
            }
            let mut last_cx = i32::MIN;
            let mut chunk_loaded = false;
            for x in lo[0]..=hi[0] {
                let cx = x >> 4;
                if cx != last_cx {
                    last_cx = cx;
                    chunk_loaded = g.dim_world(dim).is_loaded(x, z);
                }
                if !chunk_loaded {
                    continue;
                }
                let p = [x, y, z];
                let pass = match filter {
                    FillFilter::None => true,
                    FillFilter::Air => is_air(g.dim_world(dim).get_block(x, y, z)),
                    FillFilter::Block(pred) => block_test_dim(g, dim, pred, p),
                };
                if !pass {
                    continue;
                }
                let interior = x != lo[0] && x != hi[0] && y != lo[1] && y != hi[1] && z != lo[2] && z != hi[2];
                let affected = mode == FillMode::Destroy && destroy_block(g, dim, p);
                let target = match mode {
                    FillMode::Outline if interior => None,
                    FillMode::Hollow if interior => Some((air, None)),
                    _ => Some((state, nbt)),
                };
                match target {
                    None => {
                        if affected {
                            count += 1;
                        }
                    }
                    Some((st, t)) => {
                        if place(g, dim, p, st, t) || affected {
                            count += 1;
                        }
                    }
                }
            }
        }
    }
    if strict {
        g.dim_world_mut(dim).touched.truncate(mark);
    }
    count
}

// ---- /clone --------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum CloneMode {
    Normal,
    Force,
    Move,
}

/// Executor for every `clone` path. Literals in the path pick the filter
/// (`masked`, `filtered`), the mode (`force`, `move`, `normal`) and `strict`.
fn clone_cmd(x: &mut Ctx) -> CmdResult<i32> {
    let path = x.path();
    let mode = if path.ends_with(" force") {
        CloneMode::Force
    } else if path.ends_with(" move") {
        CloneMode::Move
    } else {
        CloneMode::Normal
    };
    let strict = path.split(' ').any(|t| t == "strict");
    let masked = path.split(' ').any(|t| t == "masked");
    let filtered = path.split(' ').any(|t| t == "filtered");

    let src_key = if x.has("sourceDimension") {
        resolve_dimension(x, "sourceDimension")?
    } else {
        x.src.dim.to_string()
    };
    let begin = x.block_pos_unchecked("begin")?;
    let end = x.block_pos_unchecked("end")?;
    let dst_key = if x.has("targetDimension") {
        resolve_dimension(x, "targetDimension")?
    } else {
        x.src.dim.to_string()
    };
    let dest = x.block_pos_unchecked("destination")?;
    let filter = if filtered {
        match x.arg("filter")? {
            Arg::BlockPredicate(p) => Some((**p).clone()),
            _ => None,
        }
    } else {
        None
    };

    let Some(sw) = x.g.world_by_key(&src_key) else {
        return Err(CmdError::key("argument.pos.unloaded"));
    };
    for p in [begin, end] {
        if !sw.is_loaded(p[0], p[2]) {
            return Err(CmdError::key("argument.pos.unloaded"));
        }
        if !(sw.min_y()..sw.min_y() + sw.height()).contains(&p[1]) {
            return Err(CmdError::key("argument.pos.outofworld"));
        }
    }
    let Some(dw) = x.g.world_by_key(&dst_key) else {
        return Err(CmdError::key("argument.pos.unloaded"));
    };
    if !dw.is_loaded(dest[0], dest[2]) {
        return Err(CmdError::key("argument.pos.unloaded"));
    }
    if !(dw.min_y()..dw.min_y() + dw.height()).contains(&dest[1]) {
        return Err(CmdError::key("argument.pos.outofworld"));
    }

    let (from_lo, from_hi) = min_max(begin, end);
    let dest_hi = [dest[0] + from_hi[0] - from_lo[0], dest[1] + from_hi[1] - from_lo[1], dest[2] + from_hi[2] - from_lo[2]];
    let overlaps = src_key == dst_key
        && dest[0] <= from_hi[0]
        && from_lo[0] <= dest_hi[0]
        && dest[1] <= from_hi[1]
        && from_lo[1] <= dest_hi[1]
        && dest[2] <= from_hi[2]
        && from_lo[2] <= dest_hi[2];
    if mode == CloneMode::Normal && overlaps {
        return Err(CmdError::key("commands.clone.overlap"));
    }
    let area = volume(from_lo, from_hi);
    let limit = x.g.rules.int("max_block_modifications");
    if area > limit as i64 {
        return Err(CmdError::tr("commands.clone.toobig", vec![lit(limit), lit(area)]));
    }
    let g = &mut *x.g;
    let count = if let (Some(src_dim), Some(dst_dim)) = (DimensionId::from_key(&src_key), DimensionId::from_key(&dst_key)) {
        if !chunks_loaded_world(g.dim_world(src_dim), from_lo, from_hi) || !chunks_loaded_world(g.dim_world(dst_dim), dest, dest_hi) {
            return Err(CmdError::key("argument.pos.unloaded"));
        }

        let l = lut();
        let blocks = &rine_data::get().blocks;
        let barrier = l.barrier;
        let air = l.air;
        let offset = [dest[0] - from_lo[0], dest[1] - from_lo[1], dest[2] - from_lo[2]];

        // (destination, state, block entity) in vanilla order: solid, block
        // entities, other blocks; `clear` lists the sources to empty for `move`.
        let mut solid: Vec<([i32; 3], u16)> = Vec::new();
        let mut with_be: Vec<([i32; 3], u16, u32, Tag)> = Vec::new();
        let mut other: Vec<([i32; 3], u16)> = Vec::new();
        let mut clear: Vec<[i32; 3]> = Vec::new();
        let mut last_cp = ChunkPos::new(i32::MIN, i32::MIN);
        let mut chunk_has_be = false;
        for z in from_lo[2]..=from_hi[2] {
            for y in from_lo[1]..=from_hi[1] {
                for x in from_lo[0]..=from_hi[0] {
                    let src = [x, y, z];
                    let dst = [x + offset[0], y + offset[1], z + offset[2]];
                    let st = g.dim_world(src_dim).get_block(x, y, z);
                    let pass = match (masked, &filter) {
                        (true, _) => !is_air(st),
                        (false, Some(pred)) => block_test_dim(g, src_dim, pred, src),
                        (false, None) => true,
                    };
                    if !pass {
                        continue;
                    }
                    if mode == CloneMode::Move {
                        clear.push(src);
                    }
                    let cp = ChunkPos::new(x >> 4, z >> 4);
                    if cp != last_cp {
                        last_cp = cp;
                        chunk_has_be = g.dim_world(src_dim).chunks.get(&cp).is_some_and(|s| !s.chunk.block_entities.is_empty());
                    }
                    if chunk_has_be {
                        if let Some((ty, nbt)) = be_at(g, src_dim, src) {
                            with_be.push((dst, st, ty, nbt));
                            continue;
                        }
                    }
                    if !blocks.has(st, rine_data::blocks::flag::OPAQUE) && !blocks.has(st, rine_data::blocks::flag::FULL_CUBE) {
                        other.push((dst, st));
                    } else {
                        solid.push((dst, st));
                    }
                }
            }
        }

        let mark_src = g.dim_world(src_dim).touched.len();
        let mark_dst = g.dim_world(dst_dim).touched.len();
        if mode == CloneMode::Move {
            for p in clear {
                set_state(g, src_dim, p, air);
            }
        }
        let (dst_min_y, dst_max_y) = {
            let dw = g.dim_world(dst_dim);
            (dw.min_y(), dw.min_y() + dw.height())
        };
        let mut count = 0;
        for &(dst, st) in &solid {
            if (dst_min_y..dst_max_y).contains(&dst[1]) && st != barrier {
                count += 1;
            }
            set_state(g, dst_dim, dst, st);
        }
        for &(dst, st, _, _) in &with_be {
            if (dst_min_y..dst_max_y).contains(&dst[1]) && st != barrier {
                count += 1;
            }
            set_state(g, dst_dim, dst, st);
        }
        for &(dst, st) in &other {
            if (dst_min_y..dst_max_y).contains(&dst[1]) && st != barrier {
                count += 1;
            }
            set_state(g, dst_dim, dst, st);
        }
        for (dst, st, ty, nbt) in with_be {
            if (dst_min_y..dst_max_y).contains(&dst[1]) && be_type_id(st).is_some() {
                set_be(g, dst_dim, dst, ty, nbt);
                crate::game::blockinv::block_entity_placed_in(g.dim_world_mut(dst_dim), dst_dim, bp(dst), st);
            }
        }
        if strict {
            g.dim_world_mut(src_dim).touched.truncate(mark_src);
            g.dim_world_mut(dst_dim).touched.truncate(mark_dst);
        }
        count
    } else {
        if !g.world_by_key(&src_key).is_some_and(|w| chunks_loaded_world(w, from_lo, from_hi))
            || !g.world_by_key(&dst_key).is_some_and(|w| chunks_loaded_world(w, dest, dest_hi))
        {
            return Err(CmdError::key("argument.pos.unloaded"));
        }
        let l = lut();
        let blocks = &rine_data::get().blocks;
        let barrier = l.barrier;
        let air = l.air;
        let offset = [dest[0] - from_lo[0], dest[1] - from_lo[1], dest[2] - from_lo[2]];
        let src_vanilla = DimensionId::from_key(&src_key);
        let dst_vanilla = DimensionId::from_key(&dst_key);

        let mut solid: Vec<([i32; 3], u16)> = Vec::new();
        let mut with_be: Vec<([i32; 3], u16, u32, Tag)> = Vec::new();
        let mut other: Vec<([i32; 3], u16)> = Vec::new();
        let mut clear: Vec<[i32; 3]> = Vec::new();
        let mut last_cp = ChunkPos::new(i32::MIN, i32::MIN);
        let mut chunk_has_be = false;
        for z in from_lo[2]..=from_hi[2] {
            for y in from_lo[1]..=from_hi[1] {
                for x in from_lo[0]..=from_hi[0] {
                    let src = [x, y, z];
                    let dst = [x + offset[0], y + offset[1], z + offset[2]];
                    let Some(sw) = g.world_by_key(&src_key) else { continue };
                    let st = sw.get_block(x, y, z);
                    let pass = match (masked, &filter) {
                        (true, _) => !is_air(st),
                        (false, Some(pred)) => block_test_in_world(sw, src_vanilla, &g.cs.datapack, pred, src),
                        (false, None) => true,
                    };
                    if !pass {
                        continue;
                    }
                    if mode == CloneMode::Move {
                        clear.push(src);
                    }
                    let cp = ChunkPos::new(x >> 4, z >> 4);
                    if cp != last_cp {
                        last_cp = cp;
                        chunk_has_be = sw.chunks.get(&cp).is_some_and(|s| !s.chunk.block_entities.is_empty());
                    }
                    if chunk_has_be {
                        let be = if let Some(sd) = src_vanilla {
                            be_at(g, sd, src)
                        } else {
                            sw.chunks.get(&cp).and_then(|slot| {
                                let (lx, lz, by) = ((src[0] & 15) as u8, (src[2] & 15) as u8, src[1] as i16);
                                slot.chunk
                                    .block_entities
                                    .iter()
                                    .find(|b| b.x == lx && b.z == lz && b.y == by)
                                    .map(|b| (b.type_id, b.nbt.clone().unwrap_or_else(Tag::compound)))
                            })
                        };
                        if let Some((ty, nbt)) = be {
                            with_be.push((dst, st, ty, nbt));
                            continue;
                        }
                    }
                    if !blocks.has(st, rine_data::blocks::flag::OPAQUE) && !blocks.has(st, rine_data::blocks::flag::FULL_CUBE) {
                        other.push((dst, st));
                    } else {
                        solid.push((dst, st));
                    }
                }
            }
        }

        let mark_src = g.world_by_key(&src_key).map_or(0, |w| w.touched.len());
        let mark_dst = g.world_by_key(&dst_key).map_or(0, |w| w.touched.len());
        if mode == CloneMode::Move {
            for p in clear {
                if let Some(d) = src_vanilla {
                    set_state(g, d, p, air);
                } else if let Some(w) = g.world_by_key_mut(&src_key) {
                    set_state_world(w, p, air);
                }
            }
        }
        let (dst_min_y, dst_max_y) = g
            .world_by_key(&dst_key)
            .map_or((0, 0), |dw| (dw.min_y(), dw.min_y() + dw.height()));
        let mut count = 0;
        for &(dst, st) in solid.iter().chain(other.iter()) {
            if (dst_min_y..dst_max_y).contains(&dst[1]) && st != barrier {
                count += 1;
            }
            if let Some(d) = dst_vanilla {
                set_state(g, d, dst, st);
            } else if let Some(w) = g.world_by_key_mut(&dst_key) {
                set_state_world(w, dst, st);
            }
        }
        for &(dst, st, _, _) in &with_be {
            if (dst_min_y..dst_max_y).contains(&dst[1]) && st != barrier {
                count += 1;
            }
            if let Some(d) = dst_vanilla {
                set_state(g, d, dst, st);
            } else if let Some(w) = g.world_by_key_mut(&dst_key) {
                set_state_world(w, dst, st);
            }
        }
        for (dst, st, ty, nbt) in with_be {
            if (dst_min_y..dst_max_y).contains(&dst[1]) && be_type_id(st).is_some() {
                if let Some(dd) = dst_vanilla {
                    set_be(g, dd, dst, ty, nbt);
                    crate::game::blockinv::block_entity_placed_in(g.dim_world_mut(dd), dd, bp(dst), st);
                } else if let Some(w) = g.world_by_key_mut(&dst_key) {
                    set_be_world(w, dst, ty, nbt);
                }
            }
        }
        if strict {
            if let Some(w) = g.world_by_key_mut(&src_key) {
                w.touched.truncate(mark_src);
            }
            if let Some(w) = g.world_by_key_mut(&dst_key) {
                w.touched.truncate(mark_dst);
            }
        }
        count
    };
    if count == 0 {
        return Err(CmdError::key("commands.clone.failed"));
    }
    x.success(Text::tr("commands.clone.success", vec![lit(count)]), true);
    Ok(count)
}

// ---- /fillbiome ----------------------------------------------------------

/// Biome quart coordinate rounding: `QuartPos.toBlock(QuartPos.fromBlock(v))`.
fn quantize(v: i32) -> i32 {
    (v >> 2) << 2
}

fn fillbiome_cmd(x: &mut Ctx) -> CmdResult<i32> {
    let from = x.block_pos("from")?;
    let to = x.block_pos("to")?;
    let biome = x.id("biome")?.to_string();
    let filter: Option<(bool, String)> = if x.has("filter") {
        match x.arg("filter")? {
            Arg::ResourceOrTag(r) => Some((r.tag, r.id.clone())),
            _ => None,
        }
    } else {
        None
    };
    let registries = &rine_data::get().registries;
    let reg = registries.synced(BIOME_REG);
    let static_len = reg.entries.len() as u32;
    let dyn_biomes: Vec<String> = x
        .g
        .cs
        .datapack
        .dynamic_registries
        .get(BIOME_REG)
        .map(|m| {
            let mut keys: Vec<String> = m.keys().filter(|k| reg.id(k).is_none()).cloned().collect();
            keys.sort();
            keys
        })
        .unwrap_or_default();
    let target_id = reg.id(&biome).or_else(|| {
        let norm = if biome.contains(':') { biome.clone() } else { format!("minecraft:{biome}") };
        dyn_biomes.iter().position(|k| k == &norm).map(|i| static_len + i as u32)
    });
    let Some(target) = target_id else {
        return Err(CmdError::tr("argument.id.invalid", Vec::new()));
    };
    let target = target.min(u32::from(u8::MAX)) as u8;

    let from = [quantize(from[0]), quantize(from[1]), quantize(from[2])];
    let to = [quantize(to[0]), quantize(to[1]), quantize(to[2])];
    let (lo, hi) = min_max(from, to);
    let volume = volume(lo, hi);
    let limit = x.g.rules.int("max_block_modifications");
    if volume > limit as i64 {
        return Err(CmdError::tr("commands.fillbiome.toobig", vec![lit(limit), lit(volume)]));
    }
    let dim = x.src.dim_id();
    let g = &mut *x.g;
    for cz in (lo[2] >> 4)..=(hi[2] >> 4) {
        for cx in (lo[0] >> 4)..=(hi[0] >> 4) {
            if !g.dim_world(dim).chunks.contains_key(&ChunkPos::new(cx, cz)) {
                return Err(CmdError::key("argument.pos.unloaded"));
            }
        }
    }

    let dp_tags = &g.cs.datapack;
    let mut passes_cache = [false; 256];
    for (idx, slot) in passes_cache.iter_mut().enumerate() {
        *slot = match &filter {
            None => true,
            Some((tag, id)) => {
                let name = reg
                    .name(idx as u32)
                    .or_else(|| (idx as u32).checked_sub(static_len).and_then(|di| dyn_biomes.get(di as usize)).map(String::as_str))
                    .unwrap_or("");
                if *tag {
                    dp_tags.tag_contains(BIOME_REG, id, name)
                } else {
                    name == id
                }
            }
        };
    }
    let passes = |b: u8| -> bool { passes_cache[b as usize] };

    let min_y = dim.min_y();
    let n_sec = dim.sections();
    let mut total: i32 = 0;
    let mut changed_chunks = Vec::new();
    for cz in (lo[2] >> 4)..=(hi[2] >> 4) {
        for cx in (lo[0] >> 4)..=(hi[0] >> 4) {
            let cp = ChunkPos::new(cx, cz);
            let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&cp) else { continue };
            let mut changed = 0;
            for sy in 0..n_sec.min(slot.chunk.sections.len()) {
                let sec = &mut slot.chunk.sections[sy];
                for qy in 0..4 {
                    for qz in 0..4 {
                        for qx in 0..4 {
                            let bx = cx * 16 + qx * 4;
                            let by = min_y + sy as i32 * 16 + qy * 4;
                            let bz = cz * 16 + qz * 4;
                            let inside = bx >= lo[0] && bx <= hi[0] && by >= lo[1] && by <= hi[1] && bz >= lo[2] && bz <= hi[2];
                            if !inside {
                                continue;
                            }
                            let idx = ((qy as usize) << 4) | ((qz as usize) << 2) | qx as usize;
                            let cur = sec.biomes[idx];
                            if !passes(cur) {
                                continue;
                            }
                            if cur != target {
                                changed += 1;
                            }
                            sec.biomes[idx] = target;
                        }
                    }
                }
            }
            if changed > 0 {
                slot.chunk.version += 1;
                slot.chunk.dirty = true;
                total += changed;
                changed_chunks.push(cp);
            }
        }
    }

    // resend the changed chunks (vanilla sends biomes only; Rine sends the chunk)
    for cp in changed_chunks {
        if let Some(f) = g.dim_world_mut(dim).chunk_frame(cp) {
            g.send_chunk_viewers_dim(dim, cp, &f);
        }
    }
    if total == 0 {
        return Err(CmdError::key("commands.fillbiome.no_changes"));
    }
    x.success(
        Text::tr(
            "commands.fillbiome.success.count",
            vec![lit(total), lit(lo[0]), lit(lo[1]), lit(lo[2]), lit(hi[0]), lit(hi[1]), lit(hi[2])],
        ),
        true,
    );
    Ok(total)
}
