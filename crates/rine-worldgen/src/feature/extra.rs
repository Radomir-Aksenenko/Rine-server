//! Additional vanilla 26.3 worldgen features:
//! `ScatteredOreFeature`, `ReplaceBlockFeature`, `ReplaceBlobsFeature`, `DeltaFeature`,
//! `BlockPileFeature`, `FillLayerFeature`, `VoidStartPlatformFeature`, `EndIslandFeature`,
//! `EndPlatformFeature`, `EndPodiumFeature`, `EndGatewayFeature`, `ChorusPlantFeature`,
//! and `BonusChestFeature`.

use serde_json::Value;

use super::block_entity::BlockEntityData;
use super::heightmap::Kind as HmKind;
use super::ore::Target;
use super::placement::{parse_int_provider, sample_int, IntProvider};
use super::predicate::{self, BlockPredicate};
use super::region::{Pos, Region};
use super::rng::WorldgenRng;
use super::shape::DIRECTIONS;
use super::state::Palette;
use super::state_provider::{self, StateProvider};
use crate::random::{Legacy, Rng};

/// Horizontal directions in vanilla `Direction.Plane.HORIZONTAL` order: N, E, S, W.
const HORIZONTAL: [(i32, i32); 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)];
const HORIZONTAL_NAMES: [&str; 4] = ["north", "east", "south", "west"];

/// Parses a JSON bool or SNBT byte (`0`/`1`) as a bool.
#[inline]
fn json_bool(v: &Value) -> Option<bool> {
    v.as_bool().or_else(|| v.as_i64().map(|n| n != 0))
}

/// Java `Math.round(float)`: rounds half towards +infinity.
#[inline]
fn java_round_f32(v: f32) -> i32 {
    (v + 0.5).floor() as i32
}

/// Exact vanilla `BlockPos.withinBoxByManhattanDistance` bounded by `max_depth`.
/// Zero allocations; visits positions in identical order to `BlockPos.manhattanOrdered`.
#[inline]
fn for_each_manhattan(origin: Pos, reach_x: i32, reach_y: i32, reach_z: i32, max_depth: i32, mut f: impl FnMut(Pos)) {
    let (ox, oy, oz) = origin;
    let limit = max_depth.min(reach_x + reach_y + reach_z);
    for depth in 0..=limit {
        let max_x = reach_x.min(depth);
        for x in -max_x..=max_x {
            let max_y = reach_y.min(depth - x.abs());
            for y in -max_y..=max_y {
                let zz = depth - x.abs() - y.abs();
                if zz <= reach_z {
                    f((ox + x, oy + y, oz + zz));
                    if zz != 0 {
                        f((ox + x, oy + y, oz - zz));
                    }
                }
            }
        }
    }
}

/// Vanilla `ScatteredOreFeature` (`minecraft:scattered_ore`).
#[derive(Clone, Debug)]
pub struct ScatteredOre {
    pub targets: Vec<Target>,
    pub size: i32,
    pub discard_chance_on_air_exposure: f32,
}

impl ScatteredOre {
    /// `ScatteredOreFeature.place`. Always returns `true`.
    pub fn place(&self, region: &mut Region, rng: &mut WorldgenRng, origin: Pos) -> bool {
        let tries = rng.next_int_bound(self.size + 1);
        let (ox, oy, oz) = origin;
        for i in 0..tries {
            let max_dist = i.min(7) as f32;
            let xd = java_round_f32((rng.next_float() - rng.next_float()) * max_dist);
            let yd = java_round_f32((rng.next_float() - rng.next_float()) * max_dist);
            let zd = java_round_f32((rng.next_float() - rng.next_float()) * max_dist);
            let (tx, ty, tz) = (ox + xd, oy + yd, oz + zd);
            if !region.ensure_can_write(tx, ty, tz) || region.outside_build_height(ty) {
                continue;
            }
            let state = region.get_block(tx, ty, tz);
            for target in &self.targets {
                if target.test.test(state, ty, rng, region.tags)
                    && (self.should_skip_air_check(rng) || !region.is_adjacent_to_air(tx, ty, tz))
                {
                    region.write((tx, ty, tz), target.state, 2);
                    break;
                }
            }
        }
        true
    }

    #[inline]
    fn should_skip_air_check(&self, rng: &mut WorldgenRng) -> bool {
        let d = self.discard_chance_on_air_exposure;
        d <= 0.0 || (!(d >= 1.0) && rng.next_float() >= d)
    }
}

/// Vanilla `ReplaceBlockFeature` (`minecraft:replace_single_block`).
#[derive(Clone, Debug)]
pub struct ReplaceBlock {
    pub targets: Vec<Target>,
}

impl ReplaceBlock {
    /// `ReplaceBlockFeature.place`. Always returns `true`.
    pub fn place(&self, region: &mut Region, rng: &mut WorldgenRng, origin: Pos) -> bool {
        let (ox, oy, oz) = origin;
        let state = region.get_block(ox, oy, oz);
        for target in &self.targets {
            if target.test.test(state, oy, rng, region.tags) {
                region.write(origin, target.state, 2);
                break;
            }
        }
        true
    }
}

/// Vanilla `ReplaceBlobsFeature` (`minecraft:netherrack_replace_blobs`).
#[derive(Clone, Debug)]
pub struct ReplaceBlobs {
    target_block: u16,
    replace_state: u16,
    radius: IntProvider,
}

impl ReplaceBlobs {
    pub(super) fn compile(cfg: &Value, pal: &mut Palette) -> Result<Self, String> {
        let target_state = state_provider::state_of(&cfg["target"], pal)?;
        let target_block = pal.block_of()[target_state as usize];
        let replace_state = state_provider::state_of(&cfg["state"], pal)?;
        let radius = parse_int_provider(&cfg["radius"])?;
        Ok(Self { target_block, replace_state, radius })
    }

    /// `ReplaceBlobsFeature.place`.
    pub fn place(&self, region: &mut Region, rng: &mut WorldgenRng, origin: Pos) -> bool {
        let min_y_plus_1 = region.min_y() + 1;
        let max_y = region.max_y();
        let mut cy = origin.1.clamp(min_y_plus_1, max_y);
        let mut found = None;
        while cy > min_y_plus_1 {
            if region.tags.is_block(region.get_block(origin.0, cy, origin.2), self.target_block) {
                found = Some((origin.0, cy, origin.2));
                break;
            }
            cy -= 1;
        }
        let Some(center) = found else { return false };

        let rx = sample_int(&self.radius, rng);
        let ry = sample_int(&self.radius, rng);
        let rz = sample_int(&self.radius, rng);
        let max_r = rx.max(ry).max(rz);
        let mut replaced_any = false;
        for_each_manhattan(center, rx, ry, rz, max_r, |p| {
            if region.tags.is_block(region.get_block(p.0, p.1, p.2), self.target_block) {
                region.write(p, self.replace_state, 3);
                replaced_any = true;
            }
        });
        replaced_any
    }
}

/// Vanilla `DeltaFeature` (`minecraft:delta_feature`).
#[derive(Clone, Debug)]
pub struct Delta {
    contents: u16,
    contents_block: u16,
    rim: u16,
    size: IntProvider,
    rim_size: IntProvider,
    cannot_replace: [u16; 7],
}

impl Delta {
    pub(super) fn compile(cfg: &Value, pal: &mut Palette) -> Result<Self, String> {
        let contents = state_provider::state_of(&cfg["contents"], pal)?;
        let contents_block = pal.block_of()[contents as usize];
        let rim = state_provider::state_of(&cfg["rim"], pal)?;
        let size = parse_int_provider(&cfg["size"])?;
        let rim_size = parse_int_provider(&cfg["rim_size"])?;
        let cannot_replace = [
            pal.block("minecraft:bedrock"),
            pal.block("minecraft:nether_bricks"),
            pal.block("minecraft:nether_brick_fence"),
            pal.block("minecraft:nether_brick_stairs"),
            pal.block("minecraft:nether_wart"),
            pal.block("minecraft:chest"),
            pal.block("minecraft:spawner"),
        ];
        Ok(Self { contents, contents_block, rim, size, rim_size, cannot_replace })
    }

    /// `DeltaFeature.place`.
    pub fn place(&self, region: &mut Region, rng: &mut WorldgenRng, origin: Pos) -> bool {
        let mut any_placed = false;
        let spawn_rim = rng.next_double() < 0.9;
        let rim_x = if spawn_rim { sample_int(&self.rim_size, rng) } else { 0 };
        let rim_z = if spawn_rim { sample_int(&self.rim_size, rng) } else { 0 };
        let has_rim = spawn_rim && rim_x != 0 && rim_z != 0;
        let rx = sample_int(&self.size, rng);
        let rz = sample_int(&self.size, rng);
        let limit = rx.max(rz);

        for_each_manhattan(origin, rx, 0, rz, limit, |pos| {
            if self.is_clear(region, pos) {
                if has_rim {
                    any_placed = true;
                    region.write(pos, self.rim, 3);
                }
                let offset = (pos.0 + rim_x, pos.1, pos.2 + rim_z);
                if self.is_clear(region, offset) {
                    any_placed = true;
                    region.write(offset, self.contents, 3);
                }
            }
        });
        any_placed
    }

    #[inline]
    fn is_clear(&self, region: &Region, (x, y, z): Pos) -> bool {
        let state = region.get_block(x, y, z);
        let blk = region.tags.block_of(state);
        if blk == self.contents_block || self.cannot_replace.contains(&blk) {
            return false;
        }
        for (dx, dy, dz) in DIRECTIONS {
            let is_air = region.is_air(x + dx, y + dy, z + dz);
            if (is_air && dy != 1) || (!is_air && dy == 1) {
                return false;
            }
        }
        true
    }
}

/// Vanilla `BlockPileFeature` (`minecraft:block_pile`).
#[derive(Clone, Debug)]
pub struct BlockPile {
    provider: StateProvider,
    dirt_path_block: u16,
}

impl BlockPile {
    pub(super) fn compile(provider_val: &Value, tag_names: &[String], pal: &mut Palette) -> Result<Self, String> {
        let provider = state_provider::parse(provider_val, tag_names, pal)?;
        let dirt_path_block = pal.block("minecraft:dirt_path");
        Ok(Self { provider, dirt_path_block })
    }

    /// `BlockPileFeature.place`.
    pub fn place(&self, region: &mut Region, rng: &mut WorldgenRng, origin: Pos) -> bool {
        let (ox, oy, oz) = origin;
        if oy < region.min_y() + 5 {
            return false;
        }
        let xr = 2 + rng.next_int_bound(2);
        let zr = 2 + rng.next_int_bound(2);
        // Exact BlockPos.betweenClosed iteration order: z outer, y middle, x inner.
        for z in oz - zr..=oz + zr {
            for y in oy..=oy + 1 {
                for x in ox - xr..=ox + xr {
                    let xd = ox - x;
                    let zd = oz - z;
                    let d2 = (xd * xd + zd * zd) as f32;
                    if d2 <= rng.next_float() * 10.0 - rng.next_float() * 6.0 {
                        self.try_place_block(region, rng, (x, y, z));
                    } else if rng.next_float() < 0.031 {
                        self.try_place_block(region, rng, (x, y, z));
                    }
                }
            }
        }
        true
    }

    #[inline]
    fn try_place_block(&self, region: &mut Region, rng: &mut WorldgenRng, (x, y, z): Pos) {
        if !region.is_air(x, y, z) {
            return;
        }
        let below = region.get_block(x, y - 1, z);
        let may_place = if region.tags.is_block(below, self.dirt_path_block) {
            rng.next_bool()
        } else {
            region.tags.collision_full_up(below)
        };
        if may_place {
            let state = self.provider.get(region, rng, x, y, z);
            region.write((x, y, z), state, 0);
        }
    }
}

/// Vanilla `FillLayerFeature` (`minecraft:fill_layer`).
#[derive(Clone, Debug)]
pub struct FillLayer {
    height: i32,
    state: u16,
}

impl FillLayer {
    pub(super) fn from_parts(height: i32, state: u16) -> Self {
        Self { height, state }
    }

    pub(super) fn compile(cfg: &Value, pal: &mut Palette) -> Result<Self, String> {
        let height = cfg["height"].as_i64().ok_or("fill_layer height")? as i32;
        let state = state_provider::state_of(&cfg["state"], pal)?;
        Ok(Self { height, state })
    }

    /// `FillLayerFeature.place`. Always returns `true`.
    pub fn place(&self, region: &mut Region, origin: Pos) -> bool {
        let y = region.min_y() + self.height;
        for dx in 0..16 {
            for dz in 0..16 {
                let (x, z) = (origin.0 + dx, origin.2 + dz);
                if region.is_air(x, y, z) {
                    region.write((x, y, z), self.state, 2);
                }
            }
        }
        true
    }
}

/// Vanilla `VoidStartPlatformFeature` (`minecraft:void_start_platform`).
#[derive(Clone, Copy, Debug)]
pub struct VoidStartPlatform {
    stone: u16,
    cobblestone: u16,
}

impl VoidStartPlatform {
    pub(super) fn compile(pal: &mut Palette) -> Self {
        Self {
            stone: pal.default_state("minecraft:stone"),
            cobblestone: pal.default_state("minecraft:cobblestone"),
        }
    }

    /// `VoidStartPlatformFeature.place`. Always returns `true`.
    pub fn place(&self, region: &mut Region, origin: Pos) -> bool {
        let cx = origin.0.div_euclid(16);
        let cz = origin.2.div_euclid(16);
        if cx.abs().max(cz.abs()) > 1 {
            return true;
        }
        let py = origin.1 + 3;
        let min_x = cx * 16;
        let min_z = cz * 16;
        for z in min_z..=min_z + 15 {
            for x in min_x..=min_x + 15 {
                if (8 - x).abs().max((8 - z).abs()) <= 16 {
                    let st = if x == 8 && z == 8 { self.cobblestone } else { self.stone };
                    region.write((x, py, z), st, 2);
                }
            }
        }
        true
    }
}

/// Vanilla `EndIslandFeature` (`minecraft:end_island`).
#[derive(Clone, Copy, Debug)]
pub struct EndIsland {
    end_stone: u16,
}

impl EndIsland {
    pub(super) fn compile(pal: &mut Palette) -> Self {
        Self { end_stone: pal.default_state("minecraft:end_stone") }
    }

    /// `EndIslandFeature.place`. Always returns `true`.
    pub fn place(&self, region: &mut Region, rng: &mut WorldgenRng, origin: Pos) -> bool {
        let mut size = rng.next_int_bound(3) as f32 + 4.0;
        let mut y = 0;
        while size > 0.5 {
            let min_c = (-size).floor() as i32;
            let max_c = size.ceil() as i32;
            let limit = (size + 1.0) * (size + 1.0);
            for x in min_c..=max_c {
                for z in min_c..=max_c {
                    if ((x * x + z * z) as f32) <= limit {
                        region.write((origin.0 + x, origin.1 + y, origin.2 + z), self.end_stone, 3);
                    }
                }
            }
            size -= rng.next_int_bound(2) as f32 + 0.5;
            y -= 1;
        }
        true
    }
}

/// Vanilla `EndPlatformFeature` (`minecraft:end_platform`).
#[derive(Clone, Copy, Debug)]
pub struct EndPlatform {
    obsidian: u16,
    obsidian_block: u16,
    air: u16,
    air_block: u16,
}

impl EndPlatform {
    pub(super) fn compile(pal: &mut Palette) -> Self {
        Self {
            obsidian: pal.default_state("minecraft:obsidian"),
            obsidian_block: pal.block("minecraft:obsidian"),
            air: pal.default_state("minecraft:air"),
            air_block: pal.block("minecraft:air"),
        }
    }

    /// `EndPlatformFeature.place`. Always returns `true`.
    pub fn place(&self, region: &mut Region, origin: Pos) -> bool {
        for dz in -2..=2 {
            for dx in -2..=2 {
                for dy in -1..3 {
                    let pos = (origin.0 + dx, origin.1 + dy, origin.2 + dz);
                    let (state, block) = if dy == -1 { (self.obsidian, self.obsidian_block) } else { (self.air, self.air_block) };
                    if !region.tags.is_block(region.get_block(pos.0, pos.1, pos.2), block) {
                        region.write(pos, state, 3);
                    }
                }
            }
        }
        true
    }
}

/// Vanilla `EndPodiumFeature` (`minecraft:end_podium`).
#[derive(Clone, Copy, Debug)]
pub struct EndPodium {
    active: bool,
    bedrock: u16,
    end_stone: u16,
    end_stone_block: u16,
    end_portal: u16,
    end_portal_block: u16,
    air: u16,
    air_block: u16,
    wall_torches: [u16; 4],
}

impl EndPodium {
    pub(super) fn compile(cfg: &Value, pal: &mut Palette) -> Self {
        let active = json_bool(&cfg["active"]).unwrap_or(false);
        let wall_torches = HORIZONTAL_NAMES.map(|f| pal.state_from_parts("minecraft:wall_torch", &[("facing", f)]));
        Self {
            active,
            bedrock: pal.default_state("minecraft:bedrock"),
            end_stone: pal.default_state("minecraft:end_stone"),
            end_stone_block: pal.block("minecraft:end_stone"),
            end_portal: pal.default_state("minecraft:end_portal"),
            end_portal_block: pal.block("minecraft:end_portal"),
            air: pal.default_state("minecraft:air"),
            air_block: pal.block("minecraft:air"),
            wall_torches,
        }
    }

    /// `EndPodiumFeature.place`. Always returns `true`.
    pub fn place(&self, region: &mut Region, origin: Pos) -> bool {
        let (ox, oy, oz) = origin;
        for dz in -4..=4 {
            for dy in -1..=32 {
                for dx in -4..=4 {
                    let d2 = dx * dx + dy * dy + dz * dz;
                    // closerThan(2.5) -> d2 < 6.25 -> d2 <= 6; closerThan(3.5) -> d2 < 12.25 -> d2 <= 12.
                    let inside_rim = d2 <= 6;
                    if !inside_rim && d2 > 12 {
                        continue;
                    }
                    let pos = (ox + dx, oy + dy, oz + dz);
                    if dy < 0 {
                        if inside_rim {
                            region.write(pos, self.bedrock, 3);
                        } else if self.active {
                            self.drop_and_set(region, pos, self.end_stone, self.end_stone_block);
                        } else {
                            region.write(pos, self.end_stone, 3);
                        }
                    } else if dy > 0 {
                        if self.active {
                            self.drop_and_set(region, pos, self.air, self.air_block);
                        } else {
                            region.write(pos, self.air, 3);
                        }
                    } else if !inside_rim {
                        region.write(pos, self.bedrock, 3);
                    } else if self.active {
                        self.drop_and_set(region, pos, self.end_portal, self.end_portal_block);
                    } else {
                        region.write(pos, self.air, 3);
                    }
                }
            }
        }
        for dy in 0..4 {
            region.write((ox, oy + dy, oz), self.bedrock, 3);
        }
        for (i, (dx, dz)) in HORIZONTAL.iter().enumerate() {
            region.write((ox + dx, oy + 2, oz + dz), self.wall_torches[i], 3);
        }
        true
    }

    #[inline]
    fn drop_and_set(&self, region: &mut Region, pos: Pos, state: u16, block: u16) {
        if !region.tags.is_block(region.get_block(pos.0, pos.1, pos.2), block) {
            region.destroy(pos, self.air);
            region.write(pos, state, 3);
        }
    }
}

/// Vanilla `EndGatewayFeature` (`minecraft:end_gateway`).
#[derive(Clone, Copy, Debug)]
pub struct EndGateway {
    exit: Option<[i32; 3]>,
    exact: bool,
    end_gateway: u16,
    bedrock: u16,
    air: u16,
}

impl EndGateway {
    pub(super) fn compile(cfg: &Value, pal: &mut Palette) -> Self {
        let exit = cfg.get("exit").and_then(Value::as_array).filter(|a| a.len() == 3).and_then(|a| {
            Some([a[0].as_i64()? as i32, a[1].as_i64()? as i32, a[2].as_i64()? as i32])
        });
        let exact = json_bool(&cfg["exact"]).unwrap_or(false);
        Self {
            exit,
            exact,
            end_gateway: pal.default_state("minecraft:end_gateway"),
            bedrock: pal.default_state("minecraft:bedrock"),
            air: pal.default_state("minecraft:air"),
        }
    }

    /// `EndGatewayFeature.place`. Always returns `true`.
    pub fn place(&self, region: &mut Region, origin: Pos) -> bool {
        let (ox, oy, oz) = origin;
        for dz in -1..=1 {
            for dy in -2..=2 {
                for dx in -1..=1 {
                    let pos = (ox + dx, oy + dy, oz + dz);
                    let same_x = dx == 0;
                    let same_y = dy == 0;
                    let same_z = dz == 0;
                    let end = dy.abs() == 2;
                    if same_x && same_y && same_z {
                        region.write(pos, self.end_gateway, 3);
                        if let Some(exit) = self.exit {
                            region.record_block_entity(pos, "minecraft:end_gateway", BlockEntityData::EndGateway { exit, exact: self.exact });
                        }
                    } else if same_y {
                        region.write(pos, self.air, 3);
                    } else if (end && same_x && same_z) || ((same_x || same_z) && !end) {
                        region.write(pos, self.bedrock, 3);
                    } else {
                        region.write(pos, self.air, 3);
                    }
                }
            }
        }
        true
    }
}

/// Vanilla `ChorusPlantFeature` (`minecraft:chorus_plant`) + `ChorusFlowerBlock.generatePlant`.
#[derive(Clone, Debug)]
pub struct ChorusPlant {
    /// Precomputed 64-entry connection LUT indexed by `(down | up<<1 | north<<2 | east<<3 | south<<4 | west<<5)`.
    plant_states: [u16; 64],
    plant_block: u16,
    flower_block: u16,
    flower_age5: u16,
    end_stone_block: u16,
}

impl ChorusPlant {
    pub(super) fn compile(pal: &mut Palette) -> Self {
        let mut plant_states = [0u16; 64];
        for mask in 0..64usize {
            let b = |bit: usize| if (mask & (1 << bit)) != 0 { "true" } else { "false" };
            plant_states[mask] = pal.state_from_parts(
                "minecraft:chorus_plant",
                &[
                    ("down", b(0)),
                    ("east", b(3)),
                    ("north", b(2)),
                    ("south", b(4)),
                    ("up", b(1)),
                    ("west", b(5)),
                ],
            );
        }
        Self {
            plant_states,
            plant_block: pal.block("minecraft:chorus_plant"),
            flower_block: pal.block("minecraft:chorus_flower"),
            flower_age5: pal.state_from_parts("minecraft:chorus_flower", &[("age", "5")]),
            end_stone_block: pal.block("minecraft:end_stone"),
        }
    }

    /// `ChorusPlantFeature.place`.
    pub fn place(&self, region: &mut Region, rng: &mut WorldgenRng, origin: Pos) -> bool {
        if !region.is_air(origin.0, origin.1, origin.2) {
            return false;
        }
        if !region.tags.is_block(region.get_block(origin.0, origin.1 - 1, origin.2), self.end_stone_block) {
            return false;
        }
        let st = self.state_with_connections(region, origin);
        region.write(origin, st, 2);
        self.grow_recursive(region, origin, rng, origin, 8, 0);
        true
    }

    fn grow_recursive(&self, region: &mut Region, current: Pos, rng: &mut WorldgenRng, start: Pos, max_spread: i32, depth: i32) {
        let mut height = rng.next_int_bound(4) + 1;
        if depth == 0 {
            height += 1;
        }
        for i in 0..height {
            let target = (current.0, current.1 + i + 1, current.2);
            if !self.all_neighbors_empty(region, target, None) {
                return;
            }
            let st_t = self.state_with_connections(region, target);
            region.write(target, st_t, 2);
            let below = (target.0, target.1 - 1, target.2);
            let st_b = self.state_with_connections(region, below);
            region.write(below, st_b, 2);
        }

        let mut placed_stem = false;
        if depth < 4 {
            let mut stems = rng.next_int_bound(4);
            if depth == 0 {
                stems += 1;
            }
            for _ in 0..stems {
                let dir_idx = rng.next_int_bound(4) as usize;
                let (dx, dz) = HORIZONTAL[dir_idx];
                let opp = (dir_idx + 2) & 3;
                let target = (current.0 + dx, current.1 + height, current.2 + dz);
                if (target.0 - start.0).abs() < max_spread
                    && (target.2 - start.2).abs() < max_spread
                    && region.is_air(target.0, target.1, target.2)
                    && region.is_air(target.0, target.1 - 1, target.2)
                    && self.all_neighbors_empty(region, target, Some(opp))
                {
                    placed_stem = true;
                    let st_t = self.state_with_connections(region, target);
                    region.write(target, st_t, 2);
                    let back = (target.0 - dx, target.1, target.2 - dz);
                    let st_back = self.state_with_connections(region, back);
                    region.write(back, st_back, 2);
                    self.grow_recursive(region, target, rng, start, max_spread, depth + 1);
                }
            }
        }
        if !placed_stem {
            region.write((current.0, current.1 + height, current.2), self.flower_age5, 2);
        }
    }

    #[inline]
    fn all_neighbors_empty(&self, region: &Region, (x, y, z): Pos, ignore: Option<usize>) -> bool {
        for (i, &(dx, dz)) in HORIZONTAL.iter().enumerate() {
            if ignore != Some(i) && !region.is_air(x + dx, y, z + dz) {
                return false;
            }
        }
        true
    }

    #[inline]
    fn connects(&self, region: &Region, (x, y, z): Pos, allow_ground: bool) -> bool {
        let blk = region.tags.block_of(region.get_block(x, y, z));
        blk == self.plant_block || blk == self.flower_block || (allow_ground && blk == self.end_stone_block)
    }

    #[inline]
    fn state_with_connections(&self, region: &Region, (x, y, z): Pos) -> u16 {
        let mut mask = 0usize;
        if self.connects(region, (x, y - 1, z), true) { mask |= 1; }
        if self.connects(region, (x, y + 1, z), false) { mask |= 2; }
        if self.connects(region, (x, y, z - 1), false) { mask |= 4; }
        if self.connects(region, (x + 1, y, z), false) { mask |= 8; }
        if self.connects(region, (x, y, z + 1), false) { mask |= 16; }
        if self.connects(region, (x - 1, y, z), false) { mask |= 32; }
        self.plant_states[mask]
    }
}

/// Vanilla `BonusChestFeature` (`minecraft:bonus_chest`).
#[derive(Clone, Copy, Debug)]
pub struct BonusChest {
    chest: u16,
    torch: u16,
}

impl BonusChest {
    pub(super) fn compile(pal: &mut Palette) -> Self {
        Self {
            chest: pal.default_state("minecraft:chest"),
            torch: pal.default_state("minecraft:torch"),
        }
    }

    /// `BonusChestFeature.place`.
    pub fn place(&self, region: &mut Region, rng: &mut WorldgenRng, origin: Pos) -> bool {
        let min_x = origin.0.div_euclid(16) * 16;
        let min_z = origin.2.div_euclid(16) * 16;
        let mut xs: [i32; 16] = std::array::from_fn(|i| min_x + i as i32);
        let mut zs: [i32; 16] = std::array::from_fn(|i| min_z + i as i32);
        // Exact Util.shuffle Fisher-Yates order on stack arrays (zero heap allocation).
        for i in (2..=16).rev() {
            xs.swap(i - 1, rng.next_int_bound(i as i32) as usize);
        }
        for i in (2..=16).rev() {
            zs.swap(i - 1, rng.next_int_bound(i as i32) as usize);
        }
        for x in xs {
            for z in zs {
                let y = region.height_of(HmKind::MotionBlockingNoLeaves, x, z);
                let st = region.get_block(x, y, z);
                if region.tags.is_air(st) || !region.tags.full_collision(st) {
                    let chest_pos = (x, y, z);
                    region.write(chest_pos, self.chest, 2);
                    region.record_block_entity(
                        chest_pos,
                        "minecraft:chest",
                        BlockEntityData::Loot {
                            table: "minecraft:chests/spawn_bonus_chest".into(),
                            seed: rng.next_long(),
                        },
                    );
                    for (dx, dz) in HORIZONTAL {
                        let tp = (x + dx, y, z + dz);
                        let below = region.get_block(tp.0, tp.1 - 1, tp.2);
                        if region.tags.collision_full_up(below) {
                            region.write(tp, self.torch, 2);
                        }
                    }
                    return true;
                }
            }
        }
        false
    }
}

/// One obsidian pillar specification (`EndSpikeFeature.EndSpike`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EndSpikeSpec {
    pub center_x: i32,
    pub center_z: i32,
    pub radius: i32,
    pub height: i32,
    pub guarded: bool,
}

impl EndSpikeSpec {
    #[inline]
    pub fn is_center_within_chunk(&self, origin: Pos) -> bool {
        (origin.0 >> 4) == (self.center_x >> 4) && (origin.2 >> 4) == (self.center_z >> 4)
    }
}

/// Vanilla `EndSpikeFeature.getSpikesForLevel` / `SpikeCacheLoader.load`.
pub fn end_spikes_for_seed(seed: i64) -> [EndSpikeSpec; 10] {
    let mut r1 = Legacy::new(seed);
    let key = r1.next_long() & 65535;
    let mut r2 = Legacy::new(key);
    let mut sizes = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
    for i in (2..=10).rev() {
        let swap_to = r2.next_int_bound(i as i32) as usize;
        sizes.swap(i - 1, swap_to);
    }
    std::array::from_fn(|i| {
        let angle = 2.0 * (-std::f64::consts::PI + (std::f64::consts::PI / 10.0) * i as f64);
        let center_x = (42.0 * angle.cos()).floor() as i32;
        let center_z = (42.0 * angle.sin()).floor() as i32;
        let size = sizes[i];
        let radius = 2 + size / 3;
        let height = 76 + size * 3;
        let guarded = size == 1 || size == 2;
        EndSpikeSpec { center_x, center_z, radius, height, guarded }
    })
}

/// Vanilla `EndSpikeFeature` (`minecraft:end_spike`).
#[derive(Clone, Debug)]
pub struct EndSpike {
    pub spikes: Vec<EndSpikeSpec>,
    pub crystal_invulnerable: bool,
    pub crystal_beam_target: Option<Pos>,
    pub obsidian: u16,
    pub bedrock: u16,
    pub fire: u16,
    pub air: u16,
    /// `iron_bars` states indexed by bitmask `(north=1 | south=2 | west=4 | east=8)`.
    pub iron_bars: [u16; 16],
}

impl EndSpike {
    pub fn compile(cfg: &Value, pal: &mut Palette) -> Result<Self, String> {
        let mut spikes = Vec::new();
        if let Some(arr) = cfg.get("spikes").and_then(Value::as_array) {
            for s in arr {
                spikes.push(EndSpikeSpec {
                    center_x: s["centerX"].as_i64().unwrap_or(0) as i32,
                    center_z: s["centerZ"].as_i64().unwrap_or(0) as i32,
                    radius: s["radius"].as_i64().unwrap_or(0) as i32,
                    height: s["height"].as_i64().unwrap_or(0) as i32,
                    guarded: s.get("guarded").and_then(json_bool).unwrap_or(false),
                });
            }
        }
        let crystal_invulnerable = cfg.get("crystal_invulnerable").and_then(json_bool).unwrap_or(false);
        let crystal_beam_target = cfg.get("crystal_beam_target").and_then(Value::as_array).and_then(|a| {
            if a.len() == 3 {
                Some((a[0].as_i64()? as i32, a[1].as_i64()? as i32, a[2].as_i64()? as i32))
            } else {
                None
            }
        });
        let iron_bars = std::array::from_fn(|mask| {
            let b = |bit: usize| if mask & bit != 0 { "true" } else { "false" };
            pal.state_from_parts(
                "minecraft:iron_bars",
                &[
                    ("east", b(8)),
                    ("north", b(1)),
                    ("south", b(2)),
                    ("waterlogged", "false"),
                    ("west", b(4)),
                ],
            )
        });
        Ok(Self {
            spikes,
            crystal_invulnerable,
            crystal_beam_target,
            obsidian: pal.default_state("minecraft:obsidian"),
            bedrock: pal.default_state("minecraft:bedrock"),
            fire: pal.default_state("minecraft:fire"),
            air: pal.default_state("minecraft:air"),
            iron_bars,
        })
    }

    /// `EndSpikeFeature.place`. Always returns `true`.
    pub fn place(&self, region: &mut Region, rng: &mut WorldgenRng, origin: Pos) -> bool {
        let generated;
        let spikes: &[EndSpikeSpec] = if self.spikes.is_empty() {
            generated = end_spikes_for_seed(region.world_seed());
            &generated
        } else {
            &self.spikes
        };
        for spike in spikes {
            if spike.is_center_within_chunk(origin) {
                self.place_spike(region, rng, *spike);
            }
        }
        true
    }

    fn place_spike(&self, region: &mut Region, rng: &mut WorldgenRng, spike: EndSpikeSpec) {
        let r = spike.radius;
        let r2 = (r * r + 1) as f64;
        let min_y = region.min_y();
        let max_y = spike.height + 10;
        for z in (spike.center_z - r)..=(spike.center_z + r) {
            let dz = (z - spike.center_z) as f64;
            for y in min_y..=max_y {
                for x in (spike.center_x - r)..=(spike.center_x + r) {
                    let dx = (x - spike.center_x) as f64;
                    if dx * dx + dz * dz <= r2 && y < spike.height {
                        region.write((x, y, z), self.obsidian, 3);
                    } else if y > 65 {
                        region.write((x, y, z), self.air, 3);
                    }
                }
            }
        }
        if spike.guarded {
            for dx in -2i32..=2 {
                for dz in -2i32..=2 {
                    for dy in 0i32..=3 {
                        let is_x_side = dx.abs() == 2;
                        let is_z_side = dz.abs() == 2;
                        let top = dy == 3;
                        if is_x_side || is_z_side || top {
                            let x_edge = dx == -2 || dx == 2 || top;
                            let z_edge = dz == -2 || dz == 2 || top;
                            let mask = usize::from(x_edge && dz != -2)
                                | (usize::from(x_edge && dz != 2) << 1)
                                | (usize::from(z_edge && dx != -2) << 2)
                                | (usize::from(z_edge && dx != 2) << 3);
                            region.write(
                                (spike.center_x + dx, spike.height + dy, spike.center_z + dz),
                                self.iron_bars[mask],
                                3,
                            );
                        }
                    }
                }
            }
        }
        // EndCrystal snapTo draws `random.nextFloat() * 360.0F`.
        let yaw = rng.next_float() * 360.0;
        let cx = spike.center_x;
        let cy = spike.height + 1;
        let cz = spike.center_z;
        let mut crystal = rine_protocol::nbt::Tag::compound();
        crystal.put("id", rine_protocol::nbt::Tag::String("minecraft:end_crystal".into()));
        crystal.put("ShowBottom", rine_protocol::nbt::Tag::Byte(1));
        if self.crystal_invulnerable {
            crystal.put("Invulnerable", rine_protocol::nbt::Tag::Byte(1));
        }
        if let Some((bx, by, bz)) = self.crystal_beam_target {
            crystal.put("beam_target", rine_protocol::nbt::Tag::IntArray(vec![bx, by, bz]));
        }
        crystal.put(
            "Rotation",
            rine_protocol::nbt::Tag::List(vec![
                rine_protocol::nbt::Tag::Float(yaw),
                rine_protocol::nbt::Tag::Float(0.0),
            ]),
        );
        let nbt_bytes = rine_protocol::nbt::io::write(&crystal);
        region.record_entity((cx as f64 + 0.5, cy as f64, cz as f64 + 0.5), nbt_bytes);
        region.write((cx, cy - 1, cz), self.bedrock, 3);
        region.write((cx, cy, cz), self.fire, 3);
    }
}

/// Vanilla `ProjectedRandomPatchySquare` (`minecraft:projected_random_patchy_square`).
#[derive(Clone, Debug)]
pub struct ProjectedRandomPatchySquare {
    pub block: StateProvider,
    pub project_through: BlockPredicate,
    pub size: IntProvider,
    pub max_projection_height: i32,
}

impl ProjectedRandomPatchySquare {
    pub fn compile(cfg: &Value, block_v: &Value, tag_names: &[String], pal: &mut Palette) -> Result<Self, String> {
        let max_projection_height = cfg["max_projection_height"]
            .as_i64()
            .filter(|&v| v >= 0)
            .ok_or("max_projection_height")? as i32;
        Ok(Self {
            block: state_provider::parse(block_v, tag_names, pal)?,
            project_through: predicate::parse(&cfg["project_through"], tag_names, pal)?,
            size: parse_int_provider(&cfg["size"])?,
            max_projection_height,
        })
    }

    /// `ProjectedRandomPatchySquare.place`. Always returns `true`.
    pub fn place(&self, region: &mut Region, rng: &mut WorldgenRng, pos: Pos) -> bool {
        let size = sample_int(&self.size, rng);
        let bound = size * size + 1;
        for dx in -size..=size {
            for dz in -size..=size {
                let probability = dx.abs() * dz.abs();
                if rng.next_int_bound(bound) < bound - probability {
                    let bx = pos.0 + dx;
                    let mut by = pos.1;
                    let bz = pos.2 + dz;
                    let mut drop = self.max_projection_height;
                    while self.project_through.test(region, bx, by - 1, bz) {
                        by -= 1;
                        drop -= 1;
                        if drop <= 0 {
                            break;
                        }
                    }
                    if let Some(state) = self.block.get_optional(region, rng, bx, by, bz) {
                        region.write((bx, by, bz), state, 2);
                    }
                }
            }
        }
        true
    }
}

/// Vanilla `SingleBlockPillarFeature` (`minecraft:single_block_pillar`).
#[derive(Clone, Debug)]
pub struct SingleBlockPillar {
    pub block: StateProvider,
    pub can_replace: BlockPredicate,
    pub dy: i32,
    pub chance_to_continue: f32,
    pub cap_feature: Option<usize>,
}

impl SingleBlockPillar {
    /// `SingleBlockPillarFeature.place`. Always returns `true`.
    pub fn place(
        &self,
        region: &mut Region,
        rng: &mut WorldgenRng,
        origin: Pos,
        mut place_cap: impl FnMut(usize, &mut Region, &mut WorldgenRng, Pos) -> bool,
    ) -> bool {
        let (x, mut y, z) = origin;
        while self.can_replace.test(region, x, y, z)
            && rng.next_float() < self.chance_to_continue
            && !region.outside_build_height(y)
        {
            let state = self.block.get(region, rng, x, y, z);
            region.write((x, y, z), state, 2);
            y += self.dy;
        }
        y -= self.dy;
        if let Some(cap) = self.cap_feature {
            place_cap(cap, region, rng, (x, y, z));
        }
        true
    }
}

/// Vanilla `SteppedColumnClusterFeature` (`minecraft:stepped_column_cluster`).
#[derive(Clone, Debug)]
pub struct SteppedColumnCluster {
    pub block: StateProvider,
    pub continue_through: BlockPredicate,
    pub can_replace: BlockPredicate,
    pub cannot_place_on: BlockPredicate,
    pub cluster_reach: IntProvider,
    pub column_count: IntProvider,
    pub column_reach: IntProvider,
    pub height: IntProvider,
}

impl SteppedColumnCluster {
    /// `SteppedColumnClusterFeature.place`.
    pub fn place(&self, region: &mut Region, rng: &mut WorldgenRng, origin: Pos) -> bool {
        if !self.can_place_at(region, origin) {
            return false;
        }
        let column_height = sample_int(&self.height, rng);
        let cluster_reach = column_height.min(sample_int(&self.cluster_reach, rng));
        let count = sample_int(&self.column_count, rng);
        let mut placed = false;
        let span = 2 * cluster_reach + 1;
        for _ in 0..count {
            // BlockPos.randomBetweenClosed(random, count, ox-r, oy, oz-r, ox+r, oy, oz+r).
            let px = origin.0 - cluster_reach + rng.next_int_bound(span);
            let py = origin.1 + rng.next_int_bound(1);
            let pz = origin.2 - cluster_reach + rng.next_int_bound(span);
            let dist = (px - origin.0).abs() + (py - origin.1).abs() + (pz - origin.2).abs();
            let blocks_to_place_y = column_height - dist;
            if blocks_to_place_y >= 0 {
                let reach = sample_int(&self.column_reach, rng);
                placed |= self.place_column(region, rng, (px, py, pz), blocks_to_place_y, reach);
            }
        }
        placed
    }

    fn place_column(
        &self,
        region: &mut Region,
        rng: &mut WorldgenRng,
        origin: Pos,
        column_height: i32,
        reach: i32,
    ) -> bool {
        let mut placed_any = false;
        // BlockPos.betweenClosed(ox-r, oy, oz-r, ox+r, oy, oz+r): x varies fastest, then z.
        for dz in -reach..=reach {
            for dx in -reach..=reach {
                let (x, y, z) = (origin.0 + dx, origin.1, origin.2 + dz);
                let step_limit = dx.abs() + dz.abs();
                let column_y = if self.can_replace.test(region, x, y, z) {
                    self.find_surface(region, x, y, z, step_limit)
                } else {
                    self.find_air(region, x, y, z, step_limit)
                };
                if let Some(mut cy) = column_y {
                    let mut blocks_y = column_height - step_limit / 2;
                    while blocks_y >= 0 {
                        if self.can_replace.test(region, x, cy, z) {
                            let state = self.block.get(region, rng, x, cy, z);
                            region.write((x, cy, z), state, 3);
                            cy += 1;
                            placed_any = true;
                        } else if self.continue_through.test(region, x, cy, z) {
                            cy += 1;
                        } else {
                            break;
                        }
                        blocks_y -= 1;
                    }
                }
            }
        }
        placed_any
    }

    fn find_surface(&self, region: &Region, x: i32, mut y: i32, z: i32, mut limit: i32) -> Option<i32> {
        let min_y = region.min_y() + 1;
        while y > min_y && limit > 0 {
            limit -= 1;
            if self.can_place_at(region, (x, y, z)) {
                return Some(y);
            }
            y -= 1;
        }
        None
    }

    fn can_place_at(&self, region: &Region, (x, y, z): Pos) -> bool {
        if !self.can_replace.test(region, x, y, z) {
            return false;
        }
        !region.is_air(x, y - 1, z) && !self.cannot_place_on.test(region, x, y - 1, z)
    }

    fn find_air(&self, region: &Region, x: i32, mut y: i32, z: i32, mut limit: i32) -> Option<i32> {
        let max_y = region.min_y() + region.height() - 1;
        while y <= max_y && limit > 0 {
            limit -= 1;
            if self.cannot_place_on.test(region, x, y, z) {
                return None;
            }
            if region.is_air(x, y, z) {
                return Some(y);
            }
            y += 1;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use serde_json::json;

    use super::*;
    use crate::feature::block_entity::BlockEntityData;
    use crate::feature::region::LiveRegion;
    use crate::feature::Decorator;

    struct MemLive {
        blocks: HashMap<Pos, u16>,
        bes: HashMap<Pos, (String, BlockEntityData)>,
        air: u16,
    }

    impl MemLive {
        fn new(air: u16) -> Self {
            Self { blocks: HashMap::new(), bes: HashMap::new(), air }
        }
    }

    impl LiveRegion for MemLive {
        fn block(&self, pos: Pos) -> u16 {
            self.blocks.get(&pos).copied().unwrap_or(self.air)
        }
        fn set(&mut self, pos: Pos, state: u16, _flags: u32) -> bool {
            self.blocks.insert(pos, state);
            true
        }
        fn destroy(&mut self, pos: Pos) {
            self.blocks.insert(pos, self.air);
        }
        fn schedule(&mut self, _pos: Pos, _state: u16) {}
        fn set_block_entity(&mut self, pos: Pos, type_id: &str, data: &BlockEntityData) {
            self.bes.insert(pos, (type_id.to_string(), data.clone()));
        }
    }

    fn live_palette() -> (Vec<String>, HashMap<String, String>) {
        let blocks = &rine_data::init().blocks;
        let names: Vec<String> = (0..blocks.states.len() as u16).map(|id| blocks.format_state(id)).collect();
        let defaults: HashMap<String, String> = blocks
            .blocks
            .iter()
            .map(|b| (b.name.clone(), blocks.format_state(b.default_state as u16)))
            .collect();
        (names, defaults)
    }

    #[test]
    fn all_configured_features_compile_including_ancient_debris_and_extras() {
        let (names, defaults) = live_palette();
        let dec = Decorator::new_all_configured(&names, defaults).expect("compile all configured");
        for id in [
            "minecraft:ore_ancient_debris_large",
            "minecraft:ore_ancient_debris_small",
            "minecraft:bonus_chest",
            "minecraft:chorus_plant",
            "minecraft:end_island",
            "minecraft:end_platform",
            "minecraft:end_gateway_delayed",
            "minecraft:end_gateway_return",
            "minecraft:void_start_platform",
            "minecraft:delta",
            "minecraft:basalt_blobs",
            "minecraft:blackstone_blobs",
            "minecraft:pile_hay",
            "minecraft:pile_ice",
            "minecraft:oak",
        ] {
            assert!(dec.has_grower(id), "missing configured feature {id}");
        }
    }

    #[test]
    fn scattered_ore_places_ancient_debris_in_netherrack_and_respects_air_exposure() {
        let (names, defaults) = live_palette();
        let b = &rine_data::init().blocks;
        let air = b.default_state("minecraft:air");
        let netherrack = b.default_state("minecraft:netherrack");
        let debris = b.default_state("minecraft:ancient_debris");

        let dec = Decorator::new_all_configured(&names, defaults).expect("compile");
        let idx = dec.grower_index("minecraft:ore_ancient_debris_large").expect("debris");

        let mut world = MemLive::new(air);
        // Solid 15x15x15 netherrack cube around (0, 15, 0) so no interior block is adjacent to air.
        for x in -7..=7 {
            for y in 8..=22 {
                for z in -7..=7 {
                    world.blocks.insert((x, y, z), netherrack);
                }
            }
        }
        let mut rng = WorldgenRng::new(42);
        let mut region = Region::live(dec.tags(), -64, 384, &mut world);
        assert!(dec.place_grower_at(idx, &mut region, &mut rng, (0, 15, 0)));
        let placed = world.blocks.values().filter(|&&s| s == debris).count();
        assert!(placed > 0 && placed <= 3, "expected 1..=3 ancient debris, got {placed}");

        // Single isolated netherrack surrounded by air: discard_chance_on_air_exposure=1 must place 0.
        let mut exposed = MemLive::new(air);
        exposed.blocks.insert((0, 15, 0), netherrack);
        let mut rng2 = WorldgenRng::new(42);
        let mut region2 = Region::live(dec.tags(), -64, 384, &mut exposed);
        assert!(dec.place_grower_at(idx, &mut region2, &mut rng2, (0, 15, 0)));
        assert_eq!(exposed.blocks.get(&(0, 15, 0)), Some(&netherrack));
    }

    #[test]
    fn end_platform_podium_gateway_island_and_chorus_match_vanilla() {
        let (names, defaults) = live_palette();
        let b = &rine_data::init().blocks;
        let air = b.default_state("minecraft:air");
        let obsidian = b.default_state("minecraft:obsidian");
        let bedrock = b.default_state("minecraft:bedrock");
        let end_portal = b.default_state("minecraft:end_portal");
        let end_gateway = b.default_state("minecraft:end_gateway");
        let end_stone = b.default_state("minecraft:end_stone");

        // EndPlatform: 5x5 obsidian at y-1, 5x5x3 air above.
        let dec = Decorator::new_inline(&names, defaults.clone(), &json!({"type": "minecraft:end_platform"})).unwrap();
        let mut w = MemLive::new(air);
        w.blocks.insert((0, 50, 0), end_stone);
        let mut rng = WorldgenRng::new(1);
        let mut r = Region::live(dec.tags(), -64, 384, &mut w);
        assert!(dec.place_grower_at(0, &mut r, &mut rng, (0, 50, 0)));
        assert_eq!(w.blocks.get(&(0, 49, 0)), Some(&obsidian));
        assert_eq!(w.blocks.get(&(2, 49, -2)), Some(&obsidian));
        assert_eq!(w.blocks.get(&(0, 50, 0)), Some(&air));

        // EndPodium (active=true): bedrock pillar, end_portal inside rim, 4 wall torches at y+2.
        let dec = Decorator::new_inline(&names, defaults.clone(), &json!({"type": "minecraft:end_podium", "active": 1})).unwrap();
        let mut w = MemLive::new(air);
        let mut r = Region::live(dec.tags(), -64, 384, &mut w);
        let pillar_id = dec.grower_index("inline").unwrap();
        assert!(dec.place_grower_at(pillar_id, &mut r, &mut rng, (0, 60, 0)));
        assert_eq!(w.blocks.get(&(0, 63, 0)), Some(&bedrock));
        assert_eq!(w.blocks.get(&(1, 60, 1)), Some(&end_portal));
        assert_eq!(w.blocks.get(&(3, 60, 0)), Some(&bedrock));
        assert_eq!(w.blocks.get(&(0, 62, -1)), Some(&b.parse_state("minecraft:wall_torch[facing=north]").unwrap()));

        // EndGateway with exit records EndGateway block entity.
        let dec = Decorator::new_inline(&names, defaults.clone(), &json!({"type": "minecraft:end_gateway", "exit": [100, 75, -50], "exact": true})).unwrap();
        let mut w = MemLive::new(air);
        let mut r = Region::live(dec.tags(), -64, 384, &mut w);
        assert!(dec.place_grower_at(0, &mut r, &mut rng, (10, 70, 10)));
        assert_eq!(w.blocks.get(&(10, 70, 10)), Some(&end_gateway));
        assert_eq!(w.blocks.get(&(10, 72, 10)), Some(&bedrock));
        assert_eq!(w.blocks.get(&(10, 68, 10)), Some(&bedrock));
        assert_eq!(
            w.bes.get(&(10, 70, 10)),
            Some(&("minecraft:end_gateway".to_string(), BlockEntityData::EndGateway { exit: [100, 75, -50], exact: true }))
        );

        // ChorusPlant: fails without end_stone below, succeeds with end_stone below.
        let dec = Decorator::new_inline(&names, defaults.clone(), &json!({"type": "minecraft:chorus_plant"})).unwrap();
        let mut w = MemLive::new(air);
        let mut r = Region::live(dec.tags(), -64, 384, &mut w);
        assert!(!dec.place_grower_at(0, &mut r, &mut rng, (0, 64, 0)));
        w.blocks.insert((0, 63, 0), end_stone);
        let mut r = Region::live(dec.tags(), -64, 384, &mut w);
        assert!(dec.place_grower_at(0, &mut r, &mut rng, (0, 64, 0)));
        let plant_blk = b.block("minecraft:chorus_plant").unwrap().id as u16;
        let flower_blk = b.block("minecraft:chorus_flower").unwrap().id as u16;
        assert_eq!(b.state(*w.blocks.get(&(0, 64, 0)).unwrap()).block, plant_blk);
        assert!(w.blocks.values().any(|&s| b.state(s).block == flower_blk));
    }

    #[test]
    fn replace_block_blobs_delta_fill_layer_void_platform_and_bonus_chest() {
        let (names, defaults) = live_palette();
        let b = &rine_data::init().blocks;
        let air = b.default_state("minecraft:air");
        let stone = b.default_state("minecraft:stone");
        let cobble = b.default_state("minecraft:cobblestone");
        let emerald = b.default_state("minecraft:emerald_ore");
        let netherrack = b.default_state("minecraft:netherrack");
        let basalt = b.default_state("minecraft:basalt");
        let chest = b.default_state("minecraft:chest");
        let torch = b.default_state("minecraft:torch");
        let mut rng = WorldgenRng::new(12345);

        // ReplaceBlockFeature with block_match.
        let dec = Decorator::new_inline(&names, defaults.clone(), &json!({
            "type": "minecraft:replace_single_block",
            "targets": [{"target": {"predicate_type": "minecraft:block_match", "block": "minecraft:stone"}, "state": "minecraft:emerald_ore"}]
        })).unwrap();
        let mut w = MemLive::new(air);
        w.blocks.insert((5, 20, 5), stone);
        let mut r = Region::live(dec.tags(), -64, 384, &mut w);
        assert!(dec.place_grower_at(0, &mut r, &mut rng, (5, 20, 5)));
        assert_eq!(w.blocks.get(&(5, 20, 5)), Some(&emerald));

        // ReplaceBlobsFeature: scans down to netherrack and replaces manhattan ball with basalt.
        let dec = Decorator::new_inline(&names, defaults.clone(), &json!({
            "type": "minecraft:netherrack_replace_blobs",
            "target": "minecraft:netherrack",
            "state": "minecraft:basalt",
            "radius": 2
        })).unwrap();
        let mut w = MemLive::new(air);
        for x in -3..=3 {
            for y in 40..=45 {
                for z in -3..=3 {
                    w.blocks.insert((x, y, z), netherrack);
                }
            }
        }
        let mut r = Region::live(dec.tags(), -64, 384, &mut w);
        assert!(dec.place_grower_at(0, &mut r, &mut rng, (0, 50, 0)));
        assert_eq!(w.blocks.get(&(0, 45, 0)), Some(&basalt));
        assert_eq!(w.blocks.get(&(2, 45, 0)), Some(&basalt));
        assert_eq!(w.blocks.get(&(3, 45, 0)), Some(&netherrack));

        // FillLayerFeature: fills 16x16 at min_y + height.
        let dec = Decorator::new_inline(&names, defaults.clone(), &json!({
            "type": "minecraft:fill_layer", "height": 64, "state": "minecraft:stone"
        })).unwrap();
        let mut w = MemLive::new(air);
        let mut r = Region::live(dec.tags(), -64, 384, &mut w);
        assert!(dec.place_grower_at(0, &mut r, &mut rng, (0, 10, 0)));
        assert_eq!(w.blocks.get(&(0, 0, 0)), Some(&stone));
        assert_eq!(w.blocks.get(&(15, 0, 15)), Some(&stone));

        // VoidStartPlatformFeature: stone platform at oy+3 with cobblestone at (8, oy+3, 8).
        let dec = Decorator::new_inline(&names, defaults.clone(), &json!({"type": "minecraft:void_start_platform"})).unwrap();
        let mut w = MemLive::new(air);
        let mut r = Region::live(dec.tags(), -64, 384, &mut w);
        let pillar_id = dec.grower_index("inline").unwrap();
        assert!(dec.place_grower_at(pillar_id, &mut r, &mut rng, (0, 60, 0)));
        assert_eq!(w.blocks.get(&(8, 63, 8)), Some(&cobble));
        assert_eq!(w.blocks.get(&(7, 63, 8)), Some(&stone));

        // BonusChestFeature: places chest with SPAWN_BONUS_CHEST loot table and 4 torches.
        let dec = Decorator::new_inline(&names, defaults.clone(), &json!({"type": "minecraft:bonus_chest"})).unwrap();
        let mut w = MemLive::new(air);
        for x in -1..=16 {
            for z in -1..=16 {
                w.blocks.insert((x, 63, z), stone);
            }
        }
        let mut r = Region::live(dec.tags(), -64, 384, &mut w);
        assert!(dec.place_grower_at(0, &mut r, &mut rng, (0, 64, 0)));
        let chest_pos = w.blocks.iter().find_map(|(&p, &s)| (s == chest).then_some(p)).expect("chest placed");
        assert_eq!(chest_pos.1, 64);
        assert!(matches!(
            w.bes.get(&chest_pos),
            Some((ty, BlockEntityData::Loot { table, .. })) if ty == "minecraft:chest" && table == "minecraft:chests/spawn_bonus_chest"
        ));
        let torch_count = HORIZONTAL.iter().filter(|&&(dx, dz)| w.blocks.get(&(chest_pos.0 + dx, 64, chest_pos.2 + dz)) == Some(&torch)).count();
        assert_eq!(torch_count, 4);
    }

    #[test]
    fn four_missing_features_compile_and_place() {
        let (names, defaults) = live_palette();
        let b = &rine_data::init().blocks;
        let air = b.default_state("minecraft:air");
        let stone = b.default_state("minecraft:stone");
        let obsidian = b.default_state("minecraft:obsidian");
        let bedrock = b.default_state("minecraft:bedrock");
        let fire = b.default_state("minecraft:fire");
        let basalt = b.default_state("minecraft:basalt");
        let gold = b.default_state("minecraft:gold_block");
        let mut rng = WorldgenRng::new(777);

        // 1. EndSpikeFeature (guarded spike in chunk 0, 0).
        let dec = Decorator::new_inline(&names, defaults.clone(), &json!({
            "type": "minecraft:end_spike",
            "spikes": [{"centerX": 5, "centerZ": 5, "radius": 2, "height": 76, "guarded": true}],
            "crystal_invulnerable": true
        })).unwrap();
        let mut w = MemLive::new(air);
        let mut r = Region::live(dec.tags(), 0, 256, &mut w);
        assert!(dec.place_grower_at(0, &mut r, &mut rng, (0, 0, 0)));
        assert_eq!(w.blocks.get(&(5, 75, 5)), Some(&obsidian));
        assert_eq!(w.blocks.get(&(5, 76, 5)), Some(&bedrock));
        assert_eq!(w.blocks.get(&(5, 77, 5)), Some(&fire));
        let iron_bars_blk = b.block("minecraft:iron_bars").unwrap().id as u16;
        assert_eq!(b.state(*w.blocks.get(&(3, 76, 5)).unwrap()).block, iron_bars_blk);

        // 2. ProjectedRandomPatchySquare: projects down through air onto stone floor at y=60.
        let dec = Decorator::new_inline(&names, defaults.clone(), &json!({
            "type": "minecraft:projected_random_patchy_square",
            "block": "minecraft:basalt",
            "project_through": {"type": "minecraft:matching_blocks", "blocks": "minecraft:air"},
            "size": 1,
            "max_projection_height": 10
        })).unwrap();
        let mut w = MemLive::new(air);
        for dx in -2..=2 {
            for dz in -2..=2 {
                w.blocks.insert((dx, 60, dz), stone);
            }
        }
        let mut r = Region::live(dec.tags(), -64, 384, &mut w);
        assert!(dec.place_grower_at(0, &mut r, &mut rng, (0, 65, 0)));
        assert_eq!(w.blocks.get(&(0, 61, 0)), Some(&basalt));

        // 3. SingleBlockPillarFeature: grows up through air and runs cap_feature on top block.
        let dec = Decorator::new_inline(&names, defaults.clone(), &json!({
            "type": "minecraft:single_block_pillar",
            "block": "minecraft:basalt",
            "can_replace": {"type": "minecraft:matching_blocks", "blocks": "minecraft:air"},
            "direction": "up",
            "chance_to_continue": 1.0,
            "cap_feature": {
                "feature": {
                    "type": "minecraft:replace_single_block",
                    "targets": [{
                        "target": {"predicate_type": "minecraft:always_true"},
                        "state": "minecraft:gold_block"
                    }]
                },
                "placement": []
            }
        })).unwrap();
        let mut w = MemLive::new(air);
        w.blocks.insert((0, 64, 0), stone); // ceiling stops pillar at y=63
        let mut r = Region::live(dec.tags(), -64, 384, &mut w);
        let pillar_id = dec.grower_index("inline").unwrap();
        assert!(dec.place_grower_at(pillar_id, &mut r, &mut rng, (0, 60, 0)));
        assert_eq!(w.blocks.get(&(0, 60, 0)), Some(&basalt));
        assert_eq!(w.blocks.get(&(0, 62, 0)), Some(&basalt));
        assert_eq!(w.blocks.get(&(0, 63, 0)), Some(&gold));

        // 4. SteppedColumnClusterFeature: places basalt columns on stone floor.
        let dec = Decorator::new_inline(&names, defaults, &json!({
            "type": "minecraft:stepped_column_cluster",
            "block": "minecraft:basalt",
            "continue_through": {"type": "minecraft:matching_blocks", "blocks": "minecraft:basalt"},
            "can_replace": {"type": "minecraft:matching_blocks", "blocks": "minecraft:air"},
            "cannot_place_on": ["minecraft:bedrock"],
            "cluster_reach": 2,
            "column_count": 8,
            "column_reach": 1,
            "height": 4
        })).unwrap();
        let mut w = MemLive::new(air);
        for dx in -4..=4 {
            for dz in -4..=4 {
                w.blocks.insert((dx, 59, dz), stone);
            }
        }
        let mut r = Region::live(dec.tags(), -64, 384, &mut w);
        let pillar_id = dec.grower_index("inline").unwrap();
        assert!(dec.place_grower_at(pillar_id, &mut r, &mut rng, (0, 60, 0)));
        assert!(w.blocks.values().any(|&s| s == basalt));
    }
}
