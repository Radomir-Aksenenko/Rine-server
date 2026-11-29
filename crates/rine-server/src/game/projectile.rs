//! Pure projectile physics and raycasting for arrows and thrown items
//! (`AbstractArrow`, `ThrowableItemProjectile`, `Projectile.shootFromRotation`).
//!
//! Stateless and independent of `Game` so parallel entity physics can call into
//! it with zero heap allocations and zero dependency cycles.

/// Projectile kind for `Kind::Throwable`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThrowableKind {
    Snowball,
    Egg,
    EnderPearl,
}

/// Lightweight snapshot of a living mob's hitbox for projectile raycasts.
#[derive(Clone, Copy, Debug)]
pub struct MobHitSnap {
    pub ent_idx: usize,
    pub eid: i32,
    pub pos: [f64; 3],
    pub hw: f64,
    pub h: f64,
}

/// Resolved impact of a thrown projectile during parallel physics.
#[derive(Clone, Copy, Debug)]
pub struct ThrowableHit {
    pub eid: i32,
    pub kind: ThrowableKind,
    pub owner_eid: i32,
    pub old_pos: [f64; 3],
    pub hit_pos: [f64; 3],
    pub hit_player: Option<usize>,
    pub hit_mob: Option<usize>,
    pub seed: u64,
}

/// Outcome of one physics tick for an arrow.
#[derive(Clone, Copy, Debug)]
pub enum ArrowStepOut {
    None,
    HitPlayer { slot: usize, damage: f32 },
    HitMob { ent_idx: usize, damage: f32 },
    HitBlock { pos: [f64; 3], cleared_crit: bool },
}

/// Deterministic splitmix64 unit float in `[0, 1)`.
#[inline]
fn rand01(seed: u64) -> f64 {
    let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64
}

/// Ray-AABB intersection returning earliest `t` in `[0, 1]` along `origin + dir * t`.
#[inline]
pub fn ray_aabb_t(origin: [f64; 3], dir: [f64; 3], bb: [f64; 6]) -> Option<f64> {
    let mut tmin = 0.0f64;
    let mut tmax = 1.0f64;
    for i in 0..3 {
        if dir[i].abs() < 1e-12 {
            if origin[i] < bb[i] || origin[i] > bb[i + 3] {
                return None;
            }
        } else {
            let inv = 1.0 / dir[i];
            let mut t1 = (bb[i] - origin[i]) * inv;
            let mut t2 = (bb[i + 3] - origin[i]) * inv;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            tmin = tmin.max(t1);
            tmax = tmax.min(t2);
            if tmin > tmax {
                return None;
            }
        }
    }
    Some(tmin)
}

/// Vanilla `Projectile.shootFromRotation` + `Projectile.getMovementToShoot`.
#[allow(clippy::too_many_arguments)]
pub fn shoot_from_rotation(
    yaw_deg: f32,
    pitch_deg: f32,
    y_offset: f32,
    pow: f32,
    uncertainty: f32,
    owner_vel: [f64; 3],
    owner_on_ground: bool,
    seed: u64,
) -> [f64; 3] {
    let yr = (yaw_deg as f64).to_radians();
    let pr = (pitch_deg as f64).to_radians();
    let pr_off = ((pitch_deg + y_offset) as f64).to_radians();
    let mut xd = -yr.sin() * pr.cos();
    let mut yd = -pr_off.sin();
    let mut zd = yr.cos() * pr.cos();
    let len = (xd * xd + yd * yd + zd * zd).sqrt().max(1e-8);
    xd /= len;
    yd /= len;
    zd /= len;
    let spread = 0.0075 * f64::from(uncertainty);
    let nx = (rand01(seed) + rand01(seed ^ 0x1111) - 1.0) * spread;
    let ny = (rand01(seed ^ 0x2222) + rand01(seed ^ 0x3333) - 1.0) * spread;
    let nz = (rand01(seed ^ 0x4444) + rand01(seed ^ 0x5555) - 1.0) * spread;
    let p = f64::from(pow);
    [
        (xd + nx) * p + owner_vel[0],
        (yd + ny) * p + if owner_on_ground { 0.0 } else { owner_vel[1] },
        (zd + nz) * p + owner_vel[2],
    ]
}

/// 4-substep block collision raycast along `start + vel * t` (`t` in `(0, 1]`).
#[inline]
fn raycast_block(start: [f64; 3], vel: [f64; 3], get_block: &mut impl FnMut(i32, i32, i32) -> u16) -> Option<f64> {
    let blocks = &rine_data::get().blocks;
    const STEPS: usize = 4;
    for s in 1..=STEPS {
        let t = s as f64 / STEPS as f64;
        let px = start[0] + vel[0] * t;
        let py = start[1] + vel[1] * t;
        let pz = start[2] + vel[2] * t;
        let bx = px.floor() as i32;
        let by = py.floor() as i32;
        let bz = pz.floor() as i32;
        let st = get_block(bx, by, bz);
        let shape = blocks.state(st).shape as usize;
        if shape != 0 {
            let lx = px - bx as f64;
            let ly = py - by as f64;
            let lz = pz - bz as f64;
            let hit_shape = shape == 1
                || blocks.shapes[shape].iter().any(|bb| {
                    lx >= bb[0] as f64
                        && lx <= bb[3] as f64
                        && ly >= bb[1] as f64
                        && ly <= bb[4] as f64
                        && lz >= bb[2] as f64
                        && lz <= bb[5] as f64
                });
            if hit_shape {
                return Some(t);
            }
        }
    }
    None
}

#[inline]
fn raycast_mobs(start: [f64; 3], vel: [f64; 3], max_t: f64, skip_eid: i32, mob_snaps: &[MobHitSnap]) -> Option<(usize, f64)> {
    let mut best: Option<(usize, f64)> = None;
    for m in mob_snaps {
        if skip_eid != 0 && m.eid == skip_eid {
            continue;
        }
        let bb = [m.pos[0] - m.hw, m.pos[1] - 0.3, m.pos[2] - m.hw, m.pos[0] + m.hw, m.pos[1] + m.h, m.pos[2] + m.hw];
        if let Some(t) = ray_aabb_t(start, vel, bb) {
            if t <= max_t && best.is_none_or(|(_, bt)| t < bt) {
                best = Some((m.ent_idx, t));
            }
        }
    }
    best
}

/// Advances one arrow tick (in-ground check, block/player/mob raycast, drag & gravity).
#[allow(clippy::too_many_arguments)]
pub fn step_arrow(
    eid: i32,
    age: i32,
    no_gravity: bool,
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    rot: &mut [f32; 2],
    removed: &mut bool,
    owner_eid: i32,
    damage: f32,
    in_ground: &mut bool,
    in_ground_time: &mut u16,
    crit: &mut bool,
    tick_num: u64,
    mob_snaps: &[MobHitSnap],
    mut get_block: impl FnMut(i32, i32, i32) -> u16,
    is_water: impl Fn(u16) -> bool,
    raycast_player: impl Fn([f64; 3], [f64; 3], f64, i32) -> Option<(usize, f64)>,
) -> ArrowStepOut {
    let blocks = &rine_data::get().blocks;
    if *in_ground {
        let st = get_block(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
        if blocks.shapes[blocks.state(st).shape as usize].is_empty() {
            *in_ground = false;
            *in_ground_time = 0;
            *vel = [0.0; 3];
        } else {
            *in_ground_time += 1;
            if *in_ground_time >= 1200 {
                *removed = true;
            }
        }
        return ArrowStepOut::None;
    }

    let start = *pos;
    let v = *vel;
    let best_block_t = raycast_block(start, v, &mut get_block);
    let max_t = best_block_t.unwrap_or(1.0);
    let skip_eid = if age < 5 { owner_eid } else { 0 };
    let best_player = raycast_player(start, v, max_t, skip_eid);
    let best_mob = raycast_mobs(start, v, max_t, skip_eid, mob_snaps);

    if best_player.is_some() || best_mob.is_some() {
        let speed = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        let mut dmg = (speed * f64::from(damage)).clamp(0.0, i32::MAX as f64).ceil() as i32;
        if *crit {
            let bonus = (rand01(tick_num ^ (eid as u64)) * (dmg / 2 + 2) as f64) as i32;
            dmg = dmg.saturating_add(bonus);
        }
        let final_dmg = dmg.max(1) as f32;
        *removed = true;
        let hit_player_first = match (best_player, best_mob) {
            (Some((_, pt)), Some((_, mt))) => pt <= mt,
            (Some(_), None) => true,
            _ => false,
        };
        if hit_player_first {
            if let Some((slot, _)) = best_player {
                return ArrowStepOut::HitPlayer { slot, damage: final_dmg };
            }
        } else if let Some((ent_idx, _)) = best_mob {
            return ArrowStepOut::HitMob { ent_idx, damage: final_dmg };
        }
        return ArrowStepOut::None;
    }

    if let Some(t) = best_block_t {
        *pos = [start[0] + v[0] * t, start[1] + v[1] * t, start[2] + v[2] * t];
        *vel = [0.0; 3];
        *in_ground = true;
        *in_ground_time = 0;
        let cleared_crit = *crit;
        *crit = false;
        return ArrowStepOut::HitBlock { pos: *pos, cleared_crit };
    }

    *pos = [start[0] + v[0], start[1] + v[1], start[2] + v[2]];
    let cur_st = get_block(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
    let drag = if is_water(cur_st) { 0.6 } else { 0.99 };
    vel[0] *= drag;
    vel[1] = vel[1] * drag - if no_gravity { 0.0 } else { 0.05 };
    vel[2] *= drag;
    let horiz = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
    rot[0] = vel[0].atan2(vel[2]).to_degrees() as f32;
    rot[1] = vel[1].atan2(horiz).to_degrees() as f32;
    if pos[1] < (rine_world::MIN_Y - 64) as f64 {
        *removed = true;
    }
    ArrowStepOut::None
}

/// Advances one thrown-projectile tick (`Snowball`, `ThrownEgg`, `ThrownEnderpearl`).
#[allow(clippy::too_many_arguments)]
pub fn step_throwable(
    eid: i32,
    age: i32,
    no_gravity: bool,
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    removed: &mut bool,
    kind: ThrowableKind,
    owner_eid: i32,
    tick_num: u64,
    mob_snaps: &[MobHitSnap],
    mut get_block: impl FnMut(i32, i32, i32) -> u16,
    is_water: impl Fn(u16) -> bool,
    raycast_player: impl Fn([f64; 3], [f64; 3], f64, i32) -> Option<(usize, f64)>,
) -> Option<ThrowableHit> {
    let start = *pos;
    let v = *vel;
    let best_block_t = raycast_block(start, v, &mut get_block);
    let max_t = best_block_t.unwrap_or(1.0);
    let skip_eid = if age < 5 { owner_eid } else { 0 };
    let best_player = raycast_player(start, v, max_t, skip_eid);
    let best_mob = raycast_mobs(start, v, max_t, skip_eid, mob_snaps);

    let hit_t = match (best_player, best_mob, best_block_t) {
        (Some((ps, pt)), Some((ms, mt)), _) => {
            if pt <= mt {
                Some((pt, Some(ps), None))
            } else {
                Some((mt, None, Some(ms)))
            }
        }
        (Some((ps, pt)), None, _) => Some((pt, Some(ps), None)),
        (None, Some((ms, mt)), _) => Some((mt, None, Some(ms))),
        (None, None, Some(bt)) => Some((bt, None, None)),
        (None, None, None) => None,
    };

    if let Some((t, hit_player, hit_mob)) = hit_t {
        *removed = true;
        return Some(ThrowableHit {
            eid,
            kind,
            owner_eid,
            old_pos: start,
            hit_pos: [start[0] + v[0] * t, start[1] + v[1] * t, start[2] + v[2] * t],
            hit_player,
            hit_mob,
            seed: tick_num.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (eid as u64),
        });
    }

    *pos = [start[0] + v[0], start[1] + v[1], start[2] + v[2]];
    let cur_st = get_block(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
    let drag = if is_water(cur_st) { 0.8 } else { 0.99 };
    vel[0] *= drag;
    vel[1] = vel[1] * drag - if no_gravity { 0.0 } else { 0.03 };
    vel[2] *= drag;
    if pos[1] < (rine_world::MIN_Y - 64) as f64 {
        *removed = true;
    }
    None
}
