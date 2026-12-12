//! Network front-end. Each TCP connection is an async task that runs
//! handshake/status/login/configuration entirely off the game thread (including
//! RSA/AES-CFB8 encryption, Mojang session authentication, proxy forwarding,
//! compression, and optional config tasks). Once the client reaches play, a
//! `NewPlayer` is handed to the game loop with a raw inbound queue and an
//! outbound sender drained by a writer task.

pub mod auth;
pub mod legacy;
pub mod packets;
pub mod play_session;
pub mod proxy;
pub mod query;
pub mod rcon;
pub mod services;
pub mod session;
pub mod status;
pub mod usercache;
pub mod watchdog;

pub use play_session::PlaySession;
pub use session::{
    format_log_addr, format_log_ip, KeepAliveAction, KeepAliveTimer, ResourcePackAction,
    SessionOptions,
};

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
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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
    /// Vanilla `CommonListenerCookie.transferred()` (`handshake` intent == 3).
    pub transferred: bool,
    /// Initial latency measured during configuration (`CommonListenerCookie.latency()`).
    pub latency_ms: i32,
    /// Cookies fetched during login / configuration phases.
    pub cookies: Vec<(String, Option<Vec<u8>>)>,
    /// Plugin messaging channels registered by the client via `minecraft:register`.
    pub channels: Vec<String>,
    /// Custom plugin payloads received during configuration.
    pub config_payloads: Vec<(String, Vec<u8>)>,
    /// Configuration `C_PING` IDs acknowledged by `S_PONG`.
    pub acked_pings: Vec<i32>,
    /// Answers received for arbitrary login `C_CUSTOM_QUERY` requests.
    pub login_query_answers: Vec<(i32, Option<Vec<u8>>)>,
    /// Dialog / custom click actions received during configuration (`cfg/S custom_click_action`).
    pub config_click_actions: Vec<(String, Option<rine_protocol::nbt::Tag>)>,
    /// `true` when this connection re-entered Play via `S_CONFIGURATION_ACKNOWLEDGED`
    /// reconfiguration (suppresses fake `"joined the game"` broadcasts).
    pub reconfiguring: bool,
    /// Shared flag set by `writer_task` as soon as `C_START_CONFIGURATION` is queued to the socket.
    pub reconfig_flag: Arc<AtomicBool>,
    /// Shared flag set by `net::handle` right before clearing `alive` when transitioning
    /// from Play to Configuration via `S_CONFIGURATION_ACKNOWLEDGED` (suppresses fake `"left the game"`).
    pub reconfig_active: Arc<AtomicBool>,
}

impl ClientInfo {
    #[inline]
    pub fn is_reconfiguring(&self) -> bool {
        self.reconfig_flag.load(Ordering::Acquire) || self.reconfig_active.load(Ordering::Acquire)
    }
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
            transferred: false,
            latency_ms: 0,
            cookies: Vec::new(),
            channels: Vec::new(),
            config_payloads: Vec::new(),
            acked_pings: Vec::new(),
            login_query_answers: Vec::new(),
            config_click_actions: Vec::new(),
            reconfiguring: false,
            reconfig_flag: Arc::new(AtomicBool::new(false)),
            reconfig_active: Arc::new(AtomicBool::new(false)),
        }
    }
}

/// Maximum unread play packets buffered per client between reader and game thread.
pub const INBOUND_CHANNEL_CAP: usize = 2048;
/// Maximum queued outbound bytes per slow client before disconnecting (`Out` backlog cap).
pub const MAX_OUTBOUND_BACKLOG: usize = 16 * 1024 * 1024;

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
    rpc_tx: crossbeam_channel::Sender<services::jsonrpc::RpcRequest>,
    notifications: Arc<parking_lot::Mutex<services::notifications::NotificationManager>>,
    has_notifications: Arc<AtomicBool>,
    resource_packs: Vec<session::ResourcePackSpec>,
    code_of_conduct: session::CodeOfConductStore,
    server_links: Vec<crate::out::ServerLink>,
    custom_report_details: Vec<(String, String)>,
    config_finish_frame: Bytes,
    full_config_frames: Arc<std::sync::OnceLock<Vec<Bytes>>>,
    world_dir: String,
    compression_threshold: i32,
    pending_logins: Arc<session::PendingLogins>,
    conn_throttler: session::ConnectionThrottler,
    session_opts: parking_lot::RwLock<SessionOptions>,
}

/// Game-thread end of network services (passed to `Game::attach_net`).
pub struct NetHandles {
    login_rx: crossbeam_channel::Receiver<LoginCheck>,
    rcon_rx: crossbeam_channel::Receiver<rcon::RconCommand>,
    rpc_rx: crossbeam_channel::Receiver<services::jsonrpc::RpcRequest>,
    notifications: Arc<parking_lot::Mutex<services::notifications::NotificationManager>>,
    has_notifications: Arc<AtomicBool>,
    text_filter: Option<Arc<services::text_filter::ServerTextFilter>>,
    async_text_filter: Option<services::text_filter::AsyncTextFilterHandle>,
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
        let (rpc_tx, rpc_rx) = crossbeam_channel::unbounded();
        let (profile_tx, profile_rx) = crossbeam_channel::unbounded();
        let notifications = Arc::new(parking_lot::Mutex::new(
            services::notifications::NotificationManager::new(),
        ));
        let has_notifications = Arc::new(AtomicBool::new(false));
        let text_filter = services::text_filter::ServerTextFilter::from_config(cfg);
        let resource_packs = session::ResourcePackSpec::queue_from_config(cfg);
        let code_of_conduct = session::CodeOfConductStore::load(cfg);
        let server_links = session::build_server_links(cfg);
        let custom_report_details = cfg.custom_report_details.clone();
        let config_finish_frame = encode_frame(&packet(cfg::C_FINISH, |_| {}), cfg.compression_threshold).0;

        let svc = Arc::new(Self {
            keypair,
            session_id: Uuid::new_v4(),
            mojang: mojang.clone(),
            icon,
            snapshot: snapshot.clone(),
            login_tx,
            rcon_tx,
            rpc_tx,
            notifications: notifications.clone(),
            has_notifications: has_notifications.clone(),
            resource_packs,
            code_of_conduct,
            server_links,
            custom_report_details,
            config_finish_frame,
            full_config_frames: Arc::new(std::sync::OnceLock::new()),
            world_dir: cfg.world_dir.clone(),
            compression_threshold: cfg.compression_threshold,
            pending_logins: session::PendingLogins::new(),
            conn_throttler: session::ConnectionThrottler::server_default(),
            session_opts: parking_lot::RwLock::new(SessionOptions::default()),
        });
        let handles = NetHandles {
            login_rx,
            rcon_rx,
            rpc_rx,
            notifications,
            has_notifications,
            text_filter,
            async_text_filter: None,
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

    /// Updates optional login/configuration session hooks (cookies, custom payloads,
    /// pings, resource pack pops, config-phase transfer).
    pub fn set_session_options(&self, opts: SessionOptions) {
        *self.session_opts.write() = opts;
    }

    #[inline]
    pub fn allow_connection(&self, ip: IpAddr, now: Instant) -> bool {
        self.conn_throttler.allow(ip, now)
    }

    pub fn spawn_auxiliary(
        &self,
        rt: &tokio::runtime::Runtime,
        cfg: &Config,
        wake: crossbeam_channel::Sender<()>,
        running: Arc<AtomicBool>,
    ) {
        if cfg.enable_rcon {
            let bind = format!("{}:{}", cfg.bind_host(), cfg.rcon_port);
            let pass = cfg.rcon_password.clone();
            let tx = self.rcon_tx.clone();
            let wake_rcon = wake.clone();
            let run = running.clone();
            rt.spawn(async move {
                if let Err(e) = rcon::listen(bind, pass, tx, wake_rcon, run).await {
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
                hide_online_players: cfg.hide_online_players,
            };
            let snap = self.snapshot.clone();
            let run = running.clone();
            rt.spawn(async move {
                if let Err(e) = query::listen(qcfg, snap, run).await {
                    tracing::error!("Query listener failed: {e}");
                }
            });
        }
        if cfg.online_mode {
            rt.spawn(async move {
                let _ = services::chat_crypto::fetch_mojang_profile_public_keys(
                    services::chat_crypto::MOJANG_PUBLIC_KEYS_URL,
                )
                .await;
            });
        }
        if cfg.management_server_enabled {
            let host = cfg.management_server_host.clone();
            let port = cfg.management_server_port;
            let sec = services::jsonrpc::SecurityConfig::new_with_tls_password(
                cfg.management_server_secret.clone(),
                &cfg.management_server_allowed_origins,
                cfg.management_server_tls_enabled,
                cfg.management_server_tls_keystore.clone(),
                cfg.management_server_tls_keystore_password.clone(),
            );
            let rpc_tx = self.rpc_tx.clone();
            let notifs = self.notifications.clone();
            let has_notifs = self.has_notifications.clone();
            let wake_rpc = wake.clone();
            let run = running.clone();
            rt.spawn(async move {
                match services::jsonrpc::ManagementServer::start(&host, port, sec, rpc_tx, wake_rpc, run).await {
                    Ok(srv) => {
                        notifs.lock().register_service(srv.notification_service());
                        has_notifs.store(true, Ordering::Release);
                    }
                    Err(e) => tracing::error!("JSON-RPC management server failed: {e}"),
                }
            });
        }
    }
}

impl NetHandles {
    pub fn set_runtime(&mut self, handle: tokio::runtime::Handle) {
        if let Some(ref tf) = self.text_filter {
            if self.async_text_filter.is_none() {
                self.async_text_filter = Some(tf.spawn_worker(&handle, self.wake.clone()));
            }
        }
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
    pub fn try_recv_rpc(&self) -> Option<services::jsonrpc::RpcRequest> {
        self.rpc_rx.try_recv().ok()
    }

    #[inline]
    pub fn try_recv_profile(&self) -> Option<ProfileReply> {
        self.profile_rx.try_recv().ok()
    }

    #[inline]
    pub fn text_filter(&self) -> Option<&services::text_filter::ServerTextFilter> {
        self.text_filter.as_deref()
    }

    #[inline]
    pub fn async_text_filter(&self) -> Option<&services::text_filter::AsyncTextFilterHandle> {
        self.async_text_filter.as_ref()
    }

    #[inline]
    pub fn has_notification_services(&self) -> bool {
        self.has_notifications.load(Ordering::Acquire)
    }

    pub fn emit_notification(&self, event: services::notifications::ServerNotification) {
        if self.has_notification_services() {
            self.notifications.lock().emit(event);
        }
    }

    pub fn register_notification_service(&self, svc: Arc<dyn services::notifications::NotificationService>) {
        self.notifications.lock().register_service(svc);
        self.has_notifications.store(true, Ordering::Release);
    }

    pub fn notify_player_joined(&self, id: Uuid, name: impl Into<String>) {
        if self.has_notification_services() {
            self.emit_notification(services::notifications::ServerNotification::PlayerJoined(
                services::notifications::PlayerRef { id, name: name.into() },
            ));
        }
    }

    pub fn notify_player_left(&self, id: Uuid, name: impl Into<String>) {
        if self.has_notification_services() {
            self.emit_notification(services::notifications::ServerNotification::PlayerLeft(
                services::notifications::PlayerRef { id, name: name.into() },
            ));
        }
    }

    pub fn notify_server_started(&self) {
        self.emit_notification(services::notifications::ServerNotification::ServerStarted);
    }

    pub fn notify_server_shutting_down(&self) {
        self.emit_notification(services::notifications::ServerNotification::ServerShuttingDown);
    }

    pub fn notify_server_save_started(&self) {
        self.emit_notification(services::notifications::ServerNotification::ServerSaveStarted);
    }

    pub fn notify_server_save_completed(&self) {
        self.emit_notification(services::notifications::ServerNotification::ServerSaveCompleted);
    }

    pub fn notify_server_activity(&self) {
        self.emit_notification(services::notifications::ServerNotification::ServerActivityOccurred);
    }

    pub fn notify_player_oped(
        &self,
        id: Uuid,
        name: impl Into<String>,
        permission_level: u8,
        bypasses_player_limit: bool,
    ) {
        if self.has_notification_services() {
            self.emit_notification(services::notifications::ServerNotification::PlayerOped(
                services::notifications::OperatorRef {
                    player: services::notifications::PlayerRef { id, name: name.into() },
                    permission_level,
                    bypasses_player_limit,
                },
            ));
        }
    }

    pub fn notify_player_deoped(
        &self,
        id: Uuid,
        name: impl Into<String>,
        permission_level: u8,
        bypasses_player_limit: bool,
    ) {
        if self.has_notification_services() {
            self.emit_notification(services::notifications::ServerNotification::PlayerDeoped(
                services::notifications::OperatorRef {
                    player: services::notifications::PlayerRef { id, name: name.into() },
                    permission_level,
                    bypasses_player_limit,
                },
            ));
        }
    }

    pub fn notify_allowlist_added(&self, id: Uuid, name: impl Into<String>) {
        if self.has_notification_services() {
            self.emit_notification(
                services::notifications::ServerNotification::PlayerAddedToAllowlist(
                    services::notifications::PlayerRef { id, name: name.into() },
                ),
            );
        }
    }

    pub fn notify_allowlist_removed(&self, id: Uuid, name: impl Into<String>) {
        if self.has_notification_services() {
            self.emit_notification(
                services::notifications::ServerNotification::PlayerRemovedFromAllowlist(
                    services::notifications::PlayerRef { id, name: name.into() },
                ),
            );
        }
    }

    pub fn notify_player_banned(&self, ban: services::notifications::UserBanRef) {
        self.emit_notification(services::notifications::ServerNotification::PlayerBanned(ban));
    }

    pub fn notify_player_unbanned(&self, id: Uuid, name: impl Into<String>) {
        if self.has_notification_services() {
            self.emit_notification(services::notifications::ServerNotification::PlayerUnbanned(
                services::notifications::PlayerRef { id, name: name.into() },
            ));
        }
    }

    pub fn notify_ip_banned(&self, ban: services::notifications::IpBanRef) {
        self.emit_notification(services::notifications::ServerNotification::IpBanned(ban));
    }

    pub fn notify_ip_unbanned(&self, ip: impl Into<String>) {
        if self.has_notification_services() {
            self.emit_notification(services::notifications::ServerNotification::IpUnbanned(
                ip.into(),
            ));
        }
    }

    pub fn notify_game_rule_changed(
        &self,
        key: impl Into<String>,
        value: impl Into<String>,
        rule_type: &'static str,
    ) {
        if self.has_notification_services() {
            self.emit_notification(services::notifications::ServerNotification::GameRuleChanged {
                key: key.into(),
                value: value.into(),
                rule_type,
            });
        }
    }

    pub fn notify_status_heartbeat(&self, status: services::notifications::ServerStatusInfo) {
        self.emit_notification(services::notifications::ServerNotification::StatusHeartbeat(status));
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
    session::build_registry_config_frames(threshold, None, true, &[])
}

/// Precomputes configuration frames including any datapack registry overrides in `world_dir`.
pub fn build_config_frames_for_world(threshold: i32, world_dir: &str) -> Vec<Bytes> {
    session::build_registry_config_frames(threshold, Some(world_dir), true, &[])
}

fn build_config_start_blob(
    th: i32,
    server_links: &[crate::out::ServerLink],
    report_details: &[(String, String)],
    enabled_features: &[String],
) -> Bytes {
    let mut blob = BytesMut::with_capacity(256);
    let p1 = packet(cfg::C_CUSTOM_PAYLOAD, |b| {
        b.w_str("minecraft:brand");
        b.w_str("Rine");
    });
    blob.extend_from_slice(&encode_frame(&p1, th).0);
    if !server_links.is_empty() {
        let links = crate::out::config_server_links(server_links);
        blob.extend_from_slice(&encode_frame(&links, th).0);
    }
    if !report_details.is_empty() {
        let pairs: Vec<(&str, &str)> = report_details
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let details = crate::out::config_custom_report_details(&pairs);
        blob.extend_from_slice(&encode_frame(&details, th).0);
    }
    let p2 = crate::out::config_update_enabled_features(enabled_features);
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
        if !services.allow_connection(addr.ip(), Instant::now()) {
            let logged = format_log_addr(addr, shared.config.log_ips);
            tracing::warn!("throttled connection flood from {logged}");
            drop(sock);
            continue;
        }
        let _ = sock.set_nodelay(true);
        let shared = shared.clone();
        let services = services.clone();
        tokio::spawn(async move {
            if let Err(e) = services.handle(sock, addr, shared.clone()).await {
                let logged = format_log_addr(addr, shared.config.log_ips);
                tracing::debug!("{logged}: {e}");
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
        let slice = if let Some(c) = &mut self.enc {
            self.wr_buf.clear();
            self.wr_buf.extend_from_slice(data);
            c.encrypt(&mut self.wr_buf);
            self.wr_buf.as_slice()
        } else {
            data
        };
        tokio::time::timeout(Duration::from_secs(30), self.wr.write_all(slice))
            .await
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "write timeout"))??;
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

    /// Inspects the first read for a pre-1.7 legacy ping (`0xFE`).
    /// Returns `Ok(true)` if the connection was handled or closed, `Ok(false)`
    /// after feeding the initial bytes into the modern `FrameDecoder`.
    async fn try_legacy_ping(
        &mut self,
        timeout: Duration,
        info: &legacy::LegacyServerInfo<'_>,
    ) -> anyhow::Result<bool> {
        match legacy::try_handle(&mut self.rd, &mut self.wr, timeout, info).await? {
            legacy::LegacyOutcome::Handled | legacy::LegacyOutcome::Closed => Ok(true),
            legacy::LegacyOutcome::NotLegacy(bytes) => {
                self.dec.feed(&bytes);
                Ok(false)
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfigStage {
    WaitingKnownPacks,
    WaitingCodeOfConduct,
    WaitingResourcePack(usize),
    WaitingFinish,
}

struct LoginResult {
    profile: GameProfile,
    login_cookies: Vec<(String, Option<Vec<u8>>)>,
    login_query_answers: Vec<(i32, Option<Vec<u8>>)>,
    cancel_rx: oneshot::Receiver<()>,
    pending_guard: session::PendingLoginGuard,
}

impl NetServices {
async fn handle(&self, sock: TcpStream, addr: SocketAddr, shared: Arc<Shared>) -> anyhow::Result<()> {
    let mut c = Conn::new(sock);

    // ---- 0. Legacy Ping (pre-1.7 `0xFE`: 1.3, 1.4-1.5, 1.6 `MC|PingHost`)
    let legacy_info = legacy::LegacyServerInfo {
        motd: &shared.config.motd,
        online: self.snapshot.count().max(shared.online.load(Ordering::Relaxed)),
        max_players: shared.config.max_players,
        enable_status: shared.config.enable_status,
        hide_online_players: shared.config.hide_online_players,
    };
    if c.try_legacy_ping(HANDSHAKE_TIMEOUT, &legacy_info).await? {
        return Ok(());
    }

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
    let transferred = match intent {
        1 => {
            if !shared.config.enable_status {
                return Ok(());
            }
            return self.handle_status(c, &shared).await;
        }
        2 => false,
        3 => {
            if !shared.config.accepts_transfers {
                c.disconnect_login(&Text::key("multiplayer.disconnect.transfers_disabled")).await;
                return Ok(());
            }
            true
        }
        _ => anyhow::bail!("bad intent"),
    };
    if proto != PROTOCOL_VERSION {
        let key = if proto < PROTOCOL_VERSION {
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
    let LoginResult { profile, login_cookies, login_query_answers, cancel_rx, pending_guard } =
        match self.run_login(&mut c, &mut peer_ip, bungee, &shared, login_deadline).await? {
            Some(res) => res,
            None => return Ok(()),
        };

    // ---- 3 & 4. Configuration <-> Play loop (supports live Play -> Config reconfiguration)
    let mut reconfiguring = false;
    let mut login_cookies = login_cookies;
    let mut login_query_answers = login_query_answers;
    let mut cancel_rx = Some(cancel_rx);
    let mut pending_guard = Some(pending_guard);
    loop {
        let info = match self
            .run_configuration(
                &mut c,
                &shared,
                transferred,
                reconfiguring,
                std::mem::take(&mut login_cookies),
                std::mem::take(&mut login_query_answers),
                cancel_rx.take(),
            )
            .await?
        {
            Some(info) => info,
            None => return Ok(()),
        };

        let (in_tx, in_rx) = crossbeam_channel::bounded::<BytesMut>(INBOUND_CHANNEL_CAP);
        let (out_tx, out_rx) = mpsc::unbounded_channel::<Out>();
        shared.online.fetch_add(1, Ordering::Relaxed);
        let Conn { mut rd, wr, mut dec, enc, mut dec_cipher, threshold, mut buf, .. } = c;
        let alive = Arc::new(AtomicBool::new(true));
        let reconfig_flag = info.reconfig_flag.clone();
        let world_dir = shared.config.world_dir.clone();
        let uuid = profile.uuid;
        let saved = tokio::task::spawn_blocking(move || {
            crate::advancements::preload(&world_dir, uuid);
            crate::stats::preload(&world_dir, uuid);
            crate::playerdata::read(&world_dir, uuid)
        })
        .await
        .ok()
        .flatten();
        let backlog = Arc::new(AtomicUsize::new(0));
        let reconfig_active = info.reconfig_active.clone();
        let eff_addr = SocketAddr::new(peer_ip, addr.port());
        let np = NewPlayer {
            name: profile.name.clone(),
            uuid,
            properties: profile.properties.clone(),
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
        if let Some(g) = pending_guard.take() {
            g.release();
        }
        let _ = shared.wake.try_send(());
        let start_cfg_frame = encode_frame(&crate::out::start_configuration(), threshold).0;
        let writer = tokio::spawn(writer_task(
            wr,
            enc,
            out_rx,
            backlog.clone(),
            reconfig_flag.clone(),
            start_cfg_frame,
        ));

        // Reader loop: decrypt in-place, decode frames, enforce EWMA rate-limit & bounded queue,
        // and intercept `S_CONFIGURATION_ACKNOWLEDGED` when reconfiguration was requested.
        let mut rate_limiter = session::RateLimiter::new(shared.config.rate_limit, Instant::now());
        let log_ips = shared.config.log_ips;
        let mut switched_to_config = false;
        let res: anyhow::Result<()> = async {
            loop {
                if backlog.load(Ordering::Relaxed) > MAX_OUTBOUND_BACKLOG {
                    tracing::warn!("Disconnecting {} due to outbound backlog overflow", profile.name);
                    let _ = out_tx.send(Out::Close);
                    return Ok(());
                }
                let mut queued = false;
                while let Some(p) = dec.next()? {
                    if let Some(avg) = rate_limiter.record(Instant::now()) {
                        let logged = format_log_addr(eff_addr, log_ips);
                        tracing::warn!(
                            "Player {} ({logged}) exceeded rate-limit (sent {avg:.1} packets per second)",
                            profile.name
                        );
                        let reason = Text::key("disconnect.exceeded_packet_rate");
                        let disc = encode_frame(&packet(play::C_DISCONNECT, |b| reason.write_network_nbt(b)), threshold).0;
                        let _ = out_tx.send(Out::Batch(vec![disc]));
                        let _ = out_tx.send(Out::Close);
                        return Ok(());
                    }
                    if reconfig_flag.load(Ordering::Acquire)
                        && Reader::new(&p).varint().ok() == Some(play::S_CONFIGURATION_ACKNOWLEDGED)
                    {
                        switched_to_config = true;
                        return Ok(());
                    }
                    if in_tx.try_send(p).is_err() {
                        if !alive.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                        tracing::warn!("Disconnecting {} due to inbound packet queue overflow", profile.name);
                        let reason = Text::key("disconnect.exceeded_packet_rate");
                        let disc = encode_frame(&packet(play::C_DISCONNECT, |b| reason.write_network_nbt(b)), threshold).0;
                        let _ = out_tx.send(Out::Batch(vec![disc]));
                        let _ = out_tx.send(Out::Close);
                        return Ok(());
                    }
                    queued = true;
                }
                if queued {
                    let _ = shared.wake.try_send(());
                }
                let wait_closed = !out_tx.is_closed() && !reconfig_flag.load(Ordering::Acquire);
                let n = tokio::select! {
                    _ = out_tx.closed(), if wait_closed => {
                        if reconfig_flag.load(Ordering::Acquire) {
                            match tokio::time::timeout(Duration::from_secs(30), rd.read(&mut buf)).await {
                                Ok(Ok(n)) => n,
                                Ok(Err(e)) => return Err(e.into()),
                                Err(_) => return Ok(()),
                            }
                        } else {
                            return Ok(());
                        }
                    }
                    res = tokio::time::timeout(Duration::from_secs(30), rd.read(&mut buf)) => match res {
                        Ok(Ok(n)) => n,
                        Ok(Err(e)) => return Err(e.into()),
                        Err(_) => {
                            if !reconfig_flag.load(Ordering::Acquire) {
                                let disc = encode_frame(
                                    &packet(play::C_DISCONNECT, |b| Text::key("disconnect.timeout").write_network_nbt(b)),
                                    threshold,
                                ).0;
                                let _ = out_tx.send(Out::Batch(vec![disc]));
                                let _ = out_tx.send(Out::Close);
                            }
                            return Ok(());
                        }
                    }
                };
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
        if switched_to_config {
            // Mark reconfiguration before clearing `alive` so `Game::leave` does not broadcast a fake quit.
            reconfig_active.store(true, Ordering::Release);
        }
        alive.store(false, Ordering::Release);
        shared.online.fetch_sub(1, Ordering::Relaxed);
        let writer_res = writer.await.ok().flatten();
        if switched_to_config {
            if let Some((wr, enc)) = writer_res {
                c = Conn { rd, wr, dec, enc, dec_cipher, threshold, buf, wr_buf: Vec::new() };
                reconfiguring = true;
                continue;
            }
        }
        return res;
    }
}

async fn run_login(
    &self,
    c: &mut Conn,
    peer_ip: &mut IpAddr,
    bungee: Option<proxy::ForwardedBungee>,
    shared: &Shared,
    deadline: tokio::time::Instant,
) -> anyhow::Result<Option<LoginResult>> {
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

    let profile = if shared.config.online_mode
        || (shared.config.proxy_mode == ProxyMode::None && shared.config.encrypt_offline)
    {
        // ---- RSA-1024 key exchange -> AES-128/CFB8 (+ Mojang hasJoined when online_mode=true)
        let should_authenticate = shared.config.online_mode;
        let challenge = crypt::random_challenge();
        let pk_der = self.keypair.public_key_der();
        c.send(packet(login::C_HELLO, |b| {
            b.w_str("");
            b.w_varint(pk_der.len() as i32);
            b.w_slice(pk_der);
            b.w_varint(challenge.len() as i32);
            b.w_slice(&challenge);
            b.w_bool(should_authenticate);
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
        c.enable_encryption(&shared_secret);

        if should_authenticate {
            let server_hash = crypt::mc_server_hash("", &shared_secret, pk_der);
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
        } else {
            // Local encryption without Mojang auth (`shouldAuthenticate = false`).
            GameProfile { uuid: offline_uuid(&requested_name), name: requested_name, properties: Vec::new() }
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
                let logged = format_log_ip(fwd.ip, shared.config.log_ips);
                tracing::info!("Velocity player {} ({}) from {logged}", fwd.profile.name, fwd.profile.uuid);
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

    // ---- Pending-login duplicate check (guards concurrent login/configuration sessions)
    let online_like = shared.config.online_mode || shared.config.proxy_mode != ProxyMode::None;
    let (mut cancel_rx, pending_guard) = self.pending_logins.register(profile.uuid, &profile.name, online_like);

    // ---- Compression (sent uncompressed, then enabled immediately)
    let th = shared.config.compression_threshold;
    if th >= 0 {
        c.send(packet(login::C_COMPRESSION, |b| b.w_varint(th))).await?;
        c.set_compression(th);
    }

    // ---- Optional Login-phase custom queries & cookie requests
    let mut login_cookies = session::CookieSession::default();
    let mut login_queries = session::LoginQuerySession::default();
    let (login_cookie_keys, custom_queries) = {
        let o = self.session_opts.read();
        (o.login_cookie_requests.clone(), o.login_custom_queries.clone())
    };
    for (tx_id, channel, data) in &custom_queries {
        login_queries.request(*tx_id);
        c.send(crate::out::login_custom_query(*tx_id, channel, data)).await?;
    }
    for key in &login_cookie_keys {
        login_cookies.request(key.clone());
        c.send(crate::out::login_cookie_request(key)).await?;
    }
    while login_cookies.has_pending() || login_queries.has_pending() {
        let p = tokio::select! {
            _ = &mut cancel_rx => {
                c.disconnect_login(&Text::key("multiplayer.disconnect.duplicate_login")).await;
                return Ok(None);
            }
            res = c.read_packet_before(deadline) => match res {
                Ok(res) => res?,
                Err(()) => {
                    c.disconnect_login(&Text::key("multiplayer.disconnect.slow_login")).await;
                    return Ok(None);
                }
            }
        };
        let mut r = Reader::new(&p);
        match r.varint()? {
            login::S_COOKIE_RESPONSE => {
                let key = r.string(32767)?;
                let payload = if r.bool()? {
                    Some(r.byte_array(crate::out::MAX_COOKIE_PAYLOAD)?.to_vec())
                } else {
                    None
                };
                if !login_cookies.handle_response(key, payload) {
                    c.disconnect_login(&Text::key("multiplayer.disconnect.unexpected_query_response")).await;
                    return Ok(None);
                }
            }
            login::S_CUSTOM_QUERY_ANSWER => {
                let tx_id = r.varint()?;
                let payload = if r.bool()? {
                    let rest = r.rest();
                    if rest.len() > crate::out::MAX_CUSTOM_QUERY_PAYLOAD {
                        anyhow::bail!("login custom query answer too large");
                    }
                    Some(rest.to_vec())
                } else {
                    None
                };
                if !login_queries.handle_answer(tx_id, payload) {
                    c.disconnect_login(&Text::key("multiplayer.disconnect.unexpected_query_response")).await;
                    return Ok(None);
                }
            }
            id => anyhow::bail!("unexpected login packet {id} while awaiting login query/cookie response"),
        }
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
        let p = tokio::select! {
            _ = &mut cancel_rx => {
                c.disconnect_login(&Text::key("multiplayer.disconnect.duplicate_login")).await;
                return Ok(None);
            }
            res = c.read_packet_before(deadline) => match res {
                Ok(res) => res?,
                Err(()) => {
                    c.disconnect_login(&Text::key("multiplayer.disconnect.slow_login")).await;
                    return Ok(None);
                }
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
    Ok(Some(LoginResult {
        profile,
        login_cookies: login_cookies.into_received(),
        login_query_answers: login_queries.into_answers(),
        cancel_rx,
        pending_guard,
    }))
}

async fn run_configuration(
    &self,
    c: &mut Conn,
    shared: &Shared,
    transferred: bool,
    reconfiguring: bool,
    mut collected_cookies: Vec<(String, Option<Vec<u8>>)>,
    login_query_answers: Vec<(i32, Option<Vec<u8>>)>,
    mut cancel_rx: Option<oneshot::Receiver<()>>,
) -> anyhow::Result<Option<ClientInfo>> {
    let enabled_features = shared.config.enabled_features();
    let start_blob = build_config_start_blob(
        c.threshold(),
        &self.server_links,
        &self.custom_report_details,
        &enabled_features,
    );
    c.write_raw(&start_blob).await?;

    let opts = self.session_opts.read().clone();
    let mut cookies = session::CookieSession::default();
    let mut channels = session::PluginChannels::default();
    let mut pings = session::PingTracker::default();

    if reconfiguring || opts.config_reset_chat {
        c.send(crate::out::reset_chat()).await?;
    }
    if let Some(effects) = &opts.config_post_effects {
        let refs: Vec<&str> = effects.iter().map(String::as_str).collect();
        c.send(crate::out::config_post_effects(&refs)).await?;
    }
    for (ch, data) in &opts.config_custom_payloads {
        c.send(crate::out::config_custom_payload(ch, data)).await?;
    }
    for (key, payload) in &opts.config_store_cookies {
        c.send(crate::out::config_store_cookie(key, payload)).await?;
    }
    for key in &opts.config_cookie_requests {
        cookies.request(key.clone());
        c.send(crate::out::config_cookie_request(key)).await?;
    }
    for &ping_id in &opts.config_pings {
        pings.record_sent(ping_id, Instant::now());
        c.send(crate::out::config_ping(ping_id)).await?;
    }
    for &pop_id in &opts.config_resource_pack_pops {
        c.send(crate::out::config_resource_pack_pop(pop_id)).await?;
    }
    for dialog in &opts.config_show_dialogs {
        c.send(crate::out::config_show_dialog(dialog)).await?;
    }
    if opts.config_clear_dialog {
        c.send(crate::out::config_clear_dialog()).await?;
    }
    if let Some((host, port)) = &opts.config_transfer {
        c.send(crate::out::config_transfer(host, *port)).await?;
        return Ok(None);
    }

    let mut info = ClientInfo {
        transferred,
        reconfiguring,
        login_query_answers,
        ..ClientInfo::default()
    };
    let mut stage = ConfigStage::WaitingKnownPacks;
    let mut ka = KeepAliveTimer::new(Instant::now());

    loop {
        let ka_sleep = tokio::time::sleep_until(tokio::time::Instant::from_std(ka.next_deadline()));
        let cancel_fut = async {
            match cancel_rx.as_mut() {
                Some(rx) => {
                    let _ = rx.await;
                }
                None => std::future::pending::<()>().await,
            }
        };
        let pkt = tokio::select! {
            _ = cancel_fut => {
                c.disconnect_config(&Text::key("multiplayer.disconnect.duplicate_login")).await;
                return Ok(None);
            }
            res = c.read_packet() => res?,
            _ = ka_sleep => {
                match ka.poll(Instant::now()) {
                    KeepAliveAction::None => {}
                    KeepAliveAction::Send(id) => {
                        c.send(packet(cfg::C_KEEP_ALIVE, |b| b.w_i64(id))).await?;
                    }
                    KeepAliveAction::Timeout => {
                        c.disconnect_config(&Text::key("disconnect.timeout")).await;
                        return Ok(None);
                    }
                }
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
            cfg::S_COOKIE_RESPONSE => {
                let key = r.string(32767)?;
                let payload = if r.bool()? {
                    Some(r.byte_array(crate::out::MAX_COOKIE_PAYLOAD)?.to_vec())
                } else {
                    None
                };
                if !cookies.handle_response(key, payload) {
                    c.disconnect_config(&Text::key("multiplayer.disconnect.unexpected_query_response")).await;
                    return Ok(None);
                }
            }
            cfg::S_CUSTOM_PAYLOAD => {
                if let Ok(ch) = r.string(32767) {
                    let data = r.rest();
                    match ch {
                        "minecraft:brand" => {
                            if let Ok(brand) = Reader::new(data).string(256) {
                                info.brand = brand.to_string();
                            }
                        }
                        "minecraft:register" => channels.handle_register(data),
                        "minecraft:unregister" => channels.handle_unregister(data),
                        _ => channels.record_payload(ch.to_string(), data.to_vec()),
                    }
                }
            }
            cfg::S_KEEP_ALIVE => {
                let id = r.i64()?;
                if !ka.on_response(id, Instant::now()) {
                    c.disconnect_config(&Text::key("disconnect.timeout")).await;
                    return Ok(None);
                }
                info.latency_ms = ka.latency_ms();
            }
            cfg::S_PONG => {
                let id = r.i32()?;
                let _ = pings.on_pong(id);
            }
            cfg::S_SELECT_KNOWN_PACKS => {
                if stage != ConfigStage::WaitingKnownPacks {
                    c.disconnect_config(&Text::key("multiplayer.disconnect.invalid_packet")).await;
                    return Ok(None);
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
                // Vanilla `SynchronizeRegistriesTask.handleResponse`: if client lacks
                // `minecraft:core` 26.3, send full NBT registry data instead of kicking.
                if !opts.custom_registry_entries.is_empty() {
                    let custom = opts.custom_registry_entries.clone();
                    let th = c.threshold();
                    let wdir = self.world_dir.clone();
                    let frames = tokio::task::spawn_blocking(move || {
                        session::build_registry_config_frames(th, Some(&wdir), has_core, &custom)
                    })
                    .await
                    .unwrap_or_default();
                    for f in &frames {
                        c.write_raw(f).await?;
                    }
                } else if has_core {
                    for f in &shared.config_frames {
                        c.write_raw(f).await?;
                    }
                } else {
                    if self.full_config_frames.get().is_none() {
                        let th = self.compression_threshold;
                        let wdir = self.world_dir.clone();
                        let cache = self.full_config_frames.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            let _ = cache.get_or_init(|| {
                                session::build_registry_config_frames(th, Some(&wdir), false, &[])
                            });
                        })
                        .await;
                    }
                    if let Some(frames) = self.full_config_frames.get() {
                        for f in frames {
                            c.write_raw(f).await?;
                        }
                    }
                }
                stage = self.advance_config_stage(c, &info.locale, ConfigStage::WaitingKnownPacks).await?;
            }
            cfg::S_ACCEPT_CODE_OF_CONDUCT => {
                if stage != ConfigStage::WaitingCodeOfConduct {
                    c.disconnect_config(&Text::key("multiplayer.disconnect.invalid_packet")).await;
                    return Ok(None);
                }
                stage = self.advance_config_stage(c, &info.locale, ConfigStage::WaitingCodeOfConduct).await?;
            }
            cfg::S_RESOURCE_PACK => {
                let id = r.uuid()?;
                let action_ord = r.varint()?;
                let Some(action) = ResourcePackAction::from_ordinal(action_ord) else {
                    tracing::warn!("unknown resource pack action {action_ord} for pack {id}");
                    continue;
                };
                match action {
                    ResourcePackAction::FailedDownload
                    | ResourcePackAction::InvalidUrl
                    | ResourcePackAction::FailedReload
                    | ResourcePackAction::Discarded => {
                        tracing::info!("client reported resource pack {id} status {action:?}");
                    }
                    _ => {}
                }
                let pack_required = self
                    .resource_packs
                    .iter()
                    .find(|rp| rp.id == id)
                    .map(|rp| rp.required)
                    .unwrap_or(shared.config.require_resource_pack);
                if action == ResourcePackAction::Declined && pack_required {
                    c.disconnect_config(&Text::key("multiplayer.requiredTexturePrompt.disconnect"))
                        .await;
                    return Ok(None);
                }
                if let ConfigStage::WaitingResourcePack(idx) = stage {
                    if action.is_terminal() && self.resource_packs.get(idx).is_some_and(|rp| rp.id == id) {
                        stage = self
                            .advance_config_stage(c, &info.locale, ConfigStage::WaitingResourcePack(idx))
                            .await?;
                    }
                }
            }
            cfg::S_CUSTOM_CLICK_ACTION => {
                let (action_id, payload) = crate::out::read_custom_click_action(&mut r)?;
                if info.config_click_actions.len() < 64 {
                    info.config_click_actions.push((action_id, payload));
                }
            }
            cfg::S_FINISH => {
                if stage != ConfigStage::WaitingFinish {
                    c.disconnect_config(&Text::key("multiplayer.disconnect.invalid_packet")).await;
                    return Ok(None);
                }
                break;
            }
            id => tracing::debug!("ignoring config packet {id}"),
        }
    }
    collected_cookies.extend(cookies.into_received());
    info.cookies = collected_cookies;
    let (reg_channels, payloads) = channels.into_parts();
    info.channels = reg_channels;
    info.config_payloads = payloads;
    info.acked_pings = pings.acked_ids().to_vec();
    Ok(Some(info))
}

async fn advance_config_stage(
    &self,
    c: &mut Conn,
    locale: &str,
    just_finished: ConfigStage,
) -> anyhow::Result<ConfigStage> {
    if just_finished == ConfigStage::WaitingKnownPacks {
        if let Some(text) = self.code_of_conduct.select(locale) {
            c.send(packet(cfg::C_CODE_OF_CONDUCT, |b| b.w_str(text))).await?;
            return Ok(ConfigStage::WaitingCodeOfConduct);
        }
    }
    let next_pack_idx = match just_finished {
        ConfigStage::WaitingKnownPacks | ConfigStage::WaitingCodeOfConduct => Some(0),
        ConfigStage::WaitingResourcePack(idx) => Some(idx + 1),
        ConfigStage::WaitingFinish => None,
    };
    if let Some(idx) = next_pack_idx {
        if let Some(rp) = self.resource_packs.get(idx) {
            c.send(crate::out::config_resource_pack_push(
                rp.id,
                &rp.url,
                &rp.hash,
                rp.required,
                rp.prompt.as_ref(),
            ))
            .await?;
            return Ok(ConfigStage::WaitingResourcePack(idx));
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
                let json = status::build_status_json_with_secure(
                    &shared.config.motd,
                    shared.config.max_players,
                    shared.online.load(Ordering::Relaxed),
                    shared.config.hide_online_players,
                    shared.config.online_mode && shared.config.enforce_secure_profile,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum WriterStop {
    Continue,
    Close,
    Reconfigure,
}

async fn writer_task(
    mut wr: OwnedWriteHalf,
    mut cipher: Option<AesCfb8Enc>,
    mut rx: mpsc::UnboundedReceiver<Out>,
    backlog: Arc<AtomicUsize>,
    reconfig_flag: Arc<AtomicBool>,
    start_cfg_frame: Bytes,
) -> Option<(OwnedWriteHalf, Option<AesCfb8Enc>)> {
    let mut scratch = BytesMut::with_capacity(32 * 1024);
    let push = |o: Out, scratch: &mut BytesMut, drained: &mut usize, reconfig: &AtomicBool, scf: &Bytes| match o {
        Out::Batch(v) => {
            let mut stop = WriterStop::Continue;
            for f in v {
                // `Player::flush` added all frames in `v` to `backlog`; keep it balanced even if
                // trailing frames after `start_cfg_frame` are dropped.
                *drained += f.len();
                if stop == WriterStop::Continue {
                    let is_reconf = f.len() == scf.len() && f.as_ref() == scf.as_ref();
                    scratch.extend_from_slice(&f);
                    if is_reconf {
                        reconfig.store(true, Ordering::Release);
                        stop = WriterStop::Reconfigure;
                    }
                }
            }
            stop
        }
        Out::Close => WriterStop::Close,
    };
    while let Some(first) = rx.recv().await {
        if backlog.load(Ordering::Relaxed) > MAX_OUTBOUND_BACKLOG {
            let _ = wr.shutdown().await;
            return None;
        }
        let mut pending = Some(first);
        // Zero-copy fast path for single unencrypted non-reconfigure frame when no second batch is queued.
        if cipher.is_none() {
            if let Some(Out::Batch(v)) = &pending {
                if v.len() == 1
                    && rx.is_empty()
                    && (v[0].len() != start_cfg_frame.len() || v[0].as_ref() != start_cfg_frame.as_ref())
                {
                    if let Some(Out::Batch(v)) = pending.take() {
                        let n = v[0].len();
                        match tokio::time::timeout(std::time::Duration::from_secs(30), wr.write_all(&v[0])).await {
                            Ok(Ok(())) => {}
                            _ => return None,
                        }
                        let _ = backlog.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |b| Some(b.saturating_sub(n)));
                        continue;
                    }
                }
            }
        }
        let mut drained = 0usize;
        let mut stop = pending
            .take()
            .map_or(WriterStop::Continue, |f| push(f, &mut scratch, &mut drained, &reconfig_flag, &start_cfg_frame));
        // Coalesce everything already queued into one encrypted write unless stopping/reconfiguring.
        while stop == WriterStop::Continue && scratch.len() <= (1 << 20) {
            match rx.try_recv() {
                Ok(o) => stop = push(o, &mut scratch, &mut drained, &reconfig_flag, &start_cfg_frame),
                Err(_) => break,
            }
        }
        if !scratch.is_empty() {
            if let Some(enc) = &mut cipher {
                enc.encrypt(&mut scratch);
            }
            match tokio::time::timeout(std::time::Duration::from_secs(30), wr.write_all(&scratch)).await {
                Ok(Ok(())) => {}
                _ => return None,
            }
            if scratch.capacity() > 128 * 1024 {
                scratch = BytesMut::with_capacity(32 * 1024);
            } else {
                scratch.clear();
            }
        }
        if drained > 0 {
            let _ = backlog.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| Some(v.saturating_sub(drained)));
        }
        match stop {
            WriterStop::Continue => {}
            WriterStop::Close => {
                let _ = wr.shutdown().await;
                return None;
            }
            WriterStop::Reconfigure => {
                let _ = wr.flush().await;
                return Some((wr, cipher));
            }
        }
    }
    None
}



#[cfg(test)]
mod tests;
