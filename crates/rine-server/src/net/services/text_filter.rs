//! Vanilla 26.3 text filtering (`net.minecraft.server.network.TextFilter`,
//! `ServerTextFilter`, `FilteredText`, `FilterMask`).
//!
//! Supports:
//! - Fast in-memory word/rule filtering parsed from `text-filtering-config` JSON
//!   (0 allocations on pass-through).
//! - Off-tick async HTTP filtering when `apiServer` is configured (`version = 0` legacy
//!   or `version = 1` Player Safety Service), never blocking the game tick.
//! - Per-viewer `ClientInfo.text_filtering` gating so unfiltered players still see raw text.

use crate::config::Config;
use crate::net::packets::FilterMask;
use base64::Engine;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// Owned Vanilla `net.minecraft.network.chat.FilterMask`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum OwnedFilterMask {
    #[default]
    PassThrough,
    FullyFiltered,
    PartiallyFiltered(Vec<u64>),
}

impl OwnedFilterMask {
    pub fn from_filtered_indices(len: usize, indices: &[usize]) -> Self {
        if indices.is_empty() {
            return Self::PassThrough;
        }
        let words = len.div_ceil(64).max(1);
        let mut bits = vec![0u64; words];
        for &idx in indices {
            if idx < len {
                bits[idx / 64] |= 1u64 << (idx % 64);
            }
        }
        Self::PartiallyFiltered(bits)
    }

    #[inline]
    pub fn is_filtered(&self, char_idx: usize) -> bool {
        match self {
            Self::PassThrough => false,
            Self::FullyFiltered => true,
            Self::PartiallyFiltered(words) => {
                let w = char_idx / 64;
                let b = char_idx % 64;
                words.get(w).is_some_and(|word| (word & (1u64 << b)) != 0)
            }
        }
    }

    /// Vanilla `FilterMask.apply(String)`: returns `None` when fully filtered,
    /// or replaces masked characters with `'#'`.
    pub fn apply(&self, raw: &str) -> Option<String> {
        match self {
            Self::PassThrough => Some(raw.to_string()),
            Self::FullyFiltered => None,
            Self::PartiallyFiltered(_) => {
                let mut out = String::with_capacity(raw.len());
                for (i, ch) in raw.chars().enumerate() {
                    if self.is_filtered(i) {
                        out.push('#');
                    } else {
                        out.push(ch);
                    }
                }
                Some(out)
            }
        }
    }

    #[inline]
    pub fn as_packet_mask(&self) -> FilterMask<'_> {
        match self {
            Self::PassThrough => FilterMask::PassThrough,
            Self::FullyFiltered => FilterMask::FullyFiltered,
            Self::PartiallyFiltered(words) => FilterMask::PartiallyFiltered(words),
        }
    }
}

/// Vanilla `net.minecraft.server.network.FilteredText`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilteredText {
    raw: String,
    mask: OwnedFilterMask,
}

impl FilteredText {
    pub fn pass_through(raw: impl Into<String>) -> Self {
        Self { raw: raw.into(), mask: OwnedFilterMask::PassThrough }
    }

    pub fn fully_filtered(raw: impl Into<String>) -> Self {
        Self { raw: raw.into(), mask: OwnedFilterMask::FullyFiltered }
    }

    pub fn with_mask(raw: impl Into<String>, mask: OwnedFilterMask) -> Self {
        Self { raw: raw.into(), mask }
    }

    #[inline]
    pub fn raw(&self) -> &str {
        &self.raw
    }

    #[inline]
    pub fn mask(&self) -> &OwnedFilterMask {
        &self.mask
    }

    #[inline]
    pub fn is_filtered(&self) -> bool {
        !matches!(self.mask, OwnedFilterMask::PassThrough)
    }

    /// Returns filtered text for clients with `text_filtering = true`, or raw text otherwise.
    pub fn for_viewer(&self, viewer_filtering_enabled: bool) -> Option<String> {
        if !viewer_filtering_enabled {
            return Some(self.raw.clone());
        }
        self.mask.apply(&self.raw)
    }

    pub fn filtered_or_empty(&self) -> String {
        self.mask.apply(&self.raw).unwrap_or_default()
    }
}

/// Vanilla `ServerTextFilter.IgnoreStrategy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IgnoreStrategy {
    Never,
    Select(usize),
    All,
}

impl IgnoreStrategy {
    #[inline]
    pub fn should_fully_filter(self, _raw: &str, removed_chars: usize) -> bool {
        match self {
            Self::Never => false,
            Self::Select(threshold) => removed_chars >= threshold,
            Self::All => removed_chars > 0,
        }
    }
}

/// Sender metadata attached to asynchronous text filtering requests (`GameProfile`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextFilterSender {
    pub id: Uuid,
    pub name: String,
}

/// Completed off-tick text filtering result delivered back to the game thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextFilterReply {
    pub tag: u64,
    pub filtered: Vec<FilteredText>,
}

enum TextFilterJob {
    Filter {
        tag: u64,
        sender: TextFilterSender,
        texts: Vec<String>,
    },
    Join(TextFilterSender),
    Leave(TextFilterSender),
}

/// Non-blocking game-thread handle to the off-tick async HTTP text filter worker.
#[derive(Clone)]
pub struct AsyncTextFilterHandle {
    tx: tokio::sync::mpsc::Sender<TextFilterJob>,
    rx: crossbeam_channel::Receiver<TextFilterReply>,
}

impl AsyncTextFilterHandle {
    /// Queues a batch of strings (chat, sign lines, book pages, item name) for off-tick filtering.
    /// Never blocks the game thread; returns `false` if the worker queue is full or closed.
    #[inline]
    pub fn submit(&self, tag: u64, sender: TextFilterSender, texts: Vec<String>) -> bool {
        self.tx
            .try_send(TextFilterJob::Filter { tag, sender, texts })
            .is_ok()
    }

    #[inline]
    pub fn submit_one(&self, tag: u64, sender: TextFilterSender, text: String) -> bool {
        self.submit(tag, sender, vec![text])
    }

    #[inline]
    pub fn notify_join(&self, sender: TextFilterSender) {
        let _ = self.tx.try_send(TextFilterJob::Join(sender));
    }

    #[inline]
    pub fn notify_leave(&self, sender: TextFilterSender) {
        let _ = self.tx.try_send(TextFilterJob::Leave(sender));
    }

    /// Drains one completed filter result without blocking.
    #[inline]
    pub fn try_recv(&self) -> Option<TextFilterReply> {
        self.rx.try_recv().ok()
    }
}

fn resolve_endpoint_url(base: &str, path: &str) -> String {
    let b = base.trim_end_matches('/');
    let p = path.trim_start_matches('/');
    if p.is_empty() {
        b.to_string()
    } else {
        format!("{b}/{p}")
    }
}

/// Server-wide text filter initialized from `Config.text_filtering_config` & `text_filtering_version`.
#[derive(Debug, Clone)]
pub struct ServerTextFilter {
    version: i32,
    api_endpoint: Option<String>,
    chat_url: Option<String>,
    join_url: Option<String>,
    leave_url: Option<String>,
    is_legacy_chat_endpoint: bool,
    auth_header: Option<String>,
    rule_id: i32,
    server_id: String,
    room_id: String,
    fully_filtered_events: Vec<String>,
    timeout_ms: u64,
    blocked_words: Vec<String>,
    ignore_strategy: IgnoreStrategy,
    http: Option<reqwest::Client>,
}

impl ServerTextFilter {
    /// Vanilla `ServerTextFilter.createFromConfig(DedicatedServerProperties)`.
    /// Returns `None` when `text-filtering-config` is blank or version is unsupported.
    pub fn from_config(cfg: &Config) -> Option<Arc<Self>> {
        Self::from_raw(&cfg.text_filtering_config, cfg.text_filtering_version).map(Arc::new)
    }

    pub fn from_raw(raw_config: &str, version: i32) -> Option<Self> {
        let trimmed = raw_config.trim();
        if trimmed.is_empty() {
            return None;
        }
        if version != 0 && version != 1 {
            tracing::warn!("Could not create text filter - unsupported text filtering version {version}");
            return None;
        }
        let parsed: Value = serde_json::from_str(trimmed).ok()?;
        let obj = parsed.as_object()?;
        let api_endpoint = obj
            .get("apiServer")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let blocked_words = obj
            .get("blockedWords")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_ascii_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        let ignore_strategy = match obj.get("hashesToDrop").and_then(Value::as_i64) {
            Some(n) if n < 0 => IgnoreStrategy::Never,
            Some(0) => IgnoreStrategy::All,
            Some(n) => IgnoreStrategy::Select(n as usize),
            None => IgnoreStrategy::Never,
        };
        let rule_id = obj.get("ruleId").and_then(Value::as_i64).unwrap_or(1) as i32;
        let server_id = obj
            .get("serverId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let room_id = obj
            .get("roomId")
            .and_then(Value::as_str)
            .unwrap_or("Java:Chat")
            .to_string();
        let timeout_ms = obj
            .get("connectionReadTimeoutMs")
            .and_then(Value::as_u64)
            .unwrap_or(2000)
            .clamp(100, 30_000);
        let fully_filtered_events = obj
            .get("fullyFilteredEvents")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default();

        let (chat_url, join_url, leave_url, is_legacy_chat_endpoint, auth_header) =
            if let Some(ref base) = api_endpoint {
                if version == 0 {
                    let endpoints = obj.get("endpoints").and_then(Value::as_object);
                    let chat_ep = endpoints
                        .and_then(|e| e.get("chat"))
                        .and_then(Value::as_str)
                        .unwrap_or("v1/chat");
                    let join_ep = endpoints
                        .and_then(|e| e.get("join"))
                        .and_then(Value::as_str)
                        .unwrap_or("v1/join");
                    let leave_ep = endpoints
                        .and_then(|e| e.get("leave"))
                        .and_then(Value::as_str)
                        .unwrap_or("v1/leave");
                    let auth = obj
                        .get("apiKey")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(|k| {
                            format!(
                                "Basic {}",
                                base64::engine::general_purpose::STANDARD.encode(k.as_bytes())
                            )
                        });
                    (
                        Some(resolve_endpoint_url(base, chat_ep)),
                        Some(resolve_endpoint_url(base, join_ep)),
                        Some(resolve_endpoint_url(base, leave_ep)),
                        chat_ep == "v1/chat",
                        auth,
                    )
                } else {
                    let api_path = obj
                        .get("apiPath")
                        .and_then(Value::as_str)
                        .unwrap_or("/v1/filter");
                    let auth = obj
                        .get("bearerToken")
                        .or_else(|| obj.get("apiKey"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(|tok| format!("Bearer {tok}"));
                    (
                        Some(resolve_endpoint_url(base, api_path)),
                        None,
                        None,
                        false,
                        auth,
                    )
                }
            } else {
                (None, None, None, true, None)
            };

        let http = chat_url.as_ref().and_then(|_| {
            reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(15))
                .timeout(Duration::from_millis(timeout_ms))
                .user_agent(format!("Minecraft server{}", rine_protocol::VERSION_NAME))
                .build()
                .ok()
        });

        Some(Self {
            version,
            api_endpoint,
            chat_url,
            join_url,
            leave_url,
            is_legacy_chat_endpoint,
            auth_header,
            rule_id,
            server_id,
            room_id,
            fully_filtered_events,
            timeout_ms,
            blocked_words,
            ignore_strategy,
            http,
        })
    }

    #[inline]
    pub fn version(&self) -> i32 {
        self.version
    }

    #[inline]
    pub fn api_endpoint(&self) -> Option<&str> {
        self.api_endpoint.as_deref()
    }

    #[inline]
    pub fn has_remote_api(&self) -> bool {
        self.chat_url.is_some()
    }

    #[inline]
    pub fn timeout_ms(&self) -> u64 {
        self.timeout_ms
    }

    /// Synchronously filters a single string (chat, anvil rename, sign line) using
    /// configured local rules with zero network I/O.
    pub fn filter_message(&self, raw: &str) -> FilteredText {
        if raw.is_empty() || self.blocked_words.is_empty() {
            return FilteredText::pass_through(raw);
        }
        let lower: Vec<char> = raw.chars().map(|c| c.to_ascii_lowercase()).collect();
        let mut filtered_indices = Vec::new();
        for word in &self.blocked_words {
            let needle: Vec<char> = word.chars().collect();
            if needle.is_empty() || needle.len() > lower.len() {
                continue;
            }
            for start in 0..=(lower.len() - needle.len()) {
                if lower[start..start + needle.len()] == needle[..] {
                    for idx in start..(start + needle.len()) {
                        filtered_indices.push(idx);
                    }
                }
            }
        }
        if filtered_indices.is_empty() {
            return FilteredText::pass_through(raw);
        }
        filtered_indices.sort_unstable();
        filtered_indices.dedup();
        if self.ignore_strategy.should_fully_filter(raw, filtered_indices.len()) {
            return FilteredText::fully_filtered(raw);
        }
        let mask = OwnedFilterMask::from_filtered_indices(lower.len(), &filtered_indices);
        FilteredText::with_mask(raw, mask)
    }

    /// Filters a bundle of strings (e.g. sign lines or book pages).
    pub fn filter_bundle(&self, lines: &[String]) -> Vec<FilteredText> {
        lines.iter().map(|l| self.filter_message(l)).collect()
    }

    /// Filters all 4 lines of a sign (`ServerGamePacketListenerImpl.handleSignUpdate`).
    pub fn filter_sign_lines(&self, lines: &[String; 4]) -> [FilteredText; 4] {
        [
            self.filter_message(&lines[0]),
            self.filter_message(&lines[1]),
            self.filter_message(&lines[2]),
            self.filter_message(&lines[3]),
        ]
    }

    /// Filters all pages of a writable/written book (`ServerGamePacketListenerImpl.handleEditBook`).
    pub fn filter_book_pages(&self, pages: &[String]) -> Vec<FilteredText> {
        self.filter_bundle(pages)
    }

    /// Filters an anvil rename item name (`ServerGamePacketListenerImpl.handleRenameItem`).
    pub fn filter_item_name(&self, name: &str) -> FilteredText {
        self.filter_message(name)
    }

    /// Encodes the exact Vanilla v0 (`LegacyTextFilter`) or v1 (`PlayerSafetyServiceTextFilter`)
    /// JSON request body.
    pub fn build_request_payload(&self, sender: &TextFilterSender, message: &str) -> Value {
        if self.version == 0 {
            if self.is_legacy_chat_endpoint {
                json!({
                    "rule": self.rule_id,
                    "server": self.server_id,
                    "room": self.room_id,
                    "player": sender.id.to_string(),
                    "player_display_name": sender.name,
                    "text": message,
                    "language": "*",
                })
            } else {
                json!({
                    "rule_id": self.rule_id.to_string(),
                    "category": self.server_id,
                    "subcategory": self.room_id,
                    "user_id": sender.id.to_string(),
                    "user_display_name": sender.name,
                    "text": message,
                    "language": "*",
                })
            }
        } else {
            json!({
                "userId": sender.id.to_string(),
                "userDisplayName": sender.name,
                "server": self.server_id,
                "room": self.room_id,
                "area": "JavaChatRealms",
                "data": message,
                "language": "*",
            })
        }
    }

    /// Parses a Vanilla HTTP filter JSON response into a [`FilteredText`] using `ignore_strategy`.
    /// Supports both v0 (`LegacyTextFilter`: `response`/`hashed`/`hashes`) and
    /// v1 (`PlayerSafetyServiceTextFilter`: `result.{filtered,events,redactedTextIndex}`).
    pub fn parse_remote_response(&self, raw: &str, response: &Value) -> FilteredText {
        if self.version == 1 {
            if let Some(result) = response.get("result").and_then(Value::as_object) {
                let filtered = result
                    .get("filtered")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                if !filtered {
                    return FilteredText::pass_through(raw);
                }
                if let Some(events) = result.get("events").and_then(Value::as_array) {
                    for ev in events {
                        if let Some(ev_id) = ev.get("id").and_then(Value::as_str) {
                            if self.fully_filtered_events.iter().any(|e| e == ev_id) {
                                return FilteredText::fully_filtered(raw);
                            }
                        }
                    }
                }
                let arr = result
                    .get("redactedTextIndex")
                    .and_then(Value::as_array);
                return self.mask_from_json_indices(raw, arr);
            }
        }
        if response.get("response").and_then(Value::as_bool) == Some(true) {
            return FilteredText::pass_through(raw);
        }
        if let Some(arr) = response.get("hashes").and_then(Value::as_array) {
            return self.mask_from_json_indices(raw, Some(arr));
        }
        if response.get("response").and_then(Value::as_bool) == Some(false)
            && response.get("hashed").is_none()
        {
            return FilteredText::fully_filtered(raw);
        }
        FilteredText::pass_through(raw)
    }

    fn mask_from_json_indices(&self, raw: &str, arr: Option<&Vec<Value>>) -> FilteredText {
        let Some(arr) = arr else {
            return FilteredText::pass_through(raw);
        };
        let indices: Vec<usize> = arr
            .iter()
            .filter_map(Value::as_u64)
            .map(|n| n as usize)
            .collect();
        if indices.is_empty() {
            return FilteredText::pass_through(raw);
        }
        if self.ignore_strategy.should_fully_filter(raw, indices.len()) {
            return FilteredText::fully_filtered(raw);
        }
        let char_len = raw.chars().count();
        FilteredText::with_mask(raw, OwnedFilterMask::from_filtered_indices(char_len, &indices))
    }

    /// Filters a single string off-tick using the configured HTTP endpoint (or fast local
    /// `blockedWords` when no `apiServer` is configured). Matches Vanilla fail-closed behavior
    /// (`FilteredText::fully_filtered`) on remote HTTP failure.
    pub async fn filter_message_async(&self, sender: &TextFilterSender, raw: &str) -> FilteredText {
        if raw.is_empty() {
            return FilteredText::pass_through(raw);
        }
        let (Some(url), Some(client)) = (&self.chat_url, &self.http) else {
            return self.filter_message(raw);
        };
        let payload = self.build_request_payload(sender, raw);
        let mut req = client
            .post(url)
            .header("Accept", "application/json")
            .json(&payload);
        if let Some(ref auth) = self.auth_header {
            req = req.header("Authorization", auth);
        }
        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                if status.as_u16() == 204 {
                    return FilteredText::pass_through(raw);
                }
                if !status.is_success() {
                    tracing::warn!("Text filter HTTP request to {url} failed with {status}");
                    return FilteredText::fully_filtered(raw);
                }
                match resp.json::<Value>().await {
                    Ok(body) => self.parse_remote_response(raw, &body),
                    Err(e) => {
                        tracing::warn!("Text filter returned invalid JSON from {url}: {e}");
                        FilteredText::fully_filtered(raw)
                    }
                }
            }
            Err(e) => {
                tracing::warn!("Failed to validate message via text filter {url}: {e}");
                FilteredText::fully_filtered(raw)
            }
        }
    }

    /// Filters a bundle of strings off-tick (e.g. sign lines or book pages).
    pub async fn filter_bundle_async(
        &self,
        sender: &TextFilterSender,
        lines: &[String],
    ) -> Vec<FilteredText> {
        let mut out = Vec::with_capacity(lines.len());
        for line in lines {
            out.push(self.filter_message_async(sender, line).await);
        }
        out
    }

    async fn send_join_or_leave(&self, url: &str, sender: &TextFilterSender) {
        let Some(client) = &self.http else { return };
        let payload = json!({
            "server": self.server_id,
            "room": self.room_id,
            "user_id": sender.id.to_string(),
            "user_display_name": sender.name,
        });
        let mut req = client.post(url).json(&payload);
        if let Some(ref auth) = self.auth_header {
            req = req.header("Authorization", auth);
        }
        if let Err(e) = req.send().await {
            tracing::warn!("Failed to send text-filter join/leave to {url}: {e}");
        }
    }

    /// Spawns a background tokio task that processes text-filter jobs off-tick and wakes
    /// the game loop when replies arrive.
    pub fn spawn_worker(
        self: &Arc<Self>,
        rt: &tokio::runtime::Handle,
        wake: crossbeam_channel::Sender<()>,
    ) -> AsyncTextFilterHandle {
        let (job_tx, mut job_rx) = tokio::sync::mpsc::channel::<TextFilterJob>(1024);
        let (reply_tx, reply_rx) = crossbeam_channel::unbounded::<TextFilterReply>();
        let filter = Arc::clone(self);
        rt.spawn(async move {
            while let Some(job) = job_rx.recv().await {
                let f = Arc::clone(&filter);
                let reply_tx = reply_tx.clone();
                let wake = wake.clone();
                tokio::spawn(async move {
                    match job {
                        TextFilterJob::Filter { tag, sender, texts } => {
                            let filtered = f.filter_bundle_async(&sender, &texts).await;
                            let _ = reply_tx.send(TextFilterReply { tag, filtered });
                            let _ = wake.try_send(());
                        }
                        TextFilterJob::Join(sender) => {
                            if let Some(ref url) = f.join_url {
                                f.send_join_or_leave(url, &sender).await;
                            }
                        }
                        TextFilterJob::Leave(sender) => {
                            if let Some(ref url) = f.leave_url {
                                f.send_join_or_leave(url, &sender).await;
                            }
                        }
                    }
                });
            }
        });
        AsyncTextFilterHandle { tx: job_tx, rx: reply_rx }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_filter_parses_config_masks_words_and_respects_viewer_flag() {
        let cfg = Config {
            text_filtering_config: r#"{"blockedWords":["badword"],"hashesToDrop":-1}"#.into(),
            text_filtering_version: 0,
            ..Config::default()
        };
        let filter = ServerTextFilter::from_config(&cfg).expect("filter created");
        let res = filter.filter_message("hello BadWord world");
        assert!(res.is_filtered());
        assert_eq!(res.for_viewer(false).as_deref(), Some("hello BadWord world"));
        assert_eq!(res.for_viewer(true).as_deref(), Some("hello ####### world"));

        let clean = filter.filter_message("completely safe");
        assert!(!clean.is_filtered());
        assert_eq!(clean.mask(), &OwnedFilterMask::PassThrough);

        // hashesToDrop = 0 -> IgnoreStrategy::All -> fully filtered
        let strict = ServerTextFilter::from_raw(r#"{"blockedWords":["oops"],"hashesToDrop":0}"#, 1)
            .expect("v1 filter");
        let f = strict.filter_message("say oops");
        assert_eq!(f.mask(), &OwnedFilterMask::FullyFiltered);
        assert_eq!(f.for_viewer(true), None);
        assert_eq!(f.filtered_or_empty(), "");

        // Unsupported version rejected
        assert!(ServerTextFilter::from_raw(r#"{"blockedWords":["a"]}"#, 99).is_none());
    }

    #[test]
    fn text_filter_parses_remote_hashes_and_bundles() {
        let filter = ServerTextFilter::from_raw(r#"{"apiServer":"https://example.invalid"}"#, 0)
            .expect("api filter");
        assert_eq!(filter.api_endpoint(), Some("https://example.invalid"));
        let remote = filter.parse_remote_response("abcdef", &serde_json::json!({"hashes": [1, 3, 5]}));
        assert_eq!(remote.for_viewer(true).as_deref(), Some("a#c#e#"));
        let bundle = filter.filter_bundle(&["line1".into(), "line2".into()]);
        assert_eq!(bundle.len(), 2);

        let local = ServerTextFilter::from_raw(r#"{"blockedWords":["bad"],"hashesToDrop":-1}"#, 0)
            .expect("local filter");
        let sign = local.filter_sign_lines(&[
            "ok".into(),
            "bad sign".into(),
            "".into(),
            "good".into(),
        ]);
        assert_eq!(sign[0].for_viewer(true).as_deref(), Some("ok"));
        assert_eq!(sign[1].for_viewer(true).as_deref(), Some("### sign"));
        let book = local.filter_book_pages(&["page one".into(), "bad page".into()]);
        assert_eq!(book[1].for_viewer(true).as_deref(), Some("### page"));
        assert_eq!(local.filter_item_name("bad sword").for_viewer(true).as_deref(), Some("### sword"));
    }

    #[tokio::test]
    async fn async_http_text_filter_supports_v0_legacy_v1_pss_and_nonblocking_worker() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        async fn spawn_mock_http(response_body: &'static str) -> (String, tokio::sync::oneshot::Receiver<String>) {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let (tx, rx) = tokio::sync::oneshot::channel();
            tokio::spawn(async move {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let _ = tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response_body.len(),
                        response_body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                }
            });
            (format!("http://{addr}"), rx)
        }

        let sender = TextFilterSender { id: Uuid::nil(), name: "Steve".into() };

        // 1. v0 LegacyTextFilter with Basic auth & partial hashes
        let (v0_base, v0_req) = spawn_mock_http(r#"{"response":false,"hashed":"hi ###","hashes":[3,4,5]}"#).await;
        let v0_cfg = json!({
            "apiServer": v0_base,
            "apiKey": "my-secret-key",
            "ruleId": 2,
            "serverId": "srv1",
            "roomId": "Java:Chat",
            "hashesToDrop": -1
        })
        .to_string();
        let v0 = Arc::new(ServerTextFilter::from_raw(&v0_cfg, 0).expect("v0 filter"));
        assert!(v0.has_remote_api());
        let (wake_tx, _wake_rx) = crossbeam_channel::bounded(1);
        let worker = v0.spawn_worker(&tokio::runtime::Handle::current(), wake_tx);
        assert!(worker.submit_one(42, sender.clone(), "hi bad".into()));
        let reply = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Some(r) = worker.try_recv() {
                    return r;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("v0 reply");
        assert_eq!(reply.tag, 42);
        assert_eq!(reply.filtered[0].for_viewer(true).as_deref(), Some("hi ###"));
        let raw_http = v0_req.await.unwrap();
        assert!(raw_http.contains("POST /v1/chat "));
        assert!(raw_http.to_ascii_lowercase().contains("authorization: basic "));

        // 2. v1 PlayerSafetyServiceTextFilter with Bearer auth & redactedTextIndex / fullyFilteredEvents
        let (v1_base, v1_req) = spawn_mock_http(
            r#"{"result":{"filtered":true,"redactedTextIndex":[0,1,2],"events":[{"id":"profanity"}]}}"#,
        )
        .await;
        let v1_cfg = json!({
            "apiServer": v1_base,
            "apiPath": "/v1/safety",
            "bearerToken": "tok-123",
            "fullyFilteredEvents": ["severe"]
        })
        .to_string();
        let v1 = ServerTextFilter::from_raw(&v1_cfg, 1).expect("v1 filter");
        let res = v1.filter_message_async(&sender, "bad ok").await;
        assert_eq!(res.for_viewer(true).as_deref(), Some("### ok"));
        let raw_v1 = v1_req.await.unwrap();
        assert!(raw_v1.contains("POST /v1/safety "));
        assert!(raw_v1.to_ascii_lowercase().contains("authorization: bearer tok-123"));

        // Event listed in fullyFilteredEvents forces FullyFiltered
        let severe = v1.parse_remote_response(
            "bad ok",
            &json!({"result":{"filtered":true,"redactedTextIndex":[0],"events":[{"id":"severe"}]}}),
        );
        assert_eq!(severe.mask(), &OwnedFilterMask::FullyFiltered);
    }
}
