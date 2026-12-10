//! Core redstone state, world trait (`Lvl`), scheduling/updater queues, signal
//! evaluation, moving-piston NBT persistence, and zero-cost `EngineOps` callback trait.

use super::data::*;
use ahash::{AHashMap, AHashSet};
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::sync::OnceLock;

/// Reused resolver lists.
#[derive(Default)]
pub struct Scratch {
    pub(super) to_push: Vec<BlockPos>,
    pub(super) to_destroy: Vec<BlockPos>,
}


/// Zero-cost static-dispatch callbacks from `piston` and `rails` into `engine`.
pub trait EngineOps {
    fn set_block<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16, flags: u32, limit: i32) -> bool;
    fn remove_block<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, piston: bool) -> bool;
    fn update_neighbors_at<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, blk: u16);
    fn update_comparators<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, blk: u16);
    fn neighbor_changed_at<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, blk: u16);
    fn neighbor_changed_full<L: Lvl>(rs: &mut Rs, l: &mut L, state: u16, pos: BlockPos, blk: u16, piston: bool);
    fn update_from_neighbour_shapes<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) -> u16;
    fn update_or_destroy<L: Lvl>(rs: &mut Rs, l: &mut L, cur: u16, new: u16, pos: BlockPos, flags: u32, limit: i32);
    fn neighbour_shapes<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, flags: u32, limit: i32);
    fn indirect_shapes<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, flags: u32, limit: i32);
    fn after_removal<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, piston: bool);
}

/// `Block.UPDATE_*` flags.
pub mod fl {
    pub const NEIGHBORS: u32 = 1;
    pub const CLIENTS: u32 = 2;
    pub const INVISIBLE: u32 = 4;
    pub const IMMEDIATE: u32 = 8;
    pub const KNOWN_SHAPE: u32 = 16;
    pub const SUPPRESS_DROPS: u32 = 32;
    pub const MOVE_BY_PISTON: u32 = 64;
    pub const SKIP_WIRE_SHAPE: u32 = 128;
    pub const SKIP_BE_SIDE_EFFECTS: u32 = 256;
    pub const SKIP_ON_PLACE: u32 = 512;
    pub const ALL: u32 = NEIGHBORS | CLIENTS;
    pub const NONE: u32 = INVISIBLE | SKIP_BE_SIDE_EFFECTS;
}

pub const UPDATE_LIMIT: i32 = 512;
/// `maxChainedNeighborUpdates` (server.properties default).
const MAX_CHAINED: usize = 1_000_000;
/// `maxBlockTicks` per game tick (vanilla 65536).
const MAX_TICKS: usize = 65_536;

/// `TickPriority` values.
pub mod prio {
    pub const EXTREMELY_HIGH: i8 = -3;
    pub const VERY_HIGH: i8 = -2;
    pub const HIGH: i8 = -1;
    pub const NORMAL: i8 = 0;
}

/// Sound categories (`SoundSource` ordinals).
pub const CAT_RECORDS: i32 = 2;
pub const CAT_BLOCKS: i32 = 4;

/// The world as the engine sees it.
pub trait Lvl {
    /// Block state; air for unloaded positions.
    fn get(&self, p: BlockPos) -> u16;
    fn loaded(&self, p: BlockPos) -> bool;
    /// Vanilla `ServerLevel.shouldTickBlocksAt`: true iff chunk is at `FullChunkStatus::BlockTicking` (`level <= 32`).
    #[inline]
    fn block_ticking(&self, p: BlockPos) -> bool {
        self.loaded(p)
    }
    /// True iff block entities should tick at `p` (`shouldTickBlocksAt` and dimension not idle-frozen).
    #[inline]
    fn be_ticking(&self, p: BlockPos) -> bool {
        self.block_ticking(p)
    }
    /// Store a state and send it to clients. Returns the old state.
    fn raw_set(&mut self, p: BlockPos, st: u16) -> u16;
    /// Game time (`getGameTime`).
    fn time(&self) -> u64;
    /// Time of day (`getDayTime`).
    fn day_time(&self) -> i64;
    fn sky_light(&self, p: BlockPos) -> u8;
    fn level_event(&mut self, ev: i32, p: BlockPos, data: i32);
    /// Play a sound at the block center. `skip_actor`: not to the player who caused it.
    fn sound(&mut self, name: &str, p: BlockPos, vol: f32, pitch: f32, cat: i32, skip_actor: bool);
    /// `ClientboundBlockEventPacket` to players in range.
    fn block_event_packet(&mut self, p: BlockPos, block: u16, a: u8, b: u8);
    /// Drop the loot of a destroyed block.
    fn drop_block(&mut self, p: BlockPos, st: u16);
    /// Spawn primed TNT at the block.
    fn prime_tnt(&mut self, p: BlockPos);
    /// Entities touching the box (spectators excluded).
    fn count_entities(&self, min: [f64; 3], max: [f64; 3], living_only: bool) -> usize;
    /// Any non-ignoring entity touching the box (`!Entity.isIgnoringBlockTriggers`).
    fn has_trigger_entity(&self, min: [f64; 3], max: [f64; 3]) -> bool {
        self.count_entities(min, max, false) > 0
    }
    /// Whether any `AbstractMinecart` intersects `[min, max]` (`DetectorRailBlock.checkPressed`).
    fn has_minecart(&self, _min: [f64; 3], _max: [f64; 3]) -> bool {
        false
    }
    /// Comparator analog output of a powered `DetectorRailBlock` (`DetectorRailBlock.getAnalogOutputSignal`).
    fn detector_rail_signal(&self, _min: [f64; 3], _max: [f64; 3]) -> u8 {
        0
    }
    /// Comparator reading of a container block (chest, barrel, furnace...).
    fn container_signal(&self, p: BlockPos, st: u16) -> Option<u8>;
    /// Comparator reading of a `ShelfBlockEntity` (`0..=7` bitmask).
    fn shelf_signal(&self, _p: BlockPos) -> u8 {
        0
    }
    /// Comparator reading of a `DecoratedPotBlockEntity` (`0..=15`).
    fn decorated_pot_signal(&self, _p: BlockPos) -> u8 {
        0
    }
    /// Comparator reading of a `CreakingHeartBlockEntity` (`0..=15`).
    fn creaking_heart_signal(&self, _p: BlockPos) -> u8 {
        0
    }
    /// Players looking into a chest (trapped chest output).
    fn chest_viewers(&self, p: BlockPos) -> u8;
    /// Whether a jukebox at `p` is currently playing a song (`JukeboxBlock.ownSignal`).
    fn jukebox_playing(&self, _p: BlockPos) -> bool {
        false
    }
    /// `SculkSensorBlockEntity.getLastVibrationFrequency` for comparator output.
    fn sculk_sensor_frequency(&self, _p: BlockPos) -> u8 {
        0
    }
    /// Called when `SculkShriekerBlock.tick` finishes its 90-tick `SHRIEKING` state.
    fn on_shrieker_end(&mut self, _p: BlockPos) {}
    /// Emit a Vanilla `GameEvent` at block `pos` with affected `state` (no-op in pure unit tests).
    fn game_event(&mut self, _event: crate::game::blocks::sculk::GameEvent, _pos: BlockPos, _state: u16) {}
    /// `TestBlock.ownSignal` (15 when START mode & powered, else 0).
    fn test_block_signal(&self, _pos: BlockPos) -> u8 {
        0
    }
    /// `TestBlock.neighborChanged` (non-START mode rising/falling edge).
    fn test_block_neighbor_changed(&mut self, _pos: BlockPos, _has_signal: bool) {}
    /// `TestBlock.tick` (`TestBlockEntity.reset`).
    fn test_block_tick(&mut self, _pos: BlockPos) -> bool {
        false
    }
    /// Whether any `AbstractArrow` intersects the block at `pos` (`ButtonBlock.checkPressed`).
    fn has_arrow_in(&self, _pos: BlockPos) -> bool {
        false
    }
    /// Custom note block sound from a `SkullBlockEntity` above `pos` (`NoteBlock.getCustomSoundId`).
    fn note_block_sound(&self, _pos: BlockPos) -> Option<String> {
        None
    }
    /// Awards a custom player statistic to the acting player, if any (`Player.awardStat`).
    fn award_custom_stat(&mut self, _stat: u32) {}
    /// Comparator reading of a single `ItemFrame` at `p` facing `dir` (`ComparatorBlock.getItemFrame`).
    fn item_frame_signal(&self, _p: BlockPos, _dir: u8) -> Option<u8> {
        None
    }
    /// Uniform in [0, 1).
    fn rand(&mut self) -> f32;
    /// `DispenserBlock.dispenseFrom` (the default: an empty dispenser clicks).
    fn dispense(&mut self, p: BlockPos, _st: u16) {
        self.level_event(1001, p, 0);
    }
    /// `CrafterBlock.setBlockEntityTriggered`.
    fn crafter_set_triggered(&mut self, _p: BlockPos, _triggered: bool) {}
    /// Custom block hooks (command blocks...). Return true when handled.
    fn hook_neighbor(&mut self, _rs: &mut Rs, _p: BlockPos, _st: u16) -> bool {
        false
    }
    fn hook_tick(&mut self, _rs: &mut Rs, _p: BlockPos, _st: u16) -> bool {
        false
    }
    fn has_hooks(&self, _block: u16) -> bool {
        false
    }
    /// Block light at a position (`getBrightness(LightLayer.BLOCK, pos)`).
    fn block_light(&self, _p: BlockPos) -> u8 {
        0
    }
    /// `Level.skyDarken`: how much the sky light is dimmed now (time, weather).
    fn sky_darken(&self) -> u8 {
        if !self.dim().has_skylight() {
            return 0;
        }
        let rain = if self.raining() { 1.0 } else { 0.0 };
        let thunder = if self.thundering() { 1.0 } else { 0.0 };
        crate::game::blocks::sky_darken(self.day_time(), rain, thunder)
    }
    fn raining(&self) -> bool {
        false
    }
    fn thundering(&self) -> bool {
        false
    }
    /// Synced biome registry id at a position.
    fn biome(&self, _p: BlockPos) -> u8 {
        0
    }

    fn bone_meal_biome(&self, p: BlockPos) -> u8 {
        self.biome(p)
    }
    /// `Biome.getTemperature(pos, seaLevel)` of a synced biome id at a position.
    fn temperature(&self, _biome: u8, _p: BlockPos) -> f32 {
        0.8
    }
    /// `Biome.hasPrecipitation` of a synced biome id.
    fn has_precipitation(&self, _biome: u8) -> bool {
        true
    }
    /// Highest Y+1 of a motion-blocking block in the column (`MOTION_BLOCKING` heightmap).
    fn height_motion_blocking(&self, _x: i32, _z: i32) -> i32 {
        rine_world::MIN_Y
    }
    /// Highest Y+1 of a non-air block in the column (`WORLD_SURFACE` heightmap).
    fn height_world_surface(&self, x: i32, z: i32) -> i32 {
        for y in (rine_world::MIN_Y..=rine_world::MAX_Y).rev() {
            if !rine_data::get().blocks.is_air(self.get(BlockPos::new(x, y, z))) {
                return y + 1;
            }
        }
        rine_world::MIN_Y
    }
    /// Game rules; None in tests (callers use vanilla defaults).
    fn rules(&self) -> Option<&crate::game::cmd::rules::GameRules> {
        None
    }
    /// `Block.popResource`: drop an item stack at the block.
    fn pop_resource(&mut self, _p: BlockPos, _item: u32, _count: i32) {}
    /// Escape hatch to the whole game for behaviour the trait does not cover.
    fn game(&mut self) -> Option<&mut crate::game::Game> {
        None
    }
    /// Dimension this level view belongs to.
    fn dim(&self) -> rine_world::DimensionId {
        rine_world::DimensionId::Overworld
    }
    /// Player slot acting on this level, if any.
    fn actor_slot(&self) -> Option<usize> {
        None
    }
    /// Schedule a water fluid tick at `pos` (`SimpleWaterloggedBlock.updateShape`).
    fn schedule_water_tick(&mut self, _p: BlockPos) {}
    /// `CommandBlockEntity.getSuccessCount()` clamped to `0..=15` (`CommandBlock.getAnalogOutputSignal`).
    fn command_block_signal(&self, _p: BlockPos) -> u8 {
        0
    }
    /// Persist `ComparatorBlockEntity.OutputSignal` into chunk BE NBT.
    fn save_comparator_output(&mut self, _p: BlockPos, _output: u8) {}
    /// Persist or clear `PistonMovingBlockEntity` (`minecraft:piston`) in chunk BE NBT.
    fn save_moving_piston(&mut self, _p: BlockPos, _moving: Option<Moving>) {}
    /// `PistonMovingBlockEntity.moveCollidedEntities` + `moveStuckEntities`.
    #[allow(clippy::too_many_arguments)]
    fn piston_push_entities(
        &mut self,
        _pos: BlockPos,
        _moved_state: u16,
        _dir: u8,
        _extending: bool,
        _old_progress: f32,
        _new_progress: f32,
    ) {
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Tick {
    pub due: u64,
    pub prio: i8,
    pub sub: u64,
    pub pos: BlockPos,
    pub block: u16,
}

impl Ord for Tick {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        (self.due, self.prio, self.sub).cmp(&(o.due, o.prio, o.sub))
    }
}

impl PartialOrd for Tick {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}

/// One entry of the collecting neighbor updater.
#[derive(Clone, Copy, Debug)]
pub(super) enum Upd {
    Shape {
        dir: u8,
        nstate: u16,
        pos: BlockPos,
        npos: BlockPos,
        flags: u32,
        limit: i32,
    },
    Simple {
        pos: BlockPos,
        block: u16,
        orient: Option<super::experimental::Orientation>,
    },
    Full {
        pos: BlockPos,
        state: u16,
        block: u16,
        piston: bool,
    },
    /// `skip` 6 = none.
    Multi {
        src: BlockPos,
        block: u16,
        skip: u8,
        idx: u8,
    },
}

/// `PistonMovingBlockEntity`.
#[derive(Clone, Copy, Debug)]
pub struct Moving {
    pub state: u16,
    pub dir: u8,
    pub extending: bool,
    pub source: bool,
    pub progress: f32,
    pub progress_o: f32,
    pub last_ticked: u64,
    /// Identity, so a replaced block entity is not ticked twice.
    pub uid: u64,
}

/// Engine state: scheduled ticks, block events, updater stack and the block
/// entity data the redstone blocks keep.
pub struct Rs {
    heap: BinaryHeap<Reverse<Tick>>,
    pending: AHashSet<(BlockPos, u16)>,
    run: VecDeque<Tick>,
    run_set: AHashSet<(BlockPos, u16)>,
    sub: u64,
    stack: Vec<Upd>,
    added: Vec<Upd>,
    count: usize,
    /// `RedstoneWireBlock.shouldSignal`.
    pub wire_signals: bool,
    pub block_events: VecDeque<(BlockPos, u16, u8, u8)>,
    bev_set: AHashSet<(BlockPos, u16, u8, u8)>,
    /// `ComparatorBlockEntity.output`.
    pub comparators: AHashMap<BlockPos, u8>,
    pub moving: AHashMap<BlockPos, Moving>,
    /// Block entity ticker order of moving pistons.
    pub movers: Vec<(BlockPos, u64)>,
    pub movers_keep: Vec<(BlockPos, u64)>,
    pub next_uid: u64,
    pub daylight: AHashSet<BlockPos>,
    /// `Level.redstoneUpdateInfos` (torch burnout).
    torch_toggles: VecDeque<(BlockPos, u64)>,
    /// Inside the block tick loop (`ServerLevel.isHandlingTick`).
    pub handling_tick: bool,
    /// Scratch buffers reused by the piston code.
    pub scratch: Scratch,
    /// Random source for block behaviour in scheduled ticks (`level.random`).
    pub rng: crate::game::blocks::Rng,
    /// Due ticks in unloaded chunks, by chunk; they run when it loads again
    /// (vanilla keeps them in the chunk's tick container).
    parked: AHashMap<(i32, i32), Vec<Tick>>,
    /// Vanilla `FeatureFlags.REDSTONE_EXPERIMENTS` toggle (default `false` in 26.3).
    pub experimental_redstone: bool,
    /// Vanilla `DedicatedServerProperties.maxChainedNeighborUpdates` (`-1` = unlimited, default `1_000_000`).
    pub max_chained: i32,
    /// Incoming orientation for the active experimental wire neighbor update.
    wire_orient: Option<super::experimental::Orientation>,
    /// Reusable buffers for `ExperimentalRedstoneWireEvaluator`.
    experimental_eval: super::experimental::ExperimentalWireEvaluator,
}

impl Default for Rs {
    fn default() -> Self {
        Self {
            heap: BinaryHeap::new(),
            pending: AHashSet::new(),
            run: VecDeque::new(),
            run_set: AHashSet::new(),
            sub: 0,
            stack: Vec::new(),
            added: Vec::new(),
            count: 0,
            wire_signals: true,
            block_events: VecDeque::new(),
            bev_set: AHashSet::new(),
            comparators: AHashMap::new(),
            moving: AHashMap::new(),
            movers: Vec::new(),
            movers_keep: Vec::new(),
            next_uid: 0,
            daylight: AHashSet::new(),
            torch_toggles: VecDeque::new(),
            handling_tick: false,
            scratch: Default::default(),
            rng: Default::default(),
            parked: AHashMap::new(),
            experimental_redstone: false,
            max_chained: MAX_CHAINED as i32,
            wire_orient: None,
            experimental_eval: Default::default(),
        }
    }
}

impl Rs {
    pub fn scheduled_count(&self) -> usize {
        self.pending.len()
    }

    /// Schedule a tick due at game time `due` (no loaded check).
    pub fn schedule_at(&mut self, pos: BlockPos, blk: u16, due: u64, pr: i8) {
        if !self.pending.insert((pos, blk)) {
            return;
        }
        self.heap.push(Reverse(Tick { due, prio: pr, sub: self.sub, pos, block: blk }));
        self.sub += 1;
    }

    /// Snapshot pending and parked block ticks belonging to chunk `(cx, cz)` for Anvil persistence.
    pub fn snapshot_chunk_ticks(&self, cx: i32, cz: i32, now: u64) -> Vec<rine_world::chunk::SavedTick> {
        let blocks = &rine_data::get().blocks.blocks;
        let mut out = Vec::new();
        let mut push_tick = |t: &Tick| {
            let Some(bi) = blocks.get(t.block as usize) else { return };
            out.push(rine_world::chunk::SavedTick {
                id: bi.name.clone(),
                x: t.pos.x,
                y: t.pos.y,
                z: t.pos.z,
                delay: (t.due as i64 - now as i64).max(0) as i32,
                priority: t.prio as i32,
            });
        };
        for Reverse(t) in &self.heap {
            if (t.pos.x >> 4) == cx && (t.pos.z >> 4) == cz {
                push_tick(t);
            }
        }
        if let Some(list) = self.parked.get(&(cx, cz)) {
            for t in list {
                push_tick(t);
            }
        }
        out
    }

    /// Remove all pending and parked block ticks belonging to chunk `(cx, cz)`.
    pub fn clear_chunk_ticks(&mut self, cx: i32, cz: i32) {
        self.parked.remove(&(cx, cz));
        let before = self.pending.len();
        self.pending.retain(|(p, _)| (p.x >> 4) != cx || (p.z >> 4) != cz);
        if self.pending.len() != before {
            self.heap.retain(|Reverse(t)| (t.pos.x >> 4) != cx || (t.pos.z >> 4) != cz);
        }
    }

    /// A chunk loaded: its overdue ticks run in the next tick pass, in the
    /// order they were scheduled.
    pub fn chunk_loaded(&mut self, cx: i32, cz: i32, now: u64) {
        let Some(list) = self.parked.remove(&(cx, cz)) else { return };
        for t in list {
            self.heap.push(Reverse(Tick { due: now, sub: self.sub, ..t }));
            self.sub += 1;
        }
    }

    /// A chunk is about to unload: persist moving pistons (`minecraft:piston`)
    /// and comparator `OutputSignal` into chunk BE NBT, then drop runtime entries.
    pub fn chunk_unloaded(&mut self, cx: i32, cz: i32, chunk: &mut rine_world::Chunk) {
        let inside = |p: &BlockPos| p.x >> 4 == cx && p.z >> 4 == cz;
        if self.moving.keys().any(inside) {
            let done: Vec<(BlockPos, Moving)> = self.moving.iter().filter(|(p, _)| inside(p)).map(|(p, m)| (*p, *m)).collect();
            for (p, m) in done {
                self.moving.remove(&p);
                if kind(chunk.get(p.x & 15, p.y, p.z & 15)) == K::MovingPiston {
                    write_moving_be(chunk, p, Some(m));
                }
            }
            self.movers.retain(|(p, _)| !inside(p));
        }
        for (&p, &out) in &self.comparators {
            if inside(&p) {
                let st = chunk.get(p.x & 15, p.y, p.z & 15);
                if kind(st) == K::Comparator {
                    if let Some(tid) = crate::game::blockent::type_of_block(block(st) as u32) {
                        let mut tag = crate::game::blockent::find(chunk, p)
                            .and_then(|be| be.nbt.clone())
                            .unwrap_or_else(rine_protocol::nbt::Tag::compound);
                        crate::game::blockent::put(&mut tag, "OutputSignal", rine_protocol::nbt::Tag::Int(i32::from(out)));
                        crate::game::blockent::upsert_be(chunk, p, tid, Some(tag));
                    }
                }
            }
        }
        self.comparators.retain(|p, _| !inside(p));
        self.daylight.retain(|p| !inside(p));
    }

    /// Move ticks and block events queued on a temporary state into this one,
    /// keeping their relative order.
    pub fn absorb(&mut self, mut other: Rs) {
        if other.heap.is_empty() && other.block_events.is_empty() {
            return;
        }
        let mut ticks: Vec<Tick> = other.heap.drain().map(|Reverse(t)| t).collect();
        ticks.sort_by_key(|t| t.sub);
        for t in ticks {
            self.schedule_at(t.pos, t.block, t.due, t.prio);
        }
        for e in other.block_events.drain(..) {
            if self.bev_set.insert(e) {
                self.block_events.push_back(e);
            }
        }
    }
}

// ------------------------------------------------------------------ helpers

#[inline]
pub fn rel(p: BlockPos, d: u8) -> BlockPos {
    p.relative(d)
}

#[inline]
pub fn rel_n(p: BlockPos, d: u8, n: i32) -> BlockPos {
    let (x, y, z) = step(d);
    p.offset(x * n, y * n, z * n)
}

/// `Vec3i.hashCode` followed by `HashMap.hash`.
#[inline]
fn java_hash(p: BlockPos) -> u32 {
    let h = (p.y.wrapping_add(p.z.wrapping_mul(31))).wrapping_mul(31).wrapping_add(p.x) as u32;
    h ^ (h >> 16)
}

/// Iteration order of a `java.util.HashSet`/`HashMap` of distinct positions
/// inserted in `order`, with table size `cap` (power of two).
pub fn java_hash_order(order: &mut [BlockPos], cap: usize) {
    let mask = (cap - 1) as u32;
    if order.len() <= 16 {
        let n = order.len();
        let mut keyed = [(0u32, BlockPos::new(0, 0, 0)); 16];
        for i in 0..n {
            keyed[i] = (java_hash(order[i]) & mask, order[i]);
        }
        // stable: equal buckets keep insertion order (linked bins)
        keyed[..n].sort_by_key(|&(b, _)| b);
        for i in 0..n {
            order[i] = keyed[i].1;
        }
        return;
    }
    order.sort_by_key(|p| java_hash(*p) & mask);
}

/// Java `HashMap` table size after inserting `n` entries.
pub fn java_table_size(n: usize) -> usize {
    let mut cap = 16;
    while n > cap * 3 / 4 {
        cap *= 2;
    }
    cap
}

/// State left behind when a block is removed: water for waterlogged blocks.
pub fn fluid_legacy(st: u16) -> u16 {
    let ids = &t().ids;
    if has(st, P::Waterlogged) && on(st, P::Waterlogged) {
        ids.water_state
    } else if block(st) == ids.water {
        st
    } else {
        ids.air_state
    }
}

#[inline]
pub(super) fn is_diode(st: u16) -> bool {
    matches!(kind(st), K::Repeater | K::Comparator)
}

#[inline]
pub(super) fn is_rail(st: u16) -> bool {
    matches!(kind(st), K::Rail | K::PoweredRail | K::ActivatorRail | K::DetectorRail)
}

/// `FaceAttachedHorizontalDirectionalBlock.getConnectedDirection`.
pub fn connected_dir(st: u16) -> u8 {
    match get(st, P::Face) {
        FACE_CEILING => DOWN,
        FACE_FLOOR => UP,
        _ => get(st, P::Facing),
    }
}

// ------------------------------------------------------------------ ticks

pub fn schedule<L: Lvl>(rs: &mut Rs, l: &L, pos: BlockPos, blk: u16, delay: u32, pr: i8) {
    if !l.loaded(pos) {
        return;
    }
    if !rs.pending.insert((pos, blk)) {
        return;
    }
    let t = Tick { due: l.time() + delay as u64, prio: pr, sub: rs.sub, pos, block: blk };
    rs.sub += 1;
    rs.heap.push(Reverse(t));
}

pub fn has_scheduled(rs: &Rs, pos: BlockPos, blk: u16) -> bool {
    rs.pending.contains(&(pos, blk))
}

pub fn will_tick_this_tick(rs: &Rs, pos: BlockPos, blk: u16) -> bool {
    rs.run_set.contains(&(pos, blk))
}



/// Drains all block ticks due at `now` in vanilla `LevelTicks.tick` order,
/// parking ticks in non-ticking chunks and invoking `on_tick` for each due block.
#[inline]
pub(super) fn drain_due_ticks<C>(
    rs: &mut Rs,
    ctx: &mut C,
    now: u64,
    is_ticking: impl Fn(&C, BlockPos) -> bool,
    get_state: impl Fn(&C, BlockPos) -> u16,
    mut on_tick: impl FnMut(&mut Rs, &mut C, u16, BlockPos),
) {
    if !rs.parked.is_empty() {
        let ready: Vec<(i32, i32)> = rs
            .parked
            .keys()
            .copied()
            .filter(|&(cx, cz)| is_ticking(ctx, BlockPos::new(cx * 16, 0, cz * 16)))
            .collect();
        for key in ready {
            if let Some(v) = rs.parked.remove(&key) {
                for t in v {
                    rs.heap.push(Reverse(t));
                }
            }
        }
    }
    while rs.run.len() < MAX_TICKS {
        match rs.heap.peek() {
            Some(Reverse(t)) if t.due <= now => {}
            _ => break,
        }
        let Some(Reverse(t)) = rs.heap.pop() else { break };
        if !is_ticking(ctx, t.pos) {
            rs.parked.entry((t.pos.x >> 4, t.pos.z >> 4)).or_default().push(t);
            continue;
        }
        rs.pending.remove(&(t.pos, t.block));
        rs.run_set.insert((t.pos, t.block));
        rs.run.push_back(t);
    }
    rs.handling_tick = true;
    while let Some(t) = rs.run.pop_front() {
        rs.run_set.remove(&(t.pos, t.block));
        if !is_ticking(ctx, t.pos) {
            continue;
        }
        let st = get_state(ctx, t.pos);
        if block(st) == t.block {
            on_tick(rs, ctx, st, t.pos);
        }
    }
    rs.handling_tick = false;
    rs.run_set.clear();
}

/// Runs `CollectingNeighborUpdater` with exact vanilla LIFO + chained-update cap semantics.
#[inline]
pub(super) fn enqueue_and_run_upd<C>(
    rs: &mut Rs,
    ctx: &mut C,
    u: Upd,
    get_state: impl Fn(&C, BlockPos) -> u16,
    mut on_neighbor: impl FnMut(&mut Rs, &mut C, u16, BlockPos, u16, bool),
    mut on_shape: impl FnMut(&mut Rs, &mut C, u8, BlockPos, BlockPos, u16, u32, i32),
) {
    let running = rs.count > 0;
    let limit = rs.max_chained;
    let too_many = limit >= 0 && rs.count >= limit as usize;
    rs.count += 1;
    if !too_many {
        if running {
            rs.added.push(u);
        } else {
            rs.stack.push(u);
        }
    } else if limit >= 0 && rs.count - 1 == limit as usize {
        tracing::error!("Too many chained neighbor updates. Skipping the rest.");
    }
    if running {
        return;
    }
    while !rs.stack.is_empty() || !rs.added.is_empty() {
        while let Some(u) = rs.added.pop() {
            rs.stack.push(u);
        }
        loop {
            if !rs.added.is_empty() {
                break;
            }
            let Some(&top) = rs.stack.last() else {
                rs.stack.pop();
                break;
            };
            let more = match top {
                Upd::Multi { src, block: b, skip, idx } => {
                    let d = UPDATE_ORDER[idx as usize];
                    let mut next = idx + 1;
                    if (next as usize) < 6 && UPDATE_ORDER[next as usize] == skip {
                        next += 1;
                    }
                    if let Some(Upd::Multi { idx: i, .. }) = rs.stack.last_mut() {
                        *i = next;
                    }
                    let np = rel(src, d);
                    let st = get_state(ctx, np);
                    on_neighbor(rs, ctx, st, np, b, false);
                    (next as usize) < 6
                }
                Upd::Simple { pos, block: b, orient } => {
                    let st = get_state(ctx, pos);
                    let prev_orient = std::mem::replace(&mut rs.wire_orient, orient);
                    on_neighbor(rs, ctx, st, pos, b, false);
                    rs.wire_orient = prev_orient;
                    false
                }
                Upd::Full { pos, state, block: b, piston } => {
                    on_neighbor(rs, ctx, state, pos, b, piston);
                    false
                }
                Upd::Shape { dir, nstate, pos, npos, flags, limit } => {
                    on_shape(rs, ctx, dir, pos, npos, nstate, flags, limit);
                    false
                }
            };
            if !more {
                rs.stack.pop();
                break;
            }
        }
    }
    rs.count = 0;
}

#[inline]
pub(super) fn pop_block_event(rs: &mut Rs) -> Option<(BlockPos, u16, u8, u8)> {
    let e = rs.block_events.pop_front()?;
    rs.bev_set.remove(&e);
    Some(e)
}

#[inline]
pub(super) fn push_block_event(rs: &mut Rs, e: (BlockPos, u16, u8, u8)) {
    if rs.bev_set.insert(e) {
        rs.block_events.push_back(e);
    }
}

#[inline]
pub(super) fn prune_torch_toggles(rs: &mut Rs, now: u64) {
    while let Some(&(_, when)) = rs.torch_toggles.front() {
        if now - when > 60 {
            rs.torch_toggles.pop_front();
        } else {
            break;
        }
    }
}

#[inline]
pub(super) fn torch_toggled_too_often(rs: &mut Rs, pos: BlockPos, now: u64, add: bool) -> bool {
    if add {
        rs.torch_toggles.push_back((pos, now));
    }
    rs.torch_toggles.iter().filter(|(p, _)| *p == pos).take(8).count() >= 8
}

#[inline]
pub(super) fn wire_orient(rs: &Rs) -> Option<super::experimental::Orientation> {
    rs.wire_orient
}

#[inline]
pub(super) fn take_experimental_eval(rs: &mut Rs) -> super::experimental::ExperimentalWireEvaluator {
    std::mem::take(&mut rs.experimental_eval)
}

#[inline]
pub(super) fn put_experimental_eval(rs: &mut Rs, eval: super::experimental::ExperimentalWireEvaluator) {
    rs.experimental_eval = eval;
}

pub fn queue_block_event(rs: &mut Rs, pos: BlockPos, blk: u16, a: u8, b: u8) {
    push_block_event(rs, (pos, blk, a, b));
}

pub fn drop_resources<L: Lvl>(l: &mut L, st: u16, pos: BlockPos) {
    l.drop_block(pos, st);
}


/// Vanilla `DetectorRailBlock.getSearchBB`.
#[inline]
pub fn detector_search_bb(pos: BlockPos) -> ([f64; 3], [f64; 3]) {
    (
        [pos.x as f64 + 0.2, pos.y as f64, pos.z as f64 + 0.2],
        [pos.x as f64 + 0.8, pos.y as f64 + 0.8, pos.z as f64 + 0.8],
    )
}

/// Cached `minecraft:block_entity_type` registry id for `minecraft:piston`.
#[inline]
pub fn piston_be_type_id() -> Option<u32> {
    static ID: OnceLock<Option<u32>> = OnceLock::new();
    *ID.get_or_init(|| rine_data::get().registries.find("minecraft:block_entity_type").and_then(|r| r.id("minecraft:piston")))
}

fn state_to_vanilla_nbt(state: u16) -> Tag {
    let b = &rine_data::get().blocks;
    let info = b.block_of(state);
    let name = if info.name.contains(':') { info.name.clone() } else { format!("minecraft:{}", info.name) };
    if info.props.is_empty() {
        return Tag::compound().with("Name", Tag::String(name));
    }
    let rel = state as u32 - info.min_state;
    let props = info
        .props
        .iter()
        .map(|p| {
            let i = (rel / p.stride.max(1)) as usize % p.values.len().max(1);
            (p.name.clone(), Tag::String(p.values.get(i).cloned().unwrap_or_default()))
        })
        .collect();
    Tag::compound().with("Name", Tag::String(name)).with("Properties", Tag::Compound(props))
}

fn state_from_vanilla_nbt(tag: &Tag) -> Option<u16> {
    if let Some(st) = crate::game::entity_data::block_state_from_tag(tag) {
        return Some(st);
    }
    let name = tag.get_str("Name")?;
    let b = &rine_data::get().blocks;
    let info = b.block(name.strip_prefix("minecraft:").unwrap_or(name))?;
    let mut state = info.default_state;
    if let Some(props) = tag.get_compound("Properties") {
        for (k, v) in props.entries() {
            let Some(p) = info.props.iter().find(|p| p.name == *k) else { continue };
            let Some(want) = v.as_str().and_then(|v| p.values.iter().position(|x| x == v)) else { continue };
            let cur = ((state - info.min_state) / p.stride.max(1)) as usize % p.values.len().max(1);
            state = state - cur as u32 * p.stride + want as u32 * p.stride;
        }
    }
    Some(state as u16)
}

/// `PistonMovingBlockEntity.saveAdditional`: encodes `blockState`, `facing`, `progress`, `extending`, `source`.
pub fn moving_to_nbt(m: Moving) -> Tag {
    Tag::compound()
        .with("blockState", state_to_vanilla_nbt(m.state))
        .with("facing", Tag::Int(i32::from(m.dir)))
        .with("progress", Tag::Float(m.progress_o))
        .with("extending", Tag::Byte(i8::from(m.extending)))
        .with("source", Tag::Byte(i8::from(m.source)))
}

/// `PistonMovingBlockEntity.loadAdditional`: decodes a persisted moving piston block entity.
pub fn moving_from_nbt(tag: &Tag, uid: u64) -> Option<Moving> {
    let state = tag.get("blockState").and_then(state_from_vanilla_nbt).unwrap_or(t().ids.air_state);
    let dir = match tag.get("facing") {
        Some(Tag::Int(v)) => (*v).clamp(0, 5) as u8,
        Some(Tag::Byte(v)) => (*v).clamp(0, 5) as u8,
        _ => DOWN,
    };
    let progress = match tag.get("progress") {
        Some(Tag::Float(v)) if v.is_finite() => v.clamp(0.0, 1.0),
        Some(Tag::Double(v)) if v.is_finite() => (*v as f32).clamp(0.0, 1.0),
        _ => 0.0,
    };
    let extending = matches!(tag.get("extending"), Some(Tag::Byte(v)) if *v != 0);
    let source = matches!(tag.get("source"), Some(Tag::Byte(v)) if *v != 0);
    Some(Moving { state, dir, extending, source, progress, progress_o: progress, last_ticked: 0, uid })
}

/// Upserts or removes the `minecraft:piston` block entity NBT in `chunk` for `pos`.
pub fn write_moving_be(chunk: &mut rine_world::Chunk, pos: BlockPos, moving: Option<Moving>) {
    match moving {
        Some(m) => {
            if let Some(tid) = piston_be_type_id() {
                crate::game::blockent::upsert_be(chunk, pos, tid, Some(moving_to_nbt(m)));
            }
        }
        None => {
            let (lx, lz) = ((pos.x & 15) as u8, (pos.z & 15) as u8);
            let before = chunk.block_entities.len();
            if let Some(tid) = piston_be_type_id() {
                chunk.block_entities.retain(|b| !(b.x == lx && b.z == lz && b.y as i32 == pos.y && b.type_id == tid));
                if chunk.block_entities.len() != before {
                    chunk.dirty = true;
                }
            }
        }
    }
}


// ------------------------------------------------------------------ signals

/// `SignalGetter.getSignal`: `dir` points from the asking block to `pos`.
pub fn signal<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos, dir: u8) -> u8 {
    let st = l.get(pos);
    let s = block_signal(rs, l, st, pos, dir);
    if conductor(st) {
        s.max(direct_signal_to(rs, l, pos))
    } else {
        s
    }
}

pub fn has_signal<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos, dir: u8) -> bool {
    signal(rs, l, pos, dir) > 0
}

/// `getDirectSignalTo`.
pub fn direct_signal_to<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos) -> u8 {
    let mut r = 0;
    for d in ALL {
        r = r.max(direct_signal(rs, l, rel(pos, d), d));
        if r >= 15 {
            return r;
        }
    }
    r
}

pub fn direct_signal<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos, dir: u8) -> u8 {
    let st = l.get(pos);
    block_direct_signal(rs, l, st, pos, dir)
}

/// `hasNeighborSignal`.
pub fn has_neighbor_signal<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos) -> bool {
    ALL.iter().any(|&d| signal(rs, l, rel(pos, d), d) > 0)
}

/// `getBestNeighborSignal`.
pub fn best_neighbor_signal<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos) -> u8 {
    let mut best = 0;
    for d in ALL {
        let s = signal(rs, l, rel(pos, d), d);
        if s >= 15 {
            return 15;
        }
        best = best.max(s);
    }
    best
}

/// `getControlInputSignal`.
pub(super) fn control_input<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos, dir: u8, only_diodes: bool) -> u8 {
    let st = l.get(pos);
    let ids = &t().ids;
    if only_diodes {
        if is_diode(st) {
            direct_signal(rs, l, pos, dir)
        } else {
            0
        }
    } else if block(st) == ids.redstone_block {
        15
    } else if block(st) == ids.wire {
        get(st, P::Power)
    } else if is_signal_source(rs, st) {
        direct_signal(rs, l, pos, dir)
    } else {
        0
    }
}

pub fn is_signal_source(rs: &Rs, st: u16) -> bool {
    match kind(st) {
        K::Wire => rs.wire_signals,
        K::Lever
        | K::Button(_)
        | K::Plate { .. }
        | K::Weighted(_)
        | K::Torch
        | K::WallTorch
        | K::Repeater
        | K::Comparator
        | K::Observer
        | K::RedstoneBlock
        | K::Daylight
        | K::Target
        | K::Lectern
        | K::Jukebox
        | K::TrappedChest
        | K::TripwireHook
        | K::DetectorRail
        | K::LightningRod
        | K::SculkSensor { .. } => true,
        _ => false,
    }
}
/// `Block.defaultBlockState().isSignalSource()` by block id.
#[inline]
pub fn is_block_signal_source(rs: &Rs, blk: u16) -> bool {
    match block_kind(blk) {
        K::Wire => rs.wire_signals,
        K::Lever
        | K::Button(_)
        | K::Plate { .. }
        | K::Weighted(_)
        | K::Torch
        | K::WallTorch
        | K::Repeater
        | K::Comparator
        | K::Observer
        | K::RedstoneBlock
        | K::Daylight
        | K::Target
        | K::Lectern
        | K::Jukebox
        | K::TrappedChest
        | K::TripwireHook
        | K::DetectorRail
        | K::LightningRod
        | K::SculkSensor { .. } => true,
        _ => false,
    }
}

pub(super) fn plate_signal(st: u16) -> u8 {
    match kind(st) {
        K::Weighted(_) => get(st, P::Power),
        _ => {
            if on(st, P::Powered) {
                15
            } else {
                0
            }
        }
    }
}

pub(super) fn comparator_out(rs: &Rs, pos: BlockPos) -> u8 {
    rs.comparators.get(&pos).copied().unwrap_or(0)
}

/// `BlockState.getSignal`.
pub fn block_signal<L: Lvl>(rs: &Rs, l: &L, st: u16, pos: BlockPos, dir: u8) -> u8 {
    let pw = |b: bool| if b { 15 } else { 0 };
    match kind(st) {
        K::Wire => {
            if !rs.wire_signals || dir == DOWN {
                return 0;
            }
            let p = get(st, P::Power);
            if p == 0 {
                0
            } else if dir == UP {
                p
            } else {
                let c = wire_connection_state(rs, l, st, pos);
                if get(c, side_prop(opposite(dir))) != SIDE_NONE {
                    p
                } else {
                    0
                }
            }
        }
        K::Lever | K::Button(_) | K::Lectern | K::TripwireHook | K::DetectorRail | K::LightningRod => pw(on(st, P::Powered)),
        K::TestBlock => l.test_block_signal(pos),
        K::Plate { .. } | K::Weighted(_) => plate_signal(st),
        K::Torch => pw(on(st, P::Lit) && dir != UP),
        K::WallTorch => pw(on(st, P::Lit) && get(st, P::Facing) != dir),
        K::Repeater | K::Observer => pw(on(st, P::Powered) && get(st, P::Facing) == dir),
        K::Comparator => {
            if on(st, P::Powered) && get(st, P::Facing) == dir {
                comparator_out(rs, pos)
            } else {
                0
            }
        }
        K::RedstoneBlock => 15,
        K::Daylight | K::Target => get(st, P::Power),
        K::TrappedChest => l.chest_viewers(pos).min(15),
        K::Jukebox => pw(l.jukebox_playing(pos)),
        K::SculkSensor { calibrated } => {
            if calibrated && dir == get(st, P::Facing) {
                0
            } else {
                get(st, P::Power)
            }
        }
        _ => 0,
    }
}

/// `BlockState.getDirectSignal`.
pub fn block_direct_signal<L: Lvl>(rs: &Rs, l: &L, st: u16, pos: BlockPos, dir: u8) -> u8 {
    let pw = |b: bool| if b { 15 } else { 0 };
    match kind(st) {
        K::Wire => {
            if rs.wire_signals {
                block_signal(rs, l, st, pos, dir)
            } else {
                0
            }
        }
        K::Lever | K::Button(_) => pw(on(st, P::Powered) && connected_dir(st) == dir),
        K::Plate { .. } | K::Weighted(_) => {
            if dir == UP {
                plate_signal(st)
            } else {
                0
            }
        }
        K::Torch | K::WallTorch => {
            if dir == DOWN {
                block_signal(rs, l, st, pos, dir)
            } else {
                0
            }
        }
        K::Repeater | K::Comparator | K::Observer => block_signal(rs, l, st, pos, dir),
        K::Lectern | K::DetectorRail => pw(dir == UP && on(st, P::Powered)),
        K::TrappedChest => {
            if dir == UP {
                l.chest_viewers(pos).min(15)
            } else {
                0
            }
        }
        K::TripwireHook | K::LightningRod => pw(on(st, P::Powered) && get(st, P::Facing) == dir),
        K::SculkSensor { .. } => {
            if dir == UP {
                block_signal(rs, l, st, pos, dir)
            } else {
                0
            }
        }
        _ => 0,
    }
}

/// `shouldRedstoneWireConnectTo`; `dir` None for the up/down checks.
pub(super) fn should_connect(rs: &Rs, st: u16, dir: Option<u8>) -> bool {
    match kind(st) {
        K::Wire => true,
        K::Repeater => dir.is_some_and(|d| axis(get(st, P::Facing)) == axis(d)),
        K::Observer => dir == Some(get(st, P::Facing)),
        _ => is_signal_source(rs, st) && dir.is_some(),
    }
}

static ANALOG_TABLE: OnceLock<Vec<u8>> = OnceLock::new();
static INSTRUMENT_TABLE: OnceLock<Vec<&'static str>> = OnceLock::new();

fn analog_table() -> &'static [u8] {
    ANALOG_TABLE.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let num = |st: u16, p: &str| b.get_prop(st, p).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
        (0..b.states.len())
            .map(|s| {
                let st = s as u16;
                let n = block_name(st);
                match n {
                    "water_cauldron" | "powder_snow_cauldron" => num(st, "level") as u8,
                    "lava_cauldron" => 3,
                    "cauldron" => 0,
                    "composter" => num(st, "level") as u8,
                    "cake" => ((7 - num(st, "bites")) * 2) as u8,
                    "end_portal_frame" => {
                        if b.get_prop(st, "eye") == Some("true") {
                            15
                        } else {
                            0
                        }
                    }
                    "respawn_anchor" => ((num(st, "charges") as f32 / 4.0) * 15.0).floor() as u8,
                    "beehive" | "bee_nest" => num(st, "honey_level") as u8,
                    "detector_rail" => 0xFD,
                    "sculk_sensor" | "calibrated_sculk_sensor" => 0xFC,
                    "decorated_pot" => 0xFA,
                    "creaking_heart" => 0xF9,
                    "command_block" | "chain_command_block" | "repeating_command_block" => 0xF8,
                    _ if n.ends_with("_shelf") => 0xFB,
                    _ if n.ends_with("copper_golem_statue") => match b.get_prop(st, "copper_golem_pose") {
                        Some("standing") => 1,
                        Some("sitting") => 2,
                        Some("running") => 3,
                        Some("star") => 4,
                        _ => 1,
                    },
                    _ if n.ends_with("copper_bulb") => 0xFE,
                    _ => 0xFF,
                }
            })
            .collect()
    })
}

pub(super) fn instrument_table() -> &'static [&'static str] {
    INSTRUMENT_TABLE.get_or_init(|| {
        let b = &rine_data::get().blocks;
        (0..b.states.len())
            .map(|s| b.get_prop(s as u16, "instrument").unwrap_or("harp"))
            .collect()
    })
}

/// `getAnalogOutputSignal` (default directionless entry point for tests/callers).
pub fn analog_output<L: Lvl>(l: &L, st: u16, pos: BlockPos) -> u8 {
    analog_output_dir(l, st, pos, opposite(get(st, P::Facing)))
}

#[inline]
pub(super) fn has_analog_output(st: u16) -> bool {
    has_analog(st) || analog_table().get(st as usize).copied() == Some(0xF8)
}

/// `BlockState.getAnalogOutputSignal(level, pos, direction)`.
pub fn analog_output_dir<L: Lvl>(l: &L, st: u16, pos: BlockPos, dir: u8) -> u8 {
    match analog_table().get(st as usize).copied().unwrap_or(0xFF) {
        0xF8 => l.command_block_signal(pos),
        0xF9 => l.creaking_heart_signal(pos),
        0xFA => l.decorated_pot_signal(pos),
        0xFB => {
            if dir == opposite(get(st, P::Facing)) {
                l.shelf_signal(pos)
            } else {
                0
            }
        }
        0xFC => {
            if get(st, P::SculkSensorPhase) == SCULK_PHASE_ACTIVE {
                l.sculk_sensor_frequency(pos)
            } else {
                0
            }
        }
        0xFD => {
            if on(st, P::Powered) {
                let (min, max) = detector_search_bb(pos);
                l.detector_rail_signal(min, max)
            } else {
                0
            }
        }
        0xFE => {
            if on(l.get(pos), P::Lit) {
                15
            } else {
                0
            }
        }
        0xFF => l.container_signal(pos, st).unwrap_or(0),
        v => v,
    }
}


// ------------------------------------------------------------------ wire

#[inline]
pub fn side_prop(d: u8) -> P {
    match d {
        NORTH => P::North,
        EAST => P::East,
        SOUTH => P::South,
        _ => P::West,
    }
}

#[inline]
pub(super) fn wire_can_survive_on(st: u16) -> bool {
    sturdy(st, UP) || block(st) == t().ids.hopper
}

pub(super) fn wire_can_survive<L: Lvl>(l: &L, pos: BlockPos) -> bool {
    wire_can_survive_on(l.get(rel(pos, DOWN)))
}

#[inline]
pub(super) fn is_cross(st: u16) -> bool {
    HORIZONTAL.iter().all(|&d| get(st, side_prop(d)) != SIDE_NONE)
}

#[inline]
pub(super) fn is_dot(st: u16) -> bool {
    HORIZONTAL.iter().all(|&d| get(st, side_prop(d)) == SIDE_NONE)
}

#[inline]
pub(super) fn cross_state(power: u8) -> u16 {
    t().ids.wire_cross[(power & 15) as usize]
}

pub(super) fn should_connect_at<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos) -> bool {
    should_connect(rs, l.get(pos), None)
}

pub(super) fn wire_connecting_side<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos, d: u8, can_up: bool) -> u8 {
    let rp = rel(pos, d);
    let rst = l.get(rp);
    if can_up {
        let placeable_above = matches!(kind(rst), K::Trapdoor { .. }) || wire_can_survive_on(rst);
        if placeable_above && should_connect_at(rs, l, rel(rp, UP)) {
            return if sturdy(rst, opposite(d)) { SIDE_UP } else { SIDE_SIDE };
        }
    }
    if !should_connect(rs, rst, Some(d)) && (conductor(rst) || !should_connect_at(rs, l, rel(rp, DOWN))) {
        SIDE_NONE
    } else {
        SIDE_SIDE
    }
}

pub(super) fn wire_missing_connections<L: Lvl>(rs: &Rs, l: &L, mut s: u16, pos: BlockPos) -> u16 {
    let can_up = !conductor(l.get(rel(pos, UP)));
    for d in HORIZONTAL {
        if get(s, side_prop(d)) == SIDE_NONE {
            s = set(s, side_prop(d), wire_connecting_side(rs, l, pos, d, can_up));
        }
    }
    s
}

/// `RedstoneWireBlock.getConnectionState`.
pub fn wire_connection_state<L: Lvl>(rs: &Rs, l: &L, st: u16, pos: BlockPos) -> u16 {
    let was_dot = is_dot(st);
    let mut s = wire_missing_connections(rs, l, set(t().ids.wire_default, P::Power, get(st, P::Power)), pos);
    if was_dot && is_dot(s) {
        return s;
    }
    let n = get(s, P::North) != SIDE_NONE;
    let so = get(s, P::South) != SIDE_NONE;
    let e = get(s, P::East) != SIDE_NONE;
    let w = get(s, P::West) != SIDE_NONE;
    let ns_empty = !n && !so;
    let ew_empty = !e && !w;
    if !w && ns_empty {
        s = set(s, P::West, SIDE_SIDE);
    }
    if !e && ns_empty {
        s = set(s, P::East, SIDE_SIDE);
    }
    if !n && ew_empty {
        s = set(s, P::North, SIDE_SIDE);
    }
    if !so && ew_empty {
        s = set(s, P::South, SIDE_SIDE);
    }
    s
}

/// Placement state of a wire (`getStateForPlacement`).
pub fn wire_placement<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos) -> u16 {
    wire_connection_state(rs, l, cross_state(0), pos)
}

