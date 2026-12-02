//! Vanilla `LegacyQueryHandler` & `LegacyProtocolUtils`
//! (`net.minecraft.server.network.LegacyQueryHandler`).
//!
//! Handles pre-1.7 legacy server list pings starting with byte `0xFE`:
//! - `<= 1.3.x`: `[0xFE]` -> `motd§online§max`
//! - `1.4-1.5.x`: `[0xFE, 0x01]` -> `§1\0127\0<version>\0<motd>\0<online>\0<max>`
//! - `1.6`: `[0xFE, 0x01, 0xFA, "MC|PingHost", ...]` -> same v1 response.
//!
//! Any stream that does not match a valid legacy ping returns `LegacyOutcome::NotLegacy`
//! with the exact bytes already read so the caller can feed them to the modern
//! `FrameDecoder` seamlessly.

use crate::net::status::parse_text_or_plain;
use rine_protocol::VERSION_NAME;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

pub const GET_INFO_PACKET_ID: u8 = 0xFE;
pub const GET_INFO_PACKET_VERSION_1: u8 = 0x01;
pub const CUSTOM_PAYLOAD_PACKET_ID: u8 = 0xFA;
pub const DISCONNECT_PACKET_ID: u8 = 0xFF;
pub const FAKE_PROTOCOL_VERSION: u8 = 127;
pub const PING_CHANNEL: &str = "MC|PingHost";

const LEGACY_READ_TIMEOUT: Duration = Duration::from_millis(500);
const MAX_LEGACY_LEN: usize = 512;

/// Server info snapshot needed to format a legacy ping response.
pub struct LegacyServerInfo<'a> {
    pub motd: &'a str,
    pub online: usize,
    pub max_players: u32,
    pub enable_status: bool,
    pub hide_online_players: bool,
}

/// Result of inspecting the initial bytes of a TCP connection.
pub enum LegacyOutcome {
    /// Legacy ping was handled (response written or status disabled) — close connection.
    Handled,
    /// Not a legacy ping — caller should feed these initial bytes to `FrameDecoder`.
    NotLegacy(Vec<u8>),
    /// Connection closed or timed out before any bytes arrived.
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyPingKind {
    V1_3,
    V1_4_1_5,
    V1_6,
}

/// Inspects the first read from `rd`. If it is a legacy `0xFE` ping, writes
/// the `0xFF` UTF-16BE disconnect packet to `wr` and returns `LegacyOutcome::Handled`.
pub async fn try_handle(
    rd: &mut OwnedReadHalf,
    wr: &mut OwnedWriteHalf,
    timeout: Duration,
    info: &LegacyServerInfo<'_>,
) -> anyhow::Result<LegacyOutcome> {
    let mut initial = vec![0u8; MAX_LEGACY_LEN];
    let n = match tokio::time::timeout(timeout, rd.read(&mut initial)).await {
        Ok(Ok(0)) | Err(_) => return Ok(LegacyOutcome::Closed),
        Ok(Ok(n)) => n,
        Ok(Err(e)) => return Err(e.into()),
    };
    initial.truncate(n);

    if initial[0] != GET_INFO_PACKET_ID {
        return Ok(LegacyOutcome::NotLegacy(initial));
    }

    // If we received `[0xFE, 0x01, 0xFA, ...]` and the 1.6 payload was fragmented
    // across TCP segments, read briefly until the full MC|PingHost frame arrives.
    if initial.len() >= 3 && initial[1] == GET_INFO_PACKET_VERSION_1 && initial[2] == CUSTOM_PAYLOAD_PACKET_ID {
        let mut scratch = [0u8; 256];
        while is_incomplete_v1_6(&initial) && initial.len() < MAX_LEGACY_LEN {
            match tokio::time::timeout(LEGACY_READ_TIMEOUT, rd.read(&mut scratch)).await {
                Ok(Ok(0)) | Err(_) => break,
                Ok(Ok(m)) => {
                    let take = m.min(MAX_LEGACY_LEN - initial.len());
                    initial.extend_from_slice(&scratch[..take]);
                }
                Ok(Err(_)) => break,
            }
        }
    }

    let Some(kind) = classify_legacy_ping(&initial) else {
        return Ok(LegacyOutcome::NotLegacy(initial));
    };

    if !info.enable_status {
        let _ = wr.shutdown().await;
        return Ok(LegacyOutcome::Handled);
    }

    let motd_plain = parse_text_or_plain(info.motd).plain_string();
    let online = if info.hide_online_players { 0 } else { info.online };
    let body = match kind {
        LegacyPingKind::V1_3 => create_version0_response(&motd_plain, online, info.max_players),
        LegacyPingKind::V1_4_1_5 | LegacyPingKind::V1_6 => {
            create_version1_response(&motd_plain, online, info.max_players)
        }
    };
    let wire = encode_legacy_disconnect(&body);
    let _ = wr.write_all(&wire).await;
    let _ = wr.shutdown().await;
    Ok(LegacyOutcome::Handled)
}

/// Classifies a raw initial buffer per vanilla `LegacyQueryHandler.channelRead`.
pub fn classify_legacy_ping(buf: &[u8]) -> Option<LegacyPingKind> {
    if buf.is_empty() || buf[0] != GET_INFO_PACKET_ID {
        return None;
    }
    if buf.len() == 1 {
        return Some(LegacyPingKind::V1_3);
    }
    if buf[1] != GET_INFO_PACKET_VERSION_1 {
        return None;
    }
    if buf.len() == 2 {
        return Some(LegacyPingKind::V1_4_1_5);
    }
    if parse_v1_6_custom_payload(&buf[2..]) {
        Some(LegacyPingKind::V1_6)
    } else {
        None
    }
}

/// Vanilla `LegacyQueryHandler.readCustomPayloadPacket`:
/// `0xFA | u16 char_count | UTF-16BE "MC|PingHost" | u16 payload_size | u8 proto >= 73 | u16 host_chars | UTF-16BE host | i32 port <= 65535`.
fn parse_v1_6_custom_payload(mut data: &[u8]) -> bool {
    if data.first().copied() != Some(CUSTOM_PAYLOAD_PACKET_ID) {
        return false;
    }
    data = &data[1..];
    let Some((channel, rest)) = read_legacy_string(data) else {
        return false;
    };
    if channel != PING_CHANNEL {
        return false;
    }
    if rest.len() < 2 {
        return false;
    }
    let payload_size = u16::from_be_bytes([rest[0], rest[1]]) as usize;
    let payload = &rest[2..];
    if payload.len() != payload_size || payload.is_empty() {
        return false;
    }
    let proto = payload[0];
    if proto < 73 {
        return false;
    }
    let Some((_host, tail)) = read_legacy_string(&payload[1..]) else {
        return false;
    };
    if tail.len() != 4 {
        return false;
    }
    let port = i32::from_be_bytes([tail[0], tail[1], tail[2], tail[3]]);
    (0..=65535).contains(&port)
}

fn is_incomplete_v1_6(buf: &[u8]) -> bool {
    // Minimum header up to payload_size: 0xFE 0x01 0xFA + 2 + 22 ("MC|PingHost") + 2 = 29 bytes
    if buf.len() < 29 {
        return true;
    }
    let ch_chars = u16::from_be_bytes([buf[3], buf[4]]) as usize;
    let payload_len_off = 5 + ch_chars * 2;
    if buf.len() < payload_len_off + 2 {
        return true;
    }
    let payload_size = u16::from_be_bytes([buf[payload_len_off], buf[payload_len_off + 1]]) as usize;
    buf.len() < payload_len_off + 2 + payload_size
}

fn read_legacy_string(data: &[u8]) -> Option<(String, &[u8])> {
    if data.len() < 2 {
        return None;
    }
    let char_count = i16::from_be_bytes([data[0], data[1]]);
    if char_count < 0 {
        return None;
    }
    let byte_count = (char_count as usize) * 2;
    if data.len() < 2 + byte_count {
        return None;
    }
    let raw = &data[2..2 + byte_count];
    let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
    let s = String::from_utf16(&units).ok()?;
    Some((s, &data[2 + byte_count..]))
}

/// Vanilla `LegacyQueryHandler.createVersion0Response`.
pub fn create_version0_response(motd: &str, online: usize, max_players: u32) -> String {
    format!("{motd}\u{00A7}{online}\u{00A7}{max_players}")
}

/// Vanilla `LegacyQueryHandler.createVersion1Response`.
pub fn create_version1_response(motd: &str, online: usize, max_players: u32) -> String {
    format!("\u{00A7}1\0{FAKE_PROTOCOL_VERSION}\0{VERSION_NAME}\0{motd}\0{online}\0{max_players}")
}

/// Vanilla `LegacyQueryHandler.createLegacyDisconnectPacket` + `LegacyProtocolUtils.writeLegacyString`.
pub fn encode_legacy_disconnect(body: &str) -> Vec<u8> {
    let units: Vec<u16> = body.encode_utf16().collect();
    let mut out = Vec::with_capacity(1 + 2 + units.len() * 2);
    out.push(DISCONNECT_PACKET_ID);
    out.extend_from_slice(&(units.len() as u16).to_be_bytes());
    for u in units {
        out.extend_from_slice(&u.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_v1_6_ping(proto: u8, host: &str, port: i32) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.push(proto);
        let host_units: Vec<u16> = host.encode_utf16().collect();
        payload.extend_from_slice(&(host_units.len() as u16).to_be_bytes());
        for u in host_units {
            payload.extend_from_slice(&u.to_be_bytes());
        }
        payload.extend_from_slice(&port.to_be_bytes());

        let mut pkt = vec![GET_INFO_PACKET_ID, GET_INFO_PACKET_VERSION_1, CUSTOM_PAYLOAD_PACKET_ID];
        let ch_units: Vec<u16> = PING_CHANNEL.encode_utf16().collect();
        pkt.extend_from_slice(&(ch_units.len() as u16).to_be_bytes());
        for u in ch_units {
            pkt.extend_from_slice(&u.to_be_bytes());
        }
        pkt.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&payload);
        pkt
    }

    #[test]
    fn classifies_all_three_legacy_ping_variants() {
        assert_eq!(classify_legacy_ping(&[0xFE]), Some(LegacyPingKind::V1_3));
        assert_eq!(classify_legacy_ping(&[0xFE, 0x01]), Some(LegacyPingKind::V1_4_1_5));
        assert_eq!(classify_legacy_ping(&build_v1_6_ping(74, "localhost", 25565)), Some(LegacyPingKind::V1_6));
        assert_eq!(classify_legacy_ping(&build_v1_6_ping(72, "localhost", 25565)), None);
        assert_eq!(classify_legacy_ping(&[0x10, 0x00, 0x00]), None);
    }

    #[test]
    fn legacy_disconnect_packet_encodes_utf16be_with_ff_prefix() {
        let body = create_version1_response("Rine Server", 3, 20);
        let wire = encode_legacy_disconnect(&body);
        assert_eq!(wire[0], 0xFF);
        let (decoded, rest) = read_legacy_string(&wire[1..]).expect("valid utf-16be");
        assert!(rest.is_empty());
        assert_eq!(decoded, format!("\u{00A7}1\0127\0{VERSION_NAME}\0Rine Server\03\020"));
    }
}
