//! Zero-allocation vanilla 26.3 `GoalSelector`, goals, `RandomPos`, and Amanatides-Woo DDA `Sensing`.

use super::control::{LookControl, MoveControl, PathNavigation};
use super::mobs::{next_f32, next_f64, next_int, MobArchetype, MobProfile};
use super::path_type::{floor_level, get_path_type_static, table, BlockLookup, PT_WATER};
use crate::game::player::Player;
use ahash::AHashMap;
use rine_world::{ChunkPos, MAX_Y, MIN_Y};

pub const FLAG_MOVE: u8 = 1 << 0;
pub const FLAG_LOOK: u8 = 1 << 1;
pub const FLAG_JUMP: u8 = 1 << 2;
pub const FLAG_TARGET: u8 = 1 << 3;

#[derive(Clone, Copy, Debug)]
pub struct PlayerSnap {
    pub slot: usize,
    pub pos: [f64; 3],
    pub eye_y: f64,
    pub width: f32,
    pub gamemode: u8,
    pub dead: bool,
}

/// Fast spatial lookup of alive non-spectator players for AI targeting and despawn checks.
pub struct PlayerIndex {
    pub list: Vec<PlayerSnap>,
    grid: Option<AHashMap<ChunkPos, Vec<usize>>>,
}

impl PlayerIndex {
    pub fn from_players(players: &[Option<Player>]) -> Self {
        let mut list = Vec::new();
        for p in players.iter().flatten() {
            list.push(PlayerSnap {
                slot: p.slot,
                pos: p.pos,
                eye_y: p.pos[1] + if p.sneaking { 1.27 } else { 1.62 },
                width: 0.6,
                gamemode: p.gamemode,
                dead: p.dead,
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

    #[cfg(test)]
    pub fn from_snaps(list: Vec<PlayerSnap>) -> Self {
        Self { list, grid: None }
    }

    #[inline]
    pub fn by_slot(&self, slot: usize) -> Option<&PlayerSnap> {
        self.list.iter().find(|p| p.slot == slot)
    }

    /// Nearest survival/adventure alive player squared distance (used for despawn & targeting).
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

#[inline]
pub fn dist_sq(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

/// Fast 3D Amanatides-Woo grid-traversal DDA line-of-sight check (`LivingEntity.hasLineOfSight`).
pub fn has_line_of_sight<L: BlockLookup>(lookup: &mut L, from: [f64; 3], to: [f64; 3]) -> bool {
    if dist_sq(from, to) > 128.0 * 128.0 {
        return false;
    }
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let dz = to[2] - from[2];
    let len_sq = dx * dx + dy * dy + dz * dz;
    if len_sq < 1.0E-7 {
        return true;
    }

    let tb = table();
    let mut x = from[0].floor() as i32;
    let mut y = from[1].floor() as i32;
    let mut z = from[2].floor() as i32;
    let end_x = to[0].floor() as i32;
    let end_y = to[1].floor() as i32;
    let end_z = to[2].floor() as i32;

    let step_x = if dx > 0.0 { 1 } else if dx < 0.0 { -1 } else { 0 };
    let step_y = if dy > 0.0 { 1 } else if dy < 0.0 { -1 } else { 0 };
    let step_z = if dz > 0.0 { 1 } else if dz < 0.0 { -1 } else { 0 };

    let inv_dx = if dx != 0.0 { 1.0 / dx.abs() } else { f64::INFINITY };
    let inv_dy = if dy != 0.0 { 1.0 / dy.abs() } else { f64::INFINITY };
    let inv_dz = if dz != 0.0 { 1.0 / dz.abs() } else { f64::INFINITY };

    let mut t_max_x = if dx > 0.0 {
        ((x as f64 + 1.0) - from[0]) * inv_dx
    } else if dx < 0.0 {
        (from[0] - x as f64) * inv_dx
    } else {
        f64::INFINITY
    };
    let mut t_max_y = if dy > 0.0 {
        ((y as f64 + 1.0) - from[1]) * inv_dy
    } else if dy < 0.0 {
        (from[1] - y as f64) * inv_dy
    } else {
        f64::INFINITY
    };
    let mut t_max_z = if dz > 0.0 {
        ((z as f64 + 1.0) - from[2]) * inv_dz
    } else if dz < 0.0 {
        (from[2] - z as f64) * inv_dz
    } else {
        f64::INFINITY
    };

    for step in 0..256 {
        if step > 0 {
            let st = lookup.get_block(x, y, z);
            if st != 0 && (tb.flags(st) & super::path_type::PT_NO_COLLISION) == 0 {
                // Full cube always occludes; partial colliders treated conservatively by floor_y
                if tb.floor_y(st) >= 0.99 {
                    return false;
                }
            }
        }
        if x == end_x && y == end_y && z == end_z {
            return true;
        }
        if t_max_x < t_max_y {
            if t_max_x < t_max_z {
                x += step_x;
                t_max_x += inv_dx;
            } else {
                z += step_z;
                t_max_z += inv_dz;
            }
        } else if t_max_y < t_max_z {
            y += step_y;
            t_max_y += inv_dy;
        } else {
            z += step_z;
            t_max_z += inv_dz;
        }
        if y < MIN_Y || y > MAX_Y {
            return true;
        }
    }
    true
}

/// Vanilla `DefaultRandomPos.getPos` / `LandRandomPos.getPos` (10 random candidate probes).
pub fn land_random_pos<L: BlockLookup>(
    lookup: &mut L,
    rng: &mut u64,
    pos: [f64; 3],
    xz_range: i32,
    y_range: i32,
    avoid_water: bool,
) -> Option<[i32; 3]> {
    let tb = table();
    let bx = pos[0].floor() as i32;
    let by = pos[1].floor() as i32;
    let bz = pos[2].floor() as i32;
    let mut best: Option<([i32; 3], f32)> = None;

    for _ in 0..10 {
        let dx = next_int(rng, 2 * xz_range + 1) - xz_range;
        let dz = next_int(rng, 2 * xz_range + 1) - xz_range;
        let dy = next_int(rng, 2 * y_range + 1) - y_range;
        let tx = bx + dx;
        let mut ty = (by + dy).clamp(MIN_Y + 1, MAX_Y - 1);
        let tz = bz + dz;
        if !lookup.is_chunk_loaded(tx >> 4, tz >> 4) {
            continue;
        }
        // Move down to ground or up out of solid
        if (tb.flags(lookup.get_block(tx, ty, tz)) & super::path_type::PT_SOLID) != 0 {
            while ty < MAX_Y && (tb.flags(lookup.get_block(tx, ty, tz)) & super::path_type::PT_SOLID) != 0 {
                ty += 1;
            }
        } else {
            let mut down = 0;
            while ty > MIN_Y + 1 && lookup.get_block(tx, ty - 1, tz) == 0 && down < 6 {
                ty -= 1;
                down += 1;
            }
        }
        if avoid_water && (tb.flags(lookup.get_block(tx, ty, tz)) & PT_WATER) != 0 {
            continue;
        }
        let pt = get_path_type_static(lookup, tx, ty, tz);
        let malus = pt.default_malus();
        if malus < 0.0 {
            continue;
        }
        // Vanilla `getWalkTargetValue` favors grass/ground at same height or higher openness
        let score = 0.5 - malus * 0.1;
        let _ = floor_level(lookup, tx, ty, tz);
        if best.is_none_or(|(_, s)| score > s) {
            best = Some(([tx, ty, tz], score));
        }
    }
    best.map(|(p, _)| p)
}

#[derive(Clone, Debug)]
pub enum GoalKind {
    Float,
    Panic {
        speed_mod: f64,
        pos: [i32; 3],
        active: bool,
    },
    Swell,
    FleeSun {
        speed_mod: f64,
        pos: [i32; 3],
    },
    MeleeAttack {
        speed_mod: f64,
        following_even_if_not_seen: bool,
        pathed_pos: [f64; 3],
        ticks_until_repath: i32,
        ticks_until_attack: i32,
    },
    WaterAvoidingRandomStroll {
        speed_mod: f64,
        interval: i32,
        wanted: [i32; 3],
    },
    LookAtPlayer {
        look_distance: f32,
        probability: f32,
        target_slot: Option<usize>,
        look_time: i32,
    },
    RandomLookAround {
        rel_x: f64,
        rel_z: f64,
        look_time: i32,
    },
    HurtByTarget {
        last_timestamp: i32,
    },
    NearestAttackablePlayer {
        random_interval: i32,
        must_see: bool,
        unseen_ticks: i32,
        spider_day_check: bool,
    },
}

impl GoalKind {
    #[inline]
    pub const fn flags(&self) -> u8 {
        match self {
            GoalKind::Float => FLAG_JUMP,
            GoalKind::Panic { .. } | GoalKind::Swell | GoalKind::FleeSun { .. } | GoalKind::WaterAvoidingRandomStroll { .. } => FLAG_MOVE,
            GoalKind::MeleeAttack { .. } | GoalKind::RandomLookAround { .. } => FLAG_MOVE | FLAG_LOOK,
            GoalKind::LookAtPlayer { .. } => FLAG_LOOK,
            GoalKind::HurtByTarget { .. } | GoalKind::NearestAttackablePlayer { .. } => FLAG_TARGET,
        }
    }

    #[inline]
    pub const fn requires_update_every_tick(&self) -> bool {
        matches!(self, GoalKind::Float | GoalKind::Swell | GoalKind::MeleeAttack { .. })
    }
}

#[derive(Clone, Debug)]
pub struct GoalSlot {
    pub priority: u8,
    pub running: bool,
    pub kind: GoalKind,
}

#[derive(Clone, Debug)]
pub struct GoalSelector<const N: usize> {
    pub slots: [Option<GoalSlot>; N],
    pub len: usize,
    pub locked_flags: [u8; 4], // index 0..4 => NONE(255) or owner slot index
}

impl<const N: usize> Default for GoalSelector<N> {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
            len: 0,
            locked_flags: [u8::MAX; 4],
        }
    }
}

impl<const N: usize> GoalSelector<N> {
    pub fn add(&mut self, priority: u8, kind: GoalKind) {
        if self.len < N {
            self.slots[self.len] = Some(GoalSlot { priority, running: false, kind });
            self.len += 1;
        }
    }

    #[inline]
    fn can_replace_all_flags(&self, slot_idx: usize, flags: u8, priority: u8) -> bool {
        for bit in 0..4 {
            if (flags & (1 << bit)) != 0 {
                let owner = self.locked_flags[bit];
                if owner != u8::MAX && owner as usize != slot_idx {
                    if let Some(other) = &self.slots[owner as usize] {
                        // Lower priority number = higher precedence; vanilla Goal.isInterruptable() = true for these goals
                        if priority >= other.priority {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }
}

/// Mutable mob snapshot passed cleanly into goal evaluation.
pub struct GoalMob<'a> {
    pub eid: i32,
    pub pos: [f64; 3],
    pub eye_y: f64,
    pub width: f32,
    pub in_water: bool,
    pub in_lava: bool,
    pub fire_ticks: i16,
    pub climbing: bool,
    pub is_baby: bool,
    pub prof: &'static MobProfile,
    pub rng: &'a mut u64,
    pub jumping: &'a mut bool,
    pub target_player: &'a mut Option<usize>,
    pub last_hurt_by_player: Option<usize>,
    pub last_hurt_timestamp: i32,
    pub swell_dir: &'a mut i8,
    pub move_ctrl: &'a mut MoveControl,
    pub look_ctrl: &'a mut LookControl,
    pub nav: &'a mut PathNavigation,
    pub attack_out: &'a mut Option<(usize, f32)>,
}

pub fn register_default_goals(_ty: u16, p: &MobProfile) -> (GoalSelector<8>, GoalSelector<3>) {
    let mut g: GoalSelector<8> = GoalSelector::default();
    let mut t: GoalSelector<3> = GoalSelector::default();

    match p.archetype {
        MobArchetype::PassiveAnimal => {
            g.add(0, GoalKind::Float);
            g.add(1, GoalKind::Panic { speed_mod: 1.25, pos: [0; 3], active: false });
            g.add(6, GoalKind::WaterAvoidingRandomStroll { speed_mod: p.stroll_speed_mod as f64, interval: 120, wanted: [0; 3] });
            g.add(7, GoalKind::LookAtPlayer { look_distance: 6.0, probability: 0.02, target_slot: None, look_time: 0 });
            g.add(8, GoalKind::RandomLookAround { rel_x: 0.0, rel_z: 0.0, look_time: 0 });
        }
        MobArchetype::GenericPassive | MobArchetype::Aquatic | MobArchetype::FlyingAmbient => {
            g.add(0, GoalKind::Float);
            if p.attack_damage > 0.0 {
                g.add(3, GoalKind::MeleeAttack { speed_mod: p.attack_speed_mod as f64, following_even_if_not_seen: true, pathed_pos: [0.0; 3], ticks_until_repath: 0, ticks_until_attack: 0 });
                t.add(1, GoalKind::HurtByTarget { last_timestamp: 0 });
            } else {
                g.add(1, GoalKind::Panic { speed_mod: 1.25, pos: [0; 3], active: false });
            }
            g.add(6, GoalKind::WaterAvoidingRandomStroll { speed_mod: p.stroll_speed_mod as f64, interval: 120, wanted: [0; 3] });
            g.add(7, GoalKind::LookAtPlayer { look_distance: 8.0, probability: 0.02, target_slot: None, look_time: 0 });
            g.add(8, GoalKind::RandomLookAround { rel_x: 0.0, rel_z: 0.0, look_time: 0 });
        }
        MobArchetype::Zombie => {
            g.add(2, GoalKind::MeleeAttack { speed_mod: p.attack_speed_mod as f64, following_even_if_not_seen: false, pathed_pos: [0.0; 3], ticks_until_repath: 0, ticks_until_attack: 0 });
            g.add(7, GoalKind::WaterAvoidingRandomStroll { speed_mod: 1.0, interval: 120, wanted: [0; 3] });
            g.add(8, GoalKind::LookAtPlayer { look_distance: 8.0, probability: 0.02, target_slot: None, look_time: 0 });
            g.add(8, GoalKind::RandomLookAround { rel_x: 0.0, rel_z: 0.0, look_time: 0 });
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0 });
            t.add(2, GoalKind::NearestAttackablePlayer { random_interval: 10, must_see: true, unseen_ticks: 0, spider_day_check: false });
        }
        MobArchetype::Skeleton => {
            g.add(3, GoalKind::FleeSun { speed_mod: 1.0, pos: [0; 3] });
            g.add(4, GoalKind::MeleeAttack { speed_mod: p.attack_speed_mod as f64, following_even_if_not_seen: false, pathed_pos: [0.0; 3], ticks_until_repath: 0, ticks_until_attack: 0 });
            g.add(5, GoalKind::WaterAvoidingRandomStroll { speed_mod: 1.0, interval: 120, wanted: [0; 3] });
            g.add(6, GoalKind::LookAtPlayer { look_distance: 8.0, probability: 0.02, target_slot: None, look_time: 0 });
            g.add(6, GoalKind::RandomLookAround { rel_x: 0.0, rel_z: 0.0, look_time: 0 });
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0 });
            t.add(2, GoalKind::NearestAttackablePlayer { random_interval: 10, must_see: true, unseen_ticks: 0, spider_day_check: false });
        }
        MobArchetype::Creeper => {
            g.add(1, GoalKind::Float);
            g.add(2, GoalKind::Swell);
            g.add(4, GoalKind::MeleeAttack { speed_mod: p.attack_speed_mod as f64, following_even_if_not_seen: false, pathed_pos: [0.0; 3], ticks_until_repath: 0, ticks_until_attack: 0 });
            g.add(5, GoalKind::WaterAvoidingRandomStroll { speed_mod: 0.8, interval: 120, wanted: [0; 3] });
            g.add(6, GoalKind::LookAtPlayer { look_distance: 8.0, probability: 0.02, target_slot: None, look_time: 0 });
            g.add(6, GoalKind::RandomLookAround { rel_x: 0.0, rel_z: 0.0, look_time: 0 });
            t.add(1, GoalKind::NearestAttackablePlayer { random_interval: 10, must_see: true, unseen_ticks: 0, spider_day_check: false });
            t.add(2, GoalKind::HurtByTarget { last_timestamp: 0 });
        }
        MobArchetype::Spider => {
            g.add(1, GoalKind::Float);
            g.add(4, GoalKind::MeleeAttack { speed_mod: p.attack_speed_mod as f64, following_even_if_not_seen: true, pathed_pos: [0.0; 3], ticks_until_repath: 0, ticks_until_attack: 0 });
            g.add(5, GoalKind::WaterAvoidingRandomStroll { speed_mod: 0.8, interval: 120, wanted: [0; 3] });
            g.add(6, GoalKind::LookAtPlayer { look_distance: 8.0, probability: 0.02, target_slot: None, look_time: 0 });
            g.add(6, GoalKind::RandomLookAround { rel_x: 0.0, rel_z: 0.0, look_time: 0 });
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0 });
            t.add(2, GoalKind::NearestAttackablePlayer { random_interval: 10, must_see: true, unseen_ticks: 0, spider_day_check: true });
        }
        MobArchetype::GenericHostile => {
            g.add(1, GoalKind::Float);
            g.add(4, GoalKind::MeleeAttack { speed_mod: p.attack_speed_mod as f64, following_even_if_not_seen: false, pathed_pos: [0.0; 3], ticks_until_repath: 0, ticks_until_attack: 0 });
            g.add(5, GoalKind::WaterAvoidingRandomStroll { speed_mod: 1.0, interval: 120, wanted: [0; 3] });
            g.add(6, GoalKind::LookAtPlayer { look_distance: 8.0, probability: 0.02, target_slot: None, look_time: 0 });
            g.add(6, GoalKind::RandomLookAround { rel_x: 0.0, rel_z: 0.0, look_time: 0 });
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0 });
            t.add(2, GoalKind::NearestAttackablePlayer { random_interval: 10, must_see: true, unseen_ticks: 0, spider_day_check: false });
        }
    }

    (g, t)
}

pub fn tick_selector<const N: usize, L: BlockLookup>(
    sel: &mut GoalSelector<N>,
    mob: &mut GoalMob<'_>,
    lookup: &mut L,
    players: &PlayerIndex,
    tick: u64,
    is_day: bool,
) {
    // Vanilla `Mob.serverAiStep` alternates goal evaluation on `(tickCount + id) % 2`.
    let full_eval = ((tick as i64 + mob.eid as i64) & 1) == 0;

    if full_eval {
        // 1. Cleanup: stop running goals that can no longer continue or whose lock was stolen
        for i in 0..sel.len {
            let Some(slot) = sel.slots[i].as_mut() else { continue };
            if !slot.running {
                continue;
            }
            let flags = slot.kind.flags();
            let flag_locked_elsewhere = (0..4).any(|b| (flags & (1 << b)) != 0 && sel.locked_flags[b] != i as u8);
            if flag_locked_elsewhere || !can_continue(&mut slot.kind, mob, lookup, players, tick, is_day) {
                stop_goal(&mut slot.kind, mob);
                slot.running = false;
                for b in 0..4 {
                    if sel.locked_flags[b] == i as u8 {
                        sel.locked_flags[b] = u8::MAX;
                    }
                }
            }
        }

        // 2. Start eligible goals that beat current flag owners by priority
        for i in 0..sel.len {
            let (flags, prio, already) = match &sel.slots[i] {
                Some(s) => (s.kind.flags(), s.priority, s.running),
                None => continue,
            };
            if already || !sel.can_replace_all_flags(i, flags, prio) {
                continue;
            }
            let can = match sel.slots[i].as_mut() {
                Some(s) => can_use(&mut s.kind, mob, lookup, players, tick, is_day),
                None => false,
            };
            if !can {
                continue;
            }
            for b in 0..4 {
                if (flags & (1 << b)) != 0 {
                    let prev = sel.locked_flags[b];
                    if prev != u8::MAX && (prev as usize) != i {
                        let pi = prev as usize;
                        if let Some(ps) = sel.slots[pi].as_mut() {
                            if ps.running {
                                stop_goal(&mut ps.kind, mob);
                                ps.running = false;
                            }
                        }
                        for lb in &mut sel.locked_flags {
                            if *lb == prev {
                                *lb = u8::MAX;
                            }
                        }
                    }
                    sel.locked_flags[b] = i as u8;
                }
            }
            if let Some(s) = sel.slots[i].as_mut() {
                start_goal(&mut s.kind, mob);
                s.running = true;
            }
        }

        // 3. Tick all running goals
        for i in 0..sel.len {
            if let Some(s) = sel.slots[i].as_mut() {
                if s.running {
                    tick_goal(&mut s.kind, mob, lookup, players, tick);
                }
            }
        }
    } else {
        // Odd ticks: only goals with `requiresUpdateEveryTick == true`
        for i in 0..sel.len {
            if let Some(s) = sel.slots[i].as_mut() {
                if s.running && s.kind.requires_update_every_tick() {
                    tick_goal(&mut s.kind, mob, lookup, players, tick);
                }
            }
        }
    }
}

fn is_day_dark_enough<L: BlockLookup>(lookup: &mut L, pos: [f64; 3], is_day: bool) -> bool {
    if !is_day {
        return true;
    }
    let bx = pos[0].floor() as i32;
    let by = pos[1].floor() as i32;
    let bz = pos[2].floor() as i32;
    !lookup.can_see_sky(bx, by, bz)
}

fn can_use<L: BlockLookup>(
    kind: &mut GoalKind,
    mob: &mut GoalMob<'_>,
    lookup: &mut L,
    players: &PlayerIndex,
    tick: u64,
    is_day: bool,
) -> bool {
    match kind {
        GoalKind::Float => mob.in_water || mob.in_lava,
        GoalKind::Panic { pos, active, .. } => {
            let hurt_recently = mob.last_hurt_by_player.is_some() && (tick as i32 - mob.last_hurt_timestamp) < 100;
            if !hurt_recently && mob.fire_ticks <= 0 {
                return false;
            }
            if let Some(p) = land_random_pos(lookup, mob.rng, mob.pos, 5, 4, false) {
                *pos = p;
                *active = true;
                true
            } else {
                false
            }
        }
        GoalKind::Swell => {
            if *mob.swell_dir > 0 {
                return true;
            }
            if let Some(slot) = *mob.target_player {
                if let Some(p) = players.by_slot(slot) {
                    return !p.dead && p.gamemode != 3 && p.gamemode != 1 && dist_sq(mob.pos, p.pos) < 9.0;
                }
            }
            false
        }
        GoalKind::FleeSun { pos, .. } => {
            if mob.target_player.is_some() || !is_day || mob.fire_ticks <= 0 {
                return false;
            }
            let bx = mob.pos[0].floor() as i32;
            let by = mob.pos[1].floor() as i32;
            let bz = mob.pos[2].floor() as i32;
            if !lookup.can_see_sky(bx, by, bz) {
                return false;
            }
            for _ in 0..10 {
                let rx = bx + next_int(mob.rng, 20) - 10;
                let ry = (by + next_int(mob.rng, 6) - 3).clamp(MIN_Y + 1, MAX_Y - 1);
                let rz = bz + next_int(mob.rng, 20) - 10;
                if !lookup.can_see_sky(rx, ry, rz) && get_path_type_static(lookup, rx, ry, rz).default_malus() == 0.0 {
                    *pos = [rx, ry, rz];
                    return true;
                }
            }
            false
        }
        GoalKind::MeleeAttack { .. } => {
            let Some(slot) = *mob.target_player else { return false };
            let Some(p) = players.by_slot(slot) else { return false };
            if p.dead || p.gamemode == 1 || p.gamemode == 3 {
                return false;
            }
            true
        }
        GoalKind::WaterAvoidingRandomStroll { interval, wanted, .. } => {
            let chance = (*interval / 2).max(1);
            if next_int(mob.rng, chance) != 0 {
                return false;
            }
            if let Some(p) = land_random_pos(lookup, mob.rng, mob.pos, 10, 7, true) {
                *wanted = p;
                true
            } else {
                false
            }
        }
        GoalKind::LookAtPlayer { look_distance, probability, target_slot, .. } => {
            if next_f32(mob.rng) >= *probability * 2.0 {
                return false;
            }
            if let Some((p, _)) = players.nearest_player(mob.pos, *look_distance as f64, false) {
                *target_slot = Some(p.slot);
                true
            } else {
                false
            }
        }
        GoalKind::RandomLookAround { .. } => next_f32(mob.rng) < 0.04,
        GoalKind::HurtByTarget { last_timestamp } => {
            if mob.last_hurt_timestamp == *last_timestamp {
                return false;
            }
            let Some(slot) = mob.last_hurt_by_player else { return false };
            let Some(p) = players.by_slot(slot) else { return false };
            !p.dead && p.gamemode != 1 && p.gamemode != 3
        }
        GoalKind::NearestAttackablePlayer { random_interval, must_see, spider_day_check, .. } => {
            if *spider_day_check && !is_day_dark_enough(lookup, mob.pos, is_day) {
                return false;
            }
            let chance = (*random_interval / 2).max(1);
            if next_int(mob.rng, chance) != 0 {
                return false;
            }
            let Some((p, _)) = players.nearest_player(mob.pos, mob.prof.follow_range as f64, true) else {
                return false;
            };
            if *must_see && !has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [p.pos[0], p.eye_y, p.pos[2]]) {
                return false;
            }
            *mob.target_player = Some(p.slot);
            true
        }
    }
}

fn can_continue<L: BlockLookup>(
    kind: &mut GoalKind,
    mob: &mut GoalMob<'_>,
    lookup: &mut L,
    players: &PlayerIndex,
    tick: u64,
    is_day: bool,
) -> bool {
    match kind {
        GoalKind::Float => mob.in_water || mob.in_lava,
        GoalKind::Panic { active, .. } => *active && !mob.nav.is_done(),
        GoalKind::Swell => {
            if *mob.swell_dir > 0 {
                return true;
            }
            false
        }
        GoalKind::FleeSun { .. } | GoalKind::WaterAvoidingRandomStroll { .. } => !mob.nav.is_done(),
        GoalKind::MeleeAttack { following_even_if_not_seen, .. } => {
            let Some(slot) = *mob.target_player else { return false };
            let Some(p) = players.by_slot(slot) else { return false };
            if p.dead || p.gamemode == 1 || p.gamemode == 3 {
                return false;
            }
            if !*following_even_if_not_seen && mob.nav.is_done() {
                return true;
            }
            dist_sq(mob.pos, p.pos) <= (mob.prof.follow_range as f64 * mob.prof.follow_range as f64) + 16.0
        }
        GoalKind::LookAtPlayer { look_distance, target_slot, look_time, .. } => {
            if *look_time <= 0 {
                return false;
            }
            let Some(slot) = *target_slot else { return false };
            let Some(p) = players.by_slot(slot) else { return false };
            !p.dead && p.gamemode != 3 && dist_sq(mob.pos, p.pos) <= (*look_distance as f64).powi(2)
        }
        GoalKind::RandomLookAround { look_time, .. } => *look_time >= 0,
        GoalKind::HurtByTarget { .. } => {
            let Some(slot) = *mob.target_player else { return false };
            let Some(p) = players.by_slot(slot) else { return false };
            let _ = tick;
            !p.dead && p.gamemode != 1 && p.gamemode != 3 && dist_sq(mob.pos, p.pos) <= (mob.prof.follow_range as f64).powi(2)
        }
        GoalKind::NearestAttackablePlayer { must_see, unseen_ticks, spider_day_check, .. } => {
            let Some(slot) = *mob.target_player else { return false };
            let Some(p) = players.by_slot(slot) else { return false };
            if p.dead || p.gamemode == 1 || p.gamemode == 3 {
                return false;
            }
            if *spider_day_check && !is_day_dark_enough(lookup, mob.pos, is_day) && next_int(mob.rng, 50) == 0 {
                return false;
            }
            let max_d2 = (mob.prof.follow_range as f64).powi(2);
            if dist_sq(mob.pos, p.pos) > max_d2 {
                return false;
            }
            if *must_see {
                if has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [p.pos[0], p.eye_y, p.pos[2]]) {
                    *unseen_ticks = 0;
                } else {
                    *unseen_ticks += 2;
                    if *unseen_ticks > 60 {
                        return false;
                    }
                }
            }
            true
        }
    }
}

fn start_goal(kind: &mut GoalKind, mob: &mut GoalMob<'_>) {
    match kind {
        GoalKind::Float => {}
        GoalKind::Panic { speed_mod, pos, .. } => {
            mob.nav.move_to(*pos, 1, *speed_mod);
        }
        GoalKind::Swell => {
            mob.nav.stop();
        }
        GoalKind::FleeSun { speed_mod, pos } => {
            mob.nav.move_to(*pos, 1, *speed_mod);
        }
        GoalKind::MeleeAttack { ticks_until_repath, .. } => {
            *ticks_until_repath = 0;
        }
        GoalKind::WaterAvoidingRandomStroll { speed_mod, wanted, .. } => {
            mob.nav.move_to(*wanted, 1, *speed_mod);
        }
        GoalKind::LookAtPlayer { look_time, .. } => {
            *look_time = 40 + next_int(mob.rng, 40);
        }
        GoalKind::RandomLookAround { rel_x, rel_z, look_time } => {
            let angle = std::f64::consts::TAU * next_f64(mob.rng);
            *rel_x = angle.cos();
            *rel_z = angle.sin();
            *look_time = 20 + next_int(mob.rng, 20);
        }
        GoalKind::HurtByTarget { last_timestamp } => {
            *mob.target_player = mob.last_hurt_by_player;
            *last_timestamp = mob.last_hurt_timestamp;
        }
        GoalKind::NearestAttackablePlayer { unseen_ticks, .. } => {
            *unseen_ticks = 0;
        }
    }
}

fn stop_goal(kind: &mut GoalKind, mob: &mut GoalMob<'_>) {
    match kind {
        GoalKind::Panic { active, .. } => {
            *active = false;
            mob.nav.stop();
        }
        GoalKind::MeleeAttack { .. } => {
            mob.nav.stop();
        }
        GoalKind::LookAtPlayer { target_slot, .. } => {
            *target_slot = None;
        }
        GoalKind::NearestAttackablePlayer { unseen_ticks, .. } | GoalKind::HurtByTarget { last_timestamp: unseen_ticks } => {
            *unseen_ticks = 0;
            *mob.target_player = None;
        }
        _ => {}
    }
}

fn tick_goal<L: BlockLookup>(
    kind: &mut GoalKind,
    mob: &mut GoalMob<'_>,
    lookup: &mut L,
    players: &PlayerIndex,
    _tick: u64,
) {
    match kind {
        GoalKind::Float => {
            if next_f32(mob.rng) < 0.8 {
                *mob.jumping = true;
            }
        }
        GoalKind::Swell => {
            let Some(slot) = *mob.target_player else {
                *mob.swell_dir = -1;
                return;
            };
            let Some(p) = players.by_slot(slot) else {
                *mob.swell_dir = -1;
                return;
            };
            if p.dead || p.gamemode == 1 || p.gamemode == 3 || dist_sq(mob.pos, p.pos) > 49.0 {
                *mob.swell_dir = -1;
            } else if !has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [p.pos[0], p.eye_y, p.pos[2]]) {
                *mob.swell_dir = -1;
            } else {
                *mob.swell_dir = 1;
            }
        }
        GoalKind::MeleeAttack {
            speed_mod,
            pathed_pos,
            ticks_until_repath,
            ticks_until_attack,
            ..
        } => {
            let Some(slot) = *mob.target_player else { return };
            let Some(p) = players.by_slot(slot) else { return };
            mob.look_ctrl.set_look_at(p.pos[0], p.eye_y, p.pos[2], 30.0, 30.0);

            *ticks_until_attack = (*ticks_until_attack - 1).max(0);
            *ticks_until_repath -= 1;

            let d2 = dist_sq(mob.pos, p.pos);
            let moved_sq = dist_sq(*pathed_pos, p.pos);
            if *ticks_until_repath <= 0 && (moved_sq >= 1.0 || mob.nav.is_done() || next_f32(mob.rng) < 0.05) {
                *pathed_pos = p.pos;
                *ticks_until_repath = 4 + next_int(mob.rng, 7);
                if d2 > 1024.0 {
                    *ticks_until_repath += 10;
                } else if d2 > 256.0 {
                    *ticks_until_repath += 5;
                }
                let tpos = [p.pos[0].floor() as i32, p.pos[1].floor() as i32, p.pos[2].floor() as i32];
                mob.nav.move_to(tpos, 0, *speed_mod);
            }

            // Vanilla `Mob.getAttackBoundingBox` / `MeleeAttackGoal.getAttackReachSqr`
            let reach = (mob.width * 2.0) as f64;
            let reach_sq = reach * reach + p.width as f64;
            let vertical_ok = (p.pos[1] - mob.pos[1]).abs() < 2.5;
            if d2 <= reach_sq && vertical_ok && *ticks_until_attack <= 0 && mob.prof.attack_damage > 0.0 {
                if has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [p.pos[0], p.eye_y, p.pos[2]]) {
                    *ticks_until_attack = 20;
                    *mob.attack_out = Some((p.slot, mob.prof.attack_damage));
                }
            }
        }
        GoalKind::LookAtPlayer { target_slot, look_time, .. } => {
            *look_time -= 2;
            if let Some(slot) = *target_slot {
                if let Some(p) = players.by_slot(slot) {
                    mob.look_ctrl.set_look_at(p.pos[0], p.eye_y, p.pos[2], 10.0, 40.0);
                }
            }
        }
        GoalKind::RandomLookAround { rel_x, rel_z, look_time } => {
            *look_time -= 2;
            mob.look_ctrl.set_look_at(mob.pos[0] + *rel_x, mob.eye_y, mob.pos[2] + *rel_z, 10.0, 40.0);
        }
        GoalKind::Panic { .. } | GoalKind::FleeSun { .. } | GoalKind::WaterAvoidingRandomStroll { .. } | GoalKind::HurtByTarget { .. } | GoalKind::NearestAttackablePlayer { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::path_type::tests::TestGrid;

    #[test]
    fn line_of_sight_dda_detects_walls() {
        rine_data::init();
        let mut g = TestGrid::new();
        assert!(has_line_of_sight(&mut g, [0.5, 65.5, 0.5], [10.5, 65.5, 0.5]));
        g.set(5, 65, 0, "stone");
        assert!(!has_line_of_sight(&mut g, [0.5, 65.5, 0.5], [10.5, 65.5, 0.5]));
        // Glass / open air or replacing with torch has no occlusion collision
        g.set(5, 65, 0, "torch");
        assert!(has_line_of_sight(&mut g, [0.5, 65.5, 0.5], [10.5, 65.5, 0.5]));
    }
}
