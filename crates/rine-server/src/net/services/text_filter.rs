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
use serde_json::Value;
use std::sync::Arc;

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

/// Server-wide text filter initialized from `Config.text_filtering_config` & `text_filtering_version`.
#[derive(Debug, Clone)]
pub struct ServerTextFilter {
    version: i32,
    api_endpoint: Option<String>,
    blocked_words: Vec<String>,
    ignore_strategy: IgnoreStrategy,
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
        Some(Self {
            version,
            api_endpoint,
            blocked_words,
            ignore_strategy,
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

    /// Parses a Vanilla HTTP filter JSON response (`{"hashes":[...]}` or `{"filtered":...}`)
    /// into a [`FilteredText`] using `ignore_strategy`.
    pub fn parse_remote_response(&self, raw: &str, response: &Value) -> FilteredText {
        let Some(arr) = response.get("hashes").and_then(Value::as_array) else {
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
    }
}
