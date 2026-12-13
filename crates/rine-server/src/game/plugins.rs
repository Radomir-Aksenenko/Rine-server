//! Glue between the game loop and the JVM plugin host.
//!
//! Events are posted without blocking; the host ships them to the plugin
//! thread in one batch per tick. Synchronous (cancellable) calls happen only
//! for event kinds some plugin actually subscribed to.
//! Supports rich JSON Text components, full world/entity/player actions,
//! synchronous read [`Query`] execution, `TabCompleter`, `PluginScheduler`,
//! `PermissionStore`, and dynamic hot-reload.

mod emit;
mod nms;
pub use emit::*;

use super::Game;
use crate::stack::Stack;
use ahash::AHashMap;
use base64::Engine as _;
use rine_plugin::{Action, EntitySnapshot, Event, PluginHost, Query, QueryResult};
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
    min_y: i32,
    min_section_y: i32,
    sections: Vec<(u16, Option<Arc<[u16; 4096]>>)>,
    biomes: Vec<[u8; 64]>,
    sky: Vec<Option<Arc<[u8; 2048]>>>,
    block_light: Vec<Option<Arc<[u8; 2048]>>>,
    heightmaps: Box<[[u16; 256]; 4]>,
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
    addr: String,
    ping_ms: i32,
    locale: String,
    brand: String,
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
    registered_cmd_count: usize,
}

/// Pre-populates server config fields in `PluginSnapshot` BEFORE `plugins::start` invokes `onEnable()`,
/// so `Bukkit.getPort()`, `getOnlineMode()`, `getMaxPlayers()`, and `getMotd()` return accurate values during plugin startup.
pub fn init_snapshot_config(online_mode: bool, port: u16, max_players: usize, motd: &str) {
    let mut snap = shared_snapshot().write();
    snap.online_mode = online_mode;
    snap.port = port;
    snap.max_players = max_players;
    snap.motd.clear();
    snap.motd.push_str(motd);
    snap.tps = 20.0;
    snap.mspt = 1.0;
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
                min_y: slot.chunk.min_y(),
                min_section_y: min_sy,
                sections: Vec::with_capacity(slot.chunk.sections.len()),
                biomes: Vec::with_capacity(slot.chunk.sections.len()),
                sky: Vec::with_capacity(slot.chunk.sections.len()),
                block_light: Vec::with_capacity(slot.chunk.sections.len()),
                heightmaps: Box::new([[0u16; 256]; 4]),
            });
            entry.version = ver;
            entry.min_y = slot.chunk.min_y();
            entry.min_section_y = min_sy;
            entry.sections.clear();
            entry.biomes.clear();
            entry.sky.clear();
            entry.block_light.clear();
            for sec in &slot.chunk.sections {
                entry.sections.push((sec.single, sec.blocks.clone()));
                entry.biomes.push(sec.biomes);
                entry.sky.push(sec.sky.clone());
                entry.block_light.push(sec.block_light.clone());
            }
            *entry.heightmaps = [
                slot.chunk.world_surface,
                slot.chunk.motion_blocking,
                slot.chunk.motion_blocking_no_leaves,
                slot.chunk.ocean_floor,
            ];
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
            addr: p.addr.to_string(),
            ping_ms: p.ping_ms,
            locale: p.info.locale.clone(),
            brand: p.info.brand.clone(),
            inventory,
        });
    }

    let ent_list = &rine_data::get().entities.list;
    static ENT_NAMES: OnceLock<Vec<String>> = OnceLock::new();
    let names = ENT_NAMES.get_or_init(|| {
        ent_list.iter().map(|et| format!("minecraft:{}", et.name)).collect()
    });
    snap.entities.clear();
    for e in entities {
        if e.removed {
            continue;
        }
        let entity_type = names.get(e.ty as usize).cloned().unwrap_or_else(|| "minecraft:pig".to_string());
        let hp = match &e.kind {
            super::entity::Kind::Mob(m) => Some(m.health),
            _ => None,
        };
        snap.entities.push(EntitySnapshot {
            entity_id: e.eid,
            entity_type,
            dim: e.dim.key().to_string(),
            pos: e.pos,
            health: hp,
        });
    }
    if !snap.eid_aliases.is_empty() {
        let live_eids: ahash::AHashSet<i32> = snap.entities.iter().map(|e| e.entity_id).collect();
        snap.eid_aliases.retain(|_, real_eid| live_eids.contains(real_eid));
    }
}

fn query_from_snapshot(snap: &PluginSnapshot, q: Query) -> QueryResult {
    match q {
        Query::BlockAt { dim, x, y, z } => {
            let Some(d) = parse_known_dim(&dim) else {
                return QueryResult::NotFound;
            };
            let di = dim_idx(d);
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
                addr: p.addr.clone(),
                ping_ms: p.ping_ms,
                locale: p.locale.clone(),
                brand: p.brand.clone(),
            }
        }
        Query::PlayerInventory { name } => {
            let Some(p) = snap.players.iter().find(|p| p.name.eq_ignore_ascii_case(&name)) else {
                return QueryResult::NotFound;
            };
            QueryResult::Inventory { slots: p.inventory.clone() }
        }
        Query::EntitiesInRadius { dim, x, y, z, radius } => {
            let Some(d) = parse_known_dim(&dim) else {
                return QueryResult::NotFound;
            };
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
            let Some(d) = parse_known_dim(&dim) else {
                return QueryResult::NotFound;
            };
            let di = dim_idx(d);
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
    let codec: Option<(rine_plugin::BlockStateResolverFn, rine_plugin::BlockStateNameFn)> = Some((
        Arc::new(|spec| rine_data::get().blocks.parse_state(spec)),
        Arc::new(|id| Some(block_name(id))),
    ));
    let snap_q = Arc::clone(shared_snapshot());
    let query_handler: Option<rine_plugin::QueryHandlerFn> = Some(Arc::new(move |q| {
        query_from_snapshot(&snap_q.read(), q)
    }));
    let snap_s = Arc::clone(shared_snapshot());
    let section_reader: Option<rine_plugin::SectionReaderFn> = Some(Arc::new(move |dim, cx, sy, cz| {
        read_section_from_snapshot(&snap_s.read(), dim, cx, sy, cz)
    }));
    match PluginHost::start_with_handlers(
        std::path::Path::new(dir),
        codec,
        query_handler,
        section_reader,
    ) {
        Ok(h) => {
            if let Some(ref host) = h {
                host.set_nms_world_callbacks(nms::build_nms_world_callbacks(Arc::clone(shared_snapshot())));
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

/// Returns all command specifications from loaded plugins for registration into `Commands`.
pub fn command_specs(plugins: Option<&PluginHost>) -> Vec<rine_plugin::PluginCommandSpec> {
    let Some(h) = plugins else { return Vec::new() };
    h.commands()
        .into_iter()
        .map(|name| h.command_spec(&name).unwrap_or_else(|| rine_plugin::PluginCommandSpec::simple(name)))
        .collect()
}

fn register_plugin_specs(cmds: &mut super::cmd::Commands, specs: &[rine_plugin::PluginCommandSpec]) {
    for spec in specs {
        let aliases: Vec<&str> = spec.aliases.iter().map(String::as_str).collect();
        let subs: Vec<&str> = spec.subcommands.iter().map(String::as_str).collect();
        cmds.add_plugin_command_full(&spec.name, spec.min_op_level, &aliases, &subs);
    }
}

/// Hot-reloads all JVM plugins and refreshes registered plugin commands in `g.cmds`.
pub fn reload(g: &mut Game) -> anyhow::Result<()> {
    let Some(h) = &g.plugins else {
        return Ok(());
    };
    h.reload()?;
    let specs = command_specs(g.plugins.as_ref());
    register_plugin_specs(&mut g.cmds, &specs);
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

fn parse_known_dim(dim: &str) -> Option<DimensionId> {
    if let Some(d) = DimensionId::from_key(dim) {
        return Some(d);
    }
    match dim {
        "world" | "overworld" => Some(DimensionId::Overworld),
        "world_nether" | "the_nether" | "nether" => Some(DimensionId::Nether),
        "world_the_end" | "the_end" | "end" => Some(DimensionId::End),
        _ => None,
    }
}

fn resolve_world<'a>(g: &'a Game, dim: &str) -> Option<&'a super::world::World> {
    match parse_known_dim(dim) {
        Some(d) => Some(g.dim_world(d)),
        None => g.world_by_key(dim),
    }
}

fn resolve_world_mut<'a>(g: &'a mut Game, dim: &str) -> Option<&'a mut super::world::World> {
    match parse_known_dim(dim) {
        Some(d) => Some(g.dim_world_mut(d)),
        None => g.world_by_key_mut(dim),
    }
}

fn parse_dim(dim: &str) -> DimensionId {
    parse_known_dim(dim).unwrap_or(DimensionId::Overworld)
}

/// Emits `Event::Quit` and prunes per-player PDC entries from the plugin snapshot.
pub fn on_player_quit(plugins: Option<&PluginHost>, name: &str, uuid: uuid::Uuid) {
    post(plugins, Event::Quit { name: name.to_string() });
    shared_snapshot().write().pdc.remove(&format!("player:{uuid}"));
}

/// Synchronous read-only world/player/entity/scoreboard/permission query API for plugins.
pub fn query(g: &Game, q: Query) -> QueryResult {
    match q {
        Query::BlockAt { dim, x, y, z } => {
            let Some(w) = resolve_world(g, &dim) else {
                return QueryResult::NotFound;
            };
            let st = w.get_block(x, y, z);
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
                addr: p.addr.to_string(),
                ping_ms: p.ping_ms,
                locale: p.info.locale.clone(),
                brand: p.info.brand.clone(),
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
            if resolve_world(g, &dim).is_none() {
                return QueryResult::NotFound;
            }
            let Some(d) = parse_known_dim(&dim) else {
                return QueryResult::Entities { entities: Vec::new() };
            };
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
            let Some(w) = resolve_world(g, &dim) else {
                return QueryResult::NotFound;
            };
            QueryResult::WorldInfo {
                tick: g.tick,
                day_time: g.day_time,
                raining: g.cs.world.weather.rain_level > 0.2,
                thundering: g.cs.world.weather.thunder_level > 0.2,
                online_players: g.players.iter().flatten().count(),
                loaded_chunks: w.chunks.len(),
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
            let loaded = resolve_world(g, &dim)
                .is_some_and(|w| w.chunks.contains_key(&rine_world::ChunkPos::new(cx, cz)));
            QueryResult::Bool { value: loaded }
        }
        Query::BiomeAt { dim, x, y, z } => {
            let d = parse_dim(&dim);
            let bid = resolve_world(g, &dim).map(|w| w.biome_at(x, y, z));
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
    let (actions, dynamic_specs) = match &g.plugins {
        Some(h) => {
            h.post(Event::ServerTick { tick: g.tick });
            let acts = h.tick_at(g.tick);
            let cmds = h.commands();
            let prev = shared_snapshot().read().registered_cmd_count;
            let specs = if cmds.len() != prev {
                shared_snapshot().write().registered_cmd_count = cmds.len();
                Some(command_specs(Some(h)))
            } else {
                None
            };
            (acts, specs)
        }
        None => return,
    };
    if let Some(specs) = dynamic_specs {
        register_plugin_specs(&mut g.cmds, &specs);
    }
    for a in actions {
        apply_action(g, a);
    }
}

#[inline]
fn find_player_mut<'a>(players: &'a mut [Option<super::player::Player>], name: &str) -> Option<&'a mut super::player::Player> {
    players.iter_mut().flatten().find(|p| p.name.eq_ignore_ascii_case(name))
}

fn msg_player(players: &mut [Option<super::player::Player>], player: &str, raw: &str) {
    let msg = parse_component_text(raw);
    if let Some(p) = find_player_mut(players, player) {
        p.msg(&msg);
    }
}

fn kick_player(players: &mut [Option<super::player::Player>], player: &str, reason: String) {
    if let Some(p) = find_player_mut(players, player) {
        p.kick = Some(reason);
    }
}

fn set_player_health(players: &mut [Option<super::player::Player>], player: &str, health: f32, food: Option<i32>) {
    if let Some(p) = find_player_mut(players, player) {
        p.health = health.clamp(0.0, 20.0);
        if let Some(f) = food {
            p.food = f.clamp(0, 20);
        }
        let (h, f, sat) = (p.health, p.food, p.saturation);
        p.send(crate::out::set_health(h, f, sat));
    }
}

fn send_player_action_bar(players: &mut [Option<super::player::Player>], player: &str, text_json: &str) {
    let txt = parse_component_text(text_json);
    if let Some(p) = find_player_mut(players, player) {
        p.send(crate::out::action_bar(&txt));
    }
}

fn send_player_title(
    players: &mut [Option<super::player::Player>],
    player: &str,
    title_json: &str,
    subtitle_json: &str,
    fade_in: i32,
    stay: i32,
    fade_out: i32,
) {
    let Some(p) = find_player_mut(players, player) else { return };
    p.send(packet(C_SET_TITLES_ANIMATION, |b| {
        b.w_i32(fade_in);
        b.w_i32(stay);
        b.w_i32(fade_out);
    }));
    if !subtitle_json.is_empty() {
        let sub = parse_component_text(subtitle_json);
        p.send(packet(C_SET_SUBTITLE_TEXT, |b| crate::out::write_text(b, &sub)));
    }
    if !title_json.is_empty() {
        let title = parse_component_text(title_json);
        p.send(packet(C_SET_TITLE_TEXT, |b| crate::out::write_text(b, &title)));
    }
}

fn set_player_gamemode(players: &mut [Option<super::player::Player>], player: &str, gamemode: &str) {
    let gm: u8 = match gamemode.to_ascii_lowercase().as_str() {
        "creative" | "1" => 1,
        "adventure" | "2" => 2,
        "spectator" | "3" => 3,
        _ => 0,
    };
    if let Some(p) = find_player_mut(players, player) {
        p.gamemode = gm;
        p.send(crate::out::game_event(3, gm as f32));
    }
}

fn clear_player_inventory(players: &mut [Option<super::player::Player>], player: &str) {
    if let Some(p) = find_player_mut(players, player) {
        for s in p.inv.slots.iter_mut() {
            *s = Stack::EMPTY;
        }
        let pkt = p.inventory_packet();
        p.send(pkt);
    }
}

fn set_player_inventory_slot(
    players: &mut [Option<super::player::Player>],
    player: &str,
    slot: usize,
    item: &str,
    count: i32,
    components_snbt: Option<&str>,
) {
    let Some(p) = find_player_mut(players, player) else { return };
    if slot >= p.inv.slots.len() {
        return;
    }
    let st = if count <= 0 || item == "minecraft:air" || item == "air" {
        Some(Stack::EMPTY)
    } else {
        parse_plugin_stack(item, count.clamp(0, 64), components_snbt)
            .or_else(|| rine_data::get().items.by_name(item).map(|def| Stack::new(def.id, count.clamp(0, 64))))
    };
    if let Some(stack) = st {
        p.inv.slots[slot] = stack;
        let pkt = p.inventory_packet();
        p.send(pkt);
    }
}

fn send_plugin_payload(players: &mut [Option<super::player::Player>], player: &str, channel: &str, payload_b64: &str) {
    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(payload_b64.as_bytes()) {
        if let Some(p) = find_player_mut(players, player) {
            p.send(crate::out::custom_payload(channel, &bytes));
        }
    }
}

fn send_raw_packet(players: &mut [Option<super::player::Player>], player: &str, data: &[u8]) {
    if !data.is_empty() {
        if let Some(p) = find_player_mut(players, player) {
            p.send_post_netty(bytes::BytesMut::from(data));
        }
    }
}

fn inject_inbound_packet(players: &mut [Option<super::player::Player>], player: &str, data: &[u8]) {
    if !data.is_empty() {
        if let Some(p) = find_player_mut(players, player) {
            p.push_injected_inbound(bytes::BytesMut::from(data));
        }
    }
}

fn send_block_change(players: &mut [Option<super::player::Player>], player: &str, x: i32, y: i32, z: i32, block: &str) {
    if let Some(st) = rine_data::get().blocks.parse_state(block) {
        if let Some(p) = find_player_mut(players, player) {
            p.send(crate::out::block_update(BlockPos::new(x, y, z), st));
        }
    }
}

fn apply_chunk_section(
    world: &mut super::world::World,
    d: Option<DimensionId>,
    cx: i32,
    section_y: i32,
    cz: i32,
    states: &[u16],
    notify_clients: bool,
) -> Option<(DimensionId, bytes::Bytes, Vec<usize>)> {
    if states.len() != 4096 {
        return None;
    }
    let cp = ChunkPos::new(cx, cz);
    let mut updated = false;
    if let Some(slot) = world.chunks.get_mut(&cp) {
        let idx_sec = section_y - slot.chunk.min_section_y();
        if idx_sec >= 0 && (idx_sec as usize) < slot.chunk.sections.len() {
            let mut arr = [0u16; 4096];
            arr.copy_from_slice(states);
            let sec = &mut slot.chunk.sections[idx_sec as usize];
            sec.blocks = Some(Arc::new(arr));
            sec.single = arr[0];
            slot.chunk.finish_bulk();
            updated = true;
        }
    }
    if updated && notify_clients {
        encode_chunk_for_viewers(world, d, cp)
    } else {
        None
    }
}

fn apply_blocks_bulk(
    world: &mut super::world::World,
    d: Option<DimensionId>,
    coords: &[[i32; 3]],
    states: &[u16],
    notify_clients: bool,
) -> Vec<(DimensionId, bytes::Bytes, Vec<usize>)> {
    let mut touched: ahash::AHashSet<ChunkPos> = ahash::AHashSet::new();
    for (pos, &st) in coords.iter().zip(states.iter()) {
        let cp = ChunkPos::of_block(pos[0], pos[2]);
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
    let mut frames = Vec::new();
    if notify_clients {
        for cp in touched {
            if let Some(pkt) = encode_chunk_for_viewers(world, d, cp) {
                frames.push(pkt);
            }
        }
    }
    frames
}

fn add_passenger(entities: &mut super::entity::Entities, players: &mut [Option<super::player::Player>], vehicle_id: i32, passenger_id: i32) {
    let (vid, pid) = (resolve_eid(vehicle_id), resolve_eid(passenger_id));
    if vid != pid {
        let plist = {
            let v = entities.passengers.entry(vid).or_default();
            if !v.contains(&pid) {
                v.push(pid);
            }
            v.clone()
        };
        if let Some(e) = entities.get_mut(pid) {
            e.vehicle_eid = vid;
        }
        broadcast_passengers(players, vid, &plist);
    }
}

fn remove_passenger(entities: &mut super::entity::Entities, players: &mut [Option<super::player::Player>], vehicle_id: i32, passenger_id: i32) {
    let (vid, pid) = (resolve_eid(vehicle_id), resolve_eid(passenger_id));
    if let Some(plist) = entities.passengers.get_mut(&vid).map(|v| {
        v.retain(|&id| id != pid);
        v.clone()
    }) {
        if let Some(e) = entities.get_mut(pid) {
            e.vehicle_eid = 0;
        }
        broadcast_passengers(players, vid, &plist);
    }
}

fn eject_passengers(entities: &mut super::entity::Entities, players: &mut [Option<super::player::Player>], entity_id: i32) {
    let eid = resolve_eid(entity_id);
    if let Some(plist) = entities.passengers.remove(&eid) {
        for &pe in &plist {
            if let Some(e) = entities.get_mut(pe) {
                e.vehicle_eid = 0;
            }
        }
        broadcast_passengers(players, eid, &[]);
    }
}

#[allow(clippy::too_many_arguments)]
fn set_entity_flags(
    entities: &mut super::entity::Entities,
    players: &mut [Option<super::player::Player>],
    entity_id: i32,
    no_gravity: Option<bool>,
    invisible: Option<bool>,
    silent: Option<bool>,
    custom_name: Option<String>,
    custom_name_visible: Option<bool>,
) {
    let entity_id = resolve_eid(entity_id);
    if let Some(e) = entities.get_mut(entity_id) {
        if let Some(ng) = no_gravity {
            e.no_gravity = ng;
        }
        let mut m = crate::out::Meta::new(entity_id);
        if let Some(inv) = invisible {
            m = m.byte(0, if inv { 0x20 } else { 0 });
        }
        if let Some(cn) = custom_name {
            let t = (!cn.is_empty()).then(|| parse_component_text(&cn));
            m = m.opt_text(2, t.as_ref());
        }
        if let Some(cnv) = custom_name_visible {
            m = m.boolean(3, cnv);
        }
        if let Some(s) = silent {
            m = m.boolean(4, s);
        }
        if let Some(ng) = no_gravity {
            m = m.boolean(5, ng);
        }
        let frame = crate::out::frame(m.finish());
        let dim = e.dim;
        for p in players.iter_mut().flatten() {
            if p.dim == dim {
                p.send_frame(frame.clone());
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_particle_frame(
    players: &mut [Option<super::player::Player>],
    player: Option<&str>,
    dim: &str,
    particle: &str,
    pos: [f64; 3],
    count: i32,
    off: [f32; 3],
    speed: f32,
) {
    let pid = rine_data::get().registries.synced("minecraft:particle_type").id(particle).unwrap_or(0);
    let frame = crate::out::frame(crate::out::level_particles(pid, false, pos, off, speed, count.max(0)));
    if let Some(pn) = player {
        if let Some(p) = find_player_mut(players, pn) {
            p.send_frame(frame);
        }
    } else {
        let d = parse_dim(dim);
        for p in players.iter_mut().flatten() {
            if p.dim == d {
                p.send_frame(frame.clone());
            }
        }
    }
}

fn send_frame_target(players: &mut [Option<super::player::Player>], player: Option<&str>, frame: bytes::Bytes) {
    if let Some(pn) = player {
        if let Some(p) = find_player_mut(players, pn) {
            p.send_frame(frame);
        }
    } else {
        for p in players.iter_mut().flatten() {
            p.send_frame(frame.clone());
        }
    }
}

fn send_scoreboard_objective(
    players: &mut [Option<super::player::Player>],
    player: Option<&str>,
    name: &str,
    mode: u8,
    display_json: &str,
    display_slot: Option<i32>,
) {
    let disp = parse_component_text(display_json);
    let obj_frame = crate::out::frame(packet(rine_protocol::ids::play::C_SET_OBJECTIVE, |b| {
        b.w_str(name);
        b.w_u8(mode);
        if mode == 0 || mode == 2 {
            crate::out::write_text(b, &disp);
            b.w_varint(0);
            b.w_bool(false);
        }
    }));
    let slot_frame = display_slot.map(|sl| {
        crate::out::frame(packet(rine_protocol::ids::play::C_SET_DISPLAY_OBJECTIVE, |b| {
            b.w_varint(sl);
            b.w_str(if mode == 1 { "" } else { name });
        }))
    });
    send_frame_target(players, player, obj_frame);
    if let Some(sf) = slot_frame {
        send_frame_target(players, player, sf);
    }
}

fn send_scoreboard_score(
    players: &mut [Option<super::player::Player>],
    player: Option<&str>,
    holder: &str,
    objective: &str,
    score: Option<i32>,
) {
    let frame = match score {
        Some(v) => crate::out::frame(packet(rine_protocol::ids::play::C_SET_SCORE, |b| {
            b.w_str(holder);
            b.w_str(objective);
            b.w_varint(v);
            b.w_bool(false);
            b.w_bool(false);
        })),
        None => crate::out::frame(packet(rine_protocol::ids::play::C_RESET_SCORE, |b| {
            b.w_str(holder);
            b.w_bool(true);
            b.w_str(objective);
        })),
    };
    send_frame_target(players, player, frame);
}

fn set_pdc_entry(scope: String, key: String, value: Option<String>) {
    let mut snap = shared_snapshot().write();
    match value {
        Some(v) => {
            snap.pdc.entry(scope).or_default().insert(key, v);
        }
        None => {
            if let Some(m) = snap.pdc.get_mut(&scope) {
                m.remove(&key);
                if m.is_empty() {
                    snap.pdc.remove(&scope);
                }
            }
        }
    }
}

fn try_add_to_player_inv(players: &mut [Option<super::player::Player>], slot: usize, stack: Stack) -> i32 {
    if let Some(p) = players.get_mut(slot).and_then(|o| o.as_mut()) {
        let left = p.inv.add(stack);
        let inv = p.inventory_packet();
        p.send(inv);
        left
    } else {
        0
    }
}

/// Applies one plugin [`Action`] against live `Game` state.
pub fn apply_action(g: &mut Game, a: Action) {
    match a {
        Action::Broadcast(s) => g.broadcast_msg(&parse_component_text(&s)),
        Action::BroadcastComponent { text_json } => g.broadcast_msg(&parse_component_text(&text_json)),
        Action::Message { player, text } => msg_player(&mut g.players, &player, &text),
        Action::MessageComponent { player, text_json } => msg_player(&mut g.players, &player, &text_json),
        Action::SetBlock { x, y, z, block } => {
            if let Some(st) = rine_data::get().blocks.parse_state(&block) {
                g.world.set_block(BlockPos::new(x, y, z), st);
            }
        }
        Action::SetBlockIn { dim, x, y, z, block } => {
            if let Some(st) = rine_data::get().blocks.parse_state(&block) {
                if let Some(w) = resolve_world_mut(g, &dim) {
                    w.set_block(BlockPos::new(x, y, z), st);
                }
            }
        }
        Action::Teleport { player, x, y, z } => {
            if let Some(p) = find_player_mut(&mut g.players, &player) {
                let (yaw, pitch) = (p.yaw, p.pitch);
                p.teleport(x, y, z, yaw, pitch);
            }
        }
        Action::TeleportFull { player, dim, x, y, z, yaw, pitch } => {
            if let Some(s) = g.find_player(&player) {
                let cur_dim = g.players.get(s).and_then(|o| o.as_ref()).map(|p| p.dim);
                let target_dim = dim.as_deref().map(parse_dim).or(cur_dim).unwrap_or(DimensionId::Overworld);
                let (cy, cp) = g.players.get(s).and_then(|o| o.as_ref()).map_or((0.0, 0.0), |p| (p.yaw, p.pitch));
                let (ny, np) = (yaw.unwrap_or(cy), pitch.unwrap_or(cp));
                if Some(target_dim) != cur_dim {
                    super::dimension::change_dimension(g, s, target_dim, [x, y, z], ny, np, 3, false, false);
                } else if let Some(p) = g.player(s) {
                    p.teleport(x, y, z, ny, np);
                }
            }
        }
        Action::Give { player, item, count } => {
            if let Some(s) = g.find_player(&player) {
                if let Some(stack) = parse_plugin_stack(&item, count.max(1), None) {
                    let left = try_add_to_player_inv(&mut g.players, s, stack.clone());
                    if left > 0 {
                        super::entity::drop_from_player(g, s, stack.with_count(left.min(64)), false);
                    }
                }
            }
        }
        Action::GiveWithComponents { player, item, count, components_snbt } => {
            if let Some(s) = g.find_player(&player) {
                if let Some(stack) = parse_plugin_stack(&item, count.max(1), components_snbt.as_deref()) {
                    let left = try_add_to_player_inv(&mut g.players, s, stack.clone());
                    if left > 0 {
                        super::entity::drop_from_player(g, s, stack.with_count(left.min(64)), false);
                    }
                }
            }
        }
        Action::Kick { player, reason } => kick_player(&mut g.players, &player, reason),
        Action::RunCommand { player, line } => {
            if let Some(s) = g.find_player(&player) {
                super::cmd::player_command(g, s, line.trim_start_matches('/'));
            }
        }
        Action::RunConsoleCommand { line } => super::cmd::console_command(g, line.trim_start_matches('/')),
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
        Action::SetPlayerHealth { player, health, food } => set_player_health(&mut g.players, &player, health, food),
        Action::PlaySound { player, dim, sound, x, y, z, volume, pitch } => {
            let d = parse_dim(&dim);
            let seed = g.tick as i64;
            if let Some(pname) = player {
                if let Some(sid) = rine_data::get().registries.id("minecraft:sound_event", &sound) {
                    if let Some(p) = find_player_mut(&mut g.players, &pname) {
                        p.send(crate::out::sound(sid, 0, x, y, z, volume, pitch, seed));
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
                    if virt_id < 0 {
                        shared_snapshot().write().eid_aliases.insert(virt_id, real_eid);
                    }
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
        Action::SendActionBar { player, text_json } => send_player_action_bar(&mut g.players, &player, &text_json),
        Action::SendTitle { player, title_json, subtitle_json, fade_in, stay, fade_out } => {
            send_player_title(&mut g.players, &player, &title_json, &subtitle_json, fade_in, stay, fade_out);
        }
        Action::SetGameMode { player, gamemode } => set_player_gamemode(&mut g.players, &player, &gamemode),
        Action::SetWorldTime { time, .. } => g.day_time = time,
        Action::SetWorldWeather { raining, thundering, duration_ticks, .. } => {
            g.cs.world.weather.raining = raining;
            g.cs.world.weather.thundering = thundering;
            g.cs.world.weather.rain = duration_ticks.max(0);
        }
        Action::ClearInventory { player } => clear_player_inventory(&mut g.players, &player),
        Action::SetInventorySlot { player, slot, item, count } => {
            set_player_inventory_slot(&mut g.players, &player, slot, &item, count, None);
        }
        Action::SetInventorySlotComponents { player, slot, item, count, components_snbt } => {
            set_player_inventory_slot(&mut g.players, &player, slot, &item, count, components_snbt.as_deref());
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
            if entity_id < 0 {
                shared_snapshot().write().eid_aliases.remove(&entity_id);
            }
            if let Some(e) = g.entities.get_mut(real_id) {
                e.removed = true;
            }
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
            send_plugin_payload(&mut g.players, &player, &channel, &payload_b64);
        }
        Action::ShowBossBar { id, player, title_json, progress, color, style } => {
            if let Some(p) = find_player_mut(&mut g.players, &player) {
                show_plugin_bossbar(&mut g.cs.bossbar.events, p, &id, &title_json, progress, &color, &style);
            }
        }
        Action::HideBossBar { id, player } => {
            if let Some(p) = find_player_mut(&mut g.players, &player) {
                hide_plugin_bossbar(&mut g.cs.bossbar.events, p, &id);
            }
        }
        Action::SendRawPacket { player, data } => send_raw_packet(&mut g.players, &player, &data),
        Action::InjectInboundPacket { player, data } => inject_inbound_packet(&mut g.players, &player, &data),
        Action::SetChunkSection { dim, cx, section_y, cz, states, notify_clients } => {
            let opt_d = parse_known_dim(&dim);
            let pkt = resolve_world_mut(g, &dim)
                .and_then(|world| apply_chunk_section(world, opt_d, cx, section_y, cz, &states, notify_clients));
            if let Some((d, frame, viewers)) = pkt {
                deliver_chunk_frame(&mut g.players, d, frame, &viewers);
            }
        }
        Action::SetBlocksBulk { dim, coords, states, notify_clients } => {
            let opt_d = parse_known_dim(&dim);
            let pkts = resolve_world_mut(g, &dim)
                .map(|world| apply_blocks_bulk(world, opt_d, &coords, &states, notify_clients))
                .unwrap_or_default();
            for (d, frame, viewers) in pkts {
                deliver_chunk_frame(&mut g.players, d, frame, &viewers);
            }
        }
        Action::RefreshChunk { dim, cx, cz } => {
            let opt_d = parse_known_dim(&dim);
            let pkt = resolve_world(g, &dim)
                .and_then(|w| encode_chunk_for_viewers(w, opt_d, ChunkPos::new(cx, cz)));
            if let Some((d, frame, viewers)) = pkt {
                deliver_chunk_frame(&mut g.players, d, frame, &viewers);
            }
        }
        Action::AddPassenger { vehicle_id, passenger_id } => add_passenger(&mut g.entities, &mut g.players, vehicle_id, passenger_id),
        Action::RemovePassenger { vehicle_id, passenger_id } => remove_passenger(&mut g.entities, &mut g.players, vehicle_id, passenger_id),
        Action::EjectPassengers { entity_id } => eject_passengers(&mut g.entities, &mut g.players, entity_id),
        Action::SetEntityFlags { entity_id, no_gravity, invisible, invulnerable: _, silent, custom_name, custom_name_visible } => {
            set_entity_flags(&mut g.entities, &mut g.players, entity_id, no_gravity, invisible, silent, custom_name, custom_name_visible);
        }
        Action::SendBlockChange { player, x, y, z, block } => send_block_change(&mut g.players, &player, x, y, z, &block),
        Action::SpawnParticle { player, dim, particle, x, y, z, count, dx, dy, dz, speed } => {
            spawn_particle_frame(&mut g.players, player.as_deref(), &dim, &particle, [x, y, z], count, [dx, dy, dz], speed);
        }
        Action::ScoreboardObjective { player, name, mode, display_json, display_slot } => {
            send_scoreboard_objective(&mut g.players, player.as_deref(), &name, mode, &display_json, display_slot);
        }
        Action::ScoreboardScore { player, holder, objective, score } => {
            send_scoreboard_score(&mut g.players, player.as_deref(), &holder, &objective, score);
        }
        Action::SetPdcEntry { scope, key, value } => set_pdc_entry(scope, key, value),
        Action::OpenVirtualInventory { player, rows, title_json, slots } => {
            if let Some(pslot) = g.find_player(&player) {
                let r = rows.clamp(1, 6);
                let mut items = vec![Stack::EMPTY; (r as usize) * 9];
                for (idx, item, count, snbt) in slots {
                    if idx < items.len() && count > 0 {
                        if let Some(st) = parse_plugin_stack(&item, count, snbt.as_deref()) {
                            items[idx] = st;
                        }
                    }
                }
                let title = parse_component_text(&title_json);
                super::containers::open_virtual_store(g, pslot, r, title, items);
            }
        }
        Action::SetVirtualInventorySlot { player, slot, item, count, components_snbt } => {
            if let Some(pslot) = g.find_player(&player) {
                let stack = if count <= 0 || item == "minecraft:air" || item == "air" {
                    Stack::EMPTY
                } else {
                    parse_plugin_stack(&item, count, components_snbt.as_deref()).unwrap_or(Stack::EMPTY)
                };
                super::containers::set_virtual_slot(g, pslot, slot, stack);
            }
        }
        Action::CloseVirtualInventory { player } => {
            if let Some(pslot) = g.find_player(&player) {
                super::containers::close_virtual_store(g, pslot);
            }
        }
        Action::ScoreboardTeam {
            player,
            name,
            mode,
            display_json,
            prefix_json,
            suffix_json,
            nametag_visibility,
            collision_rule,
            color,
            friendly_flags,
            members,
        } => {
            let frame = encode_team_frame(
                &name,
                mode,
                &display_json,
                &prefix_json,
                &suffix_json,
                &nametag_visibility,
                &collision_rule,
                &color,
                friendly_flags,
                &members,
            );
            send_frame_target(&mut g.players, player.as_deref(), frame);
        }
        Action::SetChunkBiomes { dim, cx, section_y, cz, biomes, notify_clients } => {
            let opt_d = parse_known_dim(&dim);
            let pkt = resolve_world_mut(g, &dim)
                .and_then(|world| nms::apply_set_chunk_biomes(world, opt_d, cx, section_y, cz, &biomes, notify_clients));
            if let Some((d, frame, viewers)) = pkt {
                deliver_chunk_frame(&mut g.players, d, frame, &viewers);
            }
        }
        Action::SetSectionLight { dim, cx, section_y, cz, sky, data, notify_clients } => {
            let opt_d = parse_known_dim(&dim);
            let pkt = resolve_world_mut(g, &dim)
                .and_then(|world| nms::apply_set_section_light(world, opt_d, cx, section_y, cz, sky, &data, notify_clients));
            if let Some((d, frame, viewers)) = pkt {
                deliver_chunk_frame(&mut g.players, d, frame, &viewers);
            }
        }
        Action::RelightChunks { dim, chunks, notify_clients } => {
            let opt_d = parse_known_dim(&dim);
            let pkts = resolve_world_mut(g, &dim)
                .map(|world| nms::apply_relight_chunks(world, opt_d, &chunks, notify_clients))
                .unwrap_or_default();
            for (d, frame, viewers) in pkts {
                deliver_chunk_frame(&mut g.players, d, frame, &viewers);
            }
        }
        Action::SetMobAiState { entity_id, no_ai, persistent, aware, target_eid } => {
            nms::apply_set_mob_ai_state(&mut g.entities, &mut g.players, &g.by_eid, entity_id, no_ai, persistent, aware, target_eid);
        }
        Action::MutateMobGoals { entity_id, target_selector, op } => {
            nms::apply_mutate_mob_goals(&mut g.entities, entity_id, target_selector, op);
        }
        Action::MobControl { entity_id, move_to, look_at, jump, stop_nav } => {
            nms::apply_mob_control(&mut g.entities, entity_id, move_to, look_at, jump, stop_nav);
        }
    }
}

fn parse_plugin_stack(item: &str, count: i32, components_snbt: Option<&str>) -> Option<Stack> {
    let spec = match components_snbt {
        Some(c) if !c.is_empty() => format!("{item}[{c}]"),
        _ => item.to_string(),
    };
    if let Ok(parsed) = rine_command::args::item::parse_item_stack(&mut rine_command::Reader::new(&spec)) {
        if let Some(id) = super::items::id(&parsed.item) {
            let (damage, patch) = crate::components::patch_from_cmd_args(&parsed.components).unwrap_or((0, None));
            return Some(Stack::with_patch(id, count.clamp(1, 99), damage, patch));
        }
    }
    let id = super::items::id(item)?;
    Some(Stack::new(id, count.clamp(1, 99)))
}

#[allow(clippy::too_many_arguments)]
fn encode_team_frame(
    name: &str,
    mode: u8,
    display_json: &str,
    prefix_json: &str,
    suffix_json: &str,
    nametag_visibility: &str,
    collision_rule: &str,
    color: &str,
    friendly_flags: u8,
    members: &[String],
) -> bytes::Bytes {
    let vis_id: i32 = match nametag_visibility {
        "never" => 1,
        "hideForOtherTeams" | "hide_for_other_teams" => 2,
        "hideForOwnTeam" | "hide_for_own_team" => 3,
        _ => 0,
    };
    let col_rule_id: i32 = match collision_rule {
        "never" => 1,
        "pushOtherTeams" | "push_other_teams" => 2,
        "pushOwnTeam" | "push_own_team" => 3,
        _ => 0,
    };
    let color_id: i32 = match color.to_ascii_lowercase().as_str() {
        "black" => 0,
        "dark_blue" => 1,
        "dark_green" => 2,
        "dark_aqua" => 3,
        "dark_red" => 4,
        "dark_purple" => 5,
        "gold" => 6,
        "gray" => 7,
        "dark_gray" => 8,
        "blue" => 9,
        "green" => 10,
        "aqua" => 11,
        "red" => 12,
        "light_purple" => 13,
        "yellow" => 14,
        "white" => 15,
        _ => 21, // RESET
    };
    let disp = parse_component_text(display_json);
    let pref = parse_component_text(prefix_json);
    let suff = parse_component_text(suffix_json);
    crate::out::frame(packet(rine_protocol::ids::play::C_SET_PLAYER_TEAM, |b| {
        b.w_str(name);
        b.w_u8(mode);
        if mode == 0 || mode == 2 {
            crate::out::write_text(b, &disp);
            b.w_u8(friendly_flags);
            b.w_varint(vis_id);
            b.w_varint(col_rule_id);
            b.w_varint(color_id);
            crate::out::write_text(b, &pref);
            crate::out::write_text(b, &suff);
        }
        if mode == 0 || mode == 3 || mode == 4 {
            b.w_varint(members.len() as i32);
            for m in members {
                b.w_str(m);
            }
        }
    }))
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
    if !events.contains_key(id) && events.len() >= 256 {
        let evict = events
            .iter()
            .find(|(_, b)| b.players.is_empty())
            .map(|(k, _)| k.clone())
            .or_else(|| events.keys().next().cloned());
        if let Some(evict) = evict {
            events.remove(&evict);
        }
    }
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

fn encode_chunk_for_viewers(
    world: &super::world::World,
    d: Option<DimensionId>,
    cp: rine_world::ChunkPos,
) -> Option<(DimensionId, bytes::Bytes, Vec<usize>)> {
    let d = d?;
    let slot = world.chunks.get(&cp)?;
    if slot.viewers.is_empty() {
        return None;
    }
    let mut buf = bytes::BytesMut::with_capacity(16 * 1024);
    rine_world::encode::encode_chunk_packet(&slot.chunk, &mut buf);
    let viewers: Vec<usize> = slot.viewers.iter().copied().collect();
    Some((d, crate::out::frame(buf), viewers))
}

fn deliver_chunk_frame(
    players: &mut [Option<super::player::Player>],
    d: DimensionId,
    frame: bytes::Bytes,
    viewers: &[usize],
) {
    for &pslot in viewers {
        if let Some(p) = players.get_mut(pslot).and_then(|o| o.as_mut()) {
            if p.dim == d {
                p.send_frame(frame.clone());
            }
        }
    }
}

pub fn block_name(state: u16) -> String {
    rine_data::get().blocks.block_of(state).name.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emit_helpers_are_noop_without_plugins() {
        assert!(!emit_entity_damage(None, 1, "minecraft:zombie", "player", 5.0, Some("Steve")));
        emit_entity_death(None, 1, "minecraft:zombie", Some("Steve"));
        emit_player_death(None, "Steve", "Steve fell from a high place", None);
        assert!(!emit_inventory_click_rich(None, "Steve", 0, 36, 0, 0, "minecraft:diamond", 1, false));
        assert!(!emit_entity_spawn(None, 2, "minecraft:cow", DimensionId::Overworld, [0.0, 64.0, 0.0]));
        assert!(!emit_explosion(None, DimensionId::Overworld, [0.0, 64.0, 0.0], 4.0, 12));
        assert!(!emit_weather_change(None, DimensionId::Overworld, true, false));
        emit_chunk_load(None, DimensionId::Overworld, 0, 0, true);
        emit_chunk_unload(None, DimensionId::Overworld, 0, 0);
        assert!(!check_login_hooks(None, "Steve", uuid::Uuid::nil(), "localhost", "127.0.0.1"));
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
