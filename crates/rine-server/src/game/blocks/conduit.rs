//! Vanilla 26.3 `ConduitBlockEntity`: prismarine frame check (16..42 blocks
//! inside a 3x3x3 water volume), Conduit Power range calculation, hunting target
//! selection (42+ blocks, 4.0 magic damage every 40 ticks), and ambient sounds.
//!
//! Pure leaf tracker stored in `blocks::State`; ticked via `redstone::tick_late`
//! with O(active conduits) cost and zero chunk scans.

use ahash::AHashMap;
use rine_protocol::BlockPos;
use rine_world::DimensionId;
use std::sync::OnceLock;

/// Minimum frame blocks to activate (`ConduitBlockEntity.MIN_ACTIVE_SIZE`).
pub const MIN_ACTIVE_SIZE: usize = 16;
/// Minimum frame blocks to attack hostile mobs (`ConduitBlockEntity.MIN_KILL_SIZE`).
pub const MIN_KILL_SIZE: usize = 42;
/// Hostile mob attack range (`ConduitBlockEntity.KILL_RANGE`).
pub const KILL_RANGE: f64 = 8.0;
/// Conduit Power duration in ticks (13 seconds = 260 ticks).
pub const EFFECT_DURATION_TICKS: i32 = 260;
/// Magic damage dealt to hostile targets (`ConduitBlockEntity.updateAndAttackTarget`).
pub const ATTACK_DAMAGE: f32 = 4.0;

pub const SOUND_ACTIVATE: &str = "minecraft:block.conduit.activate";
pub const SOUND_DEACTIVATE: &str = "minecraft:block.conduit.deactivate";
pub const SOUND_AMBIENT: &str = "minecraft:block.conduit.ambient";
pub const SOUND_AMBIENT_SHORT: &str = "minecraft:block.conduit.ambient.short";
pub const SOUND_ATTACK_TARGET: &str = "minecraft:block.conduit.attack.target";

struct Lut {
    conduit_block: u16,
    effect_block: Vec<bool>,
    water_state: Vec<bool>,
}

static LUT: OnceLock<Lut> = OnceLock::new();

fn lut() -> &'static Lut {
    LUT.get_or_init(|| {
        let d = rine_data::get();
        let b = &d.blocks;
        let conduit_block = b.block("minecraft:conduit").map_or(u16::MAX, |bi| bi.id as u16);
        let mut effect_block = vec![false; b.blocks.len()];
        if let Some(names) = d.registries.tag("minecraft:block", "minecraft:conduit_effect_block") {
            for n in names {
                if let Some(bi) = b.block(n) {
                    effect_block[bi.id as usize] = true;
                }
            }
        } else {
            for n in ["minecraft:prismarine", "minecraft:prismarine_bricks", "minecraft:sea_lantern", "minecraft:dark_prismarine"] {
                if let Some(bi) = b.block(n) {
                    effect_block[bi.id as usize] = true;
                }
            }
        }
        let water_state = (0..b.states.len())
            .map(|s| {
                let st = s as u16;
                b.has(st, rine_data::blocks::flag::WATER)
            })
            .collect();
        Lut { conduit_block, effect_block, water_state }
    })
}

#[inline]
pub fn is_conduit(state: u16) -> bool {
    rine_data::get().blocks.states[state as usize].block == lut().conduit_block
}

#[inline]
pub fn is_effect_block(state: u16) -> bool {
    let bid = rine_data::get().blocks.states[state as usize].block as usize;
    lut().effect_block.get(bid).copied().unwrap_or(false)
}

#[inline]
pub fn is_water_state(state: u16) -> bool {
    lut().water_state.get(state as usize).copied().unwrap_or(false)
}

/// Exact port of `ConduitBlockEntity.updateShape`:
/// 1. All 27 blocks in `[-1..=1]^3` around `pos` must contain water (`Level.isWaterAt`).
/// 2. Counts `#minecraft:conduit_effect_block` on the 3 axial rings at Chebyshev distance 2.
/// Returns `(is_active, frame_count)`.
pub fn evaluate_frame<F: Fn(BlockPos) -> u16>(get: F, pos: BlockPos) -> (bool, usize) {
    for ox in -1..=1 {
        for oy in -1..=1 {
            for oz in -1..=1 {
                if !is_water_state(get(pos.offset(ox, oy, oz))) {
                    return (false, 0);
                }
            }
        }
    }
    let mut count = 0usize;
    for ox in -2i32..=2 {
        let ax = ox.abs();
        for oy in -2i32..=2 {
            let ay = oy.abs();
            for oz in -2i32..=2 {
                let az = oz.abs();
                let outside_inner = ax > 1 || ay > 1 || az > 1;
                let on_ring = (ox == 0 && (ay == 2 || az == 2))
                    || (oy == 0 && (ax == 2 || az == 2))
                    || (oz == 0 && (ax == 2 || ay == 2));
                if outside_inner && on_ring && is_effect_block(get(pos.offset(ox, oy, oz))) {
                    count += 1;
                }
            }
        }
    }
    (count >= MIN_ACTIVE_SIZE, count)
}

/// Exact port of `ConduitBlockEntity.getRange`: `(effectBlocks.size() / 7) * 16`.
#[inline]
pub fn effect_range(frame_blocks: usize) -> i32 {
    ((frame_blocks / 7) * 16) as i32
}

/// Per-conduit runtime state (`ConduitBlockEntity`).
#[derive(Clone, Copy, Debug, Default)]
pub struct ConduitState {
    pub active: bool,
    pub hunting: bool,
    pub frame_blocks: u8,
    pub target_eid: Option<i32>,
    pub next_ambient_sound: u64,
}

/// Tracked conduits across all loaded chunks in all dimensions.
#[derive(Default)]
pub struct Tracker {
    entries: AHashMap<(DimensionId, BlockPos), ConduitState>,
}

impl Tracker {
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    pub fn register(&mut self, dim: DimensionId, pos: BlockPos) {
        self.entries.entry((dim, pos)).or_default();
    }

    #[inline]
    pub fn remove(&mut self, dim: DimensionId, pos: BlockPos) {
        self.entries.remove(&(dim, pos));
    }

    #[inline]
    pub fn get(&self, dim: DimensionId, pos: BlockPos) -> Option<&ConduitState> {
        self.entries.get(&(dim, pos))
    }

    pub fn keys(&self) -> Vec<(DimensionId, BlockPos)> {
        self.entries.keys().copied().collect()
    }

    #[inline]
    pub fn get_mut(&mut self, dim: DimensionId, pos: BlockPos) -> Option<&mut ConduitState> {
        self.entries.get_mut(&(dim, pos))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conduit_frame_16_and_42_and_range() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let water = b.default_state("minecraft:water");
        let conduit = b.with_prop(b.default_state("minecraft:conduit"), "waterlogged", "true").unwrap();
        let prismarine = b.default_state("minecraft:prismarine");
        let sea_lantern = b.default_state("minecraft:sea_lantern");
        let center = BlockPos::new(0, 64, 0);

        let mut world = ahash::AHashMap::new();
        for ox in -1..=1 {
            for oy in -1..=1 {
                for oz in -1..=1 {
                    world.insert(center.offset(ox, oy, oz), water);
                }
            }
        }
        world.insert(center, conduit);

        // No frame -> inactive
        assert_eq!(evaluate_frame(|p| world.get(&p).copied().unwrap_or(0), center), (false, 0));

        // Build 1 ring (XY ring at z=0: 16 blocks)
        for ox in -2i32..=2 {
            for oy in -2i32..=2 {
                if ox.abs() == 2 || oy.abs() == 2 {
                    world.insert(center.offset(ox, oy, 0), prismarine);
                }
            }
        }
        let (active16, cnt16) = evaluate_frame(|p| world.get(&p).copied().unwrap_or(0), center);
        assert!(active16);
        assert_eq!(cnt16, 16);
        assert_eq!(effect_range(cnt16), 32);

        // Add YZ ring (x=0) and XZ ring (y=0) -> full 42-block cage
        for oy in -2i32..=2 {
            for oz in -2i32..=2 {
                if oy.abs() == 2 || oz.abs() == 2 {
                    world.insert(center.offset(0, oy, oz), sea_lantern);
                }
            }
        }
        for ox in -2i32..=2 {
            for oz in -2i32..=2 {
                if ox.abs() == 2 || oz.abs() == 2 {
                    world.insert(center.offset(ox, 0, oz), prismarine);
                }
            }
        }
        let (active42, cnt42) = evaluate_frame(|p| world.get(&p).copied().unwrap_or(0), center);
        assert!(active42);
        assert_eq!(cnt42, 42);
        assert_eq!(effect_range(cnt42), 96);

        // Remove 1 water block inside 3x3x3 -> deactivates
        world.insert(center.offset(1, 0, 0), 0);
        let (active_dry, _) = evaluate_frame(|p| world.get(&p).copied().unwrap_or(0), center);
        assert!(!active_dry);
    }
}
