//! Vanilla redstone: signals, wire, sources, diodes, observers, pistons,
//! doors and the scheduled block ticks and neighbor updates that drive them,
//! in vanilla order (`engine`).
//!
//! Block changes made elsewhere (players, explosions, fluids, commands) go
//! through `World::set_block`, which queues an `RsEvent`; `process` runs the
//! vanilla consequences of each (`onPlace`, `affectNeighborsAfterRemoval`,
//! neighbor and shape updates). The engine's own writes are not queued: it
//! runs their side effects immediately, as vanilla does.
//!
//! Interface for other modules (command blocks):
//! - `has_neighbor_signal(g, pos)`: vanilla `Level.hasNeighborSignal`.
//! - `register_hooks("command_block", BlockHooks { neighbor_changed, tick })`:
//!   called from vanilla `neighborChanged` and from scheduled ticks.
//! - `schedule_tick(g, pos, delay, priority)`: vanilla `scheduleTick`.

pub(crate) mod be_runtime;
pub mod core;
pub mod data;
pub mod engine;
pub mod experimental;
pub mod piston;
pub mod rails;
pub mod tripwire;
pub use be_runtime::{
    decorated_pot_projectile_hit_dim, handle_set_test_block, handle_test_instance_block_action,
    run_test_instance_block, trigger_test_block,
};
#[cfg(test)]
pub(crate) mod game_tests;
#[cfg(test)]
mod tests;

use super::{entity, Game};
use crate::out;
use data::{block, kind, K};
pub use engine::Rs;
use engine::{fl, Lvl};
use parking_lot::RwLock;
use rine_protocol::BlockPos;
use rine_world::ChunkPos;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::OnceLock;

/// A block change waiting for its redstone side effects.
#[derive(Clone, Copy, Debug)]
pub enum RsEvent {
    /// Block at pos changed from old to new outside the engine.
    Set(BlockPos, u16, u16),
    /// A player placed the block at pos (`setPlacedBy`).
    Placed(BlockPos),
    /// Container contents changed (`updateNeighbourForOutputSignal`).
    Analog(BlockPos),
    /// Jukebox song started/stopped (`updateNeighborsAt` + `updateNeighbourForOutputSignal`).
    Jukebox(BlockPos),
    /// Number of players looking into a chest changed (trapped chest).
    Viewers(BlockPos),
}

pub type Hook = fn(&mut Game, BlockPos, u16);

/// Callbacks for blocks the engine does not know (command blocks).
#[derive(Clone, Copy, Default)]
pub struct BlockHooks {
    /// Vanilla `neighborChanged(state, level, pos, ...)`.
    pub neighbor_changed: Option<Hook>,
    /// A scheduled tick of this block came due (vanilla `tick`).
    pub tick: Option<Hook>,
}

const HOOK_WORDS: usize = 64;
const HOOK_ZERO: AtomicU64 = AtomicU64::new(0);
static HOOKS: RwLock<Vec<(u16, BlockHooks)>> = RwLock::new(Vec::new());
static HOOK_COUNT: AtomicUsize = AtomicUsize::new(0);
static HOOK_BITS: [AtomicU64; HOOK_WORDS] = [HOOK_ZERO; HOOK_WORDS];
static HOOK_OVERFLOW: AtomicBool = AtomicBool::new(false);

/// Register hooks for a block by name ("command_block" or
/// "minecraft:command_block"). Returns false for an unknown block.
pub fn register_hooks(name: &str, hooks: BlockHooks) -> bool {
    let Some(b) = rine_data::get().blocks.block(name) else { return false };
    let id = b.id as u16;
    let mut h = HOOKS.write();
    h.retain(|(b, _)| *b != id);
    h.push((id, hooks));
    HOOK_COUNT.store(h.len(), Ordering::Release);
    let idx = id as usize;
    if idx < HOOK_WORDS * 64 {
        HOOK_BITS[idx >> 6].fetch_or(1u64 << (idx & 63), Ordering::Release);
    } else {
        HOOK_OVERFLOW.store(true, Ordering::Release);
    }
    true
}

fn hooks_of(block: u16) -> Option<BlockHooks> {
    if HOOK_COUNT.load(Ordering::Acquire) == 0 {
        return None;
    }
    let idx = block as usize;
    if idx < HOOK_WORDS * 64 {
        if (HOOK_BITS[idx >> 6].load(Ordering::Acquire) >> (idx & 63)) & 1 == 0 {
            return None;
        }
    } else if !HOOK_OVERFLOW.load(Ordering::Acquire) {
        return None;
    }
    HOOKS.read().iter().find(|(b, _)| *b == block).map(|(_, h)| *h)
}

// ------------------------------------------------------------------ public API

/// Vanilla `Level.hasNeighborSignal(pos)`.
pub fn has_neighbor_signal(g: &Game, pos: BlockPos) -> bool {
    engine::has_neighbor_signal(&g.world.redstone, &View { g, dim: rine_world::DimensionId::Overworld }, pos)
}

/// Vanilla `Level.getSignal(pos, direction)`; `dir` is a protocol direction
/// id pointing from the asking block to `pos`.
pub fn signal(g: &Game, pos: BlockPos, dir: u8) -> u8 {
    engine::signal(&g.world.redstone, &View { g, dim: rine_world::DimensionId::Overworld }, pos, dir)
}

/// Vanilla `scheduleTick(pos, block, delay, priority)` for the block now at
/// `pos`; priority -3 (extremely high) ..= 3 (extremely low).
pub fn schedule_tick(g: &mut Game, pos: BlockPos, delay: u32, priority: i8) {
    let st = g.world.get_block(pos.x, pos.y, pos.z);
    let v = View { g: &*g, dim: rine_world::DimensionId::Overworld };
    let (loaded, time) = (v.loaded(pos), v.time());
    if loaded {
        g.world.redstone.schedule_at(pos, block(st), time + delay as u64, priority);
    }
}

/// Set a block with vanilla `UPDATE_ALL` side effects, run right away.
pub fn set_block(g: &mut Game, pos: BlockPos, st: u16) {
    set_block_dim(g, rine_world::DimensionId::Overworld, pos, st);
}

/// Dimension-aware `Level.setBlock(..., UPDATE_ALL)`.
pub fn set_block_dim(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos, st: u16) {
    with_engine_dim(g, dim, None, |rs, l| {
        engine::set_block(rs, l, pos, st, fl::ALL, engine::UPDATE_LIMIT);
    });
}

/// `LecternBlock.resetBookState`.
pub fn lectern_reset_book_state_dim(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos, has_book: bool) {
    with_engine_dim(g, dim, None, |rs, l| {
        engine::lectern_reset_book_state(rs, l, pos, has_book);
    });
}

/// `LecternBlock.signalPageChange`.
pub fn lectern_signal_page_change_dim(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos) {
    with_engine_dim(g, dim, None, |rs, l| {
        engine::lectern_signal_page_change(rs, l, pos);
    });
}

/// Right-click / explosion trigger on a redstone block in an explicit dimension without a player.
pub fn use_block_dim(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos, look: u8) -> bool {
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    if kind(st) == K::None {
        return false;
    }
    process_dim(g, dim);
    let mut done = false;
    with_engine_dim(g, dim, None, |rs, l| done = engine::use_block(rs, l, pos, st, look));
    done
}

/// Right click on a redstone block (lever, button, repeater, comparator,
/// wire, daylight detector, note block, wooden door/trapdoor, fence gate).
pub fn use_block(g: &mut Game, slot: usize, pos: BlockPos, st: u16) -> bool {
    if kind(st) == K::None {
        return false;
    }
    let (dim, look) = match g.player(slot) {
        Some(p) => (
            p.dim,
            match super::place::horizontal_dir(p.yaw) {
                0 => data::SOUTH,
                1 => data::WEST,
                2 => data::NORTH,
                _ => data::EAST,
            },
        ),
        None => (rine_world::DimensionId::Overworld, data::NORTH),
    };
    process_dim(g, dim);
    let mut done = false;
    with_engine_dim(g, dim, Some(slot), |rs, l| done = engine::use_block(rs, l, pos, st, look));
    done
}

/// Which step of a right click on a block (see `blocks::interact`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UseStep {
    /// `useItemOn`, then `useWithoutItem` on `TryEmptyHand` (main hand).
    Block,
    /// `ItemStack.useOn`.
    Item,
}

/// Run one step of a right click on the block at `pos` through the block
/// families. Effects on the player come back in the result.
pub fn blocks_use(g: &mut Game, slot: usize, pos: BlockPos, ctx: &crate::game::blocks::UseCtx, step: UseStep) -> crate::game::blocks::Res {
    use crate::game::blocks::{copper, decorated_pot, interact as bi, shelf, Res};
    let dim = g.player(slot).map_or(rine_world::DimensionId::Overworld, |p| p.dim);
    process_dim(g, dim);
    if step == UseStep::Block {
        let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
        if shelf::is_shelf(st) {
            return be_runtime::interact_shelf(g, slot, dim, pos, st, ctx);
        }
        if decorated_pot::is_decorated_pot(st) {
            return be_runtime::interact_decorated_pot(g, slot, dim, pos, st, ctx);
        }
        if copper::is_statue(st) {
            return be_runtime::interact_copper_statue(g, slot, dim, pos, st, ctx);
        }
        if crate::game::blocks::scaffolding::is_scaffolding(st)
            && crate::game::blocks::scaffolding::is_scaffolding_item(ctx.item)
        {
            return be_runtime::interact_scaffolding(g, slot, dim, pos, ctx);
        }
        static LODESTONE: OnceLock<u16> = OnceLock::new();
        let lodestone = *LODESTONE.get_or_init(|| crate::game::blocks::block_id("lodestone"));
        if block(st) == lodestone && crate::item_use::is_compass(ctx.item) {
            return be_runtime::interact_lodestone_compass(g, slot, dim, pos, ctx);
        }
        if crate::game::blocks::beehive::is_beehive(st) {
            let r = be_runtime::interact_beehive(g, slot, dim, pos, st, ctx);
            if r != Res::Pass {
                return r;
            }
        }
    } else if step == UseStep::Item {
        // Vanilla `ItemStack.useOn`: Adventure mode (`!mayBuild`) requires matching `can_place_on`.
        let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
        if let Some(p) = g.players.get(slot).and_then(|o| o.as_ref()) {
            if p.gamemode == 2 {
                let inv_slot = if ctx.main_hand { 36 + p.held as usize } else { 45 };
                if !p.inv.slots[inv_slot].can_place_on_state(st) {
                    return Res::Pass;
                }
            }
        }
    }
    let seed = g.blocks.seed ^ g.tick.wrapping_mul(0x2545_F491_4F6C_DD1D);
    let mut rng = crate::game::blocks::Rng::derive(seed, pos.x as i64, ((pos.y as i64) << 32) ^ pos.z as i64);
    let mut res = Res::Pass;
    with_engine_dim(g, dim, Some(slot), |rs, l| {
        let st = l.get(pos);
        res = match step {
            UseStep::Block => match bi::use_item_on(rs, l, st, pos, ctx, &mut rng) {
                Res::TryEmptyHand if ctx.main_hand => bi::use_without_item(rs, l, st, pos, ctx, &mut rng),
                Res::TryEmptyHand => Res::Pass,
                r => r,
            },
            UseStep::Item => bi::item_use_on(rs, l, st, pos, ctx, &mut rng),
        };
    });
    res
}

/// Placement corrections (`getStateForPlacement`) for a block about to be
/// placed by a player.
pub fn placement_state_dim(g: &Game, dim: rine_world::DimensionId, pos: BlockPos, st: u16) -> u16 {
    if kind(st) == K::None {
        return st;
    }
    engine::placement_state(&g.dim_world(dim).redstone, &View { g, dim }, pos, st)
}

/// Placement corrections of the block behaviour families
/// (`blocks::placement`): connections, shapes, persistence. None when the
/// block cannot be placed there.
pub fn blocks_placement_dim(g: &Game, dim: rine_world::DimensionId, pos: BlockPos, st: u16, ctx: &crate::game::blocks::PlaceCtx) -> Option<u16> {
    let view = View { g, dim };
    if kind(st) == K::TripwireHook {
        return tripwire::hook_placement(&view, st, pos, ctx.yaw);
    }
    crate::game::blocks::placement(&view, st, pos, ctx)
}

/// `BlockState.attack` on left-click in Survival (DragonEgg teleport, RedstoneOre light).
pub fn attack_block_dim(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos, st: u16) {
    use crate::game::blocks::{beh, Beh};
    match beh(st) {
        Beh::DragonEgg => {
            let seed = g.tick ^ (pos.x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((pos.z as u64) << 17);
            let mut rng = crate::game::blocks::Rng::new(seed);
            with_engine_dim(g, dim, None, |rs, l| {
                crate::game::blocks::falling::dragon_teleport(rs, l, st, pos, &mut rng);
            });
        }
        Beh::RedstoneOre => {
            with_engine_dim(g, dim, None, |rs, l| {
                crate::game::blocks::misc::redstone_ore_touch(rs, l, st, pos);
            });
        }
        _ => {}
    }
}

/// `TripWireBlock.playerWillDestroy`: disarm tripwire silently before removal when mined with shears.
pub fn disarm_tripwire_if_shears(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos, st: u16, main_hand_item: u32) {
    if kind(st) != K::Tripwire || main_hand_item == 0 {
        return;
    }
    static SHEARS: OnceLock<u32> = OnceLock::new();
    let shears = *SHEARS.get_or_init(|| super::items::id("shears").unwrap_or(u32::MAX));
    if main_hand_item != shears {
        return;
    }
    let disarmed = data::setb(st, data::P::Disarmed, true);
    let w = g.dim_world_mut(dim);
    w.rs_mute = true;
    w.set_block(pos, disarmed);
    w.rs_mute = false;
}

/// A player placed the block at `pos`; call after the `set_block`.
pub fn placed(g: &mut Game, pos: BlockPos) {
    placed_dim(g, rine_world::DimensionId::Overworld, pos);
}

pub fn placed_dim(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos) {
    g.dim_world_mut(dim).rs_events.push(RsEvent::Placed(pos));
}

/// A container's contents changed (comparators update).
pub fn container_changed(w: &mut super::world::World, pos: BlockPos) {
    w.rs_events.push(RsEvent::Analog(pos));
}

/// The number of players looking into a chest changed.
pub fn viewers_changed(w: &mut super::world::World, pos: BlockPos) {
    w.rs_events.push(RsEvent::Viewers(pos));
}
/// A jukebox song started or stopped (`JukeboxBlockEntity.onSongChanged`).
pub fn jukebox_changed(w: &mut super::world::World, pos: BlockPos) {
    w.rs_events.push(RsEvent::Jukebox(pos));
}

/// Run the side effects of queued block changes across all dimensions.
pub fn process(g: &mut Game) {
    for dim in rine_world::DimensionId::ALL {
        process_dim(g, dim);
    }
}

pub fn process_dim(g: &mut Game, dim: rine_world::DimensionId) {
    for _ in 0..64 {
        if g.dim_world(dim).rs_events.is_empty() {
            return;
        }
        let mut evs = std::mem::take(&mut g.dim_world_mut(dim).rs_events);
        with_engine_dim(g, dim, None, |rs, l| {
            for e in evs.iter().copied() {
                match e {
                    RsEvent::Set(p, old, new) => {
                        let gt = l.time() as i64;
                        if let Some(game) = l.game() {
                            if super::blocks::conduit::is_conduit(new) {
                                game.blocks.conduits.register(dim, p);
                            } else if super::blocks::conduit::is_conduit(old) {
                                game.blocks.conduits.remove(dim, p);
                            }
                            if super::blocks::creaking_heart::is_creaking_heart(new) {
                                game.blocks.creaking_hearts.track(dim, p);
                            } else if super::blocks::creaking_heart::is_creaking_heart(old) {
                                if let Some(hr) = game.blocks.creaking_hearts.remove(dim, p) {
                                    if let Some(ceid) = hr.creaking_eid {
                                        if let Some(idx) = game.entities.slot_of(ceid) {
                                            game.entities.list[idx].removed = true;
                                        }
                                    }
                                }
                            }
                            if super::blocks::beehive::is_beehive(new) {
                                game.blocks.beehives.track(dim, p);
                            } else if super::blocks::beehive::is_beehive(old) {
                                game.blocks.beehives.remove(dim, p);
                            }
                            if super::blocks::sculk_catalyst::is_sculk_catalyst(new) {
                                let nbt = game
                                    .dim_world(dim)
                                    .chunks
                                    .get(&ChunkPos::new(p.x >> 4, p.z >> 4))
                                    .and_then(|s| super::blockent::find(&s.chunk, p))
                                    .and_then(|be| be.nbt.clone());
                                game.blocks.sculk_catalysts.register(dim, p, nbt.as_ref());
                            } else if super::blocks::sculk_catalyst::is_sculk_catalyst(old) {
                                game.blocks.sculk_catalysts.unregister(dim, p);
                            }
                            if super::blocks::sulfur::is_potent_sulfur(new) {
                                game.blocks.sulfurs.register(dim, p, gt);
                                if super::blocks::sulfur::sulfur_state_of(new) == Some(super::blocks::sulfur::SulfurState::Dormant)
                                    && !matches!(
                                        super::blocks::sulfur::sulfur_state_of(old),
                                        Some(super::blocks::sulfur::SulfurState::Dormant | super::blocks::sulfur::SulfurState::Erupting)
                                    )
                                {
                                    game.blocks.sulfurs.reset_countdown(dim, p);
                                }
                            } else if super::blocks::sulfur::is_potent_sulfur(old) {
                                game.blocks.sulfurs.remove(dim, p);
                            }
                        }
                        engine::external_set(rs, l, p, old, new);
                    }
                    RsEvent::Placed(p) => engine::placed_by(rs, l, p),
                    RsEvent::Analog(p) => {
                        let st = l.get(p);
                        engine::update_comparators(rs, l, p, block(st));
                    }
                    RsEvent::Viewers(p) => {
                        let st = l.get(p);
                        if kind(st) == K::TrappedChest {
                            engine::update_neighbors_at(rs, l, p, block(st));
                            engine::update_neighbors_at(rs, l, p.offset(0, -1, 0), block(st));
                        }
                    }
                    RsEvent::Jukebox(p) => {
                        let st = l.get(p);
                        engine::update_neighbors_at(rs, l, p, block(st));
                        engine::update_comparators(rs, l, p, block(st));
                    }
                }
            }
        });
        evs.clear();
        if g.dim_world(dim).rs_events.is_empty() {
            g.dim_world_mut(dim).rs_events = evs;
        }
    }
}

/// Scheduled block ticks (`blockTicks.tick`). Runs before the fluid ticks.
pub fn tick_scheduled(g: &mut Game) {
    let now = g.tick;
    for dim in rine_world::DimensionId::ALL {
        process_dim(g, dim);
        g.dim_world_mut(dim).rs_time = now;
        chunks_loaded_dim(g, dim);
        if dim != rine_world::DimensionId::Overworld && g.dim_world(dim).chunks.is_empty() {
            continue;
        }
        with_engine_dim(g, dim, None, |rs, l| engine::run_block_ticks(rs, l));
    }
}

/// Positions in a freshly generated or loaded chunk whose redstone block
/// entity data must be rebuilt (`Daylight` | `Comparator`) and lightning rods
/// indexed for O(1) strike attraction. Runs on the loading thread.
/// Off-tick scan result for a loaded chunk: redstone components, lightning rods,
/// and `water[level=0]` positions sitting directly above bubble-column enablers.
pub struct LoadScan {
    pub rs: Vec<BlockPos>,
    pub rods: Vec<BlockPos>,
    pub bubbles: Vec<BlockPos>,
}

pub fn load_scan(c: &rine_world::Chunk) -> LoadScan {
    let tb = data::t();
    let water_src = super::blocks::bubble::water_source_state();
    let wanted = |st: u16| {
        matches!(tb.kind[block(st) as usize], K::Daylight | K::Comparator | K::MovingPiston | K::LightningRod)
            || super::blocks::conduit::is_conduit(st)
            || super::blocks::sulfur::is_potent_sulfur(st)
            || super::blocks::creaking_heart::is_creaking_heart(st)
            || super::blocks::beehive::is_beehive(st)
            || super::blocks::sculk_catalyst::is_sculk_catalyst(st)
    };
    let mut rs_out = Vec::new();
    let mut rods_out = Vec::new();
    let mut bubbles_out = Vec::new();
    let n_sec = c.sections.len();
    let at = |y0: i32, i: usize| BlockPos::new(c.pos.x * 16 + (i & 15) as i32, y0 + (i >> 8) as i32, c.pos.z * 16 + ((i >> 4) & 15) as i32);
    for (si, sec) in c.sections.iter().enumerate() {
        if sec.non_air == 0 {
            continue;
        }
        let y0 = c.min_y() + (si as i32) * 16;
        match &sec.blocks {
            None => {
                if wanted(sec.single) {
                    let is_rod = tb.kind[block(sec.single) as usize] == K::LightningRod;
                    let dst = if is_rod { &mut rods_out } else { &mut rs_out };
                    dst.extend((0..4096).map(|i| at(y0, i)));
                }
                if super::blocks::bubble::enables_bubble_column(sec.single) && si + 1 < n_sec {
                    let above = &c.sections[si + 1];
                    match &above.blocks {
                        None => {
                            if above.single == water_src {
                                bubbles_out.extend((0..256usize).map(|i| {
                                    BlockPos::new(c.pos.x * 16 + (i & 15) as i32, y0 + 16, c.pos.z * 16 + ((i >> 4) & 15) as i32)
                                }));
                            }
                        }
                        Some(arr) => {
                            for (i, &ast) in arr.iter().take(256).enumerate() {
                                if ast == water_src {
                                    bubbles_out.push(BlockPos::new(
                                        c.pos.x * 16 + (i & 15) as i32,
                                        y0 + 16,
                                        c.pos.z * 16 + ((i >> 4) & 15) as i32,
                                    ));
                                }
                            }
                        }
                    }
                }
            }
            Some(arr) => {
                for (i, &st) in arr.iter().enumerate() {
                    if wanted(st) {
                        if tb.kind[block(st) as usize] == K::LightningRod {
                            rods_out.push(at(y0, i));
                        } else {
                            rs_out.push(at(y0, i));
                        }
                    }
                    if super::blocks::bubble::enables_bubble_column(st) {
                        let is_water_above = if i < 3840 {
                            arr[i + 256] == water_src
                        } else if si + 1 < n_sec {
                            c.sections[si + 1].get(i & 255) == water_src
                        } else {
                            false
                        };
                        if is_water_above {
                            bubbles_out.push(at(y0, i).offset(0, 1, 0));
                        }
                    }
                }
            }
        }
    }
    LoadScan { rs: rs_out, rods: rods_out, bubbles: bubbles_out }
}

/// Rebuild block entity data for redstone blocks of chunks loaded since the
/// last call: daylight detectors start ticking, comparators recompute their
/// output on the next tick.
fn chunks_loaded_dim(g: &mut Game, dim: rine_world::DimensionId) {
    if g.dim_world(dim).rs_loaded.is_empty() {
        return;
    }
    let list = std::mem::take(&mut g.dim_world_mut(dim).rs_loaded);
    with_engine_dim(g, dim, None, |rs, l| {
        for &p in &list {
            let st = l.get(p);
            match kind(st) {
                K::Daylight => {
                    rs.daylight.insert(p);
                }
                K::Comparator => {
                    if !rs.comparators.contains_key(&p) {
                        let saved = l.game().and_then(|game| {
                            game.dim_world(dim)
                                .chunks
                                .get(&ChunkPos::new(p.x >> 4, p.z >> 4))
                                .and_then(|s| super::blockent::find(&s.chunk, p))
                                .and_then(|be| be.nbt.as_ref())
                                .and_then(|nbt| nbt.get("OutputSignal"))
                                .and_then(rine_protocol::nbt::Tag::as_int)
                                .map(|v| v.clamp(0, 15) as u8)
                        });
                        if let Some(sig) = saved {
                            rs.comparators.insert(p, sig);
                        } else {
                            rs.comparators.insert(p, if data::on(st, data::P::Powered) { 15 } else { 0 });
                            engine::schedule(rs, l, p, block(st), 1, engine::prio::NORMAL);
                        }
                    }
                }
                K::MovingPiston => {
                    if !rs.moving.contains_key(&p) {
                        rs.next_uid += 1;
                        let uid = rs.next_uid;
                        let saved = l.game().and_then(|game| {
                            game.dim_world(dim)
                                .chunks
                                .get(&ChunkPos::new(p.x >> 4, p.z >> 4))
                                .and_then(|s| super::blockent::find(&s.chunk, p))
                                .and_then(|be| be.nbt.as_ref())
                                .and_then(|nbt| piston::moving_from_nbt(nbt, uid))
                        });
                        // Fallback finishes an orphaned moving_piston next tick so it is never stranded.
                        let m = saved.unwrap_or(engine::Moving {
                            state: data::t().ids.air_state,
                            dir: data::get(st, data::P::Facing),
                            extending: false,
                            source: false,
                            progress: 1.0,
                            progress_o: 1.0,
                            last_ticked: 0,
                            uid,
                        });
                        rs.moving.insert(p, m);
                        rs.movers.push((p, uid));
                    }
                }
                _ => {
                    let gt = l.time() as i64;
                    if let Some(game) = l.game() {
                        let be_nbt = game
                            .dim_world(dim)
                            .chunks
                            .get(&ChunkPos::new(p.x >> 4, p.z >> 4))
                            .and_then(|s| super::blockent::find(&s.chunk, p))
                            .and_then(|be| be.nbt.clone());
                        if super::blocks::conduit::is_conduit(st) {
                            game.blocks.conduits.register(dim, p);
                            if let Some(target_uuid) = be_nbt.as_ref().and_then(|t| t.get("Target")).and_then(uuid_from_nbt) {
                                if let Some(eid) = game.entities.list.iter().find(|e| !e.removed && e.dim == dim && e.uuid == target_uuid).map(|e| e.eid) {
                                    if let Some(cs) = game.blocks.conduits.get_mut(dim, p) {
                                        cs.target_eid = Some(eid);
                                    }
                                }
                            }
                        } else if super::blocks::sulfur::is_potent_sulfur(st) {
                            game.blocks.sulfurs.register(dim, p, gt);
                            if let Some(cd) = be_nbt.as_ref().and_then(|t| t.get("countdown")).and_then(rine_protocol::nbt::Tag::as_int) {
                                if let Some(entry) = game.blocks.sulfurs.get_mut(dim, p) {
                                    entry.waiting_countdown = cd;
                                }
                            }
                        } else if super::blocks::creaking_heart::is_creaking_heart(st) {
                            game.blocks.creaking_hearts.track(dim, p);
                            if let Some(cuuid) = be_nbt.as_ref().and_then(|t| t.get("creaking")).and_then(uuid_from_nbt) {
                                if let Some(eid) = game.entities.list.iter().find(|e| !e.removed && e.dim == dim && e.uuid == cuuid).map(|e| e.eid) {
                                    if let Some(hr) = game.blocks.creaking_hearts.get_mut(dim, p) {
                                        hr.creaking_eid = Some(eid);
                                    }
                                }
                            }
                        } else if super::blocks::beehive::is_beehive(st) {
                            game.blocks.beehives.track(dim, p);
                        } else if super::blocks::sculk_catalyst::is_sculk_catalyst(st) {
                            game.blocks.sculk_catalysts.register(dim, p, be_nbt.as_ref());
                        }
                    }
                }
            }
        }
    });
}

/// Run random ticks for sampled positions in the specified dimension.
pub fn random_ticks_dim(
    g: &mut Game,
    dim: rine_world::DimensionId,
    hits: &[crate::game::blocks::random::Hit],
    rng: &mut crate::game::blocks::Rng,
) {
    use crate::game::blocks::{self, random::Hit};
    let lava = rine_data::blocks::flag::LAVA;
    with_engine_dim(g, dim, None, |rs, l| {
        for h in hits {
            match *h {
                Hit::Block(p, sampled) => {
                    let st = l.get(p);
                    if st != sampled {
                        // changed earlier this pass: vanilla would tick what is there now
                        if !rine_data::get().blocks.has(st, rine_data::blocks::flag::RANDOM_TICK) {
                            continue;
                        }
                    }
                    blocks::random_tick(rs, l, st, p, rng);
                    // `tickChunk` then ticks the fluid of the state it read
                    // (lava blocks are ticked twice in total: MC-224294)
                    if rine_data::get().blocks.has(st, lava) {
                        blocks::fluid_random_tick(rs, l, st, p, rng);
                    }
                }
                Hit::Precip(x, z) => blocks::precipitation(rs, l, x, z, rng),
            }
        }
    });
}

/// Vanilla `ServerLevel.runBlockEvents`: executes queued block events (pistons, note blocks, etc.)
/// after scheduled/fluid/random ticks and before entity & block-entity ticks.
pub fn tick_block_events(g: &mut Game) {
    process(g);
    for dim in rine_world::DimensionId::ALL {
        if dim != rine_world::DimensionId::Overworld && g.dim_world(dim).chunks.is_empty() {
            continue;
        }
        with_engine_dim(g, dim, None, |rs, l| {
            engine::run_block_events(rs, l);
        });
    }
}

/// Entities on pressure plates and block entity tickers (moving pistons, daylight detectors,
/// conduits, bells, beehives, creaking hearts, sculk catalysts) across all dimensions.
pub fn tick_late(g: &mut Game) {
    process(g);
    let inside = entities_on_plates(g);
    for (di, dim) in rine_world::DimensionId::ALL.into_iter().enumerate() {
        if dim != rine_world::DimensionId::Overworld && g.dim_world(dim).chunks.is_empty() && inside[di].is_empty() {
            continue;
        }
        with_engine_dim(g, dim, None, |rs, l| {
            for &p in &inside[di] {
                engine::entity_inside(rs, l, p);
            }
            engine::tick_block_entities(rs, l);
        });
    }
    be_runtime::tick_conduits(g);
    be_runtime::tick_potent_sulfurs(g);
    be_runtime::tick_bells(g);
    be_runtime::tick_cauldron_entities(g);
    be_runtime::tick_creaking_hearts(g);
    be_runtime::tick_beehives(g);
    be_runtime::tick_sculk_catalysts(g);
}

pub use be_runtime::on_entity_die_near_catalyst;

/// Vanilla `LightningBolt` block side effects: fire spawning, `LightningRodBlock.onLightningStrike`,
/// and `clearCopperOnLightningStrike`.
pub fn on_lightning_strike_blocks(
    g: &mut Game,
    dim: rine_world::DimensionId,
    pos: [f64; 3],
    initial_strike: bool,
    visual_only: bool,
    fire_sources: Option<usize>,
    seed: u64,
) {
    let mut rng = crate::game::blocks::Rng::new(seed ^ g.tick);
    with_engine_dim(g, dim, None, |rs, l| {
        if !visual_only {
            if let Some(extra) = fire_sources {
                let block_pos = BlockPos::new(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
                crate::game::blocks::fire::spawn_lightning_fire(rs, l, block_pos, extra, &mut rng);
            }
        }
        if initial_strike {
            let strike_pos = BlockPos::new(pos[0].floor() as i32, (pos[1] - 1.0e-6).floor() as i32, pos[2].floor() as i32);
            engine::lightning_rod_strike(rs, l, strike_pos);
            crate::game::blocks::copper::clear_on_lightning_strike(rs, l, strike_pos, &mut rng);
        }
    });
    if initial_strike {
        crate::game::blocks::sculk::emit_game_event(
            g,
            dim,
            crate::game::blocks::sculk::GameEvent::LightningStrike,
            pos,
            crate::game::blocks::sculk::EventContext::default(),
        );
        // Vanilla `LightningBolt.tick`: `CriteriaTriggers.LIGHTNING_STRIKE.trigger(player, this, bystanders)`.
        if !visual_only {
            let lightning_ty = rine_data::get().entities.id("lightning_bolt").unwrap_or(0) as u16;
            let mut bystanders: Vec<u16> = Vec::new();
            for e in &g.entities.list {
                if !e.removed
                    && e.dim == dim
                    && matches!(e.kind, crate::game::entity::Kind::Mob(ref m) if !m.dead)
                    && (e.pos[0] - pos[0]).abs() <= 15.0
                    && e.pos[1] >= pos[1] - 15.0
                    && e.pos[1] <= pos[1] + 21.0
                    && (e.pos[2] - pos[2]).abs() <= 15.0
                {
                    bystanders.push(e.ty);
                }
            }
            for slot in 0..g.players.len() {
                let in_range = g.players[slot].as_ref().is_some_and(|p| {
                    p.dim == dim && {
                        let dx = p.pos[0] - pos[0];
                        let dy = p.pos[1] - pos[1];
                        let dz = p.pos[2] - pos[2];
                        dx * dx + dy * dy + dz * dz <= 256.0 * 256.0
                    }
                });
                if in_range {
                    g.check_lightning_strike_advancements(slot, lightning_ty, &bystanders);
                }
            }
        }
    }
}

/// `SculkSensorBlock.activate` wired through the redstone engine.
pub fn sculk_sensor_activate_dim(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos, power: u8) -> bool {
    let mut activated = false;
    with_engine_dim(g, dim, None, |rs, l| {
        activated = engine::sculk_sensor_activate(rs, l, pos, power);
    });
    activated
}

/// `CalibratedSculkSensorBlockEntity.VibrationUser.getBackSignal`.
pub fn calibrated_back_signal_dim(g: &Game, dim: rine_world::DimensionId, pos: BlockPos, facing: u8) -> u8 {
    let back_dir = data::opposite(facing);
    let back_pos = pos.relative(back_dir);
    let rs = &g.dim_world(dim).redstone;
    let view = View { g, dim };
    engine::signal(rs, &view, back_pos, back_dir)
}

/// Awards `Stats.TARGET_HIT` when a player's projectile hits a target block (`TargetBlock.onProjectileHit`).
pub fn award_target_hit_for_shooter(g: &mut Game, shooter_eid: i32) {
    if let Some(&slot) = g.by_eid.get(&shooter_eid) {
        g.award_custom_stat(slot, crate::stats::custom::TARGET_HIT, 1);
    }
}

/// Unified `BlockState.onProjectileHit` dispatcher for `TargetBlock`, `BigDripleafBlock`,
/// `BellBlock`, and `DecoratedPotBlock`.
pub fn on_projectile_block_hit_dim(
    g: &mut Game,
    dim: rine_world::DimensionId,
    pos: BlockPos,
    face: u8,
    hit_pos: [f64; 3],
    is_arrow: bool,
) -> bool {
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    super::blocks::sculk::emit_game_event(
        g,
        dim,
        super::blocks::sculk::GameEvent::ProjectileLand,
        hit_pos,
        super::blocks::sculk::EventContext::from_block(st),
    );
    if kind(st) == K::Target {
        return target_hit_dim(g, dim, pos, face, hit_pos, is_arrow) > 0;
    }
    if super::blocks::decorated_pot::is_decorated_pot(st) {
        return decorated_pot_projectile_hit_dim(g, dim, pos);
    }
    let beh = super::blocks::beh(st);
    if beh == super::blocks::Beh::BigDripleaf {
        let mut hit = false;
        with_engine_dim(g, dim, None, |rs, l| {
            hit = super::blocks::dripleaf::on_projectile_hit(rs, l, st, pos);
        });
        return hit;
    }
    if beh == super::blocks::Beh::Bell {
        let hit_y = (hit_pos[1] - pos.y as f64).clamp(0.0, 1.0) as f32;
        let mut hit = false;
        with_engine_dim(g, dim, None, |rs, l| {
            let _ = rs;
            hit = super::blocks::uses::bell_projectile_hit(l, st, pos, face, hit_y);
        });
        return hit;
    }
    false
}

/// `TargetBlock.onProjectileHit`: sets target power `1..=15`, schedules reset (`20t` arrow/trident, `8t` other),
/// and awards `TARGET_HIT` stat + `target_hit` advancement to the shooter player.
pub fn target_hit_dim(
    g: &mut Game,
    dim: rine_world::DimensionId,
    pos: BlockPos,
    face: u8,
    hit_pos: [f64; 3],
    is_arrow: bool,
) -> u8 {
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    if kind(st) != K::Target {
        return 0;
    }
    let mut power = 0;
    with_engine_dim(g, dim, None, |rs, l| {
        power = engine::target_projectile_hit(rs, l, pos, st, face, hit_pos, is_arrow);
    });
    if power > 0 {
        let mut best: Option<(f64, i32, u16)> = None;
        for e in &g.entities.list {
            if e.dim != dim {
                continue;
            }
            let owner_eid = match &e.kind {
                entity::Kind::Arrow { owner_eid, .. } if is_arrow => *owner_eid,
                entity::Kind::Throwable { owner_eid, .. }
                | entity::Kind::HurtingProj { owner_eid, .. }
                | entity::Kind::SpecialProj { owner_eid, .. }
                    if !is_arrow =>
                {
                    *owner_eid
                }
                _ => continue,
            };
            if owner_eid <= 0 {
                continue;
            }
            let dx = e.pos[0] - hit_pos[0];
            let dy = e.pos[1] - hit_pos[1];
            let dz = e.pos[2] - hit_pos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 <= 6.25 && best.is_none_or(|(bd, _, _)| d2 < bd) {
                best = Some((d2, owner_eid, e.ty));
            }
        }
        if let Some((_, owner_eid, proj_ty)) = best {
            if let Some(&slot) = g.by_eid.get(&owner_eid) {
                if let Some(player_pos) = g.player(slot).map(|p| p.pos) {
                    g.award_custom_stat(slot, crate::stats::custom::TARGET_HIT, 1);
                    g.check_target_hit_advancements(slot, i32::from(power), proj_ty, player_pos, hit_pos);
                }
            }
        }
    }
    power
}

/// `SculkShriekerBlockEntity.shriek` state + 90-tick schedule through the redstone engine.
pub fn sculk_shrieker_start_dim(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos) {
    with_engine_dim(g, dim, None, |rs, l| {
        engine::sculk_shrieker_start(rs, l, pos);
    });
}

fn bat_entity_type() -> u16 {
    static BAT: OnceLock<u16> = OnceLock::new();
    *BAT.get_or_init(|| rine_data::get().entities.id("minecraft:bat").map_or(u16::MAX, |v| v as u16))
}

#[inline]
fn is_ignoring_block_triggers(e: &entity::Ent) -> bool {
    e.ty == bat_entity_type()
        || match &e.kind {
            entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::ArmorStand(s)) => s.is_marker(),
            entity::Kind::Utility(
                entity::ai::misc_ent::UtilityKind::OminousItemSpawner { .. }
                | entity::ai::misc_ent::UtilityKind::DisplayOrMarker,
            ) => true,
            _ => false,
        }
}

#[inline]
fn dim_idx(dim: rine_world::DimensionId) -> usize {
    match dim {
        rine_world::DimensionId::Overworld => 0,
        rine_world::DimensionId::Nether => 1,
        rine_world::DimensionId::End => 2,
    }
}

/// Plate, tripwire, and detector-rail positions touched by players and entities
/// this tick, grouped by dimension (`Overworld`, `Nether`, `End`).
fn entities_on_plates(g: &Game) -> [Vec<BlockPos>; 3] {
    let mut out: [Vec<BlockPos>; 3] = Default::default();
    let mut seen: [Option<ahash::AHashSet<BlockPos>>; 3] = Default::default();
    let mut last_key = (rine_world::DimensionId::Overworld, ChunkPos::new(i32::MIN, i32::MIN));
    let mut last_chunk: Option<&rine_world::Chunk> = None;
    let mut visit = |dim: rine_world::DimensionId, min: [f64; 3], max: [f64; 3], can_trigger_tripwire: bool, is_minecart: bool, is_arrow: bool| {
        let di = dim_idx(dim);
        let min_y = dim.min_y();
        let max_y = dim.max_y();
        let e = 1e-7;
        let x0 = (min[0] + e).floor() as i32;
        let x1 = (max[0] - e).floor() as i32;
        let y0 = min_y.max((min[1] + e).floor() as i32);
        let y1 = max_y.min((max[1] - e).floor() as i32);
        let z0 = (min[2] + e).floor() as i32;
        let z1 = (max[2] - e).floor() as i32;
        if y0 > y1 {
            return;
        }
        let dim_chunks = &g.dim_world(dim).chunks;
        for x in x0..=x1 {
            let cx = x >> 4;
            for y in y0..=y1 {
                let si = ((y - min_y) >> 4) as usize;
                for z in z0..=z1 {
                    let cp = ChunkPos::new(cx, z >> 4);
                    let key = (dim, cp);
                    if key != last_key {
                        last_key = key;
                        last_chunk = dim_chunks.get(&cp).map(|s| &*s.chunk);
                    }
                    let Some(c) = last_chunk else { continue };
                    let Some(sec) = c.sections.get(si) else { continue };
                    if sec.non_air == 0 {
                        continue;
                    }
                    let st = if sec.blocks.is_some() { c.get(x & 15, y, z & 15) } else { sec.single };
                    let hit = match kind(st) {
                        K::Plate { .. } | K::Weighted(_) => true,
                        K::Tripwire => {
                            can_trigger_tripwire
                                && !data::on(st, data::P::Powered)
                                && {
                                    let (wmin, wmax) = tripwire::wire_bounds(BlockPos::new(x, y, z), st);
                                    intersects((min, max), wmin, wmax)
                                }
                        }
                        K::DetectorRail => is_minecart && !data::on(st, data::P::Powered),
                        K::Button(_) => is_arrow && !data::on(st, data::P::Powered) && engine::button_can_arrow(st),
                        _ => false,
                    };
                    if hit {
                        let p = BlockPos::new(x, y, z);
                        let is_new = match &mut seen[di] {
                            Some(set) => set.insert(p),
                            None if out[di].len() >= 16 => {
                                let mut set: ahash::AHashSet<BlockPos> = out[di].iter().copied().collect();
                                let ins = set.insert(p);
                                seen[di] = Some(set);
                                ins
                            }
                            None => !out[di].contains(&p),
                        };
                        if is_new {
                            out[di].push(p);
                        }
                    }
                }
            }
        }
    };
    for p in g.players.iter().flatten() {
        if p.gamemode == 3 {
            continue;
        }
        let (min, max) = player_box(p);
        visit(p.dim, min, max, true, false, false);
    }
    for e in &g.entities.list {
        if e.removed {
            continue;
        }
        let (min, max) = entity_box(e);
        visit(
            e.dim,
            min,
            max,
            !is_ignoring_block_triggers(e),
            matches!(e.kind, entity::Kind::Minecart(_)),
            matches!(e.kind, entity::Kind::Arrow { .. }),
        );
    }
    out
}

fn player_box(p: &super::player::Player) -> ([f64; 3], [f64; 3]) {
    let h = if p.sneaking { 1.5 } else { 1.8 };
    ([p.pos[0] - 0.3, p.pos[1], p.pos[2] - 0.3], [p.pos[0] + 0.3, p.pos[1] + h, p.pos[2] + 0.3])
}

fn entity_box(e: &entity::Ent) -> ([f64; 3], [f64; 3]) {
    let (w, h) = e.size();
    ([e.pos[0] - w / 2.0, e.pos[1], e.pos[2] - w / 2.0], [e.pos[0] + w / 2.0, e.pos[1] + h, e.pos[2] + w / 2.0])
}

fn intersects(a: ([f64; 3], [f64; 3]), min: [f64; 3], max: [f64; 3]) -> bool {
    a.0[0] < max[0] && a.1[0] > min[0] && a.0[1] < max[1] && a.1[1] > min[1] && a.0[2] < max[2] && a.1[2] > min[2]
}

// ------------------------------------------------------------------ Lvl for the game

/// Run engine code against the game. The engine state is taken out of the
/// world for the call and put back in the hooks.
#[cfg(test)]
pub(crate) fn test_misc_tick(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos, st: u16) {
    with_engine_dim(g, dim, None, |rs, l| crate::game::blocks::misc::tick(rs, l, st, pos));
}

#[cfg(test)]
pub(crate) fn test_misc_random_tick(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos, st: u16) {
    let mut rng = crate::game::blocks::Rng::new(g.tick ^ 0x517cc1b727220a95);
    with_engine_dim(g, dim, None, |rs, l| crate::game::blocks::misc::random_tick(rs, l, st, pos, &mut rng));
}

#[cfg(test)]
pub(crate) fn test_note_block_sound(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos) -> Option<String> {
    let mut out = None;
    with_engine_dim(g, dim, None, |_rs, l| {
        out = l.note_block_sound(pos);
    });
    out
}

fn with_engine(g: &mut Game, actor: Option<usize>, f: impl FnOnce(&mut Rs, &mut GameLvl)) {
    with_engine_dim(g, rine_world::DimensionId::Overworld, actor, f);
}

pub(crate) fn with_engine_dim(g: &mut Game, dim: rine_world::DimensionId, actor: Option<usize>, f: impl FnOnce(&mut Rs, &mut GameLvl)) {
    let experimental_redstone = g.enabled_features.contains(rine_data::flags::FeatureFlags::REDSTONE_EXPERIMENTS);
    let mut rs = std::mem::take(&mut g.dim_world_mut(dim).redstone);
    rs.experimental_redstone = experimental_redstone;
    {
        let seed = g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut l = GameLvl {
            g,
            dim,
            actor,
            rng: seed,
            cache: std::cell::Cell::new(NO_CHUNK),
            drop_buf: Vec::new(),
        };
        f(&mut rs, &mut l);
    }
    // anything scheduled from hooks while the state was out
    let inner = std::mem::replace(&mut g.dim_world_mut(dim).redstone, rs);
    g.dim_world_mut(dim).redstone.absorb(inner);
}

pub(crate) struct GameLvl<'a> {
    g: &'a mut Game,
    dim: rine_world::DimensionId,
    actor: Option<usize>,
    rng: u64,
    /// Last chunk read by `chunk()` (most reads of a block tick hit the same
    /// chunk; skips the map lookup, about 2x per read). Cleared by every
    /// `&mut self` method, since those may change the chunk map.
    cache: std::cell::Cell<(rine_world::ChunkPos, *const rine_world::Chunk)>,
    drop_buf: Vec<crate::stack::Stack>,
}

const NO_CHUNK: (rine_world::ChunkPos, *const rine_world::Chunk) = (rine_world::ChunkPos { x: i32::MIN, z: i32::MIN }, std::ptr::null());

impl GameLvl<'_> {
    #[inline]
    fn chunk(&self, cp: ChunkPos) -> Option<&rine_world::Chunk> {
        let (cpos, mut ptr) = self.cache.get();
        if cpos != cp || ptr.is_null() {
            ptr = self.g.dim_world(self.dim).chunks.get(&cp).map_or(std::ptr::null(), |s| &*s.chunk as *const rine_world::Chunk);
            if ptr.is_null() {
                return None;
            }
            self.cache.set((cp, ptr));
        }
        // SAFETY: `ptr` points into `self.g.dim_world(self.dim).chunks`, which only changes
        // through `&mut self` (every such method clears the cache first), so
        // the slot is still there and nothing mutable aliases it now.
        Some(unsafe { &*ptr })
    }
}

/// Sound event id by short name, cached so repeated sounds do not allocate.
fn sound_id(name: &str) -> Option<u32> {
    static CACHE: RwLock<Option<ahash::AHashMap<String, Option<u32>>>> = RwLock::new(None);
    if let Some(m) = CACHE.read().as_ref() {
        if let Some(id) = m.get(name) {
            return *id;
        }
    }
    let id = rine_data::get().registries.id("minecraft:sound_event", &format!("minecraft:{name}"));
    CACHE.write().get_or_insert_with(Default::default).insert(name.to_string(), id);
    id
}

fn chunk_of(p: BlockPos) -> ChunkPos {
    ChunkPos::new(p.x >> 4, p.z >> 4)
}

fn read_sky_in_chunk(c: &rine_world::Chunk, p: BlockPos) -> u8 {
    if !c.dim.has_skylight() {
        return 0;
    }
    let min_y = c.min_y();
    let si = ((p.y - min_y) >> 4) as usize;
    let Some(sec) = c.sections.get(si) else { return 0 };
    let (lx, ly, lz) = ((p.x & 15) as usize, (p.y & 15) as usize, (p.z & 15) as usize);
    match &sec.sky {
        Some(arr) => {
            let i = rine_world::chunk::idx(lx, ly, lz);
            (arr[i >> 1] >> ((i & 1) * 4)) & 15
        }
        None => {
            let h = c.motion_blocking[lx + lz * 16] as i32 + min_y - 1;
            if p.y >= h { 15 } else { 0 }
        }
    }
}

fn read_sky_dim(g: &Game, dim: rine_world::DimensionId, p: BlockPos) -> u8 {
    if !dim.has_skylight() {
        return 0;
    }
    if p.y > dim.max_y() {
        return 15;
    }
    if p.y < dim.min_y() {
        return 0;
    }
    let Some(slot) = g.dim_world(dim).chunks.get(&chunk_of(p)) else { return 0 };
    read_sky_in_chunk(&slot.chunk, p)
}

fn read_block_light_in_chunk(c: &rine_world::Chunk, p: BlockPos) -> u8 {
    let si = ((p.y - c.min_y()) >> 4) as usize;
    let Some(sec) = c.sections.get(si) else { return 0 };
    match &sec.block_light {
        Some(arr) => {
            let i = rine_world::chunk::idx((p.x & 15) as usize, (p.y & 15) as usize, (p.z & 15) as usize);
            (arr[i >> 1] >> ((i & 1) * 4)) & 15
        }
        None => 0,
    }
}

fn has_trigger_in(g: &Game, dim: rine_world::DimensionId, min: [f64; 3], max: [f64; 3]) -> bool {
    for p in g.players.iter().flatten() {
        if p.dim == dim && p.gamemode != 3 && intersects(player_box(p), min, max) {
            return true;
        }
    }
    for e in &g.entities.list {
        if !e.removed && e.dim == dim && !is_ignoring_block_triggers(e) && intersects(entity_box(e), min, max) {
            return true;
        }
    }
    false
}

fn has_minecart_in(g: &Game, dim: rine_world::DimensionId, min: [f64; 3], max: [f64; 3]) -> bool {
    for e in &g.entities.list {
        if !e.removed && e.dim == dim && matches!(e.kind, entity::Kind::Minecart(_)) && intersects(entity_box(e), min, max) {
            return true;
        }
    }
    false
}

/// Vanilla `DetectorRailBlock.getAnalogOutputSignal`: command block minecart `SuccessCount`
/// takes priority over container minecarts (`Chest` 27 slots, `Hopper` 5 slots).
fn detector_rail_signal_in(g: &Game, dim: rine_world::DimensionId, min: [f64; 3], max: [f64; 3]) -> u8 {
    use entity::ai::vehicle::MinecartKind;
    let mut first_container: Option<(i32, usize)> = None;
    for e in &g.entities.list {
        if e.removed || e.dim != dim {
            continue;
        }
        let entity::Kind::Minecart(mc) = e.kind else { continue };
        if !intersects(entity_box(e), min, max) {
            continue;
        }
        match mc.kind {
            MinecartKind::CommandBlock => {
                let sc = g
                    .ent_meta
                    .get(&e.eid)
                    .and_then(|m| m.extra.as_ref())
                    .and_then(|t| t.get_int("SuccessCount"))
                    .unwrap_or(0);
                return sc.clamp(0, 15) as u8;
            }
            MinecartKind::Chest if first_container.is_none() => first_container = Some((e.eid, 27)),
            MinecartKind::Hopper if first_container.is_none() => first_container = Some((e.eid, 5)),
            _ => {}
        }
    }
    let Some((eid, slots)) = first_container else { return 0 };
    let Some(items) = g
        .ent_meta
        .get(&eid)
        .and_then(|m| m.extra.as_ref())
        .and_then(|t| t.get("Items"))
        .map(rine_protocol::nbt::Tag::as_list)
    else {
        return 0;
    };
    let reg = rine_data::get().registries.reg("minecraft:item");
    let mut fullness = 0f32;
    let mut any = false;
    for entry in items {
        let slot = entry.get_byte_or("Slot", 0) as i32;
        if slot < 0 || (slot as usize) >= slots {
            continue;
        }
        let Some(id_str) = entry.get_str("id") else { continue };
        let Some(item_id) = reg.id_with_default_ns(id_str) else { continue };
        let count = entry.get_int_or("count", 1);
        if count <= 0 {
            continue;
        }
        any = true;
        fullness += count as f32 / super::player::max_stack(item_id).max(1) as f32;
    }
    if !any {
        return 0;
    }
    ((fullness / slots as f32) * 14.0).floor() as u8 + 1
}

#[inline]
fn uuid_from_nbt(t: &rine_protocol::nbt::Tag) -> Option<uuid::Uuid> {
    let rine_protocol::nbt::Tag::IntArray(a) = t else { return None };
    if a.len() != 4 {
        return None;
    }
    let v = ((a[0] as u32 as u128) << 96)
        | ((a[1] as u32 as u128) << 64)
        | ((a[2] as u32 as u128) << 32)
        | (a[3] as u32 as u128);
    Some(uuid::Uuid::from_u128(v))
}

fn count_in(g: &Game, dim: rine_world::DimensionId, min: [f64; 3], max: [f64; 3], living_only: bool) -> usize {
    let mut n = 0usize;
    for p in g.players.iter().flatten() {
        if p.dim == dim
            && !p.dead
            && p.gamemode != 3
            && p.pos[0] + 0.3 > min[0]
            && p.pos[0] - 0.3 < max[0]
            && p.pos[2] + 0.3 > min[2]
            && p.pos[2] - 0.3 < max[2]
            && p.pos[1] < max[1]
            && intersects(player_box(p), min, max)
        {
            n += 1;
        }
    }
    for e in &g.entities.list {
        if e.removed || e.dim != dim || e.pos[1] >= max[1] {
            continue;
        }
        if living_only {
            let is_living = match &e.kind {
                entity::Kind::Mob(m) => !m.dead,
                entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::ArmorStand(s)) => !s.is_marker(),
                entity::Kind::Other { living } => *living,
                _ => false,
            };
            if !is_living {
                continue;
            }
        }
        if intersects(entity_box(e), min, max) {
            n += 1;
        }
    }
    n
}

impl Lvl for GameLvl<'_> {
    fn get(&self, p: BlockPos) -> u16 {
        if !(self.dim.min_y()..=self.dim.max_y()).contains(&p.y) {
            return 0;
        }
        self.chunk(chunk_of(p)).map_or(0, |c| c.get(p.x & 15, p.y, p.z & 15))
    }

    fn loaded(&self, p: BlockPos) -> bool {
        (self.dim.min_y()..=self.dim.max_y()).contains(&p.y) && self.chunk(chunk_of(p)).is_some()
    }

    fn block_ticking(&self, p: BlockPos) -> bool {
        (self.dim.min_y()..=self.dim.max_y()).contains(&p.y)
            && self.g.dim_world(self.dim).is_chunk_block_ticking_cached(chunk_of(p))
    }

    fn be_ticking(&self, p: BlockPos) -> bool {
        let w = self.g.dim_world(self.dim);
        !w.is_dimension_idle_frozen()
            && (self.dim.min_y()..=self.dim.max_y()).contains(&p.y)
            && w.is_chunk_block_ticking_cached(chunk_of(p))
    }

    fn raw_set(&mut self, p: BlockPos, st: u16) -> u16 {
        self.cache.set(NO_CHUNK);
        let w = self.g.dim_world_mut(self.dim);
        w.rs_mute = true;
        let old = w.set_block(p, st);
        w.rs_mute = false;
        old
    }

    fn time(&self) -> u64 {
        self.g.dim_world(self.dim).rs_time
    }

    fn day_time(&self) -> i64 {
        self.g.day_time
    }

    fn sky_light(&self, p: BlockPos) -> u8 {
        if !self.dim.has_skylight() {
            return 0;
        }
        if p.y > self.dim.max_y() {
            return 15;
        }
        if p.y < self.dim.min_y() {
            return 0;
        }
        self.chunk(chunk_of(p)).map_or(0, |c| read_sky_in_chunk(c, p))
    }

    fn level_event(&mut self, ev: i32, p: BlockPos, data: i32) {
        self.cache.set(NO_CHUNK);
        let f = out::frame(out::level_event(ev, p, data));
        self.g.send_chunk_viewers_dim(self.dim, chunk_of(p), &f);
    }

    fn sound(&mut self, name: &str, p: BlockPos, vol: f32, pitch: f32, cat: i32, skip_actor: bool) {
        self.cache.set(NO_CHUNK);
        let Some(id) = sound_id(name) else { return };
        self.rng = self.rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let f = out::frame(out::sound(id, cat, p.x as f64 + 0.5, p.y as f64 + 0.5, p.z as f64 + 0.5, vol, pitch, self.rng as i64));
        let skip = if skip_actor { self.actor } else { None };
        self.g.send_chunk_viewers_except_dim(self.dim, chunk_of(p), &f, skip);
    }

    fn block_event_packet(&mut self, p: BlockPos, blk: u16, a: u8, b: u8) {
        self.cache.set(NO_CHUNK);
        use rine_protocol::Writer;
        let f = out::frame(rine_protocol::frame::packet(rine_protocol::ids::play::C_BLOCK_EVENT, |w| {
            w.w_pos(p);
            w.w_u8(a);
            w.w_u8(b);
            w.w_varint(blk as i32);
        }));
        self.g.send_chunk_viewers_dim(self.dim, chunk_of(p), &f);
    }

    fn drop_block(&mut self, p: BlockPos, st: u16) {
        self.cache.set(NO_CHUNK);
        let dim = self.dim;
        super::loot::block_drops_into(st, 0, &mut self.drop_buf);
        for i in 0..self.drop_buf.len() {
            let d = self.drop_buf[i].clone();
            let off = entity::rand_f64((p.x as u64) ^ ((p.z as u64) << 20) ^ ((p.y as u64) << 40) ^ self.g.tick);
            entity::spawn_item_in(
                self.g,
                dim,
                [p.x as f64 + 0.25 + off * 0.5, p.y as f64 + 0.25, p.z as f64 + 0.25 + (1.0 - off) * 0.5],
                [(off - 0.5) * 0.2, 0.2, (0.5 - off) * 0.2],
                d,
                10,
            );
        }
    }

    fn prime_tnt(&mut self, p: BlockPos) {
        if !self.g.rules.bool_at(super::cmd::rules::IDX_TNT_EXPLODES) {
            return;
        }
        self.cache.set(NO_CHUNK);
        let dim = self.dim;
        entity::spawn_tnt_in(self.g, dim, [p.x as f64 + 0.5, p.y as f64, p.z as f64 + 0.5], 80);
        self.sound("entity.tnt.primed", p, 1.0, 1.0, engine::CAT_BLOCKS, false);
    }

    fn count_entities(&self, min: [f64; 3], max: [f64; 3], living_only: bool) -> usize {
        count_in(self.g, self.dim, min, max, living_only)
    }
    fn has_trigger_entity(&self, min: [f64; 3], max: [f64; 3]) -> bool {
        has_trigger_in(self.g, self.dim, min, max)
    }
    fn has_arrow_in(&self, pos: BlockPos) -> bool {
        let min = [pos.x as f64, pos.y as f64, pos.z as f64];
        let max = [min[0] + 1.0, min[1] + 1.0, min[2] + 1.0];
        self.g.entities.list.iter().any(|e| {
            !e.removed
                && e.dim == self.dim
                && matches!(e.kind, entity::Kind::Arrow { .. })
                && intersects(entity_box(e), min, max)
        })
    }
    fn note_block_sound(&self, pos: BlockPos) -> Option<String> {
        let above = pos.offset(0, 1, 0);
        if !(self.dim.min_y()..=self.dim.max_y()).contains(&above.y) {
            return None;
        }
        let c = self.chunk(chunk_of(above))?;
        super::blockent::find(c, above)
            .and_then(|be| be.nbt.as_ref())
            .and_then(|nbt| nbt.get_str("note_block_sound"))
            .map(str::to_owned)
    }
    fn has_minecart(&self, min: [f64; 3], max: [f64; 3]) -> bool {
        has_minecart_in(self.g, self.dim, min, max)
    }
    fn detector_rail_signal(&self, min: [f64; 3], max: [f64; 3]) -> u8 {
        detector_rail_signal_in(self.g, self.dim, min, max)
    }

    fn container_signal(&self, p: BlockPos, st: u16) -> Option<u8> {
        super::containers::analog_signal_in(self.dim, p, st)
    }
    fn shelf_signal(&self, p: BlockPos) -> u8 {
        self.g
            .dim_world(self.dim)
            .chunks
            .get(&chunk_of(p))
            .and_then(|s| super::blockent::find(&s.chunk, p))
            .map(|be| super::blocks::shelf::Shelf::from_nbt(be.nbt.as_ref()).analog_signal())
            .unwrap_or(0)
    }
    fn decorated_pot_signal(&self, p: BlockPos) -> u8 {
        self.g
            .dim_world(self.dim)
            .chunks
            .get(&chunk_of(p))
            .and_then(|s| super::blockent::find(&s.chunk, p))
            .map(|be| super::blocks::decorated_pot::DecoratedPot::from_nbt(be.nbt.as_ref()).analog_signal())
            .unwrap_or(0)
    }
    fn creaking_heart_signal(&self, p: BlockPos) -> u8 {
        let st = self.get(p);
        if super::blocks::creaking_heart::heart_state(st) == Some(super::blocks::creaking_heart::HeartState::Uprooted) {
            return 0;
        }
        self.g.blocks.creaking_hearts.signal(self.dim, p)
    }

    fn chest_viewers(&self, p: BlockPos) -> u8 {
        super::containers::viewers_at_pos_in(self.dim, p)
    }
    fn jukebox_playing(&self, p: BlockPos) -> bool {
        super::containers::jukebox_playing_in(self.dim, p)
    }
    fn sculk_sensor_frequency(&self, p: BlockPos) -> u8 {
        self.g.blocks.sculk.last_vibration_frequency(self.dim, p)
    }
    fn on_shrieker_end(&mut self, p: BlockPos) {
        self.g.blocks.sculk.queue_shrieker_respond(self.dim, p);
    }
    fn award_custom_stat(&mut self, stat: u32) {
        if let Some(slot) = self.actor {
            self.g.award_custom_stat(slot, stat, 1);
        }
    }
    fn game_event(&mut self, event: super::blocks::sculk::GameEvent, pos: BlockPos, state: u16) {
        let ctx = match self.actor {
            Some(slot) => super::blocks::sculk::EventContext::from_player(self.g, slot, (state != 0).then_some(state)),
            None => {
                if state != 0 {
                    super::blocks::sculk::EventContext::from_block(state)
                } else {
                    super::blocks::sculk::EventContext::default()
                }
            }
        };
        super::blocks::sculk::emit_block_event(self.g, self.dim, event, pos, ctx);
    }
    fn test_block_signal(&self, pos: BlockPos) -> u8 {
        be_runtime::test_block_signal(self.g, self.dim, pos)
    }
    fn test_block_neighbor_changed(&mut self, pos: BlockPos, has_signal: bool) {
        be_runtime::test_block_neighbor_changed(self.g, self.dim, pos, has_signal);
    }
    fn test_block_tick(&mut self, pos: BlockPos) -> bool {
        be_runtime::test_block_tick(self.g, self.dim, pos)
    }

    fn item_frame_signal(&self, p: BlockPos, dir: u8) -> Option<u8> {
        self.g.entities.item_frames.analog_at(self.dim, p, dir, |eid| {
            let e = self.g.entities.get(eid).filter(|e| !e.removed)?;
            match &e.kind {
                entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::ItemFrame(f)) => Some((e.dim, f)),
                _ => None,
            }
        })
    }

    fn dispense(&mut self, p: BlockPos, st: u16) {
        self.cache.set(NO_CHUNK);
        super::blockinv::dispense_in(self.g, self.dim, p, st);
    }

    fn crafter_set_triggered(&mut self, p: BlockPos, triggered: bool) {
        self.cache.set(NO_CHUNK);
        super::containers::crafter_set_triggered_in(self.g, self.dim, p, triggered);
    }

    fn rand(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 40) as f32 / (1u64 << 24) as f32
    }

    fn has_hooks(&self, blk: u16) -> bool {
        hooks_of(blk).is_some()
    }

    fn block_light(&self, p: BlockPos) -> u8 {
        if !(self.dim.min_y()..=self.dim.max_y()).contains(&p.y) {
            return 0;
        }
        self.chunk(chunk_of(p)).map_or(0, |c| read_block_light_in_chunk(c, p))
    }

    fn raining(&self) -> bool {
        self.dim.has_skylight() && self.g.cs.world.weather.raining
    }

    fn sky_darken(&self) -> u8 {
        if !self.dim.has_skylight() {
            return 0;
        }
        let w = &self.g.cs.world.weather;
        crate::game::blocks::sky_darken(self.g.day_time, w.rain_level, w.thunder_level)
    }

    fn thundering(&self) -> bool {
        self.dim.has_skylight() && self.g.cs.world.weather.thundering
    }

    fn biome(&self, p: BlockPos) -> u8 {
        self.chunk(chunk_of(p)).map_or(0, |c| c.biome_at(p.x, p.y, p.z))
    }

    fn bone_meal_biome(&self, p: BlockPos) -> u8 {
        let (x, y, z) = self.g.dim_world(self.dim).generator.bone_meal_biome_sample(p.x, p.y, p.z);
        self.biome(BlockPos { x, y, z })
    }

    fn temperature(&self, biome: u8, p: BlockPos) -> f32 {
        self.g.dim_world(self.dim).generator.temperature(biome, p.x, p.y, p.z)
    }

    fn has_precipitation(&self, biome: u8) -> bool {
        self.g.dim_world(self.dim).generator.has_precipitation(biome)
    }

    fn height_motion_blocking(&self, x: i32, z: i32) -> i32 {
        let min_y = self.dim.min_y();
        match self.chunk(ChunkPos::new(x >> 4, z >> 4)) {
            Some(c) => c.motion_blocking[(x & 15) as usize + (z & 15) as usize * 16] as i32 + min_y,
            None => min_y,
        }
    }

    fn height_world_surface(&self, x: i32, z: i32) -> i32 {
        let min_y = self.dim.min_y();
        match self.chunk(ChunkPos::new(x >> 4, z >> 4)) {
            Some(c) => c.world_surface[(x & 15) as usize + (z & 15) as usize * 16] as i32 + min_y,
            None => min_y,
        }
    }

    fn rules(&self) -> Option<&crate::game::cmd::rules::GameRules> {
        Some(&self.g.rules)
    }

    fn pop_resource(&mut self, p: BlockPos, item: u32, count: i32) {
        self.cache.set(NO_CHUNK);
        if !self.g.rules.bool("block_drops") {
            return;
        }
        let dim = self.dim;
        let (at, vel) = crate::item_drops::pop_resource_pos_vel(p);
        entity::spawn_item_in(self.g, dim, at, vel, crate::stack::Stack::new(item, count), 10);
    }

    fn game(&mut self) -> Option<&mut Game> {
        self.cache.set(NO_CHUNK);
        Some(self.g)
    }

    fn dim(&self) -> rine_world::DimensionId {
        self.dim
    }

    fn actor_slot(&self) -> Option<usize> {
        self.actor
    }

    fn hook_neighbor(&mut self, rs: &mut Rs, p: BlockPos, st: u16) -> bool {
        self.cache.set(NO_CHUNK);
        let Some(f) = hooks_of(block(st)).and_then(|h| h.neighbor_changed) else { return false };
        let dim = self.dim;
        std::mem::swap(rs, &mut self.g.dim_world_mut(dim).redstone);
        f(self.g, p, st);
        std::mem::swap(rs, &mut self.g.dim_world_mut(dim).redstone);
        true
    }

    fn hook_tick(&mut self, rs: &mut Rs, p: BlockPos, st: u16) -> bool {
        self.cache.set(NO_CHUNK);
        let Some(f) = hooks_of(block(st)).and_then(|h| h.tick) else { return false };
        let dim = self.dim;
        std::mem::swap(rs, &mut self.g.dim_world_mut(dim).redstone);
        f(self.g, p, st);
        std::mem::swap(rs, &mut self.g.dim_world_mut(dim).redstone);
        true
    }

    fn schedule_water_tick(&mut self, p: BlockPos) {
        let due = self.g.tick + super::fluids::Kind::Water.tick_delay();
        self.g.dim_world_mut(self.dim).fluids.schedule(p, super::fluids::Kind::Water, due);
    }

    fn command_block_signal(&self, p: BlockPos) -> u8 {
        self.chunk(chunk_of(p))
            .and_then(|c| super::blockent::find(c, p))
            .and_then(|be| be.nbt.as_ref())
            .and_then(|nbt| nbt.get("SuccessCount"))
            .and_then(rine_protocol::nbt::Tag::as_int)
            .map_or(0, |v| v.clamp(0, 15) as u8)
    }

    fn save_comparator_output(&mut self, p: BlockPos, output: u8) {
        self.cache.set(NO_CHUNK);
        let cp = chunk_of(p);
        if let Some(slot) = self.g.dim_world_mut(self.dim).chunks.get_mut(&cp) {
            let st = slot.chunk.get(p.x & 15, p.y, p.z & 15);
            if kind(st) == K::Comparator {
                if let Some(tid) = super::blockent::type_of_block(block(st) as u32) {
                    let mut tag = super::blockent::find(&slot.chunk, p)
                        .and_then(|be| be.nbt.clone())
                        .unwrap_or_else(rine_protocol::nbt::Tag::compound);
                    super::blockent::put(&mut tag, "OutputSignal", rine_protocol::nbt::Tag::Int(i32::from(output)));
                    super::blockent::upsert_be(&mut slot.chunk, p, tid, Some(tag));
                }
            }
        }
    }

    fn save_moving_piston(&mut self, p: BlockPos, moving: Option<engine::Moving>) {
        self.cache.set(NO_CHUNK);
        let cp = chunk_of(p);
        if let Some(slot) = self.g.dim_world_mut(self.dim).chunks.get_mut(&cp) {
            piston::write_moving_be(&mut slot.chunk, p, moving);
        }
    }

    fn piston_push_entities(
        &mut self,
        pos: BlockPos,
        moved_state: u16,
        dir: u8,
        extending: bool,
        old_progress: f32,
        new_progress: f32,
    ) {
        self.cache.set(NO_CHUNK);
        be_runtime::piston_push_entities(self.g, self.dim, pos, moved_state, dir, extending, old_progress, new_progress);
    }
}

/// Read-only view for signal queries from other modules.
struct View<'a> {
    g: &'a Game,
    dim: rine_world::DimensionId,
}

impl tripwire::BlockView for View<'_> {
    #[inline]
    fn get(&self, p: BlockPos) -> u16 {
        self.g.dim_world(self.dim).get_block(p.x, p.y, p.z)
    }
}

impl Lvl for View<'_> {
    fn get(&self, p: BlockPos) -> u16 {
        self.g.dim_world(self.dim).get_block(p.x, p.y, p.z)
    }
    fn loaded(&self, p: BlockPos) -> bool {
        (self.dim.min_y()..=self.dim.max_y()).contains(&p.y) && self.g.dim_world(self.dim).is_loaded(p.x, p.z)
    }
    fn raw_set(&mut self, _p: BlockPos, _st: u16) -> u16 {
        0
    }
    fn time(&self) -> u64 {
        self.g.dim_world(self.dim).rs_time
    }
    fn day_time(&self) -> i64 {
        self.g.day_time
    }
    fn sky_light(&self, p: BlockPos) -> u8 {
        read_sky_dim(self.g, self.dim, p)
    }
    fn level_event(&mut self, _ev: i32, _p: BlockPos, _data: i32) {}
    fn sound(&mut self, _name: &str, _p: BlockPos, _vol: f32, _pitch: f32, _cat: i32, _skip_actor: bool) {}
    fn block_event_packet(&mut self, _p: BlockPos, _block: u16, _a: u8, _b: u8) {}
    fn drop_block(&mut self, _p: BlockPos, _st: u16) {}
    fn prime_tnt(&mut self, _p: BlockPos) {}
    fn count_entities(&self, min: [f64; 3], max: [f64; 3], living_only: bool) -> usize {
        count_in(self.g, self.dim, min, max, living_only)
    }
    fn has_trigger_entity(&self, min: [f64; 3], max: [f64; 3]) -> bool {
        has_trigger_in(self.g, self.dim, min, max)
    }
    fn has_arrow_in(&self, pos: BlockPos) -> bool {
        let min = [pos.x as f64, pos.y as f64, pos.z as f64];
        let max = [min[0] + 1.0, min[1] + 1.0, min[2] + 1.0];
        self.g.entities.list.iter().any(|e| {
            !e.removed
                && e.dim == self.dim
                && matches!(e.kind, entity::Kind::Arrow { .. })
                && intersects(entity_box(e), min, max)
        })
    }
    fn note_block_sound(&self, pos: BlockPos) -> Option<String> {
        let above = pos.offset(0, 1, 0);
        if !(self.dim.min_y()..=self.dim.max_y()).contains(&above.y) {
            return None;
        }
        let c = &self.g.dim_world(self.dim).chunks.get(&chunk_of(above))?.chunk;
        super::blockent::find(c, above)
            .and_then(|be| be.nbt.as_ref())
            .and_then(|nbt| nbt.get_str("note_block_sound"))
            .map(str::to_owned)
    }
    fn has_minecart(&self, min: [f64; 3], max: [f64; 3]) -> bool {
        has_minecart_in(self.g, self.dim, min, max)
    }
    fn detector_rail_signal(&self, min: [f64; 3], max: [f64; 3]) -> u8 {
        detector_rail_signal_in(self.g, self.dim, min, max)
    }
    fn container_signal(&self, p: BlockPos, st: u16) -> Option<u8> {
        super::containers::analog_signal_in(self.dim, p, st)
    }
    fn shelf_signal(&self, p: BlockPos) -> u8 {
        self.g
            .dim_world(self.dim)
            .chunks
            .get(&chunk_of(p))
            .and_then(|s| super::blockent::find(&s.chunk, p))
            .map(|be| super::blocks::shelf::Shelf::from_nbt(be.nbt.as_ref()).analog_signal())
            .unwrap_or(0)
    }
    fn decorated_pot_signal(&self, p: BlockPos) -> u8 {
        self.g
            .dim_world(self.dim)
            .chunks
            .get(&chunk_of(p))
            .and_then(|s| super::blockent::find(&s.chunk, p))
            .map(|be| super::blocks::decorated_pot::DecoratedPot::from_nbt(be.nbt.as_ref()).analog_signal())
            .unwrap_or(0)
    }
    fn creaking_heart_signal(&self, p: BlockPos) -> u8 {
        let st = self.get(p);
        if super::blocks::creaking_heart::heart_state(st) == Some(super::blocks::creaking_heart::HeartState::Uprooted) {
            return 0;
        }
        self.g.blocks.creaking_hearts.signal(self.dim, p)
    }
    fn chest_viewers(&self, p: BlockPos) -> u8 {
        super::containers::viewers_at_pos_in(self.dim, p)
    }
    fn jukebox_playing(&self, p: BlockPos) -> bool {
        super::containers::jukebox_playing_in(self.dim, p)
    }
    fn sculk_sensor_frequency(&self, p: BlockPos) -> u8 {
        self.g.blocks.sculk.last_vibration_frequency(self.dim, p)
    }

    fn item_frame_signal(&self, p: BlockPos, dir: u8) -> Option<u8> {
        self.g.entities.item_frames.analog_at(self.dim, p, dir, |eid| {
            let e = self.g.entities.get(eid).filter(|e| !e.removed)?;
            match &e.kind {
                entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::ItemFrame(f)) => Some((e.dim, f)),
                _ => None,
            }
        })
    }
    fn command_block_signal(&self, p: BlockPos) -> u8 {
        self.g
            .dim_world(self.dim)
            .chunks
            .get(&chunk_of(p))
            .and_then(|s| super::blockent::find(&s.chunk, p))
            .and_then(|be| be.nbt.as_ref())
            .and_then(|nbt| nbt.get("SuccessCount"))
            .and_then(rine_protocol::nbt::Tag::as_int)
            .map_or(0, |v| v.clamp(0, 15) as u8)
    }
    fn height_world_surface(&self, x: i32, z: i32) -> i32 {
        let min_y = self.dim.min_y();
        match self.g.dim_world(self.dim).chunks.get(&ChunkPos::new(x >> 4, z >> 4)) {
            Some(s) => s.chunk.world_surface[(x & 15) as usize + (z & 15) as usize * 16] as i32 + min_y,
            None => min_y,
        }
    }
    fn rand(&mut self) -> f32 {
        0.5
    }
    fn dim(&self) -> rine_world::DimensionId {
        self.dim
    }
}

#[cfg(test)]
mod domain3_tests {
    use super::*;
    use rine_protocol::nbt::Tag;
    use rine_world::DimensionId;

    #[test]
    fn domain3_stone_plate_mob_nether_daylight_cmdblock_and_bell() {
        rine_data::init();
        let mut g = game_tests::setup("domain3_rs");
        let b = &rine_data::get().blocks;
        let o = game_tests::origin(&g);

        // 1. Stone pressure plate (`living_only = true`) detects alive Kind::Mob.
        let ppos = o.offset(2, 1, 2);
        let pig_ty = rine_data::get().entities.id("minecraft:pig").unwrap() as u16;
        let _ = entity::spawn_mob_in(&mut g, DimensionId::Overworld, pig_ty, [ppos.x as f64 + 0.5, ppos.y as f64, ppos.z as f64 + 0.5]);
        let min = [ppos.x as f64 + 0.125, ppos.y as f64, ppos.z as f64 + 0.125];
        let max = [ppos.x as f64 + 0.875, ppos.y as f64 + 0.25, ppos.z as f64 + 0.875];
        assert_eq!(count_in(&g, DimensionId::Overworld, min, max, true), 1);

        // 2. Command block comparator analog output reads SuccessCount clamped to 0..=15.
        let cbpos = o.offset(6, 1, 2);
        let cbst = b.default_state("minecraft:command_block");
        g.world.set_block(cbpos, cbst);
        let cp = ChunkPos::new(cbpos.x >> 4, cbpos.z >> 4);
        let tid = super::super::blockent::type_of_block(block(cbst) as u32).unwrap();
        let tag = Tag::compound().with("SuccessCount", Tag::Int(22));
        super::super::blockent::upsert_be(&mut g.world.chunks.get_mut(&cp).unwrap().chunk, cbpos, tid, Some(tag));
        let view = View { g: &g, dim: DimensionId::Overworld };
        assert_eq!(engine::analog_output(&view, cbst, cbpos), 15);

        // 3. Daylight detector reflects weather sky_darken in Overworld.
        let dl_pos = o.offset(8, 1, 2);
        let dl_st = b.parse_state("minecraft:daylight_detector[inverted=false,power=0]").unwrap();
        g.world.set_block(dl_pos, dl_st);
        g.day_time = 6000;
        g.cs.world.weather.rain_level = 0.0;
        g.cs.world.weather.thunder_level = 0.0;
        with_engine_dim(&mut g, DimensionId::Overworld, None, |rs, l| engine::daylight_update(rs, l, dl_st, dl_pos));
        let clear_pow = data::get(g.world.get_block(dl_pos.x, dl_pos.y, dl_pos.z), data::P::Power);
        g.cs.world.weather.rain_level = 1.0;
        g.cs.world.weather.thunder_level = 1.0;
        let cur_dl = g.world.get_block(dl_pos.x, dl_pos.y, dl_pos.z);
        with_engine_dim(&mut g, DimensionId::Overworld, None, |rs, l| engine::daylight_update(rs, l, cur_dl, dl_pos));
        let storm_pow = data::get(g.world.get_block(dl_pos.x, dl_pos.y, dl_pos.z), data::P::Power);
        assert!(storm_pow < clear_pow, "storm sky_darken must lower daylight detector power");

        // 4. Redstone bell ringing registers in `g.blocks.bells` for raider resonation.
        let bell_pos = o.offset(10, 1, 2);
        let bell_st = b.default_state("minecraft:bell");
        let rb_st = b.default_state("minecraft:redstone_block");
        g.world.set_block(bell_pos, bell_st);
        g.do_tick();
        g.world.set_block(bell_pos.offset(1, 0, 0), rb_st);
        g.do_tick();
        assert!(g.blocks.bells.get_mut(DimensionId::Overworld, bell_pos).is_some());
    }
}
