//! Vanilla 26.3 extended projectile mechanics:
//! - `ShulkerBullet` axial pathing (`selectNextMoveDirection`, `Dir`/`Steps`/`TXD`/`TYD`/`TZD`, hit-to-destroy)
//! - `ProjectileDeflection` (`NONE`, `REVERSE`, `AIM_DEFLECT`, `MOMENTUM_DEFLECT`)
//! - `AbstractWindCharge` block triggers (wooden doors/trapdoors, fence gates, buttons, levers, bells, candles)
//! - `FireworkRocketEntity` `ClipContext` line-of-sight damage check
//! - `ThrownEnderpearl` chunk-ticket & `Owner` UUID persistence

use rine_protocol::nbt::Tag;
use rine_world::{ChunkPos, DimensionId};
use std::sync::OnceLock;
use uuid::Uuid;

// ============================================================================
// 1. ShulkerBullet axial stepping (`ShulkerBullet.java`)
// ============================================================================

/// Vanilla `Direction` encoding (0=DOWN, 1=UP, 2=NORTH, 3=SOUTH, 4=WEST, 5=EAST).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum BulletDir {
    Down = 0,
    Up = 1,
    North = 2,
    South = 3,
    West = 4,
    East = 5,
}

impl BulletDir {
    #[inline]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Down),
            1 => Some(Self::Up),
            2 => Some(Self::North),
            3 => Some(Self::South),
            4 => Some(Self::West),
            5 => Some(Self::East),
            _ => None,
        }
    }

    /// Axis: 0 = X, 1 = Y, 2 = Z.
    #[inline]
    pub const fn axis(self) -> u8 {
        match self {
            Self::West | Self::East => 0,
            Self::Down | Self::Up => 1,
            Self::North | Self::South => 2,
        }
    }

    #[inline]
    pub const fn step(self) -> [i32; 3] {
        match self {
            Self::Down => [0, -1, 0],
            Self::Up => [0, 1, 0],
            Self::North => [0, 0, -1],
            Self::South => [0, 0, 1],
            Self::West => [-1, 0, 0],
            Self::East => [1, 0, 0],
        }
    }
}

/// Vanilla `ShulkerBullet` axial flight state (`Dir`, `Steps`, `TXD`, `TYD`, `TZD`).
#[derive(Clone, Copy, Debug, Default)]
pub struct ShulkerBulletFlight {
    pub move_dir: Option<BulletDir>,
    pub flight_steps: i32,
    pub target_delta: [f64; 3],
    pub rng: u64,
}

impl ShulkerBulletFlight {
    pub fn new(seed: u64) -> Self {
        Self {
            move_dir: None,
            flight_steps: 0,
            target_delta: [0.0; 3],
            rng: seed | 1,
        }
    }

    #[inline]
    fn next_u32(&mut self) -> u32 {
        self.rng = self.rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.rng >> 32) as u32
    }

    /// Vanilla `ShulkerBullet.selectNextMoveDirection(avoidAxis, target)`.
    pub fn select_next_move_direction(
        &mut self,
        pos: [f64; 3],
        avoid_axis: Option<u8>,
        target: Option<([f64; 3], f64)>,
        mut is_air: impl FnMut(i32, i32, i32) -> bool,
    ) {
        let bx = pos[0].floor() as i32;
        let by = pos[1].floor() as i32;
        let bz = pos[2].floor() as i32;
        let (tbp, y_off) = match target {
            Some((tp, th)) => {
                let yo = th * 0.5;
                ([tp[0].floor() as i32, (tp[1] + yo).floor() as i32, tp[2].floor() as i32], yo)
            }
            None => ([bx, by - 1, bz], 0.5),
        };
        let mut tx = tbp[0] as f64 + 0.5;
        let mut ty = tbp[1] as f64 + y_off;
        let mut tz = tbp[2] as f64 + 0.5;

        let dx_c = (tbp[0] as f64 + 0.5) - pos[0];
        let dy_c = (tbp[1] as f64 + 0.5) - pos[1];
        let dz_c = (tbp[2] as f64 + 0.5) - pos[2];
        let closer_than_2 = (dx_c * dx_c + dy_c * dy_c + dz_c * dz_c) < 4.0;

        let mut selection: Option<BulletDir> = None;
        if !closer_than_2 {
            let mut opts = [BulletDir::Up; 3];
            let mut n = 0usize;
            if avoid_axis != Some(0) {
                if bx < tbp[0] && is_air(bx + 1, by, bz) {
                    opts[n] = BulletDir::East;
                    n += 1;
                } else if bx > tbp[0] && is_air(bx - 1, by, bz) {
                    opts[n] = BulletDir::West;
                    n += 1;
                }
            }
            if avoid_axis != Some(1) {
                if by < tbp[1] && is_air(bx, by + 1, bz) {
                    opts[n] = BulletDir::Up;
                    n += 1;
                } else if by > tbp[1] && is_air(bx, by - 1, bz) {
                    opts[n] = BulletDir::Down;
                    n += 1;
                }
            }
            if avoid_axis != Some(2) {
                if bz < tbp[2] && is_air(bx, by, bz + 1) {
                    opts[n] = BulletDir::South;
                    n += 1;
                } else if bz > tbp[2] && is_air(bx, by, bz - 1) {
                    opts[n] = BulletDir::North;
                    n += 1;
                }
            }
            let dir = if n > 0 {
                opts[(self.next_u32() as usize) % n]
            } else {
                let mut cand = BulletDir::from_u8((self.next_u32() % 6) as u8).unwrap_or(BulletDir::Up);
                for _ in 0..5 {
                    let s = cand.step();
                    if is_air(bx + s[0], by + s[1], bz + s[2]) {
                        break;
                    }
                    cand = BulletDir::from_u8((self.next_u32() % 6) as u8).unwrap_or(BulletDir::Up);
                }
                cand
            };
            selection = Some(dir);
            let s = dir.step();
            tx = pos[0] + s[0] as f64;
            ty = pos[1] + s[1] as f64;
            tz = pos[2] + s[2] as f64;
        }

        self.move_dir = selection;
        let xa = tx - pos[0];
        let ya = ty - pos[1];
        let za = tz - pos[2];
        let dist = (xa * xa + ya * ya + za * za).sqrt();
        if dist <= 1e-9 {
            self.target_delta = [0.0; 3];
        } else {
            self.target_delta = [xa / dist * 0.15, ya / dist * 0.15, za / dist * 0.15];
        }
        self.flight_steps = 10 + ((self.next_u32() % 5) as i32) * 10;
    }

    /// Advances velocity by one Vanilla tick (`ShulkerBullet.tick`).
    pub fn step_velocity(
        &mut self,
        pos: [f64; 3],
        vel: &mut [f64; 3],
        target: Option<([f64; 3], f64)>,
        mut is_air: impl FnMut(i32, i32, i32) -> bool,
    ) {
        if target.is_none() {
            vel[1] -= 0.04;
            return;
        }
        for i in 0..3 {
            self.target_delta[i] = (self.target_delta[i] * 1.025).clamp(-1.0, 1.0);
            vel[i] += (self.target_delta[i] - vel[i]) * 0.2;
        }
        let bx = pos[0].floor() as i32;
        let by = pos[1].floor() as i32;
        let bz = pos[2].floor() as i32;
        let blocked_ahead = self.move_dir.is_some_and(|d| {
            let s = d.step();
            !is_air(bx + s[0], by + s[1], bz + s[2])
        });
        if self.flight_steps <= 0 || blocked_ahead {
            let avoid = self.move_dir.map(BulletDir::axis);
            self.select_next_move_direction(pos, avoid, target, is_air);
        } else {
            self.flight_steps -= 1;
        }
    }

    pub fn save_nbt(&self, out: &mut Vec<(String, Tag)>) {
        out.push(("Steps".into(), Tag::Int(self.flight_steps)));
        out.push(("TXD".into(), Tag::Double(self.target_delta[0])));
        out.push(("TYD".into(), Tag::Double(self.target_delta[1])));
        out.push(("TZD".into(), Tag::Double(self.target_delta[2])));
        if let Some(d) = self.move_dir {
            out.push(("Dir".into(), Tag::Int(d as i32)));
        }
    }

    pub fn load_nbt(&mut self, root: &Tag) {
        if let Some(s) = root.get("Steps").and_then(Tag::as_int) {
            self.flight_steps = s;
        }
        if let Some(v) = root.get("TXD").and_then(Tag::as_double) {
            self.target_delta[0] = v;
        }
        if let Some(v) = root.get("TYD").and_then(Tag::as_double) {
            self.target_delta[1] = v;
        }
        if let Some(v) = root.get("TZD").and_then(Tag::as_double) {
            self.target_delta[2] = v;
        }
        if let Some(d) = root.get("Dir").and_then(Tag::as_int) {
            self.move_dir = BulletDir::from_u8(d as u8);
        }
    }
}

// ============================================================================
// 2. Projectile Deflection (`ProjectileDeflection.java`)
// ============================================================================

/// Vanilla 26.3 `ProjectileDeflection` strategies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectileDeflection {
    None,
    /// `ProjectileDeflection.REVERSE`: inverts velocity + reverses owner (Breeze, powered Wither, closed Shulker).
    Reverse,
    /// `ProjectileDeflection.AIM_DEFLECT`: redirects along attacker's look vector (Ghast `LargeFireball`, `WindCharge`).
    AimDeflect,
    /// `ProjectileDeflection.MOMENTUM_DEFLECT`: bounces back along inverse impact vector with 0.5 damping.
    MomentumDeflect,
}

/// Applies Vanilla 26.3 projectile deflection to `(vel, owner_eid)`.
/// Returns `true` if deflected (so caller cancels normal hit damage/removal).
#[inline]
pub fn apply_projectile_deflection(
    kind: ProjectileDeflection,
    vel: &mut [f64; 3],
    owner_eid: &mut i32,
    deflector_eid: i32,
    deflector_look: [f64; 3],
    rng: &mut u64,
) -> bool {
    match kind {
        ProjectileDeflection::None => false,
        ProjectileDeflection::Reverse => {
            *rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let jitter = 170.0 + (((*rng >> 40) as f64) / ((1u64 << 24) as f64)) * 20.0;
            let rad = jitter.to_radians();
            let (sin, cos) = (rad.sin(), rad.cos());
            let nx = vel[0] * cos - vel[2] * sin;
            let nz = vel[0] * sin + vel[2] * cos;
            vel[0] = nx;
            vel[1] = -vel[1] * 0.5;
            vel[2] = nz;
            *owner_eid = deflector_eid;
            true
        }
        ProjectileDeflection::AimDeflect => {
            let len = (deflector_look[0] * deflector_look[0]
                + deflector_look[1] * deflector_look[1]
                + deflector_look[2] * deflector_look[2])
                .sqrt()
                .max(1e-6);
            let spd = (vel[0] * vel[0] + vel[1] * vel[1] + vel[2] * vel[2]).sqrt().max(0.5);
            vel[0] = deflector_look[0] / len * spd;
            vel[1] = deflector_look[1] / len * spd;
            vel[2] = deflector_look[2] / len * spd;
            *owner_eid = deflector_eid;
            true
        }
        ProjectileDeflection::MomentumDeflect => {
            vel[0] = -vel[0] * 0.5;
            vel[1] = -vel[1] * 0.5;
            vel[2] = -vel[2] * 0.5;
            true
        }
    }
}

/// Vanilla entity deflection rules for incoming arrows/projectiles:
/// - `breeze`: `REVERSE` for all projectiles (except `wind_charge` / `breeze_wind_charge`? Breeze deflects all `#minecraft:redirectable_projectile` & arrows!)
/// - `enderman`: teleports away instead of taking arrow damage (`None` + caller teleports)
/// - `wither` (when `is_powered`): deflects arrows & tridents (`MomentumDeflect`)
/// - `shulker` (when closed `peek == 0`): deflects arrows (`MomentumDeflect`)
#[inline]
pub fn entity_arrow_deflection(entity_name: &str, is_powered_or_closed: bool) -> ProjectileDeflection {
    match entity_name {
        "breeze" => ProjectileDeflection::Reverse,
        "wither" if is_powered_or_closed => ProjectileDeflection::MomentumDeflect,
        "shulker" if is_powered_or_closed => ProjectileDeflection::MomentumDeflect,
        _ => ProjectileDeflection::None,
    }
}

// ============================================================================
// 3. WindCharge Block Interactions (`AbstractWindCharge.EXPLOSION_DAMAGE_CALCULATOR`)
// ============================================================================

/// Kind of block interaction triggered by a `WindCharge` / `BreezeWindCharge` burst.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindBlockTrigger {
    None,
    ToggleOpen, // wooden/copper door, wooden/copper trapdoor, fence gate
    PressButton, // wooden/stone button
    ToggleLever,
    RingBell,
    ExtinguishCandle,
}

fn wind_trigger_lut() -> &'static [WindBlockTrigger] {
    static LUT: OnceLock<Vec<WindBlockTrigger>> = OnceLock::new();
    LUT.get_or_init(|| {
        let b = &rine_data::get().blocks;
        b.blocks
            .iter()
            .map(|bi| {
                let n = bi.name.strip_prefix("minecraft:").unwrap_or(&bi.name);
                if n == "iron_door" || n == "iron_trapdoor" {
                    WindBlockTrigger::None
                } else if n.ends_with("_door") || n.ends_with("_trapdoor") || n.ends_with("_fence_gate") {
                    WindBlockTrigger::ToggleOpen
                } else if n.ends_with("_button") {
                    WindBlockTrigger::PressButton
                } else if n == "lever" {
                    WindBlockTrigger::ToggleLever
                } else if n == "bell" {
                    WindBlockTrigger::RingBell
                } else if n == "candle" || n.ends_with("_candle") || n == "candle_cake" || n.ends_with("_candle_cake") {
                    WindBlockTrigger::ExtinguishCandle
                } else {
                    WindBlockTrigger::None
                }
            })
            .collect()
    })
}

/// Classifies a block state for Vanilla 26.3 Wind Charge burst interaction in O(1).
#[inline]
pub fn wind_charge_block_trigger(state: u16) -> WindBlockTrigger {
    let bid = rine_data::get().blocks.state(state).block as usize;
    wind_trigger_lut().get(bid).copied().unwrap_or(WindBlockTrigger::None)
}

/// Computes the new block state after a Wind Charge burst hits `state`, if applicable.
pub fn apply_wind_charge_to_block_state(state: u16) -> Option<(u16, WindBlockTrigger)> {
    let trig = wind_charge_block_trigger(state);
    if trig == WindBlockTrigger::None {
        return None;
    }
    let b = &rine_data::get().blocks;
    match trig {
        WindBlockTrigger::ToggleOpen => {
            let cur = b.get_prop(state, "open") == Some("true");
            let next = b.with_prop(state, "open", if cur { "false" } else { "true" })?;
            Some((next, trig))
        }
        WindBlockTrigger::PressButton => {
            if b.get_prop(state, "powered") == Some("true") {
                return None;
            }
            let next = b.with_prop(state, "powered", "true")?;
            Some((next, trig))
        }
        WindBlockTrigger::ToggleLever => {
            let cur = b.get_prop(state, "powered") == Some("true");
            let next = b.with_prop(state, "powered", if cur { "false" } else { "true" })?;
            Some((next, trig))
        }
        WindBlockTrigger::RingBell => Some((state, trig)),
        WindBlockTrigger::ExtinguishCandle => {
            if b.get_prop(state, "lit") != Some("true") {
                return None;
            }
            let next = b.with_prop(state, "lit", "false")?;
            Some((next, trig))
        }
        WindBlockTrigger::None => None,
    }
}

// ============================================================================
// 4. FireworkRocket Line-of-Sight Check (`FireworkRocketEntity.dealExplosionDamage`)
// ============================================================================

/// Vanilla `FireworkRocketEntity.dealExplosionDamage`: returns `true` if there is an unobstructed
/// collision-free ray from `explosion_pos` to the target's feet (`y`) OR torso (`y + height * 0.5`).
pub fn firework_has_line_of_sight(
    explosion_pos: [f64; 3],
    target_pos: [f64; 3],
    target_height: f64,
    mut is_opaque_collider: impl FnMut(i32, i32, i32) -> bool,
) -> bool {
    for sample_y in [target_pos[1], target_pos[1] + target_height * 0.5] {
        if ray_clear(explosion_pos, [target_pos[0], sample_y, target_pos[2]], &mut is_opaque_collider) {
            return true;
        }
    }
    false
}

fn ray_clear(a: [f64; 3], b: [f64; 3], is_solid: &mut impl FnMut(i32, i32, i32) -> bool) -> bool {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dz = b[2] - a[2];
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    if dist < 1e-4 {
        return true;
    }
    let steps = (dist * 4.0).ceil().clamp(1.0, 32.0) as usize;
    let inv = 1.0 / steps as f64;
    for i in 1..steps {
        let t = i as f64 * inv;
        let x = (a[0] + dx * t).floor() as i32;
        let y = (a[1] + dy * t).floor() as i32;
        let z = (a[2] + dz * t).floor() as i32;
        if is_solid(x, y, z) {
            return false;
        }
    }
    true
}

// ============================================================================
// 5. ThrownEnderpearl Ticket & Owner Persistence (`ThrownEnderpearl.java`)
// ============================================================================

/// Vanilla 26.3 `ThrownEnderpearl` chunk-loading ticket radius (level 32 -> 2-chunk radius) & owner UUID.
#[derive(Clone, Debug, Default)]
pub struct EnderPearlTicketState {
    pub owner_uuid: Option<Uuid>,
    pub dim: DimensionId,
    pub ticket_chunk: Option<ChunkPos>,
    pub ticket_ttl: u32,
}

impl EnderPearlTicketState {
    /// Vanilla `TicketType.ENDER_PEARL` timeout = 40 ticks.
    pub const TICKET_TTL_TICKS: u32 = 40;

    /// Updates chunk ticket when pearl crosses a chunk boundary or timer expires.
    /// Returns `Some(chunk)` when a chunk-ticket refresh is required.
    pub fn tick_chunk_ticket(&mut self, pos: [f64; 3]) -> Option<ChunkPos> {
        let cp = ChunkPos::new((pos[0].floor() as i32) >> 4, (pos[2].floor() as i32) >> 4);
        if self.ticket_chunk != Some(cp) || self.ticket_ttl == 0 {
            self.ticket_chunk = Some(cp);
            self.ticket_ttl = Self::TICKET_TTL_TICKS;
            return Some(cp);
        }
        self.ticket_ttl = self.ticket_ttl.saturating_sub(1);
        None
    }

    pub fn save_nbt(&self, out: &mut Vec<(String, Tag)>) {
        if let Some(u) = self.owner_uuid {
            let b = u.as_bytes();
            let ints = vec![
                i32::from_be_bytes([b[0], b[1], b[2], b[3]]),
                i32::from_be_bytes([b[4], b[5], b[6], b[7]]),
                i32::from_be_bytes([b[8], b[9], b[10], b[11]]),
                i32::from_be_bytes([b[12], b[13], b[14], b[15]]),
            ];
            out.push(("Owner".into(), Tag::IntArray(ints)));
        }
    }

    pub fn load_nbt(&mut self, root: &Tag) {
        if let Some(Tag::IntArray(arr)) = root.get("Owner") {
            if arr.len() == 4 {
                let mut bytes = [0u8; 16];
                for (i, &v) in arr.iter().enumerate() {
                    bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
                }
                self.owner_uuid = Some(Uuid::from_bytes(bytes));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shulker_bullet_axial_steps_and_nbt_roundtrip() {
        let mut f = ShulkerBulletFlight::new(42);
        let mut vel = [0.0; 3];
        f.select_next_move_direction([0.5, 64.5, 0.5], None, Some(([10.5, 64.0, 0.5], 1.8)), |_, _, _| true);
        assert_eq!(f.move_dir, Some(BulletDir::East));
        assert!(f.flight_steps >= 10 && f.flight_steps <= 50);
        assert!(f.target_delta[0] > 0.1);

        f.step_velocity([0.5, 64.5, 0.5], &mut vel, Some(([10.5, 64.0, 0.5], 1.8)), |_, _, _| true);
        assert!(vel[0] > 0.0);

        let mut tags = Vec::new();
        f.save_nbt(&mut tags);
        let mut f2 = ShulkerBulletFlight::new(1);
        f2.load_nbt(&Tag::Compound(tags));
        assert_eq!(f2.move_dir, f.move_dir);
        assert_eq!(f2.flight_steps, f.flight_steps);
        assert!((f2.target_delta[0] - f.target_delta[0]).abs() < 1e-9);
    }

    #[test]
    fn projectile_deflection_wind_charge_blocks_and_firework_los() {
        rine_data::init();
        let mut rng = 99u64;
        let mut vel = [1.0, 0.0, 0.0];
        let mut owner = 1;
        assert!(apply_projectile_deflection(ProjectileDeflection::AimDeflect, &mut vel, &mut owner, 7, [0.0, 0.0, -1.0], &mut rng));
        assert_eq!(owner, 7);
        assert!(vel[2] < -0.9);
        assert_eq!(entity_arrow_deflection("breeze", false), ProjectileDeflection::Reverse);
        assert_eq!(entity_arrow_deflection("wither", true), ProjectileDeflection::MomentumDeflect);
        assert_eq!(entity_arrow_deflection("shulker", true), ProjectileDeflection::MomentumDeflect);

        let b = &rine_data::get().blocks;
        let oak_door = b.default_state("minecraft:oak_door");
        let iron_door = b.default_state("minecraft:iron_door");
        let lever = b.default_state("minecraft:lever");
        let (opened_door, trig) = apply_wind_charge_to_block_state(oak_door).expect("oak door toggles");
        assert_eq!(trig, WindBlockTrigger::ToggleOpen);
        assert_eq!(b.get_prop(opened_door, "open"), Some("true"));
        assert!(apply_wind_charge_to_block_state(iron_door).is_none());
        let (pulled, ltrig) = apply_wind_charge_to_block_state(lever).expect("lever toggles");
        assert_eq!(ltrig, WindBlockTrigger::ToggleLever);
        assert_eq!(b.get_prop(pulled, "powered"), Some("true"));

        // Firework LoS blocked by wall at x=2
        assert!(!firework_has_line_of_sight([0.5, 64.5, 0.5], [4.5, 64.0, 0.5], 1.8, |x, _, _| x == 2));
        assert!(firework_has_line_of_sight([0.5, 64.5, 0.5], [4.5, 64.0, 0.5], 1.8, |_, _, _| false));

        // EnderPearl ticket & Owner UUID NBT
        let mut ep = EnderPearlTicketState {
            owner_uuid: Some(Uuid::from_u128(0x0123_4567_89ab_cdef_fedc_ba98_7654_3210)),
            dim: DimensionId::Overworld,
            ..Default::default()
        };
        assert_eq!(ep.tick_chunk_ticket([33.0, 64.0, -5.0]), Some(ChunkPos::new(2, -1)));
        assert_eq!(ep.tick_chunk_ticket([34.0, 64.0, -5.0]), None);
        let mut etags = Vec::new();
        ep.save_nbt(&mut etags);
        let mut ep2 = EnderPearlTicketState::default();
        ep2.load_nbt(&Tag::Compound(etags));
        assert_eq!(ep2.owner_uuid, ep.owner_uuid);
    }
}
