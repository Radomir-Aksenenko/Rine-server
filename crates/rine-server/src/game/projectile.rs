//! Vanilla 26.3 projectile simulation covering ALL 21 projectile entity types:
//! - Arrows: `arrow`, `spectral_arrow`, `trident` (`AbstractArrow`, `SpectralArrow`, `ThrownTrident`)
//! - Throwables: `snowball`, `egg`, `ender_pearl`, `experience_bottle`, `splash_potion`,
//!   `lingering_potion`, `llama_spit` (`ThrowableItemProjectile`, `LlamaSpit`)
//! - Hurting projectiles: `small_fireball`, `fireball`, `dragon_fireball`, `wither_skull`,
//!   `wind_charge`, `breeze_wind_charge` (`AbstractHurtingProjectile`, `AbstractWindCharge`)
//! - Special projectiles: `shulker_bullet`, `evoker_fangs`, `firework_rocket`, `eye_of_ender`,
//!   `fishing_bobber`.

/// Arrow variant for `Kind::Arrow`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrowKind {
    Normal,
    Spectral,
    Trident,
}

/// Projectile kind for `Kind::Throwable`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThrowableKind {
    Snowball,
    Egg,
    EnderPearl,
    ExperienceBottle,
    SplashPotion { effect: u8 },
    LingeringPotion { effect: u8 },
    LlamaSpit,
}

/// Hurting projectile kind for `Kind::HurtingProj`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HurtingProjKind {
    SmallFireball,
    LargeFireball { power: u8 },
    DragonFireball,
    WitherSkull { dangerous: bool },
    WindCharge,
    BreezeWindCharge,
}

/// Special non-ballistic projectile kind for `Kind::SpecialProj`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecialProjKind {
    ShulkerBullet { target_player: Option<usize>, target_mob: Option<i32> },
    EvokerFangs { warmup: i16, life: i16, sent_event: bool },
    FireworkRocket {
        lifetime: i16,
        shot_at_angle: bool,
        attached_player: Option<usize>,
        attached_eid: Option<i32>,
        explosions: u8,
    },
    EyeOfEnder { target_x: i32, target_z: i32, survive_after_death: bool },
    FishingBobber { in_water: bool },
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

/// Resolved impact of a hurting projectile (fireball, wither skull, wind charge).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub struct HurtingProjHit {
    pub eid: i32,
    pub kind: HurtingProjKind,
    pub owner_eid: i32,
    pub hit_pos: [f64; 3],
    pub hit_player: Option<usize>,
    pub hit_mob: Option<usize>,
    pub hit_block: Option<[i32; 3]>,
}

/// Resolved side effect of a special projectile tick.
#[derive(Clone, Copy, Debug)]
pub enum SpecialProjOut {
    None,
    ShulkerBulletHit {
        hit_pos: [f64; 3],
        owner_eid: i32,
        hit_player: Option<usize>,
        hit_mob: Option<usize>,
    },
    EvokerFangsStart { eid: i32 },
    EvokerFangsBite { pos: [f64; 3], owner_eid: i32 },
    FireworkBoost { slot: usize },
    FireworkExplode {
        eid: i32,
        pos: [f64; 3],
        owner_eid: i32,
        attached_player: Option<usize>,
        explosions: u8,
    },
    EyeDrop { pos: [f64; 3], survive: bool },
}

/// Outcome of advancing one arrow tick in the parallel physics pass.
#[derive(Clone, Copy, Debug)]
pub enum ArrowStepOut {
    None,
    HitPlayer { slot: usize, damage: f32, kind: ArrowKind },
    HitMob { ent_idx: usize, damage: f32, kind: ArrowKind },
    HitBlock { pos: [f64; 3], cleared_crit: bool },
}

#[inline]
fn rand01(seed: u64) -> f64 {
    let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64
}

/// Slab ray-AABB intersection for `P(t) = start + vel * t`, returning earliest `t in [0, 1]`.
#[inline]
pub fn ray_aabb_t(start: [f64; 3], vel: [f64; 3], bb: [f64; 6]) -> Option<f64> {
    let mut tmin = 0.0_f64;
    let mut tmax = 1.0_f64;
    for i in 0..3 {
        let d = vel[i];
        if d.abs() < 1e-12 {
            if start[i] < bb[i] || start[i] > bb[i + 3] {
                return None;
            }
        } else {
            let inv = 1.0 / d;
            let mut t1 = (bb[i] - start[i]) * inv;
            let mut t2 = (bb[i + 3] - start[i]) * inv;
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

/// Vanilla `Projectile.shootFromRotation` + `Projectile.shoot` (velocity + inaccuracy + owner velocity).
#[allow(clippy::too_many_arguments)]
pub fn shoot_from_rotation(
    yaw_deg: f32,
    pitch_deg: f32,
    roll_offset: f32,
    velocity: f32,
    inaccuracy: f32,
    owner_vel: [f64; 3],
    owner_on_ground: bool,
    seed: u64,
) -> [f64; 3] {
    let yr = (yaw_deg as f64).to_radians();
    let pr = (pitch_deg as f64).to_radians();
    let rr = ((pitch_deg + roll_offset) as f64).to_radians();
    let mut dx = -yr.sin() * pr.cos();
    let mut dy = -rr.sin();
    let mut dz = yr.cos() * pr.cos();
    let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-6);
    dx /= len;
    dy /= len;
    dz /= len;

    let spread = 0.0075 * f64::from(inaccuracy);
    let g = |s: u64| (rand01(s) + rand01(s ^ 0x9E37_79B9) - 1.0) * spread;
    let vx = (dx + g(seed.wrapping_add(1))) * velocity as f64 + owner_vel[0];
    let vy = (dy + g(seed.wrapping_add(2))) * velocity as f64 + if owner_on_ground { 0.0 } else { owner_vel[1] };
    let vz = (dz + g(seed.wrapping_add(3))) * velocity as f64 + owner_vel[2];
    [vx, vy, vz]
}

/// Raycasts a projectile segment against solid block shapes, returning earliest hit `t in [0, 1]`.
pub fn raycast_block(
    start: [f64; 3],
    vel: [f64; 3],
    mut get_block: impl FnMut(i32, i32, i32) -> u16,
) -> Option<f64> {
    let blocks = &rine_data::get().blocks;
    let min_x = start[0].min(start[0] + vel[0]).floor() as i32;
    let max_x = start[0].max(start[0] + vel[0]).floor() as i32;
    let min_y = start[1].min(start[1] + vel[1]).floor() as i32;
    let max_y = start[1].max(start[1] + vel[1]).floor() as i32;
    let min_z = start[2].min(start[2] + vel[2]).floor() as i32;
    let max_z = start[2].max(start[2] + vel[2]).floor() as i32;
    let mut best: Option<f64> = None;
    for bx in min_x..=max_x {
        for by in min_y..=max_y {
            for bz in min_z..=max_z {
                let st = get_block(bx, by, bz);
                if st == 0 {
                    continue;
                }
                let si = blocks.state(st);
                if si.shape == 0 {
                    continue;
                }
                if si.shape == 1 {
                    let bb = [
                        bx as f64,
                        by as f64,
                        bz as f64,
                        bx as f64 + 1.0,
                        by as f64 + 1.0,
                        bz as f64 + 1.0,
                    ];
                    if let Some(t) = ray_aabb_t(start, vel, bb) {
                        if best.is_none_or(|b| t < b) {
                            best = Some(t);
                        }
                    }
                    continue;
                }
                for s in &blocks.shapes[si.shape as usize] {
                    let bb = [
                        bx as f64 + s[0] as f64,
                        by as f64 + s[1] as f64,
                        bz as f64 + s[2] as f64,
                        bx as f64 + s[3] as f64,
                        by as f64 + s[4] as f64,
                        bz as f64 + s[5] as f64,
                    ];
                    if let Some(t) = ray_aabb_t(start, vel, bb) {
                        if best.is_none_or(|b| t < b) {
                            best = Some(t);
                        }
                    }
                }
            }
        }
    }
    best
}

/// Advances one arrow/spectral_arrow/trident tick (`AbstractArrow.tick`).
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
    kind: ArrowKind,
    damage: f32,
    in_ground: &mut bool,
    in_ground_time: &mut u16,
    crit: &mut bool,
    tick_num: u64,
    mut get_block: impl FnMut(i32, i32, i32) -> u16,
    is_water: impl Fn(u16) -> bool,
    raycast_player: impl Fn([f64; 3], [f64; 3], f64, i32) -> Option<(usize, f64)>,
    raycast_mob: impl Fn([f64; 3], [f64; 3], f64, i32) -> Option<(usize, f64)>,
) -> ArrowStepOut {
    let blocks = &rine_data::get().blocks;
    if *in_ground {
        let st = get_block(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
        let sh = blocks.state(st).shape as usize;
        if sh == 0 || (sh != 1 && blocks.shapes[sh].is_empty()) {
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
    let best_mob = raycast_mob(start, v, max_t, skip_eid);

    if best_player.is_some() || best_mob.is_some() {
        let final_dmg = if kind == ArrowKind::Trident {
            damage.max(8.0)
        } else {
            let speed = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            let mut dmg = (speed * f64::from(damage)).clamp(0.0, i32::MAX as f64).ceil() as i32;
            if *crit {
                let bonus = (rand01(tick_num ^ (eid as u64)) * (dmg / 2 + 2) as f64) as i32;
                dmg = dmg.saturating_add(bonus);
            }
            dmg.max(1) as f32
        };
        if kind == ArrowKind::Trident {
            // Tridents bounce off hit target instead of disappearing!
            vel[0] *= -0.01;
            vel[1] *= -0.1;
            vel[2] *= -0.01;
        } else {
            *removed = true;
        }
        let hit_player_first = match (best_player, best_mob) {
            (Some((_, pt)), Some((_, mt))) => pt <= mt,
            (Some(_), None) => true,
            _ => false,
        };
        if hit_player_first {
            if let Some((slot, _)) = best_player {
                return ArrowStepOut::HitPlayer { slot, damage: final_dmg, kind };
            }
        } else if let Some((ent_idx, _)) = best_mob {
            return ArrowStepOut::HitMob { ent_idx, damage: final_dmg, kind };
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
    let drag = if is_water(cur_st) {
        if kind == ArrowKind::Trident { 0.99 } else { 0.6 }
    } else {
        0.99
    };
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

/// Advances one thrown projectile (`Snowball`, `Egg`, `EnderPearl`, `ExperienceBottle`, `SplashPotion`, `LingeringPotion`, `LlamaSpit`).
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
    mut get_block: impl FnMut(i32, i32, i32) -> u16,
    is_water: impl Fn(u16) -> bool,
    raycast_player: impl Fn([f64; 3], [f64; 3], f64, i32) -> Option<(usize, f64)>,
    raycast_mob: impl Fn([f64; 3], [f64; 3], f64, i32) -> Option<(usize, f64)>,
) -> Option<ThrowableHit> {
    let start = *pos;
    let v = *vel;
    let best_block_t = raycast_block(start, v, &mut get_block);
    let max_t = best_block_t.unwrap_or(1.0);
    let skip_eid = if age < 5 { owner_eid } else { 0 };
    let best_player = raycast_player(start, v, max_t, skip_eid);
    let best_mob = raycast_mob(start, v, max_t, skip_eid);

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
    let grav = match kind {
        ThrowableKind::ExperienceBottle => 0.07,
        ThrowableKind::SplashPotion { .. } | ThrowableKind::LingeringPotion { .. } => 0.05,
        ThrowableKind::LlamaSpit => 0.06,
        _ => 0.03,
    };
    vel[0] *= drag;
    vel[1] = vel[1] * drag - if no_gravity { 0.0 } else { grav };
    vel[2] *= drag;
    if pos[1] < (rine_world::MIN_Y - 64) as f64 {
        *removed = true;
    }
    None
}

/// Advances one hurting projectile (`SmallFireball`, `LargeFireball`, `DragonFireball`,
/// `WitherSkull`, `WindCharge`, `BreezeWindCharge`) matching vanilla `AbstractHurtingProjectile.tick`.
#[allow(clippy::too_many_arguments)]
pub fn step_hurting_proj(
    eid: i32,
    age: i32,
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    removed: &mut bool,
    kind: HurtingProjKind,
    owner_eid: i32,
    mut get_block: impl FnMut(i32, i32, i32) -> u16,
    is_water: impl Fn(u16) -> bool,
    raycast_player: impl Fn([f64; 3], [f64; 3], f64, i32) -> Option<(usize, f64)>,
    raycast_mob: impl Fn([f64; 3], [f64; 3], f64, i32) -> Option<(usize, f64)>,
) -> Option<HurtingProjHit> {
    if age > 600 {
        *removed = true;
        return None;
    }
    let cur_st = get_block(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
    let (inertia, accel) = match kind {
        HurtingProjKind::WindCharge | HurtingProjKind::BreezeWindCharge => (1.0_f64, 0.0_f64),
        HurtingProjKind::WitherSkull { dangerous: true } => (if is_water(cur_st) { 0.8 } else { 0.73 }, 0.1),
        _ => (if is_water(cur_st) { 0.8 } else { 0.95 }, 0.1),
    };
    if accel > 0.0 {
        let len = (vel[0] * vel[0] + vel[1] * vel[1] + vel[2] * vel[2]).sqrt();
        if len > 1e-6 {
            vel[0] = (vel[0] + (vel[0] / len) * accel) * inertia;
            vel[1] = (vel[1] + (vel[1] / len) * accel) * inertia;
            vel[2] = (vel[2] + (vel[2] / len) * accel) * inertia;
        }
    }

    let start = *pos;
    let v = *vel;
    let best_block_t = raycast_block(start, v, &mut get_block);
    let max_t = best_block_t.unwrap_or(1.0);
    let skip_eid = if age < 5 { owner_eid } else { 0 };
    let best_player = raycast_player(start, v, max_t, skip_eid);
    let best_mob = raycast_mob(start, v, max_t, skip_eid);

    let hit = match (best_player, best_mob, best_block_t) {
        (Some((ps, pt)), Some((ms, mt)), _) => {
            if pt <= mt {
                Some((pt, Some(ps), None, None))
            } else {
                Some((mt, None, Some(ms), None))
            }
        }
        (Some((ps, pt)), None, _) => Some((pt, Some(ps), None, None)),
        (None, Some((ms, mt)), _) => Some((mt, None, Some(ms), None)),
        (None, None, Some(bt)) => {
            let hp = [start[0] + v[0] * bt, start[1] + v[1] * bt, start[2] + v[2] * bt];
            Some((bt, None, None, Some([hp[0].floor() as i32, hp[1].floor() as i32, hp[2].floor() as i32])))
        }
        (None, None, None) => None,
    };

    if let Some((t, hit_player, hit_mob, hit_block)) = hit {
        let hp = [start[0] + v[0] * t, start[1] + v[1] * t, start[2] + v[2] * t];
        *pos = hp;
        *removed = true;
        return Some(HurtingProjHit {
            eid,
            kind,
            owner_eid,
            hit_pos: hp,
            hit_player,
            hit_mob,
            hit_block,
        });
    }

    *pos = [start[0] + v[0], start[1] + v[1], start[2] + v[2]];
    if pos[1] < (rine_world::MIN_Y - 64) as f64 || pos[1] > (rine_world::MAX_Y + 64) as f64 {
        *removed = true;
    }
    None
}

/// Advances one special projectile (`ShulkerBullet`, `EvokerFangs`, `FireworkRocket`, `EyeOfEnder`, `FishingBobber`).
#[allow(clippy::too_many_arguments)]
pub fn step_special_proj(
    eid: i32,
    age: i32,
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    removed: &mut bool,
    kind: &mut SpecialProjKind,
    owner_eid: i32,
    mut get_block: impl FnMut(i32, i32, i32) -> u16,
    is_water: impl Fn(u16) -> bool,
    target_pos_lookup: impl Fn(Option<usize>, Option<i32>) -> Option<[f64; 3]>,
    raycast_player: impl Fn([f64; 3], [f64; 3], f64, i32) -> Option<(usize, f64)>,
    raycast_mob: impl Fn([f64; 3], [f64; 3], f64, i32) -> Option<(usize, f64)>,
) -> SpecialProjOut {
    match kind {
        SpecialProjKind::ShulkerBullet { target_player, target_mob } => {
            if age > 400 {
                *removed = true;
                return SpecialProjOut::None;
            }
            if let Some(tp) = target_pos_lookup(*target_player, *target_mob) {
                let dx = tp[0] - pos[0];
                let dy = (tp[1] + 0.8) - pos[1];
                let dz = tp[2] - pos[2];
                let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-4);
                let spd = 0.25;
                vel[0] += (dx / len * spd - vel[0]) * 0.2;
                vel[1] += (dy / len * spd - vel[1]) * 0.2;
                vel[2] += (dz / len * spd - vel[2]) * 0.2;
            }
            let start = *pos;
            let v = *vel;
            let bt = raycast_block(start, v, &mut get_block);
            let max_t = bt.unwrap_or(1.0);
            let skip = if age < 4 { owner_eid } else { 0 };
            let bp = raycast_player(start, v, max_t, skip);
            let bm = raycast_mob(start, v, max_t, skip);
            if bp.is_some() || bm.is_some() {
                *removed = true;
                let (hp, hm) = match (bp, bm) {
                    (Some((p, pt)), Some((_m, mt))) if pt <= mt => (Some(p), None),
                    (Some((p, _)), None) => (Some(p), None),
                    (_, Some((m, _))) => (None, Some(m)),
                    _ => (None, None),
                };
                return SpecialProjOut::ShulkerBulletHit {
                    hit_pos: *pos,
                    owner_eid,
                    hit_player: hp,
                    hit_mob: hm,
                };
            }
            if bt.is_some() {
                *removed = true;
                return SpecialProjOut::None;
            }
            pos[0] += v[0];
            pos[1] += v[1];
            pos[2] += v[2];
            SpecialProjOut::None
        }
        SpecialProjKind::EvokerFangs { warmup, life, sent_event } => {
            *warmup -= 1;
            if *warmup < 0 {
                if !*sent_event {
                    *sent_event = true;
                    return SpecialProjOut::EvokerFangsStart { eid };
                }
                let out = if *warmup == -8 {
                    SpecialProjOut::EvokerFangsBite { pos: *pos, owner_eid }
                } else {
                    SpecialProjOut::None
                };
                *life -= 1;
                if *life < 0 {
                    *removed = true;
                }
                return out;
            }
            SpecialProjOut::None
        }
        SpecialProjKind::FireworkRocket { lifetime, shot_at_angle, attached_player, attached_eid: _, explosions } => {
            if let Some(pslot) = *attached_player {
                if let Some(ppos) = target_pos_lookup(Some(pslot), None) {
                    *pos = ppos;
                }
                if age >= *lifetime as i32 {
                    *removed = true;
                    return SpecialProjOut::FireworkExplode {
                        eid,
                        pos: *pos,
                        owner_eid,
                        attached_player: *attached_player,
                        explosions: *explosions,
                    };
                }
                return SpecialProjOut::FireworkBoost { slot: pslot };
            }
            if !*shot_at_angle {
                vel[0] *= 1.15;
                vel[1] += 0.04;
                vel[2] *= 1.15;
            }
            let start = *pos;
            let v = *vel;
            let bt = raycast_block(start, v, &mut get_block);
            let max_t = bt.unwrap_or(1.0);
            let skip = if age < 4 { owner_eid } else { 0 };
            let bp = raycast_player(start, v, max_t, skip);
            let bm = raycast_mob(start, v, max_t, skip);
            if bp.is_some() || bm.is_some() {
                let t = match (bp, bm) {
                    (Some((_, pt)), Some((_, mt))) => pt.min(mt),
                    (Some((_, pt)), None) => pt,
                    (None, Some((_, mt))) => mt,
                    _ => 0.0,
                };
                pos[0] = start[0] + v[0] * t;
                pos[1] = start[1] + v[1] * t;
                pos[2] = start[2] + v[2] * t;
                *removed = true;
                return SpecialProjOut::FireworkExplode {
                    eid,
                    pos: *pos,
                    owner_eid,
                    attached_player: None,
                    explosions: *explosions,
                };
            }
            if let Some(t) = bt {
                pos[0] = start[0] + v[0] * t;
                pos[1] = start[1] + v[1] * t;
                pos[2] = start[2] + v[2] * t;
                if *explosions > 0 {
                    *removed = true;
                    return SpecialProjOut::FireworkExplode {
                        eid,
                        pos: *pos,
                        owner_eid,
                        attached_player: None,
                        explosions: *explosions,
                    };
                }
                vel[0] = 0.0;
                vel[2] = 0.0;
            } else {
                pos[0] += v[0];
                pos[1] += v[1];
                pos[2] += v[2];
            }
            if age >= *lifetime as i32 {
                *removed = true;
                return SpecialProjOut::FireworkExplode {
                    eid,
                    pos: *pos,
                    owner_eid,
                    attached_player: None,
                    explosions: *explosions,
                };
            }
            SpecialProjOut::None
        }
        SpecialProjKind::EyeOfEnder { target_x, target_z, survive_after_death } => {
            let dx = *target_x as f64 - pos[0];
            let dz = *target_z as f64 - pos[2];
            let dist = (dx * dx + dz * dz).sqrt().max(1e-4);
            let spd = (0.0025 + dist * 0.025).min(0.4);
            vel[0] = (dx / dist) * spd;
            vel[2] = (dz / dist) * spd;
            vel[1] = if age < 40 { 0.1 } else { -0.02 };
            pos[0] += vel[0];
            pos[1] += vel[1];
            pos[2] += vel[2];
            if age > 80 {
                *removed = true;
                return SpecialProjOut::EyeDrop {
                    pos: *pos,
                    survive: *survive_after_death,
                };
            }
            SpecialProjOut::None
        }
        SpecialProjKind::FishingBobber { in_water } => {
            let cur_st = get_block(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
            *in_water = is_water(cur_st);
            if *in_water {
                vel[0] *= 0.9;
                vel[1] = (vel[1] + 0.04).min(0.15);
                vel[2] *= 0.9;
            } else {
                vel[1] -= 0.03;
                vel[0] *= 0.92;
                vel[2] *= 0.92;
            }
            pos[0] += vel[0];
            pos[1] += vel[1];
            pos[2] += vel[2];
            if age > 1200 {
                *removed = true;
            }
            SpecialProjOut::None
        }
    }
}
