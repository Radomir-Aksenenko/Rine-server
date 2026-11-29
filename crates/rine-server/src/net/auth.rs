//! Mojang session authentication (`hasJoined`) and profile/skin lookups
//! (`YggdrasilMinecraftSessionService`).
//!
//! All HTTP calls run asynchronously on the tokio network runtime with a
//! single shared connection-pooled `reqwest::Client`, never blocking the game
//! loop tick.

use parking_lot::RwLock;
use serde::Deserialize;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use uuid::Uuid;

const CACHE_TTL: Duration = Duration::from_secs(300);
const CACHE_MAX_ENTRIES: usize = 4096;
const MAX_PROPERTIES: usize = 16;

/// Verified player identity and signed profile properties (e.g. `textures`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameProfile {
    pub uuid: Uuid,
    pub name: String,
    pub properties: Vec<(String, String, Option<String>)>,
}

#[derive(Debug)]
pub enum AuthError {
    /// Mojang rejected the session (HTTP 204 / 404).
    /// Maps to vanilla `multiplayer.disconnect.unverified_username`.
    Unverified,
    /// Network, timeout, TLS, or 5xx error.
    /// Maps to vanilla `multiplayer.disconnect.authservers_down`.
    Unavailable(String),
}

#[derive(Deserialize)]
struct SessionProperty {
    name: String,
    value: String,
    #[serde(default)]
    signature: Option<String>,
}

#[derive(Deserialize)]
struct SessionResponse {
    id: String,
    name: String,
    #[serde(default)]
    properties: Vec<SessionProperty>,
}

#[derive(Deserialize)]
struct NameLookupResponse {
    id: String,
    name: String,
}

#[derive(Default)]
struct ProfileCache {
    by_uuid: HashMap<Uuid, (Instant, GameProfile)>,
    by_name: HashMap<String, (Instant, Uuid)>,
}

/// Shared async Mojang HTTP client with connection pooling and a bounded TTL
/// profile cache.
pub struct MojangClient {
    http: reqwest::Client,
    session_url: String,
    profile_name_url: String,
    session_profile_url: String,
    cache: RwLock<ProfileCache>,
}

impl MojangClient {
    pub fn new(session_url: String, profile_name_url: String, session_profile_url: String) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .connect_timeout(Duration::from_secs(5))
            .pool_max_idle_per_host(16)
            .user_agent("Rine/26.3")
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            http,
            session_url,
            profile_name_url,
            session_profile_url,
            cache: RwLock::new(ProfileCache::default()),
        }
    }

    /// Verifies a player's online-mode session against Mojang's `hasJoined` endpoint
    /// (`ServerLoginPacketListenerImpl.handleKey` -> `sessionService.hasJoinedServer`).
    pub async fn has_joined(
        &self,
        username: &str,
        server_hash: &str,
        ip: Option<&str>,
    ) -> Result<GameProfile, AuthError> {
        let mut url = format!(
            "{}?username={}&serverId={}",
            self.session_url,
            percent_encode(username),
            percent_encode(server_hash),
        );
        if let Some(ip) = ip {
            url.push_str("&ip=");
            url.push_str(&percent_encode(ip));
        }

        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(|e| AuthError::Unavailable(e.to_string()))?;

        let status = resp.status();
        if status == reqwest::StatusCode::NO_CONTENT || status == reqwest::StatusCode::NOT_FOUND {
            return Err(AuthError::Unverified);
        }
        if !status.is_success() {
            return Err(AuthError::Unavailable(format!("HTTP {status}")));
        }
        let body = resp
            .bytes()
            .await
            .map_err(|e| AuthError::Unavailable(e.to_string()))?;
        if body.is_empty() {
            return Err(AuthError::Unverified);
        }

        let parsed: SessionResponse = serde_json::from_slice(&body)
            .map_err(|e| AuthError::Unavailable(format!("bad session json: {e}")))?;
        let profile = parse_session_response(parsed)?;
        self.cache_insert(&profile);
        Ok(profile)
    }

    /// Looks up a full signed profile (UUID + name + textures) by UUID.
    pub async fn lookup_by_uuid(&self, uuid: Uuid) -> Option<GameProfile> {
        if let Some(hit) = self.cache_get_uuid(uuid) {
            return Some(hit);
        }
        let undashed = uuid.simple().to_string();
        let url = format!("{}/{undashed}?unsigned=false", self.session_profile_url.trim_end_matches('/'));
        let resp = self.http.get(&url).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let parsed: SessionResponse = resp.json().await.ok()?;
        let profile = parse_session_response(parsed).ok()?;
        self.cache_insert(&profile);
        Some(profile)
    }

    /// Looks up a full signed profile by username (name -> UUID -> signed properties).
    pub async fn lookup_by_name(&self, name: &str) -> Option<GameProfile> {
        if let Some(hit) = self.cache_get_name(name) {
            return Some(hit);
        }
        let url = format!("{}/{}", self.profile_name_url.trim_end_matches('/'), percent_encode(name));
        let resp = self.http.get(&url).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let basic: NameLookupResponse = resp.json().await.ok()?;
        let uuid = Uuid::parse_str(&basic.id).ok()?;
        if let Some(full) = self.lookup_by_uuid(uuid).await {
            return Some(full);
        }
        let fallback = GameProfile { uuid, name: basic.name, properties: Vec::new() };
        self.cache_insert(&fallback);
        Some(fallback)
    }

    fn cache_get_uuid(&self, uuid: Uuid) -> Option<GameProfile> {
        let guard = self.cache.read();
        let (ts, prof) = guard.by_uuid.get(&uuid)?;
        (ts.elapsed() < CACHE_TTL).then(|| prof.clone())
    }

    fn cache_get_name(&self, name: &str) -> Option<GameProfile> {
        let lower = name.to_ascii_lowercase();
        let guard = self.cache.read();
        let (ts, uuid) = guard.by_name.get(&lower)?;
        if ts.elapsed() >= CACHE_TTL {
            return None;
        }
        let (pts, prof) = guard.by_uuid.get(uuid)?;
        (pts.elapsed() < CACHE_TTL).then(|| prof.clone())
    }

    fn cache_insert(&self, profile: &GameProfile) {
        let now = Instant::now();
        let mut guard = self.cache.write();
        if guard.by_uuid.len() >= CACHE_MAX_ENTRIES {
            guard.by_uuid.retain(|_, (ts, _)| ts.elapsed() < CACHE_TTL);
            guard.by_name.retain(|_, (ts, _)| ts.elapsed() < CACHE_TTL);
            if guard.by_uuid.len() >= CACHE_MAX_ENTRIES {
                guard.by_uuid.clear();
                guard.by_name.clear();
            }
        }
        guard.by_name.insert(profile.name.to_ascii_lowercase(), (now, profile.uuid));
        guard.by_uuid.insert(profile.uuid, (now, profile.clone()));
    }
}

fn parse_session_response(parsed: SessionResponse) -> Result<GameProfile, AuthError> {
    let uuid = Uuid::parse_str(&parsed.id)
        .map_err(|e| AuthError::Unavailable(format!("bad uuid '{}': {e}", parsed.id)))?;
    let mut properties = Vec::with_capacity(parsed.properties.len().min(MAX_PROPERTIES));
    for prop in parsed.properties.into_iter().take(MAX_PROPERTIES) {
        // Vanilla ByteBufCodecs.GAME_PROFILE limits: name <= 64, value <= 32767, sig <= 1024 chars.
        if prop.name.chars().count() > 64 || prop.value.chars().count() > 32767 {
            continue;
        }
        let sig = prop.signature.filter(|s| s.chars().count() <= 1024);
        properties.push((prop.name, prop.value, sig));
    }
    Ok(GameProfile { uuid, name: parsed.name, properties })
}

/// RFC 3986 unreserved-safe percent encoding for URL query parameters and path segments.
pub fn percent_encode(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_mock_http(status_line: &'static str, body: &'static str) -> (String, tokio::sync::oneshot::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let _ = tx.send(req);
            let resp = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        });
        (format!("http://{addr}"), rx)
    }

    #[tokio::test]
    async fn has_joined_parses_uuid_name_and_signed_skin_textures() {
        let body = r#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"Notch","properties":[{"name":"textures","value":"eyJ0ZXh0dXJlcyI6e319","signature":"c2lnbmF0dXJl"}]}"#;
        let (base, req_rx) = spawn_mock_http("200 OK", body).await;
        let client = MojangClient::new(format!("{base}/hasJoined"), base.clone(), base);
        let prof = client
            .has_joined("Notch", "-7c9d5b00", Some("1.2.3.4"))
            .await
            .expect("verified");
        assert_eq!(prof.uuid, Uuid::parse_str("069a79f4-44e9-4726-a5be-fca90e38aaf5").unwrap());
        assert_eq!(prof.name, "Notch");
        assert_eq!(
            prof.properties,
            vec![("textures".into(), "eyJ0ZXh0dXJlcyI6e319".into(), Some("c2lnbmF0dXJl".into()))]
        );
        let req = req_rx.await.unwrap();
        assert!(req.starts_with("GET /hasJoined?username=Notch&serverId=-7c9d5b00&ip=1.2.3.4 HTTP/"));
    }

    #[tokio::test]
    async fn has_joined_204_returns_unverified() {
        let (base, _req_rx) = spawn_mock_http("204 No Content", "").await;
        let client = MojangClient::new(format!("{base}/hasJoined"), base.clone(), base);
        let err = client.has_joined("Fake", "abc", None).await.unwrap_err();
        assert!(matches!(err, AuthError::Unverified));
    }

    #[tokio::test]
    async fn has_joined_500_returns_unavailable() {
        let (base, _req_rx) = spawn_mock_http("500 Internal Server Error", "down").await;
        let client = MojangClient::new(format!("{base}/hasJoined"), base.clone(), base);
        let err = client.has_joined("Notch", "abc", None).await.unwrap_err();
        assert!(matches!(err, AuthError::Unavailable(_)));
    }
}
