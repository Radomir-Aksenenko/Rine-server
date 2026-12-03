//! Vanilla 26.3 `NeutralMob` (`net.minecraft.world.entity.NeutralMob`).
//!
//! Unified anger timer (`anger_end_time` / `angry_at`), species anger ranges,
//! `universal_anger` and `forgive_dead_players` gamerules, pack alert cooldowns,
//! and NBT serialization (supporting both 26.3 `anger_end_time`/`angry_at` and
//! legacy `AngerTime`/`AngryAt`).

use super::super::super::mobs::next_int;
use rine_protocol::nbt::Tag;
use uuid::Uuid;

/// Vanilla `NeutralMob.NO_ANGER_END_TIME`.
pub const NO_ANGER_END_TIME: i64 = -1;

/// Species-specific anger duration bounds in ticks (Vanilla `TimeUtil.rangeOfSeconds`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NeutralKind {
    Wolf,
    Bee,
    IronGolem,
    Enderman,
    PolarBear,
    ZombifiedPiglin,
    Llama,
}

impl NeutralKind {
    /// Inclusive `[min_ticks, max_ticks]` range matching vanilla `PERSISTENT_ANGER_TIME`.
    #[inline]
    pub const fn anger_range_ticks(self) -> (i32, i32) {
        match self {
            // Wolf, Bee, IronGolem, Enderman, PolarBear, ZombifiedPiglin: 20..=39 seconds
            Self::Wolf
            | Self::Bee
            | Self::IronGolem
            | Self::Enderman
            | Self::PolarBear
            | Self::ZombifiedPiglin
            | Self::Llama => (20 * 20, 39 * 20),
        }
    }

    /// Inclusive `[min_ticks, max_ticks]` pack-alert interval for `ZombifiedPiglin` (`4..=6` seconds).
    #[inline]
    pub const fn alert_interval_ticks(self) -> Option<(i32, i32)> {
        match self {
            Self::ZombifiedPiglin => Some((4 * 20, 6 * 20)),
            _ => None,
        }
    }

    /// Resolves `NeutralKind` from a vanilla entity type short name (used at init/tests, not hot tick).
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "wolf" => Some(Self::Wolf),
            "bee" => Some(Self::Bee),
            "iron_golem" => Some(Self::IronGolem),
            "enderman" => Some(Self::Enderman),
            "polar_bear" => Some(Self::PolarBear),
            "zombified_piglin" => Some(Self::ZombifiedPiglin),
            "llama" | "trader_llama" => Some(Self::Llama),
            _ => None,
        }
    }
}

/// Output flags from `AngerState::update_persistent_anger`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AngerUpdateOut {
    /// True if the mob stopped being angry and must clear its target / `last_hurt_by`.
    pub stopped_anger: bool,
    /// True if `ZombifiedPiglin` should alert nearby allies this tick.
    pub alert_others: bool,
}

/// Compact per-mob `NeutralMob` anger state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AngerState {
    kind: NeutralKind,
    anger_end_time: i64,
    angry_at: Option<Uuid>,
    alert_others_ticks: i32,
}

impl AngerState {
    #[inline]
    pub const fn new(kind: NeutralKind) -> Self {
        Self {
            kind,
            anger_end_time: NO_ANGER_END_TIME,
            angry_at: None,
            alert_others_ticks: 0,
        }
    }

    #[inline]
    pub const fn kind(&self) -> NeutralKind {
        self.kind
    }

    #[inline]
    pub const fn anger_end_time(&self) -> i64 {
        self.anger_end_time
    }

    #[inline]
    pub fn set_anger_end_time(&mut self, end_time: i64) {
        self.anger_end_time = end_time;
    }

    /// Vanilla `NeutralMob.setTimeToRemainAngry`.
    #[inline]
    pub fn set_time_to_remain_angry(&mut self, game_time: i64, remaining_ticks: i64) {
        self.anger_end_time = game_time.saturating_add(remaining_ticks);
    }

    #[inline]
    pub const fn angry_at(&self) -> Option<Uuid> {
        self.angry_at
    }

    #[inline]
    pub fn set_angry_at(&mut self, target: Option<Uuid>) {
        self.angry_at = target;
    }

    /// Vanilla `NeutralMob.remainingAngerTime` (clamped >= 0, used for metadata sync).
    #[inline]
    pub fn remaining_anger_ticks(&self, game_time: i64) -> i32 {
        if self.anger_end_time > 0 {
            (self.anger_end_time - game_time).clamp(0, i32::MAX as i64) as i32
        } else {
            0
        }
    }

    /// Vanilla `NeutralMob.isAngry`.
    #[inline]
    pub fn is_angry(&self, game_time: i64) -> bool {
        self.anger_end_time > 0 && self.anger_end_time > game_time
    }

    /// Vanilla `NeutralMob.isAngryAtAllPlayers`.
    #[inline]
    pub fn is_angry_at_all_players(&self, game_time: i64, universal_anger: bool) -> bool {
        universal_anger && self.is_angry(game_time) && self.angry_at.is_none()
    }

    /// Vanilla `NeutralMob.isAngryAt`.
    #[inline]
    pub fn is_angry_at(
        &self,
        target_uuid: Uuid,
        is_valid_player: bool,
        can_attack: bool,
        game_time: i64,
        universal_anger: bool,
    ) -> bool {
        if !can_attack {
            return false;
        }
        if is_valid_player && self.is_angry_at_all_players(game_time, universal_anger) {
            return true;
        }
        self.angry_at == Some(target_uuid)
    }

    /// Vanilla `NeutralMob.startPersistentAngerTimer`.
    #[inline]
    pub fn start_persistent_anger_timer(&mut self, game_time: i64, rng: &mut u64) {
        let (min_t, max_t) = self.kind.anger_range_ticks();
        let span = (max_t - min_t + 1).max(1);
        let dur = min_t + next_int(rng, span);
        self.set_time_to_remain_angry(game_time, i64::from(dur));
    }

    /// Vanilla `NeutralMob.stopBeingAngry`.
    #[inline]
    pub fn stop_being_angry(&mut self) {
        self.angry_at = None;
        self.anger_end_time = NO_ANGER_END_TIME;
        self.alert_others_ticks = 0;
    }

    /// Vanilla `NeutralMob.forgetCurrentTargetAndRefreshUniversalAnger`.
    #[inline]
    pub fn forget_target_and_refresh_universal(&mut self, game_time: i64, rng: &mut u64) {
        self.stop_being_angry();
        self.start_persistent_anger_timer(game_time, rng);
    }

    /// Vanilla `NeutralMob.playerDied`.
    #[inline]
    pub fn on_player_died(&mut self, player_uuid: Uuid, forgive_dead_players: bool) -> bool {
        if forgive_dead_players && self.angry_at == Some(player_uuid) {
            self.stop_being_angry();
            return true;
        }
        false
    }

    /// Exact Vanilla 26.3 `NeutralMob.updatePersistentAnger`.
    ///
    /// - `current_target`: `(uuid, is_dead_or_dying, is_mob, is_valid_player_target)`
    /// - `persistent_target_is_invalid_player`: true if the entity matching `angry_at` is a player
    ///   in creative/spectator or the world is on Peaceful difficulty.
    #[allow(clippy::too_many_arguments)]
    pub fn update_persistent_anger(
        &mut self,
        game_time: i64,
        current_target: Option<(Uuid, bool, bool, bool)>,
        persistent_target_is_invalid_player: bool,
        stay_angry_if_target_present: bool,
        rng: &mut u64,
    ) -> AngerUpdateOut {
        let mut out = AngerUpdateOut::default();

        if let Some((prev_uuid, is_dead, is_mob, _)) = current_target {
            if is_dead && is_mob && self.angry_at == Some(prev_uuid) {
                self.stop_being_angry();
                out.stopped_anger = true;
                return out;
            }
        }

        if let Some((target_uuid, is_dead, _, is_valid_player)) = current_target {
            if !is_dead {
                let new_target = self.angry_at != Some(target_uuid);
                if new_target {
                    self.angry_at = Some(target_uuid);
                }
                if new_target || stay_angry_if_target_present {
                    self.start_persistent_anger_timer(game_time, rng);
                }
            }
            if self.angry_at.is_some()
                && !self.is_angry(game_time)
                && (is_dead || !is_valid_player || !stay_angry_if_target_present)
            {
                self.stop_being_angry();
                out.stopped_anger = true;
            }
        } else if self.angry_at.is_some() && !self.is_angry(game_time) {
            self.stop_being_angry();
            out.stopped_anger = true;
        }

        if !out.stopped_anger && persistent_target_is_invalid_player {
            self.stop_being_angry();
            out.stopped_anger = true;
        }

        // Pack alert timer for ZombifiedPiglin
        if !out.stopped_anger && self.is_angry(game_time) && self.angry_at.is_some() {
            if let Some((min_a, max_a)) = self.kind.alert_interval_ticks() {
                if self.alert_others_ticks > 0 {
                    self.alert_others_ticks -= 1;
                } else {
                    out.alert_others = true;
                    let span = (max_a - min_a + 1).max(1);
                    self.alert_others_ticks = min_a + next_int(rng, span);
                }
            }
        }

        out
    }

    /// Vanilla 26.3 `NeutralMob.addPersistentAngerSaveData`:
    /// writes `anger_end_time` (Long) and optional `angry_at` (IntArray[4]).
    pub fn save_nbt(&self, root: &mut Tag) {
        root.put("anger_end_time", Tag::Long(self.anger_end_time));
        if let Some(u) = self.angry_at {
            root.put("angry_at", uuid_to_int_array(u));
        }
    }

    /// Vanilla 26.3 `NeutralMob.readPersistentAngerSaveData`:
    /// reads `anger_end_time` (Long) or legacy `AngerTime` (Int), and `angry_at` or legacy `AngryAt`.
    pub fn load_nbt(&mut self, root: &Tag, game_time: i64) {
        if let Some(end_time) = root.get("anger_end_time").and_then(Tag::as_long) {
            self.anger_end_time = end_time;
        } else if let Some(anger_time) = root.get("AngerTime").and_then(Tag::as_int) {
            self.set_time_to_remain_angry(game_time, i64::from(anger_time));
        } else {
            self.anger_end_time = NO_ANGER_END_TIME;
        }
        self.angry_at = root
            .get("angry_at")
            .or_else(|| root.get("AngryAt"))
            .and_then(int_array_to_uuid);
    }
}

#[inline]
fn uuid_to_int_array(u: Uuid) -> Tag {
    let b = u.as_bytes();
    Tag::IntArray(vec![
        i32::from_be_bytes([b[0], b[1], b[2], b[3]]),
        i32::from_be_bytes([b[4], b[5], b[6], b[7]]),
        i32::from_be_bytes([b[8], b[9], b[10], b[11]]),
        i32::from_be_bytes([b[12], b[13], b[14], b[15]]),
    ])
}

#[inline]
fn int_array_to_uuid(tag: &Tag) -> Option<Uuid> {
    let Tag::IntArray(arr) = tag else { return None };
    if arr.len() != 4 {
        return None;
    }
    let mut bytes = [0u8; 16];
    for (i, &v) in arr.iter().enumerate() {
        bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    Some(Uuid::from_bytes(bytes))
}

/// O(1) precomputed lookup: true if `ty` is one of the 7 Vanilla `NeutralMob` species.
#[inline]
pub fn is_neutral_entity_type(ty: u16) -> bool {
    static LUT: std::sync::OnceLock<Vec<bool>> = std::sync::OnceLock::new();
    let tbl = LUT.get_or_init(|| {
        rine_data::get()
            .entities
            .list
            .iter()
            .map(|e| {
                matches!(
                    e.name.as_str(),
                    "wolf" | "bee" | "iron_golem" | "enderman" | "polar_bear" | "zombified_piglin" | "llama"
                )
            })
            .collect()
    });
    tbl.get(ty as usize).copied().unwrap_or(false)
}

/// Applies live Vanilla 26.3 `forgive_dead_players` and `universal_anger` gamerules
/// across all active neutral mobs (`wolf`, `bee`, `iron_golem`, `enderman`, `polar_bear`,
/// `zombified_piglin`, `llama`) on every tick. Zero allocations and zero string comparisons on hot path.
pub fn apply_live_neutral_gamerules(
    entities: &mut crate::game::entity::Entities,
    forgive_dead: bool,
    universal_anger: bool,
    player_alive: impl Fn(usize) -> bool,
    nearest_vuln_player: impl Fn([f64; 3], rine_world::DimensionId) -> Option<usize>,
) {
    if !forgive_dead && !universal_anger {
        return;
    }
    for e in &mut entities.list {
        if e.removed || !is_neutral_entity_type(e.ty) {
            continue;
        }
        let crate::game::entity::Kind::Mob(mob) = &mut e.kind else { continue };
        if mob.dead {
            continue;
        }
        if let Some(super::super::super::sense::MobTarget::Player(slot)) = mob.target {
            if !player_alive(slot) {
                if forgive_dead {
                    mob.target = None;
                    mob.enderman_angry = false;
                } else if universal_anger {
                    if let Some(next_slot) = nearest_vuln_player(e.pos, e.dim) {
                        mob.target = Some(super::super::super::sense::MobTarget::Player(next_slot));
                    }
                }
            }
        } else if universal_anger && mob.enderman_angry {
            if let Some(next_slot) = nearest_vuln_player(e.pos, e.dim) {
                mob.target = Some(super::super::super::sense::MobTarget::Player(next_slot));
            }
        }
    }
}
