//! Vanilla 26.3 `SculkCatalystBlock`, `SculkCatalystBlockEntity`, `SculkSpreader`,
//! `SculkBlock`, and `SculkVeinBlock` charge spreading & blooming mechanics.
//!
//! Pure leaf module: stores per-catalyst `SculkSpreader` cursor state in `Tracker`,
//! uses precomputed O(1) block/tag lookup tables via `OnceLock`, and executes
//! cursor spreading over the `SpreaderLevel` trait so it can be unit-tested in-memory
//! and driven from `redstone::be_runtime` with zero allocations when idle.

use super::props::{getb, setb, Pr};
use super::{block_id, block_of, block_tag, default_state, is_air, Beh, Rng};
use crate::game::redstone::data::{self, step, ALL, DOWN, EAST, NORTH, SOUTH, UP, WEST};
use ahash::AHashMap;
use rine_data::blocks::flag;
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use rine_world::DimensionId;
use std::sync::OnceLock;

/// `SculkCatalystBlockEntity.CatalystListener.PULSE_TICKS`.
pub const PULSE_TICKS: u32 = 8;
/// `SculkCatalystBlockEntity.CatalystListener.getListenerRadius`.
pub const CATALYST_RADIUS: i32 = 8;
/// `LevelEvent.PARTICLES_SCULK_CHARGE`.
pub const LEVEL_EVENT_SCULK_CHARGE: i32 = 3006;

/// `SculkSpreader` constants.
pub const MAX_GROWTH_RATE_RADIUS: i32 = 24;
pub const MAX_CHARGE: i32 = 1000;
pub const MAX_DECAY_FACTOR: f32 = 0.5;
pub const MAX_CURSORS: usize = 32;
pub const SHRIEKER_PLACEMENT_RATE: i32 = 11;
pub const MAX_CURSOR_DISTANCE: i32 = 1024;

pub const SOUND_CATALYST_BLOOM: &str = "minecraft:block.sculk_catalyst.bloom";
pub const SOUND_SCULK_SPREAD: &str = "minecraft:block.sculk.spread";
pub const SOUND_SCULK_SENSOR_PLACE: &str = "minecraft:block.sculk_sensor.place";
pub const SOUND_SCULK_SHRIEKER_PLACE: &str = "minecraft:block.sculk_shrieker.place";

/// 18 non-corner neighbors in `[-1..=1]^3` (`ChargeCursor.NON_CORNER_NEIGHBOURS`).
const NON_CORNER_OFFSETS: [(i32, i32, i32); 18] = [
    (-1, -1, 0),
    (-1, 0, -1),
    (-1, 0, 0),
    (-1, 0, 1),
    (-1, 1, 0),
    (0, -1, -1),
    (0, -1, 0),
    (0, -1, 1),
    (0, 0, -1),
    (0, 0, 1),
    (0, 1, -1),
    (0, 1, 0),
    (0, 1, 1),
    (1, -1, 0),
    (1, 0, -1),
    (1, 0, 0),
    (1, 0, 1),
    (1, 1, 0),
];

/// Direction bit positions matching `MultifaceBlock.pack` (`Direction.ordinal()` in Vanilla:
/// DOWN=0, UP=1, NORTH=2, SOUTH=3, WEST=4, EAST=5 — identical to `redstone::data` IDs!).
const FACE_PROPS: [Pr; 6] = [Pr::Down, Pr::Up, Pr::North, Pr::South, Pr::West, Pr::East];

struct Lut {
    sculk_catalyst_block: u16,
    sculk_block: u16,
    sculk_vein_block: u16,
    moving_piston_block: u16,
    water_block: u16,
    sculk_default: u16,
    sculk_vein_default: u16,
    sculk_sensor_default: u16,
    sculk_shrieker_default: u16,
    air_default: u16,
    water_default: u16,
    sculk_replaceable: Vec<bool>,
    sculk_replaceable_wg: Vec<bool>,
    sculk_growth_inhibitors: Vec<bool>,
    fire: Vec<bool>,
}

fn lut() -> &'static Lut {
    static L: OnceLock<Lut> = OnceLock::new();
    L.get_or_init(|| {
        let mut sculk_replaceable = block_tag("sculk_replaceable");
        if !sculk_replaceable.iter().any(|&v| v) {
            for n in ["stone", "deepslate", "dirt", "grass_block", "sand", "gravel", "netherrack", "end_stone", "tuff", "clay"] {
                let id = block_id(n) as usize;
                if id < sculk_replaceable.len() {
                    sculk_replaceable[id] = true;
                }
            }
        }
        let mut sculk_replaceable_wg = block_tag("sculk_replaceable_world_gen");
        if !sculk_replaceable_wg.iter().any(|&v| v) {
            sculk_replaceable_wg = sculk_replaceable.clone();
        }
        let mut sculk_growth_inhibitors = block_tag("sculk_growth_inhibitors");
        if !sculk_growth_inhibitors.iter().any(|&v| v) {
            for n in ["sculk_sensor", "calibrated_sculk_sensor", "sculk_shrieker", "sculk_catalyst"] {
                let id = block_id(n) as usize;
                if id < sculk_growth_inhibitors.len() {
                    sculk_growth_inhibitors[id] = true;
                }
            }
        }
        Lut {
            sculk_catalyst_block: block_id("sculk_catalyst"),
            sculk_block: block_id("sculk"),
            sculk_vein_block: block_id("sculk_vein"),
            moving_piston_block: block_id("moving_piston"),
            water_block: block_id("water"),
            sculk_default: default_state("sculk"),
            sculk_vein_default: default_state("sculk_vein"),
            sculk_sensor_default: default_state("sculk_sensor"),
            sculk_shrieker_default: default_state("sculk_shrieker"),
            air_default: default_state("air"),
            water_default: default_state("water"),
            sculk_replaceable,
            sculk_replaceable_wg,
            sculk_growth_inhibitors,
            fire: block_tag("fire"),
        }
    })
}

pub fn classify(n: &str) -> Option<Beh> {
    if n == "sculk_catalyst" {
        Some(Beh::SculkCatalyst)
    } else {
        None
    }
}

#[inline]
pub fn is_sculk_catalyst(state: u16) -> bool {
    block_of(state) == lut().sculk_catalyst_block
}

#[inline]
pub fn is_sculk(state: u16) -> bool {
    block_of(state) == lut().sculk_block
}

#[inline]
pub fn is_sculk_vein(state: u16) -> bool {
    block_of(state) == lut().sculk_vein_block
}

#[inline]
pub fn is_blooming(state: u16) -> bool {
    is_sculk_catalyst(state) && getb(state, Pr::Bloom)
}

#[inline]
pub fn with_bloom(state: u16, bloom: bool) -> u16 {
    if is_sculk_catalyst(state) {
        setb(state, Pr::Bloom, bloom)
    } else {
        state
    }
}

#[inline]
fn is_sculk_behaviour(state: u16) -> bool {
    let b = block_of(state);
    let l = lut();
    b == l.sculk_block || b == l.sculk_vein_block
}

#[inline]
fn is_replaceable_by_sculk(state: u16, is_world_gen: bool) -> bool {
    let b = block_of(state) as usize;
    let l = lut();
    if is_world_gen {
        l.sculk_replaceable_wg.get(b).copied().unwrap_or(false)
    } else {
        l.sculk_replaceable.get(b).copied().unwrap_or(false)
    }
}

#[inline]
fn is_growth_inhibitor(state: u16) -> bool {
    lut().sculk_growth_inhibitors.get(block_of(state) as usize).copied().unwrap_or(false)
}

#[inline]
fn is_water_state(state: u16) -> bool {
    rine_data::get().blocks.has(state, flag::WATER)
}

#[inline]
fn is_water_source_block(state: u16) -> bool {
    let l = lut();
    block_of(state) == l.water_block && state == l.water_default
}

#[inline]
fn is_fire_block(state: u16) -> bool {
    lut().fire.get(block_of(state) as usize).copied().unwrap_or(false)
}

#[inline]
fn is_block_replaceable(state: u16) -> bool {
    is_air(state) || rine_data::get().blocks.has(state, flag::REPLACEABLE)
}

#[inline]
fn vein_face_mask(state: u16) -> u8 {
    if !is_sculk_vein(state) {
        return 0;
    }
    let mut mask = 0u8;
    for dir in ALL {
        if getb(state, FACE_PROPS[dir as usize]) {
            mask |= 1 << dir;
        }
    }
    mask
}

#[inline]
fn available_faces(state: u16) -> u8 {
    if is_sculk_vein(state) {
        vein_face_mask(state)
    } else {
        0
    }
}

#[inline]
fn set_vein_face(state: u16, dir: u8, val: bool) -> u16 {
    setb(state, FACE_PROPS[dir as usize], val)
}

#[inline]
fn dist_chessboard(a: BlockPos, b: BlockPos) -> i32 {
    (a.x - b.x).abs().max((a.y - b.y).abs()).max((a.z - b.z).abs())
}

#[inline]
fn dist_manhattan(a: BlockPos, b: BlockPos) -> i32 {
    (a.x - b.x).abs() + (a.y - b.y).abs() + (a.z - b.z).abs()
}

#[inline]
fn dist_sqr(a: BlockPos, b: BlockPos) -> i64 {
    let dx = (a.x - b.x) as i64;
    let dy = (a.y - b.y) as i64;
    let dz = (a.z - b.z) as i64;
    dx * dx + dy * dy + dz * dz
}

/// Level adapter for `SculkSpreader::update_cursors`.
pub trait SpreaderLevel {
    fn get_block(&self, pos: BlockPos) -> u16;
    fn is_loaded(&self, pos: BlockPos) -> bool;
    fn set_block(&mut self, pos: BlockPos, state: u16);
    fn play_sound(&mut self, pos: BlockPos, sound: &'static str);
    fn level_event(&mut self, event: i32, pos: BlockPos, data: i32);
}

/// Vanilla `SculkSpreader.ChargeCursor`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChargeCursor {
    pos: BlockPos,
    charge: i32,
    update_delay: i32,
    decay_delay: i32,
    /// `None` = unset (`null` in vanilla); `Some(mask)` = packed 6-bit direction set.
    facings: Option<u8>,
}

impl ChargeCursor {
    pub fn new(pos: BlockPos, charge: i32) -> Self {
        Self { pos, charge: charge.clamp(0, MAX_CHARGE), update_delay: 0, decay_delay: 1, facings: None }
    }

    #[inline]
    pub fn pos(&self) -> BlockPos {
        self.pos
    }

    #[inline]
    pub fn charge(&self) -> i32 {
        self.charge
    }

    #[inline]
    pub fn facings(&self) -> Option<u8> {
        self.facings
    }

    fn merge_with(&mut self, other: &mut Self) {
        self.charge += other.charge;
        other.charge = 0;
        self.update_delay = self.update_delay.min(other.update_delay);
    }

    pub fn to_nbt(&self) -> Tag {
        let mut t = Tag::compound()
            .with("pos", Tag::IntArray(vec![self.pos.x, self.pos.y, self.pos.z]))
            .with("charge", Tag::Int(self.charge))
            .with("decay_delay", Tag::Int(self.decay_delay))
            .with("update_delay", Tag::Int(self.update_delay));
        if let Some(mask) = self.facings {
            let mut list = Vec::new();
            for dir in ALL {
                if (mask & (1 << dir)) != 0 {
                    list.push(Tag::String(dir_name(dir).to_string()));
                }
            }
            t = t.with("facings", Tag::List(list));
        }
        t
    }

    pub fn from_nbt(tag: &Tag) -> Option<Self> {
        let Tag::IntArray(coords) = tag.get("pos")? else { return None };
        if coords.len() != 3 {
            return None;
        }
        let pos = BlockPos::new(coords[0], coords[1], coords[2]);
        let charge = nbt_int(tag, "charge").unwrap_or(0).clamp(0, MAX_CHARGE);
        let decay_delay = nbt_int(tag, "decay_delay").unwrap_or(1).clamp(0, 1);
        let update_delay = nbt_int(tag, "update_delay").unwrap_or(0).max(0);
        let facings = match tag.get("facings") {
            Some(Tag::List(items)) => {
                let mut mask = 0u8;
                for it in items {
                    if let Tag::String(s) = it {
                        if let Some(d) = dir_from_name(s) {
                            mask |= 1 << d;
                        }
                    }
                }
                Some(mask)
            }
            _ => None,
        };
        Some(Self { pos, charge, update_delay, decay_delay, facings })
    }
}

fn nbt_int(tag: &Tag, key: &str) -> Option<i32> {
    match tag.get(key)? {
        Tag::Byte(v) => Some(i32::from(*v)),
        Tag::Short(v) => Some(i32::from(*v)),
        Tag::Int(v) => Some(*v),
        Tag::Long(v) => Some(*v as i32),
        _ => None,
    }
}

#[inline]
fn dir_name(d: u8) -> &'static str {
    match d {
        DOWN => "down",
        UP => "up",
        NORTH => "north",
        SOUTH => "south",
        WEST => "west",
        _ => "east",
    }
}

fn dir_from_name(s: &str) -> Option<u8> {
    Some(match s {
        "down" => DOWN,
        "up" => UP,
        "north" => NORTH,
        "south" => SOUTH,
        "west" => WEST,
        "east" => EAST,
        _ => return None,
    })
}

/// Vanilla `SculkSpreader` (`createLevelSpreader`: growthSpawnCost=10, noGrowthRadius=4,
/// chargeDecayRate=10, additionalDecayRate=5).
#[derive(Clone, Debug)]
pub struct SculkSpreader {
    is_world_gen: bool,
    growth_spawn_cost: i32,
    no_growth_radius: i32,
    charge_decay_rate: i32,
    additional_decay_rate: i32,
    cursors: Vec<ChargeCursor>,
}

impl Default for SculkSpreader {
    fn default() -> Self {
        Self::level_spreader()
    }
}

impl SculkSpreader {
    pub fn level_spreader() -> Self {
        Self {
            is_world_gen: false,
            growth_spawn_cost: 10,
            no_growth_radius: 4,
            charge_decay_rate: 10,
            additional_decay_rate: 5,
            cursors: Vec::new(),
        }
    }

    pub fn worldgen_spreader() -> Self {
        Self {
            is_world_gen: true,
            growth_spawn_cost: 50,
            no_growth_radius: 1,
            charge_decay_rate: 5,
            additional_decay_rate: 10,
            cursors: Vec::new(),
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.cursors.is_empty()
    }

    #[inline]
    pub fn cursors(&self) -> &[ChargeCursor] {
        &self.cursors
    }

    pub fn add_cursors(&mut self, start_pos: BlockPos, mut charge: i32) {
        while charge > 0 {
            let cur = charge.min(MAX_CHARGE);
            if self.cursors.len() < MAX_CURSORS {
                self.cursors.push(ChargeCursor::new(start_pos, cur));
            }
            charge -= cur;
        }
    }

    pub fn load_nbt(&mut self, tag: &Tag) {
        self.cursors.clear();
        let Some(Tag::List(list)) = tag.get("cursors") else { return };
        for item in list.iter().take(MAX_CURSORS) {
            if let Some(c) = ChargeCursor::from_nbt(item) {
                if self.cursors.len() < MAX_CURSORS {
                    self.cursors.push(c);
                }
            }
        }
    }

    pub fn save_nbt(&self, tag: &mut Tag) {
        let list: Vec<Tag> = self.cursors.iter().map(ChargeCursor::to_nbt).collect();
        crate::game::blockent::put(tag, "cursors", Tag::List(list));
    }

    /// Vanilla `SculkSpreader.updateCursors`.
    pub fn update_cursors<L: SpreaderLevel>(&mut self, level: &mut L, origin: BlockPos, rng: &mut Rng, spread_veins: bool) {
        if self.cursors.is_empty() {
            return;
        }
        let mut processed: Vec<ChargeCursor> = Vec::with_capacity(self.cursors.len());
        let mut merge_idx: AHashMap<BlockPos, usize> = AHashMap::new();
        let mut charge_map: AHashMap<BlockPos, i32> = AHashMap::new();

        let existing_cursors = std::mem::take(&mut self.cursors);
        for mut cursor in existing_cursors {
            if dist_chessboard(cursor.pos, origin) > MAX_CURSOR_DISTANCE {
                continue;
            }
            self.update_single_cursor(&mut cursor, level, origin, rng, spread_veins);
            if cursor.charge <= 0 {
                level.level_event(LEVEL_EVENT_SCULK_CHARGE, cursor.pos, 0);
            } else {
                let pos = cursor.pos;
                *charge_map.entry(pos).or_insert(0) += cursor.charge;
                if let Some(&idx) = merge_idx.get(&pos) {
                    if !self.is_world_gen && cursor.charge + processed[idx].charge <= MAX_CHARGE {
                        processed[idx].merge_with(&mut cursor);
                    } else {
                        let new_idx = processed.len();
                        let smaller = cursor.charge < processed[idx].charge;
                        processed.push(cursor);
                        if smaller {
                            merge_idx.insert(pos, new_idx);
                        }
                    }
                } else {
                    let idx = processed.len();
                    merge_idx.insert(pos, idx);
                    processed.push(cursor);
                }
            }
        }

        for (pos, charge) in charge_map {
            if charge > 0 {
                if let Some(&idx) = merge_idx.get(&pos) {
                    if let Some(faces) = processed[idx].facings {
                        let num_particles = (((charge as f64).ln_1p() / 2.3) as i32) + 1;
                        let data = (num_particles << 6) + i32::from(faces);
                        level.level_event(LEVEL_EVENT_SCULK_CHARGE, pos, data);
                    }
                }
            }
        }

        self.cursors = processed;
    }

    fn update_single_cursor<L: SpreaderLevel>(
        &self,
        cursor: &mut ChargeCursor,
        level: &mut L,
        origin: BlockPos,
        rng: &mut Rng,
        spread_veins: bool,
    ) {
        if cursor.charge <= 0 || (!self.is_world_gen && !level.is_loaded(cursor.pos)) {
            return;
        }
        if cursor.update_delay > 0 {
            cursor.update_delay -= 1;
            return;
        }
        let mut cur_st = level.get_block(cursor.pos);
        let mut kind = BehaviourKind::of(cur_st);
        if spread_veins && attempt_spread_vein(kind, level, cursor.pos, cur_st, cursor.facings) {
            if kind != BehaviourKind::Sculk {
                cur_st = level.get_block(cursor.pos);
                kind = BehaviourKind::of(cur_st);
            }
            level.play_sound(cursor.pos, SOUND_SCULK_SPREAD);
        }

        cursor.charge = self.attempt_use_charge(kind, cursor, level, origin, rng, spread_veins);
        if cursor.charge <= 0 {
            on_discharged(kind, level, cur_st, cursor.pos);
        } else {
            let transfer = self.valid_movement_pos(level, cursor.pos, rng, origin);
            if let Some(next_pos) = transfer {
                on_discharged(kind, level, cur_st, cursor.pos);
                cursor.pos = next_pos;
                cur_st = level.get_block(next_pos);
            } else if self.is_world_gen {
                on_discharged(kind, level, cur_st, cursor.pos);
                cursor.charge = 0;
                return;
            }
            if is_sculk_behaviour(cur_st) {
                cursor.facings = Some(available_faces(cur_st));
            }
            cursor.decay_delay = match kind {
                BehaviourKind::Default => (cursor.decay_delay - 1).max(0),
                BehaviourKind::Sculk | BehaviourKind::SculkVein => 1,
            };
            cursor.update_delay = 1;
        }
    }

    fn attempt_use_charge<L: SpreaderLevel>(
        &self,
        kind: BehaviourKind,
        cursor: &ChargeCursor,
        level: &mut L,
        origin: BlockPos,
        rng: &mut Rng,
        spread_veins: bool,
    ) -> i32 {
        match kind {
            BehaviourKind::Default => {
                if cursor.decay_delay > 0 {
                    cursor.charge
                } else {
                    0
                }
            }
            BehaviourKind::SculkVein => {
                if spread_veins && self.attempt_place_sculk(level, cursor.pos, rng) {
                    cursor.charge - 1
                } else if rng.next_int(self.charge_decay_rate) == 0 {
                    (cursor.charge as f32 * MAX_DECAY_FACTOR).floor() as i32
                } else {
                    cursor.charge
                }
            }
            BehaviourKind::Sculk => {
                let charge = cursor.charge;
                if charge != 0 && rng.next_int(self.charge_decay_rate) == 0 {
                    let pos = cursor.pos;
                    let r_no = i64::from(self.no_growth_radius);
                    let close = dist_sqr(pos, origin) < r_no * r_no;
                    if !close && can_place_growth(level, pos) {
                        let cost = self.growth_spawn_cost;
                        if rng.next_int(cost) < charge {
                            let growth_pos = pos.offset(0, 1, 0);
                            let (growth_st, snd) = random_growth_state(level, growth_pos, rng, self.is_world_gen);
                            level.set_block(growth_pos, growth_st);
                            level.play_sound(pos, snd);
                        }
                        (charge - cost).max(0)
                    } else if rng.next_int(self.additional_decay_rate) != 0 {
                        charge
                    } else {
                        let pen = if close { 1 } else { self.decay_penalty(pos, origin, charge) };
                        charge - pen
                    }
                } else {
                    charge
                }
            }
        }
    }

    fn decay_penalty(&self, pos: BlockPos, origin: BlockPos, charge: i32) -> i32 {
        let nr = self.no_growth_radius as f32;
        let outer = (dist_sqr(pos, origin) as f32).sqrt() - nr;
        let outer_sq = outer * outer;
        let max_r = (MAX_GROWTH_RATE_RADIUS - self.no_growth_radius) as f32;
        let factor = (outer_sq / (max_r * max_r)).min(1.0);
        ((charge as f32 * factor * MAX_DECAY_FACTOR) as i32).max(1)
    }

    fn attempt_place_sculk<L: SpreaderLevel>(&self, level: &mut L, pos: BlockPos, rng: &mut Rng) -> bool {
        let state = level.get_block(pos);
        let mask = vein_face_mask(state);
        if mask == 0 {
            return false;
        }
        let mut dirs = ALL;
        shuffle_slice(&mut dirs, rng);
        let l = lut();
        for dir in dirs {
            if (mask & (1 << dir)) == 0 {
                continue;
            }
            let (dx, dy, dz) = step(dir);
            let support_pos = pos.offset(dx, dy, dz);
            let support_st = level.get_block(support_pos);
            if is_replaceable_by_sculk(support_st, self.is_world_gen) {
                let sculk_st = l.sculk_default;
                level.set_block(support_pos, sculk_st);
                level.play_sound(support_pos, SOUND_SCULK_SPREAD);
                spread_vein_all(level, support_pos, false);
                let skip = data::opposite(dir);
                for vdir in ALL {
                    if vdir == skip {
                        continue;
                    }
                    let (vx, vy, vz) = step(vdir);
                    let vpos = support_pos.offset(vx, vy, vz);
                    let vst = level.get_block(vpos);
                    if is_sculk_vein(vst) {
                        discharge_vein(level, vst, vpos);
                    }
                }
                return true;
            }
        }
        false
    }

    fn valid_movement_pos<L: SpreaderLevel>(&self, level: &L, pos: BlockPos, rng: &mut Rng, origin: BlockPos) -> Option<BlockPos> {
        let mut offsets = NON_CORNER_OFFSETS;
        shuffle_slice(&mut offsets, rng);
        let mut chosen: Option<BlockPos> = None;
        for (ox, oy, oz) in offsets {
            let nb = pos.offset(ox, oy, oz);
            if self.is_world_gen {
                let dx = origin.x - nb.x;
                let dz = origin.z - nb.z;
                if dx * dx + dz * dz > 144 {
                    continue;
                }
            }
            let nst = level.get_block(nb);
            if is_sculk_behaviour(nst) && is_movement_unobstructed(level, pos, nb) {
                chosen = Some(nb);
                if has_substrate_access(level, nst, nb) {
                    break;
                }
            }
        }
        chosen
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BehaviourKind {
    Default,
    Sculk,
    SculkVein,
}

impl BehaviourKind {
    #[inline]
    fn of(st: u16) -> Self {
        let b = block_of(st);
        let l = lut();
        if b == l.sculk_block {
            Self::Sculk
        } else if b == l.sculk_vein_block {
            Self::SculkVein
        } else {
            Self::Default
        }
    }
}

fn shuffle_slice<T>(slice: &mut [T], rng: &mut Rng) {
    let n = slice.len();
    for i in (1..n).rev() {
        let j = rng.next_int((i + 1) as i32) as usize;
        slice.swap(i, j);
    }
}

fn is_movement_unobstructed<L: SpreaderLevel>(level: &L, from: BlockPos, to: BlockPos) -> bool {
    if dist_manhattan(from, to) == 1 {
        return true;
    }
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let dz = to.z - from.z;
    let dir_x = if dx < 0 { WEST } else { EAST };
    let dir_y = if dy < 0 { DOWN } else { UP };
    let dir_z = if dz < 0 { NORTH } else { SOUTH };
    let open = |dir: u8| {
        let (sx, sy, sz) = step(dir);
        let tp = from.offset(sx, sy, sz);
        !data::sturdy(level.get_block(tp), data::opposite(dir))
    };
    if dx == 0 {
        open(dir_y) || open(dir_z)
    } else if dy == 0 {
        open(dir_x) || open(dir_z)
    } else {
        open(dir_x) || open(dir_y)
    }
}

/// `SculkVeinBlock.hasSubstrateAccess`.
fn has_substrate_access<L: SpreaderLevel>(level: &L, state: u16, pos: BlockPos) -> bool {
    let mask = vein_face_mask(state);
    if mask == 0 {
        return false;
    }
    for dir in ALL {
        if (mask & (1 << dir)) != 0 {
            let (dx, dy, dz) = step(dir);
            if is_replaceable_by_sculk(level.get_block(pos.offset(dx, dy, dz)), false) {
                return true;
            }
        }
    }
    false
}

/// `SculkBlock.canPlaceGrowth`: air/water above and <= 2 `#sculk_growth_inhibitors` in `[-4..=4, 0..=2, -4..=4]`.
fn can_place_growth<L: SpreaderLevel>(level: &L, pos: BlockPos) -> bool {
    let above = level.get_block(pos.offset(0, 1, 0));
    if !is_air(above) && !is_water_source_block(above) {
        return false;
    }
    let mut inhibitors = 0u32;
    for dy in 0..=2 {
        for dx in -4..=4 {
            for dz in -4..=4 {
                if is_growth_inhibitor(level.get_block(pos.offset(dx, dy, dz))) {
                    inhibitors += 1;
                    if inhibitors > 2 {
                        return false;
                    }
                }
            }
        }
    }
    true
}

fn random_growth_state<L: SpreaderLevel>(level: &L, pos: BlockPos, rng: &mut Rng, is_world_gen: bool) -> (u16, &'static str) {
    let l = lut();
    let (mut st, snd) = if rng.next_int(SHRIEKER_PLACEMENT_RATE) == 0 {
        (setb(l.sculk_shrieker_default, Pr::CanSummon, is_world_gen), SOUND_SCULK_SHRIEKER_PLACE)
    } else {
        (l.sculk_sensor_default, SOUND_SCULK_SENSOR_PLACE)
    };
    if is_water_state(level.get_block(pos)) {
        st = setb(st, Pr::Waterlogged, true);
    }
    (st, snd)
}

fn on_discharged<L: SpreaderLevel>(kind: BehaviourKind, level: &mut L, state: u16, pos: BlockPos) {
    if kind == BehaviourKind::SculkVein {
        discharge_vein(level, state, pos);
    }
}

/// `SculkVeinBlock.onDischarged`: strip faces pointing to `sculk`; remove vein if no faces left.
fn discharge_vein<L: SpreaderLevel>(level: &mut L, mut state: u16, pos: BlockPos) {
    if !is_sculk_vein(state) {
        return;
    }
    for dir in ALL {
        if getb(state, FACE_PROPS[dir as usize]) {
            let (dx, dy, dz) = step(dir);
            if is_sculk(level.get_block(pos.offset(dx, dy, dz))) {
                state = set_vein_face(state, dir, false);
            }
        }
    }
    if vein_face_mask(state) == 0 {
        let l = lut();
        state = if is_water_state(state) { l.water_default } else { l.air_default };
    }
    level.set_block(pos, state);
}

fn can_attach_vein_to<L: SpreaderLevel>(level: &L, pos: BlockPos, face: u8) -> bool {
    let (dx, dy, dz) = step(face);
    let against_pos = pos.offset(dx, dy, dz);
    let against = level.get_block(against_pos);
    data::sturdy(against, data::opposite(face))
}

/// `SculkVeinBlock.SculkVeinSpreaderConfig.stateCanBeReplaced`.
fn vein_can_place_at<L: SpreaderLevel>(
    level: &L,
    source_pos: BlockPos,
    placement_pos: BlockPos,
    placement_dir: u8,
    existing: u16,
) -> bool {
    let (dx, dy, dz) = step(placement_dir);
    let against = level.get_block(placement_pos.offset(dx, dy, dz));
    let l = lut();
    let ab = block_of(against);
    if ab == l.sculk_block || ab == l.sculk_catalyst_block || ab == l.moving_piston_block {
        return false;
    }
    if dist_manhattan(source_pos, placement_pos) == 2 {
        let (ox, oy, oz) = step(data::opposite(placement_dir));
        let nb = source_pos.offset(ox, oy, oz);
        if data::sturdy(level.get_block(nb), placement_dir) {
            return false;
        }
    }
    if is_fire_block(existing) {
        return false;
    }
    if is_sculk_vein(existing) {
        return !getb(existing, FACE_PROPS[placement_dir as usize]) && can_attach_vein_to(level, placement_pos, placement_dir);
    }
    let has_fluid = rine_data::get().blocks.has(existing, flag::WATER | flag::LAVA);
    let fluid_ok = !has_fluid || is_water_state(existing);
    fluid_ok && is_block_replaceable(existing) && can_attach_vein_to(level, placement_pos, placement_dir)
}

fn place_vein_face<L: SpreaderLevel>(level: &mut L, source_pos: BlockPos, pos: BlockPos, face: u8) -> bool {
    let existing = level.get_block(pos);
    if !vein_can_place_at(level, source_pos, pos, face, existing) {
        return false;
    }
    let l = lut();
    let next = if is_sculk_vein(existing) {
        set_vein_face(existing, face, true)
    } else {
        let mut st = set_vein_face(l.sculk_vein_default, face, true);
        if is_water_source_block(existing) {
            st = setb(st, Pr::Waterlogged, true);
        }
        st
    };
    level.set_block(pos, next);
    true
}

/// `SculkVeinBlock.regrow`.
fn regrow_vein<L: SpreaderLevel>(level: &mut L, pos: BlockPos, existing: u16, faces_mask: u8) -> bool {
    let l = lut();
    let mut new_st = l.sculk_vein_default;
    let mut any = false;
    for dir in ALL {
        if (faces_mask & (1 << dir)) != 0 && can_attach_vein_to(level, pos, dir) {
            new_st = set_vein_face(new_st, dir, true);
            any = true;
        }
    }
    if !any {
        return false;
    }
    if is_water_state(existing) {
        new_st = setb(new_st, Pr::Waterlogged, true);
    }
    level.set_block(pos, new_st);
    true
}

/// `MultifaceSpreader.spreadAll` with `SAME_POSITION` or full `DEFAULT_SPREAD_ORDER`
/// (`SAME_POSITION`, `SAME_PLANE`, `WRAP_AROUND`).
fn spread_vein_all<L: SpreaderLevel>(level: &mut L, pos: BlockPos, same_position_only: bool) -> u32 {
    let mut count = 0u32;
    let source_st = level.get_block(pos);
    let source_is_vein = is_sculk_vein(source_st);
    let source_mask = if source_is_vein { vein_face_mask(source_st) } else { 0x3F };
    for face in ALL {
        if (source_mask & (1 << face)) == 0 {
            continue;
        }
        // 1. SAME_POSITION (attach to other faces in the same block cell)
        for spread_dir in ALL {
            if spread_dir == face || spread_dir == data::opposite(face) {
                continue;
            }
            if place_vein_face(level, pos, pos, spread_dir) {
                count += 1;
            }
            if !same_position_only {
                // 2. SAME_PLANE (step along spread_dir, attach on `face`)
                let (sx, sy, sz) = step(spread_dir);
                let plane_pos = pos.offset(sx, sy, sz);
                if place_vein_face(level, pos, plane_pos, face) {
                    count += 1;
                }
                // 3. WRAP_AROUND (step along spread_dir + face, attach on opposite(spread_dir))
                let (fx, fy, fz) = step(face);
                let wrap_pos = plane_pos.offset(fx, fy, fz);
                if place_vein_face(level, pos, wrap_pos, data::opposite(spread_dir)) {
                    count += 1;
                }
            }
        }
    }
    if same_position_only {
        // Also allow attaching directly onto any valid face of `pos` (even opposite) for empty air/water.
        for face in ALL {
            if place_vein_face(level, pos, pos, face) {
                count += 1;
            }
        }
    }
    count
}

fn attempt_spread_vein<L: SpreaderLevel>(
    kind: BehaviourKind,
    level: &mut L,
    pos: BlockPos,
    state: u16,
    facings: Option<u8>,
) -> bool {
    match kind {
        BehaviourKind::Default => match facings {
            None => spread_vein_all(level, pos, true) > 0,
            Some(mask) if mask != 0 => (is_air(state) || is_water_state(state)) && regrow_vein(level, pos, state, mask),
            Some(_) => spread_vein_all(level, pos, false) > 0,
        },
        BehaviourKind::Sculk | BehaviourKind::SculkVein => spread_vein_all(level, pos, false) > 0,
    }
}

/// Per-world sparse tracker of loaded `SculkCatalystBlockEntity` instances.
/// Zero cost when no catalysts exist or when no cursors are active.
#[derive(Default)]
pub struct Tracker {
    entries: AHashMap<(DimensionId, BlockPos), SculkSpreader>,
}

impl Tracker {
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn register(&mut self, dim: DimensionId, pos: BlockPos, nbt: Option<&Tag>) {
        let sp = self.entries.entry((dim, pos)).or_default();
        if let Some(tag) = nbt {
            sp.load_nbt(tag);
        }
    }

    #[inline]
    pub fn unregister(&mut self, dim: DimensionId, pos: BlockPos) {
        self.entries.remove(&(dim, pos));
    }

    pub fn unload_chunk(&mut self, dim: DimensionId, cx: i32, cz: i32) {
        self.entries.retain(|&(d, p), _| !(d == dim && (p.x >> 4) == cx && (p.z >> 4) == cz));
    }

    /// Finds the closest registered catalyst within `CATALYST_RADIUS` (8 blocks) of `death_pos`
    /// (`CatalystListener.getDeliveryMode() == BY_DISTANCE`).
    pub fn find_nearest(&self, dim: DimensionId, death_pos: [f64; 3]) -> Option<BlockPos> {
        if self.entries.is_empty() {
            return None;
        }
        let max_d2 = (CATALYST_RADIUS as f64) * (CATALYST_RADIUS as f64);
        let mut best: Option<(f64, BlockPos)> = None;
        for &(d, pos) in self.entries.keys() {
            if d != dim {
                continue;
            }
            let dx = pos.x as f64 + 0.5 - death_pos[0];
            let dy = pos.y as f64 + 0.5 - death_pos[1];
            let dz = pos.z as f64 + 0.5 - death_pos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 <= max_d2 && best.is_none_or(|(bd, _)| d2 < bd) {
                best = Some((d2, pos));
            }
        }
        best.map(|(_, p)| p)
    }

    #[inline]
    pub fn add_charge(&mut self, dim: DimensionId, catalyst_pos: BlockPos, death_pos: [f64; 3], xp: i32) {
        if xp <= 0 {
            return;
        }
        let start = BlockPos::new(
            death_pos[0].floor() as i32,
            (death_pos[1] + 0.5).floor() as i32,
            death_pos[2].floor() as i32,
        );
        self.entries.entry((dim, catalyst_pos)).or_default().add_cursors(start, xp);
    }

    /// Returns all `(dim, pos)` with active cursors that need ticking this tick.
    pub fn active_positions(&self) -> Vec<(DimensionId, BlockPos)> {
        self.entries
            .iter()
            .filter_map(|(&k, sp)| (!sp.is_empty()).then_some(k))
            .collect()
    }

    #[inline]
    pub fn get(&self, dim: DimensionId, pos: BlockPos) -> Option<&SculkSpreader> {
        self.entries.get(&(dim, pos))
    }

    #[inline]
    pub fn get_mut(&mut self, dim: DimensionId, pos: BlockPos) -> Option<&mut SculkSpreader> {
        self.entries.get_mut(&(dim, pos))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MemLevel {
        blocks: AHashMap<BlockPos, u16>,
        sounds: Vec<(BlockPos, &'static str)>,
        events: Vec<(i32, BlockPos, i32)>,
    }

    impl MemLevel {
        fn new() -> Self {
            Self { blocks: AHashMap::new(), sounds: Vec::new(), events: Vec::new() }
        }
        fn put(&mut self, p: BlockPos, name: &str) {
            self.blocks.insert(p, default_state(name));
        }
    }

    impl SpreaderLevel for MemLevel {
        fn get_block(&self, pos: BlockPos) -> u16 {
            self.blocks.get(&pos).copied().unwrap_or(0)
        }
        fn is_loaded(&self, _pos: BlockPos) -> bool {
            true
        }
        fn set_block(&mut self, pos: BlockPos, state: u16) {
            if state == 0 {
                self.blocks.remove(&pos);
            } else {
                self.blocks.insert(pos, state);
            }
        }
        fn play_sound(&mut self, pos: BlockPos, sound: &'static str) {
            self.sounds.push((pos, sound));
        }
        fn level_event(&mut self, event: i32, pos: BlockPos, data: i32) {
            self.events.push((event, pos, data));
        }
    }

    #[test]
    fn catalyst_spreads_sculk_and_veins_on_stone_floor() {
        rine_data::init();
        let mut lvl = MemLevel::new();
        let origin = BlockPos::new(0, 64, 0);
        lvl.put(origin, "sculk_catalyst");
        // Stone floor under y=64 around origin
        for x in -8..=8 {
            for z in -8..=8 {
                lvl.put(BlockPos::new(x, 63, z), "stone");
            }
        }

        let mut sp = SculkSpreader::level_spreader();
        sp.add_cursors(BlockPos::new(2, 64, 0), 20);
        let mut rng = Rng::new(42);
        for _ in 0..80 {
            sp.update_cursors(&mut lvl, origin, &mut rng, true);
        }

        let sculk_count = lvl.blocks.values().filter(|&&st| is_sculk(st)).count();
        assert!(sculk_count >= 5, "expected sculk to spread across stone floor, got {sculk_count}");
        assert!(lvl.sounds.iter().any(|(_, s)| *s == SOUND_SCULK_SPREAD));
        assert!(lvl.events.iter().any(|(ev, _, _)| *ev == LEVEL_EVENT_SCULK_CHARGE));
    }

    #[test]
    fn catalyst_grows_sensor_or_shrieker_outside_no_growth_radius() {
        rine_data::init();
        let mut lvl = MemLevel::new();
        let origin = BlockPos::new(0, 64, 0);
        lvl.put(origin, "sculk_catalyst");
        for x in -12..=12 {
            for z in -12..=12 {
                lvl.put(BlockPos::new(x, 63, z), "sculk");
            }
        }
        let mut sp = SculkSpreader::level_spreader();
        // Start outside noGrowthRadius (4) with high charge
        sp.add_cursors(BlockPos::new(8, 63, 0), 200);
        let mut rng = Rng::new(1337);
        for _ in 0..200 {
            sp.update_cursors(&mut lvl, origin, &mut rng, true);
        }
        let l = lut();
        let grew = lvl.blocks.iter().any(|(p, &st)| {
            p.y == 64 && (block_of(st) == block_of(l.sculk_sensor_default) || block_of(st) == block_of(l.sculk_shrieker_default))
        });
        assert!(grew, "expected sculk sensor or shrieker growth outside noGrowthRadius");
    }

    #[test]
    fn tracker_finds_nearest_within_8_blocks_and_roundtrips_nbt() {
        rine_data::init();
        let mut tr = Tracker::default();
        let a = BlockPos::new(0, 64, 0);
        let b = BlockPos::new(5, 64, 0);
        let far = BlockPos::new(20, 64, 0);
        tr.register(DimensionId::Overworld, a, None);
        tr.register(DimensionId::Overworld, b, None);
        tr.register(DimensionId::Overworld, far, None);

        assert_eq!(tr.find_nearest(DimensionId::Overworld, [4.5, 64.5, 0.5]), Some(b));
        assert_eq!(tr.find_nearest(DimensionId::Overworld, [50.0, 64.0, 0.0]), None);

        tr.add_charge(DimensionId::Overworld, b, [4.5, 64.0, 0.5], 15);
        let mut tag = Tag::compound();
        tr.get(DimensionId::Overworld, b).unwrap().save_nbt(&mut tag);
        let mut restored = SculkSpreader::level_spreader();
        restored.load_nbt(&tag);
        assert_eq!(restored.cursors().len(), 1);
        assert_eq!(restored.cursors()[0].charge(), 15);
    }
}
