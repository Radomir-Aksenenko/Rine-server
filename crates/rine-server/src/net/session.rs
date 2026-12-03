//! Connection session helpers used by the network layer:
//! - Wall-clock [`KeepAliveTimer`] matching `ServerCommonPacketListenerImpl.keepConnectionAlive`.
//! - [`PendingLogins`] registry guarding concurrent duplicate logins in login/configuration.
//! - [`CookieSession`] for login/configuration cookie request/response exchange.
//! - [`PluginChannels`] for `minecraft:register` / `minecraft:unregister` / custom payloads.
//! - [`PingTracker`] for `cfg/C ping` <-> `cfg/S pong` ID tracking.
//! - [`ResourcePackSpec`] & [`ResourcePackAction`] for strict SHA-1, JSON prompts, multi-pack queue.
//! - [`CodeOfConductStore`] for `codeofconduct/<locale>.txt` loading with `en_us.txt` fallback.

use crate::config::{Config, ResourcePackEntry};
use crate::net::status::parse_text_or_plain;
use crate::out::{KnownLinkType, ServerLink};
use ahash::{AHashMap, AHashSet};
use bytes::{Bytes, BytesMut};
use parking_lot::Mutex;
use rine_protocol::frame::{encode_frame, packet};
use rine_protocol::ids::config as cfg_id;
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use rine_protocol::Writer;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use uuid::Uuid;

/// Vanilla `ServerCommonPacketListenerImpl.LATENCY_CHECK_INTERVAL = 15000ms`.
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
const MAX_REGISTERED_CHANNELS: usize = 128;

// ---------------------------------------------------------------------------
// Wall-clock KeepAlive timer
// ---------------------------------------------------------------------------

/// Result of polling [`KeepAliveTimer`] against the current wall-clock time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepAliveAction {
    /// No keep-alive action required yet.
    None,
    /// Send `ClientboundKeepAlivePacket(id)` now.
    Send(i64),
    /// Previous keep-alive went unanswered for a full interval — kick with `disconnect.timeout`.
    Timeout,
}

/// Wall-clock keep-alive state machine matching vanilla
/// `ServerCommonPacketListenerImpl.keepConnectionAlive` & `handleKeepAlive`.
///
/// Uses `std::time::Instant` rather than game tick counts, so `/tick rate 1`
/// or `/tick freeze` never stalls keep-alive heartbeats or triggers false timeouts.
pub struct KeepAliveTimer {
    last_time: Instant,
    pending: bool,
    challenge: i64,
    latency_ms: i32,
    next_id: i64,
}

impl KeepAliveTimer {
    pub fn new(now: Instant) -> Self {
        Self {
            last_time: now,
            pending: false,
            challenge: 0,
            latency_ms: 0,
            next_id: 1,
        }
    }

    #[inline]
    pub fn latency_ms(&self) -> i32 {
        self.latency_ms
    }

    #[inline]
    pub fn is_pending(&self) -> bool {
        self.pending
    }

    /// Returns the next wall-clock deadline when `poll()` will have work to do.
    #[inline]
    pub fn next_deadline(&self) -> Instant {
        self.last_time + KEEPALIVE_INTERVAL
    }

    /// Vanilla `ServerCommonPacketListenerImpl.keepConnectionAlive`.
    pub fn poll(&mut self, now: Instant) -> KeepAliveAction {
        if now.saturating_duration_since(self.last_time) < KEEPALIVE_INTERVAL {
            return KeepAliveAction::None;
        }
        if self.pending {
            return KeepAliveAction::Timeout;
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.pending = true;
        self.last_time = now;
        self.challenge = id;
        KeepAliveAction::Send(id)
    }

    /// Vanilla `ServerCommonPacketListenerImpl.handleKeepAlive`.
    /// Returns `true` if `id` matched the pending challenge, `false` when the
    /// client should be disconnected with `disconnect.timeout`.
    pub fn on_response(&mut self, id: i64, now: Instant) -> bool {
        if self.pending && self.challenge == id {
            let rtt = now.saturating_duration_since(self.last_time).as_millis() as i32;
            self.latency_ms = if self.latency_ms == 0 { rtt } else { (self.latency_ms * 3 + rtt) / 4 };
            self.pending = false;
            true
        } else {
            false
        }
    }
}

// ---------------------------------------------------------------------------
// Pending-login duplicate UUID/username guard
// ---------------------------------------------------------------------------

struct PendingEntry {
    token: u64,
    lower_name: String,
    cancel: Option<oneshot::Sender<()>>,
}

/// Tracks connections that have completed login authentication and are in
/// login/configuration before being inserted into `Game.players`.
#[derive(Default)]
pub struct PendingLogins {
    inner: Mutex<AHashMap<Uuid, PendingEntry>>,
    next_token: AtomicU64,
}

impl PendingLogins {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Registers a pending login and cancels any conflicting earlier pending login.
    pub fn register(
        self: &Arc<Self>,
        uuid: Uuid,
        name: &str,
        match_name: bool,
    ) -> (oneshot::Receiver<()>, PendingLoginGuard) {
        let token = self.next_token.fetch_add(1, Ordering::Relaxed) + 1;
        let lower = name.to_ascii_lowercase();
        let (tx, rx) = oneshot::channel();

        let mut to_cancel: Vec<oneshot::Sender<()>> = Vec::new();
        {
            let mut map = self.inner.lock();
            if let Some(prev) = map.remove(&uuid) {
                if let Some(c) = prev.cancel {
                    to_cancel.push(c);
                }
            }
            if match_name {
                let dup_uuids: Vec<Uuid> = map
                    .iter()
                    .filter(|(_, e)| e.lower_name == lower)
                    .map(|(&u, _)| u)
                    .collect();
                for dup in dup_uuids {
                    if let Some(prev) = map.remove(&dup) {
                        if let Some(c) = prev.cancel {
                            to_cancel.push(c);
                        }
                    }
                }
            }
            map.insert(uuid, PendingEntry { token, lower_name: lower, cancel: Some(tx) });
        }
        for c in to_cancel {
            let _ = c.send(());
        }

        (
            rx,
            PendingLoginGuard {
                registry: Arc::clone(self),
                uuid,
                token,
                active: true,
            },
        )
    }

    fn unregister(&self, uuid: Uuid, token: u64) {
        let mut map = self.inner.lock();
        if map.get(&uuid).is_some_and(|e| e.token == token) {
            map.remove(&uuid);
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.inner.lock().len()
    }
}

/// RAII guard that removes a connection from [`PendingLogins`] on drop.
pub struct PendingLoginGuard {
    registry: Arc<PendingLogins>,
    uuid: Uuid,
    token: u64,
    active: bool,
}

impl PendingLoginGuard {
    pub fn release(mut self) {
        if self.active {
            self.active = false;
            self.registry.unregister(self.uuid, self.token);
        }
    }
}

impl Drop for PendingLoginGuard {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            self.registry.unregister(self.uuid, self.token);
        }
    }
}

// ---------------------------------------------------------------------------
// Cookies (Login & Configuration)
// ---------------------------------------------------------------------------

/// Tracks outstanding cookie requests and received cookie responses for a single
/// connection. Unsolicited responses return `false` so the caller disconnects
/// with `multiplayer.disconnect.unexpected_query_response`.
#[derive(Default)]
pub struct CookieSession {
    pending: AHashSet<String>,
    received: Vec<(String, Option<Vec<u8>>)>,
}

impl CookieSession {
    pub fn request(&mut self, key: impl Into<String>) {
        self.pending.insert(key.into());
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Processes an inbound `ServerboundCookieResponsePacket`.
    /// Returns `false` if `key` was not requested (vanilla kicks with `unexpected_query_response`).
    pub fn handle_response(&mut self, key: &str, payload: Option<Vec<u8>>) -> bool {
        if self.pending.remove(key) {
            self.received.push((key.to_string(), payload));
            true
        } else {
            false
        }
    }

    pub fn into_received(self) -> Vec<(String, Option<Vec<u8>>)> {
        self.received
    }
}

// ---------------------------------------------------------------------------
// Plugin channels (`minecraft:register` / `minecraft:unregister` / custom)
// ---------------------------------------------------------------------------

/// Tracks registered plugin messaging channels and received custom payloads
/// during the configuration phase.
#[derive(Default)]
pub struct PluginChannels {
    registered: Vec<String>,
    payloads: Vec<(String, Vec<u8>)>,
}

impl PluginChannels {
    /// Parses NUL-delimited ASCII channel names from `minecraft:register`.
    pub fn handle_register(&mut self, data: &[u8]) {
        for part in data.split(|&b| b == 0) {
            if part.is_empty() || self.registered.len() >= MAX_REGISTERED_CHANNELS {
                continue;
            }
            if let Ok(ch) = std::str::from_utf8(part) {
                if is_valid_channel_id(ch) && !self.registered.iter().any(|existing| existing == ch) {
                    self.registered.push(ch.to_string());
                }
            }
        }
    }

    /// Parses NUL-delimited ASCII channel names from `minecraft:unregister`.
    pub fn handle_unregister(&mut self, data: &[u8]) {
        for part in data.split(|&b| b == 0) {
            if part.is_empty() {
                continue;
            }
            if let Ok(ch) = std::str::from_utf8(part) {
                self.registered.retain(|existing| existing != ch);
            }
        }
    }

    pub fn record_payload(&mut self, channel: String, data: Vec<u8>) {
        self.payloads.push((channel, data));
    }

    pub fn registered(&self) -> &[String] {
        &self.registered
    }

    pub fn payloads(&self) -> &[(String, Vec<u8>)] {
        &self.payloads
    }

    pub fn into_parts(self) -> (Vec<String>, Vec<(String, Vec<u8>)>) {
        (self.registered, self.payloads)
    }
}

fn is_valid_channel_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-' | b'.' | b'/'))
}

/// Encodes channel names as NUL-delimited ASCII for `minecraft:register` / `unregister`.
pub fn encode_channel_list(channels: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, ch) in channels.iter().enumerate() {
        if i > 0 {
            out.push(0);
        }
        out.extend_from_slice(ch.as_bytes());
    }
    out
}

// ---------------------------------------------------------------------------
// Configuration Ping/Pong tracker
// ---------------------------------------------------------------------------

/// Tracks `ClientboundPingPacket(i32)` <-> `ServerboundPongPacket(i32)` IDs.
#[derive(Default)]
pub struct PingTracker {
    pending: AHashMap<i32, Instant>,
    acked: Vec<i32>,
}

impl PingTracker {
    pub fn record_sent(&mut self, id: i32, now: Instant) {
        self.pending.insert(id, now);
    }

    pub fn on_pong(&mut self, id: i32) -> bool {
        if self.pending.remove(&id).is_some() {
            self.acked.push(id);
            true
        } else {
            false
        }
    }

    pub fn acked_ids(&self) -> &[i32] {
        &self.acked
    }
}

// ---------------------------------------------------------------------------
// Resource packs (strict 40-hex SHA-1, JSON prompt, multi-pack queue, Action)
// ---------------------------------------------------------------------------

/// Vanilla `DedicatedServerProperties.SHA1 = Pattern.compile("^[a-fA-F0-9]{40}$")`.
#[inline]
pub fn is_valid_sha1(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Vanilla `ServerboundResourcePackPacket.Action` ordinals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum ResourcePackAction {
    SuccessfullyLoaded = 0,
    Declined = 1,
    FailedDownload = 2,
    Accepted = 3,
    Downloaded = 4,
    InvalidUrl = 5,
    FailedReload = 6,
    Discarded = 7,
}

impl ResourcePackAction {
    pub fn from_ordinal(ord: i32) -> Option<Self> {
        match ord {
            0 => Some(Self::SuccessfullyLoaded),
            1 => Some(Self::Declined),
            2 => Some(Self::FailedDownload),
            3 => Some(Self::Accepted),
            4 => Some(Self::Downloaded),
            5 => Some(Self::InvalidUrl),
            6 => Some(Self::FailedReload),
            7 => Some(Self::Discarded),
            _ => None,
        }
    }

    /// Vanilla `Action.isTerminal()`: `this != ACCEPTED && this != DOWNLOADED`.
    #[inline]
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Accepted | Self::Downloaded)
    }
}

#[derive(Clone, Debug)]
pub struct ResourcePackSpec {
    pub id: Uuid,
    pub url: String,
    pub hash: String,
    pub required: bool,
    pub prompt: Option<Text>,
}

impl ResourcePackSpec {
    fn from_parts(url: &str, id_str: &str, sha1: &str, required: bool, prompt: &str) -> Option<Self> {
        if url.is_empty() {
            return None;
        }
        let id = if id_str.is_empty() {
            // Vanilla `DedicatedServerProperties.getServerPackInfo`: UUID.nameUUIDFromBytes(url)
            uuid_from_bytes_md5(url.as_bytes())
        } else {
            match Uuid::parse_str(id_str) {
                Ok(u) => u,
                Err(_) => {
                    tracing::warn!("invalid resource_pack_id '{id_str}'; ignoring resource pack");
                    return None;
                }
            }
        };
        let hash = if sha1.is_empty() {
            String::new()
        } else if is_valid_sha1(sha1) {
            sha1.to_string()
        } else {
            tracing::warn!("Invalid sha1 for resource-pack-sha1: '{sha1}' (expected 40 hex chars)");
            String::new()
        };
        let prompt = if prompt.is_empty() {
            None
        } else {
            Some(parse_text_or_plain(prompt))
        };
        Some(Self {
            id,
            url: url.to_string(),
            hash,
            required,
            prompt,
        })
    }

    /// Builds the ordered queue of server resource packs from [`Config`].
    pub fn queue_from_config(cfg: &Config) -> Vec<Self> {
        let mut queue = Vec::new();
        if let Some(primary) = Self::from_parts(
            &cfg.resource_pack,
            &cfg.resource_pack_id,
            &cfg.resource_pack_sha1,
            cfg.require_resource_pack,
            &cfg.resource_pack_prompt,
        ) {
            queue.push(primary);
        }
        for entry in &cfg.extra_resource_packs {
            if let Some(pack) = Self::from_entry(entry) {
                queue.push(pack);
            }
        }
        queue
    }

    pub fn from_entry(entry: &ResourcePackEntry) -> Option<Self> {
        Self::from_parts(&entry.url, &entry.id, &entry.sha1, entry.required, &entry.prompt)
    }
}

fn uuid_from_bytes_md5(input: &[u8]) -> Uuid {
    use md5::{Digest, Md5};
    let mut h: [u8; 16] = Md5::digest(input).into();
    h[6] = (h[6] & 0x0f) | 0x30;
    h[8] = (h[8] & 0x3f) | 0x80;
    Uuid::from_bytes(h)
}

// ---------------------------------------------------------------------------
// Localized Code of Conduct (`codeofconduct/<locale>.txt` + `en_us.txt`)
// ---------------------------------------------------------------------------

/// Vanilla `DedicatedServer.readCodeOfConducts()` + `ServerCodeOfConductConfigurationTask`.
#[derive(Clone, Default)]
pub struct CodeOfConductStore {
    by_locale: BTreeMap<String, String>,
    legacy_inline: Option<String>,
}

impl CodeOfConductStore {
    pub fn load(cfg: &Config) -> Self {
        let mut store = Self {
            by_locale: BTreeMap::new(),
            legacy_inline: (!cfg.code_of_conduct.is_empty()).then(|| cfg.code_of_conduct.clone()),
        };
        if cfg.enable_code_of_conduct {
            store.load_dir(Path::new(&cfg.code_of_conduct_dir));
        }
        store
    }

    /// Loads `<dir>/*.txt` matching `DedicatedServer.readCodeOfConducts()`.
    /// Rejects symlinks pointing outside `dir` and strips legacy `§` color codes.
    pub fn load_dir(&mut self, dir: &Path) {
        let Ok(meta) = std::fs::symlink_metadata(dir) else {
            tracing::warn!("Code of Conduct folder does not exist: {}", dir.display());
            return;
        };
        if !meta.is_dir() {
            tracing::warn!("Code of Conduct path is not a directory: {}", dir.display());
            return;
        }
        let Ok(canon_dir) = std::fs::canonicalize(dir) else {
            return;
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
            let Some(stem) = name.strip_suffix(".txt") else { continue };
            let Ok(canon_file) = std::fs::canonicalize(&path) else { continue };
            if canon_file.parent() != Some(canon_dir.as_path()) {
                tracing::warn!(
                    "Skipping Code of Conduct file \"{name}\" because it links outside {}",
                    dir.display()
                );
                continue;
            }
            match std::fs::read_to_string(&path) {
                Ok(raw) => {
                    let normalized = raw.lines().collect::<Vec<_>>().join("\n");
                    self.by_locale.insert(stem.to_ascii_lowercase(), strip_legacy_color(&normalized));
                }
                Err(e) => {
                    tracing::warn!("Failed to read Code of Conduct file {name}: {e}");
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.by_locale.is_empty() && self.legacy_inline.is_none()
    }

    /// Selects the localized Code of Conduct text for `locale` with vanilla
    /// fallback order: exact lowercased locale -> `"en_us"` -> first available -> legacy inline.
    pub fn select(&self, locale: &str) -> Option<&str> {
        let lower = locale.to_ascii_lowercase();
        if let Some(s) = self.by_locale.get(&lower) {
            return Some(s.as_str());
        }
        if let Some(s) = self.by_locale.get("en_us") {
            return Some(s.as_str());
        }
        if let Some(s) = self.by_locale.values().next() {
            return Some(s.as_str());
        }
        self.legacy_inline.as_deref()
    }
}

/// Vanilla `StringUtil.stripColor`: strips `§` followed by any single char.
fn strip_legacy_color(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars();
    while let Some(c) = chars.next() {
        if c == '\u{00A7}' {
            let _ = chars.next();
        } else {
            out.push(c);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Server Links builder
// ---------------------------------------------------------------------------

/// Builds the full `ServerLinks` list from [`Config`] (`bug_report_link` + `server_links`).
pub fn build_server_links(cfg: &Config) -> Vec<ServerLink> {
    let mut links = Vec::new();
    if !cfg.bug_report_link.is_empty() {
        links.push(ServerLink::known(KnownLinkType::BugReport, &cfg.bug_report_link));
    }
    for entry in &cfg.server_links {
        if entry.url.is_empty() {
            continue;
        }
        if let Some(known_name) = entry.known.as_deref() {
            if let Some(ty) = KnownLinkType::from_name(known_name) {
                links.push(ServerLink::known(ty, &entry.url));
                continue;
            }
        }
        if let Some(label) = entry.label.as_deref() {
            links.push(ServerLink::custom(parse_text_or_plain(label), &entry.url));
        }
    }
    links
}

// ---------------------------------------------------------------------------
// Login Custom Queries (`login/C custom_query` <-> `login/S custom_query_answer`)
// ---------------------------------------------------------------------------

/// Tracks outstanding arbitrary login custom query transaction IDs and collects
/// client answers (`ServerboundCustomQueryAnswerPacket`). Unsolicited transaction
/// IDs return `false` so the server disconnects with `unexpected_query_response`.
#[derive(Default)]
pub struct LoginQuerySession {
    pending: AHashSet<i32>,
    answers: Vec<(i32, Option<Vec<u8>>)>,
}

impl LoginQuerySession {
    pub fn request(&mut self, tx_id: i32) {
        self.pending.insert(tx_id);
    }

    #[inline]
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn handle_answer(&mut self, tx_id: i32, payload: Option<Vec<u8>>) -> bool {
        if self.pending.remove(&tx_id) {
            self.answers.push((tx_id, payload));
            true
        } else {
            false
        }
    }

    pub fn into_answers(self) -> Vec<(i32, Option<Vec<u8>>)> {
        self.answers
    }
}

// ---------------------------------------------------------------------------
// EWMA Packet Rate Limiter (`RateKickingConnection` / `Connection.tickSecond`)
// ---------------------------------------------------------------------------

/// Exact port of vanilla `Connection.tickSecond()` + `RateKickingConnection`:
/// updates `average_received_packets = lerp(0.75, received, avg)` every second
/// (`0.25 * received + 0.75 * avg`) and flags rate-limit excess when
/// `average_received_packets > limit`.
#[derive(Debug, Clone)]
pub struct RateLimiter {
    limit: u32,
    received_this_second: u32,
    average_received: f32,
    last_second: Instant,
}

impl RateLimiter {
    pub fn new(limit: u32, now: Instant) -> Self {
        Self {
            limit,
            received_this_second: 0,
            average_received: 0.0,
            last_second: now,
        }
    }

    /// Records one inbound packet at `now`. Returns `Some(average_pps)` when the
    /// EWMA rate exceeds `limit` (caller logs warning & kicks with `disconnect.exceeded_packet_rate`).
    #[inline]
    pub fn record(&mut self, now: Instant) -> Option<f32> {
        if self.limit == 0 {
            return None;
        }
        self.advance_to(now);
        self.received_this_second = self.received_this_second.saturating_add(1);
        // Check projected EWMA immediately on burst so huge single-second floods
        // are caught without waiting until the next second boundary.
        let projected = 0.25 * (self.received_this_second as f32) + 0.75 * self.average_received;
        if projected > self.limit as f32 {
            self.average_received = projected;
            return Some(self.average_received);
        }
        None
    }

    /// Advances 1-second EWMA ticks up to `now` (`Connection.tickSecond`).
    pub fn advance_to(&mut self, now: Instant) -> Option<f32> {
        if self.limit == 0 {
            return None;
        }
        let elapsed_secs = now.saturating_duration_since(self.last_second).as_secs();
        if elapsed_secs == 0 {
            return None;
        }
        // First completed second uses accumulated `received_this_second`.
        self.average_received = 0.25 * (self.received_this_second as f32) + 0.75 * self.average_received;
        self.received_this_second = 0;
        // Subsequent silent seconds decay by 0.75 each.
        let extra = (elapsed_secs - 1).min(32);
        for _ in 0..extra {
            self.average_received *= 0.75;
        }
        self.last_second += Duration::from_secs(elapsed_secs);
        if self.average_received > self.limit as f32 {
            Some(self.average_received)
        } else {
            None
        }
    }

    #[inline]
    pub fn average_received(&self) -> f32 {
        self.average_received
    }
}

// ---------------------------------------------------------------------------
// Per-IP Connection Throttling & `log-ips` masking
// ---------------------------------------------------------------------------

/// Masks a peer address according to vanilla `Connection.getLoggableAddress(logIPs)`.
#[inline]
pub fn format_log_addr(addr: std::net::SocketAddr, log_ips: bool) -> String {
    if log_ips {
        addr.to_string()
    } else {
        "IP hidden".to_string()
    }
}

/// Masks a peer IP address according to `log-ips`.
#[inline]
pub fn format_log_ip(ip: std::net::IpAddr, log_ips: bool) -> String {
    if log_ips {
        ip.to_string()
    } else {
        "IP hidden".to_string()
    }
}

/// Sliding-window per-IP TCP connection throttler with bounded memory.
pub struct ConnectionThrottler {
    window: Duration,
    max_per_window: u32,
    max_tracked_ips: usize,
    entries: Mutex<AHashMap<std::net::IpAddr, (Instant, u32)>>,
}

impl ConnectionThrottler {
    pub fn new(window: Duration, max_per_window: u32) -> Self {
        Self {
            window,
            max_per_window,
            max_tracked_ips: 8192,
            entries: Mutex::new(AHashMap::new()),
        }
    }

    /// Default server connection throttle (100 connections / 5 s per IP, exempts loopback for local tests/bots).
    pub fn server_default() -> Self {
        Self::new(Duration::from_secs(5), 100)
    }

    /// Returns `true` if a new TCP connection from `ip` at `now` is allowed.
    pub fn allow(&self, ip: std::net::IpAddr, now: Instant) -> bool {
        if self.max_per_window == 0 || ip.is_loopback() {
            return true;
        }
        self.allow_unexempt(ip, now)
    }

    /// Checks throttling for any IP (including loopback, used by unit tests).
    pub fn allow_unexempt(&self, ip: std::net::IpAddr, now: Instant) -> bool {
        if self.max_per_window == 0 {
            return true;
        }
        let mut map = self.entries.lock();
        if map.len() >= self.max_tracked_ips {
            let win = self.window;
            map.retain(|_, (start, _)| now.saturating_duration_since(*start) < win);
            if map.len() >= self.max_tracked_ips {
                map.clear();
            }
        }
        let entry = map.entry(ip).or_insert((now, 0));
        if now.saturating_duration_since(entry.0) >= self.window {
            entry.0 = now;
            entry.1 = 1;
            true
        } else if entry.1 < self.max_per_window {
            entry.1 += 1;
            true
        } else {
            false
        }
    }
}

// ---------------------------------------------------------------------------
// Dynamic per-server session options (cookies, payloads, pings, pops, transfer)
// ---------------------------------------------------------------------------

/// Single packed entry in `ClientboundRegistryDataPacket`
/// (`RegistrySynchronization.PackedRegistryEntry`).
#[derive(Debug, Clone, PartialEq)]
pub struct RegistryEntryData {
    pub id: String,
    pub data: Option<Tag>,
}

/// Converts a vanilla registry JSON value into a network NBT [`Tag`],
/// matching Mojang's `JsonOps` -> `NbtOps` conversion.
pub fn json_to_nbt(val: &serde_json::Value) -> Tag {
    match val {
        serde_json::Value::Null => Tag::Compound(Vec::new()),
        serde_json::Value::Bool(b) => Tag::Byte(if *b { 1 } else { 0 }),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if let Ok(i32_val) = i32::try_from(i) {
                    Tag::Int(i32_val)
                } else {
                    Tag::Long(i)
                }
            } else if let Some(u) = n.as_u64() {
                if let Ok(i32_val) = i32::try_from(u) {
                    Tag::Int(i32_val)
                } else {
                    Tag::Long(u as i64)
                }
            } else {
                Tag::Double(n.as_f64().unwrap_or(0.0))
            }
        }
        serde_json::Value::String(s) => Tag::String(s.clone()),
        serde_json::Value::Array(arr) => Tag::List(arr.iter().map(json_to_nbt).collect()),
        serde_json::Value::Object(map) => {
            let mut fields = Vec::with_capacity(map.len());
            for (k, v) in map {
                if !v.is_null() {
                    fields.push((k.clone(), json_to_nbt(v)));
                }
            }
            Tag::Compound(fields)
        }
    }
}

/// Encodes `ClientboundRegistryDataPacket` (`config::C_REGISTRY_DATA`, id 7)
/// with per-entry optional network NBT payloads (`has_data = true/false`).
pub fn encode_registry_data(registry_name: &str, entries: &[RegistryEntryData]) -> BytesMut {
    packet(cfg_id::C_REGISTRY_DATA, |b| {
        b.w_str(registry_name);
        b.w_varint(entries.len() as i32);
        for e in entries {
            b.w_str(&e.id);
            match &e.data {
                Some(tag) => {
                    b.w_bool(true);
                    tag.write_network(b);
                }
                None => b.w_bool(false),
            }
        }
    })
}

fn find_vanilla_data_root() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from("vanilla-data/generated/data"),
        PathBuf::from("../../vanilla-data/generated/data"),
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../vanilla-data/generated/data")),
    ];
    candidates.into_iter().find(|p| p.is_dir())
}

fn load_entry_json_tag(data_root: &Path, reg_path: &str, entry_id: &str) -> Option<Tag> {
    let (ns, path) = entry_id.split_once(':').unwrap_or(("minecraft", entry_id));
    let file = data_root.join(ns).join(reg_path).join(format!("{path}.json"));
    let raw = std::fs::read_to_string(file).ok()?;
    let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
    Some(json_to_nbt(&val))
}

fn scan_datapack_registry_overrides(
    world_dir: &str,
    reg_path: &str,
) -> BTreeMap<String, Tag> {
    let mut out = BTreeMap::new();
    let dp_root = Path::new(world_dir).join("datapacks");
    let Ok(packs) = std::fs::read_dir(&dp_root) else {
        return out;
    };
    let mut pack_dirs: Vec<PathBuf> = packs
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    pack_dirs.sort();
    for pack in pack_dirs {
        let data_dir = pack.join("data");
        let Ok(namespaces) = std::fs::read_dir(&data_dir) else {
            continue;
        };
        for ns_entry in namespaces.flatten() {
            let ns_path = ns_entry.path();
            if !ns_path.is_dir() {
                continue;
            }
            let Some(ns) = ns_entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let reg_dir = ns_path.join(reg_path);
            if !reg_dir.is_dir() {
                continue;
            }
            collect_json_tags_recursive(&reg_dir, &reg_dir, &ns, &mut out);
        }
    }
    out
}

fn collect_json_tags_recursive(
    base: &Path,
    dir: &Path,
    ns: &str,
    out: &mut BTreeMap<String, Tag>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_json_tags_recursive(base, &p, ns, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("json") {
            let Ok(rel) = p.strip_prefix(base) else { continue };
            let rel_str = rel.with_extension("").to_string_lossy().replace('\\', "/");
            if let Ok(raw) = std::fs::read_to_string(&p) {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                    out.insert(format!("{ns}:{rel_str}"), json_to_nbt(&val));
                }
            }
        }
    }
}

/// Builds `C_REGISTRY_DATA` + `C_UPDATE_TAGS` configuration frames matching
/// Vanilla `SynchronizeRegistriesTask` and `RegistrySynchronization.packRegistries`:
/// - When `client_has_core` is `true`: built-in vanilla entries omit NBT (`has_data = false`),
///   while any datapack-overridden or custom entries include full NBT (`has_data = true`).
/// - When `client_has_core` is `false` (e.g. client sent empty `select_known_packs`):
///   EVERY entry in every synced registry is serialized with full NBT (`has_data = true`).
pub fn build_registry_config_frames(
    threshold: i32,
    world_dir: Option<&str>,
    client_has_core: bool,
    extra_entries: &[(String, Vec<RegistryEntryData>)],
) -> Vec<Bytes> {
    let data = rine_data::get();
    let vanilla_root = if !client_has_core { find_vanilla_data_root() } else { None };
    let mut blob = BytesMut::with_capacity(if client_has_core { 64 * 1024 } else { 256 * 1024 });

    for (&reg_name, reg) in rine_data::registry::SYNCED.iter().zip(&data.registries.synced) {
        let reg_path = reg_name.strip_prefix("minecraft:").unwrap_or(reg_name);
        let dp_overrides = world_dir
            .map(|w| scan_datapack_registry_overrides(w, reg_path))
            .unwrap_or_default();

        let mut entries: Vec<RegistryEntryData> = Vec::with_capacity(reg.entries.len() + dp_overrides.len());
        let mut seen: AHashSet<String> = AHashSet::with_capacity(reg.entries.len());

        for e in &reg.entries {
            seen.insert(e.clone());
            let tag = if let Some(dp_tag) = dp_overrides.get(e) {
                Some(dp_tag.clone())
            } else if !client_has_core {
                vanilla_root
                    .as_deref()
                    .and_then(|root| load_entry_json_tag(root, reg_path, e))
                    .or_else(|| Some(Tag::Compound(Vec::new())))
            } else {
                None
            };
            entries.push(RegistryEntryData { id: e.clone(), data: tag });
        }

        // Custom datapack entries not present in vanilla core always serialize with NBT.
        for (id, tag) in dp_overrides {
            if seen.insert(id.clone()) {
                entries.push(RegistryEntryData { id, data: Some(tag) });
            }
        }
        // Programmatic / test custom registry entries.
        for (target_reg, extra) in extra_entries {
            if target_reg == reg_name {
                for item in extra {
                    if let Some(existing) = entries.iter_mut().find(|e| e.id == item.id) {
                        existing.data = item.data.clone();
                    } else {
                        entries.push(item.clone());
                    }
                }
            }
        }

        let p = encode_registry_data(reg_name, &entries);
        blob.extend_from_slice(&encode_frame(&p, threshold).0);
    }

    let tags = data.registries.tags_payload();
    let p = packet(cfg_id::C_UPDATE_TAGS, |b| b.w_slice(&tags));
    blob.extend_from_slice(&encode_frame(&p, threshold).0);
    vec![blob.freeze()]
}

/// Optional session hooks attached to `NetServices` for login/configuration
/// custom queries, cookies, custom plugin payloads, pings, post effects,
/// dialogs, resource pack pops, chat reset, and config transfers.
#[derive(Clone, Default)]
pub struct SessionOptions {
    pub login_custom_queries: Vec<(i32, String, Vec<u8>)>,
    pub login_cookie_requests: Vec<String>,
    pub config_cookie_requests: Vec<String>,
    pub config_store_cookies: Vec<(String, Vec<u8>)>,
    pub config_custom_payloads: Vec<(String, Vec<u8>)>,
    pub config_pings: Vec<i32>,
    pub config_resource_pack_pops: Vec<Option<Uuid>>,
    pub config_transfer: Option<(String, i32)>,
    pub config_reset_chat: bool,
    pub config_post_effects: Option<Vec<String>>,
    pub config_show_dialogs: Vec<rine_protocol::nbt::Tag>,
    pub config_clear_dialog: bool,
    pub custom_registry_entries: Vec<(String, Vec<RegistryEntryData>)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_alive_timer_uses_wall_clock_interval_and_ewma_latency() {
        let t0 = Instant::now();
        let mut ka = KeepAliveTimer::new(t0);
        assert_eq!(ka.poll(t0 + Duration::from_secs(14)), KeepAliveAction::None);

        let t1 = t0 + Duration::from_secs(15);
        let id1 = match ka.poll(t1) {
            KeepAliveAction::Send(id) => id,
            other => panic!("expected Send at 15s, got {other:?}"),
        };
        assert!(ka.is_pending());
        assert_eq!(ka.poll(t1 + Duration::from_secs(10)), KeepAliveAction::None);
        assert!(ka.on_response(id1, t1 + Duration::from_millis(40)));
        assert!(!ka.is_pending());
        assert_eq!(ka.latency_ms(), 40);
        assert!(!ka.on_response(id1, t1 + Duration::from_millis(50)));

        let t2 = t1 + Duration::from_secs(15);
        assert!(matches!(ka.poll(t2), KeepAliveAction::Send(_)));
        assert_eq!(ka.poll(t2 + Duration::from_secs(15)), KeepAliveAction::Timeout);
    }

    #[test]
    fn pending_logins_cancels_earlier_duplicate_and_guard_preserves_newer() {
        let reg = PendingLogins::new();
        let uuid = Uuid::new_v4();

        let (mut rx1, g1) = reg.register(uuid, "Steve", false);
        assert_eq!(reg.len(), 1);
        assert!(rx1.try_recv().is_err());

        let (mut rx2, g2) = reg.register(uuid, "Steve", false);
        assert!(rx1.try_recv().is_ok(), "earlier pending login must be cancelled");
        assert!(rx2.try_recv().is_err(), "newer pending login must remain active");
        assert_eq!(reg.len(), 1);

        drop(g1);
        assert_eq!(reg.len(), 1);
        drop(g2);
        assert_eq!(reg.len(), 0);
    }

    #[test]
    fn cookie_session_accepts_requested_and_rejects_unsolicited() {
        let mut cs = CookieSession::default();
        assert!(!cs.handle_response("mine:unsolicited", Some(b"x".to_vec())));
        cs.request("mine:token");
        assert!(cs.has_pending());
        assert!(cs.handle_response("mine:token", Some(b"secret".to_vec())));
        assert!(!cs.has_pending());
        // Replay of already-answered cookie is rejected
        assert!(!cs.handle_response("mine:token", None));
        assert_eq!(cs.into_received(), vec![("mine:token".into(), Some(b"secret".to_vec()))]);
    }

    #[test]
    fn plugin_channels_register_unregister_and_sha1_validation() {
        let mut ch = PluginChannels::default();
        let encoded = encode_channel_list(&["bungeecord:main", "rinesrv:ui"]);
        ch.handle_register(&encoded);
        ch.handle_unregister(b"bungeecord:main");
        let (reg, _) = ch.into_parts();
        assert_eq!(reg, vec!["rinesrv:ui"]);

        assert!(is_valid_sha1("0123456789abcdefABCDEF0123456789abcdef01"));
        assert!(!is_valid_sha1("not-a-valid-sha1"));
        assert!(!is_valid_sha1("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"));
    }

    #[test]
    fn code_of_conduct_loads_localized_files_with_en_us_fallback_and_strips_color() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("rine_coc_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("en_us.txt"), "\u{00A7}aBe nice\nRule 2").unwrap();
        std::fs::write(dir.join("ru_ru.txt"), "Будь вежлив").unwrap();

        let mut store = CodeOfConductStore::default();
        store.load_dir(&dir);
        assert_eq!(store.select("ru_RU"), Some("Будь вежлив"));
        assert_eq!(store.select("de_de"), Some("Be nice\nRule 2"));
        assert_eq!(store.select("en_us"), Some("Be nice\nRule 2"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ewma_rate_limiter_smooths_across_second_boundaries_and_catches_bursts() {
        let t0 = Instant::now();
        let mut rl = RateLimiter::new(100, t0);
        // Send 200 packets in second 0 -> EWMA = 0.25 * 200 = 50 <= 100 (allowed)
        for _ in 0..200 {
            assert!(rl.record(t0).is_none());
        }
        // Advance 1s -> avg becomes 50.0
        let t1 = t0 + Duration::from_secs(1);
        assert!(rl.advance_to(t1).is_none());
        assert!((rl.average_received() - 50.0).abs() < 0.01);

        // Second 1: sustained burst of 260 packets -> projected = 0.25*260 + 0.75*50 = 102.5 > 100 -> kick!
        let mut kicked = None;
        for _ in 0..260 {
            if let Some(avg) = rl.record(t1) {
                kicked = Some(avg);
                break;
            }
        }
        assert!(kicked.is_some_and(|avg| avg > 100.0));
    }

    #[test]
    fn connection_throttler_and_log_ip_masking() {
        let t0 = Instant::now();
        let ip: std::net::IpAddr = "203.0.113.10".parse().unwrap();
        let addr = std::net::SocketAddr::new(ip, 54321);
        assert_eq!(format_log_addr(addr, true), "203.0.113.10:54321");
        assert_eq!(format_log_addr(addr, false), "IP hidden");
        assert_eq!(format_log_ip(ip, false), "IP hidden");

        let th = ConnectionThrottler::new(Duration::from_secs(5), 3);
        assert!(th.allow_unexempt(ip, t0));
        assert!(th.allow_unexempt(ip, t0));
        assert!(th.allow_unexempt(ip, t0));
        assert!(!th.allow_unexempt(ip, t0), "4th connection in window must be throttled");
        assert!(th.allow_unexempt(ip, t0 + Duration::from_secs(6)), "allowed after window expires");
    }

    #[test]
    fn registry_data_serializes_nbt_entries_and_json_conversion() {
        let j = serde_json::json!({
            "has_ceiling": false,
            "min_y": -64,
            "ambient_light": 0.0,
            "infiniburn": "#minecraft:infiniburn_overworld",
            "effects": ["a", "b"]
        });
        let tag = json_to_nbt(&j);
        let pkt = encode_registry_data(
            "minecraft:dimension_type",
            &[
                RegistryEntryData { id: "minecraft:overworld".into(), data: None },
                RegistryEntryData { id: "mypack:custom_dim".into(), data: Some(tag.clone()) },
            ],
        );
        let mut r = rine_protocol::Reader::new(&pkt);
        assert_eq!(r.varint().unwrap(), cfg_id::C_REGISTRY_DATA);
        assert_eq!(r.string(32767).unwrap(), "minecraft:dimension_type");
        assert_eq!(r.varint().unwrap(), 2);
        assert_eq!(r.string(32767).unwrap(), "minecraft:overworld");
        assert!(!r.bool().unwrap());
        assert_eq!(r.string(32767).unwrap(), "mypack:custom_dim");
        assert!(r.bool().unwrap());
        let decoded = rine_protocol::nbt::read::read_network(&mut r).unwrap().expect("nbt tag");
        assert_eq!(decoded, tag);
        assert_eq!(r.remaining(), 0);
    }
}
