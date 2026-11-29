//! Server list status (`ServerStatus`), `server-icon.png` favicon loader
//! (`MinecraftServer.loadStatusIcon`), live player sample snapshot, and
//! `ClientboundServerDataPacket` builder.

use base64::Engine;
use bytes::{Bytes, BytesMut};
use parking_lot::RwLock;
use rand::seq::SliceRandom;
use rine_protocol::frame::packet;
use rine_protocol::ids::play;
use rine_protocol::text::{json_str, Text};
use rine_protocol::{Writer, PROTOCOL_VERSION, VERSION_NAME};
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

/// Builds the vanilla `ServerStatus` JSON response (`ServerStatus.CODEC`).
pub fn build_status_json(
    motd: &str,
    max_players: u32,
    online_fallback: usize,
    hide_online: bool,
    snapshot: &PlayerSnapshot,
    icon: Option<&ServerIcon>,
) -> String {
    let (snap_count, sample) = snapshot.sample_json(hide_online);
    let online = snap_count.max(online_fallback);
    let mut json = format!(
        "{{\"version\":{{\"name\":\"{VERSION_NAME}\",\"protocol\":{PROTOCOL_VERSION}}},\"players\":{{\"max\":{max_players},\"online\":{online},\"sample\":{sample}}},\"description\":{},\"enforcesSecureChat\":false",
        json_str(motd)
    );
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
        Text::plain(motd).write_network_nbt(b);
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
        assert!(hv["players"]["sample"].as_array().unwrap().is_empty());
        assert!(hv.get("favicon").is_none());
    }
}
