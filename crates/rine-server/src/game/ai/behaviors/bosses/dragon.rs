//! Vanilla 26.3 `EnderDragon` (`net.minecraft.world.entity.boss.enderdragon.EnderDragon`
//! and all 11 `phases/*`) plus `WitherBoss` powered projectile & block-break parity helpers.
//!
//! Implements:
//! - All 11 `EnderDragonPhase` states (`HoldingPattern`..`Hovering`) + `DATA_PHASE` (index 16)
//! - Exact 8 `EnderDragonPart` sub-hitboxes (`head` 4x damage, `neck`, `body`, `tail1..3`, `wing1..2`)
//! - Sitting flame breath (`AreaEffectCloud` spawning + 4-cycle takeoff + 25% damage threshold)
//! - `checkWalls` block destruction respecting `#minecraft:dragon_immune` and `mob_griefing`
//! - Exact 200-tick death sequence (`dragon_death_time`)
//! - Wither `isPowered` projectile bounce (`Arrow`/`Trident`) and exact `(-1..=1, 0..=3, -1..=1)` break box

use super::super::super::mobs::{next_f32, next_int};
use crate::out;
use bytes::Bytes;
use rine_protocol::BlockPos;
use std::sync::OnceLock;

/// Exact Vanilla 26.3 `EnderDragonPhase` IDs (`DATA_PHASE`, synched data index 16).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(i32)]
pub enum DragonPhase {
    #[default]
    HoldingPattern = 0,
    StrafePlayer = 1,
    LandingApproach = 2,
    Landing = 3,
    Takeoff = 4,
    SittingFlaming = 5,
    SittingScanning = 6,
    SittingAttacking = 7,
    ChargingPlayer = 8,
    Dying = 9,
    Hovering = 10,
}

impl DragonPhase {
    #[inline]
    pub const fn from_id(id: i32) -> Self {
        match id {
            0 => Self::HoldingPattern,
            1 => Self::StrafePlayer,
            2 => Self::LandingApproach,
            3 => Self::Landing,
            4 => Self::Takeoff,
            5 => Self::SittingFlaming,
            6 => Self::SittingScanning,
            7 => Self::SittingAttacking,
            8 => Self::ChargingPlayer,
            9 => Self::Dying,
            _ => Self::Hovering,
        }
    }

    #[inline]
    pub const fn is_sitting(self) -> bool {
        matches!(self, Self::SittingFlaming | Self::SittingScanning | Self::SittingAttacking)
    }
}

/// Exact Vanilla `EnderDragonPart` kinds (8 parts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragonPartKind {
    Head,
    Neck,
    Body,
    Tail1,
    Tail2,
    Tail3,
    Wing1,
    Wing2,
}

/// One computed world-space AABB for an `EnderDragonPart`.
#[derive(Clone, Copy, Debug)]
pub struct DragonPartBox {
    pub kind: DragonPartKind,
    pub min: [f64; 3],
    pub max: [f64; 3],
}

impl DragonPartBox {
    #[inline]
    pub fn contains(&self, p: [f64; 3]) -> bool {
        p[0] >= self.min[0]
            && p[0] <= self.max[0]
            && p[1] >= self.min[1]
            && p[1] <= self.max[1]
            && p[2] >= self.min[2]
            && p[2] <= self.max[2]
    }
}

/// Output produced by one tick of `EnderDragonState::tick`.
#[derive(Default)]
pub struct DragonTickOut {
    pub target_pos: Option<[f64; 3]>,
    pub spawn_fireball_at_player: Option<[f64; 3]>,
    pub spawn_breath_cloud: Option<[f64; 3]>,
    pub phase_meta_frame: Option<Bytes>,
    pub break_blocks: Vec<BlockPos>,
    pub death_complete: bool,
}

/// Precomputed O(1) `#minecraft:dragon_immune` block-state LUT.
struct DragonImmuneLut {
    immune: Vec<bool>,
}

static DRAGON_IMMUNE_LUT: OnceLock<DragonImmuneLut> = OnceLock::new();

fn is_dragon_immune(state_id: u16) -> bool {
    let lut = DRAGON_IMMUNE_LUT.get_or_init(|| {
        let d = rine_data::get();
        let blocks = &d.blocks;
        let mut by_block = vec![false; blocks.blocks.len()];
        if let Some(names) = d
            .registries
            .tags
            .get("minecraft:block")
            .and_then(|t| t.get("minecraft:dragon_immune"))
        {
            for name in names {
                if let Some(bi) = blocks.block(name) {
                    if let Some(slot) = by_block.get_mut(bi.id as usize) {
                        *slot = true;
                    }
                }
            }
        }
        let immune = blocks
            .states
            .iter()
            .map(|st| by_block.get(st.block as usize).copied().unwrap_or(false))
            .collect();
        DragonImmuneLut { immune }
    });
    lut.immune.get(state_id as usize).copied().unwrap_or(true)
}

/// Complete Vanilla 26.3 `EnderDragon` fight-phase and body-part state.
#[derive(Clone, Debug)]
pub struct EnderDragonState {
    phase: DragonPhase,
    sent_phase: DragonPhase,
    sitting_damage_received: f32,
    phase_ticks: i32,
    flame_count: u8,
    dragon_death_time: i32,
    podium_pos: [f64; 3],
    orbit_angle: f64,
    clockwise: bool,
    charge_target: Option<[f64; 3]>,
    last_yaw: f32,
}

impl Default for EnderDragonState {
    fn default() -> Self {
        Self::new([0.0, 64.0, 0.0])
    }
}

impl EnderDragonState {
    pub fn new(podium_pos: [f64; 3]) -> Self {
        Self {
            phase: DragonPhase::HoldingPattern,
            sent_phase: DragonPhase::Hovering,
            sitting_damage_received: 0.0,
            phase_ticks: 0,
            flame_count: 0,
            dragon_death_time: 0,
            podium_pos,
            orbit_angle: 0.0,
            clockwise: false,
            charge_target: None,
            last_yaw: 0.0,
        }
    }

    #[inline]
    pub const fn phase(&self) -> DragonPhase {
        self.phase
    }

    #[inline]
    pub const fn dragon_death_time(&self) -> i32 {
        self.dragon_death_time
    }

    pub fn set_phase(&mut self, next: DragonPhase) {
        if self.phase != next {
            self.phase = next;
            self.phase_ticks = 0;
            if !next.is_sitting() {
                self.sitting_damage_received = 0.0;
                self.flame_count = 0;
            }
        }
    }

    /// Computes all 8 Vanilla `EnderDragonPart` world-space AABBs from dragon position & yaw.
    pub fn compute_parts(pos: [f64; 3], yaw_deg: f32) -> [DragonPartBox; 8] {
        let rad = (yaw_deg as f64).to_radians();
        let fwd_x = rad.sin();
        let fwd_z = -rad.cos();
        let right_x = rad.cos();
        let right_z = rad.sin();
        let mk = |kind: DragonPartKind, ox: f64, oy: f64, oz: f64, w: f64, h: f64| -> DragonPartBox {
            let cx = pos[0] + ox;
            let cy = pos[1] + oy;
            let cz = pos[2] + oz;
            let hw = w * 0.5;
            DragonPartBox {
                kind,
                min: [cx - hw, cy, cz - hw],
                max: [cx + hw, cy + h, cz + hw],
            }
        };
        [
            mk(DragonPartKind::Head, fwd_x * 6.5, 0.5, fwd_z * 6.5, 1.0, 1.0),
            mk(DragonPartKind::Neck, fwd_x * 4.5, 0.5, fwd_z * 4.5, 3.0, 3.0),
            mk(DragonPartKind::Body, 0.0, 0.0, 0.0, 5.0, 3.0),
            mk(DragonPartKind::Tail1, -fwd_x * 3.5, 0.0, -fwd_z * 3.5, 2.0, 2.0),
            mk(DragonPartKind::Tail2, -fwd_x * 5.5, 0.0, -fwd_z * 5.5, 2.0, 2.0),
            mk(DragonPartKind::Tail3, -fwd_x * 7.5, 0.0, -fwd_z * 7.5, 2.0, 2.0),
            mk(DragonPartKind::Wing1, right_x * 4.5, 2.0, right_z * 4.5, 4.0, 2.0),
            mk(DragonPartKind::Wing2, -right_x * 4.5, 2.0, -right_z * 4.5, 4.0, 2.0),
        ]
    }

    /// Picks the closest of the 8 `EnderDragonPart` world-space AABBs to `point`.
    pub fn closest_part(pos: [f64; 3], yaw_deg: f32, point: [f64; 3]) -> DragonPartKind {
        let parts = Self::compute_parts(pos, yaw_deg);
        let mut best = DragonPartKind::Body;
        let mut best_d2 = f64::INFINITY;
        for b in &parts {
            let dx = if point[0] < b.min[0] { b.min[0] - point[0] } else if point[0] > b.max[0] { point[0] - b.max[0] } else { 0.0 };
            let dy = if point[1] < b.min[1] { b.min[1] - point[1] } else if point[1] > b.max[1] { point[1] - b.max[1] } else { 0.0 };
            let dz = if point[2] < b.min[2] { b.min[2] - point[2] } else if point[2] > b.max[2] { point[2] - b.max[2] } else { 0.0 };
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 < best_d2 {
                best_d2 = d2;
                best = b.kind;
            }
        }
        best
    }

    pub fn part_damage_at(
        &mut self,
        pos: [f64; 3],
        attacker_pos: Option<[f64; 3]>,
        raw_damage: f32,
        is_arrow: bool,
        max_health: f32,
    ) -> f32 {
        let part = attacker_pos.map_or(DragonPartKind::Head, |ap| Self::closest_part(pos, self.last_yaw, ap));
        self.compute_part_damage(part, raw_damage, is_arrow, max_health)
    }

    /// Exact Vanilla `EnderDragon.hurt(EnderDragonPart, DamageSource, float)`:
    /// - Head takes full damage (4x compared to non-head parts: non-head takes `dmg / 4.0 + min(dmg, 1.0)`).
    /// - Sitting phases are immune to arrows/projectiles (`is_arrow -> 0.0`) and accumulate
    ///   `sitting_damage_received`; exceeding 25% of `max_health` triggers `Takeoff`!
    pub fn compute_part_damage(
        &mut self,
        part: DragonPartKind,
        raw_damage: f32,
        is_arrow: bool,
        max_health: f32,
    ) -> f32 {
        if self.phase == DragonPhase::Dying {
            return 0.0;
        }
        if self.phase.is_sitting() && is_arrow {
            return 0.0;
        }
        let eff = if part == DragonPartKind::Head {
            raw_damage
        } else {
            raw_damage / 4.0 + raw_damage.min(1.0)
        };
        if self.phase.is_sitting() {
            self.sitting_damage_received += eff;
            if self.sitting_damage_received > max_health * 0.25 {
                self.set_phase(DragonPhase::Takeoff);
            }
        }
        eff
    }

    /// Triggers the 200-tick Vanilla `DragonDeathPhase`.
    pub fn start_dying(&mut self) {
        self.set_phase(DragonPhase::Dying);
        self.dragon_death_time = 0;
    }

    /// Runs one tick of the 11-phase Ender Dragon AI + `checkWalls` block breaking.
    #[allow(clippy::too_many_arguments)]
    pub fn tick<F>(
        &mut self,
        eid: i32,
        pos: [f64; 3],
        yaw_deg: f32,
        alive_crystals: i32,
        nearest_player: Option<[f64; 3]>,
        mob_griefing: bool,
        mut get_block: F,
        rng: &mut u64,
        out: &mut DragonTickOut,
    ) where
        F: FnMut(i32, i32, i32) -> u16,
    {
        self.last_yaw = yaw_deg;
        self.phase_ticks += 1;

        match self.phase {
            DragonPhase::HoldingPattern => {
                self.orbit_angle += if self.clockwise { -0.04 } else { 0.04 };
                let r = 40.0;
                out.target_pos = Some([
                    self.podium_pos[0] + self.orbit_angle.cos() * r,
                    self.podium_pos[1] + 20.0 + (self.orbit_angle * 2.0).sin() * 4.0,
                    self.podium_pos[2] + self.orbit_angle.sin() * r,
                ]);
                // Vanilla: chance to land scales as crystals are destroyed: 1 / (crystals + 3)
                if self.phase_ticks >= 120 {
                    if next_int(rng, (alive_crystals.max(0) + 3).max(1)) == 0 {
                        self.set_phase(DragonPhase::LandingApproach);
                    } else if let Some(p) = nearest_player {
                        if next_int(rng, 4) == 0 {
                            self.charge_target = Some(p);
                            self.set_phase(DragonPhase::StrafePlayer);
                        } else {
                            self.clockwise = !self.clockwise;
                            self.phase_ticks = 0;
                        }
                    }
                }
            }
            DragonPhase::StrafePlayer => {
                if let Some(p) = nearest_player {
                    out.target_pos = Some([p[0], p[1] + 10.0, p[2]]);
                    if self.phase_ticks == 40 {
                        out.spawn_fireball_at_player = Some(p);
                        self.set_phase(DragonPhase::HoldingPattern);
                    }
                } else {
                    self.set_phase(DragonPhase::HoldingPattern);
                }
            }
            DragonPhase::LandingApproach => {
                let approach = [self.podium_pos[0], self.podium_pos[1] + 12.0, self.podium_pos[2]];
                out.target_pos = Some(approach);
                if dist_sq(pos, approach) < 64.0 || self.phase_ticks > 160 {
                    self.set_phase(DragonPhase::Landing);
                }
            }
            DragonPhase::Landing => {
                let perch = [self.podium_pos[0], self.podium_pos[1] + 1.0, self.podium_pos[2]];
                out.target_pos = Some(perch);
                if dist_sq(pos, perch) < 9.0 || self.phase_ticks > 120 {
                    self.set_phase(DragonPhase::SittingScanning);
                }
            }
            DragonPhase::SittingScanning => {
                out.target_pos = Some([self.podium_pos[0], self.podium_pos[1] + 1.0, self.podium_pos[2]]);
                if let Some(p) = nearest_player {
                    if dist_sq(pos, p) < 400.0 && self.phase_ticks >= 25 {
                        self.set_phase(DragonPhase::SittingAttacking);
                    } else if self.phase_ticks >= 100 {
                        self.charge_target = Some(p);
                        self.set_phase(DragonPhase::ChargingPlayer);
                    }
                } else if self.phase_ticks >= 100 {
                    self.set_phase(DragonPhase::Takeoff);
                }
            }
            DragonPhase::SittingAttacking => {
                out.target_pos = Some([self.podium_pos[0], self.podium_pos[1] + 1.0, self.podium_pos[2]]);
                if self.phase_ticks >= 40 {
                    self.set_phase(DragonPhase::SittingFlaming);
                }
            }
            DragonPhase::SittingFlaming => {
                out.target_pos = Some([self.podium_pos[0], self.podium_pos[1] + 1.0, self.podium_pos[2]]);
                if self.phase_ticks == 10 {
                    let rad = (yaw_deg as f64).to_radians();
                    out.spawn_breath_cloud = Some([
                        pos[0] + rad.sin() * 5.0,
                        self.podium_pos[1] + 1.0,
                        pos[2] - rad.cos() * 5.0,
                    ]);
                }
                if self.phase_ticks >= 200 {
                    self.flame_count += 1;
                    if self.flame_count >= 4 {
                        self.set_phase(DragonPhase::Takeoff);
                    } else {
                        self.set_phase(DragonPhase::SittingScanning);
                    }
                }
            }
            DragonPhase::ChargingPlayer => {
                if let Some(tgt) = self.charge_target {
                    out.target_pos = Some(tgt);
                    if dist_sq(pos, tgt) < 16.0 || self.phase_ticks > 100 {
                        self.charge_target = None;
                        self.set_phase(DragonPhase::HoldingPattern);
                    }
                } else {
                    self.set_phase(DragonPhase::HoldingPattern);
                }
            }
            DragonPhase::Takeoff => {
                let sky = [self.podium_pos[0] + 20.0, self.podium_pos[1] + 25.0, self.podium_pos[2]];
                out.target_pos = Some(sky);
                if dist_sq(pos, sky) < 64.0 || self.phase_ticks > 80 {
                    self.set_phase(DragonPhase::HoldingPattern);
                }
            }
            DragonPhase::Dying => {
                self.dragon_death_time += 1;
                out.target_pos = Some([self.podium_pos[0], self.podium_pos[1] + 10.0, self.podium_pos[2]]);
                if self.dragon_death_time >= 200 {
                    out.death_complete = true;
                }
            }
            DragonPhase::Hovering => {
                out.target_pos = Some(pos);
            }
        }

        // `EnderDragon.checkWalls`: destroy non-dragon_immune blocks intersecting head/body.
        if mob_griefing && self.phase != DragonPhase::Dying && !self.phase.is_sitting() {
            let parts = Self::compute_parts(pos, yaw_deg);
            for part in [parts[0], parts[2]] {
                let x0 = part.min[0].floor() as i32;
                let y0 = part.min[1].floor() as i32;
                let z0 = part.min[2].floor() as i32;
                let x1 = part.max[0].floor() as i32;
                let y1 = part.max[1].floor() as i32;
                let z1 = part.max[2].floor() as i32;
                for y in y0..=y1 {
                    for z in z0..=z1 {
                        for x in x0..=x1 {
                            let st = get_block(x, y, z);
                            if st != 0 && !is_dragon_immune(st) {
                                out.break_blocks.push(BlockPos::new(x, y, z));
                            }
                        }
                    }
                }
            }
        }

        if self.phase != self.sent_phase {
            self.sent_phase = self.phase;
            out.phase_meta_frame = Some(out::frame(out::Meta::new(eid).varint(16, self.phase as i32).finish()));
        }
    }
}

/// Vanilla `WitherBoss.hurtServer` powered armor check:
/// when `health <= max_health * 0.5` (`isPowered`), arrows and tridents bounce off with 0 damage!
#[inline]
pub fn wither_is_immune_to_projectile(health: f32, max_health: f32, is_arrow_or_trident: bool) -> bool {
    is_arrow_or_trident && health <= max_health * 0.5
}

/// Vanilla `WitherBoss.customServerAiStep`: exact block-breaking volume `(-1..=1, 0..=3, -1..=1)` around feet.
pub fn wither_destroy_block_positions(pos: [f64; 3], out: &mut Vec<BlockPos>) {
    let bx = pos[0].floor() as i32;
    let by = pos[1].floor() as i32;
    let bz = pos[2].floor() as i32;
    for dy in 0..=3 {
        for dz in -1..=1 {
            for dx in -1..=1 {
                out.push(BlockPos::new(bx + dx, by + dy, bz + dz));
            }
        }
    }
}

/// Vanilla `WitherBoss`: desired hover altitude offset above target (`0.0` when powered/armored, `+5.0` otherwise).
#[inline]
pub fn wither_hover_y_offset(health: f32, max_health: f32) -> f64 {
    if health <= max_health * 0.5 { 0.0 } else { 5.0 }
}

#[inline]
fn dist_sq(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

#[allow(dead_code)]
fn _keep_rng_used(rng: &mut u64) -> f32 {
    next_f32(rng)
}
