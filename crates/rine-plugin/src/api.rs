//! Structured plugin domain types, JSON wire framing (with legacy `U+0001`
//! compatibility), synchronous world/player [`Query`] API, [`PluginScheduler`],
//! [`PermissionStore`], [`PluginConfig`], and [`PluginCommandSpec`].

use ahash::{AHashMap, AHashSet};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Legacy field separator shared with older `rine.api.Wire` jars (U+0001).
pub const LEGACY_SEP: char = '\u{1}';

/// Command execution origin (`org.bukkit.command.CommandSender`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CommandSender {
    Player { name: String, uuid: String, op_level: u8 },
    Console,
    CommandBlock { pos: [i32; 3] },
    Rcon,
}

impl CommandSender {
    pub fn name(&self) -> &str {
        match self {
            Self::Player { name, .. } => name,
            Self::Console => "CONSOLE",
            Self::CommandBlock { .. } => "@",
            Self::Rcon => "Rcon",
        }
    }

    pub fn op_level(&self) -> u8 {
        match self {
            Self::Player { op_level, .. } => *op_level,
            Self::Console | Self::Rcon => 4,
            Self::CommandBlock { .. } => 2,
        }
    }
}

/// Rich registration metadata for a plugin command (Brigadier subcommands,
/// aliases, permission node, minimum op level, and usage).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginCommandSpec {
    pub name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub subcommands: Vec<String>,
    #[serde(default)]
    pub permission: Option<String>,
    #[serde(default)]
    pub min_op_level: u8,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub usage: String,
}

impl PluginCommandSpec {
    pub fn simple(name: impl Into<String>) -> Self {
        let name = name.into();
        let usage = format!("/{name}");
        Self {
            name,
            aliases: Vec::new(),
            subcommands: Vec::new(),
            permission: None,
            min_op_level: 0,
            description: String::new(),
            usage,
        }
    }
}

/// Game -> plugins events. Queued by `PluginHost::post` and delivered in one batch per tick.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Join { name: String, uuid: String },
    Quit { name: String },
    /// Asynchronous notification, sent after the broadcast.
    Chat { name: String, message: String },
    /// A command executed by a player or console.
    Command { name: String, line: String },
    /// Rich command dispatch with explicit [`CommandSender`].
    CommandFrom { sender: CommandSender, line: String },
    BlockBreak { name: String, x: i32, y: i32, z: i32, block: String },
    BlockPlace { name: String, x: i32, y: i32, z: i32, block: String },
    Move { name: String, dim: String, from: [f64; 3], to: [f64; 3], yaw: f32, pitch: f32 },
    Interact { name: String, action: String, x: i32, y: i32, z: i32, item: String, hand: String },
    EntityDamage { entity_id: i32, entity_type: String, cause: String, amount: f32, attacker: Option<String> },
    EntityDeath { entity_id: i32, entity_type: String, killer: Option<String> },
    PlayerDeath { name: String, message: String, killer: Option<String> },
    InventoryClick { name: String, window_id: i32, slot: i16, button: i8, item: String },
    EntitySpawn { entity_id: i32, entity_type: String, dim: String, x: f64, y: f64, z: f64 },
    Explosion { dim: String, x: f64, y: f64, z: f64, radius: f32, block_count: usize },
    RedstoneChange { dim: String, x: i32, y: i32, z: i32, old_power: u8, new_power: u8 },
    ChunkLoad { dim: String, cx: i32, cz: i32, is_new: bool },
    ChunkUnload { dim: String, cx: i32, cz: i32 },
    WeatherChange { dim: String, raining: bool, thundering: bool },
    ServerTick { tick: u64 },
    CustomClickAction { name: String, action_id: String, payload_snbt: Option<String> },
    PlayerRespawn { name: String, dim: String, x: f64, y: f64, z: f64 },
    PlayerTeleport { name: String, from_dim: String, to_dim: String, x: f64, y: f64, z: f64, cause: String },
    PlayerDropItem { name: String, item: String, count: i32 },
    PlayerPickupItem { name: String, item: String, count: i32 },
    PlayerToggleSneak { name: String, sneaking: bool },
    PlayerToggleSprint { name: String, sprinting: bool },
    PlayerGameModeChange { name: String, gamemode: String },
    PlayerExpChange { name: String, amount: i32 },
    InventoryOpen { name: String, title: String, size: usize },
    InventoryClose { name: String, title: String },
    SignChange { name: String, dim: String, x: i32, y: i32, z: i32, lines: [String; 4] },
    ProjectileLaunch { entity_id: i32, entity_type: String, shooter: Option<String>, dim: String },
    ProjectileHit { entity_id: i32, entity_type: String, hit_entity: Option<i32>, hit_block: Option<[i32; 3]> },
    ServerListPing { address: String, motd: String, online: usize, max: usize },
    PluginMessage { player: String, channel: String, payload_b64: String },
    AsyncPlayerPreLogin { name: String, uuid: String, address: String },
    PlayerLogin { name: String, uuid: String, hostname: String, address: String },
    PlayerInteractEntity { name: String, entity_id: i32, entity_type: String, hand: String },
    EntityMount { entity_id: i32, vehicle_id: i32, entity_type: String, vehicle_type: String },
    EntityDismount { entity_id: i32, vehicle_id: i32, entity_type: String, vehicle_type: String },
    PlayerSwapHandItems { name: String, main_hand: String, off_hand: String },
    JoinRich { name: String, uuid: String, addr: String, locale: String, brand: String },
    BlockBreakIn { name: String, dim: String, x: i32, y: i32, z: i32, block: String },
    BlockPlaceIn { name: String, dim: String, x: i32, y: i32, z: i32, block: String },
    InventoryClickRich {
        name: String,
        window_id: i32,
        slot: i16,
        button: i8,
        mode: u8,
        item: String,
        count: i32,
        is_virtual: bool,
    },
    InventoryDrag {
        name: String,
        window_id: i32,
        slots: Vec<i16>,
        button: i8,
        item: String,
        count: i32,
    },
}

/// Plugins -> game actions. Applied by the game at the start of the next tick.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    Broadcast(String),
    /// Broadcast a rich Adventure / Vanilla JSON Text component without losing formatting.
    BroadcastComponent { text_json: String },
    Message { player: String, text: String },
    /// Send a rich Adventure / Vanilla JSON Text component to one player.
    MessageComponent { player: String, text_json: String },
    SetBlock { x: i32, y: i32, z: i32, block: String },
    SetBlockIn { dim: String, x: i32, y: i32, z: i32, block: String },
    Teleport { player: String, x: f64, y: f64, z: f64 },
    TeleportFull {
        player: String,
        dim: Option<String>,
        x: f64,
        y: f64,
        z: f64,
        yaw: Option<f32>,
        pitch: Option<f32>,
    },
    Give { player: String, item: String, count: i32 },
    GiveWithComponents {
        player: String,
        item: String,
        count: i32,
        components_snbt: Option<String>,
    },
    Kick { player: String, reason: String },
    RunCommand { player: String, line: String },
    RunConsoleCommand { line: String },
    DamageEntity { entity_id: i32, amount: f32, cause: String },
    SetPlayerHealth { player: String, health: f32, food: Option<i32> },
    PlaySound {
        player: Option<String>,
        dim: String,
        sound: String,
        x: f64,
        y: f64,
        z: f64,
        volume: f32,
        pitch: f32,
    },
    SpawnEntity {
        #[serde(default)]
        entity_id: Option<i32>,
        entity_type: String,
        dim: String,
        x: f64,
        y: f64,
        z: f64,
        nbt_snbt: Option<String>,
    },
    SetScore { holder: String, objective: String, score: i32 },
    SendTitle { player: String, title_json: String, subtitle_json: String, fade_in: i32, stay: i32, fade_out: i32 },
    SendActionBar { player: String, text_json: String },
    SetGameMode { player: String, gamemode: String },
    AddPotionEffect { player: String, effect: String, duration_ticks: i32, amplifier: u8, ambient: bool, particles: bool },
    ClearPotionEffects { player: String },
    SetPlayerExp { player: String, level: i32, progress: f32 },
    SetWorldTime { dim: String, time: i64 },
    SetWorldWeather { dim: String, raining: bool, thundering: bool, duration_ticks: i32 },
    RemoveEntity { entity_id: i32 },
    SetEntityVelocity { entity_id: i32, vx: f64, vy: f64, vz: f64 },
    SendPluginMessage { player: String, channel: String, payload_b64: String },
    SetInventorySlot { player: String, slot: usize, item: String, count: i32 },
    ClearInventory { player: String },
    ShowBossBar { id: String, player: String, title_json: String, progress: f32, color: String, style: String },
    HideBossBar { id: String, player: String },
    /// Raw uncompressed play packet (`[varint id][payload]`) injected by NMS/Netty plugins (ProtocolLib, Citizens, GrimAC).
    SendRawPacket { player: String, data: Vec<u8> },
    /// Synthetic inbound play packet injected into server handling (`ProtocolLib.receiveClientPacket`).
    InjectInboundPacket { player: String, data: Vec<u8> },
    /// Fast bulk 16x16x16 chunk section write (`[u16; 4096]` YZX layout) from FAWE / WorldEdit NMS adapter.
    SetChunkSection { dim: String, cx: i32, section_y: i32, cz: i32, states: Vec<u16>, notify_clients: bool },
    /// Fast bulk scatter block write (`coords[i] -> states[i]`) from FAWE / WorldEdit NMS adapter.
    SetBlocksBulk { dim: String, coords: Vec<[i32; 3]>, states: Vec<u16>, notify_clients: bool },
    /// Forces a chunk resend to viewers after NMS direct section edits.
    RefreshChunk { dim: String, cx: i32, cz: i32 },
    AddPassenger { vehicle_id: i32, passenger_id: i32 },
    RemovePassenger { vehicle_id: i32, passenger_id: i32 },
    EjectPassengers { entity_id: i32 },
    SetEntityFlags {
        entity_id: i32,
        #[serde(default)]
        no_gravity: Option<bool>,
        #[serde(default)]
        invisible: Option<bool>,
        #[serde(default)]
        invulnerable: Option<bool>,
        #[serde(default)]
        silent: Option<bool>,
        #[serde(default)]
        custom_name: Option<String>,
        #[serde(default)]
        custom_name_visible: Option<bool>,
    },
    SendBlockChange { player: String, x: i32, y: i32, z: i32, block: String },
    SpawnParticle {
        #[serde(default)]
        player: Option<String>,
        dim: String,
        particle: String,
        x: f64,
        y: f64,
        z: f64,
        count: i32,
        dx: f32,
        dy: f32,
        dz: f32,
        speed: f32,
    },
    ScoreboardObjective {
        #[serde(default)]
        player: Option<String>,
        name: String,
        mode: u8,
        #[serde(default)]
        display_json: String,
        #[serde(default)]
        display_slot: Option<i32>,
    },
    ScoreboardScore {
        #[serde(default)]
        player: Option<String>,
        holder: String,
        objective: String,
        #[serde(default)]
        score: Option<i32>,
    },
    SetInventorySlotComponents {
        player: String,
        slot: usize,
        item: String,
        count: i32,
        #[serde(default)]
        components_snbt: Option<String>,
    },
    SetPdcEntry {
        scope: String,
        key: String,
        #[serde(default)]
        value: Option<String>,
    },
    OpenVirtualInventory {
        player: String,
        rows: u8,
        title_json: String,
        #[serde(default)]
        slots: Vec<(usize, String, i32, Option<String>)>,
    },
    SetVirtualInventorySlot {
        player: String,
        slot: usize,
        item: String,
        count: i32,
        #[serde(default)]
        components_snbt: Option<String>,
    },
    CloseVirtualInventory {
        player: String,
    },
    ScoreboardTeam {
        #[serde(default)]
        player: Option<String>,
        name: String,
        mode: u8,
        #[serde(default)]
        display_json: String,
        #[serde(default)]
        prefix_json: String,
        #[serde(default)]
        suffix_json: String,
        #[serde(default)]
        nametag_visibility: String,
        #[serde(default)]
        collision_rule: String,
        #[serde(default)]
        color: String,
        #[serde(default)]
        friendly_flags: u8,
        #[serde(default)]
        members: Vec<String>,
    },
    /// Fast bulk 4x4x4 biome write (`[u8; 64]`, `(qy << 4) | (qz << 2) | qx`) from NMS `LevelChunkSection`.
    SetChunkBiomes {
        dim: String,
        cx: i32,
        section_y: i32,
        cz: i32,
        biomes: Vec<u8>,
        notify_clients: bool,
    },
    /// Fast bulk 2048-byte nibble light write from NMS `LevelLightEngine` / `DataLayer`.
    SetSectionLight {
        dim: String,
        cx: i32,
        section_y: i32,
        cz: i32,
        sky: bool,
        data: Vec<u8>,
        notify_clients: bool,
    },
    /// Triggers native Rust chunk relighting for a batch of `[cx, cz]` coordinates.
    RelightChunks {
        dim: String,
        chunks: Vec<[i32; 2]>,
        notify_clients: bool,
    },
    /// Updates live Rust `MobState` AI flags and target entity from NMS `Mob`.
    SetMobAiState {
        entity_id: i32,
        #[serde(default)]
        no_ai: Option<bool>,
        #[serde(default)]
        persistent: Option<bool>,
        #[serde(default)]
        aware: Option<bool>,
        #[serde(default)]
        target_eid: Option<i32>,
    },
    /// Mutates live Rust `MobState` `goals` or `targets` `GoalSelector`.
    MutateMobGoals {
        entity_id: i32,
        target_selector: bool,
        op: MobGoalOp,
    },
    /// Drives live Rust `MobState` `PathNavigation`, `MoveControl`, `LookControl`, and jump state.
    MobControl {
        entity_id: i32,
        #[serde(default)]
        move_to: Option<[f64; 4]>,
        #[serde(default)]
        look_at: Option<[f64; 3]>,
        #[serde(default)]
        jump: bool,
        #[serde(default)]
        stop_nav: bool,
    },
}

/// Mutation operation on a mob's `GoalSelector` / `targetSelector`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MobGoalOp {
    Clear,
    RemoveKind { kind: String },
    AddKind { priority: u8, kind: String, #[serde(default)] speed: Option<f64> },
    SetDisabledFlags { mask: u8 },
}

/// Direction of a Netty-intercepted play packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketDirection {
    Inbound,
    Outbound,
}

/// Result of passing a raw play packet through a player's virtual Netty pipeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PacketInterceptResult {
    /// Deliver the original packet unchanged.
    Allow,
    /// Drop the packet (cancelled by a Netty handler).
    Cancel,
    /// Deliver modified raw uncompressed packet bytes (`[varint id][payload]`).
    Replace(Vec<u8>),
}

/// Event kinds that the game may check synchronously (cancellable).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SyncKind {
    Chat,
    BlockBreak,
    BlockPlace,
    Command,
    Move,
    Interact,
    EntityDamage,
    InventoryClick,
    EntitySpawn,
    Explosion,
    WeatherChange,
    CustomClickAction,
    PlayerTeleport,
    PlayerDropItem,
    PlayerGameModeChange,
    InventoryOpen,
    SignChange,
    ProjectileLaunch,
    PlayerPreLogin,
    PlayerLogin,
    InteractEntity,
    PlayerToggleSneak,
    EntityMount,
    EntityDismount,
    PlayerSwapHandItems,
}

impl SyncKind {
    /// Bit in the 64-bit mask published by the plugin thread. Bits 0..=4 match `rine.host.Host.MASK_*`.
    #[inline]
    pub fn bit(self) -> u64 {
        match self {
            SyncKind::Chat => 1 << 0,
            SyncKind::BlockBreak => 1 << 1,
            SyncKind::BlockPlace => 1 << 2,
            SyncKind::Command => 1 << 3,
            SyncKind::Move => 1 << 4,
            SyncKind::Interact => 1 << 5,
            SyncKind::EntityDamage => 1 << 6,
            SyncKind::InventoryClick => 1 << 7,
            SyncKind::EntitySpawn => 1 << 8,
            SyncKind::Explosion => 1 << 9,
            SyncKind::WeatherChange => 1 << 10,
            SyncKind::CustomClickAction => 1 << 11,
            SyncKind::PlayerTeleport => 1 << 12,
            SyncKind::PlayerDropItem => 1 << 13,
            SyncKind::PlayerGameModeChange => 1 << 14,
            SyncKind::InventoryOpen => 1 << 15,
            SyncKind::SignChange => 1 << 16,
            SyncKind::ProjectileLaunch => 1 << 17,
            SyncKind::PlayerPreLogin => 1 << 18,
            SyncKind::PlayerLogin => 1 << 19,
            SyncKind::InteractEntity => 1 << 20,
            SyncKind::PlayerToggleSneak => 1 << 21,
            SyncKind::EntityMount => 1 << 22,
            SyncKind::EntityDismount => 1 << 23,
            SyncKind::PlayerSwapHandItems => 1 << 24,
        }
    }
}

/// Synchronous read-only queries plugins can issue against live `Game` state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "query", rename_all = "snake_case")]
pub enum Query {
    BlockAt { dim: String, x: i32, y: i32, z: i32 },
    PlayerState { name: String },
    PlayerInventory { name: String },
    EntitiesInRadius { dim: String, x: f64, y: f64, z: f64, radius: f64 },
    Score { holder: String, objective: String },
    WorldInfo { dim: String },
    HasPermission { subject: String, permission: String },
    ServerStats,
    ChunkLoaded { dim: String, cx: i32, cz: i32 },
    BiomeAt { dim: String, x: i32, y: i32, z: i32 },
    ServerInfo,
    GetPdc { scope: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntitySnapshot {
    pub entity_id: i32,
    pub entity_type: String,
    pub dim: String,
    pub pos: [f64; 3],
    pub health: Option<f32>,
}

/// Response returned for a [`Query`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum QueryResult {
    NotFound,
    Block { state: String },
    Player {
        #[serde(default)]
        eid: i32,
        name: String,
        uuid: String,
        dim: String,
        pos: [f64; 3],
        yaw: f32,
        pitch: f32,
        health: f32,
        food: i32,
        gamemode: u8,
        op_level: u8,
        held_item: String,
        #[serde(default)]
        addr: String,
        #[serde(default)]
        ping_ms: i32,
        #[serde(default)]
        locale: String,
        #[serde(default)]
        brand: String,
    },
    Inventory { slots: Vec<(usize, String, i32)> },
    Entities { entities: Vec<EntitySnapshot> },
    Score { value: Option<i32> },
    WorldInfo {
        tick: u64,
        day_time: i64,
        raining: bool,
        thundering: bool,
        online_players: usize,
        loaded_chunks: usize,
    },
    Bool { value: bool },
    Biome { name: String },
    ServerStats { tps: f32, mspt: f32, online: usize, max_players: usize, tick: u64 },
    ServerInfo { online_mode: bool, port: u16, motd: String, max_players: usize, tps: f32, mspt: f32 },
    Pdc { entries: Vec<(String, String)> },
}

// ---------------------------------------------------------------------------
// Structured JSON wire framing + legacy U+0001 backwards-compatibility
// ---------------------------------------------------------------------------

/// Encodes an [`Event`] as structured JSON (preserving full UTF-8, quotes,
/// newlines, and nested JSON Text components without delimiter collisions).
pub fn encode_event_json(e: &Event) -> String {
    serde_json::to_string(e).unwrap_or_else(|_| "{}".to_string())
}

/// Decodes a structured JSON [`Event`].
pub fn decode_event_json(s: &str) -> Option<Event> {
    serde_json::from_str(s).ok()
}

/// Encodes an [`Action`] as structured JSON.
pub fn encode_action_json(a: &Action) -> String {
    serde_json::to_string(a).unwrap_or_else(|_| "{}".to_string())
}

fn pack_legacy(fields: &[&str]) -> String {
    let mut out = String::new();
    for (i, f) in fields.iter().enumerate() {
        if i > 0 {
            out.push(LEGACY_SEP);
        }
        out.push_str(&f.replace(LEGACY_SEP, " "));
    }
    out
}

/// Encodes an [`Event`] for the embedded JVM host: uses legacy `U+0001` for the
/// 6 classic events understood by `rine-api.jar`, and structured JSON for all
/// extended events.
pub fn encode_event_for_jvm(e: &Event) -> String {
    match e {
        Event::Join { name, uuid } => pack_legacy(&["join", name, uuid]),
        Event::JoinRich { name, uuid, addr, locale, brand } => {
            pack_legacy(&["join", name, uuid, addr, locale, brand])
        }
        Event::Quit { name } => pack_legacy(&["quit", name]),
        Event::Chat { name, message } => pack_legacy(&["chat", name, message]),
        Event::Command { name, line } => pack_legacy(&["command", name, line]),
        Event::BlockBreak { name, x, y, z, block } => {
            pack_legacy(&["break", name, &x.to_string(), &y.to_string(), &z.to_string(), block])
        }
        Event::BlockBreakIn { name, dim, x, y, z, block } => {
            pack_legacy(&["break", name, &x.to_string(), &y.to_string(), &z.to_string(), block, dim])
        }
        Event::BlockPlace { name, x, y, z, block } => {
            pack_legacy(&["place", name, &x.to_string(), &y.to_string(), &z.to_string(), block])
        }
        Event::BlockPlaceIn { name, dim, x, y, z, block } => {
            pack_legacy(&["place", name, &x.to_string(), &y.to_string(), &z.to_string(), block, dim])
        }
        Event::InventoryClickRich { name, window_id, slot, button, mode, item, count, is_virtual } => {
            serde_json::json!({
                "event": "inventory_click",
                "name": name,
                "window_id": window_id,
                "slot": slot,
                "button": button,
                "mode": mode,
                "item": item,
                "count": count,
                "is_virtual": is_virtual,
            })
            .to_string()
        }
        other => encode_event_json(other),
    }
}

/// Decodes an [`Action`] from either structured JSON (`{...}`) or legacy
/// `U+0001`-delimited wire strings.
pub fn decode_action_wire(s: &str) -> Option<Action> {
    let trimmed = s.trim_start();
    if trimmed.starts_with('{') {
        if let Ok(a) = serde_json::from_str::<Action>(trimmed) {
            return Some(a);
        }
    }
    let f: Vec<&str> = s.split(LEGACY_SEP).collect();
    let action = match f.as_slice() {
        ["broadcast", text] => Action::Broadcast((*text).to_owned()),
        ["broadcast_json", text_json] => Action::BroadcastComponent { text_json: (*text_json).to_owned() },
        ["message", player, text] => Action::Message {
            player: (*player).to_owned(),
            text: (*text).to_owned(),
        },
        ["message_json", player, text_json] => Action::MessageComponent {
            player: (*player).to_owned(),
            text_json: (*text_json).to_owned(),
        },
        ["setblock", x, y, z, block] => Action::SetBlock {
            x: x.parse().ok()?,
            y: y.parse().ok()?,
            z: z.parse().ok()?,
            block: (*block).to_owned(),
        },
        ["teleport", player, x, y, z] => Action::Teleport {
            player: (*player).to_owned(),
            x: x.parse().ok()?,
            y: y.parse().ok()?,
            z: z.parse().ok()?,
        },
        ["give", player, item, count] => Action::Give {
            player: (*player).to_owned(),
            item: (*item).to_owned(),
            count: count.parse().ok()?,
        },
        ["kick", player, reason] => Action::Kick {
            player: (*player).to_owned(),
            reason: (*reason).to_owned(),
        },
        ["runcommand", player, line] => Action::RunCommand {
            player: (*player).to_owned(),
            line: (*line).to_owned(),
        },
        ["runconsole", line] => Action::RunConsoleCommand { line: (*line).to_owned() },
        _ => return None,
    };
    Some(action)
}

// ---------------------------------------------------------------------------
// BukkitScheduler equivalent (`PluginScheduler`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ScheduledTask {
    id: u64,
    plugin: String,
    next_tick: u64,
    period: Option<u64>,
    actions: Vec<Action>,
}

/// Tick-driven scheduler supporting `run_task`, `run_task_later`,
/// `run_task_timer`, `cancel`, and `cancel_plugin`.
#[derive(Default)]
pub struct PluginScheduler {
    next_id: u64,
    tasks: Vec<ScheduledTask>,
}

impl PluginScheduler {
    pub fn run_task(&mut self, plugin: impl Into<String>, current_tick: u64, actions: Vec<Action>) -> u64 {
        self.run_task_later(plugin, current_tick, 0, actions)
    }

    pub fn run_task_later(
        &mut self,
        plugin: impl Into<String>,
        current_tick: u64,
        delay_ticks: u64,
        actions: Vec<Action>,
    ) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.tasks.push(ScheduledTask {
            id,
            plugin: plugin.into(),
            next_tick: current_tick.saturating_add(delay_ticks),
            period: None,
            actions,
        });
        id
    }

    pub fn run_task_timer(
        &mut self,
        plugin: impl Into<String>,
        current_tick: u64,
        delay_ticks: u64,
        period_ticks: u64,
        actions: Vec<Action>,
    ) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.tasks.push(ScheduledTask {
            id,
            plugin: plugin.into(),
            next_tick: current_tick.saturating_add(delay_ticks),
            period: Some(period_ticks.max(1)),
            actions,
        });
        id
    }

    pub fn cancel(&mut self, task_id: u64) -> bool {
        let before = self.tasks.len();
        self.tasks.retain(|t| t.id != task_id);
        self.tasks.len() != before
    }

    pub fn cancel_plugin(&mut self, plugin: &str) {
        self.tasks.retain(|t| t.plugin != plugin);
    }

    pub fn cancel_all(&mut self) {
        self.tasks.clear();
    }

    pub fn pending_count(&self) -> usize {
        self.tasks.len()
    }

    /// Advances the scheduler to `current_tick`, returning actions due on this tick.
    pub fn tick(&mut self, current_tick: u64) -> Vec<Action> {
        let mut out = Vec::new();
        let mut idx = 0usize;
        while idx < self.tasks.len() {
            if self.tasks[idx].next_tick <= current_tick {
                out.extend(self.tasks[idx].actions.iter().cloned());
                if let Some(period) = self.tasks[idx].period {
                    self.tasks[idx].next_tick = current_tick.saturating_add(period);
                    idx += 1;
                } else {
                    self.tasks.swap_remove(idx);
                }
            } else {
                idx += 1;
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Permission / Permissible store
// ---------------------------------------------------------------------------

/// Default policy for a permission node (`PermissionDefault`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDefault {
    True,
    False,
    Op,
    NotOp,
}

/// Hierarchical permission store supporting explicit grants, negations,
/// wildcard nodes (`plugin.*`, `*`), groups, and [`PermissionDefault`].
#[derive(Default)]
pub struct PermissionStore {
    defaults: AHashMap<String, PermissionDefault>,
    subject_perms: AHashMap<String, AHashMap<String, bool>>,
    subject_groups: AHashMap<String, AHashSet<String>>,
    group_perms: AHashMap<String, AHashMap<String, bool>>,
}

impl PermissionStore {
    pub fn register_default(&mut self, node: impl Into<String>, def: PermissionDefault) {
        self.defaults.insert(node.into().to_ascii_lowercase(), def);
    }

    pub fn set_permission(&mut self, subject: impl Into<String>, node: impl Into<String>, value: bool) {
        self.subject_perms
            .entry(subject.into().to_ascii_lowercase())
            .or_default()
            .insert(node.into().to_ascii_lowercase(), value);
    }

    pub fn set_group_permission(&mut self, group: impl Into<String>, node: impl Into<String>, value: bool) {
        self.group_perms
            .entry(group.into().to_ascii_lowercase())
            .or_default()
            .insert(node.into().to_ascii_lowercase(), value);
    }

    pub fn add_to_group(&mut self, subject: impl Into<String>, group: impl Into<String>) {
        self.subject_groups
            .entry(subject.into().to_ascii_lowercase())
            .or_default()
            .insert(group.into().to_ascii_lowercase());
    }

    fn lookup_map(map: &AHashMap<String, bool>, node: &str) -> Option<bool> {
        if let Some(&v) = map.get(node) {
            return Some(v);
        }
        // Check hierarchical wildcards `a.b.*`, `a.*`, `*`
        let mut prefix = node;
        while let Some(dot) = prefix.rfind('.') {
            prefix = &prefix[..dot];
            if let Some(&v) = map.get(&format!("{prefix}.*")) {
                return Some(v);
            }
        }
        map.get("*").copied()
    }

    pub fn has_permission(&self, subject: &str, is_op: bool, node: &str) -> bool {
        self.has_permission_with_default(subject, is_op, 0, node)
    }

    pub fn has_permission_with_default(
        &self,
        subject: &str,
        is_op: bool,
        default_kind: u8,
        node: &str,
    ) -> bool {
        let subj = subject.to_ascii_lowercase();
        let norm = node.to_ascii_lowercase();
        if let Some(map) = self.subject_perms.get(&subj) {
            if let Some(v) = Self::lookup_map(map, &norm) {
                return v;
            }
        }
        if let Some(groups) = self.subject_groups.get(&subj) {
            for g in groups {
                if let Some(map) = self.group_perms.get(g) {
                    if let Some(v) = Self::lookup_map(map, &norm) {
                        return v;
                    }
                }
            }
        }
        let def = if let Some(&d) = self.defaults.get(&norm) {
            d
        } else {
            match default_kind {
                1 => PermissionDefault::True,
                2 => PermissionDefault::False,
                4 => PermissionDefault::NotOp,
                _ => PermissionDefault::Op,
            }
        };
        match def {
            PermissionDefault::True => true,
            PermissionDefault::False => false,
            PermissionDefault::Op => is_op,
            PermissionDefault::NotOp => !is_op,
        }
    }
}

// ---------------------------------------------------------------------------
// PluginConfig (`config.yml` YAML-subset load/save with dot-path access)
// ---------------------------------------------------------------------------

/// Lightweight Bukkit-compatible `FileConfiguration` (`config.yml`) with
/// nested section dot-path keys (`"database.port"`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginConfig {
    values: BTreeMap<String, String>,
    path: Option<PathBuf>,
}

impl PluginConfig {
    pub fn load(path: &Path) -> std::io::Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        let mut cfg = Self::parse_yaml(&text);
        cfg.path = Some(path.to_path_buf());
        Ok(cfg)
    }

    pub fn parse_yaml(text: &str) -> Self {
        let mut values = BTreeMap::new();
        let mut stack: Vec<(usize, String)> = Vec::new();
        for raw in text.lines() {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let indent = raw.bytes().take_while(|&b| b == b' ' || b == b'\t').count();
            let Some((k_raw, v_raw)) = trimmed.split_once(':') else { continue };
            let key = k_raw.trim();
            let val = v_raw.trim();
            while stack.last().is_some_and(|(ind, _)| *ind >= indent) {
                stack.pop();
            }
            let full_key = if stack.is_empty() {
                key.to_string()
            } else {
                let prefix: Vec<&str> = stack.iter().map(|(_, s)| s.as_str()).collect();
                format!("{}.{key}", prefix.join("."))
            };
            if val.is_empty() {
                stack.push((indent, key.to_string()));
            } else {
                let unquoted = val
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .or_else(|| val.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                    .unwrap_or(val);
                values.insert(full_key, unquoted.to_string());
            }
        }
        Self { values, path: None }
    }

    pub fn get_str(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    pub fn get_i64(&self, key: &str) -> Option<i64> {
        self.get_str(key)?.parse().ok()
    }

    pub fn get_bool(&self, key: &str) -> Option<bool> {
        match self.get_str(key)?.to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" => Some(true),
            "false" | "no" | "0" => Some(false),
            _ => None,
        }
    }

    pub fn set(&mut self, key: impl Into<String>, value: impl ToString) {
        self.values.insert(key.into(), value.to_string());
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = &self.path else { return Ok(()) };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out = String::new();
        for (k, v) in &self.values {
            out.push_str(&format!("{k}: \"{v}\"\n"));
        }
        std::fs::write(path, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_wire_preserves_text_components_and_legacy_fallback_works() {
        let comp = r#"{"text":"Hello","color":"gold","bold":true,"extra":[{"text":" world"}]}"#;
        let act = Action::BroadcastComponent { text_json: comp.to_string() };
        let encoded = encode_action_json(&act);
        assert_eq!(decode_action_wire(&encoded), Some(act));

        let legacy = format!("message{LEGACY_SEP}Steve{LEGACY_SEP}Hi there");
        assert_eq!(
            decode_action_wire(&legacy),
            Some(Action::Message { player: "Steve".into(), text: "Hi there".into() })
        );

        let ev = Event::CustomClickAction {
            name: "Alex".into(),
            action_id: "demo:confirm".into(),
            payload_snbt: Some("{ok:1b}".into()),
        };
        let jev = encode_event_json(&ev);
        assert_eq!(decode_event_json(&jev), Some(ev));
    }

    #[test]
    fn scheduler_permissions_and_config_work() {
        let mut sched = PluginScheduler::default();
        let once = sched.run_task_later("demo", 10, 5, vec![Action::Broadcast("once".into())]);
        let rep = sched.run_task_timer("demo", 10, 2, 3, vec![Action::Broadcast("tick".into())]);
        assert!(once != rep);
        assert!(sched.tick(11).is_empty());
        assert_eq!(sched.tick(12).len(), 1);
        assert_eq!(sched.tick(15).len(), 2);
        assert!(sched.cancel(rep));
        assert!(sched.tick(18).is_empty());

        let mut perms = PermissionStore::default();
        perms.register_default("demo.use", PermissionDefault::NotOp);
        perms.set_group_permission("vip", "demo.fly.*", true);
        perms.add_to_group("Alice", "vip");
        perms.set_permission("Alice", "demo.fly.nether", false);
        assert!(perms.has_permission("Alice", false, "demo.use"));
        assert!(perms.has_permission("Alice", false, "demo.fly.overworld"));
        assert!(!perms.has_permission("Alice", false, "demo.fly.nether"));
        assert!(!perms.has_permission("Bob", false, "demo.admin"));
        assert!(perms.has_permission("Bob", true, "demo.admin"));

        let cfg = PluginConfig::parse_yaml("server:\n  motd: \"Rine 26.3\"\n  max_players: 42\n  hardcore: true\n");
        assert_eq!(cfg.get_str("server.motd"), Some("Rine 26.3"));
        assert_eq!(cfg.get_i64("server.max_players"), Some(42));
        assert_eq!(cfg.get_bool("server.hardcore"), Some(true));
    }

    #[test]
    fn has_permission_with_default_precedence() {
        let mut perms = PermissionStore::default();
        perms.set_permission("Tester", "paperdemo.use", false);
        assert!(!perms.has_permission_with_default("Tester", false, 1, "paperdemo.use"));
        assert!(!perms.has_permission_with_default("Tester", true, 1, "paperdemo.use"));

        perms.register_default("demo.notop", PermissionDefault::NotOp);
        assert!(perms.has_permission_with_default("Other", false, 4, "demo.notop"));
        assert!(!perms.has_permission_with_default("Other", true, 4, "demo.notop"));

        assert!(!perms.has_permission_with_default("Other", true, 2, "demo.disabled"));
        assert!(perms.has_permission_with_default("Other", false, 1, "demo.everyone"));
        assert!(perms.has_permission_with_default("Other", false, 4, "demo.java_notop"));
        assert!(!perms.has_permission_with_default("Other", true, 4, "demo.java_notop"));
        assert!(perms.has_permission_with_default("Other", true, 3, "demo.op_only"));
        assert!(!perms.has_permission_with_default("Other", false, 3, "demo.op_only"));
    }

    #[test]
    fn milestone_5b_events_and_sync_bits_roundtrip() {
        let events = [
            Event::AsyncPlayerPreLogin {
                name: "Steve".into(),
                uuid: "00000000-0000-0000-0000-000000000001".into(),
                address: "127.0.0.1".into(),
            },
            Event::PlayerLogin {
                name: "Steve".into(),
                uuid: "00000000-0000-0000-0000-000000000001".into(),
                hostname: "play.example.com".into(),
                address: "127.0.0.1".into(),
            },
            Event::Interact {
                name: "Steve".into(),
                action: "right_click_block".into(),
                x: 1,
                y: 64,
                z: 2,
                item: "minecraft:stick".into(),
                hand: "main_hand".into(),
            },
            Event::PlayerInteractEntity {
                name: "Steve".into(),
                entity_id: 42,
                entity_type: "minecraft:villager".into(),
                hand: "main_hand".into(),
            },
            Event::PlayerTeleport {
                name: "Steve".into(),
                from_dim: "minecraft:overworld".into(),
                to_dim: "minecraft:the_nether".into(),
                x: 10.0,
                y: 70.0,
                z: -5.0,
                cause: "plugin".into(),
            },
            Event::PlayerRespawn {
                name: "Steve".into(),
                dim: "minecraft:overworld".into(),
                x: 0.0,
                y: 64.0,
                z: 0.0,
            },
            Event::InventoryOpen { name: "Steve".into(), title: "Chest".into(), size: 27 },
            Event::InventoryClose { name: "Steve".into(), title: "Chest".into() },
        ];
        for ev in &events {
            let encoded = encode_event_for_jvm(ev);
            assert!(encoded.starts_with('{'), "extended event must serialize as JSON: {encoded}");
            assert_eq!(decode_event_json(&encoded).as_ref(), Some(ev));
        }
        assert_eq!(SyncKind::PlayerPreLogin.bit(), 1 << 18);
        assert_eq!(SyncKind::PlayerLogin.bit(), 1 << 19);
        assert_eq!(SyncKind::InteractEntity.bit(), 1 << 20);
        assert_eq!(SyncKind::PlayerTeleport.bit(), 1 << 12);
        assert_eq!(SyncKind::InventoryOpen.bit(), 1 << 15);
    }
}
