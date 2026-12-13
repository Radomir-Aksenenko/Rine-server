//! Zero-allocation fast-path plugin event emitters and Netty packet interceptors.
//! Pure leaf helpers taking `Option<&PluginHost>` (no `Game` dependency).

use base64::Engine as _;
use rine_plugin::{Event, PluginHost, SyncKind};
use rine_world::DimensionId;

#[inline]
fn peek_packet_id(raw: &[u8]) -> Option<u32> {
    let mut v = 0u32;
    let mut shift = 0u32;
    for &b in raw.iter().take(5) {
        v |= ((b & 0x7F) as u32) << shift;
        if (b & 0x80) == 0 {
            return Some(v);
        }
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
    skip_indices: &[usize],
) {
    let Some(h) = plugins else { return };
    if frames.is_empty() || skip_indices.len() >= frames.len() || !h.wants_outbound_packets() {
        return;
    }
    intercept_outbound_frames(h, player_name, frames, skip_indices);
}

thread_local! {
    static OUT_DECODER: std::cell::RefCell<(i32, rine_protocol::FrameDecoder)> =
        std::cell::RefCell::new((-2, rine_protocol::FrameDecoder::default()));
}

/// Filters/rewrites framed outbound packets through a player's virtual Netty pipeline.
/// Caller checks `wants_outbound_packets()` first so this is never called on the fast path.
fn intercept_outbound_frames(
    h: &PluginHost,
    player_name: &str,
    frames: &mut Vec<bytes::Bytes>,
    skip_indices: &[usize],
) {
    let threshold = crate::out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed);
    OUT_DECODER.with(|cell| {
        let mut guard = cell.borrow_mut();
        if guard.0 != threshold {
            guard.1 = rine_protocol::FrameDecoder::default();
            guard.1.set_compression(threshold);
            guard.0 = threshold;
        }
        let decoder = &mut guard.1;
        let mut write_idx = 0usize;
        let mut skip_cur = 0usize;
        let len = frames.len();
        for idx in 0..len {
            if skip_cur < skip_indices.len() && skip_indices[skip_cur] == idx {
                skip_cur += 1;
                if write_idx != idx {
                    frames.swap(write_idx, idx);
                }
                write_idx += 1;
                continue;
            }
            decoder.feed(&frames[idx]);
            match decoder.next() {
                Ok(Some(raw)) => {
                    if let Some(pid) = peek_packet_id(&raw) {
                        if !h.wants_outbound_packet_id(pid) {
                            if write_idx != idx {
                                frames.swap(write_idx, idx);
                            }
                            write_idx += 1;
                            continue;
                        }
                    }
                    match h.intercept_packet(player_name, rine_plugin::PacketDirection::Outbound, &raw) {
                        rine_plugin::PacketInterceptResult::Allow => {
                            if write_idx != idx {
                                frames.swap(write_idx, idx);
                            }
                            write_idx += 1;
                        }
                        rine_plugin::PacketInterceptResult::Cancel => {}
                        rine_plugin::PacketInterceptResult::Replace(modified) => {
                            frames[write_idx] = crate::out::frame(bytes::BytesMut::from(&modified[..]));
                            write_idx += 1;
                        }
                    }
                }
                Err(_) => {
                    *decoder = rine_protocol::FrameDecoder::default();
                    decoder.set_compression(threshold);
                    if write_idx != idx {
                        frames.swap(write_idx, idx);
                    }
                    write_idx += 1;
                }
                Ok(None) => {
                    *decoder = rine_protocol::FrameDecoder::default();
                    decoder.set_compression(threshold);
                    if write_idx != idx {
                        frames.swap(write_idx, idx);
                    }
                    write_idx += 1;
                }
            }
        }
        frames.truncate(write_idx);
    });
}

/// Emits enriched `JoinRich` (with IP:port, locale, client brand) and forwards any Configuration-phase
/// registered channels (`minecraft:register`) and custom payloads (`voicechat:*`, `plasmo:voice/*`) to `PluginHost`.
pub fn on_player_join(plugins: Option<&PluginHost>, p: &crate::game::player::Player) {
    let Some(h) = plugins else { return };
    h.post(Event::JoinRich {
        name: p.name.clone(),
        uuid: p.uuid.to_string(),
        addr: p.addr.to_string(),
        locale: p.info.locale.clone(),
        brand: p.info.brand.clone(),
    });
    let chans = p.net_session.registered_channels();
    if !chans.is_empty() {
        let joined = chans.join("\0");
        emit_plugin_message(Some(h), &p.name, "minecraft:register", joined.as_bytes());
    }
    p.net_session.for_each_received_payload(|ch, data| {
        emit_plugin_message(Some(h), &p.name, ch, data);
    });
}

#[inline]
pub fn post(plugins: Option<&PluginHost>, e: Event) {
    if let Some(h) = plugins {
        h.post(e);
    }
}

/// Returns true if a plugin cancelled the event. If nobody listens synchronously, posts async and returns false.
#[inline]
pub fn check(plugins: Option<&PluginHost>, kind: SyncKind, e: Event) -> bool {
    let Some(h) = plugins else { return false };
    if h.wants_sync(kind) {
        h.sync_cancel(&e)
    } else {
        h.post(e);
        false
    }
}

/// Tab-completion hook for plugin commands (`TabCompleter`).
#[inline]
pub fn tab_complete(plugins: Option<&PluginHost>, cmd_word: &str, full_line: &str) -> Vec<String> {
    match plugins {
        Some(h) => h.tab_complete(cmd_word, full_line),
        None => Vec::new(),
    }
}

#[inline]
fn post_host(plugins: Option<&PluginHost>, e: Event) {
    post(plugins, e);
}

#[inline]
fn check_host(plugins: Option<&PluginHost>, kind: SyncKind, e: Event) -> bool {
    check(plugins, kind, e)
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

/// Emits cancellable [`Event::InventoryClickRich`]. Returns `true` if a plugin cancelled the click.
#[inline]
#[allow(clippy::too_many_arguments)]
pub fn emit_inventory_click_rich(
    plugins: Option<&PluginHost>,
    name: &str,
    window_id: i32,
    slot: i16,
    button: i8,
    mode: u8,
    item: &str,
    count: i32,
    is_virtual: bool,
) -> bool {
    if plugins.is_none() {
        return false;
    }
    check_host(
        plugins,
        SyncKind::InventoryClick,
        Event::InventoryClickRich {
            name: name.to_string(),
            window_id,
            slot,
            button,
            mode,
            item: item.to_string(),
            count,
            is_virtual,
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
    if plugins.is_none() {
        return false;
    }
    let u = uuid.to_string();
    emit_async_player_pre_login(plugins, name, &u, ip) || emit_player_login(plugins, name, &u, host, ip)
}

/// Emits cancellable [`Event::AsyncPlayerPreLogin`]. Returns `true` if a plugin disallowed login.
#[inline]
fn emit_async_player_pre_login(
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
fn emit_player_login(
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
    if plugins.is_none() {
        return;
    }
    post_host(plugins, Event::InventoryClose { name: name.to_string(), title: title.to_string() });
}

/// Emits [`Event::PluginMessage`] for inbound `S_CUSTOM_PAYLOAD`.
#[inline]
pub fn emit_plugin_message(plugins: Option<&PluginHost>, player: &str, channel: &str, data: &[u8]) {
    if plugins.is_none() {
        return;
    }
    let payload_b64 = base64::engine::general_purpose::STANDARD.encode(data);
    post_host(plugins, Event::PluginMessage { player: player.to_string(), channel: channel.to_string(), payload_b64 });
}

/// Emits [`Event::PlayerToggleSneak`].
#[inline]
pub fn emit_player_toggle_sneak(plugins: Option<&PluginHost>, name: &str, sneaking: bool) -> bool {
    if plugins.is_none() {
        return false;
    }
    check_host(plugins, SyncKind::PlayerToggleSneak, Event::PlayerToggleSneak { name: name.to_string(), sneaking })
}
