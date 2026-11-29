//! Network front-end. Each TCP connection is an async task that runs
//! handshake/status/login/configuration entirely off the game thread (including
//! RSA/AES-CFB8 encryption, Mojang session authentication, proxy forwarding,
//! compression, and optional config tasks). Once the client reaches play, a
//! `NewPlayer` is handed to the game loop with a raw inbound queue and an
//! outbound sender drained by a writer task.

pub mod auth;
pub mod proxy;
pub mod query;
pub mod rcon;
pub mod status;

use crate::config::{Config, ProxyMode};
use auth::{AuthError, GameProfile, MojangClient};
use bytes::{Bytes, BytesMut};
use rine_protocol::crypt::{self, AesCfb8Dec, AesCfb8Enc, ServerKeyPair};
use rine_protocol::frame::{encode_frame, packet};
use rine_protocol::ids::{config as cfg, handshake, login, play, status as st_id};
use rine_protocol::text::Text;
use rine_protocol::{FrameDecoder, ProtoError, Reader, Writer, PROTOCOL_VERSION, VERSION_NAME};
use status::{ListedPlayer, PlayerSnapshot, ServerIcon};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const STATUS_TIMEOUT: Duration = Duration::from_secs(15);
/// Vanilla `ServerLoginPacketListenerImpl.MAX_TICKS_BEFORE_LOGIN = 600` (30 s).
const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);
/// Vanilla `ServerCommonPacketListenerImpl.LATENCY_CHECK_INTERVAL = 15000` (15 s).
const CONFIG_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
const LOGIN_CHECK_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct ClientInfo {
    pub locale: String,
    pub view_distance: i8,
    pub chat_mode: i32,
    pub chat_colors: bool,
    pub skin_parts: u8,
    pub main_hand: i32,
    pub text_filtering: bool,
    pub allows_listing: bool,
    pub particle_status: i32,
    pub brand: String,
}

impl Default for ClientInfo {
    fn default() -> Self {
        Self {
            locale: "en_us".into(),
            view_distance: 10,
            chat_mode: 0,
            chat_colors: true,
            skin_parts: 0x7f,
            main_hand: 1,
            text_filtering: false,
            allows_listing: true,
            particle_status: 0,
            brand: String::new(),
        }
    }
}

pub enum Out {
    /// Already-framed packets to write in order.
    Batch(Vec<Bytes>),
    /// Flush pending data and close the socket.
    Close,
}

pub struct NewPlayer {
    pub name: String,
    pub uuid: Uuid,
    pub properties: Vec<(String, String, Option<String>)>,
    pub info: ClientInfo,
    pub addr: SocketAddr,
    /// Decoded play payloads (`id + body`). Disconnected when the socket dies.
    pub inbound: crossbeam_channel::Receiver<BytesMut>,
    pub outbound: mpsc::UnboundedSender<Out>,
    /// Cleared by the reader task when the socket closes.
    pub alive: Arc<std::sync::atomic::AtomicBool>,
    /// Bytes queued in `outbound` and not yet written; the writer decrements it.
    pub backlog: Arc<AtomicUsize>,
    /// Preloaded disk save fetched off-tick before handing the connection to the game loop.
    pub saved: Option<crate::playerdata::PlayerData>,
}

pub struct Shared {
    pub config: Config,
    pub online: AtomicUsize,
    pub new_players: crossbeam_channel::Sender<NewPlayer>,
    /// Wakes the game loop when inbound play packets are queued, so they are
    /// handled between ticks instead of at the next tick start. Capacity 1:
    /// one pending wake is enough, the loop drains every queue on each wake.
    pub wake: crossbeam_channel::Sender<()>,
    /// Precomputed configuration frames (registry data + tags), encoded once.
    pub config_frames: Vec<Bytes>,
}

/// Login-phase admission check sent from the network task to the game loop
/// (`ServerLoginPacketListenerImpl.verifyLoginAndFinishConnectionSetup`).
pub struct LoginCheck {
    pub name: String,
    pub uuid: Uuid,
    pub ip: IpAddr,
    pub reply: oneshot::Sender<LoginDecision>,
}

pub enum LoginDecision {
    Allow,
    Deny(Text),
}

/// Async profile lookup reply returned to the game loop (for `/fetchprofile`).
pub struct ProfileReply {
    pub target_slot: Option<usize>,
    pub query: ProfileQuery,
    pub result: Option<GameProfile>,
}

#[derive(Debug, Clone)]
pub enum ProfileQuery {
    Name(String),
    Uuid(Uuid),
}

#[derive(Clone)]
struct ResourcePackConfig {
    id: Uuid,
    url: String,
    hash: String,
    required: bool,
    prompt: Option<Text>,
}

impl ResourcePackConfig {
    fn from_config(cfg: &Config) -> Option<Self> {
        if cfg.resource_pack.is_empty() {
            return None;
        }
        let id = if cfg.resource_pack_id.is_empty() {
            // Vanilla `DedicatedServerProperties.getServerPackInfo`: UUID.nameUUIDFromBytes(url)
            uuid_from_bytes_md5(cfg.resource_pack.as_bytes())
        } else {
            match Uuid::parse_str(&cfg.resource_pack_id) {
                Ok(u) => u,
                Err(_) => {
                    tracing::warn!("invalid resource_pack_id '{}'; ignoring resource pack", cfg.resource_pack_id);
                    return None;
                }
            }
        };
        let hash = if cfg.resource_pack_sha1.len() <= 40 {
            cfg.resource_pack_sha1.clone()
        } else {
            tracing::warn!("resource_pack_sha1 longer than 40 chars; ignoring hash");
            String::new()
        };
        let prompt = if cfg.resource_pack_prompt.is_empty() {
            None
        } else {
            Some(Text::plain(cfg.resource_pack_prompt.clone()))
        };
        Some(Self {
            id,
            url: cfg.resource_pack.clone(),
            hash,
            required: cfg.require_resource_pack,
            prompt,
        })
    }
}

/// Network-side shared services (crypto keypair, Mojang client, icon, snapshot,
/// login gate, RCON/Query wiring). Owned by the async network runtime.
pub struct NetServices {
    keypair: ServerKeyPair,
    session_id: Uuid,
    mojang: Arc<MojangClient>,
    icon: Option<ServerIcon>,
    snapshot: Arc<PlayerSnapshot>,
    login_tx: crossbeam_channel::Sender<LoginCheck>,
    rcon_tx: crossbeam_channel::Sender<rcon::RconCommand>,
    resource_pack: Option<ResourcePackConfig>,
    config_finish_frame: Bytes,
}

/// Game-thread end of network services (passed to `Game::attach_net`).
pub struct NetHandles {
    login_rx: crossbeam_channel::Receiver<LoginCheck>,
    rcon_rx: crossbeam_channel::Receiver<rcon::RconCommand>,
    snapshot: Arc<PlayerSnapshot>,
    server_data_frame: Bytes,
    mojang: Arc<MojangClient>,
    profile_tx: crossbeam_channel::Sender<ProfileReply>,
    profile_rx: crossbeam_channel::Receiver<ProfileReply>,
    net_rt: Option<tokio::runtime::Handle>,
    wake: crossbeam_channel::Sender<()>,
}

impl NetServices {
    pub fn new(cfg: &Config, wake: crossbeam_channel::Sender<()>) -> anyhow::Result<(Arc<Self>, NetHandles)> {
        let keypair = ServerKeyPair::generate()?;
        let mojang = Arc::new(MojangClient::new(
            cfg.session_server_url.clone(),
            cfg.profile_api_url.clone(),
            cfg.session_profile_url.clone(),
        ));
        let icon = ServerIcon::load(&cfg.world_dir);
        let server_data_frame = encode_frame(
            &status::build_server_data_packet(&cfg.motd, icon.as_ref()),
            cfg.compression_threshold,
        )
        .0;
        let snapshot = Arc::new(PlayerSnapshot::default());
        let (login_tx, login_rx) = crossbeam_channel::unbounded();
        let (rcon_tx, rcon_rx) = crossbeam_channel::unbounded();
        let (profile_tx, profile_rx) = crossbeam_channel::unbounded();
        let resource_pack = ResourcePackConfig::from_config(cfg);
        let config_finish_frame = encode_frame(&packet(cfg::C_FINISH, |_| {}), cfg.compression_threshold).0;

        let svc = Arc::new(Self {
            keypair,
            session_id: Uuid::new_v4(),
            mojang: mojang.clone(),
            icon,
            snapshot: snapshot.clone(),
            login_tx,
            rcon_tx,
            resource_pack,
            config_finish_frame,
        });
        let handles = NetHandles {
            login_rx,
            rcon_rx,
            snapshot,
            server_data_frame,
            mojang,
            profile_tx,
            profile_rx,
            net_rt: None,
            wake,
        };
        Ok((svc, handles))
    }

    pub fn spawn_auxiliary(&self, rt: &tokio::runtime::Runtime, cfg: &Config, wake: crossbeam_channel::Sender<()>) {
        if cfg.enable_rcon {
            let bind = format!("{}:{}", cfg.bind_host(), cfg.rcon_port);
            let pass = cfg.rcon_password.clone();
            let tx = self.rcon_tx.clone();
            rt.spawn(async move {
                if let Err(e) = rcon::listen(bind, pass, tx, wake).await {
                    tracing::error!("RCON listener failed: {e}");
                }
            });
        }
        if cfg.enable_query {
            let qcfg = query::QueryConfig {
                bind: format!("{}:{}", cfg.bind_host(), cfg.query_port),
                motd: cfg.motd.clone(),
                world_name: cfg.world_dir.clone(),
                max_players: cfg.max_players,
                server_port: cfg.bind_port(),
                host_ip: cfg.bind_host().to_string(),
            };
            let snap = self.snapshot.clone();
            rt.spawn(async move {
                if let Err(e) = query::listen(qcfg, snap).await {
                    tracing::error!("Query listener failed: {e}");
                }
            });
        }
    }
}

impl NetHandles {
    pub fn set_runtime(&mut self, handle: tokio::runtime::Handle) {
        self.net_rt = Some(handle);
    }

    #[inline]
    pub fn try_recv_login(&self) -> Option<LoginCheck> {
        self.login_rx.try_recv().ok()
    }

    #[inline]
    pub fn try_recv_rcon(&self) -> Option<rcon::RconCommand> {
        self.rcon_rx.try_recv().ok()
    }

    #[inline]
    pub fn try_recv_profile(&self) -> Option<ProfileReply> {
        self.profile_rx.try_recv().ok()
    }

    #[inline]
    pub fn server_data_frame(&self) -> &Bytes {
        &self.server_data_frame
    }

    pub fn update_snapshot(&self, players: Vec<ListedPlayer>) {
        self.snapshot.replace(players);
    }

    /// Spawns an asynchronous Mojang profile lookup off-tick (used by `/fetchprofile`).
    pub fn lookup_profile(&self, target_slot: Option<usize>, query: ProfileQuery) -> bool {
        let Some(rt) = &self.net_rt else {
            return false;
        };
        let mojang = self.mojang.clone();
        let tx = self.profile_tx.clone();
        let wake = self.wake.clone();
        rt.spawn(async move {
            let result = match &query {
                ProfileQuery::Name(name) => mojang.lookup_by_name(name).await,
                ProfileQuery::Uuid(uuid) => mojang.lookup_by_uuid(*uuid).await,
            };
            let _ = tx.send(ProfileReply { target_slot, query, result });
            let _ = wake.try_send(());
        });
        true
    }
}

fn uuid_from_bytes_md5(input: &[u8]) -> Uuid {
    use md5::{Digest, Md5};
    let mut h: [u8; 16] = Md5::digest(input).into();
    h[6] = (h[6] & 0x0f) | 0x30;
    h[8] = (h[8] & 0x3f) | 0x80;
    Uuid::from_bytes(h)
}

/// Java's `UUID.nameUUIDFromBytes("OfflinePlayer:" + name)`.
pub fn offline_uuid(name: &str) -> Uuid {
    uuid_from_bytes_md5(format!("OfflinePlayer:{name}").as_bytes())
}

/// Vanilla `StringUtil.isValidPlayerName`: 1..=16 ASCII printable non-space chars.
fn is_valid_player_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 16
        && name.chars().all(|c| {
            let cp = c as u32;
            cp > 32 && cp < 127
        })
}

/// Precomputes `registry_data` + `update_tags` configuration frames once at startup.
/// (`finish_configuration` is sent separately after optional code-of-conduct / resource-pack tasks.)
pub fn build_config_frames(threshold: i32) -> Vec<Bytes> {
    let data = rine_data::get();
    let mut blob = BytesMut::with_capacity(64 * 1024);
    for reg in &data.registries.synced {
        let p = packet(cfg::C_REGISTRY_DATA, |b| {
            b.w_str(&reg.name);
            b.w_varint(reg.entries.len() as i32);
            for e in &reg.entries {
                b.w_str(e);
                b.w_bool(false); // data comes from the client's built-in core pack
            }
        });
        blob.extend_from_slice(&encode_frame(&p, threshold).0);
    }
    let tags = data.registries.tags_payload();
    let p = packet(cfg::C_UPDATE_TAGS, |b| b.w_slice(&tags));
    blob.extend_from_slice(&encode_frame(&p, threshold).0);
    vec![blob.freeze()]
}

fn build_config_start_blob(th: i32, bug_report_link: &str) -> Bytes {
    let mut blob = BytesMut::with_capacity(256);
    let p1 = packet(cfg::C_CUSTOM_PAYLOAD, |b| {
        b.w_str("minecraft:brand");
        b.w_str("Rine");
    });
    blob.extend_from_slice(&encode_frame(&p1, th).0);
    if !bug_report_link.is_empty() {
        let links = packet(cfg::C_SERVER_LINKS, |b| {
            b.w_varint(1);
            b.w_bool(true); // Either::Left(KnownLinkType)
            b.w_varint(0); // BUG_REPORT
            b.w_str(bug_report_link);
        });
        blob.extend_from_slice(&encode_frame(&links, th).0);
    }
    let p2 = packet(cfg::C_UPDATE_ENABLED_FEATURES, |b| {
        b.w_varint(1);
        b.w_str("minecraft:vanilla");
    });
    let p3 = packet(cfg::C_SELECT_KNOWN_PACKS, |b| {
        b.w_varint(1);
        b.w_str("minecraft");
        b.w_str("core");
        b.w_str(VERSION_NAME);
    });
    blob.extend_from_slice(&encode_frame(&p2, th).0);
    blob.extend_from_slice(&encode_frame(&p3, th).0);
    blob.freeze()
}

pub async fn listen(shared: Arc<Shared>, services: Arc<NetServices>) -> anyhow::Result<()> {
    let listener = TcpListener::bind(&shared.config.bind).await?;
    tracing::info!(
        "listening on {} (online_mode={}, proxy={:?})",
        shared.config.bind,
        shared.config.online_mode,
        shared.config.proxy_mode
    );
    loop {
        let (sock, addr) = listener.accept().await?;
        let _ = sock.set_nodelay(true);
        let shared = shared.clone();
        let services = services.clone();
        tokio::spawn(async move {
            if let Err(e) = services.handle(sock, addr, shared).await {
                tracing::debug!("{addr}: {e}");
            }
        });
    }
}

struct Conn {
    rd: OwnedReadHalf,
    wr: OwnedWriteHalf,
    dec: FrameDecoder,
    enc: Option<AesCfb8Enc>,
    dec_cipher: Option<AesCfb8Dec>,
    threshold: i32,
    buf: Vec<u8>,
    wr_buf: Vec<u8>,
}

impl Conn {
    fn new(sock: TcpStream) -> Self {
        let (rd, wr) = sock.into_split();
        Self {
            rd,
            wr,
            dec: FrameDecoder::default(),
            enc: None,
            dec_cipher: None,
            threshold: -1,
            buf: vec![0u8; 8192],
            wr_buf: Vec::new(),
        }
    }

    fn enable_encryption(&mut self, key: &[u8; crypt::SECRET_KEY_LEN]) {
        let mut dec = AesCfb8Dec::new(key);
        // Decrypt any pipelined bytes that were already read after ServerboundKeyPacket.
        self.dec.map_buffered(|b| dec.decrypt(b));
        self.enc = Some(AesCfb8Enc::new(key));
        self.dec_cipher = Some(dec);
    }

    #[inline]
    fn set_compression(&mut self, threshold: i32) {
        self.threshold = threshold;
        self.dec.set_compression(threshold);
    }

    #[inline]
    fn threshold(&self) -> i32 {
        self.threshold
    }

    async fn read_packet(&mut self) -> anyhow::Result<BytesMut> {
        loop {
            if let Some(p) = self.dec.next()? {
                return Ok(p);
            }
            let n = self.rd.read(&mut self.buf).await?;
            if n == 0 {
                anyhow::bail!("eof");
            }
            if let Some(c) = &mut self.dec_cipher {
                c.decrypt(&mut self.buf[..n]);
            }
            self.dec.feed(&self.buf[..n]);
        }
    }

    async fn read_packet_before(&mut self, deadline: tokio::time::Instant) -> Result<anyhow::Result<BytesMut>, ()> {
        match tokio::time::timeout_at(deadline, self.read_packet()).await {
            Ok(res) => Ok(res),
            Err(_) => Err(()),
        }
    }

    async fn write_raw(&mut self, data: &[u8]) -> anyhow::Result<()> {
        if let Some(c) = &mut self.enc {
            self.wr_buf.clear();
            self.wr_buf.extend_from_slice(data);
            c.encrypt(&mut self.wr_buf);
            self.wr.write_all(&self.wr_buf).await?;
        } else {
            self.wr.write_all(data).await?;
        }
        Ok(())
    }

    async fn send(&mut self, p: BytesMut) -> anyhow::Result<()> {
        let f = encode_frame(&p, self.threshold);
        self.write_raw(&f.0).await
    }

    async fn disconnect_login(&mut self, reason: &Text) {
        let _ = self.send(packet(login::C_DISCONNECT, |b| b.w_str(&reason.to_json()))).await;
        let _ = self.wr.shutdown().await;
    }

    async fn disconnect_config(&mut self, reason: &Text) {
        let _ = self.send(packet(cfg::C_DISCONNECT, |b| reason.write_network_nbt(b))).await;
        let _ = self.wr.shutdown().await;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfigStage {
    WaitingKnownPacks,
    WaitingCodeOfConduct,
    WaitingResourcePack,
    WaitingFinish,
}

impl NetServices {
async fn handle(&self, sock: TcpStream, addr: SocketAddr, shared: Arc<Shared>) -> anyhow::Result<()> {
    let mut c = Conn::new(sock);

    // ---- 1. Handshake
    let hs_deadline = tokio::time::Instant::now() + HANDSHAKE_TIMEOUT;
    let p = match c.read_packet_before(hs_deadline).await {
        Ok(res) => res?,
        Err(()) => return Ok(()),
    };
    let mut r = Reader::new(&p);
    if r.varint()? != handshake::INTENTION {
        anyhow::bail!("expected handshake");
    }
    let proto = r.varint()?;
    let raw_host = r.string(32767)?.to_string();
    let _port = r.u16()?;
    let intent = r.varint()?;
    match intent {
        1 => {
            if !shared.config.enable_status {
                return Ok(());
            }
            return self.handle_status(c, &shared).await;
        }
        2 => {}
        3 => {
            if !shared.config.accepts_transfers {
                c.disconnect_login(&Text::key("multiplayer.disconnect.transfers_disabled")).await;
                return Ok(());
            }
        }
        _ => anyhow::bail!("bad intent"),
    }
    if proto != PROTOCOL_VERSION {
        let key = if proto < 754 {
            "multiplayer.disconnect.outdated_client"
        } else {
            "multiplayer.disconnect.incompatible"
        };
        c.disconnect_login(&Text::tr(key, vec![Text::plain(VERSION_NAME)])).await;
        return Ok(());
    }

    let mut peer_ip = addr.ip();
    let bungee = if !shared.config.online_mode && shared.config.proxy_mode == ProxyMode::BungeeCord {
        match proxy::parse_bungeecord_hostname(&raw_host) {
            Ok(fwd) => {
                peer_ip = fwd.ip;
                Some(fwd)
            }
            Err(e) => {
                c.disconnect_login(&Text::plain(e.0)).await;
                return Ok(());
            }
        }
    } else {
        None
    };

    // ---- 2. Login (30-second vanilla login timeout)
    let login_deadline = tokio::time::Instant::now() + LOGIN_TIMEOUT;
    let profile = match self.run_login(&mut c, &mut peer_ip, bungee, &shared, login_deadline).await? {
        Some(prof) => prof,
        None => return Ok(()),
    };

    // ---- 3. Configuration (keep-alive every 15s, registries, optional CoC & resource pack)
    let info = match self.run_configuration(&mut c, &shared).await? {
        Some(info) => info,
        None => return Ok(()),
    };

    // ---- 4. Hand off to the game loop
    let (in_tx, in_rx) = crossbeam_channel::unbounded::<BytesMut>();
    let (out_tx, out_rx) = mpsc::unbounded_channel::<Out>();
    shared.online.fetch_add(1, Ordering::Relaxed);
    let Conn { mut rd, wr, mut dec, enc, mut dec_cipher, mut buf, .. } = c;
    let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let world_dir = shared.config.world_dir.clone();
    let uuid = profile.uuid;
    let saved = tokio::task::spawn_blocking(move || {
        crate::advancements::preload(&world_dir, uuid);
        crate::playerdata::read(&world_dir, uuid)
    })
    .await
    .ok()
    .flatten();
    let backlog = Arc::new(AtomicUsize::new(0));
    let eff_addr = SocketAddr::new(peer_ip, addr.port());
    let np = NewPlayer {
        name: profile.name,
        uuid,
        properties: profile.properties,
        info,
        addr: eff_addr,
        inbound: in_rx,
        outbound: out_tx.clone(),
        alive: alive.clone(),
        backlog: backlog.clone(),
        saved,
    };
    if shared.new_players.send(np).is_err() {
        shared.online.fetch_sub(1, Ordering::Relaxed);
        anyhow::bail!("game loop gone");
    }
    let _ = shared.wake.try_send(());
    let writer = tokio::spawn(writer_task(wr, enc, out_rx, backlog.clone()));

    // Reader loop: decrypt in-place, decode frames, enforce optional rate-limit, push to game thread.
    let rate_limit = shared.config.rate_limit;
    let threshold = shared.config.compression_threshold;
    let res: anyhow::Result<()> = async {
        let mut rate_window = Instant::now();
        let mut rate_count = 0u32;
        loop {
            let mut queued = false;
            while let Some(p) = dec.next()? {
                if rate_limit > 0 {
                    if rate_window.elapsed() >= Duration::from_secs(1) {
                        rate_window = Instant::now();
                        rate_count = 0;
                    }
                    rate_count += 1;
                    if rate_count > rate_limit {
                        let reason = Text::key("disconnect.exceeded_packet_rate");
                        let disc = encode_frame(&packet(play::C_DISCONNECT, |b| reason.write_network_nbt(b)), threshold).0;
                        let _ = out_tx.send(Out::Batch(vec![disc]));
                        let _ = out_tx.send(Out::Close);
                        return Ok(());
                    }
                }
                if in_tx.send(p).is_err() {
                    return Ok(());
                }
                queued = true;
            }
            if queued {
                let _ = shared.wake.try_send(());
            }
            let n = rd.read(&mut buf).await?;
            if n == 0 {
                return Ok(());
            }
            if let Some(c) = &mut dec_cipher {
                c.decrypt(&mut buf[..n]);
            }
            dec.feed(&buf[..n]);
        }
    }
    .await;
    drop(in_tx);
    alive.store(false, Ordering::Relaxed);
    shared.online.fetch_sub(1, Ordering::Relaxed);
    let _ = writer.await;
    res
}

async fn run_login(
    &self,
    c: &mut Conn,
    peer_ip: &mut IpAddr,
    bungee: Option<proxy::ForwardedBungee>,
    shared: &Shared,
    deadline: tokio::time::Instant,
) -> anyhow::Result<Option<GameProfile>> {
    let p = match c.read_packet_before(deadline).await {
        Ok(res) => res?,
        Err(()) => {
            c.disconnect_login(&Text::key("multiplayer.disconnect.slow_login")).await;
            return Ok(None);
        }
    };
    let mut r = Reader::new(&p);
    if r.varint()? != login::S_HELLO {
        anyhow::bail!("expected login hello");
    }
    let requested_name = r.string(16)?.to_string();
    let _requested_uuid = r.uuid()?;
    if !is_valid_player_name(&requested_name) {
        anyhow::bail!("bad name");
    }

    let profile = if shared.config.online_mode {
        // ---- Online mode: RSA-1024 key exchange -> AES-128/CFB8 -> Mojang hasJoined
        let challenge = crypt::random_challenge();
        let pk_der = self.keypair.public_key_der();
        c.send(packet(login::C_HELLO, |b| {
            b.w_str("");
            b.w_varint(pk_der.len() as i32);
            b.w_slice(pk_der);
            b.w_varint(challenge.len() as i32);
            b.w_slice(&challenge);
            b.w_bool(true);
        }))
        .await?;

        let key_pkt = match c.read_packet_before(deadline).await {
            Ok(res) => res?,
            Err(()) => {
                c.disconnect_login(&Text::key("multiplayer.disconnect.slow_login")).await;
                return Ok(None);
            }
        };
        let mut kr = Reader::new(&key_pkt);
        if kr.varint()? != login::S_KEY {
            anyhow::bail!("expected login key");
        }
        let enc_secret = kr.byte_array(512)?;
        let enc_challenge = kr.byte_array(512)?;

        let dec_challenge = self.keypair.decrypt_pkcs1(enc_challenge)?;
        if dec_challenge.len() != challenge.len() || !bool::from(dec_challenge.as_slice().ct_eq(&challenge)) {
            anyhow::bail!("challenge mismatch");
        }
        let shared_secret = self.keypair.decrypt_secret_key(enc_secret)?;
        let server_hash = crypt::mc_server_hash("", &shared_secret, pk_der);
        c.enable_encryption(&shared_secret);

        let check_ip = if shared.config.prevent_proxy_connections {
            Some(peer_ip.to_string())
        } else {
            None
        };
        let auth_res = tokio::time::timeout_at(
            deadline,
            self.mojang.has_joined(&requested_name, &server_hash, check_ip.as_deref()),
        )
        .await;
        match auth_res {
            Ok(Ok(prof)) => {
                tracing::info!("UUID of player {} is {}", prof.name, prof.uuid);
                prof
            }
            Ok(Err(AuthError::Unverified)) => {
                tracing::warn!("Username '{}' tried to join with an invalid session", requested_name);
                c.disconnect_login(&Text::key("multiplayer.disconnect.unverified_username")).await;
                return Ok(None);
            }
            Ok(Err(AuthError::Unavailable(e))) => {
                tracing::error!("Couldn't verify username '{}' because auth servers are unavailable: {e}", requested_name);
                c.disconnect_login(&Text::key("multiplayer.disconnect.authservers_down")).await;
                return Ok(None);
            }
            Err(_) => {
                c.disconnect_login(&Text::key("multiplayer.disconnect.slow_login")).await;
                return Ok(None);
            }
        }
    } else if shared.config.proxy_mode == ProxyMode::Velocity {
        // ---- Velocity modern forwarding (HMAC-SHA256)
        let tx_id: i32 = rand::random::<i32>() & 0x7fff_ffff;
        c.send(proxy::build_velocity_query(tx_id)).await?;
        let ans = match c.read_packet_before(deadline).await {
            Ok(res) => res?,
            Err(()) => {
                c.disconnect_login(&Text::key("multiplayer.disconnect.slow_login")).await;
                return Ok(None);
            }
        };
        let mut ar = Reader::new(&ans);
        if ar.varint()? != login::S_CUSTOM_QUERY_ANSWER {
            c.disconnect_login(&Text::plain("This server requires you to connect with Velocity.")).await;
            return Ok(None);
        }
        match proxy::parse_velocity_answer(shared.config.velocity_secret.as_bytes(), tx_id, ar.rest()) {
            Ok(fwd) => {
                *peer_ip = fwd.ip;
                tracing::info!("Velocity player {} ({}) from {}", fwd.profile.name, fwd.profile.uuid, fwd.ip);
                fwd.profile
            }
            Err(e) => {
                c.disconnect_login(&Text::plain(e.0)).await;
                return Ok(None);
            }
        }
    } else if let Some(bungee) = bungee {
        // ---- BungeeCord legacy forwarding
        GameProfile { uuid: bungee.uuid, name: requested_name, properties: bungee.properties }
    } else {
        // ---- Vanilla offline mode
        GameProfile { uuid: offline_uuid(&requested_name), name: requested_name, properties: Vec::new() }
    };

    // ---- Login-phase admission check (bans, whitelist, IP bans, server full, duplicate login)
    let (reply_tx, reply_rx) = oneshot::channel();
    if self
        .login_tx
        .send(LoginCheck { name: profile.name.clone(), uuid: profile.uuid, ip: *peer_ip, reply: reply_tx })
        .is_err()
    {
        anyhow::bail!("game loop gone");
    }
    let _ = shared.wake.try_send(());
    match tokio::time::timeout(LOGIN_CHECK_TIMEOUT, reply_rx).await {
        Ok(Ok(LoginDecision::Allow)) => {}
        Ok(Ok(LoginDecision::Deny(reason))) => {
            c.disconnect_login(&reason).await;
            return Ok(None);
        }
        _ => {
            c.disconnect_login(&Text::key("multiplayer.disconnect.slow_login")).await;
            return Ok(None);
        }
    }

    // ---- Compression (sent uncompressed, then enabled immediately)
    let th = shared.config.compression_threshold;
    if th >= 0 {
        c.send(packet(login::C_COMPRESSION, |b| b.w_varint(th))).await?;
        c.set_compression(th);
    }

    // ---- Login finished (with full GameProfile properties / skins + server session UUID)
    c.send(packet(login::C_FINISHED, |b| {
        b.w_uuid(profile.uuid);
        b.w_str(&profile.name);
        b.w_varint(profile.properties.len() as i32);
        for (pname, pval, psig) in &profile.properties {
            b.w_str(pname);
            b.w_str(pval);
            b.w_bool(psig.is_some());
            if let Some(sig) = psig {
                b.w_str(sig);
            }
        }
        b.w_uuid(self.session_id);
    }))
    .await?;

    // ---- Wait for Login Acknowledged
    loop {
        let p = match c.read_packet_before(deadline).await {
            Ok(res) => res?,
            Err(()) => {
                c.disconnect_login(&Text::key("multiplayer.disconnect.slow_login")).await;
                return Ok(None);
            }
        };
        let mut r = Reader::new(&p);
        match r.varint()? {
            login::S_ACKNOWLEDGED => break,
            login::S_CUSTOM_QUERY_ANSWER | login::S_COOKIE_RESPONSE => {
                c.disconnect_login(&Text::key("multiplayer.disconnect.unexpected_query_response")).await;
                return Ok(None);
            }
            id => anyhow::bail!("unexpected login packet {id}"),
        }
    }
    Ok(Some(profile))
}

async fn run_configuration(&self, c: &mut Conn, shared: &Shared) -> anyhow::Result<Option<ClientInfo>> {
    let start_blob = build_config_start_blob(c.threshold(), &shared.config.bug_report_link);
    c.write_raw(&start_blob).await?;

    let mut info = ClientInfo::default();
    let mut stage = ConfigStage::WaitingKnownPacks;
    let mut ka_interval = tokio::time::interval_at(
        tokio::time::Instant::now() + CONFIG_KEEPALIVE_INTERVAL,
        CONFIG_KEEPALIVE_INTERVAL,
    );
    ka_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut ka_pending: Option<i64> = None;
    let mut ka_seq: i64 = 1;

    loop {
        let pkt = tokio::select! {
            res = c.read_packet() => res?,
            _ = ka_interval.tick() => {
                if ka_pending.is_some() {
                    c.disconnect_config(&Text::key("disconnect.timeout")).await;
                    return Ok(None);
                }
                let id = ka_seq;
                ka_seq += 1;
                ka_pending = Some(id);
                c.send(packet(cfg::C_KEEP_ALIVE, |b| b.w_i64(id))).await?;
                continue;
            }
        };
        let mut r = Reader::new(&pkt);
        match r.varint()? {
            cfg::S_CLIENT_INFORMATION => {
                info.locale = r.string(16)?.to_string();
                info.view_distance = r.i8()?;
                info.chat_mode = r.varint()?;
                info.chat_colors = r.bool()?;
                info.skin_parts = r.u8()?;
                info.main_hand = r.varint()?;
                info.text_filtering = r.bool()?;
                info.allows_listing = r.bool()?;
                info.particle_status = r.varint()?;
            }
            cfg::S_CUSTOM_PAYLOAD => {
                if let Ok(ch) = r.string(32767) {
                    if ch == "minecraft:brand" {
                        if let Ok(brand) = r.string(256) {
                            info.brand = brand.to_string();
                        }
                    }
                }
            }
            cfg::S_KEEP_ALIVE => {
                let id = r.i64()?;
                if ka_pending == Some(id) {
                    ka_pending = None;
                } else {
                    c.disconnect_config(&Text::key("disconnect.timeout")).await;
                    return Ok(None);
                }
            }
            cfg::S_SELECT_KNOWN_PACKS => {
                if stage != ConfigStage::WaitingKnownPacks {
                    continue;
                }
                let n = r.varint()?;
                if !(0..=64).contains(&n) {
                    anyhow::bail!("bad known packs count");
                }
                let mut has_core = false;
                for _ in 0..n {
                    let ns = r.string(32767)?;
                    let id = r.string(32767)?;
                    let ver = r.string(32767)?;
                    if ns == "minecraft" && id == "core" && ver == VERSION_NAME {
                        has_core = true;
                    }
                }
                if !has_core {
                    c.disconnect_config(&Text::plain("Клиент не знает ванильный пакет данных 26.3").color("red"))
                        .await;
                    return Ok(None);
                }
                // Send registries + tags
                for f in &shared.config_frames {
                    c.write_raw(f).await?;
                }
                stage = self.advance_config_stage(c, shared, ConfigStage::WaitingKnownPacks).await?;
            }
            cfg::S_ACCEPT_CODE_OF_CONDUCT => {
                if stage == ConfigStage::WaitingCodeOfConduct {
                    stage = self.advance_config_stage(c, shared, ConfigStage::WaitingCodeOfConduct).await?;
                }
            }
            cfg::S_RESOURCE_PACK => {
                let id = r.uuid()?;
                let action = r.varint()?;
                // Action::DECLINED == 1
                if action == 1 && shared.config.require_resource_pack {
                    c.disconnect_config(&Text::key("multiplayer.requiredTexturePrompt.disconnect"))
                        .await;
                    return Ok(None);
                }
                // Terminal actions: anything except ACCEPTED (3) and DOWNLOADED (4)
                let is_terminal = action != 3 && action != 4;
                if stage == ConfigStage::WaitingResourcePack
                    && is_terminal
                    && self.resource_pack.as_ref().is_some_and(|rp| rp.id == id)
                {
                    stage = self.advance_config_stage(c, shared, ConfigStage::WaitingResourcePack).await?;
                }
            }
            cfg::S_FINISH => {
                if stage == ConfigStage::WaitingFinish {
                    break;
                }
            }
            cfg::S_PONG => {}
            id => tracing::debug!("ignoring config packet {id}"),
        }
    }
    Ok(Some(info))
}

async fn advance_config_stage(
    &self,
    c: &mut Conn,
    shared: &Shared,
    just_finished: ConfigStage,
) -> anyhow::Result<ConfigStage> {
    if just_finished == ConfigStage::WaitingKnownPacks && !shared.config.code_of_conduct.is_empty() {
        let text = shared.config.code_of_conduct.clone();
        c.send(packet(cfg::C_CODE_OF_CONDUCT, |b| b.w_str(&text))).await?;
        return Ok(ConfigStage::WaitingCodeOfConduct);
    }
    if matches!(just_finished, ConfigStage::WaitingKnownPacks | ConfigStage::WaitingCodeOfConduct) {
        if let Some(rp) = &self.resource_pack {
            c.send(packet(cfg::C_RESOURCE_PACK_PUSH, |b| {
                b.w_uuid(rp.id);
                b.w_str(&rp.url);
                b.w_str(&rp.hash);
                b.w_bool(rp.required);
                b.w_bool(rp.prompt.is_some());
                if let Some(prompt) = &rp.prompt {
                    prompt.write_network_nbt(b);
                }
            }))
            .await?;
            return Ok(ConfigStage::WaitingResourcePack);
        }
    }
    c.write_raw(&self.config_finish_frame).await?;
    Ok(ConfigStage::WaitingFinish)
}

async fn handle_status(&self, mut c: Conn, shared: &Shared) -> anyhow::Result<()> {
    let mut requested = false;
    loop {
        let deadline = tokio::time::Instant::now() + STATUS_TIMEOUT;
        let p = match c.read_packet_before(deadline).await {
            Ok(Ok(p)) => p,
            _ => return Ok(()),
        };
        let mut r = Reader::new(&p);
        match r.varint()? {
            st_id::S_STATUS_REQUEST => {
                if requested {
                    return Ok(());
                }
                requested = true;
                let json = status::build_status_json(
                    &shared.config.motd,
                    shared.config.max_players,
                    shared.online.load(Ordering::Relaxed),
                    shared.config.hide_online_players,
                    &self.snapshot,
                    self.icon.as_ref(),
                );
                c.send(packet(st_id::C_STATUS_RESPONSE, |b| b.w_str(&json))).await?;
            }
            st_id::S_PING => {
                let t = r.i64()?;
                c.send(packet(st_id::C_PONG, |b| b.w_i64(t))).await?;
                return Ok(());
            }
            _ => return Err(ProtoError::Invalid("status packet").into()),
        }
    }
}
}

async fn writer_task(
    mut wr: OwnedWriteHalf,
    mut cipher: Option<AesCfb8Enc>,
    mut rx: mpsc::UnboundedReceiver<Out>,
    backlog: Arc<AtomicUsize>,
) {
    let mut scratch = BytesMut::with_capacity(32 * 1024);
    let push = |o: Out, scratch: &mut BytesMut| match o {
        Out::Batch(v) => {
            for f in v {
                scratch.extend_from_slice(&f);
            }
            false
        }
        Out::Close => true,
    };
    while let Some(first) = rx.recv().await {
        let mut pending = Some(first);
        // Zero-copy fast path for single unencrypted frame when no second batch is queued.
        if cipher.is_none() {
            if let Some(Out::Batch(v)) = &pending {
                if v.len() == 1 {
                    if let Ok(second) = rx.try_recv() {
                        let mut close = false;
                        if let Some(first) = pending.take() {
                            close |= push(first, &mut scratch);
                        }
                        close |= push(second, &mut scratch);
                        while scratch.len() <= (1 << 20) {
                            match rx.try_recv() {
                                Ok(o) => close |= push(o, &mut scratch),
                                Err(_) => break,
                            }
                        }
                        if !scratch.is_empty() {
                            let n = scratch.len();
                            if wr.write_all(&scratch).await.is_err() {
                                return;
                            }
                            let _ = backlog.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |b| Some(b.saturating_sub(n)));
                            if scratch.capacity() > 128 * 1024 {
                                scratch = BytesMut::with_capacity(32 * 1024);
                            } else {
                                scratch.clear();
                            }
                        }
                        if close {
                            let _ = wr.shutdown().await;
                            return;
                        }
                        continue;
                    } else if let Some(Out::Batch(v)) = pending.take() {
                        let n = v[0].len();
                        if wr.write_all(&v[0]).await.is_err() {
                            return;
                        }
                        let _ = backlog.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |b| Some(b.saturating_sub(n)));
                        continue;
                    }
                }
            }
        }
        let mut close = pending.take().is_some_and(|f| push(f, &mut scratch));
        // Coalesce everything already queued into one encrypted write.
        while scratch.len() <= (1 << 20) {
            match rx.try_recv() {
                Ok(o) => close |= push(o, &mut scratch),
                Err(_) => break,
            }
        }
        if !scratch.is_empty() {
            let n = scratch.len();
            if let Some(enc) = &mut cipher {
                enc.encrypt(&mut scratch);
            }
            if wr.write_all(&scratch).await.is_err() {
                return;
            }
            let _ = backlog.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| Some(v.saturating_sub(n)));
            if scratch.capacity() > 128 * 1024 {
                scratch = BytesMut::with_capacity(32 * 1024);
            } else {
                scratch.clear();
            }
        }
        if close {
            let _ = wr.shutdown().await;
            return;
        }
    }
}



#[cfg(test)]
mod tests;
