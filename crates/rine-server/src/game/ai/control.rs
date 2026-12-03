//! Vanilla 26.3 `MoveControl`, `LookControl`, `BodyRotationControl`, and `PathNavigation`.
//!
//! All controllers execute zero-allocation per-tick updates and emit `PathRequest`s for
//! parallel batch solving rather than running A* synchronously inside the entity loop.

use super::mobs::MobProfile;
use super::path_type::{table, BlockLookup, PathType, PT_FENCE_OR_WALL, PT_NO_COLLISION};
use super::pathfind::{MobPathParams, PathRequest, PathResult};

#[inline]
pub fn wrap_degrees(deg: f32) -> f32 {
    let mut d = deg % 360.0;
    if d >= 180.0 {
        d -= 360.0;
    }
    if d < -180.0 {
        d += 360.0;
    }
    d
}

#[inline]
pub fn rotlerp(source: f32, target: f32, max_change: f32) -> f32 {
    let d = wrap_degrees(target - source).clamp(-max_change, max_change);
    source + d
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MoveOp {
    Wait,
    MoveTo,
    Strafe,
    Jump,
}

#[derive(Clone, Debug)]
pub struct MoveControl {
    pub op: MoveOp,
    pub wanted_x: f64,
    pub wanted_y: f64,
    pub wanted_z: f64,
    pub speed_modifier: f64,
    pub strafe_forwards: f32,
    pub strafe_right: f32,
}

impl Default for MoveControl {
    fn default() -> Self {
        Self {
            op: MoveOp::Wait,
            wanted_x: 0.0,
            wanted_y: 0.0,
            wanted_z: 0.0,
            speed_modifier: 1.0,
            strafe_forwards: 0.0,
            strafe_right: 0.0,
        }
    }
}

impl MoveControl {
    #[inline]
    pub fn set_wanted_pos(&mut self, x: f64, y: f64, z: f64, speed: f64) {
        self.wanted_x = x;
        self.wanted_y = y;
        self.wanted_z = z;
        self.speed_modifier = speed;
        if self.op != MoveOp::Jump {
            self.op = MoveOp::MoveTo;
        }
    }

    #[inline]
    pub fn strafe(&mut self, forwards: f32, right: f32) {
        self.op = MoveOp::Strafe;
        self.strafe_forwards = forwards;
        self.strafe_right = right;
        self.speed_modifier = 0.25;
    }

    /// Runs vanilla `MoveControl.tick`, updating `y_rot`, `speed`, `zza`, `xxa`, and `jumping`.
    #[allow(clippy::too_many_arguments)]
    pub fn tick<L: BlockLookup>(
        &mut self,
        lookup: &mut L,
        pos: [f64; 3],
        y_rot: &mut f32,
        width: f32,
        base_speed: f32,
        step_height: f32,
        on_ground: bool,
        in_liquid: bool,
        zza: &mut f32,
        xxa: &mut f32,
        speed: &mut f32,
        jumping: &mut bool,
    ) {
        match self.op {
            MoveOp::Wait => {
                *zza = 0.0;
            }
            MoveOp::MoveTo => {
                self.op = MoveOp::Wait;
                let dx = self.wanted_x - pos[0];
                let dz = self.wanted_z - pos[2];
                let dy = self.wanted_y - pos[1];
                let dist_sq = dx * dx + dy * dy + dz * dz;
                if dist_sq < 2.5000003E-7 {
                    *zza = 0.0;
                    return;
                }
                let target_yaw = (dz.atan2(dx).to_degrees() as f32) - 90.0;
                *y_rot = rotlerp(*y_rot, target_yaw, 90.0);
                *speed = (self.speed_modifier as f32) * base_speed;
                *zza = *speed;
                *xxa = 0.0;

                let horiz_sq = dx * dx + dz * dz;
                let bx = pos[0].floor() as i32;
                let by = pos[1].floor() as i32;
                let bz = pos[2].floor() as i32;
                let st = lookup.get_block(bx, by, bz);
                let tb = table();
                let flags = tb.flags(st);
                let raw_pt = tb.raw(st);
                let is_door = matches!(raw_pt, PathType::DoorOpen | PathType::DoorWoodClosed | PathType::DoorIronClosed);
                let is_fence = (flags & PT_FENCE_OR_WALL) != 0;
                let feet_has_shape = st != 0 && (flags & PT_NO_COLLISION) == 0;
                let shape_top = by as f64 + tb.floor_y(st) as f64;
                // Exact vanilla `MoveControl.tick`:
                // `yd > maxUpStep && xd*xd + zd*zd < max(1.0, width)` OR non-empty collision at feet (not doors/fences).
                let need_jump = (dy > step_height as f64 && horiz_sq < width.max(1.0) as f64)
                    || (feet_has_shape && pos[1] < shape_top && !is_door && !is_fence);
                if need_jump {
                    *jumping = true;
                    self.op = MoveOp::Jump;
                }
            }
            MoveOp::Strafe => {
                let speed_val = (self.speed_modifier as f32) * base_speed;
                let mut f = self.strafe_forwards;
                let mut r = self.strafe_right;
                let mut dist = (f * f + r * r).sqrt();
                if dist < 1.0 {
                    dist = 1.0;
                }
                let inv = speed_val / dist;
                f *= inv;
                r *= inv;
                let rad = y_rot.to_radians() as f64;
                let s = rad.sin();
                let c = rad.cos();
                let move_x = (r as f64) * c - (f as f64) * s;
                let move_z = (f as f64) * c + (r as f64) * s;
                let probe_x = (pos[0] + move_x).floor() as i32;
                let probe_y = pos[1].floor() as i32;
                let probe_z = (pos[2] + move_z).floor() as i32;
                if super::path_type::get_path_type_static(lookup, probe_x, probe_y, probe_z) != PathType::Walkable {
                    self.strafe_forwards = 1.0;
                    self.strafe_right = 0.0;
                }
                *speed = speed_val;
                *zza = self.strafe_forwards;
                *xxa = self.strafe_right;
                self.op = MoveOp::Wait;
            }
            MoveOp::Jump => {
                *speed = (self.speed_modifier as f32) * base_speed;
                *zza = *speed;
                if on_ground || in_liquid {
                    self.op = MoveOp::Wait;
                }
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct LookControl {
    pub y_max_rot_speed: f32,
    pub x_max_rot_angle: f32,
    pub look_at_cooldown: i32,
    pub wanted_x: f64,
    pub wanted_y: f64,
    pub wanted_z: f64,
}

impl LookControl {
    #[inline]
    pub fn set_look_at(&mut self, x: f64, y: f64, z: f64, delta_yaw: f32, delta_pitch: f32) {
        self.wanted_x = x;
        self.wanted_y = y;
        self.wanted_z = z;
        self.y_max_rot_speed = delta_yaw;
        self.x_max_rot_angle = delta_pitch;
        self.look_at_cooldown = 2;
    }

    pub fn tick(
        &mut self,
        eye_pos: [f64; 3],
        y_head_rot: &mut f32,
        y_body_rot: f32,
        x_rot: &mut f32,
        nav_active: bool,
    ) {
        if self.look_at_cooldown > 0 {
            self.look_at_cooldown -= 1;
            let dx = self.wanted_x - eye_pos[0];
            let dy = self.wanted_y - eye_pos[1];
            let dz = self.wanted_z - eye_pos[2];
            let horiz = (dx * dx + dz * dz).sqrt();
            if horiz > 1.0E-5 || dy.abs() > 1.0E-5 {
                let target_yaw = (dz.atan2(dx).to_degrees() as f32) - 90.0;
                let target_pitch = -(dy.atan2(horiz).to_degrees() as f32);
                *y_head_rot = rotlerp(*y_head_rot, target_yaw, self.y_max_rot_speed);
                *x_rot = rotlerp(*x_rot, target_pitch, self.x_max_rot_angle);
            }
        } else {
            *y_head_rot = rotlerp(*y_head_rot, y_body_rot, 10.0);
        }

        if nav_active {
            let diff = wrap_degrees(*y_head_rot - y_body_rot);
            if diff < -75.0 {
                *y_head_rot = y_body_rot - 75.0;
            } else if diff > 75.0 {
                *y_head_rot = y_body_rot + 75.0;
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct BodyRotationControl {
    pub last_stable_y_head_rot: f32,
    pub head_stable_time: i32,
}

impl BodyRotationControl {
    /// Vanilla `BodyRotationControl.clientTick`.
    pub fn tick(&mut self, dx: f64, dz: f64, y_rot: f32, y_head_rot: f32, y_body_rot: &mut f32) {
        if dx * dx + dz * dz > 2.5000003E-7 {
            *y_body_rot = y_rot;
            self.head_stable_time = 0;
            self.last_stable_y_head_rot = y_head_rot;
            return;
        }
        let max_head = 75.0_f32;
        if (y_head_rot - self.last_stable_y_head_rot).abs() > 15.0 {
            self.head_stable_time = 0;
            self.last_stable_y_head_rot = y_head_rot;
            *y_body_rot = rotlerp(*y_body_rot, y_head_rot, max_head);
        } else {
            self.head_stable_time += 1;
            if self.head_stable_time > 10 {
                let t = (self.head_stable_time - 10).min(10) as f32 / 10.0;
                let max_angle = max_head * (1.0 - t);
                let diff = wrap_degrees(*y_body_rot - y_head_rot);
                let clamped = diff.clamp(-max_angle, max_angle);
                *y_body_rot = y_head_rot + clamped;
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct PathNavigation {
    pub path: Option<PathResult>,
    pub node_idx: usize,
    pub speed_modifier: f64,
    pub target_pos: Option<[i32; 3]>,
    pub reach_range: i32,
    pub tick_count: i32,
    pub last_stuck_check: i32,
    pub last_stuck_check_pos: [f64; 3],
    pub timeout_timer: f64,
    pub is_stuck: bool,
    pub repath_cooldown: i32,
    pub pending_req: Option<([i32; 3], i32, f64, bool)>,
    pub avoid_sun: bool,
    /// Vanilla `WallClimberNavigation.pathToPosition` fallback for spiders.
    pub wall_target: Option<[i32; 3]>,
    /// Currently opened wooden door tracked by `OpenDoorGoal` / `step_doors` so it closes once passed.
    pub opened_door: Option<[i32; 3]>,
    /// Pending door open/close or break block mutation emitted by navigation/door goals.
    pub pending_block_change: Option<([i32; 3], u16)>,
}

impl Default for PathNavigation {
    fn default() -> Self {
        Self {
            path: None,
            node_idx: 0,
            speed_modifier: 1.0,
            target_pos: None,
            reach_range: 1,
            tick_count: 0,
            last_stuck_check: 0,
            last_stuck_check_pos: [0.0; 3],
            timeout_timer: 0.0,
            is_stuck: false,
            repath_cooldown: 0,
            pending_req: None,
            avoid_sun: false,
            wall_target: None,
            opened_door: None,
            pending_block_change: None,
        }
    }
}

impl PathNavigation {
    #[inline]
    pub fn is_done(&self) -> bool {
        self.pending_req.is_none()
            && match &self.path {
                None => true,
                Some(p) => self.node_idx >= p.nodes.len(),
            }
    }

    #[inline]
    pub fn take_pending_block_change(&mut self) -> Option<([i32; 3], u16)> {
        self.pending_block_change.take()
    }

    /// Opens closed wooden doors along the active path when `can_open_doors`, and closes the
    /// previously opened door once the mob moves past it (`DoorInteractGoal` / `OpenDoorGoal`).
    pub fn step_doors<L: BlockLookup>(
        &mut self,
        lookup: &mut L,
        pos: [f64; 3],
        can_open_doors: bool,
    ) -> Option<([i32; 3], u16)> {
        if let Some(dp) = self.opened_door {
            let dx = pos[0] - (dp[0] as f64 + 0.5);
            let dz = pos[2] - (dp[2] as f64 + 0.5);
            if dx * dx + dz * dz > 2.25 {
                self.opened_door = None;
                let st = lookup.get_block(dp[0], dp[1], dp[2]);
                if let Some(closed) = super::sense::door_toggle_state(st, false) {
                    return Some((dp, closed));
                }
            }
        }
        if !can_open_doors {
            return None;
        }
        let path = self.path.as_ref()?;
        let end = (self.node_idx + 2).min(path.nodes.len());
        for i in self.node_idx..end {
            let n = path.nodes[i];
            let dx = pos[0] - (n.x as f64 + 0.5);
            let dz = pos[2] - (n.z as f64 + 0.5);
            if dx * dx + dz * dz <= 4.0 {
                let st = lookup.get_block(n.x, n.y, n.z);
                if let Some(open_st) = super::sense::door_toggle_state(st, true) {
                    self.opened_door = Some([n.x, n.y, n.z]);
                    return Some(([n.x, n.y, n.z], open_st));
                }
            }
        }
        None
    }

    pub fn stop(&mut self) {
        self.path = None;
        self.node_idx = 0;
        self.pending_req = None;
        self.wall_target = None;
    }

    /// Queues a path request to be solved in parallel on the entity tick pool.
    pub fn move_to(&mut self, target: [i32; 3], reach_range: i32, speed_mod: f64) -> bool {
        if let Some(prev) = self.target_pos {
            if prev == target && !self.is_done() {
                self.speed_modifier = speed_mod;
                return true;
            }
        }
        if self.repath_cooldown > 0 && self.target_pos == Some(target) {
            self.speed_modifier = speed_mod;
            return !self.is_done();
        }
        self.target_pos = Some(target);
        self.reach_range = reach_range;
        self.speed_modifier = speed_mod;
        self.pending_req = Some((target, reach_range, speed_mod, self.avoid_sun));
        self.repath_cooldown = 8;
        true
    }

    pub fn build_request(
        &mut self,
        ent_idx: usize,
        dim: rine_world::DimensionId,
        pos: [f64; 3],
        width: f32,
        height: f32,
        prof: &MobProfile,
    ) -> Option<PathRequest> {
        let (target, reach_range, _, avoid_sun) = self.pending_req.take()?;
        let mut params = MobPathParams::for_dims(width, height, prof.max_fall_dist, prof.step_height);
        params.apply_profile_malus(prof);
        let follow = prof.follow_range.max(16.0);
        Some(PathRequest {
            ent_idx,
            dim,
            start: pos,
            target,
            reach_range,
            max_visited: ((follow * 16.0) as usize).clamp(128, 1200),
            max_range: follow,
            avoid_sun,
            params,
        })
    }

    pub fn apply_path(&mut self, path: Option<PathResult>, pos: [f64; 3]) {
        self.path = path;
        self.node_idx = 0;
        self.is_stuck = false;
        self.timeout_timer = 0.0;
        self.last_stuck_check = self.tick_count;
        self.last_stuck_check_pos = pos;
        if let Some(p) = &self.path {
            if p.nodes.len() > 1 {
                self.node_idx = 1;
            }
        }
    }

    pub fn tick(
        &mut self,
        pos: [f64; 3],
        width: f32,
        speed_attr: f32,
        move_ctrl: &mut MoveControl,
    ) {
        self.tick_count += 1;
        if self.repath_cooldown > 0 {
            self.repath_cooldown -= 1;
        }
        if self.is_done() {
            // Exact vanilla `WallClimberNavigation.tick`: walk directly toward target so spiders climb walls.
            if let Some(tp) = self.wall_target {
                let tx = tp[0] as f64 + 0.5;
                let ty = tp[1] as f64 + 0.5;
                let tz = tp[2] as f64 + 0.5;
                let w_sq = (width as f64) * (width as f64);
                let d3 = (tx - pos[0]).powi(2) + (ty - pos[1]).powi(2) + (tz - pos[2]).powi(2);
                let d2_xz = (tx - pos[0]).powi(2) + (tz - pos[2]).powi(2);
                let arrived = d3 < w_sq || (pos[1] > tp[1] as f64 && d2_xz < w_sq);
                if arrived {
                    self.wall_target = None;
                } else {
                    move_ctrl.set_wanted_pos(tp[0] as f64, tp[1] as f64, tp[2] as f64, self.speed_modifier);
                }
            }
            return;
        }

        self.follow_the_path(pos, width, speed_attr);
        if self.is_done() {
            return;
        }
        if let Some(p) = &self.path {
            if let Some(node) = p.nodes.get(self.node_idx) {
                move_ctrl.set_wanted_pos(node.x as f64 + 0.5, node.y as f64, node.z as f64 + 0.5, self.speed_modifier);
            }
        }
    }

    fn follow_the_path(&mut self, pos: [f64; 3], width: f32, speed_attr: f32) {
        let Some(p) = &self.path else { return };
        if self.node_idx >= p.nodes.len() {
            return;
        }
        let max_dist_xz = (width > 0.75).then_some(width * 0.5).unwrap_or(0.75 - width * 0.5) as f64;
        let reach_xz = max_dist_xz.max(0.45);
        while self.node_idx < p.nodes.len() {
            let n = p.nodes[self.node_idx];
            let dx = (n.x as f64 + 0.5 - pos[0]).abs();
            let dy = (n.y as f64 - pos[1]).abs();
            let dz = (n.z as f64 + 0.5 - pos[2]).abs();
            if dx < reach_xz && dz < reach_xz && dy < 1.0 {
                self.node_idx += 1;
            } else {
                break;
            }
        }

        // Stuck detection (`PathNavigation.doStuckDetection`)
        if self.tick_count - self.last_stuck_check > 100 {
            let d2 = (pos[0] - self.last_stuck_check_pos[0]).powi(2)
                + (pos[1] - self.last_stuck_check_pos[1]).powi(2)
                + (pos[2] - self.last_stuck_check_pos[2]).powi(2);
            if d2 < 2.25 {
                self.is_stuck = true;
                self.stop();
                return;
            }
            self.last_stuck_check = self.tick_count;
            self.last_stuck_check_pos = pos;
        }

        if let Some(p) = &self.path {
            if self.node_idx < p.nodes.len() {
                let _ = speed_attr;
            }
        }
    }
}
