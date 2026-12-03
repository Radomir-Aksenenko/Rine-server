//! Vanilla 26.3 JSON-RPC Management Server (`net.minecraft.server.jsonrpc.*`):
//! - RFC 6455 WebSocket server over `tokio::net::TcpListener` (optional TLS config)
//! - Constant-time Bearer token & `Sec-WebSocket-Protocol: minecraft-v1,<secret>`
//!   + `Origin` allowlist authentication (`AuthenticationHandler`)
//! - JSON-RPC 2.0 request dispatch for Vanilla `IncomingRpcMethods` (`rpc.discover`,
//!   `server/*`, `players*`, `allowlist*`, `bans*`, `ip_bans*`, `operators*`,
//!   `serversettings/*`, `gamerules*`)
//! - `JsonRpcNotificationService` broadcasting all 20 `OutgoingRpcMethods`
//!   notifications (including periodic `status_heartbeat`).

use crate::net::services::notifications::{
    IpBanRef, NotificationService, OperatorRef, PlayerRef, ServerNotification, ServerStatusInfo,
    UserBanRef,
};
use base64::Engine;
use parking_lot::Mutex;
use rand::Rng;
use rine_protocol::crypt::sha1_digest;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, oneshot};
use uuid::Uuid;

const WS_MAGIC_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_HTTP_HEADER_BYTES: usize = 65_536;
const MAX_WS_PAYLOAD_BYTES: usize = 1_048_576;

/// Vanilla `JsonRPCErrors` codes.
pub mod error_code {
    pub const PARSE_ERROR: i32 = -32700;
    pub const INVALID_REQUEST: i32 = -32600;
    pub const METHOD_NOT_FOUND: i32 = -32601;
    pub const INVALID_PARAMS: i32 = -32602;
    pub const INTERNAL_ERROR: i32 = -32603;
}

/// Vanilla `SecurityConfig`: holds the Bearer secret and generates a 40-char alphanumeric secret.
#[derive(Debug, Clone)]
pub struct SecurityConfig {
    secret_key: String,
    allowed_origins: HashSet<String>,
    tls_enabled: bool,
    tls_keystore: String,
    tls_keystore_password: String,
}

impl SecurityConfig {
    pub fn new(
        secret_key: String,
        allowed_origins_csv: &str,
        tls_enabled: bool,
        tls_keystore: String,
    ) -> Self {
        Self::new_with_tls_password(
            secret_key,
            allowed_origins_csv,
            tls_enabled,
            tls_keystore,
            String::new(),
        )
    }

    pub fn new_with_tls_password(
        secret_key: String,
        allowed_origins_csv: &str,
        tls_enabled: bool,
        tls_keystore: String,
        tls_keystore_password: String,
    ) -> Self {
        let secret = if secret_key.is_empty() {
            Self::generate_secret_key()
        } else {
            secret_key
        };
        let allowed_origins = allowed_origins_csv
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .collect();
        // Vanilla `JsonRpcSslContextProvider`: env var takes precedence over `server.properties`.
        let env_pw = std::env::var("MINECRAFT_MANAGEMENT_TLS_KEYSTORE_PASSWORD").unwrap_or_default();
        let effective_password = if !env_pw.is_empty() {
            env_pw
        } else {
            tls_keystore_password
        };
        Self {
            secret_key: secret,
            allowed_origins,
            tls_enabled,
            tls_keystore,
            tls_keystore_password: effective_password,
        }
    }

    pub fn with_tls_password(mut self, password: String) -> Self {
        self.tls_keystore_password = password;
        self
    }

    /// Vanilla `SecurityConfig.generateSecretKey`: 40-character cryptographically random alphanumeric token.
    pub fn generate_secret_key() -> String {
        const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
        let mut rng = rand::rngs::OsRng;
        (0..40)
            .map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char)
            .collect()
    }

    #[inline]
    pub fn secret_key(&self) -> &str {
        &self.secret_key
    }

    #[inline]
    pub fn tls_enabled(&self) -> bool {
        self.tls_enabled
    }

    #[inline]
    pub fn tls_keystore(&self) -> &str {
        &self.tls_keystore
    }

    #[inline]
    pub fn tls_keystore_password(&self) -> &str {
        &self.tls_keystore_password
    }

    /// Validates TLS configuration (`DedicatedServer.createSslContext` parity).
    /// Fails closed when `tls_enabled` is true and keystore is missing or unreadable.
    pub fn validate_tls(&self) -> Result<(), String> {
        if !self.tls_enabled {
            return Ok(());
        }
        if self.tls_keystore.trim().is_empty() {
            return Err(
                "management-server-tls-enabled is true but management-server-tls-keystore is empty; set management-server-tls-enabled=false or provide a keystore path".into(),
            );
        }
        if !Path::new(&self.tls_keystore).is_file() {
            return Err(format!(
                "management-server-tls-keystore '{}' does not exist or is not a file",
                self.tls_keystore
            ));
        }
        if self.tls_keystore_password.is_empty() {
            tracing::warn!(
                "management-server-tls-keystore-password is empty for keystore '{}'; set it in config or MINECRAFT_MANAGEMENT_TLS_KEYSTORE_PASSWORD",
                self.tls_keystore
            );
        }
        Ok(())
    }

    /// Constant-time API key check matching `AuthenticationHandler.isValidApiKey`.
    pub fn is_valid_api_key(&self, supplied: &str) -> bool {
        if supplied.is_empty() {
            return false;
        }
        let a = supplied.as_bytes();
        let b = self.secret_key.as_bytes();
        a.len() == b.len() && bool::from(a.ct_eq(b))
    }

    /// Vanilla `AuthenticationHandler.performSecurityChecks`.
    /// Returns `Ok(echo_subprotocol)` or `Err(reason)`.
    pub fn check_http_auth(
        &self,
        authorization: Option<&str>,
        sec_ws_protocol: Option<&str>,
        origin: Option<&str>,
    ) -> Result<bool, &'static str> {
        if let Some(auth) = authorization {
            if let Some(tok) = auth.strip_prefix("Bearer ") {
                let trimmed = tok.trim();
                return if self.is_valid_api_key(trimmed) {
                    Ok(false)
                } else {
                    Err("Invalid API key")
                };
            }
        }
        if let Some(proto) = sec_ws_protocol {
            if let Some(tok) = proto.strip_prefix("minecraft-v1,") {
                let origin_ok = origin
                    .filter(|o| !o.is_empty())
                    .is_some_and(|o| self.allowed_origins.contains(o));
                if !origin_ok {
                    return Err("Origin Not Allowed");
                }
                return if self.is_valid_api_key(tok.trim()) {
                    Ok(true)
                } else {
                    Err("Invalid API key")
                };
            }
        }
        Err("Missing API key")
    }
}

/// Request forwarded from a ManagementServer WebSocket client to the game loop.
pub struct RpcRequest {
    pub method: String,
    pub params: Value,
    pub reply: oneshot::Sender<Result<Value, (i32, String)>>,
}

/// Vanilla `PlayerDto` input selector (UUID and/or player name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerSelector {
    pub id: Option<Uuid>,
    pub name: Option<String>,
}

/// Vanilla `PlayerService.KickDto`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KickTarget {
    pub player: PlayerSelector,
    pub message: Option<String>,
}

/// Vanilla `BanlistService.UserBanDto` input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BanInput {
    pub player: PlayerSelector,
    pub reason: Option<String>,
    pub source: Option<String>,
    pub expires: Option<String>,
}

/// Vanilla `IpBanlistService.IncomingIpBanDto` / `IpBanDto` input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpBanInput {
    pub player: Option<PlayerSelector>,
    pub ip: Option<String>,
    pub reason: Option<String>,
    pub source: Option<String>,
    pub expires: Option<String>,
}

/// Vanilla `OperatorService.OperatorDto` input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorInput {
    pub player: PlayerSelector,
    pub permission_level: Option<u8>,
    pub bypasses_player_limit: Option<bool>,
}

/// Vanilla `ServerStateService.SystemMessage`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemMessageInput {
    pub message: String,
    pub overlay: bool,
    pub receiving_players: Option<Vec<PlayerSelector>>,
}

/// Vanilla `GameRulesService.GameRuleUpdate` typed entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameRuleEntry {
    pub key: String,
    pub value: String,
    pub rule_type: &'static str,
}

impl GameRuleEntry {
    pub fn to_json(&self) -> Value {
        let typed_val = match self.rule_type {
            "boolean" => json!(self.value.eq_ignore_ascii_case("true")),
            "integer" => self
                .value
                .parse::<i64>()
                .map(|n| json!(n))
                .unwrap_or_else(|_| json!(self.value)),
            _ => json!(self.value),
        };
        json!({ "key": self.key, "value": typed_val, "type": self.rule_type })
    }
}

/// Generic mutation operation for allowlist / bans / ip_bans / operators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListOp<T, R = T> {
    Set(Vec<T>),
    Add(Vec<T>),
    Remove(Vec<R>),
    Clear,
}

/// Snapshot of all 20 Vanilla `ServerSettingsService` settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerSettingsSnapshot {
    pub autosave: bool,
    pub difficulty: String,
    pub enforce_allowlist: bool,
    pub use_allowlist: bool,
    pub max_players: u32,
    pub pause_when_empty_seconds: i32,
    pub player_idle_timeout: i32,
    pub allow_flight: bool,
    pub motd: String,
    pub spawn_protection_radius: u32,
    pub force_game_mode: bool,
    pub game_mode: String,
    pub view_distance: u8,
    pub simulation_distance: u8,
    pub accept_transfers: bool,
    pub status_heartbeat_interval: i32,
    pub operator_user_permission_level: u8,
    pub hide_online_players: bool,
    pub status_replies: bool,
    pub entity_broadcast_range: u32,
}

impl ServerSettingsSnapshot {
    pub fn get_json(&self, key: ServerSettingKey) -> Value {
        match key {
            ServerSettingKey::Autosave => json!(self.autosave),
            ServerSettingKey::Difficulty => json!(self.difficulty),
            ServerSettingKey::EnforceAllowlist => json!(self.enforce_allowlist),
            ServerSettingKey::UseAllowlist => json!(self.use_allowlist),
            ServerSettingKey::MaxPlayers => json!(self.max_players),
            ServerSettingKey::PauseWhenEmptySeconds => json!(self.pause_when_empty_seconds),
            ServerSettingKey::PlayerIdleTimeout => json!(self.player_idle_timeout),
            ServerSettingKey::AllowFlight => json!(self.allow_flight),
            ServerSettingKey::Motd => json!(self.motd),
            ServerSettingKey::SpawnProtectionRadius => json!(self.spawn_protection_radius),
            ServerSettingKey::ForceGameMode => json!(self.force_game_mode),
            ServerSettingKey::GameMode => json!(self.game_mode),
            ServerSettingKey::ViewDistance => json!(self.view_distance),
            ServerSettingKey::SimulationDistance => json!(self.simulation_distance),
            ServerSettingKey::AcceptTransfers => json!(self.accept_transfers),
            ServerSettingKey::StatusHeartbeatInterval => json!(self.status_heartbeat_interval),
            ServerSettingKey::OperatorUserPermissionLevel => {
                json!(self.operator_user_permission_level)
            }
            ServerSettingKey::HideOnlinePlayers => json!(self.hide_online_players),
            ServerSettingKey::StatusReplies => json!(self.status_replies),
            ServerSettingKey::EntityBroadcastRange => json!(self.entity_broadcast_range),
        }
    }
}

/// Key for all 20 Vanilla `serversettings/*` getters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerSettingKey {
    Autosave,
    Difficulty,
    EnforceAllowlist,
    UseAllowlist,
    MaxPlayers,
    PauseWhenEmptySeconds,
    PlayerIdleTimeout,
    AllowFlight,
    Motd,
    SpawnProtectionRadius,
    ForceGameMode,
    GameMode,
    ViewDistance,
    SimulationDistance,
    AcceptTransfers,
    StatusHeartbeatInterval,
    OperatorUserPermissionLevel,
    HideOnlinePlayers,
    StatusReplies,
    EntityBroadcastRange,
}

/// Validated mutation for all 20 Vanilla `serversettings/*/set` setters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerSettingUpdate {
    Autosave(bool),
    Difficulty(String),
    EnforceAllowlist(bool),
    UseAllowlist(bool),
    MaxPlayers(u32),
    PauseWhenEmptySeconds(i32),
    PlayerIdleTimeout(i32),
    AllowFlight(bool),
    Motd(String),
    SpawnProtectionRadius(u32),
    ForceGameMode(bool),
    GameMode(String),
    ViewDistance(u8),
    SimulationDistance(u8),
    AcceptTransfers(bool),
    StatusHeartbeatInterval(i32),
    OperatorUserPermissionLevel(u8),
    HideOnlinePlayers(bool),
    StatusReplies(bool),
    EntityBroadcastRange(u32),
}

impl ServerSettingUpdate {
    #[inline]
    pub const fn key(&self) -> ServerSettingKey {
        match self {
            Self::Autosave(_) => ServerSettingKey::Autosave,
            Self::Difficulty(_) => ServerSettingKey::Difficulty,
            Self::EnforceAllowlist(_) => ServerSettingKey::EnforceAllowlist,
            Self::UseAllowlist(_) => ServerSettingKey::UseAllowlist,
            Self::MaxPlayers(_) => ServerSettingKey::MaxPlayers,
            Self::PauseWhenEmptySeconds(_) => ServerSettingKey::PauseWhenEmptySeconds,
            Self::PlayerIdleTimeout(_) => ServerSettingKey::PlayerIdleTimeout,
            Self::AllowFlight(_) => ServerSettingKey::AllowFlight,
            Self::Motd(_) => ServerSettingKey::Motd,
            Self::SpawnProtectionRadius(_) => ServerSettingKey::SpawnProtectionRadius,
            Self::ForceGameMode(_) => ServerSettingKey::ForceGameMode,
            Self::GameMode(_) => ServerSettingKey::GameMode,
            Self::ViewDistance(_) => ServerSettingKey::ViewDistance,
            Self::SimulationDistance(_) => ServerSettingKey::SimulationDistance,
            Self::AcceptTransfers(_) => ServerSettingKey::AcceptTransfers,
            Self::StatusHeartbeatInterval(_) => ServerSettingKey::StatusHeartbeatInterval,
            Self::OperatorUserPermissionLevel(_) => ServerSettingKey::OperatorUserPermissionLevel,
            Self::HideOnlinePlayers(_) => ServerSettingKey::HideOnlinePlayers,
            Self::StatusReplies(_) => ServerSettingKey::StatusReplies,
            Self::EntityBroadcastRange(_) => ServerSettingKey::EntityBroadcastRange,
        }
    }
}

/// Typed representation of every advertised method in [`INCOMING_RPC_METHODS`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RpcAction {
    AllowlistGet,
    AllowlistMutate(ListOp<PlayerSelector>),
    BansGet,
    BansMutate(ListOp<BanInput, PlayerSelector>),
    IpBansGet,
    IpBansMutate(ListOp<IpBanInput, String>),
    PlayersGet,
    PlayersKick(Vec<KickTarget>),
    OperatorsGet,
    OperatorsMutate(ListOp<OperatorInput, PlayerSelector>),
    ServerStatus,
    ServerSave { flush: bool },
    ServerStop,
    ServerSystemMessage(SystemMessageInput),
    GetSetting(ServerSettingKey),
    SetSetting(ServerSettingUpdate),
    GameRulesGet,
    GameRuleUpdate { key: String, value: String },
}

/// Narrow backend interface implemented by `Game` to serve all 68 Vanilla JSON-RPC methods.
pub trait RpcBackend {
    fn server_status(&self) -> ServerStatusInfo;
    fn online_players(&self) -> Vec<PlayerRef>;
    fn kick_players(&mut self, targets: Vec<KickTarget>) -> Vec<PlayerRef>;
    fn save_server(&mut self, flush: bool) -> bool;
    fn stop_server(&mut self) -> bool;
    fn send_system_message(&mut self, msg: SystemMessageInput) -> bool;
    fn allowlist(&self) -> Vec<PlayerRef>;
    fn mutate_allowlist(&mut self, op: ListOp<PlayerSelector>) -> Vec<PlayerRef>;
    fn bans(&self) -> Vec<UserBanRef>;
    fn mutate_bans(&mut self, op: ListOp<BanInput, PlayerSelector>) -> Vec<UserBanRef>;
    fn ip_bans(&self) -> Vec<IpBanRef>;
    fn mutate_ip_bans(&mut self, op: ListOp<IpBanInput, String>) -> Vec<IpBanRef>;
    fn operators(&self) -> Vec<OperatorRef>;
    fn mutate_operators(&mut self, op: ListOp<OperatorInput, PlayerSelector>) -> Vec<OperatorRef>;
    fn settings_snapshot(&self) -> ServerSettingsSnapshot;
    fn apply_setting(&mut self, update: ServerSettingUpdate) -> Result<ServerSettingsSnapshot, String>;
    fn game_rules(&self) -> Vec<GameRuleEntry>;
    fn update_game_rule(&mut self, key: &str, value: &str) -> Result<GameRuleEntry, String>;
}

fn invalid_params(msg: impl Into<String>) -> (i32, String) {
    (error_code::INVALID_PARAMS, msg.into())
}

fn extract_param<'a>(params: &'a Value, field: &str) -> Option<&'a Value> {
    match params {
        Value::Array(arr) => arr.first(),
        Value::Object(map) => map.get(field).or_else(|| {
            if map.len() == 1 {
                map.values().next()
            } else {
                None
            }
        }),
        Value::Null => None,
        other => Some(other),
    }
}

fn req_bool(params: &Value, field: &str) -> Result<bool, (i32, String)> {
    extract_param(params, field)
        .and_then(Value::as_bool)
        .ok_or_else(|| invalid_params(format!("expected boolean parameter '{field}'")))
}

fn req_i64(params: &Value, field: &str) -> Result<i64, (i32, String)> {
    extract_param(params, field)
        .and_then(Value::as_i64)
        .ok_or_else(|| invalid_params(format!("expected integer parameter '{field}'")))
}

fn req_str<'a>(params: &'a Value, field: &str) -> Result<&'a str, (i32, String)> {
    extract_param(params, field)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid_params(format!("expected string parameter '{field}'")))
}

fn req_array<'a>(params: &'a Value, field: &str) -> Result<&'a Vec<Value>, (i32, String)> {
    match params {
        Value::Array(arr) => {
            if let Some(Value::Array(inner)) = arr.first() {
                Ok(inner)
            } else {
                Ok(arr)
            }
        }
        Value::Object(map) => map
            .get(field)
            .and_then(Value::as_array)
            .ok_or_else(|| invalid_params(format!("expected array parameter '{field}'"))),
        _ => Err(invalid_params(format!("expected array parameter '{field}'"))),
    }
}

fn parse_player_selector(v: &Value) -> Result<PlayerSelector, (i32, String)> {
    if let Some(s) = v.as_str() {
        return if let Ok(id) = Uuid::parse_str(s) {
            Ok(PlayerSelector { id: Some(id), name: None })
        } else {
            Ok(PlayerSelector { id: None, name: Some(s.to_string()) })
        };
    }
    let obj = v
        .as_object()
        .ok_or_else(|| invalid_params("expected player object"))?;
    let id = match obj.get("id").and_then(Value::as_str) {
        Some(raw) if !raw.is_empty() => Some(
            Uuid::parse_str(raw)
                .map_err(|_| invalid_params(format!("invalid player UUID: {raw}")))?,
        ),
        _ => None,
    };
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    if id.is_none() && name.is_none() {
        return Err(invalid_params("player selector requires 'id' or 'name'"));
    }
    Ok(PlayerSelector { id, name })
}

fn parse_message_str(v: &Value) -> Option<String> {
    if let Some(s) = v.as_str() {
        return Some(s.to_string());
    }
    v.as_object().and_then(|o| {
        o.get("literal")
            .or_else(|| o.get("text"))
            .or_else(|| o.get("translatable"))
            .and_then(Value::as_str)
            .map(ToString::to_string)
    })
}

fn parse_player_list(params: &Value, field: &str) -> Result<Vec<PlayerSelector>, (i32, String)> {
    req_array(params, field)?
        .iter()
        .map(parse_player_selector)
        .collect()
}

fn parse_ban_list(params: &Value, field: &str) -> Result<Vec<BanInput>, (i32, String)> {
    req_array(params, field)?
        .iter()
        .map(|v| {
            let obj = v.as_object().ok_or_else(|| invalid_params("expected ban object"))?;
            let player_val = obj
                .get("player")
                .ok_or_else(|| invalid_params("ban entry missing 'player'"))?;
            Ok(BanInput {
                player: parse_player_selector(player_val)?,
                reason: obj.get("reason").and_then(Value::as_str).map(ToString::to_string),
                source: obj.get("source").and_then(Value::as_str).map(ToString::to_string),
                expires: obj.get("expires").and_then(Value::as_str).map(ToString::to_string),
            })
        })
        .collect()
}

fn parse_ip_ban_list(params: &Value, field: &str) -> Result<Vec<IpBanInput>, (i32, String)> {
    req_array(params, field)?
        .iter()
        .map(|v| {
            let obj = v
                .as_object()
                .ok_or_else(|| invalid_params("expected ip ban object"))?;
            let player = match obj.get("player") {
                Some(pv) if !pv.is_null() => Some(parse_player_selector(pv)?),
                _ => None,
            };
            let ip = obj
                .get("ip")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            if player.is_none() && ip.is_none() {
                return Err(invalid_params("ip ban requires 'ip' or 'player'"));
            }
            Ok(IpBanInput {
                player,
                ip,
                reason: obj.get("reason").and_then(Value::as_str).map(ToString::to_string),
                source: obj.get("source").and_then(Value::as_str).map(ToString::to_string),
                expires: obj.get("expires").and_then(Value::as_str).map(ToString::to_string),
            })
        })
        .collect()
}

fn parse_operator_list(params: &Value, field: &str) -> Result<Vec<OperatorInput>, (i32, String)> {
    req_array(params, field)?
        .iter()
        .map(|v| {
            let obj = v
                .as_object()
                .ok_or_else(|| invalid_params("expected operator object"))?;
            let player_val = obj
                .get("player")
                .ok_or_else(|| invalid_params("operator entry missing 'player'"))?;
            let permission_level = obj
                .get("permissionLevel")
                .and_then(Value::as_u64)
                .map(|n| n.min(4) as u8);
            let bypasses_player_limit = obj.get("bypassesPlayerLimit").and_then(Value::as_bool);
            Ok(OperatorInput {
                player: parse_player_selector(player_val)?,
                permission_level,
                bypasses_player_limit,
            })
        })
        .collect()
}

fn parse_kick_list(params: &Value, field: &str) -> Result<Vec<KickTarget>, (i32, String)> {
    req_array(params, field)?
        .iter()
        .map(|v| {
            let obj = v
                .as_object()
                .ok_or_else(|| invalid_params("expected kick object"))?;
            let player_val = obj
                .get("player")
                .ok_or_else(|| invalid_params("kick entry missing 'player'"))?;
            let message = obj.get("message").and_then(parse_message_str);
            Ok(KickTarget { player: parse_player_selector(player_val)?, message })
        })
        .collect()
}

fn parse_system_message(params: &Value) -> Result<SystemMessageInput, (i32, String)> {
    let target = extract_param(params, "message").unwrap_or(params);
    if let Some(s) = target.as_str() {
        return Ok(SystemMessageInput {
            message: s.to_string(),
            overlay: false,
            receiving_players: None,
        });
    }
    let obj = target
        .as_object()
        .ok_or_else(|| invalid_params("expected system message string or object"))?;
    let message = obj
        .get("message")
        .and_then(parse_message_str)
        .or_else(|| parse_message_str(target))
        .ok_or_else(|| invalid_params("missing system message text"))?;
    let overlay = obj.get("overlay").and_then(Value::as_bool).unwrap_or(false);
    let receiving_players = match obj.get("receivingPlayers").and_then(Value::as_array) {
        Some(arr) => {
            let mut list = Vec::with_capacity(arr.len());
            for item in arr {
                list.push(parse_player_selector(item)?);
            }
            Some(list)
        }
        None => None,
    };
    Ok(SystemMessageInput { message, overlay, receiving_players })
}

fn parse_gamerule_update(params: &Value) -> Result<(String, String), (i32, String)> {
    let target = extract_param(params, "gamerule").unwrap_or(params);
    let obj = target
        .as_object()
        .ok_or_else(|| invalid_params("expected gamerule object"))?;
    let key = obj
        .get("key")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid_params("gamerule update missing 'key'"))?
        .to_string();
    let val_node = obj
        .get("value")
        .ok_or_else(|| invalid_params("gamerule update missing 'value'"))?;
    let value = match val_node {
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => return Err(invalid_params("invalid gamerule value")),
    };
    Ok((key, value))
}

/// Parses any of the 68 advertised Vanilla JSON-RPC 2.0 methods into a typed [`RpcAction`].
pub fn parse_rpc_action(method: &str, params: &Value) -> Result<RpcAction, (i32, String)> {
    let m = method.strip_prefix("minecraft:").unwrap_or(method);
    match m {
        "allowlist" => Ok(RpcAction::AllowlistGet),
        "allowlist/set" => Ok(RpcAction::AllowlistMutate(ListOp::Set(parse_player_list(params, "players")?))),
        "allowlist/add" => Ok(RpcAction::AllowlistMutate(ListOp::Add(parse_player_list(params, "add")?))),
        "allowlist/remove" => Ok(RpcAction::AllowlistMutate(ListOp::Remove(parse_player_list(params, "remove")?))),
        "allowlist/clear" => Ok(RpcAction::AllowlistMutate(ListOp::Clear)),

        "bans" => Ok(RpcAction::BansGet),
        "bans/set" => Ok(RpcAction::BansMutate(ListOp::Set(parse_ban_list(params, "bans")?))),
        "bans/add" => Ok(RpcAction::BansMutate(ListOp::Add(parse_ban_list(params, "add")?))),
        "bans/remove" => Ok(RpcAction::BansMutate(ListOp::Remove(parse_player_list(params, "remove")?))),
        "bans/clear" => Ok(RpcAction::BansMutate(ListOp::Clear)),

        "ip_bans" => Ok(RpcAction::IpBansGet),
        "ip_bans/set" => Ok(RpcAction::IpBansMutate(ListOp::Set(parse_ip_ban_list(params, "banlist")?))),
        "ip_bans/add" => Ok(RpcAction::IpBansMutate(ListOp::Add(parse_ip_ban_list(params, "add")?))),
        "ip_bans/remove" => {
            let ips = req_array(params, "ip")?
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(ToString::to_string)
                        .ok_or_else(|| invalid_params("expected IP string"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(RpcAction::IpBansMutate(ListOp::Remove(ips)))
        }
        "ip_bans/clear" => Ok(RpcAction::IpBansMutate(ListOp::Clear)),

        "players" => Ok(RpcAction::PlayersGet),
        "players/kick" => Ok(RpcAction::PlayersKick(parse_kick_list(params, "kick")?)),

        "operators" => Ok(RpcAction::OperatorsGet),
        "operators/set" => Ok(RpcAction::OperatorsMutate(ListOp::Set(parse_operator_list(params, "operators")?))),
        "operators/add" => Ok(RpcAction::OperatorsMutate(ListOp::Add(parse_operator_list(params, "add")?))),
        "operators/remove" => Ok(RpcAction::OperatorsMutate(ListOp::Remove(parse_player_list(params, "remove")?))),
        "operators/clear" => Ok(RpcAction::OperatorsMutate(ListOp::Clear)),

        "server/status" => Ok(RpcAction::ServerStatus),
        "server/save" => {
            let flush = extract_param(params, "flush")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Ok(RpcAction::ServerSave { flush })
        }
        "server/stop" => Ok(RpcAction::ServerStop),
        "server/system_message" => Ok(RpcAction::ServerSystemMessage(parse_system_message(params)?)),

        "serversettings/autosave" => Ok(RpcAction::GetSetting(ServerSettingKey::Autosave)),
        "serversettings/autosave/set" => Ok(RpcAction::SetSetting(ServerSettingUpdate::Autosave(req_bool(params, "enable")?))),
        "serversettings/difficulty" => Ok(RpcAction::GetSetting(ServerSettingKey::Difficulty)),
        "serversettings/difficulty/set" => {
            let raw = req_str(params, "difficulty")?.trim().to_ascii_lowercase();
            let norm = match raw.as_str() {
                "peaceful" | "easy" | "normal" | "hard" => raw,
                _ => return Err(invalid_params(format!("invalid difficulty: {raw}"))),
            };
            Ok(RpcAction::SetSetting(ServerSettingUpdate::Difficulty(norm)))
        }
        "serversettings/enforce_allowlist" => Ok(RpcAction::GetSetting(ServerSettingKey::EnforceAllowlist)),
        "serversettings/enforce_allowlist/set" => Ok(RpcAction::SetSetting(ServerSettingUpdate::EnforceAllowlist(req_bool(params, "enforce")?))),
        "serversettings/use_allowlist" => Ok(RpcAction::GetSetting(ServerSettingKey::UseAllowlist)),
        "serversettings/use_allowlist/set" => Ok(RpcAction::SetSetting(ServerSettingUpdate::UseAllowlist(req_bool(params, "use")?))),
        "serversettings/max_players" => Ok(RpcAction::GetSetting(ServerSettingKey::MaxPlayers)),
        "serversettings/max_players/set" => {
            let n = req_i64(params, "max")?;
            if n < 0 || n > u32::MAX as i64 {
                return Err(invalid_params("max_players out of range"));
            }
            Ok(RpcAction::SetSetting(ServerSettingUpdate::MaxPlayers(n as u32)))
        }
        "serversettings/pause_when_empty_seconds" => Ok(RpcAction::GetSetting(ServerSettingKey::PauseWhenEmptySeconds)),
        "serversettings/pause_when_empty_seconds/set" => Ok(RpcAction::SetSetting(ServerSettingUpdate::PauseWhenEmptySeconds(req_i64(params, "seconds")? as i32))),
        "serversettings/player_idle_timeout" => Ok(RpcAction::GetSetting(ServerSettingKey::PlayerIdleTimeout)),
        "serversettings/player_idle_timeout/set" => Ok(RpcAction::SetSetting(ServerSettingUpdate::PlayerIdleTimeout(req_i64(params, "seconds")? as i32))),
        "serversettings/allow_flight" => Ok(RpcAction::GetSetting(ServerSettingKey::AllowFlight)),
        "serversettings/allow_flight/set" => Ok(RpcAction::SetSetting(ServerSettingUpdate::AllowFlight(req_bool(params, "allow")?))),
        "serversettings/motd" => Ok(RpcAction::GetSetting(ServerSettingKey::Motd)),
        "serversettings/motd/set" => Ok(RpcAction::SetSetting(ServerSettingUpdate::Motd(req_str(params, "message")?.to_string()))),
        "serversettings/spawn_protection_radius" => Ok(RpcAction::GetSetting(ServerSettingKey::SpawnProtectionRadius)),
        "serversettings/spawn_protection_radius/set" => {
            let n = req_i64(params, "radius")?;
            if n < 0 {
                return Err(invalid_params("spawn_protection_radius must be >= 0"));
            }
            Ok(RpcAction::SetSetting(ServerSettingUpdate::SpawnProtectionRadius(n as u32)))
        }
        "serversettings/force_game_mode" => Ok(RpcAction::GetSetting(ServerSettingKey::ForceGameMode)),
        "serversettings/force_game_mode/set" => Ok(RpcAction::SetSetting(ServerSettingUpdate::ForceGameMode(req_bool(params, "force")?))),
        "serversettings/game_mode" => Ok(RpcAction::GetSetting(ServerSettingKey::GameMode)),
        "serversettings/game_mode/set" => {
            let raw = req_str(params, "mode")?.trim().to_ascii_lowercase();
            let norm = match raw.as_str() {
                "survival" | "creative" | "adventure" | "spectator" => raw,
                _ => return Err(invalid_params(format!("invalid game_mode: {raw}"))),
            };
            Ok(RpcAction::SetSetting(ServerSettingUpdate::GameMode(norm)))
        }
        "serversettings/view_distance" => Ok(RpcAction::GetSetting(ServerSettingKey::ViewDistance)),
        "serversettings/view_distance/set" => {
            let n = req_i64(params, "distance")?.clamp(2, 32) as u8;
            Ok(RpcAction::SetSetting(ServerSettingUpdate::ViewDistance(n)))
        }
        "serversettings/simulation_distance" => Ok(RpcAction::GetSetting(ServerSettingKey::SimulationDistance)),
        "serversettings/simulation_distance/set" => {
            let n = req_i64(params, "distance")?.clamp(2, 32) as u8;
            Ok(RpcAction::SetSetting(ServerSettingUpdate::SimulationDistance(n)))
        }
        "serversettings/accept_transfers" => Ok(RpcAction::GetSetting(ServerSettingKey::AcceptTransfers)),
        "serversettings/accept_transfers/set" => Ok(RpcAction::SetSetting(ServerSettingUpdate::AcceptTransfers(req_bool(params, "accept")?))),
        "serversettings/status_heartbeat_interval" => Ok(RpcAction::GetSetting(ServerSettingKey::StatusHeartbeatInterval)),
        "serversettings/status_heartbeat_interval/set" => Ok(RpcAction::SetSetting(ServerSettingUpdate::StatusHeartbeatInterval(req_i64(params, "seconds")? as i32))),
        "serversettings/operator_user_permission_level" => Ok(RpcAction::GetSetting(ServerSettingKey::OperatorUserPermissionLevel)),
        "serversettings/operator_user_permission_level/set" => {
            let n = req_i64(params, "level")?;
            if !(0..=4).contains(&n) {
                return Err(invalid_params("operator_user_permission_level must be 0..=4"));
            }
            Ok(RpcAction::SetSetting(ServerSettingUpdate::OperatorUserPermissionLevel(n as u8)))
        }
        "serversettings/hide_online_players" => Ok(RpcAction::GetSetting(ServerSettingKey::HideOnlinePlayers)),
        "serversettings/hide_online_players/set" => Ok(RpcAction::SetSetting(ServerSettingUpdate::HideOnlinePlayers(req_bool(params, "hide")?))),
        "serversettings/status_replies" => Ok(RpcAction::GetSetting(ServerSettingKey::StatusReplies)),
        "serversettings/status_replies/set" => Ok(RpcAction::SetSetting(ServerSettingUpdate::StatusReplies(req_bool(params, "enable")?))),
        "serversettings/entity_broadcast_range" => Ok(RpcAction::GetSetting(ServerSettingKey::EntityBroadcastRange)),
        "serversettings/entity_broadcast_range/set" => {
            let n = req_i64(params, "percentage_points")?.clamp(10, 1000) as u32;
            Ok(RpcAction::SetSetting(ServerSettingUpdate::EntityBroadcastRange(n)))
        }

        "gamerules" => Ok(RpcAction::GameRulesGet),
        "gamerules/update" => {
            let (key, value) = parse_gamerule_update(params)?;
            Ok(RpcAction::GameRuleUpdate { key, value })
        }

        _ => Err((error_code::METHOD_NOT_FOUND, format!("Method not found: {method}"))),
    }
}

/// Executes a parsed [`RpcAction`] against any [`RpcBackend`] and returns the JSON-RPC result value.
pub fn execute_rpc_action<B: RpcBackend>(
    action: RpcAction,
    backend: &mut B,
) -> Result<Value, (i32, String)> {
    match action {
        RpcAction::AllowlistGet => Ok(Value::Array(
            backend.allowlist().iter().map(PlayerRef::to_json).collect(),
        )),
        RpcAction::AllowlistMutate(op) => Ok(Value::Array(
            backend
                .mutate_allowlist(op)
                .iter()
                .map(PlayerRef::to_json)
                .collect(),
        )),
        RpcAction::BansGet => Ok(Value::Array(
            backend.bans().iter().map(UserBanRef::to_json).collect(),
        )),
        RpcAction::BansMutate(op) => Ok(Value::Array(
            backend
                .mutate_bans(op)
                .iter()
                .map(UserBanRef::to_json)
                .collect(),
        )),
        RpcAction::IpBansGet => Ok(Value::Array(
            backend.ip_bans().iter().map(IpBanRef::to_json).collect(),
        )),
        RpcAction::IpBansMutate(op) => Ok(Value::Array(
            backend
                .mutate_ip_bans(op)
                .iter()
                .map(IpBanRef::to_json)
                .collect(),
        )),
        RpcAction::PlayersGet => Ok(Value::Array(
            backend
                .online_players()
                .iter()
                .map(PlayerRef::to_json)
                .collect(),
        )),
        RpcAction::PlayersKick(targets) => Ok(Value::Array(
            backend
                .kick_players(targets)
                .iter()
                .map(PlayerRef::to_json)
                .collect(),
        )),
        RpcAction::OperatorsGet => Ok(Value::Array(
            backend
                .operators()
                .iter()
                .map(OperatorRef::to_json)
                .collect(),
        )),
        RpcAction::OperatorsMutate(op) => Ok(Value::Array(
            backend
                .mutate_operators(op)
                .iter()
                .map(OperatorRef::to_json)
                .collect(),
        )),
        RpcAction::ServerStatus => Ok(backend.server_status().to_json()),
        RpcAction::ServerSave { flush } => Ok(json!(backend.save_server(flush))),
        RpcAction::ServerStop => Ok(json!(backend.stop_server())),
        RpcAction::ServerSystemMessage(msg) => Ok(json!(backend.send_system_message(msg))),
        RpcAction::GetSetting(key) => Ok(backend.settings_snapshot().get_json(key)),
        RpcAction::SetSetting(update) => {
            let key = update.key();
            let snap = backend
                .apply_setting(update)
                .map_err(|e| (error_code::INVALID_PARAMS, e))?;
            Ok(snap.get_json(key))
        }
        RpcAction::GameRulesGet => Ok(Value::Array(
            backend
                .game_rules()
                .iter()
                .map(GameRuleEntry::to_json)
                .collect(),
        )),
        RpcAction::GameRuleUpdate { key, value } => backend
            .update_game_rule(&key, &value)
            .map(|entry| entry.to_json())
            .map_err(|e| (error_code::INVALID_PARAMS, e)),
    }
}

/// Parses, executes, and replies to a single [`RpcRequest`] in one call from `Game::process_net_requests`.
pub fn dispatch_rpc_with<B: RpcBackend>(req: RpcRequest, backend: &mut B) {
    let res = parse_rpc_action(&req.method, &req.params)
        .and_then(|action| execute_rpc_action(action, backend));
    let _ = req.reply.send(res);
}

/// Registered Vanilla 26.3 `IncomingRpcMethods` catalog for `rpc.discover`.
pub const INCOMING_RPC_METHODS: &[(&str, &str)] = &[
    ("allowlist", "Get the allowlist"),
    ("allowlist/set", "Set the allowlist"),
    ("allowlist/add", "Add players to allowlist"),
    ("allowlist/remove", "Remove players from allowlist"),
    ("allowlist/clear", "Clear all players in allowlist"),
    ("bans", "Get the ban list"),
    ("bans/set", "Set the banlist"),
    ("bans/add", "Add players to ban list"),
    ("bans/remove", "Remove players from ban list"),
    ("bans/clear", "Clear all players in ban list"),
    ("ip_bans", "Get the ip ban list"),
    ("ip_bans/set", "Set the ip banlist"),
    ("ip_bans/add", "Add ip to ban list"),
    ("ip_bans/remove", "Remove ip from ban list"),
    ("ip_bans/clear", "Clear all ips in ban list"),
    ("players", "Get all connected players"),
    ("players/kick", "Kick players"),
    ("operators", "Get all oped players"),
    ("operators/set", "Set all oped players"),
    ("operators/add", "Op players"),
    ("operators/remove", "Deop players"),
    ("operators/clear", "Deop all players"),
    ("server/status", "Get server status"),
    ("server/save", "Save server state"),
    ("server/stop", "Stop server"),
    ("server/system_message", "Send a system message"),
    ("serversettings/autosave", "Get automatic world saving state"),
    ("serversettings/autosave/set", "Set automatic world saving state"),
    ("serversettings/difficulty", "Get difficulty"),
    ("serversettings/difficulty/set", "Set difficulty"),
    ("serversettings/enforce_allowlist", "Get enforce allowlist"),
    ("serversettings/enforce_allowlist/set", "Set enforce allowlist"),
    ("serversettings/use_allowlist", "Get use allowlist"),
    ("serversettings/use_allowlist/set", "Set use allowlist"),
    ("serversettings/max_players", "Get max players"),
    ("serversettings/max_players/set", "Set max players"),
    ("serversettings/pause_when_empty_seconds", "Get pause when empty seconds"),
    ("serversettings/pause_when_empty_seconds/set", "Set pause when empty seconds"),
    ("serversettings/player_idle_timeout", "Get player idle timeout"),
    ("serversettings/player_idle_timeout/set", "Set player idle timeout"),
    ("serversettings/allow_flight", "Get allow flight"),
    ("serversettings/allow_flight/set", "Set allow flight"),
    ("serversettings/motd", "Get motd"),
    ("serversettings/motd/set", "Set motd"),
    ("serversettings/spawn_protection_radius", "Get spawn protection radius"),
    ("serversettings/spawn_protection_radius/set", "Set spawn protection radius"),
    ("serversettings/force_game_mode", "Get force game mode"),
    ("serversettings/force_game_mode/set", "Set force game mode"),
    ("serversettings/game_mode", "Get default game mode"),
    ("serversettings/game_mode/set", "Set default game mode"),
    ("serversettings/view_distance", "Get view distance"),
    ("serversettings/view_distance/set", "Set view distance"),
    ("serversettings/simulation_distance", "Get simulation distance"),
    ("serversettings/simulation_distance/set", "Set simulation distance"),
    ("serversettings/accept_transfers", "Get accept transfers"),
    ("serversettings/accept_transfers/set", "Set accept transfers"),
    ("serversettings/status_heartbeat_interval", "Get status heartbeat interval"),
    ("serversettings/status_heartbeat_interval/set", "Set status heartbeat interval"),
    ("serversettings/operator_user_permission_level", "Get operator permission level"),
    ("serversettings/operator_user_permission_level/set", "Set operator permission level"),
    ("serversettings/hide_online_players", "Get hide online players"),
    ("serversettings/hide_online_players/set", "Set hide online players"),
    ("serversettings/status_replies", "Get status replies enabled"),
    ("serversettings/status_replies/set", "Set status replies enabled"),
    ("serversettings/entity_broadcast_range", "Get entity broadcast range percentage"),
    ("serversettings/entity_broadcast_range/set", "Set entity broadcast range percentage"),
    ("gamerules", "Get gamerules"),
    ("gamerules/update", "Update gamerule"),
];

pub fn discovery_response() -> Value {
    let methods: Vec<Value> = INCOMING_RPC_METHODS
        .iter()
        .map(|(name, desc)| json!({ "name": format!("minecraft:{name}"), "description": desc }))
        .collect();
    json!({
        "openrpc": "1.3.2",
        "info": { "title": "Minecraft Server Management Protocol", "version": "2.0.0" },
        "methods": methods,
    })
}

/// Vanilla `JsonRpcNotificationService`: forwards `NotificationManager` events to
/// all connected `ManagementServer` WebSocket clients.
pub struct JsonRpcNotificationService {
    tx: broadcast::Sender<String>,
}

impl JsonRpcNotificationService {
    pub fn new(tx: broadcast::Sender<String>) -> Self {
        Self { tx }
    }
}

impl NotificationService for JsonRpcNotificationService {
    fn on_notification(&self, event: &ServerNotification) {
        if self.tx.receiver_count() > 0 {
            let msg = event.to_jsonrpc_message().to_string();
            let _ = self.tx.send(msg);
        }
    }
}

/// Handle to a running Vanilla 26.3 JSON-RPC `ManagementServer`.
pub struct ManagementServer {
    bound_port: u16,
    security: Arc<SecurityConfig>,
    notify_tx: broadcast::Sender<String>,
    running: Arc<AtomicBool>,
    recent_notifications: Arc<Mutex<Vec<String>>>,
}

/// Builds a `tokio_rustls::TlsAcceptor` from a PEM bundle (`.pem`/`.crt`+key) or PKCS#12 (`.p12`/`.pfx`) keystore.
/// Matches Vanilla `JsonRpcSslContextProvider.createFrom(keystorePath, password)`.
fn build_tls_acceptor(security: &SecurityConfig) -> std::io::Result<tokio_rustls::TlsAcceptor> {
    use rustls_pki_types::pem::PemObject;
    use rustls_pki_types::{CertificateDer, PrivateKeyDer};

    let path = Path::new(security.tls_keystore());
    let raw = std::fs::read(path)?;
    let pem_bytes = if raw.starts_with(b"-----BEGIN") {
        raw
    } else {
        // Binary DER / PKCS#12 keystore: extract PEM cert chain + private key using `openssl pkcs12`.
        let mut child = std::process::Command::new("openssl")
            .args(["pkcs12", "-in"])
            .arg(path)
            .args(["-nodes", "-passin", "stdin"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("PKCS#12 keystore '{}' requires OpenSSL or a PEM bundle: {e}", security.tls_keystore()),
                )
            })?;
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            let _ = writeln!(stdin, "{}", security.tls_keystore_password());
        }
        let output = child.wait_with_output()?;
        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr);
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("failed to unlock PKCS#12 keystore '{}': {}", security.tls_keystore(), err.trim()),
            ));
        }
        output.stdout
    };

    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(&pem_bytes)
        .filter_map(Result::ok)
        .collect();
    if certs.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("no X.509 certificate found in TLS keystore '{}'", security.tls_keystore()),
        ));
    }
    let key = PrivateKeyDer::from_pem_slice(&pem_bytes).map_err(|e| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("no valid private key found in TLS keystore '{}': {e}", security.tls_keystore()),
        )
    })?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("TLS protocol config error: {e}")))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("TLS certificate/key mismatch: {e}")))?;
    Ok(tokio_rustls::TlsAcceptor::from(Arc::new(cfg)))
}

impl ManagementServer {
    /// Binds and starts the JSON-RPC WebSocket server on `host:port`.
    pub async fn start(
        host: &str,
        port: u16,
        security: SecurityConfig,
        rpc_tx: crossbeam_channel::Sender<RpcRequest>,
        wake: crossbeam_channel::Sender<()>,
        running: Arc<AtomicBool>,
    ) -> std::io::Result<Arc<Self>> {
        if let Err(msg) = security.validate_tls() {
            tracing::error!("Management server TLS configuration invalid: {msg}");
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, msg));
        }
        let tls_acceptor = if security.tls_enabled() {
            let acceptor = build_tls_acceptor(&security)?;
            tracing::info!(
                "Management server TLS enabled (rustls) using keystore '{}'",
                security.tls_keystore(),
            );
            Some(acceptor)
        } else {
            None
        };
        let listener = TcpListener::bind((host, port)).await?;
        let bound_port = listener.local_addr()?.port();
        let (notify_tx, _) = broadcast::channel(256);
        let srv = Arc::new(Self {
            bound_port,
            security: Arc::new(security),
            notify_tx: notify_tx.clone(),
            running: running.clone(),
            recent_notifications: Arc::new(Mutex::new(Vec::new())),
        });
        tracing::info!(
            "Json-RPC Management connection listening on {host}:{bound_port} (tls={})",
            tls_acceptor.is_some()
        );

        let sec = srv.security.clone();
        tokio::spawn(async move {
            while running.load(Ordering::Relaxed) {
                let accept = tokio::time::timeout(
                    std::time::Duration::from_millis(200),
                    listener.accept(),
                )
                .await;
                let Ok(Ok((stream, _peer))) = accept else { continue };
                let sec = sec.clone();
                let rpc_tx = rpc_tx.clone();
                let wake = wake.clone();
                let notify_rx = notify_tx.subscribe();
                let run = running.clone();
                let tls = tls_acceptor.clone();
                tokio::spawn(async move {
                    if let Some(acceptor) = tls {
                        match acceptor.accept(stream).await {
                            Ok(tls_stream) => {
                                let _ = handle_ws_client(tls_stream, sec, rpc_tx, wake, notify_rx, run).await;
                            }
                            Err(e) => {
                                tracing::debug!("Management server TLS handshake failed: {e}");
                            }
                        }
                    } else {
                        let _ = handle_ws_client(stream, sec, rpc_tx, wake, notify_rx, run).await;
                    }
                });
            }
        });

        Ok(srv)
    }

    #[inline]
    pub fn port(&self) -> u16 {
        self.bound_port
    }

    #[inline]
    pub fn security(&self) -> &SecurityConfig {
        &self.security
    }

    pub fn notification_service(&self) -> Arc<JsonRpcNotificationService> {
        Arc::new(JsonRpcNotificationService::new(self.notify_tx.clone()))
    }

    pub fn broadcast_raw(&self, json_text: String) {
        self.recent_notifications.lock().push(json_text.clone());
        let _ = self.notify_tx.send(json_text);
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::Relaxed);
    }
}

fn compute_ws_accept(client_key: &str) -> String {
    let mut input = String::with_capacity(client_key.len() + WS_MAGIC_GUID.len());
    input.push_str(client_key.trim());
    input.push_str(WS_MAGIC_GUID);
    let digest = sha1_digest(input.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(digest)
}

async fn write_http_unauthorized<S: tokio::io::AsyncWrite + Unpin>(stream: &mut S, reason: &str) -> std::io::Result<()> {
    let body = format!("{{\"error\":\"Unauthorized\",\"message\":\"{reason}\"}}");
    let resp = format!(
        "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.shutdown().await
}

async fn handle_ws_client<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    mut stream: S,
    security: Arc<SecurityConfig>,
    rpc_tx: crossbeam_channel::Sender<RpcRequest>,
    wake: crossbeam_channel::Sender<()>,
    mut notify_rx: broadcast::Receiver<String>,
    running: Arc<AtomicBool>,
) -> std::io::Result<()> {
    // 1. Read HTTP upgrade request headers
    let mut hdr_buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        hdr_buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = hdr_buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if hdr_buf.len() > MAX_HTTP_HEADER_BYTES {
            return Ok(());
        }
    };
    let req_text = String::from_utf8_lossy(&hdr_buf[..header_end]);
    let mut auth_hdr: Option<String> = None;
    let mut proto_hdr: Option<String> = None;
    let mut origin_hdr: Option<String> = None;
    let mut ws_key: Option<String> = None;

    for line in req_text.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            match key.as_str() {
                "authorization" => auth_hdr = Some(val),
                "sec-websocket-protocol" => proto_hdr = Some(val),
                "origin" => origin_hdr = Some(val),
                "sec-websocket-key" => ws_key = Some(val),
                _ => {}
            }
        }
    }

    // 2. Vanilla AuthenticationHandler security check
    let echo_subproto = match security.check_http_auth(
        auth_hdr.as_deref(),
        proto_hdr.as_deref(),
        origin_hdr.as_deref(),
    ) {
        Ok(echo) => echo,
        Err(reason) => {
            write_http_unauthorized(&mut stream, reason).await?;
            return Ok(());
        }
    };

    let Some(client_key) = ws_key else {
        stream
            .write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n")
            .await?;
        return Ok(());
    };

    // 3. Complete RFC 6455 WebSocket Upgrade
    let accept = compute_ws_accept(&client_key);
    let mut resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n"
    );
    if echo_subproto {
        resp.push_str("Sec-WebSocket-Protocol: minecraft-v1\r\n");
    }
    resp.push_str("\r\n");
    stream.write_all(resp.as_bytes()).await?;

    let mut leftover = hdr_buf[header_end..].to_vec();

    // 4. WebSocket frame loop (JSON-RPC 2.0 requests + broadcast notifications)
    while running.load(Ordering::Relaxed) {
        tokio::select! {
            notif = notify_rx.recv() => {
                if let Ok(text) = notif {
                    write_ws_frame(&mut stream, 0x1, text.as_bytes()).await?;
                }
            }
            frame = read_ws_frame(&mut stream, &mut leftover) => {
                let Ok(Some((opcode, payload))) = frame else { break };
                match opcode {
                    0x1 => {
                        let text = String::from_utf8_lossy(&payload);
                        if let Some(reply_json) = dispatch_jsonrpc(&text, &rpc_tx, &wake).await {
                            write_ws_frame(&mut stream, 0x1, reply_json.as_bytes()).await?;
                        }
                    }
                    0x8 => {
                        let _ = write_ws_frame(&mut stream, 0x8, &[]).await;
                        break;
                    }
                    0x9 => {
                        write_ws_frame(&mut stream, 0xA, &payload).await?;
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

async fn dispatch_jsonrpc(
    raw: &str,
    rpc_tx: &crossbeam_channel::Sender<RpcRequest>,
    wake: &crossbeam_channel::Sender<()>,
) -> Option<String> {
    let val: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(e) => {
            return Some(
                json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": error_code::PARSE_ERROR, "message": "Parse error", "data": e.to_string() }
                })
                .to_string(),
            );
        }
    };
    let Some(obj) = val.as_object() else {
        return Some(
            json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": error_code::INVALID_REQUEST, "message": "Invalid Request" }
            })
            .to_string(),
        );
    };
    let id = obj.get("id").cloned();
    let Some(method_raw) = obj.get("method").and_then(Value::as_str) else {
        return id.map(|id| {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": error_code::INVALID_REQUEST, "message": "Invalid Request" }
            })
            .to_string()
        });
    };
    let method = method_raw.strip_prefix("minecraft:").unwrap_or(method_raw);
    let params = obj.get("params").cloned().unwrap_or(Value::Null);

    // `rpc.discover` runs directly off-main-thread (`IncomingRpcMethods.bootstrap`).
    if method == "rpc.discover" {
        return id.map(|id| json!({ "jsonrpc": "2.0", "id": id, "result": discovery_response() }).to_string());
    }

    if !INCOMING_RPC_METHODS.iter().any(|(name, _)| *name == method) {
        return id.map(|id| {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": error_code::METHOD_NOT_FOUND, "message": "Method not found", "data": method_raw }
            })
            .to_string()
        });
    }

    let (reply_tx, reply_rx) = oneshot::channel();
    if rpc_tx
        .send(RpcRequest { method: method.to_string(), params, reply: reply_tx })
        .is_err()
    {
        return id.map(|id| {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": error_code::INTERNAL_ERROR, "message": "Internal error" }
            })
            .to_string()
        });
    }
    let _ = wake.try_send(());

    let res = tokio::time::timeout(std::time::Duration::from_secs(5), reply_rx).await;
    id.map(|id| match res {
        Ok(Ok(Ok(result))) => json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string(),
        Ok(Ok(Err((code, msg)))) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } }).to_string()
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": error_code::INTERNAL_ERROR, "message": "Internal error" }
        })
        .to_string(),
    })
}

async fn read_exact_buffered<S: tokio::io::AsyncRead + Unpin>(
    stream: &mut S,
    leftover: &mut Vec<u8>,
    out: &mut [u8],
) -> std::io::Result<bool> {
    let mut filled = 0usize;
    if !leftover.is_empty() {
        let take = leftover.len().min(out.len());
        out[..take].copy_from_slice(&leftover[..take]);
        leftover.drain(..take);
        filled += take;
    }
    while filled < out.len() {
        let n = stream.read(&mut out[filled..]).await?;
        if n == 0 {
            return Ok(false);
        }
        filled += n;
    }
    Ok(true)
}

async fn read_ws_frame<S: tokio::io::AsyncRead + Unpin>(
    stream: &mut S,
    leftover: &mut Vec<u8>,
) -> std::io::Result<Option<(u8, Vec<u8>)>> {
    let mut hdr = [0u8; 2];
    if !read_exact_buffered(stream, leftover, &mut hdr).await? {
        return Ok(None);
    }
    let opcode = hdr[0] & 0x0F;
    let masked = (hdr[1] & 0x80) != 0;
    let len7 = (hdr[1] & 0x7F) as u64;
    let payload_len = match len7 {
        0..=125 => len7 as usize,
        126 => {
            let mut b = [0u8; 2];
            if !read_exact_buffered(stream, leftover, &mut b).await? {
                return Ok(None);
            }
            u16::from_be_bytes(b) as usize
        }
        _ => {
            let mut b = [0u8; 8];
            if !read_exact_buffered(stream, leftover, &mut b).await? {
                return Ok(None);
            }
            u64::from_be_bytes(b) as usize
        }
    };
    if payload_len > MAX_WS_PAYLOAD_BYTES {
        return Ok(None);
    }
    let mut mask_key = [0u8; 4];
    if masked && !read_exact_buffered(stream, leftover, &mut mask_key).await? {
        return Ok(None);
    }
    let mut payload = vec![0u8; payload_len];
    if payload_len > 0 && !read_exact_buffered(stream, leftover, &mut payload).await? {
        return Ok(None);
    }
    if masked {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask_key[i & 3];
        }
    }
    Ok(Some((opcode, payload)))
}

async fn write_ws_frame<S: tokio::io::AsyncWrite + Unpin>(stream: &mut S, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut frame = Vec::with_capacity(payload.len() + 10);
    frame.push(0x80 | (opcode & 0x0F));
    if payload.len() < 126 {
        frame.push(payload.len() as u8);
    } else if payload.len() <= u16::MAX as usize {
        frame.push(126);
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    frame.extend_from_slice(payload);
    stream.write_all(&frame).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::services::notifications::{NotificationManager, PlayerRef};

    #[tokio::test]
    async fn management_server_enforces_bearer_origin_and_handles_rpc_and_notifications() {
        let secret = "super-secret-token-26-3-management-key00".to_string();
        let sec = SecurityConfig::new(secret.clone(), "https://allowed.example", false, String::new());
        let (rpc_tx, rpc_rx) = crossbeam_channel::unbounded();
        let (wake_tx, _wake_rx) = crossbeam_channel::bounded(1);
        let running = Arc::new(AtomicBool::new(true));

        let srv = ManagementServer::start("127.0.0.1", 0, sec, rpc_tx, wake_tx, running.clone())
            .await
            .expect("management server started");
        let port = srv.port();

        // 1. Missing auth -> HTTP 401 Unauthorized
        let mut unauth = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        unauth
            .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n")
            .await
            .unwrap();
        let mut resp = vec![0u8; 512];
        let n = unauth.read(&mut resp).await.unwrap();
        let resp_str = String::from_utf8_lossy(&resp[..n]);
        assert!(resp_str.starts_with("HTTP/1.1 401 Unauthorized"));
        assert!(resp_str.contains("Missing API key"));

        // 2. Subprotocol auth with disallowed origin -> HTTP 401 Origin Not Allowed
        let mut bad_origin = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let req = format!(
            "GET / HTTP/1.1\r\nHost: localhost\r\nOrigin: https://evil.example\r\nSec-WebSocket-Protocol: minecraft-v1,{secret}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        bad_origin.write_all(req.as_bytes()).await.unwrap();
        let n = bad_origin.read(&mut resp).await.unwrap();
        assert!(String::from_utf8_lossy(&resp[..n]).contains("Origin Not Allowed"));

        // 3. Valid Bearer auth -> HTTP 101 + JSON-RPC 2.0 rpc.discover + server/status + Notification
        let mut cli = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let req = format!(
            "GET / HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {secret}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        cli.write_all(req.as_bytes()).await.unwrap();
        let mut hdr = vec![0u8; 512];
        let n = cli.read(&mut hdr).await.unwrap();
        let hstr = String::from_utf8_lossy(&hdr[..n]);
        assert!(hstr.starts_with("HTTP/1.1 101 Switching Protocols"));
        assert!(hstr.contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo=")); // RFC 6455 test vector

        // Send masked client WebSocket text frame: rpc.discover
        let discover_req = r#"{"jsonrpc":"2.0","id":1,"method":"rpc.discover"}"#;
        send_masked_ws_text(&mut cli, discover_req).await;
        let mut leftover = Vec::new();
        let (op, body) = read_ws_frame(&mut cli, &mut leftover).await.unwrap().unwrap();
        assert_eq!(op, 0x1);
        let parsed: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed["id"], 1);
        assert_eq!(parsed["result"]["openrpc"], "1.3.2");

        // Send server/status and respond from mock game loop (poll non-blockingly on single-threaded tokio test runtime)
        let status_req = r#"{"jsonrpc":"2.0","id":2,"method":"minecraft:server/status"}"#;
        send_masked_ws_text(&mut cli, status_req).await;
        let rpc = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if let Ok(req) = rpc_rx.try_recv() {
                    return req;
                }
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("expected server/status rpc request");
        assert_eq!(rpc.method, "server/status");
        let _ = rpc.reply.send(Ok(json!({ "started": true, "players": [] })));
        let (_, body) = read_ws_frame(&mut cli, &mut leftover).await.unwrap().unwrap();
        let parsed: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(parsed["id"], 2);
        assert_eq!(parsed["result"]["started"], true);

        // Emit notification through NotificationManager -> JsonRpcNotificationService -> client
        let mut mgr = NotificationManager::new();
        mgr.register_service(srv.notification_service());
        mgr.emit(ServerNotification::PlayerJoined(PlayerRef {
            id: uuid::Uuid::nil(),
            name: "Alex".into(),
        }));
        let (_, notif_body) = read_ws_frame(&mut cli, &mut leftover).await.unwrap().unwrap();
        let notif: Value = serde_json::from_slice(&notif_body).unwrap();
        assert_eq!(notif["method"], "minecraft:notification/players/joined");
        assert_eq!(notif["params"][0]["name"], "Alex");

        srv.stop();
    }

    async fn send_masked_ws_text(stream: &mut TcpStream, text: &str) {
        let mask = [0x12u8, 0x34, 0x56, 0x78];
        let bytes = text.as_bytes();
        let mut frame = Vec::with_capacity(bytes.len() + 8);
        frame.push(0x81);
        frame.push(0x80 | (bytes.len() as u8));
        frame.extend_from_slice(&mask);
        for (i, &b) in bytes.iter().enumerate() {
            frame.push(b ^ mask[i & 3]);
        }
        stream.write_all(&frame).await.unwrap();
    }

    struct MockBackend {
        settings: ServerSettingsSnapshot,
        allowlist: Vec<PlayerRef>,
        bans: Vec<UserBanRef>,
        ip_bans: Vec<IpBanRef>,
        ops: Vec<OperatorRef>,
        rules: Vec<GameRuleEntry>,
        saved: bool,
        stopped: bool,
        last_sys_msg: Option<String>,
    }

    impl Default for MockBackend {
        fn default() -> Self {
            Self {
                settings: ServerSettingsSnapshot {
                    autosave: true,
                    difficulty: "easy".into(),
                    enforce_allowlist: false,
                    use_allowlist: false,
                    max_players: 20,
                    pause_when_empty_seconds: 60,
                    player_idle_timeout: 0,
                    allow_flight: false,
                    motd: "A Minecraft Server".into(),
                    spawn_protection_radius: 16,
                    force_game_mode: false,
                    game_mode: "survival".into(),
                    view_distance: 10,
                    simulation_distance: 10,
                    accept_transfers: false,
                    status_heartbeat_interval: 0,
                    operator_user_permission_level: 4,
                    hide_online_players: false,
                    status_replies: true,
                    entity_broadcast_range: 100,
                },
                allowlist: Vec::new(),
                bans: Vec::new(),
                ip_bans: Vec::new(),
                ops: Vec::new(),
                rules: vec![GameRuleEntry {
                    key: "minecraft:do_daylight_cycle".into(),
                    value: "true".into(),
                    rule_type: "boolean",
                }],
                saved: false,
                stopped: false,
                last_sys_msg: None,
            }
        }
    }

    impl RpcBackend for MockBackend {
        fn server_status(&self) -> ServerStatusInfo {
            ServerStatusInfo {
                started: true,
                players: Vec::new(),
                version_name: "26.3".into(),
                protocol: 777,
            }
        }
        fn online_players(&self) -> Vec<PlayerRef> { Vec::new() }
        fn kick_players(&mut self, targets: Vec<KickTarget>) -> Vec<PlayerRef> {
            targets
                .into_iter()
                .map(|t| PlayerRef {
                    id: t.player.id.unwrap_or_else(Uuid::nil),
                    name: t.player.name.unwrap_or_else(|| "kicked".into()),
                })
                .collect()
        }
        fn save_server(&mut self, _flush: bool) -> bool { self.saved = true; true }
        fn stop_server(&mut self) -> bool { self.stopped = true; true }
        fn send_system_message(&mut self, msg: SystemMessageInput) -> bool {
            self.last_sys_msg = Some(msg.message);
            true
        }
        fn allowlist(&self) -> Vec<PlayerRef> { self.allowlist.clone() }
        fn mutate_allowlist(&mut self, op: ListOp<PlayerSelector>) -> Vec<PlayerRef> {
            match op {
                ListOp::Clear => self.allowlist.clear(),
                ListOp::Set(v) | ListOp::Add(v) => {
                    for p in v {
                        self.allowlist.push(PlayerRef {
                            id: p.id.unwrap_or_else(Uuid::nil),
                            name: p.name.unwrap_or_default(),
                        });
                    }
                }
                ListOp::Remove(v) => {
                    for p in v {
                        self.allowlist.retain(|e| Some(&e.name) != p.name.as_ref());
                    }
                }
            }
            self.allowlist.clone()
        }
        fn bans(&self) -> Vec<UserBanRef> { self.bans.clone() }
        fn mutate_bans(&mut self, op: ListOp<BanInput, PlayerSelector>) -> Vec<UserBanRef> {
            match op {
                ListOp::Clear => self.bans.clear(),
                ListOp::Set(v) | ListOp::Add(v) => {
                    for b in v {
                        self.bans.push(UserBanRef {
                            player: PlayerRef {
                                id: b.player.id.unwrap_or_else(Uuid::nil),
                                name: b.player.name.unwrap_or_default(),
                            },
                            reason: b.reason,
                            source: b.source.unwrap_or_else(|| "Management server".into()),
                            expires: b.expires,
                        });
                    }
                }
                ListOp::Remove(_) => self.bans.clear(),
            }
            self.bans.clone()
        }
        fn ip_bans(&self) -> Vec<IpBanRef> { self.ip_bans.clone() }
        fn mutate_ip_bans(&mut self, op: ListOp<IpBanInput, String>) -> Vec<IpBanRef> {
            match op {
                ListOp::Clear => self.ip_bans.clear(),
                ListOp::Set(v) | ListOp::Add(v) => {
                    for b in v {
                        if let Some(ip) = b.ip {
                            self.ip_bans.push(IpBanRef {
                                ip,
                                reason: b.reason,
                                source: b.source.unwrap_or_else(|| "Management server".into()),
                                expires: b.expires,
                            });
                        }
                    }
                }
                ListOp::Remove(ips) => self.ip_bans.retain(|e| !ips.contains(&e.ip)),
            }
            self.ip_bans.clone()
        }
        fn operators(&self) -> Vec<OperatorRef> { self.ops.clone() }
        fn mutate_operators(&mut self, op: ListOp<OperatorInput, PlayerSelector>) -> Vec<OperatorRef> {
            match op {
                ListOp::Clear => self.ops.clear(),
                ListOp::Set(v) | ListOp::Add(v) => {
                    for o in v {
                        self.ops.push(OperatorRef {
                            player: PlayerRef {
                                id: o.player.id.unwrap_or_else(Uuid::nil),
                                name: o.player.name.unwrap_or_default(),
                            },
                            permission_level: o.permission_level.unwrap_or(4),
                            bypasses_player_limit: o.bypasses_player_limit.unwrap_or(false),
                        });
                    }
                }
                ListOp::Remove(_) => self.ops.clear(),
            }
            self.ops.clone()
        }
        fn settings_snapshot(&self) -> ServerSettingsSnapshot { self.settings.clone() }
        fn apply_setting(&mut self, update: ServerSettingUpdate) -> Result<ServerSettingsSnapshot, String> {
            match update {
                ServerSettingUpdate::Autosave(v) => self.settings.autosave = v,
                ServerSettingUpdate::Difficulty(v) => self.settings.difficulty = v,
                ServerSettingUpdate::EnforceAllowlist(v) => self.settings.enforce_allowlist = v,
                ServerSettingUpdate::UseAllowlist(v) => self.settings.use_allowlist = v,
                ServerSettingUpdate::MaxPlayers(v) => self.settings.max_players = v,
                ServerSettingUpdate::PauseWhenEmptySeconds(v) => self.settings.pause_when_empty_seconds = v,
                ServerSettingUpdate::PlayerIdleTimeout(v) => self.settings.player_idle_timeout = v,
                ServerSettingUpdate::AllowFlight(v) => self.settings.allow_flight = v,
                ServerSettingUpdate::Motd(v) => self.settings.motd = v,
                ServerSettingUpdate::SpawnProtectionRadius(v) => self.settings.spawn_protection_radius = v,
                ServerSettingUpdate::ForceGameMode(v) => self.settings.force_game_mode = v,
                ServerSettingUpdate::GameMode(v) => self.settings.game_mode = v,
                ServerSettingUpdate::ViewDistance(v) => self.settings.view_distance = v,
                ServerSettingUpdate::SimulationDistance(v) => self.settings.simulation_distance = v,
                ServerSettingUpdate::AcceptTransfers(v) => self.settings.accept_transfers = v,
                ServerSettingUpdate::StatusHeartbeatInterval(v) => self.settings.status_heartbeat_interval = v,
                ServerSettingUpdate::OperatorUserPermissionLevel(v) => self.settings.operator_user_permission_level = v,
                ServerSettingUpdate::HideOnlinePlayers(v) => self.settings.hide_online_players = v,
                ServerSettingUpdate::StatusReplies(v) => self.settings.status_replies = v,
                ServerSettingUpdate::EntityBroadcastRange(v) => self.settings.entity_broadcast_range = v,
            }
            Ok(self.settings.clone())
        }
        fn game_rules(&self) -> Vec<GameRuleEntry> { self.rules.clone() }
        fn update_game_rule(&mut self, key: &str, value: &str) -> Result<GameRuleEntry, String> {
            let entry = GameRuleEntry {
                key: key.to_string(),
                value: value.to_string(),
                rule_type: "boolean",
            };
            self.rules = vec![entry.clone()];
            Ok(entry)
        }
    }

    #[test]
    fn all_advertised_rpc_methods_dispatch_cleanly_and_tls_validation_enforces_keystore() {
        let mut backend = MockBackend::default();
        let sample_params = |m: &str| -> Value {
            match m {
                "allowlist/set" => json!({"players": [{"name": "Steve"}]}),
                "allowlist/add" => json!({"add": [{"name": "Alex"}]}),
                "allowlist/remove" => json!({"remove": [{"name": "Alex"}]}),
                "bans/set" => json!({"bans": [{"player": {"name": "Griefer"}, "reason": "bad"}]}),
                "bans/add" => json!({"add": [{"player": {"name": "Griefer2"}}]}),
                "bans/remove" => json!({"remove": [{"name": "Griefer"}]}),
                "ip_bans/set" => json!({"banlist": [{"ip": "198.51.100.1"}]}),
                "ip_bans/add" => json!({"add": [{"ip": "198.51.100.2", "reason": "spam"}]}),
                "ip_bans/remove" => json!({"ip": ["198.51.100.2"]}),
                "players/kick" => json!({"kick": [{"player": {"name": "Steve"}, "message": "bye"}]}),
                "operators/set" => json!({"operators": [{"player": {"name": "Admin"}, "permissionLevel": 4}]}),
                "operators/add" => json!({"add": [{"player": {"name": "Mod"}, "permissionLevel": 2}]}),
                "operators/remove" => json!({"remove": [{"name": "Mod"}]}),
                "server/save" => json!({"flush": true}),
                "server/system_message" => json!({"message": {"message": "hello", "overlay": false}}),
                "serversettings/autosave/set" => json!({"enable": false}),
                "serversettings/difficulty/set" => json!({"difficulty": "hard"}),
                "serversettings/enforce_allowlist/set" => json!({"enforce": true}),
                "serversettings/use_allowlist/set" => json!({"use": true}),
                "serversettings/max_players/set" => json!({"max": 42}),
                "serversettings/pause_when_empty_seconds/set" => json!({"seconds": 30}),
                "serversettings/player_idle_timeout/set" => json!({"seconds": 15}),
                "serversettings/allow_flight/set" => json!({"allow": true}),
                "serversettings/motd/set" => json!({"message": "New MOTD"}),
                "serversettings/spawn_protection_radius/set" => json!({"radius": 8}),
                "serversettings/force_game_mode/set" => json!({"force": true}),
                "serversettings/game_mode/set" => json!({"mode": "creative"}),
                "serversettings/view_distance/set" => json!({"distance": 12}),
                "serversettings/simulation_distance/set" => json!({"distance": 8}),
                "serversettings/accept_transfers/set" => json!({"accept": true}),
                "serversettings/status_heartbeat_interval/set" => json!({"seconds": 10}),
                "serversettings/operator_user_permission_level/set" => json!({"level": 3}),
                "serversettings/hide_online_players/set" => json!({"hide": true}),
                "serversettings/status_replies/set" => json!({"enable": false}),
                "serversettings/entity_broadcast_range/set" => json!({"percentage_points": 125}),
                "gamerules/update" => json!({"gamerule": {"key": "minecraft:do_daylight_cycle", "value": false}}),
                _ => Value::Null,
            }
        };

        for &(method, _) in INCOMING_RPC_METHODS {
            let action = parse_rpc_action(method, &sample_params(method))
                .unwrap_or_else(|e| panic!("failed to parse {method}: {e:?}"));
            let val = execute_rpc_action(action, &mut backend)
                .unwrap_or_else(|e| panic!("failed to execute {method}: {e:?}"));
            assert!(!val.is_null(), "method {method} returned null");
        }
        assert_eq!(backend.settings.difficulty, "hard");
        assert_eq!(backend.settings.max_players, 42);
        assert_eq!(backend.settings.game_mode, "creative");
        assert_eq!(backend.settings.entity_broadcast_range, 125);
        assert!(backend.saved && backend.stopped);

        // TLS validation: enabled with empty/missing keystore must fail; disabled succeeds; valid file succeeds
        let bad_empty = SecurityConfig::new_with_tls_password("k".into(), "", true, String::new(), "pw".into());
        assert!(bad_empty.validate_tls().is_err());

        let bad_missing = SecurityConfig::new_with_tls_password(
            "k".into(),
            "",
            true,
            "nonexistent_keystore_file_12345.p12".into(),
            "pw".into(),
        );
        assert!(bad_missing.validate_tls().is_err());

        let tmp = std::env::temp_dir().join(format!("rine_tls_ks_{}.p12", std::process::id()));
        std::fs::write(&tmp, b"dummy").unwrap();
        let good_tls = SecurityConfig::new_with_tls_password(
            "k".into(),
            "",
            true,
            tmp.to_string_lossy().into_owned(),
            "topsecret".into(),
        );
        assert_eq!(good_tls.tls_keystore_password(), "topsecret");
        assert!(good_tls.validate_tls().is_ok());
        let _ = std::fs::remove_file(&tmp);
    }
}
