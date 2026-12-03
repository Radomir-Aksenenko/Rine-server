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
use rine_plugin::{Action, EntitySnapshot, Event, PluginHost, Query, QueryResult, SyncKind};
use rine_protocol::text::Text;
use rine_protocol::BlockPos;
use rine_world::DimensionId;

pub fn start(dir: &str) -> Option<PluginHost> {
    let _ = std::fs::create_dir_all(dir);
    match PluginHost::start(std::path::Path::new(dir)) {
        Ok(h) => {
            if h.is_some() {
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

/// Hot-reloads all JVM plugins and refreshes registered plugin commands in `g.cmds`.
pub fn reload(g: &mut Game) -> anyhow::Result<()> {
    let Some(h) = &g.plugins else {
        return Ok(());
    };
    h.reload()?;
    let cmds = h.commands();
    for name in cmds {
        if let Some(spec) = h.command_spec(&name) {
            let aliases: Vec<&str> = spec.aliases.iter().map(String::as_str).collect();
            let subs: Vec<&str> = spec.subcommands.iter().map(String::as_str).collect();
            g.cmds.add_plugin_command_full(&spec.name, spec.min_op_level, &aliases, &subs);
        } else {
            g.cmds.add_plugin_command(&name);
        }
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
    }
}

/// Apply actions produced by plugins and due `PluginScheduler` tasks since the last tick.
pub fn tick(g: &mut Game) {
    let actions = match &g.plugins {
        Some(h) => h.tick_at(g.tick),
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
        Action::SpawnEntity { entity_type, dim, x, y, z, nbt_snbt } => {
            let mut src = super::cmd::source::Source::console(g);
            src.dim = parse_dim(&dim).key();
            let nbt = nbt_snbt
                .as_deref()
                .and_then(|s| rine_command::args::snbt::parse_compound(&mut rine_command::Reader::new(s)).ok())
                .unwrap_or_else(rine_protocol::nbt::Tag::compound);
            let _ = super::cmd::commands::summon::create_entity(g, &src, &entity_type, [x, y, z], &nbt, false);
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

/// Emits cancellable [`Event::EntityDamage`]. Returns `true` if a plugin cancelled the hit.
#[allow(dead_code)]
#[inline]
pub fn emit_entity_damage(
    g: &Game,
    entity_id: i32,
    entity_type: &str,
    cause: &str,
    amount: f32,
    attacker: Option<&str>,
) -> bool {
    if g.plugins.is_none() {
        return false;
    }
    check(
        g,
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
#[allow(dead_code)]
#[inline]
pub fn emit_entity_death(g: &Game, entity_id: i32, entity_type: &str, killer: Option<&str>) {
    if g.plugins.is_none() {
        return;
    }
    post(
        g,
        Event::EntityDeath {
            entity_id,
            entity_type: entity_type.to_string(),
            killer: killer.map(str::to_string),
        },
    );
}

/// Emits [`Event::PlayerDeath`].
#[allow(dead_code)]
#[inline]
pub fn emit_player_death(g: &Game, name: &str, message: &str, killer: Option<&str>) {
    if g.plugins.is_none() {
        return;
    }
    post(
        g,
        Event::PlayerDeath {
            name: name.to_string(),
            message: message.to_string(),
            killer: killer.map(str::to_string),
        },
    );
}

/// Emits cancellable [`Event::InventoryClick`]. Returns `true` if a plugin cancelled the click.
#[allow(dead_code)]
#[inline]
pub fn emit_inventory_click(
    g: &Game,
    name: &str,
    window_id: i32,
    slot: i16,
    button: i8,
    item: &str,
) -> bool {
    if g.plugins.is_none() {
        return false;
    }
    check(
        g,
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
#[allow(dead_code)]
#[inline]
pub fn emit_entity_spawn(
    g: &Game,
    entity_id: i32,
    entity_type: &str,
    dim: DimensionId,
    pos: [f64; 3],
) -> bool {
    if g.plugins.is_none() {
        return false;
    }
    check(
        g,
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
#[allow(dead_code)]
#[inline]
pub fn emit_explosion(
    g: &Game,
    dim: DimensionId,
    pos: [f64; 3],
    radius: f32,
    block_count: usize,
) -> bool {
    if g.plugins.is_none() {
        return false;
    }
    check(
        g,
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
#[allow(dead_code)]
#[inline]
pub fn emit_weather_change(g: &Game, dim: DimensionId, raining: bool, thundering: bool) -> bool {
    if g.plugins.is_none() {
        return false;
    }
    check(
        g,
        SyncKind::WeatherChange,
        Event::WeatherChange {
            dim: dim.key().to_string(),
            raining,
            thundering,
        },
    )
}

/// Emits [`Event::ChunkLoad`].
#[allow(dead_code)]
#[inline]
pub fn emit_chunk_load(g: &Game, dim: DimensionId, cx: i32, cz: i32, is_new: bool) {
    if g.plugins.is_none() {
        return;
    }
    post(
        g,
        Event::ChunkLoad {
            dim: dim.key().to_string(),
            cx,
            cz,
            is_new,
        },
    );
}

/// Emits [`Event::ChunkUnload`].
#[allow(dead_code)]
#[inline]
pub fn emit_chunk_unload(g: &Game, dim: DimensionId, cx: i32, cz: i32) {
    if g.plugins.is_none() {
        return;
    }
    post(
        g,
        Event::ChunkUnload {
            dim: dim.key().to_string(),
            cx,
            cz,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emit_helpers_are_noop_without_plugins() {
        let g = crate::game::redstone::game_tests::setup("plugins-emit-helpers");
        assert!(!emit_entity_damage(&g, 1, "minecraft:zombie", "player", 5.0, Some("Steve")));
        emit_entity_death(&g, 1, "minecraft:zombie", Some("Steve"));
        emit_player_death(&g, "Steve", "Steve fell from a high place", None);
        assert!(!emit_inventory_click(&g, "Steve", 0, 36, 0, "minecraft:diamond"));
        assert!(!emit_entity_spawn(&g, 2, "minecraft:cow", DimensionId::Overworld, [0.0, 64.0, 0.0]));
        assert!(!emit_explosion(&g, DimensionId::Overworld, [0.0, 64.0, 0.0], 4.0, 12));
        assert!(!emit_weather_change(&g, DimensionId::Overworld, true, false));
        emit_chunk_load(&g, DimensionId::Overworld, 0, 0, true);
        emit_chunk_unload(&g, DimensionId::Overworld, 0, 0);
    }
}
