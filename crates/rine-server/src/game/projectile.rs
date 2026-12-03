//! Vanilla 26.3 projectile simulation covering ALL 21 projectile entity types:
//! - Arrows: `arrow`, `spectral_arrow`, `trident` (`AbstractArrow`, `SpectralArrow`, `ThrownTrident`)
//! - Throwables: `snowball`, `egg`, `ender_pearl`, `experience_bottle`, `splash_potion`,
//!   `lingering_potion`, `llama_spit` (`ThrowableItemProjectile`, `LlamaSpit`)
//! - Hurting projectiles: `small_fireball`, `fireball`, `dragon_fireball`, `wither_skull`,
//!   `wind_charge`, `breeze_wind_charge` (`AbstractHurtingProjectile`, `AbstractWindCharge`)
//! - Special projectiles: `shulker_bullet`, `evoker_fangs`, `firework_rocket`, `eye_of_ender`,
//!   `fishing_bobber`.

use ahash::AHashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};

/// Arrow variant for `Kind::Arrow`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrowKind {
    Normal,
    Spectral,
    Tipped(crate::potion::PotionRef),
    Trident,
}

/// Vanilla damage type name for a projectile kind (`DamageTypes.TRIDENT` vs `DamageTypes.ARROW`).
#[inline]
pub const fn arrow_damage_cause(kind: ArrowKind) -> &'static str {
    match kind {
        ArrowKind::Trident => "trident",
        _ => "arrow",
    }
}

/// Vanilla 26.3 `power.json`: adds `0.5 * lvl + 0.5` (`linear(1.0, 0.5)`) to base arrow damage `2.0`.
#[inline]
pub fn power_base_damage(power_lvl: u8) -> f32 {
    if power_lvl == 0 {
        2.0
    } else {
        2.0 + 0.5 * power_lvl as f32 + 0.5
    }
}

/// Vanilla `AbstractArrow.doKnockback`: Punch horizontal impulse (`0.6 * lvl * (1 - kb_res)`) + `0.1` Y.
#[inline]
pub fn punch_velocity(vel: [f64; 3], punch_lvl: u8, knockback_res: f64) -> Option<[f64; 3]> {
    if punch_lvl == 0 {
        return None;
    }
    let scale = (1.0 - knockback_res.clamp(0.0, 1.0)) * f64::from(punch_lvl) * 0.6;
    if scale <= 0.0 {
        return None;
    }
    let hlen = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
    if hlen <= 1e-9 {
        return None;
    }
    Some([(vel[0] / hlen) * scale, 0.1, (vel[2] / hlen) * scale])
}

/// Vanilla `impaling.json`: `+2.5 * lvl` bonus damage against `#minecraft:sensitive_to_impaling`.
#[inline]
pub fn impaling_bonus(impaling_lvl: u8, target_vuln: u8) -> f32 {
    if impaling_lvl > 0 && (target_vuln & crate::combat_data::VULN_IMPALING) != 0 {
        2.5 * impaling_lvl as f32
    } else {
        0.0
    }
}

/// Per-arrow enchantment & ThrownTrident runtime state stored side-band for zero-overhead
/// compatibility with parallel `step_arrow`.
#[derive(Clone, Debug, Default)]
pub struct ArrowMeta {
    pub punch: u8,
    pub flame: bool,
    pub piercing: u8,
    pub loyalty: u8,
    pub channeling: bool,
    pub impaling: u8,
    pub trident_item: Option<crate::stack::Stack>,
    pub dealt_damage: bool,
    pub returning: bool,
    pub return_sound_played: bool,
    pub pierced_players: Vec<usize>,
    pub pierced_mobs: Vec<usize>,
}

/// Main-thread enchantment side effects produced by `step_arrow`.
#[derive(Clone, Copy, Debug)]
pub enum PendingArrowEffect {
    HitPlayer {
        arrow_eid: i32,
        owner_eid: i32,
        slot: usize,
        vel: [f64; 3],
        pos: [f64; 3],
        punch: u8,
        flame: bool,
        channeling: bool,
    },
    HitMob {
        arrow_eid: i32,
        owner_eid: i32,
        ent_idx: usize,
        vel: [f64; 3],
        pos: [f64; 3],
        base_damage: f32,
        punch: u8,
        flame: bool,
        impaling: u8,
        channeling: bool,
    },
    ChannelingBlock {
        owner_eid: i32,
        pos: [f64; 3],
    },
}

/// Result of one main-thread Loyalty tick for a thrown trident (`ThrownTrident.tick`).
#[derive(Clone, Debug, PartialEq)]
pub enum LoyaltyStep {
    NotReturning,
    Returning { first_tick: bool, arrived: bool, pickup_item: Option<crate::stack::Stack> },
    DropAndRemove { item: Option<crate::stack::Stack> },
}

struct Sideband {
    arrow_meta_count: AtomicUsize,
    arrow_meta: RwLock<AHashMap<i32, ArrowMeta>>,
    has_pending_effects: AtomicBool,
    pending_effects: Mutex<Vec<PendingArrowEffect>>,
    has_ff_teams: AtomicBool,
    player_teams: RwLock<Vec<(i32, usize, u32, bool)>>,
}

impl Sideband {
    fn new() -> Self {
        Self {
            arrow_meta_count: AtomicUsize::new(0),
            arrow_meta: RwLock::new(AHashMap::new()),
            has_pending_effects: AtomicBool::new(false),
            pending_effects: Mutex::new(Vec::new()),
            has_ff_teams: AtomicBool::new(false),
            player_teams: RwLock::new(Vec::new()),
        }
    }
}

#[cfg(not(test))]
#[inline]
fn with_sideband<R>(f: impl FnOnce(&Sideband) -> R) -> R {
    static SIDEBAND: OnceLock<Sideband> = OnceLock::new();
    f(SIDEBAND.get_or_init(Sideband::new))
}

#[cfg(test)]
#[inline]
fn with_sideband<R>(f: impl FnOnce(&Sideband) -> R) -> R {
    thread_local! {
        static SIDEBAND: Sideband = Sideband::new();
    }
    SIDEBAND.with(f)
}

static LIGHTNING_ROD_BLOCKS: OnceLock<[u16; 8]> = OnceLock::new();

#[inline]
fn push_pending_effect(fx: PendingArrowEffect) {
    with_sideband(|s| {
        if let Ok(mut q) = s.pending_effects.lock() {
            q.push(fx);
            s.has_pending_effects.store(true, Ordering::Release);
        }
    });
}

/// Vanilla 26.3 `#minecraft:lightning_rods` (`tags/block/lightning_rods.json`, all 8 copper variants).
#[inline]
fn is_lightning_rod_block(block_id: u16) -> bool {
    let ids = LIGHTNING_ROD_BLOCKS.get_or_init(|| {
        const NAMES: [&str; 8] = [
            "minecraft:lightning_rod",
            "minecraft:exposed_lightning_rod",
            "minecraft:weathered_lightning_rod",
            "minecraft:oxidized_lightning_rod",
            "minecraft:waxed_lightning_rod",
            "minecraft:waxed_exposed_lightning_rod",
            "minecraft:waxed_weathered_lightning_rod",
            "minecraft:waxed_oxidized_lightning_rod",
        ];
        let b = &rine_data::get().blocks;
        let mut out = [u16::MAX; 8];
        for (i, name) in NAMES.iter().enumerate() {
            if let Some(bi) = b.block(name) {
                out[i] = bi.id as u16;
            }
        }
        out
    });
    ids.contains(&block_id)
}

/// Returns the active `Piercing` level (`0..=127`) of arrow `eid` (0 for normal/non-piercing arrows).
/// Used for `LivingEntity.applyItemBlocking` shield-bypass checks (`AbstractArrow.getPierceLevel() > 0`).
#[inline]
pub fn arrow_pierce_level(eid: i32) -> u8 {
    with_sideband(|s| {
        if s.arrow_meta_count.load(Ordering::Acquire) == 0 {
            return 0;
        }
        s.arrow_meta
            .read()
            .ok()
            .and_then(|m| m.get(&eid).map(|meta| meta.piercing))
            .unwrap_or(0)
    })
}

/// Clones the sideband `ArrowMeta` for Anvil NBT persistence (`entity_data::save`).
#[inline]
pub fn arrow_meta_snapshot(eid: i32) -> Option<ArrowMeta> {
    with_sideband(|s| {
        if s.arrow_meta_count.load(Ordering::Acquire) == 0 {
            return None;
        }
        s.arrow_meta.read().ok().and_then(|m| m.get(&eid).cloned())
    })
}

/// Resets `dealt_damage` when a trident is deflected so it can still bounce/land cleanly.
#[inline]
pub fn reset_trident_dealt(eid: i32) {
    with_sideband(|s| {
        if s.arrow_meta_count.load(Ordering::Acquire) == 0 {
            return;
        }
        if let Ok(mut m) = s.arrow_meta.write() {
            if let Some(a) = m.get_mut(&eid) {
                a.dealt_damage = false;
            }
        }
    });
}

/// Registers enchantment/trident metadata for a freshly spawned arrow/trident entity.
pub fn register_arrow_meta(eid: i32, meta: ArrowMeta) {
    with_sideband(|s| {
        if let Ok(mut map) = s.arrow_meta.write() {
            map.insert(eid, meta);
            s.arrow_meta_count.store(map.len(), Ordering::Release);
        }
    });
}

/// Returns true when at least one active arrow/trident carries side-band enchantment metadata.
#[inline]
pub fn has_arrow_meta() -> bool {
    with_sideband(|s| s.arrow_meta_count.load(Ordering::Acquire) > 0)
}

/// Drains main-thread enchantment effects queued by parallel `step_arrow` (zero-alloc/lock-free when empty).
pub fn drain_pending_effects() -> Vec<PendingArrowEffect> {
    with_sideband(|s| {
        if !s.has_pending_effects.load(Ordering::Acquire) {
            return Vec::new();
        }
        if let Ok(mut q) = s.pending_effects.lock() {
            s.has_pending_effects.store(false, Ordering::Release);
            if q.is_empty() {
                return Vec::new();
            }
            std::mem::take(&mut *q)
        } else {
            Vec::new()
        }
    })
}

/// Removes side-band metadata for arrow entities that no longer exist.
pub fn prune_arrow_meta(keep: impl Fn(i32) -> bool) {
    with_sideband(|s| {
        if s.arrow_meta_count.load(Ordering::Acquire) == 0 {
            return;
        }
        if let Ok(mut map) = s.arrow_meta.write() {
            map.retain(|&eid, _| keep(eid));
            s.arrow_meta_count.store(map.len(), Ordering::Release);
        }
    });
}

/// Returns all arrow eids currently registered with `loyalty > 0`.
pub fn loyalty_trident_eids() -> Vec<i32> {
    with_sideband(|s| {
        if s.arrow_meta_count.load(Ordering::Acquire) == 0 {
            return Vec::new();
        }
        s.arrow_meta
            .read()
            .map(|m| m.iter().filter_map(|(&eid, meta)| (meta.loyalty > 0).then_some(eid)).collect())
            .unwrap_or_default()
    })
}

/// Fast-path clear of the team friendly-fire table (zero locks/allocs when already empty).
#[inline]
pub fn clear_player_teams() {
    with_sideband(|s| {
        if s.has_ff_teams.swap(false, Ordering::Release) {
            if let Ok(mut buf) = s.player_teams.write() {
                buf.clear();
            }
        }
    });
}

/// Syncs online players' `(eid, slot, team_id, friendly_fire)` for `Team.friendlyFire` checks in `step_arrow`,
/// reusing the existing `Vec` buffer without per-tick heap allocations.
pub fn sync_player_teams(entries: impl Iterator<Item = (i32, usize, u32, bool)>) {
    with_sideband(|s| {
        let Ok(mut buf) = s.player_teams.write() else { return };
        buf.clear();
        let mut any_disabled = false;
        for e in entries {
            if !e.3 {
                any_disabled = true;
            }
            buf.push(e);
        }
        if !any_disabled {
            buf.clear();
            s.has_ff_teams.store(false, Ordering::Release);
        } else {
            s.has_ff_teams.store(true, Ordering::Release);
        }
    });
}

/// Vanilla `Player.canHarmPlayer` check for projectiles (`owner_eid` shooting player `victim_slot`).
#[inline]
pub fn can_proj_harm_player(owner_eid: i32, victim_slot: usize) -> bool {
    if owner_eid == 0 {
        return true;
    }
    with_sideband(|s| {
        if !s.has_ff_teams.load(Ordering::Acquire) {
            return true;
        }
        let Ok(buf) = s.player_teams.read() else { return true };
        let Some(&(_, _, a_tid, a_ff)) = buf.iter().find(|&&(eid, _, _, _)| eid == owner_eid) else {
            return true;
        };
        if a_ff {
            return true;
        }
        let Some(&(v_eid, _, v_tid, _)) = buf.iter().find(|&&(_, slot, _, _)| slot == victim_slot) else {
            return true;
        };
        if v_eid == owner_eid {
            return true;
        }
        a_tid != v_tid
    })
}

/// Advances one tick of `ThrownTrident.tick` Loyalty return steering.
#[allow(clippy::too_many_arguments)]
pub fn step_loyalty_trident(
    eid: i32,
    in_ground: &mut bool,
    in_ground_time: u16,
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    owner_eye: Option<[f64; 3]>,
    owner_alive: bool,
) -> LoyaltyStep {
    with_sideband(|s| {
        if s.arrow_meta_count.load(Ordering::Acquire) == 0 {
            return LoyaltyStep::NotReturning;
        }
        let Ok(mut map) = s.arrow_meta.write() else {
            return LoyaltyStep::NotReturning;
        };
        let Some(meta) = map.get_mut(&eid) else {
            return LoyaltyStep::NotReturning;
        };
        if meta.loyalty == 0 {
            return LoyaltyStep::NotReturning;
        }
        if *in_ground && in_ground_time > 4 {
            meta.dealt_damage = true;
        }
        if !meta.dealt_damage && !meta.returning {
            return LoyaltyStep::NotReturning;
        }
        let Some(target) = owner_eye.filter(|_| owner_alive) else {
            let item = meta.trident_item.take();
            map.remove(&eid);
            s.arrow_meta_count.store(map.len(), Ordering::Release);
            return LoyaltyStep::DropAndRemove { item };
        };
        meta.returning = true;
        *in_ground = false;
        let dx = target[0] - pos[0];
        let dy = target[1] - pos[1];
        let dz = target[2] - pos[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        let first_tick = !meta.return_sound_played;
        meta.return_sound_played = true;

        let l = meta.loyalty as f64;
        pos[1] += dy * 0.015 * l;
        let accel = 0.05 * l;
        if dist > 1e-6 {
            vel[0] = vel[0] * 0.95 + (dx / dist) * accel;
            vel[1] = vel[1] * 0.95 + (dy / dist) * accel;
            vel[2] = vel[2] * 0.95 + (dz / dist) * accel;
        }
        pos[0] += vel[0];
        pos[1] += vel[1];
        pos[2] += vel[2];

        let ndx = target[0] - pos[0];
        let ndy = target[1] - pos[1];
        let ndz = target[2] - pos[2];
        let arrived = ndx * ndx + ndy * ndy + ndz * ndz <= 2.25;
        if arrived {
            let item = meta.trident_item.take();
            map.remove(&eid);
            s.arrow_meta_count.store(map.len(), Ordering::Release);
            LoyaltyStep::Returning { first_tick, arrived: true, pickup_item: item }
        } else {
            LoyaltyStep::Returning { first_tick, arrived: false, pickup_item: None }
        }
    })
}

/// Projectile kind for `Kind::Throwable`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThrowableKind {
    Snowball,
    Egg,
    EnderPearl,
    ExperienceBottle,
    SplashPotion(crate::potion::PotionRef),
    LingeringPotion(crate::potion::PotionRef),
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

/// `FishingHook.FishHookState`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum FishHookState {
    #[default]
    Flying = 0,
    HookedInEntity = 1,
    Bobbing = 2,
}

/// Full vanilla `FishingHook` runtime state (zero heap allocations, `Copy`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FishingBobberState {
    pub state: FishHookState,
    pub hooked_eid: i32,
    pub life: i16,
    pub nibble: i16,
    pub time_until_lured: i16,
    pub time_until_hooked: i16,
    pub out_of_water_time: u8,
    pub luck: u8,
    pub lure_speed: u16,
    pub open_water: bool,
    pub biting: bool,
    pub fish_angle_bits: u32,
    pub rng_state: u64,
}

impl Default for FishingBobberState {
    #[inline]
    fn default() -> Self {
        Self::new(0, 0, 1)
    }
}

impl FishingBobberState {
    #[inline]
    pub const fn new(luck: u8, lure_speed: u16, seed: u64) -> Self {
        let s = seed ^ 0x9E37_79B9_7F4A_7C15;
        Self {
            state: FishHookState::Flying,
            hooked_eid: 0,
            life: 0,
            nibble: 0,
            time_until_lured: 0,
            time_until_hooked: 0,
            out_of_water_time: 0,
            luck,
            lure_speed,
            open_water: true,
            biting: false,
            fish_angle_bits: 0,
            rng_state: if s == 0 { 1 } else { s },
        }
    }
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
    FishingBobber(FishingBobberState),
}

/// Resolved impact of a thrown projectile during parallel physics.
#[derive(Clone, Copy, Debug)]
pub struct ThrowableHit {
    pub eid: i32,
    pub age: i32,
    pub kind: ThrowableKind,
    pub owner_eid: i32,
    pub old_pos: [f64; 3],
    pub hit_pos: [f64; 3],
    pub hit_player: Option<usize>,
    pub hit_mob: Option<usize>,
    pub hit_block: Option<([i32; 3], u8)>,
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

/// Single particle emission produced by `FishingHook.catchingFish`.
#[derive(Clone, Copy, Debug)]
pub struct FishingParticle {
    /// `0` = bubble, `1` = fishing, `2` = splash.
    pub kind: u8,
    pub pos: [f64; 3],
    pub delta: [f32; 3],
    pub speed: f32,
    pub count: i32,
}

impl Default for FishingParticle {
    #[inline]
    fn default() -> Self {
        Self { kind: 0, pos: [0.0; 3], delta: [0.0; 3], speed: 0.0, count: 0 }
    }
}

/// Side effects emitted by one tick of `step_fishing_bobber` (zero heap allocations).
#[derive(Clone, Copy, Debug, Default)]
pub struct FishingStepOut {
    pub hooked_eid_changed: Option<i32>,
    pub biting_changed: Option<bool>,
    pub clear_owner_bobber: bool,
    pub splash_sound_pitch: Option<f32>,
    pub particle_count: u8,
    pub particles: [FishingParticle; 3],
}

impl FishingStepOut {
    #[inline]
    fn push_particle(&mut self, p: FishingParticle) {
        let i = self.particle_count as usize;
        if i < 3 {
            self.particles[i] = p;
            self.particle_count += 1;
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.hooked_eid_changed.is_none()
            && self.biting_changed.is_none()
            && !self.clear_owner_bobber
            && self.splash_sound_pitch.is_none()
            && self.particle_count == 0
    }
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
    FishingTick { eid: i32, owner_eid: i32, out: FishingStepOut },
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

/// Slab ray-AABB intersection returning `(t, hit_face_dir)`.
#[inline]
pub fn ray_aabb_t_face(start: [f64; 3], vel: [f64; 3], bb: [f64; 6]) -> Option<(f64, u8)> {
    let mut tmin = 0.0_f64;
    let mut tmax = 1.0_f64;
    let mut face = if vel[1] <= 0.0 { 1u8 } else { 0u8 };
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
            let enter_face = match (i, inv >= 0.0) {
                (0, true) => 4,
                (0, false) => 5,
                (1, true) => 0,
                (1, false) => 1,
                (2, true) => 2,
                _ => 3,
            };
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            if t1 > tmin {
                tmin = t1;
                face = enter_face;
            }
            tmax = tmax.min(t2);
            if tmin > tmax {
                return None;
            }
        }
    }
    Some((tmin, face))
}

/// Raycasts a projectile segment against solid block shapes, returning earliest hit `(t, block_pos, face)`.
pub fn raycast_block_hit(
    start: [f64; 3],
    vel: [f64; 3],
    mut get_block: impl FnMut(i32, i32, i32) -> u16,
) -> Option<(f64, [i32; 3], u8)> {
    let blocks = &rine_data::get().blocks;
    let min_x = start[0].min(start[0] + vel[0]).floor() as i32;
    let max_x = start[0].max(start[0] + vel[0]).floor() as i32;
    let min_y = start[1].min(start[1] + vel[1]).floor() as i32;
    let max_y = start[1].max(start[1] + vel[1]).floor() as i32;
    let min_z = start[2].min(start[2] + vel[2]).floor() as i32;
    let max_z = start[2].max(start[2] + vel[2]).floor() as i32;
    let mut best: Option<(f64, [i32; 3], u8)> = None;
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
                    if let Some((t, f)) = ray_aabb_t_face(start, vel, bb) {
                        if best.is_none_or(|(bt, _, _)| t < bt) {
                            best = Some((t, [bx, by, bz], f));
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
                    if let Some((t, f)) = ray_aabb_t_face(start, vel, bb) {
                        if best.is_none_or(|(bt, _, _)| t < bt) {
                            best = Some((t, [bx, by, bz], f));
                        }
                    }
                }
            }
        }
    }
    best
}

/// Raycasts a projectile segment against solid block shapes, returning earliest hit `t in [0, 1]`.
pub fn raycast_block(
    start: [f64; 3],
    vel: [f64; 3],
    get_block: impl FnMut(i32, i32, i32) -> u16,
) -> Option<f64> {
    raycast_block_hit(start, vel, get_block).map(|(t, _, _)| t)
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
    let has_meta = has_arrow_meta();
    let (mut is_loyalty, mut is_returning, mut trident_dealt, mut piercing_lvl) = (false, false, false, 0u8);
    if has_meta {
        with_sideband(|s| {
            if let Ok(map) = s.arrow_meta.read() {
                if let Some(m) = map.get(&eid) {
                    is_loyalty = m.loyalty > 0;
                    is_returning = m.returning;
                    trident_dealt = m.dealt_damage;
                    piercing_lvl = m.piercing;
                }
            }
        });
    }
    if is_returning {
        // Returning Loyalty trident (`noPhysics = true`): steered on the main thread by `step_loyalty_trident`.
        return ArrowStepOut::None;
    }
    if *in_ground {
        let st = get_block(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
        let sh = blocks.state(st).shape as usize;
        if sh == 0 || (sh != 1 && blocks.shapes[sh].is_empty()) {
            *in_ground = false;
            *in_ground_time = 0;
            *vel = [0.0; 3];
        } else {
            *in_ground_time += 1;
            if is_loyalty {
                if *in_ground_time > 4 {
                    with_sideband(|s| {
                        if let Ok(mut map) = s.arrow_meta.write() {
                            if let Some(m) = map.get_mut(&eid) {
                                m.dealt_damage = true;
                            }
                        }
                    });
                }
            } else if *in_ground_time >= 1200 {
                *removed = true;
            }
        }
        return ArrowStepOut::None;
    }

    let start = *pos;
    let v = *vel;
    let best_block = raycast_block_hit(start, v, &mut get_block);
    let best_block_t = best_block.map(|(t, _, _)| t);
    let max_t = best_block_t.unwrap_or(1.0);
    let skip_eid = if age < 5 { owner_eid } else { 0 };
    let (mut best_player, mut best_mob) = if kind == ArrowKind::Trident && trident_dealt {
        // `ThrownTrident.findHitEntity`: returns null once `dealtDamage == true`.
        (None, None)
    } else {
        (raycast_player(start, v, max_t, skip_eid), raycast_mob(start, v, max_t, skip_eid))
    };

    // Filter out already-pierced entities for `Piercing` arrows (`AbstractArrow.piercingIgnoreEntityIds`).
    if piercing_lvl > 0 && (best_player.is_some() || best_mob.is_some()) {
        with_sideband(|s| {
            if let Ok(map) = s.arrow_meta.read() {
                if let Some(m) = map.get(&eid) {
                    if let Some((ps, _)) = best_player {
                        if m.pierced_players.contains(&ps) {
                            best_player = None;
                        }
                    }
                    if let Some((mi, _)) = best_mob {
                        if m.pierced_mobs.contains(&mi) {
                            best_mob = None;
                        }
                    }
                }
            }
        });
    }

    if best_player.is_some() || best_mob.is_some() {
        let hit_player_first = match (best_player, best_mob) {
            (Some((_, pt)), Some((_, mt))) => pt <= mt,
            (Some(_), None) => true,
            _ => false,
        };
        // Enforce `Team.friendlyFire` (`Player.canHarmPlayer`) on player-to-player projectile hits.
        if hit_player_first {
            if let Some((slot, _)) = best_player {
                if !can_proj_harm_player(owner_eid, slot) {
                    vel[0] *= -0.1;
                    vel[1] *= -0.1;
                    vel[2] *= -0.1;
                    return ArrowStepOut::None;
                }
            }
        }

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

        let mut keep_flying = false;
        if has_meta {
            with_sideband(|s| {
                if let Ok(mut map) = s.arrow_meta.write() {
                    if let Some(m) = map.get_mut(&eid) {
                        if kind == ArrowKind::Trident {
                            m.dealt_damage = true;
                        }
                        if m.piercing > 0 {
                            if hit_player_first {
                                if let Some((ps, _)) = best_player {
                                    m.pierced_players.push(ps);
                                }
                            } else if let Some((mi, _)) = best_mob {
                                m.pierced_mobs.push(mi);
                            }
                            let total_pierced = m.pierced_players.len() + m.pierced_mobs.len();
                            if total_pierced <= m.piercing as usize {
                                keep_flying = true;
                            }
                        }
                        if m.punch > 0 || m.flame || m.impaling > 0 || m.channeling {
                            if hit_player_first {
                                if let Some((ps, pt)) = best_player {
                                    let hp = [start[0] + v[0] * pt, start[1] + v[1] * pt, start[2] + v[2] * pt];
                                    push_pending_effect(PendingArrowEffect::HitPlayer {
                                        arrow_eid: eid,
                                        owner_eid,
                                        slot: ps,
                                        vel: v,
                                        pos: hp,
                                        punch: m.punch,
                                        flame: m.flame,
                                        channeling: m.channeling,
                                    });
                                }
                            } else if let Some((mi, mt)) = best_mob {
                                let hp = [start[0] + v[0] * mt, start[1] + v[1] * mt, start[2] + v[2] * mt];
                                push_pending_effect(PendingArrowEffect::HitMob {
                                    arrow_eid: eid,
                                    owner_eid,
                                    ent_idx: mi,
                                    vel: v,
                                    pos: hp,
                                    base_damage: final_dmg,
                                    punch: m.punch,
                                    flame: m.flame,
                                    impaling: m.impaling,
                                    channeling: m.channeling,
                                });
                            }
                        }
                    }
                }
            });
        }

        if kind == ArrowKind::Trident {
            // Tridents bounce off hit target instead of disappearing!
            vel[0] *= -0.01;
            vel[1] *= -0.1;
            vel[2] *= -0.01;
        } else if keep_flying {
            // Piercing arrow continues flying past the pierced target!
            *pos = [start[0] + v[0], start[1] + v[1], start[2] + v[2]];
        } else {
            *removed = true;
        }
        if hit_player_first {
            if let Some((slot, _)) = best_player {
                return ArrowStepOut::HitPlayer { slot, damage: final_dmg, kind };
            }
        } else if let Some((ent_idx, _)) = best_mob {
            return ArrowStepOut::HitMob { ent_idx, damage: final_dmg, kind };
        }
        return ArrowStepOut::None;
    }

    if let Some((t, bpos, _face)) = best_block {
        *pos = [start[0] + v[0] * t, start[1] + v[1] * t, start[2] + v[2] * t];
        *vel = [0.0; 3];
        *in_ground = true;
        *in_ground_time = 0;
        let cleared_crit = *crit;
        *crit = false;
        if has_meta {
            with_sideband(|s| {
                if let Ok(mut map) = s.arrow_meta.write() {
                    if let Some(m) = map.get_mut(&eid) {
                        m.piercing = 0;
                        m.pierced_players.clear();
                        m.pierced_mobs.clear();
                        if kind == ArrowKind::Trident && m.channeling {
                            let bst = get_block(bpos[0], bpos[1], bpos[2]);
                            if is_lightning_rod_block(blocks.state(bst).block) {
                                push_pending_effect(PendingArrowEffect::ChannelingBlock {
                                    owner_eid,
                                    pos: [bpos[0] as f64 + 0.5, bpos[1] as f64 + 1.0, bpos[2] as f64 + 0.5],
                                });
                            }
                        }
                    }
                }
            });
        }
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
    let best_block = raycast_block_hit(start, v, &mut get_block);
    let max_t = best_block.map_or(1.0, |(t, _, _)| t);
    let skip_eid = if age < 5 { owner_eid } else { 0 };
    let best_player = raycast_player(start, v, max_t, skip_eid);
    let best_mob = raycast_mob(start, v, max_t, skip_eid);

    let hit_t = match (best_player, best_mob, best_block) {
        (Some((ps, pt)), Some((ms, mt)), _) => {
            if pt <= mt {
                Some((pt, Some(ps), None, None))
            } else {
                Some((mt, None, Some(ms), None))
            }
        }
        (Some((ps, pt)), None, _) => Some((pt, Some(ps), None, None)),
        (None, Some((ms, mt)), _) => Some((mt, None, Some(ms), None)),
        (None, None, Some((bt, bpos, face))) => Some((bt, None, None, Some((bpos, face)))),
        (None, None, None) => None,
    };

    if let Some((t, hit_player, hit_mob, hit_block)) = hit_t {
        *removed = true;
        return Some(ThrowableHit {
            eid,
            age,
            kind,
            owner_eid,
            old_pos: start,
            hit_pos: [start[0] + v[0] * t, start[1] + v[1] * t, start[2] + v[2] * t],
            hit_player,
            hit_mob,
            hit_block,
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

/// Clips a projectile motion segment `(from -> to)` against the dimension's world border,
/// matching Vanilla `WorldBorder.isWithinBounds` for Ender Pearls and projectiles.
#[inline]
pub fn clip_projectile_to_border(from: [f64; 3], to: [f64; 3], border: (f64, f64, f64, f64)) -> Option<[f64; 3]> {
    rine_world::border::BorderBounds::from_tuple(border).clip_projectile_segment(from, to)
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
    _is_water: impl Fn(u16) -> bool,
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
        SpecialProjKind::FireworkRocket { lifetime, shot_at_angle, attached_player, attached_eid, explosions } => {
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
            if let Some(aeid) = *attached_eid {
                if aeid > 0 {
                    if let Some(mpos) = target_pos_lookup(None, Some(aeid)) {
                        *pos = mpos;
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
                    return SpecialProjOut::None;
                }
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
        SpecialProjKind::FishingBobber(_) => SpecialProjOut::None,
    }
}

/// Owner snapshot for `FishingHook.shouldStopFishing`.
#[derive(Clone, Copy, Debug)]
pub struct FishingOwner {
    pub can_interact: bool,
    pub holding_rod: bool,
    pub pos: [f64; 3],
}

#[inline]
fn next_rng_u64(state: &mut u64) -> u64 {
    let mut z = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    *state = z;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[inline]
fn next_rng_f32(state: &mut u64) -> f32 {
    ((next_rng_u64(state) >> 40) as f32) / ((1u32 << 24) as f32)
}

#[inline]
fn next_rng_int(state: &mut u64, bound: i32) -> i32 {
    if bound <= 0 {
        return 0;
    }
    ((next_rng_u64(state) >> 32) % (bound as u64)) as i32
}

#[inline]
fn next_rng_int_range(state: &mut u64, min: i32, max: i32) -> i32 {
    if min >= max {
        min
    } else {
        min + next_rng_int(state, max - min + 1)
    }
}

#[inline]
fn next_rng_triangle_f64(state: &mut u64, mean: f64, dev: f64) -> f64 {
    let a = ((next_rng_u64(state) >> 11) as f64) / ((1u64 << 53) as f64);
    let b = ((next_rng_u64(state) >> 11) as f64) / ((1u64 << 53) as f64);
    mean + dev * (a - b)
}

/// Precomputed per-block-state lookup for `FishingHook.getOpenWaterTypeForBlock` & `Blocks.WATER`.
/// Bits `0..=1`: `0` = Invalid, `1` = AboveWater (air / lily_pad), `2` = InsideWater (water source, no collision).
/// Bit `2` (`0x04`): plain `minecraft:water` block (used by `catchingFish` particle water check).
fn fishing_block_lut() -> &'static [u8] {
    static LUT: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let mut out = vec![0u8; b.states.len()];
        for (idx, dst) in out.iter_mut().enumerate() {
            let st = idx as u16;
            let info = b.block_of(st);
            let name = info.name.as_str();
            let ow = if b.is_air(st) || name == "minecraft:lily_pad" {
                1
            } else if b.has(st, rine_data::blocks::flag::WATER)
                && b.has(st, rine_data::blocks::flag::FLUID_SOURCE)
                && b.state(st).shape == 0
            {
                2
            } else {
                0
            };
            let plain_water = if name == "minecraft:water" { 0x04 } else { 0 };
            *dst = ow | plain_water;
        }
        out
    })
}

/// Vanilla `FishingHook.calculateOpenWater`: checks 5x5 layers from `y - 1` to `y + 2`.
pub fn calculate_open_water(bx: i32, by: i32, bz: i32, mut get_block: impl FnMut(i32, i32, i32) -> u16) -> bool {
    let lut = fishing_block_lut();
    let mut prev = 0u8;
    for dy in -1..=2 {
        let mut layer: Option<u8> = None;
        let mut invalid = false;
        'layer: for dx in -2..=2 {
            for dz in -2..=2 {
                let t = lut.get(get_block(bx + dx, by + dy, bz + dz) as usize).copied().unwrap_or(0) & 0x03;
                match layer {
                    None => layer = Some(t),
                    Some(l) if l != t => {
                        invalid = true;
                        break 'layer;
                    }
                    _ => {}
                }
            }
        }
        let l = if invalid { 0 } else { layer.unwrap_or(0) };
        match l {
            1 => {
                if prev == 0 {
                    return false;
                }
            }
            2 => {
                if prev == 1 {
                    return false;
                }
            }
            _ => return false,
        }
        prev = l;
    }
    true
}

/// Vanilla `FishingHook.resetTimeUntilLured`.
#[inline]
pub fn reset_time_until_lured(bob: &mut FishingBobberState) {
    let mut t = next_rng_int_range(&mut bob.rng_state, 100, 600);
    let ls = bob.lure_speed as i32;
    t -= if ls >= 600 { t - 1 } else { ls };
    bob.time_until_lured = t.max(0) as i16;
}

/// Vanilla `FishingHook.catchingFish`.
fn catching_fish(
    bob: &mut FishingBobberState,
    pos: [f64; 3],
    bx: i32,
    by: i32,
    bz: i32,
    raining_above: bool,
    can_see_sky_above: bool,
    mut get_block: impl FnMut(i32, i32, i32) -> u16,
    out: &mut FishingStepOut,
) {
    let lut = fishing_block_lut();
    let mut speed: i16 = 1;
    if next_rng_f32(&mut bob.rng_state) < 0.25 && raining_above {
        speed += 1;
    }
    if next_rng_f32(&mut bob.rng_state) < 0.5 && !can_see_sky_above {
        speed -= 1;
    }

    if bob.nibble > 0 {
        bob.nibble -= 1;
        if bob.nibble <= 0 {
            bob.time_until_lured = 0;
            bob.time_until_hooked = 0;
            if bob.biting {
                bob.biting = false;
                out.biting_changed = Some(false);
            }
        }
    } else if bob.time_until_hooked > 0 {
        bob.time_until_hooked -= speed;
        if bob.time_until_hooked > 0 {
            let fa = f32::from_bits(bob.fish_angle_bits) + next_rng_triangle_f64(&mut bob.rng_state, 0.0, 9.188) as f32;
            bob.fish_angle_bits = fa.to_bits();
            let rad = (fa as f64).to_radians();
            let (sin, cos) = (rad.sin(), rad.cos());
            let fx = pos[0] + sin * (bob.time_until_hooked as f64) * 0.1;
            let fy = pos[1].floor() + 1.0;
            let fz = pos[2] + cos * (bob.time_until_hooked as f64) * 0.1;
            let st = get_block(fx.floor() as i32, (fy - 1.0).floor() as i32, fz.floor() as i32);
            if (lut.get(st as usize).copied().unwrap_or(0) & 0x04) != 0 {
                if next_rng_f32(&mut bob.rng_state) < 0.15 {
                    out.push_particle(FishingParticle {
                        kind: 0,
                        pos: [fx, fy - 0.1, fz],
                        delta: [sin as f32, 0.1, cos as f32],
                        speed: 0.0,
                        count: 1,
                    });
                }
                let px = (sin * 0.04) as f32;
                let pz = (cos * 0.04) as f32;
                out.push_particle(FishingParticle {
                    kind: 1,
                    pos: [fx, fy, fz],
                    delta: [pz, 0.01, -px],
                    speed: 1.0,
                    count: 0,
                });
                out.push_particle(FishingParticle {
                    kind: 1,
                    pos: [fx, fy, fz],
                    delta: [-pz, 0.01, px],
                    speed: 1.0,
                    count: 0,
                });
            }
        } else {
            let p1 = next_rng_f32(&mut bob.rng_state);
            let p2 = next_rng_f32(&mut bob.rng_state);
            out.splash_sound_pitch = Some(1.0 + (p1 - p2) * 0.4);
            let py = pos[1] + 0.5;
            out.push_particle(FishingParticle {
                kind: 0,
                pos: [pos[0], py, pos[2]],
                delta: [0.25, 0.0, 0.25],
                speed: 0.2,
                count: 6,
            });
            out.push_particle(FishingParticle {
                kind: 1,
                pos: [pos[0], py, pos[2]],
                delta: [0.25, 0.0, 0.25],
                speed: 0.2,
                count: 6,
            });
            bob.nibble = next_rng_int_range(&mut bob.rng_state, 20, 40) as i16;
            if !bob.biting {
                bob.biting = true;
                out.biting_changed = Some(true);
            }
        }
    } else if bob.time_until_lured > 0 {
        bob.time_until_lured -= speed;
        let mut tease = 0.15_f32;
        if bob.time_until_lured < 20 {
            tease += (20 - bob.time_until_lured) as f32 * 0.05;
        } else if bob.time_until_lured < 40 {
            tease += (40 - bob.time_until_lured) as f32 * 0.02;
        } else if bob.time_until_lured < 60 {
            tease += (60 - bob.time_until_lured) as f32 * 0.01;
        }
        if next_rng_f32(&mut bob.rng_state) < tease {
            let ang = (next_rng_f32(&mut bob.rng_state) * 360.0) as f64 * std::f64::consts::PI / 180.0;
            let dist = (25.0 + next_rng_f32(&mut bob.rng_state) * 35.0) as f64;
            let fx = pos[0] + ang.sin() * dist * 0.1;
            let fy = pos[1].floor() + 1.0;
            let fz = pos[2] + ang.cos() * dist * 0.1;
            let st = get_block(fx.floor() as i32, (fy - 1.0).floor() as i32, fz.floor() as i32);
            if (lut.get(st as usize).copied().unwrap_or(0) & 0x04) != 0 {
                let cnt = 2 + next_rng_int(&mut bob.rng_state, 2);
                out.push_particle(FishingParticle {
                    kind: 2,
                    pos: [fx, fy, fz],
                    delta: [0.1, 0.0, 0.1],
                    speed: 0.0,
                    count: cnt,
                });
            }
        }
        if bob.time_until_lured <= 0 {
            bob.fish_angle_bits = (next_rng_f32(&mut bob.rng_state) * 360.0).to_bits();
            bob.time_until_hooked = next_rng_int_range(&mut bob.rng_state, 20, 80) as i16;
        }
    } else {
        let _ = (bx, by, bz);
        reset_time_until_lured(bob);
    }
}

/// Zero-cost world access trait for `step_fishing_bobber`.
pub trait FishingWorld {
    fn get_block(&mut self, x: i32, y: i32, z: i32) -> u16;
    fn water_height_at(&mut self, x: i32, y: i32, z: i32) -> f32;
    fn rain_and_sky_above(&mut self, x: i32, y: i32, z: i32) -> (bool, bool);
    fn move_bobber(&mut self, pos: &mut [f64; 3], vel: &mut [f64; 3], on_ground: &mut bool) -> bool;
}

/// Advances one tick of `FishingHook.tick` (`net.minecraft.world.entity.projectile.FishingHook`).
#[allow(clippy::too_many_arguments)]
pub fn step_fishing_bobber<W: FishingWorld>(
    age: i32,
    sync_seed: u64,
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    rot: &mut [f32; 2],
    on_ground: &mut bool,
    removed: &mut bool,
    owner_eid: i32,
    bob: &mut FishingBobberState,
    owner: Option<FishingOwner>,
    world: &mut W,
    raycast_entity: impl Fn([f64; 3], [f64; 3], f64, i32) -> Option<(i32, f64)>,
    lookup_hooked: impl Fn(i32) -> Option<([f64; 3], f64)>,
) -> FishingStepOut {
    let mut out = FishingStepOut::default();

    let Some(own) = owner else {
        *removed = true;
        return out;
    };
    let dx = own.pos[0] - pos[0];
    let dy = own.pos[1] - pos[1];
    let dz = own.pos[2] - pos[2];
    if !own.can_interact || !own.holding_rod || (dx * dx + dy * dy + dz * dz) > 1024.0 {
        *removed = true;
        out.clear_owner_bobber = true;
        return out;
    }

    if *on_ground {
        bob.life = bob.life.saturating_add(1);
        if bob.life >= 1200 {
            *removed = true;
            out.clear_owner_bobber = true;
            return out;
        }
    } else {
        bob.life = 0;
    }

    let (bx, by, bz) = (pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
    let liquid_height = world.water_height_at(bx, by, bz);
    let is_in_water = liquid_height > 0.0;

    match bob.state {
        FishHookState::Flying => {
            if bob.hooked_eid != 0 {
                *vel = [0.0; 3];
                bob.state = FishHookState::HookedInEntity;
                return out;
            }
            if is_in_water {
                vel[0] *= 0.3;
                vel[1] *= 0.2;
                vel[2] *= 0.3;
                bob.state = FishHookState::Bobbing;
                return out;
            }
            let block_hit = raycast_block_hit(*pos, *vel, |x, y, z| world.get_block(x, y, z));
            let max_t = block_hit.map_or(1.0, |(t, _, _)| t);
            let skip_eid = if age < 5 { owner_eid } else { 0 };
            if let Some((hit_eid, _)) = raycast_entity(*pos, *vel, max_t, skip_eid) {
                bob.hooked_eid = hit_eid;
                out.hooked_eid_changed = Some(hit_eid);
            } else if let Some((bt, _, _)) = block_hit {
                vel[0] *= bt;
                vel[1] *= bt;
                vel[2] *= bt;
            }
        }
        FishHookState::HookedInEntity => {
            if bob.hooked_eid != 0 {
                if let Some((tpos, th)) = lookup_hooked(bob.hooked_eid) {
                    *pos = [tpos[0], tpos[1] + th * 0.8, tpos[2]];
                } else {
                    bob.hooked_eid = 0;
                    bob.state = FishHookState::Flying;
                    out.hooked_eid_changed = Some(0);
                }
            } else {
                bob.state = FishHookState::Flying;
            }
            return out;
        }
        FishHookState::Bobbing => {
            let mut force = pos[1] + vel[1] - (by as f64) - (liquid_height as f64);
            if force.abs() < 0.01 {
                force += if force > 0.0 { 0.1 } else if force < 0.0 { -0.1 } else { 0.0 };
            }
            let rf = next_rng_f32(&mut bob.rng_state) as f64;
            vel[0] *= 0.9;
            vel[1] -= force * rf * 0.2;
            vel[2] *= 0.9;

            if bob.nibble <= 0 && bob.time_until_hooked <= 0 {
                bob.open_water = true;
            } else {
                bob.open_water = bob.open_water
                    && bob.out_of_water_time < 10
                    && calculate_open_water(bx, by, bz, |x, y, z| world.get_block(x, y, z));
            }

            if is_in_water {
                bob.out_of_water_time = bob.out_of_water_time.saturating_sub(1);
                if bob.biting {
                    let s1 = rand01(sync_seed);
                    let s2 = rand01(sync_seed ^ 0x9E37_79B9_7F4A_7C15);
                    vel[1] += -0.1 * s1 * s2;
                }
                let (raining_above, sky_above) = world.rain_and_sky_above(bx, by + 1, bz);
                catching_fish(bob, *pos, bx, by, bz, raining_above, sky_above, |x, y, z| world.get_block(x, y, z), &mut out);
            } else {
                bob.out_of_water_time = (bob.out_of_water_time + 1).min(10);
            }
        }
    }

    if !is_in_water && !*on_ground && bob.hooked_eid == 0 {
        vel[1] -= 0.03;
    }

    let h_collided = world.move_bobber(pos, vel, on_ground);
    let horiz = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
    rot[0] = vel[0].atan2(vel[2]).to_degrees() as f32;
    rot[1] = vel[1].atan2(horiz).to_degrees() as f32;
    if bob.state == FishHookState::Flying && (*on_ground || h_collided) {
        *vel = [0.0; 3];
    }
    vel[0] *= 0.92;
    vel[1] *= 0.92;
    vel[2] *= 0.92;
    if pos[1] < (rine_world::MIN_Y - 64) as f64 {
        *removed = true;
        out.clear_owner_bobber = true;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bow_and_trident_enchantment_formulas_match_vanilla() {
        assert_eq!(arrow_damage_cause(ArrowKind::Normal), "arrow");
        assert_eq!(arrow_damage_cause(ArrowKind::Trident), "trident");

        // Power V: 2.0 + 0.5*5 + 0.5 = 5.0 base damage
        assert!((power_base_damage(0) - 2.0).abs() < 1e-6);
        assert!((power_base_damage(1) - 3.0).abs() < 1e-6);
        assert!((power_base_damage(5) - 5.0).abs() < 1e-6);

        // Punch II: 0.6 * 2 = 1.2 horiz, 0.1 Y; scaled by (1 - kb_res)
        let pv = punch_velocity([3.0, 0.0, 0.0], 2, 0.0).unwrap();
        assert!((pv[0] - 1.2).abs() < 1e-6 && (pv[1] - 0.1).abs() < 1e-6);
        let pv_half = punch_velocity([3.0, 0.0, 0.0], 2, 0.5).unwrap();
        assert!((pv_half[0] - 0.6).abs() < 1e-6);

        // Impaling V: +12.5 against aquatic (`VULN_IMPALING`), 0 against others
        assert!((impaling_bonus(5, crate::combat_data::VULN_IMPALING) - 12.5).abs() < 1e-6);
        assert_eq!(impaling_bonus(5, 0), 0.0);

        // Channeling matches all 8 `#minecraft:lightning_rods` copper variants
        rine_data::init();
        let b = &rine_data::get().blocks;
        for rod in [
            "minecraft:lightning_rod",
            "minecraft:exposed_lightning_rod",
            "minecraft:weathered_lightning_rod",
            "minecraft:oxidized_lightning_rod",
            "minecraft:waxed_lightning_rod",
            "minecraft:waxed_exposed_lightning_rod",
            "minecraft:waxed_weathered_lightning_rod",
            "minecraft:waxed_oxidized_lightning_rod",
        ] {
            let bid = b.block(rod).unwrap().id as u16;
            assert!(is_lightning_rod_block(bid), "{rod} must match #minecraft:lightning_rods");
        }
        let stone = b.block("minecraft:stone").unwrap().id as u16;
        assert!(!is_lightning_rod_block(stone));
    }

    #[test]
    fn piercing_arrow_passes_through_multiple_mobs_then_stops() {
        rine_data::init();
        let eid = 900_001;
        register_arrow_meta(eid, ArrowMeta { piercing: 2, ..Default::default() });
        assert_eq!(arrow_pierce_level(eid), 2);
        assert_eq!(arrow_pierce_level(999_999), 0);
        let mut pos = [0.0, 64.0, 0.0];
        let mut vel = [2.0, 0.0, 0.0];
        let mut rot = [0.0; 2];
        let mut removed = false;
        let mut in_ground = false;
        let mut in_ground_time = 0u16;
        let mut crit = false;

        // Piercing II hits up to 3 mobs (indices 10, 11, 12); stays alive after first 2, removed on 3rd
        for (step, mob_idx) in [(0, 10usize), (1, 11usize), (2, 12usize)] {
            let out = step_arrow(
                eid, 10, true, &mut pos, &mut vel, &mut rot, &mut removed,
                1, ArrowKind::Normal, 2.0, &mut in_ground, &mut in_ground_time, &mut crit, step,
                |_, _, _| 0, |_| false, |_, _, _, _| None,
                |_, _, _, _| Some((mob_idx, 0.5)),
            );
            assert!(matches!(out, ArrowStepOut::HitMob { ent_idx, .. } if ent_idx == mob_idx));
            if step < 2 {
                assert!(!removed, "piercing II arrow must continue flying after hit {}", step + 1);
            } else {
                assert!(removed, "piercing II arrow must stop on 3rd hit (piercing + 1)");
            }
        }
        prune_arrow_meta(|id| id != eid);
    }

    #[test]
    fn loyalty_trident_returns_and_delivers_item_or_drops_when_owner_dead() {
        rine_data::init();
        let trident_id = rine_data::get().items.by_name("trident").unwrap().id;
        let stack = crate::stack::Stack::new(trident_id, 1);

        // Live owner: after in_ground_time > 4, trident returns to owner eye and yields pickup_item
        let eid = 900_002;
        register_arrow_meta(eid, ArrowMeta { loyalty: 3, trident_item: Some(stack.clone()), ..Default::default() });
        let mut in_ground = true;
        let mut pos = [10.0, 64.0, 0.0];
        let mut vel = [0.0; 3];
        let mut arrived_item = None;
        for t in 5..80 {
            match step_loyalty_trident(eid, &mut in_ground, t, &mut pos, &mut vel, Some([0.0, 65.6, 0.0]), true) {
                LoyaltyStep::Returning { arrived: true, pickup_item, .. } => {
                    arrived_item = pickup_item;
                    break;
                }
                LoyaltyStep::Returning { arrived: false, .. } => assert!(!in_ground),
                _ => {}
            }
        }
        assert_eq!(arrived_item.map(|s| s.item), Some(trident_id), "Loyalty III trident must return to owner");

        // Dead owner: drops item immediately
        let eid2 = 900_003;
        register_arrow_meta(eid2, ArrowMeta { loyalty: 3, dealt_damage: true, trident_item: Some(stack), ..Default::default() });
        let mut ig2 = false;
        let mut p2 = [5.0, 64.0, 0.0];
        let mut v2 = [0.0; 3];
        let drop_step = step_loyalty_trident(eid2, &mut ig2, 0, &mut p2, &mut v2, None, false);
        assert!(matches!(drop_step, LoyaltyStep::DropAndRemove { item: Some(_) }));
    }

    #[test]
    fn friendly_fire_blocks_teammate_arrow_hit() {
        rine_data::init();
        sync_player_teams([(10, 0, 1, false), (20, 1, 1, false)].into_iter());
        assert!(!can_proj_harm_player(10, 1));
        assert!(can_proj_harm_player(10, 0)); // self-hit allowed

        let mut pos = [0.0, 64.0, 0.0];
        let mut vel = [2.0, 0.0, 0.0];
        let mut rot = [0.0; 2];
        let mut removed = false;
        let mut in_ground = false;
        let mut in_ground_time = 0u16;
        let mut crit = false;
        let out = step_arrow(
            900_004, 10, true, &mut pos, &mut vel, &mut rot, &mut removed,
            10, ArrowKind::Normal, 2.0, &mut in_ground, &mut in_ground_time, &mut crit, 1,
            |_, _, _| 0, |_| false, |_, _, _, _| Some((1, 0.5)), |_, _, _, _| None,
        );
        assert!(matches!(out, ArrowStepOut::None), "friendlyFire=false must prevent teammate arrow damage");
        sync_player_teams(std::iter::empty());
    }
}
