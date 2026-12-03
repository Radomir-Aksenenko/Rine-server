//! Vanilla 26.3 chunk ticket & distance level system (`TicketType`, `Ticket`,
//! `FullChunkStatus`, `ChunkLevel`, `TicketStorage`, `DistanceManager`).
//!
//! Computes per-chunk loading and simulation levels via Chebyshev propagation
//! (step `+1` per chunk ring up to `MAX_LEVEL = 44`), using reusable scratch
//! buffers so steady-state ticks allocate zero heap memory.

use crate::chunk::ChunkPos;
use ahash::{AHashMap, AHashSet};

/// Vanilla 26.3 `TicketStorage` persisted entry (`dimensions/minecraft/<dim>/data/minecraft/chunk_tickets.dat`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkTicketMeta {
    pub ticket_type: String,
    pub chunk_x: i32,
    pub chunk_z: i32,
    pub level: i32,
    pub ticks_left: i64,
}

/// Vanilla 26.3 `FullChunkStatus` (`net.minecraft.server.level.FullChunkStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum FullChunkStatus {
    Inaccessible = 0,
    Full = 1,
    BlockTicking = 2,
    EntityTicking = 3,
}

impl FullChunkStatus {
    #[inline]
    pub const fn is_or_after(self, step: Self) -> bool {
        (self as u8) >= (step as u8)
    }
}

/// Vanilla 26.3 `ChunkLevel` constants and helpers (`net.minecraft.server.level.ChunkLevel`).
pub struct ChunkLevel;

impl ChunkLevel {
    pub const FULL_CHUNK_LEVEL: i32 = 33;
    pub const BLOCK_TICKING_LEVEL: i32 = 32;
    pub const ENTITY_TICKING_LEVEL: i32 = 31;
    pub const FORCED_TICKET_LEVEL: i32 = 31;
    /// `ChunkPyramid.GENERATION_PYRAMID.getStepTo(FULL).accumulatedDependencies().getRadius()` = 11.
    pub const RADIUS_AROUND_FULL_CHUNK: i32 = 11;
    pub const MAX_LEVEL: i32 = Self::FULL_CHUNK_LEVEL + Self::RADIUS_AROUND_FULL_CHUNK; // 44
    pub const UNLOADED_LEVEL: i32 = Self::MAX_LEVEL + 1; // 45

    #[inline]
    pub const fn full_status(level: i32) -> FullChunkStatus {
        if level <= Self::ENTITY_TICKING_LEVEL {
            FullChunkStatus::EntityTicking
        } else if level <= Self::BLOCK_TICKING_LEVEL {
            FullChunkStatus::BlockTicking
        } else if level <= Self::FULL_CHUNK_LEVEL {
            FullChunkStatus::Full
        } else {
            FullChunkStatus::Inaccessible
        }
    }

    #[inline]
    pub const fn by_status(status: FullChunkStatus) -> i32 {
        match status {
            FullChunkStatus::Inaccessible => Self::MAX_LEVEL,
            FullChunkStatus::Full => Self::FULL_CHUNK_LEVEL,
            FullChunkStatus::BlockTicking => Self::BLOCK_TICKING_LEVEL,
            FullChunkStatus::EntityTicking => Self::ENTITY_TICKING_LEVEL,
        }
    }

    #[inline]
    pub const fn is_entity_ticking(level: i32) -> bool {
        level <= Self::ENTITY_TICKING_LEVEL
    }

    #[inline]
    pub const fn is_block_ticking(level: i32) -> bool {
        level <= Self::BLOCK_TICKING_LEVEL
    }

    #[inline]
    pub const fn is_loaded(level: i32) -> bool {
        level <= Self::MAX_LEVEL
    }
}

/// Vanilla 26.3 `TicketType` flags (`TicketType.java`).
pub const FLAG_PERSIST: u8 = 1;
pub const FLAG_LOADING: u8 = 2;
pub const FLAG_SIMULATION: u8 = 4;
pub const FLAG_KEEP_DIMENSION_ACTIVE: u8 = 8;
pub const FLAG_CAN_EXPIRE_IF_UNLOADED: u8 = 16;

/// Vanilla 26.3 `TicketType` registry entries (`net.minecraft.server.level.TicketType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum TicketType {
    PlayerSpawn = 0,
    SpawnSearch = 1,
    Dragon = 2,
    PlayerLoading = 3,
    PlayerSimulation = 4,
    Forced = 5,
    Portal = 6,
    EnderPearl = 7,
    Start = 8,
    Unknown = 9,
}

impl TicketType {
    /// Registry name (`minecraft:forced`, `minecraft:portal`, etc.).
    #[inline]
    pub const fn id(self) -> &'static str {
        match self {
            Self::PlayerSpawn => "minecraft:player_spawn",
            Self::SpawnSearch => "minecraft:spawn_search",
            Self::Dragon => "minecraft:dragon",
            Self::PlayerLoading => "minecraft:player_loading",
            Self::PlayerSimulation => "minecraft:player_simulation",
            Self::Forced => "minecraft:forced",
            Self::Portal => "minecraft:portal",
            Self::EnderPearl => "minecraft:ender_pearl",
            Self::Start => "minecraft:start",
            Self::Unknown => "minecraft:unknown",
        }
    }

    pub fn from_id(name: &str) -> Option<Self> {
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        Some(match short {
            "player_spawn" => Self::PlayerSpawn,
            "spawn_search" => Self::SpawnSearch,
            "dragon" => Self::Dragon,
            "player_loading" | "player" => Self::PlayerLoading,
            "player_simulation" => Self::PlayerSimulation,
            "forced" => Self::Forced,
            "portal" => Self::Portal,
            "ender_pearl" => Self::EnderPearl,
            "start" => Self::Start,
            "unknown" => Self::Unknown,
            _ => return None,
        })
    }

    /// Default timeout in ticks (`0` = `NO_TIMEOUT`).
    #[inline]
    pub const fn timeout(self) -> i64 {
        match self {
            Self::PlayerSpawn => 20,
            Self::SpawnSearch | Self::Unknown => 1,
            Self::Portal => 300,
            Self::EnderPearl => 40,
            Self::Dragon | Self::PlayerLoading | Self::PlayerSimulation | Self::Forced | Self::Start => 0,
        }
    }

    #[inline]
    pub const fn flags(self) -> u8 {
        match self {
            Self::PlayerSpawn | Self::SpawnSearch | Self::PlayerLoading => FLAG_LOADING,
            Self::Dragon | Self::Start => FLAG_LOADING | FLAG_SIMULATION,
            Self::PlayerSimulation => FLAG_SIMULATION | FLAG_KEEP_DIMENSION_ACTIVE,
            Self::Forced | Self::Portal => FLAG_PERSIST | FLAG_LOADING | FLAG_SIMULATION | FLAG_KEEP_DIMENSION_ACTIVE,
            Self::EnderPearl => FLAG_LOADING | FLAG_SIMULATION | FLAG_KEEP_DIMENSION_ACTIVE,
            Self::Unknown => FLAG_CAN_EXPIRE_IF_UNLOADED | FLAG_LOADING,
        }
    }

    #[inline]
    pub const fn has_timeout(self) -> bool {
        self.timeout() != 0
    }

    #[inline]
    pub const fn persist(self) -> bool {
        (self.flags() & FLAG_PERSIST) != 0
    }

    #[inline]
    pub const fn does_load(self) -> bool {
        (self.flags() & FLAG_LOADING) != 0
    }

    #[inline]
    pub const fn does_simulate(self) -> bool {
        (self.flags() & FLAG_SIMULATION) != 0
    }

    #[inline]
    pub const fn should_keep_dimension_active(self) -> bool {
        (self.flags() & FLAG_KEEP_DIMENSION_ACTIVE) != 0
    }

    #[inline]
    pub const fn can_expire_if_unloaded(self) -> bool {
        (self.flags() & FLAG_CAN_EXPIRE_IF_UNLOADED) != 0
    }
}

/// Vanilla `Ticket` (`type`, `level`, `ticks_left`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticket {
    pub kind: TicketType,
    pub level: i32,
    pub ticks_left: i64,
}

impl Ticket {
    #[inline]
    pub const fn new(kind: TicketType, level: i32) -> Self {
        Self { kind, level, ticks_left: kind.timeout() }
    }

    #[inline]
    pub const fn with_ticks_left(kind: TicketType, level: i32, ticks_left: i64) -> Self {
        Self { kind, level, ticks_left }
    }

    #[inline]
    pub fn reset_ticks_left(&mut self) {
        self.ticks_left = self.kind.timeout();
    }

    #[inline]
    pub fn decrease_ticks_left(&mut self) {
        if self.kind.has_timeout() {
            self.ticks_left -= 1;
        }
    }

    #[inline]
    pub const fn is_timed_out(&self) -> bool {
        self.kind.has_timeout() && self.ticks_left < 0
    }
}

/// Per-dimension `TicketStorage` + `DistanceManager` chunk level propagator.
///
/// Loading levels determine whether a chunk stays loaded (`<= FULL_CHUNK_LEVEL = 33`),
/// while simulation levels govern `BLOCK_TICKING (32)` and `ENTITY_TICKING (31)`.
#[derive(Debug, Default)]
pub struct DistanceManager {
    tickets: AHashMap<ChunkPos, Vec<Ticket>>,
    loading_levels: AHashMap<ChunkPos, i32>,
    simulation_levels: AHashMap<ChunkPos, i32>,
    forced: AHashSet<ChunkPos>,
    player_anchors: Vec<(ChunkPos, i32)>,
    last_sim_distance: i32,
    dirty: bool,
    ever_had_tickets: bool,
    revision: u64,
    /// Reusable bucket queue for O(N) Dial's-algorithm Chebyshev propagation (levels 0..=MAX_LEVEL).
    buckets: Vec<Vec<ChunkPos>>,
}

impl DistanceManager {
    pub fn new() -> Self {
        Self {
            tickets: AHashMap::new(),
            loading_levels: AHashMap::new(),
            simulation_levels: AHashMap::new(),
            forced: AHashSet::new(),
            player_anchors: Vec::new(),
            last_sim_distance: 0,
            dirty: false,
            ever_had_tickets: false,
            revision: 0,
            buckets: (0..=ChunkLevel::MAX_LEVEL as usize).map(|_| Vec::new()).collect(),
        }
    }

    /// Adds a ticket of `kind` centered at `pos` with Chebyshev radius `radius`
    /// (`TicketStorage.addTicketWithRadius`: `level = FULL_CHUNK_LEVEL - radius`).
    pub fn add_ticket_with_radius(&mut self, kind: TicketType, pos: ChunkPos, radius: i32) -> bool {
        let level = (ChunkLevel::FULL_CHUNK_LEVEL - radius).max(0);
        self.add_ticket(pos, Ticket::new(kind, level))
    }

    /// Removes a ticket of `kind` at `pos` matching `radius`.
    pub fn remove_ticket_with_radius(&mut self, kind: TicketType, pos: ChunkPos, radius: i32) -> bool {
        let level = (ChunkLevel::FULL_CHUNK_LEVEL - radius).max(0);
        self.remove_ticket(pos, kind, level)
    }

    /// Adds or refreshes `ticket` at `pos` (`TicketStorage.addTicket`).
    pub fn add_ticket(&mut self, pos: ChunkPos, ticket: Ticket) -> bool {
        self.ever_had_tickets = true;
        let list = self.tickets.entry(pos).or_default();
        for existing in list.iter_mut() {
            if existing.kind == ticket.kind && existing.level == ticket.level {
                existing.ticks_left = ticket.ticks_left;
                return false;
            }
        }
        if ticket.kind == TicketType::Forced {
            self.forced.insert(pos);
        }
        list.push(ticket);
        self.dirty = true;
        true
    }

    /// Removes a ticket matching `(kind, level)` at `pos`.
    pub fn remove_ticket(&mut self, pos: ChunkPos, kind: TicketType, level: i32) -> bool {
        let Some(list) = self.tickets.get_mut(&pos) else { return false };
        let before = list.len();
        list.retain(|t| !(t.kind == kind && t.level == level));
        if list.len() == before {
            return false;
        }
        if kind == TicketType::Forced && !list.iter().any(|t| t.kind == TicketType::Forced) {
            self.forced.remove(&pos);
        }
        if list.is_empty() {
            self.tickets.remove(&pos);
        }
        self.dirty = true;
        true
    }

    /// Vanilla `TicketStorage.updateChunkForced(pos, forced)`.
    pub fn set_chunk_forced(&mut self, pos: ChunkPos, forced: bool) -> bool {
        if forced {
            self.add_ticket(pos, Ticket::new(TicketType::Forced, ChunkLevel::FORCED_TICKET_LEVEL))
        } else {
            self.remove_ticket(pos, TicketType::Forced, ChunkLevel::FORCED_TICKET_LEVEL)
        }
    }

    /// Convenience for Vanilla `Entity.placePortalTicket` (`TicketType.PORTAL`, 300 ticks, radius 3 => level 30).
    pub fn add_portal_ticket(&mut self, pos: ChunkPos) {
        self.add_ticket_with_radius(TicketType::Portal, pos, 3);
    }

    /// Convenience for Vanilla `ThrownEnderpearl` (`TicketType.ENDER_PEARL`, 40 ticks, radius 2 => level 31).
    pub fn add_ender_pearl_ticket(&mut self, pos: ChunkPos) {
        self.add_ticket_with_radius(TicketType::EnderPearl, pos, 2);
    }

    /// Convenience for Vanilla `EndDragonFight` (`TicketType.DRAGON`, radius 9 => level 24).
    pub fn set_dragon_ticket(&mut self, pos: ChunkPos, active: bool) {
        if active {
            self.add_ticket_with_radius(TicketType::Dragon, pos, 9);
        } else {
            self.remove_ticket_with_radius(TicketType::Dragon, pos, 9);
        }
    }

    /// Synchronizes `PlayerLoading` and `PlayerSimulation` tickets with deduplicated player anchors
    /// `(center_chunk, view_distance)`. Does nothing when anchors and `sim_distance` are unchanged.
    pub fn update_player_tickets(&mut self, anchors: &[(ChunkPos, i32)], sim_distance: i32) {
        let sim_dist = sim_distance.clamp(2, 32);
        if self.player_anchors.as_slice() == anchors && self.last_sim_distance == sim_dist {
            return;
        }
        // Remove previous player tickets cleanly.
        self.tickets.retain(|_, list| {
            list.retain(|t| !matches!(t.kind, TicketType::PlayerLoading | TicketType::PlayerSimulation));
            !list.is_empty()
        });
        self.player_anchors.clear();
        self.player_anchors.extend_from_slice(anchors);
        self.last_sim_distance = sim_dist;
        if !anchors.is_empty() {
            self.ever_had_tickets = true;
        }
        for &(center, view) in anchors {
            let load_level = (ChunkLevel::FULL_CHUNK_LEVEL - view.clamp(2, 32)).max(0);
            let sim_level = (ChunkLevel::FULL_CHUNK_LEVEL - sim_dist).max(0);
            let list = self.tickets.entry(center).or_default();
            list.push(Ticket::new(TicketType::PlayerLoading, load_level));
            list.push(Ticket::new(TicketType::PlayerSimulation, sim_level));
        }
        self.dirty = true;
    }

    /// Advances all timed tickets by one tick (`TicketStorage.purgeStaleTickets`).
    /// Returns `true` if any ticket expired and levels were updated.
    pub fn tick(&mut self) -> bool {
        let mut any_removed = false;
        self.tickets.retain(|pos, list| {
            let before = list.len();
            for t in list.iter_mut() {
                t.decrease_ticks_left();
            }
            list.retain(|t| !t.is_timed_out());
            if list.len() != before {
                any_removed = true;
                if !list.iter().any(|t| t.kind == TicketType::Forced) {
                    self.forced.remove(pos);
                }
            }
            !list.is_empty()
        });
        if any_removed {
            self.dirty = true;
        }
        if self.dirty {
            self.recompute();
        }
        any_removed
    }

    /// Recomputes propagated loading and simulation levels if any ticket changed.
    pub fn flush_updates(&mut self) {
        if self.dirty {
            self.recompute();
        }
    }

    /// Propagated loading level at `pos` (`MAX_LEVEL + 1` when no ticket reaches `pos`).
    #[inline]
    pub fn loading_level(&mut self, pos: ChunkPos) -> i32 {
        if self.dirty {
            self.recompute();
        }
        self.loading_levels.get(&pos).copied().unwrap_or(ChunkLevel::UNLOADED_LEVEL)
    }

    /// Propagated simulation level at `pos` (`MAX_LEVEL + 1` when no simulating ticket reaches `pos`).
    #[inline]
    pub fn simulation_level(&mut self, pos: ChunkPos) -> i32 {
        if self.dirty {
            self.recompute();
        }
        self.simulation_levels.get(&pos).copied().unwrap_or(ChunkLevel::UNLOADED_LEVEL)
    }

    /// Vanilla `FullChunkStatus` at `pos`:
    /// - `EntityTicking` if `loading_level <= 33 && simulation_level <= 31`
    /// - `BlockTicking` if `loading_level <= 33 && simulation_level <= 32`
    /// - `Full` if `loading_level <= 33`
    /// - `Inaccessible` otherwise.
    #[inline]
    pub fn full_status(&mut self, pos: ChunkPos) -> FullChunkStatus {
        if self.dirty {
            self.recompute();
        }
        let load = self.loading_levels.get(&pos).copied().unwrap_or(ChunkLevel::UNLOADED_LEVEL);
        if load > ChunkLevel::FULL_CHUNK_LEVEL {
            return FullChunkStatus::Inaccessible;
        }
        let sim = self.simulation_levels.get(&pos).copied().unwrap_or(ChunkLevel::UNLOADED_LEVEL);
        if sim <= ChunkLevel::ENTITY_TICKING_LEVEL {
            FullChunkStatus::EntityTicking
        } else if sim <= ChunkLevel::BLOCK_TICKING_LEVEL {
            FullChunkStatus::BlockTicking
        } else {
            FullChunkStatus::Full
        }
    }

    /// Non-mutating read of `FullChunkStatus` using already-flushed levels.
    #[inline]
    pub fn full_status_cached(&self, pos: ChunkPos) -> FullChunkStatus {
        let load = self.loading_levels.get(&pos).copied().unwrap_or(ChunkLevel::UNLOADED_LEVEL);
        if load > ChunkLevel::FULL_CHUNK_LEVEL {
            return FullChunkStatus::Inaccessible;
        }
        let sim = self.simulation_levels.get(&pos).copied().unwrap_or(ChunkLevel::UNLOADED_LEVEL);
        if sim <= ChunkLevel::ENTITY_TICKING_LEVEL {
            FullChunkStatus::EntityTicking
        } else if sim <= ChunkLevel::BLOCK_TICKING_LEVEL {
            FullChunkStatus::BlockTicking
        } else {
            FullChunkStatus::Full
        }
    }

    /// True if any loading ticket keeps `pos` at or below `FULL_CHUNK_LEVEL (33)`.
    #[inline]
    pub fn should_keep_loaded(&mut self, pos: ChunkPos) -> bool {
        self.loading_level(pos) <= ChunkLevel::FULL_CHUNK_LEVEL
    }

    /// True if `pos` is `BlockTicking` or `EntityTicking` using already-flushed levels.
    #[inline]
    pub fn is_block_ticking_cached(&self, pos: ChunkPos) -> bool {
        self.full_status_cached(pos).is_or_after(FullChunkStatus::BlockTicking)
    }

    /// True if `pos` is `EntityTicking` using already-flushed levels.
    #[inline]
    pub fn is_entity_ticking_cached(&self, pos: ChunkPos) -> bool {
        self.full_status_cached(pos) == FullChunkStatus::EntityTicking
    }

    /// True if any ticket has ever been added to this dimension's `DistanceManager`.
    #[inline]
    pub fn ever_had_tickets(&self) -> bool {
        self.ever_had_tickets
    }

    /// True if at least one ticket is currently active in this `DistanceManager`.
    #[inline]
    pub fn has_any_tickets(&self) -> bool {
        !self.tickets.is_empty()
    }

    /// Monotonic counter incremented whenever propagated chunk levels change.
    #[inline]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// True if `pos` is `BlockTicking` or `EntityTicking`.
    #[inline]
    pub fn is_block_ticking(&mut self, pos: ChunkPos) -> bool {
        self.full_status(pos).is_or_after(FullChunkStatus::BlockTicking)
    }

    /// True if `pos` is `EntityTicking`.
    #[inline]
    pub fn is_entity_ticking(&mut self, pos: ChunkPos) -> bool {
        self.full_status(pos) == FullChunkStatus::EntityTicking
    }

    /// Vanilla `TicketStorage.shouldKeepDimensionActive`: true when any active ticket
    /// carries `FLAG_KEEP_DIMENSION_ACTIVE` (`PLAYER_SIMULATION`, `FORCED`, `PORTAL`, `ENDER_PEARL`).
    pub fn should_keep_dimension_active(&self) -> bool {
        self.tickets
            .values()
            .any(|list| list.iter().any(|t| t.kind.should_keep_dimension_active()))
    }

    /// Returns all active tickets directly placed on `pos`.
    pub fn tickets_at(&self, pos: ChunkPos) -> &[Ticket] {
        self.tickets.get(&pos).map_or(&[], Vec::as_slice)
    }

    /// Returns all force-loaded chunk positions (`TicketType::Forced`).
    pub fn forced_chunks(&self) -> &AHashSet<ChunkPos> {
        &self.forced
    }

    /// Exports all persistent tickets (`TicketType::persist()`) for `chunk_tickets.dat`.
    pub fn export_persistent(&self) -> Vec<ChunkTicketMeta> {
        let mut out = Vec::new();
        for (&pos, list) in &self.tickets {
            for t in list {
                if t.kind.persist() {
                    out.push(ChunkTicketMeta {
                        ticket_type: t.kind.id().to_string(),
                        chunk_x: pos.x,
                        chunk_z: pos.z,
                        level: t.level,
                        ticks_left: t.ticks_left,
                    });
                }
            }
        }
        out.sort_by(|a, b| {
            (a.chunk_x, a.chunk_z, a.ticket_type.as_str(), a.level).cmp(&(
                b.chunk_x,
                b.chunk_z,
                b.ticket_type.as_str(),
                b.level,
            ))
        });
        out
    }

    /// Imports persisted tickets from `chunk_tickets.dat` (`TicketStorage.activateAllDeactivatedTickets`).
    pub fn import_persistent(&mut self, saved: &[ChunkTicketMeta]) {
        for meta in saved {
            let Some(kind) = TicketType::from_id(&meta.ticket_type) else { continue };
            let pos = ChunkPos::new(meta.chunk_x, meta.chunk_z);
            let ticks_left = if kind.has_timeout() {
                if meta.ticks_left > 0 { meta.ticks_left } else { kind.timeout() }
            } else {
                0
            };
            self.add_ticket(pos, Ticket::with_ticks_left(kind, meta.level.clamp(0, ChunkLevel::MAX_LEVEL), ticks_left));
        }
    }

    fn recompute(&mut self) {
        self.dirty = false;
        self.revision = self.revision.wrapping_add(1);
        let max_load = ChunkLevel::FULL_CHUNK_LEVEL;
        let max_sim = ChunkLevel::BLOCK_TICKING_LEVEL;
        propagate_levels(&self.tickets, &mut self.loading_levels, &mut self.buckets, false, max_load);
        propagate_levels(&self.tickets, &mut self.simulation_levels, &mut self.buckets, true, max_sim);
    }
}

/// Dial's algorithm Chebyshev propagation up to `cutoff_level` (strictly deterministic, O(visited chunks)).
fn propagate_levels(
    tickets: &AHashMap<ChunkPos, Vec<Ticket>>,
    levels: &mut AHashMap<ChunkPos, i32>,
    buckets: &mut Vec<Vec<ChunkPos>>,
    simulation: bool,
    cutoff_level: i32,
) {
    levels.clear();
    let max_b = cutoff_level.max(0) as usize;
    if buckets.len() <= max_b {
        buckets.resize_with(max_b + 1, Vec::new);
    }
    for b in &mut buckets[..=max_b] {
        b.clear();
    }

    // Seed minimum ticket level per source chunk.
    for (&pos, list) in tickets {
        let mut best = ChunkLevel::UNLOADED_LEVEL;
        for t in list {
            let applies = if simulation { t.kind.does_simulate() } else { t.kind.does_load() };
            if applies && t.level < best {
                best = t.level;
            }
        }
        if best <= cutoff_level {
            let clamped = best.max(0);
            levels.insert(pos, clamped);
            buckets[clamped as usize].push(pos);
        }
    }

    // Expand ring-by-ring in increasing level order (Chebyshev 8-neighborhood).
    const NB8: [(i32, i32); 8] = [
        (-1, -1), (0, -1), (1, -1),
        (-1,  0),          (1,  0),
        (-1,  1), (0,  1), (1,  1),
    ];
    for lvl in 0..max_b {
        let next_lvl = (lvl + 1) as i32;
        let mut idx = 0usize;
        while idx < buckets[lvl].len() {
            let pos = buckets[lvl][idx];
            idx += 1;
            if levels.get(&pos).copied().unwrap_or(ChunkLevel::UNLOADED_LEVEL) < lvl as i32 {
                continue;
            }
            for (dx, dz) in NB8 {
                let np = ChunkPos::new(pos.x + dx, pos.z + dz);
                let cur = levels.get(&np).copied().unwrap_or(ChunkLevel::UNLOADED_LEVEL);
                if next_lvl < cur {
                    levels.insert(np, next_lvl);
                    buckets[next_lvl as usize].push(np);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_ticket_rings_and_300_tick_expiry() {
        let mut dm = DistanceManager::new();
        let origin = ChunkPos::new(10, -5);
        // Vanilla PORTAL ticket: radius 3 => level 30 at origin:
        // d=0 -> 30 (EntityTicking), d=1 -> 31 (EntityTicking),
        // d=2 -> 32 (BlockTicking), d=3 -> 33 (Full), d=4 -> Inaccessible.
        dm.add_portal_ticket(origin);
        assert!(dm.should_keep_dimension_active());
        assert_eq!(dm.loading_level(origin), 30);
        assert_eq!(dm.full_status(origin), FullChunkStatus::EntityTicking);
        assert_eq!(dm.full_status(ChunkPos::new(11, -4)), FullChunkStatus::EntityTicking);
        assert_eq!(dm.full_status(ChunkPos::new(12, -5)), FullChunkStatus::BlockTicking);
        assert!(!dm.is_entity_ticking(ChunkPos::new(12, -5)));
        assert!(dm.is_block_ticking(ChunkPos::new(12, -5)));
        assert_eq!(dm.full_status(ChunkPos::new(13, -5)), FullChunkStatus::Full);
        assert!(!dm.is_block_ticking(ChunkPos::new(13, -5)));
        assert!(dm.should_keep_loaded(ChunkPos::new(13, -5)));
        assert_eq!(dm.full_status(ChunkPos::new(14, -5)), FullChunkStatus::Inaccessible);
        assert!(!dm.should_keep_loaded(ChunkPos::new(14, -5)));

        // Survives 300 ticks (`ticks_left` goes 300 -> 0), expires on tick 301 (`-1 < 0`).
        for _ in 0..300 {
            assert!(!dm.tick());
        }
        assert_eq!(dm.full_status(origin), FullChunkStatus::EntityTicking);
        assert!(dm.tick(), "portal ticket must expire after 300 ticks");
        assert_eq!(dm.full_status(origin), FullChunkStatus::Inaccessible);
        assert!(!dm.should_keep_dimension_active());
    }

    #[test]
    fn forced_and_portal_tickets_persist_and_restore() {
        let mut dm = DistanceManager::new();
        dm.set_chunk_forced(ChunkPos::new(2, 3), true);
        dm.add_portal_ticket(ChunkPos::new(-4, 7));
        dm.add_ender_pearl_ticket(ChunkPos::new(0, 0)); // not persistent

        let exported = dm.export_persistent();
        assert_eq!(exported.len(), 2);
        assert!(exported.iter().any(|t| t.ticket_type == "minecraft:forced" && t.chunk_x == 2 && t.chunk_z == 3));
        assert!(exported.iter().any(|t| t.ticket_type == "minecraft:portal" && t.chunk_x == -4 && t.chunk_z == 7 && t.ticks_left == 300));

        let mut dm2 = DistanceManager::new();
        dm2.import_persistent(&exported);
        assert_eq!(dm2.full_status(ChunkPos::new(2, 3)), FullChunkStatus::EntityTicking);
        assert_eq!(dm2.full_status(ChunkPos::new(-4, 7)), FullChunkStatus::EntityTicking);
        assert_eq!(dm2.full_status(ChunkPos::new(0, 0)), FullChunkStatus::Inaccessible);
        assert!(dm2.forced_chunks().contains(&ChunkPos::new(2, 3)));
    }

    #[test]
    fn player_loading_vs_simulation_rings() {
        let mut dm = DistanceManager::new();
        // View distance 6 (loading radius 6), simulation distance 3 (sim radius 3).
        dm.update_player_tickets(&[(ChunkPos::new(0, 0), 6)], 3);
        // Center & d<=2: sim level 30..=32 -> EntityTicking (d<=1) / BlockTicking (d=2).
        // Wait: sim_level = 33 - 3 = 30 => d=0 (30), d=1 (31) = EntityTicking; d=2 (32) = BlockTicking; d=3..=6 = Full!
        assert_eq!(dm.full_status(ChunkPos::new(0, 0)), FullChunkStatus::EntityTicking);
        assert_eq!(dm.full_status(ChunkPos::new(1, 1)), FullChunkStatus::EntityTicking);
        assert_eq!(dm.full_status(ChunkPos::new(2, 0)), FullChunkStatus::BlockTicking);
        assert_eq!(dm.full_status(ChunkPos::new(3, 0)), FullChunkStatus::Full);
        assert_eq!(dm.full_status(ChunkPos::new(6, 0)), FullChunkStatus::Full);
        assert_eq!(dm.full_status(ChunkPos::new(7, 0)), FullChunkStatus::Inaccessible);
    }
}
