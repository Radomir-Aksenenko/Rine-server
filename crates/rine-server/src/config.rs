use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    #[default]
    None,
    Velocity,
    BungeeCord,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub bind: String,
    pub motd: String,
    pub max_players: u32,
    /// Vanilla `online-mode`: RSA/AES-CFB8 encryption + Mojang session authentication + skins.
    pub online_mode: bool,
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
    /// Vanilla `hide-online-players`: omit player sample from status pings.
    pub hide_online_players: bool,
    /// Vanilla `rate-limit`: max packets/sec per client in play (0 = disabled).
    pub rate_limit: u32,
    pub view_distance: u8,
    pub simulation_distance: u8,
    pub compression_threshold: i32,
    pub seed: i64,
    pub world_dir: String,
    pub gamemode: String,
    pub spawn_protection: bool,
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
    /// Optional prompt text shown on the client (`resource-pack-prompt`).
    pub resource_pack_prompt: String,
    /// Optional bug report URL (`bug-report-link`, sent via `server_links`).
    pub bug_report_link: String,
    /// Optional code of conduct text (`code_of_conduct`, sent in configuration).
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
    /// New chunks get vanilla carvers and vegetation from `rine-worldgen`
    /// (about 14 ms per chunk in release, as fast as the legacy generator).
    /// Chunks generated before keep their terrain; `false` restores the legacy
    /// generator.
    pub vanilla_vegetation: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bind: "0.0.0.0:25565".into(),
            motd: "Rine: сервер нового поколения".into(),
            max_players: 10000,
            online_mode: true,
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
            simulation_distance: 8,
            compression_threshold: 256,
            seed: 0x5EED_2026,
            world_dir: "world".into(),
            gamemode: "survival".into(),
            spawn_protection: false,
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
            bug_report_link: String::new(),
            code_of_conduct: String::new(),
            enable_rcon: false,
            rcon_port: 25575,
            rcon_password: String::new(),
            enable_query: false,
            query_port: 25565,
            vanilla_vegetation: true,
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
}
