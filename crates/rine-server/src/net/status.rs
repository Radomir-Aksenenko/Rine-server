//! Server list status (`ServerStatus`), `server-icon.png` favicon loader
//! (`MinecraftServer.loadStatusIcon`), live player sample snapshot, and
//! `ClientboundServerDataPacket` builder.

use base64::Engine;
use bytes::{Bytes, BytesMut};
use parking_lot::RwLock;
use rand::seq::SliceRandom;
use rine_protocol::frame::packet;
use rine_protocol::ids::play;
use rine_protocol::text::{json_str, Content, Text};
use rine_protocol::{Writer, PROTOCOL_VERSION, VERSION_NAME};
use serde_json::Value;
use std::path::Path;
use uuid::Uuid;

const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const MAX_SAMPLE: usize = 12;
/// `MinecraftServer.ANONYMOUS_PLAYER_PROFILE`
const ANONYMOUS_UUID: Uuid = Uuid::nil();
const ANONYMOUS_NAME: &str = "Anonymous Player";

/// Preloaded and validated 64x64 PNG server icon.
#[derive(Clone)]
pub struct ServerIcon {
    raw_png: Bytes,
    data_uri: String,
}

impl ServerIcon {
    /// Loads `server-icon.png` or `<world_dir>/icon.png` (`MinecraftServer.loadStatusIcon`).
    pub fn load(world_dir: &str) -> Option<Self> {
        let candidates = [Path::new("server-icon.png").to_path_buf(), Path::new(world_dir).join("icon.png")];
        for path in candidates {
            if !path.is_file() {
                continue;
            }
            match std::fs::read(&path) {
                Ok(bytes) => match Self::from_png_bytes(bytes) {
                    Ok(icon) => {
                        tracing::info!("loaded server icon from {}", path.display());
                        return Some(icon);
                    }
                    Err(msg) => {
                        tracing::error!("couldn't load server icon {}: {msg}", path.display());
                        return None;
                    }
                },
                Err(e) => {
                    tracing::error!("couldn't read server icon {}: {e}", path.display());
                    return None;
                }
            }
        }
        None
    }

    /// Validates PNG signature + IHDR 64x64 dimensions (`PngInfo.fromBytes`).
    pub fn from_png_bytes(bytes: Vec<u8>) -> Result<Self, String> {
        let (w, h) = parse_png_dimensions(&bytes)?;
        if w != 64 || h != 64 {
            return Err(format!("Invalid world icon size [{w}, {h}], expected [64, 64]"));
        }
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        Ok(Self {
            raw_png: Bytes::from(bytes),
            data_uri: format!("data:image/png;base64,{b64}"),
        })
    }

    #[inline]
    pub fn raw_png(&self) -> &[u8] {
        &self.raw_png
    }

    #[inline]
    pub fn data_uri(&self) -> &str {
        &self.data_uri
    }
}

fn parse_png_dimensions(bytes: &[u8]) -> Result<(u32, u32), String> {
    if bytes.len() < 24 || &bytes[0..8] != PNG_SIG || &bytes[12..16] != b"IHDR" {
        return Err("not a valid PNG file".into());
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Ok((w, h))
}

#[derive(Debug, Clone)]
pub struct ListedPlayer {
    pub uuid: Uuid,
    pub name: String,
    pub allows_listing: bool,
}

/// Lock-free-friendly snapshot of currently online players for status pings and
/// GS4 Query. Updated only on join/leave/client_information change, never per tick.
#[derive(Default)]
pub struct PlayerSnapshot {
    players: RwLock<Vec<ListedPlayer>>,
}

impl PlayerSnapshot {
    pub fn replace(&self, list: Vec<ListedPlayer>) {
        *self.players.write() = list;
    }

    pub fn count(&self) -> usize {
        self.players.read().len()
    }

    pub fn names(&self) -> Vec<String> {
        self.players.read().iter().map(|p| p.name.clone()).collect()
    }

    pub fn sample_json(&self, hide_online: bool) -> (usize, String) {
        let guard = self.players.read();
        let count = guard.len();
        if hide_online || count == 0 {
            return (count, "[]".into());
        }
        let mut indices: Vec<usize> = (0..count).collect();
        let mut rng = rand::thread_rng();
        indices.shuffle(&mut rng);
        indices.truncate(MAX_SAMPLE);
        let mut out = String::from("[");
        for (i, idx) in indices.into_iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let p = &guard[idx];
            if p.allows_listing {
                out.push_str("{\"name\":");
                out.push_str(&json_str(&p.name));
                out.push_str(",\"id\":\"");
                out.push_str(&p.uuid.to_string());
                out.push_str("\"}");
            } else {
                out.push_str("{\"name\":");
                out.push_str(&json_str(ANONYMOUS_NAME));
                out.push_str(",\"id\":\"");
                out.push_str(&ANONYMOUS_UUID.to_string());
                out.push_str("\"}");
            }
        }
        out.push(']');
        (count, out)
    }
}

/// Parses a vanilla JSON text component (`ComponentSerialization.CODEC`) into [`Text`].
/// Accepts JSON objects, arrays, strings, numbers, and booleans.
pub fn parse_json_text(raw: &str) -> Option<Text> {
    let val: Value = serde_json::from_str(raw).ok()?;
    text_from_json_value(&val)
}

/// Parses `raw` as a JSON text component when it starts with `{` or `[`,
/// falling back to `Text::plain(raw)` for ordinary plain-text MOTDs.
pub fn parse_text_or_plain(raw: &str) -> Text {
    let trimmed = raw.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Some(t) = parse_json_text(trimmed) {
            return t;
        }
    }
    Text::plain(raw)
}

fn text_from_json_value(val: &Value) -> Option<Text> {
    match val {
        Value::String(s) => Some(Text::plain(s.clone())),
        Value::Bool(b) => Some(Text::plain(b.to_string())),
        Value::Number(n) => Some(Text::plain(n.to_string())),
        Value::Array(arr) => {
            let mut it = arr.iter();
            let mut root = text_from_json_value(it.next()?)?;
            for elem in it {
                if let Some(child) = text_from_json_value(elem) {
                    root.extra.push(child);
                }
            }
            Some(root)
        }
        Value::Object(map) => {
            let mut out = if let Some(key) = map.get("translate").and_then(Value::as_str) {
                let fallback = map.get("fallback").and_then(Value::as_str).map(str::to_string);
                let with = map
                    .get("with")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(text_from_json_value).collect())
                    .unwrap_or_default();
                Text {
                    content: Content::Translate { key: key.to_string().into(), fallback, with },
                    ..Default::default()
                }
            } else if let Some(kb) = map.get("keybind").and_then(Value::as_str) {
                Text { content: Content::Keybind(kb.to_string()), ..Default::default() }
            } else {
                let text = map.get("text").and_then(Value::as_str).unwrap_or("").to_string();
                Text::plain(text)
            };
            if let Some(c) = map.get("color").and_then(Value::as_str) {
                out.color = Some(c.to_string().into());
            }
            out.bold = map.get("bold").and_then(Value::as_bool);
            out.italic = map.get("italic").and_then(Value::as_bool);
            out.underlined = map.get("underlined").and_then(Value::as_bool);
            out.strikethrough = map.get("strikethrough").and_then(Value::as_bool);
            out.obfuscated = map.get("obfuscated").and_then(Value::as_bool);
            out.font = map.get("font").and_then(Value::as_str).map(str::to_string);
            out.insertion = map.get("insertion").and_then(Value::as_str).map(str::to_string);
            out.shadow_color = map.get("shadow_color").and_then(Value::as_i64).map(|v| v as i32);
            if let Some(extra) = map.get("extra").and_then(Value::as_array) {
                for elem in extra {
                    if let Some(child) = text_from_json_value(elem) {
                        out.extra.push(child);
                    }
                }
            }
            Some(out)
        }
        Value::Null => None,
    }
}

/// Builds the vanilla `ServerStatus` JSON response (`ServerStatus.CODEC`).
pub fn build_status_json(
    motd: &str,
    max_players: u32,
    online_fallback: usize,
    hide_online: bool,
    snapshot: &PlayerSnapshot,
    icon: Option<&ServerIcon>,
) -> String {
    build_status_json_with_secure(motd, max_players, online_fallback, hide_online, false, snapshot, icon)
}

/// Builds the vanilla `ServerStatus` JSON response with explicit `enforcesSecureChat`.
pub fn build_status_json_with_secure(
    motd: &str,
    max_players: u32,
    online_fallback: usize,
    hide_online: bool,
    enforces_secure_chat: bool,
    snapshot: &PlayerSnapshot,
    icon: Option<&ServerIcon>,
) -> String {
    let trimmed = motd.trim();
    let description_json = if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && parse_json_text(trimmed).is_some()
    {
        parse_json_text(trimmed).unwrap_or_else(|| Text::plain(motd)).to_json()
    } else {
        json_str(motd)
    };
    let mut json = format!(
        "{{\"version\":{{\"name\":\"{VERSION_NAME}\",\"protocol\":{PROTOCOL_VERSION}}}"
    );
    if !hide_online {
        let (snap_count, sample) = snapshot.sample_json(false);
        let online = snap_count.max(online_fallback);
        if sample == "[]" {
            json.push_str(&format!(",\"players\":{{\"max\":{max_players},\"online\":{online}}}"));
        } else {
            json.push_str(&format!(
                ",\"players\":{{\"max\":{max_players},\"online\":{online},\"sample\":{sample}}}"
            ));
        }
    }
    json.push_str(",\"description\":");
    json.push_str(&description_json);
    if enforces_secure_chat {
        json.push_str(",\"enforcesSecureChat\":true");
    }
    if let Some(icon) = icon {
        json.push_str(",\"favicon\":");
        json.push_str(&json_str(icon.data_uri()));
    }
    json.push('}');
    json
}

/// Builds `ClientboundServerDataPacket` (`play::C_SERVER_DATA`, id 88).
pub fn build_server_data_packet(motd: &str, icon: Option<&ServerIcon>) -> BytesMut {
    packet(play::C_SERVER_DATA, |b| {
        parse_text_or_plain(motd).write_network_nbt(b);
        match icon {
            Some(ic) => {
                b.w_bool(true);
                b.w_varint(ic.raw_png().len() as i32);
                b.w_slice(ic.raw_png());
            }
            None => b.w_bool(false),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_png(w: u32, h: u32) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(PNG_SIG);
        v.extend_from_slice(&13u32.to_be_bytes());
        v.extend_from_slice(b"IHDR");
        v.extend_from_slice(&w.to_be_bytes());
        v.extend_from_slice(&h.to_be_bytes());
        v.extend_from_slice(&[8, 6, 0, 0, 0]);
        v
    }

    #[test]
    fn icon_accepts_64x64_and_rejects_other_sizes() {
        let ok = ServerIcon::from_png_bytes(fake_png(64, 64)).expect("valid 64x64");
        assert!(ok.data_uri().starts_with("data:image/png;base64,"));
        assert!(ServerIcon::from_png_bytes(fake_png(32, 64)).is_err());
        assert!(ServerIcon::from_png_bytes(b"not a png".to_vec()).is_err());
    }

    #[test]
    fn status_json_respects_allows_listing_and_hide_online() {
        let snap = PlayerSnapshot::default();
        let u1 = Uuid::parse_str("069a79f4-44e9-4726-a5be-fca90e38aaf5").unwrap();
        let u2 = Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap();
        snap.replace(vec![
            ListedPlayer { uuid: u1, name: "Notch".into(), allows_listing: true },
            ListedPlayer { uuid: u2, name: "Secret".into(), allows_listing: false },
        ]);
        let icon = ServerIcon::from_png_bytes(fake_png(64, 64)).unwrap();
        let json = build_status_json("Hello", 20, 2, false, &snap, Some(&icon));
        let v: serde_json::Value = serde_json::from_str(&json).expect("valid json");
        assert_eq!(v["version"]["name"], VERSION_NAME);
        assert_eq!(v["version"]["protocol"], PROTOCOL_VERSION);
        assert_eq!(v["players"]["online"], 2);
        assert_eq!(v["players"]["sample"].as_array().unwrap().len(), 2);
        assert!(v["favicon"].as_str().unwrap().starts_with("data:image/png;base64,"));
        let names: Vec<&str> = v["players"]["sample"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"Notch"));
        assert!(names.contains(&"Anonymous Player"));
        assert!(!names.contains(&"Secret"));

        let hidden = build_status_json("Hello", 20, 2, true, &snap, None);
        let hv: serde_json::Value = serde_json::from_str(&hidden).expect("valid json");
        assert!(hv.get("players").is_none(), "players key must be omitted when hide_online_players=true");
        assert!(hv.get("favicon").is_none());
        assert!(hv.get("enforcesSecureChat").is_none(), "enforcesSecureChat=false must be omitted per vanilla CODEC");

        let empty_snap = PlayerSnapshot::default();
        let empty_json = build_status_json_with_secure("Hello", 20, 0, false, true, &empty_snap, None);
        let ev: serde_json::Value = serde_json::from_str(&empty_json).expect("valid json");
        assert!(ev["players"].get("sample").is_none(), "empty sample must be omitted per vanilla CODEC");
        assert_eq!(ev["enforcesSecureChat"], true);
    }

    #[test]
    fn status_json_and_server_data_support_json_motd_and_secure_chat() {
        let snap = PlayerSnapshot::default();
        let motd = r#"{"text":"Rine","color":"gold","bold":true,"extra":[{"text":" 26.3","color":"aqua"}]}"#;
        let json = build_status_json_with_secure(motd, 20, 0, false, true, &snap, None);
        let v: serde_json::Value = serde_json::from_str(&json).expect("valid json");
        assert_eq!(v["enforcesSecureChat"], true);
        assert_eq!(v["description"]["text"], "Rine");
        assert_eq!(v["description"]["color"], "gold");
        assert_eq!(v["description"]["bold"], true);
        assert_eq!(v["description"]["extra"][0]["text"], " 26.3");

        // ServerData packet encodes the parsed JSON component as a Compound NBT tag (0x0A), not bare String (0x08).
        let pkt = build_server_data_packet(motd, None);
        let mut r = rine_protocol::Reader::new(&pkt);
        assert_eq!(r.varint().unwrap(), play::C_SERVER_DATA);
        let tag = rine_protocol::nbt::read::read_network(&mut r).unwrap().expect("nbt tag");
        match tag {
            rine_protocol::nbt::Tag::Compound(fields) => {
                assert!(fields.iter().any(|(k, v)| k == "text" && *v == rine_protocol::nbt::Tag::String("Rine".into())));
                assert!(fields.iter().any(|(k, v)| k == "color" && *v == rine_protocol::nbt::Tag::String("gold".into())));
            }
            other => panic!("expected Compound NBT for JSON MOTD, got {other:?}"),
        }
        assert!(!r.bool().unwrap());
    }
}
