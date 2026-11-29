//! Vanilla GS4 UDP Query protocol (`net.minecraft.server.rcon.thread.QueryThreadGs4`).
//!
//! Runs purely on the async network runtime reading the shared `PlayerSnapshot`,
//! with zero interaction with the game tick.

use crate::net::status::PlayerSnapshot;
use rand::Rng;
use rine_protocol::VERSION_NAME;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;

const MAGIC: [u8; 2] = [0xFE, 0xFD];
const TYPE_STAT: u8 = 0;
const TYPE_HANDSHAKE: u8 = 9;
const CHALLENGE_TTL: Duration = Duration::from_secs(30);

pub struct QueryConfig {
    pub bind: String,
    pub motd: String,
    pub world_name: String,
    pub max_players: u32,
    pub server_port: u16,
    pub host_ip: String,
}

struct Challenge {
    token: i32,
    created: Instant,
}

pub async fn listen(cfg: QueryConfig, snapshot: Arc<PlayerSnapshot>) -> anyhow::Result<()> {
    let sock = UdpSocket::bind(&cfg.bind).await?;
    tracing::info!("Query (GS4) listening on {}", cfg.bind);
    let mut challenges: HashMap<SocketAddr, Challenge> = HashMap::new();
    let mut buf = [0u8; 1460];
    let mut last_cleanup = Instant::now();

    loop {
        let (len, peer) = sock.recv_from(&mut buf).await?;
        if last_cleanup.elapsed() >= CHALLENGE_TTL {
            challenges.retain(|_, c| c.created.elapsed() < CHALLENGE_TTL);
            last_cleanup = Instant::now();
        }
        if let Some(reply) = handle_packet(&buf[..len], peer, &cfg, &snapshot, &mut challenges) {
            let _ = sock.send_to(&reply, peer).await;
        }
    }
}

fn handle_packet(
    data: &[u8],
    peer: SocketAddr,
    cfg: &QueryConfig,
    snapshot: &PlayerSnapshot,
    challenges: &mut HashMap<SocketAddr, Challenge>,
) -> Option<Vec<u8>> {
    if data.len() < 7 || data[0..2] != MAGIC {
        return None;
    }
    let kind = data[2];
    let session_id = &data[3..7];
    match kind {
        TYPE_HANDSHAKE => {
            let token: i32 = rand::thread_rng().gen_range(1..16_777_216);
            challenges.insert(peer, Challenge { token, created: Instant::now() });
            let mut out = Vec::with_capacity(20);
            out.push(TYPE_HANDSHAKE);
            out.extend_from_slice(session_id);
            out.extend_from_slice(token.to_string().as_bytes());
            out.push(0);
            Some(out)
        }
        TYPE_STAT => {
            if data.len() < 11 {
                return None;
            }
            let sent_token = i32::from_be_bytes([data[7], data[8], data[9], data[10]]);
            let valid = challenges
                .get(&peer)
                .is_some_and(|c| c.created.elapsed() < CHALLENGE_TTL && c.token == sent_token);
            if !valid {
                return None;
            }
            if data.len() == 15 {
                Some(build_full_stat(session_id, cfg, snapshot))
            } else {
                Some(build_basic_stat(session_id, cfg, snapshot))
            }
        }
        _ => None,
    }
}

fn push_cstr(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(s.as_bytes());
    out.push(0);
}

fn build_basic_stat(session_id: &[u8], cfg: &QueryConfig, snapshot: &PlayerSnapshot) -> Vec<u8> {
    let mut out = Vec::with_capacity(128);
    out.push(TYPE_STAT);
    out.extend_from_slice(session_id);
    push_cstr(&mut out, &cfg.motd);
    push_cstr(&mut out, "SMP");
    push_cstr(&mut out, &cfg.world_name);
    push_cstr(&mut out, &snapshot.count().to_string());
    push_cstr(&mut out, &cfg.max_players.to_string());
    out.extend_from_slice(&cfg.server_port.to_le_bytes());
    push_cstr(&mut out, &cfg.host_ip);
    out
}

fn build_full_stat(session_id: &[u8], cfg: &QueryConfig, snapshot: &PlayerSnapshot) -> Vec<u8> {
    let names = snapshot.names();
    let mut out = Vec::with_capacity(256 + names.len() * 16);
    out.push(TYPE_STAT);
    out.extend_from_slice(session_id);
    out.extend_from_slice(b"splitnum\0\x80\0");
    let kv = [
        ("hostname", cfg.motd.as_str()),
        ("gametype", "SMP"),
        ("game_id", "MINECRAFT"),
        ("version", VERSION_NAME),
        ("plugins", "Rine"),
        ("map", cfg.world_name.as_str()),
    ];
    for (k, v) in kv {
        push_cstr(&mut out, k);
        push_cstr(&mut out, v);
    }
    push_cstr(&mut out, "numplayers");
    push_cstr(&mut out, &names.len().to_string());
    push_cstr(&mut out, "maxplayers");
    push_cstr(&mut out, &cfg.max_players.to_string());
    push_cstr(&mut out, "hostport");
    push_cstr(&mut out, &cfg.server_port.to_string());
    push_cstr(&mut out, "hostip");
    push_cstr(&mut out, &cfg.host_ip);
    out.push(0);
    out.extend_from_slice(b"\x01player_\0\0");
    for name in &names {
        push_cstr(&mut out, name);
    }
    out.push(0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::status::ListedPlayer;
    use uuid::Uuid;

    #[test]
    fn gs4_handshake_and_basic_full_stat() {
        let cfg = QueryConfig {
            bind: "127.0.0.1:0".into(),
            motd: "Rine Test".into(),
            world_name: "world".into(),
            max_players: 100,
            server_port: 25570,
            host_ip: "127.0.0.1".into(),
        };
        let snap = PlayerSnapshot::default();
        snap.replace(vec![ListedPlayer { uuid: Uuid::new_v4(), name: "Steve".into(), allows_listing: true }]);
        let peer: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        let mut challenges = HashMap::new();

        // Handshake
        let hs = [0xFE, 0xFD, TYPE_HANDSHAKE, 1, 2, 3, 4];
        let resp = handle_packet(&hs, peer, &cfg, &snap, &mut challenges).expect("handshake");
        assert_eq!(resp[0], TYPE_HANDSHAKE);
        assert_eq!(&resp[1..5], &[1, 2, 3, 4]);
        let token_str = std::str::from_utf8(&resp[5..resp.len() - 1]).unwrap();
        let token: i32 = token_str.parse().unwrap();

        // Basic stat (len = 11)
        let mut req = vec![0xFE, 0xFD, TYPE_STAT, 1, 2, 3, 4];
        req.extend_from_slice(&token.to_be_bytes());
        let basic = handle_packet(&req, peer, &cfg, &snap, &mut challenges).expect("basic");
        assert_eq!(basic[0], TYPE_STAT);
        assert!(basic.windows(9).any(|w| w == b"Rine Test"));

        // Full stat (len = 15)
        req.extend_from_slice(&[0, 0, 0, 0]);
        let full = handle_packet(&req, peer, &cfg, &snap, &mut challenges).expect("full");
        assert!(full.windows(8).any(|w| w == b"splitnum"));
        assert!(full.windows(5).any(|w| w == b"Steve"));
    }
}
