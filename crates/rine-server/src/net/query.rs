//! Vanilla GS4 UDP Query protocol (`net.minecraft.server.rcon.thread.QueryThreadGs4`).
//!
//! Runs purely on the async network runtime reading the shared `PlayerSnapshot`,
//! with zero interaction with the game tick.

use crate::net::status::PlayerSnapshot;
use rand::Rng;
use rine_protocol::VERSION_NAME;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;

const MAGIC: [u8; 2] = [0xFE, 0xFD];
const TYPE_STAT: u8 = 0;
const TYPE_HANDSHAKE: u8 = 9;
const CHALLENGE_TTL: Duration = Duration::from_secs(30);
/// Vanilla `QueryThreadGs4.RESPONSE_CACHE_TIME = 5000L`.
const RULES_CACHE_TTL: Duration = Duration::from_secs(5);
/// Hard cap on tracked UDP challenge peers to prevent OOM under spoofed UDP floods.
const MAX_CHALLENGES: usize = 4096;

pub struct QueryConfig {
    pub bind: String,
    pub motd: String,
    pub world_name: String,
    pub max_players: u32,
    pub server_port: u16,
    pub host_ip: String,
    pub hide_online_players: bool,
}

struct Challenge {
    token: i32,
    created: Instant,
}

#[derive(Default)]
struct RulesCache {
    cached: Option<(Instant, Vec<u8>)>,
}

pub async fn listen(
    cfg: QueryConfig,
    snapshot: Arc<PlayerSnapshot>,
    running: Arc<AtomicBool>,
) -> anyhow::Result<()> {
    let sock = UdpSocket::bind(&cfg.bind).await?;
    tracing::info!("Query (GS4) listening on {}", cfg.bind);
    let mut challenges: HashMap<SocketAddr, Challenge> = HashMap::new();
    let mut rules_cache = RulesCache::default();
    let mut buf = [0u8; 1460];
    let mut last_cleanup = Instant::now();

    while running.load(Ordering::Relaxed) {
        let recv = tokio::time::timeout(Duration::from_millis(250), sock.recv_from(&mut buf)).await;
        if last_cleanup.elapsed() >= CHALLENGE_TTL {
            challenges.retain(|_, c| c.created.elapsed() < CHALLENGE_TTL);
            last_cleanup = Instant::now();
        }
        let Ok(Ok((len, peer))) = recv else { continue };
        if let Some(reply) = handle_packet(&buf[..len], peer, &cfg, &snapshot, &mut challenges, &mut rules_cache) {
            let _ = sock.send_to(&reply, peer).await;
        }
    }
    Ok(())
}

fn handle_packet(
    data: &[u8],
    peer: SocketAddr,
    cfg: &QueryConfig,
    snapshot: &PlayerSnapshot,
    challenges: &mut HashMap<SocketAddr, Challenge>,
    rules_cache: &mut RulesCache,
) -> Option<Vec<u8>> {
    if data.len() < 7 || data[0..2] != MAGIC {
        return None;
    }
    let kind = data[2];
    let session_id = &data[3..7];
    match kind {
        TYPE_HANDSHAKE => {
            if !challenges.contains_key(&peer) && challenges.len() >= MAX_CHALLENGES {
                challenges.retain(|_, c| c.created.elapsed() < CHALLENGE_TTL);
                if challenges.len() >= MAX_CHALLENGES {
                    if let Some(oldest_peer) = challenges
                        .iter()
                        .min_by_key(|(_, c)| c.created)
                        .map(|(&k, _)| k)
                    {
                        challenges.remove(&oldest_peer);
                    }
                }
            }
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
                Some(build_full_stat_cached(session_id, cfg, snapshot, rules_cache))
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
    let count = if cfg.hide_online_players { 0 } else { snapshot.count() };
    push_cstr(&mut out, &count.to_string());
    push_cstr(&mut out, &cfg.max_players.to_string());
    out.extend_from_slice(&cfg.server_port.to_le_bytes());
    push_cstr(&mut out, &cfg.host_ip);
    out
}

fn build_full_stat_cached(
    session_id: &[u8],
    cfg: &QueryConfig,
    snapshot: &PlayerSnapshot,
    rules_cache: &mut RulesCache,
) -> Vec<u8> {
    if let Some((created, cached)) = &rules_cache.cached {
        if created.elapsed() < RULES_CACHE_TTL && cached.len() >= 5 {
            let mut reply = cached.clone();
            reply[1..5].copy_from_slice(session_id);
            return reply;
        }
    }
    let fresh = build_full_stat(session_id, cfg, snapshot);
    rules_cache.cached = Some((Instant::now(), fresh.clone()));
    fresh
}

fn build_full_stat(session_id: &[u8], cfg: &QueryConfig, snapshot: &PlayerSnapshot) -> Vec<u8> {
    let names = if cfg.hide_online_players { Vec::new() } else { snapshot.names() };
    let mut out = Vec::with_capacity(256 + names.len() * 16);
    out.push(TYPE_STAT);
    out.extend_from_slice(session_id);
    out.extend_from_slice(b"splitnum\0\x80\0");
    // Vanilla `DedicatedServer.getPluginNames()` returns `""`.
    let kv = [
        ("hostname", cfg.motd.as_str()),
        ("gametype", "SMP"),
        ("game_id", "MINECRAFT"),
        ("version", VERSION_NAME),
        ("plugins", ""),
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

    fn test_cfg(hide: bool) -> QueryConfig {
        QueryConfig {
            bind: "127.0.0.1:0".into(),
            motd: "Rine Test".into(),
            world_name: "world".into(),
            max_players: 100,
            server_port: 25570,
            host_ip: "127.0.0.1".into(),
            hide_online_players: hide,
        }
    }

    #[test]
    fn gs4_handshake_and_basic_full_stat() {
        let cfg = test_cfg(false);
        let snap = PlayerSnapshot::default();
        snap.replace(vec![ListedPlayer { uuid: Uuid::new_v4(), name: "Steve".into(), allows_listing: true }]);
        let peer: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        let mut challenges = HashMap::new();
        let mut cache = RulesCache::default();

        // Handshake
        let hs = [0xFE, 0xFD, TYPE_HANDSHAKE, 1, 2, 3, 4];
        let resp = handle_packet(&hs, peer, &cfg, &snap, &mut challenges, &mut cache).expect("handshake");
        assert_eq!(resp[0], TYPE_HANDSHAKE);
        assert_eq!(&resp[1..5], &[1, 2, 3, 4]);
        let token_str = std::str::from_utf8(&resp[5..resp.len() - 1]).unwrap();
        let token: i32 = token_str.parse().unwrap();

        // Basic stat (len = 11)
        let mut req = vec![0xFE, 0xFD, TYPE_STAT, 1, 2, 3, 4];
        req.extend_from_slice(&token.to_be_bytes());
        let basic = handle_packet(&req, peer, &cfg, &snap, &mut challenges, &mut cache).expect("basic");
        assert_eq!(basic[0], TYPE_STAT);
        assert!(basic.windows(9).any(|w| w == b"Rine Test"));

        // Full stat (len = 15) — plugins must be empty string ("plugins\0\0")
        req.extend_from_slice(&[0, 0, 0, 0]);
        let full = handle_packet(&req, peer, &cfg, &snap, &mut challenges, &mut cache).expect("full");
        assert!(full.windows(8).any(|w| w == b"splitnum"));
        assert!(full.windows(9).any(|w| w == b"plugins\0\0"), "vanilla plugins field must be empty");
        assert!(full.windows(5).any(|w| w == b"Steve"));

        // 5-second rulesResponse cache returns cached players with updated session_id
        snap.replace(vec![ListedPlayer { uuid: Uuid::new_v4(), name: "Alex".into(), allows_listing: true }]);
        let mut req2 = vec![0xFE, 0xFD, TYPE_STAT, 9, 8, 7, 6];
        req2.extend_from_slice(&token.to_be_bytes());
        req2.extend_from_slice(&[0, 0, 0, 0]);
        let cached = handle_packet(&req2, peer, &cfg, &snap, &mut challenges, &mut cache).expect("cached full");
        assert_eq!(&cached[1..5], &[9, 8, 7, 6]);
        assert!(cached.windows(5).any(|w| w == b"Steve"), "should serve 5s cached rulesResponse");
        assert!(!cached.windows(4).any(|w| w == b"Alex"));
    }

    #[test]
    fn gs4_hide_online_players_and_challenge_cap() {
        let cfg = test_cfg(true);
        let snap = PlayerSnapshot::default();
        snap.replace(vec![ListedPlayer { uuid: Uuid::new_v4(), name: "HiddenPlayer".into(), allows_listing: true }]);
        let peer: SocketAddr = "127.0.0.1:40001".parse().unwrap();
        let mut challenges = HashMap::new();
        let mut cache = RulesCache::default();

        let hs = [0xFE, 0xFD, TYPE_HANDSHAKE, 1, 2, 3, 4];
        let resp = handle_packet(&hs, peer, &cfg, &snap, &mut challenges, &mut cache).unwrap();
        let token: i32 = std::str::from_utf8(&resp[5..resp.len() - 1]).unwrap().parse().unwrap();
        let mut req = vec![0xFE, 0xFD, TYPE_STAT, 1, 2, 3, 4];
        req.extend_from_slice(&token.to_be_bytes());
        req.extend_from_slice(&[0, 0, 0, 0]);
        let full = handle_packet(&req, peer, &cfg, &snap, &mut challenges, &mut cache).unwrap();
        assert!(!full.windows(12).any(|w| w == b"HiddenPlayer"));

        // UDP flood of unique peers never grows challenges beyond MAX_CHALLENGES
        for i in 0..(MAX_CHALLENGES + 128) {
            let ip = std::net::Ipv4Addr::new(10, ((i >> 16) & 0xFF) as u8, ((i >> 8) & 0xFF) as u8, (i & 0xFF) as u8);
            let p = SocketAddr::new(ip.into(), 12345);
            let _ = handle_packet(&hs, p, &cfg, &snap, &mut challenges, &mut cache);
        }
        assert!(challenges.len() <= MAX_CHALLENGES);
    }
}
