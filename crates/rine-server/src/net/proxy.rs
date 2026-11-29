//! Proxy IP/UUID/skin forwarding support:
//! - Velocity modern forwarding (HMAC-SHA256 via `login::C_CUSTOM_QUERY` / `S_CUSTOM_QUERY_ANSWER`,
//!   matching Paper's `com.destroystokyo.paper.proxy.VelocityProxy`)
//! - BungeeCord legacy forwarding (`\0`-separated handshake hostname fields,
//!   matching `ServerHandshakePacketListenerImpl`)

use crate::net::auth::GameProfile;
use bytes::BytesMut;
use hmac::{Hmac, Mac};
use rine_protocol::frame::packet;
use rine_protocol::ids::login;
use rine_protocol::{Reader, Writer};
use serde::Deserialize;
use sha2::Sha256;
use std::net::IpAddr;
use subtle::ConstantTimeEq;
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

pub const VELOCITY_CHANNEL: &str = "velocity:player_info";
pub const VELOCITY_MAX_VERSION: u8 = 4;
const VELOCITY_SIG_LEN: usize = 32;
const MAX_PROPERTIES: i32 = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardedPlayer {
    pub ip: IpAddr,
    pub profile: GameProfile,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardedBungee {
    pub host: String,
    pub ip: IpAddr,
    pub uuid: Uuid,
    pub properties: Vec<(String, String, Option<String>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyError(pub &'static str);

impl std::fmt::Display for ProxyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for ProxyError {}

/// Builds the `ClientboundCustomQueryPacket` (`login::C_CUSTOM_QUERY`) sent to Velocity.
pub fn build_velocity_query(transaction_id: i32) -> BytesMut {
    packet(login::C_CUSTOM_QUERY, |b| {
        b.w_varint(transaction_id);
        b.w_str(VELOCITY_CHANNEL);
        b.w_u8(VELOCITY_MAX_VERSION);
    })
}

/// Validates and parses the body of `ServerboundCustomQueryAnswerPacket` (after the packet id).
pub fn parse_velocity_answer(
    secret: &[u8],
    expected_tx_id: i32,
    body: &[u8],
) -> Result<ForwardedPlayer, ProxyError> {
    if secret.is_empty() {
        return Err(ProxyError("Velocity forwarding secret is empty"));
    }
    let mut r = Reader::new(body);
    let tx_id = r.varint().map_err(|_| ProxyError("Malformed Velocity response"))?;
    if tx_id != expected_tx_id {
        return Err(ProxyError("Unexpected Velocity transaction id"));
    }
    let has_payload = r.bool().map_err(|_| ProxyError("Malformed Velocity response"))?;
    if !has_payload {
        return Err(ProxyError("This server requires you to connect with Velocity."));
    }
    let payload = r.rest();
    if payload.len() <= VELOCITY_SIG_LEN {
        return Err(ProxyError("Unable to verify player details"));
    }
    let (sig, signed_data) = payload.split_at(VELOCITY_SIG_LEN);
    let mut mac = HmacSha256::new_from_slice(secret)
        .map_err(|_| ProxyError("Invalid Velocity secret"))?;
    mac.update(signed_data);
    let expected = mac.finalize().into_bytes();
    if !bool::from(sig.ct_eq(&expected[..])) {
        return Err(ProxyError("Unable to verify player details"));
    }

    let mut d = Reader::new(signed_data);
    let version = d.varint().map_err(|_| ProxyError("Malformed Velocity payload"))?;
    if !(1..=VELOCITY_MAX_VERSION as i32).contains(&version) {
        return Err(ProxyError("Unsupported Velocity forwarding version"));
    }
    let ip_str = d.string(32767).map_err(|_| ProxyError("Malformed Velocity address"))?;
    let ip: IpAddr = ip_str.parse().map_err(|_| ProxyError("Invalid forwarded IP address"))?;
    let uuid = d.uuid().map_err(|_| ProxyError("Malformed Velocity UUID"))?;
    let name = d.string(16).map_err(|_| ProxyError("Malformed Velocity username"))?.to_string();
    let prop_count = d.varint().map_err(|_| ProxyError("Malformed Velocity properties"))?;
    if !(0..=MAX_PROPERTIES).contains(&prop_count) {
        return Err(ProxyError("Too many Velocity profile properties"));
    }
    let mut properties = Vec::with_capacity(prop_count as usize);
    for _ in 0..prop_count {
        let pname = d.string(64).map_err(|_| ProxyError("Malformed property name"))?.to_string();
        let pvalue = d.string(32767).map_err(|_| ProxyError("Malformed property value"))?.to_string();
        let has_sig = d.bool().map_err(|_| ProxyError("Malformed property signature flag"))?;
        let psig = if has_sig {
            Some(d.string(1024).map_err(|_| ProxyError("Malformed property signature"))?.to_string())
        } else {
            None
        };
        properties.push((pname, pvalue, psig));
    }
    Ok(ForwardedPlayer {
        ip,
        profile: GameProfile { uuid, name, properties },
    })
}

#[derive(Deserialize)]
struct BungeeProp {
    name: String,
    value: String,
    #[serde(default)]
    signature: Option<String>,
}

/// Parses BungeeCord legacy forwarding from handshake `hostName`:
/// `<real_host>\0<client_ip>\0<undashed_uuid>[\0<properties_json>]`.
pub fn parse_bungeecord_hostname(raw_host: &str) -> Result<ForwardedBungee, ProxyError> {
    let parts: Vec<&str> = raw_host.split('\0').collect();
    if parts.len() != 3 && parts.len() != 4 {
        return Err(ProxyError(
            "If you wish to use IP forwarding, please enable it in your BungeeCord config as well!",
        ));
    }
    let host = parts[0].to_string();
    let ip: IpAddr = parts[1]
        .parse()
        .map_err(|_| ProxyError("Invalid BungeeCord forwarded IP address"))?;
    let uuid = Uuid::parse_str(parts[2])
        .map_err(|_| ProxyError("Invalid BungeeCord forwarded UUID"))?;
    let mut properties = Vec::new();
    if let Some(json) = parts.get(3) {
        let parsed: Vec<BungeeProp> = serde_json::from_str(json)
            .map_err(|_| ProxyError("Invalid BungeeCord properties JSON"))?;
        for prop in parsed.into_iter().take(MAX_PROPERTIES as usize) {
            if prop.name.chars().count() <= 64 && prop.value.chars().count() <= 32767 {
                let sig = prop.signature.filter(|s| s.chars().count() <= 1024);
                properties.push((prop.name, prop.value, sig));
            }
        }
    }
    Ok(ForwardedBungee { host, ip, uuid, properties })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_velocity_answer(secret: &[u8], tx_id: i32, version: i32, ip: &str, uuid: Uuid, name: &str) -> Vec<u8> {
        let mut data = BytesMut::new();
        data.w_varint(version);
        data.w_str(ip);
        data.w_uuid(uuid);
        data.w_str(name);
        data.w_varint(1);
        data.w_str("textures");
        data.w_str("dmFs");
        data.w_bool(true);
        data.w_str("c2ln");

        let mut mac = HmacSha256::new_from_slice(secret).unwrap();
        mac.update(&data);
        let sig = mac.finalize().into_bytes();

        let mut body = BytesMut::new();
        body.w_varint(tx_id);
        body.w_bool(true);
        body.w_slice(&sig);
        body.w_slice(&data);
        body.to_vec()
    }

    #[test]
    fn velocity_forwarding_valid_and_tampered() {
        let secret = b"super-secret-velocity-key";
        let uuid = Uuid::parse_str("069a79f4-44e9-4726-a5be-fca90e38aaf5").unwrap();
        let body = make_velocity_answer(secret, 42, 4, "203.0.113.7", uuid, "Notch");
        let fwd = parse_velocity_answer(secret, 42, &body).expect("valid");
        assert_eq!(fwd.ip, "203.0.113.7".parse::<IpAddr>().unwrap());
        assert_eq!(fwd.profile.uuid, uuid);
        assert_eq!(fwd.profile.name, "Notch");
        assert_eq!(fwd.profile.properties, vec![("textures".into(), "dmFs".into(), Some("c2ln".into()))]);

        // Tamper one byte in signature -> rejected
        let mut tampered = body.clone();
        tampered[5] ^= 0x01;
        assert!(parse_velocity_answer(secret, 42, &tampered).is_err());

        // Wrong transaction id -> rejected
        assert!(parse_velocity_answer(secret, 99, &body).is_err());
    }

    #[test]
    fn bungeecord_forwarding_parses_ip_uuid_and_skins() {
        let raw = "play.example.com\0198.51.100.2\0069a79f444e94726a5befca90e38aaf5\0[{\"name\":\"textures\",\"value\":\"abc\",\"signature\":\"xyz\"}]";
        let fwd = parse_bungeecord_hostname(raw).expect("valid");
        assert_eq!(fwd.host, "play.example.com");
        assert_eq!(fwd.ip, "198.51.100.2".parse::<IpAddr>().unwrap());
        assert_eq!(fwd.uuid, Uuid::parse_str("069a79f4-44e9-4726-a5be-fca90e38aaf5").unwrap());
        assert_eq!(fwd.properties, vec![("textures".into(), "abc".into(), Some("xyz".into()))]);

        assert!(parse_bungeecord_hostname("plain.example.com").is_err());
    }
}
