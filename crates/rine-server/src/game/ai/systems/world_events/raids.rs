//! Vanilla 26.3 Village Raid System (`net.minecraft.world.entity.raid.{Raids, Raid, Raider}`).
//!
//! Implements:
//! - Exact wave counts by difficulty (Easy=3, Normal=5, Hard=7) + bonus wave when `raid_omen_level > 1`
//! - Exact Vanilla `RaiderType.spawnsPerWaveBeforeBonus` & `getPotentialBonusSpawns` tables
//! - Exact Ravager rider assignment (wave 5 -> Pillager; wave 7+ -> Evoker for first, Vindicator for rest)
//! - `Bad Omen` -> `Raid Omen` (600 ticks, remembers `raid_omen_position`) -> `create_or_extend_raid`
//! - Exact `ServerBossEvent` packets (`C_BOSS_EVENT`, RED, `NOTCHED_10`, raiders remaining / victory / defeat)
//! - Bell ringing highlights raiders within 48 blocks (`Glowing` 60 ticks)
//! - Victory (`post_raid_ticks == 40`) grants `hero_of_the_village` (48000t, amp = `raid_omen_level - 1`)
//! - Loss / timeout / celebration (600 ticks) and NBT persistence (`Raid.MAP_CODEC`)

use super::super::super::mobs::next_int;
use super::super::super::behaviors::brain::PoiManager;
use ahash::{AHashMap, AHashSet};
use bytes::Bytes;
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use rine_protocol::{BlockPos, Writer};
use rine_world::DimensionId;
use uuid::Uuid;

pub const RAID_TIMEOUT_TICKS: i64 = 48_000;
pub const POST_RAID_TICK_LIMIT: i32 = 40;
pub const DEFAULT_PRE_RAID_TICKS: i32 = 300;
pub const MAX_CELEBRATION_TICKS: i32 = 600;
pub const MAX_RAID_OMEN_LEVEL: i32 = 5;
pub const HERO_OF_THE_VILLAGE_DURATION: i32 = 48_000;
pub const RAID_OMEN_DURATION: i32 = 600; // 30 seconds
pub const VALID_RAID_RADIUS_SQR: i64 = 9216; // 96^2
pub const RAID_REMOVAL_THRESHOLD_SQR: i64 = 12_544; // 112^2
pub const BELL_HIGHLIGHT_RADIUS_SQR: f64 = 48.0 * 48.0;
pub const BELL_GLOWING_TICKS: i32 = 60;

use rine_protocol::ids::play::C_BOSS_EVENT;
const BOSS_OP_ADD: i32 = 0;
const BOSS_OP_REMOVE: i32 = 1;
const BOSS_OP_PROGRESS: i32 = 2;
const BOSS_OP_NAME: i32 = 3;
const BOSS_COLOR_RED: i32 = 2;
const BOSS_OVERLAY_NOTCHED_10: i32 = 2;

/// Vanilla `Raid.RaidStatus`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RaidStatus {
    Ongoing,
    Victory,
    Loss,
    Stopped,
}

impl RaidStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ongoing => "ongoing",
            Self::Victory => "victory",
            Self::Loss => "loss",
            Self::Stopped => "stopped",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "victory" => Self::Victory,
            "loss" => Self::Loss,
            "stopped" => Self::Stopped,
            _ => Self::Ongoing,
        }
    }
}

/// Vanilla `Raid.RaiderType` with exact `spawnsPerWaveBeforeBonus` tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RaiderType {
    Vindicator,
    Evoker,
    Pillager,
    Witch,
    Ravager,
}

impl RaiderType {
    pub const ALL: [Self; 5] = [
        Self::Vindicator,
        Self::Evoker,
        Self::Pillager,
        Self::Witch,
        Self::Ravager,
    ];

    #[inline]
    pub const fn entity_name(self) -> &'static str {
        match self {
            Self::Vindicator => "vindicator",
            Self::Evoker => "evoker",
            Self::Pillager => "pillager",
            Self::Witch => "witch",
            Self::Ravager => "ravager",
        }
    }

    /// Exact Vanilla `Raid.RaiderType.spawnsPerWaveBeforeBonus` (index 0..=7).
    #[inline]
    pub const fn spawns_per_wave_before_bonus(self) -> &'static [i32; 8] {
        match self {
            Self::Vindicator => &[0, 0, 2, 0, 1, 4, 2, 5],
            Self::Evoker => &[0, 0, 0, 0, 0, 1, 1, 2],
            Self::Pillager => &[0, 4, 3, 3, 4, 4, 4, 2],
            Self::Witch => &[0, 0, 0, 0, 3, 0, 0, 1],
            Self::Ravager => &[0, 0, 0, 1, 0, 1, 0, 2],
        }
    }

    /// True if this raider type can carry the Ominous Banner (`Raider.canBeLeader`).
    #[inline]
    pub const fn can_be_leader(self) -> bool {
        !matches!(self, Self::Ravager | Self::Witch)
    }

    /// Vanilla `Raid.getPotentialBonusSpawns`.
    pub fn potential_bonus_spawns(self, difficulty: u8, wave: i32, is_bonus_wave: bool, rng: &mut u64) -> i32 {
        let is_easy = difficulty <= 1;
        let is_normal = difficulty == 2;
        let bonus = match self {
            Self::Vindicator | Self::Pillager => {
                if is_easy {
                    next_int(rng, 2)
                } else if is_normal {
                    1
                } else {
                    2
                }
            }
            Self::Evoker => return 0,
            Self::Witch => {
                if is_easy || wave <= 2 || wave == 4 {
                    return 0;
                }
                1
            }
            Self::Ravager => i32::from(!is_easy && is_bonus_wave),
        };
        if bonus > 0 {
            next_int(rng, bonus + 1)
        } else {
            0
        }
    }
}

/// Vanilla `Raid.getNumGroups(Difficulty)`: Easy=3, Normal=5, Hard=7, Peaceful=0.
#[inline]
pub const fn num_groups_for_difficulty(difficulty: u8) -> i32 {
    match difficulty {
        0 => 0,
        1 => 3,
        2 => 5,
        _ => 7,
    }
}

/// One raider spawn instruction emitted when a raid wave triggers.
#[derive(Clone, Debug)]
pub struct RaidSpawnEntry {
    pub raid_id: i32,
    pub wave: i32,
    pub entity_name: &'static str,
    pub rider_name: Option<&'static str>,
    pub pos: [f64; 3],
    pub is_leader: bool,
    pub enchant_odds: f32,
}

/// Side effects emitted during `RaidsManager::tick`.
#[derive(Default)]
pub struct RaidTickEffects {
    pub spawns: Vec<RaidSpawnEntry>,
    /// `(raid_id, spawn_pos)` for playing `event.raid.horn` to nearby/raid players.
    pub horn_sounds: Vec<(i32, BlockPos)>,
    /// `(player_uuid, duration_ticks, amplifier)` for `hero_of_the_village` on raid victory.
    pub hero_awards: Vec<(Uuid, i32, i32)>,
    /// Boss bar packet frames targeted to specific player UUIDs: `(player_uuid, frame)`.
    pub bossbar_packets: Vec<(Uuid, Bytes)>,
    /// Raider EIDs that should enter celebrating state on raid loss.
    pub celebrating_raiders: Vec<i32>,
}

/// Live raider state snapshot passed to `RaidsManager::tick`.
#[derive(Clone, Copy, Debug)]
pub struct LiveRaiderInfo {
    pub eid: i32,
    pub health: f32,
    pub pos: BlockPos,
    pub alive: bool,
}

/// Live player snapshot passed to `RaidsManager::tick`.
#[derive(Clone, Copy, Debug)]
pub struct RaidPlayerInfo {
    pub uuid: Uuid,
    pub pos: BlockPos,
    pub alive: bool,
    pub spectator: bool,
    /// `Some(amplifier)` if player currently has `bad_omen` effect (amp `0..=4`).
    pub bad_omen_amp: Option<i32>,
    /// `Some((amplifier, remaining_ticks))` if player currently has `raid_omen` effect.
    pub raid_omen: Option<(i32, i32)>,
}

/// Tracked member inside a `Raid`.
#[derive(Clone, Copy, Debug)]
struct RaiderSlot {
    eid: i32,
    wave: i32,
    is_leader: bool,
    last_health: f32,
}

/// Exact Vanilla 26.3 `Raid` instance.
#[derive(Clone, Debug)]
pub struct Raid {
    id: i32,
    dim: DimensionId,
    bossbar_uuid: Uuid,
    center: BlockPos,
    started: bool,
    active: bool,
    ticks_active: i64,
    raid_omen_level: i32,
    groups_spawned: i32,
    raid_cooldown_ticks: i32,
    post_raid_ticks: i32,
    celebration_ticks: i32,
    total_health: f32,
    num_groups: i32,
    status: RaidStatus,
    raiders: Vec<RaiderSlot>,
    heroes: AHashSet<Uuid>,
    viewers: AHashSet<Uuid>,
    /// Reusable per-tick scratch buffers for zero-alloc `sync_bossbar`.
    want_scratch: AHashSet<Uuid>,
    removed_scratch: Vec<Uuid>,
    last_progress: f32,
    last_label_code: u8, // 0=Raid, 1=Remaining1, 2=Remaining2, 3=Victory, 4=Defeat
}

impl Raid {
    pub fn new(id: i32, dim: DimensionId, center: BlockPos, difficulty: u8, rng: &mut u64) -> Self {
        let mut bytes = [0u8; 16];
        for chunk in bytes.chunks_exact_mut(4) {
            let v = next_int(rng, i32::MAX).to_be_bytes();
            chunk.copy_from_slice(&v);
        }
        Self {
            id,
            dim,
            bossbar_uuid: Uuid::from_bytes(bytes),
            center,
            started: false,
            active: true,
            ticks_active: 0,
            raid_omen_level: 0,
            groups_spawned: 0,
            raid_cooldown_ticks: DEFAULT_PRE_RAID_TICKS,
            post_raid_ticks: 0,
            celebration_ticks: 0,
            total_health: 0.0,
            num_groups: num_groups_for_difficulty(difficulty),
            status: RaidStatus::Ongoing,
            raiders: Vec::new(),
            heroes: AHashSet::new(),
            viewers: AHashSet::new(),
            want_scratch: AHashSet::new(),
            removed_scratch: Vec::new(),
            last_progress: 0.0,
            last_label_code: 0,
        }
    }

    #[inline]
    pub const fn id(&self) -> i32 {
        self.id
    }

    #[inline]
    pub const fn center(&self) -> BlockPos {
        self.center
    }

    #[inline]
    pub const fn status(&self) -> RaidStatus {
        self.status
    }

    #[inline]
    pub const fn raid_omen_level(&self) -> i32 {
        self.raid_omen_level
    }

    #[inline]
    pub const fn groups_spawned(&self) -> i32 {
        self.groups_spawned
    }

    #[inline]
    pub const fn num_groups(&self) -> i32 {
        self.num_groups
    }

    #[inline]
    pub const fn bossbar_uuid(&self) -> Uuid {
        self.bossbar_uuid
    }

    #[inline]
    pub fn is_over(&self) -> bool {
        matches!(self.status, RaidStatus::Victory | RaidStatus::Loss)
    }

    #[inline]
    pub fn is_stopped(&self) -> bool {
        self.status == RaidStatus::Stopped
    }

    #[inline]
    pub fn is_victory(&self) -> bool {
        self.status == RaidStatus::Victory
    }

    #[inline]
    pub fn is_loss(&self) -> bool {
        self.status == RaidStatus::Loss
    }

    #[inline]
    pub fn has_bonus_wave(&self) -> bool {
        self.raid_omen_level > 1
    }

    #[inline]
    pub fn has_more_waves(&self) -> bool {
        if self.has_bonus_wave() {
            self.groups_spawned <= self.num_groups
        } else {
            self.groups_spawned < self.num_groups
        }
    }

    #[inline]
    pub fn should_spawn_bonus_group(&self) -> bool {
        self.groups_spawned == self.num_groups && self.raiders.is_empty() && self.has_bonus_wave()
    }

    /// Vanilla `Raid.getEnchantOdds`.
    #[inline]
    pub const fn enchant_odds(&self) -> f32 {
        match self.raid_omen_level {
            2 => 0.1,
            3 => 0.25,
            4 => 0.5,
            5 => 0.75,
            _ => 0.0,
        }
    }

    /// Vanilla `Raid.absorbRaidOmen`.
    pub fn absorb_raid_omen(&mut self, amplifier: i32) {
        self.raid_omen_level = (self.raid_omen_level + amplifier + 1).clamp(1, MAX_RAID_OMEN_LEVEL);
    }

    /// Registers a spawned raider entity with this raid (`Raid.addWaveMob`).
    pub fn register_raider(&mut self, eid: i32, wave: i32, health: f32, is_leader: bool) {
        if let Some(slot) = self.raiders.iter_mut().find(|r| r.eid == eid) {
            slot.last_health = health;
            return;
        }
        self.raiders.push(RaiderSlot {
            eid,
            wave,
            is_leader,
            last_health: health,
        });
        self.total_health += health;
    }

    /// Records a player who killed a raider as a hero of the village (`Raid.addHeroOfTheVillage`).
    pub fn add_hero(&mut self, killer_uuid: Uuid) {
        self.heroes.insert(killer_uuid);
    }

    pub fn raider_eids(&self) -> impl Iterator<Item = i32> + '_ {
        self.raiders.iter().map(|r| r.eid)
    }

    /// Collects living raider EIDs within 48 blocks of a rung bell (`BellBlockEntity.makeRaidersGlow`).
    pub fn collect_raiders_near_bell(
        &self,
        bell_pos: BlockPos,
        live_raiders: &AHashMap<i32, LiveRaiderInfo>,
        out: &mut Vec<i32>,
    ) {
        if self.is_stopped() {
            return;
        }
        for r in &self.raiders {
            if let Some(info) = live_raiders.get(&r.eid) {
                if info.alive {
                    let dx = (info.pos.x - bell_pos.x) as f64;
                    let dy = (info.pos.y - bell_pos.y) as f64;
                    let dz = (info.pos.z - bell_pos.z) as f64;
                    if dx * dx + dy * dy + dz * dz <= BELL_HIGHLIGHT_RADIUS_SQR {
                        out.push(r.eid);
                    }
                }
            }
        }
    }

    #[inline]
    pub fn total_raiders_alive(&self) -> usize {
        self.raiders.len()
    }

    #[inline]
    pub fn health_of_living_raiders(&self) -> f32 {
        self.raiders.iter().map(|r| r.last_health.max(0.0)).sum()
    }

    pub fn stop(&mut self, out: &mut RaidTickEffects) {
        self.active = false;
        self.status = RaidStatus::Stopped;
        let rm = bossbar_remove_frame(self.bossbar_uuid);
        for uuid in self.viewers.drain() {
            out.bossbar_packets.push((uuid, rm.clone()));
        }
    }

    fn current_title_and_code(&self) -> (Text, u8) {
        if self.is_victory() {
            (Text::key("event.minecraft.raid.victory.full"), 3)
        } else if self.is_loss() {
            (Text::key("event.minecraft.raid.defeat.full"), 4)
        } else {
            let alive = self.raiders.len();
            if alive == 1 {
                let mut base = Text::key("event.minecraft.raid");
                base.extra.push(Text::plain(" - "));
                base.extra.push(Text::tr(
                    "event.minecraft.raid.raiders_remaining",
                    vec![Text::plain("1")],
                ));
                (base, 1)
            } else if alive == 2 {
                let mut base = Text::key("event.minecraft.raid");
                base.extra.push(Text::plain(" - "));
                base.extra.push(Text::tr(
                    "event.minecraft.raid.raiders_remaining",
                    vec![Text::plain("2")],
                ));
                (base, 2)
            } else {
                (Text::key("event.minecraft.raid"), 0)
            }
        }
    }

    fn current_progress(&self) -> f32 {
        if self.is_victory() {
            0.0
        } else if self.is_loss() {
            1.0
        } else if self.raiders.is_empty() && self.has_more_waves() {
            ((DEFAULT_PRE_RAID_TICKS - self.raid_cooldown_ticks) as f32 / DEFAULT_PRE_RAID_TICKS as f32).clamp(0.0, 1.0)
        } else if self.total_health > 0.0 {
            (self.health_of_living_raiders() / self.total_health).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    fn sync_bossbar(&mut self, players: &[RaidPlayerInfo], out: &mut RaidTickEffects) {
        let (title, label_code) = self.current_title_and_code();
        let progress = self.current_progress();

        self.want_scratch.clear();
        for p in players {
            if !p.alive {
                continue;
            }
            let d2 = dist_sq_block(p.pos, self.center);
            if d2 <= VALID_RAID_RADIUS_SQR {
                self.want_scratch.insert(p.uuid);
            }
        }

        // Remove players who left radius (reusing scratch Vec, zero per-tick alloc)
        self.removed_scratch.clear();
        for &u in &self.viewers {
            if !self.want_scratch.contains(&u) {
                self.removed_scratch.push(u);
            }
        }
        if !self.removed_scratch.is_empty() {
            let rm = bossbar_remove_frame(self.bossbar_uuid);
            for u in self.removed_scratch.drain(..) {
                self.viewers.remove(&u);
                out.bossbar_packets.push((u, rm.clone()));
            }
        }

        // Add newly entered players
        let mut add_frame: Option<Bytes> = None;
        for &u in &self.want_scratch {
            if self.viewers.insert(u) {
                let f = add_frame
                    .get_or_insert_with(|| bossbar_add_frame(self.bossbar_uuid, &title, progress))
                    .clone();
                out.bossbar_packets.push((u, f));
            }
        }

        // Update progress / name for existing viewers
        if (progress - self.last_progress).abs() > 1e-3 && !self.viewers.is_empty() {
            self.last_progress = progress;
            let pf = bossbar_progress_frame(self.bossbar_uuid, progress);
            for &u in &self.viewers {
                out.bossbar_packets.push((u, pf.clone()));
            }
        }
        if label_code != self.last_label_code && !self.viewers.is_empty() {
            self.last_label_code = label_code;
            let nf = bossbar_name_frame(self.bossbar_uuid, &title);
            for &u in &self.viewers {
                out.bossbar_packets.push((u, nf.clone()));
            }
        }
    }

    /// Runs one tick of Vanilla 26.3 `Raid.tick`.
    pub fn tick<F>(
        &mut self,
        difficulty: u8,
        poi: &PoiManager,
        players: &[RaidPlayerInfo],
        live_raiders: &AHashMap<i32, LiveRaiderInfo>,
        find_surface_y: &mut F,
        rng: &mut u64,
        out: &mut RaidTickEffects,
    ) where
        F: FnMut(i32, i32) -> i32,
    {
        if self.is_stopped() {
            return;
        }
        if self.status == RaidStatus::Ongoing {
            if difficulty == 0 {
                self.stop(out);
                return;
            }
            if !poi.is_village(self.dim, self.center) {
                if let Some(new_center) = poi.find_nearest_village_section_center(self.dim, self.center, 2) {
                    self.center = new_center;
                }
            }
            if !poi.is_village(self.dim, self.center) {
                if self.groups_spawned > 0 {
                    self.status = RaidStatus::Loss;
                    for r in &self.raiders {
                        out.celebrating_raiders.push(r.eid);
                    }
                    self.sync_bossbar(players, out);
                    return;
                } else {
                    self.stop(out);
                    return;
                }
            }

            self.ticks_active += 1;
            if self.ticks_active >= RAID_TIMEOUT_TICKS {
                self.stop(out);
                return;
            }

            // Reconcile living raiders
            self.raiders.retain_mut(|slot| {
                if let Some(info) = live_raiders.get(&slot.eid) {
                    if !info.alive || dist_sq_block(info.pos, self.center) >= RAID_REMOVAL_THRESHOLD_SQR {
                        return false;
                    }
                    slot.last_health = info.health;
                    true
                } else {
                    false
                }
            });

            let raiders_alive = self.raiders.len();
            if raiders_alive == 0 && self.has_more_waves() {
                if self.raid_cooldown_ticks <= 0 {
                    if self.raid_cooldown_ticks == 0 && self.groups_spawned > 0 {
                        self.raid_cooldown_ticks = DEFAULT_PRE_RAID_TICKS;
                        self.sync_bossbar(players, out);
                        return;
                    }
                } else {
                    self.raid_cooldown_ticks -= 1;
                }
            }

            // Spawn wave when cooldown reaches 0
            if self.raid_cooldown_ticks == 0 && raiders_alive == 0 && self.has_more_waves() {
                self.spawn_group(difficulty, find_surface_y, rng, out);
            }

            // Victory check: started && no more waves && 0 raiders alive -> 40 post-raid ticks
            if self.started && !self.has_more_waves() && self.raiders.is_empty() {
                if self.post_raid_ticks < POST_RAID_TICK_LIMIT {
                    self.post_raid_ticks += 1;
                } else {
                    self.status = RaidStatus::Victory;
                    let amp = (self.raid_omen_level - 1).max(0);
                    for &hero_uuid in &self.heroes {
                        out.hero_awards.push((hero_uuid, HERO_OF_THE_VILLAGE_DURATION, amp));
                    }
                }
            }

            if self.ticks_active % 20 == 0 || self.raid_cooldown_ticks > 0 {
                self.sync_bossbar(players, out);
            }
        } else if self.is_over() {
            self.celebration_ticks += 1;
            if self.celebration_ticks >= MAX_CELEBRATION_TICKS {
                self.stop(out);
                return;
            }
            if self.celebration_ticks % 20 == 0 {
                self.sync_bossbar(players, out);
            }
        }
    }

    fn spawn_group<F>(&mut self, difficulty: u8, find_surface_y: &mut F, rng: &mut u64, out: &mut RaidTickEffects)
    where
        F: FnMut(i32, i32) -> i32,
    {
        let group_number = self.groups_spawned + 1;
        let is_bonus = self.should_spawn_bonus_group();
        let angle = (next_int(rng, 360) as f64).to_radians();
        let spawn_x = self.center.x + (angle.cos() * 32.0).floor() as i32;
        let spawn_z = self.center.z + (angle.sin() * 32.0).floor() as i32;
        let spawn_y = find_surface_y(spawn_x, spawn_z);
        let spawn_pos = BlockPos::new(spawn_x, spawn_y, spawn_z);

        self.started = true;
        self.total_health = 0.0;
        let mut leader_set = false;
        let enchant_odds = self.enchant_odds();
        let normal_groups = num_groups_for_difficulty(2);
        let hard_groups = num_groups_for_difficulty(3);

        for raider_type in RaiderType::ALL {
            let table = raider_type.spawns_per_wave_before_bonus();
            let base_idx = if is_bonus {
                self.num_groups.clamp(0, 7) as usize
            } else {
                group_number.clamp(0, 7) as usize
            };
            let count = table[base_idx] + raider_type.potential_bonus_spawns(difficulty, group_number, is_bonus, rng);
            let mut ravagers_spawned = 0;

            for _ in 0..count {
                let is_leader = !leader_set && raider_type.can_be_leader();
                if is_leader {
                    leader_set = true;
                }
                let rider_name = if raider_type == RaiderType::Ravager {
                    let r = if group_number == normal_groups {
                        Some("pillager")
                    } else if group_number >= hard_groups {
                        if ravagers_spawned == 0 {
                            Some("evoker")
                        } else {
                            Some("vindicator")
                        }
                    } else {
                        None
                    };
                    ravagers_spawned += 1;
                    r
                } else {
                    None
                };

                out.spawns.push(RaidSpawnEntry {
                    raid_id: self.id,
                    wave: group_number,
                    entity_name: raider_type.entity_name(),
                    rider_name,
                    pos: [spawn_x as f64 + 0.5, spawn_y as f64 + 1.0, spawn_z as f64 + 0.5],
                    is_leader,
                    enchant_odds,
                });
            }
        }

        self.groups_spawned += 1;
        out.horn_sounds.push((self.id, spawn_pos));
    }

    /// Serializes this raid matching Vanilla 26.3 `Raid.MAP_CODEC`.
    pub fn save_nbt(&self) -> Tag {
        let mut c = Tag::compound();
        c.put("id", Tag::Int(self.id));
        c.put("started", Tag::Byte(i8::from(self.started)));
        c.put("active", Tag::Byte(i8::from(self.active)));
        c.put("ticks_active", Tag::Long(self.ticks_active));
        c.put("raid_omen_level", Tag::Int(self.raid_omen_level));
        c.put("groups_spawned", Tag::Int(self.groups_spawned));
        c.put("cooldown_ticks", Tag::Int(self.raid_cooldown_ticks));
        c.put("post_raid_ticks", Tag::Int(self.post_raid_ticks));
        c.put("total_health", Tag::Float(self.total_health));
        c.put("group_count", Tag::Int(self.num_groups));
        c.put("status", Tag::String(self.status.as_str().to_string()));
        c.put("center", Tag::IntArray(vec![self.center.x, self.center.y, self.center.z]));
        let heroes: Vec<Tag> = self
            .heroes
            .iter()
            .map(|u| {
                let b = u.as_bytes();
                Tag::IntArray(vec![
                    i32::from_be_bytes([b[0], b[1], b[2], b[3]]),
                    i32::from_be_bytes([b[4], b[5], b[6], b[7]]),
                    i32::from_be_bytes([b[8], b[9], b[10], b[11]]),
                    i32::from_be_bytes([b[12], b[13], b[14], b[15]]),
                ])
            })
            .collect();
        c.put("heroes_of_the_village", Tag::List(heroes));
        c
    }

    pub fn load_nbt(dim: DimensionId, tag: &Tag, rng: &mut u64) -> Option<Self> {
        let id = tag.get("id").and_then(Tag::as_int)?;
        let Tag::IntArray(center_arr) = tag.get("center")? else {
            return None;
        };
        if center_arr.len() != 3 {
            return None;
        }
        let center = BlockPos::new(center_arr[0], center_arr[1], center_arr[2]);
        let mut r = Self::new(id, dim, center, 2, rng);
        r.started = tag.get_bool_or("started", false);
        r.active = tag.get_bool_or("active", true);
        r.ticks_active = tag.get("ticks_active").and_then(Tag::as_long).unwrap_or(0);
        r.raid_omen_level = tag.get("raid_omen_level").and_then(Tag::as_int).unwrap_or(1);
        r.groups_spawned = tag.get("groups_spawned").and_then(Tag::as_int).unwrap_or(0);
        r.raid_cooldown_ticks = tag
            .get("cooldown_ticks")
            .and_then(Tag::as_int)
            .unwrap_or(DEFAULT_PRE_RAID_TICKS);
        r.post_raid_ticks = tag.get("post_raid_ticks").and_then(Tag::as_int).unwrap_or(0);
        r.total_health = tag.get("total_health").and_then(Tag::as_float).unwrap_or(0.0);
        r.num_groups = tag.get("group_count").and_then(Tag::as_int).unwrap_or(5);
        if let Some(s) = tag.get("status").and_then(Tag::as_str) {
            r.status = RaidStatus::from_str(s);
        }
        if let Some(Tag::List(list)) = tag.get("heroes_of_the_village") {
            for item in list {
                if let Tag::IntArray(arr) = item {
                    if arr.len() == 4 {
                        let mut bytes = [0u8; 16];
                        for (i, &v) in arr.iter().enumerate() {
                            bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
                        }
                        r.heroes.insert(Uuid::from_bytes(bytes));
                    }
                }
            }
        }
        Some(r)
    }
}

/// Manages all active raids across dimensions (`net.minecraft.world.entity.raid.Raids`).
#[derive(Default)]
pub struct RaidsManager {
    raids: AHashMap<i32, Raid>,
    next_id: i32,
    /// Pending `raid_omen` trigger positions per player (`Bad Omen -> Raid Omen` conversion).
    raid_omen_positions: AHashMap<Uuid, BlockPos>,
}

impl RaidsManager {
    pub fn new() -> Self {
        Self {
            raids: AHashMap::new(),
            next_id: 1,
            raid_omen_positions: AHashMap::new(),
        }
    }

    pub fn raid(&self, id: i32) -> Option<&Raid> {
        self.raids.get(&id)
    }

    pub fn raid_mut(&mut self, id: i32) -> Option<&mut Raid> {
        self.raids.get_mut(&id)
    }

    pub fn active_count(&self) -> usize {
        self.raids.len()
    }

    /// Finds the nearest active raid within `max_dist_sqr` of `pos` (`Raids.getNearbyRaid`).
    pub fn get_nearby_raid(&self, dim: DimensionId, pos: BlockPos, max_dist_sqr: i64) -> Option<i32> {
        let mut best: Option<(i64, i32)> = None;
        for (&id, raid) in &self.raids {
            if raid.dim != dim || raid.is_stopped() {
                continue;
            }
            let d2 = dist_sq_block(raid.center, pos);
            if d2 < max_dist_sqr && best.is_none_or(|(bd, _)| d2 < bd) {
                best = Some((d2, id));
            }
        }
        best.map(|(_, id)| id)
    }

    /// Vanilla 26.3 `BadOmenMobEffect` -> `RaidOmenMobEffect` trigger:
    /// checks if player with `bad_omen` entered a village and records `raid_omen_position`.
    /// Returns `Some((duration_ticks, amplifier))` when the host should replace `bad_omen` with `raid_omen`.
    pub fn check_bad_omen_trigger(
        &mut self,
        dim: DimensionId,
        player: &RaidPlayerInfo,
        difficulty: u8,
        raids_disabled: bool,
        poi: &PoiManager,
    ) -> Option<(i32, i32)> {
        if raids_disabled || difficulty == 0 || player.spectator || !player.alive {
            return None;
        }
        let amp = player.bad_omen_amp?;
        if poi.is_village(dim, player.pos) {
            self.raid_omen_positions.insert(player.uuid, player.pos);
            return Some((RAID_OMEN_DURATION, amp));
        }
        None
    }

    /// Vanilla 26.3 `Raids.createOrExtendRaid`: triggered when `raid_omen` expires!
    pub fn create_or_extend_raid(
        &mut self,
        dim: DimensionId,
        player_uuid: Uuid,
        fallback_pos: BlockPos,
        raid_omen_amp: i32,
        difficulty: u8,
        raids_disabled: bool,
        poi: &PoiManager,
        rng: &mut u64,
    ) -> Option<i32> {
        if raids_disabled || difficulty == 0 {
            return None;
        }
        let origin = self.raid_omen_positions.remove(&player_uuid).unwrap_or(fallback_pos);
        if !poi.is_village(dim, origin) {
            return None;
        }
        let raid_id = if let Some(existing) = self.get_nearby_raid(dim, origin, VALID_RAID_RADIUS_SQR) {
            existing
        } else {
            let id = self.next_id;
            self.next_id = self.next_id.saturating_add(1);
            let raid = Raid::new(id, dim, origin, difficulty, rng);
            self.raids.insert(id, raid);
            id
        };
        if let Some(raid) = self.raids.get_mut(&raid_id) {
            raid.absorb_raid_omen(raid_omen_amp);
        }
        Some(raid_id)
    }

    /// Vanilla `BellBlockEntity.onHit` / `makeRaidersGlow`: returns EIDs of all living raiders
    /// within 48 blocks of `bell_pos` so the host can apply `Glowing` for 60 ticks.
    pub fn raiders_near_bell(
        &self,
        dim: DimensionId,
        bell_pos: BlockPos,
        live_raiders: &AHashMap<i32, LiveRaiderInfo>,
    ) -> Vec<i32> {
        let mut highlighted = Vec::new();
        for raid in self.raids.values() {
            if raid.dim == dim {
                raid.collect_raiders_near_bell(bell_pos, live_raiders, &mut highlighted);
            }
        }
        highlighted
    }

    /// Ticks all active raids in `dim` and prunes stopped raids.
    pub fn tick<F>(
        &mut self,
        dim: DimensionId,
        difficulty: u8,
        raids_disabled: bool,
        poi: &PoiManager,
        players: &[RaidPlayerInfo],
        live_raiders: &AHashMap<i32, LiveRaiderInfo>,
        mut find_surface_y: F,
        rng: &mut u64,
        out: &mut RaidTickEffects,
    ) where
        F: FnMut(i32, i32) -> i32,
    {
        if self.raids.is_empty() {
            return;
        }
        let mut stopped = Vec::new();
        for (&id, raid) in &mut self.raids {
            if raid.dim != dim {
                continue;
            }
            if raids_disabled {
                raid.stop(out);
            } else {
                raid.tick(difficulty, poi, players, live_raiders, &mut find_surface_y, rng, out);
            }
            if raid.is_stopped() {
                stopped.push(id);
            }
        }
        for id in stopped {
            self.raids.remove(&id);
        }
    }
}

#[inline]
fn dist_sq_block(a: BlockPos, b: BlockPos) -> i64 {
    let dx = i64::from(a.x - b.x);
    let dy = i64::from(a.y - b.y);
    let dz = i64::from(a.z - b.z);
    dx * dx + dy * dy + dz * dz
}

fn bossbar_add_frame(uuid: Uuid, title: &Text, progress: f32) -> Bytes {
    crate::out::frame(rine_protocol::frame::packet(C_BOSS_EVENT, |b| {
        b.w_uuid(uuid);
        b.w_varint(BOSS_OP_ADD);
        crate::out::write_text(b, title);
        b.w_f32(progress.clamp(0.0, 1.0));
        b.w_varint(BOSS_COLOR_RED);
        b.w_varint(BOSS_OVERLAY_NOTCHED_10);
        b.w_u8(0);
    }))
}

fn bossbar_remove_frame(uuid: Uuid) -> Bytes {
    crate::out::frame(rine_protocol::frame::packet(C_BOSS_EVENT, |b| {
        b.w_uuid(uuid);
        b.w_varint(BOSS_OP_REMOVE);
    }))
}

fn bossbar_progress_frame(uuid: Uuid, progress: f32) -> Bytes {
    crate::out::frame(rine_protocol::frame::packet(C_BOSS_EVENT, |b| {
        b.w_uuid(uuid);
        b.w_varint(BOSS_OP_PROGRESS);
        b.w_f32(progress.clamp(0.0, 1.0));
    }))
}

fn bossbar_name_frame(uuid: Uuid, title: &Text) -> Bytes {
    crate::out::frame(rine_protocol::frame::packet(C_BOSS_EVENT, |b| {
        b.w_uuid(uuid);
        b.w_varint(BOSS_OP_NAME);
        crate::out::write_text(b, title);
    }))
}
