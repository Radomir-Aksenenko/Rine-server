//! Dedicated server lifecycle & admission helpers matching Vanilla 26.3:
//! - `DedicatedServer.isUnderSpawnProtection`
//! - `MinecraftServer.tickServer` empty-server pause (`pause-when-empty-seconds`)
//! - `status-heartbeat-interval` wall-clock timer
//! - `PlayerList.canPlayerLogin` unified admission check order

use rine_protocol::text::Text;
use rine_protocol::BlockPos;
use std::time::{Duration, Instant};

/// Exact port of Vanilla `DedicatedServer.isUnderSpawnProtection`:
/// returns `true` only when:
/// 1. The block is in the server's respawn dimension (Overworld by default),
/// 2. At least one operator exists on the server (`!ops.isEmpty()`),
/// 3. The acting player is NOT an operator,
/// 4. `spawn_protection_radius > 0`, and
/// 5. Chebyshev horizontal distance `max(|x - spawn_x|, |z - spawn_z|) <= radius`.
#[inline]
pub fn is_under_spawn_protection(
    in_respawn_dimension: bool,
    has_any_ops: bool,
    player_is_op: bool,
    spawn_protection_radius: u32,
    spawn_pos: BlockPos,
    block_pos: BlockPos,
) -> bool {
    if !in_respawn_dimension || !has_any_ops || player_is_op || spawn_protection_radius == 0 {
        return false;
    }
    let dx = (block_pos.x - spawn_pos.x).abs();
    let dz = (block_pos.z - spawn_pos.z).abs();
    dx.max(dz) <= spawn_protection_radius as i32
}

/// Outcome of one tick of [`EmptyServerPause`] (`MinecraftServer.tickServer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmptyPauseTick {
    /// When `true`, world/entity/redstone simulation ticks are paused this tick.
    pub paused: bool,
    /// `true` on the exact transition tick (`empty_ticks == threshold`),
    /// triggering `autoSave()` and the `"Server empty for N seconds, pausing"` log.
    pub trigger_autosave: bool,
}

/// Exact port of Vanilla `MinecraftServer.emptyTicks` + `pauseWhenEmptySeconds`.
#[derive(Debug, Default, Clone, Copy)]
pub struct EmptyServerPause {
    empty_ticks: i32,
}

impl EmptyServerPause {
    #[inline]
    pub const fn new() -> Self {
        Self { empty_ticks: 0 }
    }

    #[inline]
    pub fn empty_ticks(&self) -> i32 {
        self.empty_ticks
    }

    #[inline]
    pub fn is_paused(&self, pause_when_empty_seconds: i32) -> bool {
        let threshold = pause_when_empty_seconds.saturating_mul(20);
        threshold > 0 && self.empty_ticks >= threshold
    }

    /// Advances empty-tick tracking by one server tick.
    #[inline]
    pub fn tick(
        &mut self,
        pause_when_empty_seconds: i32,
        player_count: usize,
        is_sprinting: bool,
    ) -> EmptyPauseTick {
        let threshold = pause_when_empty_seconds.saturating_mul(20);
        if threshold <= 0 {
            self.empty_ticks = 0;
            return EmptyPauseTick { paused: false, trigger_autosave: false };
        }
        if player_count == 0 && !is_sprinting {
            self.empty_ticks = self.empty_ticks.saturating_add(1);
        } else {
            self.empty_ticks = 0;
        }
        if self.empty_ticks >= threshold {
            EmptyPauseTick {
                paused: true,
                trigger_autosave: self.empty_ticks == threshold,
            }
        } else {
            EmptyPauseTick { paused: false, trigger_autosave: false }
        }
    }
}

/// Wall-clock timer for Vanilla `DedicatedServerProperties.statusHeartbeatInterval`.
#[derive(Debug, Clone, Copy)]
pub struct StatusHeartbeatTimer {
    last_sent: Instant,
}

impl StatusHeartbeatTimer {
    #[inline]
    pub fn new(now: Instant) -> Self {
        Self { last_sent: now }
    }

    /// Returns `true` when `interval_seconds > 0` and a full interval has elapsed.
    #[inline]
    pub fn poll(&mut self, interval_seconds: i32, now: Instant) -> bool {
        if interval_seconds <= 0 {
            return false;
        }
        let period = Duration::from_secs(interval_seconds as u64);
        if now.saturating_duration_since(self.last_sent) >= period {
            self.last_sent = now;
            true
        } else {
            false
        }
    }
}

/// Inputs to Vanilla `PlayerList.canPlayerLogin` (single source of truth).
pub struct LoginAdmissionInput {
    pub user_ban_reason: Option<Text>,
    pub whitelist_enabled: bool,
    pub is_op: bool,
    pub is_whitelisted: bool,
    pub ip_ban_reason: Option<Text>,
    pub online_count: usize,
    pub max_players: usize,
    pub bypasses_player_limit: bool,
}

/// Evaluates Vanilla `PlayerList.canPlayerLogin` in exact Vanilla order:
/// 1. User ban
/// 2. Whitelist (operators bypass)
/// 3. IP ban
/// 4. Max players limit (`bypassesPlayerLimit` / operator bypass)
pub fn evaluate_login_admission(inp: LoginAdmissionInput) -> Option<Text> {
    if let Some(reason) = inp.user_ban_reason {
        return Some(reason);
    }
    if inp.whitelist_enabled && !inp.is_op && !inp.is_whitelisted {
        return Some(Text::key("multiplayer.disconnect.not_whitelisted"));
    }
    if let Some(reason) = inp.ip_ban_reason {
        return Some(reason);
    }
    if inp.online_count >= inp.max_players && !inp.bypasses_player_limit {
        return Some(Text::key("multiplayer.disconnect.server_full"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawn_protection_matches_dedicated_server_rules() {
        let spawn = BlockPos::new(100, 64, -50);
        // No ops -> protection inactive (vanilla quirk)
        assert!(!is_under_spawn_protection(true, false, false, 16, spawn, spawn));
        // Wrong dimension -> inactive
        assert!(!is_under_spawn_protection(false, true, false, 16, spawn, spawn));
        // Radius 0 -> inactive
        assert!(!is_under_spawn_protection(true, true, false, 0, spawn, spawn));
        // Operator -> exempt
        assert!(!is_under_spawn_protection(true, true, true, 16, spawn, spawn));
        // Non-op inside Chebyshev radius 16 -> protected
        assert!(is_under_spawn_protection(
            true,
            true,
            false,
            16,
            spawn,
            BlockPos::new(116, 10, -34)
        ));
        // Just outside radius 16 -> allowed
        assert!(!is_under_spawn_protection(
            true,
            true,
            false,
            16,
            spawn,
            BlockPos::new(117, 64, -50)
        ));
    }

    #[test]
    fn empty_server_pause_triggers_autosave_once_and_resumes_on_join() {
        let mut p = EmptyServerPause::new();
        // pause_when_empty_seconds = 1 -> 20 ticks
        for _ in 0..19 {
            let r = p.tick(1, 0, false);
            assert!(!r.paused);
            assert!(!r.trigger_autosave);
        }
        // Tick 20: pauses and triggers autosave
        let r20 = p.tick(1, 0, false);
        assert!(r20.paused);
        assert!(r20.trigger_autosave);
        // Tick 21: stays paused, no repeat autosave
        let r21 = p.tick(1, 0, false);
        assert!(r21.paused);
        assert!(!r21.trigger_autosave);
        // Player joins -> immediately resumes
        let r_join = p.tick(1, 1, false);
        assert!(!r_join.paused);
        assert_eq!(p.empty_ticks(), 0);
        // Disabled when <= 0
        assert!(!p.tick(0, 0, false).paused);
        assert!(!p.tick(-1, 0, false).paused);
    }

    #[test]
    fn status_heartbeat_and_login_admission_order() {
        let t0 = Instant::now();
        let mut hb = StatusHeartbeatTimer::new(t0);
        assert!(!hb.poll(0, t0 + Duration::from_secs(100)));
        assert!(!hb.poll(5, t0 + Duration::from_secs(4)));
        assert!(hb.poll(5, t0 + Duration::from_secs(5)));
        assert!(!hb.poll(5, t0 + Duration::from_secs(9)));
        assert!(hb.poll(5, t0 + Duration::from_secs(10)));

        // Ban beats whitelist beats IP ban beats server_full
        let ban = evaluate_login_admission(LoginAdmissionInput {
            user_ban_reason: Some(Text::plain("banned")),
            whitelist_enabled: true,
            is_op: false,
            is_whitelisted: false,
            ip_ban_reason: Some(Text::plain("ip")),
            online_count: 20,
            max_players: 20,
            bypasses_player_limit: false,
        });
        assert!(ban.unwrap().to_json().contains("banned"));

        // Full server bypassed when bypasses_player_limit = true
        let ok = evaluate_login_admission(LoginAdmissionInput {
            user_ban_reason: None,
            whitelist_enabled: false,
            is_op: true,
            is_whitelisted: false,
            ip_ban_reason: None,
            online_count: 20,
            max_players: 20,
            bypasses_player_limit: true,
        });
        assert!(ok.is_none());

        // Full server denied when bypasses_player_limit = false
        let full = evaluate_login_admission(LoginAdmissionInput {
            user_ban_reason: None,
            whitelist_enabled: false,
            is_op: false,
            is_whitelisted: true,
            ip_ban_reason: None,
            online_count: 20,
            max_players: 20,
            bypasses_player_limit: false,
        });
        assert!(full.is_some());
    }
}
