//! AI sensory, targeting, player spatial index, Amanatides-Woo DDA line-of-sight,
//! and vanilla random-position generators (`LandRandomPos`, `DefaultRandomPos`).

use super::mobs::next_int;
use super::path_type::{floor_level, get_path_type_static, table, BlockLookup, PT_WATER};
use crate::game::player::Player;
use ahash::AHashMap;
use rine_world::{ChunkPos, MAX_Y, MIN_Y};
use std::sync::OnceLock;

pub const FOOD_WHEAT: u8 = 1 << 0;
pub const FOOD_PIG: u8 = 1 << 1;
pub const FOOD_SEEDS: u8 = 1 << 2;
pub const FOOD_RABBIT: u8 = 1 << 3;

pub fn tempt_food_mask(item_id: u32) -> u8 {
    static LUT: OnceLock<Vec<u8>> = OnceLock::new();
    let tbl = LUT.get_or_init(|| {
        let items = &rine_data::get().items;
        items
            .items
            .iter()
            .map(|info| match info.name.strip_prefix("minecraft:").unwrap_or(&info.name) {
                "wheat" => FOOD_WHEAT,
                "carrot" => FOOD_PIG | FOOD_RABBIT,
                "potato" | "beetroot" => FOOD_PIG,
                "golden_carrot" | "dandelion" => FOOD_RABBIT,
                "wheat_seeds" | "melon_seeds" | "pumpkin_seeds" | "beetroot_seeds" | "torchflower_seeds" | "pitcher_pod" => FOOD_SEEDS,
                _ => 0,
            })
            .collect()
    });
    tbl.get(item_id as usize).copied().unwrap_or(0)
}

pub fn turtle_egg_block_id() -> u16 {
    static ID: OnceLock<u16> = OnceLock::new();
    *ID.get_or_init(|| rine_data::get().blocks.block("turtle_egg").map_or(u16::MAX, |b| b.id as u16))
}

pub fn edible_grass_lut(st: u16) -> u8 {
    // 1 = short_grass/fern (destroy), 2 = grass_block (turn into dirt)
    static LUT: OnceLock<Vec<u8>> = OnceLock::new();
    let tbl = LUT.get_or_init(|| {
        let b = &rine_data::get().blocks;
        (0..b.states.len())
            .map(|s| {
                let name = b.block_of(s as u16).name.as_str();
                let short = name.strip_prefix("minecraft:").unwrap_or(name);
                match short {
                    "short_grass" | "fern" | "short_dry_grass" => 1,
                    "grass_block" => 2,
                    _ => 0,
                }
            })
            .collect()
    });
    tbl.get(st as usize).copied().unwrap_or(0)
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MobTarget {
    Player(usize),
    Mob(i32),
}

#[derive(Copy, Clone, Debug)]
pub struct TargetSnap {
    pub pos: [f64; 3],
    pub eye_y: f64,
    pub width: f32,
}

#[derive(Clone, Copy, Debug)]
pub enum ProjectileShot {
    Arrow { start: [f64; 3], vel: [f64; 3], damage: f32 },
    Snowball { start: [f64; 3], vel: [f64; 3] },
    SmallFireball { start: [f64; 3], vel: [f64; 3] },
    LargeFireball { start: [f64; 3], vel: [f64; 3], power: u8 },
    DragonFireball { start: [f64; 3], vel: [f64; 3] },
    WitherSkull { start: [f64; 3], vel: [f64; 3], dangerous: bool },
    BreezeWindCharge { start: [f64; 3], vel: [f64; 3] },
    ShulkerBullet { start: [f64; 3], target_player: Option<usize>, target_mob: Option<i32> },
    LlamaSpit { start: [f64; 3], vel: [f64; 3] },
    SplashPotion { start: [f64; 3], vel: [f64; 3], effect: u8 },
    EvokerFangs { pos: [f64; 3] },
    SummonVex { pos: [f64; 3] },
    SonicBoom { target_player: Option<usize>, target_mob: Option<i32>, damage: f32 },
    GuardianLaser { target_player: Option<usize>, target_mob: Option<i32>, damage: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecialRangedKind {
    Blaze,
    Ghast,
    Witch,
    SnowGolem,
    Llama,
    Breeze,
    Shulker,
    Guardian,
    Evoker,
    Warden,
    Wither,
    EnderDragon,
}

#[derive(Clone, Copy, Debug)]
pub struct PlayerSnap {
    pub slot: usize,
    pub eid: i32,
    pub pos: [f64; 3],
    pub eye_y: f64,
    pub look_dir: [f32; 3],
    pub width: f32,
    pub gamemode: u8,
    pub dead: bool,
    pub held_main: u32,
    pub held_off: u32,
}

/// Fast spatial lookup of alive non-spectator players for AI targeting and despawn checks.
pub struct PlayerIndex {
    list: Vec<PlayerSnap>,
    grid: Option<AHashMap<ChunkPos, Vec<usize>>>,
}

impl PlayerIndex {
    pub fn from_players(players: &[Option<Player>]) -> Self {
        let mut list = Vec::new();
        for p in players.iter().flatten() {
            let yr = (p.yaw as f64).to_radians();
            let pr = (p.pitch as f64).to_radians();
            let cp = pr.cos();
            list.push(PlayerSnap {
                slot: p.slot,
                eid: p.eid,
                pos: p.pos,
                eye_y: p.pos[1] + if p.sneaking { 1.27 } else { 1.62 },
                look_dir: [(-yr.sin() * cp) as f32, (-pr.sin()) as f32, (yr.cos() * cp) as f32],
                width: 0.6,
                gamemode: p.gamemode,
                dead: p.dead,
                held_main: p.inv.hotbar(p.held).item,
                held_off: p.inv.slots[45].item,
            });
        }
        let grid = if list.len() > 32 {
            let mut g: AHashMap<ChunkPos, Vec<usize>> = AHashMap::with_capacity(list.len());
            for (idx, p) in list.iter().enumerate() {
                let cp = ChunkPos::of_block(p.pos[0].floor() as i32, p.pos[2].floor() as i32);
                g.entry(cp).or_default().push(idx);
            }
            Some(g)
        } else {
            None
        };
        Self { list, grid }
    }

    pub fn nearest_tempting(&self, pos: [f64; 3], food_mask: u8, max_dist_sq: f64) -> Option<usize> {
        let mut best: Option<(usize, f64)> = None;
        if let Some(grid) = &self.grid {
            let r = (max_dist_sq.sqrt() / 16.0).ceil() as i32 + 1;
            let cx = pos[0].floor() as i32 >> 4;
            let cz = pos[2].floor() as i32 >> 4;
            for dx in -r..=r {
                for dz in -r..=r {
                    if let Some(bucket) = grid.get(&ChunkPos::new(cx + dx, cz + dz)) {
                        for &i in bucket {
                            let p = &self.list[i];
                            if p.dead || p.gamemode == 3 {
                                continue;
                            }
                            let held = tempt_food_mask(p.held_main) | tempt_food_mask(p.held_off);
                            if (held & food_mask) == 0 {
                                continue;
                            }
                            let d2 = dist_sq(pos, p.pos);
                            if d2 <= max_dist_sq && best.is_none_or(|(_, bd)| d2 < bd) {
                                best = Some((p.slot, d2));
                            }
                        }
                    }
                }
            }
        } else {
            for p in &self.list {
                if p.dead || p.gamemode == 3 {
                    continue;
                }
                let held = tempt_food_mask(p.held_main) | tempt_food_mask(p.held_off);
                if (held & food_mask) == 0 {
                    continue;
                }
                let d2 = dist_sq(pos, p.pos);
                if d2 <= max_dist_sq && best.is_none_or(|(_, bd)| d2 < bd) {
                    best = Some((p.slot, d2));
                }
            }
        }
        best.map(|(slot, _)| slot)
    }

    pub fn raycast_player(
        &self,
        start: [f64; 3],
        vel: [f64; 3],
        max_t: f64,
        skip_eid: i32,
        ray_aabb_t: impl Fn([f64; 3], [f64; 3], [f64; 6]) -> Option<f64>,
    ) -> Option<(usize, f64)> {
        let mut best: Option<(usize, f64)> = None;
        if let Some(grid) = &self.grid {
            let ex = start[0] + vel[0] * max_t;
            let ez = start[2] + vel[2] * max_t;
            let x0 = (start[0].min(ex) - 1.0).floor() as i32 >> 4;
            let x1 = (start[0].max(ex) + 1.0).floor() as i32 >> 4;
            let z0 = (start[2].min(ez) - 1.0).floor() as i32 >> 4;
            let z1 = (start[2].max(ez) + 1.0).floor() as i32 >> 4;
            for cx in x0..=x1 {
                for cz in z0..=z1 {
                    if let Some(bucket) = grid.get(&ChunkPos::new(cx, cz)) {
                        for &i in bucket {
                            let p = &self.list[i];
                            if p.dead || p.gamemode == 3 || (skip_eid != 0 && p.eid == skip_eid) {
                                continue;
                            }
                            let bb = [p.pos[0] - 0.6, p.pos[1] - 0.3, p.pos[2] - 0.6, p.pos[0] + 0.6, p.pos[1] + 2.1, p.pos[2] + 0.6];
                            if let Some(t) = ray_aabb_t(start, vel, bb) {
                                if t <= max_t && best.is_none_or(|(_, bt)| t < bt) {
                                    best = Some((p.slot, t));
                                }
                            }
                        }
                    }
                }
            }
        } else {
            for p in &self.list {
                if p.dead || p.gamemode == 3 || (skip_eid != 0 && p.eid == skip_eid) {
                    continue;
                }
                let bb = [p.pos[0] - 0.6, p.pos[1] - 0.3, p.pos[2] - 0.6, p.pos[0] + 0.6, p.pos[1] + 2.1, p.pos[2] + 0.6];
                if let Some(t) = ray_aabb_t(start, vel, bb) {
                    if t <= max_t && best.is_none_or(|(_, bt)| t < bt) {
                        best = Some((p.slot, t));
                    }
                }
            }
        }
        best
    }

    #[inline]
    pub fn by_slot(&self, slot: usize) -> Option<&PlayerSnap> {
        self.list.iter().find(|p| p.slot == slot)
    }

    pub fn nearest_player(&self, pos: [f64; 3], max_dist: f64, targetable_only: bool) -> Option<(&PlayerSnap, f64)> {
        let max_sq = max_dist * max_dist;
        let mut best: Option<(usize, f64)> = None;
        if let Some(grid) = &self.grid {
            let r = (max_dist / 16.0).ceil() as i32 + 1;
            let cx = pos[0].floor() as i32 >> 4;
            let cz = pos[2].floor() as i32 >> 4;
            for dx in -r..=r {
                for dz in -r..=r {
                    if let Some(bucket) = grid.get(&ChunkPos::new(cx + dx, cz + dz)) {
                        for &i in bucket {
                            let p = &self.list[i];
                            if p.gamemode == 3 || (targetable_only && (p.dead || p.gamemode == 1)) {
                                continue;
                            }
                            let d2 = dist_sq(pos, p.pos);
                            if d2 <= max_sq && best.is_none_or(|(_, bd)| d2 < bd) {
                                best = Some((i, d2));
                            }
                        }
                    }
                }
            }
        } else {
            for (i, p) in self.list.iter().enumerate() {
                if p.gamemode == 3 || (targetable_only && (p.dead || p.gamemode == 1)) {
                    continue;
                }
                let d2 = dist_sq(pos, p.pos);
                if d2 <= max_sq && best.is_none_or(|(_, bd)| d2 < bd) {
                    best = Some((i, d2));
                }
            }
        }
        best.map(|(i, d2)| (&self.list[i], d2))
    }

    pub fn nearest_any_player_d2(&self, pos: [f64; 3]) -> Option<f64> {
        if self.list.is_empty() {
            return None;
        }
        if let Some(grid) = &self.grid {
            let cx = pos[0].floor() as i32 >> 4;
            let cz = pos[2].floor() as i32 >> 4;
            let mut best: Option<f64> = None;
            for dx in -8..=8 {
                for dz in -8..=8 {
                    if let Some(bucket) = grid.get(&ChunkPos::new(cx + dx, cz + dz)) {
                        for &i in bucket {
                            let p = &self.list[i];
                            if p.gamemode == 3 {
                                continue;
                            }
                            let d2 = dist_sq(pos, p.pos);
                            if best.is_none_or(|b| d2 < b) {
                                best = Some(d2);
                            }
                        }
                    }
                }
            }
            if best.is_some() {
                return best;
            }
            return self.list.iter().any(|p| p.gamemode != 3).then_some(129.0 * 129.0);
        }
        let mut best: Option<f64> = None;
        for p in &self.list {
            if p.gamemode == 3 {
                continue;
            }
            let d2 = dist_sq(pos, p.pos);
            if best.is_none_or(|b| d2 < b) {
                best = Some(d2);
            }
        }
        best
    }
}

/// Vanilla `Enderman.isBeingStaredBy0` dot-product check (`dot > 1.0 - 0.025 / dist`).
#[inline]
pub fn is_being_stared_at(mob_pos: [f64; 3], mob_eye_y: f64, p: &PlayerSnap) -> bool {
    let dx = mob_pos[0] - p.pos[0];
    let dy = mob_eye_y - p.eye_y;
    let dz = mob_pos[2] - p.pos[2];
    let len = (dx * dx + dy * dy + dz * dz).sqrt();
    if len < 1e-4 || len > 64.0 {
        return false;
    }
    let dot = (dx * p.look_dir[0] as f64 + dy * p.look_dir[1] as f64 + dz * p.look_dir[2] as f64) / len;
    dot > 1.0 - 0.025 / len
}

#[inline]
pub fn dist_sq(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

/// Zero-allocation 3D Amanatides-Woo DDA voxel raycast for vanilla `Sensing.hasLineOfSight`.
pub fn has_line_of_sight<L: BlockLookup>(lookup: &mut L, from: [f64; 3], to: [f64; 3]) -> bool {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let dz = to[2] - from[2];
    let dist_sq = dx * dx + dy * dy + dz * dz;
    if dist_sq < 1e-6 {
        return true;
    }
    if dist_sq > 128.0 * 128.0 {
        return false;
    }

    let mut x = from[0].floor() as i32;
    let mut y = from[1].floor() as i32;
    let mut z = from[2].floor() as i32;
    let end_x = to[0].floor() as i32;
    let end_y = to[1].floor() as i32;
    let end_z = to[2].floor() as i32;

    let step_x = if dx > 0.0 { 1 } else if dx < 0.0 { -1 } else { 0 };
    let step_y = if dy > 0.0 { 1 } else if dy < 0.0 { -1 } else { 0 };
    let step_z = if dz > 0.0 { 1 } else if dz < 0.0 { -1 } else { 0 };

    let t_delta_x = if step_x != 0 { (1.0 / dx).abs() } else { f64::INFINITY };
    let t_delta_y = if step_y != 0 { (1.0 / dy).abs() } else { f64::INFINITY };
    let t_delta_z = if step_z != 0 { (1.0 / dz).abs() } else { f64::INFINITY };

    let mut t_max_x = if step_x > 0 {
        ((x as f64 + 1.0) - from[0]) * t_delta_x
    } else if step_x < 0 {
        (from[0] - x as f64) * t_delta_x
    } else {
        f64::INFINITY
    };
    let mut t_max_y = if step_y > 0 {
        ((y as f64 + 1.0) - from[1]) * t_delta_y
    } else if step_y < 0 {
        (from[1] - y as f64) * t_delta_y
    } else {
        f64::INFINITY
    };
    let mut t_max_z = if step_z > 0 {
        ((z as f64 + 1.0) - from[2]) * t_delta_z
    } else if step_z < 0 {
        (from[2] - z as f64) * t_delta_z
    } else {
        f64::INFINITY
    };

    let tb = table();
    for _ in 0..200 {
        if x == end_x && y == end_y && z == end_z {
            return true;
        }
        if t_max_x < t_max_y {
            if t_max_x < t_max_z {
                x += step_x;
                t_max_x += t_delta_x;
            } else {
                z += step_z;
                t_max_z += t_delta_z;
            }
        } else if t_max_y < t_max_z {
            y += step_y;
            t_max_y += t_delta_y;
        } else {
            z += step_z;
            t_max_z += t_delta_z;
        }
        if y < MIN_Y || y > MAX_Y {
            return false;
        }
        if x == end_x && y == end_y && z == end_z {
            return true;
        }
        let st = lookup.get_block(x, y, z);
        if st != 0 && (tb.flags(st) & super::path_type::PT_BLOCKS_LIGHT) != 0 {
            return false;
        }
    }
    false
}

/// Vanilla `LandRandomPos.getPos`: tries up to 10 random candidates and returns the best walkable pos.
pub fn land_random_pos<L: BlockLookup>(
    lookup: &mut L,
    rng: &mut u64,
    origin: [f64; 3],
    xz_range: i32,
    y_range: i32,
    avoid_water: bool,
) -> Option<[i32; 3]> {
    let ox = origin[0].floor() as i32;
    let oy = origin[1].floor() as i32;
    let oz = origin[2].floor() as i32;
    let tb = table();
    let mut best: Option<[i32; 3]> = None;
    let mut best_score = f32::NEG_INFINITY;

    for _ in 0..10 {
        let rx = ox + next_int(rng, 2 * xz_range + 1) - xz_range;
        let ry = (oy + next_int(rng, 2 * y_range + 1) - y_range).clamp(MIN_Y + 1, MAX_Y - 2);
        let rz = oz + next_int(rng, 2 * xz_range + 1) - xz_range;
        if !lookup.is_chunk_loaded(rx >> 4, rz >> 4) {
            continue;
        }
        let mut sy = ry;
        if (tb.flags(lookup.get_block(rx, sy, rz)) & super::path_type::PT_SOLID) != 0 {
            while sy < MAX_Y - 1 && (tb.flags(lookup.get_block(rx, sy, rz)) & super::path_type::PT_SOLID) != 0 && sy < ry + 4 {
                sy += 1;
            }
        } else {
            let mut down = 0;
            while sy > MIN_Y + 1 && down < 6 && (tb.flags(lookup.get_block(rx, sy - 1, rz)) & super::path_type::PT_SOLID) == 0 {
                sy -= 1;
                down += 1;
            }
        }
        let st = lookup.get_block(rx, sy, rz);
        if avoid_water && (tb.flags(st) & PT_WATER) != 0 {
            continue;
        }
        let pt = get_path_type_static(lookup, rx, sy, rz);
        if pt.default_malus() < 0.0 || (avoid_water && pt == super::path_type::PathType::Water) {
            continue;
        }
        let fy = floor_level(lookup, rx, sy, rz);
        if fy < (sy - 2) as f64 {
            continue;
        }
        let score = 0.0 - pt.default_malus();
        if score > best_score {
            best_score = score;
            best = Some([rx, sy, rz]);
        }
    }
    best
}

/// Computes a flee position away from `threat_pos` (vanilla `DefaultRandomPos.getPosAway`).
pub fn pos_away_from<L: BlockLookup>(
    lookup: &mut L,
    rng: &mut u64,
    origin: [f64; 3],
    threat: [f64; 3],
    xz_range: i32,
    y_range: i32,
) -> Option<[i32; 3]> {
    let dx = origin[0] - threat[0];
    let dz = origin[2] - threat[2];
    let len = (dx * dx + dz * dz).sqrt().max(1e-3);
    let nx = dx / len;
    let nz = dz / len;
    let ox = origin[0].floor() as i32;
    let oy = origin[1].floor() as i32;
    let oz = origin[2].floor() as i32;
    let tb = table();
    for _ in 0..10 {
        let rx = ox + (nx * xz_range as f64) as i32 + next_int(rng, xz_range + 1) - xz_range / 2;
        let ry = (oy + next_int(rng, 2 * y_range + 1) - y_range).clamp(MIN_Y + 1, MAX_Y - 2);
        let rz = oz + (nz * xz_range as f64) as i32 + next_int(rng, xz_range + 1) - xz_range / 2;
        if !lookup.is_chunk_loaded(rx >> 4, rz >> 4) {
            continue;
        }
        if dist_sq([rx as f64, ry as f64, rz as f64], threat) < dist_sq(origin, threat) {
            continue;
        }
        let mut sy = ry;
        while sy > MIN_Y + 1 && (tb.flags(lookup.get_block(rx, sy - 1, rz)) & super::path_type::PT_SOLID) == 0 && ry - sy < 6 {
            sy -= 1;
        }
        if get_path_type_static(lookup, rx, sy, rz).default_malus() == 0.0 {
            return Some([rx, sy, rz]);
        }
    }
    land_random_pos(lookup, rng, origin, xz_range, y_range, true)
}
