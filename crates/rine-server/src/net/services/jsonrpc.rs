//! Vanilla 26.3 JSON-RPC Management Server (`net.minecraft.server.jsonrpc.*`):
//! - RFC 6455 WebSocket server over `tokio::net::TcpListener` (optional TLS config)
//! - Constant-time Bearer token & `Sec-WebSocket-Protocol: minecraft-v1,<secret>`
//!   + `Origin` allowlist authentication (`AuthenticationHandler`)
//! - JSON-RPC 2.0 request dispatch for Vanilla `IncomingRpcMethods` (`rpc.discover`,
//!   `server/*`, `players*`, `allowlist*`, `bans*`, `ip_bans*`, `operators*`,
//!   `serversettings/*`, `gamerules*`)
//! - `JsonRpcNotificationService` broadcasting all 20 `OutgoingRpcMethods`
//!   notifications (including periodic `status_heartbeat`).

use crate::net::services::notifications::{NotificationService, ServerNotification};
use base64::Engine;
use parking_lot::Mutex;
use rand::Rng;
use rine_protocol::crypt::sha1_digest;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, oneshot};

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
}

impl SecurityConfig {
    pub fn new(
        secret_key: String,
        allowed_origins_csv: &str,
        tls_enabled: bool,
        tls_keystore: String,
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
        Self { secret_key: secret, allowed_origins, tls_enabled, tls_keystore }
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
        if security.tls_enabled() && !security.tls_keystore().is_empty() {
            tracing::info!(
                "Management server TLS keystore configured at '{}' (plain WS listener active unless external TLS terminator wraps socket)",
                security.tls_keystore()
            );
        }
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
        tracing::info!("Json-RPC Management connection listening on {host}:{bound_port}");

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
                tokio::spawn(async move {
                    let _ = handle_ws_client(stream, sec, rpc_tx, wake, notify_rx, run).await;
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

async fn write_http_unauthorized(stream: &mut TcpStream, reason: &str) -> std::io::Result<()> {
    let body = format!("{{\"error\":\"Unauthorized\",\"message\":\"{reason}\"}}");
    let resp = format!(
        "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.shutdown().await
}

async fn handle_ws_client(
    mut stream: TcpStream,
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

async fn read_exact_buffered(
    stream: &mut TcpStream,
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

async fn read_ws_frame(
    stream: &mut TcpStream,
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

async fn write_ws_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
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
}
