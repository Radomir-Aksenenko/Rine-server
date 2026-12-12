//! Connection session helpers used by the network layer:
//! - Wall-clock [`KeepAliveTimer`] matching `ServerCommonPacketListenerImpl.keepConnectionAlive`.
//! - [`PendingLogins`] registry guarding concurrent duplicate logins in login/configuration.
//! - [`CookieSession`] for login/configuration cookie request/response exchange.
//! - [`PluginChannels`] for `minecraft:register` / `minecraft:unregister` / custom payloads.
//! - [`PingTracker`] for `cfg/C ping` <-> `cfg/S pong` ID tracking.
//! - [`ResourcePackSpec`] & [`ResourcePackAction`] for strict SHA-1, JSON prompts, multi-pack queue.
//! - [`CodeOfConductStore`] for `codeofconduct/<locale>.txt` loading with `en_us.txt` fallback.

use crate::config::{Config, ResourcePackEntry};
use crate::net::status::{parse_json_text, parse_text_or_plain};
use crate::out::{KnownLinkType, ServerLink};
use ahash::{AHashMap, AHashSet};
use bytes::{Bytes, BytesMut};
use flate2::read::DeflateDecoder;
use parking_lot::Mutex;
use rine_protocol::frame::{encode_frame, packet};
use rine_protocol::ids::config as cfg_id;
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use rine_protocol::Writer;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use uuid::Uuid;

/// Vanilla `ServerCommonPacketListenerImpl.LATENCY_CHECK_INTERVAL = 15000ms`.
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
const MAX_REGISTERED_CHANNELS: usize = 128;
const MAX_PLUGIN_PAYLOADS: usize = 64;
const MAX_PLUGIN_PAYLOAD_BYTES: usize = 256 * 1024;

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
    payload_bytes: usize,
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
        let added = channel.len().saturating_add(data.len());
        if self.payloads.len() >= MAX_PLUGIN_PAYLOADS
            || self.payload_bytes.saturating_add(added) > MAX_PLUGIN_PAYLOAD_BYTES
        {
            return;
        }
        self.payload_bytes += added;
        self.payloads.push((channel, data));
    }

    pub fn registered(&self) -> &[String] {
        &self.registered
    }

    pub fn for_each_payload(&self, mut f: impl FnMut(&str, &[u8])) {
        for (ch, data) in &self.payloads {
            f(ch, data);
        }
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
            tracing::warn!(
                "You specified a resource pack without providing a sha1 hash. Pack will be updated on the client only if you change the name of the pack."
            );
            String::new()
        } else {
            if !is_valid_sha1(sha1) {
                tracing::warn!("Invalid sha1 for resource-pack-sha1");
            }
            sha1.to_string()
        };
        let prompt = if prompt.is_empty() {
            None
        } else {
            match parse_json_text(prompt) {
                Some(t) => Some(t),
                None => {
                    tracing::warn!("Failed to parse resource pack prompt '{prompt}'");
                    None
                }
            }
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

/// Vanilla 26.3 server data pack format (`SharedConstants.DATA_PACK_FORMAT` = 121.0).
const DATA_PACK_FORMAT: (i32, i32) = (121, 0);

#[derive(Clone, Debug)]
struct DpFilterPattern {
    namespace: Option<String>,
    path: Option<String>,
}

impl DpFilterPattern {
    fn matches(&self, ns: &str, path: &str) -> bool {
        let ns_ok = self.namespace.as_deref().is_none_or(|p| dp_pattern_match(p, ns));
        let path_ok = self.path.as_deref().is_none_or(|p| dp_pattern_match(p, path));
        ns_ok && path_ok
    }
}

fn dp_pattern_match(pat: &str, text: &str) -> bool {
    if pat.is_empty() || pat == ".*" {
        return true;
    }
    let anchored_start = pat.starts_with('^');
    let anchored_end = pat.ends_with('$');
    let core = pat.trim_start_matches('^').trim_end_matches('$');
    let norm = core.replace(".*", "*");
    if anchored_start && anchored_end {
        dp_wildcard_eq(&norm, text)
    } else if anchored_start {
        dp_wildcard_eq(&format!("{norm}*"), text)
    } else if anchored_end {
        dp_wildcard_eq(&format!("*{norm}"), text)
    } else if norm.contains('*') {
        dp_wildcard_eq(&format!("*{norm}*"), text)
    } else {
        text.contains(&norm)
    }
}

fn dp_wildcard_eq(pat: &str, text: &str) -> bool {
    let (p, t) = (pat.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut star_t) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

struct DpPackMeta {
    active_overlays: Vec<String>,
    filters: Vec<DpFilterPattern>,
}

fn dp_parse_format_pair(v: &serde_json::Value, default_minor: i32) -> Option<(i32, i32)> {
    if let Some(n) = v.as_i64() {
        return Some((n as i32, default_minor));
    }
    if let Some(arr) = v.as_array() {
        let major = arr.first()?.as_i64()? as i32;
        let minor = arr.get(1).and_then(|x| x.as_i64()).unwrap_or(default_minor as i64) as i32;
        return Some((major, minor));
    }
    None
}

fn dp_parse_format_range(obj: &serde_json::Value) -> ((i32, i32), (i32, i32)) {
    if obj.get("min_format").is_some() || obj.get("max_format").is_some() {
        let lo = obj.get("min_format").and_then(|v| dp_parse_format_pair(v, 0)).unwrap_or((0, 0));
        let hi = obj
            .get("max_format")
            .and_then(|v| dp_parse_format_pair(v, i32::MAX))
            .unwrap_or((i32::MAX, i32::MAX));
        return (lo, hi);
    }
    if let Some(fmts) = obj.get("formats") {
        if let Some(n) = fmts.as_i64() {
            return ((n as i32, 0), (n as i32, i32::MAX));
        }
        if let Some(a) = fmts.as_array() {
            let lo = a.first().and_then(|x| x.as_i64()).unwrap_or(0) as i32;
            let hi = a.get(1).and_then(|x| x.as_i64()).unwrap_or(lo as i64) as i32;
            return ((lo, 0), (hi, i32::MAX));
        }
        if let Some(m) = fmts.as_object() {
            let lo = m.get("min_inclusive").and_then(|x| x.as_i64()).unwrap_or(0) as i32;
            let hi = m.get("max_inclusive").and_then(|x| x.as_i64()).unwrap_or(i32::MAX as i64) as i32;
            return ((lo, 0), (hi, i32::MAX));
        }
    }
    ((0, 0), (i32::MAX, i32::MAX))
}

fn parse_dp_mcmeta(text: &str) -> DpPackMeta {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return DpPackMeta { active_overlays: Vec::new(), filters: Vec::new() };
    };
    let mut active_overlays = Vec::new();
    if let Some(entries) = v.get("overlays").and_then(|o| o.get("entries")).and_then(|e| e.as_array()) {
        for e in entries {
            let Some(dir) = e.get("directory").and_then(|d| d.as_str()) else { continue };
            if dir.is_empty() || dir.contains("..") || dir.contains('/') || dir.contains('\\') {
                continue;
            }
            let (lo, hi) = dp_parse_format_range(e);
            if DATA_PACK_FORMAT >= lo && DATA_PACK_FORMAT <= hi {
                active_overlays.push(dir.to_string());
            }
        }
    }
    let mut filters = Vec::new();
    if let Some(blocks) = v.get("filter").and_then(|f| f.get("block")).and_then(|b| b.as_array()) {
        for b in blocks {
            let namespace = b.get("namespace").and_then(|x| x.as_str()).map(str::to_string);
            let path = b.get("path").and_then(|x| x.as_str()).map(str::to_string);
            if namespace.is_some() || path.is_some() {
                filters.push(DpFilterPattern { namespace, path });
            }
        }
    }
    DpPackMeta { active_overlays, filters }
}

fn is_zip_file(p: &Path) -> bool {
    p.is_file()
        && p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

/// Zero-dependency ZIP reader supporting Stored (0) and Deflate (8) entries via EOCD.
fn for_each_zip_entry(bytes: &[u8], mut f: impl FnMut(&str, &[u8]) -> bool) {
    if bytes.len() < 22 {
        return;
    }
    let min_pos = bytes.len().saturating_sub(65_557);
    let mut eocd = None;
    for i in (min_pos..=bytes.len() - 22).rev() {
        if bytes[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            eocd = Some(i);
            break;
        }
    }
    let Some(eocd_pos) = eocd else { return };
    let total_entries = u16::from_le_bytes([bytes[eocd_pos + 10], bytes[eocd_pos + 11]]) as usize;
    let cd_size = u32::from_le_bytes([
        bytes[eocd_pos + 12],
        bytes[eocd_pos + 13],
        bytes[eocd_pos + 14],
        bytes[eocd_pos + 15],
    ]) as usize;
    let cd_off = u32::from_le_bytes([
        bytes[eocd_pos + 16],
        bytes[eocd_pos + 17],
        bytes[eocd_pos + 18],
        bytes[eocd_pos + 19],
    ]) as usize;
    if cd_off.checked_add(cd_size).is_none_or(|end| end > bytes.len()) {
        return;
    }
    let mut cur = cd_off;
    for _ in 0..total_entries {
        if cur + 46 > cd_off + cd_size || bytes[cur..cur + 4] != [0x50, 0x4b, 0x01, 0x02] {
            break;
        }
        let method = u16::from_le_bytes([bytes[cur + 10], bytes[cur + 11]]);
        let comp_size = u32::from_le_bytes([
            bytes[cur + 20],
            bytes[cur + 21],
            bytes[cur + 22],
            bytes[cur + 23],
        ]) as usize;
        let name_len = u16::from_le_bytes([bytes[cur + 28], bytes[cur + 29]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[cur + 30], bytes[cur + 31]]) as usize;
        let comment_len = u16::from_le_bytes([bytes[cur + 32], bytes[cur + 33]]) as usize;
        let local_off = u32::from_le_bytes([
            bytes[cur + 42],
            bytes[cur + 43],
            bytes[cur + 44],
            bytes[cur + 45],
        ]) as usize;
        let name_start = cur + 46;
        let next = name_start + name_len + extra_len + comment_len;
        if next > bytes.len() {
            break;
        }
        let raw_name = std::str::from_utf8(&bytes[name_start..name_start + name_len]).unwrap_or("");
        let name = raw_name.trim_start_matches("./").trim_start_matches('/');
        cur = next;
        if name.is_empty() || name.ends_with('/') {
            continue;
        }
        if local_off + 30 > bytes.len() || bytes[local_off..local_off + 4] != [0x50, 0x4b, 0x03, 0x04] {
            continue;
        }
        let l_name_len = u16::from_le_bytes([bytes[local_off + 26], bytes[local_off + 27]]) as usize;
        let l_extra_len = u16::from_le_bytes([bytes[local_off + 28], bytes[local_off + 29]]) as usize;
        let data_start = local_off + 30 + l_name_len + l_extra_len;
        let Some(data_end) = data_start.checked_add(comp_size) else { continue };
        if data_end > bytes.len() {
            continue;
        }
        let comp = &bytes[data_start..data_end];
        let keep_going = match method {
            0 => f(name, comp),
            8 => {
                let mut dec = DeflateDecoder::new(comp);
                let mut out = Vec::new();
                if dec.read_to_end(&mut out).is_ok() {
                    f(name, &out)
                } else {
                    true
                }
            }
            _ => true,
        };
        if !keep_going {
            break;
        }
    }
}

fn load_enabled_datapack_paths(world_dir: &str) -> Vec<PathBuf> {
    let dp_root = Path::new(world_dir).join("datapacks");
    let Ok(rd) = std::fs::read_dir(&dp_root) else {
        return Vec::new();
    };
    let mut discovered: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if !(p.is_dir() || is_zip_file(&p)) {
                return None;
            }
            let name = p.file_name()?.to_str()?.to_string();
            Some((format!("file/{name}"), p))
        })
        .collect();
    discovered.sort_by(|a, b| a.0.cmp(&b.0));

    let state_path = Path::new(world_dir).join("rine_datapacks.json");
    let (enabled_ids, disabled_ids): (Vec<String>, Vec<String>) = std::fs::read_to_string(&state_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .map(|v| {
            let list = |k: &str| -> Vec<String> {
                v.get(k)
                    .and_then(|a| a.as_array())
                    .map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())
                    .unwrap_or_default()
            };
            (list("enabled"), list("disabled"))
        })
        .unwrap_or_default();

    let mut ordered = Vec::with_capacity(discovered.len());
    let mut chosen: AHashSet<String> = AHashSet::new();
    for id in &enabled_ids {
        if let Some((_, p)) = discovered.iter().find(|(did, _)| did == id) {
            if chosen.insert(id.clone()) {
                ordered.push(p.clone());
            }
        }
    }
    for (id, p) in discovered {
        if !chosen.contains(&id) && !disabled_ids.contains(&id) {
            chosen.insert(id);
            ordered.push(p);
        }
    }
    ordered
}

struct DatapackRegistryScan {
    overrides: BTreeMap<String, Tag>,
    vanilla_filters: Vec<DpFilterPattern>,
}

impl DatapackRegistryScan {
    fn is_vanilla_entry_blocked(&self, reg_path: &str, entry_id: &str) -> bool {
        if self.vanilla_filters.is_empty() {
            return false;
        }
        let (ns, rel) = entry_id.split_once(':').unwrap_or(("minecraft", entry_id));
        let path_json = format!("{reg_path}/{rel}.json");
        let path_stem = format!("{reg_path}/{rel}");
        self.vanilla_filters
            .iter()
            .any(|f| f.matches(ns, &path_json) || f.matches(ns, &path_stem))
    }
}

fn scan_datapack_registry_overrides(
    world_dir: &str,
    reg_path: &str,
) -> DatapackRegistryScan {
    let mut out: BTreeMap<String, Tag> = BTreeMap::new();
    let mut vanilla_filters: Vec<DpFilterPattern> = Vec::new();
    let ordered_packs = load_enabled_datapack_paths(world_dir);

    for pack in ordered_packs {
        if pack.is_dir() {
            let meta = std::fs::read_to_string(pack.join("pack.mcmeta"))
                .ok()
                .map(|s| parse_dp_mcmeta(&s))
                .unwrap_or(DpPackMeta { active_overlays: Vec::new(), filters: Vec::new() });

            apply_dp_filters(&mut out, reg_path, &meta.filters);
            vanilla_filters.extend(meta.filters);

            scan_data_dir_for_registry(&pack.join("data"), reg_path, &mut out);
            for ov in &meta.active_overlays {
                let ov_data = pack.join(ov).join("data");
                if ov_data.is_dir() {
                    scan_data_dir_for_registry(&ov_data, reg_path, &mut out);
                }
            }
        } else if is_zip_file(&pack) {
            let Ok(bytes) = std::fs::read(&pack) else { continue };
            let mut mcmeta_text = None;
            for_each_zip_entry(&bytes, |name, data| {
                if name == "pack.mcmeta" {
                    if let Ok(s) = std::str::from_utf8(data) {
                        mcmeta_text = Some(s.to_string());
                    }
                    false
                } else {
                    true
                }
            });
            let meta = mcmeta_text
                .as_deref()
                .map(parse_dp_mcmeta)
                .unwrap_or(DpPackMeta { active_overlays: Vec::new(), filters: Vec::new() });

            apply_dp_filters(&mut out, reg_path, &meta.filters);
            vanilla_filters.extend(meta.filters);

            scan_zip_prefix_for_registry(&bytes, "data/", reg_path, &mut out);
            for ov in &meta.active_overlays {
                let prefix = format!("{ov}/data/");
                scan_zip_prefix_for_registry(&bytes, &prefix, reg_path, &mut out);
            }
        }
    }
    DatapackRegistryScan { overrides: out, vanilla_filters }
}

fn apply_dp_filters(out: &mut BTreeMap<String, Tag>, reg_path: &str, filters: &[DpFilterPattern]) {
    if filters.is_empty() {
        return;
    }
    out.retain(|id, _| {
        let (ns, rel) = id.split_once(':').unwrap_or(("minecraft", id.as_str()));
        let path_json = format!("{reg_path}/{rel}.json");
        let path_stem = format!("{reg_path}/{rel}");
        !filters
            .iter()
            .any(|f| f.matches(ns, &path_json) || f.matches(ns, &path_stem))
    });
}

fn scan_data_dir_for_registry(data_dir: &Path, reg_path: &str, out: &mut BTreeMap<String, Tag>) {
    let Ok(namespaces) = std::fs::read_dir(data_dir) else {
        return;
    };
    let mut ns_dirs: Vec<PathBuf> = namespaces
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    ns_dirs.sort();
    for ns_path in ns_dirs {
        let Some(ns) = ns_path.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
            continue;
        };
        let reg_dir = ns_path.join(reg_path);
        if reg_dir.is_dir() {
            collect_json_tags_recursive(&reg_dir, &reg_dir, &ns, out);
        }
    }
}

fn scan_zip_prefix_for_registry(
    bytes: &[u8],
    data_prefix: &str,
    reg_path: &str,
    out: &mut BTreeMap<String, Tag>,
) {
    let target = format!("{reg_path}/");
    for_each_zip_entry(bytes, |name, data| {
        if let Some(after_data) = name.strip_prefix(data_prefix) {
            if let Some((ns, rest)) = after_data.split_once('/') {
                if let Some(rel_json) = rest.strip_prefix(&target) {
                    if let Some(stem) = rel_json.strip_suffix(".json") {
                        if let Ok(raw) = std::str::from_utf8(data) {
                            if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) {
                                out.insert(format!("{ns}:{stem}"), json_to_nbt(&val));
                            }
                        }
                    }
                }
            }
        }
        true
    });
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
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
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
        let dp_scan = world_dir
            .map(|w| scan_datapack_registry_overrides(w, reg_path))
            .unwrap_or(DatapackRegistryScan {
                overrides: BTreeMap::new(),
                vanilla_filters: Vec::new(),
            });

        let mut entries: Vec<RegistryEntryData> =
            Vec::with_capacity(reg.entries.len() + dp_scan.overrides.len());
        let mut seen: AHashSet<String> = AHashSet::with_capacity(reg.entries.len());

        for e in &reg.entries {
            if let Some(dp_tag) = dp_scan.overrides.get(e) {
                seen.insert(e.clone());
                entries.push(RegistryEntryData { id: e.clone(), data: Some(dp_tag.clone()) });
                continue;
            }
            if dp_scan.is_vanilla_entry_blocked(reg_path, e) {
                continue;
            }
            seen.insert(e.clone());
            let tag = if !client_has_core {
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
        for (id, tag) in dp_scan.overrides {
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

    #[test]
    fn resource_pack_retains_invalid_sha1_and_parses_prompt_strictly_as_json() {
        let cfg = Config {
            resource_pack: "https://example.com/p.zip".into(),
            resource_pack_sha1: "not-40-hex".into(),
            resource_pack_prompt: "not valid json".into(),
            extra_resource_packs: vec![ResourcePackEntry {
                url: "https://example.com/p2.zip".into(),
                id: String::new(),
                sha1: "0123456789abcdef0123456789abcdef01234567".into(),
                required: true,
                prompt: r#"{"text":"Accept me","color":"gold"}"#.into(),
            }],
            ..Config::default()
        };
        let queue = ResourcePackSpec::queue_from_config(&cfg);
        assert_eq!(queue.len(), 2);
        assert_eq!(queue[0].hash, "not-40-hex", "invalid SHA-1 must be retained per DedicatedServerProperties");
        assert!(queue[0].prompt.is_none(), "invalid JSON prompt must return None");
        assert_eq!(queue[1].hash, "0123456789abcdef0123456789abcdef01234567");
        assert!(queue[1].prompt.is_some());
    }

    #[test]
    fn scan_datapack_registry_overrides_supports_zip_order_overlays_and_filter_block() {
        fn write_stored_zip(path: &Path, entries: &[(&str, &[u8])]) {
            let mut out = Vec::new();
            let mut central = Vec::new();
            for (name, data) in entries {
                let off = out.len() as u32;
                let nb = name.as_bytes();
                let sz = data.len() as u32;
                out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
                out.extend_from_slice(&20u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u32.to_le_bytes());
                out.extend_from_slice(&0u32.to_le_bytes());
                out.extend_from_slice(&sz.to_le_bytes());
                out.extend_from_slice(&sz.to_le_bytes());
                out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(nb);
                out.extend_from_slice(data);

                central.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
                central.extend_from_slice(&20u16.to_le_bytes());
                central.extend_from_slice(&20u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u32.to_le_bytes());
                central.extend_from_slice(&0u32.to_le_bytes());
                central.extend_from_slice(&sz.to_le_bytes());
                central.extend_from_slice(&sz.to_le_bytes());
                central.extend_from_slice(&(nb.len() as u16).to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u32.to_le_bytes());
                central.extend_from_slice(&off.to_le_bytes());
                central.extend_from_slice(nb);
            }
            let cd_off = out.len() as u32;
            let cd_sz = central.len() as u32;
            out.extend_from_slice(&central);
            out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
            out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
            out.extend_from_slice(&cd_sz.to_le_bytes());
            out.extend_from_slice(&cd_off.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            std::fs::write(path, out).unwrap();
        }

        let dir = std::env::temp_dir().join(format!("rine_dp_reg_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dp = dir.join("datapacks");
        std::fs::create_dir_all(dp.join("base/data/demo/worldgen/biome")).unwrap();
        std::fs::create_dir_all(dp.join("disabled_pack/data/demo/worldgen/biome")).unwrap();

        std::fs::write(
            dp.join("base/pack.mcmeta"),
            r#"{"pack":{"description":"base","min_format":121,"max_format":121}}"#,
        )
        .unwrap();
        std::fs::write(
            dp.join("base/data/demo/worldgen/biome/shared.json"),
            r#"{"temperature": 0.1}"#,
        )
        .unwrap();
        std::fs::write(
            dp.join("base/data/demo/worldgen/biome/blocked_biome.json"),
            r#"{"temperature": 0.2}"#,
        )
        .unwrap();
        std::fs::write(
            dp.join("disabled_pack/data/demo/worldgen/biome/from_disabled.json"),
            r#"{"temperature": 0.9}"#,
        )
        .unwrap();

        // Zip pack layered on top: overrides `shared`, adds overlay override, blocks `blocked_biome`
        let zip_mcmeta = br#"{"pack":{"description":"zip","min_format":121,"max_format":121},"overlays":{"entries":[{"directory":"ov26","formats":[120,122]}]},"filter":{"block":[{"namespace":"demo","path":"worldgen/biome/blocked_biome.json"}]}}"#;
        write_stored_zip(
            &dp.join("top.zip"),
            &[
                ("pack.mcmeta", zip_mcmeta),
                ("data/demo/worldgen/biome/shared.json", br#"{"temperature": 0.5}"#),
                ("ov26/data/demo/worldgen/biome/shared.json", br#"{"temperature": 0.8}"#),
                ("data/demo/worldgen/biome/zip_only.json", br#"{"temperature": 1.0}"#),
            ],
        );

        let state = serde_json::json!({
            "enabled": ["vanilla", "file/base", "file/top.zip"],
            "disabled": ["file/disabled_pack"]
        });
        std::fs::write(dir.join("rine_datapacks.json"), state.to_string()).unwrap();

        let scan = scan_datapack_registry_overrides(&dir.to_string_lossy(), "worldgen/biome");
        assert!(!scan.overrides.contains_key("demo:from_disabled"), "disabled pack must be skipped");
        assert!(!scan.overrides.contains_key("demo:blocked_biome"), "filter.block must remove lower-pack entry");
        assert!(scan.overrides.contains_key("demo:zip_only"), "zip entry must be loaded");
        assert_eq!(
            scan.overrides.get("demo:shared"),
            Some(&json_to_nbt(&serde_json::json!({"temperature": 0.8}))),
            "overlay in higher-priority zip must win"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
