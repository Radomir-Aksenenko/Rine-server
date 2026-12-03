//! End-to-end loopback TCP integration tests for the full network layer:
//! - Online-mode RSA-1024 + AES-128/CFB8 + Mojang `hasJoined` + signed skin properties
//! - Unverified session rejection (`multiplayer.disconnect.unverified_username`)
//! - Login-phase ban/whitelist rejection before configuration
//! - Handshake `accepts_transfers = false` rejection & outdated protocol version
//! - Velocity modern HMAC-SHA256 forwarding (IP + UUID + skins)
//! - Status ping with live player sample and ping/pong
//! - Configuration Code of Conduct + required Resource Pack decline kick

use super::*;
use hmac::{Hmac, Mac};
use sha2::Sha256;

async fn spawn_mock_mojang(
    status_line: &'static str,
    body: &'static str,
) -> (String, oneshot::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = oneshot::channel();
    tokio::spawn(async move {
        if let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let _ = tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
            let resp = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });
    (format!("http://{addr}/hasJoined"), rx)
}

struct TestClient {
    sock: TcpStream,
    dec: FrameDecoder,
    enc: Option<AesCfb8Enc>,
    dec_cipher: Option<AesCfb8Dec>,
    threshold: i32,
    buf: Vec<u8>,
}

impl TestClient {
    async fn connect(addr: SocketAddr) -> Self {
        let sock = TcpStream::connect(addr).await.unwrap();
        let _ = sock.set_nodelay(true);
        Self {
            sock,
            dec: FrameDecoder::default(),
            enc: None,
            dec_cipher: None,
            threshold: -1,
            buf: vec![0u8; 8192],
        }
    }

    fn enable_encryption(&mut self, key: &[u8; 16]) {
        let mut d = AesCfb8Dec::new(key);
        self.dec.map_buffered(|b| d.decrypt(b));
        self.enc = Some(AesCfb8Enc::new(key));
        self.dec_cipher = Some(d);
    }

    async fn send(&mut self, id: i32, f: impl FnOnce(&mut BytesMut)) {
        let f = encode_frame(&packet(id, f), self.threshold);
        if let Some(enc) = &mut self.enc {
            let mut out = f.0.to_vec();
            enc.encrypt(&mut out);
            self.sock.write_all(&out).await.unwrap();
        } else {
            self.sock.write_all(&f.0).await.unwrap();
        }
    }

    async fn read(&mut self) -> BytesMut {
        loop {
            if let Some(p) = self.dec.next().unwrap() {
                return p;
            }
            let n = self.sock.read(&mut self.buf).await.unwrap();
            assert!(n > 0, "unexpected EOF");
            if let Some(d) = &mut self.dec_cipher {
                d.decrypt(&mut self.buf[..n]);
            }
            self.dec.feed(&self.buf[..n]);
        }
    }
}

async fn start_test_server(
    mut cfg: Config,
    decision: impl Fn(&LoginCheck) -> LoginDecision + Send + 'static,
) -> (
    SocketAddr,
    Arc<Shared>,
    Arc<NetServices>,
    crossbeam_channel::Receiver<NewPlayer>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    cfg.bind = addr.to_string();

    let (new_tx, new_rx) = crossbeam_channel::unbounded();
    let (wake_tx, wake_rx) = crossbeam_channel::bounded(1);
    let (svc, handles) = NetServices::new(&cfg, wake_tx.clone()).unwrap();
    let shared = Arc::new(Shared {
        config: cfg.clone(),
        online: AtomicUsize::new(0),
        new_players: new_tx,
        wake: wake_tx,
        // Minimal empty config_frames so tests don't need rine_data::init()
        config_frames: Vec::new(),
    });

    // Background thread answering login checks like Game::process_net_requests.
    std::thread::spawn(move || {
        while wake_rx.recv().is_ok() {
            while let Some(req) = handles.try_recv_login() {
                let d = decision(&req);
                let _ = req.reply.send(d);
            }
        }
    });

    let sh = shared.clone();
    let sv = svc.clone();
    tokio::spawn(async move {
        while let Ok((sock, peer)) = listener.accept().await {
            let sh = sh.clone();
            let sv = sv.clone();
            tokio::spawn(async move {
                let _ = sv.handle(sock, peer, sh).await;
            });
        }
    });

    (addr, shared, svc, new_rx)
}

async fn recv_new_player(rx: &crossbeam_channel::Receiver<NewPlayer>, label: &str) -> NewPlayer {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok(np) = rx.try_recv() {
            return np;
        }
        assert!(tokio::time::Instant::now() < deadline, "{label}: timed out waiting for NewPlayer");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn online_mode_encrypted_login_skins_and_play_roundtrip() {
    rine_data::init();
    let expected_uuid = Uuid::parse_str("069a79f4-44e9-4726-a5be-fca90e38aaf5").unwrap();
    let mojang_body = r#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"Notch","properties":[{"name":"textures","value":"eyJza2luIjoidGVzdCJ9","signature":"c2lnMTIz"}]}"#;
    let (session_url, req_rx) = spawn_mock_mojang("200 OK", mojang_body).await;

    let cfg = Config {
        online_mode: true,
        session_server_url: session_url,
        compression_threshold: 256,
        ..Config::default()
    };
    let (addr, _shared, _svc, new_rx) = start_test_server(cfg, |_| LoginDecision::Allow).await;

    let mut cli = TestClient::connect(addr).await;
    // Handshake -> LOGIN
    cli.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    // Login Hello
    cli.send(login::S_HELLO, |b| {
        b.w_str("Notch");
        b.w_uuid(Uuid::new_v4());
    })
    .await;

    // Receive C_HELLO (encryption request)
    let hello = cli.read().await;
    let mut r = Reader::new(&hello);
    assert_eq!(r.varint().unwrap(), login::C_HELLO);
    assert_eq!(r.string(20).unwrap(), "");
    let pub_der = r.byte_array(4096).unwrap().to_vec();
    let challenge = r.byte_array(64).unwrap().to_vec();
    assert!(r.bool().unwrap());

    // Encrypt secret & challenge with server RSA public key, send S_KEY, enable AES/CFB8
    let secret = crypt::random_secret_key();
    let expected_hash = crypt::mc_server_hash("", &secret, &pub_der);
    let enc_secret = crypt::encrypt_pkcs1_der(&pub_der, &secret).unwrap();
    let enc_challenge = crypt::encrypt_pkcs1_der(&pub_der, &challenge).unwrap();
    cli.send(login::S_KEY, |b| {
        b.w_varint(enc_secret.len() as i32);
        b.w_slice(&enc_secret);
        b.w_varint(enc_challenge.len() as i32);
        b.w_slice(&enc_challenge);
    })
    .await;
    cli.enable_encryption(&secret);

    // Verify Mojang HTTP request carried the exact two's-complement SHA-1 hash
    let mojang_req = req_rx.await.unwrap();
    assert!(
        mojang_req.contains(&format!("username=Notch&serverId={expected_hash}")),
        "unexpected mojang request: {mojang_req}"
    );

    // Receive encrypted C_COMPRESSION
    let comp = cli.read().await;
    let mut r = Reader::new(&comp);
    assert_eq!(r.varint().unwrap(), login::C_COMPRESSION);
    let th = r.varint().unwrap();
    assert_eq!(th, 256);
    cli.threshold = th;
    cli.dec.set_compression(th);

    // Receive encrypted + compressed-framing C_FINISHED with skin textures property!
    let fin = cli.read().await;
    let mut r = Reader::new(&fin);
    assert_eq!(r.varint().unwrap(), login::C_FINISHED);
    assert_eq!(r.uuid().unwrap(), expected_uuid);
    assert_eq!(r.string(16).unwrap(), "Notch");
    assert_eq!(r.varint().unwrap(), 1);
    assert_eq!(r.string(64).unwrap(), "textures");
    assert_eq!(r.string(32767).unwrap(), "eyJza2luIjoidGVzdCJ9");
    assert!(r.bool().unwrap());
    assert_eq!(r.string(1024).unwrap(), "c2lnMTIz");
    let _session_id = r.uuid().unwrap();

    // Acknowledge login -> configuration
    cli.send(login::S_ACKNOWLEDGED, |_| {}).await;
    cli.send(cfg::S_CLIENT_INFORMATION, |b| {
        b.w_str("ru_ru");
        b.w_i8(12);
        b.w_varint(0);
        b.w_bool(true);
        b.w_u8(0x7f);
        b.w_varint(1);
        b.w_bool(false);
        b.w_bool(false); // allows_listing = false
        b.w_varint(0);
    })
    .await;

    // Drain brand, enabled_features, select_known_packs
    loop {
        let pkt = cli.read().await;
        let mut r = Reader::new(&pkt);
        match r.varint().unwrap() {
            cfg::C_SELECT_KNOWN_PACKS => {
                cli.send(cfg::S_SELECT_KNOWN_PACKS, |b| {
                    b.w_varint(1);
                    b.w_str("minecraft");
                    b.w_str("core");
                    b.w_str(VERSION_NAME);
                })
                .await;
            }
            cfg::C_FINISH => {
                cli.send(cfg::S_FINISH, |_| {}).await;
                break;
            }
            _ => {}
        }
    }

    // NewPlayer handed to game loop with verified UUID, skin properties, and ClientInfo
    let np = recv_new_player(&new_rx, "NewPlayer").await;
    assert_eq!(np.uuid, expected_uuid);
    assert_eq!(np.name, "Notch");
    assert_eq!(
        np.properties,
        vec![("textures".into(), "eyJza2luIjoidGVzdCJ9".into(), Some("c2lnMTIz".into()))]
    );
    assert_eq!(np.info.locale, "ru_ru");
    assert!(!np.info.allows_listing);

    // Test encrypted play roundtrip both directions!
    let ka = encode_frame(&packet(play::C_KEEP_ALIVE, |b| b.w_i64(0x12345678)), 256).0;
    np.outbound.send(Out::Batch(vec![ka])).unwrap();
    let got_ka = cli.read().await;
    let mut r = Reader::new(&got_ka);
    assert_eq!(r.varint().unwrap(), play::C_KEEP_ALIVE);
    assert_eq!(r.i64().unwrap(), 0x12345678);

    cli.send(play::S_KEEP_ALIVE, |b| b.w_i64(0x12345678)).await;
    let inbound_ka = np.inbound.recv_timeout(Duration::from_secs(2)).expect("inbound play packet");
    let mut r = Reader::new(&inbound_ka);
    assert_eq!(r.varint().unwrap(), play::S_KEEP_ALIVE);
    assert_eq!(r.i64().unwrap(), 0x12345678);
}

#[tokio::test]
async fn online_mode_unverified_session_disconnects_with_vanilla_key() {
    let (session_url, _rx) = spawn_mock_mojang("204 No Content", "").await;
    let cfg = Config {
        online_mode: true,
        session_server_url: session_url,
        ..Config::default()
    };
    let (addr, _sh, _sv, _new_rx) = start_test_server(cfg, |_| LoginDecision::Allow).await;

    let mut cli = TestClient::connect(addr).await;
    cli.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    cli.send(login::S_HELLO, |b| {
        b.w_str("Pirate");
        b.w_uuid(Uuid::new_v4());
    })
    .await;

    let hello = cli.read().await;
    let mut r = Reader::new(&hello);
    assert_eq!(r.varint().unwrap(), login::C_HELLO);
    let _ = r.string(20).unwrap();
    let pub_der = r.byte_array(4096).unwrap().to_vec();
    let challenge = r.byte_array(64).unwrap().to_vec();

    let secret = crypt::random_secret_key();
    let enc_secret = crypt::encrypt_pkcs1_der(&pub_der, &secret).unwrap();
    let enc_challenge = crypt::encrypt_pkcs1_der(&pub_der, &challenge).unwrap();
    cli.send(login::S_KEY, |b| {
        b.w_varint(enc_secret.len() as i32);
        b.w_slice(&enc_secret);
        b.w_varint(enc_challenge.len() as i32);
        b.w_slice(&enc_challenge);
    })
    .await;
    cli.enable_encryption(&secret);

    let disc = cli.read().await;
    let mut r = Reader::new(&disc);
    assert_eq!(r.varint().unwrap(), login::C_DISCONNECT);
    let json = r.string(262144).unwrap();
    assert!(json.contains("multiplayer.disconnect.unverified_username"), "got {json}");
}

#[tokio::test]
async fn transfer_disabled_and_login_phase_ban_disconnect_early() {
    let cfg = Config {
        online_mode: false,
        accepts_transfers: false,
        ..Config::default()
    };
    let (addr, _sh, _sv, _new_rx) = start_test_server(cfg, |req| {
        if req.name == "BannedGuy" {
            LoginDecision::Deny(Text::key("multiplayer.disconnect.not_whitelisted"))
        } else {
            LoginDecision::Allow
        }
    })
    .await;

    // 1. Transfer rejected at handshake
    let mut c1 = TestClient::connect(addr).await;
    c1.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(3);
    })
    .await;
    let disc = c1.read().await;
    let mut r = Reader::new(&disc);
    assert_eq!(r.varint().unwrap(), login::C_DISCONNECT);
    assert!(r.string(262144).unwrap().contains("multiplayer.disconnect.transfers_disabled"));

    // 2. Non-whitelisted player rejected in LOGIN phase before compression/config
    let mut c2 = TestClient::connect(addr).await;
    c2.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    c2.send(login::S_HELLO, |b| {
        b.w_str("BannedGuy");
        b.w_uuid(Uuid::new_v4());
    })
    .await;
    let disc2 = c2.read().await;
    let mut r2 = Reader::new(&disc2);
    assert_eq!(r2.varint().unwrap(), login::C_DISCONNECT);
    assert!(r2.string(262144).unwrap().contains("multiplayer.disconnect.not_whitelisted"));
}

#[tokio::test]
async fn velocity_forwarding_e2e_and_required_resource_pack_decline() {
    let secret = "velocity-test-secret";
    let expected_uuid = Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap();
    let cfg = Config {
        online_mode: false,
        proxy_mode: ProxyMode::Velocity,
        velocity_secret: secret.into(),
        compression_threshold: -1,
        resource_pack: "https://example.com/pack.zip".into(),
        require_resource_pack: true,
        ..Config::default()
    };
    let (addr, _sh, _sv, _new_rx) = start_test_server(cfg, move |req| {
        assert_eq!(req.ip.to_string(), "198.51.100.42");
        assert_eq!(req.uuid, expected_uuid);
        LoginDecision::Allow
    })
    .await;

    let mut cli = TestClient::connect(addr).await;
    cli.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    cli.send(login::S_HELLO, |b| {
        b.w_str("ProxyUser");
        b.w_uuid(Uuid::new_v4());
    })
    .await;

    // Receive Velocity custom query
    let q = cli.read().await;
    let mut r = Reader::new(&q);
    assert_eq!(r.varint().unwrap(), login::C_CUSTOM_QUERY);
    let tx_id = r.varint().unwrap();
    assert_eq!(r.string(32767).unwrap(), proxy::VELOCITY_CHANNEL);

    // Send HMAC-SHA256 signed Velocity response
    let mut data = BytesMut::new();
    data.w_varint(4);
    data.w_str("198.51.100.42");
    data.w_uuid(expected_uuid);
    data.w_str("ProxyUser");
    data.w_varint(1);
    data.w_str("textures");
    data.w_str("c2tpbg==");
    data.w_bool(false);
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(&data);
    let sig = mac.finalize().into_bytes();
    cli.send(login::S_CUSTOM_QUERY_ANSWER, |b| {
        b.w_varint(tx_id);
        b.w_bool(true);
        b.w_slice(&sig);
        b.w_slice(&data);
    })
    .await;

    // Login finished with forwarded UUID & skin
    let fin = cli.read().await;
    let mut r = Reader::new(&fin);
    assert_eq!(r.varint().unwrap(), login::C_FINISHED);
    assert_eq!(r.uuid().unwrap(), expected_uuid);
    cli.send(login::S_ACKNOWLEDGED, |_| {}).await;

    // Complete known packs -> receive required resource pack -> DECLINE -> kicked!
    loop {
        let pkt = cli.read().await;
        let mut r = Reader::new(&pkt);
        match r.varint().unwrap() {
            cfg::C_SELECT_KNOWN_PACKS => {
                cli.send(cfg::S_SELECT_KNOWN_PACKS, |b| {
                    b.w_varint(1);
                    b.w_str("minecraft");
                    b.w_str("core");
                    b.w_str(VERSION_NAME);
                })
                .await;
            }
            cfg::C_RESOURCE_PACK_PUSH => {
                let rp_id = r.uuid().unwrap();
                assert_eq!(r.string(32767).unwrap(), "https://example.com/pack.zip");
                let _hash = r.string(40).unwrap();
                assert!(r.bool().unwrap()); // required
                cli.send(cfg::S_RESOURCE_PACK, |b| {
                    b.w_uuid(rp_id);
                    b.w_varint(1); // DECLINED
                })
                .await;
            }
            cfg::C_DISCONNECT => {
                // Successfully kicked for declining required resource pack!
                break;
            }
            _ => {}
        }
    }
}

#[tokio::test]
async fn handshake_version_threshold_and_transferred_flag() {
    let cfg = Config {
        online_mode: false,
        accepts_transfers: true,
        compression_threshold: -1,
        ..Config::default()
    };
    let (addr, _sh, _sv, new_rx) = start_test_server(cfg, |_| LoginDecision::Allow).await;

    // proto 776 (< 777) -> outdated_client
    let mut c_old = TestClient::connect(addr).await;
    c_old
        .send(handshake::INTENTION, |b| {
            b.w_varint(PROTOCOL_VERSION - 1);
            b.w_str("127.0.0.1");
            b.w_u16(addr.port());
            b.w_varint(2);
        })
        .await;
    let d_old = c_old.read().await;
    let mut r = Reader::new(&d_old);
    assert_eq!(r.varint().unwrap(), login::C_DISCONNECT);
    assert!(r.string(262144).unwrap().contains("multiplayer.disconnect.outdated_client"));

    // proto 778 (> 777) -> incompatible
    let mut c_new = TestClient::connect(addr).await;
    c_new
        .send(handshake::INTENTION, |b| {
            b.w_varint(PROTOCOL_VERSION + 1);
            b.w_str("127.0.0.1");
            b.w_u16(addr.port());
            b.w_varint(2);
        })
        .await;
    let d_new = c_new.read().await;
    let mut r = Reader::new(&d_new);
    assert_eq!(r.varint().unwrap(), login::C_DISCONNECT);
    assert!(r.string(262144).unwrap().contains("multiplayer.disconnect.incompatible"));

    // intent = 3 (TRANSFER) carries transferred=true into NewPlayer.info
    let mut c_tr = TestClient::connect(addr).await;
    c_tr.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(3);
    })
    .await;
    c_tr.send(login::S_HELLO, |b| {
        b.w_str("TransferKid");
        b.w_uuid(Uuid::new_v4());
    })
    .await;
    let fin = c_tr.read().await;
    let mut r = Reader::new(&fin);
    assert_eq!(r.varint().unwrap(), login::C_FINISHED);
    c_tr.send(login::S_ACKNOWLEDGED, |_| {}).await;
    loop {
        let pkt = c_tr.read().await;
        let mut r = Reader::new(&pkt);
        match r.varint().unwrap() {
            cfg::C_SELECT_KNOWN_PACKS => {
                c_tr.send(cfg::S_SELECT_KNOWN_PACKS, |b| {
                    b.w_varint(1);
                    b.w_str("minecraft");
                    b.w_str("core");
                    b.w_str(VERSION_NAME);
                })
                .await;
            }
            cfg::C_FINISH => {
                c_tr.send(cfg::S_FINISH, |_| {}).await;
                break;
            }
            _ => {}
        }
    }
    let np = recv_new_player(&new_rx, "transferred player").await;
    assert!(np.info.transferred, "transferred flag must be true for intent=3");
}

#[tokio::test]
async fn pending_login_duplicate_uuid_disconnects_earlier_session() {
    let cfg = Config {
        online_mode: false,
        compression_threshold: -1,
        ..Config::default()
    };
    let (addr, _sh, _sv, new_rx) = start_test_server(cfg, |_| LoginDecision::Allow).await;

    // Client 1 enters configuration and pauses before finishing
    let mut c1 = TestClient::connect(addr).await;
    c1.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    c1.send(login::S_HELLO, |b| {
        b.w_str("DupeUser");
        b.w_uuid(Uuid::new_v4());
    })
    .await;
    let fin1 = c1.read().await;
    assert_eq!(Reader::new(&fin1).varint().unwrap(), login::C_FINISHED);
    c1.send(login::S_ACKNOWLEDGED, |_| {}).await;
    // Drain initial config packets until select_known_packs (staying in config!)
    loop {
        let pkt = c1.read().await;
        if Reader::new(&pkt).varint().unwrap() == cfg::C_SELECT_KNOWN_PACKS {
            break;
        }
    }

    // Client 2 logs in with the exact same username/UUID concurrently
    let mut c2 = TestClient::connect(addr).await;
    c2.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    c2.send(login::S_HELLO, |b| {
        b.w_str("DupeUser");
        b.w_uuid(Uuid::new_v4());
    })
    .await;
    let fin2 = c2.read().await;
    assert_eq!(Reader::new(&fin2).varint().unwrap(), login::C_FINISHED);

    // Client 1 must be kicked from configuration with duplicate_login
    let kick = c1.read().await;
    let mut kr = Reader::new(&kick);
    assert_eq!(kr.varint().unwrap(), cfg::C_DISCONNECT);
    let tag = rine_protocol::nbt::read::read_network(&mut kr).unwrap().expect("disconnect nbt");
    let dbg = format!("{tag:?}");
    assert!(dbg.contains("multiplayer.disconnect.duplicate_login"), "got {dbg}");

    // Client 2 completes configuration normally
    c2.send(login::S_ACKNOWLEDGED, |_| {}).await;
    loop {
        let pkt = c2.read().await;
        match Reader::new(&pkt).varint().unwrap() {
            cfg::C_SELECT_KNOWN_PACKS => {
                c2.send(cfg::S_SELECT_KNOWN_PACKS, |b| {
                    b.w_varint(1);
                    b.w_str("minecraft");
                    b.w_str("core");
                    b.w_str(VERSION_NAME);
                })
                .await;
            }
            cfg::C_FINISH => {
                c2.send(cfg::S_FINISH, |_| {}).await;
                break;
            }
            _ => {}
        }
    }
    let np = recv_new_player(&new_rx, "second player joins").await;
    assert_eq!(np.name, "DupeUser");
}

#[tokio::test]
async fn legacy_ping_tcp_v1_3_v1_4_and_v1_6() {
    let cfg = Config {
        online_mode: false,
        motd: "Legacy Test".into(),
        max_players: 42,
        ..Config::default()
    };
    let (addr, _sh, _sv, _new_rx) = start_test_server(cfg, |_| LoginDecision::Allow).await;

    async fn read_legacy_reply(mut s: TcpStream) -> String {
        let mut resp = Vec::new();
        s.read_to_end(&mut resp).await.unwrap();
        assert_eq!(resp[0], 0xFF, "legacy reply must start with 0xFF");
        let char_count = u16::from_be_bytes([resp[1], resp[2]]) as usize;
        assert_eq!(resp.len(), 3 + char_count * 2);
        let units: Vec<u16> = resp[3..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16(&units).unwrap()
    }

    // 1.3 ping: [0xFE]
    let mut s1 = TcpStream::connect(addr).await.unwrap();
    s1.write_all(&[0xFE]).await.unwrap();
    let r1 = read_legacy_reply(s1).await;
    assert_eq!(r1, "Legacy Test\u{00A7}0\u{00A7}42");

    // 1.4-1.5 ping: [0xFE, 0x01]
    let mut s2 = TcpStream::connect(addr).await.unwrap();
    s2.write_all(&[0xFE, 0x01]).await.unwrap();
    let r2 = read_legacy_reply(s2).await;
    assert_eq!(r2, format!("\u{00A7}1\0127\0{VERSION_NAME}\0Legacy Test\00\042"));

    // 1.6 ping: [0xFE, 0x01, 0xFA, "MC|PingHost", ...]
    let mut payload = Vec::new();
    payload.push(74u8);
    let host: Vec<u16> = "127.0.0.1".encode_utf16().collect();
    payload.extend_from_slice(&(host.len() as u16).to_be_bytes());
    for u in host {
        payload.extend_from_slice(&u.to_be_bytes());
    }
    payload.extend_from_slice(&(addr.port() as i32).to_be_bytes());

    let mut pkt = vec![0xFE, 0x01, 0xFA];
    let ch: Vec<u16> = "MC|PingHost".encode_utf16().collect();
    pkt.extend_from_slice(&(ch.len() as u16).to_be_bytes());
    for u in ch {
        pkt.extend_from_slice(&u.to_be_bytes());
    }
    pkt.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    pkt.extend_from_slice(&payload);

    let mut s3 = TcpStream::connect(addr).await.unwrap();
    s3.write_all(&pkt).await.unwrap();
    let r3 = read_legacy_reply(s3).await;
    assert_eq!(r3, format!("\u{00A7}1\0127\0{VERSION_NAME}\0Legacy Test\00\042"));
}

#[tokio::test]
async fn login_and_config_cookies_plugin_channels_ping_links_report_details_e2e() {
    let cfg = Config {
        online_mode: false,
        compression_threshold: -1,
        bug_report_link: "https://example.com/bugs".into(),
        server_links: vec![
            crate::config::ServerLinkConfig {
                known: Some("support".into()),
                label: None,
                url: "https://example.com/support".into(),
            },
            crate::config::ServerLinkConfig {
                known: None,
                label: Some(r#"{"text":"Wiki","color":"gold"}"#.into()),
                url: "https://example.com/wiki".into(),
            },
        ],
        custom_report_details: vec![("Engine".into(), "Rine".into())],
        ..Config::default()
    };
    let (addr, _sh, svc, new_rx) = start_test_server(cfg, |_| LoginDecision::Allow).await;
    svc.set_session_options(SessionOptions {
        login_cookie_requests: vec!["rinesrv:login_tok".into()],
        config_store_cookies: vec![("rinesrv:stored".into(), b"v1".to_vec())],
        config_cookie_requests: vec!["rinesrv:cfg_tok".into()],
        config_custom_payloads: vec![("rinesrv:hello".into(), b"hi".to_vec())],
        config_pings: vec![0x55AA],
        config_resource_pack_pops: Vec::new(),
        config_transfer: None,
        ..Default::default()
    });

    let mut cli = TestClient::connect(addr).await;
    cli.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    cli.send(login::S_HELLO, |b| {
        b.w_str("CookieUser");
        b.w_uuid(Uuid::new_v4());
    })
    .await;

    // 1. Login cookie_request -> cookie_response
    let lcreq = cli.read().await;
    let mut r = Reader::new(&lcreq);
    assert_eq!(r.varint().unwrap(), login::C_COOKIE_REQUEST);
    assert_eq!(r.string(32767).unwrap(), "rinesrv:login_tok");
    cli.send(login::S_COOKIE_RESPONSE, |b| {
        b.w_str("rinesrv:login_tok");
        b.w_bool(true);
        b.w_varint(3);
        b.w_slice(b"abc");
    })
    .await;

    let fin = cli.read().await;
    assert_eq!(Reader::new(&fin).varint().unwrap(), login::C_FINISHED);
    cli.send(login::S_ACKNOWLEDGED, |_| {}).await;

    // Register two plugin channels, unregister one, send custom payload
    let reg_data = session::encode_channel_list(&["bungee:main", "rinesrv:ui"]);
    cli.send(cfg::S_CUSTOM_PAYLOAD, |b| {
        b.w_str("minecraft:register");
        b.w_slice(&reg_data);
    })
    .await;
    cli.send(cfg::S_CUSTOM_PAYLOAD, |b| {
        b.w_str("minecraft:unregister");
        b.w_slice(b"bungee:main");
    })
    .await;
    cli.send(cfg::S_CUSTOM_PAYLOAD, |b| {
        b.w_str("rinesrv:ui");
        b.w_slice(b"ping");
    })
    .await;

    let mut saw_links = false;
    let mut saw_details = false;
    let mut saw_custom_out = false;
    let mut saw_store_cookie = false;
    let mut saw_cfg_cookie_req = false;
    let mut saw_ping = false;

    loop {
        let pkt = cli.read().await;
        let mut r = Reader::new(&pkt);
        match r.varint().unwrap() {
            cfg::C_SERVER_LINKS => {
                assert_eq!(r.varint().unwrap(), 3);
                saw_links = true;
            }
            cfg::C_CUSTOM_REPORT_DETAILS => {
                assert_eq!(r.varint().unwrap(), 1);
                assert_eq!(r.string(128).unwrap(), "Engine");
                assert_eq!(r.string(4096).unwrap(), "Rine");
                saw_details = true;
            }
            cfg::C_CUSTOM_PAYLOAD => {
                let ch = r.string(32767).unwrap();
                if ch == "rinesrv:hello" {
                    assert_eq!(r.rest(), b"hi");
                    saw_custom_out = true;
                }
            }
            cfg::C_STORE_COOKIE => {
                assert_eq!(r.string(32767).unwrap(), "rinesrv:stored");
                assert_eq!(r.byte_array(5120).unwrap(), b"v1");
                saw_store_cookie = true;
            }
            cfg::C_COOKIE_REQUEST => {
                let key = r.string(32767).unwrap().to_string();
                assert_eq!(key, "rinesrv:cfg_tok");
                saw_cfg_cookie_req = true;
                cli.send(cfg::S_COOKIE_RESPONSE, |b| {
                    b.w_str(&key);
                    b.w_bool(true);
                    b.w_varint(2);
                    b.w_slice(b"ok");
                })
                .await;
            }
            cfg::C_PING => {
                let id = r.i32().unwrap();
                assert_eq!(id, 0x55AA);
                saw_ping = true;
                cli.send(cfg::S_PONG, |b| b.w_i32(id)).await;
            }
            cfg::C_SELECT_KNOWN_PACKS => {
                cli.send(cfg::S_SELECT_KNOWN_PACKS, |b| {
                    b.w_varint(1);
                    b.w_str("minecraft");
                    b.w_str("core");
                    b.w_str(VERSION_NAME);
                })
                .await;
            }
            cfg::C_FINISH => {
                cli.send(cfg::S_FINISH, |_| {}).await;
                break;
            }
            _ => {}
        }
    }
    assert!(saw_links && saw_details && saw_custom_out && saw_store_cookie && saw_cfg_cookie_req && saw_ping);

    let np = recv_new_player(&new_rx, "NewPlayer").await;
    assert_eq!(np.info.channels, vec!["rinesrv:ui"]);
    assert_eq!(np.info.config_payloads, vec![("rinesrv:ui".into(), b"ping".to_vec())]);
    assert_eq!(np.info.acked_pings, vec![0x55AA]);
    assert!(np.info.cookies.contains(&("rinesrv:login_tok".into(), Some(b"abc".to_vec()))));
    assert!(np.info.cookies.contains(&("rinesrv:cfg_tok".into(), Some(b"ok".to_vec()))));
}

#[tokio::test]
async fn unexpected_config_cookie_response_disconnects_and_config_transfer_works() {
    let cfg = Config {
        online_mode: false,
        compression_threshold: -1,
        ..Config::default()
    };
    let (addr, _sh, svc, _new_rx) = start_test_server(cfg, |_| LoginDecision::Allow).await;

    // 1. Unsolicited cfg::S_COOKIE_RESPONSE kicks with unexpected_query_response
    let mut c1 = TestClient::connect(addr).await;
    c1.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    c1.send(login::S_HELLO, |b| {
        b.w_str("BadCookie");
        b.w_uuid(Uuid::new_v4());
    })
    .await;
    assert_eq!(Reader::new(&c1.read().await).varint().unwrap(), login::C_FINISHED);
    c1.send(login::S_ACKNOWLEDGED, |_| {}).await;
    c1.send(cfg::S_COOKIE_RESPONSE, |b| {
        b.w_str("evil:unsolicited");
        b.w_bool(false);
    })
    .await;
    loop {
        let pkt = c1.read().await;
        let mut r = Reader::new(&pkt);
        if r.varint().unwrap() == cfg::C_DISCONNECT {
            let tag = rine_protocol::nbt::read::read_network(&mut r).unwrap().unwrap();
            assert!(format!("{tag:?}").contains("multiplayer.disconnect.unexpected_query_response"));
            break;
        }
    }

    // 2. Config-phase C_TRANSFER sends target host & port
    svc.set_session_options(SessionOptions {
        config_transfer: Some(("play.example.com".into(), 25566)),
        ..Default::default()
    });
    let mut c2 = TestClient::connect(addr).await;
    c2.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    c2.send(login::S_HELLO, |b| {
        b.w_str("MoveMe");
        b.w_uuid(Uuid::new_v4());
    })
    .await;
    assert_eq!(Reader::new(&c2.read().await).varint().unwrap(), login::C_FINISHED);
    c2.send(login::S_ACKNOWLEDGED, |_| {}).await;
    loop {
        let pkt = c2.read().await;
        let mut r = Reader::new(&pkt);
        if r.varint().unwrap() == cfg::C_TRANSFER {
            assert_eq!(r.string(32767).unwrap(), "play.example.com");
            assert_eq!(r.varint().unwrap(), 25566);
            break;
        }
    }
}

#[tokio::test]
async fn multi_pack_resource_pack_queue_json_prompt_sha1_pop_and_localized_coc() {
    let mut coc_dir = std::env::temp_dir();
    coc_dir.push(format!("rine_coc_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&coc_dir);
    std::fs::create_dir_all(&coc_dir).unwrap();
    std::fs::write(coc_dir.join("en_us.txt"), "English rules").unwrap();
    std::fs::write(coc_dir.join("ru_ru.txt"), "Русские правила").unwrap();

    let valid_sha1 = "0123456789abcdef0123456789abcdef01234567";
    let cfg = Config {
        online_mode: false,
        compression_threshold: -1,
        enable_code_of_conduct: true,
        code_of_conduct_dir: coc_dir.to_string_lossy().into_owned(),
        resource_pack: "https://example.com/pack1.zip".into(),
        resource_pack_sha1: "not-a-valid-sha1".into(),
        require_resource_pack: false,
        resource_pack_prompt: r#"{"text":"Install Pack 1","color":"green"}"#.into(),
        extra_resource_packs: vec![crate::config::ResourcePackEntry {
            url: "https://example.com/pack2.zip".into(),
            id: String::new(),
            sha1: valid_sha1.into(),
            required: false,
            prompt: String::new(),
        }],
        ..Config::default()
    };
    let (addr, _sh, svc, new_rx) = start_test_server(cfg, |_| LoginDecision::Allow).await;
    svc.set_session_options(SessionOptions {
        config_resource_pack_pops: vec![None],
        ..Default::default()
    });

    let mut cli = TestClient::connect(addr).await;
    cli.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    cli.send(login::S_HELLO, |b| {
        b.w_str("PackUser");
        b.w_uuid(Uuid::new_v4());
    })
    .await;
    assert_eq!(Reader::new(&cli.read().await).varint().unwrap(), login::C_FINISHED);
    cli.send(login::S_ACKNOWLEDGED, |_| {}).await;
    // Send Russian locale BEFORE select_known_packs so localized ru_ru.txt is selected!
    cli.send(cfg::S_CLIENT_INFORMATION, |b| {
        b.w_str("ru_RU");
        b.w_i8(10);
        b.w_varint(0);
        b.w_bool(true);
        b.w_u8(0x7f);
        b.w_varint(1);
        b.w_bool(false);
        b.w_bool(true);
        b.w_varint(0);
    })
    .await;

    let mut saw_pop = false;
    let mut saw_coc = false;
    let mut packs_seen = 0usize;
    loop {
        let pkt = cli.read().await;
        let mut r = Reader::new(&pkt);
        match r.varint().unwrap() {
            cfg::C_RESOURCE_PACK_POP => {
                assert!(!r.bool().unwrap());
                saw_pop = true;
            }
            cfg::C_SELECT_KNOWN_PACKS => {
                cli.send(cfg::S_SELECT_KNOWN_PACKS, |b| {
                    b.w_varint(1);
                    b.w_str("minecraft");
                    b.w_str("core");
                    b.w_str(VERSION_NAME);
                })
                .await;
            }
            cfg::C_CODE_OF_CONDUCT => {
                assert_eq!(r.string(32767).unwrap(), "Русские правила");
                saw_coc = true;
                cli.send(cfg::S_ACCEPT_CODE_OF_CONDUCT, |_| {}).await;
            }
            cfg::C_RESOURCE_PACK_PUSH => {
                let rp_id = r.uuid().unwrap();
                let url = r.string(32767).unwrap();
                let hash = r.string(40).unwrap();
                let _req = r.bool().unwrap();
                let has_prompt = r.bool().unwrap();
                packs_seen += 1;
                if packs_seen == 1 {
                    assert_eq!(url, "https://example.com/pack1.zip");
                    assert_eq!(hash, "not-a-valid-sha1", "invalid SHA-1 is retained with a warning per DedicatedServerProperties");
                    assert!(has_prompt);
                    let prompt_tag = rine_protocol::nbt::read::read_network(&mut r).unwrap().unwrap();
                    assert!(matches!(prompt_tag, rine_protocol::nbt::Tag::Compound(_)));
                    // Non-terminal ACCEPTED + DOWNLOADED, then terminal FAILED_DOWNLOAD (2)
                    cli.send(cfg::S_RESOURCE_PACK, |b| { b.w_uuid(rp_id); b.w_varint(3); }).await;
                    cli.send(cfg::S_RESOURCE_PACK, |b| { b.w_uuid(rp_id); b.w_varint(4); }).await;
                    cli.send(cfg::S_RESOURCE_PACK, |b| { b.w_uuid(rp_id); b.w_varint(2); }).await;
                } else {
                    assert_eq!(url, "https://example.com/pack2.zip");
                    assert_eq!(hash, valid_sha1);
                    assert!(!has_prompt);
                    cli.send(cfg::S_RESOURCE_PACK, |b| { b.w_uuid(rp_id); b.w_varint(0); }).await;
                }
            }
            cfg::C_FINISH => {
                cli.send(cfg::S_FINISH, |_| {}).await;
                break;
            }
            _ => {}
        }
    }
    assert!(saw_pop && saw_coc && packs_seen == 2);
    let np = recv_new_player(&new_rx, "joined after 2 packs").await;
    assert_eq!(np.name, "PackUser");
    let _ = std::fs::remove_dir_all(&coc_dir);
}

#[tokio::test]
async fn login_custom_query_exchange_and_unsolicited_rejection() {
    let cfg = Config {
        online_mode: false,
        compression_threshold: -1,
        ..Config::default()
    };
    let (addr, _sh, svc, new_rx) = start_test_server(cfg, |_| LoginDecision::Allow).await;
    svc.set_session_options(SessionOptions {
        login_custom_queries: vec![
            (42, "rinesrv:handshake".into(), b"hello".to_vec()),
            (43, "rinesrv:optional".into(), Vec::new()),
        ],
        ..Default::default()
    });

    // 1. Valid answers (one with payload, one absent)
    let mut cli = TestClient::connect(addr).await;
    cli.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    cli.send(login::S_HELLO, |b| {
        b.w_str("QueryUser");
        b.w_uuid(Uuid::new_v4());
    })
    .await;

    let mut seen = Vec::new();
    for _ in 0..2 {
        let pkt = cli.read().await;
        let mut r = Reader::new(&pkt);
        assert_eq!(r.varint().unwrap(), login::C_CUSTOM_QUERY);
        let tx = r.varint().unwrap();
        let ch = r.string(32767).unwrap().to_string();
        let data = r.rest().to_vec();
        seen.push((tx, ch, data));
    }
    assert_eq!(seen[0], (42, "rinesrv:handshake".into(), b"hello".to_vec()));
    assert_eq!(seen[1], (43, "rinesrv:optional".into(), Vec::new()));

    cli.send(login::S_CUSTOM_QUERY_ANSWER, |b| {
        b.w_varint(42);
        b.w_bool(true);
        b.w_slice(b"world");
    })
    .await;
    cli.send(login::S_CUSTOM_QUERY_ANSWER, |b| {
        b.w_varint(43);
        b.w_bool(false);
    })
    .await;

    assert_eq!(Reader::new(&cli.read().await).varint().unwrap(), login::C_FINISHED);
    cli.send(login::S_ACKNOWLEDGED, |_| {}).await;
    loop {
        let pkt = cli.read().await;
        let mut r = Reader::new(&pkt);
        match r.varint().unwrap() {
            cfg::C_SELECT_KNOWN_PACKS => {
                cli.send(cfg::S_SELECT_KNOWN_PACKS, |b| {
                    b.w_varint(1);
                    b.w_str("minecraft");
                    b.w_str("core");
                    b.w_str(VERSION_NAME);
                })
                .await;
            }
            cfg::C_FINISH => {
                cli.send(cfg::S_FINISH, |_| {}).await;
                break;
            }
            _ => {}
        }
    }
    let np = recv_new_player(&new_rx, "joined after login custom queries").await;
    assert_eq!(
        np.info.login_query_answers,
        vec![(42, Some(b"world".to_vec())), (43, None)]
    );

    // 2. Unsolicited tx_id disconnects with unexpected_query_response
    let mut bad = TestClient::connect(addr).await;
    bad.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    bad.send(login::S_HELLO, |b| {
        b.w_str("BadQuery");
        b.w_uuid(Uuid::new_v4());
    })
    .await;
    let _ = bad.read().await;
    let _ = bad.read().await;
    bad.send(login::S_CUSTOM_QUERY_ANSWER, |b| {
        b.w_varint(999);
        b.w_bool(false);
    })
    .await;
    let disc = bad.read().await;
    let mut dr = Reader::new(&disc);
    assert_eq!(dr.varint().unwrap(), login::C_DISCONNECT);
    assert!(dr.string(32767).unwrap().contains("unexpected_query_response"));
}

#[tokio::test]
async fn config_dialogs_post_effects_reset_chat_features_and_click_action() {
    let cfg = Config {
        online_mode: false,
        compression_threshold: -1,
        initial_enabled_packs: vec![
            "vanilla".into(),
            "minecart_improvements".into(),
            "trade_rebalance".into(),
        ],
        initial_disabled_packs: vec!["trade_rebalance".into()],
        ..Config::default()
    };
    let (addr, _sh, svc, new_rx) = start_test_server(cfg, |_| LoginDecision::Allow).await;
    let sample_dialog = rine_protocol::nbt::Tag::compound()
        .with("type", rine_protocol::nbt::Tag::String("minecraft:notice".into()))
        .with("title", rine_protocol::nbt::Tag::String("Welcome".into()));
    svc.set_session_options(SessionOptions {
        config_reset_chat: true,
        config_post_effects: Some(vec!["minecraft:creeper".into()]),
        config_show_dialogs: vec![sample_dialog.clone()],
        config_clear_dialog: true,
        ..Default::default()
    });

    let mut cli = TestClient::connect(addr).await;
    cli.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    cli.send(login::S_HELLO, |b| {
        b.w_str("CfgFeatUser");
        b.w_uuid(Uuid::new_v4());
    })
    .await;
    assert_eq!(Reader::new(&cli.read().await).varint().unwrap(), login::C_FINISHED);
    cli.send(login::S_ACKNOWLEDGED, |_| {}).await;

    // Send two custom_click_action packets (one with compound payload, one empty END tag)
    let click_payload = rine_protocol::nbt::Tag::compound()
        .with("choice", rine_protocol::nbt::Tag::String("accept".into()));
    cli.send(cfg::S_CUSTOM_CLICK_ACTION, |b| {
        b.w_str("rinesrv:confirm");
        let mut nbt_buf = BytesMut::new();
        click_payload.write_network(&mut nbt_buf);
        b.w_varint(nbt_buf.len() as i32);
        b.w_slice(&nbt_buf);
    })
    .await;
    cli.send(cfg::S_CUSTOM_CLICK_ACTION, |b| {
        b.w_str("rinesrv:cancel");
        b.w_varint(1);
        b.w_u8(rine_protocol::nbt::END);
    })
    .await;

    let mut saw_features = Vec::new();
    let mut saw_reset_chat = false;
    let mut saw_post_effects = Vec::new();
    let mut saw_dialog = None;
    let mut saw_clear_dialog = false;

    loop {
        let pkt = cli.read().await;
        let mut r = Reader::new(&pkt);
        match r.varint().unwrap() {
            cfg::C_UPDATE_ENABLED_FEATURES => {
                let n = r.varint().unwrap();
                for _ in 0..n {
                    saw_features.push(r.string(32767).unwrap().to_string());
                }
            }
            cfg::C_RESET_CHAT => saw_reset_chat = true,
            cfg::C_POST_EFFECTS => {
                let n = r.varint().unwrap();
                for _ in 0..n {
                    saw_post_effects.push(r.string(32767).unwrap().to_string());
                }
            }
            cfg::C_SHOW_DIALOG => {
                // Context-free NBT directly (no leading holder varint)
                saw_dialog = rine_protocol::nbt::read::read_network(&mut r).unwrap();
            }
            cfg::C_CLEAR_DIALOG => saw_clear_dialog = true,
            cfg::C_SELECT_KNOWN_PACKS => {
                cli.send(cfg::S_SELECT_KNOWN_PACKS, |b| {
                    b.w_varint(1);
                    b.w_str("minecraft");
                    b.w_str("core");
                    b.w_str(VERSION_NAME);
                })
                .await;
            }
            cfg::C_FINISH => {
                cli.send(cfg::S_FINISH, |_| {}).await;
                break;
            }
            _ => {}
        }
    }

    assert_eq!(saw_features, vec!["minecraft:vanilla", "minecraft:minecart_improvements"]);
    assert!(saw_reset_chat);
    assert_eq!(saw_post_effects, vec!["minecraft:creeper"]);
    assert_eq!(saw_dialog, Some(sample_dialog));
    assert!(saw_clear_dialog);

    let np = recv_new_player(&new_rx, "joined after config features/dialogs").await;
    assert_eq!(
        np.info.config_click_actions,
        vec![
            ("rinesrv:confirm".into(), Some(click_payload)),
            ("rinesrv:cancel".into(), None),
        ]
    );
}

#[tokio::test]
async fn offline_encryption_should_authenticate_false() {
    let cfg = Config {
        online_mode: false,
        encrypt_offline: true,
        compression_threshold: -1,
        // Unreachable session URL proves Mojang hasJoined is NOT contacted.
        session_server_url: "http://127.0.0.1:1/never-called".into(),
        ..Config::default()
    };
    let (addr, _sh, _svc, new_rx) = start_test_server(cfg, |_| LoginDecision::Allow).await;

    let mut cli = TestClient::connect(addr).await;
    cli.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    cli.send(login::S_HELLO, |b| {
        b.w_str("LocalEnc");
        b.w_uuid(Uuid::new_v4());
    })
    .await;

    let hello = cli.read().await;
    let mut hr = Reader::new(&hello);
    assert_eq!(hr.varint().unwrap(), login::C_HELLO);
    assert_eq!(hr.string(20).unwrap(), "");
    let pk_der = hr.byte_array(1024).unwrap().to_vec();
    let challenge = hr.byte_array(64).unwrap().to_vec();
    let should_authenticate = hr.bool().unwrap();
    assert!(!should_authenticate, "offline encryption must set shouldAuthenticate=false");

    let secret = [0x42u8; 16];
    let enc_secret = crypt::encrypt_pkcs1_der(&pk_der, &secret).unwrap();
    let enc_challenge = crypt::encrypt_pkcs1_der(&pk_der, &challenge).unwrap();
    cli.send(login::S_KEY, |b| {
        b.w_varint(enc_secret.len() as i32);
        b.w_slice(&enc_secret);
        b.w_varint(enc_challenge.len() as i32);
        b.w_slice(&enc_challenge);
    })
    .await;
    cli.enable_encryption(&secret);

    let fin = cli.read().await;
    let mut fr = Reader::new(&fin);
    assert_eq!(fr.varint().unwrap(), login::C_FINISHED);
    assert_eq!(fr.uuid().unwrap(), offline_uuid("LocalEnc"));
    cli.send(login::S_ACKNOWLEDGED, |_| {}).await;
    loop {
        let pkt = cli.read().await;
        let mut r = Reader::new(&pkt);
        match r.varint().unwrap() {
            cfg::C_SELECT_KNOWN_PACKS => {
                cli.send(cfg::S_SELECT_KNOWN_PACKS, |b| {
                    b.w_varint(1);
                    b.w_str("minecraft");
                    b.w_str("core");
                    b.w_str(VERSION_NAME);
                })
                .await;
            }
            cfg::C_FINISH => {
                cli.send(cfg::S_FINISH, |_| {}).await;
                break;
            }
            _ => {}
        }
    }
    let np = recv_new_player(&new_rx, "joined with offline encryption").await;
    assert_eq!(np.uuid, offline_uuid("LocalEnc"));
}

#[tokio::test]
async fn live_play_to_configuration_reconfiguration_preserves_tcp_and_sends_reset_chat() {
    let cfg = Config {
        online_mode: false,
        compression_threshold: 64,
        ..Config::default()
    };
    let (addr, _sh, _svc, new_rx) = start_test_server(cfg, |_| LoginDecision::Allow).await;
    let mut cli = TestClient::connect(addr).await;

    cli.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    cli.send(login::S_HELLO, |b| {
        b.w_str("ReconfUser");
        b.w_uuid(Uuid::new_v4());
    })
    .await;

    // Compression + Login Finished
    let comp = cli.read().await;
    let mut cr = Reader::new(&comp);
    assert_eq!(cr.varint().unwrap(), login::C_COMPRESSION);
    let th = cr.varint().unwrap();
    cli.threshold = th;
    cli.dec.set_compression(th);

    assert_eq!(Reader::new(&cli.read().await).varint().unwrap(), login::C_FINISHED);
    cli.send(login::S_ACKNOWLEDGED, |_| {}).await;
    loop {
        let pkt = cli.read().await;
        let mut r = Reader::new(&pkt);
        match r.varint().unwrap() {
            cfg::C_SELECT_KNOWN_PACKS => {
                cli.send(cfg::S_SELECT_KNOWN_PACKS, |b| {
                    b.w_varint(1);
                    b.w_str("minecraft");
                    b.w_str("core");
                    b.w_str(VERSION_NAME);
                })
                .await;
            }
            cfg::C_FINISH => {
                cli.send(cfg::S_FINISH, |_| {}).await;
                break;
            }
            _ => {}
        }
    }

    // First Play handoff
    let np1 = recv_new_player(&new_rx, "first play join").await;
    assert_eq!(np1.name, "ReconfUser");

    // Server initiates Play -> Configuration switch on the SAME TCP socket via standard Out::Batch
    let start_cfg_frame = encode_frame(&crate::out::start_configuration(), th).0;
    np1.outbound.send(Out::Batch(vec![start_cfg_frame])).unwrap();

    // Client receives play::C_START_CONFIGURATION (120) and replies play::S_CONFIGURATION_ACKNOWLEDGED (16)
    let sc = cli.read().await;
    assert_eq!(Reader::new(&sc).varint().unwrap(), play::C_START_CONFIGURATION);
    cli.send(play::S_CONFIGURATION_ACKNOWLEDGED, |_| {}).await;

    // Client now runs Configuration again and MUST receive cfg::C_RESET_CHAT (6)
    let mut saw_reset_chat = false;
    loop {
        let pkt = cli.read().await;
        let mut r = Reader::new(&pkt);
        match r.varint().unwrap() {
            cfg::C_RESET_CHAT => saw_reset_chat = true,
            cfg::C_SELECT_KNOWN_PACKS => {
                cli.send(cfg::S_SELECT_KNOWN_PACKS, |b| {
                    b.w_varint(1);
                    b.w_str("minecraft");
                    b.w_str("core");
                    b.w_str(VERSION_NAME);
                })
                .await;
            }
            cfg::C_FINISH => {
                cli.send(cfg::S_FINISH, |_| {}).await;
                break;
            }
            _ => {}
        }
    }
    assert!(saw_reset_chat, "reconfiguration must send cfg::C_RESET_CHAT");

    // Second Play handoff on the exact same TCP connection!
    let np2 = recv_new_player(&new_rx, "re-entered play after reconfigure").await;
    assert_eq!(np2.uuid, np1.uuid);
}

#[tokio::test]
async fn play_ewma_rate_limiter_disconnects_burst_flooder() {
    let cfg = Config {
        online_mode: false,
        compression_threshold: -1,
        rate_limit: 5,
        ..Config::default()
    };
    let (addr, _sh, _svc, new_rx) = start_test_server(cfg, |_| LoginDecision::Allow).await;
    let mut cli = TestClient::connect(addr).await;

    cli.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    cli.send(login::S_HELLO, |b| {
        b.w_str("Flooder");
        b.w_uuid(Uuid::new_v4());
    })
    .await;
    assert_eq!(Reader::new(&cli.read().await).varint().unwrap(), login::C_FINISHED);
    cli.send(login::S_ACKNOWLEDGED, |_| {}).await;
    loop {
        let pkt = cli.read().await;
        let mut r = Reader::new(&pkt);
        match r.varint().unwrap() {
            cfg::C_SELECT_KNOWN_PACKS => {
                cli.send(cfg::S_SELECT_KNOWN_PACKS, |b| {
                    b.w_varint(1);
                    b.w_str("minecraft");
                    b.w_str("core");
                    b.w_str(VERSION_NAME);
                })
                .await;
            }
            cfg::C_FINISH => {
                cli.send(cfg::S_FINISH, |_| {}).await;
                break;
            }
            _ => {}
        }
    }
    let _np = recv_new_player(&new_rx, "flooder joined").await;

    // 25 packets in one burst -> projected EWMA = 0.25 * 25 = 6.25 > 5 -> disconnect.exceeded_packet_rate
    for _ in 0..25 {
        cli.send(play::S_CLIENT_TICK_END, |_| {}).await;
    }
    let disc = cli.read().await;
    let mut dr = Reader::new(&disc);
    assert_eq!(dr.varint().unwrap(), play::C_DISCONNECT);
    let tag = rine_protocol::nbt::read::read_network(&mut dr).unwrap().unwrap();
    let s = format!("{tag:?}");
    assert!(s.contains("exceeded_packet_rate"), "expected exceeded_packet_rate, got {s}");
}

#[tokio::test]
async fn play_bounded_inbound_queue_disconnects_unthrottled_flooder() {
    let cfg = Config {
        online_mode: false,
        compression_threshold: -1,
        rate_limit: 0, // disabled; bounded inbound channel must still cap memory
        ..Config::default()
    };
    let (addr, _sh, _svc, new_rx) = start_test_server(cfg, |_| LoginDecision::Allow).await;
    let mut cli = TestClient::connect(addr).await;

    cli.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    cli.send(login::S_HELLO, |b| {
        b.w_str("QueueFlood");
        b.w_uuid(Uuid::new_v4());
    })
    .await;
    assert_eq!(Reader::new(&cli.read().await).varint().unwrap(), login::C_FINISHED);
    cli.send(login::S_ACKNOWLEDGED, |_| {}).await;
    loop {
        let pkt = cli.read().await;
        let mut r = Reader::new(&pkt);
        match r.varint().unwrap() {
            cfg::C_SELECT_KNOWN_PACKS => {
                cli.send(cfg::S_SELECT_KNOWN_PACKS, |b| {
                    b.w_varint(1);
                    b.w_str("minecraft");
                    b.w_str("core");
                    b.w_str(VERSION_NAME);
                })
                .await;
            }
            cfg::C_FINISH => {
                cli.send(cfg::S_FINISH, |_| {}).await;
                break;
            }
            _ => {}
        }
    }
    let _np = recv_new_player(&new_rx, "queue flooder joined").await;

    // Do NOT drain `_np.inbound`: send INBOUND_CHANNEL_CAP + 8 packets in one batch
    let single = encode_frame(&packet(play::S_CLIENT_TICK_END, |_| {}), -1).0;
    let mut flood = Vec::with_capacity(single.len() * (INBOUND_CHANNEL_CAP + 8));
    for _ in 0..(INBOUND_CHANNEL_CAP + 8) {
        flood.extend_from_slice(&single);
    }
    let _ = cli.sock.write_all(&flood).await;

    let disc = cli.read().await;
    let mut dr = Reader::new(&disc);
    assert_eq!(dr.varint().unwrap(), play::C_DISCONNECT);
    assert_eq!(_np.inbound.len(), INBOUND_CHANNEL_CAP);
}

#[tokio::test]
async fn select_known_packs_without_core_sends_full_nbt_registry_data_instead_of_kicking() {
    let cfg = Config {
        online_mode: false,
        compression_threshold: -1,
        ..Config::default()
    };
    let (addr, _sh, svc, new_rx) = start_test_server(cfg, |_| LoginDecision::Allow).await;
    // Also inject a custom datapack biome to verify custom entry NBT serialization.
    let custom_nbt = rine_protocol::nbt::Tag::compound()
        .with("has_precipitation", rine_protocol::nbt::Tag::Byte(1))
        .with("temperature", rine_protocol::nbt::Tag::Double(0.8));
    svc.set_session_options(SessionOptions {
        custom_registry_entries: vec![(
            "minecraft:worldgen/biome".into(),
            vec![session::RegistryEntryData {
                id: "mypack:crystal_forest".into(),
                data: Some(custom_nbt.clone()),
            }],
        )],
        ..SessionOptions::default()
    });

    let mut cli = TestClient::connect(addr).await;
    cli.send(handshake::INTENTION, |b| {
        b.w_varint(PROTOCOL_VERSION);
        b.w_str("127.0.0.1");
        b.w_u16(addr.port());
        b.w_varint(2);
    })
    .await;
    cli.send(login::S_HELLO, |b| {
        b.w_str("NoCoreBot");
        b.w_uuid(Uuid::new_v4());
    })
    .await;
    assert_eq!(Reader::new(&cli.read().await).varint().unwrap(), login::C_FINISHED);
    cli.send(login::S_ACKNOWLEDGED, |_| {}).await;

    let mut total_nbt_entries = 0usize;
    let mut saw_custom_biome = false;
    loop {
        let pkt = cli.read().await;
        let mut r = Reader::new(&pkt);
        match r.varint().unwrap() {
            cfg::C_SELECT_KNOWN_PACKS => {
                // Reply with ZERO known packs (client does not have minecraft:core 26.3).
                cli.send(cfg::S_SELECT_KNOWN_PACKS, |b| b.w_varint(0)).await;
            }
            cfg::C_REGISTRY_DATA => {
                let reg_name = r.string(32767).unwrap().to_string();
                let count = r.varint().unwrap();
                for _ in 0..count {
                    let entry_id = r.string(32767).unwrap().to_string();
                    let has_data = r.bool().unwrap();
                    assert!(has_data, "every entry must include NBT when client lacks minecraft:core: {reg_name}/{entry_id}");
                    let tag = rine_protocol::nbt::read::read_network(&mut r).unwrap().expect("nbt");
                    total_nbt_entries += 1;
                    if reg_name == "minecraft:worldgen/biome" && entry_id == "mypack:crystal_forest" {
                        assert_eq!(tag, custom_nbt);
                        saw_custom_biome = true;
                    }
                }
            }
            cfg::C_DISCONNECT => panic!("server must NOT kick client with empty select_known_packs"),
            cfg::C_FINISH => {
                cli.send(cfg::S_FINISH, |_| {}).await;
                break;
            }
            _ => {}
        }
    }
    assert!(total_nbt_entries > 50, "expected full NBT registry entries, got {total_nbt_entries}");
    assert!(saw_custom_biome, "expected custom datapack biome NBT entry");
    let np = recv_new_player(&new_rx, "NoCoreBot joined cleanly").await;
    assert_eq!(np.name, "NoCoreBot");
}
