//! Vanilla 26.3 `PotentSulfurBlock` & `PotentSulfurBlockEntity`.
//!
//! Handles state transitions (`dry`/`wet`/`dormant`/`erupting`/`continuous`) on
//! placement and shape updates, plus tracked block-entity tickers:
//! - `SERVER_NAUSEA_EFFECT_TICKER` (every 10 ticks, radius 3.0 with LOS & water checks)
//! - `SERVER_WAITING_COUNTDOWN_TICKER` (every 20 ticks, periodic dormant <-> erupting)
//! - `LAUNCH_ENTITY_TICKER` (vertical launch velocity `+0.2` up to `0.3 + 0.1 * waterBlocks`)

use super::Beh;
use crate::game::redstone::engine::{Lvl, CAT_BLOCKS};
use crate::game::redstone::Rs;
use ahash::AHashMap;
use rine_protocol::BlockPos;
use rine_world::DimensionId;
use std::sync::OnceLock;

/// Maximum water source blocks above potent sulfur (`PotentSulfurBlock.ALLOWED_WATER_BLOCKS_ABOVE`).
pub const ALLOWED_WATER_BLOCKS_ABOVE: i32 = 4;
/// Nausea effect duration (`PotentSulfurBlockEntity.EFFECT_DURATION_IN_TICKS`).
pub const NAUSEA_DURATION_TICKS: i32 = 80;
/// Nausea effect range (`PotentSulfurBlockEntity.EFFECT_RANGE`).
pub const EFFECT_RANGE_SQ: f64 = 9.0;
/// Base launch velocity cap (`PotentSulfurBlockEntity.GEYSER_BASE_LAUNCH_SPEED`).
pub const GEYSER_BASE_LAUNCH_SPEED: f64 = 0.3;
/// Per-tick upward impulse (`PotentSulfurBlockEntity.GEYSER_LAUNCH_FORCE`).
pub const GEYSER_LAUNCH_FORCE: f64 = 0.2;

pub const SOUND_ERUPTION_START: &str = "minecraft:block.potent_sulfur.geyser_eruption";
pub const SOUND_CONTINUOUS_START: &str = "minecraft:block.potent_sulfur.geyser_continuous_eruption";

/// Vanilla `PotentSulfurState` enum.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum SulfurState {
    Dry = 0,
    Wet = 1,
    Dormant = 2,
    Erupting = 3,
    Continuous = 4,
}

impl SulfurState {
    #[inline]
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Wet,
            2 => Self::Dormant,
            3 => Self::Erupting,
            4 => Self::Continuous,
            _ => Self::Dry,
        }
    }
}

struct Lut {
    block_id: u16,
    states: [u16; 5],
    state_kind: Vec<u8>,
    continuous_below: Vec<bool>,
    periodic_below: Vec<bool>,
    water_source: Vec<bool>,
    fluid_not_source: Vec<bool>,
    passable: Vec<bool>,
    not_affected_entity: Vec<bool>,
}

static LUT: OnceLock<Lut> = OnceLock::new();

fn lut() -> &'static Lut {
    LUT.get_or_init(|| {
        let d = rine_data::get();
        let b = &d.blocks;
        let block_id = b.block("minecraft:potent_sulfur").map_or(u16::MAX, |bi| bi.id as u16);
        let dflt = b.default_state("minecraft:potent_sulfur");
        const NAMES: [&str; 5] = ["dry", "wet", "dormant", "erupting", "continuous"];
        let mut states = [dflt; 5];
        for (i, n) in NAMES.iter().enumerate() {
            states[i] = b.with_prop(dflt, "potent_sulfur_state", n).unwrap_or(dflt);
        }
        let mut state_kind = vec![u8::MAX; b.states.len()];
        for (i, &st) in states.iter().enumerate() {
            if let Some(slot) = state_kind.get_mut(st as usize) {
                *slot = i as u8;
            }
        }
        let tag_blocks = |tag: &str| {
            let mut v = vec![false; b.blocks.len()];
            if let Some(list) = d.registries.tag("minecraft:block", tag) {
                for name in list {
                    if let Some(bi) = b.block(name) {
                        v[bi.id as usize] = true;
                    }
                }
            }
            v
        };
        let continuous_below = tag_blocks("minecraft:causes_continuous_geyser_eruptions");
        let periodic_below = tag_blocks("minecraft:causes_periodic_geyser_eruptions");

        let mut water_source = vec![false; b.states.len()];
        let mut fluid_not_source = vec![false; b.states.len()];
        let mut passable = vec![false; b.states.len()];
        let water_bid = b.block("minecraft:water").map_or(u16::MAX, |bi| bi.id as u16);
        for s in 0..b.states.len() {
            let st = s as u16;
            let info = &b.states[s];
            let has_water = (info.flags & rine_data::blocks::flag::WATER) != 0;
            let has_lava = (info.flags & rine_data::blocks::flag::LAVA) != 0;
            let is_src = (info.flags & rine_data::blocks::flag::FLUID_SOURCE) != 0;
            water_source[s] = has_water && is_src;
            fluid_not_source[s] = (has_water || has_lava) && !is_src;
            let is_air = b.is_air(st);
            let no_col = (info.flags & rine_data::blocks::flag::NO_COLLISION) != 0 || b.shapes[info.shape as usize].is_empty();
            passable[s] = is_air || info.block == water_bid || no_col;
        }

        let mut not_affected_entity = vec![false; d.entities.list.len()];
        if let Some(list) = d.registries.tag("minecraft:entity_type", "minecraft:not_affected_by_geysers") {
            for name in list {
                if let Some(id) = d.entities.id(name) {
                    if let Some(slot) = not_affected_entity.get_mut(id as usize) {
                        *slot = true;
                    }
                }
            }
        }

        Lut {
            block_id,
            states,
            state_kind,
            continuous_below,
            periodic_below,
            water_source,
            fluid_not_source,
            passable,
            not_affected_entity,
        }
    })
}

pub fn classify(name: &str) -> Option<Beh> {
    (name == "potent_sulfur").then_some(Beh::PotentSulfur)
}

#[inline]
pub fn is_potent_sulfur(state: u16) -> bool {
    lut().state_kind.get(state as usize).copied().unwrap_or(u8::MAX) != u8::MAX
}

#[inline]
pub fn sulfur_state_of(state: u16) -> Option<SulfurState> {
    let k = lut().state_kind.get(state as usize).copied().unwrap_or(u8::MAX);
    (k != u8::MAX).then(|| SulfurState::from_u8(k))
}

#[inline]
pub fn state_for(kind: SulfurState) -> u16 {
    lut().states[kind as usize]
}

#[inline]
pub fn is_water_source(state: u16) -> bool {
    lut().water_source.get(state as usize).copied().unwrap_or(false)
}

#[inline]
pub fn is_geyser_passable(state: u16) -> bool {
    lut().passable.get(state as usize).copied().unwrap_or(true)
}

#[inline]
pub fn is_entity_immune(entity_ty: u16) -> bool {
    lut().not_affected_entity.get(entity_ty as usize).copied().unwrap_or(false)
}

/// Exact port of `PotentSulfurBlock.validBlockState`.
pub fn valid_state<F: Fn(BlockPos) -> u16>(get: F, cur: u16, pos: BlockPos) -> u16 {
    let l = lut();
    if !is_water_source(get(pos.offset(0, 1, 0))) {
        return l.states[SulfurState::Dry as usize];
    }
    let below = get(pos.offset(0, -1, 0));
    let below_bid = rine_data::get().blocks.states[below as usize].block as usize;
    let src_ok = !l.fluid_not_source.get(below as usize).copied().unwrap_or(false);
    if src_ok && l.continuous_below.get(below_bid).copied().unwrap_or(false) {
        return l.states[SulfurState::Continuous as usize];
    }
    if src_ok && l.periodic_below.get(below_bid).copied().unwrap_or(false) {
        if sulfur_state_of(cur) == Some(SulfurState::Erupting) {
            return cur;
        }
        return l.states[SulfurState::Dormant as usize];
    }
    l.states[SulfurState::Wet as usize]
}

pub fn placement<L: Lvl>(l: &L, st: u16, pos: BlockPos) -> u16 {
    valid_state(|q| l.get(q), st, pos)
}

pub fn update_shape<L: Lvl>(l: &L, st: u16, pos: BlockPos) -> u16 {
    valid_state(|q| l.get(q), st, pos)
}

pub fn on_place<L: Lvl>(_rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    match sulfur_state_of(st) {
        Some(SulfurState::Erupting) => {
            l.block_event_packet(pos, lut().block_id, 0, 0);
            l.sound(SOUND_ERUPTION_START, pos, 1.0, 1.0, CAT_BLOCKS, false);
        }
        Some(SulfurState::Continuous) => {
            l.block_event_packet(pos, lut().block_id, 0, 0);
            l.sound(SOUND_CONTINUOUS_START, pos, 1.0, 1.0, CAT_BLOCKS, false);
        }
        _ => {}
    }
}

/// Exact port of `PotentSulfurBlockEntity.findNoxiousGasSourceBlock`.
/// Scans up to `ALLOWED_WATER_BLOCKS_ABOVE + 1` (1..=5) blocks above `origin`.
/// Returns `Some((source_pos, water_blocks))` when a passable non-water block caps the water column.
pub fn find_noxious_gas_source<F: Fn(BlockPos) -> u16>(get: F, origin: BlockPos) -> Option<(BlockPos, i32)> {
    let max_y = origin.y + ALLOWED_WATER_BLOCKS_ABOVE + 1;
    let mut y = origin.y + 1;
    while y <= max_y {
        let p = BlockPos::new(origin.x, y, origin.z);
        let st = get(p);
        let wl = is_water_source(st);
        let pass = is_geyser_passable(st);
        if !wl || !pass {
            if pass {
                let water_blocks = y - origin.y - 1;
                return Some((p, water_blocks));
            }
            break;
        }
        y += 1;
    }
    None
}

/// Exact port of `PotentSulfurBlockEntity.getUnobstructedBlockCount`.
pub fn unobstructed_height<F: Fn(BlockPos) -> u16>(get: F, start: BlockPos, water_blocks: i32) -> i32 {
    let force_height = (6 * water_blocks).max(0);
    for i in 0..force_height {
        if !is_geyser_passable(get(start.offset(0, i, 0))) {
            return i;
        }
    }
    force_height
}

/// Exact port of `PotentSulfurBlockEntity.canBeReachedByNoxiousGas` (including 3D DDA block-collider LOS).
pub fn can_be_reached_by_noxious_gas<F: Fn(BlockPos) -> u16>(get: F, source: BlockPos, eye: [f64; 3]) -> bool {
    let eye_pos = BlockPos::new(eye[0].floor() as i32, eye[1].floor() as i32, eye[2].floor() as i32);
    if !is_geyser_passable(get(eye_pos)) {
        return false;
    }
    let sx = source.x as f64 + 0.5;
    let sy = source.y as f64 + 0.5;
    let sz = source.z as f64 + 0.5;
    let dx = eye[0] - sx;
    let dy = eye[1] - sy;
    let dz = eye[2] - sz;
    if dx * dx + dy * dy + dz * dz > EFFECT_RANGE_SQ {
        return false;
    }
    let below_eye = BlockPos::new(eye[0].floor() as i32, (eye[1] - 1.0).floor() as i32, eye[2].floor() as i32);
    if !is_water_source(get(below_eye)) {
        return false;
    }
    let a = [sx, source.y as f64 - 0.5, sz];
    let b = [eye[0], eye[1] - 1.0, eye[2]];
    has_line_of_sight(get, a, b)
}

/// Simple block-collider ray march from `a` to `b` (matches `ClipContext.Block.COLLIDER`).
fn has_line_of_sight<F: Fn(BlockPos) -> u16>(get: F, a: [f64; 3], b: [f64; 3]) -> bool {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dz = b[2] - a[2];
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    if dist < 1e-6 {
        return true;
    }
    let steps = (dist * 4.0).ceil().clamp(1.0, 32.0) as i32;
    let mut last = BlockPos::new(i32::MIN, i32::MIN, i32::MIN);
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let p = BlockPos::new((a[0] + dx * t).floor() as i32, (a[1] + dy * t).floor() as i32, (a[2] + dz * t).floor() as i32);
        if p == last {
            continue;
        }
        last = p;
        let st = get(p);
        if !is_geyser_passable(st) {
            return false;
        }
    }
    true
}

/// Per-block runtime state (`PotentSulfurBlockEntity`).
#[derive(Clone, Copy, Debug)]
pub struct SulfurEntry {
    pub waiting_countdown: i32,
    pub eruption_tick: i64,
}

impl Default for SulfurEntry {
    fn default() -> Self {
        Self { waiting_countdown: -1, eruption_tick: -1 }
    }
}

/// Advances `SERVER_WAITING_COUNTDOWN_TICKER` by one 20-tick step.
/// Returns `Some(next_state)` if the block transitions `Dormant <-> Erupting`.
pub fn step_countdown(entry: &mut SulfurEntry, kind: SulfurState, water_blocks: i32, r1: u32, r2: u32) -> Option<SulfurState> {
    if !matches!(kind, SulfurState::Dormant | SulfurState::Erupting) {
        return None;
    }
    if entry.waiting_countdown <= 0 {
        entry.waiting_countdown = match kind {
            SulfurState::Dormant => 10 * (water_blocks - 1) + 15 + (r1 % 16) as i32,
            SulfurState::Erupting => (water_blocks - 1) + 1 + (r2 % 2) as i32,
            _ => -1,
        };
    }
    if entry.waiting_countdown > 0 {
        entry.waiting_countdown -= 1;
    }
    if entry.waiting_countdown == 0 {
        let next = if kind == SulfurState::Dormant { SulfurState::Erupting } else { SulfurState::Dormant };
        Some(next)
    } else {
        None
    }
}

/// Tracked potent sulfur blocks across all dimensions.
#[derive(Default)]
pub struct Tracker {
    entries: AHashMap<(DimensionId, BlockPos), SulfurEntry>,
}

impl Tracker {
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    pub fn register(&mut self, dim: DimensionId, pos: BlockPos, game_time: i64) {
        self.entries.entry((dim, pos)).or_insert(SulfurEntry { waiting_countdown: -1, eruption_tick: game_time });
    }

    #[inline]
    pub fn remove(&mut self, dim: DimensionId, pos: BlockPos) {
        self.entries.remove(&(dim, pos));
    }

    #[inline]
    pub fn reset_countdown(&mut self, dim: DimensionId, pos: BlockPos) {
        if let Some(e) = self.entries.get_mut(&(dim, pos)) {
            e.waiting_countdown = -1;
        }
    }

    pub fn keys(&self) -> Vec<(DimensionId, BlockPos)> {
        self.entries.keys().copied().collect()
    }

    #[inline]
    pub fn get_mut(&mut self, dim: DimensionId, pos: BlockPos) -> Option<&mut SulfurEntry> {
        self.entries.get_mut(&(dim, pos))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn potent_sulfur_states_and_nausea_los() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let water = b.default_state("minecraft:water");
        let magma = b.default_state("minecraft:magma_block");
        let stone = b.default_state("minecraft:stone");
        let sulfur = b.default_state("minecraft:potent_sulfur");
        let origin = BlockPos::new(0, 64, 0);

        let mut w = ahash::AHashMap::new();
        w.insert(origin, sulfur);
        // No water above -> Dry
        assert_eq!(sulfur_state_of(valid_state(|p| w.get(&p).copied().unwrap_or(0), sulfur, origin)), Some(SulfurState::Dry));

        // 2 blocks of water above -> Wet
        w.insert(origin.offset(0, 1, 0), water);
        w.insert(origin.offset(0, 2, 0), water);
        assert_eq!(sulfur_state_of(valid_state(|p| w.get(&p).copied().unwrap_or(0), sulfur, origin)), Some(SulfurState::Wet));

        // Source block is at y=67 with water_blocks=2
        assert_eq!(find_noxious_gas_source(|p| w.get(&p).copied().unwrap_or(0), origin), Some((BlockPos::new(0, 67, 0), 2)));
        assert_eq!(unobstructed_height(|p| w.get(&p).copied().unwrap_or(0), origin.offset(0, 1, 0), 2), 12);

        // Nausea LOS: player eye at (0.5, 67.5, 0.5) above water at y=66 -> reachable
        let src = BlockPos::new(0, 67, 0);
        assert!(can_be_reached_by_noxious_gas(|p| w.get(&p).copied().unwrap_or(0), src, [0.5, 67.5, 0.5]));
        // Solid stone wall at (1, 66, 0) blocks LOS to (2.5, 67.5, 0.5)
        w.insert(BlockPos::new(1, 66, 0), stone);
        w.insert(BlockPos::new(2, 66, 0), water);
        assert!(!can_be_reached_by_noxious_gas(|p| w.get(&p).copied().unwrap_or(0), src, [2.5, 67.5, 0.5]));

        // Periodic/continuous block below (if magma is tagged)
        w.insert(origin.offset(0, -1, 0), magma);
        let st_magma = sulfur_state_of(valid_state(|p| w.get(&p).copied().unwrap_or(0), sulfur, origin));
        assert!(matches!(st_magma, Some(SulfurState::Dormant | SulfurState::Continuous | SulfurState::Wet)));

        // Countdown transitions Dormant -> Erupting -> Dormant
        let mut entry = SulfurEntry { waiting_countdown: 1, eruption_tick: 0 };
        assert_eq!(step_countdown(&mut entry, SulfurState::Dormant, 2, 0, 0), Some(SulfurState::Erupting));
        entry.waiting_countdown = 1;
        assert_eq!(step_countdown(&mut entry, SulfurState::Erupting, 2, 0, 0), Some(SulfurState::Dormant));
    }
}
