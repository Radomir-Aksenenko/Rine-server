//! Precomputed O(1) vanilla 26.3 `PathType` lookup table and chunk-cached block reader.
//!
//! Vanilla `WalkNodeEvaluator.getPathTypeFromState` checks ~18 tags, interfaces, and block
//! properties per block evaluation. Precomputing those rules once per state id turns every
//! pathfinder block classification into a single indexed byte lookup.

use crate::game::world::World;
use rine_data::blocks::flag;
use rine_world::{Chunk, ChunkPos, MIN_Y};
use std::sync::OnceLock;

/// Navigation evaluator mode matching vanilla `WalkNodeEvaluator`, `SwimNodeEvaluator`,
/// `AmphibiousNodeEvaluator`, and `FlyNodeEvaluator`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum NavMode {
    #[default]
    Ground,
    Swim,
    Amphibious,
    Fly,
}

/// Vanilla `net.minecraft.world.level.pathfinder.PathType` (27 variants).
#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum PathType {
    Blocked = 0,
    Open = 1,
    Walkable = 2,
    WalkableDoor = 3,
    Trapdoor = 4,
    PowderSnow = 5,
    DangerPowderSnow = 6,
    Fence = 7,
    Lava = 8,
    Water = 9,
    WaterBorder = 10,
    Rail = 11,
    UnpassableRail = 12,
    DangerFire = 13,
    DamageFire = 14,
    DangerOther = 15,
    DamageOther = 16,
    DoorOpen = 17,
    DoorWoodClosed = 18,
    DoorIronClosed = 19,
    Breach = 20,
    Leaves = 21,
    StickyHoney = 22,
    Cocoa = 23,
    DamageCautious = 24,
    DangerTrapdoor = 25,
    WalkableNonSolid = 26,
}

pub const PATH_TYPE_COUNT: usize = 27;

impl PathType {
    #[inline]
    pub const fn default_malus(self) -> f32 {
        match self {
            PathType::Blocked => -1.0,
            PathType::Open => 0.0,
            PathType::Walkable => 0.0,
            PathType::WalkableDoor => 0.0,
            PathType::Trapdoor => 0.0,
            PathType::PowderSnow => -1.0,
            PathType::DangerPowderSnow => 0.0,
            PathType::Fence => -1.0,
            PathType::Lava => -1.0,
            PathType::Water => 8.0,
            PathType::WaterBorder => 8.0,
            PathType::Rail => 0.0,
            PathType::UnpassableRail => -1.0,
            PathType::DangerFire => 8.0,
            PathType::DamageFire => 16.0,
            PathType::DangerOther => 8.0,
            PathType::DamageOther => -1.0,
            PathType::DoorOpen => 0.0,
            PathType::DoorWoodClosed => -1.0,
            PathType::DoorIronClosed => -1.0,
            PathType::Breach => 4.0,
            PathType::Leaves => -1.0,
            PathType::StickyHoney => 8.0,
            PathType::Cocoa => 0.0,
            PathType::DamageCautious => 0.0,
            PathType::DangerTrapdoor => 0.0,
            PathType::WalkableNonSolid => 0.0,
        }
    }

    #[inline]
    pub const fn bit(self) -> u32 {
        1u32 << (self as u8)
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => PathType::Blocked,
            1 => PathType::Open,
            2 => PathType::Walkable,
            3 => PathType::WalkableDoor,
            4 => PathType::Trapdoor,
            5 => PathType::PowderSnow,
            6 => PathType::DangerPowderSnow,
            7 => PathType::Fence,
            8 => PathType::Lava,
            9 => PathType::Water,
            10 => PathType::WaterBorder,
            11 => PathType::Rail,
            12 => PathType::UnpassableRail,
            13 => PathType::DangerFire,
            14 => PathType::DamageFire,
            15 => PathType::DangerOther,
            16 => PathType::DamageOther,
            17 => PathType::DoorOpen,
            18 => PathType::DoorWoodClosed,
            19 => PathType::DoorIronClosed,
            20 => PathType::Breach,
            21 => PathType::Leaves,
            22 => PathType::StickyHoney,
            23 => PathType::Cocoa,
            24 => PathType::DamageCautious,
            25 => PathType::DangerTrapdoor,
            _ => PathType::WalkableNonSolid,
        }
    }
}

pub const DEFAULT_MALUS: [f32; PATH_TYPE_COUNT] = [
    PathType::Blocked.default_malus(),
    PathType::Open.default_malus(),
    PathType::Walkable.default_malus(),
    PathType::WalkableDoor.default_malus(),
    PathType::Trapdoor.default_malus(),
    PathType::PowderSnow.default_malus(),
    PathType::DangerPowderSnow.default_malus(),
    PathType::Fence.default_malus(),
    PathType::Lava.default_malus(),
    PathType::Water.default_malus(),
    PathType::WaterBorder.default_malus(),
    PathType::Rail.default_malus(),
    PathType::UnpassableRail.default_malus(),
    PathType::DangerFire.default_malus(),
    PathType::DamageFire.default_malus(),
    PathType::DangerOther.default_malus(),
    PathType::DamageOther.default_malus(),
    PathType::DoorOpen.default_malus(),
    PathType::DoorWoodClosed.default_malus(),
    PathType::DoorIronClosed.default_malus(),
    PathType::Breach.default_malus(),
    PathType::Leaves.default_malus(),
    PathType::StickyHoney.default_malus(),
    PathType::Cocoa.default_malus(),
    PathType::DamageCautious.default_malus(),
    PathType::DangerTrapdoor.default_malus(),
    PathType::WalkableNonSolid.default_malus(),
];

pub const PT_WATER: u16 = 1 << 0;
pub const PT_LAVA: u16 = 1 << 1;
pub const PT_FLOATABLE: u16 = 1 << 2;
pub const PT_SOLID: u16 = 1 << 3;
pub const PT_CLIMBABLE: u16 = 1 << 4;
pub const PT_COBWEB: u16 = 1 << 5;
pub const PT_FIRE_HAZARD: u16 = 1 << 6;
pub const PT_BLOCKS_LIGHT: u16 = 1 << 7;
pub const PT_NO_COLLISION: u16 = 1 << 8;
pub const PT_FENCE_OR_WALL: u16 = 1 << 9;
pub const PT_DOOR: u16 = 1 << 10;
pub const PT_NEIGHBOR_HAZARD: u16 = 1 << 11;

pub struct PathTypeTable {
    pub raw_type: Vec<PathType>,
    pub floor_y: Vec<f32>,
    pub flags: Vec<u16>,
}

impl PathTypeTable {
    #[inline]
    pub fn raw(&self, state: u16) -> PathType {
        self.raw_type.get(state as usize).copied().unwrap_or(PathType::Open)
    }

    #[inline]
    pub fn floor_y(&self, state: u16) -> f32 {
        self.floor_y.get(state as usize).copied().unwrap_or(0.0)
    }

    #[inline]
    pub fn flags(&self, state: u16) -> u16 {
        self.flags.get(state as usize).copied().unwrap_or(0)
    }
}

pub fn table() -> &'static PathTypeTable {
    static T: OnceLock<PathTypeTable> = OnceLock::new();
    T.get_or_init(build_table)
}

fn is_non_wood_door(name: &str) -> bool {
    name == "iron_door" || name.ends_with("copper_door")
}

fn classify_state(b: &rine_data::blocks::Blocks, st: u16) -> (PathType, u16, f32) {
    let si = b.state(st);
    let info = b.block_of(st);
    let name = info.name.strip_prefix("minecraft:").unwrap_or(&info.name);
    let mut f = 0u16;

    let is_water = b.has(st, flag::WATER) || b.get_prop(st, "waterlogged") == Some("true");
    let is_lava = b.has(st, flag::LAVA);
    if is_water {
        f |= PT_WATER | PT_FLOATABLE;
    }
    if is_lava {
        f |= PT_LAVA;
    }
    if b.has(st, flag::SOLID) {
        f |= PT_SOLID;
    }
    if b.has(st, flag::NO_COLLISION) {
        f |= PT_NO_COLLISION;
    }
    if si.light_block > 0 {
        f |= PT_BLOCKS_LIGHT;
    }
    if matches!(name, "ladder" | "vine" | "twisting_vines" | "twisting_vines_plant" | "weeping_vines" | "weeping_vines_plant" | "scaffolding" | "cave_vines" | "cave_vines_plant") {
        f |= PT_CLIMBABLE;
    }
    if name == "cobweb" {
        f |= PT_COBWEB;
    }
    if matches!(name, "fire" | "soul_fire" | "magma_block") || ((name == "campfire" || name == "soul_campfire") && b.get_prop(st, "lit") == Some("true")) {
        f |= PT_FIRE_HAZARD;
    }

    let floor_y = if si.shape == 0 {
        0.0
    } else if si.shape == 1 {
        1.0
    } else {
        b.shapes.get(si.shape as usize).map_or(0.0, |boxes| boxes.iter().map(|bx| bx[4]).fold(0.0_f32, f32::max))
    };

    let pt = if b.is_air(st) {
        PathType::Open
    } else if name.ends_with("_trapdoor") || name == "lily_pad" || name == "big_dripleaf" {
        PathType::Trapdoor
    } else if name == "powder_snow" {
        PathType::PowderSnow
    } else if matches!(name, "cactus" | "sweet_berry_bush" | "wither_rose" | "pointed_dripstone") {
        PathType::DamageOther
    } else if name == "honey_block" {
        PathType::StickyHoney
    } else if name == "cocoa" {
        PathType::Cocoa
    } else if (f & PT_FIRE_HAZARD) != 0 {
        PathType::DamageFire
    } else if is_lava {
        PathType::Lava
    } else if name.ends_with("_door") && name != "trapdoor" && !name.ends_with("_trapdoor") {
        f |= PT_DOOR;
        if b.get_prop(st, "open") == Some("true") {
            PathType::DoorOpen
        } else if is_non_wood_door(name) {
            PathType::DoorIronClosed
        } else {
            PathType::DoorWoodClosed
        }
    } else if matches!(name, "rail" | "powered_rail" | "detector_rail" | "activator_rail") {
        PathType::Rail
    } else if name.ends_with("_leaves") || name == "azalea_leaves" || name == "flowering_azalea_leaves" {
        PathType::Leaves
    } else if name.ends_with("_fence") || name == "nether_brick_fence" || name.ends_with("_wall") {
        f |= PT_FENCE_OR_WALL;
        PathType::Fence
    } else if name.ends_with("_fence_gate") {
        f |= PT_FENCE_OR_WALL;
        if b.get_prop(st, "open") == Some("true") {
            if is_water { PathType::Water } else { PathType::Open }
        } else {
            PathType::Fence
        }
    } else if (f & PT_NO_COLLISION) != 0 {
        if is_water { PathType::Water } else { PathType::Open }
    } else {
        PathType::Blocked
    };

    if matches!(
        pt,
        PathType::DamageFire | PathType::DamageOther | PathType::Lava | PathType::Water | PathType::DamageCautious
    ) {
        f |= PT_NEIGHBOR_HAZARD;
    }

    (pt, f, floor_y)
}

fn build_table() -> PathTypeTable {
    let b = &rine_data::get().blocks;
    let n = b.states.len();
    let mut raw_type = Vec::with_capacity(n);
    let mut floor_y = Vec::with_capacity(n);
    let mut flags = Vec::with_capacity(n);
    for s in 0..n {
        let (pt, fl, fy) = classify_state(b, s as u16);
        raw_type.push(pt);
        flags.push(fl);
        floor_y.push(fy);
    }
    PathTypeTable { raw_type, floor_y, flags }
}

/// Abstract read-only block source so pathfinding and LOS work over both `World` and test grids.
pub trait BlockLookup {
    fn get_block(&mut self, x: i32, y: i32, z: i32) -> u16;
    fn is_chunk_loaded(&self, cx: i32, cz: i32) -> bool;
    fn can_see_sky(&mut self, x: i32, y: i32, z: i32) -> bool;

    /// Vanilla `LevelReader.getRawBrightness(pos, skyDarken)` (0..=15).
    #[inline]
    fn raw_brightness(&mut self, x: i32, y: i32, z: i32, sky_darken: u8) -> u8 {
        if self.can_see_sky(x, y, z) {
            15u8.saturating_sub(sky_darken)
        } else {
            0
        }
    }

    #[inline]
    fn check_neighbors(&mut self, tb: &PathTypeTable, x: i32, y: i32, z: i32) -> PathType {
        check_neighbour_blocks(self, tb, x, y, z, PathType::Walkable)
    }
}

/// 4-entry chunk cache over `&World` for fast sequential and chunk-border reads in AI & LOS.
pub struct ChunkBlockCache<'a> {
    world: &'a World,
    entries: [(ChunkPos, Option<&'a Chunk>); 4],
    cursor: usize,
}

impl<'a> ChunkBlockCache<'a> {
    #[inline]
    pub fn new(world: &'a World) -> Self {
        let sentinel = ChunkPos::new(i32::MIN, i32::MIN);
        Self {
            world,
            entries: [(sentinel, None); 4],
            cursor: 0,
        }
    }

    #[inline]
    pub fn chunk_of(&mut self, cx: i32, cz: i32) -> Option<&'a Chunk> {
        let cp = ChunkPos::new(cx, cz);
        if self.entries[0].0 == cp {
            return self.entries[0].1;
        }
        if self.entries[1].0 == cp {
            return self.entries[1].1;
        }
        if self.entries[2].0 == cp {
            return self.entries[2].1;
        }
        if self.entries[3].0 == cp {
            return self.entries[3].1;
        }
        let ch = self.world.chunks.get(&cp).map(|s| &*s.chunk);
        self.entries[self.cursor] = (cp, ch);
        self.cursor = (self.cursor + 1) & 3;
        ch
    }

    #[inline]
    pub fn biome_at(&mut self, x: i32, y: i32, z: i32) -> u8 {
        self.chunk_of(x >> 4, z >> 4)
            .map_or(0, |c| c.biome_at(x & 15, y, z & 15))
    }
}

#[inline]
fn hazard_for(raw: PathType) -> Option<PathType> {
    match raw {
        PathType::DamageFire | PathType::Lava => Some(PathType::DangerFire),
        PathType::DamageOther => Some(PathType::DangerOther),
        PathType::Water => Some(PathType::WaterBorder),
        PathType::DamageCautious => Some(PathType::DamageCautious),
        _ => None,
    }
}

impl BlockLookup for ChunkBlockCache<'_> {
    #[inline]
    fn get_block(&mut self, x: i32, y: i32, z: i32) -> u16 {
        let dim = self.world.dim();
        if y < dim.min_y() || y > dim.max_y() {
            return 0;
        }
        match self.chunk_of(x >> 4, z >> 4) {
            Some(c) => c.get(x & 15, y, z & 15),
            None => 0,
        }
    }

    #[inline]
    fn is_chunk_loaded(&self, cx: i32, cz: i32) -> bool {
        let cp = ChunkPos::new(cx, cz);
        for &(ep, ch) in &self.entries {
            if ep == cp {
                return ch.is_some();
            }
        }
        self.world.chunks.contains_key(&cp)
    }

    #[inline]
    fn can_see_sky(&mut self, x: i32, y: i32, z: i32) -> bool {
        let dim = self.world.dim();
        if !dim.has_skylight() {
            return false;
        }
        if y > dim.max_y() {
            return true;
        }
        if y < dim.min_y() {
            return false;
        }
        let Some(c) = self.chunk_of(x >> 4, z >> 4) else {
            return false;
        };
        let mb = c.motion_blocking[(x & 15) as usize + ((z & 15) as usize) * 16];
        if mb == 0 {
            return true;
        }
        y >= mb as i32 + dim.min_y()
    }

    #[inline]
    fn raw_brightness(&mut self, x: i32, y: i32, z: i32, sky_darken: u8) -> u8 {
        let dim = self.world.dim();
        let has_sky = dim.has_skylight();
        if y > dim.max_y() {
            return if has_sky { 15u8.saturating_sub(sky_darken) } else { 0 };
        }
        if y < dim.min_y() {
            return 0;
        }
        let Some(c) = self.chunk_of(x >> 4, z >> 4) else {
            return 0;
        };
        let min_y = dim.min_y();
        let sy = ((y - min_y) >> 4) as usize;
        if sy >= c.sections.len() {
            return if has_sky { 15u8.saturating_sub(sky_darken) } else { 0 };
        }
        let lx = (x & 15) as usize;
        let ly = ((y - min_y) & 15) as usize;
        let lz = (z & 15) as usize;
        let idx = (ly << 8) | (lz << 4) | lx;
        let sec = &c.sections[sy];
        let sky = if !has_sky {
            0
        } else {
            match &sec.sky {
                Some(arr) => {
                    let b = arr[idx >> 1];
                    if (idx & 1) == 0 { b & 0x0F } else { b >> 4 }
                }
                None => {
                    let mb = c.motion_blocking[lx + lz * 16] as i32 + min_y;
                    if y >= mb { 15 } else { 0 }
                }
            }
        };
        let blk = match &sec.block_light {
            Some(arr) => {
                let b = arr[idx >> 1];
                if (idx & 1) == 0 { b & 0x0F } else { b >> 4 }
            }
            None => 0,
        };
        blk.max(sky.saturating_sub(sky_darken))
    }

    #[inline]
    fn check_neighbors(&mut self, tb: &PathTypeTable, x: i32, y: i32, z: i32) -> PathType {
        let dim = self.world.dim();
        let min_y = dim.min_y();
        let max_y = dim.max_y();
        let lx = x & 15;
        let ly = (y - min_y) & 15;
        let lz = z & 15;
        if y > min_y && y < max_y && (1..=14).contains(&lx) && (1..=14).contains(&ly) && (1..=14).contains(&lz) {
            let Some(chunk) = self.chunk_of(x >> 4, z >> 4) else {
                return PathType::Walkable;
            };
            let sy = ((y - min_y) >> 4) as usize;
            let Some(sec) = chunk.sections.get(sy) else {
                return PathType::Walkable;
            };
            if sec.is_empty() {
                return PathType::Walkable;
            }
            match &sec.blocks {
                None => {
                    if (tb.flags(sec.single) & PT_NEIGHBOR_HAZARD) == 0 {
                        return PathType::Walkable;
                    }
                    return hazard_for(tb.raw(sec.single)).unwrap_or(PathType::Walkable);
                }
                Some(arr) => {
                    for dx in -1..=1 {
                        let ix = (lx + dx) as usize;
                        for dz in -1..=1 {
                            if dx == 0 && dz == 0 {
                                continue;
                            }
                            let iz = (lz + dz) as usize;
                            for dy in -1..=1 {
                                let iy = (ly + dy) as usize;
                                let st = arr[(iy << 8) | (iz << 4) | ix];
                                if st == 0 || (tb.flags[st as usize] & PT_NEIGHBOR_HAZARD) == 0 {
                                    continue;
                                }
                                if let Some(h) = hazard_for(tb.raw_type[st as usize]) {
                                    return h;
                                }
                            }
                        }
                    }
                    return PathType::Walkable;
                }
            }
        }
        check_neighbour_blocks(self, tb, x, y, z, PathType::Walkable)
    }
}

/// Vanilla `WalkNodeEvaluator.checkNeighbourBlocks` (3x3x3 scan around `pos`).
#[inline]
pub fn check_neighbour_blocks<L: BlockLookup + ?Sized>(lookup: &mut L, tb: &PathTypeTable, x: i32, y: i32, z: i32, center: PathType) -> PathType {
    if center != PathType::Walkable {
        return center;
    }
    for dx in -1..=1 {
        for dz in -1..=1 {
            if dx == 0 && dz == 0 {
                continue;
            }
            for dy in -1..=1 {
                let st = lookup.get_block(x + dx, y + dy, z + dz);
                if st == 0 || (tb.flags(st) & PT_NEIGHBOR_HAZARD) == 0 {
                    continue;
                }
                if let Some(h) = hazard_for(tb.raw(st)) {
                    return h;
                }
            }
        }
    }
    center
}

/// Vanilla `WalkNodeEvaluator.getPathTypeStatic` (without per-query cache).
#[inline]
pub fn get_path_type_static<L: BlockLookup + ?Sized>(lookup: &mut L, x: i32, y: i32, z: i32) -> PathType {
    let tb = table();
    let mut pt = tb.raw(lookup.get_block(x, y, z));
    if pt == PathType::Open && y >= MIN_Y + 1 {
        let below = tb.raw(lookup.get_block(x, y - 1, z));
        pt = match below {
            PathType::Open | PathType::Water | PathType::Lava | PathType::Walkable => PathType::Open,
            PathType::DamageFire => PathType::DamageFire,
            PathType::DamageOther => PathType::DamageOther,
            PathType::StickyHoney => PathType::StickyHoney,
            PathType::PowderSnow => PathType::DangerPowderSnow,
            PathType::DamageCautious => PathType::DamageCautious,
            PathType::Trapdoor => PathType::DangerTrapdoor,
            PathType::WalkableDoor => PathType::WalkableDoor,
            _ => PathType::Walkable,
        };
    }
    if pt == PathType::Walkable {
        pt = lookup.check_neighbors(tb, x, y, z);
    }
    pt
}

/// Vanilla `AmphibiousNodeEvaluator.getPathType`: classifies water cells touching a solid block as `WaterBorder`.
#[inline]
pub fn get_path_type_amphibious<L: BlockLookup + ?Sized>(lookup: &mut L, x: i32, y: i32, z: i32) -> PathType {
    let tb = table();
    let raw = tb.raw(lookup.get_block(x, y, z));
    if raw == PathType::Water {
        const DIRS: [(i32, i32, i32); 6] = [
            (1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1),
        ];
        for (dx, dy, dz) in DIRS {
            if tb.raw(lookup.get_block(x + dx, y + dy, z + dz)) == PathType::Blocked {
                return PathType::WaterBorder;
            }
        }
        return PathType::Water;
    }
    get_path_type_static(lookup, x, y, z)
}

/// Vanilla `WalkNodeEvaluator.getFloorLevel(BlockPos)`.
#[inline]
pub fn floor_level<L: BlockLookup>(lookup: &mut L, x: i32, y: i32, z: i32) -> f64 {
    let tb = table();
    let below = lookup.get_block(x, y - 1, z);
    let max_y = tb.floor_y(below);
    let cur = lookup.get_block(x, y, z);
    let cur_pt = tb.raw(cur);
    if matches!(cur_pt, PathType::Water | PathType::WaterBorder) {
        return y as f64 + 0.5;
    }
    (y - 1) as f64 + max_y as f64
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ahash::AHashMap;

    pub(crate) struct TestGrid {
        pub blocks: AHashMap<(i32, i32, i32), u16>,
    }

    impl TestGrid {
        pub fn new() -> Self {
            Self { blocks: AHashMap::new() }
        }
        pub fn set(&mut self, x: i32, y: i32, z: i32, name: &str) {
            let st = rine_data::get().blocks.parse_state(name).unwrap_or_else(|| panic!("bad block {name}"));
            if st == 0 {
                self.blocks.remove(&(x, y, z));
            } else {
                self.blocks.insert((x, y, z), st);
            }
        }
        pub fn floor(&mut self, x0: i32, z0: i32, x1: i32, z1: i32, y: i32, name: &str) {
            for x in x0..=x1 {
                for z in z0..=z1 {
                    self.set(x, y, z, name);
                }
            }
        }
    }

    impl BlockLookup for TestGrid {
        fn get_block(&mut self, x: i32, y: i32, z: i32) -> u16 {
            self.blocks.get(&(x, y, z)).copied().unwrap_or(0)
        }
        fn is_chunk_loaded(&self, _cx: i32, _cz: i32) -> bool {
            true
        }
        fn can_see_sky(&mut self, x: i32, y: i32, z: i32) -> bool {
            for yy in y..=y + 32 {
                if self.blocks.get(&(x, yy, z)).copied().unwrap_or(0) != 0 {
                    return false;
                }
            }
            true
        }
    }

    #[test]
    fn path_type_table_matches_vanilla_blocks() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let tb = table();
        let st = |n: &str| b.parse_state(n).unwrap();

        assert_eq!(tb.raw(st("air")), PathType::Open);
        assert_eq!(tb.raw(st("stone")), PathType::Blocked);
        assert_eq!(tb.raw(st("water[level=0]")), PathType::Water);
        assert_eq!(tb.raw(st("lava[level=0]")), PathType::Lava);
        assert_eq!(tb.raw(st("oak_fence")), PathType::Fence);
        assert_eq!(tb.raw(st("cobblestone_wall")), PathType::Fence);
        assert_eq!(tb.raw(st("oak_door[open=false]")), PathType::DoorWoodClosed);
        assert_eq!(tb.raw(st("oak_door[open=true]")), PathType::DoorOpen);
        assert_eq!(tb.raw(st("iron_door[open=false]")), PathType::DoorIronClosed);
        assert_eq!(tb.raw(st("cactus")), PathType::DamageOther);
        assert_eq!(tb.raw(st("sweet_berry_bush[age=2]")), PathType::DamageOther);
        assert_eq!(tb.raw(st("fire")), PathType::DamageFire);
        assert_eq!(tb.raw(st("magma_block")), PathType::DamageFire);
        assert_eq!(tb.raw(st("oak_leaves")), PathType::Leaves);
        assert_eq!(tb.raw(st("rail")), PathType::Rail);
        assert_eq!(tb.raw(st("oak_trapdoor[open=false]")), PathType::Trapdoor);

        let mut g = TestGrid::new();
        g.floor(-2, -2, 4, 2, 63, "stone");
        assert_eq!(get_path_type_static(&mut g, 0, 64, 0), PathType::Walkable);
        g.set(1, 64, 0, "cactus");
        assert_eq!(get_path_type_static(&mut g, 0, 64, 0), PathType::DangerOther);
        g.set(1, 64, 0, "water[level=0]");
        assert_eq!(get_path_type_static(&mut g, 0, 64, 0), PathType::WaterBorder);
    }

    #[test]
    fn chunk_block_cache_neighbors_match_generic() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let tb = table();
        let mut w = World::new(0, &std::env::temp_dir().to_string_lossy(), false);
        let stone = b.default_state("stone");
        let fire = b.default_state("fire");
        let water = b.parse_state("water[level=0]").unwrap();
        let mut c = rine_world::Chunk::new(ChunkPos::new(0, 0));
        for x in 0..16 {
            for z in 0..16 {
                c.set_raw(x, 63, z, stone);
            }
        }
        c.set_raw(6, 64, 6, fire);
        c.set_raw(14, 64, 8, water);
        c.finish_bulk();
        w.chunks.insert(ChunkPos::new(0, 0), crate::game::world::ChunkSlot {
            chunk: Box::new(c),
            frame: None,
            forget_frame: None,
            viewers: Vec::new(),
            idle_since: 0,
            uid: 1,
        });

        let mut cache = ChunkBlockCache::new(&w);
        for (x, z) in [(5, 6), (8, 8), (13, 8), (15, 8)] {
            let fast = cache.check_neighbors(tb, x, 64, z);
            let generic = check_neighbour_blocks(&mut cache, tb, x, 64, z, PathType::Walkable);
            assert_eq!(fast, generic, "mismatch at ({x}, 64, {z})");
        }
        assert_eq!(cache.check_neighbors(tb, 5, 64, 6), PathType::DangerFire);
        assert_eq!(cache.check_neighbors(tb, 13, 64, 8), PathType::WaterBorder);
        assert_eq!(cache.check_neighbors(tb, 8, 64, 8), PathType::Walkable);
    }
}
