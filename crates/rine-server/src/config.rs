//! Server configuration (`rine.toml` and vanilla `server.properties`),
//! `DedicatedServerProperties` fields, and `eula.txt` agreement check.

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    #[default]
    None,
    Velocity,
    BungeeCord,
}

/// Configured entry for `ClientboundServerLinksPacket` (`ServerLinks`).
/// Either `known` (one of the 10 vanilla `KnownLinkType` names, e.g. `"support"`)
/// or `label` (a custom text / JSON component label).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerLinkConfig {
    #[serde(default)]
    pub known: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    pub url: String,
}

/// Additional server resource pack entry for multi-pack configuration queues.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ResourcePackEntry {
    pub url: String,
    pub id: String,
    pub sha1: String,
    pub required: bool,
    pub prompt: String,
}

/// Accepts both vanilla integer radius (`16`, `0`) and legacy boolean (`false` -> `0`, `true` -> `16`)
/// so older `rine.toml` files remain backwards-compatible.
fn deserialize_spawn_protection<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum IntOrBool {
        Int(u32),
        Bool(bool),
    }
    match IntOrBool::deserialize(d)? {
        IntOrBool::Int(v) => Ok(v),
        IntOrBool::Bool(true) => Ok(16),
        IntOrBool::Bool(false) => Ok(0),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub bind: String,
    pub motd: String,
    pub max_players: u32,
    /// Vanilla `online-mode`: RSA/AES-CFB8 encryption + Mojang session authentication + skins.
    pub online_mode: bool,
    /// Local RSA/AES-CFB8 encryption without Mojang `hasJoined` (`ClientboundHelloPacket.shouldAuthenticate = false`).
    /// Ignored when `online_mode = true` or proxy forwarding is active.
    pub encrypt_offline: bool,
    /// Vanilla `enforce-secure-profile`: requires Mojang-signed profile public keys and
    /// advertises `enforcesSecureChat` in server status when `online_mode` is enabled.
    pub enforce_secure_profile: bool,
    /// Vanilla `prevent-proxy-connections`: sends client IP to Mojang `hasJoined`.
    pub prevent_proxy_connections: bool,
    /// Mojang `hasJoined` endpoint (configurable for custom Yggdrasil / tests).
    pub session_server_url: String,
    /// Mojang username -> UUID endpoint (used by `/fetchprofile name`).
    pub profile_api_url: String,
    /// Mojang UUID -> signed profile endpoint (used by `/fetchprofile id` & skins).
    pub session_profile_url: String,
    /// Reverse-proxy forwarding mode (`none`, `velocity`, `bungeecord`) when `online_mode = false`.
    pub proxy_mode: ProxyMode,
    /// Shared secret for Velocity modern forwarding (HMAC-SHA256).
    pub velocity_secret: String,
    /// Vanilla `accepts-transfers`: allow handshake intent 3 (`TRANSFER`).
    pub accepts_transfers: bool,
    /// Vanilla `enable-status`: reply to server-list status pings.
    pub enable_status: bool,
    /// Vanilla `hide-online-players`: omit player list from status pings.
    pub hide_online_players: bool,
    /// Vanilla `rate-limit`: max packets/sec per client in play (0 = disabled).
    pub rate_limit: u32,
    pub view_distance: u8,
    pub simulation_distance: u8,
    pub compression_threshold: i32,
    pub seed: i64,
    pub world_dir: String,
    pub gamemode: String,
    /// Vanilla `spawn-protection` radius in blocks (0 = disabled, default 16).
    #[serde(deserialize_with = "deserialize_spawn_protection")]
    pub spawn_protection: u32,
    pub plugins_dir: String,
    /// Operator nicknames (case-insensitive): permission level 4.
    pub ops: Vec<String>,
    /// server.properties `op-permission-level`: level given by /op.
    pub op_permission_level: u8,
    /// `function-permission-level`.
    pub function_permission_level: u8,
    /// `enable-command-block`.
    pub enable_command_block: bool,
    /// `broadcast-console-to-ops`.
    pub broadcast_console_to_ops: bool,
    /// `broadcast-rcon-to-ops`.
    pub broadcast_rcon_to_ops: bool,
    /// `white-list` / `enforce-whitelist`.
    pub white_list: bool,
    pub enforce_whitelist: bool,
    /// `difficulty` (peaceful, easy, normal, hard).
    pub difficulty: String,
    /// `player-idle-timeout` minutes (0 = off).
    pub player_idle_timeout: i32,
    /// Server resource pack URL (`resource-pack`).
    pub resource_pack: String,
    /// Optional UUID (`resource-pack-id`; defaults to UUIDv3 of URL when empty).
    pub resource_pack_id: String,
    /// Optional 40-char SHA-1 hex (`resource-pack-sha1`).
    pub resource_pack_sha1: String,
    /// Kick players who decline the server resource pack (`require-resource-pack`).
    pub require_resource_pack: bool,
    /// Optional prompt text or JSON component (`resource-pack-prompt`).
    pub resource_pack_prompt: String,
    /// Additional resource packs pushed sequentially after the primary pack.
    pub extra_resource_packs: Vec<ResourcePackEntry>,
    /// Optional bug report URL (`bug-report-link`, sent via `server_links`).
    pub bug_report_link: String,
    /// Additional server links (known types or custom Text labels).
    pub server_links: Vec<ServerLinkConfig>,
    /// Optional custom crash report details sent via `custom_report_details`.
    pub custom_report_details: Vec<(String, String)>,
    /// Vanilla `enable-code-of-conduct`: loads `codeofconduct/<locale>.txt`.
    pub enable_code_of_conduct: bool,
    /// Directory containing `<locale>.txt` code-of-conduct files (default `"codeofconduct"`).
    pub code_of_conduct_dir: String,
    /// Legacy inline code of conduct fallback text (`code_of_conduct` in `rine.toml`).
    pub code_of_conduct: String,
    /// Enable Source RCON TCP server (`enable-rcon`).
    pub enable_rcon: bool,
    /// RCON TCP port (`rcon.port`).
    pub rcon_port: u16,
    /// RCON password (`rcon.password`).
    pub rcon_password: String,
    /// Enable GS4 UDP Query server (`enable-query`).
    pub enable_query: bool,
    /// Query UDP port (`query.port`).
    pub query_port: u16,
    // --- Remaining Vanilla 26.3 DedicatedServerProperties fields ---
    /// Vanilla `allow-flight`.
    pub allow_flight: bool,
    /// Vanilla `force-gamemode`.
    pub force_gamemode: bool,
    /// Vanilla `hardcore`.
    pub hardcore: bool,
    /// Vanilla `use-native-transport`.
    pub use_native_transport: bool,
    /// Vanilla `max-tick-time` in milliseconds (default 60000; -1 disables watchdog).
    pub max_tick_time: i64,
    /// Vanilla `max-chained-neighbor-updates` (default 1000000).
    pub max_chained_neighbor_updates: i32,
    /// Vanilla `command-spam-threshold-seconds` (default 10).
    pub command_spam_threshold_seconds: i32,
    /// Vanilla `chat-spam-threshold-seconds` (default 10).
    pub chat_spam_threshold_seconds: i32,
    /// Vanilla `max-world-size` (clamped 1..=29999984).
    pub max_world_size: i32,
    /// Vanilla `sync-chunk-writes`.
    pub sync_chunk_writes: bool,
    /// Vanilla `region-file-compression` (`"deflate"`, `"lz4"`, `"none"`).
    pub region_file_compression: String,
    /// Vanilla `enable-jmx-monitoring`.
    pub enable_jmx_monitoring: bool,
    /// Vanilla `entity-broadcast-range-percentage` (clamped 10..=1000).
    pub entity_broadcast_range_percentage: u32,
    /// Vanilla `text-filtering-config`.
    pub text_filtering_config: String,
    /// Vanilla `text-filtering-version`.
    pub text_filtering_version: i32,
    /// Vanilla `status-heartbeat-interval` (seconds, 0 = disabled).
    pub status_heartbeat_interval: i32,
    /// Vanilla `log-ips`.
    pub log_ips: bool,
    /// Vanilla `pause-when-empty-seconds` (default 60; <= 0 disables).
    pub pause_when_empty_seconds: i32,
    /// Vanilla `level-type` (default `"minecraft:normal"`).
    pub level_type: String,
    /// Vanilla `generator-settings` (JSON object string, default `"{}"`).
    pub generator_settings: String,
    /// Vanilla `generate-structures`.
    pub generate_structures: bool,
    /// Vanilla `bonus-chest` (`WorldOptions.generateBonusChest`).
    pub bonus_chest: bool,
    /// Vanilla `initial-enabled-packs`.
    pub initial_enabled_packs: Vec<String>,
    /// Vanilla `initial-disabled-packs`.
    pub initial_disabled_packs: Vec<String>,
    /// Vanilla `management-server-enabled`.
    pub management_server_enabled: bool,
    /// Vanilla `management-server-host`.
    pub management_server_host: String,
    /// Vanilla `management-server-port`.
    pub management_server_port: u16,
    /// Vanilla `management-server-secret`.
    pub management_server_secret: String,
    /// Vanilla `management-server-tls-enabled`.
    pub management_server_tls_enabled: bool,
    /// Vanilla `management-server-tls-keystore`.
    pub management_server_tls_keystore: String,
    /// Vanilla `management-server-tls-keystore-password`.
    pub management_server_tls_keystore_password: String,
    /// Vanilla `management-server-allowed-origins`.
    pub management_server_allowed_origins: String,
    /// New chunks get vanilla carvers and vegetation from `rine-worldgen`
    /// (about 14 ms per chunk in release, as fast as the legacy generator).
    /// Chunks generated before keep their terrain; `false` restores the legacy
    /// generator.
    pub vanilla_vegetation: bool,
    /// Optional non-vanilla blast budgeting: when `true`, large TNT chains spill across ticks
    /// to keep 20 TPS; default `false` resolves all explosions in the same tick like vanilla 26.3.
    pub explosion_tick_budget: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bind: "0.0.0.0:25565".into(),
            motd: "A Minecraft Server".into(),
            max_players: 20,
            online_mode: true,
            encrypt_offline: false,
            enforce_secure_profile: true,
            prevent_proxy_connections: false,
            session_server_url: "https://sessionserver.mojang.com/session/minecraft/hasJoined".into(),
            profile_api_url: "https://api.minecraftservices.com/minecraft/profile/lookup/name".into(),
            session_profile_url: "https://sessionserver.mojang.com/session/minecraft/profile".into(),
            proxy_mode: ProxyMode::None,
            velocity_secret: String::new(),
            accepts_transfers: false,
            enable_status: true,
            hide_online_players: false,
            rate_limit: 0,
            view_distance: 10,
            simulation_distance: 10,
            compression_threshold: 256,
            seed: 0x5EED_2026,
            world_dir: "world".into(),
            gamemode: "survival".into(),
            spawn_protection: 16,
            plugins_dir: "plugins".into(),
            ops: Vec::new(),
            op_permission_level: 4,
            function_permission_level: 2,
            enable_command_block: false,
            broadcast_console_to_ops: true,
            broadcast_rcon_to_ops: true,
            white_list: false,
            enforce_whitelist: false,
            difficulty: "easy".into(),
            player_idle_timeout: 0,
            resource_pack: String::new(),
            resource_pack_id: String::new(),
            resource_pack_sha1: String::new(),
            require_resource_pack: false,
            resource_pack_prompt: String::new(),
            extra_resource_packs: Vec::new(),
            bug_report_link: String::new(),
            server_links: Vec::new(),
            custom_report_details: Vec::new(),
            enable_code_of_conduct: false,
            code_of_conduct_dir: "codeofconduct".into(),
            code_of_conduct: String::new(),
            enable_rcon: false,
            rcon_port: 25575,
            rcon_password: String::new(),
            enable_query: false,
            query_port: 25565,
            allow_flight: false,
            force_gamemode: false,
            hardcore: false,
            use_native_transport: true,
            max_tick_time: 60_000,
            max_chained_neighbor_updates: 1_000_000,
            command_spam_threshold_seconds: 10,
            chat_spam_threshold_seconds: 10,
            max_world_size: 29_999_984,
            sync_chunk_writes: true,
            region_file_compression: "deflate".into(),
            enable_jmx_monitoring: false,
            entity_broadcast_range_percentage: 100,
            text_filtering_config: String::new(),
            text_filtering_version: 0,
            status_heartbeat_interval: 0,
            log_ips: true,
            pause_when_empty_seconds: 60,
            level_type: "minecraft:normal".into(),
            generator_settings: "{}".into(),
            generate_structures: true,
            bonus_chest: false,
            initial_enabled_packs: vec!["vanilla".into()],
            initial_disabled_packs: Vec::new(),
            management_server_enabled: false,
            management_server_host: "localhost".into(),
            management_server_port: 0,
            management_server_secret: String::new(),
            management_server_tls_enabled: true,
            management_server_tls_keystore: String::new(),
            management_server_tls_keystore_password: String::new(),
            management_server_allowed_origins: String::new(),
            vanilla_vegetation: true,
            explosion_tick_budget: false,
        }
    }
}

impl Config {
    pub fn load_or_create(path: &str) -> Self {
        match std::fs::read_to_string(path) {
            Ok(s) => toml::from_str(&s).unwrap_or_else(|e| {
                tracing::warn!("bad {path}: {e}, using defaults");
                Self::default()
            }),
            Err(_) => {
                let c = Self::default();
                let _ = std::fs::write(path, toml::to_string_pretty(&c).unwrap());
                c
            }
        }
    }

    /// Loads `rine.toml` if present; otherwise loads vanilla `server.properties`
    /// if present; otherwise creates a default `rine.toml`.
    /// Returns `(config, loaded_from_properties)`.
    pub fn load_auto(toml_path: &str, properties_path: &str) -> (Self, bool) {
        if Path::new(toml_path).is_file() {
            return (Self::load_or_create(toml_path), false);
        }
        if Path::new(properties_path).is_file() {
            match Self::load_server_properties(Path::new(properties_path)) {
                Ok(cfg) => {
                    tracing::info!("loaded configuration from {properties_path}");
                    return (cfg, true);
                }
                Err(e) => {
                    tracing::warn!("failed to read {properties_path}: {e}, falling back to {toml_path}");
                }
            }
        }
        (Self::load_or_create(toml_path), false)
    }

    /// Reads a vanilla `server.properties` file (`DedicatedServerProperties.fromFile`).
    pub fn load_server_properties(path: &Path) -> std::io::Result<Self> {
        let content = std::fs::read_to_string(path)?;
        Ok(Self::from_server_properties_str(&content))
    }

    /// Parses vanilla Java `.properties` text into [`Config`] using
    /// `DedicatedServerProperties` defaults for omitted keys.
    pub fn from_server_properties_str(content: &str) -> Self {
        let props = parse_java_properties(content);
        let mut cfg = Self::vanilla_properties_defaults();
        let get = |k: &str| props.get(k).map(String::as_str);

        let ip = get("server-ip").unwrap_or("").trim();
        let host = if ip.is_empty() { "0.0.0.0" } else { ip };
        let port = get("server-port").and_then(|s| s.parse::<u16>().ok()).unwrap_or(25565);
        cfg.bind = format!("{host}:{port}");

        if let Some(v) = get("motd") { cfg.motd = v.to_string(); }
        if let Some(v) = get("max-players").and_then(|s| s.parse().ok()) { cfg.max_players = v; }
        if let Some(v) = get("online-mode").and_then(parse_bool) { cfg.online_mode = v; }
        if let Some(v) = get("enforce-secure-profile").and_then(parse_bool) { cfg.enforce_secure_profile = v; }
        if let Some(v) = get("prevent-proxy-connections").and_then(parse_bool) { cfg.prevent_proxy_connections = v; }
        if let Some(v) = get("accepts-transfers").and_then(parse_bool) { cfg.accepts_transfers = v; }
        if let Some(v) = get("enable-status").and_then(parse_bool) { cfg.enable_status = v; }
        if let Some(v) = get("hide-online-players").and_then(parse_bool) { cfg.hide_online_players = v; }
        if let Some(v) = get("rate-limit").and_then(|s| s.parse().ok()) { cfg.rate_limit = v; }
        if let Some(v) = get("view-distance").and_then(|s| s.parse::<u8>().ok()) { cfg.view_distance = v.clamp(2, 32); }
        if let Some(v) = get("simulation-distance").and_then(|s| s.parse::<u8>().ok()) { cfg.simulation_distance = v.clamp(2, 32); }
        if let Some(v) = get("network-compression-threshold").and_then(|s| s.parse().ok()) { cfg.compression_threshold = v; }
        if let Some(v) = get("level-seed").filter(|s| !s.is_empty()) { cfg.seed = parse_vanilla_seed(v); }
        if let Some(v) = get("level-name").filter(|s| !s.is_empty()) { cfg.world_dir = v.to_string(); }
        if let Some(v) = get("gamemode") { cfg.gamemode = parse_gamemode(v); }
        if let Some(v) = get("difficulty") { cfg.difficulty = parse_difficulty(v); }
        if let Some(v) = get("spawn-protection").and_then(|s| s.parse().ok()) { cfg.spawn_protection = v; }
        if let Some(v) = get("op-permission-level").and_then(|s| s.parse::<u8>().ok()) { cfg.op_permission_level = v.min(4); }
        if let Some(v) = get("function-permission-level").and_then(|s| s.parse::<u8>().ok()) { cfg.function_permission_level = v.min(4); }
        if let Some(v) = get("enable-command-block").and_then(parse_bool) { cfg.enable_command_block = v; }
        if let Some(v) = get("broadcast-console-to-ops").and_then(parse_bool) { cfg.broadcast_console_to_ops = v; }
        if let Some(v) = get("broadcast-rcon-to-ops").and_then(parse_bool) { cfg.broadcast_rcon_to_ops = v; }
        if let Some(v) = get("white-list").and_then(parse_bool) { cfg.white_list = v; }
        if let Some(v) = get("enforce-whitelist").and_then(parse_bool) { cfg.enforce_whitelist = v; }
        if let Some(v) = get("player-idle-timeout").and_then(|s| s.parse().ok()) { cfg.player_idle_timeout = v; }
        if let Some(v) = get("resource-pack") { cfg.resource_pack = v.to_string(); }
        if let Some(v) = get("resource-pack-id") { cfg.resource_pack_id = v.to_string(); }
        if let Some(v) = get("resource-pack-sha1").filter(|s| !s.is_empty()) {
            cfg.resource_pack_sha1 = v.to_string();
        } else if let Some(v) = get("resource-pack-hash").filter(|s| !s.is_empty()) {
            cfg.resource_pack_sha1 = v.to_string();
        }
        if let Some(v) = get("require-resource-pack").and_then(parse_bool) { cfg.require_resource_pack = v; }
        if let Some(v) = get("resource-pack-prompt") { cfg.resource_pack_prompt = v.to_string(); }
        if let Some(v) = get("bug-report-link") { cfg.bug_report_link = v.to_string(); }
        if let Some(v) = get("enable-code-of-conduct").and_then(parse_bool) { cfg.enable_code_of_conduct = v; }
        if let Some(v) = get("enable-rcon").and_then(parse_bool) { cfg.enable_rcon = v; }
        if let Some(v) = get("rcon.port").and_then(|s| s.parse().ok()) { cfg.rcon_port = v; }
        if let Some(v) = get("rcon.password") { cfg.rcon_password = v.to_string(); }
        if let Some(v) = get("enable-query").and_then(parse_bool) { cfg.enable_query = v; }
        if let Some(v) = get("query.port").and_then(|s| s.parse().ok()) { cfg.query_port = v; }
        if let Some(v) = get("allow-flight").and_then(parse_bool) { cfg.allow_flight = v; }
        if let Some(v) = get("force-gamemode").and_then(parse_bool) { cfg.force_gamemode = v; }
        if let Some(v) = get("hardcore").and_then(parse_bool) { cfg.hardcore = v; }
        if let Some(v) = get("use-native-transport").and_then(parse_bool) { cfg.use_native_transport = v; }
        if let Some(v) = get("max-tick-time").and_then(|s| s.parse().ok()) { cfg.max_tick_time = v; }
        if let Some(v) = get("max-chained-neighbor-updates").and_then(|s| s.parse().ok()) { cfg.max_chained_neighbor_updates = v; }
        if let Some(v) = get("command-spam-threshold-seconds").and_then(|s| s.parse().ok()) { cfg.command_spam_threshold_seconds = v; }
        if let Some(v) = get("chat-spam-threshold-seconds").and_then(|s| s.parse().ok()) { cfg.chat_spam_threshold_seconds = v; }
        if let Some(v) = get("max-world-size").and_then(|s| s.parse::<i32>().ok()) { cfg.max_world_size = v.clamp(1, 29_999_984); }
        if let Some(v) = get("sync-chunk-writes").and_then(parse_bool) { cfg.sync_chunk_writes = v; }
        if let Some(v) = get("region-file-compression") { cfg.region_file_compression = v.to_string(); }
        if let Some(v) = get("enable-jmx-monitoring").and_then(parse_bool) { cfg.enable_jmx_monitoring = v; }
        if let Some(v) = get("entity-broadcast-range-percentage").and_then(|s| s.parse::<u32>().ok()) {
            cfg.entity_broadcast_range_percentage = v.clamp(10, 1000);
        }
        if let Some(v) = get("text-filtering-config") { cfg.text_filtering_config = v.to_string(); }
        if let Some(v) = get("text-filtering-version").and_then(|s| s.parse().ok()) { cfg.text_filtering_version = v; }
        if let Some(v) = get("status-heartbeat-interval").and_then(|s| s.parse().ok()) { cfg.status_heartbeat_interval = v; }
        if let Some(v) = get("log-ips").and_then(parse_bool) { cfg.log_ips = v; }
        if let Some(v) = get("pause-when-empty-seconds").and_then(|s| s.parse().ok()) { cfg.pause_when_empty_seconds = v; }
        if let Some(v) = get("level-type").filter(|s| !s.is_empty()) { cfg.level_type = v.to_ascii_lowercase(); }
        if let Some(v) = get("generator-settings").filter(|s| !s.is_empty()) { cfg.generator_settings = v.to_string(); }
        if let Some(v) = get("generate-structures").and_then(parse_bool) { cfg.generate_structures = v; }
        if let Some(v) = get("bonus-chest").and_then(parse_bool) { cfg.bonus_chest = v; }
        if let Some(v) = get("initial-enabled-packs") { cfg.initial_enabled_packs = split_csv(v); }
        if let Some(v) = get("initial-disabled-packs") { cfg.initial_disabled_packs = split_csv(v); }
        if let Some(v) = get("management-server-enabled").and_then(parse_bool) { cfg.management_server_enabled = v; }
        if let Some(v) = get("management-server-host") { cfg.management_server_host = v.to_string(); }
        if let Some(v) = get("management-server-port").and_then(|s| s.parse().ok()) { cfg.management_server_port = v; }
        if let Some(v) = get("management-server-secret") { cfg.management_server_secret = v.to_string(); }
        if let Some(v) = get("management-server-tls-enabled").and_then(parse_bool) { cfg.management_server_tls_enabled = v; }
        if let Some(v) = get("management-server-tls-keystore") { cfg.management_server_tls_keystore = v.to_string(); }
        if let Some(v) = get("management-server-tls-keystore-password") { cfg.management_server_tls_keystore_password = v.to_string(); }
        if let Some(v) = get("management-server-allowed-origins") { cfg.management_server_allowed_origins = v.to_string(); }
        cfg
    }

    /// Vanilla `DedicatedServerProperties` default values when loading `server.properties`.
    /// Note: Vanilla 26.3 `DedicatedServerProperties.java` defaults `white-list` to `true`.
    fn vanilla_properties_defaults() -> Self {
        Self {
            motd: "A Minecraft Server".into(),
            max_players: 20,
            simulation_distance: 10,
            white_list: true,
            ..Self::default()
        }
    }

    /// Serializes this [`Config`] to vanilla `server.properties` format.
    pub fn to_server_properties_string(&self) -> String {
        let mut map: BTreeMap<&'static str, String> = BTreeMap::new();
        let host = self.bind_host();
        let server_ip = if host == "0.0.0.0" { "" } else { host };
        map.insert("accepts-transfers", self.accepts_transfers.to_string());
        map.insert("allow-flight", self.allow_flight.to_string());
        map.insert("bonus-chest", self.bonus_chest.to_string());
        map.insert("broadcast-console-to-ops", self.broadcast_console_to_ops.to_string());
        map.insert("broadcast-rcon-to-ops", self.broadcast_rcon_to_ops.to_string());
        map.insert("bug-report-link", self.bug_report_link.clone());
        map.insert("chat-spam-threshold-seconds", self.chat_spam_threshold_seconds.to_string());
        map.insert("command-spam-threshold-seconds", self.command_spam_threshold_seconds.to_string());
        map.insert("difficulty", self.difficulty.clone());
        map.insert("enable-code-of-conduct", self.enable_code_of_conduct.to_string());
        map.insert("enable-command-block", self.enable_command_block.to_string());
        map.insert("enable-jmx-monitoring", self.enable_jmx_monitoring.to_string());
        map.insert("enable-query", self.enable_query.to_string());
        map.insert("enable-rcon", self.enable_rcon.to_string());
        map.insert("enable-status", self.enable_status.to_string());
        map.insert("enforce-secure-profile", self.enforce_secure_profile.to_string());
        map.insert("enforce-whitelist", self.enforce_whitelist.to_string());
        map.insert("entity-broadcast-range-percentage", self.entity_broadcast_range_percentage.to_string());
        map.insert("force-gamemode", self.force_gamemode.to_string());
        map.insert("function-permission-level", self.function_permission_level.to_string());
        map.insert("gamemode", self.gamemode.clone());
        map.insert("generate-structures", self.generate_structures.to_string());
        map.insert("generator-settings", self.generator_settings.clone());
        map.insert("hardcore", self.hardcore.to_string());
        map.insert("hide-online-players", self.hide_online_players.to_string());
        map.insert("initial-disabled-packs", self.initial_disabled_packs.join(","));
        map.insert("initial-enabled-packs", self.initial_enabled_packs.join(","));
        map.insert("level-name", self.world_dir.clone());
        map.insert("level-seed", self.seed.to_string());
        map.insert("level-type", self.level_type.clone());
        map.insert("log-ips", self.log_ips.to_string());
        map.insert("management-server-allowed-origins", self.management_server_allowed_origins.clone());
        map.insert("management-server-enabled", self.management_server_enabled.to_string());
        map.insert("management-server-host", self.management_server_host.clone());
        map.insert("management-server-port", self.management_server_port.to_string());
        map.insert("management-server-secret", self.management_server_secret.clone());
        map.insert("management-server-tls-enabled", self.management_server_tls_enabled.to_string());
        map.insert("management-server-tls-keystore", self.management_server_tls_keystore.clone());
        map.insert("management-server-tls-keystore-password", self.management_server_tls_keystore_password.clone());
        map.insert("max-chained-neighbor-updates", self.max_chained_neighbor_updates.to_string());
        map.insert("max-players", self.max_players.to_string());
        map.insert("max-tick-time", self.max_tick_time.to_string());
        map.insert("max-world-size", self.max_world_size.to_string());
        map.insert("motd", self.motd.clone());
        map.insert("network-compression-threshold", self.compression_threshold.to_string());
        map.insert("online-mode", self.online_mode.to_string());
        map.insert("op-permission-level", self.op_permission_level.to_string());
        map.insert("pause-when-empty-seconds", self.pause_when_empty_seconds.to_string());
        map.insert("player-idle-timeout", self.player_idle_timeout.to_string());
        map.insert("prevent-proxy-connections", self.prevent_proxy_connections.to_string());
        map.insert("query.port", self.query_port.to_string());
        map.insert("rate-limit", self.rate_limit.to_string());
        map.insert("rcon.password", self.rcon_password.clone());
        map.insert("rcon.port", self.rcon_port.to_string());
        map.insert("region-file-compression", self.region_file_compression.clone());
        map.insert("require-resource-pack", self.require_resource_pack.to_string());
        map.insert("resource-pack", self.resource_pack.clone());
        map.insert("resource-pack-id", self.resource_pack_id.clone());
        map.insert("resource-pack-prompt", self.resource_pack_prompt.clone());
        map.insert("resource-pack-sha1", self.resource_pack_sha1.clone());
        map.insert("server-ip", server_ip.to_string());
        map.insert("server-port", self.bind_port().to_string());
        map.insert("simulation-distance", self.simulation_distance.to_string());
        map.insert("spawn-protection", self.spawn_protection.to_string());
        map.insert("status-heartbeat-interval", self.status_heartbeat_interval.to_string());
        map.insert("sync-chunk-writes", self.sync_chunk_writes.to_string());
        map.insert("text-filtering-config", self.text_filtering_config.clone());
        map.insert("text-filtering-version", self.text_filtering_version.to_string());
        map.insert("use-native-transport", self.use_native_transport.to_string());
        map.insert("view-distance", self.view_distance.to_string());
        map.insert("white-list", self.white_list.to_string());

        let mut out = String::from("#Minecraft server properties\n");
        for (k, v) in map {
            out.push_str(k);
            out.push('=');
            out.push_str(&escape_java_property_value(&v));
            out.push('\n');
        }
        out
    }

    pub fn save_server_properties(&self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, self.to_server_properties_string())
    }

    /// Host IP portion of `bind` (e.g. `"0.0.0.0"` from `"0.0.0.0:25565"`).
    pub fn bind_host(&self) -> &str {
        self.bind
            .rsplit_once(':')
            .map(|(h, _)| h)
            .unwrap_or("0.0.0.0")
    }

    /// Port portion of `bind` (defaults to 25565).
    pub fn bind_port(&self) -> u16 {
        self.bind
            .rsplit_once(':')
            .and_then(|(_, p)| p.parse().ok())
            .unwrap_or(25565)
    }

    /// Clamped Vanilla `max-world-size` (`1..=29999984`).
    #[inline]
    pub fn clamped_max_world_size(&self) -> i32 {
        self.max_world_size.clamp(1, 29_999_984)
    }

    /// Clamped Vanilla `entity-broadcast-range-percentage` (`10..=1000`).
    #[inline]
    pub fn clamped_entity_broadcast_range_percentage(&self) -> u32 {
        self.entity_broadcast_range_percentage.clamp(10, 1000)
    }

    /// Vanilla 26.3 [`rine_data::flags::FeatureFlagSet`] derived from
    /// `initial_enabled_packs` minus `initial_disabled_packs`. Always includes `VANILLA`.
    pub fn enabled_feature_set(&self) -> rine_data::flags::FeatureFlagSet {
        use rine_data::flags::{FeatureFlagSet, FeatureFlags};
        let reg = FeatureFlags::registry();
        let enabled_norm: Vec<String> = self
            .initial_enabled_packs
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .collect();
        let disabled_norm: Vec<String> = self
            .initial_disabled_packs
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .collect();
        let enabled = reg.from_names(enabled_norm.iter().map(String::as_str), |_| {});
        let disabled = reg.from_names(disabled_norm.iter().map(String::as_str), |_| {});
        FeatureFlagSet::of(FeatureFlags::VANILLA).join(enabled.subtract(disabled))
    }

    /// Vanilla 26.3 enabled feature flags (`FeatureFlags.REGISTRY`), derived from
    /// `initial_enabled_packs` minus `initial_disabled_packs`. Always includes `"minecraft:vanilla"`.
    pub fn enabled_features(&self) -> Vec<String> {
        use rine_data::flags::FeatureFlags;
        let mut features: Vec<String> = FeatureFlags::wire_names(self.enabled_feature_set())
            .into_iter()
            .map(str::to_string)
            .collect();
        let is_disabled = |raw: &str| {
            let short = raw.strip_prefix("minecraft:").unwrap_or(raw);
            self.initial_disabled_packs.iter().any(|d| {
                let d = d.trim();
                d.eq_ignore_ascii_case(raw)
                    || d.eq_ignore_ascii_case(short)
                    || d.strip_prefix("minecraft:").is_some_and(|s| s.eq_ignore_ascii_case(short))
            })
        };
        for pack in &self.initial_enabled_packs {
            let trimmed = pack.trim();
            if trimmed.contains(':') && !is_disabled(trimmed) && !features.iter().any(|f| f == trimmed) {
                features.push(trimmed.to_string());
            }
        }
        features
    }
}

/// Vanilla `net.minecraft.server.Eula` (`eula.txt` check & default file generation).
pub struct Eula {
    agreed: bool,
}

impl Eula {
    pub const FILE_NAME: &'static str = "eula.txt";
    pub const EULA_URL: &'static str = "https://aka.ms/MinecraftEULA";

    /// Reads `path` for `eula=true`. If missing or unreadable, writes the vanilla
    /// `eula.txt` template with `eula=false` and returns `agreed = false`.
    pub fn load_or_create(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let props = parse_java_properties(&text);
                let agreed = props
                    .get("eula")
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
                Self { agreed }
            }
            Err(_) => {
                tracing::warn!("Failed to load {}", path.display());
                let body = format!(
                    "#By changing the setting below to TRUE you are indicating your agreement to our EULA ({}).\neula=false\n",
                    Self::EULA_URL
                );
                if let Err(e) = std::fs::write(path, body) {
                    tracing::warn!("Failed to save {}: {e}", path.display());
                }
                Self { agreed: false }
            }
        }
    }

    #[inline]
    pub fn has_agreed(&self) -> bool {
        self.agreed
    }
}

fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn split_csv(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

fn parse_difficulty(s: &str) -> String {
    match s.trim().to_ascii_lowercase().as_str() {
        "0" | "peaceful" => "peaceful".into(),
        "1" | "easy" => "easy".into(),
        "2" | "normal" => "normal".into(),
        "3" | "hard" => "hard".into(),
        _ => "easy".into(),
    }
}

fn parse_gamemode(s: &str) -> String {
    match s.trim().to_ascii_lowercase().as_str() {
        "0" | "survival" => "survival".into(),
        "1" | "creative" => "creative".into(),
        "2" | "adventure" => "adventure".into(),
        "3" | "spectator" => "spectator".into(),
        _ => "survival".into(),
    }
}

/// Vanilla `WorldOptions.parseSeed`: decimal `i64` or Java `String.hashCode()`.
fn parse_vanilla_seed(s: &str) -> i64 {
    let trimmed = s.trim();
    if let Ok(n) = trimmed.parse::<i64>() {
        return n;
    }
    let mut hash: i32 = 0;
    for u in trimmed.encode_utf16() {
        hash = hash.wrapping_mul(31).wrapping_add(u as i32);
    }
    hash as i64
}

/// Parses Java `.properties` files (`java.util.Properties.load` subset).
fn parse_java_properties(input: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for raw_line in input.lines() {
        let line = raw_line.trim_start();
        if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        let mut key = String::new();
        let mut chars = line.chars().peekable();
        let mut found_sep = false;
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    if let Some(esc) = unescape_char(&mut chars) {
                        key.push(esc);
                    }
                }
                '=' | ':' => {
                    found_sep = true;
                    break;
                }
                ' ' | '\t' | '\x0C' => {
                    while matches!(chars.peek(), Some(' ' | '\t' | '\x0C')) {
                        chars.next();
                    }
                    if matches!(chars.peek(), Some('=' | ':')) {
                        chars.next();
                    }
                    found_sep = true;
                    break;
                }
                _ => key.push(c),
            }
        }
        while matches!(chars.peek(), Some(' ' | '\t' | '\x0C')) {
            chars.next();
        }
        let mut val = String::new();
        if found_sep {
            while let Some(c) = chars.next() {
                if c == '\\' {
                    if let Some(esc) = unescape_char(&mut chars) {
                        val.push(esc);
                    }
                } else {
                    val.push(c);
                }
            }
        }
        if !key.is_empty() {
            out.insert(key, val);
        }
    }
    out
}

fn unescape_char(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<char> {
    match chars.next()? {
        't' => Some('\t'),
        'n' => Some('\n'),
        'r' => Some('\r'),
        'f' => Some('\x0C'),
        'u' => {
            let mut hex = String::with_capacity(4);
            for _ in 0..4 {
                hex.push(chars.next()?);
            }
            u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
        }
        other => Some(other),
    }
}

fn escape_java_property_value(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for (i, c) in v.chars().enumerate() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ' ' if i == 0 => out.push_str("\\ "),
            ':' => out.push_str("\\:"),
            '=' => out.push_str("\\="),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_properties_roundtrip_and_vanilla_fields() {
        let raw = r#"
#Minecraft server properties
server-ip=127.0.0.1
server-port=25610
motd=Hello\: World\nLine 2
max-players=50
online-mode=false
enforce-secure-profile=false
allow-flight=true
force-gamemode=true
hardcore=true
gamemode=1
difficulty=3
spawn-protection=24
pause-when-empty-seconds=120
max-tick-time=45000
chat-spam-threshold-seconds=15
command-spam-threshold-seconds=12
enable-code-of-conduct=true
level-type=minecraft\:flat
generate-structures=false
level-seed=hello
entity-broadcast-range-percentage=150
max-world-size=500000
initial-enabled-packs=vanilla,minecart_improvements
initial-disabled-packs=trade_rebalance
"#;
        let cfg = Config::from_server_properties_str(raw);
        assert_eq!(cfg.bind, "127.0.0.1:25610");
        assert_eq!(cfg.motd, "Hello: World\nLine 2");
        assert_eq!(cfg.max_players, 50);
        assert!(!cfg.online_mode);
        assert!(!cfg.enforce_secure_profile);
        assert!(cfg.allow_flight);
        assert!(cfg.force_gamemode);
        assert!(cfg.hardcore);
        assert_eq!(cfg.gamemode, "creative");
        assert_eq!(cfg.difficulty, "hard");
        assert_eq!(cfg.spawn_protection, 24);
        assert_eq!(cfg.pause_when_empty_seconds, 120);
        assert_eq!(cfg.max_tick_time, 45_000);
        assert_eq!(cfg.chat_spam_threshold_seconds, 15);
        assert_eq!(cfg.command_spam_threshold_seconds, 12);
        assert!(cfg.enable_code_of_conduct);
        assert_eq!(cfg.level_type, "minecraft:flat");
        assert!(!cfg.generate_structures);
        assert_eq!(cfg.seed, 99162322); // Java "hello".hashCode()
        assert_eq!(cfg.entity_broadcast_range_percentage, 150);
        assert_eq!(cfg.max_world_size, 500_000);
        assert_eq!(cfg.initial_enabled_packs, vec!["vanilla", "minecart_improvements"]);
        assert_eq!(cfg.initial_disabled_packs, vec!["trade_rebalance"]);

        // Write back and re-parse
        let serialized = cfg.to_server_properties_string();
        let reparsed = Config::from_server_properties_str(&serialized);
        assert_eq!(reparsed.bind, cfg.bind);
        assert_eq!(reparsed.motd, cfg.motd);
        assert_eq!(reparsed.spawn_protection, cfg.spawn_protection);
        assert_eq!(reparsed.hardcore, cfg.hardcore);
        assert_eq!(reparsed.level_type, cfg.level_type);
        assert_eq!(reparsed.pause_when_empty_seconds, cfg.pause_when_empty_seconds);
    }

    #[test]
    fn legacy_bool_spawn_protection_deserializes_from_toml() {
        let c_false: Config = toml::from_str("spawn_protection = false\n").unwrap();
        assert_eq!(c_false.spawn_protection, 0);
        let c_true: Config = toml::from_str("spawn_protection = true\n").unwrap();
        assert_eq!(c_true.spawn_protection, 16);
        let c_int: Config = toml::from_str("spawn_protection = 32\n").unwrap();
        assert_eq!(c_int.spawn_protection, 32);
    }

    #[test]
    fn eula_generates_default_file_and_reads_agreement() {
        let mut path = std::env::temp_dir();
        path.push(format!("rine_eula_test_{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&path);

        let first = Eula::load_or_create(&path);
        assert!(!first.has_agreed());
        let generated = std::fs::read_to_string(&path).expect("eula.txt generated");
        assert!(generated.contains("eula=false"));
        assert!(generated.contains(Eula::EULA_URL));

        std::fs::write(&path, "eula=true\n").unwrap();
        let second = Eula::load_or_create(&path);
        assert!(second.has_agreed());

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn enabled_features_respects_enabled_and_disabled_packs() {
        let mut cfg = Config::default();
        assert_eq!(cfg.enabled_features(), vec!["minecraft:vanilla"]);

        cfg.initial_enabled_packs = vec![
            "vanilla".into(),
            "minecart_improvements".into(),
            "redstone_experiments".into(),
            "trade_rebalance".into(),
        ];
        cfg.initial_disabled_packs = vec!["redstone_experiments".into()];
        assert_eq!(
            cfg.enabled_features(),
            vec![
                "minecraft:vanilla",
                "minecraft:trade_rebalance",
                "minecraft:minecart_improvements",
            ]
        );
        let set = cfg.enabled_feature_set();
        assert!(set.contains(rine_data::flags::FeatureFlags::VANILLA));
        assert!(set.contains(rine_data::flags::FeatureFlags::TRADE_REBALANCE));
        assert!(set.contains(rine_data::flags::FeatureFlags::MINECART_IMPROVEMENTS));
        assert!(!set.contains(rine_data::flags::FeatureFlags::REDSTONE_EXPERIMENTS));
    }

    #[test]
    fn vanilla_26_3_config_defaults_match_dedicated_server_properties() {
        let def = Config::default();
        assert_eq!(def.motd, "A Minecraft Server");
        assert_eq!(def.max_players, 20);
        assert_eq!(def.simulation_distance, 10);
        assert_eq!(def.spawn_protection, 16);
        assert_eq!(def.pause_when_empty_seconds, 60);
        assert_eq!(def.status_heartbeat_interval, 0);

        // Fresh server.properties with no keys uses DedicatedServerProperties defaults (white-list=true)
        let props_empty = Config::from_server_properties_str("");
        assert_eq!(props_empty.motd, "A Minecraft Server");
        assert_eq!(props_empty.max_players, 20);
        assert_eq!(props_empty.simulation_distance, 10);
        assert!(props_empty.white_list);

        let props_off = Config::from_server_properties_str("white-list=false\n");
        assert!(!props_off.white_list);
        assert!(!props_off.bonus_chest);

        let with_bonus = Config::from_server_properties_str(
            "bonus-chest=true\nmax-world-size=50000000\nentity-broadcast-range-percentage=5000\nmax-chained-neighbor-updates=42\ngenerate-structures=false\nmanagement-server-tls-keystore-password=s3cr3t\n",
        );
        assert!(with_bonus.bonus_chest);
        assert_eq!(with_bonus.clamped_max_world_size(), 29_999_984);
        assert_eq!(with_bonus.clamped_entity_broadcast_range_percentage(), 1000);
        assert_eq!(with_bonus.max_chained_neighbor_updates, 42);
        assert!(!with_bonus.generate_structures);
        assert_eq!(with_bonus.management_server_tls_keystore_password, "s3cr3t");
        let serialized = with_bonus.to_server_properties_string();
        assert!(serialized.contains("bonus-chest=true"));
        assert!(serialized.contains("management-server-tls-keystore-password=s3cr3t"));
    }
}
