//! Vanilla 26.3 server notification bus (`net.minecraft.server.notifications`).
//!
//! Implements `NotificationService` & `NotificationManager` covering all 20
//! lifecycle, admin, gamerule, upgrade, and heartbeat events, plus rate-limiting
//! matching `OutgoingRpcMethods` (`server/activity` 30s, `world/upgrade_progress` 1s).

use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Player identity DTO matching `net.minecraft.server.jsonrpc.api.PlayerDto`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerRef {
    pub id: Uuid,
    pub name: String,
}

impl PlayerRef {
    pub fn to_json(&self) -> Value {
        json!({ "id": self.id.to_string(), "name": self.name })
    }
}

/// Operator DTO matching `OperatorService.OperatorDto`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorRef {
    pub player: PlayerRef,
    pub permission_level: u8,
    pub bypasses_player_limit: bool,
}

impl OperatorRef {
    pub fn to_json(&self) -> Value {
        json!({
            "player": self.player.to_json(),
            "permissionLevel": self.permission_level,
            "bypassesPlayerLimit": self.bypasses_player_limit,
        })
    }
}

/// User ban DTO matching `BanlistService.UserBanDto`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserBanRef {
    pub player: PlayerRef,
    pub reason: Option<String>,
    pub source: String,
    pub expires: Option<String>,
}

impl UserBanRef {
    pub fn to_json(&self) -> Value {
        json!({
            "player": self.player.to_json(),
            "reason": self.reason,
            "source": self.source,
            "expires": self.expires,
        })
    }
}

/// IP ban DTO matching `IpBanlistService.IpBanDto`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpBanRef {
    pub ip: String,
    pub reason: Option<String>,
    pub source: String,
    pub expires: Option<String>,
}

impl IpBanRef {
    pub fn to_json(&self) -> Value {
        json!({
            "ip": self.ip,
            "reason": self.reason,
            "source": self.source,
            "expires": self.expires,
        })
    }
}

/// Server status snapshot for `server/status` & `statusHeartbeat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerStatusInfo {
    pub started: bool,
    pub players: Vec<PlayerRef>,
    pub version_name: String,
    pub protocol: i32,
}

impl ServerStatusInfo {
    pub fn to_json(&self) -> Value {
        let players: Vec<Value> = self.players.iter().map(PlayerRef::to_json).collect();
        json!({
            "started": self.started,
            "players": players,
            "version": {
                "name": self.version_name,
                "protocol": self.protocol,
            }
        })
    }
}

/// All 20 Vanilla 26.3 `NotificationService` events (`OutgoingRpcMethods`).
#[derive(Debug, Clone, PartialEq)]
pub enum ServerNotification {
    PlayerJoined(PlayerRef),
    PlayerLeft(PlayerRef),
    ServerStarted,
    ServerShuttingDown,
    ServerSaveStarted,
    ServerSaveCompleted,
    ServerActivityOccurred,
    WorldUpgradeStarted,
    WorldUpgradeProgress(f32),
    WorldUpgradeFinished,
    WorldUpgradeFailed(String),
    PlayerOped(OperatorRef),
    PlayerDeoped(OperatorRef),
    PlayerAddedToAllowlist(PlayerRef),
    PlayerRemovedFromAllowlist(PlayerRef),
    IpBanned(IpBanRef),
    IpUnbanned(String),
    PlayerBanned(UserBanRef),
    PlayerUnbanned(PlayerRef),
    GameRuleChanged { key: String, value: String, rule_type: &'static str },
    StatusHeartbeat(ServerStatusInfo),
}

impl ServerNotification {
    /// Vanilla `OutgoingRpcMethods` JSON-RPC 2.0 notification method name (`minecraft:notification/...`).
    pub fn rpc_method(&self) -> &'static str {
        match self {
            Self::ServerStarted => "minecraft:notification/server/started",
            Self::ServerShuttingDown => "minecraft:notification/server/stopping",
            Self::ServerSaveStarted => "minecraft:notification/server/saving",
            Self::ServerSaveCompleted => "minecraft:notification/server/saved",
            Self::ServerActivityOccurred => "minecraft:notification/server/activity",
            Self::WorldUpgradeStarted => "minecraft:notification/world/upgrade_started",
            Self::WorldUpgradeProgress(_) => "minecraft:notification/world/upgrade_progress",
            Self::WorldUpgradeFinished => "minecraft:notification/world/upgrade_finished",
            Self::WorldUpgradeFailed(_) => "minecraft:notification/world/upgrade_failed",
            Self::PlayerJoined(_) => "minecraft:notification/players/joined",
            Self::PlayerLeft(_) => "minecraft:notification/players/left",
            Self::PlayerOped(_) => "minecraft:notification/operators/added",
            Self::PlayerDeoped(_) => "minecraft:notification/operators/removed",
            Self::PlayerAddedToAllowlist(_) => "minecraft:notification/allowlist/added",
            Self::PlayerRemovedFromAllowlist(_) => "minecraft:notification/allowlist/removed",
            Self::IpBanned(_) => "minecraft:notification/ip_bans/added",
            Self::IpUnbanned(_) => "minecraft:notification/ip_bans/removed",
            Self::PlayerBanned(_) => "minecraft:notification/bans/added",
            Self::PlayerUnbanned(_) => "minecraft:notification/bans/removed",
            Self::GameRuleChanged { .. } => "minecraft:notification/gamerules/updated",
            Self::StatusHeartbeat(_) => "minecraft:notification/server/status",
        }
    }

    /// Serializes this notification as a JSON-RPC 2.0 notification object.
    pub fn to_jsonrpc_message(&self) -> Value {
        let params: Option<Value> = match self {
            Self::ServerStarted
            | Self::ServerShuttingDown
            | Self::ServerSaveStarted
            | Self::ServerSaveCompleted
            | Self::ServerActivityOccurred
            | Self::WorldUpgradeStarted
            | Self::WorldUpgradeFinished => None,
            Self::WorldUpgradeProgress(p) => Some(json!([p])),
            Self::WorldUpgradeFailed(r) => Some(json!([r])),
            Self::PlayerJoined(p)
            | Self::PlayerLeft(p)
            | Self::PlayerAddedToAllowlist(p)
            | Self::PlayerRemovedFromAllowlist(p)
            | Self::PlayerUnbanned(p) => Some(json!([p.to_json()])),
            Self::PlayerOped(op) | Self::PlayerDeoped(op) => Some(json!([op.to_json()])),
            Self::IpBanned(b) => Some(json!([b.to_json()])),
            Self::IpUnbanned(ip) => Some(json!([ip])),
            Self::PlayerBanned(b) => Some(json!([b.to_json()])),
            Self::GameRuleChanged { key, value, rule_type } => {
                Some(json!([{ "key": key, "value": value, "type": rule_type }]))
            }
            Self::StatusHeartbeat(st) => Some(json!([st.to_json()])),
        };
        match params {
            Some(p) => json!({ "jsonrpc": "2.0", "method": self.rpc_method(), "params": p }),
            None => json!({ "jsonrpc": "2.0", "method": self.rpc_method() }),
        }
    }
}

/// Vanilla `net.minecraft.server.notifications.NotificationService`.
pub trait NotificationService: Send + Sync {
    fn on_notification(&self, event: &ServerNotification);
}

/// Vanilla `net.minecraft.server.notifications.NotificationManager`.
#[derive(Default)]
pub struct NotificationManager {
    services: Vec<Arc<dyn NotificationService>>,
    last_activity: Option<Instant>,
    last_upgrade_progress: Option<Instant>,
}

impl NotificationManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_service(&mut self, service: Arc<dyn NotificationService>) {
        self.services.push(service);
    }

    #[inline]
    pub fn service_count(&self) -> usize {
        self.services.len()
    }

    #[inline]
    pub fn has_services(&self) -> bool {
        !self.services.is_empty()
    }

    /// Emits a notification to all registered services, enforcing Vanilla rate limits
    /// (`server/activity` 30s, `world/upgrade_progress` 1s).
    pub fn emit(&mut self, event: ServerNotification) -> bool {
        self.emit_at(event, Instant::now())
    }

    pub fn emit_at(&mut self, event: ServerNotification, now: Instant) -> bool {
        if self.services.is_empty() {
            return false;
        }
        match &event {
            ServerNotification::ServerActivityOccurred => {
                if self
                    .last_activity
                    .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(30))
                {
                    return false;
                }
                self.last_activity = Some(now);
            }
            ServerNotification::WorldUpgradeProgress(_) => {
                if self
                    .last_upgrade_progress
                    .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(1))
                {
                    return false;
                }
                self.last_upgrade_progress = Some(now);
            }
            _ => {}
        }
        for svc in &self.services {
            svc.on_notification(&event);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;

    struct RecordingService(Mutex<Vec<String>>);

    impl NotificationService for RecordingService {
        fn on_notification(&self, event: &ServerNotification) {
            self.0.lock().push(event.rpc_method().to_string());
        }
    }

    #[test]
    fn notification_manager_fans_out_and_rate_limits_activity_and_upgrade_progress() {
        let mut mgr = NotificationManager::new();
        let rec = Arc::new(RecordingService(Mutex::new(Vec::new())));
        mgr.register_service(rec.clone());

        let t0 = Instant::now();
        assert!(mgr.emit_at(ServerNotification::ServerStarted, t0));
        assert!(mgr.emit_at(
            ServerNotification::PlayerJoined(PlayerRef { id: Uuid::nil(), name: "Steve".into() }),
            t0,
        ));
        // Activity rate limited to 1 per 30s
        assert!(mgr.emit_at(ServerNotification::ServerActivityOccurred, t0));
        assert!(!mgr.emit_at(ServerNotification::ServerActivityOccurred, t0 + Duration::from_secs(10)));
        assert!(mgr.emit_at(ServerNotification::ServerActivityOccurred, t0 + Duration::from_secs(30)));

        // Upgrade progress rate limited to 1 per 1s
        assert!(mgr.emit_at(ServerNotification::WorldUpgradeProgress(10.0), t0));
        assert!(!mgr.emit_at(ServerNotification::WorldUpgradeProgress(20.0), t0 + Duration::from_millis(500)));
        assert!(mgr.emit_at(ServerNotification::WorldUpgradeProgress(50.0), t0 + Duration::from_secs(1)));

        let seen = rec.0.lock().clone();
        assert_eq!(
            seen,
            vec![
                "minecraft:notification/server/started",
                "minecraft:notification/players/joined",
                "minecraft:notification/server/activity",
                "minecraft:notification/server/activity",
                "minecraft:notification/world/upgrade_progress",
                "minecraft:notification/world/upgrade_progress",
            ]
        );
    }
}
