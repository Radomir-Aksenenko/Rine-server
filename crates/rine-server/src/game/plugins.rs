//! Glue between the game loop and the JVM plugin host.
//!
//! Events are posted without blocking; the host ships them to the plugin
//! thread in one batch per tick. Synchronous (cancellable) calls happen only
//! for event kinds some plugin actually subscribed to.
//! Supports rich JSON Text components, full world/entity/player actions,
//! synchronous read [`Query`] execution, `TabCompleter`, `PluginScheduler`,
//! `PermissionStore`, and dynamic hot-reload.

use super::Game;
use crate::stack::Stack;
use ahash::AHashMap;
use base64::Engine as _;
use rine_plugin::{Action, EntitySnapshot, Event, PluginHost, Query, QueryResult, SyncKind};
use rine_protocol::frame::packet;
use rine_protocol::text::Text;
use rine_protocol::{BlockPos, Writer};
use rine_world::{ChunkPos, DimensionId};
use std::sync::{Arc, OnceLock};

const C_BOSS_EVENT: i32 = 9;
const C_SET_SUBTITLE_TEXT: i32 = 114;
const C_SET_TITLE_TEXT: i32 = 116;
const C_SET_TITLES_ANIMATION: i32 = 117;

struct ChunkSnap {
    version: u64,
    min_section_y: i32,
    sections: Vec<(u16, Option<Arc<[u16; 4096]>>)>,
    biomes: Vec<[u8; 64]>,
}

struct PlayerSnap {
    eid: i32,
    name: String,
    uuid: String,
    dim: DimensionId,
    pos: [f64; 3],
    yaw: f32,
    pitch: f32,
    health: f32,
    food: i32,
    gamemode: u8,
    op_level: u8,
    held_item: String,
    inventory: Vec<(usize, String, i32)>,
}

#[derive(Default)]
struct PluginSnapshot {
    worlds: [AHashMap<ChunkPos, ChunkSnap>; 3],
    players: Vec<PlayerSnap>,
    entities: Vec<EntitySnapshot>,
    tick: u64,
    day_time: i64,
    raining: bool,
    thundering: bool,
    tps: f32,
    mspt: f32,
    max_players: usize,
    online_mode: bool,
    port: u16,
    motd: String,
    pdc: AHashMap<String, AHashMap<String, String>>,
    eid_aliases: AHashMap<i32, i32>,
}

#[inline]
fn resolve_eid(id: i32) -> i32 {
    if id < 0 { shared_snapshot().read().eid_aliases.get(&id).copied().unwrap_or(id) } else { id }
}

fn shared_snapshot() -> &'static Arc<parking_lot::RwLock<PluginSnapshot>> {
    static SNAP: OnceLock<Arc<parking_lot::RwLock<PluginSnapshot>>> = OnceLock::new();
    SNAP.get_or_init(|| Arc::new(parking_lot::RwLock::new(PluginSnapshot::default())))
}

#[inline]
fn dim_idx(d: DimensionId) -> usize {
    match d {
        DimensionId::Overworld => 0,
        DimensionId::Nether => 1,
        DimensionId::End => 2,
    }
}

fn sync_snapshot_parts(
    worlds: [&super::world::World; 3],
    players: &[Option<super::player::Player>],
    ops: &[String],
    entities: &[super::entity::Ent],
    tick: u64,
    day_time: i64,
    raining: bool,
    thundering: bool,
    tps: f32,
    mspt: f32,
    max_players: usize,
    online_mode: bool,
    port: u16,
    motd: &str,
) {
    let mut snap = shared_snapshot().write();
    snap.online_mode = online_mode;
    snap.port = port;
    if snap.motd != motd {
        snap.motd.clear();
        snap.motd.push_str(motd);
    }
    for (di, w) in worlds.iter().enumerate() {
        let map = &mut snap.worlds[di];
        if map.len() > w.chunks.len() {
            map.retain(|cp, _| w.chunks.contains_key(cp));
        }
        for (&cp, slot) in &w.chunks {
            let ver = slot.chunk.version;
            let unchanged = map.get(&cp).is_some_and(|c| c.version == ver);
            if unchanged {
                continue;
            }
            let min_sy = slot.chunk.min_section_y();
            let entry = map.entry(cp).or_insert_with(|| ChunkSnap {
                version: ver,
                min_section_y: min_sy,
                sections: Vec::with_capacity(slot.chunk.sections.len()),
                biomes: Vec::with_capacity(slot.chunk.sections.len()),
            });
            entry.version = ver;
            entry.min_section_y = min_sy;
            entry.sections.clear();
            entry.biomes.clear();
            for sec in &slot.chunk.sections {
                entry.sections.push((sec.single, sec.blocks.clone()));
                entry.biomes.push(sec.biomes);
            }
        }
    }
    snap.tick = tick;
    snap.day_time = day_time;
    snap.raining = raining;
    snap.thundering = thundering;
    snap.tps = tps;
    snap.mspt = mspt;
    snap.max_players = max_players;

    let items = &rine_data::get().items;
    snap.players.clear();
    for p in players.iter().flatten() {
        let held = p.inv.hotbar(p.held);
        let held_item = if held.is_empty() {
            "minecraft:air".to_string()
        } else {
            items.get(held.item).map(|i| i.name.clone()).unwrap_or_else(|| "minecraft:air".to_string())
        };
        let mut inventory = Vec::new();
        for (idx, s) in p.inv.slots.iter().enumerate() {
            if !s.is_empty() {
                let id = items.get(s.item).map(|i| i.name.clone()).unwrap_or_else(|| "minecraft:air".to_string());
                inventory.push((idx, id, s.count));
            }
        }
        let op_level = if ops.iter().any(|o| o.eq_ignore_ascii_case(&p.name)) { 4 } else { 0 };
        snap.players.push(PlayerSnap {
            eid: p.eid,
            name: p.name.clone(),
            uuid: p.uuid.to_string(),
            dim: p.dim,
            pos: p.pos,
            yaw: p.yaw,
            pitch: p.pitch,
            health: p.health,
            food: p.food,
            gamemode: p.gamemode,
            op_level,
            held_item,
            inventory,
        });
    }

    let ent_list = &rine_data::get().entities.list;
    snap.entities.clear();
    for e in entities {
        if e.removed {
            continue;
        }
        let name = ent_list.get(e.ty as usize).map_or("pig", |et| et.name.as_str());
        let hp = match &e.kind {
            super::entity::Kind::Mob(m) => Some(m.health),
            _ => None,
        };
        snap.entities.push(EntitySnapshot {
            entity_id: e.eid,
            entity_type: format!("minecraft:{name}"),
            dim: e.dim.key().to_string(),
            pos: e.pos,
            health: hp,
        });
    }
}

fn query_from_snapshot(snap: &PluginSnapshot, q: Query) -> QueryResult {
    match q {
        Query::BlockAt { dim, x, y, z } => {
            let di = dim_idx(parse_dim(&dim));
            let cp = ChunkPos::of_block(x, z);
            let st = snap.worlds[di].get(&cp).map_or(0, |c| {
                let idx_sec = (y >> 4) - c.min_section_y;
                if idx_sec < 0 || (idx_sec as usize) >= c.sections.len() {
                    return 0;
                }
                let (single, ref blocks) = c.sections[idx_sec as usize];
                match blocks {
                    Some(arr) => arr[rine_world::chunk::idx((x & 15) as usize, (y & 15) as usize, (z & 15) as usize)],
                    None => single,
                }
            });
            QueryResult::Block { state: block_name(st) }
        }
        Query::ChunkLoaded { dim, cx, cz } => {
            let di = dim_idx(parse_dim(&dim));
            QueryResult::Bool { value: snap.worlds[di].contains_key(&ChunkPos::new(cx, cz)) }
        }
        Query::BiomeAt { dim, x, y, z } => {
            let d = parse_dim(&dim);
            let di = dim_idx(d);
            let cp = ChunkPos::of_block(x, z);
            let bid = snap.worlds[di].get(&cp).and_then(|c| {
                let idx_sec = (y >> 4) - c.min_section_y;
                if idx_sec < 0 || (idx_sec as usize) >= c.biomes.len() {
                    return None;
                }
                let qx = ((x & 15) >> 2) as usize;
                let qy = ((y & 15) >> 2) as usize;
                let qz = ((z & 15) >> 2) as usize;
                Some(c.biomes[idx_sec as usize][qy * 16 + qz * 4 + qx])
            });
            let name = bid
                .and_then(|id| rine_data::get().registries.synced("minecraft:worldgen/biome").name(id as u32))
                .map(|s| s.to_string())
                .unwrap_or_else(|| match d {
                    DimensionId::Nether => "minecraft:nether_wastes".to_string(),
                    DimensionId::End => "minecraft:the_end".to_string(),
                    DimensionId::Overworld => "minecraft:plains".to_string(),
                });
            QueryResult::Biome { name }
        }
        Query::PlayerState { name } => {
            let Some(p) = snap.players.iter().find(|p| p.name.eq_ignore_ascii_case(&name)) else {
                return QueryResult::NotFound;
            };
            QueryResult::Player {
                eid: p.eid,
                name: p.name.clone(),
                uuid: p.uuid.clone(),
                dim: p.dim.key().to_string(),
                pos: p.pos,
                yaw: p.yaw,
                pitch: p.pitch,
                health: p.health,
                food: p.food,
                gamemode: p.gamemode,
                op_level: p.op_level,
                held_item: p.held_item.clone(),
            }
        }
        Query::PlayerInventory { name } => {
            let Some(p) = snap.players.iter().find(|p| p.name.eq_ignore_ascii_case(&name)) else {
                return QueryResult::NotFound;
            };
            QueryResult::Inventory { slots: p.inventory.clone() }
        }
        Query::EntitiesInRadius { dim, x, y, z, radius } => {
            let d = parse_dim(&dim);
            let d_key = d.key();
            let r2 = radius * radius;
            let mut entities = Vec::new();
            for p in &snap.players {
                if p.dim != d {
                    continue;
                }
                let (dx, dy, dz) = (p.pos[0] - x, p.pos[1] - y, p.pos[2] - z);
                if dx * dx + dy * dy + dz * dz <= r2 {
                    entities.push(EntitySnapshot {
                        entity_id: p.eid,
                        entity_type: "minecraft:player".to_string(),
                        dim: d_key.to_string(),
                        pos: p.pos,
                        health: Some(p.health),
                    });
                }
            }
            for e in &snap.entities {
                if e.dim != d_key {
                    continue;
                }
                let (dx, dy, dz) = (e.pos[0] - x, e.pos[1] - y, e.pos[2] - z);
                if dx * dx + dy * dy + dz * dz <= r2 {
                    entities.push(e.clone());
                }
            }
            QueryResult::Entities { entities }
        }
        Query::Score { .. } => QueryResult::Score { value: None },
        Query::WorldInfo { dim } => {
            let di = dim_idx(parse_dim(&dim));
            QueryResult::WorldInfo {
                tick: snap.tick,
                day_time: snap.day_time,
                raining: snap.raining,
                thundering: snap.thundering,
                online_players: snap.players.len(),
                loaded_chunks: snap.worlds[di].len(),
            }
        }
        Query::HasPermission { subject, .. } => {
            let is_op = snap.players.iter().find(|p| p.name.eq_ignore_ascii_case(&subject)).is_some_and(|p| p.op_level >= 2);
            QueryResult::Bool { value: is_op }
        }
        Query::ServerStats => QueryResult::ServerStats {
            tps: snap.tps,
            mspt: snap.mspt,
            online: snap.players.len(),
            max_players: snap.max_players,
            tick: snap.tick,
        },
        Query::ServerInfo => QueryResult::ServerInfo {
            online_mode: snap.online_mode,
            port: snap.port,
            motd: snap.motd.clone(),
            max_players: snap.max_players,
            tps: snap.tps,
            mspt: snap.mspt,
        },
        Query::GetPdc { scope } => QueryResult::Pdc {
            entries: snap.pdc.get(&scope).map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default(),
        },
    }
}

fn read_section_from_snapshot(snap: &PluginSnapshot, dim: &str, cx: i32, section_y: i32, cz: i32) -> Option<Vec<u16>> {
    let di = dim_idx(parse_dim(dim));
    let c = snap.worlds[di].get(&ChunkPos::new(cx, cz))?;
    let idx_sec = section_y - c.min_section_y;
    if idx_sec < 0 || (idx_sec as usize) >= c.sections.len() {
        return None;
    }
    let (single, ref blocks) = c.sections[idx_sec as usize];
    match blocks {
        Some(arr) => Some(arr.as_ref().to_vec()),
        None => Some(vec![single; 4096]),
    }
}

pub fn start(dir: &str) -> Option<PluginHost> {
    let _ = std::fs::create_dir_all(dir);
    match PluginHost::start(std::path::Path::new(dir)) {
        Ok(h) => {
            if let Some(ref host) = h {
                host.set_block_state_codec(
                    |spec| rine_data::get().blocks.parse_state(spec),
                    |id| Some(block_name(id)),
                );
                let snap_q = Arc::clone(shared_snapshot());
                host.set_query_handler(move |q| query_from_snapshot(&snap_q.read(), q));
                let snap_s = Arc::clone(shared_snapshot());
                host.set_section_reader(move |dim, cx, sy, cz| {
                    read_section_from_snapshot(&snap_s.read(), dim, cx, sy, cz)
                });
                tracing::info!("plugins: JVM started");
            }
            h
        }
        Err(e) => {
            tracing::warn!("plugins disabled: {e}");
            None
        }
    }
}

#[inline]
fn peek_packet_id(raw: &[u8]) -> Option<u32> {
    let mut v = 0u32;
    let mut shift = 0u32;
    for &b in raw.iter().take(5) {
        v |= ((b & 0x7F) as u32) << shift;
        if (b & 0x80) == 0 { return Some(v); }
        shift += 7;
    }
    None
}

/// Zero-overhead inbound Netty packet interceptor. Returns `Allow` without JNI when inactive.
#[inline]
pub fn intercept_inbound(
    plugins: Option<&PluginHost>,
    player_name: &str,
    raw: &[u8],
) -> rine_plugin::PacketInterceptResult {
    let Some(h) = plugins else {
        return rine_plugin::PacketInterceptResult::Allow;
    };
    if !h.wants_inbound_packets() {
        return rine_plugin::PacketInterceptResult::Allow;
    }
    if let Some(pid) = peek_packet_id(raw) {
        if !h.wants_inbound_packet_id(pid) {
            return rine_plugin::PacketInterceptResult::Allow;
        }
    }
    h.intercept_packet(player_name, rine_plugin::PacketDirection::Inbound, raw)
}

/// Zero-overhead outbound Netty packet interceptor. No-op when no outbound handler is active.
#[inline]
pub fn maybe_intercept_outbound(
    plugins: Option<&PluginHost>,
    player_name: &str,
    frames: &mut Vec<bytes::Bytes>,
) {
    let Some(h) = plugins else { return };
    if frames.is_empty() || !h.wants_outbound_packets() {
        return;
    }
    intercept_outbound_frames(h, player_name, frames);
}

/// Filters/rewrites framed outbound packets through a player's virtual Netty pipeline.
/// Caller checks `wants_outbound_packets()` first so this is never called on the fast path.
pub fn intercept_outbound_frames(
    h: &PluginHost,
    player_name: &str,
    frames: &mut Vec<bytes::Bytes>,
) {
    let threshold = crate::out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed);
    let mut decoder = rine_protocol::FrameDecoder::default();
    decoder.set_compression(threshold);
    let mut kept = Vec::with_capacity(frames.len());
    for frame in frames.drain(..) {
        decoder.feed(&frame);
        match decoder.next() {
            Ok(Some(raw)) => {
                if let Some(pid) = peek_packet_id(&raw) {
                    if !h.wants_outbound_packet_id(pid) {
                        kept.push(frame);
                        continue;
                    }
                }
                match h.intercept_packet(player_name, rine_plugin::PacketDirection::Outbound, &raw) {
                    rine_plugin::PacketInterceptResult::Allow => kept.push(frame),
                    rine_plugin::PacketInterceptResult::Cancel => {}
                    rine_plugin::PacketInterceptResult::Replace(modified) => {
                        kept.push(crate::out::frame(bytes::BytesMut::from(&modified[..])));
                    }
                }
            }
            _ => kept.push(frame),
        }
    }
    *frames = kept;
}

pub fn post(g: &Game, e: Event) {
    if let Some(h) = &g.plugins {
        h.post(e);
    }
}

/// Returns true if a plugin cancelled the event. If nobody listens
/// synchronously, the event is posted asynchronously and false returned.
pub fn check(g: &Game, kind: SyncKind, e: Event) -> bool {
    let Some(h) = &g.plugins else { return false };
    if h.wants_sync(kind) {
        h.sync_cancel(&e)
    } else {
        h.post(e);
        false
    }
}

pub fn has_command(g: &Game, name: &str) -> bool {
    g.plugins
        .as_ref()
        .map(|h| h.commands().iter().any(|c| c.eq_ignore_ascii_case(name)))
        .unwrap_or(false)
}

/// Tab-completion hook for plugin commands (`TabCompleter`).
pub fn tab_complete(g: &Game, cmd_word: &str, full_line: &str) -> Vec<String> {
    match &g.plugins {
        Some(h) => h.tab_complete(cmd_word, full_line),
        None => Vec::new(),
    }
}

/// Returns all command specifications from loaded plugins for registration into `Commands`.
pub fn command_specs(plugins: Option<&PluginHost>) -> Vec<rine_plugin::PluginCommandSpec> {
    let Some(h) = plugins else { return Vec::new() };
    h.commands()
        .into_iter()
        .map(|name| h.command_spec(&name).unwrap_or_else(|| rine_plugin::PluginCommandSpec::simple(name)))
        .collect()
}

/// Hot-reloads all JVM plugins and refreshes registered plugin commands in `g.cmds`.
pub fn reload(g: &mut Game) -> anyhow::Result<()> {
    let Some(h) = &g.plugins else {
        return Ok(());
    };
    h.reload()?;
    for spec in command_specs(g.plugins.as_ref()) {
        let aliases: Vec<&str> = spec.aliases.iter().map(String::as_str).collect();
        let subs: Vec<&str> = spec.subcommands.iter().map(String::as_str).collect();
        g.cmds.add_plugin_command_full(&spec.name, spec.min_op_level, &aliases, &subs);
    }
    Ok(())
}

/// Parses an Adventure / Vanilla JSON Text component (falling back to plain text).
pub fn parse_component_text(s: &str) -> Text {
    let trimmed = s.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
            let tag = crate::components::loot_cond::json_to_tag(&val);
            return super::cmd::select::text_from_tag(&tag);
        }
    }
    Text::plain(s.to_string())
}

fn parse_dim(dim: &str) -> DimensionId {
    match dim {
        "minecraft:the_nether" | "the_nether" | "nether" => DimensionId::Nether,
        "minecraft:the_end" | "the_end" | "end" => DimensionId::End,
        _ => DimensionId::Overworld,
    }
}

/// Synchronous read-only world/player/entity/scoreboard/permission query API for plugins.
pub fn query(g: &Game, q: Query) -> QueryResult {
    match q {
        Query::BlockAt { dim, x, y, z } => {
            let d = parse_dim(&dim);
            let st = g.dim_world(d).get_block(x, y, z);
            QueryResult::Block { state: block_name(st) }
        }
        Query::PlayerState { name } => {
            let Some(slot) = g.find_player(&name) else {
                return QueryResult::NotFound;
            };
            let Some(p) = g.players.get(slot).and_then(|o| o.as_ref()) else {
                return QueryResult::NotFound;
            };
            let held = p.inv.hotbar(p.held);
            let held_item = if held.is_empty() {
                "minecraft:air".to_string()
            } else {
                rine_data::get()
                    .items
                    .get(held.item)
                    .map(|i| i.name.clone())
                    .unwrap_or_else(|| "minecraft:air".to_string())
            };
            QueryResult::Player {
                eid: p.eid,
                name: p.name.clone(),
                uuid: p.uuid.to_string(),
                dim: p.dim.key().to_string(),
                pos: p.pos,
                yaw: p.yaw,
                pitch: p.pitch,
                health: p.health,
                food: p.food,
                gamemode: p.gamemode,
                op_level: g.op_level_of(&p.name),
                held_item,
            }
        }
        Query::PlayerInventory { name } => {
            let Some(slot) = g.find_player(&name) else {
                return QueryResult::NotFound;
            };
            let Some(p) = g.players.get(slot).and_then(|o| o.as_ref()) else {
                return QueryResult::NotFound;
            };
            let items = &rine_data::get().items;
            let mut slots = Vec::new();
            for (idx, s) in p.inv.slots.iter().enumerate() {
                if !s.is_empty() {
                    let id = items
                        .get(s.item)
                        .map(|i| i.name.clone())
                        .unwrap_or_else(|| "minecraft:air".to_string());
                    slots.push((idx, id, s.count));
                }
            }
            QueryResult::Inventory { slots }
        }
        Query::EntitiesInRadius { dim, x, y, z, radius } => {
            let d = parse_dim(&dim);
            let r2 = radius * radius;
            let mut entities = Vec::new();
            for p in g.players.iter().flatten() {
                if p.dim != d {
                    continue;
                }
                let dx = p.pos[0] - x;
                let dy = p.pos[1] - y;
                let dz = p.pos[2] - z;
                if dx * dx + dy * dy + dz * dz <= r2 {
                    entities.push(EntitySnapshot {
                        entity_id: p.eid,
                        entity_type: "minecraft:player".to_string(),
                        dim: d.key().to_string(),
                        pos: p.pos,
                        health: Some(p.health),
                    });
                }
            }
            for e in &g.entities.list {
                if e.removed || e.dim != d {
                    continue;
                }
                let dx = e.pos[0] - x;
                let dy = e.pos[1] - y;
                let dz = e.pos[2] - z;
                if dx * dx + dy * dy + dz * dz <= r2 {
                    let hp = match &e.kind {
                        super::entity::Kind::Mob(m) => Some(m.health),
                        _ => None,
                    };
                    entities.push(EntitySnapshot {
                        entity_id: e.eid,
                        entity_type: super::cmd::feedback::entity_type_id(g, e.eid).to_string(),
                        dim: d.key().to_string(),
                        pos: e.pos,
                        health: hp,
                    });
                }
            }
            QueryResult::Entities { entities }
        }
        Query::Score { holder, objective } => {
            let value = super::cmd::commands::scoreboard::score(g, &holder, &objective);
            QueryResult::Score { value }
        }
        Query::WorldInfo { dim } => {
            let d = parse_dim(&dim);
            QueryResult::WorldInfo {
                tick: g.tick,
                day_time: g.day_time,
                raining: g.cs.world.weather.rain_level > 0.2,
                thundering: g.cs.world.weather.thunder_level > 0.2,
                online_players: g.players.iter().flatten().count(),
                loaded_chunks: g.dim_world(d).chunks.len(),
            }
        }
        Query::HasPermission { subject, permission } => {
            let is_op = g.op_level_of(&subject) >= 2;
            let allowed = g
                .plugins
                .as_ref()
                .map(|h| h.has_permission(&subject, is_op, &permission))
                .unwrap_or(is_op);
            QueryResult::Bool { value: allowed }
        }
        Query::ServerStats => QueryResult::ServerStats {
            tps: 20.0,
            mspt: 1.0,
            online: g.players.iter().flatten().count(),
            max_players: g.shared.config.max_players as usize,
            tick: g.tick,
        },
        Query::ChunkLoaded { dim, cx, cz } => {
            let loaded = g
                .world_by_key(&dim)
                .is_some_and(|w| w.chunks.contains_key(&rine_world::ChunkPos::new(cx, cz)));
            QueryResult::Bool { value: loaded }
        }
        Query::BiomeAt { dim, x, y, z } => {
            let d = parse_dim(&dim);
            let bid = g.world_by_key(&dim).map(|w| w.biome_at(x, y, z));
            let name = bid
                .and_then(|id| rine_data::get().registries.synced("minecraft:worldgen/biome").name(id as u32))
                .map(|s| s.to_string())
                .unwrap_or_else(|| match d {
                    DimensionId::Nether => "minecraft:nether_wastes".to_string(),
                    DimensionId::End => "minecraft:the_end".to_string(),
                    DimensionId::Overworld => "minecraft:plains".to_string(),
                });
            QueryResult::Biome { name }
        }
        Query::ServerInfo => QueryResult::ServerInfo {
            online_mode: g.shared.config.online_mode,
            port: g.shared.config.bind.rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or(25565),
            motd: g.shared.config.motd.clone(),
            max_players: g.shared.config.max_players as usize,
            tps: g.tps as f32,
            mspt: g.mspt as f32,
        },
        Query::GetPdc { scope } => query_from_snapshot(&shared_snapshot().read(), Query::GetPdc { scope }),
    }
}

/// Apply actions produced by plugins and due `PluginScheduler` tasks since the last tick,
/// and refresh the read snapshot + emit `Event::ServerTick` for `BukkitScheduler`.
pub fn tick(g: &mut Game) {
    if g.plugins.is_none() {
        return;
    }
    sync_snapshot_parts(
        [&g.world, &g.extra_worlds[0], &g.extra_worlds[1]],
        &g.players,
        &g.ops,
        &g.entities.list,
        g.tick,
        g.day_time,
        g.cs.world.weather.rain_level > 0.2,
        g.cs.world.weather.thunder_level > 0.2,
        g.tps as f32,
        g.mspt as f32,
        g.shared.config.max_players as usize,
        g.shared.config.online_mode,
        g.shared.config.bind.rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or(25565),
        &g.shared.config.motd,
    );
    let actions = match &g.plugins {
        Some(h) => {
            h.post(Event::ServerTick { tick: g.tick });
            h.tick_at(g.tick)
        }
        None => return,
    };
    for a in actions {
        apply_action(g, a);
    }
}

/// Applies one plugin [`Action`] against live `Game` state.
pub fn apply_action(g: &mut Game, a: Action) {
    match a {
        Action::Broadcast(s) => g.broadcast_msg(&parse_component_text(&s)),
        Action::BroadcastComponent { text_json } => g.broadcast_msg(&parse_component_text(&text_json)),
        Action::Message { player, text } => {
            let msg = parse_component_text(&text);
            if let Some(s) = g.find_player(&player) {
                if let Some(p) = g.player(s) {
                    p.msg(&msg);
                }
            }
        }
        Action::MessageComponent { player, text_json } => {
            let msg = parse_component_text(&text_json);
            if let Some(s) = g.find_player(&player) {
                if let Some(p) = g.player(s) {
                    p.msg(&msg);
                }
            }
        }
        Action::SetBlock { x, y, z, block } => {
            if let Some(st) = rine_data::get().blocks.parse_state(&block) {
                g.world.set_block(BlockPos::new(x, y, z), st);
            }
        }
        Action::SetBlockIn { dim, x, y, z, block } => {
            if let Some(st) = rine_data::get().blocks.parse_state(&block) {
                let d = parse_dim(&dim);
                g.dim_world_mut(d).set_block(BlockPos::new(x, y, z), st);
            }
        }
        Action::Teleport { player, x, y, z } => {
            if let Some(s) = g.find_player(&player) {
                if let Some(p) = g.player(s) {
                    let (yaw, pitch) = (p.yaw, p.pitch);
                    p.teleport(x, y, z, yaw, pitch);
                }
            }
        }
        Action::TeleportFull { player, dim, x, y, z, yaw, pitch } => {
            if let Some(s) = g.find_player(&player) {
                let cur_dim = g.players.get(s).and_then(|o| o.as_ref()).map(|p| p.dim);
                let target_dim = dim.as_deref().map(parse_dim).or(cur_dim).unwrap_or(DimensionId::Overworld);
                let (cy, cp) = g.players.get(s).and_then(|o| o.as_ref()).map_or((0.0, 0.0), |p| (p.yaw, p.pitch));
                let ny = yaw.unwrap_or(cy);
                let np = pitch.unwrap_or(cp);
                if Some(target_dim) != cur_dim {
                    super::dimension::change_dimension(g, s, target_dim, [x, y, z], ny, np, 3, false, false);
                } else if let Some(p) = g.player(s) {
                    p.teleport(x, y, z, ny, np);
                }
            }
        }
        Action::Give { player, item, count } => {
            give_stack(g, &player, &item, count, None);
        }
        Action::GiveWithComponents { player, item, count, components_snbt } => {
            give_stack(g, &player, &item, count, components_snbt.as_deref());
        }
        Action::Kick { player, reason } => {
            if let Some(s) = g.find_player(&player) {
                if let Some(p) = g.player(s) {
                    p.kick = Some(reason);
                }
            }
        }
        Action::RunCommand { player, line } => {
            if let Some(s) = g.find_player(&player) {
                super::cmd::player_command(g, s, line.trim_start_matches('/'));
            }
        }
        Action::RunConsoleCommand { line } => {
            super::cmd::console_command(g, line.trim_start_matches('/'));
        }
        Action::DamageEntity { entity_id, amount, cause } => {
            let entity_id = resolve_eid(entity_id);
            let short_cause = cause.strip_prefix("minecraft:").unwrap_or(&cause);
            if let Some(&slot) = g.by_eid.get(&entity_id) {
                super::interact::damage(g, slot, amount, short_cause);
            } else if let Some(midx) = g.entities.slot_of(entity_id) {
                let static_cause = super::cmd::commands::entity_ops::entities::static_damage_cause(short_cause);
                super::entity::ai::systems::effects::hurt_mob_by_idx(g, midx, amount, static_cause, 0, None);
            }
        }
        Action::SetPlayerHealth { player, health, food } => {
            if let Some(s) = g.find_player(&player) {
                if let Some(p) = g.player(s) {
                    p.health = health.clamp(0.0, 20.0);
                    if let Some(f) = food {
                        p.food = f.clamp(0, 20);
                    }
                    let (h, f, sat) = (p.health, p.food, p.saturation);
                    p.send(crate::out::set_health(h, f, sat));
                }
            }
        }
        Action::PlaySound { player, dim, sound, x, y, z, volume, pitch } => {
            let d = parse_dim(&dim);
            let seed = g.tick as i64;
            if let Some(pname) = player {
                if let Some(s) = g.find_player(&pname) {
                    if let Some(sid) = rine_data::get().registries.id("minecraft:sound_event", &sound) {
                        if let Some(p) = g.player(s) {
                            p.send(crate::out::sound(sid, 0, x, y, z, volume, pitch, seed));
                        }
                    }
                }
            } else {
                super::track::sound_near_dim(g, d, &sound, 0, [x, y, z], volume, pitch, None);
            }
        }
        Action::SpawnEntity { entity_id, entity_type, dim, x, y, z, nbt_snbt } => {
            let mut src = super::cmd::source::Source::console(g);
            src.dim = parse_dim(&dim).key();
            let nbt = nbt_snbt
                .as_deref()
                .and_then(|s| rine_command::args::snbt::parse_compound(&mut rine_command::Reader::new(s)).ok())
                .unwrap_or_else(rine_protocol::nbt::Tag::compound);
            if let Ok(real_eid) = super::cmd::commands::summon::create_entity(g, &src, &entity_type, [x, y, z], &nbt, false) {
                if let Some(virt_id) = entity_id {
                    if virt_id < 0 { shared_snapshot().write().eid_aliases.insert(virt_id, real_eid); }
                }
            }
        }
        Action::SetScore { holder, objective, score } => {
            if super::cmd::commands::scoreboard::objective_exists(g, &objective) {
                super::cmd::commands::scoreboard::set_score(
                    g,
                    &super::cmd::commands::scoreboard::Holder::named(holder),
                    &objective,
                    score,
                );
            }
        }
        Action::SendActionBar { player, text_json } => {
            let txt = parse_component_text(&text_json);
            if let Some(p) = g.players.iter_mut().flatten().find(|p| p.name.eq_ignore_ascii_case(&player)) {
                p.send(crate::out::action_bar(&txt));
            }
        }
        Action::SendTitle { player, title_json, subtitle_json, fade_in, stay, fade_out } => {
            if let Some(p) = g.players.iter_mut().flatten().find(|p| p.name.eq_ignore_ascii_case(&player)) {
                p.send(packet(C_SET_TITLES_ANIMATION, |b| {
                    b.w_i32(fade_in);
                    b.w_i32(stay);
                    b.w_i32(fade_out);
                }));
                if !subtitle_json.is_empty() {
                    let sub = parse_component_text(&subtitle_json);
                    p.send(packet(C_SET_SUBTITLE_TEXT, |b| crate::out::write_text(b, &sub)));
                }
                if !title_json.is_empty() {
                    let title = parse_component_text(&title_json);
                    p.send(packet(C_SET_TITLE_TEXT, |b| crate::out::write_text(b, &title)));
                }
            }
        }
        Action::SetGameMode { player, gamemode } => {
            let gm: u8 = match gamemode.to_ascii_lowercase().as_str() {
                "creative" | "1" => 1,
                "adventure" | "2" => 2,
                "spectator" | "3" => 3,
                _ => 0,
            };
            if let Some(p) = g.players.iter_mut().flatten().find(|p| p.name.eq_ignore_ascii_case(&player)) {
                p.gamemode = gm;
                p.send(crate::out::game_event(3, gm as f32));
            }
        }
        Action::SetWorldTime { time, .. } => {
            g.day_time = time;
        }
        Action::SetWorldWeather { raining, thundering, duration_ticks, .. } => {
            g.cs.world.weather.raining = raining;
            g.cs.world.weather.thundering = thundering;
            g.cs.world.weather.rain = duration_ticks.max(0);
        }
        Action::ClearInventory { player } => {
            if let Some(p) = g.players.iter_mut().flatten().find(|p| p.name.eq_ignore_ascii_case(&player)) {
                for s in p.inv.slots.iter_mut() {
                    *s = Stack::EMPTY;
                }
            }
        }
        Action::SetInventorySlot { player, slot, item, count } => {
            if let Some(p) = g.players.iter_mut().flatten().find(|p| p.name.eq_ignore_ascii_case(&player)) {
                if slot < p.inv.slots.len() {
                    if let Some(def) = rine_data::get().items.by_name(&item) {
                        p.inv.slots[slot] = Stack::new(def.id, count.clamp(0, 64));
                        let pkt = p.inventory_packet(); p.send(pkt);
                    }
                }
            }
        }
        Action::AddPotionEffect { player, effect, duration_ticks, amplifier, ambient, particles } => {
            if let Some(eid) = g.find_player(&player).and_then(|s| g.players[s].as_ref().map(|p| p.eid)) {
                let id = if effect.contains(':') { effect } else { format!("minecraft:{effect}") };
                let eff = super::cmd::commands::core::effect::Effect::new(
                    id,
                    duration_ticks.max(1),
                    amplifier as i32,
                    ambient,
                    particles,
                    particles,
                );
                super::cmd::commands::core::effect::add_effect(g, eid, eff);
            }
        }
        Action::ClearPotionEffects { player } => {
            if let Some(eid) = g.find_player(&player).and_then(|s| g.players[s].as_ref().map(|p| p.eid)) {
                super::cmd::commands::core::effect::remove_all(g, eid);
            }
        }
        Action::SetPlayerExp { player, level, progress } => {
            if let Some(s) = g.find_player(&player) {
                if let Some(eid) = g.players[s].as_ref().map(|p| p.eid) {
                    let (_, _, total) = super::cmd::commands::core::experience::snapshot(g, eid);
                    let pkt = super::cmd::commands::core::experience::restore(g, eid, level, progress, total);
                    if let Some(p) = g.player(s) {
                        p.send(pkt);
                    }
                }
            }
        }
        Action::RemoveEntity { entity_id } => {
            let real_id = resolve_eid(entity_id);
            if entity_id < 0 { shared_snapshot().write().eid_aliases.remove(&entity_id); }
            if let Some(e) = g.entities.get_mut(real_id) { e.removed = true; }
        }
        Action::SetEntityVelocity { entity_id, vx, vy, vz } => {
            let entity_id = resolve_eid(entity_id);
            if let Some(&slot) = g.by_eid.get(&entity_id) {
                if let Some(p) = g.player(slot) {
                    p.send(crate::out::entity_motion(entity_id, vx, vy, vz));
                }
            } else if let Some(dim) = g.entities.get_mut(entity_id).map(|e| {
                e.vel = [vx, vy, vz];
                e.dim
            }) {
                let frame = crate::out::frame(crate::out::entity_motion(entity_id, vx, vy, vz));
                for p in g.players.iter_mut().flatten() {
                    if p.dim == dim {
                        p.send_frame(frame.clone());
                    }
                }
            }
        }
        Action::SendPluginMessage { player, channel, payload_b64 } => {
            if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(payload_b64.as_bytes()) {
                if let Some(s) = g.find_player(&player) {
                    if let Some(p) = g.player(s) {
                        p.send(crate::out::custom_payload(&channel, &bytes));
                    }
                }
            }
        }
        Action::ShowBossBar { id, player, title_json, progress, color, style } => {
            if let Some(slot) = g.find_player(&player) {
                if let Some(p) = g.players.get_mut(slot).and_then(|o| o.as_mut()) {
                    show_plugin_bossbar(&mut g.cs.bossbar.events, p, &id, &title_json, progress, &color, &style);
                }
            }
        }
        Action::HideBossBar { id, player } => {
            if let Some(slot) = g.find_player(&player) {
                if let Some(p) = g.players.get_mut(slot).and_then(|o| o.as_mut()) {
                    hide_plugin_bossbar(&mut g.cs.bossbar.events, p, &id);
                }
            }
        }
        Action::SendRawPacket { player, data } => {
            if !data.is_empty() {
                if let Some(s) = g.find_player(&player) {
                    if let Some(p) = g.player(s) {
                        p.send(bytes::BytesMut::from(&data[..]));
                    }
                }
            }
        }
        Action::InjectInboundPacket { player, data } => {
            if !data.is_empty() {
                if let Some(s) = g.find_player(&player) {
                    if let Some(p) = g.player(s) {
                        p.push_injected_inbound(bytes::BytesMut::from(&data[..]));
                    }
                }
            }
        }
        Action::SetChunkSection { dim, cx, section_y, cz, states, notify_clients } => {
            if states.len() != 4096 {
                return;
            }
            let d = parse_dim(&dim);
            let cp = rine_world::ChunkPos::new(cx, cz);
            let mut updated = false;
            if let Some(slot) = g.dim_world_mut(d).chunks.get_mut(&cp) {
                let idx_sec = section_y - slot.chunk.min_section_y();
                if idx_sec >= 0 && (idx_sec as usize) < slot.chunk.sections.len() {
                    let mut arr = [0u16; 4096];
                    arr.copy_from_slice(&states);
                    let sec = &mut slot.chunk.sections[idx_sec as usize];
                    sec.blocks = Some(std::sync::Arc::new(arr));
                    sec.single = arr[0];
                    slot.chunk.finish_bulk();
                    updated = true;
                }
            }
            if updated && notify_clients {
                let w = match d {
                    DimensionId::Overworld => &g.world,
                    DimensionId::Nether => &g.extra_worlds[0],
                    DimensionId::End => &g.extra_worlds[1],
                };
                resend_chunk_to_viewers(w, &mut g.players, d, cp);
            }
        }
        Action::SetBlocksBulk { dim, coords, states, notify_clients } => {
            let d = parse_dim(&dim);
            let mut touched: ahash::AHashSet<rine_world::ChunkPos> = ahash::AHashSet::new();
            {
                let world = g.dim_world_mut(d);
                for (pos, &st) in coords.iter().zip(states.iter()) {
                    let cp = rine_world::ChunkPos::of_block(pos[0], pos[2]);
                    if let Some(slot) = world.chunks.get_mut(&cp) {
                        slot.chunk.set_raw(pos[0] & 15, pos[1], pos[2] & 15, st);
                        touched.insert(cp);
                    }
                }
                for &cp in &touched {
                    if let Some(slot) = world.chunks.get_mut(&cp) {
                        slot.chunk.finish_bulk();
                    }
                }
            }
            if notify_clients {
                let w = match d {
                    DimensionId::Overworld => &g.world,
                    DimensionId::Nether => &g.extra_worlds[0],
                    DimensionId::End => &g.extra_worlds[1],
                };
                for cp in touched {
                    resend_chunk_to_viewers(w, &mut g.players, d, cp);
                }
            }
        }
        Action::RefreshChunk { dim, cx, cz } => {
            let d = parse_dim(&dim);
            let w = match d {
                DimensionId::Overworld => &g.world,
                DimensionId::Nether => &g.extra_worlds[0],
                DimensionId::End => &g.extra_worlds[1],
            };
            resend_chunk_to_viewers(w, &mut g.players, d, rine_world::ChunkPos::new(cx, cz));
        }
        Action::AddPassenger { vehicle_id, passenger_id } => {
            let (vid, pid) = (resolve_eid(vehicle_id), resolve_eid(passenger_id));
            if vid != pid {
                let plist = { let v = g.entities.passengers.entry(vid).or_default(); if !v.contains(&pid) { v.push(pid); } v.clone() };
                if let Some(e) = g.entities.get_mut(pid) { e.vehicle_eid = vid; }
                broadcast_passengers(&mut g.players, vid, &plist);
            }
        }
        Action::RemovePassenger { vehicle_id, passenger_id } => {
            let (vid, pid) = (resolve_eid(vehicle_id), resolve_eid(passenger_id));
            if let Some(plist) = g.entities.passengers.get_mut(&vid).map(|v| { v.retain(|&id| id != pid); v.clone() }) {
                if let Some(e) = g.entities.get_mut(pid) { e.vehicle_eid = 0; }
                broadcast_passengers(&mut g.players, vid, &plist);
            }
        }
        Action::EjectPassengers { entity_id } => {
            let eid = resolve_eid(entity_id);
            if let Some(plist) = g.entities.passengers.remove(&eid) {
                for &pe in &plist { if let Some(e) = g.entities.get_mut(pe) { e.vehicle_eid = 0; } }
                broadcast_passengers(&mut g.players, eid, &[]);
            }
        }
        Action::SetEntityFlags { entity_id, no_gravity, invisible, invulnerable: _, silent, custom_name, custom_name_visible } => {
            let entity_id = resolve_eid(entity_id);
            if let Some(e) = g.entities.get_mut(entity_id) {
                if let Some(ng) = no_gravity { e.no_gravity = ng; }
                let mut m = crate::out::Meta::new(entity_id);
                if let Some(inv) = invisible { m = m.byte(0, if inv { 0x20 } else { 0 }); }
                if let Some(cn) = custom_name {
                    let t = (!cn.is_empty()).then(|| parse_component_text(&cn));
                    m = m.opt_text(2, t.as_ref());
                }
                if let Some(cnv) = custom_name_visible { m = m.boolean(3, cnv); }
                if let Some(s) = silent { m = m.boolean(4, s); }
                if let Some(ng) = no_gravity { m = m.boolean(5, ng); }
                let frame = crate::out::frame(m.finish());
                let dim = e.dim;
                for p in g.players.iter_mut().flatten() { if p.dim == dim { p.send_frame(frame.clone()); } }
            }
        }
        Action::SendBlockChange { player, x, y, z, block } => {
            if let Some(st) = rine_data::get().blocks.parse_state(&block) {
                if let Some(s) = g.find_player(&player) {
                    if let Some(p) = g.player(s) { p.send(crate::out::block_update(rine_protocol::BlockPos::new(x, y, z), st)); }
                }
            }
        }
        Action::SpawnParticle { player, dim, particle, x, y, z, count, dx, dy, dz, speed } => {
            let pid = rine_data::get().registries.synced("minecraft:particle_type").id(&particle).unwrap_or(0);
            let frame = crate::out::frame(crate::out::level_particles(pid, false, [x, y, z], [dx, dy, dz], speed, count.max(0)));
            if let Some(pn) = player {
                if let Some(s) = g.find_player(&pn) { if let Some(p) = g.player(s) { p.send_frame(frame); } }
            } else {
                let d = parse_dim(&dim);
                for p in g.players.iter_mut().flatten() { if p.dim == d { p.send_frame(frame.clone()); } }
            }
        }
        Action::ScoreboardObjective { player, name, mode, display_json, display_slot } => {
            let disp = parse_component_text(&display_json);
            let obj_frame = crate::out::frame(packet(rine_protocol::ids::play::C_SET_OBJECTIVE, |b| {
                b.w_str(&name); b.w_u8(mode);
                if mode == 0 || mode == 2 { crate::out::write_text(b, &disp); b.w_varint(0); b.w_bool(false); }
            }));
            let slot_frame = display_slot.map(|sl| crate::out::frame(packet(rine_protocol::ids::play::C_SET_DISPLAY_OBJECTIVE, |b| {
                b.w_varint(sl); b.w_str(if mode == 1 { "" } else { &name });
            })));
            if let Some(pn) = player {
                if let Some(s) = g.find_player(&pn) {
                    if let Some(p) = g.player(s) {
                        p.send_frame(obj_frame);
                        if let Some(sf) = slot_frame { p.send_frame(sf); }
                    }
                }
            } else {
                for p in g.players.iter_mut().flatten() {
                    p.send_frame(obj_frame.clone());
                    if let Some(ref sf) = slot_frame { p.send_frame(sf.clone()); }
                }
            }
        }
        Action::ScoreboardScore { player, holder, objective, score } => {
            let frame = match score {
                Some(v) => crate::out::frame(packet(rine_protocol::ids::play::C_SET_SCORE, |b| {
                    b.w_str(&holder); b.w_str(&objective); b.w_varint(v); b.w_bool(false); b.w_bool(false);
                })),
                None => crate::out::frame(packet(rine_protocol::ids::play::C_RESET_SCORE, |b| {
                    b.w_str(&holder); b.w_bool(true); b.w_str(&objective);
                })),
            };
            if let Some(pn) = player {
                if let Some(s) = g.find_player(&pn) { if let Some(p) = g.player(s) { p.send_frame(frame); } }
            } else {
                for p in g.players.iter_mut().flatten() { p.send_frame(frame.clone()); }
            }
        }
        Action::SetInventorySlotComponents { player, slot, item, count, components_snbt } => {
            if let Some(p) = g.players.iter_mut().flatten().find(|p| p.name.eq_ignore_ascii_case(&player)) {
                if slot < p.inv.slots.len() {
                    let spec = match components_snbt.as_deref() {
                        Some(c) if !c.is_empty() => format!("{item}[{c}]"),
                        _ => item.clone(),
                    };
                    if let Ok(parsed) = rine_command::args::item::parse_item_stack(&mut rine_command::Reader::new(&spec)) {
                        if let Some(id) = super::items::id(&parsed.item) {
                            let (dmg, patch) = crate::components::patch_from_cmd_args(&parsed.components).unwrap_or((0, None));
                            p.inv.slots[slot] = Stack::with_patch(id, count.clamp(0, 64), dmg, patch);
                            let pkt = p.inventory_packet(); p.send(pkt);
                        }
                    } else if let Some(def) = rine_data::get().items.by_name(&item) {
                        p.inv.slots[slot] = Stack::new(def.id, count.clamp(0, 64));
                        let pkt = p.inventory_packet(); p.send(pkt);
                    }
                }
            }
        }
        Action::SetPdcEntry { scope, key, value } => {
            let mut snap = shared_snapshot().write();
            match value {
                Some(v) => { snap.pdc.entry(scope).or_default().insert(key, v); }
                None => { if let Some(m) = snap.pdc.get_mut(&scope) { m.remove(&key); } }
            }
        }
    }
}

fn broadcast_passengers(players: &mut [Option<super::player::Player>], vid: i32, plist: &[i32]) {
    let frame = crate::out::frame(packet(rine_protocol::ids::play::C_SET_PASSENGERS, |b| {
        b.w_varint(vid); b.w_varint(plist.len() as i32);
        for &pe in plist { b.w_varint(pe); }
    }));
    for p in players.iter_mut().flatten() { p.send_frame(frame.clone()); }
}

fn bossbar_uuid_from_id(id: &str) -> u128 {
    use md5::Digest as _;
    let digest = md5::Md5::digest(format!("rine:bossbar:{id}").as_bytes());
    let mut b = [0u8; 16];
    b.copy_from_slice(&digest);
    u128::from_be_bytes(b)
}

fn parse_bossbar_color(s: &str) -> u8 {
    match s.to_ascii_lowercase().as_str() {
        "pink" => 0,
        "blue" => 1,
        "red" => 2,
        "green" => 3,
        "yellow" => 4,
        "purple" => 5,
        _ => 6, // white
    }
}

fn parse_bossbar_style(s: &str) -> u8 {
    match s.to_ascii_lowercase().as_str() {
        "notched_6" | "segmented_6" => 1,
        "notched_10" | "segmented_10" => 2,
        "notched_12" | "segmented_12" => 3,
        "notched_20" | "segmented_20" => 4,
        _ => 0, // progress / solid
    }
}

fn show_plugin_bossbar(
    events: &mut std::collections::BTreeMap<String, super::cmd::commands::core::bossbar::Boss>,
    p: &mut super::player::Player,
    id: &str,
    title_json: &str,
    progress: f32,
    color: &str,
    style: &str,
) {
    let puuid = p.uuid.as_u128();
    let name = parse_component_text(title_json);
    let clamped = progress.clamp(0.0, 1.0);
    let col = parse_bossbar_color(color);
    let ov = parse_bossbar_style(style);
    let key = id.to_string();
    let entry = events.entry(key).or_insert_with(|| super::cmd::commands::core::bossbar::Boss {
        uuid: bossbar_uuid_from_id(id),
        name: name.clone(),
        visible: true,
        value: (clamped * 100.0).round() as i32,
        max: 100,
        progress: clamped,
        color: col,
        overlay: ov,
        darken: false,
        music: false,
        fog: false,
        players: std::collections::BTreeSet::new(),
    });
    let uuid = uuid::Uuid::from_u128(entry.uuid);
    let newly_added = entry.players.insert(puuid);
    entry.name = name.clone();
    entry.progress = clamped;
    entry.value = (clamped * 100.0).round() as i32;
    entry.color = col;
    entry.overlay = ov;
    entry.visible = true;
    let flags = (entry.darken as u8) | ((entry.music as u8) << 1) | ((entry.fog as u8) << 2);

    if newly_added {
        p.send(packet(C_BOSS_EVENT, |b| {
            b.w_uuid(uuid);
            b.w_varint(0); // OP_ADD
            crate::out::write_text(b, &name);
            b.w_f32(clamped);
            b.w_varint(col as i32);
            b.w_varint(ov as i32);
            b.w_u8(flags);
        }));
    } else {
        p.send(packet(C_BOSS_EVENT, |b| {
            b.w_uuid(uuid);
            b.w_varint(3); // OP_NAME
            crate::out::write_text(b, &name);
        }));
        p.send(packet(C_BOSS_EVENT, |b| {
            b.w_uuid(uuid);
            b.w_varint(2); // OP_PROGRESS
            b.w_f32(clamped);
        }));
        p.send(packet(C_BOSS_EVENT, |b| {
            b.w_uuid(uuid);
            b.w_varint(4); // OP_STYLE
            b.w_varint(col as i32);
            b.w_varint(ov as i32);
        }));
    }
}

fn hide_plugin_bossbar(
    events: &mut std::collections::BTreeMap<String, super::cmd::commands::core::bossbar::Boss>,
    p: &mut super::player::Player,
    id: &str,
) {
    let puuid = p.uuid.as_u128();
    let uuid_u128 = if let Some(b) = events.get_mut(id) {
        b.players.remove(&puuid);
        b.uuid
    } else {
        bossbar_uuid_from_id(id)
    };
    p.send(packet(C_BOSS_EVENT, |b| {
        b.w_uuid(uuid::Uuid::from_u128(uuid_u128));
        b.w_varint(1); // OP_REMOVE
    }));
}

fn resend_chunk_to_viewers(
    world: &super::world::World,
    players: &mut [Option<super::player::Player>],
    d: DimensionId,
    cp: rine_world::ChunkPos,
) {
    let frame = {
        let Some(slot) = world.chunks.get(&cp) else { return };
        let mut buf = bytes::BytesMut::with_capacity(16 * 1024);
        rine_world::encode::encode_chunk_packet(&slot.chunk, &mut buf);
        crate::out::frame(buf)
    };
    for p in players.iter_mut().flatten() {
        if p.dim == d && p.loaded.contains(&cp) {
            p.send_frame(frame.clone());
        }
    }
}

fn give_stack(g: &mut Game, player: &str, item: &str, count: i32, components_snbt: Option<&str>) {
    let Some(s) = g.find_player(player) else { return };
    let spec = match components_snbt {
        Some(c) if !c.is_empty() => format!("{item}[{c}]"),
        _ => item.to_string(),
    };
    let stack = if let Ok(parsed) = rine_command::args::item::parse_item_stack(&mut rine_command::Reader::new(&spec)) {
        if let Some(id) = super::items::id(&parsed.item) {
            let (damage, patch) = crate::components::patch_from_cmd_args(&parsed.components).unwrap_or((0, None));
            Stack::with_patch(id, count.max(1), damage, patch)
        } else {
            return;
        }
    } else if let Some(id) = super::items::id(item) {
        Stack::new(id, count.max(1))
    } else {
        return;
    };
    let left = if let Some(p) = g.player(s) {
        let left = p.inv.add(stack.clone());
        let inv = p.inventory_packet();
        p.send(inv);
        left
    } else {
        0
    };
    if left > 0 {
        super::entity::drop_from_player(g, s, stack.with_count(left.min(64)), false);
    }
}

pub fn block_name(state: u16) -> String {
    rine_data::get().blocks.block_of(state).name.clone()
}

// ---------------------------------------------------------------------------
// Zero-allocation fast-path event emit helpers (no-op when `g.plugins` is None)
// ---------------------------------------------------------------------------

#[inline]
fn post_host(plugins: Option<&PluginHost>, e: Event) {
    if let Some(h) = plugins {
        h.post(e);
    }
}

#[inline]
fn check_host(plugins: Option<&PluginHost>, kind: SyncKind, e: Event) -> bool {
    let Some(h) = plugins else { return false };
    if h.wants_sync(kind) {
        h.sync_cancel(&e)
    } else {
        h.post(e);
        false
    }
}

/// Emits cancellable [`Event::EntityDamage`]. Returns `true` if a plugin cancelled the hit.
#[inline]
pub fn emit_entity_damage(
    plugins: Option<&PluginHost>,
    entity_id: i32,
    entity_type: &str,
    cause: &str,
    amount: f32,
    attacker: Option<&str>,
) -> bool {
    if plugins.is_none() {
        return false;
    }
    check_host(
        plugins,
        SyncKind::EntityDamage,
        Event::EntityDamage {
            entity_id,
            entity_type: entity_type.to_string(),
            cause: cause.to_string(),
            amount,
            attacker: attacker.map(str::to_string),
        },
    )
}

/// Emits [`Event::EntityDeath`].
#[inline]
pub fn emit_entity_death(plugins: Option<&PluginHost>, entity_id: i32, entity_type: &str, killer: Option<&str>) {
    if plugins.is_none() {
        return;
    }
    post_host(
        plugins,
        Event::EntityDeath {
            entity_id,
            entity_type: entity_type.to_string(),
            killer: killer.map(str::to_string),
        },
    );
}

/// Emits [`Event::PlayerDeath`].
#[inline]
pub fn emit_player_death(plugins: Option<&PluginHost>, name: &str, message: &str, killer: Option<&str>) {
    if plugins.is_none() {
        return;
    }
    post_host(
        plugins,
        Event::PlayerDeath {
            name: name.to_string(),
            message: message.to_string(),
            killer: killer.map(str::to_string),
        },
    );
}

/// Emits cancellable [`Event::InventoryClick`]. Returns `true` if a plugin cancelled the click.
#[inline]
pub fn emit_inventory_click(
    plugins: Option<&PluginHost>,
    name: &str,
    window_id: i32,
    slot: i16,
    button: i8,
    item: &str,
) -> bool {
    if plugins.is_none() {
        return false;
    }
    check_host(
        plugins,
        SyncKind::InventoryClick,
        Event::InventoryClick {
            name: name.to_string(),
            window_id,
            slot,
            button,
            item: item.to_string(),
        },
    )
}

/// Emits cancellable [`Event::EntitySpawn`]. Returns `true` if a plugin cancelled the spawn.
#[inline]
pub fn emit_entity_spawn(
    plugins: Option<&PluginHost>,
    entity_id: i32,
    entity_type: &str,
    dim: DimensionId,
    pos: [f64; 3],
) -> bool {
    if plugins.is_none() {
        return false;
    }
    check_host(
        plugins,
        SyncKind::EntitySpawn,
        Event::EntitySpawn {
            entity_id,
            entity_type: entity_type.to_string(),
            dim: dim.key().to_string(),
            x: pos[0],
            y: pos[1],
            z: pos[2],
        },
    )
}

/// Emits cancellable [`Event::Explosion`]. Returns `true` if a plugin cancelled the blast.
#[inline]
pub fn emit_explosion(
    plugins: Option<&PluginHost>,
    dim: DimensionId,
    pos: [f64; 3],
    radius: f32,
    block_count: usize,
) -> bool {
    if plugins.is_none() {
        return false;
    }
    check_host(
        plugins,
        SyncKind::Explosion,
        Event::Explosion {
            dim: dim.key().to_string(),
            x: pos[0],
            y: pos[1],
            z: pos[2],
            radius,
            block_count,
        },
    )
}

/// Emits cancellable [`Event::WeatherChange`]. Returns `true` if a plugin cancelled the weather change.
#[inline]
pub fn emit_weather_change(plugins: Option<&PluginHost>, dim: DimensionId, raining: bool, thundering: bool) -> bool {
    if plugins.is_none() {
        return false;
    }
    check_host(
        plugins,
        SyncKind::WeatherChange,
        Event::WeatherChange {
            dim: dim.key().to_string(),
            raining,
            thundering,
        },
    )
}

/// Emits [`Event::ChunkLoad`].
#[inline]
pub fn emit_chunk_load(plugins: Option<&PluginHost>, dim: DimensionId, cx: i32, cz: i32, is_new: bool) {
    if plugins.is_none() {
        return;
    }
    post_host(
        plugins,
        Event::ChunkLoad {
            dim: dim.key().to_string(),
            cx,
            cz,
            is_new,
        },
    );
}

/// Emits [`Event::ChunkUnload`].
#[inline]
pub fn emit_chunk_unload(plugins: Option<&PluginHost>, dim: DimensionId, cx: i32, cz: i32) {
    if plugins.is_none() {
        return;
    }
    post_host(
        plugins,
        Event::ChunkUnload {
            dim: dim.key().to_string(),
            cx,
            cz,
        },
    );
}

/// Checks both `AsyncPlayerPreLogin` and `PlayerLogin` hooks; returns `true` if disallowed.
#[inline]
pub fn check_login_hooks(plugins: Option<&PluginHost>, name: &str, uuid: uuid::Uuid, host: &str, ip: &str) -> bool {
    if plugins.is_none() { return false; }
    let u = uuid.to_string();
    emit_async_player_pre_login(plugins, name, &u, ip) || emit_player_login(plugins, name, &u, host, ip)
}

/// Emits cancellable [`Event::AsyncPlayerPreLogin`]. Returns `true` if a plugin disallowed login.
#[inline]
pub fn emit_async_player_pre_login(
    plugins: Option<&PluginHost>,
    name: &str,
    uuid: &str,
    address: &str,
) -> bool {
    if plugins.is_none() {
        return false;
    }
    check_host(
        plugins,
        SyncKind::PlayerPreLogin,
        Event::AsyncPlayerPreLogin {
            name: name.to_string(),
            uuid: uuid.to_string(),
            address: address.to_string(),
        },
    )
}

/// Emits cancellable [`Event::PlayerLogin`]. Returns `true` if a plugin disallowed login.
#[inline]
pub fn emit_player_login(
    plugins: Option<&PluginHost>,
    name: &str,
    uuid: &str,
    hostname: &str,
    address: &str,
) -> bool {
    if plugins.is_none() {
        return false;
    }
    check_host(
        plugins,
        SyncKind::PlayerLogin,
        Event::PlayerLogin {
            name: name.to_string(),
            uuid: uuid.to_string(),
            hostname: hostname.to_string(),
            address: address.to_string(),
        },
    )
}

/// Emits cancellable [`Event::Interact`]. Returns `true` if a plugin cancelled the interaction.
#[inline]
#[allow(clippy::too_many_arguments)]
pub fn emit_player_interact(
    plugins: Option<&PluginHost>,
    name: &str,
    action: &str,
    x: i32,
    y: i32,
    z: i32,
    item: &str,
    hand: &str,
) -> bool {
    if plugins.is_none() {
        return false;
    }
    check_host(
        plugins,
        SyncKind::Interact,
        Event::Interact {
            name: name.to_string(),
            action: action.to_string(),
            x,
            y,
            z,
            item: item.to_string(),
            hand: hand.to_string(),
        },
    )
}

/// Emits cancellable [`Event::PlayerInteractEntity`]. Returns `true` if cancelled.
#[inline]
pub fn emit_player_interact_entity(
    plugins: Option<&PluginHost>,
    name: &str,
    entity_id: i32,
    entity_type: &str,
    hand: &str,
) -> bool {
    if plugins.is_none() {
        return false;
    }
    check_host(
        plugins,
        SyncKind::InteractEntity,
        Event::PlayerInteractEntity {
            name: name.to_string(),
            entity_id,
            entity_type: entity_type.to_string(),
            hand: hand.to_string(),
        },
    )
}

/// Emits cancellable [`Event::PlayerTeleport`]. Returns `true` if cancelled.
#[inline]
pub fn emit_player_teleport(
    plugins: Option<&PluginHost>,
    name: &str,
    from_dim: DimensionId,
    to_dim: DimensionId,
    pos: [f64; 3],
    cause: &str,
) -> bool {
    if plugins.is_none() {
        return false;
    }
    check_host(
        plugins,
        SyncKind::PlayerTeleport,
        Event::PlayerTeleport {
            name: name.to_string(),
            from_dim: from_dim.key().to_string(),
            to_dim: to_dim.key().to_string(),
            x: pos[0],
            y: pos[1],
            z: pos[2],
            cause: cause.to_string(),
        },
    )
}

/// Emits [`Event::PlayerRespawn`].
#[inline]
pub fn emit_player_respawn(plugins: Option<&PluginHost>, name: &str, dim: DimensionId, pos: [f64; 3]) {
    if plugins.is_none() {
        return;
    }
    post_host(
        plugins,
        Event::PlayerRespawn {
            name: name.to_string(),
            dim: dim.key().to_string(),
            x: pos[0],
            y: pos[1],
            z: pos[2],
        },
    );
}

/// Emits cancellable [`Event::InventoryOpen`]. Returns `true` if cancelled.
#[inline]
pub fn emit_inventory_open(plugins: Option<&PluginHost>, name: &str, title: &str, size: usize) -> bool {
    if plugins.is_none() {
        return false;
    }
    check_host(
        plugins,
        SyncKind::InventoryOpen,
        Event::InventoryOpen {
            name: name.to_string(),
            title: title.to_string(),
            size,
        },
    )
}

/// Emits [`Event::InventoryClose`].
#[inline]
pub fn emit_inventory_close(plugins: Option<&PluginHost>, name: &str, title: &str) {
    if plugins.is_none() { return; }
    post_host(plugins, Event::InventoryClose { name: name.to_string(), title: title.to_string() });
}

/// Emits [`Event::PluginMessage`] for inbound `S_CUSTOM_PAYLOAD`.
#[inline]
pub fn emit_plugin_message(plugins: Option<&PluginHost>, player: &str, channel: &str, data: &[u8]) {
    if plugins.is_none() { return; }
    let payload_b64 = base64::engine::general_purpose::STANDARD.encode(data);
    post_host(plugins, Event::PluginMessage { player: player.to_string(), channel: channel.to_string(), payload_b64 });
}

/// Emits [`Event::PlayerToggleSneak`].
#[inline]
pub fn emit_player_toggle_sneak(plugins: Option<&PluginHost>, name: &str, sneaking: bool) -> bool {
    check_host(plugins, SyncKind::PlayerToggleSneak, Event::PlayerToggleSneak { name: name.to_string(), sneaking })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emit_helpers_are_noop_without_plugins() {
        assert!(!emit_entity_damage(None, 1, "minecraft:zombie", "player", 5.0, Some("Steve")));
        emit_entity_death(None, 1, "minecraft:zombie", Some("Steve"));
        emit_player_death(None, "Steve", "Steve fell from a high place", None);
        assert!(!emit_inventory_click(None, "Steve", 0, 36, 0, "minecraft:diamond"));
        assert!(!emit_entity_spawn(None, 2, "minecraft:cow", DimensionId::Overworld, [0.0, 64.0, 0.0]));
        assert!(!emit_explosion(None, DimensionId::Overworld, [0.0, 64.0, 0.0], 4.0, 12));
        assert!(!emit_weather_change(None, DimensionId::Overworld, true, false));
        emit_chunk_load(None, DimensionId::Overworld, 0, 0, true);
        emit_chunk_unload(None, DimensionId::Overworld, 0, 0);
        assert!(!emit_async_player_pre_login(None, "Steve", "00000000-0000-0000-0000-000000000001", "127.0.0.1"));
        assert!(!emit_player_login(None, "Steve", "00000000-0000-0000-0000-000000000001", "localhost", "127.0.0.1"));
        assert!(!emit_player_interact(None, "Steve", "right_click_block", 0, 64, 0, "minecraft:stick", "main_hand"));
        assert!(!emit_player_interact_entity(None, "Steve", 7, "minecraft:villager", "main_hand"));
        assert!(!emit_player_teleport(None, "Steve", DimensionId::Overworld, DimensionId::Nether, [0.0, 64.0, 0.0], "plugin"));
        emit_player_respawn(None, "Steve", DimensionId::Overworld, [0.0, 64.0, 0.0]);
        assert!(!emit_inventory_open(None, "Steve", "Chest", 27));
        emit_inventory_close(None, "Steve", "Chest");
    }

    #[test]
    fn snapshot_query_and_section_reader_work() {
        let mut g = crate::game::redstone::game_tests::setup("plugins-snapshot");
        let cp = ChunkPos::of_block(g.spawn[0] as i32, g.spawn[2] as i32);
        let bx = (cp.x << 4) + 2;
        let bz = (cp.z << 4) + 4;
        let emerald = rine_data::get().blocks.parse_state("minecraft:emerald_block").unwrap();
        g.world.set_block(BlockPos::new(bx, 66, bz), emerald);
        sync_snapshot_parts(
            [&g.world, &g.extra_worlds[0], &g.extra_worlds[1]],
            &g.players,
            &g.ops,
            &g.entities.list,
            g.tick,
            g.day_time,
            false,
            false,
            20.0,
            1.0,
            100,
            true,
            25565,
            "Test MOTD",
        );
        let snap = shared_snapshot().read();
        assert_eq!(
            query_from_snapshot(&snap, Query::ChunkLoaded { dim: "minecraft:overworld".into(), cx: cp.x, cz: cp.z }),
            QueryResult::Bool { value: true }
        );
        assert_eq!(
            query_from_snapshot(&snap, Query::BlockAt { dim: "minecraft:overworld".into(), x: bx, y: 66, z: bz }),
            QueryResult::Block { state: "minecraft:emerald_block".into() }
        );
        let sec = read_section_from_snapshot(&snap, "minecraft:overworld", cp.x, 4, cp.z)
            .expect("loaded section should be readable");
        assert_eq!(sec.len(), 4096);
        assert_eq!(sec[rine_world::chunk::idx(2, 2, 4)], emerald);
    }

    #[test]
    fn send_title_and_eight_actions_apply_correctly() {
        let mut g = crate::game::redstone::game_tests::setup("plugins-actions");
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let (out_tx, _out_rx) = tokio::sync::mpsc::unbounded_channel();
        let eid = g.alloc_eid();
        let np = crate::net::NewPlayer {
            name: "Alex".into(),
            uuid: uuid::Uuid::new_v4(),
            properties: Vec::new(),
            info: crate::net::ClientInfo::default(),
            inbound: in_rx,
            outbound: out_tx,
            alive: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            backlog: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            addr: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
            saved: None,
        };
        let mut p = crate::game::player::Player::new(np, 0, eid, [0.0, 64.0, 0.0], 0, 8);
        p.out.clear();
        g.by_eid.insert(eid, 0);
        g.players.push(Some(p));

        // 1. SendTitle sends animation + subtitle + title packets (not action bar)
        apply_action(
            &mut g,
            Action::SendTitle {
                player: "Alex".into(),
                title_json: r#"{"text":"Hello"}"#.into(),
                subtitle_json: r#"{"text":"World"}"#.into(),
                fade_in: 5,
                stay: 40,
                fade_out: 10,
            },
        );
        assert_eq!(g.players[0].as_ref().unwrap().out.len(), 3, "expected animation + subtitle + title frames");

        // 2. AddPotionEffect & ClearPotionEffects
        apply_action(
            &mut g,
            Action::AddPotionEffect {
                player: "Alex".into(),
                effect: "speed".into(),
                duration_ticks: 200,
                amplifier: 1,
                ambient: false,
                particles: true,
            },
        );
        assert!(crate::game::survival::combat_fx::entity_has_effect(&g, eid, "minecraft:speed"));
        apply_action(&mut g, Action::ClearPotionEffects { player: "Alex".into() });
        assert!(!crate::game::survival::combat_fx::entity_has_effect(&g, eid, "minecraft:speed"));

        // 3. SetPlayerExp
        apply_action(&mut g, Action::SetPlayerExp { player: "Alex".into(), level: 12, progress: 0.5 });
        let (lvl, prog, _) = super::super::cmd::commands::core::experience::snapshot(&g, eid);
        assert_eq!(lvl, 12);
        assert!((prog - 0.5).abs() < 1e-4);

        // 4. SendPluginMessage (base64 "hi" = "aGk=")
        let before = g.players[0].as_ref().unwrap().out.len();
        apply_action(
            &mut g,
            Action::SendPluginMessage {
                player: "Alex".into(),
                channel: "minecraft:brand".into(),
                payload_b64: "aGk=".into(),
            },
        );
        assert_eq!(g.players[0].as_ref().unwrap().out.len(), before + 1);

        // 5. ShowBossBar & HideBossBar
        apply_action(
            &mut g,
            Action::ShowBossBar {
                id: "test:bar".into(),
                player: "Alex".into(),
                title_json: r#"{"text":"Boss"}"#.into(),
                progress: 0.75,
                color: "red".into(),
                style: "notched_10".into(),
            },
        );
        assert!(g.cs.bossbar.events.contains_key("test:bar"));
        apply_action(&mut g, Action::HideBossBar { id: "test:bar".into(), player: "Alex".into() });
        assert!(g.cs.bossbar.events["test:bar"].players.is_empty());

        // 6. SetEntityVelocity & RemoveEntity on a mob
        let mob_eid = super::super::entity::spawn_mob(&mut g, 0, [0.0, 64.0, 0.0]);
        apply_action(
            &mut g,
            Action::SetEntityVelocity { entity_id: mob_eid, vx: 0.5, vy: 1.0, vz: -0.25 },
        );
        assert_eq!(g.entities.get(mob_eid).unwrap().vel, [0.5, 1.0, -0.25]);
        apply_action(&mut g, Action::RemoveEntity { entity_id: mob_eid });
        assert!(g.entities.get(mob_eid).unwrap().removed);
    }

    #[test]
    fn fawe_bulk_section_and_scatter_actions_mutate_chunk() {
        let mut g = crate::game::redstone::game_tests::setup("plugins-fawe-bulk");
        let cp = rine_world::ChunkPos::of_block(g.spawn[0] as i32, g.spawn[2] as i32);
        let bx = (cp.x << 4) + 3;
        let bz = (cp.z << 4) + 5;
        let diamond = rine_data::get().blocks.parse_state("minecraft:diamond_block").unwrap();
        let gold = rine_data::get().blocks.parse_state("minecraft:gold_block").unwrap();
        let mut states = vec![0u16; 4096];
        states[rine_world::chunk::idx(3, 2, 5)] = diamond;
        apply_action(
            &mut g,
            Action::SetChunkSection {
                dim: "minecraft:overworld".into(),
                cx: cp.x,
                section_y: 4,
                cz: cp.z,
                states,
                notify_clients: false,
            },
        );
        assert_eq!(g.world.get_block(bx, 66, bz), diamond);
        apply_action(
            &mut g,
            Action::SetBlocksBulk {
                dim: "minecraft:overworld".into(),
                coords: vec![[bx + 1, 66, bz]],
                states: vec![gold],
                notify_clients: false,
            },
        );
        assert_eq!(g.world.get_block(bx + 1, 66, bz), gold);
    }
}
