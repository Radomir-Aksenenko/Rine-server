//! Vanilla `CreakingHeartBlock` & `CreakingHeartBlockEntity` (`Paper-26.3`).
//!
//! Pure domain logic: `#pale_oak_logs` axis alignment check, `uprooted`/`dormant`/`awake`
//! transitions, distance-scaled comparator signal (0..=15), BFS `resin_clump` spread,
//! and sparse loaded-heart runtime tracking.

use super::props::{getb, getv, setb, Pr};
use super::{block_id, block_of, block_tag, default_state, is_air, Beh, Rng};
use crate::game::redstone::data::{opposite, step, DOWN, EAST, NORTH, SOUTH, UP, WEST};
use crate::game::redstone::engine::{self, fl, prio, Lvl, UPDATE_LIMIT};
use crate::game::redstone::Rs;
use ahash::{AHashMap, AHashSet};
use rine_protocol::BlockPos;
use rine_world::DimensionId;
use std::collections::VecDeque;
use std::sync::OnceLock;

pub const PLAYER_DETECTION_RANGE: f64 = 32.0;
pub const DISTANCE_CREAKING_TOO_FAR: f64 = 34.0;
pub const SOUND_HEART_SPAWN: &str = "minecraft:block.creaking_heart.spawn";
pub const SOUND_HEART_HURT: &str = "minecraft:block.creaking_heart.hurt";
pub const SOUND_CREAKING_SPAWN: &str = "minecraft:entity.creaking.spawn";
pub const SOUND_RESIN_PLACE: &str = "minecraft:block.resin.place";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HeartState {
    Uprooted,
    Dormant,
    Awake,
}

struct T {
    heart_blk: u16,
    pale_oak_logs: Vec<bool>,
    resin_clump_blk: u16,
    resin_clump_default: u16,
    water_blk: u16,
    /// Per state of `creaking_heart`: its `HeartState` and variants for (uprooted, dormant, awake).
    state_kind: Vec<Option<HeartState>>,
    state_variants: Vec<[u16; 3]>,
}

fn t() -> &'static T {
    static T_: OnceLock<T> = OnceLock::new();
    T_.get_or_init(|| {
        let d = rine_data::get();
        let b = &d.blocks;
        let heart_blk = block_id("creaking_heart");
        let n = b.states.len();
        let mut state_kind = vec![None; n];
        let mut state_variants = vec![[0u16; 3]; n];
        if (heart_blk as usize) < b.blocks.len() {
            let info = &b.blocks[heart_blk as usize];
            for s in info.min_state..info.min_state + info.state_count {
                let st = s as u16;
                let kind = match b.get_prop(st, "creaking_heart_state") {
                    Some("dormant") => HeartState::Dormant,
                    Some("awake") => HeartState::Awake,
                    _ => HeartState::Uprooted,
                };
                state_kind[st as usize] = Some(kind);
                let up = b.with_prop(st, "creaking_heart_state", "uprooted").unwrap_or(st);
                let dm = b.with_prop(st, "creaking_heart_state", "dormant").unwrap_or(st);
                let aw = b.with_prop(st, "creaking_heart_state", "awake").unwrap_or(st);
                state_variants[st as usize] = [up, dm, aw];
            }
        }
        T {
            heart_blk,
            pale_oak_logs: block_tag("pale_oak_logs"),
            resin_clump_blk: block_id("resin_clump"),
            resin_clump_default: default_state("resin_clump"),
            water_blk: block_id("water"),
            state_kind,
            state_variants,
        }
    })
}

pub fn classify(n: &str) -> Option<Beh> {
    (n == "creaking_heart").then_some(Beh::CreakingHeart)
}

#[inline]
pub fn is_creaking_heart(st: u16) -> bool {
    block_of(st) == t().heart_blk
}

#[inline]
pub fn heart_state(st: u16) -> Option<HeartState> {
    t().state_kind.get(st as usize).copied().flatten()
}

#[inline]
pub fn with_heart_state(st: u16, hs: HeartState) -> u16 {
    let idx = match hs {
        HeartState::Uprooted => 0,
        HeartState::Dormant => 1,
        HeartState::Awake => 2,
    };
    let v = t().state_variants.get(st as usize).copied().unwrap_or([st; 3])[idx];
    if v == 0 { st } else { v }
}

/// Vanilla 26.3 `EnvironmentAttributes.CREAKING_ACTIVE`: Overworld night (`12600..23401`); false in Nether/End.
#[inline]
pub fn is_creaking_active(dim: DimensionId, day_time: i64, _thundering: bool) -> bool {
    rine_world::systems::timeline::EnvironmentAttributeSystem::sample_bool(
        dim,
        day_time,
        0.0,
        0.0,
        rine_world::systems::timeline::EnvironmentAttribute::CreakingActive,
    )
}

/// Vanilla `CreakingHeartBlock.hasRequiredLogs`: both neighbors along `axis` are `#pale_oak_logs`
/// with the same `axis`.
pub fn has_required_logs<F: Fn(BlockPos) -> u16>(get: F, st: u16, pos: BlockPos) -> bool {
    let t = t();
    let ax = getv(st, Pr::Axis);
    let dirs = match rine_data::get().blocks.get_prop(st, "axis") {
        Some("x") => [WEST, EAST],
        Some("z") => [NORTH, SOUTH],
        _ => [DOWN, UP],
    };
    for d in dirs {
        let (dx, dy, dz) = step(d);
        let ns = get(pos.offset(dx, dy, dz));
        let nblk = block_of(ns) as usize;
        if !t.pale_oak_logs.get(nblk).copied().unwrap_or(false) || getv(ns, Pr::Axis) != ax {
            return false;
        }
    }
    true
}

/// Vanilla `CreakingHeartBlock.updateState`: activates an `uprooted` heart once flanked by aligned logs.
pub fn update_state_on_block<L: Lvl>(l: &L, st: u16, pos: BlockPos) -> u16 {
    if !is_creaking_heart(st) {
        return st;
    }
    if heart_state(st) == Some(HeartState::Uprooted) && has_required_logs(|q| l.get(q), st, pos) {
        let active = is_creaking_active(l.dim(), l.day_time(), l.thundering());
        with_heart_state(st, if active { HeartState::Awake } else { HeartState::Dormant })
    } else {
        st
    }
}

/// Vanilla `CreakingHeartBlockEntity.updateCreakingState`: full state transition during serverTick.
pub fn update_state_on_tick<F: Fn(BlockPos) -> u16>(
    get: F,
    st: u16,
    pos: BlockPos,
    active_time: bool,
    has_protector: bool,
) -> u16 {
    if !has_required_logs(get, st, pos) && !has_protector {
        return with_heart_state(st, HeartState::Uprooted);
    }
    with_heart_state(st, if active_time { HeartState::Awake } else { HeartState::Dormant })
}

pub fn placement<L: Lvl>(l: &L, st: u16, pos: BlockPos) -> u16 {
    update_state_on_block(l, st, pos)
}

pub fn update_shape<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) -> u16 {
    engine::schedule(rs, l, pos, t().heart_blk, 1, prio::NORMAL);
    st
}

pub fn tick<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    let next = update_state_on_block(l, st, pos);
    if next != st {
        engine::set_block(rs, l, pos, next, fl::ALL, UPDATE_LIMIT);
    }
}

/// Vanilla `CreakingHeartBlockEntity.computeAnalogOutputSignal`:
/// `15 - floor(clamp(dist, 0..32) / 32 * 15)` when bound to a live creaking, else 0.
#[inline]
pub fn compute_analog_signal(heart_pos: BlockPos, creaking_pos: Option<[f64; 3]>) -> u8 {
    let Some(cp) = creaking_pos else { return 0 };
    let dx = cp[0] - (heart_pos.x as f64 + 0.5);
    let dy = cp[1] - (heart_pos.y as f64);
    let dz = cp[2] - (heart_pos.z as f64 + 0.5);
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    let scaled = dist.clamp(0.0, 32.0) / 32.0;
    15u8.saturating_sub((scaled * 15.0).floor() as u8)
}

fn face_pr(d: u8) -> Pr {
    match d {
        DOWN => Pr::Down,
        UP => Pr::Up,
        NORTH => Pr::North,
        SOUTH => Pr::South,
        WEST => Pr::West,
        _ => Pr::East,
    }
}

fn shuffled_dirs(rng: &mut Rng) -> [u8; 6] {
    let mut dirs = [DOWN, UP, NORTH, SOUTH, WEST, EAST];
    for i in (2..=6usize).rev() {
        let j = rng.next_int(i as i32) as usize;
        dirs.swap(i - 1, j);
    }
    dirs
}

/// Vanilla `CreakingHeartBlockEntity.spreadResin`: BFS depth <= 2, max 64 nodes
/// over `#pale_oak_logs`, placing one `resin_clump` face adjacent to a pale oak log.
pub fn spread_resin<FG, FS>(get: FG, mut set: FS, origin: BlockPos, rng: &mut Rng) -> Option<BlockPos>
where
    FG: Fn(BlockPos) -> u16,
    FS: FnMut(BlockPos, u16),
{
    let t = t();
    let mut visited = AHashSet::new();
    let mut queue = VecDeque::new();
    visited.insert(origin);
    queue.push_back((origin, 0u8));
    let mut visited_count = 0usize;

    while let Some((pos, depth)) = queue.pop_front() {
        visited_count += 1;
        if visited_count > 64 {
            break;
        }
        let st = get(pos);
        if t.pale_oak_logs.get(block_of(st) as usize).copied().unwrap_or(false) {
            for d in shuffled_dirs(rng) {
                let (dx, dy, dz) = step(d);
                let np = pos.offset(dx, dy, dz);
                let mut nst = get(np);
                let opp = opposite(d);
                if is_air(nst) {
                    nst = t.resin_clump_default;
                } else if block_of(nst) == t.water_blk && super::props::geti(nst, Pr::Level) == 0 {
                    nst = setb(t.resin_clump_default, Pr::Waterlogged, true);
                }
                if block_of(nst) == t.resin_clump_blk && !getb(nst, face_pr(opp)) {
                    let placed = setb(nst, face_pr(opp), true);
                    set(np, placed);
                    return Some(np);
                }
            }
        }
        if depth < 2 {
            for d in shuffled_dirs(rng) {
                let (dx, dy, dz) = step(d);
                let np = pos.offset(dx, dy, dz);
                if t.pale_oak_logs.get(block_of(get(np)) as usize).copied().unwrap_or(false) && visited.insert(np) {
                    queue.push_back((np, depth + 1));
                }
            }
        }
    }
    None
}

/// Per-instance runtime state of a loaded `CreakingHeartBlockEntity`.
#[derive(Clone, Copy, Debug, Default)]
pub struct HeartRuntime {
    pub creaking_eid: Option<i32>,
    pub ticker: i32,
    pub emitter: i32,
    pub output_signal: u8,
}

/// Sparse tracker for loaded `CreakingHeartBlockEntity` positions across dimensions.
#[derive(Default)]
pub struct Tracker {
    entries: AHashMap<(DimensionId, BlockPos), HeartRuntime>,
}

impl Tracker {
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    pub fn track(&mut self, dim: DimensionId, pos: BlockPos) {
        self.entries.entry((dim, pos)).or_default();
    }

    #[inline]
    pub fn remove(&mut self, dim: DimensionId, pos: BlockPos) -> Option<HeartRuntime> {
        self.entries.remove(&(dim, pos))
    }

    #[inline]
    pub fn get(&self, dim: DimensionId, pos: BlockPos) -> Option<&HeartRuntime> {
        self.entries.get(&(dim, pos))
    }

    #[inline]
    pub fn get_mut(&mut self, dim: DimensionId, pos: BlockPos) -> Option<&mut HeartRuntime> {
        self.entries.get_mut(&(dim, pos))
    }

    #[inline]
    pub fn signal(&self, dim: DimensionId, pos: BlockPos) -> u8 {
        self.entries.get(&(dim, pos)).map_or(0, |h| h.output_signal)
    }

    pub fn keys(&self) -> Vec<(DimensionId, BlockPos)> {
        self.entries.keys().copied().collect()
    }

    pub fn find_by_creaking(&self, dim: DimensionId, eid: i32) -> Option<BlockPos> {
        self.entries
            .iter()
            .find(|((d, _), h)| *d == dim && h.creaking_eid == Some(eid))
            .map(|((_, p), _)| *p)
    }
}

#[cfg(test)]
mod tests {
    use super::super::testw::World as TW;
    use super::*;

    fn p(x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos::new(x, y, z)
    }

    #[test]
    fn heart_activates_between_aligned_pale_oak_logs_and_computes_comparator_and_resin() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let heart = b.parse_state("minecraft:creaking_heart[axis=y,creaking_heart_state=uprooted,natural=false]").unwrap();
        let log_y = b.parse_state("minecraft:pale_oak_log[axis=y]").unwrap();
        let log_x = b.parse_state("minecraft:pale_oak_log[axis=x]").unwrap();
        let pos = p(0, 64, 0);

        let mut w = TW::new();
        w.put(pos, heart);
        w.put(p(0, 63, 0), log_y);
        w.put(p(0, 65, 0), log_x); // wrong axis
        assert!(!has_required_logs(|q| w.get(q), heart, pos));

        w.put(p(0, 65, 0), log_y); // matching axis
        assert!(has_required_logs(|q| w.get(q), heart, pos));

        // Night time -> awake; day time -> dormant
        let awake = update_state_on_tick(|q| w.get(q), heart, pos, true, false);
        assert_eq!(heart_state(awake), Some(HeartState::Awake));
        let dormant = update_state_on_tick(|q| w.get(q), awake, pos, false, false);
        assert_eq!(heart_state(dormant), Some(HeartState::Dormant));

        // Comparator signal scales from 15 (dist 0) down to 0 (dist >= 32)
        assert_eq!(compute_analog_signal(pos, None), 0);
        assert_eq!(compute_analog_signal(pos, Some([0.5, 64.0, 0.5])), 15);
        assert_eq!(compute_analog_signal(pos, Some([16.5, 64.0, 0.5])), 8);
        assert_eq!(compute_analog_signal(pos, Some([32.5, 64.0, 0.5])), 0);

        // Spread resin onto adjacent air next to pale_oak_log
        let mut rng = Rng::new(42);
        let mut placed_at = None;
        let res = spread_resin(|q| w.get(q), |np, nst| { placed_at = Some((np, nst)); }, pos, &mut rng);
        assert!(res.is_some(), "spread_resin must place resin_clump next to pale_oak_log");
        let (rp, rstate) = placed_at.unwrap();
        w.put(rp, rstate);
        assert_eq!(block_of(w.get(rp)), block_id("resin_clump"));
    }
}
