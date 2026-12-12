//! `SpringFeature` (vanilla 26.3, `levelgen/feature/SpringFeature`): a fluid source in a rock pocket with
//! exactly `rock_count` solid neighbours (of the six faces) and `hole_count` empty ones. No random draws.
//! Records `level.scheduleTick(origin, fluid, 0)` on the `Region` so a live server flows the spring.

use super::predicate::BlockPredicate;
use super::region::Region;
use super::state::Palette;

pub struct Spring {
    /// The legacy block of the fluid state (`FluidState.createLegacyBlock()`).
    pub state: u16,
    pub requires_block_below: bool,
    pub rock_count: i32,
    pub hole_count: i32,
    /// `valid_blocks` as a block set: a predicate over the block at the position, using `matching_blocks`.
    pub valid: BlockPredicate,
}

const FACES: [(i32, i32, i32); 6] = [(-1, 0, 0), (1, 0, 0), (0, 0, -1), (0, 0, 1), (0, -1, 0), (0, 1, 0)];

impl Spring {
    /// Returns whether the source was placed.
    pub fn place(&self, region: &mut Region, origin: (i32, i32, i32)) -> bool {
        let tags = region.tags;
        if tags.is_air(self.state) {
            return false;
        }
        let (x, y, z) = origin;
        if !self.valid.test(region, x, y + 1, z) {
            return false;
        }
        let mut rock = 0;
        let mut hole = 0;
        if !region.is_live() {
            if let Some((c, idx)) = region.interior_slot(x, y, z) {
                if let (Some(below_v), Some(center_v)) = (
                    self.valid.test_state_at_origin(tags, region.block_at_slot(c, idx - 256)),
                    self.valid.test_state_at_origin(tags, region.block_at_slot(c, idx)),
                ) {
                    if self.requires_block_below && !below_v {
                        return false;
                    }
                    let center_state = region.block_at_slot(c, idx);
                    if !tags.is_air(center_state) && !center_v {
                        return false;
                    }
                    let below_state = region.block_at_slot(c, idx - 256);
                    if below_v {
                        rock += 1;
                    }
                    if tags.is_air(below_state) {
                        hole += 1;
                    }
                    for n_idx in [idx - 1, idx + 1, idx - 16, idx + 16] {
                        let s = region.block_at_slot(c, n_idx);
                        if self.valid.test_state_at_origin(tags, s).unwrap_or(false) {
                            rock += 1;
                        }
                        if tags.is_air(s) {
                            hole += 1;
                        }
                    }
                    if rock == self.rock_count && hole == self.hole_count {
                        region.set_block(x, y, z, self.state);
                        region.schedule((x, y, z), self.state);
                        return true;
                    }
                    return false;
                }
            }
        }
        let valid = |region: &Region, dx: i32, dy: i32, dz: i32| self.valid.test(region, x + dx, y + dy, z + dz);
        let below_valid = valid(region, 0, -1, 0);
        if self.requires_block_below && !below_valid {
            return false;
        }
        if !region.is_air(x, y, z) && !valid(region, 0, 0, 0) {
            return false;
        }
        if below_valid {
            rock += 1;
        }
        if region.is_air(x, y - 1, z) {
            hole += 1;
        }
        for &(dx, dy, dz) in &FACES[..4] {
            let ns = region.get_block(x + dx, y + dy, z + dz);
            if self.valid.test_state_at_origin(tags, ns).unwrap_or_else(|| valid(region, dx, dy, dz)) {
                rock += 1;
            }
            if tags.is_air(ns) {
                hole += 1;
            }
        }
        if rock == self.rock_count && hole == self.hole_count {
            region.set_block(x, y, z, self.state);
            region.schedule((x, y, z), self.state);
            return true;
        }
        false
    }
}

/// Legacy block state of a fluid state (`FluidState.createLegacyBlock()`). The configs use the source
/// fluids (`Fluids.WATER`, `Fluids.LAVA`) with `falling=true`; `FlowingFluid.getLegacyLevel` returns 0 for
/// any `isSource()` state, and the source classes return true, so the legacy block is the default state.
pub fn legacy_state(fluid_id: &str, pal: &mut Palette) -> u16 {
    let block = match fluid_id.strip_prefix("minecraft:").unwrap_or(fluid_id) {
        "water" | "flowing_water" => "minecraft:water",
        "lava" | "flowing_lava" => "minecraft:lava",
        _ => return pal.default_state("minecraft:air"),
    };
    pal.default_state(block)
}
