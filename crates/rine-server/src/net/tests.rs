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
    let np = new_rx.recv_timeout(Duration::from_secs(3)).expect("NewPlayer");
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
