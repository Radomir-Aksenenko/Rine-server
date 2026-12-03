//! Sparse per-mob live attribute overrides (`/attribute` and species genes).

use super::control;
use super::mobs::{next_f32, next_int, profile, MobArchetype, MobProfile};
use super::MobState;

/// Sparse per-mob live attribute overrides populated by `/attribute` or species genes (e.g. Panda Weak/Lazy).
#[derive(Clone, Debug)]
pub struct MobAttrOverrides {
    pub scale: f32,
    pub movement_speed: Option<f32>,
    pub flying_speed: Option<f32>,
    pub follow_range: Option<f32>,
    pub attack_damage: Option<f32>,
    pub attack_knockback: f32,
    pub armor: Option<f32>,
    pub armor_toughness: f32,
    pub knockback_resistance: Option<f32>,
    pub safe_fall_distance: Option<f32>,
    pub fall_damage_multiplier: f32,
    pub burning_time: f32,
    pub gravity: f64,
    pub step_height: Option<f32>,
    pub jump_strength: f64,
    pub tempt_range: Option<f32>,
    pub water_movement_efficiency: f32,
    pub movement_efficiency: f32,
    pub bounciness: f32,
    pub air_drag_modifier: f32,
    pub friction_modifier: f32,
    pub spawn_reinforcements: Option<f32>,
}

impl Default for MobAttrOverrides {
    fn default() -> Self {
        Self {
            scale: 1.0,
            movement_speed: None,
            flying_speed: None,
            follow_range: None,
            attack_damage: None,
            attack_knockback: 0.0,
            armor: None,
            armor_toughness: 0.0,
            knockback_resistance: None,
            safe_fall_distance: None,
            fall_damage_multiplier: 1.0,
            burning_time: 1.0,
            gravity: 0.08,
            step_height: None,
            jump_strength: 0.42,
            tempt_range: None,
            water_movement_efficiency: 0.0,
            movement_efficiency: 0.0,
            bounciness: 0.0,
            air_drag_modifier: 1.0,
            friction_modifier: 1.0,
            spawn_reinforcements: None,
        }
    }
}

impl MobState {
    #[inline]
    pub fn attr_overrides_mut(&mut self) -> &mut MobAttrOverrides {
        self.attr_overrides.get_or_insert_with(|| Box::new(MobAttrOverrides::default()))
    }
    #[inline] pub fn scale(&self) -> f32 { self.attr_overrides.as_deref().map_or(1.0, |o| o.scale) }
    #[inline] pub fn eff_movement_speed(&self, p: &MobProfile) -> f32 { self.attr_overrides.as_deref().and_then(|o| o.movement_speed).unwrap_or(p.movement_speed) }
    #[inline] pub fn eff_follow_range(&self, p: &MobProfile) -> f32 { self.attr_overrides.as_deref().and_then(|o| o.follow_range).unwrap_or(p.follow_range) }
    #[inline] pub fn eff_attack_damage(&self, p: &MobProfile) -> f32 { self.attr_overrides.as_deref().and_then(|o| o.attack_damage).unwrap_or(p.attack_damage) }
    #[inline] pub fn eff_attack_knockback(&self) -> f32 { self.attr_overrides.as_deref().map_or(0.0, |o| o.attack_knockback) }
    #[inline] pub fn eff_armor(&self, p: &MobProfile) -> f32 { self.attr_overrides.as_deref().and_then(|o| o.armor).unwrap_or(p.armor) }
    #[inline] pub fn eff_armor_toughness(&self) -> f32 { self.attr_overrides.as_deref().map_or(0.0, |o| o.armor_toughness) }
    #[inline] pub fn eff_knockback_resistance(&self, p: &MobProfile) -> f32 { self.attr_overrides.as_deref().and_then(|o| o.knockback_resistance).unwrap_or(p.knockback_resistance) }
    #[inline] pub fn eff_safe_fall_distance(&self, p: &MobProfile) -> f32 { self.attr_overrides.as_deref().and_then(|o| o.safe_fall_distance).unwrap_or(p.safe_fall_dist) }
    #[inline] pub fn eff_fall_damage_multiplier(&self) -> f32 { self.attr_overrides.as_deref().map_or(1.0, |o| o.fall_damage_multiplier) }
    #[inline] pub fn eff_burning_time(&self) -> f32 { self.attr_overrides.as_deref().map_or(1.0, |o| o.burning_time) }
    #[inline] pub fn eff_gravity(&self) -> f64 { self.attr_overrides.as_deref().map_or(0.08, |o| o.gravity) }
    #[inline] pub fn eff_step_height(&self, p: &MobProfile) -> f32 { self.attr_overrides.as_deref().and_then(|o| o.step_height).unwrap_or(p.step_height) }
    #[inline] pub fn eff_jump_strength(&self) -> f64 { self.attr_overrides.as_deref().map_or(0.42, |o| o.jump_strength) }
    #[inline] pub fn eff_water_movement_efficiency(&self) -> f32 { self.attr_overrides.as_deref().map_or(0.0, |o| o.water_movement_efficiency) }
    #[inline] pub fn eff_bounciness(&self) -> f32 { self.attr_overrides.as_deref().map_or(0.0, |o| o.bounciness) }
    #[inline] pub fn eff_air_drag_modifier(&self) -> f32 { self.attr_overrides.as_deref().map_or(1.0, |o| o.air_drag_modifier) }
    #[inline] pub fn eff_friction_modifier(&self) -> f32 { self.attr_overrides.as_deref().map_or(1.0, |o| o.friction_modifier) }

    pub fn set_slime_size(&mut self, size: u8) {
        let s = size.clamp(1, 127);
        self.slime_size = s;
        let hp = (s as f32) * (s as f32);
        self.max_health = hp;
        self.health = hp;
        self.speed = 0.2 + 0.1 * (s as f32);
    }

    pub fn reseed(&mut self, eid: i32) {
        self.rng = ((eid as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((self.ty as u64) << 32) ^ 0xA076_1D64_78BD_642F) | 1;
        let arch = profile(self.ty).archetype;
        if arch == MobArchetype::Chicken {
            self.egg_time = 6000 + next_int(&mut self.rng, 6000);
        } else if arch == MobArchetype::AquaticSquid {
            self.tentacle_speed = 1.0 / (next_f32(&mut self.rng) + 1.0) * 0.2;
        }
    }
}

/// Vanilla `Guardian.GuardianMoveControl.tick`: wavy swim impulse and `DATA_ID_MOVING` sync.
pub(super) fn tick_guardian_move_control(mob: &mut MobState, eid: i32, tick: u64, pos: [f64; 3], vel: &mut [f64; 3], y_rot: &mut f32, move_speed: f32) {
    if mob.move_ctrl.op == control::MoveOp::MoveTo && !mob.nav.is_done() {
        mob.move_ctrl.op = control::MoveOp::Wait;
        let (dx, dy, dz) = (mob.move_ctrl.wanted_x - pos[0], mob.move_ctrl.wanted_y - pos[1], mob.move_ctrl.wanted_z - pos[2]);
        let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-6);
        *y_rot = control::rotlerp(*y_rot, (dz.atan2(dx).to_degrees() as f32) - 90.0, 90.0);
        mob.y_body_rot = *y_rot;
        mob.speed += 0.125 * ((mob.move_ctrl.speed_modifier as f32) * move_speed - mob.speed);
        let t = (tick as f64) + (eid as f64);
        let (push, y_push) = ((t * 0.5).sin() * 0.05, (t * 0.75).sin() * 0.05);
        let (sin, cos) = (*y_rot as f64).to_radians().sin_cos();
        vel[0] += push * cos;
        vel[1] += y_push * (sin + cos) * 0.25 + (mob.speed as f64) * (dy / len) * 0.1;
        vel[2] += push * sin;
        mob.guardian_moving = true;
    } else {
        mob.speed = 0.0;
        mob.guardian_moving = false;
    }
}
