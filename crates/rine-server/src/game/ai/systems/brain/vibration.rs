//! Vanilla 26.3 `VibrationSystem` & `DynamicGameEventListener`
//! (`net.minecraft.world.level.gameevent.vibrations.VibrationSystem`).
//!
//! Provides:
//! - Full Vanilla 26.3 `GameEvent` enum and exact frequency table (`1..=15`)
//! - Precomputed O(1) `#minecraft:occludes_vibration_signals` block lookup (wool/carpets)
//! - Exact 6-direction `1e-5` nudged raycast occlusion check (`VibrationSystem.Listener.isOccluded`)
//! - `VibrationSelector` tie-breaking (earliest tick -> closest distance -> highest frequency)
//! - `VibrationData` travel countdown (`floor(dist)`) and delivery callbacks for Warden & Allay
//! - Spatial per-dimension `VibrationDispatcher` with zero per-event heap allocations on hot path

use ahash::AHashMap;
use rine_protocol::BlockPos;
use rine_world::DimensionId;
use std::sync::OnceLock;
use uuid::Uuid;

/// Vanilla 26.3 `GameEvent` registry subset relevant to vibration systems.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum GameEvent {
    Step = 0,
    Swim = 1,
    Flap = 2,
    ProjectileLand = 3,
    HitGround = 4,
    Splash = 5,
    Bounce = 6,
    ItemInteractFinish = 7,
    ProjectileShoot = 8,
    InstrumentPlay = 9,
    EntityAction = 10,
    ElytraGlide = 11,
    Unequip = 12,
    EntityDismount = 13,
    Equip = 14,
    EntityInteract = 15,
    Shear = 16,
    EntityMount = 17,
    EntityDamage = 18,
    Drink = 19,
    Eat = 20,
    ContainerClose = 21,
    BlockClose = 22,
    BlockDeactivate = 23,
    BlockDetach = 24,
    ContainerOpen = 25,
    BlockOpen = 26,
    BlockActivate = 27,
    BlockAttach = 28,
    PrimeFuse = 29,
    NoteBlockPlay = 30,
    BlockChange = 31,
    BlockDestroy = 32,
    FluidPickup = 33,
    BlockPlace = 34,
    FluidPlace = 35,
    EntityPlace = 36,
    LightningStrike = 37,
    Teleport = 38,
    EntityDie = 39,
    Explode = 40,
    SculkSensorTendrilsClicking = 41,
    Shriek = 42,
    Resonate1 = 43,
    Resonate2 = 44,
    Resonate3 = 45,
    Resonate4 = 46,
    Resonate5 = 47,
    Resonate6 = 48,
    Resonate7 = 49,
    Resonate8 = 50,
    Resonate9 = 51,
    Resonate10 = 52,
    Resonate11 = 53,
    Resonate12 = 54,
    Resonate13 = 55,
    Resonate14 = 56,
    Resonate15 = 57,
}

impl GameEvent {
    /// Exact Vanilla 26.3 `VibrationSystem.VIBRATION_FREQUENCY_FOR_EVENT` (`0` = non-vibrating).
    #[inline]
    pub const fn frequency(self) -> u8 {
        match self {
            Self::Step | Self::Swim | Self::Flap | Self::Resonate1 => 1,
            Self::ProjectileLand | Self::HitGround | Self::Splash | Self::Bounce | Self::Resonate2 => 2,
            Self::ItemInteractFinish | Self::ProjectileShoot | Self::InstrumentPlay | Self::Resonate3 => 3,
            Self::EntityAction | Self::ElytraGlide | Self::Unequip | Self::Resonate4 => 4,
            Self::EntityDismount | Self::Equip | Self::Resonate5 => 5,
            Self::EntityInteract | Self::Shear | Self::EntityMount | Self::Resonate6 => 6,
            Self::EntityDamage | Self::Resonate7 => 7,
            Self::Drink | Self::Eat | Self::Resonate8 => 8,
            Self::ContainerClose | Self::BlockClose | Self::BlockDeactivate | Self::BlockDetach | Self::Resonate9 => 9,
            Self::ContainerOpen
            | Self::BlockOpen
            | Self::BlockActivate
            | Self::BlockAttach
            | Self::PrimeFuse
            | Self::NoteBlockPlay
            | Self::Resonate10 => 10,
            Self::BlockChange | Self::Resonate11 => 11,
            Self::BlockDestroy | Self::FluidPickup | Self::Resonate12 => 12,
            Self::BlockPlace | Self::FluidPlace | Self::Resonate13 => 13,
            Self::EntityPlace | Self::LightningStrike | Self::Teleport | Self::Resonate14 => 14,
            Self::EntityDie | Self::Explode | Self::Resonate15 => 15,
            Self::SculkSensorTendrilsClicking | Self::Shriek => 0,
        }
    }

    /// True if this event belongs to `#minecraft:warden_can_listen`.
    #[inline]
    pub const fn warden_can_listen(self) -> bool {
        self.frequency() > 0 && !matches!(self, Self::SculkSensorTendrilsClicking | Self::Shriek)
    }

    /// True if this event belongs to `#minecraft:allay_can_listen` (`note_block_play`).
    #[inline]
    pub const fn allay_can_listen(self) -> bool {
        matches!(self, Self::NoteBlockPlay)
    }

    /// True if this event is dampened when emitted on/by wool (`#minecraft:dampenable_vibrations`).
    #[inline]
    pub const fn is_dampenable(self) -> bool {
        matches!(self, Self::Step | Self::HitGround | Self::ProjectileLand)
    }
}

/// Vanilla `VibrationSystem.getRedstoneStrengthForDistance`.
#[inline]
pub fn redstone_strength_for_distance(distance: f32, listener_radius: i32) -> i32 {
    if listener_radius <= 0 {
        return 1;
    }
    let scale = 15.0 / (listener_radius as f64);
    (15 - (scale * distance as f64).floor() as i32).max(1)
}

/// Precomputed block-state lookup table for `#minecraft:occludes_vibration_signals`
/// and `#minecraft:dampens_vibrations`.
struct OcclusionLut {
    occludes: Vec<bool>,
}

static OCCLUSION_LUT: OnceLock<OcclusionLut> = OnceLock::new();

fn occlusion_lut() -> &'static OcclusionLut {
    OCCLUSION_LUT.get_or_init(|| {
        let d = rine_data::get();
        let blocks = &d.blocks;
        let mut block_flags = vec![false; blocks.blocks.len()];
        if let Some(names) = d
            .registries
            .tags
            .get("minecraft:block")
            .and_then(|t| t.get("minecraft:occludes_vibration_signals"))
        {
            for name in names {
                if let Some(bi) = blocks.block(name) {
                    if let Some(slot) = block_flags.get_mut(bi.id as usize) {
                        *slot = true;
                    }
                }
            }
        } else {
            // Fallback if tag is absent in minimal test data: wool & carpets.
            for bi in &blocks.blocks {
                if bi.name.ends_with("_wool") || bi.name.ends_with("_carpet") {
                    block_flags[bi.id as usize] = true;
                }
            }
        }
        let occludes = blocks
            .states
            .iter()
            .map(|st| block_flags.get(st.block as usize).copied().unwrap_or(false))
            .collect();
        OcclusionLut { occludes }
    })
}

/// O(1) check whether `state_id` belongs to `#minecraft:occludes_vibration_signals`.
#[inline]
pub fn block_occludes_vibration(state_id: u16) -> bool {
    occlusion_lut().occludes.get(state_id as usize).copied().unwrap_or(false)
}

/// Exact Vanilla 26.3 `VibrationSystem.Listener.isOccluded`:
/// checks all 6 cardinal `1e-5` nudges from voxel center of `origin` to voxel center of `dest`;
/// returns `true` only if ALL 6 rays hit an occluding block.
pub fn is_occluded<F>(mut get_block: F, origin: [f64; 3], dest: [f64; 3]) -> bool
where
    F: FnMut(i32, i32, i32) -> u16,
{
    let fx = origin[0].floor() + 0.5;
    let fy = origin[1].floor() + 0.5;
    let fz = origin[2].floor() + 0.5;
    let tx = dest[0].floor() + 0.5;
    let ty = dest[1].floor() + 0.5;
    let tz = dest[2].floor() + 0.5;

    const DIRS: [[f64; 3]; 6] = [
        [0.0, -1e-5, 0.0],
        [0.0, 1e-5, 0.0],
        [0.0, 0.0, -1e-5],
        [0.0, 0.0, 1e-5],
        [-1e-5, 0.0, 0.0],
        [1e-5, 0.0, 0.0],
    ];

    for d in DIRS {
        if !ray_hits_occluder(&mut get_block, [fx + d[0], fy + d[1], fz + d[2]], [tx, ty, tz]) {
            return false;
        }
    }
    true
}

/// 3D Amanatides-Woo voxel traversal matching `BlockGetter.traverseBlocks`.
fn ray_hits_occluder<F>(get_block: &mut F, from: [f64; 3], to: [f64; 3]) -> bool
where
    F: FnMut(i32, i32, i32) -> u16,
{
    let mut bx = from[0].floor() as i32;
    let mut by = from[1].floor() as i32;
    let mut bz = from[2].floor() as i32;
    let end_x = to[0].floor() as i32;
    let end_y = to[1].floor() as i32;
    let end_z = to[2].floor() as i32;

    if block_occludes_vibration(get_block(bx, by, bz)) {
        return true;
    }
    if bx == end_x && by == end_y && bz == end_z {
        return false;
    }

    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let dz = to[2] - from[2];

    let step_x = if dx > 0.0 { 1 } else if dx < 0.0 { -1 } else { 0 };
    let step_y = if dy > 0.0 { 1 } else if dy < 0.0 { -1 } else { 0 };
    let step_z = if dz > 0.0 { 1 } else if dz < 0.0 { -1 } else { 0 };

    let t_delta_x = if step_x == 0 { f64::INFINITY } else { (1.0 / dx).abs() };
    let t_delta_y = if step_y == 0 { f64::INFINITY } else { (1.0 / dy).abs() };
    let t_delta_z = if step_z == 0 { f64::INFINITY } else { (1.0 / dz).abs() };

    let mut t_max_x = if step_x > 0 {
        ((bx as f64 + 1.0) - from[0]) * t_delta_x
    } else if step_x < 0 {
        (from[0] - bx as f64) * t_delta_x
    } else {
        f64::INFINITY
    };
    let mut t_max_y = if step_y > 0 {
        ((by as f64 + 1.0) - from[1]) * t_delta_y
    } else if step_y < 0 {
        (from[1] - by as f64) * t_delta_y
    } else {
        f64::INFINITY
    };
    let mut t_max_z = if step_z > 0 {
        ((bz as f64 + 1.0) - from[2]) * t_delta_z
    } else if step_z < 0 {
        (from[2] - bz as f64) * t_delta_z
    } else {
        f64::INFINITY
    };

    for _ in 0..200 {
        if t_max_x <= t_max_y && t_max_x <= t_max_z {
            if t_max_x > 1.0 {
                break;
            }
            bx += step_x;
            t_max_x += t_delta_x;
        } else if t_max_y <= t_max_z {
            if t_max_y > 1.0 {
                break;
            }
            by += step_y;
            t_max_y += t_delta_y;
        } else {
            if t_max_z > 1.0 {
                break;
            }
            bz += step_z;
            t_max_z += t_delta_z;
        }
        if block_occludes_vibration(get_block(bx, by, bz)) {
            return true;
        }
        if bx == end_x && by == end_y && bz == end_z {
            break;
        }
    }
    false
}

/// Context carried by an emitted `GameEvent`.
#[derive(Clone, Copy, Debug, Default)]
pub struct GameEventContext {
    pub source_eid: Option<i32>,
    pub source_uuid: Option<Uuid>,
    pub projectile_owner_eid: Option<i32>,
    pub projectile_owner_uuid: Option<Uuid>,
    /// True if the source entity is crouching/dampening steps or standing on wool.
    pub dampened: bool,
}

/// Vanilla `VibrationInfo`: a scheduled vibration travelling towards a listener.
#[derive(Clone, Copy, Debug)]
pub struct VibrationInfo {
    pub event: GameEvent,
    pub distance: f32,
    pub pos: [f64; 3],
    pub source_eid: Option<i32>,
    pub source_uuid: Option<Uuid>,
    pub projectile_owner_eid: Option<i32>,
    pub projectile_owner_uuid: Option<Uuid>,
}

/// Vanilla `VibrationSelector`: chooses the winning candidate vibration in a tick.
#[derive(Clone, Debug, Default)]
pub struct VibrationSelector {
    candidate: Option<(VibrationInfo, i64)>,
}

impl VibrationSelector {
    pub fn add_candidate(&mut self, info: VibrationInfo, game_time: i64) {
        if self.should_replace(&info, game_time) {
            self.candidate = Some((info, game_time));
        }
    }

    fn should_replace(&self, candidate: &VibrationInfo, tick: i64) -> bool {
        let Some((cur, cur_tick)) = self.candidate else {
            return true;
        };
        if tick != cur_tick {
            return false;
        }
        if candidate.distance < cur.distance {
            return true;
        }
        if candidate.distance > cur.distance {
            return false;
        }
        candidate.event.frequency() > cur.event.frequency()
    }

    pub fn chosen_candidate(&self, game_time: i64) -> Option<VibrationInfo> {
        let (info, tick) = self.candidate?;
        (tick < game_time).then_some(info)
    }

    #[inline]
    pub fn start_over(&mut self) {
        self.candidate = None;
    }
}

/// Listener profile matching Vanilla `VibrationSystem.User` implementations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VibrationListenerKind {
    Warden,
    Allay,
    SculkSensor,
    CalibratedSculkSensor { target_freq: u8 },
}

impl VibrationListenerKind {
    /// Vanilla `User.getListenerRadius`.
    #[inline]
    pub const fn radius(self) -> i32 {
        match self {
            Self::Warden | Self::Allay | Self::CalibratedSculkSensor { .. } => 16,
            Self::SculkSensor => 8,
        }
    }

    /// Vanilla `User.isValidVibration`.
    #[inline]
    pub const fn accepts_event(self, event: GameEvent, ctx: &GameEventContext) -> bool {
        if ctx.dampened && event.is_dampenable() {
            return false;
        }
        match self {
            Self::Warden => event.warden_can_listen(),
            Self::Allay => event.allay_can_listen(),
            Self::SculkSensor => event.frequency() > 0,
            Self::CalibratedSculkSensor { target_freq } => {
                let f = event.frequency();
                f > 0 && (target_freq == 0 || f == target_freq)
            }
        }
    }
}

/// Vanilla `VibrationSystem.Data` for a single listener (entity or block).
#[derive(Clone, Debug)]
pub struct VibrationData {
    kind: VibrationListenerKind,
    current: Option<VibrationInfo>,
    travel_ticks: i32,
    selector: VibrationSelector,
}

impl VibrationData {
    #[inline]
    pub fn new(kind: VibrationListenerKind) -> Self {
        Self {
            kind,
            current: None,
            travel_ticks: 0,
            selector: VibrationSelector::default(),
        }
    }

    #[inline]
    pub const fn kind(&self) -> VibrationListenerKind {
        self.kind
    }

    #[inline]
    pub const fn current(&self) -> Option<&VibrationInfo> {
        self.current.as_ref()
    }

    #[inline]
    pub const fn travel_ticks(&self) -> i32 {
        self.travel_ticks
    }

    /// Handles an incoming `GameEvent` (`VibrationSystem.Listener.handleGameEvent`).
    pub fn handle_event<F>(
        &mut self,
        game_time: i64,
        listener_pos: [f64; 3],
        event: GameEvent,
        ctx: GameEventContext,
        source_pos: [f64; 3],
        get_block: F,
    ) -> bool
    where
        F: FnMut(i32, i32, i32) -> u16,
    {
        if self.current.is_some() {
            return false;
        }
        if !self.kind.accepts_event(event, &ctx) {
            return false;
        }
        let dx = source_pos[0] - listener_pos[0];
        let dy = source_pos[1] - listener_pos[1];
        let dz = source_pos[2] - listener_pos[2];
        let dist_sq = dx * dx + dy * dy + dz * dz;
        let r = self.kind.radius() as f64;
        if dist_sq > r * r {
            return false;
        }
        if is_occluded(get_block, source_pos, listener_pos) {
            return false;
        }
        let dist = dist_sq.sqrt() as f32;
        self.selector.add_candidate(
            VibrationInfo {
                event,
                distance: dist,
                pos: source_pos,
                source_eid: ctx.source_eid,
                source_uuid: ctx.source_uuid,
                projectile_owner_eid: ctx.projectile_owner_eid,
                projectile_owner_uuid: ctx.projectile_owner_uuid,
            },
            game_time,
        );
        true
    }

    /// Advances the vibration timer by 1 tick (`VibrationSystem.Ticker.tick`).
    /// Returns `Some(info)` on the exact tick the vibration arrives at the listener.
    pub fn tick(&mut self, game_time: i64) -> Option<VibrationInfo> {
        if self.current.is_none() {
            if let Some(chosen) = self.selector.chosen_candidate(game_time) {
                self.travel_ticks = (chosen.distance.floor() as i32).max(1);
                self.current = Some(chosen);
                self.selector.start_over();
            }
        }
        if self.current.is_some() {
            self.travel_ticks = (self.travel_ticks - 1).max(0);
            if self.travel_ticks <= 0 {
                return self.current.take();
            }
        }
        None
    }
}

/// Delivered vibration event emitted by `VibrationDispatcher::tick_all`.
#[derive(Clone, Copy, Debug)]
pub struct DeliveredVibration {
    pub listener_eid: i32,
    pub kind: VibrationListenerKind,
    pub dim: DimensionId,
    pub info: VibrationInfo,
    pub block_pos: BlockPos,
}

struct RegisteredListener {
    eid: i32,
    dim: DimensionId,
    pos: [f64; 3],
    data: VibrationData,
}

/// Per-world registry of dynamic entity vibration listeners (`Warden`, `Allay`).
/// Indexed by chunk section `(dim, cx, cz)` so emitting a game event only inspects
/// listeners within `+-1` chunk (`16`-block radius) without scanning all entities.
#[derive(Default)]
pub struct VibrationDispatcher {
    listeners: AHashMap<i32, RegisteredListener>,
    by_chunk: AHashMap<(DimensionId, i32, i32), Vec<i32>>,
}

impl VibrationDispatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers or updates the position of an entity listener (e.g., Warden or Allay).
    pub fn upsert_entity(&mut self, eid: i32, dim: DimensionId, pos: [f64; 3], kind: VibrationListenerKind) {
        let new_cx = (pos[0].floor() as i32) >> 4;
        let new_cz = (pos[2].floor() as i32) >> 4;
        if let Some(existing) = self.listeners.get_mut(&eid) {
            let old_cx = (existing.pos[0].floor() as i32) >> 4;
            let old_cz = (existing.pos[2].floor() as i32) >> 4;
            let old_dim = existing.dim;
            existing.pos = pos;
            existing.dim = dim;
            if old_dim != dim || old_cx != new_cx || old_cz != new_cz {
                if let Some(bucket) = self.by_chunk.get_mut(&(old_dim, old_cx, old_cz)) {
                    bucket.retain(|&id| id != eid);
                    if bucket.is_empty() {
                        self.by_chunk.remove(&(old_dim, old_cx, old_cz));
                    }
                }
                self.by_chunk.entry((dim, new_cx, new_cz)).or_default().push(eid);
            }
            return;
        }
        self.listeners.insert(
            eid,
            RegisteredListener {
                eid,
                dim,
                pos,
                data: VibrationData::new(kind),
            },
        );
        self.by_chunk.entry((dim, new_cx, new_cz)).or_default().push(eid);
    }

    pub fn remove_entity(&mut self, eid: i32) {
        if let Some(old) = self.listeners.remove(&eid) {
            let cx = (old.pos[0].floor() as i32) >> 4;
            let cz = (old.pos[2].floor() as i32) >> 4;
            if let Some(bucket) = self.by_chunk.get_mut(&(old.dim, cx, cz)) {
                bucket.retain(|&id| id != eid);
                if bucket.is_empty() {
                    self.by_chunk.remove(&(old.dim, cx, cz));
                }
            }
        }
    }

    #[inline]
    pub fn listener_count(&self) -> usize {
        self.listeners.len()
    }

    /// Emits a `GameEvent` at `source_pos` in `dim`, notifying all nearby listeners.
    /// Returns the number of listeners that accepted the candidate vibration.
    pub fn emit_event<F>(
        &mut self,
        game_time: i64,
        dim: DimensionId,
        source_pos: [f64; 3],
        event: GameEvent,
        ctx: GameEventContext,
        mut get_block: F,
    ) -> usize
    where
        F: FnMut(i32, i32, i32) -> u16,
    {
        if self.listeners.is_empty() || event.frequency() == 0 {
            return 0;
        }
        let scx = (source_pos[0].floor() as i32) >> 4;
        let scz = (source_pos[2].floor() as i32) >> 4;
        let mut accepted = 0usize;
        for dcx in -1..=1 {
            for dcz in -1..=1 {
                let Some(eids) = self.by_chunk.get(&(dim, scx + dcx, scz + dcz)) else {
                    continue;
                };
                for &eid in eids {
                    if ctx.source_eid == Some(eid) {
                        continue;
                    }
                    if let Some(listener) = self.listeners.get_mut(&eid) {
                        if listener.data.handle_event(game_time, listener.pos, event, ctx, source_pos, &mut get_block) {
                            accepted += 1;
                        }
                    }
                }
            }
        }
        accepted
    }

    /// Advances all active listeners by 1 tick and appends arrived vibrations to `out`.
    pub fn tick_all(&mut self, game_time: i64, out: &mut Vec<DeliveredVibration>) {
        for listener in self.listeners.values_mut() {
            if let Some(info) = listener.data.tick(game_time) {
                out.push(DeliveredVibration {
                    listener_eid: listener.eid,
                    kind: listener.data.kind(),
                    dim: listener.dim,
                    info,
                    block_pos: BlockPos::new(
                        info.pos[0].floor() as i32,
                        info.pos[1].floor() as i32,
                        info.pos[2].floor() as i32,
                    ),
                });
            }
        }
    }
}
